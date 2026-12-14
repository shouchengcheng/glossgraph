package com.glossgraph.android.ui

import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectDragGestures
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.ArrowForward
import androidx.compose.material.icons.automirrored.filled.Redo
import androidx.compose.material.icons.automirrored.filled.Undo
import androidx.compose.material.icons.filled.AccountTree
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.AutoFixHigh
import androidx.compose.material.icons.filled.Book
import androidx.compose.material.icons.filled.Crop
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.Style
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.glossgraph.android.DocumentPageRenderState
import com.glossgraph.android.GlossTab
import com.glossgraph.android.GlossUiState
import com.glossgraph.android.GlossViewModel
import com.glossgraph.android.core.AnchorPayload
import com.glossgraph.android.core.AnnotationColor
import com.glossgraph.android.core.Card
import com.glossgraph.android.core.Document
import com.glossgraph.android.core.DocumentFormat
import com.glossgraph.android.core.NormRect
import com.glossgraph.android.doc.DocumentImportHelper
import com.glossgraph.android.doc.PdfRenderStage
import com.glossgraph.android.doc.PdfSlidingWindowPolicy
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.launch
import com.glossgraph.android.ui.document.EditableRegionBox
import com.glossgraph.android.ui.document.ReaderViewportRules
import com.glossgraph.android.ui.document.RegionBoxOverlay
import com.glossgraph.android.ui.theme.GlossColors
import com.glossgraph.android.ui.workspace.DesktopSplitWorkspace
import com.glossgraph.android.ui.workspace.WorkspaceInspectorPanel
import com.glossgraph.android.ui.workspace.WorkspaceLayoutRules
import com.glossgraph.android.ui.workspace.WorkspaceTopBar

