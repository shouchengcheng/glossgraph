import { NormRect } from './types';

export type RegionGestureTarget =
  | 'TopLeft'
  | 'TopRight'
  | 'BottomLeft'
  | 'BottomRight'
  | 'Body'
  | 'None';

/**
 * Converts a minimum physical pixel dimension (e.g. >= 24dp / 24px) into clamped normalized bounds.
 */
export function computeMinNormalizedSize(
  pageWidthPx: number,
  pageHeightPx: number,
  minSizePx = 24
): { minNormWidth: number; minNormHeight: number } {
  const safeW = Number.isFinite(pageWidthPx) && pageWidthPx > 1 ? pageWidthPx : 1;
  const safeH = Number.isFinite(pageHeightPx) && pageHeightPx > 1 ? pageHeightPx : 1;
  const safeMin = Number.isFinite(minSizePx) && minSizePx > 1 ? minSizePx : 24;
  return {
    minNormWidth: Math.min(0.5, Math.max(0.02, safeMin / safeW)),
    minNormHeight: Math.min(0.5, Math.max(0.02, safeMin / safeH)),
  };
}

/**
 * Strict gesture Z-Order hit-testing for a selected region box:
 *   1. Corner resize handles (invisible hit zone >= 48px x 48px -> radius >= 24px)
 *   2. Selected box body (drag to translate)
 *   3. None (pass gesture through to document scroll)
 */
export function hitTestRegionBox(params: {
  touchXPx: number;
  touchYPx: number;
  selectedRect: NormRect;
  pageWidthPx: number;
  pageHeightPx: number;
  handleHitRadiusPx?: number;
}): RegionGestureTarget {
  const { touchXPx, touchYPx, selectedRect, pageWidthPx, pageHeightPx } = params;
  const radius = Math.max(24, params.handleHitRadiusPx ?? 24);
  if (
    !Number.isFinite(touchXPx) ||
    !Number.isFinite(touchYPx) ||
    pageWidthPx <= 1 ||
    pageHeightPx <= 1
  ) {
    return 'None';
  }

  const left = selectedRect.x * pageWidthPx;
  const top = selectedRect.y * pageHeightPx;
  const right = (selectedRect.x + selectedRect.width) * pageWidthPx;
  const bottom = (selectedRect.y + selectedRect.height) * pageHeightPx;

  const corners: Array<{ target: RegionGestureTarget; cx: number; cy: number }> = [
    { target: 'TopLeft', cx: left, cy: top },
    { target: 'TopRight', cx: right, cy: top },
    { target: 'BottomLeft', cx: left, cy: bottom },
    { target: 'BottomRight', cx: right, cy: bottom },
  ];

  let bestTarget: RegionGestureTarget = 'None';
  let bestDist = Infinity;
  for (const c of corners) {
    const dx = touchXPx - c.cx;
    const dy = touchYPx - c.cy;
    if (Math.abs(dx) <= radius && Math.abs(dy) <= radius) {
      const dist = Math.hypot(dx, dy);
      if (dist < bestDist) {
        bestDist = dist;
        bestTarget = c.target;
      }
    }
  }
  if (bestTarget !== 'None') return bestTarget;

  if (touchXPx >= left && touchXPx <= right && touchYPx >= top && touchYPx <= bottom) {
    return 'Body';
  }
  return 'None';
}

/**
 * Translates a normalized rectangle while preserving width/height and clamping strictly within [0.0, 1.0].
 */
export function moveRegionRect(
  rect: NormRect,
  deltaNormX: number,
  deltaNormY: number
): NormRect {
  const dx = Number.isFinite(deltaNormX) ? deltaNormX : 0;
  const dy = Number.isFinite(deltaNormY) ? deltaNormY : 0;
  const w = Math.min(1, Math.max(1e-4, rect.width));
  const h = Math.min(1, Math.max(1e-4, rect.height));
  const x = Math.min(Math.max(0, 1 - w), Math.max(0, rect.x + dx));
  const y = Math.min(Math.max(0, 1 - h), Math.max(0, rect.y + dy));
  return {
    x,
    y,
    width: Math.min(w, 1 - x),
    height: Math.min(h, 1 - y),
  };
}

/**
 * Resizes a normalized rectangle from one of its four corners, enforcing:
 * - Strict `[0.0, 1.0]` page bounds
 * - Minimum width/height (`>= 24dp`)
 * - Zero flip / zero-size protection
 */
export function resizeRegionRect(
  rect: NormRect,
  handle: RegionGestureTarget,
  deltaNormX: number,
  deltaNormY: number,
  minNormWidth: number,
  minNormHeight: number
): NormRect {
  if (handle === 'Body') return moveRegionRect(rect, deltaNormX, deltaNormY);
  if (handle === 'None') return rect;

  const dx = Number.isFinite(deltaNormX) ? deltaNormX : 0;
  const dy = Number.isFinite(deltaNormY) ? deltaNormY : 0;
  const minW = Math.min(0.9, Math.max(1e-3, minNormWidth));
  const minH = Math.min(0.9, Math.max(1e-3, minNormHeight));

  let left = rect.x;
  let top = rect.y;
  let right = Math.min(1, rect.x + rect.width);
  let bottom = Math.min(1, rect.y + rect.height);

  if (handle === 'TopLeft') {
    left = Math.min(Math.max(0, right - minW), Math.max(0, left + dx));
    top = Math.min(Math.max(0, bottom - minH), Math.max(0, top + dy));
  } else if (handle === 'TopRight') {
    right = Math.min(1, Math.max(Math.min(1, left + minW), right + dx));
    top = Math.min(Math.max(0, bottom - minH), Math.max(0, top + dy));
  } else if (handle === 'BottomLeft') {
    left = Math.min(Math.max(0, right - minW), Math.max(0, left + dx));
    bottom = Math.min(1, Math.max(Math.min(1, top + minH), bottom + dy));
  } else if (handle === 'BottomRight') {
    right = Math.min(1, Math.max(Math.min(1, left + minW), right + dx));
    bottom = Math.min(1, Math.max(Math.min(1, top + minH), bottom + dy));
  }

  const finalW = Math.min(1 - left, Math.max(minW, right - left));
  const finalH = Math.min(1 - top, Math.max(minH, bottom - top));
  return {
    x: Math.min(1 - finalW, Math.max(0, left)),
    y: Math.min(1 - finalH, Math.max(0, top)),
    width: finalW,
    height: finalH,
  };
}

/**
 * Generates Desktop-compatible versioned asset hash `<card_id>_v<rev>`.
 */
export function buildVersionedBlobHash(cardId: string, rev: number): string {
  const safeId = cardId.replace(/[^A-Za-z0-9_-]/g, '_');
  return `${safeId}_v${Math.max(1, Math.floor(rev))}`;
}
