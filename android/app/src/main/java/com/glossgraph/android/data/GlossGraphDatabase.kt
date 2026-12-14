package com.glossgraph.android.data

import android.content.Context
import androidx.room.ColumnInfo
import androidx.room.Dao
import androidx.room.Database
import androidx.room.Entity
import androidx.room.ForeignKey
import androidx.room.Index
import androidx.room.Insert
import androidx.room.OnConflictStrategy
import androidx.room.PrimaryKey
import androidx.room.Query
import androidx.room.Room
import androidx.room.RoomDatabase
import androidx.room.Transaction
import androidx.room.migration.Migration
import androidx.sqlite.db.SupportSQLiteDatabase
import com.glossgraph.android.core.*
import java.io.File
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json

/**
 * Resolves the Desktop-compatible Folder-First Vault layout under `<vaultDir>/.glossgraph/`.
 * - Database: `<vaultDir>/.glossgraph/glossgraph.db` (SQLite WAL, Schema v4)
 * - Region screenshot PNGs: `<vaultDir>/.glossgraph/assets/<hash>.png` (fallback to `blobs/`)
 */
data class VaultPaths(val vaultDir: File) {
    val glossDir: File get() = File(vaultDir, ".glossgraph")
    val dbFile: File get() = File(glossDir, "glossgraph.db")
    val assetsDir: File get() = File(glossDir, "assets")
    val blobsDir: File get() = File(glossDir, "blobs")
    val documentsDir: File get() = File(vaultDir, "documents")

    fun ensureDirectories() {
        if (!glossDir.exists()) glossDir.mkdirs()
        if (!assetsDir.exists()) assetsDir.mkdirs()
        if (!documentsDir.exists()) documentsDir.mkdirs()
    }

    fun documentFile(docId: String, extension: String): File {
        val safeId = docId.replace(Regex("[^A-Za-z0-9_-]"), "_")
        val cleanExt = extension.lowercase().replace(Regex("[^a-z0-9]"), "").ifBlank { "pdf" }
        return File(documentsDir, "$safeId.$cleanExt")
    }

    fun assetFileForHash(blobHash: String): File = File(assetsDir, "$blobHash.png")

    fun resolveAssetFile(blobHash: String, legacyFilesDir: File? = null): File? {
        val primary = File(assetsDir, "$blobHash.png")
        if (primary.exists()) return primary
        val fallbackVaultBlob = File(blobsDir, "$blobHash.png")
        if (fallbackVaultBlob.exists()) return fallbackVaultBlob
        if (legacyFilesDir != null) {
            val legacy = File(File(legacyFilesDir, "blobs"), "$blobHash.png")
            if (legacy.exists()) return legacy
        }
        return null
    }
}

@Entity(
    tableName = "documents",
    indices = [
        Index(value = ["file_path"], unique = true),
        Index(value = ["relative_path"])
    ]
)
data class DocumentEntity(
    @PrimaryKey val id: String,
    val title: String,
    @ColumnInfo(name = "file_path") val filePath: String,
    @ColumnInfo(name = "relative_path") val relativePath: String?,
    val format: String = "Pdf",
    @ColumnInfo(name = "page_count") val pageCount: Int,
    @ColumnInfo(name = "file_size") val fileSize: Long,
    @ColumnInfo(name = "head_tail_blake3") val headTailBlake3: String,
    @ColumnInfo(name = "created_at_ms") val createdAtMs: Long
)

@Entity(
    tableName = "anchors",
    foreignKeys = [
        ForeignKey(
            entity = DocumentEntity::class,
            parentColumns = ["id"],
            childColumns = ["doc_id"],
            onDelete = ForeignKey.CASCADE
        )
    ],
    indices = [Index(value = ["doc_id", "page_idx"])]
)
data class AnchorEntity(
    @PrimaryKey val id: String,
    @ColumnInfo(name = "doc_id") val docId: String,
    @ColumnInfo(name = "page_idx") val pageIdx: Int,
    val kind: String,
    @ColumnInfo(name = "payload_json") val payloadJson: String,
    @ColumnInfo(name = "created_at_ms") val createdAtMs: Long
)

