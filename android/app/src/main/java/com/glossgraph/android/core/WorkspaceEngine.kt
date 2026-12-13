package com.glossgraph.android.core

import java.util.UUID

sealed class CoreException(message: String) : IllegalStateException(message) {
    class DocumentNotFound(id: String) : CoreException("Document not found: $id")
    class CardNotFound(id: String) : CoreException("Card not found: $id")
    class NodeNotFound(id: String) : CoreException("MindMapNode not found: $id")
    class CycleDetected : CoreException("Reparenting mind map node would create a cycle")
    class SelfLinkNotAllowed(id: String) : CoreException("Card cannot link to itself: $id")
    class DuplicateLink(src: String, dst: String) : CoreException("Duplicate link $src -> $dst")
    class CannotMergeSameNode(id: String) : CoreException("Cannot merge node into itself: $id")
}

data class MindMapInsertSpec(
    val parentId: String? = null,
    val x: Float,
    val y: Float
)

data class DeleteDocumentResult(
    val affectedCardIds: List<String>,
    val removedCardIds: List<String>
)

/**
 * Pure Kotlin single-source-of-truth workspace engine mirroring `gloss-core::WorkspaceState`.
 * Maintains atomic Undo/Redo history and graph invariants (DAG acyclic forest, unique card links).
 */
class WorkspaceEngine(initial: WorkspaceSnapshot = WorkspaceSnapshot()) {
    private var current: WorkspaceSnapshot = initial
    private val undoStack = ArrayDeque<WorkspaceSnapshot>()
    private val redoStack = ArrayDeque<WorkspaceSnapshot>()

    val snapshot: WorkspaceSnapshot get() = current
    val canUndo: Boolean get() = undoStack.isNotEmpty()
    val canRedo: Boolean get() = redoStack.isNotEmpty()

    private fun pushHistory(next: WorkspaceSnapshot, recordUndo: Boolean = true): WorkspaceSnapshot {
        if (recordUndo) {
            undoStack.addLast(current)
            if (undoStack.size > 100) undoStack.removeFirst()
            redoStack.clear()
        }
        current = next
        return current
    }

    fun undo(): Boolean {
        if (undoStack.isEmpty()) return false
        redoStack.addLast(current)
        current = undoStack.removeLast()
        return true
    }

    fun redo(): Boolean {
        if (redoStack.isEmpty()) return false
        undoStack.addLast(current)
        current = redoStack.removeLast()
        return true
    }

    fun registerDocument(doc: Document): WorkspaceSnapshot {
        val nextDocs = current.documents.toMutableMap().apply { put(doc.id, doc) }
        return pushHistory(current.copy(documents = nextDocs), recordUndo = false)
    }

    fun getCardsBoundToDocument(docId: String): List<Card> {
        val docAnchorIds = current.anchors.values
            .filter { it.docId == docId }
            .map { it.id }
            .toSet()
        if (docAnchorIds.isEmpty()) return emptyList()
        return current.cards.values
            .filter { card -> card.allAnchorIds().any { it in docAnchorIds } }
            .sortedBy { it.seqNo }
    }

    fun deleteDocument(
        docId: String,
        keepCards: Boolean,
        nowMs: Long = System.currentTimeMillis()
    ): DeleteDocumentResult {
        if (!current.documents.containsKey(docId)) {
            return DeleteDocumentResult(emptyList(), emptyList())
        }
        val removedAnchorIds = current.anchors.values
            .filter { it.docId == docId }
            .map { it.id }
            .toSet()

        val nextDocs = current.documents.toMutableMap().apply { remove(docId) }
        val nextAnchors = current.anchors.filterKeys { it !in removedAnchorIds }.toMutableMap()
        val nextCards = current.cards.toMutableMap()
        val nextNodes = current.mindMapNodes.toMutableMap()
        var nextLinks = current.cardLinks

        val affectedCardIds = mutableListOf<String>()
        val removedCardIds = mutableListOf<String>()

        for ((cid, card) in current.cards) {
            val allIds = card.allAnchorIds()
            val hasRemovedAnchor = allIds.any { it in removedAnchorIds }
            if (!hasRemovedAnchor) continue
            affectedCardIds.add(cid)

            val survivingAnchors = allIds.filter { it !in removedAnchorIds }
            if (keepCards || survivingAnchors.isNotEmpty()) {
                nextCards[cid] = card.copy(
                    anchorId = survivingAnchors.firstOrNull(),
                    extraAnchorIds = if (survivingAnchors.size > 1) survivingAnchors.drop(1) else emptyList(),
                    updatedAtMs = nowMs
                )
            } else {
                removedCardIds.add(cid)
                nextCards.remove(cid)
                val cardNodeIds = nextNodes.values.filter { it.cardId == cid }.map { it.id }
                for (nid in cardNodeIds) {
                    val parentId = nextNodes[nid]?.parentId
                    nextNodes.remove(nid)
                    for ((childId, child) in nextNodes.entries.toList()) {
                        if (child.parentId == nid) {
                            nextNodes[childId] = child.copy(parentId = parentId)
                        }
                    }
                }
            }
        }

        if (removedCardIds.isNotEmpty()) {
            val removedSet = removedCardIds.toSet()
            nextLinks = nextLinks.filterValues {
                it.sourceId !in removedSet && it.targetId !in removedSet
            }
        }

        pushHistory(
            current.copy(
                documents = nextDocs,
                anchors = nextAnchors,
                cards = nextCards,
                mindMapNodes = nextNodes,
                cardLinks = nextLinks
            )
        )
        return DeleteDocumentResult(affectedCardIds = affectedCardIds, removedCardIds = removedCardIds)
    }

