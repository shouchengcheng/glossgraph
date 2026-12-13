package com.glossgraph.android.ui.mindmap

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.ArrowForward
import androidx.compose.material.icons.filled.AccountTree
import androidx.compose.material.icons.filled.ArrowDownward
import androidx.compose.material.icons.filled.ArrowUpward
import androidx.compose.material.icons.filled.CallSplit
import androidx.compose.material.icons.filled.CheckBox
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Workspaces
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.glossgraph.android.ReparentPickState
import com.glossgraph.android.ReparentPlacement
import com.glossgraph.android.ui.theme.GlossColors
import kotlin.math.roundToInt

/**
 * Single-step local hierarchy adjustment dock (`>= 48dp` touch targets) shown for a selected node.
 * Covers `↑ 上移`, `↓ 下移`, `→ 降级`, `← 升级`, `脱离`, and `重挂` (entering `ReparentPicking`).
 */
@Composable
fun MindMapSingleStepAdjustBar(
    canMoveUp: Boolean,
    canMoveDown: Boolean,
    canIndent: Boolean,
    canOutdent: Boolean,
    canDetach: Boolean,
    onMoveUp: () -> Unit,
    onMoveDown: () -> Unit,
    onIndent: () -> Unit,
    onOutdent: () -> Unit,
    onDetach: () -> Unit,
    onStartReparent: () -> Unit,
    onEnterMultiSelect: () -> Unit = {},
    modifier: Modifier = Modifier
) {
    Surface(
        color = GlossColors.SurfaceElevated.copy(alpha = 0.96f),
        shape = RoundedCornerShape(14.dp),
        border = BorderStroke(1.dp, GlossColors.BorderStrong),
        shadowElevation = 8.dp,
        modifier = modifier
            .padding(horizontal = 12.dp, vertical = 6.dp)
            .widthIn(max = 560.dp)
    ) {
        Row(
            modifier = Modifier
                .horizontalScroll(rememberScrollState())
                .padding(horizontal = 6.dp, vertical = 4.dp),
            horizontalArrangement = Arrangement.spacedBy(4.dp),
            verticalAlignment = Alignment.CenterVertically
        ) {
            AdjustActionButton(
                label = "上移",
                icon = Icons.Default.ArrowUpward,
                enabled = canMoveUp,
                onClick = onMoveUp
            )
            AdjustActionButton(
                label = "下移",
                icon = Icons.Default.ArrowDownward,
                enabled = canMoveDown,
                onClick = onMoveDown
            )
            AdjustActionButton(
                label = "降级",
                icon = Icons.AutoMirrored.Filled.ArrowForward,
                enabled = canIndent,
                onClick = onIndent
            )
            AdjustActionButton(
                label = "升级",
                icon = Icons.AutoMirrored.Filled.ArrowBack,
                enabled = canOutdent,
                onClick = onOutdent
            )
            AdjustActionButton(
                label = "脱离",
                icon = Icons.Default.CallSplit,
                enabled = canDetach,
                onClick = onDetach
            )
            AdjustActionButton(
                label = "重挂",
                icon = Icons.Default.AccountTree,
                enabled = true,
                accent = true,
                onClick = onStartReparent
            )
            AdjustActionButton(
                label = "多选",
                icon = Icons.Default.CheckBox,
                enabled = true,
                onClick = onEnterMultiSelect
            )
        }
    }
}

