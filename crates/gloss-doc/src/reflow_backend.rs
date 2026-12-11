//! Pure-Rust reflowable document backend (`.md`, `.txt`, `.epub`) with fixed logical
//! virtual pagination (`595 x 842 pt`), `cosmic-text` layout/rasterization, and normalized
//! coordinate text extraction.

use std::collections::HashMap;
use std::fs;
use std::io::{Cursor, Read};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use cosmic_text::{
    Attrs, Buffer, Color, Family, FontSystem, Metrics, Shaping, SwashCache, Weight, Wrap,
};
use gloss_core::{DocumentFormat, NormRect};
use pulldown_cmark::{Event, HeadingLevel, Parser, Tag, TagEnd};
use zip::ZipArchive;

use crate::backend::{
    DocumentBackend, LoadedPdfDocument, PageMetrics, RenderedPage, MAX_RENDER_DIMENSION_PX,
    MAX_ZOOM, MIN_ZOOM,
};
use crate::coords::{extract_text_selection, CharBox};
use crate::error::DocError;

/// Fixed logical page width in typographic points (A4 width) for zero-drift virtual pagination.
pub const VIRTUAL_PAGE_WIDTH_PT: f32 = 595.0;
/// Fixed logical page height in typographic points (A4 height) for zero-drift virtual pagination.
pub const VIRTUAL_PAGE_HEIGHT_PT: f32 = 842.0;
/// Fixed page margin in typographic points on all four sides.
pub const VIRTUAL_PAGE_MARGIN_PT: f32 = 40.0;

const CONTENT_WIDTH_PT: f32 = VIRTUAL_PAGE_WIDTH_PT - 2.0 * VIRTUAL_PAGE_MARGIN_PT;
const CONTENT_BOTTOM_PT: f32 = VIRTUAL_PAGE_HEIGHT_PT - VIRTUAL_PAGE_MARGIN_PT;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlockKind {
    Heading(u8),
    Paragraph,
    ListItem,
    BlockQuote,
    CodeBlock,
}

#[derive(Debug, Clone, Copy)]
struct BlockStyle {
    font_size_pt: f32,
    line_height_pt: f32,
    spacing_before_pt: f32,
    spacing_after_pt: f32,
    indent_pt: f32,
    bold: bool,
    monospace: bool,
    color: [u8; 3],
}

impl BlockKind {
    fn style(self) -> BlockStyle {
        match self {
            Self::Heading(1) => BlockStyle {
                font_size_pt: 22.0,
                line_height_pt: 30.0,
                spacing_before_pt: 12.0,
                spacing_after_pt: 8.0,
                indent_pt: 0.0,
                bold: true,
                monospace: false,
                color: [22, 24, 28],
            },
            Self::Heading(2) => BlockStyle {
                font_size_pt: 18.0,
                line_height_pt: 25.0,
                spacing_before_pt: 10.0,
                spacing_after_pt: 6.0,
                indent_pt: 0.0,
                bold: true,
                monospace: false,
                color: [26, 28, 34],
            },
            Self::Heading(_) => BlockStyle {
                font_size_pt: 15.0,
                line_height_pt: 21.0,
                spacing_before_pt: 8.0,
                spacing_after_pt: 4.0,
                indent_pt: 0.0,
                bold: true,
                monospace: false,
                color: [32, 35, 42],
            },
            Self::Paragraph => BlockStyle {
                font_size_pt: 12.5,
                line_height_pt: 19.0,
                spacing_before_pt: 0.0,
                spacing_after_pt: 8.0,
                indent_pt: 0.0,
                bold: false,
                monospace: false,
                color: [30, 32, 36],
            },
            Self::ListItem => BlockStyle {
                font_size_pt: 12.5,
                line_height_pt: 19.0,
                spacing_before_pt: 0.0,
                spacing_after_pt: 4.0,
                indent_pt: 14.0,
                bold: false,
                monospace: false,
                color: [30, 32, 36],
            },
            Self::BlockQuote => BlockStyle {
                font_size_pt: 12.0,
                line_height_pt: 18.5,
                spacing_before_pt: 4.0,
                spacing_after_pt: 8.0,
                indent_pt: 16.0,
                bold: false,
                monospace: false,
                color: [86, 92, 102],
            },
            Self::CodeBlock => BlockStyle {
                font_size_pt: 10.5,
                line_height_pt: 16.0,
                spacing_before_pt: 4.0,
                spacing_after_pt: 8.0,
                indent_pt: 10.0,
                bold: false,
                monospace: true,
                color: [36, 41, 47],
            },
        }
    }
}

#[derive(Debug, Clone)]
struct StyledBlock {
    kind: BlockKind,
    text: String,
}

#[derive(Debug, Clone)]
struct VirtualLine {
    text: String,
    x_pt: f32,
    y_pt: f32,
    height_pt: f32,
    kind: BlockKind,
    norm_rect: NormRect,
}

#[derive(Debug, Clone)]
struct VirtualPage {
    lines: Vec<VirtualLine>,
}

