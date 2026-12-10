//! Left pane: pure PDF canvas, vector anchor overlays, pulse feedback, and in-place contextual popover.

use std::time::Duration;

use gloss_core::{
    Anchor, AnchorId, AnchorPayload, AnnotationColor, AnnotationStyle, NormQuad, NormRect,
};

use crate::theme;
use crate::view_model::{
    anchor_pulse_intensity, apply_region_resize_handle, clamp_to_viewport,
    compute_continuous_doc_layout, compute_visible_page_window, norm_rect_to_screen,
    screen_rect_to_norm, ActiveRegionResize, AnchorPulse, ContinuousDocLayout,
    PendingReaderSelection, ReaderToolMode, RegionResizeHandle, UiIntent, UiLocalState,
    UiViewModel, DEFAULT_PAGE_SIZE_PT, PAGE_VERTICAL_GAP_PT, READER_HORIZONTAL_MARGIN_PT,
    VIEWPORT_CLAMP_MARGIN,
};

const MIN_DRAG_PIXELS: f32 = 4.0;
const RESIZE_DEBOUNCE_SECS: f64 = 0.08;
const PANE_WIDTH_EPSILON_PT: f32 = 0.5;

const ALL_RESIZE_HANDLES: [RegionResizeHandle; 8] = [
    RegionResizeHandle::TopLeft,
    RegionResizeHandle::Top,
    RegionResizeHandle::TopRight,
    RegionResizeHandle::Right,
    RegionResizeHandle::BottomRight,
    RegionResizeHandle::Bottom,
    RegionResizeHandle::BottomLeft,
    RegionResizeHandle::Left,
];

fn region_handle_center(rect: egui::Rect, handle: RegionResizeHandle) -> egui::Pos2 {
    let cx = rect.center().x;
    let cy = rect.center().y;
    match handle {
        RegionResizeHandle::TopLeft => rect.left_top(),
        RegionResizeHandle::Top => egui::pos2(cx, rect.min.y),
        RegionResizeHandle::TopRight => rect.right_top(),
        RegionResizeHandle::Right => egui::pos2(rect.max.x, cy),
        RegionResizeHandle::BottomRight => rect.right_bottom(),
        RegionResizeHandle::Bottom => egui::pos2(cx, rect.max.y),
        RegionResizeHandle::BottomLeft => rect.left_bottom(),
        RegionResizeHandle::Left => egui::pos2(rect.min.x, cy),
    }
}

fn region_handle_cursor(handle: RegionResizeHandle) -> egui::CursorIcon {
    match handle {
        RegionResizeHandle::TopLeft | RegionResizeHandle::BottomRight => {
            egui::CursorIcon::ResizeNwSe
        }
        RegionResizeHandle::TopRight | RegionResizeHandle::BottomLeft => {
            egui::CursorIcon::ResizeNeSw
        }
        RegionResizeHandle::Top | RegionResizeHandle::Bottom => egui::CursorIcon::ResizeVertical,
        RegionResizeHandle::Left | RegionResizeHandle::Right => egui::CursorIcon::ResizeHorizontal,
    }
}

fn safe_pane_bound(pane_rect: egui::Rect, viewport: egui::Rect) -> egui::Rect {
    let inter = pane_rect.intersect(viewport);
    if inter.width() > 1.0 && inter.height() > 1.0 {
        inter
    } else {
        viewport
    }
}

