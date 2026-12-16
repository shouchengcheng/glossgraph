package com.glossgraph.android.ui.mindmap

import android.os.SystemClock
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.hapticfeedback.HapticFeedback
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.dp
import kotlin.math.abs
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch

/**
 * Draw-phase-only visual state for a single MindMap card's 500ms hold-to-drag lifecycle.
 * Read exclusively inside `Modifier.graphicsLayer` and `drawWithContent` so holding progress
 * and 60/120FPS drag translation incur ZERO node recompositions.
 */
@Stable
class CardHoldVisualState {
    var chargeProgress: Float by mutableFloatStateOf(0f)
        internal set

    var isDragging: Boolean by mutableStateOf(false)
        internal set

    var dragOffsetWorldX: Float by mutableFloatStateOf(0f)
        internal set

    var dragOffsetWorldY: Float by mutableFloatStateOf(0f)
        internal set

    fun reset() {
        chargeProgress = 0f
        isDragging = false
        dragOffsetWorldX = 0f
        dragOffsetWorldY = 0f
    }
}

/**
 * Canvas-wide lightweight draw-phase drag state shared between the card `graphicsLayer` layer
 * and the edge `Canvas` layer.
 *
 * Read exclusively inside Draw / `graphicsLayer` phases so `PointerMove` updates at 60/120FPS
 * trigger ZERO node recompositions while keeping tree edges and backlinks pixel-locked to cards.
 */
@Stable
class MindMapSharedDragState {
    var draggingNodeId: String? by mutableStateOf(null)
        internal set

    var dragWorldDx: Float by mutableFloatStateOf(0f)
        internal set

    var dragWorldDy: Float by mutableFloatStateOf(0f)
        internal set

    var pendingCommitNodeId: String? by mutableStateOf(null)
        internal set

    var pendingFinalWorldX: Float by mutableFloatStateOf(0f)
        internal set

    var pendingFinalWorldY: Float by mutableFloatStateOf(0f)
        internal set

    fun startDrag(nodeId: String) {
        pendingCommitNodeId = null
        draggingNodeId = nodeId
        dragWorldDx = 0f
        dragWorldDy = 0f
    }

    fun updateDragDelta(nodeId: String, worldDx: Float, worldDy: Float) {
        if (draggingNodeId != nodeId) {
            draggingNodeId = nodeId
        }
        dragWorldDx = worldDx
        dragWorldDy = worldDy
    }

    /**
     * Transitions from active drag to pending-commit final world coordinates atomically so
     * neither the card nor its incident edges flicker back for 1 frame before snapshot recomposition.
     */
    fun markCommitted(nodeId: String, finalWorldX: Float, finalWorldY: Float) {
        pendingCommitNodeId = nodeId
        pendingFinalWorldX = finalWorldX
        pendingFinalWorldY = finalWorldY
        if (draggingNodeId == nodeId) {
            draggingNodeId = null
            dragWorldDx = 0f
            dragWorldDy = 0f
        }
    }

    fun clearPendingCommitIfApplied(nodeId: String, snapshotX: Float, snapshotY: Float) {
        if (pendingCommitNodeId == nodeId &&
            abs(snapshotX - pendingFinalWorldX) < 0.5f &&
            abs(snapshotY - pendingFinalWorldY) < 0.5f
        ) {
            pendingCommitNodeId = null
        }
    }

    fun clear(nodeId: String? = null) {
        if (nodeId == null || draggingNodeId == nodeId) {
            draggingNodeId = null
            dragWorldDx = 0f
            dragWorldDy = 0f
        }
        if (nodeId == null || pendingCommitNodeId == nodeId) {
            pendingCommitNodeId = null
        }
    }

    fun activeEdgeFollowNodeId(): String? = draggingNodeId ?: pendingCommitNodeId

    fun effectiveWorldOffsetX(nodeId: String, baseX: Float): Float = when {
        draggingNodeId == nodeId -> dragWorldDx
        pendingCommitNodeId == nodeId -> pendingFinalWorldX - baseX
        else -> 0f
    }

    fun effectiveWorldOffsetY(nodeId: String, baseY: Float): Float = when {
        draggingNodeId == nodeId -> dragWorldDy
        pendingCommitNodeId == nodeId -> pendingFinalWorldY - baseY
        else -> 0f
    }

