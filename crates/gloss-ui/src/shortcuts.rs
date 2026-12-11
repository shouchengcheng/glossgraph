//! Centralized single-hand PC keyboard shortcut parser with IME/text-input focus guard.

use std::collections::BTreeSet;

use gloss_core::{AnnotationColor, AnnotationStyle, CardId, MindMapNodeId};
use gloss_graph::NavDirection;

use crate::mindmap_pane::{NODE_HEIGHT, NODE_WIDTH};
use crate::view_model::{world_to_screen, UiIntent, UiLocalState, UiViewModel};

/// Processes global workspace keyboard shortcuts and emits pure [`UiIntent`]s or local view updates.
///
/// When any text input or inline node title editor has keyboard focus, only `Esc`
/// (layered cancel) and `Cmd/Ctrl + K` (toggle command palette) are intercepted; all other
/// shortcuts yield cleanly to Chinese IME / Markdown input.
pub fn process_global_shortcuts(
    ctx: &egui::Context,
    vm: &UiViewModel<'_>,
    local: &mut UiLocalState,
    intents: &mut Vec<UiIntent>,
) {
    let wants_text_input = ctx.egui_wants_keyboard_input() || local.inline_edit_node_id.is_some();

    let (escape, cmd_k) = ctx.input(|i| {
        let mut esc = false;
        let mut k = false;
        for event in &i.events {
            if let egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = event
            {
                let m = *modifiers | i.modifiers;
                if *key == egui::Key::Escape {
                    esc = true;
                }
                if *key == egui::Key::K && m.command && !m.alt {
                    k = true;
                }
            }
        }
        (esc, k)
    });

    if escape {
        if local.help_overlay_open {
            local.help_overlay_open = false;
        } else if local.pending_delete_doc_id.is_some() {
            local.pending_delete_doc_id = None;
        } else if local.doc_library_open {
            local.doc_library_open = false;
        } else if local.inline_edit_node_id.is_some() {
            local.inline_edit_node_id = None;
            local.inline_edit_just_opened = false;
        } else if local.command_palette_open {
            local.command_palette_open = false;
        } else if local.pending_reader_selection.is_some() {
            local.pending_reader_selection = None;
        } else if local.selected_anchor_id.is_some() {
            local.selected_anchor_id = None;
        } else if local.reparent_source_node_id.is_some() {
            local.reparent_source_node_id = None;
        } else if local.hoist_root_node_id.is_some() {
            local.hoist_root_node_id = None;
            local.pending_fit_to_view = true;
        } else if local.selected_node_ids.len() >= 2 {
            local.selected_node_ids.clear();
        } else if local.inspector_open {
            local.inspector_open = false;
        }
        return;
    }

    if cmd_k {
        local.command_palette_open = !local.command_palette_open;
        if local.command_palette_open {
            local.command_palette_query.clear();
            local.command_palette_selected_idx = 0;
        }
        return;
    }

    if !wants_text_input && !local.command_palette_open && !local.doc_library_open {
        let toggle_help = ctx.input(|i| {
            i.events.iter().any(|ev| match ev {
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => {
                    let m = *modifiers | i.modifiers;
                    let no_mods = !m.command && !m.alt && !m.ctrl && !m.shift;
                    let shift_only = m.shift && !m.command && !m.alt && !m.ctrl;
                    (*key == egui::Key::F1 && no_mods)
                        || ((*key == egui::Key::Questionmark || *key == egui::Key::Slash)
                            && shift_only)
                }
                _ => false,
            })
        });
        if toggle_help {
            local.help_overlay_open = !local.help_overlay_open;
            return;
        }
    }

    if wants_text_input
        || local.command_palette_open
        || local.help_overlay_open
        || local.doc_library_open
    {
        return;
    }

    let snapshot = ctx.input(|i| {
        let mut snap = ShortcutSnapshot::default();
        for event in &i.events {
            let egui::Event::Key {
                key,
                pressed,
                repeat,
                modifiers,
                ..
            } = event
            else {
                continue;
            };
            let m = *modifiers | i.modifiers;
            let cmd_only = m.command && !m.shift && !m.alt;
            let cmd_shift = m.command && m.shift && !m.alt;
            let no_mods = !m.command && !m.alt && !m.ctrl && !m.shift;

            if *key == egui::Key::Space {
                if *pressed && !*repeat && no_mods {
                    snap.space_pressed = true;
                } else if !*pressed {
                    snap.space_released = true;
                }
                continue;
            }

            if !*pressed {
                continue;
            }

            match *key {
                egui::Key::I if cmd_only => snap.cmd_i = true,
                egui::Key::O if cmd_only => snap.cmd_o = true,
                egui::Key::G if cmd_only => snap.cmd_g = true,
                egui::Key::L if cmd_only => snap.cmd_l = true,
                egui::Key::F if cmd_shift => snap.cmd_shift_f = true,
                egui::Key::D if cmd_shift => snap.cmd_shift_d = true,
                egui::Key::N if cmd_shift => snap.cmd_shift_n = true,
                egui::Key::Z if cmd_shift => snap.cmd_redo = true,
                egui::Key::Y if cmd_only => snap.cmd_redo = true,
                egui::Key::Z if cmd_only => snap.cmd_undo = true,
                egui::Key::Num0 if cmd_only => snap.cmd_fit_view = true,
                egui::Key::Num1 if cmd_only => snap.cmd_zoom_100 = true,
                egui::Key::Num1 if no_mods => snap.color_key = Some(AnnotationColor::Yellow),
                egui::Key::Num2 if no_mods => snap.color_key = Some(AnnotationColor::Green),
                egui::Key::Num3 if no_mods => snap.color_key = Some(AnnotationColor::Blue),
                egui::Key::Num4 if no_mods => snap.color_key = Some(AnnotationColor::Pink),
                egui::Key::Num5 if no_mods => snap.color_key = Some(AnnotationColor::Purple),
                egui::Key::F2 if no_mods => snap.key_f2 = true,
                egui::Key::ArrowUp if no_mods => snap.nav_dir = Some(NavDirection::Up),
                egui::Key::ArrowDown if no_mods => snap.nav_dir = Some(NavDirection::Down),
                egui::Key::ArrowLeft if no_mods => snap.nav_dir = Some(NavDirection::Left),
                egui::Key::ArrowRight if no_mods => snap.nav_dir = Some(NavDirection::Right),
                egui::Key::OpenBracket | egui::Key::PageUp if no_mods => snap.prev_page = true,
                egui::Key::CloseBracket | egui::Key::PageDown if no_mods => snap.next_page = true,
                egui::Key::H if no_mods => snap.key_h = true,
                egui::Key::U if no_mods => snap.key_u = true,
                egui::Key::R if no_mods => snap.key_r = true,
                egui::Key::Tab if no_mods => snap.key_tab = true,
                egui::Key::Enter if no_mods => snap.key_enter = true,
                egui::Key::Backspace | egui::Key::Delete if !m.command && !m.alt => {
                    snap.key_delete = true;
                    snap.shift_held |= m.shift;
                }
                egui::Key::G if no_mods => snap.key_g = true,
                _ => {}
            }
        }
        snap
    });

    if snapshot.cmd_i {
        local.inspector_open = !local.inspector_open;
    }
    if snapshot.cmd_o {
        intents.push(UiIntent::RequestOpenDocumentDialog);
    }
    if snapshot.cmd_redo {
        if vm.can_redo {
            intents.push(UiIntent::Redo);
        }
    } else if snapshot.cmd_undo && vm.can_undo {
        intents.push(UiIntent::Undo);
    }

    if snapshot.cmd_fit_view {
        if vm.active_doc_id.is_some() {
            intents.push(UiIntent::SetFitToWidth(true));
            intents.push(UiIntent::SetZoom(1.0));
        }
        local.pending_fit_to_view = true;
        local.camera_focus_target = None;
    }

    if snapshot.cmd_zoom_100 {
        local.canvas_zoom = 1.0;
        local.camera_focus_target = None;
    }

    if snapshot.cmd_l {
        local.show_mindmap_links = !local.show_mindmap_links;
    }

    if snapshot.cmd_shift_n {
        local.show_node_notes = !local.show_node_notes;
    }

    if snapshot.prev_page && vm.active_doc_id.is_some() && vm.active_page_idx > 0 {
        intents.push(UiIntent::SetPage(vm.active_page_idx.saturating_sub(1)));
    } else if snapshot.next_page {
        if let Some(doc) = vm
            .active_doc_id
            .and_then(|id| vm.snapshot.documents.get(&id))
        {
            if vm.active_page_idx + 1 < doc.page_count {
                intents.push(UiIntent::SetPage(vm.active_page_idx + 1));
            }
        }
    }

    if let Some(sel) = local.pending_reader_selection {
        if snapshot.key_h {
            intents.push(UiIntent::ExtractTextExcerpt {
                doc_id: sel.doc_id,
                page_idx: sel.page_idx,
                selection_rect: sel.norm_rect,
                style: AnnotationStyle::Highlight {
                    color: local.annotation_color,
                },
                add_to_mindmap: local.auto_add_to_mindmap,
            });
            local.pending_reader_selection = None;
            return;
        }
        if snapshot.key_u {
            intents.push(UiIntent::ExtractTextExcerpt {
                doc_id: sel.doc_id,
                page_idx: sel.page_idx,
                selection_rect: sel.norm_rect,
                style: AnnotationStyle::Underline {
                    color: local.annotation_color,
                },
                add_to_mindmap: local.auto_add_to_mindmap,
            });
            local.pending_reader_selection = None;
            return;
        }
        if snapshot.key_r {
            intents.push(UiIntent::CropRegionExcerpt {
                doc_id: sel.doc_id,
                page_idx: sel.page_idx,
                norm_rect: sel.norm_rect,
                caption: local.region_caption_draft.trim().to_owned(),
                add_to_mindmap: local.auto_add_to_mindmap,
            });
            local.region_caption_draft.clear();
            local.pending_reader_selection = None;
            return;
        }
    }

    let valid_selected_node = vm
        .selected_node_id
        .filter(|id| vm.snapshot.mindmap_nodes.contains_key(id));

    let valid_multi_nodes: Vec<MindMapNodeId> = local
        .selected_node_ids
        .iter()
        .copied()
        .filter(|id| vm.snapshot.mindmap_nodes.contains_key(id))
        .collect();

    // Space short-press tap toggles collapse; Space + Drag pans without toggling
    if snapshot.space_pressed {
        local.space_pressed_for_tap = true;
        local.space_dragged = false;
    }
    if snapshot.space_released {
        if local.space_pressed_for_tap && !local.space_dragged {
            if let Some(node_id) = valid_selected_node {
                intents.push(UiIntent::ToggleMindMapNodeCollapse { node_id });
            }
        }
        local.space_pressed_for_tap = false;
        local.space_dragged = false;
    }

    if snapshot.cmd_g {
        let group_nodes = if !valid_multi_nodes.is_empty() {
            valid_multi_nodes.clone()
        } else if let Some(node_id) = valid_selected_node {
            vec![node_id]
        } else {
            Vec::new()
        };
        if !group_nodes.is_empty() {
            intents.push(UiIntent::GroupMindMapNodes {
                node_ids: group_nodes,
                group_title: "新分组".to_owned(),
            });
        }
    }

    if snapshot.cmd_shift_f {
        if let Some(node_id) = valid_selected_node {
            if local.hoist_root_node_id == Some(node_id) {
                local.hoist_root_node_id = None;
            } else {
                local.hoist_root_node_id = Some(node_id);
            }
            local.pending_fit_to_view = true;
        } else if local.hoist_root_node_id.is_some() {
            local.hoist_root_node_id = None;
            local.pending_fit_to_view = true;
        }
    }

    if snapshot.cmd_shift_d {
        if let Some(node_id) = valid_selected_node {
            intents.push(UiIntent::DetachMindMapNode { node_id });
        }
    }

    if let Some(color) = snapshot.color_key {
        let mut unique_cards = BTreeSet::new();
        if !valid_multi_nodes.is_empty() {
            for &nid in &valid_multi_nodes {
                if let Some(node) = vm.snapshot.mindmap_nodes.get(&nid) {
                    unique_cards.insert(node.card_id);
                }
            }
        } else if let Some(nid) = valid_selected_node {
            if let Some(node) = vm.snapshot.mindmap_nodes.get(&nid) {
                unique_cards.insert(node.card_id);
            }
        } else if let Some(cid) = vm
            .selected_card_id
            .filter(|id| vm.snapshot.cards.contains_key(id))
        {
            unique_cards.insert(cid);
        }
        if !unique_cards.is_empty() {
            let card_ids: Vec<CardId> = unique_cards.into_iter().collect();
            intents.push(UiIntent::SetCardsColor { card_ids, color });
        }
    }

    if snapshot.key_f2 {
        if let Some(node_id) = valid_selected_node {
            let draft = vm
                .snapshot
                .mindmap_nodes
                .get(&node_id)
                .and_then(|n| vm.snapshot.cards.get(&n.card_id))
                .map(|c| c.display_title().to_owned())
                .unwrap_or_default();
            local.inline_edit_node_id = Some(node_id);
            local.inline_edit_draft = draft;
            local.inline_edit_just_opened = true;
            return;
        }
    }

    if let Some(dir) = snapshot.nav_dir {
        if let Some(curr) = valid_selected_node {
            if let Some(next_id) =
                vm.forest
                    .navigate_direction(vm.snapshot, curr, dir, local.hoist_root_node_id)
            {
                intents.push(UiIntent::SelectMindMapNode(next_id));
                local.selected_node_ids.clear();
                local.selected_node_ids.insert(next_id);
                if let (Some(canvas_rect), Some(node)) = (
                    local.last_canvas_rect,
                    vm.snapshot.mindmap_nodes.get(&next_id),
                ) {
                    let zoom = if local.canvas_zoom.is_finite() && local.canvas_zoom > 1.0e-4 {
                        local.canvas_zoom
                    } else {
                        1.0
                    };
                    let min_screen =
                        world_to_screen(canvas_rect.min, local.pan_offset, zoom, node.x, node.y);
                    let node_rect = egui::Rect::from_min_size(
                        min_screen,
                        egui::vec2(NODE_WIDTH * zoom, NODE_HEIGHT * zoom),
                    );
                    if !canvas_rect.contains_rect(node_rect) {
                        local.camera_focus_target = Some(egui::vec2(
                            canvas_rect.width() * 0.5 - (node.x + NODE_WIDTH * 0.5) * zoom,
                            canvas_rect.height() * 0.5 - (node.y + NODE_HEIGHT * 0.5) * zoom,
                        ));
                    }
                }
            }
        }
    }

    if snapshot.key_tab {
        if let Some(parent_id) = valid_selected_node {
            intents.push(UiIntent::CreateStandaloneCard {
                title_or_excerpt: "新子卡片".to_owned(),
                parent_node_id: Some(parent_id),
            });
        }
    }

    if snapshot.key_enter && local.pending_reader_selection.is_none() {
        if let Some(reference_node_id) = valid_selected_node {
            intents.push(UiIntent::CreateSiblingCard {
                reference_node_id,
                title_or_excerpt: "新同级卡片".to_owned(),
            });
        } else {
            intents.push(UiIntent::CreateStandaloneCard {
                title_or_excerpt: "新根卡片".to_owned(),
                parent_node_id: None,
            });
        }
    }

    if snapshot.key_delete {
        if valid_multi_nodes.len() >= 2 {
            intents.push(UiIntent::BatchRemoveMindMapNodes {
                node_ids: valid_multi_nodes,
                cascade: snapshot.shift_held,
            });
        } else if let Some(node_id) = valid_selected_node {
            intents.push(UiIntent::RemoveMindMapNode {
                node_id,
                reparent_children: !snapshot.shift_held,
            });
        }
    }

    if snapshot.key_g {
        let candidate_card = vm.selected_card_id.or_else(|| {
            valid_selected_node
                .and_then(|nid| vm.snapshot.mindmap_nodes.get(&nid))
                .map(|n| n.card_id)
        });
        if let Some(card_id) = candidate_card {
            if vm
                .snapshot
                .cards
                .get(&card_id)
                .is_some_and(|c| c.anchor_id.is_some())
            {
                intents.push(UiIntent::JumpToCardSource { card_id });
            }
        }
    }
}

