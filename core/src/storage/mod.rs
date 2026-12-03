//! SQLite storage shared with the Go build: same file, schema and stored formats.

mod ai_reviews;
mod ai_summaries;
mod code_tours;
mod excluded_repos;
mod labels;
mod metrics;
mod migrations;
mod org_members;
mod priorities;
mod pullrequests;
mod repos;
mod reviews;
mod settings;
mod teams;

use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use rusqlite::Connection;

use crate::Result;
use crate::error::DbContext;

pub use ai_reviews::AiReview;
pub use ai_summaries::AiSummary;
pub use code_tours::CodeTour;
pub use metrics::MetricsSnapshot;
pub use priorities::ReviewPriority;
pub use repos::TrackedRepo;
pub use teams::TrackedTeam;

/// A SQLite connection. Go limits its pool to a single connection; the mutex does the same.
pub struct Db {
    conn: Mutex<Connection>,
}

impl Db {
    /// Open (or create) the database at `path` with the Go build's pragmas.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let conn = Connection::open(path).context("open sqlite")?;
        // Go asks for a 5s busy timeout in its DSN, though its driver ignores that parameter.
        // Keep it here: both builds may share the file during the transition.
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .context("set busy timeout")?;
        conn.pragma_update(None, "journal_mode", "WAL")
            .context("set WAL mode")?;
        conn.pragma_update(None, "foreign_keys", "ON")
            .context("enable foreign keys")?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// An in-memory database for tests.
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// The connection. A panic while holding the lock leaves SQLite itself consistent
    /// (open transactions roll back on drop), so a poisoned lock is safe to reuse.
    fn conn(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Run `f` on the connection; callers attach context to the error.
    fn with_conn<T>(
        &self,
        f: impl FnOnce(&mut Connection) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<T> {
        f(&mut self.conn())
    }
}

/// Collect a single-column query into a `Vec`.
fn query_column<T: rusqlite::types::FromSql>(
    conn: &Connection,
    sql: &str,
    params: impl rusqlite::Params,
) -> rusqlite::Result<Vec<T>> {
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map(params, |r| r.get(0))?;
    rows.collect()
}

#[cfg(test)]
fn test_db() -> Db {
    let db = Db::open_in_memory().unwrap();
    db.migrate().unwrap();
    db
}
