use rusqlite::params;
use serde::{Deserialize, Serialize};

use super::Db;
use crate::Result;
use crate::error::DbContext;
use crate::time::GoTime;

/// A prioritised user or team for review triage.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewPriority {
    pub id: i64,
    pub org_name: String,
    pub name: String,
    /// "user" or "team".
    #[serde(rename = "type")]
    pub kind: String,
    pub priority: i64,
    pub created_at: GoTime,
}

impl Db {
    /// An org's review priorities, highest priority first.
    pub fn get_review_priorities(&self, org: &str) -> Result<Vec<ReviewPriority>> {
        self.with_conn(|c| {
            let mut stmt = c.prepare(
                "SELECT id, org_name, name, type, priority, created_at FROM review_priorities WHERE org_name = ? ORDER BY priority DESC",
            )?;
            let rows = stmt.query_map([org], |r| {
                Ok(ReviewPriority {
                    id: r.get(0)?,
                    org_name: r.get(1)?,
                    name: r.get(2)?,
                    kind: r.get(3)?,
                    priority: r.get(4)?,
                    created_at: r.get(5)?,
                })
            })?;
            rows.collect()
        })
        .context("query review priorities")
    }

    /// Add an entry at the top (max + 1). An existing entry is left unchanged.
    pub fn add_review_priority(&self, org: &str, name: &str, kind: &str) -> Result<()> {
        let max: i64 = self
            .with_conn(|c| {
                c.query_row(
                    "SELECT COALESCE(MAX(priority), 0) FROM review_priorities WHERE org_name = ?",
                    [org],
                    |r| r.get(0),
                )
            })
            .context("get max priority")?;
        self.with_conn(|c| {
            c.execute(
                "INSERT INTO review_priorities (org_name, name, type, priority) VALUES (?, ?, ?, ?) ON CONFLICT(org_name, name, type) DO NOTHING",
                params![org, name, kind, max + 1],
            )
        })
        .context("insert review priority")?;
        Ok(())
    }

    pub fn remove_review_priority(&self, org: &str, name: &str, kind: &str) -> Result<()> {
        self.with_conn(|c| {
            c.execute(
                "DELETE FROM review_priorities WHERE org_name = ? AND name = ? AND type = ?",
                [org, name, kind],
            )
        })
        .context("delete review priority")?;
        Ok(())
    }

    pub fn update_review_priority_order(
        &self,
        org: &str,
        name: &str,
        kind: &str,
        priority: i64,
    ) -> Result<()> {
        self.with_conn(|c| {
            c.execute(
                "UPDATE review_priorities SET priority = ? WHERE org_name = ? AND name = ? AND type = ?",
                params![priority, org, name, kind],
            )
        })
        .context("update review priority order")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::storage::test_db;

    fn order(db: &crate::storage::Db) -> Vec<(String, i64)> {
        db.get_review_priorities("acme")
            .unwrap()
            .into_iter()
            .map(|p| (p.name, p.priority))
            .collect()
    }

    #[test]
    fn priorities_order() {
        let db = test_db();
        db.add_review_priority("acme", "alice", "user").unwrap();
        db.add_review_priority("acme", "web", "team").unwrap();
        db.add_review_priority("acme", "alice", "user").unwrap(); // no-op
        assert_eq!(order(&db), [("web".into(), 2), ("alice".into(), 1)]);

        db.update_review_priority_order("acme", "alice", "user", 5)
            .unwrap();
        assert_eq!(order(&db), [("alice".into(), 5), ("web".into(), 2)]);
        assert_eq!(db.get_review_priorities("acme").unwrap()[1].kind, "team");

        db.remove_review_priority("acme", "alice", "user").unwrap();
        assert_eq!(order(&db), [("web".into(), 2)]);
        assert!(
            db.add_review_priority("acme", "x", "bogus").is_err(),
            "type CHECK constraint"
        );
    }
}