#[derive(Default)]
#[allow(clippy::struct_excessive_bools)]
struct ShortcutSnapshot {
    cmd_i: bool,
    cmd_o: bool,
    cmd_g: bool,
    cmd_l: bool,
    cmd_shift_f: bool,
    cmd_shift_d: bool,
    cmd_shift_n: bool,
    cmd_redo: bool,
    cmd_undo: bool,
    cmd_fit_view: bool,
    cmd_zoom_100: bool,
    color_key: Option<AnnotationColor>,
    key_f2: bool,
    nav_dir: Option<NavDirection>,
    space_pressed: bool,
    space_released: bool,
    prev_page: bool,
    next_page: bool,
    key_h: bool,
    key_u: bool,
    key_r: bool,
    key_tab: bool,
    key_enter: bool,
    key_delete: bool,
    shift_held: bool,
    key_g: bool,
}

#[cfg(test)]
mod tests {
    use gloss_core::{
        AnnotationColor, Command, DocumentFingerprint, DomainEvent, MindMapInsertSpec, NormQuad,
        NormRect, WorkspaceState,
    };
    use gloss_graph::{ForestIndex, LinkIndex};

    use super::*;
    use crate::view_model::PendingReaderSelection;

    fn key_event(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    fn run_shortcut_frame(
        ctx: &egui::Context,
        vm: &UiViewModel<'_>,
        local: &mut UiLocalState,
        events: Vec<egui::Event>,
        focus_text_edit: bool,
    ) -> Vec<UiIntent> {
        let mut intents = Vec::new();
        let mut dummy_text = String::new();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(1024.0, 768.0),
            )),
            events,
            ..Default::default()
        };
        let out = ctx.run_ui(input, |ui| {
            if focus_text_edit {
                let resp = ui.text_edit_singleline(&mut dummy_text);
                resp.request_focus();
            }
            process_global_shortcuts(ctx, vm, local, &mut intents);
        });
        out.drop_without_applying_deltas();
        intents
    }

    #[test]
    fn layered_escape_and_input_focus_guard_work_correctly() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::empty());

        let mut state = WorkspaceState::new();
        let doc_ev = state
            .apply(Command::RegisterDocument {
                doc_id: None,
                title: "测试论文".to_owned(),
                file_path: "/tmp/paper.pdf".to_owned(),
                relative_path: Some("paper.pdf".to_owned()),
                format: gloss_core::DocumentFormat::Pdf,
                page_count: 5,
                fingerprint: DocumentFingerprint {
                    file_size: 128,
                    head_tail_blake3: "hash".to_owned(),
                },
                now_ms: 1,
            })
            .unwrap();
        let doc_id = match &doc_ev[0] {
            DomainEvent::DocumentRegistered(d) => d.id,
            _ => unreachable!(),
        };
        let excerpt_ev = state
            .apply(Command::CreateTextExcerpt {
                doc_id,
                page_idx: 1,
                char_start: 0,
                char_end: 5,
                quad_points: vec![NormQuad::from_rect(
                    NormRect::new(0.1, 0.1, 0.2, 0.05).unwrap(),
                )],
                style: AnnotationStyle::Highlight {
                    color: AnnotationColor::Yellow,
                },
                excerpt_text: "摘录测试".to_owned(),
                note_markdown: String::new(),
                mindmap: Some(MindMapInsertSpec {
                    parent_id: None,
                    x: 0.0,
                    y: 0.0,
                }),
                now_ms: 2,
            })
            .unwrap();
        let card_id = match &excerpt_ev[1] {
            DomainEvent::CardCreated(c) => c.id,
            _ => unreachable!(),
        };
        let node_id = match &excerpt_ev[2] {
            DomainEvent::MindMapNodeCreated(n) => n.id,
            _ => unreachable!(),
        };

        let forest = ForestIndex::rebuild(state.snapshot());
        let links = LinkIndex::rebuild(state.snapshot());
        let empty_region_tex = std::collections::HashMap::new();
        let empty_doc_exists = std::collections::HashMap::new();
        let empty_page_tex = std::collections::HashMap::new();
        let vm = UiViewModel {
            snapshot: state.snapshot(),
            forest: &forest,
            link_index: &links,
            active_doc_id: Some(doc_id),
            active_page_idx: 1,
            active_page_size_pt: Some([595.0, 842.0]),
            active_doc_page_sizes_pt: &[],
            fit_to_width: true,
            zoom: 1.5,
            active_page_texture: None,
            active_page_textures: &empty_page_tex,
            region_preview: None,
            card_region_textures: &empty_region_tex,
            doc_path_exists: &empty_doc_exists,
            vault_dir_name: None,
            vault_dir_path: None,
            scroll_to_target: None,
            focused_anchor_id: None,
            selected_card_id: Some(card_id),
            selected_node_id: Some(node_id),
            focus_mindmap_node_request: None,
            can_undo: true,
            can_redo: true,
            backend_status: "纯Rust回退",
            status_message: None,
            status_undoable: false,
        };

        let mut local = UiLocalState::new();

        // Warm up focused TextEdit so egui_wants_keyboard_input() == true on next frame
        let _ = run_shortcut_frame(&ctx, &vm, &mut local, vec![], true);
        let suppressed = run_shortcut_frame(
            &ctx,
            &vm,
            &mut local,
            vec![
                key_event(egui::Key::G, egui::Modifiers::NONE),
                key_event(egui::Key::Tab, egui::Modifiers::NONE),
                key_event(egui::Key::Enter, egui::Modifiers::NONE),
                key_event(egui::Key::Delete, egui::Modifiers::NONE),
            ],
            true,
        );
        assert!(
            suppressed.is_empty(),
            "single-key shortcuts must yield while text input has focus: {suppressed:?}"
        );

        // Cmd+K still toggles command palette even while input focused
        let _ = run_shortcut_frame(
            &ctx,
            &vm,
            &mut local,
            vec![key_event(egui::Key::K, egui::Modifiers::COMMAND)],
            true,
        );
        assert!(local.command_palette_open);

        // Layered Escape priority: command_palette -> pending_reader_selection -> reparent -> inspector
        local.pending_reader_selection = Some(PendingReaderSelection {
            doc_id,
            page_idx: 1,
            norm_rect: NormRect::new(0.1, 0.1, 0.2, 0.2).unwrap(),
            anchor_screen_pos: egui::pos2(100.0, 100.0),
        });
        local.reparent_source_node_id = Some(node_id);
        local.inspector_open = true;

        // First Esc closes command palette only
        let _ = run_shortcut_frame(
            &ctx,
            &vm,
            &mut local,
            vec![key_event(egui::Key::Escape, egui::Modifiers::NONE)],
            true,
        );
        assert!(!local.command_palette_open);
        assert!(local.pending_reader_selection.is_some());

        // Second Esc (unfocused) clears pending_reader_selection
        let _ = run_shortcut_frame(
            &ctx,
            &vm,
            &mut local,
            vec![key_event(egui::Key::Escape, egui::Modifiers::NONE)],
            false,
        );
        assert!(local.pending_reader_selection.is_none());
        assert!(local.reparent_source_node_id.is_some());

        // Third Esc clears reparent_source_node_id
        let _ = run_shortcut_frame(
            &ctx,
            &vm,
            &mut local,
            vec![key_event(egui::Key::Escape, egui::Modifiers::NONE)],
            false,
        );
        assert!(local.reparent_source_node_id.is_none());
        assert!(local.inspector_open);

        // Fourth Esc closes inspector
        let _ = run_shortcut_frame(
            &ctx,
            &vm,
            &mut local,
            vec![key_event(egui::Key::Escape, egui::Modifiers::NONE)],
            false,
        );
        assert!(!local.inspector_open);

        // Verify Tab, Enter, G, [, ], Cmd+I, Cmd+O, Cmd+0, Cmd+Z, Cmd+Shift+Z
        let intents = run_shortcut_frame(
            &ctx,
            &vm,
            &mut local,
            vec![
                key_event(egui::Key::I, egui::Modifiers::COMMAND),
                key_event(egui::Key::O, egui::Modifiers::COMMAND),
                key_event(egui::Key::Tab, egui::Modifiers::NONE),
                key_event(egui::Key::Enter, egui::Modifiers::NONE),
                key_event(egui::Key::G, egui::Modifiers::NONE),
                key_event(egui::Key::OpenBracket, egui::Modifiers::NONE),
                key_event(egui::Key::Num0, egui::Modifiers::COMMAND),
                key_event(egui::Key::Z, egui::Modifiers::COMMAND),
            ],
            false,
        );
        assert!(local.inspector_open);
        assert!(intents.contains(&UiIntent::RequestOpenDocumentDialog));
        assert!(intents.contains(&UiIntent::CreateStandaloneCard {
            title_or_excerpt: "新子卡片".to_owned(),
            parent_node_id: Some(node_id),
        }));
        assert!(intents.contains(&UiIntent::CreateSiblingCard {
            reference_node_id: node_id,
            title_or_excerpt: "新同级卡片".to_owned(),
        }));
        assert!(intents.contains(&UiIntent::JumpToCardSource { card_id }));
        assert!(intents.contains(&UiIntent::SetPage(0)));
        assert!(intents.contains(&UiIntent::SetFitToWidth(true)));
        assert!(intents.contains(&UiIntent::SetZoom(1.0)));
        assert!(intents.contains(&UiIntent::Undo));

        // Redo shortcut
        let redo_intents = run_shortcut_frame(
            &ctx,
            &vm,
            &mut local,
            vec![key_event(
                egui::Key::Z,
                egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
            )],
            false,
        );
        assert!(redo_intents.contains(&UiIntent::Redo));

        // U and R shortcuts on pending_reader_selection
        local.pending_reader_selection = Some(PendingReaderSelection {
            doc_id,
            page_idx: 1,
            norm_rect: NormRect::new(0.2, 0.2, 0.3, 0.1).unwrap(),
            anchor_screen_pos: egui::pos2(120.0, 200.0),
        });
        let u_intents = run_shortcut_frame(
            &ctx,
            &vm,
            &mut local,
            vec![key_event(egui::Key::U, egui::Modifiers::NONE)],
            false,
        );
        assert!(local.pending_reader_selection.is_none());
        assert!(u_intents.iter().any(|i| matches!(
            i,
            UiIntent::ExtractTextExcerpt {
                style: AnnotationStyle::Underline { .. },
                ..
            }
        )));

        local.pending_reader_selection = Some(PendingReaderSelection {
            doc_id,
            page_idx: 1,
            norm_rect: NormRect::new(0.2, 0.2, 0.3, 0.1).unwrap(),
            anchor_screen_pos: egui::pos2(120.0, 200.0),
        });
        local.region_caption_draft = "示意图".to_owned();
        let r_intents = run_shortcut_frame(
            &ctx,
            &vm,
            &mut local,
            vec![key_event(egui::Key::R, egui::Modifiers::NONE)],
            false,
        );
        assert!(local.pending_reader_selection.is_none());
        assert!(local.region_caption_draft.is_empty());
        assert!(r_intents.iter().any(|i| matches!(
            i,
            UiIntent::CropRegionExcerpt { caption, .. } if caption == "示意图"
        )));

        // Delete preserves children by default; Shift+Delete drops subtree
        let del_intents = run_shortcut_frame(
            &ctx,
            &vm,
            &mut local,
            vec![key_event(egui::Key::Delete, egui::Modifiers::NONE)],
            false,
        );
        assert!(del_intents.contains(&UiIntent::RemoveMindMapNode {
            node_id,
            reparent_children: true,
        }));

        let shift_del_intents = run_shortcut_frame(
            &ctx,
            &vm,
            &mut local,
            vec![key_event(egui::Key::Backspace, egui::Modifiers::SHIFT)],
            false,
        );
        assert!(shift_del_intents.contains(&UiIntent::RemoveMindMapNode {
            node_id,
            reparent_children: false,
        }));
    }

    fn key_release_event(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers,
        }
    }

    #[test]
    fn marginnote_mindmap_shortcuts_cover_color_group_hoist_links_detach_f2_nav_camera_space_and_esc_layers(
    ) {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::empty());

        let mut state = WorkspaceState::new();
        let ev_root = state
            .apply(Command::CreateStandaloneCard {
                title_or_excerpt: "根主题".to_owned(),
                note_markdown: String::new(),
                tags: Vec::new(),
                mindmap: Some(MindMapInsertSpec {
                    parent_id: None,
                    x: 0.0,
                    y: 0.0,
                }),
                now_ms: 1,
            })
            .unwrap();
        let root_card = match &ev_root[0] {
            DomainEvent::CardCreated(c) => c.id,
            _ => unreachable!(),
        };
        let root_node = match &ev_root[1] {
            DomainEvent::MindMapNodeCreated(n) => n.id,
            _ => unreachable!(),
        };

        let ev_child_a = state
            .apply(Command::CreateStandaloneCard {
                title_or_excerpt: "分支甲".to_owned(),
                note_markdown: String::new(),
                tags: Vec::new(),
                mindmap: Some(MindMapInsertSpec {
                    parent_id: Some(root_node),
                    x: 280.0,
                    y: 0.0,
                }),
                now_ms: 2,
            })
            .unwrap();
        let child_a_card = match &ev_child_a[0] {
            DomainEvent::CardCreated(c) => c.id,
            _ => unreachable!(),
        };
        let child_a_node = match &ev_child_a[1] {
            DomainEvent::MindMapNodeCreated(n) => n.id,
            _ => unreachable!(),
        };

        let ev_child_b = state
            .apply(Command::CreateStandaloneCard {
                title_or_excerpt: "分支乙".to_owned(),
                note_markdown: String::new(),
                tags: Vec::new(),
                mindmap: Some(MindMapInsertSpec {
                    parent_id: Some(root_node),
                    x: 280.0,
                    y: 120.0,
                }),
                now_ms: 3,
            })
            .unwrap();
        let child_b_node = match &ev_child_b[1] {
            DomainEvent::MindMapNodeCreated(n) => n.id,
            _ => unreachable!(),
        };

        let forest = ForestIndex::rebuild(state.snapshot());
        let links = LinkIndex::rebuild(state.snapshot());
        let empty_region_tex = std::collections::HashMap::new();
        let empty_doc_exists = std::collections::HashMap::new();
        let empty_page_tex = std::collections::HashMap::new();
        let vm = UiViewModel {
            snapshot: state.snapshot(),
            forest: &forest,
            link_index: &links,
            active_doc_id: None,
            active_page_idx: 0,
            active_page_size_pt: None,
            active_doc_page_sizes_pt: &[],
            fit_to_width: true,
            zoom: 1.0,
            active_page_texture: None,
            active_page_textures: &empty_page_tex,
            region_preview: None,
            card_region_textures: &empty_region_tex,
            doc_path_exists: &empty_doc_exists,
            vault_dir_name: None,
            vault_dir_path: None,
            scroll_to_target: None,
            focused_anchor_id: None,
            selected_card_id: Some(root_card),
            selected_node_id: Some(root_node),
            focus_mindmap_node_request: None,
            can_undo: true,
            can_redo: false,
            backend_status: "hayro",
            status_message: None,
            status_undoable: false,
        };

        let mut local = UiLocalState::new();
        assert!(local.show_mindmap_links);

        // 1-5 semantic color shortcuts (multi-selection)
        local.selected_node_ids.insert(root_node);
        local.selected_node_ids.insert(child_a_node);
        let color_intents = run_shortcut_frame(
            &ctx,
            &vm,
            &mut local,
            vec![key_event(egui::Key::Num3, egui::Modifiers::NONE)],
            false,
        );
        assert!(color_intents.iter().any(|i| matches!(
            i,
            UiIntent::SetCardsColor { card_ids, color: AnnotationColor::Blue }
                if card_ids.len() == 2 && card_ids.contains(&root_card) && card_ids.contains(&child_a_card)
        )));

        // Ctrl+G groups selected nodes
        let group_intents = run_shortcut_frame(
            &ctx,
            &vm,
            &mut local,
            vec![key_event(egui::Key::G, egui::Modifiers::COMMAND)],
            false,
        );
        assert!(group_intents.iter().any(|i| matches!(
            i,
            UiIntent::GroupMindMapNodes { node_ids, group_title }
                if node_ids.len() == 2 && group_title == "新分组"
        )));

        // Multi-selection Delete & Shift+Delete emit BatchRemoveMindMapNodes
        let batch_del = run_shortcut_frame(
            &ctx,
            &vm,
            &mut local,
            vec![key_event(egui::Key::Delete, egui::Modifiers::NONE)],
            false,
        );
        assert!(batch_del.iter().any(|i| matches!(
            i,
            UiIntent::BatchRemoveMindMapNodes { node_ids, cascade: false } if node_ids.len() == 2
        )));
        let batch_del_cascade = run_shortcut_frame(
            &ctx,
            &vm,
            &mut local,
            vec![key_event(egui::Key::Backspace, egui::Modifiers::SHIFT)],
            false,
        );
        assert!(batch_del_cascade.iter().any(|i| matches!(
            i,
            UiIntent::BatchRemoveMindMapNodes { node_ids, cascade: true } if node_ids.len() == 2
        )));

        // Ctrl+L toggles dashed links; Ctrl+Shift+F toggles hoist; Ctrl+Shift+D detaches
        let toggle_intents = run_shortcut_frame(
            &ctx,
            &vm,
            &mut local,
            vec![
                key_event(egui::Key::L, egui::Modifiers::COMMAND),
                key_event(
                    egui::Key::F,
                    egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                ),
                key_event(
                    egui::Key::D,
                    egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                ),
            ],
            false,
        );
        assert!(!local.show_mindmap_links);
        assert_eq!(local.hoist_root_node_id, Some(root_node));
        assert!(local.pending_fit_to_view);
        assert!(toggle_intents.contains(&UiIntent::DetachMindMapNode { node_id: root_node }));

        // Ctrl+0 triggers fit-to-view; Ctrl+1 resets canvas zoom to 100%
        local.pending_fit_to_view = false;
        local.canvas_zoom = 1.75;
        let _ = run_shortcut_frame(
            &ctx,
            &vm,
            &mut local,
            vec![key_event(egui::Key::Num0, egui::Modifiers::COMMAND)],
            false,
        );
        assert!(local.pending_fit_to_view);
        let _ = run_shortcut_frame(
            &ctx,
            &vm,
            &mut local,
            vec![key_event(egui::Key::Num1, egui::Modifiers::COMMAND)],
            false,
        );
        assert!((local.canvas_zoom - 1.0).abs() < 1e-6);

        // Space short tap toggles collapse, whereas Space + drag suppresses collapse
        let _ = run_shortcut_frame(
            &ctx,
            &vm,
            &mut local,
            vec![key_event(egui::Key::Space, egui::Modifiers::NONE)],
            false,
        );
        assert!(local.space_pressed_for_tap);
        let tap_intents = run_shortcut_frame(
            &ctx,
            &vm,
            &mut local,
            vec![key_release_event(egui::Key::Space, egui::Modifiers::NONE)],
            false,
        );
        assert!(tap_intents.contains(&UiIntent::ToggleMindMapNodeCollapse { node_id: root_node }));

        let _ = run_shortcut_frame(
            &ctx,
            &vm,
            &mut local,
            vec![key_event(egui::Key::Space, egui::Modifiers::NONE)],
            false,
        );
        local.space_dragged = true;
        let drag_release_intents = run_shortcut_frame(
            &ctx,
            &vm,
            &mut local,
            vec![key_release_event(egui::Key::Space, egui::Modifiers::NONE)],
            false,
        );
        assert!(drag_release_intents.is_empty());

        // ArrowRight navigates from root to first child; ArrowDown navigates from child_a to child_b
        let nav_right = run_shortcut_frame(
            &ctx,
            &vm,
            &mut local,
            vec![key_event(egui::Key::ArrowRight, egui::Modifiers::NONE)],
            false,
        );
        assert!(nav_right.contains(&UiIntent::SelectMindMapNode(child_a_node)));

        let vm_child_a = UiViewModel {
            selected_node_id: Some(child_a_node),
            ..vm
        };
        let nav_down = run_shortcut_frame(
            &ctx,
            &vm_child_a,
            &mut local,
            vec![key_event(egui::Key::ArrowDown, egui::Modifiers::NONE)],
            false,
        );
        assert!(nav_down.contains(&UiIntent::SelectMindMapNode(child_b_node)));

        // F2 opens inline edit, and while inline_edit_node_id is Some, single-key shortcuts yield
        let _ = run_shortcut_frame(
            &ctx,
            &vm,
            &mut local,
            vec![key_event(egui::Key::F2, egui::Modifiers::NONE)],
            false,
        );
        assert_eq!(local.inline_edit_node_id, Some(root_node));
        assert_eq!(local.inline_edit_draft, "根主题");
        assert!(local.inline_edit_just_opened);

        let guarded = run_shortcut_frame(
            &ctx,
            &vm,
            &mut local,
            vec![
                key_event(egui::Key::Num1, egui::Modifiers::NONE),
                key_event(egui::Key::Delete, egui::Modifiers::NONE),
                key_event(egui::Key::ArrowRight, egui::Modifiers::NONE),
            ],
            false,
        );
        assert!(
            guarded.is_empty(),
            "inline edit mode must guard mindmap shortcuts: {guarded:?}"
        );

        // Layered Esc priority: inline_edit -> hoist -> multi-selection -> inspector
        local.hoist_root_node_id = Some(root_node);
        local.selected_node_ids.clear();
        local.selected_node_ids.insert(root_node);
        local.selected_node_ids.insert(child_a_node);
        local.inspector_open = true;

        let _ = run_shortcut_frame(
            &ctx,
            &vm,
            &mut local,
            vec![key_event(egui::Key::Escape, egui::Modifiers::NONE)],
            false,
        );
        assert!(local.inline_edit_node_id.is_none());
        assert_eq!(local.hoist_root_node_id, Some(root_node));

        let _ = run_shortcut_frame(
            &ctx,
            &vm,
            &mut local,
            vec![key_event(egui::Key::Escape, egui::Modifiers::NONE)],
            false,
        );
        assert!(local.hoist_root_node_id.is_none());
        assert_eq!(local.selected_node_ids.len(), 2);

        let _ = run_shortcut_frame(
            &ctx,
            &vm,
            &mut local,
            vec![key_event(egui::Key::Escape, egui::Modifiers::NONE)],
            false,
        );
        assert!(local.selected_node_ids.is_empty());
        assert!(local.inspector_open);

        let _ = run_shortcut_frame(
            &ctx,
            &vm,
            &mut local,
            vec![key_event(egui::Key::Escape, egui::Modifiers::NONE)],
            false,
        );
        assert!(!local.inspector_open);
    }
}
