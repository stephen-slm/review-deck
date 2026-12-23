//! Schema migrations, identical to Go's `internal/storage/migrations.go`.
//!
//! Index 0 creates `schema_version`; every later index is recorded there once applied.
//! Statements and order must stay byte-for-byte in step with the Go build.

use super::Db;
use crate::error::DbContext;
use crate::{Error, Result};

pub(crate) const MIGRATIONS: &[&str] = &[
    // Migration 0: Create the schema version tracker.
    r#"CREATE TABLE IF NOT EXISTS schema_version (
		version INTEGER PRIMARY KEY
	)"#,
    // Migration 1: Core tables.
    r#"CREATE TABLE IF NOT EXISTS settings (
		key   TEXT PRIMARY KEY,
		value TEXT NOT NULL
	);

	CREATE TABLE IF NOT EXISTS tracked_orgs (
		id       INTEGER PRIMARY KEY AUTOINCREMENT,
		org_name TEXT NOT NULL UNIQUE,
		enabled  INTEGER DEFAULT 1
	);

	CREATE TABLE IF NOT EXISTS pull_requests (
		node_id         TEXT PRIMARY KEY,
		number          INTEGER NOT NULL,
		repo_owner      TEXT NOT NULL,
		repo_name       TEXT NOT NULL,
		title           TEXT NOT NULL,
		state           TEXT NOT NULL,
		author_login    TEXT NOT NULL,
		author_avatar   TEXT,
		is_draft        INTEGER DEFAULT 0,
		additions       INTEGER DEFAULT 0,
		deletions       INTEGER DEFAULT 0,
		changed_files   INTEGER DEFAULT 0,
		commits_count   INTEGER DEFAULT 0,
		mergeable       TEXT,
		review_decision TEXT,
		head_ref        TEXT,
		base_ref        TEXT,
		url             TEXT NOT NULL,
		body            TEXT,
		checks_status   TEXT,
		merged_by       TEXT,
		created_at      DATETIME NOT NULL,
		updated_at      DATETIME NOT NULL,
		merged_at       DATETIME,
		closed_at       DATETIME,
		last_synced_at  DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP
	);

	CREATE TABLE IF NOT EXISTS reviews (
		id           TEXT PRIMARY KEY,
		pr_node_id   TEXT NOT NULL REFERENCES pull_requests(node_id) ON DELETE CASCADE,
		author_login TEXT NOT NULL,
		author_avatar TEXT,
		state        TEXT NOT NULL,
		body         TEXT,
		submitted_at DATETIME NOT NULL
	);

	CREATE TABLE IF NOT EXISTS review_requests (
		id           INTEGER PRIMARY KEY AUTOINCREMENT,
		pr_node_id   TEXT NOT NULL REFERENCES pull_requests(node_id) ON DELETE CASCADE,
		reviewer     TEXT NOT NULL,
		reviewer_type TEXT NOT NULL
	);

	CREATE TABLE IF NOT EXISTS notifications (
		id         INTEGER PRIMARY KEY AUTOINCREMENT,
		pr_node_id TEXT REFERENCES pull_requests(node_id) ON DELETE SET NULL,
		event_type TEXT NOT NULL,
		title      TEXT NOT NULL,
		message    TEXT,
		read       INTEGER DEFAULT 0,
		created_at DATETIME DEFAULT CURRENT_TIMESTAMP
	);

	CREATE TABLE IF NOT EXISTS hooks (
		id            INTEGER PRIMARY KEY AUTOINCREMENT,
		name          TEXT NOT NULL,
		event_type    TEXT NOT NULL,
		action_type   TEXT NOT NULL,
		action_config TEXT NOT NULL,
		enabled       INTEGER DEFAULT 1,
		created_at    DATETIME DEFAULT CURRENT_TIMESTAMP
	);

	CREATE INDEX IF NOT EXISTS idx_pr_author ON pull_requests(author_login);
	CREATE INDEX IF NOT EXISTS idx_pr_state ON pull_requests(state);
	CREATE INDEX IF NOT EXISTS idx_pr_repo ON pull_requests(repo_owner, repo_name);
	CREATE INDEX IF NOT EXISTS idx_reviews_pr ON reviews(pr_node_id);
	CREATE INDEX IF NOT EXISTS idx_review_requests_pr ON review_requests(pr_node_id);
	CREATE INDEX IF NOT EXISTS idx_notifications_read ON notifications(read);"#,
    // Migration 2: Org members cache for reviewer assignment.
    r#"CREATE TABLE IF NOT EXISTS org_members (
		node_id    TEXT NOT NULL,
		org_name   TEXT NOT NULL,
		login      TEXT NOT NULL,
		name       TEXT,
		avatar_url TEXT,
		synced_at  DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
		PRIMARY KEY (org_name, login)
	);

	CREATE INDEX IF NOT EXISTS idx_org_members_org ON org_members(org_name);"#,
    // Migration 3: Tracked teams for team review request filtering.
    r#"CREATE TABLE IF NOT EXISTS tracked_teams (
		id        INTEGER PRIMARY KEY AUTOINCREMENT,
		org_name  TEXT NOT NULL,
		team_slug TEXT NOT NULL,
		team_name TEXT NOT NULL,
		enabled   INTEGER DEFAULT 1,
		UNIQUE(org_name, team_slug)
	);

	CREATE INDEX IF NOT EXISTS idx_tracked_teams_org ON tracked_teams(org_name);"#,
    // Migration 4: Priority reviewers for review request triage.
    r#"CREATE TABLE IF NOT EXISTS review_priorities (
		id         INTEGER PRIMARY KEY AUTOINCREMENT,
		org_name   TEXT NOT NULL,
		name       TEXT NOT NULL,
		type       TEXT NOT NULL CHECK(type IN ('user', 'team')),
		priority   INTEGER NOT NULL DEFAULT 0,
		created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
		UNIQUE(org_name, name, type)
	);

	CREATE INDEX IF NOT EXISTS idx_review_priorities_org ON review_priorities(org_name);"#,
    // Migration 5: Excluded repositories for per-org repo filtering.
    r#"CREATE TABLE IF NOT EXISTS excluded_repos (
		id        INTEGER PRIMARY KEY AUTOINCREMENT,
		org_name  TEXT NOT NULL,
		repo_name TEXT NOT NULL,
		UNIQUE(org_name, repo_name)
	);

	CREATE INDEX IF NOT EXISTS idx_excluded_repos_org ON excluded_repos(org_name);"#,
    // Migration 6: Metrics snapshots for trending dashboard.
    r#"CREATE TABLE IF NOT EXISTS metrics_snapshots (
		id                INTEGER PRIMARY KEY AUTOINCREMENT,
		recorded_at       DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
		open_prs          INTEGER NOT NULL DEFAULT 0,
		pending_reviews   INTEGER NOT NULL DEFAULT 0,
		team_reviews      INTEGER NOT NULL DEFAULT 0,
		reviewed_by_me    INTEGER NOT NULL DEFAULT 0,
		merged_14d        INTEGER NOT NULL DEFAULT 0,
		avg_merge_hours   REAL    NOT NULL DEFAULT 0,
		ci_failures       INTEGER NOT NULL DEFAULT 0,
		conflicts         INTEGER NOT NULL DEFAULT 0,
		stale_prs         INTEGER NOT NULL DEFAULT 0,
		changes_requested INTEGER NOT NULL DEFAULT 0,
		total_additions   INTEGER NOT NULL DEFAULT 0,
		total_deletions   INTEGER NOT NULL DEFAULT 0
	);

	CREATE INDEX IF NOT EXISTS idx_metrics_recorded_at ON metrics_snapshots(recorded_at);"#,
    // Migration 7: Add merge queue tracking to pull requests.
    r#"ALTER TABLE pull_requests ADD COLUMN is_in_merge_queue INTEGER NOT NULL DEFAULT 0;"#,
    // Migration 8: Tracked repositories (local folder → GitHub repo).
    r#"CREATE TABLE IF NOT EXISTS tracked_repos (
		id         INTEGER PRIMARY KEY AUTOINCREMENT,
		local_path TEXT NOT NULL,
		repo_owner TEXT NOT NULL,
		repo_name  TEXT NOT NULL,
		remote_url TEXT NOT NULL,
		enabled    INTEGER NOT NULL DEFAULT 1,
		created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
		UNIQUE(repo_owner, repo_name)
	);

	CREATE INDEX IF NOT EXISTS idx_tracked_repos_owner ON tracked_repos(repo_owner);"#,
    // Migration 9: AI review cache (Codex code review results, TTL 7 days).
    r#"CREATE TABLE IF NOT EXISTS ai_reviews (
		id           INTEGER PRIMARY KEY AUTOINCREMENT,
		pr_node_id   TEXT NOT NULL,
		repo_owner   TEXT NOT NULL,
		repo_name    TEXT NOT NULL,
		pr_number    INTEGER NOT NULL,
		review       TEXT NOT NULL,
		cost         REAL NOT NULL DEFAULT 0,
		duration_ms  INTEGER NOT NULL DEFAULT 0,
		created_at   DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
		UNIQUE(pr_node_id)
	);

	CREATE INDEX IF NOT EXISTS idx_ai_reviews_pr ON ai_reviews(pr_node_id);
	CREATE INDEX IF NOT EXISTS idx_ai_reviews_repo ON ai_reviews(repo_owner, repo_name);"#,
    // Migration 10: Legacy per-repo AI agent selection. Empty = global default.
    r#"ALTER TABLE tracked_repos ADD COLUMN ai_agent TEXT NOT NULL DEFAULT '';"#,
    // Migration 11: Cached repo labels (persisted across restarts).
    r#"CREATE TABLE IF NOT EXISTS repo_labels (
		id         INTEGER PRIMARY KEY AUTOINCREMENT,
		repo_owner TEXT NOT NULL,
		repo_name  TEXT NOT NULL,
		label_id   TEXT NOT NULL,
		label_name TEXT NOT NULL,
		label_color TEXT NOT NULL DEFAULT '',
		UNIQUE(repo_owner, repo_name, label_id)
	);

	CREATE INDEX IF NOT EXISTS idx_repo_labels_repo ON repo_labels(repo_owner, repo_name);"#,
    // Migration 12: Extend notifications with repo, number, url, author for inbox.
    r#"ALTER TABLE notifications ADD COLUMN repo TEXT NOT NULL DEFAULT '';
	ALTER TABLE notifications ADD COLUMN number INTEGER NOT NULL DEFAULT 0;
	ALTER TABLE notifications ADD COLUMN url TEXT NOT NULL DEFAULT '';
	ALTER TABLE notifications ADD COLUMN author TEXT NOT NULL DEFAULT '';
	CREATE INDEX IF NOT EXISTS idx_notifications_created ON notifications(created_at);"#,
    // Migration 13: AI code tour cache (guided PR walkthroughs, TTL 7 days).
    r#"CREATE TABLE IF NOT EXISTS code_tours (
		id           INTEGER PRIMARY KEY AUTOINCREMENT,
		pr_node_id   TEXT NOT NULL,
		repo_owner   TEXT NOT NULL,
		repo_name    TEXT NOT NULL,
		pr_number    INTEGER NOT NULL,
		tour         TEXT NOT NULL,
		cost         REAL NOT NULL DEFAULT 0,
		duration_ms  INTEGER NOT NULL DEFAULT 0,
		created_at   DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
		UNIQUE(pr_node_id)
	);

	CREATE INDEX IF NOT EXISTS idx_code_tours_pr ON code_tours(pr_node_id);
	CREATE INDEX IF NOT EXISTS idx_code_tours_repo ON code_tours(repo_owner, repo_name);"#,
    // Migration 14: Add head_ref_oid (commit SHA) to pull_requests.
    r#"ALTER TABLE pull_requests ADD COLUMN head_ref_oid TEXT NOT NULL DEFAULT '';"#,
    // Migration 15: AI summary cache (brief PR summaries, TTL 7 days).
    r#"CREATE TABLE IF NOT EXISTS ai_summaries (
		id           INTEGER PRIMARY KEY AUTOINCREMENT,
		pr_node_id   TEXT NOT NULL,
		repo_owner   TEXT NOT NULL,
		repo_name    TEXT NOT NULL,
		pr_number    INTEGER NOT NULL,
		summary      TEXT NOT NULL,
		cost         REAL NOT NULL DEFAULT 0,
		duration_ms  INTEGER NOT NULL DEFAULT 0,
		created_at   DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
		UNIQUE(pr_node_id)
	);

	CREATE INDEX IF NOT EXISTS idx_ai_summaries_pr ON ai_summaries(pr_node_id);"#,
    // Migration 16: Add commit_oid to reviews for "diff since last review" feature.
    r#"ALTER TABLE reviews ADD COLUMN commit_oid TEXT NOT NULL DEFAULT '';"#,
    // Migration 17: Track PR comment node ID for posted code tours so re-posting
    // updates the existing comment instead of creating a new one.
    r#"ALTER TABLE code_tours ADD COLUMN tour_comment_node_id TEXT NOT NULL DEFAULT '';"#,
];

