package com.glossgraph.android.doc

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import kotlin.math.roundToInt

/**
 * Progressive PDF rasterization stages:
 * - [Preview04x]: Ultra-fast 0.4x resolution frame (~16% pixel area) for instant page display.
 * - [FullHd]: Viewport-exact 1.0x crisp frame rendered asynchronously after scroll settles (80ms).
 */
enum class PdfRenderStage(val scaleFactor: Float) {
    Preview04x(0.4f),
    FullHd(1.0f)
}

/**
 * Pure JVM, deterministic policy constants & math for 10x PDF memory/speed optimization:
 * - 3-page sliding window (`centerPage - 1 .. centerPage + 1`)
 * - 20 MB hard LRU cap for cached `RGB_565` page bitmaps
 * - 0.4x instant preview + 80ms settle full-resolution upgrade
 */
object PdfSlidingWindowPolicy {
    const val WINDOW_RADIUS_PAGES: Int = 1
    const val MAX_WINDOW_PAGES: Int = 3
    const val PDF_LRU_MAX_BYTES: Int = 20 * 1024 * 1024 // 20 MB hard ceiling
    const val BITMAP_POOL_MAX_BYTES: Int = 6 * 1024 * 1024 // 6 MB RGB_565 reuse pool
    const val MAX_VIEWPORT_BASE_WIDTH_PX: Int = 1440
    const val MIN_PREVIEW_WIDTH_PX: Int = 192
    const val PREVIEW_QUANTUM_PX: Int = 32
    const val HD_SETTLE_DELAY_MS: Long = 80L

    fun computeWindowRange(
        centerPage: Int,
        totalPages: Int,
        radius: Int = WINDOW_RADIUS_PAGES
    ): IntRange {
        if (totalPages <= 0) return IntRange.EMPTY
        val safeCenter = centerPage.coerceIn(0, totalPages - 1)
        val safeRadius = radius.coerceAtLeast(0)
        val start = (safeCenter - safeRadius).coerceAtLeast(0)
        val end = (safeCenter + safeRadius).coerceAtMost(totalPages - 1)
        return start..end
    }

    fun computeEvictablePages(
        cachedPages: Collection<Int>,
        centerPage: Int,
        totalPages: Int,
        radius: Int = WINDOW_RADIUS_PAGES
    ): List<Int> {
        val keep = computeWindowRange(centerPage, totalPages, radius)
        return cachedPages.filter { it !in keep }
    }

    /**
     * Computes exact viewport-capped render width for progressive rendering:
     * - [PdfRenderStage.Preview04x]: ~0.4x width quantized to 32px buckets (minimum 192px).
     * - [PdfRenderStage.FullHd]: viewport-exact width capped at [maxBaseWidthPx] (default 1440px).
     */
    fun computeProgressiveWidthPx(
        viewportWidthPx: Int,
        stage: PdfRenderStage,
        maxBaseWidthPx: Int = MAX_VIEWPORT_BASE_WIDTH_PX
    ): Int {
        val clampedBase = viewportWidthPx.coerceIn(
            DocumentImportHelper.MIN_RENDER_WIDTH_PX,
            maxBaseWidthPx.coerceAtLeast(DocumentImportHelper.MIN_RENDER_WIDTH_PX)
        )
        return when (stage) {
            PdfRenderStage.Preview04x -> {
                val raw = (clampedBase * stage.scaleFactor).roundToInt()
                    .coerceAtLeast(MIN_PREVIEW_WIDTH_PX)
                ((raw + PREVIEW_QUANTUM_PX - 1) / PREVIEW_QUANTUM_PX) * PREVIEW_QUANTUM_PX
            }
            PdfRenderStage.FullHd -> {
                DocumentImportHelper.sanitizeRenderWidthPx(clampedBase)
                    .coerceAtMost(maxBaseWidthPx.coerceAtLeast(DocumentImportHelper.MIN_RENDER_WIDTH_PX))
            }
        }
    }

    /**
     * Computes aspect-preserving `(widthPx, heightPx)` for a given [PdfRenderStage].
     */
    fun computeProgressiveBitmapSize(
        pageWidthPt: Int,
        pageHeightPt: Int,
        viewportWidthPx: Int,
        stage: PdfRenderStage,
        maxBaseWidthPx: Int = MAX_VIEWPORT_BASE_WIDTH_PX
    ): Pair<Int, Int> {
        val targetW = computeProgressiveWidthPx(viewportWidthPx, stage, maxBaseWidthPx)
        val safeW = pageWidthPt.coerceAtLeast(1).toFloat()
        val safeH = pageHeightPt.coerceAtLeast(1).toFloat()
        val aspect = safeH / safeW
        val maxH = when (stage) {
            PdfRenderStage.Preview04x -> (DocumentImportHelper.MAX_RENDER_HEIGHT_PX * 0.45f).roundToInt()
            PdfRenderStage.FullHd -> 2400
        }
        val rawH = (targetW * aspect).roundToInt().coerceAtLeast(1)
        if (rawH <= maxH) return targetW to rawH
        val scaledW = (maxH.toFloat() / aspect).roundToInt().coerceIn(1, targetW)
        return scaledW to maxH
    }