struct SharedTextEngine {
    font_system: FontSystem,
    swash_cache: SwashCache,
    has_system_fonts: bool,
}

fn shared_text_engine() -> &'static Mutex<SharedTextEngine> {
    static ENGINE: OnceLock<Mutex<SharedTextEngine>> = OnceLock::new();
    ENGINE.get_or_init(|| {
        let font_system = FontSystem::new();
        let has_system_fonts = !font_system.db().is_empty();
        Mutex::new(SharedTextEngine {
            font_system,
            swash_cache: SwashCache::new(),
            has_system_fonts,
        })
    })
}

/// Pure-Rust reflowable document backend for Markdown (`.md`), PlainText (`.txt`), and EPUB (`.epub`).
///
/// Paginates content onto fixed `595 x 842 pt` virtual pages so page counts and normalized
/// `[0, 1] x [0, 1]` anchor coordinates remain invariant across window resizes.
#[derive(Debug, Clone)]
pub struct ReflowTextBackend {
    format: DocumentFormat,
    pages: Vec<VirtualPage>,
}

impl ReflowTextBackend {
    /// Opens and paginates a Markdown, PlainText, or EPUB document from disk.
    pub fn open_file(path: &Path, format: DocumentFormat) -> Result<Self, DocError> {
        let bytes = fs::read(path)?;
        Self::from_bytes(&bytes, format, &path.display().to_string())
    }

    /// Parses and paginates a Markdown, PlainText, or EPUB document from in-memory bytes.
    pub fn from_bytes(
        bytes: &[u8],
        format: DocumentFormat,
        source_label: &str,
    ) -> Result<Self, DocError> {
        let blocks = match format {
            DocumentFormat::Markdown => {
                let text = String::from_utf8_lossy(bytes);
                parse_markdown(&text)
            }
            DocumentFormat::PlainText => {
                let text = String::from_utf8_lossy(bytes);
                parse_plain_text(&text)
            }
            DocumentFormat::Epub => parse_epub(bytes, source_label)?,
            other => {
                return Err(DocError::UnsupportedFormat(format!(
                    "ReflowTextBackend does not handle format {other:?}"
                )));
            }
        };

        let pages = paginate_blocks(&blocks);
        Ok(Self { format, pages })
    }

    fn validate_page_idx(&self, page_idx: u32) -> Result<&VirtualPage, DocError> {
        self.pages
            .get(page_idx as usize)
            .ok_or(DocError::InvalidPageIndex {
                page_idx,
                page_count: self.pages.len() as u32,
            })
    }
}

impl DocumentBackend for ReflowTextBackend {
    fn format(&self) -> DocumentFormat {
        self.format
    }

    fn page_count(&self) -> u32 {
        self.pages.len() as u32
    }

    fn page_size_pt(&self, page_idx: u32) -> Result<(f32, f32), DocError> {
        let _ = self.validate_page_idx(page_idx)?;
        Ok((VIRTUAL_PAGE_WIDTH_PT, VIRTUAL_PAGE_HEIGHT_PT))
    }

