package com.glossgraph.android

import com.glossgraph.android.core.Card
import com.glossgraph.android.ui.mindmap.CameraTransform
import com.glossgraph.android.ui.mindmap.MindMapCameraMath
import com.glossgraph.android.ui.mindmap.WorldRect
import com.glossgraph.android.ui.workspace.WorkspaceLayoutMode
import com.glossgraph.android.ui.workspace.WorkspaceLayoutRules
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import kotlin.math.abs

class MindMapCameraAndLayoutTest {

    @Test
    fun centroidAnchoredPinchZoomKeepsWorldPointFixedUnderFingers() {
        val initial = CameraTransform(panX = 120f, panY = -45f, zoom = 1.0f)
        val centroidX = 480f
        val centroidY = 310f

        val (worldBeforeX, worldBeforeY) = MindMapCameraMath.screenToWorld(centroidX, centroidY, initial)
        val zoomed = MindMapCameraMath.applyCentroidZoomAndPan(
            current = initial,
            centroidX = centroidX,
            centroidY = centroidY,
            zoomFactor = 1.85f,
            panDeltaX = 0f,
            panDeltaY = 0f
        )
        val (screenAfterX, screenAfterY) = MindMapCameraMath.worldToScreen(worldBeforeX, worldBeforeY, zoomed)

        assertEquals(1.85f, zoomed.zoom, 1e-4f)
        assertTrue("Centroid X must stay anchored", abs(screenAfterX - centroidX) < 1e-3f)
        assertTrue("Centroid Y must stay anchored", abs(screenAfterY - centroidY) < 1e-3f)
    }

    @Test
    fun zoomBoundsEnforce015To400AndPointerCountChangePreventsJump() {
        val initial = CameraTransform(panX = 0f, panY = 0f, zoom = 1f)
        val zoomedOut = MindMapCameraMath.applyCentroidZoomAndPan(initial, 300f, 300f, 0.01f, 0f, 0f)
        val zoomedIn = MindMapCameraMath.applyCentroidZoomAndPan(initial, 300f, 300f, 99f, 0f, 0f)
        assertEquals(MindMapCameraMath.MIN_ZOOM, zoomedOut.zoom, 1e-6f)
        assertEquals(MindMapCameraMath.MAX_ZOOM, zoomedIn.zoom, 1e-6f)

        // Two fingers -> one finger transition must suppress centroid spike
        val (dxJump, dyJump) = MindMapCameraMath.safeCentroidDelta(
            previousCentroidX = 400f,
            previousCentroidY = 300f,
            currentCentroidX = 220f,
            currentCentroidY = 510f,
            pointerCountChanged = true
        )
        assertEquals(0f, dxJump, 1e-6f)
        assertEquals(0f, dyJump, 1e-6f)

        val (dxNormal, dyNormal) = MindMapCameraMath.safeCentroidDelta(
            previousCentroidX = 400f,
            previousCentroidY = 300f,
            currentCentroidX = 415f,
            currentCentroidY = 292f,
            pointerCountChanged = false
        )
        assertEquals(15f, dxNormal, 1e-6f)
        assertEquals(-8f, dyNormal, 1e-6f)
    }

    @Test
    fun frustumCullingExcludesOffscreenNodesAndIncludesIntersectingNodes() {
        val cam = CameraTransform(panX = 0f, panY = 0f, zoom = 1f)
        val visible = MindMapCameraMath.computeVisibleWorldRect(
            camera = cam,
            viewportWidthPx = 800f,
            viewportHeightPx = 600f,
            paddingWorld = 100f
        )
        // Inside viewport
        assertTrue(MindMapCameraMath.intersectsViewport(100f, 100f, 220f, 120f, visible))
        // Partially overlapping padded edge
        assertTrue(MindMapCameraMath.intersectsViewport(850f, 200f, 220f, 120f, visible))
        // Completely offscreen far right / far bottom
        assertFalse(MindMapCameraMath.intersectsViewport(1500f, 200f, 220f, 120f, visible))
        assertFalse(MindMapCameraMath.intersectsViewport(100f, 1200f, 220f, 120f, visible))
    }

    @Test
    fun desktopSplitRulesEnforce720dpBreakpoint25To75ClampPdfFreezeAnd20PercentDimming() {
        assertFalse(WorkspaceLayoutRules.isLargeScreenDesktopLayout(719f))
        assertTrue(WorkspaceLayoutRules.isLargeScreenDesktopLayout(720f))
        assertEquals(340, WorkspaceLayoutRules.INSPECTOR_WIDTH_DP)
        assertEquals(220, WorkspaceLayoutRules.SPLIT_ANIM_DURATION_MS)

        assertEquals(0.25f, WorkspaceLayoutRules.clampSplitRatio(0.05f), 1e-6f)
        assertEquals(0.75f, WorkspaceLayoutRules.clampSplitRatio(0.95f), 1e-6f)
        assertEquals(0.50f, WorkspaceLayoutRules.DEFAULT_SPLIT_RATIO, 1e-6f)
        assertEquals(1f, WorkspaceLayoutRules.targetReaderWeight(WorkspaceLayoutMode.DocumentOnly, 0.4f), 1e-6f)
        assertEquals(0f, WorkspaceLayoutRules.targetReaderWeight(WorkspaceLayoutMode.MindMapOnly, 0.4f), 1e-6f)

        assertTrue(WorkspaceLayoutRules.shouldSuspendPdfRerender(isDraggingDivider = true, isSplitAnimating = false))
        assertTrue(WorkspaceLayoutRules.shouldSuspendPdfRerender(isDraggingDivider = false, isSplitAnimating = true))
        assertFalse(WorkspaceLayoutRules.shouldSuspendPdfRerender(isDraggingDivider = false, isSplitAnimating = false))

        val card = Card(id = "c1", seqNo = 1, tags = listOf("坐标系"))
        assertEquals(1f, WorkspaceLayoutRules.nodeFilterAlpha(card, null), 1e-6f)
        assertEquals(1f, WorkspaceLayoutRules.nodeFilterAlpha(card, "坐标系"), 1e-6f)
        assertEquals(0.20f, WorkspaceLayoutRules.nodeFilterAlpha(card, "双链"), 1e-6f)
    }

    @Test
    fun fitToViewFramesContentBoundsCenteredInViewport() {
        val bounds = WorldRect(left = 0f, top = 0f, right = 600f, bottom = 400f)
        val cam = MindMapCameraMath.computeFitToView(bounds, viewportWidthPx = 1000f, viewportHeightPx = 800f)
        val (centerScreenX, centerScreenY) = MindMapCameraMath.worldToScreen(300f, 200f, cam)
        assertEquals(500f, centerScreenX, 1e-2f)
        assertEquals(400f, centerScreenY, 1e-2f)
    }
}
