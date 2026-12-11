//! Infinite-canvas camera constants, locate-node planning, and frustum culling helpers.

use gloss_core::{MindMapNodeId, WorkspaceSnapshot};

use crate::forest::ForestIndex;
use crate::layout::NodeSize;

/// Minimum allowed zoom scale on the infinite mind map canvas.
pub const INFINITE_CANVAS_MIN_ZOOM: f32 = 0.15;

/// Maximum allowed zoom scale on the infinite mind map canvas.
pub const INFINITE_CANVAS_MAX_ZOOM: f32 = 4.0;

/// Minimum zoom threshold below which locating a node automatically restores zoom.
pub const LOCATE_NODE_MIN_ZOOM: f32 = 0.8;

/// Target zoom scale restored when locating a node from a zoom level below [`LOCATE_NODE_MIN_ZOOM`].
pub const LOCATE_NODE_RESTORE_ZOOM: f32 = 1.0;

/// Pure deterministic plan for revealing and centering a target mind map node in the viewport.
#[derive(Debug, Clone, PartialEq)]
pub struct LocateNodePlan {
    /// Strict ancestors of the target node whose `collapsed` flag is currently `true`,
    /// ordered top-down from the highest collapsed ancestor to the immediate parent.
    pub collapsed_ancestors_to_expand: Vec<MindMapNodeId>,
    /// `true` when the canvas is currently hoisted to a branch that does not contain the target
    /// node (i.e. `hoist_root_id` is `Some(hoist_id)`, `target_node_id != hoist_id`, and
    /// `hoist_id` is not an ancestor of `target_node_id`).
    pub should_exit_hoist: bool,
    /// Target camera pan X offset so the target node's world center lands at `canvas_width * 0.5`.
    pub target_pan_x: f32,
    /// Target camera pan Y offset so the target node's world center lands at `canvas_height * 0.5`.
    pub target_pan_y: f32,
    /// Target camera zoom scale after applying [`LOCATE_NODE_MIN_ZOOM`] / [`LOCATE_NODE_RESTORE_ZOOM`]
    /// restoration and clamping to `[INFINITE_CANVAS_MIN_ZOOM, INFINITE_CANVAS_MAX_ZOOM]`.
    pub target_zoom: f32,
}

/// Computes a [`LocateNodePlan`] to reveal and center `target_node_id` on an infinite canvas.
///
/// Returns `None` if `target_node_id` is not present in `snapshot.mindmap_nodes`.
///
/// Screen projection follows `screen = canvas_origin + world * zoom + pan`, so the returned
/// `(target_pan_x, target_pan_y, target_zoom)` places the node's world center
/// `(node.x + node_size.width * 0.5, node.y + node_size.height * 0.5)` at
/// `(canvas_width * 0.5, canvas_height * 0.5)`.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn compute_locate_node_plan(
    snapshot: &WorkspaceSnapshot,
    forest: &ForestIndex,
    target_node_id: MindMapNodeId,
    hoist_root_id: Option<MindMapNodeId>,
    node_size: NodeSize,
    canvas_width: f32,
    canvas_height: f32,
    current_zoom: f32,
) -> Option<LocateNodePlan> {
    let node = snapshot.mindmap_nodes.get(&target_node_id)?;

    let collapsed_ancestors_to_expand = forest
        .ancestor_chain(target_node_id)
        .into_iter()
        .filter(|ancestor_id| {
            snapshot
                .mindmap_nodes
                .get(ancestor_id)
                .is_some_and(|ancestor| ancestor.collapsed)
        })
        .collect();

    let should_exit_hoist =
        hoist_root_id.is_some_and(|hoist_id| !forest.is_in_subtree(hoist_id, target_node_id));

    let target_zoom = if !current_zoom.is_finite() || current_zoom < LOCATE_NODE_MIN_ZOOM {
        LOCATE_NODE_RESTORE_ZOOM
    } else {
        current_zoom.clamp(INFINITE_CANVAS_MIN_ZOOM, INFINITE_CANVAS_MAX_ZOOM)
    };

    let center_x = node.x + node_size.width * 0.5;
    let center_y = node.y + node_size.height * 0.5;
    let target_pan_x = canvas_width * 0.5 - center_x * target_zoom;
    let target_pan_y = canvas_height * 0.5 - center_y * target_zoom;

    Some(LocateNodePlan {
        collapsed_ancestors_to_expand,
        should_exit_hoist,
        target_pan_x,
        target_pan_y,
        target_zoom,
    })
}

