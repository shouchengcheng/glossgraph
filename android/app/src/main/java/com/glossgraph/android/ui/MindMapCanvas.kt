package com.glossgraph.android.ui

import android.graphics.BitmapFactory
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectDragGestures
import androidx.compose.foundation.gestures.detectTransformGestures
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.glossgraph.android.core.*
import com.glossgraph.android.ui.theme.GlossColors
import java.io.File
import kotlin.math.roundToInt

/**
 * Infinite pan/zoom MindMap forest canvas for Android touch workflows.
 * Renders procedural dot grid, cubic Bézier parent-child edges, optional dashed
 * bidirectional cross-branch links, and draggable knowledge card nodes.
 */
@Composable
fun MindMapCanvas(
    snapshot: WorkspaceSnapshot,
    selectedNodeId: String?,
    showBacklinks: Boolean,
    showNotes: Boolean,
    onSelectNode: (String) -> Unit,
    onMoveNode: (String, Float, Float) -> Unit,
    onJumpToSource: (String) -> Unit,
    modifier: Modifier = Modifier
) {
    var panOffset by remember { mutableStateOf(Offset(64f, 64f)) }
    var zoom by remember { mutableFloatStateOf(1f) }
    val density = LocalDensity.current

    val nodeWidthPx = with(density) { 220.dp.toPx() }
    val nodeHeightPx = with(density) { 78.dp.toPx() }

    Box(
        modifier = modifier
            .fillMaxSize()
            .background(GlossColors.SurfaceCanvas)
            .pointerInput(Unit) {
                detectTransformGestures { _, pan, gestureZoom, _ ->
                    zoom = (zoom * gestureZoom).coerceIn(0.25f, 3.0f)
                    panOffset += pan
                }
            }
    ) {
        Canvas(modifier = Modifier.fillMaxSize()) {
            // Procedural screen-space dot grid
            val step = (28f * zoom).coerceAtLeast(12f)
            val startX = ((panOffset.x % step) + step) % step
            val startY = ((panOffset.y % step) + step) % step
            var gx = startX
            while (gx < size.width) {
                var gy = startY
                while (gy < size.height) {
                    drawCircle(
                        color = GlossColors.BorderSubtle,
                        radius = 1.25f,
                        center = Offset(gx, gy)
                    )
                    gy += step
                }
                gx += step
            }

            // Tree edges (cubic Bézier)
            for (node in snapshot.mindMapNodes.values) {
                val parentId = node.parentId ?: continue
                val parent = snapshot.mindMapNodes[parentId] ?: continue
                if (parent.collapsed) continue

                val start = Offset(
                    x = (parent.x + 220f) * zoom + panOffset.x,
                    y = (parent.y + 39f) * zoom + panOffset.y
                )
                val end = Offset(
                    x = node.x * zoom + panOffset.x,
                    y = (node.y + 39f) * zoom + panOffset.y
                )
                val midX = (start.x + end.x) * 0.5f
                val path = Path().apply {
                    moveTo(start.x, start.y)
                    cubicTo(midX, start.y, midX, end.y, end.x, end.y)
                }
                drawPath(
                    path = path,
                    color = GlossColors.EdgeStroke,
                    style = Stroke(width = 2f * zoom.coerceAtLeast(0.75f))
                )
            }

            // Dashed cross-branch bidirectional links
            if (showBacklinks) {
                val nodeByCard = snapshot.mindMapNodes.values.associateBy { it.cardId }
                val dash = PathEffect.dashPathEffect(floatArrayOf(10f, 8f), 0f)
                for (link in snapshot.cardLinks.values) {
                    val src = nodeByCard[link.sourceId] ?: continue
                    val dst = nodeByCard[link.targetId] ?: continue
                    val p0 = Offset((src.x + 110f) * zoom + panOffset.x, (src.y + 39f) * zoom + panOffset.y)
                    val p1 = Offset((dst.x + 110f) * zoom + panOffset.x, (dst.y + 39f) * zoom + panOffset.y)
                    val ctrl = Offset((p0.x + p1.x) * 0.5f, minOf(p0.y, p1.y) - 64f * zoom)
                    val path = Path().apply {
                        moveTo(p0.x, p0.y)
                        quadraticTo(ctrl.x, ctrl.y, p1.x, p1.y)
                    }
                    drawPath(
                        path = path,
                        color = GlossColors.Accent.copy(alpha = 0.72f),
                        style = Stroke(width = 1.6f, pathEffect = dash)
                    )
                }
            }
        }

        // Draggable MindMap card overlays
        for (node in snapshot.mindMapNodes.values) {
            val card = snapshot.cards[node.cardId] ?: continue
            val isSelected = node.id == selectedNodeId
            val accentColor = card.color?.let { GlossColors.annotationStroke(it) } ?: GlossColors.BorderStrong

            Box(
                modifier = Modifier
                    .offset {
                        IntOffset(
                            (node.x * zoom + panOffset.x).roundToInt(),
                            (node.y * zoom + panOffset.y).roundToInt()
                        )
                    }
                    .width((220f * zoom).dp.coerceIn(140.dp, 320.dp))
                    .background(GlossColors.SurfaceElevated, RoundedCornerShape(10.dp))
                    .border(
                        width = if (isSelected) 2.dp else 1.dp,
                        color = if (isSelected) GlossColors.Accent else accentColor.copy(alpha = 0.65f),
                        shape = RoundedCornerShape(10.dp)
                    )
                    .pointerInput(node.id, zoom) {
                        detectDragGestures { change, dragAmount ->
                            change.consume()
                            onMoveNode(node.id, node.x + dragAmount.x / zoom, node.y + dragAmount.y / zoom)
                        }
                    }
                    .clickable { onSelectNode(node.id) }
                    .padding(12.dp)
            ) {
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    val customTitle = card.customTitleTrimmed()
                    if (customTitle != null) {
                        Text(
                            text = customTitle,
                            color = GlossColors.TextPrimary,
                            fontSize = 13.sp,
                            fontWeight = FontWeight.SemiBold,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis
                        )
                    }
                    val primaryAnchor = snapshot.resolvableSourceAnchor(card)
                    val regionPayload = primaryAnchor?.payload as? AnchorPayload.Region
                    if (regionPayload != null) {
                        val context = LocalContext.current
                        val cropBitmap = remember(regionPayload.imageBlobHash) {
                            val blobFile = File(File(context.filesDir, "blobs"), "${regionPayload.imageBlobHash}.png")
                            if (blobFile.exists()) {
                                BitmapFactory.decodeFile(blobFile.absolutePath)?.asImageBitmap()
                            } else {
                                null
                            }
                        }
                        if (cropBitmap != null) {
                            Image(
                                bitmap = cropBitmap,
                                contentDescription = "区域截图 ${card.seqLabel()}",
                                contentScale = ContentScale.FillWidth,
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .heightIn(max = 140.dp)
                                    .clip(RoundedCornerShape(6.dp))
                            )
                        }
                    }
                    if (card.excerptText.isNotBlank() || regionPayload == null) {
                        Text(
                            text = card.excerptText.ifBlank { card.seqLabel() },
                            color = GlossColors.TextPrimary.copy(alpha = 0.9f),
                            fontSize = 12.sp,
                            lineHeight = 17.sp,
                            maxLines = 3,
                            overflow = TextOverflow.Ellipsis
                        )
                    }
                    if (showNotes && card.noteMarkdown.isNotBlank()) {
                        Box(
                            modifier = Modifier
                                .fillMaxWidth()
                                .background(GlossColors.SurfaceSecondary, RoundedCornerShape(6.dp))
                                .padding(6.dp)
                        ) {
                            Text(
                                text = card.noteMarkdown,
                                color = GlossColors.TextSecondary,
                                fontSize = 11.sp,
                                maxLines = 2,
                                overflow = TextOverflow.Ellipsis
                            )
                        }
                    }
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        Text(
                            text = buildString {
                                append(card.seqLabel())
                                if (primaryAnchor != null) {
                                    append(" · P${primaryAnchor.pageIdx + 1}")
                                } else {
                                    append(" · 无原文回溯")
                                }
                                if (card.allAnchorIds().size > 1 && primaryAnchor != null) {
                                    append(" · ${card.allAnchorIds().size} 锚点")
                                }
                            },
                            color = GlossColors.TextTertiary,
                            fontSize = 11.sp
                        )
                        if (primaryAnchor != null) {
                            Box(
                                modifier = Modifier
                                    .background(GlossColors.Accent.copy(alpha = 0.16f), RoundedCornerShape(6.dp))
                                    .clickable { onJumpToSource(card.id) }
                                    .padding(horizontal = 8.dp, vertical = 3.dp)
                            ) {
                                Text(
                                    text = "回溯",
                                    color = GlossColors.Accent,
                                    fontSize = 11.sp,
                                    fontWeight = FontWeight.Medium
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}
