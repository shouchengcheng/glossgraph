package com.glossgraph.android

import com.glossgraph.android.ui.mindmap.CanvasHandOffReason
import com.glossgraph.android.ui.mindmap.CardHoldDragConstants
import com.glossgraph.android.ui.mindmap.CardHoldDragEffect
import com.glossgraph.android.ui.mindmap.CardHoldDragPhase
import com.glossgraph.android.ui.mindmap.CardHoldDragStateMachine
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class CardHoldDragStateMachineTest {

    @Test
    fun shortTapWithin500msAndSlopSelectsCard() {
        val sm = CardHoldDragStateMachine()
        assertEquals(500L, CardHoldDragConstants.CARD_DRAG_HOLD_TIMEOUT_MS)
        sm.onPrimaryDown("nod-1", 1L, 100f, 100f, 320f, 180f, nowMs = 0L)
        // Small micro-jitter within touchSlop (11px) at 180ms -> still silent
        val moveEff = sm.onPointerMove(1L, 104f, 103f, nowMs = 180L, zoom = 1f, touchSlopPx = 11f)
        assertTrue(moveEff is CardHoldDragEffect.HoldingProgress)
        assertEquals(0f, (moveEff as CardHoldDragEffect.HoldingProgress).progress, 1e-4f)

        val upEff = sm.onPointerUp(1L)
        assertEquals(CardHoldDragEffect.TapSelect("nod-1"), upEff)
        assertEquals(CardHoldDragPhase.Idle, sm.phase)
    }

    @Test
    fun swipeBeyondTouchSlopBefore500msHandsOffToCanvasPan() {
        val sm = CardHoldDragStateMachine()
        sm.onPrimaryDown("nod-1", 1L, 100f, 100f, 320f, 180f, nowMs = 0L)

        // Move 16px (> 11px slop) at 250ms -> immediately hand off to canvas pan
        val moveEff = sm.onPointerMove(1L, 116f, 100f, nowMs = 250L, zoom = 1f, touchSlopPx = 11f)
        assertEquals(CardHoldDragEffect.HandOffToCanvasPan("nod-1"), moveEff)
        assertEquals(
            CardHoldDragPhase.CancelledToCanvas("nod-1", CanvasHandOffReason.MovedBeyondSlop),
            sm.phase
        )

        // Timer passing 500ms must NOT activate dragging after handoff
        assertEquals(CardHoldDragEffect.None, sm.onTimerTick(700L))
        // Lifting finger returns cleanly to Idle without TapSelect or CommitMove
        assertEquals(CardHoldDragEffect.None, sm.onPointerUp(1L))
        assertEquals(CardHoldDragPhase.Idle, sm.phase)
    }

    @Test
    fun secondFingerBefore500msHandsOffToCanvasPinch() {
        val sm = CardHoldDragStateMachine()
        sm.onPrimaryDown("nod-2", 1L, 200f, 200f, 400f, 120f, nowMs = 0L)
        sm.onTimerTick(300L)

        val pinchEff = sm.onAdditionalPointerDown()
        assertEquals(CardHoldDragEffect.HandOffToCanvasPinch("nod-2"), pinchEff)
        assertEquals(
            CardHoldDragPhase.CancelledToCanvas("nod-2", CanvasHandOffReason.MultiTouchDetected),
            sm.phase
        )
        assertEquals(CardHoldDragEffect.None, sm.onTimerTick(800L))
        assertEquals(CardHoldDragEffect.None, sm.onPointerUp(1L))
    }

    @Test
    fun holding500msWithMicroJitterActivatesDragAndCommitsOnPointerUp() {
        val sm = CardHoldDragStateMachine()
        sm.onPrimaryDown("nod-3", 1L, 150f, 220f, 500f, 300f, nowMs = 1000L)

        // 0..200ms silent
        val p150 = sm.onTimerTick(1150L) as CardHoldDragEffect.HoldingProgress
        assertEquals(0f, p150.progress, 1e-4f)

        // 350ms elapsed -> 50% progress between 200ms and 500ms
        val p350 = sm.onTimerTick(1350L) as CardHoldDragEffect.HoldingProgress
        assertEquals(0.5f, p350.progress, 1e-4f)

        // Micro-jitter inside 11px radius must NOT cancel hold
        val jitterEff = sm.onPointerMove(1L, 156f, 225f, nowMs = 1450L, zoom = 2f, touchSlopPx = 11f)
        assertTrue(jitterEff is CardHoldDragEffect.HoldingProgress)
        assertTrue((jitterEff as CardHoldDragEffect.HoldingProgress).progress > 0.8f)

        // Exactly 500ms elapsed -> unlock drag!
        val activateEff = sm.onTimerTick(1500L)
        assertEquals(CardHoldDragEffect.DragActivated("nod-3", 500f, 300f), activateEff)
        assertTrue(sm.phase is CardHoldDragPhase.Dragging)

        // Drag 80px right, 40px down at zoom 2.0 -> +40, +20 in world space from jittered anchor (156, 225)
        val dragEff = sm.onPointerMove(1L, 236f, 265f, nowMs = 1550L, zoom = 2f, touchSlopPx = 11f)
        assertTrue(dragEff is CardHoldDragEffect.DragMoved)
        val moved = dragEff as CardHoldDragEffect.DragMoved
        assertEquals(40f, moved.dragWorldDx, 1e-3f)
        assertEquals(20f, moved.dragWorldDy, 1e-3f)
        assertEquals(540f, moved.currentWorldX, 1e-3f)
        assertEquals(320f, moved.currentWorldY, 1e-3f)

        val commitEff = sm.onPointerUp(1L)
        assertEquals(CardHoldDragEffect.CommitMove("nod-3", 540f, 320f), commitEff)
        assertEquals(CardHoldDragPhase.Idle, sm.phase)
    }

    @Test
    fun pointerCancelDuringActiveDragRollsBackLosslessly() {
        val sm = CardHoldDragStateMachine()
        sm.onPrimaryDown("nod-4", 7L, 50f, 50f, 120f, 240f, nowMs = 0L)
        assertEquals(
            CardHoldDragEffect.DragActivated("nod-4", 120f, 240f),
            sm.onTimerTick(CardHoldDragConstants.CARD_DRAG_HOLD_TIMEOUT_MS)
        )
        sm.onPointerMove(7L, 190f, 110f, nowMs = 600L, zoom = 1f, touchSlopPx = 11f)

        val cancelEff = sm.onPointerCancel()
        assertEquals(CardHoldDragEffect.Rollback("nod-4", 120f, 240f), cancelEff)
        assertEquals(CardHoldDragPhase.Idle, sm.phase)
    }

    @Test
    fun disabledDragStillAllowsTapAndCanvasHandoffWithoutActivatingDrag() {
        val sm = CardHoldDragStateMachine()
        sm.onPrimaryDown("nod-5", 1L, 10f, 10f, 0f, 0f, nowMs = 0L, dragAllowed = false)
        assertEquals(CardHoldDragEffect.None, sm.onTimerTick(800L))
        assertEquals(CardHoldDragEffect.TapSelect("nod-5"), sm.onPointerUp(1L))
    }
}