    fun effectiveWorldPosition(nodeId: String, baseX: Float, baseY: Float): WorldPoint =
        MindMapEdgeGeometry.effectiveNodePositionWithPendingCommit(
            nodeId = nodeId,
            baseX = baseX,
            baseY = baseY,
            draggingNodeId = draggingNodeId,
            dragWorldDx = dragWorldDx,
            dragWorldDy = dragWorldDy,
            pendingCommitNodeId = pendingCommitNodeId,
            pendingFinalX = pendingFinalWorldX,
            pendingFinalY = pendingFinalWorldY
        )
}

/**
 * Compose gesture modifier wired to [CardHoldDragStateMachine]:
 * - MUST be placed BEFORE `.graphicsLayer { translationX = ... }`
 *   so pointer coordinates stay in the card's stationary local world frame (zero oscillation).
 * - During the `0..500ms` holding phase, pointer events are NOT consumed so the parent
 *   `MindMapGestureModifier` seamlessly takes over single-finger canvas pan (move > touchSlop)
 *   or two-finger pinch zoom (2nd pointer down) without stutter or jump.
 * - At `500ms`, triggers [HapticFeedbackType.LongPress], elevates the card (`scale = 1.04f`),
 *   and publishes `(draggingNodeId, dragWorldDx, dragWorldDy)` to [sharedDragState] for
 *   zero-recomposition GPU card + edge Canvas synchronization.
 * - On `PointerUp`: atomically commits final world coordinates without 1-frame flicker.
 * - On `PointerCancel`: losslessly rolls back both card visualState and sharedDragState.
 */
