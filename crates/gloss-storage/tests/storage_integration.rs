//! End-to-end integration tests for `gloss-storage`.

use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use gloss_core::{
    AnchorId, AnchorPayload, AnnotationColor, AnnotationStyle, Card, CardId, CardLink, Command,
    DocumentFingerprint, DocumentFormat, DocumentId, DomainEvent, LinkId, MindMapInsertSpec,
    MindMapNodeId, NormQuad, NormRect, WorkspaceState,
};
use gloss_storage::{
    StorageEngine, StorageError, StorageWriterHandle, CURRENT_SCHEMA_VERSION, DEFAULT_DEBOUNCE_MS,
};

struct TempDbDir {
    path: PathBuf,
}

impl TempDbDir {
    fn new(prefix: &str) -> Self {
        let unique = format!(
            "gloss_storage_test_{prefix}_{}_{}",
            std::process::id(),
            DocumentId::new()
        );
        let path = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(&path).expect("failed to create temp test directory");
        Self { path }
    }

    fn path(&self, file_name: &str) -> PathBuf {
        self.path.join(file_name)
    }
}

impl Drop for TempDbDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn sample_fingerprint(tag: &str) -> DocumentFingerprint {
    DocumentFingerprint {
        file_size: 65_536,
        head_tail_blake3: format!("blake3_{tag}"),
    }
}

fn quad_from_rect(x: f32, y: f32, w: f32, h: f32) -> NormQuad {
    NormQuad::from_rect(NormRect::new(x, y, w, h).unwrap())
}

#[test]
fn temp_file_db_configures_wal_foreign_keys_and_creates_parent_dirs() {
    let dir = TempDbDir::new("wal_pragmas");
    let db_path = dir.path("nested/sub/workspace.db");

    let engine = StorageEngine::open(&db_path).unwrap();
    assert_eq!(engine.journal_mode().unwrap(), "wal");
    assert!(engine.foreign_keys_enabled().unwrap());
    assert_eq!(engine.cache_size_kib().unwrap(), -4000);
    assert_eq!(engine.schema_version().unwrap(), CURRENT_SCHEMA_VERSION);
    assert_eq!(CURRENT_SCHEMA_VERSION, 5);

    let inspect_conn = rusqlite::Connection::open(&db_path).unwrap();
    for index_name in ["idx_anchors_doc_page", "idx_nodes_parent_order"] {
        let exists: i64 = inspect_conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = ?1",
                rusqlite::params![index_name],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(exists, 1, "missing expected composite index {index_name}");
    }

    let mem = StorageEngine::open_in_memory().unwrap();
    assert_eq!(mem.journal_mode().unwrap(), "memory");
    assert!(mem.foreign_keys_enabled().unwrap());
    assert_eq!(mem.cache_size_kib().unwrap(), -4000);
    assert_eq!(mem.schema_version().unwrap(), 5);
}

#[test]
fn reopening_existing_db_preserves_data_and_idempotent_migrations() {
    let dir = TempDbDir::new("reopen");
    let db_path = dir.path("gloss.db");

    let mut state = WorkspaceState::new();
    let doc_events = state
        .apply(Command::RegisterDocument {
            doc_id: None,
            title: "Rustonomicon".to_string(),
            file_path: "/books/rustonomicon.pdf".to_string(),
            relative_path: Some("rustonomicon.pdf".to_string()),
            format: DocumentFormat::Pdf,
            page_count: 120,
            fingerprint: sample_fingerprint("nomicon"),
            now_ms: 1_000,
        })
        .unwrap();
    let card_events = state
        .apply(Command::CreateStandaloneCard {
            title_or_excerpt: "Ownership".to_string(),
            note_markdown: "Single owner at a time".to_string(),
            tags: vec!["rust".to_string(), "memory".to_string()],
            mindmap: Some(MindMapInsertSpec {
                parent_id: None,
                x: 12.5,
                y: -34.25,
            }),
            now_ms: 2_000,
        })
        .unwrap();

    {
        let mut engine = StorageEngine::open(&db_path).unwrap();
        engine.apply_events_sync(&doc_events).unwrap();
        engine.apply_events_sync(&card_events).unwrap();
        engine.apply_events_sync(&[]).unwrap();
    }

    let reopened = StorageEngine::open(&db_path).unwrap();
    assert_eq!(reopened.journal_mode().unwrap(), "wal");
    assert!(reopened.foreign_keys_enabled().unwrap());
    assert_eq!(reopened.schema_version().unwrap(), 5);

    let loaded = reopened.load_snapshot().unwrap();
    assert_eq!(&loaded, state.snapshot());
}

#[test]
fn full_workspace_round_trip_with_all_entities_and_undo_redo_matches_snapshot() {
    let dir = TempDbDir::new("full_roundtrip");
    let db_path = dir.path("workspace.db");

    let engine = StorageEngine::open(&db_path).unwrap();
    let writer = StorageWriterHandle::spawn(engine, DEFAULT_DEBOUNCE_MS);
    let mut state = WorkspaceState::new();

    // 1. Register two documents and relocate the first one.
    let ev = state
        .apply(Command::RegisterDocument {
            doc_id: None,
            title: "DDIA".to_string(),
            file_path: "/old/ddia.pdf".to_string(),
            relative_path: Some("old/ddia.pdf".to_string()),
            format: DocumentFormat::Pdf,
            page_count: 50,
            fingerprint: sample_fingerprint("ddia"),
            now_ms: 1_000,
        })
        .unwrap();
    let doc1 = match &ev[0] {
        DomainEvent::DocumentRegistered(d) => d.id,
        other => panic!("unexpected event: {other:?}"),
    };
    writer.enqueue_events(ev).unwrap();

    let ev = state
        .apply(Command::RegisterDocument {
            doc_id: None,
            title: "SICP".to_string(),
            file_path: "/books/sicp.pdf".to_string(),
            relative_path: Some("books/sicp.pdf".to_string()),
            format: DocumentFormat::Pdf,
            page_count: 400,
            fingerprint: sample_fingerprint("sicp"),
            now_ms: 1_100,
        })
        .unwrap();
    let doc2 = match &ev[0] {
        DomainEvent::DocumentRegistered(d) => d.id,
        other => panic!("unexpected event: {other:?}"),
    };
    writer.enqueue_events(ev).unwrap();

    let ev = state
        .apply(Command::RelocateDocument {
            doc_id: doc1,
            new_path: "/new/location/ddia.pdf".to_string(),
            new_relative_path: Some("new/location/ddia.pdf".to_string()),
        })
        .unwrap();
    writer.enqueue_events(ev).unwrap();

    // 2. Create text excerpt + root mindmap node.
    let ev = state
        .apply(Command::CreateTextExcerpt {
            doc_id: doc1,
            page_idx: 4,
            char_start: 100,
            char_end: 185,
            quad_points: vec![
                quad_from_rect(0.1, 0.2, 0.4, 0.03),
                quad_from_rect(0.1, 0.24, 0.3, 0.03),
            ],
            style: AnnotationStyle::Highlight {
                color: AnnotationColor::Yellow,
            },
            excerpt_text: "Linearizability gives recency guarantees".to_string(),
            note_markdown: "Compare with serializability".to_string(),
            mindmap: Some(MindMapInsertSpec {
                parent_id: None,
                x: 0.0,
                y: 0.0,
            }),
            now_ms: 2_000,
        })
        .unwrap();
    let card_text = match &ev[1] {
        DomainEvent::CardCreated(c) => c.id,
        other => panic!("unexpected event: {other:?}"),
    };
    let node_root = match &ev[2] {
        DomainEvent::MindMapNodeCreated(n) => n.id,
        other => panic!("unexpected event: {other:?}"),
    };
    writer.enqueue_events(ev).unwrap();

    // 3. Create region excerpt + child mindmap node.
    let ev = state
        .apply(Command::CreateRegionExcerpt {
            doc_id: doc2,
            page_idx: 12,
            norm_rect: NormRect::new(0.15, 0.35, 0.5, 0.25).unwrap(),
            image_blob_hash: "deadbeef_png_hash".to_string(),
            caption: "Environment model diagram".to_string(),
            note_markdown: "Frames and closures".to_string(),
            mindmap: Some(MindMapInsertSpec {
                parent_id: Some(node_root),
                x: 200.0,
                y: 50.0,
            }),
            now_ms: 2_500,
        })
        .unwrap();
    let card_region = match &ev[1] {
        DomainEvent::CardCreated(c) => c.id,
        other => panic!("unexpected event: {other:?}"),
    };
    let node_mid = match &ev[2] {
        DomainEvent::MindMapNodeCreated(n) => n.id,
        other => panic!("unexpected event: {other:?}"),
    };
    writer.enqueue_events(ev).unwrap();

    // 4. Create standalone card + grandchild node + extra node referencing card_text.
    let ev = state
        .apply(Command::CreateStandaloneCard {
            title_or_excerpt: "Consensus Notes".to_string(),
            note_markdown: "Raft & Paxos overview".to_string(),
            tags: vec!["consensus".to_string(), "distributed".to_string()],
            mindmap: Some(MindMapInsertSpec {
                parent_id: Some(node_mid),
                x: 400.0,
                y: 80.0,
            }),
            now_ms: 3_000,
        })
        .unwrap();
    let card_standalone = match &ev[0] {
        DomainEvent::CardCreated(c) => c.id,
        other => panic!("unexpected event: {other:?}"),
    };
    let node_leaf = match &ev[1] {
        DomainEvent::MindMapNodeCreated(n) => n.id,
        other => panic!("unexpected event: {other:?}"),
    };
    writer.enqueue_events(ev).unwrap();

    let ev = state
        .apply(Command::AddCardToMindMap {
            card_id: card_text,
            parent_id: Some(node_mid),
            x: 380.0,
            y: -40.0,
            order_index: 2,
        })
        .unwrap();
    let node_extra = match &ev[0] {
        DomainEvent::MindMapNodeCreated(n) => n.id,
        other => panic!("unexpected event: {other:?}"),
    };
    writer.enqueue_events(ev).unwrap();

    // 5. Card links (including bidirectional and removal) before card updates so we verify
    //    CardUpdated does NOT cascade-delete mindmap_nodes or card_links!
    let ev = state
        .apply(Command::CreateCardLink {
            source_id: card_text,
            target_id: card_region,
            label: Some("contrasts_with".to_string()),
            now_ms: 3_500,
        })
        .unwrap();
    writer.enqueue_events(ev).unwrap();

    let ev = state
        .apply(Command::CreateCardLink {
            source_id: card_region,
            target_id: card_text,
            label: None,
            now_ms: 3_600,
        })
        .unwrap();
    writer.enqueue_events(ev).unwrap();

    let ev = state
        .apply(Command::CreateCardLink {
            source_id: card_text,
            target_id: card_standalone,
            label: Some("temporary".to_string()),
            now_ms: 3_700,
        })
        .unwrap();
    let temp_link = match &ev[0] {
        DomainEvent::CardLinkCreated(l) => l.id,
        other => panic!("unexpected event: {other:?}"),
    };
    writer.enqueue_events(ev).unwrap();

    let ev = state
        .apply(Command::RemoveCardLink { link_id: temp_link })
        .unwrap();
    writer.enqueue_events(ev).unwrap();

    // 6. Update card note & tags (card_text has 2 nodes and 2 card_links!).
    let ev = state
        .apply(Command::UpdateCardNote {
            card_id: card_text,
            note_markdown: "Updated: linearizability + total order".to_string(),
            now_ms: 4_000,
        })
        .unwrap();
    writer.enqueue_events(ev).unwrap();

    let ev = state
        .apply(Command::UpdateCardTags {
            card_id: card_text,
            tags: vec!["consistency".to_string(), "theory".to_string()],
            now_ms: 4_100,
        })
        .unwrap();
    writer.enqueue_events(ev).unwrap();

    // 7. Toggle collapse on a parent node that HAS children (must not trigger ON DELETE RESTRICT!).
    let ev = state
        .apply(Command::ToggleMindMapNodeCollapse { node_id: node_root })
        .unwrap();
    writer.enqueue_events(ev).unwrap();

    // 8. Reparent, layout, commit move, navigate (JumpToAnchor).
    let ev = state
        .apply(Command::ReparentMindMapNode {
            node_id: node_extra,
            new_parent_id: Some(node_root),
            new_order_index: 9,
        })
        .unwrap();
    writer.enqueue_events(ev).unwrap();

    let ev = state
        .apply(Command::ApplyMindMapLayout {
            positions: vec![(node_root, 10.0, 20.0), (node_mid, 110.0, 120.0)],
        })
        .unwrap();
    writer.enqueue_events(ev).unwrap();

    let ev = state
        .apply(Command::CommitMindMapNodeMove {
            node_id: node_leaf,
            from_x: 400.0,
            from_y: 80.0,
            to_x: 450.5,
            to_y: 95.25,
        })
        .unwrap();
    writer.enqueue_events(ev).unwrap();

    let nav_ev = state
        .apply(Command::NavigateToCardSource { card_id: card_text })
        .unwrap();
    assert!(matches!(nav_ev[0], DomainEvent::JumpToAnchor { .. }));
    writer.enqueue_events(nav_ev).unwrap();

    // 9. Remove node_mid with reparent_children = true, then undo, then redo,
    //    verifying cards and anchors remain preserved!
    let ev = state
        .apply(Command::RemoveMindMapNode {
            node_id: node_mid,
            reparent_children: true,
        })
        .unwrap();
    writer.enqueue_events(ev).unwrap();

    let ev = state.apply(Command::Undo).unwrap();
    writer.enqueue_events(ev).unwrap();

    // Also verify subtree removal (reparent_children = false) and Undo restores parents before children.
    let ev = state
        .apply(Command::RemoveMindMapNode {
            node_id: node_mid,
            reparent_children: false,
        })
        .unwrap();
    writer.enqueue_events(ev).unwrap();
    let ev = state.apply(Command::Undo).unwrap();
    writer.enqueue_events(ev).unwrap();

    let ev = state.apply(Command::Redo).unwrap();
    writer.enqueue_events(ev).unwrap();

    // Undo and redo a couple more steps to ensure Undo/Redo round-trip is exact.
    let ev = state.apply(Command::Undo).unwrap();
    writer.enqueue_events(ev).unwrap();
    let ev = state.apply(Command::Undo).unwrap();
    writer.enqueue_events(ev).unwrap();
    let ev = state.apply(Command::Redo).unwrap();
    writer.enqueue_events(ev).unwrap();

    // Create and undo a text excerpt (exercises MindMapNodeRemoved -> CardRemoved -> AnchorRemoved).
    let ev = state
        .apply(Command::CreateTextExcerpt {
            doc_id: doc1,
            page_idx: 0,
            char_start: 0,
            char_end: 5,
            quad_points: vec![NormQuad::from_rect(
                NormRect::new(0.2, 0.2, 0.1, 0.05).unwrap(),
            )],
            style: AnnotationStyle::Underline {
                color: AnnotationColor::Blue,
            },
            excerpt_text: "hello".to_string(),
            note_markdown: String::new(),
            mindmap: Some(MindMapInsertSpec {
                parent_id: Some(node_root),
                x: 1.0,
                y: 2.0,
            }),
            now_ms: 5_000,
        })
        .unwrap();
    writer.enqueue_events(ev).unwrap();
    let ev = state.apply(Command::Undo).unwrap();
    writer.enqueue_events(ev).unwrap();

    writer.flush().unwrap();
    writer.shutdown().unwrap();

    let reopened = StorageEngine::open(&db_path).unwrap();
    let loaded = reopened.load_snapshot().unwrap();
    assert_eq!(&loaded, state.snapshot());
    assert_eq!(loaded.documents.len(), 2);
    assert_eq!(loaded.anchors.len(), 2);
    assert_eq!(loaded.cards.len(), 3);
    assert_eq!(loaded.card_links.len(), 2);
}

