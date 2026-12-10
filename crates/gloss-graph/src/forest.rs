//! Mind map forest topology index, O(depth) cycle detection, and collapse visibility queries.

use std::collections::{HashMap, HashSet};

use gloss_core::{DomainEvent, MindMapNode, MindMapNodeId, WorkspaceSnapshot};

/// Directional input for keyboard focus navigation across the mind map forest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NavDirection {
    /// Move focus upward (previous sibling or nearest visible node above).
    Up,
    /// Move focus downward (next sibling or nearest visible node below).
    Down,
    /// Move focus leftward (parent node or nearest visible node to the left).
    Left,
    /// Move focus rightward (first visible child or nearest visible node to the right).
    Right,
}

/// Target insertion slot relative to a sibling node during drag-and-drop reordering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SiblingInsertSlot {
    /// Insert immediately before the referenced sibling node.
    Before(MindMapNodeId),
    /// Insert immediately after the referenced sibling node.
    After(MindMapNodeId),
}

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

    /// Computes the `(target_parent, normalized_order_index)` for dropping `dragged_node_id` into
    /// a [`SiblingInsertSlot`].
    ///
    /// Returns `None` if `dragged_node_id` matches the target sibling, the target is not indexed,
    /// or the reparenting would introduce a cycle. The returned order index is normalized over the
    /// target parent's sibling list excluding `dragged_node_id` (`0, 1, 2, ...`).
    #[must_use]
    pub fn target_parent_and_order_for_slot(
        &self,
        dragged_node_id: MindMapNodeId,
        slot: SiblingInsertSlot,
    ) -> Option<(Option<MindMapNodeId>, i32)> {
        let (target_id, is_after) = match slot {
            SiblingInsertSlot::Before(id) => (id, false),
            SiblingInsertSlot::After(id) => (id, true),
        };
        if dragged_node_id == target_id || !self.contains(target_id) {
            return None;
        }

        let target_parent = self.parent(target_id);
        if self.would_create_cycle(dragged_node_id, target_parent) {
            return None;
        }

        let siblings = match target_parent {
            Some(parent_id) => self.children(parent_id),
            None => self.roots(),
        };
        let idx = siblings
            .iter()
            .copied()
            .filter(|&id| id != dragged_node_id)
            .position(|id| id == target_id)?;
        let order = if is_after { idx + 1 } else { idx };
        let order_i32 = i32::try_from(order).ok()?;
        Some((target_parent, order_i32))
    }

    /// Returns `true` if `dragged_node_id` can safely be reparented as a direct child of
    /// `target_parent_id` without introducing a cycle.
    #[must_use]
    pub fn can_reparent_as_child(
        &self,
        dragged_node_id: MindMapNodeId,
        target_parent_id: MindMapNodeId,
    ) -> bool {
        dragged_node_id != target_parent_id
            && self.contains(dragged_node_id)
            && self.contains(target_parent_id)
            && !self.would_create_cycle(dragged_node_id, Some(target_parent_id))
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

    /// Returns the total number of structural descendants under `node_id`.
    ///
    /// Cycle-guarded and independent of collapsed state (used for collapsed `+N` badges).
    #[must_use]
    pub fn descendant_count(&self, node_id: MindMapNodeId) -> usize {
        let mut count = 0usize;
        let mut visited = HashSet::new();
        visited.insert(node_id);

        let mut stack: Vec<MindMapNodeId> = self.children(node_id).to_vec();
        while let Some(curr) = stack.pop() {
            if !visited.insert(curr) {
                continue;
            }
            count += 1;
            for &child in self.children(curr) {
                if !visited.contains(&child) {
                    stack.push(child);
                }
            }
        }

        count
    }

    /// Returns ancestors of `node_id` ordered from root down to `node_id`'s direct parent.
    ///
    /// Excludes `node_id` itself, is cycle-guarded, and returns an empty vector if `node_id` is a
    /// root or not indexed.
    #[must_use]
    pub fn ancestor_chain(&self, node_id: MindMapNodeId) -> Vec<MindMapNodeId> {
        let mut ancestors = Vec::new();
        let mut visited = HashSet::new();
        visited.insert(node_id);

        let mut cursor = self.parent(node_id);
        while let Some(parent_id) = cursor {
            if !visited.insert(parent_id) {
                break;
            }
            ancestors.push(parent_id);
            cursor = self.parent(parent_id);
        }

        ancestors.reverse();
        ancestors
    }

    /// Returns `true` if `candidate_id == root_id` or `root_id` is an ancestor of `candidate_id`.
    #[must_use]
    pub fn is_in_subtree(&self, root_id: MindMapNodeId, candidate_id: MindMapNodeId) -> bool {
        if candidate_id == root_id {
            return true;
        }

        let mut visited = HashSet::new();
        visited.insert(candidate_id);

        let mut cursor = self.parent(candidate_id);
        while let Some(parent_id) = cursor {
            if parent_id == root_id {
                return true;
            }
            if !visited.insert(parent_id) {
                break;
            }
            cursor = self.parent(parent_id);
        }

        false
    }

    /// Returns visible node IDs in deterministic DFS pre-order, skipping children of collapsed nodes.
    #[must_use]
    pub fn visible_node_ids(&self, snapshot: &WorkspaceSnapshot) -> Vec<MindMapNodeId> {
        self.visible_node_ids_from(snapshot, &self.roots)
    }

    /// Returns visible node IDs scoped to `hoist_root` if present in `snapshot.mindmap_nodes`,
    /// otherwise delegates to [`Self::visible_node_ids`].
    #[must_use]
    pub fn visible_node_ids_scoped(
        &self,
        snapshot: &WorkspaceSnapshot,
        hoist_root: Option<MindMapNodeId>,
    ) -> Vec<MindMapNodeId> {
        match hoist_root {
            Some(root_id) if snapshot.mindmap_nodes.contains_key(&root_id) => {
                self.visible_node_ids_from(snapshot, &[root_id])
            }
            _ => self.visible_node_ids(snapshot),
        }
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
        self.visible_edges_from(snapshot, &self.roots)
    }

    /// Returns visible parent-to-child edges strictly within the hoisted subtree when `hoist_root`
    /// is `Some(root_id)` and exists in `snapshot.mindmap_nodes`, otherwise returns edges for the
    /// full forest.
    #[must_use]
    pub fn visible_edges_scoped(
        &self,
        snapshot: &WorkspaceSnapshot,
        hoist_root: Option<MindMapNodeId>,
    ) -> Vec<(MindMapNodeId, MindMapNodeId)> {
        match hoist_root {
            Some(root_id) if snapshot.mindmap_nodes.contains_key(&root_id) => {
                self.visible_edges_from(snapshot, &[root_id])
            }
            _ => self.visible_edges(snapshot),
        }
    }

    /// Navigates focus from `current` in `dir`, respecting visibility and optional `hoist_root`.
    ///
    /// Uses tree topology first (parent for `Left`, first visible child for `Right`, previous/next
    /// visible sibling for `Up`/`Down`), and falls back to nearest visible node in the requested
    /// half-plane weighted toward axis alignment.
    #[must_use]
    pub fn navigate_direction(
        &self,
        snapshot: &WorkspaceSnapshot,
        current: MindMapNodeId,
        dir: NavDirection,
        hoist_root: Option<MindMapNodeId>,
    ) -> Option<MindMapNodeId> {
        let curr_node = snapshot.mindmap_nodes.get(&current)?;
        let visible = self.visible_node_ids_scoped(snapshot, hoist_root);
        let visible_set: HashSet<MindMapNodeId> = visible.iter().copied().collect();

        match dir {
            NavDirection::Left => {
                if let Some(parent_id) = self.parent(current) {
                    if visible_set.contains(&parent_id) {
                        return Some(parent_id);
                    }
                }
            }
            NavDirection::Right => {
                if !curr_node.collapsed {
                    if let Some(&first_child) = self
                        .children(current)
                        .iter()
                        .find(|id| visible_set.contains(id))
                    {
                        return Some(first_child);
                    }
                }
            }
            NavDirection::Up | NavDirection::Down => {
                let raw_siblings = match self.parent(current) {
                    Some(parent_id) => self.children(parent_id),
                    None => self.roots(),
                };
                let visible_siblings: Vec<MindMapNodeId> = raw_siblings
                    .iter()
                    .copied()
                    .filter(|id| visible_set.contains(id))
                    .collect();

                if let Some(pos) = visible_siblings.iter().position(|&id| id == current) {
                    match dir {
                        NavDirection::Up if pos > 0 => return Some(visible_siblings[pos - 1]),
                        NavDirection::Down if pos + 1 < visible_siblings.len() => {
                            return Some(visible_siblings[pos + 1]);
                        }
                        _ => {}
                    }
                }
            }
        }

        // Spatial fallback across visible nodes in the requested direction.
        let mut best: Option<(f64, MindMapNodeId)> = None;
        for &cand_id in &visible {
            if cand_id == current {
                continue;
            }
            let Some(cand_node) = snapshot.mindmap_nodes.get(&cand_id) else {
                continue;
            };
            let dx = f64::from(cand_node.x - curr_node.x);
            let dy = f64::from(cand_node.y - curr_node.y);

            let in_direction = match dir {
                NavDirection::Left => cand_node.x < curr_node.x,
                NavDirection::Right => cand_node.x > curr_node.x,
                NavDirection::Up => cand_node.y < curr_node.y,
                NavDirection::Down => cand_node.y > curr_node.y,
            };
            if !in_direction {
                continue;
            }

            // Weighted Euclidean distance favoring alignment along the movement axis.
            let score = match dir {
                NavDirection::Left | NavDirection::Right => dx.hypot(dy * 2.0),
                NavDirection::Up | NavDirection::Down => (dx * 2.0).hypot(dy),
            };
            if !score.is_finite() {
                continue;
            }

            let is_better = match best {
                None => true,
                Some((best_score, best_id)) => match score.total_cmp(&best_score) {
                    std::cmp::Ordering::Less => true,
                    std::cmp::Ordering::Equal => cand_id < best_id,
                    std::cmp::Ordering::Greater => false,
                },
            };
            if is_better {
                best = Some((score, cand_id));
            }
        }

        best.map(|(_, id)| id)
    }

    fn visible_node_ids_from(
        &self,
        snapshot: &WorkspaceSnapshot,
        start_roots: &[MindMapNodeId],
    ) -> Vec<MindMapNodeId> {
        let mut visible = Vec::new();
        let mut visited = HashSet::new();
        let mut stack: Vec<MindMapNodeId> = start_roots.iter().copied().rev().collect();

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

    fn visible_edges_from(
        &self,
        snapshot: &WorkspaceSnapshot,
        start_roots: &[MindMapNodeId],
    ) -> Vec<(MindMapNodeId, MindMapNodeId)> {
        let mut edges = Vec::new();
        let mut visited = HashSet::new();
        let mut stack: Vec<(Option<MindMapNodeId>, MindMapNodeId)> = start_roots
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

    fn add_positioned_node(
        state: &mut WorkspaceState,
        forest: &mut ForestIndex,
        parent_id: Option<MindMapNodeId>,
        x: f32,
        y: f32,
        order_index: i32,
        now_ms: i64,
    ) -> MindMapNodeId {
        let events = state
            .apply(Command::CreateStandaloneCard {
                title_or_excerpt: format!("PosNode {now_ms}"),
                note_markdown: String::new(),
                tags: Vec::new(),
                mindmap: None,
                now_ms,
            })
            .unwrap();
        let card_id = match &events[0] {
            DomainEvent::CardCreated(card) => card.id,
            other => panic!("expected CardCreated, got {other:?}"),
        };
        let add_events = apply_and_sync(
            state,
            forest,
            Command::AddCardToMindMap {
                card_id,
                parent_id,
                x,
                y,
                order_index,
            },
        );
        match &add_events[0] {
            DomainEvent::MindMapNodeCreated(node) => node.id,
            other => panic!("expected MindMapNodeCreated, got {other:?}"),
        }
    }

    #[test]
    fn descendant_count_and_ancestor_chain_are_accurate_and_cycle_safe() {
        let mut state = WorkspaceState::new();
        let mut forest = ForestIndex::new();

        let root = add_card_and_node(&mut state, &mut forest, None, Some(0), 1);
        let a = add_card_and_node(&mut state, &mut forest, Some(root), Some(0), 2);
        let b = add_card_and_node(&mut state, &mut forest, Some(root), Some(1), 3);
        let a1 = add_card_and_node(&mut state, &mut forest, Some(a), Some(0), 4);
        let a2 = add_card_and_node(&mut state, &mut forest, Some(a), Some(1), 5);
        let a1_child = add_card_and_node(&mut state, &mut forest, Some(a1), Some(0), 6);
        let unknown = MindMapNodeId::new();

        // Structural descendant counts.
        assert_eq!(forest.descendant_count(root), 5);
        assert_eq!(forest.descendant_count(a), 3);
        assert_eq!(forest.descendant_count(a1), 1);
        assert_eq!(forest.descendant_count(a1_child), 0);
        assert_eq!(forest.descendant_count(a2), 0);
        assert_eq!(forest.descendant_count(b), 0);
        assert_eq!(forest.descendant_count(unknown), 0);

        // Collapsing a branch preserves its structural descendant count for `+N` badges.
        apply_and_sync(
            &mut state,
            &mut forest,
            Command::ToggleMindMapNodeCollapse { node_id: a },
        );
        assert_eq!(forest.descendant_count(a), 3);

        // Ancestor chains ordered from root down to direct parent (excluding self).
        assert!(forest.ancestor_chain(root).is_empty());
        assert_eq!(forest.ancestor_chain(a), vec![root]);
        assert_eq!(forest.ancestor_chain(b), vec![root]);
        assert_eq!(forest.ancestor_chain(a1), vec![root, a]);
        assert_eq!(forest.ancestor_chain(a2), vec![root, a]);
        assert_eq!(forest.ancestor_chain(a1_child), vec![root, a, a1]);
        assert!(forest.ancestor_chain(unknown).is_empty());

        // Subtree membership checks.
        assert!(forest.is_in_subtree(root, root));
        assert!(forest.is_in_subtree(root, a1_child));
        assert!(forest.is_in_subtree(a, a1_child));
        assert!(!forest.is_in_subtree(a, b));
        assert!(!forest.is_in_subtree(a1_child, root));
        assert!(!forest.is_in_subtree(root, unknown));

        // Cycle safety on a corrupted 2-cycle snapshot.
        let mut corrupt = WorkspaceSnapshot::default();
        let card_id = CardId::new();
        let cyc_a = MindMapNodeId::new();
        let cyc_b = MindMapNodeId::new();
        corrupt.mindmap_nodes.insert(
            cyc_a,
            MindMapNode {
                id: cyc_a,
                card_id,
                parent_id: Some(cyc_b),
                x: 0.0,
                y: 0.0,
                collapsed: false,
                order_index: 0,
            },
        );
        corrupt.mindmap_nodes.insert(
            cyc_b,
            MindMapNode {
                id: cyc_b,
                card_id,
                parent_id: Some(cyc_a),
                x: 0.0,
                y: 0.0,
                collapsed: false,
                order_index: 0,
            },
        );
        let corrupt_forest = ForestIndex::rebuild(&corrupt);
        assert_eq!(corrupt_forest.descendant_count(cyc_a), 1);
        assert_eq!(corrupt_forest.ancestor_chain(cyc_a), vec![cyc_b]);
        assert!(corrupt_forest.is_in_subtree(cyc_b, cyc_a));
        assert!(!corrupt_forest.is_in_subtree(unknown, cyc_a));
    }

    #[test]
    fn hoist_scoped_visibility_restricts_nodes_and_edges_to_focused_subtree() {
        let mut state = WorkspaceState::new();
        let mut forest = ForestIndex::new();

        let r1 = add_card_and_node(&mut state, &mut forest, None, Some(0), 1);
        let a = add_card_and_node(&mut state, &mut forest, Some(r1), Some(0), 2);
        let b = add_card_and_node(&mut state, &mut forest, Some(r1), Some(1), 3);
        let a1 = add_card_and_node(&mut state, &mut forest, Some(a), Some(0), 4);
        let a2 = add_card_and_node(&mut state, &mut forest, Some(a), Some(1), 5);
        let a1_child = add_card_and_node(&mut state, &mut forest, Some(a1), Some(0), 6);
        let b1 = add_card_and_node(&mut state, &mut forest, Some(b), Some(0), 7);
        let r2 = add_card_and_node(&mut state, &mut forest, None, Some(1), 8);
        let r2_child = add_card_and_node(&mut state, &mut forest, Some(r2), Some(0), 9);

        // `None` hoist root delegates to full forest.
        assert_eq!(
            forest.visible_node_ids_scoped(state.snapshot(), None),
            forest.visible_node_ids(state.snapshot())
        );
        assert_eq!(
            forest.visible_edges_scoped(state.snapshot(), None),
            forest.visible_edges(state.snapshot())
        );

        // Missing hoist root also falls back to full forest.
        let missing = MindMapNodeId::new();
        assert_eq!(
            forest.visible_node_ids_scoped(state.snapshot(), Some(missing)),
            forest.visible_node_ids(state.snapshot())
        );
        assert_eq!(
            forest.visible_edges_scoped(state.snapshot(), Some(missing)),
            forest.visible_edges(state.snapshot())
        );

        // Hoist on `a`: only `a` and its descendants/edges are visible (no `(r1, a)` edge).
        assert_eq!(
            forest.visible_node_ids_scoped(state.snapshot(), Some(a)),
            vec![a, a1, a1_child, a2]
        );
        assert_eq!(
            forest.visible_edges_scoped(state.snapshot(), Some(a)),
            vec![(a, a1), (a1, a1_child), (a, a2)]
        );
        assert!(!forest
            .visible_node_ids_scoped(state.snapshot(), Some(a))
            .contains(&r2_child));

        // Collapse `a1` inside hoisted subtree `a`.
        apply_and_sync(
            &mut state,
            &mut forest,
            Command::ToggleMindMapNodeCollapse { node_id: a1 },
        );
        assert_eq!(
            forest.visible_node_ids_scoped(state.snapshot(), Some(a)),
            vec![a, a1, a2]
        );
        assert_eq!(
            forest.visible_edges_scoped(state.snapshot(), Some(a)),
            vec![(a, a1), (a, a2)]
        );

        // Collapse the hoist root `a` itself: only `a` remains visible with zero edges.
        apply_and_sync(
            &mut state,
            &mut forest,
            Command::ToggleMindMapNodeCollapse { node_id: a },
        );
        assert_eq!(
            forest.visible_node_ids_scoped(state.snapshot(), Some(a)),
            vec![a]
        );
        assert!(forest
            .visible_edges_scoped(state.snapshot(), Some(a))
            .is_empty());
        assert_eq!(forest.visible_node_ids(state.snapshot()).len(), 6);
        assert!(forest.visible_node_ids(state.snapshot()).contains(&b1));
    }

    #[test]
    fn navigate_direction_handles_tree_topology_siblings_and_spatial_fallback() {
        let mut state = WorkspaceState::new();
        let mut forest = ForestIndex::new();

        // Tree 1
        let r1 = add_positioned_node(&mut state, &mut forest, None, 0.0, 100.0, 0, 1);
        let c1 = add_positioned_node(&mut state, &mut forest, Some(r1), 300.0, 0.0, 0, 2);
        let c2 = add_positioned_node(&mut state, &mut forest, Some(r1), 300.0, 100.0, 1, 3);
        let c3 = add_positioned_node(&mut state, &mut forest, Some(r1), 300.0, 200.0, 2, 4);
        let g1 = add_positioned_node(&mut state, &mut forest, Some(c1), 600.0, 0.0, 0, 5);

        // Tree 2 below Tree 1
        let r2 = add_positioned_node(&mut state, &mut forest, None, 0.0, 400.0, 1, 6);
        let r2_c1 = add_positioned_node(&mut state, &mut forest, Some(r2), 300.0, 400.0, 0, 7);

        let snap = state.snapshot();

        // Right: moves to first visible child.
        assert_eq!(
            forest.navigate_direction(snap, r1, NavDirection::Right, None),
            Some(c1)
        );
        assert_eq!(
            forest.navigate_direction(snap, c1, NavDirection::Right, None),
            Some(g1)
        );
        assert_eq!(
            forest.navigate_direction(snap, g1, NavDirection::Right, None),
            None
        );

        // Right spatial fallback from leaf `c2` finds `g1` to its right.
        assert_eq!(
            forest.navigate_direction(snap, c2, NavDirection::Right, None),
            Some(g1)
        );

        // Left: moves to parent; root with nothing to its left returns None.
        assert_eq!(
            forest.navigate_direction(snap, g1, NavDirection::Left, None),
            Some(c1)
        );
        assert_eq!(
            forest.navigate_direction(snap, c2, NavDirection::Left, None),
            Some(r1)
        );
        assert_eq!(
            forest.navigate_direction(snap, r1, NavDirection::Left, None),
            None
        );

        // Up/Down: sibling navigation among children and roots.
        assert_eq!(
            forest.navigate_direction(snap, c1, NavDirection::Down, None),
            Some(c2)
        );
        assert_eq!(
            forest.navigate_direction(snap, c2, NavDirection::Down, None),
            Some(c3)
        );
        assert_eq!(
            forest.navigate_direction(snap, c3, NavDirection::Up, None),
            Some(c2)
        );
        assert_eq!(
            forest.navigate_direction(snap, c2, NavDirection::Up, None),
            Some(c1)
        );
        assert_eq!(
            forest.navigate_direction(snap, r1, NavDirection::Down, None),
            Some(r2)
        );
        assert_eq!(
            forest.navigate_direction(snap, r2, NavDirection::Up, None),
            Some(r1)
        );

        // Up/Down spatial fallback at sibling boundaries favors vertical alignment.
        assert_eq!(
            forest.navigate_direction(snap, c3, NavDirection::Down, None),
            Some(r2_c1)
        );
        assert_eq!(
            forest.navigate_direction(snap, r2_c1, NavDirection::Up, None),
            Some(c3)
        );

        // Hoist scoping restricts navigation to the focused subtree.
        assert_eq!(
            forest.navigate_direction(snap, c1, NavDirection::Left, Some(c1)),
            None
        );
        assert_eq!(
            forest.navigate_direction(snap, c1, NavDirection::Right, Some(c1)),
            Some(g1)
        );
        assert_eq!(
            forest.navigate_direction(snap, g1, NavDirection::Left, Some(c1)),
            Some(c1)
        );
        assert_eq!(
            forest.navigate_direction(snap, c1, NavDirection::Down, Some(c1)),
            None
        );

        // Collapsed node hides its children from Right navigation.
        apply_and_sync(
            &mut state,
            &mut forest,
            Command::ToggleMindMapNodeCollapse { node_id: c1 },
        );
        assert_eq!(
            forest.navigate_direction(state.snapshot(), c1, NavDirection::Right, None),
            None
        );
    }

    #[test]
    fn sibling_insert_slot_computes_deterministic_order_and_rejects_cycles() {
        let mut state = WorkspaceState::new();
        let mut forest = ForestIndex::new();

        // Roots: [r1, r2, r3]
        let r1 = add_card_and_node(&mut state, &mut forest, None, Some(0), 1);
        let r2 = add_card_and_node(&mut state, &mut forest, None, Some(1), 2);
        let r3 = add_card_and_node(&mut state, &mut forest, None, Some(2), 3);

        // Children of r1: [c1, c2, c3]
        let c1 = add_card_and_node(&mut state, &mut forest, Some(r1), Some(0), 4);
        let c2 = add_card_and_node(&mut state, &mut forest, Some(r1), Some(1), 5);
        let c3 = add_card_and_node(&mut state, &mut forest, Some(r1), Some(2), 6);

        // Grandchild under c1
        let g1 = add_card_and_node(&mut state, &mut forest, Some(c1), Some(0), 7);

        // Child under r2
        let r2_c1 = add_card_and_node(&mut state, &mut forest, Some(r2), Some(0), 8);

        let unknown = MindMapNodeId::new();

        // Root sibling reordering (same parent: None).
        // Filtered list for r3 is [r1, r2].
        assert_eq!(
            forest.target_parent_and_order_for_slot(r3, SiblingInsertSlot::Before(r1)),
            Some((None, 0))
        );
        assert_eq!(
            forest.target_parent_and_order_for_slot(r3, SiblingInsertSlot::After(r1)),
            Some((None, 1))
        );
        assert_eq!(
            forest.target_parent_and_order_for_slot(r3, SiblingInsertSlot::After(r2)),
            Some((None, 2))
        );
        // Filtered list for r1 is [r2, r3].
        assert_eq!(
            forest.target_parent_and_order_for_slot(r1, SiblingInsertSlot::Before(r2)),
            Some((None, 0))
        );
        assert_eq!(
            forest.target_parent_and_order_for_slot(r1, SiblingInsertSlot::After(r2)),
            Some((None, 1))
        );
        assert_eq!(
            forest.target_parent_and_order_for_slot(r1, SiblingInsertSlot::Before(r3)),
            Some((None, 1))
        );
        assert_eq!(
            forest.target_parent_and_order_for_slot(r1, SiblingInsertSlot::After(r3)),
            Some((None, 2))
        );

        // Child sibling reordering within the same parent (Some(r1)).
        // Filtered list for c1 is [c2, c3].
        assert_eq!(
            forest.target_parent_and_order_for_slot(c1, SiblingInsertSlot::Before(c2)),
            Some((Some(r1), 0))
        );
        assert_eq!(
            forest.target_parent_and_order_for_slot(c1, SiblingInsertSlot::After(c2)),
            Some((Some(r1), 1))
        );
        assert_eq!(
            forest.target_parent_and_order_for_slot(c1, SiblingInsertSlot::Before(c3)),
            Some((Some(r1), 1))
        );
        assert_eq!(
            forest.target_parent_and_order_for_slot(c1, SiblingInsertSlot::After(c3)),
            Some((Some(r1), 2))
        );
        // Filtered list for c3 is [c1, c2].
        assert_eq!(
            forest.target_parent_and_order_for_slot(c3, SiblingInsertSlot::Before(c1)),
            Some((Some(r1), 0))
        );
        assert_eq!(
            forest.target_parent_and_order_for_slot(c3, SiblingInsertSlot::After(c1)),
            Some((Some(r1), 1))
        );

        // Moving across parents (r2_c1 inserted among r1's children [c1, c2, c3]).
        assert_eq!(
            forest.target_parent_and_order_for_slot(r2_c1, SiblingInsertSlot::Before(c1)),
            Some((Some(r1), 0))
        );
        assert_eq!(
            forest.target_parent_and_order_for_slot(r2_c1, SiblingInsertSlot::After(c1)),
            Some((Some(r1), 1))
        );
        assert_eq!(
            forest.target_parent_and_order_for_slot(r2_c1, SiblingInsertSlot::Before(c2)),
            Some((Some(r1), 1))
        );
        assert_eq!(
            forest.target_parent_and_order_for_slot(r2_c1, SiblingInsertSlot::After(c3)),
            Some((Some(r1), 3))
        );

        // Moving a child to root level relative to an existing root.
        assert_eq!(
            forest.target_parent_and_order_for_slot(c2, SiblingInsertSlot::Before(r2)),
            Some((None, 1))
        );
        assert_eq!(
            forest.target_parent_and_order_for_slot(c2, SiblingInsertSlot::After(r2)),
            Some((None, 2))
        );

        // Moving a root under another tree's parent via a sibling slot.
        assert_eq!(
            forest.target_parent_and_order_for_slot(r3, SiblingInsertSlot::Before(r2_c1)),
            Some((Some(r2), 0))
        );
        assert_eq!(
            forest.target_parent_and_order_for_slot(r3, SiblingInsertSlot::After(r2_c1)),
            Some((Some(r2), 1))
        );

        // Reject self-target and unknown target.
        assert_eq!(
            forest.target_parent_and_order_for_slot(c1, SiblingInsertSlot::Before(c1)),
            None
        );
        assert_eq!(
            forest.target_parent_and_order_for_slot(c1, SiblingInsertSlot::After(c1)),
            None
        );
        assert_eq!(
            forest.target_parent_and_order_for_slot(c1, SiblingInsertSlot::Before(unknown)),
            None
        );
        assert_eq!(
            forest.target_parent_and_order_for_slot(c1, SiblingInsertSlot::After(unknown)),
            None
        );

        // Reject cycles: ancestor dropped before/after its own child or deeper descendant.
        assert_eq!(
            forest.target_parent_and_order_for_slot(r1, SiblingInsertSlot::Before(c1)),
            None
        );
        assert_eq!(
            forest.target_parent_and_order_for_slot(r1, SiblingInsertSlot::After(c2)),
            None
        );
        assert_eq!(
            forest.target_parent_and_order_for_slot(r1, SiblingInsertSlot::Before(g1)),
            None
        );
        assert_eq!(
            forest.target_parent_and_order_for_slot(r1, SiblingInsertSlot::After(g1)),
            None
        );
        assert_eq!(
            forest.target_parent_and_order_for_slot(c1, SiblingInsertSlot::Before(g1)),
            None
        );
        assert_eq!(
            forest.target_parent_and_order_for_slot(c1, SiblingInsertSlot::After(g1)),
            None
        );

        // `can_reparent_as_child` checks valid moves, self, unknown, and ancestor cycles.
        assert!(forest.can_reparent_as_child(r3, r1));
        assert!(forest.can_reparent_as_child(c2, r2));
        assert!(forest.can_reparent_as_child(g1, r1));
        assert!(!forest.can_reparent_as_child(r1, r1));
        assert!(!forest.can_reparent_as_child(r1, c1));
        assert!(!forest.can_reparent_as_child(r1, g1));
        assert!(!forest.can_reparent_as_child(c1, g1));
        assert!(!forest.can_reparent_as_child(unknown, r1));
        assert!(!forest.can_reparent_as_child(r1, unknown));
    }
}
