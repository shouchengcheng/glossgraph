package com.glossgraph.android.doc

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Color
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
        val fromCache: Boolean
    ) : PdfRenderResult

    data class Failure(
        val reason: String,
        val cause: Throwable? = null
    ) : PdfRenderResult
}

/**
 * Bounded LRU page-tile cache and native Android `PdfRenderer` / image / text loader.
 *
 * Key invariants:
 * - PDF rendering strictly requires a verified local file opened via
 *   `ParcelFileDescriptor.open(localFile, MODE_READ_ONLY)` (never raw `content://` paths).
 * - All `PdfRenderer` operations (`open`, `openPage`, `render`, `close`) are serialized through
 *   a coroutine `Mutex` ([SerializedPdfGate]) to prevent concurrent `IllegalStateException`.
 * - Every allocated `ARGB_8888` page bitmap is filled with `bitmap.eraseColor(Color.WHITE)` before
 *   calling `page.render(..., PdfRenderer.Page.RENDER_MODE_FOR_DISPLAY)`.
 * - Errors are never silently swallowed; structured [PdfRenderResult.Failure] & key-path logs
 *   surface the exact failure reason to the UI.
 */
class AndroidPdfRendererPool(
    @Suppress("UNUSED_PARAMETER") private val context: Context,
    maxMemoryBytes: Int = 128 * 1024 * 1024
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

    private val tileCache = object : LruCache<String, Bitmap>(maxMemoryBytes) {
        override fun sizeOf(key: String, value: Bitmap): Int = value.allocationByteCount
    }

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
                        Log.i(
                            TAG,
                            "inspectPdf ok: $fileDiag, pageCount=$count"
                        )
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
     * Renders a single page of a local PDF file into an opaque white-backed `ARGB_8888` bitmap,
     * returning explicit diagnostics on failure instead of swallowing exceptions.
     */
    suspend fun renderPageResult(
        docId: String,
        filePath: String,
        pageIndex: Int,
        targetWidthPx: Int
    ): PdfRenderResult = withContext(Dispatchers.IO) {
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

        val quantizedWidth = DocumentImportHelper.sanitizeRenderWidthPx(targetWidthPx)
        val cacheKey = "$docId:$pageIndex:$quantizedWidth"
        tileCache.get(cacheKey)?.takeIf { !it.isRecycled }?.let { cached ->
            return@withContext PdfRenderResult.Success(
                bitmap = cached,
                widthPx = cached.width,
                heightPx = cached.height,
                durationMs = 0L,
                fromCache = true
            )
        }

        pdfGate.runExclusive {
            tileCache.get(cacheKey)?.takeIf { !it.isRecycled }?.let { cached ->
                return@runExclusive PdfRenderResult.Success(
                    bitmap = cached,
                    widthPx = cached.width,
                    heightPx = cached.height,
                    durationMs = 0L,
                    fromCache = true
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

                val bitmap = renderer.openPage(pageIndex).use { page ->
                    val (w, h) = DocumentImportHelper.computeSafePageBitmapSize(
                        pageWidth = page.width,
                        pageHeight = page.height,
                        targetWidthPx = targetWidthPx
                    )
                    val outBitmap = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888)
                    outBitmap.eraseColor(Color.WHITE)
                    page.render(outBitmap, null, null, PdfRenderer.Page.RENDER_MODE_FOR_DISPLAY)
                    outBitmap
                }

                tileCache.put(cacheKey, bitmap)
                val elapsedMs = (System.nanoTime() - startNs) / 1_000_000L
                Log.i(
                    TAG,
                    "renderPage ok: docId=$docId page=${pageIndex + 1}/$totalPages " +
                        "bitmap=${bitmap.width}x${bitmap.height} targetWidth=$targetWidthPx elapsedMs=$elapsedMs $fileDiag"
                )
                PdfRenderResult.Success(
                    bitmap = bitmap,
                    widthPx = bitmap.width,
                    heightPx = bitmap.height,
                    durationMs = elapsedMs,
                    fromCache = false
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
                closeActiveHandleLocked()
                Log.e(TAG, "renderPage OOM docId=$docId page=$pageIndex width=$quantizedWidth $fileDiag", err)
                PdfRenderResult.Failure("内存不足，无法渲染第 ${pageIndex + 1} 页（OutOfMemoryError；$fileDiag）", err)
            } catch (err: Throwable) {
                closeActiveHandleLocked()
                Log.e(TAG, "renderPage failed docId=$docId page=$pageIndex $fileDiag", err)
                PdfRenderResult.Failure(
                    reason = "第 ${pageIndex + 1} 页渲染失败（${err.javaClass.simpleName}: ${err.message ?: "未知异常"}；$fileDiag）",
                    cause = err
                )
            } finally {
                if (closed.get()) {
                    closeActiveHandleLocked()
                }
            }
        }
    }

    suspend fun renderPageFromPath(
        docId: String,
        filePath: String,
        pageIndex: Int,
        targetWidthPx: Int
    ): Bitmap? = (renderPageResult(docId, filePath, pageIndex, targetWidthPx) as? PdfRenderResult.Success)?.bitmap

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

        val quantizedWidth = DocumentImportHelper.sanitizeRenderWidthPx(targetWidthPx)
        val cacheKey = "$docId:0:$quantizedWidth"
        tileCache.get(cacheKey)?.takeIf { !it.isRecycled }?.let { cached ->
            return@withContext PdfRenderResult.Success(
                bitmap = cached,
                widthPx = cached.width,
                heightPx = cached.height,
                durationMs = 0L,
                fromCache = true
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
                inPreferredConfig = Bitmap.Config.ARGB_8888
            }
            val bmp = valid.file.inputStream().use { BitmapFactory.decodeStream(it, null, decodeOpts) }
                ?: return@withContext PdfRenderResult.Failure("图片文件解码返回空位图")
            tileCache.put(cacheKey, bmp)
            val elapsedMs = (System.nanoTime() - startNs) / 1_000_000L
            Log.i(TAG, "loadImage ok: docId=$docId bitmap=${bmp.width}x${bmp.height} elapsedMs=$elapsedMs")
            PdfRenderResult.Success(
                bitmap = bmp,
                widthPx = bmp.width,
                heightPx = bmp.height,
                durationMs = elapsedMs,
                fromCache = false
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
     * Zero-IO memory lookup for the currently visible page bitmap used during live 30-60FPS drag preview.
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
     * Fast zero-encoding in-memory bitmap slice for live preview or post-drag texture update.
     * Does NOT encode PNG or touch disk.
     */
    fun cropBitmapZeroEncode(source: Bitmap, rect: NormRect): Bitmap {
        val x = (rect.x * source.width).roundToInt().coerceIn(0, (source.width - 1).coerceAtLeast(0))
        val y = (rect.y * source.height).roundToInt().coerceIn(0, (source.height - 1).coerceAtLeast(0))
        val w = (rect.width * source.width).roundToInt().coerceIn(1, (source.width - x).coerceAtLeast(1))
        val h = (rect.height * source.height).roundToInt().coerceIn(1, (source.height - y).coerceAtLeast(1))
        return Bitmap.createBitmap(source, x, y, w, h)
    }

    /**
     * Returns the cached page bitmap if available; otherwise asynchronously re-renders the page
     * from disk on Dispatchers.IO and refills the bounded LRU tile cache.
     */
    suspend fun getOrRenderPageForCrop(
        docId: String,
        filePath: String,
        pageIndex: Int,
        targetWidthPx: Int = 1280
    ): Bitmap? {
        peekCachedPage(docId, pageIndex)?.let { return it }
        return renderPageFromPath(docId, filePath, pageIndex, targetWidthPx)
    }

    suspend fun getOrRenderPageForCrop(
        docId: String,
        uri: Uri,
        pageIndex: Int,
        targetWidthPx: Int = 1280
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

    /**
     * Evicts cached page bitmaps for [docId] immediately from the LRU cache.
     */
    fun evictDocument(docId: String) {
        val prefix = "$docId:"
        tileCache.snapshot().keys.filter { it.startsWith(prefix) }.forEach { tileCache.remove(it) }
    }

    /**
     * Evicts cached bitmaps for [docId] and safely releases any open native `PdfRenderer` handle
     * under [pdfGate] serialization.
     */
    suspend fun evictAndReleaseDocument(docId: String) = withContext(Dispatchers.IO) {
        evictDocument(docId)
        pdfGate.runExclusive {
            if (activeHandle?.docId == docId) {
                closeActiveHandleLocked()
            }
        }
    }

    /**
     * Evicts all cached tiles and closes any open native `PdfRenderer` handle under [pdfGate].
     */
    suspend fun clearAllAndRelease() = withContext(Dispatchers.IO) {
        tileCache.evictAll()
        pdfGate.runExclusive {
            closeActiveHandleLocked()
        }
    }

    override fun close() {
        closed.set(true)
        tileCache.evictAll()
        pdfGate.tryRunExclusive {
            closeActiveHandleLocked()
        }
    }

    companion object {
        private const val TAG = "GlossPdf"
    }
}
