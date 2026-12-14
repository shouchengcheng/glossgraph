package com.glossgraph.android

import android.app.Application
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.net.Uri
import android.os.SystemClock
import android.provider.OpenableColumns
import android.util.Log
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import com.glossgraph.android.core.*
import com.glossgraph.android.data.GlossGraphDatabase
import com.glossgraph.android.data.RegionAssetStore
import com.glossgraph.android.data.RegionPersistRequest
import com.glossgraph.android.data.VaultPaths
import com.glossgraph.android.data.WorkspaceRepository
import com.glossgraph.android.doc.AndroidPdfRendererPool
import com.glossgraph.android.doc.DocumentImportHelper
import com.glossgraph.android.doc.LocalFileCopyResult
import com.glossgraph.android.doc.PdfRenderResult
import com.glossgraph.android.doc.PdfRenderStage
import com.glossgraph.android.doc.PdfSlidingWindowPolicy
import com.glossgraph.android.graph.*
import com.glossgraph.android.ui.mindmap.RegionBitmapTextureCache
import com.glossgraph.android.ui.mindmap.RegionTextureDecodePolicy
import com.glossgraph.android.ui.workspace.InspectorTab
import com.glossgraph.android.ui.workspace.WorkspaceLayoutMode
import com.glossgraph.android.ui.workspace.WorkspaceLayoutRules
import java.io.File
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withContext

enum class GlossTab { Reader, MindMap, Cards, Library }

/**
 * Ephemeral live preview state emitted at 30-60FPS while a user drags or resizes a region box.
 * Zero disk I/O and zero PNG encoding occur while this preview is active.
 */
data class LiveRegionPreview(
    val cardId: String,
    val anchorId: String,
    val docId: String,
    val pageIdx: Int,
    val normRect: NormRect,
    val sourcePageImage: ImageBitmap? = null,
    val rev: Long = 0L
)

enum class ReparentPlacement {
    AsChild,
    InsertBefore,
    InsertAfter
}

/**
 * Tap-to-Reparent state machine replacing error-prone drag-to-reparent on touch devices.
 * `forbiddenNodeIds` contains `sourceNodeIds` plus all of their descendants so the UI
 * dims them to ~25% alpha and blocks clicks upfront to prevent cycles.
 */
data class ReparentPickState(
    val sourceNodeIds: Set<String>,
    val forbiddenNodeIds: Set<String>,
    val candidateTargetNodeId: String? = null
)

data class UndoSnackbarEvent(
    val seq: Long,
    val message: String,
    val undoable: Boolean = true
)

sealed interface DocumentPageRenderState {
    data class Ready(
        val bitmap: ImageBitmap,
        val widthPx: Int,
        val heightPx: Int,
        val durationMs: Long,
        val stage: PdfRenderStage = PdfRenderStage.FullHd,
        val rawBitmap: Bitmap? = null
    ) : DocumentPageRenderState

    data class Error(val reason: String) : DocumentPageRenderState
}

data class GlossUiState(
    val snapshot: WorkspaceSnapshot = WorkspaceSnapshot(),
    val activeTab: GlossTab = GlossTab.Reader,
    val layoutMode: WorkspaceLayoutMode = WorkspaceLayoutMode.Split,
    val splitRatio: Float = WorkspaceLayoutRules.DEFAULT_SPLIT_RATIO,
    val openDocIds: List<String> = emptyList(),
    val activeDocId: String? = null,
    val currentPageIdx: Int = 0,
    val focusedAnchorId: String? = null,
    val selectedRegionAnchorId: String? = null,
    val jumpRequestSeq: Int = 0,
    val selectedNodeId: String? = null,
    val multiSelectedNodeIds: Set<String> = emptySet(),
    val reparentState: ReparentPickState? = null,
    val highlightedNodeId: String? = null,
    val undoSnackbar: UndoSnackbarEvent? = null,
    val selectedCardId: String? = null,
    val showCardSheet: Boolean = false,
    val inspectorOpen: Boolean = true,
    val inspectorTab: InspectorTab = InspectorTab.Detail,
    val showSearchDialog: Boolean = false,
    val showHelpDialog: Boolean = false,
    val showBacklinks: Boolean = true,
    val showNotes: Boolean = true,
    val selectedTagFilter: String? = null,
    val activeRegionColor: AnnotationColor = AnnotationColor.Blue,
    val liveRegionPreviews: Map<String, LiveRegionPreview> = emptyMap(),
    val textureVersionByHash: Map<String, Long> = emptyMap(),
    val errorMessage: String? = null,
    val errorSeq: Long = 0L,
    val documentDiagnostic: String? = null,
    val canUndo: Boolean = false,
    val canRedo: Boolean = false
) {
    val activeDocument: Document? get() = activeDocId?.let { snapshot.documents[it] }
    val linkIndex: LinkIndex get() = LinkIndex(snapshot.cardLinks.values)
    val isMultiSelectMode: Boolean get() = multiSelectedNodeIds.isNotEmpty()
}

class GlossViewModel(application: Application) : AndroidViewModel(application) {
    val vaultPaths: VaultPaths = GlossGraphDatabase.defaultVaultPaths(application)
    @Volatile
    private var openedDb: GlossGraphDatabase? = null
    private val repositoryDeferred = CompletableDeferred<WorkspaceRepository>()
    private val rendererPool = AndroidPdfRendererPool(application)
    private val assetStore = RegionAssetStore(vaultPaths)
    val textureCache = RegionBitmapTextureCache()

    private var engine = WorkspaceEngine()
    private var persistJob: Job? = null
    private val lastLiveEmitMsByCard = ConcurrentHashMap<String, Long>()
    private val pageImageCacheLock = Any()
    private var cachedPageImagesDocId: String? = null
    /**
     * Lightweight 3-page `ImageBitmap` wrapper window referencing the exact same `RGB_565`
     * `Bitmap` instances owned by `rendererPool`'s 20 MB LRU (zero duplicate pixel allocation).
     */
    private val uiPageImageWindow = LinkedHashMap<Int, ImageBitmap>(4, 0.75f, true)

    private val _uiState = MutableStateFlow(GlossUiState())
    val uiState: StateFlow<GlossUiState> = _uiState.asStateFlow()

    private suspend fun awaitRepository(): WorkspaceRepository = repositoryDeferred.await()

    init {
        viewModelScope.launch {
            val startNs = System.nanoTime()
            val loaded = withContext(Dispatchers.IO) {
                val database = GlossGraphDatabase.open(application, vaultPaths, ensureDirectories = true)
                openedDb = database
                val repo = WorkspaceRepository(database.dao())
                repositoryDeferred.complete(repo)
                repo.loadSnapshot()
            }
            val coldLoadMs = (System.nanoTime() - startNs) / 1_000_000L
            Log.i(
                PERF_TAG,
                "db_cold_load_ms=$coldLoadMs docs=${loaded.documents.size} cards=${loaded.cards.size} nodes=${loaded.mindMapNodes.size}"
            )
            engine = WorkspaceEngine(loaded)
            if (loaded.documents.isEmpty()) {
                seedInitialWorkspace()
            } else {
                val initialOpen = loaded.documents.keys.take(3).toList()
                publish(
                    openDocIds = initialOpen,
                    activeDocId = initialOpen.firstOrNull(),
                    selectedCardId = loaded.cards.keys.firstOrNull()
                )
            }
            // Background startup sweep: clean leftover `.tmp` and orphan `.png` in `.glossgraph/assets/`
            val referencedHashes = engine.snapshot.anchors.values
                .mapNotNull { (it.payload as? AnchorPayload.Region)?.imageBlobHash }
                .filter { it.isNotBlank() }
                .toSet()
            assetStore.enqueueStartupCleanup(referencedHashes)
        }
    }