#[test]
fn debounce_coalescing_commits_once_and_persists_final_position() {
    let dir = TempDbDir::new("debounce_coalesce");
    let db_path = dir.path("debounce.db");

    let engine = StorageEngine::open(&db_path).unwrap();
    let writer = StorageWriterHandle::spawn(engine, 120);

    let mut state = WorkspaceState::new();
    let ev = state
        .apply(Command::RegisterDocument {
            doc_id: None,
            title: "Book".to_string(),
            file_path: "/books/book.pdf".to_string(),
            relative_path: None,
            format: DocumentFormat::Pdf,
            page_count: 5,
            fingerprint: sample_fingerprint("book"),
            now_ms: 100,
        })
        .unwrap();
    writer.enqueue_events(ev).unwrap();

    let ev = state
        .apply(Command::CreateStandaloneCard {
            title_or_excerpt: "Root".to_string(),
            note_markdown: String::new(),
            tags: vec![],
            mindmap: Some(MindMapInsertSpec {
                parent_id: None,
                x: 0.0,
                y: 0.0,
            }),
            now_ms: 200,
        })
        .unwrap();
    let node_id = match &ev[1] {
        DomainEvent::MindMapNodeCreated(n) => n.id,
        other => panic!("unexpected event: {other:?}"),
    };
    writer.enqueue_events(ev).unwrap();

    let ev = state
        .apply(Command::CreateStandaloneCard {
            title_or_excerpt: "Sibling".to_string(),
            note_markdown: String::new(),
            tags: vec![],
            mindmap: Some(MindMapInsertSpec {
                parent_id: None,
                x: 5.0,
                y: 5.0,
            }),
            now_ms: 210,
        })
        .unwrap();
    let node_two = match &ev[1] {
        DomainEvent::MindMapNodeCreated(n) => n.id,
        other => panic!("unexpected event: {other:?}"),
    };
    writer.enqueue_events(ev).unwrap();
    writer.flush().unwrap();

    let tx0 = writer.committed_tx_count();
    assert_eq!(tx0, 3);

    // Rapidly enqueue 20 debounced moves for node_id (plus moves for node_two) within ~40ms.
    let mut final_x = 0.0_f32;
    let mut final_y = 0.0_f32;
    for i in 1..=20 {
        final_x = (i as f32) * 12.5;
        final_y = (i as f32) * -7.25;
        let move_ev = state
            .apply(Command::MoveMindMapNode {
                node_id,
                x: final_x,
                y: final_y,
            })
            .unwrap();
        writer.enqueue_events(move_ev).unwrap();
        if i % 5 == 0 {
            let move_two = state
                .apply(Command::MoveMindMapNode {
                    node_id: node_two,
                    x: final_x + 1.0,
                    y: final_y - 1.0,
                })
                .unwrap();
            writer.enqueue_events(move_two).unwrap();
        }
        thread::sleep(Duration::from_millis(2));
    }

    // Should still be coalescing before the 120ms quiet timer expires.
    assert_eq!(writer.committed_tx_count(), tx0);

    // Wait comfortably past the 120ms debounce window after the last event.
    thread::sleep(Duration::from_millis(240));

    assert_eq!(writer.committed_tx_count(), tx0 + 1);

    // Verify from a separate read connection on disk while writer is still alive (WAL mode!).
    let reader = StorageEngine::open(&db_path).unwrap();
    let snapshot = reader.load_snapshot().unwrap();
    let persisted_node = &snapshot.mindmap_nodes[&node_id];
    assert_eq!(persisted_node.x, final_x);
    assert_eq!(persisted_node.y, final_y);
    let persisted_two = &snapshot.mindmap_nodes[&node_two];
    assert_eq!(persisted_two.x, final_x + 1.0);
    assert_eq!(persisted_two.y, final_y - 1.0);

    writer.shutdown().unwrap();
}

#[test]
fn flush_immediately_commits_pending_debounced_moves_before_timer_expires() {
    let dir = TempDbDir::new("flush_immediate");
    let db_path = dir.path("flush.db");

    let engine = StorageEngine::open(&db_path).unwrap();
    // Very long debounce so timer cannot expire naturally during the test.
    let writer = StorageWriterHandle::spawn(engine, 30_000);

    let mut state = WorkspaceState::new();
    let ev = state
        .apply(Command::CreateStandaloneCard {
            title_or_excerpt: "Card".to_string(),
            note_markdown: String::new(),
            tags: vec![],
            mindmap: Some(MindMapInsertSpec {
                parent_id: None,
                x: 1.0,
                y: 2.0,
            }),
            now_ms: 10,
        })
        .unwrap();
    let node_id = match &ev[1] {
        DomainEvent::MindMapNodeCreated(n) => n.id,
        other => panic!("unexpected event: {other:?}"),
    };
    writer.enqueue_events(ev).unwrap();
    writer.flush().unwrap();

    let tx0 = writer.committed_tx_count();

    for i in 1..=5 {
        let ev = state
            .apply(Command::MoveMindMapNode {
                node_id,
                x: 100.0 + i as f32,
                y: 200.0 + i as f32,
            })
            .unwrap();
        writer.enqueue_events(ev).unwrap();
    }

    assert_eq!(writer.committed_tx_count(), tx0);
    writer.flush().unwrap();
    assert_eq!(writer.committed_tx_count(), tx0 + 1);

    let reader = StorageEngine::open(&db_path).unwrap();
    let node = &reader.load_snapshot().unwrap().mindmap_nodes[&node_id];
    assert_eq!(node.x, 105.0);
    assert_eq!(node.y, 205.0);

    // Calling flush again with nothing pending must not commit an empty transaction.
    writer.flush().unwrap();
    assert_eq!(writer.committed_tx_count(), tx0 + 1);

    writer.shutdown().unwrap();
}

