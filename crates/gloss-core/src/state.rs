//! Authoritative workspace state machine, undo/redo stack, and query helpers.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::command::{Command, CoreError, DomainEvent, MindMapInsertSpec};
use crate::id::{AnchorId, CardId, DocumentId, LinkId, MindMapNodeId};
use crate::model::{
    Anchor, AnchorPayload, AnnotationColor, Card, CardLink, Document, DocumentFingerprint,
    DocumentFormat, MindMapNode, NormQuad, NormRect,
};

/// Serializable snapshot of all persisted workspace entities.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceSnapshot {
    pub documents: BTreeMap<DocumentId, Document>,
    pub anchors: BTreeMap<AnchorId, Anchor>,
    pub cards: BTreeMap<CardId, Card>,
    pub mindmap_nodes: BTreeMap<MindMapNodeId, MindMapNode>,
    pub card_links: BTreeMap<LinkId, CardLink>,
    #[serde(default)]
    pub next_card_seq_no: u64,
}

impl WorkspaceSnapshot {
    /// Serializes this workspace snapshot into compact JSON.
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self)
    }

    /// Serializes this workspace snapshot into pretty-printed JSON.
    pub fn to_json_pretty(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    /// Deserializes a workspace snapshot from JSON.
    pub fn from_json(json: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(json)
    }
}

#[derive(Debug, Clone, PartialEq)]
struct NodePositionDelta {
    node_id: MindMapNodeId,
    from_x: f32,
    from_y: f32,
    to_x: f32,
    to_y: f32,
}

#[derive(Debug, Clone, PartialEq)]
struct MergeCardsUndo {
    target_card_before: Card,
    target_card_after: Card,
    source_card: Card,
    source_node: MindMapNode,
    updated_nodes: Vec<(MindMapNode, MindMapNode)>,
    removed_links: Vec<CardLink>,
    created_links: Vec<CardLink>,
}

#[derive(Debug, Clone, PartialEq)]
struct DeleteCardPermanentlyUndo {
    removed_anchors: Vec<Anchor>,
    removed_card: Card,
    top_down_removed_nodes: Vec<MindMapNode>,
    reparented_children: Vec<(MindMapNode, MindMapNode)>,
    removed_links: Vec<CardLink>,
}

#[derive(Debug, Clone, PartialEq)]
enum UndoEntry {
    CreateEntities {
        anchor: Option<Anchor>,
        card: Card,
        node: Option<MindMapNode>,
    },
    UpdateAnchor {
        before: Anchor,
        after: Anchor,
        card: Option<(Card, Card)>,
    },
    UpdateCard {
        before: Card,
        after: Card,
    },
    BatchUpdateCardsAndAnchors {
        cards: Vec<(Card, Card)>,
        anchors: Vec<(Anchor, Anchor)>,
    },
    DeleteCardPermanently(Box<DeleteCardPermanentlyUndo>),
    CreateMindMapNode(MindMapNode),
    MoveNodes(Vec<NodePositionDelta>),
    UpdateMindMapNode {
        before: MindMapNode,
        after: MindMapNode,
    },
    BatchUpdateMindMapNodes(Vec<(MindMapNode, MindMapNode)>),
    RemoveMindMapNodeReparent {
        removed: MindMapNode,
        reparented_children: Vec<(MindMapNode, MindMapNode)>,
    },
    BatchRemoveMindMapNodesReparent {
        top_down_removed: Vec<MindMapNode>,
        reparented_children: Vec<(MindMapNode, MindMapNode)>,
    },
    RemoveMindMapSubtree {
        top_down_nodes: Vec<MindMapNode>,
    },
    GroupMindMapNodes {
        group_card: Card,
        group_node: MindMapNode,
        reparented_children: Vec<(MindMapNode, MindMapNode)>,
    },
    MergeCards(Box<MergeCardsUndo>),
    CreateCardLink(CardLink),
    RemoveCardLink(CardLink),
}

impl UndoEntry {
    fn apply_backward(&self, snapshot: &mut WorkspaceSnapshot) -> Vec<DomainEvent> {
        match self {
            Self::CreateEntities { anchor, card, node } => {
                let mut events = Vec::new();
                if let Some(node) = node {
                    snapshot.mindmap_nodes.remove(&node.id);
                    events.push(DomainEvent::MindMapNodeRemoved(node.id));
                }
                snapshot.cards.remove(&card.id);
                events.push(DomainEvent::CardRemoved(card.id));
                if let Some(anchor) = anchor {
                    snapshot.anchors.remove(&anchor.id);
                    events.push(DomainEvent::AnchorRemoved(anchor.id));
                }
                events
            }
            Self::UpdateAnchor { before, card, .. } => {
                let mut events = Vec::with_capacity(1 + usize::from(card.is_some()));
                snapshot.anchors.insert(before.id, before.clone());
                events.push(DomainEvent::AnchorUpdated(before.clone()));
                if let Some((before_card, _)) = card {
                    snapshot.cards.insert(before_card.id, before_card.clone());
                    events.push(DomainEvent::CardUpdated(before_card.clone()));
                }
                events
            }
            Self::UpdateCard { before, .. } => {
                snapshot.cards.insert(before.id, before.clone());
                vec![DomainEvent::CardUpdated(before.clone())]
            }
            Self::BatchUpdateCardsAndAnchors { cards, anchors } => {
                let mut events = Vec::with_capacity(cards.len() + anchors.len());
                for (before, _) in cards {
                    snapshot.cards.insert(before.id, before.clone());
                    events.push(DomainEvent::CardUpdated(before.clone()));
                }
                for (before, _) in anchors {
                    snapshot.anchors.insert(before.id, before.clone());
                    events.push(DomainEvent::AnchorUpdated(before.clone()));
                }
                events
            }
            Self::DeleteCardPermanently(del) => {
                let DeleteCardPermanentlyUndo {
                    removed_anchors,
                    removed_card,
                    top_down_removed_nodes,
                    reparented_children,
                    removed_links,
                } = del.as_ref();
                let mut events = Vec::with_capacity(
                    removed_anchors.len()
                        + 1
                        + top_down_removed_nodes.len()
                        + reparented_children.len()
                        + removed_links.len(),
                );
                // 1. Recreate anchors before recreating the card referencing them.
                for anchor in removed_anchors {
                    snapshot.anchors.insert(anchor.id, anchor.clone());
                    events.push(DomainEvent::AnchorCreated(anchor.clone()));
                }
                // 2. Recreate card before recreating nodes and links referencing it.
                snapshot.cards.insert(removed_card.id, removed_card.clone());
                events.push(DomainEvent::CardCreated(removed_card.clone()));
                // 3. Recreate removed nodes top-down (parents strictly before children).
                for node in top_down_removed_nodes {
                    snapshot.mindmap_nodes.insert(node.id, node.clone());
                    events.push(DomainEvent::MindMapNodeCreated(node.clone()));
                }
                // 4. Restore reparented surviving children back under their original parents.
                for (before, _) in reparented_children {
                    snapshot.mindmap_nodes.insert(before.id, before.clone());
                    events.push(DomainEvent::MindMapNodeUpdated(before.clone()));
                }
                // 5. Recreate removed links.
                for link in removed_links {
                    snapshot.card_links.insert(link.id, link.clone());
                    events.push(DomainEvent::CardLinkCreated(link.clone()));
                }
                events
            }
            Self::CreateMindMapNode(node) => {
                snapshot.mindmap_nodes.remove(&node.id);
                vec![DomainEvent::MindMapNodeRemoved(node.id)]
            }
            Self::MoveNodes(deltas) => {
                let mut events = Vec::with_capacity(deltas.len());
                for delta in deltas.iter().rev() {
                    if let Some(node) = snapshot.mindmap_nodes.get_mut(&delta.node_id) {
                        node.x = delta.from_x;
                        node.y = delta.from_y;
                        events.push(DomainEvent::MindMapNodeMoved {
                            node_id: delta.node_id,
                            x: delta.from_x,
                            y: delta.from_y,
                            debounced: false,
                        });
                    }
                }
                events
            }
            Self::UpdateMindMapNode { before, .. } => {
                snapshot.mindmap_nodes.insert(before.id, before.clone());
                vec![DomainEvent::MindMapNodeUpdated(before.clone())]
            }
            Self::BatchUpdateMindMapNodes(nodes) => {
                let mut events = Vec::with_capacity(nodes.len());
                for (before, _) in nodes.iter().rev() {
                    snapshot.mindmap_nodes.insert(before.id, before.clone());
                    events.push(DomainEvent::MindMapNodeUpdated(before.clone()));
                }
                events
            }
            Self::RemoveMindMapNodeReparent {
                removed,
                reparented_children,
            } => {
                let mut events = Vec::with_capacity(1 + reparented_children.len());
                // Re-insert the parent before restoring children's parent_id to satisfy FK order.
                snapshot.mindmap_nodes.insert(removed.id, removed.clone());
                events.push(DomainEvent::MindMapNodeCreated(removed.clone()));
                for (before, _) in reparented_children {
                    snapshot.mindmap_nodes.insert(before.id, before.clone());
                    events.push(DomainEvent::MindMapNodeUpdated(before.clone()));
                }
                events
            }
            Self::BatchRemoveMindMapNodesReparent {
                top_down_removed,
                reparented_children,
            } => {
                let mut events =
                    Vec::with_capacity(top_down_removed.len() + reparented_children.len());
                // Re-insert removed nodes top-down before restoring surviving children's parent_id.
                for node in top_down_removed {
                    snapshot.mindmap_nodes.insert(node.id, node.clone());
                    events.push(DomainEvent::MindMapNodeCreated(node.clone()));
                }
                for (before, _) in reparented_children {
                    snapshot.mindmap_nodes.insert(before.id, before.clone());
                    events.push(DomainEvent::MindMapNodeUpdated(before.clone()));
                }
                events
            }
            Self::RemoveMindMapSubtree { top_down_nodes } => {
                let mut events = Vec::with_capacity(top_down_nodes.len());
                // Recreate parents before children to satisfy FK order.
                for node in top_down_nodes {
                    snapshot.mindmap_nodes.insert(node.id, node.clone());
                    events.push(DomainEvent::MindMapNodeCreated(node.clone()));
                }
                events
            }
            Self::GroupMindMapNodes {
                group_card,
                group_node,
                reparented_children,
            } => {
                let mut events = Vec::with_capacity(reparented_children.len() + 2);
                // Restore children's old parent_id BEFORE removing the group node and card.
                for (before, _) in reparented_children {
                    snapshot.mindmap_nodes.insert(before.id, before.clone());
                    events.push(DomainEvent::MindMapNodeUpdated(before.clone()));
                }
                snapshot.mindmap_nodes.remove(&group_node.id);
                events.push(DomainEvent::MindMapNodeRemoved(group_node.id));
                snapshot.cards.remove(&group_card.id);
                events.push(DomainEvent::CardRemoved(group_card.id));
                events
            }
            Self::MergeCards(merge) => {
                let MergeCardsUndo {
                    target_card_before,
                    source_card,
                    source_node,
                    updated_nodes,
                    removed_links,
                    created_links,
                    ..
                } = merge.as_ref();
                let mut events = Vec::with_capacity(
                    3 + updated_nodes.len() + created_links.len() + removed_links.len(),
                );
                // 1. Recreate source card before anything references it.
                snapshot.cards.insert(source_card.id, source_card.clone());
                events.push(DomainEvent::CardCreated(source_card.clone()));
                // 2. Restore target card to its pre-merge state.
                snapshot
                    .cards
                    .insert(target_card_before.id, target_card_before.clone());
                events.push(DomainEvent::CardUpdated(target_card_before.clone()));
                // 3. Recreate source node before restoring reparented children.
                snapshot
                    .mindmap_nodes
                    .insert(source_node.id, source_node.clone());
                events.push(DomainEvent::MindMapNodeCreated(source_node.clone()));
                // 4. Restore updated nodes (children and any other nodes referencing source_card).
                for (before, _) in updated_nodes {
                    snapshot.mindmap_nodes.insert(before.id, before.clone());
                    events.push(DomainEvent::MindMapNodeUpdated(before.clone()));
                }
                // 5. Remove redirected links before recreating original links.
                for link in created_links {
                    snapshot.card_links.remove(&link.id);
                    events.push(DomainEvent::CardLinkRemoved(link.id));
                }
                // 6. Recreate original links involving source_card.
                for link in removed_links {
                    snapshot.card_links.insert(link.id, link.clone());
                    events.push(DomainEvent::CardLinkCreated(link.clone()));
                }
                events
            }
            Self::CreateCardLink(link) => {
                snapshot.card_links.remove(&link.id);
                vec![DomainEvent::CardLinkRemoved(link.id)]
            }
            Self::RemoveCardLink(link) => {
                snapshot.card_links.insert(link.id, link.clone());
                vec![DomainEvent::CardLinkCreated(link.clone())]
            }
        }
    }

    fn apply_forward(&self, snapshot: &mut WorkspaceSnapshot) -> Vec<DomainEvent> {
        match self {
            Self::CreateEntities { anchor, card, node } => {
                let mut events = Vec::new();
                if let Some(anchor) = anchor {
                    snapshot.anchors.insert(anchor.id, anchor.clone());
                    events.push(DomainEvent::AnchorCreated(anchor.clone()));
                }
                snapshot.cards.insert(card.id, card.clone());
                events.push(DomainEvent::CardCreated(card.clone()));
                if let Some(node) = node {
                    snapshot.mindmap_nodes.insert(node.id, node.clone());
                    events.push(DomainEvent::MindMapNodeCreated(node.clone()));
                }
                events
            }
            Self::UpdateAnchor { after, card, .. } => {
                let mut events = Vec::with_capacity(1 + usize::from(card.is_some()));
                snapshot.anchors.insert(after.id, after.clone());
                events.push(DomainEvent::AnchorUpdated(after.clone()));
                if let Some((_, after_card)) = card {
                    snapshot.cards.insert(after_card.id, after_card.clone());
                    events.push(DomainEvent::CardUpdated(after_card.clone()));
                }
                events
            }
            Self::UpdateCard { after, .. } => {
                snapshot.cards.insert(after.id, after.clone());
                vec![DomainEvent::CardUpdated(after.clone())]
            }
            Self::BatchUpdateCardsAndAnchors { cards, anchors } => {
                let mut events = Vec::with_capacity(anchors.len() + cards.len());
                for (_, after) in anchors {
                    snapshot.anchors.insert(after.id, after.clone());
                    events.push(DomainEvent::AnchorUpdated(after.clone()));
                }
                for (_, after) in cards {
                    snapshot.cards.insert(after.id, after.clone());
                    events.push(DomainEvent::CardUpdated(after.clone()));
                }
                events
            }
            Self::DeleteCardPermanently(del) => {
                let DeleteCardPermanentlyUndo {
                    removed_anchors,
                    removed_card,
                    top_down_removed_nodes,
                    reparented_children,
                    removed_links,
                } = del.as_ref();
                let mut events = Vec::with_capacity(
                    reparented_children.len()
                        + top_down_removed_nodes.len()
                        + removed_links.len()
                        + 1
                        + removed_anchors.len(),
                );
                // 1. Reparent surviving children BEFORE removing parent nodes (ON DELETE RESTRICT).
                for (_, after) in reparented_children {
                    snapshot.mindmap_nodes.insert(after.id, after.clone());
                    events.push(DomainEvent::MindMapNodeUpdated(after.clone()));
                }
                // 2. Remove nodes referencing this card bottom-up.
                for node in top_down_removed_nodes.iter().rev() {
                    snapshot.mindmap_nodes.remove(&node.id);
                    events.push(DomainEvent::MindMapNodeRemoved(node.id));
                }
                // 3. Remove links referencing this card.
                for link in removed_links {
                    snapshot.card_links.remove(&link.id);
                    events.push(DomainEvent::CardLinkRemoved(link.id));
                }
                // 4. Remove the card itself.
                snapshot.cards.remove(&removed_card.id);
                events.push(DomainEvent::CardRemoved(removed_card.id));
                // 5. Remove anchors exclusively bound to this card.
                for anchor in removed_anchors {
                    snapshot.anchors.remove(&anchor.id);
                    events.push(DomainEvent::AnchorRemoved(anchor.id));
                }
                events
            }
            Self::CreateMindMapNode(node) => {
                snapshot.mindmap_nodes.insert(node.id, node.clone());
                vec![DomainEvent::MindMapNodeCreated(node.clone())]
            }
            Self::MoveNodes(deltas) => {
                let mut events = Vec::with_capacity(deltas.len());
                for delta in deltas {
                    if let Some(node) = snapshot.mindmap_nodes.get_mut(&delta.node_id) {
                        node.x = delta.to_x;
                        node.y = delta.to_y;
                        events.push(DomainEvent::MindMapNodeMoved {
                            node_id: delta.node_id,
                            x: delta.to_x,
                            y: delta.to_y,
                            debounced: false,
                        });
                    }
                }
                events
            }
            Self::UpdateMindMapNode { after, .. } => {
                snapshot.mindmap_nodes.insert(after.id, after.clone());
                vec![DomainEvent::MindMapNodeUpdated(after.clone())]
            }
            Self::BatchUpdateMindMapNodes(nodes) => {
                let mut events = Vec::with_capacity(nodes.len());
                for (_, after) in nodes {
                    snapshot.mindmap_nodes.insert(after.id, after.clone());
                    events.push(DomainEvent::MindMapNodeUpdated(after.clone()));
                }
                events
            }
            Self::RemoveMindMapNodeReparent {
                removed,
                reparented_children,
            } => {
                let mut events = Vec::with_capacity(1 + reparented_children.len());
                // Reparent children before deleting parent to satisfy FK order.
                for (_, after) in reparented_children {
                    snapshot.mindmap_nodes.insert(after.id, after.clone());
                    events.push(DomainEvent::MindMapNodeUpdated(after.clone()));
                }
                snapshot.mindmap_nodes.remove(&removed.id);
                events.push(DomainEvent::MindMapNodeRemoved(removed.id));
                events
            }
            Self::BatchRemoveMindMapNodesReparent {
                top_down_removed,
                reparented_children,
            } => {
                let mut events =
                    Vec::with_capacity(reparented_children.len() + top_down_removed.len());
                // Reparent surviving children before deleting any removed nodes.
                for (_, after) in reparented_children {
                    snapshot.mindmap_nodes.insert(after.id, after.clone());
                    events.push(DomainEvent::MindMapNodeUpdated(after.clone()));
                }
                // Remove selected nodes bottom-up to satisfy ON DELETE RESTRICT.
                for node in top_down_removed.iter().rev() {
                    snapshot.mindmap_nodes.remove(&node.id);
                    events.push(DomainEvent::MindMapNodeRemoved(node.id));
                }
                events
            }
            Self::RemoveMindMapSubtree { top_down_nodes } => {
                let mut events = Vec::with_capacity(top_down_nodes.len());
                // Remove children before parents to satisfy FK order.
                for node in top_down_nodes.iter().rev() {
                    snapshot.mindmap_nodes.remove(&node.id);
                    events.push(DomainEvent::MindMapNodeRemoved(node.id));
                }
                events
            }
            Self::GroupMindMapNodes {
                group_card,
                group_node,
                reparented_children,
            } => {
                let mut events = Vec::with_capacity(2 + reparented_children.len());
                // Create card, then node, then reparent children to satisfy FK order.
                snapshot.cards.insert(group_card.id, group_card.clone());
                events.push(DomainEvent::CardCreated(group_card.clone()));
                snapshot
                    .mindmap_nodes
                    .insert(group_node.id, group_node.clone());
                events.push(DomainEvent::MindMapNodeCreated(group_node.clone()));
                for (_, after) in reparented_children {
                    snapshot.mindmap_nodes.insert(after.id, after.clone());
                    events.push(DomainEvent::MindMapNodeUpdated(after.clone()));
                }
                events
            }
            Self::MergeCards(merge) => {
                let MergeCardsUndo {
                    target_card_after,
                    source_card,
                    source_node,
                    updated_nodes,
                    removed_links,
                    created_links,
                    ..
                } = merge.as_ref();
                let mut events = Vec::with_capacity(
                    3 + removed_links.len() + created_links.len() + updated_nodes.len(),
                );
                // 1. Update merged target card (now owns all anchors/content).
                snapshot
                    .cards
                    .insert(target_card_after.id, target_card_after.clone());
                events.push(DomainEvent::CardUpdated(target_card_after.clone()));
                // 2. Remove old links referencing source_card before deleting source_card.
                for link in removed_links {
                    snapshot.card_links.remove(&link.id);
                    events.push(DomainEvent::CardLinkRemoved(link.id));
                }
                // 3. Create redirected deduplicated links pointing to/from target_card.
                for link in created_links {
                    snapshot.card_links.insert(link.id, link.clone());
                    events.push(DomainEvent::CardLinkCreated(link.clone()));
                }
                // 4. Reparent children & redirect any other nodes away from source_node/source_card.
                for (_, after) in updated_nodes {
                    snapshot.mindmap_nodes.insert(after.id, after.clone());
                    events.push(DomainEvent::MindMapNodeUpdated(after.clone()));
                }
                // 5. Remove source node, then source card (zero dangling FK references).
                snapshot.mindmap_nodes.remove(&source_node.id);
                events.push(DomainEvent::MindMapNodeRemoved(source_node.id));
                snapshot.cards.remove(&source_card.id);
                events.push(DomainEvent::CardRemoved(source_card.id));
                events
            }
            Self::CreateCardLink(link) => {
                snapshot.card_links.insert(link.id, link.clone());
                vec![DomainEvent::CardLinkCreated(link.clone())]
            }
            Self::RemoveCardLink(link) => {
                snapshot.card_links.remove(&link.id);
                vec![DomainEvent::CardLinkRemoved(link.id)]
            }
        }
    }
}

/// Reversible command history stack supporting deterministic Undo and Redo.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct UndoRedoStack {
    undo: Vec<UndoEntry>,
    redo: Vec<UndoEntry>,
}

impl UndoRedoStack {
    /// Creates an empty undo/redo history stack.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns `true` if there is at least one action available to undo.
    #[must_use]
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    /// Returns `true` if there is at least one action available to redo.
    #[must_use]
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Returns the number of entries in the undo stack.
    #[must_use]
    pub fn undo_len(&self) -> usize {
        self.undo.len()
    }

    /// Returns the number of entries in the redo stack.
    #[must_use]
    pub fn redo_len(&self) -> usize {
        self.redo.len()
    }

    /// Clears all undo and redo history.
    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }

    fn push(&mut self, entry: UndoEntry) {
        self.undo.push(entry);
        self.redo.clear();
    }

    fn pop_undo(&mut self) -> Option<UndoEntry> {
        self.undo.pop()
    }

    fn push_redo(&mut self, entry: UndoEntry) {
        self.redo.push(entry);
    }

    fn pop_redo(&mut self) -> Option<UndoEntry> {
        self.redo.pop()
    }

    fn push_undo_only(&mut self, entry: UndoEntry) {
        self.undo.push(entry);
    }
}

/// Single source of truth managing workspace entities, invariants, and undo/redo state.
#[derive(Debug, Clone, PartialEq)]
pub struct WorkspaceState {
    snapshot: WorkspaceSnapshot,
    history: UndoRedoStack,
}

impl Default for WorkspaceState {
    fn default() -> Self {
        Self::new()
    }
}

impl WorkspaceState {
    /// Creates an empty workspace state.
    #[must_use]
    pub fn new() -> Self {
        Self {
            snapshot: WorkspaceSnapshot {
                next_card_seq_no: 1,
                ..WorkspaceSnapshot::default()
            },
            history: UndoRedoStack::new(),
        }
    }

    /// Restores workspace state from a persisted [`WorkspaceSnapshot`] with empty undo/redo history.
    #[must_use]
    pub fn from_snapshot(mut snapshot: WorkspaceSnapshot) -> Self {
        let max_seq = snapshot.cards.values().map(|c| c.seq_no).max().unwrap_or(0);
        snapshot.next_card_seq_no = snapshot
            .next_card_seq_no
            .max(max_seq.saturating_add(1))
            .max(1);
        Self {
            snapshot,
            history: UndoRedoStack::new(),
        }
    }

    fn allocate_card_seq_no(&mut self) -> u64 {
        let seq = self.snapshot.next_card_seq_no.max(1);
        self.snapshot.next_card_seq_no = seq.saturating_add(1);
        seq
    }

    /// Returns a read-only view of the current workspace snapshot.
    #[must_use]
    pub fn snapshot(&self) -> &WorkspaceSnapshot {
        &self.snapshot
    }

    /// Returns `true` if an undo operation can currently be performed.
    #[must_use]
    pub fn can_undo(&self) -> bool {
        self.history.can_undo()
    }

    /// Returns `true` if a redo operation can currently be performed.
    #[must_use]
    pub fn can_redo(&self) -> bool {
        self.history.can_redo()
    }

    /// Returns `true` if setting `node_id`'s parent to `new_parent_id` would create a cycle.
    #[must_use]
    pub fn would_create_cycle(
        &self,
        node_id: MindMapNodeId,
        new_parent_id: Option<MindMapNodeId>,
    ) -> bool {
        let mut cursor = new_parent_id;
        let mut steps = 0usize;
        let max_steps = self.snapshot.mindmap_nodes.len();
        while let Some(curr) = cursor {
            if curr == node_id {
                return true;
            }
            if steps > max_steps {
                return true;
            }
            steps += 1;
            cursor = self
                .snapshot
                .mindmap_nodes
                .get(&curr)
                .and_then(|node| node.parent_id);
        }
        false
    }

