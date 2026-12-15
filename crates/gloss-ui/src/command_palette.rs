//! Centered floating Cmd/Ctrl+K Command Palette & in-memory card/backlink quick launcher.

use gloss_core::{fuzzy_match_query, Card, Document, WorkspaceSnapshot};

use crate::theme;
use crate::view_model::{
    clamp_to_viewport, truncate_preview, UiIntent, UiLocalState, UiViewModel, VIEWPORT_CLAMP_MARGIN,
};

/// Maximum number of document entries displayed concurrently inside the Command Palette.
pub const MAX_PALETTE_DOCUMENTS: usize = 12;

/// Maximum number of card entries displayed concurrently inside the Command Palette.
pub const MAX_PALETTE_CARDS: usize = 12;

/// Maximum fraction of viewport height the Command Palette is allowed to occupy.
pub const COMMAND_PALETTE_MAX_HEIGHT_RATIO: f32 = 0.60;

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
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltinPaletteCommand {
    pub action: BuiltinPaletteAction,
    pub label: &'static str,
    pub shortcut_hint: &'static str,
    pub enabled: bool,
    pub score: u32,
    pub label_indices: Vec<u32>,
}

/// Fuzzy-matched document entry with relevance score and matched `char` indices into `doc.title`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchedPaletteDocument<'a> {
    pub doc: &'a Document,
    pub score: u32,
    pub title_indices: Vec<u32>,
}

/// Fuzzy-matched card entry with relevance score and matched `char` indices into its display label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchedPaletteCard<'a> {
    pub card: &'a Card,
    pub score: u32,
    pub display_label: String,
    pub label_indices: Vec<u32>,
}

const ALL_BUILTIN_COMMANDS: &[(BuiltinPaletteAction, &str, &str)] = &[
    (BuiltinPaletteAction::OpenPdf, "导入文档", "C-x C-f"),
    (BuiltinPaletteAction::AutoLayout, "脑图自动排版", "C-c r"),
    (
        BuiltinPaletteAction::ToggleInspector,
        "切换卡片检查器",
        "C-x 0",
    ),
    (BuiltinPaletteAction::NewRootCard, "新建脑图根节点", "Enter"),
    (
        BuiltinPaletteAction::ResetMindMapView,
        "重置脑图视图",
        "C-l",
    ),
    (BuiltinPaletteAction::Undo, "撤销", "C-/"),
    (BuiltinPaletteAction::Redo, "重做", "C-S-/"),
];

/// Builds an [`egui::text::LayoutJob`] that highlights characters at `matched_char_indices`
/// using `theme::ACCENT` and renders all other characters with `base_color`.
#[must_use]
pub fn build_highlighted_layout_job(
    text: &str,
    matched_char_indices: &[u32],
    suffix: Option<&str>,
    base_color: egui::Color32,
    font_size: f32,
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let normal_fmt = egui::TextFormat::simple(egui::FontId::proportional(font_size), base_color);
    let highlight_fmt =
        egui::TextFormat::simple(egui::FontId::proportional(font_size), theme::ACCENT);

    let mut run = String::new();
    let mut run_highlighted = false;
    let mut match_cursor = 0usize;

    for (char_idx, ch) in text.chars().enumerate() {
        while match_cursor < matched_char_indices.len()
            && (matched_char_indices[match_cursor] as usize) < char_idx
        {
            match_cursor += 1;
        }
        let is_hit = match_cursor < matched_char_indices.len()
            && (matched_char_indices[match_cursor] as usize) == char_idx;

        if run.is_empty() {
            run_highlighted = is_hit;
        } else if is_hit != run_highlighted {
            job.append(
                &run,
                0.0,
                if run_highlighted {
                    highlight_fmt.clone()
                } else {
                    normal_fmt.clone()
                },
            );
            run.clear();
            run_highlighted = is_hit;
        }
        run.push(ch);
    }

    if !run.is_empty() {
        job.append(
            &run,
            0.0,
            if run_highlighted {
                highlight_fmt
            } else {
                normal_fmt
            },
        );
    }

    if let Some(extra) = suffix {
        if !extra.is_empty() {
            job.append(
                extra,
                0.0,
                egui::TextFormat::simple(
                    egui::FontId::proportional(font_size),
                    theme::TEXT_SECONDARY,
                ),
            );
        }
    }

    job
}

/// Computes `(desired_palette_height, max_scroll_height)` dynamically from visible section count
/// and total result items, strictly capped at `viewport_height * 0.60`.
#[must_use]
pub fn compute_command_palette_heights(
    viewport_height: f32,
    visible_sections: usize,
    total_items: usize,
) -> (f32, f32) {
    let safe_vh = if viewport_height.is_finite() && viewport_height > 0.0 {
        viewport_height
    } else {
        600.0
    };
    let cap_total_h = (safe_vh * COMMAND_PALETTE_MAX_HEIGHT_RATIO).max(1.0);
    let max_scroll_h = (safe_vh * COMMAND_PALETTE_MAX_HEIGHT_RATIO - 96.0).max(96.0);
    let header_chrome_h = 72.0;
    let desired_list_h = if total_items == 0 {
        32.0
    } else {
        (visible_sections as f32) * 22.0
            + (total_items as f32) * 28.0
            + (visible_sections.saturating_sub(1) as f32) * theme::SPACE_XS
    };
    let desired_total_h = (header_chrome_h + desired_list_h).min(cap_total_h);
    (desired_total_h, max_scroll_h)
}