@Composable
private fun AdjustActionButton(
    label: String,
    icon: ImageVector,
    enabled: Boolean,
    accent: Boolean = false,
    onClick: () -> Unit
) {
    val bg = when {
        accent -> GlossColors.Accent.copy(alpha = 0.22f)
        enabled -> Color.Transparent
        else -> Color.Transparent
    }
    val fg = when {
        accent -> GlossColors.Accent
        enabled -> GlossColors.TextPrimary
        else -> GlossColors.TextTertiary.copy(alpha = 0.45f)
    }
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp),
        modifier = Modifier
            .defaultMinSize(minWidth = 48.dp, minHeight = 48.dp)
            .background(bg, RoundedCornerShape(10.dp))
            .clickable(enabled = enabled, onClick = onClick)
            .padding(horizontal = 10.dp, vertical = 8.dp)
    ) {
        Icon(imageVector = icon, contentDescription = label, tint = fg, modifier = Modifier.size(16.dp))
        Text(
            text = label,
            color = fg,
            fontSize = 12.sp,
            fontWeight = if (accent) FontWeight.SemiBold else FontWeight.Medium,
            maxLines = 1
        )
    }
}

/**
 * Non-blocking top banner rendered during `ReparentPicking`.
 * Keeps 60/120FPS 1-finger pan and 2-finger pinch-zoom fully active underneath.
 */
@Composable
fun MindMapReparentBanner(
    reparentState: ReparentPickState,
    onSetAsRoot: () -> Unit,
    onCancel: () -> Unit,
    modifier: Modifier = Modifier
) {
    val count = reparentState.sourceNodeIds.size
    Surface(
        color = GlossColors.SurfaceElevated.copy(alpha = 0.96f),
        shape = RoundedCornerShape(14.dp),
        border = BorderStroke(1.dp, GlossColors.Accent.copy(alpha = 0.7f)),
        shadowElevation = 10.dp,
        modifier = modifier
            .padding(horizontal = 12.dp, vertical = 10.dp)
            .widthIn(max = 580.dp)
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp)
        ) {
            Icon(
                imageVector = Icons.Default.AccountTree,
                contentDescription = null,
                tint = GlossColors.Accent,
                modifier = Modifier.size(18.dp)
            )
            Text(
                text = if (count > 1) "请点选目标节点以批量重挂 $count 张卡片" else "请点选目标节点（画布可自由平移缩放）",
                color = GlossColors.TextPrimary,
                fontSize = 12.sp,
                fontWeight = FontWeight.Medium,
                modifier = Modifier.weight(1f)
            )
            OutlinedButton(
                onClick = onSetAsRoot,
                contentPadding = PaddingValues(horizontal = 10.dp, vertical = 6.dp),
                modifier = Modifier.defaultMinSize(minHeight = 48.dp)
            ) {
                Text("设为独立根节点", fontSize = 12.sp)
            }
            OutlinedButton(
                onClick = onCancel,
                contentPadding = PaddingValues(horizontal = 10.dp, vertical = 6.dp),
                modifier = Modifier.defaultMinSize(minHeight = 48.dp)
            ) {
                Text("取消", fontSize = 12.sp, color = GlossColors.TextSecondary)
            }
        }
    }
}

/**
 * Viewport-clamped 3-way placement popover shown when the user taps a legal target node B
 * during `ReparentPicking`: `作为子节点` / `插在其前` / `插在其后`.
 */
