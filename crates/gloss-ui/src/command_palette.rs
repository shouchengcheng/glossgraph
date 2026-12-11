//! Centered floating Cmd/Ctrl+K Command Palette & in-memory card/backlink quick launcher.

use gloss_core::{Card, Document, WorkspaceSnapshot};

use crate::theme;
use crate::view_model::{
    clamp_to_viewport, truncate_preview, UiIntent, UiLocalState, UiViewModel, VIEWPORT_CLAMP_MARGIN,
};

/// Maximum number of document entries displayed concurrently inside the Command Palette.
pub const MAX_PALETTE_DOCUMENTS: usize = 12;

/// Maximum number of card entries displayed concurrently inside the Command Palette.
pub const MAX_PALETTE_CARDS: usize = 12;

/// Built-in workspace command action inside the Command Palette.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuiltinPaletteAction {
    OpenPdf,
    AutoLayout,
    ToggleInspector,
    NewRootCard,
    ResetMindMapView,
    Undo,
    Redo,
}

/// Metadata for a filtered built-in command entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiltinPaletteCommand {
    pub action: BuiltinPaletteAction,
    pub label: &'static str,
    pub shortcut_hint: &'static str,
    pub enabled: bool,
}

const ALL_BUILTIN_COMMANDS: &[(BuiltinPaletteAction, &str, &str)] = &[
    (BuiltinPaletteAction::OpenPdf, "导入文档", "Ctrl+O"),
    (BuiltinPaletteAction::AutoLayout, "脑图自动排版", ""),
    (
        BuiltinPaletteAction::ToggleInspector,
        "切换卡片检查器",
        "Ctrl+I",
    ),
    (BuiltinPaletteAction::NewRootCard, "新建脑图根节点", "Enter"),
    (
        BuiltinPaletteAction::ResetMindMapView,
        "重置脑图视图",
        "Ctrl+0",
    ),
    (BuiltinPaletteAction::Undo, "撤销", "Ctrl+Z"),
    (BuiltinPaletteAction::Redo, "重做", "Ctrl+Shift+Z"),
];

/// Filters built-in Chinese workspace commands by case-insensitive substring match.
#[must_use]
pub fn filter_builtin_commands(
    query: &str,
    can_undo: bool,
    can_redo: bool,
) -> Vec<BuiltinPaletteCommand> {
    let q = query.trim().to_lowercase();
    ALL_BUILTIN_COMMANDS
        .iter()
        .filter_map(|&(action, label, shortcut_hint)| {
            if !q.is_empty()
                && !label.to_lowercase().contains(&q)
                && !shortcut_hint.to_lowercase().contains(&q)
            {
                return None;
            }
            let enabled = match action {
                BuiltinPaletteAction::Undo => can_undo,
                BuiltinPaletteAction::Redo => can_redo,
                _ => true,
            };
            Some(BuiltinPaletteCommand {
                action,
                label,
                shortcut_hint,
                enabled,
            })
        })
        .collect()
}

/// Filters indexed workspace documents in `snapshot` by title, relative path, file path, or format badge.
#[must_use]
pub fn filter_palette_documents<'a>(
    snapshot: &'a WorkspaceSnapshot,
    query: &str,
    limit: usize,
) -> Vec<&'a Document> {
    let q = query.trim().to_lowercase();
    let mut docs: Vec<&Document> = snapshot
        .documents
        .values()
        .filter(|doc| {
            if q.is_empty() {
                return true;
            }
            doc.title.to_lowercase().contains(&q)
                || doc
                    .relative_path
                    .as_deref()
                    .is_some_and(|p| p.to_lowercase().contains(&q))
                || doc.file_path.to_lowercase().contains(&q)
                || doc.format.badge_label().to_lowercase().contains(&q)
        })
        .collect();
    docs.sort_by(|a, b| a.title.cmp(&b.title).then_with(|| a.id.cmp(&b.id)));
    docs.truncate(limit);
    docs
}

