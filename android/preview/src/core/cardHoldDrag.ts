import { MINDMAP_MIN_ZOOM } from './mindmapCamera';

/**
 * Pure TypeScript state machine isomorphic to Kotlin `CardHoldDragStateMachine.kt`.
 *
 * Enforces the 500ms hold-to-drag contract for MindMap cards:
 * - `0..200ms`: silent (chargeProgress === 0), preserving crisp single-tap feel.
 * - `200..500ms`: monotonic 0..1 charge progress for minimalist edge indicator.
 * - `<500ms` release within `touchSlopPx`: TapSelect.
 * - `<500ms` move > `touchSlopPx` (10–12px): cancel hold, hand off seamlessly to canvas pan.
 * - `<500ms` 2nd pointer down: cancel hold, hand off seamlessly to 2-finger pinch zoom.
 * - `>=500ms` within `touchSlopPx`: activate drag with lift/haptic feedback.
 * - `PointerUp` while dragging: single atomic CommitMove.
 * - `PointerCancel` while dragging: lossless Rollback to original world coordinates.
 */
export const CARD_DRAG_HOLD_TIMEOUT_MS = 500;
export const CARD_DRAG_FEEDBACK_DELAY_MS = 200;
export const CARD_DRAG_LIFT_SCALE = 1.04;
export const DEFAULT_CARD_DRAG_TOUCH_SLOP_PX = 11;

export type CanvasHandOffReason = 'movedBeyondSlop' | 'multiTouchDetected';

export type CardHoldDragPhase =
  | { kind: 'idle' }
  | {
      kind: 'holding';
      nodeId: string;
      pointerId: number;
      downScreenX: number;
      downScreenY: number;
      lastScreenX: number;
      lastScreenY: number;
      origWorldX: number;
      origWorldY: number;
      downTimeMs: number;
      dragAllowed: boolean;
    }
  | {
      kind: 'dragging';
      nodeId: string;
      pointerId: number;
      dragAnchorScreenX: number;
      dragAnchorScreenY: number;
      origWorldX: number;
      origWorldY: number;
      dragWorldDx: number;
      dragWorldDy: number;
    }
  | {
      kind: 'cancelledToCanvas';
      nodeId: string;
      reason: CanvasHandOffReason;
    };

export type CardHoldDragEffect =
  | { kind: 'none' }
  | { kind: 'holdingProgress'; nodeId: string; progress: number }
  | { kind: 'handOffToCanvasPan'; nodeId: string }
  | { kind: 'handOffToCanvasPinch'; nodeId: string }
  | { kind: 'dragActivated'; nodeId: string; origWorldX: number; origWorldY: number }
  | {
      kind: 'dragMoved';
      nodeId: string;
      dragWorldDx: number;
      dragWorldDy: number;
      currentWorldX: number;
      currentWorldY: number;
    }
  | { kind: 'tapSelect'; nodeId: string }
  | { kind: 'commitMove'; nodeId: string; finalWorldX: number; finalWorldY: number }
  | { kind: 'rollback'; nodeId: string; origWorldX: number; origWorldY: number };

export function computeCardHoldChargeProgress(elapsedMs: number): number {
  if (elapsedMs <= CARD_DRAG_FEEDBACK_DELAY_MS) return 0;
  const windowMs = CARD_DRAG_HOLD_TIMEOUT_MS - CARD_DRAG_FEEDBACK_DELAY_MS;
  if (windowMs <= 0) return 1;
  return Math.max(0, Math.min(1, (elapsedMs - CARD_DRAG_FEEDBACK_DELAY_MS) / windowMs));
}

export class CardHoldDragStateMachine {
  private _phase: CardHoldDragPhase = { kind: 'idle' };

  get phase(): CardHoldDragPhase {
    return this._phase;
  }

  reset(): void {
    this._phase = { kind: 'idle' };
  }

