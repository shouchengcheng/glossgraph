//! Cross-platform CJK/ASCII text shaping and wrapping metrics via `cosmic-text`.

use cosmic_text::{Attrs, Buffer, FontSystem, Metrics, Shaping, SwashCache, Wrap};

/// Measured bounding box and wrapped visual line count for shaped text.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextMetrics {
    pub width: f32,
    pub height: f32,
    pub line_count: usize,
}

/// Stateful `cosmic-text` shaper wrapping [`FontSystem`] and [`SwashCache`].
#[derive(Debug)]
pub struct TextShaper {
    font_system: FontSystem,
    swash_cache: SwashCache,
}

impl Default for TextShaper {
    fn default() -> Self {
        Self::new()
    }
}

impl TextShaper {
    /// Initializes a [`TextShaper`] using discovered system fonts.
    #[must_use]
    pub fn new() -> Self {
        Self {
            font_system: FontSystem::new(),
            swash_cache: SwashCache::new(),
        }
    }

    /// Returns mutable access to the underlying [`FontSystem`].
    pub fn font_system_mut(&mut self) -> &mut FontSystem {
        &mut self.font_system
    }

    /// Returns mutable access to the underlying [`SwashCache`].
    pub fn swash_cache_mut(&mut self) -> &mut SwashCache {
        &mut self.swash_cache
    }

    /// Measures wrapped layout width, height, and line count using `Wrap::WordOrGlyph`.
    #[must_use]
    pub fn measure_wrapped_text(
        &mut self,
        text: &str,
        font_size: f32,
        line_height: f32,
        max_width: f32,
    ) -> TextMetrics {
        if text.is_empty() {
            return TextMetrics {
                width: 0.0,
                height: 0.0,
                line_count: 0,
            };
        }

        let safe_font_size = if font_size.is_finite() && font_size > 0.0 {
            font_size.max(1.0)
        } else {
            14.0
        };
        let safe_line_height = if line_height.is_finite() && line_height > 0.0 {
            line_height.max(safe_font_size)
        } else {
            safe_font_size * 1.4
        };
        let width_opt = if max_width.is_finite() && max_width > 0.0 {
            Some(max_width.max(safe_font_size))
        } else {
            None
        };

        let metrics = Metrics::new(safe_font_size, safe_line_height);
        let mut buffer = Buffer::new(&mut self.font_system, metrics);
        {
            let mut borrowed = buffer.borrow_with(&mut self.font_system);
            borrowed.set_wrap(Wrap::WordOrGlyph);
            borrowed.set_size(width_opt, None);
            let attrs = Attrs::new();
            borrowed.set_text(text, &attrs, Shaping::Advanced, None);
            borrowed.shape_until_scroll(true);
        }

        let mut max_line_width = 0.0_f32;
        let mut total_height = 0.0_f32;
        let mut line_count = 0_usize;

        for run in buffer.layout_runs() {
            line_count += 1;
            max_line_width = max_line_width.max(run.line_w);
            total_height += run.line_height;
        }

        if line_count == 0 {
            // Headless environments with zero system fonts still get deterministic non-zero bounds.
            let est_char_w = safe_font_size * 0.6;
            let wrap_width = width_opt.unwrap_or(f32::INFINITY);
            let chars_per_line = if wrap_width.is_finite() {
                ((wrap_width / est_char_w).floor() as usize).max(1)
            } else {
                usize::MAX
            };
            let mut fallback_lines = 0_usize;
            let mut fallback_width = 0.0_f32;
            for raw_line in text.split('\n') {
                let count = raw_line.chars().count();
                let wrapped = if count == 0 {
                    1
                } else {
                    count.div_ceil(chars_per_line)
                };
                fallback_lines += wrapped;
                let line_w = (count.min(chars_per_line) as f32) * est_char_w;
                fallback_width = fallback_width.max(line_w);
            }
            let fallback_lines = fallback_lines.max(1);
            return TextMetrics {
                width: fallback_width.max(est_char_w),
                height: fallback_lines as f32 * safe_line_height,
                line_count: fallback_lines,
            };
        }

        TextMetrics {
            width: max_line_width,
            height: total_height,
            line_count,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_text_has_zero_metrics() {
        let mut shaper = TextShaper::new();
        let m = shaper.measure_wrapped_text("", 14.0, 20.0, 120.0);
        assert_eq!(m.line_count, 0);
        assert_eq!(m.width, 0.0);
        assert_eq!(m.height, 0.0);
    }

    #[test]
    fn mixed_cjk_and_english_wraps_across_multiple_lines() {
        let mut shaper = TextShaper::new();
        let sample =
            "GlossGraph 是一款专注精读与双向链接的知识整理工具，支持 CJK 和 English 混排自动换行。";
        let narrow = shaper.measure_wrapped_text(sample, 14.0, 20.0, 110.0);
        let wide = shaper.measure_wrapped_text(sample, 14.0, 20.0, 2000.0);

        assert!(
            narrow.line_count > 1,
            "expected wrapped lines, got {narrow:?}"
        );
        assert!(narrow.width > 0.0);
        assert!(
            narrow.width <= 125.0,
            "narrow width exceeded wrap box: {}",
            narrow.width
        );
        assert!(narrow.height >= narrow.line_count as f32 * 20.0 - 0.1);
        assert!(narrow.line_count >= wide.line_count);
    }
}
