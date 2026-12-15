//! Byte-budgeted LRU tile cache enforcing a hard memory quota on rendered RGBA page bitmaps.

use std::sync::{Arc, Mutex};

use gloss_core::DocumentId;
use lru::LruCache;

/// Default hard memory ceiling for cached rendered PDF tiles (48 MB).
pub const DEFAULT_TILE_CACHE_MAX_BYTES: usize = 48 * 1024 * 1024;

/// Default sliding window size (current page ± 1 = 3 pages) retained per active document.
pub const DEFAULT_SLIDING_WINDOW_PAGES: u32 = 3;

/// Default maximum number of reusable RGBA scratch buffers held by [`ScratchPool`].
pub const DEFAULT_SCRATCH_POOL_CAPACITY: usize = 4;

const MAX_POOLED_BUFFER_BYTES: usize = 16 * 1024 * 1024;

/// Cache lookup key identifying a rendered page tile at a specific quantized zoom level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TileKey {
    pub doc_id: DocumentId,
    pub page_idx: u32,
    pub zoom_thousandths: u32,
}

/// Cached RGBA bitmap payload stored inside [`TileCache`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedTile {
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<[u8]>,
}

impl RenderedTile {
    /// Returns the heap byte size occupied by this tile's RGBA buffer.
    #[must_use]
    pub fn byte_len(&self) -> usize {
        self.rgba.len()
    }
}

fn is_range_pinned(
    pinned_range: Option<(DocumentId, u32, u32)>,
    doc_id: DocumentId,
    page_idx: u32,
) -> bool {
    matches!(
        pinned_range,
        Some((pinned_doc, min_page, max_page))
            if pinned_doc == doc_id && page_idx >= min_page && page_idx <= max_page
    )
}

/// Byte-quota-bounded LRU cache of rendered PDF page bitmaps with visible-page pin protection.
pub struct TileCache {
    lru: LruCache<TileKey, RenderedTile>,
    current_bytes: usize,
    max_bytes: usize,
    pinned_range: Option<(DocumentId, u32, u32)>,
}

impl std::fmt::Debug for TileCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TileCache")
            .field("len", &self.lru.len())
            .field("current_bytes", &self.current_bytes)
            .field("max_bytes", &self.max_bytes)
            .field("pinned_range", &self.pinned_range)
            .finish()
    }
}

impl Default for TileCache {
    fn default() -> Self {
        Self::new(DEFAULT_TILE_CACHE_MAX_BYTES)
    }
}

impl TileCache {
    /// Creates an empty tile cache with the given hard byte ceiling.
    #[must_use]
    pub fn new(max_bytes: usize) -> Self {
        Self {
            lru: LruCache::unbounded(),
            current_bytes: 0,
            max_bytes,
            pinned_range: None,
        }
    }

    /// Creates an empty tile cache configured with [`DEFAULT_TILE_CACHE_MAX_BYTES`].
    #[must_use]
    pub fn with_default_limit() -> Self {
        Self::default()
    }

    /// Pins the currently visible page range `[visible_min, visible_max]` for `doc_id`
    /// so LRU eviction and window retention never evict visible pages.
    pub fn set_pinned_pages(&mut self, doc_id: DocumentId, visible_min: u32, visible_max: u32) {
        self.pinned_range = Some((
            doc_id,
            visible_min.min(visible_max),
            visible_min.max(visible_max),
        ));
    }

    /// Clears any active visible-page pin range.
    pub fn clear_pinned_pages(&mut self) {
        self.pinned_range = None;
    }

    /// Returns `true` if `(doc_id, page_idx)` is currently pinned against eviction.
    #[must_use]
    pub fn is_page_pinned(&self, doc_id: DocumentId, page_idx: u32) -> bool {
        is_range_pinned(self.pinned_range, doc_id, page_idx)
    }

    /// Retrieves a cached tile and promotes it to the most-recently-used position.
    pub fn get(&mut self, key: &TileKey) -> Option<RenderedTile> {
        self.lru.get(key).cloned()
    }

    /// Retrieves the highest-resolution cached tile for `(doc_id, page_idx)` (largest
    /// `zoom_thousandths`), promoting it to the most-recently-used position while sharing
    /// the underlying `Arc<[u8]>` buffer zero-copy.
    pub fn get_latest_for_page(
        &mut self,
        doc_id: DocumentId,
        page_idx: u32,
    ) -> Option<RenderedTile> {
        let best_key = self
            .lru
            .iter()
            .filter_map(|(k, _)| {
                if k.doc_id == doc_id && k.page_idx == page_idx {
                    Some(*k)
                } else {
                    None
                }
            })
            .max_by_key(|k| k.zoom_thousandths)?;
        self.lru.get(&best_key).cloned()
    }

