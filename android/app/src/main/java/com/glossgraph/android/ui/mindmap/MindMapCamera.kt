package com.glossgraph.android.ui.mindmap

import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.setValue
import kotlin.math.max
import kotlin.math.min

/**
 * Pure immutable snapshot of the MindMap infinite-canvas camera.
 * Screen point = worldPoint * zoom + (panX, panY).
 */
data class CameraTransform(
    val panX: Float = 64f,
    val panY: Float = 64f,
    val zoom: Float = 1f
)

/**
 * Axis-aligned rectangle in MindMap world coordinates.
 */
data class WorldRect(
    val left: Float,
    val top: Float,
    val right: Float,
    val bottom: Float
) {
    val width: Float get() = (right - left).coerceAtLeast(0f)
    val height: Float get() = (bottom - top).coerceAtLeast(0f)

    fun intersects(other: WorldRect): Boolean =
        left < other.right && other.left < right && top < other.bottom && other.top < bottom
}

/**
 * Pure math utilities for 60/120FPS MindMap camera gestures, centroid-anchored pinch zoom,
 * pointer-count transition stability, world-space frustum culling, and fit-to-view framing.
 */
object MindMapCameraMath {
    const val MIN_ZOOM: Float = 0.15f
    const val MAX_ZOOM: Float = 4.0f
    const val DEFAULT_FRUSTUM_PADDING_WORLD: Float = 160f

    fun clampZoom(zoom: Float): Float =
        if (zoom.isFinite()) zoom.coerceIn(MIN_ZOOM, MAX_ZOOM) else 1f

    fun screenToWorld(screenX: Float, screenY: Float, camera: CameraTransform): Pair<Float, Float> {
        val safeZoom = clampZoom(camera.zoom)
        return ((screenX - camera.panX) / safeZoom) to ((screenY - camera.panY) / safeZoom)
    }

    fun worldToScreen(worldX: Float, worldY: Float, camera: CameraTransform): Pair<Float, Float> {
        val safeZoom = clampZoom(camera.zoom)
        return (worldX * safeZoom + camera.panX) to (worldY * safeZoom + camera.panY)
    }

    /**
     * Applies simultaneous pan and pinch-zoom while keeping the world point under
     * `centroidX / centroidY` strictly anchored at the gesture centroid.
     */
    fun applyCentroidZoomAndPan(
        current: CameraTransform,
        centroidX: Float,
        centroidY: Float,
        zoomFactor: Float,
        panDeltaX: Float,
        panDeltaY: Float
    ): CameraTransform {
        val oldZoom = clampZoom(current.zoom)
        val safeFactor = if (zoomFactor.isFinite() && zoomFactor > 0f) zoomFactor else 1f
        val newZoom = clampZoom(oldZoom * safeFactor)

        val worldX = (centroidX - current.panX) / oldZoom
        val worldY = (centroidY - current.panY) / oldZoom

        val nextPanX = centroidX + panDeltaX - worldX * newZoom
        val nextPanY = centroidY + panDeltaY - worldY * newZoom
        return CameraTransform(
            panX = if (nextPanX.isFinite()) nextPanX else current.panX,
            panY = if (nextPanY.isFinite()) nextPanY else current.panY,
            zoom = newZoom
        )
    }

    /**
     * Computes incremental pan delta when pointer count changes (e.g., 2 fingers -> 1 finger).
     * When `pointerCountChanged` is true, returns (0f, 0f) to re-anchor on the new centroid
     * without introducing a jump spike in the camera position.
     */
    fun safeCentroidDelta(
        previousCentroidX: Float,
        previousCentroidY: Float,
        currentCentroidX: Float,
        currentCentroidY: Float,
        pointerCountChanged: Boolean
    ): Pair<Float, Float> {
        if (pointerCountChanged) return 0f to 0f
        return (currentCentroidX - previousCentroidX) to (currentCentroidY - previousCentroidY)
    }

    /**
     * Converts the visible screen viewport into world-space AABB with padding so edges
     * and cards slightly outside the viewport do not pop in abruptly.
     */
    fun computeVisibleWorldRect(
        camera: CameraTransform,
        viewportWidthPx: Float,
        viewportHeightPx: Float,
        paddingWorld: Float = DEFAULT_FRUSTUM_PADDING_WORLD
    ): WorldRect {
        val safeW = viewportWidthPx.coerceAtLeast(1f)
        val safeH = viewportHeightPx.coerceAtLeast(1f)
        val (left, top) = screenToWorld(0f, 0f, camera)
        val (right, bottom) = screenToWorld(safeW, safeH, camera)
        val pad = paddingWorld.coerceAtLeast(0f)
        return WorldRect(
            left = min(left, right) - pad,
            top = min(top, bottom) - pad,
            right = max(left, right) + pad,
            bottom = max(top, bottom) + pad
        )
    }

