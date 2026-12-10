//! Error types for SQLite storage, schema migration, and writer operations.

use thiserror::Error;

/// Errors produced by [`crate::StorageEngine`], schema migrations, and [`crate::StorageWriterHandle`].
#[derive(Debug, Error)]
pub enum StorageError {
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error("JSON serialization error: {0}")]
    Serialization(#[from] serde_json::Error),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("storage writer channel closed")]
    ChannelClosed,

    #[error("invalid or unsupported schema version: {0}")]
    InvalidSchemaVersion(i64),

    #[error("corrupted storage record: {0}")]
    CorruptData(String),

    #[error("storage writer actor failed: {0}")]
    WriterFailed(String),
}