fn hit_test_anchor(
    anchors: &[&Anchor],
    canvas_rect: egui::Rect,
    pointer_pos: egui::Pos2,
) -> Option<AnchorId> {
    for anchor in anchors.iter().rev() {
        let hit = match &anchor.payload {
            AnchorPayload::Text { quad_points, .. } => quad_points.iter().any(|quad| {
                norm_rect_to_screen(canvas_rect, quad.bounding_rect())
                    .expand(theme::SPACE_XS)
                    .contains(pointer_pos)
            }),
            AnchorPayload::Region { norm_rect, .. } => norm_rect_to_screen(canvas_rect, *norm_rect)
                .expand(theme::SPACE_XS)
                .contains(pointer_pos),
        };
        if hit {
            return Some(anchor.id);
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn draw_anchor_overlay(
    ctx: &egui::Context,
    painter: &egui::Painter,
    canvas_rect: egui::Rect,
    anchor: &Anchor,
    is_focused: bool,
    active_resize: Option<ActiveRegionResize>,
    focus_pulse: Option<AnchorPulse>,
    now_secs: f64,
) {
    let mut effective_focus_norm = anchor.focus_rect();
    match &anchor.payload {
        AnchorPayload::Text {
            quad_points, style, ..
        } => {
            for quad in quad_points {
                let rect = norm_rect_to_screen(canvas_rect, NormQuad::bounding_rect(quad));
                match style {
                    AnnotationStyle::Highlight { color } => {
                        painter.rect_filled(
                            rect,
                            theme::radius_sm_f32() * 0.5,
                            theme::annotation_fill_color(*color),
                        );
                    }
                    AnnotationStyle::Underline { color } => {
                        let stroke = egui::Stroke::new(2.0, theme::annotation_stroke_color(*color));
                        painter.hline(rect.x_range(), rect.bottom(), stroke);
                    }
                }
            }
        }
        AnchorPayload::Region {
            norm_rect, color, ..
        } => {
            let draw_norm = active_resize
                .filter(|r| r.anchor_id == anchor.id)
                .map_or(*norm_rect, |r| r.preview_rect);
            effective_focus_norm = Some(draw_norm);
            let rect = norm_rect_to_screen(canvas_rect, draw_norm);
            let stroke_color = color.map_or(theme::ACCENT, theme::annotation_stroke_color);
            let fill_color = color.map_or(theme::REGION_FILL, |c| {
                theme::annotation_fill_color(c).gamma_multiply(0.55)
            });
            painter.rect_filled(rect, theme::radius_sm_f32() * 0.5, fill_color);
            let border_pts = [
                rect.left_top(),
                rect.right_top(),
                rect.right_bottom(),
                rect.left_bottom(),
                rect.left_top(),
            ];
            painter.extend(egui::Shape::dashed_line(
                &border_pts,
                egui::Stroke::new(1.5, stroke_color),
                theme::SPACE_SM,
                theme::SPACE_XS,
            ));
        }
    }

    if is_focused {
        if let Some(focus_norm) = effective_focus_norm {
            let base_rect = norm_rect_to_screen(canvas_rect, focus_norm);
            let pulse = anchor_pulse_intensity(focus_pulse, anchor.id, now_secs);
            if pulse > 0.0 {
                ctx.request_repaint();
                let halo_expand = theme::SPACE_XS + (1.0 - pulse) * theme::SPACE_SM;
                painter.rect_stroke(
                    base_rect.expand(halo_expand),
                    theme::radius_sm_f32(),
                    egui::Stroke::new(theme::SPACE_XS, theme::ACCENT.gamma_multiply(pulse * 0.45)),
                    egui::StrokeKind::Outside,
                );
                painter.rect_stroke(
                    base_rect.expand(2.0),
                    theme::radius_sm_f32(),
                    egui::Stroke::new(2.0, theme::ACCENT.gamma_multiply(0.55 + 0.45 * pulse)),
                    egui::StrokeKind::Outside,
                );
            } else {
                painter.rect_stroke(
                    base_rect.expand(2.0),
                    theme::radius_sm_f32(),
                    egui::Stroke::new(1.5, theme::ACCENT.gamma_multiply(0.75)),
                    egui::StrokeKind::Outside,
                );
            }
        }
    }
}

fn render_selected_region_popover(
    ctx: &egui::Context,
    pane_rect: egui::Rect,
    anchor: &Anchor,
    region_screen: egui::Rect,
    vm: &UiViewModel<'_>,
    intents: &mut Vec<UiIntent>,
) {
    let Some(card) = vm.snapshot.cards.values().find(|c| c.has_anchor(anchor.id)) else {
        return;
    };

    let active_color = match &anchor.payload {
        AnchorPayload::Region { color, .. } => color.or(card.color),
        AnchorPayload::Text { .. } => card.color,
    };

    let area_id = egui::Id::unique("reader_selected_region_popover");
    let bound = safe_pane_bound(pane_rect, ctx.content_rect());
    let est_size = ctx
        .memory(|m| m.area_rect(area_id))
        .map_or(egui::vec2(260.0, 44.0), |r| r.size());
    let desired = egui::Rect::from_min_size(
        egui::pos2(
            region_screen.center().x - est_size.x * 0.5,
            region_screen.max.y + theme::POPOVER_OFFSET_Y,
        ),
        est_size,
    );
    let clamped = clamp_to_viewport(desired, bound, VIEWPORT_CLAMP_MARGIN);
    let safe_bound = clamp_to_viewport(bound, ctx.content_rect(), VIEWPORT_CLAMP_MARGIN);

    let mapped_node_id = vm
        .snapshot
        .mindmap_nodes
        .values()
        .find(|n| n.card_id == card.id)
        .map(|n| n.id);

    egui::Area::new(area_id)
        .order(egui::Order::Foreground)
        .fixed_pos(clamped.min)
        .constrain_to(safe_bound)
        .show(ctx, |ui| {
            theme::floating_pill_frame().show(ui, |ui| {
                ui.horizontal(|ui| {
                    for color in [
                        AnnotationColor::Yellow,
                        AnnotationColor::Green,
                        AnnotationColor::Blue,
                        AnnotationColor::Pink,
                        AnnotationColor::Purple,
                    ] {
                        let selected = active_color == Some(color);
                        let (dot_rect, dot_resp) = ui.allocate_exact_size(
                            egui::vec2(theme::SPACE_LG, theme::SPACE_LG),
                            egui::Sense::click(),
                        );
                        ui.painter().circle_filled(
                            dot_rect.center(),
                            theme::SPACE_SM - 1.5,
                            theme::annotation_stroke_color(color),
                        );
                        if selected {
                            ui.painter().circle_stroke(
                                dot_rect.center(),
                                theme::SPACE_SM + 0.5,
                                egui::Stroke::new(1.5, theme::TEXT_PRIMARY),
                            );
                        }
                        if dot_resp
                            .on_hover_text(format!(
                                "设为{}（同步 PDF 边框与脑图卡片）",
                                theme::annotation_color_name_zh(color)
                            ))
                            .clicked()
                        {
                            intents.push(UiIntent::SetCardsColor {
                                card_ids: vec![card.id],
                                color,
                            });
                        }
                    }

                    ui.label(egui::RichText::new("·").color(theme::TEXT_TERTIARY));

                    if let Some(node_id) = mapped_node_id {
                        if ui
                            .small_button("定位脑图")
                            .on_hover_text("在脑图中居中高亮对应卡片节点")
                            .clicked()
                        {
                            intents.push(UiIntent::ExpandMindMapPath { node_id });
                            intents.push(UiIntent::SelectMindMapNode(node_id));
                        }
                    }

                    let del_btn = egui::Button::new(
                        egui::RichText::new("彻底删除")
                            .size(theme::FONT_CAPTION)
                            .color(theme::STATUS_DANGER),
                    )
                    .small();
                    if ui
                        .add(del_btn)
                        .on_hover_text("彻底删除卡片、脑图节点、PDF 锚点与双链（可 Ctrl+Z 撤销）")
                        .clicked()
                    {
                        intents.push(UiIntent::DeleteCardPermanently { card_id: card.id });
                    }
                });
            });
        });
}

fn render_selection_popover(
    ctx: &egui::Context,
    pane_rect: egui::Rect,
    sel: PendingReaderSelection,
    selected_card_id: Option<gloss_core::CardId>,
    local: &mut UiLocalState,
    intents: &mut Vec<UiIntent>,
) {
    let area_id = egui::Id::unique("reader_selection_popover");
    let bound = safe_pane_bound(pane_rect, ctx.content_rect());
    let est_size = ctx
        .memory(|m| m.area_rect(area_id))
        .map_or(egui::vec2(268.0, 112.0), |r| r.size());
    let desired = egui::Rect::from_min_size(
        egui::pos2(
            sel.anchor_screen_pos.x,
            sel.anchor_screen_pos.y + theme::POPOVER_OFFSET_Y,
        ),
        est_size,
    );
    let clamped = clamp_to_viewport(desired, bound, VIEWPORT_CLAMP_MARGIN);
    let safe_bound = clamp_to_viewport(bound, ctx.content_rect(), VIEWPORT_CLAMP_MARGIN);

    let area_resp = egui::Area::new(area_id)
        .order(egui::Order::Foreground)
        .fixed_pos(clamped.min)
        .constrain_to(safe_bound)
        .show(ctx, |ui| {
            theme::floating_pill_frame().show(ui, |ui| {
                // Row 1: 5 muted academic color dots + dismiss
                ui.horizontal(|ui| {
                    for color in [
                        AnnotationColor::Yellow,
                        AnnotationColor::Green,
                        AnnotationColor::Blue,
                        AnnotationColor::Pink,
                        AnnotationColor::Purple,
                    ] {
                        let selected = local.annotation_color == color;
                        let (dot_rect, dot_resp) = ui.allocate_exact_size(
                            egui::vec2(theme::SPACE_LG, theme::SPACE_LG),
                            egui::Sense::click(),
                        );
                        let fill = theme::annotation_stroke_color(color);
                        ui.painter()
                            .circle_filled(dot_rect.center(), theme::SPACE_SM - 1.0, fill);
                        if selected {
                            ui.painter().circle_stroke(
                                dot_rect.center(),
                                theme::SPACE_SM + 1.0,
                                egui::Stroke::new(1.5, theme::TEXT_PRIMARY),
                            );
                        }
                        if dot_resp
                            .on_hover_text(theme::annotation_color_name_zh(color))
                            .clicked()
                        {
                            local.annotation_color = color;
                        }
                    }

                    ui.add_space(theme::SPACE_XS);
                    ui.checkbox(&mut local.auto_add_to_mindmap, "入脑图");

                    if ui
                        .small_button("×")
                        .on_hover_text("取消选区 (Esc)")
                        .clicked()
                    {
                        local.pending_reader_selection = None;
                    }
                });

                // Row 2: Action buttons
                ui.horizontal(|ui| {
                    if ui.button("高亮 (H)").clicked() {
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
                    }
                    if ui.button("下划线 (U)").clicked() {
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
                    }
                    if ui.button("区域截图 (R)").clicked() {
                        let caption = local.region_caption_draft.trim().to_owned();
                        intents.push(UiIntent::CropRegionExcerpt {
                            doc_id: sel.doc_id,
                            page_idx: sel.page_idx,
                            norm_rect: sel.norm_rect,
                            caption,
                            add_to_mindmap: local.auto_add_to_mindmap,
                        });
                        local.region_caption_draft.clear();
                        local.pending_reader_selection = None;
                    }
                    if let Some(target_card_id) = selected_card_id {
                        if ui
                            .button("设为标题")
                            .on_hover_text("将选区文本设为当前选中节点标题")
                            .clicked()
                        {
                            intents.push(UiIntent::ExtractTextAsNodeTitle {
                                doc_id: sel.doc_id,
                                page_idx: sel.page_idx,
                                selection_rect: sel.norm_rect,
                                target_card_id,
                            });
                            local.pending_reader_selection = None;
                        }
                    }
                });

                // Row 3: Slim optional region caption
                ui.add(
                    egui::TextEdit::singleline(&mut local.region_caption_draft)
                        .desired_width(224.0)
                        .hint_text("截图说明（可选）"),
                );
            });
        });

    if area_resp.response.clicked_elsewhere() && local.reader_drag_start.is_none() {
        // Keep open while pointer was not newly clicked elsewhere without starting a new selection
        let clicked_anywhere = ctx.input(|i| i.pointer.primary_clicked());
        if clicked_anywhere {
            local.pending_reader_selection = None;
        }
    }
}

fn render_reader_micro_pill(
    ctx: &egui::Context,
    pane_rect: egui::Rect,
    vm: &UiViewModel<'_>,
    page_count: u32,
    intents: &mut Vec<UiIntent>,
) {
    let area_id = egui::Id::unique("reader_micro_pill");
    let bound = safe_pane_bound(pane_rect, ctx.content_rect());
    let est_size = ctx
        .memory(|m| m.area_rect(area_id))
        .map_or(egui::vec2(280.0, 40.0), |r| r.size());
    let desired = egui::Rect::from_min_size(
        egui::pos2(
            bound.center().x - est_size.x * 0.5,
            bound.max.y - VIEWPORT_CLAMP_MARGIN - est_size.y,
        ),
        est_size,
    );
    let clamped = clamp_to_viewport(desired, bound, VIEWPORT_CLAMP_MARGIN);
    let safe_bound = clamp_to_viewport(bound, ctx.content_rect(), VIEWPORT_CLAMP_MARGIN);

    egui::Area::new(area_id)
        .order(egui::Order::Foreground)
        .fixed_pos(clamped.min)
        .constrain_to(safe_bound)
        .show(ctx, |ui| {
            theme::floating_pill_frame().show(ui, |ui| {
                ui.horizontal(|ui| {
                    let can_prev = vm.active_page_idx > 0;
                    let can_next = vm.active_page_idx + 1 < page_count;

                    if ui
                        .add_enabled(can_prev, egui::Button::new("‹"))
                        .on_hover_text("上一页 ([ 或 PageUp)")
                        .clicked()
                    {
                        intents.push(UiIntent::SetPage(vm.active_page_idx.saturating_sub(1)));
                    }

                    let shown_total = page_count.max(1);
                    let shown_page = (vm.active_page_idx + 1).min(shown_total);
                    ui.label(
                        egui::RichText::new(format!("{shown_page} / {shown_total}"))
                            .size(theme::FONT_BODY)
                            .color(theme::TEXT_PRIMARY),
                    );

                    if ui
                        .add_enabled(can_next, egui::Button::new("›"))
                        .on_hover_text("下一页 (] 或 PageDown)")
                        .clicked()
                    {
                        intents.push(UiIntent::SetPage(vm.active_page_idx + 1));
                    }

                    ui.label(egui::RichText::new("·").color(theme::TEXT_TERTIARY));

                    if ui.button("−").on_hover_text("缩小视图").clicked() {
                        intents.push(UiIntent::SetZoom((vm.zoom - 0.25).clamp(0.25, 4.0)));
                    }

                    let zoom_pct = (vm.zoom * 100.0).round() as i32;
                    if ui
                        .button(format!("{zoom_pct}%"))
                        .on_hover_text("重置为适应宽度 100% (Ctrl+0)")
                        .clicked()
                    {
                        intents.push(UiIntent::SetFitToWidth(true));
                        intents.push(UiIntent::SetZoom(1.0));
                    }

                    if ui.button("+").on_hover_text("放大视图").clicked() {
                        intents.push(UiIntent::SetZoom((vm.zoom + 0.25).clamp(0.25, 4.0)));
                    }

                    ui.label(egui::RichText::new("·").color(theme::TEXT_TERTIARY));

                    let mut fit_btn = egui::Button::new(
                        egui::RichText::new("适宽").size(theme::FONT_BODY).color(
                            if vm.fit_to_width {
                                theme::TEXT_PRIMARY
                            } else {
                                theme::TEXT_SECONDARY
                            },
                        ),
                    );
                    if vm.fit_to_width {
                        fit_btn = fit_btn
                            .fill(theme::ACCENT_SOFT)
                            .stroke(egui::Stroke::new(1.0, theme::ACCENT));
                    }
                    let fit_tooltip = if vm.fit_to_width {
                        "当前已开启适应宽度，点击切换为原始比例"
                    } else {
                        "开启适应宽度并重置缩放 (Ctrl+0)"
                    };
                    if ui.add(fit_btn).on_hover_text(fit_tooltip).clicked() {
                        if vm.fit_to_width {
                            intents.push(UiIntent::SetFitToWidth(false));
                        } else {
                            intents.push(UiIntent::SetFitToWidth(true));
                            if (vm.zoom - 1.0).abs() > 1.0e-3 {
                                intents.push(UiIntent::SetZoom(1.0));
                            }
                        }
                    }
                });
            });
        });
}

#[allow(clippy::too_many_arguments)]
fn maybe_sync_visible_pages(
    ctx: &egui::Context,
    pane_width: f32,
    doc_id: gloss_core::DocumentId,
    first_vis: u32,
    last_vis: u32,
    center_page: u32,
    doc_layout: &ContinuousDocLayout,
    now_secs: f64,
    local: &mut UiLocalState,
    intents: &mut Vec<UiIntent>,
) {
    let width_changed = match local.last_reader_pane_width {
        Some(prev_w) => (pane_width - prev_w).abs() > PANE_WIDTH_EPSILON_PT,
        None => {
            local.last_reader_pane_width = Some(pane_width);
            false
        }
    };

    if width_changed {
        local.last_reader_pane_width = Some(pane_width);
        local.last_reader_resize_time_secs = Some(now_secs);
    }

    if let Some(last_resize_t) = local.last_reader_resize_time_secs {
        let elapsed = now_secs - last_resize_t;
        if (0.0..RESIZE_DEBOUNCE_SECS).contains(&elapsed) {
            let remaining_ms = ((RESIZE_DEBOUNCE_SECS - elapsed) * 1000.0).ceil().max(1.0) as u64;
            ctx.request_repaint_after(Duration::from_millis(remaining_ms));
            return;
        }
        local.last_reader_resize_time_secs = None;
    }

    let page_count = doc_layout.pages.len() as u32;
    if page_count == 0 {
        return;
    }

    let prefetch_start = first_vis.saturating_sub(1);
    let prefetch_end = (last_vis + 1).min(page_count.saturating_sub(1));
    let mut render_pages = Vec::with_capacity((prefetch_end - prefetch_start + 1) as usize);
    let mut quantized = Vec::with_capacity((prefetch_end - prefetch_start + 1) as usize);
    for page_idx in prefetch_start..=prefetch_end {
        if let Some(slot) = doc_layout.pages.get(page_idx as usize) {
            render_pages.push((page_idx, slot.render_scale));
            quantized.push((page_idx, (slot.render_scale * 100.0).round() as u32));
        }
    }

    let signature = (doc_id, center_page, quantized);
    if local.last_synced_visible_pages.as_ref() != Some(&signature) {
        local.last_synced_visible_pages = Some(signature);
        if let Some(center_slot) = doc_layout.pages.get(center_page as usize) {
            local.last_requested_render_scale = Some(center_slot.render_scale);
        }
        intents.push(UiIntent::SyncVisiblePages {
            active_page_idx: center_page,
            render_pages,
        });
    }
}

/// Renders the simplified Chinese continuous-scroll PDF reader pane and appends user intents to `intents`.
#[allow(clippy::too_many_lines)]
pub fn render_reader_pane(
    ui: &mut egui::Ui,
    vm: &UiViewModel<'_>,
    local: &mut UiLocalState,
    intents: &mut Vec<UiIntent>,
) {
    let pane_rect = ui.max_rect();
    let ctx = ui.ctx().clone();
    let now_secs = ctx.input(|i| i.time);

    let active_doc = vm
        .active_doc_id
        .and_then(|id| vm.snapshot.documents.get(&id));

    let Some(doc) = active_doc else {
        local.pending_reader_selection = None;
        local.reader_drag_start = None;
        local.reader_drag_current = None;
        local.reader_drag_page_idx = None;
        local.last_requested_render_scale = None;
        local.last_reader_pane_width = None;
        local.last_reader_resize_time_secs = None;
        local.last_synced_visible_pages = None;
        let center_ui_rect = pane_rect;
        ui.painter()
            .rect_filled(center_ui_rect, 0.0, theme::SURFACE_CANVAS);
        ui.vertical_centered(|ui| {
            ui.add_space((center_ui_rect.height() * 0.35).max(theme::SPACE_2XL));
            ui.label(
                egui::RichText::new("尚未打开 PDF 文档")
                    .size(theme::FONT_TITLE)
                    .color(theme::TEXT_PRIMARY),
            );
            ui.add_space(theme::SPACE_SM);
            ui.label(
                egui::RichText::new("选择工作文件夹或按 Ctrl+O 打开 PDF 文档，拖拽框选即可摘录。")
                    .size(theme::FONT_BODY)
                    .color(theme::TEXT_SECONDARY),
            );
            ui.add_space(theme::SPACE_LG);
            ui.horizontal(|ui| {
                if ui.button("选择工作文件夹").clicked() {
                    intents.push(UiIntent::RequestOpenVaultFolderDialog);
                }
                if ui.button("打开 PDF (Ctrl+O)").clicked() {
                    intents.push(UiIntent::RequestOpenDocumentDialog);
                }
            });
        });
        return;
    };

    if local
        .pending_reader_selection
        .is_some_and(|sel| sel.doc_id != doc.id)
    {
        local.pending_reader_selection = None;
    }

    let safe_zoom = if vm.zoom.is_finite() && vm.zoom > 0.05 {
        vm.zoom.clamp(0.25, 4.0)
    } else {
        1.0
    };

    // Cmd/Ctrl + Scroll zoom anywhere over reader pane
    if ui.rect_contains_pointer(pane_rect) {
        let (zoom_delta, cmd_held, scroll_y) =
            ctx.input(|i| (i.zoom_delta(), i.modifiers.command, i.smooth_scroll_delta.y));
        let factor = if (zoom_delta - 1.0).abs() > 1.0e-4 {
            Some(zoom_delta)
        } else if cmd_held && scroll_y.abs() > 0.1 {
            Some((1.0 + scroll_y * 0.002).clamp(0.8, 1.25))
        } else {
            None
        };
        if let Some(f) = factor {
            let next_zoom = (safe_zoom * f).clamp(0.25, 4.0);
            if (next_zoom - safe_zoom).abs() > 1.0e-3 {
                intents.push(UiIntent::SetZoom(next_zoom));
            }
        }
    }

    let fallback_page_sizes: Vec<[f32; 2]>;
    let page_sizes: &[[f32; 2]] = if !vm.active_doc_page_sizes_pt.is_empty() {
        vm.active_doc_page_sizes_pt
    } else {
        let fallback_size = vm.active_page_size_pt.unwrap_or(DEFAULT_PAGE_SIZE_PT);
        fallback_page_sizes = vec![fallback_size; doc.page_count.max(1) as usize];
        &fallback_page_sizes
    };

    let pixels_per_point = ctx.pixels_per_point();
    let doc_layout = compute_continuous_doc_layout(
        pane_rect.width(),
        page_sizes,
        vm.fit_to_width,
        safe_zoom,
        pixels_per_point,
    );

    let scroll_to_y = vm.scroll_to_target.and_then(|(target_page, norm_y_opt)| {
        let slot = doc_layout.pages.get(target_page as usize)?;
        let y = match norm_y_opt {
            Some(norm_y) => {
                slot.top_y + norm_y.clamp(0.0, 1.0) * slot.size.y - pane_rect.height() * 0.25
            }
            None => slot.top_y - PAGE_VERTICAL_GAP_PT,
        };
        Some(y.max(0.0))
    });

    let mut focused_region_overlay: Option<(&Anchor, egui::Rect)> = None;

    let mut scroll_area = egui::ScrollArea::both()
        .id_salt(("reader_page_scroll", doc.id))
        .auto_shrink([false, false]);
    if let Some(target_y) = scroll_to_y {
        scroll_area = scroll_area.vertical_scroll_offset(target_y);
    }

    let (first_vis, last_vis, center_page) = scroll_area
        .show_viewport(ui, |ui, viewport| {
            let content_w =
                (doc_layout.max_width + 2.0 * READER_HORIZONTAL_MARGIN_PT).max(pane_rect.width());
            let (content_rect, _bg_resp) = ui.allocate_exact_size(
                egui::vec2(content_w, doc_layout.total_height),
                egui::Sense::hover(),
            );

            let (first_vis, last_vis, center_page) =
                compute_visible_page_window(&doc_layout, viewport.min.y, viewport.height());

            if let Some(resize) = local.active_region_resize {
                if !vm.snapshot.anchors.contains_key(&resize.anchor_id) {
                    local.active_region_resize = None;
                }
            }

            let mut any_page_drag_active = false;

            for page_idx in first_vis..=last_vis {
                let Some(slot) = doc_layout.pages.get(page_idx as usize) else {
                    continue;
                };

                let page_x = content_rect.min.x
                    + ((content_w - slot.size.x) * 0.5).max(READER_HORIZONTAL_MARGIN_PT);
                let canvas_rect = egui::Rect::from_min_size(
                    egui::pos2(page_x, content_rect.min.y + slot.top_y),
                    slot.size,
                );

                let response = ui.interact(
                    canvas_rect,
                    ui.make_persistent_id(("reader_page_canvas", doc.id, page_idx)),
                    egui::Sense::click_and_drag(),
                );
                let painter = ui.painter_at(canvas_rect);

                painter.rect_filled(canvas_rect, theme::radius_sm_f32(), theme::PAPER_BG);
                let page_tex = vm.active_page_textures.get(&page_idx).copied().or_else(|| {
                    (page_idx == vm.active_page_idx)
                        .then_some(vm.active_page_texture)
                        .flatten()
                });
                if let Some(tex) = page_tex {
                    painter.image(
                        tex.texture_id,
                        canvas_rect,
                        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        theme::PAPER_BG,
                    );
                } else {
                    painter.rect_stroke(
                        canvas_rect,
                        theme::radius_sm_f32(),
                        egui::Stroke::new(1.0, theme::PAPER_BORDER),
                        egui::StrokeKind::Inside,
                    );
                    painter.text(
                        canvas_rect.center(),
                        egui::Align2::CENTER_CENTER,
                        format!("第 {} 页（正在渲染…）", page_idx + 1),
                        egui::FontId::proportional(theme::FONT_SUBHEAD),
                        theme::PAPER_TEXT_MUTED,
                    );
                }

                let page_anchors: Vec<&Anchor> = vm
                    .snapshot
                    .anchors
                    .values()
                    .filter(|a| a.doc_id == doc.id && a.page_idx == page_idx)
                    .collect();

                for &anchor in &page_anchors {
                    draw_anchor_overlay(
                        &ctx,
                        &painter,
                        canvas_rect,
                        anchor,
                        vm.focused_anchor_id == Some(anchor.id),
                        local.active_region_resize,
                        local.focus_pulse,
                        now_secs,
                    );
                }

                // Focused region anchor: 8 interactive resize handles (4 corners + 4 edge midpoints)
                let mut handle_interacted = false;
                if let Some(focused_id) = vm.focused_anchor_id {
                    if let Some(&focused_anchor) = page_anchors.iter().find(|a| a.id == focused_id)
                    {
                        if let AnchorPayload::Region { norm_rect, .. } = &focused_anchor.payload {
                            let current_norm: NormRect = local
                                .active_region_resize
                                .filter(|r| r.anchor_id == focused_anchor.id)
                                .map_or(*norm_rect, |r| r.preview_rect);
                            let region_screen = norm_rect_to_screen(canvas_rect, current_norm);
                            focused_region_overlay = Some((focused_anchor, region_screen));

                            let handle_size = egui::vec2(theme::SPACE_SM, theme::SPACE_SM);
                            for (idx, handle) in ALL_RESIZE_HANDLES.into_iter().enumerate() {
                                let center = region_handle_center(region_screen, handle);
                                let h_rect = egui::Rect::from_center_size(center, handle_size);
                                let h_resp = ui.interact(
                                    h_rect.expand(theme::SPACE_XS * 0.5),
                                    ui.make_persistent_id((
                                        "region_resize_handle",
                                        focused_anchor.id,
                                        idx,
                                    )),
                                    egui::Sense::drag(),
                                );
                                if h_resp.hovered() || h_resp.dragged() {
                                    ctx.set_cursor_icon(region_handle_cursor(handle));
                                }
                                if h_resp.drag_started_by(egui::PointerButton::Primary) {
                                    handle_interacted = true;
                                    local.pending_reader_selection = None;
                                    local.reader_drag_start = None;
                                    local.reader_drag_current = None;
                                    local.reader_drag_page_idx = None;
                                    local.active_region_resize = Some(ActiveRegionResize {
                                        anchor_id: focused_anchor.id,
                                        handle,
                                        preview_rect: *norm_rect,
                                    });
                                }
                                if h_resp.dragged_by(egui::PointerButton::Primary) {
                                    handle_interacted = true;
                                    if let Some(ptr) = h_resp
                                        .interact_pointer_pos()
                                        .or_else(|| ctx.pointer_latest_pos())
                                    {
                                        let nx = ((ptr.x - canvas_rect.min.x)
                                            / canvas_rect.width().max(1.0))
                                        .clamp(0.0, 1.0);
                                        let ny = ((ptr.y - canvas_rect.min.y)
                                            / canvas_rect.height().max(1.0))
                                        .clamp(0.0, 1.0);
                                        let base = local
                                            .active_region_resize
                                            .filter(|r| r.anchor_id == focused_anchor.id)
                                            .map_or(*norm_rect, |r| r.preview_rect);
                                        if let Some(next_rect) = apply_region_resize_handle(
                                            base,
                                            handle,
                                            egui::pos2(nx, ny),
                                        ) {
                                            local.active_region_resize = Some(ActiveRegionResize {
                                                anchor_id: focused_anchor.id,
                                                handle,
                                                preview_rect: next_rect,
                                            });
                                        }
                                    }
                                }
                                if h_resp.drag_stopped_by(egui::PointerButton::Primary) {
                                    handle_interacted = true;
                                    if let Some(finished) = local.active_region_resize.take() {
                                        if finished.anchor_id == focused_anchor.id {
                                            intents.push(UiIntent::RecropRegionAnchor {
                                                anchor_id: focused_anchor.id,
                                                doc_id: focused_anchor.doc_id,
                                                page_idx: focused_anchor.page_idx,
                                                norm_rect: finished.preview_rect,
                                            });
                                        }
                                    }
                                }

                                painter.rect(
                                    h_rect,
                                    theme::radius_sm_f32() * 0.25,
                                    theme::PAPER_BG,
                                    egui::Stroke::new(1.5, theme::ACCENT),
                                    egui::StrokeKind::Inside,
                                );
                            }
                        }
                    }
                }

                // Draw pending selection outline on the matching page while popover is visible
                if let Some(sel) = local.pending_reader_selection {
                    if sel.doc_id == doc.id && sel.page_idx == page_idx {
                        let pending_screen = norm_rect_to_screen(canvas_rect, sel.norm_rect);
                        painter.rect(
                            pending_screen,
                            theme::radius_sm_f32() * 0.5,
                            theme::ACCENT_SOFT,
                            egui::Stroke::new(1.5, theme::ACCENT),
                            egui::StrokeKind::Inside,
                        );
                    }
                }

                let drag_mode_active = local.tool_mode != ReaderToolMode::PanInspect
                    && local.active_region_resize.is_none()
                    && !handle_interacted;
                if drag_mode_active {
                    if response.drag_started_by(egui::PointerButton::Primary) {
                        local.pending_reader_selection = None;
                        local.reader_drag_start = ctx
                            .input(|i| i.pointer.press_origin())
                            .or_else(|| response.interact_pointer_pos());
                        local.reader_drag_current =
                            response.interact_pointer_pos().or(local.reader_drag_start);
                        local.reader_drag_page_idx = Some(page_idx);
                    }

                    if response.dragged_by(egui::PointerButton::Primary)
                        && local.reader_drag_page_idx == Some(page_idx)
                    {
                        any_page_drag_active = true;
                        if let Some(pos) = response
                            .interact_pointer_pos()
                            .or_else(|| ctx.pointer_latest_pos())
                        {
                            local.reader_drag_current = Some(pos);
                        }
                        if let (Some(start), Some(curr)) =
                            (local.reader_drag_start, local.reader_drag_current)
                        {
                            let sel_rect =
                                egui::Rect::from_two_pos(start, curr).intersect(canvas_rect);
                            painter.rect(
                                sel_rect,
                                theme::radius_sm_f32() * 0.5,
                                theme::ACCENT_SOFT,
                                egui::Stroke::new(1.5, theme::ACCENT),
                                egui::StrokeKind::Inside,
                            );
                        }
                    }

                    if response.drag_stopped_by(egui::PointerButton::Primary)
                        && local.reader_drag_page_idx == Some(page_idx)
                    {
                        let start_opt = local.reader_drag_start.take();
                        let end_opt = local
                            .reader_drag_current
                            .take()
                            .or_else(|| response.interact_pointer_pos())
                            .or_else(|| ctx.pointer_latest_pos());
                        local.reader_drag_page_idx = None;

                        if let (Some(start), Some(end)) = (start_opt, end_opt) {
                            let drag_span = (end - start).abs();
                            if drag_span.x >= MIN_DRAG_PIXELS || drag_span.y >= MIN_DRAG_PIXELS {
                                if let Some(norm_rect) =
                                    screen_rect_to_norm(canvas_rect, start, end)
                                {
                                    local.pending_reader_selection = Some(PendingReaderSelection {
                                        doc_id: doc.id,
                                        page_idx,
                                        norm_rect,
                                        anchor_screen_pos: end,
                                    });
                                }
                            }
                        }
                    }
                }

                if response.clicked() && !handle_interacted {
                    if let Some(click_pos) = response.interact_pointer_pos() {
                        if let Some(anchor_id) =
                            hit_test_anchor(&page_anchors, canvas_rect, click_pos)
                        {
                            local.pending_reader_selection = None;
                            local.inspector_open = true;
                            intents.push(UiIntent::SelectAnchor(anchor_id));
                        } else {
                            local.pending_reader_selection = None;
                        }
                    }
                }
            }

            if !any_page_drag_active
                && !ctx.input(|i| i.pointer.primary_down())
                && local.reader_drag_start.is_some()
            {
                local.reader_drag_start = None;
                local.reader_drag_current = None;
                local.reader_drag_page_idx = None;
            }

            if local.active_region_resize.is_some() && !ctx.input(|i| i.pointer.primary_down()) {
                if let Some(finished) = local.active_region_resize.take() {
                    if let Some(anchor) = vm.snapshot.anchors.get(&finished.anchor_id) {
                        intents.push(UiIntent::RecropRegionAnchor {
                            anchor_id: anchor.id,
                            doc_id: anchor.doc_id,
                            page_idx: anchor.page_idx,
                            norm_rect: finished.preview_rect,
                        });
                    }
                }
            }

            (first_vis, last_vis, center_page)
        })
        .inner;

    maybe_sync_visible_pages(
        &ctx,
        pane_rect.width(),
        doc.id,
        first_vis,
        last_vis,
        center_page,
        &doc_layout,
        now_secs,
        local,
        intents,
    );

    if let Some(sel) = local.pending_reader_selection {
        render_selection_popover(&ctx, pane_rect, sel, vm.selected_card_id, local, intents);
    } else if local.active_region_resize.is_none() {
        if let Some((focused_anchor, region_screen)) = focused_region_overlay {
            render_selected_region_popover(
                &ctx,
                pane_rect,
                focused_anchor,
                region_screen,
                vm,
                intents,
            );
        }
    }

    render_reader_micro_pill(&ctx, pane_rect, vm, doc.page_count, intents);
}
