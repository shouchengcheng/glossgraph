package com.glossgraph.android.doc

import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.pdf.PdfRenderer
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.util.LruCache
import com.glossgraph.android.core.NormRect
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import java.io.File
import java.io.FileOutputStream
import java.security.MessageDigest
import kotlin.math.roundToInt

/**
 * Bounded LRU page-tile cache and native Android `PdfRenderer` pipeline.
 * Respects mobile memory budget (<= 128 MB) and executes all I/O and rasterization off the UI thread.
 */
class AndroidPdfRendererPool(
    private val context: Context,
    maxMemoryBytes: Int = 128 * 1024 * 1024
) {
    private val mutex = Mutex()
    private val tileCache = object : LruCache<String, Bitmap>(maxMemoryBytes) {
        override fun sizeOf(key: String, value: Bitmap): Int = value.allocationByteCount
    }

    suspend fun renderPage(
        docId: String,
        uri: Uri,
        pageIndex: Int,
        targetWidthPx: Int
    ): Bitmap? = withContext(Dispatchers.IO) {
        val cacheKey = "$docId:$pageIndex:$targetWidthPx"
        tileCache.get(cacheKey)?.let { return@withContext it }

        mutex.withLock {
            tileCache.get(cacheKey)?.let { return@withLock it }
            val pfd: ParcelFileDescriptor = context.contentResolver.openFileDescriptor(uri, "r")
                ?: return@withLock null
            pfd.use { descriptor ->
                PdfRenderer(descriptor).use { renderer ->
                    if (pageIndex !in 0 until renderer.pageCount) return@withLock null
                    renderer.openPage(pageIndex).use { page ->
                        val aspect = page.height.toFloat() / page.width.coerceAtLeast(1).toFloat()
                        val w = targetWidthPx.coerceIn(320, 2048)
                        val h = (w * aspect).roundToInt().coerceAtLeast(1)
                        val bitmap = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888)
                        Canvas(bitmap).drawColor(Color.WHITE)
                        page.render(bitmap, null, null, PdfRenderer.Page.RENDER_MODE_FOR_DISPLAY)
                        tileCache.put(cacheKey, bitmap)
                        bitmap
                    }
                }
            }
        }
    }

    suspend fun cropNormalizedRegion(
        source: Bitmap,
        rect: NormRect,
        blobsDir: File
    ): Pair<Bitmap, String> = withContext(Dispatchers.Default) {
        val x = (rect.x * source.width).roundToInt().coerceIn(0, source.width - 1)
        val y = (rect.y * source.height).roundToInt().coerceIn(0, source.height - 1)
        val w = (rect.width * source.width).roundToInt().coerceIn(1, source.width - x)
        val h = (rect.height * source.height).roundToInt().coerceIn(1, source.height - y)
        val cropped = Bitmap.createBitmap(source, x, y, w, h)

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

    fun evictDocument(docId: String) {
        val prefix = "$docId:"
        tileCache.snapshot().keys.filter { it.startsWith(prefix) }.forEach { tileCache.remove(it) }
    }
}
