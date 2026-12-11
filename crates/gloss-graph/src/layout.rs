//! Deterministic non-overlapping horizontal tidy layout for mind map forests.

use std::collections::{HashMap, HashSet};

use gloss_core::{MindMapNodeId, WorkspaceSnapshot};

use crate::forest::ForestIndex;

/// Spacing and node-dimension configuration for mind map forest layout.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayoutConfig {
    /// Width of each mind map node card in canvas coordinates.
    pub node_width: f32,
    /// Height of each mind map node card in canvas coordinates.
    pub node_height: f32,
    /// Horizontal gap between a parent's right edge and its children's left edge.
    pub horizontal_gap: f32,
    /// Vertical gap between sibling subtrees within the same tree.
    pub vertical_gap: f32,
    /// Vertical gap between distinct root trees in the forest.
    pub tree_gap: f32,
    /// X coordinate of root nodes (top-left of node bounding box).
    pub origin_x: f32,
    /// Y coordinate of the top of the first tree's bounding band.
    pub origin_y: f32,
}

impl Default for LayoutConfig {
    fn default() -> Self {
        Self {
            node_width: 220.0,
            node_height: 72.0,
            horizontal_gap: 64.0,
            vertical_gap: 24.0,
            tree_gap: 48.0,
            origin_x: 0.0,
            origin_y: 0.0,
        }
    }
}

/// Measured canvas bounding-box dimensions of a single mind map node card.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NodeSize {
    /// Width of the node card in canvas coordinates (`>= 1.0`).
    pub width: f32,
    /// Height of the node card in canvas coordinates (`>= 1.0`).
    pub height: f32,
}

impl NodeSize {
    /// Creates a `NodeSize`, clamping non-finite or `< 1.0` dimensions to `1.0`.
    #[must_use]
    pub fn new(width: f32, height: f32) -> Self {
        Self {
            width: sanitize_dimension(width),
            height: sanitize_dimension(height),
        }
    }
}

fn sanitize_dimension(value: f32) -> f32 {
    if value.is_finite() && value >= 1.0 {
        value
    } else {
        1.0
    }
}

fn resolve_node_size(
    node_id: MindMapNodeId,
    node_sizes: &HashMap<MindMapNodeId, NodeSize>,
    config: &LayoutConfig,
) -> NodeSize {
    node_sizes.get(&node_id).map_or_else(
        || NodeSize::new(config.node_width, config.node_height),
        |size| NodeSize::new(size.width, size.height),
    )
}

struct PreorderEntry {
    id: MindMapNodeId,
    depth: usize,
    width: f64,
    height: f64,
    children: Vec<MindMapNodeId>,
}

/// Computes a deterministic, non-overlapping horizontal tidy layout for all trees in `forest`
/// using uniform `(config.node_width, config.node_height)` bounding boxes.
///
/// Allocates full-tree leaf-slot vertical bands bottom-up and assigns positions iteratively in
/// deterministic `(order_index, node_id)` DFS pre-order. All returned coordinates `(x, y)`
/// represent top-left corners of `(config.node_width, config.node_height)` bounding boxes with
/// zero pairwise overlap across both collapsed and expanded states.
#[must_use]
pub fn compute_forest_layout(
    snapshot: &WorkspaceSnapshot,
    forest: &ForestIndex,
    config: &LayoutConfig,
) -> Vec<(MindMapNodeId, f32, f32)> {
    compute_forest_layout_with_sizes(snapshot, forest, config, &HashMap::new())
}

