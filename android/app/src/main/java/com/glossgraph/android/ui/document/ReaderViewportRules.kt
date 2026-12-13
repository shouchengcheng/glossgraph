package com.glossgraph.android.ui.document

/**
 * Pure layout rules governing when the document reader viewport triggers initial and subsequent
 * PDF page renders from `onSizeChanged`.
 */
object ReaderViewportRules {
    const val MIN_ANIMATING_FIRST_RENDER_WIDTH_PX = 120

    /**
     * Resolves the effective PDF render width in pixels:
     * - While `measuredWidthPx <= 0`, keeps waiting (`0`) so initial composition never triggers
     *   rendering with a zero width.
     * - On the first valid `onSizeChanged` (`measuredWidthPx > 0` while `currentStableWidthPx <= 0`),
     *   immediately activates rendering (defers only tiny `< 120px` mid-animation slivers while
     *   `suspendPdfRerender == true`, then immediately fires once wide enough or animation completes).
     * - For subsequent resizes, preserves `currentStableWidthPx` while `suspendPdfRerender == true`
     *   and adopts `measuredWidthPx` as soon as dragging/animating settles.
     */
    fun resolveStableRenderWidthPx(
        currentStableWidthPx: Int,
        measuredWidthPx: Int,
        suspendPdfRerender: Boolean
    ): Int {
        if (measuredWidthPx <= 0) return currentStableWidthPx.coerceAtLeast(0)
        if (currentStableWidthPx <= 0) {
            return if (!suspendPdfRerender || measuredWidthPx >= MIN_ANIMATING_FIRST_RENDER_WIDTH_PX) {
                measuredWidthPx
            } else {
                0
            }
        }
        return if (suspendPdfRerender) currentStableWidthPx else measuredWidthPx
    }
}
