package com.glossgraph.android

import com.glossgraph.android.ui.mindmap.CameraTransform
import com.glossgraph.android.ui.mindmap.CardHoldDragConstants
import com.glossgraph.android.ui.mindmap.CardHoldDragEffect
import com.glossgraph.android.ui.mindmap.CardHoldDragStateMachine
import com.glossgraph.android.ui.mindmap.MindMapEdgeGeometry
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Verifies pixel-exact synchronization between a dragged MindMap card and all incident edges
 * (parent->current tree edge, current->child tree edge, incoming & outgoing backlinks) across
 * `0.5x`, `1.0x`, `2.0x`, and extreme (`0.15x`, `4.0x`) camera zoom levels.
 */
class MindMapDragEdgeSyncTest {

    @Test
    fun treeAndBacklinkEdgesFollowDraggedCardPixelAccuratelyAcrossZoomLevels() {
        val zooms = listOf(0.15f, 0.5f, 1.0f, 2.0f, 4.0f)
        val parentBaseX = 40f
        val parentBaseY = 120f
        val parentW = 240f
        val parentH = 100f

        val draggedBaseX = 360f
        val draggedBaseY = 200f
        val draggedW = 260f
        val draggedH = 120f

        val childBaseX = 700f
        val childBaseY = 340f
        val childH = 96f

        val peerBaseX = 180f
        val peerBaseY = 520f
        val peerW = 220f
        val peerH = 88f

        val screenDragDx = 120f
        val screenDragDy = -64f

        for (zoom in zooms) {
            val camera = CameraTransform(panX = 85f, panY = -42f, zoom = zoom)

            // Drive actual CardHoldDragStateMachine so screenDelta -> worldDelta matches runtime
            val sm = CardHoldDragStateMachine()
            sm.onPrimaryDown(
                nodeId = "nod-drag",
                pointerId = 1L,
                screenX = 200f,
                screenY = 300f,
                origWorldX = draggedBaseX,
                origWorldY = draggedBaseY,
                nowMs = 0L
            )
            assertTrue(
                sm.onTimerTick(CardHoldDragConstants.CARD_DRAG_HOLD_TIMEOUT_MS)
                    is CardHoldDragEffect.DragActivated
            )
            val moved = sm.onPointerMove(
                pointerId = 1L,
                screenX = 200f + screenDragDx,
                screenY = 300f + screenDragDy,
                nowMs = 600L,
                zoom = zoom,
                touchSlopPx = 11f
            ) as CardHoldDragEffect.DragMoved

            val expectedWorldDelta = MindMapEdgeGeometry.screenDeltaToWorldDelta(
                screenDx = screenDragDx,
                screenDy = screenDragDy,
                zoom = zoom
            )
            assertEquals(expectedWorldDelta.x, moved.dragWorldDx, 1e-3f)
            assertEquals(expectedWorldDelta.y, moved.dragWorldDy, 1e-3f)

            val effParent = MindMapEdgeGeometry.effectiveNodePosition(
                nodeId = "nod-parent",
                baseX = parentBaseX,
                baseY = parentBaseY,
                draggingNodeId = "nod-drag",
                dragWorldDx = moved.dragWorldDx,
                dragWorldDy = moved.dragWorldDy
            )
            val effDragged = MindMapEdgeGeometry.effectiveNodePosition(
                nodeId = "nod-drag",
                baseX = draggedBaseX,
                baseY = draggedBaseY,
                draggingNodeId = "nod-drag",
                dragWorldDx = moved.dragWorldDx,
                dragWorldDy = moved.dragWorldDy
            )
            val effChild = MindMapEdgeGeometry.effectiveNodePosition(
                nodeId = "nod-child",
                baseX = childBaseX,
                baseY = childBaseY,
                draggingNodeId = "nod-drag",
                dragWorldDx = moved.dragWorldDx,
                dragWorldDy = moved.dragWorldDy
            )
            val effPeer = MindMapEdgeGeometry.effectiveNodePosition(
                nodeId = "nod-peer",
                baseX = peerBaseX,
                baseY = peerBaseY,
                draggingNodeId = "nod-drag",
                dragWorldDx = moved.dragWorldDx,
                dragWorldDy = moved.dragWorldDy
            )

            // Card's rendered screen anchors (derived identically to graphicsLayer camera transform)
            val draggedLeftAnchorScreenX = effDragged.x * camera.zoom + camera.panX
            val draggedMidAnchorScreenY = (effDragged.y + draggedH * 0.5f) * camera.zoom + camera.panY
            val draggedRightAnchorScreenX = (effDragged.x + draggedW) * camera.zoom + camera.panX
            val draggedCenterScreenX = (effDragged.x + draggedW * 0.5f) * camera.zoom + camera.panX

            // 1. Parent -> Dragged tree edge: end must track dragged card left-center; start stays fixed
            val parentToDragged = MindMapEdgeGeometry.computeTreeEdgeScreenCubic(
                parentPos = effParent,
                parentWidth = parentW,
                parentHeight = parentH,
                childPos = effDragged,
                childHeight = draggedH,
                camera = camera
            )
            assertEquals((parentBaseX + parentW) * zoom + camera.panX, parentToDragged.startX, 1e-3f)
            assertEquals((parentBaseY + parentH * 0.5f) * zoom + camera.panY, parentToDragged.startY, 1e-3f)
            assertEquals(draggedLeftAnchorScreenX, parentToDragged.endX, 1e-3f)
            assertEquals(draggedMidAnchorScreenY, parentToDragged.endY, 1e-3f)
            assertEquals((parentToDragged.startX + parentToDragged.endX) * 0.5f, parentToDragged.ctrl1X, 1e-3f)
            assertEquals((parentToDragged.startX + parentToDragged.endX) * 0.5f, parentToDragged.ctrl2X, 1e-3f)

            // 2. Dragged -> Child tree edge: start must track dragged card right-center; end stays fixed
            val draggedToChild = MindMapEdgeGeometry.computeTreeEdgeScreenCubic(
                parentPos = effDragged,
                parentWidth = draggedW,
                parentHeight = draggedH,
                childPos = effChild,
                childHeight = childH,
                camera = camera
            )
            assertEquals(draggedRightAnchorScreenX, draggedToChild.startX, 1e-3f)
            assertEquals(draggedMidAnchorScreenY, draggedToChild.startY, 1e-3f)
            assertEquals(childBaseX * zoom + camera.panX, draggedToChild.endX, 1e-3f)
            assertEquals((childBaseY + childH * 0.5f) * zoom + camera.panY, draggedToChild.endY, 1e-3f)

            // 3. Outgoing backlink (Dragged -> Peer): start tracks dragged center
            val outBacklink = MindMapEdgeGeometry.computeBacklinkScreenQuad(
                srcPos = effDragged,
                srcWidth = draggedW,
                srcHeight = draggedH,
                dstPos = effPeer,
                dstWidth = peerW,
                dstHeight = peerH,
                camera = camera
            )
            assertEquals(draggedCenterScreenX, outBacklink.startX, 1e-3f)
            assertEquals(draggedMidAnchorScreenY, outBacklink.startY, 1e-3f)
            assertEquals((peerBaseX + peerW * 0.5f) * zoom + camera.panX, outBacklink.endX, 1e-3f)
            assertEquals((peerBaseY + peerH * 0.5f) * zoom + camera.panY, outBacklink.endY, 1e-3f)

            // 4. Incoming backlink (Peer -> Dragged): end tracks dragged center
            val inBacklink = MindMapEdgeGeometry.computeBacklinkScreenQuad(
                srcPos = effPeer,
                srcWidth = peerW,
                srcHeight = peerH,
                dstPos = effDragged,
                dstWidth = draggedW,
                dstHeight = draggedH,
                camera = camera
            )
            assertEquals((peerBaseX + peerW * 0.5f) * zoom + camera.panX, inBacklink.startX, 1e-3f)
            assertEquals((peerBaseY + peerH * 0.5f) * zoom + camera.panY, inBacklink.startY, 1e-3f)
            assertEquals(draggedCenterScreenX, inBacklink.endX, 1e-3f)
            assertEquals(draggedMidAnchorScreenY, inBacklink.endY, 1e-3f)
        }
    }

