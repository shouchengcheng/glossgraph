package com.glossgraph.android.core

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlin.math.max
import kotlin.math.min

private const val COORD_EPS = 1.0e-5f

private fun normalizeUnitCoord(value: Float, axis: String): Float {
    require(value.isFinite()) { "$axis must be finite, got $value" }
    if (value in -COORD_EPS..0f) return 0f
    if (value in 1f..(1f + COORD_EPS)) return 1f
    require(value in 0f..1f) { "$axis must be within [0.0, 1.0], got $value" }
    return value
}

@Serializable
data class NormPoint(
    val x: Float,
    val y: Float
) {
    init {
        normalizeUnitCoord(x, "x")
        normalizeUnitCoord(y, "y")
    }

    companion object {
        fun validated(x: Float, y: Float): NormPoint =
            NormPoint(normalizeUnitCoord(x, "x"), normalizeUnitCoord(y, "y"))
    }
}

@Serializable
data class NormRect(
    val x: Float,
    val y: Float,
    val width: Float,
    val height: Float
) {
    init {
        require(x.isFinite() && y.isFinite() && width.isFinite() && height.isFinite()) {
            "rectangle coordinates and dimensions must be finite"
        }
        require(x >= -COORD_EPS && y >= -COORD_EPS) { "rectangle origin must be >= 0.0" }
        require(width > 0f && height > 0f) { "rectangle dimensions must be > 0.0" }
        require(x + width <= 1f + COORD_EPS && y + height <= 1f + COORD_EPS) {
            "rectangle extent exceeds 1.0"
        }
    }

    fun union(other: NormRect): NormRect {
        val minX = min(x, other.x)
        val minY = min(y, other.y)
        val maxX = min(1f, max(x + width, other.x + other.width))
        val maxY = min(1f, max(y + height, other.y + other.height))
        return NormRect(
            x = minX,
            y = minY,
            width = max(1e-4f, (maxX - minX).coerceAtMost(1f - minX)),
            height = max(1e-4f, (maxY - minY).coerceAtMost(1f - minY))
        )
    }

    fun center(): NormPoint = NormPoint(
        x = (x + width * 0.5f).coerceIn(0f, 1f),
        y = (y + height * 0.5f).coerceIn(0f, 1f)
    )

    companion object {
        fun fromCorners(a: NormPoint, b: NormPoint): NormRect {
            val minX = min(a.x, b.x)
            val maxX = max(a.x, b.x)
            val minY = min(a.y, b.y)
            val maxY = max(a.y, b.y)
            val w = maxX - minX
            val h = maxY - minY
            require(w > 0f && h > 0f) { "rectangle from corners must have positive area" }
            return NormRect(minX, minY, w.coerceAtMost(1f - minX), h.coerceAtMost(1f - minY))
        }
    }
}

@Serializable
data class NormQuad(
    val corners: List<NormPoint>
) {
    init {
        require(corners.size == 4) { "NormQuad requires exactly 4 corners" }
    }

    fun boundingRect(): NormRect {
        var minX = Float.POSITIVE_INFINITY
        var minY = Float.POSITIVE_INFINITY
        var maxX = Float.NEGATIVE_INFINITY
        var maxY = Float.NEGATIVE_INFINITY
        for (c in corners) {
            minX = min(minX, c.x)
            minY = min(minY, c.y)
            maxX = max(maxX, c.x)
            maxY = max(maxY, c.y)
        }
        val cx = minX.coerceIn(0f, 1f)
        val cy = minY.coerceIn(0f, 1f)
        return NormRect(
            x = cx,
            y = cy,
            width = max(1e-4f, (maxX.coerceIn(cx, 1f) - cx)),
            height = max(1e-4f, (maxY.coerceIn(cy, 1f) - cy))
        )
    }

    companion object {
        fun fromRect(rect: NormRect): NormQuad {
            val r = (rect.x + rect.width).coerceIn(0f, 1f)
            val b = (rect.y + rect.height).coerceIn(0f, 1f)
            return NormQuad(
                listOf(
                    NormPoint(rect.x, rect.y),
                    NormPoint(r, rect.y),
                    NormPoint(r, b),
                    NormPoint(rect.x, b)
                )
            )
        }
    }
}

@Serializable
enum class AnnotationColor(val displayNameZh: String, val argbHex: Long) {
    Yellow("琥珀黄", 0xFFE6C24CL),
    Green("苔藓绿", 0xFF5EB87AL),
    Blue("晴空蓝", 0xFF5AA2E6L),
    Pink("柔玫粉", 0xFFD97A9EL),
    Purple("淡紫", 0xFFA484D9L)
}

@Serializable
sealed class AnnotationStyle {
    abstract val color: AnnotationColor

