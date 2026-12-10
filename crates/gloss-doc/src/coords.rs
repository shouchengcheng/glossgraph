//! Normalized PDF coordinate mapping, pixel projection, and line-grouped text selection.

use gloss_core::{NormPoint, NormQuad, NormRect};

const PDF_COORD_EPS: f32 = 1.0e-4;

/// A single extracted character and its normalized page bounding box.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharBox {
    pub char_index: u32,
    pub ch: char,
    pub norm_rect: NormRect,
}

/// Contiguous text and line-merged highlight quads produced by selecting within a page rectangle.
#[derive(Debug, Clone, PartialEq)]
pub struct TextSelectionResult {
    pub char_start: u32,
    pub char_end: u32,
    pub text: String,
    pub quads: Vec<NormQuad>,
}

fn clamp_unit_eps(v: f32) -> f32 {
    if (-PDF_COORD_EPS..=0.0).contains(&v) {
        0.0
    } else if (1.0..=1.0 + PDF_COORD_EPS).contains(&v) {
        1.0
    } else {
        v
    }
}

/// Converts a PDF page-space rectangle (bottom-left origin, points) into a top-left normalized [`NormRect`].
///
/// Returns `None` if page dimensions are non-positive, inputs are non-finite, the box has
/// zero area, or coordinates lie outside `[0, 1]` beyond a small floating-point epsilon.
#[must_use]
pub fn pdf_rect_to_norm(
    left: f32,
    top_from_bottom: f32,
    right: f32,
    bottom_from_bottom: f32,
    page_width_pt: f32,
    page_height_pt: f32,
) -> Option<NormRect> {
    if !left.is_finite()
        || !top_from_bottom.is_finite()
        || !right.is_finite()
        || !bottom_from_bottom.is_finite()
        || !page_width_pt.is_finite()
        || !page_height_pt.is_finite()
        || page_width_pt <= 0.0
        || page_height_pt <= 0.0
    {
        return None;
    }

    let raw_x0 = left.min(right) / page_width_pt;
    let raw_x1 = left.max(right) / page_width_pt;
    let pdf_top = top_from_bottom.max(bottom_from_bottom);
    let pdf_bottom = top_from_bottom.min(bottom_from_bottom);

    let raw_y0 = 1.0 - (pdf_top / page_height_pt);
    let raw_y1 = 1.0 - (pdf_bottom / page_height_pt);

    let x0 = clamp_unit_eps(raw_x0);
    let x1 = clamp_unit_eps(raw_x1);
    let y0 = clamp_unit_eps(raw_y0);
    let y1 = clamp_unit_eps(raw_y1);

    if x0 < 0.0 || y0 < 0.0 || x1 > 1.0 || y1 > 1.0 {
        return None;
    }

    let width = x1 - x0;
    let height = y1 - y0;
    if width <= 0.0 || height <= 0.0 {
        return None;
    }

    NormRect::new(x0, y0, width, height).ok()
}

/// Projects a [`NormRect`] onto an integer pixel rectangle `(x, y, w, h)` within `(img_w, img_h)`.
///
/// Guarantees `w >= 1` and `h >= 1` and `x + w <= img_w`, `y + h <= img_h` whenever
/// `img_w > 0 && img_h > 0`. Returns `(0, 0, 0, 0)` if either image dimension is zero.
#[must_use]
pub fn norm_rect_to_pixel(rect: NormRect, img_w: u32, img_h: u32) -> (u32, u32, u32, u32) {
    if img_w == 0 || img_h == 0 {
        return (0, 0, 0, 0);
    }

    let max_x_idx = (img_w - 1) as f32;
    let max_y_idx = (img_h - 1) as f32;

    let x0 = (rect.x.clamp(0.0, 1.0) * img_w as f32)
        .floor()
        .clamp(0.0, max_x_idx) as u32;
    let y0 = (rect.y.clamp(0.0, 1.0) * img_h as f32)
        .floor()
        .clamp(0.0, max_y_idx) as u32;

    let x1_raw = ((rect.x + rect.width).clamp(0.0, 1.0) * img_w as f32).ceil();
    let y1_raw = ((rect.y + rect.height).clamp(0.0, 1.0) * img_h as f32).ceil();

    let x1 = x1_raw.clamp((x0 + 1) as f32, img_w as f32) as u32;
    let y1 = y1_raw.clamp((y0 + 1) as f32, img_h as f32) as u32;

    (x0, y0, x1 - x0, y1 - y0)
}

