package com.glossgraph.android.doc

import com.glossgraph.android.core.DocumentFormat
import java.io.File
import java.io.FileOutputStream
import java.io.InputStream
import java.net.URI
import kotlin.math.roundToInt
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

sealed interface LocalFileCopyResult {
    data class Success(val file: File, val byteCount: Long) : LocalFileCopyResult
    data class Failure(val reason: String, val cause: Throwable? = null) : LocalFileCopyResult
}

sealed interface LocalPdfPathValidation {
    data class Valid(val file: File, val byteCount: Long) : LocalPdfPathValidation
    data class Invalid(val reason: String) : LocalPdfPathValidation
}

/**
 * Pure JVM helper for Android 11+ SAF stream copying into app-private storage, atomic local persistence,
 * PDF magic-header validation, strict local file path checks, safe aspect-preserving bitmap sizing,
 * and coroutine serialization.
 */
object DocumentImportHelper {
    private const val COPY_BUFFER_BYTES = 32 * 1024
    private const val PDF_HEADER_SCAN_BYTES = 1024
    private val PDF_MAGIC_BYTES = byteArrayOf(0x25, 0x50, 0x44, 0x46, 0x2D) // "%PDF-"

    const val MIN_RENDER_WIDTH_PX = 360
    const val MAX_RENDER_WIDTH_PX = 2048
    const val MAX_RENDER_HEIGHT_PX = 3072
    const val RENDER_WIDTH_QUANTUM_PX = 64

    /**
     * Resolves a canonical lowercase file extension from the detected [DocumentFormat],
     * avoiding broken extensions when SAF display names contain dots (e.g. `"2026.12 论文"`).
     */
    fun resolveCanonicalExtension(
        format: DocumentFormat,
        extFromName: String,
        mimeType: String
    ): String {
        val cleanNameExt = extFromName.lowercase().replace(Regex("[^a-z0-9]"), "")
        return when (format) {
            DocumentFormat.Pdf -> "pdf"
            DocumentFormat.Markdown -> "md"
            DocumentFormat.PlainText -> "txt"
            DocumentFormat.Epub -> "epub"
            DocumentFormat.Image -> {
                if (cleanNameExt in setOf("png", "jpg", "jpeg", "webp")) {
                    cleanNameExt
                } else {
                    val mimeExt = mimeType.lowercase()
                        .substringAfter("image/", "")
                        .substringBefore(';')
                        .replace(Regex("[^a-z0-9]"), "")
                    when (mimeExt) {
                        "jpeg", "jpg" -> "jpg"
                        "webp" -> "webp"
                        else -> "png"
                    }
                }
            }
        }
    }

    /**
     * Checks whether [file] contains the `%PDF-` signature within its first 1024 bytes
     * (per PDF 1.7 specification §7.5.2), catching HTML error pages or corrupted downloads early.
     */
    fun hasPdfMagicHeader(file: File): Boolean {
        if (!file.exists() || !file.isFile || file.length() < PDF_MAGIC_BYTES.size) return false
        return runCatching {
            val buf = ByteArray(PDF_HEADER_SCAN_BYTES)
            val bytesRead = file.inputStream().use { it.read(buf) }
            if (bytesRead < PDF_MAGIC_BYTES.size) return@runCatching false
            val limit = bytesRead - PDF_MAGIC_BYTES.size
            for (i in 0..limit) {
                var matched = true
                for (j in PDF_MAGIC_BYTES.indices) {
                    if (buf[i + j] != PDF_MAGIC_BYTES[j]) {
                        matched = false
                        break
                    }
                }
                if (matched) return@runCatching true
            }
            false
        }.getOrDefault(false)
    }

