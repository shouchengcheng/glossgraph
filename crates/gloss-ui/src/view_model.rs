//! Pure view-model projection, intent capture types, local transient UI state, and coordinate math.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::time::Instant;

use gloss_core::{
    AnchorId, AnnotationColor, Card, CardId, DocumentId, LinkId, MindMapNodeId, NormPoint,
    NormRect, WorkspaceSnapshot,
};
use gloss_graph::{ForestIndex, LinkIndex};

use crate::markdown_view::{self, MarkdownRenderCache};
use crate::theme;
use crate::toast::{ToastKind, ToastState};

/// Unified safe margin (in logical points) kept around all floating overlays.
pub const VIEWPORT_CLAMP_MARGIN: f32 = 12.0;

/// Interactive hit-area width (in logical points) for the reader/mindmap split divider.
pub const DIVIDER_HIT_WIDTH_PT: f32 = 10.0;

/// Debounce duration (in milliseconds) after divider drag before triggering crisp re-render.
pub const DIVIDER_DEBOUNCE_MS: u64 = 120;

/// Default left reader pane ratio in `[0.20, 0.80]`.
pub const DEFAULT_SPLIT_RATIO: f32 = 0.45;

/// Minimum left reader pane split ratio.
pub const MIN_SPLIT_RATIO: f32 = 0.20;

/// Maximum left reader pane split ratio.
pub const MAX_SPLIT_RATIO: f32 = 0.80;

/// Default duration (in milliseconds) for fullscreen/split layout transitions.
pub const SPLIT_ANIM_DURATION_MS: u64 = 220;

/// Timeout duration (in milliseconds) before an incomplete Emacs key prefix auto-cancels.
pub const KEY_PREFIX_TIMEOUT_MS: u64 = 2000;

/// Settle duration (in milliseconds) after reader viewport changes before dispatching Pass 2 HiRes.
pub const PASS2_HIRES_SETTLE_MS: u64 = 60;

/// Zoom threshold above which reader pages request localized viewport sub-tile rasterization.
pub const SUBTILE_ZOOM_THRESHOLD: f32 = 1.5;

/// Workspace tri-state layout mode between split view and single-pane focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WorkspaceLayoutMode {
    #[default]
    Split,
    DocumentOnly,
    MindMapOnly,
}

/// Last interacted primary workspace pane used by `C-x 1`, `C-x o`, and `C-c g`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WorkspaceFocusPane {
    #[default]
    Document,
    MindMap,
}

/// Active `220ms` Cubic Ease-Out split ratio transition animation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SplitAnimation {
    pub from: f32,
    pub to: f32,
    pub started_at: Instant,
    pub duration_ms: u64,
}

/// Emacs-style prefix key currently awaiting its second chord key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyPrefix {
    CtrlX,
    CtrlC,
    CtrlH,
}

impl KeyPrefix {
    /// Returns the compact status pill text displayed in the bottom-left corner.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::CtrlX => "C-x -",
            Self::CtrlC => "C-c -",
            Self::CtrlH => "C-h -",
        }
    }
}

/// Pending Emacs key prefix together with its start timestamp for `2000ms` auto-expiration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingKeyPrefix {
    pub prefix: KeyPrefix,
    pub started_at: Instant,
}

/// Clamps finite split ratios to `[0.20, 0.80]`, returning `0.45` for non-finite inputs.
#[must_use]
pub fn clamp_split_ratio(ratio: f32) -> f32 {
    if ratio.is_finite() {
        ratio.clamp(MIN_SPLIT_RATIO, MAX_SPLIT_RATIO)
    } else {
        DEFAULT_SPLIT_RATIO
    }
}

/// Samples a Cubic Ease-Out (`e(t) = 1 - (1 - t)^3`) split ratio transition.
///
/// Returns `(current_ratio, finished)`.
#[must_use]
pub fn sample_split_animation(
    from: f32,
    to: f32,
    elapsed_ms: f32,
    duration_ms: f32,
) -> (f32, bool) {
    let safe_from = if from.is_finite() {
        from.clamp(0.0, 1.0)
    } else {
        DEFAULT_SPLIT_RATIO
    };
    let safe_to = if to.is_finite() {
        to.clamp(0.0, 1.0)
    } else {
        DEFAULT_SPLIT_RATIO
    };
    if !duration_ms.is_finite() || duration_ms <= 0.0 || !elapsed_ms.is_finite() {
        return (safe_to, true);
    }
    let clamped_elapsed = elapsed_ms.max(0.0);
    let finished = clamped_elapsed >= duration_ms;
    let t = (clamped_elapsed / duration_ms).clamp(0.0, 1.0);
    let eased = 1.0 - (1.0 - t).powi(3);
    let ratio = if finished {
        safe_to
    } else {
        safe_from + (safe_to - safe_from) * eased
    };
    (ratio, finished)
}

/// Maximum logical width of an embedded region screenshot preview inside a mind map node.
pub const MINDMAP_REGION_MAX_WIDTH: f32 = 240.0;

/// Maximum logical height of an embedded region screenshot preview inside a mind map node.
pub const MINDMAP_REGION_MAX_HEIGHT: f32 = 150.0;

/// Maximum number of wrapped text excerpt lines rendered inside a mind map card body.
pub const MINDMAP_EXCERPT_MAX_LINES: usize = 4;

/// Maximum number of wrapped lines rendered inside a below-card note box.
pub const MINDMAP_NOTE_MAX_LINES: usize = 4;

/// World-space height of the collapsed `"▸ 批注"` badge below a card when global notes are enabled.
pub const MINDMAP_NOTE_COLLAPSED_BADGE_HEIGHT: f32 = theme::FONT_CAPTION * 1.35 + theme::SPACE_XS;

/// Minimum normalized width/height when resizing a PDF region anchor.
pub const MIN_REGION_NORM_SIZE: f32 = 0.02;

/// Clamps `rect` so that it stays strictly inside `viewport.shrink(margin)`.
///
/// If `viewport.shrink(margin)` collapses to non-positive width or height, falls back to `viewport`.
#[must_use]
pub fn clamp_to_viewport(rect: egui::Rect, viewport: egui::Rect, margin: f32) -> egui::Rect {
    if !viewport.is_finite() {
        return rect;
    }
    let m = if margin.is_finite() && margin >= 0.0 {
        margin
    } else {
        0.0
    };
    let shrunk = viewport.shrink(m);
    let safe = if shrunk.width() <= 0.0 || shrunk.height() <= 0.0 {
        viewport
    } else {
        shrunk
    };

    let raw_w = if rect.width().is_finite() {
        rect.width()
    } else {
        0.0
    };
    let raw_h = if rect.height().is_finite() {
        rect.height()
    } else {
        0.0
    };
    let w = raw_w.min(safe.width()).max(0.0);
    let h = raw_h.min(safe.height()).max(0.0);

    let raw_x = if rect.min.x.is_finite() {
        rect.min.x
    } else {
        safe.min.x
    };
    let raw_y = if rect.min.y.is_finite() {
        rect.min.y
    } else {
        safe.min.y
    };
    let x = raw_x.clamp(safe.min.x, (safe.max.x - w).max(safe.min.x));
    let y = raw_y.clamp(safe.min.y, (safe.max.y - h).max(safe.min.y));

    egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, h))
}

/// Positions a floating popover of `popover_size` strictly outside `target_rect` so it does not
/// occlude document text or the active selection: prefers placing **above** `target_rect`
/// (`target_rect.min.y - popover_size.y - theme::SPACE_SM`), flips **below**
/// (`target_rect.max.y + theme::SPACE_SM`) when space above is insufficient, and clamps cleanly
/// within `viewport` with `margin`.
#[must_use]
pub fn position_popover_outside_rect(
    target_rect: egui::Rect,
    popover_size: egui::Vec2,
    viewport: egui::Rect,
    margin: f32,
) -> egui::Pos2 {
    let safe_w = if popover_size.x.is_finite() {
        popover_size.x.max(0.0)
    } else {
        0.0
    };
    let safe_h = if popover_size.y.is_finite() {
        popover_size.y.max(0.0)
    } else {
        0.0
    };
    let size = egui::vec2(safe_w, safe_h);
    let safe_viewport = clamp_to_viewport(viewport, viewport, margin);

    let desired_x = target_rect.center().x - size.x * 0.5;
    let above_y = target_rect.min.y - size.y - theme::SPACE_SM;
    let below_y = target_rect.max.y + theme::SPACE_SM;

    let chosen_y = if above_y >= safe_viewport.min.y {
        above_y
    } else if below_y + size.y <= safe_viewport.max.y {
        below_y
    } else {
        let room_above = (target_rect.min.y - safe_viewport.min.y).max(0.0);
        let room_below = (safe_viewport.max.y - target_rect.max.y).max(0.0);
        if room_below >= room_above {
            below_y
        } else {
            above_y
        }
    };

    let desired = egui::Rect::from_min_size(egui::pos2(desired_x, chosen_y), size);
    clamp_to_viewport(desired, viewport, margin).min
}

/// Default canvas pan offset so roots placed at `(0, 0)` start inside the visible viewport.
pub const DEFAULT_PAN_OFFSET: egui::Vec2 = egui::vec2(48.0, 48.0);

/// Duration of the anchor jump highlight pulse animation in seconds.
pub const ANCHOR_PULSE_DURATION_SECS: f64 = 1.2;

/// Horizontal breathing margin on each side of the PDF page in logical points (`theme::SPACE_XL`).
pub const READER_HORIZONTAL_MARGIN_PT: f32 = 24.0;

/// Minimum logical width of a rendered PDF page in points.
pub const MIN_READER_PAGE_WIDTH_PT: f32 = 160.0;

/// A4 fallback page size in PDF points `[width_pt, height_pt]` used before document metrics arrive.
pub const DEFAULT_PAGE_SIZE_PT: [f32; 2] = [595.0, 842.0];

/// Computed logical layout size and physical rasterization scale for the active PDF page.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ReaderPageLayout {
    pub logical_size: egui::Vec2,
    pub render_scale: f32,
}

/// Computes the logical PDF page size and physical HiDPI rasterization scale.
#[must_use]
pub fn compute_reader_page_layout(
    pane_width: f32,
    page_size_pt: [f32; 2],
    fit_to_width: bool,
    zoom: f32,
    pixels_per_point: f32,
) -> ReaderPageLayout {
    let [page_width_pt, page_height_pt] = if page_size_pt[0].is_finite()
        && page_size_pt[0] > 1.0
        && page_size_pt[1].is_finite()
        && page_size_pt[1] > 1.0
    {
        page_size_pt
    } else {
        DEFAULT_PAGE_SIZE_PT
    };

    let safe_zoom = if zoom.is_finite() && zoom > 0.0 {
        zoom.clamp(0.25, 4.0)
    } else {
        1.0
    };

    let safe_ppp = if pixels_per_point.is_finite() && pixels_per_point > 0.0 {
        pixels_per_point.clamp(0.5, 4.0)
    } else {
        1.0
    };

    let safe_pane_width = if pane_width.is_finite() {
        pane_width
    } else {
        MIN_READER_PAGE_WIDTH_PT + 2.0 * READER_HORIZONTAL_MARGIN_PT
    };

    let available_w =
        (safe_pane_width - 2.0 * READER_HORIZONTAL_MARGIN_PT).max(MIN_READER_PAGE_WIDTH_PT);
    let logical_w = if fit_to_width {
        available_w * safe_zoom
    } else {
        page_width_pt * safe_zoom
    };
    let aspect = page_height_pt / page_width_pt;
    let logical_h = (logical_w * aspect).max(1.0);
    let render_scale = ((logical_w / page_width_pt) * safe_ppp).clamp(0.25, 6.0);

    ReaderPageLayout {
        logical_size: egui::vec2(logical_w, logical_h),
        render_scale,
    }
}

/// Vertical spacing (in logical points) between consecutive PDF pages in continuous scroll mode.
pub const PAGE_VERTICAL_GAP_PT: f32 = 16.0;

/// Extra bottom padding (in logical points) at the end of the continuous PDF document so the
/// floating bottom page/zoom pill never obscures the last page.
pub const READER_BOTTOM_PADDING_PT: f32 = 72.0;

/// Vertical layout slot for a single PDF page inside a continuous scrolling document.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageLayoutSlot {
    pub page_idx: u32,
    pub top_y: f32,
    pub size: egui::Vec2,
    pub render_scale: f32,
}

/// Cumulative vertical layout for all pages in the active PDF document.
#[derive(Debug, Clone, PartialEq)]
pub struct ContinuousDocLayout {
    pub pages: Vec<PageLayoutSlot>,
    pub total_height: f32,
    pub max_width: f32,
}

