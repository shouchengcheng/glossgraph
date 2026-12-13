package com.glossgraph.android.ui.mindmap

import androidx.compose.animation.core.AnimationState
import androidx.compose.animation.core.animateDecay
import androidx.compose.animation.splineBasedDecay
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.calculateCentroid
import androidx.compose.foundation.gestures.calculateCentroidSize
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.positionChanged
import androidx.compose.ui.input.pointer.util.VelocityTracker
import androidx.compose.ui.unit.Density
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import kotlin.math.abs
import kotlin.math.hypot

/**
 * Unified 60/120FPS MindMap camera gesture recognizer built on `awaitEachGesture`:
 * - Single-finger drag: smooth translation without triggering recomposition.
 * - Two-finger pinch: scales within `0.15x..4.0x` strictly anchored on the two-finger centroid.
 * - Pointer-count handoff (2 -> 1 or 1 -> 2): re-anchors centroid via `safeCentroidDelta`
 *   so lifting one finger NEVER produces a camera jump.
 * - Inertial fling: uses `VelocityTracker` + `splineBasedDecay` on single-finger release,
 *   instantly cancelled on any subsequent touch down.
 * - Zero disk or SQLite writes occur during camera gestures.
 */
fun Modifier.mindMapCameraGestures(
    camera: MindMapCameraState,
    coroutineScope: CoroutineScope,
    density: Density,
    onTapEmpty: () -> Unit = {}
): Modifier = this.pointerInput(camera, density) {
    var activeFlingJob: Job? = null
    val decaySpec = splineBasedDecay<Float>(density)
    val touchSlop = viewConfiguration.touchSlop

    awaitEachGesture {
        val firstDown = awaitFirstDown(requireUnconsumed = false)
        // Instantly interrupt any running inertial fling on any new touch
        activeFlingJob?.cancel()
        activeFlingJob = null

        val velocityTracker = VelocityTracker()
        velocityTracker.addPosition(firstDown.uptimeMillis, firstDown.position)

        var prevPointerCount = 1
        var prevCentroid = firstDown.position
        var prevSpan = 0f
        var totalTravelPx = 0f
        var didPinch = false
        var startedPan = false
        var consumedByChild = firstDown.isConsumed

        while (true) {
            val event = awaitPointerEvent()
            if (event.changes.any { it.isConsumed }) {
                consumedByChild = true
            }
            val pressed = event.changes.filter { it.pressed }
            if (pressed.isEmpty()) break

            // If a child node already consumed the pointer (e.g., 1s-unlocked card drag), yield cleanly
            if (pressed.any { it.isConsumed }) {
                velocityTracker.resetTracking()
                prevPointerCount = pressed.size
                continue
            }

            val currentCount = pressed.size
            val centroid = event.calculateCentroid(useCurrent = true)
            if (centroid == Offset.Unspecified) continue

            val pointerCountChanged = currentCount != prevPointerCount
            if (pointerCountChanged) {
                // Re-anchor cleanly on pointer count transitions (2 -> 1 or 1 -> 2) with zero jump
                prevPointerCount = currentCount
                prevCentroid = centroid
                prevSpan = if (currentCount >= 2) {
                    event.calculateCentroidSize(useCurrent = true)
                } else {
                    0f
                }
                if (currentCount >= 2) {
                    didPinch = true
                    velocityTracker.resetTracking()
                } else {
                    velocityTracker.resetTracking()
                    val single = pressed.first()
                    velocityTracker.addPosition(single.uptimeMillis, single.position)
                }
                pressed.forEach { if (it.positionChanged()) it.consume() }
                continue
            }

            val (dx, dy) = MindMapCameraMath.safeCentroidDelta(
                previousCentroidX = prevCentroid.x,
                previousCentroidY = prevCentroid.y,
                currentCentroidX = centroid.x,
                currentCentroidY = centroid.y,
                pointerCountChanged = false
            )

            if (currentCount >= 2) {
                didPinch = true
                startedPan = true
                val span = event.calculateCentroidSize(useCurrent = true)
                val zoomFactor = if (prevSpan > 8f && span > 8f) {
                    (span / prevSpan).coerceIn(0.65f, 1.55f)
                } else {
                    1f
                }
                camera.applyCentroidGesture(
                    centroidX = centroid.x,
                    centroidY = centroid.y,
                    zoomFactor = zoomFactor,
                    panDeltaX = dx,
                    panDeltaY = dy
                )
                prevCentroid = centroid
                prevSpan = span
                pressed.forEach { if (it.positionChanged()) it.consume() }
            } else {
                val single = pressed.first()
                totalTravelPx += hypot(dx, dy)
                if (!startedPan && totalTravelPx >= touchSlop) {
                    startedPan = true
                }
                if (startedPan) {
                    camera.panBy(dx, dy)
                    velocityTracker.addPosition(single.uptimeMillis, single.position)
                    if (single.positionChanged()) single.consume()
                }
                prevCentroid = centroid
            }
        }

        if (!startedPan && !didPinch && !consumedByChild) {
            onTapEmpty()
        } else if (startedPan && !didPinch) {
            val velocity = velocityTracker.calculateVelocity()
            val vx = velocity.x
            val vy = velocity.y
            if (hypot(vx, vy) > 120f) {
                activeFlingJob = coroutineScope.launch {
                    val xJob = launch {
                        if (abs(vx) > 40f) {
                            var lastVal = 0f
                            AnimationState(initialValue = 0f, initialVelocity = vx)
                                .animateDecay(decaySpec) {
                                    val delta = value - lastVal
                                    lastVal = value
                                    camera.panBy(delta, 0f)
                                }
                        }
                    }
                    val yJob = launch {
                        if (abs(vy) > 40f) {
                            var lastVal = 0f
                            AnimationState(initialValue = 0f, initialVelocity = vy)
                                .animateDecay(decaySpec) {
                                    val delta = value - lastVal
                                    lastVal = value
                                    camera.panBy(0f, delta)
                                }
                        }
                    }
                    xJob.join()
                    yJob.join()
                }
            }
        }
    }
}