    /**
     * Copies the full content of [openStream] into [targetFile] via a sibling `.tmp` file,
     * flushes and fsyncs the descriptor before closing, atomically moves it into place,
     * and verifies `targetFile.exists() && targetFile.length() > 0L`.
     *
     * Never silently falls back on error; deletes partial `.tmp` / target files on failure.
     */
    fun copyStreamToLocalFile(
        openStream: () -> InputStream?,
        targetFile: File
    ): LocalFileCopyResult {
        val parent = targetFile.parentFile
        if (parent != null && !parent.exists() && !parent.mkdirs()) {
            return LocalFileCopyResult.Failure("无法创建本地私有文档目录（${parent.name}）")
        }

        val tmpFile = File(
            parent ?: File("."),
            "${targetFile.name}.${System.nanoTime()}.tmp"
        )
        return try {
            val stream = openStream()
                ?: return LocalFileCopyResult.Failure("无法打开所选文件的读取流（文件可能不存在或 SAF 访问权限失效）")

            var copiedBytes = 0L
            stream.use { input ->
                FileOutputStream(tmpFile).use { output ->
                    val buffer = ByteArray(COPY_BUFFER_BYTES)
                    while (true) {
                        val read = input.read(buffer)
                        if (read < 0) break
                        if (read > 0) {
                            output.write(buffer, 0, read)
                            copiedBytes += read
                        }
                    }
                    output.flush()
                    runCatching { output.fd.sync() }
                }
            }

            if (!tmpFile.exists() || !tmpFile.isFile || tmpFile.length() <= 0L || copiedBytes <= 0L) {
                runCatching { tmpFile.delete() }
                return LocalFileCopyResult.Failure("所选文件内容为空（0 字节），无法导入")
            }

            if (targetFile.exists() && !targetFile.delete()) {
                runCatching { tmpFile.delete() }
                return LocalFileCopyResult.Failure("无法覆盖已存在的本地文档文件（${targetFile.name}）")
            }

            val moved = tmpFile.renameTo(targetFile)
            if (!moved) {
                tmpFile.inputStream().use { input ->
                    FileOutputStream(targetFile).use { output ->
                        input.copyTo(output, bufferSize = COPY_BUFFER_BYTES)
                        output.flush()
                        runCatching { output.fd.sync() }
                    }
                }
                runCatching { tmpFile.delete() }
            }

            if (!targetFile.exists() || !targetFile.isFile || targetFile.length() <= 0L) {
                runCatching { targetFile.delete() }
                return LocalFileCopyResult.Failure(
                    "本地文档落盘校验失败：文件不存在或长度为 0（${formatFileDiagnostic(targetFile.absolutePath)}）"
                )
            }

            LocalFileCopyResult.Success(file = targetFile, byteCount = targetFile.length())
        } catch (err: SecurityException) {
            runCatching { tmpFile.delete() }
            runCatching { targetFile.delete() }
            LocalFileCopyResult.Failure(
                reason = "没有读取所选文件的权限（SecurityException: ${err.message ?: "请重新选择文件授权"}）",
                cause = err
            )
        } catch (err: Throwable) {
            runCatching { tmpFile.delete() }
            runCatching { targetFile.delete() }
            LocalFileCopyResult.Failure(
                reason = "拷贝文档至本地工作区失败（${err.javaClass.simpleName}: ${err.message ?: "I/O 异常"}）",
                cause = err
            )
        }
    }

    /**
     * Validates that [filePath] points to a real, readable, non-empty local file.
     * Explicitly rejects `content://` URIs and non-existent SAF `uri.path` values so they can never
     * be handed directly to `PdfRenderer`.
     */
    fun validateLocalFilePath(filePath: String): LocalPdfPathValidation {
        val trimmed = filePath.trim()
        if (trimmed.isEmpty()) {
            return LocalPdfPathValidation.Invalid("文档本地路径为空，请重新导入")
        }
        if (trimmed.startsWith("content://", ignoreCase = true)) {
            return LocalPdfPathValidation.Invalid(
                "禁止直接向渲染器传入 content:// 路径，请重新导入以拷贝至应用私有目录（${formatFileDiagnostic(trimmed)}）"
            )
        }
        val normalizedPath = if (trimmed.startsWith("file://", ignoreCase = true)) {
            runCatching { URI(trimmed).path }.getOrNull()
                ?.takeIf { it.isNotBlank() }
                ?: trimmed.removePrefix("file://")
        } else {
            trimmed
        }
        val file = File(normalizedPath)
        if (!file.exists() || !file.isFile) {
            return LocalPdfPathValidation.Invalid(
                "本地文档文件不存在或已被移除，请重新导入（${formatFileDiagnostic(normalizedPath)}）"
            )
        }
        if (!file.canRead()) {
            return LocalPdfPathValidation.Invalid(
                "本地文档文件无读取权限，请重新导入（${formatFileDiagnostic(normalizedPath)}）"
            )
        }
        val size = file.length()
        if (size <= 0L) {
            return LocalPdfPathValidation.Invalid(
                "本地文档文件为空（0 字节），无法渲染（${formatFileDiagnostic(normalizedPath)}）"
            )
        }
        return LocalPdfPathValidation.Valid(file = file, byteCount = size)
    }