/// Computes cumulative vertical offsets, logical dimensions, and HiDPI render scales for all pages
/// in a continuous scrolling PDF document.
#[must_use]
pub fn compute_continuous_doc_layout(
    pane_width: f32,
    page_sizes_pt: &[[f32; 2]],
    fit_to_width: bool,
    zoom: f32,
    pixels_per_point: f32,
) -> ContinuousDocLayout {
    if page_sizes_pt.is_empty() {
        return ContinuousDocLayout {
            pages: Vec::new(),
            total_height: PAGE_VERTICAL_GAP_PT + READER_BOTTOM_PADDING_PT,
            max_width: 0.0,
        };
    }

    let mut pages = Vec::with_capacity(page_sizes_pt.len());
    let mut y = PAGE_VERTICAL_GAP_PT;
    let mut max_width: f32 = 0.0;
    let mut last_bottom = PAGE_VERTICAL_GAP_PT;

    for (idx, &size_pt) in page_sizes_pt.iter().enumerate() {
        let slot =
            compute_reader_page_layout(pane_width, size_pt, fit_to_width, zoom, pixels_per_point);
        pages.push(PageLayoutSlot {
            page_idx: idx as u32,
            top_y: y,
            size: slot.logical_size,
            render_scale: slot.render_scale,
        });
        max_width = max_width.max(slot.logical_size.x);
        last_bottom = y + slot.logical_size.y;
        y = last_bottom + PAGE_VERTICAL_GAP_PT;
    }

    ContinuousDocLayout {
        pages,
        total_height: last_bottom + READER_BOTTOM_PADDING_PT,
        max_width,
    }
}

/// Computes `(first_visible, last_visible, center_active_page)` for the viewport interval
/// `[scroll_top, scroll_top + viewport_height]` inside `layout`.
///
/// `center_active_page` is the page containing (or vertically closest to) the viewport midpoint
/// `scroll_top + viewport_height * 0.5`.
#[must_use]
pub fn compute_visible_page_window(
    layout: &ContinuousDocLayout,
    scroll_top: f32,
    viewport_height: f32,
) -> (u32, u32, u32) {
    if layout.pages.is_empty() {
        return (0, 0, 0);
    }

    let top = if scroll_top.is_finite() {
        scroll_top.max(0.0)
    } else {
        0.0
    };
    let vh = if viewport_height.is_finite() && viewport_height > 0.0 {
        viewport_height
    } else {
        1.0
    };
    let bottom = top + vh;
    let center = top + vh * 0.5;

    let mut first_vis: Option<u32> = None;
    let mut last_vis: Option<u32> = None;
    let mut best_center_page = layout.pages[0].page_idx;
    let mut best_center_dist = f32::INFINITY;

    for slot in &layout.pages {
        let slot_top = slot.top_y;
        let slot_bottom = slot.top_y + slot.size.y;

        if slot_bottom >= top && slot_top <= bottom {
            if first_vis.is_none() {
                first_vis = Some(slot.page_idx);
            }
            last_vis = Some(slot.page_idx);
        }

        let dist = if center < slot_top {
            slot_top - center
        } else if center > slot_bottom {
            center - slot_bottom
        } else {
            0.0
        };
        if dist < best_center_dist {
            best_center_dist = dist;
            best_center_page = slot.page_idx;
        }
    }

    match (first_vis, last_vis) {
        (Some(f), Some(l)) => (f, l, best_center_page),
        _ => (best_center_page, best_center_page, best_center_page),
    }
}

/// Vertical scroll direction of the continuous document reader.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ScrollDirection {
    #[default]
    Down,
    Up,
}

/// UI-side priority tier for visible and lookahead document page rendering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum ReaderRenderPriority {
    #[default]
    P0Visible = 0,
    P1NearPrefetch = 1,
    P2FarPrefetch = 2,
}

/// Per-page scheduling entry emitted inside [`UiIntent::SyncVisiblePages`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageRenderPlanItem {
    pub page_idx: u32,
    pub scale: f32,
    pub priority: ReaderRenderPriority,
    pub want_hires: bool,
}

/// Computes asymmetric direction-aware prefetch window `(window_min, window_max, plan)`:
/// - `ScrollDirection::Down` -> `[-1, +5]` around `[first_vis, last_vis]`
/// - `ScrollDirection::Up`   -> `[-5, +1]` around `[first_vis, last_vis]`
/// - Visible pages (`[first_vis, last_vis]`) -> `P0Visible` (`want_hires = visible_hires_ready`)
/// - Ahead `1..=2` pages -> `P1NearPrefetch` (`want_hires = true` for immediate crisp scroll)
/// - Ahead `3..=5` pages + trailing `1` page -> `P2FarPrefetch` (`want_hires = false` lightweight preview)
#[must_use]
pub fn build_direction_prefetch_plan(
    first_vis: u32,
    last_vis: u32,
    page_count: u32,
    direction: ScrollDirection,
    page_scales: &[f32],
    visible_hires_ready: bool,
) -> (u32, u32, Vec<PageRenderPlanItem>) {
    if page_count == 0 {
        return (0, 0, Vec::new());
    }

    let max_idx = page_count - 1;
    let vis_first = first_vis.min(max_idx);
    let vis_last = last_vis.min(max_idx).max(vis_first);

    let (window_min, window_max) = match direction {
        ScrollDirection::Down => (
            vis_first.saturating_sub(1),
            vis_last.saturating_add(5).min(max_idx),
        ),
        ScrollDirection::Up => (
            vis_first.saturating_sub(5),
            vis_last.saturating_add(1).min(max_idx),
        ),
    };

    let mut plan = Vec::with_capacity((window_max - window_min + 1) as usize);
    for page_idx in window_min..=window_max {
        let scale = page_scales
            .get(page_idx as usize)
            .copied()
            .filter(|s| s.is_finite() && *s > 0.0)
            .unwrap_or(1.0);

        let (priority, want_hires) = if page_idx >= vis_first && page_idx <= vis_last {
            (ReaderRenderPriority::P0Visible, visible_hires_ready)
        } else {
            let is_ahead_near = match direction {
                ScrollDirection::Down => page_idx > vis_last && page_idx - vis_last <= 2,
                ScrollDirection::Up => page_idx < vis_first && vis_first - page_idx <= 2,
            };
            if is_ahead_near {
                (ReaderRenderPriority::P1NearPrefetch, true)
            } else {
                (ReaderRenderPriority::P2FarPrefetch, false)
            }
        };

        plan.push(PageRenderPlanItem {
            page_idx,
            scale,
            priority,
            want_hires,
        });
    }

    plan.sort_by_key(|item| {
        let dist_to_visible = if item.page_idx >= vis_first && item.page_idx <= vis_last {
            0
        } else {
            vis_first
                .saturating_sub(item.page_idx)
                .max(item.page_idx.saturating_sub(vis_last))
        };
        (item.priority, dist_to_visible, item.page_idx)
    });

    (window_min, window_max, plan)
}

/// Active pointer tool mode in the PDF reader pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ReaderToolMode {
    #[default]
    RegionCrop,
    PanInspect,
}

/// Read-only GPU texture metadata for the active PDF page.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageTextureView {
    pub texture_id: egui::TextureId,
    pub size_px: [u32; 2],
    pub sub_rect: Option<NormRect>,
}

impl PageTextureView {
    /// Creates a [`PageTextureView`] covering the full page from an egui texture ID and pixel dimensions.
    #[must_use]
    pub const fn new(texture_id: egui::TextureId, size_px: [u32; 2]) -> Self {
        Self {
            texture_id,
            size_px,
            sub_rect: None,
        }
    }

    /// Creates a [`PageTextureView`] covering an optional normalized page sub-rectangle.
    #[must_use]
    pub const fn with_sub_rect(
        texture_id: egui::TextureId,
        size_px: [u32; 2],
        sub_rect: Option<NormRect>,
    ) -> Self {
        Self {
            texture_id,
            size_px,
            sub_rect,
        }
    }
}

/// Read-only GPU texture metadata for a cropped region excerpt preview.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegionPreview<'a> {
    pub blob_hash: &'a str,
    pub texture_id: egui::TextureId,
    pub size_px: [u32; 2],
}

/// Read-only GPU texture metadata cached per card for mind map & card pool region previews.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CardRegionTexture {
    pub texture_id: egui::TextureId,
    pub size_px: [u32; 2],
}

/// Pending PDF drag selection awaiting action in the in-place contextual popover.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PendingReaderSelection {
    pub doc_id: DocumentId,
    pub page_idx: u32,
    pub norm_rect: NormRect,
    pub anchor_screen_pos: egui::Pos2,
}

/// Active focus pulse animation triggered after jumping to a source anchor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AnchorPulse {
    pub anchor_id: AnchorId,
    pub started_at_secs: f64,
}

/// Returns normalized pulse intensity in `[0.0, 1.0]` for an animation started at `started_at_secs`.
#[must_use]
fn pulse_intensity_at(started_at_secs: f64, now_secs: f64) -> f32 {
    if !now_secs.is_finite() || !started_at_secs.is_finite() {
        return 0.0;
    }
    let elapsed = now_secs - started_at_secs;
    if !(0.0..ANCHOR_PULSE_DURATION_SECS).contains(&elapsed) {
        return 0.0;
    }
    let progress = (elapsed / ANCHOR_PULSE_DURATION_SECS) as f32;
    let fade = 1.0 - progress;
    let wave = 0.65 + 0.35 * (progress * std::f32::consts::TAU * 2.0).sin().abs();
    (fade * wave).clamp(0.0, 1.0)
}

/// Returns normalized pulse intensity in `[0.0, 1.0]` for `anchor_id` at `now_secs`.
#[must_use]
pub fn anchor_pulse_intensity(
    pulse: Option<AnchorPulse>,
    anchor_id: AnchorId,
    now_secs: f64,
) -> f32 {
    let Some(pulse) = pulse else {
        return 0.0;
    };
    if pulse.anchor_id != anchor_id {
        return 0.0;
    }
    pulse_intensity_at(pulse.started_at_secs, now_secs)
}

/// Returns normalized pulse intensity in `[0.0, 1.0]` for mind map `node_id` at `now_secs`.
#[must_use]
pub fn node_focus_pulse_intensity(
    pulse: Option<(MindMapNodeId, f64)>,
    node_id: MindMapNodeId,
    now_secs: f64,
) -> f32 {
    let Some((target_id, started_at_secs)) = pulse else {
        return 0.0;
    };
    if target_id != node_id {
        return 0.0;
    }
    pulse_intensity_at(started_at_secs, now_secs)
}

/// Returns normalized pulse intensity in `[0.0, 1.0]` for mind map `node_id` using a monotonic [`Instant`].
#[must_use]
pub fn mindmap_node_pulse_intensity(
    pulse: Option<(MindMapNodeId, Instant)>,
    node_id: MindMapNodeId,
    now: Instant,
) -> f32 {
    let Some((target_id, started_at)) = pulse else {
        return 0.0;
    };
    if target_id != node_id || now < started_at {
        return 0.0;
    }
    let elapsed = now.saturating_duration_since(started_at).as_secs_f64();
    pulse_intensity_at(0.0, elapsed)
}

/// Read-only projection of workspace state consumed by `gloss-ui` each frame.
#[derive(Debug, Clone, Copy)]
pub struct UiViewModel<'a> {
    pub snapshot: &'a WorkspaceSnapshot,
    pub forest: &'a ForestIndex,
    pub link_index: &'a LinkIndex,
    pub active_doc_id: Option<DocumentId>,
    pub open_doc_tabs: &'a [DocumentId],
    pub active_page_idx: u32,
    pub active_page_size_pt: Option<[f32; 2]>,
    pub active_doc_page_sizes_pt: &'a [[f32; 2]],
    pub fit_to_width: bool,
    pub zoom: f32,
    pub active_page_texture: Option<PageTextureView>,
    pub active_page_textures: &'a HashMap<u32, PageTextureView>,
    pub active_page_errors: Option<&'a HashMap<u32, String>>,
    pub region_preview: Option<RegionPreview<'a>>,
    pub card_region_textures: &'a HashMap<CardId, CardRegionTexture>,
    pub doc_path_exists: &'a HashMap<DocumentId, bool>,
    pub vault_dir_name: Option<&'a str>,
    pub vault_dir_path: Option<&'a str>,
    pub scroll_to_target: Option<(u32, Option<f32>)>,
    pub focused_anchor_id: Option<AnchorId>,
    pub selected_card_id: Option<CardId>,
    pub selected_node_id: Option<MindMapNodeId>,
    pub focus_mindmap_node_request: Option<MindMapNodeId>,
    pub focus_sidebar_card_request: Option<CardId>,
    pub can_undo: bool,
    pub can_redo: bool,
    pub backend_status: &'a str,
    pub status_message: Option<&'a str>,
    pub status_undoable: bool,
}