#[test]
fn structural_event_flushes_pending_moves_in_single_transaction_and_jump_is_noop() {
    let dir = TempDbDir::new("structural_flush");
    let db_path = dir.path("structural.db");

    let engine = StorageEngine::open(&db_path).unwrap();
    let writer = StorageWriterHandle::spawn(engine, 30_000);

    let mut state = WorkspaceState::new();
    let ev = state
        .apply(Command::RegisterDocument {
            doc_id: None,
            title: "Paper".to_string(),
            file_path: "/paper.pdf".to_string(),
            relative_path: None,
            format: DocumentFormat::Pdf,
            page_count: 3,
            fingerprint: sample_fingerprint("paper"),
            now_ms: 10,
        })
        .unwrap();
    let doc_id = match &ev[0] {
        DomainEvent::DocumentRegistered(d) => d.id,
        other => panic!("unexpected event: {other:?}"),
    };
    writer.enqueue_events(ev).unwrap();

    let ev = state
        .apply(Command::CreateTextExcerpt {
            doc_id,
            page_idx: 0,
            char_start: 0,
            char_end: 10,
            quad_points: vec![quad_from_rect(0.1, 0.1, 0.2, 0.05)],
            style: AnnotationStyle::Highlight {
                color: AnnotationColor::Green,
            },
            excerpt_text: "Abstract".to_string(),
            note_markdown: String::new(),
            mindmap: Some(MindMapInsertSpec {
                parent_id: None,
                x: 0.0,
                y: 0.0,
            }),
            now_ms: 20,
        })
        .unwrap();
    let card_id = match &ev[1] {
        DomainEvent::CardCreated(c) => c.id,
        other => panic!("unexpected event: {other:?}"),
    };
    let node_id = match &ev[2] {
        DomainEvent::MindMapNodeCreated(n) => n.id,
        other => panic!("unexpected event: {other:?}"),
    };
    writer.enqueue_events(ev).unwrap();
    writer.flush().unwrap();

    let tx0 = writer.committed_tx_count();

    // Standalone JumpToAnchor with no pending moves should not commit any transaction.
    let nav = state
        .apply(Command::NavigateToCardSource { card_id })
        .unwrap();
    writer.enqueue_events(nav).unwrap();
    writer.flush().unwrap();
    assert_eq!(writer.committed_tx_count(), tx0);

    // Queue a debounced move, then immediately queue a structural event.
    let mv = state
        .apply(Command::MoveMindMapNode {
            node_id,
            x: 777.0,
            y: 888.0,
        })
        .unwrap();
    writer.enqueue_events(mv).unwrap();

    let structural = state
        .apply(Command::CreateStandaloneCard {
            title_or_excerpt: "Followup".to_string(),
            note_markdown: String::new(),
            tags: vec![],
            mindmap: None,
            now_ms: 30,
        })
        .unwrap();
    writer.enqueue_events(structural).unwrap();
    writer.flush().unwrap();

    // Both the pending debounced move AND the structural event committed in ONE transaction.
    assert_eq!(writer.committed_tx_count(), tx0 + 1);

    let reader = StorageEngine::open(&db_path).unwrap();
    let snap = reader.load_snapshot().unwrap();
    assert_eq!(snap.mindmap_nodes[&node_id].x, 777.0);
    assert_eq!(snap.mindmap_nodes[&node_id].y, 888.0);
    assert_eq!(snap.cards.len(), 2);

    writer.shutdown().unwrap();
}

#[test]
fn drop_flushes_pending_debounced_moves_and_joins_worker_thread() {
    let dir = TempDbDir::new("drop_flush");
    let db_path = dir.path("drop_flush.db");

    let mut state = WorkspaceState::new();
    let ev = state
        .apply(Command::CreateStandaloneCard {
            title_or_excerpt: "DropTest".to_string(),
            note_markdown: String::new(),
            tags: vec![],
            mindmap: Some(MindMapInsertSpec {
                parent_id: None,
                x: 0.0,
                y: 0.0,
            }),
            now_ms: 10,
        })
        .unwrap();
    let node_id = match &ev[1] {
        DomainEvent::MindMapNodeCreated(n) => n.id,
        other => panic!("unexpected event: {other:?}"),
    };

    {
        let engine = StorageEngine::open(&db_path).unwrap();
        let writer = StorageWriterHandle::spawn(engine, 30_000);
        writer.enqueue_events(ev).unwrap();
        let mv = state
            .apply(Command::MoveMindMapNode {
                node_id,
                x: 555.5,
                y: -666.25,
            })
            .unwrap();
        writer.enqueue_events(mv).unwrap();
        // Drop without calling flush() or shutdown().
    }

    let reopened = StorageEngine::open(&db_path).unwrap();
    let snap = reopened.load_snapshot().unwrap();
    assert_eq!(snap.mindmap_nodes[&node_id].x, 555.5);
    assert_eq!(snap.mindmap_nodes[&node_id].y, -666.25);
}

#[test]
fn apply_events_sync_rolls_back_atomically_on_constraint_error() {
    let mut engine = StorageEngine::open_in_memory().unwrap();

    let card = Card {
        id: CardId::new(),
        seq_no: 1,
        anchor_id: None,
        extra_anchor_ids: vec![],
        custom_title: None,
        color: None,
        excerpt_text: "Valid card".to_string(),
        note_markdown: String::new(),
        tags: vec![],
        created_at_ms: 1,
        updated_at_ms: 1,
    };
    let bad_self_link = CardLink {
        id: LinkId::new(),
        source_id: card.id,
        target_id: card.id,
        label: None,
        created_at_ms: 2,
    };

    let err = engine
        .apply_events_sync(&[
            DomainEvent::CardCreated(card.clone()),
            DomainEvent::CardLinkCreated(bad_self_link),
        ])
        .unwrap_err();
    assert!(matches!(err, StorageError::Sqlite(_)));

    let snapshot = engine.load_snapshot().unwrap();
    assert!(snapshot.cards.is_empty());
    assert!(snapshot.card_links.is_empty());
}