    fn render_page_rgba(&self, page_idx: u32, scale_factor: f32) -> Result<RenderedPage, DocError> {
        let page = self.validate_page_idx(page_idx)?;

        let clamped_scale = if scale_factor.is_finite() {
            scale_factor.clamp(MIN_ZOOM, MAX_ZOOM)
        } else {
            1.0
        };
        let max_scale = (MAX_RENDER_DIMENSION_PX / VIRTUAL_PAGE_HEIGHT_PT).max(0.01);
        let min_scale = 1.0 / VIRTUAL_PAGE_WIDTH_PT;
        let effective_scale = clamped_scale.min(max_scale).max(min_scale);

        let width = ((VIRTUAL_PAGE_WIDTH_PT * effective_scale).round() as u32)
            .clamp(1, MAX_RENDER_DIMENSION_PX as u32);
        let height = ((VIRTUAL_PAGE_HEIGHT_PT * effective_scale).round() as u32)
            .clamp(1, MAX_RENDER_DIMENSION_PX as u32);

        let mut rgba = vec![255u8; (width as usize) * (height as usize) * 4];
        let mut engine = shared_text_engine()
            .lock()
            .unwrap_or_else(|e| e.into_inner());

        for line in &page.lines {
            let style = line.kind.style();

            // Subtle structural decorations for code blocks and blockquotes.
            if matches!(line.kind, BlockKind::CodeBlock) {
                let bg_x = ((VIRTUAL_PAGE_MARGIN_PT + style.indent_pt - 6.0) * effective_scale)
                    .max(0.0) as i32;
                let bg_y = (line.y_pt * effective_scale).max(0.0) as i32;
                let bg_w =
                    ((CONTENT_WIDTH_PT - style.indent_pt + 12.0) * effective_scale).round() as i32;
                let bg_h = (line.height_pt * effective_scale).ceil() as i32;
                fill_rect(
                    &mut rgba,
                    width,
                    height,
                    bg_x,
                    bg_y,
                    bg_w,
                    bg_h,
                    [244, 245, 247, 255],
                );
            } else if matches!(line.kind, BlockKind::BlockQuote) {
                let bar_x = ((VIRTUAL_PAGE_MARGIN_PT + 4.0) * effective_scale).round() as i32;
                let bar_y = (line.y_pt * effective_scale).round() as i32;
                let bar_w = (2.5 * effective_scale).ceil().max(1.0) as i32;
                let bar_h = (line.height_pt * effective_scale).ceil().max(1.0) as i32;
                fill_rect(
                    &mut rgba,
                    width,
                    height,
                    bar_x,
                    bar_y,
                    bar_w,
                    bar_h,
                    [196, 202, 212, 255],
                );
            }

            if line.text.trim().is_empty() {
                continue;
            }

            let origin_x = (line.x_pt * effective_scale).round() as i32;
            let origin_y = (line.y_pt * effective_scale).round() as i32;

            let mut drew_pixels = false;
            if engine.has_system_fonts {
                let scaled_font = (style.font_size_pt * effective_scale).max(4.0);
                let scaled_lh = (style.line_height_pt * effective_scale).max(scaled_font * 1.15);
                let mut buffer = Buffer::new(
                    &mut engine.font_system,
                    Metrics::new(scaled_font, scaled_lh),
                );
                let max_line_px =
                    ((CONTENT_WIDTH_PT - style.indent_pt + 16.0) * effective_scale).max(16.0);
                buffer.set_size(Some(max_line_px), Some(scaled_lh * 2.0));

                let mut attrs = Attrs::new().family(if style.monospace {
                    Family::Monospace
                } else {
                    Family::SansSerif
                });
                if style.bold {
                    attrs = attrs.weight(Weight::BOLD);
                }
                buffer.set_text(&line.text, &attrs, Shaping::Advanced, None);
                buffer.shape_until_scroll(&mut engine.font_system, false);

                let text_color = Color::rgb(style.color[0], style.color[1], style.color[2]);
                let SharedTextEngine {
                    font_system,
                    swash_cache,
                    ..
                } = &mut *engine;
                buffer.draw(
                    font_system,
                    swash_cache,
                    text_color,
                    |gx, gy, gw, gh, color| {
                        let a = color.a();
                        if a == 0 {
                            return;
                        }
                        let px_x = origin_x + gx;
                        let px_y = origin_y + gy;
                        let cw = gw.max(1) as i32;
                        let ch = gh.max(1) as i32;
                        blend_rect(
                            &mut rgba,
                            width,
                            height,
                            px_x,
                            px_y,
                            cw,
                            ch,
                            [color.r(), color.g(), color.b(), a],
                        );
                        drew_pixels = true;
                    },
                );
            }

            // Headless CI fallback when no system fonts are installed.
            if !drew_pixels {
                draw_fallback_glyph_line(&mut rgba, width, height, line, style, effective_scale);
            }
        }

        Ok(RenderedPage {
            width,
            height,
            rgba: Arc::from(rgba),
        })
    }

    fn extract_text_in_rect(&self, page_idx: u32, norm_rect: NormRect) -> Result<String, DocError> {
        let chars = self.extract_chars(page_idx)?;
        Ok(extract_text_selection(&chars, norm_rect)
            .map(|sel| sel.text)
            .unwrap_or_default())
    }
}

impl LoadedPdfDocument for ReflowTextBackend {
    fn format(&self) -> DocumentFormat {
        self.format
    }

    fn page_count(&self) -> u32 {
        <Self as DocumentBackend>::page_count(self)
    }

    fn page_metrics(&self, page_idx: u32) -> Result<PageMetrics, DocError> {
        let (width_pt, height_pt) = self.page_size_pt(page_idx)?;
        Ok(PageMetrics {
            width_pt,
            height_pt,
        })
    }

    fn render_page(&self, page_idx: u32, zoom: f32) -> Result<RenderedPage, DocError> {
        self.render_page_rgba(page_idx, zoom)
    }

    fn extract_chars(&self, page_idx: u32) -> Result<Vec<CharBox>, DocError> {
        let page = self.validate_page_idx(page_idx)?;
        let mut chars = Vec::new();

        for line in &page.lines {
            let line_chars: Vec<char> = line.text.chars().filter(|&c| c != '\0').collect();
            if line_chars.is_empty() {
                continue;
            }
            let weights: Vec<f32> = line_chars.iter().map(|&c| char_width_weight(c)).collect();
            let total_weight: f32 = weights.iter().sum::<f32>().max(0.01);

            let mut cursor_x = line.norm_rect.x;
            for (ch, weight) in line_chars.into_iter().zip(weights) {
                let cw = (line.norm_rect.width * (weight / total_weight))
                    .max(1.0e-4)
                    .min((1.0 - cursor_x).max(0.0));
                if cw > 0.0 {
                    if let Ok(norm_rect) =
                        NormRect::new(cursor_x, line.norm_rect.y, cw, line.norm_rect.height)
                    {
                        let char_index = chars.len() as u32;
                        chars.push(CharBox {
                            char_index,
                            ch,
                            norm_rect,
                        });
                    }
                }
                cursor_x = (cursor_x + cw).min(1.0);
            }
        }

        Ok(chars)
    }
}

