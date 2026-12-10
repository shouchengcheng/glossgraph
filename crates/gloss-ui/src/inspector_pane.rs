//! Right progressive-disclosure drawer: Chinese card details, excerpt snapshot, region preview, notes/tags, and bidirectional links.

use gloss_core::AnchorPayload;

use crate::text_shaper::TextShaper;
use crate::theme;
use crate::view_model::{truncate_preview, UiIntent, UiLocalState, UiViewModel};

/// Renders the card inspector & bidirectional links drawer and appends user intents to `intents`.
pub fn render_inspector_pane(
    ui: &mut egui::Ui,
    vm: &UiViewModel<'_>,
    local: &mut UiLocalState,
    shaper: &mut TextShaper,
    intents: &mut Vec<UiIntent>,
) {
    local.sync_selected_card(vm.snapshot, vm.selected_card_id);

    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new("卡片详情")
                .size(theme::FONT_TITLE)
                .color(theme::TEXT_PRIMARY)
                .strong(),
        );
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
    ui.separator();
    ui.add_space(theme::SPACE_XS);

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
                        let preview = truncate_preview(&card.excerpt_text, 28);
                        let label = if preview.is_empty() {
                            format!("卡片 {}", truncate_preview(&card.id.to_string(), 8))
                        } else {
                            preview
                        };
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
                if let Some(title) = card
                    .title
                    .as_deref()
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                {
                    ui.label(
                        egui::RichText::new("节点标题")
                            .size(theme::FONT_CAPTION)
                            .color(theme::TEXT_TERTIARY),
                    );
                    ui.label(
                        egui::RichText::new(title)
                            .size(theme::FONT_SUBHEAD)
                            .color(theme::TEXT_PRIMARY)
                            .strong(),
                    );
                    ui.add_space(theme::SPACE_XS);
                    ui.separator();
                    ui.add_space(theme::SPACE_XS);
                }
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
                        if let Some(preview) = vm.region_preview {
                            if preview.blob_hash == image_blob_hash {
                                let tex = egui::load::SizedTexture::new(
                                    preview.texture_id,
                                    egui::vec2(
                                        preview.size_px[0].max(1) as f32,
                                        preview.size_px[1].max(1) as f32,
                                    ),
                                );
                                let max_w = ui.available_width().max(64.0);
                                ui.add(
                                    egui::Image::from_texture(tex)
                                        .max_size(egui::vec2(max_w, 180.0)),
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

            // Editable Markdown note + live TextShaper metrics
            ui.label(
                egui::RichText::new("Markdown 批注")
                    .size(theme::FONT_SUBHEAD)
                    .color(theme::TEXT_PRIMARY)
                    .strong(),
            );
            ui.add_space(theme::SPACE_XS);
            ui.add(
                egui::TextEdit::multiline(&mut local.note_draft)
                    .desired_rows(5)
                    .desired_width(f32::INFINITY)
                    .hint_text("在此输入 Markdown 批注…"),
            );
            let wrap_width = ui.available_width().max(120.0);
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
                        egui::Button::new("保存批注"),
                    )
                    .clicked()
                {
                    intents.push(UiIntent::UpdateCardNote {
                        card_id: card.id,
                        note_markdown: local.note_draft.clone(),
                    });
                }
            });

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
                    let target_title = vm.snapshot.cards.get(&link.target_id).map_or_else(
                        || "(卡片缺失)".to_owned(),
                        |c| truncate_preview(&c.excerpt_text, 22),
                    );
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
                    let source_title = vm.snapshot.cards.get(&link.source_id).map_or_else(
                        || "(卡片缺失)".to_owned(),
                        |c| truncate_preview(&c.excerpt_text, 22),
                    );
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
                    .map_or_else(
                        || "选择目标卡片…".to_owned(),
                        |c| truncate_preview(&c.excerpt_text, 24),
                    );
                egui::ComboBox::from_id_salt(("inspector_link_target", card.id))
                    .selected_text(target_preview)
                    .width(ui.available_width().max(120.0))
                    .show_ui(ui, |ui| {
                        for candidate in vm.snapshot.cards.values() {
                            if candidate.id == card.id {
                                continue;
                            }
                            let selected = local.link_target_card_id == Some(candidate.id);
                            let label = truncate_preview(&candidate.excerpt_text, 28);
                            let shown = if label.is_empty() {
                                format!("卡片 {}", truncate_preview(&candidate.id.to_string(), 8))
                            } else {
                                label
                            };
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
        });
}
