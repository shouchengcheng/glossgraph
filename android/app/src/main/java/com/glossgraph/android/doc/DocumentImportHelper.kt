package com.glossgraph.android.doc

import java.io.File
import java.io.FileOutputStream
import java.io.InputStream
import java.net.URI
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
 * Pure JVM helper for SAF stream copying, atomic local persistence, path validation,
 * and coroutine serialization checks. Keeps file I/O invariants testable without Android instrumentation.
 */
object DocumentImportHelper {
    private const val COPY_BUFFER_BYTES = 32 * 1024
    const val MIN_RENDER_WIDTH_PX = 360
    const val MAX_RENDER_WIDTH_PX = 2048
    const val RENDER_WIDTH_QUANTUM_PX = 64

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
            return LocalFileCopyResult.Failure("无法创建本地文档目录：${parent.absolutePath}")
        }

        val tmpFile = File(
            parent ?: File("."),
            "${targetFile.name}.${System.nanoTime()}.tmp"
        )
        return try {
            val stream = openStream()
                ?: return LocalFileCopyResult.Failure("无法打开所选文件的输入流（文件可能不存在或访问权限失效）")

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
                return LocalFileCopyResult.Failure("无法覆盖已存在的本地文档文件：${targetFile.name}")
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
                return LocalFileCopyResult.Failure("本地文档落盘校验失败：文件不存在或长度为 0")
            }

            LocalFileCopyResult.Success(file = targetFile, byteCount = targetFile.length())
        } catch (err: SecurityException) {
            runCatching { tmpFile.delete() }
            runCatching { targetFile.delete() }
            LocalFileCopyResult.Failure(
                reason = "没有读取所选文件的权限：${err.message ?: "请重新选择文件授权"}",
                cause = err
            )
        } catch (err: Throwable) {
            runCatching { tmpFile.delete() }
            runCatching { targetFile.delete() }
            LocalFileCopyResult.Failure(
                reason = "拷贝文档至本地工作区失败：${err.message ?: err.javaClass.simpleName}",
                cause = err
            )
        }
    }

    /**
     * Validates that [filePath] points to a real, readable, non-empty local file.
     * Explicitly rejects `content://` URIs so they can never be handed directly to `PdfRenderer`.
     */
    fun validateLocalFilePath(filePath: String): LocalPdfPathValidation {
        val trimmed = filePath.trim()
        if (trimmed.isEmpty()) {
            return LocalPdfPathValidation.Invalid("文档本地路径为空，请重新导入")
        }
        if (trimmed.startsWith("content://", ignoreCase = true)) {
            return LocalPdfPathValidation.Invalid(
                "禁止直接向渲染器传入 content:// 路径，请重新导入以拷贝至本地工作区"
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
            return LocalPdfPathValidation.Invalid("本地文档文件不存在（${file.name}），可能已被移除，请重新导入")
        }
        if (!file.canRead()) {
            return LocalPdfPathValidation.Invalid("本地文档文件不可读（${file.name}），请重新导入")
        }
        val size = file.length()
        if (size <= 0L) {
            return LocalPdfPathValidation.Invalid("本地文档文件为空（0 字节），无法渲染")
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
