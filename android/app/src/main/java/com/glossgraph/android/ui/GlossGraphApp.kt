package com.glossgraph.android.ui

import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.Redo
import androidx.compose.material.icons.automirrored.filled.Undo
import androidx.compose.material.icons.filled.AccountTree
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.AutoFixHigh
import androidx.compose.material.icons.filled.Book
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.Style
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.glossgraph.android.GlossTab
import com.glossgraph.android.GlossUiState
import com.glossgraph.android.GlossViewModel
import com.glossgraph.android.core.AnnotationColor
import com.glossgraph.android.core.Card
import com.glossgraph.android.ui.theme.GlossColors

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun GlossGraphApp(viewModel: GlossViewModel) {
    val state by viewModel.uiState.collectAsState()

    Scaffold(
        containerColor = GlossColors.SurfaceCanvas,
        topBar = {
            TopAppBar(
                colors = TopAppBarDefaults.topAppBarColors(
                    containerColor = GlossColors.SurfacePrimary,
                    titleContentColor = GlossColors.TextPrimary
                ),
                title = {
                    Text(
                        text = when (state.activeTab) {
                            GlossTab.Reader -> state.activeDocument?.title ?: "GlossGraph"
                            GlossTab.MindMap -> "脑图画布"
                            GlossTab.Cards -> "卡片库"
                            GlossTab.Library -> "文档库"
                        },
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        fontSize = 16.sp,
                        fontWeight = FontWeight.SemiBold
                    )
                },
                actions = {
                    IconButton(onClick = viewModel::undo, enabled = state.canUndo) {
                        Icon(Icons.AutoMirrored.Filled.Undo, contentDescription = "撤销")
                    }
                    IconButton(onClick = viewModel::redo, enabled = state.canRedo) {
                        Icon(Icons.AutoMirrored.Filled.Redo, contentDescription = "重做")
                    }
                    if (state.activeTab == GlossTab.MindMap) {
                        IconButton(onClick = viewModel::autoTidyLayout) {
                            Icon(Icons.Default.AutoFixHigh, contentDescription = "自动排版")
                        }
                    }
                }
            )
        },
        bottomBar = {
            NavigationBar(containerColor = GlossColors.SurfacePrimary) {
                NavigationBarItem(
                    selected = state.activeTab == GlossTab.Reader,
                    onClick = { viewModel.selectTab(GlossTab.Reader) },
                    icon = { Icon(Icons.Default.Book, contentDescription = "精读") },
                    label = { Text("精读") }
                )
                NavigationBarItem(
                    selected = state.activeTab == GlossTab.MindMap,
                    onClick = { viewModel.selectTab(GlossTab.MindMap) },
                    icon = { Icon(Icons.Default.AccountTree, contentDescription = "脑图") },
                    label = { Text("脑图") }
                )
                NavigationBarItem(
                    selected = state.activeTab == GlossTab.Cards,
                    onClick = { viewModel.selectTab(GlossTab.Cards) },
                    icon = { Icon(Icons.Default.Style, contentDescription = "卡片") },
                    label = { Text("卡片") }
                )
                NavigationBarItem(
                    selected = state.activeTab == GlossTab.Library,
                    onClick = { viewModel.selectTab(GlossTab.Library) },
                    icon = { Icon(Icons.Default.Folder, contentDescription = "文档") },
                    label = { Text("文档") }
                )
            }
        }
    ) { padding ->
        Box(modifier = Modifier.fillMaxSize().padding(padding)) {
            when (state.activeTab) {
                GlossTab.Reader -> ReaderTabView(state, viewModel)
                GlossTab.MindMap -> MindMapCanvas(
                    snapshot = state.snapshot,
                    selectedNodeId = state.selectedNodeId,
                    showBacklinks = state.showBacklinks,
                    showNotes = state.showNotes,
                    onSelectNode = viewModel::selectNode,
                    onMoveNode = viewModel::moveNode,
                    onJumpToSource = viewModel::jumpToCardSource
                )
                GlossTab.Cards -> CardsTabView(state, viewModel)
                GlossTab.Library -> LibraryTabView(state, viewModel)
            }
        }

        val detailCard = state.selectedCardId?.let { state.snapshot.cards[it] }
        if (detailCard != null && state.showCardSheet) {
            CardDetailModalSheet(
                card = detailCard,
                state = state,
                onDismiss = viewModel::dismissCardSheet,
                onSave = { title, note, color ->
                    viewModel.updateCard(detailCard.id, title, note, color)
                },
                onJumpToSource = { viewModel.jumpToCardSource(detailCard.id) },
                onAddLink = { targetId -> viewModel.createLink(detailCard.id, targetId) },
                onDeletePermanent = { viewModel.deleteCardPermanently(detailCard.id) }
            )
        }
    }
}

