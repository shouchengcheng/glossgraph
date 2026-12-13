package com.glossgraph.android.ui.mindmap

import kotlin.math.hypot

/**
 * Pure Kotlin state machine for MindMap card "hold 1000ms to activate drag" gesture.
 *
 * Design invariants:
 * - Zero Android/Compose UI dependencies so every transition is deterministically unit-testable.
 * - Hold threshold is fixed at [CARD_DRAG_HOLD_TIMEOUT_MS] (1000ms).
 * - `0..200ms` emits 0 progress (silent, so normal single taps feel instant and clean).
 * - `200..1000ms` maps monotonically from `0f` to `1f` for minimalist low-saturation progress UI.
 * - Micro-jitter within `touchSlopPx` (10–12dp) does NOT cancel the 1000ms hold timer.
 * - Moving beyond `touchSlopPx` before 1000ms immediately cancels and hands off to canvas pan.
 * - Adding a 2nd finger before 1000ms immediately cancels and hands off to 2-finger pinch zoom.
 * - `PointerUp` during `Holding` triggers normal card tap selection (`TapSelect`).
 * - `PointerUp` during `Dragging` commits the final world position once (`CommitMove`).
 * - `PointerCancel` during `Dragging` rolls back losslessly to original world coordinates (`Rollback`).
 */
object CardHoldDragConstants {
    const val CARD_DRAG_HOLD_TIMEOUT_MS: Long = 1000L
    const val CARD_DRAG_FEEDBACK_DELAY_MS: Long = 200L
    const val CARD_DRAG_LIFT_SCALE: Float = 1.04f
    const val MIN_TOUCH_SLOP_DP: Float = 10f
    const val MAX_TOUCH_SLOP_DP: Float = 12f
    const val DEFAULT_TOUCH_SLOP_PX: Float = 11f
}

enum class CanvasHandOffReason {
    MovedBeyondSlop,
    MultiTouchDetected
}

sealed interface CardHoldDragPhase {
    data object Idle : CardHoldDragPhase

    data class Holding(
        val nodeId: String,
        val pointerId: Long,
        val downScreenX: Float,
        val downScreenY: Float,
        val lastScreenX: Float,
        val lastScreenY: Float,
        val origWorldX: Float,
        val origWorldY: Float,
        val downTimeMs: Long,
        val dragAllowed: Boolean
    ) : CardHoldDragPhase

    data class Dragging(
        val nodeId: String,
        val pointerId: Long,
        val dragAnchorScreenX: Float,
        val dragAnchorScreenY: Float,
        val origWorldX: Float,
        val origWorldY: Float,
        val dragWorldDx: Float,
        val dragWorldDy: Float
    ) : CardHoldDragPhase

    data class CancelledToCanvas(
        val nodeId: String,
        val reason: CanvasHandOffReason
    ) : CardHoldDragPhase
}

sealed interface CardHoldDragEffect {
    data object None : CardHoldDragEffect
    data class HoldingProgress(val nodeId: String, val progress: Float) : CardHoldDragEffect
    data class HandOffToCanvasPan(val nodeId: String) : CardHoldDragEffect
    data class HandOffToCanvasPinch(val nodeId: String) : CardHoldDragEffect
    data class DragActivated(
        val nodeId: String,
        val origWorldX: Float,
        val origWorldY: Float
    ) : CardHoldDragEffect

    data class DragMoved(
        val nodeId: String,
        val dragWorldDx: Float,
        val dragWorldDy: Float,
        val currentWorldX: Float,
        val currentWorldY: Float
    ) : CardHoldDragEffect

    data class TapSelect(val nodeId: String) : CardHoldDragEffect
    data class CommitMove(
        val nodeId: String,
        val finalWorldX: Float,
        val finalWorldY: Float
    ) : CardHoldDragEffect

    data class Rollback(
        val nodeId: String,
        val origWorldX: Float,
        val origWorldY: Float
    ) : CardHoldDragEffect
}

class CardHoldDragStateMachine {
    var phase: CardHoldDragPhase = CardHoldDragPhase.Idle
        private set

    fun reset() {
        phase = CardHoldDragPhase.Idle
    }

    fun onPrimaryDown(
        nodeId: String,
        pointerId: Long,
        screenX: Float,
        screenY: Float,
        origWorldX: Float,
        origWorldY: Float,
        nowMs: Long,
        dragAllowed: Boolean = true
    ): CardHoldDragEffect {
        phase = CardHoldDragPhase.Holding(
            nodeId = nodeId,
            pointerId = pointerId,
            downScreenX = screenX,
            downScreenY = screenY,
            lastScreenX = screenX,
            lastScreenY = screenY,
            origWorldX = origWorldX,
            origWorldY = origWorldY,
            downTimeMs = nowMs,
            dragAllowed = dragAllowed
        )
        return CardHoldDragEffect.None
    }

    fun onAdditionalPointerDown(): CardHoldDragEffect {
        val current = phase
        if (current is CardHoldDragPhase.Holding) {
            phase = CardHoldDragPhase.CancelledToCanvas(
                nodeId = current.nodeId,
                reason = CanvasHandOffReason.MultiTouchDetected
            )
            return CardHoldDragEffect.HandOffToCanvasPinch(current.nodeId)
        }
        return CardHoldDragEffect.None
    }

