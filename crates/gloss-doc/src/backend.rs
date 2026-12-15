//! PDF validation, backend abstraction, pure-Rust `hayro` PDF engine, and test PDF builder.

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;

use gloss_core::{DocumentFormat, NormRect};
use hayro::hayro_interpret::font::{Glyph, GlyphRun};
use hayro::hayro_interpret::hayro_cmap::BfString;
use hayro::hayro_interpret::{
    interpret_page, BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image,
    ImageDrawProps, InterpreterCache, InterpreterSettings, SoftMask, TransformExt,
};
use hayro::hayro_syntax::Pdf;
use hayro::kurbo::{Affine, BezPath, Rect};
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::vello_cpu::peniko::ImageAlphaType;
use hayro::vello_cpu::{Pixmap, RasterizerSettings, RenderContext, Resources, TargetInit};
use hayro::{PixmapSettings, RenderCache, RenderSettings};

use crate::coords::{extract_text_selection, CharBox};
use crate::crop::crop_rgba_raw;
use crate::error::DocError;
use crate::image_backend::ImageDocBackend;
use crate::mmap_source::open_readonly_mmap;
use crate::reflow_backend::ReflowTextBackend;

const MIN_PDF_BYTES: usize = 20;
const HEADER_MAGIC_WINDOW: usize = 1024;
const VALIDATION_CHUNK_BYTES: usize = 4096;
pub(crate) const MAX_RENDER_DIMENSION_PX: f32 = 4096.0;
pub(crate) const MIN_ZOOM: f32 = 0.1;
pub(crate) const MAX_ZOOM: f32 = 8.0;

/// Scale multiplier for fast Pass 1 preview frames (`0.35x`).
pub const PASS1_PREVIEW_SCALE: f32 = 0.35;

/// Scale multiplier for lightweight P2 lookahead prefetch preview frames (`0.5x`).
pub const PREFETCH_P2_PREVIEW_SCALE: f32 = 0.5;

/// Zoom threshold above which partial viewport sub-tile rasterization is enforced (`> 1.5x`).
pub const SUBTILE_ZOOM_THRESHOLD: f32 = 1.5;

/// Hard upper bound on simultaneously hot parsed document backends retained in RAM.
pub const MAX_HOT_OPEN_DOCS: usize = 2;

/// Progressive rendering stage for a page request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RenderPass {
    /// Fast low-resolution preview frame (`0.35x`) for instant first paint during scroll/turn.
    PreviewPass1,
    /// Lightweight lookahead prefetch preview frame (`0.5x`) for P2 far-ahead pages (`3..=5`).
    PrefetchPreview,
    /// Full-resolution (or viewport sub-tile) crisp frame rendered after viewport settles or for P1 near-ahead.
    #[default]
    HiResPass2,
}

impl RenderPass {
    /// Returns the monotonic quality rank (`PreviewPass1 < PrefetchPreview < HiResPass2`).
    #[must_use]
    pub const fn quality_rank(self) -> u8 {
        match self {
            Self::PreviewPass1 => 1,
            Self::PrefetchPreview => 2,
            Self::HiResPass2 => 3,
        }
    }
}

/// Active PDF rendering and text extraction backend kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BackendKind {
    /// 100% pure-Rust `hayro` PDF parser, interpreter, and CPU rasterizer.
    Hayro,
}

/// Dimensions of a single PDF page in typographic points (1/72 inch).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageMetrics {
    pub width_pt: f32,
    pub height_pt: f32,
}

/// Rasterized RGBA8 page bitmap produced by a [`LoadedPdfDocument`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedPage {
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<[u8]>,
}

/// Unified pure-Rust document rendering and text extraction backend for all supported formats.
pub trait DocumentBackend: Send + Sync {
    /// Returns the detected [`DocumentFormat`] of this opened document.
    fn format(&self) -> DocumentFormat;

    /// Returns the total number of pages (physical or virtual) in the document.
    fn page_count(&self) -> u32;

    /// Returns the logical `(width_pt, height_pt)` dimensions for zero-based `page_idx`.
    fn page_size_pt(&self, page_idx: u32) -> Result<(f32, f32), DocError>;

    /// Rasterizes zero-based `page_idx` at `scale_factor` into an unpremultiplied RGBA8 bitmap.
    fn render_page_rgba(&self, page_idx: u32, scale_factor: f32) -> Result<RenderedPage, DocError>;

    /// Extracts text intersecting `norm_rect` on zero-based `page_idx`.
    fn extract_text_in_rect(&self, page_idx: u32, norm_rect: NormRect) -> Result<String, DocError>;
}

/// Metadata and backend handle for a document opened via [`DocumentEngine::open_document`].
pub struct OpenedDocument {
    pub format: DocumentFormat,
    pub page_count: u32,
    pub page_sizes_pt: Vec<(f32, f32)>,
    pub backend: Arc<dyn DocumentBackend>,
}

