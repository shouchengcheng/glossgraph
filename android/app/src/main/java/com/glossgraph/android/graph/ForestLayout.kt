package com.glossgraph.android.graph

import com.glossgraph.android.core.CardLink
import com.glossgraph.android.core.MindMapNode
import com.glossgraph.android.core.WorkspaceSnapshot
import kotlin.math.max

data class LayoutConfig(
    val nodeWidth: Float = 220f,
    val nodeHeight: Float = 76f,
    val horizontalGap: Float = 64f,
    val verticalGap: Float = 24f,
    val treeGap: Float = 48f,
    val originX: Float = 0f,
    val originY: Float = 0f
)

data class NodeSize(val width: Float, val height: Float) {
    fun sanitized(): NodeSize = NodeSize(
        width = if (width.isFinite() && width >= 1f) width else 1f,
        height = if (height.isFinite() && height >= 1f) height else 1f
    )
}

/**
 * Deterministic Forest Index maintaining sorted roots and children by `(orderIndex, id)`.
 */
class ForestIndex(snapshot: WorkspaceSnapshot) {
    val roots: List<String>
    private val childrenByParent: Map<String, List<String>>

    init {
        val comparator = compareBy<MindMapNode>({ it.orderIndex }, { it.id })
        val validIds = snapshot.mindMapNodes.keys
        val rootNodes = mutableListOf<MindMapNode>()
        val grouped = mutableMapOf<String, MutableList<MindMapNode>>()

        for (node in snapshot.mindMapNodes.values) {
            val pid = node.parentId
            if (pid == null || pid !in validIds) {
                rootNodes.add(node)
            } else {
                grouped.getOrPut(pid) { mutableListOf() }.add(node)
            }
        }
        rootNodes.sortWith(comparator)
        roots = rootNodes.map { it.id }
        childrenByParent = grouped.mapValues { (_, list) ->
            list.sortedWith(comparator).map { it.id }
        }
    }

    fun childrenOf(nodeId: String): List<String> = childrenByParent[nodeId].orEmpty()
}

/**
 * O(1) bidirectional adjacency list for card outgoing links and incoming backlinks.
 */
class LinkIndex(links: Collection<CardLink>) {
    private val outgoingMap = mutableMapOf<String, MutableList<CardLink>>()
    private val incomingMap = mutableMapOf<String, MutableList<CardLink>>()

    init {
        for (link in links) {
            outgoingMap.getOrPut(link.sourceId) { mutableListOf() }.add(link)
            incomingMap.getOrPut(link.targetId) { mutableListOf() }.add(link)
        }
    }

    fun outgoing(cardId: String): List<CardLink> = outgoingMap[cardId].orEmpty()
    fun incoming(cardId: String): List<CardLink> = incomingMap[cardId].orEmpty()
}

private data class PreorderEntry(
    val id: String,
    val depth: Int,
    val width: Double,
    val height: Double,
    val children: List<String>
)

private fun resolveSize(id: String, sizes: Map<String, NodeSize>, config: LayoutConfig): NodeSize =
    (sizes[id] ?: NodeSize(config.nodeWidth, config.nodeHeight)).sanitized()

private fun aabbsOverlap(
    x1: Float, y1: Float, s1: NodeSize,
    x2: Float, y2: Float, s2: NodeSize
): Boolean = x1 < x2 + s2.width && x2 < x1 + s1.width && y1 < y2 + s2.height && y2 < y1 + s1.height

/**
 * Deterministic 4-pass horizontal tidy forest layout matching `gloss-graph::compute_forest_layout_with_sizes`.
 * Guarantees zero pairwise AABB overlap across mixed node sizes and multi-root trees.
 */