#[allow(clippy::too_many_arguments)]
fn fill_rect(
    rgba: &mut [u8],
    img_w: u32,
    img_h: u32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    color: [u8; 4],
) {
    let x0 = x.max(0).min(img_w as i32) as u32;
    let y0 = y.max(0).min(img_h as i32) as u32;
    let x1 = (x + w).max(0).min(img_w as i32) as u32;
    let y1 = (y + h).max(0).min(img_h as i32) as u32;
    for py in y0..y1 {
        let row = (py * img_w) as usize;
        for px in x0..x1 {
            let idx = (row + px as usize) * 4;
            rgba[idx..idx + 4].copy_from_slice(&color);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn blend_rect(
    rgba: &mut [u8],
    img_w: u32,
    img_h: u32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    src: [u8; 4],
) {
    let x0 = x.max(0).min(img_w as i32) as u32;
    let y0 = y.max(0).min(img_h as i32) as u32;
    let x1 = (x + w).max(0).min(img_w as i32) as u32;
    let y1 = (y + h).max(0).min(img_h as i32) as u32;
    let alpha = u16::from(src[3]);
    let inv = 255u16 - alpha;
    for py in y0..y1 {
        let row = (py * img_w) as usize;
        for px in x0..x1 {
            let idx = (row + px as usize) * 4;
            if alpha == 255 {
                rgba[idx] = src[0];
                rgba[idx + 1] = src[1];
                rgba[idx + 2] = src[2];
                rgba[idx + 3] = 255;
            } else {
                rgba[idx] = ((u16::from(src[0]) * alpha + u16::from(rgba[idx]) * inv) / 255) as u8;
                rgba[idx + 1] =
                    ((u16::from(src[1]) * alpha + u16::from(rgba[idx + 1]) * inv) / 255) as u8;
                rgba[idx + 2] =
                    ((u16::from(src[2]) * alpha + u16::from(rgba[idx + 2]) * inv) / 255) as u8;
                rgba[idx + 3] = 255;
            }
        }
    }
}

fn draw_fallback_glyph_line(
    rgba: &mut [u8],
    img_w: u32,
    img_h: u32,
    line: &VirtualLine,
    style: BlockStyle,
    scale: f32,
) {
    let mut cx = line.x_pt * scale;
    let top_y = ((line.y_pt + style.font_size_pt * 0.2) * scale).round() as i32;
    let glyph_h = ((style.font_size_pt * 0.72) * scale).ceil().max(2.0) as i32;
    let ink = [style.color[0], style.color[1], style.color[2], 255];

    for ch in line.text.chars() {
        let adv = char_advance_pt(ch, style.font_size_pt, style.monospace) * scale;
        if !ch.is_whitespace() {
            let gw = (adv * 0.72).ceil().max(1.0) as i32;
            fill_rect(
                rgba,
                img_w,
                img_h,
                cx.round() as i32,
                top_y,
                gw,
                glyph_h,
                ink,
            );
        }
        cx += adv;
    }
}

fn is_wide_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x1100..=0x115F
            | 0x2E80..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE19
            | 0xFE30..=0xFE6F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x20000..=0x2FFFD
    )
}

fn char_width_weight(ch: char) -> f32 {
    if is_wide_char(ch) {
        1.0
    } else if ch.is_whitespace() {
        0.35
    } else {
        0.56
    }
}

fn char_advance_pt(ch: char, font_size_pt: f32, monospace: bool) -> f32 {
    if monospace && !is_wide_char(ch) {
        font_size_pt * 0.6
    } else {
        font_size_pt * char_width_weight(ch)
    }
}

fn wrap_text_deterministic(text: &str, max_width_pt: f32, style: BlockStyle) -> Vec<(String, f32)> {
    let mut out = Vec::new();
    for raw_line in text.split('\n') {
        if raw_line.is_empty() {
            out.push((String::new(), 0.0));
            continue;
        }
        let mut current = String::new();
        let mut current_w = 0.0f32;

        // Split into tokens preserving whitespace so words wrap cleanly while CJK/long words break safely.
        let mut token = String::new();
        let mut token_w = 0.0f32;
        let flush_token = |token: &mut String,
                           token_w: &mut f32,
                           current: &mut String,
                           current_w: &mut f32,
                           out: &mut Vec<(String, f32)>| {
            if token.is_empty() {
                return;
            }
            if !current.is_empty() && *current_w + *token_w > max_width_pt {
                out.push((current.trim_end().to_string(), *current_w));
                current.clear();
                *current_w = 0.0;
                let trimmed = token.trim_start();
                if trimmed.len() != token.len() {
                    *token = trimmed.to_string();
                    *token_w = token
                        .chars()
                        .map(|c| char_advance_pt(c, style.font_size_pt, style.monospace))
                        .sum();
                }
            }
            current.push_str(token);
            *current_w += *token_w;
            token.clear();
            *token_w = 0.0;
        };

        for ch in raw_line.chars() {
            let cw = char_advance_pt(ch, style.font_size_pt, style.monospace);
            if ch.is_whitespace() || is_wide_char(ch) {
                flush_token(
                    &mut token,
                    &mut token_w,
                    &mut current,
                    &mut current_w,
                    &mut out,
                );
                if !current.is_empty() && current_w + cw > max_width_pt {
                    out.push((current.trim_end().to_string(), current_w));
                    current.clear();
                    current_w = 0.0;
                    if ch.is_whitespace() {
                        continue;
                    }
                }
                current.push(ch);
                current_w += cw;
            } else {
                if token_w + cw > max_width_pt {
                    flush_token(
                        &mut token,
                        &mut token_w,
                        &mut current,
                        &mut current_w,
                        &mut out,
                    );
                }
                token.push(ch);
                token_w += cw;
            }
        }
        flush_token(
            &mut token,
            &mut token_w,
            &mut current,
            &mut current_w,
            &mut out,
        );
        if !current.is_empty() {
            out.push((current, current_w));
        }
    }
    if out.is_empty() {
        out.push((String::new(), 0.0));
    }
    out
}

fn layout_block_lines(block: &StyledBlock, engine: &mut SharedTextEngine) -> Vec<(String, f32)> {
    let style = block.kind.style();
    let max_width_pt = (CONTENT_WIDTH_PT - style.indent_pt).max(64.0);

    if block.text.is_empty() {
        return Vec::new();
    }

    if engine.has_system_fonts {
        let mut buffer = Buffer::new(
            &mut engine.font_system,
            Metrics::new(style.font_size_pt, style.line_height_pt),
        );
        buffer.set_wrap(Wrap::WordOrGlyph);
        buffer.set_size(Some(max_width_pt), None);

        let mut attrs = Attrs::new().family(if style.monospace {
            Family::Monospace
        } else {
            Family::SansSerif
        });
        if style.bold {
            attrs = attrs.weight(Weight::BOLD);
        }

        buffer.set_text(&block.text, &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut engine.font_system, false);

        let mut lines = Vec::new();
        for run in buffer.layout_runs() {
            if run.glyphs.is_empty() {
                if run.text.is_empty() {
                    lines.push((String::new(), 0.0));
                }
                continue;
            }
            let start = run.glyphs.iter().map(|g| g.start).min().unwrap_or(0);
            let end = run.glyphs.iter().map(|g| g.end).max().unwrap_or(start);
            let slice = run.text.get(start..end).unwrap_or(run.text);
            let line_w = run.line_w.clamp(1.0, max_width_pt);
            lines.push((slice.to_string(), line_w));
        }

        if !lines.is_empty() {
            return lines;
        }
    }

    wrap_text_deterministic(&block.text, max_width_pt, style)
}

fn paginate_blocks(blocks: &[StyledBlock]) -> Vec<VirtualPage> {
    let mut engine = shared_text_engine()
        .lock()
        .unwrap_or_else(|e| e.into_inner());

    let mut pages: Vec<VirtualPage> = Vec::new();
    let mut current_lines: Vec<VirtualLine> = Vec::new();
    let mut cursor_y = VIRTUAL_PAGE_MARGIN_PT;

    for block in blocks {
        let style = block.kind.style();
        let laid_out = layout_block_lines(block, &mut engine);
        if laid_out.is_empty() {
            continue;
        }

        if !current_lines.is_empty() {
            cursor_y += style.spacing_before_pt;
        }

        for (line_text, raw_w_pt) in laid_out {
            if cursor_y + style.line_height_pt > CONTENT_BOTTOM_PT && !current_lines.is_empty() {
                pages.push(VirtualPage {
                    lines: std::mem::take(&mut current_lines),
                });
                cursor_y = VIRTUAL_PAGE_MARGIN_PT;
            }

            let x_pt = VIRTUAL_PAGE_MARGIN_PT + style.indent_pt;
            let width_pt = raw_w_pt
                .max(style.font_size_pt * 0.5)
                .min(VIRTUAL_PAGE_WIDTH_PT - x_pt - VIRTUAL_PAGE_MARGIN_PT);
            let height_pt = style.line_height_pt;

            let nx = (x_pt / VIRTUAL_PAGE_WIDTH_PT).clamp(0.0, 0.999);
            let ny = (cursor_y / VIRTUAL_PAGE_HEIGHT_PT).clamp(0.0, 0.999);
            let nw = (width_pt / VIRTUAL_PAGE_WIDTH_PT).clamp(1.0e-4, 1.0 - nx);
            let nh = (height_pt / VIRTUAL_PAGE_HEIGHT_PT).clamp(1.0e-4, 1.0 - ny);

            if let Ok(norm_rect) = NormRect::new(nx, ny, nw, nh) {
                current_lines.push(VirtualLine {
                    text: line_text,
                    x_pt,
                    y_pt: cursor_y,
                    height_pt,
                    kind: block.kind,
                    norm_rect,
                });
            }

            cursor_y += style.line_height_pt;
        }

        cursor_y += style.spacing_after_pt;
    }

    if !current_lines.is_empty() || pages.is_empty() {
        pages.push(VirtualPage {
            lines: current_lines,
        });
    }

    pages
}

fn parse_markdown(src: &str) -> Vec<StyledBlock> {
    let parser = Parser::new(src);
    let mut blocks: Vec<StyledBlock> = Vec::new();
    let mut current_kind: Option<BlockKind> = None;
    let mut current_text = String::new();
    let mut list_stack: Vec<Option<u64>> = Vec::new();
    let mut in_blockquote = false;

    let flush = |kind: &mut Option<BlockKind>, text: &mut String, blocks: &mut Vec<StyledBlock>| {
        if let Some(k) = kind.take() {
            let content = if matches!(k, BlockKind::CodeBlock) {
                text.trim_end_matches('\n').to_string()
            } else {
                text.trim().to_string()
            };
            if !content.is_empty() {
                blocks.push(StyledBlock {
                    kind: k,
                    text: content,
                });
            }
            text.clear();
        }
    };

    for event in parser {
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                flush(&mut current_kind, &mut current_text, &mut blocks);
                let lvl = match level {
                    HeadingLevel::H1 => 1,
                    HeadingLevel::H2 => 2,
                    _ => 3,
                };
                current_kind = Some(BlockKind::Heading(lvl));
            }
            Event::End(TagEnd::Heading(_)) => {
                flush(&mut current_kind, &mut current_text, &mut blocks);
            }
            Event::Start(Tag::Paragraph) => {
                if current_kind.is_none() {
                    current_kind = Some(if in_blockquote {
                        BlockKind::BlockQuote
                    } else {
                        BlockKind::Paragraph
                    });
                }
            }
            Event::End(TagEnd::Paragraph) => {
                if !matches!(current_kind, Some(BlockKind::ListItem)) {
                    flush(&mut current_kind, &mut current_text, &mut blocks);
                }
            }
            Event::Start(Tag::BlockQuote(_)) => {
                flush(&mut current_kind, &mut current_text, &mut blocks);
                in_blockquote = true;
            }
            Event::End(TagEnd::BlockQuote(_)) => {
                flush(&mut current_kind, &mut current_text, &mut blocks);
                in_blockquote = false;
            }
            Event::Start(Tag::CodeBlock(_)) => {
                flush(&mut current_kind, &mut current_text, &mut blocks);
                current_kind = Some(BlockKind::CodeBlock);
            }
            Event::End(TagEnd::CodeBlock) => {
                flush(&mut current_kind, &mut current_text, &mut blocks);
            }
            Event::Start(Tag::List(start_num)) => {
                flush(&mut current_kind, &mut current_text, &mut blocks);
                list_stack.push(start_num);
            }
            Event::End(TagEnd::List(_)) => {
                flush(&mut current_kind, &mut current_text, &mut blocks);
                list_stack.pop();
            }
            Event::Start(Tag::Item) => {
                flush(&mut current_kind, &mut current_text, &mut blocks);
                current_kind = Some(BlockKind::ListItem);
                let prefix = match list_stack.last_mut() {
                    Some(Some(num)) => {
                        let p = format!("{num}. ");
                        *num += 1;
                        p
                    }
                    _ => "• ".to_string(),
                };
                current_text.push_str(&prefix);
            }
            Event::End(TagEnd::Item) => {
                flush(&mut current_kind, &mut current_text, &mut blocks);
            }
            Event::Text(t) | Event::Code(t) => {
                if current_kind.is_none() {
                    current_kind = Some(if in_blockquote {
                        BlockKind::BlockQuote
                    } else {
                        BlockKind::Paragraph
                    });
                }
                current_text.push_str(&t);
            }
            Event::SoftBreak => {
                if matches!(current_kind, Some(BlockKind::CodeBlock)) {
                    current_text.push('\n');
                } else {
                    current_text.push(' ');
                }
            }
            Event::HardBreak => {
                current_text.push('\n');
            }
            Event::Rule => {
                flush(&mut current_kind, &mut current_text, &mut blocks);
                blocks.push(StyledBlock {
                    kind: BlockKind::Paragraph,
                    text: "────────────────────────────────".to_string(),
                });
            }
            _ => {}
        }
    }

    flush(&mut current_kind, &mut current_text, &mut blocks);
    blocks
}

