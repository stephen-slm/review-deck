//! Clipboard text for PR lists: a port of `frontend/src/lib/clipboard.ts`.
//!
//! The format is Slack-flavoured markdown: a `:PR:` emoji line, `*bold*` group headers and
//! one `[title](url) - (size, +adds, -dels)` line per PR, with a `[Stack n/m]` suffix for
//! PRs in a stack chain.

use std::collections::{HashMap, HashSet};

use crate::github::models::PullRequest;

use super::filters::DEFAULT_BRANCHES;
use super::pr_size::{PrSizeLabel, PrSizeThresholds};

/// How [`format_prs`] groups lines (`CopyGrouping`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyGrouping {
    /// A flat list.
    None,
    /// Under `*owner/repo*` headers, repos in first-seen order.
    Repo,
    /// Under size headers (`*Small*`, ...), smallest first.
    Size,
}

/// A PR's place in a stack chain (`StackInfo`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackInfo {
    /// 1-based position from the chain's root.
    pub position: usize,
    pub total: usize,
    /// The node ID of the chain's root PR.
    pub chain_id: String,
}

fn is_default_branch(branch: &str) -> bool {
    DEFAULT_BRANCHES.contains(&branch)
}

/// Stack chains among `prs` (`computeStacks`): a PR belongs to a chain when its base branch
/// is another PR's head branch in the same repo. Only chains of two or more are returned.
pub fn compute_stacks(prs: &[PullRequest]) -> HashMap<String, StackInfo> {
    let key =
        |pr: &PullRequest, branch: &str| format!("{}/{}:{branch}", pr.repo_owner, pr.repo_name);
    // Later PRs win on duplicate head refs, as `Map.set` did.
    let by_head: HashMap<String, &PullRequest> =
        prs.iter().map(|pr| (key(pr, &pr.head_ref), pr)).collect();

    let mut result = HashMap::new();
    let mut visited: HashSet<&str> = HashSet::new();

    for pr in prs {
        if visited.contains(pr.node_id.as_str()) || is_default_branch(&pr.base_ref) {
            continue;
        }
        let mut chain: Vec<&PullRequest> = vec![pr];
        visited.insert(&pr.node_id);

        // Walk down to the root.
        let mut cur = pr;
        while !is_default_branch(&cur.base_ref) {
            let Some(parent) = by_head.get(&key(cur, &cur.base_ref)).copied() else {
                break;
            };
            if visited.contains(parent.node_id.as_str()) {
                break;
            }
            chain.insert(0, parent);
            visited.insert(&parent.node_id);
            cur = parent;
        }

        // Walk up through children of the tip.
        let mut tip = *chain.last().unwrap_or(&pr);
        while let Some(child) = prs.iter().find(|p| {
            !visited.contains(p.node_id.as_str())
                && p.base_ref == tip.head_ref
                && p.repo_owner == tip.repo_owner
                && p.repo_name == tip.repo_name
        }) {
            chain.push(child);
            visited.insert(&child.node_id);
            tip = child;
        }

        if chain.len() < 2 {
            continue;
        }
        let chain_id = chain[0].node_id.clone();
        let total = chain.len();
        for (i, member) in chain.iter().enumerate() {
            result.insert(
                member.node_id.clone(),
                StackInfo {
                    position: i + 1,
                    total,
                    chain_id: chain_id.clone(),
                },
            );
        }
    }
    result
}

