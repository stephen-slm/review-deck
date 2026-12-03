//! Review Deck engine: GitHub access, SQLite storage, services and AI tasks.

pub mod ai;
pub mod config;
pub mod env;
pub mod error;
pub mod github;
pub mod gitutil;
pub mod services;
pub mod storage;
pub mod time;

pub use error::{Error, Result};
