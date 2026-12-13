package com.glossgraph.android

import com.glossgraph.android.core.*
import com.glossgraph.android.graph.*
import org.junit.Assert.*
import org.junit.Test

class ForestLayoutAndEngineTest {

    private fun demoDoc() = Document(
        id = "doc-1",
        title = "Demo",
        filePath = "/vault/demo.pdf",
        format = DocumentFormat.Pdf,
        pageCount = 5,
        fingerprint = DocumentFingerprint(1024L, "abc123"),
        createdAtMs = 1L
    )

    @Test
    fun forestLayoutGuaranteesZeroOverlapForMixedSizes() {
        val engine = WorkspaceEngine()
        engine.registerDocument(demoDoc())
        val (_, root) = engine.createTextExcerpt(
            docId = "doc-1",
            pageIdx = 0,
            charStart = 0,
            charEnd = 10,
            quadPoints = listOf(NormQuad.fromRect(NormRect(0.1f, 0.1f, 0.4f, 0.1f))),
            style = AnnotationStyle.Highlight(AnnotationColor.Yellow),
            excerptText = "Root",
            mindMap = MindMapInsertSpec(null, 0f, 0f),
            nowMs = 1L
        )
        val (_, c1) = engine.createRegionExcerpt(
            docId = "doc-1",
            pageIdx = 0,
            normRect = NormRect(0.1f, 0.2f, 0.5f, 0.3f),
            imageBlobHash = "hash-1",
            mindMap = MindMapInsertSpec(root!!.id, 0f, 0f),
            nowMs = 2L
        )
        val (_, c2) = engine.createTextExcerpt(
            docId = "doc-1",
            pageIdx = 1,
            charStart = 0,
            charEnd = 10,
            quadPoints = listOf(NormQuad.fromRect(NormRect(0.1f, 0.1f, 0.4f, 0.1f))),
            style = AnnotationStyle.Highlight(AnnotationColor.Blue),
            excerptText = "Sibling",
            mindMap = MindMapInsertSpec(root.id, 0f, 0f),
            nowMs = 3L
        )

        val sizes = mapOf(
            root.id to NodeSize(260f, 84f),
            c1!!.id to NodeSize(256f, 260f),
            c2!!.id to NodeSize(220f, 76f)
        )
        val config = LayoutConfig()
        val positions = computeForestLayoutWithSizes(engine.snapshot, config, sizes)
        assertEquals(3, positions.size)

        val map = positions.associate { (id, x, y) -> id to (x to y) }
        val c1Bottom = map.getValue(c1.id).second + 260f
        val c2Top = map.getValue(c2.id).second
        assertTrue("Expected >= 24pt vertical gap", c2Top - c1Bottom >= 24f - 1e-3f)
    }

    @Test(expected = CoreException.CycleDetected::class)
    fun reparentingIntoDescendantThrowsCycleDetected() {
        val engine = WorkspaceEngine()
        engine.registerDocument(demoDoc())
        val (_, root) = engine.createTextExcerpt(
            docId = "doc-1",
            pageIdx = 0,
            charStart = 0,
            charEnd = 5,
            quadPoints = listOf(NormQuad.fromRect(NormRect(0.1f, 0.1f, 0.3f, 0.1f))),
            style = AnnotationStyle.Highlight(AnnotationColor.Yellow),
            excerptText = "Root",
            mindMap = MindMapInsertSpec(null, 0f, 0f),
            nowMs = 1L
        )
        val (_, child) = engine.createTextExcerpt(
            docId = "doc-1",
            pageIdx = 0,
            charStart = 6,
            charEnd = 10,
            quadPoints = listOf(NormQuad.fromRect(NormRect(0.1f, 0.2f, 0.3f, 0.1f))),
            style = AnnotationStyle.Highlight(AnnotationColor.Green),
            excerptText = "Child",
            mindMap = MindMapInsertSpec(root!!.id, 284f, 0f),
            nowMs = 2L
        )
        engine.reparentMindMapNode(root.id, child!!.id)
    }

    @Test
    fun undoRedoAndBidirectionalLinkIndexWork() {
        val engine = WorkspaceEngine()
        engine.registerDocument(demoDoc())
        val (cardA, _) = engine.createTextExcerpt(
            docId = "doc-1",
            pageIdx = 0,
            charStart = 0,
            charEnd = 5,
            quadPoints = listOf(NormQuad.fromRect(NormRect(0.1f, 0.1f, 0.3f, 0.1f))),
            style = AnnotationStyle.Highlight(AnnotationColor.Yellow),
            excerptText = "A",
            nowMs = 1L
        )
        val (cardB, _) = engine.createTextExcerpt(
            docId = "doc-1",
            pageIdx = 0,
            charStart = 6,
            charEnd = 10,
            quadPoints = listOf(NormQuad.fromRect(NormRect(0.1f, 0.2f, 0.3f, 0.1f))),
            style = AnnotationStyle.Highlight(AnnotationColor.Purple),
            excerptText = "B",
            nowMs = 2L
        )
        engine.createCardLink(cardA.id, cardB.id, "ref")
        val index = LinkIndex(engine.snapshot.cardLinks.values)
        assertEquals(1, index.outgoing(cardA.id).size)
        assertEquals(1, index.incoming(cardB.id).size)

        assertTrue(engine.undo())
        assertTrue(engine.snapshot.cardLinks.isEmpty())
        assertTrue(engine.redo())
        assertEquals(1, engine.snapshot.cardLinks.size)
    }