    /// Returns all anchors belonging to `doc_id` on page `page_idx`.
    #[must_use]
    pub fn anchors_for_page(&self, doc_id: DocumentId, page_idx: u32) -> Vec<&Anchor> {
        self.snapshot
            .anchors
            .values()
            .filter(|anchor| anchor.doc_id == doc_id && anchor.page_idx == page_idx)
            .collect()
    }

    /// Returns all mind map nodes referencing `card_id`.
    #[must_use]
    pub fn nodes_for_card(&self, card_id: CardId) -> Vec<&MindMapNode> {
        self.snapshot
            .mindmap_nodes
            .values()
            .filter(|node| node.card_id == card_id)
            .collect()
    }

    /// Returns the card bound to `anchor_id` (primary or extra), if any.
    #[must_use]
    pub fn card_for_anchor(&self, anchor_id: AnchorId) -> Option<&Card> {
        self.snapshot
            .cards
            .values()
            .find(|card| card.has_anchor(anchor_id))
    }

    /// Finds a registered document matching `fp` for file relocation healing.
    #[must_use]
    pub fn find_document_by_fingerprint(&self, fp: &DocumentFingerprint) -> Option<&Document> {
        self.snapshot
            .documents
            .values()
            .find(|doc| &doc.fingerprint == fp)
    }

    /// Returns `(anchor_count, pure_card_count)` that would be removed if `doc_id` is deleted.
    #[must_use]
    pub fn document_impact_counts(&self, doc_id: DocumentId) -> (usize, usize) {
        let doc_anchor_ids: BTreeSet<AnchorId> = self
            .snapshot
            .anchors
            .values()
            .filter(|anchor| anchor.doc_id == doc_id)
            .map(|anchor| anchor.id)
            .collect();
        let pure_card_count = self
            .snapshot
            .cards
            .values()
            .filter(|card| {
                let all = card.all_anchor_ids();
                !all.is_empty() && all.iter().all(|aid| doc_anchor_ids.contains(aid))
            })
            .count();
        (doc_anchor_ids.len(), pure_card_count)
    }

    /// Validates and executes a [`Command`], returning ordered [`DomainEvent`]s or [`CoreError`].
    pub fn apply(&mut self, cmd: Command) -> Result<Vec<DomainEvent>, CoreError> {
        match cmd {
            Command::RegisterDocument {
                doc_id,
                title,
                file_path,
                relative_path,
                format,
                page_count,
                fingerprint,
                now_ms,
            } => self.handle_register_document(
                doc_id,
                title,
                file_path,
                relative_path,
                format,
                page_count,
                fingerprint,
                now_ms,
            ),
            Command::RelocateDocument {
                doc_id,
                new_path,
                new_relative_path,
            } => self.handle_relocate_document(doc_id, new_path, new_relative_path),
            Command::UpdateDocumentMetadata { doc_id, page_count } => {
                self.handle_update_document_metadata(doc_id, page_count)
            }
            Command::RemoveDocument { doc_id } => self.handle_remove_document(doc_id),
            Command::CreateTextExcerpt {
                doc_id,
                page_idx,
                char_start,
                char_end,
                quad_points,
                style,
                excerpt_text,
                note_markdown,
                mindmap,
                now_ms,
            } => self.handle_create_text_excerpt(
                doc_id,
                page_idx,
                char_start,
                char_end,
                quad_points,
                style,
                excerpt_text,
                note_markdown,
                mindmap,
                now_ms,
            ),
            Command::CreateRegionExcerpt {
                doc_id,
                page_idx,
                norm_rect,
                image_blob_hash,
                caption,
                note_markdown,
                mindmap,
                now_ms,
            } => self.handle_create_region_excerpt(
                doc_id,
                page_idx,
                norm_rect,
                image_blob_hash,
                caption,
                note_markdown,
                mindmap,
                now_ms,
            ),
            Command::CreateStandaloneCard {
                title_or_excerpt,
                note_markdown,
                tags,
                mindmap,
                now_ms,
            } => self.handle_create_standalone_card(
                title_or_excerpt,
                note_markdown,
                tags,
                mindmap,
                now_ms,
            ),
            Command::UpdateCardNote {
                card_id,
                note_markdown,
                now_ms,
            } => self.handle_update_card_note(card_id, note_markdown, now_ms),
            Command::UpdateCardTags {
                card_id,
                tags,
                now_ms,
            } => self.handle_update_card_tags(card_id, tags, now_ms),
            Command::SetCardTitle {
                card_id,
                title,
                now_ms,
            } => self.handle_set_card_title(card_id, title, now_ms),
            Command::SetCardsColor {
                card_ids,
                color,
                now_ms,
            } => self.handle_set_cards_color(card_ids, color, now_ms),
            Command::UpdateRegionAnchorRect {
                anchor_id,
                norm_rect,
                image_blob_hash,
                now_ms,
            } => {
                self.handle_update_region_anchor_rect(anchor_id, norm_rect, image_blob_hash, now_ms)
            }
            Command::DeleteCardPermanently { card_id } => {
                self.handle_delete_card_permanently(card_id)
            }
            Command::AddCardToMindMap {
                card_id,
                parent_id,
                x,
                y,
                order_index,
            } => self.handle_add_card_to_mindmap(card_id, parent_id, x, y, order_index),
            Command::MoveMindMapNode { node_id, x, y } => {
                self.handle_move_mindmap_node(node_id, x, y)
            }
            Command::BatchMoveMindMapNodes { moves } => self.handle_batch_move_mindmap_nodes(moves),
            Command::CommitMindMapNodeMove {
                node_id,
                from_x,
                from_y,
                to_x,
                to_y,
            } => self.handle_commit_mindmap_node_move(node_id, from_x, from_y, to_x, to_y),
            Command::CommitBatchMindMapNodeMove { deltas } => {
                self.handle_commit_batch_mindmap_node_move(deltas)
            }
            Command::ApplyMindMapLayout { positions } => {
                self.handle_apply_mindmap_layout(positions)
            }
            Command::ApplyMindMapLayoutSilent { positions } => {
                self.handle_apply_mindmap_layout_silent(positions)
            }
            Command::ReparentMindMapNode {
                node_id,
                new_parent_id,
                new_order_index,
            } => self.handle_reparent_mindmap_node(node_id, new_parent_id, new_order_index),
            Command::ToggleMindMapNodeCollapse { node_id } => {
                self.handle_toggle_mindmap_node_collapse(node_id)
            }
            Command::RemoveMindMapNode {
                node_id,
                reparent_children,
            } => self.handle_remove_mindmap_node(node_id, reparent_children),
            Command::BatchRemoveMindMapNodes { node_ids, cascade } => {
                self.handle_batch_remove_mindmap_nodes(node_ids, cascade)
            }
            Command::GroupMindMapNodes {
                node_ids,
                group_title,
                now_ms,
            } => self.handle_group_mindmap_nodes(node_ids, group_title, now_ms),
            Command::MergeCards {
                source_node_id,
                target_node_id,
                now_ms,
            } => self.handle_merge_cards(source_node_id, target_node_id, now_ms),
            Command::DetachMindMapNode { node_id } => self.handle_detach_mindmap_node(node_id),
            Command::ExpandMindMapPath { node_id } => self.handle_expand_mindmap_path(node_id),
            Command::CreateCardLink {
                source_id,
                target_id,
                label,
                now_ms,
            } => self.handle_create_card_link(source_id, target_id, label, now_ms),
            Command::RemoveCardLink { link_id } => self.handle_remove_card_link(link_id),
            Command::NavigateToCardSource { card_id } => {
                self.handle_navigate_to_card_source(card_id)
            }
            Command::Undo => self.handle_undo(),
            Command::Redo => self.handle_redo(),
        }
    }

    fn validate_mindmap_spec(&self, mindmap: Option<&MindMapInsertSpec>) -> Result<(), CoreError> {
        if let Some(spec) = mindmap {
            if let Some(parent_id) = spec.parent_id {
                if !self.snapshot.mindmap_nodes.contains_key(&parent_id) {
                    return Err(CoreError::NodeNotFound(parent_id));
                }
            }
        }
        Ok(())
    }

    fn next_order_index(&self, parent_id: Option<MindMapNodeId>) -> i32 {
        self.snapshot
            .mindmap_nodes
            .values()
            .filter(|node| node.parent_id == parent_id)
            .map(|node| node.order_index)
            .max()
            .map_or(0, |max_idx| max_idx.saturating_add(1))
    }