fun Modifier.cardHoldToDrag(
    nodeId: String,
    enabled: Boolean,
    dragAllowedProvider: () -> Boolean,
    origWorldPositionProvider: () -> Pair<Float, Float>,
    camera: MindMapCameraState,
    visualState: CardHoldVisualState,
    sharedDragState: MindMapSharedDragState,
    hapticFeedback: HapticFeedback,
    coroutineScope: CoroutineScope,
    density: Density,
    onTapNode: () -> Unit,
    onCommitMove: (String, Float, Float) -> Unit
): Modifier = this.pointerInput(nodeId, enabled) {
    if (!enabled) return@pointerInput

    val minSlopPx = with(density) { CardHoldDragConstants.MIN_TOUCH_SLOP_DP.dp.toPx() }
    val maxSlopPx = with(density) { CardHoldDragConstants.MAX_TOUCH_SLOP_DP.dp.toPx() }
    val touchSlopPx = viewConfiguration.touchSlop.coerceIn(minSlopPx, maxSlopPx)
    val stateMachine = CardHoldDragStateMachine()

    awaitEachGesture {
        val firstDown = awaitFirstDown(requireUnconsumed = false)
        // Do NOT consume firstDown so parent canvas gesture detector remains armed for handoff.
        val downZoom = camera.zoom.coerceAtLeast(MindMapCameraMath.MIN_ZOOM)
        val (origWorldX, origWorldY) = origWorldPositionProvider()
        val downNowMs = SystemClock.uptimeMillis()
        val downScreenX = firstDown.position.x * downZoom
        val downScreenY = firstDown.position.y * downZoom

        stateMachine.onPrimaryDown(
            nodeId = nodeId,
            pointerId = firstDown.id.value,
            screenX = downScreenX,
            screenY = downScreenY,
            origWorldX = origWorldX,
            origWorldY = origWorldY,
            nowMs = downNowMs,
            dragAllowed = dragAllowedProvider()
        )
        visualState.reset()

        var holdTickerJob: Job? = coroutineScope.launch {
            while (isActive) {
                delay(16L)
                val effect = stateMachine.onTimerTick(SystemClock.uptimeMillis())
                when (effect) {
                    is CardHoldDragEffect.HoldingProgress -> {
                        visualState.chargeProgress = effect.progress
                    }

                    is CardHoldDragEffect.DragActivated -> {
                        visualState.chargeProgress = 0f
                        visualState.isDragging = true
                        visualState.dragOffsetWorldX = 0f
                        visualState.dragOffsetWorldY = 0f
                        sharedDragState.startDrag(nodeId)
                        hapticFeedback.performHapticFeedback(HapticFeedbackType.LongPress)
                        break
                    }

                    else -> {
                        if (stateMachine.phase !is CardHoldDragPhase.Holding) break
                    }
                }
            }
        }

        try {
            while (true) {
                val event = awaitPointerEvent(PointerEventPass.Main)
                val pressedChanges = event.changes.filter { it.pressed }
                val primaryChange = event.changes.firstOrNull { it.id == firstDown.id }

                // Detect PointerCancel / external consumption interruption during active drag
                if (primaryChange == null || (primaryChange.isConsumed && stateMachine.phase is CardHoldDragPhase.Dragging)) {
                    holdTickerJob?.cancel()
                    holdTickerJob = null
                    stateMachine.onPointerCancel()
                    sharedDragState.clear(nodeId)
                    visualState.reset()
                    break
                }

                // Multi-touch detected during Holding -> cancel hold & hand off to canvas pinch
                if (pressedChanges.size >= 2 && stateMachine.phase is CardHoldDragPhase.Holding) {
                    holdTickerJob?.cancel()
                    holdTickerJob = null
                    stateMachine.onAdditionalPointerDown()
                    sharedDragState.clear(nodeId)
                    visualState.reset()
                    break
                }

                // Primary finger released
                if (!primaryChange.pressed) {
                    holdTickerJob?.cancel()
                    holdTickerJob = null
                    val wasCancelledBySystem = primaryChange.isConsumed &&
                        stateMachine.phase is CardHoldDragPhase.Dragging
                    if (wasCancelledBySystem) {
                        stateMachine.onPointerCancel()
                        sharedDragState.clear(nodeId)
                        visualState.reset()
                    } else {
                        when (val upEffect = stateMachine.onPointerUp(firstDown.id.value)) {
                            is CardHoldDragEffect.TapSelect -> {
                                primaryChange.consume()
                                sharedDragState.clear(nodeId)
                                visualState.reset()
                                onTapNode()
                            }

                            is CardHoldDragEffect.CommitMove -> {
                                primaryChange.consume()
                                // Atomically hand off final coordinates before snapshot recomposes (0-flicker)
                                sharedDragState.markCommitted(
                                    nodeId = upEffect.nodeId,
                                    finalWorldX = upEffect.finalWorldX,
                                    finalWorldY = upEffect.finalWorldY
                                )
                                visualState.reset()
                                onCommitMove(
                                    upEffect.nodeId,
                                    upEffect.finalWorldX,
                                    upEffect.finalWorldY
                                )
                            }

                            else -> {
                                sharedDragState.clear(nodeId)
                                visualState.reset()
                            }
                        }
                    }
                    break
                }

                // Primary finger moving
                val currentZoom = camera.zoom.coerceAtLeast(MindMapCameraMath.MIN_ZOOM)
                val screenX = primaryChange.position.x * currentZoom
                val screenY = primaryChange.position.y * currentZoom

                when (
                    val moveEffect = stateMachine.onPointerMove(
                        pointerId = firstDown.id.value,
                        screenX = screenX,
                        screenY = screenY,
                        nowMs = SystemClock.uptimeMillis(),
                        zoom = currentZoom,
                        touchSlopPx = touchSlopPx
                    )
                ) {
                    is CardHoldDragEffect.HandOffToCanvasPan -> {
                        holdTickerJob?.cancel()
                        holdTickerJob = null
                        sharedDragState.clear(nodeId)
                        visualState.reset()
                        // Do NOT consume primaryChange: canvas gesture takes over seamlessly.
                        break
                    }

                    is CardHoldDragEffect.HoldingProgress -> {
                        visualState.chargeProgress = moveEffect.progress
                    }

                    is CardHoldDragEffect.DragActivated -> {
                        holdTickerJob?.cancel()
                        holdTickerJob = null
                        visualState.chargeProgress = 0f
                        visualState.isDragging = true
                        visualState.dragOffsetWorldX = 0f
                        visualState.dragOffsetWorldY = 0f
                        sharedDragState.startDrag(nodeId)
                        hapticFeedback.performHapticFeedback(HapticFeedbackType.LongPress)
                        primaryChange.consume()
                    }

                    is CardHoldDragEffect.DragMoved -> {
                        primaryChange.consume()
                        visualState.dragOffsetWorldX = moveEffect.dragWorldDx
                        visualState.dragOffsetWorldY = moveEffect.dragWorldDy
                        sharedDragState.updateDragDelta(
                            nodeId = moveEffect.nodeId,
                            worldDx = moveEffect.dragWorldDx,
                            worldDy = moveEffect.dragWorldDy
                        )
                    }

                    else -> Unit
                }
            }
        } finally {
            holdTickerJob?.cancel()
            if (stateMachine.phase is CardHoldDragPhase.Dragging) {
                stateMachine.onPointerCancel()
                sharedDragState.clear(nodeId)
            } else {
                stateMachine.reset()
                if (sharedDragState.draggingNodeId == nodeId) {
                    sharedDragState.clear(nodeId)
                }
            }
            visualState.reset()
        }
    }
}
