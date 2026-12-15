//! Right progressive-disclosure drawer: Chinese card details, excerpt snapshot, region preview, notes/tags, and bidirectional links.

use std::collections::HashSet;

use gloss_core::{AnchorPayload, Card, CardId, Document};

use crate::doc_library::count_document_associations;
use crate::markdown_view;
use crate::text_shaper::TextShaper;
use crate::theme;
use crate::view_model::{
    truncate_preview, CardPoolFilter, InspectorTab, UiIntent, UiLocalState, UiViewModel,
};

/// Computes the safe inner content width for a `theme::card_group_frame()` inside `ui`,
/// deducting horizontal inner margin, worst-case active stroke (both sides), and safety slack
/// so the frame can never create a width-growth feedback loop with its parent `ScrollArea`/`Panel`.
fn card_frame_inner_width(ui: &egui::Ui, frame: &egui::Frame) -> f32 {
    let outer_w = ui.available_width().max(120.0);
    let margin_x = f32::from(frame.inner_margin.left) + f32::from(frame.inner_margin.right);
    let stroke_and_slack = (frame.stroke.width.max(1.5) * 2.0) + 2.0;
    (outer_w - margin_x - stroke_and_slack).max(80.0)
}

fn render_format_badge(ui: &mut egui::Ui, badge: &str) {
    egui::Frame::NONE
        .fill(theme::SURFACE_SECONDARY)
        .corner_radius(theme::corner_sm())
        .stroke(egui::Stroke::new(1.0, theme::BORDER_STRONG))
        .inner_margin(egui::Margin::symmetric(theme::SPACE_XS as i8, 1))
        .show(ui, |ui| {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(badge)
                        .size(theme::FONT_CAPTION)
                        .color(theme::ACCENT)
                        .strong(),
                )
                .selectable(false),
            );
        });
}

fn render_documents_tab(
    ui: &mut egui::Ui,
    vm: &UiViewModel<'_>,
    local: &mut UiLocalState,
    intents: &mut Vec<UiIntent>,
) {
    ui.horizontal(|ui| {
        if ui
            .small_button("导入文档")
            .on_hover_text("导入 PDF / 图片 / Markdown / TXT / EPUB 至当前工作文件夹 (Ctrl+O)")
            .clicked()
        {
            intents.push(UiIntent::RequestOpenDocumentDialog);
        }
        if ui
            .small_button("刷新扫描")
            .on_hover_text("重新扫描当前工作文件夹中的受支持文档")
            .clicked()
        {
            intents.push(UiIntent::RefreshVaultFolder);
        }
    });

    ui.add_space(theme::SPACE_XS);
    ui.add(egui::Separator::default().horizontal());
    ui.add_space(theme::SPACE_XS);

    let mut docs: Vec<&Document> = vm.snapshot.documents.values().collect();
    docs.sort_by(|a, b| a.title.cmp(&b.title).then_with(|| a.id.cmp(&b.id)));

    if docs.is_empty() {
        ui.label(
            egui::RichText::new(
                "当前工作文件夹暂无受支持文档，可点击上方「导入文档」或直接拖拽文件至窗口。",
            )
            .size(theme::FONT_BODY)
            .color(theme::TEXT_SECONDARY),
        );
        return;
    }

    egui::ScrollArea::vertical()
        .id_salt("inspector_documents_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for doc in docs {
                let is_active = vm.active_doc_id == Some(doc.id);
                let path_ok = vm.doc_path_exists.get(&doc.id).copied().unwrap_or(true);
                let (_, card_count) = count_document_associations(vm.snapshot, doc.id);

                let inner = ui.scope_builder(
                    egui::UiBuilder::new()
                        .id_salt(("inspector_doc_card", doc.id))
                        .sense(egui::Sense::click()),
                    |ui| {
                        let frame = theme::card_group_frame();
                        let inner_w = card_frame_inner_width(ui, &frame);
                        let mut prepared = frame.begin(ui);
                        let mut delete_hovered = false;
                        let mut delete_clicked = false;
                        {
                            let ui = &mut prepared.content_ui;
                            ui.set_max_width(inner_w);
                            ui.set_width(inner_w);
                            ui.horizontal(|ui| {
                                render_format_badge(ui, doc.format.badge_label());
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        let del_btn = egui::Button::new(
                                            egui::RichText::new("删除")
                                                .size(theme::FONT_CAPTION)
                                                .color(theme::STATUS_DANGER),
                                        )
                                        .small();
                                        let del_resp = ui.add(del_btn).on_hover_text(
                                            "移除文档记录（可选将原文件移入回收目录）",
                                        );
                                        delete_hovered = del_resp.hovered();
                                        if del_resp.clicked() {
                                            delete_clicked = true;
                                            local.doc_library_open = true;
                                            local.pending_delete_doc_id = Some(doc.id);
                                            local.delete_doc_move_to_trash = false;
                                        }
                                        if is_active {
                                            ui.add(
                                                egui::Label::new(
                                                    egui::RichText::new("当前")
                                                        .size(theme::FONT_CAPTION)
                                                        .color(theme::ACCENT),
                                                )
                                                .selectable(false),
                                            );
                                        }
                                        ui.with_layout(
                                            egui::Layout::left_to_right(egui::Align::Center),
                                            |ui| {
                                                ui.add(
                                                    egui::Label::new(
                                                        egui::RichText::new(truncate_preview(
                                                            &doc.title, 18,
                                                        ))
                                                        .size(theme::FONT_BODY)
                                                        .color(theme::TEXT_PRIMARY)
                                                        .strong(),
                                                    )
                                                    .truncate()
                                                    .selectable(false),
                                                );
                                            },
                                        );
                                    },
                                );
                            });

                            ui.horizontal(|ui| {
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(format!(
                                            "{} 页 · {} 张卡片",
                                            doc.page_count, card_count
                                        ))
                                        .size(theme::FONT_CAPTION)
                                        .color(theme::TEXT_SECONDARY),
                                    )
                                    .truncate()
                                    .selectable(false),
                                );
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
                                if let Some(rel) = doc
                                    .relative_path
                                    .as_deref()
                                    .filter(|p| !p.trim().is_empty())
                                {
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(truncate_preview(rel, 24))
                                                .size(theme::FONT_CAPTION)
                                                .color(theme::TEXT_TERTIARY),
                                        )
                                        .truncate()
                                        .selectable(false),
                                    );
                                }
                            });
                        }

                        let card_rect =
                            prepared.content_ui.min_rect() + prepared.frame.inner_margin;
                        let card_hovered = ui.rect_contains_pointer(card_rect) && !delete_hovered;
                        if card_hovered {
                            prepared.frame.fill = theme::SURFACE_SECONDARY;
                            prepared.frame.stroke = if is_active {
                                egui::Stroke::new(1.5, theme::ACCENT)
                            } else {
                                egui::Stroke::new(1.0, theme::BORDER_STRONG)
                            };
                        } else if is_active {
                            prepared.frame.stroke = egui::Stroke::new(1.5, theme::ACCENT);
                        }
                        prepared.end(ui);
                        (delete_hovered, delete_clicked)
                    },
                );

                let (delete_hovered, delete_clicked) = inner.inner;
                let card_resp = inner.response;
                if card_resp.hovered() && !delete_hovered {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    card_resp
                        .clone()
                        .on_hover_text(format!("打开文档：{}", doc.file_path));
                }
                if card_resp.clicked() && !delete_clicked && !delete_hovered && !is_active {
                    intents.push(UiIntent::SelectDocument(doc.id));
                }
                ui.add_space(theme::SPACE_XS);
            }
        });
}

fn card_list_label(card: &Card, max_chars: usize) -> String {
    match card.custom_title_trimmed() {
        Some(custom) => format!(
            "{} {}",
            card.seq_label(),
            truncate_preview(custom, max_chars)
        ),
        None => {
            let excerpt = truncate_preview(&card.excerpt_text, max_chars);
            if excerpt.is_empty() {
                card.display_label()
            } else {
                format!("{} {}", card.seq_label(), excerpt)
            }
        }
    }
}

