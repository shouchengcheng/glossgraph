//! Centralized single-hand PC keyboard shortcut parser with IME/text-input focus guard.

use gloss_core::AnnotationStyle;

use crate::view_model::{UiIntent, UiLocalState, UiViewModel};

/// Processes global workspace keyboard shortcuts and emits pure [`UiIntent`]s or local view updates.
///
/// When any text input has keyboard focus (`ctx.egui_wants_keyboard_input()`), only `Esc`
/// (layered cancel) and `Cmd/Ctrl + K` (toggle command palette) are intercepted; all other
/// shortcuts yield cleanly to Chinese IME / Markdown input.
pub fn process_global_shortcuts(
    ctx: &egui::Context,
    vm: &UiViewModel<'_>,
    local: &mut UiLocalState,
    intents: &mut Vec<UiIntent>,
) {
    let wants_text_input = ctx.egui_wants_keyboard_input();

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
        if local.command_palette_open {
            local.command_palette_open = false;
        } else if local.pending_reader_selection.is_some() {
            local.pending_reader_selection = None;
        } else if local.reparent_source_node_id.is_some() {
            local.reparent_source_node_id = None;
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

    if wants_text_input || local.command_palette_open {
        return;
    }

    let snapshot = ctx.input(|i| {
        let mut snap = ShortcutSnapshot::default();
        for event in &i.events {
            let egui::Event::Key {
                key,
                pressed: true,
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

            match *key {
                egui::Key::I if cmd_only => snap.cmd_i = true,
                egui::Key::O if cmd_only => snap.cmd_o = true,
                egui::Key::Z if cmd_shift => snap.cmd_redo = true,
                egui::Key::Y if cmd_only => snap.cmd_redo = true,
                egui::Key::Z if cmd_only => snap.cmd_undo = true,
                egui::Key::Num0 if cmd_only => snap.cmd_reset_zoom = true,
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

    if snapshot.cmd_reset_zoom {
        if vm.active_doc_id.is_some() {
            intents.push(UiIntent::SetFitToWidth(true));
            intents.push(UiIntent::SetZoom(1.0));
        }
        local.reset_view();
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
        if let Some(node_id) = valid_selected_node {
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
    cmd_redo: bool,
    cmd_undo: bool,
    cmd_reset_zoom: bool,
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
        let vm = UiViewModel {
            snapshot: state.snapshot(),
            forest: &forest,
            link_index: &links,
            active_doc_id: Some(doc_id),
            active_page_idx: 1,
            active_page_size_pt: Some([595.0, 842.0]),
            fit_to_width: true,
            zoom: 1.5,
            active_page_texture: None,
            region_preview: None,
            focused_anchor_id: None,
            selected_card_id: Some(card_id),
            selected_node_id: Some(node_id),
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
}
