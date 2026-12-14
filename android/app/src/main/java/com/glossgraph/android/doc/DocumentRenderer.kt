package com.glossgraph.android.doc

import android.content.ComponentCallbacks2
import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.pdf.PdfRenderer
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.util.Log
import android.util.LruCache
import com.glossgraph.android.core.NormRect
import java.io.Closeable
import java.io.File
import java.io.FileOutputStream
import java.io.InputStream
import java.security.MessageDigest
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.math.roundToInt
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.withContext

data class PdfInspectResult(
    val pageCount: Int,
    val fileSizeBytes: Long = 0L,
    val errorMessage: String? = null
)

sealed interface PdfRenderResult {
    data class Success(
        val bitmap: Bitmap,
        val widthPx: Int,
        val heightPx: Int,
        val durationMs: Long,
        val fromCache: Boolean,
        val stage: PdfRenderStage = PdfRenderStage.FullHd
    ) : PdfRenderResult

    data class Failure(
        val reason: String,
        val cause: Throwable? = null
    ) : PdfRenderResult
}

/**
 * High-efficiency bounded LRU page cache (20 MB hard cap) and native Android `PdfRenderer` pool.
 *
 * 10x Memory & Speed Architecture:
 * - Renders opaque PDF pages through a single reused `ARGB_8888` internal scratch buffer
 *   (satisfying Android `PdfRenderer.Page.render`'s `ARGB_8888` mandate), then copies into
 *   compact `Bitmap.Config.RGB_565` (50% memory reduction) stored in a single 20 MB LRU cache.
 * - Supports 2-stage progressive rendering ([PdfRenderStage.Preview04x] -> [PdfRenderStage.FullHd])
 *   with preemptive coroutine cancellation checks (`ensureActive`) before and inside [SerializedPdfGate].
 * - Enforces a 3-page sliding window (`centerPage - 1 .. centerPage + 1`) via [trimToSlidingWindow]
 *   so out-of-window pages are evicted immediately.
 * - Responds to Android [onTrimMemory] and document-tab close events by releasing all cached bitmaps,
 *   pool buffers, and native `PdfRenderer` / `ParcelFileDescriptor` handles.
 */
