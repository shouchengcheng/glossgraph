#![deny(unsafe_code)]
//! Pure-Rust multi-format document rendering (PDF, Image, Markdown, PlainText, EPUB),
//! coordinate normalization, tile caching, region cropping, vault scanning/import,
//! and worker runtime for GlossGraph.

pub mod backend;
pub mod coords;
pub mod crop;
pub mod error;
pub mod fingerprint;
pub mod image_backend;
pub mod mmap_source;
pub mod reflow_backend;
pub mod tile_cache;
pub mod worker;

pub use backend::{
    create_minimal_test_pdf, validate_pdf_bytes, validate_pdf_file, BackendKind, DocumentBackend,
    DocumentEngine, HayroBackend, HayroPdfBackend, LoadedPdfDocument, OpenedDocument, PageMetrics,
    PdfBackend, PdfEngine, RenderPass, RenderedPage, MAX_HOT_OPEN_DOCS, PASS1_PREVIEW_SCALE,
    PREFETCH_P2_PREVIEW_SCALE, SUBTILE_ZOOM_THRESHOLD,
};
pub use coords::{
    extract_text_selection, norm_rect_to_pixel, pdf_rect_to_norm, CharBox, TextSelectionResult,
};
pub use crop::{
    crop_rgba_raw, crop_rgba_to_png_blob, encode_and_persist_png_fast, load_blob_rgba,
    load_blob_rgba_downsampled, CroppedBlob, RawCroppedRgba, MINDMAP_BLOB_MAX_WIDTH,
};
pub use error::DocError;
pub use fingerprint::{
    compute_file_fingerprint, find_relocated_file, import_document_to_vault, scan_vault_documents,
    scan_vault_metadata, scan_vault_pdfs, DiscoveredDocument, DiscoveredPdf, ImportOutcome,
    VaultFileMeta, FINGERPRINT_CHUNK_BYTES,
};
pub use image_backend::ImageDocBackend;
pub use mmap_source::{open_readonly_mmap, MmapBytes};
pub use reflow_backend::{
    ReflowTextBackend, VIRTUAL_PAGE_HEIGHT_PT, VIRTUAL_PAGE_MARGIN_PT, VIRTUAL_PAGE_WIDTH_PT,
};
pub use tile_cache::{
    RenderedTile, ScratchPool, TileCache, TileKey, DEFAULT_SCRATCH_POOL_CAPACITY,
    DEFAULT_SLIDING_WINDOW_PAGES, DEFAULT_TILE_CACHE_MAX_BYTES,
};
pub use worker::{
    ActiveRenderWindow, CancellationToken, DocRequest, DocResponse, DocWorkerPool, RenderPriority,
    BLOB_PERSIST_QUEUE_CAPACITY, PRIORITY_RENDER_QUEUE_CAPACITY, RENDER_QUEUE_CAPACITY,
};