    @Serializable
    @SerialName("Highlight")
    data class Highlight(override val color: AnnotationColor) : AnnotationStyle()

    @Serializable
    @SerialName("Underline")
    data class Underline(override val color: AnnotationColor) : AnnotationStyle()

    fun withColor(newColor: AnnotationColor): AnnotationStyle = when (this) {
        is Highlight -> Highlight(newColor)
        is Underline -> Underline(newColor)
    }
}

@Serializable
sealed class AnchorPayload {
    @Serializable
    @SerialName("Text")
    data class Text(
        val charStart: Int,
        val charEnd: Int,
        val quadPoints: List<NormQuad>,
        val style: AnnotationStyle
    ) : AnchorPayload()

    @Serializable
    @SerialName("Region")
    data class Region(
        val normRect: NormRect,
        val imageBlobHash: String,
        val color: AnnotationColor? = null
    ) : AnchorPayload()
}

@Serializable
data class Anchor(
    val id: String,
    val docId: String,
    val pageIdx: Int,
    val payload: AnchorPayload,
    val createdAtMs: Long = 0L
) {
    fun focusRect(): NormRect? = when (val p = payload) {
        is AnchorPayload.Text -> p.quadPoints
            .map { it.boundingRect() }
            .reduceOrNull { acc, rect -> acc.union(rect) }
        is AnchorPayload.Region -> p.normRect
    }
}

@Serializable
enum class DocumentFormat(val badgeLabel: String, val storageKey: String) {
    Pdf("PDF", "Pdf"),
    Image("IMG", "Image"),
    Markdown("MD", "Markdown"),
    PlainText("TXT", "PlainText"),
    Epub("EPUB", "Epub");

    companion object {
        fun fromExtension(ext: String): DocumentFormat? = when (ext.lowercase()) {
            "pdf" -> Pdf
            "png", "jpg", "jpeg", "webp" -> Image
            "md", "markdown" -> Markdown
            "txt" -> PlainText
            "epub" -> Epub
            else -> null
        }

        fun fromStorageKey(raw: String): DocumentFormat =
            entries.firstOrNull { it.storageKey.equals(raw, ignoreCase = true) } ?: Pdf
    }
}

@Serializable
data class DocumentFingerprint(
    val fileSize: Long,
    val headTailBlake3: String
)

@Serializable
data class Document(
    val id: String,
    val title: String,
    val filePath: String,
    val relativePath: String? = null,
    val format: DocumentFormat = DocumentFormat.Pdf,
    val pageCount: Int,
    val fingerprint: DocumentFingerprint,
    val createdAtMs: Long = 0L
)

@Serializable
data class Card(
    val id: String,
    val seqNo: Long,
    val anchorId: String? = null,
    val extraAnchorIds: List<String> = emptyList(),
    val customTitle: String? = null,
    val color: AnnotationColor? = null,
    val excerptText: String = "",
    val noteMarkdown: String = "",
    val tags: List<String> = emptyList(),
    val createdAtMs: Long = 0L,
    val updatedAtMs: Long = 0L
) {
    fun allAnchorIds(): List<String> {
        val result = mutableListOf<String>()
        if (anchorId != null) result.add(anchorId)
        for (extra in extraAnchorIds) {
            if (extra !in result) result.add(extra)
        }
        return result
    }

    fun seqLabel(): String = "#${max(1L, seqNo)}"

    fun customTitleTrimmed(): String? = customTitle?.trim()?.takeIf { it.isNotEmpty() }

    fun displayLabel(): String = customTitleTrimmed() ?: seqLabel()
}

@Serializable
data class MindMapNode(
    val id: String,
    val cardId: String,
    val parentId: String? = null,
    val x: Float,
    val y: Float,
    val collapsed: Boolean = false,
    val orderIndex: Int = 0
)

@Serializable
data class CardLink(
    val id: String,
    val sourceId: String,
    val targetId: String,
    val label: String? = null,
    val createdAtMs: Long = 0L
)

data class WorkspaceSnapshot(
    val documents: Map<String, Document> = emptyMap(),
    val anchors: Map<String, Anchor> = emptyMap(),
    val cards: Map<String, Card> = emptyMap(),
    val mindMapNodes: Map<String, MindMapNode> = emptyMap(),
    val cardLinks: Map<String, CardLink> = emptyMap(),
    val nextCardSeqNo: Long = 1L
) {
    fun resolvableSourceAnchor(card: Card): Anchor? {
        for (aid in card.allAnchorIds()) {
            val anchor = anchors[aid] ?: continue
            if (documents.containsKey(anchor.docId)) {
                return anchor
            }
        }
        return null
    }
}
