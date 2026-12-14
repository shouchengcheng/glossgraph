#![forbid(unsafe_code)]
//! Mind map forest topology, deterministic tidy layout, and O(1) bidirectional card link index for GlossGraph.

pub mod camera;
pub mod filter;
pub mod forest;
pub mod layout;
pub mod link_index;
pub mod spatial_grid;

pub use camera::{
    compute_locate_node_plan, cubic_bezier_aabb_intersects_viewport,
    rect_intersects_world_viewport, LocateNodePlan, INFINITE_CANVAS_MAX_ZOOM,
    INFINITE_CANVAS_MIN_ZOOM, LOCATE_NODE_MIN_ZOOM, LOCATE_NODE_RESTORE_ZOOM,
};
pub use filter::{card_matches_tag_filter, collect_workspace_tags};
pub use forest::{ForestIndex, NavDirection, SiblingInsertSlot};
pub use layout::{
    compute_forest_layout, compute_forest_layout_with_sizes, suggest_child_position,
    suggest_child_position_with_sizes, LayoutConfig, NodeSize,
};
pub use link_index::LinkIndex;
pub use spatial_grid::{SpatialGrid, DEFAULT_SPATIAL_CELL_SIZE};
