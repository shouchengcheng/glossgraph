//! Mind map forest topology index, O(depth) cycle detection, and collapse visibility queries.

use std::collections::{HashMap, HashSet};

use gloss_core::{DomainEvent, MindMapNode, MindMapNodeId, WorkspaceSnapshot};

/// In-memory parent/child forest index over [`MindMapNode`]s.
///
/// Roots and child lists are deterministically ordered by `(order_index, node_id)`.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ForestIndex {
    roots: Vec<MindMapNodeId>,
    children_by_parent: HashMap<MindMapNodeId, Vec<MindMapNodeId>>,
    parent_by_node: HashMap<MindMapNodeId, Option<MindMapNodeId>>,
}

impl ForestIndex {
    /// Creates an empty [`ForestIndex`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Rebuilds the entire forest index from a [`WorkspaceSnapshot`].
    #[must_use]
    pub fn rebuild(snapshot: &WorkspaceSnapshot) -> Self {
        let mut index = Self::new();

        for node in snapshot.mindmap_nodes.values() {
            index.parent_by_node.insert(node.id, node.parent_id);
            match node.parent_id {
                None => index.roots.push(node.id),
                Some(parent_id) => {
                    index
                        .children_by_parent
                        .entry(parent_id)
                        .or_default()
                        .push(node.id);
                }
            }
        }

        Self::sort_node_list(&mut index.roots, None, snapshot);
        for children in index.children_by_parent.values_mut() {
            Self::sort_node_list(children, None, snapshot);
        }

        index
    }

    /// Incrementally updates the forest index in response to a [`DomainEvent`].
    pub fn apply_event(&mut self, event: &DomainEvent, snapshot: &WorkspaceSnapshot) {
        match event {
            DomainEvent::MindMapNodeCreated(node) | DomainEvent::MindMapNodeUpdated(node) => {
                self.upsert_node(node, snapshot);
            }
            DomainEvent::MindMapNodeRemoved(node_id) => {
                self.remove_node(*node_id, snapshot);
            }
            _ => {}
        }
    }

    /// Returns `true` if setting `node_id`'s parent to `new_parent_id` would introduce a cycle.
    ///
    /// Runs in O(depth) time by walking the ancestor chain from `new_parent_id`.
    #[must_use]
    pub fn would_create_cycle(
        &self,
        node_id: MindMapNodeId,
        new_parent_id: Option<MindMapNodeId>,
    ) -> bool {
        let mut cursor = new_parent_id;
        let mut steps = 0usize;
        let max_steps = self.parent_by_node.len();

        while let Some(curr) = cursor {
            if curr == node_id {
                return true;
            }
            if steps > max_steps {
                return true;
            }
            steps += 1;
            cursor = self.parent(curr);
        }

        false
    }

    /// Returns the deterministically ordered root node IDs of the forest.
    #[must_use]
    pub fn roots(&self) -> &[MindMapNodeId] {
        &self.roots
    }

    /// Returns the deterministically ordered direct children of `node_id`.
    #[must_use]
    pub fn children(&self, node_id: MindMapNodeId) -> &[MindMapNodeId] {
        self.children_by_parent
            .get(&node_id)
            .map_or(&[], Vec::as_slice)
    }

    /// Returns the parent of `node_id`, or `None` if `node_id` is a root or not indexed.
    #[must_use]
    pub fn parent(&self, node_id: MindMapNodeId) -> Option<MindMapNodeId> {
        self.parent_by_node.get(&node_id).copied().flatten()
    }

    /// Returns `true` if `node_id` is present in the forest index.
    #[must_use]
    pub fn contains(&self, node_id: MindMapNodeId) -> bool {
        self.parent_by_node.contains_key(&node_id)
    }

    /// Returns the number of indexed mind map nodes.
    #[must_use]
    pub fn len(&self) -> usize {
        self.parent_by_node.len()
    }