private val IMPORT_DOCUMENT_MIME_TYPES = arrayOf(
    "application/pdf",
    "application/octet-stream",
    "text/markdown",
    "text/plain",
    "image/*",
    "application/epub+zip"
)

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun GlossGraphApp(viewModel: GlossViewModel) {
    val state by viewModel.uiState.collectAsState()
    val snackbarHostState = remember { SnackbarHostState() }
    var pendingDeleteDocId by remember { mutableStateOf<String?>(null) }

    val openDocLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.OpenDocument()
    ) { uri ->
        if (uri != null) {
            viewModel.importDocumentFromUri(uri)
        }
    }
    val launchImportDocument = remember(openDocLauncher) {
        {
            openDocLauncher.launch(IMPORT_DOCUMENT_MIME_TYPES)
        }
    }

    LaunchedEffect(state.errorSeq, state.errorMessage) {
        val msg = state.errorMessage ?: return@LaunchedEffect
        snackbarHostState.showSnackbar(
            message = msg,
            actionLabel = "知道了",
            duration = SnackbarDuration.Long
        )
        viewModel.clearErrorMessage()
    }

    LaunchedEffect(state.undoSnackbar?.seq) {
        val event = state.undoSnackbar ?: return@LaunchedEffect
        val res = snackbarHostState.showSnackbar(
            message = event.message,
            actionLabel = if (event.undoable) "撤销" else null,
            duration = SnackbarDuration.Short
        )
        if (res == SnackbarResult.ActionPerformed && event.undoable) {
            viewModel.undo()
        }
        viewModel.clearUndoSnackbar()
    }

    val renderMindMap: @Composable (Boolean) -> Unit = { openSheetOnTap ->
        MindMapCanvas(
            snapshot = state.snapshot,
            selectedNodeId = state.selectedNodeId,
            multiSelectedNodeIds = state.multiSelectedNodeIds,
            reparentState = state.reparentState,
            highlightedNodeId = state.highlightedNodeId,
            showBacklinks = state.showBacklinks,
            showNotes = state.showNotes,
            selectedTagFilter = state.selectedTagFilter,
            onSelectNode = { nodeId -> viewModel.selectNode(nodeId, openSheet = openSheetOnTap) },
            onLongPressNode = viewModel::toggleMultiSelectNode,
            onClearSelection = viewModel::clearNodeSelection,
            onMoveNode = viewModel::moveNode,
            onJumpToSource = viewModel::jumpToCardSource,
            onAutoTidyLayout = viewModel::autoTidyLayout,
            onToggleNotes = viewModel::toggleNotes,
            onToggleBacklinks = viewModel::toggleBacklinks,
            onSelectTagFilter = viewModel::selectTagFilter,
            onStepMoveUp = viewModel::moveNodeStepUp,
            onStepMoveDown = viewModel::moveNodeStepDown,
            onIndentNode = viewModel::indentNode,
            onOutdentNode = viewModel::outdentNode,
            onDetachNode = viewModel::detachNode,
            onStartReparent = viewModel::startReparentPicking,
            onSelectReparentTarget = viewModel::selectReparentCandidate,
            onCommitReparentAsRoot = viewModel::commitReparentAsRoot,
            onCommitReparentOntoTarget = viewModel::commitReparentOntoTarget,
            onCancelReparent = viewModel::cancelReparentPicking,
            onGroupSelected = { viewModel.groupSelectedNodes() },
            onBatchDetachSelected = viewModel::batchDetachSelectedNodes,
            onClearMultiSelect = viewModel::clearMultiSelect,
            resolveAssetFile = viewModel::resolveAssetFile,
            liveRegionPreviews = state.liveRegionPreviews,
            textureCache = viewModel.textureCache,
            textureVersionByHash = state.textureVersionByHash
        )
    }

    BoxWithConstraints(modifier = Modifier.fillMaxSize().background(GlossColors.SurfaceCanvas)) {
        val isLargeScreenDesktop = WorkspaceLayoutRules.isLargeScreenDesktopLayout(maxWidth.value)

        if (isLargeScreenDesktop) {
            val openDocs = remember(state.openDocIds, state.snapshot.documents) {
                state.openDocIds.mapNotNull { state.snapshot.documents[it] }
            }
            Scaffold(
                containerColor = GlossColors.SurfaceCanvas,
                snackbarHost = { SnackbarHost(hostState = snackbarHostState) },
                topBar = {
                    WorkspaceTopBar(
                        openDocs = openDocs,
                        activeDocId = state.activeDocId,
                        layoutMode = state.layoutMode,
                        inspectorOpen = state.inspectorOpen,
                        canUndo = state.canUndo,
                        canRedo = state.canRedo,
                        onSelectDoc = viewModel::openDocument,
                        onCloseDocTab = viewModel::closeDocumentTab,
                        onImportClick = launchImportDocument,
                        onSelectLayoutMode = viewModel::setLayoutMode,
                        onUndo = viewModel::undo,
                        onRedo = viewModel::redo,
                        onOpenSearch = { viewModel.toggleSearchDialog(true) },
                        onToggleInspector = viewModel::toggleInspector,
                        onOpenHelp = { viewModel.toggleHelpDialog(true) }
                    )
                }
            ) { padding ->
                Row(modifier = Modifier.fillMaxSize().padding(padding)) {
                    DesktopSplitWorkspace(
                        layoutMode = state.layoutMode,
                        splitRatio = state.splitRatio,
                        onSplitRatioChange = viewModel::updateSplitRatio,
                        onSplitRatioReset = viewModel::resetSplitRatio,
                        readerPane = { suspendPdfRerender ->
                            ReaderTabView(
                                state = state,
                                viewModel = viewModel,
                                onImportDocument = launchImportDocument,
                                suspendPdfRerender = suspendPdfRerender
                            )
                        },
                        mindMapPane = { renderMindMap(false) },
                        modifier = Modifier.weight(1f).fillMaxHeight()
                    )

                    if (state.inspectorOpen) {
                        WorkspaceInspectorPanel(
                            state = state,
                            onSelectTab = viewModel::setInspectorTab,
                            onOpenDocument = viewModel::openDocument,
                            onImportDocument = launchImportDocument,
                            onRequestDeleteDocument = { pendingDeleteDocId = it },
                            onSelectCard = { cardId ->
                                val node = state.snapshot.mindMapNodes.values.firstOrNull { it.cardId == cardId }
                                if (node != null) {
                                    viewModel.selectNode(node.id, openSheet = false)
                                } else {
                                    viewModel.openCardSheet(cardId)
                                    viewModel.dismissCardSheet()
                                }
                            },
                            onSelectTagFilter = viewModel::selectTagFilter,
                            onUpdateCard = viewModel::updateCard,
                            onJumpToSource = viewModel::jumpToCardSource,
                            onAddLink = viewModel::createLink,
                            onDeleteCardPermanent = viewModel::deleteCardPermanently,
                            resolveAssetFile = viewModel::resolveAssetFile,
                            countCardsForDoc = viewModel::countCardsForDocument
                        )
                    }
                }
            }
        } else {
            // Phone (< 720dp) Single-Pane Switcher + Bottom Sheet sharing the same GlossViewModel
            Scaffold(
                containerColor = GlossColors.SurfaceCanvas,
                snackbarHost = { SnackbarHost(hostState = snackbarHostState) },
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
                        GlossTab.Reader -> ReaderTabView(
                            state = state,
                            viewModel = viewModel,
                            onImportDocument = launchImportDocument,
                            suspendPdfRerender = false
                        )
                        GlossTab.MindMap -> renderMindMap(true)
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
    }

    if (state.showSearchDialog) {
        var query by remember { mutableStateOf("") }
        val matchingCards = remember(query, state.snapshot.cards) {
            val q = query.trim().lowercase()
            state.snapshot.cards.values.filter { c ->
                q.isEmpty() ||
                    c.displayLabel().lowercase().contains(q) ||
                    c.excerptText.lowercase().contains(q) ||
                    c.noteMarkdown.lowercase().contains(q) ||
                    c.tags.any { it.lowercase().contains(q) }
            }.take(12)
        }
        AlertDialog(
            onDismissRequest = { viewModel.toggleSearchDialog(false) },
            containerColor = GlossColors.SurfaceElevated,
            title = { Text("全局检索", color = GlossColors.TextPrimary) },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    OutlinedTextField(
                        value = query,
                        onValueChange = { query = it },
                        placeholder = { Text("搜索卡片标题、批注或 #标签…") },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth()
                    )
                    LazyColumn(
                        modifier = Modifier.heightIn(max = 260.dp),
                        verticalArrangement = Arrangement.spacedBy(6.dp)
                    ) {
                        items(matchingCards, key = { it.id }) { card ->
                            Surface(
                                color = GlossColors.SurfaceSecondary,
                                shape = RoundedCornerShape(8.dp),
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clickable {
                                        viewModel.toggleSearchDialog(false)
                                        val node = state.snapshot.mindMapNodes.values.firstOrNull { it.cardId == card.id }
                                        if (node != null) viewModel.selectNode(node.id, openSheet = false)
                                        else viewModel.openCardSheet(card.id)
                                    }
                            ) {
                                Text(
                                    text = "${card.displayLabel()} · ${card.excerptText.ifBlank { card.noteMarkdown }.take(40)}",
                                    color = GlossColors.TextPrimary,
                                    fontSize = 12.sp,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                    modifier = Modifier.padding(10.dp)
                                )
                            }
                        }
                    }
                }
            },
            confirmButton = {
                TextButton(onClick = { viewModel.toggleSearchDialog(false) }) { Text("关闭") }
            }
        )
    }

    if (state.showHelpDialog) {
        AlertDialog(
            onDismissRequest = { viewModel.toggleHelpDialog(false) },
            containerColor = GlossColors.SurfaceElevated,
            title = { Text("触控手势与快捷键", color = GlossColors.TextPrimary) },
            text = {
                Text(
                    text = "• 单指拖拽平移脑图，轻扫触发惯性滑行\n" +
                        "• 双指以中点为锚点捏合缩放（15%–400%）\n" +
                        "• 点击卡片底部「重挂」进入跨分支点选重挂模式\n" +
                        "• 长按多选节点，支持批量成组 / 批量重挂 / 批量脱离\n" +
                        "• 双击中间分栏线复位 50%/50%\n" +
                        "• 外接键盘：Alt+↑/↓ 同级排序 · Tab 降级 · Shift+Tab 升级 · Esc 取消",
                    color = GlossColors.TextSecondary,
                    fontSize = 13.sp,
                    lineHeight = 20.sp
                )
            },
            confirmButton = {
                TextButton(onClick = { viewModel.toggleHelpDialog(false) }) { Text("知道了") }
            }
        )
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
                        "《${pendingDoc.title}》关联了 $cardCount 张知识卡片。是否保留这些卡片？"
                    } else {
                        "确定要删除《${pendingDoc.title}》吗？"
                    },
                    color = GlossColors.TextSecondary,
                    fontSize = 13.sp
                )
            },
            confirmButton = {
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    if (cardCount > 0) {
                        Button(onClick = {
                            viewModel.deleteDocument(pendingDoc.id, keepCards = true)
                            pendingDeleteDocId = null
                        }) { Text("删除文档，保留卡片") }
                    }
                    OutlinedButton(onClick = {
                        viewModel.deleteDocument(pendingDoc.id, keepCards = false)
                        pendingDeleteDocId = null
                    }) {
                        Text(
                            if (cardCount > 0) "同时删除 $cardCount 张卡片" else "确认删除",
                            color = GlossColors.Danger
                        )
                    }
                }
            },
            dismissButton = {
                TextButton(onClick = { pendingDeleteDocId = null }) { Text("取消") }
            }
        )
    }
}