@Entity(
    tableName = "cards",
    foreignKeys = [
        ForeignKey(
            entity = AnchorEntity::class,
            parentColumns = ["id"],
            childColumns = ["anchor_id"],
            onDelete = ForeignKey.SET_NULL
        )
    ],
    indices = [Index(value = ["anchor_id"])]
)
data class CardEntity(
    @PrimaryKey val id: String,
    @ColumnInfo(name = "seq_no") val seqNo: Long,
    @ColumnInfo(name = "anchor_id") val anchorId: String?,
    @ColumnInfo(name = "custom_title") val customTitle: String?,
    val color: String?,
    @ColumnInfo(name = "excerpt_text") val excerptText: String,
    @ColumnInfo(name = "note_markdown") val noteMarkdown: String,
    @ColumnInfo(name = "tags_json") val tagsJson: String,
    @ColumnInfo(name = "created_at_ms") val createdAtMs: Long,
    @ColumnInfo(name = "updated_at_ms") val updatedAtMs: Long
)

@Entity(
    tableName = "card_anchors",
    primaryKeys = ["card_id", "anchor_id"],
    foreignKeys = [
        ForeignKey(entity = CardEntity::class, parentColumns = ["id"], childColumns = ["card_id"], onDelete = ForeignKey.CASCADE),
        ForeignKey(entity = AnchorEntity::class, parentColumns = ["id"], childColumns = ["anchor_id"], onDelete = ForeignKey.CASCADE)
    ],
    indices = [Index(value = ["anchor_id"])]
)
data class CardAnchorEntity(
    @ColumnInfo(name = "card_id") val cardId: String,
    @ColumnInfo(name = "anchor_id") val anchorId: String,
    @ColumnInfo(name = "sort_order") val sortOrder: Int
)

@Entity(
    tableName = "mindmap_nodes",
    foreignKeys = [
        ForeignKey(entity = CardEntity::class, parentColumns = ["id"], childColumns = ["card_id"], onDelete = ForeignKey.CASCADE)
    ],
    indices = [
        Index(value = ["card_id"]),
        Index(value = ["parent_id"]),
        Index(value = ["parent_id", "order_index"])
    ]
)
data class MindMapNodeEntity(
    @PrimaryKey val id: String,
    @ColumnInfo(name = "card_id") val cardId: String,
    @ColumnInfo(name = "parent_id") val parentId: String?,
    val x: Float,
    val y: Float,
    val collapsed: Int,
    @ColumnInfo(name = "order_index") val orderIndex: Int
)

@Entity(
    tableName = "card_links",
    foreignKeys = [
        ForeignKey(entity = CardEntity::class, parentColumns = ["id"], childColumns = ["source_id"], onDelete = ForeignKey.CASCADE),
        ForeignKey(entity = CardEntity::class, parentColumns = ["id"], childColumns = ["target_id"], onDelete = ForeignKey.CASCADE)
    ],
    indices = [
        Index(value = ["source_id", "target_id"], unique = true),
        Index(value = ["target_id"])
    ]
)
data class CardLinkEntity(
    @PrimaryKey val id: String,
    @ColumnInfo(name = "source_id") val sourceId: String,
    @ColumnInfo(name = "target_id") val targetId: String,
    val label: String?,
    @ColumnInfo(name = "created_at_ms") val createdAtMs: Long
)

@Entity(tableName = "workspace_meta")
data class WorkspaceMetaEntity(
    @PrimaryKey val key: String,
    val value: String
)

@Dao
interface GlossGraphDao {
    @Query("SELECT * FROM documents")
    suspend fun getAllDocuments(): List<DocumentEntity>

    @Query("SELECT * FROM anchors")
    suspend fun getAllAnchors(): List<AnchorEntity>

    @Query("SELECT * FROM cards")
    suspend fun getAllCards(): List<CardEntity>

