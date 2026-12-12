package com.glossgraph.android

import android.app.Application
import android.net.Uri
import android.provider.OpenableColumns
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import java.util.UUID
import com.glossgraph.android.core.*
import com.glossgraph.android.data.GlossGraphDatabase
import com.glossgraph.android.data.WorkspaceRepository
import com.glossgraph.android.graph.*
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch

enum class GlossTab { Reader, MindMap, Cards, Library }

data class GlossUiState(
    val snapshot: WorkspaceSnapshot = WorkspaceSnapshot(),
    val activeTab: GlossTab = GlossTab.Reader,
    val activeDocId: String? = null,
    val currentPageIdx: Int = 0,
    val focusedAnchorId: String? = null,
    val jumpRequestSeq: Int = 0,
    val selectedNodeId: String? = null,
    val selectedCardId: String? = null,
    val showCardSheet: Boolean = false,
    val showBacklinks: Boolean = true,
    val showNotes: Boolean = true,
    val canUndo: Boolean = false,
    val canRedo: Boolean = false
) {
    val activeDocument: Document? get() = activeDocId?.let { snapshot.documents[it] }
    val linkIndex: LinkIndex get() = LinkIndex(snapshot.cardLinks.values)
}

class GlossViewModel(application: Application) : AndroidViewModel(application) {
    private val db = GlossGraphDatabase.open(application)
    private val repository = WorkspaceRepository(db.dao())
    private var engine = WorkspaceEngine()
    private var persistJob: Job? = null

    private val _uiState = MutableStateFlow(GlossUiState())
    val uiState: StateFlow<GlossUiState> = _uiState.asStateFlow()

    init {
        viewModelScope.launch {
            val loaded = repository.loadSnapshot()
            engine = WorkspaceEngine(loaded)
            if (loaded.documents.isEmpty()) {
                seedInitialWorkspace()
            } else {
                publish(activeDocId = loaded.documents.keys.firstOrNull())
            }
        }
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
        val (rootCard, rootNode) = engine.createTextExcerpt(
            docId = doc.id,
            pageIdx = 0,
            charStart = 0,
            charEnd = 84,
            quadPoints = listOf(NormQuad.fromRect(NormRect(0.08f, 0.18f, 0.84f, 0.09f))),
            style = AnnotationStyle.Highlight(AnnotationColor.Yellow),
            excerptText = "Normalized [0, 1] page coordinates keep source anchors invariant across desktop DPI and mobile screens.",
            noteMarkdown = "**核心原则**：所有摘录坐标归一化，跨设备零漂移。",
            mindMap = MindMapInsertSpec(parentId = null, x = 0f, y = 0f),
            nowMs = now
        )
        val pos = suggestChildPositionWithSizes(engine.snapshot, rootNode?.id)
        val (childCard, _) = engine.createTextExcerpt(
            docId = doc.id,
            pageIdx = 1,
            charStart = 120,
            charEnd = 210,
            quadPoints = listOf(NormQuad.fromRect(NormRect(0.08f, 0.34f, 0.84f, 0.11f))),
            style = AnnotationStyle.Highlight(AnnotationColor.Blue),
            excerptText = "O(1) bidirectional adjacency indices make backlink exploration instantaneous during deep reading.",
            noteMarkdown = "- 支持正链与反链双向跳转\n- 防环校验保证森林结构合法",
            mindMap = MindMapInsertSpec(parentId = rootNode?.id, x = pos.first, y = pos.second),
            nowMs = now + 10
        )
        engine.createCardLink(rootCard.id, childCard.id, "架构支撑", now + 20)
        publish(activeDocId = doc.id)
        scheduleDebouncedSave()
    }

    private fun publish(
        activeTab: GlossTab = _uiState.value.activeTab,
        activeDocId: String? = _uiState.value.activeDocId,
        currentPageIdx: Int = _uiState.value.currentPageIdx,
        focusedAnchorId: String? = _uiState.value.focusedAnchorId,
        jumpRequestSeq: Int = _uiState.value.jumpRequestSeq,
        selectedNodeId: String? = _uiState.value.selectedNodeId,
        selectedCardId: String? = _uiState.value.selectedCardId,
        showCardSheet: Boolean = _uiState.value.showCardSheet
    ) {
        _uiState.value = _uiState.value.copy(
            snapshot = engine.snapshot,
            activeTab = activeTab,
            activeDocId = activeDocId,
            currentPageIdx = currentPageIdx,
            focusedAnchorId = focusedAnchorId,
            jumpRequestSeq = jumpRequestSeq,
            selectedNodeId = selectedNodeId,
            selectedCardId = selectedCardId,
            showCardSheet = showCardSheet,
            canUndo = engine.canUndo,
            canRedo = engine.canRedo
        )
    }

    private fun scheduleDebouncedSave() {
        persistJob?.cancel()
        val snap = engine.snapshot
        persistJob = viewModelScope.launch {
            delay(300L)
            repository.saveSnapshot(snap)
        }
    }

    fun selectTab(tab: GlossTab) = publish(activeTab = tab)
    fun openDocument(docId: String) = publish(activeTab = GlossTab.Reader, activeDocId = docId, currentPageIdx = 0)
    fun openCardSheet(cardId: String) = publish(selectedCardId = cardId, showCardSheet = true)
    fun dismissCardSheet() = publish(showCardSheet = false)