fn same_visual_line(line_rect: NormRect, next_rect: NormRect) -> bool {
    let line_bottom = line_rect.y + line_rect.height;
    let next_bottom = next_rect.y + next_rect.height;
    let vertical_overlap = line_bottom.min(next_bottom) - line_rect.y.max(next_rect.y);
    let min_h = line_rect.height.min(next_rect.height);
    if vertical_overlap > min_h * 0.35 {
        return true;
    }

    let line_cy = line_rect.y + line_rect.height * 0.5;
    let next_cy = next_rect.y + next_rect.height * 0.5;
    let max_h = line_rect.height.max(next_rect.height);
    (line_cy - next_cy).abs() <= max_h * 0.5
}

/// Selects all characters whose center or bounding box intersects `selection_rect`,
/// building a contiguous text string and line-grouped [`NormQuad`] highlight regions.
#[must_use]
pub fn extract_text_selection(
    chars: &[CharBox],
    selection_rect: NormRect,
) -> Option<TextSelectionResult> {
    let mut selected: Vec<&CharBox> = chars
        .iter()
        .filter(|c| {
            let center: NormPoint = c.norm_rect.center();
            selection_rect.contains(center) || selection_rect.intersects(&c.norm_rect)
        })
        .collect();

    if selected.is_empty() {
        return None;
    }

    selected.sort_by_key(|c| c.char_index);

    let char_start = selected.first()?.char_index;
    let char_end = selected.last()?.char_index.saturating_add(1);
    if char_start >= char_end {
        return None;
    }

    let mut text = String::with_capacity(selected.len());
    let mut line_rects: Vec<NormRect> = Vec::new();
    let mut current_line: Option<NormRect> = None;

    for ch_box in &selected {
        if ch_box.ch == '\0' {
            continue;
        }
        match current_line {
            None => {
                current_line = Some(ch_box.norm_rect);
                if ch_box.ch != '\r' {
                    text.push(ch_box.ch);
                }
            }
            Some(line_rect) => {
                if same_visual_line(line_rect, ch_box.norm_rect) {
                    current_line = Some(line_rect.union(&ch_box.norm_rect));
                    if ch_box.ch != '\r' {
                        text.push(ch_box.ch);
                    }
                } else {
                    line_rects.push(line_rect);
                    current_line = Some(ch_box.norm_rect);
                    if !text.ends_with('\n') && ch_box.ch != '\n' {
                        text.push('\n');
                    }
                    if ch_box.ch != '\r' {
                        text.push(ch_box.ch);
                    }
                }
            }
        }
    }

    if let Some(last_line) = current_line {
        line_rects.push(last_line);
    }

    let quads: Vec<NormQuad> = line_rects.into_iter().map(NormQuad::from_rect).collect();
    if quads.is_empty() {
        return None;
    }

    Some(TextSelectionResult {
        char_start,
        char_end,
        text,
        quads,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pdf_rect_to_norm_round_trip_and_edge_cases() {
        // US Letter 612x792: top-left quadrant in PDF bottom-left coords:
        // x: [0, 306], bottom_from_bottom: 396, top_from_bottom: 792
        let rect = pdf_rect_to_norm(0.0, 792.0, 306.0, 396.0, 612.0, 792.0).unwrap();
        assert!((rect.x - 0.0).abs() < 1e-6);
        assert!((rect.y - 0.0).abs() < 1e-6);
        assert!((rect.width - 0.5).abs() < 1e-6);
        assert!((rect.height - 0.5).abs() < 1e-6);

        // Bottom-right quadrant in PDF coords: y from 0..396 -> top-left y in [0.5, 1.0]
        let br = pdf_rect_to_norm(306.0, 396.0, 612.0, 0.0, 612.0, 792.0).unwrap();
        assert!((br.x - 0.5).abs() < 1e-6);
        assert!((br.y - 0.5).abs() < 1e-6);
        assert!((br.width - 0.5).abs() < 1e-6);
        assert!((br.height - 0.5).abs() < 1e-6);

        // Clamps tiny epsilon overshoot smoothly
        let eps = pdf_rect_to_norm(-0.001, 100.001, 50.0, -0.001, 100.0, 100.0).unwrap();
        assert_eq!(eps.x, 0.0);
        assert_eq!(eps.y, 0.0);
        assert!((eps.width - 0.5).abs() < 1e-6);
        assert!((eps.height - 1.0).abs() < 1e-6);

        // Invalid page sizes, NaN, zero area, or way out of bounds -> None
        assert!(pdf_rect_to_norm(0.0, 10.0, 10.0, 0.0, 0.0, 100.0).is_none());
        assert!(pdf_rect_to_norm(0.0, 10.0, 10.0, 0.0, 100.0, -10.0).is_none());
        assert!(pdf_rect_to_norm(f32::NAN, 10.0, 10.0, 0.0, 100.0, 100.0).is_none());
        assert!(pdf_rect_to_norm(10.0, 20.0, 10.0, 10.0, 100.0, 100.0).is_none());
        assert!(pdf_rect_to_norm(-50.0, 20.0, -10.0, 10.0, 100.0, 100.0).is_none());
    }

    #[test]
    fn norm_rect_to_pixel_clamps_valid_boxes() {
        let r = NormRect::new(0.25, 0.5, 0.5, 0.25).unwrap();
        assert_eq!(norm_rect_to_pixel(r, 400, 200), (100, 100, 200, 50));

        // Tiny sub-pixel box at bottom-right still returns valid w >= 1, h >= 1 in bounds
        let tiny = NormRect::new(0.9999, 0.9999, 0.0001, 0.0001).unwrap();
        let (x, y, w, h) = norm_rect_to_pixel(tiny, 100, 100);
        assert!(w >= 1 && h >= 1);
        assert!(x + w <= 100 && y + h <= 100);

        assert_eq!(norm_rect_to_pixel(r, 0, 100), (0, 0, 0, 0));
        assert_eq!(norm_rect_to_pixel(r, 100, 0), (0, 0, 0, 0));
    }

    #[test]
    fn extract_text_selection_single_and_multiline_quad_grouping() {
        let mut chars = Vec::new();
        // Line 1: "Alpha" at y = 0.10..0.13
        for (i, ch) in "Alpha".chars().enumerate() {
            chars.push(CharBox {
                char_index: i as u32,
                ch,
                norm_rect: NormRect::new(0.10 + (i as f32) * 0.03, 0.10, 0.025, 0.03).unwrap(),
            });
        }
        // Line 2: "Beta" at y = 0.20..0.23
        for (i, ch) in "Beta".chars().enumerate() {
            chars.push(CharBox {
                char_index: 5 + i as u32,
                ch,
                norm_rect: NormRect::new(0.10 + (i as f32) * 0.03, 0.20, 0.025, 0.03).unwrap(),
            });
        }

        // Single-line slice: "lph"
        let single_sel = NormRect::new(0.135, 0.095, 0.08, 0.04).unwrap();
        let res1 = extract_text_selection(&chars, single_sel).unwrap();
        assert_eq!(res1.text, "lph");
        assert_eq!(res1.char_start, 1);
        assert_eq!(res1.char_end, 4);
        assert_eq!(res1.quads.len(), 1);
        let q0 = res1.quads[0].bounding_rect();
        assert!((q0.x - 0.13).abs() < 1e-5);
        assert!((q0.y - 0.10).abs() < 1e-5);

        // Multi-line selection covering both lines
        let multi_sel = NormRect::new(0.09, 0.09, 0.25, 0.16).unwrap();
        let res2 = extract_text_selection(&chars, multi_sel).unwrap();
        assert_eq!(res2.text, "Alpha\nBeta");
        assert_eq!(res2.char_start, 0);
        assert_eq!(res2.char_end, 9);
        assert_eq!(res2.quads.len(), 2);
        assert!(res2.quads[0].bounding_rect().y < res2.quads[1].bounding_rect().y);

        // Non-overlapping selection -> None
        let empty_sel = NormRect::new(0.7, 0.7, 0.1, 0.1).unwrap();
        assert!(extract_text_selection(&chars, empty_sel).is_none());
    }
}