    /// Inserts a rendered tile, evicting oldest non-pinned entries until `current_bytes <= max_bytes`.
    ///
    /// Pinned visible pages are never evicted by LRU or prefetch insertions; if a pinned visible
    /// page itself exceeds `max_bytes` (or only pinned pages remain), it is still inserted so
    /// high-DPI visible pages never self-evict. Unpinned tiles that exceed `max_bytes` or cannot
    /// fit without evicting pinned pages are rejected (`false`).
    pub fn insert(&mut self, key: TileKey, tile: RenderedTile) -> bool {
        if let Some(previous) = self.lru.pop(&key) {
            self.current_bytes = self.current_bytes.saturating_sub(previous.byte_len());
        }

        let tile_bytes = tile.byte_len();
        let key_is_pinned = self.is_page_pinned(key.doc_id, key.page_idx);
        if !key_is_pinned && tile_bytes > self.max_bytes {
            return false;
        }

        while self.current_bytes.saturating_add(tile_bytes) > self.max_bytes {
            let victim_key = self
                .lru
                .iter()
                .rev()
                .find(|(k, _)| !self.is_page_pinned(k.doc_id, k.page_idx))
                .map(|(k, _)| *k);

            if let Some(vk) = victim_key {
                if let Some(evicted) = self.lru.pop(&vk) {
                    self.current_bytes = self.current_bytes.saturating_sub(evicted.byte_len());
                }
            } else if key_is_pinned {
                break;
            } else {
                return false;
            }
        }

        self.lru.put(key, tile);
        self.current_bytes += tile_bytes;
        true
    }

    /// Evicts all cached tiles belonging to `doc_id` and updates byte accounting.
    pub fn invalidate_doc(&mut self, doc_id: DocumentId) {
        let mut freed = 0usize;
        self.lru.retain(|key, tile| {
            if key.doc_id == doc_id {
                freed = freed.saturating_add(tile.byte_len());
                false
            } else {
                true
            }
        });
        self.current_bytes = self.current_bytes.saturating_sub(freed);
        if matches!(self.pinned_range, Some((pinned_doc, _, _)) if pinned_doc == doc_id) {
            self.clear_pinned_pages();
        }
    }

    /// Alias for [`Self::invalidate_doc`] that immediately evicts all cached tiles for `doc_id`.
    pub fn evict_document(&mut self, doc_id: DocumentId) {
        self.invalidate_doc(doc_id);
    }

    /// Retains cached tiles for `doc_id` within `[min_page, max_page]` as well as any pinned
    /// visible pages, evicting all other tiles belonging to `doc_id`.
    pub fn retain_page_range(&mut self, doc_id: DocumentId, min_page: u32, max_page: u32) {
        let min_p = min_page.min(max_page);
        let max_p = min_page.max(max_page);
        let pinned_range = self.pinned_range;
        let mut freed = 0usize;
        self.lru.retain(|key, tile| {
            let outside_range = key.page_idx < min_p || key.page_idx > max_p;
            let pinned = is_range_pinned(pinned_range, key.doc_id, key.page_idx);
            if key.doc_id == doc_id && outside_range && !pinned {
                freed = freed.saturating_add(tile.byte_len());
                false
            } else {
                true
            }
        });
        self.current_bytes = self.current_bytes.saturating_sub(freed);
    }

    /// Enforces a 3-page sliding window around `center_page` for `doc_id`, evicting any cached
    /// non-pinned tiles belonging to `doc_id` whose `page_idx` lies outside
    /// `[center_page.saturating_sub(1), center_page.saturating_add(1)]`.
    pub fn retain_page_window(&mut self, doc_id: DocumentId, center_page: u32) {
        let half_window = DEFAULT_SLIDING_WINDOW_PAGES / 2;
        self.retain_page_range(
            doc_id,
            center_page.saturating_sub(half_window),
            center_page.saturating_add(half_window),
        );
    }