    /**
     * Quantizes viewport pixel width into 64px buckets within `[360, 2048]`
     * so minor viewport jitters reuse cached page bitmaps without re-rasterization.
     */
    fun sanitizeRenderWidthPx(targetWidthPx: Int): Int {
        val clamped = targetWidthPx.coerceIn(MIN_RENDER_WIDTH_PX, MAX_RENDER_WIDTH_PX)
        return ((clamped + RENDER_WIDTH_QUANTUM_PX - 1) / RENDER_WIDTH_QUANTUM_PX) * RENDER_WIDTH_QUANTUM_PX
    }

    /**
     * Computes a safe, strictly aspect-preserving bitmap `(widthPx, heightPx)` bounded by
     * `[maxWidthPx] x [maxHeightPx]` so ultra-tall PDF pages never stretch or overflow Android HWUI
     * / OpenGL texture limits on physical devices.
     */
    fun computeSafePageBitmapSize(
        pageWidth: Int,
        pageHeight: Int,
        targetWidthPx: Int,
        maxWidthPx: Int = MAX_RENDER_WIDTH_PX,
        maxHeightPx: Int = MAX_RENDER_HEIGHT_PX
    ): Pair<Int, Int> {
        val safePageW = pageWidth.coerceAtLeast(1).toFloat()
        val safePageH = pageHeight.coerceAtLeast(1).toFloat()
        val aspect = safePageH / safePageW
        val baseW = sanitizeRenderWidthPx(targetWidthPx).coerceIn(1, maxWidthPx.coerceAtLeast(1))
        val rawH = (baseW * aspect).roundToInt().coerceAtLeast(1)
        if (rawH <= maxHeightPx) {
            return baseW to rawH
        }
        val scaledW = (maxHeightPx.toFloat() / aspect).roundToInt().coerceIn(1, maxWidthPx.coerceAtLeast(1))
        return scaledW to maxHeightPx.coerceAtLeast(1)
    }

    /**
     * Produces a concise on-device file diagnostic summary (`file=..., exists=..., size=...B`)
     * for visible error placeholders without silent blank failures.
     */
    fun formatFileDiagnostic(filePath: String): String {
        val trimmed = filePath.trim()
        if (trimmed.isEmpty()) return "path=<empty>"
        if (trimmed.startsWith("content://", ignoreCase = true)) {
            val tail = trimmed.substringAfterLast('/').take(48)
            return "uri=content://…/$tail (非本地文件)"
        }
        val normalized = if (trimmed.startsWith("file://", ignoreCase = true)) {
            runCatching { URI(trimmed).path }.getOrNull() ?: trimmed.removePrefix("file://")
        } else {
            trimmed
        }
        val file = File(normalized)
        val exists = file.exists()
        val size = if (exists && file.isFile) file.length() else 0L
        return "file=${file.name.ifBlank { normalized.takeLast(48) }}, exists=$exists, size=${size}B"
    }
}

/**
 * Lightweight coroutine serializer backed by [Mutex] ensuring exclusive access
 * to non-thread-safe resources such as Android `PdfRenderer` (`openPage` / `render` / `close`).
 */
class SerializedPdfGate {
    private val mutex = Mutex()

    suspend fun <T> runExclusive(block: suspend () -> T): T = mutex.withLock { block() }

    fun tryRunExclusive(block: () -> Unit): Boolean {
        if (!mutex.tryLock()) return false
        return try {
            block()
            true
        } finally {
            mutex.unlock()
        }
    }
}