impl std::fmt::Debug for OpenedDocument {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenedDocument")
            .field("format", &self.format)
            .field("page_count", &self.page_count)
            .field("page_sizes_pt", &self.page_sizes_pt)
            .finish()
    }
}

/// Factory interface for opening PDF documents using a specific rendering engine.
pub trait PdfBackend: Send + Sync {
    /// Identifies which backend implementation this engine uses.
    fn kind(&self) -> BackendKind;

    /// Validates and opens a PDF document from `path`.
    fn open_file(&self, path: &Path) -> Result<Box<dyn LoadedPdfDocument>, DocError>;
}

/// Thread-safe handle to an opened document (PDF, Image, Markdown, PlainText, or EPUB).
pub trait LoadedPdfDocument: Send + Sync {
    /// Returns the [`DocumentFormat`] of this opened document (defaults to [`DocumentFormat::Pdf`]).
    fn format(&self) -> DocumentFormat {
        DocumentFormat::Pdf
    }

    /// Returns the total number of pages in the document.
    fn page_count(&self) -> u32;

    /// Returns the page dimensions in logical points for zero-based `page_idx`.
    fn page_metrics(&self, page_idx: u32) -> Result<PageMetrics, DocError>;

    /// Rasterizes zero-based `page_idx` at `zoom` into an unpremultiplied RGBA8 bitmap.
    fn render_page(&self, page_idx: u32, zoom: f32) -> Result<RenderedPage, DocError>;

    /// Rasterizes either the full page (`sub_rect == None`) or a normalized sub-rectangle
    /// (`sub_rect == Some(rect)`) at `zoom`.
    ///
    /// Backends that support clipped viewport rasterization (such as [`HayroDocument`]) override
    /// this to avoid allocating oversized full-page bitmaps when `zoom > SUBTILE_ZOOM_THRESHOLD`.
    fn render_page_region(
        &self,
        page_idx: u32,
        zoom: f32,
        sub_rect: Option<NormRect>,
    ) -> Result<RenderedPage, DocError> {
        let full = self.render_page(page_idx, zoom)?;
        let Some(rect) = sub_rect else {
            return Ok(full);
        };
        let raw = crop_rgba_raw(&full.rgba, full.width, full.height, rect)?;
        Ok(RenderedPage {
            width: raw.width,
            height: raw.height,
            rgba: Arc::from(raw.rgba),
        })
    }

    /// Extracts ordered character boxes in normalized `[0, 1]` coordinates for `page_idx`.
    fn extract_chars(&self, page_idx: u32) -> Result<Vec<CharBox>, DocError>;
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn has_valid_pdf_header(window: &[u8]) -> bool {
    let search_slice = &window[..window.len().min(HEADER_MAGIC_WINDOW)];
    let Some(pos) = find_subslice(search_slice, b"%PDF-") else {
        return false;
    };
    let version_idx = pos + 5;
    if version_idx < search_slice.len() {
        search_slice[version_idx].is_ascii_digit()
    } else {
        false
    }
}

/// Validates an in-memory byte slice for `%PDF-` header magic and minimal PDF structure.
pub fn validate_pdf_bytes(bytes: &[u8]) -> Result<(), DocError> {
    if bytes.len() < MIN_PDF_BYTES {
        return Err(DocError::InvalidPdf(format!(
            "PDF input too short ({} bytes)",
            bytes.len()
        )));
    }

    if !has_valid_pdf_header(bytes) {
        return Err(DocError::InvalidPdf(
            "missing or malformed %PDF- magic header within first 1024 bytes".to_string(),
        ));
    }

    let tail_start = bytes.len().saturating_sub(VALIDATION_CHUNK_BYTES);
    let has_eof = find_subslice(&bytes[tail_start..], b"%%EOF").is_some();
    let has_type = find_subslice(bytes, b"/Type").is_some();

    if !has_eof && !has_type {
        return Err(DocError::InvalidPdf(
            "missing PDF structure markers (%%EOF or /Type)".to_string(),
        ));
    }

    Ok(())
}

/// Validates a PDF file on disk for `%PDF-` header magic and minimal structure before parsing.
pub fn validate_pdf_file(path: &Path) -> Result<(), DocError> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    if len < MIN_PDF_BYTES as u64 {
        return Err(DocError::InvalidPdf(format!(
            "PDF file '{}' too short ({len} bytes)",
            path.display()
        )));
    }

    if len <= (VALIDATION_CHUNK_BYTES * 4) as u64 {
        let mut all = Vec::with_capacity(len as usize);
        file.read_to_end(&mut all)?;
        return validate_pdf_bytes(&all);
    }