/// User actions emitted by `gloss-ui` for execution by the application controller.
#[derive(Debug, Clone, PartialEq)]
pub enum UiIntent {
    RequestOpenVaultFolderDialog,
    RefreshVaultFolder,
    RequestOpenDocumentDialog,
    ImportExternalDocuments(Vec<PathBuf>),
    RequestRelocateDocumentDialog {
        doc_id: DocumentId,
    },
    SelectDocument(DocumentId),
    CloseDocumentTab(DocumentId),
    SetPage(u32),
    SetZoom(f32),
    SetFitToWidth(bool),
    RequestRenderScale {
        scale: f32,
    },
    SyncVisiblePages {
        active_page_idx: u32,
        visible_range: (u32, u32),
        window_range: (u32, u32),
        render_pages: Vec<(u32, f32)>,
        render_plan: Vec<PageRenderPlanItem>,
        hires_ready: bool,
        sub_rects: Vec<(u32, NormRect)>,
    },
    CropRegionExcerpt {
        doc_id: DocumentId,
        page_idx: u32,
        norm_rect: NormRect,
        caption: String,
        add_to_mindmap: bool,
    },
    SelectAnchor(AnchorId),
    SelectCard(CardId),
    SelectMindMapNode(MindMapNodeId),
    CreateStandaloneCard {
        title_or_excerpt: String,
        parent_node_id: Option<MindMapNodeId>,
    },
    CreateSiblingCard {
        reference_node_id: MindMapNodeId,
        title_or_excerpt: String,
    },
    AddCardToMindMap {
        card_id: CardId,
        parent_id: Option<MindMapNodeId>,
    },
    MoveMindMapNodeLive {
        node_id: MindMapNodeId,
        x: f32,
        y: f32,
    },
    CommitMindMapNodeMove {
        node_id: MindMapNodeId,
        from_x: f32,
        from_y: f32,
        to_x: f32,
        to_y: f32,
    },
    ReparentMindMapNode {
        node_id: MindMapNodeId,
        new_parent_id: Option<MindMapNodeId>,
    },
    ToggleMindMapNodeCollapse {
        node_id: MindMapNodeId,
    },
    RemoveMindMapNode {
        node_id: MindMapNodeId,
        reparent_children: bool,
    },
    AutoLayoutMindMap,
    AutoLayoutMindMapWithSizes {
        node_sizes: HashMap<MindMapNodeId, (f32, f32)>,
        record_undo: bool,
    },
    JumpToCardSource {
        card_id: CardId,
    },
    UpdateCardNote {
        card_id: CardId,
        note_markdown: String,
    },
    UpdateCardTags {
        card_id: CardId,
        tags: Vec<String>,
    },
    SetCardTitle {
        card_id: CardId,
        title: Option<String>,
    },
    SetCardsColor {
        card_ids: Vec<CardId>,
        color: AnnotationColor,
    },
    BatchMoveMindMapNodesLive {
        moves: Vec<(MindMapNodeId, f32, f32)>,
    },
    CommitBatchMindMapNodeMove {
        deltas: Vec<(MindMapNodeId, f32, f32, f32, f32)>,
    },
    BatchRemoveMindMapNodes {
        node_ids: Vec<MindMapNodeId>,
        cascade: bool,
    },
    GroupMindMapNodes {
        node_ids: Vec<MindMapNodeId>,
        group_title: String,
    },
    MergeCards {
        source_node_id: MindMapNodeId,
        target_node_id: MindMapNodeId,
    },
    DetachMindMapNode {
        node_id: MindMapNodeId,
    },
    ExpandMindMapPath {
        node_id: MindMapNodeId,
    },
    LocateAnchorInMindMap {
        anchor_id: AnchorId,
    },
    CreateCardLink {
        source_id: CardId,
        target_id: CardId,
        label: Option<String>,
    },
    RemoveCardLink {
        link_id: LinkId,
    },
    DeleteCardPermanently {
        card_id: CardId,
    },
    RecropRegionAnchor {
        anchor_id: AnchorId,
        doc_id: DocumentId,
        page_idx: u32,
        norm_rect: NormRect,
    },
    RemoveDocument {
        doc_id: DocumentId,
        move_to_trash: bool,
    },
    Undo,
    Redo,
}

/// Active tab inside the right inspector drawer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InspectorTab {
    Documents,
    CardPool,
    #[default]
    Details,
}

/// Filter pill selection inside the inspector Card Pool tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CardPoolFilter {
    #[default]
    All,
    NotOnMindMap,
}

/// One of the 8 interactive resize handles on a focused PDF region anchor box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegionResizeHandle {
    TopLeft,
    Top,
    TopRight,
    Right,
    BottomRight,
    Bottom,
    BottomLeft,
    Left,
}

/// Minimum screen pointer displacement (in logical points) required to commit a dragged region anchor move.
pub const REGION_MOVE_COMMIT_THRESHOLD_PT: f32 = 2.0;

/// Active drag state while resizing a focused PDF region anchor box.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ActiveRegionResize {
    pub anchor_id: AnchorId,
    pub handle: RegionResizeHandle,
    pub preview_rect: NormRect,
}

/// Active drag state while translating a selected PDF region anchor box from inside its body.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ActiveRegionMove {
    pub anchor_id: AnchorId,
    pub orig_rect: NormRect,
    pub preview_rect: NormRect,
    pub pointer_start_screen: egui::Pos2,
    pub pointer_start_norm: egui::Pos2,
    pub drag_exceeded_threshold: bool,
}

/// Active drag state for a mind map node being repositioned on the canvas.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ActiveNodeDrag {
    pub node_id: MindMapNodeId,
    pub start_world: (f32, f32),
    pub current_world: (f32, f32),
}

/// Per-node `(node_id, start_world, current_world)` entry during a batch drag.
pub type BatchDragEntry = (MindMapNodeId, (f32, f32), (f32, f32));

/// Active drag state for multiple selected mind map nodes being moved together.
#[derive(Debug, Clone, PartialEq)]
pub struct ActiveBatchDrag {
    pub anchor_node_id: MindMapNodeId,
    pub entries: Vec<BatchDragEntry>,
}

/// Transient UI-only interaction buffers (never persisted as domain state).
#[derive(Debug, Clone)]
pub struct UiLocalState {
    pub tool_mode: ReaderToolMode,
    pub annotation_color: AnnotationColor,
    pub auto_add_to_mindmap: bool,
    pub region_caption_draft: String,
    pub reader_drag_start: Option<egui::Pos2>,
    pub reader_drag_current: Option<egui::Pos2>,
    pub reader_drag_page_idx: Option<u32>,
    pub pending_reader_selection: Option<PendingReaderSelection>,
    pub pan_offset: egui::Vec2,
    pub canvas_zoom: f32,
    pub active_node_drag: Option<ActiveNodeDrag>,
    pub selected_node_ids: BTreeSet<MindMapNodeId>,
    pub marquee_start: Option<egui::Pos2>,
    pub marquee_current: Option<egui::Pos2>,
    pub active_batch_drag: Option<ActiveBatchDrag>,
    pub merge_target_node_id: Option<MindMapNodeId>,
    pub hoist_root_node_id: Option<MindMapNodeId>,
    pub show_mindmap_links: bool,
    pub show_node_notes: bool,
    pub hidden_note_card_ids: HashSet<CardId>,
    pub active_link_drag: Option<(MindMapNodeId, egui::Pos2)>,
    pub inline_edit_node_id: Option<MindMapNodeId>,
    pub inline_edit_draft: String,
    pub inline_edit_just_opened: bool,
    pub space_pressed_for_tap: bool,
    pub space_dragged: bool,
    pub camera_focus_target: Option<egui::Vec2>,
    pub node_focus_pulse: Option<(MindMapNodeId, f64)>,
    pub mindmap_node_pulse: Option<(MindMapNodeId, Instant)>,
    pub last_handled_focus_node: Option<MindMapNodeId>,
    pub last_handled_sidebar_card_focus: Option<CardId>,
    pub pending_fit_to_view: bool,
    pub last_canvas_rect: Option<egui::Rect>,
    pub hovered_mindmap_node_id: Option<MindMapNodeId>,
    pub reparent_source_node_id: Option<MindMapNodeId>,
    pub inspector_open: bool,
    pub inspector_tab: InspectorTab,
    pub card_pool_filter: CardPoolFilter,
    pub command_palette_open: bool,
    pub command_palette_query: String,
    pub command_palette_selected_idx: usize,
    pub help_overlay_open: bool,
    pub doc_library_open: bool,
    pub pending_delete_doc_id: Option<DocumentId>,
    pub delete_doc_move_to_trash: bool,
    pub pdf_dropdown_was_open: bool,
    pub active_region_resize: Option<ActiveRegionResize>,
    pub active_region_move: Option<ActiveRegionMove>,
    pub region_move_cancelled_until_release: bool,
    pub focus_pulse: Option<AnchorPulse>,
    pub last_seen_focused_anchor: Option<AnchorId>,
    pub toast: ToastState,
    pub last_seen_status: Option<String>,
    pub editing_card_id: Option<CardId>,
    pub note_draft: String,
    pub tags_draft: String,
    pub new_standalone_title: String,
    pub link_target_card_id: Option<CardId>,
    pub link_label_draft: String,
    pub last_requested_render_scale: Option<f32>,
    pub last_reader_pane_width: Option<f32>,
    pub last_reader_resize_time_secs: Option<f64>,
    pub last_synced_visible_pages: Option<SyncedVisiblePagesSignature>,
    pub last_mindmap_size_signature: Vec<(MindMapNodeId, u32, u32)>,
    pub mindmap_size_signature_initialized: bool,
    pub markdown_cache: MarkdownRenderCache,
    pub inspector_note_editing: bool,
    pub inspector_note_just_opened: bool,
    pub inspector_title_editing: bool,
    pub inspector_title_draft: String,
    pub inspector_title_just_opened: bool,
    pub inspector_new_tag_input: String,
    pub active_tag_filter: BTreeSet<String>,
    pub tag_filter_popover_open: bool,
    pub split_ratio: f32,
    pub layout_mode: WorkspaceLayoutMode,
    pub last_split_ratio: f32,
    pub split_anim: Option<SplitAnimation>,
    pub active_focus_pane: WorkspaceFocusPane,
    pub pending_key_prefix: Option<PendingKeyPrefix>,
    pub is_dragging_divider: bool,
    pub divider_last_drag_at: Option<Instant>,
    pub divider_render_pending: bool,
    pub selected_anchor_id: Option<AnchorId>,
    pub reader_pointer_down_pos: Option<egui::Pos2>,
    pub reader_last_viewport_change_at: Option<Instant>,
    pub reader_last_scroll_y: f32,
    pub reader_scroll_direction: ScrollDirection,
    pub reader_hires_dispatched: bool,
    pub mindmap_spatial_grid: gloss_graph::SpatialGrid,
    pub visible_mindmap_card_ids: BTreeSet<CardId>,
}

/// Deduplication signature `(doc_id, first_vis, last_vis, center_page, direction, [(page_idx, quantized_scale)], [(page_idx, x, y, w, h)])` for visible-page sync.
pub type SyncedVisiblePagesSignature = (
    DocumentId,
    u32,
    u32,
    u32,
    ScrollDirection,
    Vec<(u32, u32)>,
    Vec<(u32, i32, i32, i32, i32)>,
);

