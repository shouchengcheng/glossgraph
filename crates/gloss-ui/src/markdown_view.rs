//! Cached pure-Rust Markdown note parser and `egui` renderer using `pulldown-cmark` and `theme.rs` tokens.

use std::collections::HashMap;
use std::sync::Arc;

use pulldown_cmark::{Event, HeadingLevel, Parser, Tag, TagEnd};

use crate::theme;

/// Maximum number of `(content_hash, quantized_width_pt)` entries kept in [`MarkdownRenderCache`].
pub const MARKDOWN_CACHE_CAPACITY: usize = 256;

/// Width quantization step (in logical points) for cache keys.
pub const MARKDOWN_WIDTH_QUANT_STEP: u32 = 4;

/// A styled inline text span within a parsed Markdown block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MdSpan {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
}

/// A structured Markdown block ready for zero-reparse 60FPS rendering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MdBlock {
    Heading { level: u8, spans: Vec<MdSpan> },
    Paragraph { spans: Vec<MdSpan> },
    ListItem { marker: String, spans: Vec<MdSpan> },
    BlockQuote { spans: Vec<MdSpan> },
    CodeBlock { text: String },
}

/// Cached parse result and estimated height for a `(content_hash, quantized_width_pt)` key.
#[derive(Debug, Clone, PartialEq)]
pub struct CachedMarkdown {
    pub blocks: Vec<MdBlock>,
    pub estimated_height_pt: f32,
}

