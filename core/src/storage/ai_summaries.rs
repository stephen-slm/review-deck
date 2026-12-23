use chrono::{Duration, Utc};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::Db;
use crate::Result;
use crate::error::DbContext;
use crate::time::GoTime;

/// How long a cached AI summary stays valid.
pub const AI_SUMMARY_TTL: Duration = Duration::days(7);

/// A cached AI summary of a pull request.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AiSummary {
    pub id: i64,
    pub pr_node_id: String,
    pub repo_owner: String,
    pub repo_name: String,
    pub pr_number: i64,
    pub summary: String,
    pub cost: f64,
    pub duration_ms: i64,
    pub created_at: GoTime,
}

impl Db {
    /// Store the AI summary for a PR, replacing any previous one and resetting its age.
    #[allow(clippy::too_many_arguments)]
    pub fn save_ai_summary(
        &self,
        pr_node_id: &str,
        repo_owner: &str,
        repo_name: &str,
        pr_number: i64,
        summary: &str,
        cost: f64,
        duration_ms: i64,
    ) -> Result<()> {
        self.with_conn(|c| {
            c.execute(
                "INSERT INTO ai_summaries (pr_node_id, repo_owner, repo_name, pr_number, summary, cost, duration_ms, created_at)
                 VALUES (?, ?, ?, ?, ?, ?, ?, CURRENT_TIMESTAMP)
                 ON CONFLICT(pr_node_id) DO UPDATE SET
                     summary = excluded.summary,
                     cost = excluded.cost,
                     duration_ms = excluded.duration_ms,
                     created_at = CURRENT_TIMESTAMP",
                params![pr_node_id, repo_owner, repo_name, pr_number, summary, cost, duration_ms],
            )
        })
        .context("save ai summary")?;
        Ok(())
    }

    /// The cached AI summary for a PR, or `None` if absent or older than [`AI_SUMMARY_TTL`].
    pub fn get_ai_summary(&self, pr_node_id: &str) -> Result<Option<AiSummary>> {
        let found = self
            .with_conn(|c| {
                c.query_row(
                    "SELECT id, pr_node_id, repo_owner, repo_name, pr_number, summary, cost, duration_ms, created_at
                     FROM ai_summaries WHERE pr_node_id = ?",
                    [pr_node_id],
                    |r| {
                        Ok(AiSummary {
                            id: r.get(0)?,
                            pr_node_id: r.get(1)?,
                            repo_owner: r.get(2)?,
                            repo_name: r.get(3)?,
                            pr_number: r.get(4)?,
                            summary: r.get(5)?,
                            cost: r.get(6)?,
                            duration_ms: r.get(7)?,
                            created_at: r.get(8)?,
                        })
                    },
                )
                .optional()
            })
            .context("get ai summary")?;
        Ok(found.filter(|x| Utc::now() - x.created_at.0 <= AI_SUMMARY_TTL))
    }

    pub fn delete_ai_summary(&self, pr_node_id: &str) -> Result<()> {
        self.with_conn(|c| {
            c.execute(
                "DELETE FROM ai_summaries WHERE pr_node_id = ?",
                [pr_node_id],
            )
        })
        .context("delete ai summary")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::storage::test_db;

    #[test]
    fn ai_summary_save_get_delete_expiry() {
        let db = test_db();
        db.save_ai_summary("PR_1", "acme", "app", 7, "first", 0.1, 100)
            .unwrap();
        db.save_ai_summary("PR_1", "acme", "app", 7, "second", 0.2, 200)
            .unwrap();
        assert_eq!(
            db.get_ai_summary("PR_1").unwrap().unwrap().summary,
            "second"
        );

        db.conn()
            .execute(
                "UPDATE ai_summaries SET created_at = datetime('now', '-8 days')",
                [],
            )
            .unwrap();
        assert_eq!(
            db.get_ai_summary("PR_1").unwrap(),
            None,
            "expired after 7 days"
        );

        // Saving again refreshes the age.
        db.save_ai_summary("PR_1", "acme", "app", 7, "third", 0.0, 0)
            .unwrap();
        assert_eq!(db.get_ai_summary("PR_1").unwrap().unwrap().summary, "third");

        db.delete_ai_summary("PR_1").unwrap();
        assert_eq!(db.get_ai_summary("PR_1").unwrap(), None);
    }
}