    fun onPointerMove(
        pointerId: Long,
        screenX: Float,
        screenY: Float,
        nowMs: Long,
        zoom: Float,
        touchSlopPx: Float = CardHoldDragConstants.DEFAULT_TOUCH_SLOP_PX
    ): CardHoldDragEffect {
        val safeZoom = zoom.coerceAtLeast(MindMapCameraMath.MIN_ZOOM)
        return when (val current = phase) {
            is CardHoldDragPhase.Holding -> {
                if (current.pointerId != pointerId) return CardHoldDragEffect.None
                val dist = hypot(
                    (screenX - current.downScreenX).toDouble(),
                    (screenY - current.downScreenY).toDouble()
                ).toFloat()
                if (dist > touchSlopPx) {
                    phase = CardHoldDragPhase.CancelledToCanvas(
                        nodeId = current.nodeId,
                        reason = CanvasHandOffReason.MovedBeyondSlop
                    )
                    CardHoldDragEffect.HandOffToCanvasPan(current.nodeId)
                } else {
                    val updated = current.copy(lastScreenX = screenX, lastScreenY = screenY)
                    phase = updated
                    val elapsed = (nowMs - updated.downTimeMs).coerceAtLeast(0L)
                    if (updated.dragAllowed && elapsed >= CardHoldDragConstants.CARD_DRAG_HOLD_TIMEOUT_MS) {
                        activateDragging(updated)
                    } else if (updated.dragAllowed) {
                        CardHoldDragEffect.HoldingProgress(
                            nodeId = updated.nodeId,
                            progress = computeChargeProgress(elapsed)
                        )
                    } else {
                        CardHoldDragEffect.None
                    }
                }
            }

            is CardHoldDragPhase.Dragging -> {
                if (current.pointerId != pointerId) return CardHoldDragEffect.None
                val worldDx = (screenX - current.dragAnchorScreenX) / safeZoom
                val worldDy = (screenY - current.dragAnchorScreenY) / safeZoom
                phase = current.copy(dragWorldDx = worldDx, dragWorldDy = worldDy)
                CardHoldDragEffect.DragMoved(
                    nodeId = current.nodeId,
                    dragWorldDx = worldDx,
                    dragWorldDy = worldDy,
                    currentWorldX = current.origWorldX + worldDx,
                    currentWorldY = current.origWorldY + worldDy
                )
            }

            CardHoldDragPhase.Idle,
            is CardHoldDragPhase.CancelledToCanvas -> CardHoldDragEffect.None
        }
    }

    fun onTimerTick(nowMs: Long): CardHoldDragEffect {
        val current = phase as? CardHoldDragPhase.Holding ?: return CardHoldDragEffect.None
        if (!current.dragAllowed) return CardHoldDragEffect.None
        val elapsed = (nowMs - current.downTimeMs).coerceAtLeast(0L)
        return if (elapsed >= CardHoldDragConstants.CARD_DRAG_HOLD_TIMEOUT_MS) {
            activateDragging(current)
        } else {
            CardHoldDragEffect.HoldingProgress(
                nodeId = current.nodeId,
                progress = computeChargeProgress(elapsed)
            )
        }
    }

    fun onPointerUp(pointerId: Long): CardHoldDragEffect {
        return when (val current = phase) {
            is CardHoldDragPhase.Holding -> {
                if (current.pointerId != pointerId) return CardHoldDragEffect.None
                phase = CardHoldDragPhase.Idle
                CardHoldDragEffect.TapSelect(current.nodeId)
            }

            is CardHoldDragPhase.Dragging -> {
                if (current.pointerId != pointerId) return CardHoldDragEffect.None
                phase = CardHoldDragPhase.Idle
                CardHoldDragEffect.CommitMove(
                    nodeId = current.nodeId,
                    finalWorldX = current.origWorldX + current.dragWorldDx,
                    finalWorldY = current.origWorldY + current.dragWorldDy
                )
            }

            is CardHoldDragPhase.CancelledToCanvas -> {
                phase = CardHoldDragPhase.Idle
                CardHoldDragEffect.None
            }

            CardHoldDragPhase.Idle -> CardHoldDragEffect.None
        }
    }

    fun onPointerCancel(): CardHoldDragEffect {
        return when (val current = phase) {
            is CardHoldDragPhase.Dragging -> {
                phase = CardHoldDragPhase.Idle
                CardHoldDragEffect.Rollback(
                    nodeId = current.nodeId,
                    origWorldX = current.origWorldX,
                    origWorldY = current.origWorldY
                )
            }

            is CardHoldDragPhase.Holding,
            is CardHoldDragPhase.CancelledToCanvas -> {
                phase = CardHoldDragPhase.Idle
                CardHoldDragEffect.None
            }

            CardHoldDragPhase.Idle -> CardHoldDragEffect.None
        }
    }

    private fun activateDragging(holding: CardHoldDragPhase.Holding): CardHoldDragEffect.DragActivated {
        phase = CardHoldDragPhase.Dragging(
            nodeId = holding.nodeId,
            pointerId = holding.pointerId,
            dragAnchorScreenX = holding.lastScreenX,
            dragAnchorScreenY = holding.lastScreenY,
            origWorldX = holding.origWorldX,
            origWorldY = holding.origWorldY,
            dragWorldDx = 0f,
            dragWorldDy = 0f
        )
        return CardHoldDragEffect.DragActivated(
            nodeId = holding.nodeId,
            origWorldX = holding.origWorldX,
            origWorldY = holding.origWorldY
        )
    }

    companion object {
        fun computeChargeProgress(elapsedMs: Long): Float {
            if (elapsedMs <= CardHoldDragConstants.CARD_DRAG_FEEDBACK_DELAY_MS) return 0f
            val window = (CardHoldDragConstants.CARD_DRAG_HOLD_TIMEOUT_MS -
                CardHoldDragConstants.CARD_DRAG_FEEDBACK_DELAY_MS).toFloat()
            if (window <= 0f) return 1f
            return ((elapsedMs - CardHoldDragConstants.CARD_DRAG_FEEDBACK_DELAY_MS) / window)
                .coerceIn(0f, 1f)
        }
    }
}
