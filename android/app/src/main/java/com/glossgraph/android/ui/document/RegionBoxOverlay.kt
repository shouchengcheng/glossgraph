package com.glossgraph.android.ui.document

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.positionChange
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import com.glossgraph.android.core.*
import com.glossgraph.android.ui.theme.GlossColors

data class EditableRegionBox(
    val anchorId: String,
    val cardId: String,
    val normRect: NormRect,
    val color: AnnotationColor
)

/**
 * Interactive overlay for selecting, moving, and corner-resizing existing region screenshot boxes
 * directly on a document page.
 *
 * Enforces strict gesture Z-Order:
 *   1. Corner resize handles (invisible touch target >= 48dp x 48dp)
 *   2. Selected box body drag (translate entire box)
 *   3. Document scroll (unhandled gestures pass through untouched)
 *
 * Enforces coordinate clamping in `[0.0, 1.0]` and minimum box dimensions `>= 24dp`.
 */
@Composable
fun RegionBoxOverlay(
    boxes: List<EditableRegionBox>,
    selectedAnchorId: String?,
    enabled: Boolean,
    onSelectBox: (anchorId: String?) -> Unit,
    onLiveAdjust: (cardId: String, anchorId: String, draftRect: NormRect) -> Unit,
    onCommitAdjust: (cardId: String, anchorId: String, finalRect: NormRect) -> Unit,
    modifier: Modifier = Modifier
) {
    val density = LocalDensity.current
    val handleHitRadiusPx = with(density) { 24.dp.toPx() } // 48dp x 48dp invisible hit zone
    val minBoxSizePx = with(density) { 24.dp.toPx() }      // >= 24dp minimum width & height
    val visibleHandleRadiusPx = with(density) { 5.dp.toPx() }
    val handleStrokePx = with(density) { 2.dp.toPx() }

    var pageSize by remember { mutableStateOf(IntSize.Zero) }
    var activeAnchorId by remember { mutableStateOf<String?>(null) }
    var draftRect by remember { mutableStateOf<NormRect?>(null) }

    val latestBoxes by rememberUpdatedState(boxes)
    val latestSelectedId by rememberUpdatedState(selectedAnchorId)

    Box(
        modifier = modifier
            .fillMaxSize()
            .onSizeChanged { pageSize = it }
            .pointerInput(enabled, pageSize) {
                if (!enabled || pageSize.width <= 1 || pageSize.height <= 1) return@pointerInput
                val pageW = pageSize.width.toFloat()
                val pageH = pageSize.height.toFloat()

                awaitEachGesture {
                    val down = awaitFirstDown(requireUnconsumed = false)
                    val selId = latestSelectedId
                    val selectedBox = selId?.let { id -> latestBoxes.firstOrNull { it.anchorId == id } }

                    // Priority 1 & 2: Check selected box corner handles (>= 48dp) -> selected box body
                    if (selectedBox != null) {
                        val hit = RegionGeometry.hitTestRegionBox(
                            touchXPx = down.position.x,
                            touchYPx = down.position.y,
                            selectedRect = selectedBox.normRect,
                            pageWidthPx = pageW,
                            pageHeightPx = pageH,
                            handleHitRadiusPx = handleHitRadiusPx
                        )
                        if (hit != RegionGestureTarget.None) {
                            down.consume()
                            val (minNormW, minNormH) = RegionGeometry.computeMinNormalizedSize(
                                pageWidthPx = pageW,
                                pageHeightPx = pageH,
                                minSizePx = minBoxSizePx
                            )
                            var currentRect = selectedBox.normRect
                            var moved = false
                            activeAnchorId = selectedBox.anchorId
                            draftRect = currentRect

                            while (true) {
                                val event = awaitPointerEvent()
                                val change = event.changes.firstOrNull { it.id == down.id } ?: break
                                if (!change.pressed) {
                                    change.consume()
                                    break
                                }
                                val delta = change.positionChange()
                                if (delta != Offset.Zero) {
                                    change.consume()
                                    moved = true
                                    val dxNorm = delta.x / pageW
                                    val dyNorm = delta.y / pageH
                                    currentRect = if (hit == RegionGestureTarget.Body) {
                                        RegionGeometry.moveRegionRect(currentRect, dxNorm, dyNorm)
                                    } else {
                                        RegionGeometry.resizeRegionRect(
                                            rect = currentRect,
                                            handle = hit,
                                            deltaNormX = dxNorm,
                                            deltaNormY = dyNorm,
                                            minNormWidth = minNormW,
                                            minNormHeight = minNormH
                                        )
                                    }
                                    draftRect = currentRect
                                    // Emit 30-60FPS zero-encode live preview update
                                    onLiveAdjust(selectedBox.cardId, selectedBox.anchorId, currentRect)
                                }
                            }

                            activeAnchorId = null
                            draftRect = null
                            if (moved) {
                                onCommitAdjust(selectedBox.cardId, selectedBox.anchorId, currentRect)
                            }
                            return@awaitEachGesture
                        }
                    }

                    // Priority 3: Do NOT consume down event on non-selected region or empty space
                    // so document vertical scrolling proceeds smoothly. Only handle tap-to-select on PointerUp.
                    val startPos = down.position
                    var isTap = true
                    while (true) {
                        val event = awaitPointerEvent()
                        val change = event.changes.firstOrNull { it.id == down.id } ?: break
                        if ((change.position - startPos).getDistance() > viewConfiguration.touchSlop) {
                            isTap = false
                            break
                        }
                        if (!change.pressed) break
                    }
                    if (isTap) {
                        val tappedBox = latestBoxes.lastOrNull { box ->
                            val left = box.normRect.x * pageW
                            val top = box.normRect.y * pageH
                            val right = (box.normRect.x + box.normRect.width) * pageW
                            val bottom = (box.normRect.y + box.normRect.height) * pageH
                            startPos.x in left..right && startPos.y in top..bottom
                        }
                        onSelectBox(tappedBox?.anchorId)
                    }
                }
            }
    ) {
        Canvas(modifier = Modifier.fillMaxSize()) {
            val w = size.width
            val h = size.height
            if (w <= 1f || h <= 1f) return@Canvas

            for (box in boxes) {
                val rect = if (activeAnchorId == box.anchorId && draftRect != null) {
                    draftRect!!
                } else {
                    box.normRect
                }
                val isSelected = box.anchorId == selectedAnchorId
                val strokeColor = GlossColors.annotationStroke(box.color)
                val topLeft = Offset(rect.x * w, rect.y * h)
                val boxSize = Size(rect.width * w, rect.height * h)

                drawRoundRect(
                    color = strokeColor.copy(alpha = if (isSelected) 0.22f else 0.12f),
                    topLeft = topLeft,
                    size = boxSize,
                    cornerRadius = CornerRadius(6f, 6f)
                )
                drawRoundRect(
                    color = if (isSelected) GlossColors.Accent else strokeColor,
                    topLeft = topLeft,
                    size = boxSize,
                    cornerRadius = CornerRadius(6f, 6f),
                    style = Stroke(width = if (isSelected) 3.5f else 2f)
                )

                // Visible corner handles for selected box (backed by >= 48dp invisible hit zones)
                if (isSelected) {
                    val corners = listOf(
                        topLeft,
                        Offset(topLeft.x + boxSize.width, topLeft.y),
                        Offset(topLeft.x, topLeft.y + boxSize.height),
                        Offset(topLeft.x + boxSize.width, topLeft.y + boxSize.height)
                    )
                    for (center in corners) {
                        drawCircle(
                            color = Color.White,
                            radius = visibleHandleRadiusPx + handleStrokePx,
                            center = center
                        )
                        drawCircle(
                            color = GlossColors.Accent,
                            radius = visibleHandleRadiusPx,
                            center = center
                        )
                    }
                }
            }
        }
    }
}