@Composable
private fun ReaderTabView(
    state: GlossUiState,
    viewModel: GlossViewModel,
    onImportDocument: () -> Unit,
    suspendPdfRerender: Boolean = false
) {
    val doc = state.activeDocument
    var cropMode by remember(doc?.id) { mutableStateOf(false) }
    var viewportWidthPx by remember { mutableIntStateOf(0) }
    var stableRenderWidthPx by remember { mutableIntStateOf(0) }
    val pageListState = rememberLazyListState()
    val coroutineScope = rememberCoroutineScope()

    LaunchedEffect(viewportWidthPx, suspendPdfRerender) {
        val resolved = ReaderViewportRules.resolveStableRenderWidthPx(
            currentStableWidthPx = stableRenderWidthPx,
            measuredWidthPx = viewportWidthPx,
            suspendPdfRerender = suspendPdfRerender
        )
        if (resolved != stableRenderWidthPx) {
            stableRenderWidthPx = resolved
        }
    }

    LaunchedEffect(doc?.id) {
        if (doc != null) {
            val targetIdx = state.currentPageIdx.coerceIn(0, maxOf(0, doc.pageCount - 1))
            pageListState.scrollToItem(targetIdx)
        }
    }

    LaunchedEffect(state.jumpRequestSeq, doc?.id) {
        if (doc != null && state.jumpRequestSeq > 0) {
            val targetIdx = state.currentPageIdx.coerceIn(0, maxOf(0, doc.pageCount - 1))
            pageListState.animateScrollToItem(targetIdx)
        }
    }

    LaunchedEffect(pageListState, doc?.id) {
        if (doc == null || doc.format != DocumentFormat.Pdf) return@LaunchedEffect
        snapshotFlow { pageListState.firstVisibleItemIndex }
            .distinctUntilChanged()
            .collect { visibleIdx ->
                viewModel.onVisiblePdfPageChanged(doc.id, visibleIdx)
            }
    }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .padding(horizontal = 12.dp, vertical = 10.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp)
    ) {
        if (!state.documentDiagnostic.isNullOrBlank()) {
            Surface(
                color = Color(0xFF3A1B1E),
                shape = RoundedCornerShape(10.dp),
                border = BorderStroke(1.dp, GlossColors.Danger),
                modifier = Modifier.fillMaxWidth()
            ) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 12.dp, vertical = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    Text(
                        text = state.documentDiagnostic,
                        color = Color(0xFFFEE2E2),
                        fontSize = 12.sp,
                        lineHeight = 17.sp,
                        modifier = Modifier.weight(1f)
                    )
                    TextButton(
                        onClick = viewModel::dismissDocumentDiagnostic,
                        modifier = Modifier.heightIn(min = 48.dp)
                    ) {
                        Text("关闭", color = Color(0xFFFCA5A5), fontSize = 12.sp)
                    }
                }
            }
        }

        if (doc == null) {
            Box(modifier = Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                Column(
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.spacedBy(12.dp)
                ) {
                    Text(
                        "请从文档库选择或导入 PDF / Markdown / TXT / 图片 / EPUB 文档。",
                        color = GlossColors.TextSecondary
                    )
                    Button(
                        onClick = onImportDocument,
                        modifier = Modifier.heightIn(min = 48.dp)
                    ) {
                        Text("导入 PDF 文档")
                    }
                }
            }
        } else {
            val totalPages = maxOf(1, doc.pageCount)

            // Compact pure-region capture & page navigation toolbar (touch targets >= 48dp)
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically
            ) {
                FilterChip(
                    selected = cropMode,
                    onClick = { cropMode = !cropMode },
                    leadingIcon = { Icon(Icons.Default.Crop, contentDescription = null, modifier = Modifier.size(18.dp)) },
                    label = { Text(if (cropMode) "拖拽框选中" else "框选截图", fontSize = 12.sp) },
                    modifier = Modifier.heightIn(min = 48.dp)
                )

                if (doc.format == DocumentFormat.Pdf && totalPages > 1) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        IconButton(
                            onClick = {
                                val prev = (state.currentPageIdx - 1).coerceAtLeast(0)
                                viewModel.setCurrentPage(prev)
                                coroutineScope.launch { pageListState.animateScrollToItem(prev) }
                            },
                            enabled = state.currentPageIdx > 0
                        ) {
                            Icon(
                                Icons.AutoMirrored.Filled.ArrowBack,
                                contentDescription = "上一页",
                                tint = GlossColors.TextPrimary,
                                modifier = Modifier.size(18.dp)
                            )
                        }
                        Text(
                            text = "${state.currentPageIdx + 1} / $totalPages",
                            color = GlossColors.TextPrimary,
                            fontSize = 12.sp,
                            fontWeight = FontWeight.Medium
                        )
                        IconButton(
                            onClick = {
                                val next = (state.currentPageIdx + 1).coerceAtMost(totalPages - 1)
                                viewModel.setCurrentPage(next)
                                coroutineScope.launch { pageListState.animateScrollToItem(next) }
                            },
                            enabled = state.currentPageIdx < totalPages - 1
                        ) {
                            Icon(
                                Icons.AutoMirrored.Filled.ArrowForward,
                                contentDescription = "下一页",
                                tint = GlossColors.TextPrimary,
                                modifier = Modifier.size(18.dp)
                            )
                        }
                    }
                }

                LazyRow(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                    items(AnnotationColor.entries) { color ->
                        FilterChip(
                            selected = state.activeRegionColor == color,
                            onClick = { viewModel.selectRegionColor(color) },
                            label = { Text(color.displayNameZh.take(1), fontSize = 12.sp) },
                            modifier = Modifier.heightIn(min = 48.dp)
                        )
                    }
                }
            }

            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .weight(1f)
                    .onSizeChanged { size ->
                        if (size.width > 0) {
                            viewportWidthPx = size.width
                            val resolved = ReaderViewportRules.resolveStableRenderWidthPx(
                                currentStableWidthPx = stableRenderWidthPx,
                                measuredWidthPx = size.width,
                                suspendPdfRerender = suspendPdfRerender
                            )
                            if (resolved != stableRenderWidthPx) {
                                stableRenderWidthPx = resolved
                            }
                        }
                    }
            ) {
                when (doc.format) {
                    DocumentFormat.Pdf -> {
                        LazyColumn(
                            state = pageListState,
                            userScrollEnabled = !cropMode,
                            verticalArrangement = Arrangement.spacedBy(12.dp),
                            contentPadding = PaddingValues(bottom = 24.dp),
                            modifier = Modifier.fillMaxSize()
                        ) {
                            items(
                                count = totalPages,
                                key = { pageIdx -> "${doc.id}:$pageIdx" }
                            ) { pageIdx ->
                                ReaderPdfPageCard(
                                    doc = doc,
                                    pageIdx = pageIdx,
                                    totalPages = totalPages,
                                    renderWidthPx = stableRenderWidthPx,
                                    cropMode = cropMode,
                                    state = state,
                                    viewModel = viewModel,
                                    onImportDocument = onImportDocument,
                                    onFinishCrop = { normRect ->
                                        viewModel.createRegionExcerptFromReader(
                                            normRect = normRect,
                                            pageIdx = pageIdx,
                                            color = state.activeRegionColor
                                        )
                                        cropMode = false
                                    }
                                )
                            }
                        }
                    }

                    DocumentFormat.Image -> {
                        ReaderPdfPageCard(
                            doc = doc,
                            pageIdx = 0,
                            totalPages = 1,
                            renderWidthPx = stableRenderWidthPx,
                            cropMode = cropMode,
                            state = state,
                            viewModel = viewModel,
                            onImportDocument = onImportDocument,
                            onFinishCrop = { normRect ->
                                viewModel.createRegionExcerptFromReader(
                                    normRect = normRect,
                                    pageIdx = 0,
                                    color = state.activeRegionColor
                                )
                                cropMode = false
                            },
                            modifier = Modifier.fillMaxSize()
                        )
                    }

                    DocumentFormat.Markdown,
                    DocumentFormat.PlainText,
                    DocumentFormat.Epub -> {
                        ReaderTextDocumentCard(
                            doc = doc,
                            cropMode = cropMode,
                            state = state,
                            viewModel = viewModel,
                            onFinishCrop = { normRect ->
                                viewModel.createRegionExcerptFromReader(
                                    normRect = normRect,
                                    pageIdx = 0,
                                    color = state.activeRegionColor
                                )
                                cropMode = false
                            }
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun ReaderPdfPageCard(
    doc: Document,
    pageIdx: Int,
    totalPages: Int,
    renderWidthPx: Int,
    cropMode: Boolean,
    state: GlossUiState,
    viewModel: GlossViewModel,
    onImportDocument: () -> Unit,
    onFinishCrop: (NormRect) -> Unit,
    modifier: Modifier = Modifier
) {
    var pageSize by remember(doc.id, pageIdx) { mutableStateOf(IntSize.Zero) }
    var dragStart by remember(doc.id, pageIdx, cropMode) { mutableStateOf<Offset?>(null) }
    var dragCurrent by remember(doc.id, pageIdx, cropMode) { mutableStateOf<Offset?>(null) }
    var retryNonce by remember(doc.id, pageIdx) { mutableIntStateOf(0) }

    val pageRenderState by produceState<DocumentPageRenderState?>(
        null,
        doc.id,
        doc.filePath,
        pageIdx,
        renderWidthPx,
        retryNonce
    ) {
        if (renderWidthPx <= 0) {
            value = null
            return@produceState
        }
        value = null
        if (doc.format == DocumentFormat.Pdf) {
            // Stage 1: Instant 0.4x preview (or direct FullHd hit if already cached)
            val preview = viewModel.renderDocumentPage(
                doc = doc,
                pageIdx = pageIdx,
                targetWidthPx = renderWidthPx,
                stage = PdfRenderStage.Preview04x
            )
            value = preview
            // Stage 2: Settle 80ms so fast-flung off-screen pages cancel before HD work begins
            if (preview is DocumentPageRenderState.Ready && preview.stage == PdfRenderStage.Preview04x) {
                delay(PdfSlidingWindowPolicy.HD_SETTLE_DELAY_MS)
                val hd = viewModel.renderDocumentPage(
                    doc = doc,
                    pageIdx = pageIdx,
                    targetWidthPx = renderWidthPx,
                    stage = PdfRenderStage.FullHd
                )
                if (hd is DocumentPageRenderState.Ready) {
                    value = hd
                }
            }
        } else {
            value = viewModel.renderDocumentPage(
                doc = doc,
                pageIdx = pageIdx,
                targetWidthPx = renderWidthPx,
                stage = PdfRenderStage.FullHd
            )
        }
    }
    val readyState = pageRenderState as? DocumentPageRenderState.Ready
    val errorState = pageRenderState as? DocumentPageRenderState.Error
    val isLoading = pageRenderState == null
    val latestRawBitmap by rememberUpdatedState(readyState?.rawBitmap)

    DisposableEffect(doc.id, pageIdx) {
        onDispose {
            viewModel.recycleDetachedPageBitmap(latestRawBitmap)
        }
    }

    val editableBoxes = remember(state.snapshot.anchors, state.snapshot.cards, doc.id, pageIdx) {
        state.snapshot.anchors.values
            .filter { it.docId == doc.id && it.pageIdx == pageIdx }
            .mapNotNull { anchor ->
                val region = anchor.payload as? AnchorPayload.Region ?: return@mapNotNull null
                val boundCard = state.snapshot.cards.values.firstOrNull { anchor.id in it.allAnchorIds() }
                    ?: return@mapNotNull null
                EditableRegionBox(
                    anchorId = anchor.id,
                    cardId = boundCard.id,
                    normRect = region.normRect,
                    color = region.color ?: boundCard.color ?: AnnotationColor.Blue
                )
            }
    }

    Surface(
        color = GlossColors.PaperBg,
        shape = RoundedCornerShape(10.dp),
        shadowElevation = 2.dp,
        modifier = modifier.fillMaxWidth()
    ) {
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .onSizeChanged { pageSize = it }
                .pointerInput(cropMode, pageSize, doc.id, pageIdx) {
                    if (!cropMode) return@pointerInput
                    detectDragGestures(
                        onDragStart = { offset ->
                            dragStart = offset
                            dragCurrent = offset
                        },
                        onDrag = { change, _ ->
                            change.consume()
                            dragCurrent = change.position
                        },
                        onDragCancel = {
                            dragStart = null
                            dragCurrent = null
                        },
                        onDragEnd = {
                            val s = dragStart
                            val e = dragCurrent
                            dragStart = null
                            dragCurrent = null
                            if (s != null && e != null && pageSize.width > 0 && pageSize.height > 0) {
                                val minX = (minOf(s.x, e.x) / pageSize.width).coerceIn(0f, 1f)
                                val minY = (minOf(s.y, e.y) / pageSize.height).coerceIn(0f, 1f)
                                val maxX = (maxOf(s.x, e.x) / pageSize.width).coerceIn(0f, 1f)
                                val maxY = (maxOf(s.y, e.y) / pageSize.height).coerceIn(0f, 1f)
                                val w = maxX - minX
                                val h = maxY - minY
                                if (w >= 0.04f && h >= 0.03f) {
                                    onFinishCrop(NormRect(minX, minY, w, h))
                                }
                            }
                        }
                    )
                }
        ) {
            if (readyState != null) {
                val pageBitmap = readyState.bitmap
                val bitmapAspect = (pageBitmap.width.toFloat() / pageBitmap.height.coerceAtLeast(1).toFloat())
                    .coerceIn(0.25f, 4.0f)
                Image(
                    bitmap = pageBitmap,
                    contentDescription = "${doc.title} 第 ${pageIdx + 1} 页",
                    contentScale = ContentScale.FillWidth,
                    modifier = Modifier
                        .fillMaxWidth()
                        .aspectRatio(bitmapAspect)
                )
            } else if (isLoading) {
                Box(
                    contentAlignment = Alignment.Center,
                    modifier = Modifier
                        .fillMaxWidth()
                        .aspectRatio(0.707f)
                        .background(GlossColors.PaperBg)
                ) {
                    Column(
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(8.dp)
                    ) {
                        CircularProgressIndicator(
                            color = GlossColors.Accent,
                            strokeWidth = 2.5.dp,
                            modifier = Modifier.size(28.dp)
                        )
                        Text(
                            text = if (renderWidthPx <= 0) {
                                "正在测量文档视口…"
                            } else {
                                "正在渲染第 ${pageIdx + 1} / $totalPages 页…"
                            },
                            color = Color(0xFF6B7280),
                            fontSize = 12.sp
                        )
                    }
                }
            } else {
                // Fallback paper view for built-in demo doc or explicit error diagnostics
                val pageAnchors = remember(state.snapshot.anchors, doc.id, pageIdx) {
                    state.snapshot.anchors.values
                        .filter { it.docId == doc.id && it.pageIdx == pageIdx }
                        .sortedBy { it.createdAtMs }
                }
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .defaultMinSize(minHeight = 360.dp)
                        .padding(18.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp)
                ) {
                    Text(
                        text = doc.title,
                        color = Color(0xFF111827),
                        fontSize = 17.sp,
                        fontWeight = FontWeight.Bold
                    )
                    Text(
                        text = "${doc.format.badgeLabel} · 第 ${pageIdx + 1} / $totalPages 页",
                        color = Color(0xFF6B7280),
                        fontSize = 12.sp
                    )
                    HorizontalDivider()
                    if (doc.id.startsWith("doc-demo-")) {
                        Text(
                            text = "示例文档页：点击右上角或文档库「导入文档」可加载本机真实 PDF 并实时渲染每一页。",
                            color = Color(0xFF4B5563),
                            fontSize = 13.sp,
                            lineHeight = 19.sp
                        )
                    } else {
                        val fileDiag = remember(doc.filePath) {
                            DocumentImportHelper.formatFileDiagnostic(doc.filePath)
                        }
                        Text(
                            text = errorState?.reason ?: "无法渲染该 PDF 页面，请重新导入该文档。",
                            color = Color(0xFFB91C1C),
                            fontSize = 13.sp,
                            lineHeight = 19.sp
                        )
                        Text(
                            text = "诊断信息：$fileDiag · 页数=${doc.pageCount}",
                            color = Color(0xFF6B7280),
                            fontSize = 11.sp,
                            lineHeight = 16.sp
                        )
                        Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                            OutlinedButton(
                                onClick = { retryNonce++ },
                                modifier = Modifier.heightIn(min = 48.dp)
                            ) {
                                Text("重试渲染第 ${pageIdx + 1} 页")
                            }
                            Button(
                                onClick = onImportDocument,
                                modifier = Modifier.heightIn(min = 48.dp)
                            ) {
                                Text("重新导入 PDF")
                            }
                        }
                    }
                    pageAnchors.forEach { anchor ->
                        val card = state.snapshot.cards.values.firstOrNull { anchor.id in it.allAnchorIds() }
                        val isFocused = anchor.id == state.focusedAnchorId
                        Surface(
                            color = GlossColors.annotationFill(card?.color ?: AnnotationColor.Blue),
                            shape = RoundedCornerShape(8.dp),
                            border = BorderStroke(
                                width = if (isFocused) 2.dp else 1.dp,
                                color = if (isFocused) GlossColors.Accent else GlossColors.annotationStroke(card?.color ?: AnnotationColor.Blue)
                            ),
                            modifier = Modifier
                                .fillMaxWidth()
                                .defaultMinSize(minHeight = 48.dp)
                                .clickable { card?.let { viewModel.openCardSheet(it.id) } }
                        ) {
                            Column(modifier = Modifier.padding(12.dp)) {
                                Text(
                                    text = card?.displayLabel().orEmpty().ifBlank { "区域截图锚点" },
                                    color = Color(0xFF111827),
                                    fontWeight = FontWeight.SemiBold,
                                    fontSize = 14.sp
                                )
                                if (!card?.excerptText.isNullOrBlank()) {
                                    Text(
                                        text = card!!.excerptText,
                                        color = Color(0xFF374151),
                                        fontSize = 13.sp
                                    )
                                }
                            }
                        }
                    }
                }
            }

            // Existing region boxes overlay aligned directly to this PDF page
            if (editableBoxes.isNotEmpty()) {
                RegionBoxOverlay(
                    boxes = editableBoxes,
                    selectedAnchorId = state.selectedRegionAnchorId,
                    enabled = !cropMode,
                    onSelectBox = viewModel::selectRegionBox,
                    onLiveAdjust = viewModel::onLiveRegionBoxAdjust,
                    onCommitAdjust = viewModel::commitRegionBoxAdjustment,
                    modifier = Modifier.matchParentSize()
                )
            }

            // Active drag selection rectangle for creating a new region card on this page
            val s = dragStart
            val e = dragCurrent
            if (cropMode && s != null && e != null) {
                Canvas(modifier = Modifier.matchParentSize()) {
                    val left = minOf(s.x, e.x)
                    val top = minOf(s.y, e.y)
                    val rectSize = Size(kotlin.math.abs(e.x - s.x), kotlin.math.abs(e.y - s.y))
                    drawRect(
                        color = GlossColors.Accent.copy(alpha = 0.22f),
                        topLeft = Offset(left, top),
                        size = rectSize
                    )
                    drawRect(
                        color = GlossColors.Accent,
                        topLeft = Offset(left, top),
                        size = rectSize,
                        style = Stroke(width = 3f)
                    )
                }
            }

            // Subtle page index badge
            Surface(
                color = Color(0xAA16171A),
                shape = RoundedCornerShape(6.dp),
                modifier = Modifier
                    .align(Alignment.BottomEnd)
                    .padding(8.dp)
            ) {
                Text(
                    text = "P${pageIdx + 1}",
                    color = Color.White,
                    fontSize = 10.sp,
                    modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp)
                )
            }
        }
    }
}