    let mut head = vec![0u8; VALIDATION_CHUNK_BYTES];
    file.read_exact(&mut head)?;
    if !has_valid_pdf_header(&head) {
        return Err(DocError::InvalidPdf(format!(
            "PDF file '{}' missing or malformed %PDF- header",
            path.display()
        )));
    }

    let tail_offset = len.saturating_sub(VALIDATION_CHUNK_BYTES as u64);
    file.seek(SeekFrom::Start(tail_offset))?;
    let mut tail = vec![0u8; VALIDATION_CHUNK_BYTES];
    file.read_exact(&mut tail)?;

    let has_eof = find_subslice(&tail, b"%%EOF").is_some();
    let has_type =
        find_subslice(&head, b"/Type").is_some() || find_subslice(&tail, b"/Type").is_some();
    if !has_eof && !has_type {
        return Err(DocError::InvalidPdf(format!(
            "PDF file '{}' missing %%EOF or /Type structure",
            path.display()
        )));
    }

    Ok(())
}

/// Pure-Rust PDF backend powered by `hayro`.
#[derive(Debug, Default, Clone)]
pub struct HayroBackend;

impl HayroBackend {
    /// Creates a new pure-Rust `hayro` PDF backend.
    #[must_use]
    pub fn new() -> Self {
        Self
    }
}

impl PdfBackend for HayroBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Hayro
    }

    fn open_file(&self, path: &Path) -> Result<Box<dyn LoadedPdfDocument>, DocError> {
        let doc = HayroDocument::open_file(path)?;
        Ok(Box::new(doc))
    }
}

/// Pure-Rust PDF engine backed by [`HayroBackend`] (or a custom test backend).
pub struct PdfEngine {
    backend: Box<dyn PdfBackend>,
    status_message: String,
}

impl std::fmt::Debug for PdfEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PdfEngine")
            .field("backend_kind", &self.backend.kind())
            .field("status_message", &self.status_message)
            .finish()
    }
}

impl Default for PdfEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl PdfEngine {
    /// Creates the default pure-Rust `hayro` PDF engine.
    #[must_use]
    pub fn new() -> Self {
        Self {
            backend: Box::new(HayroBackend::new()),
            status_message: "纯 Rust Hayro 引擎".to_string(),
        }
    }

    /// Creates an engine using a caller-supplied [`PdfBackend`] implementation.
    #[must_use]
    pub fn with_backend(backend: Box<dyn PdfBackend>, status_message: impl Into<String>) -> Self {
        Self {
            backend,
            status_message: status_message.into(),
        }
    }

    /// Returns the active [`BackendKind`].
    #[must_use]
    pub fn backend_kind(&self) -> BackendKind {
        self.backend.kind()
    }

    /// Returns a human-readable diagnostic status string for the active backend.
    #[must_use]
    pub fn status_message(&self) -> &str {
        &self.status_message
    }

    /// Opens any supported document at `path` (`.pdf`, `.png`/`.jpg`/`.jpeg`/`.webp`,
    /// `.md`/`.markdown`, `.txt`, `.epub`), falling back to PDF when magic header `%PDF-` is present.
    pub fn open_file(&self, path: &Path) -> Result<Box<dyn LoadedPdfDocument>, DocError> {
        let format = resolve_format_for_path(path)?;
        match format {
            DocumentFormat::Pdf => self.backend.open_file(path),
            DocumentFormat::Image => Ok(Box::new(ImageDocBackend::open_file(path)?)),
            DocumentFormat::Markdown | DocumentFormat::PlainText | DocumentFormat::Epub => {
                Ok(Box::new(ReflowTextBackend::open_file(path, format)?))
            }
        }
    }

    /// Opens any supported document at `path` and returns a unified [`OpenedDocument`] handle.
    pub fn open_document(&self, path: &Path) -> Result<OpenedDocument, DocError> {
        let format = resolve_format_for_path(path)?;
        let backend: Arc<dyn DocumentBackend> = match format {
            DocumentFormat::Pdf => Arc::new(HayroDocument::open_file(path)?),
            DocumentFormat::Image => Arc::new(ImageDocBackend::open_file(path)?),
            DocumentFormat::Markdown | DocumentFormat::PlainText | DocumentFormat::Epub => {
                Arc::new(ReflowTextBackend::open_file(path, format)?)
            }
        };

        let page_count = backend.page_count();
        let mut page_sizes_pt = Vec::with_capacity(page_count as usize);
        for idx in 0..page_count {
            page_sizes_pt.push(backend.page_size_pt(idx)?);
        }

        Ok(OpenedDocument {
            format,
            page_count,
            page_sizes_pt,
            backend,
        })
    }
}

/// Multi-format document engine alias for [`PdfEngine`].
pub type DocumentEngine = PdfEngine;

