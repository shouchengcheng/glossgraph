package com.glossgraph.android.ui.mindmap

/**
 * Pure Kotlin 2D world-space coordinate point.
 */
data class WorldPoint(val x: Float, val y: Float)

/**
 * Screen-space cubic Bezier curve endpoints & control points for a parent -> child tree edge.
 */
data class TreeEdgeScreenCubic(
    val startX: Float,
    val startY: Float,
    val ctrl1X: Float,
    val ctrl1Y: Float,
    val ctrl2X: Float,
    val ctrl2Y: Float,
    val endX: Float,
    val endY: Float
)

/**
 * Screen-space quadratic Bezier curve endpoints & control point for a bidirectional card link.
 */
data class BacklinkEdgeScreenQuad(
    val startX: Float,
    val startY: Float,
    val ctrlX: Float,
    val ctrlY: Float,
    val endX: Float,
    val endY: Float
)

/**
 * Pure Kotlin (zero Android UI dependency) edge geometry & drag-offset projection helpers.
 *
 * Shared by both MindMap card rendering and edge Canvas rendering so tree edges and backlink
 * curves remain pixel-aligned with card anchors across all zoom levels (`0.15x..4.0x`).
 */
object MindMapEdgeGeometry {

    /**
     * Converts a screen-pixel pointer delta into world-space coordinates by dividing by `camera.zoom`.
     */
    fun screenDeltaToWorldDelta(
        screenDx: Float,
        screenDy: Float,
        zoom: Float
    ): WorldPoint {
        val safeZoom = zoom.coerceAtLeast(MindMapCameraMath.MIN_ZOOM)
        return WorldPoint(x = screenDx / safeZoom, y = screenDy / safeZoom)
    }

    /**
     * Resolves a node's effective world coordinates while a card drag is active.
     */
    fun effectiveNodePosition(
        nodeId: String,
        baseX: Float,
        baseY: Float,
        draggingNodeId: String?,
        dragWorldDx: Float,
        dragWorldDy: Float
    ): WorldPoint = if (draggingNodeId != null && nodeId == draggingNodeId) {
        WorldPoint(x = baseX + dragWorldDx, y = baseY + dragWorldDy)
    } else {
        WorldPoint(x = baseX, y = baseY)
    }

    /**
     * Resolves a node's effective world coordinates accounting for both an active drag and
     * an in-flight `PointerUp` commit (preventing 1-frame snap-back flicker before snapshot apply).
     */
    fun effectiveNodePositionWithPendingCommit(
        nodeId: String,
        baseX: Float,
        baseY: Float,
        draggingNodeId: String?,
        dragWorldDx: Float,
        dragWorldDy: Float,
        pendingCommitNodeId: String?,
        pendingFinalX: Float,
        pendingFinalY: Float
    ): WorldPoint = when {
        draggingNodeId != null && nodeId == draggingNodeId ->
            WorldPoint(x = baseX + dragWorldDx, y = baseY + dragWorldDy)

        pendingCommitNodeId != null && nodeId == pendingCommitNodeId ->
            WorldPoint(x = pendingFinalX, y = pendingFinalY)

        else -> WorldPoint(x = baseX, y = baseY)
    }

    /**
     * Returns `true` if either endpoint of an edge matches [targetNodeId], indicating that
     * the edge must recompute dynamically instead of reusing the static Path cache.
     */
    fun isEdgeIncidentToNode(
        endpointAId: String,
        endpointBId: String,
        targetNodeId: String?
    ): Boolean = targetNodeId != null && (endpointAId == targetNodeId || endpointBId == targetNodeId)

    /**
     * Computes exact screen-space cubic Bezier coordinates for a `parent -> child` tree edge.
     */
    fun computeTreeEdgeScreenCubic(
        parentPos: WorldPoint,
        parentWidth: Float,
        parentHeight: Float,
        childPos: WorldPoint,
        childHeight: Float,
        camera: CameraTransform
    ): TreeEdgeScreenCubic {
        val wx1 = parentPos.x + parentWidth
        val wy1 = parentPos.y + parentHeight * 0.5f
        val wx2 = childPos.x
        val wy2 = childPos.y + childHeight * 0.5f

        val sx1 = wx1 * camera.zoom + camera.panX
        val sy1 = wy1 * camera.zoom + camera.panY
        val sx2 = wx2 * camera.zoom + camera.panX
        val sy2 = wy2 * camera.zoom + camera.panY
        val midX = (sx1 + sx2) * 0.5f

        return TreeEdgeScreenCubic(
            startX = sx1,
            startY = sy1,
            ctrl1X = midX,
            ctrl1Y = sy1,
            ctrl2X = midX,
            ctrl2Y = sy2,
            endX = sx2,
            endY = sy2
        )
    }

    /**
     * Computes exact screen-space quadratic Bezier coordinates for a bidirectional card link.
     */
    fun computeBacklinkScreenQuad(
        srcPos: WorldPoint,
        srcWidth: Float,
        srcHeight: Float,
        dstPos: WorldPoint,
        dstWidth: Float,
        dstHeight: Float,
        camera: CameraTransform
    ): BacklinkEdgeScreenQuad {
        val wx1 = srcPos.x + srcWidth * 0.5f
        val wy1 = srcPos.y + srcHeight * 0.5f
        val wx2 = dstPos.x + dstWidth * 0.5f
        val wy2 = dstPos.y + dstHeight * 0.5f

        val sx1 = wx1 * camera.zoom + camera.panX
        val sy1 = wy1 * camera.zoom + camera.panY
        val sx2 = wx2 * camera.zoom + camera.panX
        val sy2 = wy2 * camera.zoom + camera.panY
        val ctrlX = (sx1 + sx2) * 0.5f
        val ctrlY = minOf(sy1, sy2) - 64f * camera.zoom

        return BacklinkEdgeScreenQuad(
            startX = sx1,
            startY = sy1,
            ctrlX = ctrlX,
            ctrlY = ctrlY,
            endX = sx2,
            endY = sy2
        )
    }
}
