//! Synchronous SQLite repository for loading workspace snapshots and applying domain events.

use std::path::Path;
use std::str::FromStr;

use gloss_core::{
    Anchor, AnchorId, AnchorPayload, AnnotationColor, Card, CardId, CardLink, Document,
    DocumentFingerprint, DocumentId, DomainEvent, LinkId, MindMapNode, MindMapNodeId,
    WorkspaceSnapshot,
};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};

use crate::error::StorageError;
use crate::migrations::{configure_connection, run_migrations};

/// Synchronous SQLite storage engine owning a configured database connection.
pub struct StorageEngine {
    conn: Connection,
}

impl StorageEngine {
    /// Opens or creates a file-backed SQLite database at `path`, configuring WAL and running migrations.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StorageError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let mut conn = Connection::open(path)?;
        configure_connection(&conn)?;
        run_migrations(&mut conn)?;
        Ok(Self { conn })
    }

    /// Opens an isolated in-memory SQLite database, configuring PRAGMAs and running migrations.
    pub fn open_in_memory() -> Result<Self, StorageError> {
        let mut conn = Connection::open_in_memory()?;
        configure_connection(&conn)?;
        run_migrations(&mut conn)?;
        Ok(Self { conn })
    }

    /// Returns the active SQLite `journal_mode` (for example `"wal"` or `"memory"`).
    pub fn journal_mode(&self) -> Result<String, StorageError> {
        let mode: String = self
            .conn
            .query_row("PRAGMA journal_mode;", [], |row| row.get(0))?;
        Ok(mode.to_ascii_lowercase())
    }

    /// Returns `true` if SQLite `foreign_keys` enforcement is currently enabled on this connection.
    pub fn foreign_keys_enabled(&self) -> Result<bool, StorageError> {
        let enabled: i64 = self
            .conn
            .query_row("PRAGMA foreign_keys;", [], |row| row.get(0))?;
        Ok(enabled != 0)
    }

    /// Returns the highest applied schema version from `schema_migrations`.
    pub fn schema_version(&self) -> Result<i64, StorageError> {
        let version: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
            [],
            |row| row.get(0),
        )?;
        Ok(version)
    }

    /// Loads all persisted workspace tables into a [`WorkspaceSnapshot`].
    pub fn load_snapshot(&self) -> Result<WorkspaceSnapshot, StorageError> {
        let tx = self.conn.unchecked_transaction()?;
        let mut snapshot = WorkspaceSnapshot::default();

        {
            let mut stmt = tx.prepare(
                "SELECT id, title, file_path, relative_path, page_count, file_size, head_tail_blake3, created_at_ms
                 FROM documents",
            )?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let id_str: String = row.get(0)?;
                let id = parse_id::<DocumentId>(&id_str, "documents.id")?;
                let title: String = row.get(1)?;
                let file_path: String = row.get(2)?;
                let relative_path: Option<String> = row.get(3)?;
                let page_count_i64: i64 = row.get(4)?;
                let page_count = u32::try_from(page_count_i64).map_err(|_| {
                    StorageError::CorruptData(format!(
                        "invalid page_count {page_count_i64} for document {id}"
                    ))
                })?;
                let file_size_i64: i64 = row.get(5)?;
                let file_size = u64::try_from(file_size_i64).map_err(|_| {
                    StorageError::CorruptData(format!(
                        "invalid file_size {file_size_i64} for document {id}"
                    ))
                })?;
                let head_tail_blake3: String = row.get(6)?;
                let created_at_ms: i64 = row.get(7)?;

                snapshot.documents.insert(
                    id,
                    Document {
                        id,
                        title,
                        file_path,
                        relative_path,
                        page_count,
                        fingerprint: DocumentFingerprint {
                            file_size,
                            head_tail_blake3,
                        },
                        created_at_ms,
                    },
                );
            }
        }

        {
            let mut stmt = tx.prepare(
                "SELECT id, doc_id, page_idx, kind, payload_json, created_at_ms
                 FROM anchors",
            )?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let id_str: String = row.get(0)?;
                let id = parse_id::<AnchorId>(&id_str, "anchors.id")?;
                let doc_id_str: String = row.get(1)?;
                let doc_id = parse_id::<DocumentId>(&doc_id_str, "anchors.doc_id")?;
                let page_idx_i64: i64 = row.get(2)?;
                let page_idx = u32::try_from(page_idx_i64).map_err(|_| {
                    StorageError::CorruptData(format!(
                        "invalid page_idx {page_idx_i64} for anchor {id}"
                    ))
                })?;
                let kind: String = row.get(3)?;
                let payload_json: String = row.get(4)?;
                let payload: AnchorPayload = serde_json::from_str(&payload_json)?;
                match (kind.as_str(), &payload) {
                    ("text", AnchorPayload::Text { .. })
                    | ("region", AnchorPayload::Region { .. }) => {}
                    _ => {
                        return Err(StorageError::CorruptData(format!(
                            "anchor {id} kind '{kind}' does not match payload"
                        )));
                    }
                }
                let created_at_ms: i64 = row.get(5)?;

                snapshot.anchors.insert(
                    id,
                    Anchor {
                        id,
                        doc_id,
                        page_idx,
                        payload,
                        created_at_ms,
                    },
                );
            }
        }

        {
            let mut stmt = tx.prepare(
                "SELECT id, seq_no, anchor_id, custom_title, title, color, excerpt_text, note_markdown, tags_json, created_at_ms, updated_at_ms
                 FROM cards",
            )?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let id_str: String = row.get(0)?;
                let id = parse_id::<CardId>(&id_str, "cards.id")?;
                let seq_no_i64: i64 = row.get(1)?;
                let seq_no = u64::try_from(seq_no_i64).map_err(|_| {
                    StorageError::CorruptData(format!("invalid seq_no {seq_no_i64} for card {id}"))
                })?;
                let anchor_id_str: Option<String> = row.get(2)?;
                let anchor_id = anchor_id_str
                    .as_deref()
                    .map(|s| parse_id::<AnchorId>(s, "cards.anchor_id"))
                    .transpose()?;
                let custom_title_col: Option<String> = row.get(3)?;
                let legacy_title_col: Option<String> = row.get(4)?;
                let custom_title =
                    custom_title_col.or_else(|| legacy_title_col.filter(|t| !t.trim().is_empty()));
                let color_str: Option<String> = row.get(5)?;
                let color = color_str
                    .as_deref()
                    .map(|s| decode_annotation_color(s, id))
                    .transpose()?;
                let excerpt_text: String = row.get(6)?;
                let note_markdown: String = row.get(7)?;
                let tags_json: String = row.get(8)?;
                let tags: Vec<String> = serde_json::from_str(&tags_json)?;
                let created_at_ms: i64 = row.get(9)?;
                let updated_at_ms: i64 = row.get(10)?;

                snapshot.cards.insert(
                    id,
                    Card {
                        id,
                        seq_no,
                        anchor_id,
                        extra_anchor_ids: Vec::new(),
                        custom_title,
                        color,
                        excerpt_text,
                        note_markdown,
                        tags,
                        created_at_ms,
                        updated_at_ms,
                    },
                );
            }
        }

        {
            let mut stmt = tx.prepare(
                "SELECT card_id, anchor_id
                 FROM card_anchors
                 ORDER BY card_id, sort_order",
            )?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let card_id_str: String = row.get(0)?;
                let card_id = parse_id::<CardId>(&card_id_str, "card_anchors.card_id")?;
                let anchor_id_str: String = row.get(1)?;
                let anchor_id = parse_id::<AnchorId>(&anchor_id_str, "card_anchors.anchor_id")?;
                let card = snapshot.cards.get_mut(&card_id).ok_or_else(|| {
                    StorageError::CorruptData(format!(
                        "card_anchors references missing card {card_id}"
                    ))
                })?;
                card.extra_anchor_ids.push(anchor_id);
            }
        }

        {
            let mut stmt = tx.prepare(
                "SELECT id, card_id, parent_id, x, y, collapsed, order_index
                 FROM mindmap_nodes",
            )?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let id_str: String = row.get(0)?;
                let id = parse_id::<MindMapNodeId>(&id_str, "mindmap_nodes.id")?;
                let card_id_str: String = row.get(1)?;
                let card_id = parse_id::<CardId>(&card_id_str, "mindmap_nodes.card_id")?;
                let parent_id_str: Option<String> = row.get(2)?;
                let parent_id = parent_id_str
                    .as_deref()
                    .map(|s| parse_id::<MindMapNodeId>(s, "mindmap_nodes.parent_id"))
                    .transpose()?;
                let x_f64: f64 = row.get(3)?;
                let y_f64: f64 = row.get(4)?;
                let collapsed_i64: i64 = row.get(5)?;
                let order_index_i64: i64 = row.get(6)?;
                let order_index = i32::try_from(order_index_i64).map_err(|_| {
                    StorageError::CorruptData(format!(
                        "invalid order_index {order_index_i64} for node {id}"
                    ))
                })?;

                snapshot.mindmap_nodes.insert(
                    id,
                    MindMapNode {
                        id,
                        card_id,
                        parent_id,
                        #[allow(clippy::cast_possible_truncation)]
                        x: x_f64 as f32,
                        #[allow(clippy::cast_possible_truncation)]
                        y: y_f64 as f32,
                        collapsed: collapsed_i64 != 0,
                        order_index,
                    },
                );
            }
        }

        {
            let mut stmt = tx.prepare(
                "SELECT id, source_id, target_id, label, created_at_ms
                 FROM card_links",
            )?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let id_str: String = row.get(0)?;
                let id = parse_id::<LinkId>(&id_str, "card_links.id")?;
                let source_id_str: String = row.get(1)?;
                let source_id = parse_id::<CardId>(&source_id_str, "card_links.source_id")?;
                let target_id_str: String = row.get(2)?;
                let target_id = parse_id::<CardId>(&target_id_str, "card_links.target_id")?;
                let label: Option<String> = row.get(3)?;
                let created_at_ms: i64 = row.get(4)?;

                snapshot.card_links.insert(
                    id,
                    CardLink {
                        id,
                        source_id,
                        target_id,
                        label,
                        created_at_ms,
                    },
                );
            }
        }

        {
            let mut stmt =
                tx.prepare("SELECT value FROM workspace_meta WHERE key = 'next_card_seq_no'")?;
            let stored_next = match stmt
                .query_row([], |row| row.get::<_, String>(0))
                .optional()?
            {
                Some(raw) => raw.parse::<u64>().map_err(|err| {
                    StorageError::CorruptData(format!(
                        "invalid workspace_meta.next_card_seq_no ('{raw}'): {err}"
                    ))
                })?,
                None => 1,
            };
            let max_card_seq = snapshot.cards.values().map(|c| c.seq_no).max().unwrap_or(0);
            snapshot.next_card_seq_no = stored_next.max(max_card_seq.saturating_add(1)).max(1);
        }

        tx.commit()?;
        Ok(snapshot)
    }

    /// Persists an ordered slice of [`DomainEvent`]s inside a single immediate SQLite transaction.
    pub fn apply_events_sync(&mut self, events: &[DomainEvent]) -> Result<(), StorageError> {
        let _ = self.apply_events_batch(events)?;
        Ok(())
    }

    pub(crate) fn apply_events_batch(
        &mut self,
        events: &[DomainEvent],
    ) -> Result<bool, StorageError> {
        if events.is_empty()
            || events
                .iter()
                .all(|ev| matches!(ev, DomainEvent::JumpToAnchor { .. }))
        {
            return Ok(false);
        }

        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;

        for event in events {
            apply_single_event(&tx, event)?;
        }

        tx.commit()?;
        Ok(true)
    }
}