    /// Returns `true` if the forest contains no nodes.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.parent_by_node.is_empty()
    }

    /// Collects all structural descendants of `node_id` in deterministic DFS pre-order.
    #[must_use]
    pub fn descendants(&self, node_id: MindMapNodeId) -> Vec<MindMapNodeId> {
        let mut result = Vec::new();
        let mut visited = HashSet::new();
        visited.insert(node_id);

        let mut stack: Vec<MindMapNodeId> = self.children(node_id).iter().copied().rev().collect();
        while let Some(curr) = stack.pop() {
            if !visited.insert(curr) {
                continue;
            }
            result.push(curr);
            for &child in self.children(curr).iter().rev() {
                if !visited.contains(&child) {
                    stack.push(child);
                }
            }
        }

        result
    }

    /// Returns visible node IDs in deterministic DFS pre-order, skipping children of collapsed nodes.
    #[must_use]
    pub fn visible_node_ids(&self, snapshot: &WorkspaceSnapshot) -> Vec<MindMapNodeId> {
        let mut visible = Vec::new();
        let mut visited = HashSet::new();
        let mut stack: Vec<MindMapNodeId> = self.roots.iter().copied().rev().collect();

        while let Some(curr_id) = stack.pop() {
            if !visited.insert(curr_id) {
                continue;
            }
            let Some(node) = snapshot.mindmap_nodes.get(&curr_id) else {
                continue;
            };
            visible.push(curr_id);
            if !node.collapsed {
                for &child_id in self.children(curr_id).iter().rev() {
                    if !visited.contains(&child_id) {
                        stack.push(child_id);
                    }
                }
            }
        }

        visible
    }

    /// Returns visible parent-to-child edges `(parent_id, child_id)` in deterministic DFS order.
    ///
    /// Only edges whose parent is visible and not collapsed (and whose child exists in `snapshot`)
    /// are included.
    #[must_use]
    pub fn visible_edges(
        &self,
        snapshot: &WorkspaceSnapshot,
    ) -> Vec<(MindMapNodeId, MindMapNodeId)> {
        let mut edges = Vec::new();
        let mut visited = HashSet::new();
        let mut stack: Vec<(Option<MindMapNodeId>, MindMapNodeId)> = self
            .roots
            .iter()
            .copied()
            .rev()
            .map(|id| (None, id))
            .collect();

        while let Some((parent_opt, curr_id)) = stack.pop() {
            if !visited.insert(curr_id) {
                continue;
            }
            let Some(curr_node) = snapshot.mindmap_nodes.get(&curr_id) else {
                continue;
            };
            if let Some(parent_id) = parent_opt {
                edges.push((parent_id, curr_id));
            }
            if !curr_node.collapsed {
                for &child_id in self.children(curr_id).iter().rev() {
                    if !visited.contains(&child_id) {
                        stack.push((Some(curr_id), child_id));
                    }
                }
            }
        }

        edges
    }

    fn upsert_node(&mut self, node: &MindMapNode, snapshot: &WorkspaceSnapshot) {
        let old_parent = self.parent_by_node.insert(node.id, node.parent_id);
        if let Some(prev_parent) = old_parent {
            if prev_parent != node.parent_id {
                self.detach_from_parent(node.id, prev_parent);
            }
        }

        match node.parent_id {
            None => {
                if !self.roots.contains(&node.id) {
                    self.roots.push(node.id);
                }
                Self::sort_node_list(&mut self.roots, Some(node), snapshot);
            }
            Some(parent_id) => {
                let children = self.children_by_parent.entry(parent_id).or_default();
                if !children.contains(&node.id) {
                    children.push(node.id);
                }
                Self::sort_node_list(children, Some(node), snapshot);
            }
        }
    }

    fn remove_node(&mut self, node_id: MindMapNodeId, snapshot: &WorkspaceSnapshot) {
        if let Some(old_parent) = self.parent_by_node.remove(&node_id) {
            self.detach_from_parent(node_id, old_parent);
        }

        // Defensive cleanup if children remain under `node_id` from an out-of-order event stream.
        if let Some(orphans) = self.children_by_parent.remove(&node_id) {
            for orphan_id in orphans {
                if let Some(orphan_node) = snapshot.mindmap_nodes.get(&orphan_id) {
                    let mut fixed = orphan_node.clone();
                    if fixed.parent_id == Some(node_id) {
                        fixed.parent_id = None;
                    }
                    self.upsert_node(&fixed, snapshot);
                } else {
                    self.remove_node(orphan_id, snapshot);
                }
            }
        }
    }

    fn detach_from_parent(&mut self, node_id: MindMapNodeId, parent_id: Option<MindMapNodeId>) {
        match parent_id {
            None => {
                self.roots.retain(|&id| id != node_id);
            }
            Some(pid) => {
                if let Some(children) = self.children_by_parent.get_mut(&pid) {
                    children.retain(|&id| id != node_id);
                    if children.is_empty() {
                        self.children_by_parent.remove(&pid);
                    }
                }
            }
        }
    }

    fn sort_node_list(
        list: &mut [MindMapNodeId],
        override_node: Option<&MindMapNode>,
        snapshot: &WorkspaceSnapshot,
    ) {
        list.sort_by_key(|&id| {
            if let Some(node) = override_node {
                if node.id == id {
                    return (node.order_index, id);
                }
            }
            snapshot
                .mindmap_nodes
                .get(&id)
                .map_or((i32::MAX, id), |node| (node.order_index, id))
        });
    }
}

