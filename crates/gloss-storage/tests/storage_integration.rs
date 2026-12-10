//! End-to-end integration tests for `gloss-storage`.

use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use gloss_core::{
    AnnotationColor, AnnotationStyle, Card, CardId, CardLink, Command, DocumentFingerprint,
    DocumentId, DomainEvent, LinkId, MindMapInsertSpec, NormQuad, NormRect, WorkspaceState,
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
    assert_eq!(engine.schema_version().unwrap(), CURRENT_SCHEMA_VERSION);
    assert_eq!(CURRENT_SCHEMA_VERSION, 1);

    let mem = StorageEngine::open_in_memory().unwrap();
    assert_eq!(mem.journal_mode().unwrap(), "memory");
    assert!(mem.foreign_keys_enabled().unwrap());
    assert_eq!(mem.schema_version().unwrap(), 1);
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
    assert_eq!(reopened.schema_version().unwrap(), 1);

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
        anchor_id: None,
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