/// Returns `true` if the axis-aligned world-space rectangle `(x, y, width, height)` intersects
/// (including touching edges) the world-space viewport `[vp_min_x, vp_max_x] x [vp_min_y, vp_max_y]`.
///
/// Returns `false` if any input coordinate or dimension is `NaN`.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn rect_intersects_world_viewport(
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    vp_min_x: f32,
    vp_min_y: f32,
    vp_max_x: f32,
    vp_max_y: f32,
) -> bool {
    if x.is_nan()
        || y.is_nan()
        || width.is_nan()
        || height.is_nan()
        || vp_min_x.is_nan()
        || vp_min_y.is_nan()
        || vp_max_x.is_nan()
        || vp_max_y.is_nan()
    {
        return false;
    }

    let rect_min_x = x.min(x + width);
    let rect_max_x = x.max(x + width);
    let rect_min_y = y.min(y + height);
    let rect_max_y = y.max(y + height);

    let v_min_x = vp_min_x.min(vp_max_x);
    let v_max_x = vp_min_x.max(vp_max_x);
    let v_min_y = vp_min_y.min(vp_max_y);
    let v_max_y = vp_min_y.max(vp_max_y);

    rect_max_x >= v_min_x && rect_min_x <= v_max_x && rect_max_y >= v_min_y && rect_min_y <= v_max_y
}

/// Returns `true` if the conservative axis-aligned bounding box of the cubic Bézier curve's
/// control points `(p0, p1, p2, p3)` intersects the world-space viewport
/// `[vp_min_x, vp_max_x] x [vp_min_y, vp_max_y]`.
///
/// Because every point on a cubic Bézier curve lies within the convex hull of its control points,
/// this AABB test is fast, conservative, and has zero false negatives. Returns `false` if any
/// input coordinate is `NaN`.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn cubic_bezier_aabb_intersects_viewport(
    p0: (f32, f32),
    p1: (f32, f32),
    p2: (f32, f32),
    p3: (f32, f32),
    vp_min_x: f32,
    vp_min_y: f32,
    vp_max_x: f32,
    vp_max_y: f32,
) -> bool {
    if p0.0.is_nan()
        || p0.1.is_nan()
        || p1.0.is_nan()
        || p1.1.is_nan()
        || p2.0.is_nan()
        || p2.1.is_nan()
        || p3.0.is_nan()
        || p3.1.is_nan()
        || vp_min_x.is_nan()
        || vp_min_y.is_nan()
        || vp_max_x.is_nan()
        || vp_max_y.is_nan()
    {
        return false;
    }

    let min_x = p0.0.min(p1.0).min(p2.0).min(p3.0);
    let max_x = p0.0.max(p1.0).max(p2.0).max(p3.0);
    let min_y = p0.1.min(p1.1).min(p2.1).min(p3.1);
    let max_y = p0.1.max(p1.1).max(p2.1).max(p3.1);

    let v_min_x = vp_min_x.min(vp_max_x);
    let v_max_x = vp_min_x.max(vp_max_x);
    let v_min_y = vp_min_y.min(vp_max_y);
    let v_max_y = vp_min_y.max(vp_max_y);

    max_x >= v_min_x && min_x <= v_max_x && max_y >= v_min_y && min_y <= v_max_y
}

#[cfg(test)]
mod tests {
    use gloss_core::{Command, DomainEvent, WorkspaceState};

    use super::*;

    fn add_node(
        state: &mut WorkspaceState,
        forest: &mut ForestIndex,
        parent_id: Option<MindMapNodeId>,
        x: f32,
        y: f32,
        order_index: i32,
        now_ms: i64,
    ) -> MindMapNodeId {
        let card_events = state
            .apply(Command::CreateStandaloneCard {
                title_or_excerpt: format!("Node {now_ms}"),
                note_markdown: String::new(),
                tags: Vec::new(),
                mindmap: None,
                now_ms,
            })
            .unwrap();
        let card_id = match &card_events[0] {
            DomainEvent::CardCreated(card) => card.id,
            other => panic!("expected CardCreated, got {other:?}"),
        };
        let events = state
            .apply(Command::AddCardToMindMap {
                card_id,
                parent_id,
                x,
                y,
                order_index,
            })
            .unwrap();
        for ev in &events {
            forest.apply_event(ev, state.snapshot());
        }
        match &events[0] {
            DomainEvent::MindMapNodeCreated(node) => node.id,
            other => panic!("expected MindMapNodeCreated, got {other:?}"),
        }
    }

    fn toggle_collapse(
        state: &mut WorkspaceState,
        forest: &mut ForestIndex,
        node_id: MindMapNodeId,
    ) {
        let events = state
            .apply(Command::ToggleMindMapNodeCollapse { node_id })
            .unwrap();
        for ev in &events {
            forest.apply_event(ev, state.snapshot());
        }
    }

