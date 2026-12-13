//! Error types for the library boundary. No `anyhow` anywhere in the crate.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("sql error: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("embedder error: {0}")]
    Embed(String),
    #[error("corrupt blob: {0}")]
    Corrupt(String),
    #[error("capacity exceeded: {0}")]
    Capacity(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("config error: {0}")]
    Config(String),
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
