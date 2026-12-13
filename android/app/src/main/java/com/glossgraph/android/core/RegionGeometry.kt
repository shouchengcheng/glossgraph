package com.glossgraph.android.core

import kotlin.math.hypot
import kotlin.math.max
import kotlin.math.min

/**
 * Hit-test targets for an active region box inside a document page.
 * Strict gesture Z-Order:
 * 1. Corner resize handles (invisible touch target >= 48dp x 48dp)
 * 2. Selected box body (drag to translate box)
 * 3. None (gesture passes through to document scroll / zoom)
 */
enum class RegionGestureTarget {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    Body,
    None
}

object RegionGeometry {
    /**
     * Converts a minimum physical pixel size (e.g., >= 24dp) into safe normalized page bounds.
     */
    fun computeMinNormalizedSize(
        pageWidthPx: Float,
        pageHeightPx: Float,
        minSizePx: Float
    ): Pair<Float, Float> {
        val safeW = if (pageWidthPx.isFinite() && pageWidthPx > 1f) pageWidthPx else 1f
        val safeH = if (pageHeightPx.isFinite() && pageHeightPx > 1f) pageHeightPx else 1f
        val safeMin = if (minSizePx.isFinite() && minSizePx > 1f) minSizePx else 24f
        val minNormW = (safeMin / safeW).coerceIn(0.02f, 0.5f)
        val minNormH = (safeMin / safeH).coerceIn(0.02f, 0.5f)
        return minNormW to minNormH
    }

    /**
     * Evaluates pointer hit-testing against a selected region box using strict Z-Order:
     * Corner handles (nearest corner within `handleHitRadiusPx`, >= 24dp radius = 48dp diameter)
     *   > Selected box interior (`Body`)
     *   > Unhandled (`None`, passes through to page scroll).
     */
    fun hitTestRegionBox(
        touchXPx: Float,
        touchYPx: Float,
        selectedRect: NormRect,
        pageWidthPx: Float,
        pageHeightPx: Float,
        handleHitRadiusPx: Float
    ): RegionGestureTarget {
        if (!touchXPx.isFinite() || !touchYPx.isFinite() || pageWidthPx <= 1f || pageHeightPx <= 1f) {
            return RegionGestureTarget.None
        }

        val left = selectedRect.x * pageWidthPx
        val top = selectedRect.y * pageHeightPx
        val right = (selectedRect.x + selectedRect.width) * pageWidthPx
        val bottom = (selectedRect.y + selectedRect.height) * pageHeightPx
        val radius = max(handleHitRadiusPx, 1f)

        val corners = listOf(
            RegionGestureTarget.TopLeft to (left to top),
            RegionGestureTarget.TopRight to (right to top),
            RegionGestureTarget.BottomLeft to (left to bottom),
            RegionGestureTarget.BottomRight to (right to bottom)
        )

        var bestHandle = RegionGestureTarget.None
        var bestDist = Float.POSITIVE_INFINITY
        for ((target, pos) in corners) {
            val dx = touchXPx - pos.first
            val dy = touchYPx - pos.second
            if (kotlin.math.abs(dx) <= radius && kotlin.math.abs(dy) <= radius) {
                val dist = hypot(dx, dy)
                if (dist < bestDist) {
                    bestDist = dist
                    bestHandle = target
                }
            }
        }
        if (bestHandle != RegionGestureTarget.None) {
            return bestHandle
        }

        if (touchXPx in left..right && touchYPx in top..bottom) {
            return RegionGestureTarget.Body
        }

        return RegionGestureTarget.None
    }

    /**
     * Translates a normalized region rectangle while preserving its width/height
     * and strictly clamping coordinates within `[0.0, 1.0]`.
     */
    fun moveRegionRect(
        rect: NormRect,
        deltaNormX: Float,
        deltaNormY: Float
    ): NormRect {
        val dx = if (deltaNormX.isFinite()) deltaNormX else 0f
        val dy = if (deltaNormY.isFinite()) deltaNormY else 0f
        val w = rect.width.coerceIn(1e-4f, 1f)
        val h = rect.height.coerceIn(1e-4f, 1f)
        val clampedX = (rect.x + dx).coerceIn(0f, max(0f, 1f - w))
        val clampedY = (rect.y + dy).coerceIn(0f, max(0f, 1f - h))
        return NormRect(
            x = clampedX,
            y = clampedY,
            width = min(w, 1f - clampedX),
            height = min(h, 1f - clampedY)
        )
    }

    /**
     * Resizes a normalized region rectangle from one of its four corners, enforcing:
     * - Strict `[0.0, 1.0]` page clamping
     * - Minimum width/height (`>= 24dp` mapped to normalized units)
     * - Zero flip / zero-area protection
     */
    fun resizeRegionRect(
        rect: NormRect,
        handle: RegionGestureTarget,
        deltaNormX: Float,
        deltaNormY: Float,
        minNormWidth: Float,
        minNormHeight: Float
    ): NormRect {
        if (handle == RegionGestureTarget.Body) {
            return moveRegionRect(rect, deltaNormX, deltaNormY)
        }
        if (handle == RegionGestureTarget.None) {
            return rect
        }

        val dx = if (deltaNormX.isFinite()) deltaNormX else 0f
        val dy = if (deltaNormY.isFinite()) deltaNormY else 0f
        val minW = minNormWidth.coerceIn(1e-3f, 0.9f)
        val minH = minNormHeight.coerceIn(1e-3f, 0.9f)

        var left = rect.x
        var top = rect.y
        var right = (rect.x + rect.width).coerceAtMost(1f)
        var bottom = (rect.y + rect.height).coerceAtMost(1f)

        when (handle) {
            RegionGestureTarget.TopLeft -> {
                left = (left + dx).coerceIn(0f, max(0f, right - minW))
                top = (top + dy).coerceIn(0f, max(0f, bottom - minH))
            }
            RegionGestureTarget.TopRight -> {
                right = (right + dx).coerceIn(min(1f, left + minW), 1f)
                top = (top + dy).coerceIn(0f, max(0f, bottom - minH))
            }
            RegionGestureTarget.BottomLeft -> {
                left = (left + dx).coerceIn(0f, max(0f, right - minW))
                bottom = (bottom + dy).coerceIn(min(1f, top + minH), 1f)
            }
            RegionGestureTarget.BottomRight -> {
                right = (right + dx).coerceIn(min(1f, left + minW), 1f)
                bottom = (bottom + dy).coerceIn(min(1f, top + minH), 1f)
            }
            else -> return rect
        }

        val finalW = max(minW, right - left).coerceAtMost(1f - left)
        val finalH = max(minH, bottom - top).coerceAtMost(1f - top)
        return NormRect(
            x = left.coerceIn(0f, 1f - finalW),
            y = top.coerceIn(0f, 1f - finalH),
            width = finalW,
            height = finalH
        )
    }
}
