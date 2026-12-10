#![deny(unsafe_code)]
//! PDF rendering, coordinate normalization, tile caching, region cropping, and worker runtime for GlossGraph.

pub mod backend;
pub mod coords;
pub mod crop;
pub mod error;
pub mod fingerprint;
#[allow(unsafe_code)]
pub mod pdfium_ffi;
pub mod tile_cache;
pub mod worker;

pub use backend::{
    create_minimal_test_pdf, validate_pdf_bytes, validate_pdf_file, BackendKind,
    FallbackPdfBackend, LoadedPdfDocument, PageMetrics, PdfBackend, PdfEngine, RenderedPage,
};
pub use coords::{
    extract_text_selection, norm_rect_to_pixel, pdf_rect_to_norm, CharBox, TextSelectionResult,
};
pub use crop::{crop_rgba_to_png_blob, load_blob_rgba, CroppedBlob};
pub use error::DocError;
pub use fingerprint::{compute_file_fingerprint, find_relocated_file, FINGERPRINT_CHUNK_BYTES};
pub use pdfium_ffi::PdfiumBackend;
pub use tile_cache::{RenderedTile, TileCache, TileKey, DEFAULT_TILE_CACHE_MAX_BYTES};
pub use worker::{
    CancellationToken, DocRequest, DocResponse, DocWorkerPool, RENDER_QUEUE_CAPACITY,
};