impl Default for UiLocalState {
    fn default() -> Self {
        Self {
            tool_mode: ReaderToolMode::RegionCrop,
            annotation_color: AnnotationColor::Yellow,
            auto_add_to_mindmap: true,
            region_caption_draft: String::new(),
            reader_drag_start: None,
            reader_drag_current: None,
            reader_drag_page_idx: None,
            pending_reader_selection: None,
            pan_offset: DEFAULT_PAN_OFFSET,
            canvas_zoom: 1.0,
            active_node_drag: None,
            selected_node_ids: BTreeSet::new(),
            marquee_start: None,
            marquee_current: None,
            active_batch_drag: None,
            merge_target_node_id: None,
            hoist_root_node_id: None,
            show_mindmap_links: true,
            show_node_notes: true,
            hidden_note_card_ids: HashSet::new(),
            active_link_drag: None,
            inline_edit_node_id: None,
            inline_edit_draft: String::new(),
            inline_edit_just_opened: false,
            space_pressed_for_tap: false,
            space_dragged: false,
            camera_focus_target: None,
            node_focus_pulse: None,
            mindmap_node_pulse: None,
            last_handled_focus_node: None,
            last_handled_sidebar_card_focus: None,
            pending_fit_to_view: false,
            last_canvas_rect: None,
            hovered_mindmap_node_id: None,
            reparent_source_node_id: None,
            inspector_open: false,
            inspector_tab: InspectorTab::Details,
            card_pool_filter: CardPoolFilter::All,
            command_palette_open: false,
            command_palette_query: String::new(),
            command_palette_selected_idx: 0,
            help_overlay_open: false,
            doc_library_open: false,
            pending_delete_doc_id: None,
            delete_doc_move_to_trash: false,
            pdf_dropdown_was_open: false,
            active_region_resize: None,
            active_region_move: None,
            region_move_cancelled_until_release: false,
            focus_pulse: None,
            last_seen_focused_anchor: None,
            toast: ToastState::new(),
            last_seen_status: None,
            editing_card_id: None,
            note_draft: String::new(),
            tags_draft: String::new(),
            new_standalone_title: String::new(),
            link_target_card_id: None,
            link_label_draft: String::new(),
            last_requested_render_scale: None,
            last_reader_pane_width: None,
            last_reader_resize_time_secs: None,
            last_synced_visible_pages: None,
            last_mindmap_size_signature: Vec::new(),
            mindmap_size_signature_initialized: false,
            markdown_cache: MarkdownRenderCache::new(),
            inspector_note_editing: false,
            inspector_note_just_opened: false,
            inspector_title_editing: false,
            inspector_title_draft: String::new(),
            inspector_title_just_opened: false,
            inspector_new_tag_input: String::new(),
            active_tag_filter: BTreeSet::new(),
            tag_filter_popover_open: false,
            split_ratio: DEFAULT_SPLIT_RATIO,
            layout_mode: WorkspaceLayoutMode::Split,
            last_split_ratio: DEFAULT_SPLIT_RATIO,
            split_anim: None,
            active_focus_pane: WorkspaceFocusPane::Document,
            pending_key_prefix: None,
            is_dragging_divider: false,
            divider_last_drag_at: None,
            divider_render_pending: false,
            selected_anchor_id: None,
            reader_pointer_down_pos: None,
            reader_last_viewport_change_at: None,
            reader_last_scroll_y: 0.0,
            reader_scroll_direction: ScrollDirection::Down,
            reader_hires_dispatched: false,
            mindmap_spatial_grid: gloss_graph::SpatialGrid::default(),
            visible_mindmap_card_ids: BTreeSet::new(),
        }
    }
}

impl UiLocalState {
    /// Creates a fresh [`UiLocalState`] with progressive-disclosure defaults (`inspector_open = false`).
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Resets mind map camera pan and zoom back to defaults.
    pub fn reset_view(&mut self) {
        self.pan_offset = DEFAULT_PAN_OFFSET;
        self.canvas_zoom = 1.0;
    }

    /// Returns the effective left-pane split ratio in `[0.0, 1.0]` at timestamp `now`.
    #[must_use]
    pub fn current_effective_split_ratio(&self, now: Instant) -> f32 {
        if let Some(anim) = self.split_anim {
            let elapsed_ms = now.saturating_duration_since(anim.started_at).as_secs_f32() * 1000.0;
            sample_split_animation(anim.from, anim.to, elapsed_ms, anim.duration_ms as f32).0
        } else {
            match self.layout_mode {
                WorkspaceLayoutMode::Split => clamp_split_ratio(self.split_ratio),
                WorkspaceLayoutMode::DocumentOnly => 1.0,
                WorkspaceLayoutMode::MindMapOnly => 0.0,
            }
        }
    }

    /// Transitions workspace layout mode to `target` with a `220ms` Cubic Ease-Out animation.
    pub fn transition_layout_mode(&mut self, target: WorkspaceLayoutMode, now: Instant) {
        if self.layout_mode == WorkspaceLayoutMode::Split && target != WorkspaceLayoutMode::Split {
            self.last_split_ratio = clamp_split_ratio(self.split_ratio);
        }
        let from = self.current_effective_split_ratio(now);
        let to = match target {
            WorkspaceLayoutMode::DocumentOnly => 1.0,
            WorkspaceLayoutMode::MindMapOnly => 0.0,
            WorkspaceLayoutMode::Split => clamp_split_ratio(self.last_split_ratio),
        };
        self.layout_mode = target;
        match target {
            WorkspaceLayoutMode::DocumentOnly => {
                self.active_focus_pane = WorkspaceFocusPane::Document;
            }
            WorkspaceLayoutMode::MindMapOnly => {
                self.active_focus_pane = WorkspaceFocusPane::MindMap;
            }
            WorkspaceLayoutMode::Split => {}
        }
        self.is_dragging_divider = false;
        self.active_region_move = None;
        self.active_region_resize = None;
        self.region_move_cancelled_until_release = false;
        if (to - from).abs() > 1.0e-4 {
            self.split_anim = Some(SplitAnimation {
                from,
                to,
                started_at: now,
                duration_ms: SPLIT_ANIM_DURATION_MS,
            });
        } else {
            self.split_anim = None;
            if target == WorkspaceLayoutMode::Split {
                self.split_ratio = to;
            }
        }
    }

    /// Starts a 1.2s focus pulse animation whenever `focused_anchor_id` transitions to a new anchor.
    pub fn sync_focus_pulse(&mut self, focused_anchor_id: Option<AnchorId>, now_secs: f64) {
        if focused_anchor_id != self.last_seen_focused_anchor {
            self.last_seen_focused_anchor = focused_anchor_id;
            self.selected_anchor_id = focused_anchor_id;
            self.focus_pulse = focused_anchor_id.map(|anchor_id| AnchorPulse {
                anchor_id,
                started_at_secs: now_secs,
            });
        }
        if let Some(pulse) = self.focus_pulse {
            if anchor_pulse_intensity(Some(pulse), pulse.anchor_id, now_secs) <= 0.0 {
                self.focus_pulse = None;
            }
        }
    }

    /// Synchronizes new controller status messages into the auto-dismissing toast slot.
    pub fn sync_status_toast(
        &mut self,
        status_message: Option<&str>,
        status_undoable: bool,
        now_secs: f64,
    ) {
        match status_message {
            Some(msg) => {
                if self.last_seen_status.as_deref() != Some(msg) {
                    self.last_seen_status = Some(msg.to_owned());
                    let kind = classify_status_kind(msg);
                    self.toast.show(msg, kind, now_secs, status_undoable);
                }
            }
            None => {
                self.last_seen_status = None;
            }
        }
    }

    /// Loads `note_markdown` and `tags` into editor drafts when the selected card changes,
    /// without clobbering unsaved edits while the user remains on the same card.
    pub fn sync_selected_card(
        &mut self,
        snapshot: &WorkspaceSnapshot,
        selected_card_id: Option<CardId>,
    ) {
        if self.editing_card_id == selected_card_id {
            if let Some(card_id) = selected_card_id {
                if !snapshot.cards.contains_key(&card_id) {
                    self.editing_card_id = None;
                    self.note_draft.clear();
                    self.tags_draft.clear();
                    self.link_target_card_id = None;
                    self.inspector_note_editing = false;
                    self.inspector_note_just_opened = false;
                    self.inspector_title_editing = false;
                    self.inspector_title_just_opened = false;
                    self.inspector_title_draft.clear();
                    self.inspector_new_tag_input.clear();
                }
            }
            return;
        }

        self.editing_card_id = selected_card_id;
        self.inspector_note_editing = false;
        self.inspector_note_just_opened = false;
        self.inspector_title_editing = false;
        self.inspector_title_just_opened = false;
        self.inspector_title_draft.clear();
        self.inspector_new_tag_input.clear();
        match selected_card_id.and_then(|id| snapshot.cards.get(&id)) {
            Some(card) => {
                self.note_draft.clone_from(&card.note_markdown);
                self.tags_draft = card.tags.join(", ");
                if self.link_target_card_id == Some(card.id) {
                    self.link_target_card_id = None;
                }
            }
            None => {
                self.note_draft.clear();
                self.tags_draft.clear();
                self.link_target_card_id = None;
            }
        }
    }
}

fn classify_status_kind(msg: &str) -> ToastKind {
    if msg.contains("失败")
        || msg.contains("错误")
        || msg.contains("环路")
        || msg.contains("无法")
        || msg.contains("不存在")
        || msg.contains("缺失")
        || msg.contains("无") && msg.contains("重做")
    {
        ToastKind::Warning
    } else if msg.contains("已") || msg.contains("成功") || msg.contains("完成") {
        ToastKind::Success
    } else {
        ToastKind::Info
    }
}

/// Converts a pointer drag `[drag_start, drag_end]` inside `canvas_rect` into a clamped [`NormRect`].
#[must_use]
pub fn screen_rect_to_norm(
    canvas_rect: egui::Rect,
    drag_start: egui::Pos2,
    drag_end: egui::Pos2,
) -> Option<NormRect> {
    if !canvas_rect.is_finite() || canvas_rect.width() <= 0.0 || canvas_rect.height() <= 0.0 {
        return None;
    }
    if !drag_start.x.is_finite()
        || !drag_start.y.is_finite()
        || !drag_end.x.is_finite()
        || !drag_end.y.is_finite()
    {
        return None;
    }

    let x0 = drag_start
        .x
        .min(drag_end.x)
        .clamp(canvas_rect.min.x, canvas_rect.max.x);
    let x1 = drag_start
        .x
        .max(drag_end.x)
        .clamp(canvas_rect.min.x, canvas_rect.max.x);
    let y0 = drag_start
        .y
        .min(drag_end.y)
        .clamp(canvas_rect.min.y, canvas_rect.max.y);
    let y1 = drag_start
        .y
        .max(drag_end.y)
        .clamp(canvas_rect.min.y, canvas_rect.max.y);

    let nx0 = ((x0 - canvas_rect.min.x) / canvas_rect.width()).clamp(0.0, 1.0);
    let nx1 = ((x1 - canvas_rect.min.x) / canvas_rect.width()).clamp(0.0, 1.0);
    let ny0 = ((y0 - canvas_rect.min.y) / canvas_rect.height()).clamp(0.0, 1.0);
    let ny1 = ((y1 - canvas_rect.min.y) / canvas_rect.height()).clamp(0.0, 1.0);

    let p0 = NormPoint::new(nx0, ny0).ok()?;
    let p1 = NormPoint::new(nx1, ny1).ok()?;
    NormRect::from_corners(p0, p1).ok()
}

/// Projects a normalized `[0, 1]` page rectangle onto screen coordinates within `canvas_rect`.
#[must_use]
pub fn norm_rect_to_screen(canvas_rect: egui::Rect, rect: NormRect) -> egui::Rect {
    let x0 = canvas_rect.min.x + rect.x.clamp(0.0, 1.0) * canvas_rect.width();
    let y0 = canvas_rect.min.y + rect.y.clamp(0.0, 1.0) * canvas_rect.height();
    let x1 = canvas_rect.min.x + (rect.x + rect.width).clamp(0.0, 1.0) * canvas_rect.width();
    let y1 = canvas_rect.min.y + (rect.y + rect.height).clamp(0.0, 1.0) * canvas_rect.height();
    egui::Rect::from_min_max(egui::pos2(x0, y0), egui::pos2(x1, y1))
}

fn sanitize_zoom(zoom: f32) -> f32 {
    if zoom.is_finite() && zoom > 1.0e-4 {
        zoom
    } else {
        1.0
    }
}

/// Converts a mind map world coordinate `(wx, wy)` to screen position within the canvas viewport.
#[must_use]
pub fn world_to_screen(
    viewport_origin: egui::Pos2,
    pan: egui::Vec2,
    zoom: f32,
    wx: f32,
    wy: f32,
) -> egui::Pos2 {
    let z = sanitize_zoom(zoom);
    egui::pos2(
        viewport_origin.x + pan.x + wx * z,
        viewport_origin.y + pan.y + wy * z,
    )
}

/// Converts a screen position inside the mind map viewport into world coordinates `(wx, wy)`.
#[must_use]
pub fn screen_to_world(
    viewport_origin: egui::Pos2,
    pan: egui::Vec2,
    zoom: f32,
    pos: egui::Pos2,
) -> (f32, f32) {
    let z = sanitize_zoom(zoom);
    (
        (pos.x - viewport_origin.x - pan.x) / z,
        (pos.y - viewport_origin.y - pan.y) / z,
    )
}

/// Returns the topmost visible mind map node whose `(x, y) + node_size` box contains `(wx, wy)`.
#[must_use]
pub fn hit_test_node(
    snapshot: &WorkspaceSnapshot,
    visible_ids: &[MindMapNodeId],
    node_size: (f32, f32),
    wx: f32,
    wy: f32,
) -> Option<MindMapNodeId> {
    if !wx.is_finite() || !wy.is_finite() || node_size.0 <= 0.0 || node_size.1 <= 0.0 {
        return None;
    }

    for &node_id in visible_ids.iter().rev() {
        let Some(node) = snapshot.mindmap_nodes.get(&node_id) else {
            continue;
        };
        if wx >= node.x && wx <= node.x + node_size.0 && wy >= node.y && wy <= node.y + node_size.1
        {
            return Some(node_id);
        }
    }
    None
}

