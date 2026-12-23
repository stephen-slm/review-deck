//! The PR table's client-side search and sort (`PRTable.tsx` via TanStack Table): the
//! global `includesString` filter over the accessor columns and the per-column sorting
//! functions.

use std::cmp::Ordering;

use chrono::{DateTime, Utc};

use crate::github::models::PullRequest;

/// A sortable (accessor) column of the PR table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SortColumn {
    Number,
    Title,
    Author,
    State,
    Size,
    Review,
    Checks,
    Time,
}

impl SortColumn {
    /// TanStack sorts numeric columns descending first and string columns ascending first.
    pub fn first_sort_desc(self) -> bool {
        matches!(self, Self::Number | Self::Size)
    }
}

/// The time column's value: merged time on the merged list, else last update.
pub fn timestamp(pr: &PullRequest, merged: bool) -> Option<DateTime<Utc>> {
    if merged {
        pr.merged_at.map(|t| t.0)
    } else {
        Some(pr.updated_at.0)
    }
}

/// TanStack's global `includesString` filter over the accessor columns' values. The author
/// column only exists (and so only matches) when `show_author` is set.
pub fn matches_search(pr: &PullRequest, query: &str, show_author: bool, merged: bool) -> bool {
    if query.is_empty() {
        return true;
    }
    let needle = query.to_lowercase();
    let time = if merged {
        pr.merged_at.map(|t| t.to_string()).unwrap_or_default()
    } else {
        pr.updated_at.to_string()
    };
    let mut values = vec![
        pr.number.to_string(),
        pr.title.clone(),
        pr.state.clone(),
        (pr.additions + pr.deletions).to_string(),
        pr.review_decision.clone(),
        pr.checks_status.clone(),
        time,
    ];
    if show_author {
        values.push(pr.author.clone());
    }
    values.iter().any(|v| v.to_lowercase().contains(&needle))
}

/// TanStack's `alphanumeric` comparison: case-insensitive, digit runs compared as numbers.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    fn chunks(s: &str) -> Vec<(bool, String)> {
        let mut out: Vec<(bool, String)> = Vec::new();
        for ch in s.to_lowercase().chars() {
            let digit = ch.is_ascii_digit();
            match out.last_mut() {
                Some((d, chunk)) if *d == digit => chunk.push(ch),
                _ => out.push((digit, ch.to_string())),
            }
        }
        out
    }
    let (a, b) = (chunks(a), chunks(b));
    for ((ad, ac), (bd, bc)) in a.iter().zip(b.iter()) {
        let ord = if *ad && *bd {
            let (an, bn) = (ac.trim_start_matches('0'), bc.trim_start_matches('0'));
            an.len().cmp(&bn.len()).then_with(|| an.cmp(bn))
        } else {
            ac.cmp(bc)
        };
        if ord != Ordering::Equal {
            return ord;
        }
    }
    a.len().cmp(&b.len())
}

/// Ascending comparison of two PRs by `column`.
pub fn compare(column: SortColumn, a: &PullRequest, b: &PullRequest, merged: bool) -> Ordering {
    match column {
        SortColumn::Number => a.number.cmp(&b.number),
        SortColumn::Title => natural_cmp(&a.title, &b.title),
        SortColumn::Author => natural_cmp(&a.author, &b.author),
        SortColumn::State => natural_cmp(&a.state, &b.state),
        SortColumn::Size => (a.additions + a.deletions).cmp(&(b.additions + b.deletions)),
        SortColumn::Review => natural_cmp(&a.review_decision, &b.review_decision),
        SortColumn::Checks => natural_cmp(&a.checks_status, &b.checks_status),
        SortColumn::Time => timestamp(a, merged).cmp(&timestamp(b, merged)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::GoTime;

    fn pr(number: i64, title: &str) -> PullRequest {
        PullRequest {
            number,
            title: title.into(),
            state: "OPEN".into(),
            author: "alice".into(),
            ..Default::default()
        }
    }

    #[test]
    fn search_covers_accessor_columns() {
        let p = pr(42, "Fix Login");
        assert!(matches_search(&p, "", false, false));
        assert!(matches_search(&p, "login", false, false));
        assert!(matches_search(&p, "42", false, false));
        assert!(matches_search(&p, "open", false, false));
        assert!(
            !matches_search(&p, "alice", false, false),
            "no author column"
        );
        assert!(matches_search(&p, "ALICE", true, false));
        assert!(!matches_search(&p, "zzz", true, false));
    }

    #[test]
    fn natural_order_compares_digit_runs() {
        assert_eq!(natural_cmp("PR 2", "pr 10"), Ordering::Less);
        assert_eq!(natural_cmp("b", "A"), Ordering::Greater);
        assert_eq!(natural_cmp("abc", "abc"), Ordering::Equal);
        assert_eq!(natural_cmp("ab", "abc"), Ordering::Less);
        assert_eq!(natural_cmp("v007", "v7"), Ordering::Equal);
    }

    #[test]
    fn compare_uses_column_values() {
        let mut a = pr(2, "b");
        let mut b = pr(10, "A");
        a.additions = 5;
        b.additions = 1;
        assert_eq!(compare(SortColumn::Number, &a, &b, false), Ordering::Less);
        assert_eq!(compare(SortColumn::Title, &a, &b, false), Ordering::Greater);
        assert_eq!(compare(SortColumn::Size, &a, &b, false), Ordering::Greater);

        let t = |s: &str| GoTime(s.parse().unwrap());
        a.updated_at = t("2026-01-02T00:00:00Z");
        b.updated_at = t("2026-01-01T00:00:00Z");
        b.merged_at = Some(t("2026-01-03T00:00:00Z"));
        assert_eq!(compare(SortColumn::Time, &a, &b, false), Ordering::Greater);
        // Unmerged sorts before merged on the merged list.
        assert_eq!(compare(SortColumn::Time, &a, &b, true), Ordering::Less);
        assert!(SortColumn::Number.first_sort_desc() && !SortColumn::Title.first_sort_desc());
    }
}
