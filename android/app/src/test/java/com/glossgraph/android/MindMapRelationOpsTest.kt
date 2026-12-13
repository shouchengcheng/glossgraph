package com.glossgraph.android

import com.glossgraph.android.core.*
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test

class MindMapRelationOpsTest {

    private fun buildTreeEngine(): Triple<WorkspaceEngine, Map<String, String>, Map<String, String>> {
        val engine = WorkspaceEngine()
        val doc = Document(
            id = "doc-1",
            title = "Relation Test Doc",
            filePath = "/vault/test.pdf",
            relativePath = "test.pdf",
            format = DocumentFormat.Pdf,
            pageCount = 2,
            fingerprint = DocumentFingerprint(1024L, "fp-rel")
        )
        engine.registerDocument(doc)

        val (cRoot, nRoot) = engine.createRegionExcerpt(
            docId = doc.id,
            pageIdx = 0,
            normRect = NormRect(0.1f, 0.1f, 0.4f, 0.2f),
            imageBlobHash = "h-root",
            mindMap = MindMapInsertSpec(parentId = null, x = 0f, y = 0f)
        )
        val (cA, nA) = engine.createRegionExcerpt(
            docId = doc.id,
            pageIdx = 0,
            normRect = NormRect(0.1f, 0.35f, 0.4f, 0.2f),
            imageBlobHash = "h-a",
            mindMap = MindMapInsertSpec(parentId = nRoot!!.id, x = 300f, y = 0f)
        )
        val (cB, nB) = engine.createRegionExcerpt(
            docId = doc.id,
            pageIdx = 0,
            normRect = NormRect(0.1f, 0.6f, 0.4f, 0.2f),
            imageBlobHash = "h-b",
            mindMap = MindMapInsertSpec(parentId = nRoot.id, x = 300f, y = 200f)
        )
        val (cC, nC) = engine.createRegionExcerpt(
            docId = doc.id,
            pageIdx = 1,
            normRect = NormRect(0.1f, 0.1f, 0.4f, 0.2f),
            imageBlobHash = "h-c",
            mindMap = MindMapInsertSpec(parentId = nA!!.id, x = 600f, y = 0f)
        )
        val (cD, nD) = engine.createRegionExcerpt(
            docId = doc.id,
            pageIdx = 1,
            normRect = NormRect(0.1f, 0.4f, 0.4f, 0.2f),
            imageBlobHash = "h-d",
            mindMap = MindMapInsertSpec(parentId = nC!!.id, x = 900f, y = 0f)
        )

        val nodes = mapOf(
            "root" to nRoot.id,
            "A" to nA.id,
            "B" to nB!!.id,
            "C" to nC.id,
            "D" to nD!!.id
        )
        val cards = mapOf(
            "root" to cRoot.id,
            "A" to cA.id,
            "B" to cB.id,
            "C" to cC.id,
            "D" to cD.id
        )
        return Triple(engine, nodes, cards)
    }

    @Test
    fun moveNodeReordersSiblingsAndRestoresExactOrderOnUndo() {
        val (engine, nodes, _) = buildTreeEngine()
        val rootId = nodes["root"]!!
        val aId = nodes["A"]!!
        val bId = nodes["B"]!!

        assertEquals(listOf(aId, bId), MindMapRelationOps.orderedSiblings(engine.snapshot.mindMapNodes, rootId).map { it.id })

        engine.moveNode(bId, rootId, targetIndex = 0)
        assertEquals(listOf(bId, aId), MindMapRelationOps.orderedSiblings(engine.snapshot.mindMapNodes, rootId).map { it.id })
        assertEquals(0, engine.snapshot.mindMapNodes[bId]!!.orderIndex)
        assertEquals(1, engine.snapshot.mindMapNodes[aId]!!.orderIndex)

        assertTrue(engine.undo())
        assertEquals(listOf(aId, bId), MindMapRelationOps.orderedSiblings(engine.snapshot.mindMapNodes, rootId).map { it.id })
        assertEquals(0, engine.snapshot.mindMapNodes[aId]!!.orderIndex)
        assertEquals(1, engine.snapshot.mindMapNodes[bId]!!.orderIndex)
    }