    fun createTextExcerpt(
        docId: String,
        pageIdx: Int,
        charStart: Int,
        charEnd: Int,
        quadPoints: List<NormQuad>,
        style: AnnotationStyle,
        excerptText: String,
        noteMarkdown: String = "",
        mindMap: MindMapInsertSpec? = null,
        nowMs: Long = System.currentTimeMillis()
    ): Pair<Card, MindMapNode?> {
        val doc = current.documents[docId] ?: throw CoreException.DocumentNotFound(docId)
        require(pageIdx in 0 until maxOf(1, doc.pageCount)) { "Invalid page index $pageIdx" }
        require(quadPoints.isNotEmpty()) { "Text excerpt must have at least one quad" }

        val anchorId = UUID.randomUUID().toString()
        val cardId = UUID.randomUUID().toString()
        val seqNo = current.nextCardSeqNo

        val anchor = Anchor(
            id = anchorId,
            docId = docId,
            pageIdx = pageIdx,
            payload = AnchorPayload.Text(charStart, charEnd, quadPoints, style),
            createdAtMs = nowMs
        )
        val card = Card(
            id = cardId,
            seqNo = seqNo,
            anchorId = anchorId,
            color = style.color,
            excerptText = excerptText,
            noteMarkdown = noteMarkdown,
            createdAtMs = nowMs,
            updatedAtMs = nowMs
        )

        val nextAnchors = current.anchors.toMutableMap().apply { put(anchorId, anchor) }
        val nextCards = current.cards.toMutableMap().apply { put(cardId, card) }
        val nextNodes = current.mindMapNodes.toMutableMap()
        var createdNode: MindMapNode? = null

        if (mindMap != null) {
            val siblingCount = nextNodes.values.count { it.parentId == mindMap.parentId }
            val node = MindMapNode(
                id = UUID.randomUUID().toString(),
                cardId = cardId,
                parentId = mindMap.parentId,
                x = mindMap.x,
                y = mindMap.y,
                orderIndex = siblingCount
            )
            nextNodes[node.id] = node
            createdNode = node
        }

        pushHistory(
            current.copy(
                anchors = nextAnchors,
                cards = nextCards,
                mindMapNodes = nextNodes,
                nextCardSeqNo = seqNo + 1L
            )
        )
        return card to createdNode
    }

    fun createRegionExcerpt(
        docId: String,
        pageIdx: Int,
        normRect: NormRect,
        imageBlobHash: String,
        caption: String = "",
        color: AnnotationColor = AnnotationColor.Blue,
        noteMarkdown: String = "",
        mindMap: MindMapInsertSpec? = null,
        nowMs: Long = System.currentTimeMillis()
    ): Pair<Card, MindMapNode?> {
        if (!current.documents.containsKey(docId)) throw CoreException.DocumentNotFound(docId)
        require(imageBlobHash.isNotBlank()) { "Region image blob hash cannot be empty" }

        val anchorId = UUID.randomUUID().toString()
        val cardId = UUID.randomUUID().toString()
        val seqNo = current.nextCardSeqNo

        val anchor = Anchor(
            id = anchorId,
            docId = docId,
            pageIdx = pageIdx,
            payload = AnchorPayload.Region(normRect, imageBlobHash, color),
            createdAtMs = nowMs
        )
        val card = Card(
            id = cardId,
            seqNo = seqNo,
            anchorId = anchorId,
            color = color,
            excerptText = caption,
            noteMarkdown = noteMarkdown,
            createdAtMs = nowMs,
            updatedAtMs = nowMs
        )

        val nextAnchors = current.anchors.toMutableMap().apply { put(anchorId, anchor) }
        val nextCards = current.cards.toMutableMap().apply { put(cardId, card) }
        val nextNodes = current.mindMapNodes.toMutableMap()
        var createdNode: MindMapNode? = null

        if (mindMap != null) {
            val siblingCount = nextNodes.values.count { it.parentId == mindMap.parentId }
            val node = MindMapNode(
                id = UUID.randomUUID().toString(),
                cardId = cardId,
                parentId = mindMap.parentId,
                x = mindMap.x,
                y = mindMap.y,
                orderIndex = siblingCount
            )
            nextNodes[node.id] = node
            createdNode = node
        }

        pushHistory(
            current.copy(
                anchors = nextAnchors,
                cards = nextCards,
                mindMapNodes = nextNodes,
                nextCardSeqNo = seqNo + 1L
            )
        )
        return card to createdNode
    }