fn parse_plain_text(src: &str) -> Vec<StyledBlock> {
    let normalized = src.replace("\r\n", "\n").replace('\r', "\n");
    let mut blocks = Vec::new();
    let mut paragraph = String::new();

    for line in normalized.split('\n') {
        if line.trim().is_empty() {
            if !paragraph.is_empty() {
                blocks.push(StyledBlock {
                    kind: BlockKind::Paragraph,
                    text: std::mem::take(&mut paragraph),
                });
            }
        } else {
            if !paragraph.is_empty() {
                paragraph.push('\n');
            }
            paragraph.push_str(line);
        }
    }

    if !paragraph.is_empty() {
        blocks.push(StyledBlock {
            kind: BlockKind::Paragraph,
            text: paragraph,
        });
    }

    blocks
}

fn read_zip_entry_string(
    archive: &mut ZipArchive<Cursor<&[u8]>>,
    entry_path: &str,
) -> Result<String, DocError> {
    let normalized = entry_path.trim_start_matches('/');
    let mut file = archive.by_name(normalized).map_err(|err| {
        DocError::InvalidDocument(format!("missing EPUB entry '{normalized}': {err}"))
    })?;
    let mut buf = Vec::new();
    file.read_to_end(&mut buf)?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

fn extract_xml_attr<'a>(tag: &'a str, attr_name: &str) -> Option<&'a str> {
    let bytes = tag.as_bytes();
    let needle = attr_name.as_bytes();
    let mut idx = 0;
    while idx + needle.len() < bytes.len() {
        if bytes[idx..idx + needle.len()].eq_ignore_ascii_case(needle) {
            let prev_ok = idx == 0
                || bytes[idx - 1].is_ascii_whitespace()
                || bytes[idx - 1] == b'<'
                || bytes[idx - 1] == b':';
            if prev_ok {
                let mut rest = &tag[idx + needle.len()..];
                rest = rest.trim_start();
                if let Some(after_eq) = rest.strip_prefix('=') {
                    let after_eq = after_eq.trim_start();
                    if let Some(quote) = after_eq.as_bytes().first().copied() {
                        if quote == b'"' || quote == b'\'' {
                            let inner = &after_eq[1..];
                            if let Some(end) = inner.find(quote as char) {
                                return Some(&inner[..end]);
                            }
                        }
                    }
                }
            }
        }
        idx += 1;
    }
    None
}

