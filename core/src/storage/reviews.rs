use super::Db;
use crate::Result;
use crate::error::DbContext;
use crate::github::models::Review;

impl Db {
    /// Reviews stored for a pull request, newest first.
    pub fn get_reviews_for_pr(&self, pr_node_id: &str) -> Result<Vec<Review>> {
        self.with_conn(|c| {
            let mut stmt = c.prepare(
                "SELECT id, author_login, author_avatar, state, body, submitted_at, commit_oid FROM reviews WHERE pr_node_id = ? ORDER BY submitted_at DESC",
            )?;
            let rows = stmt.query_map([pr_node_id], |r| {
                Ok(Review {
                    id: r.get(0)?,
                    author: r.get(1)?,
                    author_avatar: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    state: r.get(3)?,
                    body: r.get::<_, Option<String>>(4)?.unwrap_or_default(),
                    submitted_at: r.get(5)?,
                    commit_oid: r.get(6)?,
                })
            })?;
            rows.collect()
        })
        .context("query reviews")
    }
}