#[cfg(test)]
mod tests {
    use gloss_core::{CardId, Command, MindMapInsertSpec, WorkspaceState};

    use super::*;

    fn add_card_and_node(
        state: &mut WorkspaceState,
        forest: &mut ForestIndex,
        parent_id: Option<MindMapNodeId>,
        order_index: Option<i32>,
        now_ms: i64,
    ) -> MindMapNodeId {
        let events = state
            .apply(Command::CreateStandaloneCard {
                title_or_excerpt: format!("Node {now_ms}"),
                note_markdown: String::new(),
                tags: Vec::new(),
                mindmap: if order_index.is_none() {
                    Some(MindMapInsertSpec {
                        parent_id,
                        x: 0.0,
                        y: 0.0,
                    })
                } else {
                    None
                },
                now_ms,
            })
            .unwrap();
        for ev in &events {
            forest.apply_event(ev, state.snapshot());
        }

        if let Some(order_idx) = order_index {
            let card_id = match &events[0] {
                DomainEvent::CardCreated(card) => card.id,
                other => panic!("expected CardCreated, got {other:?}"),
            };
            let add_events = state
                .apply(Command::AddCardToMindMap {
                    card_id,
                    parent_id,
                    x: 0.0,
                    y: 0.0,
                    order_index: order_idx,
                })
                .unwrap();
            for ev in &add_events {
                forest.apply_event(ev, state.snapshot());
            }
            assert_eq!(forest, &ForestIndex::rebuild(state.snapshot()));
            match &add_events[0] {
                DomainEvent::MindMapNodeCreated(node) => node.id,
                other => panic!("expected MindMapNodeCreated, got {other:?}"),
            }
        } else {
            assert_eq!(forest, &ForestIndex::rebuild(state.snapshot()));
            match &events[1] {
                DomainEvent::MindMapNodeCreated(node) => node.id,
                other => panic!("expected MindMapNodeCreated, got {other:?}"),
            }
        }
    }

    fn apply_and_sync(
        state: &mut WorkspaceState,
        forest: &mut ForestIndex,
        cmd: Command,
    ) -> Vec<DomainEvent> {
        let events = state.apply(cmd).unwrap();
        for ev in &events {
            forest.apply_event(ev, state.snapshot());
        }
        assert_eq!(forest, &ForestIndex::rebuild(state.snapshot()));
        events
    }

    #[test]
    fn rebuild_orders_roots_and_children_deterministically_by_order_index_and_id() {
        let mut state = WorkspaceState::new();
        let mut forest = ForestIndex::new();
        assert!(forest.is_empty());

        let r_late = add_card_and_node(&mut state, &mut forest, None, Some(10), 1);
        let r_neg = add_card_and_node(&mut state, &mut forest, None, Some(-5), 2);
        let r_tie_a = add_card_and_node(&mut state, &mut forest, None, Some(0), 3);
        let r_tie_b = add_card_and_node(&mut state, &mut forest, None, Some(0), 4);

        let c_hi = add_card_and_node(&mut state, &mut forest, Some(r_tie_a), Some(5), 5);
        let c_neg = add_card_and_node(&mut state, &mut forest, Some(r_tie_a), Some(-1), 6);
        let c_tie_1 = add_card_and_node(&mut state, &mut forest, Some(r_tie_a), Some(2), 7);
        let c_tie_2 = add_card_and_node(&mut state, &mut forest, Some(r_tie_a), Some(2), 8);

        let rebuilt = ForestIndex::rebuild(state.snapshot());
        assert_eq!(forest, rebuilt);
        assert_eq!(rebuilt.len(), 8);

        let mut expected_ties = [r_tie_a, r_tie_b];
        expected_ties.sort();
        assert_eq!(
            rebuilt.roots(),
            &[r_neg, expected_ties[0], expected_ties[1], r_late]
        );

        let mut expected_child_ties = [c_tie_1, c_tie_2];
        expected_child_ties.sort();
        assert_eq!(
            rebuilt.children(r_tie_a),
            &[c_neg, expected_child_ties[0], expected_child_ties[1], c_hi]
        );
        assert_eq!(rebuilt.parent(c_hi), Some(r_tie_a));
        assert_eq!(rebuilt.parent(r_neg), None);
        assert!(rebuilt.contains(r_neg));
        assert!(!rebuilt.contains(MindMapNodeId::new()));
    }

