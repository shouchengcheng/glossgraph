package com.glossgraph.android.ui.mindmap

import android.graphics.Bitmap
import android.util.LruCache
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap

/**
 * Bounded in-memory texture cache for MindMap region cards.
 * Supports:
 * - Immediate optimistic texture replacement on `PointerUp` without waiting for PNG encode/disk I/O.
 * - Deterministic eviction when a card is permanently deleted or rolled back on write failure.
 */
class RegionBitmapTextureCache(
    maxMemoryBytes: Int = 48 * 1024 * 1024
) {
    private val cache = object : LruCache<String, ImageBitmap>(maxMemoryBytes) {
        override fun sizeOf(key: String, value: ImageBitmap): Int =
            (value.width * value.height * 4).coerceAtLeast(1)
    }

    fun get(blobHash: String): ImageBitmap? =
        if (blobHash.isBlank()) null else cache.get(blobHash)

    fun putBitmap(blobHash: String, bitmap: Bitmap): ImageBitmap {
        val imageBitmap = bitmap.asImageBitmap()
        if (blobHash.isNotBlank()) {
            cache.put(blobHash, imageBitmap)
        }
        return imageBitmap
    }

    fun putImageBitmap(blobHash: String, imageBitmap: ImageBitmap) {
        if (blobHash.isNotBlank()) {
            cache.put(blobHash, imageBitmap)
        }
    }

    fun evict(blobHash: String) {
        if (blobHash.isNotBlank()) {
            cache.remove(blobHash)
        }
    }

    fun evictAll() {
        cache.evictAll()
    }
}
