//! Left pane: PDF document selector, page navigation, zoom, annotation overlays, and selection capture.

use gloss_core::{Anchor, AnchorId, AnchorPayload, AnnotationColor, AnnotationStyle, NormQuad};

use crate::view_model::{
    norm_rect_to_screen, screen_rect_to_norm, truncate_preview, ReaderToolMode, UiIntent,
    UiLocalState, UiViewModel,
};

const MIN_DRAG_PIXELS: f32 = 4.0;
const FALLBACK_PAGE_WIDTH: f32 = 520.0;
const FALLBACK_PAGE_HEIGHT: f32 = 680.0;

fn annotation_rgb(color: AnnotationColor) -> (u8, u8, u8) {
    match color {
        AnnotationColor::Yellow => (250, 215, 65),
        AnnotationColor::Green => (100, 210, 120),
        AnnotationColor::Blue => (95, 175, 245),
        AnnotationColor::Pink => (245, 125, 175),
        AnnotationColor::Purple => (180, 130, 245),
    }
}

fn annotation_fill_color(color: AnnotationColor) -> egui::Color32 {
    let (r, g, b) = annotation_rgb(color);
    egui::Color32::from_rgba_unmultiplied(r, g, b, 92)
}

fn annotation_stroke_color(color: AnnotationColor) -> egui::Color32 {
    let (r, g, b) = annotation_rgb(color);
    egui::Color32::from_rgb(r, g, b)
}

fn color_label(color: AnnotationColor) -> &'static str {
    match color {
        AnnotationColor::Yellow => "Yellow",
        AnnotationColor::Green => "Green",
        AnnotationColor::Blue => "Blue",
        AnnotationColor::Pink => "Pink",
        AnnotationColor::Purple => "Purple",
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
                    .expand(3.0)
                    .contains(pointer_pos)
            }),
            AnchorPayload::Region { norm_rect, .. } => norm_rect_to_screen(canvas_rect, *norm_rect)
                .expand(3.0)
                .contains(pointer_pos),
        };
        if hit {
            return Some(anchor.id);
        }
    }
    None
}

fn draw_anchor_overlay(
    painter: &egui::Painter,
    canvas_rect: egui::Rect,
    anchor: &Anchor,
    is_focused: bool,
) {
    match &anchor.payload {
        AnchorPayload::Text {
            quad_points, style, ..
        } => {
            for quad in quad_points {
                let rect = norm_rect_to_screen(canvas_rect, NormQuad::bounding_rect(quad));
                match style {
                    AnnotationStyle::Highlight { color } => {
                        painter.rect_filled(rect, 1.0, annotation_fill_color(*color));
                    }
                    AnnotationStyle::Underline { color } => {
                        let stroke = egui::Stroke::new(2.0, annotation_stroke_color(*color));
                        painter.hline(rect.x_range(), rect.bottom(), stroke);
                    }
                }
            }
        }
        AnchorPayload::Region { norm_rect, .. } => {
            let rect = norm_rect_to_screen(canvas_rect, *norm_rect);
            painter.rect_filled(
                rect,
                1.0,
                egui::Color32::from_rgba_unmultiplied(60, 140, 230, 32),
            );
            let border_pts = [
                rect.left_top(),
                rect.right_top(),
                rect.right_bottom(),
                rect.left_bottom(),
                rect.left_top(),
            ];
            painter.extend(egui::Shape::dashed_line(
                &border_pts,
                egui::Stroke::new(1.5, egui::Color32::from_rgb(45, 125, 220)),
                6.0,
                4.0,
            ));
        }
    }

    if is_focused {
        if let Some(focus_norm) = anchor.focus_rect() {
            let focus_rect = norm_rect_to_screen(canvas_rect, focus_norm).expand(3.0);
            painter.rect_stroke(
                focus_rect,
                2.0,
                egui::Stroke::new(2.5, egui::Color32::from_rgb(235, 95, 30)),
                egui::StrokeKind::Outside,
            );
        }
    }
}

