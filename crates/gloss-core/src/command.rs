//! Commands, domain events, and domain error definitions for GlossGraph.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::id::{AnchorId, CardId, DocumentId, LinkId, MindMapNodeId};
use crate::model::{
    Anchor, AnnotationColor, AnnotationStyle, Card, CardLink, Document, DocumentFingerprint,
    DocumentFormat, MindMapNode, NormQuad, NormRect,
};

/// Placement specification for optionally inserting a newly created card onto the mind map.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MindMapInsertSpec {
    pub parent_id: Option<MindMapNodeId>,
    pub x: f32,
    pub y: f32,
}

/// State-transition commands accepted by [`crate::state::WorkspaceState::apply`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Command {
    RegisterDocument {
        doc_id: Option<DocumentId>,
        title: String,
        file_path: String,
        #[serde(default)]
        relative_path: Option<String>,
        #[serde(default)]
        format: DocumentFormat,
        page_count: u32,
        fingerprint: DocumentFingerprint,
        now_ms: i64,
    },
    RelocateDocument {
        doc_id: DocumentId,
        new_path: String,
        #[serde(default)]
        new_relative_path: Option<String>,
    },
    UpdateDocumentMetadata {
        doc_id: DocumentId,
        page_count: u32,
    },
    RemoveDocument {
        doc_id: DocumentId,
    },
    CreateTextExcerpt {
        doc_id: DocumentId,
        page_idx: u32,
        char_start: u32,
        char_end: u32,
        quad_points: Vec<NormQuad>,
        style: AnnotationStyle,
        excerpt_text: String,
        note_markdown: String,
        mindmap: Option<MindMapInsertSpec>,
        now_ms: i64,
    },
    CreateRegionExcerpt {
        doc_id: DocumentId,
        page_idx: u32,
        norm_rect: NormRect,
        image_blob_hash: String,
        caption: String,
        note_markdown: String,
        mindmap: Option<MindMapInsertSpec>,
        now_ms: i64,
    },
    CreateStandaloneCard {
        title_or_excerpt: String,
        note_markdown: String,
        tags: Vec<String>,
        mindmap: Option<MindMapInsertSpec>,
        now_ms: i64,
    },
    UpdateCardNote {
        card_id: CardId,
        note_markdown: String,
        now_ms: i64,
    },
    UpdateCardTags {
        card_id: CardId,
        tags: Vec<String>,
        now_ms: i64,
    },
    SetCardTitle {
        card_id: CardId,
        title: Option<String>,
        now_ms: i64,
    },
    SetCardsColor {
        card_ids: Vec<CardId>,
        color: AnnotationColor,
        now_ms: i64,
    },
    UpdateRegionAnchorRect {
        anchor_id: AnchorId,
        norm_rect: NormRect,
        image_blob_hash: String,
        now_ms: i64,
    },
    DeleteCardPermanently {
        card_id: CardId,
    },
    AddCardToMindMap {
        card_id: CardId,
        parent_id: Option<MindMapNodeId>,
        x: f32,
        y: f32,
        order_index: i32,
    },
    MoveMindMapNode {
        node_id: MindMapNodeId,
        x: f32,
        y: f32,
    },
    BatchMoveMindMapNodes {
        moves: Vec<(MindMapNodeId, f32, f32)>,
    },
    CommitMindMapNodeMove {
        node_id: MindMapNodeId,
        from_x: f32,
        from_y: f32,
        to_x: f32,
        to_y: f32,
    },
    CommitBatchMindMapNodeMove {
        deltas: Vec<(MindMapNodeId, f32, f32, f32, f32)>,
    },
    ApplyMindMapLayout {
        positions: Vec<(MindMapNodeId, f32, f32)>,
    },
    ApplyMindMapLayoutSilent {
        positions: Vec<(MindMapNodeId, f32, f32)>,
    },
    ReparentMindMapNode {
        node_id: MindMapNodeId,
        new_parent_id: Option<MindMapNodeId>,
        new_order_index: i32,
    },
    ToggleMindMapNodeCollapse {
        node_id: MindMapNodeId,
    },
    RemoveMindMapNode {
        node_id: MindMapNodeId,
        reparent_children: bool,
    },
    BatchRemoveMindMapNodes {
        node_ids: Vec<MindMapNodeId>,
        cascade: bool,
    },
    GroupMindMapNodes {
        node_ids: Vec<MindMapNodeId>,
        group_title: String,
        now_ms: i64,
    },
    MergeCards {
        source_node_id: MindMapNodeId,
        target_node_id: MindMapNodeId,
        now_ms: i64,
    },
    DetachMindMapNode {
        node_id: MindMapNodeId,
    },
    ExpandMindMapPath {
        node_id: MindMapNodeId,
    },
    CreateCardLink {
        source_id: CardId,
        target_id: CardId,
        label: Option<String>,
        now_ms: i64,
    },
    RemoveCardLink {
        link_id: LinkId,
    },
    NavigateToCardSource {
        card_id: CardId,
    },
    Undo,
    Redo,
}