    #[test]
    fn incremental_apply_event_matches_rebuild_across_reparent_remove_undo_redo() {
        let mut state = WorkspaceState::new();
        let mut forest = ForestIndex::new();

        let root = add_card_and_node(&mut state, &mut forest, None, Some(0), 1);
        let mid = add_card_and_node(&mut state, &mut forest, Some(root), Some(1), 2);
        let child_a = add_card_and_node(&mut state, &mut forest, Some(mid), Some(2), 3);
        let child_b = add_card_and_node(&mut state, &mut forest, Some(mid), Some(0), 4);
        let grandchild = add_card_and_node(&mut state, &mut forest, Some(child_a), Some(0), 5);

        // Reparent grandchild under root with negative order_index.
        apply_and_sync(
            &mut state,
            &mut forest,
            Command::ReparentMindMapNode {
                node_id: grandchild,
                new_parent_id: Some(root),
                new_order_index: -1,
            },
        );
        assert_eq!(forest.children(root), &[grandchild, mid]);

        // Re-order mid before grandchild under root.
        apply_and_sync(
            &mut state,
            &mut forest,
            Command::ReparentMindMapNode {
                node_id: mid,
                new_parent_id: Some(root),
                new_order_index: -5,
            },
        );
        assert_eq!(forest.children(root), &[mid, grandchild]);

        // Move grandchild to become a separate root, then back under child_a.
        apply_and_sync(
            &mut state,
            &mut forest,
            Command::ReparentMindMapNode {
                node_id: grandchild,
                new_parent_id: None,
                new_order_index: 1,
            },
        );
        assert_eq!(forest.roots(), &[root, grandchild]);

        apply_and_sync(
            &mut state,
            &mut forest,
            Command::ReparentMindMapNode {
                node_id: grandchild,
                new_parent_id: Some(child_a),
                new_order_index: 0,
            },
        );

        // Remove mid with reparent_children = true, then undo and redo.
        apply_and_sync(
            &mut state,
            &mut forest,
            Command::RemoveMindMapNode {
                node_id: mid,
                reparent_children: true,
            },
        );
        assert!(!forest.contains(mid));
        assert_eq!(forest.parent(child_a), Some(root));
        assert_eq!(forest.parent(child_b), Some(root));

        apply_and_sync(&mut state, &mut forest, Command::Undo);
        assert!(forest.contains(mid));
        assert_eq!(forest.parent(child_a), Some(mid));

        apply_and_sync(&mut state, &mut forest, Command::Redo);
        assert!(!forest.contains(mid));

        // Undo back to when mid existed, then remove entire subtree (reparent_children = false).
        apply_and_sync(&mut state, &mut forest, Command::Undo);
        apply_and_sync(
            &mut state,
            &mut forest,
            Command::RemoveMindMapNode {
                node_id: mid,
                reparent_children: false,
            },
        );
        assert_eq!(forest.len(), 1);
        assert_eq!(forest.roots(), &[root]);

        // Undo & redo all remaining steps verifying parity at every step.
        while state.can_undo() {
            apply_and_sync(&mut state, &mut forest, Command::Undo);
        }
        assert!(forest.is_empty());

        while state.can_redo() {
            apply_and_sync(&mut state, &mut forest, Command::Redo);
        }
        assert_eq!(forest.len(), 1);
    }

    #[test]
    fn cycle_detection_handles_self_direct_multihop_and_valid_reparent() {
        let mut state = WorkspaceState::new();
        let mut forest = ForestIndex::new();

        let n1 = add_card_and_node(&mut state, &mut forest, None, Some(0), 1);
        let n2 = add_card_and_node(&mut state, &mut forest, Some(n1), Some(0), 2);
        let n3 = add_card_and_node(&mut state, &mut forest, Some(n2), Some(0), 3);
        let n4 = add_card_and_node(&mut state, &mut forest, Some(n3), Some(0), 4);
        let r2 = add_card_and_node(&mut state, &mut forest, None, Some(1), 5);
        let r2_child = add_card_and_node(&mut state, &mut forest, Some(r2), Some(0), 6);

        // Self-cycle
        assert!(forest.would_create_cycle(n1, Some(n1)));
        assert!(forest.would_create_cycle(n4, Some(n4)));

        // Direct child cycle
        assert!(forest.would_create_cycle(n1, Some(n2)));
        assert!(forest.would_create_cycle(n3, Some(n4)));

        // Multi-hop ancestor cycle
        assert!(forest.would_create_cycle(n1, Some(n3)));
        assert!(forest.would_create_cycle(n1, Some(n4)));
        assert!(forest.would_create_cycle(n2, Some(n4)));

        // Valid moves across tree and upward/to-root
        assert!(!forest.would_create_cycle(n4, Some(n1)));
        assert!(!forest.would_create_cycle(n4, None));
        assert!(!forest.would_create_cycle(n1, Some(r2_child)));
        assert!(!forest.would_create_cycle(r2, Some(n4)));
    }