/// Renders the PDF reader pane and appends user intents to `intents`.
pub fn render_reader_pane(
    ui: &mut egui::Ui,
    vm: &UiViewModel<'_>,
    local: &mut UiLocalState,
    intents: &mut Vec<UiIntent>,
) {
    let active_doc = vm
        .active_doc_id
        .and_then(|id| vm.snapshot.documents.get(&id));

    ui.heading("Reader");

    // Document selector + Relocate button
    ui.horizontal_wrapped(|ui| {
        let selected_label = active_doc.map_or_else(
            || "Select document...".to_owned(),
            |doc| truncate_preview(&doc.title, 26),
        );
        egui::ComboBox::from_id_salt("reader_doc_selector")
            .selected_text(selected_label)
            .width(180.0)
            .show_ui(ui, |ui| {
                for doc in vm.snapshot.documents.values() {
                    let selected = vm.active_doc_id == Some(doc.id);
                    if ui
                        .selectable_label(selected, truncate_preview(&doc.title, 36))
                        .clicked()
                        && !selected
                    {
                        intents.push(UiIntent::SelectDocument(doc.id));
                    }
                }
            });

        if let Some(doc) = active_doc {
            if ui
                .button("Relocate")
                .on_hover_text(format!("Relocate PDF path (current: {})", doc.file_path))
                .clicked()
            {
                intents.push(UiIntent::RequestRelocateDocumentDialog { doc_id: doc.id });
            }
        }
    });

    if let Some(doc) = active_doc {
        ui.small(truncate_preview(&doc.file_path, 48));
    }

    // Page navigation & Zoom controls
    ui.horizontal_wrapped(|ui| {
        let page_count = active_doc.map_or(0, |d| d.page_count);
        let can_prev = active_doc.is_some() && vm.active_page_idx > 0;
        let can_next = active_doc.is_some() && vm.active_page_idx + 1 < page_count;

        if ui
            .add_enabled(can_prev, egui::Button::new("Prev"))
            .clicked()
        {
            intents.push(UiIntent::SetPage(vm.active_page_idx.saturating_sub(1)));
        }

        if let Some(_doc) = active_doc {
            let shown_total = page_count.max(1);
            let shown_page = (vm.active_page_idx + 1).min(shown_total);
            ui.label(format!("{shown_page} / {shown_total}"));
        } else {
            ui.label("0 / 0");
        }

        if ui
            .add_enabled(can_next, egui::Button::new("Next"))
            .clicked()
        {
            intents.push(UiIntent::SetPage(vm.active_page_idx + 1));
        }

        ui.separator();

        let zoom_pct = (vm.zoom * 100.0).round() as i32;
        if ui
            .add_enabled(active_doc.is_some(), egui::Button::new("-"))
            .clicked()
        {
            intents.push(UiIntent::SetZoom((vm.zoom - 0.25).clamp(0.25, 4.0)));
        }
        if ui
            .add_enabled(
                active_doc.is_some(),
                egui::Button::new(format!("{zoom_pct}%")),
            )
            .on_hover_text("Reset zoom to 100%")
            .clicked()
        {
            intents.push(UiIntent::SetZoom(1.0));
        }
        if ui
            .add_enabled(active_doc.is_some(), egui::Button::new("+"))
            .clicked()
        {
            intents.push(UiIntent::SetZoom((vm.zoom + 0.25).clamp(0.25, 4.0)));
        }
    });

    // Tool mode selector
    ui.horizontal_wrapped(|ui| {
        ui.selectable_value(
            &mut local.tool_mode,
            ReaderToolMode::SelectHighlight,
            "Highlight",
        );
        ui.selectable_value(
            &mut local.tool_mode,
            ReaderToolMode::SelectUnderline,
            "Underline",
        );
        ui.selectable_value(
            &mut local.tool_mode,
            ReaderToolMode::RegionCrop,
            "Region Crop",
        );
        ui.selectable_value(&mut local.tool_mode, ReaderToolMode::PanInspect, "Inspect");
    });

    // Annotation color selector + Add to Mind Map toggle
    ui.horizontal_wrapped(|ui| {
        ui.label("Color:");
        for color in [
            AnnotationColor::Yellow,
            AnnotationColor::Green,
            AnnotationColor::Blue,
            AnnotationColor::Pink,
            AnnotationColor::Purple,
        ] {
            let selected = local.annotation_color == color;
            let text = egui::RichText::new(color_label(color)).color(if selected {
                egui::Color32::BLACK
            } else {
                annotation_stroke_color(color)
            });
            let button = egui::Button::new(text).fill(if selected {
                annotation_stroke_color(color)
            } else {
                egui::Color32::TRANSPARENT
            });
            if ui.add(button).clicked() {
                local.annotation_color = color;
            }
        }
    });

    ui.checkbox(&mut local.auto_add_to_mindmap, "Add to Mind Map");

    if local.tool_mode == ReaderToolMode::RegionCrop {
        ui.horizontal(|ui| {
            ui.label("Caption:");
            ui.add(
                egui::TextEdit::singleline(&mut local.region_caption_draft)
                    .desired_width(f32::INFINITY)
                    .hint_text("Optional region caption"),
            );
        });
    }

    ui.separator();

    // Scrollable PDF page frame
    egui::ScrollArea::both()
        .id_salt("reader_page_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let Some(doc) = active_doc else {
                ui.vertical_centered(|ui| {
                    ui.add_space(32.0);
                    ui.label("No PDF document open.");
                    ui.small("Click \"Open PDF\" in the top bar to load a document.");
                });
                return;
            };

            let safe_zoom = if vm.zoom.is_finite() && vm.zoom > 0.05 {
                vm.zoom.clamp(0.25, 4.0)
            } else {
                1.0
            };
            let canvas_size = match vm.active_page_texture {
                Some(tex) => egui::vec2(tex.size_px[0].max(1) as f32, tex.size_px[1].max(1) as f32),
                None => egui::vec2(
                    FALLBACK_PAGE_WIDTH * safe_zoom,
                    FALLBACK_PAGE_HEIGHT * safe_zoom,
                ),
            };

            let (canvas_rect, response) =
                ui.allocate_exact_size(canvas_size, egui::Sense::click_and_drag());
            let painter = ui.painter_at(canvas_rect);

            painter.rect_filled(canvas_rect, 2.0, egui::Color32::WHITE);
            if let Some(page_tex) = vm.active_page_texture {
                painter.image(
                    page_tex.texture_id,
                    canvas_rect,
                    egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                    egui::Color32::WHITE,
                );
            } else {
                painter.rect_stroke(
                    canvas_rect,
                    2.0,
                    egui::Stroke::new(1.0, egui::Color32::from_gray(180)),
                    egui::StrokeKind::Inside,
                );
                painter.text(
                    canvas_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    format!("Page {} (rendering...)", vm.active_page_idx + 1),
                    egui::FontId::proportional(14.0),
                    egui::Color32::from_gray(110),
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
                    &painter,
                    canvas_rect,
                    anchor,
                    vm.focused_anchor_id == Some(anchor.id),
                );
            }

            // Selection drag handling for excerpt/crop modes
            let drag_mode_active = matches!(
                local.tool_mode,
                ReaderToolMode::SelectHighlight
                    | ReaderToolMode::SelectUnderline
                    | ReaderToolMode::RegionCrop
            );

            if drag_mode_active {
                if response.drag_started_by(egui::PointerButton::Primary) {
                    local.reader_drag_start = ui
                        .ctx()
                        .input(|i| i.pointer.press_origin())
                        .or_else(|| response.interact_pointer_pos());
                    local.reader_drag_current =
                        response.interact_pointer_pos().or(local.reader_drag_start);
                }

                if response.dragged_by(egui::PointerButton::Primary) {
                    if let Some(pos) = response
                        .interact_pointer_pos()
                        .or_else(|| ui.ctx().pointer_latest_pos())
                    {
                        local.reader_drag_current = Some(pos);
                    }
                    if let (Some(start), Some(curr)) =
                        (local.reader_drag_start, local.reader_drag_current)
                    {
                        let sel_rect = egui::Rect::from_two_pos(start, curr).intersect(canvas_rect);
                        let stroke_color = match local.tool_mode {
                            ReaderToolMode::RegionCrop => egui::Color32::from_rgb(45, 125, 220),
                            _ => annotation_stroke_color(local.annotation_color),
                        };
                        painter.rect(
                            sel_rect,
                            1.0,
                            stroke_color.gamma_multiply(0.25),
                            egui::Stroke::new(1.5, stroke_color),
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
                        .or_else(|| ui.ctx().pointer_latest_pos());

                    if let (Some(start), Some(end)) = (start_opt, end_opt) {
                        let drag_span = (end - start).abs();
                        if drag_span.x >= MIN_DRAG_PIXELS || drag_span.y >= MIN_DRAG_PIXELS {
                            if let Some(norm_rect) = screen_rect_to_norm(canvas_rect, start, end) {
                                match local.tool_mode {
                                    ReaderToolMode::SelectHighlight => {
                                        intents.push(UiIntent::ExtractTextExcerpt {
                                            doc_id: doc.id,
                                            page_idx: vm.active_page_idx,
                                            selection_rect: norm_rect,
                                            style: AnnotationStyle::Highlight {
                                                color: local.annotation_color,
                                            },
                                            add_to_mindmap: local.auto_add_to_mindmap,
                                        });
                                    }
                                    ReaderToolMode::SelectUnderline => {
                                        intents.push(UiIntent::ExtractTextExcerpt {
                                            doc_id: doc.id,
                                            page_idx: vm.active_page_idx,
                                            selection_rect: norm_rect,
                                            style: AnnotationStyle::Underline {
                                                color: local.annotation_color,
                                            },
                                            add_to_mindmap: local.auto_add_to_mindmap,
                                        });
                                    }
                                    ReaderToolMode::RegionCrop => {
                                        let caption = local.region_caption_draft.trim().to_owned();
                                        intents.push(UiIntent::CropRegionExcerpt {
                                            doc_id: doc.id,
                                            page_idx: vm.active_page_idx,
                                            norm_rect,
                                            caption,
                                            add_to_mindmap: local.auto_add_to_mindmap,
                                        });
                                        local.region_caption_draft.clear();
                                    }
                                    ReaderToolMode::PanInspect => {}
                                }
                            }
                        }
                    }
                } else if !response.dragged()
                    && !ui.ctx().input(|i| i.pointer.primary_down())
                    && local.reader_drag_start.is_some()
                {
                    local.reader_drag_start = None;
                    local.reader_drag_current = None;
                }
            } else {
                local.reader_drag_start = None;
                local.reader_drag_current = None;
            }

            // Clicking an existing anchor emits SelectAnchor
            if response.clicked() {
                if let Some(click_pos) = response.interact_pointer_pos() {
                    if let Some(anchor_id) = hit_test_anchor(&page_anchors, canvas_rect, click_pos)
                    {
                        intents.push(UiIntent::SelectAnchor(anchor_id));
                    }
                }
            }
        });
}
