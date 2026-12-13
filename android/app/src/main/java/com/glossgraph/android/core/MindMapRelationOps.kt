package com.glossgraph.android.core

import com.glossgraph.android.graph.computeForestLayoutWithSizes
import com.glossgraph.android.graph.estimateNodeSizeForRegionCard
import java.util.UUID

/**
 * Snapshot of a node's structural relation fields before a mutation, enabling
 * lossless Undo verification and debugging.
 */
data class NodeRelationSnapshot(
    val nodeId: String,
    val oldParentId: String?,
    val oldOrderIndex: Int,
    val oldCollapsed: Boolean
)

/**
 * Atomic undoable command record for any single-node or batch MindMap relation mutation.
 */
data class MindMapRelationCommand(
    val label: String,
    val beforeNodes: List<NodeRelationSnapshot>,
    val targetParentId: String?,
    val targetWasCollapsed: Boolean = false,
    val createdGroupCardId: String? = null,
    val createdGroupNodeId: String? = null
)

/**
 * Result emitted by pure relation operations so ViewModel & Room DAO can persist
 * ONLY affected `mindmap_nodes` (and optional created group card) in a single SQLite WAL tx.
 */
data class RelationMutationResult(
    val nextSnapshot: WorkspaceSnapshot,
    val affectedNodeIds: List<String>,
    val expandedParentId: String? = null,
    val createdGroupCard: Card? = null,
    val createdGroupNode: MindMapNode? = null,
    val command: MindMapRelationCommand
)

/**
 * Pure DAG MindMap relation engine:
 * - `moveNode(snapshot, nodeId, newParentId, targetIndex)`
 * - `detachNode(snapshot, nodeId)`
 * - `indentNode(snapshot, nodeId)`
 * - `outdentNode(snapshot, nodeId)`
 * - `groupNodes(snapshot, nodeIds)`
 * - `batchMoveNodes(snapshot, nodeIds, newParentId, targetIndex)`
 * - `batchDetachNodes(snapshot, nodeIds)`
 *
 * All operations validate DAG acyclicity along the ancestor chain, keep `orderIndex`
 * contiguous (`0..n-1`) per sibling group, auto-expand collapsed target parents,
 * and incrementally reflow affected layout coordinates.
 */
object MindMapRelationOps {

    fun orderedSiblings(
        nodes: Map<String, MindMapNode>,
        parentId: String?
    ): List<MindMapNode> = nodes.values
        .filter { it.parentId == parentId }
        .sortedWith(compareBy<MindMapNode>({ it.orderIndex }, { it.id }))

    /**
     * Collects `rootNodeIds` plus all of their descendants.
     * Used both for DAG cycle checks and `ReparentPicking` UI grey-out (`~25%` alpha).
     */
    fun collectSubtreeNodeIds(
        nodes: Map<String, MindMapNode>,
        rootNodeIds: Collection<String>
    ): Set<String> {
        val childrenByParent = mutableMapOf<String, MutableList<String>>()
        for (n in nodes.values) {
            val pid = n.parentId ?: continue
            childrenByParent.getOrPut(pid) { mutableListOf() }.add(n.id)
        }
        val visited = LinkedHashSet<String>()
        val queue = ArrayDeque<String>()
        for (rid in rootNodeIds) {
            if (nodes.containsKey(rid) && visited.add(rid)) {
                queue.addLast(rid)
            }
        }
        while (queue.isNotEmpty()) {
            val cur = queue.removeFirst()
            for (cid in childrenByParent[cur].orEmpty()) {
                if (visited.add(cid)) {
                    queue.addLast(cid)
                }
            }
        }
        return visited
    }

