package com.glossgraph.android

import com.glossgraph.android.core.*
import com.glossgraph.android.data.RegionAssetStore
import com.glossgraph.android.data.RegionPersistRequest
import com.glossgraph.android.data.VaultPaths
import com.glossgraph.android.graph.*
import java.io.File
import java.io.IOException
import java.nio.file.Files
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReference
import org.junit.Assert.*
import org.junit.Test

class RegionResizeAndAssetStoreTest {

    @Test
    fun hitTestEnforcesStrictZOrderCornerOverBodyOverScroll() {
        val rect = NormRect(0.20f, 0.20f, 0.40f, 0.30f)
        val pageW = 1000f
        val pageH = 1000f
        val handleRadius = 48f // >= 48dp invisible touch target diameter (radius 48px at 2x)

        // Near TopLeft corner even slightly inside the body -> corner handle MUST win
        assertEquals(
            RegionGestureTarget.TopLeft,
            RegionGeometry.hitTestRegionBox(215f, 215f, rect, pageW, pageH, handleRadius)
        )
        // Slightly outside BottomRight corner within 48dp invisible hit zone -> BottomRight wins
        assertEquals(
            RegionGestureTarget.BottomRight,
            RegionGeometry.hitTestRegionBox(635f, 535f, rect, pageW, pageH, handleRadius)
        )
        // Center of box away from corners -> Body move wins
        assertEquals(
            RegionGestureTarget.Body,
            RegionGeometry.hitTestRegionBox(400f, 350f, rect, pageW, pageH, handleRadius)
        )
        // Outside box and outside corner zones -> None (passes through to document scroll)
        assertEquals(
            RegionGestureTarget.None,
            RegionGeometry.hitTestRegionBox(50f, 50f, rect, pageW, pageH, handleRadius)
        )
    }

    @Test
    fun moveAndResizeClampToUnitPageAndEnforceMin24DpSize() {
        val initial = NormRect(0.20f, 0.25f, 0.30f, 0.20f)
        // Move far past bottom-right -> clamped to [0, 1] with exact preserved size
        val movedMax = RegionGeometry.moveRegionRect(initial, 5.0f, 5.0f)
        assertEquals(0.70f, movedMax.x, 1e-4f)
        assertEquals(0.80f, movedMax.y, 1e-4f)
        assertEquals(0.30f, movedMax.width, 1e-4f)
        assertEquals(0.20f, movedMax.height, 1e-4f)

        // Move far past top-left -> clamped to (0, 0)
        val movedMin = RegionGeometry.moveRegionRect(initial, -5.0f, -5.0f)
        assertEquals(0f, movedMin.x, 1e-4f)
        assertEquals(0f, movedMin.y, 1e-4f)

        // Minimum size >= 24dp on a 480dp x 640dp page -> minNormW = 0.05, minNormH = 0.0375
        val (minW, minH) = RegionGeometry.computeMinNormalizedSize(480f, 640f, 24f)
        val shrunk = RegionGeometry.resizeRegionRect(
            rect = initial,
            handle = RegionGestureTarget.BottomRight,
            deltaNormX = -1.0f,
            deltaNormY = -1.0f,
            minNormWidth = minW,
            minNormHeight = minH
        )
        assertTrue(shrunk.width >= minW - 1e-5f)
        assertTrue(shrunk.height >= minH - 1e-5f)
        assertTrue(shrunk.x >= 0f && shrunk.y >= 0f)
        assertTrue(shrunk.x + shrunk.width <= 1f + 1e-5f)
        assertTrue(shrunk.y + shrunk.height <= 1f + 1e-5f)
    }