    @Query("SELECT * FROM card_anchors ORDER BY sort_order ASC")
    suspend fun getAllCardAnchors(): List<CardAnchorEntity>

    @Query("SELECT * FROM anchors WHERE doc_id = :docId AND page_idx = :pageIdx")
    suspend fun getAnchorsForPage(docId: String, pageIdx: Int): List<AnchorEntity>

    @Query("SELECT * FROM mindmap_nodes ORDER BY parent_id, order_index ASC")
    suspend fun getAllNodes(): List<MindMapNodeEntity>

    @Query("SELECT * FROM mindmap_nodes WHERE parent_id = :parentId ORDER BY order_index ASC")
    suspend fun getChildrenOrdered(parentId: String): List<MindMapNodeEntity>

    @Query("SELECT * FROM card_links")
    suspend fun getAllLinks(): List<CardLinkEntity>

    @Query("SELECT value FROM workspace_meta WHERE key = :key")
    suspend fun getMeta(key: String): String?

    @Insert(onConflict = OnConflictStrategy.REPLACE)
    suspend fun upsertDocuments(items: List<DocumentEntity>)

    @Insert(onConflict = OnConflictStrategy.REPLACE)
    suspend fun upsertAnchors(items: List<AnchorEntity>)

    @Insert(onConflict = OnConflictStrategy.REPLACE)
    suspend fun upsertCards(items: List<CardEntity>)

    @Insert(onConflict = OnConflictStrategy.REPLACE)
    suspend fun upsertCardAnchors(items: List<CardAnchorEntity>)

    @Insert(onConflict = OnConflictStrategy.REPLACE)
    suspend fun upsertNodes(items: List<MindMapNodeEntity>)

    @Insert(onConflict = OnConflictStrategy.REPLACE)
    suspend fun upsertLinks(items: List<CardLinkEntity>)

    @Insert(onConflict = OnConflictStrategy.REPLACE)
    suspend fun upsertMeta(meta: WorkspaceMetaEntity)

    @Query("UPDATE anchors SET payload_json = :payloadJson WHERE id = :anchorId")
    suspend fun updateAnchorPayload(anchorId: String, payloadJson: String)

    @Query("DELETE FROM cards WHERE id = :cardId")
    suspend fun deleteCardById(cardId: String)

    @Query("DELETE FROM anchors WHERE id IN (:anchorIds)")
    suspend fun deleteAnchorsByIds(anchorIds: List<String>)

    @Transaction
    suspend fun commitCardPermanentDeletion(cardId: String, orphanAnchorIds: List<String>) {
        deleteCardById(cardId)
        if (orphanAnchorIds.isNotEmpty()) {
            deleteAnchorsByIds(orphanAnchorIds)
        }
    }

    /**
     * Atomically persists MindMap relation mutations (`parent_id`, contiguous `order_index`,
     * auto-expanded `collapsed`, reflowed coordinates, and optional new group card) inside
     * a single SQLite WAL transaction without wiping unrelated workspace rows.
     */
    @Transaction
    suspend fun commitMindMapRelationChange(
        insertedCards: List<CardEntity>,
        updatedNodes: List<MindMapNodeEntity>,
        nextSeqNo: Long?
    ) {
        if (insertedCards.isNotEmpty()) {
            upsertCards(insertedCards)
        }
        if (updatedNodes.isNotEmpty()) {
            upsertNodes(updatedNodes)
        }
        if (nextSeqNo != null) {
            upsertMeta(WorkspaceMetaEntity("next_card_seq_no", nextSeqNo.toString()))
        }
    }

    @Query("DELETE FROM card_links") suspend fun clearLinks()
    @Query("DELETE FROM mindmap_nodes") suspend fun clearNodes()
    @Query("DELETE FROM card_anchors") suspend fun clearCardAnchors()
    @Query("DELETE FROM cards") suspend fun clearCards()
    @Query("DELETE FROM anchors") suspend fun clearAnchors()
    @Query("DELETE FROM documents") suspend fun clearDocuments()