fn resolve_format_for_path(path: &Path) -> Result<DocumentFormat, DocError> {
    if let Some(fmt) = DocumentFormat::from_path(path) {
        return Ok(fmt);
    }

    // Fallback: sniff `%PDF-` magic header for extensionless or test files.
    let mut file = File::open(path)?;
    let mut head = [0u8; HEADER_MAGIC_WINDOW];
    let n = file.read(&mut head)?;
    if has_valid_pdf_header(&head[..n]) {
        return Ok(DocumentFormat::Pdf);
    }

    Err(DocError::UnsupportedFormat(format!(
        "unsupported file extension for '{}'",
        path.display()
    )))
}

/// Type alias matching the multi-format backend naming convention.
pub type HayroPdfBackend = HayroDocument;

/// An opened PDF document backed by `hayro::hayro_syntax::Pdf`.
pub struct HayroDocument {
    pdf: Pdf,
    page_metrics: Vec<PageMetrics>,
}

impl HayroDocument {
    /// Opens a PDF file using read-only OS memory mapping (`memmap2`), falling back to `fs::read`
    /// only if memory mapping fails (e.g. on special filesystems).
    pub fn open_file(path: &Path) -> Result<Self, DocError> {
        validate_pdf_file(path)?;
        let label = path.display().to_string();
        match open_readonly_mmap(path) {
            Ok(mmap) => Self::from_data(Arc::new(mmap), &label),
            Err(_) => {
                let bytes = fs::read(path)?;
                Self::from_bytes(bytes, &label)
            }
        }
    }

    /// Parses PDF bytes into a validated, non-empty [`HayroDocument`].
    pub fn from_bytes(bytes: Vec<u8>, source_label: &str) -> Result<Self, DocError> {
        Self::from_data(Arc::new(bytes), source_label)
    }

    /// Parses any shared byte source (`MmapBytes` or `Vec<u8>`) into a validated [`HayroDocument`].
    pub fn from_data<T>(data: Arc<T>, source_label: &str) -> Result<Self, DocError>
    where
        T: AsRef<[u8]> + Send + Sync + 'static,
    {
        validate_pdf_bytes((*data).as_ref())?;
        let pdf = Pdf::new(data).map_err(|err| {
            DocError::InvalidPdf(format!("failed to parse PDF '{source_label}': {err}"))
        })?;

        let pages = pdf.pages();
        if pages.is_empty() {
            return Err(DocError::InvalidPdf(format!(
                "PDF '{source_label}' contains 0 pages"
            )));
        }

        let mut page_metrics = Vec::with_capacity(pages.len());
        for (idx, page) in pages.iter().enumerate() {
            let (width_pt, height_pt) = page.render_dimensions();
            if !width_pt.is_finite()
                || !height_pt.is_finite()
                || width_pt <= 0.0
                || height_pt <= 0.0
            {
                return Err(DocError::InvalidPdf(format!(
                    "PDF '{source_label}' page {idx} has invalid dimensions ({width_pt} x {height_pt} pt)"
                )));
            }
            page_metrics.push(PageMetrics {
                width_pt,
                height_pt,
            });
        }

        Ok(Self { pdf, page_metrics })
    }
}

impl LoadedPdfDocument for HayroDocument {
    fn page_count(&self) -> u32 {
        self.page_metrics.len() as u32
    }

    fn page_metrics(&self, page_idx: u32) -> Result<PageMetrics, DocError> {
        self.page_metrics
            .get(page_idx as usize)
            .copied()
            .ok_or(DocError::InvalidPageIndex {
                page_idx,
                page_count: self.page_metrics.len() as u32,
            })
    }

    fn render_page(&self, page_idx: u32, zoom: f32) -> Result<RenderedPage, DocError> {
        let pages = self.pdf.pages();
        let page = pages
            .get(page_idx as usize)
            .ok_or(DocError::InvalidPageIndex {
                page_idx,
                page_count: self.page_metrics.len() as u32,
            })?;

        let clamped_zoom = if zoom.is_finite() {
            zoom.clamp(MIN_ZOOM, MAX_ZOOM)
        } else {
            1.0
        };

        let (base_w, base_h) = page.render_dimensions();
        let max_base = base_w.max(base_h).max(1.0);
        let min_base = base_w.min(base_h).max(1.0);
        // Cap largest pixel edge to 4096 while preserving exact aspect ratio and ensuring >= 1px.
        let max_scale = (MAX_RENDER_DIMENSION_PX / max_base).max(0.01);
        let min_scale = 1.0 / min_base;
        let effective_scale = clamped_zoom.min(max_scale).max(min_scale);

        let cache = RenderCache::new();
        let interpreter_settings = InterpreterSettings::default();
        let render_settings = RenderSettings::default();
        let pixmap_settings = PixmapSettings {
            x_scale: effective_scale,
            y_scale: effective_scale,
            bg_color: WHITE,
        };

        let pixmap = hayro::render(
            page,
            &cache,
            &interpreter_settings,
            &render_settings,
            &pixmap_settings,
        );

        let width = u32::from(pixmap.width());
        let height = u32::from(pixmap.height());
        let rgba = pixmap.take_rgba8(ImageAlphaType::Alpha);

        let expected_len = (width as usize)
            .checked_mul(height as usize)
            .and_then(|px| px.checked_mul(4))
            .ok_or_else(|| DocError::InvalidNormRect("bitmap dimensions overflow".to_string()))?;
        if width == 0 || height == 0 || rgba.len() != expected_len {
            return Err(DocError::InvalidPdf(format!(
                "hayro produced invalid bitmap ({width}x{height}, {} bytes)",
                rgba.len()
            )));
        }

        Ok(RenderedPage {
            width,
            height,
            rgba: Arc::from(rgba),
        })
    }

