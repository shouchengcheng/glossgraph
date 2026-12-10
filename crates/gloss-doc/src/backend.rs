//! PDF validation, backend abstraction, pure-Rust fallback PDF reader/renderer, and test PDF builder.

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;

use crate::coords::{norm_rect_to_pixel, pdf_rect_to_norm, CharBox};
use crate::error::DocError;
use crate::pdfium_ffi::PdfiumBackend;

const MIN_PDF_BYTES: usize = 20;
const HEADER_MAGIC_WINDOW: usize = 1024;
const VALIDATION_CHUNK_BYTES: usize = 4096;

/// Active PDF rendering and text extraction backend kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BackendKind {
    /// Native PDFium shared library loaded dynamically via `libloading`.
    Pdfium,
    /// Pure-Rust deterministic fallback parser and bitmap rasterizer.
    FallbackPureRust,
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

/// Factory interface for opening PDF documents using a specific rendering engine.
pub trait PdfBackend: Send + Sync {
    /// Identifies which backend implementation this engine uses.
    fn kind(&self) -> BackendKind;

    /// Validates and opens a PDF document from `path`.
    fn open_file(&self, path: &Path) -> Result<Box<dyn LoadedPdfDocument>, DocError>;
}

/// Thread-confined handle to an opened PDF document.
pub trait LoadedPdfDocument: Send {
    /// Returns the total number of pages in the document.
    fn page_count(&self) -> u32;

    /// Returns the page dimensions in PDF points for zero-based `page_idx`.
    fn page_metrics(&self, page_idx: u32) -> Result<PageMetrics, DocError>;

    /// Rasterizes zero-based `page_idx` at `zoom` into an RGBA8 bitmap.
    fn render_page(&self, page_idx: u32, zoom: f32) -> Result<RenderedPage, DocError>;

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

/// Validates a PDF file on disk for `%PDF-` header magic and minimal structure before FFI.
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

/// Pure-Rust fallback PDF backend used when `libpdfium` is unavailable on the host.
#[derive(Debug, Default, Clone)]
pub struct FallbackPdfBackend;

impl FallbackPdfBackend {
    /// Creates a new pure-Rust fallback PDF backend.
    #[must_use]
    pub fn new() -> Self {
        Self
    }
}

impl PdfBackend for FallbackPdfBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::FallbackPureRust
    }

    fn open_file(&self, path: &Path) -> Result<Box<dyn LoadedPdfDocument>, DocError> {
        validate_pdf_file(path)?;
        let bytes = fs::read(path)?;
        let doc = FallbackPdfDocument::from_bytes(&bytes)?;
        Ok(Box::new(doc))
    }
}

/// Auto-selecting PDF engine that prefers [`PdfiumBackend`] and falls back to [`FallbackPdfBackend`].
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
    /// Probes for PDFium on the host and falls back cleanly to [`FallbackPdfBackend`] if absent.
    #[must_use]
    pub fn new() -> Self {
        match PdfiumBackend::try_load() {
            Ok(pdfium) => Self {
                backend: Box::new(pdfium),
                status_message: "PDFium native backend active".to_string(),
            },
            Err(err) => Self {
                backend: Box::new(FallbackPdfBackend::new()),
                status_message: format!("FallbackPureRust backend active ({err})"),
            },
        }
    }

    /// Creates an engine explicitly backed by [`FallbackPdfBackend`].
    #[must_use]
    pub fn fallback_only() -> Self {
        Self {
            backend: Box::new(FallbackPdfBackend::new()),
            status_message: "FallbackPureRust backend explicitly selected".to_string(),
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

    /// Opens a PDF document at `path` via the active backend.
    pub fn open_file(&self, path: &Path) -> Result<Box<dyn LoadedPdfDocument>, DocError> {
        self.backend.open_file(path)
    }
}

#[derive(Debug, Clone)]
struct ParsedPage {
    metrics: PageMetrics,
    chars: Vec<CharBox>,
}

/// Pure-Rust in-memory representation of a parsed PDF document.
#[derive(Debug, Clone)]
pub struct FallbackPdfDocument {
    pages: Vec<ParsedPage>,
}

impl FallbackPdfDocument {
    /// Parses PDF bytes into pages, metrics, and character bounding boxes.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, DocError> {
        validate_pdf_bytes(bytes)?;
        let pages = parse_pdf_pages(bytes);
        Ok(Self { pages })
    }
}