fn parse_id<T>(raw: &str, column: &str) -> Result<T, StorageError>
where
    T: FromStr,
    T::Err: std::fmt::Display,
{
    T::from_str(raw).map_err(|err| {
        StorageError::CorruptData(format!("invalid UUID in {column} ('{raw}'): {err}"))
    })
}

fn encode_annotation_color(color: AnnotationColor) -> &'static str {
    match color {
        AnnotationColor::Yellow => "Yellow",
        AnnotationColor::Green => "Green",
        AnnotationColor::Blue => "Blue",
        AnnotationColor::Pink => "Pink",
        AnnotationColor::Purple => "Purple",
    }
}

fn decode_annotation_color(raw: &str, card_id: CardId) -> Result<AnnotationColor, StorageError> {
    match raw {
        "Yellow" => Ok(AnnotationColor::Yellow),
        "Green" => Ok(AnnotationColor::Green),
        "Blue" => Ok(AnnotationColor::Blue),
        "Pink" => Ok(AnnotationColor::Pink),
        "Purple" => Ok(AnnotationColor::Purple),
        other => Err(StorageError::CorruptData(format!(
            "invalid annotation color '{other}' for card {card_id}"
        ))),
    }
}

fn apply_single_event(tx: &Transaction<'_>, event: &DomainEvent) -> Result<(), StorageError> {
    match event {
        DomainEvent::DocumentRegistered(doc) => {
            let file_size = i64::try_from(doc.fingerprint.file_size).map_err(|_| {
                StorageError::CorruptData(format!(
                    "document {} file_size {} exceeds SQLite INTEGER range",
                    doc.id, doc.fingerprint.file_size
                ))
            })?;
            let mut stmt = tx.prepare_cached(
                "INSERT INTO documents (
                     id, title, file_path, relative_path, page_count, file_size, head_tail_blake3, created_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(id) DO UPDATE SET
                     title = excluded.title,
                     file_path = excluded.file_path,
                     relative_path = excluded.relative_path,
                     page_count = excluded.page_count,
                     file_size = excluded.file_size,
                     head_tail_blake3 = excluded.head_tail_blake3,
                     created_at_ms = excluded.created_at_ms",
            )?;
            stmt.execute(params![
                doc.id.to_string(),
                doc.title,
                doc.file_path,
                doc.relative_path,
                i64::from(doc.page_count),
                file_size,
                doc.fingerprint.head_tail_blake3,
                doc.created_at_ms,
            ])?;
        }
        DomainEvent::DocumentRelocated {
            doc_id,
            new_path,
            new_relative_path,
        } => {
            let mut stmt = tx.prepare_cached(
                "UPDATE documents SET file_path = ?1, relative_path = ?2 WHERE id = ?3",
            )?;
            stmt.execute(params![new_path, new_relative_path, doc_id.to_string()])?;
        }
        DomainEvent::DocumentRemoved(doc_id) => {
            let mut stmt = tx.prepare_cached("DELETE FROM documents WHERE id = ?1")?;
            stmt.execute(params![doc_id.to_string()])?;
        }
        DomainEvent::AnchorCreated(anchor) => {
            let kind = match &anchor.payload {
                AnchorPayload::Text { .. } => "text",
                AnchorPayload::Region { .. } => "region",
            };
            let payload_json = serde_json::to_string(&anchor.payload)?;
            let mut stmt = tx.prepare_cached(
                "INSERT INTO anchors (id, doc_id, page_idx, kind, payload_json, created_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(id) DO UPDATE SET
                     doc_id = excluded.doc_id,
                     page_idx = excluded.page_idx,
                     kind = excluded.kind,
                     payload_json = excluded.payload_json,
                     created_at_ms = excluded.created_at_ms",
            )?;
            stmt.execute(params![
                anchor.id.to_string(),
                anchor.doc_id.to_string(),
                i64::from(anchor.page_idx),
                kind,
                payload_json,
                anchor.created_at_ms,
            ])?;
        }
        DomainEvent::AnchorUpdated(anchor) => {
            let kind = match &anchor.payload {
                AnchorPayload::Text { .. } => "text",
                AnchorPayload::Region { .. } => "region",
            };
            let payload_json = serde_json::to_string(&anchor.payload)?;
            let mut stmt =
                tx.prepare_cached("UPDATE anchors SET kind = ?1, payload_json = ?2 WHERE id = ?3")?;
            stmt.execute(params![kind, payload_json, anchor.id.to_string()])?;
        }
        DomainEvent::AnchorRemoved(anchor_id) => {
            let mut stmt = tx.prepare_cached("DELETE FROM anchors WHERE id = ?1")?;
            stmt.execute(params![anchor_id.to_string()])?;
        }
        DomainEvent::CardCreated(card) | DomainEvent::CardUpdated(card) => {
            let card_id_str = card.id.to_string();
            let seq_no_i64 = i64::try_from(card.seq_no).map_err(|_| {
                StorageError::CorruptData(format!(
                    "card {} seq_no {} exceeds SQLite INTEGER range",
                    card.id, card.seq_no
                ))
            })?;
            let anchor_id_str = card.anchor_id.map(|id| id.to_string());
            let color_str = card.color.map(encode_annotation_color);
            let tags_json = serde_json::to_string(&card.tags)?;
            let mut stmt = tx.prepare_cached(
                "INSERT INTO cards (
                     id, seq_no, anchor_id, title, custom_title, color, excerpt_text, note_markdown, tags_json, created_at_ms, updated_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                 ON CONFLICT(id) DO UPDATE SET
                     seq_no = excluded.seq_no,
                     anchor_id = excluded.anchor_id,
                     title = excluded.title,
                     custom_title = excluded.custom_title,
                     color = excluded.color,
                     excerpt_text = excluded.excerpt_text,
                     note_markdown = excluded.note_markdown,
                     tags_json = excluded.tags_json,
                     created_at_ms = excluded.created_at_ms,
                     updated_at_ms = excluded.updated_at_ms",
            )?;
            stmt.execute(params![
                card_id_str,
                seq_no_i64,
                anchor_id_str,
                card.custom_title,
                card.custom_title,
                color_str,
                card.excerpt_text,
                card.note_markdown,
                tags_json,
                card.created_at_ms,
                card.updated_at_ms,
            ])?;

            let existing_next_raw: Option<String> = {
                let mut select_meta = tx.prepare_cached(
                    "SELECT value FROM workspace_meta WHERE key = 'next_card_seq_no'",
                )?;
                select_meta
                    .query_row([], |row| row.get::<_, String>(0))
                    .optional()?
            };
            let existing_next = match existing_next_raw {
                Some(raw) => raw.parse::<u64>().map_err(|err| {
                    StorageError::CorruptData(format!(
                        "invalid workspace_meta.next_card_seq_no ('{raw}'): {err}"
                    ))
                })?,
                None => 1,
            };
            let updated_next = existing_next.max(card.seq_no.saturating_add(1)).max(1);
            let mut upsert_meta = tx.prepare_cached(
                "INSERT INTO workspace_meta (key, value) VALUES ('next_card_seq_no', ?1)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            )?;
            upsert_meta.execute(params![updated_next.to_string()])?;

            let mut del_stmt = tx.prepare_cached("DELETE FROM card_anchors WHERE card_id = ?1")?;
            del_stmt.execute(params![card_id_str])?;

            if !card.extra_anchor_ids.is_empty() {
                let mut ins_stmt = tx.prepare_cached(
                    "INSERT INTO card_anchors (card_id, anchor_id, sort_order)
                     VALUES (?1, ?2, ?3)",
                )?;
                for (sort_order, extra_anchor_id) in card.extra_anchor_ids.iter().enumerate() {
                    let sort_order_i64 = i64::try_from(sort_order).map_err(|_| {
                        StorageError::CorruptData(format!(
                            "card {} extra_anchor_ids index {sort_order} exceeds SQLite INTEGER range",
                            card.id
                        ))
                    })?;
                    ins_stmt.execute(params![
                        card_id_str,
                        extra_anchor_id.to_string(),
                        sort_order_i64,
                    ])?;
                }
            }
        }
        DomainEvent::CardRemoved(card_id) => {
            let mut stmt = tx.prepare_cached("DELETE FROM cards WHERE id = ?1")?;
            stmt.execute(params![card_id.to_string()])?;
        }
        DomainEvent::MindMapNodeCreated(node) | DomainEvent::MindMapNodeUpdated(node) => {
            let parent_id_str = node.parent_id.map(|id| id.to_string());
            let mut stmt = tx.prepare_cached(
                "INSERT INTO mindmap_nodes (
                     id, card_id, parent_id, x, y, collapsed, order_index
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(id) DO UPDATE SET
                     card_id = excluded.card_id,
                     parent_id = excluded.parent_id,
                     x = excluded.x,
                     y = excluded.y,
                     collapsed = excluded.collapsed,
                     order_index = excluded.order_index",
            )?;
            stmt.execute(params![
                node.id.to_string(),
                node.card_id.to_string(),
                parent_id_str,
                f64::from(node.x),
                f64::from(node.y),
                i64::from(node.collapsed),
                i64::from(node.order_index),
            ])?;
        }
        DomainEvent::MindMapNodeMoved { node_id, x, y, .. } => {
            let mut stmt =
                tx.prepare_cached("UPDATE mindmap_nodes SET x = ?1, y = ?2 WHERE id = ?3")?;
            stmt.execute(params![f64::from(*x), f64::from(*y), node_id.to_string()])?;
        }
        DomainEvent::MindMapNodeRemoved(node_id) => {
            let mut stmt = tx.prepare_cached("DELETE FROM mindmap_nodes WHERE id = ?1")?;
            stmt.execute(params![node_id.to_string()])?;
        }
        DomainEvent::CardLinkCreated(link) => {
            let mut stmt = tx.prepare_cached(
                "INSERT INTO card_links (id, source_id, target_id, label, created_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(id) DO UPDATE SET
                     source_id = excluded.source_id,
                     target_id = excluded.target_id,
                     label = excluded.label,
                     created_at_ms = excluded.created_at_ms",
            )?;
            stmt.execute(params![
                link.id.to_string(),
                link.source_id.to_string(),
                link.target_id.to_string(),
                link.label,
                link.created_at_ms,
            ])?;
        }
        DomainEvent::CardLinkRemoved(link_id) => {
            let mut stmt = tx.prepare_cached("DELETE FROM card_links WHERE id = ?1")?;
            stmt.execute(params![link_id.to_string()])?;
        }
        DomainEvent::JumpToAnchor { .. } => {}
    }
    Ok(())
}