    #[test]
    fn cycle_guard_prevents_infinite_loop_on_corrupted_snapshot() {
        let mut snapshot = WorkspaceSnapshot::default();
        let card_id = CardId::new();
        let a = MindMapNodeId::new();
        let b = MindMapNodeId::new();
        snapshot.mindmap_nodes.insert(
            a,
            MindMapNode {
                id: a,
                card_id,
                parent_id: Some(b),
                x: 0.0,
                y: 0.0,
                collapsed: false,
                order_index: 0,
            },
        );
        snapshot.mindmap_nodes.insert(
            b,
            MindMapNode {
                id: b,
                card_id,
                parent_id: Some(a),
                x: 0.0,
                y: 0.0,
                collapsed: false,
                order_index: 0,
            },
        );
        let forest = ForestIndex::rebuild(&snapshot);
        let c = MindMapNodeId::new();
        assert!(forest.would_create_cycle(c, Some(a)));
        assert_eq!(forest.descendants(a), vec![b]);
    }

    #[test]
    fn collapsed_node_hides_all_descendants_and_child_edges_while_remaining_visible() {
        let mut state = WorkspaceState::new();
        let mut forest = ForestIndex::new();

        let root = add_card_and_node(&mut state, &mut forest, None, Some(0), 1);
        let a = add_card_and_node(&mut state, &mut forest, Some(root), Some(0), 2);
        let b = add_card_and_node(&mut state, &mut forest, Some(root), Some(1), 3);
        let a1 = add_card_and_node(&mut state, &mut forest, Some(a), Some(0), 4);
        let a2 = add_card_and_node(&mut state, &mut forest, Some(a), Some(1), 5);
        let a1_child = add_card_and_node(&mut state, &mut forest, Some(a1), Some(0), 6);
        let b1 = add_card_and_node(&mut state, &mut forest, Some(b), Some(0), 7);

        // Initially everything is visible.
        assert_eq!(
            forest.visible_node_ids(state.snapshot()),
            vec![root, a, a1, a1_child, a2, b, b1]
        );
        assert_eq!(
            forest.visible_edges(state.snapshot()),
            vec![
                (root, a),
                (a, a1),
                (a1, a1_child),
                (a, a2),
                (root, b),
                (b, b1),
            ]
        );
        assert_eq!(forest.descendants(a), vec![a1, a1_child, a2]);

        // Collapse node `a`: `a` stays visible, while `a1`, `a1_child`, `a2` and their edges disappear.
        apply_and_sync(
            &mut state,
            &mut forest,
            Command::ToggleMindMapNodeCollapse { node_id: a },
        );
        assert_eq!(
            forest.visible_node_ids(state.snapshot()),
            vec![root, a, b, b1]
        );
        assert_eq!(
            forest.visible_edges(state.snapshot()),
            vec![(root, a), (root, b), (b, b1)]
        );
        // Structural descendants remain intact despite collapse.
        assert_eq!(forest.descendants(a), vec![a1, a1_child, a2]);

        // Collapse `root`: only `root` is visible and no edges are visible.
        apply_and_sync(
            &mut state,
            &mut forest,
            Command::ToggleMindMapNodeCollapse { node_id: root },
        );
        assert_eq!(forest.visible_node_ids(state.snapshot()), vec![root]);
        assert!(forest.visible_edges(state.snapshot()).is_empty());

        // Uncollapse `a` while `root` is still collapsed: `a` and its subtree remain hidden.
        apply_and_sync(
            &mut state,
            &mut forest,
            Command::ToggleMindMapNodeCollapse { node_id: a },
        );
        assert_eq!(forest.visible_node_ids(state.snapshot()), vec![root]);
        assert!(forest.visible_edges(state.snapshot()).is_empty());

        // Uncollapse `root`: all 7 nodes and 6 edges are visible again.
        apply_and_sync(
            &mut state,
            &mut forest,
            Command::ToggleMindMapNodeCollapse { node_id: root },
        );
        assert_eq!(
            forest.visible_node_ids(state.snapshot()),
            vec![root, a, a1, a1_child, a2, b, b1]
        );
        assert_eq!(forest.visible_edges(state.snapshot()).len(), 6);
    }
}
