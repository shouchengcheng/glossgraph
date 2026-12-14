//! Uniform Grid spatial index for O(1) mind map frustum culling and point hit-testing.

use std::collections::{HashMap, HashSet};

use gloss_core::MindMapNodeId;

/// Default world-space cell size (`512.0 × 512.0 pt`) for [`SpatialGrid`].
pub const DEFAULT_SPATIAL_CELL_SIZE: f32 = 512.0;

/// Minimum allowed cell size for [`SpatialGrid`] to prevent degenerate tiny cells.
const MIN_SPATIAL_CELL_SIZE: f32 = 16.0;

/// Uniform Grid spatial index mapping `(cx, cy)` cell coordinates to overlapping mind map nodes.
///
/// Stores each node's exact world-space AABB `[min_x, min_y, max_x, max_y]` alongside the cell
/// buckets so incremental `upsert` / `remove` operations and exact AABB queries run in O(1)
/// expected time relative to the number of cells touched.
#[derive(Debug, Clone)]
pub struct SpatialGrid {
    cell_size: f32,
    cells: HashMap<(i32, i32), Vec<MindMapNodeId>>,
    bounds: HashMap<MindMapNodeId, [f32; 4]>,
}

impl Default for SpatialGrid {
    fn default() -> Self {
        Self::new(DEFAULT_SPATIAL_CELL_SIZE)
    }
}

impl SpatialGrid {
    /// Creates an empty [`SpatialGrid`] with the given world-space cell size (clamped to `>= 16.0`).
    ///
    /// Non-finite values fall back to [`DEFAULT_SPATIAL_CELL_SIZE`].
    #[must_use]
    pub fn new(cell_size: f32) -> Self {
        let clamped_size = if cell_size.is_finite() {
            cell_size.max(MIN_SPATIAL_CELL_SIZE)
        } else {
            DEFAULT_SPATIAL_CELL_SIZE
        };
        Self {
            cell_size: clamped_size,
            cells: HashMap::new(),
            bounds: HashMap::new(),
        }
    }

    /// Returns the configured cell size in world-space units.
    #[must_use]
    pub fn cell_size(&self) -> f32 {
        self.cell_size
    }

    /// Removes all indexed nodes and cell buckets while preserving the configured cell size.
    pub fn clear(&mut self) {
        self.cells.clear();
        self.bounds.clear();
    }

    /// Returns the number of indexed mind map nodes.
    #[must_use]
    pub fn len(&self) -> usize {
        self.bounds.len()
    }