/// Filters and ranks built-in Chinese workspace commands using pure-Rust fuzzy matching.
#[must_use]
pub fn filter_builtin_commands(
    query: &str,
    can_undo: bool,
    can_redo: bool,
) -> Vec<BuiltinPaletteCommand> {
    let mut ranked: Vec<(usize, BuiltinPaletteCommand)> = ALL_BUILTIN_COMMANDS
        .iter()
        .enumerate()
        .filter_map(|(orig_idx, &(action, label, shortcut_hint))| {
            let label_match = fuzzy_match_query(query, label);
            let hint_match = if shortcut_hint.is_empty() {
                None
            } else {
                fuzzy_match_query(query, shortcut_hint)
            };
            let best_score = match (&label_match, &hint_match) {
                (Some(a), Some(b)) => a.score.max(b.score),
                (Some(a), None) => a.score,
                (None, Some(b)) => b.score,
                (None, None) => return None,
            };
            let enabled = match action {
                BuiltinPaletteAction::Undo => can_undo,
                BuiltinPaletteAction::Redo => can_redo,
                _ => true,
            };
            Some((
                orig_idx,
                BuiltinPaletteCommand {
                    action,
                    label,
                    shortcut_hint,
                    enabled,
                    score: best_score,
                    label_indices: label_match.map(|m| m.indices).unwrap_or_default(),
                },
            ))
        })
        .collect();

    ranked.sort_by(|a, b| b.1.score.cmp(&a.1.score).then_with(|| a.0.cmp(&b.0)));
    ranked.into_iter().map(|(_, cmd)| cmd).collect()
}

/// Filters and ranks indexed workspace documents using pure-Rust fuzzy matching, returning
/// relevance scores and matched character indices for `doc.title`.
#[must_use]
pub fn filter_palette_documents_fuzzy<'a>(
    snapshot: &'a WorkspaceSnapshot,
    query: &str,
    limit: usize,
) -> Vec<MatchedPaletteDocument<'a>> {
    let mut docs: Vec<MatchedPaletteDocument<'a>> = snapshot
        .documents
        .values()
        .filter_map(|doc| {
            let title_match = fuzzy_match_query(query, &doc.title);
            let rel_match = doc
                .relative_path
                .as_deref()
                .and_then(|p| fuzzy_match_query(query, p));
            let path_match = fuzzy_match_query(query, &doc.file_path);
            let badge_match = fuzzy_match_query(query, doc.format.badge_label());

            let best_score = [
                title_match.as_ref().map(|m| {
                    if m.score > 0 {
                        m.score.saturating_add(32)
                    } else {
                        0
                    }
                }),
                rel_match.as_ref().map(|m| m.score),
                path_match.as_ref().map(|m| m.score),
                badge_match.as_ref().map(|m| m.score),
            ]
            .into_iter()
            .flatten()
            .max()?;

            Some(MatchedPaletteDocument {
                doc,
                score: best_score,
                title_indices: title_match.map(|m| m.indices).unwrap_or_default(),
            })
        })
        .collect();

    docs.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.doc.title.cmp(&b.doc.title))
            .then_with(|| a.doc.id.cmp(&b.doc.id))
    });
    docs.truncate(limit);
    docs
}

/// Filters indexed workspace documents in `snapshot` by fuzzy match on title, path, or format badge.
#[must_use]
pub fn filter_palette_documents<'a>(
    snapshot: &'a WorkspaceSnapshot,
    query: &str,
    limit: usize,
) -> Vec<&'a Document> {
    filter_palette_documents_fuzzy(snapshot, query, limit)
        .into_iter()
        .map(|m| m.doc)
        .collect()
}

fn format_card_palette_label(card: &Card) -> String {
    match card.custom_title_trimmed() {
        Some(custom) => format!("{} {}", card.seq_label(), truncate_preview(custom, 24)),
        None => {
            let excerpt = truncate_preview(&card.excerpt_text, 24);
            if excerpt.is_empty() {
                card.display_label()
            } else {
                format!("{} {}", card.seq_label(), excerpt)
            }
        }
    }
}

/// Filters and ranks in-memory cards using pure-Rust fuzzy matching across sequence label,
/// display label, excerpt, Markdown note, and tags (zero disk/FTS5 I/O).
#[must_use]
pub fn filter_palette_cards_fuzzy<'a>(
    snapshot: &'a WorkspaceSnapshot,
    query: &str,
    limit: usize,
) -> Vec<MatchedPaletteCard<'a>> {
    let mut cards: Vec<MatchedPaletteCard<'a>> = snapshot
        .cards
        .values()
        .filter_map(|card| {
            let display_label = format_card_palette_label(card);
            let display_match = fuzzy_match_query(query, &display_label);
            let seq_match = fuzzy_match_query(query, &card.seq_label());
            let raw_display_match = fuzzy_match_query(query, &card.display_label());
            let excerpt_match = fuzzy_match_query(query, &card.excerpt_text);
            let note_match = fuzzy_match_query(query, &card.note_markdown);
            let best_tag_score = card
                .tags
                .iter()
                .filter_map(|t| fuzzy_match_query(query, t).map(|m| m.score))
                .max();

            let best_score = [
                display_match.as_ref().map(|m| m.score),
                seq_match.as_ref().map(|m| m.score),
                raw_display_match.as_ref().map(|m| m.score),
                excerpt_match.as_ref().map(|m| m.score),
                note_match.as_ref().map(|m| m.score),
                best_tag_score,
            ]
            .into_iter()
            .flatten()
            .max()?;

            Some(MatchedPaletteCard {
                card,
                score: best_score,
                display_label,
                label_indices: display_match.map(|m| m.indices).unwrap_or_default(),
            })
        })
        .collect();

    cards.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| b.card.updated_at_ms.cmp(&a.card.updated_at_ms))
            .then_with(|| a.card.id.cmp(&b.card.id))
    });
    cards.truncate(limit);
    cards
}

