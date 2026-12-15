//! Center pane: infinite mind map canvas with marquee multi-selection, batch drag/color/group,
//! Shift-drag card merge, collapse dot & +N badge, Hoist breadcrumb, cross-branch dashed links,
//! Alt-drag link creation, inline title editing, and 60FPS smooth camera focus.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::Instant;

use gloss_core::{AnnotationColor, CardId, MindMapNodeId};
use gloss_graph::{
    compute_locate_node_plan, cubic_bezier_aabb_intersects_viewport, NodeSize,
    INFINITE_CANVAS_MAX_ZOOM, INFINITE_CANVAS_MIN_ZOOM,
};

use crate::markdown_view;
use crate::theme;
use crate::view_model::{
    clamp_to_viewport, compute_fit_to_view_camera, compute_mindmap_card_body_size,
    compute_mindmap_image_size, compute_mindmap_node_size, compute_mindmap_node_total_size,
    compute_mindmap_note_box_extra_height, eval_cubic_bezier, hit_test_marquee_nodes,
    mindmap_node_pulse_intensity, node_focus_pulse_intensity, point_to_cubic_bezier_dist_sq,
    screen_to_world, truncate_preview, world_to_screen, ActiveBatchDrag, ActiveNodeDrag, UiIntent,
    UiLocalState, UiViewModel, VIEWPORT_CLAMP_MARGIN,
};

/// World-space card width matching `gloss_graph::LayoutConfig::default().node_width`.
pub const NODE_WIDTH: f32 = 220.0;
/// World-space card height matching `gloss_graph::LayoutConfig::default().node_height`.
pub const NODE_HEIGHT: f32 = 72.0;

const LINK_HIT_DIST_SQ: f32 = 64.0;
const CAMERA_LERP_FACTOR: f32 = 0.22;
const LINK_BEZIER_SAMPLES: usize = 20;

fn safe_canvas_bound(canvas_rect: egui::Rect, viewport: egui::Rect) -> egui::Rect {
    let inter = canvas_rect.intersect(viewport);
    if inter.width() > 1.0 && inter.height() > 1.0 {
        inter
    } else {
        viewport
    }
}

fn node_world_size(vm: &UiViewModel<'_>, card_id: CardId) -> (f32, f32) {
    let region_size_px = vm.card_region_textures.get(&card_id).map(|t| t.size_px);
    match vm.snapshot.cards.get(&card_id) {
        Some(card) => compute_mindmap_card_body_size(card, region_size_px),
        None => compute_mindmap_node_size(region_size_px),
    }
}

fn finalize_single_node_drag(
    drag: ActiveNodeDrag,
    local: &mut UiLocalState,
    intents: &mut Vec<UiIntent>,
) {
    if let Some(target_node_id) = local.merge_target_node_id.take() {
        intents.push(UiIntent::MergeCards {
            source_node_id: drag.node_id,
            target_node_id,
        });
        return;
    }

    intents.push(UiIntent::CommitMindMapNodeMove {
        node_id: drag.node_id,
        from_x: drag.start_world.0,
        from_y: drag.start_world.1,
        to_x: drag.current_world.0,
        to_y: drag.current_world.1,
    });
}

fn effective_node_world_pos(
    node_id: MindMapNodeId,
    default_x: f32,
    default_y: f32,
    active_drag: Option<ActiveNodeDrag>,
    active_batch: Option<&ActiveBatchDrag>,
) -> (f32, f32) {
    if let Some(drag) = active_drag {
        if drag.node_id == node_id {
            return drag.current_world;
        }
    }
    if let Some(batch) = active_batch {
        if let Some(&(_, _, curr)) = batch.entries.iter().find(|(id, _, _)| *id == node_id) {
            return curr;
        }
    }
    (default_x, default_y)
}

fn center_pan_for_node(canvas_rect: egui::Rect, wx: f32, wy: f32, zoom: f32) -> egui::Vec2 {
    egui::vec2(
        canvas_rect.width() * 0.5 - (wx + NODE_WIDTH * 0.5) * zoom,
        canvas_rect.height() * 0.5 - (wy + NODE_HEIGHT * 0.5) * zoom,
    )
}

fn link_bezier_points(p_start: egui::Pos2, p_end: egui::Pos2, zoom: f32) -> [egui::Pos2; 4] {
    let delta = p_end - p_start;
    let dist = delta.length().max(1.0);
    let perp = egui::vec2(-delta.y / dist, delta.x / dist);
    let arch = (dist * 0.16).clamp(theme::SPACE_LG * zoom, theme::SPACE_2XL * 3.0 * zoom);
    let c1 = p_start + delta * 0.33 + perp * arch;
    let c2 = p_start + delta * 0.67 + perp * arch;
    [p_start, c1, c2, p_end]
}

fn sample_cubic_bezier(pts: [egui::Pos2; 4], segments: usize) -> Vec<egui::Pos2> {
    let steps = segments.max(4);
    let mut out = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        out.push(eval_cubic_bezier(pts, t));
    }
    out
}

fn node_display_title(vm: &UiViewModel<'_>, node_id: MindMapNodeId, max_chars: usize) -> String {
    let Some(node) = vm.snapshot.mindmap_nodes.get(&node_id) else {
        return "(节点缺失)".to_owned();
    };
    vm.snapshot.cards.get(&node.card_id).map_or_else(
        || "(卡片缺失)".to_owned(),
        |c| truncate_preview(&c.display_label(), max_chars),
    )
}

fn render_hoist_breadcrumb_bar(
    ctx: &egui::Context,
    canvas_rect: egui::Rect,
    root_id: MindMapNodeId,
    vm: &UiViewModel<'_>,
    local: &mut UiLocalState,
) {
    let area_id = egui::Id::unique("mindmap_hoist_breadcrumb");
    let bound = safe_canvas_bound(canvas_rect, ctx.content_rect());
    let est_size = ctx
        .memory(|m| m.area_rect(area_id))
        .map_or(egui::vec2(260.0, 36.0), |r| r.size());
    let desired = egui::Rect::from_min_size(
        egui::pos2(
            bound.center().x - est_size.x * 0.5,
            bound.min.y + VIEWPORT_CLAMP_MARGIN,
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
                    if ui
                        .small_button("全局脑图")
                        .on_hover_text("返回全局脑图视图")
                        .clicked()
                    {
                        local.hoist_root_node_id = None;
                        local.pending_fit_to_view = true;
                    }

                    for anc_id in vm.forest.ancestor_chain(root_id) {
                        ui.label(
                            egui::RichText::new("›")
                                .size(theme::FONT_BODY)
                                .color(theme::TEXT_TERTIARY),
                        );
                        let anc_title = node_display_title(vm, anc_id, 14);
                        if ui.small_button(anc_title).clicked() {
                            local.hoist_root_node_id = Some(anc_id);
                            local.pending_fit_to_view = true;
                        }
                    }

                    ui.label(
                        egui::RichText::new("›")
                            .size(theme::FONT_BODY)
                            .color(theme::TEXT_TERTIARY),
                    );
                    ui.label(
                        egui::RichText::new(node_display_title(vm, root_id, 18))
                            .size(theme::FONT_BODY)
                            .color(theme::TEXT_PRIMARY)
                            .strong(),
                    );

                    ui.add_space(theme::SPACE_XS);
                    if ui
                        .small_button("退出专注 (Esc)")
                        .on_hover_text("退出分支专注模式 (Esc 或 Ctrl+Shift+F)")
                        .clicked()
                    {
                        local.hoist_root_node_id = None;
                        local.pending_fit_to_view = true;
                    }
                });
            });
        });
}