    @Transaction
    suspend fun replaceWorkspaceSnapshot(
        documents: List<DocumentEntity>,
        anchors: List<AnchorEntity>,
        cards: List<CardEntity>,
        cardAnchors: List<CardAnchorEntity>,
        nodes: List<MindMapNodeEntity>,
        links: List<CardLinkEntity>,
        nextSeqNo: Long
    ) {
        clearLinks()
        clearNodes()
        clearCardAnchors()
        clearCards()
        clearAnchors()
        clearDocuments()
        upsertDocuments(documents)
        upsertAnchors(anchors)
        upsertCards(cards)
        upsertCardAnchors(cardAnchors)
        upsertNodes(nodes)
        upsertLinks(links)
        upsertMeta(WorkspaceMetaEntity("next_card_seq_no", nextSeqNo.toString()))
    }
}

/**
 * Pure JVM testable SQLite performance PRAGMA & index migration configuration.
 * - `journal_mode = WAL`: concurrent reads during background writes
 * - `synchronous = NORMAL`: safe under WAL with ~3-5x faster commit latency than FULL
 * - `temp_store = MEMORY`: keeps temp B-trees/sorts in RAM instead of flash storage
 * - `busy_timeout = 5000`: avoids transient SQLITE_BUSY under concurrent IO workers
 */
object DatabasePragmaConfig {
    const val SCHEMA_VERSION = 5
    const val JOURNAL_MODE_WAL_SQL = "PRAGMA journal_mode = WAL"
    const val SYNCHRONOUS_NORMAL_SQL = "PRAGMA synchronous = NORMAL"
    const val TEMP_STORE_MEMORY_SQL = "PRAGMA temp_store = MEMORY"
    const val BUSY_TIMEOUT_MS = 5000
    const val BUSY_TIMEOUT_SQL = "PRAGMA busy_timeout = $BUSY_TIMEOUT_MS"
    const val FOREIGN_KEYS_ON_SQL = "PRAGMA foreign_keys = ON"

    const val INDEX_ANCHORS_DOC_PAGE_NAME = "index_anchors_doc_id_page_idx"
    const val INDEX_MINDMAP_PARENT_ORDER_NAME = "index_mindmap_nodes_parent_id_order_index"
    const val MIGRATION_4_5_SQL =
        "CREATE INDEX IF NOT EXISTS $INDEX_MINDMAP_PARENT_ORDER_NAME ON mindmap_nodes(parent_id, order_index)"

    val ON_OPEN_EXEC_PRAGMAS: List<String> = listOf(
        SYNCHRONOUS_NORMAL_SQL,
        TEMP_STORE_MEMORY_SQL,
        FOREIGN_KEYS_ON_SQL
    )

    val ON_OPEN_QUERY_PRAGMAS: List<String> = listOf(
        BUSY_TIMEOUT_SQL
    )
}

@Database(
    entities = [
        DocumentEntity::class,
        AnchorEntity::class,
        CardEntity::class,
        CardAnchorEntity::class,
        MindMapNodeEntity::class,
        CardLinkEntity::class,
        WorkspaceMetaEntity::class
    ],
    version = DatabasePragmaConfig.SCHEMA_VERSION,
    exportSchema = false
)
abstract class GlossGraphDatabase : RoomDatabase() {
    abstract fun dao(): GlossGraphDao

