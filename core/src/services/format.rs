//! Display helpers from `frontend/src/lib/utils.ts` and `components/pr/PRTable.tsx`.

use chrono::{DateTime, Utc};

use crate::github::models::PullRequest;

/// `timeAgo`: "just now", "5m ago", "3h ago", "2d ago", "4mo ago".
pub fn time_ago(then: DateTime<Utc>, now: DateTime<Utc>) -> String {
    // JS floors the millisecond difference / 1000; negative differences read "just now".
    let seconds = (now - then).num_milliseconds().div_euclid(1000);
    if seconds < 60 {
        return "just now".to_string();
    }
    let minutes = seconds / 60;
    if minutes < 60 {
        return format!("{minutes}m ago");
    }
    let hours = minutes / 60;
    if hours < 24 {
        return format!("{hours}h ago");
    }
    let days = hours / 24;
    if days < 30 {
        return format!("{days}d ago");
    }
    format!("{}mo ago", days / 30)
}

/// `hexLuminance`: perceived luminance (0..=1) of a `rrggbb` colour, with or without `#`.
/// Used to pick readable text on label backgrounds. Unparseable channels count as 0
/// (JS would produce `NaN`, which compares false either way).
pub fn hex_luminance(hex: &str) -> f64 {
    let c = hex.replace('#', "");
    let channel = |i: usize| -> f64 {
        c.get(i..i + 2)
            .and_then(|s| u8::from_str_radix(s, 16).ok())
            .map_or(0.0, |v| f64::from(v) / 255.0)
    };
    0.299 * channel(0) + 0.587 * channel(2) + 0.114 * channel(4)
}

/// `estimateReviewTime`: a rough review time from lines changed and file count.
pub fn estimate_review_time(pr: &PullRequest) -> &'static str {
    let score = pr.additions + pr.deletions + pr.changed_files * 20;
    match score {
        s if s < 50 => "~2m",
        s if s < 200 => "~10m",
        s if s < 500 => "~20m",
        s if s < 1000 => "~30m",
        _ => "~1h+",
    }
}

/// How stale a timestamp is (`stalenessColor`'s thresholds): the UI maps these to colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Staleness {
    /// Three days or less.
    Fresh,
    /// Over three days (yellow).
    Aging,
    /// Over seven days (orange).
    Stale,
    /// Over fourteen days (red).
    VeryStale,
}

pub fn staleness(at: DateTime<Utc>, now: DateTime<Utc>) -> Staleness {
    let days = (now - at).num_milliseconds() as f64 / 86_400_000.0;
    if days > 14.0 {
        Staleness::VeryStale
    } else if days > 7.0 {
        Staleness::Stale
    } else if days > 3.0 {
        Staleness::Aging
    } else {
        Staleness::Fresh
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    #[test]
    fn time_ago_matches_ts() {
        let now = Utc::now();
        let cases = [
            (Duration::seconds(-5), "just now"),
            (Duration::seconds(59), "just now"),
            (Duration::seconds(60), "1m ago"),
            (Duration::minutes(59), "59m ago"),
            (Duration::hours(1), "1h ago"),
            (Duration::hours(23), "23h ago"),
            (Duration::days(1), "1d ago"),
            (Duration::days(29), "29d ago"),
            (Duration::days(30), "1mo ago"),
            (Duration::days(95), "3mo ago"),
        ];
        for (ago, want) in cases {
            assert_eq!(time_ago(now - ago, now), want, "{ago:?}");
        }
    }

    #[test]
    fn luminance_and_estimates() {
        assert!((hex_luminance("#ffffff") - 1.0).abs() < 1e-9);
        assert_eq!(hex_luminance("000000"), 0.0);
        assert!((hex_luminance("ff0000") - 0.299).abs() < 1e-9);

        let pr = |add, files| PullRequest {
            additions: add,
            changed_files: files,
            ..Default::default()
        };
        assert_eq!(estimate_review_time(&pr(10, 1)), "~2m");
        assert_eq!(estimate_review_time(&pr(30, 1)), "~10m");
        assert_eq!(estimate_review_time(&pr(400, 2)), "~20m");
        assert_eq!(estimate_review_time(&pr(900, 0)), "~30m");
        assert_eq!(estimate_review_time(&pr(900, 5)), "~1h+");

        let now = Utc::now();
        assert_eq!(staleness(now - Duration::days(2), now), Staleness::Fresh);
        assert_eq!(staleness(now - Duration::days(4), now), Staleness::Aging);
        assert_eq!(staleness(now - Duration::days(8), now), Staleness::Stale);
        assert_eq!(
            staleness(now - Duration::days(15), now),
            Staleness::VeryStale
        );
    }
}
