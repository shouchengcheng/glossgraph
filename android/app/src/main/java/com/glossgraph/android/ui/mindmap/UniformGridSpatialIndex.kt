package com.glossgraph.android.ui.mindmap

import kotlin.math.floor

/**
 * Spatial AABB entry indexed by [UniformGridSpatialIndex].
 */
data class SpatialNodeEntry(
    val id: String,
    val left: Float,
    val top: Float,
    val right: Float,
    val bottom: Float
) {
    fun intersects(rect: WorldRect): Boolean =
        left < rect.right && rect.left < right && top < rect.bottom && rect.top < bottom

    fun contains(worldX: Float, worldY: Float): Boolean =
        worldX in left..right && worldY in top..bottom
}

/**
 * Lightweight 2D Uniform Grid spatial hash index for MindMap infinite canvas.
 *
 * Reduces frustum culling (`queryRect`) and point hit-testing (`hitTest`) from `O(N)` full-list
 * scans to `O(1)` amortized cell lookups regardless of total node count.
 *
 * Pure Kotlin (zero Android runtime dependencies) so it can be deterministically unit-tested.
 */
class UniformGridSpatialIndex(
    val cellSize: Float = DEFAULT_CELL_SIZE
) {
    init {
        require(cellSize.isFinite() && cellSize > 1f) { "cellSize must be finite and > 1f" }
    }

    private val invCellSize: Float = 1f / cellSize
    private val entriesById = HashMap<String, SpatialNodeEntry>()
    private val cells = HashMap<Long, MutableList<SpatialNodeEntry>>()
    private val entryCellsById = HashMap<String, LongArray>()

    val size: Int get() = entriesById.size
    val cellCount: Int get() = cells.size

    fun clear() {
        entriesById.clear()
        cells.clear()
        entryCellsById.clear()
    }

    fun rebuild(entries: Collection<SpatialNodeEntry>) {
        clear()
        for (entry in entries) {
            insertInternal(entry)
        }
    }

    fun upsert(entry: SpatialNodeEntry) {
        remove(entry.id)
        insertInternal(entry)
    }

    fun remove(id: String): Boolean {
        val existing = entriesById.remove(id) ?: return false
        val keys = entryCellsById.remove(id) ?: return true
        for (key in keys) {
            val bucket = cells[key] ?: continue
            bucket.removeAll { it.id == existing.id }
            if (bucket.isEmpty()) {
                cells.remove(key)
            }
        }
        return true
    }

    /**
     * Queries all node IDs whose AABB intersects [rect] in `O(visible_cells)` time.
     * Results are deduplicated for nodes spanning multiple grid cells.
     */
    fun queryRect(rect: WorldRect): Set<String> {
        if (entriesById.isEmpty() || rect.right < rect.left || rect.bottom < rect.top) {
            return emptySet()
        }
        val minCx = cellCoord(rect.left)
        val maxCx = cellCoord(rect.right)
        val minCy = cellCoord(rect.top)
        val maxCy = cellCoord(rect.bottom)

        // Guard against extreme zoom-out covering tens of thousands of empty cells:
        // if cell span exceeds total occupied buckets, scan occupied entries directly.
        val cellSpan = (maxCx - minCx + 1L) * (maxCy - minCy + 1L)
        val result = LinkedHashSet<String>()
        if (cellSpan > cells.size.toLong() * 2L && cells.size > 0) {
            for (entry in entriesById.values) {
                if (entry.intersects(rect)) {
                    result.add(entry.id)
                }
            }
            return result
        }

        for (cx in minCx..maxCx) {
            for (cy in minCy..maxCy) {
                val bucket = cells[packCellKey(cx, cy)] ?: continue
                for (i in 0 until bucket.size) {
                    val entry = bucket[i]
                    if (entry.intersects(rect)) {
                        result.add(entry.id)
                    }
                }
            }
        }
        return result
    }

    /**
     * Queries all [SpatialNodeEntry] objects whose AABB intersects [rect].
     */
    fun queryEntries(rect: WorldRect): List<SpatialNodeEntry> {
        val ids = queryRect(rect)
        if (ids.isEmpty()) return emptyList()
        val out = ArrayList<SpatialNodeEntry>(ids.size)
        for (id in ids) {
            entriesById[id]?.let { out.add(it) }
        }
        return out
    }

    /**
     * `O(1)` point hit-test in world coordinates. Inspects only the single cell containing
     * `(worldX, worldY)` and returns the topmost (last inserted) matching node ID, or null.
     */
    fun hitTest(worldX: Float, worldY: Float): String? {
        if (!worldX.isFinite() || !worldY.isFinite() || entriesById.isEmpty()) return null
        val key = packCellKey(cellCoord(worldX), cellCoord(worldY))
        val bucket = cells[key] ?: return null
        for (i in bucket.lastIndex downTo 0) {
            val entry = bucket[i]
            if (entry.contains(worldX, worldY)) {
                return entry.id
            }
        }
        return null
    }

    /**
     * `O(1)` hit-test returning all overlapping node IDs at `(worldX, worldY)`.
     */
    fun hitTestAll(worldX: Float, worldY: Float): List<String> {
        if (!worldX.isFinite() || !worldY.isFinite() || entriesById.isEmpty()) return emptyList()
        val key = packCellKey(cellCoord(worldX), cellCoord(worldY))
        val bucket = cells[key] ?: return emptyList()
        val hits = ArrayList<String>()
        for (i in bucket.lastIndex downTo 0) {
            val entry = bucket[i]
            if (entry.contains(worldX, worldY)) {
                hits.add(entry.id)
            }
        }
        return hits
    }

    private fun insertInternal(entry: SpatialNodeEntry) {
        entriesById[entry.id] = entry
        val minCx = cellCoord(entry.left)
        val maxCx = cellCoord(entry.right)
        val minCy = cellCoord(entry.top)
        val maxCy = cellCoord(entry.bottom)
        val count = ((maxCx - minCx + 1) * (maxCy - minCy + 1)).coerceAtLeast(1)
        val keys = LongArray(count)
        var idx = 0
        for (cx in minCx..maxCx) {
            for (cy in minCy..maxCy) {
                val key = packCellKey(cx, cy)
                keys[idx++] = key
                val bucket = cells.getOrPut(key) { ArrayList(4) }
                bucket.add(entry)
            }
        }
        entryCellsById[entry.id] = keys
    }

    private fun cellCoord(worldCoord: Float): Int =
        floor((worldCoord * invCellSize).toDouble()).toInt()

    private fun packCellKey(cx: Int, cy: Int): Long =
        (cx.toLong() shl 32) or (cy.toLong() and 0xFFFF_FFFFL)

    companion object {
        const val DEFAULT_CELL_SIZE: Float = 512f

        fun fromEntries(
            entries: Collection<SpatialNodeEntry>,
            cellSize: Float = DEFAULT_CELL_SIZE
        ): UniformGridSpatialIndex = UniformGridSpatialIndex(cellSize).apply { rebuild(entries) }
    }
}