    companion object {
        val MIGRATION_4_5: Migration = object : Migration(4, 5) {
            override fun migrate(db: SupportSQLiteDatabase) {
                db.execSQL(DatabasePragmaConfig.MIGRATION_4_5_SQL)
            }
        }

        private val PRAGMA_CALLBACK = object : RoomDatabase.Callback() {
            override fun onOpen(db: SupportSQLiteDatabase) {
                super.onOpen(db)
                for (pragma in DatabasePragmaConfig.ON_OPEN_EXEC_PRAGMAS) {
                    db.execSQL(pragma)
                }
                for (pragma in DatabasePragmaConfig.ON_OPEN_QUERY_PRAGMAS) {
                    db.query(pragma).use { cursor ->
                        cursor.moveToFirst()
                    }
                }
            }
        }

        fun defaultVaultPaths(context: Context): VaultPaths =
            VaultPaths(File(context.applicationContext.filesDir, "vault"))

        /**
         * Opens the Vault SQLite database with WAL + NORMAL + MEMORY PRAGMAs and schema migrations.
         * Callers MUST invoke this on a background IO dispatcher (`Dispatchers.IO`) to keep
         * cold-start disk I/O strictly off the Android main thread.
         */
        fun open(
            context: Context,
            vaultPaths: VaultPaths = defaultVaultPaths(context),
            ensureDirectories: Boolean = true
        ): GlossGraphDatabase {
            if (ensureDirectories) {
                vaultPaths.ensureDirectories()
            }
            return Room.databaseBuilder(
                context.applicationContext,
                GlossGraphDatabase::class.java,
                vaultPaths.dbFile.absolutePath
            )
                .setJournalMode(JournalMode.WRITE_AHEAD_LOGGING)
                .addMigrations(MIGRATION_4_5)
                .addCallback(PRAGMA_CALLBACK)
                .build()
        }
    }
}

class WorkspaceRepository(private val dao: GlossGraphDao) {
    private val json = Json { ignoreUnknownKeys = true }

    suspend fun loadSnapshot(): WorkspaceSnapshot {
        val docs = dao.getAllDocuments().associate { e ->
            e.id to Document(
                id = e.id,
                title = e.title,
                filePath = e.filePath,
                relativePath = e.relativePath,
                format = DocumentFormat.fromStorageKey(e.format),
                pageCount = e.pageCount,
                fingerprint = DocumentFingerprint(e.fileSize, e.headTailBlake3),
                createdAtMs = e.createdAtMs
            )
        }
        val anchors = dao.getAllAnchors().associate { e ->
            e.id to Anchor(
                id = e.id,
                docId = e.docId,
                pageIdx = e.pageIdx,
                payload = json.decodeFromString(AnchorPayload.serializer(), e.payloadJson),
                createdAtMs = e.createdAtMs
            )
        }
        val extraByCard = dao.getAllCardAnchors().groupBy({ it.cardId }, { it.anchorId })
        val cards = dao.getAllCards().associate { e ->
            e.id to Card(
                id = e.id,
                seqNo = e.seqNo,
                anchorId = e.anchorId,
                extraAnchorIds = extraByCard[e.id].orEmpty().filter { it != e.anchorId },
                customTitle = e.customTitle,
                color = e.color?.let { name -> AnnotationColor.entries.firstOrNull { it.name == name } },
                excerptText = e.excerptText,
                noteMarkdown = e.noteMarkdown,
                tags = runCatching { json.decodeFromString<List<String>>(e.tagsJson) }.getOrDefault(emptyList()),
                createdAtMs = e.createdAtMs,
                updatedAtMs = e.updatedAtMs
            )
        }
        val nodes = dao.getAllNodes().associate { e ->
            e.id to MindMapNode(
                id = e.id,
                cardId = e.cardId,
                parentId = e.parentId,
                x = e.x,
                y = e.y,
                collapsed = e.collapsed != 0,
                orderIndex = e.orderIndex
            )
        }
        val links = dao.getAllLinks().associate { e ->
            e.id to CardLink(
                id = e.id,
                sourceId = e.sourceId,
                targetId = e.targetId,
                label = e.label,
                createdAtMs = e.createdAtMs
            )
        }
        val nextSeq = dao.getMeta("next_card_seq_no")?.toLongOrNull() ?: 1L
        return WorkspaceSnapshot(docs, anchors, cards, nodes, links, nextSeq)
    }