    override fun onCleared() {
        super.onCleared()
        assetStore.shutdown()
        rendererPool.close()
        textureCache.evictAll()
        clearUiPageCache()
        runCatching { openedDb?.close() }
        openedDb = null
    }

    /**
     * Responds to Android `ComponentCallbacks2.onTrimMemory` / `onLowMemory` by dropping
     * page wrapper references, MindMap card textures, PDF page LRU, reuse pool, and native handles.
     */
    fun onTrimMemory(level: Int) {
        clearUiPageCache()
        textureCache.evictAll()
        viewModelScope.launch {
            rendererPool.trimMemory(level)
        }
        Log.i(
            PERF_TAG,
            "vm_trim_memory level=$level pdf_cache_bytes=${rendererPool.currentCacheBytes()} tex_cache_bytes=${textureCache.currentBytes()}"
        )
    }

    private fun seedInitialWorkspace() {
        val now = System.currentTimeMillis()
        val doc = Document(
            id = "doc-demo-1",
            title = "Spatial Knowledge Graphs & Active Reading",
            filePath = "/vault/spatial-knowledge-graphs.pdf",
            relativePath = "spatial-knowledge-graphs.pdf",
            format = DocumentFormat.Pdf,
            pageCount = 3,
            fingerprint = DocumentFingerprint(420_000L, "blake3-demo-seed-001"),
            createdAtMs = now
        )
        engine.registerDocument(doc)
        val (rootCard, rootNode) = engine.createRegionExcerpt(
            docId = doc.id,
            pageIdx = 0,
            normRect = NormRect(0.08f, 0.16f, 0.84f, 0.22f),
            imageBlobHash = "seed-region-normalized-coords",
            caption = "Normalized [0, 1] page coordinates keep source anchors invariant across desktop DPI and mobile screens.",
            color = AnnotationColor.Yellow,
            noteMarkdown = "**核心原则**：所有区域截图锚点归一化，跨设备零漂移。",
            mindMap = MindMapInsertSpec(parentId = null, x = 0f, y = 0f),
            nowMs = now
        )
        engine.updateCard(
            cardId = rootCard.id,
            customTitle = "归一化坐标锚点",
            noteMarkdown = rootCard.noteMarkdown,
            color = AnnotationColor.Yellow,
            tags = listOf("坐标系", "核心架构"),
            nowMs = now + 5
        )
        val sizesBeforeChild = estimateAllNodeSizes(engine.snapshot, _uiState.value.showNotes)
        val pos = suggestChildPositionWithSizes(
            engine.snapshot,
            rootNode?.id,
            nodeSizes = sizesBeforeChild
        )
        val (childCard, _) = engine.createRegionExcerpt(
            docId = doc.id,
            pageIdx = 1,
            normRect = NormRect(0.08f, 0.30f, 0.84f, 0.24f),
            imageBlobHash = "seed-region-backlink-graph",
            caption = "O(1) bidirectional adjacency indices make backlink exploration instantaneous during deep reading.",
            color = AnnotationColor.Blue,
            noteMarkdown = "- 支持正链与反链双向跳转\n- 防环校验保证森林结构合法",
            mindMap = MindMapInsertSpec(parentId = rootNode?.id, x = pos.first, y = pos.second),
            nowMs = now + 10
        )
        engine.updateCard(
            cardId = childCard.id,
            customTitle = "O(1) 双向链接索引",
            noteMarkdown = childCard.noteMarkdown,
            color = AnnotationColor.Blue,
            tags = listOf("双链", "脑图"),
            nowMs = now + 15
        )
        engine.createCardLink(rootCard.id, childCard.id, "架构支撑", now + 20)
        publish(
            openDocIds = listOf(doc.id),
            activeDocId = doc.id,
            selectedCardId = rootCard.id,
            selectedNodeId = rootNode?.id
        )
        scheduleDebouncedSave()
    }

    private fun estimateAllNodeSizes(
        snapshot: WorkspaceSnapshot,
        showNotes: Boolean
    ): Map<String, NodeSize> {
        return snapshot.mindMapNodes.values.associate { node ->
            val card = snapshot.cards[node.cardId]
            val primaryAnchor = card?.let { snapshot.resolvableSourceAnchor(it) }
            val regionRect = (primaryAnchor?.payload as? AnchorPayload.Region)?.normRect
            node.id to estimateNodeSizeForRegionCard(
                card = card,
                regionRect = regionRect,
                showNotes = showNotes
            )
        }
    }

    private fun publish(
        activeTab: GlossTab = _uiState.value.activeTab,
        layoutMode: WorkspaceLayoutMode = _uiState.value.layoutMode,
        splitRatio: Float = _uiState.value.splitRatio,
        openDocIds: List<String> = _uiState.value.openDocIds,
        activeDocId: String? = _uiState.value.activeDocId,
        currentPageIdx: Int = _uiState.value.currentPageIdx,
        focusedAnchorId: String? = _uiState.value.focusedAnchorId,
        selectedRegionAnchorId: String? = _uiState.value.selectedRegionAnchorId,
        jumpRequestSeq: Int = _uiState.value.jumpRequestSeq,
        selectedNodeId: String? = _uiState.value.selectedNodeId,
        multiSelectedNodeIds: Set<String> = _uiState.value.multiSelectedNodeIds,
        reparentState: ReparentPickState? = _uiState.value.reparentState,
        highlightedNodeId: String? = _uiState.value.highlightedNodeId,
        undoSnackbar: UndoSnackbarEvent? = _uiState.value.undoSnackbar,
        selectedCardId: String? = _uiState.value.selectedCardId,
        showCardSheet: Boolean = _uiState.value.showCardSheet,
        inspectorOpen: Boolean = _uiState.value.inspectorOpen,
        inspectorTab: InspectorTab = _uiState.value.inspectorTab,
        showSearchDialog: Boolean = _uiState.value.showSearchDialog,
        showHelpDialog: Boolean = _uiState.value.showHelpDialog,
        showBacklinks: Boolean = _uiState.value.showBacklinks,
        showNotes: Boolean = _uiState.value.showNotes,
        selectedTagFilter: String? = _uiState.value.selectedTagFilter,
        activeRegionColor: AnnotationColor = _uiState.value.activeRegionColor,
        liveRegionPreviews: Map<String, LiveRegionPreview> = _uiState.value.liveRegionPreviews,
        textureVersionByHash: Map<String, Long> = _uiState.value.textureVersionByHash,
        errorMessage: String? = _uiState.value.errorMessage,
        errorSeq: Long = _uiState.value.errorSeq,
        documentDiagnostic: String? = _uiState.value.documentDiagnostic
    ) {
        val validOpenDocs = openDocIds.filter { engine.snapshot.documents.containsKey(it) }
        val validMulti = multiSelectedNodeIds.filter { engine.snapshot.mindMapNodes.containsKey(it) }.toSet()
        _uiState.value = _uiState.value.copy(
            snapshot = engine.snapshot,
            activeTab = activeTab,
            layoutMode = layoutMode,
            splitRatio = WorkspaceLayoutRules.clampSplitRatio(splitRatio),
            openDocIds = validOpenDocs,
            activeDocId = activeDocId,
            currentPageIdx = currentPageIdx,
            focusedAnchorId = focusedAnchorId,
            selectedRegionAnchorId = selectedRegionAnchorId,
            jumpRequestSeq = jumpRequestSeq,
            selectedNodeId = selectedNodeId,
            multiSelectedNodeIds = validMulti,
            reparentState = reparentState,
            highlightedNodeId = highlightedNodeId,
            undoSnackbar = undoSnackbar,
            selectedCardId = selectedCardId,
            showCardSheet = showCardSheet,
            inspectorOpen = inspectorOpen,
            inspectorTab = inspectorTab,
            showSearchDialog = showSearchDialog,
            showHelpDialog = showHelpDialog,
            showBacklinks = showBacklinks,
            showNotes = showNotes,
            selectedTagFilter = selectedTagFilter,
            activeRegionColor = activeRegionColor,
            liveRegionPreviews = liveRegionPreviews,
            textureVersionByHash = textureVersionByHash,
            errorMessage = errorMessage,
            errorSeq = errorSeq,
            documentDiagnostic = documentDiagnostic,
            canUndo = engine.canUndo,
            canRedo = engine.canRedo
        )
    }

