//! Left pane: pure PDF canvas, vector anchor overlays, pulse feedback, and in-place contextual popover.

use std::time::{Duration, Instant};

use gloss_core::{Anchor, AnchorId, AnchorPayload, AnnotationColor, NormRect};

use crate::theme;
use crate::view_model::{
    anchor_pulse_intensity, apply_region_move_delta, apply_region_resize_handle,
    build_direction_prefetch_plan, clamp_to_viewport, compute_continuous_doc_layout,
    compute_visible_page_window, norm_rect_to_screen, position_popover_outside_rect,
    screen_rect_to_norm, ActiveRegionMove, ActiveRegionResize, AnchorPulse, ContinuousDocLayout,
    PendingReaderSelection, ReaderToolMode, RegionResizeHandle, ScrollDirection, UiIntent,
    UiLocalState, UiViewModel, DEFAULT_PAGE_SIZE_PT, DIVIDER_DEBOUNCE_MS, PAGE_VERTICAL_GAP_PT,
    PASS2_HIRES_SETTLE_MS, READER_HORIZONTAL_MARGIN_PT, REGION_MOVE_COMMIT_THRESHOLD_PT,
    SUBTILE_ZOOM_THRESHOLD, VIEWPORT_CLAMP_MARGIN,
};

const MIN_DRAG_PIXELS: f32 = 4.0;
const BLANK_CLICK_MAX_DISPLACEMENT_PT: f32 = 4.0;
const COMPACT_COLOR_DOT_DIAMETER: f32 = 14.0;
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
    active_move: Option<ActiveRegionMove>,
    committed_preview_norm: Option<NormRect>,
    focus_pulse: Option<AnchorPulse>,
    now_secs: f64,
) {
    let mut effective_focus_norm = anchor.focus_rect();
    match &anchor.payload {
        AnchorPayload::Text { .. } => {
            // Pure screenshot card mode: legacy text anchors remain readable in storage without
            // rendering highlight/underline overlays on the document page.
        }
        AnchorPayload::Region {
            norm_rect, color, ..
        } => {
            let draw_norm = active_resize
                .filter(|r| r.anchor_id == anchor.id)
                .map(|r| r.preview_rect)
                .or_else(|| {
                    active_move
                        .filter(|m| m.anchor_id == anchor.id)
                        .map(|m| m.preview_rect)
                })
                .or(committed_preview_norm)
                .unwrap_or(*norm_rect);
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
) -> bool {
    let Some(card) = vm.snapshot.cards.values().find(|c| c.has_anchor(anchor.id)) else {
        return false;
    };

    let active_color = match &anchor.payload {
        AnchorPayload::Region { color, .. } => color.or(card.color),
        AnchorPayload::Text { .. } => card.color,
    };

    let area_id = egui::Id::unique("reader_selected_region_popover");
    let bound = safe_pane_bound(pane_rect, ctx.content_rect());
    let est_size = ctx
        .memory(|m| m.area_rect(area_id))
        .map_or(egui::vec2(236.0, 34.0), |r| r.size());
    let pos = position_popover_outside_rect(region_screen, est_size, bound, VIEWPORT_CLAMP_MARGIN);
    let safe_bound = clamp_to_viewport(bound, ctx.content_rect(), VIEWPORT_CLAMP_MARGIN);

    let mut interacted = false;
    let area_resp = egui::Area::new(area_id)
        .order(egui::Order::Foreground)
        .fixed_pos(pos)
        .constrain_to(safe_bound)
        .show(ctx, |ui| {
            theme::compact_pill_frame().show(ui, |ui| {
                ui.spacing_mut().item_spacing = egui::vec2(theme::SPACE_XS, theme::SPACE_XS);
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
                            egui::vec2(COMPACT_COLOR_DOT_DIAMETER, COMPACT_COLOR_DOT_DIAMETER),
                            egui::Sense::click(),
                        );
                        ui.painter().circle_filled(
                            dot_rect.center(),
                            COMPACT_COLOR_DOT_DIAMETER * 0.5 - 1.5,
                            theme::annotation_stroke_color(color),
                        );
                        if selected {
                            ui.painter().circle_stroke(
                                dot_rect.center(),
                                COMPACT_COLOR_DOT_DIAMETER * 0.5,
                                egui::Stroke::new(1.5, theme::TEXT_PRIMARY),
                            );
                        }
                        if dot_resp
                            .on_hover_text(format!(
                                "设为{}（同步文档边框与脑图卡片）",
                                theme::annotation_color_name_zh(color)
                            ))
                            .clicked()
                        {
                            interacted = true;
                            intents.push(UiIntent::SetCardsColor {
                                card_ids: vec![card.id],
                                color,
                            });
                        }
                    }

                    ui.label(egui::RichText::new("·").color(theme::TEXT_TERTIARY));

                    if ui
                        .small_button("定位脑图")
                        .on_hover_text("在脑图中居中高亮对应卡片节点")
                        .clicked()
                    {
                        interacted = true;
                        intents.push(UiIntent::LocateAnchorInMindMap {
                            anchor_id: anchor.id,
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
                        .on_hover_text("彻底删除卡片、脑图节点、文档锚点与双链（可 Ctrl+Z 撤销）")
                        .clicked()
                    {
                        interacted = true;
                        intents.push(UiIntent::DeleteCardPermanently { card_id: card.id });
                    }
                });
            });
        });

    let pointer_in_area = ctx
        .input(|i| i.pointer.interact_pos().or_else(|| i.pointer.latest_pos()))
        .is_some_and(|p| area_resp.response.rect.contains(p));
    interacted || area_resp.response.hovered() || area_resp.response.clicked() || pointer_in_area
}

fn render_selection_popover(
    ctx: &egui::Context,
    pane_rect: egui::Rect,
    sel: PendingReaderSelection,
    selection_screen_rect: Option<egui::Rect>,
    local: &mut UiLocalState,
    intents: &mut Vec<UiIntent>,
) -> bool {
    let area_id = egui::Id::unique("reader_selection_popover");
    let bound = safe_pane_bound(pane_rect, ctx.content_rect());
    let est_size = ctx
        .memory(|m| m.area_rect(area_id))
        .map_or(egui::vec2(216.0, 34.0), |r| r.size());
    let target_rect = selection_screen_rect.unwrap_or_else(|| {
        egui::Rect::from_center_size(sel.anchor_screen_pos, egui::vec2(4.0, 4.0))
    });
    let pos = position_popover_outside_rect(target_rect, est_size, bound, VIEWPORT_CLAMP_MARGIN);
    let safe_bound = clamp_to_viewport(bound, ctx.content_rect(), VIEWPORT_CLAMP_MARGIN);

    let mut interacted = false;
    let area_resp = egui::Area::new(area_id)
        .order(egui::Order::Foreground)
        .fixed_pos(pos)
        .constrain_to(safe_bound)
        .show(ctx, |ui| {
            theme::compact_pill_frame().show(ui, |ui| {
                ui.spacing_mut().item_spacing = egui::vec2(theme::SPACE_XS, theme::SPACE_XS);
                // Single compact row: 5 muted academic color dots + "截图入图" + close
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
                            egui::vec2(COMPACT_COLOR_DOT_DIAMETER, COMPACT_COLOR_DOT_DIAMETER),
                            egui::Sense::click(),
                        );
                        let fill = theme::annotation_stroke_color(color);
                        ui.painter().circle_filled(
                            dot_rect.center(),
                            COMPACT_COLOR_DOT_DIAMETER * 0.5 - 1.5,
                            fill,
                        );
                        if selected {
                            ui.painter().circle_stroke(
                                dot_rect.center(),
                                COMPACT_COLOR_DOT_DIAMETER * 0.5,
                                egui::Stroke::new(1.5, theme::TEXT_PRIMARY),
                            );
                        }
                        if dot_resp
                            .on_hover_text(theme::annotation_color_name_zh(color))
                            .clicked()
                        {
                            interacted = true;
                            local.annotation_color = color;
                        }
                    }

                    ui.label(egui::RichText::new("·").color(theme::TEXT_TERTIARY));

                    if ui
                        .small_button("截图入图")
                        .on_hover_text("生成区域截图卡片并加入脑图 (R / Enter)")
                        .clicked()
                    {
                        interacted = true;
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

                    if ui
                        .small_button("×")
                        .on_hover_text("取消选区 (C-g / Esc)")
                        .clicked()
                    {
                        interacted = true;
                        local.pending_reader_selection = None;
                    }
                });
            });
        });

    if area_resp.response.clicked_elsewhere() && local.reader_drag_start.is_none() {
        let clicked_anywhere = ctx.input(|i| i.pointer.primary_clicked());
        if clicked_anywhere {
            local.pending_reader_selection = None;
        }
    }

    let pointer_in_area = ctx
        .input(|i| i.pointer.interact_pos().or_else(|| i.pointer.latest_pos()))
        .is_some_and(|p| area_resp.response.rect.contains(p));
    interacted || area_resp.response.hovered() || area_resp.response.clicked() || pointer_in_area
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

fn compute_page_visible_sub_rect(
    page_local_rect: egui::Rect,
    viewport: egui::Rect,
) -> Option<NormRect> {
    if page_local_rect.width() <= 0.0 || page_local_rect.height() <= 0.0 {
        return None;
    }
    let vis = page_local_rect.intersect(viewport);
    if vis.width() <= 0.0 || vis.height() <= 0.0 {
        return None;
    }
    let x0 = ((vis.min.x - page_local_rect.min.x) / page_local_rect.width() - 0.10).clamp(0.0, 1.0);
    let y0 =
        ((vis.min.y - page_local_rect.min.y) / page_local_rect.height() - 0.10).clamp(0.0, 1.0);
    let x1 = ((vis.max.x - page_local_rect.min.x) / page_local_rect.width() + 0.10).clamp(0.0, 1.0);
    let y1 =
        ((vis.max.y - page_local_rect.min.y) / page_local_rect.height() + 0.10).clamp(0.0, 1.0);
    let w = (x1 - x0).clamp(0.0, 1.0 - x0);
    let h = (y1 - y0).clamp(0.0, 1.0 - y0);
    NormRect::new(x0, y0, w, h).ok()
}