    suspend fun saveSnapshot(snapshot: WorkspaceSnapshot) {
        val docEntities = snapshot.documents.values.map { d ->
            DocumentEntity(
                id = d.id,
                title = d.title,
                filePath = d.filePath,
                relativePath = d.relativePath,
                format = d.format.storageKey,
                pageCount = d.pageCount,
                fileSize = d.fingerprint.fileSize,
                headTailBlake3 = d.fingerprint.headTailBlake3,
                createdAtMs = d.createdAtMs
            )
        }
        val anchorEntities = snapshot.anchors.values.map { a ->
            AnchorEntity(
                id = a.id,
                docId = a.docId,
                pageIdx = a.pageIdx,
                kind = if (a.payload is AnchorPayload.Text) "text" else "region",
                payloadJson = json.encodeToString(AnchorPayload.serializer(), a.payload),
                createdAtMs = a.createdAtMs
            )
        }
        val cardEntities = snapshot.cards.values.map { c ->
            CardEntity(
                id = c.id,
                seqNo = c.seqNo,
                anchorId = c.anchorId,
                customTitle = c.customTitle,
                color = c.color?.name,
                excerptText = c.excerptText,
                noteMarkdown = c.noteMarkdown,
                tagsJson = json.encodeToString(c.tags),
                createdAtMs = c.createdAtMs,
                updatedAtMs = c.updatedAtMs
            )
        }
        val cardAnchors = snapshot.cards.values.flatMap { c ->
            c.allAnchorIds().mapIndexed { idx, aid -> CardAnchorEntity(c.id, aid, idx) }
        }
        val nodeEntities = snapshot.mindMapNodes.values.map { n ->
            MindMapNodeEntity(
                id = n.id,
                cardId = n.cardId,
                parentId = n.parentId,
                x = n.x,
                y = n.y,
                collapsed = if (n.collapsed) 1 else 0,
                orderIndex = n.orderIndex
            )
        }
        val linkEntities = snapshot.cardLinks.values.map { l ->
            CardLinkEntity(l.id, l.sourceId, l.targetId, l.label, l.createdAtMs)
        }
        dao.replaceWorkspaceSnapshot(
            documents = docEntities,
            anchors = anchorEntities,
            cards = cardEntities,
            cardAnchors = cardAnchors,
            nodes = nodeEntities,
            links = linkEntities,
            nextSeqNo = snapshot.nextCardSeqNo
        )
    }

    suspend fun updateRegionAnchorPayloadAtomic(anchor: Anchor) {
        val payloadJson = json.encodeToString(AnchorPayload.serializer(), anchor.payload)
        dao.updateAnchorPayload(anchor.id, payloadJson)
    }

    suspend fun deleteCardAtomic(cardId: String, orphanAnchorIds: List<String>) {
        dao.commitCardPermanentDeletion(cardId, orphanAnchorIds)
    }

    suspend fun commitMindMapRelationChange(
        snapshot: WorkspaceSnapshot,
        affectedNodeIds: List<String>,
        createdGroupCard: Card? = null
    ) {
        val insertedCards = if (createdGroupCard != null) {
            listOf(
                CardEntity(
                    id = createdGroupCard.id,
                    seqNo = createdGroupCard.seqNo,
                    anchorId = createdGroupCard.anchorId,
                    customTitle = createdGroupCard.customTitle,
                    color = createdGroupCard.color?.name,
                    excerptText = createdGroupCard.excerptText,
                    noteMarkdown = createdGroupCard.noteMarkdown,
                    tagsJson = json.encodeToString(createdGroupCard.tags),
                    createdAtMs = createdGroupCard.createdAtMs,
                    updatedAtMs = createdGroupCard.updatedAtMs
                )
            )
        } else {
            emptyList()
        }
        val updatedNodes = affectedNodeIds.mapNotNull { nid ->
            snapshot.mindMapNodes[nid]?.let { n ->
                MindMapNodeEntity(
                    id = n.id,
                    cardId = n.cardId,
                    parentId = n.parentId,
                    x = n.x,
                    y = n.y,
                    collapsed = if (n.collapsed) 1 else 0,
                    orderIndex = n.orderIndex
                )
            }
        }
        dao.commitMindMapRelationChange(
            insertedCards = insertedCards,
            updatedNodes = updatedNodes,
            nextSeqNo = if (createdGroupCard != null) snapshot.nextCardSeqNo else null
        )
    }
}
