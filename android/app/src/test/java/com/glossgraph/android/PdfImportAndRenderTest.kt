package com.glossgraph.android

import com.glossgraph.android.doc.DocumentImportHelper
import com.glossgraph.android.doc.LocalFileCopyResult
import com.glossgraph.android.doc.LocalPdfPathValidation
import com.glossgraph.android.doc.SerializedPdfGate
import com.glossgraph.android.ui.document.ReaderViewportRules
import java.io.ByteArrayInputStream
import java.io.File
import java.io.IOException
import java.io.InputStream
import java.nio.file.Files
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.delay
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

class PdfImportAndRenderTest {
    private lateinit var tempDir: File

    @Before
    fun setUp() {
        tempDir = Files.createTempDirectory("glossgraph-pdf-import-test").toFile()
    }

    @After
    fun tearDown() {
        tempDir.deleteRecursively()
    }

    @Test
    fun copyStreamToLocalFileCopiesFullBytesAndVerifiesNonEmptyFile() {
        val payload = ("%PDF-1.4\n1 0 obj << /Type /Catalog >> endobj\n" + "A".repeat(40_000)).toByteArray()
        val docsDir = File(tempDir, "documents")
        val target = File(docsDir, "doc-sample.pdf")

        val result = DocumentImportHelper.copyStreamToLocalFile(
            openStream = { ByteArrayInputStream(payload) },
            targetFile = target
        )

        assertTrue("Expected Success, got $result", result is LocalFileCopyResult.Success)
        val success = result as LocalFileCopyResult.Success
        assertEquals(payload.size.toLong(), success.byteCount)
        assertTrue(target.exists() && target.length() == payload.size.toLong())
        assertArrayEquals(payload, target.readBytes())

        val leftoverTmp = docsDir.listFiles()?.filter { it.name.endsWith(".tmp") }.orEmpty()
        assertTrue("No temporary .tmp files should remain after copy", leftoverTmp.isEmpty())
    }

    @Test
    fun copyStreamToLocalFileRejectsNullAndEmptyStreamsWithoutResidue() {
        val docsDir = File(tempDir, "documents")
        val nullTarget = File(docsDir, "doc-null.pdf")
        val nullResult = DocumentImportHelper.copyStreamToLocalFile(
            openStream = { null },
            targetFile = nullTarget
        )
        assertTrue(nullResult is LocalFileCopyResult.Failure)
        assertFalse(nullTarget.exists())

        val emptyTarget = File(docsDir, "doc-empty.pdf")
        val emptyResult = DocumentImportHelper.copyStreamToLocalFile(
            openStream = { ByteArrayInputStream(ByteArray(0)) },
            targetFile = emptyTarget
        )
        assertTrue(emptyResult is LocalFileCopyResult.Failure)
        assertTrue((emptyResult as LocalFileCopyResult.Failure).reason.contains("0 字节"))
        assertFalse(emptyTarget.exists())
        val leftoverTmp = docsDir.listFiles()?.filter { it.name.endsWith(".tmp") }.orEmpty()
        assertTrue(leftoverTmp.isEmpty())
    }

    @Test
    fun copyStreamToLocalFileCleansUpPartialFileWhenStreamFailsMidCopy() {
        val docsDir = File(tempDir, "documents")
        val target = File(docsDir, "doc-broken.pdf")
        val failingStream = object : InputStream() {
            private var emitted = 0
            override fun read(): Int = throw UnsupportedOperationException()
            override fun read(b: ByteArray, off: Int, len: Int): Int {
                if (emitted == 0) {
                    val count = minOf(len, 1024)
                    for (i in 0 until count) b[off + i] = 0x25
                    emitted += count
                    return count
                }
                throw IOException("SAF pipe interrupted")
            }
        }

        val result = DocumentImportHelper.copyStreamToLocalFile(
            openStream = { failingStream },
            targetFile = target
        )

        assertTrue(result is LocalFileCopyResult.Failure)
        assertTrue((result as LocalFileCopyResult.Failure).reason.contains("SAF pipe interrupted"))
        assertFalse("Partial target file must be cleaned up", target.exists())
        val leftoverTmp = docsDir.listFiles()?.filter { it.name.endsWith(".tmp") }.orEmpty()
        assertTrue("Temporary .tmp file must be cleaned up on IO failure", leftoverTmp.isEmpty())
    }

