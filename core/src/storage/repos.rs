use rusqlite::{OptionalExtension, Row};
use serde::{Deserialize, Serialize};

use super::{Db, query_column};
use crate::error::DbContext;
use crate::time::GoTime;
use crate::{Error, Result};

/// A local Git checkout linked to a GitHub repository.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackedRepo {
    pub id: i64,
    pub local_path: String,
    pub repo_owner: String,
    pub repo_name: String,
    #[serde(rename = "remoteURL")]
    pub remote_url: String,
    pub enabled: bool,
    pub created_at: GoTime,
}

const SELECT: &str = "SELECT id, local_path, repo_owner, repo_name, remote_url, enabled, created_at FROM tracked_repos";

fn from_row(r: &Row<'_>) -> rusqlite::Result<TrackedRepo> {
    Ok(TrackedRepo {
        id: r.get(0)?,
        local_path: r.get(1)?,
        repo_owner: r.get(2)?,
        repo_name: r.get(3)?,
        remote_url: r.get(4)?,
        enabled: r.get(5)?,
        // Nullable column; Go would fail to scan NULL, we fall back to the zero time.
        created_at: r.get::<_, Option<GoTime>>(6)?.unwrap_or_default(),
    })
}

impl Db {
    /// Track a repository. An existing owner/name is re-enabled with the new path and URL.
    pub fn insert_tracked_repo(
        &self,
        local_path: &str,
        repo_owner: &str,
        repo_name: &str,
        remote_url: &str,
    ) -> Result<TrackedRepo> {
        self.with_conn(|c| {
            c.execute(
                "INSERT INTO tracked_repos (local_path, repo_owner, repo_name, remote_url, enabled)
                 VALUES (?, ?, ?, ?, 1)
                 ON CONFLICT(repo_owner, repo_name) DO UPDATE SET
                     local_path = excluded.local_path,
                     remote_url = excluded.remote_url,
                     enabled    = 1",
                [local_path, repo_owner, repo_name, remote_url],
            )
        })
        .context("insert tracked repo")?;
        // Go builds the struct from LastInsertId; reading the row back is exact for both
        // inserts and upserts.
        self.get_tracked_repo_by_owner_name(repo_owner, repo_name)?
            .ok_or(Error::NotFound)
    }

    /// Enabled tracked repositories ordered by owner and name.
    pub fn get_tracked_repos(&self) -> Result<Vec<TrackedRepo>> {
        self.with_conn(|c| {
            let mut stmt = c.prepare(&format!(
                "{SELECT} WHERE enabled = 1 ORDER BY repo_owner, repo_name"
            ))?;
            let rows = stmt.query_map([], from_row)?;
            rows.collect()
        })
        .context("get tracked repos")
    }

    pub fn get_tracked_repo_by_id(&self, id: i64) -> Result<Option<TrackedRepo>> {
        self.with_conn(|c| {
            c.query_row(&format!("{SELECT} WHERE id = ?"), [id], from_row)
                .optional()
        })
        .with_context(|| format!("get tracked repo {id}"))
    }

    pub fn get_tracked_repo_by_owner_name(
        &self,
        owner: &str,
        name: &str,
    ) -> Result<Option<TrackedRepo>> {
        self.with_conn(|c| {
            c.query_row(
                &format!("{SELECT} WHERE repo_owner = ? AND repo_name = ?"),
                [owner, name],
                from_row,
            )
            .optional()
        })
        .with_context(|| format!("get tracked repo {owner}/{name}"))
    }

    /// Soft-delete a tracked repository.
    pub fn disable_tracked_repo(&self, id: i64) -> Result<()> {
        self.with_conn(|c| c.execute("UPDATE tracked_repos SET enabled = 0 WHERE id = ?", [id]))
            .with_context(|| format!("disable tracked repo {id}"))?;
        Ok(())
    }

    /// Distinct owners across enabled tracked repositories.
    pub fn get_unique_repo_owners(&self) -> Result<Vec<String>> {
        self.with_conn(|c| {
            query_column(
                c,
                "SELECT DISTINCT repo_owner FROM tracked_repos WHERE enabled = 1 ORDER BY repo_owner",
                [],
            )
        })
        .context("get unique repo owners")
    }
}

#[cfg(test)]
mod tests {
    use crate::storage::test_db;

    #[test]
    fn tracked_repos_round_trip() {
        let db = test_db();
        let pax = db
            .insert_tracked_repo("/src/pax", "paxos", "pax", "git@a")
            .unwrap();
        db.insert_tracked_repo("/src/infra", "acme", "infra", "git@b")
            .unwrap();
        assert!(pax.enabled);
        assert!(!crate::time::is_go_zero(&pax.created_at));

        db.disable_tracked_repo(pax.id).unwrap();
        assert_eq!(db.get_unique_repo_owners().unwrap(), vec!["acme"]);

        let again = db
            .insert_tracked_repo("/new/pax", "paxos", "pax", "git@c")
            .unwrap();
        assert_eq!(again.id, pax.id);
        assert_eq!(again.local_path, "/new/pax");
        assert_eq!(
            db.get_tracked_repo_by_id(pax.id)
                .unwrap()
                .unwrap()
                .remote_url,
            "git@c"
        );

        let names: Vec<_> = db
            .get_tracked_repos()
            .unwrap()
            .into_iter()
            .map(|r| r.repo_owner)
            .collect();
        assert_eq!(names, vec!["acme", "paxos"]);
        assert_eq!(db.get_tracked_repo_by_id(999).unwrap(), None);
    }
}