/// Members of one chain become adjacent and ordered by position, placed where the chain's
/// earliest member was (`sortByStackOrder`).
fn sort_by_stack_order(
    prs: &[PullRequest],
    stacks: &HashMap<String, StackInfo>,
) -> Vec<PullRequest> {
    let mut chain_min: HashMap<&str, usize> = HashMap::new();
    for (i, pr) in prs.iter().enumerate() {
        if let Some(info) = stacks.get(&pr.node_id) {
            chain_min.entry(info.chain_id.as_str()).or_insert(i);
        }
    }
    let mut keyed: Vec<(usize, usize, &PullRequest)> = prs
        .iter()
        .enumerate()
        .map(|(i, pr)| match stacks.get(&pr.node_id) {
            Some(info) => (chain_min[info.chain_id.as_str()], info.position, pr),
            None => (i, 0, pr),
        })
        .collect();
    keyed.sort_by_key(|(group, sub, _)| (*group, *sub));
    keyed.into_iter().map(|(_, _, pr)| pr.clone()).collect()
}

fn format_line(
    pr: &PullRequest,
    thresholds: &PrSizeThresholds,
    stacks: Option<&HashMap<String, StackInfo>>,
) -> String {
    let size = thresholds.label(pr.additions, pr.deletions).as_str();
    let mut line = format!(
        "[{}]({}) - ({size}, +{}, -{})",
        pr.title, pr.url, pr.additions, pr.deletions
    );
    if let Some(info) = stacks.and_then(|s| s.get(&pr.node_id)) {
        line.push_str(&format!(" [Stack {}/{}]", info.position, info.total));
    }
    line
}

fn repo_key(pr: &PullRequest) -> String {
    format!("{}/{}", pr.repo_owner, pr.repo_name)
}

/// One PR with its repo header (`formatSinglePR`). With `context`, a stacked PR is
/// annotated with its position among those PRs.
pub fn format_single_pr(
    pr: &PullRequest,
    thresholds: &PrSizeThresholds,
    context: Option<&[PullRequest]>,
) -> String {
    let stacks = context.map(compute_stacks);
    format!(
        ":PR:\n\n*{}*\n{}",
        repo_key(pr),
        format_line(pr, thresholds, stacks.as_ref())
    )
}

