//! Byte-budgeted LRU tile cache enforcing a hard memory quota on rendered RGBA page bitmaps.

use std::sync::{Arc, Mutex};

use gloss_core::DocumentId;
use lru::LruCache;

/// Default hard memory ceiling for cached rendered PDF tiles (24 MB).
pub const DEFAULT_TILE_CACHE_MAX_BYTES: usize = 24 * 1024 * 1024;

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

/// Byte-quota-bounded LRU cache of rendered PDF page bitmaps.
pub struct TileCache {
    lru: LruCache<TileKey, RenderedTile>,
    current_bytes: usize,
    max_bytes: usize,
}

impl std::fmt::Debug for TileCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TileCache")
            .field("len", &self.lru.len())
            .field("current_bytes", &self.current_bytes)
            .field("max_bytes", &self.max_bytes)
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
        }
    }

    /// Creates an empty tile cache configured with [`DEFAULT_TILE_CACHE_MAX_BYTES`].
    #[must_use]
    pub fn with_default_limit() -> Self {
        Self::default()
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

    /// Inserts a rendered tile, evicting oldest entries until `current_bytes <= max_bytes`.
    ///
    /// If `tile.byte_len() > self.max_bytes`, the tile is not inserted (though any existing
    /// entry for `key` is removed) so `current_bytes <= max_bytes` always holds.
    /// Returns `true` if the tile was stored in the cache.
    pub fn insert(&mut self, key: TileKey, tile: RenderedTile) -> bool {
        if let Some(previous) = self.lru.pop(&key) {
            self.current_bytes = self.current_bytes.saturating_sub(previous.byte_len());
        }

        let tile_bytes = tile.byte_len();
        if tile_bytes > self.max_bytes {
            return false;
        }

        while self.current_bytes.saturating_add(tile_bytes) > self.max_bytes {
            if let Some((_, evicted)) = self.lru.pop_lru() {
                self.current_bytes = self.current_bytes.saturating_sub(evicted.byte_len());
            } else {
                break;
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
    }

    /// Alias for [`Self::invalidate_doc`] that immediately evicts all cached tiles for `doc_id`.
    pub fn evict_document(&mut self, doc_id: DocumentId) {
        self.invalidate_doc(doc_id);
    }

    /// Enforces a 3-page sliding window around `center_page` for `doc_id`, evicting any cached
    /// tiles belonging to `doc_id` whose `page_idx` lies outside
    /// `[center_page.saturating_sub(1), center_page.saturating_add(1)]`.
    pub fn retain_page_window(&mut self, doc_id: DocumentId, center_page: u32) {
        let half_window = DEFAULT_SLIDING_WINDOW_PAGES / 2;
        let min_page = center_page.saturating_sub(half_window);
        let max_page = center_page.saturating_add(half_window);
        let mut freed = 0usize;
        self.lru.retain(|key, tile| {
            if key.doc_id == doc_id && (key.page_idx < min_page || key.page_idx > max_page) {
                freed = freed.saturating_add(tile.byte_len());
                false
            } else {
                true
            }
        });
        self.current_bytes = self.current_bytes.saturating_sub(freed);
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
    }

    /// Clears all entries from the cache.
    pub fn clear(&mut self) {
        self.lru.clear();
        self.current_bytes = 0;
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
    fn tile_cache_enforces_24mb_budget_and_3_page_sliding_window() {
        assert_eq!(DEFAULT_TILE_CACHE_MAX_BYTES, 24 * 1024 * 1024);
        assert_eq!(DEFAULT_SLIDING_WINDOW_PAGES, 3);

        let mut cache = TileCache::with_default_limit();
        assert_eq!(cache.max_bytes(), 24 * 1024 * 1024);

        let doc_a = DocumentId::new();
        let doc_b = DocumentId::new();

        // Insert 7 pages of 4 MB each (= 28 MB > 24 MB): LRU budget must cap at <= 24 MB.
        let tile_4mb = 4 * 1024 * 1024;
        for page_idx in 0..7u32 {
            let key = TileKey {
                doc_id: doc_a,
                page_idx,
                zoom_thousandths: 1000,
            };
            assert!(cache.insert(key, make_tile(tile_4mb, page_idx as u8)));
            assert!(
                cache.current_bytes() <= DEFAULT_TILE_CACHE_MAX_BYTES,
                "cache bytes {} exceeded 24MB hard limit",
                cache.current_bytes()
            );
        }
        assert_eq!(cache.current_bytes(), 24 * 1024 * 1024);
        assert_eq!(cache.len(), 6);
        assert!(cache
            .get(&TileKey {
                doc_id: doc_a,
                page_idx: 0,
                zoom_thousandths: 1000
            })
            .is_none());

        // Enforce 3-page sliding window centered on page 4 -> retains only pages [3, 4, 5].
        cache.retain_page_window(doc_a, 4);
        assert_eq!(cache.len(), 3);
        assert_eq!(cache.current_bytes(), 3 * tile_4mb);
        for page_idx in 0..7u32 {
            let key = TileKey {
                doc_id: doc_a,
                page_idx,
                zoom_thousandths: 1000,
            };
            if (3..=5).contains(&page_idx) {
                assert!(
                    cache.get(&key).is_some(),
                    "page {page_idx} must remain in window [3..=5]"
                );
            } else {
                assert!(
                    cache.get(&key).is_none(),
                    "page {page_idx} must be evicted outside window [3..=5]"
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
}