  onPrimaryDown(
    nodeId: string,
    pointerId: number,
    screenX: number,
    screenY: number,
    origWorldX: number,
    origWorldY: number,
    nowMs: number,
    dragAllowed = true
  ): CardHoldDragEffect {
    this._phase = {
      kind: 'holding',
      nodeId,
      pointerId,
      downScreenX: screenX,
      downScreenY: screenY,
      lastScreenX: screenX,
      lastScreenY: screenY,
      origWorldX,
      origWorldY,
      downTimeMs: nowMs,
      dragAllowed,
    };
    return { kind: 'none' };
  }

  onAdditionalPointerDown(): CardHoldDragEffect {
    if (this._phase.kind === 'holding') {
      const nodeId = this._phase.nodeId;
      this._phase = {
        kind: 'cancelledToCanvas',
        nodeId,
        reason: 'multiTouchDetected',
      };
      return { kind: 'handOffToCanvasPinch', nodeId };
    }
    return { kind: 'none' };
  }

  onPointerMove(
    pointerId: number,
    screenX: number,
    screenY: number,
    nowMs: number,
    zoom: number,
    touchSlopPx = DEFAULT_CARD_DRAG_TOUCH_SLOP_PX
  ): CardHoldDragEffect {
    const safeZoom = Math.max(MINDMAP_MIN_ZOOM, zoom);
    if (this._phase.kind === 'holding') {
      if (this._phase.pointerId !== pointerId) return { kind: 'none' };
      const dist = Math.hypot(screenX - this._phase.downScreenX, screenY - this._phase.downScreenY);
      if (dist > touchSlopPx) {
        const nodeId = this._phase.nodeId;
        this._phase = {
          kind: 'cancelledToCanvas',
          nodeId,
          reason: 'movedBeyondSlop',
        };
        return { kind: 'handOffToCanvasPan', nodeId };
      }
      this._phase = {
        ...this._phase,
        lastScreenX: screenX,
        lastScreenY: screenY,
      };
      const elapsed = Math.max(0, nowMs - this._phase.downTimeMs);
      if (this._phase.dragAllowed && elapsed >= CARD_DRAG_HOLD_TIMEOUT_MS) {
        return this.activateDragging(this._phase);
      }
      if (this._phase.dragAllowed) {
        return {
          kind: 'holdingProgress',
          nodeId: this._phase.nodeId,
          progress: computeCardHoldChargeProgress(elapsed),
        };
      }
      return { kind: 'none' };
    }

    if (this._phase.kind === 'dragging') {
      if (this._phase.pointerId !== pointerId) return { kind: 'none' };
      const dragWorldDx = (screenX - this._phase.dragAnchorScreenX) / safeZoom;
      const dragWorldDy = (screenY - this._phase.dragAnchorScreenY) / safeZoom;
      this._phase = {
        ...this._phase,
        dragWorldDx,
        dragWorldDy,
      };
      return {
        kind: 'dragMoved',
        nodeId: this._phase.nodeId,
        dragWorldDx,
        dragWorldDy,
        currentWorldX: this._phase.origWorldX + dragWorldDx,
        currentWorldY: this._phase.origWorldY + dragWorldDy,
      };
    }

    return { kind: 'none' };
  }

  onTimerTick(nowMs: number): CardHoldDragEffect {
    if (this._phase.kind !== 'holding' || !this._phase.dragAllowed) {
      return { kind: 'none' };
    }
    const elapsed = Math.max(0, nowMs - this._phase.downTimeMs);
    if (elapsed >= CARD_DRAG_HOLD_TIMEOUT_MS) {
      return this.activateDragging(this._phase);
    }
    return {
      kind: 'holdingProgress',
      nodeId: this._phase.nodeId,
      progress: computeCardHoldChargeProgress(elapsed),
    };
  }

  onPointerUp(pointerId: number): CardHoldDragEffect {
    if (this._phase.kind === 'holding') {
      if (this._phase.pointerId !== pointerId) return { kind: 'none' };
      const nodeId = this._phase.nodeId;
      this._phase = { kind: 'idle' };
      return { kind: 'tapSelect', nodeId };
    }
    if (this._phase.kind === 'dragging') {
      if (this._phase.pointerId !== pointerId) return { kind: 'none' };
      const nodeId = this._phase.nodeId;
      const finalWorldX = this._phase.origWorldX + this._phase.dragWorldDx;
      const finalWorldY = this._phase.origWorldY + this._phase.dragWorldDy;
      this._phase = { kind: 'idle' };
      return { kind: 'commitMove', nodeId, finalWorldX, finalWorldY };
    }
    if (this._phase.kind === 'cancelledToCanvas') {
      this._phase = { kind: 'idle' };
      return { kind: 'none' };
    }
    return { kind: 'none' };
  }

