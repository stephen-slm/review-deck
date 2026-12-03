use chrono::{Duration, Utc};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::Db;
use crate::Result;
use crate::error::DbContext;
use crate::time::GoTime;

/// How long a cached AI review stays valid.
pub const AI_REVIEW_TTL: Duration = Duration::days(7);

/// A cached AI review of a pull request.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AiReview {
    pub id: i64,
    pub pr_node_id: String,
    pub repo_owner: String,
    pub repo_name: String,
    pub pr_number: i64,
    pub review: String,
    pub cost: f64,
    pub duration_ms: i64,
    pub created_at: GoTime,
}

impl Db {
    /// Store the AI review for a PR, replacing any previous one and resetting its age.
    #[allow(clippy::too_many_arguments)]
    pub fn save_ai_review(
        &self,
        pr_node_id: &str,
        repo_owner: &str,
        repo_name: &str,
        pr_number: i64,
        review: &str,
        cost: f64,
        duration_ms: i64,
    ) -> Result<()> {
        self.with_conn(|c| {
            c.execute(
                "INSERT INTO ai_reviews (pr_node_id, repo_owner, repo_name, pr_number, review, cost, duration_ms, created_at)
                 VALUES (?, ?, ?, ?, ?, ?, ?, CURRENT_TIMESTAMP)
                 ON CONFLICT(pr_node_id) DO UPDATE SET
                     review = excluded.review,
                     cost = excluded.cost,
                     duration_ms = excluded.duration_ms,
                     created_at = CURRENT_TIMESTAMP",
                params![pr_node_id, repo_owner, repo_name, pr_number, review, cost, duration_ms],
            )
        })
        .context("save ai review")?;
        Ok(())
    }

    /// The cached AI review for a PR, or `None` if absent or older than [`AI_REVIEW_TTL`].
    pub fn get_ai_review(&self, pr_node_id: &str) -> Result<Option<AiReview>> {
        let found = self
            .with_conn(|c| {
                c.query_row(
                    "SELECT id, pr_node_id, repo_owner, repo_name, pr_number, review, cost, duration_ms, created_at
                     FROM ai_reviews WHERE pr_node_id = ?",
                    [pr_node_id],
                    |r| {
                        Ok(AiReview {
                            id: r.get(0)?,
                            pr_node_id: r.get(1)?,
                            repo_owner: r.get(2)?,
                            repo_name: r.get(3)?,
                            pr_number: r.get(4)?,
                            review: r.get(5)?,
                            cost: r.get(6)?,
                            duration_ms: r.get(7)?,
                            created_at: r.get(8)?,
                        })
                    },
                )
                .optional()
            })
            .context("get ai review")?;
        Ok(found.filter(|x| Utc::now() - x.created_at.0 <= AI_REVIEW_TTL))
    }

    /// When each of `pr_node_ids` that has a cached review within [`AI_REVIEW_TTL`] was
    /// reviewed, for the lists' AI indicator. One query per 500 IDs.
    pub fn ai_reviewed_at(
        &self,
        pr_node_ids: &[String],
    ) -> Result<std::collections::HashMap<String, GoTime>> {
        let mut found = std::collections::HashMap::new();
        for chunk in pr_node_ids.chunks(500) {
            let marks = vec!["?"; chunk.len()].join(",");
            let sql = format!(
                "SELECT pr_node_id, created_at FROM ai_reviews WHERE pr_node_id IN ({marks})"
            );
            let rows: Vec<(String, GoTime)> = self
                .with_conn(|c| {
                    let mut stmt = c.prepare(&sql)?;
                    stmt.query_map(rusqlite::params_from_iter(chunk.iter()), |r| {
                        Ok((r.get(0)?, r.get(1)?))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()
                })
                .context("ai reviewed at")?;
            let now = Utc::now();
            found.extend(
                rows.into_iter()
                    .filter(|(_, at)| now - at.0 <= AI_REVIEW_TTL),
            );
        }
        Ok(found)
    }

    pub fn delete_ai_review(&self, pr_node_id: &str) -> Result<()> {
        self.with_conn(|c| c.execute("DELETE FROM ai_reviews WHERE pr_node_id = ?", [pr_node_id]))
            .context("delete ai review")?;
        Ok(())
    }

    /// Remove AI reviews older than seven days.
    pub fn delete_expired_ai_reviews(&self) -> Result<()> {
        self.with_conn(|c| {
            c.execute(
                "DELETE FROM ai_reviews WHERE created_at < datetime('now', '-7 days')",
                [],
            )
        })
        .context("delete expired ai reviews")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::storage::test_db;

    #[test]
    fn ai_reviewed_at_lists_only_cached_unexpired_reviews() {
        let db = test_db();
        db.save_ai_review("PR_1", "acme", "app", 1, "r", 0., 1)
            .unwrap();
        db.save_ai_review("PR_OLD", "acme", "app", 2, "r", 0., 1)
            .unwrap();
        db.with_conn(|c| {
            c.execute(
                "UPDATE ai_reviews SET created_at = datetime('now', '-8 days') WHERE pr_node_id = 'PR_OLD'",
                [],
            )
        })
        .unwrap();
        let ids: Vec<String> = ["PR_1", "PR_OLD", "PR_NONE"].map(String::from).into();
        let found = db.ai_reviewed_at(&ids).unwrap();
        assert_eq!(found.keys().collect::<Vec<_>>(), [&"PR_1".to_string()]);
        assert!(chrono::Utc::now() - found["PR_1"].0 < chrono::Duration::minutes(1));
        assert!(db.ai_reviewed_at(&[]).unwrap().is_empty());

        // More IDs than one query takes.
        let many: Vec<String> = (0..1200)
            .map(|i| format!("X{i}"))
            .chain(["PR_1".to_string()])
            .collect();
        assert_eq!(db.ai_reviewed_at(&many).unwrap().len(), 1);
    }

    #[test]
    fn ai_review_save_get_delete_expiry() {
        let db = test_db();
        assert_eq!(db.get_ai_review("PR_1").unwrap(), None);

        db.save_ai_review("PR_1", "acme", "app", 7, "first", 0.1, 100)
            .unwrap();
        db.save_ai_review("PR_1", "acme", "app", 7, "second", 0.2, 200)
            .unwrap();
        let got = db.get_ai_review("PR_1").unwrap().unwrap();
        assert_eq!(
            (
                got.review.as_str(),
                got.cost,
                got.duration_ms,
                got.pr_number
            ),
            ("second", 0.2, 200, 7)
        );

        db.delete_ai_review("PR_1").unwrap();
        assert_eq!(db.get_ai_review("PR_1").unwrap(), None);

        db.save_ai_review("PR_old", "acme", "app", 8, "stale", 0.0, 0)
            .unwrap();
        db.save_ai_review("PR_new", "acme", "app", 9, "fresh", 0.0, 0)
            .unwrap();
        db.conn()
            .execute("UPDATE ai_reviews SET created_at = datetime('now', '-8 days') WHERE pr_node_id = 'PR_old'", [])
            .unwrap();
        assert_eq!(
            db.get_ai_review("PR_old").unwrap(),
            None,
            "expired after 7 days"
        );

        db.delete_expired_ai_reviews().unwrap();
        let remaining: i64 = db
            .conn()
            .query_row("SELECT COUNT(*) FROM ai_reviews", [], |r| r.get(0))
            .unwrap();
        assert_eq!(remaining, 1);
        assert!(db.get_ai_review("PR_new").unwrap().is_some());
    }
}