    private fun scheduleDebouncedSave() {
        persistJob?.cancel()
        val snap = engine.snapshot
        persistJob = viewModelScope.launch {
            delay(300L)
            val repo = awaitRepository()
            withContext(Dispatchers.IO) {
                repo.saveSnapshot(snap)
            }
        }
    }

    private fun reportDocumentError(message: String) {
        publish(
            errorMessage = message,
            errorSeq = _uiState.value.errorSeq + 1L,
            documentDiagnostic = message
        )
    }

    fun clearErrorMessage() = publish(errorMessage = null)
    fun dismissDocumentDiagnostic() = publish(documentDiagnostic = null)
    fun selectTab(tab: GlossTab) = publish(activeTab = tab)
    fun setLayoutMode(mode: WorkspaceLayoutMode) = publish(layoutMode = mode)
    fun updateSplitRatio(ratio: Float) = publish(splitRatio = WorkspaceLayoutRules.clampSplitRatio(ratio))
    fun resetSplitRatio() = publish(splitRatio = WorkspaceLayoutRules.DEFAULT_SPLIT_RATIO)
    fun toggleInspector() = publish(inspectorOpen = !_uiState.value.inspectorOpen)
    fun setInspectorTab(tab: InspectorTab) = publish(inspectorOpen = true, inspectorTab = tab)
    fun toggleSearchDialog(open: Boolean = !_uiState.value.showSearchDialog) = publish(showSearchDialog = open)
    fun toggleHelpDialog(open: Boolean = !_uiState.value.showHelpDialog) = publish(showHelpDialog = open)
    fun toggleNotes() = publish(showNotes = !_uiState.value.showNotes)
    fun toggleBacklinks() = publish(showBacklinks = !_uiState.value.showBacklinks)

    fun openDocument(docId: String) {
        if (!engine.snapshot.documents.containsKey(docId)) return
        val prevActiveId = _uiState.value.activeDocId
        if (prevActiveId != null && prevActiveId != docId) {
            evictUiPageCacheForDocument(prevActiveId)
            viewModelScope.launch {
                rendererPool.evictAndReleaseDocument(prevActiveId)
            }
        }
        val curOpen = _uiState.value.openDocIds
        val nextOpen = if (docId in curOpen) curOpen else curOpen + docId
        val nextLayout = if (_uiState.value.layoutMode == WorkspaceLayoutMode.MindMapOnly) {
            WorkspaceLayoutMode.Split
        } else {
            _uiState.value.layoutMode
        }
        publish(
            activeTab = GlossTab.Reader,
            layoutMode = nextLayout,
            openDocIds = nextOpen,
            activeDocId = docId,
            currentPageIdx = 0,
            selectedRegionAnchorId = null
        )
    }

    private fun getCachedPageImage(docId: String, pageIdx: Int): ImageBitmap? =
        synchronized(pageImageCacheLock) {
            if (cachedPageImagesDocId == docId) uiPageImageWindow[pageIdx] else null
        }

    private fun putCachedPageImage(docId: String, pageIdx: Int, image: ImageBitmap) {
        synchronized(pageImageCacheLock) {
            if (cachedPageImagesDocId != docId) {
                uiPageImageWindow.clear()
                cachedPageImagesDocId = docId
            }
            uiPageImageWindow[pageIdx] = image
            while (uiPageImageWindow.size > MAX_UI_PAGE_WINDOW_ENTRIES) {
                val oldestKey = uiPageImageWindow.keys.firstOrNull() ?: break
                if (oldestKey == pageIdx) break
                uiPageImageWindow.remove(oldestKey)
            }
        }
    }

    private fun trimUiPageCacheToWindow(docId: String, keepRange: IntRange) {
        synchronized(pageImageCacheLock) {
            if (cachedPageImagesDocId != docId) {
                uiPageImageWindow.clear()
                cachedPageImagesDocId = docId
                return
            }
            val iter = uiPageImageWindow.entries.iterator()
            while (iter.hasNext()) {
                val entry = iter.next()
                if (entry.key !in keepRange) {
                    iter.remove()
                }
            }
        }
    }

    private fun evictUiPageCacheForDocument(docId: String) {
        synchronized(pageImageCacheLock) {
            if (cachedPageImagesDocId == docId) {
                uiPageImageWindow.clear()
                cachedPageImagesDocId = null
            }
        }
    }

    private fun clearUiPageCache() {
        synchronized(pageImageCacheLock) {
            uiPageImageWindow.clear()
            cachedPageImagesDocId = null
        }
    }

    /**
     * Closes an open document tab and immediately evicts its cached PDF page bitmaps
     * from memory so closed tabs do not retain large GPU/heap textures.
     */
    fun closeDocumentTab(docId: String) {
        rendererPool.evictDocument(docId)
        evictUiPageCacheForDocument(docId)
        viewModelScope.launch {
            rendererPool.evictAndReleaseDocument(docId)
        }
        val nextOpen = _uiState.value.openDocIds.filterNot { it == docId }
        val nextActive = if (_uiState.value.activeDocId == docId) {
            nextOpen.lastOrNull()
        } else {
            _uiState.value.activeDocId
        }
        publish(
            openDocIds = nextOpen,
            activeDocId = nextActive,
            currentPageIdx = if (_uiState.value.activeDocId == docId) 0 else _uiState.value.currentPageIdx,
            selectedRegionAnchorId = null
        )
    }

    fun openCardSheet(cardId: String) = publish(
        selectedCardId = cardId,
        showCardSheet = true,
        inspectorOpen = true,
        inspectorTab = InspectorTab.Detail
    )

    fun dismissCardSheet() = publish(showCardSheet = false)
    fun selectTagFilter(tag: String?) = publish(selectedTagFilter = tag)
    fun selectRegionColor(color: AnnotationColor) = publish(activeRegionColor = color)
    fun selectRegionBox(anchorId: String?) = publish(selectedRegionAnchorId = anchorId)

    fun resolveAssetFile(blobHash: String): File? =
        vaultPaths.resolveAssetFile(blobHash, getApplication<Application>().filesDir)

    fun countCardsForDocument(docId: String): Int = engine.getCardsBoundToDocument(docId).size

