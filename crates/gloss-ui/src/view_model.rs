//! Pure view-model projection, intent capture types, local transient UI state, and coordinate math.

use gloss_core::{
    AnchorId, AnnotationColor, AnnotationStyle, CardId, DocumentId, LinkId, MindMapNodeId,
    NormPoint, NormRect, WorkspaceSnapshot,
};
use gloss_graph::{ForestIndex, LinkIndex};

use crate::toast::{ToastKind, ToastState};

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

/// Active pointer tool mode in the PDF reader pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ReaderToolMode {
    #[default]
    SelectHighlight,
    SelectUnderline,
    RegionCrop,
    PanInspect,
}

/// Read-only GPU texture metadata for the active PDF page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageTextureView {
    pub texture_id: egui::TextureId,
    pub size_px: [u32; 2],
}

impl PageTextureView {
    /// Creates a [`PageTextureView`] from an egui texture ID and pixel dimensions.
    #[must_use]
    pub const fn new(texture_id: egui::TextureId, size_px: [u32; 2]) -> Self {
        Self {
            texture_id,
            size_px,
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
    if pulse.anchor_id != anchor_id || !now_secs.is_finite() || !pulse.started_at_secs.is_finite() {
        return 0.0;
    }
    let elapsed = now_secs - pulse.started_at_secs;
    if !(0.0..ANCHOR_PULSE_DURATION_SECS).contains(&elapsed) {
        return 0.0;
    }
    let progress = (elapsed / ANCHOR_PULSE_DURATION_SECS) as f32;
    let fade = 1.0 - progress;
    let wave = 0.65 + 0.35 * (progress * std::f32::consts::TAU * 2.0).sin().abs();
    (fade * wave).clamp(0.0, 1.0)
}

/// Read-only projection of workspace state consumed by `gloss-ui` each frame.
#[derive(Debug, Clone, Copy)]
pub struct UiViewModel<'a> {
    pub snapshot: &'a WorkspaceSnapshot,
    pub forest: &'a ForestIndex,
    pub link_index: &'a LinkIndex,
    pub active_doc_id: Option<DocumentId>,
    pub active_page_idx: u32,
    pub active_page_size_pt: Option<[f32; 2]>,
    pub fit_to_width: bool,
    pub zoom: f32,
    pub active_page_texture: Option<PageTextureView>,
    pub region_preview: Option<RegionPreview<'a>>,
    pub focused_anchor_id: Option<AnchorId>,
    pub selected_card_id: Option<CardId>,
    pub selected_node_id: Option<MindMapNodeId>,
    pub can_undo: bool,
    pub can_redo: bool,
    pub backend_status: &'a str,
    pub status_message: Option<&'a str>,
    pub status_undoable: bool,
}

/// User actions emitted by `gloss-ui` for execution by the application controller.
#[derive(Debug, Clone, PartialEq)]
pub enum UiIntent {
    RequestOpenDocumentDialog,
    RequestRelocateDocumentDialog {
        doc_id: DocumentId,
    },
    SelectDocument(DocumentId),
    SetPage(u32),
    SetZoom(f32),
    SetFitToWidth(bool),
    RequestRenderScale {
        scale: f32,
    },
    ExtractTextExcerpt {
        doc_id: DocumentId,
        page_idx: u32,
        selection_rect: NormRect,
        style: AnnotationStyle,
        add_to_mindmap: bool,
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
    CreateCardLink {
        source_id: CardId,
        target_id: CardId,
        label: Option<String>,
    },
    RemoveCardLink {
        link_id: LinkId,
    },
    Undo,
    Redo,
}

/// Active drag state for a mind map node being repositioned on the canvas.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ActiveNodeDrag {
    pub node_id: MindMapNodeId,
    pub start_world: (f32, f32),
    pub current_world: (f32, f32),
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
    pub pending_reader_selection: Option<PendingReaderSelection>,
    pub pan_offset: egui::Vec2,
    pub canvas_zoom: f32,
    pub active_node_drag: Option<ActiveNodeDrag>,
    pub hovered_mindmap_node_id: Option<MindMapNodeId>,
    pub reparent_source_node_id: Option<MindMapNodeId>,
    pub inspector_open: bool,
    pub command_palette_open: bool,
    pub command_palette_query: String,
    pub command_palette_selected_idx: usize,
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
}

impl Default for UiLocalState {
    fn default() -> Self {
        Self {
            tool_mode: ReaderToolMode::SelectHighlight,
            annotation_color: AnnotationColor::Yellow,
            auto_add_to_mindmap: true,
            region_caption_draft: String::new(),
            reader_drag_start: None,
            reader_drag_current: None,
            pending_reader_selection: None,
            pan_offset: DEFAULT_PAN_OFFSET,
            canvas_zoom: 1.0,
            active_node_drag: None,
            hovered_mindmap_node_id: None,
            reparent_source_node_id: None,
            inspector_open: false,
            command_palette_open: false,
            command_palette_query: String::new(),
            command_palette_selected_idx: 0,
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

    /// Starts a 1.2s focus pulse animation whenever `focused_anchor_id` transitions to a new anchor.
    pub fn sync_focus_pulse(&mut self, focused_anchor_id: Option<AnchorId>, now_secs: f64) {
        if focused_anchor_id != self.last_seen_focused_anchor {
            self.last_seen_focused_anchor = focused_anchor_id;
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
                }
            }
            return;
        }

        self.editing_card_id = selected_card_id;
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
        let vm = UiViewModel {
            snapshot: state.snapshot(),
            forest: &forest,
            link_index: &links,
            active_doc_id: Some(doc_id),
            active_page_idx: 0,
            active_page_size_pt: Some([612.0, 792.0]),
            fit_to_width: true,
            zoom: 1.0,
            active_page_texture: None,
            region_preview: None,
            focused_anchor_id: None,
            selected_card_id: None,
            selected_node_id: None,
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

        // Initial render at pane width 548.0 -> logical width 500.0 -> immediate RequestRenderScale
        let first_intents = run_pane(548.0, 1.0, &mut local);
        let first_scale = first_intents
            .iter()
            .find_map(|intent| match intent {
                UiIntent::RequestRenderScale { scale } => Some(*scale),
                _ => None,
            })
            .expect("initial render must request crisp render scale");
        let expected_first = compute_reader_page_layout(548.0, [612.0, 792.0], true, 1.0, 1.0);
        assert!((first_scale - expected_first.render_scale).abs() < 1e-4);

        // Resize divider to 748.0: during active drag (<80ms), debounce suppresses immediate spam
        let during_drag_intents = run_pane(748.0, 1.02, &mut local);
        assert!(
            !during_drag_intents
                .iter()
                .any(|i| matches!(i, UiIntent::RequestRenderScale { .. })),
            "active divider drag should debounce render requests"
        );

        // After quiet window (>80ms), emits RequestRenderScale with higher scale for 748.0 width
        let settled_intents = run_pane(748.0, 1.15, &mut local);
        let second_scale = settled_intents
            .iter()
            .find_map(|intent| match intent {
                UiIntent::RequestRenderScale { scale } => Some(*scale),
                _ => None,
            })
            .expect("settled divider resize must emit updated RequestRenderScale");
        let expected_second = compute_reader_page_layout(748.0, [612.0, 792.0], true, 1.0, 1.0);
        assert!((second_scale - expected_second.render_scale).abs() < 1e-4);
        assert!(second_scale > first_scale);
    }
}
