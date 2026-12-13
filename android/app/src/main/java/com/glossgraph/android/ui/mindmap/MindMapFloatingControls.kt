package com.glossgraph.android.ui.mindmap

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.AutoFixHigh
import androidx.compose.material.icons.filled.CenterFocusStrong
import androidx.compose.material.icons.filled.Description
import androidx.compose.material.icons.filled.FilterAlt
import androidx.compose.material.icons.filled.Link
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.glossgraph.android.ui.theme.GlossColors
import kotlin.math.roundToInt

/**
 * Viewport safe-area-clamped bottom floating control capsule mirroring Rust desktop `mindmap_pane.rs`:
 * - Fit-to-View (`居中适图`)
 * - Zoom % display & click-to-reset `100%` (isolated zoom read so parent canvas never recomposes)
 * - Auto-Tidy (`自动排版`)
 * - Global Notes toggle (`批注`)
 * - Cross-branch Backlinks toggle (`双链`)
 * - Tag filter dropdown (dimming non-matching nodes to ~20% alpha)
 */
@Composable
fun MindMapFloatingControls(
    camera: MindMapCameraState,
    showNotes: Boolean,
    showBacklinks: Boolean,
    availableTags: List<String>,
    selectedTagFilter: String?,
    onFitToView: () -> Unit,
    onResetZoom: () -> Unit,
    onAutoTidyLayout: () -> Unit,
    onToggleNotes: () -> Unit,
    onToggleBacklinks: () -> Unit,
    onSelectTagFilter: (String?) -> Unit,
    modifier: Modifier = Modifier
) {
    var tagMenuExpanded by remember { mutableStateOf(false) }

    Surface(
        color = GlossColors.SurfaceElevated.copy(alpha = 0.96f),
        shape = RoundedCornerShape(24.dp),
        border = BorderStroke(1.dp, GlossColors.BorderStrong),
        shadowElevation = 8.dp,
        modifier = modifier
            .navigationBarsPadding()
            .padding(horizontal = 12.dp, vertical = 12.dp)
            .widthIn(max = 620.dp)
    ) {
        Row(
            modifier = Modifier
                .horizontalScroll(rememberScrollState())
                .padding(horizontal = 8.dp, vertical = 4.dp),
            horizontalArrangement = Arrangement.spacedBy(4.dp),
            verticalAlignment = Alignment.CenterVertically
        ) {
            CapsuleActionButton(
                icon = Icons.Default.CenterFocusStrong,
                label = "适图",
                active = false,
                onClick = onFitToView
            )

            // Isolated zoom percentage reader: only this tiny Text recomposes when rounded % changes
            ZoomResetChip(camera = camera, onResetZoom = onResetZoom)

            CapsuleActionButton(
                icon = Icons.Default.AutoFixHigh,
                label = "排版",
                active = false,
                onClick = onAutoTidyLayout
            )

            CapsuleActionButton(
                icon = Icons.Default.Description,
                label = "批注",
                active = showNotes,
                onClick = onToggleNotes
            )

            CapsuleActionButton(
                icon = Icons.Default.Link,
                label = "双链",
                active = showBacklinks,
                onClick = onToggleBacklinks
            )

            Box {
                CapsuleActionButton(
                    icon = Icons.Default.FilterAlt,
                    label = selectedTagFilter?.let { "#$it" } ?: "标签",
                    active = selectedTagFilter != null,
                    onClick = { tagMenuExpanded = true }
                )
                DropdownMenu(
                    expanded = tagMenuExpanded,
                    onDismissRequest = { tagMenuExpanded = false }
                ) {
                    DropdownMenuItem(
                        text = {
                            Text(
                                text = "显示全部卡片",
                                fontWeight = if (selectedTagFilter == null) FontWeight.SemiBold else FontWeight.Normal
                            )
                        },
                        onClick = {
                            tagMenuExpanded = false
                            onSelectTagFilter(null)
                        }
                    )
                    if (availableTags.isEmpty()) {
                        DropdownMenuItem(
                            text = { Text("暂无标签", color = GlossColors.TextTertiary) },
                            enabled = false,
                            onClick = {}
                        )
                    } else {
                        availableTags.forEach { tag ->
                            DropdownMenuItem(
                                text = {
                                    Text(
                                        text = "#$tag",
                                        color = if (selectedTagFilter == tag) GlossColors.Accent else GlossColors.TextPrimary,
                                        fontWeight = if (selectedTagFilter == tag) FontWeight.SemiBold else FontWeight.Normal
                                    )
                                },
                                onClick = {
                                    tagMenuExpanded = false
                                    onSelectTagFilter(if (selectedTagFilter == tag) null else tag)
                                }
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun ZoomResetChip(
    camera: MindMapCameraState,
    onResetZoom: () -> Unit
) {
    val zoomPercent by remember(camera) {
        derivedStateOf { (camera.zoom * 100f).roundToInt() }
    }
    Surface(
        color = GlossColors.SurfaceSecondary,
        shape = RoundedCornerShape(16.dp),
        modifier = Modifier
            .defaultMinSize(minWidth = 54.dp, minHeight = 40.dp)
            .clickable(onClick = onResetZoom)
    ) {
        Box(
            contentAlignment = Alignment.Center,
            modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp)
        ) {
            Text(
                text = "$zoomPercent%",
                color = GlossColors.TextPrimary,
                fontSize = 12.sp,
                fontWeight = FontWeight.Medium
            )
        }
    }
}

@Composable
private fun CapsuleActionButton(
    icon: ImageVector,
    label: String,
    active: Boolean,
    onClick: () -> Unit
) {
    Surface(
        color = if (active) GlossColors.AccentSoft else GlossColors.SurfaceElevated.copy(alpha = 0f),
        shape = RoundedCornerShape(16.dp),
        border = if (active) BorderStroke(1.dp, GlossColors.Accent.copy(alpha = 0.6f)) else null,
        modifier = Modifier
            .defaultMinSize(minHeight = 40.dp)
            .clickable(onClick = onClick)
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
            horizontalArrangement = Arrangement.spacedBy(4.dp),
            verticalAlignment = Alignment.CenterVertically
        ) {
            Icon(
                imageVector = icon,
                contentDescription = label,
                tint = if (active) GlossColors.Accent else GlossColors.TextSecondary,
                modifier = Modifier.size(16.dp)
            )
            Text(
                text = label,
                color = if (active) GlossColors.TextPrimary else GlossColors.TextSecondary,
                fontSize = 12.sp,
                fontWeight = if (active) FontWeight.SemiBold else FontWeight.Normal,
                maxLines = 1
            )
        }
    }
}
