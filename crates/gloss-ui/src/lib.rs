#![forbid(unsafe_code)]
//! Pure Rust UI projection and input capture layer for GlossGraph.

pub mod gpu;
pub mod inspector_pane;
pub mod mindmap_pane;
pub mod reader_pane;
pub mod text_shaper;
pub mod view_model;

pub use gpu::{build_page_texture_descriptor, describe_wgpu_adapter, PDF_PAGE_TEXTURE_FORMAT};
pub use text_shaper::{TextMetrics, TextShaper};
pub use view_model::{
    norm_rect_to_screen, screen_rect_to_norm, screen_to_world, truncate_preview, world_to_screen,
    ActiveNodeDrag, PageTextureView, ReaderToolMode, RegionPreview, UiIntent, UiLocalState,
    UiViewModel,
};

/// Projects `vm` onto the root `egui::Context` and collects user intents for this frame.
///
/// Note: Call this when the root `Ui` is not already borrowed (e.g. inside `Context::run_pass`).
/// If you already hold a root `&mut egui::Ui` (e.g. inside `Context::run_ui` or `eframe::App::ui`),
/// call [`render_workspace_ui`] directly.
#[must_use]
pub fn render_workspace(
    ctx: &egui::Context,
    vm: &UiViewModel<'_>,
    local: &mut UiLocalState,
    shaper: &mut TextShaper,
) -> Vec<UiIntent> {
    ctx.root_ui(|ui| render_workspace_ui(ui, vm, local, shaper))
}

/// Projects `vm` into an existing root `egui::Ui` and collects user intents for this frame.
#[must_use]
pub fn render_workspace_ui(
    ui: &mut egui::Ui,
    vm: &UiViewModel<'_>,
    local: &mut UiLocalState,
    shaper: &mut TextShaper,
) -> Vec<UiIntent> {
    let mut intents = Vec::new();
    local.sync_selected_card(vm.snapshot, vm.selected_card_id);

    // Top bar: Open PDF, Undo/Redo, backend diagnostic, status banner
    egui::Panel::top("gloss_top_bar").show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.strong("GlossGraph");
            ui.separator();

            if ui.button("Open PDF").clicked() {
                intents.push(UiIntent::RequestOpenDocumentDialog);
            }
            if ui
                .add_enabled(vm.can_undo, egui::Button::new("Undo"))
                .clicked()
            {
                intents.push(UiIntent::Undo);
            }
            if ui
                .add_enabled(vm.can_redo, egui::Button::new("Redo"))
                .clicked()
            {
                intents.push(UiIntent::Redo);
            }

            ui.separator();
            ui.small(format!("Backend: {}", vm.backend_status));

            if let Some(status) = vm.status_message {
                ui.separator();
                ui.colored_label(egui::Color32::from_rgb(240, 185, 80), status);
            }
        });
    });

    // Left pane: PDF Reader & Excerpt capture
    egui::Panel::left("gloss_reader_pane")
        .resizable(true)
        .default_size(420.0)
        .min_size(240.0)
        .show(ui, |ui| {
            reader_pane::render_reader_pane(ui, vm, local, &mut intents);
        });

    // Right pane: Card Inspector & Bidirectional Links
    egui::Panel::right("gloss_inspector_pane")
        .resizable(true)
        .default_size(320.0)
        .min_size(220.0)
        .show(ui, |ui| {
            inspector_pane::render_inspector_pane(ui, vm, local, shaper, &mut intents);
        });

    // Center pane: Infinite Mind Map Canvas (must be added last)
    egui::CentralPanel::default().show(ui, |ui| {
        mindmap_pane::render_mindmap_pane(ui, vm, local, &mut intents);
    });

    intents
}

#[cfg(test)]
mod tests {
    use gloss_core::{
        AnnotationColor, AnnotationStyle, Command, DocumentFingerprint, DomainEvent,
        MindMapInsertSpec, NormQuad, NormRect, WorkspaceState,
    };
    use gloss_graph::{ForestIndex, LinkIndex};