/// Deterministic FNV-1a 64-bit hash for Markdown content keys.
#[must_use]
pub fn hash_markdown_content(markdown: &str) -> u64 {
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0100_0000_01b3;
    let mut hash = FNV_OFFSET;
    for byte in markdown.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

/// Quantizes `width_pt` into 4pt steps so minor sub-pixel layout jitter never invalidates cache.
#[must_use]
pub fn quantize_width_pt(width_pt: f32) -> u32 {
    let safe_w = if width_pt.is_finite() {
        width_pt.max(24.0)
    } else {
        200.0
    };
    let steps = (safe_w / MARKDOWN_WIDTH_QUANT_STEP as f32).round().max(1.0) as u32;
    steps * MARKDOWN_WIDTH_QUANT_STEP
}

fn heading_level_to_u8(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

fn heading_scale(level: u8) -> f32 {
    match level {
        1 => 1.32,
        2 => 1.18,
        3 => 1.08,
        _ => 1.02,
    }
}

fn push_span(spans: &mut Vec<MdSpan>, text: &str, bold: bool, italic: bool, code: bool) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = spans.last_mut() {
        if last.bold == bold && last.italic == italic && last.code == code {
            last.text.push_str(text);
            return;
        }
    }
    spans.push(MdSpan {
        text: text.to_owned(),
        bold,
        italic,
        code,
    });
}

/// Parses `markdown` into structured [`MdBlock`]s via `pulldown-cmark`.
#[must_use]
pub fn parse_markdown_blocks(markdown: &str) -> Vec<MdBlock> {
    let mut blocks = Vec::new();
    let mut current_spans: Vec<MdSpan> = Vec::new();
    let mut active_heading: Option<u8> = None;
    let mut active_list_marker: Option<String> = None;
    let mut list_stack: Vec<Option<u64>> = Vec::new();
    let mut blockquote_depth: usize = 0;
    let mut in_code_block = false;
    let mut code_buffer = String::new();
    let mut bold_depth: usize = 0;
    let mut italic_depth: usize = 0;

    let flush_inline = |blocks: &mut Vec<MdBlock>,
                        spans: &mut Vec<MdSpan>,
                        active_heading: &mut Option<u8>,
                        active_list_marker: &mut Option<String>,
                        blockquote_depth: usize| {
        if spans.is_empty() {
            return;
        }
        let taken = std::mem::take(spans);
        if let Some(level) = active_heading.take() {
            blocks.push(MdBlock::Heading {
                level,
                spans: taken,
            });
        } else if let Some(marker) = active_list_marker.take() {
            blocks.push(MdBlock::ListItem {
                marker,
                spans: taken,
            });
        } else if blockquote_depth > 0 {
            blocks.push(MdBlock::BlockQuote { spans: taken });
        } else {
            blocks.push(MdBlock::Paragraph { spans: taken });
        }
    };

    for event in Parser::new(markdown) {
        match event {
            Event::Start(tag) => match tag {
                Tag::Heading { level, .. } => {
                    flush_inline(
                        &mut blocks,
                        &mut current_spans,
                        &mut active_heading,
                        &mut active_list_marker,
                        blockquote_depth,
                    );
                    active_heading = Some(heading_level_to_u8(level));
                }
                Tag::Paragraph => {}
                Tag::BlockQuote(_) => {
                    flush_inline(
                        &mut blocks,
                        &mut current_spans,
                        &mut active_heading,
                        &mut active_list_marker,
                        blockquote_depth,
                    );
                    blockquote_depth += 1;
                }
                Tag::CodeBlock(_) => {
                    flush_inline(
                        &mut blocks,
                        &mut current_spans,
                        &mut active_heading,
                        &mut active_list_marker,
                        blockquote_depth,
                    );
                    in_code_block = true;
                    code_buffer.clear();
                }
                Tag::List(start_num) => {
                    flush_inline(
                        &mut blocks,
                        &mut current_spans,
                        &mut active_heading,
                        &mut active_list_marker,
                        blockquote_depth,
                    );
                    list_stack.push(start_num);
                }
                Tag::Item => {
                    flush_inline(
                        &mut blocks,
                        &mut current_spans,
                        &mut active_heading,
                        &mut active_list_marker,
                        blockquote_depth,
                    );
                    let marker = match list_stack.last_mut() {
                        Some(Some(num)) => {
                            let label = format!("{num}.");
                            *num += 1;
                            label
                        }
                        _ => "•".to_owned(),
                    };
                    active_list_marker = Some(marker);
                }
                Tag::Strong => bold_depth += 1,
                Tag::Emphasis => italic_depth += 1,
                _ => {}
            },
            Event::End(tag_end) => match tag_end {
                TagEnd::Heading(_) => {
                    flush_inline(
                        &mut blocks,
                        &mut current_spans,
                        &mut active_heading,
                        &mut active_list_marker,
                        blockquote_depth,
                    );
                    active_heading = None;
                }
                TagEnd::Paragraph => {
                    flush_inline(
                        &mut blocks,
                        &mut current_spans,
                        &mut active_heading,
                        &mut active_list_marker,
                        blockquote_depth,
                    );
                }
                TagEnd::BlockQuote(_) => {
                    flush_inline(
                        &mut blocks,
                        &mut current_spans,
                        &mut active_heading,
                        &mut active_list_marker,
                        blockquote_depth,
                    );
                    blockquote_depth = blockquote_depth.saturating_sub(1);
                }
                TagEnd::CodeBlock => {
                    in_code_block = false;
                    let text = code_buffer.trim_end_matches('\n').to_owned();
                    code_buffer.clear();
                    if !text.is_empty() {
                        blocks.push(MdBlock::CodeBlock { text });
                    }
                }
                TagEnd::List(_) => {
                    list_stack.pop();
                }
                TagEnd::Item => {
                    flush_inline(
                        &mut blocks,
                        &mut current_spans,
                        &mut active_heading,
                        &mut active_list_marker,
                        blockquote_depth,
                    );
                    active_list_marker = None;
                }
                TagEnd::Strong => bold_depth = bold_depth.saturating_sub(1),
                TagEnd::Emphasis => italic_depth = italic_depth.saturating_sub(1),
                _ => {}
            },
            Event::Text(text) => {
                if in_code_block {
                    code_buffer.push_str(&text);
                } else {
                    push_span(
                        &mut current_spans,
                        &text,
                        bold_depth > 0,
                        italic_depth > 0,
                        false,
                    );
                }
            }
            Event::Code(code) => {
                if in_code_block {
                    code_buffer.push_str(&code);
                } else {
                    push_span(
                        &mut current_spans,
                        &code,
                        bold_depth > 0,
                        italic_depth > 0,
                        true,
                    );
                }
            }
            Event::SoftBreak => {
                if in_code_block {
                    code_buffer.push('\n');
                } else {
                    push_span(
                        &mut current_spans,
                        " ",
                        bold_depth > 0,
                        italic_depth > 0,
                        false,
                    );
                }
            }
            Event::HardBreak => {
                if in_code_block {
                    code_buffer.push('\n');
                } else {
                    push_span(
                        &mut current_spans,
                        "\n",
                        bold_depth > 0,
                        italic_depth > 0,
                        false,
                    );
                }
            }
            _ => {}
        }
    }

    flush_inline(
        &mut blocks,
        &mut current_spans,
        &mut active_heading,
        &mut active_list_marker,
        blockquote_depth,
    );

    blocks
}

fn spans_char_count(spans: &[MdSpan]) -> usize {
    spans.iter().map(|s| s.text.chars().count()).sum()
}

fn spans_line_count(spans: &[MdSpan], avail_width: f32, font_size: f32) -> usize {
    let chars_per_line = (avail_width / (font_size * 0.85)).max(8.0) as usize;
    let combined_len = spans_char_count(spans);
    let explicit_breaks: usize = spans.iter().map(|s| s.text.matches('\n').count()).sum();
    (combined_len.max(1).div_ceil(chars_per_line) + explicit_breaks).max(1)
}

/// Estimates the rendered height (in logical points) of parsed `blocks` at `width_pt` and `base_font_size`.
#[must_use]
pub fn estimate_blocks_height_pt(blocks: &[MdBlock], width_pt: f32, base_font_size: f32) -> f32 {
    if blocks.is_empty() {
        return 0.0;
    }
    let safe_w = if width_pt.is_finite() {
        width_pt.max(24.0)
    } else {
        200.0
    };
    let safe_font = if base_font_size.is_finite() && base_font_size > 4.0 {
        base_font_size
    } else {
        theme::FONT_BODY
    };

    let mut total_h = 0.0;
    for (idx, block) in blocks.iter().enumerate() {
        if idx > 0 {
            total_h += theme::SPACE_XS;
        }
        match block {
            MdBlock::Heading { level, spans } => {
                let font_size = safe_font * heading_scale(*level);
                let lines = spans_line_count(spans, safe_w, font_size);
                total_h += (lines as f32) * (font_size * 1.35);
            }
            MdBlock::Paragraph { spans } => {
                let lines = spans_line_count(spans, safe_w, safe_font);
                total_h += (lines as f32) * (safe_font * 1.35);
            }
            MdBlock::ListItem { spans, .. } => {
                let indent_w = (safe_w - theme::SPACE_LG).max(24.0);
                let lines = spans_line_count(spans, indent_w, safe_font);
                total_h += (lines as f32) * (safe_font * 1.35);
            }
            MdBlock::BlockQuote { spans } => {
                let indent_w = (safe_w - theme::SPACE_MD).max(24.0);
                let lines = spans_line_count(spans, indent_w, safe_font);
                total_h += (lines as f32) * (safe_font * 1.35) + theme::SPACE_XS * 0.5;
            }
            MdBlock::CodeBlock { text } => {
                let code_font = (safe_font * 0.92).max(9.0);
                let inner_w = (safe_w - theme::SPACE_SM).max(24.0);
                let chars_per_line = (inner_w / (code_font * 0.65)).max(8.0) as usize;
                let lines: usize = text
                    .lines()
                    .map(|l| l.chars().count().max(1).div_ceil(chars_per_line))
                    .sum::<usize>()
                    .max(1);
                total_h += (lines as f32) * (code_font * 1.35) + theme::SPACE_SM;
            }
        }
    }
    total_h
}

/// Estimates compact Markdown note height for mind map below-card note boxes, capped to `max_lines`.
#[must_use]
pub fn estimate_markdown_note_height(
    markdown: &str,
    width_pt: f32,
    base_font_size: f32,
    max_lines: usize,
) -> f32 {
    let trimmed = markdown.trim();
    if trimmed.is_empty() {
        return 0.0;
    }
    let blocks = parse_markdown_blocks(trimmed);
    let raw_h = estimate_blocks_height_pt(&blocks, width_pt, base_font_size);
    let min_h = base_font_size * 1.35;
    let max_h = (max_lines.max(1) as f32) * (base_font_size * 1.45) + theme::SPACE_SM;
    raw_h.clamp(min_h, max_h)
}

/// Bounded cache (`capacity = 256`) of parsed Markdown blocks keyed by `(content_hash, quantized_width_pt)`.
#[derive(Debug, Clone, Default)]
pub struct MarkdownRenderCache {
    entries: HashMap<(u64, u32), (Arc<CachedMarkdown>, u64)>,
    access_tick: u64,
    parse_count: u64,
}

impl MarkdownRenderCache {
    /// Creates an empty [`MarkdownRenderCache`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the total number of times `pulldown-cmark` parsing was invoked.
    #[must_use]
    pub const fn parse_count(&self) -> u64 {
        self.parse_count
    }

    /// Returns the current number of cached entries.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` if the cache holds no entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Looks up or parses `markdown` at `width_pt` (quantized in 4pt steps), evicting the
    /// least-recently-used entry when at capacity (`256`).
    pub fn get_or_parse(&mut self, markdown: &str, width_pt: f32) -> Arc<CachedMarkdown> {
        let content_hash = hash_markdown_content(markdown);
        let quantized_width_pt = quantize_width_pt(width_pt);
        let key = (content_hash, quantized_width_pt);

        self.access_tick = self.access_tick.saturating_add(1);
        let tick = self.access_tick;

        if let Some((cached, last_used)) = self.entries.get_mut(&key) {
            *last_used = tick;
            return Arc::clone(cached);
        }

        if self.entries.len() >= MARKDOWN_CACHE_CAPACITY {
            if let Some(evict_key) = self
                .entries
                .iter()
                .min_by_key(|&(_, &(_, used))| used)
                .map(|(&k, _)| k)
            {
                self.entries.remove(&evict_key);
            }
        }

        let blocks = parse_markdown_blocks(markdown);
        let estimated_height_pt =
            estimate_blocks_height_pt(&blocks, quantized_width_pt as f32, theme::FONT_BODY);
        let cached = Arc::new(CachedMarkdown {
            blocks,
            estimated_height_pt,
        });
        self.parse_count = self.parse_count.saturating_add(1);
        self.entries.insert(key, (Arc::clone(&cached), tick));
        cached
    }
}

fn build_spans_layout_job(
    spans: &[MdSpan],
    font_size: f32,
    default_color: egui::Color32,
    force_bold: bool,
    force_italic: bool,
    max_width: f32,
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = max_width.max(24.0);

    for span in spans {
        let is_bold = force_bold || span.bold;
        let is_italic = force_italic || span.italic;
        let family = if span.code {
            egui::FontFamily::Monospace
        } else {
            egui::FontFamily::Proportional
        };
        let size = if span.code {
            (font_size * 0.92).max(9.0)
        } else {
            font_size
        };
        let color = if is_bold {
            theme::TEXT_PRIMARY
        } else {
            default_color
        };
        let background = if span.code {
            theme::SURFACE_SECONDARY
        } else {
            theme::TRANSPARENT
        };

        let format = egui::TextFormat {
            font_id: egui::FontId::new(size, family),
            color,
            background,
            italics: is_italic,
            ..Default::default()
        };
        job.append(&span.text, 0.0, format);
    }

    job
}

/// Renders pre-parsed [`CachedMarkdown`] blocks using exclusively `theme.rs` Design Tokens.
pub fn render_markdown_blocks(ui: &mut egui::Ui, cached: &CachedMarkdown, base_font_size: f32) {
    let safe_font = if base_font_size.is_finite() && base_font_size > 4.0 {
        base_font_size
    } else {
        theme::FONT_BODY
    };

    for (idx, block) in cached.blocks.iter().enumerate() {
        if idx > 0 {
            ui.add_space(theme::SPACE_XS);
        }
        match block {
            MdBlock::Heading { level, spans } => {
                let heading_font = (safe_font * heading_scale(*level)).max(safe_font);
                let job = build_spans_layout_job(
                    spans,
                    heading_font,
                    theme::TEXT_PRIMARY,
                    true,
                    false,
                    ui.available_width(),
                );
                ui.add(egui::Label::new(job).wrap().selectable(false));
            }
            MdBlock::Paragraph { spans } => {
                let job = build_spans_layout_job(
                    spans,
                    safe_font,
                    theme::TEXT_PRIMARY,
                    false,
                    false,
                    ui.available_width(),
                );
                ui.add(egui::Label::new(job).wrap().selectable(false));
            }
            MdBlock::ListItem { marker, spans } => {
                ui.horizontal_top(|ui| {
                    ui.label(
                        egui::RichText::new(marker)
                            .size(safe_font)
                            .color(theme::TEXT_SECONDARY),
                    );
                    let job = build_spans_layout_job(
                        spans,
                        safe_font,
                        theme::TEXT_PRIMARY,
                        false,
                        false,
                        (ui.available_width() - theme::SPACE_SM).max(24.0),
                    );
                    ui.add(egui::Label::new(job).wrap().selectable(false));
                });
            }
            MdBlock::BlockQuote { spans } => {
                egui::Frame::NONE
                    .fill(theme::SURFACE_SECONDARY)
                    .corner_radius(theme::corner_sm())
                    .stroke(egui::Stroke::new(1.0, theme::BORDER_STRONG))
                    .inner_margin(egui::Margin::symmetric(
                        theme::SPACE_SM as i8,
                        theme::SPACE_XS as i8,
                    ))
                    .show(ui, |ui| {
                        let job = build_spans_layout_job(
                            spans,
                            safe_font,
                            theme::TEXT_SECONDARY,
                            false,
                            true,
                            ui.available_width(),
                        );
                        ui.add(egui::Label::new(job).wrap().selectable(false));
                    });
            }
            MdBlock::CodeBlock { text } => {
                let code_font = (safe_font * 0.92).max(9.0);
                egui::Frame::NONE
                    .fill(theme::SURFACE_SECONDARY)
                    .corner_radius(theme::corner_sm())
                    .stroke(egui::Stroke::new(1.0, theme::BORDER_STRONG))
                    .inner_margin(egui::Margin::same(theme::SPACE_XS as i8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(text)
                                    .monospace()
                                    .size(code_font)
                                    .color(theme::TEXT_PRIMARY),
                            )
                            .wrap()
                            .selectable(false),
                        );
                    });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_cache_parses_once_for_same_content_and_width_and_reparses_on_change() {
        let mut cache = MarkdownRenderCache::new();
        assert_eq!(cache.parse_count(), 0);

        let sample = "# 核心结论\n\n支持 **粗体**、*斜体* 和 `inline_code`。\n\n- 列表项一\n- 列表项二\n\n> 引用一段话\n\n```rust\nlet x = 1;\n```";

        let first = cache.get_or_parse(sample, 240.0);
        assert_eq!(cache.parse_count(), 1);
        assert!(first.estimated_height_pt > 0.0);
        assert!(first
            .blocks
            .iter()
            .any(|b| matches!(b, MdBlock::Heading { level: 1, .. })));
        assert!(first
            .blocks
            .iter()
            .any(|b| matches!(b, MdBlock::Paragraph { .. })));
        assert!(first
            .blocks
            .iter()
            .any(|b| matches!(b, MdBlock::ListItem { .. })));
        assert!(first
            .blocks
            .iter()
            .any(|b| matches!(b, MdBlock::BlockQuote { .. })));
        assert!(first
            .blocks
            .iter()
            .any(|b| matches!(b, MdBlock::CodeBlock { .. })));

        // Repeated calls with same content and same 4pt quantized width (240.0 vs 241.0 -> both quantize to 240)
        for _ in 0..60 {
            let hit = cache.get_or_parse(sample, 241.0);
            assert!(Arc::ptr_eq(&first, &hit));
        }
        assert_eq!(
            cache.parse_count(),
            1,
            "60FPS repeated frames must not reparse unchanged Markdown"
        );

        // Changing quantized width triggers a reparse
        let wider = cache.get_or_parse(sample, 320.0);
        assert_eq!(cache.parse_count(), 2);
        assert!(!Arc::ptr_eq(&first, &wider));

        // Changing content triggers a reparse
        let updated = cache.get_or_parse("## 新标题\n\n更新内容", 240.0);
        assert_eq!(cache.parse_count(), 3);
        assert!(matches!(
            updated.blocks.first(),
            Some(MdBlock::Heading { level: 2, .. })
        ));
    }

    #[test]
    fn markdown_cache_respects_capacity_limit() {
        let mut cache = MarkdownRenderCache::new();
        for i in 0..(MARKDOWN_CACHE_CAPACITY + 20) {
            let _ = cache.get_or_parse(&format!("批注条目 {i}"), 200.0);
        }
        assert_eq!(cache.len(), MARKDOWN_CACHE_CAPACITY);
    }
}