fn render_reparent_banner(
    ctx: &egui::Context,
    canvas_rect: egui::Rect,
    src_id: MindMapNodeId,
    offset_y: f32,
    local: &mut UiLocalState,
    intents: &mut Vec<UiIntent>,
) {
    let area_id = egui::Id::unique("mindmap_reparent_banner");
    let bound = safe_canvas_bound(canvas_rect, ctx.content_rect());
    let est_size = ctx
        .memory(|m| m.area_rect(area_id))
        .map_or(egui::vec2(340.0, 38.0), |r| r.size());
    let desired = egui::Rect::from_min_size(
        egui::pos2(bound.center().x - est_size.x * 0.5, bound.min.y + offset_y),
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
    card_id: CardId,
    has_source: bool,
    has_parent: bool,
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
        has_parent,
        rect: node_rect,
    } = target;
    let is_valid_reparent_target = local
        .reparent_source_node_id
        .is_some_and(|src| src != node_id && !vm.forest.would_create_cycle(src, Some(node_id)));

    let area_id = egui::Id::unique("mindmap_node_micro_pill");
    let bound = safe_canvas_bound(canvas_rect, ctx.content_rect());
    let est_size = ctx
        .memory(|m| m.area_rect(area_id))
        .map_or(egui::vec2(280.0, 36.0), |r| r.size());
    let desired = egui::Rect::from_min_size(
        egui::pos2(
            node_rect.center().x - est_size.x * 0.5,
            node_rect.min.y - theme::SPACE_SM - est_size.y,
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

                    let is_hoist_root = local.hoist_root_node_id == Some(node_id);
                    let hoist_lbl = if is_hoist_root {
                        "退出专注"
                    } else {
                        "专注"
                    };
                    if ui
                        .small_button(hoist_lbl)
                        .on_hover_text("专注当前分支子树 (Ctrl+Shift+F)")
                        .clicked()
                    {
                        local.hoist_root_node_id = if is_hoist_root { None } else { Some(node_id) };
                        local.pending_fit_to_view = true;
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

                    if has_parent
                        && ui
                            .small_button("脱离")
                            .on_hover_text("脱离父级变为独立根节点 (Ctrl+Shift+D)")
                            .clicked()
                    {
                        intents.push(UiIntent::DetachMindMapNode { node_id });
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

fn render_multi_selection_batch_pill(
    ctx: &egui::Context,
    canvas_rect: egui::Rect,
    selected_ids: &[MindMapNodeId],
    vm: &UiViewModel<'_>,
    intents: &mut Vec<UiIntent>,
) {
    let area_id = egui::Id::unique("mindmap_multi_batch_pill");
    let bound = safe_canvas_bound(canvas_rect, ctx.content_rect());
    let est_size = ctx
        .memory(|m| m.area_rect(area_id))
        .map_or(egui::vec2(340.0, 40.0), |r| r.size());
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
                    ui.label(
                        egui::RichText::new(format!("已选 {} 个节点", selected_ids.len()))
                            .size(theme::FONT_BODY)
                            .color(theme::TEXT_SECONDARY),
                    );

                    if ui
                        .small_button("成组 (⌘G)")
                        .on_hover_text("新建父节点收纳所选节点 (Ctrl+G)")
                        .clicked()
                    {
                        intents.push(UiIntent::GroupMindMapNodes {
                            node_ids: selected_ids.to_vec(),
                            group_title: "新分组".to_owned(),
                        });
                    }

                    ui.label(egui::RichText::new("·").color(theme::TEXT_TERTIARY));

                    for color in [
                        AnnotationColor::Yellow,
                        AnnotationColor::Green,
                        AnnotationColor::Blue,
                        AnnotationColor::Pink,
                        AnnotationColor::Purple,
                    ] {
                        let (dot_rect, dot_resp) = ui.allocate_exact_size(
                            egui::vec2(theme::SPACE_LG, theme::SPACE_LG),
                            egui::Sense::click(),
                        );
                        ui.painter().circle_filled(
                            dot_rect.center(),
                            theme::SPACE_SM - 1.5,
                            theme::annotation_stroke_color(color),
                        );
                        if dot_resp
                            .on_hover_text(format!(
                                "批量设为{} (同步 PDF 高亮色)",
                                theme::annotation_color_name_zh(color)
                            ))
                            .clicked()
                        {
                            let mut card_set = BTreeSet::new();
                            for &nid in selected_ids {
                                if let Some(node) = vm.snapshot.mindmap_nodes.get(&nid) {
                                    card_set.insert(node.card_id);
                                }
                            }
                            if !card_set.is_empty() {
                                intents.push(UiIntent::SetCardsColor {
                                    card_ids: card_set.into_iter().collect(),
                                    color,
                                });
                            }
                        }
                    }

                    ui.label(egui::RichText::new("·").color(theme::TEXT_TERTIARY));

                    if ui
                        .small_button("批量移出")
                        .on_hover_text("批量从脑图移除所选节点（按住 Shift 级联移除子树）")
                        .clicked()
                    {
                        let cascade = ui.input(|i| i.modifiers.shift);
                        intents.push(UiIntent::BatchRemoveMindMapNodes {
                            node_ids: selected_ids.to_vec(),
                            cascade,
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
    let area_id = egui::Id::unique("mindmap_bottom_pill");
    let bound = safe_canvas_bound(canvas_rect, ctx.content_rect());
    let est_size = ctx
        .memory(|m| m.area_rect(area_id))
        .map_or(egui::vec2(320.0, 40.0), |r| r.size());
    let desired = egui::Rect::from_min_size(
        egui::pos2(
            bound.max.x - VIEWPORT_CLAMP_MARGIN - est_size.x,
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

                    let mut links_btn = egui::Button::new(
                        egui::RichText::new("双链").size(theme::FONT_BODY).color(
                            if local.show_mindmap_links {
                                theme::TEXT_PRIMARY
                            } else {
                                theme::TEXT_SECONDARY
                            },
                        ),
                    );
                    if local.show_mindmap_links {
                        links_btn = links_btn
                            .fill(theme::ACCENT_SOFT)
                            .stroke(egui::Stroke::new(1.0, theme::ACCENT));
                    }
                    if ui
                        .add(links_btn)
                        .on_hover_text("切换跨分支双链虚线显隐 (Ctrl+L)")
                        .clicked()
                    {
                        local.show_mindmap_links = !local.show_mindmap_links;
                    }

                    let mut notes_btn = egui::Button::new(
                        egui::RichText::new("批注").size(theme::FONT_BODY).color(
                            if local.show_node_notes {
                                theme::TEXT_PRIMARY
                            } else {
                                theme::TEXT_SECONDARY
                            },
                        ),
                    );
                    if local.show_node_notes {
                        notes_btn = notes_btn
                            .fill(theme::ACCENT_SOFT)
                            .stroke(egui::Stroke::new(1.0, theme::ACCENT));
                    }
                    if ui
                        .add(notes_btn)
                        .on_hover_text("显隐所有卡片批注框 (Ctrl+Shift+N)")
                        .clicked()
                    {
                        local.show_node_notes = !local.show_node_notes;
                    }

                    let filter_count = local.active_tag_filter.len();
                    let tag_label = if filter_count > 0 {
                        format!("标签 ({filter_count})")
                    } else {
                        "标签".to_owned()
                    };
                    let tag_active = filter_count > 0 || local.tag_filter_popover_open;
                    let mut tags_btn = egui::Button::new(
                        egui::RichText::new(tag_label).size(theme::FONT_BODY).color(
                            if tag_active {
                                theme::TEXT_PRIMARY
                            } else {
                                theme::TEXT_SECONDARY
                            },
                        ),
                    );
                    if tag_active {
                        tags_btn = tags_btn
                            .fill(theme::ACCENT_SOFT)
                            .stroke(egui::Stroke::new(1.0, theme::ACCENT));
                    }
                    if ui
                        .add(tags_btn)
                        .on_hover_text("按标签筛选脑图卡片（100% vs 20% 强对比）")
                        .clicked()
                    {
                        local.tag_filter_popover_open = !local.tag_filter_popover_open;
                    }

                    if ui
                        .button("排版")
                        .on_hover_text("自动排版脑图森林")
                        .clicked()
                    {
                        intents.push(UiIntent::AutoLayoutMindMap);
                    }

                    if ui
                        .button("适图")
                        .on_hover_text("自适应缩放显示全部可见节点 (Ctrl+0)")
                        .clicked()
                    {
                        local.pending_fit_to_view = true;
                        local.camera_focus_target = None;
                    }

                    if ui
                        .button(format!("{:.0}%", local.canvas_zoom * 100.0))
                        .on_hover_text("重置画布缩放为 100% (Ctrl+1)")
                        .clicked()
                    {
                        local.canvas_zoom = 1.0;
                        local.camera_focus_target = None;
                    }
                });
            });
        });
}

fn render_tag_filter_popover(
    ctx: &egui::Context,
    canvas_rect: egui::Rect,
    vm: &UiViewModel<'_>,
    local: &mut UiLocalState,
) {
    if !local.tag_filter_popover_open {
        return;
    }

    let area_id = egui::Id::unique("mindmap_tag_filter_popover");
    let bottom_pill_id = egui::Id::unique("mindmap_bottom_pill");
    let bound = safe_canvas_bound(canvas_rect, ctx.content_rect());
    let est_size = ctx
        .memory(|m| m.area_rect(area_id))
        .map_or(egui::vec2(260.0, 96.0), |r| r.size());
    let anchor_bottom_y = ctx
        .memory(|m| m.area_rect(bottom_pill_id))
        .map_or(bound.max.y - VIEWPORT_CLAMP_MARGIN - 44.0, |r| {
            r.min.y - theme::SPACE_SM
        });
    let desired = egui::Rect::from_min_size(
        egui::pos2(
            bound.max.x - VIEWPORT_CLAMP_MARGIN - est_size.x,
            anchor_bottom_y - est_size.y,
        ),
        est_size,
    );
    let clamped = clamp_to_viewport(desired, bound, VIEWPORT_CLAMP_MARGIN);
    let safe_bound = clamp_to_viewport(bound, ctx.content_rect(), VIEWPORT_CLAMP_MARGIN);
    let workspace_tags = gloss_graph::collect_workspace_tags(vm.snapshot);

    egui::Area::new(area_id)
        .order(egui::Order::Foreground)
        .fixed_pos(clamped.min)
        .constrain_to(safe_bound)
        .show(ctx, |ui| {
            theme::floating_pill_frame().show(ui, |ui| {
                ui.set_max_width(280.0);
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("按标签筛选")
                            .size(theme::FONT_CAPTION)
                            .color(theme::TEXT_SECONDARY)
                            .strong(),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .small_button("×")
                            .on_hover_text("关闭标签筛选 (C-g / Esc)")
                            .clicked()
                        {
                            local.tag_filter_popover_open = false;
                        }
                        if ui
                            .add_enabled(
                                !local.active_tag_filter.is_empty(),
                                egui::Button::new("全部显示").small(),
                            )
                            .clicked()
                        {
                            local.active_tag_filter.clear();
                        }
                    });
                });
                ui.add_space(theme::SPACE_XS);
                if workspace_tags.is_empty() {
                    ui.label(
                        egui::RichText::new("工作区暂无标签")
                            .size(theme::FONT_CAPTION)
                            .color(theme::TEXT_TERTIARY),
                    );
                } else {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing =
                            egui::vec2(theme::SPACE_XS, theme::SPACE_XS);
                        for tag in workspace_tags {
                            let is_active = local.active_tag_filter.contains(&tag);
                            let mut chip = egui::Button::new(
                                egui::RichText::new(&tag).size(theme::FONT_CAPTION).color(
                                    if is_active {
                                        theme::TEXT_PRIMARY
                                    } else {
                                        theme::TEXT_SECONDARY
                                    },
                                ),
                            )
                            .small()
                            .corner_radius(theme::corner_sm());
                            if is_active {
                                chip = chip
                                    .fill(theme::ACCENT_SOFT)
                                    .stroke(egui::Stroke::new(1.0, theme::ACCENT));
                            } else {
                                chip = chip
                                    .fill(theme::SURFACE_SECONDARY)
                                    .stroke(egui::Stroke::new(1.0, theme::BORDER_SUBTLE));
                            }
                            if ui.add(chip).clicked() {
                                if is_active {
                                    local.active_tag_filter.remove(&tag);
                                } else {
                                    local.active_tag_filter.insert(tag);
                                }
                            }
                        }
                    });
                }
            });
        });
}

