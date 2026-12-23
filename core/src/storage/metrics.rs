use chrono::{DateTime, Utc};
use rusqlite::params;
use serde::{Deserialize, Serialize};

use super::Db;
use crate::Result;
use crate::error::DbContext;
use crate::time::{GoTime, sql_string_local};

/// A point-in-time metrics recording.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetricsSnapshot {
    pub id: i64,
    pub recorded_at: GoTime,
    #[serde(rename = "openPRs")]
    pub open_prs: i64,
    pub pending_reviews: i64,
    pub team_reviews: i64,
    pub reviewed_by_me: i64,
    pub merged_14d: i64,
    pub avg_merge_hours: f64,
    pub ci_failures: i64,
    pub conflicts: i64,
    #[serde(rename = "stalePRs")]
    pub stale_prs: i64,
    pub changes_requested: i64,
    pub total_additions: i64,
    pub total_deletions: i64,
}

// Go binds caller-supplied `time.Now()`-based values here, so `recorded_at` and the
// comparison bounds are written in local time to keep string comparisons consistent.
impl Db {
    pub fn insert_metrics_snapshot(&self, s: &MetricsSnapshot) -> Result<()> {
        self.with_conn(|c| {
            c.execute(
                "INSERT INTO metrics_snapshots (
                    recorded_at, open_prs, pending_reviews, team_reviews, reviewed_by_me,
                    merged_14d, avg_merge_hours, ci_failures, conflicts,
                    stale_prs, changes_requested, total_additions, total_deletions
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params![
                    sql_string_local(&s.recorded_at),
                    s.open_prs,
                    s.pending_reviews,
                    s.team_reviews,
                    s.reviewed_by_me,
                    s.merged_14d,
                    s.avg_merge_hours,
                    s.ci_failures,
                    s.conflicts,
                    s.stale_prs,
                    s.changes_requested,
                    s.total_additions,
                    s.total_deletions,
                ],
            )
        })
        .context("insert metrics snapshot")?;
        Ok(())
    }

    /// Snapshots recorded at or after `since`, oldest first.
    pub fn get_metrics_snapshots(&self, since: DateTime<Utc>) -> Result<Vec<MetricsSnapshot>> {
        self.with_conn(|c| {
            let mut stmt = c.prepare(
                "SELECT id, recorded_at, open_prs, pending_reviews, team_reviews, reviewed_by_me,
                        merged_14d, avg_merge_hours, ci_failures, conflicts,
                        stale_prs, changes_requested, total_additions, total_deletions
                 FROM metrics_snapshots
                 WHERE recorded_at >= ?
                 ORDER BY recorded_at ASC",
            )?;
            let rows = stmt.query_map([sql_string_local(&since)], |r| {
                Ok(MetricsSnapshot {
                    id: r.get(0)?,
                    recorded_at: r.get(1)?,
                    open_prs: r.get(2)?,
                    pending_reviews: r.get(3)?,
                    team_reviews: r.get(4)?,
                    reviewed_by_me: r.get(5)?,
                    merged_14d: r.get(6)?,
                    avg_merge_hours: r.get(7)?,
                    ci_failures: r.get(8)?,
                    conflicts: r.get(9)?,
                    stale_prs: r.get(10)?,
                    changes_requested: r.get(11)?,
                    total_additions: r.get(12)?,
                    total_deletions: r.get(13)?,
                })
            })?;
            rows.collect()
        })
        .context("query metrics snapshots")
    }

    /// Delete snapshots older than `older_than`, returning how many were removed.
    pub fn prune_metrics_snapshots(&self, older_than: DateTime<Utc>) -> Result<usize> {
        self.with_conn(|c| {
            c.execute(
                "DELETE FROM metrics_snapshots WHERE recorded_at < ?",
                [sql_string_local(&older_than)],
            )
        })
        .context("prune metrics snapshots")
    }
}

#[cfg(test)]
mod tests {
    use chrono::{Duration, TimeZone, Utc};

    use super::MetricsSnapshot;
    use crate::storage::test_db;

    #[test]
    fn metrics_insert_query_prune() {
        let db = test_db();
        let day = |d: u32| Utc.with_ymd_and_hms(2026, 11, d, 12, 0, 0).unwrap();
        for (d, open) in [(3, 30), (1, 10), (2, 20)] {
            let snapshot = MetricsSnapshot {
                recorded_at: day(d).into(),
                open_prs: open,
                avg_merge_hours: 1.5,
                stale_prs: 2,
                ..Default::default()
            };
            db.insert_metrics_snapshot(&snapshot).unwrap();
        }

        let since_day2: Vec<_> = db
            .get_metrics_snapshots(day(2))
            .unwrap()
            .into_iter()
            .map(|s| s.open_prs)
            .collect();
        assert_eq!(since_day2, [20, 30], "inclusive, oldest first");
        let all = db
            .get_metrics_snapshots(day(1) - Duration::days(1))
            .unwrap();
        assert_eq!(*all[0].recorded_at, day(1));
        let stored: String = db
            .conn()
            .query_row(
                "SELECT recorded_at FROM metrics_snapshots WHERE open_prs = 10",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            stored,
            crate::time::sql_string_local(&day(1)),
            "local time, as Go writes"
        );
        assert_eq!(all[0].avg_merge_hours, 1.5);

        assert_eq!(db.prune_metrics_snapshots(day(2)).unwrap(), 1);
        assert_eq!(db.get_metrics_snapshots(day(1)).unwrap().len(), 2);
    }

    #[test]
    fn metrics_json_matches_go_tags() {
        let value = serde_json::to_value(MetricsSnapshot::default()).unwrap();
        for key in [
            "openPRs",
            "stalePRs",
            "merged14d",
            "ciFailures",
            "avgMergeHours",
            "recordedAt",
        ] {
            assert!(value.get(key).is_some(), "missing {key}");
        }
    }
}
