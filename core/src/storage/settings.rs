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

    /// Every `(key, value)` whose key starts with `prefix`, in key order.
    pub fn settings_with_prefix(&self, prefix: &str) -> Result<Vec<(String, String)>> {
        // `substr` rather than LIKE, so `_` and `%` in the prefix match literally.
        self.with_conn(|c| {
            let mut stmt = c.prepare(
                "SELECT key, value FROM settings WHERE substr(key, 1, length(?1)) = ?1 ORDER BY key",
            )?;
            let rows = stmt.query_map([prefix], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect()
        })
        .with_context(|| format!("list settings {prefix:?}"))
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
    fn settings_list_by_literal_prefix() {
        let db = test_db();
        db.set_setting("viewed_files:PR_2", "b").unwrap();
        db.set_setting("viewed_files:PR_1", "a").unwrap();
        db.set_setting("viewedXfiles:PR_3", "c").unwrap();
        db.set_setting("theme", "dark").unwrap();
        assert_eq!(
            db.settings_with_prefix("viewed_files:").unwrap(),
            [
                ("viewed_files:PR_1".to_string(), "a".to_string()),
                ("viewed_files:PR_2".to_string(), "b".to_string())
            ]
        );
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
