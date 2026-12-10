#![forbid(unsafe_code)]
//! SQLite WAL persistence, schema migrations, and debounced Single-Writer Actor for GlossGraph.

pub mod error;
pub mod migrations;
pub mod repository;
pub mod writer;

pub use error::StorageError;
pub use migrations::CURRENT_SCHEMA_VERSION;
pub use repository::StorageEngine;
pub use writer::{StorageWriterHandle, DEFAULT_DEBOUNCE_MS};
