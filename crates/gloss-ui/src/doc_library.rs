//! MarginNote-style floating PDF Document Library manager & safe removal confirmation overlay.

use std::collections::HashSet;

use gloss_core::{Document, DocumentId, WorkspaceSnapshot};

use crate::theme;
use crate::view_model::{
    clamp_to_viewport, truncate_preview, UiIntent, UiLocalState, UiViewModel, VIEWPORT_CLAMP_MARGIN,
};

/// Counts `(anchor_count, card_count)` associated with `doc_id` inside `snapshot`.
#[must_use]
pub fn count_document_associations(
    snapshot: &WorkspaceSnapshot,
    doc_id: DocumentId,
) -> (usize, usize) {
    let doc_anchor_ids: HashSet<_> = snapshot
        .anchors
        .values()
        .filter(|a| a.doc_id == doc_id)
        .map(|a| a.id)
        .collect();
    let anchor_count = doc_anchor_ids.len();
    let card_count = snapshot
        .cards
        .values()
        .filter(|c| {
            c.all_anchor_ids()
                .iter()
                .any(|aid| doc_anchor_ids.contains(aid))
        })
        .count();
    (anchor_count, card_count)
}

/// Renders the centered PDF Document Library overlay when `local.doc_library_open` is `true`.
pub fn render_doc_library_overlay(
    ctx: &egui::Context,
    vm: &UiViewModel<'_>,
    local: &mut UiLocalState,
    intents: &mut Vec<UiIntent>,
) {
    if !local.doc_library_open {
        return;
    }

    if let Some(pending_id) = local.pending_delete_doc_id {
        if !vm.snapshot.documents.contains_key(&pending_id) {
            local.pending_delete_doc_id = None;
        }
    }

    let viewport = ctx.content_rect();
    let safe_viewport = clamp_to_viewport(viewport, viewport, VIEWPORT_CLAMP_MARGIN);
    let target_w = (safe_viewport.width() - theme::SPACE_XL).clamp(320.0, 620.0);
    let area_id = egui::Id::unique("gloss_doc_library_overlay");
    let est_h = ctx
        .memory(|m| m.area_rect(area_id))
        .map_or(440.0, |r| r.height())
        .min(safe_viewport.height());

    let desired = egui::Rect::from_min_size(
        egui::pos2(
            viewport.center().x - target_w * 0.5,
            viewport.center().y - est_h * 0.5,
        ),
        egui::vec2(target_w, est_h),
    );
    let clamped = clamp_to_viewport(desired, viewport, VIEWPORT_CLAMP_MARGIN);

    let mut docs: Vec<&Document> = vm.snapshot.documents.values().collect();
    docs.sort_by(|a, b| {
        b.created_at_ms
            .cmp(&a.created_at_ms)
            .then_with(|| a.title.cmp(&b.title))
    });

    let area_resp = egui::Area::new(area_id)
        .order(egui::Order::Foreground)
        .fixed_pos(clamped.min)
        .constrain_to(safe_viewport)
        .show(ctx, |ui| {
            ui.set_width(clamped.width());
            theme::floating_pill_frame().show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.set_width((clamped.width() - theme::SPACE_XL).max(240.0));

                    // Header
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(format!("PDF 文档库（{} 篇）", docs.len()))
                                .size(theme::FONT_TITLE)
                                .color(theme::TEXT_PRIMARY)
                                .strong(),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .small_button("×")
                                .on_hover_text("关闭文档库 (Esc)")
                                .clicked()
                            {
                                local.pending_delete_doc_id = None;
                                local.doc_library_open = false;
                            }
                        });
                    });

                    ui.add_space(theme::SPACE_XS);
                    ui.add(egui::Separator::default().horizontal());
                    ui.add_space(theme::SPACE_SM);

                    // In-panel delete confirmation card
                    if let Some(pending_id) = local.pending_delete_doc_id {
                        if let Some(doc) = vm.snapshot.documents.get(&pending_id) {
                            let (anchors, cards) =
                                count_document_associations(vm.snapshot, pending_id);
                            egui::Frame::NONE
                                .fill(theme::STATUS_DANGER_SOFT)
                                .corner_radius(theme::corner_md())
                                .stroke(egui::Stroke::new(1.0, theme::STATUS_DANGER))
                                .inner_margin(egui::Margin::same(theme::SPACE_MD as i8))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "确认从文档库移除「{}」？",
                                            truncate_preview(&doc.title, 28)
                                        ))
                                        .size(theme::FONT_SUBHEAD)
                                        .color(theme::TEXT_PRIMARY)
                                        .strong(),
                                    );
                                    ui.add_space(theme::SPACE_XS);
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "将同时清理 {anchors} 条原文摘录锚点与 {cards} 张关联卡片（不会删除电脑本地原始 PDF 文件）。"
                                        ))
                                        .size(theme::FONT_BODY)
                                        .color(theme::TEXT_SECONDARY),
                                    );
                                    ui.add_space(theme::SPACE_SM);
                                    ui.horizontal(|ui| {
                                        if ui.button("取消").clicked() {
                                            local.pending_delete_doc_id = None;
                                        }
                                        let confirm_btn = egui::Button::new(
                                            egui::RichText::new("确认移除")
                                                .color(theme::TEXT_PRIMARY)
                                                .strong(),
                                        )
                                        .fill(theme::STATUS_DANGER)
                                        .stroke(egui::Stroke::new(1.0, theme::STATUS_DANGER));
                                        if ui.add(confirm_btn).clicked() {
                                            intents.push(UiIntent::RemoveDocument {
                                                doc_id: pending_id,
                                            });
                                            local.pending_delete_doc_id = None;
                                        }
                                    });
                                });
                            ui.add_space(theme::SPACE_SM);
                        }
                    }

                    // Document list
                    let max_scroll_h = (safe_viewport.height() - 180.0).clamp(120.0, 360.0);
                    egui::ScrollArea::vertical()
                        .id_salt("gloss_doc_library_scroll")
                        .max_height(max_scroll_h)
                        .show(ui, |ui| {
                            if docs.is_empty() {
                                ui.add_space(theme::SPACE_MD);
                                ui.label(
                                    egui::RichText::new("文档库为空，点击下方「导入 PDF…」开始精读。")
                                        .size(theme::FONT_BODY)
                                        .color(theme::TEXT_SECONDARY),
                                );
                                ui.add_space(theme::SPACE_MD);
                            } else {
                                for doc in &docs {
                                    let is_active = vm.active_doc_id == Some(doc.id);
                                    let (_, card_count) =
                                        count_document_associations(vm.snapshot, doc.id);
                                    let path_ok = vm
                                        .doc_path_exists
                                        .get(&doc.id)
                                        .copied()
                                        .unwrap_or(true);

                                    theme::card_group_frame().show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            ui.vertical(|ui| {
                                                ui.horizontal_wrapped(|ui| {
                                                    ui.label(
                                                        egui::RichText::new(truncate_preview(
                                                            &doc.title, 30,
                                                        ))
                                                        .size(theme::FONT_SUBHEAD)
                                                        .color(theme::TEXT_PRIMARY)
                                                        .strong(),
                                                    );
                                                    if is_active {
                                                        ui.label(
                                                            egui::RichText::new("当前打开")
                                                                .size(theme::FONT_CAPTION)
                                                                .color(theme::ACCENT),
                                                        );
                                                    }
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
                                                    if path_ok {
                                                        ui.label(
                                                            egui::RichText::new("路径正常")
                                                                .size(theme::FONT_CAPTION)
                                                                .color(theme::STATUS_SUCCESS),
                                                        );
                                                    } else {
                                                        ui.label(
                                                            egui::RichText::new("路径失效")
                                                                .size(theme::FONT_CAPTION)
                                                                .color(theme::STATUS_WARNING),
                                                        );
                                                    }
                                                });
                                            });

                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    let del_btn = egui::Button::new(
                                                        egui::RichText::new("删除")
                                                            .color(theme::STATUS_DANGER),
                                                    )
                                                    .small();
                                                    if ui
                                                        .add(del_btn)
                                                        .on_hover_text(
                                                            "从文档库移除该 PDF（不删除本地原文件）",
                                                        )
                                                        .clicked()
                                                    {
                                                        local.pending_delete_doc_id = Some(doc.id);
                                                    }

                                                    if ui
                                                        .add_enabled(
                                                            !is_active,
                                                            egui::Button::new("打开").small(),
                                                        )
                                                        .clicked()
                                                    {
                                                        intents.push(UiIntent::SelectDocument(
                                                            doc.id,
                                                        ));
                                                        local.doc_library_open = false;
                                                        local.pending_delete_doc_id = None;
                                                    }

                                                    if !path_ok
                                                        && ui
                                                            .small_button("重定位")
                                                            .on_hover_text(format!(
                                                                "原路径：{}",
                                                                doc.file_path
                                                            ))
                                                            .clicked()
                                                    {
                                                        intents.push(
                                                            UiIntent::RequestRelocateDocumentDialog {
                                                                doc_id: doc.id,
                                                            },
                                                        );
                                                    }
                                                },
                                            );
                                        });
                                    });
                                    ui.add_space(theme::SPACE_XS);
                                }
                            }
                        });

                    ui.add_space(theme::SPACE_XS);
                    ui.add(egui::Separator::default().horizontal());
                    ui.add_space(theme::SPACE_SM);

                    ui.horizontal(|ui| {
                        if ui.button("导入 PDF…").clicked() {
                            intents.push(UiIntent::RequestOpenDocumentDialog);
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("关闭").clicked() {
                                local.pending_delete_doc_id = None;
                                local.doc_library_open = false;
                            }
                        });
                    });
                });
            });
        });

    if area_resp.response.clicked_elsewhere() {
        local.pending_delete_doc_id = None;
        local.doc_library_open = false;
    }
}