#[allow(clippy::too_many_arguments)]
fn maybe_sync_visible_pages(
    ctx: &egui::Context,
    pane_width: f32,
    doc_id: gloss_core::DocumentId,
    first_vis: u32,
    last_vis: u32,
    center_page: u32,
    scroll_y: f32,
    sub_rects: Vec<(u32, NormRect)>,
    doc_layout: &ContinuousDocLayout,
    now_secs: f64,
    local: &mut UiLocalState,
    intents: &mut Vec<UiIntent>,
) {
    // During split-divider drag or fullscreen layout transition animation, keep scaling existing
    // GPU textures at 60FPS without triggering per-frame PDF re-rasterization.
    if local.split_anim.is_some() {
        local.last_reader_pane_width = Some(pane_width);
        local.last_reader_resize_time_secs = None;
        return;
    }

    if local.is_dragging_divider {
        local.last_reader_pane_width = Some(pane_width);
        local.last_reader_resize_time_secs = None;
        let remaining_ms = local.divider_last_drag_at.map_or(DIVIDER_DEBOUNCE_MS, |t| {
            let elapsed_ms = Instant::now().saturating_duration_since(t).as_millis() as u64;
            DIVIDER_DEBOUNCE_MS.saturating_sub(elapsed_ms).max(1)
        });
        ctx.request_repaint_after(Duration::from_millis(remaining_ms));
        return;
    }

    if local.divider_render_pending {
        local.divider_render_pending = false;
        local.last_reader_pane_width = Some(pane_width);
        local.last_reader_resize_time_secs = None;
    }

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

    if local
        .last_synced_visible_pages
        .as_ref()
        .is_some_and(|sig| sig.0 == doc_id)
    {
        if (scroll_y - local.reader_last_scroll_y).abs() >= 2.0 {
            local.reader_scroll_direction = if scroll_y > local.reader_last_scroll_y {
                ScrollDirection::Down
            } else {
                ScrollDirection::Up
            };
            local.reader_last_scroll_y = scroll_y;
        }
    } else {
        local.reader_last_scroll_y = scroll_y;
        local.reader_scroll_direction = ScrollDirection::Down;
    }

    let page_scales: Vec<f32> = doc_layout
        .pages
        .iter()
        .map(|slot| slot.render_scale)
        .collect();
    let (window_min, window_max, render_plan_pass1) = build_direction_prefetch_plan(
        first_vis,
        last_vis,
        page_count,
        local.reader_scroll_direction,
        &page_scales,
        false,
    );
    let render_pages: Vec<(u32, f32)> = render_plan_pass1
        .iter()
        .map(|item| (item.page_idx, item.scale))
        .collect();
    let quantized: Vec<(u32, u32)> = render_plan_pass1
        .iter()
        .map(|item| (item.page_idx, (item.scale * 100.0).round() as u32))
        .collect();
    let mut quantized_sub_rects: Vec<(u32, i32, i32, i32, i32)> = sub_rects
        .iter()
        .map(|&(page_idx, sr)| {
            (
                page_idx,
                (sr.x * 1000.0).round() as i32,
                (sr.y * 1000.0).round() as i32,
                (sr.width * 1000.0).round() as i32,
                (sr.height * 1000.0).round() as i32,
            )
        })
        .collect();
    quantized_sub_rects.sort_unstable();

    let signature = (
        doc_id,
        first_vis,
        last_vis,
        center_page,
        local.reader_scroll_direction,
        quantized,
        quantized_sub_rects,
    );
    let signature_changed = local.last_synced_visible_pages.as_ref() != Some(&signature);
    let now = Instant::now();

    if signature_changed {
        local.last_synced_visible_pages = Some(signature);
        local.reader_last_viewport_change_at = Some(now);
        local.reader_hires_dispatched = false;
        if let Some(center_slot) = doc_layout.pages.get(center_page as usize) {
            local.last_requested_render_scale = Some(center_slot.render_scale);
        }
        intents.push(UiIntent::SyncVisiblePages {
            active_page_idx: center_page,
            visible_range: (first_vis, last_vis),
            window_range: (window_min, window_max),
            render_pages,
            render_plan: render_plan_pass1,
            hires_ready: false,
            sub_rects,
        });
        ctx.request_repaint_after(Duration::from_millis(20));
    } else if !local.reader_hires_dispatched {
        if let Some(changed_at) = local.reader_last_viewport_change_at {
            let elapsed_ms = now.saturating_duration_since(changed_at).as_millis() as u64;
            if elapsed_ms >= PASS2_HIRES_SETTLE_MS {
                let (window_min_h, window_max_h, render_plan_hires) = build_direction_prefetch_plan(
                    first_vis,
                    last_vis,
                    page_count,
                    local.reader_scroll_direction,
                    &page_scales,
                    true,
                );
                local.reader_hires_dispatched = true;
                intents.push(UiIntent::SyncVisiblePages {
                    active_page_idx: center_page,
                    visible_range: (first_vis, last_vis),
                    window_range: (window_min_h, window_max_h),
                    render_pages,
                    render_plan: render_plan_hires,
                    hires_ready: true,
                    sub_rects,
                });
            } else {
                ctx.request_repaint_after(Duration::from_millis(20));
            }
        }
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
        local.active_region_resize = None;
        local.active_region_move = None;
        local.region_move_cancelled_until_release = false;
        local.last_requested_render_scale = None;
        local.last_reader_pane_width = None;
        local.last_reader_resize_time_secs = None;
        local.last_synced_visible_pages = None;
        local.reader_last_viewport_change_at = None;
        local.reader_last_scroll_y = 0.0;
        local.reader_scroll_direction = ScrollDirection::Down;
        local.reader_hires_dispatched = false;
        let center_ui_rect = pane_rect;
        ui.painter()
            .rect_filled(center_ui_rect, 0.0, theme::SURFACE_CANVAS);
        ui.vertical_centered(|ui| {
            ui.add_space((center_ui_rect.height() * 0.35).max(theme::SPACE_2XL));
            ui.label(
                egui::RichText::new("尚未打开文档")
                    .size(theme::FONT_TITLE)
                    .color(theme::TEXT_PRIMARY),
            );
            ui.add_space(theme::SPACE_SM);
            ui.label(
                egui::RichText::new(
                    "选择工作文件夹、按 C-x C-f 导入文档，或直接拖拽 PDF/图片/MD/TXT/EPUB 至窗口。",
                )
                .size(theme::FONT_BODY)
                .color(theme::TEXT_SECONDARY),
            );
            ui.add_space(theme::SPACE_LG);
            ui.horizontal(|ui| {
                if ui.button("选择工作文件夹").clicked() {
                    intents.push(UiIntent::RequestOpenVaultFolderDialog);
                }
                if ui.button("导入文档 (C-x C-f)").clicked() {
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
    let mut pending_selection_screen_rect: Option<egui::Rect> = None;

    let selection_popover_expected = local.pending_reader_selection.is_some();
    let selected_region_popover_expected = local.pending_reader_selection.is_none()
        && local.active_region_resize.is_none()
        && local.active_region_move.is_none()
        && local.selected_anchor_id.is_some();
    let active_area_rect = |m: &egui::Memory, name: &str, expected: bool| -> Option<egui::Rect> {
        if !expected {
            return None;
        }
        let id = egui::Id::unique(name);
        let layer_id = egui::LayerId::new(egui::Order::Foreground, id);
        if m.areas().visible_last_frame(&layer_id) {
            m.area_rect(id)
        } else {
            None
        }
    };
    let popover_rects: [Option<egui::Rect>; 3] = ctx.memory(|m| {
        [
            active_area_rect(m, "reader_selection_popover", selection_popover_expected),
            active_area_rect(
                m,
                "reader_selected_region_popover",
                selected_region_popover_expected,
            ),
            active_area_rect(m, "reader_micro_pill", true),
        ]
    });
    let point_hits_popover = |pos: egui::Pos2| {
        popover_rects
            .iter()
            .flatten()
            .any(|rect| rect.contains(pos))
    };

    let (primary_pressed, primary_released, press_pos_opt, latest_pos_opt) = ctx.input(|i| {
        (
            i.pointer.primary_pressed(),
            i.pointer.primary_released(),
            i.pointer
                .press_origin()
                .or_else(|| i.pointer.interact_pos()),
            i.pointer.interact_pos().or_else(|| i.pointer.latest_pos()),
        )
    });
    if primary_pressed {
        if let Some(pos) = press_pos_opt {
            if pane_rect.contains(pos) && !point_hits_popover(pos) {
                local.reader_pointer_down_pos = Some(pos);
            } else {
                local.reader_pointer_down_pos = None;
            }
        }
    }

    let mut any_anchor_hit = false;
    let mut any_resize_handle_hit = false;
    let mut any_move_body_hit = false;
    let mut pending_blank_deselect = false;

    let mut scroll_area = egui::ScrollArea::both()
        .id_salt(("reader_page_scroll", doc.id))
        .auto_shrink([false, false]);
    if let Some(target_y) = scroll_to_y {
        scroll_area = scroll_area.vertical_scroll_offset(target_y);
    }

    let (first_vis, last_vis, center_page, scroll_y, sub_rects) = scroll_area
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
                let valid = vm.snapshot.anchors.get(&resize.anchor_id).is_some_and(|a| {
                    a.doc_id == doc.id && matches!(a.payload, AnchorPayload::Region { .. })
                }) && local.selected_anchor_id == Some(resize.anchor_id);
                if !valid {
                    local.active_region_resize = None;
                }
            }
            if let Some(moving) = local.active_region_move {
                let valid = vm.snapshot.anchors.get(&moving.anchor_id).is_some_and(|a| {
                    a.doc_id == doc.id && matches!(a.payload, AnchorPayload::Region { .. })
                }) && local.selected_anchor_id == Some(moving.anchor_id);
                if !valid {
                    local.active_region_move = None;
                }
            }
            if local.active_region_move.is_some() {
                let pointer_cancelled = ctx.input(|i| {
                    !i.focused
                        || i.pointer.secondary_pressed()
                        || i.events
                            .iter()
                            .any(|ev| matches!(ev, egui::Event::PointerGone))
                });
                if pointer_cancelled {
                    local.active_region_move = None;
                    local.region_move_cancelled_until_release =
                        ctx.input(|i| i.pointer.primary_down() || i.pointer.primary_released());
                    local.reader_pointer_down_pos = None;
                }
            }

            let mut any_page_drag_active = false;
            let mut sub_rects: Vec<(u32, NormRect)> = Vec::new();

            for page_idx in first_vis..=last_vis {
                let Some(slot) = doc_layout.pages.get(page_idx as usize) else {
                    continue;
                };

                let page_local_x =
                    ((content_w - slot.size.x) * 0.5).max(READER_HORIZONTAL_MARGIN_PT);
                if safe_zoom > SUBTILE_ZOOM_THRESHOLD {
                    let page_local_rect =
                        egui::Rect::from_min_size(egui::pos2(page_local_x, slot.top_y), slot.size);
                    if let Some(sr) = compute_page_visible_sub_rect(page_local_rect, viewport) {
                        sub_rects.push((page_idx, sr));
                    }
                }

                let page_x = content_rect.min.x + page_local_x;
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
                    let target_rect = tex
                        .sub_rect
                        .map_or(canvas_rect, |sr| norm_rect_to_screen(canvas_rect, sr));
                    painter.image(
                        tex.texture_id,
                        target_rect,
                        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        theme::PAPER_BG,
                    );
                } else if let Some(err_msg) = vm
                    .active_page_errors
                    .and_then(|errors| errors.get(&page_idx))
                {
                    painter.rect_stroke(
                        canvas_rect,
                        theme::radius_sm_f32(),
                        egui::Stroke::new(1.0, theme::STATUS_DANGER),
                        egui::StrokeKind::Inside,
                    );
                    let err_text = format!("第 {} 页渲染失败：{err_msg}", page_idx + 1);
                    let max_wrap_w = (canvas_rect.width() - 2.0 * theme::SPACE_LG).max(40.0);
                    let mut job = egui::text::LayoutJob::simple(
                        err_text,
                        egui::FontId::proportional(theme::FONT_SUBHEAD),
                        theme::STATUS_DANGER,
                        max_wrap_w,
                    );
                    job.halign = egui::Align::Center;
                    let galley = painter.layout_job(job);
                    let text_pos = canvas_rect.center() - galley.rect.center().to_vec2();
                    painter.galley(text_pos, galley, theme::STATUS_DANGER);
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

                let mut focused_anchor_on_page: Option<&Anchor> = None;
                for &anchor in &page_anchors {
                    if local.selected_anchor_id == Some(anchor.id) {
                        focused_anchor_on_page = Some(anchor);
                        continue;
                    }
                    draw_anchor_overlay(
                        &ctx,
                        &painter,
                        canvas_rect,
                        anchor,
                        false,
                        local.active_region_resize,
                        local.active_region_move,
                        None,
                        local.focus_pulse,
                        now_secs,
                    );
                }

                // Focused region anchor: internal move body (below handles) + 8 interactive resize handles
                let mut handle_interacted = false;
                let mut move_body_interacted = false;
                let mut committed_preview_norm: Option<NormRect> = None;
                let mut handle_draw_rects: Option<[egui::Rect; 8]> = None;

                if let Some(focused_anchor) = focused_anchor_on_page {
                    if let AnchorPayload::Region { norm_rect, .. } = &focused_anchor.payload {
                        let current_norm: NormRect = local
                            .active_region_resize
                            .filter(|r| r.anchor_id == focused_anchor.id)
                            .map(|r| r.preview_rect)
                            .or_else(|| {
                                local
                                    .active_region_move
                                    .filter(|m| m.anchor_id == focused_anchor.id)
                                    .map(|m| m.preview_rect)
                            })
                            .unwrap_or(*norm_rect);
                        let mut region_screen = norm_rect_to_screen(canvas_rect, current_norm);

                        let handle_size = egui::vec2(theme::SPACE_SM, theme::SPACE_SM);
                        let mut handle_hit_rects: [(RegionResizeHandle, egui::Rect); 8] =
                            [(RegionResizeHandle::TopLeft, egui::Rect::NOTHING); 8];
                        for (idx, handle) in ALL_RESIZE_HANDLES.into_iter().enumerate() {
                            let center = region_handle_center(region_screen, handle);
                            let h_rect = egui::Rect::from_center_size(center, handle_size);
                            handle_hit_rects[idx] = (handle, h_rect.expand(theme::SPACE_XS * 0.5));
                        }

                        let pointer_on_any_handle = latest_pos_opt.is_some_and(|p| {
                            handle_hit_rects.iter().any(|&(_, hit)| hit.contains(p))
                        });
                        let press_on_any_handle = press_pos_opt.is_some_and(|p| {
                            handle_hit_rects.iter().any(|&(_, hit)| hit.contains(p))
                        });

                        // Register `region_move_body` BEFORE the 8 resize handles so handles sit above it
                        // in egui hit-test Z-order while the move body sits above `canvas_rect` and
                        // unselected anchors.
                        let body_resp = ui.interact(
                            region_screen,
                            ui.make_persistent_id(("region_move_body", focused_anchor.id)),
                            egui::Sense::drag(),
                        );

                        if local
                            .active_region_move
                            .is_some_and(|m| m.anchor_id == focused_anchor.id)
                        {
                            ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                        } else if body_resp.hovered()
                            && !pointer_on_any_handle
                            && local.active_region_resize.is_none()
                            && !local.region_move_cancelled_until_release
                            && !latest_pos_opt.is_some_and(point_hits_popover)
                        {
                            ctx.set_cursor_icon(egui::CursorIcon::Grab);
                        }

                        if body_resp.drag_started_by(egui::PointerButton::Primary) {
                            let start_pos =
                                press_pos_opt.or_else(|| body_resp.interact_pointer_pos());
                            let start_hits_handle = press_on_any_handle
                                || start_pos.is_some_and(|p| {
                                    handle_hit_rects.iter().any(|&(_, hit)| hit.contains(p))
                                });
                            let start_hits_popover = start_pos.is_some_and(point_hits_popover);
                            if !start_hits_handle
                                && !start_hits_popover
                                && local.active_region_resize.is_none()
                                && !local.region_move_cancelled_until_release
                            {
                                if let Some(start_pos) = start_pos {
                                    move_body_interacted = true;
                                    any_move_body_hit = true;
                                    local.pending_reader_selection = None;
                                    local.reader_drag_start = None;
                                    local.reader_drag_current = None;
                                    local.reader_drag_page_idx = None;
                                    local.reader_pointer_down_pos = None;
                                    let pointer_start_norm = egui::pos2(
                                        (start_pos.x - canvas_rect.min.x)
                                            / canvas_rect.width().max(1.0),
                                        (start_pos.y - canvas_rect.min.y)
                                            / canvas_rect.height().max(1.0),
                                    );
                                    local.active_region_move = Some(ActiveRegionMove {
                                        anchor_id: focused_anchor.id,
                                        orig_rect: *norm_rect,
                                        preview_rect: *norm_rect,
                                        pointer_start_screen: start_pos,
                                        pointer_start_norm,
                                        drag_exceeded_threshold: false,
                                    });
                                }
                            }
                        }

                        if body_resp.dragged_by(egui::PointerButton::Primary) {
                            if let Some(mut active) = local
                                .active_region_move
                                .filter(|m| m.anchor_id == focused_anchor.id)
                            {
                                move_body_interacted = true;
                                any_move_body_hit = true;
                                ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                                if let Some(ptr) = body_resp
                                    .interact_pointer_pos()
                                    .or_else(|| ctx.pointer_latest_pos())
                                {
                                    let screen_disp = ptr.distance(active.pointer_start_screen);
                                    if screen_disp >= REGION_MOVE_COMMIT_THRESHOLD_PT {
                                        active.drag_exceeded_threshold = true;
                                    }
                                    if active.drag_exceeded_threshold {
                                        let curr_norm = egui::pos2(
                                            (ptr.x - canvas_rect.min.x)
                                                / canvas_rect.width().max(1.0),
                                            (ptr.y - canvas_rect.min.y)
                                                / canvas_rect.height().max(1.0),
                                        );
                                        active.preview_rect = apply_region_move_delta(
                                            active.orig_rect,
                                            curr_norm - active.pointer_start_norm,
                                        );
                                    }
                                    local.active_region_move = Some(active);
                                }
                            }
                        }

                        if body_resp.drag_stopped_by(egui::PointerButton::Primary) {
                            if let Some(mut finished) = local.active_region_move.take() {
                                if finished.anchor_id == focused_anchor.id {
                                    move_body_interacted = true;
                                    any_move_body_hit = true;
                                    let end_pos_opt =
                                        body_resp.interact_pointer_pos().or(latest_pos_opt);
                                    let end_disp = end_pos_opt
                                        .map_or(0.0, |p| p.distance(finished.pointer_start_screen));
                                    if end_disp >= REGION_MOVE_COMMIT_THRESHOLD_PT {
                                        finished.drag_exceeded_threshold = true;
                                        if let Some(ptr) = end_pos_opt {
                                            let curr_norm = egui::pos2(
                                                (ptr.x - canvas_rect.min.x)
                                                    / canvas_rect.width().max(1.0),
                                                (ptr.y - canvas_rect.min.y)
                                                    / canvas_rect.height().max(1.0),
                                            );
                                            finished.preview_rect = apply_region_move_delta(
                                                finished.orig_rect,
                                                curr_norm - finished.pointer_start_norm,
                                            );
                                        }
                                    }
                                    if finished.drag_exceeded_threshold
                                        && end_disp >= REGION_MOVE_COMMIT_THRESHOLD_PT
                                        && finished.preview_rect != finished.orig_rect
                                    {
                                        committed_preview_norm = Some(finished.preview_rect);
                                        intents.push(UiIntent::RecropRegionAnchor {
                                            anchor_id: focused_anchor.id,
                                            doc_id: focused_anchor.doc_id,
                                            page_idx: focused_anchor.page_idx,
                                            norm_rect: finished.preview_rect,
                                        });
                                    }
                                } else {
                                    local.active_region_move = Some(finished);
                                }
                            }
                        }

                        if latest_pos_opt.is_some_and(|p| region_screen.contains(p)) {
                            any_move_body_hit = true;
                        }

                        for (idx, (handle, hit_rect)) in handle_hit_rects.into_iter().enumerate() {
                            let h_resp = ui.interact(
                                hit_rect,
                                ui.make_persistent_id((
                                    "region_resize_handle",
                                    focused_anchor.id,
                                    idx,
                                )),
                                egui::Sense::drag(),
                            );
                            if (h_resp.hovered() || h_resp.dragged())
                                && local.active_region_move.is_none()
                                && !latest_pos_opt.is_some_and(point_hits_popover)
                            {
                                ctx.set_cursor_icon(region_handle_cursor(handle));
                            }
                            if h_resp.drag_started_by(egui::PointerButton::Primary)
                                && local.active_region_move.is_none()
                                && !local.region_move_cancelled_until_release
                                && !press_pos_opt.is_some_and(point_hits_popover)
                            {
                                handle_interacted = true;
                                local.active_region_move = None;
                                local.pending_reader_selection = None;
                                local.reader_drag_start = None;
                                local.reader_drag_current = None;
                                local.reader_drag_page_idx = None;
                                local.reader_pointer_down_pos = None;
                                local.active_region_resize = Some(ActiveRegionResize {
                                    anchor_id: focused_anchor.id,
                                    handle,
                                    preview_rect: *norm_rect,
                                });
                            }
                            if h_resp.dragged_by(egui::PointerButton::Primary)
                                && local.active_region_move.is_none()
                            {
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
                                    if let Some(next_rect) =
                                        apply_region_resize_handle(base, handle, egui::pos2(nx, ny))
                                    {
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
                                        committed_preview_norm = Some(finished.preview_rect);
                                        intents.push(UiIntent::RecropRegionAnchor {
                                            anchor_id: focused_anchor.id,
                                            doc_id: focused_anchor.doc_id,
                                            page_idx: focused_anchor.page_idx,
                                            norm_rect: finished.preview_rect,
                                        });
                                    }
                                }
                            }

                            if let Some(rel_pos) = latest_pos_opt {
                                if hit_rect.contains(rel_pos) {
                                    any_resize_handle_hit = true;
                                }
                            }
                        }

                        let final_norm: NormRect = local
                            .active_region_resize
                            .filter(|r| r.anchor_id == focused_anchor.id)
                            .map(|r| r.preview_rect)
                            .or_else(|| {
                                local
                                    .active_region_move
                                    .filter(|m| m.anchor_id == focused_anchor.id)
                                    .map(|m| m.preview_rect)
                            })
                            .or(committed_preview_norm)
                            .unwrap_or(*norm_rect);
                        region_screen = norm_rect_to_screen(canvas_rect, final_norm);
                        focused_region_overlay = Some((focused_anchor, region_screen));

                        let mut rects = [egui::Rect::NOTHING; 8];
                        for (idx, handle) in ALL_RESIZE_HANDLES.into_iter().enumerate() {
                            let center = region_handle_center(region_screen, handle);
                            rects[idx] = egui::Rect::from_center_size(center, handle_size);
                        }
                        handle_draw_rects = Some(rects);
                    }

                    draw_anchor_overlay(
                        &ctx,
                        &painter,
                        canvas_rect,
                        focused_anchor,
                        true,
                        local.active_region_resize,
                        local.active_region_move,
                        committed_preview_norm,
                        local.focus_pulse,
                        now_secs,
                    );
                    if let Some(rects) = handle_draw_rects {
                        for h_rect in rects {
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
                if handle_interacted {
                    any_resize_handle_hit = true;
                }

                // Draw pending selection outline on the matching page while popover is visible
                if let Some(sel) = local.pending_reader_selection {
                    if sel.doc_id == doc.id && sel.page_idx == page_idx {
                        let pending_screen = norm_rect_to_screen(canvas_rect, sel.norm_rect);
                        pending_selection_screen_rect = Some(pending_screen);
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
                    && local.active_region_move.is_none()
                    && !local.region_move_cancelled_until_release
                    && !handle_interacted
                    && !move_body_interacted;
                if drag_mode_active {
                    if response.drag_started_by(egui::PointerButton::Primary)
                        && !press_pos_opt.is_some_and(point_hits_popover)
                        && !response
                            .interact_pointer_pos()
                            .is_some_and(point_hits_popover)
                    {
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

                if let Some(rel_pos) = latest_pos_opt {
                    if primary_released
                        && canvas_rect.contains(rel_pos)
                        && hit_test_anchor(&page_anchors, canvas_rect, rel_pos).is_some()
                    {
                        any_anchor_hit = true;
                    }
                }

                if response.clicked()
                    && !handle_interacted
                    && !move_body_interacted
                    && !local.region_move_cancelled_until_release
                {
                    if let Some(click_pos) = response.interact_pointer_pos() {
                        if !point_hits_popover(click_pos) {
                            if let Some(anchor_id) =
                                hit_test_anchor(&page_anchors, canvas_rect, click_pos)
                            {
                                any_anchor_hit = true;
                                local.selected_anchor_id = Some(anchor_id);
                                local.pending_reader_selection = None;
                                local.inspector_open = true;
                                intents.push(UiIntent::SelectAnchor(anchor_id));
                            } else {
                                pending_blank_deselect = true;
                            }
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

            if local.active_region_move.is_some() && !ctx.input(|i| i.pointer.primary_down()) {
                if let Some(finished) = local.active_region_move.take() {
                    if let Some(anchor) = vm.snapshot.anchors.get(&finished.anchor_id) {
                        let end_disp = latest_pos_opt
                            .map_or(0.0, |p| p.distance(finished.pointer_start_screen));
                        if finished.drag_exceeded_threshold
                            && end_disp >= REGION_MOVE_COMMIT_THRESHOLD_PT
                            && finished.preview_rect != finished.orig_rect
                        {
                            intents.push(UiIntent::RecropRegionAnchor {
                                anchor_id: anchor.id,
                                doc_id: anchor.doc_id,
                                page_idx: anchor.page_idx,
                                norm_rect: finished.preview_rect,
                            });
                        }
                    }
                }
            }

            (first_vis, last_vis, center_page, viewport.min.y, sub_rects)
        })
        .inner;

    // Render interactive popovers BEFORE any blank-click deselect so clicks inside the popover
    // (「定位脑图」, color dots, 「彻底删除」) always run and are never swallowed.
    let mut popover_interacted = false;
    if let Some(sel) = local.pending_reader_selection {
        popover_interacted |= render_selection_popover(
            &ctx,
            pane_rect,
            sel,
            pending_selection_screen_rect,
            local,
            intents,
        );
    } else if local.active_region_resize.is_none()
        && local.active_region_move.is_none()
        && local.selected_anchor_id.is_some()
    {
        if let Some((focused_anchor, region_screen)) = focused_region_overlay {
            popover_interacted |= render_selected_region_popover(
                &ctx,
                pane_rect,
                focused_anchor,
                region_screen,
                vm,
                intents,
            );
        }
    }

    let release_hits_popover = latest_pos_opt.is_some_and(point_hits_popover);
    if pending_blank_deselect
        && !popover_interacted
        && !release_hits_popover
        && !any_move_body_hit
        && !local.region_move_cancelled_until_release
    {
        local.selected_anchor_id = None;
        local.pending_reader_selection = None;
    }

    if primary_released {
        if let (Some(down_pos), Some(release_pos)) =
            (local.reader_pointer_down_pos.take(), latest_pos_opt)
        {
            let hit_popover = point_hits_popover(release_pos);
            let displacement = release_pos.distance(down_pos);
            if pane_rect.contains(release_pos)
                && !any_anchor_hit
                && !any_resize_handle_hit
                && !any_move_body_hit
                && !local.region_move_cancelled_until_release
                && !popover_interacted
                && !hit_popover
                && displacement < BLANK_CLICK_MAX_DISPLACEMENT_PT
            {
                local.selected_anchor_id = None;
                local.pending_reader_selection = None;
            }
        }
    }

    if !ctx.input(|i| i.pointer.primary_down()) {
        local.region_move_cancelled_until_release = false;
    }

    maybe_sync_visible_pages(
        &ctx,
        pane_rect.width(),
        doc.id,
        first_vis,
        last_vis,
        center_page,
        scroll_y,
        sub_rects,
        &doc_layout,
        now_secs,
        local,
        intents,
    );

    render_reader_micro_pill(&ctx, pane_rect, vm, doc.page_count, intents);
}

#[cfg(test)]
mod tests {
    use gloss_core::{
        Command, DocumentFingerprint, DocumentFormat, DomainEvent, MindMapInsertSpec, NormRect,
        WorkspaceState,
    };
    use gloss_graph::{ForestIndex, LinkIndex};

    use super::*;

    #[test]
    fn position_popover_outside_rect_avoids_occluding_selection_and_blank_click_clears_selection() {
        let viewport = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(600.0, 800.0));
        let popover_size = egui::vec2(220.0, 36.0);

        // 1. Ample space above -> places strictly above target_rect
        let middle_target =
            egui::Rect::from_min_size(egui::pos2(180.0, 300.0), egui::vec2(160.0, 60.0));
        let pos_above = position_popover_outside_rect(
            middle_target,
            popover_size,
            viewport,
            VIEWPORT_CLAMP_MARGIN,
        );
        let rect_above = egui::Rect::from_min_size(pos_above, popover_size);
        assert!(
            rect_above.max.y <= middle_target.min.y,
            "popover must be placed above target_rect without occluding it: {rect_above:?} vs {middle_target:?}"
        );
        assert!(!rect_above.intersects(middle_target));

        // 2. Target near top edge -> flips cleanly below target_rect without occluding it
        let top_target =
            egui::Rect::from_min_size(egui::pos2(180.0, 18.0), egui::vec2(160.0, 50.0));
        let pos_below = position_popover_outside_rect(
            top_target,
            popover_size,
            viewport,
            VIEWPORT_CLAMP_MARGIN,
        );
        let rect_below = egui::Rect::from_min_size(pos_below, popover_size);
        assert!(
            rect_below.min.y >= top_target.max.y,
            "popover must flip below when top space is insufficient: {rect_below:?} vs {top_target:?}"
        );
        assert!(!rect_below.intersects(top_target));

        // 3. Blank-space single-click inside reader pane clears selected_anchor_id & pending_reader_selection
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::empty());

        let mut state = WorkspaceState::new();
        let doc_ev = state
            .apply(Command::RegisterDocument {
                doc_id: None,
                title: "空白单击测试".to_owned(),
                file_path: "/tmp/blank.pdf".to_owned(),
                relative_path: Some("blank.pdf".to_owned()),
                format: DocumentFormat::Pdf,
                page_count: 1,
                fingerprint: DocumentFingerprint {
                    file_size: 128,
                    head_tail_blake3: "blank_hash".to_owned(),
                },
                now_ms: 1,
            })
            .unwrap();
        let doc_id = match &doc_ev[0] {
            DomainEvent::DocumentRegistered(d) => d.id,
            _ => unreachable!(),
        };
        let reg_ev = state
            .apply(Command::CreateRegionExcerpt {
                doc_id,
                page_idx: 0,
                norm_rect: NormRect::new(0.1, 0.1, 0.2, 0.1).unwrap(),
                image_blob_hash: "blob_blank".to_owned(),
                caption: "截图".to_owned(),
                note_markdown: String::new(),
                mindmap: Some(MindMapInsertSpec {
                    parent_id: None,
                    x: 0.0,
                    y: 0.0,
                }),
                now_ms: 2,
            })
            .unwrap();
        let anchor_id = match &reg_ev[0] {
            DomainEvent::AnchorCreated(a) => a.id,
            _ => unreachable!(),
        };

        let forest = ForestIndex::rebuild(state.snapshot());
        let links = LinkIndex::rebuild(state.snapshot());
        let empty_region_tex = std::collections::HashMap::new();
        let empty_doc_exists = std::collections::HashMap::new();
        let empty_page_tex = std::collections::HashMap::new();
        let page_sizes = [[595.0, 842.0]];
        let vm = UiViewModel {
            snapshot: state.snapshot(),
            forest: &forest,
            link_index: &links,
            active_doc_id: Some(doc_id),
            open_doc_tabs: &[doc_id],
            active_page_idx: 0,
            active_page_size_pt: Some([595.0, 842.0]),
            active_doc_page_sizes_pt: &page_sizes,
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
            focused_anchor_id: Some(anchor_id),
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
        local.sync_focus_pulse(vm.focused_anchor_id, 0.05);
        local.pending_reader_selection = Some(PendingReaderSelection {
            doc_id,
            page_idx: 0,
            norm_rect: NormRect::new(0.5, 0.5, 0.1, 0.1).unwrap(),
            anchor_screen_pos: egui::pos2(300.0, 400.0),
        });
        assert_eq!(local.selected_anchor_id, Some(anchor_id));

        let screen_rect = Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(600.0, 800.0),
        ));
        // Warm-up frame
        let warm = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.1),
                ..Default::default()
            },
            |ui| {
                let mut intents = Vec::new();
                render_reader_pane(ui, &vm, &mut local, &mut intents);
            },
        );
        warm.drop_without_applying_deltas();

        // Click blank area near bottom-right of page (far from [0.1..0.3, 0.1..0.2] anchor and popover)
        let blank_pt = egui::pos2(480.0, 620.0);
        let press = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.2),
                events: vec![
                    egui::Event::PointerMoved(blank_pt),
                    egui::Event::PointerButton {
                        pos: blank_pt,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
            |ui| {
                let mut intents = Vec::new();
                render_reader_pane(ui, &vm, &mut local, &mut intents);
            },
        );
        press.drop_without_applying_deltas();

        let release = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.25),
                events: vec![egui::Event::PointerButton {
                    pos: egui::pos2(blank_pt.x + 1.0, blank_pt.y + 1.0),
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ui| {
                let mut intents = Vec::new();
                render_reader_pane(ui, &vm, &mut local, &mut intents);
            },
        );
        release.drop_without_applying_deltas();

        assert!(
            local.selected_anchor_id.is_none(),
            "single-clicking blank reader space must immediately deselect selected_anchor_id"
        );
        assert!(
            local.pending_reader_selection.is_none(),
            "single-clicking blank reader space must clear pending_reader_selection"
        );
    }

    #[test]
    fn reader_popover_click_takes_priority_over_blank_click_and_emits_locate_anchor_in_mindmap() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::empty());

        let mut state = WorkspaceState::new();
        let doc_ev = state
            .apply(Command::RegisterDocument {
                doc_id: None,
                title: "定位脑图浮层测试".to_owned(),
                file_path: "/tmp/locate.pdf".to_owned(),
                relative_path: Some("locate.pdf".to_owned()),
                format: DocumentFormat::Pdf,
                page_count: 1,
                fingerprint: DocumentFingerprint {
                    file_size: 128,
                    head_tail_blake3: "locate_hash".to_owned(),
                },
                now_ms: 1,
            })
            .unwrap();
        let doc_id = match &doc_ev[0] {
            DomainEvent::DocumentRegistered(d) => d.id,
            _ => unreachable!(),
        };
        // Intentionally create an unmapped card (`mindmap: None`) to verify 「定位脑图」 is ALWAYS
        // shown and emits `LocateAnchorInMindMap` even when the card is not on the mind map.
        let reg_ev = state
            .apply(Command::CreateRegionExcerpt {
                doc_id,
                page_idx: 0,
                norm_rect: NormRect::new(0.2, 0.3, 0.3, 0.15).unwrap(),
                image_blob_hash: "blob_locate".to_owned(),
                caption: "架构图".to_owned(),
                note_markdown: String::new(),
                mindmap: None,
                now_ms: 2,
            })
            .unwrap();
        let anchor_id = match &reg_ev[0] {
            DomainEvent::AnchorCreated(a) => a.id,
            _ => unreachable!(),
        };

        let forest = ForestIndex::rebuild(state.snapshot());
        let links = LinkIndex::rebuild(state.snapshot());
        let empty_region_tex = std::collections::HashMap::new();
        let empty_doc_exists = std::collections::HashMap::new();
        let empty_page_tex = std::collections::HashMap::new();
        let page_sizes = [[595.0, 842.0]];
        let vm = UiViewModel {
            snapshot: state.snapshot(),
            forest: &forest,
            link_index: &links,
            active_doc_id: Some(doc_id),
            open_doc_tabs: &[doc_id],
            active_page_idx: 0,
            active_page_size_pt: Some([595.0, 842.0]),
            active_doc_page_sizes_pt: &page_sizes,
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
            focused_anchor_id: Some(anchor_id),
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
        local.selected_anchor_id = Some(anchor_id);

        let screen_rect = Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(600.0, 800.0),
        ));

        // Warm-up frames so the popover area rect is laid out in egui memory
        for step in 0..2 {
            let out = ctx.run_ui(
                egui::RawInput {
                    screen_rect,
                    time: Some(0.1 + step as f64 * 0.05),
                    ..Default::default()
                },
                |ui| {
                    let mut intents = Vec::new();
                    render_reader_pane(ui, &vm, &mut local, &mut intents);
                },
            );
            out.drop_without_applying_deltas();
        }

        let popover_rect = ctx
            .memory(|m| m.area_rect(egui::Id::unique("reader_selected_region_popover")))
            .expect("selected region popover must be rendered");

        // Probe across the popover horizontal strip to locate and click the 「定位脑图」 button
        let mut emitted_locate = false;
        let click_y = popover_rect.center().y;
        for step in 0..16 {
            let t = 0.35 + (step as f32) * 0.04;
            let click_pos = egui::pos2(
                popover_rect.min.x + popover_rect.width() * t.clamp(0.05, 0.95),
                click_y,
            );
            let mut click_intents = Vec::new();
            let press = ctx.run_ui(
                egui::RawInput {
                    screen_rect,
                    time: Some(0.3 + step as f64 * 0.1),
                    events: vec![
                        egui::Event::PointerMoved(click_pos),
                        egui::Event::PointerButton {
                            pos: click_pos,
                            button: egui::PointerButton::Primary,
                            pressed: true,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                    ..Default::default()
                },
                |ui| {
                    render_reader_pane(ui, &vm, &mut local, &mut click_intents);
                },
            );
            press.drop_without_applying_deltas();

            let release = ctx.run_ui(
                egui::RawInput {
                    screen_rect,
                    time: Some(0.32 + step as f64 * 0.1),
                    events: vec![egui::Event::PointerButton {
                        pos: click_pos,
                        button: egui::PointerButton::Primary,
                        pressed: false,
                        modifiers: egui::Modifiers::NONE,
                    }],
                    ..Default::default()
                },
                |ui| {
                    render_reader_pane(ui, &vm, &mut local, &mut click_intents);
                },
            );
            release.drop_without_applying_deltas();

            assert_eq!(
                local.selected_anchor_id,
                Some(anchor_id),
                "clicking inside the popover must NEVER be swallowed by blank-click deselect"
            );
            if click_intents.contains(&UiIntent::LocateAnchorInMindMap { anchor_id }) {
                emitted_locate = true;
                break;
            }
        }

        assert!(
            emitted_locate,
            "clicking 「定位脑图」 inside the popover must emit UiIntent::LocateAnchorInMindMap"
        );
    }

    #[test]
    fn reader_two_pass_emits_pass1_immediately_then_pass2_after_60ms_and_computes_subtile_above_1_5x(
    ) {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::empty());

        let mut state = WorkspaceState::new();
        let doc_ev = state
            .apply(Command::RegisterDocument {
                doc_id: None,
                title: "两阶段高倍瓦片测试".to_owned(),
                file_path: "/tmp/twopass.pdf".to_owned(),
                relative_path: Some("twopass.pdf".to_owned()),
                format: DocumentFormat::Pdf,
                page_count: 3,
                fingerprint: DocumentFingerprint {
                    file_size: 256,
                    head_tail_blake3: "twopass_hash".to_owned(),
                },
                now_ms: 1,
            })
            .unwrap();
        let doc_id = match &doc_ev[0] {
            DomainEvent::DocumentRegistered(d) => d.id,
            _ => unreachable!(),
        };

        let forest = ForestIndex::rebuild(state.snapshot());
        let links = LinkIndex::rebuild(state.snapshot());
        let empty_region_tex = std::collections::HashMap::new();
        let empty_doc_exists = std::collections::HashMap::new();
        let empty_page_tex = std::collections::HashMap::new();
        let page_sizes = [[595.0, 842.0]; 3];
        let vm = UiViewModel {
            snapshot: state.snapshot(),
            forest: &forest,
            link_index: &links,
            active_doc_id: Some(doc_id),
            open_doc_tabs: &[doc_id],
            active_page_idx: 0,
            active_page_size_pt: Some([595.0, 842.0]),
            active_doc_page_sizes_pt: &page_sizes,
            fit_to_width: false,
            zoom: 2.0, // > SUBTILE_ZOOM_THRESHOLD (1.5)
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

        let screen_rect = Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(600.0, 500.0),
        ));
        let mut local = UiLocalState::new();

        let run_frame = |time_secs: f64, local: &mut UiLocalState| -> Vec<UiIntent> {
            let mut intents = Vec::new();
            let out = ctx.run_ui(
                egui::RawInput {
                    screen_rect,
                    time: Some(time_secs),
                    ..Default::default()
                },
                |ui| {
                    render_reader_pane(ui, &vm, local, &mut intents);
                },
            );
            out.drop_without_applying_deltas();
            intents
        };

        // Frame 1: immediately emits Pass 1 (hires_ready = false) with localized sub_rects
        let pass1_intents = run_frame(0.1, &mut local);
        let (pass1_hires, pass1_sub_rects) = pass1_intents
            .iter()
            .find_map(|i| match i {
                UiIntent::SyncVisiblePages {
                    hires_ready,
                    sub_rects,
                    ..
                } => Some((*hires_ready, sub_rects.clone())),
                _ => None,
            })
            .expect("first frame must immediately emit Pass 1 SyncVisiblePages");
        assert!(
            !pass1_hires,
            "initial viewport change must emit Pass 1 with hires_ready = false"
        );
        assert!(
            !pass1_sub_rects.is_empty(),
            "zoom 2.0 (> 1.5x) must compute localized sub_rects for visible pages"
        );
        for &(_, sr) in &pass1_sub_rects {
            assert!(sr.x >= 0.0 && sr.y >= 0.0);
            assert!(sr.x + sr.width <= 1.0 + 1e-5);
            assert!(sr.y + sr.height <= 1.0 + 1e-5);
            assert!(
                sr.width < 1.0 || sr.height < 1.0,
                "sub_rect at 2.0x inside 600x500 viewport must be a strict sub-region: {sr:?}"
            );
        }
        assert!(!local.reader_hires_dispatched);

        // Frame 2: immediately before 60ms settle -> no Pass 2 yet
        let mid_intents = run_frame(0.12, &mut local);
        assert!(
            !mid_intents
                .iter()
                .any(|i| matches!(i, UiIntent::SyncVisiblePages { .. })),
            "must wait >= 60ms before emitting Pass 2 HiRes"
        );
        assert!(!local.reader_hires_dispatched);

        // Advance settle timer past PASS2_HIRES_SETTLE_MS (60ms) -> emits Pass 2 HiRes
        std::thread::sleep(Duration::from_millis(PASS2_HIRES_SETTLE_MS + 10));
        let pass2_intents = run_frame(0.2, &mut local);
        let (pass2_hires, pass2_sub_rects) = pass2_intents
            .iter()
            .find_map(|i| match i {
                UiIntent::SyncVisiblePages {
                    hires_ready,
                    sub_rects,
                    ..
                } => Some((*hires_ready, sub_rects.clone())),
                _ => None,
            })
            .expect("after 60ms settle must emit Pass 2 HiRes SyncVisiblePages");
        assert!(
            pass2_hires,
            "settled frame must emit Pass 2 with hires_ready = true"
        );
        assert!(
            !pass2_sub_rects.is_empty(),
            "Pass 2 at 2.0x must also carry localized sub_rects"
        );
        assert!(local.reader_hires_dispatched);

        // Frame 4: once Pass 2 is dispatched and viewport is unchanged, no duplicate emissions
        let settled_intents = run_frame(0.3, &mut local);
        assert!(
            !settled_intents
                .iter()
                .any(|i| matches!(i, UiIntent::SyncVisiblePages { .. })),
            "settled reader must not emit duplicate SyncVisiblePages after Pass 2"
        );
    }

    fn setup_selected_region_test_state(
        orig_rect: NormRect,
    ) -> (
        WorkspaceState,
        ForestIndex,
        LinkIndex,
        gloss_core::DocumentId,
        AnchorId,
    ) {
        let mut state = WorkspaceState::new();
        let doc_ev = state
            .apply(Command::RegisterDocument {
                doc_id: None,
                title: "框内拖拽测试文档".to_owned(),
                file_path: "/tmp/drag_move.pdf".to_owned(),
                relative_path: Some("drag_move.pdf".to_owned()),
                format: DocumentFormat::Pdf,
                page_count: 1,
                fingerprint: DocumentFingerprint {
                    file_size: 256,
                    head_tail_blake3: "drag_move_hash".to_owned(),
                },
                now_ms: 1,
            })
            .unwrap();
        let doc_id = match &doc_ev[0] {
            DomainEvent::DocumentRegistered(d) => d.id,
            _ => unreachable!(),
        };
        let reg_ev = state
            .apply(Command::CreateRegionExcerpt {
                doc_id,
                page_idx: 0,
                norm_rect: orig_rect,
                image_blob_hash: "blob_drag_move".to_owned(),
                caption: "截图框".to_owned(),
                note_markdown: String::new(),
                mindmap: None,
                now_ms: 2,
            })
            .unwrap();
        let anchor_id = match &reg_ev[0] {
            DomainEvent::AnchorCreated(a) => a.id,
            _ => unreachable!(),
        };
        let forest = ForestIndex::rebuild(state.snapshot());
        let links = LinkIndex::rebuild(state.snapshot());
        (state, forest, links, doc_id, anchor_id)
    }

    fn region_screen_for_first_page(pane_width: f32, norm_rect: NormRect) -> egui::Rect {
        let page_sizes = [[595.0, 842.0]];
        let layout = compute_continuous_doc_layout(pane_width, &page_sizes, true, 1.0, 1.0);
        let slot = &layout.pages[0];
        let content_w = (layout.max_width + 2.0 * READER_HORIZONTAL_MARGIN_PT).max(pane_width);
        let page_x = ((content_w - slot.size.x) * 0.5).max(READER_HORIZONTAL_MARGIN_PT);
        let canvas_rect = egui::Rect::from_min_size(egui::pos2(page_x, slot.top_y), slot.size);
        norm_rect_to_screen(canvas_rect, norm_rect)
    }

    fn selected_region_popover_visible(ctx: &egui::Context) -> bool {
        let layer_id = egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::unique("reader_selected_region_popover"),
        );
        ctx.memory(|m| m.areas().visible_last_frame(&layer_id))
    }

    #[test]
    fn selected_region_internal_drag_move_updates_preview_hides_popover_and_commits_on_release() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::empty());

        let orig_rect = NormRect::new(0.20, 0.25, 0.30, 0.15).unwrap();
        let (state, forest, links, doc_id, anchor_id) = setup_selected_region_test_state(orig_rect);
        let empty_region_tex = std::collections::HashMap::new();
        let empty_doc_exists = std::collections::HashMap::new();
        let empty_page_tex = std::collections::HashMap::new();
        let page_sizes = [[595.0, 842.0]];
        let vm = UiViewModel {
            snapshot: state.snapshot(),
            forest: &forest,
            link_index: &links,
            active_doc_id: Some(doc_id),
            open_doc_tabs: &[doc_id],
            active_page_idx: 0,
            active_page_size_pt: Some([595.0, 842.0]),
            active_doc_page_sizes_pt: &page_sizes,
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
            focused_anchor_id: Some(anchor_id),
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

        let pane_w = 600.0;
        let screen_rect = Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(pane_w, 800.0),
        ));
        let region_screen = region_screen_for_first_page(pane_w, orig_rect);
        let center = region_screen.center();

        let mut local = UiLocalState::new();
        local.selected_anchor_id = Some(anchor_id);

        // Warm-up + hover inside selected box -> CursorIcon::Grab and popover visible
        let mut cursor_hover = egui::CursorIcon::Default;
        for (idx, evs) in [vec![], vec![egui::Event::PointerMoved(center)]]
            .into_iter()
            .enumerate()
        {
            let out = ctx.run_ui(
                egui::RawInput {
                    screen_rect,
                    time: Some(0.1 + idx as f64 * 0.05),
                    events: evs,
                    ..Default::default()
                },
                |ui| {
                    let mut intents = Vec::new();
                    render_reader_pane(ui, &vm, &mut local, &mut intents);
                },
            );
            cursor_hover = out.platform_output.cursor_icon;
            out.drop_without_applying_deltas();
        }
        assert_eq!(cursor_hover, egui::CursorIcon::Grab);
        assert!(
            selected_region_popover_visible(&ctx),
            "popover must be visible when selected box is hovered without dragging"
        );

        // Press inside selected box
        let mut press_intents = Vec::new();
        let press = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.20),
                events: vec![egui::Event::PointerButton {
                    pos: center,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ui| {
                render_reader_pane(ui, &vm, &mut local, &mut press_intents);
            },
        );
        press.drop_without_applying_deltas();
        assert!(local.active_region_move.is_some());

        // Small >= 2pt move (3.0pt) must already trigger threshold (even below egui's 6pt click dist)
        let small_pos = egui::pos2(center.x + 3.0, center.y);
        let mut small_intents = Vec::new();
        let small_drag = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.25),
                events: vec![egui::Event::PointerMoved(small_pos)],
                ..Default::default()
            },
            |ui| {
                render_reader_pane(ui, &vm, &mut local, &mut small_intents);
            },
        );
        small_drag.drop_without_applying_deltas();
        let active_after_small = local.active_region_move.expect("must stay in move mode");
        assert!(active_after_small.drag_exceeded_threshold);
        assert_eq!(active_after_small.preview_rect.width, orig_rect.width);
        assert_eq!(active_after_small.preview_rect.height, orig_rect.height);
        assert!(active_after_small.preview_rect.x > orig_rect.x);

        // Larger drag -> updates preview rect, hides popover, shows Grabbing, blocks marquee selection
        let drag_pos = egui::pos2(center.x + 42.0, center.y + 30.0);
        let mut drag_intents = Vec::new();
        let drag = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.30),
                events: vec![egui::Event::PointerMoved(drag_pos)],
                ..Default::default()
            },
            |ui| {
                render_reader_pane(ui, &vm, &mut local, &mut drag_intents);
            },
        );
        let drag_cursor = drag.platform_output.cursor_icon;
        drag.drop_without_applying_deltas();

        assert_eq!(drag_cursor, egui::CursorIcon::Grabbing);
        assert!(
            !selected_region_popover_visible(&ctx),
            "in-place popover must be hidden while dragging selected box"
        );
        assert!(local.pending_reader_selection.is_none());
        assert!(local.reader_drag_start.is_none());
        assert!(
            !drag_intents
                .iter()
                .any(|i| matches!(i, UiIntent::RecropRegionAnchor { .. })),
            "must not commit RecropRegionAnchor before release"
        );

        let moved_preview = local.active_region_move.unwrap().preview_rect;
        assert_eq!(moved_preview.width, orig_rect.width);
        assert_eq!(moved_preview.height, orig_rect.height);
        assert!(moved_preview.x > orig_rect.x);
        assert!(moved_preview.y > orig_rect.y);

        // Release pointer -> emits single RecropRegionAnchor
        let mut release_intents = Vec::new();
        let release = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.35),
                events: vec![egui::Event::PointerButton {
                    pos: drag_pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ui| {
                render_reader_pane(ui, &vm, &mut local, &mut release_intents);
            },
        );
        release.drop_without_applying_deltas();

        assert!(local.active_region_move.is_none());
        assert!(local.pending_reader_selection.is_none());
        assert_eq!(local.selected_anchor_id, Some(anchor_id));

        let recrops: Vec<_> = release_intents
            .iter()
            .filter_map(|i| match i {
                UiIntent::RecropRegionAnchor {
                    anchor_id: aid,
                    doc_id: did,
                    page_idx,
                    norm_rect,
                } => Some((*aid, *did, *page_idx, *norm_rect)),
                _ => None,
            })
            .collect();
        assert_eq!(
            recrops.len(),
            1,
            "releasing moved box must emit exactly one RecropRegionAnchor: {release_intents:?}"
        );
        let (aid, did, page_idx, committed) = recrops[0];
        assert_eq!(aid, anchor_id);
        assert_eq!(did, doc_id);
        assert_eq!(page_idx, 0);
        assert_eq!(committed.width, orig_rect.width);
        assert_eq!(committed.height, orig_rect.height);
        assert_eq!(committed, moved_preview);
    }

    #[test]
    fn selected_region_resize_handle_takes_z_order_priority_over_internal_move() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::empty());

        let orig_rect = NormRect::new(0.20, 0.25, 0.30, 0.15).unwrap();
        let (state, forest, links, doc_id, anchor_id) = setup_selected_region_test_state(orig_rect);
        let empty_region_tex = std::collections::HashMap::new();
        let empty_doc_exists = std::collections::HashMap::new();
        let empty_page_tex = std::collections::HashMap::new();
        let page_sizes = [[595.0, 842.0]];
        let vm = UiViewModel {
            snapshot: state.snapshot(),
            forest: &forest,
            link_index: &links,
            active_doc_id: Some(doc_id),
            open_doc_tabs: &[doc_id],
            active_page_idx: 0,
            active_page_size_pt: Some([595.0, 842.0]),
            active_doc_page_sizes_pt: &page_sizes,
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
            focused_anchor_id: Some(anchor_id),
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

        let pane_w = 600.0;
        let screen_rect = Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(pane_w, 800.0),
        ));
        let region_screen = region_screen_for_first_page(pane_w, orig_rect);
        let br_handle = region_screen.right_bottom();

        let mut local = UiLocalState::new();
        local.selected_anchor_id = Some(anchor_id);

        // Warm up and hover BottomRight handle -> must show ResizeNwSe, NOT Grab
        let mut hover_cursor = egui::CursorIcon::Default;
        for (idx, evs) in [vec![], vec![egui::Event::PointerMoved(br_handle)]]
            .into_iter()
            .enumerate()
        {
            let out = ctx.run_ui(
                egui::RawInput {
                    screen_rect,
                    time: Some(0.1 + idx as f64 * 0.05),
                    events: evs,
                    ..Default::default()
                },
                |ui| {
                    let mut intents = Vec::new();
                    render_reader_pane(ui, &vm, &mut local, &mut intents);
                },
            );
            hover_cursor = out.platform_output.cursor_icon;
            out.drop_without_applying_deltas();
        }
        assert_eq!(hover_cursor, egui::CursorIcon::ResizeNwSe);

        // Drag BottomRight handle -> triggers ActiveRegionResize, NOT ActiveRegionMove
        let press = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.20),
                events: vec![egui::Event::PointerButton {
                    pos: br_handle,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ui| {
                let mut intents = Vec::new();
                render_reader_pane(ui, &vm, &mut local, &mut intents);
            },
        );
        press.drop_without_applying_deltas();
        assert!(local.active_region_resize.is_some());
        assert!(local.active_region_move.is_none());

        let drag_to = egui::pos2(br_handle.x + 28.0, br_handle.y + 24.0);
        let drag = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.25),
                events: vec![egui::Event::PointerMoved(drag_to)],
                ..Default::default()
            },
            |ui| {
                let mut intents = Vec::new();
                render_reader_pane(ui, &vm, &mut local, &mut intents);
            },
        );
        drag.drop_without_applying_deltas();
        assert!(local.active_region_resize.is_some());
        assert!(local.active_region_move.is_none());

        let mut release_intents = Vec::new();
        let release = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.30),
                events: vec![egui::Event::PointerButton {
                    pos: drag_to,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ui| {
                render_reader_pane(ui, &vm, &mut local, &mut release_intents);
            },
        );
        release.drop_without_applying_deltas();

        let resized_rect = release_intents
            .iter()
            .find_map(|i| match i {
                UiIntent::RecropRegionAnchor { norm_rect, .. } => Some(*norm_rect),
                _ => None,
            })
            .expect("releasing resize handle must emit RecropRegionAnchor");
        assert!(resized_rect.width > orig_rect.width);
        assert!(resized_rect.height > orig_rect.height);
    }

    #[test]
    fn selected_region_micro_drag_below_threshold_does_not_recrop_and_keeps_selection() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::empty());

        let orig_rect = NormRect::new(0.20, 0.25, 0.30, 0.15).unwrap();
        let (state, forest, links, doc_id, anchor_id) = setup_selected_region_test_state(orig_rect);
        let empty_region_tex = std::collections::HashMap::new();
        let empty_doc_exists = std::collections::HashMap::new();
        let empty_page_tex = std::collections::HashMap::new();
        let page_sizes = [[595.0, 842.0]];
        let vm = UiViewModel {
            snapshot: state.snapshot(),
            forest: &forest,
            link_index: &links,
            active_doc_id: Some(doc_id),
            open_doc_tabs: &[doc_id],
            active_page_idx: 0,
            active_page_size_pt: Some([595.0, 842.0]),
            active_doc_page_sizes_pt: &page_sizes,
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
            focused_anchor_id: Some(anchor_id),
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

        let pane_w = 600.0;
        let screen_rect = Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(pane_w, 800.0),
        ));
        let center = region_screen_for_first_page(pane_w, orig_rect).center();

        let mut local = UiLocalState::new();
        local.selected_anchor_id = Some(anchor_id);

        // Warm up
        let warm = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.1),
                ..Default::default()
            },
            |ui| {
                let mut intents = Vec::new();
                render_reader_pane(ui, &vm, &mut local, &mut intents);
            },
        );
        warm.drop_without_applying_deltas();

        // Micro-drag (1.5pt < 2.0pt threshold) inside selected box
        let mut all_intents = Vec::new();
        let press = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.2),
                events: vec![
                    egui::Event::PointerMoved(center),
                    egui::Event::PointerButton {
                        pos: center,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
            |ui| {
                render_reader_pane(ui, &vm, &mut local, &mut all_intents);
            },
        );
        press.drop_without_applying_deltas();

        let jitter_pos = egui::pos2(center.x + 1.5, center.y);
        let move_ev = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.25),
                events: vec![egui::Event::PointerMoved(jitter_pos)],
                ..Default::default()
            },
            |ui| {
                render_reader_pane(ui, &vm, &mut local, &mut all_intents);
            },
        );
        move_ev.drop_without_applying_deltas();

        let release = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.30),
                events: vec![egui::Event::PointerButton {
                    pos: jitter_pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ui| {
                render_reader_pane(ui, &vm, &mut local, &mut all_intents);
            },
        );
        release.drop_without_applying_deltas();

        assert!(local.active_region_move.is_none());
        assert_eq!(local.selected_anchor_id, Some(anchor_id));
        assert!(local.pending_reader_selection.is_none());
        assert!(selected_region_popover_visible(&ctx));
        assert!(
            !all_intents
                .iter()
                .any(|i| matches!(i, UiIntent::RecropRegionAnchor { .. })),
            "micro-drag < 2pt must emit zero RecropRegionAnchor: {all_intents:?}"
        );
    }

    #[test]
    fn selected_region_drag_move_cg_mid_drag_rolls_back_without_recrop() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::empty());

        let orig_rect = NormRect::new(0.20, 0.25, 0.30, 0.15).unwrap();
        let (state, forest, links, doc_id, anchor_id) = setup_selected_region_test_state(orig_rect);
        let empty_region_tex = std::collections::HashMap::new();
        let empty_doc_exists = std::collections::HashMap::new();
        let empty_page_tex = std::collections::HashMap::new();
        let page_sizes = [[595.0, 842.0]];
        let vm = UiViewModel {
            snapshot: state.snapshot(),
            forest: &forest,
            link_index: &links,
            active_doc_id: Some(doc_id),
            open_doc_tabs: &[doc_id],
            active_page_idx: 0,
            active_page_size_pt: Some([595.0, 842.0]),
            active_doc_page_sizes_pt: &page_sizes,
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
            focused_anchor_id: Some(anchor_id),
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

        let pane_w = 600.0;
        let screen_rect = Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(pane_w, 800.0),
        ));
        let center = region_screen_for_first_page(pane_w, orig_rect).center();

        let mut local = UiLocalState::new();
        local.selected_anchor_id = Some(anchor_id);

        // Warm-up
        let warm = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.1),
                ..Default::default()
            },
            |ui| {
                let mut intents = Vec::new();
                render_reader_pane(ui, &vm, &mut local, &mut intents);
            },
        );
        warm.drop_without_applying_deltas();

        // Press & drag >= 2pt
        let press = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.2),
                events: vec![
                    egui::Event::PointerMoved(center),
                    egui::Event::PointerButton {
                        pos: center,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
            |ui| {
                let mut intents = Vec::new();
                render_reader_pane(ui, &vm, &mut local, &mut intents);
            },
        );
        press.drop_without_applying_deltas();

        let drag_pos = egui::pos2(center.x + 50.0, center.y + 40.0);
        let drag = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.25),
                events: vec![egui::Event::PointerMoved(drag_pos)],
                ..Default::default()
            },
            |ui| {
                let mut intents = Vec::new();
                render_reader_pane(ui, &vm, &mut local, &mut intents);
            },
        );
        drag.drop_without_applying_deltas();
        assert!(local.active_region_move.is_some());
        assert!(local.active_region_move.unwrap().drag_exceeded_threshold);

        // Press C-g mid-drag while mouse button is still held down
        let mut all_intents = Vec::new();
        let cg_frame = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.30),
                events: vec![egui::Event::Key {
                    key: egui::Key::G,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::CTRL,
                }],
                ..Default::default()
            },
            |ui| {
                crate::shortcuts::process_global_shortcuts(&ctx, &vm, &mut local, &mut all_intents);
                render_reader_pane(ui, &vm, &mut local, &mut all_intents);
            },
        );
        cg_frame.drop_without_applying_deltas();
        assert!(local.active_region_move.is_none());
        assert!(local.region_move_cancelled_until_release);
        assert_eq!(local.selected_anchor_id, Some(anchor_id));

        // Release pointer after C-g -> must NOT emit RecropRegionAnchor, must NOT trigger selection or deselect
        let release = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.35),
                events: vec![egui::Event::PointerButton {
                    pos: drag_pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ui| {
                crate::shortcuts::process_global_shortcuts(&ctx, &vm, &mut local, &mut all_intents);
                render_reader_pane(ui, &vm, &mut local, &mut all_intents);
            },
        );
        release.drop_without_applying_deltas();

        assert!(local.active_region_move.is_none());
        assert!(!local.region_move_cancelled_until_release);
        assert_eq!(local.selected_anchor_id, Some(anchor_id));
        assert!(local.pending_reader_selection.is_none());
        assert!(
            !all_intents
                .iter()
                .any(|i| matches!(i, UiIntent::RecropRegionAnchor { .. })),
            "C-g mid-drag rollback must emit zero RecropRegionAnchor: {all_intents:?}"
        );
    }

    #[test]
    fn closed_selection_popover_stale_area_rect_does_not_block_region_drag_move() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::empty());

        let orig_rect = NormRect::new(0.20, 0.25, 0.30, 0.15).unwrap();
        let (state, forest, links, doc_id, anchor_id) = setup_selected_region_test_state(orig_rect);
        let empty_region_tex = std::collections::HashMap::new();
        let empty_doc_exists = std::collections::HashMap::new();
        let empty_page_tex = std::collections::HashMap::new();
        let page_sizes = [[595.0, 842.0]];
        let vm = UiViewModel {
            snapshot: state.snapshot(),
            forest: &forest,
            link_index: &links,
            active_doc_id: Some(doc_id),
            open_doc_tabs: &[doc_id],
            active_page_idx: 0,
            active_page_size_pt: Some([595.0, 842.0]),
            active_doc_page_sizes_pt: &page_sizes,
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
            focused_anchor_id: Some(anchor_id),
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

        let pane_w = 600.0;
        let screen_rect = Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(pane_w, 800.0),
        ));
        let region_screen = region_screen_for_first_page(pane_w, orig_rect);

        // Place pending_reader_selection just below region_screen center so reader_selection_popover
        // renders right above it and overlaps the interior of `region_screen`.
        let mut local = UiLocalState::new();
        local.pending_reader_selection = Some(PendingReaderSelection {
            doc_id,
            page_idx: 0,
            norm_rect: NormRect::new(0.22, 0.37, 0.20, 0.04).unwrap(),
            anchor_screen_pos: region_screen.center(),
        });

        for idx in 0..2 {
            let out = ctx.run_ui(
                egui::RawInput {
                    screen_rect,
                    time: Some(0.1 + idx as f64 * 0.05),
                    ..Default::default()
                },
                |ui| {
                    let mut intents = Vec::new();
                    render_reader_pane(ui, &vm, &mut local, &mut intents);
                },
            );
            out.drop_without_applying_deltas();
        }

        let old_popover_rect = ctx
            .memory(|m| m.area_rect(egui::Id::unique("reader_selection_popover")))
            .expect("selection popover must have laid out an area_rect");
        let overlap = region_screen.intersect(old_popover_rect);
        assert!(
            overlap.width() > 20.0 && overlap.height() > 10.0,
            "selection popover must overlap selected region interior: {region_screen:?} vs {old_popover_rect:?}"
        );

        // Close reader_selection_popover by clicking its "×" close button on the right edge
        let click_y = old_popover_rect.center().y;
        for step in 0..12 {
            let t = 0.80 + (step as f32) * 0.018;
            let click_pos = egui::pos2(
                old_popover_rect.min.x + old_popover_rect.width() * t.clamp(0.05, 0.98),
                click_y,
            );
            let press = ctx.run_ui(
                egui::RawInput {
                    screen_rect,
                    time: Some(0.2 + step as f64 * 0.05),
                    events: vec![
                        egui::Event::PointerMoved(click_pos),
                        egui::Event::PointerButton {
                            pos: click_pos,
                            button: egui::PointerButton::Primary,
                            pressed: true,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                    ..Default::default()
                },
                |ui| {
                    let mut intents = Vec::new();
                    render_reader_pane(ui, &vm, &mut local, &mut intents);
                },
            );
            press.drop_without_applying_deltas();

            let release = ctx.run_ui(
                egui::RawInput {
                    screen_rect,
                    time: Some(0.22 + step as f64 * 0.05),
                    events: vec![egui::Event::PointerButton {
                        pos: click_pos,
                        button: egui::PointerButton::Primary,
                        pressed: false,
                        modifiers: egui::Modifiers::NONE,
                    }],
                    ..Default::default()
                },
                |ui| {
                    let mut intents = Vec::new();
                    render_reader_pane(ui, &vm, &mut local, &mut intents);
                },
            );
            release.drop_without_applying_deltas();

            if local.pending_reader_selection.is_none() {
                break;
            }
        }
        assert!(
            local.pending_reader_selection.is_none(),
            "clicking × must close reader_selection_popover"
        );
        // Confirm egui Memory still retains the stale area_rect for the closed popover
        assert!(ctx
            .memory(|m| m.area_rect(egui::Id::unique("reader_selection_popover")))
            .is_some());

        // Select the region anchor whose interior overlaps the stale popover rect
        local.selected_anchor_id = Some(anchor_id);
        let warm_selected = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.90),
                ..Default::default()
            },
            |ui| {
                let mut intents = Vec::new();
                render_reader_pane(ui, &vm, &mut local, &mut intents);
            },
        );
        warm_selected.drop_without_applying_deltas();

        // Pick a point inside the overlap (far from the 8 handles)
        let drag_start = overlap.center();
        assert!(region_screen.contains(drag_start));
        assert!(old_popover_rect.contains(drag_start));

        // Hover at `drag_start` -> stale popover rect must NOT block CursorIcon::Grab
        let hover_out = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.95),
                events: vec![egui::Event::PointerMoved(drag_start)],
                ..Default::default()
            },
            |ui| {
                let mut intents = Vec::new();
                render_reader_pane(ui, &vm, &mut local, &mut intents);
            },
        );
        let hover_cursor = hover_out.platform_output.cursor_icon;
        hover_out.drop_without_applying_deltas();
        assert_eq!(hover_cursor, egui::CursorIcon::Grab);

        // Press & drag from `drag_start` -> must move box with Grabbing without starting marquee
        let press = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(1.00),
                events: vec![egui::Event::PointerButton {
                    pos: drag_start,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ui| {
                let mut intents = Vec::new();
                render_reader_pane(ui, &vm, &mut local, &mut intents);
            },
        );
        press.drop_without_applying_deltas();

        let drag_to = egui::pos2(drag_start.x + 32.0, drag_start.y + 22.0);
        let drag_out = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(1.05),
                events: vec![egui::Event::PointerMoved(drag_to)],
                ..Default::default()
            },
            |ui| {
                let mut intents = Vec::new();
                render_reader_pane(ui, &vm, &mut local, &mut intents);
            },
        );
        let drag_cursor = drag_out.platform_output.cursor_icon;
        drag_out.drop_without_applying_deltas();

        assert_eq!(drag_cursor, egui::CursorIcon::Grabbing);
        assert!(local.active_region_move.is_some());
        assert!(local.reader_drag_start.is_none());
        assert!(local.pending_reader_selection.is_none());

        let mut release_intents = Vec::new();
        let release_out = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(1.10),
                events: vec![egui::Event::PointerButton {
                    pos: drag_to,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ui| {
                render_reader_pane(ui, &vm, &mut local, &mut release_intents);
            },
        );
        release_out.drop_without_applying_deltas();

        let recrops: Vec<_> = release_intents
            .iter()
            .filter_map(|i| match i {
                UiIntent::RecropRegionAnchor { norm_rect, .. } => Some(*norm_rect),
                _ => None,
            })
            .collect();
        assert_eq!(recrops.len(), 1);
        assert_eq!(recrops[0].width, orig_rect.width);
        assert_eq!(recrops[0].height, orig_rect.height);
        assert!(recrops[0].x > orig_rect.x);
        assert!(recrops[0].y > orig_rect.y);
        assert!(local.pending_reader_selection.is_none());
    }

    #[test]
    fn reader_micro_scroll_within_same_pages_does_not_reset_hires_dispatch() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::empty());

        let mut state = WorkspaceState::new();
        let doc_ev = state
            .apply(Command::RegisterDocument {
                doc_id: None,
                title: "微滚动防抖测试".to_owned(),
                file_path: "/tmp/micro_scroll.pdf".to_owned(),
                relative_path: Some("micro_scroll.pdf".to_owned()),
                format: DocumentFormat::Pdf,
                page_count: 8,
                fingerprint: DocumentFingerprint {
                    file_size: 512,
                    head_tail_blake3: "micro_scroll_hash".to_owned(),
                },
                now_ms: 1,
            })
            .unwrap();
        let doc_id = match &doc_ev[0] {
            DomainEvent::DocumentRegistered(d) => d.id,
            _ => unreachable!(),
        };

        let forest = ForestIndex::rebuild(state.snapshot());
        let links = LinkIndex::rebuild(state.snapshot());
        let empty_region_tex = std::collections::HashMap::new();
        let empty_doc_exists = std::collections::HashMap::new();
        let empty_page_tex = std::collections::HashMap::new();
        let page_sizes = [[595.0, 842.0]; 8];
        let vm = UiViewModel {
            snapshot: state.snapshot(),
            forest: &forest,
            link_index: &links,
            active_doc_id: Some(doc_id),
            open_doc_tabs: &[doc_id],
            active_page_idx: 0,
            active_page_size_pt: Some([595.0, 842.0]),
            active_doc_page_sizes_pt: &page_sizes,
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

        let screen_rect = Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(600.0, 500.0),
        ));
        let hover_pos = egui::pos2(300.0, 250.0);
        let mut local = UiLocalState::new();

        let run_wheel = |time_secs: f64, wheel_y: Option<f32>, local: &mut UiLocalState| {
            let mut events = vec![egui::Event::PointerMoved(hover_pos)];
            if let Some(dy) = wheel_y {
                events.push(egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, dy),
                    modifiers: egui::Modifiers::NONE,
                    phase: egui::TouchPhase::Start,
                    source: egui::MouseWheelSource::Trackpad,
                });
                events.push(egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, dy),
                    modifiers: egui::Modifiers::NONE,
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Trackpad,
                });
            }
            let mut intents = Vec::new();
            let out = ctx.run_ui(
                egui::RawInput {
                    screen_rect,
                    time: Some(time_secs),
                    events,
                    ..Default::default()
                },
                |ui| {
                    render_reader_pane(ui, &vm, local, &mut intents);
                },
            );
            out.drop_without_applying_deltas();
            intents
        };

        // Frame 1: Initial render emits Pass 1 with Down direction & window (0, 5)
        let f1_intents = run_wheel(0.10, None, &mut local);
        let pass1 = f1_intents
            .iter()
            .find_map(|i| match i {
                UiIntent::SyncVisiblePages {
                    visible_range,
                    window_range,
                    hires_ready,
                    ..
                } => Some((*visible_range, *window_range, *hires_ready)),
                _ => None,
            })
            .expect("frame 1 must emit Pass 1 SyncVisiblePages");
        assert_eq!(pass1, ((0, 0), (0, 5), false));
        assert!(!local.reader_hires_dispatched);
        assert_eq!(local.reader_scroll_direction, ScrollDirection::Down);

        // Frame 2 + Frame 3: Micro-scroll down within page 0 before 60ms settle -> must NOT reset Pass 1 timer
        let f2_intents = run_wheel(0.11, Some(-15.0), &mut local);
        assert!(
            !f2_intents
                .iter()
                .any(|i| matches!(i, UiIntent::SyncVisiblePages { .. })),
            "frame 2 must not re-emit Pass 1"
        );
        let f3_intents = run_wheel(0.12, None, &mut local);
        assert!(
            local.reader_last_scroll_y >= 10.0,
            "expected ScrollArea to scroll down within page 0, got {}",
            local.reader_last_scroll_y
        );
        assert!(
            !f3_intents
                .iter()
                .any(|i| matches!(i, UiIntent::SyncVisiblePages { .. })),
            "micro-scroll within same visible pages must NOT re-emit Pass 1: {f3_intents:?}"
        );
        assert!(!local.reader_hires_dispatched);

        // Frame 4: Advance past PASS2_HIRES_SETTLE_MS while scrolling slightly further down -> Pass 2 fires cleanly
        std::thread::sleep(Duration::from_millis(PASS2_HIRES_SETTLE_MS + 10));
        let f4_intents = run_wheel(0.20, Some(-12.0), &mut local);
        let pass2_hires = f4_intents
            .iter()
            .find_map(|i| match i {
                UiIntent::SyncVisiblePages { hires_ready, .. } => Some(*hires_ready),
                _ => None,
            })
            .expect("settled frame must emit Pass 2 HiRes");
        assert!(pass2_hires);
        assert!(local.reader_hires_dispatched);

        // Frame 5: ScrollArea now reflects the extra -12.0 scroll within page 0 -> must NOT reset hires_dispatched
        let prev_scroll = local.reader_last_scroll_y;
        let f5_intents = run_wheel(0.22, None, &mut local);
        assert!(local.reader_last_scroll_y > prev_scroll);
        assert!(local.reader_hires_dispatched);
        assert!(
            !f5_intents
                .iter()
                .any(|i| matches!(i, UiIntent::SyncVisiblePages { .. })),
            "same-page micro-scroll after Pass 2 must NOT reset hires dispatch: {f5_intents:?}"
        );

        // Frame 6 + Frame 7: Tiny 1px upward jitter (< 2.0px threshold) must NOT flip direction or reset hires_dispatched
        let _ = run_wheel(0.25, Some(1.0), &mut local);
        let f7_intents = run_wheel(0.27, None, &mut local);
        assert_eq!(local.reader_scroll_direction, ScrollDirection::Down);
        assert!(local.reader_hires_dispatched);
        assert!(!f7_intents
            .iter()
            .any(|i| matches!(i, UiIntent::SyncVisiblePages { .. })));

        // Frame 8 + Frame 9: Real upward scroll (>= 2.0px) flips direction to Up and updates prefetch signature
        let _ = run_wheel(0.30, Some(15.0), &mut local);
        let f9_intents = run_wheel(0.32, None, &mut local);
        assert_eq!(local.reader_scroll_direction, ScrollDirection::Up);
        assert!(
            f9_intents.iter().any(|i| matches!(
                i,
                UiIntent::SyncVisiblePages {
                    hires_ready: false,
                    ..
                }
            )),
            "direction reversal must trigger updated prefetch plan sync: {f9_intents:?}"
        );
    }

    #[test]
    fn reader_renders_explicit_page_error_instead_of_infinite_loading() {
        fn collect_texts_and_strokes(
            shape: &egui::Shape,
            texts: &mut Vec<(String, egui::Color32)>,
            strokes: &mut Vec<egui::Color32>,
        ) {
            match shape {
                egui::Shape::Text(t) => {
                    let color = t
                        .galley
                        .job
                        .sections
                        .first()
                        .map_or(t.fallback_color, |s| s.format.color);
                    texts.push((t.galley.text().to_owned(), color));
                }
                egui::Shape::Rect(r) => {
                    if r.stroke.width > 0.0 {
                        strokes.push(r.stroke.color);
                    }
                }
                egui::Shape::Vec(v) => {
                    for s in v {
                        collect_texts_and_strokes(s, texts, strokes);
                    }
                }
                _ => {}
            }
        }

        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::empty());

        let mut state = WorkspaceState::new();
        let doc_ev = state
            .apply(Command::RegisterDocument {
                doc_id: None,
                title: "渲染失败提示测试".to_owned(),
                file_path: "/tmp/err_page.pdf".to_owned(),
                relative_path: Some("err_page.pdf".to_owned()),
                format: DocumentFormat::Pdf,
                page_count: 2,
                fingerprint: DocumentFingerprint {
                    file_size: 256,
                    head_tail_blake3: "err_page_hash".to_owned(),
                },
                now_ms: 1,
            })
            .unwrap();
        let doc_id = match &doc_ev[0] {
            DomainEvent::DocumentRegistered(d) => d.id,
            _ => unreachable!(),
        };

        let forest = ForestIndex::rebuild(state.snapshot());
        let links = LinkIndex::rebuild(state.snapshot());
        let empty_region_tex = std::collections::HashMap::new();
        let empty_doc_exists = std::collections::HashMap::new();
        let empty_page_tex = std::collections::HashMap::new();
        let mut page_errors = std::collections::HashMap::new();
        page_errors.insert(0, "PDF 解析超时".to_owned());
        // Short page aspect ratio so both page 0 (errored) and page 1 (loading) are visible
        let page_sizes = [[595.0, 200.0]; 2];
        let vm = UiViewModel {
            snapshot: state.snapshot(),
            forest: &forest,
            link_index: &links,
            active_doc_id: Some(doc_id),
            open_doc_tabs: &[doc_id],
            active_page_idx: 0,
            active_page_size_pt: Some([595.0, 200.0]),
            active_doc_page_sizes_pt: &page_sizes,
            fit_to_width: true,
            zoom: 1.0,
            active_page_texture: None,
            active_page_textures: &empty_page_tex,
            active_page_errors: Some(&page_errors),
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

        let mut local = UiLocalState::new();
        let mut intents = Vec::new();
        let out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    egui::vec2(600.0, 700.0),
                )),
                time: Some(0.1),
                ..Default::default()
            },
            |ui| {
                render_reader_pane(ui, &vm, &mut local, &mut intents);
            },
        );
        let mut texts = Vec::new();
        let mut strokes = Vec::new();
        for clipped in &out.shapes {
            collect_texts_and_strokes(&clipped.shape, &mut texts, &mut strokes);
        }
        out.drop_without_applying_deltas();

        assert!(
            texts
                .iter()
                .any(|(t, c)| t == "第 1 页渲染失败：PDF 解析超时" && *c == theme::STATUS_DANGER),
            "errored page 0 must render explicit Simplified Chinese error in STATUS_DANGER, got: {texts:?}"
        );
        assert!(
            !texts.iter().any(|(t, _)| t == "第 1 页（正在渲染…）"),
            "errored page 0 must not show infinite loading placeholder"
        );
        assert!(
            strokes.contains(&theme::STATUS_DANGER),
            "errored page 0 must render border stroke using theme::STATUS_DANGER"
        );
        assert!(
            texts.iter().any(|(t, c)| t == "第 2 页（正在渲染…）" && *c == theme::PAPER_TEXT_MUTED),
            "non-errored page 1 without texture must still show loading placeholder, got: {texts:?}"
        );
    }
}