class AndroidPdfRendererPool(
    @Suppress("UNUSED_PARAMETER") private val context: Context,
    maxMemoryBytes: Int = PdfSlidingWindowPolicy.PDF_LRU_MAX_BYTES
) : Closeable {
    private data class ActivePdfHandle(
        val docId: String,
        val filePath: String,
        val pfd: ParcelFileDescriptor,
        val renderer: PdfRenderer
    )

    private val pdfGate = SerializedPdfGate()
    private val closed = AtomicBoolean(false)
    private var activeHandle: ActivePdfHandle? = null
    private val bitmapPool = PdfBitmapPool()

    private val tileCache = object : LruCache<String, Bitmap>(maxMemoryBytes) {
        override fun sizeOf(key: String, value: Bitmap): Int =
            value.allocationByteCount.coerceAtLeast(1)
    }

    fun currentCacheBytes(): Int = tileCache.size()
    fun currentPoolBytes(): Int = bitmapPool.currentPoolBytes()

    private fun closeActiveHandleLocked() {
        val current = activeHandle ?: return
        activeHandle = null
        runCatching { current.renderer.close() }
        runCatching { current.pfd.close() }
    }

    private fun openOrReuseRendererLocked(docId: String, localFile: File): PdfRenderer {
        val canonicalPath = localFile.absolutePath
        val existing = activeHandle
        if (existing != null && existing.docId == docId && existing.filePath == canonicalPath) {
            return existing.renderer
        }
        closeActiveHandleLocked()

        val pfd = ParcelFileDescriptor.open(localFile, ParcelFileDescriptor.MODE_READ_ONLY)
        val renderer = try {
            PdfRenderer(pfd)
        } catch (err: Throwable) {
            runCatching { pfd.close() }
            throw err
        }
        activeHandle = ActivePdfHandle(
            docId = docId,
            filePath = canonicalPath,
            pfd = pfd,
            renderer = renderer
        )
        return renderer
    }

    private fun openLocalInputStream(filePath: String): InputStream? {
        val validation = DocumentImportHelper.validateLocalFilePath(filePath)
        return (validation as? LocalPdfPathValidation.Valid)?.file?.inputStream()
    }

    /**
     * Inspects a verified local PDF file to obtain its exact `pageCount` and fail fast on
     * missing/empty/password-protected/corrupted PDFs.
     */
    suspend fun inspectPdf(filePath: String): PdfInspectResult = withContext(Dispatchers.IO) {
        val validation = DocumentImportHelper.validateLocalFilePath(filePath)
        if (validation is LocalPdfPathValidation.Invalid) {
            Log.e(TAG, "inspectPdf rejected invalid path: ${validation.reason}")
            return@withContext PdfInspectResult(0, 0L, validation.reason)
        }
        val valid = validation as LocalPdfPathValidation.Valid
        val fileDiag = DocumentImportHelper.formatFileDiagnostic(valid.file.absolutePath)
        if (!DocumentImportHelper.hasPdfMagicHeader(valid.file)) {
            val msg = "文件内容不是有效的 PDF（缺少 %PDF- 文件头；$fileDiag）"
            Log.e(TAG, "inspectPdf invalid PDF header: $fileDiag")
            return@withContext PdfInspectResult(0, valid.byteCount, msg)
        }

        pdfGate.runExclusive {
            try {
                ParcelFileDescriptor.open(valid.file, ParcelFileDescriptor.MODE_READ_ONLY).use { descriptor ->
                    PdfRenderer(descriptor).use { renderer ->
                        val count = renderer.pageCount
                        Log.i(TAG, "inspectPdf ok: $fileDiag, pageCount=$count")
                        if (count <= 0) {
                            PdfInspectResult(
                                pageCount = 0,
                                fileSizeBytes = valid.byteCount,
                                errorMessage = "该 PDF 文档不包含可渲染页面（pageCount = 0；$fileDiag）"
                            )
                        } else {
                            PdfInspectResult(
                                pageCount = count,
                                fileSizeBytes = valid.byteCount,
                                errorMessage = null
                            )
                        }
                    }
                }
            } catch (err: SecurityException) {
                Log.e(TAG, "inspectPdf encrypted PDF: $fileDiag", err)
                PdfInspectResult(
                    0,
                    valid.byteCount,
                    "该 PDF 已加密或受密码保护，暂不支持打开（SecurityException；$fileDiag）"
                )
            } catch (err: Throwable) {
                Log.e(TAG, "inspectPdf failed: $fileDiag", err)
                PdfInspectResult(
                    pageCount = 0,
                    fileSizeBytes = valid.byteCount,
                    errorMessage = "PDF 解析失败（${err.javaClass.simpleName}: ${err.message ?: "文件损坏或格式不受支持"}；$fileDiag）"
                )
            }
        }
    }

    /**
     * Renders a single PDF page at the requested [stage] (`Preview04x` or `FullHd`) into an
     * opaque white-backed `RGB_565` bitmap stored in the 20 MB LRU cache.
     * Supports preemptive cancellation if the calling coroutine was cancelled while queued.
     */
    suspend fun renderPageResult(
        docId: String,
        filePath: String,
        pageIndex: Int,
        targetWidthPx: Int,
        stage: PdfRenderStage = PdfRenderStage.FullHd
    ): PdfRenderResult = withContext(Dispatchers.IO) {
        currentCoroutineContext().ensureActive()
        if (targetWidthPx <= 0) {
            return@withContext PdfRenderResult.Failure("文档阅读视口宽度尚未就绪（width=$targetWidthPx）")
        }
        val validation = DocumentImportHelper.validateLocalFilePath(filePath)
        if (validation is LocalPdfPathValidation.Invalid) {
            Log.e(TAG, "renderPage rejected docId=$docId page=$pageIndex: ${validation.reason}")
            return@withContext PdfRenderResult.Failure(validation.reason)
        }
        val valid = validation as LocalPdfPathValidation.Valid
        val fileDiag = DocumentImportHelper.formatFileDiagnostic(valid.file.absolutePath)

        val quantizedWidth = PdfSlidingWindowPolicy.computeProgressiveWidthPx(targetWidthPx, stage)
        val cacheKey = buildCacheKey(docId, pageIndex, stage, quantizedWidth)

        // If requesting preview and FullHd is already cached, immediately return FullHd!
        if (stage == PdfRenderStage.Preview04x) {
            val hdWidth = PdfSlidingWindowPolicy.computeProgressiveWidthPx(targetWidthPx, PdfRenderStage.FullHd)
            val hdKey = buildCacheKey(docId, pageIndex, PdfRenderStage.FullHd, hdWidth)
            tileCache.get(hdKey)?.takeIf { !it.isRecycled }?.let { hdCached ->
                return@withContext PdfRenderResult.Success(
                    bitmap = hdCached,
                    widthPx = hdCached.width,
                    heightPx = hdCached.height,
                    durationMs = 0L,
                    fromCache = true,
                    stage = PdfRenderStage.FullHd
                )
            }
        }

        tileCache.get(cacheKey)?.takeIf { !it.isRecycled }?.let { cached ->
            return@withContext PdfRenderResult.Success(
                bitmap = cached,
                widthPx = cached.width,
                heightPx = cached.height,
                durationMs = 0L,
                fromCache = true,
                stage = stage
            )
        }

        pdfGate.runExclusive {
            // Preemptive cancellation: if page scrolled off-screen while waiting for Mutex, abort immediately
            currentCoroutineContext().ensureActive()

            tileCache.get(cacheKey)?.takeIf { !it.isRecycled }?.let { cached ->
                return@runExclusive PdfRenderResult.Success(
                    bitmap = cached,
                    widthPx = cached.width,
                    heightPx = cached.height,
                    durationMs = 0L,
                    fromCache = true,
                    stage = stage
                )
            }

            val startNs = System.nanoTime()
            try {
                val renderer = openOrReuseRendererLocked(docId, valid.file)
                val totalPages = renderer.pageCount
                if (totalPages <= 0) {
                    val msg = "PDF 页面数为 0，无法渲染（$fileDiag）"
                    Log.e(TAG, "renderPage failed docId=$docId: $msg")
                    return@runExclusive PdfRenderResult.Failure(msg)
                }
                if (pageIndex !in 0 until totalPages) {
                    val msg = "页码越界：请求第 ${pageIndex + 1} 页，文档共 $totalPages 页（$fileDiag）"
                    Log.e(TAG, "renderPage failed docId=$docId: $msg")
                    return@runExclusive PdfRenderResult.Failure(msg)
                }

                val rgb565Bitmap = renderer.openPage(pageIndex).use { page ->
                    val (w, h) = PdfSlidingWindowPolicy.computeProgressiveBitmapSize(
                        pageWidthPt = page.width,
                        pageHeightPt = page.height,
                        viewportWidthPx = targetWidthPx,
                        stage = stage
                    )
                    // Render into reused internal ARGB_8888 scratch buffer (required by Android PdfRenderer),
                    // then immediately convert to compact RGB_565 (50% memory reduction).
                    val scratch = bitmapPool.acquireArgbScratch(w, h)
                    page.render(scratch, null, null, PdfRenderer.Page.RENDER_MODE_FOR_DISPLAY)
                    bitmapPool.copyScratchToRgb565(scratch)
                }

                // When FullHd finishes, evict the superseded Preview04x entry for the same page
                if (stage == PdfRenderStage.FullHd) {
                    evictPreviewForPage(docId, pageIndex)
                }
                tileCache.put(cacheKey, rgb565Bitmap)
                val elapsedMs = (System.nanoTime() - startNs) / 1_000_000L
                val stageTag = if (stage == PdfRenderStage.Preview04x) "pdf_preview_ms" else "pdf_hd_ms"
                Log.i(
                    PERF_TAG,
                    "$stageTag=$elapsedMs docId=$docId page=${pageIndex + 1}/$totalPages " +
                        "bitmap=${rgb565Bitmap.width}x${rgb565Bitmap.height} cfg=${rgb565Bitmap.config} " +
                        "pdf_cache_bytes=${tileCache.size()} pool_bytes=${bitmapPool.currentPoolBytes()}"
                )
                PdfRenderResult.Success(
                    bitmap = rgb565Bitmap,
                    widthPx = rgb565Bitmap.width,
                    heightPx = rgb565Bitmap.height,
                    durationMs = elapsedMs,
                    fromCache = false,
                    stage = stage
                )
            } catch (err: SecurityException) {
                closeActiveHandleLocked()
                Log.e(TAG, "renderPage encrypted docId=$docId page=$pageIndex $fileDiag", err)
                PdfRenderResult.Failure("该 PDF 已加密或受密码保护，无法渲染（SecurityException；$fileDiag）", err)
            } catch (err: IllegalStateException) {
                closeActiveHandleLocked()
                Log.e(TAG, "renderPage illegal state docId=$docId page=$pageIndex $fileDiag", err)
                PdfRenderResult.Failure(
                    "PDF 渲染器状态异常（IllegalStateException: ${err.message ?: "请重试打开"}；$fileDiag）",
                    err
                )
            } catch (err: OutOfMemoryError) {
                tileCache.evictAll()
                bitmapPool.clear()
                closeActiveHandleLocked()
                Log.e(TAG, "renderPage OOM docId=$docId page=$pageIndex width=$quantizedWidth $fileDiag", err)
                PdfRenderResult.Failure("内存不足，无法渲染第 ${pageIndex + 1} 页（OutOfMemoryError；$fileDiag）", err)
            } catch (err: Throwable) {
                if (err is kotlinx.coroutines.CancellationException) throw err
                closeActiveHandleLocked()
                Log.e(TAG, "renderPage failed docId=$docId page=$pageIndex $fileDiag", err)
                PdfRenderResult.Failure(
                    reason = "第 ${pageIndex + 1} 页渲染失败（${err.javaClass.simpleName}: ${err.message ?: "未知异常"}；$fileDiag）",
                    cause = err
                )
            } finally {
                if (closed.get()) {
                    closeActiveHandleLocked()
                    bitmapPool.clear()
                }
            }
        }
    }

    /**
     * Enforces the 3-page sliding window (`centerPageIdx - 1 .. centerPageIdx + 1`) for [docId].
     * Any page outside the window is evicted from the 20 MB LRU cache immediately, and any cached
     * pages belonging to other documents are also cleared.
     */
    fun trimToSlidingWindow(docId: String, centerPageIdx: Int, totalPages: Int): Int {
        val keepRange = PdfSlidingWindowPolicy.computeWindowRange(centerPageIdx, totalPages)
        var evictedCount = 0
        val keys = tileCache.snapshot().keys
        for (key in keys) {
            val parts = key.split(':')
            val keyDocId = parts.getOrNull(0)
            val keyPageIdx = parts.getOrNull(1)?.toIntOrNull()
            val shouldEvict = keyDocId != docId || keyPageIdx == null || keyPageIdx !in keepRange
            if (shouldEvict) {
                tileCache.remove(key)
                evictedCount++
            }
        }
        if (evictedCount > 0) {
            Log.d(
                PERF_TAG,
                "pdf_window_trim docId=$docId center=$centerPageIdx keep=$keepRange evicted=$evictedCount pdf_cache_bytes=${tileCache.size()}"
            )
        }
        return evictedCount
    }

    /**
     * Offers a detached `RGB_565` bitmap back to the reuse pool once its Compose page slot disposes.
     */
    fun recycleDetachedPageBitmap(bitmap: Bitmap?) {
        if (bitmap != null && !bitmap.isRecycled && bitmap.config == Bitmap.Config.RGB_565) {
            // Only pool if no longer held inside active LRU cache
            val stillCached = tileCache.snapshot().values.any { it === bitmap }
            if (!stillCached) {
                bitmapPool.offerRgb565(bitmap)
            }
        }
    }

    suspend fun renderPageFromPath(
        docId: String,
        filePath: String,
        pageIndex: Int,
        targetWidthPx: Int
    ): Bitmap? = (renderPageResult(docId, filePath, pageIndex, targetWidthPx, PdfRenderStage.FullHd) as? PdfRenderResult.Success)?.bitmap

    suspend fun loadImageResult(
        docId: String,
        filePath: String,
        targetWidthPx: Int
    ): PdfRenderResult = withContext(Dispatchers.IO) {
        if (targetWidthPx <= 0) {
            return@withContext PdfRenderResult.Failure("文档阅读视口宽度尚未就绪（width=$targetWidthPx）")
        }
        val validation = DocumentImportHelper.validateLocalFilePath(filePath)
        if (validation is LocalPdfPathValidation.Invalid) {
            return@withContext PdfRenderResult.Failure(validation.reason)
        }
        val valid = validation as LocalPdfPathValidation.Valid

        val quantizedWidth = PdfSlidingWindowPolicy.computeProgressiveWidthPx(targetWidthPx, PdfRenderStage.FullHd)
        val cacheKey = buildCacheKey(docId, 0, PdfRenderStage.FullHd, quantizedWidth)
        tileCache.get(cacheKey)?.takeIf { !it.isRecycled }?.let { cached ->
            return@withContext PdfRenderResult.Success(
                bitmap = cached,
                widthPx = cached.width,
                heightPx = cached.height,
                durationMs = 0L,
                fromCache = true,
                stage = PdfRenderStage.FullHd
            )
        }

        val startNs = System.nanoTime()
        try {
            val boundsOpts = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            valid.file.inputStream().use { BitmapFactory.decodeStream(it, null, boundsOpts) }
            if (boundsOpts.outWidth <= 0 || boundsOpts.outHeight <= 0) {
                return@withContext PdfRenderResult.Failure("图片文件解码失败或格式不受支持")
            }
            var sampleSize = 1
            if (boundsOpts.outWidth > quantizedWidth) {
                while ((boundsOpts.outWidth / (sampleSize * 2)) >= quantizedWidth) {
                    sampleSize *= 2
                }
            }
            val decodeOpts = BitmapFactory.Options().apply {
                inSampleSize = sampleSize.coerceAtLeast(1)
                inPreferredConfig = Bitmap.Config.RGB_565
            }
            val bmp = valid.file.inputStream().use { BitmapFactory.decodeStream(it, null, decodeOpts) }
                ?: return@withContext PdfRenderResult.Failure("图片文件解码返回空位图")
            tileCache.put(cacheKey, bmp)
            val elapsedMs = (System.nanoTime() - startNs) / 1_000_000L
            Log.i(PERF_TAG, "load_image_ms=$elapsedMs docId=$docId bitmap=${bmp.width}x${bmp.height} cfg=${bmp.config} pdf_cache_bytes=${tileCache.size()}")
            PdfRenderResult.Success(
                bitmap = bmp,
                widthPx = bmp.width,
                heightPx = bmp.height,
                durationMs = elapsedMs,
                fromCache = false,
                stage = PdfRenderStage.FullHd
            )
        } catch (err: Throwable) {
            Log.e(TAG, "loadImage failed docId=$docId", err)
            PdfRenderResult.Failure("图片加载失败：${err.message ?: err.javaClass.simpleName}", err)
        }
    }

    suspend fun loadImageFromPath(
        docId: String,
        filePath: String,
        targetWidthPx: Int
    ): Bitmap? = (loadImageResult(docId, filePath, targetWidthPx) as? PdfRenderResult.Success)?.bitmap

    suspend fun loadTextFromPath(
        filePath: String,
        maxChars: Int = 200_000
    ): String? = withContext(Dispatchers.IO) {
        runCatching {
            openLocalInputStream(filePath)?.bufferedReader(Charsets.UTF_8)?.use { reader ->
                val buf = CharArray(8192)
                val sb = StringBuilder()
                while (sb.length < maxChars) {
                    val read = reader.read(buf, 0, minOf(buf.size, maxChars - sb.length))
                    if (read <= 0) break
                    sb.append(buf, 0, read)
                }
                sb.toString()
            }
        }.getOrNull()
    }

    /**
     * Zero-IO memory lookup for the highest-resolution currently cached bitmap of `(docId, pageIndex)`.
     */
    fun peekCachedPage(docId: String, pageIndex: Int): Bitmap? {
        val prefix = "$docId:$pageIndex:"
        val snap = tileCache.snapshot()
        return snap.entries
            .filter { it.key.startsWith(prefix) && !it.value.isRecycled }
            .maxByOrNull { it.value.width }
            ?.value
    }

    /**
     * Fast zero-encoding in-memory bitmap slice for UI-thread (<2ms) crop display.
     * Optionally downsamples the sliced preview to [maxOutputWidthPx] (`RGB_565`) so card textures
     * stay strictly lean in memory.
     */
    fun cropBitmapZeroEncode(
        source: Bitmap,
        rect: NormRect,
        maxOutputWidthPx: Int = 0
    ): Bitmap {
        val x = (rect.x * source.width).roundToInt().coerceIn(0, (source.width - 1).coerceAtLeast(0))
        val y = (rect.y * source.height).roundToInt().coerceIn(0, (source.height - 1).coerceAtLeast(0))
        val w = (rect.width * source.width).roundToInt().coerceIn(1, (source.width - x).coerceAtLeast(1))
        val h = (rect.height * source.height).roundToInt().coerceIn(1, (source.height - y).coerceAtLeast(1))
        val rawSlice = Bitmap.createBitmap(source, x, y, w, h)
        if (maxOutputWidthPx <= 0 || rawSlice.width <= maxOutputWidthPx) {
            return rawSlice
        }
        val scale = maxOutputWidthPx.toFloat() / rawSlice.width.toFloat()
        val dstW = maxOutputWidthPx.coerceAtLeast(1)
        val dstH = (rawSlice.height * scale).roundToInt().coerceAtLeast(1)
        val scaled = Bitmap.createScaledBitmap(rawSlice, dstW, dstH, true)
        if (scaled !== rawSlice && rawSlice !== source) {
            rawSlice.recycle()
        }
        return scaled
    }

    suspend fun getOrRenderPageForCrop(
        docId: String,
        filePath: String,
        pageIndex: Int,
        targetWidthPx: Int = 1080
    ): Bitmap? {
        peekCachedPage(docId, pageIndex)?.let { return it }
        return renderPageFromPath(docId, filePath, pageIndex, targetWidthPx)
    }

    suspend fun getOrRenderPageForCrop(
        docId: String,
        uri: Uri,
        pageIndex: Int,
        targetWidthPx: Int = 1080
    ): Bitmap? = getOrRenderPageForCrop(docId, uri.toString(), pageIndex, targetWidthPx)

    suspend fun cropNormalizedRegion(
        source: Bitmap,
        rect: NormRect,
        blobsDir: File
    ): Pair<Bitmap, String> = withContext(Dispatchers.Default) {
        val cropped = cropBitmapZeroEncode(source, rect)
        val w = cropped.width
        val h = cropped.height

        val digest = MessageDigest.getInstance("SHA-256")
        val pixels = IntArray(w * h)
        cropped.getPixels(pixels, 0, w, 0, 0, w, h)
        val bytes = ByteArray(pixels.size * 4)
        for (i in pixels.indices) {
            val p = pixels[i]
            bytes[i * 4] = (p ushr 24).toByte()
            bytes[i * 4 + 1] = (p ushr 16).toByte()
            bytes[i * 4 + 2] = (p ushr 8).toByte()
            bytes[i * 4 + 3] = p.toByte()
        }
        val hash = digest.digest(bytes).joinToString("") { "%02x".format(it) }.take(24)

        withContext(Dispatchers.IO) {
            blobsDir.mkdirs()
            val outFile = File(blobsDir, "$hash.png")
            if (!outFile.exists()) {
                FileOutputStream(outFile).use { stream ->
                    cropped.compress(Bitmap.CompressFormat.PNG, 90, stream)
                }
            }
        }
        cropped to hash
    }

    private fun evictPreviewForPage(docId: String, pageIndex: Int) {
        val previewPrefix = "$docId:$pageIndex:${PdfRenderStage.Preview04x.name}:"
        tileCache.snapshot().keys
            .filter { it.startsWith(previewPrefix) }
            .forEach { tileCache.remove(it) }
    }

    private fun buildCacheKey(
        docId: String,
        pageIndex: Int,
        stage: PdfRenderStage,
        widthPx: Int
    ): String = "$docId:$pageIndex:${stage.name}:$widthPx"

    fun evictDocument(docId: String) {
        val prefix = "$docId:"
        tileCache.snapshot().keys.filter { it.startsWith(prefix) }.forEach { tileCache.remove(it) }
    }

    suspend fun evictAndReleaseDocument(docId: String) = withContext(Dispatchers.IO) {
        evictDocument(docId)
        bitmapPool.clear()
        pdfGate.runExclusive {
            if (activeHandle?.docId == docId) {
                closeActiveHandleLocked()
            }
        }
    }

    /**
     * Releases all page caches, reuse pool buffers, and native `PdfRenderer` handles when the OS
     * signals memory pressure (`TRIM_MEMORY_UI_HIDDEN`, `TRIM_MEMORY_RUNNING_LOW`, etc.).
     */
    suspend fun trimMemory(level: Int) = withContext(Dispatchers.IO) {
        val beforeBytes = tileCache.size() + bitmapPool.currentPoolBytes()
        if (level >= ComponentCallbacks2.TRIM_MEMORY_UI_HIDDEN ||
            level >= ComponentCallbacks2.TRIM_MEMORY_RUNNING_MODERATE
        ) {
            tileCache.evictAll()
            bitmapPool.clear()
            pdfGate.runExclusive {
                closeActiveHandleLocked()
            }
        } else {
            bitmapPool.releaseScratch()
        }
        Log.i(
            PERF_TAG,
            "pdf_trim_memory level=$level freed_bytes=$beforeBytes remaining_cache_bytes=${tileCache.size()}"
        )
    }

    suspend fun clearAllAndRelease() = withContext(Dispatchers.IO) {
        tileCache.evictAll()
        bitmapPool.clear()
        pdfGate.runExclusive {
            closeActiveHandleLocked()
        }
    }

    override fun close() {
        closed.set(true)
        tileCache.evictAll()
        bitmapPool.clear()
        pdfGate.tryRunExclusive {
            closeActiveHandleLocked()
        }
    }

    companion object {
        private const val TAG = "GlossPdf"
        private const val PERF_TAG = "GlossPerf"
    }
}