/// Filters in-memory cards in `snapshot` by excerpt, Markdown note, or tags (no disk/FTS5 I/O).
#[must_use]
pub fn filter_palette_cards<'a>(
    snapshot: &'a WorkspaceSnapshot,
    query: &str,
    limit: usize,
) -> Vec<&'a Card> {
    let q = query.trim().to_lowercase();
    snapshot
        .cards
        .values()
        .filter(|card| {
            if q.is_empty() {
                return true;
            }
            card.display_label().to_lowercase().contains(&q)
                || card.seq_label().to_lowercase().contains(&q)
                || card.excerpt_text.to_lowercase().contains(&q)
                || card.note_markdown.to_lowercase().contains(&q)
                || card.tags.iter().any(|t| t.to_lowercase().contains(&q))
        })
        .take(limit)
        .collect()
}

fn execute_builtin_action(
    action: BuiltinPaletteAction,
    local: &mut UiLocalState,
    intents: &mut Vec<UiIntent>,
) {
    match action {
        BuiltinPaletteAction::OpenPdf => intents.push(UiIntent::RequestOpenDocumentDialog),
        BuiltinPaletteAction::AutoLayout => intents.push(UiIntent::AutoLayoutMindMap),
        BuiltinPaletteAction::ToggleInspector => local.inspector_open = !local.inspector_open,
        BuiltinPaletteAction::NewRootCard => intents.push(UiIntent::CreateStandaloneCard {
            title_or_excerpt: "新根卡片".to_owned(),
            parent_node_id: None,
        }),
        BuiltinPaletteAction::ResetMindMapView => local.reset_view(),
        BuiltinPaletteAction::Undo => intents.push(UiIntent::Undo),
        BuiltinPaletteAction::Redo => intents.push(UiIntent::Redo),
    }
    local.command_palette_open = false;
}

fn select_card_from_palette(
    card: &Card,
    vm: &UiViewModel<'_>,
    local: &mut UiLocalState,
    intents: &mut Vec<UiIntent>,
) {
    intents.push(UiIntent::SelectCard(card.id));
    if let Some(node) = vm
        .snapshot
        .mindmap_nodes
        .values()
        .find(|n| n.card_id == card.id)
    {
        intents.push(UiIntent::SelectMindMapNode(node.id));
    }
    local.inspector_open = true;
    local.command_palette_open = false;
}