/// Computes `(pan_offset, zoom)` that fits all `node_positions` (each of `node_size`) inside
/// `canvas_size` with `padding` margins on each side.
#[must_use]
pub fn compute_fit_to_view_camera(
    canvas_size: egui::Vec2,
    node_positions: &[(f32, f32)],
    node_size: (f32, f32),
    padding: f32,
) -> (egui::Vec2, f32) {
    if node_positions.is_empty()
        || !canvas_size.x.is_finite()
        || !canvas_size.y.is_finite()
        || canvas_size.x <= 1.0
        || canvas_size.y <= 1.0
        || !node_size.0.is_finite()
        || !node_size.1.is_finite()
        || node_size.0 <= 0.0
        || node_size.1 <= 0.0
    {
        return (DEFAULT_PAN_OFFSET, 1.0);
    }

    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for &(x, y) in node_positions {
        if !x.is_finite() || !y.is_finite() {
            continue;
        }
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x + node_size.0);
        max_y = max_y.max(y + node_size.1);
    }

    if !min_x.is_finite() || !min_y.is_finite() {
        return (DEFAULT_PAN_OFFSET, 1.0);
    }

    let safe_pad = if padding.is_finite() && padding >= 0.0 {
        padding
    } else {
        0.0
    };
    let bbox_w = (max_x - min_x).max(1.0);
    let bbox_h = (max_y - min_y).max(1.0);
    let avail_w = (canvas_size.x - 2.0 * safe_pad).max(1.0);
    let avail_h = (canvas_size.y - 2.0 * safe_pad).max(1.0);

    let zoom = (avail_w / bbox_w)
        .min(avail_h / bbox_h)
        .clamp(gloss_graph::INFINITE_CANVAS_MIN_ZOOM, 1.5);
    let bbox_cx = (min_x + max_x) * 0.5;
    let bbox_cy = (min_y + max_y) * 0.5;
    let pan = egui::vec2(
        canvas_size.x * 0.5 - bbox_cx * zoom,
        canvas_size.y * 0.5 - bbox_cy * zoom,
    );
    (pan, zoom)
}

/// Returns all visible mind map node IDs whose screen-space rectangle intersects `marquee_rect`.
#[must_use]
pub fn hit_test_marquee_nodes(
    snapshot: &WorkspaceSnapshot,
    visible_ids: &[MindMapNodeId],
    origin: egui::Pos2,
    pan: egui::Vec2,
    zoom: f32,
    node_size: (f32, f32),
    marquee_rect: egui::Rect,
) -> Vec<MindMapNodeId> {
    if !marquee_rect.is_finite() || node_size.0 <= 0.0 || node_size.1 <= 0.0 {
        return Vec::new();
    }
    let z = sanitize_zoom(zoom);
    let screen_size = egui::vec2(node_size.0 * z, node_size.1 * z);
    let mut hits = Vec::new();
    for &node_id in visible_ids {
        let Some(node) = snapshot.mindmap_nodes.get(&node_id) else {
            continue;
        };
        let min_screen = world_to_screen(origin, pan, z, node.x, node.y);
        let node_rect = egui::Rect::from_min_size(min_screen, screen_size);
        if node_rect.intersects(marquee_rect) {
            hits.push(node_id);
        }
    }
    hits
}

/// Evaluates a cubic Bezier curve `pts = [p0, p1, p2, p3]` at parameter `t` in `[0, 1]`.
#[must_use]
pub fn eval_cubic_bezier(pts: [egui::Pos2; 4], t: f32) -> egui::Pos2 {
    let u = 1.0 - t;
    let tt = t * t;
    let uu = u * u;
    let uuu = uu * u;
    let ttt = tt * t;
    let x = uuu * pts[0].x + 3.0 * uu * t * pts[1].x + 3.0 * u * tt * pts[2].x + ttt * pts[3].x;
    let y = uuu * pts[0].y + 3.0 * uu * t * pts[1].y + 3.0 * u * tt * pts[2].y + ttt * pts[3].y;
    egui::pos2(x, y)
}

fn point_to_segment_dist_sq(p: egui::Pos2, a: egui::Pos2, b: egui::Pos2) -> f32 {
    let ab = b - a;
    let ab_len_sq = ab.length_sq();
    if ab_len_sq <= 1.0e-8 {
        return (p - a).length_sq();
    }
    let t = ((p - a).dot(ab) / ab_len_sq).clamp(0.0, 1.0);
    let proj = a + ab * t;
    (p - proj).length_sq()
}

/// Returns the approximate minimum squared Euclidean distance from `p` to a cubic Bezier curve.
#[must_use]
pub fn point_to_cubic_bezier_dist_sq(p: egui::Pos2, pts: [egui::Pos2; 4]) -> f32 {
    const SEGMENTS: usize = 24;
    if !p.x.is_finite() || !p.y.is_finite() {
        return f32::INFINITY;
    }
    let mut prev = pts[0];
    let mut min_dist_sq = f32::INFINITY;
    for i in 1..=SEGMENTS {
        let t = i as f32 / SEGMENTS as f32;
        let curr = eval_cubic_bezier(pts, t);
        let d2 = point_to_segment_dist_sq(p, prev, curr);
        if d2 < min_dist_sq {
            min_dist_sq = d2;
        }
        prev = curr;
    }
    min_dist_sq
}

/// Collapses whitespace and truncates `text` to at most `max_chars` Unicode scalar values.
#[must_use]
pub fn truncate_preview(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let normalized = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let count = normalized.chars().count();
    if count <= max_chars {
        return normalized;
    }
    if max_chars == 1 {
        return "…".to_owned();
    }
    let mut out: String = normalized.chars().take(max_chars - 1).collect();
    out.push('…');
    out
}

/// Applies an interactive resize handle drag at normalized page position `norm_pos` to `rect`,
/// clamping coordinates within `[0.0, 1.0]` and enforcing a minimum size of `0.02`.
#[must_use]
pub fn apply_region_resize_handle(
    rect: NormRect,
    handle: RegionResizeHandle,
    norm_pos: egui::Pos2,
) -> Option<NormRect> {
    if !norm_pos.x.is_finite() || !norm_pos.y.is_finite() {
        return None;
    }

    let px = norm_pos.x.clamp(0.0, 1.0);
    let py = norm_pos.y.clamp(0.0, 1.0);
    let mut left = rect.x.clamp(0.0, 1.0);
    let mut top = rect.y.clamp(0.0, 1.0);
    let mut right = (rect.x + rect.width).clamp(0.0, 1.0);
    let mut bottom = (rect.y + rect.height).clamp(0.0, 1.0);

    match handle {
        RegionResizeHandle::TopLeft => {
            left = px.min(right - MIN_REGION_NORM_SIZE).max(0.0);
            top = py.min(bottom - MIN_REGION_NORM_SIZE).max(0.0);
        }
        RegionResizeHandle::Top => {
            top = py.min(bottom - MIN_REGION_NORM_SIZE).max(0.0);
        }
        RegionResizeHandle::TopRight => {
            right = px.max(left + MIN_REGION_NORM_SIZE).min(1.0);
            top = py.min(bottom - MIN_REGION_NORM_SIZE).max(0.0);
        }
        RegionResizeHandle::Right => {
            right = px.max(left + MIN_REGION_NORM_SIZE).min(1.0);
        }
        RegionResizeHandle::BottomRight => {
            right = px.max(left + MIN_REGION_NORM_SIZE).min(1.0);
            bottom = py.max(top + MIN_REGION_NORM_SIZE).min(1.0);
        }
        RegionResizeHandle::Bottom => {
            bottom = py.max(top + MIN_REGION_NORM_SIZE).min(1.0);
        }
        RegionResizeHandle::BottomLeft => {
            left = px.min(right - MIN_REGION_NORM_SIZE).max(0.0);
            bottom = py.max(top + MIN_REGION_NORM_SIZE).min(1.0);
        }
        RegionResizeHandle::Left => {
            left = px.min(right - MIN_REGION_NORM_SIZE).max(0.0);
        }
    }

    NormRect::new(left, top, right - left, bottom - top).ok()
}

/// Translates `orig` by `delta_norm` while strictly preserving `(orig.width, orig.height)`
/// and clamping top-left `(x, y)` to `[0.0, 1.0 - width]` × `[0.0, 1.0 - height]`.
#[must_use]
pub fn apply_region_move_delta(orig: NormRect, delta_norm: egui::Vec2) -> NormRect {
    if !delta_norm.x.is_finite() || !delta_norm.y.is_finite() {
        return orig;
    }
    let max_x = (1.0 - orig.width).max(0.0);
    let max_y = (1.0 - orig.height).max(0.0);
    let mut nx = (orig.x + delta_norm.x).clamp(0.0, max_x);
    let mut ny = (orig.y + delta_norm.y).clamp(0.0, max_y);
    // Avoid IEEE-754 1-ULP overshoot (`nx + orig.width > 1.0`) causing `NormRect::new` to shrink width/height.
    while nx > 0.0 && nx + orig.width > 1.0 {
        nx = f32::from_bits(nx.to_bits() - 1);
    }
    while ny > 0.0 && ny + orig.height > 1.0 {
        ny = f32::from_bits(ny.to_bits() - 1);
    }
    NormRect::new(nx, ny, orig.width, orig.height).unwrap_or(orig)
}

/// Computes the proportionally scaled display size (in logical points) for a region screenshot
/// inside a mind map node, capped at `240.0 x 150.0` pt without upscaling beyond native pixels.
#[must_use]
pub fn compute_mindmap_image_size(size_px: [u32; 2]) -> egui::Vec2 {
    let pw = size_px[0].max(1) as f32;
    let ph = size_px[1].max(1) as f32;
    let scale = (MINDMAP_REGION_MAX_WIDTH / pw)
        .min(MINDMAP_REGION_MAX_HEIGHT / ph)
        .min(1.0);
    egui::vec2((pw * scale).max(1.0), (ph * scale).max(1.0))
}

/// Computes the world-space `(width, height)` of a mind map node card, expanding proportionally
/// when a cached region screenshot preview is present while keeping text-only nodes standard.
#[must_use]
pub fn compute_mindmap_node_size(has_region_img: Option<[u32; 2]>) -> (f32, f32) {
    use crate::mindmap_pane::{NODE_HEIGHT, NODE_WIDTH};

    let Some(size_px) = has_region_img else {
        return (NODE_WIDTH, NODE_HEIGHT);
    };
    let img = compute_mindmap_image_size(size_px);
    let header_and_padding = 48.0 + theme::SPACE_SM;
    let width = (img.x + 2.0 * theme::SPACE_SM).max(NODE_WIDTH);
    let height = (img.y + header_and_padding).max(NODE_HEIGHT);
    (width, height)
}

/// Computes the exact world-space `(width, height)` of a mind map node's card body, accounting for
/// optional `custom_title`, scaled region screenshot preview, or wrapped text excerpt lines.
#[must_use]
pub fn compute_mindmap_card_body_size(card: &Card, region_size_px: Option<[u32; 2]>) -> (f32, f32) {
    use crate::mindmap_pane::{NODE_HEIGHT, NODE_WIDTH};

    let has_title = card.custom_title_trimmed().is_some();
    let pad_x = theme::SPACE_SM;
    let pad_y = theme::SPACE_SM;
    let footer_hint_h = theme::FONT_CAPTION * 1.4 + theme::SPACE_SM;

    if let Some(size_px) = region_size_px {
        let img = compute_mindmap_image_size(size_px);
        let title_h = if has_title {
            theme::FONT_BODY * 1.4 + theme::SPACE_SM + theme::SPACE_XS
        } else {
            0.0
        };
        let width = (img.x + 2.0 * pad_x).max(NODE_WIDTH);
        let height = (pad_y * 2.0 + title_h + img.y + footer_hint_h).max(NODE_HEIGHT);
        return (width, height);
    }

    let title_h = if has_title {
        theme::FONT_BODY * 1.4 + theme::SPACE_SM
    } else {
        0.0
    };
    let excerpt = card.excerpt_text.trim();
    let excerpt_h = if excerpt.is_empty() {
        if has_title {
            0.0
        } else {
            theme::FONT_BODY * 1.35
        }
    } else {
        let avail_w = (NODE_WIDTH - 2.0 * pad_x).max(24.0);
        let chars_per_line = (avail_w / (theme::FONT_BODY * 0.9)).max(8.0) as usize;
        let preview = truncate_preview(excerpt, 80);
        let est_lines = preview
            .lines()
            .map(|line| (line.chars().count().max(1)).div_ceil(chars_per_line))
            .sum::<usize>()
            .clamp(1, MINDMAP_EXCERPT_MAX_LINES);
        (est_lines as f32) * (theme::FONT_BODY * 1.35)
    };

    let height = (pad_y * 2.0 + title_h + excerpt_h + footer_hint_h).max(NODE_HEIGHT);
    (NODE_WIDTH, height)
}

