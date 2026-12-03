//! Crate-wide error type.

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("database: {0}")]
    Db(#[from] rusqlite::Error),
    /// A database error with the operation that failed, like Go's `fmt.Errorf("...: %w")`.
    #[error("{context}: {source}")]
    DbContext {
        context: String,
        #[source]
        source: rusqlite::Error,
    },
    #[error("run migration {index}: {source}")]
    Migration {
        index: usize,
        #[source]
        source: rusqlite::Error,
    },
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("not found")]
    NotFound,
    #[error("{0}")]
    Other(String),
}

/// Attach the failing operation to a database error.
pub(crate) trait DbContext<T> {
    fn context(self, context: &str) -> Result<T>;
    fn with_context(self, context: impl FnOnce() -> String) -> Result<T>;
}

impl<T> DbContext<T> for rusqlite::Result<T> {
    fn context(self, context: &str) -> Result<T> {
        self.with_context(|| context.to_string())
    }

    fn with_context(self, context: impl FnOnce() -> String) -> Result<T> {
        self.map_err(|source| Error::DbContext {
            context: context(),
            source,
        })
    }
}