/// Several PRs, grouped (`formatPRs`). With `context`, stacked PRs are annotated and
/// ordered by chain. A single PR always gets its repo header. Empty for no PRs.
pub fn format_prs(
    prs: &[PullRequest],
    grouping: CopyGrouping,
    thresholds: &PrSizeThresholds,
    context: Option<&[PullRequest]>,
) -> String {
    if prs.is_empty() {
        return String::new();
    }
    let stacks = context.map(compute_stacks);
    let sorted = match &stacks {
        Some(s) => sort_by_stack_order(prs, s),
        None => prs.to_vec(),
    };
    let line = |pr: &PullRequest| format_line(pr, thresholds, stacks.as_ref());

    if sorted.len() == 1 {
        return format!(":PR:\n\n*{}*\n{}", repo_key(&sorted[0]), line(&sorted[0]));
    }

    match grouping {
        CopyGrouping::None => {
            let lines: Vec<String> = sorted.iter().map(line).collect();
            format!(":PR:\n\n{}", lines.join("\n"))
        }
        CopyGrouping::Repo => {
            let mut order: Vec<String> = Vec::new();
            let mut groups: HashMap<String, Vec<String>> = HashMap::new();
            for pr in &sorted {
                let key = repo_key(pr);
                groups
                    .entry(key.clone())
                    .or_insert_with(|| {
                        order.push(key);
                        Vec::new()
                    })
                    .push(line(pr));
            }
            let sections: Vec<String> = order
                .iter()
                .map(|repo| format!("*{repo}*\n{}", groups[repo].join("\n")))
                .collect();
            format!(":PR:\n\n{}", sections.join("\n\n"))
        }
        CopyGrouping::Size => {
            let mut groups: HashMap<PrSizeLabel, Vec<String>> = HashMap::new();
            for pr in &sorted {
                groups
                    .entry(thresholds.label(pr.additions, pr.deletions))
                    .or_default()
                    .push(line(pr));
            }
            let sections: Vec<String> = PrSizeLabel::ORDER
                .iter()
                .filter_map(|label| {
                    let lines = groups.get(label).filter(|l| !l.is_empty())?;
                    Some(format!("*{}*\n{}", label.display_name(), lines.join("\n")))
                })
                .collect();
            format!(":PR:\n\n{}", sections.join("\n\n\n"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pr(id: &str, repo: &str, head: &str, base: &str, adds: i64) -> PullRequest {
        PullRequest {
            node_id: id.into(),
            title: format!("T{id}"),
            url: format!("https://x/{id}"),
            repo_owner: "acme".into(),
            repo_name: repo.into(),
            head_ref: head.into(),
            base_ref: base.into(),
            additions: adds,
            deletions: 1,
            ..Default::default()
        }
    }

    #[test]
    fn single_pr_has_repo_header() {
        let t = PrSizeThresholds::default();
        let p = pr("1", "api", "f", "main", 3);
        let want = ":PR:\n\n*acme/api*\n[T1](https://x/1) - (XS, +3, -1)";
        assert_eq!(format_single_pr(&p, &t, None), want);
        assert_eq!(format_prs(&[p], CopyGrouping::None, &t, None), want);
        assert_eq!(format_prs(&[], CopyGrouping::Repo, &t, None), "");
    }

    #[test]
    fn groupings() {
        let t = PrSizeThresholds::default();
        let prs = vec![
            pr("1", "api", "a", "main", 3),
            pr("2", "web", "b", "main", 100),
            pr("3", "api", "c", "main", 20),
        ];
        assert_eq!(
            format_prs(&prs, CopyGrouping::None, &t, None),
            ":PR:\n\n[T1](https://x/1) - (XS, +3, -1)\n[T2](https://x/2) - (M, +100, -1)\n[T3](https://x/3) - (S, +20, -1)"
        );
        assert_eq!(
            format_prs(&prs, CopyGrouping::Repo, &t, None),
            ":PR:\n\n*acme/api*\n[T1](https://x/1) - (XS, +3, -1)\n[T3](https://x/3) - (S, +20, -1)\n\n*acme/web*\n[T2](https://x/2) - (M, +100, -1)"
        );
        assert_eq!(
            format_prs(&prs, CopyGrouping::Size, &t, None),
            ":PR:\n\n*Extra Small*\n[T1](https://x/1) - (XS, +3, -1)\n\n\n*Small*\n[T3](https://x/3) - (S, +20, -1)\n\n\n*Medium*\n[T2](https://x/2) - (M, +100, -1)"
        );
    }

    #[test]
    fn stacks_are_annotated_and_ordered() {
        let t = PrSizeThresholds::default();
        // c -> b -> a -> main, listed out of order with an unrelated PR between.
        let a = pr("a", "api", "feat-a", "main", 1);
        let b = pr("b", "api", "feat-b", "feat-a", 1);
        let c = pr("c", "api", "feat-c", "feat-b", 1);
        let other = pr("o", "api", "x", "main", 1);
        // Same branch names in another repo do not chain.
        let foreign = pr("f", "web", "feat-z", "feat-a", 1);
        let all = vec![
            c.clone(),
            other.clone(),
            a.clone(),
            b.clone(),
            foreign.clone(),
        ];
        let stacks = compute_stacks(&all);
        assert_eq!(stacks.len(), 3);
        assert_eq!(stacks["a"].position, 1);
        assert_eq!(
            stacks["c"],
            StackInfo {
                position: 3,
                total: 3,
                chain_id: "a".into()
            }
        );
        assert!(!stacks.contains_key("f"));

        let text = format_prs(&[c, other, a], CopyGrouping::None, &t, Some(&all));
        assert_eq!(
            text,
            ":PR:\n\n[Ta](https://x/a) - (XS, +1, -1) [Stack 1/3]\n[Tc](https://x/c) - (XS, +1, -1) [Stack 3/3]\n[To](https://x/o) - (XS, +1, -1)"
        );
        assert!(format_single_pr(&b, &t, Some(&all)).ends_with("[Stack 2/3]"));
    }
}