/// Computes the extra world-space vertical height occupied below a mind map card by its note box
/// (or collapsed `"▸ 批注"` badge), returning `0.0` when the note is empty or globally hidden.
#[must_use]
pub fn compute_mindmap_note_box_extra_height(
    card: &Card,
    card_width: f32,
    show_node_notes: bool,
    card_note_collapsed: bool,
) -> f32 {
    let note_text = card.note_markdown.trim();
    if note_text.is_empty() || !show_node_notes {
        return 0.0;
    }
    if card_note_collapsed {
        return theme::SPACE_XS + MINDMAP_NOTE_COLLAPSED_BADGE_HEIGHT;
    }
    let note_pad_x = theme::SPACE_SM;
    let note_pad_y = theme::SPACE_XS;
    let avail_text_w = (card_width - note_pad_x * 2.0 - 16.0).max(24.0);
    let content_h = markdown_view::estimate_markdown_note_height(
        note_text,
        avail_text_w,
        theme::FONT_CAPTION,
        MINDMAP_NOTE_MAX_LINES,
    );
    theme::SPACE_XS + content_h + note_pad_y * 2.0
}

/// Computes the total world-space `(width, total_height)` bounding box of a mind map node,
/// combining [`compute_mindmap_card_body_size`] and [`compute_mindmap_note_box_extra_height`].
#[must_use]
pub fn compute_mindmap_node_total_size(
    card: &Card,
    region_size_px: Option<[u32; 2]>,
    show_node_notes: bool,
    card_note_collapsed: bool,
) -> (f32, f32) {
    let (body_w, body_h) = compute_mindmap_card_body_size(card, region_size_px);
    let note_extra_h =
        compute_mindmap_note_box_extra_height(card, body_w, show_node_notes, card_note_collapsed);
    (body_w, body_h + note_extra_h)
}

/// Collects the real world-space `(width, total_height)` bounding box for every node in
/// `vm.snapshot.mindmap_nodes`.
#[must_use]
pub fn collect_mindmap_node_sizes(
    vm: &UiViewModel<'_>,
    local: &UiLocalState,
) -> HashMap<MindMapNodeId, (f32, f32)> {
    use crate::mindmap_pane::{NODE_HEIGHT, NODE_WIDTH};

    let mut sizes = HashMap::with_capacity(vm.snapshot.mindmap_nodes.len());
    for (&node_id, node) in &vm.snapshot.mindmap_nodes {
        let size = match vm.snapshot.cards.get(&node.card_id) {
            Some(card) => {
                let region_size_px = vm
                    .card_region_textures
                    .get(&node.card_id)
                    .map(|t| t.size_px);
                let card_note_collapsed = local.hidden_note_card_ids.contains(&node.card_id);
                compute_mindmap_node_total_size(
                    card,
                    region_size_px,
                    local.show_node_notes,
                    card_note_collapsed,
                )
            }
            None => (NODE_WIDTH, NODE_HEIGHT),
        };
        sizes.insert(node_id, size);
    }
    sizes
}

#[cfg(test)]
mod tests {
    use gloss_core::{Command, MindMapInsertSpec, WorkspaceState};
    use gloss_graph::ForestIndex;

    use super::*;

    #[test]
    fn screen_rect_to_norm_and_norm_rect_to_screen_roundtrip_and_clamp() {
        let canvas = egui::Rect::from_min_size(egui::pos2(100.0, 50.0), egui::vec2(400.0, 600.0));
        let original = NormRect::new(0.25, 0.5, 0.5, 0.25).unwrap();
        let screen = norm_rect_to_screen(canvas, original);
        assert!((screen.min.x - 200.0).abs() < 1e-4);
        assert!((screen.min.y - 350.0).abs() < 1e-4);
        assert!((screen.max.x - 400.0).abs() < 1e-4);
        assert!((screen.max.y - 500.0).abs() < 1e-4);

        let roundtrip = screen_rect_to_norm(canvas, screen.max, screen.min).unwrap();
        assert!((roundtrip.x - original.x).abs() < 1e-5);
        assert!((roundtrip.y - original.y).abs() < 1e-5);
        assert!((roundtrip.width - original.width).abs() < 1e-5);
        assert!((roundtrip.height - original.height).abs() < 1e-5);

        let clamped =
            screen_rect_to_norm(canvas, egui::pos2(50.0, 10.0), egui::pos2(300.0, 350.0)).unwrap();
        assert_eq!(clamped.x, 0.0);
        assert_eq!(clamped.y, 0.0);
        assert!((clamped.width - 0.5).abs() < 1e-5);
        assert!((clamped.height - 0.5).abs() < 1e-5);

        assert!(
            screen_rect_to_norm(canvas, egui::pos2(150.0, 150.0), egui::pos2(150.0, 200.0))
                .is_none()
        );
        assert!(
            screen_rect_to_norm(canvas, egui::pos2(10.0, 10.0), egui::pos2(20.0, 200.0)).is_none()
        );
    }

    #[test]
    fn world_screen_roundtrip_and_hit_test_node_accuracy() {
        let origin = egui::pos2(260.0, 48.0);
        let pan = egui::vec2(35.0, -20.0);
        let zoom = 1.75;

        let screen = world_to_screen(origin, pan, zoom, 120.0, -40.0);
        let (wx, wy) = screen_to_world(origin, pan, zoom, screen);
        assert!((wx - 120.0).abs() < 1e-4);
        assert!((wy - (-40.0)).abs() < 1e-4);

        let mut state = WorkspaceState::new();
        let mut forest = ForestIndex::new();
        let ev1 = state
            .apply(Command::CreateStandaloneCard {
                title_or_excerpt: "节点一".to_owned(),
                note_markdown: String::new(),
                tags: Vec::new(),
                mindmap: Some(MindMapInsertSpec {
                    parent_id: None,
                    x: 10.0,
                    y: 20.0,
                }),
                now_ms: 1,
            })
            .unwrap();
        for ev in &ev1 {
            forest.apply_event(ev, state.snapshot());
        }
        let n1 = forest.roots()[0];

        let ev2 = state
            .apply(Command::CreateStandaloneCard {
                title_or_excerpt: "上层节点".to_owned(),
                note_markdown: String::new(),
                tags: Vec::new(),
                mindmap: Some(MindMapInsertSpec {
                    parent_id: None,
                    x: 100.0,
                    y: 40.0,
                }),
                now_ms: 2,
            })
            .unwrap();
        for ev in &ev2 {
            forest.apply_event(ev, state.snapshot());
        }

        let visible = forest.visible_node_ids(state.snapshot());
        let node_size = (220.0, 72.0);
        assert_eq!(
            hit_test_node(state.snapshot(), &visible, node_size, 15.0, 25.0),
            Some(n1)
        );
        let top_node = *visible.last().unwrap();
        assert_eq!(
            hit_test_node(state.snapshot(), &visible, node_size, 110.0, 50.0),
            Some(top_node)
        );
        assert_eq!(
            hit_test_node(state.snapshot(), &visible, node_size, -50.0, -50.0),
            None
        );
    }

    #[test]
    fn sync_selected_card_loads_on_switch_and_preserves_unsaved_edits() {
        let mut state = WorkspaceState::new();
        let ev_a = state
            .apply(Command::CreateStandaloneCard {
                title_or_excerpt: "卡片甲".to_owned(),
                note_markdown: "批注甲".to_owned(),
                tags: vec!["Rust".to_owned(), "精读".to_owned()],
                mindmap: None,
                now_ms: 1,
            })
            .unwrap();
        let card_a = match &ev_a[0] {
            gloss_core::DomainEvent::CardCreated(c) => c.id,
            _ => unreachable!(),
        };
        let ev_b = state
            .apply(Command::CreateStandaloneCard {
                title_or_excerpt: "卡片乙".to_owned(),
                note_markdown: "批注乙".to_owned(),
                tags: vec!["导图".to_owned()],
                mindmap: None,
                now_ms: 2,
            })
            .unwrap();
        let card_b = match &ev_b[0] {
            gloss_core::DomainEvent::CardCreated(c) => c.id,
            _ => unreachable!(),
        };

        let mut local = UiLocalState::new();
        assert!(!local.inspector_open);

        local.sync_selected_card(state.snapshot(), Some(card_a));
        assert_eq!(local.note_draft, "批注甲");
        assert_eq!(local.tags_draft, "Rust, 精读");

        local.note_draft = "未保存的中文修改".to_owned();
        local.sync_selected_card(state.snapshot(), Some(card_a));
        assert_eq!(local.note_draft, "未保存的中文修改");

        local.sync_selected_card(state.snapshot(), Some(card_b));
        assert_eq!(local.note_draft, "批注乙");
        assert_eq!(local.tags_draft, "导图");

        local.sync_selected_card(state.snapshot(), None);
        assert!(local.note_draft.is_empty());
        assert!(local.tags_draft.is_empty());
    }

    #[test]
    fn anchor_pulse_intensity_animates_over_1200ms_and_decays_to_zero() {
        let aid = AnchorId::new();
        let pulse = Some(AnchorPulse {
            anchor_id: aid,
            started_at_secs: 5.0,
        });
        assert!(anchor_pulse_intensity(pulse, aid, 5.0) > 0.5);
        assert!(anchor_pulse_intensity(pulse, aid, 5.6) > 0.1);
        assert_eq!(anchor_pulse_intensity(pulse, aid, 6.2), 0.0);
        assert_eq!(anchor_pulse_intensity(pulse, AnchorId::new(), 5.2), 0.0);
    }

    #[test]
    fn truncate_preview_handles_cjk_and_whitespace() {
        assert_eq!(truncate_preview("  hello \n world  ", 20), "hello world");
        assert_eq!(truncate_preview("中文测试文本截断", 4), "中文测…");
        assert_eq!(truncate_preview("abc", 0), "");
        assert_eq!(truncate_preview("abc", 1), "…");
    }

    #[test]
    fn fit_to_width_layout_respects_24pt_margins_aspect_ratio_and_hidpi_scale() {
        let layout = compute_reader_page_layout(648.0, [612.0, 792.0], true, 1.0, 2.0);
        assert!((layout.logical_size.x - 600.0).abs() < 1e-4);
        let expected_h = 600.0 * (792.0 / 612.0);
        assert!((layout.logical_size.y - expected_h).abs() < 1e-3);
        let expected_scale = (600.0 / 612.0) * 2.0;
        assert!((layout.render_scale - expected_scale).abs() < 1e-4);

        // Manual absolute scale mode ignores pane width
        let manual = compute_reader_page_layout(648.0, [612.0, 792.0], false, 1.5, 2.0);
        assert!((manual.logical_size.x - 918.0).abs() < 1e-4);
        assert!((manual.logical_size.y - 1188.0).abs() < 1e-3);
        assert!((manual.render_scale - 3.0).abs() < 1e-4);

        // Narrow pane clamps to MIN_READER_PAGE_WIDTH_PT and invalid metrics fall back to A4
        let fallback = compute_reader_page_layout(100.0, [f32::NAN, 0.0], true, f32::NAN, -1.0);
        assert!((fallback.logical_size.x - MIN_READER_PAGE_WIDTH_PT).abs() < 1e-4);
        let expected_a4_h =
            MIN_READER_PAGE_WIDTH_PT * (DEFAULT_PAGE_SIZE_PT[1] / DEFAULT_PAGE_SIZE_PT[0]);
        assert!((fallback.logical_size.y - expected_a4_h).abs() < 1e-3);
    }

    #[test]
    fn divider_resize_updates_layout_and_requests_new_render_scale() {
        use gloss_core::{DocumentFingerprint, DomainEvent};
        use gloss_graph::LinkIndex;

        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::empty());

        let mut state = WorkspaceState::new();
        let doc_ev = state
            .apply(Command::RegisterDocument {
                doc_id: None,
                title: "适宽测试文档".to_owned(),
                file_path: "/tmp/fit.pdf".to_owned(),
                relative_path: Some("fit.pdf".to_owned()),
                format: gloss_core::DocumentFormat::Pdf,
                page_count: 3,
                fingerprint: DocumentFingerprint {
                    file_size: 256,
                    head_tail_blake3: "fit_hash".to_owned(),
                },
                now_ms: 1,
            })
            .unwrap();
        let doc_id = match &doc_ev[0] {
            DomainEvent::DocumentRegistered(d) => d.id,
            _ => unreachable!(),
        };