    @Test
    fun deleteDocumentKeepCardsDetachesAnchorsAndDisablesJumpBack() {
        val engine = WorkspaceEngine()
        engine.registerDocument(demoDoc())
        val (card, node) = engine.createTextExcerpt(
            docId = "doc-1",
            pageIdx = 0,
            charStart = 0,
            charEnd = 12,
            quadPoints = listOf(NormQuad.fromRect(NormRect(0.1f, 0.1f, 0.4f, 0.1f))),
            style = AnnotationStyle.Highlight(AnnotationColor.Yellow),
            excerptText = "Preserved excerpt",
            mindMap = MindMapInsertSpec(null, 0f, 0f),
            nowMs = 1L
        )
        assertNotNull(engine.snapshot.resolvableSourceAnchor(card))

        val result = engine.deleteDocument("doc-1", keepCards = true)
        assertEquals(listOf(card.id), result.affectedCardIds)
        assertTrue(result.removedCardIds.isEmpty())
        assertFalse(engine.snapshot.documents.containsKey("doc-1"))
        assertTrue(engine.snapshot.anchors.isEmpty())
        val retained = engine.snapshot.cards[card.id]
        assertNotNull(retained)
        assertNull(retained!!.anchorId)
        assertTrue(retained.allAnchorIds().isEmpty())
        assertNull(engine.snapshot.resolvableSourceAnchor(retained))
        assertTrue(engine.snapshot.mindMapNodes.containsKey(node!!.id))

        assertTrue(engine.undo())
        assertTrue(engine.snapshot.documents.containsKey("doc-1"))
        assertNotNull(engine.snapshot.resolvableSourceAnchor(engine.snapshot.cards.getValue(card.id)))
    }

    @Test
    fun deleteDocumentCascadeRemovesBoundCardsAndNodes() {
        val engine = WorkspaceEngine()
        engine.registerDocument(demoDoc())
        val (card, node) = engine.createTextExcerpt(
            docId = "doc-1",
            pageIdx = 0,
            charStart = 0,
            charEnd = 10,
            quadPoints = listOf(NormQuad.fromRect(NormRect(0.1f, 0.1f, 0.4f, 0.1f))),
            style = AnnotationStyle.Highlight(AnnotationColor.Blue),
            excerptText = "Cascade deleted",
            mindMap = MindMapInsertSpec(null, 0f, 0f),
            nowMs = 1L
        )

        val result = engine.deleteDocument("doc-1", keepCards = false)
        assertEquals(listOf(card.id), result.removedCardIds)
        assertFalse(engine.snapshot.documents.containsKey("doc-1"))
        assertFalse(engine.snapshot.cards.containsKey(card.id))
        assertFalse(engine.snapshot.mindMapNodes.containsKey(node!!.id))
    }

    @Test
    fun vaultPathsMatchDesktopDotGlossgraphLayoutAndResolveAssetsFirst() {
        val tempRoot = java.nio.file.Files.createTempDirectory("glossgraph-vault-test").toFile()
        try {
            val paths = com.glossgraph.android.data.VaultPaths(tempRoot)
            paths.ensureDirectories()
            assertEquals(java.io.File(java.io.File(tempRoot, ".glossgraph"), "glossgraph.db"), paths.dbFile)
            assertTrue(paths.assetsDir.exists())
            assertTrue(paths.documentsDir.exists())
            assertEquals(
                java.io.File(paths.documentsDir, "doc_abc_1.pdf"),
                paths.documentFile("doc/abc:1", "PDF")
            )

            val blobFallback = java.io.File(paths.blobsDir, "hash-a.png")
            paths.blobsDir.mkdirs()
            blobFallback.writeBytes(byteArrayOf(1, 2, 3))
            assertEquals(blobFallback, paths.resolveAssetFile("hash-a"))

            val primaryAsset = paths.assetFileForHash("hash-a")
            primaryAsset.writeBytes(byteArrayOf(4, 5, 6))
            assertEquals(primaryAsset, paths.resolveAssetFile("hash-a"))
        } finally {
            tempRoot.deleteRecursively()
        }
    }
}