/// Renders the centered floating Command Palette when `local.command_palette_open` is `true`.
pub fn render_command_palette(
    ctx: &egui::Context,
    vm: &UiViewModel<'_>,
    local: &mut UiLocalState,
    intents: &mut Vec<UiIntent>,
) {
    if !local.command_palette_open {
        return;
    }

    let documents = filter_palette_documents(
        vm.snapshot,
        &local.command_palette_query,
        MAX_PALETTE_DOCUMENTS,
    );
    let cards = filter_palette_cards(vm.snapshot, &local.command_palette_query, MAX_PALETTE_CARDS);
    let commands = filter_builtin_commands(&local.command_palette_query, vm.can_undo, vm.can_redo);
    let total_items = documents.len() + cards.len() + commands.len();

    if total_items == 0 {
        local.command_palette_selected_idx = 0;
    } else if local.command_palette_selected_idx >= total_items {
        local.command_palette_selected_idx = total_items - 1;
    }

    let (arrow_up, arrow_down, enter_pressed, shift_held) = ctx.input(|i| {
        let mut up = false;
        let mut down = false;
        let mut enter = false;
        let mut shift = i.modifiers.shift;
        for event in &i.events {
            if let egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = event
            {
                match *key {
                    egui::Key::ArrowUp => up = true,
                    egui::Key::ArrowDown => down = true,
                    egui::Key::Enter => {
                        enter = true;
                        shift |= modifiers.shift;
                    }
                    _ => {}
                }
            }
        }
        (up, down, enter, shift)
    });

    if total_items > 0 {
        if arrow_up {
            local.command_palette_selected_idx = if local.command_palette_selected_idx == 0 {
                total_items - 1
            } else {
                local.command_palette_selected_idx - 1
            };
        } else if arrow_down {
            local.command_palette_selected_idx =
                (local.command_palette_selected_idx + 1) % total_items;
        }
    }

    if enter_pressed && total_items > 0 {
        let idx = local.command_palette_selected_idx;
        if idx < documents.len() {
            let doc = documents[idx];
            intents.push(UiIntent::SelectDocument(doc.id));
            local.command_palette_open = false;
            return;
        } else if idx < documents.len() + cards.len() {
            let card = cards[idx - documents.len()];
            if shift_held {
                if let Some(source_id) = vm.selected_card_id.filter(|&sid| sid != card.id) {
                    intents.push(UiIntent::CreateCardLink {
                        source_id,
                        target_id: card.id,
                        label: None,
                    });
                    local.command_palette_open = false;
                    return;
                }
            }
            select_card_from_palette(card, vm, local, intents);
            return;
        } else {
            let cmd = commands[idx - documents.len() - cards.len()];
            if cmd.enabled {
                execute_builtin_action(cmd.action, local, intents);
                return;
            }
        }
    }

    let viewport = ctx.content_rect();
    let palette_w = (viewport.width() - theme::SPACE_XL).clamp(280.0, theme::COMMAND_PALETTE_WIDTH);
    let area_id = egui::Id::unique("gloss_command_palette");
    let est_h = ctx
        .memory(|m| m.area_rect(area_id))
        .map_or(360.0, |r| r.height());
    let desired = egui::Rect::from_min_size(
        egui::pos2(
            viewport.center().x - palette_w * 0.5,
            viewport.min.y + theme::COMMAND_PALETTE_TOP_OFFSET,
        ),
        egui::vec2(palette_w, est_h),
    );
    let clamped = clamp_to_viewport(desired, viewport, VIEWPORT_CLAMP_MARGIN);
    let safe_viewport = clamp_to_viewport(viewport, viewport, VIEWPORT_CLAMP_MARGIN);

    let area_resp = egui::Area::new(area_id)
        .order(egui::Order::Foreground)
        .fixed_pos(clamped.min)
        .constrain_to(safe_viewport)
        .show(ctx, |ui| {
            ui.set_width(clamped.width());
            theme::floating_pill_frame().show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.set_width((clamped.width() - theme::SPACE_XL).max(200.0));

                    let input_id = egui::Id::unique("gloss_command_palette_input");
                    let search_resp = ui.add(
                        egui::TextEdit::singleline(&mut local.command_palette_query)
                            .id(input_id)
                            .desired_width(f32::INFINITY)
                            .hint_text(
                                "搜索文档、卡片或执行命令…（Enter 打开/跳转 · Shift+Enter 链接当前卡片）",
                            ),
                    );
                    if !search_resp.has_focus() {
                        search_resp.request_focus();
                    }
                    if search_resp.changed() {
                        local.command_palette_selected_idx = 0;
                    }

                    ui.add_space(theme::SPACE_XS);
                    ui.add(egui::Separator::default().horizontal());

                    let max_scroll_h = (safe_viewport.height() - 120.0).clamp(120.0, 320.0);
                    egui::ScrollArea::vertical()
                        .id_salt("gloss_command_palette_scroll")
                        .max_height(max_scroll_h)
                        .show(ui, |ui| {
                        if !documents.is_empty() {
                            ui.label(
                                egui::RichText::new("文档")
                                    .size(theme::FONT_CAPTION)
                                    .color(theme::TEXT_TERTIARY),
                            );
                            for (offset, doc) in documents.iter().enumerate() {
                                let is_selected = local.command_palette_selected_idx == offset;
                                let path_ok = vm
                                    .doc_path_exists
                                    .get(&doc.id)
                                    .copied()
                                    .unwrap_or(true);
                                ui.horizontal(|ui| {
                                    egui::Frame::NONE
                                        .fill(theme::SURFACE_SECONDARY)
                                        .corner_radius(theme::corner_sm())
                                        .stroke(egui::Stroke::new(1.0, theme::BORDER_STRONG))
                                        .inner_margin(egui::Margin::symmetric(
                                            theme::SPACE_XS as i8,
                                            1,
                                        ))
                                        .show(ui, |ui| {
                                            ui.label(
                                                egui::RichText::new(doc.format.badge_label())
                                                    .size(theme::FONT_CAPTION)
                                                    .color(theme::ACCENT)
                                                    .strong(),
                                            );
                                        });

                                    let row_label = match doc
                                        .relative_path
                                        .as_deref()
                                        .filter(|p| !p.trim().is_empty())
                                    {
                                        Some(rel) => format!(
                                            "{}  ·  {}",
                                            truncate_preview(&doc.title, 22),
                                            truncate_preview(rel, 20)
                                        ),
                                        None => truncate_preview(&doc.title, 32),
                                    };
                                    if ui
                                        .add(egui::Button::selectable(is_selected, row_label))
                                        .clicked()
                                    {
                                        intents.push(UiIntent::SelectDocument(doc.id));
                                        local.command_palette_open = false;
                                    }

                                    if !path_ok {
                                        ui.label(
                                            egui::RichText::new("缺失")
                                                .size(theme::FONT_CAPTION)
                                                .color(theme::STATUS_WARNING),
                                        );
                                    }
                                });
                            }
                            ui.add_space(theme::SPACE_XS);
                        }

                        if !cards.is_empty() {
                            ui.label(
                                egui::RichText::new("卡片")
                                    .size(theme::FONT_CAPTION)
                                    .color(theme::TEXT_TERTIARY),
                            );
                            for (offset, card) in cards.iter().enumerate() {
                                let idx = documents.len() + offset;
                                let is_selected = local.command_palette_selected_idx == idx;
                                let in_deg = vm.link_index.in_degree(card.id);
                                let title = match card.custom_title_trimmed() {
                                    Some(custom) => format!(
                                        "{} {}",
                                        card.seq_label(),
                                        truncate_preview(custom, 24)
                                    ),
                                    None => {
                                        let excerpt = truncate_preview(&card.excerpt_text, 24);
                                        if excerpt.is_empty() {
                                            card.display_label()
                                        } else {
                                            format!("{} {}", card.seq_label(), excerpt)
                                        }
                                    }
                                };

                                ui.horizontal(|ui| {
                                    let row_label = format!("{title}  ·  {in_deg} 反链");
                                    if ui
                                        .add(egui::Button::selectable(is_selected, row_label))
                                        .clicked()
                                    {
                                        select_card_from_palette(card, vm, local, intents);
                                    }

                                    if let Some(source_id) =
                                        vm.selected_card_id.filter(|&sid| sid != card.id)
                                    {
                                        if ui
                                            .small_button("双链")
                                            .on_hover_text("链接当前选中卡片 (Shift+Enter)")
                                            .clicked()
                                        {
                                            intents.push(UiIntent::CreateCardLink {
                                                source_id,
                                                target_id: card.id,
                                                label: None,
                                            });
                                            local.command_palette_open = false;
                                        }
                                    }
                                });
                            }
                            ui.add_space(theme::SPACE_XS);
                        }

                        if !commands.is_empty() {
                            ui.label(
                                egui::RichText::new("命令")
                                    .size(theme::FONT_CAPTION)
                                    .color(theme::TEXT_TERTIARY),
                            );
                            for (offset, cmd) in commands.iter().enumerate() {
                                let idx = documents.len() + cards.len() + offset;
                                let is_selected = local.command_palette_selected_idx == idx;
                                let label = if cmd.shortcut_hint.is_empty() {
                                    cmd.label.to_owned()
                                } else {
                                    format!("{}   [{}]", cmd.label, cmd.shortcut_hint)
                                };
                                let resp = ui.add_enabled(
                                    cmd.enabled,
                                    egui::Button::selectable(is_selected, label),
                                );
                                if resp.clicked() {
                                    execute_builtin_action(cmd.action, local, intents);
                                }
                            }
                        }

                        if documents.is_empty() && cards.is_empty() && commands.is_empty() {
                            ui.label(
                                egui::RichText::new("未找到匹配的文档、卡片或命令")
                                    .size(theme::FONT_BODY)
                                    .color(theme::TEXT_SECONDARY),
                            );
                        }
                        });
                });
            });
        });

    if area_resp.response.clicked_elsewhere() {
        local.command_palette_open = false;
    }
}

