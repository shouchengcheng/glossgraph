package com.glossgraph.android.ui.workspace

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.unit.dp
import com.glossgraph.android.ui.theme.GlossColors
import kotlin.math.abs

/**
 * Large-screen split workspace matching Rust desktop GlossGraph:
 * - Left continuous Fit-to-Width document reader + right infinite MindMap canvas.
 * - Visual `1dp` hairline inside a `24dp` touch divider draggable in `[0.25, 0.75]`.
 * - Double-tap resets split ratio to `50%/50%`.
 * - Smooth `220ms` transition between DocumentOnly / Split / MindMapOnly;
 *   passes `suspendPdfRerender = true` while dragging or animating so PDF pages do not redraw mid-motion.
 */
@Composable
fun DesktopSplitWorkspace(
    layoutMode: WorkspaceLayoutMode,
    splitRatio: Float,
    onSplitRatioChange: (Float) -> Unit,
    onSplitRatioReset: () -> Unit,
    readerPane: @Composable (suspendPdfRerender: Boolean) -> Unit,
    mindMapPane: @Composable () -> Unit,
    modifier: Modifier = Modifier
) {
    var isDraggingDivider by remember { mutableStateOf(false) }
    val targetFraction = WorkspaceLayoutRules.targetReaderWeight(layoutMode, splitRatio)
    val animatedFraction by animateFloatAsState(
        targetValue = targetFraction,
        animationSpec = tween(durationMillis = WorkspaceLayoutRules.SPLIT_ANIM_DURATION_MS),
        label = "splitFraction"
    )
    val isAnimating = abs(animatedFraction - targetFraction) > 0.002f
    val suspendPdfRerender = WorkspaceLayoutRules.shouldSuspendPdfRerender(
        isDraggingDivider = isDraggingDivider,
        isSplitAnimating = isAnimating
    )

    val latestRatio by rememberUpdatedState(splitRatio)
    val latestOnChange by rememberUpdatedState(onSplitRatioChange)

    BoxWithConstraints(modifier = modifier.fillMaxSize()) {
        val totalWidthPx = constraints.maxWidth.toFloat().coerceAtLeast(1f)
        val effectiveFraction = if (isDraggingDivider) {
            WorkspaceLayoutRules.clampSplitRatio(splitRatio)
        } else {
            animatedFraction
        }

        Row(modifier = Modifier.fillMaxSize()) {
            if (effectiveFraction > 0.01f) {
                Box(
                    modifier = Modifier
                        .weight(effectiveFraction.coerceAtLeast(0.01f))
                        .fillMaxHeight()
                ) {
                    readerPane(suspendPdfRerender)
                }
            }

            if (layoutMode == WorkspaceLayoutMode.Split) {
                // 24dp touch target centering a 1dp hairline divider
                Box(
                    contentAlignment = Alignment.Center,
                    modifier = Modifier
                        .width(WorkspaceLayoutRules.DIVIDER_TOUCH_TARGET_DP.dp)
                        .fillMaxHeight()
                        .pointerInput(Unit) {
                            detectTapGestures(onDoubleTap = { onSplitRatioReset() })
                        }
                        .pointerInput(totalWidthPx) {
                            detectDragGestures(
                                onDragStart = { isDraggingDivider = true },
                                onDragEnd = { isDraggingDivider = false },
                                onDragCancel = { isDraggingDivider = false },
                                onDrag = { change, dragAmount ->
                                    change.consume()
                                    val deltaRatio = dragAmount.x / totalWidthPx
                                    latestOnChange(
                                        WorkspaceLayoutRules.clampSplitRatio(latestRatio + deltaRatio)
                                    )
                                }
                            )
                        }
                ) {
                    Box(
                        modifier = Modifier
                            .width(
                                if (isDraggingDivider) 2.dp
                                else WorkspaceLayoutRules.DIVIDER_VISUAL_WIDTH_DP.dp
                            )
                            .fillMaxHeight()
                            .background(
                                if (isDraggingDivider) GlossColors.Accent else GlossColors.BorderSubtle
                            )
                    )
                }
            }

            val rightFraction = (1f - effectiveFraction).coerceAtLeast(0f)
            if (rightFraction > 0.01f) {
                Box(
                    modifier = Modifier
                        .weight(rightFraction.coerceAtLeast(0.01f))
                        .fillMaxHeight()
                ) {
                    mindMapPane()
                }
            }
        }
    }
}
