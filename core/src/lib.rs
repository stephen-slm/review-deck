//! Review Deck engine: GitHub access, SQLite storage, services and AI tasks.

pub mod config;
pub mod error;
pub mod github;
pub mod storage;
pub mod time;

pub use error::{Error, Result};
