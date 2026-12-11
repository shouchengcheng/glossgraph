//! Error types for PDF validation, rendering, coordinate mapping, and worker operations.

use thiserror::Error;

/// Errors produced by `gloss-doc` operations.
#[derive(Debug, Error)]
pub enum DocError {
    /// Underlying filesystem or I/O error.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// Input bytes or file failed PDF header or structural validation.
    #[error("invalid PDF: {0}")]
    InvalidPdf(String),

    /// Document format is not supported by GlossGraph.
    #[error("unsupported document format: {0}")]
    UnsupportedFormat(String),

    /// Input document (image, Markdown, plain text, or EPUB) is malformed or empty.
    #[error("invalid document: {0}")]
    InvalidDocument(String),

    /// Operation referenced a document ID that is not currently open in the worker.
    #[error("document is not loaded")]
    DocumentNotLoaded,

    /// Requested zero-based page index is out of bounds for the document.
    #[error("invalid page index {page_idx} (page count: {page_count})")]
    InvalidPageIndex { page_idx: u32, page_count: u32 },

    /// PNG encoding or decoding error from the `image` crate.
    #[error("image error: {0}")]
    Image(#[from] image::ImageError),

    /// Normalized page rectangle or pixel crop bounds were invalid.
    #[error("invalid normalized rectangle: {0}")]
    InvalidNormRect(String),

    /// Bounded worker request queue (`cap = 16`) is currently full.
    #[error("document worker queue is full")]
    QueueFull,

    /// Operation was cancelled via [`crate::worker::CancellationToken`].
    #[error("document operation was cancelled")]
    Cancelled,
}
