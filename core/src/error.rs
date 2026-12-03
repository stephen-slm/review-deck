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
    /// An operation needs a GitHub client but nobody is logged in (Go's `ErrNotAuthenticated`).
    #[error("not authenticated")]
    NotAuthenticated,
    #[error(transparent)]
    Github(#[from] crate::github::GithubError),
    /// An error with the operation that failed, like Go's `fmt.Errorf("...: %w", err)`.
    #[error("{context}: {source}")]
    Context {
        context: String,
        #[source]
        source: Box<Error>,
    },
    #[error("{0}")]
    Other(String),
}

impl Error {
    /// The GitHub error at the root of this error, looking through any context.
    pub fn github(&self) -> Option<&crate::github::GithubError> {
        match self {
            Error::Github(e) => Some(e),
            Error::Context { source, .. } => source.github(),
            _ => None,
        }
    }

    /// Port of Go's `isTransientError`: gateway failures and GitHub's GraphQL execution
    /// errors, which can arrive in an HTTP 200 response.
    pub fn is_transient(&self) -> bool {
        self.github().is_some_and(|e| e.is_transient())
            || crate::github::is_transient_message(&self.to_string())
    }
}

/// Wrap an error with the operation that failed, like Go's `fmt.Errorf("...: %w", err)`.
pub(crate) trait ResultExt<T> {
    fn wrap_err(self, context: &str) -> Result<T>;
}

impl<T, E: Into<Error>> ResultExt<T> for std::result::Result<T, E> {
    fn wrap_err(self, context: &str) -> Result<T> {
        self.map_err(|e| wrap(context, e))
    }
}

/// Wrap `source` with `context`.
pub(crate) fn wrap(context: &str, source: impl Into<Error>) -> Error {
    Error::Context {
        context: context.to_string(),
        source: Box::new(source.into()),
    }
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