    #[test]
    fn compute_locate_node_plan_expands_collapsed_ancestors_exits_other_hoist_and_centers_camera() {
        let mut state = WorkspaceState::new();
        let mut forest = ForestIndex::new();

        // Build deep chain: root -> mid_a -> mid_b -> target, plus unrelated sibling branch.
        let root = add_node(&mut state, &mut forest, None, 0.0, 0.0, 0, 1);
        let mid_a = add_node(&mut state, &mut forest, Some(root), 300.0, 40.0, 0, 2);
        let mid_b = add_node(&mut state, &mut forest, Some(mid_a), 620.0, 120.0, 0, 3);
        let target = add_node(&mut state, &mut forest, Some(mid_b), 980.0, -240.0, 0, 4);
        let other_branch = add_node(&mut state, &mut forest, Some(root), 300.0, 400.0, 1, 5);

        // Collapse two ancestors (root and mid_b), leaving mid_a expanded.
        // Also collapse target itself to verify strict-ancestor filtering excludes target.
        toggle_collapse(&mut state, &mut forest, root);
        toggle_collapse(&mut state, &mut forest, mid_b);
        toggle_collapse(&mut state, &mut forest, target);

        let node_size = NodeSize::new(220.0, 72.0);
        let canvas_w = 1280.0;
        let canvas_h = 720.0;

        // Case 1: hoisted to unrelated sibling branch, zoomed out to 0.4 (< 0.8 -> restores to 1.0).
        let plan = compute_locate_node_plan(
            state.snapshot(),
            &forest,
            target,
            Some(other_branch),
            node_size,
            canvas_w,
            canvas_h,
            0.4,
        )
        .expect("target node exists");

        assert_eq!(plan.collapsed_ancestors_to_expand, vec![root, mid_b]);
        assert!(plan.should_exit_hoist);
        assert!((plan.target_zoom - LOCATE_NODE_RESTORE_ZOOM).abs() <= 1e-6);

        let world_center_x = 980.0 + node_size.width * 0.5;
        let world_center_y = -240.0 + node_size.height * 0.5;
        let projected_x = world_center_x * plan.target_zoom + plan.target_pan_x;
        let projected_y = world_center_y * plan.target_zoom + plan.target_pan_y;
        assert!(
            (projected_x - canvas_w * 0.5).abs() <= 1e-3,
            "expected projected_x={}, got {projected_x}",
            canvas_w * 0.5
        );
        assert!(
            (projected_y - canvas_h * 0.5).abs() <= 1e-3,
            "expected projected_y={}, got {projected_y}",
            canvas_h * 0.5
        );

        // Case 2: hoisted to an ancestor (mid_a) with zoom 1.5 (>= 0.8 -> keeps 1.5, stays hoisted).
        let plan_ancestor_hoist = compute_locate_node_plan(
            state.snapshot(),
            &forest,
            target,
            Some(mid_a),
            node_size,
            canvas_w,
            canvas_h,
            1.5,
        )
        .expect("target node exists");

        assert_eq!(
            plan_ancestor_hoist.collapsed_ancestors_to_expand,
            vec![root, mid_b]
        );
        assert!(!plan_ancestor_hoist.should_exit_hoist);
        assert!((plan_ancestor_hoist.target_zoom - 1.5).abs() <= 1e-6);

        let projected_x2 =
            world_center_x * plan_ancestor_hoist.target_zoom + plan_ancestor_hoist.target_pan_x;
        let projected_y2 =
            world_center_y * plan_ancestor_hoist.target_zoom + plan_ancestor_hoist.target_pan_y;
        assert!((projected_x2 - canvas_w * 0.5).abs() <= 1e-3);
        assert!((projected_y2 - canvas_h * 0.5).abs() <= 1e-3);

        // Case 3: hoisted directly to target itself -> should_exit_hoist == false.
        let plan_self_hoist = compute_locate_node_plan(
            state.snapshot(),
            &forest,
            target,
            Some(target),
            node_size,
            canvas_w,
            canvas_h,
            6.0, // > INFINITE_CANVAS_MAX_ZOOM -> clamped to 4.0
        )
        .expect("target node exists");
        assert!(!plan_self_hoist.should_exit_hoist);
        assert!((plan_self_hoist.target_zoom - INFINITE_CANVAS_MAX_ZOOM).abs() <= 1e-6);

        // Case 4: non-finite zoom restores to 1.0, and missing node returns None.
        let plan_nan_zoom = compute_locate_node_plan(
            state.snapshot(),
            &forest,
            target,
            None,
            node_size,
            canvas_w,
            canvas_h,
            f32::NAN,
        )
        .expect("target node exists");
        assert!(!plan_nan_zoom.should_exit_hoist);
        assert!((plan_nan_zoom.target_zoom - LOCATE_NODE_RESTORE_ZOOM).abs() <= 1e-6);

        assert_eq!(
            compute_locate_node_plan(
                state.snapshot(),
                &forest,
                MindMapNodeId::new(),
                None,
                node_size,
                canvas_w,
                canvas_h,
                1.0,
            ),
            None
        );
    }