    /// Evicts all cached tiles belonging to documents other than `active_doc_id`.
    pub fn evict_other_documents(&mut self, active_doc_id: DocumentId) {
        let mut freed = 0usize;
        self.lru.retain(|key, tile| {
            if key.doc_id != active_doc_id {
                freed = freed.saturating_add(tile.byte_len());
                false
            } else {
                true
            }
        });
        self.current_bytes = self.current_bytes.saturating_sub(freed);
        if matches!(self.pinned_range, Some((pinned_doc, _, _)) if pinned_doc != active_doc_id) {
            self.clear_pinned_pages();
        }
    }

    /// Clears all entries from the cache.
    pub fn clear(&mut self) {
        self.lru.clear();
        self.current_bytes = 0;
        self.clear_pinned_pages();
    }

    /// Returns the total byte size of all cached RGBA buffers currently retained.
    #[must_use]
    pub fn current_bytes(&self) -> usize {
        self.current_bytes
    }

    /// Returns the hard byte ceiling configured for this cache.
    #[must_use]
    pub fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    /// Returns the number of cached tiles currently stored.
    #[must_use]
    pub fn len(&self) -> usize {
        self.lru.len()
    }

    /// Returns `true` if the cache contains no tiles.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.lru.is_empty()
    }
}

/// Lightweight reusable pool of temporary RGBA `Vec<u8>` buffers to reduce allocator churn
/// and heap fragmentation during rapid page rasterization and cropping.
#[derive(Debug)]
pub struct ScratchPool {
    buffers: Mutex<Vec<Vec<u8>>>,
    max_buffers: usize,
}

impl Default for ScratchPool {
    fn default() -> Self {
        Self::new(DEFAULT_SCRATCH_POOL_CAPACITY)
    }
}

impl ScratchPool {
    /// Creates a new scratch pool retaining at most `max_buffers` cleared `Vec<u8>` buffers.
    #[must_use]
    pub fn new(max_buffers: usize) -> Self {
        Self {
            buffers: Mutex::new(Vec::with_capacity(max_buffers)),
            max_buffers,
        }
    }

    /// Checks out a cleared `Vec<u8>` with at least `min_capacity` bytes reserved.
    #[must_use]
    pub fn checkout(&self, min_capacity: usize) -> Vec<u8> {
        let mut guard = self.buffers.lock().unwrap_or_else(|e| e.into_inner());
        let chosen = guard
            .iter()
            .enumerate()
            .filter(|(_, b)| b.capacity() >= min_capacity)
            .min_by_key(|(_, b)| b.capacity())
            .map(|(idx, _)| idx)
            .or_else(|| {
                guard
                    .iter()
                    .enumerate()
                    .max_by_key(|(_, b)| b.capacity())
                    .map(|(idx, _)| idx)
            });

        if let Some(idx) = chosen {
            let mut buf = guard.swap_remove(idx);
            buf.clear();
            if buf.capacity() < min_capacity {
                buf.reserve(min_capacity - buf.capacity());
            }
            buf
        } else {
            Vec::with_capacity(min_capacity)
        }
    }

    /// Returns a buffer to the pool for reuse if the pool is below capacity and the buffer is
    /// within the safety size bound (`<= 16 MB`).
    pub fn checkin(&self, mut buf: Vec<u8>) {
        buf.clear();
        if buf.capacity() == 0 || buf.capacity() > MAX_POOLED_BUFFER_BYTES || self.max_buffers == 0
        {
            return;
        }
        let mut guard = self.buffers.lock().unwrap_or_else(|e| e.into_inner());
        if guard.len() < self.max_buffers {
            guard.push(buf);
        }
    }

    /// Returns the number of buffers currently pooled and ready for reuse.
    #[must_use]
    pub fn len(&self) -> usize {
        self.buffers.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    /// Returns `true` if no buffers are currently pooled.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_tile(bytes: usize, val: u8) -> RenderedTile {
        RenderedTile {
            width: 1,
            height: (bytes / 4).max(1) as u32,
            rgba: Arc::from(vec![val; bytes]),
        }
    }

