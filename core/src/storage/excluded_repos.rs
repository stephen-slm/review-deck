use super::{Db, query_column};
use crate::Result;
use crate::error::DbContext;

impl Db {
    /// Excluded repository names for an org, sorted.
    pub fn get_excluded_repos(&self, org: &str) -> Result<Vec<String>> {
        self.with_conn(|c| {
            query_column(
                c,
                "SELECT repo_name FROM excluded_repos WHERE org_name = ? ORDER BY repo_name",
                [org],
            )
        })
        .context("query excluded repos")
    }

    pub fn add_excluded_repo(&self, org: &str, repo: &str) -> Result<()> {
        self.with_conn(|c| {
            c.execute(
                "INSERT INTO excluded_repos (org_name, repo_name) VALUES (?, ?) ON CONFLICT(org_name, repo_name) DO NOTHING",
                [org, repo],
            )
        })
        .context("insert excluded repo")?;
        Ok(())
    }

    pub fn remove_excluded_repo(&self, org: &str, repo: &str) -> Result<()> {
        self.with_conn(|c| {
            c.execute(
                "DELETE FROM excluded_repos WHERE org_name = ? AND repo_name = ?",
                [org, repo],
            )
        })
        .context("delete excluded repo")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::storage::test_db;

    #[test]
    fn excluded_repos_round_trip() {
        let db = test_db();
        db.add_excluded_repo("acme", "zeta").unwrap();
        db.add_excluded_repo("acme", "alpha").unwrap();
        db.add_excluded_repo("acme", "alpha").unwrap();
        db.add_excluded_repo("globex", "beta").unwrap();
        assert_eq!(db.get_excluded_repos("acme").unwrap(), ["alpha", "zeta"]);
        db.remove_excluded_repo("acme", "zeta").unwrap();
        assert_eq!(db.get_excluded_repos("acme").unwrap(), ["alpha"]);
    }
}
