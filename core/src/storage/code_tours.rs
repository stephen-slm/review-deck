use rusqlite::{OptionalExtension, params};

use super::Db;
use crate::Result;
use crate::error::DbContext;
use crate::time::GoTime;

/// A cached AI-generated code tour of a pull request.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CodeTour {
    pub id: i64,
    pub pr_node_id: String,
    pub repo_owner: String,
    pub repo_name: String,
    pub pr_number: i64,
    /// The tour as a JSON string.
    pub tour: String,
    pub cost: f64,
    pub duration_ms: i64,
    /// GraphQL node ID of the PR comment hosting this tour, if posted.
    pub tour_comment_node_id: String,
    pub created_at: GoTime,
}

impl Db {
    /// Store a code tour. `tour_comment_node_id` survives regeneration so re-posting
    /// updates the existing PR comment.
    #[allow(clippy::too_many_arguments)]
    pub fn save_code_tour(
        &self,
        pr_node_id: &str,
        repo_owner: &str,
        repo_name: &str,
        pr_number: i64,
        tour: &str,
        cost: f64,
        duration_ms: i64,
    ) -> Result<()> {
        self.with_conn(|c| {
            c.execute(
                "INSERT INTO code_tours (pr_node_id, repo_owner, repo_name, pr_number, tour, cost, duration_ms)
                 VALUES (?, ?, ?, ?, ?, ?, ?)
                 ON CONFLICT(pr_node_id) DO UPDATE SET
                     tour = excluded.tour,
                     cost = excluded.cost,
                     duration_ms = excluded.duration_ms,
                     created_at = CURRENT_TIMESTAMP",
                params![pr_node_id, repo_owner, repo_name, pr_number, tour, cost, duration_ms],
            )
        })
        .context("save code tour")?;
        Ok(())
    }

    /// The cached code tour for a PR if it is less than seven days old.
    pub fn get_code_tour(&self, pr_node_id: &str) -> Result<Option<CodeTour>> {
        self.with_conn(|c| {
            c.query_row(
                "SELECT id, pr_node_id, repo_owner, repo_name, pr_number, tour, cost, duration_ms, tour_comment_node_id, created_at
                 FROM code_tours
                 WHERE pr_node_id = ? AND created_at > datetime('now', '-7 days')",
                [pr_node_id],
                |r| {
                    Ok(CodeTour {
                        id: r.get(0)?,
                        pr_node_id: r.get(1)?,
                        repo_owner: r.get(2)?,
                        repo_name: r.get(3)?,
                        pr_number: r.get(4)?,
                        tour: r.get(5)?,
                        cost: r.get(6)?,
                        duration_ms: r.get(7)?,
                        tour_comment_node_id: r.get(8)?,
                        created_at: r.get(9)?,
                    })
                },
            )
            .optional()
        })
        .context("get code tour")
    }

    /// Record the PR comment hosting a cached tour, so later posts update it.
    pub fn set_code_tour_comment_id(&self, pr_node_id: &str, comment_id: &str) -> Result<()> {
        self.with_conn(|c| {
            c.execute(
                "UPDATE code_tours SET tour_comment_node_id = ? WHERE pr_node_id = ?",
                [comment_id, pr_node_id],
            )
        })
        .context("set code tour comment id")?;
        Ok(())
    }

    pub fn delete_code_tour(&self, pr_node_id: &str) -> Result<()> {
        self.with_conn(|c| c.execute("DELETE FROM code_tours WHERE pr_node_id = ?", [pr_node_id]))
            .context("delete code tour")?;
        Ok(())
    }

    /// Remove code tours seven or more days old.
    pub fn delete_expired_code_tours(&self) -> Result<()> {
        self.with_conn(|c| {
            c.execute(
                "DELETE FROM code_tours WHERE created_at <= datetime('now', '-7 days')",
                [],
            )
        })
        .context("delete expired code tours")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::storage::test_db;

    #[test]
    fn code_tour_save_get_delete_expiry() {
        let db = test_db();
        db.save_code_tour("PR_1", "acme", "app", 7, r#"{"steps":[]}"#, 0.1, 100)
            .unwrap();
        db.set_code_tour_comment_id("PR_1", "IC_1").unwrap();
        db.save_code_tour("PR_1", "acme", "app", 7, r#"{"steps":[1]}"#, 0.2, 200)
            .unwrap();

        let tour = db.get_code_tour("PR_1").unwrap().unwrap();
        assert_eq!(tour.tour, r#"{"steps":[1]}"#);
        assert_eq!(
            tour.tour_comment_node_id, "IC_1",
            "comment id survives regeneration"
        );

        db.save_code_tour("PR_old", "acme", "app", 8, "{}", 0.0, 0)
            .unwrap();
        db.conn()
            .execute("UPDATE code_tours SET created_at = datetime('now', '-8 days') WHERE pr_node_id = 'PR_old'", [])
            .unwrap();
        assert_eq!(
            db.get_code_tour("PR_old").unwrap(),
            None,
            "expired after 7 days"
        );
        db.delete_expired_code_tours().unwrap();
        let count: i64 = db
            .conn()
            .query_row("SELECT COUNT(*) FROM code_tours", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1);

        db.delete_code_tour("PR_1").unwrap();
        assert_eq!(db.get_code_tour("PR_1").unwrap(), None);
    }
}
