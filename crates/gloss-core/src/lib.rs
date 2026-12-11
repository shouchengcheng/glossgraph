#![forbid(unsafe_code)]
//! Pure domain models, commands, domain events, and workspace state machine for GlossGraph.

pub mod command;
pub mod fuzzy;
pub mod id;
pub mod model;
pub mod state;

pub use command::{Command, CoreError, DomainEvent, MindMapInsertSpec};
pub use fuzzy::{fuzzy_match_query, FuzzyMatch};
pub use id::{AnchorId, CardId, DocumentId, LinkId, MindMapNodeId};
pub use model::{
    Anchor, AnchorPayload, AnnotationColor, AnnotationStyle, Card, CardLink, Document,
    DocumentFingerprint, DocumentFormat, MindMapNode, NormPoint, NormQuad, NormRect,
};
pub use state::{UndoRedoStack, WorkspaceSnapshot, WorkspaceState};