#[test]
fn upgrades_v1_sqlite_file_on_disk_to_v2_preserving_all_rows() {
    let dir = TempDbDir::new("v1_to_v2_upgrade");
    let db_path = dir.path("legacy_v1.db");

    let doc_id = DocumentId::new();
    let anchor_id = AnchorId::new();
    let card1_id = CardId::new();
    let card2_id = CardId::new();
    let node1_id = MindMapNodeId::new();
    let link_id = LinkId::new();

    let payload = AnchorPayload::Text {
        char_start: 10,
        char_end: 42,
        quad_points: vec![quad_from_rect(0.1, 0.2, 0.3, 0.04)],
        style: AnnotationStyle::Highlight {
            color: AnnotationColor::Yellow,
        },
    };
    let payload_json = serde_json::to_string(&payload).unwrap();

    // Create a genuine schema v1 database on disk without cards.title, cards.color, or card_anchors.
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA foreign_keys = ON;

            CREATE TABLE schema_migrations (
                version INTEGER PRIMARY KEY,
                applied_at_ms INTEGER NOT NULL
            );
            CREATE TABLE documents (
                id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                file_path TEXT NOT NULL UNIQUE,
                page_count INTEGER NOT NULL,
                file_size INTEGER NOT NULL,
                head_tail_blake3 TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL
            );
            CREATE TABLE anchors (
                id TEXT PRIMARY KEY,
                doc_id TEXT NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
                page_idx INTEGER NOT NULL,
                kind TEXT NOT NULL,
                payload_json TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL
            );
            CREATE TABLE cards (
                id TEXT PRIMARY KEY,
                anchor_id TEXT REFERENCES anchors(id) ON DELETE SET NULL,
                excerpt_text TEXT NOT NULL,
                note_markdown TEXT NOT NULL,
                tags_json TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );
            CREATE TABLE mindmap_nodes (
                id TEXT PRIMARY KEY,
                card_id TEXT NOT NULL REFERENCES cards(id) ON DELETE CASCADE,
                parent_id TEXT REFERENCES mindmap_nodes(id) ON DELETE RESTRICT,
                x REAL NOT NULL,
                y REAL NOT NULL,
                collapsed INTEGER NOT NULL,
                order_index INTEGER NOT NULL
            );
            CREATE TABLE card_links (
                id TEXT PRIMARY KEY,
                source_id TEXT NOT NULL REFERENCES cards(id) ON DELETE CASCADE,
                target_id TEXT NOT NULL REFERENCES cards(id) ON DELETE CASCADE,
                label TEXT,
                created_at_ms INTEGER NOT NULL,
                UNIQUE(source_id, target_id),
                CHECK(source_id != target_id)
            );
            INSERT INTO schema_migrations (version, applied_at_ms) VALUES (1, 1000);
            ",
        )
        .unwrap();

        conn.execute(
            "INSERT INTO documents (id, title, file_path, page_count, file_size, head_tail_blake3, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            rusqlite::params![
                doc_id.to_string(),
                "Legacy PDF",
                "/legacy/doc.pdf",
                25_i64,
                12_345_i64,
                "legacy_blake3",
                1_000_i64,
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO anchors (id, doc_id, page_idx, kind, payload_json, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            rusqlite::params![
                anchor_id.to_string(),
                doc_id.to_string(),
                3_i64,
                "text",
                payload_json,
                1_100_i64,
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO cards (id, anchor_id, excerpt_text, note_markdown, tags_json, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            rusqlite::params![
                card1_id.to_string(),
                anchor_id.to_string(),
                "Legacy excerpt",
                "Legacy note",
                r#"["v1"]"#,
                1_200_i64,
                1_250_i64,
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO cards (id, anchor_id, excerpt_text, note_markdown, tags_json, created_at_ms, updated_at_ms)
             VALUES (?1, NULL, ?2, ?3, ?4, ?5, ?6)",
            rusqlite::params![
                card2_id.to_string(),
                "Standalone v1 card",
                "",
                "[]",
                1_300_i64,
                1_300_i64,
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO mindmap_nodes (id, card_id, parent_id, x, y, collapsed, order_index)
             VALUES (?1, ?2, NULL, ?3, ?4, ?5, ?6)",
            rusqlite::params![
                node1_id.to_string(),
                card1_id.to_string(),
                42.5_f64,
                -18.25_f64,
                1_i64,
                0_i64,
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO card_links (id, source_id, target_id, label, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![
                link_id.to_string(),
                card1_id.to_string(),
                card2_id.to_string(),
                "legacy_ref",
                1_400_i64,
            ],
        )
        .unwrap();
    }

    // Open with StorageEngine: should seamlessly migrate v1 -> v2 -> v3 -> v4 -> v5 in place.
    let engine = StorageEngine::open(&db_path).unwrap();
    assert_eq!(engine.schema_version().unwrap(), 5);
    assert_eq!(engine.journal_mode().unwrap(), "wal");
    assert!(engine.foreign_keys_enabled().unwrap());

    let snap = engine.load_snapshot().unwrap();
    assert_eq!(snap.documents.len(), 1);
    assert_eq!(snap.documents[&doc_id].format, DocumentFormat::Pdf);
    assert_eq!(snap.anchors.len(), 1);
    assert_eq!(snap.cards.len(), 2);
    assert_eq!(snap.mindmap_nodes.len(), 1);
    assert_eq!(snap.card_links.len(), 1);
    assert_eq!(snap.next_card_seq_no, 3);

    let c1 = &snap.cards[&card1_id];
    assert_eq!(c1.seq_no, 1);
    assert_eq!(c1.anchor_id, Some(anchor_id));
    assert_eq!(c1.custom_title, None);
    assert_eq!(c1.color, None);
    assert!(c1.extra_anchor_ids.is_empty());
    assert_eq!(c1.excerpt_text, "Legacy excerpt");
    assert_eq!(c1.tags, vec!["v1".to_string()]);

    let c2 = &snap.cards[&card2_id];
    assert_eq!(c2.seq_no, 2);
    assert_eq!(c2.anchor_id, None);
    assert_eq!(c2.custom_title, None);
    assert_eq!(c2.color, None);
    assert!(c2.extra_anchor_ids.is_empty());

    let n1 = &snap.mindmap_nodes[&node1_id];
    assert!(n1.collapsed);
    assert_eq!(n1.x, 42.5);
    assert_eq!(n1.y, -18.25);

    drop(engine);

    // Reopening the upgraded v5 DB is idempotent.
    let reopened = StorageEngine::open(&db_path).unwrap();
    assert_eq!(reopened.schema_version().unwrap(), 5);
    assert_eq!(reopened.load_snapshot().unwrap(), snap);
}

#[test]
fn round_trip_v2_mindmap_interactions_and_atomic_undo_matches_snapshot() {
    let dir = TempDbDir::new("v2_interactions");
    let db_path = dir.path("v2_workspace.db");

    let engine = StorageEngine::open(&db_path).unwrap();
    let writer = StorageWriterHandle::spawn(engine, DEFAULT_DEBOUNCE_MS);
    let mut state = WorkspaceState::new();

    // Register a document and create three text excerpts on the mind map.
    let ev = state
        .apply(Command::RegisterDocument {
            doc_id: None,
            title: "MarginNote Study".to_string(),
            file_path: "/docs/study.pdf".to_string(),
            relative_path: Some("study.pdf".to_string()),
            format: DocumentFormat::Pdf,
            page_count: 30,
            fingerprint: sample_fingerprint("study"),
            now_ms: 1_000,
        })
        .unwrap();
    let doc_id = match &ev[0] {
        DomainEvent::DocumentRegistered(d) => d.id,
        other => panic!("unexpected event: {other:?}"),
    };
    writer.enqueue_events(ev).unwrap();

    let ev = state
        .apply(Command::CreateTextExcerpt {
            doc_id,
            page_idx: 1,
            char_start: 0,
            char_end: 20,
            quad_points: vec![quad_from_rect(0.1, 0.1, 0.3, 0.04)],
            style: AnnotationStyle::Highlight {
                color: AnnotationColor::Yellow,
            },
            excerpt_text: "First excerpt".to_string(),
            note_markdown: "Note 1".to_string(),
            mindmap: Some(MindMapInsertSpec {
                parent_id: None,
                x: 0.0,
                y: 0.0,
            }),
            now_ms: 2_000,
        })
        .unwrap();
    let anchor1 = match &ev[0] {
        DomainEvent::AnchorCreated(a) => a.id,
        other => panic!("unexpected event: {other:?}"),
    };
    let card1 = match &ev[1] {
        DomainEvent::CardCreated(c) => c.id,
        other => panic!("unexpected event: {other:?}"),
    };
    let node1 = match &ev[2] {
        DomainEvent::MindMapNodeCreated(n) => n.id,
        other => panic!("unexpected event: {other:?}"),
    };
    writer.enqueue_events(ev).unwrap();

    let ev = state
        .apply(Command::CreateTextExcerpt {
            doc_id,
            page_idx: 2,
            char_start: 20,
            char_end: 45,
            quad_points: vec![quad_from_rect(0.2, 0.3, 0.4, 0.04)],
            style: AnnotationStyle::Underline {
                color: AnnotationColor::Blue,
            },
            excerpt_text: "Second excerpt".to_string(),
            note_markdown: "Note 2".to_string(),
            mindmap: Some(MindMapInsertSpec {
                parent_id: None,
                x: 200.0,
                y: 0.0,
            }),
            now_ms: 2_100,
        })
        .unwrap();
    let anchor2 = match &ev[0] {
        DomainEvent::AnchorCreated(a) => a.id,
        other => panic!("unexpected event: {other:?}"),
    };
    let card2 = match &ev[1] {
        DomainEvent::CardCreated(c) => c.id,
        other => panic!("unexpected event: {other:?}"),
    };
    let node2 = match &ev[2] {
        DomainEvent::MindMapNodeCreated(n) => n.id,
        other => panic!("unexpected event: {other:?}"),
    };
    writer.enqueue_events(ev).unwrap();

    let ev = state
        .apply(Command::CreateTextExcerpt {
            doc_id,
            page_idx: 3,
            char_start: 50,
            char_end: 80,
            quad_points: vec![quad_from_rect(0.15, 0.5, 0.35, 0.04)],
            style: AnnotationStyle::Highlight {
                color: AnnotationColor::Green,
            },
            excerpt_text: "Third excerpt".to_string(),
            note_markdown: "Note 3".to_string(),
            mindmap: Some(MindMapInsertSpec {
                parent_id: None,
                x: 400.0,
                y: 0.0,
            }),
            now_ms: 2_200,
        })
        .unwrap();
    let anchor3 = match &ev[0] {
        DomainEvent::AnchorCreated(a) => a.id,
        other => panic!("unexpected event: {other:?}"),
    };
    let card3 = match &ev[1] {
        DomainEvent::CardCreated(c) => c.id,
        other => panic!("unexpected event: {other:?}"),
    };
    let node3 = match &ev[2] {
        DomainEvent::MindMapNodeCreated(n) => n.id,
        other => panic!("unexpected event: {other:?}"),
    };
    writer.enqueue_events(ev).unwrap();

    // 1. SetCardTitle
    let ev = state
        .apply(Command::SetCardTitle {
            card_id: card1,
            title: Some("Core Concept".to_string()),
            now_ms: 3_000,
        })
        .unwrap();
    writer.enqueue_events(ev).unwrap();

    // 2. SetCardsColor (must persist both Card.color AND AnchorUpdated highlight/underline color)
    let ev = state
        .apply(Command::SetCardsColor {
            card_ids: vec![card1, card2],
            color: AnnotationColor::Purple,
            now_ms: 3_100,
        })
        .unwrap();
    assert!(ev
        .iter()
        .any(|e| matches!(e, DomainEvent::AnchorUpdated(_))));
    writer.enqueue_events(ev).unwrap();

    // 3. MergeCards (source = node2 into target = node1 => 1 Card : 2 Anchors in card_anchors)
    let ev = state
        .apply(Command::MergeCards {
            source_node_id: node2,
            target_node_id: node1,
            now_ms: 3_200,
        })
        .unwrap();
    writer.enqueue_events(ev).unwrap();
    writer.flush().unwrap();

    // Verify intermediate persisted state on disk before Undo:
    {
        let reader = StorageEngine::open(&db_path).unwrap();
        let snap = reader.load_snapshot().unwrap();
        assert_eq!(&snap, state.snapshot());
        let merged = &snap.cards[&card1];
        assert_eq!(merged.custom_title.as_deref(), Some("Core Concept"));
        assert_eq!(merged.color, Some(AnnotationColor::Purple));
        assert_eq!(merged.anchor_id, Some(anchor1));
        assert_eq!(merged.extra_anchor_ids, vec![anchor2]);
        assert!(!snap.cards.contains_key(&card2));
        match &snap.anchors[&anchor1].payload {
            AnchorPayload::Text { style, .. } => {
                assert_eq!(style.color(), AnnotationColor::Purple);
            }
            other => panic!("expected text anchor, got {other:?}"),
        }
        match &snap.anchors[&anchor2].payload {
            AnchorPayload::Text { style, .. } => {
                assert_eq!(style.color(), AnnotationColor::Purple);
            }
            other => panic!("expected text anchor, got {other:?}"),
        }
    }

    // Also merge node3 into node1 to verify deterministic multi-row card_anchors ordering!
    let ev = state
        .apply(Command::MergeCards {
            source_node_id: node3,
            target_node_id: node1,
            now_ms: 3_250,
        })
        .unwrap();
    writer.enqueue_events(ev).unwrap();
    writer.flush().unwrap();

    {
        let reader = StorageEngine::open(&db_path).unwrap();
        let snap = reader.load_snapshot().unwrap();
        assert_eq!(&snap, state.snapshot());
        assert_eq!(snap.cards[&card1].extra_anchor_ids, vec![anchor2, anchor3]);
    }

    // Undo second merge so node3 is back on the mind map for grouping & batch removal.
    let ev = state.apply(Command::Undo).unwrap();
    writer.enqueue_events(ev).unwrap();

    // 4. GroupMindMapNodes (group node1 + node3 under a new parent)
    let ev = state
        .apply(Command::GroupMindMapNodes {
            node_ids: vec![node1, node3],
            group_title: "Chapter 1 Group".to_string(),
            now_ms: 3_300,
        })
        .unwrap();
    let group_node_id = ev
        .iter()
        .find_map(|e| match e {
            DomainEvent::MindMapNodeCreated(n) => Some(n.id),
            _ => None,
        })
        .expect("GroupMindMapNodes must create a parent MindMapNode");
    writer.enqueue_events(ev).unwrap();

    // 5. ToggleMindMapNodeCollapse on the new group parent (collapsed = true)
    let ev = state
        .apply(Command::ToggleMindMapNodeCollapse {
            node_id: group_node_id,
        })
        .unwrap();
    writer.enqueue_events(ev).unwrap();
    writer.flush().unwrap();

    {
        let reader = StorageEngine::open(&db_path).unwrap();
        let snap = reader.load_snapshot().unwrap();
        assert_eq!(&snap, state.snapshot());
        assert!(snap.mindmap_nodes[&group_node_id].collapsed);
        assert_eq!(snap.mindmap_nodes[&node1].parent_id, Some(group_node_id));
        assert_eq!(snap.mindmap_nodes[&node3].parent_id, Some(group_node_id));
    }

    // 6. BatchRemoveMindMapNodes (cascade remove group_node_id subtree)
    let ev = state
        .apply(Command::BatchRemoveMindMapNodes {
            node_ids: vec![group_node_id],
            cascade: true,
        })
        .unwrap();
    writer.enqueue_events(ev).unwrap();
    writer.flush().unwrap();

    {
        let reader = StorageEngine::open(&db_path).unwrap();
        let snap = reader.load_snapshot().unwrap();
        assert_eq!(&snap, state.snapshot());
        assert!(snap.mindmap_nodes.is_empty());
        // Cards and anchors must remain intact after removing mind map nodes.
        assert!(snap.cards.contains_key(&card1));
        assert!(snap.cards.contains_key(&card3));
    }

    // 7. Atomic Undo chain: undo BatchRemove, ToggleCollapse, Group, Merge, SetCardsColor, SetCardTitle!
    for _ in 0..6 {
        let ev = state.apply(Command::Undo).unwrap();
        writer.enqueue_events(ev).unwrap();
    }
    writer.flush().unwrap();
    writer.shutdown().unwrap();

    let reopened = StorageEngine::open(&db_path).unwrap();
    let loaded = reopened.load_snapshot().unwrap();
    assert_eq!(&loaded, state.snapshot());

    // After undoing all 6 operations, card1/card2/card3 and their original colors are restored!
    assert_eq!(loaded.cards[&card1].custom_title, None);
    assert_eq!(loaded.cards[&card1].color, Some(AnnotationColor::Yellow));
    assert_eq!(loaded.cards[&card2].color, Some(AnnotationColor::Blue));
    assert!(loaded.cards[&card1].extra_anchor_ids.is_empty());
    assert!(loaded.cards.contains_key(&card2));
    assert!(loaded.cards.contains_key(&card3));
    match &loaded.anchors[&anchor1].payload {
        AnchorPayload::Text { style, .. } => assert_eq!(style.color(), AnnotationColor::Yellow),
        other => panic!("expected text anchor, got {other:?}"),
    }
    match &loaded.anchors[&anchor2].payload {
        AnchorPayload::Text { style, .. } => assert_eq!(style.color(), AnnotationColor::Blue),
        other => panic!("expected text anchor, got {other:?}"),
    }
}

#[test]
fn round_trip_delete_card_permanently_update_region_and_remove_document() {
    let dir = TempDbDir::new("delete_region_remove_doc");
    let db_path = dir.path("workspace.db");

    let engine = StorageEngine::open(&db_path).unwrap();
    let writer = StorageWriterHandle::spawn(engine, DEFAULT_DEBOUNCE_MS);
    let mut state = WorkspaceState::new();

    // Register two documents.
    let ev = state
        .apply(Command::RegisterDocument {
            doc_id: None,
            title: "Doc One".to_string(),
            file_path: "/docs/doc1.pdf".to_string(),
            relative_path: Some("doc1.pdf".to_string()),
            format: DocumentFormat::Pdf,
            page_count: 20,
            fingerprint: sample_fingerprint("doc1"),
            now_ms: 1_000,
        })
        .unwrap();
    let doc1 = match &ev[0] {
        DomainEvent::DocumentRegistered(d) => d.id,
        other => panic!("unexpected event: {other:?}"),
    };
    writer.enqueue_events(ev).unwrap();

    let ev = state
        .apply(Command::RegisterDocument {
            doc_id: None,
            title: "Doc Two".to_string(),
            file_path: "/docs/doc2.pdf".to_string(),
            relative_path: Some("doc2.pdf".to_string()),
            format: DocumentFormat::Pdf,
            page_count: 15,
            fingerprint: sample_fingerprint("doc2"),
            now_ms: 1_100,
        })
        .unwrap();
    let doc2 = match &ev[0] {
        DomainEvent::DocumentRegistered(d) => d.id,
        other => panic!("unexpected event: {other:?}"),
    };
    writer.enqueue_events(ev).unwrap();

    // 1. Region excerpt + SetCardsColor + UpdateRegionAnchorRect.
    let ev = state
        .apply(Command::CreateRegionExcerpt {
            doc_id: doc1,
            page_idx: 2,
            norm_rect: NormRect::new(0.1, 0.15, 0.3, 0.2).unwrap(),
            image_blob_hash: "initial_region_hash".to_string(),
            caption: "Figure 1".to_string(),
            note_markdown: "Initial region note".to_string(),
            mindmap: Some(MindMapInsertSpec {
                parent_id: None,
                x: 0.0,
                y: 0.0,
            }),
            now_ms: 2_000,
        })
        .unwrap();
    let region_anchor = match &ev[0] {
        DomainEvent::AnchorCreated(a) => a.id,
        other => panic!("unexpected event: {other:?}"),
    };
    let region_card = match &ev[1] {
        DomainEvent::CardCreated(c) => c.id,
        other => panic!("unexpected event: {other:?}"),
    };
    let region_node = match &ev[2] {
        DomainEvent::MindMapNodeCreated(n) => n.id,
        other => panic!("unexpected event: {other:?}"),
    };
    writer.enqueue_events(ev).unwrap();

    let ev = state
        .apply(Command::SetCardsColor {
            card_ids: vec![region_card],
            color: AnnotationColor::Pink,
            now_ms: 2_100,
        })
        .unwrap();
    writer.enqueue_events(ev).unwrap();

    let updated_rect = NormRect::new(0.2, 0.25, 0.45, 0.35).unwrap();
    let ev = state
        .apply(Command::UpdateRegionAnchorRect {
            anchor_id: region_anchor,
            norm_rect: updated_rect,
            image_blob_hash: "recropped_region_hash".to_string(),
            now_ms: 2_200,
        })
        .unwrap();
    writer.enqueue_events(ev).unwrap();
    writer.flush().unwrap();

    {
        let reader = StorageEngine::open(&db_path).unwrap();
        let snap = reader.load_snapshot().unwrap();
        assert_eq!(&snap, state.snapshot());
        assert_eq!(snap.cards[&region_card].color, Some(AnnotationColor::Pink));
        match &snap.anchors[&region_anchor].payload {
            AnchorPayload::Region {
                norm_rect,
                image_blob_hash,
                color,
            } => {
                assert_eq!(*norm_rect, updated_rect);
                assert_eq!(image_blob_hash, "recropped_region_hash");
                assert_eq!(*color, Some(AnnotationColor::Pink));
            }
            other => panic!("expected region anchor, got {other:?}"),
        }
    }

    // 2. DeleteCardPermanently + Undo + Redo (with child node reparenting and card link).
    let ev = state
        .apply(Command::CreateTextExcerpt {
            doc_id: doc1,
            page_idx: 3,
            char_start: 10,
            char_end: 40,
            quad_points: vec![quad_from_rect(0.1, 0.4, 0.5, 0.04)],
            style: AnnotationStyle::Highlight {
                color: AnnotationColor::Green,
            },
            excerpt_text: "Pure doc1 excerpt".to_string(),
            note_markdown: "Will be deleted permanently".to_string(),
            mindmap: Some(MindMapInsertSpec {
                parent_id: Some(region_node),
                x: 200.0,
                y: 0.0,
            }),
            now_ms: 2_300,
        })
        .unwrap();
    let doc1_text_anchor = match &ev[0] {
        DomainEvent::AnchorCreated(a) => a.id,
        other => panic!("unexpected event: {other:?}"),
    };
    let doc1_text_card = match &ev[1] {
        DomainEvent::CardCreated(c) => c.id,
        other => panic!("unexpected event: {other:?}"),
    };
    let doc1_text_node = match &ev[2] {
        DomainEvent::MindMapNodeCreated(n) => n.id,
        other => panic!("unexpected event: {other:?}"),
    };
    writer.enqueue_events(ev).unwrap();

    let ev = state
        .apply(Command::CreateStandaloneCard {
            title_or_excerpt: "Surviving child".to_string(),
            note_markdown: "Should survive reparenting".to_string(),
            tags: vec!["keep".to_string()],
            mindmap: Some(MindMapInsertSpec {
                parent_id: Some(doc1_text_node),
                x: 400.0,
                y: 0.0,
            }),
            now_ms: 2_400,
        })
        .unwrap();
    let standalone_card = match &ev[0] {
        DomainEvent::CardCreated(c) => c.id,
        other => panic!("unexpected event: {other:?}"),
    };
    let standalone_node = match &ev[1] {
        DomainEvent::MindMapNodeCreated(n) => n.id,
        other => panic!("unexpected event: {other:?}"),
    };
    writer.enqueue_events(ev).unwrap();

    let ev = state
        .apply(Command::CreateCardLink {
            source_id: doc1_text_card,
            target_id: standalone_card,
            label: Some("explains".to_string()),
            now_ms: 2_500,
        })
        .unwrap();
    let link_id = match &ev[0] {
        DomainEvent::CardLinkCreated(l) => l.id,
        other => panic!("unexpected event: {other:?}"),
    };
    writer.enqueue_events(ev).unwrap();

    // Permanently delete doc1_text_card.
    let ev = state
        .apply(Command::DeleteCardPermanently {
            card_id: doc1_text_card,
        })
        .unwrap();
    writer.enqueue_events(ev).unwrap();
    writer.flush().unwrap();

    {
        let reader = StorageEngine::open(&db_path).unwrap();
        let snap = reader.load_snapshot().unwrap();
        assert_eq!(&snap, state.snapshot());
        assert!(!snap.cards.contains_key(&doc1_text_card));
        assert!(!snap.anchors.contains_key(&doc1_text_anchor));
        assert!(!snap.mindmap_nodes.contains_key(&doc1_text_node));
        assert!(!snap.card_links.contains_key(&link_id));
        assert_eq!(
            snap.mindmap_nodes[&standalone_node].parent_id,
            Some(region_node)
        );
    }

    // Undo DeleteCardPermanently -> restores anchor, card, node, child parent, and link.
    let ev = state.apply(Command::Undo).unwrap();
    writer.enqueue_events(ev).unwrap();
    writer.flush().unwrap();

    {
        let reader = StorageEngine::open(&db_path).unwrap();
        let snap = reader.load_snapshot().unwrap();
        assert_eq!(&snap, state.snapshot());
        assert!(snap.cards.contains_key(&doc1_text_card));
        assert!(snap.anchors.contains_key(&doc1_text_anchor));
        assert!(snap.mindmap_nodes.contains_key(&doc1_text_node));
        assert!(snap.card_links.contains_key(&link_id));
        assert_eq!(
            snap.mindmap_nodes[&standalone_node].parent_id,
            Some(doc1_text_node)
        );
    }

    // Redo DeleteCardPermanently -> removes them again.
    let ev = state.apply(Command::Redo).unwrap();
    writer.enqueue_events(ev).unwrap();
    writer.flush().unwrap();

    {
        let reader = StorageEngine::open(&db_path).unwrap();
        let snap = reader.load_snapshot().unwrap();
        assert_eq!(&snap, state.snapshot());
        assert!(!snap.cards.contains_key(&doc1_text_card));
        assert!(!snap.anchors.contains_key(&doc1_text_anchor));
        assert!(!snap.mindmap_nodes.contains_key(&doc1_text_node));
        assert!(!snap.card_links.contains_key(&link_id));
    }

    // Undo once more so doc1_text_card and its link are present when testing RemoveDocument.
    let ev = state.apply(Command::Undo).unwrap();
    writer.enqueue_events(ev).unwrap();

    // 3. RemoveDocument with a cross-document merged card (primary anchor in doc1, extra in doc2).
    let ev = state
        .apply(Command::CreateTextExcerpt {
            doc_id: doc1,
            page_idx: 5,
            char_start: 0,
            char_end: 15,
            quad_points: vec![quad_from_rect(0.1, 0.5, 0.3, 0.04)],
            style: AnnotationStyle::Highlight {
                color: AnnotationColor::Yellow,
            },
            excerpt_text: "Cross-doc part 1".to_string(),
            note_markdown: "From doc1".to_string(),
            mindmap: Some(MindMapInsertSpec {
                parent_id: None,
                x: 0.0,
                y: 300.0,
            }),
            now_ms: 3_000,
        })
        .unwrap();
    let merge_anchor_doc1 = match &ev[0] {
        DomainEvent::AnchorCreated(a) => a.id,
        other => panic!("unexpected event: {other:?}"),
    };
    let merged_card = match &ev[1] {
        DomainEvent::CardCreated(c) => c.id,
        other => panic!("unexpected event: {other:?}"),
    };
    let merged_node = match &ev[2] {
        DomainEvent::MindMapNodeCreated(n) => n.id,
        other => panic!("unexpected event: {other:?}"),
    };
    writer.enqueue_events(ev).unwrap();

    let ev = state
        .apply(Command::CreateTextExcerpt {
            doc_id: doc2,
            page_idx: 1,
            char_start: 5,
            char_end: 25,
            quad_points: vec![quad_from_rect(0.2, 0.6, 0.35, 0.04)],
            style: AnnotationStyle::Underline {
                color: AnnotationColor::Blue,
            },
            excerpt_text: "Cross-doc part 2".to_string(),
            note_markdown: "From doc2".to_string(),
            mindmap: Some(MindMapInsertSpec {
                parent_id: None,
                x: 200.0,
                y: 300.0,
            }),
            now_ms: 3_100,
        })
        .unwrap();
    let merge_anchor_doc2 = match &ev[0] {
        DomainEvent::AnchorCreated(a) => a.id,
        other => panic!("unexpected event: {other:?}"),
    };
    let doc2_source_node = match &ev[2] {
        DomainEvent::MindMapNodeCreated(n) => n.id,
        other => panic!("unexpected event: {other:?}"),
    };
    writer.enqueue_events(ev).unwrap();

    let ev = state
        .apply(Command::MergeCards {
            source_node_id: doc2_source_node,
            target_node_id: merged_node,
            now_ms: 3_200,
        })
        .unwrap();
    writer.enqueue_events(ev).unwrap();
    writer.flush().unwrap();

    let tx_before_remove = writer.committed_tx_count();
    let ev = state
        .apply(Command::RemoveDocument { doc_id: doc1 })
        .unwrap();
    writer.enqueue_events(ev).unwrap();
    writer.flush().unwrap();

    // RemoveDocument must commit all cascading deletions and updates in a single SQLite transaction.
    assert_eq!(writer.committed_tx_count(), tx_before_remove + 1);

    writer.shutdown().unwrap();

    let reopened = StorageEngine::open(&db_path).unwrap();
    let loaded = reopened.load_snapshot().unwrap();
    assert_eq!(&loaded, state.snapshot());

    // doc1, pure-doc1 cards, all doc1 anchors, their mindmap nodes, and touching links are gone.
    assert!(!loaded.documents.contains_key(&doc1));
    assert!(loaded.documents.contains_key(&doc2));
    assert!(!loaded.cards.contains_key(&region_card));
    assert!(!loaded.cards.contains_key(&doc1_text_card));
    assert!(!loaded.anchors.contains_key(&region_anchor));
    assert!(!loaded.anchors.contains_key(&doc1_text_anchor));
    assert!(!loaded.anchors.contains_key(&merge_anchor_doc1));
    assert!(!loaded.mindmap_nodes.contains_key(&region_node));
    assert!(!loaded.mindmap_nodes.contains_key(&doc1_text_node));
    assert!(!loaded.card_links.contains_key(&link_id));

    // Standalone card survives and its node is reparented to root.
    assert!(loaded.cards.contains_key(&standalone_card));
    assert_eq!(loaded.mindmap_nodes[&standalone_node].parent_id, None);

    // Cross-document merged card survives with only doc2's anchor promoted to primary anchor_id.
    let surviving_merged = &loaded.cards[&merged_card];
    assert_eq!(surviving_merged.anchor_id, Some(merge_anchor_doc2));
    assert!(surviving_merged.extra_anchor_ids.is_empty());
    assert!(loaded.anchors.contains_key(&merge_anchor_doc2));
    assert!(loaded.mindmap_nodes.contains_key(&merged_node));
}

#[test]
fn upgrades_v2_sqlite_file_on_disk_to_v3_backfilling_seq_no_and_custom_title() {
    let dir = TempDbDir::new("v2_to_v3_upgrade");
    let db_path = dir.path("legacy_v2.db");

    let doc_id = DocumentId::new();
    let card1_id = CardId::new();
    let card2_id = CardId::new();

    // Create a genuine Schema v2 SQLite database on disk (without workspace_meta, seq_no,
    // custom_title, or documents.relative_path).
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA foreign_keys = ON;

            CREATE TABLE schema_migrations (
                version INTEGER PRIMARY KEY,
                applied_at_ms INTEGER NOT NULL
            );
            CREATE TABLE documents (
                id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                file_path TEXT NOT NULL UNIQUE,
                page_count INTEGER NOT NULL,
                file_size INTEGER NOT NULL,
                head_tail_blake3 TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL
            );
            CREATE TABLE anchors (
                id TEXT PRIMARY KEY,
                doc_id TEXT NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
                page_idx INTEGER NOT NULL,
                kind TEXT NOT NULL,
                payload_json TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL
            );
            CREATE TABLE cards (
                id TEXT PRIMARY KEY,
                anchor_id TEXT REFERENCES anchors(id) ON DELETE SET NULL,
                excerpt_text TEXT NOT NULL,
                note_markdown TEXT NOT NULL,
                tags_json TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL,
                title TEXT,
                color TEXT
            );
            CREATE TABLE card_anchors (
                card_id TEXT NOT NULL REFERENCES cards(id) ON DELETE CASCADE,
                anchor_id TEXT NOT NULL REFERENCES anchors(id) ON DELETE CASCADE,
                sort_order INTEGER NOT NULL,
                PRIMARY KEY (card_id, anchor_id)
            );
            CREATE TABLE mindmap_nodes (
                id TEXT PRIMARY KEY,
                card_id TEXT NOT NULL REFERENCES cards(id) ON DELETE CASCADE,
                parent_id TEXT REFERENCES mindmap_nodes(id) ON DELETE RESTRICT,
                x REAL NOT NULL,
                y REAL NOT NULL,
                collapsed INTEGER NOT NULL,
                order_index INTEGER NOT NULL
            );
            CREATE TABLE card_links (
                id TEXT PRIMARY KEY,
                source_id TEXT NOT NULL REFERENCES cards(id) ON DELETE CASCADE,
                target_id TEXT NOT NULL REFERENCES cards(id) ON DELETE CASCADE,
                label TEXT,
                created_at_ms INTEGER NOT NULL,
                UNIQUE(source_id, target_id),
                CHECK(source_id != target_id)
            );
            INSERT INTO schema_migrations (version, applied_at_ms) VALUES (1, 1000);
            INSERT INTO schema_migrations (version, applied_at_ms) VALUES (2, 2000);
            ",
        )
        .unwrap();

        conn.execute(
            "INSERT INTO documents (id, title, file_path, page_count, file_size, head_tail_blake3, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            rusqlite::params![
                doc_id.to_string(),
                "V2 PDF",
                "/vault/v2.pdf",
                10_i64,
                4096_i64,
                "v2_blake3",
                1_000_i64,
            ],
        )
        .unwrap();

        // Card 1: older created_at_ms, has legacy title = "Old Title"
        conn.execute(
            "INSERT INTO cards (id, anchor_id, excerpt_text, note_markdown, tags_json, created_at_ms, updated_at_ms, title, color)
             VALUES (?1, NULL, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            rusqlite::params![
                card1_id.to_string(),
                "First card excerpt",
                "Note 1",
                "[]",
                1_100_i64,
                1_150_i64,
                "Old Title",
                "Yellow",
            ],
        )
        .unwrap();

        // Card 2: newer created_at_ms, has legacy title = NULL
        conn.execute(
            "INSERT INTO cards (id, anchor_id, excerpt_text, note_markdown, tags_json, created_at_ms, updated_at_ms, title, color)
             VALUES (?1, NULL, ?2, ?3, ?4, ?5, ?6, NULL, NULL)",
            rusqlite::params![
                card2_id.to_string(),
                "Second card excerpt",
                "Note 2",
                "[]",
                1_200_i64,
                1_250_i64,
            ],
        )
        .unwrap();
    }

    // Reopen with StorageEngine -> migrates v2 -> v3 -> v4 -> v5 in place.
    let mut engine = StorageEngine::open(&db_path).unwrap();
    assert_eq!(engine.schema_version().unwrap(), 5);

    let snap = engine.load_snapshot().unwrap();
    assert_eq!(snap.next_card_seq_no, 3);
    assert_eq!(snap.documents[&doc_id].relative_path, None);
    assert_eq!(snap.documents[&doc_id].format, DocumentFormat::Pdf);

    let c1 = &snap.cards[&card1_id];
    assert_eq!(c1.seq_no, 1);
    assert_eq!(c1.custom_title.as_deref(), Some("Old Title"));

    let c2 = &snap.cards[&card2_id];
    assert_eq!(c2.seq_no, 2);
    assert_eq!(c2.custom_title, None);

    // Delete card #2, persist, and reopen -> next_card_seq_no must remain 3!
    let mut state = WorkspaceState::from_snapshot(snap);
    let del_ev = state
        .apply(Command::DeleteCardPermanently { card_id: card2_id })
        .unwrap();
    engine.apply_events_sync(&del_ev).unwrap();
    drop(engine);

    let mut reopened = StorageEngine::open(&db_path).unwrap();
    assert_eq!(reopened.schema_version().unwrap(), 5);
    let reloaded_snap = reopened.load_snapshot().unwrap();
    assert_eq!(reloaded_snap.cards.len(), 1);
    assert!(!reloaded_snap.cards.contains_key(&card2_id));
    assert_eq!(reloaded_snap.next_card_seq_no, 3);

    // Creating a new card must allocate #3 (never reusing #2).
    let mut state_after_reopen = WorkspaceState::from_snapshot(reloaded_snap);
    let create_ev = state_after_reopen
        .apply(Command::CreateStandaloneCard {
            title_or_excerpt: "Third card".to_string(),
            note_markdown: String::new(),
            tags: vec![],
            mindmap: None,
            now_ms: 2_000,
        })
        .unwrap();
    let card3_id = match &create_ev[0] {
        DomainEvent::CardCreated(c) => {
            assert_eq!(c.seq_no, 3);
            c.id
        }
        other => panic!("unexpected event: {other:?}"),
    };
    reopened.apply_events_sync(&create_ev).unwrap();
    drop(reopened);

    let final_engine = StorageEngine::open(&db_path).unwrap();
    let final_snap = final_engine.load_snapshot().unwrap();
    assert_eq!(final_snap.cards[&card3_id].seq_no, 3);
    assert_eq!(final_snap.next_card_seq_no, 4);
    assert_eq!(&final_snap, state_after_reopen.snapshot());
}

#[test]
fn hard_delete_card_clears_db_region_anchors_and_deletes_disk_blob_files() {
    let dir = TempDbDir::new("hard_delete_blobs");
    let gloss_dir = dir.path(".glossgraph");
    let db_path = gloss_dir.join("workspace.db");
    let blobs_dir = gloss_dir.join("blobs");
    let assets_dir = gloss_dir.join("assets");
    std::fs::create_dir_all(&blobs_dir).unwrap();
    std::fs::create_dir_all(&assets_dir).unwrap();

    let blob_hash = "region_hard_delete_hash_01";
    let blob_file = blobs_dir.join(format!("{blob_hash}.png"));
    let asset_file = assets_dir.join(format!("{blob_hash}.png"));
    std::fs::write(&blob_file, b"fake-png-bytes-blob").unwrap();
    std::fs::write(&asset_file, b"fake-png-bytes-asset").unwrap();
    assert!(blob_file.exists());
    assert!(asset_file.exists());

    let mut engine = StorageEngine::open(&db_path).unwrap();
    assert!(engine.foreign_keys_enabled().unwrap());

    let mut state = WorkspaceState::new();
    let ev = state
        .apply(Command::RegisterDocument {
            doc_id: None,
            title: "Vault Paper".to_string(),
            file_path: "/vault/paper.pdf".to_string(),
            relative_path: Some("paper.pdf".to_string()),
            format: DocumentFormat::Pdf,
            page_count: 10,
            fingerprint: sample_fingerprint("vault_paper"),
            now_ms: 1_000,
        })
        .unwrap();
    let doc_id = match &ev[0] {
        DomainEvent::DocumentRegistered(d) => d.id,
        other => panic!("unexpected event: {other:?}"),
    };
    engine.apply_events_sync(&ev).unwrap();

    // Create a region excerpt card with a mindmap node.
    let ev = state
        .apply(Command::CreateRegionExcerpt {
            doc_id,
            page_idx: 2,
            norm_rect: NormRect::new(0.1, 0.2, 0.5, 0.3).unwrap(),
            image_blob_hash: blob_hash.to_string(),
            caption: "Key diagram".to_string(),
            note_markdown: "Important figure".to_string(),
            mindmap: Some(MindMapInsertSpec {
                parent_id: None,
                x: 100.0,
                y: 200.0,
            }),
            now_ms: 2_000,
        })
        .unwrap();
    let region_card_id = match &ev[1] {
        DomainEvent::CardCreated(c) => c.id,
        other => panic!("unexpected event: {other:?}"),
    };
    engine.apply_events_sync(&ev).unwrap();

    // Create a peer card and link it to the region card so card_links is populated.
    let ev = state
        .apply(Command::CreateStandaloneCard {
            title_or_excerpt: "Peer note".to_string(),
            note_markdown: String::new(),
            tags: vec![],
            mindmap: Some(MindMapInsertSpec {
                parent_id: None,
                x: 350.0,
                y: 200.0,
            }),
            now_ms: 2_100,
        })
        .unwrap();
    let peer_card_id = match &ev[0] {
        DomainEvent::CardCreated(c) => c.id,
        other => panic!("unexpected event: {other:?}"),
    };
    engine.apply_events_sync(&ev).unwrap();

    let ev = state
        .apply(Command::CreateCardLink {
            source_id: region_card_id,
            target_id: peer_card_id,
            label: Some("references".to_string()),
            now_ms: 2_200,
        })
        .unwrap();
    engine.apply_events_sync(&ev).unwrap();

    // Hard-delete the region card.
    let del_region_ev = state
        .apply(Command::DeleteCardPermanently {
            card_id: region_card_id,
        })
        .unwrap();
    engine.apply_events_sync(&del_region_ev).unwrap();

    // Both disk PNG files must be removed immediately after commit.
    assert!(!blob_file.exists(), "blobs/<hash>.png must be deleted");
    assert!(!asset_file.exists(), "assets/<hash>.png must be deleted");

    // Hard-delete the peer card as well so all card/node/link tables reach zero.
    let del_peer_ev = state
        .apply(Command::DeleteCardPermanently {
            card_id: peer_card_id,
        })
        .unwrap();
    engine.apply_events_sync(&del_peer_ev).unwrap();
    drop(engine);

    // Verify via raw SQL connection that all tables are clean.
    let raw_conn = rusqlite::Connection::open(&db_path).unwrap();
    let count = |sql: &str| -> i64 {
        raw_conn
            .query_row(sql, [], |row| row.get::<_, i64>(0))
            .unwrap()
    };
    assert_eq!(count("SELECT COUNT(*) FROM cards"), 0);
    assert_eq!(count("SELECT COUNT(*) FROM mindmap_nodes"), 0);
    assert_eq!(count("SELECT COUNT(*) FROM card_links"), 0);
    assert_eq!(count("SELECT COUNT(*) FROM card_anchors"), 0);
    assert_eq!(
        count("SELECT COUNT(*) FROM anchors WHERE kind = 'region'"),
        0
    );
}

#[test]
fn hard_delete_card_preserves_shared_region_blob_file_when_referenced_by_another_card() {
    let dir = TempDbDir::new("hard_delete_shared_blob");
    let gloss_dir = dir.path(".glossgraph");
    let db_path = gloss_dir.join("workspace.db");
    let custom_blobs_dir = gloss_dir.join("blobs");
    let custom_assets_dir = gloss_dir.join("assets");
    std::fs::create_dir_all(&custom_blobs_dir).unwrap();
    std::fs::create_dir_all(&custom_assets_dir).unwrap();

    let shared_hash = "shared_region_blob_hash_42";
    let blob_file = custom_blobs_dir.join(format!("{shared_hash}.png"));
    let asset_file = custom_assets_dir.join(format!("{shared_hash}.png"));
    std::fs::write(&blob_file, b"shared-png-blob").unwrap();
    std::fs::write(&asset_file, b"shared-png-asset").unwrap();

    let mut engine = StorageEngine::open_with_blob_dirs(
        &db_path,
        vec![custom_blobs_dir.clone(), custom_assets_dir.clone()],
    )
    .unwrap();
    assert!(engine.foreign_keys_enabled().unwrap());

    let mut state = WorkspaceState::new();
    let ev = state
        .apply(Command::RegisterDocument {
            doc_id: None,
            title: "Shared Doc".to_string(),
            file_path: "/vault/shared.pdf".to_string(),
            relative_path: Some("shared.pdf".to_string()),
            format: DocumentFormat::Pdf,
            page_count: 8,
            fingerprint: sample_fingerprint("shared_doc"),
            now_ms: 1_000,
        })
        .unwrap();
    let doc_id = match &ev[0] {
        DomainEvent::DocumentRegistered(d) => d.id,
        other => panic!("unexpected event: {other:?}"),
    };
    engine.apply_events_sync(&ev).unwrap();

    // Two distinct region cards referencing the exact same image_blob_hash.
    let ev1 = state
        .apply(Command::CreateRegionExcerpt {
            doc_id,
            page_idx: 0,
            norm_rect: NormRect::new(0.1, 0.1, 0.3, 0.3).unwrap(),
            image_blob_hash: shared_hash.to_string(),
            caption: "Card 1".to_string(),
            note_markdown: String::new(),
            mindmap: Some(MindMapInsertSpec {
                parent_id: None,
                x: 0.0,
                y: 0.0,
            }),
            now_ms: 2_000,
        })
        .unwrap();
    let card1_id = match &ev1[1] {
        DomainEvent::CardCreated(c) => c.id,
        other => panic!("unexpected event: {other:?}"),
    };
    engine.apply_events_sync(&ev1).unwrap();

    let ev2 = state
        .apply(Command::CreateRegionExcerpt {
            doc_id,
            page_idx: 0,
            norm_rect: NormRect::new(0.1, 0.1, 0.3, 0.3).unwrap(),
            image_blob_hash: shared_hash.to_string(),
            caption: "Card 2".to_string(),
            note_markdown: String::new(),
            mindmap: Some(MindMapInsertSpec {
                parent_id: None,
                x: 250.0,
                y: 0.0,
            }),
            now_ms: 2_100,
        })
        .unwrap();
    let card2_id = match &ev2[1] {
        DomainEvent::CardCreated(c) => c.id,
        other => panic!("unexpected event: {other:?}"),
    };
    engine.apply_events_sync(&ev2).unwrap();

    // Delete only card 1 -> card 2 still references the blob hash, so disk files MUST survive.
    let del1 = state
        .apply(Command::DeleteCardPermanently { card_id: card1_id })
        .unwrap();
    engine.apply_events_sync(&del1).unwrap();
    assert!(
        blob_file.exists(),
        "blobs/<hash>.png must be preserved while referenced by card 2"
    );
    assert!(
        asset_file.exists(),
        "assets/<hash>.png must be preserved while referenced by card 2"
    );

    // Now delete card 2 -> zero DB references remain, so both disk files MUST be deleted.
    let del2 = state
        .apply(Command::DeleteCardPermanently { card_id: card2_id })
        .unwrap();
    engine.apply_events_sync(&del2).unwrap();
    assert!(
        !blob_file.exists(),
        "blobs/<hash>.png must be deleted after last referencing card is removed"
    );
    assert!(
        !asset_file.exists(),
        "assets/<hash>.png must be deleted after last referencing card is removed"
    );
}

#[test]
fn upgrades_v3_sqlite_file_on_disk_to_v4_preserving_and_backfilling_format() {
    let dir = TempDbDir::new("v3_to_v4_upgrade");
    let db_path = dir.path("legacy_v3.db");

    let doc_pdf_id = DocumentId::new();
    let doc_img_id = DocumentId::new();
    let doc_md_id = DocumentId::new();
    let doc_txt_id = DocumentId::new();
    let doc_epub_id = DocumentId::new();
    let doc_unknown_id = DocumentId::new();
    let card_id = CardId::new();

    // Create a genuine Schema v3 SQLite database on disk (without documents.format).
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA foreign_keys = ON;

            CREATE TABLE schema_migrations (
                version INTEGER PRIMARY KEY,
                applied_at_ms INTEGER NOT NULL
            );
            CREATE TABLE workspace_meta (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            CREATE TABLE documents (
                id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                file_path TEXT NOT NULL UNIQUE,
                relative_path TEXT,
                page_count INTEGER NOT NULL,
                file_size INTEGER NOT NULL,
                head_tail_blake3 TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL
            );
            CREATE TABLE anchors (
                id TEXT PRIMARY KEY,
                doc_id TEXT NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
                page_idx INTEGER NOT NULL,
                kind TEXT NOT NULL,
                payload_json TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL
            );
            CREATE TABLE cards (
                id TEXT PRIMARY KEY,
                anchor_id TEXT REFERENCES anchors(id) ON DELETE SET NULL,
                excerpt_text TEXT NOT NULL,
                note_markdown TEXT NOT NULL,
                tags_json TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL,
                title TEXT,
                color TEXT,
                seq_no INTEGER NOT NULL DEFAULT 0,
                custom_title TEXT
            );
            CREATE TABLE card_anchors (
                card_id TEXT NOT NULL REFERENCES cards(id) ON DELETE CASCADE,
                anchor_id TEXT NOT NULL REFERENCES anchors(id) ON DELETE CASCADE,
                sort_order INTEGER NOT NULL,
                PRIMARY KEY (card_id, anchor_id)
            );
            CREATE TABLE mindmap_nodes (
                id TEXT PRIMARY KEY,
                card_id TEXT NOT NULL REFERENCES cards(id) ON DELETE CASCADE,
                parent_id TEXT REFERENCES mindmap_nodes(id) ON DELETE RESTRICT,
                x REAL NOT NULL,
                y REAL NOT NULL,
                collapsed INTEGER NOT NULL,
                order_index INTEGER NOT NULL
            );
            CREATE TABLE card_links (
                id TEXT PRIMARY KEY,
                source_id TEXT NOT NULL REFERENCES cards(id) ON DELETE CASCADE,
                target_id TEXT NOT NULL REFERENCES cards(id) ON DELETE CASCADE,
                label TEXT,
                created_at_ms INTEGER NOT NULL,
                UNIQUE(source_id, target_id),
                CHECK(source_id != target_id)
            );
            CREATE INDEX idx_documents_relative_path ON documents(relative_path);
            INSERT INTO schema_migrations (version, applied_at_ms) VALUES (1, 1000);
            INSERT INTO schema_migrations (version, applied_at_ms) VALUES (2, 2000);
            INSERT INTO schema_migrations (version, applied_at_ms) VALUES (3, 3000);
            INSERT INTO workspace_meta (key, value) VALUES ('next_card_seq_no', '2');
            ",
        )
        .unwrap();

        for (id, title, path, rel) in [
            (doc_pdf_id, "V3 PDF", "/vault/guide.pdf", "guide.pdf"),
            (doc_img_id, "V3 Image", "/vault/diagram.PNG", "diagram.PNG"),
            (doc_md_id, "V3 Markdown", "/vault/notes.md", "notes.md"),
            (doc_txt_id, "V3 Text", "/vault/readme.txt", "readme.txt"),
            (doc_epub_id, "V3 Epub", "/vault/book.epub", "book.epub"),
            (
                doc_unknown_id,
                "V3 Unknown",
                "/vault/legacy.unknown",
                "legacy.unknown",
            ),
        ] {
            conn.execute(
                "INSERT INTO documents (id, title, file_path, relative_path, page_count, file_size, head_tail_blake3, created_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                rusqlite::params![
                    id.to_string(),
                    title,
                    path,
                    rel,
                    5_i64,
                    2048_i64,
                    format!("hash_{title}"),
                    1_000_i64,
                ],
            )
            .unwrap();
        }

        conn.execute(
            "INSERT INTO cards (id, anchor_id, excerpt_text, note_markdown, tags_json, created_at_ms, updated_at_ms, title, color, seq_no, custom_title)
             VALUES (?1, NULL, ?2, ?3, ?4, ?5, ?6, ?7, NULL, 1, ?7)",
            rusqlite::params![
                card_id.to_string(),
                "Preserved v3 card",
                "Still intact after v4 migration",
                r#"["v3"]"#,
                1_500_i64,
                1_600_i64,
                "V3 Note",
            ],
        )
        .unwrap();
    }

    // Open with StorageEngine: should seamlessly migrate v3 -> v4 -> v5 and backfill format from file_path.
    let mut engine = StorageEngine::open(&db_path).unwrap();
    assert_eq!(engine.schema_version().unwrap(), 5);
    assert_eq!(engine.journal_mode().unwrap(), "wal");
    assert!(engine.foreign_keys_enabled().unwrap());

    let snap = engine.load_snapshot().unwrap();
    assert_eq!(snap.documents.len(), 6);
    assert_eq!(snap.cards.len(), 1);
    assert_eq!(snap.cards[&card_id].excerpt_text, "Preserved v3 card");
    assert_eq!(
        snap.cards[&card_id].custom_title.as_deref(),
        Some("V3 Note")
    );
    assert_eq!(snap.next_card_seq_no, 2);

    assert_eq!(snap.documents[&doc_pdf_id].format, DocumentFormat::Pdf);
    assert_eq!(snap.documents[&doc_img_id].format, DocumentFormat::Image);
    assert_eq!(snap.documents[&doc_md_id].format, DocumentFormat::Markdown);
    assert_eq!(
        snap.documents[&doc_txt_id].format,
        DocumentFormat::PlainText
    );
    assert_eq!(snap.documents[&doc_epub_id].format, DocumentFormat::Epub);
    assert_eq!(snap.documents[&doc_unknown_id].format, DocumentFormat::Pdf);

    // Round-trip all 5 DocumentFormat variants via Command::RegisterDocument on the upgraded v4 DB.
    let mut state = WorkspaceState::from_snapshot(snap);
    let mut registered_ids = Vec::new();
    for (idx, (format, file_name)) in [
        (DocumentFormat::Pdf, "new_doc.pdf"),
        (DocumentFormat::Image, "new_img.webp"),
        (DocumentFormat::Markdown, "new_note.markdown"),
        (DocumentFormat::PlainText, "new_plain.txt"),
        (DocumentFormat::Epub, "new_book.epub"),
    ]
    .into_iter()
    .enumerate()
    {
        let ev = state
            .apply(Command::RegisterDocument {
                doc_id: None,
                title: format!("New {format:?}"),
                file_path: format!("/vault/new/{file_name}"),
                relative_path: Some(format!("new/{file_name}")),
                format,
                page_count: 1 + idx as u32,
                fingerprint: sample_fingerprint(file_name),
                now_ms: 4_000 + idx as i64,
            })
            .unwrap();
        let new_id = match &ev[0] {
            DomainEvent::DocumentRegistered(d) => {
                assert_eq!(d.format, format);
                d.id
            }
            other => panic!("unexpected event: {other:?}"),
        };
        engine.apply_events_sync(&ev).unwrap();
        registered_ids.push((new_id, format));
    }
    drop(engine);

    // Reopen to verify idempotency and exact persistence of all 5 DocumentFormat variants.
    let reopened = StorageEngine::open(&db_path).unwrap();
    assert_eq!(reopened.schema_version().unwrap(), 5);
    let reloaded = reopened.load_snapshot().unwrap();
    assert_eq!(&reloaded, state.snapshot());
    for (doc_id, expected_format) in registered_ids {
        assert_eq!(reloaded.documents[&doc_id].format, expected_format);
    }
}

#[test]
fn lazy_document_zero_pages_and_metadata_update_persists_across_reopen() {
    let dir = TempDbDir::new("lazy_doc_metadata");
    let db_path = dir.path("workspace.db");

    let mut state = WorkspaceState::new();
    let reg_events = state
        .apply(Command::RegisterDocument {
            doc_id: None,
            title: "Lazy Book".to_string(),
            file_path: "/vault/lazy_book.pdf".to_string(),
            relative_path: Some("lazy_book.pdf".to_string()),
            format: DocumentFormat::Pdf,
            page_count: 0,
            fingerprint: sample_fingerprint("lazy_book"),
            now_ms: 1_000,
        })
        .unwrap();
    let doc_id = match &reg_events[0] {
        DomainEvent::DocumentRegistered(doc) => {
            assert_eq!(doc.page_count, 0);
            doc.id
        }
        other => panic!("unexpected event: {other:?}"),
    };

    {
        let mut engine = StorageEngine::open(&db_path).unwrap();
        engine.apply_events_sync(&reg_events).unwrap();
    }

    // Reopen after initial lazy registration and verify page_count == 0 persisted cleanly.
    {
        let reopened = StorageEngine::open(&db_path).unwrap();
        let loaded = reopened.load_snapshot().unwrap();
        assert_eq!(&loaded, state.snapshot());
        assert_eq!(loaded.documents[&doc_id].page_count, 0);
    }

    // Update document metadata once PDF is lazily opened and verify persistence across reopen.
    let update_events = state
        .apply(Command::UpdateDocumentMetadata {
            doc_id,
            page_count: 42,
        })
        .unwrap();
    assert_eq!(
        update_events,
        vec![DomainEvent::DocumentMetadataUpdated {
            doc_id,
            page_count: 42,
        }]
    );

    {
        let mut engine = StorageEngine::open(&db_path).unwrap();
        engine.apply_events_sync(&update_events).unwrap();
    }

    let reopened = StorageEngine::open(&db_path).unwrap();
    let loaded = reopened.load_snapshot().unwrap();
    assert_eq!(&loaded, state.snapshot());
    assert_eq!(loaded.documents[&doc_id].page_count, 42);
}
