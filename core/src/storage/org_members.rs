use chrono::{DateTime, Utc};
use rusqlite::{Row, params};

use super::Db;
use crate::Result;
use crate::error::DbContext;
use crate::github::models::User;
use crate::time::{GoTime, sql_string_local};

fn user_from_row(r: &Row<'_>) -> rusqlite::Result<User> {
    Ok(User {
        node_id: r.get(0)?,
        login: r.get(1)?,
        name: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
        avatar_url: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
    })
}

impl Db {
    /// Replace an org's cached members in one transaction.
    pub fn upsert_org_members(&self, org: &str, members: &[User]) -> Result<()> {
        // Go writes `time.Now()`, i.e. local time.
        let now = sql_string_local(&Utc::now());
        self.with_conn(|c| {
            let tx = c.transaction()?;
            tx.execute("DELETE FROM org_members WHERE org_name = ?", [org])?;
            {
                let mut stmt = tx.prepare(
                    "INSERT INTO org_members (node_id, org_name, login, name, avatar_url, synced_at) VALUES (?, ?, ?, ?, ?, ?)",
                )?;
                for m in members {
                    stmt.execute(params![m.node_id, org, m.login, m.name, m.avatar_url, now])?;
                }
            }
            tx.commit()
        })
        .with_context(|| format!("upsert org members for {org}"))
    }

    /// All cached members for an org, ordered by login.
    pub fn get_org_members(&self, org: &str) -> Result<Vec<User>> {
        self.with_conn(|c| {
            let mut stmt = c.prepare(
                "SELECT node_id, login, name, avatar_url FROM org_members WHERE org_name = ? ORDER BY login ASC",
            )?;
            let rows = stmt.query_map([org], user_from_row)?;
            rows.collect()
        })
        .context("get org members")
    }

    /// Up to 20 members whose login or name contains `query` (ASCII case-insensitive,
    /// SQLite `LIKE`), ordered by login.
    pub fn search_org_members(&self, org: &str, query: &str) -> Result<Vec<User>> {
        let pattern = format!("%{query}%");
        self.with_conn(|c| {
            let mut stmt = c.prepare(
                "SELECT node_id, login, name, avatar_url FROM org_members
                 WHERE org_name = ? AND (login LIKE ? OR name LIKE ?)
                 ORDER BY login ASC LIMIT 20",
            )?;
            let rows = stmt.query_map([org, &pattern, &pattern], user_from_row)?;
            rows.collect()
        })
        .context("search org members")
    }

    /// When an org's member cache was last synced, or `None` if nothing is cached.
    pub fn get_org_members_synced_at(&self, org: &str) -> Result<Option<DateTime<Utc>>> {
        let synced: Option<GoTime> = self
            .with_conn(|c| {
                c.query_row(
                    "SELECT MAX(synced_at) FROM org_members WHERE org_name = ?",
                    [org],
                    |r| r.get(0),
                )
            })
            .context("get org members synced at")?;
        Ok(synced.map(|t| t.0))
    }

    pub fn get_org_member_count(&self, org: &str) -> Result<i64> {
        self.with_conn(|c| {
            c.query_row(
                "SELECT COUNT(*) FROM org_members WHERE org_name = ?",
                [org],
                |r| r.get(0),
            )
        })
        .context("get org member count")
    }
}

#[cfg(test)]
mod tests {
    use chrono::{Duration, Utc};

    use crate::github::models::User;
    use crate::storage::test_db;

    fn user(login: &str, name: &str) -> User {
        User {
            node_id: format!("U_{login}"),
            login: login.into(),
            name: name.into(),
            avatar_url: String::new(),
        }
    }

    #[test]
    fn org_member_search() {
        let db = test_db();
        assert_eq!(db.get_org_members_synced_at("acme").unwrap(), None);

        let members: Vec<User> = (0..25)
            .map(|i| user(&format!("dev{i:02}"), "Dev"))
            .chain([user("alice", "Alice Smith"), user("bob", "Robert Jones")])
            .collect();
        db.upsert_org_members("acme", &members).unwrap();
        db.upsert_org_members("globex", &[user("smithy", "")])
            .unwrap();

        let logins = |q: &str| -> Vec<String> {
            db.search_org_members("acme", q)
                .unwrap()
                .into_iter()
                .map(|u| u.login)
                .collect()
        };
        assert_eq!(
            logins("SMITH"),
            ["alice"],
            "matches name, case-insensitive, scoped to org"
        );
        assert_eq!(logins("rob"), ["bob"]);
        assert_eq!(logins("dev").len(), 20, "limited to 20");
        assert_eq!(db.get_org_member_count("acme").unwrap(), 27);
        assert_eq!(db.get_org_members("acme").unwrap()[0].login, "alice");

        let synced = db.get_org_members_synced_at("acme").unwrap().unwrap();
        let stored: String = db
            .conn()
            .query_row("SELECT synced_at FROM org_members LIMIT 1", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(
            stored,
            crate::time::sql_string_local(&synced),
            "local time, as Go writes"
        );
        assert!((Utc::now() - synced) < Duration::seconds(5));

        db.upsert_org_members("acme", &[user("carol", "Carol")])
            .unwrap();
        assert_eq!(
            db.get_org_member_count("acme").unwrap(),
            1,
            "replaces the cache"
        );
    }
}