impl LoadedPdfDocument for FallbackPdfDocument {
    fn page_count(&self) -> u32 {
        self.pages.len() as u32
    }

    fn page_metrics(&self, page_idx: u32) -> Result<PageMetrics, DocError> {
        let page = self
            .pages
            .get(page_idx as usize)
            .ok_or(DocError::InvalidPageIndex {
                page_idx,
                page_count: self.page_count(),
            })?;
        Ok(page.metrics)
    }

    fn render_page(&self, page_idx: u32, zoom: f32) -> Result<RenderedPage, DocError> {
        let page = self
            .pages
            .get(page_idx as usize)
            .ok_or(DocError::InvalidPageIndex {
                page_idx,
                page_count: self.page_count(),
            })?;

        let clamped_zoom = if zoom.is_finite() {
            zoom.clamp(0.1, 8.0)
        } else {
            1.0
        };
        let width = ((page.metrics.width_pt * clamped_zoom).round() as u32).clamp(1, 8192);
        let height = ((page.metrics.height_pt * clamped_zoom).round() as u32).clamp(1, 8192);

        let total_bytes = (width as usize)
            .checked_mul(height as usize)
            .and_then(|px| px.checked_mul(4))
            .ok_or_else(|| DocError::InvalidNormRect("bitmap dimensions overflow".to_string()))?;
        let mut rgba = vec![255u8; total_bytes];

        draw_page_border(&mut rgba, width, height);
        for ch_box in &page.chars {
            if ch_box.ch.is_whitespace() {
                continue;
            }
            let (px, py, pw, ph) = norm_rect_to_pixel(ch_box.norm_rect, width, height);
            draw_glyph_block(&mut rgba, width, height, px, py, pw, ph);
        }

        Ok(RenderedPage {
            width,
            height,
            rgba: Arc::from(rgba),
        })
    }

    fn extract_chars(&self, page_idx: u32) -> Result<Vec<CharBox>, DocError> {
        let page = self
            .pages
            .get(page_idx as usize)
            .ok_or(DocError::InvalidPageIndex {
                page_idx,
                page_count: self.page_count(),
            })?;
        Ok(page.chars.clone())
    }
}

fn draw_page_border(rgba: &mut [u8], width: u32, height: u32) {
    let border_color = [203u8, 213, 225, 255];
    for x in 0..width {
        set_pixel(rgba, width, height, x, 0, border_color);
        set_pixel(rgba, width, height, x, height - 1, border_color);
    }
    for y in 0..height {
        set_pixel(rgba, width, height, 0, y, border_color);
        set_pixel(rgba, width, height, width - 1, y, border_color);
    }
}

fn draw_glyph_block(rgba: &mut [u8], img_w: u32, img_h: u32, px: u32, py: u32, pw: u32, ph: u32) {
    let inset_x = usize::from(pw >= 4);
    let inset_y = usize::from(ph >= 5);
    let x0 = (px as usize + inset_x).min(img_w as usize);
    let y0 = (py as usize + inset_y).min(img_h as usize);
    let x1 = ((px + pw) as usize).saturating_sub(inset_x).max(x0 + 1);
    let y1 = ((py + ph) as usize).saturating_sub(inset_y).max(y0 + 1);

    let glyph_color = [45u8, 55, 72, 255];
    for y in y0..y1.min(img_h as usize) {
        for x in x0..x1.min(img_w as usize) {
            set_pixel(rgba, img_w, img_h, x as u32, y as u32, glyph_color);
        }
    }
}