    @Test
    fun copyStreamToLocalFileSurfacesSecurityExceptionExplicitly() {
        val target = File(tempDir, "documents/doc-denied.pdf")
        val result = DocumentImportHelper.copyStreamToLocalFile(
            openStream = { throw SecurityException("URI permission revoked") },
            targetFile = target
        )

        assertTrue(result is LocalFileCopyResult.Failure)
        val failure = result as LocalFileCopyResult.Failure
        assertTrue(failure.cause is SecurityException)
        assertTrue(failure.reason.contains("权限"))
        assertFalse(target.exists())
    }

    @Test
    fun validateLocalFilePathRejectsContentUriMissingAndEmptyFiles() {
        val contentValidation = DocumentImportHelper.validateLocalFilePath(
            "content://com.android.providers.downloads.documents/document/42"
        )
        assertTrue(contentValidation is LocalPdfPathValidation.Invalid)
        assertTrue((contentValidation as LocalPdfPathValidation.Invalid).reason.contains("content://"))

        assertTrue(DocumentImportHelper.validateLocalFilePath("   ") is LocalPdfPathValidation.Invalid)

        val missing = File(tempDir, "missing.pdf")
        assertTrue(DocumentImportHelper.validateLocalFilePath(missing.absolutePath) is LocalPdfPathValidation.Invalid)

        val zeroByte = File(tempDir, "empty.pdf").apply { createNewFile() }
        assertTrue(DocumentImportHelper.validateLocalFilePath(zeroByte.absolutePath) is LocalPdfPathValidation.Invalid)

        val validFile = File(tempDir, "ok.pdf").apply { writeBytes("%PDF-1.4\n%%EOF".toByteArray()) }
        val validResult = DocumentImportHelper.validateLocalFilePath(validFile.absolutePath)
        assertTrue(validResult is LocalPdfPathValidation.Valid)
        assertEquals(validFile.length(), (validResult as LocalPdfPathValidation.Valid).byteCount)

        val fileSchemeResult = DocumentImportHelper.validateLocalFilePath(validFile.toURI().toString())
        assertTrue(fileSchemeResult is LocalPdfPathValidation.Valid)
    }

    @Test
    fun sanitizeRenderWidthPxQuantizesAndClampsToSafeBounds() {
        assertEquals(384, DocumentImportHelper.sanitizeRenderWidthPx(100))
        assertEquals(1088, DocumentImportHelper.sanitizeRenderWidthPx(1080))
        assertEquals(2048, DocumentImportHelper.sanitizeRenderWidthPx(3200))
    }

    @Test
    fun readerViewportRulesTriggersImmediatelyOnceWidthPositiveAndDefersDuringDrag() {
        // Initial width 0 waits cleanly without starting render
        assertEquals(0, ReaderViewportRules.resolveStableRenderWidthPx(0, 0, suspendPdfRerender = false))

        // First positive width triggers immediate first-screen render
        assertEquals(1080, ReaderViewportRules.resolveStableRenderWidthPx(0, 1080, suspendPdfRerender = false))

        // Small non-animating window still triggers instead of staying blank forever
        assertEquals(96, ReaderViewportRules.resolveStableRenderWidthPx(0, 96, suspendPdfRerender = false))

        // Tiny mid-animation sliver (<120px) waits, then fires once wide enough or settled
        assertEquals(0, ReaderViewportRules.resolveStableRenderWidthPx(0, 48, suspendPdfRerender = true))
        assertEquals(320, ReaderViewportRules.resolveStableRenderWidthPx(0, 320, suspendPdfRerender = true))

        // During active split divider drag, existing render width stays stable; updates once drag ends
        assertEquals(720, ReaderViewportRules.resolveStableRenderWidthPx(720, 640, suspendPdfRerender = true))
        assertEquals(640, ReaderViewportRules.resolveStableRenderWidthPx(720, 640, suspendPdfRerender = false))
    }

    @Test
    fun serializedPdfGatePreventsConcurrentOverlapAcrossParallelPageRequests() = runBlocking {
        val gate = SerializedPdfGate()
        val inFlight = AtomicInteger(0)
        val maxObservedConcurrency = AtomicInteger(0)

        val completedPages = (0 until 12).map { pageIdx ->
            async(Dispatchers.Default) {
                gate.runExclusive {
                    val active = inFlight.incrementAndGet()
                    maxObservedConcurrency.accumulateAndGet(active) { prev, cur ->
                        if (cur > prev) cur else prev
                    }
                    delay(5)
                    inFlight.decrementAndGet()
                    pageIdx
                }
            }
        }.awaitAll()

        assertEquals(1, maxObservedConcurrency.get())
        assertEquals((0 until 12).toList(), completedPages)
    }
}