    /**
     * Walks the ancestor chain from `newParentId` upward; returns true if `movingNodeId`
     * is equal to `newParentId` or any ancestor of `newParentId` (preventing cycles).
     */
    fun wouldCreateCycle(
        nodes: Map<String, MindMapNode>,
        movingNodeId: String,
        newParentId: String?
    ): Boolean {
        if (newParentId == null) return false
        var cursor: String? = newParentId
        val visited = HashSet<String>()
        while (cursor != null && visited.add(cursor)) {
            if (cursor == movingNodeId) return true
            cursor = nodes[cursor]?.parentId
        }
        return false
    }

    fun canMoveUp(snapshot: WorkspaceSnapshot, nodeId: String): Boolean {
        val node = snapshot.mindMapNodes[nodeId] ?: return false
        val siblings = orderedSiblings(snapshot.mindMapNodes, node.parentId)
        return siblings.indexOfFirst { it.id == nodeId } > 0
    }

    fun canMoveDown(snapshot: WorkspaceSnapshot, nodeId: String): Boolean {
        val node = snapshot.mindMapNodes[nodeId] ?: return false
        val siblings = orderedSiblings(snapshot.mindMapNodes, node.parentId)
        val idx = siblings.indexOfFirst { it.id == nodeId }
        return idx >= 0 && idx < siblings.lastIndex
    }

    fun canIndent(snapshot: WorkspaceSnapshot, nodeId: String): Boolean = canMoveUp(snapshot, nodeId)

    fun canOutdent(snapshot: WorkspaceSnapshot, nodeId: String): Boolean =
        snapshot.mindMapNodes[nodeId]?.parentId != null

    fun canDetach(snapshot: WorkspaceSnapshot, nodeId: String): Boolean =
        snapshot.mindMapNodes[nodeId]?.parentId != null

    fun moveNode(
        snapshot: WorkspaceSnapshot,
        nodeId: String,
        newParentId: String?,
        targetIndex: Int? = null,
        showNotes: Boolean = true
    ): RelationMutationResult {
        val moving = snapshot.mindMapNodes[nodeId] ?: throw CoreException.NodeNotFound(nodeId)
        if (newParentId != null) {
            if (!snapshot.mindMapNodes.containsKey(newParentId)) {
                throw CoreException.NodeNotFound(newParentId)
            }
            if (wouldCreateCycle(snapshot.mindMapNodes, nodeId, newParentId)) {
                throw CoreException.CycleDetected()
            }
        }

        val oldParentId = moving.parentId
        val nextNodes = snapshot.mindMapNodes.toMutableMap()
        val affected = LinkedHashSet<String>()
        val beforeSnapshots = mutableListOf<NodeRelationSnapshot>()

        fun recordBefore(n: MindMapNode) {
            if (beforeSnapshots.none { it.nodeId == n.id }) {
                beforeSnapshots.add(
                    NodeRelationSnapshot(
                        nodeId = n.id,
                        oldParentId = n.parentId,
                        oldOrderIndex = n.orderIndex,
                        oldCollapsed = n.collapsed
                    )
                )
            }
        }

        recordBefore(moving)

        // Auto-expand collapsed target parent
        var expandedParentId: String? = null
        var targetWasCollapsed = false
        if (newParentId != null) {
            val targetParent = nextNodes[newParentId]!!
            if (targetParent.collapsed) {
                recordBefore(targetParent)
                targetWasCollapsed = true
                expandedParentId = newParentId
                nextNodes[newParentId] = targetParent.copy(collapsed = false)
                affected.add(newParentId)
            }
        }

        if (oldParentId == newParentId) {
            val siblingsWithoutMoving = orderedSiblings(nextNodes, oldParentId).filter { it.id != nodeId }
            val clampedIdx = (targetIndex ?: siblingsWithoutMoving.size).coerceIn(0, siblingsWithoutMoving.size)
            val reordered = siblingsWithoutMoving.toMutableList()
            reordered.add(clampedIdx, moving)
            reordered.forEachIndexed { idx, sib ->
                recordBefore(sib)
                val updated = nextNodes[sib.id]!!.copy(parentId = newParentId, orderIndex = idx)
                nextNodes[sib.id] = updated
                affected.add(sib.id)
            }
        } else {
            // Compact old sibling group
            val oldSiblings = orderedSiblings(nextNodes, oldParentId).filter { it.id != nodeId }
            oldSiblings.forEachIndexed { idx, sib ->
                recordBefore(sib)
                nextNodes[sib.id] = nextNodes[sib.id]!!.copy(orderIndex = idx)
                affected.add(sib.id)
            }

            // Insert into new sibling group at clamped targetIndex
            val newSiblings = orderedSiblings(nextNodes, newParentId).filter { it.id != nodeId }.toMutableList()
            val clampedIdx = (targetIndex ?: newSiblings.size).coerceIn(0, newSiblings.size)
            newSiblings.add(clampedIdx, moving.copy(parentId = newParentId))
            newSiblings.forEachIndexed { idx, sib ->
                recordBefore(sib)
                nextNodes[sib.id] = nextNodes[sib.id]!!.copy(parentId = newParentId, orderIndex = idx)
                affected.add(sib.id)
            }
        }

        val reflowed = reflowAfterRelationMutation(snapshot.copy(mindMapNodes = nextNodes), showNotes)
        for ((nid, node) in reflowed.mindMapNodes) {
            val old = snapshot.mindMapNodes[nid]
            if (old == null || old.x != node.x || old.y != node.y || old.parentId != node.parentId ||
                old.orderIndex != node.orderIndex || old.collapsed != node.collapsed
            ) {
                affected.add(nid)
            }
        }

        return RelationMutationResult(
            nextSnapshot = reflowed,
            affectedNodeIds = affected.toList(),
            expandedParentId = expandedParentId,
            command = MindMapRelationCommand(
                label = if (newParentId == null) "设为独立根节点" else "调整节点关系",
                beforeNodes = beforeSnapshots,
                targetParentId = newParentId,
                targetWasCollapsed = targetWasCollapsed
            )
        )
    }

