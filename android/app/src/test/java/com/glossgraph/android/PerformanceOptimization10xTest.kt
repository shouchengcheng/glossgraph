package com.glossgraph.android

import com.glossgraph.android.data.DatabasePragmaConfig
import com.glossgraph.android.doc.PdfRenderStage
import com.glossgraph.android.doc.PdfSlidingWindowPolicy
import com.glossgraph.android.ui.mindmap.CameraTransform
import com.glossgraph.android.ui.mindmap.RegionTextureDecodePolicy
import com.glossgraph.android.ui.mindmap.SpatialNodeEntry
import com.glossgraph.android.ui.mindmap.UniformGridSpatialIndex
import com.glossgraph.android.ui.mindmap.WorldRect
import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class PerformanceOptimization10xTest {

    @Test
    fun pdfSlidingWindowKeepsExactlyThreePagesAroundCenterAndEvictsOthers() {
        assertEquals(0..1, PdfSlidingWindowPolicy.computeWindowRange(centerPage = 0, totalPages = 10))
        assertEquals(4..6, PdfSlidingWindowPolicy.computeWindowRange(centerPage = 5, totalPages = 10))
        assertEquals(8..9, PdfSlidingWindowPolicy.computeWindowRange(centerPage = 9, totalPages = 10))
        assertEquals(0..0, PdfSlidingWindowPolicy.computeWindowRange(centerPage = 0, totalPages = 1))
        assertTrue(PdfSlidingWindowPolicy.computeWindowRange(centerPage = 0, totalPages = 0).isEmpty())

        val cached = listOf(0, 1, 2, 3, 4, 5, 6, 7, 8)
        val evicted = PdfSlidingWindowPolicy.computeEvictablePages(
            cachedPages = cached,
            centerPage = 5,
            totalPages = 10
        )
        assertEquals(listOf(0, 1, 2, 3, 7, 8), evicted)
    }

    @Test
    fun pdfProgressiveSizingAndRgb565MemoryStayStrictlyWithin20MbBudget() {
        val (previewW, previewH) = PdfSlidingWindowPolicy.computeProgressiveBitmapSize(
            pageWidthPt = 595,
            pageHeightPt = 842,
            viewportWidthPx = 1080,
            stage = PdfRenderStage.Preview04x
        )
        val (hdW, hdH) = PdfSlidingWindowPolicy.computeProgressiveBitmapSize(
            pageWidthPt = 595,
            pageHeightPt = 842,
            viewportWidthPx = 1080,
            stage = PdfRenderStage.FullHd
        )

        assertTrue("Preview width ($previewW) should be <= 45% of HD width ($hdW)", previewW <= (hdW * 0.45f))
        val previewPixels = previewW.toLong() * previewH.toLong()
        val hdPixels = hdW.toLong() * hdH.toLong()
        assertTrue(
            "Preview pixel area ($previewPixels) should be <= 20% of HD pixel area ($hdPixels)",
            previewPixels * 5L <= hdPixels
        )

        // Base viewport width is strictly capped at 1440px even on 4K displays
        val cappedWidth = PdfSlidingWindowPolicy.computeProgressiveWidthPx(
            viewportWidthPx = 3840,
            stage = PdfRenderStage.FullHd
        )
        assertTrue("FullHd width ($cappedWidth) must not exceed 1440px", cappedWidth <= PdfSlidingWindowPolicy.MAX_VIEWPORT_BASE_WIDTH_PX)

        // RGB_565 uses exactly 50% of ARGB_8888 bytes and 3 pages fit comfortably under 20 MB cap
        val singlePageRgb565 = PdfSlidingWindowPolicy.estimateRgb565Bytes(hdW, hdH)
        val singlePageArgb8888 = PdfSlidingWindowPolicy.estimateArgb8888Bytes(hdW, hdH)
        assertEquals(singlePageArgb8888 / 2L, singlePageRgb565)
        assertTrue(
            "3-page RGB_565 window (${singlePageRgb565 * 3L}) must fit inside 20MB hard cap",
            singlePageRgb565 * 3L < PdfSlidingWindowPolicy.PDF_LRU_MAX_BYTES.toLong()
        )
        assertEquals(20 * 1024 * 1024, PdfSlidingWindowPolicy.PDF_LRU_MAX_BYTES)
        assertEquals(80L, PdfSlidingWindowPolicy.HD_SETTLE_DELAY_MS)
    }

    @Test
    fun regionTextureDecodePolicyDownsamplesAndShrinksMemoryOver10x() {
        assertEquals(1, RegionTextureDecodePolicy.calculateInSampleSize(360, 240))
        assertEquals(1, RegionTextureDecodePolicy.calculateInSampleSize(480, 320))
        assertEquals(2, RegionTextureDecodePolicy.calculateInSampleSize(960, 540))
        assertEquals(4, RegionTextureDecodePolicy.calculateInSampleSize(1920, 1080))
        assertEquals(8, RegionTextureDecodePolicy.calculateInSampleSize(3840, 2160))

        val (dstW, dstH) = RegionTextureDecodePolicy.computeBoundedTargetSize(1920, 1080)
        assertEquals(480, dstW)
        assertEquals(270, dstH)

        val rawArgbBytes = 1920L * 1080L * 4L
        val compactRgb565Bytes = RegionTextureDecodePolicy.estimateRgb565Bytes(dstW, dstH).toLong()
        assertTrue(
            "Downsampled RGB_565 texture ($compactRgb565Bytes B) should be >10x smaller than raw ARGB_8888 ($rawArgbBytes B)",
            rawArgbBytes / compactRgb565Bytes >= 10L
        )
    }

    @Test
    fun residencyWorldRectExpandsViewportByHalfScreenMargin() {
        val camera = CameraTransform(offsetX = 100f, offsetY = 50f, scale = 1.0f)
        val rect = RegionTextureDecodePolicy.computeResidencyWorldRect(
            camera = camera,
            viewportWidthPx = 1000f,
            viewportHeightPx = 800f,
            screenMarginFactor = 0.5f
        )
        // Visible world X is [-100, 900]; +/- 500px margin => [-600, 1400]
        assertEquals(-600f, rect.left, 0.01f)
        assertEquals(1400f, rect.right, 0.01f)
        // Visible world Y is [-50, 750]; +/- 400px margin => [-450, 1150]
        assertEquals(-450f, rect.top, 0.01f)
        assertEquals(1150f, rect.bottom, 0.01f)

        // Zooming in 2x halves the world-space residency span
        val zoomedRect = RegionTextureDecodePolicy.computeResidencyWorldRect(
            camera = CameraTransform(offsetX = 0f, offsetY = 0f, scale = 2.0f),
            viewportWidthPx = 1000f,
            viewportHeightPx = 800f,
            screenMarginFactor = 0.5f
        )
        assertEquals(-250f, zoomedRect.left, 0.01f)
        assertEquals(750f, zoomedRect.right, 0.01f)
        assertEquals(-200f, zoomedRect.top, 0.01f)
        assertEquals(600f, zoomedRect.bottom, 0.01f)
    }

    @Test
    fun uniformGridSpatialIndexMatchesBruteForceOn1000NodesWithoutDuplicates() {
        val entries = mutableListOf<SpatialNodeEntry>()
        for (i in 0 until 1000) {
            val col = i % 40
            val row = i / 40
            val x = (col - 20) * 320f
            val y = (row - 12) * 240f
            // Mix standard cards and wide multi-cell cards
            val w = if (i % 17 == 0) 900f else 260f
            val h = if (i % 23 == 0) 680f else 170f
            entries.add(SpatialNodeEntry(id = "node-$i", left = x, top = y, right = x + w, bottom = y + h))
        }

        val index = UniformGridSpatialIndex.fromEntries(entries, cellSize = 512f)
        assertEquals(1000, index.size)

        val testViewports = listOf(
            WorldRect(-800f, -600f, 800f, 600f),
            WorldRect(2000f, 1000f, 3400f, 2200f),
            WorldRect(-6500f, -3000f, -5200f, -1800f),
            WorldRect(-20000f, -20000f, 20000f, 20000f), // triggers zoomed-out direct scan guard
            WorldRect(99000f, 99000f, 100000f, 100000f)  // completely empty region
        )

        for (vp in testViewports) {
            val expected = entries.filter { it.intersects(vp) }.map { it.id }.toSet()
            val actual = index.queryRect(vp)
            assertEquals("Spatial index query mismatch for viewport $vp", expected, actual)
            val actualEntries = index.queryEntries(vp)
            assertEquals(expected.size, actualEntries.size)
        }
    }

    @Test
    fun uniformGridSpatialIndexSupportsPointHitTestUpsertAndCleanRemoval() {
        val index = UniformGridSpatialIndex(cellSize = 256f)
        val n1 = SpatialNodeEntry("n1", 0f, 0f, 300f, 200f)
        val n2 = SpatialNodeEntry("n2", 120f, 80f, 400f, 260f)
        index.upsert(n1)
        index.upsert(n2)

        // Overlap region returns topmost (last inserted) node
        assertEquals("n2", index.hitTest(150f, 100f))
        assertEquals(listOf("n2", "n1"), index.hitTestAll(150f, 100f))
        // Non-overlap region of n1
        assertEquals("n1", index.hitTest(20f, 20f))
        // Empty space
        assertNull(index.hitTest(900f, 900f))

        // Move n1 across cells and verify old position no longer hits
        index.upsert(SpatialNodeEntry("n1", 1000f, 1000f, 1260f, 1180f))
        assertNull(index.hitTest(20f, 20f))
        assertEquals("n1", index.hitTest(1100f, 1050f))

        // Removing all entries frees all grid cell buckets
        assertTrue(index.remove("n1"))
        assertTrue(index.remove("n2"))
        assertFalse(index.remove("n2"))
        assertEquals(0, index.size)
        assertEquals(0, index.cellCount)
    }

    @Test
    fun databasePragmaConfigAndMigration4To5EnforceWalNormalMemoryAndCompositeIndex() {
        assertEquals(5, DatabasePragmaConfig.SCHEMA_VERSION)
        assertTrue(DatabasePragmaConfig.ON_OPEN_EXEC_PRAGMAS.contains("PRAGMA synchronous = NORMAL"))
        assertTrue(DatabasePragmaConfig.ON_OPEN_EXEC_PRAGMAS.contains("PRAGMA temp_store = MEMORY"))
        assertTrue(DatabasePragmaConfig.ON_OPEN_EXEC_PRAGMAS.contains("PRAGMA foreign_keys = ON"))
        assertTrue(DatabasePragmaConfig.ON_OPEN_QUERY_PRAGMAS.contains("PRAGMA busy_timeout = 5000"))

        val sql = DatabasePragmaConfig.MIGRATION_4_5_SQL
        assertTrue(sql.contains("CREATE INDEX IF NOT EXISTS"))
        assertTrue(sql.contains("index_mindmap_nodes_parent_id_order_index"))
        assertTrue(sql.contains("ON mindmap_nodes(parent_id, order_index)"))
    }

    @Test
    fun sourceArchitectureContractsHoldAcrossAndroidModules() {
        fun locateAndroidMainSource(relPath: String): File {
            val candidates = listOf(
                File("src/main/java/com/glossgraph/android/$relPath"),
                File("app/src/main/java/com/glossgraph/android/$relPath"),
                File("android/app/src/main/java/com/glossgraph/android/$relPath")
            )
            return candidates.firstOrNull { it.exists() }
                ?: error("Could not locate Android source $relPath")
        }

        val mainActivity = locateAndroidMainSource("MainActivity.kt").readText()
        assertTrue("MainActivity must override onTrimMemory", mainActivity.contains("override fun onTrimMemory"))
        assertTrue("MainActivity must override onLowMemory", mainActivity.contains("override fun onLowMemory"))

        val viewModel = locateAndroidMainSource("GlossViewModel.kt").readText()
        assertFalse("Legacy 128MB pageImageLruCache must be removed", viewModel.contains("pageImageLruCache"))
        assertFalse("Legacy 128MB PAGE_IMAGE_LRU_MAX_BYTES must be removed", viewModel.contains("PAGE_IMAGE_LRU_MAX_BYTES"))
        assertFalse("ViewModel must not eagerly open DB on main thread", viewModel.contains("private val db = GlossGraphDatabase.open"))
        assertTrue("ViewModel must expose onTrimMemory", viewModel.contains("fun onTrimMemory("))
        assertTrue("ViewModel must expose onVisiblePdfPageChanged", viewModel.contains("fun onVisiblePdfPageChanged("))

        val mindMapCanvas = locateAndroidMainSource("ui/MindMapCanvas.kt").readText()
        assertTrue("MindMapCanvas must use UniformGridSpatialIndex", mindMapCanvas.contains("UniformGridSpatialIndex"))
        assertTrue("MindMapCanvas must use batched drawPoints for dot grid", mindMapCanvas.contains("drawPoints("))
        assertTrue("MindMapCanvas must enforce viewport texture residency", mindMapCanvas.contains("textureCache.retainOnly("))
        assertFalse("MindMapCanvas must not call raw BitmapFactory.decodeFile", mindMapCanvas.contains("BitmapFactory.decodeFile"))

        val inspector = locateAndroidMainSource("ui/workspace/WorkspaceInspectorPanel.kt").readText()
        assertTrue("WorkspaceInspectorPanel must decode downsampled textures", inspector.contains("decodeDownsampledBitmap("))
        assertFalse("WorkspaceInspectorPanel must not call raw BitmapFactory.decodeFile", inspector.contains("BitmapFactory.decodeFile"))
    }
}