/// Filters in-memory cards in `snapshot` by fuzzy match (no disk/FTS5 I/O).
#[must_use]
pub fn filter_palette_cards<'a>(
    snapshot: &'a WorkspaceSnapshot,
    query: &str,
    limit: usize,
) -> Vec<&'a Card> {
    filter_palette_cards_fuzzy(snapshot, query, limit)
        .into_iter()
        .map(|m| m.card)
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

    let documents = filter_palette_documents_fuzzy(
        vm.snapshot,
        &local.command_palette_query,
        MAX_PALETTE_DOCUMENTS,
    );
    let cards =
        filter_palette_cards_fuzzy(vm.snapshot, &local.command_palette_query, MAX_PALETTE_CARDS);
    let commands = filter_builtin_commands(&local.command_palette_query, vm.can_undo, vm.can_redo);
    let total_items = documents.len() + cards.len() + commands.len();
    let visible_sections = usize::from(!documents.is_empty())
        + usize::from(!cards.is_empty())
        + usize::from(!commands.is_empty());

    if total_items == 0 {
        local.command_palette_selected_idx = 0;
    } else if local.command_palette_selected_idx >= total_items {
        local.command_palette_selected_idx = total_items - 1;
    }

    let (arrow_up, arrow_down, enter_pressed, shift_held, cancel_pressed) = ctx.input(|i| {
        let mut up = false;
        let mut down = false;
        let mut enter = false;
        let mut cancel = false;
        let mut shift = i.modifiers.shift;
        for event in &i.events {
            if let egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = event
            {
                let m = *modifiers | i.modifiers;
                let ctrl_only = (m.ctrl || m.command) && !m.alt && !m.shift;
                match *key {
                    egui::Key::ArrowUp => up = true,
                    egui::Key::ArrowDown => down = true,
                    egui::Key::P if ctrl_only => up = true,
                    egui::Key::N if ctrl_only => down = true,
                    egui::Key::G if ctrl_only => cancel = true,
                    egui::Key::Escape => cancel = true,
                    egui::Key::Enter => {
                        enter = true;
                        shift |= modifiers.shift;
                    }
                    _ => {}
                }
            }
        }
        (up, down, enter, shift, cancel)
    });

    if cancel_pressed {
        local.command_palette_open = false;
        return;
    }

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
            let doc = documents[idx].doc;
            intents.push(UiIntent::SelectDocument(doc.id));
            local.command_palette_open = false;
            return;
        } else if idx < documents.len() + cards.len() {
            let card = cards[idx - documents.len()].card;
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
            let cmd = &commands[idx - documents.len() - cards.len()];
            if cmd.enabled {
                execute_builtin_action(cmd.action, local, intents);
                return;
            }
        }
    }

    let viewport = ctx.content_rect();
    let palette_w = (viewport.width() - theme::SPACE_XL).clamp(280.0, theme::COMMAND_PALETTE_WIDTH);
    let area_id = egui::Id::unique("gloss_command_palette");
    let (desired_h, max_scroll_h) =
        compute_command_palette_heights(viewport.height(), visible_sections, total_items);
    let desired = egui::Rect::from_min_size(
        egui::pos2(
            viewport.center().x - palette_w * 0.5,
            viewport.min.y + theme::COMMAND_PALETTE_TOP_OFFSET,
        ),
        egui::vec2(palette_w, desired_h),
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
                                "搜索文档、卡片或执行命令…（C-n/C-p 选择 · Enter 打开 · Shift+Enter 双链）",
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

                    egui::ScrollArea::vertical()
                        .id_salt("gloss_command_palette_scroll")
                        .auto_shrink([false, false])
                        .max_height(max_scroll_h)
                        .show(ui, |ui| {
                            let row_w = ui.available_width();
                            ui.set_min_width(row_w);

                            if !documents.is_empty() {
                                ui.label(
                                    egui::RichText::new("文档")
                                        .size(theme::FONT_CAPTION)
                                        .color(theme::TEXT_TERTIARY),
                                );
                                for (offset, entry) in documents.iter().enumerate() {
                                    let doc = entry.doc;
                                    let is_selected = local.command_palette_selected_idx == offset;
                                    let path_ok = vm
                                        .doc_path_exists
                                        .get(&doc.id)
                                        .copied()
                                        .unwrap_or(true);
                                    let clicked = render_palette_row(
                                        ui,
                                        ("palette_doc_row", doc.id),
                                        row_w,
                                        is_selected,
                                        true,
                                        |ui| {
                                            egui::Frame::NONE
                                                .fill(theme::SURFACE_SECONDARY)
                                                .corner_radius(theme::corner_sm())
                                                .stroke(egui::Stroke::new(
                                                    1.0,
                                                    theme::BORDER_STRONG,
                                                ))
                                                .inner_margin(egui::Margin::symmetric(
                                                    theme::SPACE_XS as i8,
                                                    1,
                                                ))
                                                .show(ui, |ui| {
                                                    ui.add(
                                                        egui::Label::new(
                                                            egui::RichText::new(
                                                                doc.format.badge_label(),
                                                            )
                                                            .size(theme::FONT_CAPTION)
                                                            .color(theme::ACCENT)
                                                            .strong(),
                                                        )
                                                        .selectable(false),
                                                    );
                                                });

                                            let (title_text, suffix_opt) = match doc
                                                .relative_path
                                                .as_deref()
                                                .filter(|p| !p.trim().is_empty())
                                            {
                                                Some(rel) => (
                                                    truncate_preview(&doc.title, 22),
                                                    Some(format!(
                                                        "  ·  {}",
                                                        truncate_preview(rel, 20)
                                                    )),
                                                ),
                                                None => (truncate_preview(&doc.title, 32), None),
                                            };
                                            let row_job = build_highlighted_layout_job(
                                                &title_text,
                                                &entry.title_indices,
                                                suffix_opt.as_deref(),
                                                theme::TEXT_PRIMARY,
                                                theme::FONT_BODY,
                                            );

                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    if !path_ok {
                                                        ui.add(
                                                            egui::Label::new(
                                                                egui::RichText::new("缺失")
                                                                    .size(theme::FONT_CAPTION)
                                                                    .color(theme::STATUS_WARNING),
                                                            )
                                                            .selectable(false),
                                                        );
                                                    }
                                                    ui.with_layout(
                                                        egui::Layout::left_to_right(
                                                            egui::Align::Center,
                                                        ),
                                                        |ui| {
                                                            ui.add(
                                                                egui::Label::new(row_job)
                                                                    .selectable(false)
                                                                    .truncate(),
                                                            );
                                                        },
                                                    );
                                                },
                                            );
                                            (false, false)
                                        },
                                    );
                                    if clicked {
                                        intents.push(UiIntent::SelectDocument(doc.id));
                                        local.command_palette_open = false;
                                    }
                                }
                                ui.add_space(theme::SPACE_XS);
                            }

                            if !cards.is_empty() {
                                ui.label(
                                    egui::RichText::new("卡片")
                                        .size(theme::FONT_CAPTION)
                                        .color(theme::TEXT_TERTIARY),
                                );
                                for (offset, entry) in cards.iter().enumerate() {
                                    let card = entry.card;
                                    let idx = documents.len() + offset;
                                    let is_selected = local.command_palette_selected_idx == idx;
                                    let in_deg = vm.link_index.in_degree(card.id);
                                    let suffix = format!("  ·  {in_deg} 反链");
                                    let row_job = build_highlighted_layout_job(
                                        &entry.display_label,
                                        &entry.label_indices,
                                        Some(&suffix),
                                        theme::TEXT_PRIMARY,
                                        theme::FONT_BODY,
                                    );
                                    let link_source =
                                        vm.selected_card_id.filter(|&sid| sid != card.id);

                                    let clicked = render_palette_row(
                                        ui,
                                        ("palette_card_row", card.id),
                                        row_w,
                                        is_selected,
                                        true,
                                        |ui| {
                                            let mut link_hovered = false;
                                            let mut link_clicked = false;
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    if let Some(source_id) = link_source {
                                                        let link_resp = ui
                                                            .small_button("双链")
                                                            .on_hover_text(
                                                                "链接当前选中卡片 (Shift+Enter)",
                                                            );
                                                        link_hovered = link_resp.hovered();
                                                        if link_resp.clicked() {
                                                            link_clicked = true;
                                                            intents.push(
                                                                UiIntent::CreateCardLink {
                                                                    source_id,
                                                                    target_id: card.id,
                                                                    label: None,
                                                                },
                                                            );
                                                            local.command_palette_open = false;
                                                        }
                                                    }
                                                    ui.with_layout(
                                                        egui::Layout::left_to_right(
                                                            egui::Align::Center,
                                                        ),
                                                        |ui| {
                                                            ui.add(
                                                                egui::Label::new(row_job)
                                                                    .selectable(false)
                                                                    .truncate(),
                                                            );
                                                        },
                                                    );
                                                },
                                            );
                                            (link_hovered, link_clicked)
                                        },
                                    );
                                    if clicked {
                                        select_card_from_palette(card, vm, local, intents);
                                    }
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
                                    let suffix = if cmd.shortcut_hint.is_empty() {
                                        None
                                    } else {
                                        Some(format!("   [{}]", cmd.shortcut_hint))
                                    };
                                    let base_color = if cmd.enabled {
                                        theme::TEXT_PRIMARY
                                    } else {
                                        theme::TEXT_TERTIARY
                                    };
                                    let row_job = build_highlighted_layout_job(
                                        cmd.label,
                                        &cmd.label_indices,
                                        suffix.as_deref(),
                                        base_color,
                                        theme::FONT_BODY,
                                    );
                                    let clicked = render_palette_row(
                                        ui,
                                        ("palette_cmd_row", offset),
                                        row_w,
                                        is_selected,
                                        cmd.enabled,
                                        |ui| {
                                            ui.add(
                                                egui::Label::new(row_job)
                                                    .selectable(false)
                                                    .truncate(),
                                            );
                                            (false, false)
                                        },
                                    );
                                    if clicked {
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

fn render_palette_row<F>(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    row_w: f32,
    is_selected: bool,
    enabled: bool,
    add_contents: F,
) -> bool
where
    F: FnOnce(&mut egui::Ui) -> (bool, bool),
{
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let inner = ui.scope_builder(egui::UiBuilder::new().id_salt(id_salt).sense(sense), |ui| {
        let frame = egui::Frame::NONE
            .corner_radius(theme::corner_sm())
            .inner_margin(egui::Margin::symmetric(
                theme::SPACE_SM as i8,
                theme::SPACE_XS as i8,
            ));
        let inner_w = (row_w - frame.total_margin().sum().x).max(60.0);
        let mut prepared = frame.begin(ui);
        let (child_hovered, child_clicked) = {
            let ui = &mut prepared.content_ui;
            ui.set_max_width(inner_w);
            ui.set_width(inner_w);
            ui.allocate_ui_with_layout(
                egui::vec2(inner_w, 20.0),
                egui::Layout::left_to_right(egui::Align::Center),
                add_contents,
            )
            .inner
        };

        let row_rect = prepared.content_ui.min_rect() + prepared.frame.inner_margin;
        let row_hovered = enabled && ui.rect_contains_pointer(row_rect) && !child_hovered;
        if is_selected {
            prepared.frame.fill = theme::ACCENT_SOFT;
            prepared.frame.stroke = egui::Stroke::new(1.0, theme::ACCENT);
        } else if row_hovered {
            prepared.frame.fill = theme::SURFACE_SECONDARY;
            prepared.frame.stroke = egui::Stroke::new(1.0, theme::BORDER_SUBTLE);
        }
        prepared.end(ui);
        (child_hovered, child_clicked)
    });

    let (child_hovered, child_clicked) = inner.inner;
    let row_resp = inner.response;
    if enabled && row_resp.hovered() && !child_hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    enabled && row_resp.clicked() && !child_clicked && !child_hovered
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
            open_doc_tabs: &[],
            active_page_idx: 0,
            active_page_size_pt: None,
            active_doc_page_sizes_pt: &[],
            fit_to_width: true,
            zoom: 1.0,
            active_page_texture: None,
            active_page_textures: &empty_page_tex,
            active_page_errors: None,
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
            focus_sidebar_card_request: None,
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
            open_doc_tabs: &[],
            active_page_idx: 0,
            active_page_size_pt: None,
            active_doc_page_sizes_pt: &[],
            fit_to_width: true,
            zoom: 1.0,
            active_page_texture: None,
            active_page_textures: &empty_page_tex,
            active_page_errors: None,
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
            focus_sidebar_card_request: None,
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

    #[test]
    fn command_palette_fuzzy_matches_sorts_by_score_and_caps_height_at_60_percent_viewport() {
        use gloss_core::{DocumentFingerprint, DocumentFormat};

        let mut state = WorkspaceState::new();
        let loose_ev = state
            .apply(Command::RegisterDocument {
                doc_id: None,
                title: "p---x---d---y---f 参考手册".to_owned(),
                file_path: "/vault/loose.pdf".to_owned(),
                relative_path: Some("loose.pdf".to_owned()),
                format: DocumentFormat::Pdf,
                page_count: 10,
                fingerprint: DocumentFingerprint {
                    file_size: 100,
                    head_tail_blake3: "h1".to_owned(),
                },
                now_ms: 1,
            })
            .unwrap();
        let loose_doc_id = match &loose_ev[0] {
            DomainEvent::DocumentRegistered(d) => d.id,
            _ => unreachable!(),
        };
        let exact_ev = state
            .apply(Command::RegisterDocument {
                doc_id: None,
                title: "PDF 精读指南".to_owned(),
                file_path: "/vault/pdf_guide.pdf".to_owned(),
                relative_path: Some("pdf_guide.pdf".to_owned()),
                format: DocumentFormat::Pdf,
                page_count: 12,
                fingerprint: DocumentFingerprint {
                    file_size: 200,
                    head_tail_blake3: "h2".to_owned(),
                },
                now_ms: 2,
            })
            .unwrap();
        let exact_doc_id = match &exact_ev[0] {
            DomainEvent::DocumentRegistered(d) => d.id,
            _ => unreachable!(),
        };

        // Add many cards so total results easily exceed compact viewport height
        for i in 0..12 {
            let _ = state
                .apply(Command::CreateStandaloneCard {
                    title_or_excerpt: format!("系统架构设计卡片 {i}"),
                    note_markdown: "分布式共识与存储".to_owned(),
                    tags: vec!["架构".to_owned()],
                    mindmap: None,
                    now_ms: 10 + i,
                })
                .unwrap();
        }

        // Tight match ("PDF 精读指南") must outrank loose skip-char match ("p---x---d---y---f")
        let doc_hits =
            filter_palette_documents_fuzzy(state.snapshot(), "pdf", MAX_PALETTE_DOCUMENTS);
        assert_eq!(doc_hits.len(), 2);
        assert_eq!(doc_hits[0].doc.id, exact_doc_id);
        assert_eq!(doc_hits[1].doc.id, loose_doc_id);
        assert!(doc_hits[0].score > doc_hits[1].score);
        assert_eq!(doc_hits[0].title_indices, vec![0, 1, 2]);

        // Skip-char CJK fuzzy match on cards and built-in commands
        let cjk_cards = filter_palette_cards_fuzzy(state.snapshot(), "架卡", MAX_PALETTE_CARDS);
        assert!(!cjk_cards.is_empty());
        assert!(!cjk_cards[0].label_indices.is_empty());

        let fuzzy_cmds = filter_builtin_commands("脑排", true, true);
        assert_eq!(fuzzy_cmds.len(), 1);
        assert_eq!(fuzzy_cmds[0].action, BuiltinPaletteAction::AutoLayout);
        assert!(!fuzzy_cmds[0].label_indices.is_empty());

        // Highlighted LayoutJob must paint matched runs using theme::ACCENT
        let job = build_highlighted_layout_job(
            "PDF 精读指南",
            &doc_hits[0].title_indices,
            Some("  ·  pdf_guide.pdf"),
            theme::TEXT_PRIMARY,
            theme::FONT_BODY,
        );
        assert!(
            job.sections.iter().any(|s| s.format.color == theme::ACCENT),
            "matched characters must be highlighted with theme::ACCENT"
        );

        // Dynamic height must strictly cap at 60% of viewport height
        let compact_viewport_h = 500.0;
        let (desired_h, max_scroll_h) = compute_command_palette_heights(compact_viewport_h, 3, 25);
        assert!(
            desired_h <= compact_viewport_h * COMMAND_PALETTE_MAX_HEIGHT_RATIO + 1e-4,
            "desired palette height {desired_h} must not exceed 60% of viewport ({})",
            compact_viewport_h * COMMAND_PALETTE_MAX_HEIGHT_RATIO
        );
        assert!((max_scroll_h - (compact_viewport_h * 0.60 - 96.0)).abs() < 1e-4);

        // Render in headless egui context and verify rendered area stays within 60% viewport cap
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::empty());
        let forest = ForestIndex::rebuild(state.snapshot());
        let links = LinkIndex::rebuild(state.snapshot());
        let empty_region_tex = std::collections::HashMap::new();
        let empty_doc_exists = std::collections::HashMap::new();
        let empty_page_tex = std::collections::HashMap::new();
        let vm = UiViewModel {
            snapshot: state.snapshot(),
            forest: &forest,
            link_index: &links,
            active_doc_id: Some(exact_doc_id),
            open_doc_tabs: &[exact_doc_id],
            active_page_idx: 0,
            active_page_size_pt: None,
            active_doc_page_sizes_pt: &[],
            fit_to_width: true,
            zoom: 1.0,
            active_page_texture: None,
            active_page_textures: &empty_page_tex,
            active_page_errors: None,
            region_preview: None,
            card_region_textures: &empty_region_tex,
            doc_path_exists: &empty_doc_exists,
            vault_dir_name: None,
            vault_dir_path: None,
            scroll_to_target: None,
            focused_anchor_id: None,
            selected_card_id: None,
            selected_node_id: None,
            focus_mindmap_node_request: None,
            focus_sidebar_card_request: None,
            can_undo: true,
            can_redo: true,
            backend_status: "hayro",
            status_message: None,
            status_undoable: false,
        };
        let mut local = UiLocalState::new();
        local.command_palette_open = true;
        let mut intents = Vec::new();
        let out = ctx.run_pass(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    egui::vec2(1000.0, compact_viewport_h),
                )),
                ..Default::default()
            },
            |ctx| render_command_palette(ctx, &vm, &mut local, &mut intents),
        );
        out.drop_without_applying_deltas();

        let area_rect = ctx
            .memory(|m| m.area_rect(egui::Id::unique("gloss_command_palette")))
            .expect("command palette area must be recorded in egui memory");
        assert!(
            area_rect.height() <= compact_viewport_h * COMMAND_PALETTE_MAX_HEIGHT_RATIO + 2.0,
            "rendered palette height {} must be capped near 60% of viewport ({})",
            area_rect.height(),
            compact_viewport_h * COMMAND_PALETTE_MAX_HEIGHT_RATIO
        );
    }

    #[test]
    fn command_palette_emacs_cn_cp_cg_navigation_and_full_width_rows() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::empty());

        let state = WorkspaceState::new();
        let forest = ForestIndex::new();
        let links = LinkIndex::new();
        let empty_region_tex = std::collections::HashMap::new();
        let empty_doc_exists = std::collections::HashMap::new();
        let empty_page_tex = std::collections::HashMap::new();
        let vm = UiViewModel {
            snapshot: state.snapshot(),
            forest: &forest,
            link_index: &links,
            active_doc_id: None,
            open_doc_tabs: &[],
            active_page_idx: 0,
            active_page_size_pt: None,
            active_doc_page_sizes_pt: &[],
            fit_to_width: true,
            zoom: 1.0,
            active_page_texture: None,
            active_page_textures: &empty_page_tex,
            active_page_errors: None,
            region_preview: None,
            card_region_textures: &empty_region_tex,
            doc_path_exists: &empty_doc_exists,
            vault_dir_name: None,
            vault_dir_path: None,
            scroll_to_target: None,
            focused_anchor_id: None,
            selected_card_id: None,
            selected_node_id: None,
            focus_mindmap_node_request: None,
            focus_sidebar_card_request: None,
            can_undo: true,
            can_redo: true,
            backend_status: "hayro",
            status_message: None,
            status_undoable: false,
        };

        let mut local = UiLocalState::new();
        local.command_palette_open = true;
        local.command_palette_selected_idx = 0;

        let run_key = |local: &mut UiLocalState, key: egui::Key, modifiers: egui::Modifiers| {
            let mut intents = Vec::new();
            let out = ctx.run_pass(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::pos2(0.0, 0.0),
                        egui::vec2(1000.0, 700.0),
                    )),
                    events: vec![egui::Event::Key {
                        key,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers,
                    }],
                    ..Default::default()
                },
                |ctx| render_command_palette(ctx, &vm, local, &mut intents),
            );
            out.drop_without_applying_deltas();
            intents
        };

        // C-n moves selection down (0 -> 1)
        let _ = run_key(&mut local, egui::Key::N, egui::Modifiers::CTRL);
        assert_eq!(local.command_palette_selected_idx, 1);

        // Verify area width expands to full configured COMMAND_PALETTE_WIDTH
        let area_rect = ctx
            .memory(|m| m.area_rect(egui::Id::unique("gloss_command_palette")))
            .expect("command palette area rect must exist");
        assert!(
            area_rect.width() >= theme::COMMAND_PALETTE_WIDTH - 2.0,
            "palette area width {} should fill full COMMAND_PALETTE_WIDTH ({})",
            area_rect.width(),
            theme::COMMAND_PALETTE_WIDTH
        );

        // C-p moves selection up (1 -> 0)
        let _ = run_key(&mut local, egui::Key::P, egui::Modifiers::CTRL);
        assert_eq!(local.command_palette_selected_idx, 0);

        // C-g closes the command palette cleanly
        let _ = run_key(&mut local, egui::Key::G, egui::Modifiers::CTRL);
        assert!(!local.command_palette_open);

        // Verify Emacs shortcut hints are exposed in built-in commands
        let cmds = filter_builtin_commands("", true, true);
        assert!(cmds.iter().any(|c| c.shortcut_hint == "C-x C-f"));
        assert!(cmds.iter().any(|c| c.shortcut_hint == "C-c r"));
        assert!(cmds.iter().any(|c| c.shortcut_hint == "C-x 0"));
        assert!(cmds.iter().any(|c| c.shortcut_hint == "C-l"));
        assert!(cmds.iter().any(|c| c.shortcut_hint == "C-/"));
        assert!(cmds.iter().any(|c| c.shortcut_hint == "C-S-/"));
    }

    #[test]
    fn command_palette_rows_are_left_aligned_and_right_link_button_is_isolated() {
        use gloss_core::{DocumentFingerprint, DocumentFormat};

        fn collect_text_shapes(
            shape: &egui::epaint::Shape,
            out: &mut Vec<(String, egui::Pos2, egui::Rect)>,
        ) {
            match shape {
                egui::epaint::Shape::Text(text) => {
                    let rect = text.galley.rect.translate(text.pos.to_vec2());
                    out.push((text.galley.text().to_owned(), text.pos, rect));
                }
                egui::epaint::Shape::Vec(shapes) => {
                    for s in shapes {
                        collect_text_shapes(s, out);
                    }
                }
                _ => {}
            }
        }

        let ctx = egui::Context::default();
        theme::apply_theme(&ctx);

        let mut state = WorkspaceState::new();
        let doc_ev = state
            .apply(Command::RegisterDocument {
                doc_id: None,
                title: "AlphaDoc".to_owned(),
                file_path: "/vault/alpha.pdf".to_owned(),
                relative_path: Some("alpha.pdf".to_owned()),
                format: DocumentFormat::Pdf,
                page_count: 5,
                fingerprint: DocumentFingerprint {
                    file_size: 128,
                    head_tail_blake3: "alpha_hash".to_owned(),
                },
                now_ms: 1,
            })
            .unwrap();
        let doc_id = match &doc_ev[0] {
            DomainEvent::DocumentRegistered(d) => d.id,
            _ => unreachable!(),
        };

        let ev_a = state
            .apply(Command::CreateStandaloneCard {
                title_or_excerpt: "SourceCard".to_owned(),
                note_markdown: String::new(),
                tags: Vec::new(),
                mindmap: None,
                now_ms: 2,
            })
            .unwrap();
        let card_a = match &ev_a[0] {
            DomainEvent::CardCreated(c) => c.id,
            _ => unreachable!(),
        };

        let ev_b = state
            .apply(Command::CreateStandaloneCard {
                title_or_excerpt: "TargetCard".to_owned(),
                note_markdown: String::new(),
                tags: Vec::new(),
                mindmap: None,
                now_ms: 3,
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
            open_doc_tabs: &[],
            active_page_idx: 0,
            active_page_size_pt: None,
            active_doc_page_sizes_pt: &[],
            fit_to_width: true,
            zoom: 1.0,
            active_page_texture: None,
            active_page_textures: &empty_page_tex,
            active_page_errors: None,
            region_preview: None,
            card_region_textures: &empty_region_tex,
            doc_path_exists: &empty_doc_exists,
            vault_dir_name: Some("vault"),
            vault_dir_path: Some("/vault"),
            scroll_to_target: None,
            focused_anchor_id: None,
            selected_card_id: Some(card_a),
            selected_node_id: None,
            focus_mindmap_node_request: None,
            focus_sidebar_card_request: None,
            can_undo: true,
            can_redo: false,
            backend_status: "hayro",
            status_message: None,
            status_undoable: false,
        };

        let screen_rect =
            egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1280.0, 800.0));
        let mut local = UiLocalState::new();
        local.command_palette_open = true;

        // Warm-up + measure pass to settle layout and capture rendered text positions.
        let mut texts = Vec::new();
        for _ in 0..2 {
            let mut intents = Vec::new();
            let out = ctx.run_pass(
                egui::RawInput {
                    screen_rect: Some(screen_rect),
                    ..Default::default()
                },
                |ctx| render_command_palette(ctx, &vm, &mut local, &mut intents),
            );
            texts.clear();
            for clipped in &out.shapes {
                collect_text_shapes(&clipped.shape, &mut texts);
            }
            out.drop_without_applying_deltas();
        }

        let area_rect = ctx
            .memory(|m| m.area_rect(egui::Id::unique("gloss_command_palette")))
            .expect("command palette area rect must exist");
        let palette_left = area_rect.min.x;
        let palette_center_x = area_rect.center().x;

        let (doc_pos, doc_rect) = texts
            .iter()
            .find(|(t, _, _)| t.contains("AlphaDoc"))
            .map(|(_, p, r)| (*p, *r))
            .expect("AlphaDoc row text must be rendered");
        let (card_pos, card_rect) = texts
            .iter()
            .find(|(t, _, _)| t.contains("TargetCard"))
            .map(|(_, p, r)| (*p, *r))
            .expect("TargetCard row text must be rendered");
        let (cmd_pos, _) = texts
            .iter()
            .find(|(t, _, _)| t.contains("C-x C-f"))
            .map(|(_, p, r)| (*p, *r))
            .expect("built-in command row text must be rendered");
        let (link_pos, link_rect) = texts
            .iter()
            .find(|(t, _, _)| t == "双链")
            .map(|(_, p, r)| (*p, *r))
            .expect("双链 button text must be rendered for non-selected card");

        // All 3 sections must start near the left edge, NOT centered in the middle of the 480pt palette.
        assert!(
            doc_pos.x - palette_left < 110.0 && doc_pos.x < palette_center_x - 100.0,
            "document row text x={} must be left-aligned near palette_left={palette_left} (center={palette_center_x})",
            doc_pos.x
        );
        assert!(
            card_pos.x - palette_left < 40.0 && card_pos.x < palette_center_x - 150.0,
            "card row text x={} must be left-aligned near palette_left={palette_left} (center={palette_center_x})",
            card_pos.x
        );
        assert!(
            cmd_pos.x - palette_left < 40.0 && cmd_pos.x < palette_center_x - 150.0,
            "command row text x={} must be left-aligned near palette_left={palette_left} (center={palette_center_x})",
            cmd_pos.x
        );
        assert!(
            link_pos.x > palette_center_x + 100.0,
            "双链 button x={} must be anchored near the right edge (center={palette_center_x})",
            link_pos.x
        );

        let click_at = |local: &mut UiLocalState, pos: egui::Pos2| -> Vec<UiIntent> {
            let mut intents = Vec::new();
            for pressed in [true, false] {
                let out = ctx.run_pass(
                    egui::RawInput {
                        screen_rect: Some(screen_rect),
                        events: vec![
                            egui::Event::PointerMoved(pos),
                            egui::Event::PointerButton {
                                pos,
                                button: egui::PointerButton::Primary,
                                pressed,
                                modifiers: egui::Modifiers::NONE,
                            },
                        ],
                        ..Default::default()
                    },
                    |ctx| render_command_palette(ctx, &vm, local, &mut intents),
                );
                out.drop_without_applying_deltas();
            }
            intents
        };

        // 1. Clicking left portion of document row selects the document.
        let doc_click_pos = egui::pos2(doc_rect.min.x + 8.0, doc_rect.center().y);
        let doc_intents = click_at(&mut local, doc_click_pos);
        assert!(
            doc_intents.contains(&UiIntent::SelectDocument(doc_id)),
            "clicking left portion of document row must emit SelectDocument, got {doc_intents:?}"
        );
        assert!(!local.command_palette_open);

        // 2. Clicking left portion of card row selects the card.
        local.command_palette_open = true;
        let card_click_pos = egui::pos2(card_rect.min.x + 8.0, card_rect.center().y);
        let card_intents = click_at(&mut local, card_click_pos);
        assert!(
            card_intents.contains(&UiIntent::SelectCard(card_b)),
            "clicking left portion of card row must emit SelectCard, got {card_intents:?}"
        );
        assert!(!local.command_palette_open);

        // 3. Clicking right-anchored "双链" button emits CreateCardLink WITHOUT SelectCard.
        local.command_palette_open = true;
        let link_click_pos = link_rect.center();
        let link_intents = click_at(&mut local, link_click_pos);
        assert!(
            link_intents.contains(&UiIntent::CreateCardLink {
                source_id: card_a,
                target_id: card_b,
                label: None,
            }),
            "clicking 双链 must emit CreateCardLink, got {link_intents:?}"
        );
        assert!(
            !link_intents
                .iter()
                .any(|i| matches!(i, UiIntent::SelectCard(_))),
            "clicking 双链 must NEVER trigger SelectCard, got {link_intents:?}"
        );
        assert!(!local.command_palette_open);
    }
}
