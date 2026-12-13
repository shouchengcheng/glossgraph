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
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch

/**
 * Draw-phase-only visual state for a single MindMap card's 1000ms hold-to-drag lifecycle.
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
 * Compose gesture modifier wired to [CardHoldDragStateMachine]:
 * - MUST be placed BEFORE `.graphicsLayer { translationX = visualState.dragOffsetWorldX; ... }`
 *   so pointer coordinates stay in the card's stationary local world frame (zero oscillation).
 * - During the `0..1000ms` holding phase, pointer events are NOT consumed so the parent
 *   `MindMapGestureModifier` seamlessly takes over single-finger canvas pan (move > touchSlop)
 *   or two-finger pinch zoom (2nd pointer down) without stutter or jump.
 * - At `1000ms`, triggers [HapticFeedbackType.LongPress], elevates the card (`scale = 1.04f`),
 *   and consumes pointer events exclusively for zero-recomposition GPU card dragging.
 * - On `PointerUp`: commits final world coordinates once.
 * - On `PointerCancel`: losslessly rolls back `visualState` to original position with zero DB writes.
 */
fun Modifier.cardHoldToDrag(
    nodeId: String,
    enabled: Boolean,
    dragAllowedProvider: () -> Boolean,
    origWorldPositionProvider: () -> Pair<Float, Float>,
    camera: MindMapCameraState,
    visualState: CardHoldVisualState,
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
                    visualState.reset()
                    break
                }

                // Multi-touch detected during Holding -> cancel hold & hand off to canvas pinch
                if (pressedChanges.size >= 2 && stateMachine.phase is CardHoldDragPhase.Holding) {
                    holdTickerJob?.cancel()
                    holdTickerJob = null
                    stateMachine.onAdditionalPointerDown()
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
                        visualState.reset()
                    } else {
                        when (val upEffect = stateMachine.onPointerUp(firstDown.id.value)) {
                            is CardHoldDragEffect.TapSelect -> {
                                primaryChange.consume()
                                visualState.reset()
                                onTapNode()
                            }

                            is CardHoldDragEffect.CommitMove -> {
                                primaryChange.consume()
                                visualState.reset()
                                onCommitMove(
                                    upEffect.nodeId,
                                    upEffect.finalWorldX,
                                    upEffect.finalWorldY
                                )
                            }

                            else -> {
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
                        hapticFeedback.performHapticFeedback(HapticFeedbackType.LongPress)
                        primaryChange.consume()
                    }

                    is CardHoldDragEffect.DragMoved -> {
                        primaryChange.consume()
                        visualState.dragOffsetWorldX = moveEffect.dragWorldDx
                        visualState.dragOffsetWorldY = moveEffect.dragWorldDy
                    }

                    else -> Unit
                }
            }
        } finally {
            holdTickerJob?.cancel()
            if (stateMachine.phase is CardHoldDragPhase.Dragging) {
                stateMachine.onPointerCancel()
            } else {
                stateMachine.reset()
            }
            visualState.reset()
        }
    }
}