    use super::*;

    #[test]
    fn headless_render_workspace_runs_on_empty_and_populated_view_models() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::empty());

        let mut local = UiLocalState::new();
        let mut shaper = TextShaper::new();

        // 1. Empty workspace via render_workspace (run_pass) and render_workspace_ui (run_ui)
        let empty_state = WorkspaceState::new();
        let empty_forest = ForestIndex::new();
        let empty_links = LinkIndex::new();
        let empty_vm = UiViewModel {
            snapshot: empty_state.snapshot(),
            forest: &empty_forest,
            link_index: &empty_links,
            active_doc_id: None,
            active_page_idx: 0,
            zoom: 1.0,
            active_page_texture: None,
            region_preview: None,
            focused_anchor_id: None,
            selected_card_id: None,
            selected_node_id: None,
            can_undo: false,
            can_redo: false,
            backend_status: "FallbackPureRust (headless test)",
            status_message: None,
        };

        let mut empty_intents = Vec::new();
        let out_empty = ctx.run_pass(egui::RawInput::default(), |ctx| {
            empty_intents = render_workspace(ctx, &empty_vm, &mut local, &mut shaper);
        });
        out_empty.drop_without_applying_deltas();
        assert!(empty_intents.is_empty());

        // 2. Populated workspace with PDF doc, text & region anchors, mind map tree, and card links
        let mut state = WorkspaceState::new();
        let mut forest = ForestIndex::new();
        let mut links = LinkIndex::new();

        let doc_ev = state
            .apply(Command::RegisterDocument {
                doc_id: None,
                title: "Test Paper".to_owned(),
                file_path: "/tmp/test.pdf".to_owned(),
                page_count: 5,
                fingerprint: DocumentFingerprint {
                    file_size: 1024,
                    head_tail_blake3: "abc123".to_owned(),
                },
                now_ms: 100,
            })
            .unwrap();
        let doc_id = match &doc_ev[0] {
            DomainEvent::DocumentRegistered(d) => d.id,
            _ => unreachable!(),
        };

        let text_ev = state
            .apply(Command::CreateTextExcerpt {
                doc_id,
                page_idx: 0,
                char_start: 0,
                char_end: 12,
                quad_points: vec![NormQuad::from_rect(
                    NormRect::new(0.1, 0.2, 0.3, 0.05).unwrap(),
                )],
                style: AnnotationStyle::Highlight {
                    color: AnnotationColor::Yellow,
                },
                excerpt_text: "核心概念摘要".to_owned(),
                note_markdown: "Note with **Markdown**".to_owned(),
                mindmap: Some(MindMapInsertSpec {
                    parent_id: None,
                    x: 0.0,
                    y: 0.0,
                }),
                now_ms: 200,
            })
            .unwrap();
        for ev in &text_ev {
            forest.apply_event(ev, state.snapshot());
            links.apply_event(ev);
        }
        let anchor_id = match &text_ev[0] {
            DomainEvent::AnchorCreated(a) => a.id,
            _ => unreachable!(),
        };
        let card_a = match &text_ev[1] {
            DomainEvent::CardCreated(c) => c.id,
            _ => unreachable!(),
        };
        let node_a = match &text_ev[2] {
            DomainEvent::MindMapNodeCreated(n) => n.id,
            _ => unreachable!(),
        };

        let reg_ev = state
            .apply(Command::CreateRegionExcerpt {
                doc_id,
                page_idx: 0,
                norm_rect: NormRect::new(0.2, 0.4, 0.4, 0.2).unwrap(),
                image_blob_hash: "blobhash_001".to_owned(),
                caption: "Architecture diagram".to_owned(),
                note_markdown: String::new(),
                mindmap: Some(MindMapInsertSpec {
                    parent_id: Some(node_a),
                    x: 280.0,
                    y: 0.0,
                }),
                now_ms: 300,
            })
            .unwrap();
        for ev in &reg_ev {
            forest.apply_event(ev, state.snapshot());
            links.apply_event(ev);
        }
        let card_b = match &reg_ev[1] {
            DomainEvent::CardCreated(c) => c.id,
            _ => unreachable!(),
        };

        let link_ev = state
            .apply(Command::CreateCardLink {
                source_id: card_a,
                target_id: card_b,
                label: Some("illustrates".to_owned()),
                now_ms: 400,
            })
            .unwrap();
        for ev in &link_ev {
            links.apply_event(ev);
        }

        let populated_vm = UiViewModel {
            snapshot: state.snapshot(),
            forest: &forest,
            link_index: &links,
            active_doc_id: Some(doc_id),
            active_page_idx: 0,
            zoom: 1.0,
            active_page_texture: Some(PageTextureView {
                texture_id: egui::TextureId::User(1),
                size_px: [612, 792],
            }),
            region_preview: Some(RegionPreview {
                blob_hash: "blobhash_001",
                texture_id: egui::TextureId::User(2),
                size_px: [200, 120],
            }),
            focused_anchor_id: Some(anchor_id),
            selected_card_id: Some(card_b),
            selected_node_id: Some(node_a),
            can_undo: state.can_undo(),
            can_redo: state.can_redo(),
            backend_status: "PDFium active",
            status_message: Some("Loaded 2 excerpts"),
        };

        let mut pop_intents = Vec::new();
        let out_pop = ctx.run_ui(egui::RawInput::default(), |ui| {
            pop_intents = render_workspace_ui(ui, &populated_vm, &mut local, &mut shaper);
        });
        out_pop.drop_without_applying_deltas();
        assert!(pop_intents.is_empty());

        // 3. Simulate a pointer drag on the reader page canvas to verify ExtractTextExcerpt capture.
        let screen_rect = Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(1280.0, 800.0),
        ));
        let warm_out = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                ..Default::default()
            },
            |ui| {
                let _ = render_workspace_ui(ui, &populated_vm, &mut local, &mut shaper);
            },
        );
        warm_out.drop_without_applying_deltas();

        let press_input = egui::RawInput {
            screen_rect,
            time: Some(0.1),
            events: vec![
                egui::Event::PointerMoved(egui::pos2(80.0, 320.0)),
                egui::Event::PointerButton {
                    pos: egui::pos2(80.0, 320.0),
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..Default::default()
        };
        let out_press = ctx.run_ui(press_input, |ui| {
            let _ = render_workspace_ui(ui, &populated_vm, &mut local, &mut shaper);
        });
        out_press.drop_without_applying_deltas();

        let drag_input = egui::RawInput {
            screen_rect,
            time: Some(0.2),
            events: vec![egui::Event::PointerMoved(egui::pos2(220.0, 390.0))],
            ..Default::default()
        };
        let out_drag = ctx.run_ui(drag_input, |ui| {
            let _ = render_workspace_ui(ui, &populated_vm, &mut local, &mut shaper);
        });
        out_drag.drop_without_applying_deltas();

        let mut release_intents = Vec::new();
        let release_input = egui::RawInput {
            screen_rect,
            time: Some(0.3),
            events: vec![egui::Event::PointerButton {
                pos: egui::pos2(220.0, 390.0),
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        let out_release = ctx.run_ui(release_input, |ui| {
            release_intents = render_workspace_ui(ui, &populated_vm, &mut local, &mut shaper);
        });
        out_release.drop_without_applying_deltas();

        assert!(
            release_intents
                .iter()
                .any(|intent| matches!(intent, UiIntent::ExtractTextExcerpt { doc_id: d, page_idx: 0, add_to_mindmap: true, .. } if *d == doc_id)),
            "expected ExtractTextExcerpt intent after pointer drag, got {release_intents:?}"
        );
    }
}