@Composable
private fun ReaderTabView(state: GlossUiState, viewModel: GlossViewModel) {
    val doc = state.activeDocument
    Column(
        modifier = Modifier
            .fillMaxSize()
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp)
    ) {
        if (doc == null) {
            Text("请从文档库选择或导入 PDF / Markdown / 图片文档。", color = GlossColors.TextSecondary)
        } else {
            Surface(
                color = GlossColors.PaperBg,
                shape = RoundedCornerShape(12.dp),
                modifier = Modifier.fillMaxWidth().weight(1f)
            ) {
                Column(modifier = Modifier.padding(20.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    Text(
                        text = doc.title,
                        color = androidx.compose.ui.graphics.Color(0xFF111827),
                        fontSize = 18.sp,
                        fontWeight = FontWeight.Bold
                    )
                    Text(
                        text = "${doc.format.badgeLabel} · 第 ${state.currentPageIdx + 1} / ${maxOf(1, doc.pageCount)} 页",
                        color = androidx.compose.ui.graphics.Color(0xFF6B7280),
                        fontSize = 12.sp
                    )
                    HorizontalDivider()
                    val docAnchors = remember(state.snapshot.anchors, doc.id) {
                        state.snapshot.anchors.values
                            .filter { it.docId == doc.id }
                            .sortedWith(compareBy({ it.pageIdx }, { it.createdAtMs }))
                    }
                    val listState = rememberLazyListState()
                    LaunchedEffect(state.jumpRequestSeq, state.focusedAnchorId, doc.id) {
                        val targetId = state.focusedAnchorId ?: return@LaunchedEffect
                        val idx = docAnchors.indexOfFirst { it.id == targetId }
                        if (idx >= 0) {
                            listState.animateScrollToItem(idx)
                        }
                    }
                    LazyColumn(
                        state = listState,
                        verticalArrangement = Arrangement.spacedBy(10.dp)
                    ) {
                        items(docAnchors, key = { it.id }) { anchor ->
                            val card = state.snapshot.cards.values.firstOrNull { anchor.id in it.allAnchorIds() }
                            val isFocused = anchor.id == state.focusedAnchorId
                            Surface(
                                color = (card?.color ?: AnnotationColor.Yellow).let { GlossColors.annotationFill(it) },
                                shape = RoundedCornerShape(8.dp),
                                border = if (isFocused) BorderStroke(2.dp, GlossColors.Accent) else null,
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clickable { card?.let { viewModel.openCardSheet(it.id) } }
                            ) {
                                Column(modifier = Modifier.padding(12.dp)) {
                                    Text(
                                        text = card?.excerptText ?: "摘录锚点",
                                        color = androidx.compose.ui.graphics.Color(0xFF111827),
                                        fontSize = 14.sp
                                    )
                                    Text(
                                        text = "${card?.displayLabel().orEmpty()} · 第 ${anchor.pageIdx + 1} 页",
                                        color = androidx.compose.ui.graphics.Color(0xFF4B5563),
                                        fontSize = 11.sp
                                    )
                                }
                            }
                        }
                    }
                }
            }
            Button(
                onClick = { viewModel.quickExcerptFromReader() },
                modifier = Modifier.fillMaxWidth().height(48.dp),
                shape = RoundedCornerShape(12.dp)
            ) {
                Text("高亮摘录并加入脑图")
            }
        }
    }
}

