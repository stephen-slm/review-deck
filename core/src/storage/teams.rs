use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use super::{Db, query_column};
use crate::Result;
use crate::error::DbContext;
use crate::github::models::Team;

/// A team the user can enable or disable for review tracking.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackedTeam {
    pub org_name: String,
    pub team_slug: String,
    pub team_name: String,
    pub enabled: bool,
}

impl Db {
    /// Insert or rename an org's teams. New teams start enabled; existing ones keep their state.
    pub fn upsert_tracked_teams(&self, org: &str, teams: &[Team]) -> Result<()> {
        self.with_conn(|c| {
            let tx = c.transaction()?;
            {
                let mut stmt = tx.prepare(
                    "INSERT INTO tracked_teams (org_name, team_slug, team_name, enabled)
                     VALUES (?, ?, ?, 1)
                     ON CONFLICT(org_name, team_slug) DO UPDATE SET team_name = excluded.team_name",
                )?;
                for t in teams {
                    stmt.execute([org, &t.slug, &t.name])?;
                }
            }
            tx.commit()
        })
        .context("upsert tracked teams")
    }

    /// All tracked teams for an org, ordered by name.
    pub fn get_tracked_teams(&self, org: &str) -> Result<Vec<TrackedTeam>> {
        self.with_conn(|c| {
            let mut stmt = c.prepare(
                "SELECT org_name, team_slug, team_name, enabled FROM tracked_teams WHERE org_name = ? ORDER BY team_name ASC",
            )?;
            let rows = stmt.query_map([org], |r| {
                Ok(TrackedTeam {
                    org_name: r.get(0)?,
                    team_slug: r.get(1)?,
                    team_name: r.get(2)?,
                    enabled: r.get::<_, i64>(3)? == 1,
                })
            })?;
            rows.collect()
        })
        .context("get tracked teams")
    }

    /// Slugs of an org's enabled teams, ordered by team name.
    pub fn get_enabled_team_slugs(&self, org: &str) -> Result<Vec<String>> {
        self.with_conn(|c| {
            query_column(
                c,
                "SELECT team_slug FROM tracked_teams WHERE org_name = ? AND enabled = 1 ORDER BY team_name ASC",
                [org],
            )
        })
        .context("get enabled teams")
    }

    /// Slugs of disabled teams across all orgs.
    pub fn get_disabled_team_slugs(&self) -> Result<HashSet<String>> {
        let slugs: Vec<String> = self
            .with_conn(|c| {
                query_column(
                    c,
                    "SELECT team_slug FROM tracked_teams WHERE enabled = 0",
                    [],
                )
            })
            .context("get disabled teams")?;
        Ok(slugs.into_iter().collect())
    }

    pub fn set_team_enabled(&self, org: &str, slug: &str, enabled: bool) -> Result<()> {
        self.with_conn(|c| {
            c.execute(
                "UPDATE tracked_teams SET enabled = ? WHERE org_name = ? AND team_slug = ?",
                rusqlite::params![i64::from(enabled), org, slug],
            )
        })
        .context("set team enabled")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::github::models::Team;
    use crate::storage::test_db;

    fn team(slug: &str, name: &str) -> Team {
        Team {
            slug: slug.into(),
            name: name.into(),
        }
    }

    #[test]
    fn teams_enable_disable() {
        let db = test_db();
        db.upsert_tracked_teams("acme", &[team("web", "Web"), team("api", "API")])
            .unwrap();
        db.set_team_enabled("acme", "web", false).unwrap();

        // Re-syncing renames but keeps the disabled state.
        db.upsert_tracked_teams("acme", &[team("web", "Web Team"), team("ops", "Ops")])
            .unwrap();

        let teams = db.get_tracked_teams("acme").unwrap();
        let summary: Vec<_> = teams
            .iter()
            .map(|t| (t.team_name.as_str(), t.enabled))
            .collect();
        assert_eq!(summary, [("API", true), ("Ops", true), ("Web Team", false)]);
        assert_eq!(db.get_enabled_team_slugs("acme").unwrap(), ["api", "ops"]);
        assert_eq!(
            db.get_disabled_team_slugs().unwrap(),
            ["web".to_string()].into()
        );

        db.set_team_enabled("acme", "web", true).unwrap();
        assert!(db.get_disabled_team_slugs().unwrap().is_empty());
    }
}