    fun countCardsForDocument(docId: String): Int = engine.getCardsBoundToDocument(docId).size

    fun importDocumentFromUri(uri: Uri) {
        val resolver = getApplication<Application>().contentResolver
        var displayName = uri.lastPathSegment?.substringAfterLast('/') ?: "未命名文档.pdf"
        var fileSize = 0L
        runCatching {
            resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)
                ?.use { cursor ->
                    if (cursor.moveToFirst()) {
                        val nameIdx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                        val sizeIdx = cursor.getColumnIndex(OpenableColumns.SIZE)
                        if (nameIdx >= 0) cursor.getString(nameIdx)?.let { displayName = it }
                        if (sizeIdx >= 0) fileSize = cursor.getLong(sizeIdx)
                    }
                }
        }
        val ext = displayName.substringAfterLast('.', "")
        val format = DocumentFormat.fromExtension(ext) ?: DocumentFormat.Pdf
        val title = displayName.substringBeforeLast('.').ifBlank { displayName }
        val now = System.currentTimeMillis()
        val doc = Document(
            id = "doc-${UUID.randomUUID()}",
            title = title,
            filePath = uri.toString(),
            relativePath = displayName,
            format = format,
            pageCount = 1,
            fingerprint = DocumentFingerprint(fileSize, "import-$now"),
            createdAtMs = now
        )
        engine.registerDocument(doc)
        publish(
            activeTab = GlossTab.Reader,
            activeDocId = doc.id,
            currentPageIdx = 0,
            focusedAnchorId = null
        )
        scheduleDebouncedSave()
    }

    fun deleteDocument(docId: String, keepCards: Boolean) {
        engine.deleteDocument(docId = docId, keepCards = keepCards)
        val snap = engine.snapshot
        val cur = _uiState.value
        val nextActiveDocId = if (cur.activeDocId == docId) {
            snap.documents.keys.firstOrNull()
        } else {
            cur.activeDocId
        }
        val nextFocusedAnchorId = cur.focusedAnchorId?.takeIf { snap.anchors.containsKey(it) }
        val nextSelectedCardId = cur.selectedCardId?.takeIf { snap.cards.containsKey(it) }
        val nextSelectedNodeId = cur.selectedNodeId?.takeIf { snap.mindMapNodes.containsKey(it) }
        publish(
            activeDocId = nextActiveDocId,
            currentPageIdx = if (cur.activeDocId == docId) 0 else cur.currentPageIdx,
            focusedAnchorId = nextFocusedAnchorId,
            selectedCardId = nextSelectedCardId,
            selectedNodeId = nextSelectedNodeId,
            showCardSheet = cur.showCardSheet && nextSelectedCardId != null
        )
        scheduleDebouncedSave()
    }

    fun selectNode(nodeId: String) {
        val node = engine.snapshot.mindMapNodes[nodeId] ?: return
        publish(selectedNodeId = nodeId, selectedCardId = node.cardId, showCardSheet = true)
    }

    fun moveNode(nodeId: String, x: Float, y: Float) {
        engine.moveMindMapNode(nodeId, x, y, recordUndo = false)
        publish()
        scheduleDebouncedSave()
    }

    fun autoTidyLayout() {
        val positions = computeForestLayoutWithSizes(engine.snapshot)
        engine.applyLayoutPositions(positions)
        publish()
        scheduleDebouncedSave()
    }

    fun quickExcerptFromReader() {
        val docId = _uiState.value.activeDocId ?: return
        val parentId = _uiState.value.selectedNodeId ?: engine.snapshot.mindMapNodes.keys.firstOrNull()
        val (nx, ny) = suggestChildPositionWithSizes(engine.snapshot, parentId)
        val (card, node) = engine.createTextExcerpt(
            docId = docId,
            pageIdx = _uiState.value.currentPageIdx,
            charStart = 0,
            charEnd = 64,
            quadPoints = listOf(NormQuad.fromRect(NormRect(0.1f, 0.52f, 0.8f, 0.08f))),
            style = AnnotationStyle.Highlight(AnnotationColor.Green),
            excerptText = "新摘录卡片：来自第 ${_uiState.value.currentPageIdx + 1} 页的关键论述。",
            mindMap = MindMapInsertSpec(parentId = parentId, x = nx, y = ny)
        )
        publish(selectedNodeId = node?.id, selectedCardId = card.id)
        scheduleDebouncedSave()
    }

    fun updateCard(cardId: String, customTitle: String?, noteMarkdown: String, color: AnnotationColor?) {
        engine.updateCard(cardId = cardId, customTitle = customTitle, noteMarkdown = noteMarkdown, color = color)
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
        publish(
            activeTab = GlossTab.Reader,
            activeDocId = anchor.docId,
            currentPageIdx = anchor.pageIdx,
            focusedAnchorId = anchor.id,
            jumpRequestSeq = _uiState.value.jumpRequestSeq + 1,
            showCardSheet = false
        )
    }

    fun deleteCardPermanently(cardId: String) {
        engine.deleteCardPermanently(cardId)
        publish(selectedCardId = null, selectedNodeId = null, showCardSheet = false)
        scheduleDebouncedSave()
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
}