    /// Returns `true` if no mind map nodes are currently indexed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.bounds.is_empty()
    }

    /// Inserts or updates the world-space AABB for `id`.
    ///
    /// If `id` was previously indexed, its old cell memberships are cleanly updated (and if its
    /// cell range did not change, only its stored AABB is updated in place). Non-finite
    /// coordinates or dimensions are safely ignored.
    pub fn upsert(&mut self, id: MindMapNodeId, x: f32, y: f32, width: f32, height: f32) {
        if !x.is_finite() || !y.is_finite() || !width.is_finite() || !height.is_finite() {
            return;
        }
        let x2 = x + width;
        let y2 = y + height;
        if !x2.is_finite() || !y2.is_finite() {
            return;
        }

        let new_aabb = [x.min(x2), y.min(y2), x.max(x2), y.max(y2)];
        let new_range = self.aabb_to_cell_range(new_aabb);

        if let Some(old_aabb) = self.bounds.get(&id).copied() {
            let old_range = self.aabb_to_cell_range(old_aabb);
            if old_range == new_range {
                self.bounds.insert(id, new_aabb);
                return;
            }
            self.remove_from_cells(id, old_range);
        }

        self.insert_into_cells(id, new_range);
        self.bounds.insert(id, new_aabb);
    }

    /// Removes `id` from all grid cells and internal AABB storage.
    pub fn remove(&mut self, id: MindMapNodeId) {
        let Some(old_aabb) = self.bounds.remove(&id) else {
            return;
        };
        let old_range = self.aabb_to_cell_range(old_aabb);
        self.remove_from_cells(id, old_range);
    }

    /// Clears the grid and bulk-inserts all `(id, x, y, width, height)` items.
    pub fn rebuild(
        &mut self,
        items: impl IntoIterator<Item = (MindMapNodeId, f32, f32, f32, f32)>,
    ) {
        self.clear();
        for (id, x, y, width, height) in items {
            self.upsert(id, x, y, width, height);
        }
    }

    /// Returns deduplicated [`MindMapNodeId`]s whose AABB intersects (including touching edges)
    /// the query rectangle `[min_x, max_x] × [min_y, max_y]`.
    ///
    /// Returns an empty vector if any query coordinate is non-finite.
    #[must_use]
    pub fn query_rect(&self, min_x: f32, min_y: f32, max_x: f32, max_y: f32) -> Vec<MindMapNodeId> {
        if !min_x.is_finite() || !min_y.is_finite() || !max_x.is_finite() || !max_y.is_finite() {
            return Vec::new();
        }
        if self.bounds.is_empty() {
            return Vec::new();
        }

        let q_min_x = min_x.min(max_x);
        let q_max_x = min_x.max(max_x);
        let q_min_y = min_y.min(max_y);
        let q_max_y = min_y.max(max_y);

        let (min_cx, min_cy, max_cx, max_cy) =
            self.aabb_to_cell_range([q_min_x, q_min_y, q_max_x, q_max_y]);

        let span_x = (i64::from(max_cx) - i64::from(min_cx) + 1) as u64;
        let span_y = (i64::from(max_cy) - i64::from(min_cy) + 1) as u64;
        let cell_count = span_x.saturating_mul(span_y);

        // If the query spans more cells than there are indexed nodes (e.g. an extreme zoom-out),
        // scanning the stored bounds directly avoids iterating over huge numbers of empty cells.
        if cell_count > self.bounds.len() as u64 {
            return self
                .bounds
                .iter()
                .filter_map(|(&id, &aabb)| {
                    aabb_intersects(aabb, q_min_x, q_min_y, q_max_x, q_max_y).then_some(id)
                })
                .collect();
        }

        if min_cx == max_cx && min_cy == max_cy {
            let Some(bucket) = self.cells.get(&(min_cx, min_cy)) else {
                return Vec::new();
            };
            return bucket
                .iter()
                .copied()
                .filter(|id| {
                    self.bounds.get(id).is_some_and(|&aabb| {
                        aabb_intersects(aabb, q_min_x, q_min_y, q_max_x, q_max_y)
                    })
                })
                .collect();
        }

        let mut seen = HashSet::new();
        let mut results = Vec::new();
        for cy in min_cy..=max_cy {
            for cx in min_cx..=max_cx {
                let Some(bucket) = self.cells.get(&(cx, cy)) else {
                    continue;
                };
                for &id in bucket {
                    if !seen.insert(id) {
                        continue;
                    }
                    if self.bounds.get(&id).is_some_and(|&aabb| {
                        aabb_intersects(aabb, q_min_x, q_min_y, q_max_x, q_max_y)
                    }) {
                        results.push(id);
                    }
                }
            }
        }
        results
    }

    /// Returns deduplicated [`MindMapNodeId`]s whose AABB contains the world-space point `(wx, wy)`
    /// (including boundary edges) via an O(1) single-cell lookup.
    ///
    /// Returns an empty vector if either coordinate is non-finite.
    #[must_use]
    pub fn query_point(&self, wx: f32, wy: f32) -> Vec<MindMapNodeId> {
        if !wx.is_finite() || !wy.is_finite() || self.bounds.is_empty() {
            return Vec::new();
        }

        let cx = self.coord_to_cell(wx);
        let cy = self.coord_to_cell(wy);
        let Some(bucket) = self.cells.get(&(cx, cy)) else {
            return Vec::new();
        };

        bucket
            .iter()
            .copied()
            .filter(|id| {
                self.bounds
                    .get(id)
                    .is_some_and(|&aabb| aabb_contains_point(aabb, wx, wy))
            })
            .collect()
    }

    #[inline]
    fn coord_to_cell(&self, coord: f32) -> i32 {
        let scaled = (coord / self.cell_size).floor();
        if scaled <= i32::MIN as f32 {
            i32::MIN
        } else if scaled >= i32::MAX as f32 {
            i32::MAX
        } else {
            scaled as i32
        }
    }

    #[inline]
    fn aabb_to_cell_range(&self, aabb: [f32; 4]) -> (i32, i32, i32, i32) {
        (
            self.coord_to_cell(aabb[0]),
            self.coord_to_cell(aabb[1]),
            self.coord_to_cell(aabb[2]),
            self.coord_to_cell(aabb[3]),
        )
    }

    fn insert_into_cells(&mut self, id: MindMapNodeId, range: (i32, i32, i32, i32)) {
        let (min_cx, min_cy, max_cx, max_cy) = range;
        for cy in min_cy..=max_cy {
            for cx in min_cx..=max_cx {
                self.cells.entry((cx, cy)).or_default().push(id);
            }
        }
    }

    fn remove_from_cells(&mut self, id: MindMapNodeId, range: (i32, i32, i32, i32)) {
        let (min_cx, min_cy, max_cx, max_cy) = range;
        for cy in min_cy..=max_cy {
            for cx in min_cx..=max_cx {
                if let Some(bucket) = self.cells.get_mut(&(cx, cy)) {
                    if let Some(pos) = bucket.iter().position(|&existing| existing == id) {
                        bucket.swap_remove(pos);
                    }
                    if bucket.is_empty() {
                        self.cells.remove(&(cx, cy));
                    }
                }
            }
        }
    }
}