    @Test
    fun serialAssetStoreCoalescesRapidUpdatesAtomicallyReplacesAndDeletesOldFile() {
        val tempDir = Files.createTempDirectory("gloss-asset-store-coalesce").toFile()
        val vault = VaultPaths(tempDir)
        vault.ensureDirectories()
        val store = RegionAssetStore(vault)

        try {
            // Seed initial v0 image
            val oldFile = vault.assetFileForHash("crd_1_v0")
            oldFile.writeBytes(byteArrayOf(1, 2, 3, 4))
            assertTrue(oldFile.exists())

            val gate = CountDownLatch(1)
            val dbWrites = AtomicInteger(0)
            val finalCommittedHash = AtomicReference<String?>(null)
            val done = CountDownLatch(1)

            // Block serial worker with rev1 while rev2 and rev3 arrive for the same card
            store.enqueueRegionUpdate(
                RegionPersistRequest(
                    cardId = "crd-1",
                    anchorId = "anc-1",
                    normRect = NormRect(0.1f, 0.1f, 0.3f, 0.2f),
                    rev = store.nextRevision(),
                    previousNormRect = NormRect(0.1f, 0.1f, 0.2f, 0.2f),
                    previousBlobHash = "crd_1_v0",
                    encodePng = { out ->
                        gate.await(2, TimeUnit.SECONDS)
                        out.write(byteArrayOf(10, 20, 30))
                    },
                    persistDbTransaction = { dbWrites.incrementAndGet() }
                )
            )
            // Rev 2 (should be coalesced away by rev 3 before executing)
            val rev2 = store.nextRevision()
            store.enqueueRegionUpdate(
                RegionPersistRequest(
                    cardId = "crd-1",
                    anchorId = "anc-1",
                    normRect = NormRect(0.1f, 0.1f, 0.4f, 0.3f),
                    rev = rev2,
                    previousNormRect = NormRect(0.1f, 0.1f, 0.3f, 0.2f),
                    previousBlobHash = "crd_1_v1",
                    encodePng = { out -> out.write(byteArrayOf(21, 22)) },
                    persistDbTransaction = { dbWrites.incrementAndGet() }
                )
            )
            // Rev 3 (latest revision wins)
            val rev3 = store.nextRevision()
            store.enqueueRegionUpdate(
                RegionPersistRequest(
                    cardId = "crd-1",
                    anchorId = "anc-1",
                    normRect = NormRect(0.1f, 0.1f, 0.5f, 0.4f),
                    rev = rev3,
                    previousNormRect = NormRect(0.1f, 0.1f, 0.3f, 0.2f),
                    previousBlobHash = "crd_1_v1",
                    encodePng = { out -> out.write(byteArrayOf(31, 32, 33, 34)) },
                    persistDbTransaction = { dbWrites.incrementAndGet() },
                    onCommitted = { hash, _ ->
                        finalCommittedHash.set(hash)
                        done.countDown()
                    }
                )
            )
            gate.countDown()
            assertTrue("Expected rev3 commit", done.await(3, TimeUnit.SECONDS))

            assertEquals("crd-1_v$rev3", finalCommittedHash.get())
            assertTrue("Newest versioned PNG must exist", vault.assetFileForHash("crd-1_v$rev3").exists())
            assertFalse("Coalesced intermediate rev2 PNG must NOT exist", vault.assetFileForHash("crd-1_v$rev2").exists())
            assertFalse("Leftover .tmp must not remain", vault.assetsDir.listFiles().orEmpty().any { it.name.endsWith(".tmp") })
            assertTrue("Only rev1 (already running) + rev3 (coalesced) should write DB", dbWrites.get() <= 2)
        } finally {
            store.shutdown()
            tempDir.deleteRecursively()
        }
    }

    @Test
    fun failedDbTransactionRollsBackWithoutDeletingPreviousImageAndCleansTmp() {
        val tempDir = Files.createTempDirectory("gloss-asset-store-rollback").toFile()
        val vault = VaultPaths(tempDir)
        vault.ensureDirectories()
        val store = RegionAssetStore(vault)

        try {
            val prevFile = vault.assetFileForHash("crd-2_v1")
            prevFile.writeBytes(byteArrayOf(9, 8, 7))
            val rolledBack = AtomicBoolean(false)
            val latch = CountDownLatch(1)

            val rev = store.nextRevision()
            store.enqueueRegionUpdate(
                RegionPersistRequest(
                    cardId = "crd-2",
                    anchorId = "anc-2",
                    normRect = NormRect(0.1f, 0.1f, 0.6f, 0.4f),
                    rev = rev,
                    previousNormRect = NormRect(0.1f, 0.1f, 0.3f, 0.2f),
                    previousBlobHash = "crd-2_v1",
                    encodePng = { out -> out.write(byteArrayOf(42, 43, 44)) },
                    persistDbTransaction = { throw IOException("SQLite disk full") },
                    onFailureRollback = { rect, hash, _ ->
                        assertEquals("crd-2_v1", hash)
                        assertEquals(0.3f, rect.width, 1e-4f)
                        rolledBack.set(true)
                        latch.countDown()
                    }
                )
            )
            assertTrue(latch.await(3, TimeUnit.SECONDS))
            assertTrue(rolledBack.get())
            assertTrue("Previous committed image MUST stay intact on DB rollback", prevFile.exists())
            assertFalse("Failed target file must be removed", vault.assetFileForHash("crd-2_v$rev").exists())
        } finally {
            store.shutdown()
            tempDir.deleteRecursively()
        }
    }