    #[test]
    fn frustum_culling_rect_and_bezier_helpers_accuracy() {
        let (vp_min_x, vp_min_y, vp_max_x, vp_max_y) = (-100.0, -50.0, 500.0, 350.0);

        // Rect completely inside viewport.
        assert!(rect_intersects_world_viewport(
            10.0, 20.0, 120.0, 60.0, vp_min_x, vp_min_y, vp_max_x, vp_max_y
        ));
        // Rect partially overlapping top-left corner.
        assert!(rect_intersects_world_viewport(
            -150.0, -80.0, 80.0, 50.0, vp_min_x, vp_min_y, vp_max_x, vp_max_y
        ));
        // Rect touching right edge (conservative: counts as intersecting).
        assert!(rect_intersects_world_viewport(
            500.0, 0.0, 100.0, 50.0, vp_min_x, vp_min_y, vp_max_x, vp_max_y
        ));
        // Rect completely enclosing viewport.
        assert!(rect_intersects_world_viewport(
            -1000.0, -1000.0, 3000.0, 3000.0, vp_min_x, vp_min_y, vp_max_x, vp_max_y
        ));
        // Rect strictly outside on each of the 4 sides.
        assert!(!rect_intersects_world_viewport(
            -300.0, 0.0, 199.0, 50.0, vp_min_x, vp_min_y, vp_max_x, vp_max_y
        ));
        assert!(!rect_intersects_world_viewport(
            501.0, 0.0, 100.0, 50.0, vp_min_x, vp_min_y, vp_max_x, vp_max_y
        ));
        assert!(!rect_intersects_world_viewport(
            0.0, -200.0, 100.0, 149.0, vp_min_x, vp_min_y, vp_max_x, vp_max_y
        ));
        assert!(!rect_intersects_world_viewport(
            0.0, 351.0, 100.0, 50.0, vp_min_x, vp_min_y, vp_max_x, vp_max_y
        ));
        // NaN inputs return false.
        assert!(!rect_intersects_world_viewport(
            f32::NAN,
            0.0,
            100.0,
            50.0,
            vp_min_x,
            vp_min_y,
            vp_max_x,
            vp_max_y
        ));

        // Bézier curve whose endpoints are outside left/right, crossing straight through viewport.
        assert!(cubic_bezier_aabb_intersects_viewport(
            (-300.0, 100.0),
            (-150.0, 100.0),
            (650.0, 100.0),
            (800.0, 100.0),
            vp_min_x,
            vp_min_y,
            vp_max_x,
            vp_max_y,
        ));
        // Bézier curve whose endpoints are both above viewport, but control points dip into viewport.
        assert!(cubic_bezier_aabb_intersects_viewport(
            (0.0, -200.0),
            (100.0, 100.0),
            (200.0, 100.0),
            (300.0, -200.0),
            vp_min_x,
            vp_min_y,
            vp_max_x,
            vp_max_y,
        ));
        // Bézier curve completely outside (far right).
        assert!(!cubic_bezier_aabb_intersects_viewport(
            (600.0, 0.0),
            (700.0, 100.0),
            (800.0, 200.0),
            (900.0, 300.0),
            vp_min_x,
            vp_min_y,
            vp_max_x,
            vp_max_y,
        ));
        // Bézier curve completely above viewport.
        assert!(!cubic_bezier_aabb_intersects_viewport(
            (-50.0, -300.0),
            (100.0, -100.0),
            (250.0, -150.0),
            (400.0, -60.0),
            vp_min_x,
            vp_min_y,
            vp_max_x,
            vp_max_y,
        ));
        // NaN control point returns false.
        assert!(!cubic_bezier_aabb_intersects_viewport(
            (0.0, 0.0),
            (f32::NAN, 0.0),
            (100.0, 100.0),
            (200.0, 200.0),
            vp_min_x,
            vp_min_y,
            vp_max_x,
            vp_max_y,
        ));
    }
}