        let forest = ForestIndex::new();
        let links = LinkIndex::new();
        let empty_region_tex = HashMap::new();
        let empty_doc_exists = HashMap::new();
        let empty_page_tex = HashMap::new();
        let page_sizes = [[612.0, 792.0]; 3];
        let vm = UiViewModel {
            snapshot: state.snapshot(),
            forest: &forest,
            link_index: &links,
            active_doc_id: Some(doc_id),
            open_doc_tabs: &[doc_id],
            active_page_idx: 0,
            active_page_size_pt: Some([612.0, 792.0]),
            active_doc_page_sizes_pt: &page_sizes,
            fit_to_width: true,
            zoom: 1.0,
            active_page_texture: None,
            active_page_textures: &empty_page_tex,
            active_page_errors: None,
            region_preview: None,
            card_region_textures: &empty_region_tex,
            doc_path_exists: &empty_doc_exists,
            vault_dir_name: Some("论文库"),
            vault_dir_path: Some("/tmp/论文库"),
            scroll_to_target: None,
            focused_anchor_id: None,
            selected_card_id: None,
            selected_node_id: None,
            focus_mindmap_node_request: None,
            focus_sidebar_card_request: None,
            can_undo: false,
            can_redo: false,
            backend_status: "hayro",
            status_message: None,
            status_undoable: false,
        };