    fn render_page_region(
        &self,
        page_idx: u32,
        zoom: f32,
        sub_rect: Option<NormRect>,
    ) -> Result<RenderedPage, DocError> {
        let Some(rect) = sub_rect else {
            return self.render_page(page_idx, zoom);
        };

        let clamped_zoom = if zoom.is_finite() {
            zoom.clamp(MIN_ZOOM, MAX_ZOOM)
        } else {
            1.0
        };

        if clamped_zoom <= SUBTILE_ZOOM_THRESHOLD {
            let full = self.render_page(page_idx, clamped_zoom)?;
            let raw = crop_rgba_raw(&full.rgba, full.width, full.height, rect)?;
            return Ok(RenderedPage {
                width: raw.width,
                height: raw.height,
                rgba: Arc::from(raw.rgba),
            });
        }

        let valid_rect = NormRect::new(rect.x, rect.y, rect.width, rect.height)
            .map_err(|err| DocError::InvalidNormRect(err.to_string()))?;

        let pages = self.pdf.pages();
        let page = pages
            .get(page_idx as usize)
            .ok_or(DocError::InvalidPageIndex {
                page_idx,
                page_count: self.page_metrics.len() as u32,
            })?;

        let (base_w, base_h) = page.render_dimensions();
        let raw_tile_w = (base_w * clamped_zoom * valid_rect.width).max(1.0);
        let raw_tile_h = (base_h * clamped_zoom * valid_rect.height).max(1.0);
        let max_tile_edge = raw_tile_w.max(raw_tile_h);
        let effective_scale = if max_tile_edge > MAX_RENDER_DIMENSION_PX {
            clamped_zoom * (MAX_RENDER_DIMENSION_PX / max_tile_edge)
        } else {
            clamped_zoom
        };

        let tile_w = ((base_w * effective_scale * valid_rect.width).round() as u32)
            .clamp(1, MAX_RENDER_DIMENSION_PX as u32) as u16;
        let tile_h = ((base_h * effective_scale * valid_rect.height).round() as u32)
            .clamp(1, MAX_RENDER_DIMENSION_PX as u32) as u16;

        let tx = -(f64::from(valid_rect.x) * f64::from(base_w) * f64::from(effective_scale));
        let ty = -(f64::from(valid_rect.y) * f64::from(base_h) * f64::from(effective_scale));
        let transform = Affine::translate((tx, ty))
            * Affine::scale_non_uniform(f64::from(effective_scale), f64::from(effective_scale))
            * page.initial_transform(true).to_kurbo();

        let cache = RenderCache::new();
        let interpreter_settings = InterpreterSettings::default();
        let render_settings = RenderSettings::default();
        let mut ctx = RenderContext::new(tile_w, tile_h);
        hayro::render_into(
            page,
            &cache,
            &interpreter_settings,
            &render_settings,
            &mut ctx,
            transform,
        );
        ctx.flush();

        let mut pixmap = Pixmap::new(ctx.width(), ctx.height());
        ctx.render_with(
            &mut pixmap,
            &mut Resources::default(),
            RasterizerSettings {
                target_init: TargetInit::Clear(WHITE),
                ..Default::default()
            },
        );

        let width = u32::from(pixmap.width());
        let height = u32::from(pixmap.height());
        let rgba = pixmap.take_rgba8(ImageAlphaType::Alpha);

        let expected_len = (width as usize)
            .checked_mul(height as usize)
            .and_then(|px| px.checked_mul(4))
            .ok_or_else(|| DocError::InvalidNormRect("bitmap dimensions overflow".to_string()))?;
        if width == 0 || height == 0 || rgba.len() != expected_len {
            return Err(DocError::InvalidPdf(format!(
                "hayro produced invalid sub-tile bitmap ({width}x{height}, {} bytes)",
                rgba.len()
            )));
        }

        Ok(RenderedPage {
            width,
            height,
            rgba: Arc::from(rgba),
        })
    }