@Composable
fun MindMapReparentPlacementPopover(
    targetScreenX: Float,
    targetScreenY: Float,
    viewportSize: IntSize,
    targetLabel: String,
    onSelectPlacement: (ReparentPlacement) -> Unit,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier
) {
    val density = LocalDensity.current
    val popoverWidthPx = with(density) { 268.dp.toPx() }
    val popoverHeightPx = with(density) { 176.dp.toPx() }
    val marginPx = with(density) { 12.dp.toPx() }

    val clampedX = (targetScreenX - popoverWidthPx * 0.5f)
        .coerceIn(marginPx, (viewportSize.width - popoverWidthPx - marginPx).coerceAtLeast(marginPx))
    val clampedY = (targetScreenY - popoverHeightPx - marginPx)
        .let { preferred ->
            if (preferred < marginPx) {
                (targetScreenY + marginPx).coerceAtMost(
                    (viewportSize.height - popoverHeightPx - marginPx).coerceAtLeast(marginPx)
                )
            } else {
                preferred
            }
        }

    Surface(
        color = GlossColors.SurfaceElevated,
        shape = RoundedCornerShape(14.dp),
        border = BorderStroke(1.dp, GlossColors.Accent.copy(alpha = 0.75f)),
        shadowElevation = 12.dp,
        modifier = modifier
            .offset { IntOffset(clampedX.roundToInt(), clampedY.roundToInt()) }
            .width(268.dp)
    ) {
        Column(
            modifier = Modifier.padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp)
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically
            ) {
                Text(
                    text = "挂载至 $targetLabel",
                    color = GlossColors.TextPrimary,
                    fontSize = 13.sp,
                    fontWeight = FontWeight.SemiBold,
                    maxLines = 1
                )
                Icon(
                    imageVector = Icons.Default.Close,
                    contentDescription = "关闭挂载菜单",
                    tint = GlossColors.TextSecondary,
                    modifier = Modifier
                        .size(24.dp)
                        .clickable(onClick = onDismiss)
                )
            }
            Button(
                onClick = { onSelectPlacement(ReparentPlacement.AsChild) },
                colors = ButtonDefaults.buttonColors(containerColor = GlossColors.Accent),
                shape = RoundedCornerShape(10.dp),
                modifier = Modifier.fillMaxWidth().defaultMinSize(minHeight = 48.dp)
            ) {
                Text("作为子节点", fontSize = 13.sp, fontWeight = FontWeight.Medium)
            }
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                OutlinedButton(
                    onClick = { onSelectPlacement(ReparentPlacement.InsertBefore) },
                    shape = RoundedCornerShape(10.dp),
                    modifier = Modifier.weight(1f).defaultMinSize(minHeight = 48.dp)
                ) {
                    Text("插在其前", fontSize = 12.sp)
                }
                OutlinedButton(
                    onClick = { onSelectPlacement(ReparentPlacement.InsertAfter) },
                    shape = RoundedCornerShape(10.dp),
                    modifier = Modifier.weight(1f).defaultMinSize(minHeight = 48.dp)
                ) {
                    Text("插在其后", fontSize = 12.sp)
                }
            }
        }
    }
}

/**
 * Multi-select bottom batch toolbar shown after long-pressing cards to enter multi-select mode.
 */
@Composable
fun MindMapMultiSelectBar(
    selectedCount: Int,
    onGroup: () -> Unit,
    onBatchReparent: () -> Unit,
    onBatchDetach: () -> Unit,
    onClear: () -> Unit,
    modifier: Modifier = Modifier
) {
    Surface(
        color = GlossColors.SurfaceElevated.copy(alpha = 0.96f),
        shape = RoundedCornerShape(16.dp),
        border = BorderStroke(1.dp, GlossColors.Accent.copy(alpha = 0.6f)),
        shadowElevation = 10.dp,
        modifier = modifier
            .padding(horizontal = 12.dp, vertical = 10.dp)
            .widthIn(max = 560.dp)
    ) {
        Row(
            modifier = Modifier
                .horizontalScroll(rememberScrollState())
                .padding(horizontal = 10.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp)
        ) {
            Text(
                text = "已选 $selectedCount 项",
                color = GlossColors.TextPrimary,
                fontSize = 12.sp,
                fontWeight = FontWeight.SemiBold,
                modifier = Modifier.padding(horizontal = 6.dp)
            )
            AdjustActionButton(
                label = "成组",
                icon = Icons.Default.Workspaces,
                enabled = selectedCount >= 1,
                accent = true,
                onClick = onGroup
            )
            AdjustActionButton(
                label = "批量重挂",
                icon = Icons.Default.AccountTree,
                enabled = selectedCount >= 1,
                onClick = onBatchReparent
            )
            AdjustActionButton(
                label = "批量脱离",
                icon = Icons.Default.CallSplit,
                enabled = selectedCount >= 1,
                onClick = onBatchDetach
            )
            AdjustActionButton(
                label = "取消",
                icon = Icons.Default.Close,
                enabled = true,
                onClick = onClear
            )
        }
    }
}