        let mut local = UiLocalState::new();
        let run_pane = |width: f32, time_secs: f64, local: &mut UiLocalState| -> Vec<UiIntent> {
            let mut intents = Vec::new();
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    egui::vec2(width, 800.0),
                )),
                time: Some(time_secs),
                ..Default::default()
            };
            let out = ctx.run_ui(input, |ui| {
                crate::reader_pane::render_reader_pane(ui, &vm, local, &mut intents);
            });
            out.drop_without_applying_deltas();
            intents
        };

        // Initial render at pane width 548.0 -> logical width 500.0 -> immediate SyncVisiblePages
        let first_intents = run_pane(548.0, 1.0, &mut local);
        let first_scale = first_intents
            .iter()
            .find_map(|intent| match intent {
                UiIntent::SyncVisiblePages { render_pages, .. } => {
                    render_pages.first().map(|&(_, s)| s)
                }
                _ => None,
            })
            .expect("initial render must emit SyncVisiblePages with crisp render scale");
        let expected_first = compute_reader_page_layout(548.0, [612.0, 792.0], true, 1.0, 1.0);
        assert!((first_scale - expected_first.render_scale).abs() < 1e-4);

        // Resize divider to 748.0: during active drag (<80ms), debounce suppresses immediate spam
        let during_drag_intents = run_pane(748.0, 1.02, &mut local);
        assert!(
            !during_drag_intents
                .iter()
                .any(|i| matches!(i, UiIntent::SyncVisiblePages { .. })),
            "active divider drag should debounce render requests"
        );

        // After quiet window (>80ms), emits SyncVisiblePages with higher scale for 748.0 width
        let settled_intents = run_pane(748.0, 1.15, &mut local);
        let second_scale = settled_intents
            .iter()
            .find_map(|intent| match intent {
                UiIntent::SyncVisiblePages { render_pages, .. } => {
                    render_pages.first().map(|&(_, s)| s)
                }
                _ => None,
            })
            .expect("settled divider resize must emit updated SyncVisiblePages");
        let expected_second = compute_reader_page_layout(748.0, [612.0, 792.0], true, 1.0, 1.0);
        assert!((second_scale - expected_second.render_scale).abs() < 1e-4);
        assert!(second_scale > first_scale);
    }

    #[test]
    fn compute_fit_to_view_camera_fits_bounds_and_handles_empty() {
        let (empty_pan, empty_zoom) =
            compute_fit_to_view_camera(egui::vec2(800.0, 600.0), &[], (220.0, 72.0), 32.0);
        assert_eq!(empty_pan, DEFAULT_PAN_OFFSET);
        assert_eq!(empty_zoom, 1.0);

        let positions = [(0.0, 0.0), (1000.0, 400.0)];
        let (pan, zoom) =
            compute_fit_to_view_camera(egui::vec2(800.0, 600.0), &positions, (220.0, 72.0), 40.0);
        // Bounding box width = 1220, avail_w = 720 -> zoom ~ 720 / 1220 = 0.59016
        assert!((zoom - (720.0 / 1220.0)).abs() < 1e-3);
        let top_left = world_to_screen(egui::pos2(0.0, 0.0), pan, zoom, 0.0, 0.0);
        let bottom_right = world_to_screen(egui::pos2(0.0, 0.0), pan, zoom, 1220.0, 472.0);
        assert!(top_left.x >= 39.5);
        assert!(bottom_right.x <= 760.5);
        assert!(top_left.y >= 39.5);
        assert!(bottom_right.y <= 560.5);
    }

    #[test]
    fn hit_test_marquee_nodes_selects_intersecting_visible_nodes() {
        let mut state = WorkspaceState::new();
        let mut forest = ForestIndex::new();
        let mut add_node = |title: &str, x: f32, y: f32, now_ms: i64| -> MindMapNodeId {
            let ev = state
                .apply(Command::CreateStandaloneCard {
                    title_or_excerpt: title.to_owned(),
                    note_markdown: String::new(),
                    tags: Vec::new(),
                    mindmap: Some(MindMapInsertSpec {
                        parent_id: None,
                        x,
                        y,
                    }),
                    now_ms,
                })
                .unwrap();
            for e in &ev {
                forest.apply_event(e, state.snapshot());
            }
            match &ev[1] {
                gloss_core::DomainEvent::MindMapNodeCreated(n) => n.id,
                _ => unreachable!(),
            }
        };

        let n1 = add_node("甲", 0.0, 0.0, 1);
        let n2 = add_node("乙", 260.0, 100.0, 2);
        let n3 = add_node("丙", 900.0, 600.0, 3);

        let visible = forest.visible_node_ids(state.snapshot());
        let marquee = egui::Rect::from_min_max(egui::pos2(50.0, 20.0), egui::pos2(360.0, 200.0));
        let hits = hit_test_marquee_nodes(
            state.snapshot(),
            &visible,
            egui::pos2(0.0, 0.0),
            egui::vec2(0.0, 0.0),
            1.0,
            (220.0, 72.0),
            marquee,
        );
        assert!(hits.contains(&n1));
        assert!(hits.contains(&n2));
        assert!(!hits.contains(&n3));
    }

    #[test]
    fn point_to_cubic_bezier_dist_sq_measures_curve_hit_accurately() {
        let pts = [
            egui::pos2(0.0, 0.0),
            egui::pos2(100.0, 100.0),
            egui::pos2(200.0, 100.0),
            egui::pos2(300.0, 0.0),
        ];
        let mid = eval_cubic_bezier(pts, 0.5);
        assert!(point_to_cubic_bezier_dist_sq(mid, pts) < 1.0);
        let near = egui::pos2(mid.x, mid.y + 4.0);
        assert!(point_to_cubic_bezier_dist_sq(near, pts) <= 17.0);
        let far = egui::pos2(mid.x, mid.y + 100.0);
        assert!(point_to_cubic_bezier_dist_sq(far, pts) > 9000.0);
    }

    #[test]
    fn clamp_to_viewport_keeps_rects_inside_safe_margin_on_all_edges_and_oversized_rects() {
        let viewport = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 600.0));
        let margin = VIEWPORT_CLAMP_MARGIN;

        // Top-left overflow
        let tl = clamp_to_viewport(
            egui::Rect::from_min_size(egui::pos2(-50.0, -30.0), egui::vec2(120.0, 40.0)),
            viewport,
            margin,
        );
        assert_eq!(tl.min, egui::pos2(12.0, 12.0));
        assert_eq!(tl.size(), egui::vec2(120.0, 40.0));

        // Bottom-right overflow
        let br = clamp_to_viewport(
            egui::Rect::from_min_size(egui::pos2(750.0, 580.0), egui::vec2(120.0, 40.0)),
            viewport,
            margin,
        );
        assert_eq!(br.max, egui::pos2(788.0, 588.0));
        assert_eq!(br.min, egui::pos2(668.0, 548.0));

        // Oversized rect clamped to safe viewport dimensions
        let huge = clamp_to_viewport(
            egui::Rect::from_min_size(egui::pos2(100.0, 100.0), egui::vec2(1200.0, 900.0)),
            viewport,
            margin,
        );
        assert_eq!(huge.min, egui::pos2(12.0, 12.0));
        assert_eq!(huge.size(), egui::vec2(776.0, 576.0));

        // Tiny viewport falls back to viewport when shrink collapses
        let tiny = egui::Rect::from_min_size(egui::pos2(10.0, 10.0), egui::vec2(16.0, 16.0));
        let clamped_tiny = clamp_to_viewport(
            egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(100.0, 100.0)),
            tiny,
            margin,
        );
        assert_eq!(clamped_tiny, tiny);
    }

    #[test]
    fn region_resize_handles_update_norm_rect_within_bounds() {
        let base = NormRect::new(0.2, 0.3, 0.4, 0.3).unwrap();

        let tl =
            apply_region_resize_handle(base, RegionResizeHandle::TopLeft, egui::pos2(-0.5, 0.1))
                .unwrap();
        assert_eq!(tl.x, 0.0);
        assert!((tl.y - 0.1).abs() < 1e-5);
        assert!((tl.x + tl.width - 0.6).abs() < 1e-5);
        assert!((tl.y + tl.height - 0.6).abs() < 1e-5);

        let br =
            apply_region_resize_handle(base, RegionResizeHandle::BottomRight, egui::pos2(1.5, 1.2))
                .unwrap();
        assert!((br.x - 0.2).abs() < 1e-5);
        assert!((br.y - 0.3).abs() < 1e-5);
        assert!((br.x + br.width - 1.0).abs() < 1e-5);
        assert!((br.y + br.height - 1.0).abs() < 1e-5);

        // Pulling left past right enforces MIN_REGION_NORM_SIZE (0.02)
        let pinched =
            apply_region_resize_handle(base, RegionResizeHandle::Left, egui::pos2(0.9, 0.4))
                .unwrap();
        assert!((pinched.width - MIN_REGION_NORM_SIZE).abs() < 1e-5);
        assert!((pinched.x + pinched.width - 0.6).abs() < 1e-5);

        // Pulling bottom above top enforces MIN_REGION_NORM_SIZE
        let pinched_v =
            apply_region_resize_handle(base, RegionResizeHandle::Bottom, egui::pos2(0.4, 0.0))
                .unwrap();
        assert!((pinched_v.height - MIN_REGION_NORM_SIZE).abs() < 1e-5);
        assert!((pinched_v.y - 0.3).abs() < 1e-5);
    }

    #[test]
    fn apply_region_move_delta_preserves_size_and_clamps_to_bounds() {
        let base = NormRect::new(0.25, 0.30, 0.30, 0.15).unwrap();

        // 1. Normal translation inside bounds
        let normal = apply_region_move_delta(base, egui::vec2(0.10, -0.05));
        assert_eq!(normal.width, base.width);
        assert_eq!(normal.height, base.height);
        assert!((normal.x - 0.35).abs() < 1e-6);
        assert!((normal.y - 0.25).abs() < 1e-6);

        // 2. Extreme clamping at all 4 edges across tricky f32 widths/heights
        let sizes = [0.3_f32, 0.1_f32, 0.15_f32, 0.333_333_34_f32, 1.0_f32];
        for &w in &sizes {
            for &h in &sizes {
                let start_x = ((1.0 - w) * 0.5).max(0.0);
                let start_y = ((1.0 - h) * 0.5).max(0.0);
                let orig = NormRect::new(start_x, start_y, w, h).unwrap();

                for delta in [
                    egui::vec2(-5.0, 0.0),
                    egui::vec2(0.0, -5.0),
                    egui::vec2(5.0, 0.0),
                    egui::vec2(0.0, 5.0),
                    egui::vec2(-5.0, -5.0),
                    egui::vec2(5.0, 5.0),
                ] {
                    let moved = apply_region_move_delta(orig, delta);
                    assert_eq!(
                        moved.width, orig.width,
                        "width must be preserved bit-for-bit for w={w}, h={h}, delta={delta:?}"
                    );
                    assert_eq!(
                        moved.height, orig.height,
                        "height must be preserved bit-for-bit for w={w}, h={h}, delta={delta:?}"
                    );
                    assert!(moved.x >= 0.0);
                    assert!(moved.y >= 0.0);
                    assert!(moved.x + moved.width <= 1.0);
                    assert!(moved.y + moved.height <= 1.0);
                }
            }
        }

        // 3. Non-finite deltas return orig unchanged
        for bad_delta in [
            egui::vec2(f32::NAN, 0.1),
            egui::vec2(0.1, f32::NAN),
            egui::vec2(f32::INFINITY, 0.0),
            egui::vec2(0.0, f32::NEG_INFINITY),
        ] {
            assert_eq!(apply_region_move_delta(base, bad_delta), base);
        }
    }

    #[test]
    fn continuous_doc_layout_and_visible_page_window_accuracy() {
        // 3 pages with varying aspect ratios: portrait A4, landscape slide, tall poster
        let sizes = [[600.0, 800.0], [800.0, 400.0], [500.0, 1000.0]];
        // pane_width = 648.0 -> available_w = 600.0 in fit_to_width mode
        let layout = compute_continuous_doc_layout(648.0, &sizes, true, 1.0, 2.0);
        assert_eq!(layout.pages.len(), 3);
        assert!((layout.max_width - 600.0).abs() < 1e-3);

        // Page 0: top = 16, size = (600, 800), bottom = 816
        assert_eq!(layout.pages[0].page_idx, 0);
        assert!((layout.pages[0].top_y - PAGE_VERTICAL_GAP_PT).abs() < 1e-3);
        assert!((layout.pages[0].size.x - 600.0).abs() < 1e-3);
        assert!((layout.pages[0].size.y - 800.0).abs() < 1e-3);

        // Page 1: top = 816 + 16 = 832, size = (600, 300), bottom = 1132
        assert_eq!(layout.pages[1].page_idx, 1);
        assert!((layout.pages[1].top_y - 832.0).abs() < 1e-3);
        assert!((layout.pages[1].size.y - 300.0).abs() < 1e-3);

        // Page 2: top = 1132 + 16 = 1148, size = (600, 1200), bottom = 2348
        assert_eq!(layout.pages[2].page_idx, 2);
        assert!((layout.pages[2].top_y - 1148.0).abs() < 1e-3);
        assert!((layout.pages[2].size.y - 1200.0).abs() < 1e-3);

        // Total height = last_bottom + READER_BOTTOM_PADDING_PT = 2348 + 72 = 2420
        assert!((layout.total_height - (2348.0 + READER_BOTTOM_PADDING_PT)).abs() < 1e-3);

        // Viewport [0, 700]: only page 0 visible, center at 350 -> page 0
        assert_eq!(compute_visible_page_window(&layout, 0.0, 700.0), (0, 0, 0));

        // Viewport [600, 1200]: intersects pages 0, 1, 2; center at 900 -> inside page 1 [832, 1132]
        assert_eq!(
            compute_visible_page_window(&layout, 600.0, 600.0),
            (0, 2, 1)
        );

        // Viewport [1400, 2100]: only page 2 visible, center at 1750 -> page 2
        assert_eq!(
            compute_visible_page_window(&layout, 1400.0, 700.0),
            (2, 2, 2)
        );

        // Empty layout returns (0, 0, 0)
        let empty = compute_continuous_doc_layout(648.0, &[], true, 1.0, 1.0);
        assert_eq!(compute_visible_page_window(&empty, 0.0, 600.0), (0, 0, 0));
    }

    #[test]
    fn compute_mindmap_node_size_respects_240pt_max_width_and_aspect_ratio() {
        use crate::mindmap_pane::{NODE_HEIGHT, NODE_WIDTH};

        assert_eq!(compute_mindmap_node_size(None), (NODE_WIDTH, NODE_HEIGHT));

        // Wide 480x240 image -> scaled to 240x120
        let img_wide = compute_mindmap_image_size([480, 240]);
        assert!((img_wide.x - 240.0).abs() < 1e-4);
        assert!((img_wide.y - 120.0).abs() < 1e-4);
        let (nw, nh) = compute_mindmap_node_size(Some([480, 240]));
        assert!((nw - (240.0 + 2.0 * theme::SPACE_SM)).abs() < 1e-4);
        assert!(nh > 120.0);

        // Tall 200x600 image -> capped at max height 150 -> 50x150
        let img_tall = compute_mindmap_image_size([200, 600]);
        assert!((img_tall.x - 50.0).abs() < 1e-4);
        assert!((img_tall.y - 150.0).abs() < 1e-4);
        let (nw_tall, nh_tall) = compute_mindmap_node_size(Some([200, 600]));
        assert_eq!(nw_tall, NODE_WIDTH);
        assert!(nh_tall > 150.0);
    }

    #[test]
    fn compute_mindmap_node_total_size_accounts_for_title_screenshot_text_wrap_and_note_states() {
        use crate::mindmap_pane::{NODE_HEIGHT, NODE_WIDTH};
        use gloss_core::Card;

        let make_card = |title: Option<&str>, excerpt: &str, note: &str| Card {
            id: CardId::new(),
            seq_no: 1,
            custom_title: title.map(str::to_owned),
            anchor_id: None,
            extra_anchor_ids: Vec::new(),
            color: None,
            excerpt_text: excerpt.to_owned(),
            note_markdown: note.to_owned(),
            tags: Vec::new(),
            created_at_ms: 1,
            updated_at_ms: 1,
        };

        // 1. Short text card without title stays at NODE_WIDTH x NODE_HEIGHT
        let short_no_title = make_card(None, "简短摘录", "");
        assert_eq!(
            compute_mindmap_card_body_size(&short_no_title, None),
            (NODE_WIDTH, NODE_HEIGHT)
        );

        // 2. Multi-line wrapped text excerpt expands card body beyond NODE_HEIGHT
        let long_excerpt = "分布式一致性算法在网络分区发生时需要在可用性与强一致性之间进行权衡并保持状态机复制日志的安全持久化";
        let long_no_title = make_card(None, long_excerpt, "");
        let long_with_title = make_card(Some("共识算法"), long_excerpt, "");
        let (w_long_no, h_long_no) = compute_mindmap_card_body_size(&long_no_title, None);
        let (w_long_yes, h_long_yes) = compute_mindmap_card_body_size(&long_with_title, None);
        assert_eq!(w_long_no, NODE_WIDTH);
        assert_eq!(w_long_yes, NODE_WIDTH);
        assert!(
            h_long_no > NODE_HEIGHT,
            "wrapped multi-line excerpt must expand height above NODE_HEIGHT, got {h_long_no}"
        );
        assert!(
            h_long_yes > h_long_no,
            "custom_title: Some must add title row height over custom_title: None"
        );

        // 3. Screenshot cards: wide (480x240) and tall (200x600) with None vs Some title
        let img_no_title = make_card(None, "", "");
        let img_with_title = make_card(Some("架构图"), "", "");
        let (w_wide, h_wide_no) = compute_mindmap_card_body_size(&img_no_title, Some([480, 240]));
        let (_, h_wide_yes) = compute_mindmap_card_body_size(&img_with_title, Some([480, 240]));
        assert!((w_wide - (240.0 + 2.0 * theme::SPACE_SM)).abs() < 1e-4);
        assert!(h_wide_no > 120.0);
        assert!(h_wide_yes > h_wide_no);

        let (w_tall, h_tall_no) = compute_mindmap_card_body_size(&img_no_title, Some([200, 600]));
        assert_eq!(w_tall, NODE_WIDTH);
        assert!(
            h_tall_no > h_wide_no,
            "tall screenshot (150pt) must be taller than wide screenshot (120pt)"
        );

        // 4. Note box states: globally hidden (0) < per-card collapsed < expanded multi-line
        let noted_card = make_card(
            None,
            "核心概念",
            "第一行详细批注内容\n第二行补充说明\n第三行总结要点",
        );
        let (_, body_h) = compute_mindmap_card_body_size(&noted_card, None);
        let (_, h_hidden) = compute_mindmap_node_total_size(&noted_card, None, false, false);
        let (_, h_collapsed) = compute_mindmap_node_total_size(&noted_card, None, true, true);
        let (_, h_expanded) = compute_mindmap_node_total_size(&noted_card, None, true, false);

        assert!((h_hidden - body_h).abs() < 1e-4);
        assert!(
            h_collapsed > h_hidden,
            "per-card collapsed badge must add positive height over globally hidden notes"
        );
        assert!(
            h_expanded > h_collapsed,
            "expanded multi-line note box must be taller than collapsed badge"
        );
    }

    #[test]
    fn build_direction_prefetch_plan_down_and_up_asymmetric_windows_and_priorities() {
        assert_eq!(
            build_direction_prefetch_plan(0, 0, 0, ScrollDirection::Down, &[], false),
            (0, 0, Vec::new())
        );

        let scales: Vec<f32> = (0..15).map(|i| 1.0 + i as f32 * 0.1).collect();

        // Downward scroll: [-1, +5] around [5, 6] -> window [4, 11]
        let (min_d, max_d, plan_down_p1) =
            build_direction_prefetch_plan(5, 6, 20, ScrollDirection::Down, &scales, false);
        assert_eq!((min_d, max_d), (4, 11));
        assert_eq!(
            plan_down_p1
                .iter()
                .map(|i| (i.page_idx, i.priority, i.want_hires))
                .collect::<Vec<_>>(),
            vec![
                (5, ReaderRenderPriority::P0Visible, false),
                (6, ReaderRenderPriority::P0Visible, false),
                (7, ReaderRenderPriority::P1NearPrefetch, true),
                (8, ReaderRenderPriority::P1NearPrefetch, true),
                (4, ReaderRenderPriority::P2FarPrefetch, false),
                (9, ReaderRenderPriority::P2FarPrefetch, false),
                (10, ReaderRenderPriority::P2FarPrefetch, false),
                (11, ReaderRenderPriority::P2FarPrefetch, false),
            ]
        );
        // Scale falls back safely to 1.0 when `page_scales` is shorter than `page_count` (page 11 vs 15? no, test 16..19 too)
        let (_min_tail, _max_tail, plan_tail) =
            build_direction_prefetch_plan(14, 14, 18, ScrollDirection::Down, &scales, true);
        let p14 = plan_tail.iter().find(|i| i.page_idx == 14).unwrap();
        let p16 = plan_tail.iter().find(|i| i.page_idx == 16).unwrap();
        assert!((p14.scale - (1.0 + 14.0 * 0.1)).abs() < 1e-5);
        assert!(p14.want_hires);
        assert_eq!(p16.scale, 1.0);
        assert_eq!(p16.priority, ReaderRenderPriority::P1NearPrefetch);
        assert!(p16.want_hires);

        // Downward Pass 2 with visible_hires_ready = true promotes P0Visible want_hires to true
        let (_, _, plan_down_p2) =
            build_direction_prefetch_plan(5, 6, 20, ScrollDirection::Down, &scales, true);
        assert!(plan_down_p2
            .iter()
            .filter(|i| i.priority == ReaderRenderPriority::P0Visible)
            .all(|i| i.want_hires));
        assert!(plan_down_p2
            .iter()
            .filter(|i| i.priority == ReaderRenderPriority::P2FarPrefetch)
            .all(|i| !i.want_hires));

        // Upward scroll: [-5, +1] around [6, 7] -> window [1, 8]
        let (min_u, max_u, plan_up) =
            build_direction_prefetch_plan(6, 7, 20, ScrollDirection::Up, &scales, false);
        assert_eq!((min_u, max_u), (1, 8));
        assert_eq!(
            plan_up
                .iter()
                .map(|i| (i.page_idx, i.priority, i.want_hires))
                .collect::<Vec<_>>(),
            vec![
                (6, ReaderRenderPriority::P0Visible, false),
                (7, ReaderRenderPriority::P0Visible, false),
                (5, ReaderRenderPriority::P1NearPrefetch, true),
                (4, ReaderRenderPriority::P1NearPrefetch, true),
                (8, ReaderRenderPriority::P2FarPrefetch, false),
                (3, ReaderRenderPriority::P2FarPrefetch, false),
                (2, ReaderRenderPriority::P2FarPrefetch, false),
                (1, ReaderRenderPriority::P2FarPrefetch, false),
            ]
        );

        // Clamping against page_count - 1
        let (min_c, max_c, plan_clamped) =
            build_direction_prefetch_plan(10, 12, 4, ScrollDirection::Up, &scales, true);
        assert_eq!((min_c, max_c), (0, 3));
        assert_eq!(
            plan_clamped
                .iter()
                .map(|i| (i.page_idx, i.priority, i.want_hires))
                .collect::<Vec<_>>(),
            vec![
                (3, ReaderRenderPriority::P0Visible, true),
                (2, ReaderRenderPriority::P1NearPrefetch, true),
                (1, ReaderRenderPriority::P1NearPrefetch, true),
                (0, ReaderRenderPriority::P2FarPrefetch, false),
            ]
        );
    }
}