fn set_pixel(rgba: &mut [u8], width: u32, height: u32, x: u32, y: u32, color: [u8; 4]) {
    if x < width && y < height {
        let idx = ((y as usize) * (width as usize) + (x as usize)) * 4;
        if idx + 4 <= rgba.len() {
            rgba[idx..idx + 4].copy_from_slice(&color);
        }
    }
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

// ============================================================================
// Pure-Rust fallback PDF parsing helpers
// ============================================================================

fn is_pdf_whitespace(b: u8) -> bool {
    matches!(b, b' ' | b'\n' | b'\r' | b'\t' | b'\x0c' | 0)
}

fn is_pdf_delimiter(b: u8) -> bool {
    matches!(
        b,
        b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
    )
}

fn is_token_boundary(bytes: &[u8], idx: usize) -> bool {
    if idx == 0 {
        return true;
    }
    let prev = bytes[idx - 1];
    is_pdf_whitespace(prev) || is_pdf_delimiter(prev)
}

fn parse_pdf_objects(bytes: &[u8]) -> BTreeMap<u32, &[u8]> {
    let mut objects = BTreeMap::new();
    let mut pos = 0usize;

    while pos < bytes.len() {
        let Some(obj_rel) = find_subslice(&bytes[pos..], b"obj") else {
            break;
        };
        let obj_pos = pos + obj_rel;
        let after_obj = obj_pos + 3;
        if !is_token_boundary(bytes, obj_pos)
            || (after_obj < bytes.len()
                && !is_pdf_whitespace(bytes[after_obj])
                && !is_pdf_delimiter(bytes[after_obj]))
        {
            pos = after_obj;
            continue;
        }

        // Look backward for `<obj_num> <gen_num>` immediately preceding `obj`.
        let Some(obj_num) = parse_preceding_obj_num(bytes, obj_pos) else {
            pos = after_obj;
            continue;
        };

        let body_start = skip_ws(bytes, after_obj);
        let mut scan = body_start;
        let body_end = loop {
            if let Some(endobj_rel) = find_subslice(&bytes[scan..], b"endobj") {
                let endobj_pos = scan + endobj_rel;
                if let Some(stream_rel) = find_subslice(&bytes[scan..endobj_pos], b"stream") {
                    let stream_pos = scan + stream_rel;
                    if is_stream_keyword(bytes, stream_pos) {
                        if let Some(endstream_rel) =
                            find_subslice(&bytes[stream_pos..], b"endstream")
                        {
                            scan = stream_pos + endstream_rel + "endstream".len();
                            continue;
                        }
                    }
                }
                break endobj_pos;
            } else {
                break bytes.len();
            }
        };

        objects.insert(obj_num, &bytes[body_start..body_end]);
        pos = (body_end + "endobj".len()).min(bytes.len());
    }

    objects
}

fn parse_preceding_obj_num(bytes: &[u8], obj_pos: usize) -> Option<u32> {
    let mut i = obj_pos;
    while i > 0 && is_pdf_whitespace(bytes[i - 1]) {
        i -= 1;
    }
    let gen_end = i;
    while i > 0 && bytes[i - 1].is_ascii_digit() {
        i -= 1;
    }
    if i == gen_end {
        return None;
    }
    while i > 0 && is_pdf_whitespace(bytes[i - 1]) {
        i -= 1;
    }
    let num_end = i;
    while i > 0 && bytes[i - 1].is_ascii_digit() {
        i -= 1;
    }
    if i == num_end || (i > 0 && !is_pdf_whitespace(bytes[i - 1])) {
        return None;
    }
    std::str::from_utf8(&bytes[i..num_end]).ok()?.parse().ok()
}

fn skip_ws(bytes: &[u8], mut idx: usize) -> usize {
    while idx < bytes.len() && is_pdf_whitespace(bytes[idx]) {
        idx += 1;
    }
    idx
}

fn is_stream_keyword(bytes: &[u8], pos: usize) -> bool {
    if !is_token_boundary(bytes, pos) {
        return false;
    }
    let after = pos + "stream".len();
    after < bytes.len() && matches!(bytes[after], b'\n' | b'\r')
}

fn has_type_name(dict_bytes: &[u8], name: &[u8]) -> bool {
    let mut idx = 0usize;
    while let Some(rel) = find_subslice(&dict_bytes[idx..], b"/Type") {
        let mut cursor = idx + rel + 5;
        cursor = skip_ws(dict_bytes, cursor);
        if dict_bytes.get(cursor) == Some(&b'/') {
            cursor += 1;
            if dict_bytes[cursor..].starts_with(name) {
                let end = cursor + name.len();
                if end == dict_bytes.len()
                    || is_pdf_whitespace(dict_bytes[end])
                    || is_pdf_delimiter(dict_bytes[end])
                {
                    return true;
                }
            }
        }
        idx += rel + 5;
    }
    false
}

fn find_key_value_slice<'a>(dict: &'a [u8], key: &[u8]) -> Option<&'a [u8]> {
    let mut idx = 0usize;
    while let Some(rel) = find_subslice(&dict[idx..], key) {
        let pos = idx + rel;
        let after = pos + key.len();
        if after < dict.len() && (is_pdf_whitespace(dict[after]) || is_pdf_delimiter(dict[after])) {
            return Some(&dict[skip_ws(dict, after)..]);
        }
        idx = after;
    }
    None
}

