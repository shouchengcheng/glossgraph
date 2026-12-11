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

fn render_format_badge(ui: &mut egui::Ui, badge: &str) {
    egui::Frame::NONE
        .fill(theme::SURFACE_SECONDARY)
        .corner_radius(theme::corner_sm())
        .stroke(egui::Stroke::new(1.0, theme::BORDER_STRONG))
        .inner_margin(egui::Margin::symmetric(theme::SPACE_XS as i8, 1))
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(badge)
                    .size(theme::FONT_CAPTION)
                    .color(theme::ACCENT)
                    .strong(),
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

                let frame = if is_active {
                    theme::card_group_frame().stroke(egui::Stroke::new(1.5, theme::ACCENT))
                } else {
                    theme::card_group_frame()
                };

                frame.show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        render_format_badge(ui, doc.format.badge_label());
                        if ui
                            .add(
                                egui::Button::new(
                                    egui::RichText::new(truncate_preview(&doc.title, 18))
                                        .size(theme::FONT_BODY)
                                        .color(theme::TEXT_PRIMARY)
                                        .strong(),
                                )
                                .frame(false),
                            )
                            .on_hover_text(format!("打开文档：{}", doc.file_path))
                            .clicked()
                            && !is_active
                        {
                            intents.push(UiIntent::SelectDocument(doc.id));
                        }

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let del_btn = egui::Button::new(
                                egui::RichText::new("删除")
                                    .size(theme::FONT_CAPTION)
                                    .color(theme::STATUS_DANGER),
                            )
                            .small();
                            if ui
                                .add(del_btn)
                                .on_hover_text("移除文档记录（可选将原文件移入回收目录）")
                                .clicked()
                            {
                                local.doc_library_open = true;
                                local.pending_delete_doc_id = Some(doc.id);
                                local.delete_doc_move_to_trash = false;
                            }
                            if is_active {
                                ui.label(
                                    egui::RichText::new("当前")
                                        .size(theme::FONT_CAPTION)
                                        .color(theme::ACCENT),
                                );
                            }
                        });
                    });

                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            egui::RichText::new(format!(
                                "{} 页 · {} 张卡片",
                                doc.page_count, card_count
                            ))
                            .size(theme::FONT_CAPTION)
                            .color(theme::TEXT_SECONDARY),
                        );
                        if !path_ok {
                            ui.label(
                                egui::RichText::new("缺失")
                                    .size(theme::FONT_CAPTION)
                                    .color(theme::STATUS_WARNING),
                            );
                        }
                        if let Some(rel) = doc
                            .relative_path
                            .as_deref()
                            .filter(|p| !p.trim().is_empty())
                        {
                            ui.label(
                                egui::RichText::new(truncate_preview(rel, 24))
                                    .size(theme::FONT_CAPTION)
                                    .color(theme::TEXT_TERTIARY),
                            );
                        }
                    });
                });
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

                let frame = if is_selected {
                    theme::card_group_frame().stroke(egui::Stroke::new(1.5, theme::ACCENT))
                } else {
                    theme::card_group_frame()
                };

                frame.show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let (dot_rect, _) = ui.allocate_exact_size(
                            egui::vec2(theme::SPACE_SM, theme::SPACE_SM),
                            egui::Sense::hover(),
                        );
                        ui.painter()
                            .circle_filled(dot_rect.center(), theme::SPACE_XS, dot_color);

                        let title = card_list_label(card, 20);
                        if ui
                            .add(
                                egui::Button::new(
                                    egui::RichText::new(title)
                                        .size(theme::FONT_BODY)
                                        .color(theme::TEXT_PRIMARY),
                                )
                                .frame(false),
                            )
                            .on_hover_text("查看卡片详情")
                            .clicked()
                        {
                            intents.push(UiIntent::SelectCard(card.id));
                            local.inspector_tab = InspectorTab::Details;
                        }

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if on_map {
                                ui.label(
                                    egui::RichText::new("已入图")
                                        .size(theme::FONT_CAPTION)
                                        .color(theme::STATUS_SUCCESS),
                                );
                            } else {
                                ui.label(
                                    egui::RichText::new("未入图")
                                        .size(theme::FONT_CAPTION)
                                        .color(theme::TEXT_TERTIARY),
                                );
                            }
                        });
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
                        let max_w = ui.available_width().clamp(48.0, 120.0);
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
                        ui.label(
                            egui::RichText::new("区域截图卡片")
                                .size(theme::FONT_CAPTION)
                                .color(theme::TEXT_TERTIARY),
                        );
                    }

                    ui.add_space(theme::SPACE_XS);
                    ui.horizontal(|ui| {
                        if !on_map && ui.small_button("加入脑图").clicked() {
                            intents.push(UiIntent::AddCardToMindMap {
                                card_id: card.id,
                                parent_id: vm.selected_node_id,
                            });
                        }
                        let del_btn = egui::Button::new(
                            egui::RichText::new("彻底删除")
                                .size(theme::FONT_CAPTION)
                                .color(theme::STATUS_DANGER),
                        )
                        .small();
                        if ui
                            .add(del_btn)
                            .on_hover_text(
                                "彻底删除卡片、脑图节点、PDF 锚点与双链（可 Ctrl+Z 撤销）",
                            )
                            .clicked()
                        {
                            intents.push(UiIntent::DeleteCardPermanently { card_id: card.id });
                        }
                    });
                });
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
                .show(ui, |ui| {
                    for card in vm.snapshot.cards.values() {
                        let label = card_list_label(card, 24);
                        if ui.button(label).clicked() {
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
            // Explicit title (if set) + read-only source excerpt snapshot
            theme::card_group_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(card.seq_label())
                            .size(theme::FONT_CAPTION)
                            .color(theme::ACCENT)
                            .strong(),
                    );
                    if let Some(title) = card.custom_title_trimmed() {
                        ui.label(
                            egui::RichText::new(title)
                                .size(theme::FONT_SUBHEAD)
                                .color(theme::TEXT_PRIMARY)
                                .strong(),
                        );
                    }
                });
                ui.add_space(theme::SPACE_XS);
                ui.separator();
                ui.add_space(theme::SPACE_XS);
                ui.label(
                    egui::RichText::new("原文摘录（只读）")
                        .size(theme::FONT_CAPTION)
                        .color(theme::TEXT_TERTIARY),
                );
                ui.add_space(theme::SPACE_XS);
                if card.excerpt_text.trim().is_empty() {
                    ui.label(
                        egui::RichText::new("(无摘录正文)")
                            .size(theme::FONT_BODY)
                            .color(theme::TEXT_SECONDARY),
                    );
                } else {
                    ui.label(
                        egui::RichText::new(&card.excerpt_text)
                            .size(theme::FONT_BODY)
                            .color(theme::TEXT_PRIMARY),
                    );
                }
            });

            ui.add_space(theme::SPACE_SM);

            // Anchor metadata + Jump to Source + Region crop thumbnail
            if let Some(anchor) = card.anchor_id.and_then(|aid| vm.snapshot.anchors.get(&aid)) {
                let doc_title = vm
                    .snapshot
                    .documents
                    .get(&anchor.doc_id)
                    .map_or("未知文档", |d| d.title.as_str());

                theme::card_group_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            egui::RichText::new(format!(
                                "来源：{} · 第 {} 页",
                                truncate_preview(doc_title, 18),
                                anchor.page_idx + 1
                            ))
                            .size(theme::FONT_BODY)
                            .color(theme::TEXT_SECONDARY),
                        );
                        if ui.button("回溯原文").clicked() {
                            intents.push(UiIntent::JumpToCardSource { card_id: card.id });
                        }
                    });

                    if let AnchorPayload::Region {
                        image_blob_hash, ..
                    } = &anchor.payload
                    {
                        ui.add_space(theme::SPACE_XS);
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
                            let max_w = ui.available_width().max(64.0);
                            ui.add(
                                egui::Image::from_texture(tex)
                                    .max_size(egui::vec2(max_w, 180.0))
                                    .corner_radius(theme::corner_sm()),
                            );
                        } else {
                            ui.label(
                                egui::RichText::new(format!(
                                    "区域截图（{}）",
                                    truncate_preview(image_blob_hash, 16)
                                ))
                                .size(theme::FONT_CAPTION)
                                .color(theme::TEXT_TERTIARY),
                            );
                        }
                    }
                });
            } else {
                ui.label(
                    egui::RichText::new("独立知识卡片（未绑定原文锚点）")
                        .size(theme::FONT_CAPTION)
                        .color(theme::TEXT_TERTIARY),
                );
            }

            // Merged multi-anchor quick jump list (1 Card : N Anchors)
            let all_anchors = card.all_anchor_ids();
            if all_anchors.len() > 1 {
                ui.add_space(theme::SPACE_XS);
                theme::card_group_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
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

            let wrap_width = ui.available_width().max(120.0);
            if local.inspector_note_editing {
                let edit_resp = ui.add(
                    egui::TextEdit::multiline(&mut local.note_draft)
                        .desired_rows(5)
                        .desired_width(f32::INFINITY)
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
                let preview_frame = theme::card_group_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if local.note_draft.trim().is_empty() {
                        ui.label(
                            egui::RichText::new("点击此处或「编辑」输入 Markdown 批注…")
                                .size(theme::FONT_BODY)
                                .color(theme::TEXT_TERTIARY),
                        );
                    } else {
                        let cached = local
                            .markdown_cache
                            .get_or_parse(&local.note_draft, wrap_width);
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

            // Editable comma-separated tags
            ui.label(
                egui::RichText::new("标签")
                    .size(theme::FONT_SUBHEAD)
                    .color(theme::TEXT_PRIMARY)
                    .strong(),
            );
            ui.add_space(theme::SPACE_XS);
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut local.tags_draft)
                        .desired_width((ui.available_width() - 80.0).max(64.0))
                        .hint_text("多个标签用逗号分隔"),
                );
                if ui.button("保存标签").clicked() {
                    let tags = local
                        .tags_draft
                        .split([',', '，'])
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .collect();
                    intents.push(UiIntent::UpdateCardTags {
                        card_id: card.id,
                        tags,
                    });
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
                        if ui.button(display).clicked() {
                            intents.push(UiIntent::SelectCard(link.target_id));
                        }
                        if ui.small_button("×").on_hover_text("删除链接").clicked() {
                            intents.push(UiIntent::RemoveCardLink { link_id: link.id });
                        }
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
                        if ui.button(display).clicked() {
                            intents.push(UiIntent::SelectCard(link.source_id));
                        }
                        if ui.small_button("×").on_hover_text("删除链接").clicked() {
                            intents.push(UiIntent::RemoveCardLink { link_id: link.id });
                        }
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

            theme::card_group_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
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
                    .width(ui.available_width().max(120.0))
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
                            .desired_width((ui.available_width() - 88.0).max(64.0))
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
