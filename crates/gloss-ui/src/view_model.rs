//! Pure view-model projection, intent capture types, local transient UI state, and coordinate math.

use gloss_core::{
    AnchorId, AnnotationColor, AnnotationStyle, CardId, DocumentId, LinkId, MindMapNodeId,
    NormPoint, NormRect, WorkspaceSnapshot,
};
use gloss_graph::{ForestIndex, LinkIndex};

/// Default canvas pan offset so roots placed at `(0, 0)` start inside the visible viewport.
pub const DEFAULT_PAN_OFFSET: egui::Vec2 = egui::vec2(40.0, 40.0);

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

/// Read-only projection of workspace state consumed by `gloss-ui` each frame.
#[derive(Debug, Clone, Copy)]
pub struct UiViewModel<'a> {
    pub snapshot: &'a WorkspaceSnapshot,
    pub forest: &'a ForestIndex,
    pub link_index: &'a LinkIndex,
    pub active_doc_id: Option<DocumentId>,
    pub active_page_idx: u32,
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
    pub pan_offset: egui::Vec2,
    pub canvas_zoom: f32,
    pub active_node_drag: Option<ActiveNodeDrag>,
    pub reparent_source_node_id: Option<MindMapNodeId>,
    pub editing_card_id: Option<CardId>,
    pub note_draft: String,
    pub tags_draft: String,
    pub new_standalone_title: String,
    pub link_target_card_id: Option<CardId>,
    pub link_label_draft: String,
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
            pan_offset: DEFAULT_PAN_OFFSET,
            canvas_zoom: 1.0,
            active_node_drag: None,
            reparent_source_node_id: None,
            editing_card_id: None,
            note_draft: String::new(),
            tags_draft: String::new(),
            new_standalone_title: String::new(),
            link_target_card_id: None,
            link_label_draft: String::new(),
        }
    }
}

impl UiLocalState {
    /// Creates a fresh [`UiLocalState`] with sensible defaults.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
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

        // Drag extending outside canvas is clamped to [0, 1]
        let clamped =
            screen_rect_to_norm(canvas, egui::pos2(50.0, 10.0), egui::pos2(300.0, 350.0)).unwrap();
        assert_eq!(clamped.x, 0.0);
        assert_eq!(clamped.y, 0.0);
        assert!((clamped.width - 0.5).abs() < 1e-5);
        assert!((clamped.height - 0.5).abs() < 1e-5);

        // Zero-area click or completely outside edge returns None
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
                title_or_excerpt: "First".to_owned(),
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
                title_or_excerpt: "Overlap Top".to_owned(),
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
        // Inside overlapping region hits the later/topmost visible node
        let top_node = *visible.last().unwrap();
        assert_eq!(
            hit_test_node(state.snapshot(), &visible, node_size, 110.0, 50.0),
            Some(top_node)
        );
        // Outside all nodes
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
                title_or_excerpt: "Card A".to_owned(),
                note_markdown: "Note A".to_owned(),
                tags: vec!["rust".to_owned(), "pdf".to_owned()],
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
                title_or_excerpt: "Card B".to_owned(),
                note_markdown: "Note B".to_owned(),
                tags: vec!["graph".to_owned()],
                mindmap: None,
                now_ms: 2,
            })
            .unwrap();
        let card_b = match &ev_b[0] {
            gloss_core::DomainEvent::CardCreated(c) => c.id,
            _ => unreachable!(),
        };

        let mut local = UiLocalState::new();
        local.sync_selected_card(state.snapshot(), Some(card_a));
        assert_eq!(local.note_draft, "Note A");
        assert_eq!(local.tags_draft, "rust, pdf");

        local.note_draft = "Unsaved edits".to_owned();
        local.sync_selected_card(state.snapshot(), Some(card_a));
        assert_eq!(local.note_draft, "Unsaved edits");

        local.sync_selected_card(state.snapshot(), Some(card_b));
        assert_eq!(local.note_draft, "Note B");
        assert_eq!(local.tags_draft, "graph");

        local.sync_selected_card(state.snapshot(), None);
        assert!(local.note_draft.is_empty());
        assert!(local.tags_draft.is_empty());
    }

    #[test]
    fn truncate_preview_handles_cjk_and_whitespace() {
        assert_eq!(truncate_preview("  hello \n world  ", 20), "hello world");
        assert_eq!(truncate_preview("中文测试文本截断", 4), "中文测…");
        assert_eq!(truncate_preview("abc", 0), "");
        assert_eq!(truncate_preview("abc", 1), "…");
    }
}
