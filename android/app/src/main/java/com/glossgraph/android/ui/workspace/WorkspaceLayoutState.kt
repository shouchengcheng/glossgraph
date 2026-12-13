package com.glossgraph.android.ui.workspace

import com.glossgraph.android.core.Card

/**
 * Desktop-aligned workspace view modes for large-screen devices (width >= 720dp).
 */
enum class WorkspaceLayoutMode {
    DocumentOnly,
    Split,
    MindMapOnly
}

/**
 * Right fixed-width (340dp) collapsible inspector tabs mirroring Rust desktop `InspectorTab`.
 */
enum class InspectorTab {
    Documents,
    Cards,
    Detail
}

/**
 * Pure desktop-alignment layout constants and state helpers.
 * Strictly mirrors Rust `crates/gloss-ui/src/view_model.rs` constants on Android large screens.
 */
object WorkspaceLayoutRules {
    const val DESKTOP_BREAKPOINT_DP: Int = 720
    const val INSPECTOR_WIDTH_DP: Int = 340
    const val DIVIDER_VISUAL_WIDTH_DP: Int = 1
    const val DIVIDER_TOUCH_TARGET_DP: Int = 24
    const val MIN_SPLIT_RATIO: Float = 0.25f
    const val MAX_SPLIT_RATIO: Float = 0.75f
    const val DEFAULT_SPLIT_RATIO: Float = 0.50f
    const val SPLIT_ANIM_DURATION_MS: Int = 220
    const val DIMMED_FILTER_ALPHA: Float = 0.20f

    fun isLargeScreenDesktopLayout(maxWidthDp: Float): Boolean =
        maxWidthDp >= DESKTOP_BREAKPOINT_DP.toFloat()

    fun clampSplitRatio(ratio: Float): Float =
        if (ratio.isFinite()) ratio.coerceIn(MIN_SPLIT_RATIO, MAX_SPLIT_RATIO) else DEFAULT_SPLIT_RATIO

    /**
     * Computes target reader fraction for the 220ms animated transition between
     * DocumentOnly (1f), Split (splitRatio), and MindMapOnly (0f).
     */
    fun targetReaderWeight(mode: WorkspaceLayoutMode, splitRatio: Float): Float = when (mode) {
        WorkspaceLayoutMode.DocumentOnly -> 1f
        WorkspaceLayoutMode.Split -> clampSplitRatio(splitRatio)
        WorkspaceLayoutMode.MindMapOnly -> 0f
    }

    /**
     * Suspends crisp PDF page re-rasterization while the user drags the 24dp split handle
     * or while the 220ms layout transition animation is running, preventing frame drops.
     */
    fun shouldSuspendPdfRerender(
        isDraggingDivider: Boolean,
        isSplitAnimating: Boolean
    ): Boolean = isDraggingDivider || isSplitAnimating

    /**
     * Returns MindMap node visual alpha under active tag filtering.
     * Matching cards (or when no tag filter is active) render at 1.0f; non-matching cards dim to ~20%.
     */
    fun nodeFilterAlpha(card: Card?, activeTagFilter: String?): Float {
        if (activeTagFilter.isNullOrBlank()) return 1f
        if (card == null) return DIMMED_FILTER_ALPHA
        return if (activeTagFilter in card.tags) 1f else DIMMED_FILTER_ALPHA
    }
}