fn iter_xml_tags<'a>(xml: &'a str, tag_name: &str) -> Vec<&'a str> {
    let mut results = Vec::new();
    let lower = xml.to_ascii_lowercase();
    let open_pat = format!("<{}", tag_name.to_ascii_lowercase());
    let mut pos = 0;

    while let Some(rel) = lower[pos..].find(&open_pat) {
        let start = pos + rel;
        let after_name = start + open_pat.len();
        let next_ch = lower.as_bytes().get(after_name).copied();
        let boundary_ok = matches!(next_ch, Some(b' ' | b'\t' | b'\r' | b'\n' | b'/' | b'>'));
        if boundary_ok {
            if let Some(end_rel) = xml[start..].find('>') {
                let end = start + end_rel + 1;
                results.push(&xml[start..end]);
                pos = end;
                continue;
            }
            break;
        }
        pos = after_name;
    }
    results
}

fn resolve_epub_path(opf_dir: &str, href: &str) -> String {
    let clean_href = href.split('#').next().unwrap_or(href).trim();
    let decoded = percent_decode(clean_href);
    let combined = if opf_dir.is_empty() || decoded.starts_with('/') {
        decoded.trim_start_matches('/').to_string()
    } else {
        format!("{opf_dir}/{decoded}")
    };

    let mut stack: Vec<&str> = Vec::new();
    for part in combined.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                stack.pop();
            }
            other => stack.push(other),
        }
    }
    stack.join("/")
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex_str, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn decode_html_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp_pos) = rest.find('&') {
        out.push_str(&rest[..amp_pos]);
        let after_amp = &rest[amp_pos + 1..];
        if let Some(semi_pos) = after_amp.find(';') {
            let entity = &after_amp[..semi_pos];
            let decoded = match entity {
                "amp" => Some("&".to_string()),
                "lt" => Some("<".to_string()),
                "gt" => Some(">".to_string()),
                "quot" => Some("\"".to_string()),
                "apos" | "#39" => Some("'".to_string()),
                "nbsp" => Some(" ".to_string()),
                _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                    u32::from_str_radix(&entity[2..], 16)
                        .ok()
                        .and_then(char::from_u32)
                        .map(|c| c.to_string())
                }
                _ if entity.starts_with('#') => entity[1..]
                    .parse::<u32>()
                    .ok()
                    .and_then(char::from_u32)
                    .map(|c| c.to_string()),
                _ => None,
            };
            if let Some(ch) = decoded {
                out.push_str(&ch);
                rest = &after_amp[semi_pos + 1..];
                continue;
            }
        }
        out.push('&');
        rest = after_amp;
    }
    out.push_str(rest);
    out
}