    /**
     * Updates a Region anchor's normalized bounds and optionally its versioned `imageBlobHash`.
     * Returns the previous `(NormRect, imageBlobHash)` pair so callers can roll back on disk/DB error.
     */
    fun updateRegionAnchor(
        anchorId: String,
        normRect: NormRect,
        imageBlobHash: String? = null,
        recordUndo: Boolean = true
    ): Pair<NormRect, String> {
        val existing = current.anchors[anchorId] ?: throw CoreException.CardNotFound(anchorId)
        val payload = existing.payload as? AnchorPayload.Region
            ?: throw IllegalArgumentException("Anchor $anchorId is not a Region anchor")
        val nextPayload = payload.copy(
            normRect = normRect,
            imageBlobHash = imageBlobHash?.takeIf { it.isNotBlank() } ?: payload.imageBlobHash
        )
        val nextAnchors = current.anchors.toMutableMap().apply {
            put(anchorId, existing.copy(payload = nextPayload))
        }
        pushHistory(current.copy(anchors = nextAnchors), recordUndo = recordUndo)
        return payload.normRect to payload.imageBlobHash
    }

    fun updateCard(
        cardId: String,
        customTitle: String? = current.cards[cardId]?.customTitle,
        noteMarkdown: String = current.cards[cardId]?.noteMarkdown ?: "",
        color: AnnotationColor? = current.cards[cardId]?.color,
        tags: List<String> = current.cards[cardId]?.tags ?: emptyList(),
        nowMs: Long = System.currentTimeMillis()
    ) {
        val existing = current.cards[cardId] ?: throw CoreException.CardNotFound(cardId)
        val updatedCard = existing.copy(
            customTitle = customTitle?.trim()?.takeIf { it.isNotEmpty() },
            noteMarkdown = noteMarkdown,
            color = color,
            tags = tags.map { it.trim() }.filter { it.isNotEmpty() }.distinct(),
            updatedAtMs = nowMs
        )
        val nextCards = current.cards.toMutableMap().apply { put(cardId, updatedCard) }
        val nextAnchors = current.anchors.toMutableMap()
        if (color != null) {
            for (aid in updatedCard.allAnchorIds()) {
                val anchor = nextAnchors[aid] ?: continue
                val syncedPayload = when (val p = anchor.payload) {
                    is AnchorPayload.Text -> p.copy(style = p.style.withColor(color))
                    is AnchorPayload.Region -> p.copy(color = color)
                }
                nextAnchors[aid] = anchor.copy(payload = syncedPayload)
            }
        }
        pushHistory(current.copy(cards = nextCards, anchors = nextAnchors))
    }

    fun reparentMindMapNode(nodeId: String, newParentId: String?) {
        moveNode(nodeId = nodeId, newParentId = newParentId, targetIndex = null)
    }

    fun moveNode(
        nodeId: String,
        newParentId: String?,
        targetIndex: Int? = null,
        showNotes: Boolean = true
    ): RelationMutationResult {
        val result = MindMapRelationOps.moveNode(
            snapshot = current,
            nodeId = nodeId,
            newParentId = newParentId,
            targetIndex = targetIndex,
            showNotes = showNotes
        )
        pushHistory(result.nextSnapshot)
        return result
    }

    fun moveSiblingStep(
        nodeId: String,
        delta: Int,
        showNotes: Boolean = true
    ): RelationMutationResult? {
        val result = MindMapRelationOps.moveSiblingStep(current, nodeId, delta, showNotes) ?: return null
        pushHistory(result.nextSnapshot)
        return result
    }

