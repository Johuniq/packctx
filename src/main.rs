use std::fs;
use std::io::{self, IsTerminal, Write};
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use clap::{CommandFactory, Parser};

use packctx::cli::{Cli, Command, InitArgs, PackArgs, StatsArgs, build_options};
use packctx::config;
use packctx::pack::{self, Mode, Report};
use packctx::render::group;
use packctx::stats::{self, StatsOptions, format_report};
use packctx::tokens::TokenizerKind;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            if is_broken_pipe(&e) {
                return ExitCode::SUCCESS;
            }
            eprintln!("error: {e:#}");
            ExitCode::from(1)
        }
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        None => run_pack(&cli.pack, Mode::Pack),
        Some(Command::Pack(a)) => run_pack(&a, Mode::Pack),
        Some(Command::Map(a)) => run_pack(&a, Mode::Map),
        Some(Command::Stats(a)) => run_stats(&a),
        Some(Command::Init(a)) => run_init(&a),
        Some(Command::Mcp) => packctx::mcp::serve(),
        Some(Command::Completions { shell }) => {
            clap_complete::generate(shell, &mut Cli::command(), "packctx", &mut io::stdout());
            Ok(())
        }
    }
}

fn run_pack(args: &PackArgs, mode: Mode) -> Result<()> {
    let opts = build_options(args, mode)?;
    let packed = pack::pack(&opts)?;

    match &args.output {
        Some(path) => {
            if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
                fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
            }
            fs::write(path, &packed.text).with_context(|| format!("writing {}", path.display()))?;
        }
        None => {
            let mut out = io::stdout().lock();
            out.write_all(packed.text.as_bytes())?;
            out.flush()?;
        }
    }

    if !args.quiet {
        print_summary(&packed.report, opts.task.as_deref(), args.output.as_deref());
    }
    if args.explain {
        print_explain(&packed.report);
    }
    if packed.report.over_budget {
        eprintln!(
            "warning: bundle ({} tokens) exceeds the {}-token budget; the budget is too small for the framing text",
            group(packed.report.tokens),
            group(packed.report.budget)
        );
    }
    Ok(())
}

fn print_summary(r: &Report, task: Option<&str>, output: Option<&std::path::Path>) {
    eprintln!("packctx · {}", r.repo);
    if let Some(t) = task {
        let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
        let t: String = if t.chars().count() > 80 {
            t.chars().take(79).chain(std::iter::once('…')).collect()
        } else {
            t
        };
        eprintln!("  task     {t}");
    }
    let s = &r.skipped;
    let mut skipped = Vec::new();
    for (n, label) in [
        (s.binary, "binary"),
        (s.too_large, "too large"),
        (s.minified, "minified"),
        (s.empty, "empty"),
        (s.sensitive, "sensitive"),
        (s.unreadable, "unreadable"),
    ] {
        if n > 0 {
            skipped.push(format!("{n} {label}"));
        }
    }
    let skipped = if skipped.is_empty() {
        String::new()
    } else {
        format!(" (skipped {}: {})", s.total(), skipped.join(", "))
    };
    eprintln!("  scanned  {} files{skipped}", group(r.scanned));
    let mut parts = vec![format!("{} full", r.full)];
    if r.head > 0 {
        parts.push(format!("{} truncated", r.head));
    }
    parts.push(format!("{} outline", r.outline));
    eprintln!(
        "  packed   {} · {} omitted",
        parts.join(" · "),
        group(r.omitted)
    );
    let mut extras = Vec::new();
    if r.redactions > 0 {
        extras.push(format!("redacted {}", r.redactions));
    }
    extras.push(format!("{} ms", r.elapsed_ms));
    eprintln!(
        "  tokens   {} / {} ({}) · {}",
        group(r.tokens),
        group(r.budget),
        r.tokenizer,
        extras.join(" · ")
    );
    if let Some(p) = output {
        eprintln!("  wrote    {}", p.display());
    } else if io::stdout().is_terminal() {
        eprintln!("  tip      pipe me: packctx ... | pbcopy   (or use -o FILE)");
    }
}

fn print_explain(r: &Report) {
    eprintln!(
        "\n{:>4}  {:>6}  {:>5}  {:>5}  {:>5}  {:>6}  {:<7}  {:>7}  path",
        "rank", "score", "task", "graph", "git", "prior", "tier", "tokens"
    );
    for (i, row) in r.ranked.iter().enumerate() {
        eprintln!(
            "{:>4}  {:>6.3}  {:>5.2}  {:>5.2}  {:>5.2}  {:>+6.2}  {:<7}  {:>7}  {}{}",
            i + 1,
            row.score,
            row.relevance,
            row.centrality,
            row.recency,
            row.prior,
            row.tier,
            row.tokens,
            row.path,
            if row.pinned { "  [pinned]" } else { "" }
        );
    }
    eprintln!(
        "  graph: {} weighted edges, git history: {}",
        group(r.graph_edges),
        if r.used_git { "used" } else { "not used" }
    );
}

fn run_stats(a: &StatsArgs) -> Result<()> {
    let report = stats::stats(&StatsOptions {
        root: a.path.clone(),
        include: a.include.clone(),
        exclude: a.exclude.clone(),
        max_file_size: a.max_file_size.unwrap_or(pack::DEFAULT_MAX_FILE_SIZE),
        tokenizer: a.tokenizer.unwrap_or(TokenizerKind::O200k),
    })?;
    let mut out = io::stdout().lock();
    if a.json {
        serde_json::to_writer_pretty(&mut out, &report)?;
        writeln!(out)?;
    } else {
        out.write_all(format_report(&report, a.top).as_bytes())?;
    }
    Ok(())
}

fn run_init(a: &InitArgs) -> Result<()> {
    let path = a.path.join(config::FILE_NAME);
    if path.exists() && !a.force {
        bail!(
            "{} already exists (use --force to overwrite)",
            path.display()
        );
    }
    fs::write(&path, config::TEMPLATE).with_context(|| format!("writing {}", path.display()))?;
    eprintln!("wrote {}", path.display());
    Ok(())
}

fn is_broken_pipe(e: &anyhow::Error) -> bool {
    e.chain()
        .filter_map(|c| c.downcast_ref::<io::Error>())
        .any(|io| io.kind() == io::ErrorKind::BrokenPipe)
}
