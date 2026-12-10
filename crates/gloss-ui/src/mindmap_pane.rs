//! Center pane: infinite mind map canvas with pan/zoom, Bezier edges, node drag, reparenting, and source jump.

use gloss_core::MindMapNodeId;

use crate::view_model::{
    screen_to_world, truncate_preview, world_to_screen, ActiveNodeDrag, UiIntent, UiLocalState,
    UiViewModel, DEFAULT_PAN_OFFSET,
};

/// World-space card width matching `gloss_graph::LayoutConfig::default().node_width`.
pub const NODE_WIDTH: f32 = 220.0;
/// World-space card height matching `gloss_graph::LayoutConfig::default().node_height`.
pub const NODE_HEIGHT: f32 = 72.0;

fn effective_node_world_pos(
    node_id: MindMapNodeId,
    default_x: f32,
    default_y: f32,
    active_drag: Option<ActiveNodeDrag>,
) -> (f32, f32) {
    match active_drag {
        Some(drag) if drag.node_id == node_id => drag.current_world,
        _ => (default_x, default_y),
    }
}

/// Renders the infinite mind map canvas pane and appends user intents to `intents`.
pub fn render_mindmap_pane(
    ui: &mut egui::Ui,
    vm: &UiViewModel<'_>,
    local: &mut UiLocalState,
    intents: &mut Vec<UiIntent>,
) {
    // Toolbar
    ui.horizontal_wrapped(|ui| {
        ui.heading("Mind Map");
        ui.separator();

        if ui.button("Auto Layout").clicked() {
            intents.push(UiIntent::AutoLayoutMindMap);
        }

        ui.add(
            egui::TextEdit::singleline(&mut local.new_standalone_title)
                .desired_width(140.0)
                .hint_text("Card title..."),
        );

        if ui.button("+ Root Card").clicked() {
            let trimmed = local.new_standalone_title.trim();
            let title = if trimmed.is_empty() {
                "New Root Card".to_owned()
            } else {
                trimmed.to_owned()
            };
            intents.push(UiIntent::CreateStandaloneCard {
                title_or_excerpt: title,
                parent_node_id: None,
            });
            local.new_standalone_title.clear();
        }

        let has_selected_node = vm
            .selected_node_id
            .is_some_and(|id| vm.snapshot.mindmap_nodes.contains_key(&id));
        if ui
            .add_enabled(has_selected_node, egui::Button::new("+ Child Card"))
            .clicked()
        {
            let trimmed = local.new_standalone_title.trim();
            let title = if trimmed.is_empty() {
                "New Child Card".to_owned()
            } else {
                trimmed.to_owned()
            };
            intents.push(UiIntent::CreateStandaloneCard {
                title_or_excerpt: title,
                parent_node_id: vm.selected_node_id,
            });
            local.new_standalone_title.clear();
        }

        if ui.button("Reset View").clicked() {
            local.pan_offset = DEFAULT_PAN_OFFSET;
            local.canvas_zoom = 1.0;
        }

        ui.label(format!("Zoom: {:.0}%", local.canvas_zoom * 100.0));

        if let Some(src_id) = local.reparent_source_node_id {
            ui.separator();
            ui.colored_label(
                egui::Color32::from_rgb(235, 160, 40),
                "Reparent mode: pick target parent",
            );
            if ui.button("Make Root").clicked() {
                intents.push(UiIntent::ReparentMindMapNode {
                    node_id: src_id,
                    new_parent_id: None,
                });
                local.reparent_source_node_id = None;
            }
            if ui.button("Cancel Reparent").clicked() {
                local.reparent_source_node_id = None;
            }
        }
    });

    ui.separator();

    let available_rect = ui.available_rect_before_wrap();
    let canvas_rect = if available_rect.width() > 1.0 && available_rect.height() > 1.0 {
        available_rect
    } else {
        egui::Rect::from_min_size(available_rect.min, egui::vec2(320.0, 240.0))
    };

    // Allocate background interaction first so node cards and buttons stack in front of it.
    let canvas_resp = ui.allocate_rect(canvas_rect, egui::Sense::click_and_drag());

    let mut canvas_ui = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("mindmap_canvas_layer")
            .max_rect(canvas_rect),
    );
    canvas_ui.shrink_clip_rect(canvas_rect);

    let painter = canvas_ui.painter();
    painter.rect_filled(canvas_rect, 2.0, egui::Color32::from_rgb(24, 26, 31));
    painter.rect_stroke(
        canvas_rect,
        2.0,
        egui::Stroke::new(1.0, egui::Color32::from_gray(55)),
        egui::StrokeKind::Inside,
    );

    // Subtle spatial reference grid
    let safe_zoom = if local.canvas_zoom.is_finite() && local.canvas_zoom > 1.0e-4 {
        local.canvas_zoom
    } else {
        1.0
    };
    let grid_step = (40.0 * safe_zoom).max(16.0);
    let offset_x = local.pan_offset.x.rem_euclid(grid_step);
    let offset_y = local.pan_offset.y.rem_euclid(grid_step);
    let grid_stroke = egui::Stroke::new(
        1.0,
        egui::Color32::from_rgba_unmultiplied(255, 255, 255, 10),
    );
    let mut gx = canvas_rect.min.x + offset_x;
    while gx < canvas_rect.max.x {
        painter.vline(gx, canvas_rect.y_range(), grid_stroke);
        gx += grid_step;
    }
    let mut gy = canvas_rect.min.y + offset_y;
    while gy < canvas_rect.max.y {
        painter.hline(canvas_rect.x_range(), gy, grid_stroke);
        gy += grid_step;
    }

    // Zoom around cursor with scroll wheel or pinch
    let pointer_in_canvas = canvas_ui.rect_contains_pointer(canvas_rect);
    if pointer_in_canvas {
        let (scroll_delta, zoom_delta, hover_pos) =
            canvas_ui.input(|i| (i.smooth_scroll_delta, i.zoom_delta(), i.pointer.hover_pos()));
        let zoom_factor = if (zoom_delta - 1.0).abs() > 1.0e-4 {
            Some(zoom_delta)
        } else if scroll_delta.y.abs() > 0.1 {
            Some((1.0 + scroll_delta.y * 0.002).clamp(0.8, 1.25))
        } else {
            None
        };

        if let Some(factor) = zoom_factor {
            let cursor = hover_pos.unwrap_or_else(|| canvas_rect.center());
            let old_zoom = safe_zoom;
            let new_zoom = (old_zoom * factor).clamp(0.25, 3.0);
            let (wx, wy) = screen_to_world(canvas_rect.min, local.pan_offset, old_zoom, cursor);
            local.canvas_zoom = new_zoom;
            local.pan_offset = cursor - canvas_rect.min - egui::vec2(wx, wy) * new_zoom;
        }
    }

    // Pan canvas via background drag or middle/right-mouse drag anywhere in canvas
    let pan_by_middle_or_right = local.active_node_drag.is_none()
        && pointer_in_canvas
        && canvas_ui.input(|i| {
            i.pointer.button_down(egui::PointerButton::Middle)
                || i.pointer.button_down(egui::PointerButton::Secondary)
        });
    if canvas_resp.dragged_by(egui::PointerButton::Primary)
        || canvas_resp.dragged_by(egui::PointerButton::Middle)
        || canvas_resp.dragged_by(egui::PointerButton::Secondary)
    {
        local.pan_offset += canvas_resp.drag_delta();
    } else if pan_by_middle_or_right {
        let delta = canvas_ui.input(|i| i.pointer.delta());
        local.pan_offset += delta;
    }

    let zoom = if local.canvas_zoom.is_finite() && local.canvas_zoom > 1.0e-4 {
        local.canvas_zoom
    } else {
        1.0
    };
    let origin = canvas_rect.min;

    // Paint cubic Bezier edges for visible trees
    let visible_edges = vm.forest.visible_edges(vm.snapshot);
    let edge_stroke = egui::epaint::PathStroke::new(
        (1.8 * zoom).clamp(1.0, 4.0),
        egui::Color32::from_rgb(130, 155, 195),
    );
    for (parent_id, child_id) in visible_edges {
        let (Some(parent), Some(child)) = (
            vm.snapshot.mindmap_nodes.get(&parent_id),
            vm.snapshot.mindmap_nodes.get(&child_id),
        ) else {
            continue;
        };
        let (px, py) =
            effective_node_world_pos(parent.id, parent.x, parent.y, local.active_node_drag);
        let (cx, cy) = effective_node_world_pos(child.id, child.x, child.y, local.active_node_drag);

        let p_start = world_to_screen(
            origin,
            local.pan_offset,
            zoom,
            px + NODE_WIDTH,
            py + NODE_HEIGHT * 0.5,
        );
        let p_end = world_to_screen(origin, local.pan_offset, zoom, cx, cy + NODE_HEIGHT * 0.5);
        let handle_dx = ((p_end.x - p_start.x).abs() * 0.5).max(32.0 * zoom);
        let c1 = egui::pos2(p_start.x + handle_dx, p_start.y);
        let c2 = egui::pos2(p_end.x - handle_dx, p_end.y);

        canvas_ui
            .painter()
            .add(egui::epaint::CubicBezierShape::from_points_stroke(
                [p_start, c1, c2, p_end],
                false,
                egui::Color32::TRANSPARENT,
                edge_stroke.clone(),
            ));
    }

    // Paint and interact with visible nodes
    let visible_ids = vm.forest.visible_node_ids(vm.snapshot);
    if visible_ids.is_empty() {
        canvas_ui.painter().text(
            canvas_rect.center(),
            egui::Align2::CENTER_CENTER,
            "Mind Map is empty.\nExtract an excerpt from a PDF or click \"+ Root Card\".",
            egui::FontId::proportional(14.0),
            egui::Color32::from_gray(150),
        );
    }

    for node_id in visible_ids {
        let Some(node) = vm.snapshot.mindmap_nodes.get(&node_id) else {
            continue;
        };
        let card = vm.snapshot.cards.get(&node.card_id);
        let (wx, wy) = effective_node_world_pos(node.id, node.x, node.y, local.active_node_drag);
        let min_screen = world_to_screen(origin, local.pan_offset, zoom, wx, wy);
        let node_size = egui::vec2(NODE_WIDTH * zoom, NODE_HEIGHT * zoom);
        let node_rect = egui::Rect::from_min_size(min_screen, node_size);

        if !node_rect.intersects(canvas_rect) {
            continue;
        }

        let is_selected = vm.selected_node_id == Some(node.id);
        let is_reparent_src = local.reparent_source_node_id == Some(node.id);
        let is_valid_reparent_target = local
            .reparent_source_node_id
            .is_some_and(|src| src != node.id && !vm.forest.would_create_cycle(src, Some(node.id)));

        let bg_color = if is_selected {
            egui::Color32::from_rgb(48, 62, 88)
        } else {
            egui::Color32::from_rgb(38, 42, 52)
        };
        let border_stroke = if is_reparent_src {
            egui::Stroke::new(2.0, egui::Color32::from_rgb(235, 160, 40))
        } else if is_valid_reparent_target {
            egui::Stroke::new(2.0, egui::Color32::from_rgb(90, 190, 120))
        } else if is_selected {
            egui::Stroke::new(2.0, egui::Color32::from_rgb(100, 175, 250))
        } else {
            egui::Stroke::new(1.0, egui::Color32::from_gray(95))
        };

        canvas_ui.painter().rect(
            node_rect,
            6.0 * zoom,
            bg_color,
            border_stroke,
            egui::StrokeKind::Inside,
        );

        let node_resp = canvas_ui.interact(
            node_rect,
            canvas_ui.make_persistent_id(("mm_node_body", node.id)),
            egui::Sense::click_and_drag(),
        );

        // Node drag handling (live optimistic updates + commit on release)
        if node_resp.drag_started_by(egui::PointerButton::Primary) {
            local.active_node_drag = Some(ActiveNodeDrag {
                node_id: node.id,
                start_world: (node.x, node.y),
                current_world: (node.x, node.y),
            });
            intents.push(UiIntent::SelectMindMapNode(node.id));
        }
        if node_resp.dragged_by(egui::PointerButton::Primary) {
            if let Some(drag) = local.active_node_drag.as_mut() {
                if drag.node_id == node.id {
                    if let Some(total_delta) = node_resp.total_drag_delta() {
                        drag.current_world = (
                            drag.start_world.0 + total_delta.x / zoom,
                            drag.start_world.1 + total_delta.y / zoom,
                        );
                    } else {
                        let delta = node_resp.drag_delta();
                        drag.current_world.0 += delta.x / zoom;
                        drag.current_world.1 += delta.y / zoom;
                    }
                    intents.push(UiIntent::MoveMindMapNodeLive {
                        node_id: node.id,
                        x: drag.current_world.0,
                        y: drag.current_world.1,
                    });
                }
            }
        }
        if node_resp.drag_stopped_by(egui::PointerButton::Primary) {
            if let Some(drag) = local.active_node_drag {
                if drag.node_id == node.id {
                    local.active_node_drag = None;
                    intents.push(UiIntent::CommitMindMapNodeMove {
                        node_id: drag.node_id,
                        from_x: drag.start_world.0,
                        from_y: drag.start_world.1,
                        to_x: drag.current_world.0,
                        to_y: drag.current_world.1,
                    });
                }
            }
        }

        if node_resp.double_clicked() {
            intents.push(UiIntent::JumpToCardSource {
                card_id: node.card_id,
            });
        } else if node_resp.clicked() {
            if let Some(src_id) = local.reparent_source_node_id {
                if is_valid_reparent_target {
                    intents.push(UiIntent::ReparentMindMapNode {
                        node_id: src_id,
                        new_parent_id: Some(node.id),
                    });
                    local.reparent_source_node_id = None;
                } else if src_id == node.id {
                    local.reparent_source_node_id = None;
                }
            } else {
                intents.push(UiIntent::SelectMindMapNode(node.id));
            }
        }

        // Render card text + inline action buttons inside node rect (layered on top of body interact)
        let inner_rect = node_rect.shrink(6.0 * zoom);
        if inner_rect.width() > 16.0 && inner_rect.height() > 12.0 {
            let mut node_ui = canvas_ui.new_child(
                egui::UiBuilder::new()
                    .id_salt(("mm_node_ui", node.id))
                    .max_rect(inner_rect)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            node_ui.shrink_clip_rect(inner_rect.intersect(canvas_rect));

            let title = card.map_or_else(
                || "(Missing card)".to_owned(),
                |c| {
                    let t = truncate_preview(&c.excerpt_text, 22);
                    if t.is_empty() {
                        "(Untitled)".to_owned()
                    } else {
                        t
                    }
                },
            );
            let has_note = card.is_some_and(|c| !c.note_markdown.trim().is_empty());
            let has_source = card.is_some_and(|c| c.anchor_id.is_some());
            let has_children = !vm.forest.children(node.id).is_empty();

            node_ui.horizontal(|ui| {
                if has_children {
                    let toggle_lbl = if node.collapsed { "[+]" } else { "[-]" };
                    if ui.small_button(toggle_lbl).clicked() {
                        intents.push(UiIntent::ToggleMindMapNodeCollapse { node_id: node.id });
                    }
                }
                let display_title = if has_note {
                    format!("{title} [N]")
                } else {
                    title
                };
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(display_title)
                            .color(egui::Color32::from_rgb(235, 238, 245))
                            .size((12.0 * zoom).clamp(9.0, 16.0)),
                    )
                    .truncate()
                    .selectable(false),
                );
            });

            if zoom >= 0.6 {
                node_ui.horizontal(|ui| {
                    if ui
                        .add_enabled(has_source, egui::Button::new("Source").small())
                        .on_hover_text("Jump to source PDF page & anchor")
                        .clicked()
                    {
                        intents.push(UiIntent::JumpToCardSource {
                            card_id: node.card_id,
                        });
                    }

                    if let Some(src_id) = local.reparent_source_node_id {
                        if src_id == node.id {
                            if ui.small_button("Cancel").clicked() {
                                local.reparent_source_node_id = None;
                            }
                        } else if is_valid_reparent_target {
                            if ui.small_button("Set Parent").clicked() {
                                intents.push(UiIntent::ReparentMindMapNode {
                                    node_id: src_id,
                                    new_parent_id: Some(node.id),
                                });
                                local.reparent_source_node_id = None;
                            }
                        } else {
                            ui.add_enabled(false, egui::Button::new("Cycle").small());
                        }
                    } else if ui
                        .small_button("Reparent")
                        .on_hover_text("Pick a new parent node")
                        .clicked()
                    {
                        local.reparent_source_node_id = Some(node.id);
                    }

                    if ui
                        .small_button("Unlink Map")
                        .on_hover_text(
                            "Remove node from mind map (preserves Card & Anchor; Shift+Click drops subtree)",
                        )
                        .clicked()
                    {
                        let reparent_children = !ui.input(|i| i.modifiers.shift);
                        intents.push(UiIntent::RemoveMindMapNode {
                            node_id: node.id,
                            reparent_children,
                        });
                    }
                });
            }
        }
    }

    // Clear stale drag if mouse button is released outside window
    if local.active_node_drag.is_some() && !canvas_ui.input(|i| i.pointer.primary_down()) {
        if let Some(drag) = local.active_node_drag.take() {
            intents.push(UiIntent::CommitMindMapNodeMove {
                node_id: drag.node_id,
                from_x: drag.start_world.0,
                from_y: drag.start_world.1,
                to_x: drag.current_world.0,
                to_y: drag.current_world.1,
            });
        }
    }
}