    #[test]
    fn tile_cache_enforces_byte_quota_and_lru_order() {
        let doc1 = DocumentId::new();
        let doc2 = DocumentId::new();
        let mut cache = TileCache::new(250);

        let k1 = TileKey {
            doc_id: doc1,
            page_idx: 0,
            zoom_thousandths: 1000,
        };
        let k2 = TileKey {
            doc_id: doc1,
            page_idx: 1,
            zoom_thousandths: 1000,
        };
        let k3 = TileKey {
            doc_id: doc2,
            page_idx: 0,
            zoom_thousandths: 1000,
        };

        assert!(cache.insert(k1, make_tile(100, 1)));
        assert!(cache.insert(k2, make_tile(100, 2)));
        assert_eq!(cache.current_bytes(), 200);
        assert!(cache.current_bytes() <= cache.max_bytes());

        // Access k1 so k2 becomes the least-recently-used item
        assert!(cache.get(&k1).is_some());

        // Inserting 100B k3 must evict k2 (total would be 300 > 250) and keep k1 and k3
        assert!(cache.insert(k3, make_tile(100, 3)));
        assert_eq!(cache.current_bytes(), 200);
        assert!(cache.current_bytes() <= cache.max_bytes());
        assert!(cache.get(&k2).is_none());
        assert!(cache.get(&k1).is_some());
        assert!(cache.get(&k3).is_some());

        // Oversized single tile is rejected without breaking quota invariant
        let k_huge = TileKey {
            doc_id: doc2,
            page_idx: 9,
            zoom_thousandths: 2000,
        };
        assert!(!cache.insert(k_huge, make_tile(300, 9)));
        assert!(cache.current_bytes() <= cache.max_bytes());
        assert_eq!(cache.len(), 2);

        // Invalidate doc1 drops k1, retains k3
        cache.invalidate_doc(doc1);
        assert_eq!(cache.current_bytes(), 100);
        assert_eq!(cache.len(), 1);
        assert!(cache.get(&k1).is_none());
        assert!(cache.get(&k3).is_some());

        cache.clear();
        assert!(cache.is_empty());
        assert_eq!(cache.current_bytes(), 0);
    }