fn render_card_pool_tab(
    ui: &mut egui::Ui,
    vm: &UiViewModel<'_>,
    local: &mut UiLocalState,
    intents: &mut Vec<UiIntent>,
) {
    let mapped_cards: HashSet<CardId> = vm
        .snapshot
        .mindmap_nodes
        .values()
        .map(|n| n.card_id)
        .collect();
    let total = vm.snapshot.cards.len();
    let unmapped = vm
        .snapshot
        .cards
        .keys()
        .filter(|id| !mapped_cards.contains(id))
        .count();

    ui.horizontal(|ui| {
        let all_selected = local.card_pool_filter == CardPoolFilter::All;
        if ui
            .add(egui::Button::selectable(all_selected, format!("全部 ({total})")).small())
            .clicked()
        {
            local.card_pool_filter = CardPoolFilter::All;
        }
        let unmapped_selected = local.card_pool_filter == CardPoolFilter::NotOnMindMap;
        if ui
            .add(
                egui::Button::selectable(unmapped_selected, format!("未在脑图中 ({unmapped})"))
                    .small(),
            )
            .clicked()
        {
            local.card_pool_filter = CardPoolFilter::NotOnMindMap;
        }
    });

    ui.add_space(theme::SPACE_XS);
    ui.add(egui::Separator::default().horizontal());
    ui.add_space(theme::SPACE_XS);

    let mut cards: Vec<&Card> = vm
        .snapshot
        .cards
        .values()
        .filter(|c| match local.card_pool_filter {
            CardPoolFilter::All => true,
            CardPoolFilter::NotOnMindMap => !mapped_cards.contains(&c.id),
        })
        .collect();
    cards.sort_by(|a, b| {
        b.updated_at_ms
            .cmp(&a.updated_at_ms)
            .then_with(|| a.id.cmp(&b.id))
    });

    if cards.is_empty() {
        let empty_msg = match local.card_pool_filter {
            CardPoolFilter::All => "工作区暂无卡片，请在左侧文档框选摘录或新建脑图节点。",
            CardPoolFilter::NotOnMindMap => "所有卡片均已加入脑图。",
        };
        ui.label(
            egui::RichText::new(empty_msg)
                .size(theme::FONT_BODY)
                .color(theme::TEXT_SECONDARY),
        );
        return;
    }

    egui::ScrollArea::vertical()
        .id_salt("inspector_card_pool_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for card in cards {
                let on_map = mapped_cards.contains(&card.id);
                let is_selected = vm.selected_card_id == Some(card.id);
                let dot_color = card
                    .color
                    .map_or(theme::BORDER_STRONG, theme::annotation_stroke_color);

                let inner = ui.scope_builder(
                    egui::UiBuilder::new()
                        .id_salt(("inspector_card_pool_card", card.id))
                        .sense(egui::Sense::click()),
                    |ui| {
                        let frame = theme::card_group_frame();
                        let inner_w = card_frame_inner_width(ui, &frame);
                        let mut prepared = frame.begin(ui);
                        let mut action_hovered = false;
                        let mut action_clicked = false;
                        {
                            let ui = &mut prepared.content_ui;
                            ui.set_max_width(inner_w);
                            ui.set_width(inner_w);
                            ui.horizontal(|ui| {
                                let (dot_rect, _) = ui.allocate_exact_size(
                                    egui::vec2(theme::SPACE_SM, theme::SPACE_SM),
                                    egui::Sense::empty(),
                                );
                                ui.painter().circle_filled(
                                    dot_rect.center(),
                                    theme::SPACE_XS,
                                    dot_color,
                                );

                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if on_map {
                                            ui.add(
                                                egui::Label::new(
                                                    egui::RichText::new("已入图")
                                                        .size(theme::FONT_CAPTION)
                                                        .color(theme::STATUS_SUCCESS),
                                                )
                                                .selectable(false),
                                            );
                                        } else {
                                            ui.add(
                                                egui::Label::new(
                                                    egui::RichText::new("未入图")
                                                        .size(theme::FONT_CAPTION)
                                                        .color(theme::TEXT_TERTIARY),
                                                )
                                                .selectable(false),
                                            );
                                        }
                                        ui.with_layout(
                                            egui::Layout::left_to_right(egui::Align::Center),
                                            |ui| {
                                                let title = card_list_label(card, 20);
                                                ui.add(
                                                    egui::Label::new(
                                                        egui::RichText::new(title)
                                                            .size(theme::FONT_BODY)
                                                            .color(theme::TEXT_PRIMARY),
                                                    )
                                                    .truncate()
                                                    .selectable(false),
                                                );
                                            },
                                        );
                                    },
                                );
                            });

                            if let Some(region_tex) = vm.card_region_textures.get(&card.id) {
                                ui.add_space(theme::SPACE_XS);
                                let tex = egui::load::SizedTexture::new(
                                    region_tex.texture_id,
                                    egui::vec2(
                                        region_tex.size_px[0].max(1) as f32,
                                        region_tex.size_px[1].max(1) as f32,
                                    ),
                                );
                                let max_w = inner_w.clamp(48.0, 120.0);
                                ui.add(
                                    egui::Image::from_texture(tex)
                                        .max_size(egui::vec2(max_w, 56.0))
                                        .corner_radius(theme::corner_sm()),
                                );
                            } else if card
                                .anchor_id
                                .and_then(|aid| vm.snapshot.anchors.get(&aid))
                                .is_some_and(|a| matches!(a.payload, AnchorPayload::Region { .. }))
                            {
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new("区域截图卡片")
                                            .size(theme::FONT_CAPTION)
                                            .color(theme::TEXT_TERTIARY),
                                    )
                                    .selectable(false),
                                );
                            }

                            ui.add_space(theme::SPACE_XS);
                            ui.horizontal(|ui| {
                                if !on_map {
                                    let add_resp = ui.small_button("加入脑图");
                                    if add_resp.hovered() {
                                        action_hovered = true;
                                    }
                                    if add_resp.clicked() {
                                        action_clicked = true;
                                        intents.push(UiIntent::AddCardToMindMap {
                                            card_id: card.id,
                                            parent_id: vm.selected_node_id,
                                        });
                                    }
                                }
                                let del_btn = egui::Button::new(
                                    egui::RichText::new("彻底删除")
                                        .size(theme::FONT_CAPTION)
                                        .color(theme::STATUS_DANGER),
                                )
                                .small();
                                let del_resp = ui.add(del_btn).on_hover_text(
                                    "彻底删除卡片、脑图节点、PDF 锚点与双链（可 Ctrl+Z 撤销）",
                                );
                                if del_resp.hovered() {
                                    action_hovered = true;
                                }
                                if del_resp.clicked() {
                                    action_clicked = true;
                                    intents
                                        .push(UiIntent::DeleteCardPermanently { card_id: card.id });
                                }
                            });
                        }

                        let card_rect =
                            prepared.content_ui.min_rect() + prepared.frame.inner_margin;
                        let card_hovered = ui.rect_contains_pointer(card_rect) && !action_hovered;
                        if card_hovered {
                            prepared.frame.fill = theme::SURFACE_SECONDARY;
                            prepared.frame.stroke = if is_selected {
                                egui::Stroke::new(1.5, theme::ACCENT)
                            } else {
                                egui::Stroke::new(1.0, theme::BORDER_STRONG)
                            };
                        } else if is_selected {
                            prepared.frame.stroke = egui::Stroke::new(1.5, theme::ACCENT);
                        }
                        prepared.end(ui);
                        (action_hovered, action_clicked)
                    },
                );

                let (action_hovered, action_clicked) = inner.inner;
                let card_resp = inner.response;
                if card_resp.hovered() && !action_hovered {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    card_resp.clone().on_hover_text("查看卡片详情");
                }
                if card_resp.clicked() && !action_clicked && !action_hovered {
                    intents.push(UiIntent::SelectCard(card.id));
                    local.inspector_tab = InspectorTab::Details;
                }
                ui.add_space(theme::SPACE_XS);
            }
        });
}

