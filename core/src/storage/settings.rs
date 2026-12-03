use rusqlite::OptionalExtension;

use super::{Db, query_column};
use crate::Result;
use crate::error::DbContext;

impl Db {
    /// A setting's value, or `None` when unset (Go returns `sql.ErrNoRows` here).
    pub fn get_setting(&self, key: &str) -> Result<Option<String>> {
        self.with_conn(|c| {
            c.query_row("SELECT value FROM settings WHERE key = ?", [key], |r| {
                r.get(0)
            })
            .optional()
        })
        .with_context(|| format!("get setting {key:?}"))
    }

    /// Store a setting, replacing any existing value.
    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.with_conn(|c| {
            c.execute(
                "INSERT INTO settings (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                [key, value],
            )
        })
        .with_context(|| format!("set setting {key:?}"))?;
        Ok(())
    }

    pub fn delete_setting(&self, key: &str) -> Result<()> {
        self.with_conn(|c| c.execute("DELETE FROM settings WHERE key = ?", [key]))
            .with_context(|| format!("delete setting {key:?}"))?;
        Ok(())
    }

    /// Enabled tracked organizations.
    pub fn get_tracked_orgs(&self) -> Result<Vec<String>> {
        self.with_conn(|c| {
            query_column(c, "SELECT org_name FROM tracked_orgs WHERE enabled = 1", [])
        })
        .context("get tracked orgs")
    }

    /// Track an organization, re-enabling it if it was removed.
    pub fn add_tracked_org(&self, org: &str) -> Result<()> {
        self.with_conn(|c| {
            c.execute(
                "INSERT INTO tracked_orgs (org_name) VALUES (?) ON CONFLICT(org_name) DO UPDATE SET enabled = 1",
                [org],
            )
        })
        .context("add tracked org")?;
        Ok(())
    }

    /// Disable tracking for an organization (the row is kept).
    pub fn remove_tracked_org(&self, org: &str) -> Result<()> {
        self.with_conn(|c| {
            c.execute(
                "UPDATE tracked_orgs SET enabled = 0 WHERE org_name = ?",
                [org],
            )
        })
        .context("remove tracked org")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::storage::test_db;

    #[test]
    fn settings_round_trip() {
        let db = test_db();
        assert_eq!(db.get_setting("theme").unwrap(), None);
        db.set_setting("theme", "dark").unwrap();
        db.set_setting("theme", "light").unwrap();
        assert_eq!(db.get_setting("theme").unwrap().as_deref(), Some("light"));
        db.delete_setting("theme").unwrap();
        assert_eq!(db.get_setting("theme").unwrap(), None);
    }

    #[test]
    fn tracked_orgs_round_trip() {
        let db = test_db();
        db.add_tracked_org("acme").unwrap();
        db.add_tracked_org("globex").unwrap();
        db.remove_tracked_org("acme").unwrap();
        assert_eq!(db.get_tracked_orgs().unwrap(), vec!["globex"]);
        db.add_tracked_org("acme").unwrap();
        assert_eq!(db.get_tracked_orgs().unwrap(), vec!["acme", "globex"]);
    }
}