fn strip_ignored_xhtml_sections(html: &str) -> String {
    let mut current = html.to_string();
    for tag in ["head", "style", "script"] {
        let open = format!("<{tag}");
        let close = format!("</{tag}>");
        loop {
            let lower = current.to_ascii_lowercase();
            let Some(start) = lower.find(&open) else {
                break;
            };
            if let Some(end_rel) = lower[start..].find(&close) {
                let end = start + end_rel + close.len();
                current.replace_range(start..end, "");
            } else {
                current.truncate(start);
                break;
            }
        }
    }
    current
}

fn parse_xhtml_to_blocks(xhtml: &str) -> Vec<StyledBlock> {
    let cleaned = strip_ignored_xhtml_sections(xhtml);
    let mut blocks: Vec<StyledBlock> = Vec::new();
    let mut current_kind = BlockKind::Paragraph;
    let mut buf = String::new();

    let flush = |kind: BlockKind, buf: &mut String, blocks: &mut Vec<StyledBlock>| {
        let decoded = decode_html_entities(buf);
        let collapsed: String = decoded.split_whitespace().collect::<Vec<_>>().join(" ");
        if !collapsed.is_empty() {
            blocks.push(StyledBlock {
                kind,
                text: collapsed,
            });
        }
        buf.clear();
    };

    let bytes = cleaned.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            if let Some(end_rel) = cleaned[i..].find('>') {
                let raw_tag = &cleaned[i + 1..i + end_rel];
                let trimmed = raw_tag.trim();
                let is_closing = trimmed.starts_with('/');
                let name = trimmed
                    .trim_start_matches('/')
                    .split(|c: char| c.is_ascii_whitespace() || c == '/')
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();

                match name.as_str() {
                    "h1" => {
                        flush(current_kind, &mut buf, &mut blocks);
                        current_kind = if is_closing {
                            BlockKind::Paragraph
                        } else {
                            BlockKind::Heading(1)
                        };
                    }
                    "h2" => {
                        flush(current_kind, &mut buf, &mut blocks);
                        current_kind = if is_closing {
                            BlockKind::Paragraph
                        } else {
                            BlockKind::Heading(2)
                        };
                    }
                    "h3" | "h4" | "h5" | "h6" => {
                        flush(current_kind, &mut buf, &mut blocks);
                        current_kind = if is_closing {
                            BlockKind::Paragraph
                        } else {
                            BlockKind::Heading(3)
                        };
                    }
                    "blockquote" => {
                        flush(current_kind, &mut buf, &mut blocks);
                        current_kind = if is_closing {
                            BlockKind::Paragraph
                        } else {
                            BlockKind::BlockQuote
                        };
                    }
                    "pre" => {
                        flush(current_kind, &mut buf, &mut blocks);
                        current_kind = if is_closing {
                            BlockKind::Paragraph
                        } else {
                            BlockKind::CodeBlock
                        };
                    }
                    "li" => {
                        flush(current_kind, &mut buf, &mut blocks);
                        current_kind = if is_closing {
                            BlockKind::Paragraph
                        } else {
                            buf.push_str("• ");
                            BlockKind::ListItem
                        };
                    }
                    "p" | "div" | "section" | "article" | "tr" | "br" => {
                        flush(current_kind, &mut buf, &mut blocks);
                        if !is_closing && name != "br" {
                            current_kind = BlockKind::Paragraph;
                        }
                    }
                    _ => {}
                }

                i += end_rel + 1;
                continue;
            }
        }
        let ch = cleaned[i..].chars().next().unwrap_or(' ');
        buf.push(ch);
        i += ch.len_utf8();
    }

    flush(current_kind, &mut buf, &mut blocks);
    blocks
}