#[cfg(test)]
mod tests {
    use gloss_core::{Command, DomainEvent, WorkspaceState};
    use gloss_graph::{ForestIndex, LinkIndex};

    use super::*;

    #[test]
    fn command_palette_filters_chinese_commands_and_cards() {
        let cmds_all = filter_builtin_commands("", false, true);
        assert_eq!(cmds_all.len(), 7);
        assert!(
            !cmds_all
                .iter()
                .find(|c| c.action == BuiltinPaletteAction::Undo)
                .unwrap()
                .enabled
        );
        assert!(
            cmds_all
                .iter()
                .find(|c| c.action == BuiltinPaletteAction::Redo)
                .unwrap()
                .enabled
        );

        let cmds_layout = filter_builtin_commands("排版", true, true);
        assert_eq!(cmds_layout.len(), 1);
        assert_eq!(cmds_layout[0].label, "脑图自动排版");

        let mut state = WorkspaceState::new();
        let ev_a = state
            .apply(Command::CreateStandaloneCard {
                title_or_excerpt: "线性一致性模型".to_owned(),
                note_markdown: "分布式共识核心约束".to_owned(),
                tags: vec!["分布式".to_owned()],
                mindmap: None,
                now_ms: 1,
            })
            .unwrap();
        let card_a = match &ev_a[0] {
            DomainEvent::CardCreated(c) => c.id,
            _ => unreachable!(),
        };
        let _ = state
            .apply(Command::CreateStandaloneCard {
                title_or_excerpt: "B+树索引页结构".to_owned(),
                note_markdown: "存储引擎章节".to_owned(),
                tags: vec!["数据库".to_owned()],
                mindmap: None,
                now_ms: 2,
            })
            .unwrap();

        let hit_note = filter_palette_cards(state.snapshot(), "共识", MAX_PALETTE_CARDS);
        assert_eq!(hit_note.len(), 1);
        assert_eq!(hit_note[0].id, card_a);

        let hit_tag = filter_palette_cards(state.snapshot(), "数据库", MAX_PALETTE_CARDS);
        assert_eq!(hit_tag.len(), 1);
    }