impl Db {
    /// Run all pending migrations, mirroring Go's `Migrate`: ensure the version table,
    /// read `MAX(version)`, then apply each later migration in its own transaction.
    pub fn migrate(&self) -> Result<()> {
        let mut conn = self.conn();
        conn.execute_batch(MIGRATIONS[0])
            .context("create schema_version table")?;

        let current: i64 = conn
            .query_row(
                "SELECT COALESCE(MAX(version), 0) FROM schema_version",
                [],
                |r| r.get(0),
            )
            .context("get schema version")?;
        let first_pending = usize::try_from(current).unwrap_or(0) + 1;

        for (index, sql) in MIGRATIONS.iter().enumerate().skip(first_pending) {
            let mut run = || -> rusqlite::Result<()> {
                let tx = conn.transaction()?;
                tx.execute_batch(sql)?;
                tx.execute(
                    "INSERT INTO schema_version (version) VALUES (?)",
                    [index as i64],
                )?;
                tx.commit()
            };
            run().map_err(|source| Error::Migration { index, source })?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(db: &Db) -> i64 {
        db.conn()
            .query_row("SELECT MAX(version) FROM schema_version", [], |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn migrate_fresh_db_reaches_latest_version() {
        let db = Db::open_in_memory().unwrap();
        db.migrate().unwrap();
        assert_eq!(version(&db), MIGRATIONS.len() as i64 - 1);
        assert_eq!(version(&db), 17);
        // The last migration's column exists.
        db.conn()
            .execute_batch("SELECT tour_comment_node_id FROM code_tours")
            .unwrap();
    }

    #[test]
    fn migrate_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("reviewdeck.db");
        Db::open(&path).unwrap().migrate().unwrap();

        let db = Db::open(&path).unwrap();
        db.migrate().unwrap();
        db.migrate().unwrap();
        let rows: i64 = db
            .conn()
            .query_row("SELECT COUNT(*) FROM schema_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 17);
        assert_eq!(version(&db), 17);
    }

    #[test]
    fn migrate_accepts_existing_go_db() {
        let Some(source) = dirs::config_dir().map(|d| d.join("reviewdeck/reviewdeck.db")) else {
            eprintln!("skipping: no config dir");
            return;
        };
        if !source.exists() {
            eprintln!("skipping: no Go database at {}", source.display());
            return;
        }

        // Copy the database and its WAL sidecars; never open the original.
        let dir = tempfile::tempdir().unwrap();
        let copy = dir.path().join("reviewdeck.db");
        for suffix in ["", "-wal", "-shm"] {
            let from = source.with_file_name(format!("reviewdeck.db{suffix}"));
            if from.exists() {
                std::fs::copy(&from, dir.path().join(format!("reviewdeck.db{suffix}"))).unwrap();
            }
        }

        let db = Db::open(&copy).unwrap();
        db.migrate().unwrap();
        assert!(version(&db) >= 17);
        db.get_setting("github_token").unwrap();
        db.get_tracked_orgs().unwrap();
        db.get_pull_requests("", "").unwrap();
        db.get_metrics_snapshots(chrono::DateTime::UNIX_EPOCH)
            .unwrap();
        for org in db.get_tracked_orgs().unwrap() {
            db.get_tracked_teams(&org).unwrap();
            db.get_review_priorities(&org).unwrap();
            db.get_org_members(&org).unwrap();
            db.get_org_members_synced_at(&org).unwrap();
        }
        db.get_tracked_repos().unwrap();
    }
}