    fun intersectsViewport(
        nodeX: Float,
        nodeY: Float,
        nodeWidth: Float,
        nodeHeight: Float,
        visibleWorld: WorldRect
    ): Boolean = WorldRect(
        left = nodeX,
        top = nodeY,
        right = nodeX + nodeWidth.coerceAtLeast(1f),
        bottom = nodeY + nodeHeight.coerceAtLeast(1f)
    ).intersects(visibleWorld)

    fun edgeIntersectsViewport(
        x1: Float,
        y1: Float,
        x2: Float,
        y2: Float,
        visibleWorld: WorldRect,
        curveMarginWorld: Float = 80f
    ): Boolean {
        val m = curveMarginWorld.coerceAtLeast(0f)
        return WorldRect(
            left = min(x1, x2) - m,
            top = min(y1, y2) - m,
            right = max(x1, x2) + m,
            bottom = max(y1, y2) + m
        ).intersects(visibleWorld)
    }

    fun computeFitToView(
        contentBounds: WorldRect?,
        viewportWidthPx: Float,
        viewportHeightPx: Float,
        paddingPx: Float = 64f,
        maxFitZoom: Float = 1.25f
    ): CameraTransform {
        if (contentBounds == null || viewportWidthPx <= 1f || viewportHeightPx <= 1f) {
            return CameraTransform(panX = 64f, panY = 64f, zoom = 1f)
        }
        val availW = (viewportWidthPx - paddingPx * 2f).coerceAtLeast(120f)
        val availH = (viewportHeightPx - paddingPx * 2f).coerceAtLeast(120f)
        val contentW = contentBounds.width.coerceAtLeast(220f)
        val contentH = contentBounds.height.coerceAtLeast(120f)
        val zoom = min(availW / contentW, availH / contentH)
            .coerceIn(MIN_ZOOM, min(MAX_ZOOM, maxFitZoom))
        val centerX = (contentBounds.left + contentBounds.right) * 0.5f
        val centerY = (contentBounds.top + contentBounds.bottom) * 0.5f
        return CameraTransform(
            panX = viewportWidthPx * 0.5f - centerX * zoom,
            panY = viewportHeightPx * 0.5f - centerY * zoom,
            zoom = zoom
        )
    }
}

/**
 * Stable Compose camera state container designed for ZERO-RECOMPOSITION pan/zoom/fling.
 *
 * CRITICAL CONTRACT:
 * - Do NOT read `panX`, `panY`, or `zoom` inside the Composable body of `MindMapCanvas`
 *   or node list items.
 * - Read them ONLY inside `Modifier.graphicsLayer { ... }`, `Canvas { ... }` draw blocks,
 *   or `pointerInput` gesture handlers so pan/zoom/fling runs strictly in the GPU Draw Phase
 *   at 60/120FPS without triggering Composable recomposition or layout passes.
 */
@Stable
class MindMapCameraState(
    initialPanX: Float = 64f,
    initialPanY: Float = 64f,
    initialZoom: Float = 1f
) {
    var panX by mutableFloatStateOf(initialPanX)
    var panY by mutableFloatStateOf(initialPanY)
    var zoom by mutableFloatStateOf(MindMapCameraMath.clampZoom(initialZoom))

    fun snapshot(): CameraTransform = CameraTransform(panX = panX, panY = panY, zoom = zoom)

    fun setTransform(next: CameraTransform) {
        panX = next.panX
        panY = next.panY
        zoom = MindMapCameraMath.clampZoom(next.zoom)
    }

    fun panBy(dxPx: Float, dyPx: Float) {
        if (dxPx.isFinite()) panX += dxPx
        if (dyPx.isFinite()) panY += dyPx
    }

    fun applyCentroidGesture(
        centroidX: Float,
        centroidY: Float,
        zoomFactor: Float,
        panDeltaX: Float,
        panDeltaY: Float
    ) {
        val next = MindMapCameraMath.applyCentroidZoomAndPan(
            current = snapshot(),
            centroidX = centroidX,
            centroidY = centroidY,
            zoomFactor = zoomFactor,
            panDeltaX = panDeltaX,
            panDeltaY = panDeltaY
        )
        panX = next.panX
        panY = next.panY
        zoom = next.zoom
    }

    fun resetZoomAroundViewportCenter(viewportWidthPx: Float, viewportHeightPx: Float) {
        if (viewportWidthPx <= 1f || viewportHeightPx <= 1f) {
            zoom = 1f
            return
        }
        val factor = 1f / MindMapCameraMath.clampZoom(zoom)
        applyCentroidGesture(
            centroidX = viewportWidthPx * 0.5f,
            centroidY = viewportHeightPx * 0.5f,
            zoomFactor = factor,
            panDeltaX = 0f,
            panDeltaY = 0f
        )
    }
}
