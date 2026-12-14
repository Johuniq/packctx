//! Optional git integration (shells out to the `git` binary).

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

const LOG_COMMITS: &str = "400";
const HALF_LIFE_DAYS: f64 = 45.0;

#[derive(Debug, Default)]
pub struct GitInfo {
    /// Recency-weighted change frequency per file (higher = more recently / often touched).
    pub recency: HashMap<String, f64>,
    /// Files with uncommitted changes (staged, unstaged or untracked).
    pub changed: HashSet<String>,
}

fn git(root: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .args(["-c", "core.quotepath=off", "-C"])
        .arg(root)
        .args(args)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8(out.stdout).ok()
}

pub fn is_repo(root: &Path) -> bool {
    git(root, &["rev-parse", "--is-inside-work-tree"]).is_some_and(|s| s.trim() == "true")
}

/// Gather recency and (optionally) working-tree changes. Returns `None` when
/// `root` is not inside a git work tree or git is unavailable.
pub fn gather(root: &Path, want_changed: bool) -> Option<GitInfo> {
    if !is_repo(root) {
        return None;
    }
    let mut info = GitInfo::default();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs() as f64;

    let log = git(
        root,
        &[
            "log",
            "-n",
            LOG_COMMITS,
            "--name-only",
            "--no-renames",
            "--relative",
            "--pretty=format:%x01%ct",
        ],
    );
    if let Some(log) = log {
        let mut weight = 0.0;
        for line in log.lines() {
            if let Some(ts) = line.strip_prefix('\u{1}') {
                let ts: f64 = ts.trim().parse().unwrap_or(now);
                let age_days = ((now - ts) / 86_400.0).max(0.0);
                weight = 0.5f64.powf(age_days / HALF_LIFE_DAYS);
            } else if !line.is_empty() {
                *info.recency.entry(line.to_string()).or_default() += weight;
            }
        }
    }

    if want_changed {
        if let Some(d) = git(root, &["diff", "--name-only", "--relative", "HEAD"]) {
            info.changed
                .extend(d.lines().filter(|l| !l.is_empty()).map(String::from));
        }
        if let Some(d) = git(root, &["ls-files", "--others", "--exclude-standard"]) {
            info.changed
                .extend(d.lines().filter(|l| !l.is_empty()).map(String::from));
        }
    }
    Some(info)
}
