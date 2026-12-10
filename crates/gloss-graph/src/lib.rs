#![forbid(unsafe_code)]
//! Mind map forest topology, deterministic tidy layout, and O(1) bidirectional card link index for GlossGraph.

pub mod forest;
pub mod layout;
pub mod link_index;

pub use forest::{ForestIndex, NavDirection, SiblingInsertSlot};
pub use layout::{compute_forest_layout, suggest_child_position, LayoutConfig};
pub use link_index::LinkIndex;