    @Test
    fun startupCleanupAndCardDeletionPurgeOrphansTempsAndTextures() {
        val tempDir = Files.createTempDirectory("gloss-asset-store-cleanup").toFile()
        val vault = VaultPaths(tempDir)
        vault.ensureDirectories()
        val store = RegionAssetStore(vault)

        try {
            File(vault.assetsDir, "active_v1.png").writeBytes(byteArrayOf(1, 2))
            File(vault.assetsDir, "orphan_v9.png").writeBytes(byteArrayOf(3, 4))
            File(vault.assetsDir, "crashed_v2.png.tmp").writeBytes(byteArrayOf(5, 6))

            val report = store.enqueueStartupCleanup(setOf("active_v1")).get(3, TimeUnit.SECONDS)
            assertEquals(listOf("crashed_v2.png.tmp"), report.deletedTempFiles)
            assertEquals(listOf("orphan_v9.png"), report.deletedOrphanImages)
            assertTrue(File(vault.assetsDir, "active_v1.png").exists())

            val evicted = mutableListOf<String>()
            store.enqueueCardAssetDeletion("crd-active", listOf("active_v1")) { evicted.add(it) }
                .get(3, TimeUnit.SECONDS)
            assertEquals(listOf("active_v1"), evicted)
            assertFalse(File(vault.assetsDir, "active_v1.png").exists())
        } finally {
            store.shutdown()
            tempDir.deleteRecursively()
        }
    }

    @Test
    fun resolveLocalOverlapAfterResizePushesCollidingSiblingDownWithoutMovingUnrelatedBranch() {
        val engine = WorkspaceEngine()
        val doc = Document("d1", "Doc", "/d1.pdf", "d1.pdf", DocumentFormat.Pdf, 2, DocumentFingerprint(10, "h"), 0)
        engine.registerDocument(doc)
        val (_, nRoot) = engine.createRegionExcerpt("d1", 0, NormRect(0.1f, 0.1f, 0.4f, 0.2f), "h1", mindMap = MindMapInsertSpec(null, 0f, 0f))
        val (_, nTop) = engine.createRegionExcerpt("d1", 0, NormRect(0.1f, 0.1f, 0.4f, 0.2f), "h2", mindMap = MindMapInsertSpec(nRoot!!.id, 300f, 0f))
        val (_, nSiblingBelow) = engine.createRegionExcerpt("d1", 0, NormRect(0.1f, 0.1f, 0.4f, 0.2f), "h3", mindMap = MindMapInsertSpec(nRoot.id, 300f, 200f))
        val (_, nFarBranch) = engine.createRegionExcerpt("d1", 0, NormRect(0.1f, 0.1f, 0.4f, 0.2f), "h4", mindMap = MindMapInsertSpec(null, 900f, 40f))

        // Simulate nTop growing tall (height 260f) so it collides with nSiblingBelow at y = 200f
        val sizes = mapOf(
            nRoot.id to NodeSize(220f, 160f),
            nTop!!.id to NodeSize(244f, 260f),
            nSiblingBelow!!.id to NodeSize(244f, 150f),
            nFarBranch!!.id to NodeSize(244f, 150f)
        )
        val moved = resolveLocalOverlapAfterResize(engine.snapshot, nTop.id, LayoutConfig(verticalGap = 24f), sizes)
        val movedMap = moved.associate { it.first to (it.second to it.third) }

        assertTrue("Sibling below resized card must be pushed down", movedMap.containsKey(nSiblingBelow.id))
        assertTrue(movedMap.getValue(nSiblingBelow.id).second >= 260f + 24f - 0.1f)
        assertFalse("Unrelated far branch must keep manual coordinates", movedMap.containsKey(nFarBranch.id))
    }
}
