#![forbid(unsafe_code)]
//! Mind map forest topology, deterministic tidy layout, and O(1) bidirectional card link index for GlossGraph.

pub mod forest;
pub mod layout;
pub mod link_index;

pub use forest::{ForestIndex, NavDirection, SiblingInsertSlot};
pub use layout::{
    compute_forest_layout, compute_forest_layout_with_sizes, suggest_child_position,
    suggest_child_position_with_sizes, LayoutConfig, NodeSize,
};
pub use link_index::LinkIndex;