    fn extract_chars(&self, page_idx: u32) -> Result<Vec<CharBox>, DocError> {
        let pages = self.pdf.pages();
        let page = pages
            .get(page_idx as usize)
            .ok_or(DocError::InvalidPageIndex {
                page_idx,
                page_count: self.page_metrics.len() as u32,
            })?;

        let (page_w, page_h) = page.render_dimensions();
        let initial_transform = page.initial_transform(true).to_kurbo();
        let target = Rect::new(0.0, 0.0, f64::from(page_w), f64::from(page_h));
        let interpreter_cache = InterpreterCache::new();
        let mut context = Context::new(
            initial_transform,
            target,
            &interpreter_cache,
            page.xref(),
            InterpreterSettings::default(),
        );

        let mut device = TextExtractionDevice::new(page_w, page_h);
        interpret_page(page, &mut context, &mut device);
        Ok(device.chars)
    }
}

impl DocumentBackend for HayroDocument {
    fn format(&self) -> DocumentFormat {
        DocumentFormat::Pdf
    }

    fn page_count(&self) -> u32 {
        LoadedPdfDocument::page_count(self)
    }

    fn page_size_pt(&self, page_idx: u32) -> Result<(f32, f32), DocError> {
        let m = LoadedPdfDocument::page_metrics(self, page_idx)?;
        Ok((m.width_pt, m.height_pt))
    }

    fn render_page_rgba(&self, page_idx: u32, scale_factor: f32) -> Result<RenderedPage, DocError> {
        LoadedPdfDocument::render_page(self, page_idx, scale_factor)
    }

    fn extract_text_in_rect(&self, page_idx: u32, norm_rect: NormRect) -> Result<String, DocError> {
        let chars = LoadedPdfDocument::extract_chars(self, page_idx)?;
        Ok(extract_text_selection(&chars, norm_rect)
            .map(|sel| sel.text)
            .unwrap_or_default())
    }
}

struct TextExtractionDevice {
    page_w: f32,
    page_h: f32,
    chars: Vec<CharBox>,
    last_fill_signature: Option<([u64; 6], usize)>,
}

impl TextExtractionDevice {
    fn new(page_w: f32, page_h: f32) -> Self {
        Self {
            page_w,
            page_h,
            chars: Vec::new(),
            last_fill_signature: None,
        }
    }

    fn push_chars_in_bbox(&mut self, text: &str, bbox: Rect) {
        let chars_vec: Vec<char> = text.chars().filter(|&c| c != '\0').collect();
        if chars_vec.is_empty() {
            return;
        }

        let nx0 = ((bbox.x0 as f32) / self.page_w).clamp(0.0, 1.0);
        let ny0 = ((bbox.y0 as f32) / self.page_h).clamp(0.0, 1.0);
        let nx1 = ((bbox.x1 as f32) / self.page_w).clamp(0.0, 1.0);
        let ny1 = ((bbox.y1 as f32) / self.page_h).clamp(0.0, 1.0);

        let total_w = nx1 - nx0;
        let total_h = ny1 - ny0;
        if total_w <= 0.0 || total_h <= 0.0 {
            return;
        }

        let count = chars_vec.len() as f32;
        let step_w = total_w / count;
        for (i, ch) in chars_vec.into_iter().enumerate() {
            let cx0 = nx0 + step_w * (i as f32);
            let cw = step_w.min(1.0 - cx0);
            if let Ok(norm_rect) = NormRect::new(cx0, ny0, cw, total_h) {
                let char_index = self.chars.len() as u32;
                self.chars.push(CharBox {
                    char_index,
                    ch,
                    norm_rect,
                });
            }
        }
    }
}

impl<'a> Device<'a> for TextExtractionDevice {
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'a>, _: &DrawMode) {}

    fn push_clip_path(&mut self, _: &ClipPath) {}

    fn push_transparency_group(
        &mut self,
        _: f32,
        _: Option<SoftMask<'a>>,
        _: BlendMode,
        _: bool,
        _: bool,
    ) {
    }