fn parse_indirect_ref(slice: &[u8]) -> Option<u32> {
    let mut pos = skip_ws(slice, 0);
    let start = pos;
    while pos < slice.len() && slice[pos].is_ascii_digit() {
        pos += 1;
    }
    if pos == start {
        return None;
    }
    let obj_num: u32 = std::str::from_utf8(&slice[start..pos]).ok()?.parse().ok()?;
    pos = skip_ws(slice, pos);
    let gen_start = pos;
    while pos < slice.len() && slice[pos].is_ascii_digit() {
        pos += 1;
    }
    if pos == gen_start {
        return None;
    }
    pos = skip_ws(slice, pos);
    if slice.get(pos) == Some(&b'R') {
        Some(obj_num)
    } else {
        None
    }
}

fn parse_refs_list(slice: &[u8]) -> Vec<u32> {
    let slice = &slice[skip_ws(slice, 0)..];
    if slice.first() == Some(&b'[') {
        let mut refs = Vec::new();
        let mut idx = 1usize;
        while idx < slice.len() {
            idx = skip_ws(slice, idx);
            if slice.get(idx) == Some(&b']') {
                break;
            }
            if let Some(obj_num) = parse_indirect_ref(&slice[idx..]) {
                refs.push(obj_num);
                if let Some(r_pos) = find_subslice(&slice[idx..], b"R") {
                    idx += r_pos + 1;
                    continue;
                }
            }
            idx += 1;
        }
        refs
    } else if let Some(single) = parse_indirect_ref(slice) {
        vec![single]
    } else {
        Vec::new()
    }
}

fn parse_mediabox(dict: &[u8]) -> Option<PageMetrics> {
    let val = find_key_value_slice(dict, b"/MediaBox")?;
    if val.first() != Some(&b'[') {
        return None;
    }
    let end = val.iter().position(|&b| b == b']')?;
    let inside = std::str::from_utf8(&val[1..end]).ok()?;
    let nums: Vec<f32> = inside
        .split_whitespace()
        .filter_map(|s| s.parse::<f32>().ok())
        .collect();
    if nums.len() >= 4 {
        let width_pt = (nums[2] - nums[0]).abs();
        let height_pt = (nums[3] - nums[1]).abs();
        if width_pt > 0.0 && height_pt > 0.0 {
            return Some(PageMetrics {
                width_pt,
                height_pt,
            });
        }
    }
    None
}

fn parse_pages_count_hint(dict: &[u8]) -> Option<u32> {
    let val = find_key_value_slice(dict, b"/Count")?;
    let mut end = 0usize;
    while end < val.len() && val[end].is_ascii_digit() {
        end += 1;
    }
    if end == 0 {
        return None;
    }
    std::str::from_utf8(&val[..end]).ok()?.parse().ok()
}

fn extract_stream_bytes(obj_body: &[u8]) -> Option<&[u8]> {
    let stream_rel = find_subslice(obj_body, b"stream")?;
    if !is_stream_keyword(obj_body, stream_rel) {
        return None;
    }
    let header_slice = &obj_body[..stream_rel];
    // Skip compressed streams gracefully in pure-Rust fallback mode.
    if find_subslice(header_slice, b"/FlateDecode").is_some()
        || find_subslice(header_slice, b"/LZWDecode").is_some()
        || find_subslice(header_slice, b"/ASCII85Decode").is_some()
    {
        return None;
    }

    let mut data_start = stream_rel + "stream".len();
    if obj_body.get(data_start..data_start + 2) == Some(b"\r\n") {
        data_start += 2;
    } else if matches!(obj_body.get(data_start), Some(b'\n' | b'\r')) {
        data_start += 1;
    }

    let endstream_rel = find_subslice(&obj_body[data_start..], b"endstream")?;
    let mut data_end = data_start + endstream_rel;
    if data_end >= data_start + 2 && &obj_body[data_end - 2..data_end] == b"\r\n" {
        data_end -= 2;
    } else if data_end > data_start && matches!(obj_body[data_end - 1], b'\n' | b'\r') {
        data_end -= 1;
    }

    Some(&obj_body[data_start..data_end])
}