    fun estimateRgb565Bytes(widthPx: Int, heightPx: Int): Long =
        widthPx.coerceAtLeast(1).toLong() * heightPx.coerceAtLeast(1).toLong() * 2L

    fun estimateArgb8888Bytes(widthPx: Int, heightPx: Int): Long =
        widthPx.coerceAtLeast(1).toLong() * heightPx.coerceAtLeast(1).toLong() * 4L
}

/**
 * Thread-safe Android Bitmap reuse pool for PDF rasterization:
 * 1. Maintains a single internal `ARGB_8888` scratch buffer (strictly used inside `SerializedPdfGate`
 *    because Android's `PdfRenderer.Page.render()` mandates `ARGB_8888` target bitmaps), eliminating
 *    repeated 6-12MB transient allocations on every page turn.
 * 2. Converts the rendered opaque white-backed page into a compact `RGB_565` bitmap (50% memory
 *    reduction) acquired from a bounded 6MB `RGB_565` pool.
 */
class PdfBitmapPool(
    private val maxPoolBytes: Int = PdfSlidingWindowPolicy.BITMAP_POOL_MAX_BYTES
) {
    private val lock = Any()
    private val rgb565Pool = ArrayDeque<Bitmap>()
    private var poolBytes: Int = 0
    private var scratchArgb: Bitmap? = null
    private val copyPaint = Paint(Paint.FILTER_BITMAP_FLAG or Paint.DITHER_FLAG)

    /**
     * Acquires or reuses the single internal `ARGB_8888` scratch buffer for `PdfRenderer.Page.render()`.
     * Caller MUST hold `SerializedPdfGate` mutex and MUST NOT expose this bitmap to Compose UI.
     */
    fun acquireArgbScratch(width: Int, height: Int): Bitmap {
        synchronized(lock) {
            val existing = scratchArgb
            if (existing != null && !existing.isRecycled && existing.isMutable &&
                existing.width == width && existing.height == height &&
                existing.config == Bitmap.Config.ARGB_8888
            ) {
                existing.eraseColor(Color.WHITE)
                return existing
            }
            if (existing != null && !existing.isRecycled) {
                existing.recycle()
            }
            val fresh = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
            fresh.eraseColor(Color.WHITE)
            scratchArgb = fresh
            return fresh
        }
    }

    /**
     * Copies an opaque `ARGB_8888` rendered PDF page into a pooled `RGB_565` bitmap (2 bytes/pixel).
     */
    fun copyScratchToRgb565(scratch: Bitmap): Bitmap {
        val target = acquireRgb565(scratch.width, scratch.height)
        val canvas = Canvas(target)
        canvas.drawColor(Color.WHITE)
        canvas.drawBitmap(scratch, 0f, 0f, copyPaint)
        return target
    }

    fun acquireRgb565(width: Int, height: Int): Bitmap {
        synchronized(lock) {
            val iter = rgb565Pool.iterator()
            while (iter.hasNext()) {
                val candidate = iter.next()
                if (candidate.isRecycled || !candidate.isMutable) {
                    iter.remove()
                    poolBytes = (poolBytes - candidate.allocationByteCount).coerceAtLeast(0)
                    continue
                }
                if (candidate.width == width && candidate.height == height &&
                    candidate.config == Bitmap.Config.RGB_565
                ) {
                    iter.remove()
                    poolBytes = (poolBytes - candidate.allocationByteCount).coerceAtLeast(0)
                    candidate.eraseColor(Color.WHITE)
                    return candidate
                }
            }
        }
        val fresh = Bitmap.createBitmap(width, height, Bitmap.Config.RGB_565)
        fresh.eraseColor(Color.WHITE)
        return fresh
    }

    /**
     * Returns an unreferenced `RGB_565` bitmap to the pool for reuse when a page leaves
     * the 3-page sliding window and is detached from Compose UI.
     */
    fun offerRgb565(bitmap: Bitmap) {
        if (bitmap.isRecycled || !bitmap.isMutable || bitmap.config != Bitmap.Config.RGB_565) return
        val bytes = bitmap.allocationByteCount
        if (bytes <= 0 || bytes > maxPoolBytes) return
        synchronized(lock) {
            while (poolBytes + bytes > maxPoolBytes && rgb565Pool.isNotEmpty()) {
                val oldest = rgb565Pool.removeFirst()
                poolBytes = (poolBytes - oldest.allocationByteCount).coerceAtLeast(0)
            }
            rgb565Pool.addLast(bitmap)
            poolBytes += bytes
        }
    }

    fun releaseScratch() {
        synchronized(lock) {
            val existing = scratchArgb
            scratchArgb = null
            if (existing != null && !existing.isRecycled) {
                existing.recycle()
            }
        }
    }

    fun currentPoolBytes(): Int = synchronized(lock) {
        poolBytes + (scratchArgb?.takeIf { !it.isRecycled }?.allocationByteCount ?: 0)
    }

    fun clear() {
        synchronized(lock) {
            rgb565Pool.clear()
            poolBytes = 0
            val existing = scratchArgb
            scratchArgb = null
            if (existing != null && !existing.isRecycled) {
                existing.recycle()
            }
        }
    }
}
