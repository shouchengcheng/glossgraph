package com.glossgraph.android.ui.workspace

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.HelpOutline
import androidx.compose.material.icons.automirrored.filled.Redo
import androidx.compose.material.icons.automirrored.filled.Undo
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.ViewSidebar
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.glossgraph.android.core.Document
import com.glossgraph.android.ui.theme.GlossColors

/**
 * Minimal top bar aligned 1:1 with Rust desktop GlossGraph (`width >= 720dp`):
 * - Left: open document tabs (tap to switch, `×` to close & release cached PDF memory, `+` import)
 * - Center: 3-segment switcher `文档 | 分栏 | 脑图`
 * - Right: Undo/Redo, Global Search, Inspector toggle, Help (`?`)
 */
@Composable
fun WorkspaceTopBar(
    openDocs: List<Document>,
    activeDocId: String?,
    layoutMode: WorkspaceLayoutMode,
    inspectorOpen: Boolean,
    canUndo: Boolean,
    canRedo: Boolean,
    onSelectDoc: (String) -> Unit,
    onCloseDocTab: (String) -> Unit,
    onImportClick: () -> Unit,
    onSelectLayoutMode: (WorkspaceLayoutMode) -> Unit,
    onUndo: () -> Unit,
    onRedo: () -> Unit,
    onOpenSearch: () -> Unit,
    onToggleInspector: () -> Unit,
    onOpenHelp: () -> Unit,
    modifier: Modifier = Modifier
) {
    Column(modifier = modifier.fillMaxWidth().background(GlossColors.SurfacePrimary)) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .height(52.dp)
                .padding(horizontal = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp)
        ) {
            // Left: Open Document Tabs
            Row(
                modifier = Modifier
                    .weight(1f)
                    .horizontalScroll(rememberScrollState()),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp)
            ) {
                for (doc in openDocs) {
                    val isActive = doc.id == activeDocId
                    Surface(
                        color = if (isActive) GlossColors.SurfaceElevated else GlossColors.SurfacePrimary,
                        shape = RoundedCornerShape(8.dp),
                        border = if (isActive) BorderStroke(1.dp, GlossColors.BorderStrong) else null,
                        modifier = Modifier
                            .height(36.dp)
                            .widthIn(max = 180.dp)
                            .clickable { onSelectDoc(doc.id) }
                    ) {
                        Row(
                            modifier = Modifier.padding(start = 10.dp, end = 4.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp)
                        ) {
                            Text(
                                text = doc.format.badgeLabel,
                                color = GlossColors.TextTertiary,
                                fontSize = 10.sp,
                                fontWeight = FontWeight.Medium
                            )
                            Text(
                                text = doc.title,
                                color = if (isActive) GlossColors.TextPrimary else GlossColors.TextSecondary,
                                fontSize = 12.sp,
                                fontWeight = if (isActive) FontWeight.SemiBold else FontWeight.Normal,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.weight(1f, fill = false)
                            )
                            Box(
                                contentAlignment = Alignment.Center,
                                modifier = Modifier
                                    .size(28.dp)
                                    .clickable { onCloseDocTab(doc.id) }
                            ) {
                                Icon(
                                    imageVector = Icons.Default.Close,
                                    contentDescription = "关闭文档标签 ${doc.title}",
                                    tint = GlossColors.TextTertiary,
                                    modifier = Modifier.size(14.dp)
                                )
                            }
                        }
                    }
                }
                IconButton(
                    onClick = onImportClick,
                    modifier = Modifier.size(36.dp)
                ) {
                    Icon(
                        imageVector = Icons.Default.Add,
                        contentDescription = "导入文档",
                        tint = GlossColors.TextSecondary,
                        modifier = Modifier.size(18.dp)
                    )
                }
            }

            // Center: 3-Segment View Mode Switcher (`文档 | 分栏 | 脑图`)
            Surface(
                color = GlossColors.SurfaceSecondary,
                shape = RoundedCornerShape(10.dp),
                border = BorderStroke(1.dp, GlossColors.BorderSubtle)
            ) {
                Row(
                    modifier = Modifier.padding(3.dp),
                    horizontalArrangement = Arrangement.spacedBy(2.dp)
                ) {
                    listOf(
                        WorkspaceLayoutMode.DocumentOnly to "文档",
                        WorkspaceLayoutMode.Split to "分栏",
                        WorkspaceLayoutMode.MindMapOnly to "脑图"
                    ).forEach { (mode, label) ->
                        val active = layoutMode == mode
                        Box(
                            contentAlignment = Alignment.Center,
                            modifier = Modifier
                                .defaultMinSize(minWidth = 52.dp, minHeight = 32.dp)
                                .background(
                                    color = if (active) GlossColors.Accent else GlossColors.SurfaceSecondary,
                                    shape = RoundedCornerShape(7.dp)
                                )
                                .clickable { onSelectLayoutMode(mode) }
                                .padding(horizontal = 12.dp, vertical = 6.dp)
                        ) {
                            Text(
                                text = label,
                                color = if (active) GlossColors.TextPrimary else GlossColors.TextSecondary,
                                fontSize = 12.sp,
                                fontWeight = if (active) FontWeight.SemiBold else FontWeight.Medium
                            )
                        }
                    }
                }
            }

            // Right: Undo/Redo, Search, Inspector Toggle, Help
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(2.dp)
            ) {
                IconButton(onClick = onUndo, enabled = canUndo) {
                    Icon(
                        imageVector = Icons.AutoMirrored.Filled.Undo,
                        contentDescription = "撤销",
                        tint = if (canUndo) GlossColors.TextPrimary else GlossColors.TextTertiary.copy(alpha = 0.4f)
                    )
                }
                IconButton(onClick = onRedo, enabled = canRedo) {
                    Icon(
                        imageVector = Icons.AutoMirrored.Filled.Redo,
                        contentDescription = "重做",
                        tint = if (canRedo) GlossColors.TextPrimary else GlossColors.TextTertiary.copy(alpha = 0.4f)
                    )
                }
                IconButton(onClick = onOpenSearch) {
                    Icon(
                        imageVector = Icons.Default.Search,
                        contentDescription = "全局搜索",
                        tint = GlossColors.TextPrimary
                    )
                }
                IconButton(onClick = onToggleInspector) {
                    Icon(
                        imageVector = Icons.Default.ViewSidebar,
                        contentDescription = if (inspectorOpen) "隐藏检查器" else "展开检查器",
                        tint = if (inspectorOpen) GlossColors.Accent else GlossColors.TextSecondary
                    )
                }
                IconButton(onClick = onOpenHelp) {
                    Icon(
                        imageVector = Icons.AutoMirrored.Filled.HelpOutline,
                        contentDescription = "帮助与快捷键",
                        tint = GlossColors.TextSecondary
                    )
                }
            }
        }
        HorizontalDivider(color = GlossColors.BorderSubtle)
    }
}