  onPointerCancel(): CardHoldDragEffect {
    if (this._phase.kind === 'dragging') {
      const { nodeId, origWorldX, origWorldY } = this._phase;
      this._phase = { kind: 'idle' };
      return { kind: 'rollback', nodeId, origWorldX, origWorldY };
    }
    if (this._phase.kind !== 'idle') {
      this._phase = { kind: 'idle' };
    }
    return { kind: 'none' };
  }

  private activateDragging(
    holding: Extract<CardHoldDragPhase, { kind: 'holding' }>
  ): Extract<CardHoldDragEffect, { kind: 'dragActivated' }> {
    this._phase = {
      kind: 'dragging',
      nodeId: holding.nodeId,
      pointerId: holding.pointerId,
      dragAnchorScreenX: holding.lastScreenX,
      dragAnchorScreenY: holding.lastScreenY,
      origWorldX: holding.origWorldX,
      origWorldY: holding.origWorldY,
      dragWorldDx: 0,
      dragWorldDy: 0,
    };
    return {
      kind: 'dragActivated',
      nodeId: holding.nodeId,
      origWorldX: holding.origWorldX,
      origWorldY: holding.origWorldY,
    };
  }
}

export interface EdgeWorldPoint {
  x: number;
  y: number;
}

export interface TreeEdgeCubic {
  startX: number;
  startY: number;
  ctrl1X: number;
  ctrl1Y: number;
  ctrl2X: number;
  ctrl2Y: number;
  endX: number;
  endY: number;
}

export interface BacklinkEdgeQuad {
  startX: number;
  startY: number;
  ctrlX: number;
  ctrlY: number;
  endX: number;
  endY: number;
}

export function effectiveNodePosition(
  nodeId: string,
  baseX: number,
  baseY: number,
  draggingNodeId: string | null,
  dragWorldDx: number,
  dragWorldDy: number
): EdgeWorldPoint {
  if (draggingNodeId !== null && nodeId === draggingNodeId) {
    return { x: baseX + dragWorldDx, y: baseY + dragWorldDy };
  }
  return { x: baseX, y: baseY };
}

export function isEdgeIncidentToNode(
  endpointAId: string,
  endpointBId: string,
  targetNodeId: string | null
): boolean {
  return targetNodeId !== null && (endpointAId === targetNodeId || endpointBId === targetNodeId);
}

export function computeTreeEdgeWorldCubic(
  parentPos: EdgeWorldPoint,
  parentWidth: number,
  parentHeight: number,
  childPos: EdgeWorldPoint,
  childHeight: number
): TreeEdgeCubic {
  const startX = parentPos.x + parentWidth;
  const startY = parentPos.y + parentHeight * 0.5;
  const endX = childPos.x;
  const endY = childPos.y + childHeight * 0.5;
  const midX = (startX + endX) * 0.5;
  return {
    startX,
    startY,
    ctrl1X: midX,
    ctrl1Y: startY,
    ctrl2X: midX,
    ctrl2Y: endY,
    endX,
    endY,
  };
}

export function computeBacklinkWorldQuad(
  srcPos: EdgeWorldPoint,
  srcWidth: number,
  srcHeight: number,
  dstPos: EdgeWorldPoint,
  dstWidth: number,
  dstHeight: number
): BacklinkEdgeQuad {
  const startX = srcPos.x + srcWidth * 0.5;
  const startY = srcPos.y + srcHeight * 0.5;
  const endX = dstPos.x + dstWidth * 0.5;
  const endY = dstPos.y + dstHeight * 0.5;
  const ctrlX = (startX + endX) * 0.5;
  const ctrlY = Math.min(startY, endY) - 68;
  return { startX, startY, ctrlX, ctrlY, endX, endY };
}

