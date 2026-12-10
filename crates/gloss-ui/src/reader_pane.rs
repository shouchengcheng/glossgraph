//! Left pane: pure PDF canvas, vector anchor overlays, pulse feedback, and in-place contextual popover.

use std::time::Duration;

use gloss_core::{Anchor, AnchorId, AnchorPayload, AnnotationColor, AnnotationStyle, NormQuad};

use crate::theme;
use crate::view_model::{
    anchor_pulse_intensity, compute_reader_page_layout, norm_rect_to_screen, screen_rect_to_norm,
    AnchorPulse, PendingReaderSelection, ReaderToolMode, UiIntent, UiLocalState, UiViewModel,
    DEFAULT_PAGE_SIZE_PT, READER_HORIZONTAL_MARGIN_PT,
};

const MIN_DRAG_PIXELS: f32 = 4.0;
const RESIZE_DEBOUNCE_SECS: f64 = 0.08;
const PANE_WIDTH_EPSILON_PT: f32 = 0.5;
const TEXTURE_WIDTH_REL_TOLERANCE: f32 = 0.04;
const TEXTURE_WIDTH_ABS_TOLERANCE_PX: f32 = 12.0;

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

fn draw_anchor_overlay(
    ctx: &egui::Context,
    painter: &egui::Painter,
    canvas_rect: egui::Rect,
    anchor: &Anchor,
    is_focused: bool,
    focus_pulse: Option<AnchorPulse>,
    now_secs: f64,
) {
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
        AnchorPayload::Region { norm_rect, .. } => {
            let rect = norm_rect_to_screen(canvas_rect, *norm_rect);
            painter.rect_filled(rect, theme::radius_sm_f32() * 0.5, theme::REGION_FILL);
            let border_pts = [
                rect.left_top(),
                rect.right_top(),
                rect.right_bottom(),
                rect.left_bottom(),
                rect.left_top(),
            ];
            painter.extend(egui::Shape::dashed_line(
                &border_pts,
                egui::Stroke::new(1.5, theme::ACCENT),
                theme::SPACE_SM,
                theme::SPACE_XS,
            ));
        }
    }

    if is_focused {
        if let Some(focus_norm) = anchor.focus_rect() {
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

fn render_selection_popover(
    ctx: &egui::Context,
    pane_rect: egui::Rect,
    sel: PendingReaderSelection,
    selected_card_id: Option<gloss_core::CardId>,
    local: &mut UiLocalState,
    intents: &mut Vec<UiIntent>,
) {
    let desired_pos = egui::pos2(
        sel.anchor_screen_pos.x,
        sel.anchor_screen_pos.y + theme::POPOVER_OFFSET_Y,
    );
    let area_resp = egui::Area::new(egui::Id::unique("reader_selection_popover"))
        .order(egui::Order::Foreground)
        .fixed_pos(desired_pos)
        .constrain_to(pane_rect.shrink(theme::SPACE_SM))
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
    let pill_pos = egui::pos2(pane_rect.center().x, pane_rect.max.y - theme::SPACE_LG);
    egui::Area::new(egui::Id::unique("reader_micro_pill"))
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::CENTER_BOTTOM)
        .fixed_pos(pill_pos)
        .constrain_to(pane_rect.shrink(theme::SPACE_SM))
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
fn maybe_request_render_scale(
    ctx: &egui::Context,
    pane_width: f32,
    logical_width: f32,
    target_scale: f32,
    pixels_per_point: f32,
    now_secs: f64,
    vm: &UiViewModel<'_>,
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

    let scale_changed = match local.last_requested_render_scale {
        Some(prev_scale) => (target_scale - prev_scale).abs() > (prev_scale * 0.02).max(0.01),
        None => true,
    };

    let target_px_w = (logical_width * pixels_per_point).round().max(1.0);
    let texture_needs_refresh = match vm.active_page_texture {
        None => true,
        Some(tex) => {
            let actual_px_w = tex.size_px[0] as f32;
            let diff_px = (actual_px_w - target_px_w).abs();
            diff_px
                > (target_px_w * TEXTURE_WIDTH_REL_TOLERANCE).max(TEXTURE_WIDTH_ABS_TOLERANCE_PX)
        }
    };

    if scale_changed {
        local.last_requested_render_scale = Some(target_scale);
        if texture_needs_refresh {
            intents.push(UiIntent::RequestRenderScale {
                scale: target_scale,
            });
        }
    }
}

/// Renders the simplified Chinese PDF reader pane and appends user intents to `intents`.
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
        local.last_requested_render_scale = None;
        local.last_reader_pane_width = None;
        local.last_reader_resize_time_secs = None;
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
                egui::RichText::new("按 Ctrl+O 或点击下方按钮打开文档，拖拽框选即可摘录。")
                    .size(theme::FONT_BODY)
                    .color(theme::TEXT_SECONDARY),
            );
            ui.add_space(theme::SPACE_LG);
            if ui.button("打开 PDF (Ctrl+O)").clicked() {
                intents.push(UiIntent::RequestOpenDocumentDialog);
            }
        });
        return;
    };

    if local
        .pending_reader_selection
        .is_some_and(|sel| sel.doc_id != doc.id || sel.page_idx != vm.active_page_idx)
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

    let page_size_pt = vm.active_page_size_pt.unwrap_or(DEFAULT_PAGE_SIZE_PT);
    let pixels_per_point = ctx.pixels_per_point();
    let layout = compute_reader_page_layout(
        pane_rect.width(),
        page_size_pt,
        vm.fit_to_width,
        safe_zoom,
        pixels_per_point,
    );

    maybe_request_render_scale(
        &ctx,
        pane_rect.width(),
        layout.logical_size.x,
        layout.render_scale,
        pixels_per_point,
        now_secs,
        vm,
        local,
        intents,
    );

    egui::ScrollArea::both()
        .id_salt("reader_page_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(theme::SPACE_LG);

            let side_pad = ((pane_rect.width() - layout.logical_size.x) * 0.5)
                .max(READER_HORIZONTAL_MARGIN_PT);
            let (canvas_rect, response) = ui
                .horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.add_space(side_pad);
                    let allocated =
                        ui.allocate_exact_size(layout.logical_size, egui::Sense::click_and_drag());
                    ui.add_space(side_pad);
                    allocated
                })
                .inner;
            let painter = ui.painter_at(canvas_rect);

            painter.rect_filled(canvas_rect, theme::radius_sm_f32(), theme::PAPER_BG);
            if let Some(page_tex) = vm.active_page_texture {
                painter.image(
                    page_tex.texture_id,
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
                    format!("第 {} 页（正在渲染…）", vm.active_page_idx + 1),
                    egui::FontId::proportional(theme::FONT_SUBHEAD),
                    theme::PAPER_TEXT_MUTED,
                );
            }

            let page_anchors: Vec<&Anchor> = vm
                .snapshot
                .anchors
                .values()
                .filter(|a| a.doc_id == doc.id && a.page_idx == vm.active_page_idx)
                .collect();

            for &anchor in &page_anchors {
                draw_anchor_overlay(
                    &ctx,
                    &painter,
                    canvas_rect,
                    anchor,
                    vm.focused_anchor_id == Some(anchor.id),
                    local.focus_pulse,
                    now_secs,
                );
            }

            // Draw pending selection outline while popover is visible
            if let Some(sel) = local.pending_reader_selection {
                let pending_screen = norm_rect_to_screen(canvas_rect, sel.norm_rect);
                painter.rect(
                    pending_screen,
                    theme::radius_sm_f32() * 0.5,
                    theme::ACCENT_SOFT,
                    egui::Stroke::new(1.5, theme::ACCENT),
                    egui::StrokeKind::Inside,
                );
            }

            let drag_mode_active = local.tool_mode != ReaderToolMode::PanInspect;
            if drag_mode_active {
                if response.drag_started_by(egui::PointerButton::Primary) {
                    local.pending_reader_selection = None;
                    local.reader_drag_start = ctx
                        .input(|i| i.pointer.press_origin())
                        .or_else(|| response.interact_pointer_pos());
                    local.reader_drag_current =
                        response.interact_pointer_pos().or(local.reader_drag_start);
                }

                if response.dragged_by(egui::PointerButton::Primary) {
                    if let Some(pos) = response
                        .interact_pointer_pos()
                        .or_else(|| ctx.pointer_latest_pos())
                    {
                        local.reader_drag_current = Some(pos);
                    }
                    if let (Some(start), Some(curr)) =
                        (local.reader_drag_start, local.reader_drag_current)
                    {
                        let sel_rect = egui::Rect::from_two_pos(start, curr).intersect(canvas_rect);
                        painter.rect(
                            sel_rect,
                            theme::radius_sm_f32() * 0.5,
                            theme::ACCENT_SOFT,
                            egui::Stroke::new(1.5, theme::ACCENT),
                            egui::StrokeKind::Inside,
                        );
                    }
                }

                if response.drag_stopped_by(egui::PointerButton::Primary) {
                    let start_opt = local.reader_drag_start.take();
                    let end_opt = local
                        .reader_drag_current
                        .take()
                        .or_else(|| response.interact_pointer_pos())
                        .or_else(|| ctx.pointer_latest_pos());

                    if let (Some(start), Some(end)) = (start_opt, end_opt) {
                        let drag_span = (end - start).abs();
                        if drag_span.x >= MIN_DRAG_PIXELS || drag_span.y >= MIN_DRAG_PIXELS {
                            if let Some(norm_rect) = screen_rect_to_norm(canvas_rect, start, end) {
                                local.pending_reader_selection = Some(PendingReaderSelection {
                                    doc_id: doc.id,
                                    page_idx: vm.active_page_idx,
                                    norm_rect,
                                    anchor_screen_pos: end,
                                });
                            }
                        }
                    }
                } else if !response.dragged()
                    && !ctx.input(|i| i.pointer.primary_down())
                    && local.reader_drag_start.is_some()
                {
                    local.reader_drag_start = None;
                    local.reader_drag_current = None;
                }
            } else {
                local.reader_drag_start = None;
                local.reader_drag_current = None;
            }

            if response.clicked() {
                if let Some(click_pos) = response.interact_pointer_pos() {
                    if let Some(anchor_id) = hit_test_anchor(&page_anchors, canvas_rect, click_pos)
                    {
                        local.pending_reader_selection = None;
                        local.inspector_open = true;
                        intents.push(UiIntent::SelectAnchor(anchor_id));
                    } else {
                        local.pending_reader_selection = None;
                    }
                }
            }

            // Bottom breathing room + extra clearance so floating micro-pill does not obscure last page line
            ui.add_space(theme::SPACE_2XL + theme::SPACE_LG + theme::SPACE_LG);
        });

    if let Some(sel) = local.pending_reader_selection {
        render_selection_popover(&ctx, pane_rect, sel, vm.selected_card_id, local, intents);
    }

    render_reader_micro_pill(&ctx, pane_rect, vm, doc.page_count, intents);
}
