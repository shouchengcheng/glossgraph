//! SQLite PRAGMA configuration and idempotent schema migrations.

use std::time::{SystemTime, UNIX_EPOCH};

use gloss_core::DocumentFormat;
use rusqlite::{params, Connection, TransactionBehavior};

use crate::error::StorageError;

/// Current SQLite schema version supported by this build of `gloss-storage`.
pub const CURRENT_SCHEMA_VERSION: i64 = 5;

const SCHEMA_V1_SQL: &str = "
CREATE TABLE IF NOT EXISTS documents (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    file_path TEXT NOT NULL UNIQUE,
    page_count INTEGER NOT NULL,
    file_size INTEGER NOT NULL,
    head_tail_blake3 TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS anchors (
    id TEXT PRIMARY KEY,
    doc_id TEXT NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
    page_idx INTEGER NOT NULL,
    kind TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS cards (
    id TEXT PRIMARY KEY,
    anchor_id TEXT REFERENCES anchors(id) ON DELETE SET NULL,
    excerpt_text TEXT NOT NULL,
    note_markdown TEXT NOT NULL,
    tags_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS mindmap_nodes (
    id TEXT PRIMARY KEY,
    card_id TEXT NOT NULL REFERENCES cards(id) ON DELETE CASCADE,
    parent_id TEXT REFERENCES mindmap_nodes(id) ON DELETE RESTRICT,
    x REAL NOT NULL,
    y REAL NOT NULL,
    collapsed INTEGER NOT NULL,
    order_index INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS card_links (
    id TEXT PRIMARY KEY,
    source_id TEXT NOT NULL REFERENCES cards(id) ON DELETE CASCADE,
    target_id TEXT NOT NULL REFERENCES cards(id) ON DELETE CASCADE,
    label TEXT,
    created_at_ms INTEGER NOT NULL,
    UNIQUE(source_id, target_id),
    CHECK(source_id != target_id)
);

CREATE INDEX IF NOT EXISTS idx_anchors_doc_page ON anchors(doc_id, page_idx);
CREATE INDEX IF NOT EXISTS idx_cards_anchor ON cards(anchor_id);
CREATE INDEX IF NOT EXISTS idx_nodes_card ON mindmap_nodes(card_id);
CREATE INDEX IF NOT EXISTS idx_nodes_parent ON mindmap_nodes(parent_id);
CREATE INDEX IF NOT EXISTS idx_links_source ON card_links(source_id);
CREATE INDEX IF NOT EXISTS idx_links_target ON card_links(target_id);
";

const SCHEMA_V2_SQL: &str = "
ALTER TABLE cards ADD COLUMN title TEXT;
ALTER TABLE cards ADD COLUMN color TEXT;

CREATE TABLE IF NOT EXISTS card_anchors (
    card_id TEXT NOT NULL REFERENCES cards(id) ON DELETE CASCADE,
    anchor_id TEXT NOT NULL REFERENCES anchors(id) ON DELETE CASCADE,
    sort_order INTEGER NOT NULL,
    PRIMARY KEY (card_id, anchor_id)
);

CREATE INDEX IF NOT EXISTS idx_card_anchors_anchor ON card_anchors(anchor_id);
";

const SCHEMA_V3_SQL: &str = "
CREATE TABLE IF NOT EXISTS workspace_meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
ALTER TABLE cards ADD COLUMN seq_no INTEGER NOT NULL DEFAULT 0;
ALTER TABLE cards ADD COLUMN custom_title TEXT;
UPDATE cards SET custom_title = title WHERE title IS NOT NULL AND TRIM(title) != '';
ALTER TABLE documents ADD COLUMN relative_path TEXT;
CREATE INDEX IF NOT EXISTS idx_documents_relative_path ON documents(relative_path);
";

const SCHEMA_V4_SQL: &str = "
ALTER TABLE documents ADD COLUMN format TEXT NOT NULL DEFAULT 'Pdf';
";

const SCHEMA_V5_SQL: &str = "
CREATE INDEX IF NOT EXISTS idx_anchors_doc_page ON anchors(doc_id, page_idx);
CREATE INDEX IF NOT EXISTS idx_nodes_parent_order ON mindmap_nodes(parent_id, order_index);
";

/// Configures SQLite connection PRAGMAs (`busy_timeout`, `WAL`, `NORMAL`, `foreign_keys`, `cache_size`).
pub fn configure_connection(conn: &Connection) -> Result<(), StorageError> {
    conn.execute_batch(
        "
        PRAGMA busy_timeout = 5000;
        PRAGMA journal_mode = WAL;
        PRAGMA synchronous = NORMAL;
        PRAGMA foreign_keys = ON;
        PRAGMA cache_size = -4000;
        ",
    )?;
    Ok(())
}

/// Runs idempotent schema migrations up to [`CURRENT_SCHEMA_VERSION`].
pub fn run_migrations(conn: &mut Connection) -> Result<(), StorageError> {
    if let Some(existing_version) = read_existing_schema_version(conn)? {
        if !(0..=CURRENT_SCHEMA_VERSION).contains(&existing_version) {
            return Err(StorageError::InvalidSchemaVersion(existing_version));
        }
        if existing_version == CURRENT_SCHEMA_VERSION {
            return Ok(());
        }
    }

    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS schema_migrations (
            version INTEGER PRIMARY KEY,
            applied_at_ms INTEGER NOT NULL
        );
        ",
    )?;

    let current_version: i64 = tx.query_row(
        "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
        [],
        |row| row.get(0),
    )?;

    if !(0..=CURRENT_SCHEMA_VERSION).contains(&current_version) {
        return Err(StorageError::InvalidSchemaVersion(current_version));
    }

    if current_version < 1 {
        tx.execute_batch(SCHEMA_V1_SQL)?;
        let now_ms = current_timestamp_ms();
        tx.execute(
            "INSERT INTO schema_migrations (version, applied_at_ms) VALUES (?1, ?2)",
            params![1_i64, now_ms],
        )?;
    }

    if current_version < 2 {
        tx.execute_batch(SCHEMA_V2_SQL)?;
        let now_ms = current_timestamp_ms();
        tx.execute(
            "INSERT INTO schema_migrations (version, applied_at_ms) VALUES (?1, ?2)",
            params![2_i64, now_ms],
        )?;
    }

    if current_version < 3 {
        tx.execute_batch(SCHEMA_V3_SQL)?;

        let card_ids: Vec<String> = {
            let mut stmt = tx.prepare("SELECT id FROM cards ORDER BY created_at_ms ASC, id ASC")?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
            rows.collect::<Result<Vec<_>, _>>()?
        };

        let mut max_seq: u64 = 0;
        {
            let mut update_stmt = tx.prepare("UPDATE cards SET seq_no = ?1 WHERE id = ?2")?;
            for (idx, card_id) in card_ids.iter().enumerate() {
                let seq = (idx as u64).saturating_add(1);
                let seq_i64 = i64::try_from(seq).map_err(|_| {
                    StorageError::CorruptData(format!(
                        "backfilled card seq_no {seq} exceeds SQLite INTEGER range"
                    ))
                })?;
                update_stmt.execute(params![seq_i64, card_id])?;
                max_seq = seq;
            }
        }

        let next_seq = max_seq.saturating_add(1).max(1);
        tx.execute(
            "INSERT OR REPLACE INTO workspace_meta (key, value) VALUES (?1, ?2)",
            params!["next_card_seq_no", next_seq.to_string()],
        )?;

        let now_ms = current_timestamp_ms();
        tx.execute(
            "INSERT INTO schema_migrations (version, applied_at_ms) VALUES (?1, ?2)",
            params![3_i64, now_ms],
        )?;
    }

    if current_version < 4 {
        tx.execute_batch(SCHEMA_V4_SQL)?;

        let docs: Vec<(String, String)> = {
            let mut stmt = tx.prepare("SELECT id, file_path FROM documents")?;
            let rows = stmt.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            rows.collect::<Result<Vec<_>, _>>()?
        };

        {
            let mut update_stmt = tx.prepare("UPDATE documents SET format = ?1 WHERE id = ?2")?;
            for (doc_id, file_path) in &docs {
                let format = DocumentFormat::from_path_str_or_default(file_path).as_storage_str();
                update_stmt.execute(params![format, doc_id])?;
            }
        }

        let now_ms = current_timestamp_ms();
        tx.execute(
            "INSERT INTO schema_migrations (version, applied_at_ms) VALUES (?1, ?2)",
            params![4_i64, now_ms],
        )?;
    }

    if current_version < 5 {
        tx.execute_batch(SCHEMA_V5_SQL)?;
        let now_ms = current_timestamp_ms();
        tx.execute(
            "INSERT INTO schema_migrations (version, applied_at_ms) VALUES (?1, ?2)",
            params![5_i64, now_ms],
        )?;
    }

    tx.commit()?;
    Ok(())
}

fn read_existing_schema_version(conn: &Connection) -> Result<Option<i64>, StorageError> {
    let table_exists: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'schema_migrations'",
        [],
        |row| row.get(0),
    )?;
    if table_exists == 0 {
        return Ok(None);
    }
    let version: i64 = conn.query_row(
        "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
        [],
        |row| row.get(0),
    )?;
    Ok(Some(version))
}

fn current_timestamp_ms() -> i64 {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_memory_migrations_create_schema_v5_without_fts5() {
        let mut conn = Connection::open_in_memory().unwrap();
        configure_connection(&conn).unwrap();
        run_migrations(&mut conn).unwrap();

        let version = read_existing_schema_version(&conn).unwrap();
        assert_eq!(version, Some(CURRENT_SCHEMA_VERSION));
        assert_eq!(CURRENT_SCHEMA_VERSION, 5);

        let cache_size: i64 = conn
            .query_row("PRAGMA cache_size;", [], |row| row.get(0))
            .unwrap();
        assert_eq!(cache_size, -4000);

        let mut stmt = conn
            .prepare(
                "SELECT name, COALESCE(sql, '') FROM sqlite_master
                 WHERE type IN ('table', 'index')
                 ORDER BY name",
            )
            .unwrap();
        let entries: Vec<(String, String)> = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();

        let names: Vec<&str> = entries.iter().map(|(n, _)| n.as_str()).collect();
        for expected in [
            "schema_migrations",
            "workspace_meta",
            "documents",
            "anchors",
            "cards",
            "card_anchors",
            "mindmap_nodes",
            "card_links",
            "idx_documents_relative_path",
            "idx_anchors_doc_page",
            "idx_cards_anchor",
            "idx_card_anchors_anchor",
            "idx_nodes_card",
            "idx_nodes_parent",
            "idx_nodes_parent_order",
            "idx_links_source",
            "idx_links_target",
        ] {
            assert!(
                names.contains(&expected),
                "missing expected table/index: {expected}"
            );
        }

        let next_seq: String = conn
            .query_row(
                "SELECT value FROM workspace_meta WHERE key = 'next_card_seq_no'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(next_seq, "1");

        for (name, sql) in &entries {
            assert!(
                !sql.to_ascii_uppercase().contains("FTS5")
                    && !sql.to_ascii_uppercase().contains("VIRTUAL TABLE"),
                "unexpected virtual/FTS5 object {name}: {sql}"
            );
        }
    }

    #[test]
    fn migrations_are_idempotent_and_reject_unsupported_versions() {
        let mut conn = Connection::open_in_memory().unwrap();
        configure_connection(&conn).unwrap();
        run_migrations(&mut conn).unwrap();
        run_migrations(&mut conn).unwrap();

        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM schema_migrations", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(count, 5);

        conn.execute(
            "INSERT INTO schema_migrations (version, applied_at_ms) VALUES (99, 12345)",
            [],
        )
        .unwrap();
        let err = run_migrations(&mut conn).unwrap_err();
        assert!(matches!(err, StorageError::InvalidSchemaVersion(99)));

        let mut conn_neg = Connection::open_in_memory().unwrap();
        conn_neg
            .execute_batch(
                "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at_ms INTEGER NOT NULL);
                 INSERT INTO schema_migrations (version, applied_at_ms) VALUES (-1, 0);",
            )
            .unwrap();
        let err_neg = run_migrations(&mut conn_neg).unwrap_err();
        assert!(matches!(err_neg, StorageError::InvalidSchemaVersion(-1)));
    }

    fn assert_v5_composite_indexes_present(conn: &Connection) {
        for index_name in ["idx_anchors_doc_page", "idx_nodes_parent_order"] {
            let exists: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = ?1",
                    params![index_name],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(exists, 1, "missing expected composite index {index_name}");
        }
    }

    #[test]
    fn upgrades_v1_database_to_v5_idempotently() {
        let mut conn = Connection::open_in_memory().unwrap();
        configure_connection(&conn).unwrap();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at_ms INTEGER NOT NULL);",
        )
        .unwrap();
        conn.execute_batch(SCHEMA_V1_SQL).unwrap();
        conn.execute(
            "INSERT INTO schema_migrations (version, applied_at_ms) VALUES (1, 1000)",
            [],
        )
        .unwrap();

        run_migrations(&mut conn).unwrap();
        assert_eq!(read_existing_schema_version(&conn).unwrap(), Some(5));
        assert_v5_composite_indexes_present(&conn);

        // Running migrations again on an already-v5 DB is a no-op.
        run_migrations(&mut conn).unwrap();
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM schema_migrations", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(count, 5);
    }

    #[test]
    fn upgrades_v2_database_to_v5_idempotently() {
        let mut conn = Connection::open_in_memory().unwrap();
        configure_connection(&conn).unwrap();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at_ms INTEGER NOT NULL);",
        )
        .unwrap();
        conn.execute_batch(SCHEMA_V1_SQL).unwrap();
        conn.execute_batch(SCHEMA_V2_SQL).unwrap();
        conn.execute(
            "INSERT INTO schema_migrations (version, applied_at_ms) VALUES (1, 1000)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO schema_migrations (version, applied_at_ms) VALUES (2, 2000)",
            [],
        )
        .unwrap();

        run_migrations(&mut conn).unwrap();
        assert_eq!(read_existing_schema_version(&conn).unwrap(), Some(5));
        assert_v5_composite_indexes_present(&conn);

        run_migrations(&mut conn).unwrap();
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM schema_migrations", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(count, 5);
    }

    #[test]
    fn upgrades_v3_database_to_v5_idempotently_and_backfills_format() {
        let mut conn = Connection::open_in_memory().unwrap();
        configure_connection(&conn).unwrap();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at_ms INTEGER NOT NULL);",
        )
        .unwrap();
        conn.execute_batch(SCHEMA_V1_SQL).unwrap();
        conn.execute_batch(SCHEMA_V2_SQL).unwrap();
        conn.execute_batch(SCHEMA_V3_SQL).unwrap();
        conn.execute(
            "INSERT INTO schema_migrations (version, applied_at_ms) VALUES (1, 1000)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO schema_migrations (version, applied_at_ms) VALUES (2, 2000)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO schema_migrations (version, applied_at_ms) VALUES (3, 3000)",
            [],
        )
        .unwrap();

        for (id, path) in [
            ("doc-pdf", "/vault/paper.pdf"),
            ("doc-md", "/vault/notes.md"),
            ("doc-img", "/vault/diagram.png"),
            ("doc-txt", "/vault/readme.txt"),
            ("doc-epub", "/vault/book.epub"),
            ("doc-unknown", "/vault/archive.bin"),
        ] {
            conn.execute(
                "INSERT INTO documents (id, title, file_path, relative_path, page_count, file_size, head_tail_blake3, created_at_ms)
                 VALUES (?1, ?2, ?3, NULL, 1, 128, 'hash', 1000)",
                params![id, id, path],
            )
            .unwrap();
        }

        run_migrations(&mut conn).unwrap();
        assert_eq!(read_existing_schema_version(&conn).unwrap(), Some(5));
        assert_v5_composite_indexes_present(&conn);

        for (id, expected) in [
            ("doc-pdf", "Pdf"),
            ("doc-md", "Markdown"),
            ("doc-img", "Image"),
            ("doc-txt", "PlainText"),
            ("doc-epub", "Epub"),
            ("doc-unknown", "Pdf"),
        ] {
            let actual: String = conn
                .query_row(
                    "SELECT format FROM documents WHERE id = ?1",
                    params![id],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(actual, expected, "format mismatch for {id}");
        }

        run_migrations(&mut conn).unwrap();
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM schema_migrations", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(count, 5);
    }

    #[test]
    fn upgrades_v4_database_to_v5_idempotently() {
        let mut conn = Connection::open_in_memory().unwrap();
        configure_connection(&conn).unwrap();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at_ms INTEGER NOT NULL);",
        )
        .unwrap();
        conn.execute_batch(SCHEMA_V1_SQL).unwrap();
        conn.execute_batch(SCHEMA_V2_SQL).unwrap();
        conn.execute_batch(SCHEMA_V3_SQL).unwrap();
        conn.execute_batch(SCHEMA_V4_SQL).unwrap();
        for (version, ts) in [(1_i64, 1000_i64), (2, 2000), (3, 3000), (4, 4000)] {
            conn.execute(
                "INSERT INTO schema_migrations (version, applied_at_ms) VALUES (?1, ?2)",
                params![version, ts],
            )
            .unwrap();
        }

        run_migrations(&mut conn).unwrap();
        assert_eq!(read_existing_schema_version(&conn).unwrap(), Some(5));
        assert_v5_composite_indexes_present(&conn);

        let cache_size: i64 = conn
            .query_row("PRAGMA cache_size;", [], |row| row.get(0))
            .unwrap();
        assert_eq!(cache_size, -4000);

        run_migrations(&mut conn).unwrap();
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM schema_migrations", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(count, 5);
    }
}