fn parse_pdf_pages(bytes: &[u8]) -> Vec<ParsedPage> {
    let objects = parse_pdf_objects(bytes);
    let default_metrics = PageMetrics {
        width_pt: 612.0,
        height_pt: 792.0,
    };

    let mut page_entries: Vec<(u32, PageMetrics)> = Vec::new();
    let mut explicit_zero_pages = false;

    if let Some((_cat_id, cat_body)) = objects
        .iter()
        .find(|(_, body)| has_type_name(body, b"Catalog"))
    {
        if let Some(pages_slice) = find_key_value_slice(cat_body, b"/Pages") {
            if let Some(root_pages_id) = parse_indirect_ref(pages_slice) {
                if let Some(root_body) = objects.get(&root_pages_id) {
                    if parse_pages_count_hint(root_body) == Some(0) {
                        explicit_zero_pages = true;
                    }
                }
                let mut visited = HashSet::new();
                collect_pages_tree(
                    root_pages_id,
                    default_metrics,
                    &objects,
                    &mut visited,
                    &mut page_entries,
                );
            }
        }
    }

    if page_entries.is_empty() && !explicit_zero_pages {
        for (&obj_id, body) in &objects {
            if has_type_name(body, b"Page") {
                let metrics = parse_mediabox(body).unwrap_or(default_metrics);
                page_entries.push((obj_id, metrics));
            }
        }
    }

    page_entries
        .into_iter()
        .map(|(page_id, metrics)| {
            let mut combined_stream = Vec::new();
            if let Some(page_body) = objects.get(&page_id) {
                if let Some(contents_slice) = find_key_value_slice(page_body, b"/Contents") {
                    for content_id in parse_refs_list(contents_slice) {
                        if let Some(content_obj) = objects.get(&content_id) {
                            if let Some(stream) = extract_stream_bytes(content_obj) {
                                combined_stream.extend_from_slice(stream);
                                combined_stream.push(b'\n');
                            }
                        }
                    }
                }
            }
            let chars = parse_content_stream_chars(&combined_stream, metrics);
            ParsedPage { metrics, chars }
        })
        .collect()
}

fn collect_pages_tree(
    node_id: u32,
    inherited_metrics: PageMetrics,
    objects: &BTreeMap<u32, &[u8]>,
    visited: &mut HashSet<u32>,
    out: &mut Vec<(u32, PageMetrics)>,
) {
    if !visited.insert(node_id) {
        return;
    }
    let Some(body) = objects.get(&node_id) else {
        return;
    };
    let metrics = parse_mediabox(body).unwrap_or(inherited_metrics);
    if has_type_name(body, b"Pages") {
        if let Some(kids_slice) = find_key_value_slice(body, b"/Kids") {
            for child_id in parse_refs_list(kids_slice) {
                collect_pages_tree(child_id, metrics, objects, visited, out);
            }
        }
    } else if has_type_name(body, b"Page") || find_key_value_slice(body, b"/Contents").is_some() {
        out.push((node_id, metrics));
    }
}

#[derive(Debug, Clone)]
enum StreamToken {
    Number(f32),
    Name,
    Text(Vec<u8>),
    Array(Vec<StreamToken>),
    Op(Vec<u8>),
}

fn tokenize_content_stream(stream: &[u8]) -> Vec<StreamToken> {
    let mut tokens = Vec::new();
    let mut i = 0usize;

    while i < stream.len() {
        let b = stream[i];
        if is_pdf_whitespace(b) {
            i += 1;
            continue;
        }
        if b == b'%' {
            while i < stream.len() && stream[i] != b'\n' && stream[i] != b'\r' {
                i += 1;
            }
            continue;
        }
        if b == b'(' {
            let (text, next_i) = read_literal_string(stream, i);
            tokens.push(StreamToken::Text(text));
            i = next_i;
            continue;
        }
        if b == b'<' {
            if stream.get(i + 1) == Some(&b'<') {
                i += 2;
                continue;
            }
            let (text, next_i) = read_hex_string(stream, i);
            tokens.push(StreamToken::Text(text));
            i = next_i;
            continue;
        }
        if b == b'>' && stream.get(i + 1) == Some(&b'>') {
            i += 2;
            continue;
        }
        if b == b'[' {
            let (arr, next_i) = read_array(stream, i + 1);
            tokens.push(StreamToken::Array(arr));
            i = next_i;
            continue;
        }
        if b == b'/' {
            i += 1;
            while i < stream.len() && !is_pdf_whitespace(stream[i]) && !is_pdf_delimiter(stream[i])
            {
                i += 1;
            }
            tokens.push(StreamToken::Name);
            continue;
        }
        if b == b']' {
            i += 1;
            continue;
        }

        let start = i;
        while i < stream.len() && !is_pdf_whitespace(stream[i]) && !is_pdf_delimiter(stream[i]) {
            i += 1;
        }
        let word = &stream[start..i];
        if let Ok(s) = std::str::from_utf8(word) {
            if let Ok(num) = s.parse::<f32>() {
                tokens.push(StreamToken::Number(num));
                continue;
            }
        }
        tokens.push(StreamToken::Op(word.to_vec()));
    }

    tokens
}