@Composable
private fun CardsTabView(state: GlossUiState, viewModel: GlossViewModel) {
    val cards = remember(state.snapshot.cards) {
        state.snapshot.cards.values.sortedByDescending { it.seqNo }
    }
    LazyColumn(
        contentPadding = PaddingValues(16.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp)
    ) {
        items(cards, key = { it.id }) { card ->
            Surface(
                color = GlossColors.SurfaceElevated,
                shape = RoundedCornerShape(12.dp),
                modifier = Modifier
                    .fillMaxWidth()
                    .clickable { viewModel.openCardSheet(card.id) }
            ) {
                Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        Text(
                            text = card.displayLabel(),
                            color = GlossColors.TextPrimary,
                            fontWeight = FontWeight.SemiBold,
                            fontSize = 14.sp
                        )
                        Text(
                            text = card.color?.displayNameZh ?: "默认",
                            color = GlossColors.TextSecondary,
                            fontSize = 12.sp
                        )
                    }
                    Text(
                        text = card.excerptText,
                        color = GlossColors.TextSecondary,
                        fontSize = 13.sp,
                        maxLines = 3,
                        overflow = TextOverflow.Ellipsis
                    )
                }
            }
        }
    }
}

@Composable
private fun LibraryTabView(state: GlossUiState, viewModel: GlossViewModel) {
    val docs = remember(state.snapshot.documents) { state.snapshot.documents.values.toList() }
    var pendingDeleteDocId by remember { mutableStateOf<String?>(null) }

    val openDocLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.OpenDocument()
    ) { uri ->
        if (uri != null) {
            viewModel.importDocumentFromUri(uri)
        }
    }

    Column(modifier = Modifier.fillMaxSize()) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp, vertical = 12.dp),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically
        ) {
            Text(
                text = "文档库（${docs.size}）",
                color = GlossColors.TextPrimary,
                fontWeight = FontWeight.SemiBold,
                fontSize = 15.sp
            )
            Button(
                onClick = {
                    openDocLauncher.launch(
                        arrayOf(
                            "application/pdf",
                            "text/markdown",
                            "text/plain",
                            "image/*",
                            "application/epub+zip"
                        )
                    )
                },
                shape = RoundedCornerShape(10.dp)
            ) {
                Icon(Icons.Default.Add, contentDescription = null, modifier = Modifier.size(16.dp))
                Spacer(modifier = Modifier.width(6.dp))
                Text("导入文档")
            }
        }

        if (docs.isEmpty()) {
            Box(
                modifier = Modifier.fillMaxSize().padding(24.dp),
                contentAlignment = Alignment.Center
            ) {
                Text("暂无文档，点击上方「导入文档」添加本地 PDF / MD / TXT / 图片。", color = GlossColors.TextSecondary)
            }
        } else {
            LazyColumn(
                contentPadding = PaddingValues(horizontal = 16.dp, vertical = 4.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp)
            ) {
                items(docs, key = { it.id }) { doc ->
                    val boundCount = remember(state.snapshot, doc.id) {
                        viewModel.countCardsForDocument(doc.id)
                    }
                    Surface(
                        color = GlossColors.SurfaceElevated,
                        shape = RoundedCornerShape(12.dp),
                        modifier = Modifier
                            .fillMaxWidth()
                            .clickable { viewModel.openDocument(doc.id) }
                    ) {
                        Row(
                            modifier = Modifier.padding(14.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween
                        ) {
                            Column(
                                modifier = Modifier.weight(1f),
                                verticalArrangement = Arrangement.spacedBy(4.dp)
                            ) {
                                Text(
                                    doc.title,
                                    color = GlossColors.TextPrimary,
                                    fontWeight = FontWeight.SemiBold,
                                    fontSize = 15.sp
                                )
                                Text(
                                    text = "${doc.format.badgeLabel} · ${doc.pageCount} 页 · ${boundCount} 张卡片",
                                    color = GlossColors.TextSecondary,
                                    fontSize = 12.sp
                                )
                            }
                            IconButton(onClick = { pendingDeleteDocId = doc.id }) {
                                Icon(
                                    Icons.Default.Delete,
                                    contentDescription = "删除文档 ${doc.title}",
                                    tint = GlossColors.Danger
                                )
                            }
                        }
                    }
                }
            }
        }
    }

    val pendingDoc = pendingDeleteDocId?.let { state.snapshot.documents[it] }
    if (pendingDoc != null) {
        val cardCount = viewModel.countCardsForDocument(pendingDoc.id)
        AlertDialog(
            onDismissRequest = { pendingDeleteDocId = null },
            containerColor = GlossColors.SurfaceElevated,
            title = { Text("删除文档", color = GlossColors.TextPrimary) },
            text = {
                Text(
                    text = if (cardCount > 0) {
                        "《${pendingDoc.title}》关联了 $cardCount 张知识卡片。是否保留这些卡片？若保留卡片，对应卡片将移除回溯原文档的功能。"
                    } else {
                        "确定要删除《${pendingDoc.title}》吗？该文档未关联知识卡片。"
                    },
                    color = GlossColors.TextSecondary,
                    fontSize = 13.sp
                )
            },
            confirmButton = {
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    if (cardCount > 0) {
                        Button(
                            onClick = {
                                viewModel.deleteDocument(pendingDoc.id, keepCards = true)
                                pendingDeleteDocId = null
                            }
                        ) {
                            Text("删除文档，保留卡片（移除回溯）")
                        }
                    }
                    OutlinedButton(
                        onClick = {
                            viewModel.deleteDocument(pendingDoc.id, keepCards = false)
                            pendingDeleteDocId = null
                        }
                    ) {
                        Text(
                            if (cardCount > 0) "删除文档并同时删除 $cardCount 张卡片" else "确认删除文档",
                            color = GlossColors.Danger
                        )
                    }
                }
            },
            dismissButton = {
                TextButton(onClick = { pendingDeleteDocId = null }) {
                    Text("取消")
                }
            }
        )
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun CardDetailModalSheet(
    card: Card,
    state: GlossUiState,
    onDismiss: () -> Unit,
    onSave: (String?, String, AnnotationColor?) -> Unit,
    onJumpToSource: () -> Unit,
    onAddLink: (String) -> Unit,
    onDeletePermanent: () -> Unit
) {
    var titleText by remember(card.id) { mutableStateOf(card.customTitle.orEmpty()) }
    var noteText by remember(card.id) { mutableStateOf(card.noteMarkdown) }
    var selectedColor by remember(card.id) { mutableStateOf(card.color ?: AnnotationColor.Yellow) }

    val outgoing = state.linkIndex.outgoing(card.id)
    val incoming = state.linkIndex.incoming(card.id)

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        containerColor = GlossColors.SurfaceElevated
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 20.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp)
        ) {
            Text(
                text = "卡片详情 ${card.seqLabel()}",
                color = GlossColors.TextPrimary,
                fontWeight = FontWeight.SemiBold,
                fontSize = 16.sp
            )
            OutlinedTextField(
                value = titleText,
                onValueChange = { titleText = it },
                label = { Text("自定义标题（可选）") },
                singleLine = true,
                modifier = Modifier.fillMaxWidth()
            )
            OutlinedTextField(
                value = noteText,
                onValueChange = { noteText = it },
                label = { Text("Markdown 批注") },
                minLines = 3,
                modifier = Modifier.fillMaxWidth()
            )
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                AnnotationColor.entries.forEach { c ->
                    FilterChip(
                        selected = selectedColor == c,
                        onClick = { selectedColor = c },
                        label = { Text(c.displayNameZh, fontSize = 12.sp) }
                    )
                }
            }
            Text(
                text = "双向链接 · 正链 ${outgoing.size} · 反链 ${incoming.size}",
                color = GlossColors.TextSecondary,
                fontSize = 12.sp
            )
            val hasResolvableSource = state.snapshot.resolvableSourceAnchor(card) != null
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(10.dp)
            ) {
                if (hasResolvableSource) {
                    OutlinedButton(onClick = onJumpToSource, modifier = Modifier.weight(1f)) {
                        Text("回溯原文")
                    }
                }
                Button(
                    onClick = {
                        onSave(titleText.ifBlank { null }, noteText, selectedColor)
                        onDismiss()
                    },
                    modifier = Modifier.weight(1f)
                ) {
                    Text("保存")
                }
            }
            val candidateTarget = state.snapshot.cards.values.firstOrNull {
                it.id != card.id && outgoing.none { l -> l.targetId == it.id }
            }
            if (candidateTarget != null) {
                TextButton(onClick = { onAddLink(candidateTarget.id) }) {
                    Text("快速建链至 ${candidateTarget.displayLabel()}")
                }
            }
            TextButton(onClick = onDeletePermanent) {
                Text("彻底删除卡片", color = GlossColors.Danger)
            }
            Spacer(modifier = Modifier.height(16.dp))
        }
    }
}