    fun detachNode(nodeId: String, showNotes: Boolean = true): RelationMutationResult {
        val result = MindMapRelationOps.detachNode(current, nodeId, showNotes)
        pushHistory(result.nextSnapshot)
        return result
    }

    fun indentNode(nodeId: String, showNotes: Boolean = true): RelationMutationResult? {
        val result = MindMapRelationOps.indentNode(current, nodeId, showNotes) ?: return null
        pushHistory(result.nextSnapshot)
        return result
    }

    fun outdentNode(nodeId: String, showNotes: Boolean = true): RelationMutationResult? {
        val result = MindMapRelationOps.outdentNode(current, nodeId, showNotes) ?: return null
        pushHistory(result.nextSnapshot)
        return result
    }

    fun groupNodes(
        nodeIds: Collection<String>,
        groupTitle: String? = "分组主题",
        nowMs: Long = System.currentTimeMillis(),
        showNotes: Boolean = true
    ): RelationMutationResult? {
        val result = MindMapRelationOps.groupNodes(current, nodeIds, groupTitle, nowMs, showNotes)
            ?: return null
        pushHistory(result.nextSnapshot)
        return result
    }

    fun batchMoveNodes(
        nodeIds: Collection<String>,
        newParentId: String?,
        targetIndex: Int? = null,
        showNotes: Boolean = true
    ): RelationMutationResult? {
        val result = MindMapRelationOps.batchMoveNodes(current, nodeIds, newParentId, targetIndex, showNotes)
            ?: return null
        pushHistory(result.nextSnapshot)
        return result
    }

    fun moveMindMapNode(nodeId: String, x: Float, y: Float, recordUndo: Boolean = true) {
        val node = current.mindMapNodes[nodeId] ?: throw CoreException.NodeNotFound(nodeId)
        val nextNodes = current.mindMapNodes.toMutableMap().apply {
            put(nodeId, node.copy(x = x, y = y))
        }
        pushHistory(current.copy(mindMapNodes = nextNodes), recordUndo = recordUndo)
    }

    fun applyLayoutPositions(positions: List<Triple<String, Float, Float>>, silent: Boolean = false) {
        val nextNodes = current.mindMapNodes.toMutableMap()
        for ((id, x, y) in positions) {
            val existing = nextNodes[id] ?: continue
            nextNodes[id] = existing.copy(x = x, y = y)
        }
        pushHistory(current.copy(mindMapNodes = nextNodes), recordUndo = !silent)
    }

    fun toggleCollapse(nodeId: String) {
        val node = current.mindMapNodes[nodeId] ?: throw CoreException.NodeNotFound(nodeId)
        val nextNodes = current.mindMapNodes.toMutableMap().apply {
            put(nodeId, node.copy(collapsed = !node.collapsed))
        }
        pushHistory(current.copy(mindMapNodes = nextNodes))
    }

    fun removeMindMapNode(nodeId: String) {
        val node = current.mindMapNodes[nodeId] ?: throw CoreException.NodeNotFound(nodeId)
        val nextNodes = current.mindMapNodes.toMutableMap()
        nextNodes.remove(nodeId)
        for ((cid, child) in nextNodes.entries.toList()) {
            if (child.parentId == nodeId) {
                nextNodes[cid] = child.copy(parentId = node.parentId)
            }
        }
        pushHistory(current.copy(mindMapNodes = nextNodes))
    }

    fun deleteCardPermanently(cardId: String): List<String> {
        val card = current.cards[cardId] ?: throw CoreException.CardNotFound(cardId)
        val nextCards = current.cards.toMutableMap().apply { remove(cardId) }
        val nextNodes = current.mindMapNodes.toMutableMap()
        val removedNodeIds = nextNodes.values.filter { it.cardId == cardId }.map { it.id }.toSet()
        for (nid in removedNodeIds) {
            val parentId = nextNodes[nid]?.parentId
            nextNodes.remove(nid)
            for ((cid, child) in nextNodes.entries.toList()) {
                if (child.parentId == nid) {
                    nextNodes[cid] = child.copy(parentId = parentId)
                }
            }
        }
        val nextLinks = current.cardLinks.filterValues { it.sourceId != cardId && it.targetId != cardId }
        val referencedAnchors = nextCards.values.flatMap { it.allAnchorIds() }.toSet()
        val nextAnchors = current.anchors.toMutableMap()
        val removedRegionHashes = mutableListOf<String>()
        for (aid in card.allAnchorIds()) {
            if (aid !in referencedAnchors) {
                val removed = nextAnchors.remove(aid)
                val region = removed?.payload as? AnchorPayload.Region
                if (region != null && region.imageBlobHash.isNotBlank()) {
                    removedRegionHashes.add(region.imageBlobHash)
                }
            }
        }
        // Only mark hashes as deletable if no remaining anchor still references them
        val stillReferencedHashes = nextAnchors.values
            .mapNotNull { (it.payload as? AnchorPayload.Region)?.imageBlobHash }
            .toSet()
        val deletableHashes = removedRegionHashes.filter { it !in stillReferencedHashes }.distinct()

        pushHistory(
            current.copy(
                cards = nextCards,
                mindMapNodes = nextNodes,
                cardLinks = nextLinks,
                anchors = nextAnchors
            )
        )
        return deletableHashes
    }