/// Computes a deterministic, non-overlapping horizontal tidy layout for all trees in `forest`
/// using per-node measured bounding boxes from `node_sizes`.
///
/// Nodes absent from `node_sizes` fall back to `(config.node_width, config.node_height)`.
/// Computes true bottom-up subtree heights, centers internal nodes on the vertical midpoint
/// between their first and last child's vertical centers, and assigns dynamic per-depth column X
/// coordinates within each tree based on the widest node at each depth.
#[must_use]
pub fn compute_forest_layout_with_sizes(
    snapshot: &WorkspaceSnapshot,
    forest: &ForestIndex,
    config: &LayoutConfig,
    node_sizes: &HashMap<MindMapNodeId, NodeSize>,
) -> Vec<(MindMapNodeId, f32, f32)> {
    let mut visited = HashSet::new();
    let mut tree_entries: Vec<Vec<PreorderEntry>> = Vec::new();

    for &root_id in forest.roots() {
        if !snapshot.mindmap_nodes.contains_key(&root_id) || !visited.insert(root_id) {
            continue;
        }
        let mut entries = Vec::new();
        let mut stack = vec![(root_id, 0usize)];

        while let Some((node_id, depth)) = stack.pop() {
            let mut filtered_children = Vec::new();
            for &child_id in forest.children(node_id) {
                if snapshot.mindmap_nodes.contains_key(&child_id) && visited.insert(child_id) {
                    filtered_children.push(child_id);
                }
            }
            for &child_id in filtered_children.iter().rev() {
                stack.push((child_id, depth + 1));
            }
            let size = resolve_node_size(node_id, node_sizes, config);
            entries.push(PreorderEntry {
                id: node_id,
                depth,
                width: f64::from(size.width),
                height: f64::from(size.height),
                children: filtered_children,
            });
        }

        tree_entries.push(entries);
    }

    if tree_entries.is_empty() {
        return Vec::new();
    }

    let total_nodes: usize = tree_entries.iter().map(Vec::len).sum();
    let h_gap = f64::from(config.horizontal_gap.max(0.0));
    let v_gap = f64::from(config.vertical_gap.max(0.0));
    let tree_gap = f64::from(config.tree_gap.max(0.0));
    let origin_x = f64::from(config.origin_x);

    let mut node_heights: HashMap<MindMapNodeId, f64> = HashMap::with_capacity(total_nodes);
    let mut subtree_heights: HashMap<MindMapNodeId, f64> = HashMap::with_capacity(total_nodes);
    let mut band_tops: HashMap<MindMapNodeId, f64> = HashMap::with_capacity(total_nodes);
    let mut y_coords: HashMap<MindMapNodeId, f64> = HashMap::with_capacity(total_nodes);
    let mut result = Vec::with_capacity(total_nodes);

    let mut tree_cursor_y = f64::from(config.origin_y);

    for entries in &tree_entries {
        for entry in entries {
            node_heights.insert(entry.id, entry.height);
        }

        // Pass 1 (bottom-up): compute true subtree vertical band heights.
        for entry in entries.iter().rev() {
            let height = if entry.children.is_empty() {
                entry.height
            } else {
                let mut children_sum = 0.0f64;
                for (idx, child_id) in entry.children.iter().enumerate() {
                    if idx > 0 {
                        children_sum += v_gap;
                    }
                    children_sum += subtree_heights[child_id];
                }
                children_sum.max(entry.height)
            };
            subtree_heights.insert(entry.id, height);
        }

        let root_id = entries[0].id;
        let tree_height = subtree_heights[&root_id];
        band_tops.insert(root_id, tree_cursor_y);

        // Pass 2 (top-down): partition vertical bands across children.
        for entry in entries {
            if entry.children.is_empty() {
                continue;
            }
            let parent_band_top = band_tops[&entry.id];
            let parent_height = subtree_heights[&entry.id];
            let mut children_sum = 0.0f64;
            for (idx, child_id) in entry.children.iter().enumerate() {
                if idx > 0 {
                    children_sum += v_gap;
                }
                children_sum += subtree_heights[child_id];
            }
            let center_offset = ((parent_height - children_sum) * 0.5).max(0.0);
            let mut child_cursor_y = parent_band_top + center_offset;
            for child_id in &entry.children {
                band_tops.insert(*child_id, child_cursor_y);
                child_cursor_y += subtree_heights[child_id] + v_gap;
            }
        }

        // Pass 3 (bottom-up): place leaves at band top and parents centered on first/last child centers.
        for entry in entries.iter().rev() {
            let y = if entry.children.is_empty() {
                band_tops[&entry.id]
            } else {
                let first_id = entry.children[0];
                let last_id = entry.children[entry.children.len() - 1];
                let first_center = y_coords[&first_id] + node_heights[&first_id] * 0.5;
                let last_center = y_coords[&last_id] + node_heights[&last_id] * 0.5;
                let ideal_y = 0.5 * (first_center + last_center) - entry.height * 0.5;
                let band_top = band_tops[&entry.id];
                let band_max_y =
                    (band_top + subtree_heights[&entry.id] - entry.height).max(band_top);
                ideal_y.clamp(band_top, band_max_y)
            };
            y_coords.insert(entry.id, y);
        }

        // Pass 4 (dynamic column X per depth within each tree, deterministic DFS pre-order).
        let max_depth = entries.iter().map(|entry| entry.depth).max().unwrap_or(0);
        let mut max_width_at_depth = vec![0.0f64; max_depth + 1];
        for entry in entries {
            if entry.width > max_width_at_depth[entry.depth] {
                max_width_at_depth[entry.depth] = entry.width;
            }
        }

        let mut col_x = vec![origin_x; max_depth + 1];
        for d in 0..max_depth {
            col_x[d + 1] = col_x[d] + max_width_at_depth[d] + h_gap;
        }

        for entry in entries {
            let x = col_x[entry.depth];
            let y = y_coords[&entry.id];
            result.push((entry.id, x as f32, y as f32));
        }

        tree_cursor_y += tree_height + tree_gap;
    }

    result
}