    fun moveSiblingStep(
        snapshot: WorkspaceSnapshot,
        nodeId: String,
        delta: Int,
        showNotes: Boolean = true
    ): RelationMutationResult? {
        val node = snapshot.mindMapNodes[nodeId] ?: throw CoreException.NodeNotFound(nodeId)
        val siblings = orderedSiblings(snapshot.mindMapNodes, node.parentId)
        val curIdx = siblings.indexOfFirst { it.id == nodeId }
        if (curIdx < 0) return null
        val targetIdx = (curIdx + delta).coerceIn(0, siblings.lastIndex)
        if (targetIdx == curIdx) return null
        return moveNode(snapshot, nodeId, node.parentId, targetIdx, showNotes)
    }

    fun detachNode(
        snapshot: WorkspaceSnapshot,
        nodeId: String,
        showNotes: Boolean = true
    ): RelationMutationResult {
        val rootCount = snapshot.mindMapNodes.values.count { it.parentId == null && it.id != nodeId }
        return moveNode(
            snapshot = snapshot,
            nodeId = nodeId,
            newParentId = null,
            targetIndex = rootCount,
            showNotes = showNotes
        )
    }

    /**
     * Demotes `nodeId` to become the last child of its immediately preceding sibling.
     * Returns null when `nodeId` is already the first sibling (safe no-op).
     */
    fun indentNode(
        snapshot: WorkspaceSnapshot,
        nodeId: String,
        showNotes: Boolean = true
    ): RelationMutationResult? {
        val node = snapshot.mindMapNodes[nodeId] ?: throw CoreException.NodeNotFound(nodeId)
        val siblings = orderedSiblings(snapshot.mindMapNodes, node.parentId)
        val curIdx = siblings.indexOfFirst { it.id == nodeId }
        if (curIdx <= 0) return null
        val prevSibling = siblings[curIdx - 1]
        val prevChildrenCount = orderedSiblings(snapshot.mindMapNodes, prevSibling.id).size
        return moveNode(
            snapshot = snapshot,
            nodeId = nodeId,
            newParentId = prevSibling.id,
            targetIndex = prevChildrenCount,
            showNotes = showNotes
        )
    }

