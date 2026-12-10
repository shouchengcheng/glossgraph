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

struct PreorderEntry {
    id: MindMapNodeId,
    depth: usize,
    children: Vec<MindMapNodeId>,
}

/// Computes a deterministic, non-overlapping horizontal tidy layout for all trees in `forest`.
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
            entries.push(PreorderEntry {
                id: node_id,
                depth,
                children: filtered_children,
            });
        }

        tree_entries.push(entries);
    }

    if tree_entries.is_empty() {
        return Vec::new();
    }

    let total_nodes: usize = tree_entries.iter().map(Vec::len).sum();
    let node_width = f64::from(config.node_width);
    let node_height = f64::from(config.node_height);
    let h_step = node_width + f64::from(config.horizontal_gap);
    let v_gap = f64::from(config.vertical_gap);
    let tree_gap = f64::from(config.tree_gap);
    let origin_x = f64::from(config.origin_x);

    let mut subtree_heights: HashMap<MindMapNodeId, f64> = HashMap::with_capacity(total_nodes);
    let mut band_tops: HashMap<MindMapNodeId, f64> = HashMap::with_capacity(total_nodes);
    let mut y_coords: HashMap<MindMapNodeId, f64> = HashMap::with_capacity(total_nodes);
    let mut result = Vec::with_capacity(total_nodes);

    let mut tree_cursor_y = f64::from(config.origin_y);

    for entries in &tree_entries {
        // Pass 1 (bottom-up): compute full subtree vertical band heights.
        for entry in entries.iter().rev() {
            let height = if entry.children.is_empty() {
                node_height
            } else {
                let mut children_sum = 0.0f64;
                for (idx, child_id) in entry.children.iter().enumerate() {
                    if idx > 0 {
                        children_sum += v_gap;
                    }
                    children_sum += subtree_heights[child_id];
                }
                children_sum.max(node_height)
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

        // Pass 3 (bottom-up): place leaves at band top and parents centered on first/last child.
        for entry in entries.iter().rev() {
            let y = if entry.children.is_empty() {
                band_tops[&entry.id]
            } else {
                let first_y = y_coords[&entry.children[0]];
                let last_y = y_coords[&entry.children[entry.children.len() - 1]];
                let band_top = band_tops[&entry.id];
                let band_max_y = band_top + subtree_heights[&entry.id] - node_height;
                (0.5 * (first_y + last_y)).clamp(band_top, band_max_y.max(band_top))
            };
            y_coords.insert(entry.id, y);
        }

        // Pass 4 (deterministic DFS pre-order): emit final coordinates.
        for entry in entries {
            let x = origin_x + (entry.depth as f64) * h_step;
            let y = y_coords[&entry.id];
            result.push((entry.id, x as f32, y as f32));
        }

        tree_cursor_y += tree_height + tree_gap;
    }

    result
}

/// Suggests a clean, non-overlapping `(x, y)` coordinate for inserting a new root or child node.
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
    let Some(pid) = parent_id.filter(|id| snapshot.mindmap_nodes.contains_key(id)) else {
        if snapshot.mindmap_nodes.is_empty() {
            return (config.origin_x, config.origin_y);
        }
        let max_bottom = snapshot
            .mindmap_nodes
            .values()
            .map(|node| node.y + config.node_height)
            .fold(f32::NEG_INFINITY, f32::max);
        let y = (max_bottom + config.tree_gap).max(config.origin_y);
        return (config.origin_x, y);
    };

    let parent_node = &snapshot.mindmap_nodes[&pid];
    let child_x = parent_node.x + config.node_width + config.horizontal_gap;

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
                max_bottom = max_bottom.max(desc_node.y + config.node_height);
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
            if boxes_overlap(
                child_x,
                candidate_y,
                existing.x,
                existing.y,
                config.node_width,
                config.node_height,
            ) {
                let next_y = existing.y + config.node_height + safe_v_gap;
                if next_y > candidate_y {
                    candidate_y = next_y;
                } else {
                    candidate_y += config.node_height.max(1.0) + safe_v_gap;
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

fn boxes_overlap(x1: f32, y1: f32, x2: f32, y2: f32, width: f32, height: f32) -> bool {
    x1 < x2 + width && x2 < x1 + width && y1 < y2 + height && y2 < y1 + height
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
}