/// Suggests a clean, non-overlapping `(x, y)` coordinate for inserting a new root or child node
/// using uniform `(config.node_width, config.node_height)` bounding boxes.
///
/// - When `parent_id` is `None`, places a new root at `config.origin_x` below all existing nodes
///   separated by `config.tree_gap` (or at `(config.origin_x, config.origin_y)` if empty).
/// - When `parent_id` is `Some(pid)`, places the child to the right of `pid` by
///   `config.node_width + config.horizontal_gap`, aligned with `pid.y` for the first child or below
///   existing visible sibling subtrees with positive `config.vertical_gap`, nudged downward if
///   necessary to avoid overlapping any existing node.
#[must_use]
pub fn suggest_child_position(
    snapshot: &WorkspaceSnapshot,
    forest: &ForestIndex,
    parent_id: Option<MindMapNodeId>,
    config: &LayoutConfig,
) -> (f32, f32) {
    suggest_child_position_with_sizes(
        snapshot,
        forest,
        parent_id,
        config,
        &HashMap::new(),
        NodeSize::new(config.node_width, config.node_height),
    )
}

/// Suggests a clean, non-overlapping `(x, y)` coordinate for inserting a new root or child node
/// of size `new_node_size`, accounting for each existing node's measured size from `node_sizes`.
///
/// Existing nodes absent from `node_sizes` fall back to `(config.node_width, config.node_height)`.
#[must_use]
pub fn suggest_child_position_with_sizes(
    snapshot: &WorkspaceSnapshot,
    forest: &ForestIndex,
    parent_id: Option<MindMapNodeId>,
    config: &LayoutConfig,
    node_sizes: &HashMap<MindMapNodeId, NodeSize>,
    new_node_size: NodeSize,
) -> (f32, f32) {
    let new_size = NodeSize::new(new_node_size.width, new_node_size.height);

    let Some(pid) = parent_id.filter(|id| snapshot.mindmap_nodes.contains_key(id)) else {
        if snapshot.mindmap_nodes.is_empty() {
            return (config.origin_x, config.origin_y);
        }
        let max_bottom = snapshot
            .mindmap_nodes
            .values()
            .map(|node| {
                let size = resolve_node_size(node.id, node_sizes, config);
                node.y + size.height
            })
            .fold(f32::NEG_INFINITY, f32::max);
        let y = (max_bottom + config.tree_gap).max(config.origin_y);
        return (config.origin_x, y);
    };

    let parent_node = &snapshot.mindmap_nodes[&pid];
    let parent_size = resolve_node_size(pid, node_sizes, config);
    let child_x = parent_node.x + parent_size.width + config.horizontal_gap;

    let mut candidate_y = if forest.children(pid).is_empty() {
        parent_node.y
    } else {
        let mut max_bottom = f32::NEG_INFINITY;
        let mut visited = HashSet::new();
        visited.insert(pid);
        let mut stack: Vec<MindMapNodeId> = forest.children(pid).to_vec();

        while let Some(desc_id) = stack.pop() {
            if !visited.insert(desc_id) {
                continue;
            }
            if let Some(desc_node) = snapshot.mindmap_nodes.get(&desc_id) {
                let desc_size = resolve_node_size(desc_id, node_sizes, config);
                max_bottom = max_bottom.max(desc_node.y + desc_size.height);
                if !desc_node.collapsed {
                    for &grandchild_id in forest.children(desc_id) {
                        if !visited.contains(&grandchild_id) {
                            stack.push(grandchild_id);
                        }
                    }
                }
            }
        }

        if max_bottom.is_finite() {
            max_bottom + config.vertical_gap
        } else {
            parent_node.y
        }
    };

    // Resolve any remaining AABB overlaps against existing nodes by nudging downward.
    let safe_v_gap = config.vertical_gap.max(0.0);
    for _ in 0..=snapshot.mindmap_nodes.len() {
        let mut collided = false;
        for existing in snapshot.mindmap_nodes.values() {
            let existing_size = resolve_node_size(existing.id, node_sizes, config);
            if aabbs_overlap(
                child_x,
                candidate_y,
                new_size,
                existing.x,
                existing.y,
                existing_size,
            ) {
                let next_y = existing.y + existing_size.height + safe_v_gap;
                if next_y > candidate_y {
                    candidate_y = next_y;
                } else {
                    candidate_y += existing_size.height.max(1.0) + safe_v_gap;
                }
                collided = true;
                break;
            }
        }
        if !collided {
            break;
        }
    }

    (child_x, candidate_y)
}

fn aabbs_overlap(x1: f32, y1: f32, size1: NodeSize, x2: f32, y2: f32, size2: NodeSize) -> bool {
    x1 < x2 + size2.width
        && x2 < x1 + size1.width
        && y1 < y2 + size2.height
        && y2 < y1 + size1.height
}

#[cfg(test)]
fn boxes_overlap(x1: f32, y1: f32, x2: f32, y2: f32, width: f32, height: f32) -> bool {
    let size = NodeSize::new(width, height);
    aabbs_overlap(x1, y1, size, x2, y2, size)
}