    /**
     * Promotes `nodeId` to become the next sibling immediately following its current parent.
     * Returns null when `nodeId` is already a root node (safe no-op).
     */
    fun outdentNode(
        snapshot: WorkspaceSnapshot,
        nodeId: String,
        showNotes: Boolean = true
    ): RelationMutationResult? {
        val node = snapshot.mindMapNodes[nodeId] ?: throw CoreException.NodeNotFound(nodeId)
        val parentId = node.parentId ?: return null
        val parent = snapshot.mindMapNodes[parentId] ?: return null
        val grandParentId = parent.parentId
        val parentSiblings = orderedSiblings(snapshot.mindMapNodes, grandParentId)
        val parentIdx = parentSiblings.indexOfFirst { it.id == parentId }.coerceAtLeast(0)
        return moveNode(
            snapshot = snapshot,
            nodeId = nodeId,
            newParentId = grandParentId,
            targetIndex = parentIdx + 1,
            showNotes = showNotes
        )
    }

    /**
     * Creates a new parent group card/node and reparents all top-level selected `nodeIds`
     * under it in one atomic transaction & single Undo step.
     */
    fun groupNodes(
        snapshot: WorkspaceSnapshot,
        nodeIds: Collection<String>,
        groupTitle: String? = "分组主题",
        nowMs: Long = System.currentTimeMillis(),
        showNotes: Boolean = true
    ): RelationMutationResult? {
        val validIds = nodeIds.filter { snapshot.mindMapNodes.containsKey(it) }.distinct()
        if (validIds.isEmpty()) return null

        // Filter out descendants whose ancestor is already in the selection
        val selectedSet = validIds.toSet()
        val topLevelIds = validIds.filter { nid ->
            var cursor = snapshot.mindMapNodes[nid]?.parentId
            var ancestorSelected = false
            val seen = HashSet<String>()
            while (cursor != null && seen.add(cursor)) {
                if (cursor in selectedSet) {
                    ancestorSelected = true
                    break
                }
                cursor = snapshot.mindMapNodes[cursor]?.parentId
            }
            !ancestorSelected
        }
        if (topLevelIds.isEmpty()) return null

        val firstNode = snapshot.mindMapNodes[topLevelIds.first()]!!
        val targetParentId = firstNode.parentId
        val siblingsAtTarget = orderedSiblings(snapshot.mindMapNodes, targetParentId)
        val insertIndex = siblingsAtTarget.indexOfFirst { it.id == firstNode.id }.coerceAtLeast(0)

        val seqNo = snapshot.nextCardSeqNo
        val groupCardId = UUID.randomUUID().toString()
        val groupNodeId = UUID.randomUUID().toString()
        val groupCard = Card(
            id = groupCardId,
            seqNo = seqNo,
            anchorId = null,
            extraAnchorIds = emptyList(),
            customTitle = groupTitle?.trim()?.takeIf { it.isNotEmpty() },
            color = firstNode.cardId.let { snapshot.cards[it]?.color } ?: AnnotationColor.Blue,
            excerptText = "",
            noteMarkdown = "",
            tags = listOf("分组"),
            createdAtMs = nowMs,
            updatedAtMs = nowMs
        )
        val groupNode = MindMapNode(
            id = groupNodeId,
            cardId = groupCardId,
            parentId = targetParentId,
            x = firstNode.x,
            y = firstNode.y,
            collapsed = false,
            orderIndex = insertIndex
        )

        val beforeSnapshots = topLevelIds.mapNotNull { nid ->
            snapshot.mindMapNodes[nid]?.let {
                NodeRelationSnapshot(it.id, it.parentId, it.orderIndex, it.collapsed)
            }
        }

        val nextCards = snapshot.cards.toMutableMap().apply { put(groupCardId, groupCard) }
        val nextNodes = snapshot.mindMapNodes.toMutableMap().apply { put(groupNodeId, groupNode) }

        val topLevelSet = topLevelIds.toSet()
        val affectedParentIds = LinkedHashSet<String?>()
        affectedParentIds.add(targetParentId)
        for (nid in topLevelIds) {
            affectedParentIds.add(snapshot.mindMapNodes[nid]?.parentId)
        }

        // Insert groupNode into targetParentId's sibling list, removing moved nodes
        val remainingTargetSibs = orderedSiblings(nextNodes, targetParentId)
            .filter { it.id != groupNodeId && it.id !in topLevelSet }
            .toMutableList()
        val clampedGroupIdx = insertIndex.coerceIn(0, remainingTargetSibs.size)
        remainingTargetSibs.add(clampedGroupIdx, groupNode)
        remainingTargetSibs.forEachIndexed { idx, sib ->
            nextNodes[sib.id] = nextNodes[sib.id]!!.copy(parentId = targetParentId, orderIndex = idx)
        }

        // Reparent all top-level selected nodes under groupNode in order
        topLevelIds.forEachIndexed { idx, nid ->
            val n = nextNodes[nid]!!
            nextNodes[nid] = n.copy(parentId = groupNodeId, orderIndex = idx)
        }

        // Compact all other former parent sibling lists
        for (pid in affectedParentIds) {
            if (pid == targetParentId) continue
            val remaining = orderedSiblings(nextNodes, pid).filter { it.id !in topLevelSet }
            remaining.forEachIndexed { idx, sib ->
                nextNodes[sib.id] = nextNodes[sib.id]!!.copy(orderIndex = idx)
            }
        }

        val intermediate = snapshot.copy(
            cards = nextCards,
            mindMapNodes = nextNodes,
            nextCardSeqNo = seqNo + 1L
        )
        val reflowed = reflowAfterRelationMutation(intermediate, showNotes)
        val affected = reflowed.mindMapNodes.entries.mapNotNull { (nid, node) ->
            val old = snapshot.mindMapNodes[nid]
            if (old == null || old != node) nid else null
        }

        return RelationMutationResult(
            nextSnapshot = reflowed,
            affectedNodeIds = affected,
            createdGroupCard = groupCard,
            createdGroupNode = reflowed.mindMapNodes[groupNodeId],
            command = MindMapRelationCommand(
                label = "批量成组 (${topLevelIds.size} 张)",
                beforeNodes = beforeSnapshots,
                targetParentId = targetParentId,
                createdGroupCardId = groupCardId,
                createdGroupNodeId = groupNodeId
            )
        )
    }