    fn build_mindmap_node(&self, card_id: CardId, spec: MindMapInsertSpec) -> MindMapNode {
        MindMapNode {
            id: MindMapNodeId::new(),
            card_id,
            parent_id: spec.parent_id,
            x: spec.x,
            y: spec.y,
            collapsed: false,
            order_index: self.next_order_index(spec.parent_id),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_register_document(
        &mut self,
        doc_id: Option<DocumentId>,
        title: String,
        file_path: String,
        relative_path: Option<String>,
        format: DocumentFormat,
        page_count: u32,
        fingerprint: DocumentFingerprint,
        now_ms: i64,
    ) -> Result<Vec<DomainEvent>, CoreError> {
        if let Some(id) = doc_id {
            if self.snapshot.documents.contains_key(&id) {
                return Err(CoreError::DuplicateDocument(id.to_string()));
            }
        }
        if self
            .snapshot
            .documents
            .values()
            .any(|doc| doc.file_path == file_path)
        {
            return Err(CoreError::DuplicateDocument(file_path));
        }

        let doc = Document {
            id: doc_id.unwrap_or_default(),
            title,
            file_path,
            relative_path,
            format,
            page_count,
            fingerprint,
            created_at_ms: now_ms,
        };
        self.snapshot.documents.insert(doc.id, doc.clone());
        Ok(vec![DomainEvent::DocumentRegistered(doc)])
    }

    fn handle_relocate_document(
        &mut self,
        doc_id: DocumentId,
        new_path: String,
        new_relative_path: Option<String>,
    ) -> Result<Vec<DomainEvent>, CoreError> {
        if !self.snapshot.documents.contains_key(&doc_id) {
            return Err(CoreError::DocumentNotFound(doc_id));
        }
        if self
            .snapshot
            .documents
            .values()
            .any(|doc| doc.id != doc_id && doc.file_path == new_path)
        {
            return Err(CoreError::DuplicateDocument(new_path));
        }
        if let Some(doc) = self.snapshot.documents.get_mut(&doc_id) {
            doc.file_path = new_path.clone();
            doc.relative_path = new_relative_path.clone();
        }
        Ok(vec![DomainEvent::DocumentRelocated {
            doc_id,
            new_path,
            new_relative_path,
        }])
    }

    fn handle_update_document_metadata(
        &mut self,
        doc_id: DocumentId,
        page_count: u32,
    ) -> Result<Vec<DomainEvent>, CoreError> {
        let Some(doc) = self.snapshot.documents.get_mut(&doc_id) else {
            return Err(CoreError::DocumentNotFound(doc_id));
        };
        if doc.page_count == page_count {
            return Ok(Vec::new());
        }
        doc.page_count = page_count;
        Ok(vec![DomainEvent::DocumentMetadataUpdated {
            doc_id,
            page_count,
        }])
    }

    fn handle_remove_document(
        &mut self,
        doc_id: DocumentId,
    ) -> Result<Vec<DomainEvent>, CoreError> {
        if !self.snapshot.documents.contains_key(&doc_id) {
            return Err(CoreError::DocumentNotFound(doc_id));
        }

        let doc_anchor_ids: BTreeSet<AnchorId> = self
            .snapshot
            .anchors
            .values()
            .filter(|anchor| anchor.doc_id == doc_id)
            .map(|anchor| anchor.id)
            .collect();

        let mut pure_card_ids = BTreeSet::new();
        let mut mixed_card_updates = Vec::new();
        for card in self.snapshot.cards.values() {
            let all = card.all_anchor_ids();
            if all.is_empty() || !all.iter().any(|aid| doc_anchor_ids.contains(aid)) {
                continue;
            }
            if all.iter().all(|aid| doc_anchor_ids.contains(aid)) {
                pure_card_ids.insert(card.id);
            } else {
                let remaining: Vec<AnchorId> = all
                    .into_iter()
                    .filter(|aid| !doc_anchor_ids.contains(aid))
                    .collect();
                let mut updated = card.clone();
                updated.anchor_id = remaining.first().copied();
                updated.extra_anchor_ids = remaining.into_iter().skip(1).collect();
                mixed_card_updates.push(updated);
            }
        }

        let removed_node_ids: BTreeSet<MindMapNodeId> = self
            .snapshot
            .mindmap_nodes
            .values()
            .filter(|node| pure_card_ids.contains(&node.card_id))
            .map(|node| node.id)
            .collect();
        let top_down_removed_nodes = self.order_subset_top_down(&removed_node_ids);

        let mut surviving_children: Vec<MindMapNode> = self
            .snapshot
            .mindmap_nodes
            .values()
            .filter(|node| {
                !removed_node_ids.contains(&node.id)
                    && node
                        .parent_id
                        .is_some_and(|pid| removed_node_ids.contains(&pid))
            })
            .cloned()
            .collect();
        surviving_children.sort_by_key(|node| (node.order_index, node.id));
        let reparented_children: Vec<MindMapNode> = surviving_children
            .into_iter()
            .map(|mut node| {
                let mut cursor = node.parent_id;
                let mut steps = 0usize;
                let max_steps = self.snapshot.mindmap_nodes.len();
                let nearest_surviving = loop {
                    match cursor {
                        None => break None,
                        Some(pid) if !removed_node_ids.contains(&pid) => break Some(pid),
                        Some(pid) => {
                            if steps > max_steps {
                                break None;
                            }
                            steps += 1;
                            cursor = self
                                .snapshot
                                .mindmap_nodes
                                .get(&pid)
                                .and_then(|n| n.parent_id);
                        }
                    }
                };
                node.parent_id = nearest_surviving;
                node
            })
            .collect();

        let removed_link_ids: Vec<LinkId> = self
            .snapshot
            .card_links
            .values()
            .filter(|link| {
                pure_card_ids.contains(&link.source_id) || pure_card_ids.contains(&link.target_id)
            })
            .map(|link| link.id)
            .collect();

        let mut events = Vec::with_capacity(
            mixed_card_updates.len()
                + reparented_children.len()
                + top_down_removed_nodes.len()
                + removed_link_ids.len()
                + pure_card_ids.len()
                + doc_anchor_ids.len()
                + 1,
        );

        // 1. Update cross-document merged cards first so no surviving card points at deleted anchors.
        for card in mixed_card_updates {
            self.snapshot.cards.insert(card.id, card.clone());
            events.push(DomainEvent::CardUpdated(card));
        }
        // 2. Reparent surviving child mind map nodes before deleting pure-card nodes (ON DELETE RESTRICT).
        for node in reparented_children {
            self.snapshot.mindmap_nodes.insert(node.id, node.clone());
            events.push(DomainEvent::MindMapNodeUpdated(node));
        }
        // 3. Remove mind map nodes referencing pure cards bottom-up.
        for node in top_down_removed_nodes.iter().rev() {
            self.snapshot.mindmap_nodes.remove(&node.id);
            events.push(DomainEvent::MindMapNodeRemoved(node.id));
        }
        // 4. Remove card links touching pure cards.
        for link_id in removed_link_ids {
            self.snapshot.card_links.remove(&link_id);
            events.push(DomainEvent::CardLinkRemoved(link_id));
        }
        // 5. Remove pure cards belonging solely to this document.
        for card_id in pure_card_ids {
            self.snapshot.cards.remove(&card_id);
            events.push(DomainEvent::CardRemoved(card_id));
        }
        // 6. Remove all anchors belonging to this document.
        for anchor_id in doc_anchor_ids {
            self.snapshot.anchors.remove(&anchor_id);
            events.push(DomainEvent::AnchorRemoved(anchor_id));
        }
        // 7. Remove the document itself and clear undo/redo history to prevent dangling references.
        self.snapshot.documents.remove(&doc_id);
        events.push(DomainEvent::DocumentRemoved(doc_id));
        self.history.clear();

        Ok(events)
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_create_text_excerpt(
        &mut self,
        doc_id: DocumentId,
        page_idx: u32,
        char_start: u32,
        char_end: u32,
        quad_points: Vec<NormQuad>,
        style: crate::model::AnnotationStyle,
        excerpt_text: String,
        note_markdown: String,
        mindmap: Option<MindMapInsertSpec>,
        now_ms: i64,
    ) -> Result<Vec<DomainEvent>, CoreError> {
        let doc = self
            .snapshot
            .documents
            .get(&doc_id)
            .ok_or(CoreError::DocumentNotFound(doc_id))?;
        if page_idx >= doc.page_count {
            return Err(CoreError::InvalidPageIndex {
                doc_id,
                page_idx,
                page_count: doc.page_count,
            });
        }
        if char_start >= char_end {
            return Err(CoreError::InvalidCharRange {
                char_start,
                char_end,
            });
        }
        if quad_points.is_empty() {
            return Err(CoreError::EmptyQuadPoints);
        }
        let validated_quads = quad_points
            .into_iter()
            .map(|q| NormQuad::new(q.corners))
            .collect::<Result<Vec<_>, _>>()?;
        self.validate_mindmap_spec(mindmap.as_ref())?;

        let anchor = Anchor {
            id: AnchorId::new(),
            doc_id,
            page_idx,
            payload: AnchorPayload::Text {
                char_start,
                char_end,
                quad_points: validated_quads,
                style,
            },
            created_at_ms: now_ms,
        };
        let seq_no = self.allocate_card_seq_no();
        let card = Card {
            id: CardId::new(),
            seq_no,
            anchor_id: Some(anchor.id),
            extra_anchor_ids: Vec::new(),
            custom_title: None,
            color: Some(style.color()),
            excerpt_text,
            note_markdown,
            tags: Vec::new(),
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
        };
        let node = mindmap.map(|spec| self.build_mindmap_node(card.id, spec));

        let entry = UndoEntry::CreateEntities {
            anchor: Some(anchor),
            card,
            node,
        };
        let events = entry.apply_forward(&mut self.snapshot);
        self.history.push(entry);
        Ok(events)
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_create_region_excerpt(
        &mut self,
        doc_id: DocumentId,
        page_idx: u32,
        norm_rect: NormRect,
        image_blob_hash: String,
        caption: String,
        note_markdown: String,
        mindmap: Option<MindMapInsertSpec>,
        now_ms: i64,
    ) -> Result<Vec<DomainEvent>, CoreError> {
        let doc = self
            .snapshot
            .documents
            .get(&doc_id)
            .ok_or(CoreError::DocumentNotFound(doc_id))?;
        if page_idx >= doc.page_count {
            return Err(CoreError::InvalidPageIndex {
                doc_id,
                page_idx,
                page_count: doc.page_count,
            });
        }
        let validated_rect =
            NormRect::new(norm_rect.x, norm_rect.y, norm_rect.width, norm_rect.height)?;
        if image_blob_hash.trim().is_empty() {
            return Err(CoreError::EmptyImageBlobHash);
        }
        self.validate_mindmap_spec(mindmap.as_ref())?;

        let anchor = Anchor {
            id: AnchorId::new(),
            doc_id,
            page_idx,
            payload: AnchorPayload::Region {
                norm_rect: validated_rect,
                image_blob_hash,
                color: None,
            },
            created_at_ms: now_ms,
        };
        let seq_no = self.allocate_card_seq_no();
        let card = Card {
            id: CardId::new(),
            seq_no,
            anchor_id: Some(anchor.id),
            extra_anchor_ids: Vec::new(),
            custom_title: None,
            color: None,
            excerpt_text: caption,
            note_markdown,
            tags: Vec::new(),
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
        };
        let node = mindmap.map(|spec| self.build_mindmap_node(card.id, spec));

        let entry = UndoEntry::CreateEntities {
            anchor: Some(anchor),
            card,
            node,
        };
        let events = entry.apply_forward(&mut self.snapshot);
        self.history.push(entry);
        Ok(events)
    }

    fn handle_create_standalone_card(
        &mut self,
        title_or_excerpt: String,
        note_markdown: String,
        tags: Vec<String>,
        mindmap: Option<MindMapInsertSpec>,
        now_ms: i64,
    ) -> Result<Vec<DomainEvent>, CoreError> {
        self.validate_mindmap_spec(mindmap.as_ref())?;

        let seq_no = self.allocate_card_seq_no();
        let card = Card {
            id: CardId::new(),
            seq_no,
            anchor_id: None,
            extra_anchor_ids: Vec::new(),
            custom_title: None,
            color: None,
            excerpt_text: title_or_excerpt,
            note_markdown,
            tags,
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
        };
        let node = mindmap.map(|spec| self.build_mindmap_node(card.id, spec));

        let entry = UndoEntry::CreateEntities {
            anchor: None,
            card,
            node,
        };
        let events = entry.apply_forward(&mut self.snapshot);
        self.history.push(entry);
        Ok(events)
    }

    fn handle_update_card_note(
        &mut self,
        card_id: CardId,
        note_markdown: String,
        now_ms: i64,
    ) -> Result<Vec<DomainEvent>, CoreError> {
        let before = self
            .snapshot
            .cards
            .get(&card_id)
            .cloned()
            .ok_or(CoreError::CardNotFound(card_id))?;
        let mut after = before.clone();
        after.note_markdown = note_markdown;
        after.updated_at_ms = now_ms;

        let entry = UndoEntry::UpdateCard { before, after };
        let events = entry.apply_forward(&mut self.snapshot);
        self.history.push(entry);
        Ok(events)
    }

    fn handle_update_card_tags(
        &mut self,
        card_id: CardId,
        tags: Vec<String>,
        now_ms: i64,
    ) -> Result<Vec<DomainEvent>, CoreError> {
        let before = self
            .snapshot
            .cards
            .get(&card_id)
            .cloned()
            .ok_or(CoreError::CardNotFound(card_id))?;
        let mut after = before.clone();
        after.tags = tags;
        after.updated_at_ms = now_ms;

        let entry = UndoEntry::UpdateCard { before, after };
        let events = entry.apply_forward(&mut self.snapshot);
        self.history.push(entry);
        Ok(events)
    }

    fn handle_set_card_title(
        &mut self,
        card_id: CardId,
        title: Option<String>,
        now_ms: i64,
    ) -> Result<Vec<DomainEvent>, CoreError> {
        let before = self
            .snapshot
            .cards
            .get(&card_id)
            .cloned()
            .ok_or(CoreError::CardNotFound(card_id))?;
        let normalized_title = title.and_then(|t| {
            let trimmed = t.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        });
        let mut after = before.clone();
        after.custom_title = normalized_title;
        after.updated_at_ms = now_ms;

        let entry = UndoEntry::UpdateCard { before, after };
        let events = entry.apply_forward(&mut self.snapshot);
        self.history.push(entry);
        Ok(events)
    }

    fn handle_set_cards_color(
        &mut self,
        card_ids: Vec<CardId>,
        color: AnnotationColor,
        now_ms: i64,
    ) -> Result<Vec<DomainEvent>, CoreError> {
        if card_ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut dedup_ids = Vec::with_capacity(card_ids.len());
        let mut seen_cards = BTreeSet::new();
        for id in card_ids {
            if !self.snapshot.cards.contains_key(&id) {
                return Err(CoreError::CardNotFound(id));
            }
            if seen_cards.insert(id) {
                dedup_ids.push(id);
            }
        }

        let mut card_changes = Vec::with_capacity(dedup_ids.len());
        let mut anchor_changes = Vec::new();
        let mut seen_anchors = BTreeSet::new();

        for card_id in dedup_ids {
            let before = self
                .snapshot
                .cards
                .get(&card_id)
                .cloned()
                .ok_or(CoreError::CardNotFound(card_id))?;
            let mut after = before.clone();
            after.color = Some(color);
            after.updated_at_ms = now_ms;

            for anchor_id in before.all_anchor_ids() {
                if !seen_anchors.insert(anchor_id) {
                    continue;
                }
                if let Some(before_anchor) = self.snapshot.anchors.get(&anchor_id) {
                    match &before_anchor.payload {
                        AnchorPayload::Text {
                            char_start,
                            char_end,
                            quad_points,
                            style,
                        } => {
                            let mut after_anchor = before_anchor.clone();
                            after_anchor.payload = AnchorPayload::Text {
                                char_start: *char_start,
                                char_end: *char_end,
                                quad_points: quad_points.clone(),
                                style: style.with_color(color),
                            };
                            anchor_changes.push((before_anchor.clone(), after_anchor));
                        }
                        AnchorPayload::Region {
                            norm_rect,
                            image_blob_hash,
                            ..
                        } => {
                            let mut after_anchor = before_anchor.clone();
                            after_anchor.payload = AnchorPayload::Region {
                                norm_rect: *norm_rect,
                                image_blob_hash: image_blob_hash.clone(),
                                color: Some(color),
                            };
                            anchor_changes.push((before_anchor.clone(), after_anchor));
                        }
                    }
                }
            }
            card_changes.push((before, after));
        }

        let entry = UndoEntry::BatchUpdateCardsAndAnchors {
            cards: card_changes,
            anchors: anchor_changes,
        };
        let events = entry.apply_forward(&mut self.snapshot);
        self.history.push(entry);
        Ok(events)
    }

    fn handle_update_region_anchor_rect(
        &mut self,
        anchor_id: AnchorId,
        norm_rect: NormRect,
        image_blob_hash: String,
        now_ms: i64,
    ) -> Result<Vec<DomainEvent>, CoreError> {
        let before = self
            .snapshot
            .anchors
            .get(&anchor_id)
            .cloned()
            .ok_or(CoreError::AnchorNotFound(anchor_id))?;
        let existing_color = match &before.payload {
            AnchorPayload::Region { color, .. } => *color,
            AnchorPayload::Text { .. } => return Err(CoreError::AnchorIsNotRegion(anchor_id)),
        };
        let validated_rect =
            NormRect::new(norm_rect.x, norm_rect.y, norm_rect.width, norm_rect.height)?;
        if image_blob_hash.trim().is_empty() {
            return Err(CoreError::EmptyImageBlobHash);
        }

        let mut after = before.clone();
        after.payload = AnchorPayload::Region {
            norm_rect: validated_rect,
            image_blob_hash,
            color: existing_color,
        };

        let card = self.card_for_anchor(anchor_id).cloned().map(|before_card| {
            let mut after_card = before_card.clone();
            after_card.updated_at_ms = now_ms;
            (before_card, after_card)
        });

        let entry = UndoEntry::UpdateAnchor {
            before,
            after,
            card,
        };
        let events = entry.apply_forward(&mut self.snapshot);
        self.history.push(entry);
        Ok(events)
    }

    fn handle_delete_card_permanently(
        &mut self,
        card_id: CardId,
    ) -> Result<Vec<DomainEvent>, CoreError> {
        let removed_card = self
            .snapshot
            .cards
            .get(&card_id)
            .cloned()
            .ok_or(CoreError::CardNotFound(card_id))?;

        let removed_node_ids: BTreeSet<MindMapNodeId> = self
            .snapshot
            .mindmap_nodes
            .values()
            .filter(|node| node.card_id == card_id)
            .map(|node| node.id)
            .collect();
        let top_down_removed_nodes = self.order_subset_top_down(&removed_node_ids);

        let mut surviving_children: Vec<MindMapNode> = self
            .snapshot
            .mindmap_nodes
            .values()
            .filter(|node| {
                !removed_node_ids.contains(&node.id)
                    && node
                        .parent_id
                        .is_some_and(|pid| removed_node_ids.contains(&pid))
            })
            .cloned()
            .collect();
        surviving_children.sort_by_key(|node| (node.order_index, node.id));

        let reparented_children: Vec<(MindMapNode, MindMapNode)> = surviving_children
            .into_iter()
            .map(|before| {
                let mut cursor = before.parent_id;
                let mut steps = 0usize;
                let max_steps = self.snapshot.mindmap_nodes.len();
                let nearest_surviving = loop {
                    match cursor {
                        None => break None,
                        Some(pid) if !removed_node_ids.contains(&pid) => break Some(pid),
                        Some(pid) => {
                            if steps > max_steps {
                                break None;
                            }
                            steps += 1;
                            cursor = self
                                .snapshot
                                .mindmap_nodes
                                .get(&pid)
                                .and_then(|n| n.parent_id);
                        }
                    }
                };
                let mut after = before.clone();
                after.parent_id = nearest_surviving;
                (before, after)
            })
            .collect();

        let removed_links: Vec<CardLink> = self
            .snapshot
            .card_links
            .values()
            .filter(|link| link.source_id == card_id || link.target_id == card_id)
            .cloned()
            .collect();

        let mut removed_anchors = Vec::new();
        for anchor_id in removed_card.all_anchor_ids() {
            let referenced_elsewhere = self
                .snapshot
                .cards
                .values()
                .any(|other| other.id != card_id && other.has_anchor(anchor_id));
            if !referenced_elsewhere {
                if let Some(anchor) = self.snapshot.anchors.get(&anchor_id) {
                    removed_anchors.push(anchor.clone());
                }
            }
        }

        let entry = UndoEntry::DeleteCardPermanently(Box::new(DeleteCardPermanentlyUndo {
            removed_anchors,
            removed_card,
            top_down_removed_nodes,
            reparented_children,
            removed_links,
        }));
        let events = entry.apply_forward(&mut self.snapshot);
        self.history.push(entry);
        Ok(events)
    }

    fn handle_add_card_to_mindmap(
        &mut self,
        card_id: CardId,
        parent_id: Option<MindMapNodeId>,
        x: f32,
        y: f32,
        order_index: i32,
    ) -> Result<Vec<DomainEvent>, CoreError> {
        if !self.snapshot.cards.contains_key(&card_id) {
            return Err(CoreError::CardNotFound(card_id));
        }
        if let Some(pid) = parent_id {
            if !self.snapshot.mindmap_nodes.contains_key(&pid) {
                return Err(CoreError::NodeNotFound(pid));
            }
        }

        let node = MindMapNode {
            id: MindMapNodeId::new(),
            card_id,
            parent_id,
            x,
            y,
            collapsed: false,
            order_index,
        };
        let entry = UndoEntry::CreateMindMapNode(node);
        let events = entry.apply_forward(&mut self.snapshot);
        self.history.push(entry);
        Ok(events)
    }

    fn handle_move_mindmap_node(
        &mut self,
        node_id: MindMapNodeId,
        x: f32,
        y: f32,
    ) -> Result<Vec<DomainEvent>, CoreError> {
        let node = self
            .snapshot
            .mindmap_nodes
            .get_mut(&node_id)
            .ok_or(CoreError::NodeNotFound(node_id))?;
        node.x = x;
        node.y = y;
        Ok(vec![DomainEvent::MindMapNodeMoved {
            node_id,
            x,
            y,
            debounced: true,
        }])
    }

    fn handle_batch_move_mindmap_nodes(
        &mut self,
        moves: Vec<(MindMapNodeId, f32, f32)>,
    ) -> Result<Vec<DomainEvent>, CoreError> {
        if moves.is_empty() {
            return Ok(Vec::new());
        }
        for &(node_id, _, _) in &moves {
            if !self.snapshot.mindmap_nodes.contains_key(&node_id) {
                return Err(CoreError::NodeNotFound(node_id));
            }
        }
        let mut events = Vec::with_capacity(moves.len());
        for (node_id, x, y) in moves {
            if let Some(node) = self.snapshot.mindmap_nodes.get_mut(&node_id) {
                node.x = x;
                node.y = y;
                events.push(DomainEvent::MindMapNodeMoved {
                    node_id,
                    x,
                    y,
                    debounced: true,
                });
            }
        }
        Ok(events)
    }

    fn handle_commit_mindmap_node_move(
        &mut self,
        node_id: MindMapNodeId,
        from_x: f32,
        from_y: f32,
        to_x: f32,
        to_y: f32,
    ) -> Result<Vec<DomainEvent>, CoreError> {
        let node = self
            .snapshot
            .mindmap_nodes
            .get_mut(&node_id)
            .ok_or(CoreError::NodeNotFound(node_id))?;
        node.x = to_x;
        node.y = to_y;
        self.history
            .push(UndoEntry::MoveNodes(vec![NodePositionDelta {
                node_id,
                from_x,
                from_y,
                to_x,
                to_y,
            }]));
        Ok(vec![DomainEvent::MindMapNodeMoved {
            node_id,
            x: to_x,
            y: to_y,
            debounced: true,
        }])
    }

    fn handle_commit_batch_mindmap_node_move(
        &mut self,
        deltas: Vec<(MindMapNodeId, f32, f32, f32, f32)>,
    ) -> Result<Vec<DomainEvent>, CoreError> {
        if deltas.is_empty() {
            return Ok(Vec::new());
        }
        for &(node_id, _, _, _, _) in &deltas {
            if !self.snapshot.mindmap_nodes.contains_key(&node_id) {
                return Err(CoreError::NodeNotFound(node_id));
            }
        }
        let mut node_deltas = Vec::with_capacity(deltas.len());
        let mut events = Vec::with_capacity(deltas.len());
        for (node_id, from_x, from_y, to_x, to_y) in deltas {
            if let Some(node) = self.snapshot.mindmap_nodes.get_mut(&node_id) {
                node.x = to_x;
                node.y = to_y;
                node_deltas.push(NodePositionDelta {
                    node_id,
                    from_x,
                    from_y,
                    to_x,
                    to_y,
                });
                events.push(DomainEvent::MindMapNodeMoved {
                    node_id,
                    x: to_x,
                    y: to_y,
                    debounced: true,
                });
            }
        }
        self.history.push(UndoEntry::MoveNodes(node_deltas));
        Ok(events)
    }

    fn handle_apply_mindmap_layout(
        &mut self,
        positions: Vec<(MindMapNodeId, f32, f32)>,
    ) -> Result<Vec<DomainEvent>, CoreError> {
        if positions.is_empty() {
            return Ok(Vec::new());
        }
        for &(node_id, _, _) in &positions {
            if !self.snapshot.mindmap_nodes.contains_key(&node_id) {
                return Err(CoreError::NodeNotFound(node_id));
            }
        }

        let mut deltas = Vec::with_capacity(positions.len());
        for (node_id, to_x, to_y) in positions {
            let node = self
                .snapshot
                .mindmap_nodes
                .get_mut(&node_id)
                .ok_or(CoreError::NodeNotFound(node_id))?;
            let from_x = node.x;
            let from_y = node.y;
            node.x = to_x;
            node.y = to_y;
            deltas.push(NodePositionDelta {
                node_id,
                from_x,
                from_y,
                to_x,
                to_y,
            });
        }
        let events = deltas
            .iter()
            .map(|delta| DomainEvent::MindMapNodeMoved {
                node_id: delta.node_id,
                x: delta.to_x,
                y: delta.to_y,
                debounced: false,
            })
            .collect();
        self.history.push(UndoEntry::MoveNodes(deltas));
        Ok(events)
    }

    fn handle_apply_mindmap_layout_silent(
        &mut self,
        positions: Vec<(MindMapNodeId, f32, f32)>,
    ) -> Result<Vec<DomainEvent>, CoreError> {
        if positions.is_empty() {
            return Ok(Vec::new());
        }
        const POS_TOLERANCE: f32 = 1e-3;
        let mut events = Vec::new();
        for (node_id, to_x, to_y) in positions {
            if let Some(node) = self.snapshot.mindmap_nodes.get_mut(&node_id) {
                if (node.x - to_x).abs() > POS_TOLERANCE || (node.y - to_y).abs() > POS_TOLERANCE {
                    node.x = to_x;
                    node.y = to_y;
                    events.push(DomainEvent::MindMapNodeMoved {
                        node_id,
                        x: to_x,
                        y: to_y,
                        debounced: false,
                    });
                }
            }
        }
        Ok(events)
    }

    fn handle_reparent_mindmap_node(
        &mut self,
        node_id: MindMapNodeId,
        new_parent_id: Option<MindMapNodeId>,
        new_order_index: i32,
    ) -> Result<Vec<DomainEvent>, CoreError> {
        let before = self
            .snapshot
            .mindmap_nodes
            .get(&node_id)
            .cloned()
            .ok_or(CoreError::NodeNotFound(node_id))?;
        if let Some(pid) = new_parent_id {
            if !self.snapshot.mindmap_nodes.contains_key(&pid) {
                return Err(CoreError::NodeNotFound(pid));
            }
        }
        if self.would_create_cycle(node_id, new_parent_id) {
            return Err(CoreError::CycleDetected);
        }

        let mut siblings: Vec<MindMapNode> = self
            .snapshot
            .mindmap_nodes
            .values()
            .filter(|n| n.parent_id == new_parent_id && n.id != node_id)
            .cloned()
            .collect();
        siblings.sort_by_key(|n| (n.order_index, n.id));

        let insert_pos = usize::try_from(new_order_index.max(0))
            .unwrap_or(usize::MAX)
            .min(siblings.len());
        siblings.insert(insert_pos, before);

        let mut changes = Vec::new();
        for (idx, orig) in siblings.into_iter().enumerate() {
            let mut after = orig.clone();
            if orig.id == node_id {
                after.parent_id = new_parent_id;
            }
            after.order_index = i32::try_from(idx).unwrap_or(i32::MAX);
            if after != orig {
                changes.push((orig, after));
            }
        }
        if changes.is_empty() {
            return Ok(Vec::new());
        }

        let entry = UndoEntry::BatchUpdateMindMapNodes(changes);
        let events = entry.apply_forward(&mut self.snapshot);
        self.history.push(entry);
        Ok(events)
    }

    fn handle_toggle_mindmap_node_collapse(
        &mut self,
        node_id: MindMapNodeId,
    ) -> Result<Vec<DomainEvent>, CoreError> {
        let before = self
            .snapshot
            .mindmap_nodes
            .get(&node_id)
            .cloned()
            .ok_or(CoreError::NodeNotFound(node_id))?;
        let mut after = before.clone();
        after.collapsed = !before.collapsed;

        let entry = UndoEntry::UpdateMindMapNode { before, after };
        let events = entry.apply_forward(&mut self.snapshot);
        self.history.push(entry);
        Ok(events)
    }

    fn handle_remove_mindmap_node(
        &mut self,
        node_id: MindMapNodeId,
        reparent_children: bool,
    ) -> Result<Vec<DomainEvent>, CoreError> {
        let removed = self
            .snapshot
            .mindmap_nodes
            .get(&node_id)
            .cloned()
            .ok_or(CoreError::NodeNotFound(node_id))?;

        let entry = if reparent_children {
            let mut children: Vec<MindMapNode> = self
                .snapshot
                .mindmap_nodes
                .values()
                .filter(|node| node.parent_id == Some(node_id))
                .cloned()
                .collect();
            children.sort_by_key(|node| (node.order_index, node.id));

            let reparented_children = children
                .into_iter()
                .map(|before| {
                    let mut after = before.clone();
                    after.parent_id = removed.parent_id;
                    (before, after)
                })
                .collect();

            UndoEntry::RemoveMindMapNodeReparent {
                removed,
                reparented_children,
            }
        } else {
            let top_down_nodes = self.collect_subtree_top_down(node_id);
            UndoEntry::RemoveMindMapSubtree { top_down_nodes }
        };

        let events = entry.apply_forward(&mut self.snapshot);
        self.history.push(entry);
        Ok(events)
    }

    fn handle_batch_remove_mindmap_nodes(
        &mut self,
        node_ids: Vec<MindMapNodeId>,
        cascade: bool,
    ) -> Result<Vec<DomainEvent>, CoreError> {
        if node_ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut selected_set = BTreeSet::new();
        for id in node_ids {
            if !self.snapshot.mindmap_nodes.contains_key(&id) {
                return Err(CoreError::NodeNotFound(id));
            }
            selected_set.insert(id);
        }

        let entry = if cascade {
            let mut removed_set = BTreeSet::new();
            for &id in &selected_set {
                for node in self.collect_subtree_top_down(id) {
                    removed_set.insert(node.id);
                }
            }
            let top_down_nodes = self.order_subset_top_down(&removed_set);
            UndoEntry::RemoveMindMapSubtree { top_down_nodes }
        } else {
            let top_down_removed = self.order_subset_top_down(&selected_set);
            let mut surviving_children: Vec<MindMapNode> = self
                .snapshot
                .mindmap_nodes
                .values()
                .filter(|node| {
                    !selected_set.contains(&node.id)
                        && node
                            .parent_id
                            .is_some_and(|pid| selected_set.contains(&pid))
                })
                .cloned()
                .collect();
            surviving_children.sort_by_key(|node| (node.order_index, node.id));

            let reparented_children = surviving_children
                .into_iter()
                .map(|before| {
                    let mut cursor = before.parent_id;
                    let mut steps = 0usize;
                    let max_steps = self.snapshot.mindmap_nodes.len();
                    let nearest_surviving = loop {
                        match cursor {
                            None => break None,
                            Some(pid) if !selected_set.contains(&pid) => break Some(pid),
                            Some(pid) => {
                                if steps > max_steps {
                                    break None;
                                }
                                steps += 1;
                                cursor = self
                                    .snapshot
                                    .mindmap_nodes
                                    .get(&pid)
                                    .and_then(|n| n.parent_id);
                            }
                        }
                    };
                    let mut after = before.clone();
                    after.parent_id = nearest_surviving;
                    (before, after)
                })
                .collect();

            UndoEntry::BatchRemoveMindMapNodesReparent {
                top_down_removed,
                reparented_children,
            }
        };

        let events = entry.apply_forward(&mut self.snapshot);
        self.history.push(entry);
        Ok(events)
    }

    /// Orders a subset of mind map nodes top-down (parents strictly before children).
    fn order_subset_top_down(&self, subset: &BTreeSet<MindMapNodeId>) -> Vec<MindMapNode> {
        let mut roots: Vec<&MindMapNode> = subset
            .iter()
            .filter_map(|id| self.snapshot.mindmap_nodes.get(id))
            .filter(|node| node.parent_id.is_none_or(|pid| !subset.contains(&pid)))
            .collect();
        roots.sort_by_key(|node| (node.order_index, node.id));

        let mut result = Vec::with_capacity(subset.len());
        let mut visited = BTreeSet::new();
        for root in roots {
            let mut stack = vec![root.id];
            while let Some(curr_id) = stack.pop() {
                if !visited.insert(curr_id) {
                    continue;
                }
                if let Some(node) = self.snapshot.mindmap_nodes.get(&curr_id) {
                    result.push(node.clone());
                    let mut children: Vec<&MindMapNode> = subset
                        .iter()
                        .filter_map(|id| self.snapshot.mindmap_nodes.get(id))
                        .filter(|child| child.parent_id == Some(curr_id))
                        .collect();
                    children.sort_by_key(|child| (child.order_index, child.id));
                    for child in children.into_iter().rev() {
                        stack.push(child.id);
                    }
                }
            }
        }
        result
    }

    fn handle_group_mindmap_nodes(
        &mut self,
        node_ids: Vec<MindMapNodeId>,
        group_title: String,
        now_ms: i64,
    ) -> Result<Vec<DomainEvent>, CoreError> {
        if node_ids.is_empty() {
            return Err(CoreError::EmptyBatch);
        }
        let mut selected_set = BTreeSet::new();
        for id in node_ids {
            if !self.snapshot.mindmap_nodes.contains_key(&id) {
                return Err(CoreError::NodeNotFound(id));
            }
            selected_set.insert(id);
        }

        let mut top_level: Vec<MindMapNode> = selected_set
            .iter()
            .filter_map(|id| self.snapshot.mindmap_nodes.get(id).cloned())
            .filter(|node| {
                node.parent_id
                    .is_none_or(|pid| !selected_set.contains(&pid))
            })
            .collect();
        if top_level.is_empty() {
            return Err(CoreError::EmptyBatch);
        }
        top_level.sort_by_key(|node| (node.order_index, node.id));

        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for node in &top_level {
            min_x = min_x.min(node.x);
            min_y = min_y.min(node.y);
            max_y = max_y.max(node.y);
        }

        let first_parent = top_level[0].parent_id;
        let shared_parent = if top_level.iter().all(|n| n.parent_id == first_parent) {
            first_parent
        } else {
            None
        };

        let trimmed_title = group_title.trim();
        let title_opt = if trimmed_title.is_empty() {
            None
        } else {
            Some(trimmed_title.to_string())
        };
        let seq_no = self.allocate_card_seq_no();
        let group_card = Card {
            id: CardId::new(),
            seq_no,
            anchor_id: None,
            extra_anchor_ids: Vec::new(),
            custom_title: title_opt,
            color: None,
            excerpt_text: group_title,
            note_markdown: String::new(),
            tags: Vec::new(),
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
        };
        let group_node = MindMapNode {
            id: MindMapNodeId::new(),
            card_id: group_card.id,
            parent_id: shared_parent,
            x: min_x - 280.0,
            y: (min_y + max_y) * 0.5,
            collapsed: false,
            order_index: self.next_order_index(shared_parent),
        };

        let reparented_children = top_level
            .into_iter()
            .enumerate()
            .map(|(idx, before)| {
                let mut after = before.clone();
                after.parent_id = Some(group_node.id);
                after.order_index = i32::try_from(idx).unwrap_or(i32::MAX);
                (before, after)
            })
            .collect();

        let entry = UndoEntry::GroupMindMapNodes {
            group_card,
            group_node,
            reparented_children,
        };
        let events = entry.apply_forward(&mut self.snapshot);
        self.history.push(entry);
        Ok(events)
    }

    fn handle_merge_cards(
        &mut self,
        source_node_id: MindMapNodeId,
        target_node_id: MindMapNodeId,
        now_ms: i64,
    ) -> Result<Vec<DomainEvent>, CoreError> {
        if source_node_id == target_node_id {
            return Err(CoreError::CannotMergeSameNode(source_node_id));
        }
        let source_node = self
            .snapshot
            .mindmap_nodes
            .get(&source_node_id)
            .cloned()
            .ok_or(CoreError::NodeNotFound(source_node_id))?;
        let target_node = self
            .snapshot
            .mindmap_nodes
            .get(&target_node_id)
            .cloned()
            .ok_or(CoreError::NodeNotFound(target_node_id))?;
        if source_node.card_id == target_node.card_id {
            return Err(CoreError::CannotMergeSameNode(source_node_id));
        }

        let source_card = self
            .snapshot
            .cards
            .get(&source_node.card_id)
            .cloned()
            .ok_or(CoreError::CardNotFound(source_node.card_id))?;
        let target_card_before = self
            .snapshot
            .cards
            .get(&target_node.card_id)
            .cloned()
            .ok_or(CoreError::CardNotFound(target_node.card_id))?;

        let mut target_card_after = target_card_before.clone();
        if !source_card.excerpt_text.is_empty() {
            if target_card_after.excerpt_text.is_empty() {
                target_card_after.excerpt_text = source_card.excerpt_text.clone();
            } else {
                target_card_after.excerpt_text.push_str("\n\n");
                target_card_after
                    .excerpt_text
                    .push_str(&source_card.excerpt_text);
            }
        }
        if !source_card.note_markdown.is_empty() {
            if target_card_after.note_markdown.is_empty() {
                target_card_after.note_markdown = source_card.note_markdown.clone();
            } else {
                target_card_after.note_markdown.push_str("\n\n");
                target_card_after
                    .note_markdown
                    .push_str(&source_card.note_markdown);
            }
        }
        for tag in &source_card.tags {
            if !target_card_after.tags.contains(tag) {
                target_card_after.tags.push(tag.clone());
            }
        }
        if target_card_after.custom_title_trimmed().is_none() {
            target_card_after.custom_title = source_card.custom_title_trimmed().map(str::to_owned);
        }
        if target_card_after.color.is_none() {
            target_card_after.color = source_card.color;
        }
        for anchor_id in source_card.all_anchor_ids() {
            if target_card_after.anchor_id.is_none() {
                target_card_after.anchor_id = Some(anchor_id);
            } else if !target_card_after.has_anchor(anchor_id) {
                target_card_after.extra_anchor_ids.push(anchor_id);
            }
        }
        target_card_after.updated_at_ms = now_ms;

        // Redirect CardLinks touching source_card to target_card, dropping self-links & duplicates.
        let mut existing_pairs: BTreeSet<(CardId, CardId)> = self
            .snapshot
            .card_links
            .values()
            .filter(|l| l.source_id != source_card.id && l.target_id != source_card.id)
            .map(|l| (l.source_id, l.target_id))
            .collect();
        let mut removed_links = Vec::new();
        let mut created_links = Vec::new();
        for link in self.snapshot.card_links.values() {
            if link.source_id == source_card.id || link.target_id == source_card.id {
                removed_links.push(link.clone());
                let new_src = if link.source_id == source_card.id {
                    target_card_before.id
                } else {
                    link.source_id
                };
                let new_dst = if link.target_id == source_card.id {
                    target_card_before.id
                } else {
                    link.target_id
                };
                if new_src != new_dst && existing_pairs.insert((new_src, new_dst)) {
                    created_links.push(CardLink {
                        id: LinkId::new(),
                        source_id: new_src,
                        target_id: new_dst,
                        label: link.label.clone(),
                        created_at_ms: link.created_at_ms,
                    });
                }
            }
        }

        // Collect node updates in a map so each node is updated at most once cleanly.
        let mut node_updates: BTreeMap<MindMapNodeId, (MindMapNode, MindMapNode)> = BTreeMap::new();

        // If target_node is a descendant of source_node, lift target_node to source_node.parent_id first
        // so reparenting source_node's children to target_node stays acyclic and FK-safe.
        if self.would_create_cycle(source_node_id, Some(target_node_id)) {
            let mut lifted = target_node.clone();
            lifted.parent_id = source_node.parent_id;
            lifted.order_index = source_node.order_index;
            node_updates.insert(target_node_id, (target_node.clone(), lifted));
        }

        let mut source_children: Vec<MindMapNode> = self
            .snapshot
            .mindmap_nodes
            .values()
            .filter(|n| n.parent_id == Some(source_node_id) && n.id != target_node_id)
            .cloned()
            .collect();
        source_children.sort_by_key(|n| (n.order_index, n.id));
        let mut next_order = self.next_order_index(Some(target_node_id));
        for child in source_children {
            let entry = node_updates
                .entry(child.id)
                .or_insert_with(|| (child.clone(), child.clone()));
            entry.1.parent_id = Some(target_node_id);
            entry.1.order_index = next_order;
            next_order = next_order.saturating_add(1);
        }

        // Redirect any other mind map nodes that also referenced source_card to target_card.
        for node in self.snapshot.mindmap_nodes.values() {
            if node.id != source_node_id && node.card_id == source_card.id {
                let entry = node_updates
                    .entry(node.id)
                    .or_insert_with(|| (node.clone(), node.clone()));
                entry.1.card_id = target_card_before.id;
            }
        }

        let updated_nodes: Vec<(MindMapNode, MindMapNode)> = node_updates.into_values().collect();

        let entry = UndoEntry::MergeCards(Box::new(MergeCardsUndo {
            target_card_before,
            target_card_after,
            source_card,
            source_node,
            updated_nodes,
            removed_links,
            created_links,
        }));
        let events = entry.apply_forward(&mut self.snapshot);
        self.history.push(entry);
        Ok(events)
    }

    fn handle_detach_mindmap_node(
        &mut self,
        node_id: MindMapNodeId,
    ) -> Result<Vec<DomainEvent>, CoreError> {
        let before = self
            .snapshot
            .mindmap_nodes
            .get(&node_id)
            .cloned()
            .ok_or(CoreError::NodeNotFound(node_id))?;
        if before.parent_id.is_none() {
            return Ok(Vec::new());
        }
        let mut after = before.clone();
        after.parent_id = None;
        after.order_index = self.next_order_index(None);

        let entry = UndoEntry::UpdateMindMapNode { before, after };
        let events = entry.apply_forward(&mut self.snapshot);
        self.history.push(entry);
        Ok(events)
    }

    fn handle_expand_mindmap_path(
        &mut self,
        node_id: MindMapNodeId,
    ) -> Result<Vec<DomainEvent>, CoreError> {
        let start = self
            .snapshot
            .mindmap_nodes
            .get(&node_id)
            .ok_or(CoreError::NodeNotFound(node_id))?;
        let mut cursor = start.parent_id;
        let mut steps = 0usize;
        let max_steps = self.snapshot.mindmap_nodes.len();
        let mut collapsed_ancestors = Vec::new();
        while let Some(anc_id) = cursor {
            if steps > max_steps {
                break;
            }
            steps += 1;
            if let Some(anc) = self.snapshot.mindmap_nodes.get(&anc_id) {
                if anc.collapsed {
                    let mut after = anc.clone();
                    after.collapsed = false;
                    collapsed_ancestors.push((anc.clone(), after));
                }
                cursor = anc.parent_id;
            } else {
                break;
            }
        }
        if collapsed_ancestors.is_empty() {
            return Ok(Vec::new());
        }
        collapsed_ancestors.reverse();

        let entry = UndoEntry::BatchUpdateMindMapNodes(collapsed_ancestors);
        let events = entry.apply_forward(&mut self.snapshot);
        self.history.push(entry);
        Ok(events)
    }

    fn collect_subtree_top_down(&self, root_id: MindMapNodeId) -> Vec<MindMapNode> {
        let mut result = Vec::new();
        let mut visited = BTreeSet::new();
        let mut stack = vec![root_id];

        while let Some(curr_id) = stack.pop() {
            if !visited.insert(curr_id) {
                continue;
            }
            if let Some(node) = self.snapshot.mindmap_nodes.get(&curr_id) {
                result.push(node.clone());
                let mut children: Vec<&MindMapNode> = self
                    .snapshot
                    .mindmap_nodes
                    .values()
                    .filter(|child| child.parent_id == Some(curr_id))
                    .collect();
                children.sort_by_key(|child| (child.order_index, child.id));
                // Push in reverse order so lowest order_index is popped first.
                for child in children.into_iter().rev() {
                    stack.push(child.id);
                }
            }
        }

        result
    }

    fn handle_create_card_link(
        &mut self,
        source_id: CardId,
        target_id: CardId,
        label: Option<String>,
        now_ms: i64,
    ) -> Result<Vec<DomainEvent>, CoreError> {
        if !self.snapshot.cards.contains_key(&source_id) {
            return Err(CoreError::CardNotFound(source_id));
        }
        if !self.snapshot.cards.contains_key(&target_id) {
            return Err(CoreError::CardNotFound(target_id));
        }
        if source_id == target_id {
            return Err(CoreError::SelfLinkNotAllowed(source_id));
        }
        if self
            .snapshot
            .card_links
            .values()
            .any(|link| link.source_id == source_id && link.target_id == target_id)
        {
            return Err(CoreError::DuplicateLink {
                source_id,
                target_id,
            });
        }

        let link = CardLink {
            id: LinkId::new(),
            source_id,
            target_id,
            label,
            created_at_ms: now_ms,
        };
        let entry = UndoEntry::CreateCardLink(link);
        let events = entry.apply_forward(&mut self.snapshot);
        self.history.push(entry);
        Ok(events)
    }

    fn handle_remove_card_link(&mut self, link_id: LinkId) -> Result<Vec<DomainEvent>, CoreError> {
        let link = self
            .snapshot
            .card_links
            .get(&link_id)
            .cloned()
            .ok_or(CoreError::LinkNotFound(link_id))?;
        let entry = UndoEntry::RemoveCardLink(link);
        let events = entry.apply_forward(&mut self.snapshot);
        self.history.push(entry);
        Ok(events)
    }

    fn handle_navigate_to_card_source(
        &self,
        card_id: CardId,
    ) -> Result<Vec<DomainEvent>, CoreError> {
        let card = self
            .snapshot
            .cards
            .get(&card_id)
            .ok_or(CoreError::CardNotFound(card_id))?;
        let anchor_id = card
            .anchor_id
            .or_else(|| card.extra_anchor_ids.first().copied())
            .ok_or(CoreError::CardHasNoSourceAnchor(card_id))?;
        let anchor = self
            .snapshot
            .anchors
            .get(&anchor_id)
            .ok_or(CoreError::AnchorNotFound(anchor_id))?;
        Ok(vec![DomainEvent::JumpToAnchor {
            doc_id: anchor.doc_id,
            page_idx: anchor.page_idx,
            anchor_id,
            focus_rect: anchor.focus_rect(),
        }])
    }

    fn handle_undo(&mut self) -> Result<Vec<DomainEvent>, CoreError> {
        let entry = self.history.pop_undo().ok_or(CoreError::NothingToUndo)?;
        let events = entry.apply_backward(&mut self.snapshot);
        self.history.push_redo(entry);
        Ok(events)
    }

    fn handle_redo(&mut self) -> Result<Vec<DomainEvent>, CoreError> {
        let entry = self.history.pop_redo().ok_or(CoreError::NothingToRedo)?;
        let events = entry.apply_forward(&mut self.snapshot);
        self.history.push_undo_only(entry);
        Ok(events)
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::*;
    use crate::model::{AnnotationColor, AnnotationStyle, NormPoint};

    fn sample_fingerprint() -> DocumentFingerprint {
        DocumentFingerprint {
            file_size: 4096,
            head_tail_blake3: "deadbeef1234".to_string(),
        }
    }

    fn sample_quad() -> NormQuad {
        NormQuad::from_rect(NormRect::new(0.1, 0.2, 0.3, 0.05).unwrap())
    }

    fn register_sample_doc(state: &mut WorkspaceState) -> DocumentId {
        let events = state
            .apply(Command::RegisterDocument {
                doc_id: None,
                title: "Designing Data-Intensive Applications".to_string(),
                file_path: "/books/ddia.pdf".to_string(),
                relative_path: Some("ddia.pdf".to_string()),
                format: DocumentFormat::Pdf,
                page_count: 10,
                fingerprint: sample_fingerprint(),
                now_ms: 1_000,
            })
            .unwrap();
        match &events[0] {
            DomainEvent::DocumentRegistered(doc) => doc.id,
            other => panic!("unexpected event: {other:?}"),
        }
    }

    fn create_sample_text_excerpt(
        state: &mut WorkspaceState,
        doc_id: DocumentId,
        mindmap: Option<MindMapInsertSpec>,
    ) -> (AnchorId, CardId, Option<MindMapNodeId>) {
        let events = state
            .apply(Command::CreateTextExcerpt {
                doc_id,
                page_idx: 2,
                char_start: 10,
                char_end: 42,
                quad_points: vec![sample_quad()],
                style: AnnotationStyle::Highlight {
                    color: AnnotationColor::Yellow,
                },
                excerpt_text: "Consistency models".to_string(),
                note_markdown: "Initial note".to_string(),
                mindmap,
                now_ms: 2_000,
            })
            .unwrap();
        let anchor_id = match &events[0] {
            DomainEvent::AnchorCreated(a) => a.id,
            other => panic!("expected AnchorCreated, got {other:?}"),
        };
        let card_id = match &events[1] {
            DomainEvent::CardCreated(c) => c.id,
            other => panic!("expected CardCreated, got {other:?}"),
        };
        let node_id = events.get(2).map(|ev| match ev {
            DomainEvent::MindMapNodeCreated(n) => n.id,
            other => panic!("expected MindMapNodeCreated, got {other:?}"),
        });
        (anchor_id, card_id, node_id)
    }

    #[test]
    fn id_types_are_uuidv7_and_roundtrip_display_fromstr() {
        let doc_id = DocumentId::new();
        assert_eq!(doc_id.as_uuid().get_version_num(), 7);
        let parsed = DocumentId::from_str(&doc_id.to_string()).unwrap();
        assert_eq!(doc_id, parsed);

        let anchor_id = AnchorId::default();
        assert_eq!(anchor_id.as_uuid().get_version_num(), 7);
        assert_eq!(
            AnchorId::from_uuid(anchor_id.as_uuid()),
            AnchorId::from_str(&anchor_id.to_string()).unwrap()
        );

        let card_id = CardId::new();
        let node_id = MindMapNodeId::new();
        let link_id = LinkId::new();
        assert_eq!(card_id.as_uuid().get_version_num(), 7);
        assert_eq!(node_id.as_uuid().get_version_num(), 7);
        assert_eq!(link_id.as_uuid().get_version_num(), 7);
    }

    #[test]
    fn norm_point_validates_bounds_and_clamps_epsilon() {
        let p0 = NormPoint::new(-5.0e-6, 1.0 + 5.0e-6).unwrap();
        assert_eq!(p0.x, 0.0);
        assert_eq!(p0.y, 1.0);

        let p_neg_zero = NormPoint::new(-0.0, 0.5).unwrap();
        assert!(p_neg_zero.x.is_sign_positive());
        assert_eq!(p_neg_zero.x, 0.0);

        assert!(matches!(
            NormPoint::new(-2.0e-5, 0.5),
            Err(CoreError::InvalidNormalizedCoord(_))
        ));
        assert!(matches!(
            NormPoint::new(0.5, 1.00002),
            Err(CoreError::InvalidNormalizedCoord(_))
        ));
        assert!(matches!(
            NormPoint::new(f32::NAN, 0.5),
            Err(CoreError::InvalidNormalizedCoord(_))
        ));
        assert!(matches!(
            NormPoint::new(0.5, f32::INFINITY),
            Err(CoreError::InvalidNormalizedCoord(_))
        ));
        assert!(matches!(
            NormPoint::new(f32::NEG_INFINITY, 0.5),
            Err(CoreError::InvalidNormalizedCoord(_))
        ));
    }

    #[test]
    fn norm_rect_and_quad_geometry_and_validation() {
        let r = NormRect::new(0.1, 0.2, 0.3, 0.4).unwrap();
        assert_eq!(r.x, 0.1);
        assert_eq!(r.width, 0.3);
        assert!(r.contains(NormPoint::new(0.1, 0.2).unwrap()));
        assert!(r.contains(NormPoint::new(0.25, 0.4).unwrap()));
        assert!(!r.contains(NormPoint::new(0.5, 0.4).unwrap()));

        let c = r.center();
        assert!((c.x - 0.25).abs() < 1e-6);
        assert!((c.y - 0.4).abs() < 1e-6);

        let r_eps = NormRect::new(-5e-6, 0.5, 0.5, 0.5 + 5e-6).unwrap();
        assert_eq!(r_eps.x, 0.0);
        assert_eq!(r_eps.height, 0.5);

        assert!(matches!(
            NormRect::new(0.1, 0.1, 0.0, 0.2),
            Err(CoreError::InvalidNormalizedCoord(_))
        ));
        assert!(matches!(
            NormRect::new(0.1, 0.1, 0.2, -0.1),
            Err(CoreError::InvalidNormalizedCoord(_))
        ));
        assert!(matches!(
            NormRect::new(0.6, 0.1, 0.5, 0.2),
            Err(CoreError::InvalidNormalizedCoord(_))
        ));
        assert!(matches!(
            NormRect::new(0.1, 0.1, f32::NAN, 0.2),
            Err(CoreError::InvalidNormalizedCoord(_))
        ));

        let from_c = NormRect::from_corners(
            NormPoint::new(0.8, 0.6).unwrap(),
            NormPoint::new(0.2, 0.1).unwrap(),
        )
        .unwrap();
        assert!((from_c.x - 0.2).abs() < 1e-6);
        assert!((from_c.y - 0.1).abs() < 1e-6);
        assert!((from_c.width - 0.6).abs() < 1e-6);
        assert!((from_c.height - 0.5).abs() < 1e-6);

        assert!(matches!(
            NormRect::from_corners(
                NormPoint::new(0.2, 0.1).unwrap(),
                NormPoint::new(0.2, 0.5).unwrap(),
            ),
            Err(CoreError::InvalidNormalizedCoord(_))
        ));
        assert!(matches!(
            NormRect::from_corners(
                NormPoint::new(0.2, 0.5).unwrap(),
                NormPoint::new(0.8, 0.5).unwrap(),
            ),
            Err(CoreError::InvalidNormalizedCoord(_))
        ));

        let left = NormRect::new(0.0, 0.0, 0.5, 0.5).unwrap();
        let right = NormRect::new(0.5, 0.0, 0.5, 0.5).unwrap();
        let overlap = NormRect::new(0.25, 0.25, 0.5, 0.5).unwrap();
        assert!(!left.intersects(&right));
        assert!(left.intersects(&overlap));
        let u = left.union(&overlap);
        assert_eq!(u.x, 0.0);
        assert_eq!(u.y, 0.0);
        assert_eq!(u.width, 0.75);
        assert_eq!(u.height, 0.75);

        let quad = NormQuad::from_rect(r);
        let bbox = quad.bounding_rect();
        assert!((bbox.x - r.x).abs() < 1e-6);
        assert!((bbox.y - r.y).abs() < 1e-6);
        assert!((bbox.width - r.width).abs() < 1e-6);
        assert!((bbox.height - r.height).abs() < 1e-6);

        assert!(matches!(
            NormQuad::new([
                NormPoint { x: 0.1, y: 0.1 },
                NormPoint { x: 1.5, y: 0.1 },
                NormPoint { x: 0.5, y: 0.5 },
                NormPoint { x: 0.1, y: 0.5 },
            ]),
            Err(CoreError::InvalidNormalizedCoord(_))
        ));
    }

    #[test]
    fn register_and_relocate_document_enforce_uniqueness_and_fingerprint_lookup() {
        let mut state = WorkspaceState::new();
        let fixed_id = DocumentId::new();
        state
            .apply(Command::RegisterDocument {
                doc_id: Some(fixed_id),
                title: "Doc A".to_string(),
                file_path: "/tmp/a.pdf".to_string(),
                relative_path: Some("a.pdf".to_string()),
                format: DocumentFormat::Pdf,
                page_count: 5,
                fingerprint: sample_fingerprint(),
                now_ms: 100,
            })
            .unwrap();

        let err_id = state
            .apply(Command::RegisterDocument {
                doc_id: Some(fixed_id),
                title: "Doc A dup".to_string(),
                file_path: "/tmp/other.pdf".to_string(),
                relative_path: None,
                format: DocumentFormat::Pdf,
                page_count: 5,
                fingerprint: sample_fingerprint(),
                now_ms: 101,
            })
            .unwrap_err();
        assert!(matches!(err_id, CoreError::DuplicateDocument(_)));

        let err_path = state
            .apply(Command::RegisterDocument {
                doc_id: None,
                title: "Doc A path dup".to_string(),
                file_path: "/tmp/a.pdf".to_string(),
                relative_path: None,
                format: DocumentFormat::Pdf,
                page_count: 5,
                fingerprint: sample_fingerprint(),
                now_ms: 102,
            })
            .unwrap_err();
        assert!(matches!(err_path, CoreError::DuplicateDocument(_)));

        let found = state
            .find_document_by_fingerprint(&sample_fingerprint())
            .unwrap();
        assert_eq!(found.id, fixed_id);
        assert_eq!(found.relative_path.as_deref(), Some("a.pdf"));

        let events = state
            .apply(Command::RelocateDocument {
                doc_id: fixed_id,
                new_path: "/archive/a_moved.pdf".to_string(),
                new_relative_path: Some("archive/a_moved.pdf".to_string()),
            })
            .unwrap();
        assert_eq!(
            events,
            vec![DomainEvent::DocumentRelocated {
                doc_id: fixed_id,
                new_path: "/archive/a_moved.pdf".to_string(),
                new_relative_path: Some("archive/a_moved.pdf".to_string()),
            }]
        );
        assert_eq!(
            state.snapshot().documents[&fixed_id].file_path,
            "/archive/a_moved.pdf"
        );
        assert_eq!(
            state.snapshot().documents[&fixed_id]
                .relative_path
                .as_deref(),
            Some("archive/a_moved.pdf")
        );

        let missing_doc = DocumentId::new();
        assert_eq!(
            state
                .apply(Command::RelocateDocument {
                    doc_id: missing_doc,
                    new_path: "/nope.pdf".to_string(),
                    new_relative_path: None,
                })
                .unwrap_err(),
            CoreError::DocumentNotFound(missing_doc)
        );
    }

    #[test]
    fn relocate_missing_document_returns_not_found() {
        let mut state = WorkspaceState::new();
        let missing = DocumentId::new();
        let err = state
            .apply(Command::RelocateDocument {
                doc_id: missing,
                new_path: "/x.pdf".to_string(),
                new_relative_path: None,
            })
            .unwrap_err();
        assert_eq!(err, CoreError::DocumentNotFound(missing));
    }

    #[test]
    fn create_text_and_region_excerpts_are_atomic_on_error() {
        let mut state = WorkspaceState::new();
        let doc_id = register_sample_doc(&mut state);
        let (_, _, root_node) = create_sample_text_excerpt(
            &mut state,
            doc_id,
            Some(MindMapInsertSpec {
                parent_id: None,
                x: 0.0,
                y: 0.0,
            }),
        );
        let _root_node = root_node.unwrap();

        // Undo so redo_stack is populated, then ensure failed commands do not corrupt state or redo_stack.
        state.apply(Command::Undo).unwrap();
        assert!(state.can_redo());
        let snapshot_before = state.snapshot().clone();

        let missing_parent = MindMapNodeId::new();
        let err = state
            .apply(Command::CreateTextExcerpt {
                doc_id,
                page_idx: 0,
                char_start: 1,
                char_end: 5,
                quad_points: vec![sample_quad()],
                style: AnnotationStyle::Underline {
                    color: AnnotationColor::Blue,
                },
                excerpt_text: "bad".to_string(),
                note_markdown: String::new(),
                mindmap: Some(MindMapInsertSpec {
                    parent_id: Some(missing_parent),
                    x: 10.0,
                    y: 20.0,
                }),
                now_ms: 3_000,
            })
            .unwrap_err();
        assert_eq!(err, CoreError::NodeNotFound(missing_parent));
        assert_eq!(state.snapshot(), &snapshot_before);
        assert!(state.can_redo());

        // Invalid page index
        let err = state
            .apply(Command::CreateTextExcerpt {
                doc_id,
                page_idx: 10,
                char_start: 0,
                char_end: 3,
                quad_points: vec![sample_quad()],
                style: AnnotationStyle::Highlight {
                    color: AnnotationColor::Green,
                },
                excerpt_text: "oob".to_string(),
                note_markdown: String::new(),
                mindmap: None,
                now_ms: 3_001,
            })
            .unwrap_err();
        assert_eq!(
            err,
            CoreError::InvalidPageIndex {
                doc_id,
                page_idx: 10,
                page_count: 10,
            }
        );

        // Invalid char range
        assert_eq!(
            state
                .apply(Command::CreateTextExcerpt {
                    doc_id,
                    page_idx: 0,
                    char_start: 5,
                    char_end: 5,
                    quad_points: vec![sample_quad()],
                    style: AnnotationStyle::Highlight {
                        color: AnnotationColor::Pink,
                    },
                    excerpt_text: "empty".to_string(),
                    note_markdown: String::new(),
                    mindmap: None,
                    now_ms: 3_002,
                })
                .unwrap_err(),
            CoreError::InvalidCharRange {
                char_start: 5,
                char_end: 5,
            }
        );

        // Empty quad points
        assert_eq!(
            state
                .apply(Command::CreateTextExcerpt {
                    doc_id,
                    page_idx: 0,
                    char_start: 0,
                    char_end: 4,
                    quad_points: vec![],
                    style: AnnotationStyle::Highlight {
                        color: AnnotationColor::Purple,
                    },
                    excerpt_text: "noquad".to_string(),
                    note_markdown: String::new(),
                    mindmap: None,
                    now_ms: 3_003,
                })
                .unwrap_err(),
            CoreError::EmptyQuadPoints
        );

        // Empty region blob hash
        assert_eq!(
            state
                .apply(Command::CreateRegionExcerpt {
                    doc_id,
                    page_idx: 1,
                    norm_rect: NormRect::new(0.1, 0.1, 0.2, 0.2).unwrap(),
                    image_blob_hash: "   ".to_string(),
                    caption: "cap".to_string(),
                    note_markdown: String::new(),
                    mindmap: Some(MindMapInsertSpec {
                        parent_id: Some(missing_parent),
                        x: 0.0,
                        y: 0.0,
                    }),
                    now_ms: 3_004,
                })
                .unwrap_err(),
            CoreError::EmptyImageBlobHash
        );
        assert_eq!(state.snapshot(), &snapshot_before);
        assert!(state.can_redo());

        // Valid region excerpt succeeds
        let region_rect = NormRect::new(0.2, 0.3, 0.4, 0.25).unwrap();
        let region_events = state
            .apply(Command::CreateRegionExcerpt {
                doc_id,
                page_idx: 4,
                norm_rect: region_rect,
                image_blob_hash: "blake3_abc".to_string(),
                caption: "Architecture Diagram".to_string(),
                note_markdown: "Important figure".to_string(),
                mindmap: None,
                now_ms: 4_000,
            })
            .unwrap();
        assert_eq!(region_events.len(), 2);
        let region_anchor_id = match &region_events[0] {
            DomainEvent::AnchorCreated(a) => a.id,
            other => panic!("unexpected event: {other:?}"),
        };
        let region_card_id = match &region_events[1] {
            DomainEvent::CardCreated(c) => c.id,
            other => panic!("unexpected event: {other:?}"),
        };
        assert_eq!(state.anchors_for_page(doc_id, 4).len(), 1);
        assert_eq!(
            state.card_for_anchor(region_anchor_id).unwrap().id,
            region_card_id
        );
        assert_eq!(
            state.snapshot().anchors[&region_anchor_id].focus_rect(),
            Some(region_rect)
        );
    }

    #[test]
    fn mindmap_cycle_detection_and_reparenting() {
        let mut state = WorkspaceState::new();
        let doc_id = register_sample_doc(&mut state);
        let (_, _, n1) = create_sample_text_excerpt(
            &mut state,
            doc_id,
            Some(MindMapInsertSpec {
                parent_id: None,
                x: 0.0,
                y: 0.0,
            }),
        );
        let n1 = n1.unwrap();
        let (_, _, n2) = create_sample_text_excerpt(
            &mut state,
            doc_id,
            Some(MindMapInsertSpec {
                parent_id: Some(n1),
                x: 100.0,
                y: 0.0,
            }),
        );
        let n2 = n2.unwrap();
        let (_, _, n3) = create_sample_text_excerpt(
            &mut state,
            doc_id,
            Some(MindMapInsertSpec {
                parent_id: Some(n2),
                x: 200.0,
                y: 0.0,
            }),
        );
        let n3 = n3.unwrap();

        assert!(state.would_create_cycle(n1, Some(n1)));
        assert!(state.would_create_cycle(n1, Some(n2)));
        assert!(state.would_create_cycle(n1, Some(n3)));
        assert!(!state.would_create_cycle(n3, Some(n1)));
        assert!(!state.would_create_cycle(n3, None));

        // Reparenting n1 under n3 must be rejected without mutating state.
        let snap_before = state.snapshot().clone();
        assert_eq!(
            state
                .apply(Command::ReparentMindMapNode {
                    node_id: n1,
                    new_parent_id: Some(n3),
                    new_order_index: 0,
                })
                .unwrap_err(),
            CoreError::CycleDetected
        );
        assert_eq!(state.snapshot(), &snap_before);

        // Self-parenting must also be rejected.
        assert_eq!(
            state
                .apply(Command::ReparentMindMapNode {
                    node_id: n2,
                    new_parent_id: Some(n2),
                    new_order_index: 0,
                })
                .unwrap_err(),
            CoreError::CycleDetected
        );

        // Valid reparent: move n3 directly under n1.
        let ev = state
            .apply(Command::ReparentMindMapNode {
                node_id: n3,
                new_parent_id: Some(n1),
                new_order_index: 5,
            })
            .unwrap();
        assert!(matches!(
            &ev[0],
            DomainEvent::MindMapNodeUpdated(n) if n.id == n3 && n.parent_id == Some(n1) && n.order_index == 1
        ));
        state.apply(Command::Undo).unwrap();
        assert_eq!(state.snapshot().mindmap_nodes[&n3].parent_id, Some(n2));
        state.apply(Command::Redo).unwrap();
        assert_eq!(state.snapshot().mindmap_nodes[&n3].parent_id, Some(n1));
    }

    #[test]
    fn remove_mindmap_node_preserves_cards_and_anchors_in_both_modes() {
        let mut state = WorkspaceState::new();
        let doc_id = register_sample_doc(&mut state);

        // Build tree: root -> mid -> [child_a, child_b], child_a -> grandchild
        let (a_root, c_root, n_root) = create_sample_text_excerpt(
            &mut state,
            doc_id,
            Some(MindMapInsertSpec {
                parent_id: None,
                x: 0.0,
                y: 0.0,
            }),
        );
        let n_root = n_root.unwrap();

        let (a_mid, c_mid, n_mid) = create_sample_text_excerpt(
            &mut state,
            doc_id,
            Some(MindMapInsertSpec {
                parent_id: Some(n_root),
                x: 10.0,
                y: 10.0,
            }),
        );
        let n_mid = n_mid.unwrap();

        let (a_ca, c_ca, n_ca) = create_sample_text_excerpt(
            &mut state,
            doc_id,
            Some(MindMapInsertSpec {
                parent_id: Some(n_mid),
                x: 20.0,
                y: 20.0,
            }),
        );
        let n_ca = n_ca.unwrap();

        let (_, c_cb, n_cb) = create_sample_text_excerpt(
            &mut state,
            doc_id,
            Some(MindMapInsertSpec {
                parent_id: Some(n_mid),
                x: 20.0,
                y: 30.0,
            }),
        );
        let n_cb = n_cb.unwrap();

        let (a_gc, c_gc, n_gc) = create_sample_text_excerpt(
            &mut state,
            doc_id,
            Some(MindMapInsertSpec {
                parent_id: Some(n_ca),
                x: 30.0,
                y: 20.0,
            }),
        );
        let n_gc = n_gc.unwrap();

        // Mode 1: reparent_children = true on n_mid -> n_ca & n_cb move under n_root BEFORE n_mid removed
        let reparent_events = state
            .apply(Command::RemoveMindMapNode {
                node_id: n_mid,
                reparent_children: true,
            })
            .unwrap();
        assert_eq!(reparent_events.len(), 3);
        assert!(
            matches!(&reparent_events[0], DomainEvent::MindMapNodeUpdated(n) if n.parent_id == Some(n_root))
        );
        assert!(
            matches!(&reparent_events[1], DomainEvent::MindMapNodeUpdated(n) if n.parent_id == Some(n_root))
        );
        assert_eq!(reparent_events[2], DomainEvent::MindMapNodeRemoved(n_mid));
        assert!(!state.snapshot().mindmap_nodes.contains_key(&n_mid));
        assert!(state.snapshot().cards.contains_key(&c_mid));
        assert!(state.snapshot().anchors.contains_key(&a_mid));

        // Undo reparent removal: must re-create n_mid BEFORE updating children's parent_id back to n_mid!
        let undo_reparent_events = state.apply(Command::Undo).unwrap();
        assert_eq!(undo_reparent_events.len(), 3);
        assert!(
            matches!(&undo_reparent_events[0], DomainEvent::MindMapNodeCreated(n) if n.id == n_mid)
        );
        assert!(
            matches!(&undo_reparent_events[1], DomainEvent::MindMapNodeUpdated(n) if n.parent_id == Some(n_mid))
        );
        assert!(
            matches!(&undo_reparent_events[2], DomainEvent::MindMapNodeUpdated(n) if n.parent_id == Some(n_mid))
        );

        // Mode 2: reparent_children = false on n_mid -> removes n_gc, n_ca, n_cb, n_mid bottom-up
        let subtree_events = state
            .apply(Command::RemoveMindMapNode {
                node_id: n_mid,
                reparent_children: false,
            })
            .unwrap();
        let removed_ids: Vec<MindMapNodeId> = subtree_events
            .iter()
            .map(|ev| match ev {
                DomainEvent::MindMapNodeRemoved(id) => *id,
                other => panic!("expected MindMapNodeRemoved, got {other:?}"),
            })
            .collect();
        assert_eq!(removed_ids.len(), 4);
        // Bottom-up invariant: grandchild before child_a, and all descendants before n_mid.
        let pos = |id: MindMapNodeId| removed_ids.iter().position(|&x| x == id).unwrap();
        assert!(pos(n_gc) < pos(n_ca));
        assert!(pos(n_ca) < pos(n_mid));
        assert!(pos(n_cb) < pos(n_mid));

        // Only n_root stays in mindmap, while all 5 cards and 5 anchors remain intact!
        assert_eq!(state.snapshot().mindmap_nodes.len(), 1);
        assert!(state.snapshot().mindmap_nodes.contains_key(&n_root));
        assert_eq!(state.snapshot().cards.len(), 5);
        assert_eq!(state.snapshot().anchors.len(), 5);
        assert!(state.snapshot().cards.contains_key(&c_root));
        assert!(state.snapshot().cards.contains_key(&c_ca));
        assert!(state.snapshot().cards.contains_key(&c_cb));
        assert!(state.snapshot().cards.contains_key(&c_gc));
        assert!(state.snapshot().anchors.contains_key(&a_root));
        assert!(state.snapshot().anchors.contains_key(&a_ca));
        assert!(state.snapshot().anchors.contains_key(&a_gc));

        // Undo subtree removal: must restore top-down (parents before children).
        let undo_subtree_events = state.apply(Command::Undo).unwrap();
        let created_ids: Vec<MindMapNodeId> = undo_subtree_events
            .iter()
            .map(|ev| match ev {
                DomainEvent::MindMapNodeCreated(n) => n.id,
                other => panic!("expected MindMapNodeCreated, got {other:?}"),
            })
            .collect();
        let cpos = |id: MindMapNodeId| created_ids.iter().position(|&x| x == id).unwrap();
        assert!(cpos(n_mid) < cpos(n_ca));
        assert!(cpos(n_mid) < cpos(n_cb));
        assert!(cpos(n_ca) < cpos(n_gc));
        assert_eq!(state.snapshot().mindmap_nodes.len(), 5);
    }

    #[test]
    fn card_links_reject_self_links_and_duplicates_and_support_reverse_direction() {
        let mut state = WorkspaceState::new();
        let ev1 = state
            .apply(Command::CreateStandaloneCard {
                title_or_excerpt: "Card A".to_string(),
                note_markdown: String::new(),
                tags: vec!["concept".to_string()],
                mindmap: None,
                now_ms: 10,
            })
            .unwrap();
        let c1 = match &ev1[0] {
            DomainEvent::CardCreated(c) => c.id,
            _ => unreachable!(),
        };
        let ev2 = state
            .apply(Command::CreateStandaloneCard {
                title_or_excerpt: "Card B".to_string(),
                note_markdown: String::new(),
                tags: vec![],
                mindmap: None,
                now_ms: 20,
            })
            .unwrap();
        let c2 = match &ev2[0] {
            DomainEvent::CardCreated(c) => c.id,
            _ => unreachable!(),
        };

        assert_eq!(
            state
                .apply(Command::CreateCardLink {
                    source_id: c1,
                    target_id: c1,
                    label: None,
                    now_ms: 30,
                })
                .unwrap_err(),
            CoreError::SelfLinkNotAllowed(c1)
        );

        let link_ev = state
            .apply(Command::CreateCardLink {
                source_id: c1,
                target_id: c2,
                label: Some("supports".to_string()),
                now_ms: 31,
            })
            .unwrap();
        let link_id = match &link_ev[0] {
            DomainEvent::CardLinkCreated(l) => l.id,
            _ => unreachable!(),
        };

        assert_eq!(
            state
                .apply(Command::CreateCardLink {
                    source_id: c1,
                    target_id: c2,
                    label: Some("duplicate".to_string()),
                    now_ms: 32,
                })
                .unwrap_err(),
            CoreError::DuplicateLink {
                source_id: c1,
                target_id: c2,
            }
        );

        // Reverse direction (c2 -> c1) is distinct and allowed.
        state
            .apply(Command::CreateCardLink {
                source_id: c2,
                target_id: c1,
                label: Some("referenced_by".to_string()),
                now_ms: 33,
            })
            .unwrap();
        assert_eq!(state.snapshot().card_links.len(), 2);

        state.apply(Command::RemoveCardLink { link_id }).unwrap();
        assert_eq!(state.snapshot().card_links.len(), 1);
        assert_eq!(state.snapshot().cards.len(), 2);

        state.apply(Command::Undo).unwrap();
        assert_eq!(state.snapshot().card_links.len(), 2);
        assert!(state.snapshot().card_links.contains_key(&link_id));
    }

    #[test]
    fn move_commit_layout_collapse_and_multi_node_per_card() {
        let mut state = WorkspaceState::new();
        let doc_id = register_sample_doc(&mut state);
        let (_, card_id, n1) = create_sample_text_excerpt(
            &mut state,
            doc_id,
            Some(MindMapInsertSpec {
                parent_id: None,
                x: 0.0,
                y: 0.0,
            }),
        );
        let n1 = n1.unwrap();

        let add_ev = state
            .apply(Command::AddCardToMindMap {
                card_id,
                parent_id: Some(n1),
                x: 50.0,
                y: 60.0,
                order_index: 0,
            })
            .unwrap();
        let n2 = match &add_ev[0] {
            DomainEvent::MindMapNodeCreated(n) => n.id,
            _ => unreachable!(),
        };
        assert_eq!(state.nodes_for_card(card_id).len(), 2);

        // Create a redo state, then verify MoveMindMapNode (uncommitted drag) neither pushes undo nor clears redo.
        state
            .apply(Command::ToggleMindMapNodeCollapse { node_id: n1 })
            .unwrap();
        state.apply(Command::Undo).unwrap();
        assert!(state.can_redo());

        let move_ev = state
            .apply(Command::MoveMindMapNode {
                node_id: n2,
                x: 75.0,
                y: 85.0,
            })
            .unwrap();
        assert_eq!(
            move_ev,
            vec![DomainEvent::MindMapNodeMoved {
                node_id: n2,
                x: 75.0,
                y: 85.0,
                debounced: true,
            }]
        );
        assert!(state.can_redo());

        // Commit move pushes ONE undo entry and clears redo stack.
        let commit_ev = state
            .apply(Command::CommitMindMapNodeMove {
                node_id: n2,
                from_x: 50.0,
                from_y: 60.0,
                to_x: 120.0,
                to_y: 140.0,
            })
            .unwrap();
        assert_eq!(
            commit_ev,
            vec![DomainEvent::MindMapNodeMoved {
                node_id: n2,
                x: 120.0,
                y: 140.0,
                debounced: true,
            }]
        );
        assert!(!state.can_redo());

        state.apply(Command::Undo).unwrap();
        assert_eq!(state.snapshot().mindmap_nodes[&n2].x, 50.0);
        assert_eq!(state.snapshot().mindmap_nodes[&n2].y, 60.0);
        state.apply(Command::Redo).unwrap();
        assert_eq!(state.snapshot().mindmap_nodes[&n2].x, 120.0);
        assert_eq!(state.snapshot().mindmap_nodes[&n2].y, 140.0);

        // Layout validation is atomic on missing node ID.
        let snap_before = state.snapshot().clone();
        let missing_node = MindMapNodeId::new();
        assert_eq!(
            state
                .apply(Command::ApplyMindMapLayout {
                    positions: vec![(n1, 1.0, 2.0), (missing_node, 3.0, 4.0)],
                })
                .unwrap_err(),
            CoreError::NodeNotFound(missing_node)
        );
        assert_eq!(state.snapshot(), &snap_before);

        let layout_ev = state
            .apply(Command::ApplyMindMapLayout {
                positions: vec![(n1, 10.0, 20.0), (n2, 210.0, 220.0)],
            })
            .unwrap();
        assert_eq!(
            layout_ev,
            vec![
                DomainEvent::MindMapNodeMoved {
                    node_id: n1,
                    x: 10.0,
                    y: 20.0,
                    debounced: false,
                },
                DomainEvent::MindMapNodeMoved {
                    node_id: n2,
                    x: 210.0,
                    y: 220.0,
                    debounced: false,
                },
            ]
        );
        state.apply(Command::Undo).unwrap();
        assert_eq!(state.snapshot().mindmap_nodes[&n1].x, 0.0);
        assert_eq!(state.snapshot().mindmap_nodes[&n2].x, 120.0);
    }

    #[test]
    fn navigate_to_card_source_is_readonly_and_handles_standalone_cards() {
        let mut state = WorkspaceState::new();
        let doc_id = register_sample_doc(&mut state);
        let (anchor_id, excerpt_card_id, _) = create_sample_text_excerpt(&mut state, doc_id, None);

        let standalone_ev = state
            .apply(Command::CreateStandaloneCard {
                title_or_excerpt: "Scratch".to_string(),
                note_markdown: "Idea".to_string(),
                tags: vec![],
                mindmap: None,
                now_ms: 5_000,
            })
            .unwrap();
        let standalone_id = match &standalone_ev[0] {
            DomainEvent::CardCreated(c) => c.id,
            _ => unreachable!(),
        };

        // Populate redo stack
        state
            .apply(Command::UpdateCardNote {
                card_id: excerpt_card_id,
                note_markdown: "Updated".to_string(),
                now_ms: 6_000,
            })
            .unwrap();
        state.apply(Command::Undo).unwrap();
        assert!(state.can_redo());

        // Navigate must NOT clear redo stack.
        let nav_ev = state
            .apply(Command::NavigateToCardSource {
                card_id: excerpt_card_id,
            })
            .unwrap();
        assert_eq!(
            nav_ev,
            vec![DomainEvent::JumpToAnchor {
                doc_id,
                page_idx: 2,
                anchor_id,
                focus_rect: Some(sample_quad().bounding_rect()),
            }]
        );
        if let DomainEvent::JumpToAnchor {
            focus_rect: Some(r),
            ..
        } = &nav_ev[0]
        {
            assert!((r.x - 0.1).abs() < 1e-6);
            assert!((r.y - 0.2).abs() < 1e-6);
            assert!((r.width - 0.3).abs() < 1e-6);
            assert!((r.height - 0.05).abs() < 1e-6);
        } else {
            panic!("expected JumpToAnchor with focus_rect");
        }
        assert!(state.can_redo());

        assert_eq!(
            state
                .apply(Command::NavigateToCardSource {
                    card_id: standalone_id,
                })
                .unwrap_err(),
            CoreError::CardHasNoSourceAnchor(standalone_id)
        );
        let missing_card = CardId::new();
        assert_eq!(
            state
                .apply(Command::NavigateToCardSource {
                    card_id: missing_card,
                })
                .unwrap_err(),
            CoreError::CardNotFound(missing_card)
        );
    }

    #[test]
    fn undo_redo_boundaries_update_tags_and_snapshot_json_roundtrip() {
        let mut state = WorkspaceState::new();
        assert_eq!(
            state.apply(Command::Undo).unwrap_err(),
            CoreError::NothingToUndo
        );
        assert_eq!(
            state.apply(Command::Redo).unwrap_err(),
            CoreError::NothingToRedo
        );

        let doc_id = register_sample_doc(&mut state);
        let (_, card_id, node_id) = create_sample_text_excerpt(
            &mut state,
            doc_id,
            Some(MindMapInsertSpec {
                parent_id: None,
                x: 10.0,
                y: 20.0,
            }),
        );
        let node_id = node_id.unwrap();

        state
            .apply(Command::UpdateCardNote {
                card_id,
                note_markdown: "Edited markdown".to_string(),
                now_ms: 7_000,
            })
            .unwrap();
        state
            .apply(Command::UpdateCardTags {
                card_id,
                tags: vec!["rust".to_string(), "distributed".to_string()],
                now_ms: 7_500,
            })
            .unwrap();
        state
            .apply(Command::ToggleMindMapNodeCollapse { node_id })
            .unwrap();

        // Serialize snapshot to JSON and verify full round-trip with WorkspaceState::from_snapshot.
        let json = state.snapshot().to_json_pretty().unwrap();
        let decoded = WorkspaceSnapshot::from_json(&json).unwrap();
        assert_eq!(&decoded, state.snapshot());
        let restored = WorkspaceState::from_snapshot(decoded);
        assert_eq!(restored.snapshot(), state.snapshot());
        assert!(!restored.can_undo());
        assert!(!restored.can_redo());

        // Drain undo stack and verify redo restores exact state.
        let final_snapshot = state.snapshot().clone();
        while state.can_undo() {
            state.apply(Command::Undo).unwrap();
        }
        assert_eq!(
            state.apply(Command::Undo).unwrap_err(),
            CoreError::NothingToUndo
        );
        assert!(state.snapshot().cards.is_empty());
        assert!(state.snapshot().anchors.is_empty());
        assert!(state.snapshot().mindmap_nodes.is_empty());
        assert_eq!(state.snapshot().documents.len(), 1);

        while state.can_redo() {
            state.apply(Command::Redo).unwrap();
        }
        assert_eq!(
            state.apply(Command::Redo).unwrap_err(),
            CoreError::NothingToRedo
        );
        assert_eq!(state.snapshot(), &final_snapshot);
    }

    #[test]
    fn additional_edge_cases_focus_rect_relocate_conflict_empty_layout_and_remove_redo() {
        let mut state = WorkspaceState::new();
        let doc1 = register_sample_doc(&mut state);
        state
            .apply(Command::RegisterDocument {
                doc_id: None,
                title: "Second Book".to_string(),
                file_path: "/books/other.pdf".to_string(),
                relative_path: Some("other.pdf".to_string()),
                format: DocumentFormat::Pdf,
                page_count: 3,
                fingerprint: DocumentFingerprint {
                    file_size: 2048,
                    head_tail_blake3: "cafebabe".to_string(),
                },
                now_ms: 1_500,
            })
            .unwrap();

        // Relocating doc1 to an existing path of another document fails.
        assert_eq!(
            state
                .apply(Command::RelocateDocument {
                    doc_id: doc1,
                    new_path: "/books/other.pdf".to_string(),
                    new_relative_path: Some("other.pdf".to_string()),
                })
                .unwrap_err(),
            CoreError::DuplicateDocument("/books/other.pdf".to_string())
        );

        // Multi-quad text excerpt computes union focus_rect.
        let q1 = NormQuad::from_rect(NormRect::new(0.1, 0.1, 0.2, 0.05).unwrap());
        let q2 = NormQuad::from_rect(NormRect::new(0.4, 0.2, 0.3, 0.05).unwrap());
        let ev = state
            .apply(Command::CreateTextExcerpt {
                doc_id: doc1,
                page_idx: 0,
                char_start: 0,
                char_end: 20,
                quad_points: vec![q1, q2],
                style: AnnotationStyle::Underline {
                    color: AnnotationColor::Blue,
                },
                excerpt_text: "multi line".to_string(),
                note_markdown: String::new(),
                mindmap: Some(MindMapInsertSpec {
                    parent_id: None,
                    x: 0.0,
                    y: 0.0,
                }),
                now_ms: 2_000,
            })
            .unwrap();
        let anchor_id = match &ev[0] {
            DomainEvent::AnchorCreated(a) => a.id,
            _ => unreachable!(),
        };
        let card_id = match &ev[1] {
            DomainEvent::CardCreated(c) => c.id,
            _ => unreachable!(),
        };
        let root_node = match &ev[2] {
            DomainEvent::MindMapNodeCreated(n) => n.id,
            _ => unreachable!(),
        };
        let focus = state.snapshot().anchors[&anchor_id].focus_rect().unwrap();
        assert!((focus.x - 0.1).abs() < 1e-6);
        assert!((focus.y - 0.1).abs() < 1e-6);
        assert!((focus.width - 0.6).abs() < 1e-6);
        assert!((focus.height - 0.15).abs() < 1e-6);

        // Empty layout produces no events and pushes no undo entry.
        let empty_ev = state
            .apply(Command::ApplyMindMapLayout { positions: vec![] })
            .unwrap();
        assert!(empty_ev.is_empty());

        // Collapse toggle + undo + redo
        state
            .apply(Command::ToggleMindMapNodeCollapse { node_id: root_node })
            .unwrap();
        assert!(state.snapshot().mindmap_nodes[&root_node].collapsed);
        state.apply(Command::Undo).unwrap();
        assert!(!state.snapshot().mindmap_nodes[&root_node].collapsed);
        state.apply(Command::Redo).unwrap();
        assert!(state.snapshot().mindmap_nodes[&root_node].collapsed);

        // Missing card error on CreateCardLink
        let missing_card = CardId::new();
        assert_eq!(
            state
                .apply(Command::CreateCardLink {
                    source_id: card_id,
                    target_id: missing_card,
                    label: None,
                    now_ms: 3_000,
                })
                .unwrap_err(),
            CoreError::CardNotFound(missing_card)
        );
        assert_eq!(
            state
                .apply(Command::CreateCardLink {
                    source_id: missing_card,
                    target_id: card_id,
                    label: None,
                    now_ms: 3_001,
                })
                .unwrap_err(),
            CoreError::CardNotFound(missing_card)
        );
    }

    #[test]
    fn set_card_title_and_undo_redo() {
        let mut state = WorkspaceState::new();
        let doc_id = register_sample_doc(&mut state);
        let (_, card_id, _) = create_sample_text_excerpt(&mut state, doc_id, None);

        assert_eq!(state.snapshot().cards[&card_id].custom_title, None);
        assert_eq!(state.snapshot().cards[&card_id].seq_label(), "#1");
        assert_eq!(state.snapshot().cards[&card_id].display_label(), "#1");
        assert_eq!(
            state.snapshot().cards[&card_id].display_title(),
            "Consistency models"
        );
        assert_eq!(
            state.snapshot().cards[&card_id].color,
            Some(AnnotationColor::Yellow)
        );

        let ev = state
            .apply(Command::SetCardTitle {
                card_id,
                title: Some("  Core Thesis  ".to_string()),
                now_ms: 5_000,
            })
            .unwrap();
        assert!(matches!(
            &ev[0],
            DomainEvent::CardUpdated(c) if c.id == card_id && c.custom_title.as_deref() == Some("Core Thesis")
        ));
        assert_eq!(
            state.snapshot().cards[&card_id].display_label(),
            "Core Thesis"
        );
        assert_eq!(
            state.snapshot().cards[&card_id].display_title(),
            "Core Thesis"
        );
        assert_eq!(
            state.snapshot().cards[&card_id].excerpt_text,
            "Consistency models"
        );

        // Blank title resets to None and falls back to excerpt_text / #N.
        state
            .apply(Command::SetCardTitle {
                card_id,
                title: Some("   ".to_string()),
                now_ms: 5_100,
            })
            .unwrap();
        assert_eq!(state.snapshot().cards[&card_id].custom_title, None);
        assert_eq!(state.snapshot().cards[&card_id].display_label(), "#1");
        assert_eq!(
            state.snapshot().cards[&card_id].display_title(),
            "Consistency models"
        );

        state.apply(Command::Undo).unwrap();
        assert_eq!(
            state.snapshot().cards[&card_id].display_title(),
            "Core Thesis"
        );
        state.apply(Command::Undo).unwrap();
        assert_eq!(state.snapshot().cards[&card_id].custom_title, None);
        state.apply(Command::Redo).unwrap();
        assert_eq!(
            state.snapshot().cards[&card_id].display_title(),
            "Core Thesis"
        );

        // Missing card returns error cleanly.
        let missing = CardId::new();
        assert_eq!(
            state
                .apply(Command::SetCardTitle {
                    card_id: missing,
                    title: Some("Nope".to_string()),
                    now_ms: 5_200,
                })
                .unwrap_err(),
            CoreError::CardNotFound(missing)
        );
    }

    #[test]
    fn set_cards_color_syncs_all_bound_text_anchors_and_undo_restores_both() {
        let mut state = WorkspaceState::new();
        let doc_id = register_sample_doc(&mut state);
        let (a1, c1, n1) = create_sample_text_excerpt(
            &mut state,
            doc_id,
            Some(MindMapInsertSpec {
                parent_id: None,
                x: 0.0,
                y: 0.0,
            }),
        );
        let (a2, c2, n2) = create_sample_text_excerpt(
            &mut state,
            doc_id,
            Some(MindMapInsertSpec {
                parent_id: None,
                x: 200.0,
                y: 0.0,
            }),
        );
        let (n1, n2) = (n1.unwrap(), n2.unwrap());

        // Merge c2 into c1 so c1 has 1:2 anchors (a1 + extra a2).
        state
            .apply(Command::MergeCards {
                source_node_id: n2,
                target_node_id: n1,
                now_ms: 3_000,
            })
            .unwrap();
        assert!(!state.snapshot().cards.contains_key(&c2));
        assert_eq!(state.snapshot().cards[&c1].all_anchor_ids(), vec![a1, a2]);

        // Also add a standalone card to verify batch color update with mixed card types.
        let standalone_ev = state
            .apply(Command::CreateStandaloneCard {
                title_or_excerpt: "Standalone".to_string(),
                note_markdown: String::new(),
                tags: vec![],
                mindmap: None,
                now_ms: 3_100,
            })
            .unwrap();
        let c_standalone = match &standalone_ev[0] {
            DomainEvent::CardCreated(c) => c.id,
            _ => unreachable!(),
        };

        // Atomic validation on missing card ID.
        let snap_before = state.snapshot().clone();
        let missing = CardId::new();
        assert_eq!(
            state
                .apply(Command::SetCardsColor {
                    card_ids: vec![c1, missing],
                    color: AnnotationColor::Purple,
                    now_ms: 4_000,
                })
                .unwrap_err(),
            CoreError::CardNotFound(missing)
        );
        assert_eq!(state.snapshot(), &snap_before);

        // Apply batch color change to c1 (2 text anchors) and c_standalone (0 anchors).
        let events = state
            .apply(Command::SetCardsColor {
                card_ids: vec![c1, c_standalone, c1],
                color: AnnotationColor::Blue,
                now_ms: 4_100,
            })
            .unwrap();

        let updated_anchor_ids: Vec<AnchorId> = events
            .iter()
            .filter_map(|ev| match ev {
                DomainEvent::AnchorUpdated(a) => Some(a.id),
                _ => None,
            })
            .collect();
        assert_eq!(updated_anchor_ids, vec![a1, a2]);
        assert_eq!(
            state.snapshot().cards[&c1].color,
            Some(AnnotationColor::Blue)
        );
        assert_eq!(
            state.snapshot().cards[&c_standalone].color,
            Some(AnnotationColor::Blue)
        );
        for aid in [a1, a2] {
            match &state.snapshot().anchors[&aid].payload {
                AnchorPayload::Text { style, .. } => {
                    assert_eq!(style.color(), AnnotationColor::Blue);
                }
                _ => panic!("expected Text anchor"),
            }
        }

        // Single Undo restores BOTH cards and BOTH PDF text anchors.
        let undo_ev = state.apply(Command::Undo).unwrap();
        assert!(undo_ev
            .iter()
            .any(|ev| matches!(ev, DomainEvent::AnchorUpdated(a) if a.id == a1)));
        assert!(undo_ev
            .iter()
            .any(|ev| matches!(ev, DomainEvent::AnchorUpdated(a) if a.id == a2)));
        assert_eq!(
            state.snapshot().cards[&c1].color,
            Some(AnnotationColor::Yellow)
        );
        assert_eq!(state.snapshot().cards[&c_standalone].color, None);
        for aid in [a1, a2] {
            match &state.snapshot().anchors[&aid].payload {
                AnchorPayload::Text { style, .. } => {
                    assert_eq!(style.color(), AnnotationColor::Yellow);
                }
                _ => panic!("expected Text anchor"),
            }
        }

        // Redo reapplies color to both cards and anchors.
        state.apply(Command::Redo).unwrap();
        assert_eq!(
            state.snapshot().cards[&c1].color,
            Some(AnnotationColor::Blue)
        );
        for aid in [a1, a2] {
            match &state.snapshot().anchors[&aid].payload {
                AnchorPayload::Text { style, .. } => {
                    assert_eq!(style.color(), AnnotationColor::Blue);
                }
                _ => panic!("expected Text anchor"),
            }
        }
    }

    #[test]
    fn batch_move_commit_and_batch_remove_cascade_and_reparent_preserve_cards_and_undo() {
        let mut state = WorkspaceState::new();
        let doc_id = register_sample_doc(&mut state);
        // Tree: root -> mid -> child -> grandchild
        let (_, c_root, n_root) = create_sample_text_excerpt(
            &mut state,
            doc_id,
            Some(MindMapInsertSpec {
                parent_id: None,
                x: 0.0,
                y: 0.0,
            }),
        );
        let n_root = n_root.unwrap();
        let (_, c_mid, n_mid) = create_sample_text_excerpt(
            &mut state,
            doc_id,
            Some(MindMapInsertSpec {
                parent_id: Some(n_root),
                x: 100.0,
                y: 10.0,
            }),
        );
        let n_mid = n_mid.unwrap();
        let (_, c_child, n_child) = create_sample_text_excerpt(
            &mut state,
            doc_id,
            Some(MindMapInsertSpec {
                parent_id: Some(n_mid),
                x: 200.0,
                y: 20.0,
            }),
        );
        let n_child = n_child.unwrap();
        let (_, c_gc, n_gc) = create_sample_text_excerpt(
            &mut state,
            doc_id,
            Some(MindMapInsertSpec {
                parent_id: Some(n_child),
                x: 300.0,
                y: 30.0,
            }),
        );
        let n_gc = n_gc.unwrap();

        // Populate redo stack and verify BatchMoveMindMapNodes does not push undo or clear redo.
        state
            .apply(Command::ToggleMindMapNodeCollapse { node_id: n_root })
            .unwrap();
        state.apply(Command::Undo).unwrap();
        assert!(state.can_redo());

        let live_ev = state
            .apply(Command::BatchMoveMindMapNodes {
                moves: vec![(n_mid, 110.0, 25.0), (n_child, 210.0, 35.0)],
            })
            .unwrap();
        assert_eq!(
            live_ev,
            vec![
                DomainEvent::MindMapNodeMoved {
                    node_id: n_mid,
                    x: 110.0,
                    y: 25.0,
                    debounced: true,
                },
                DomainEvent::MindMapNodeMoved {
                    node_id: n_child,
                    x: 210.0,
                    y: 35.0,
                    debounced: true,
                },
            ]
        );
        assert!(state.can_redo());

        // CommitBatchMindMapNodeMove pushes ONE undo entry and clears redo.
        let commit_ev = state
            .apply(Command::CommitBatchMindMapNodeMove {
                deltas: vec![
                    (n_mid, 100.0, 10.0, 150.0, 60.0),
                    (n_child, 200.0, 20.0, 250.0, 70.0),
                ],
            })
            .unwrap();
        assert_eq!(commit_ev.len(), 2);
        assert!(!state.can_redo());
        assert_eq!(state.snapshot().mindmap_nodes[&n_mid].x, 150.0);
        assert_eq!(state.snapshot().mindmap_nodes[&n_child].y, 70.0);

        state.apply(Command::Undo).unwrap();
        assert_eq!(state.snapshot().mindmap_nodes[&n_mid].x, 100.0);
        assert_eq!(state.snapshot().mindmap_nodes[&n_child].y, 20.0);
        state.apply(Command::Redo).unwrap();
        assert_eq!(state.snapshot().mindmap_nodes[&n_mid].x, 150.0);
        assert_eq!(state.snapshot().mindmap_nodes[&n_child].y, 70.0);

        // BatchRemoveMindMapNodes (cascade = false) removing both n_mid and n_child:
        // n_gc must reparent to n_root BEFORE n_child is removed, and n_child removed BEFORE n_mid!
        let snap_pre_remove = state.snapshot().clone();
        let reparent_ev = state
            .apply(Command::BatchRemoveMindMapNodes {
                node_ids: vec![n_mid, n_child, n_mid],
                cascade: false,
            })
            .unwrap();
        assert_eq!(reparent_ev.len(), 3);
        assert!(matches!(
            &reparent_ev[0],
            DomainEvent::MindMapNodeUpdated(n) if n.id == n_gc && n.parent_id == Some(n_root)
        ));
        assert_eq!(reparent_ev[1], DomainEvent::MindMapNodeRemoved(n_child));
        assert_eq!(reparent_ev[2], DomainEvent::MindMapNodeRemoved(n_mid));
        // All 4 cards & 4 anchors preserved!
        assert_eq!(state.snapshot().cards.len(), 4);
        assert_eq!(state.snapshot().anchors.len(), 4);
        assert!(state.snapshot().cards.contains_key(&c_root));
        assert!(state.snapshot().cards.contains_key(&c_mid));
        assert!(state.snapshot().cards.contains_key(&c_child));
        assert!(state.snapshot().cards.contains_key(&c_gc));

        // Undo reparent batch remove: creates n_mid, then n_child, then updates n_gc.
        let undo_rep = state.apply(Command::Undo).unwrap();
        assert!(matches!(
            &undo_rep[0],
            DomainEvent::MindMapNodeCreated(n) if n.id == n_mid
        ));
        assert!(matches!(
            &undo_rep[1],
            DomainEvent::MindMapNodeCreated(n) if n.id == n_child
        ));
        assert!(matches!(
            &undo_rep[2],
            DomainEvent::MindMapNodeUpdated(n) if n.id == n_gc && n.parent_id == Some(n_child)
        ));
        assert_eq!(state.snapshot(), &snap_pre_remove);

        // BatchRemoveMindMapNodes (cascade = true) on [n_child, n_mid]:
        // Removes n_gc, n_child, n_mid bottom-up in one atomic step, preserving all cards.
        let cascade_ev = state
            .apply(Command::BatchRemoveMindMapNodes {
                node_ids: vec![n_child, n_mid],
                cascade: true,
            })
            .unwrap();
        assert_eq!(
            cascade_ev,
            vec![
                DomainEvent::MindMapNodeRemoved(n_gc),
                DomainEvent::MindMapNodeRemoved(n_child),
                DomainEvent::MindMapNodeRemoved(n_mid),
            ]
        );
        assert_eq!(state.snapshot().mindmap_nodes.len(), 1);
        assert_eq!(state.snapshot().cards.len(), 4);
        assert_eq!(state.snapshot().anchors.len(), 4);

        // Undo restores top-down (n_mid -> n_child -> n_gc).
        let undo_cas = state.apply(Command::Undo).unwrap();
        let created_ids: Vec<MindMapNodeId> = undo_cas
            .iter()
            .map(|ev| match ev {
                DomainEvent::MindMapNodeCreated(n) => n.id,
                other => panic!("expected MindMapNodeCreated, got {other:?}"),
            })
            .collect();
        assert_eq!(created_ids, vec![n_mid, n_child, n_gc]);
        assert_eq!(state.snapshot(), &snap_pre_remove);
    }

    #[test]
    fn group_mindmap_nodes_creates_parent_and_undoes_in_fk_safe_order() {
        let mut state = WorkspaceState::new();
        let doc_id = register_sample_doc(&mut state);
        let (_, _, n_root) = create_sample_text_excerpt(
            &mut state,
            doc_id,
            Some(MindMapInsertSpec {
                parent_id: None,
                x: 0.0,
                y: 0.0,
            }),
        );
        let n_root = n_root.unwrap();
        let (_, _, n_a) = create_sample_text_excerpt(
            &mut state,
            doc_id,
            Some(MindMapInsertSpec {
                parent_id: Some(n_root),
                x: 300.0,
                y: 100.0,
            }),
        );
        let n_a = n_a.unwrap();
        let (_, _, n_b) = create_sample_text_excerpt(
            &mut state,
            doc_id,
            Some(MindMapInsertSpec {
                parent_id: Some(n_root),
                x: 340.0,
                y: 220.0,
            }),
        );
        let n_b = n_b.unwrap();
        let (_, _, n_a_child) = create_sample_text_excerpt(
            &mut state,
            doc_id,
            Some(MindMapInsertSpec {
                parent_id: Some(n_a),
                x: 560.0,
                y: 100.0,
            }),
        );
        let n_a_child = n_a_child.unwrap();

        // Empty batch returns EmptyBatch error.
        assert_eq!(
            state
                .apply(Command::GroupMindMapNodes {
                    node_ids: vec![],
                    group_title: "Empty".to_string(),
                    now_ms: 4_000,
                })
                .unwrap_err(),
            CoreError::EmptyBatch
        );

        let snap_before = state.snapshot().clone();
        // Selecting n_a, n_b, and n_a_child: only top-level [n_a, n_b] are reparented under group node!
        let events = state
            .apply(Command::GroupMindMapNodes {
                node_ids: vec![n_a, n_b, n_a_child],
                group_title: "Replication Group".to_string(),
                now_ms: 5_000,
            })
            .unwrap();
        assert_eq!(events.len(), 4);
        let group_card_id = match &events[0] {
            DomainEvent::CardCreated(c) => {
                assert_eq!(c.custom_title.as_deref(), Some("Replication Group"));
                c.id
            }
            other => panic!("expected CardCreated first, got {other:?}"),
        };
        let group_node_id = match &events[1] {
            DomainEvent::MindMapNodeCreated(n) => {
                assert_eq!(n.card_id, group_card_id);
                assert_eq!(n.parent_id, Some(n_root));
                assert!((n.x - (300.0 - 280.0)).abs() < 1e-4);
                assert!((n.y - 160.0).abs() < 1e-4);
                n.id
            }
            other => panic!("expected MindMapNodeCreated second, got {other:?}"),
        };
        assert!(matches!(
            &events[2],
            DomainEvent::MindMapNodeUpdated(n) if n.parent_id == Some(group_node_id)
        ));
        assert!(matches!(
            &events[3],
            DomainEvent::MindMapNodeUpdated(n) if n.parent_id == Some(group_node_id)
        ));
        // n_a_child remains attached to n_a.
        assert_eq!(
            state.snapshot().mindmap_nodes[&n_a_child].parent_id,
            Some(n_a)
        );

        // Undo must restore n_a & n_b parents BEFORE removing group_node & group_card!
        let undo_ev = state.apply(Command::Undo).unwrap();
        assert_eq!(undo_ev.len(), 4);
        assert!(matches!(
            &undo_ev[0],
            DomainEvent::MindMapNodeUpdated(n) if n.parent_id == Some(n_root)
        ));
        assert!(matches!(
            &undo_ev[1],
            DomainEvent::MindMapNodeUpdated(n) if n.parent_id == Some(n_root)
        ));
        assert_eq!(undo_ev[2], DomainEvent::MindMapNodeRemoved(group_node_id));
        assert_eq!(undo_ev[3], DomainEvent::CardRemoved(group_card_id));
        // Entities match pre-group snapshot, while next_card_seq_no stays monotonically incremented.
        assert_eq!(state.snapshot().documents, snap_before.documents);
        assert_eq!(state.snapshot().anchors, snap_before.anchors);
        assert_eq!(state.snapshot().cards, snap_before.cards);
        assert_eq!(state.snapshot().mindmap_nodes, snap_before.mindmap_nodes);
        assert_eq!(state.snapshot().card_links, snap_before.card_links);
        assert_eq!(
            state.snapshot().next_card_seq_no,
            snap_before.next_card_seq_no + 1
        );

        // Redo restores the group cleanly.
        state.apply(Command::Redo).unwrap();
        assert!(state.snapshot().mindmap_nodes.contains_key(&group_node_id));
        assert_eq!(
            state.snapshot().mindmap_nodes[&n_a].parent_id,
            Some(group_node_id)
        );
        assert_eq!(
            state.snapshot().mindmap_nodes[&n_b].parent_id,
            Some(group_node_id)
        );
    }

    #[test]
    fn merge_cards_unifies_anchors_1_to_n_redirects_links_handles_descendant_target_and_undoes_atomically(
    ) {
        let mut state = WorkspaceState::new();
        let doc_id = register_sample_doc(&mut state);

        // Build tree: root -> source -> mid -> target, plus source -> sibling_child, and external card.
        let (_, _, n_root) = create_sample_text_excerpt(
            &mut state,
            doc_id,
            Some(MindMapInsertSpec {
                parent_id: None,
                x: 0.0,
                y: 0.0,
            }),
        );
        let n_root = n_root.unwrap();

        let (a_src, c_src, n_src) = create_sample_text_excerpt(
            &mut state,
            doc_id,
            Some(MindMapInsertSpec {
                parent_id: Some(n_root),
                x: 100.0,
                y: 0.0,
            }),
        );
        let n_src = n_src.unwrap();

        let (_, _, n_mid) = create_sample_text_excerpt(
            &mut state,
            doc_id,
            Some(MindMapInsertSpec {
                parent_id: Some(n_src),
                x: 200.0,
                y: 0.0,
            }),
        );
        let n_mid = n_mid.unwrap();

        let (a_tgt, c_tgt, n_tgt) = create_sample_text_excerpt(
            &mut state,
            doc_id,
            Some(MindMapInsertSpec {
                parent_id: Some(n_mid),
                x: 300.0,
                y: 0.0,
            }),
        );
        let n_tgt = n_tgt.unwrap();

        let (_, c_ext, _) = create_sample_text_excerpt(&mut state, doc_id, None);

        // Populate distinct notes, tags, and title on source & target.
        state
            .apply(Command::UpdateCardNote {
                card_id: c_src,
                note_markdown: "Source note".to_string(),
                now_ms: 2_100,
            })
            .unwrap();
        state
            .apply(Command::UpdateCardTags {
                card_id: c_src,
                tags: vec!["shared".to_string(), "src_only".to_string()],
                now_ms: 2_110,
            })
            .unwrap();
        state
            .apply(Command::SetCardTitle {
                card_id: c_src,
                title: Some("Inherited Title".to_string()),
                now_ms: 2_120,
            })
            .unwrap();
        state
            .apply(Command::UpdateCardNote {
                card_id: c_tgt,
                note_markdown: "Target note".to_string(),
                now_ms: 2_130,
            })
            .unwrap();
        state
            .apply(Command::UpdateCardTags {
                card_id: c_tgt,
                tags: vec!["shared".to_string(), "tgt_only".to_string()],
                now_ms: 2_140,
            })
            .unwrap();

        // Links:
        // 1. c_src -> c_tgt (becomes self-link -> must be dropped!)
        // 2. c_src -> c_ext (redirects to c_tgt -> c_ext)
        // 3. c_ext -> c_src (redirects to c_ext -> c_tgt, but c_ext -> c_tgt ALREADY exists -> duplicate dropped!)
        state
            .apply(Command::CreateCardLink {
                source_id: c_src,
                target_id: c_tgt,
                label: Some("self".to_string()),
                now_ms: 2_200,
            })
            .unwrap();
        state
            .apply(Command::CreateCardLink {
                source_id: c_src,
                target_id: c_ext,
                label: Some("out".to_string()),
                now_ms: 2_210,
            })
            .unwrap();
        state
            .apply(Command::CreateCardLink {
                source_id: c_ext,
                target_id: c_src,
                label: Some("in_dup".to_string()),
                now_ms: 2_220,
            })
            .unwrap();
        state
            .apply(Command::CreateCardLink {
                source_id: c_ext,
                target_id: c_tgt,
                label: Some("in_existing".to_string()),
                now_ms: 2_230,
            })
            .unwrap();

        // Self-merge is rejected.
        assert_eq!(
            state
                .apply(Command::MergeCards {
                    source_node_id: n_src,
                    target_node_id: n_src,
                    now_ms: 2_900,
                })
                .unwrap_err(),
            CoreError::CannotMergeSameNode(n_src)
        );

        let snap_before_merge = state.snapshot().clone();

        // Merge n_src into descendant n_tgt!
        let merge_events = state
            .apply(Command::MergeCards {
                source_node_id: n_src,
                target_node_id: n_tgt,
                now_ms: 3_000,
            })
            .unwrap();

        // Verify FK-safe event ordering: CardRemoved(c_src) is strictly AFTER MindMapNodeRemoved(n_src)
        // and all CardLinkRemoved events.
        let pos_node_removed = merge_events
            .iter()
            .position(|e| e == &DomainEvent::MindMapNodeRemoved(n_src))
            .unwrap();
        let pos_card_removed = merge_events
            .iter()
            .position(|e| e == &DomainEvent::CardRemoved(c_src))
            .unwrap();
        assert!(pos_node_removed < pos_card_removed);

        // Verify 1 Card : N Anchors & content merge.
        assert!(!state.snapshot().cards.contains_key(&c_src));
        assert!(!state.snapshot().mindmap_nodes.contains_key(&n_src));
        let merged = &state.snapshot().cards[&c_tgt];
        assert_eq!(merged.all_anchor_ids(), vec![a_tgt, a_src]);
        assert!(merged.has_anchor(a_tgt));
        assert!(merged.has_anchor(a_src));
        assert_eq!(state.card_for_anchor(a_src).unwrap().id, c_tgt);
        assert_eq!(state.card_for_anchor(a_tgt).unwrap().id, c_tgt);
        assert_eq!(merged.custom_title.as_deref(), Some("Inherited Title"));
        assert_eq!(merged.note_markdown, "Target note\n\nSource note");
        assert_eq!(
            merged.tags,
            vec![
                "shared".to_string(),
                "tgt_only".to_string(),
                "src_only".to_string()
            ]
        );

        // Verify tree stayed acyclic: n_tgt lifted to n_root, n_mid reparented under n_tgt!
        assert_eq!(
            state.snapshot().mindmap_nodes[&n_tgt].parent_id,
            Some(n_root)
        );
        assert_eq!(
            state.snapshot().mindmap_nodes[&n_mid].parent_id,
            Some(n_tgt)
        );
        assert!(!state.would_create_cycle(n_mid, Some(n_tgt)));

        // Verify links: only (c_ext -> c_tgt) and (c_tgt -> c_ext) remain (no self-link, no dup!).
        let link_pairs: BTreeSet<(CardId, CardId)> = state
            .snapshot()
            .card_links
            .values()
            .map(|l| (l.source_id, l.target_id))
            .collect();
        assert_eq!(link_pairs.len(), 2);
        assert!(link_pairs.contains(&(c_ext, c_tgt)));
        assert!(link_pairs.contains(&(c_tgt, c_ext)));

        // Single atomic Undo restores EVERYTHING identically!
        let undo_events = state.apply(Command::Undo).unwrap();
        let pos_src_card_created = undo_events
            .iter()
            .position(|e| matches!(e, DomainEvent::CardCreated(c) if c.id == c_src))
            .unwrap();
        let pos_src_node_created = undo_events
            .iter()
            .position(|e| matches!(e, DomainEvent::MindMapNodeCreated(n) if n.id == n_src))
            .unwrap();
        assert!(pos_src_card_created < pos_src_node_created);
        assert_eq!(state.snapshot(), &snap_before_merge);

        // Redo reapplies merge cleanly.
        state.apply(Command::Redo).unwrap();
        assert!(!state.snapshot().cards.contains_key(&c_src));
        assert_eq!(state.card_for_anchor(a_src).unwrap().id, c_tgt);
    }

    #[test]
    fn detach_mindmap_node_and_expand_mindmap_path() {
        let mut state = WorkspaceState::new();
        let doc_id = register_sample_doc(&mut state);
        let (_, _, n_root) = create_sample_text_excerpt(
            &mut state,
            doc_id,
            Some(MindMapInsertSpec {
                parent_id: None,
                x: 0.0,
                y: 0.0,
            }),
        );
        let n_root = n_root.unwrap();
        let (_, _, n_mid) = create_sample_text_excerpt(
            &mut state,
            doc_id,
            Some(MindMapInsertSpec {
                parent_id: Some(n_root),
                x: 100.0,
                y: 0.0,
            }),
        );
        let n_mid = n_mid.unwrap();
        let (_, _, n_leaf) = create_sample_text_excerpt(
            &mut state,
            doc_id,
            Some(MindMapInsertSpec {
                parent_id: Some(n_mid),
                x: 200.0,
                y: 0.0,
            }),
        );
        let n_leaf = n_leaf.unwrap();

        // Detaching an already-root node is a clean no-op.
        assert!(state
            .apply(Command::DetachMindMapNode { node_id: n_root })
            .unwrap()
            .is_empty());

        // Collapse both n_root and n_mid, then ExpandMindMapPath on n_leaf.
        state
            .apply(Command::ToggleMindMapNodeCollapse { node_id: n_root })
            .unwrap();
        state
            .apply(Command::ToggleMindMapNodeCollapse { node_id: n_mid })
            .unwrap();
        assert!(state.snapshot().mindmap_nodes[&n_root].collapsed);
        assert!(state.snapshot().mindmap_nodes[&n_mid].collapsed);

        let expand_ev = state
            .apply(Command::ExpandMindMapPath { node_id: n_leaf })
            .unwrap();
        assert_eq!(expand_ev.len(), 2);
        assert!(!state.snapshot().mindmap_nodes[&n_root].collapsed);
        assert!(!state.snapshot().mindmap_nodes[&n_mid].collapsed);

        // Expanding again when no ancestor is collapsed is a clean no-op.
        assert!(state
            .apply(Command::ExpandMindMapPath { node_id: n_leaf })
            .unwrap()
            .is_empty());

        // Undo re-collapses both ancestors atomically.
        state.apply(Command::Undo).unwrap();
        assert!(state.snapshot().mindmap_nodes[&n_root].collapsed);
        assert!(state.snapshot().mindmap_nodes[&n_mid].collapsed);
        state.apply(Command::Redo).unwrap();
        assert!(!state.snapshot().mindmap_nodes[&n_root].collapsed);
        assert!(!state.snapshot().mindmap_nodes[&n_mid].collapsed);

        // Detach n_leaf -> becomes root; Undo restores parent_id = Some(n_mid).
        let detach_ev = state
            .apply(Command::DetachMindMapNode { node_id: n_leaf })
            .unwrap();
        assert!(matches!(
            &detach_ev[0],
            DomainEvent::MindMapNodeUpdated(n) if n.id == n_leaf && n.parent_id.is_none()
        ));
        assert_eq!(state.snapshot().mindmap_nodes[&n_leaf].parent_id, None);

        state.apply(Command::Undo).unwrap();
        assert_eq!(
            state.snapshot().mindmap_nodes[&n_leaf].parent_id,
            Some(n_mid)
        );
        state.apply(Command::Redo).unwrap();
        assert_eq!(state.snapshot().mindmap_nodes[&n_leaf].parent_id, None);
    }

    #[test]
    fn delete_card_permanently_cascades_and_undoes_redoes_in_fk_safe_order() {
        let mut state = WorkspaceState::new();
        let doc_id = register_sample_doc(&mut state);

        // Missing card returns CardNotFound.
        let missing_card = CardId::new();
        assert_eq!(
            state
                .apply(Command::DeleteCardPermanently {
                    card_id: missing_card,
                })
                .unwrap_err(),
            CoreError::CardNotFound(missing_card)
        );

        // Build tree: root -> mid_1 (c_target) -> mid_2 (same c_target) -> leaf (c_leaf)
        // Plus merge a second anchor into c_target so c_target owns 2 anchors, and link c_target <-> c_root.
        let (_, c_root, n_root) = create_sample_text_excerpt(
            &mut state,
            doc_id,
            Some(MindMapInsertSpec {
                parent_id: None,
                x: 0.0,
                y: 0.0,
            }),
        );
        let n_root = n_root.unwrap();

        let (a_target_1, c_target, n_mid_1) = create_sample_text_excerpt(
            &mut state,
            doc_id,
            Some(MindMapInsertSpec {
                parent_id: Some(n_root),
                x: 100.0,
                y: 0.0,
            }),
        );
        let n_mid_1 = n_mid_1.unwrap();

        let (a_target_2, _, n_extra_src) = create_sample_text_excerpt(
            &mut state,
            doc_id,
            Some(MindMapInsertSpec {
                parent_id: None,
                x: 500.0,
                y: 0.0,
            }),
        );
        let n_extra_src = n_extra_src.unwrap();

        state
            .apply(Command::MergeCards {
                source_node_id: n_extra_src,
                target_node_id: n_mid_1,
                now_ms: 2_500,
            })
            .unwrap();
        assert_eq!(
            state.snapshot().cards[&c_target].all_anchor_ids(),
            vec![a_target_1, a_target_2]
        );

        // Add a second mind map node referencing c_target directly under n_mid_1.
        let add_ev = state
            .apply(Command::AddCardToMindMap {
                card_id: c_target,
                parent_id: Some(n_mid_1),
                x: 200.0,
                y: 0.0,
                order_index: 0,
            })
            .unwrap();
        let n_mid_2 = match &add_ev[0] {
            DomainEvent::MindMapNodeCreated(n) => n.id,
            _ => unreachable!(),
        };

        // Add a surviving child leaf under n_mid_2.
        let (a_leaf, c_leaf, n_leaf) = create_sample_text_excerpt(
            &mut state,
            doc_id,
            Some(MindMapInsertSpec {
                parent_id: Some(n_mid_2),
                x: 300.0,
                y: 0.0,
            }),
        );
        let n_leaf = n_leaf.unwrap();

        // Create bidirectional links involving c_target.
        let l1_ev = state
            .apply(Command::CreateCardLink {
                source_id: c_target,
                target_id: c_root,
                label: Some("out".to_string()),
                now_ms: 3_000,
            })
            .unwrap();
        let l1 = match &l1_ev[0] {
            DomainEvent::CardLinkCreated(l) => l.id,
            _ => unreachable!(),
        };
        let l2_ev = state
            .apply(Command::CreateCardLink {
                source_id: c_leaf,
                target_id: c_target,
                label: Some("in".to_string()),
                now_ms: 3_001,
            })
            .unwrap();
        let l2 = match &l2_ev[0] {
            DomainEvent::CardLinkCreated(l) => l.id,
            _ => unreachable!(),
        };

        let snap_before_delete = state.snapshot().clone();

        let del_events = state
            .apply(Command::DeleteCardPermanently { card_id: c_target })
            .unwrap();

        // Verify FK-safe forward order:
        // reparent leaf -> remove n_mid_2 -> remove n_mid_1 -> remove links -> remove card -> remove anchors.
        let pos_reparent = del_events
            .iter()
            .position(|e| {
                matches!(e, DomainEvent::MindMapNodeUpdated(n) if n.id == n_leaf && n.parent_id == Some(n_root))
            })
            .unwrap();
        let pos_rm_mid2 = del_events
            .iter()
            .position(|e| e == &DomainEvent::MindMapNodeRemoved(n_mid_2))
            .unwrap();
        let pos_rm_mid1 = del_events
            .iter()
            .position(|e| e == &DomainEvent::MindMapNodeRemoved(n_mid_1))
            .unwrap();
        let pos_rm_l1 = del_events
            .iter()
            .position(|e| e == &DomainEvent::CardLinkRemoved(l1))
            .unwrap();
        let pos_rm_l2 = del_events
            .iter()
            .position(|e| e == &DomainEvent::CardLinkRemoved(l2))
            .unwrap();
        let pos_rm_card = del_events
            .iter()
            .position(|e| e == &DomainEvent::CardRemoved(c_target))
            .unwrap();
        let pos_rm_a1 = del_events
            .iter()
            .position(|e| e == &DomainEvent::AnchorRemoved(a_target_1))
            .unwrap();
        let pos_rm_a2 = del_events
            .iter()
            .position(|e| e == &DomainEvent::AnchorRemoved(a_target_2))
            .unwrap();

        assert!(pos_reparent < pos_rm_mid2);
        assert!(pos_rm_mid2 < pos_rm_mid1);
        assert!(pos_rm_mid1 < pos_rm_card);
        assert!(pos_rm_l1 < pos_rm_card);
        assert!(pos_rm_l2 < pos_rm_card);
        assert!(pos_rm_card < pos_rm_a1);
        assert!(pos_rm_card < pos_rm_a2);

        assert!(!state.snapshot().cards.contains_key(&c_target));
        assert!(!state.snapshot().anchors.contains_key(&a_target_1));
        assert!(!state.snapshot().anchors.contains_key(&a_target_2));
        assert!(!state.snapshot().mindmap_nodes.contains_key(&n_mid_1));
        assert!(!state.snapshot().mindmap_nodes.contains_key(&n_mid_2));
        assert!(state.snapshot().card_links.is_empty());
        assert_eq!(
            state.snapshot().mindmap_nodes[&n_leaf].parent_id,
            Some(n_root)
        );
        assert!(state.snapshot().anchors.contains_key(&a_leaf));

        // Single atomic Undo restores everything in FK-safe order!
        let undo_events = state.apply(Command::Undo).unwrap();
        let pos_cr_a1 = undo_events
            .iter()
            .position(|e| matches!(e, DomainEvent::AnchorCreated(a) if a.id == a_target_1))
            .unwrap();
        let pos_cr_a2 = undo_events
            .iter()
            .position(|e| matches!(e, DomainEvent::AnchorCreated(a) if a.id == a_target_2))
            .unwrap();
        let pos_cr_card = undo_events
            .iter()
            .position(|e| matches!(e, DomainEvent::CardCreated(c) if c.id == c_target))
            .unwrap();
        let pos_cr_mid1 = undo_events
            .iter()
            .position(|e| matches!(e, DomainEvent::MindMapNodeCreated(n) if n.id == n_mid_1))
            .unwrap();
        let pos_cr_mid2 = undo_events
            .iter()
            .position(|e| matches!(e, DomainEvent::MindMapNodeCreated(n) if n.id == n_mid_2))
            .unwrap();
        let pos_restore_leaf = undo_events
            .iter()
            .position(|e| {
                matches!(e, DomainEvent::MindMapNodeUpdated(n) if n.id == n_leaf && n.parent_id == Some(n_mid_2))
            })
            .unwrap();
        let pos_cr_l1 = undo_events
            .iter()
            .position(|e| matches!(e, DomainEvent::CardLinkCreated(l) if l.id == l1))
            .unwrap();

        assert!(pos_cr_a1 < pos_cr_card);
        assert!(pos_cr_a2 < pos_cr_card);
        assert!(pos_cr_card < pos_cr_mid1);
        assert!(pos_cr_mid1 < pos_cr_mid2);
        assert!(pos_cr_mid2 < pos_restore_leaf);
        assert!(pos_cr_card < pos_cr_l1);
        assert_eq!(state.snapshot(), &snap_before_delete);

        // Redo re-deletes cleanly in FK-safe order.
        state.apply(Command::Redo).unwrap();
        assert!(!state.snapshot().cards.contains_key(&c_target));
        assert!(!state.snapshot().anchors.contains_key(&a_target_1));
        assert!(!state.snapshot().anchors.contains_key(&a_target_2));
        assert_eq!(
            state.snapshot().mindmap_nodes[&n_leaf].parent_id,
            Some(n_root)
        );
    }

    #[test]
    fn update_region_anchor_rect_and_set_cards_color_sync_region_color_with_undo() {
        let mut state = WorkspaceState::new();
        let doc_id = register_sample_doc(&mut state);
        let (text_anchor_id, _, _) = create_sample_text_excerpt(&mut state, doc_id, None);

        let initial_rect = NormRect::new(0.1, 0.2, 0.3, 0.25).unwrap();
        let region_ev = state
            .apply(Command::CreateRegionExcerpt {
                doc_id,
                page_idx: 1,
                norm_rect: initial_rect,
                image_blob_hash: "blob_v1".to_string(),
                caption: "Figure 1".to_string(),
                note_markdown: String::new(),
                mindmap: None,
                now_ms: 2_000,
            })
            .unwrap();
        let region_anchor_id = match &region_ev[0] {
            DomainEvent::AnchorCreated(a) => a.id,
            _ => unreachable!(),
        };
        let region_card_id = match &region_ev[1] {
            DomainEvent::CardCreated(c) => c.id,
            _ => unreachable!(),
        };

        // Calling UpdateRegionAnchorRect on a Text anchor returns AnchorIsNotRegion.
        assert_eq!(
            state
                .apply(Command::UpdateRegionAnchorRect {
                    anchor_id: text_anchor_id,
                    norm_rect: NormRect::new(0.2, 0.2, 0.4, 0.4).unwrap(),
                    image_blob_hash: "blob_x".to_string(),
                    now_ms: 2_100,
                })
                .unwrap_err(),
            CoreError::AnchorIsNotRegion(text_anchor_id)
        );

        // Calling on missing anchor or empty hash or invalid rect returns respective errors.
        let missing_anchor = AnchorId::new();
        assert_eq!(
            state
                .apply(Command::UpdateRegionAnchorRect {
                    anchor_id: missing_anchor,
                    norm_rect: initial_rect,
                    image_blob_hash: "blob_x".to_string(),
                    now_ms: 2_101,
                })
                .unwrap_err(),
            CoreError::AnchorNotFound(missing_anchor)
        );
        assert_eq!(
            state
                .apply(Command::UpdateRegionAnchorRect {
                    anchor_id: region_anchor_id,
                    norm_rect: initial_rect,
                    image_blob_hash: "   ".to_string(),
                    now_ms: 2_102,
                })
                .unwrap_err(),
            CoreError::EmptyImageBlobHash
        );
        assert!(matches!(
            state.apply(Command::UpdateRegionAnchorRect {
                anchor_id: region_anchor_id,
                norm_rect: NormRect {
                    x: 0.8,
                    y: 0.2,
                    width: 0.5,
                    height: 0.2,
                },
                image_blob_hash: "blob_v2".to_string(),
                now_ms: 2_103,
            }),
            Err(CoreError::InvalidNormalizedCoord(_))
        ));

        // SetCardsColor updates Region anchor color AND card color, and Undo restores both.
        let color_ev = state
            .apply(Command::SetCardsColor {
                card_ids: vec![region_card_id],
                color: AnnotationColor::Green,
                now_ms: 3_000,
            })
            .unwrap();
        assert!(color_ev
            .iter()
            .any(|e| matches!(e, DomainEvent::AnchorUpdated(a) if a.id == region_anchor_id)));
        assert_eq!(
            state.snapshot().cards[&region_card_id].color,
            Some(AnnotationColor::Green)
        );
        assert!(matches!(
            &state.snapshot().anchors[&region_anchor_id].payload,
            AnchorPayload::Region {
                color: Some(AnnotationColor::Green),
                ..
            }
        ));

        // UpdateRegionAnchorRect updates rect & blob hash while preserving Region color & updating card timestamp.
        let snap_before_resize = state.snapshot().clone();
        let resized_rect = NormRect::new(0.15, 0.25, 0.5, 0.4).unwrap();
        let resize_ev = state
            .apply(Command::UpdateRegionAnchorRect {
                anchor_id: region_anchor_id,
                norm_rect: resized_rect,
                image_blob_hash: "blob_v2".to_string(),
                now_ms: 4_000,
            })
            .unwrap();
        assert_eq!(resize_ev.len(), 2);
        assert!(matches!(
            &resize_ev[0],
            DomainEvent::AnchorUpdated(a) if a.id == region_anchor_id
        ));
        assert!(matches!(
            &resize_ev[1],
            DomainEvent::CardUpdated(c) if c.id == region_card_id && c.updated_at_ms == 4_000
        ));
        assert_eq!(
            state.snapshot().anchors[&region_anchor_id].payload,
            AnchorPayload::Region {
                norm_rect: resized_rect,
                image_blob_hash: "blob_v2".to_string(),
                color: Some(AnnotationColor::Green),
            }
        );

        // Undo resize restores exact previous rect, blob hash, and card timestamp!
        state.apply(Command::Undo).unwrap();
        assert_eq!(state.snapshot(), &snap_before_resize);

        // Undo color change restores color = None on both card and Region anchor!
        state.apply(Command::Undo).unwrap();
        assert_eq!(state.snapshot().cards[&region_card_id].color, None);
        assert!(matches!(
            &state.snapshot().anchors[&region_anchor_id].payload,
            AnchorPayload::Region { color: None, .. }
        ));

        // Redo both color change and resize!
        state.apply(Command::Redo).unwrap();
        state.apply(Command::Redo).unwrap();
        assert_eq!(
            state.snapshot().anchors[&region_anchor_id].payload,
            AnchorPayload::Region {
                norm_rect: resized_rect,
                image_blob_hash: "blob_v2".to_string(),
                color: Some(AnnotationColor::Green),
            }
        );

        // Backward-compatibility check: legacy Region JSON without `color` deserializes with `color: None`.
        let legacy_json = r#"{"Region":{"norm_rect":{"x":0.1,"y":0.2,"width":0.3,"height":0.4},"image_blob_hash":"abc"}}"#;
        let parsed: AnchorPayload = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(
            parsed,
            AnchorPayload::Region {
                norm_rect: NormRect {
                    x: 0.1,
                    y: 0.2,
                    width: 0.3,
                    height: 0.4,
                },
                image_blob_hash: "abc".to_string(),
                color: None,
            }
        );
    }

    #[test]
    fn reparent_mindmap_node_normalizes_sibling_order_index_and_undoes() {
        let mut state = WorkspaceState::new();
        let doc_id = register_sample_doc(&mut state);

        let (_, _, root) = create_sample_text_excerpt(
            &mut state,
            doc_id,
            Some(MindMapInsertSpec {
                parent_id: None,
                x: 0.0,
                y: 0.0,
            }),
        );
        let root = root.unwrap();

        let (_, _, a) = create_sample_text_excerpt(
            &mut state,
            doc_id,
            Some(MindMapInsertSpec {
                parent_id: Some(root),
                x: 100.0,
                y: 0.0,
            }),
        );
        let a = a.unwrap();
        let (_, _, b) = create_sample_text_excerpt(
            &mut state,
            doc_id,
            Some(MindMapInsertSpec {
                parent_id: Some(root),
                x: 100.0,
                y: 100.0,
            }),
        );
        let b = b.unwrap();
        let (_, _, c) = create_sample_text_excerpt(
            &mut state,
            doc_id,
            Some(MindMapInsertSpec {
                parent_id: Some(root),
                x: 100.0,
                y: 200.0,
            }),
        );
        let c = c.unwrap();

        assert_eq!(state.snapshot().mindmap_nodes[&a].order_index, 0);
        assert_eq!(state.snapshot().mindmap_nodes[&b].order_index, 1);
        assert_eq!(state.snapshot().mindmap_nodes[&c].order_index, 2);

        let snap_initial = state.snapshot().clone();

        // Move `c` to slot 0 under `root` -> order becomes [c(0), a(1), b(2)].
        let ev = state
            .apply(Command::ReparentMindMapNode {
                node_id: c,
                new_parent_id: Some(root),
                new_order_index: 0,
            })
            .unwrap();
        assert_eq!(ev.len(), 3);
        assert_eq!(state.snapshot().mindmap_nodes[&c].order_index, 0);
        assert_eq!(state.snapshot().mindmap_nodes[&a].order_index, 1);
        assert_eq!(state.snapshot().mindmap_nodes[&b].order_index, 2);

        // Single Undo restores [a(0), b(1), c(2)] atomically!
        state.apply(Command::Undo).unwrap();
        assert_eq!(state.snapshot(), &snap_initial);

        // Redo reapplies [c(0), a(1), b(2)] atomically!
        state.apply(Command::Redo).unwrap();
        assert_eq!(state.snapshot().mindmap_nodes[&c].order_index, 0);
        assert_eq!(state.snapshot().mindmap_nodes[&a].order_index, 1);
        assert_eq!(state.snapshot().mindmap_nodes[&b].order_index, 2);

        // Negative order_index clamps to 0; moving `c` to slot -10 is a no-op since it's already at 0.
        let noop = state
            .apply(Command::ReparentMindMapNode {
                node_id: c,
                new_parent_id: Some(root),
                new_order_index: -10,
            })
            .unwrap();
        assert!(noop.is_empty());

        // Move `a` (currently 1) to slot 99 -> clamps to end: [c(0), b(1), a(2)].
        let ev2 = state
            .apply(Command::ReparentMindMapNode {
                node_id: a,
                new_parent_id: Some(root),
                new_order_index: 99,
            })
            .unwrap();
        assert_eq!(ev2.len(), 2); // Only b and a changed; c stayed at 0.
        assert_eq!(state.snapshot().mindmap_nodes[&c].order_index, 0);
        assert_eq!(state.snapshot().mindmap_nodes[&b].order_index, 1);
        assert_eq!(state.snapshot().mindmap_nodes[&a].order_index, 2);
    }

    #[test]
    fn remove_document_cascades_pure_cards_preserves_cross_doc_merged_cards_and_reports_counts() {
        let mut state = WorkspaceState::new();
        let doc1 = register_sample_doc(&mut state);
        let doc2_ev = state
            .apply(Command::RegisterDocument {
                doc_id: None,
                title: "Second Paper".to_string(),
                file_path: "/books/paper2.pdf".to_string(),
                relative_path: Some("paper2.pdf".to_string()),
                format: DocumentFormat::Pdf,
                page_count: 8,
                fingerprint: DocumentFingerprint {
                    file_size: 8192,
                    head_tail_blake3: "feedface".to_string(),
                },
                now_ms: 1_500,
            })
            .unwrap();
        let doc2 = match &doc2_ev[0] {
            DomainEvent::DocumentRegistered(d) => d.id,
            _ => unreachable!(),
        };

        // Missing document returns DocumentNotFound.
        let missing_doc = DocumentId::new();
        assert_eq!(
            state
                .apply(Command::RemoveDocument {
                    doc_id: missing_doc,
                })
                .unwrap_err(),
            CoreError::DocumentNotFound(missing_doc)
        );

        // Standalone root node (survives doc1 deletion).
        let standalone_ev = state
            .apply(Command::CreateStandaloneCard {
                title_or_excerpt: "Root Topic".to_string(),
                note_markdown: String::new(),
                tags: vec![],
                mindmap: Some(MindMapInsertSpec {
                    parent_id: None,
                    x: 0.0,
                    y: 0.0,
                }),
                now_ms: 2_000,
            })
            .unwrap();
        let c_standalone = match &standalone_ev[0] {
            DomainEvent::CardCreated(c) => c.id,
            _ => unreachable!(),
        };
        let n_standalone = match &standalone_ev[1] {
            DomainEvent::MindMapNodeCreated(n) => n.id,
            _ => unreachable!(),
        };

        // Pure doc1 card under n_standalone.
        let (a1_pure, c1_pure, n1_pure) = create_sample_text_excerpt(
            &mut state,
            doc1,
            Some(MindMapInsertSpec {
                parent_id: Some(n_standalone),
                x: 100.0,
                y: 0.0,
            }),
        );
        let n1_pure = n1_pure.unwrap();

        // Pure doc2 card placed as child of n1_pure (must reparent to n_standalone when doc1 is removed!).
        let (a2_pure, c2_pure, n2_pure) = create_sample_text_excerpt(
            &mut state,
            doc2,
            Some(MindMapInsertSpec {
                parent_id: Some(n1_pure),
                x: 200.0,
                y: 0.0,
            }),
        );
        let n2_pure = n2_pure.unwrap();

        // Cross-doc merged card: primary anchor from doc1, extra anchor from doc2.
        let (a1_mixed, c_mixed, n_mixed) = create_sample_text_excerpt(
            &mut state,
            doc1,
            Some(MindMapInsertSpec {
                parent_id: None,
                x: 0.0,
                y: 200.0,
            }),
        );
        let n_mixed = n_mixed.unwrap();
        let (a2_mixed, _, n2_src) = create_sample_text_excerpt(
            &mut state,
            doc2,
            Some(MindMapInsertSpec {
                parent_id: None,
                x: 100.0,
                y: 200.0,
            }),
        );
        let n2_src = n2_src.unwrap();

        state
            .apply(Command::MergeCards {
                source_node_id: n2_src,
                target_node_id: n_mixed,
                now_ms: 2_500,
            })
            .unwrap();
        assert_eq!(state.snapshot().cards[&c_mixed].anchor_id, Some(a1_mixed));
        assert_eq!(
            state.snapshot().cards[&c_mixed].extra_anchor_ids,
            vec![a2_mixed]
        );

        // Link touching c1_pure (must be removed) and link between surviving cards (must remain).
        let l_removed_ev = state
            .apply(Command::CreateCardLink {
                source_id: c1_pure,
                target_id: c_standalone,
                label: None,
                now_ms: 3_000,
            })
            .unwrap();
        let l_removed = match &l_removed_ev[0] {
            DomainEvent::CardLinkCreated(l) => l.id,
            _ => unreachable!(),
        };
        let l_kept_ev = state
            .apply(Command::CreateCardLink {
                source_id: c_mixed,
                target_id: c2_pure,
                label: None,
                now_ms: 3_001,
            })
            .unwrap();
        let l_kept = match &l_kept_ev[0] {
            DomainEvent::CardLinkCreated(l) => l.id,
            _ => unreachable!(),
        };

        // Verify document_impact_counts before removal:
        // doc1 has 2 anchors (a1_pure, a1_mixed) and 1 pure card (c1_pure; c_mixed is cross-doc!).
        assert_eq!(state.document_impact_counts(doc1), (2, 1));
        assert_eq!(state.document_impact_counts(doc2), (2, 1));
        assert_eq!(state.document_impact_counts(missing_doc), (0, 0));
        assert!(state.can_undo());

        // Remove doc1!
        let events = state
            .apply(Command::RemoveDocument { doc_id: doc1 })
            .unwrap();

        // Verify FK-safe ordering:
        let pos_mixed_updated = events
            .iter()
            .position(|e| matches!(e, DomainEvent::CardUpdated(c) if c.id == c_mixed))
            .unwrap();
        let pos_reparent_n2 = events
            .iter()
            .position(|e| {
                matches!(e, DomainEvent::MindMapNodeUpdated(n) if n.id == n2_pure && n.parent_id == Some(n_standalone))
            })
            .unwrap();
        let pos_rm_n1 = events
            .iter()
            .position(|e| e == &DomainEvent::MindMapNodeRemoved(n1_pure))
            .unwrap();
        let pos_rm_link = events
            .iter()
            .position(|e| e == &DomainEvent::CardLinkRemoved(l_removed))
            .unwrap();
        let pos_rm_card = events
            .iter()
            .position(|e| e == &DomainEvent::CardRemoved(c1_pure))
            .unwrap();
        let pos_rm_a1_pure = events
            .iter()
            .position(|e| e == &DomainEvent::AnchorRemoved(a1_pure))
            .unwrap();
        let pos_rm_a1_mixed = events
            .iter()
            .position(|e| e == &DomainEvent::AnchorRemoved(a1_mixed))
            .unwrap();
        let pos_rm_doc = events
            .iter()
            .position(|e| e == &DomainEvent::DocumentRemoved(doc1))
            .unwrap();

        assert!(pos_mixed_updated < pos_rm_a1_mixed);
        assert!(pos_reparent_n2 < pos_rm_n1);
        assert!(pos_rm_n1 < pos_rm_card);
        assert!(pos_rm_link < pos_rm_card);
        assert!(pos_rm_card < pos_rm_a1_pure);
        assert!(pos_rm_a1_pure < pos_rm_doc);
        assert!(pos_rm_a1_mixed < pos_rm_doc);

        // Verify post-removal snapshot state:
        assert!(!state.snapshot().documents.contains_key(&doc1));
        assert!(state.snapshot().documents.contains_key(&doc2));
        assert!(!state.snapshot().anchors.contains_key(&a1_pure));
        assert!(!state.snapshot().anchors.contains_key(&a1_mixed));
        assert!(state.snapshot().anchors.contains_key(&a2_pure));
        assert!(state.snapshot().anchors.contains_key(&a2_mixed));
        assert!(!state.snapshot().cards.contains_key(&c1_pure));
        assert!(state.snapshot().cards.contains_key(&c_standalone));
        assert!(state.snapshot().cards.contains_key(&c2_pure));
        assert!(state.snapshot().cards.contains_key(&c_mixed));
        // Mixed card promoted a2_mixed to primary anchor_id and cleared extra_anchor_ids!
        assert_eq!(state.snapshot().cards[&c_mixed].anchor_id, Some(a2_mixed));
        assert!(state.snapshot().cards[&c_mixed].extra_anchor_ids.is_empty());
        assert_eq!(
            state.snapshot().mindmap_nodes[&n2_pure].parent_id,
            Some(n_standalone)
        );
        assert!(!state.snapshot().card_links.contains_key(&l_removed));
        assert!(state.snapshot().card_links.contains_key(&l_kept));
        // Undo/Redo history is cleared after destructive document removal.
        assert!(!state.can_undo());
        assert!(!state.can_redo());
    }

    #[test]
    fn card_seq_no_is_strictly_monotonic_across_delete_and_undo_and_custom_title_defaults_to_none()
    {
        let mut state = WorkspaceState::new();
        assert_eq!(state.snapshot().next_card_seq_no, 1);
        let doc_id = register_sample_doc(&mut state);

        // 1. Text excerpt card gets seq_no = 1 and custom_title = None.
        let (_, c1, n1) = create_sample_text_excerpt(
            &mut state,
            doc_id,
            Some(MindMapInsertSpec {
                parent_id: None,
                x: 0.0,
                y: 0.0,
            }),
        );
        let n1 = n1.unwrap();
        let card1 = &state.snapshot().cards[&c1];
        assert_eq!(card1.seq_no, 1);
        assert_eq!(card1.custom_title, None);
        assert_eq!(card1.custom_title_trimmed(), None);
        assert_eq!(card1.seq_label(), "#1");
        assert_eq!(card1.display_label(), "#1");
        assert_eq!(card1.display_title(), "Consistency models");

        // 2. Region excerpt card gets seq_no = 2 and custom_title = None.
        let region_ev = state
            .apply(Command::CreateRegionExcerpt {
                doc_id,
                page_idx: 0,
                norm_rect: NormRect::new(0.1, 0.1, 0.3, 0.2).unwrap(),
                image_blob_hash: "blob_hash_1".to_string(),
                caption: "Figure 1".to_string(),
                note_markdown: String::new(),
                mindmap: None,
                now_ms: 2_010,
            })
            .unwrap();
        let c2 = match &region_ev[1] {
            DomainEvent::CardCreated(c) => c.id,
            other => panic!("expected CardCreated, got {other:?}"),
        };
        assert_eq!(state.snapshot().cards[&c2].seq_no, 2);
        assert_eq!(state.snapshot().cards[&c2].custom_title, None);
        assert_eq!(state.snapshot().cards[&c2].display_label(), "#2");

        // 3. Standalone card gets seq_no = 3 and custom_title = None.
        let standalone_ev = state
            .apply(Command::CreateStandaloneCard {
                title_or_excerpt: "Standalone idea".to_string(),
                note_markdown: String::new(),
                tags: vec![],
                mindmap: Some(MindMapInsertSpec {
                    parent_id: None,
                    x: 200.0,
                    y: 0.0,
                }),
                now_ms: 2_020,
            })
            .unwrap();
        let c3 = match &standalone_ev[0] {
            DomainEvent::CardCreated(c) => c.id,
            other => panic!("expected CardCreated, got {other:?}"),
        };
        let n3 = match &standalone_ev[1] {
            DomainEvent::MindMapNodeCreated(n) => n.id,
            other => panic!("expected MindMapNodeCreated, got {other:?}"),
        };
        assert_eq!(state.snapshot().cards[&c3].seq_no, 3);
        assert_eq!(state.snapshot().cards[&c3].custom_title, None);
        assert_eq!(state.snapshot().cards[&c3].display_label(), "#3");

        // 4. Undo c3 creation: next_card_seq_no MUST remain 4 (never decremented).
        state.apply(Command::Undo).unwrap();
        assert!(!state.snapshot().cards.contains_key(&c3));
        assert_eq!(state.snapshot().next_card_seq_no, 4);

        // 5. Creating a new card after Undo gets seq_no = 4 (strictly monotonic).
        let c4_ev = state
            .apply(Command::CreateStandaloneCard {
                title_or_excerpt: "After undo".to_string(),
                note_markdown: String::new(),
                tags: vec![],
                mindmap: Some(MindMapInsertSpec {
                    parent_id: None,
                    x: 240.0,
                    y: 0.0,
                }),
                now_ms: 2_030,
            })
            .unwrap();
        let c4 = match &c4_ev[0] {
            DomainEvent::CardCreated(c) => c.id,
            other => panic!("expected CardCreated, got {other:?}"),
        };
        let n4 = match &c4_ev[1] {
            DomainEvent::MindMapNodeCreated(n) => n.id,
            other => panic!("expected MindMapNodeCreated, got {other:?}"),
        };
        assert_eq!(state.snapshot().cards[&c4].seq_no, 4);
        assert_eq!(state.snapshot().next_card_seq_no, 5);

        // 6. Permanently deleting c4 MUST NOT decrement next_card_seq_no.
        state
            .apply(Command::DeleteCardPermanently { card_id: c4 })
            .unwrap();
        assert!(!state.snapshot().cards.contains_key(&c4));
        assert_eq!(state.snapshot().next_card_seq_no, 5);

        // 7. GroupMindMapNodes gets seq_no = 5; empty group title keeps custom_title = None.
        let group_ev = state
            .apply(Command::GroupMindMapNodes {
                node_ids: vec![n1],
                group_title: "   ".to_string(),
                now_ms: 2_040,
            })
            .unwrap();
        let c5 = match &group_ev[0] {
            DomainEvent::CardCreated(c) => c.id,
            other => panic!("expected CardCreated, got {other:?}"),
        };
        assert_eq!(state.snapshot().cards[&c5].seq_no, 5);
        assert_eq!(state.snapshot().cards[&c5].custom_title, None);
        assert_eq!(state.snapshot().cards[&c5].display_label(), "#5");
        assert_eq!(state.snapshot().next_card_seq_no, 6);

        // 8. Legacy JSON snapshot compatibility: `title` alias maps to `custom_title`,
        //    and `from_snapshot` normalizes `next_card_seq_no >= max(seq_no) + 1`.
        let legacy_json = format!(
            r#"{{
                "documents": {{}},
                "anchors": {{}},
                "cards": {{
                    "{c1}": {{
                        "id": "{c1}",
                        "seq_no": 12,
                        "anchor_id": null,
                        "title": "Legacy Title",
                        "excerpt_text": "Body",
                        "note_markdown": "",
                        "tags": [],
                        "created_at_ms": 1,
                        "updated_at_ms": 1
                    }}
                }},
                "mindmap_nodes": {{}},
                "card_links": {{}}
            }}"#
        );
        let decoded = WorkspaceSnapshot::from_json(&legacy_json).unwrap();
        assert_eq!(
            decoded.cards[&c1].custom_title.as_deref(),
            Some("Legacy Title")
        );
        assert_eq!(decoded.cards[&c1].display_label(), "Legacy Title");
        let restored = WorkspaceState::from_snapshot(decoded);
        assert_eq!(restored.snapshot().next_card_seq_no, 13);
        let _ = (n3, n4);
    }

    #[test]
    fn apply_mindmap_layout_silent_updates_positions_without_polluting_undo_stack() {
        let mut state = WorkspaceState::new();
        let doc_id = register_sample_doc(&mut state);
        let (_, _, n1) = create_sample_text_excerpt(
            &mut state,
            doc_id,
            Some(MindMapInsertSpec {
                parent_id: None,
                x: 10.0,
                y: 20.0,
            }),
        );
        let n1 = n1.unwrap();
        let (_, _, n2) = create_sample_text_excerpt(
            &mut state,
            doc_id,
            Some(MindMapInsertSpec {
                parent_id: Some(n1),
                x: 250.0,
                y: 40.0,
            }),
        );
        let n2 = n2.unwrap();

        // Restore from snapshot so undo/redo stack starts completely empty.
        let mut state = WorkspaceState::from_snapshot(state.snapshot().clone());
        assert!(!state.can_undo());
        assert!(!state.can_redo());

        // Apply silent layout: n1 moves > 1e-3, n2 moves within <= 1e-3 tolerance,
        // and an unknown node id is gracefully ignored.
        let missing_node = MindMapNodeId::new();
        let events = state
            .apply(Command::ApplyMindMapLayoutSilent {
                positions: vec![
                    (n1, 100.0, 200.0),
                    (n2, 250.0005, 40.0005),
                    (missing_node, 999.0, 999.0),
                ],
            })
            .unwrap();

        assert_eq!(
            events,
            vec![DomainEvent::MindMapNodeMoved {
                node_id: n1,
                x: 100.0,
                y: 200.0,
                debounced: false,
            }]
        );
        assert_eq!(state.snapshot().mindmap_nodes[&n1].x, 100.0);
        assert_eq!(state.snapshot().mindmap_nodes[&n1].y, 200.0);
        // n2 stayed untouched because delta <= 1e-3.
        assert_eq!(state.snapshot().mindmap_nodes[&n2].x, 250.0);
        assert_eq!(state.snapshot().mindmap_nodes[&n2].y, 40.0);
        // Undo/Redo stack remains untouched.
        assert!(!state.can_undo());
        assert!(!state.can_redo());
        assert_eq!(state.apply(Command::Undo), Err(CoreError::NothingToUndo));

        // Also verify silent layout preserves existing non-empty undo AND redo stacks.
        state
            .apply(Command::ToggleMindMapNodeCollapse { node_id: n1 })
            .unwrap();
        state
            .apply(Command::ToggleMindMapNodeCollapse { node_id: n2 })
            .unwrap();
        state.apply(Command::Undo).unwrap();
        assert!(state.can_undo());
        assert!(state.can_redo());
        let undo_len_before = state.history.undo_len();
        let redo_len_before = state.history.redo_len();

        let events2 = state
            .apply(Command::ApplyMindMapLayoutSilent {
                positions: vec![(n2, 320.0, 140.0)],
            })
            .unwrap();
        assert_eq!(
            events2,
            vec![DomainEvent::MindMapNodeMoved {
                node_id: n2,
                x: 320.0,
                y: 140.0,
                debounced: false,
            }]
        );
        assert_eq!(state.history.undo_len(), undo_len_before);
        assert_eq!(state.history.redo_len(), redo_len_before);
    }

    #[test]
    fn delete_card_permanently_removes_merged_region_anchors_and_preserves_shared_anchor() {
        let mut state = WorkspaceState::new();
        let doc_id = register_sample_doc(&mut state);

        // Create region card 1 on mind map.
        let ev1 = state
            .apply(Command::CreateRegionExcerpt {
                doc_id,
                page_idx: 0,
                norm_rect: NormRect::new(0.1, 0.1, 0.2, 0.2).unwrap(),
                image_blob_hash: "region_blob_primary".to_string(),
                caption: "Region 1".to_string(),
                note_markdown: String::new(),
                mindmap: Some(MindMapInsertSpec {
                    parent_id: None,
                    x: 0.0,
                    y: 0.0,
                }),
                now_ms: 1_000,
            })
            .unwrap();
        let a1 = match &ev1[0] {
            DomainEvent::AnchorCreated(a) => a.id,
            other => panic!("expected AnchorCreated, got {other:?}"),
        };
        let c1 = match &ev1[1] {
            DomainEvent::CardCreated(c) => c.id,
            other => panic!("expected CardCreated, got {other:?}"),
        };
        let n1 = match &ev1[2] {
            DomainEvent::MindMapNodeCreated(n) => n.id,
            other => panic!("expected MindMapNodeCreated, got {other:?}"),
        };

        // Create region card 2 on mind map and merge it into card 1.
        let ev2 = state
            .apply(Command::CreateRegionExcerpt {
                doc_id,
                page_idx: 0,
                norm_rect: NormRect::new(0.4, 0.1, 0.2, 0.2).unwrap(),
                image_blob_hash: "region_blob_extra".to_string(),
                caption: "Region 2".to_string(),
                note_markdown: String::new(),
                mindmap: Some(MindMapInsertSpec {
                    parent_id: None,
                    x: 200.0,
                    y: 0.0,
                }),
                now_ms: 1_010,
            })
            .unwrap();
        let a2 = match &ev2[0] {
            DomainEvent::AnchorCreated(a) => a.id,
            other => panic!("expected AnchorCreated, got {other:?}"),
        };
        let n2 = match &ev2[2] {
            DomainEvent::MindMapNodeCreated(n) => n.id,
            other => panic!("expected MindMapNodeCreated, got {other:?}"),
        };

        state
            .apply(Command::MergeCards {
                source_node_id: n2,
                target_node_id: n1,
                now_ms: 1_020,
            })
            .unwrap();
        assert_eq!(state.snapshot().cards[&c1].anchor_id, Some(a1));
        assert_eq!(state.snapshot().cards[&c1].extra_anchor_ids, vec![a2]);

        // Create region card 3 whose anchor a_shared will be shared with c1.
        let ev3 = state
            .apply(Command::CreateRegionExcerpt {
                doc_id,
                page_idx: 0,
                norm_rect: NormRect::new(0.1, 0.5, 0.2, 0.2).unwrap(),
                image_blob_hash: "region_blob_shared".to_string(),
                caption: "Shared Region".to_string(),
                note_markdown: String::new(),
                mindmap: Some(MindMapInsertSpec {
                    parent_id: Some(n1),
                    x: 240.0,
                    y: 120.0,
                }),
                now_ms: 1_030,
            })
            .unwrap();
        let a_shared = match &ev3[0] {
            DomainEvent::AnchorCreated(a) => a.id,
            other => panic!("expected AnchorCreated, got {other:?}"),
        };
        let c_other = match &ev3[1] {
            DomainEvent::CardCreated(c) => c.id,
            other => panic!("expected CardCreated, got {other:?}"),
        };
        let n_child = match &ev3[2] {
            DomainEvent::MindMapNodeCreated(n) => n.id,
            other => panic!("expected MindMapNodeCreated, got {other:?}"),
        };

        // Attach a_shared to c1's extra_anchor_ids via snapshot to test shared-anchor preservation.
        let mut snap = state.snapshot().clone();
        snap.cards
            .get_mut(&c1)
            .unwrap()
            .extra_anchor_ids
            .push(a_shared);
        let mut state = WorkspaceState::from_snapshot(snap);

        // Create a card link between c1 and c_other.
        let link_ev = state
            .apply(Command::CreateCardLink {
                source_id: c1,
                target_id: c_other,
                label: Some("relates".to_string()),
                now_ms: 1_040,
            })
            .unwrap();
        let link_id = match &link_ev[0] {
            DomainEvent::CardLinkCreated(l) => l.id,
            other => panic!("expected CardLinkCreated, got {other:?}"),
        };

        // Permanently delete c1.
        let events = state
            .apply(Command::DeleteCardPermanently { card_id: c1 })
            .unwrap();

        let pos_reparent = events
            .iter()
            .position(|e| {
                matches!(e, DomainEvent::MindMapNodeUpdated(n) if n.id == n_child && n.parent_id.is_none())
            })
            .expect("child node should be reparented");
        let pos_rm_node = events
            .iter()
            .position(|e| e == &DomainEvent::MindMapNodeRemoved(n1))
            .expect("MindMapNodeRemoved expected");
        let pos_rm_link = events
            .iter()
            .position(|e| e == &DomainEvent::CardLinkRemoved(link_id))
            .expect("CardLinkRemoved expected");
        let pos_rm_card = events
            .iter()
            .position(|e| e == &DomainEvent::CardRemoved(c1))
            .expect("CardRemoved expected");
        let pos_rm_a1 = events
            .iter()
            .position(|e| e == &DomainEvent::AnchorRemoved(a1))
            .expect("primary region anchor must be removed");
        let pos_rm_a2 = events
            .iter()
            .position(|e| e == &DomainEvent::AnchorRemoved(a2))
            .expect("merged extra region anchor must be removed");

        // Verify FK-safe ordering.
        assert!(pos_reparent < pos_rm_node);
        assert!(pos_rm_node < pos_rm_card);
        assert!(pos_rm_link < pos_rm_card);
        assert!(pos_rm_card < pos_rm_a1);
        assert!(pos_rm_card < pos_rm_a2);

        // Shared anchor MUST NOT be removed.
        assert!(!events.contains(&DomainEvent::AnchorRemoved(a_shared)));
        assert!(state.snapshot().anchors.contains_key(&a_shared));

        // Exclusive anchors, card, node, and link are completely gone.
        assert!(!state.snapshot().anchors.contains_key(&a1));
        assert!(!state.snapshot().anchors.contains_key(&a2));
        assert!(!state.snapshot().cards.contains_key(&c1));
        assert!(!state.snapshot().mindmap_nodes.contains_key(&n1));
        assert!(!state.snapshot().card_links.contains_key(&link_id));
        assert_eq!(state.snapshot().mindmap_nodes[&n_child].parent_id, None);

        // Undo restores all removed entities cleanly.
        state.apply(Command::Undo).unwrap();
        assert!(state.snapshot().anchors.contains_key(&a1));
        assert!(state.snapshot().anchors.contains_key(&a2));
        assert!(state.snapshot().anchors.contains_key(&a_shared));
        assert!(state.snapshot().cards.contains_key(&c1));
        assert!(state.snapshot().mindmap_nodes.contains_key(&n1));
        assert!(state.snapshot().card_links.contains_key(&link_id));
        assert_eq!(state.snapshot().mindmap_nodes[&n_child].parent_id, Some(n1));
    }

    #[test]
    fn document_format_extension_and_path_mapping() {
        assert_eq!(DocumentFormat::default(), DocumentFormat::Pdf);

        assert_eq!(
            DocumentFormat::from_extension("pdf"),
            Some(DocumentFormat::Pdf)
        );
        assert_eq!(
            DocumentFormat::from_extension("PDF"),
            Some(DocumentFormat::Pdf)
        );
        for ext in ["png", "PNG", "jpg", "JPG", "jpeg", "JpEg", "webp", "WEBP"] {
            assert_eq!(
                DocumentFormat::from_extension(ext),
                Some(DocumentFormat::Image),
                "extension {ext} should map to Image"
            );
        }
        for ext in ["md", "MD", "markdown", "Markdown"] {
            assert_eq!(
                DocumentFormat::from_extension(ext),
                Some(DocumentFormat::Markdown),
                "extension {ext} should map to Markdown"
            );
        }
        assert_eq!(
            DocumentFormat::from_extension("txt"),
            Some(DocumentFormat::PlainText)
        );
        assert_eq!(
            DocumentFormat::from_extension("TXT"),
            Some(DocumentFormat::PlainText)
        );
        assert_eq!(
            DocumentFormat::from_extension("epub"),
            Some(DocumentFormat::Epub)
        );
        assert_eq!(
            DocumentFormat::from_extension("EPUB"),
            Some(DocumentFormat::Epub)
        );
        assert_eq!(DocumentFormat::from_extension("docx"), None);
        assert_eq!(DocumentFormat::from_extension(""), None);

        for ext in DocumentFormat::SUPPORTED_EXTENSIONS {
            assert!(
                DocumentFormat::is_supported_extension(ext),
                "SUPPORTED_EXTENSIONS entry {ext} must be supported"
            );
        }
        assert!(!DocumentFormat::is_supported_extension("docx"));
        assert!(!DocumentFormat::is_supported_extension(""));

        assert_eq!(
            DocumentFormat::from_path(std::path::Path::new("/vault/notes/README.MD")),
            Some(DocumentFormat::Markdown)
        );
        assert_eq!(
            DocumentFormat::from_path(std::path::Path::new("/vault/no_ext")),
            None
        );
        assert_eq!(
            DocumentFormat::from_path_str_or_default("/vault/book.epub"),
            DocumentFormat::Epub
        );
        assert_eq!(
            DocumentFormat::from_path_str_or_default("/vault/unknown.bin"),
            DocumentFormat::Pdf
        );
    }

    #[test]
    fn document_format_badge_labels_and_storage_roundtrip() {
        let cases = [
            (DocumentFormat::Pdf, "PDF", "Pdf"),
            (DocumentFormat::Image, "IMG", "Image"),
            (DocumentFormat::Markdown, "MD", "Markdown"),
            (DocumentFormat::PlainText, "TXT", "PlainText"),
            (DocumentFormat::Epub, "EPUB", "Epub"),
        ];
        for (fmt, badge, storage) in cases {
            assert_eq!(fmt.badge_label(), badge);
            assert_eq!(fmt.as_storage_str(), storage);
            assert_eq!(DocumentFormat::from_storage_str(storage), Some(fmt));
            assert_eq!(
                DocumentFormat::from_storage_str(&storage.to_ascii_lowercase()),
                Some(fmt)
            );
            assert_eq!(
                DocumentFormat::from_storage_str(&storage.to_ascii_uppercase()),
                Some(fmt)
            );
        }
        assert_eq!(DocumentFormat::from_storage_str("Unknown"), None);
        assert_eq!(DocumentFormat::from_storage_str(""), None);
    }

    #[test]
    fn document_format_serde_backwards_compatibility_and_register_document() {
        let doc_id = DocumentId::new();
        let legacy_doc_json = format!(
            r#"{{
                "id": "{doc_id}",
                "title": "Legacy Book",
                "file_path": "/books/legacy.pdf",
                "page_count": 42,
                "fingerprint": {{
                    "file_size": 1024,
                    "head_tail_blake3": "abcd"
                }},
                "created_at_ms": 12345
            }}"#
        );
        let legacy_doc: Document = serde_json::from_str(&legacy_doc_json).unwrap();
        assert_eq!(legacy_doc.format, DocumentFormat::Pdf);
        assert_eq!(legacy_doc.relative_path, None);

        let legacy_cmd_json = r#"{
            "RegisterDocument": {
                "doc_id": null,
                "title": "Legacy Cmd",
                "file_path": "/books/legacy_cmd.pdf",
                "page_count": 12,
                "fingerprint": {
                    "file_size": 512,
                    "head_tail_blake3": "ef01"
                },
                "now_ms": 999
            }
        }"#;
        let legacy_cmd: Command = serde_json::from_str(legacy_cmd_json).unwrap();
        match &legacy_cmd {
            Command::RegisterDocument { format, .. } => {
                assert_eq!(*format, DocumentFormat::Pdf);
            }
            other => panic!("expected RegisterDocument, got {other:?}"),
        }

        let mut state = WorkspaceState::new();
        let events = state
            .apply(Command::RegisterDocument {
                doc_id: None,
                title: "Design Notes".to_string(),
                file_path: "/vault/design.md".to_string(),
                relative_path: Some("design.md".to_string()),
                format: DocumentFormat::Markdown,
                page_count: 4,
                fingerprint: sample_fingerprint(),
                now_ms: 2_000,
            })
            .unwrap();
        match &events[0] {
            DomainEvent::DocumentRegistered(doc) => {
                assert_eq!(doc.format, DocumentFormat::Markdown);
                assert_eq!(
                    state.snapshot().documents[&doc.id].format,
                    DocumentFormat::Markdown
                );
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }

    #[test]
    fn lazy_register_document_with_zero_pages_and_update_metadata_backfill() {
        let mut state = WorkspaceState::new();
        let doc_id = DocumentId::new();

        // Lazy registration with page_count == 0 must succeed.
        let reg_events = state
            .apply(Command::RegisterDocument {
                doc_id: Some(doc_id),
                title: "Lazy Book".to_string(),
                file_path: "/vault/lazy.pdf".to_string(),
                relative_path: Some("lazy.pdf".to_string()),
                format: DocumentFormat::Pdf,
                page_count: 0,
                fingerprint: sample_fingerprint(),
                now_ms: 1_000,
            })
            .expect("lazy registration with page_count 0 should succeed");
        assert_eq!(reg_events.len(), 1);
        assert_eq!(state.snapshot().documents[&doc_id].page_count, 0);
        assert!(!state.can_undo());

        // Backfilling real page_count on first open updates snapshot and emits DocumentMetadataUpdated.
        let update_events = state
            .apply(Command::UpdateDocumentMetadata {
                doc_id,
                page_count: 12,
            })
            .expect("updating document metadata should succeed");
        assert_eq!(
            update_events,
            vec![DomainEvent::DocumentMetadataUpdated {
                doc_id,
                page_count: 12,
            }]
        );
        assert_eq!(state.snapshot().documents[&doc_id].page_count, 12);
        assert!(
            !state.can_undo(),
            "metadata backfill must not push to undo stack"
        );

        // Re-applying the same page_count is idempotent.
        let noop_events = state
            .apply(Command::UpdateDocumentMetadata {
                doc_id,
                page_count: 12,
            })
            .expect("idempotent metadata update should succeed");
        assert!(noop_events.is_empty());
        assert_eq!(state.snapshot().documents[&doc_id].page_count, 12);

        // Unknown document ID returns DocumentNotFound.
        let missing_id = DocumentId::new();
        assert_eq!(
            state.apply(Command::UpdateDocumentMetadata {
                doc_id: missing_id,
                page_count: 5,
            }),
            Err(CoreError::DocumentNotFound(missing_id))
        );
    }
}
