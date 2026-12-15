package com.glossgraph.android.ui.mindmap

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.util.Log
import android.util.LruCache
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import java.io.File
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

/**
 * Pure JVM deterministic policy for MindMap region-card texture memory reduction (~10x):
 * - Enforces `inSampleSize` downsampling capped at `maxWidthPx = 480` + `RGB_565` (2 B/px).
 * - Enforces viewport-driven residency: cards outside `viewport + 0.5 screen` are evicted.
 */
object RegionTextureDecodePolicy {
    const val MAX_CARD_TEXTURE_WIDTH_PX: Int = 480
    const val TEXTURE_CACHE_MAX_BYTES: Int = 12 * 1024 * 1024 // 12 MB hard cap for RGB_565 card textures
    const val RESIDENCY_SCREEN_MARGIN_FACTOR: Float = 0.5f

    /**
     * Computes the largest power-of-two `inSampleSize` keeping decoded width >= `maxWidthPx`
     * (or exact fit when `srcWidth <= maxWidthPx`).
     */
    fun calculateInSampleSize(
        srcWidth: Int,
        srcHeight: Int,
        maxWidthPx: Int = MAX_CARD_TEXTURE_WIDTH_PX
    ): Int {
        if (srcWidth <= 0 || srcHeight <= 0 || maxWidthPx <= 0) return 1
        var sampleSize = 1
        while ((srcWidth / (sampleSize * 2)) >= maxWidthPx) {
            sampleSize *= 2
        }
        return sampleSize.coerceAtLeast(1)
    }

    /**
     * Computes target `(widthPx, heightPx)` strictly bounded by [maxWidthPx] while preserving
     * exact aspect ratio.
     */
    fun computeBoundedTargetSize(
        srcWidth: Int,
        srcHeight: Int,
        maxWidthPx: Int = MAX_CARD_TEXTURE_WIDTH_PX
    ): Pair<Int, Int> {
        val safeW = srcWidth.coerceAtLeast(1)
        val safeH = srcHeight.coerceAtLeast(1)
        if (safeW <= maxWidthPx) return safeW to safeH
        val scale = maxWidthPx.toFloat() / safeW.toFloat()
        return maxWidthPx to (safeH * scale).roundToInt().coerceAtLeast(1)
    }

    /**
     * Computes the world-space residency rectangle expanded by `screenMarginFactor` (default 0.5 screen)
     * around the visible camera viewport. Cards outside this rect release their decoded textures.
     */
    fun computeResidencyWorldRect(
        camera: CameraTransform,
        viewportWidthPx: Float,
        viewportHeightPx: Float,
        screenMarginFactor: Float = RESIDENCY_SCREEN_MARGIN_FACTOR
    ): WorldRect {
        val safeW = viewportWidthPx.coerceAtLeast(1f)
        val safeH = viewportHeightPx.coerceAtLeast(1f)
        val marginX = safeW * screenMarginFactor.coerceAtLeast(0f)
        val marginY = safeH * screenMarginFactor.coerceAtLeast(0f)
        val (left, top) = MindMapCameraMath.screenToWorld(-marginX, -marginY, camera)
        val (right, bottom) = MindMapCameraMath.screenToWorld(safeW + marginX, safeH + marginY, camera)
        return WorldRect(
            left = min(left, right),
            top = min(top, bottom),
            right = max(left, right),
            bottom = max(top, bottom)
        )
    }

    fun estimateRgb565Bytes(widthPx: Int, heightPx: Int): Int =
        (widthPx.coerceAtLeast(1).toLong() * heightPx.coerceAtLeast(1).toLong() * 2L)
            .coerceIn(1L, Int.MAX_VALUE.toLong())
            .toInt()
}

/**
 * Bounded in-memory texture cache (12 MB `RGB_565`) for MindMap region cards.
 *
 * Capabilities:
 * - Immediate optimistic texture replacement on `PointerUp` without waiting for PNG encode/disk I/O.
 * - Mandatory `inSampleSize` downsampling (`<= 480px`) + `Bitmap.Config.RGB_565` disk decoding.
 * - Viewport-based texture residency eviction (`retainOnly(visibleHashes)` drops cards > 0.5 screen away).
 * - Deterministic eviction on card deletion, rollback, or Android `onTrimMemory`.
 */
