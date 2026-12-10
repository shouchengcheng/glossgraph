//! Center pane: infinite mind map canvas with Space+drag pan, floating node micro-pill, and Chinese UX.

use gloss_core::MindMapNodeId;

use crate::theme;
use crate::view_model::{
    screen_to_world, truncate_preview, world_to_screen, ActiveNodeDrag, UiIntent, UiLocalState,
    UiViewModel,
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

fn render_reparent_banner(
    ctx: &egui::Context,
    canvas_rect: egui::Rect,
    src_id: MindMapNodeId,
    local: &mut UiLocalState,
    intents: &mut Vec<UiIntent>,
) {
    let top_pos = egui::pos2(canvas_rect.center().x, canvas_rect.min.y + theme::SPACE_MD);
    egui::Area::new(egui::Id::unique("mindmap_reparent_banner"))
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::CENTER_TOP)
        .fixed_pos(top_pos)
        .constrain_to(canvas_rect.shrink(theme::SPACE_SM))
        .show(ctx, |ui| {
            theme::floating_pill_frame().show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.colored_label(theme::STATUS_WARNING, "重挂模式：点击目标节点设为父级");
                    if ui.button("设为根节点").clicked() {
                        intents.push(UiIntent::ReparentMindMapNode {
                            node_id: src_id,
                            new_parent_id: None,
                        });
                        local.reparent_source_node_id = None;
                    }
                    if ui.button("取消 (Esc)").clicked() {
                        local.reparent_source_node_id = None;
                    }
                });
            });
        });
}

struct NodePillTarget {
    node_id: MindMapNodeId,
    card_id: gloss_core::CardId,
    has_source: bool,
    rect: egui::Rect,
}

fn render_node_micro_pill(
    ctx: &egui::Context,
    canvas_rect: egui::Rect,
    target: NodePillTarget,
    vm: &UiViewModel<'_>,
    local: &mut UiLocalState,
    intents: &mut Vec<UiIntent>,
) {
    let NodePillTarget {
        node_id,
        card_id,
        has_source,
        rect: node_rect,
    } = target;
    let pill_pos = egui::pos2(node_rect.center().x, node_rect.min.y - theme::SPACE_SM);
    let is_valid_reparent_target = local
        .reparent_source_node_id
        .is_some_and(|src| src != node_id && !vm.forest.would_create_cycle(src, Some(node_id)));

    egui::Area::new(egui::Id::unique("mindmap_node_micro_pill"))
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::CENTER_BOTTOM)
        .fixed_pos(pill_pos)
        .constrain_to(canvas_rect.shrink(theme::SPACE_SM))
        .show(ctx, |ui| {
            theme::floating_pill_frame().show(ui, |ui| {
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(has_source, egui::Button::new("回溯 (G)").small())
                        .on_hover_text("回溯原文页帧并高亮锚点")
                        .clicked()
                    {
                        intents.push(UiIntent::JumpToCardSource { card_id });
                    }

                    if ui
                        .small_button("详情")
                        .on_hover_text("打开卡片检查器 (Ctrl+I)")
                        .clicked()
                    {
                        intents.push(UiIntent::SelectMindMapNode(node_id));
                        intents.push(UiIntent::SelectCard(card_id));
                        local.inspector_open = true;
                    }

                    if let Some(src_id) = local.reparent_source_node_id {
                        if src_id == node_id {
                            if ui.small_button("取消").clicked() {
                                local.reparent_source_node_id = None;
                            }
                        } else if is_valid_reparent_target {
                            if ui.small_button("设为父级").clicked() {
                                intents.push(UiIntent::ReparentMindMapNode {
                                    node_id: src_id,
                                    new_parent_id: Some(node_id),
                                });
                                local.reparent_source_node_id = None;
                            }
                        } else {
                            ui.add_enabled(false, egui::Button::new("不可成环").small());
                        }
                    } else if ui
                        .small_button("重挂")
                        .on_hover_text("选择新的父节点")
                        .clicked()
                    {
                        local.reparent_source_node_id = Some(node_id);
                    }

                    if ui
                        .small_button("移出")
                        .on_hover_text("从脑图移除节点（保留卡片与原文锚点；按住 Shift 移出子树）")
                        .clicked()
                    {
                        let reparent_children = !ui.input(|i| i.modifiers.shift);
                        intents.push(UiIntent::RemoveMindMapNode {
                            node_id,
                            reparent_children,
                        });
                    }
                });
            });
        });
}