    /**
     * Atomically reparents multiple selected nodes under `newParentId` (or detaches to root when null).
     * Rejects with `CycleDetected` if `newParentId` lies inside any selected node's subtree.
     */
    fun batchMoveNodes(
        snapshot: WorkspaceSnapshot,
        nodeIds: Collection<String>,
        newParentId: String?,
        targetIndex: Int? = null,
        showNotes: Boolean = true
    ): RelationMutationResult? {
        val validIds = nodeIds.filter { snapshot.mindMapNodes.containsKey(it) }.distinct()
        if (validIds.isEmpty()) return null

        val forbidden = collectSubtreeNodeIds(snapshot.mindMapNodes, validIds)
        if (newParentId != null) {
            if (!snapshot.mindMapNodes.containsKey(newParentId)) {
                throw CoreException.NodeNotFound(newParentId)
            }
            if (newParentId in forbidden) {
                throw CoreException.CycleDetected()
            }
        }

        // Keep only top-level nodes among selection so subtrees stay intact
        val selectedSet = validIds.toSet()
        val topLevelIds = validIds.filter { nid ->
            var cursor = snapshot.mindMapNodes[nid]?.parentId
            var hasSelectedAncestor = false
            val seen = HashSet<String>()
            while (cursor != null && seen.add(cursor)) {
                if (cursor in selectedSet) {
                    hasSelectedAncestor = true
                    break
                }
                cursor = snapshot.mindMapNodes[cursor]?.parentId
            }
            !hasSelectedAncestor
        }
        if (topLevelIds.isEmpty()) return null

        val beforeSnapshots = topLevelIds.mapNotNull { nid ->
            snapshot.mindMapNodes[nid]?.let {
                NodeRelationSnapshot(it.id, it.parentId, it.orderIndex, it.collapsed)
            }
        }
        val nextNodes = snapshot.mindMapNodes.toMutableMap()
        var expandedParentId: String? = null
        var targetWasCollapsed = false
        if (newParentId != null) {
            val targetParent = nextNodes[newParentId]!!
            if (targetParent.collapsed) {
                targetWasCollapsed = true
                expandedParentId = newParentId
                nextNodes[newParentId] = targetParent.copy(collapsed = false)
            }
        }

        val topLevelSet = topLevelIds.toSet()
        val oldParents = topLevelIds.map { snapshot.mindMapNodes[it]?.parentId }.toSet()

        // Insert top-level nodes into newParentId's children
        val targetSiblings = orderedSiblings(nextNodes, newParentId)
            .filter { it.id !in topLevelSet }
            .toMutableList()
        val insertAt = (targetIndex ?: targetSiblings.size).coerceIn(0, targetSiblings.size)
        val movedNodes = topLevelIds.map { nextNodes[it]!!.copy(parentId = newParentId) }
        targetSiblings.addAll(insertAt, movedNodes)
        targetSiblings.forEachIndexed { idx, sib ->
            nextNodes[sib.id] = nextNodes[sib.id]!!.copy(parentId = newParentId, orderIndex = idx)
        }

        // Compact old parent sibling groups
        for (oldPid in oldParents) {
            if (oldPid == newParentId) continue
            val remaining = orderedSiblings(nextNodes, oldPid).filter { it.id !in topLevelSet }
            remaining.forEachIndexed { idx, sib ->
                nextNodes[sib.id] = nextNodes[sib.id]!!.copy(orderIndex = idx)
            }
        }

        val reflowed = reflowAfterRelationMutation(snapshot.copy(mindMapNodes = nextNodes), showNotes)
        val affected = reflowed.mindMapNodes.entries.mapNotNull { (nid, node) ->
            val old = snapshot.mindMapNodes[nid]
            if (old == null || old != node) nid else null
        }

        return RelationMutationResult(
            nextSnapshot = reflowed,
            affectedNodeIds = affected,
            expandedParentId = expandedParentId,
            command = MindMapRelationCommand(
                label = if (newParentId == null) "批量脱离 (${topLevelIds.size} 张)" else "批量重挂 (${topLevelIds.size} 张)",
                beforeNodes = beforeSnapshots,
                targetParentId = newParentId,
                targetWasCollapsed = targetWasCollapsed
            )
        )
    }

    private fun reflowAfterRelationMutation(
        snapshot: WorkspaceSnapshot,
        showNotes: Boolean
    ): WorkspaceSnapshot {
        val sizes = snapshot.mindMapNodes.values.associate { node ->
            val card = snapshot.cards[node.cardId]
            val anchor = card?.let { snapshot.resolvableSourceAnchor(it) }
            val regionRect = (anchor?.payload as? AnchorPayload.Region)?.normRect
            node.id to estimateNodeSizeForRegionCard(
                card = card,
                regionRect = regionRect,
                showNotes = showNotes
            )
        }
        val positions = computeForestLayoutWithSizes(snapshot, nodeSizes = sizes)
        val nextNodes = snapshot.mindMapNodes.toMutableMap()
        for ((id, x, y) in positions) {
            val existing = nextNodes[id] ?: continue
            nextNodes[id] = existing.copy(x = x, y = y)
        }
        return snapshot.copy(mindMapNodes = nextNodes)
    }
}