/// Renders the card inspector & bidirectional links drawer and appends user intents to `intents`.
pub fn render_inspector_pane(
    ui: &mut egui::Ui,
    vm: &UiViewModel<'_>,
    local: &mut UiLocalState,
    shaper: &mut TextShaper,
    intents: &mut Vec<UiIntent>,
) {
    local.sync_selected_card(vm.snapshot, vm.selected_card_id);

    let total_docs = vm.snapshot.documents.len();
    let total_cards = vm.snapshot.cards.len();
    ui.horizontal(|ui| {
        if ui
            .add(
                egui::Button::selectable(
                    local.inspector_tab == InspectorTab::Documents,
                    format!("文档 ({total_docs})"),
                )
                .small(),
            )
            .clicked()
        {
            local.inspector_tab = InspectorTab::Documents;
        }
        if ui
            .add(
                egui::Button::selectable(
                    local.inspector_tab == InspectorTab::CardPool,
                    format!("卡片 ({total_cards})"),
                )
                .small(),
            )
            .clicked()
        {
            local.inspector_tab = InspectorTab::CardPool;
        }
        if ui
            .add(
                egui::Button::selectable(local.inspector_tab == InspectorTab::Details, "详情")
                    .small(),
            )
            .clicked()
        {
            local.inspector_tab = InspectorTab::Details;
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .small_button("×")
                .on_hover_text("收起检查器 (Esc / Ctrl+I)")
                .clicked()
            {
                local.inspector_open = false;
            }
        });
    });

    ui.add_space(theme::SPACE_XS);
    ui.add(egui::Separator::default().horizontal());
    ui.add_space(theme::SPACE_XS);

    if local.inspector_tab == InspectorTab::Documents {
        render_documents_tab(ui, vm, local, intents);
        return;
    }
    if local.inspector_tab == InspectorTab::CardPool {
        render_card_pool_tab(ui, vm, local, intents);
        return;
    }

    let Some(card) = vm
        .selected_card_id
        .and_then(|id| vm.snapshot.cards.get(&id))
    else {
        ui.label(
            egui::RichText::new("未选中卡片")
                .size(theme::FONT_SUBHEAD)
                .color(theme::TEXT_PRIMARY),
        );
        ui.add_space(theme::SPACE_XS);
        ui.label(
            egui::RichText::new("在左侧阅读器点击批注、或在脑图中选中节点以查看详情。")
                .size(theme::FONT_BODY)
                .color(theme::TEXT_SECONDARY),
        );
        ui.add_space(theme::SPACE_SM);
        ui.separator();
        ui.add_space(theme::SPACE_XS);
        ui.label(
            egui::RichText::new(format!(
                "工作区：{} 篇文档 · {} 张卡片 · {} 个脑图节点 · {} 条链接",
                vm.snapshot.documents.len(),
                vm.snapshot.cards.len(),
                vm.snapshot.mindmap_nodes.len(),
                vm.snapshot.card_links.len()
            ))
            .size(theme::FONT_CAPTION)
            .color(theme::TEXT_SECONDARY),
        );

        if !vm.snapshot.cards.is_empty() {
            ui.add_space(theme::SPACE_SM);
            ui.label(
                egui::RichText::new("全部卡片")
                    .size(theme::FONT_CAPTION)
                    .color(theme::TEXT_TERTIARY),
            );
            egui::ScrollArea::vertical()
                .id_salt("inspector_card_list_empty")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for card in vm.snapshot.cards.values() {
                        let label = card_list_label(card, 24);
                        if ui.add(egui::Button::new(label).truncate()).clicked() {
                            intents.push(UiIntent::SelectCard(card.id));
                        }
                    }
                });
        }
        return;
    };

    egui::ScrollArea::vertical()
        .id_salt("inspector_card_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // Top card: full-width double-click title row + adaptive screenshot preview & source jump
            let header_frame = theme::card_group_frame();
            let header_inner_w = card_frame_inner_width(ui, &header_frame);
            header_frame.show(ui, |ui| {
                ui.set_max_width(header_inner_w);
                ui.set_width(header_inner_w);

                if local.inspector_title_editing {
                    let just_opened = local.inspector_title_just_opened;
                    let edit_resp = ui.add(
                        egui::TextEdit::singleline(&mut local.inspector_title_draft)
                            .id_salt(("inspector_title_edit", card.id))
                            .desired_width(header_inner_w)
                            .hint_text("输入自定义标题（清空恢复默认编号）"),
                    );
                    if just_opened {
                        edit_resp.request_focus();
                        local.inspector_title_just_opened = false;
                    }
                    let (cancel_pressed, enter_pressed) = ui.input(|i| {
                        let cancel = i.key_pressed(egui::Key::Escape)
                            || (i.key_pressed(egui::Key::G)
                                && (i.modifiers.ctrl || i.modifiers.command));
                        let enter = i.key_pressed(egui::Key::Enter);
                        (cancel, enter)
                    });
                    if cancel_pressed {
                        local.inspector_title_editing = false;
                        local.inspector_title_just_opened = false;
                        local.inspector_title_draft.clear();
                    } else if enter_pressed || (!just_opened && edit_resp.lost_focus()) {
                        let trimmed = local.inspector_title_draft.trim();
                        let title = if trimmed.is_empty() {
                            None
                        } else {
                            Some(trimmed.to_owned())
                        };
                        intents.push(UiIntent::SetCardTitle {
                            card_id: card.id,
                            title,
                        });
                        local.inspector_title_editing = false;
                        local.inspector_title_just_opened = false;
                    }
                } else {
                    let title_row = ui.scope_builder(
                        egui::UiBuilder::new()
                            .id_salt(("inspector_title_row", card.id))
                            .sense(egui::Sense::click()),
                        |ui| {
                            let row_frame = egui::Frame::NONE
                                .corner_radius(theme::corner_sm())
                                .inner_margin(egui::Margin::symmetric(theme::SPACE_XS as i8, 2));
                            let row_inner_w = (header_inner_w
                                - f32::from(row_frame.inner_margin.left)
                                - f32::from(row_frame.inner_margin.right))
                            .max(64.0);
                            let mut prepared = row_frame.begin(ui);
                            {
                                let ui = &mut prepared.content_ui;
                                ui.set_max_width(row_inner_w);
                                ui.set_width(row_inner_w);
                                ui.horizontal(|ui| {
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(card.seq_label())
                                                .size(theme::FONT_CAPTION)
                                                .color(theme::ACCENT)
                                                .strong(),
                                        )
                                        .selectable(false),
                                    );
                                    if let Some(title) = card.custom_title_trimmed() {
                                        ui.add(
                                            egui::Label::new(
                                                egui::RichText::new(title)
                                                    .size(theme::FONT_SUBHEAD)
                                                    .color(theme::TEXT_PRIMARY)
                                                    .strong(),
                                            )
                                            .truncate()
                                            .selectable(false),
                                        );
                                    } else {
                                        ui.add(
                                            egui::Label::new(
                                                egui::RichText::new("双击命名...")
                                                    .size(theme::FONT_BODY)
                                                    .color(theme::TEXT_TERTIARY),
                                            )
                                            .truncate()
                                            .selectable(false),
                                        );
                                    }
                                });
                            }
                            let row_rect =
                                prepared.content_ui.min_rect() + prepared.frame.inner_margin;
                            if ui.rect_contains_pointer(row_rect) {
                                prepared.frame.fill = theme::SURFACE_SECONDARY;
                            }
                            prepared.end(ui);
                        },
                    );
                    let row_resp = title_row.response.on_hover_text("双击或按 F2 自定义标题");
                    if row_resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
                    }
                    if row_resp.double_clicked() {
                        local.inspector_title_editing = true;
                        local.inspector_title_just_opened = true;
                        local.inspector_title_draft =
                            card.custom_title_trimmed().unwrap_or("").to_owned();
                    }
                }

                ui.add_space(theme::SPACE_XS);
                ui.separator();
                ui.add_space(theme::SPACE_XS);

                // Adaptive screenshot preview + source doc/page + jump to source
                if let Some(anchor) = card.anchor_id.and_then(|aid| vm.snapshot.anchors.get(&aid)) {
                    if let AnchorPayload::Region {
                        image_blob_hash, ..
                    } = &anchor.payload
                    {
                        let matched_preview = vm
                            .region_preview
                            .filter(|p| p.blob_hash == image_blob_hash)
                            .map(|p| (p.texture_id, p.size_px))
                            .or_else(|| {
                                vm.card_region_textures
                                    .get(&card.id)
                                    .map(|t| (t.texture_id, t.size_px))
                            });
                        if let Some((texture_id, size_px)) = matched_preview {
                            let tex = egui::load::SizedTexture::new(
                                texture_id,
                                egui::vec2(size_px[0].max(1) as f32, size_px[1].max(1) as f32),
                            );
                            let max_w = header_inner_w.max(64.0);
                            let img_resp = ui
                                .add(
                                    egui::Image::from_texture(tex)
                                        .max_size(egui::vec2(max_w, 180.0))
                                        .corner_radius(theme::corner_sm())
                                        .sense(egui::Sense::click()),
                                )
                                .on_hover_text("点击回溯原文");
                            if img_resp.hovered() {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            if img_resp.clicked() {
                                intents.push(UiIntent::JumpToCardSource { card_id: card.id });
                            }
                        } else {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(format!(
                                        "区域截图（{}）",
                                        truncate_preview(image_blob_hash, 16)
                                    ))
                                    .size(theme::FONT_CAPTION)
                                    .color(theme::TEXT_TERTIARY),
                                )
                                .truncate(),
                            );
                        }
                        ui.add_space(theme::SPACE_XS);
                    }

                    let doc_title = vm
                        .snapshot
                        .documents
                        .get(&anchor.doc_id)
                        .map_or("未知文档", |d| d.title.as_str());
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("回溯原文").clicked() {
                                intents.push(UiIntent::JumpToCardSource { card_id: card.id });
                            }
                            ui.with_layout(
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(format!(
                                                "{} · 第 {} 页",
                                                truncate_preview(doc_title, 18),
                                                anchor.page_idx + 1
                                            ))
                                            .size(theme::FONT_CAPTION)
                                            .color(theme::TEXT_SECONDARY),
                                        )
                                        .truncate(),
                                    );
                                },
                            );
                        });
                    });
                } else {
                    ui.label(
                        egui::RichText::new("独立知识卡片（未绑定原文锚点）")
                            .size(theme::FONT_CAPTION)
                            .color(theme::TEXT_TERTIARY),
                    );
                }
            });

            // Merged multi-anchor quick jump list (1 Card : N Anchors)
            let all_anchors = card.all_anchor_ids();
            if all_anchors.len() > 1 {
                ui.add_space(theme::SPACE_XS);
                let anchors_frame = theme::card_group_frame();
                let anchors_inner_w = card_frame_inner_width(ui, &anchors_frame);
                anchors_frame.show(ui, |ui| {
                    ui.set_max_width(anchors_inner_w);
                    ui.set_width(anchors_inner_w);
                    ui.label(
                        egui::RichText::new(format!("已合并 {} 处原文锚点", all_anchors.len()))
                            .size(theme::FONT_CAPTION)
                            .color(theme::TEXT_SECONDARY),
                    );
                    ui.add_space(theme::SPACE_XS);
                    ui.horizontal_wrapped(|ui| {
                        for (idx, aid) in all_anchors.iter().enumerate() {
                            let page_label = vm.snapshot.anchors.get(aid).map_or_else(
                                || format!("锚点 {}", idx + 1),
                                |a| format!("锚点 {} · 第 {} 页", idx + 1, a.page_idx + 1),
                            );
                            if ui.small_button(page_label).clicked() {
                                intents.push(UiIntent::SelectAnchor(*aid));
                            }
                        }
                    });
                });
            }

            ui.add_space(theme::SPACE_XS);

            // Mind map membership action
            let map_nodes: Vec<_> = vm
                .snapshot
                .mindmap_nodes
                .values()
                .filter(|n| n.card_id == card.id)
                .collect();
            if map_nodes.is_empty() {
                if ui.button("加入脑图").clicked() {
                    intents.push(UiIntent::AddCardToMindMap {
                        card_id: card.id,
                        parent_id: vm.selected_node_id,
                    });
                }
            } else {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        egui::RichText::new(format!("已在脑图中（{} 个节点）", map_nodes.len()))
                            .size(theme::FONT_CAPTION)
                            .color(theme::TEXT_SECONDARY),
                    );
                    if let Some(node) = map_nodes.first() {
                        if vm.selected_node_id != Some(node.id)
                            && ui.small_button("定位节点").clicked()
                        {
                            intents.push(UiIntent::SelectMindMapNode(node.id));
                        }
                    }
                });
            }

            ui.add_space(theme::SPACE_SM);
            ui.separator();
            ui.add_space(theme::SPACE_SM);

            // Markdown note: cached rendered preview by default, click or "编辑" to switch to TextEdit
            let mut commit_and_exit_edit = false;
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("Markdown 批注")
                        .size(theme::FONT_SUBHEAD)
                        .color(theme::TEXT_PRIMARY)
                        .strong(),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if local.inspector_note_editing {
                        if ui.small_button("完成").clicked() {
                            commit_and_exit_edit = true;
                        }
                    } else if ui.small_button("编辑").clicked() {
                        local.inspector_note_editing = true;
                        local.inspector_note_just_opened = true;
                    }
                });
            });
            ui.add_space(theme::SPACE_XS);

            let wrap_width = (ui.available_width() - 4.0).max(120.0);
            if local.inspector_note_editing {
                let edit_resp = ui.add(
                    egui::TextEdit::multiline(&mut local.note_draft)
                        .desired_rows(5)
                        .desired_width(wrap_width)
                        .hint_text("在此输入 Markdown 批注…"),
                );
                if local.inspector_note_just_opened {
                    edit_resp.request_focus();
                    local.inspector_note_just_opened = false;
                } else if edit_resp.lost_focus() {
                    commit_and_exit_edit = true;
                }

                let shaped = shaper.measure_wrapped_text(
                    &local.note_draft,
                    theme::FONT_BODY,
                    theme::FONT_BODY + theme::SPACE_XS,
                    wrap_width,
                );
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(format!(
                            "{} 行 · {:.0}×{:.0}px",
                            shaped.line_count, shaped.width, shaped.height
                        ))
                        .size(theme::FONT_CAPTION)
                        .color(theme::TEXT_TERTIARY),
                    );
                    if ui
                        .add_enabled(
                            local.note_draft != card.note_markdown,
                            egui::Button::new("保存批注").small(),
                        )
                        .clicked()
                    {
                        intents.push(UiIntent::UpdateCardNote {
                            card_id: card.id,
                            note_markdown: local.note_draft.clone(),
                        });
                    }
                });

                if commit_and_exit_edit {
                    if local.note_draft != card.note_markdown {
                        intents.push(UiIntent::UpdateCardNote {
                            card_id: card.id,
                            note_markdown: local.note_draft.clone(),
                        });
                    }
                    local.inspector_note_editing = false;
                    local.inspector_note_just_opened = false;
                }
            } else {
                let preview_card_frame = theme::card_group_frame();
                let preview_inner_w = card_frame_inner_width(ui, &preview_card_frame);
                let preview_frame = preview_card_frame.show(ui, |ui| {
                    ui.set_max_width(preview_inner_w);
                    ui.set_width(preview_inner_w);
                    if local.note_draft.trim().is_empty() {
                        ui.label(
                            egui::RichText::new("点击此处或「编辑」输入 Markdown 批注…")
                                .size(theme::FONT_BODY)
                                .color(theme::TEXT_TERTIARY),
                        );
                    } else {
                        let cached = local
                            .markdown_cache
                            .get_or_parse(&local.note_draft, preview_inner_w);
                        markdown_view::render_markdown_blocks(ui, &cached, theme::FONT_BODY);
                    }
                });
                let click_resp = ui.interact(
                    preview_frame.response.rect,
                    ui.make_persistent_id(("inspector_note_preview_click", card.id)),
                    egui::Sense::click(),
                );
                if click_resp
                    .on_hover_text("点击切换为 Markdown 编辑模式")
                    .clicked()
                {
                    local.inspector_note_editing = true;
                    local.inspector_note_just_opened = true;
                }
            }

            ui.add_space(theme::SPACE_SM);
            ui.separator();
            ui.add_space(theme::SPACE_SM);

            // Compact tag chips editor
            let tags_frame = theme::card_group_frame();
            let tags_inner_w = card_frame_inner_width(ui, &tags_frame);
            tags_frame.show(ui, |ui| {
                ui.set_max_width(tags_inner_w);
                ui.set_width(tags_inner_w);
                ui.label(
                    egui::RichText::new("标签")
                        .size(theme::FONT_SUBHEAD)
                        .color(theme::TEXT_PRIMARY)
                        .strong(),
                );
                ui.add_space(theme::SPACE_XS);
                if card.tags.is_empty() {
                    ui.label(
                        egui::RichText::new("暂无标签")
                            .size(theme::FONT_CAPTION)
                            .color(theme::TEXT_TERTIARY),
                    );
                } else {
                    let mut remove_idx: Option<usize> = None;
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing =
                            egui::vec2(theme::SPACE_XS, theme::SPACE_XS);
                        for (idx, tag) in card.tags.iter().enumerate() {
                            egui::Frame::NONE
                                .fill(theme::SURFACE_SECONDARY)
                                .stroke(egui::Stroke::new(1.0, theme::BORDER_SUBTLE))
                                .corner_radius(theme::corner_sm())
                                .inner_margin(egui::Margin::symmetric(theme::SPACE_XS as i8, 2))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 3.0;
                                        ui.add(
                                            egui::Label::new(
                                                egui::RichText::new(tag)
                                                    .size(theme::FONT_CAPTION)
                                                    .color(theme::TEXT_PRIMARY),
                                            )
                                            .selectable(false),
                                        );
                                        let rm_btn = egui::Button::new(
                                            egui::RichText::new("×")
                                                .size(theme::FONT_CAPTION)
                                                .color(theme::TEXT_SECONDARY),
                                        )
                                        .frame(false);
                                        if ui.add(rm_btn).on_hover_text("移除标签").clicked() {
                                            remove_idx = Some(idx);
                                        }
                                    });
                                });
                        }
                    });
                    if let Some(idx) = remove_idx {
                        let mut next_tags = card.tags.clone();
                        if idx < next_tags.len() {
                            next_tags.remove(idx);
                            intents.push(UiIntent::UpdateCardTags {
                                card_id: card.id,
                                tags: next_tags,
                            });
                        }
                    }
                }
                ui.add_space(theme::SPACE_XS);
                let tag_edit_resp = ui.add(
                    egui::TextEdit::singleline(&mut local.inspector_new_tag_input)
                        .id_salt(("inspector_new_tag_input", card.id))
                        .desired_width(tags_inner_w)
                        .hint_text("输入标签后按 Enter 添加..."),
                );
                let tag_enter = (tag_edit_resp.has_focus() || tag_edit_resp.lost_focus())
                    && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if tag_enter {
                    let trimmed = local.inspector_new_tag_input.trim();
                    if !trimmed.is_empty() {
                        let mut next_tags = card.tags.clone();
                        if !next_tags.iter().any(|existing| existing.trim() == trimmed) {
                            next_tags.push(trimmed.to_owned());
                            intents.push(UiIntent::UpdateCardTags {
                                card_id: card.id,
                                tags: next_tags,
                            });
                        }
                        local.inspector_new_tag_input.clear();
                    }
                }
            });

            ui.add_space(theme::SPACE_SM);
            ui.separator();
            ui.add_space(theme::SPACE_SM);

            // Bidirectional Links Panel
            ui.label(
                egui::RichText::new("双向链接")
                    .size(theme::FONT_SUBHEAD)
                    .color(theme::TEXT_PRIMARY)
                    .strong(),
            );
            ui.add_space(theme::SPACE_XS);

            let outgoing = vm.link_index.outgoing_links(card.id);
            ui.label(
                egui::RichText::new(format!("正链 ({})", outgoing.len()))
                    .size(theme::FONT_CAPTION)
                    .color(theme::TEXT_SECONDARY),
            );
            if outgoing.is_empty() {
                ui.label(
                    egui::RichText::new("暂无正链")
                        .size(theme::FONT_CAPTION)
                        .color(theme::TEXT_TERTIARY),
                );
            } else {
                for link in outgoing {
                    let target_title = vm
                        .snapshot
                        .cards
                        .get(&link.target_id)
                        .map_or_else(|| "(卡片缺失)".to_owned(), |c| card_list_label(c, 20));
                    let display = match &link.label {
                        Some(lbl) if !lbl.trim().is_empty() => {
                            format!("[{}] → {}", truncate_preview(lbl, 10), target_title)
                        }
                        _ => format!("→ {target_title}"),
                    };
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("×").on_hover_text("删除链接").clicked() {
                                intents.push(UiIntent::RemoveCardLink { link_id: link.id });
                            }
                            ui.with_layout(
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    if ui.add(egui::Button::new(display).truncate()).clicked() {
                                        intents.push(UiIntent::SelectCard(link.target_id));
                                    }
                                },
                            );
                        });
                    });
                }
            }

            ui.add_space(theme::SPACE_XS);

            let incoming = vm.link_index.incoming_links(card.id);
            ui.label(
                egui::RichText::new(format!("反链 ({})", incoming.len()))
                    .size(theme::FONT_CAPTION)
                    .color(theme::TEXT_SECONDARY),
            );
            if incoming.is_empty() {
                ui.label(
                    egui::RichText::new("暂无反链")
                        .size(theme::FONT_CAPTION)
                        .color(theme::TEXT_TERTIARY),
                );
            } else {
                for link in incoming {
                    let source_title = vm
                        .snapshot
                        .cards
                        .get(&link.source_id)
                        .map_or_else(|| "(卡片缺失)".to_owned(), |c| card_list_label(c, 20));
                    let display = match &link.label {
                        Some(lbl) if !lbl.trim().is_empty() => {
                            format!("{} —[{}]→", source_title, truncate_preview(lbl, 10))
                        }
                        _ => format!("{source_title} →"),
                    };
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("×").on_hover_text("删除链接").clicked() {
                                intents.push(UiIntent::RemoveCardLink { link_id: link.id });
                            }
                            ui.with_layout(
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    if ui.add(egui::Button::new(display).truncate()).clicked() {
                                        intents.push(UiIntent::SelectCard(link.source_id));
                                    }
                                },
                            );
                        });
                    });
                }
            }

            ui.add_space(theme::SPACE_SM);

            if local
                .link_target_card_id
                .is_some_and(|tid| tid == card.id || !vm.snapshot.cards.contains_key(&tid))
            {
                local.link_target_card_id = None;
            }

            let new_link_frame = theme::card_group_frame();
            let new_link_inner_w = card_frame_inner_width(ui, &new_link_frame);
            new_link_frame.show(ui, |ui| {
                ui.set_max_width(new_link_inner_w);
                ui.set_width(new_link_inner_w);
                ui.label(
                    egui::RichText::new("新建链接")
                        .size(theme::FONT_CAPTION)
                        .color(theme::TEXT_SECONDARY),
                );
                let target_preview = local
                    .link_target_card_id
                    .and_then(|tid| vm.snapshot.cards.get(&tid))
                    .map_or_else(|| "选择目标卡片…".to_owned(), |c| card_list_label(c, 22));
                egui::ComboBox::from_id_salt(("inspector_link_target", card.id))
                    .selected_text(target_preview)
                    .width(new_link_inner_w.max(120.0))
                    .show_ui(ui, |ui| {
                        for candidate in vm.snapshot.cards.values() {
                            if candidate.id == card.id {
                                continue;
                            }
                            let selected = local.link_target_card_id == Some(candidate.id);
                            let shown = card_list_label(candidate, 24);
                            if ui.selectable_label(selected, shown).clicked() {
                                local.link_target_card_id = Some(candidate.id);
                            }
                        }
                    });

                ui.add_space(theme::SPACE_XS);
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut local.link_label_draft)
                            .desired_width((new_link_inner_w - 88.0).max(64.0))
                            .hint_text("关系说明（可选）"),
                    );
                    let can_add = local
                        .link_target_card_id
                        .is_some_and(|tid| tid != card.id && vm.snapshot.cards.contains_key(&tid));
                    if ui
                        .add_enabled(can_add, egui::Button::new("添加链接"))
                        .clicked()
                    {
                        if let Some(target_id) = local.link_target_card_id {
                            let trimmed = local.link_label_draft.trim();
                            let label = if trimmed.is_empty() {
                                None
                            } else {
                                Some(trimmed.to_owned())
                            };
                            intents.push(UiIntent::CreateCardLink {
                                source_id: card.id,
                                target_id,
                                label,
                            });
                            local.link_label_draft.clear();
                        }
                    }
                });
            });

            ui.add_space(theme::SPACE_MD);
            ui.add(egui::Separator::default().horizontal());
            ui.add_space(theme::SPACE_SM);

            let delete_btn = egui::Button::new(
                egui::RichText::new("彻底删除卡片")
                    .size(theme::FONT_BODY)
                    .color(theme::STATUS_DANGER),
            )
            .fill(theme::STATUS_DANGER_SOFT)
            .stroke(egui::Stroke::new(1.0, theme::STATUS_DANGER));
            if ui
                .add(delete_btn)
                .on_hover_text("彻底删除卡片、脑图节点、PDF 锚点与双链（可 Ctrl+Z 撤销）")
                .clicked()
            {
                intents.push(UiIntent::DeleteCardPermanently { card_id: card.id });
            }
        });
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use gloss_core::{Command, DocumentFingerprint, DocumentFormat, DomainEvent, WorkspaceState};
    use gloss_graph::{ForestIndex, LinkIndex};

    use super::*;

    fn collect_card_rects_and_text_centers(
        shapes: &[egui::epaint::ClippedShape],
    ) -> (Vec<egui::Rect>, Vec<(String, egui::Pos2)>) {
        fn walk(
            shape: &egui::Shape,
            cards: &mut Vec<egui::Rect>,
            texts: &mut Vec<(String, egui::Pos2)>,
        ) {
            match shape {
                egui::Shape::Rect(r) => {
                    if r.corner_radius == theme::corner_md()
                        && r.fill == theme::SURFACE_ELEVATED
                        && r.rect.width() > 150.0
                    {
                        cards.push(r.rect);
                    }
                }
                egui::Shape::Text(t) => {
                    let center = t.pos + t.galley.size() * 0.5;
                    texts.push((t.galley.text().to_owned(), center));
                }
                egui::Shape::Vec(v) => {
                    for s in v {
                        walk(s, cards, texts);
                    }
                }
                _ => {}
            }
        }

        let mut cards = Vec::new();
        let mut texts = Vec::new();
        for clipped in shapes {
            walk(&clipped.shape, &mut cards, &mut texts);
        }
        cards.sort_by(|a, b| a.min.y.total_cmp(&b.min.y));
        (cards, texts)
    }

    fn simulate_click(
        ctx: &egui::Context,
        screen_rect: egui::Rect,
        pos: egui::Pos2,
        t_start: f64,
        vm: &UiViewModel<'_>,
        local: &mut UiLocalState,
        shaper: &mut TextShaper,
    ) -> Vec<UiIntent> {
        let mut intents = Vec::new();
        for (step, (pressed, t)) in [
            (None, t_start),
            (Some(true), t_start + 0.02),
            (Some(false), t_start + 0.04),
        ]
        .into_iter()
        .enumerate()
        {
            let events = match pressed {
                None => vec![egui::Event::PointerMoved(pos)],
                Some(is_down) => {
                    if step == 1 {
                        vec![
                            egui::Event::PointerMoved(pos),
                            egui::Event::PointerButton {
                                pos,
                                button: egui::PointerButton::Primary,
                                pressed: is_down,
                                modifiers: egui::Modifiers::NONE,
                            },
                        ]
                    } else {
                        vec![egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed: is_down,
                            modifiers: egui::Modifiers::NONE,
                        }]
                    }
                }
            };
            let out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen_rect),
                    time: Some(t),
                    events,
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        render_inspector_pane(ui, vm, local, shaper, &mut intents);
                    });
                },
            );
            out.drop_without_applying_deltas();
        }
        intents
    }

    #[test]
    fn documents_tab_full_card_click_switches_document_and_delete_button_is_isolated() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::empty());
        theme::apply_theme(&ctx);

        let mut state = WorkspaceState::new();
        let ev1 = state
            .apply(Command::RegisterDocument {
                doc_id: None,
                title: "Alpha 文档".to_owned(),
                file_path: "/tmp/alpha.pdf".to_owned(),
                relative_path: Some("alpha.pdf".to_owned()),
                format: DocumentFormat::Pdf,
                page_count: 10,
                fingerprint: DocumentFingerprint {
                    file_size: 1024,
                    head_tail_blake3: "alpha_hash".to_owned(),
                },
                now_ms: 1,
            })
            .unwrap();
        let doc1_id = match &ev1[0] {
            DomainEvent::DocumentRegistered(d) => d.id,
            _ => unreachable!(),
        };

        let ev2 = state
            .apply(Command::RegisterDocument {
                doc_id: None,
                title: "Beta 文档".to_owned(),
                file_path: "/tmp/beta.pdf".to_owned(),
                relative_path: Some("sub/beta.pdf".to_owned()),
                format: DocumentFormat::Pdf,
                page_count: 24,
                fingerprint: DocumentFingerprint {
                    file_size: 2048,
                    head_tail_blake3: "beta_hash".to_owned(),
                },
                now_ms: 2,
            })
            .unwrap();
        let doc2_id = match &ev2[0] {
            DomainEvent::DocumentRegistered(d) => d.id,
            _ => unreachable!(),
        };

        let forest = ForestIndex::rebuild(state.snapshot());
        let links = LinkIndex::rebuild(state.snapshot());
        let empty_page_tex = HashMap::new();
        let empty_region_tex = HashMap::new();
        let empty_doc_exists = HashMap::new();
        let open_tabs = [doc1_id];
        let vm = UiViewModel {
            snapshot: state.snapshot(),
            forest: &forest,
            link_index: &links,
            active_doc_id: Some(doc1_id),
            open_doc_tabs: &open_tabs,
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
            can_undo: false,
            can_redo: false,
            backend_status: "hayro",
            status_message: None,
            status_undoable: false,
        };

        let screen_rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(360.0, 600.0));
        let mut local = UiLocalState::new();
        local.inspector_tab = InspectorTab::Documents;
        let mut shaper = TextShaper::new();

        // Warm-up frame to measure exact rendered card and button positions
        let mut warm_intents = Vec::new();
        let warm_out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen_rect),
                time: Some(0.1),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    render_inspector_pane(ui, &vm, &mut local, &mut shaper, &mut warm_intents);
                });
            },
        );
        let (card_rects, texts) = collect_card_rects_and_text_centers(&warm_out.shapes);
        warm_out.drop_without_applying_deltas();
        assert_eq!(card_rects.len(), 2, "expected 2 document cards");
        let doc2_rect = card_rects[1];

        // 1. Click on bottom-left metadata area (page count / blank padding, NOT the title)
        let metadata_click_pos = egui::pos2(doc2_rect.min.x + 18.0, doc2_rect.max.y - 10.0);
        let click_intents = simulate_click(
            &ctx,
            screen_rect,
            metadata_click_pos,
            0.2,
            &vm,
            &mut local,
            &mut shaper,
        );
        assert!(
            click_intents
                .iter()
                .any(|i| matches!(i, UiIntent::SelectDocument(id) if *id == doc2_id)),
            "clicking bottom-left metadata area of inactive doc card must emit SelectDocument(doc2_id), got: {click_intents:?}"
        );
        assert_eq!(
            local.pending_delete_doc_id, None,
            "clicking card body must not open delete confirmation"
        );

        // 2. Click on the "删除" button inside doc2 card -> must ONLY open delete confirmation
        let delete_btn_pos = texts
            .iter()
            .find(|(text, pos)| text == "删除" && doc2_rect.contains(*pos))
            .map(|(_, pos)| *pos)
            .expect("must find 删除 button inside doc2 card");
        let delete_intents = simulate_click(
            &ctx,
            screen_rect,
            delete_btn_pos,
            0.5,
            &vm,
            &mut local,
            &mut shaper,
        );
        assert_eq!(
            local.pending_delete_doc_id,
            Some(doc2_id),
            "clicking 删除 button must set pending_delete_doc_id"
        );
        assert!(
            !delete_intents
                .iter()
                .any(|i| matches!(i, UiIntent::SelectDocument(_))),
            "clicking 删除 button must NEVER emit SelectDocument, got: {delete_intents:?}"
        );
    }

    #[test]
    fn card_pool_tab_full_card_click_opens_details_and_action_buttons_are_isolated() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::empty());
        theme::apply_theme(&ctx);

        let mut state = WorkspaceState::new();
        let card_ev = state
            .apply(Command::CreateStandaloneCard {
                title_or_excerpt: "卡片池整卡点击测试摘录".to_owned(),
                note_markdown: String::new(),
                tags: Vec::new(),
                mindmap: None,
                now_ms: 10,
            })
            .unwrap();
        let card_id = match &card_ev[0] {
            DomainEvent::CardCreated(c) => c.id,
            _ => unreachable!(),
        };

        let forest = ForestIndex::rebuild(state.snapshot());
        let links = LinkIndex::rebuild(state.snapshot());
        let empty_page_tex = HashMap::new();
        let empty_region_tex = HashMap::new();
        let empty_doc_exists = HashMap::new();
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
            can_undo: false,
            can_redo: false,
            backend_status: "hayro",
            status_message: None,
            status_undoable: false,
        };

        let screen_rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(360.0, 600.0));
        let mut local = UiLocalState::new();
        local.inspector_tab = InspectorTab::CardPool;
        let mut shaper = TextShaper::new();

        // Warm-up frame
        let mut warm_intents = Vec::new();
        let warm_out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen_rect),
                time: Some(0.1),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    render_inspector_pane(ui, &vm, &mut local, &mut shaper, &mut warm_intents);
                });
            },
        );
        let (card_rects, texts) = collect_card_rects_and_text_centers(&warm_out.shapes);
        warm_out.drop_without_applying_deltas();
        assert_eq!(card_rects.len(), 1, "expected 1 card in card pool");
        let card_rect = card_rects[0];

        // 1. Click on the bottom-right blank body area (outside the title and outside action buttons)
        let body_click_pos = egui::pos2(card_rect.max.x - 16.0, card_rect.max.y - 12.0);
        let click_intents = simulate_click(
            &ctx,
            screen_rect,
            body_click_pos,
            0.2,
            &vm,
            &mut local,
            &mut shaper,
        );
        assert!(
            click_intents
                .iter()
                .any(|i| matches!(i, UiIntent::SelectCard(id) if *id == card_id)),
            "clicking card body outside title must emit SelectCard(card_id), got: {click_intents:?}"
        );
        assert_eq!(
            local.inspector_tab,
            InspectorTab::Details,
            "clicking card body must switch inspector_tab to Details"
        );

        // Switch back to CardPool tab to test "彻底删除" isolation
        local.inspector_tab = InspectorTab::CardPool;
        let del_btn_pos = texts
            .iter()
            .find(|(text, pos)| text == "彻底删除" && card_rect.contains(*pos))
            .map(|(_, pos)| *pos)
            .expect("must find 彻底删除 button inside card pool card");

        let delete_intents = simulate_click(
            &ctx,
            screen_rect,
            del_btn_pos,
            0.5,
            &vm,
            &mut local,
            &mut shaper,
        );
        assert!(
            delete_intents.iter().any(|i| matches!(
                i,
                UiIntent::DeleteCardPermanently { card_id: cid } if *cid == card_id
            )),
            "clicking 彻底删除 must emit DeleteCardPermanently, got: {delete_intents:?}"
        );
        assert!(
            !delete_intents
                .iter()
                .any(|i| matches!(i, UiIntent::SelectCard(_))),
            "clicking 彻底删除 must NEVER emit SelectCard, got: {delete_intents:?}"
        );
        assert_eq!(
            local.inspector_tab,
            InspectorTab::CardPool,
            "clicking 彻底删除 must not switch away from CardPool tab"
        );
    }

    #[test]
    fn details_panel_double_click_default_seq_title_edits_saves_and_clears_back_to_seq() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::empty());

        let mut state = WorkspaceState::new();
        let mut sixth_card_id = None;
        for idx in 1..=6 {
            let evs = state
                .apply(Command::CreateStandaloneCard {
                    title_or_excerpt: String::new(),
                    note_markdown: String::new(),
                    tags: Vec::new(),
                    mindmap: None,
                    now_ms: idx,
                })
                .unwrap();
            if idx == 6 {
                sixth_card_id = match &evs[0] {
                    DomainEvent::CardCreated(c) => Some(c.id),
                    _ => None,
                };
            }
        }
        let card_id = sixth_card_id.expect("6th card created");
        assert_eq!(state.snapshot().cards[&card_id].seq_label(), "#6");
        assert!(state.snapshot().cards[&card_id]
            .custom_title_trimmed()
            .is_none());

        let screen_rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(340.0, 600.0));
        let mut local = UiLocalState::new();
        local.inspector_tab = InspectorTab::Details;
        let mut shaper = TextShaper::new();

        let empty_page_tex = HashMap::new();
        let empty_region_tex = HashMap::new();
        let empty_doc_exists = HashMap::new();
        fn make_vm<'a>(
            snap: &'a gloss_core::WorkspaceSnapshot,
            forest: &'a ForestIndex,
            links: &'a LinkIndex,
            card_id: CardId,
            empty_page_tex: &'a HashMap<u32, crate::view_model::PageTextureView>,
            empty_region_tex: &'a HashMap<CardId, crate::view_model::CardRegionTexture>,
            empty_doc_exists: &'a HashMap<gloss_core::DocumentId, bool>,
        ) -> UiViewModel<'a> {
            UiViewModel {
                snapshot: snap,
                forest,
                link_index: links,
                active_doc_id: None,
                open_doc_tabs: &[],
                active_page_idx: 0,
                active_page_size_pt: None,
                active_doc_page_sizes_pt: &[],
                fit_to_width: true,
                zoom: 1.0,
                active_page_texture: None,
                active_page_textures: empty_page_tex,
                active_page_errors: None,
                region_preview: None,
                card_region_textures: empty_region_tex,
                doc_path_exists: empty_doc_exists,
                vault_dir_name: None,
                vault_dir_path: None,
                scroll_to_target: None,
                focused_anchor_id: None,
                selected_card_id: Some(card_id),
                selected_node_id: None,
                focus_mindmap_node_request: None,
                focus_sidebar_card_request: None,
                can_undo: false,
                can_redo: false,
                backend_status: "hayro",
                status_message: None,
                status_undoable: false,
            }
        }

        let forest = ForestIndex::rebuild(state.snapshot());
        let links = LinkIndex::rebuild(state.snapshot());
        let vm = make_vm(
            state.snapshot(),
            &forest,
            &links,
            card_id,
            &empty_page_tex,
            &empty_region_tex,
            &empty_doc_exists,
        );

        // Warm-up frame to locate "#6" + "双击命名..." row
        let mut warm_intents = Vec::new();
        let warm_out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen_rect),
                time: Some(0.1),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    render_inspector_pane(ui, &vm, &mut local, &mut shaper, &mut warm_intents);
                });
            },
        );
        let (_, texts) = collect_card_rects_and_text_centers(&warm_out.shapes);
        warm_out.drop_without_applying_deltas();
        assert!(texts.iter().any(|(t, _)| t == "#6"));
        let placeholder_pos = texts
            .iter()
            .find(|(t, _)| t == "双击命名...")
            .map(|(_, pos)| *pos)
            .expect("must render 双击命名... placeholder for untitled #6 card");

        // Double-click the title row (two quick clicks within egui double-click window)
        let _ = simulate_click(
            &ctx,
            screen_rect,
            placeholder_pos,
            0.20,
            &vm,
            &mut local,
            &mut shaper,
        );
        let _ = simulate_click(
            &ctx,
            screen_rect,
            placeholder_pos,
            0.28,
            &vm,
            &mut local,
            &mut shaper,
        );
        assert!(
            local.inspector_title_editing,
            "double-clicking #6 title row must enter edit mode"
        );
        assert!(local.inspector_title_draft.is_empty());

        // Focus frame, then type custom title and press Enter
        let mut focus_intents = Vec::new();
        let out_focus = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen_rect),
                time: Some(0.35),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    render_inspector_pane(ui, &vm, &mut local, &mut shaper, &mut focus_intents);
                });
            },
        );
        out_focus.drop_without_applying_deltas();

        local.inspector_title_draft = "自定义标题".to_owned();
        let mut save_intents = Vec::new();
        let out_save = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen_rect),
                time: Some(0.45),
                events: vec![egui::Event::Key {
                    key: egui::Key::Enter,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    render_inspector_pane(ui, &vm, &mut local, &mut shaper, &mut save_intents);
                });
            },
        );
        out_save.drop_without_applying_deltas();
        assert!(!local.inspector_title_editing);
        assert!(
            save_intents.iter().any(|i| matches!(
                i,
                UiIntent::SetCardTitle {
                    card_id: cid,
                    title: Some(t),
                } if *cid == card_id && t == "自定义标题"
            )),
            "expected SetCardTitle(Some(自定义标题)), got: {save_intents:?}"
        );

        // Apply custom title to state, re-enter edit mode, clear draft, and press Enter -> None
        state
            .apply(Command::SetCardTitle {
                card_id,
                title: Some("自定义标题".to_owned()),
                now_ms: 10,
            })
            .unwrap();
        let forest2 = ForestIndex::rebuild(state.snapshot());
        let links2 = LinkIndex::rebuild(state.snapshot());
        let vm2 = make_vm(
            state.snapshot(),
            &forest2,
            &links2,
            card_id,
            &empty_page_tex,
            &empty_region_tex,
            &empty_doc_exists,
        );

        let _ = simulate_click(
            &ctx,
            screen_rect,
            placeholder_pos,
            0.80,
            &vm2,
            &mut local,
            &mut shaper,
        );
        let _ = simulate_click(
            &ctx,
            screen_rect,
            placeholder_pos,
            0.88,
            &vm2,
            &mut local,
            &mut shaper,
        );
        assert!(local.inspector_title_editing);
        assert_eq!(local.inspector_title_draft, "自定义标题");

        local.inspector_title_draft.clear();
        let mut clear_intents = Vec::new();
        let out_clear = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen_rect),
                time: Some(0.95),
                events: vec![egui::Event::Key {
                    key: egui::Key::Enter,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    render_inspector_pane(ui, &vm2, &mut local, &mut shaper, &mut clear_intents);
                });
            },
        );
        out_clear.drop_without_applying_deltas();
        assert!(!local.inspector_title_editing);
        assert!(
            clear_intents.iter().any(|i| matches!(
                i,
                UiIntent::SetCardTitle {
                    card_id: cid,
                    title: None,
                } if *cid == card_id
            )),
            "clearing title and pressing Enter must emit SetCardTitle(None), got: {clear_intents:?}"
        );
    }

    #[test]
    fn details_panel_tag_chips_add_on_enter_and_remove_on_cross_without_readonly_excerpt() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::empty());

        let mut state = WorkspaceState::new();
        let evs = state
            .apply(Command::CreateStandaloneCard {
                title_or_excerpt: "遗留摘录".to_owned(),
                note_markdown: String::new(),
                tags: vec!["rust".to_owned()],
                mindmap: None,
                now_ms: 1,
            })
            .unwrap();
        let card_id = match &evs[0] {
            DomainEvent::CardCreated(c) => c.id,
            _ => unreachable!(),
        };

        let screen_rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(340.0, 680.0));
        let mut local = UiLocalState::new();
        local.inspector_tab = InspectorTab::Details;
        let mut shaper = TextShaper::new();
        let empty_page_tex = HashMap::new();
        let empty_region_tex = HashMap::new();
        let empty_doc_exists = HashMap::new();

        let forest = ForestIndex::rebuild(state.snapshot());
        let links = LinkIndex::rebuild(state.snapshot());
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
            selected_card_id: Some(card_id),
            selected_node_id: None,
            focus_mindmap_node_request: None,
            focus_sidebar_card_request: None,
            can_undo: false,
            can_redo: false,
            backend_status: "hayro",
            status_message: None,
            status_undoable: false,
        };

        // 1. Verify "原文摘录（只读）" is completely removed and existing chip "rust" is rendered
        let mut warm_intents = Vec::new();
        let warm_out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen_rect),
                time: Some(0.1),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    render_inspector_pane(ui, &vm, &mut local, &mut shaper, &mut warm_intents);
                });
            },
        );
        let (_, texts) = collect_card_rects_and_text_centers(&warm_out.shapes);
        warm_out.drop_without_applying_deltas();
        assert!(
            !texts.iter().any(|(t, _)| t.contains("原文摘录")),
            "Details panel must NOT render 原文摘录（只读）, found texts: {texts:?}"
        );
        let rust_pos = texts
            .iter()
            .find(|(t, _)| t == "rust")
            .map(|(_, pos)| *pos)
            .expect("must render rust tag chip");
        let input_hint_pos = texts
            .iter()
            .find(|(t, _)| t.contains("输入标签后按 Enter 添加"))
            .map(|(_, pos)| *pos)
            .expect("must render tag input hint");

        // 2. Click tag input, fill new tag, press Enter -> emits UpdateCardTags(["rust", "graph"])
        let _ = simulate_click(
            &ctx,
            screen_rect,
            input_hint_pos,
            0.2,
            &vm,
            &mut local,
            &mut shaper,
        );
        local.inspector_new_tag_input = "graph".to_owned();
        let mut add_intents = Vec::new();
        let out_add = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen_rect),
                time: Some(0.3),
                events: vec![egui::Event::Key {
                    key: egui::Key::Enter,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    render_inspector_pane(ui, &vm, &mut local, &mut shaper, &mut add_intents);
                });
            },
        );
        out_add.drop_without_applying_deltas();
        assert!(local.inspector_new_tag_input.is_empty());
        assert!(
            add_intents.iter().any(|i| matches!(
                i,
                UiIntent::UpdateCardTags { card_id: cid, tags }
                    if *cid == card_id && tags == &vec!["rust".to_owned(), "graph".to_owned()]
            )),
            "pressing Enter on tag input must emit UpdateCardTags, got: {add_intents:?}"
        );

        // 3. Click inline '×' next to "rust" chip -> emits UpdateCardTags([])
        let chip_cross_pos = texts
            .iter()
            .filter(|(t, pos)| t == "×" && (pos.y - rust_pos.y).abs() < 12.0)
            .min_by(|(_, a), (_, b)| {
                (a.x - rust_pos.x)
                    .abs()
                    .total_cmp(&(b.x - rust_pos.x).abs())
            })
            .map(|(_, pos)| *pos)
            .expect("must find inline × button next to rust tag chip");
        let rm_intents = simulate_click(
            &ctx,
            screen_rect,
            chip_cross_pos,
            0.5,
            &vm,
            &mut local,
            &mut shaper,
        );
        assert!(
            rm_intents.iter().any(|i| matches!(
                i,
                UiIntent::UpdateCardTags { card_id: cid, tags }
                    if *cid == card_id && tags.is_empty()
            )),
            "clicking chip × must remove tag and emit UpdateCardTags, got: {rm_intents:?}"
        );
    }
}