    fun setCurrentPage(pageIdx: Int) {
        val doc = _uiState.value.activeDocument ?: return
        onVisiblePdfPageChanged(doc.id, pageIdx)
    }

    /**
     * Updates the active PDF page index and immediately enforces the 3-page sliding window
     * (`centerPage - 1 .. centerPage + 1`) across both the 20 MB native LRU and UI wrapper map.
     */
    fun onVisiblePdfPageChanged(docId: String, centerPageIdx: Int) {
        val doc = engine.snapshot.documents[docId] ?: return
        val totalPages = maxOf(1, doc.pageCount)
        val clamped = centerPageIdx.coerceIn(0, totalPages - 1)
        if (_uiState.value.activeDocId == docId && clamped != _uiState.value.currentPageIdx) {
            publish(currentPageIdx = clamped)
        }
        if (doc.format == DocumentFormat.Pdf) {
            val keepRange = PdfSlidingWindowPolicy.computeWindowRange(clamped, totalPages)
            trimUiPageCacheToWindow(docId, keepRange)
            rendererPool.trimToSlidingWindow(docId, clamped, totalPages)
        }
    }

    /**
     * Offers a detached `RGB_565` page bitmap back to the reuse pool after its Compose slot disposes.
     */
    fun recycleDetachedPageBitmap(bitmap: Bitmap?) {
        rendererPool.recycleDetachedPageBitmap(bitmap)
    }

    suspend fun renderDocumentPage(
        doc: Document,
        pageIdx: Int,
        targetWidthPx: Int,
        stage: PdfRenderStage = PdfRenderStage.FullHd
    ): DocumentPageRenderState {
        val result = when (doc.format) {
            DocumentFormat.Pdf -> rendererPool.renderPageResult(
                docId = doc.id,
                filePath = doc.filePath,
                pageIndex = pageIdx,
                targetWidthPx = targetWidthPx,
                stage = stage
            )
            DocumentFormat.Image -> rendererPool.loadImageResult(
                docId = doc.id,
                filePath = doc.filePath,
                targetWidthPx = targetWidthPx
            )
            else -> PdfRenderResult.Failure("当前文档格式（${doc.format.badgeLabel}）不支持位图页面渲染")
        }
        return when (result) {
            is PdfRenderResult.Success -> {
                val imageBitmap = result.bitmap.asImageBitmap()
                putCachedPageImage(doc.id, pageIdx, imageBitmap)
                if (!doc.id.startsWith("doc-demo-") && _uiState.value.documentDiagnostic != null) {
                    publish(documentDiagnostic = null)
                }
                DocumentPageRenderState.Ready(
                    bitmap = imageBitmap,
                    widthPx = result.widthPx,
                    heightPx = result.heightPx,
                    durationMs = result.durationMs,
                    stage = result.stage,
                    rawBitmap = result.bitmap
                )
            }
            is PdfRenderResult.Failure -> {
                if (!doc.id.startsWith("doc-demo-")) {
                    publish(documentDiagnostic = "《${doc.title}》第 ${pageIdx + 1} 页渲染失败：${result.reason}")
                }
                DocumentPageRenderState.Error(result.reason)
            }
        }
    }

    suspend fun loadDocumentText(doc: Document): String? =
        rendererPool.loadTextFromPath(doc.filePath)

    private sealed interface PreparedImportOutcome {
        data class Success(val document: Document, val localFile: File, val copiedBytes: Long) : PreparedImportOutcome
        data class Failure(val errorMessage: String) : PreparedImportOutcome
    }