fn read_array(stream: &[u8], mut i: usize) -> (Vec<StreamToken>, usize) {
    let mut items = Vec::new();
    while i < stream.len() {
        let b = stream[i];
        if is_pdf_whitespace(b) {
            i += 1;
            continue;
        }
        if b == b']' {
            return (items, i + 1);
        }
        if b == b'(' {
            let (text, next_i) = read_literal_string(stream, i);
            items.push(StreamToken::Text(text));
            i = next_i;
            continue;
        }
        if b == b'<' {
            let (text, next_i) = read_hex_string(stream, i);
            items.push(StreamToken::Text(text));
            i = next_i;
            continue;
        }
        let start = i;
        while i < stream.len() && !is_pdf_whitespace(stream[i]) && !is_pdf_delimiter(stream[i]) {
            i += 1;
        }
        if i == start {
            i += 1;
            continue;
        }
        if let Ok(s) = std::str::from_utf8(&stream[start..i]) {
            if let Ok(num) = s.parse::<f32>() {
                items.push(StreamToken::Number(num));
            }
        }
    }
    (items, i)
}

fn read_literal_string(stream: &[u8], start: usize) -> (Vec<u8>, usize) {
    let mut out = Vec::new();
    let mut i = start + 1;
    let mut depth = 1usize;

    while i < stream.len() && depth > 0 {
        let b = stream[i];
        match b {
            b'\\' => {
                i += 1;
                if i >= stream.len() {
                    break;
                }
                match stream[i] {
                    b'n' => out.push(b'\n'),
                    b'r' => out.push(b'\r'),
                    b't' => out.push(b'\t'),
                    b'b' => out.push(0x08),
                    b'f' => out.push(0x0c),
                    b'(' => out.push(b'('),
                    b')' => out.push(b')'),
                    b'\\' => out.push(b'\\'),
                    b'\r' => {
                        if stream.get(i + 1) == Some(&b'\n') {
                            i += 1;
                        }
                    }
                    b'\n' => {}
                    c if (b'0'..=b'7').contains(&c) => {
                        let mut val = (c - b'0') as u16;
                        for _ in 0..2 {
                            if let Some(&next) = stream.get(i + 1) {
                                if (b'0'..=b'7').contains(&next) {
                                    val = val * 8 + (next - b'0') as u16;
                                    i += 1;
                                    continue;
                                }
                            }
                            break;
                        }
                        out.push((val & 0xFF) as u8);
                    }
                    other => out.push(other),
                }
                i += 1;
            }
            b'(' => {
                depth += 1;
                out.push(b'(');
                i += 1;
            }
            b')' => {
                depth -= 1;
                if depth > 0 {
                    out.push(b')');
                }
                i += 1;
            }
            other => {
                out.push(other);
                i += 1;
            }
        }
    }

    (out, i)
}

fn read_hex_string(stream: &[u8], start: usize) -> (Vec<u8>, usize) {
    let mut hex_digits = Vec::new();
    let mut i = start + 1;
    while i < stream.len() {
        let b = stream[i];
        i += 1;
        if b == b'>' {
            break;
        }
        if b.is_ascii_hexdigit() {
            hex_digits.push(b);
        }
    }
    if hex_digits.len() % 2 == 1 {
        hex_digits.push(b'0');
    }
    let mut out = Vec::with_capacity(hex_digits.len() / 2);
    for pair in hex_digits.as_chunks::<2>().0 {
        if let Ok(s) = std::str::from_utf8(pair) {
            if let Ok(byte) = u8::from_str_radix(s, 16) {
                out.push(byte);
            }
        }
    }
    (out, i)
}

