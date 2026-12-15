package com.glossgraph.android.ui.workspace

import com.glossgraph.android.ui.mindmap.RegionBitmapTextureCache
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.glossgraph.android.GlossUiState
import com.glossgraph.android.core.*
import com.glossgraph.android.ui.theme.GlossColors
import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/**
 * Right fixed-width (`340dp` locked) collapsible inspector matching Rust desktop GlossGraph.
 * Contains 3 tabs: `文档 | 卡片 | 详情` with whole-card tap switching, pure screenshot preview,
 * `#seqNo` default tap/double-tap inline rename, Markdown render/edit toggle, tag chips,
 * bidirectional links, and cascade deletion.
 */
@Composable
fun WorkspaceInspectorPanel(
    state: GlossUiState,
    onSelectTab: (InspectorTab) -> Unit,
    onOpenDocument: (String) -> Unit,
    onImportDocument: () -> Unit,
    onRequestDeleteDocument: (String) -> Unit,
    onSelectCard: (String) -> Unit,
    onSelectTagFilter: (String?) -> Unit,
    onUpdateCard: (String, String?, String, AnnotationColor?, List<String>?) -> Unit,
    onJumpToSource: (String) -> Unit,
    onAddLink: (String, String) -> Unit,
    onDeleteCardPermanent: (String) -> Unit,
    resolveAssetFile: (String) -> File?,
    countCardsForDoc: (String) -> Int,
    modifier: Modifier = Modifier
) {
    Row(
        modifier = modifier
            .width(WorkspaceLayoutRules.INSPECTOR_WIDTH_DP.dp)
            .fillMaxHeight()
            .background(GlossColors.SurfacePrimary)
    ) {
        VerticalDivider(color = GlossColors.BorderSubtle)
        Column(modifier = Modifier.fillMaxSize()) {
            // 3-Tab Header: 文档 | 卡片 | 详情
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 10.dp, vertical = 8.dp),
                horizontalArrangement = Arrangement.spacedBy(6.dp)
            ) {
                listOf(
                    InspectorTab.Documents to "文档",
                    InspectorTab.Cards to "卡片",
                    InspectorTab.Detail to "详情"
                ).forEach { (tab, label) ->
                    val active = state.inspectorTab == tab
                    Surface(
                        color = if (active) GlossColors.Accent.copy(alpha = 0.2f) else GlossColors.SurfaceSecondary,
                        shape = RoundedCornerShape(8.dp),
                        border = BorderStroke(
                            1.dp,
                            if (active) GlossColors.Accent else GlossColors.BorderSubtle
                        ),
                        modifier = Modifier
                            .weight(1f)
                            .defaultMinSize(minHeight = 40.dp)
                            .clickable { onSelectTab(tab) }
                    ) {
                        Box(contentAlignment = Alignment.Center) {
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
            HorizontalDivider(color = GlossColors.BorderSubtle)

            when (state.inspectorTab) {
                InspectorTab.Documents -> InspectorDocumentsTab(
                    state = state,
                    onOpenDocument = onOpenDocument,
                    onImportDocument = onImportDocument,
                    onRequestDeleteDocument = onRequestDeleteDocument,
                    countCardsForDoc = countCardsForDoc
                )
                InspectorTab.Cards -> InspectorCardsTab(
                    state = state,
                    onSelectCard = onSelectCard,
                    onSelectTagFilter = onSelectTagFilter
                )
                InspectorTab.Detail -> InspectorDetailTab(
                    state = state,
                    onUpdateCard = onUpdateCard,
                    onJumpToSource = onJumpToSource,
                    onAddLink = onAddLink,
                    onSelectCard = onSelectCard,
                    onDeleteCardPermanent = onDeleteCardPermanent,
                    resolveAssetFile = resolveAssetFile
                )
            }
        }
    }
}

@Composable
private fun InspectorDocumentsTab(
    state: GlossUiState,
    onOpenDocument: (String) -> Unit,
    onImportDocument: () -> Unit,
    onRequestDeleteDocument: (String) -> Unit,
    countCardsForDoc: (String) -> Int
) {
    val docs = remember(state.snapshot.documents) { state.snapshot.documents.values.toList() }
    Column(modifier = Modifier.fillMaxSize().padding(12.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically
        ) {
            Text(
                text = "工作区文档 (${docs.size})",
                color = GlossColors.TextPrimary,
                fontSize = 13.sp,
                fontWeight = FontWeight.SemiBold
            )
            OutlinedButton(
                onClick = onImportDocument,
                contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp)
            ) {
                Icon(Icons.Default.Add, contentDescription = null, modifier = Modifier.size(14.dp))
                Spacer(Modifier.width(4.dp))
                Text("导入", fontSize = 12.sp)
            }
        }
        LazyColumn(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            items(docs, key = { it.id }) { doc ->
                val isActive = doc.id == state.activeDocId
                val cardCount = countCardsForDoc(doc.id)
                Surface(
                    color = if (isActive) GlossColors.Accent.copy(alpha = 0.14f) else GlossColors.SurfaceElevated,
                    shape = RoundedCornerShape(10.dp),
                    border = BorderStroke(
                        1.dp,
                        if (isActive) GlossColors.Accent else GlossColors.BorderSubtle
                    ),
                    modifier = Modifier
                        .fillMaxWidth()
                        .clickable { onOpenDocument(doc.id) }
                ) {
                    Row(
                        modifier = Modifier.padding(10.dp),
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            Text(
                                text = doc.title,
                                color = GlossColors.TextPrimary,
                                fontSize = 13.sp,
                                fontWeight = FontWeight.Medium,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis
                            )
                            Text(
                                text = "${doc.format.badgeLabel} · ${doc.pageCount} 页 · $cardCount 张卡片",
                                color = GlossColors.TextSecondary,
                                fontSize = 11.sp
                            )
                        }
                        IconButton(onClick = { onRequestDeleteDocument(doc.id) }) {
                            Icon(
                                imageVector = Icons.Default.Delete,
                                contentDescription = "删除文档 ${doc.title}",
                                tint = GlossColors.Danger,
                                modifier = Modifier.size(18.dp)
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun InspectorCardsTab(
    state: GlossUiState,
    onSelectCard: (String) -> Unit,
    onSelectTagFilter: (String?) -> Unit
) {
    val allTags = remember(state.snapshot.cards) {
        state.snapshot.cards.values.flatMap { it.tags }.distinct().sorted()
    }
    val cards = remember(state.snapshot.cards, state.selectedTagFilter) {
        val filter = state.selectedTagFilter
        state.snapshot.cards.values
            .filter { filter == null || filter in it.tags }
            .sortedByDescending { it.seqNo }
    }
    Column(modifier = Modifier.fillMaxSize().padding(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        if (allTags.isNotEmpty()) {
            LazyRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                item {
                    FilterChip(
                        selected = state.selectedTagFilter == null,
                        onClick = { onSelectTagFilter(null) },
                        label = { Text("全部", fontSize = 11.sp) }
                    )
                }
                items(allTags) { tag ->
                    FilterChip(
                        selected = state.selectedTagFilter == tag,
                        onClick = { onSelectTagFilter(if (state.selectedTagFilter == tag) null else tag) },
                        label = { Text("#$tag", fontSize = 11.sp) }
                    )
                }
            }
        }
        LazyColumn(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            items(cards, key = { it.id }) { card ->
                val isSelected = card.id == state.selectedCardId
                Surface(
                    color = if (isSelected) GlossColors.Accent.copy(alpha = 0.14f) else GlossColors.SurfaceElevated,
                    shape = RoundedCornerShape(10.dp),
                    border = BorderStroke(
                        1.dp,
                        if (isSelected) GlossColors.Accent else GlossColors.BorderSubtle
                    ),
                    modifier = Modifier
                        .fillMaxWidth()
                        .defaultMinSize(minHeight = 48.dp)
                        .clickable { onSelectCard(card.id) }
                ) {
                    Column(modifier = Modifier.padding(10.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        Text(
                            text = card.displayLabel(),
                            color = GlossColors.TextPrimary,
                            fontSize = 13.sp,
                            fontWeight = FontWeight.SemiBold,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis
                        )
                        if (card.excerptText.isNotBlank()) {
                            Text(
                                text = card.excerptText,
                                color = GlossColors.TextSecondary,
                                fontSize = 12.sp,
                                maxLines = 2,
                                overflow = TextOverflow.Ellipsis
                            )
                        }
                        if (card.tags.isNotEmpty()) {
                            Text(
                                text = card.tags.joinToString(" ") { "#$it" },
                                color = GlossColors.Accent,
                                fontSize = 11.sp
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun InspectorDetailTab(
    state: GlossUiState,
    onUpdateCard: (String, String?, String, AnnotationColor?, List<String>?) -> Unit,
    onJumpToSource: (String) -> Unit,
    onAddLink: (String, String) -> Unit,
    onSelectCard: (String) -> Unit,
    onDeleteCardPermanent: (String) -> Unit,
    resolveAssetFile: (String) -> File?
) {
    val card = state.selectedCardId?.let { state.snapshot.cards[it] }
    if (card == null) {
        Box(modifier = Modifier.fillMaxSize().padding(20.dp), contentAlignment = Alignment.Center) {
            Text("在脑图或卡片列表中选择一张卡片查看详情", color = GlossColors.TextSecondary, fontSize = 13.sp)
        }
        return
    }

    var editingTitle by remember(card.id) { mutableStateOf(false) }
    var titleDraft by remember(card.id, card.customTitle) { mutableStateOf(card.customTitle.orEmpty()) }
    var editingNote by remember(card.id) { mutableStateOf(false) }
    var noteDraft by remember(card.id, card.noteMarkdown) { mutableStateOf(card.noteMarkdown) }
    var newTagDraft by remember(card.id) { mutableStateOf("") }

    val primaryAnchor = state.snapshot.resolvableSourceAnchor(card)
    val regionPayload = primaryAnchor?.payload as? AnchorPayload.Region
    val outgoing = state.linkIndex.outgoing(card.id)
    val incoming = state.linkIndex.incoming(card.id)

    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(14.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp)
    ) {
        // Default `#seqNo` header with click / double-tap inline rename
        if (editingTitle) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp)
            ) {
                OutlinedTextField(
                    value = titleDraft,
                    onValueChange = { titleDraft = it },
                    placeholder = { Text(card.seqLabel()) },
                    singleLine = true,
                    modifier = Modifier.weight(1f)
                )
                Button(
                    onClick = {
                        onUpdateCard(card.id, titleDraft.ifBlank { null }, noteDraft, card.color, null)
                        editingTitle = false
                    }
                ) {
                    Text("保存", fontSize = 12.sp)
                }
            }
        } else {
            Surface(
                color = GlossColors.SurfaceElevated,
                shape = RoundedCornerShape(8.dp),
                modifier = Modifier
                    .fillMaxWidth()
                    .pointerInput(card.id) {
                        detectTapGestures(
                            onTap = { editingTitle = true },
                            onDoubleTap = { editingTitle = true }
                        )
                    }
            ) {
                Column(modifier = Modifier.padding(10.dp)) {
                    Text(
                        text = card.displayLabel(),
                        color = GlossColors.TextPrimary,
                        fontSize = 15.sp,
                        fontWeight = FontWeight.SemiBold
                    )
                    Text(
                        text = "点击或双击命名 · ${card.seqLabel()}",
                        color = GlossColors.TextTertiary,
                        fontSize = 11.sp
                    )
                }
            }
        }

        // Pure region screenshot preview
        if (regionPayload != null) {
            val cropBitmap by produceState<androidx.compose.ui.graphics.ImageBitmap?>(
                initialValue = null,
                key1 = regionPayload.imageBlobHash
            ) {
                value = withContext(Dispatchers.IO) {
                    val file = resolveAssetFile(regionPayload.imageBlobHash)
                    if (file != null && file.exists()) {
                        RegionBitmapTextureCache.decodeDownsampledBitmap(file)?.asImageBitmap()
                    } else null
                }
            }
            if (cropBitmap != null) {
                Image(
                    bitmap = cropBitmap!!,
                    contentDescription = "卡片截图 ${card.seqLabel()}",
                    contentScale = ContentScale.FillWidth,
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(max = 200.dp)
                        .clip(RoundedCornerShape(8.dp))
                )
            } else {
                Surface(
                    color = GlossColors.SurfaceSecondary,
                    shape = RoundedCornerShape(8.dp),
                    modifier = Modifier.fillMaxWidth().padding(vertical = 2.dp)
                ) {
                    Text(
                        text = "区域截图 · 第 ${primaryAnchor.pageIdx + 1} 页",
                        color = GlossColors.TextSecondary,
                        fontSize = 12.sp,
                        modifier = Modifier.padding(12.dp)
                    )
                }
            }
        }

        // Color Chips
        LazyRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            items(AnnotationColor.entries) { col ->
                FilterChip(
                    selected = card.color == col,
                    onClick = { onUpdateCard(card.id, card.customTitle, noteDraft, col, null) },
                    label = { Text(col.displayNameZh, fontSize = 11.sp) }
                )
            }
        }

        // Markdown Note Render / Edit Toggle
        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically
            ) {
                Text("Markdown 批注", color = GlossColors.TextSecondary, fontSize = 12.sp, fontWeight = FontWeight.Medium)
                TextButton(onClick = {
                    if (editingNote) {
                        onUpdateCard(card.id, card.customTitle, noteDraft, card.color, null)
                    }
                    editingNote = !editingNote
                }) {
                    Text(if (editingNote) "完成" else "编辑", fontSize = 12.sp)
                }
            }
            if (editingNote) {
                OutlinedTextField(
                    value = noteDraft,
                    onValueChange = { noteDraft = it },
                    minLines = 3,
                    modifier = Modifier.fillMaxWidth()
                )
            } else {
                Surface(
                    color = GlossColors.SurfaceElevated,
                    shape = RoundedCornerShape(8.dp),
                    modifier = Modifier.fillMaxWidth().clickable { editingNote = true }
                ) {
                    Text(
                        text = card.noteMarkdown.ifBlank { "点击添加 Markdown 批注…" },
                        color = if (card.noteMarkdown.isBlank()) GlossColors.TextTertiary else GlossColors.TextPrimary,
                        fontSize = 12.sp,
                        lineHeight = 18.sp,
                        modifier = Modifier.padding(10.dp)
                    )
                }
            }
        }

        // Tag Chips + Add Tag
        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Text("标签", color = GlossColors.TextSecondary, fontSize = 12.sp, fontWeight = FontWeight.Medium)
            LazyRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                items(card.tags) { tag ->
                    InputChip(
                        selected = true,
                        onClick = {
                            onUpdateCard(card.id, card.customTitle, noteDraft, card.color, card.tags - tag)
                        },
                        label = { Text("#$tag", fontSize = 11.sp) },
                        trailingIcon = { Icon(Icons.Default.Close, contentDescription = "移除标签 $tag", modifier = Modifier.size(14.dp)) }
                    )
                }
            }
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                OutlinedTextField(
                    value = newTagDraft,
                    onValueChange = { newTagDraft = it },
                    placeholder = { Text("添加标签") },
                    singleLine = true,
                    modifier = Modifier.weight(1f)
                )
                OutlinedButton(
                    onClick = {
                        val cleaned = newTagDraft.trim().removePrefix("#")
                        if (cleaned.isNotEmpty() && cleaned !in card.tags) {
                            onUpdateCard(card.id, card.customTitle, noteDraft, card.color, card.tags + cleaned)
                        }
                        newTagDraft = ""
                    }
                ) {
                    Text("添加", fontSize = 12.sp)
                }
            }
        }

        // Bidirectional Links
        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Text(
                text = "双向链接 · 正链 ${outgoing.size} · 反链 ${incoming.size}",
                color = GlossColors.TextSecondary,
                fontSize = 12.sp,
                fontWeight = FontWeight.Medium
            )
            (outgoing.map { it.targetId to "→" } + incoming.map { it.sourceId to "←" }).forEach { (otherId, arrow) ->
                val other = state.snapshot.cards[otherId] ?: return@forEach
                Surface(
                    color = GlossColors.SurfaceElevated,
                    shape = RoundedCornerShape(8.dp),
                    modifier = Modifier.fillMaxWidth().clickable { onSelectCard(other.id) }
                ) {
                    Text(
                        text = "$arrow ${other.displayLabel()}",
                        color = GlossColors.Accent,
                        fontSize = 12.sp,
                        modifier = Modifier.padding(horizontal = 10.dp, vertical = 8.dp)
                    )
                }
            }
            val candidate = state.snapshot.cards.values.firstOrNull {
                it.id != card.id && outgoing.none { l -> l.targetId == it.id }
            }
            if (candidate != null) {
                TextButton(onClick = { onAddLink(card.id, candidate.id) }) {
                    Text("+ 建立双链至 ${candidate.displayLabel()}", fontSize = 12.sp)
                }
            }
        }

        if (primaryAnchor != null) {
            OutlinedButton(
                onClick = { onJumpToSource(card.id) },
                modifier = Modifier.fillMaxWidth().defaultMinSize(minHeight = 48.dp)
            ) {
                Text("回溯原文第 ${primaryAnchor.pageIdx + 1} 页")
            }
        }

        TextButton(
            onClick = { onDeleteCardPermanent(card.id) },
            modifier = Modifier.fillMaxWidth().defaultMinSize(minHeight = 48.dp)
        ) {
            Text("彻底删除卡片", color = GlossColors.Danger)
        }
    }
}