@Composable
private fun ReaderTextDocumentCard(
    doc: Document,
    cropMode: Boolean,
    state: GlossUiState,
    viewModel: GlossViewModel,
    onFinishCrop: (NormRect) -> Unit
) {
    var pageSize by remember(doc.id) { mutableStateOf(IntSize.Zero) }
    var dragStart by remember(doc.id, cropMode) { mutableStateOf<Offset?>(null) }
    var dragCurrent by remember(doc.id, cropMode) { mutableStateOf<Offset?>(null) }

    val textState by produceState<Pair<Boolean, String?>>(
        initialValue = true to null,
        key1 = doc.id,
        key2 = doc.filePath
    ) {
        value = false to viewModel.loadDocumentText(doc)
    }
    val (isLoading, rawText) = textState

    Surface(
        color = GlossColors.PaperBg,
        shape = RoundedCornerShape(10.dp),
        modifier = Modifier
            .fillMaxSize()
            .onSizeChanged { pageSize = it }
            .pointerInput(cropMode, pageSize, doc.id) {
                if (!cropMode) return@pointerInput
                detectDragGestures(
                    onDragStart = { offset ->
                        dragStart = offset
                        dragCurrent = offset
                    },
                    onDrag = { change, _ ->
                        change.consume()
                        dragCurrent = change.position
                    },
                    onDragCancel = {
                        dragStart = null
                        dragCurrent = null
                    },
                    onDragEnd = {
                        val s = dragStart
                        val e = dragCurrent
                        dragStart = null
                        dragCurrent = null
                        if (s != null && e != null && pageSize.width > 0 && pageSize.height > 0) {
                            val minX = (minOf(s.x, e.x) / pageSize.width).coerceIn(0f, 1f)
                            val minY = (minOf(s.y, e.y) / pageSize.height).coerceIn(0f, 1f)
                            val maxX = (maxOf(s.x, e.x) / pageSize.width).coerceIn(0f, 1f)
                            val maxY = (maxOf(s.y, e.y) / pageSize.height).coerceIn(0f, 1f)
                            val w = maxX - minX
                            val h = maxY - minY
                            if (w >= 0.04f && h >= 0.03f) {
                                onFinishCrop(NormRect(minX, minY, w, h))
                            }
                        }
                    }
                )
            }
    ) {
        Box(modifier = Modifier.fillMaxSize()) {
            Column(
                modifier = Modifier
                    .fillMaxSize()
                    .verticalScroll(rememberScrollState(), enabled = !cropMode)
                    .padding(18.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp)
            ) {
                Text(
                    text = doc.title,
                    color = Color(0xFF111827),
                    fontSize = 18.sp,
                    fontWeight = FontWeight.Bold
                )
                HorizontalDivider()
                when {
                    isLoading -> Text("正在读取文档内容…", color = Color(0xFF6B7280), fontSize = 13.sp)
                    !rawText.isNullOrBlank() -> Text(
                        text = rawText,
                        color = Color(0xFF1F2937),
                        fontSize = 14.sp,
                        lineHeight = 22.sp
                    )
                    else -> Text(
                        text = "未读取到可显示的文本内容。",
                        color = Color(0xFF6B7280),
                        fontSize = 13.sp
                    )
                }
            }

            val s = dragStart
            val e = dragCurrent
            if (cropMode && s != null && e != null) {
                Canvas(modifier = Modifier.matchParentSize()) {
                    val left = minOf(s.x, e.x)
                    val top = minOf(s.y, e.y)
                    val rectSize = Size(kotlin.math.abs(e.x - s.x), kotlin.math.abs(e.y - s.y))
                    drawRect(
                        color = GlossColors.Accent.copy(alpha = 0.22f),
                        topLeft = Offset(left, top),
                        size = rectSize
                    )
                    drawRect(
                        color = GlossColors.Accent,
                        topLeft = Offset(left, top),
                        size = rectSize,
                        style = Stroke(width = 3f)
                    )
                }
            }
        }
    }
}