fn parse_content_stream_chars(stream: &[u8], metrics: PageMetrics) -> Vec<CharBox> {
    let tokens = tokenize_content_stream(stream);
    let mut operands: Vec<StreamToken> = Vec::new();
    let mut chars = Vec::new();

    let mut in_text = false;
    let mut font_size = 12.0f32;
    let mut leading = 0.0f32;
    let mut line_x = 0.0f32;
    let mut line_y = 0.0f32;
    let mut tx = 0.0f32;
    let mut ty = 0.0f32;
    let mut char_index = 0u32;

    for token in tokens {
        match token {
            StreamToken::Op(op) => {
                match op.as_slice() {
                    b"BT" => {
                        in_text = true;
                        line_x = 0.0;
                        line_y = 0.0;
                        tx = 0.0;
                        ty = 0.0;
                        leading = 0.0;
                    }
                    b"ET" => {
                        in_text = false;
                    }
                    b"Tf" => {
                        if let Some(StreamToken::Number(sz)) = operands.last() {
                            if sz.is_finite() && *sz > 0.0 {
                                font_size = sz.clamp(1.0, 200.0);
                            }
                        }
                    }
                    b"TL" => {
                        if let Some(StreamToken::Number(l)) = operands.last() {
                            leading = *l;
                        }
                    }
                    b"Td" if operands.len() >= 2 => {
                        if let (Some(StreamToken::Number(dx)), Some(StreamToken::Number(dy))) =
                            (operands.get(operands.len() - 2), operands.last())
                        {
                            line_x += *dx;
                            line_y += *dy;
                            tx = line_x;
                            ty = line_y;
                        }
                    }
                    b"TD" if operands.len() >= 2 => {
                        if let (Some(StreamToken::Number(dx)), Some(StreamToken::Number(dy))) =
                            (operands.get(operands.len() - 2), operands.last())
                        {
                            leading = -*dy;
                            line_x += *dx;
                            line_y += *dy;
                            tx = line_x;
                            ty = line_y;
                        }
                    }
                    b"Tm" if operands.len() >= 6 => {
                        let base = operands.len() - 6;
                        if let (Some(StreamToken::Number(e)), Some(StreamToken::Number(f))) =
                            (operands.get(base + 4), operands.get(base + 5))
                        {
                            line_x = *e;
                            line_y = *f;
                            tx = line_x;
                            ty = line_y;
                        }
                    }
                    b"T*" => {
                        line_y -= leading;
                        tx = line_x;
                        ty = line_y;
                    }
                    b"Tj" if in_text => {
                        if let Some(StreamToken::Text(bytes)) = operands.last() {
                            emit_text_bytes(
                                bytes,
                                &mut tx,
                                ty,
                                font_size,
                                metrics,
                                &mut char_index,
                                &mut chars,
                            );
                        }
                    }
                    b"TJ" if in_text => {
                        if let Some(StreamToken::Array(items)) = operands.last() {
                            for item in items {
                                match item {
                                    StreamToken::Text(bytes) => {
                                        emit_text_bytes(
                                            bytes,
                                            &mut tx,
                                            ty,
                                            font_size,
                                            metrics,
                                            &mut char_index,
                                            &mut chars,
                                        );
                                    }
                                    StreamToken::Number(kern) => {
                                        tx -= (*kern / 1000.0) * font_size;
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                    b"'" | b"\"" if in_text => {
                        line_y -= leading;
                        tx = line_x;
                        ty = line_y;
                        if let Some(StreamToken::Text(bytes)) = operands.last() {
                            emit_text_bytes(
                                bytes,
                                &mut tx,
                                ty,
                                font_size,
                                metrics,
                                &mut char_index,
                                &mut chars,
                            );
                        }
                    }
                    _ => {}
                }
                operands.clear();
            }
            other => {
                operands.push(other);
            }
        }
    }

    chars
}

fn emit_text_bytes(
    bytes: &[u8],
    tx: &mut f32,
    ty: f32,
    font_size: f32,
    metrics: PageMetrics,
    char_index: &mut u32,
    out: &mut Vec<CharBox>,
) {
    let text = String::from_utf8_lossy(bytes);
    let char_w = (font_size * 0.52).max(1.0);
    let bottom_pt = (ty - font_size * 0.2).clamp(0.0, metrics.height_pt);
    let top_pt = (ty + font_size * 0.8).clamp(0.0, metrics.height_pt);

    for ch in text.chars() {
        if ch == '\0' {
            continue;
        }
        let left_pt = tx.clamp(0.0, metrics.width_pt);
        let right_pt = (*tx + char_w).clamp(0.0, metrics.width_pt);
        *tx += char_w;

        if let Some(norm_rect) = pdf_rect_to_norm(
            left_pt,
            top_pt,
            right_pt,
            bottom_pt,
            metrics.width_pt,
            metrics.height_pt,
        ) {
            out.push(CharBox {
                char_index: *char_index,
                ch,
                norm_rect,
            });
            *char_index = char_index.saturating_add(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    use gloss_core::DocumentId;

    use crate::coords::extract_text_selection;

    fn temp_test_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "gloss-doc-{tag}-{}-{}",
            std::process::id(),
            DocumentId::new()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn validate_pdf_rejects_invalid_and_accepts_valid_inputs() {
        assert!(matches!(
            validate_pdf_bytes(b""),
            Err(DocError::InvalidPdf(_))
        ));
        assert!(matches!(
            validate_pdf_bytes(b"%PDF-1.4\n%%EOF"),
            Err(DocError::InvalidPdf(_))
        ));
        assert!(matches!(
            validate_pdf_bytes(b"<html><body>Not a PDF</body></html>"),
            Err(DocError::InvalidPdf(_))
        ));
        assert!(matches!(
            validate_pdf_bytes(b"%PDF-XYZ\n1 0 obj\n<< /Type /Catalog >>\n%%EOF"),
            Err(DocError::InvalidPdf(_))
        ));
        assert!(matches!(
            validate_pdf_bytes(b"%PDF-1.4\nrandom garbage bytes with no structure markers"),
            Err(DocError::InvalidPdf(_))
        ));

        let mut offset_late = vec![b' '; 1100];
        offset_late.extend_from_slice(b"%PDF-1.4\n1 0 obj << /Type /Catalog >> endobj\n%%EOF");
        assert!(matches!(
            validate_pdf_bytes(&offset_late),
            Err(DocError::InvalidPdf(_))
        ));

        let valid = create_minimal_test_pdf(&["Hello PDF"]);
        assert!(validate_pdf_bytes(&valid).is_ok());

        let dir = temp_test_dir("validate");
        let invalid_file = dir.join("bad.pdf");
        fs::write(&invalid_file, b"plain text not pdf at all here").unwrap();
        assert!(matches!(
            validate_pdf_file(&invalid_file),
            Err(DocError::InvalidPdf(_))
        ));

        let valid_file = dir.join("good.pdf");
        fs::write(&valid_file, &valid).unwrap();
        assert!(validate_pdf_file(&valid_file).is_ok());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn fallback_backend_opens_renders_and_extracts_multipage_pdf() {
        let dir = temp_test_dir("fallback");
        let pdf_path = dir.join("sample.pdf");
        let bytes = create_minimal_test_pdf(&["Hello GlossGraph\nSecond line", "Page Two Text"]);
        fs::write(&pdf_path, &bytes).unwrap();

        let backend = FallbackPdfBackend::new();
        assert_eq!(backend.kind(), BackendKind::FallbackPureRust);

        let doc = backend.open_file(&pdf_path).unwrap();
        assert_eq!(doc.page_count(), 2);

        let metrics0 = doc.page_metrics(0).unwrap();
        assert_eq!(metrics0.width_pt, 612.0);
        assert_eq!(metrics0.height_pt, 792.0);
        assert!(matches!(
            doc.page_metrics(2),
            Err(DocError::InvalidPageIndex {
                page_idx: 2,
                page_count: 2
            })
        ));

        let page0 = doc.render_page(0, 1.0).unwrap();
        assert_eq!(page0.width, 612);
        assert_eq!(page0.height, 792);
        assert_eq!(page0.rgba.len(), 612 * 792 * 4);
        // Verify deterministic white background and dark glyph pixels exist
        assert!(page0
            .rgba
            .as_chunks::<4>()
            .0
            .contains(&[255, 255, 255, 255]));
        assert!(page0.rgba.as_chunks::<4>().0.contains(&[45, 55, 72, 255]));

        let chars0 = doc.extract_chars(0).unwrap();
        let all_rect = gloss_core::NormRect::new(0.0, 0.0, 1.0, 1.0).unwrap();
        let sel0 = extract_text_selection(&chars0, all_rect).unwrap();
        assert_eq!(sel0.text, "Hello GlossGraph\nSecond line");
        assert_eq!(sel0.quads.len(), 2);

        let chars1 = doc.extract_chars(1).unwrap();
        let sel1 = extract_text_selection(&chars1, all_rect).unwrap();
        assert_eq!(sel1.text, "Page Two Text");
        assert_eq!(sel1.quads.len(), 1);

        let engine = PdfEngine::new();
        assert!(!engine.status_message().is_empty());

        let _ = fs::remove_dir_all(&dir);
    }
}