    fn draw_glyph_run(
        &mut self,
        glyph_run: &GlyphRun<'_, 'a>,
        props: DrawProps<'a>,
        draw_mode: &DrawMode,
    ) {
        let sig = (
            props.transform.as_coeffs().map(f64::to_bits),
            glyph_run.glyphs().len(),
        );
        match draw_mode {
            DrawMode::Fill(_) | DrawMode::FillAndStroke(_, _) => {
                self.last_fill_signature = Some(sig);
            }
            DrawMode::Stroke(_) => {
                if self.last_fill_signature == Some(sig) {
                    self.last_fill_signature = None;
                    return;
                }
                self.last_fill_signature = None;
            }
            DrawMode::Invisible => {
                self.last_fill_signature = None;
            }
        }

        for positioned_glyph in glyph_run.glyphs() {
            let advance = match &**positioned_glyph {
                Glyph::Outline(g) => g.advance_width().unwrap_or(500.0),
                Glyph::Type3(g) => g.advance_width().unwrap_or(500.0),
            };
            let adv = f64::from(advance.max(100.0));
            // Standard 1000-upem glyph cell (descent -200, ascent +800) transformed to top-left page pts.
            let glyph_rect = Rect::new(0.0, -200.0, adv, 800.0);
            let full_transform = props.transform * positioned_glyph.transform();
            let page_bbox = full_transform.transform_rect_bbox(glyph_rect);

            match positioned_glyph.as_unicode() {
                Some(BfString::Char(ch)) => {
                    let mut buf = [0u8; 4];
                    let s = ch.encode_utf8(&mut buf);
                    self.push_chars_in_bbox(s, page_bbox);
                }
                Some(BfString::String(s)) => {
                    self.push_chars_in_bbox(&s, page_bbox);
                }
                None => {
                    let code = positioned_glyph.char_code();
                    if (0x20..=0x7E).contains(&code) {
                        if let Some(ch) = char::from_u32(code) {
                            let mut buf = [0u8; 4];
                            let s = ch.encode_utf8(&mut buf);
                            self.push_chars_in_bbox(s, page_bbox);
                        }
                    }
                }
            }
        }
    }

    fn draw_image(&mut self, _: Image<'a, '_>, _: ImageDrawProps<'a>) {}

    fn pop_clip(&mut self) {}

    fn pop_transparency_group(&mut self) {}
}

fn escape_pdf_literal(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '(' => out.push_str("\\("),
            ')' => out.push_str("\\)"),
            '\r' => {}
            _ => out.push(ch),
        }
    }
    out
}

