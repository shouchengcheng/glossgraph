//! Pure-Rust single-page image document backend (`.png`, `.jpg`, `.jpeg`, `.webp`).

use std::fs;
use std::path::Path;
use std::sync::Arc;

use gloss_core::{DocumentFormat, NormRect};
use image::imageops::FilterType;
use image::RgbaImage;

use crate::backend::{
    DocumentBackend, LoadedPdfDocument, PageMetrics, RenderedPage, MAX_RENDER_DIMENSION_PX,
    MAX_ZOOM, MIN_ZOOM,
};
use crate::coords::CharBox;
use crate::error::DocError;

const MIN_LOGICAL_MAX_SIDE_PT: f32 = 300.0;
const MAX_LOGICAL_MAX_SIDE_PT: f32 = 1200.0;

/// Single-page image document backed by pure-Rust `image` decoding and resampling.
#[derive(Debug, Clone)]
pub struct ImageDocBackend {
    rgba_image: RgbaImage,
    rgba_raw: Arc<[u8]>,
    width_pt: f32,
    height_pt: f32,
}

impl ImageDocBackend {
    /// Decodes an image file (`.png`, `.jpg`, `.jpeg`, `.webp`) from disk.
    pub fn open_file(path: &Path) -> Result<Self, DocError> {
        let bytes = fs::read(path)?;
        Self::from_bytes(&bytes, &path.display().to_string())
    }

    /// Decodes an image from in-memory bytes.
    pub fn from_bytes(bytes: &[u8], source_label: &str) -> Result<Self, DocError> {
        let rgba_image = image::load_from_memory(bytes)?.to_rgba8();
        let img_w = rgba_image.width();
        let img_h = rgba_image.height();
        if img_w == 0 || img_h == 0 {
            return Err(DocError::InvalidDocument(format!(
                "image '{source_label}' has empty dimensions ({img_w}x{img_h})"
            )));
        }

        // Convert 96 DPI pixels to 72 DPI logical points, clamping max edge into a readable range
        // while preserving the exact pixel aspect ratio.
        let raw_w = (img_w as f32) * (72.0 / 96.0);
        let raw_h = (img_h as f32) * (72.0 / 96.0);
        let max_side = raw_w.max(raw_h).max(1.0);
        let logical_scale = if max_side > MAX_LOGICAL_MAX_SIDE_PT {
            MAX_LOGICAL_MAX_SIDE_PT / max_side
        } else if max_side < MIN_LOGICAL_MAX_SIDE_PT {
            MIN_LOGICAL_MAX_SIDE_PT / max_side
        } else {
            1.0
        };
        let width_pt = (raw_w * logical_scale).max(1.0);
        let height_pt = (raw_h * logical_scale).max(1.0);

        let rgba_raw: Arc<[u8]> = Arc::from(rgba_image.as_raw().as_slice());

        Ok(Self {
            rgba_image,
            rgba_raw,
            width_pt,
            height_pt,
        })
    }

    fn validate_page_idx(&self, page_idx: u32) -> Result<(), DocError> {
        if page_idx != 0 {
            return Err(DocError::InvalidPageIndex {
                page_idx,
                page_count: 1,
            });
        }
        Ok(())
    }
}

impl DocumentBackend for ImageDocBackend {
    fn format(&self) -> DocumentFormat {
        DocumentFormat::Image
    }

    fn page_count(&self) -> u32 {
        1
    }

    fn page_size_pt(&self, page_idx: u32) -> Result<(f32, f32), DocError> {
        self.validate_page_idx(page_idx)?;
        Ok((self.width_pt, self.height_pt))
    }

    fn render_page_rgba(&self, page_idx: u32, scale_factor: f32) -> Result<RenderedPage, DocError> {
        self.validate_page_idx(page_idx)?;

        let clamped_scale = if scale_factor.is_finite() {
            scale_factor.clamp(MIN_ZOOM, MAX_ZOOM)
        } else {
            1.0
        };

        let max_base = self.width_pt.max(self.height_pt).max(1.0);
        let min_base = self.width_pt.min(self.height_pt).max(1.0);
        let max_scale = (MAX_RENDER_DIMENSION_PX / max_base).max(0.01);
        let min_scale = 1.0 / min_base;
        let effective_scale = clamped_scale.min(max_scale).max(min_scale);

        let target_w = ((self.width_pt * effective_scale).round() as u32)
            .clamp(1, MAX_RENDER_DIMENSION_PX as u32);
        let target_h = ((self.height_pt * effective_scale).round() as u32)
            .clamp(1, MAX_RENDER_DIMENSION_PX as u32);

        if target_w == self.rgba_image.width() && target_h == self.rgba_image.height() {
            return Ok(RenderedPage {
                width: target_w,
                height: target_h,
                rgba: Arc::clone(&self.rgba_raw),
            });
        }

        let resized =
            image::imageops::resize(&self.rgba_image, target_w, target_h, FilterType::Triangle);
        let width = resized.width();
        let height = resized.height();
        let rgba = Arc::from(resized.into_raw());

        Ok(RenderedPage {
            width,
            height,
            rgba,
        })
    }

    fn extract_text_in_rect(
        &self,
        page_idx: u32,
        _norm_rect: NormRect,
    ) -> Result<String, DocError> {
        self.validate_page_idx(page_idx)?;
        Ok(String::new())
    }
}

impl LoadedPdfDocument for ImageDocBackend {
    fn format(&self) -> DocumentFormat {
        DocumentFormat::Image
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
        self.validate_page_idx(page_idx)?;
        Ok(Vec::new())
    }
}