/// Renders the infinite mind map canvas pane and appends user intents to `intents`.
#[allow(clippy::too_many_lines)]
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
    local.last_canvas_rect = Some(canvas_rect);

    // Allocate background interaction first so node cards stack in front of it.
    let canvas_resp = ui.allocate_rect(canvas_rect, egui::Sense::click_and_drag());

    let mut canvas_ui = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("mindmap_canvas_layer")
            .max_rect(canvas_rect),
    );
    canvas_ui.shrink_clip_rect(canvas_rect);

    let ctx = canvas_ui.ctx().clone();
    let now_secs = ctx.input(|i| i.time);
    let now_instant = Instant::now();

    // Handle external locate-node request BEFORE hoist scoping so exiting hoist takes effect
    // immediately on this frame and centers the target node with zoom restoration + pulse halo.
    if vm.focus_mindmap_node_request != local.last_handled_focus_node {
        local.last_handled_focus_node = vm.focus_mindmap_node_request;
        if let Some(target_id) = vm.focus_mindmap_node_request {
            if let Some(node) = vm.snapshot.mindmap_nodes.get(&target_id) {
                let (w, h) = match vm.snapshot.cards.get(&node.card_id) {
                    Some(card) => {
                        let region_size_px = vm
                            .card_region_textures
                            .get(&node.card_id)
                            .map(|t| t.size_px);
                        let card_note_collapsed =
                            local.hidden_note_card_ids.contains(&node.card_id);
                        compute_mindmap_node_total_size(
                            card,
                            region_size_px,
                            local.show_node_notes,
                            card_note_collapsed,
                        )
                    }
                    None => (NODE_WIDTH, NODE_HEIGHT),
                };
                if let Some(plan) = compute_locate_node_plan(
                    vm.snapshot,
                    vm.forest,
                    target_id,
                    local.hoist_root_node_id,
                    NodeSize::new(w, h),
                    canvas_rect.width(),
                    canvas_rect.height(),
                    local.canvas_zoom,
                ) {
                    if plan.should_exit_hoist {
                        local.hoist_root_node_id = None;
                    }
                    local.canvas_zoom = plan.target_zoom;
                    local.pan_offset = egui::vec2(plan.target_pan_x, plan.target_pan_y);
                    local.camera_focus_target = None;
                    local.mindmap_node_pulse = Some((target_id, now_instant));
                    local.node_focus_pulse = Some((target_id, now_secs));
                    local.selected_node_ids.clear();
                    local.selected_node_ids.insert(target_id);
                }
            }
        }
    }

    // Scoped visibility for Hoist mode
    let active_hoist = local
        .hoist_root_node_id
        .filter(|id| vm.snapshot.mindmap_nodes.contains_key(id));
    if local.hoist_root_node_id.is_some() && active_hoist.is_none() {
        local.hoist_root_node_id = None;
    }

    let visible_ids = vm.forest.visible_node_ids_scoped(vm.snapshot, active_hoist);
    let visible_edges = vm.forest.visible_edges_scoped(vm.snapshot, active_hoist);

    // Handle Ctrl/Cmd + 0 Fit-to-View request
    if local.pending_fit_to_view {
        let positions: Vec<(f32, f32)> = visible_ids
            .iter()
            .filter_map(|id| vm.snapshot.mindmap_nodes.get(id).map(|n| (n.x, n.y)))
            .collect();
        let (fit_pan, fit_zoom) = compute_fit_to_view_camera(
            canvas_rect.size(),
            &positions,
            (NODE_WIDTH, NODE_HEIGHT),
            theme::SPACE_2XL,
        );
        local.pan_offset = fit_pan;
        local.canvas_zoom = fit_zoom;
        local.camera_focus_target = None;
        local.pending_fit_to_view = false;
    }

    // Smooth 60FPS camera focus interpolation
    if let Some(target_pan) = local.camera_focus_target {
        let diff = target_pan - local.pan_offset;
        if diff.length_sq() < 1.0 {
            local.pan_offset = target_pan;
            local.camera_focus_target = None;
        } else {
            local.pan_offset += diff * CAMERA_LERP_FACTOR;
            ctx.request_repaint();
        }
    }

    // Expire completed node focus pulses
    if let Some((pulse_id, _)) = local.node_focus_pulse {
        if node_focus_pulse_intensity(local.node_focus_pulse, pulse_id, now_secs) <= 0.0 {
            local.node_focus_pulse = None;
        }
    }
    if let Some((pulse_id, _)) = local.mindmap_node_pulse {
        if mindmap_node_pulse_intensity(local.mindmap_node_pulse, pulse_id, now_instant) <= 0.0 {
            local.mindmap_node_pulse = None;
        }
    }

    let painter = canvas_ui.painter();
    painter.rect_filled(canvas_rect, 0.0, theme::SURFACE_CANVAS);

    let safe_zoom = if local.canvas_zoom.is_finite() && local.canvas_zoom > 1.0e-4 {
        local
            .canvas_zoom
            .clamp(INFINITE_CANVAS_MIN_ZOOM, INFINITE_CANVAS_MAX_ZOOM)
    } else {
        1.0
    };

    // Subtle procedural screen-space modulo dot grid (zero extra VRAM, adaptive step at low zoom)
    let mut dot_step = theme::SPACE_2XL * safe_zoom;
    while dot_step < 14.0 {
        dot_step *= 2.0;
    }
    while dot_step > 64.0 {
        dot_step *= 0.5;
    }
    let offset_x = local.pan_offset.x.rem_euclid(dot_step);
    let offset_y = local.pan_offset.y.rem_euclid(dot_step);
    let dot_radius = (1.15 * safe_zoom.sqrt()).clamp(0.9, 1.8);
    let mut gy = canvas_rect.min.y + offset_y;
    while gy < canvas_rect.max.y {
        let mut gx = canvas_rect.min.x + offset_x;
        while gx < canvas_rect.max.x {
            painter.circle_filled(egui::pos2(gx, gy), dot_radius, theme::BORDER_SUBTLE);
            gx += dot_step;
        }
        gy += dot_step;
    }

    let pointer_in_canvas = canvas_ui.rect_contains_pointer(canvas_rect);
    let inline_editing = local.inline_edit_node_id.is_some();
    let space_held = !ctx.egui_wants_keyboard_input()
        && !local.command_palette_open
        && !inline_editing
        && ctx.input(|i| i.key_down(egui::Key::Space));
    let (alt_held, shift_held) = ctx.input(|i| (i.modifiers.alt, i.modifiers.shift));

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
            let new_zoom =
                (old_zoom * factor).clamp(INFINITE_CANVAS_MIN_ZOOM, INFINITE_CANVAS_MAX_ZOOM);
            let (wx, wy) = screen_to_world(canvas_rect.min, local.pan_offset, old_zoom, cursor);
            local.canvas_zoom = new_zoom;
            local.pan_offset = cursor - canvas_rect.min - egui::vec2(wx, wy) * new_zoom;
            local.camera_focus_target = None;
        } else if !cmd_held && scroll_delta.length_sq() > 0.01 {
            local.pan_offset += scroll_delta;
            local.camera_focus_target = None;
        }
    }

    let no_node_drag = local.active_node_drag.is_none()
        && local.active_batch_drag.is_none()
        && local.active_link_drag.is_none();

    // Pan canvas via Space+Left drag or middle/right drag anywhere in canvas
    let pan_by_space =
        space_held && pointer_in_canvas && no_node_drag && ctx.input(|i| i.pointer.primary_down());
    let pan_by_middle_or_right = no_node_drag
        && pointer_in_canvas
        && canvas_ui.input(|i| {
            i.pointer.button_down(egui::PointerButton::Middle)
                || i.pointer.button_down(egui::PointerButton::Secondary)
        });

    if pan_by_space {
        let delta = canvas_ui.input(|i| i.pointer.delta());
        local.pan_offset += delta;
        local.space_dragged = true;
        local.camera_focus_target = None;
    } else if pan_by_middle_or_right {
        local.pan_offset += canvas_ui.input(|i| i.pointer.delta());
        local.camera_focus_target = None;
    } else if canvas_resp.dragged_by(egui::PointerButton::Middle)
        || canvas_resp.dragged_by(egui::PointerButton::Secondary)
    {
        local.pan_offset += canvas_resp.drag_delta();
        local.camera_focus_target = None;
    }

    let zoom = if local.canvas_zoom.is_finite() && local.canvas_zoom > 1.0e-4 {
        local
            .canvas_zoom
            .clamp(INFINITE_CANVAS_MIN_ZOOM, INFINITE_CANVAS_MAX_ZOOM)
    } else {
        1.0
    };
    let origin = canvas_rect.min;
    let (vp_min_x, vp_min_y) = screen_to_world(origin, local.pan_offset, zoom, canvas_rect.min);
    let (vp_max_x, vp_max_y) = screen_to_world(origin, local.pan_offset, zoom, canvas_rect.max);

    // Plain Left-Drag on empty canvas -> Marquee Multi-Selection
    if !space_held && no_node_drag {
        if canvas_resp.drag_started_by(egui::PointerButton::Primary) {
            let start = ctx
                .input(|i| i.pointer.press_origin())
                .or_else(|| canvas_resp.interact_pointer_pos());
            local.marquee_start = start;
            local.marquee_current = canvas_resp.interact_pointer_pos().or(start);
            local.inline_edit_node_id = None;
            local.inline_edit_just_opened = false;
        }
        if canvas_resp.dragged_by(egui::PointerButton::Primary) {
            if let Some(pos) = canvas_resp
                .interact_pointer_pos()
                .or_else(|| ctx.pointer_latest_pos())
            {
                local.marquee_current = Some(pos);
            }
            if let (Some(start), Some(curr)) = (local.marquee_start, local.marquee_current) {
                let marquee_rect = egui::Rect::from_two_pos(start, curr);
                let hits = hit_test_marquee_nodes(
                    vm.snapshot,
                    &visible_ids,
                    origin,
                    local.pan_offset,
                    zoom,
                    (NODE_WIDTH, NODE_HEIGHT),
                    marquee_rect,
                );
                local.selected_node_ids = hits.into_iter().collect();
            }
        }
        if canvas_resp.drag_stopped_by(egui::PointerButton::Primary) {
            if let (Some(start), Some(curr)) =
                (local.marquee_start.take(), local.marquee_current.take())
            {
                let marquee_rect = egui::Rect::from_two_pos(start, curr);
                let hits = hit_test_marquee_nodes(
                    vm.snapshot,
                    &visible_ids,
                    origin,
                    local.pan_offset,
                    zoom,
                    (NODE_WIDTH, NODE_HEIGHT),
                    marquee_rect,
                );
                local.selected_node_ids = hits.iter().copied().collect();
                if let Some(&first_hit) = hits.first() {
                    intents.push(UiIntent::SelectMindMapNode(first_hit));
                }
            }
        }
    }
    if local.marquee_start.is_some() && !ctx.input(|i| i.pointer.primary_down()) {
        local.marquee_start = None;
        local.marquee_current = None;
    }

    let active_tag_filter_snapshot = local.active_tag_filter.clone();
    let tag_filter_active = !active_tag_filter_snapshot.is_empty();
    let node_matches_tag_filter = |node_id: MindMapNodeId| -> bool {
        if !tag_filter_active {
            return true;
        }
        vm.snapshot
            .mindmap_nodes
            .get(&node_id)
            .and_then(|n| vm.snapshot.cards.get(&n.card_id))
            .is_some_and(|card| {
                gloss_graph::card_matches_tag_filter(card, &active_tag_filter_snapshot)
            })
    };

    // Paint solid cubic Bezier edges for visible parent-child trees
    let edge_width = (2.0 * zoom).clamp(1.0, 4.0);
    let edge_stroke = egui::epaint::PathStroke::new(edge_width, theme::EDGE_STROKE);
    let dimmed_edge_stroke = egui::epaint::PathStroke::new(
        edge_width,
        theme::with_alpha(theme::EDGE_STROKE, theme::FILTER_DIM_ALPHA),
    );
    for (parent_id, child_id) in visible_edges {
        let (Some(parent), Some(child)) = (
            vm.snapshot.mindmap_nodes.get(&parent_id),
            vm.snapshot.mindmap_nodes.get(&child_id),
        ) else {
            continue;
        };
        let (px, py) = effective_node_world_pos(
            parent.id,
            parent.x,
            parent.y,
            local.active_node_drag,
            local.active_batch_drag.as_ref(),
        );
        let (cx, cy) = effective_node_world_pos(
            child.id,
            child.x,
            child.y,
            local.active_node_drag,
            local.active_batch_drag.as_ref(),
        );

        let (parent_w, parent_h) = node_world_size(vm, parent.card_id);
        let (_, child_h) = node_world_size(vm, child.card_id);
        let w_start = (px + parent_w, py + parent_h * 0.5);
        let w_end = (cx, cy + child_h * 0.5);
        let w_handle_dx = ((w_end.0 - w_start.0).abs() * 0.5).max(theme::SPACE_2XL);
        let w_c1 = (w_start.0 + w_handle_dx, w_start.1);
        let w_c2 = (w_end.0 - w_handle_dx, w_end.1);
        if !cubic_bezier_aabb_intersects_viewport(
            w_start, w_c1, w_c2, w_end, vp_min_x, vp_min_y, vp_max_x, vp_max_y,
        ) {
            continue;
        }

        let p_start = world_to_screen(origin, local.pan_offset, zoom, w_start.0, w_start.1);
        let p_end = world_to_screen(origin, local.pan_offset, zoom, w_end.0, w_end.1);
        let c1 = world_to_screen(origin, local.pan_offset, zoom, w_c1.0, w_c1.1);
        let c2 = world_to_screen(origin, local.pan_offset, zoom, w_c2.0, w_c2.1);

        let edge_matches = !tag_filter_active
            || (node_matches_tag_filter(parent.id) && node_matches_tag_filter(child.id));
        let stroke_to_use = if edge_matches {
            edge_stroke.clone()
        } else {
            dimmed_edge_stroke.clone()
        };
        canvas_ui
            .painter()
            .add(egui::epaint::CubicBezierShape::from_points_stroke(
                [p_start, c1, c2, p_end],
                false,
                theme::TRANSPARENT,
                stroke_to_use,
            ));
    }

    // Paint cross-branch bidirectional link dashed curves (Ctrl/Cmd + L)
    let mut visible_link_curves: Vec<(MindMapNodeId, MindMapNodeId, [egui::Pos2; 4])> = Vec::new();
    if local.show_mindmap_links && !vm.snapshot.card_links.is_empty() {
        let mut card_to_visible_node: HashMap<CardId, MindMapNodeId> = HashMap::new();
        for &nid in &visible_ids {
            if let Some(node) = vm.snapshot.mindmap_nodes.get(&nid) {
                card_to_visible_node.entry(node.card_id).or_insert(nid);
            }
        }
        let mut seen_pairs: HashSet<(MindMapNodeId, MindMapNodeId)> = HashSet::new();
        let link_stroke = egui::Stroke::new(
            (1.5 * zoom).clamp(1.0, 3.0),
            theme::ACCENT.gamma_multiply(0.65),
        );
        let dash_len = (theme::SPACE_SM * zoom).max(4.0);
        let gap_len = (theme::SPACE_XS * zoom).max(3.0);

        for link in vm.snapshot.card_links.values() {
            let (Some(&src_nid), Some(&dst_nid)) = (
                card_to_visible_node.get(&link.source_id),
                card_to_visible_node.get(&link.target_id),
            ) else {
                continue;
            };
            if src_nid == dst_nid {
                continue;
            }
            let key = if src_nid < dst_nid {
                (src_nid, dst_nid)
            } else {
                (dst_nid, src_nid)
            };
            if !seen_pairs.insert(key) {
                continue;
            }
            let (Some(src_node), Some(dst_node)) = (
                vm.snapshot.mindmap_nodes.get(&src_nid),
                vm.snapshot.mindmap_nodes.get(&dst_nid),
            ) else {
                continue;
            };
            let (sx, sy) = effective_node_world_pos(
                src_node.id,
                src_node.x,
                src_node.y,
                local.active_node_drag,
                local.active_batch_drag.as_ref(),
            );
            let (dx, dy) = effective_node_world_pos(
                dst_node.id,
                dst_node.x,
                dst_node.y,
                local.active_node_drag,
                local.active_batch_drag.as_ref(),
            );
            let (src_w, src_h) = node_world_size(vm, src_node.card_id);
            let (dst_w, dst_h) = node_world_size(vm, dst_node.card_id);
            let p_start = world_to_screen(
                origin,
                local.pan_offset,
                zoom,
                sx + src_w * 0.5,
                sy + src_h * 0.5,
            );
            let p_end = world_to_screen(
                origin,
                local.pan_offset,
                zoom,
                dx + dst_w * 0.5,
                dy + dst_h * 0.5,
            );
            let pts = link_bezier_points(p_start, p_end, zoom);
            let w_p0 = screen_to_world(origin, local.pan_offset, zoom, pts[0]);
            let w_p1 = screen_to_world(origin, local.pan_offset, zoom, pts[1]);
            let w_p2 = screen_to_world(origin, local.pan_offset, zoom, pts[2]);
            let w_p3 = screen_to_world(origin, local.pan_offset, zoom, pts[3]);
            if !cubic_bezier_aabb_intersects_viewport(
                w_p0, w_p1, w_p2, w_p3, vp_min_x, vp_min_y, vp_max_x, vp_max_y,
            ) {
                continue;
            }
            let sampled = sample_cubic_bezier(pts, LINK_BEZIER_SAMPLES);
            let link_matches = !tag_filter_active
                || (node_matches_tag_filter(src_nid) && node_matches_tag_filter(dst_nid));
            let active_link_stroke = if link_matches {
                link_stroke
            } else {
                egui::Stroke::new(
                    link_stroke.width,
                    theme::with_alpha(link_stroke.color, theme::FILTER_DIM_ALPHA),
                )
            };
            canvas_ui.painter().extend(egui::Shape::dashed_line(
                &sampled,
                active_link_stroke,
                dash_len,
                gap_len,
            ));
            visible_link_curves.push((src_nid, dst_nid, pts));
        }
    }

    // Empty state
    if visible_ids.is_empty() {
        canvas_ui.painter().text(
            canvas_rect.center(),
            egui::Align2::CENTER_CENTER,
            "脑图画布为空\n在左侧文档框选摘录，或按 Enter 新建根节点",
            egui::FontId::proportional(theme::FONT_SUBHEAD),
            theme::TEXT_SECONDARY,
        );
    }

    // Rebuild Uniform Grid spatial index for O(1) frustum culling, point hit-testing, and
    // 0.5-screen expanded VRAM eviction tracking.
    local
        .mindmap_spatial_grid
        .rebuild(visible_ids.iter().filter_map(|&nid| {
            let node = vm.snapshot.mindmap_nodes.get(&nid)?;
            let (wx, wy) = effective_node_world_pos(
                node.id,
                node.x,
                node.y,
                local.active_node_drag,
                local.active_batch_drag.as_ref(),
            );
            let (nw, nh) = node_world_size(vm, node.card_id);
            let extra_note_h = vm.snapshot.cards.get(&node.card_id).map_or(0.0, |c| {
                let collapsed = local.hidden_note_card_ids.contains(&node.card_id);
                compute_mindmap_note_box_extra_height(c, nw, local.show_node_notes, collapsed)
            });
            Some((node.id, wx, wy, nw, nh + extra_note_h))
        }));

    // Track all cards within camera viewport + 0.5 screen margin on all 4 sides for 16MB VRAM eviction
    let vp_w = (vp_max_x - vp_min_x).abs();
    let vp_h = (vp_max_y - vp_min_y).abs();
    let pad_x = vp_w * 0.5;
    let pad_y = vp_h * 0.5;
    let expanded_node_ids = local.mindmap_spatial_grid.query_rect(
        vp_min_x - pad_x,
        vp_min_y - pad_y,
        vp_max_x + pad_x,
        vp_max_y + pad_y,
    );
    local.visible_mindmap_card_ids.clear();
    for nid in expanded_node_ids {
        if let Some(node) = vm.snapshot.mindmap_nodes.get(&nid) {
            local.visible_mindmap_card_ids.insert(node.card_id);
        }
    }
    if let Some(sel_card_id) = vm.selected_card_id {
        local.visible_mindmap_card_ids.insert(sel_card_id);
    }

    // Update Shift-drag card merge target via O(1) SpatialGrid point hit-test
    if let Some(drag) = local.active_node_drag {
        if shift_held {
            let dragged_node = vm.snapshot.mindmap_nodes.get(&drag.node_id);
            let src_card = dragged_node.map(|n| n.card_id);
            let (drag_w, drag_h) =
                src_card.map_or((NODE_WIDTH, NODE_HEIGHT), |cid| node_world_size(vm, cid));
            let (probe_wx, probe_wy) = ctx.pointer_latest_pos().map_or(
                (
                    drag.current_world.0 + drag_w * 0.5,
                    drag.current_world.1 + drag_h * 0.5,
                ),
                |pos| screen_to_world(origin, local.pan_offset, zoom, pos),
            );
            let hits = local.mindmap_spatial_grid.query_point(probe_wx, probe_wy);
            local.merge_target_node_id = hits.into_iter().rev().find(|&nid| {
                if nid == drag.node_id {
                    return false;
                }
                let Some(node) = vm.snapshot.mindmap_nodes.get(&nid) else {
                    return false;
                };
                if Some(node.card_id) == src_card {
                    return false;
                }
                let (wx, wy) = effective_node_world_pos(
                    node.id,
                    node.x,
                    node.y,
                    local.active_node_drag,
                    local.active_batch_drag.as_ref(),
                );
                let (nw, nh) = node_world_size(vm, node.card_id);
                probe_wx >= wx && probe_wx <= wx + nw && probe_wy >= wy && probe_wy <= wy + nh
            });
        } else {
            local.merge_target_node_id = None;
        }
    } else {
        local.merge_target_node_id = None;
    }

    // Update Alt-drag link creation hover target via O(1) SpatialGrid point hit-test
    let link_drag_hover_target = if let Some((src_nid, _)) = local.active_link_drag {
        let src_card = vm.snapshot.mindmap_nodes.get(&src_nid).map(|n| n.card_id);
        let cursor = ctx.pointer_latest_pos();
        if let Some(pos) = cursor {
            local.active_link_drag = Some((src_nid, pos));
            let (cursor_wx, cursor_wy) = screen_to_world(origin, local.pan_offset, zoom, pos);
            let hits = local.mindmap_spatial_grid.query_point(cursor_wx, cursor_wy);
            hits.into_iter().rev().find(|&nid| {
                if nid == src_nid {
                    return false;
                }
                let Some(node) = vm.snapshot.mindmap_nodes.get(&nid) else {
                    return false;
                };
                if Some(node.card_id) == src_card {
                    return false;
                }
                let (wx, wy) = effective_node_world_pos(
                    node.id,
                    node.x,
                    node.y,
                    local.active_node_drag,
                    local.active_batch_drag.as_ref(),
                );
                let (nw, nh) = node_world_size(vm, node.card_id);
                cursor_wx >= wx && cursor_wx <= wx + nw && cursor_wy >= wy && cursor_wy <= wy + nh
            })
        } else {
            None
        }
    } else {
        None
    };

    let mut frame_hovered_node: Option<MindMapNodeId> = None;
    let mut visible_node_rects: Vec<NodePillTarget> = Vec::new();

    // O(1) frustum culling via SpatialGrid; when tag filter is active, draw non-matching nodes
    // FIRST (background) and matching nodes SECOND (foreground).
    let mut ordered_visible_ids = local
        .mindmap_spatial_grid
        .query_rect(vp_min_x, vp_min_y, vp_max_x, vp_max_y);
    if tag_filter_active {
        ordered_visible_ids.sort_by_key(|&nid| (node_matches_tag_filter(nid), nid));
    } else {
        ordered_visible_ids.sort();
    }

    for &node_id in &ordered_visible_ids {
        let Some(node) = vm.snapshot.mindmap_nodes.get(&node_id) else {
            continue;
        };
        let card = vm.snapshot.cards.get(&node.card_id);
        let (wx, wy) = effective_node_world_pos(
            node.id,
            node.x,
            node.y,
            local.active_node_drag,
            local.active_batch_drag.as_ref(),
        );
        let (nw, nh) = node_world_size(vm, node.card_id);

        let min_screen = world_to_screen(origin, local.pan_offset, zoom, wx, wy);
        let node_size = egui::vec2(nw * zoom, nh * zoom);
        let node_rect = egui::Rect::from_min_size(min_screen, node_size);

        let is_selected =
            vm.selected_node_id == Some(node.id) || local.selected_node_ids.contains(&node.id);
        let is_reparent_src = local.reparent_source_node_id == Some(node.id);
        let is_valid_reparent_target = local
            .reparent_source_node_id
            .is_some_and(|src| src != node.id && !vm.forest.would_create_cycle(src, Some(node.id)));
        let is_merge_target = local.merge_target_node_id == Some(node.id);
        let is_link_target = link_drag_hover_target == Some(node.id);
        let is_inline_editing_this = local.inline_edit_node_id == Some(node.id);

        let node_resp = canvas_ui.interact(
            node_rect,
            canvas_ui.make_persistent_id(("mm_node_body", node.id)),
            if space_held || is_inline_editing_this {
                egui::Sense::hover()
            } else {
                egui::Sense::click_and_drag()
            },
        );

        if node_resp.hovered() && no_node_drag && !space_held {
            frame_hovered_node = Some(node.id);
        }

        // Node focus pulse glow (1200ms decaying halo)
        let pulse =
            mindmap_node_pulse_intensity(local.mindmap_node_pulse, node.id, now_instant).max(
                node_focus_pulse_intensity(local.node_focus_pulse, node.id, now_secs),
            );
        if pulse > 0.0 {
            ctx.request_repaint();
            let halo_expand = theme::SPACE_XS + (1.0 - pulse) * theme::SPACE_SM;
            canvas_ui.painter().rect_stroke(
                node_rect.expand(halo_expand),
                theme::radius_md_f32() * zoom,
                egui::Stroke::new(theme::SPACE_XS, theme::ACCENT.gamma_multiply(pulse * 0.5)),
                egui::StrokeKind::Outside,
            );
        }

        let matches_tag_filter = node_matches_tag_filter(node.id);
        let is_dimmed = tag_filter_active && !matches_tag_filter;
        let is_filter_match = tag_filter_active && matches_tag_filter;
        let dim_color = |color: egui::Color32| -> egui::Color32 {
            if is_dimmed {
                theme::with_alpha(color, theme::FILTER_DIM_ALPHA)
            } else {
                color
            }
        };

        let bg_color = dim_color(if is_merge_target || is_link_target {
            theme::ACCENT_SOFT
        } else if is_selected || node_resp.hovered() {
            theme::SURFACE_HOVER
        } else {
            theme::SURFACE_ELEVATED
        });
        let raw_border_stroke = if is_merge_target || is_link_target {
            egui::Stroke::new(2.5, theme::ACCENT)
        } else if is_reparent_src {
            egui::Stroke::new(2.0, theme::STATUS_WARNING)
        } else if is_valid_reparent_target {
            egui::Stroke::new(2.0, theme::STATUS_SUCCESS)
        } else if is_filter_match {
            egui::Stroke::new(theme::FILTER_MATCH_STROKE_WIDTH, theme::ACCENT)
        } else if is_selected {
            egui::Stroke::new(2.0, theme::ACCENT)
        } else {
            egui::Stroke::new(1.0, theme::BORDER_SUBTLE)
        };
        let border_stroke =
            egui::Stroke::new(raw_border_stroke.width, dim_color(raw_border_stroke.color));

        canvas_ui.painter().rect(
            node_rect,
            theme::radius_md_f32() * zoom,
            bg_color,
            border_stroke,
            egui::StrokeKind::Inside,
        );

        // Semantic color accent bar (3pt left strip)
        if let Some(color) = card.and_then(|c| c.color) {
            let strip_w = (3.0 * zoom).clamp(2.0, 5.0);
            let inset_y = (theme::SPACE_XS * zoom).min(node_rect.height() * 0.25);
            let strip_rect = egui::Rect::from_min_max(
                egui::pos2(node_rect.min.x + 1.0, node_rect.min.y + inset_y),
                egui::pos2(node_rect.min.x + 1.0 + strip_w, node_rect.max.y - inset_y),
            );
            canvas_ui.painter().rect_filled(
                strip_rect,
                strip_w * 0.5,
                dim_color(theme::annotation_stroke_color(color)),
            );
        }

        // Shift-merge target floating hint label
        if is_merge_target {
            canvas_ui.painter().text(
                egui::pos2(node_rect.center().x, node_rect.min.y - theme::SPACE_SM),
                egui::Align2::CENTER_BOTTOM,
                "松开合并至该卡片",
                egui::FontId::proportional(theme::FONT_CAPTION),
                theme::ACCENT,
            );
        }

        if !space_held && !is_inline_editing_this {
            if node_resp.drag_started_by(egui::PointerButton::Primary) {
                if alt_held {
                    let start_pos = node_resp
                        .interact_pointer_pos()
                        .unwrap_or_else(|| node_rect.center());
                    local.active_link_drag = Some((node.id, start_pos));
                } else if local.selected_node_ids.len() >= 2
                    && local.selected_node_ids.contains(&node.id)
                {
                    let entries = local
                        .selected_node_ids
                        .iter()
                        .filter_map(|&nid| {
                            vm.snapshot
                                .mindmap_nodes
                                .get(&nid)
                                .map(|n| (nid, (n.x, n.y), (n.x, n.y)))
                        })
                        .collect();
                    local.active_batch_drag = Some(ActiveBatchDrag {
                        anchor_node_id: node.id,
                        entries,
                    });
                } else {
                    local.active_node_drag = Some(ActiveNodeDrag {
                        node_id: node.id,
                        start_world: (node.x, node.y),
                        current_world: (node.x, node.y),
                    });
                    local.selected_node_ids.clear();
                    local.selected_node_ids.insert(node.id);
                    intents.push(UiIntent::SelectMindMapNode(node.id));
                }
            }

            if node_resp.dragged_by(egui::PointerButton::Primary) {
                if let Some(batch) = local.active_batch_drag.as_mut() {
                    if batch.anchor_node_id == node.id {
                        if let Some(total_delta) = node_resp.total_drag_delta() {
                            for (_, start, curr) in &mut batch.entries {
                                *curr = (
                                    start.0 + total_delta.x / zoom,
                                    start.1 + total_delta.y / zoom,
                                );
                            }
                        } else {
                            let delta = node_resp.drag_delta();
                            for (_, _, curr) in &mut batch.entries {
                                curr.0 += delta.x / zoom;
                                curr.1 += delta.y / zoom;
                            }
                        }
                        let moves: Vec<(MindMapNodeId, f32, f32)> = batch
                            .entries
                            .iter()
                            .map(|&(id, _, (x, y))| (id, x, y))
                            .collect();
                        intents.push(UiIntent::BatchMoveMindMapNodesLive { moves });
                    }
                } else if let Some(drag) = local.active_node_drag.as_mut() {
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
                if let Some(batch) = local.active_batch_drag.as_ref() {
                    if batch.anchor_node_id == node.id {
                        if let Some(finished) = local.active_batch_drag.take() {
                            let deltas = finished
                                .entries
                                .into_iter()
                                .map(|(id, (fx, fy), (tx, ty))| (id, fx, fy, tx, ty))
                                .collect();
                            intents.push(UiIntent::CommitBatchMindMapNodeMove { deltas });
                        }
                    }
                } else if let Some(drag) = local.active_node_drag {
                    if drag.node_id == node.id {
                        local.active_node_drag = None;
                        finalize_single_node_drag(drag, local, intents);
                    }
                }
            }

            if node_resp.double_clicked() {
                local.inline_edit_node_id = Some(node.id);
                local.inline_edit_draft = card
                    .map(|c| c.display_title().to_owned())
                    .unwrap_or_default();
                local.inline_edit_just_opened = true;
                local.selected_node_ids.clear();
                local.selected_node_ids.insert(node.id);
                intents.push(UiIntent::SelectMindMapNode(node.id));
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
                } else if shift_held {
                    if !local.selected_node_ids.remove(&node.id) {
                        local.selected_node_ids.insert(node.id);
                        intents.push(UiIntent::SelectMindMapNode(node.id));
                    }
                } else {
                    local.selected_node_ids.clear();
                    local.selected_node_ids.insert(node.id);
                    local.inline_edit_node_id = None;
                    intents.push(UiIntent::SelectMindMapNode(node.id));
                }
            }
        }

        // Minimal node card contents
        let has_source = card.is_some_and(|c| c.anchor_id.is_some());
        let desc_count = vm.forest.descendant_count(node.id);
        let has_children = desc_count > 0;
        let note_text = card.map_or("", |c| c.note_markdown.trim());
        let has_note = !note_text.is_empty();
        let note_visible = has_note
            && local.show_node_notes
            && !local.hidden_note_card_ids.contains(&node.card_id);
        let link_count =
            vm.link_index.out_degree(node.card_id) + vm.link_index.in_degree(node.card_id);
        let source_page = card
            .and_then(|c| c.anchor_id)
            .and_then(|aid| vm.snapshot.anchors.get(&aid))
            .map(|a| a.page_idx + 1);
        let region_tex_opt = vm.card_region_textures.get(&node.card_id).copied();

        let left_inset = if card.and_then(|c| c.color).is_some() {
            theme::SPACE_SM * zoom + 3.0 * zoom
        } else {
            theme::SPACE_SM * zoom
        };
        let inner_rect = egui::Rect::from_min_max(
            egui::pos2(
                node_rect.min.x + left_inset,
                node_rect.min.y + theme::SPACE_SM * zoom,
            ),
            egui::pos2(
                node_rect.max.x - theme::SPACE_SM * zoom,
                node_rect.max.y - theme::SPACE_SM * zoom,
            ),
        );
        if inner_rect.width() > theme::SPACE_LG && inner_rect.height() > theme::SPACE_MD {
            let mut node_ui = canvas_ui.new_child(
                egui::UiBuilder::new()
                    .id_salt(("mm_node_ui", node.id))
                    .max_rect(inner_rect)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            node_ui.shrink_clip_rect(inner_rect.intersect(canvas_rect));

            let body_font_size =
                (theme::FONT_BODY * zoom).clamp(theme::FONT_CAPTION, theme::FONT_TITLE);
            let caption_font_size = (theme::FONT_CAPTION * zoom).clamp(9.0, theme::FONT_BODY);

            // Top title row: ONLY shown when inline-editing OR user explicitly set `custom_title`
            let custom_title = card.and_then(|c| c.custom_title_trimmed());
            if is_inline_editing_this {
                let edit_resp = node_ui.add(
                    egui::TextEdit::singleline(&mut local.inline_edit_draft)
                        .frame(egui::Frame::NONE)
                        .desired_width(inner_rect.width())
                        .hint_text("输入节点标题…"),
                );
                if local.inline_edit_just_opened {
                    edit_resp.request_focus();
                    local.inline_edit_just_opened = false;
                }
                let enter_pressed = ctx.input(|i| i.key_pressed(egui::Key::Enter));
                if enter_pressed {
                    let trimmed = local.inline_edit_draft.trim();
                    let title = if trimmed.is_empty() {
                        None
                    } else {
                        Some(trimmed.to_owned())
                    };
                    intents.push(UiIntent::SetCardTitle {
                        card_id: node.card_id,
                        title,
                    });
                    local.inline_edit_node_id = None;
                }
            } else if let Some(title) = custom_title {
                node_ui.add(
                    egui::Label::new(
                        egui::RichText::new(truncate_preview(title, 22))
                            .color(dim_color(theme::TEXT_PRIMARY))
                            .size(body_font_size)
                            .strong(),
                    )
                    .truncate()
                    .selectable(false),
                );
            } else if let Some(page_num) = source_page {
                // Pure screenshot card without custom title: compact page badge above screenshot
                egui::Frame::NONE
                    .fill(dim_color(theme::SURFACE_SECONDARY))
                    .stroke(egui::Stroke::new(1.0, dim_color(theme::BORDER_SUBTLE)))
                    .corner_radius(theme::corner_sm())
                    .inner_margin(egui::Margin::symmetric(theme::SPACE_XS as i8, 1))
                    .show(&mut node_ui, |ui| {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(format!("P.{page_num}"))
                                    .size(caption_font_size)
                                    .color(dim_color(theme::TEXT_SECONDARY))
                                    .strong(),
                            )
                            .selectable(false),
                        );
                    });
            }

            // Direct body: region screenshot thumbnail OR legacy text/seq fallback
            if let Some(region_tex) = region_tex_opt {
                let base_img = compute_mindmap_image_size(region_tex.size_px);
                let scaled_w = (base_img.x * zoom).min(inner_rect.width()).max(1.0);
                let aspect = base_img.y / base_img.x.max(1.0);
                let scaled_h = (scaled_w * aspect).max(1.0);
                if custom_title.is_some() || is_inline_editing_this || source_page.is_some() {
                    node_ui.add_space(theme::SPACE_XS * zoom);
                }
                let tex = egui::load::SizedTexture::new(
                    region_tex.texture_id,
                    egui::vec2(scaled_w, scaled_h),
                );
                node_ui.add(
                    egui::Image::from_texture(tex)
                        .fit_to_exact_size(egui::vec2(scaled_w, scaled_h))
                        .corner_radius(theme::corner_sm())
                        .tint(dim_color(theme::TINT_WHITE)),
                );
            } else if let Some(card_ref) = card {
                let excerpt = card_ref.excerpt_text.trim();
                if !excerpt.is_empty() {
                    let excerpt_color = dim_color(if custom_title.is_some() {
                        theme::TEXT_SECONDARY
                    } else {
                        theme::TEXT_PRIMARY
                    });
                    node_ui.add(
                        egui::Label::new(
                            egui::RichText::new(truncate_preview(excerpt, 80))
                                .color(excerpt_color)
                                .size(body_font_size),
                        )
                        .wrap()
                        .selectable(false),
                    );
                } else if custom_title.is_none() && !is_inline_editing_this {
                    node_ui.add(
                        egui::Label::new(
                            egui::RichText::new(card_ref.seq_label())
                                .color(dim_color(theme::TEXT_SECONDARY))
                                .size(body_font_size),
                        )
                        .truncate()
                        .selectable(false),
                    );
                }
            }

            if zoom >= 0.65 {
                node_ui.horizontal(|ui| {
                    if custom_title.is_some() {
                        if let Some(page_num) = source_page {
                            ui.label(
                                egui::RichText::new(format!("P.{page_num}"))
                                    .size(caption_font_size)
                                    .color(dim_color(theme::TEXT_TERTIARY)),
                            );
                        }
                    }
                    if has_note && !local.show_node_notes {
                        let expand_btn = egui::Button::new(
                            egui::RichText::new("▸ 批注")
                                .size(caption_font_size)
                                .color(dim_color(theme::ACCENT)),
                        )
                        .frame(false);
                        if ui
                            .add(expand_btn)
                            .on_hover_text("点击展开该卡片批注框")
                            .clicked()
                        {
                            local.show_node_notes = true;
                            local.hidden_note_card_ids.remove(&node.card_id);
                        }
                    }
                    if link_count > 0 {
                        ui.label(
                            egui::RichText::new(format!("⇄{link_count}"))
                                .size(caption_font_size)
                                .color(dim_color(theme::TEXT_SECONDARY)),
                        );
                    }
                });
            }
        }

        // Below-card note box (expanded) or collapsed badge when global notes are enabled
        if has_note && local.show_node_notes && zoom >= 0.45 {
            if let Some(card_ref) = card {
                let card_note_collapsed = local.hidden_note_card_ids.contains(&node.card_id);
                let extra_world_h =
                    compute_mindmap_note_box_extra_height(card_ref, nw, true, card_note_collapsed);
                let note_gap = theme::SPACE_XS * zoom;
                let note_h = (extra_world_h - theme::SPACE_XS).max(0.0) * zoom;
                let note_font_size = (theme::FONT_CAPTION * zoom).clamp(9.0, theme::FONT_BODY);
                let note_pad_x = theme::SPACE_SM * zoom;
                let note_pad_y = theme::SPACE_XS * zoom;
                let note_rect = egui::Rect::from_min_size(
                    egui::pos2(node_rect.min.x, node_rect.max.y + note_gap),
                    egui::vec2(node_rect.width(), note_h),
                );
                if note_rect.intersects(canvas_rect) {
                    if card_note_collapsed {
                        let badge_resp = canvas_ui.interact(
                            note_rect,
                            canvas_ui.make_persistent_id(("mm_node_note_expand", node.id)),
                            egui::Sense::click(),
                        );
                        canvas_ui.painter().rect(
                            note_rect,
                            theme::radius_sm_f32() * zoom,
                            dim_color(if badge_resp.hovered() {
                                theme::SURFACE_HOVER
                            } else {
                                theme::SURFACE_PRIMARY
                            }),
                            egui::Stroke::new(1.0, dim_color(theme::BORDER_SUBTLE)),
                            egui::StrokeKind::Inside,
                        );
                        canvas_ui.painter().text(
                            egui::pos2(note_rect.min.x + note_pad_x, note_rect.center().y),
                            egui::Align2::LEFT_CENTER,
                            "▸ 批注",
                            egui::FontId::proportional(note_font_size),
                            dim_color(theme::ACCENT),
                        );
                        if badge_resp.on_hover_text("点击展开此卡片批注框").clicked() {
                            local.hidden_note_card_ids.remove(&node.card_id);
                        }
                    } else if note_visible {
                        canvas_ui.painter().rect(
                            note_rect,
                            theme::radius_sm_f32() * zoom,
                            dim_color(theme::SURFACE_PRIMARY),
                            egui::Stroke::new(1.0, dim_color(theme::BORDER_SUBTLE)),
                            egui::StrokeKind::Inside,
                        );

                        let note_inner = egui::Rect::from_min_max(
                            egui::pos2(note_rect.min.x + note_pad_x, note_rect.min.y + note_pad_y),
                            egui::pos2(note_rect.max.x - note_pad_x, note_rect.max.y - note_pad_y),
                        );
                        if note_inner.width() > theme::SPACE_MD
                            && note_inner.height() > theme::SPACE_SM
                        {
                            let mut note_ui = canvas_ui.new_child(
                                egui::UiBuilder::new()
                                    .id_salt(("mm_node_note_box", node.id))
                                    .max_rect(note_inner)
                                    .layout(egui::Layout::top_down(egui::Align::Min)),
                            );
                            note_ui.shrink_clip_rect(note_inner.intersect(canvas_rect));

                            let btn_size = (14.0 * zoom).clamp(12.0, 18.0);
                            let collapse_rect = egui::Rect::from_min_size(
                                egui::pos2(note_inner.max.x - btn_size, note_inner.min.y),
                                egui::vec2(btn_size, btn_size),
                            );
                            let collapse_resp = note_ui.interact(
                                collapse_rect,
                                note_ui.make_persistent_id(("mm_node_note_collapse", node.id)),
                                egui::Sense::click(),
                            );
                            note_ui.painter().text(
                                collapse_rect.center(),
                                egui::Align2::CENTER_CENTER,
                                "▾",
                                egui::FontId::proportional(note_font_size),
                                dim_color(if collapse_resp.hovered() {
                                    theme::TEXT_PRIMARY
                                } else {
                                    theme::TEXT_TERTIARY
                                }),
                            );
                            if collapse_resp.on_hover_text("收起此卡片批注框").clicked() {
                                local.hidden_note_card_ids.insert(node.card_id);
                            }

                            let text_rect = egui::Rect::from_min_max(
                                note_inner.min,
                                egui::pos2(
                                    (note_inner.max.x - btn_size - theme::SPACE_XS * zoom)
                                        .max(note_inner.min.x + 12.0),
                                    note_inner.max.y,
                                ),
                            );
                            let mut text_ui = note_ui.new_child(
                                egui::UiBuilder::new()
                                    .id_salt(("mm_node_note_text", node.id))
                                    .max_rect(text_rect)
                                    .layout(egui::Layout::top_down(egui::Align::Min)),
                            );
                            text_ui.shrink_clip_rect(text_rect.intersect(canvas_rect));
                            if is_dimmed {
                                text_ui.visuals_mut().override_text_color =
                                    Some(dim_color(theme::TEXT_SECONDARY));
                            }
                            let avail_world_w = (nw - theme::SPACE_SM * 2.0 - 16.0).max(24.0);
                            let cached_md =
                                local.markdown_cache.get_or_parse(note_text, avail_world_w);
                            markdown_view::render_markdown_blocks(
                                &mut text_ui,
                                &cached_md,
                                note_font_size,
                            );
                        }
                    }
                }
            }
        }

        // Minimal collapse dot on right edge + compact `+N` badge when collapsed
        if has_children {
            let dot_center = egui::pos2(node_rect.max.x, node_rect.center().y);
            if node.collapsed {
                let badge_text = format!("+{desc_count}");
                let badge_w = ((badge_text.len() as f32) * 7.5 + theme::SPACE_SM).max(24.0) * zoom;
                let badge_h = (18.0 * zoom).clamp(14.0, 24.0);
                let badge_rect = egui::Rect::from_center_size(
                    egui::pos2(dot_center.x + badge_w * 0.45, dot_center.y),
                    egui::vec2(badge_w, badge_h),
                );
                let badge_resp = canvas_ui.interact(
                    badge_rect.expand(theme::SPACE_XS),
                    canvas_ui.make_persistent_id(("mm_node_collapse_badge", node.id)),
                    egui::Sense::click(),
                );
                canvas_ui.painter().rect(
                    badge_rect,
                    badge_h * 0.5,
                    dim_color(theme::ACCENT_SOFT),
                    egui::Stroke::new(1.0, dim_color(theme::ACCENT)),
                    egui::StrokeKind::Inside,
                );
                canvas_ui.painter().text(
                    badge_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    badge_text,
                    egui::FontId::proportional(
                        (theme::FONT_CAPTION * zoom).clamp(9.0, theme::FONT_BODY),
                    ),
                    dim_color(theme::TEXT_PRIMARY),
                );
                if badge_resp.on_hover_text("展开子树 (Space)").clicked() {
                    intents.push(UiIntent::ToggleMindMapNodeCollapse { node_id: node.id });
                }
            } else {
                let dot_radius = (theme::SPACE_XS * zoom).clamp(3.0, 6.0);
                let dot_rect = egui::Rect::from_center_size(
                    dot_center,
                    egui::vec2(theme::SPACE_LG * zoom, theme::SPACE_LG * zoom),
                );
                let dot_resp = canvas_ui.interact(
                    dot_rect,
                    canvas_ui.make_persistent_id(("mm_node_collapse_dot", node.id)),
                    egui::Sense::click(),
                );
                let dot_fill = dim_color(if dot_resp.hovered() {
                    theme::ACCENT
                } else {
                    theme::SURFACE_ELEVATED
                });
                canvas_ui.painter().circle(
                    dot_center,
                    dot_radius,
                    dot_fill,
                    egui::Stroke::new(1.5, dim_color(theme::EDGE_STROKE)),
                );
                if dot_resp.on_hover_text("折叠子树 (Space)").clicked() {
                    intents.push(UiIntent::ToggleMindMapNodeCollapse { node_id: node.id });
                }
            }
        }

        visible_node_rects.push(NodePillTarget {
            node_id: node.id,
            card_id: node.card_id,
            has_source,
            has_parent: node.parent_id.is_some(),
            rect: node_rect,
        });
    }

    // Paint Marquee selection rectangle on top of nodes
    if let (Some(start), Some(curr)) = (local.marquee_start, local.marquee_current) {
        let marquee_rect = egui::Rect::from_two_pos(start, curr).intersect(canvas_rect);
        canvas_ui.painter().rect(
            marquee_rect,
            theme::radius_sm_f32() * 0.5,
            theme::ACCENT_SOFT,
            egui::Stroke::new(1.5, theme::ACCENT),
            egui::StrokeKind::Inside,
        );
    }

    // Paint live Alt + Drag link creation dashed curve & finalize on release
    if let Some((src_nid, cursor_pos)) = local.active_link_drag {
        if let Some(src_node) = vm.snapshot.mindmap_nodes.get(&src_nid) {
            let (sx, sy) = effective_node_world_pos(
                src_node.id,
                src_node.x,
                src_node.y,
                local.active_node_drag,
                local.active_batch_drag.as_ref(),
            );
            let (sw, sh) = node_world_size(vm, src_node.card_id);
            let src_min = world_to_screen(origin, local.pan_offset, zoom, sx, sy);
            let src_rect = egui::Rect::from_min_size(src_min, egui::vec2(sw * zoom, sh * zoom));
            let pts = link_bezier_points(src_rect.center(), cursor_pos, zoom);
            let sampled = sample_cubic_bezier(pts, LINK_BEZIER_SAMPLES);
            canvas_ui.painter().extend(egui::Shape::dashed_line(
                &sampled,
                egui::Stroke::new(2.0, theme::ACCENT),
                (theme::SPACE_SM * zoom).max(4.0),
                (theme::SPACE_XS * zoom).max(3.0),
            ));
        }
        if !ctx.input(|i| i.pointer.primary_down()) {
            local.active_link_drag = None;
            if let Some(target_nid) = link_drag_hover_target {
                if let (Some(src_node), Some(dst_node)) = (
                    vm.snapshot.mindmap_nodes.get(&src_nid),
                    vm.snapshot.mindmap_nodes.get(&target_nid),
                ) {
                    if src_node.card_id != dst_node.card_id {
                        intents.push(UiIntent::CreateCardLink {
                            source_id: src_node.card_id,
                            target_id: dst_node.card_id,
                            label: None,
                        });
                    }
                }
            }
        }
    }

    // Empty canvas click: check dashed link hit first; otherwise clear multi-selection & inline edit
    if canvas_resp.clicked() && !space_held {
        let mut clicked_link_target: Option<MindMapNodeId> = None;
        if let Some(click_pos) = canvas_resp.interact_pointer_pos() {
            for &(src_nid, dst_nid, pts) in &visible_link_curves {
                if point_to_cubic_bezier_dist_sq(click_pos, pts) < LINK_HIT_DIST_SQ {
                    let target = if vm.selected_node_id == Some(src_nid) {
                        dst_nid
                    } else {
                        src_nid
                    };
                    clicked_link_target = Some(target);
                    break;
                }
            }
        }

        if let Some(target_nid) = clicked_link_target {
            intents.push(UiIntent::SelectMindMapNode(target_nid));
            local.selected_node_ids.clear();
            local.selected_node_ids.insert(target_nid);
            if let Some(node) = vm.snapshot.mindmap_nodes.get(&target_nid) {
                local.camera_focus_target =
                    Some(center_pan_for_node(canvas_rect, node.x, node.y, zoom));
                local.node_focus_pulse = Some((target_nid, now_secs));
            }
        } else {
            local.selected_node_ids.clear();
            local.inline_edit_node_id = None;
            local.inline_edit_just_opened = false;
            local.reparent_source_node_id = None;
        }
    }

    // Clear stale drags if mouse button is released outside window
    if !ctx.input(|i| i.pointer.primary_down()) {
        if let Some(drag) = local.active_node_drag.take() {
            finalize_single_node_drag(drag, local, intents);
        }
        if let Some(finished) = local.active_batch_drag.take() {
            let deltas = finished
                .entries
                .into_iter()
                .map(|(id, (fx, fy), (tx, ty))| (id, fx, fy, tx, ty))
                .collect();
            intents.push(UiIntent::CommitBatchMindMapNodeMove { deltas });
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

    let valid_multi_selected: Vec<MindMapNodeId> = local
        .selected_node_ids
        .iter()
        .copied()
        .filter(|id| vm.snapshot.mindmap_nodes.contains_key(id))
        .collect();

    if valid_multi_selected.len() >= 2
        && no_node_drag
        && local.marquee_start.is_none()
        && !space_held
    {
        render_multi_selection_batch_pill(&ctx, canvas_rect, &valid_multi_selected, vm, intents);
    } else if no_node_drag && !space_held && !inline_editing {
        let pill_target_id = local
            .hovered_mindmap_node_id
            .or(vm.selected_node_id)
            .filter(|id| visible_node_rects.iter().any(|t| t.node_id == *id));

        if let Some(target_id) = pill_target_id {
            if let Some(target) = visible_node_rects
                .into_iter()
                .find(|t| t.node_id == target_id)
            {
                render_node_micro_pill(&ctx, canvas_rect, target, vm, local, intents);
            }
        }
    }

    if let Some(root_id) = active_hoist {
        render_hoist_breadcrumb_bar(&ctx, canvas_rect, root_id, vm, local);
    }

    if let Some(src_id) = local.reparent_source_node_id {
        let banner_offset = if active_hoist.is_some() {
            theme::SPACE_2XL + theme::SPACE_LG
        } else {
            theme::SPACE_MD
        };
        render_reparent_banner(&ctx, canvas_rect, src_id, banner_offset, local, intents);
    }

    render_canvas_bottom_pill(&ctx, canvas_rect, vm, local, intents);
    render_tag_filter_popover(&ctx, canvas_rect, vm, local);
}

#[cfg(test)]
mod tests {
    use gloss_core::{Command, DomainEvent, MindMapInsertSpec, WorkspaceState};
    use gloss_graph::{ForestIndex, LinkIndex, LOCATE_NODE_RESTORE_ZOOM};

    use super::*;

    #[test]
    fn infinite_canvas_locate_node_centers_exits_hoist_restores_zoom_and_pulses() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::empty());

        let mut state = WorkspaceState::new();
        let ev_root = state
            .apply(Command::CreateStandaloneCard {
                title_or_excerpt: "根节点".to_owned(),
                note_markdown: String::new(),
                tags: Vec::new(),
                mindmap: Some(MindMapInsertSpec {
                    parent_id: None,
                    x: 0.0,
                    y: 0.0,
                }),
                now_ms: 1,
            })
            .unwrap();
        let root_id = match &ev_root[1] {
            DomainEvent::MindMapNodeCreated(n) => n.id,
            _ => unreachable!(),
        };

        let ev_branch_a = state
            .apply(Command::CreateStandaloneCard {
                title_or_excerpt: "分支A".to_owned(),
                note_markdown: String::new(),
                tags: Vec::new(),
                mindmap: Some(MindMapInsertSpec {
                    parent_id: Some(root_id),
                    x: 320.0,
                    y: -200.0,
                }),
                now_ms: 2,
            })
            .unwrap();
        let branch_a_id = match &ev_branch_a[1] {
            DomainEvent::MindMapNodeCreated(n) => n.id,
            _ => unreachable!(),
        };

        // Far-off node in unbounded negative/positive world space
        let ev_target = state
            .apply(Command::CreateStandaloneCard {
                title_or_excerpt: "远处目标节点".to_owned(),
                note_markdown: String::new(),
                tags: Vec::new(),
                mindmap: Some(MindMapInsertSpec {
                    parent_id: Some(root_id),
                    x: -2400.0,
                    y: 1850.0,
                }),
                now_ms: 3,
            })
            .unwrap();
        let target_card_id = match &ev_target[0] {
            DomainEvent::CardCreated(c) => c.id,
            _ => unreachable!(),
        };
        let target_id = match &ev_target[1] {
            DomainEvent::MindMapNodeCreated(n) => n.id,
            _ => unreachable!(),
        };

        let forest = ForestIndex::rebuild(state.snapshot());
        let links = LinkIndex::rebuild(state.snapshot());
        let empty_region_tex = HashMap::new();
        let empty_doc_exists = HashMap::new();
        let empty_page_tex = HashMap::new();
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
            selected_card_id: Some(target_card_id),
            selected_node_id: Some(target_id),
            focus_mindmap_node_request: Some(target_id),
            focus_sidebar_card_request: None,
            can_undo: false,
            can_redo: false,
            backend_status: "hayro",
            status_message: None,
            status_undoable: false,
        };

        let mut local = UiLocalState::new();
        // Start hoisted on unrelated branch_a and zoomed way out to 0.35 (< 0.8)
        local.hoist_root_node_id = Some(branch_a_id);
        local.canvas_zoom = 0.35;

        let canvas_w = 800.0;
        let canvas_h = 600.0;
        let screen_rect = Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(canvas_w, canvas_h),
        ));
        let mut intents = Vec::new();
        let out = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(1.0),
                ..Default::default()
            },
            |ui| {
                render_mindmap_pane(ui, &vm, &mut local, &mut intents);
            },
        );
        out.drop_without_applying_deltas();

        assert!(
            local.hoist_root_node_id.is_none(),
            "locating a node outside the hoisted branch must automatically exit hoist mode"
        );
        assert!(
            (local.canvas_zoom - LOCATE_NODE_RESTORE_ZOOM).abs() < 1e-5,
            "zoom < 0.8 must be restored to 1.0, got {}",
            local.canvas_zoom
        );
        assert!(
            local
                .mindmap_node_pulse
                .is_some_and(|(id, _)| id == target_id),
            "locating a node must trigger mindmap_node_pulse for target_id"
        );

        // Verify the target node's world center projects directly to canvas center
        let target_card = state.snapshot().cards.get(&target_card_id).unwrap();
        let (w, h) =
            compute_mindmap_node_total_size(target_card, None, local.show_node_notes, false);
        let projected_center = world_to_screen(
            egui::pos2(0.0, 0.0),
            local.pan_offset,
            local.canvas_zoom,
            -2400.0 + w * 0.5,
            1850.0 + h * 0.5,
        );
        assert!(
            (projected_center.x - canvas_w * 0.5).abs() < 1.0
                && (projected_center.y - canvas_h * 0.5).abs() < 1.0,
            "target node must be centered in canvas ({}, {}), got {projected_center:?}",
            canvas_w * 0.5,
            canvas_h * 0.5
        );
    }

    #[test]
    fn mindmap_tag_filter_popover_toggles_tags_and_resets_to_all() {
        fn collect_texts(shapes: &[egui::epaint::ClippedShape]) -> Vec<(String, egui::Pos2)> {
            fn walk(shape: &egui::Shape, out: &mut Vec<(String, egui::Pos2)>) {
                match shape {
                    egui::Shape::Text(t) => {
                        let rect = t.visual_bounding_rect();
                        out.push((t.galley.text().to_owned(), rect.center()));
                    }
                    egui::Shape::Vec(v) => {
                        for s in v {
                            walk(s, out);
                        }
                    }
                    _ => {}
                }
            }
            let mut out = Vec::new();
            for clipped in shapes {
                walk(&clipped.shape, &mut out);
            }
            out
        }

        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::empty());

        let mut state = WorkspaceState::new();
        let ev_a = state
            .apply(Command::CreateStandaloneCard {
                title_or_excerpt: "卡片A".to_owned(),
                note_markdown: String::new(),
                tags: vec!["rust".to_owned()],
                mindmap: Some(MindMapInsertSpec {
                    parent_id: None,
                    x: 80.0,
                    y: 80.0,
                }),
                now_ms: 1,
            })
            .unwrap();
        let node_a = match &ev_a[1] {
            DomainEvent::MindMapNodeCreated(n) => n.id,
            _ => unreachable!(),
        };
        let _ev_b = state
            .apply(Command::CreateStandaloneCard {
                title_or_excerpt: "卡片B".to_owned(),
                note_markdown: String::new(),
                tags: vec!["ui".to_owned()],
                mindmap: Some(MindMapInsertSpec {
                    parent_id: Some(node_a),
                    x: 360.0,
                    y: 80.0,
                }),
                now_ms: 2,
            })
            .unwrap();

        let forest = ForestIndex::rebuild(state.snapshot());
        let links = LinkIndex::rebuild(state.snapshot());
        let empty_region_tex = HashMap::new();
        let empty_doc_exists = HashMap::new();
        let empty_page_tex = HashMap::new();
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

        let mut local = UiLocalState::new();
        let screen_rect = Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(900.0, 640.0),
        ));

        let run_frame = |raw_input: egui::RawInput, local: &mut UiLocalState| {
            let mut intents = Vec::new();
            let out = ctx.run_ui(raw_input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    render_mindmap_pane(ui, &vm, local, &mut intents);
                });
            });
            let texts = collect_texts(&out.shapes);
            out.drop_without_applying_deltas();
            texts
        };

        let click_at = |pos: egui::Pos2, t: f64, local: &mut UiLocalState| {
            let _ = run_frame(
                egui::RawInput {
                    screen_rect,
                    time: Some(t),
                    events: vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed: true,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                    ..Default::default()
                },
                local,
            );
            run_frame(
                egui::RawInput {
                    screen_rect,
                    time: Some(t + 0.03),
                    events: vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed: false,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                    ..Default::default()
                },
                local,
            )
        };

        // 1. Warm-up frames -> locate "标签" button in bottom pill and click it
        let _ = run_frame(
            egui::RawInput {
                screen_rect,
                time: Some(0.05),
                ..Default::default()
            },
            &mut local,
        );
        let warm_texts = run_frame(
            egui::RawInput {
                screen_rect,
                time: Some(0.10),
                ..Default::default()
            },
            &mut local,
        );
        let tag_btn_pos = warm_texts
            .iter()
            .find(|(t, _)| t == "标签")
            .map(|(_, pos)| *pos)
            .unwrap_or_else(|| panic!("bottom pill must render 标签 button, got: {warm_texts:?}"));

        let _ = click_at(tag_btn_pos, 0.2, &mut local);
        assert!(
            local.tag_filter_popover_open,
            "clicking 标签 button must open tag filter popover"
        );

        // 2. Render frames with popover open -> locate "rust" chip and click it
        let _ = run_frame(
            egui::RawInput {
                screen_rect,
                time: Some(0.30),
                ..Default::default()
            },
            &mut local,
        );
        let pop_texts = run_frame(
            egui::RawInput {
                screen_rect,
                time: Some(0.35),
                ..Default::default()
            },
            &mut local,
        );
        let rust_chip_pos = pop_texts
            .iter()
            .find(|(t, _)| t == "rust")
            .map(|(_, pos)| *pos)
            .unwrap_or_else(|| panic!("tag filter popover must list rust tag, got: {pop_texts:?}"));

        let _ = click_at(rust_chip_pos, 0.45, &mut local);
        assert!(local.active_tag_filter.contains("rust"));
        assert_eq!(local.active_tag_filter.len(), 1);

        // 3. Render with active tag filter -> click "全部显示" to reset
        let active_texts = run_frame(
            egui::RawInput {
                screen_rect,
                time: Some(0.60),
                ..Default::default()
            },
            &mut local,
        );
        assert!(
            active_texts.iter().any(|(t, _)| t == "标签 (1)"),
            "bottom pill must show active filter count 标签 (1), got: {active_texts:?}"
        );
        let reset_pos = active_texts
            .iter()
            .find(|(t, _)| t == "全部显示")
            .map(|(_, pos)| *pos)
            .unwrap_or_else(|| {
                panic!(
                    "tag filter popover must render 全部显示 reset button, got: {active_texts:?}"
                )
            });

        let _ = click_at(reset_pos, 0.70, &mut local);
        assert!(
            local.active_tag_filter.is_empty(),
            "clicking 全部显示 must clear active_tag_filter"
        );
    }

    #[test]
    fn mindmap_spatial_grid_tracks_0_5_screen_visible_cards_for_vram_eviction() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::empty());

        let mut state = WorkspaceState::new();
        let make_node = |state: &mut WorkspaceState, title: &str, x: f32, y: f32, now_ms: i64| {
            let ev = state
                .apply(Command::CreateStandaloneCard {
                    title_or_excerpt: title.to_owned(),
                    note_markdown: String::new(),
                    tags: Vec::new(),
                    mindmap: Some(MindMapInsertSpec {
                        parent_id: None,
                        x,
                        y,
                    }),
                    now_ms,
                })
                .unwrap();
            let card_id = match &ev[0] {
                DomainEvent::CardCreated(c) => c.id,
                _ => unreachable!(),
            };
            let node_id = match &ev[1] {
                DomainEvent::MindMapNodeCreated(n) => n.id,
                _ => unreachable!(),
            };
            (card_id, node_id)
        };

        // Viewport is 800x600 at pan=(0,0), zoom=1.0 -> world [0, 800] x [0, 600].
        // 0.5-screen expanded frustum is [-400, 1200] x [-300, 900].
        let (inside_card, inside_node) = make_node(&mut state, "视口内卡片", 100.0, 100.0, 1);
        let (margin_card, _margin_node) = make_node(&mut state, "半屏边距内卡片", 1000.0, 200.0, 2);
        let (far_card, _far_node) = make_node(&mut state, "视口外远端卡片", 3000.0, 2500.0, 3);
        let (selected_far_card, _selected_far_node) =
            make_node(&mut state, "选中远端卡片", -3500.0, -2500.0, 4);

        let forest = ForestIndex::rebuild(state.snapshot());
        let links = LinkIndex::rebuild(state.snapshot());
        let empty_region_tex = HashMap::new();
        let empty_doc_exists = HashMap::new();
        let empty_page_tex = HashMap::new();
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
            selected_card_id: Some(selected_far_card),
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
        local.pan_offset = egui::vec2(0.0, 0.0);
        local.canvas_zoom = 1.0;

        let screen_rect = Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(800.0, 600.0),
        ));
        let mut intents = Vec::new();
        let out = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(1.0),
                ..Default::default()
            },
            |ui| {
                render_mindmap_pane(ui, &vm, &mut local, &mut intents);
            },
        );
        out.drop_without_applying_deltas();

        assert_eq!(local.mindmap_spatial_grid.len(), 4);
        assert!(
            local
                .mindmap_spatial_grid
                .query_point(150.0, 120.0)
                .contains(&inside_node),
            "SpatialGrid query_point must hit inside_node in O(1)"
        );
        assert!(
            local.visible_mindmap_card_ids.contains(&inside_card),
            "card inside viewport must be tracked for VRAM retention"
        );
        assert!(
            local.visible_mindmap_card_ids.contains(&margin_card),
            "card within 0.5-screen margin must be tracked for VRAM retention"
        );
        assert!(
            local.visible_mindmap_card_ids.contains(&selected_far_card),
            "vm.selected_card_id must always be retained in visible_mindmap_card_ids"
        );
        assert!(
            !local.visible_mindmap_card_ids.contains(&far_card),
            "card outside 0.5-screen margin must be excluded to trigger VRAM eviction"
        );
    }
}