#[inline]
fn aabb_intersects(aabb: [f32; 4], q_min_x: f32, q_min_y: f32, q_max_x: f32, q_max_y: f32) -> bool {
    aabb[2] >= q_min_x && aabb[0] <= q_max_x && aabb[3] >= q_min_y && aabb[1] <= q_max_y
}

#[inline]
fn aabb_contains_point(aabb: [f32; 4], wx: f32, wy: f32) -> bool {
    aabb[0] <= wx && wx <= aabb[2] && aabb[1] <= wy && wy <= aabb[3]
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    /// Simple deterministic LCG for reproducible wide-canvas tests without external crates.
    struct DeterministicRng(u64);

    impl DeterministicRng {
        fn new(seed: u64) -> Self {
            Self(seed)
        }

        fn next_u32(&mut self) -> u32 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (self.0 >> 32) as u32
        }

        fn range_f32(&mut self, min: f32, max: f32) -> f32 {
            let unit = (self.next_u32() as f64) / (u32::MAX as f64);
            min + (unit as f32) * (max - min)
        }
    }

    fn brute_force_rect(
        nodes: &[(MindMapNodeId, f32, f32, f32, f32)],
        min_x: f32,
        min_y: f32,
        max_x: f32,
        max_y: f32,
    ) -> HashSet<MindMapNodeId> {
        let q_min_x = min_x.min(max_x);
        let q_max_x = min_x.max(max_x);
        let q_min_y = min_y.min(max_y);
        let q_max_y = min_y.max(max_y);
        nodes
            .iter()
            .filter_map(|&(id, x, y, w, h)| {
                let aabb = [x.min(x + w), y.min(y + h), x.max(x + w), y.max(y + h)];
                aabb_intersects(aabb, q_min_x, q_min_y, q_max_x, q_max_y).then_some(id)
            })
            .collect()
    }

    fn brute_force_point(
        nodes: &[(MindMapNodeId, f32, f32, f32, f32)],
        wx: f32,
        wy: f32,
    ) -> HashSet<MindMapNodeId> {
        nodes
            .iter()
            .filter_map(|&(id, x, y, w, h)| {
                let aabb = [x.min(x + w), y.min(y + h), x.max(x + w), y.max(y + h)];
                aabb_contains_point(aabb, wx, wy).then_some(id)
            })
            .collect()
    }

    #[test]
    fn cell_size_clamping_and_default() {
        assert!(
            (SpatialGrid::default().cell_size() - DEFAULT_SPATIAL_CELL_SIZE).abs() <= f32::EPSILON
        );
        assert!((SpatialGrid::new(0.0).cell_size() - MIN_SPATIAL_CELL_SIZE).abs() <= f32::EPSILON);
        assert!(
            (SpatialGrid::new(-100.0).cell_size() - MIN_SPATIAL_CELL_SIZE).abs() <= f32::EPSILON
        );
        assert!((SpatialGrid::new(8.5).cell_size() - MIN_SPATIAL_CELL_SIZE).abs() <= f32::EPSILON);
        assert!(
            (SpatialGrid::new(f32::NAN).cell_size() - DEFAULT_SPATIAL_CELL_SIZE).abs()
                <= f32::EPSILON
        );
        assert!(
            (SpatialGrid::new(f32::INFINITY).cell_size() - DEFAULT_SPATIAL_CELL_SIZE).abs()
                <= f32::EPSILON
        );
        assert!((SpatialGrid::new(256.0).cell_size() - 256.0).abs() <= f32::EPSILON);
    }

    #[test]
    fn thousand_nodes_query_rect_and_point_match_brute_force_with_zero_duplicates() {
        let mut rng = DeterministicRng::new(0x5EED_C0DE_2026);
        let mut nodes = Vec::with_capacity(1_000);
        for _ in 0..1_000 {
            let id = MindMapNodeId::new();
            let x = rng.range_f32(-12_000.0, 12_000.0);
            let y = rng.range_f32(-12_000.0, 12_000.0);
            // Include both small cards and large multi-cell spanning cards.
            let w = rng.range_f32(60.0, 900.0);
            let h = rng.range_f32(36.0, 650.0);
            nodes.push((id, x, y, w, h));
        }

        let mut grid = SpatialGrid::default();
        grid.rebuild(nodes.iter().copied());
        assert_eq!(grid.len(), 1_000);
        assert!(!grid.is_empty());

        // Test 120 varied viewport rectangles (single-cell, multi-cell, negative, reversed, huge).
        let mut rects = vec![
            (-15_000.0, -15_000.0, 15_000.0, 15_000.0), // whole canvas (triggers bounds scan fallback)
            (-512.0, -512.0, 0.0, 0.0),                 // exact negative cell boundary
            (0.0, 0.0, 512.0, 512.0),                   // exact positive cell boundary
            (400.0, 400.0, -400.0, -400.0),             // reversed coordinates
        ];
        for _ in 0..116 {
            let x0 = rng.range_f32(-13_000.0, 13_000.0);
            let y0 = rng.range_f32(-13_000.0, 13_000.0);
            let w = rng.range_f32(10.0, 3_000.0);
            let h = rng.range_f32(10.0, 3_000.0);
            rects.push((x0, y0, x0 + w, y0 + h));
        }

        for (min_x, min_y, max_x, max_y) in rects {
            let got = grid.query_rect(min_x, min_y, max_x, max_y);
            let got_set: HashSet<_> = got.iter().copied().collect();
            assert_eq!(
                got.len(),
                got_set.len(),
                "query_rect returned duplicate node IDs"
            );
            let expected = brute_force_rect(&nodes, min_x, min_y, max_x, max_y);
            assert_eq!(
                got_set, expected,
                "query_rect mismatch for ({min_x}, {min_y}, {max_x}, {max_y})"
            );
        }

        // Test 250 world points: mix of node centers, corners, cell boundaries, and random points.
        let mut points = vec![
            (0.0, 0.0),
            (-512.0, -512.0),
            (512.0, -512.0),
            (-512.0, 512.0),
            (512.0, 512.0),
        ];
        for &(.., x, y, w, h) in nodes.iter().take(80) {
            points.push((x + w * 0.5, y + h * 0.5));
            points.push((x, y));
            points.push((x + w, y + h));
        }
        for _ in 0..50 {
            points.push((
                rng.range_f32(-13_000.0, 13_000.0),
                rng.range_f32(-13_000.0, 13_000.0),
            ));
        }

        for (wx, wy) in points {
            let got = grid.query_point(wx, wy);
            let got_set: HashSet<_> = got.iter().copied().collect();
            assert_eq!(
                got.len(),
                got_set.len(),
                "query_point returned duplicate node IDs"
            );
            let expected = brute_force_point(&nodes, wx, wy);
            assert_eq!(got_set, expected, "query_point mismatch at ({wx}, {wy})");
        }
    }

    #[test]
    fn upsert_move_resize_and_remove_cleanly_update_old_cells() {
        let mut grid = SpatialGrid::new(512.0);
        let a = MindMapNodeId::new();
        let b = MindMapNodeId::new();

        // Insert node A spanning cells (0, 0) and (1, 0).
        grid.upsert(a, 400.0, 50.0, 200.0, 80.0);
        grid.upsert(b, -1200.0, -800.0, 220.0, 72.0);
        assert_eq!(grid.len(), 2);

        // Verify A is hit at both old cells.
        assert_eq!(grid.query_point(450.0, 80.0), vec![a]);
        assert_eq!(grid.query_point(550.0, 80.0), vec![a]);

        // Small move within the same cell range: updates AABB in place.
        grid.upsert(a, 410.0, 60.0, 200.0, 80.0);
        assert!(grid.query_point(405.0, 80.0).is_empty());
        assert_eq!(grid.query_point(450.0, 80.0), vec![a]);

        // Move A far into negative quadrant.
        grid.upsert(a, -3000.0, -2500.0, 180.0, 64.0);
        assert_eq!(grid.len(), 2);

        // Old cells must be completely cleaned up.
        assert!(grid.query_rect(350.0, 0.0, 650.0, 200.0).is_empty());
        assert!(grid.query_point(450.0, 80.0).is_empty());
        assert!(!grid.cells.contains_key(&(0, 0)));
        assert!(!grid.cells.contains_key(&(1, 0)));

        // New location is found accurately.
        assert_eq!(grid.query_point(-2900.0, -2460.0), vec![a]);
        assert_eq!(grid.query_rect(-3100.0, -2600.0, -2800.0, -2400.0), vec![a]);

        // Remove A and verify its new cells are also reclaimed.
        grid.remove(a);
        assert_eq!(grid.len(), 1);
        assert!(grid.query_point(-2900.0, -2460.0).is_empty());
        assert!(grid
            .query_rect(-3100.0, -2600.0, -2800.0, -2400.0)
            .is_empty());

        // Removing a non-existent ID is a safe no-op.
        grid.remove(a);
        assert_eq!(grid.len(), 1);
        assert_eq!(grid.query_point(-1100.0, -760.0), vec![b]);

        // Clear empties both bounds and cells.
        grid.clear();
        assert!(grid.is_empty());
        assert_eq!(grid.len(), 0);
        assert!(grid.cells.is_empty());
    }

    #[test]
    fn non_finite_inputs_are_safely_ignored() {
        let mut grid = SpatialGrid::default();
        let id = MindMapNodeId::new();

        grid.upsert(id, f32::NAN, 0.0, 100.0, 50.0);
        grid.upsert(id, 0.0, f32::INFINITY, 100.0, 50.0);
        grid.upsert(id, 0.0, 0.0, f32::NEG_INFINITY, 50.0);
        grid.upsert(id, f32::MAX, 0.0, f32::MAX, 50.0);
        assert!(grid.is_empty());

        grid.upsert(id, 10.0, 20.0, 100.0, 50.0);
        assert_eq!(grid.len(), 1);

        assert!(grid.query_rect(f32::NAN, 0.0, 200.0, 200.0).is_empty());
        assert!(grid.query_rect(0.0, 0.0, f32::INFINITY, 200.0).is_empty());
        assert!(grid.query_point(f32::NAN, 30.0).is_empty());
        assert!(grid.query_point(30.0, f32::NEG_INFINITY).is_empty());
    }
}