fn parse_epub(bytes: &[u8], source_label: &str) -> Result<Vec<StyledBlock>, DocError> {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).map_err(|err| {
        DocError::InvalidDocument(format!(
            "failed to open EPUB archive '{source_label}': {err}"
        ))
    })?;

    let container_xml = read_zip_entry_string(&mut archive, "META-INF/container.xml")?;
    let opf_path = iter_xml_tags(&container_xml, "rootfile")
        .into_iter()
        .find_map(|tag| extract_xml_attr(tag, "full-path"))
        .map(str::to_string)
        .ok_or_else(|| {
            DocError::InvalidDocument(format!(
                "EPUB '{source_label}' container.xml missing rootfile full-path"
            ))
        })?;

    let opf_xml = read_zip_entry_string(&mut archive, &opf_path)?;
    let opf_dir = opf_path.rsplit_once('/').map(|(dir, _)| dir).unwrap_or("");

    let mut manifest: HashMap<String, String> = HashMap::new();
    for item_tag in iter_xml_tags(&opf_xml, "item") {
        if let (Some(id), Some(href)) = (
            extract_xml_attr(item_tag, "id"),
            extract_xml_attr(item_tag, "href"),
        ) {
            manifest.insert(id.to_string(), href.to_string());
        }
    }

    let spine_refs: Vec<String> = iter_xml_tags(&opf_xml, "itemref")
        .into_iter()
        .filter_map(|tag| extract_xml_attr(tag, "idref").map(str::to_string))
        .collect();

    if spine_refs.is_empty() {
        return Err(DocError::InvalidDocument(format!(
            "EPUB '{source_label}' spine contains no chapters"
        )));
    }

    let mut all_blocks = Vec::new();
    for idref in spine_refs {
        let Some(href) = manifest.get(&idref) else {
            continue;
        };
        let entry_path = resolve_epub_path(opf_dir, href);
        if let Ok(xhtml) = read_zip_entry_string(&mut archive, &entry_path) {
            all_blocks.extend(parse_xhtml_to_blocks(&xhtml));
        }
    }

    if all_blocks.is_empty() {
        return Err(DocError::InvalidDocument(format!(
            "EPUB '{source_label}' contains no readable text content"
        )));
    }

    Ok(all_blocks)
}