class RegionBitmapTextureCache(
    maxMemoryBytes: Int = RegionTextureDecodePolicy.TEXTURE_CACHE_MAX_BYTES
) {
    private data class CachedTexture(
        val imageBitmap: ImageBitmap,
        val byteCount: Int
    )

    private val cache = object : LruCache<String, CachedTexture>(maxMemoryBytes) {
        override fun sizeOf(key: String, value: CachedTexture): Int = value.byteCount.coerceAtLeast(1)
    }

    fun currentBytes(): Int = cache.size()

    fun cachedCount(): Int = cache.snapshot().size

    fun get(blobHash: String): ImageBitmap? =
        if (blobHash.isBlank()) null else cache.get(blobHash)?.imageBitmap

    fun putBitmap(blobHash: String, bitmap: Bitmap): ImageBitmap {
        val normalized = ensureCompactCardBitmap(bitmap, RegionTextureDecodePolicy.MAX_CARD_TEXTURE_WIDTH_PX)
        val imageBitmap = normalized.asImageBitmap()
        if (blobHash.isNotBlank()) {
            cache.put(
                blobHash,
                CachedTexture(
                    imageBitmap = imageBitmap,
                    byteCount = normalized.allocationByteCount.coerceAtLeast(
                        RegionTextureDecodePolicy.estimateRgb565Bytes(normalized.width, normalized.height)
                    )
                )
            )
        }
        return imageBitmap
    }

    fun putImageBitmap(blobHash: String, imageBitmap: ImageBitmap, bytesPerPixel: Int = 2) {
        if (blobHash.isNotBlank()) {
            val bytes = (imageBitmap.width.toLong() * imageBitmap.height.toLong() * bytesPerPixel.coerceIn(2, 4))
                .coerceIn(1L, Int.MAX_VALUE.toLong())
                .toInt()
            cache.put(blobHash, CachedTexture(imageBitmap = imageBitmap, byteCount = bytes))
        }
    }

    /**
     * Decodes a disk screenshot PNG with mandatory `inSampleSize` downsampling (`<= maxWidthPx`)
     * and `Bitmap.Config.RGB_565`, caching the compact result under [blobHash].
     */
    fun decodeAndCacheFromFile(
        blobHash: String,
        file: File,
        maxWidthPx: Int = RegionTextureDecodePolicy.MAX_CARD_TEXTURE_WIDTH_PX
    ): ImageBitmap? {
        get(blobHash)?.let { return it }
        val decoded = decodeDownsampledBitmap(file, maxWidthPx) ?: return null
        return putBitmap(blobHash, decoded)
    }

    /**
     * Evicts all cached textures whose hash is NOT in [activeBlobHashes] (i.e. scrolled > 0.5 screen
     * outside the MindMap camera viewport).
     */
    fun retainOnly(activeBlobHashes: Set<String>): Int {
        var evicted = 0
        for (key in cache.snapshot().keys) {
            if (key !in activeBlobHashes) {
                if (cache.remove(key) != null) {
                    evicted++
                }
            }
        }
        if (evicted > 0) {
            Log.d(
                PERF_TAG,
                "tex_viewport_evict evicted=$evicted remaining_count=${cache.snapshot().size} tex_cache_bytes=${cache.size()}"
            )
        }
        return evicted
    }

    fun evict(blobHash: String) {
        if (blobHash.isNotBlank()) {
            cache.remove(blobHash)
        }
    }

    fun evictAll() {
        val before = cache.size()
        cache.evictAll()
        if (before > 0) {
            Log.i(PERF_TAG, "tex_cache_evict_all freed_bytes=$before")
        }
    }

    companion object {
        private const val PERF_TAG = "GlossPerf"

        /**
         * Decodes [file] using 2-pass `BitmapFactory` (`inJustDecodeBounds` -> `inSampleSize`)
         * with `Bitmap.Config.RGB_565` and clamps final width to `<= maxWidthPx` (default 480px).
         */
        fun decodeDownsampledBitmap(
            file: File,
            maxWidthPx: Int = RegionTextureDecodePolicy.MAX_CARD_TEXTURE_WIDTH_PX
        ): Bitmap? {
            if (!file.exists() || !file.isFile || file.length() <= 0L) return null
            val boundsOpts = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            BitmapFactory.decodeFile(file.absolutePath, boundsOpts)
            if (boundsOpts.outWidth <= 0 || boundsOpts.outHeight <= 0) return null

            val sampleSize = RegionTextureDecodePolicy.calculateInSampleSize(
                srcWidth = boundsOpts.outWidth,
                srcHeight = boundsOpts.outHeight,
                maxWidthPx = maxWidthPx
            )
            val decodeOpts = BitmapFactory.Options().apply {
                inSampleSize = sampleSize
                inPreferredConfig = Bitmap.Config.RGB_565
                inDither = true
            }
            val decoded = BitmapFactory.decodeFile(file.absolutePath, decodeOpts) ?: return null
            return ensureCompactCardBitmap(decoded, maxWidthPx)
        }

        private fun ensureCompactCardBitmap(source: Bitmap, maxWidthPx: Int): Bitmap {
            val (dstW, dstH) = RegionTextureDecodePolicy.computeBoundedTargetSize(
                srcWidth = source.width,
                srcHeight = source.height,
                maxWidthPx = maxWidthPx
            )
            val needsResize = source.width > dstW || source.height > dstH
            val needsConfig = source.config != Bitmap.Config.RGB_565
            if (!needsResize && !needsConfig) return source

            val scaled = if (needsResize) {
                Bitmap.createScaledBitmap(source, dstW, dstH, true)
            } else {
                source
            }
            if (scaled.config == Bitmap.Config.RGB_565) {
                return scaled
            }
            val compact = scaled.copy(Bitmap.Config.RGB_565, false)
            if (scaled !== source && compact != null) {
                scaled.recycle()
            }
            return compact ?: scaled
        }
    }
}
