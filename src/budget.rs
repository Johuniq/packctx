//! Token-budget allocation across files.
//!
//! Files arrive in rank order. Each gets one of three tiers:
//! * `Full`    – complete contents,
//! * `Outline` – tree-sitter signatures only,
//! * `Head`    – the first N lines (large, high-ranked files without an outline).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier {
    Full,
    Outline,
    Head(usize),
}

#[derive(Clone, Debug)]
pub struct Candidate {
    pub idx: usize,
    pub full_tokens: usize,
    /// `None` when the file has no symbols to outline.
    pub outline_tokens: Option<usize>,
    /// Per-entry framing cost (headers, tree line, fences).
    pub overhead: usize,
}

#[derive(Clone, Copy, Debug)]
pub struct PlanParams {
    pub avail: usize,
    pub full_ratio: f64,
    pub max_file_tokens: usize,
    pub outline_only: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Planned {
    pub idx: usize,
    pub tier: Tier,
    /// Estimated cost including overhead.
    pub tokens: usize,
}

/// `head_fn(idx, max_tokens)` returns `(lines, tokens)` for a truncated view.
pub fn plan(
    cands: &[Candidate],
    params: PlanParams,
    head_fn: &dyn Fn(usize, usize) -> Option<(usize, usize)>,
) -> Vec<Planned> {
    let n = cands.len();
    let mut tier: Vec<Option<Tier>> = vec![None; n];
    let mut cost = vec![0usize; n];
    let mut too_big = vec![false; n];
    let mut used = 0usize;

    // Phase 1: full files, best first, within the full-content share.
    if !params.outline_only {
        let full_budget = (params.avail as f64 * params.full_ratio.clamp(0.0, 1.0)) as usize;
        for (k, c) in cands.iter().enumerate() {
            let fc = c.full_tokens + c.overhead;
            if fc > params.max_file_tokens {
                too_big[k] = true;
            } else if used + fc <= full_budget {
                tier[k] = Some(Tier::Full);
                cost[k] = fc;
                used += fc;
            }
        }
    }

    // Phase 2: outlines for everything else that has symbols.
    for (k, c) in cands.iter().enumerate() {
        if tier[k].is_some() {
            continue;
        }
        if let Some(ot) = c.outline_tokens {
            let oc = ot + c.overhead;
            if used + oc <= params.avail {
                tier[k] = Some(Tier::Outline);
                cost[k] = oc;
                used += oc;
            }
        }
    }

    // Phase 2b: head views for big files that have no outline (docs, configs).
    if !params.outline_only {
        let mut heads = 0;
        for (k, c) in cands.iter().enumerate() {
            if heads >= 8 {
                break;
            }
            if tier[k].is_some() || !too_big[k] || c.outline_tokens.is_some() {
                continue;
            }
            let room = params
                .avail
                .saturating_sub(used)
                .min(params.max_file_tokens / 2);
            if room < 300 {
                break;
            }
            if let Some((lines, tokens)) = head_fn(c.idx, room) {
                tier[k] = Some(Tier::Head(lines));
                cost[k] = tokens + c.overhead;
                used += cost[k];
                heads += 1;
            }
        }
    }

    // Phase 3: spend leftovers upgrading outlines to full files, best first.
    if !params.outline_only {
        for (k, c) in cands.iter().enumerate() {
            if tier[k] != Some(Tier::Outline) {
                continue;
            }
            let fc = c.full_tokens + c.overhead;
            if fc > params.max_file_tokens {
                continue;
            }
            let delta = fc.saturating_sub(cost[k]);
            if used + delta <= params.avail {
                tier[k] = Some(Tier::Full);
                used += delta;
                cost[k] = fc.max(cost[k]);
            }
        }
    }

    cands
        .iter()
        .enumerate()
        .filter_map(|(k, c)| {
            tier[k].map(|t| Planned {
                idx: c.idx,
                tier: t,
                tokens: cost[k],
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cand(idx: usize, full: usize, outline: Option<usize>) -> Candidate {
        Candidate {
            idx,
            full_tokens: full,
            outline_tokens: outline,
            overhead: 10,
        }
    }

    fn no_head(_: usize, _: usize) -> Option<(usize, usize)> {
        None
    }

    #[test]
    fn fills_full_then_outline_within_budget() {
        let cands = vec![
            cand(0, 400, Some(50)),
            cand(1, 400, Some(50)),
            cand(2, 400, Some(50)),
            cand(3, 400, Some(50)),
        ];
        let p = PlanParams {
            avail: 1_000,
            full_ratio: 0.6,
            max_file_tokens: 500,
            outline_only: false,
        };
        let plan = plan(&cands, p, &no_head);
        let total: usize = plan.iter().map(|x| x.tokens).sum();
        assert!(total <= 1_000, "total {total}");
        assert_eq!(plan[0].tier, Tier::Full);
        assert!(plan.iter().any(|x| x.tier == Tier::Outline));
    }

    #[test]
    fn upgrades_outlines_when_budget_is_left_over() {
        let cands = vec![cand(0, 100, Some(40)), cand(1, 100, Some(40))];
        let p = PlanParams {
            avail: 10_000,
            full_ratio: 0.0,
            max_file_tokens: 5_000,
            outline_only: false,
        };
        let plan = plan(&cands, p, &no_head);
        assert!(plan.iter().all(|x| x.tier == Tier::Full));
    }

    #[test]
    fn outline_only_never_emits_full() {
        let cands = vec![cand(0, 100, Some(40)), cand(1, 100, None)];
        let p = PlanParams {
            avail: 10_000,
            full_ratio: 1.0,
            max_file_tokens: 5_000,
            outline_only: true,
        };
        let plan = plan(&cands, p, &no_head);
        assert_eq!(plan.len(), 1);
        assert_eq!(plan[0].tier, Tier::Outline);
    }

    #[test]
    fn oversized_files_without_outline_get_a_head() {
        let cands = vec![cand(0, 9_000, None)];
        let p = PlanParams {
            avail: 10_000,
            full_ratio: 0.8,
            max_file_tokens: 2_000,
            outline_only: false,
        };
        let plan = plan(&cands, p, &|_, max| Some((50, max.min(900))));
        assert_eq!(plan[0].tier, Tier::Head(50));
    }

    #[test]
    fn respects_tiny_budgets() {
        let cands = vec![cand(0, 400, Some(50))];
        let p = PlanParams {
            avail: 20,
            full_ratio: 0.8,
            max_file_tokens: 500,
            outline_only: false,
        };
        assert!(plan(&cands, p, &no_head).is_empty());
    }
}