fn render_canvas_bottom_pill(
    ctx: &egui::Context,
    canvas_rect: egui::Rect,
    vm: &UiViewModel<'_>,
    local: &mut UiLocalState,
    intents: &mut Vec<UiIntent>,
) {
    let pill_pos = egui::pos2(
        canvas_rect.max.x - theme::SPACE_LG,
        canvas_rect.max.y - theme::SPACE_LG,
    );
    egui::Area::new(egui::Id::unique("mindmap_bottom_pill"))
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::RIGHT_BOTTOM)
        .fixed_pos(pill_pos)
        .constrain_to(canvas_rect.shrink(theme::SPACE_SM))
        .show(ctx, |ui| {
            theme::floating_pill_frame().show(ui, |ui| {
                ui.horizontal(|ui| {
                    let parent_node_id = vm
                        .selected_node_id
                        .filter(|id| vm.snapshot.mindmap_nodes.contains_key(id));
                    if ui
                        .button("+ 节点")
                        .on_hover_text("新建节点（选中节点时新建子节点，否则新建根节点）")
                        .clicked()
                    {
                        let title = if parent_node_id.is_some() {
                            "新子节点".to_owned()
                        } else {
                            "新根节点".to_owned()
                        };
                        intents.push(UiIntent::CreateStandaloneCard {
                            title_or_excerpt: title,
                            parent_node_id,
                        });
                    }

                    if ui
                        .button("排版")
                        .on_hover_text("自动排版脑图森林")
                        .clicked()
                    {
                        intents.push(UiIntent::AutoLayoutMindMap);
                    }

                    if ui
                        .button("重置")
                        .on_hover_text("重置画布视图与缩放 (Ctrl+0)")
                        .clicked()
                    {
                        local.reset_view();
                    }

                    ui.label(
                        egui::RichText::new(format!("{:.0}%", local.canvas_zoom * 100.0))
                            .size(theme::FONT_BODY)
                            .color(theme::TEXT_SECONDARY),
                    );
                });
            });
        });
}

