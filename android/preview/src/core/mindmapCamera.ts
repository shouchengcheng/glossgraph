import { Card } from './types';

export const MINDMAP_MIN_ZOOM = 0.15;
export const MINDMAP_MAX_ZOOM = 4.0;
export const MINDMAP_DEFAULT_FRUSTUM_PADDING = 160;

export const DESKTOP_BREAKPOINT_PX = 720;
export const INSPECTOR_WIDTH_PX = 340;
export const MIN_SPLIT_RATIO = 0.25;
export const MAX_SPLIT_RATIO = 0.75;
export const DEFAULT_SPLIT_RATIO = 0.5;
export const SPLIT_ANIM_DURATION_MS = 220;
export const DIMMED_FILTER_ALPHA = 0.2;

export type WorkspaceLayoutMode = 'document' | 'split' | 'mindmap';
export type InspectorTab = 'documents' | 'cards' | 'detail';

export interface CameraTransform {
  panX: number;
  panY: number;
  zoom: number;
}

export interface WorldRect {
  left: number;
  top: number;
  right: number;
  bottom: number;
}

export function clampCameraZoom(zoom: number): number {
  if (!Number.isFinite(zoom)) return 1;
  return Math.min(MINDMAP_MAX_ZOOM, Math.max(MINDMAP_MIN_ZOOM, zoom));
}

export function screenToWorld(
  screenX: number,
  screenY: number,
  camera: CameraTransform
): { x: number; y: number } {
  const z = clampCameraZoom(camera.zoom);
  return {
    x: (screenX - camera.panX) / z,
    y: (screenY - camera.panY) / z,
  };
}

export function worldToScreen(
  worldX: number,
  worldY: number,
  camera: CameraTransform
): { x: number; y: number } {
  const z = clampCameraZoom(camera.zoom);
  return {
    x: worldX * z + camera.panX,
    y: worldY * z + camera.panY,
  };
}

/**
 * Applies simultaneous pan and pinch/wheel zoom while strictly keeping the world
 * point under `(centroidX, centroidY)` anchored to the centroid.
 */
export function applyCentroidZoomAndPan(
  current: CameraTransform,
  centroidX: number,
  centroidY: number,
  zoomFactor: number,
  panDeltaX = 0,
  panDeltaY = 0
): CameraTransform {
  const oldZoom = clampCameraZoom(current.zoom);
  const safeFactor = Number.isFinite(zoomFactor) && zoomFactor > 0 ? zoomFactor : 1;
  const newZoom = clampCameraZoom(oldZoom * safeFactor);

  const worldX = (centroidX - current.panX) / oldZoom;
  const worldY = (centroidY - current.panY) / oldZoom;

  const panX = centroidX + panDeltaX - worldX * newZoom;
  const panY = centroidY + panDeltaY - worldY * newZoom;
  return {
    panX: Number.isFinite(panX) ? panX : current.panX,
    panY: Number.isFinite(panY) ? panY : current.panY,
    zoom: newZoom,
  };
}

/**
 * Suppresses sudden centroid jumps when switching between 2-finger pinch and 1-finger pan.
 */
export function safeCentroidDelta(
  prevX: number,
  prevY: number,
  currX: number,
  currY: number,
  pointerCountChanged: boolean
): { dx: number; dy: number } {
  if (pointerCountChanged) return { dx: 0, dy: 0 };
  return { dx: currX - prevX, dy: currY - prevY };
}

export function computeVisibleWorldRect(
  camera: CameraTransform,
  viewportWidth: number,
  viewportHeight: number,
  paddingWorld = MINDMAP_DEFAULT_FRUSTUM_PADDING
): WorldRect {
  const w = Math.max(1, viewportWidth);
  const h = Math.max(1, viewportHeight);
  const tl = screenToWorld(0, 0, camera);
  const br = screenToWorld(w, h, camera);
  const pad = Math.max(0, paddingWorld);
  return {
    left: Math.min(tl.x, br.x) - pad,
    top: Math.min(tl.y, br.y) - pad,
    right: Math.max(tl.x, br.x) + pad,
    bottom: Math.max(tl.y, br.y) + pad,
  };
}

export function intersectsWorldViewport(
  x: number,
  y: number,
  width: number,
  height: number,
  visible: WorldRect
): boolean {
  const r = x + Math.max(1, width);
  const b = y + Math.max(1, height);
  return x < visible.right && visible.left < r && y < visible.bottom && visible.top < b;
}

export function computeFitToViewCamera(
  bounds: WorldRect | null,
  viewportWidth: number,
  viewportHeight: number,
  paddingPx = 64,
  maxFitZoom = 1.25
): CameraTransform {
  if (!bounds || viewportWidth <= 1 || viewportHeight <= 1) {
    return { panX: 64, panY: 64, zoom: 1 };
  }
  const availW = Math.max(120, viewportWidth - paddingPx * 2);
  const availH = Math.max(120, viewportHeight - paddingPx * 2);
  const contentW = Math.max(220, bounds.right - bounds.left);
  const contentH = Math.max(120, bounds.bottom - bounds.top);
  const zoom = Math.min(
    Math.min(MINDMAP_MAX_ZOOM, maxFitZoom),
    Math.max(MINDMAP_MIN_ZOOM, Math.min(availW / contentW, availH / contentH))
  );
  const cx = (bounds.left + bounds.right) * 0.5;
  const cy = (bounds.top + bounds.bottom) * 0.5;
  return {
    panX: viewportWidth * 0.5 - cx * zoom,
    panY: viewportHeight * 0.5 - cy * zoom,
    zoom,
  };
}

/**
 * Exponential physical friction step for inertial fling after single-finger swipe release.
 */
export function stepInertialFling(
  vxPxPerSec: number,
  vyPxPerSec: number,
  dtSec: number,
  frictionPerSec = 5.4,
  stopSpeedPxPerSec = 18
): { dx: number; dy: number; nextVx: number; nextVy: number; done: boolean } {
  const safeDt = Math.min(0.05, Math.max(0, dtSec));
  const decay = Math.exp(-frictionPerSec * safeDt);
  const nextVx = vxPxPerSec * decay;
  const nextVy = vyPxPerSec * decay;
  const dx = ((vxPxPerSec + nextVx) * 0.5) * safeDt;
  const dy = ((vyPxPerSec + nextVy) * 0.5) * safeDt;
  const speed = Math.hypot(nextVx, nextVy);
  return {
    dx,
    dy,
    nextVx: speed < stopSpeedPxPerSec ? 0 : nextVx,
    nextVy: speed < stopSpeedPxPerSec ? 0 : nextVy,
    done: speed < stopSpeedPxPerSec,
  };
}

export function isLargeScreenDesktopLayout(viewportWidthPx: number): boolean {
  return viewportWidthPx >= DESKTOP_BREAKPOINT_PX;
}

export function clampSplitRatio(ratio: number): number {
  if (!Number.isFinite(ratio)) return DEFAULT_SPLIT_RATIO;
  return Math.min(MAX_SPLIT_RATIO, Math.max(MIN_SPLIT_RATIO, ratio));
}

export function shouldSuspendPdfRerender(
  isDraggingDivider: boolean,
  isSplitAnimating: boolean
): boolean {
  return isDraggingDivider || isSplitAnimating;
}

export function nodeFilterAlpha(card: Card | undefined, activeTagFilter: string | null): number {
  if (!activeTagFilter || activeTagFilter.trim().length === 0) return 1;
  if (!card) return DIMMED_FILTER_ALPHA;
  return card.tags.includes(activeTagFilter) ? 1 : DIMMED_FILTER_ALPHA;
}