fun computeForestLayoutWithSizes(
    snapshot: WorkspaceSnapshot,
    config: LayoutConfig = LayoutConfig(),
    nodeSizes: Map<String, NodeSize> = emptyMap()
): List<Triple<String, Float, Float>> {
    val forest = ForestIndex(snapshot)
    val visited = mutableSetOf<String>()
    val treeEntries = mutableListOf<List<PreorderEntry>>()

    for (rootId in forest.roots) {
        if (rootId !in snapshot.mindMapNodes || !visited.add(rootId)) continue
        val entries = mutableListOf<PreorderEntry>()
        val stack = ArrayDeque<Pair<String, Int>>().apply { addLast(rootId to 0) }
        while (stack.isNotEmpty()) {
            val (nodeId, depth) = stack.removeLast()
            val filteredChildren = mutableListOf<String>()
            for (childId in forest.childrenOf(nodeId)) {
                if (childId in snapshot.mindMapNodes && visited.add(childId)) {
                    filteredChildren.add(childId)
                }
            }
            for (childId in filteredChildren.asReversed()) {
                stack.addLast(childId to (depth + 1))
            }
            val sz = resolveSize(nodeId, nodeSizes, config)
            entries.add(
                PreorderEntry(
                    id = nodeId,
                    depth = depth,
                    width = sz.width.toDouble(),
                    height = sz.height.toDouble(),
                    children = filteredChildren
                )
            )
        }
        treeEntries.add(entries)
    }

    if (treeEntries.isEmpty()) return emptyList()

    val hGap = max(0f, config.horizontalGap).toDouble()
    val vGap = max(0f, config.verticalGap).toDouble()
    val treeGap = max(0f, config.treeGap).toDouble()
    val originX = config.originX.toDouble()

    val nodeHeights = mutableMapOf<String, Double>()
    val subtreeHeights = mutableMapOf<String, Double>()
    val bandTops = mutableMapOf<String, Double>()
    val yCoords = mutableMapOf<String, Double>()
    val result = mutableListOf<Triple<String, Float, Float>>()

    var treeCursorY = config.originY.toDouble()

    for (entries in treeEntries) {
        for (e in entries) nodeHeights[e.id] = e.height

        for (e in entries.asReversed()) {
            val h = if (e.children.isEmpty()) {
                e.height
            } else {
                var sum = 0.0
                e.children.forEachIndexed { idx, cid ->
                    if (idx > 0) sum += vGap
                    sum += subtreeHeights.getValue(cid)
                }
                max(sum, e.height)
            }
            subtreeHeights[e.id] = h
        }

        val rootId = entries[0].id
        val treeHeight = subtreeHeights.getValue(rootId)
        bandTops[rootId] = treeCursorY

        for (e in entries) {
            if (e.children.isEmpty()) continue
            val parentTop = bandTops.getValue(e.id)
            val parentH = subtreeHeights.getValue(e.id)
            var childrenSum = 0.0
            e.children.forEachIndexed { idx, cid ->
                if (idx > 0) childrenSum += vGap
                childrenSum += subtreeHeights.getValue(cid)
            }
            var childY = parentTop + max(0.0, (parentH - childrenSum) * 0.5)
            for (cid in e.children) {
                bandTops[cid] = childY
                childY += subtreeHeights.getValue(cid) + vGap
            }
        }

        for (e in entries.asReversed()) {
            val y = if (e.children.isEmpty()) {
                bandTops.getValue(e.id)
            } else {
                val firstId = e.children.first()
                val lastId = e.children.last()
                val firstCenter = yCoords.getValue(firstId) + nodeHeights.getValue(firstId) * 0.5
                val lastCenter = yCoords.getValue(lastId) + nodeHeights.getValue(lastId) * 0.5
                val idealY = 0.5 * (firstCenter + lastCenter) - e.height * 0.5
                val bandTop = bandTops.getValue(e.id)
                val bandMaxY = max(bandTop, bandTop + subtreeHeights.getValue(e.id) - e.height)
                idealY.coerceIn(bandTop, bandMaxY)
            }
            yCoords[e.id] = y
        }

        val maxDepth = entries.maxOf { it.depth }
        val maxWidthAtDepth = DoubleArray(maxDepth + 1)
        for (e in entries) {
            if (e.width > maxWidthAtDepth[e.depth]) {
                maxWidthAtDepth[e.depth] = e.width
            }
        }
        val colX = DoubleArray(maxDepth + 1) { originX }
        for (d in 0 until maxDepth) {
            colX[d + 1] = colX[d] + maxWidthAtDepth[d] + hGap
        }

        for (e in entries) {
            result.add(Triple(e.id, colX[e.depth].toFloat(), yCoords.getValue(e.id).toFloat()))
        }
        treeCursorY += treeHeight + treeGap
    }

    return result
}

fun suggestChildPositionWithSizes(
    snapshot: WorkspaceSnapshot,
    parentId: String?,
    config: LayoutConfig = LayoutConfig(),
    nodeSizes: Map<String, NodeSize> = emptyMap(),
    newNodeSize: NodeSize = NodeSize(config.nodeWidth, config.nodeHeight)
): Pair<Float, Float> {
    val sanitizedNew = newNodeSize.sanitized()
    val forest = ForestIndex(snapshot)

    if (parentId == null || parentId !in snapshot.mindMapNodes) {
        if (snapshot.mindMapNodes.isEmpty()) return config.originX to config.originY
        val maxBottom = snapshot.mindMapNodes.values.maxOf { node ->
            node.y + resolveSize(node.id, nodeSizes, config).height
        }
        return config.originX to max(config.originY, maxBottom + config.treeGap)
    }

    val parent = snapshot.mindMapNodes.getValue(parentId)
    val parentSize = resolveSize(parentId, nodeSizes, config)
    val childX = parent.x + parentSize.width + config.horizontalGap

    val children = forest.childrenOf(parentId)
    var candidateY = if (children.isEmpty()) {
        parent.y
    } else {
        var maxBottom = Float.NEGATIVE_INFINITY
        val visited = mutableSetOf(parentId)
        val stack = ArrayDeque<String>().apply { addAll(children) }
        while (stack.isNotEmpty()) {
            val descId = stack.removeLast()
            if (!visited.add(descId)) continue
            val descNode = snapshot.mindMapNodes[descId] ?: continue
            val descSize = resolveSize(descId, nodeSizes, config)
            maxBottom = max(maxBottom, descNode.y + descSize.height)
            if (!descNode.collapsed) {
                for (gc in forest.childrenOf(descId)) {
                    if (gc !in visited) stack.addLast(gc)
                }
            }
        }
        if (maxBottom.isFinite()) maxBottom + config.verticalGap else parent.y
    }

    val safeVGap = max(0f, config.verticalGap)
    repeat(snapshot.mindMapNodes.size + 1) {
        var collided = false
        for (existing in snapshot.mindMapNodes.values) {
            val existingSize = resolveSize(existing.id, nodeSizes, config)
            if (aabbsOverlap(childX, candidateY, sanitizedNew, existing.x, existing.y, existingSize)) {
                val nextY = existing.y + existingSize.height + safeVGap
                candidateY = if (nextY > candidateY) nextY else candidateY + max(1f, existingSize.height) + safeVGap
                collided = true
                break
            }
        }
        if (!collided) return childX to candidateY
    }
    return childX to candidateY
}