/// Renders the infinite mind map canvas pane and appends user intents to `intents`.
pub fn render_mindmap_pane(
    ui: &mut egui::Ui,
    vm: &UiViewModel<'_>,
    local: &mut UiLocalState,
    intents: &mut Vec<UiIntent>,
) {
    let available_rect = ui.available_rect_before_wrap();
    let canvas_rect = if available_rect.width() > 1.0 && available_rect.height() > 1.0 {
        available_rect
    } else {
        egui::Rect::from_min_size(available_rect.min, egui::vec2(320.0, 240.0))
    };

    // Allocate background interaction first so node cards stack in front of it.
    let canvas_resp = ui.allocate_rect(canvas_rect, egui::Sense::click_and_drag());

    let mut canvas_ui = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("mindmap_canvas_layer")
            .max_rect(canvas_rect),
    );
    canvas_ui.shrink_clip_rect(canvas_rect);

    let ctx = canvas_ui.ctx().clone();
    let painter = canvas_ui.painter();
    painter.rect_filled(canvas_rect, 0.0, theme::SURFACE_CANVAS);

    let safe_zoom = if local.canvas_zoom.is_finite() && local.canvas_zoom > 1.0e-4 {
        local.canvas_zoom
    } else {
        1.0
    };

    // Subtle 8pt-aligned spatial reference grid
    let grid_step = (theme::SPACE_2XL * safe_zoom).max(theme::SPACE_LG);
    let offset_x = local.pan_offset.x.rem_euclid(grid_step);
    let offset_y = local.pan_offset.y.rem_euclid(grid_step);
    let grid_stroke = egui::Stroke::new(1.0, theme::GRID_HAIRLINE);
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

    let pointer_in_canvas = canvas_ui.rect_contains_pointer(canvas_rect);
    let space_held = !ctx.egui_wants_keyboard_input()
        && !local.command_palette_open
        && ctx.input(|i| i.key_down(egui::Key::Space));

    if space_held && pointer_in_canvas {
        let primary_down = ctx.input(|i| i.pointer.primary_down());
        ctx.set_cursor_icon(if primary_down {
            egui::CursorIcon::Grabbing
        } else {
            egui::CursorIcon::Grab
        });
    }

    // Zoom around cursor with Cmd/Ctrl + scroll or pinch; plain scroll pans smoothly
    if pointer_in_canvas {
        let (scroll_delta, zoom_delta, cmd_held, hover_pos) = canvas_ui.input(|i| {
            (
                i.smooth_scroll_delta,
                i.zoom_delta(),
                i.modifiers.command,
                i.pointer.hover_pos(),
            )
        });
        let zoom_factor = if (zoom_delta - 1.0).abs() > 1.0e-4 {
            Some(zoom_delta)
        } else if cmd_held && scroll_delta.y.abs() > 0.1 {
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
        } else if !cmd_held && scroll_delta.length_sq() > 0.01 {
            local.pan_offset += scroll_delta;
        }
    }

    // Pan canvas via Space+Left drag, background drag, or middle/right drag anywhere in canvas
    let pan_by_space = space_held
        && pointer_in_canvas
        && local.active_node_drag.is_none()
        && ctx.input(|i| i.pointer.primary_down());
    let pan_by_middle_or_right = local.active_node_drag.is_none()
        && pointer_in_canvas
        && canvas_ui.input(|i| {
            i.pointer.button_down(egui::PointerButton::Middle)
                || i.pointer.button_down(egui::PointerButton::Secondary)
        });

    if pan_by_space || pan_by_middle_or_right {
        local.pan_offset += canvas_ui.input(|i| i.pointer.delta());
    } else if canvas_resp.dragged_by(egui::PointerButton::Primary)
        || canvas_resp.dragged_by(egui::PointerButton::Middle)
        || canvas_resp.dragged_by(egui::PointerButton::Secondary)
    {
        local.pan_offset += canvas_resp.drag_delta();
    }

    let zoom = if local.canvas_zoom.is_finite() && local.canvas_zoom > 1.0e-4 {
        local.canvas_zoom
    } else {
        1.0
    };
    let origin = canvas_rect.min;

    // Paint cubic Bezier edges for visible trees
    let visible_edges = vm.forest.visible_edges(vm.snapshot);
    let edge_stroke =
        egui::epaint::PathStroke::new((2.0 * zoom).clamp(1.0, 4.0), theme::EDGE_STROKE);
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
        let handle_dx = ((p_end.x - p_start.x).abs() * 0.5).max(theme::SPACE_2XL * zoom);
        let c1 = egui::pos2(p_start.x + handle_dx, p_start.y);
        let c2 = egui::pos2(p_end.x - handle_dx, p_end.y);

        canvas_ui
            .painter()
            .add(egui::epaint::CubicBezierShape::from_points_stroke(
                [p_start, c1, c2, p_end],
                false,
                theme::TRANSPARENT,
                edge_stroke.clone(),
            ));
    }

    // Empty state
    let visible_ids = vm.forest.visible_node_ids(vm.snapshot);
    if visible_ids.is_empty() {
        canvas_ui.painter().text(
            canvas_rect.center(),
            egui::Align2::CENTER_CENTER,
            "脑图画布为空\n在左侧文档框选摘录，或按 Enter 新建根节点",
            egui::FontId::proportional(theme::FONT_SUBHEAD),
            theme::TEXT_SECONDARY,
        );
    }

    let mut frame_hovered_node: Option<MindMapNodeId> = None;
    let mut visible_node_rects: Vec<(MindMapNodeId, gloss_core::CardId, bool, egui::Rect)> =
        Vec::new();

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

        let node_resp = canvas_ui.interact(
            node_rect,
            canvas_ui.make_persistent_id(("mm_node_body", node.id)),
            if space_held {
                egui::Sense::hover()
            } else {
                egui::Sense::click_and_drag()
            },
        );

        if node_resp.hovered() && local.active_node_drag.is_none() && !space_held {
            frame_hovered_node = Some(node.id);
        }

        let bg_color = if is_selected || node_resp.hovered() {
            theme::SURFACE_HOVER
        } else {
            theme::SURFACE_ELEVATED
        };
        let border_stroke = if is_reparent_src {
            egui::Stroke::new(2.0, theme::STATUS_WARNING)
        } else if is_valid_reparent_target {
            egui::Stroke::new(2.0, theme::STATUS_SUCCESS)
        } else if is_selected {
            egui::Stroke::new(2.0, theme::ACCENT)
        } else {
            egui::Stroke::new(1.0, theme::BORDER_SUBTLE)
        };

        canvas_ui.painter().rect(
            node_rect,
            theme::radius_md_f32() * zoom,
            bg_color,
            border_stroke,
            egui::StrokeKind::Inside,
        );

        if !space_held {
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
        }

        // Minimal node card contents: collapse chevron (only if has children), title, note dot, link badge
        let has_source = card.is_some_and(|c| c.anchor_id.is_some());
        let has_children = !vm.forest.children(node.id).is_empty();
        let has_note = card.is_some_and(|c| !c.note_markdown.trim().is_empty());
        let link_count =
            vm.link_index.out_degree(node.card_id) + vm.link_index.in_degree(node.card_id);
        let source_page = card
            .and_then(|c| c.anchor_id)
            .and_then(|aid| vm.snapshot.anchors.get(&aid))
            .map(|a| a.page_idx + 1);

        let inner_rect = node_rect.shrink(theme::SPACE_SM * zoom);
        if inner_rect.width() > theme::SPACE_LG && inner_rect.height() > theme::SPACE_MD {
            let mut node_ui = canvas_ui.new_child(
                egui::UiBuilder::new()
                    .id_salt(("mm_node_ui", node.id))
                    .max_rect(inner_rect)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            node_ui.shrink_clip_rect(inner_rect.intersect(canvas_rect));

            let title = card.map_or_else(
                || "(卡片缺失)".to_owned(),
                |c| {
                    let t = truncate_preview(&c.excerpt_text, 22);
                    if t.is_empty() {
                        "未命名卡片".to_owned()
                    } else {
                        t
                    }
                },
            );

            node_ui.horizontal(|ui| {
                if has_children {
                    let toggle_lbl = if node.collapsed { "▸" } else { "▾" };
                    if ui.small_button(toggle_lbl).clicked() {
                        intents.push(UiIntent::ToggleMindMapNodeCollapse { node_id: node.id });
                    }
                }
                ui.add(
                    egui::Label::new(egui::RichText::new(title).color(theme::TEXT_PRIMARY).size(
                        (theme::FONT_BODY * zoom).clamp(theme::FONT_CAPTION, theme::FONT_TITLE),
                    ))
                    .truncate()
                    .selectable(false),
                );
            });

            if zoom >= 0.65 {
                node_ui.horizontal(|ui| {
                    if let Some(page_num) = source_page {
                        ui.label(
                            egui::RichText::new(format!("第{page_num}页"))
                                .size((theme::FONT_CAPTION * zoom).clamp(9.0, theme::FONT_BODY))
                                .color(theme::TEXT_TERTIARY),
                        );
                    }
                    if has_note {
                        ui.label(
                            egui::RichText::new("• 批注")
                                .size((theme::FONT_CAPTION * zoom).clamp(9.0, theme::FONT_BODY))
                                .color(theme::ACCENT),
                        );
                    }
                    if link_count > 0 {
                        ui.label(
                            egui::RichText::new(format!("⇄{link_count}"))
                                .size((theme::FONT_CAPTION * zoom).clamp(9.0, theme::FONT_BODY))
                                .color(theme::TEXT_SECONDARY),
                        );
                    }
                });
            }
        }

        visible_node_rects.push((node.id, node.card_id, has_source, node_rect));
    }

    // Clear stale drag if mouse button is released outside window
    if local.active_node_drag.is_some() && !ctx.input(|i| i.pointer.primary_down()) {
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

    // Determine active node for floating micro-pill without hover flicker
    let pill_id = egui::Id::unique("mindmap_node_micro_pill");
    let pointer_over_pill = ctx
        .memory(|m| m.area_rect(pill_id))
        .zip(ctx.input(|i| i.pointer.hover_pos()))
        .is_some_and(|(rect, pos)| rect.expand(theme::SPACE_XS).contains(pos));

    if let Some(hov) = frame_hovered_node {
        local.hovered_mindmap_node_id = Some(hov);
    } else if !pointer_over_pill {
        local.hovered_mindmap_node_id = None;
    }

    let pill_target_id = local
        .hovered_mindmap_node_id
        .or(vm.selected_node_id)
        .filter(|id| visible_node_rects.iter().any(|(nid, ..)| nid == id));

    if local.active_node_drag.is_none() && !space_held {
        if let Some(target_id) = pill_target_id {
            if let Some(&(nid, card_id, has_source, nrect)) = visible_node_rects
                .iter()
                .find(|(nid, ..)| *nid == target_id)
            {
                render_node_micro_pill(
                    &ctx,
                    canvas_rect,
                    NodePillTarget {
                        node_id: nid,
                        card_id,
                        has_source,
                        rect: nrect,
                    },
                    vm,
                    local,
                    intents,
                );
            }
        }
    }

    if let Some(src_id) = local.reparent_source_node_id {
        render_reparent_banner(&ctx, canvas_rect, src_id, local, intents);
    }

    render_canvas_bottom_pill(&ctx, canvas_rect, vm, local, intents);
}