/// Ordered domain events emitted by [`crate::state::WorkspaceState::apply`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum DomainEvent {
    DocumentRegistered(Document),
    DocumentRelocated {
        doc_id: DocumentId,
        new_path: String,
        #[serde(default)]
        new_relative_path: Option<String>,
    },
    DocumentMetadataUpdated {
        doc_id: DocumentId,
        page_count: u32,
    },
    DocumentRemoved(DocumentId),
    AnchorCreated(Anchor),
    AnchorUpdated(Anchor),
    AnchorRemoved(AnchorId),
    CardCreated(Card),
    CardUpdated(Card),
    CardRemoved(CardId),
    MindMapNodeCreated(MindMapNode),
    MindMapNodeMoved {
        node_id: MindMapNodeId,
        x: f32,
        y: f32,
        debounced: bool,
    },
    MindMapNodeUpdated(MindMapNode),
    MindMapNodeRemoved(MindMapNodeId),
    CardLinkCreated(CardLink),
    CardLinkRemoved(LinkId),
    JumpToAnchor {
        doc_id: DocumentId,
        page_idx: u32,
        anchor_id: AnchorId,
        focus_rect: Option<NormRect>,
    },
}

/// Errors produced by core domain validation and state transitions.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum CoreError {
    #[error("document not found: {0}")]
    DocumentNotFound(DocumentId),

    #[error("duplicate document: {0}")]
    DuplicateDocument(String),

    #[error("invalid page index {page_idx} for document {doc_id} with {page_count} pages")]
    InvalidPageIndex {
        doc_id: DocumentId,
        page_idx: u32,
        page_count: u32,
    },

    #[error("anchor not found: {0}")]
    AnchorNotFound(AnchorId),

    #[error("anchor is not a region excerpt: {0}")]
    AnchorIsNotRegion(AnchorId),

    #[error("card not found: {0}")]
    CardNotFound(CardId),

    #[error("mind map node not found: {0}")]
    NodeNotFound(MindMapNodeId),

    #[error("card link not found: {0}")]
    LinkNotFound(LinkId),

    #[error("invalid normalized coordinate: {0}")]
    InvalidNormalizedCoord(String),

    #[error("invalid character range: [{char_start}, {char_end})")]
    InvalidCharRange { char_start: u32, char_end: u32 },

    #[error("text excerpt must have at least one quad")]
    EmptyQuadPoints,

    #[error("region excerpt image blob hash cannot be empty")]
    EmptyImageBlobHash,

    #[error("reparenting mind map node would create a cycle")]
    CycleDetected,

    #[error("card cannot link to itself: {0}")]
    SelfLinkNotAllowed(CardId),

    #[error("duplicate card link from {source_id} to {target_id}")]
    DuplicateLink {
        source_id: CardId,
        target_id: CardId,
    },

    #[error("card has no source anchor: {0}")]
    CardHasNoSourceAnchor(CardId),

    #[error("cannot merge mind map node into itself or same card: {0}")]
    CannotMergeSameNode(MindMapNodeId),

    #[error("batch command requires at least one item")]
    EmptyBatch,

    #[error("nothing to undo")]
    NothingToUndo,

    #[error("nothing to redo")]
    NothingToRedo,
}