    @Test
    fun moveNodeCrossBranchAutoExpandsCollapsedTargetAndUndoRestoresCollapsedState() {
        val (engine, nodes, _) = buildTreeEngine()
        val bId = nodes["B"]!!
        val cId = nodes["C"]!!
        val aId = nodes["A"]!!

        // Collapse B before reparenting C under B
        engine.toggleCollapse(bId)
        assertTrue(engine.snapshot.mindMapNodes[bId]!!.collapsed)

        val result = engine.moveNode(cId, bId, targetIndex = 0)
        assertEquals(bId, result.expandedParentId)
        assertFalse("Collapsed target parent must auto-expand on reparent", engine.snapshot.mindMapNodes[bId]!!.collapsed)
        assertEquals(bId, engine.snapshot.mindMapNodes[cId]!!.parentId)
        assertEquals(0, engine.snapshot.mindMapNodes[cId]!!.orderIndex)

        // Undo must restore C back under A AND restore B back to collapsed = true
        assertTrue(engine.undo())
        assertEquals(aId, engine.snapshot.mindMapNodes[cId]!!.parentId)
        assertTrue(engine.snapshot.mindMapNodes[bId]!!.collapsed)
    }

    @Test
    fun moveNodeRejectsSelfChildAndGrandchildCycles() {
        val (engine, nodes, _) = buildTreeEngine()
        val aId = nodes["A"]!!
        val cId = nodes["C"]!!
        val dId = nodes["D"]!! // grandchild of A (A -> C -> D)

        for (illegalTarget in listOf(aId, cId, dId)) {
            try {
                engine.moveNode(aId, illegalTarget, targetIndex = 0)
                fail("Expected CycleDetected when moving A under $illegalTarget")
            } catch (_: CoreException.CycleDetected) {
                // Expected
            }
        }
        // State remains uncorrupted
        assertEquals(nodes["root"], engine.snapshot.mindMapNodes[aId]!!.parentId)
    }

    @Test
    fun detachIndentAndOutdentAdjustHierarchyAndSupportUndo() {
        val (engine, nodes, _) = buildTreeEngine()
        val rootId = nodes["root"]!!
        val aId = nodes["A"]!!
        val bId = nodes["B"]!!

        // Indent B -> becomes last child of preceding sibling A (after C)
        engine.indentNode(bId)
        assertEquals(aId, engine.snapshot.mindMapNodes[bId]!!.parentId)
        assertEquals(1, engine.snapshot.mindMapNodes[bId]!!.orderIndex)

        // Outdent B -> becomes next sibling after A under root
        engine.outdentNode(bId)
        assertEquals(rootId, engine.snapshot.mindMapNodes[bId]!!.parentId)
        assertEquals(1, engine.snapshot.mindMapNodes[bId]!!.orderIndex)

        // Detach B -> becomes independent root node
        engine.detachNode(bId)
        assertNull(engine.snapshot.mindMapNodes[bId]!!.parentId)

        // Undo detach -> back under root
        assertTrue(engine.undo())
        assertEquals(rootId, engine.snapshot.mindMapNodes[bId]!!.parentId)
    }

    @Test
    fun groupNodesCreatesGroupParentAndRestoresAtomicallyOnUndo() {
        val (engine, nodes, _) = buildTreeEngine()
        val rootId = nodes["root"]!!
        val aId = nodes["A"]!!
        val bId = nodes["B"]!!
        val beforeCardCount = engine.snapshot.cards.size

        val res = engine.groupNodes(listOf(aId, bId), groupTitle = "核心论点组")
        assertTrue(res != null)
        val groupNodeId = res!!.createdGroupNode!!.id
        assertEquals(beforeCardCount + 1, engine.snapshot.cards.size)
        assertEquals(rootId, engine.snapshot.mindMapNodes[groupNodeId]!!.parentId)
        assertEquals(groupNodeId, engine.snapshot.mindMapNodes[aId]!!.parentId)
        assertEquals(groupNodeId, engine.snapshot.mindMapNodes[bId]!!.parentId)
        assertEquals(0, engine.snapshot.mindMapNodes[aId]!!.orderIndex)
        assertEquals(1, engine.snapshot.mindMapNodes[bId]!!.orderIndex)

        // Single Undo removes group card/node and restores A & B directly under root
        assertTrue(engine.undo())
        assertEquals(beforeCardCount, engine.snapshot.cards.size)
        assertNull(engine.snapshot.mindMapNodes[groupNodeId])
        assertEquals(rootId, engine.snapshot.mindMapNodes[aId]!!.parentId)
        assertEquals(rootId, engine.snapshot.mindMapNodes[bId]!!.parentId)
    }
}
