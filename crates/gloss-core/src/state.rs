//! Authoritative workspace state machine, undo/redo stack, and query helpers.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::command::{Command, CoreError, DomainEvent, MindMapInsertSpec};
use crate::id::{AnchorId, CardId, DocumentId, LinkId, MindMapNodeId};
use crate::model::{
    Anchor, AnchorPayload, Card, CardLink, Document, DocumentFingerprint, MindMapNode, NormQuad,
    NormRect,
};

/// Serializable snapshot of all persisted workspace entities.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceSnapshot {
    pub documents: BTreeMap<DocumentId, Document>,
    pub anchors: BTreeMap<AnchorId, Anchor>,
    pub cards: BTreeMap<CardId, Card>,
    pub mindmap_nodes: BTreeMap<MindMapNodeId, MindMapNode>,
    pub card_links: BTreeMap<LinkId, CardLink>,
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
enum UndoEntry {
    CreateEntities {
        anchor: Option<Anchor>,
        card: Card,
        node: Option<MindMapNode>,
    },
    UpdateCard {
        before: Card,
        after: Card,
    },
    CreateMindMapNode(MindMapNode),
    MoveNodes(Vec<NodePositionDelta>),
    UpdateMindMapNode {
        before: MindMapNode,
        after: MindMapNode,
    },
    RemoveMindMapNodeReparent {
        removed: MindMapNode,
        reparented_children: Vec<(MindMapNode, MindMapNode)>,
    },
    RemoveMindMapSubtree {
        top_down_nodes: Vec<MindMapNode>,
    },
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
            Self::UpdateCard { before, .. } => {
                snapshot.cards.insert(before.id, before.clone());
                vec![DomainEvent::CardUpdated(before.clone())]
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
            Self::RemoveMindMapSubtree { top_down_nodes } => {
                let mut events = Vec::with_capacity(top_down_nodes.len());
                // Recreate parents before children to satisfy FK order.
                for node in top_down_nodes {
                    snapshot.mindmap_nodes.insert(node.id, node.clone());
                    events.push(DomainEvent::MindMapNodeCreated(node.clone()));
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
            Self::UpdateCard { after, .. } => {
                snapshot.cards.insert(after.id, after.clone());
                vec![DomainEvent::CardUpdated(after.clone())]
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
            Self::RemoveMindMapSubtree { top_down_nodes } => {
                let mut events = Vec::with_capacity(top_down_nodes.len());
                // Remove children before parents to satisfy FK order.
                for node in top_down_nodes.iter().rev() {
                    snapshot.mindmap_nodes.remove(&node.id);
                    events.push(DomainEvent::MindMapNodeRemoved(node.id));
                }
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
#[derive(Debug, Default, Clone, PartialEq)]
pub struct WorkspaceState {
    snapshot: WorkspaceSnapshot,
    history: UndoRedoStack,
}

impl WorkspaceState {
    /// Creates an empty workspace state.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Restores workspace state from a persisted [`WorkspaceSnapshot`] with empty undo/redo history.
    #[must_use]
    pub fn from_snapshot(snapshot: WorkspaceSnapshot) -> Self {
        Self {
            snapshot,
            history: UndoRedoStack::new(),
        }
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

    /// Returns the card bound to `anchor_id`, if any.
    #[must_use]
    pub fn card_for_anchor(&self, anchor_id: AnchorId) -> Option<&Card> {
        self.snapshot
            .cards
            .values()
            .find(|card| card.anchor_id == Some(anchor_id))
    }

    /// Finds a registered document matching `fp` for file relocation healing.
    #[must_use]
    pub fn find_document_by_fingerprint(&self, fp: &DocumentFingerprint) -> Option<&Document> {
        self.snapshot
            .documents
            .values()
            .find(|doc| &doc.fingerprint == fp)
    }

    /// Validates and executes a [`Command`], returning ordered [`DomainEvent`]s or [`CoreError`].
    pub fn apply(&mut self, cmd: Command) -> Result<Vec<DomainEvent>, CoreError> {
        match cmd {
            Command::RegisterDocument {
                doc_id,
                title,
                file_path,
                page_count,
                fingerprint,
                now_ms,
            } => self.handle_register_document(
                doc_id,
                title,
                file_path,
                page_count,
                fingerprint,
                now_ms,
            ),
            Command::RelocateDocument { doc_id, new_path } => {
                self.handle_relocate_document(doc_id, new_path)
            }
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
            Command::CommitMindMapNodeMove {
                node_id,
                from_x,
                from_y,
                to_x,
                to_y,
            } => self.handle_commit_mindmap_node_move(node_id, from_x, from_y, to_x, to_y),
            Command::ApplyMindMapLayout { positions } => {
                self.handle_apply_mindmap_layout(positions)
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

    fn handle_register_document(
        &mut self,
        doc_id: Option<DocumentId>,
        title: String,
        file_path: String,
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
        }
        Ok(vec![DomainEvent::DocumentRelocated { doc_id, new_path }])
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
        let card = Card {
            id: CardId::new(),
            anchor_id: Some(anchor.id),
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
            },
            created_at_ms: now_ms,
        };
        let card = Card {
            id: CardId::new(),
            anchor_id: Some(anchor.id),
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

        let card = Card {
            id: CardId::new(),
            anchor_id: None,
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

        let mut after = before.clone();
        after.parent_id = new_parent_id;
        after.order_index = new_order_index;

        let entry = UndoEntry::UpdateMindMapNode { before, after };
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

        let events = state
            .apply(Command::RelocateDocument {
                doc_id: fixed_id,
                new_path: "/archive/a_moved.pdf".to_string(),
            })
            .unwrap();
        assert_eq!(
            events,
            vec![DomainEvent::DocumentRelocated {
                doc_id: fixed_id,
                new_path: "/archive/a_moved.pdf".to_string(),
            }]
        );
        assert_eq!(
            state.snapshot().documents[&fixed_id].file_path,
            "/archive/a_moved.pdf"
        );

        let missing_doc = DocumentId::new();
        assert_eq!(
            state
                .apply(Command::RelocateDocument {
                    doc_id: missing_doc,
                    new_path: "/nope.pdf".to_string(),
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
            DomainEvent::MindMapNodeUpdated(n) if n.id == n3 && n.parent_id == Some(n1) && n.order_index == 5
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
}