    @Test
    fun edgeIncidentPredicateIsolatesDynamicRecomputationToDraggedNodeOnly() {
        val dragging = "nod-B"
        // Incident edges -> must recompute dynamically
        assertTrue(MindMapEdgeGeometry.isEdgeIncidentToNode("nod-A", "nod-B", dragging))
        assertTrue(MindMapEdgeGeometry.isEdgeIncidentToNode("nod-B", "nod-C", dragging))
        assertTrue(MindMapEdgeGeometry.isEdgeIncidentToNode("nod-B", "nod-X", dragging))
        assertTrue(MindMapEdgeGeometry.isEdgeIncidentToNode("nod-Y", "nod-B", dragging))

        // Unrelated static edges -> safe to reuse cached Path
        assertFalse(MindMapEdgeGeometry.isEdgeIncidentToNode("nod-A", "nod-D", dragging))
        assertFalse(MindMapEdgeGeometry.isEdgeIncidentToNode("nod-X", "nod-Y", dragging))
        assertFalse(MindMapEdgeGeometry.isEdgeIncidentToNode("nod-A", "nod-B", null))
    }

    @Test
    fun pendingCommitEliminatesFlickerOnPointerUpAndRollbackRestoresOriginOnCancel() {
        val baseX = 300f
        val baseY = 180f

        // 1. Active drag
        val duringDrag = MindMapEdgeGeometry.effectiveNodePositionWithPendingCommit(
            nodeId = "nod-2",
            baseX = baseX,
            baseY = baseY,
            draggingNodeId = "nod-2",
            dragWorldDx = 95f,
            dragWorldDy = -40f,
            pendingCommitNodeId = null,
            pendingFinalX = 0f,
            pendingFinalY = 0f
        )
        assertEquals(395f, duringDrag.x, 1e-3f)
        assertEquals(140f, duringDrag.y, 1e-3f)

        // 2. Immediately after PointerUp before ViewModel snapshot updates (baseX/Y still stale)
        val pendingCommit = MindMapEdgeGeometry.effectiveNodePositionWithPendingCommit(
            nodeId = "nod-2",
            baseX = baseX,
            baseY = baseY,
            draggingNodeId = null,
            dragWorldDx = 0f,
            dragWorldDy = 0f,
            pendingCommitNodeId = "nod-2",
            pendingFinalX = 395f,
            pendingFinalY = 140f
        )
        assertEquals(395f, pendingCommit.x, 1e-3f)
        assertEquals(140f, pendingCommit.y, 1e-3f)

        // 3. After snapshot applies & pendingCommit clears -> seamlessly reads persisted coordinates
        val afterSnapshotApply = MindMapEdgeGeometry.effectiveNodePositionWithPendingCommit(
            nodeId = "nod-2",
            baseX = 395f,
            baseY = 140f,
            draggingNodeId = null,
            dragWorldDx = 0f,
            dragWorldDy = 0f,
            pendingCommitNodeId = null,
            pendingFinalX = 0f,
            pendingFinalY = 0f
        )
        assertEquals(395f, afterSnapshotApply.x, 1e-3f)
        assertEquals(140f, afterSnapshotApply.y, 1e-3f)

        // 4. PointerCancel clears both active drag & pending commit -> snaps cleanly back to origin
        val afterCancel = MindMapEdgeGeometry.effectiveNodePositionWithPendingCommit(
            nodeId = "nod-2",
            baseX = baseX,
            baseY = baseY,
            draggingNodeId = null,
            dragWorldDx = 0f,
            dragWorldDy = 0f,
            pendingCommitNodeId = null,
            pendingFinalX = 0f,
            pendingFinalY = 0f
        )
        assertEquals(baseX, afterCancel.x, 1e-3f)
        assertEquals(baseY, afterCancel.y, 1e-3f)
    }
}