    fun importDocumentFromUri(uri: Uri) {
        val app = getApplication<Application>()
        val resolver = app.contentResolver
        runCatching {
            resolver.takePersistableUriPermission(uri, Intent.FLAG_GRANT_READ_URI_PERMISSION)
        }

        viewModelScope.launch {
            val outcome = withContext(Dispatchers.IO) {
                var displayName = uri.lastPathSegment?.substringAfterLast('/') ?: "未命名文档.pdf"
                runCatching {
                    resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)
                        ?.use { cursor ->
                            if (cursor.moveToFirst()) {
                                val nameIdx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                                if (nameIdx >= 0) cursor.getString(nameIdx)?.let { displayName = it }
                            }
                        }
                }

                val mimeType = runCatching { resolver.getType(uri) }.getOrNull().orEmpty().lowercase()
                val extFromName = displayName.substringAfterLast('.', "").takeIf { displayName.contains('.') }.orEmpty()
                val initialFormat = DocumentFormat.fromExtension(extFromName) ?: when {
                    mimeType.contains("pdf") -> DocumentFormat.Pdf
                    mimeType.startsWith("image/") -> DocumentFormat.Image
                    mimeType.contains("markdown") -> DocumentFormat.Markdown
                    mimeType.startsWith("text/") -> DocumentFormat.PlainText
                    mimeType.contains("epub") -> DocumentFormat.Epub
                    else -> DocumentFormat.Pdf
                }
                val resolvedExt = DocumentImportHelper.resolveCanonicalExtension(
                    format = initialFormat,
                    extFromName = extFromName,
                    mimeType = mimeType
                )
                val title = displayName.substringBeforeLast('.').ifBlank { displayName }
                val now = System.currentTimeMillis()
                val docId = "doc-${UUID.randomUUID()}"

                vaultPaths.ensureDirectories()
                val localFile = vaultPaths.documentFile(docId, resolvedExt)
                val copyResult = DocumentImportHelper.copyStreamToLocalFile(
                    openStream = {
                        resolver.openInputStream(uri)
                            ?: runCatching { resolver.openAssetFileDescriptor(uri, "r")?.createInputStream() }.getOrNull()
                    },
                    targetFile = localFile
                )
                if (copyResult is LocalFileCopyResult.Failure) {
                    val diag = "导入《$displayName》失败：${copyResult.reason}"
                    Log.e(LOG_TAG, "importDocument copy failed: uri=$uri reason=$diag", copyResult.cause)
                    return@withContext PreparedImportOutcome.Failure(diag)
                }
                val copied = copyResult as LocalFileCopyResult.Success
                var finalFile = copied.file
                var finalFormat = initialFormat

                // Auto-upgrade OEM application/octet-stream files that carry a real %PDF- signature
                if (finalFormat != DocumentFormat.Pdf && DocumentImportHelper.hasPdfMagicHeader(finalFile)) {
                    finalFormat = DocumentFormat.Pdf
                    val pdfTarget = vaultPaths.documentFile(docId, "pdf")
                    if (finalFile.absolutePath != pdfTarget.absolutePath && finalFile.renameTo(pdfTarget)) {
                        finalFile = pdfTarget
                    }
                }

                Log.i(
                    LOG_TAG,
                    "importDocument copied to private storage: docId=$docId title=$title format=$finalFormat " +
                        "mime=$mimeType bytes=${copied.byteCount} path=${finalFile.absolutePath}"
                )

                var pageCount = 1
                if (finalFormat == DocumentFormat.Pdf) {
                    val inspect = rendererPool.inspectPdf(finalFile.absolutePath)
                    if (inspect.errorMessage != null || inspect.pageCount <= 0) {
                        val reason = "导入《$displayName》失败：${inspect.errorMessage ?: "PDF 文档页数为 0，无法渲染"}"
                        runCatching { finalFile.delete() }
                        Log.e(LOG_TAG, "importDocument PDF inspect failed: docId=$docId reason=$reason")
                        return@withContext PreparedImportOutcome.Failure(reason)
                    }
                    pageCount = inspect.pageCount
                    Log.i(
                        LOG_TAG,
                        "importDocument PDF ready: docId=$docId bytes=${copied.byteCount} pageCount=$pageCount"
                    )
                }

                PreparedImportOutcome.Success(
                    document = Document(
                        id = docId,
                        title = title,
                        filePath = finalFile.absolutePath,
                        relativePath = displayName,
                        format = finalFormat,
                        pageCount = pageCount,
                        fingerprint = DocumentFingerprint(copied.byteCount, "import-$now"),
                        createdAtMs = now
                    ),
                    localFile = finalFile,
                    copiedBytes = copied.byteCount
                )
            }

            if (outcome is PreparedImportOutcome.Failure) {
                reportDocumentError(outcome.errorMessage)
                return@launch
            }
            val success = outcome as PreparedImportOutcome.Success
            val doc = success.document

            // Register and immediately persist to `.glossgraph/glossgraph.db` before activating
            persistJob?.cancel()
            engine.registerDocument(doc)
            val repo = awaitRepository()
            val persistError = withContext(Dispatchers.IO) {
                runCatching { repo.saveSnapshot(engine.snapshot) }.exceptionOrNull()
            }
            if (persistError != null) {
                engine.deleteDocument(doc.id, keepCards = true)
                withContext(Dispatchers.IO) { runCatching { success.localFile.delete() } }
                val reason = "导入《${doc.title}》写入数据库失败（${persistError.javaClass.simpleName}: ${persistError.message ?: "持久化异常"}）"
                Log.e(LOG_TAG, "importDocument DB persist failed: docId=${doc.id}", persistError)
                reportDocumentError(reason)
                return@launch
            }

            // Evict previous document page caches and native PdfRenderer handle before activating new doc
            clearUiPageCache()
            rendererPool.clearAllAndRelease()

            val nextOpen = (_uiState.value.openDocIds + doc.id).distinct()
            val nextLayout = if (_uiState.value.layoutMode == WorkspaceLayoutMode.MindMapOnly) {
                WorkspaceLayoutMode.Split
            } else {
                _uiState.value.layoutMode
            }
            publish(
                activeTab = GlossTab.Reader,
                layoutMode = nextLayout,
                openDocIds = nextOpen,
                activeDocId = doc.id,
                currentPageIdx = 0,
                focusedAnchorId = null,
                selectedRegionAnchorId = null,
                errorMessage = null,
                documentDiagnostic = null
            )
            Log.i(
                LOG_TAG,
                "importDocument activated: docId=${doc.id} bytes=${success.copiedBytes} pageCount=${doc.pageCount}"
            )
        }
    }

    fun deleteDocument(docId: String, keepCards: Boolean) {
        val prevSnapshot = engine.snapshot
        val result = engine.deleteDocument(docId = docId, keepCards = keepCards)
        rendererPool.evictDocument(docId)
        evictUiPageCacheForDocument(docId)
        viewModelScope.launch {
            rendererPool.evictAndReleaseDocument(docId)
        }
        val snap = engine.snapshot
        val cur = _uiState.value
        val nextOpenDocs = cur.openDocIds.filter { it != docId && snap.documents.containsKey(it) }
        val nextActiveDocId = if (cur.activeDocId == docId) {
            nextOpenDocs.lastOrNull() ?: snap.documents.keys.firstOrNull()
        } else {
            cur.activeDocId
        }
        val finalOpenDocs = if (nextActiveDocId != null && nextActiveDocId !in nextOpenDocs) {
            nextOpenDocs + nextActiveDocId
        } else {
            nextOpenDocs
        }
        val nextFocusedAnchorId = cur.focusedAnchorId?.takeIf { snap.anchors.containsKey(it) }
        val nextSelectedRegionId = cur.selectedRegionAnchorId?.takeIf { snap.anchors.containsKey(it) }
        val nextSelectedCardId = cur.selectedCardId?.takeIf { snap.cards.containsKey(it) }
        val nextSelectedNodeId = cur.selectedNodeId?.takeIf { snap.mindMapNodes.containsKey(it) }
        publish(
            openDocIds = finalOpenDocs,
            activeDocId = nextActiveDocId,
            currentPageIdx = if (cur.activeDocId == docId) 0 else cur.currentPageIdx,
            focusedAnchorId = nextFocusedAnchorId,
            selectedRegionAnchorId = nextSelectedRegionId,
            selectedCardId = nextSelectedCardId,
            selectedNodeId = nextSelectedNodeId,
            showCardSheet = cur.showCardSheet && nextSelectedCardId != null
        )
        if (!keepCards && result.removedCardIds.isNotEmpty()) {
            val remainingHashes = snap.anchors.values
                .mapNotNull { (it.payload as? AnchorPayload.Region)?.imageBlobHash }
                .toSet()
            val orphanHashes = prevSnapshot.anchors.values
                .filter { it.docId == docId }
                .mapNotNull { (it.payload as? AnchorPayload.Region)?.imageBlobHash }
                .filter { it !in remainingHashes }
            viewModelScope.launch(Dispatchers.IO) {
                awaitRepository().saveSnapshot(snap)
                assetStore.enqueueCardAssetDeletion(
                    cardId = docId,
                    blobHashesToDelete = orphanHashes,
                    onTextureEvict = { textureCache.evict(it) }
                )
            }
        } else {
            scheduleDebouncedSave()
        }
    }

    fun selectNode(nodeId: String, openSheet: Boolean = true) {
        val node = engine.snapshot.mindMapNodes[nodeId] ?: return
        publish(
            selectedNodeId = nodeId,
            selectedCardId = node.cardId,
            showCardSheet = openSheet,
            inspectorTab = InspectorTab.Detail
        )
    }

    fun clearNodeSelection() {
        publish(selectedNodeId = null)
    }

    fun moveNode(nodeId: String, x: Float, y: Float) {
        engine.moveMindMapNode(nodeId, x, y, recordUndo = false)
        publish()
        scheduleDebouncedSave()
    }

    fun autoTidyLayout() {
        val sizes = estimateAllNodeSizes(engine.snapshot, _uiState.value.showNotes)
        val positions = computeForestLayoutWithSizes(engine.snapshot, nodeSizes = sizes)
        engine.applyLayoutPositions(positions)
        publish()
        scheduleDebouncedSave()
    }

    fun clearUndoSnackbar() = publish(undoSnackbar = null)

    private fun persistRelationChangeAtomic(
        result: RelationMutationResult,
        highlightNodeId: String?,
        snackbarMessage: String
    ) {
        val snap = engine.snapshot
        publish(
            selectedNodeId = highlightNodeId ?: _uiState.value.selectedNodeId,
            multiSelectedNodeIds = emptySet(),
            reparentState = null,
            highlightedNodeId = highlightNodeId,
            undoSnackbar = UndoSnackbarEvent(
                seq = SystemClock.uptimeMillis(),
                message = snackbarMessage,
                undoable = true
            )
        )
        viewModelScope.launch(Dispatchers.IO) {
            try {
                awaitRepository().commitMindMapRelationChange(
                    snapshot = snap,
                    affectedNodeIds = result.affectedNodeIds,
                    createdGroupCard = result.createdGroupCard
                )
            } catch (err: Throwable) {
                withContext(Dispatchers.Main) {
                    publish(errorMessage = "脑图关系持久化失败：${err.message ?: "数据库异常"}")
                }
            }
        }
    }

    fun moveNodeStepUp(nodeId: String) {
        val res = engine.moveSiblingStep(nodeId, -1, _uiState.value.showNotes) ?: return
        persistRelationChangeAtomic(res, nodeId, "已上移节点")
    }

    fun moveNodeStepDown(nodeId: String) {
        val res = engine.moveSiblingStep(nodeId, +1, _uiState.value.showNotes) ?: return
        persistRelationChangeAtomic(res, nodeId, "已下移节点")
    }

    fun indentNode(nodeId: String) {
        val res = engine.indentNode(nodeId, _uiState.value.showNotes) ?: return
        persistRelationChangeAtomic(res, nodeId, "已降级为前兄弟子节点")
    }

    fun outdentNode(nodeId: String) {
        val res = engine.outdentNode(nodeId, _uiState.value.showNotes) ?: return
        persistRelationChangeAtomic(res, nodeId, "已升级为同级兄弟节点")
    }

    fun detachNode(nodeId: String) {
        if (!MindMapRelationOps.canDetach(engine.snapshot, nodeId)) return
        val res = engine.detachNode(nodeId, _uiState.value.showNotes)
        persistRelationChangeAtomic(res, nodeId, "已设为独立根节点")
    }

    fun startReparentPicking(sourceNodeIds: Set<String>) {
        val valid = sourceNodeIds.filter { engine.snapshot.mindMapNodes.containsKey(it) }.toSet()
        if (valid.isEmpty()) return
        val forbidden = MindMapRelationOps.collectSubtreeNodeIds(engine.snapshot.mindMapNodes, valid)
        publish(
            reparentState = ReparentPickState(
                sourceNodeIds = valid,
                forbiddenNodeIds = forbidden,
                candidateTargetNodeId = null
            )
        )
    }

    fun selectReparentCandidate(targetNodeId: String?) {
        val current = _uiState.value.reparentState ?: return
        if (targetNodeId != null && targetNodeId in current.forbiddenNodeIds) return
        publish(reparentState = current.copy(candidateTargetNodeId = targetNodeId))
    }

    fun cancelReparentPicking() {
        publish(reparentState = null)
    }

    fun commitReparentAsRoot() {
        val current = _uiState.value.reparentState ?: return
        val sources = current.sourceNodeIds.toList()
        if (sources.size == 1) {
            val res = engine.detachNode(sources.first(), _uiState.value.showNotes)
            persistRelationChangeAtomic(res, sources.first(), "已设为独立根节点")
        } else {
            val res = engine.batchMoveNodes(sources, null, null, _uiState.value.showNotes) ?: return
            persistRelationChangeAtomic(res, sources.first(), res.command.label)
        }
    }

    fun commitReparentOntoTarget(targetNodeId: String, placement: ReparentPlacement) {
        val current = _uiState.value.reparentState ?: return
        if (targetNodeId in current.forbiddenNodeIds) return
        val targetNode = engine.snapshot.mindMapNodes[targetNodeId] ?: return

        val (newParentId, targetIndex) = when (placement) {
            ReparentPlacement.AsChild -> {
                val count = MindMapRelationOps.orderedSiblings(engine.snapshot.mindMapNodes, targetNodeId).size
                targetNodeId to count
            }
            ReparentPlacement.InsertBefore -> {
                val sibs = MindMapRelationOps.orderedSiblings(engine.snapshot.mindMapNodes, targetNode.parentId)
                val idx = sibs.indexOfFirst { it.id == targetNodeId }.coerceAtLeast(0)
                targetNode.parentId to idx
            }
            ReparentPlacement.InsertAfter -> {
                val sibs = MindMapRelationOps.orderedSiblings(engine.snapshot.mindMapNodes, targetNode.parentId)
                val idx = sibs.indexOfFirst { it.id == targetNodeId }.coerceAtLeast(0)
                targetNode.parentId to (idx + 1)
            }
        }

        val sources = current.sourceNodeIds.toList()
        runCatching {
            if (sources.size == 1) {
                engine.moveNode(sources.first(), newParentId, targetIndex, _uiState.value.showNotes)
            } else {
                engine.batchMoveNodes(sources, newParentId, targetIndex, _uiState.value.showNotes)
            }
        }.onSuccess { res ->
            if (res != null) {
                val expandNote = if (res.expandedParentId != null) "（已自动展开目标节点）" else ""
                persistRelationChangeAtomic(res, sources.first(), "${res.command.label}$expandNote")
            }
        }.onFailure { err ->
            publish(reparentState = null, errorMessage = "无法重挂：${err.message ?: "检测到非法循环"}")
        }
    }

    fun toggleMultiSelectNode(nodeId: String) {
        if (!engine.snapshot.mindMapNodes.containsKey(nodeId)) return
        val next = _uiState.value.multiSelectedNodeIds.toMutableSet()
        if (!next.add(nodeId)) next.remove(nodeId)
        publish(
            multiSelectedNodeIds = next,
            selectedNodeId = next.lastOrNull(),
            reparentState = null
        )
    }

    fun clearMultiSelect() {
        publish(multiSelectedNodeIds = emptySet(), reparentState = null)
    }

    fun groupSelectedNodes(groupTitle: String = "分组主题") {
        val ids = _uiState.value.multiSelectedNodeIds
        if (ids.isEmpty()) return
        val res = engine.groupNodes(ids, groupTitle = groupTitle, showNotes = _uiState.value.showNotes) ?: return
        persistRelationChangeAtomic(res, res.createdGroupNode?.id, res.command.label)
    }

    fun batchDetachSelectedNodes() {
        val ids = _uiState.value.multiSelectedNodeIds
        if (ids.isEmpty()) return
        val res = engine.batchMoveNodes(ids, null, null, _uiState.value.showNotes) ?: return
        persistRelationChangeAtomic(res, ids.firstOrNull(), res.command.label)
    }

    /**
     * Live 30-60FPS preview update while dragging a region box's corners or body.
     * STRICTLY zero disk writes and zero PNG encoding: uses cached in-memory page bitmap
     * for UV sub-rect rendering in MindMapCanvas.
     */
    fun onLiveRegionBoxAdjust(
        cardId: String,
        anchorId: String,
        draftRect: NormRect
    ) {
        val nowMs = SystemClock.uptimeMillis()
        val lastMs = lastLiveEmitMsByCard[cardId] ?: 0L
        if (nowMs - lastMs < 16L) return
        lastLiveEmitMsByCard[cardId] = nowMs

        val anchor = engine.snapshot.anchors[anchorId] ?: return
        val cachedPageImage = getCachedPageImage(anchor.docId, anchor.pageIdx) ?: rendererPool
            .peekCachedPage(anchor.docId, anchor.pageIdx)
            ?.asImageBitmap()
            ?.also { putCachedPageImage(anchor.docId, anchor.pageIdx, it) }

        val nextPreviews = _uiState.value.liveRegionPreviews.toMutableMap().apply {
            put(
                cardId,
                LiveRegionPreview(
                    cardId = cardId,
                    anchorId = anchorId,
                    docId = anchor.docId,
                    pageIdx = anchor.pageIdx,
                    normRect = draftRect,
                    sourcePageImage = cachedPageImage,
                    rev = nowMs
                )
            )
        }
        publish(liveRegionPreviews = nextPreviews)
    }

    fun commitRegionBoxAdjustment(
        cardId: String,
        anchorId: String,
        finalRect: NormRect
    ) {
        lastLiveEmitMsByCard.remove(cardId)
        val anchor = engine.snapshot.anchors[anchorId] ?: return
        val doc = engine.snapshot.documents[anchor.docId] ?: return
        val rev = assetStore.nextRevision()
        val newBlobHash = assetStore.versionedBlobHash(cardId, rev)

        val (prevNormRect, prevBlobHash) = engine.updateRegionAnchor(
            anchorId = anchorId,
            normRect = finalRect,
            imageBlobHash = newBlobHash,
            recordUndo = true
        )

        val cachedPageBitmap = rendererPool.peekCachedPage(anchor.docId, anchor.pageIdx)
        if (cachedPageBitmap != null && !cachedPageBitmap.isRecycled) {
            val cropStartNs = System.nanoTime()
            val fastSlice = rendererPool.cropBitmapZeroEncode(
                source = cachedPageBitmap,
                rect = finalRect,
                maxOutputWidthPx = RegionTextureDecodePolicy.MAX_CARD_TEXTURE_WIDTH_PX
            )
            textureCache.putBitmap(newBlobHash, fastSlice)
            val cropUiMs = (System.nanoTime() - cropStartNs) / 1_000_000.0
            Log.i(
                PERF_TAG,
                "crop_ui_ms=${"%.2f".format(cropUiMs)} mode=resize slice=${fastSlice.width}x${fastSlice.height} tex_cache_bytes=${textureCache.currentBytes()}"
            )
        }

        val resizedNode = engine.snapshot.mindMapNodes.values.firstOrNull { it.cardId == cardId }
        if (resizedNode != null) {
            val sizes = estimateAllNodeSizes(engine.snapshot, _uiState.value.showNotes)
            val adjustments = resolveLocalOverlapAfterResize(
                snapshot = engine.snapshot,
                resizedNodeId = resizedNode.id,
                nodeSizes = sizes
            )
            if (adjustments.isNotEmpty()) {
                engine.applyLayoutPositions(adjustments, silent = true)
            }
        }

        val nextPreviews = _uiState.value.liveRegionPreviews - cardId
        val nextTextureVersions = _uiState.value.textureVersionByHash + (newBlobHash to rev)
        publish(
            liveRegionPreviews = nextPreviews,
            textureVersionByHash = nextTextureVersions,
            errorMessage = null
        )

        val updatedAnchor = engine.snapshot.anchors[anchorId] ?: return
        assetStore.enqueueRegionUpdate(
            RegionPersistRequest(
                cardId = cardId,
                anchorId = anchorId,
                normRect = finalRect,
                rev = rev,
                previousNormRect = prevNormRect,
                previousBlobHash = prevBlobHash,
                encodePng = { outStream ->
                    val pageBitmap = cachedPageBitmap?.takeIf { !it.isRecycled }
                        ?: runBlocking {
                            runCatching {
                                rendererPool.getOrRenderPageForCrop(
                                    docId = doc.id,
                                    filePath = doc.filePath,
                                    pageIndex = anchor.pageIdx
                                )
                            }.getOrNull()
                        }
                        ?: if (doc.id.startsWith("doc-demo-")) {
                            synthesizeFallbackPageBitmap(doc.title, anchor.pageIdx)
                        } else {
                            throw java.io.IOException(
                                "无法光栅化《${doc.title}》第 ${anchor.pageIdx + 1} 页以更新区域截图"
                            )
                        }

                    val fullCropped = rendererPool.cropBitmapZeroEncode(pageBitmap, finalRect)
                    if (cachedPageBitmap == null) {
                        val cardPreview = rendererPool.cropBitmapZeroEncode(
                            source = pageBitmap,
                            rect = finalRect,
                            maxOutputWidthPx = RegionTextureDecodePolicy.MAX_CARD_TEXTURE_WIDTH_PX
                        )
                        textureCache.putBitmap(newBlobHash, cardPreview)
                    }
                    try {
                        if (!fullCropped.compress(Bitmap.CompressFormat.PNG, 92, outStream)) {
                            throw java.io.IOException("Failed to encode region PNG for $newBlobHash")
                        }
                    } finally {
                        if (fullCropped !== pageBitmap && !fullCropped.isRecycled) {
                            fullCropped.recycle()
                        }
                    }
                },
                persistDbTransaction = { committedHash ->
                    runBlocking {
                        val anchorToCommit = updatedAnchor.copy(
                            payload = (updatedAnchor.payload as AnchorPayload.Region).copy(
                                normRect = finalRect,
                                imageBlobHash = committedHash
                            )
                        )
                        awaitRepository().updateRegionAnchorPayloadAtomic(anchorToCommit)
                    }
                },
                onCommitted = { committedHash, committedRev ->
                    if (prevBlobHash != committedHash) {
                        textureCache.evict(prevBlobHash)
                    }
                    viewModelScope.launch {
                        publish(
                            textureVersionByHash = _uiState.value.textureVersionByHash + (committedHash to committedRev)
                        )
                    }
                },
                onFailureRollback = { rollbackRect, rollbackHash, err ->
                    textureCache.evict(newBlobHash)
                    viewModelScope.launch {
                        runCatching {
                            engine.updateRegionAnchor(
                                anchorId = anchorId,
                                normRect = rollbackRect,
                                imageBlobHash = rollbackHash,
                                recordUndo = false
                            )
                        }
                        publish(
                            errorMessage = "截图更新落盘失败，已恢复原区域：${err.message ?: "I/O 错误"}"
                        )
                    }
                }
            )
        )
    }

    private fun synthesizeFallbackPageBitmap(docTitle: String, pageIdx: Int): Bitmap {
        val bmp = Bitmap.createBitmap(640, 860, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(bmp)
        canvas.drawColor(Color.WHITE)
        val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            color = Color.rgb(30, 41, 59)
            textSize = 24f
        }
        canvas.drawText(docTitle.take(36), 32f, 64f, paint)
        paint.textSize = 18f
        paint.color = Color.rgb(100, 116, 139)
        canvas.drawText("Page ${pageIdx + 1}", 32f, 104f, paint)
        return bmp
    }

    fun createRegionExcerptFromReader(
        normRect: NormRect,
        pageIdx: Int = _uiState.value.currentPageIdx,
        color: AnnotationColor = _uiState.value.activeRegionColor,
        caption: String = ""
    ) {
        val docId = _uiState.value.activeDocId ?: return
        val doc = engine.snapshot.documents[docId] ?: return
        val clampedPageIdx = pageIdx.coerceIn(0, maxOf(0, doc.pageCount - 1))
        val parentId = _uiState.value.selectedNodeId ?: engine.snapshot.mindMapNodes.keys.firstOrNull()
        val sizes = estimateAllNodeSizes(engine.snapshot, _uiState.value.showNotes)
        val (nx, ny) = suggestChildPositionWithSizes(engine.snapshot, parentId, nodeSizes = sizes)
        val rev = assetStore.nextRevision()
        val provisionalHash = "region-${UUID.randomUUID().toString().take(8)}_v$rev"

        val (card, node) = engine.createRegionExcerpt(
            docId = docId,
            pageIdx = clampedPageIdx,
            normRect = normRect,
            imageBlobHash = provisionalHash,
            caption = caption,
            color = color,
            mindMap = MindMapInsertSpec(parentId = parentId, x = nx, y = ny)
        )
        val anchorId = card.anchorId ?: return
        val canonicalHash = assetStore.versionedBlobHash(card.id, rev)
        engine.updateRegionAnchor(
            anchorId = anchorId,
            normRect = normRect,
            imageBlobHash = canonicalHash,
            recordUndo = false
        )

        // Sub-2ms UI-thread crop directly from cached page RGB_565 bitmap (zero PNG encode on UI thread)
        val cachedPageBitmap = rendererPool.peekCachedPage(docId, clampedPageIdx)
        if (cachedPageBitmap != null && !cachedPageBitmap.isRecycled) {
            val cropStartNs = System.nanoTime()
            val fastSlice = rendererPool.cropBitmapZeroEncode(
                source = cachedPageBitmap,
                rect = normRect,
                maxOutputWidthPx = RegionTextureDecodePolicy.MAX_CARD_TEXTURE_WIDTH_PX
            )
            textureCache.putBitmap(canonicalHash, fastSlice)
            val cropUiMs = (System.nanoTime() - cropStartNs) / 1_000_000.0
            Log.i(
                PERF_TAG,
                "crop_ui_ms=${"%.2f".format(cropUiMs)} mode=create slice=${fastSlice.width}x${fastSlice.height} tex_cache_bytes=${textureCache.currentBytes()}"
            )
        }

        val snapshotToPersist = engine.snapshot
        publish(
            currentPageIdx = clampedPageIdx,
            selectedNodeId = node?.id,
            selectedCardId = card.id,
            selectedRegionAnchorId = anchorId,
            inspectorTab = InspectorTab.Detail,
            textureVersionByHash = _uiState.value.textureVersionByHash + (canonicalHash to rev)
        )

        // Background single-threaded serial queue: atomic PNG write -> SQLite WAL commit
        assetStore.enqueueRegionUpdate(
            RegionPersistRequest(
                cardId = card.id,
                anchorId = anchorId,
                normRect = normRect,
                rev = rev,
                previousNormRect = normRect,
                previousBlobHash = "",
                encodePng = { outStream ->
                    val pageBitmap = cachedPageBitmap?.takeIf { !it.isRecycled }
                        ?: runBlocking {
                            when (doc.format) {
                                DocumentFormat.Pdf -> rendererPool.getOrRenderPageForCrop(doc.id, doc.filePath, clampedPageIdx)
                                DocumentFormat.Image -> rendererPool.loadImageFromPath(doc.id, doc.filePath, 1280)
                                else -> null
                            }
                        }
                        ?: if (doc.id.startsWith("doc-demo-")) {
                            synthesizeFallbackPageBitmap(doc.title, clampedPageIdx)
                        } else {
                            throw java.io.IOException(
                                "无法光栅化《${doc.title}》第 ${clampedPageIdx + 1} 页以生成区域截图"
                            )
                        }

                    val fullCropped = rendererPool.cropBitmapZeroEncode(pageBitmap, normRect)
                    if (cachedPageBitmap == null) {
                        val cardPreview = rendererPool.cropBitmapZeroEncode(
                            source = pageBitmap,
                            rect = normRect,
                            maxOutputWidthPx = RegionTextureDecodePolicy.MAX_CARD_TEXTURE_WIDTH_PX
                        )
                        textureCache.putBitmap(canonicalHash, cardPreview)
                    }
                    try {
                        if (!fullCropped.compress(Bitmap.CompressFormat.PNG, 92, outStream)) {
                            throw java.io.IOException("Failed to encode region PNG for $canonicalHash")
                        }
                    } finally {
                        if (fullCropped !== pageBitmap && !fullCropped.isRecycled) {
                            fullCropped.recycle()
                        }
                    }
                },
                persistDbTransaction = { _ ->
                    runBlocking {
                        awaitRepository().saveSnapshot(snapshotToPersist)
                    }
                },
                onCommitted = { committedHash, committedRev ->
                    viewModelScope.launch {
                        publish(
                            textureVersionByHash = _uiState.value.textureVersionByHash + (committedHash to (committedRev + 1L))
                        )
                    }
                },
                onFailureRollback = { _, _, err ->
                    viewModelScope.launch {
                        reportDocumentError(err.message ?: "生成区域截图落盘失败")
                        scheduleDebouncedSave()
                    }
                }
            )
        )
    }

    fun updateCard(
        cardId: String,
        customTitle: String?,
        noteMarkdown: String,
        color: AnnotationColor?,
        tags: List<String>? = null
    ) {
        val existing = engine.snapshot.cards[cardId] ?: return
        engine.updateCard(
            cardId = cardId,
            customTitle = customTitle,
            noteMarkdown = noteMarkdown,
            color = color,
            tags = tags ?: existing.tags
        )
        publish()
        scheduleDebouncedSave()
    }

    fun createLink(sourceId: String, targetId: String) {
        runCatching { engine.createCardLink(sourceId, targetId) }
        publish()
        scheduleDebouncedSave()
    }

    fun jumpToCardSource(cardId: String) {
        val card = engine.snapshot.cards[cardId] ?: return
        val anchor = engine.snapshot.resolvableSourceAnchor(card) ?: return
        val nextOpen = (_uiState.value.openDocIds + anchor.docId).distinct()
        val nextLayout = if (_uiState.value.layoutMode == WorkspaceLayoutMode.MindMapOnly) {
            WorkspaceLayoutMode.Split
        } else {
            _uiState.value.layoutMode
        }
        publish(
            activeTab = GlossTab.Reader,
            layoutMode = nextLayout,
            openDocIds = nextOpen,
            activeDocId = anchor.docId,
            currentPageIdx = anchor.pageIdx,
            focusedAnchorId = anchor.id,
            selectedRegionAnchorId = anchor.id,
            jumpRequestSeq = _uiState.value.jumpRequestSeq + 1,
            showCardSheet = false
        )
    }

    fun deleteCardPermanently(cardId: String) {
        val prevCard = engine.snapshot.cards[cardId] ?: return
        val prevSnapshot = engine.snapshot
        val orphanAnchorIds = prevCard.allAnchorIds().filter { aid ->
            prevSnapshot.cards.values.none { other -> other.id != cardId && aid in other.allAnchorIds() }
        }
        val deletableHashes = engine.deleteCardPermanently(cardId)
        val nextPreviews = _uiState.value.liveRegionPreviews - cardId
        publish(
            selectedCardId = null,
            selectedNodeId = null,
            selectedRegionAnchorId = _uiState.value.selectedRegionAnchorId?.takeIf { engine.snapshot.anchors.containsKey(it) },
            showCardSheet = false,
            liveRegionPreviews = nextPreviews
        )
        viewModelScope.launch(Dispatchers.IO) {
            try {
                awaitRepository().deleteCardAtomic(cardId, orphanAnchorIds)
                assetStore.enqueueCardAssetDeletion(
                    cardId = cardId,
                    blobHashesToDelete = deletableHashes,
                    onTextureEvict = { hash -> textureCache.evict(hash) }
                )
            } catch (err: Throwable) {
                withContext(Dispatchers.Main) {
                    publish(errorMessage = "删除卡片持久化失败：${err.message ?: "数据库异常"}")
                }
            }
        }
    }

    fun undo() {
        if (engine.undo()) {
            publish()
            scheduleDebouncedSave()
        }
    }

    fun redo() {
        if (engine.redo()) {
            publish()
            scheduleDebouncedSave()
        }
    }

    private companion object {
        private const val LOG_TAG = "GlossPdf"
        private const val PERF_TAG = "GlossPerf"
        private const val MAX_UI_PAGE_WINDOW_ENTRIES = 3
    }
}