#[cfg(test)]
mod tests {
    use gloss_core::{Command, MindMapInsertSpec, MindMapNode, WorkspaceState};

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
                title_or_excerpt: format!("Card {now_ms}"),
                note_markdown: String::new(),
                tags: Vec::new(),
                mindmap: None,
                now_ms,
            })
            .unwrap();
        let card_id = match &card_events[0] {
            gloss_core::DomainEvent::CardCreated(card) => card.id,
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
            gloss_core::DomainEvent::MindMapNodeCreated(node) => node.id,
            other => panic!("expected MindMapNodeCreated, got {other:?}"),
        }
    }

    fn assert_no_pairwise_overlap(positions: &[(MindMapNodeId, f32, f32)], config: &LayoutConfig) {
        for i in 0..positions.len() {
            let (id_a, x_a, y_a) = positions[i];
            for &(id_b, x_b, y_b) in &positions[(i + 1)..] {
                assert!(
                    !boxes_overlap(x_a, y_a, x_b, y_b, config.node_width, config.node_height),
                    "AABB overlap detected between {id_a} at ({x_a}, {y_a}) and {id_b} at ({x_b}, {y_b}) for box {}x{}",
                    config.node_width,
                    config.node_height
                );
            }
        }
    }

    #[test]
    fn compute_forest_layout_empty_and_single_node() {
        let config = LayoutConfig::default();
        let mut state = WorkspaceState::new();
        let mut forest = ForestIndex::new();

        assert!(compute_forest_layout(state.snapshot(), &forest, &config).is_empty());

        let ev = state
            .apply(Command::CreateStandaloneCard {
                title_or_excerpt: "Root".to_string(),
                note_markdown: String::new(),
                tags: Vec::new(),
                mindmap: Some(MindMapInsertSpec {
                    parent_id: None,
                    x: 999.0,
                    y: 999.0,
                }),
                now_ms: 1,
            })
            .unwrap();
        for e in &ev {
            forest.apply_event(e, state.snapshot());
        }
        let root_id = forest.roots()[0];

        let layout = compute_forest_layout(state.snapshot(), &forest, &config);
        assert_eq!(layout, vec![(root_id, config.origin_x, config.origin_y)]);
    }

    #[test]
    fn compute_forest_layout_multi_root_deep_branches_zero_overlap_and_deterministic() {
        let mut state = WorkspaceState::new();
        let mut forest = ForestIndex::new();
        let config = LayoutConfig::default();

        // Tree 1: deep and asymmetric branches
        let r1 = add_node(&mut state, &mut forest, None, 0.0, 0.0, 0, 1);
        let a = add_node(&mut state, &mut forest, Some(r1), 0.0, 0.0, 0, 2);
        let b = add_node(&mut state, &mut forest, Some(r1), 0.0, 0.0, 1, 3);
        let c = add_node(&mut state, &mut forest, Some(r1), 0.0, 0.0, 2, 4);

        let a1 = add_node(&mut state, &mut forest, Some(a), 0.0, 0.0, 0, 5);
        let a2 = add_node(&mut state, &mut forest, Some(a), 0.0, 0.0, 1, 6);
        let a3 = add_node(&mut state, &mut forest, Some(a), 0.0, 0.0, 2, 7);
        let a2a = add_node(&mut state, &mut forest, Some(a2), 0.0, 0.0, 0, 8);
        let a2b = add_node(&mut state, &mut forest, Some(a2), 0.0, 0.0, 1, 9);
        let a2b1 = add_node(&mut state, &mut forest, Some(a2b), 0.0, 0.0, 0, 10);

        let c1 = add_node(&mut state, &mut forest, Some(c), 0.0, 0.0, 0, 11);
        let c2 = add_node(&mut state, &mut forest, Some(c), 0.0, 0.0, 1, 12);

        // Tree 2: single leaf root
        let r2 = add_node(&mut state, &mut forest, None, 0.0, 0.0, 1, 13);

        // Tree 3: collapsed intermediate node with descendants
        let r3 = add_node(&mut state, &mut forest, None, 0.0, 0.0, 2, 14);
        let r3_a = add_node(&mut state, &mut forest, Some(r3), 0.0, 0.0, 0, 15);
        let r3_a1 = add_node(&mut state, &mut forest, Some(r3_a), 0.0, 0.0, 0, 16);
        let r3_a2 = add_node(&mut state, &mut forest, Some(r3_a), 0.0, 0.0, 1, 17);
        let r3_b = add_node(&mut state, &mut forest, Some(r3), 0.0, 0.0, 1, 18);

        let collapse_ev = state
            .apply(Command::ToggleMindMapNodeCollapse { node_id: r3_a })
            .unwrap();
        for ev in &collapse_ev {
            forest.apply_event(ev, state.snapshot());
        }

        let layout_first = compute_forest_layout(state.snapshot(), &forest, &config);
        let layout_second = compute_forest_layout(state.snapshot(), &forest, &config);

        assert_eq!(layout_first, layout_second);
        assert_eq!(layout_first.len(), state.snapshot().mindmap_nodes.len());
        assert_eq!(layout_first.len(), 18);

        // Deterministic DFS pre-order sequence.
        let ordered_ids: Vec<MindMapNodeId> = layout_first.iter().map(|&(id, _, _)| id).collect();
        assert_eq!(
            ordered_ids,
            vec![
                r1, a, a1, a2, a2a, a2b, a2b1, a3, b, c, c1, c2, r2, r3, r3_a, r3_a1, r3_a2, r3_b,
            ]
        );

        // Zero AABB overlap between EVERY pair of nodes (visible and collapsed descendants alike).
        assert_no_pairwise_overlap(&layout_first, &config);

        let pos_map: HashMap<MindMapNodeId, (f32, f32)> = layout_first
            .iter()
            .map(|&(id, x, y)| (id, (x, y)))
            .collect();
        let step_x = config.node_width + config.horizontal_gap;

        // Verify depth X positions.
        assert_eq!(pos_map[&r1].0, config.origin_x);
        assert_eq!(pos_map[&a].0, config.origin_x + step_x);
        assert_eq!(pos_map[&a2].0, config.origin_x + 2.0 * step_x);
        assert_eq!(pos_map[&a2b].0, config.origin_x + 3.0 * step_x);
        assert_eq!(pos_map[&a2b1].0, config.origin_x + 4.0 * step_x);

        // Verify tree_gap separation between consecutive trees.
        let tree1_nodes = [r1, a, a1, a2, a2a, a2b, a2b1, a3, b, c, c1, c2];
        let tree1_bottom = tree1_nodes
            .iter()
            .map(|id| pos_map[id].1 + config.node_height)
            .fold(f32::NEG_INFINITY, f32::max);
        assert!(pos_map[&r2].1 >= tree1_bottom + config.tree_gap - 1e-4);

        let tree2_bottom = pos_map[&r2].1 + config.node_height;
        let tree3_top = [r3, r3_a, r3_a1, r3_a2, r3_b]
            .iter()
            .map(|id| pos_map[id].1)
            .fold(f32::INFINITY, f32::min);
        assert!(tree3_top >= tree2_bottom + config.tree_gap - 1e-4);

        // Verify applying computed layout to WorkspaceState succeeds atomically.
        state
            .apply(Command::ApplyMindMapLayout {
                positions: layout_first.clone(),
            })
            .unwrap();
        for (id, x, y) in layout_first {
            let node = &state.snapshot().mindmap_nodes[&id];
            assert_eq!(node.x, x);
            assert_eq!(node.y, y);
        }
    }

    #[test]
    fn compute_forest_layout_respects_custom_origin_and_zero_gaps() {
        let mut state = WorkspaceState::new();
        let mut forest = ForestIndex::new();
        let config = LayoutConfig {
            node_width: 180.0,
            node_height: 50.0,
            horizontal_gap: 0.0,
            vertical_gap: 0.0,
            tree_gap: 0.0,
            origin_x: -150.0,
            origin_y: 80.0,
        };

        let r1 = add_node(&mut state, &mut forest, None, 0.0, 0.0, 0, 1);
        let c1 = add_node(&mut state, &mut forest, Some(r1), 0.0, 0.0, 0, 2);
        let _c2 = add_node(&mut state, &mut forest, Some(r1), 0.0, 0.0, 1, 3);
        let _g1 = add_node(&mut state, &mut forest, Some(c1), 0.0, 0.0, 0, 4);
        let r2 = add_node(&mut state, &mut forest, None, 0.0, 0.0, 1, 5);

        let layout = compute_forest_layout(state.snapshot(), &forest, &config);
        assert_no_pairwise_overlap(&layout, &config);

        let pos_map: HashMap<MindMapNodeId, (f32, f32)> =
            layout.iter().map(|&(id, x, y)| (id, (x, y))).collect();
        assert_eq!(pos_map[&r1].0, -150.0);
        assert_eq!(pos_map[&c1].0, 30.0);
        assert_eq!(pos_map[&r2], (-150.0, 180.0));
    }

    #[test]
    fn suggest_child_position_places_children_right_and_siblings_with_positive_vertical_spacing() {
        let mut state = WorkspaceState::new();
        let mut forest = ForestIndex::new();
        let config = LayoutConfig::default();

        // First root goes at origin.
        let (r1_x, r1_y) = suggest_child_position(state.snapshot(), &forest, None, &config);
        assert_eq!((r1_x, r1_y), (config.origin_x, config.origin_y));
        let r1 = add_node(&mut state, &mut forest, None, r1_x, r1_y, 0, 1);

        // First child is strictly to the right of parent.
        let (c1_x, c1_y) = suggest_child_position(state.snapshot(), &forest, Some(r1), &config);
        assert!(c1_x > r1_x);
        assert_eq!(c1_x, r1_x + config.node_width + config.horizontal_gap);
        assert_eq!(c1_y, r1_y);
        assert!(!boxes_overlap(
            r1_x,
            r1_y,
            c1_x,
            c1_y,
            config.node_width,
            config.node_height
        ));
        let c1 = add_node(&mut state, &mut forest, Some(r1), c1_x, c1_y, 0, 2);

        // Second & third siblings have strictly positive vertical spacing and same column X.
        let (c2_x, c2_y) = suggest_child_position(state.snapshot(), &forest, Some(r1), &config);
        assert_eq!(c2_x, c1_x);
        assert!(c2_y >= c1_y + config.node_height + config.vertical_gap);
        let _c2 = add_node(&mut state, &mut forest, Some(r1), c2_x, c2_y, 1, 3);

        let (c3_x, c3_y) = suggest_child_position(state.snapshot(), &forest, Some(r1), &config);
        assert_eq!(c3_x, c1_x);
        assert!(c3_y >= c2_y + config.node_height + config.vertical_gap);
        let _c3 = add_node(&mut state, &mut forest, Some(r1), c3_x, c3_y, 2, 4);

        // Grandchildren under c1 are strictly to the right of c1 and spaced vertically.
        let (g1_x, g1_y) = suggest_child_position(state.snapshot(), &forest, Some(c1), &config);
        assert!(g1_x > c1_x);
        assert_eq!(g1_y, c1_y);
        let _g1 = add_node(&mut state, &mut forest, Some(c1), g1_x, g1_y, 0, 5);

        let (g2_x, g2_y) = suggest_child_position(state.snapshot(), &forest, Some(c1), &config);
        assert_eq!(g2_x, g1_x);
        assert!(g2_y >= g1_y + config.node_height + config.vertical_gap);
        let _g2 = add_node(&mut state, &mut forest, Some(c1), g2_x, g2_y, 1, 6);

        // New sibling under r1 clears existing sibling subtrees without overlap.
        let (c4_x, c4_y) = suggest_child_position(state.snapshot(), &forest, Some(r1), &config);
        assert_eq!(c4_x, c1_x);
        assert!(c4_y > c3_y);
        let _c4 = add_node(&mut state, &mut forest, Some(r1), c4_x, c4_y, 3, 7);

        // New root goes below the entire first tree separated by tree_gap.
        let (r2_x, r2_y) = suggest_child_position(state.snapshot(), &forest, None, &config);
        assert_eq!(r2_x, config.origin_x);
        assert!(r2_y >= c4_y + config.node_height + config.tree_gap);
        let _r2 = add_node(&mut state, &mut forest, None, r2_x, r2_y, 1, 8);

        // Verify ALL nodes placed via suggest_child_position have zero pairwise overlap.
        let placed: Vec<(MindMapNodeId, f32, f32)> = state
            .snapshot()
            .mindmap_nodes
            .values()
            .map(|n: &MindMapNode| (n.id, n.x, n.y))
            .collect();
        assert_no_pairwise_overlap(&placed, &config);
    }

    #[test]
    fn suggest_child_position_avoids_manual_obstacle_to_right_of_parent() {
        let mut state = WorkspaceState::new();
        let mut forest = ForestIndex::new();
        let config = LayoutConfig::default();

        let p = add_node(&mut state, &mut forest, None, 0.0, 0.0, 0, 1);
        let expected_x = config.node_width + config.horizontal_gap;
        // Manually place an unrelated root node directly where p's first child would normally go.
        let _obstacle = add_node(&mut state, &mut forest, None, expected_x, 0.0, 1, 2);

        let (suggested_x, suggested_y) =
            suggest_child_position(state.snapshot(), &forest, Some(p), &config);
        assert_eq!(suggested_x, expected_x);
        assert!(suggested_y >= config.node_height + config.vertical_gap);
        assert!(!boxes_overlap(
            suggested_x,
            suggested_y,
            expected_x,
            0.0,
            config.node_width,
            config.node_height
        ));
    }

    fn assert_no_pairwise_overlap_with_sizes(
        positions: &[(MindMapNodeId, f32, f32)],
        node_sizes: &HashMap<MindMapNodeId, NodeSize>,
        config: &LayoutConfig,
    ) {
        for i in 0..positions.len() {
            let (id_a, x_a, y_a) = positions[i];
            let size_a = resolve_node_size(id_a, node_sizes, config);
            for &(id_b, x_b, y_b) in &positions[(i + 1)..] {
                let size_b = resolve_node_size(id_b, node_sizes, config);
                assert!(
                    !aabbs_overlap(x_a, y_a, size_a, x_b, y_b, size_b),
                    "AABB overlap detected between {id_a} at ({x_a}, {y_a}) [{size_a:?}] and {id_b} at ({x_b}, {y_b}) [{size_b:?}]"
                );
            }
        }
    }

    #[test]
    fn node_size_clamps_invalid_and_small_dimensions() {
        assert_eq!(
            NodeSize::new(256.0, 280.0),
            NodeSize {
                width: 256.0,
                height: 280.0
            }
        );
        assert_eq!(
            NodeSize::new(0.0, -40.0),
            NodeSize {
                width: 1.0,
                height: 1.0
            }
        );
        assert_eq!(
            NodeSize::new(0.5, 0.99),
            NodeSize {
                width: 1.0,
                height: 1.0
            }
        );
        assert_eq!(
            NodeSize::new(f32::NAN, f32::INFINITY),
            NodeSize {
                width: 1.0,
                height: 1.0
            }
        );
        assert_eq!(
            NodeSize::new(f32::NEG_INFINITY, 100.0),
            NodeSize {
                width: 1.0,
                height: 100.0
            }
        );
    }

    #[test]
    fn compute_forest_layout_with_sizes_mixed_cards_zero_overlap_and_dynamic_columns() {
        let mut state = WorkspaceState::new();
        let mut forest = ForestIndex::new();
        let config = LayoutConfig::default();
        assert!(config.vertical_gap >= 16.0);

        // Tree 1: wide parent (260x84) with mixed sibling cards:
        // - region_card: tall region screenshot (256x280)
        // - text_card: standard text highlight (220x72)
        // - note_card: card with expanded note box (256x190) and a child (220x90)
        let root1 = add_node(&mut state, &mut forest, None, 0.0, 0.0, 0, 1);
        let region_card = add_node(&mut state, &mut forest, Some(root1), 0.0, 0.0, 0, 2);
        let text_card = add_node(&mut state, &mut forest, Some(root1), 0.0, 0.0, 1, 3);
        let note_card = add_node(&mut state, &mut forest, Some(root1), 0.0, 0.0, 2, 4);
        let grandchild = add_node(&mut state, &mut forest, Some(note_card), 0.0, 0.0, 0, 5);

        // Tree 2: separate root tree below Tree 1.
        let root2 = add_node(&mut state, &mut forest, None, 0.0, 0.0, 1, 6);
        let root2_child = add_node(&mut state, &mut forest, Some(root2), 0.0, 0.0, 0, 7);

        let mut node_sizes = HashMap::new();
        node_sizes.insert(root1, NodeSize::new(260.0, 84.0));
        node_sizes.insert(region_card, NodeSize::new(256.0, 280.0));
        node_sizes.insert(text_card, NodeSize::new(220.0, 72.0));
        node_sizes.insert(note_card, NodeSize::new(256.0, 190.0));
        node_sizes.insert(grandchild, NodeSize::new(220.0, 90.0));
        node_sizes.insert(root2, NodeSize::new(240.0, 120.0));
        // root2_child intentionally omitted to verify fallback to LayoutConfig defaults.

        let layout_a =
            compute_forest_layout_with_sizes(state.snapshot(), &forest, &config, &node_sizes);
        let layout_b =
            compute_forest_layout_with_sizes(state.snapshot(), &forest, &config, &node_sizes);
        assert_eq!(layout_a, layout_b);
        assert_eq!(layout_a.len(), 7);

        // Zero pairwise AABB overlap using real per-node dimensions.
        assert_no_pairwise_overlap_with_sizes(&layout_a, &node_sizes, &config);

        let pos: HashMap<MindMapNodeId, (f32, f32)> =
            layout_a.iter().map(|&(id, x, y)| (id, (x, y))).collect();

        // Exact vertical separation >= config.vertical_gap (>= 16pt) between every consecutive sibling.
        let region_bottom = pos[&region_card].1 + 280.0;
        let text_top = pos[&text_card].1;
        assert!(
            text_top - region_bottom >= config.vertical_gap - 1e-4,
            "expected >= {} gap between region_card and text_card, got {}",
            config.vertical_gap,
            text_top - region_bottom
        );
        assert!(text_top - region_bottom >= 16.0 - 1e-4);

        let text_bottom = pos[&text_card].1 + 72.0;
        let note_top = pos[&note_card].1;
        assert!(
            note_top - text_bottom >= config.vertical_gap - 1e-4,
            "expected >= {} gap between text_card and note_card, got {}",
            config.vertical_gap,
            note_top - text_bottom
        );
        assert!(note_top - text_bottom >= 16.0 - 1e-4);

        // Dynamic column X: depth 1 clears wide parent (260pt), depth 2 clears widest depth-1 card (256pt).
        let expected_depth1_x = config.origin_x + 260.0 + config.horizontal_gap;
        assert_eq!(pos[&root1].0, config.origin_x);
        assert_eq!(pos[&region_card].0, expected_depth1_x);
        assert_eq!(pos[&text_card].0, expected_depth1_x);
        assert_eq!(pos[&note_card].0, expected_depth1_x);
        assert!(pos[&region_card].0 >= pos[&root1].0 + 260.0 + config.horizontal_gap - 1e-4);

        let expected_depth2_x = expected_depth1_x + 256.0 + config.horizontal_gap;
        assert_eq!(pos[&grandchild].0, expected_depth2_x);
        assert!(pos[&grandchild].0 >= pos[&note_card].0 + 256.0 + config.horizontal_gap - 1e-4);

        // Tree 2 clears Tree 1's true bottommost card by at least config.tree_gap (>= 16pt).
        let tree1_bottom = [root1, region_card, text_card, note_card, grandchild]
            .iter()
            .map(|&id| pos[&id].1 + resolve_node_size(id, &node_sizes, &config).height)
            .fold(f32::NEG_INFINITY, f32::max);
        let tree2_top = pos[&root2].1.min(pos[&root2_child].1);
        assert!(
            tree2_top - tree1_bottom >= config.tree_gap - 1e-4,
            "expected >= {} tree_gap, got {}",
            config.tree_gap,
            tree2_top - tree1_bottom
        );
        assert_eq!(
            pos[&root2_child].0,
            config.origin_x + 240.0 + config.horizontal_gap
        );
    }

    #[test]
    fn suggest_child_position_with_sizes_clears_tall_screenshot_sibling_and_wide_parent() {
        let mut state = WorkspaceState::new();
        let mut forest = ForestIndex::new();
        let config = LayoutConfig::default();

        let parent_size = NodeSize::new(260.0, 80.0);
        let screenshot_size = NodeSize::new(256.0, 280.0);
        let text_size = NodeSize::new(220.0, 72.0);
        let note_size = NodeSize::new(256.0, 190.0);

        let mut node_sizes = HashMap::new();

        // Place wide parent at origin.
        let (p_x, p_y) = suggest_child_position_with_sizes(
            state.snapshot(),
            &forest,
            None,
            &config,
            &node_sizes,
            parent_size,
        );
        let parent = add_node(&mut state, &mut forest, None, p_x, p_y, 0, 1);
        node_sizes.insert(parent, parent_size);

        // Place first child: tall screenshot card (256x280).
        let (c1_x, c1_y) = suggest_child_position_with_sizes(
            state.snapshot(),
            &forest,
            Some(parent),
            &config,
            &node_sizes,
            screenshot_size,
        );
        assert_eq!(c1_x, p_x + parent_size.width + config.horizontal_gap);
        assert_eq!(c1_y, p_y);
        let c1 = add_node(&mut state, &mut forest, Some(parent), c1_x, c1_y, 0, 2);
        node_sizes.insert(c1, screenshot_size);

        // Second sibling must sit strictly below the 280pt tall screenshot card with >= vertical_gap.
        let (c2_x, c2_y) = suggest_child_position_with_sizes(
            state.snapshot(),
            &forest,
            Some(parent),
            &config,
            &node_sizes,
            text_size,
        );
        assert_eq!(c2_x, c1_x);
        assert!(
            c2_y >= c1_y + screenshot_size.height + config.vertical_gap - 1e-4,
            "expected c2_y ({c2_y}) >= {} + {} + {}",
            c1_y,
            screenshot_size.height,
            config.vertical_gap
        );
        let c2 = add_node(&mut state, &mut forest, Some(parent), c2_x, c2_y, 1, 3);
        node_sizes.insert(c2, text_size);

        // Third sibling (expanded note box) clears c2 and has zero overlap.
        let (c3_x, c3_y) = suggest_child_position_with_sizes(
            state.snapshot(),
            &forest,
            Some(parent),
            &config,
            &node_sizes,
            note_size,
        );
        assert_eq!(c3_x, c1_x);
        assert!(c3_y >= c2_y + text_size.height + config.vertical_gap - 1e-4);
        let c3 = add_node(&mut state, &mut forest, Some(parent), c3_x, c3_y, 2, 4);
        node_sizes.insert(c3, note_size);

        // New root clears the tall tree's true bottom by at least tree_gap.
        let (r2_x, r2_y) = suggest_child_position_with_sizes(
            state.snapshot(),
            &forest,
            None,
            &config,
            &node_sizes,
            text_size,
        );
        assert_eq!(r2_x, config.origin_x);
        assert!(r2_y >= c3_y + note_size.height + config.tree_gap - 1e-4);
        let r2 = add_node(&mut state, &mut forest, None, r2_x, r2_y, 1, 5);
        node_sizes.insert(r2, text_size);

        let placed: Vec<(MindMapNodeId, f32, f32)> = state
            .snapshot()
            .mindmap_nodes
            .values()
            .map(|n: &MindMapNode| (n.id, n.x, n.y))
            .collect();
        assert_no_pairwise_overlap_with_sizes(&placed, &node_sizes, &config);
    }
}