/// Generates a specification-compliant multi-page PDF byte stream for testing.
///
/// Each entry in `pages` becomes one US Letter (`612 x 792 pt`) page whose lines
/// (split on `'\n'`) are emitted as `(line) Tj` operators inside a valid PDF 1.4
/// object graph with xref table and `%%EOF` trailer.
#[must_use]
pub fn create_minimal_test_pdf(pages: &[&str]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n");

    let page_count = pages.len();
    let total_objects = 3 + page_count * 2;
    let mut offsets = vec![0usize; total_objects + 1];

    // Object 1: Catalog
    offsets[1] = out.len();
    out.extend_from_slice(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n");

    // Object 2: Pages tree
    offsets[2] = out.len();
    let mut kids = String::new();
    for i in 0..page_count {
        let page_obj_id = 4 + i * 2 + 1;
        if !kids.is_empty() {
            kids.push(' ');
        }
        kids.push_str(&format!("{page_obj_id} 0 R"));
    }
    out.extend_from_slice(
        format!("2 0 obj\n<< /Type /Pages /Kids [{kids}] /Count {page_count} >>\nendobj\n")
            .as_bytes(),
    );

    // Object 3: Font resource
    offsets[3] = out.len();
    out.extend_from_slice(
        b"3 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n",
    );

    for (i, page_text) in pages.iter().enumerate() {
        let content_id = 4 + i * 2;
        let page_id = content_id + 1;

        let mut stream = String::new();
        if !page_text.is_empty() {
            stream.push_str("BT\n/F1 12 Tf\n72 740 Td\n");
            for (line_idx, line) in page_text.split('\n').enumerate() {
                if line_idx > 0 {
                    stream.push_str("0 -18 Td\n");
                }
                let escaped = escape_pdf_literal(line);
                stream.push_str(&format!("({escaped}) Tj\n"));
            }
            stream.push_str("ET\n");
        }

        offsets[content_id] = out.len();
        out.extend_from_slice(
            format!(
                "{content_id} 0 obj\n<< /Length {} >>\nstream\n{stream}endstream\nendobj\n",
                stream.len()
            )
            .as_bytes(),
        );

        offsets[page_id] = out.len();
        out.extend_from_slice(
            format!(
                "{page_id} 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 3 0 R >> >> /Contents {content_id} 0 R >>\nendobj\n"
            )
            .as_bytes(),
        );
    }

    let xref_offset = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n", total_objects + 1).as_bytes());
    out.extend_from_slice(b"0000000000 65535 f \n");
    for offset in offsets.iter().skip(1) {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n",
            total_objects + 1
        )
        .as_bytes(),
    );

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    use gloss_core::DocumentId;

    fn temp_pdf_path(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "gloss-doc-backend-{tag}-{}-{}.pdf",
            std::process::id(),
            DocumentId::new()
        ))
    }

    #[test]
    fn validate_pdf_bytes_rejects_corrupt_and_short_inputs() {
        assert!(matches!(
            validate_pdf_bytes(b"short"),
            Err(DocError::InvalidPdf(_))
        ));
        assert!(matches!(
            validate_pdf_bytes(b"NOT A PDF FILE WITH ENOUGH BYTES TO PASS LEN"),
            Err(DocError::InvalidPdf(_))
        ));
        assert!(matches!(
            validate_pdf_bytes(b"%PDF-1.4\njust random bytes without structure"),
            Err(DocError::InvalidPdf(_))
        ));

        let valid = create_minimal_test_pdf(&["Hello GlossGraph"]);
        assert!(validate_pdf_bytes(&valid).is_ok());
    }

    #[test]
    fn hayro_opens_renders_non_blank_and_extracts_text() {
        let bytes = create_minimal_test_pdf(&[
            "GlossGraph Page One Anchor\nSecond line here",
            "GlossGraph Page Two Target",
        ]);
        let path = temp_pdf_path("hayro-render");
        fs::write(&path, &bytes).unwrap();

        let engine = PdfEngine::new();
        assert_eq!(engine.backend_kind(), BackendKind::Hayro);
        assert_eq!(engine.status_message(), "纯 Rust Hayro 引擎");

        let doc = engine.open_file(&path).unwrap();
        assert_eq!(doc.page_count(), 2);

        let m0 = doc.page_metrics(0).unwrap();
        assert!((m0.width_pt - 612.0).abs() < 1e-3);
        assert!((m0.height_pt - 792.0).abs() < 1e-3);

        let m1 = doc.page_metrics(1).unwrap();
        assert!((m1.width_pt - 612.0).abs() < 1e-3);
        assert!((m1.height_pt - 792.0).abs() < 1e-3);

        assert!(matches!(
            doc.page_metrics(2),
            Err(DocError::InvalidPageIndex {
                page_idx: 2,
                page_count: 2
            })
        ));

        let rendered = doc.render_page(0, 1.0).unwrap();
        assert_eq!(rendered.width, 612);
        assert_eq!(rendered.height, 792);
        assert_eq!(rendered.rgba.len(), 612 * 792 * 4);

        // Must have both white background pixels and dark text glyph pixels.
        let has_white = rendered
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .any(|px| px[0] == 255 && px[1] == 255 && px[2] == 255 && px[3] == 255);
        let has_dark = rendered
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .any(|px| px[0] < 128 && px[1] < 128 && px[2] < 128 && px[3] == 255);
        assert!(has_white, "rendered page must have white background");
        assert!(has_dark, "rendered page must contain dark text glyphs");

        let chars0 = doc.extract_chars(0).unwrap();
        let text0: String = chars0.iter().map(|c| c.ch).collect();
        assert!(
            text0.contains("GlossGraph Page One Anchor"),
            "unexpected page 0 text: {text0:?}"
        );
        assert!(
            text0.contains("Second line here"),
            "unexpected page 0 second line: {text0:?}"
        );

        let chars1 = doc.extract_chars(1).unwrap();
        let text1: String = chars1.iter().map(|c| c.ch).collect();
        assert!(
            text1.contains("GlossGraph Page Two Target"),
            "unexpected page 1 text: {text1:?}"
        );

        let _ = fs::remove_file(&path);
    }

    #[test]
    fn hayro_rejects_zero_page_and_corrupt_pdfs() {
        let zero_page_pdf = create_minimal_test_pdf(&[]);
        let zero_path = temp_pdf_path("zero-page");
        fs::write(&zero_path, &zero_page_pdf).unwrap();

        let engine = PdfEngine::new();
        let zero_res = engine.open_file(&zero_path);
        assert!(
            matches!(zero_res, Err(DocError::InvalidPdf(ref msg)) if msg.contains("0 pages")),
            "expected InvalidPdf for 0-page PDF, got: {}",
            zero_res
                .err()
                .map_or_else(|| "Ok".to_string(), |e| e.to_string())
        );

        let corrupt_path = temp_pdf_path("corrupt");
        fs::write(
            &corrupt_path,
            b"%PDF-1.4\n/Type /Catalog\ngarbage truncated %%EOF",
        )
        .unwrap();
        let corrupt_res = engine.open_file(&corrupt_path);
        assert!(
            matches!(corrupt_res, Err(DocError::InvalidPdf(_))),
            "expected InvalidPdf for corrupt PDF"
        );

        let _ = fs::remove_file(&zero_path);
        let _ = fs::remove_file(&corrupt_path);
    }

    #[test]
    fn hayro_caps_extreme_zoom_preserving_aspect_ratio() {
        let bytes = create_minimal_test_pdf(&["Zoom guard test"]);
        let doc = HayroDocument::from_bytes(bytes, "zoom-test.pdf").unwrap();

        let rendered = doc.render_page(0, 8.0).unwrap();
        assert!(rendered.width <= 4096);
        assert!(rendered.height <= 4096);
        // US Letter aspect ratio 612/792 ≈ 0.7727
        let ratio = rendered.width as f32 / rendered.height as f32;
        assert!((ratio - (612.0 / 792.0)).abs() < 0.01);
    }
}