    #[test]
    fn tile_cache_updating_existing_key_tracks_bytes_accurately() {
        let mut cache = TileCache::new(200);
        let key = TileKey {
            doc_id: DocumentId::new(),
            page_idx: 0,
            zoom_thousandths: 1000,
        };
        assert!(cache.insert(key, make_tile(80, 1)));
        assert_eq!(cache.current_bytes(), 80);

        assert!(cache.insert(key, make_tile(120, 2)));
        assert_eq!(cache.current_bytes(), 120);
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.get(&key).unwrap().rgba[0], 2);
    }

    #[test]
    fn tile_cache_get_latest_for_page_prefers_highest_zoom_and_avoids_rerender() {
        let doc_a = DocumentId::new();
        let doc_b = DocumentId::new();
        // Capacity holds 2 tiles of 100 bytes each (total 200 bytes)
        let mut cache = TileCache::new(300);

        let k_low = TileKey {
            doc_id: doc_a,
            page_idx: 2,
            zoom_thousandths: 1000,
        };
        let k_high = TileKey {
            doc_id: doc_a,
            page_idx: 2,
            zoom_thousandths: 1640,
        };
        let k_other_page = TileKey {
            doc_id: doc_a,
            page_idx: 3,
            zoom_thousandths: 2000,
        };
        let k_other_doc = TileKey {
            doc_id: doc_b,
            page_idx: 2,
            zoom_thousandths: 3000,
        };

        let low_tile = make_tile(100, 10);
        let high_tile = make_tile(100, 42);
        let high_ptr = high_tile.rgba.as_ptr();

        // Insert high first (older in LRU), then low, then another page.
        assert!(cache.insert(k_high, high_tile));
        assert!(cache.insert(k_low, low_tile));
        assert!(cache.insert(k_other_page, make_tile(100, 77)));

        // Non-matching doc returns None.
        assert!(cache.get_latest_for_page(doc_b, 2).is_none());

        // Must return highest-zoom tile for (doc_a, page 2) with zero-copy Arc sharing.
        let latest = cache.get_latest_for_page(doc_a, 2).unwrap();
        assert_eq!(latest.rgba[0], 42);
        assert_eq!(latest.rgba.as_ptr(), high_ptr);

        // Because k_high was promoted to MRU, inserting a 100B tile must evict k_low (LRU),
        // keeping k_high and k_other_page in the cache.
        assert!(cache.insert(k_other_doc, make_tile(100, 99)));
        assert!(cache.get(&k_low).is_none());
        assert!(cache.get(&k_high).is_some());
        assert!(cache.get(&k_other_page).is_some());
        assert!(cache.get(&k_other_doc).is_some());
    }

    #[test]
    fn tile_cache_enforces_48mb_budget_and_page_range_window() {
        assert_eq!(DEFAULT_TILE_CACHE_MAX_BYTES, 48 * 1024 * 1024);
        assert_eq!(DEFAULT_SLIDING_WINDOW_PAGES, 3);

        let mut cache = TileCache::with_default_limit();
        assert_eq!(cache.max_bytes(), 48 * 1024 * 1024);

        let doc_a = DocumentId::new();
        let doc_b = DocumentId::new();

        // Insert 13 pages of 4 MB each (= 52 MB > 48 MB): LRU budget must cap at <= 48 MB.
        let tile_4mb = 4 * 1024 * 1024;
        for page_idx in 0..13u32 {
            let key = TileKey {
                doc_id: doc_a,
                page_idx,
                zoom_thousandths: 1000,
            };
            assert!(cache.insert(key, make_tile(tile_4mb, page_idx as u8)));
            assert!(
                cache.current_bytes() <= DEFAULT_TILE_CACHE_MAX_BYTES,
                "cache bytes {} exceeded 48MB hard limit",
                cache.current_bytes()
            );
        }
        assert_eq!(cache.current_bytes(), 48 * 1024 * 1024);
        assert_eq!(cache.len(), 12);
        assert!(cache
            .get(&TileKey {
                doc_id: doc_a,
                page_idx: 0,
                zoom_thousandths: 1000
            })
            .is_none());

        // retain_page_range keeps [6, 11] (6 pages = 24 MB).
        cache.retain_page_range(doc_a, 6, 11);
        assert_eq!(cache.len(), 6);
        assert_eq!(cache.current_bytes(), 6 * tile_4mb);

        // Enforce 3-page sliding window centered on page 8 -> retains only pages [7, 8, 9].
        cache.retain_page_window(doc_a, 8);
        assert_eq!(cache.len(), 3);
        assert_eq!(cache.current_bytes(), 3 * tile_4mb);
        for page_idx in 0..13u32 {
            let key = TileKey {
                doc_id: doc_a,
                page_idx,
                zoom_thousandths: 1000,
            };
            if (7..=9).contains(&page_idx) {
                assert!(
                    cache.get(&key).is_some(),
                    "page {page_idx} must remain in window [7..=9]"
                );
            } else {
                assert!(
                    cache.get(&key).is_none(),
                    "page {page_idx} must be evicted outside window [7..=9]"
                );
            }
        }

        // Insert a tile for doc_b, then evict_other_documents(doc_b) drops doc_a tiles.
        let key_b = TileKey {
            doc_id: doc_b,
            page_idx: 0,
            zoom_thousandths: 1000,
        };
        assert!(cache.insert(key_b, make_tile(1024, 7)));
        cache.evict_other_documents(doc_b);
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.current_bytes(), 1024);
        assert!(cache.get(&key_b).is_some());

        // ScratchPool reuses buffers up to cap 4.
        let pool = ScratchPool::default();
        assert!(pool.is_empty());
        for _ in 0..6 {
            let buf = Vec::with_capacity(4096);
            pool.checkin(buf);
        }
        assert_eq!(pool.len(), DEFAULT_SCRATCH_POOL_CAPACITY);
        let reused = pool.checkout(2048);
        assert!(reused.capacity() >= 4096);
        assert!(reused.is_empty());
        assert_eq!(pool.len(), DEFAULT_SCRATCH_POOL_CAPACITY - 1);
    }

    #[test]
    fn tile_cache_pins_visible_pages_against_lru_self_eviction_and_prefetch_overflow() {
        let doc = DocumentId::new();
        let other_doc = DocumentId::new();
        let mut cache = TileCache::new(1000);

        // Pin visible page 7 (normalized order works even when passed reversed).
        cache.set_pinned_pages(doc, 7, 7);
        assert!(cache.is_page_pinned(doc, 7));
        assert!(!cache.is_page_pinned(doc, 8));
        assert!(!cache.is_page_pinned(other_doc, 7));

        let k7 = TileKey {
            doc_id: doc,
            page_idx: 7,
            zoom_thousandths: 1000,
        };
        let k8 = TileKey {
            doc_id: doc,
            page_idx: 8,
            zoom_thousandths: 1000,
        };
        let k9 = TileKey {
            doc_id: doc,
            page_idx: 9,
            zoom_thousandths: 1000,
        };
        let k10 = TileKey {
            doc_id: doc,
            page_idx: 10,
            zoom_thousandths: 1000,
        };
        let k11 = TileKey {
            doc_id: doc,
            page_idx: 11,
            zoom_thousandths: 500,
        };

        // Insert pinned page 7 first (400B), then prefetch pages 8 (300B) and 9 (300B).
        // Page 7 is now the oldest (LRU) entry in the cache.
        assert!(cache.insert(k7, make_tile(400, 7)));
        assert!(cache.insert(k8, make_tile(300, 8)));
        assert!(cache.insert(k9, make_tile(300, 9)));
        assert_eq!(cache.current_bytes(), 1000);

        // Inserting prefetch page 10 (300B) exceeds 1000B: LRU must skip pinned page 7 and evict page 8.
        assert!(cache.insert(k10, make_tile(300, 10)));
        assert_eq!(cache.current_bytes(), 1000);
        assert!(
            cache.get(&k7).is_some(),
            "pinned page 7 must not be evicted"
        );
        assert!(
            cache.get(&k8).is_none(),
            "oldest non-pinned page 8 must be evicted"
        );
        assert!(cache.get(&k9).is_some());
        assert!(cache.get(&k10).is_some());

        // Large unpinned prefetch tile (800B) evicts non-pinned 9 and 10, then refuses to evict pinned 7.
        assert!(!cache.insert(k11, make_tile(800, 11)));
        assert_eq!(cache.current_bytes(), 400);
        assert!(cache.get(&k7).is_some());
        assert!(cache.get(&k11).is_none());

        // Pin [6, 7] and insert a high-DPI pinned visible page 6 that exceeds remaining/total budget:
        // pinned pages never self-evict or fail insertion.
        cache.set_pinned_pages(doc, 7, 6);
        assert!(cache.is_page_pinned(doc, 6));
        assert!(cache.is_page_pinned(doc, 7));

        let k6 = TileKey {
            doc_id: doc,
            page_idx: 6,
            zoom_thousandths: 2000,
        };
        assert!(cache.insert(k6, make_tile(700, 6)));
        assert_eq!(cache.current_bytes(), 1100);
        assert!(cache.get(&k6).is_some());
        assert!(cache.get(&k7).is_some());

        // Even an oversized pinned visible tile (> max_bytes) inserts cleanly without evicting pinned page 7.
        let k6_hi = TileKey {
            doc_id: doc,
            page_idx: 6,
            zoom_thousandths: 4000,
        };
        assert!(cache.insert(k6_hi, make_tile(1500, 66)));
        assert!(cache.get(&k6_hi).is_some());
        assert!(cache.get(&k7).is_some());

        // retain_page_range preserves pinned pages even outside [min_page, max_page],
        // keeps tiles inside [min_page, max_page], and evicts unpinned out-of-range tiles.
        let mut range_cache = TileCache::new(5000);
        range_cache.set_pinned_pages(doc, 7, 7);
        let r5 = TileKey {
            doc_id: doc,
            page_idx: 5,
            zoom_thousandths: 1000,
        };
        let r7 = TileKey {
            doc_id: doc,
            page_idx: 7,
            zoom_thousandths: 1000,
        };
        let r9 = TileKey {
            doc_id: doc,
            page_idx: 9,
            zoom_thousandths: 1000,
        };
        let r12 = TileKey {
            doc_id: doc,
            page_idx: 12,
            zoom_thousandths: 1000,
        };
        assert!(range_cache.insert(r5, make_tile(100, 5)));
        assert!(range_cache.insert(r7, make_tile(100, 7)));
        assert!(range_cache.insert(r9, make_tile(100, 9)));
        assert!(range_cache.insert(r12, make_tile(100, 12)));

        range_cache.retain_page_range(doc, 9, 11);
        assert!(range_cache.get(&r5).is_none());
        assert!(
            range_cache.get(&r7).is_some(),
            "pinned page 7 must survive retain_page_range([9, 11])"
        );
        assert!(range_cache.get(&r9).is_some());
        assert!(range_cache.get(&r12).is_none());
        assert_eq!(range_cache.current_bytes(), 200);

        // invalidate_doc / evict_other_documents / clear all reset pinned_range for evicted docs.
        range_cache.invalidate_doc(doc);
        assert!(!range_cache.is_page_pinned(doc, 7));

        range_cache.set_pinned_pages(doc, 7, 7);
        assert!(range_cache.is_page_pinned(doc, 7));
        range_cache.evict_other_documents(other_doc);
        assert!(!range_cache.is_page_pinned(doc, 7));

        range_cache.set_pinned_pages(other_doc, 1, 2);
        range_cache.clear();
        assert!(!range_cache.is_page_pinned(other_doc, 1));
    }
}