    fun mergeCards(sourceNodeId: String, targetNodeId: String, nowMs: Long = System.currentTimeMillis()) {
        if (sourceNodeId == targetNodeId) throw CoreException.CannotMergeSameNode(sourceNodeId)
        val srcNode = current.mindMapNodes[sourceNodeId] ?: throw CoreException.NodeNotFound(sourceNodeId)
        val dstNode = current.mindMapNodes[targetNodeId] ?: throw CoreException.NodeNotFound(targetNodeId)
        if (srcNode.cardId == dstNode.cardId) throw CoreException.CannotMergeSameNode(sourceNodeId)

        val srcCard = current.cards[srcNode.cardId] ?: throw CoreException.CardNotFound(srcNode.cardId)
        val dstCard = current.cards[dstNode.cardId] ?: throw CoreException.CardNotFound(dstNode.cardId)

        val mergedAnchors = (dstCard.allAnchorIds() + srcCard.allAnchorIds()).distinct()
        val primaryAnchor = mergedAnchors.firstOrNull()
        val extraAnchors = if (mergedAnchors.size > 1) mergedAnchors.drop(1) else emptyList()
        val mergedExcerpt = listOf(dstCard.excerptText, srcCard.excerptText)
            .filter { it.isNotBlank() }
            .joinToString("\n\n")
        val mergedNote = listOf(dstCard.noteMarkdown, srcCard.noteMarkdown)
            .filter { it.isNotBlank() }
            .joinToString("\n\n---\n\n")

        val updatedDst = dstCard.copy(
            anchorId = primaryAnchor,
            extraAnchorIds = extraAnchors,
            excerptText = mergedExcerpt,
            noteMarkdown = mergedNote,
            tags = (dstCard.tags + srcCard.tags).distinct(),
            updatedAtMs = nowMs
        )

        val nextCards = current.cards.toMutableMap().apply {
            put(dstCard.id, updatedDst)
            remove(srcCard.id)
        }
        val nextNodes = current.mindMapNodes.toMutableMap().apply {
            remove(sourceNodeId)
            for ((cid, child) in entries.toList()) {
                if (child.parentId == sourceNodeId) {
                    put(cid, child.copy(parentId = targetNodeId))
                }
            }
        }
        val nextLinks = current.cardLinks.filterValues {
            it.sourceId != srcCard.id && it.targetId != srcCard.id
        }
        pushHistory(current.copy(cards = nextCards, mindMapNodes = nextNodes, cardLinks = nextLinks))
    }

    fun createCardLink(
        sourceId: String,
        targetId: String,
        label: String? = null,
        nowMs: Long = System.currentTimeMillis()
    ): CardLink {
        if (sourceId == targetId) throw CoreException.SelfLinkNotAllowed(sourceId)
        if (!current.cards.containsKey(sourceId)) throw CoreException.CardNotFound(sourceId)
        if (!current.cards.containsKey(targetId)) throw CoreException.CardNotFound(targetId)
        if (current.cardLinks.values.any { it.sourceId == sourceId && it.targetId == targetId }) {
            throw CoreException.DuplicateLink(sourceId, targetId)
        }
        val link = CardLink(
            id = UUID.randomUUID().toString(),
            sourceId = sourceId,
            targetId = targetId,
            label = label?.trim()?.takeIf { it.isNotEmpty() },
            createdAtMs = nowMs
        )
        val nextLinks = current.cardLinks.toMutableMap().apply { put(link.id, link) }
        pushHistory(current.copy(cardLinks = nextLinks))
        return link
    }

    fun removeCardLink(linkId: String) {
        val nextLinks = current.cardLinks.toMutableMap().apply { remove(linkId) }
        pushHistory(current.copy(cardLinks = nextLinks))
    }
}