@Composable
private fun CardsTabView(state: GlossUiState, viewModel: GlossViewModel) {
    val allTags = remember(state.snapshot.cards) {
        state.snapshot.cards.values.flatMap { it.tags }.distinct().sorted()
    }
    val cards = remember(state.snapshot.cards, state.selectedTagFilter) {
        val filter = state.selectedTagFilter
        state.snapshot.cards.values
            .filter { filter == null || filter in it.tags }
            .sortedByDescending { it.seqNo }
    }
    Column(modifier = Modifier.fillMaxSize()) {
        if (allTags.isNotEmpty()) {
            LazyRow(
                contentPadding = PaddingValues(horizontal = 16.dp, vertical = 10.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                item {
                    FilterChip(
                        selected = state.selectedTagFilter == null,
                        onClick = { viewModel.selectTagFilter(null) },
                        label = { Text("全部标签") },
                        modifier = Modifier.heightIn(min = 48.dp)
                    )
                }
                items(allTags) { tag ->
                    FilterChip(
                        selected = state.selectedTagFilter == tag,
                        onClick = { viewModel.selectTagFilter(if (state.selectedTagFilter == tag) null else tag) },
                        label = { Text("#$tag") },
                        modifier = Modifier.heightIn(min = 48.dp)
                    )
                }
            }
        }
        LazyColumn(
            contentPadding = PaddingValues(horizontal = 16.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp)
        ) {
            items(cards, key = { it.id }) { card ->
                val hasSource = state.snapshot.resolvableSourceAnchor(card) != null
                Surface(
                    color = GlossColors.SurfaceElevated,
                    shape = RoundedCornerShape(12.dp),
                    modifier = Modifier
                        .fillMaxWidth()
                        .defaultMinSize(minHeight = 48.dp)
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
                                text = if (hasSource) (card.color?.displayNameZh ?: "默认") else "无原文回溯",
                                color = GlossColors.TextSecondary,
                                fontSize = 12.sp
                            )
                        }
                        if (card.excerptText.isNotBlank()) {
                            Text(
                                text = card.excerptText,
                                color = GlossColors.TextSecondary,
                                fontSize = 13.sp,
                                maxLines = 3,
                                overflow = TextOverflow.Ellipsis
                            )
                        }
                        if (card.tags.isNotEmpty()) {
                            Text(
                                text = card.tags.joinToString("  ") { "#$it" },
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
                    openDocLauncher.launch(IMPORT_DOCUMENT_MIME_TYPES)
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