/**
 * Estimates card bounding box height dynamically using the region crop's aspect ratio
 * so taller resized screenshots push colliding siblings cleanly out of the way.
 */
fun estimateNodeSizeForRegionCard(
    card: com.glossgraph.android.core.Card?,
    regionRect: com.glossgraph.android.core.NormRect?,
    pageAspectRatio: Float = 1.35f,
    showNotes: Boolean = true,
    config: LayoutConfig = LayoutConfig()
): NodeSize {
    if (card == null) return NodeSize(config.nodeWidth, config.nodeHeight)
    val width = if (regionRect != null) 244f else config.nodeWidth
    var height = 56f
    if (!card.customTitle.isNullOrBlank()) height += 26f
    if (regionRect != null) {
        val contentW = (width - 24f).coerceAtLeast(120f)
        val rawCropAspect = (regionRect.height * pageAspectRatio) / regionRect.width.coerceAtLeast(0.02f)
        val previewH = (contentW * rawCropAspect).coerceIn(52f, 200f)
        height += previewH + 28f
    }
    if (card.excerptText.isNotBlank()) {
        val lines = ((card.excerptText.length + 23) / 24).coerceIn(1, 3)
        height += lines * 18f + 6f
    }
    if (showNotes && card.noteMarkdown.isNotBlank()) {
        val lines = card.noteMarkdown.lines().count { it.isNotBlank() }.coerceIn(1, 4)
        height += lines * 18f + 22f
    }
    return NodeSize(width, max(88f, height))
}

/**
 * Incremental local reflow triggered on `PointerUp` after a screenshot card changes aspect ratio.
 * Keeps `resizedNodeId` anchored at its current `(x, y)` and pushes down only overlapping
 * siblings/nodes in the affected vertical band while preserving unrelated branches' manual positions.
 */
fun resolveLocalOverlapAfterResize(
    snapshot: WorkspaceSnapshot,
    resizedNodeId: String,
    config: LayoutConfig = LayoutConfig(),
    nodeSizes: Map<String, NodeSize> = emptyMap()
): List<Triple<String, Float, Float>> {
    val anchorNode = snapshot.mindMapNodes[resizedNodeId] ?: return emptyList()
    val safeVGap = max(16f, config.verticalGap)
    val working = snapshot.mindMapNodes.mapValues { (_, n) -> n.x to n.y }.toMutableMap()
    val moved = mutableSetOf<String>()

    // Sort all nodes top-to-bottom so downward pushes cascade deterministically
    val orderedIds = snapshot.mindMapNodes.values
        .sortedWith(compareBy<MindMapNode>({ it.y }, { it.x }, { it.id }))
        .map { it.id }

    // Seed sweep from resizedNodeId and cascade to any overlapping lower nodes
    val activeQueue = ArrayDeque<String>().apply { addLast(resizedNodeId) }
    var guard = 0
    val maxIters = orderedIds.size * orderedIds.size + 8

    while (activeQueue.isNotEmpty() && guard < maxIters) {
        guard++
        val srcId = activeQueue.removeFirst()
        val (srcX, srcY) = working[srcId] ?: continue
        val srcSize = resolveSize(srcId, nodeSizes, config)

        for (otherId in orderedIds) {
            if (otherId == srcId || otherId == resizedNodeId) continue
            val (ox, oy) = working[otherId] ?: continue
            val otherSize = resolveSize(otherId, nodeSizes, config)

            // Only resolve nodes that overlap horizontally and collide vertically at or below src
            val horizontalOverlap = srcX < ox + otherSize.width && ox < srcX + srcSize.width
            if (!horizontalOverlap) continue
            val verticalOverlap = srcY < oy + otherSize.height && oy < srcY + srcSize.height + safeVGap
            if (verticalOverlap && oy >= srcY - 1f) {
                val targetY = srcY + srcSize.height + safeVGap
                if (targetY > oy + 0.5f) {
                    working[otherId] = ox to targetY
                    moved.add(otherId)
                    activeQueue.addLast(otherId)
                }
            }
        }
    }

    // Never return the anchor node itself if unchanged; return only moved nodes
    moved.remove(anchorNode.id)
    return moved.map { id ->
        val (x, y) = working.getValue(id)
        Triple(id, x, y)
    }
}