    #[test]
    fn command_palette_renders_and_triggers_quick_link_on_shift_enter() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::empty());

        let mut state = WorkspaceState::new();
        let ev_a = state
            .apply(Command::CreateStandaloneCard {
                title_or_excerpt: "源卡片".to_owned(),
                note_markdown: String::new(),
                tags: Vec::new(),
                mindmap: None,
                now_ms: 1,
            })
            .unwrap();
        let card_a = match &ev_a[0] {
            DomainEvent::CardCreated(c) => c.id,
            _ => unreachable!(),
        };
        let ev_b = state
            .apply(Command::CreateStandaloneCard {
                title_or_excerpt: "目标双链卡片".to_owned(),
                note_markdown: String::new(),
                tags: Vec::new(),
                mindmap: None,
                now_ms: 2,
            })
            .unwrap();
        let card_b = match &ev_b[0] {
            DomainEvent::CardCreated(c) => c.id,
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
            selected_card_id: Some(card_a),
            selected_node_id: None,
            focus_mindmap_node_request: None,
            can_undo: false,
            can_redo: false,
            backend_status: "纯Rust回退",
            status_message: None,
            status_undoable: false,
        };

        let mut local = UiLocalState::new();
        local.command_palette_open = true;
        local.command_palette_query = "目标双链".to_owned();

        let mut intents = Vec::new();
        let out = ctx.run_pass(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    egui::vec2(1280.0, 800.0),
                )),
                events: vec![egui::Event::Key {
                    key: egui::Key::Enter,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::SHIFT,
                }],
                ..Default::default()
            },
            |ctx| render_command_palette(ctx, &vm, &mut local, &mut intents),
        );
        out.drop_without_applying_deltas();

        assert!(!local.command_palette_open);
        assert!(intents.contains(&UiIntent::CreateCardLink {
            source_id: card_a,
            target_id: card_b,
            label: None,
        }));
    }

    #[test]
    fn command_palette_indexes_documents_with_format_badges_and_opens_on_enter() {
        use gloss_core::{DocumentFingerprint, DocumentFormat};

        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::empty());

        let mut state = WorkspaceState::new();
        let md_ev = state
            .apply(Command::RegisterDocument {
                doc_id: None,
                title: "架构设计笔记".to_owned(),
                file_path: "/vault/notes/arch.md".to_owned(),
                relative_path: Some("notes/arch.md".to_owned()),
                format: DocumentFormat::Markdown,
                page_count: 3,
                fingerprint: DocumentFingerprint {
                    file_size: 512,
                    head_tail_blake3: "md_hash".to_owned(),
                },
                now_ms: 1,
            })
            .unwrap();
        let md_doc_id = match &md_ev[0] {
            DomainEvent::DocumentRegistered(d) => d.id,
            _ => unreachable!(),
        };
        let epub_ev = state
            .apply(Command::RegisterDocument {
                doc_id: None,
                title: "系统精读电子书".to_owned(),
                file_path: "/vault/books/sys.epub".to_owned(),
                relative_path: Some("books/sys.epub".to_owned()),
                format: DocumentFormat::Epub,
                page_count: 18,
                fingerprint: DocumentFingerprint {
                    file_size: 4096,
                    head_tail_blake3: "epub_hash".to_owned(),
                },
                now_ms: 2,
            })
            .unwrap();
        let epub_doc_id = match &epub_ev[0] {
            DomainEvent::DocumentRegistered(d) => d.id,
            _ => unreachable!(),
        };

        // Filter by format badge label ("EPUB") and by relative path ("notes/arch")
        let epub_hits = filter_palette_documents(state.snapshot(), "epub", MAX_PALETTE_DOCUMENTS);
        assert_eq!(epub_hits.len(), 1);
        assert_eq!(epub_hits[0].id, epub_doc_id);
        assert_eq!(epub_hits[0].format.badge_label(), "EPUB");

        let md_hits =
            filter_palette_documents(state.snapshot(), "notes/arch", MAX_PALETTE_DOCUMENTS);
        assert_eq!(md_hits.len(), 1);
        assert_eq!(md_hits[0].id, md_doc_id);
        assert_eq!(md_hits[0].format.badge_label(), "MD");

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
            vault_dir_name: Some("vault"),
            vault_dir_path: Some("/vault"),
            scroll_to_target: None,
            focused_anchor_id: None,
            selected_card_id: None,
            selected_node_id: None,
            focus_mindmap_node_request: None,
            can_undo: false,
            can_redo: false,
            backend_status: "hayro",
            status_message: None,
            status_undoable: false,
        };

        let mut local = UiLocalState::new();
        local.command_palette_open = true;
        local.command_palette_query = "EPUB".to_owned();

        let mut intents = Vec::new();
        let out = ctx.run_pass(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    egui::vec2(1280.0, 800.0),
                )),
                events: vec![egui::Event::Key {
                    key: egui::Key::Enter,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ctx| render_command_palette(ctx, &vm, &mut local, &mut intents),
        );
        out.drop_without_applying_deltas();

        assert!(
            !local.command_palette_open,
            "pressing Enter on a document must close the palette"
        );
        assert!(
            intents.contains(&UiIntent::SelectDocument(epub_doc_id)),
            "pressing Enter on a document must emit SelectDocument, got {intents:?}"
        );
    }
}
