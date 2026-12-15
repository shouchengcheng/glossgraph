//! Headless end-to-end closed-loop integration tests for `gloss-app`.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use gloss_app::{AppController, AppError};
use gloss_core::{AnchorPayload, AnnotationColor, CoreError, DocumentFormat, DocumentId, NormRect};
use gloss_doc::{create_minimal_test_pdf, crop_rgba_to_png_blob};
use gloss_graph::{ForestIndex, LinkIndex};
use gloss_storage::StorageEngine;
use gloss_ui::UiIntent;

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "gloss-app-e2e-{tag}-{}-{}",
            std::process::id(),
            DocumentId::new()
        ));
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn poll_until<F>(
    controller: &mut AppController,
    timeout: Duration,
    description: &str,
    mut predicate: F,
) where
    F: FnMut(&AppController) -> bool,
{
    let deadline = Instant::now() + timeout;
    loop {
        let _ = controller.poll_background_events();
        if predicate(controller) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for '{description}' (status={:?})",
            controller.status_message
        );
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn e2e_closed_loop_pdf_excerpts_mindmap_links_undo_persist_and_relocate() {
    let temp = TempDirGuard::new("closed-loop");
    let data_dir = temp.path.join("workspace_data");
    let pdf_dir = temp.path.join("pdfs");
    fs::create_dir_all(&pdf_dir).unwrap();

    let pdf_path = pdf_dir.join("research_paper.pdf");
    let pdf_bytes =
        create_minimal_test_pdf(&["GlossGraph Page One Anchor", "GlossGraph Page Two Target"]);
    fs::write(&pdf_path, &pdf_bytes).unwrap();

    let mut controller = AppController::open_with_debounce(&data_dir, 40).unwrap();

    // 1. Open PDF -> verify DocumentRegistered, page_count == 2, and pending_page_texture populated.
    controller.open_pdf_path(&pdf_path);
    poll_until(
        &mut controller,
        Duration::from_secs(5),
        "initial PDF open and page 0 render",
        |c| c.state.snapshot().documents.len() == 1 && c.pending_page_texture.is_some(),
    );

    let doc = controller
        .state
        .snapshot()
        .documents
        .values()
        .next()
        .unwrap()
        .clone();
    let doc_id = doc.id;
    assert_eq!(doc.title, "research_paper");
    assert_eq!(doc.page_count, 2);
    assert_eq!(doc.file_path, pdf_path.to_string_lossy());
    assert_eq!(controller.active_doc_id, Some(doc_id));
    assert_eq!(controller.active_page_idx, 0);

    let initial_tex = controller.pending_page_texture.take().unwrap();
    assert_eq!(initial_tex.doc_id, doc_id);
    assert_eq!(initial_tex.page_idx, 0);
    assert!(initial_tex.width > 0 && initial_tex.height > 0);
    assert_eq!(
        initial_tex.rgba.len(),
        (initial_tex.width as usize) * (initial_tex.height as usize) * 4
    );

    // 2. Region crop excerpt on page 1 -> verify Anchor, Card, auto-inserted MindMapNode.
    controller.handle_intent(UiIntent::CropRegionExcerpt {
        doc_id,
        page_idx: 0,
        norm_rect: NormRect::new(0.05, 0.03, 0.50, 0.10).unwrap(),
        caption: "GlossGraph Page One Anchor".to_owned(),
        add_to_mindmap: true,
    });
    poll_until(
        &mut controller,
        Duration::from_secs(5),
        "region crop excerpt on page 1",
        |c| c.state.snapshot().cards.len() == 1,
    );

    let anchor1_id = *controller.state.snapshot().anchors.keys().next().unwrap();
    let card1_id = *controller.state.snapshot().cards.keys().next().unwrap();
    let node1_id = *controller
        .state
        .snapshot()
        .mindmap_nodes
        .keys()
        .next()
        .unwrap();

    let anchor1 = &controller.state.snapshot().anchors[&anchor1_id];
    assert_eq!(anchor1.doc_id, doc_id);
    assert_eq!(anchor1.page_idx, 0);
    assert!(matches!(
        &anchor1.payload,
        AnchorPayload::Region {
            image_blob_hash,
            ..
        } if !image_blob_hash.is_empty()
    ));
    let card1 = &controller.state.snapshot().cards[&card1_id];
    assert!(card1.excerpt_text.contains("GlossGraph Page One Anchor"));
    assert_eq!(card1.anchor_id, Some(anchor1_id));
    assert_eq!(controller.forest.roots(), &[node1_id]);

    // Switch to page 1 and extract an Underline excerpt on page 2.
    controller.handle_intent(UiIntent::SetPage(1));
    poll_until(
        &mut controller,
        Duration::from_secs(5),
        "page 2 texture render",
        |c| {
            c.pending_page_texture
                .as_ref()
                .is_some_and(|t| t.page_idx == 1)
        },
    );
    controller.pending_page_texture.take();

    controller.handle_intent(UiIntent::SelectMindMapNode(node1_id));
    controller.handle_intent(UiIntent::CropRegionExcerpt {
        doc_id,
        page_idx: 1,
        norm_rect: NormRect::new(0.05, 0.03, 0.55, 0.10).unwrap(),
        caption: "GlossGraph Page Two Target".to_owned(),
        add_to_mindmap: true,
    });
    poll_until(
        &mut controller,
        Duration::from_secs(5),
        "region crop excerpt on page 2",
        |c| c.state.snapshot().cards.len() == 2,
    );

    let anchor2_id = *controller
        .state
        .snapshot()
        .anchors
        .keys()
        .find(|&&id| id != anchor1_id)
        .unwrap();
    let card2_id = *controller
        .state
        .snapshot()
        .cards
        .keys()
        .find(|&&id| id != card1_id)
        .unwrap();
    let node2_id = *controller
        .state
        .snapshot()
        .mindmap_nodes
        .keys()
        .find(|&&id| id != node1_id)
        .unwrap();

    let anchor2 = &controller.state.snapshot().anchors[&anchor2_id];
    assert_eq!(anchor2.page_idx, 1);
    assert!(matches!(
        &anchor2.payload,
        AnchorPayload::Region {
            image_blob_hash,
            ..
        } if !image_blob_hash.is_empty()
    ));
    let card2 = &controller.state.snapshot().cards[&card2_id];
    assert!(card2.excerpt_text.contains("GlossGraph Page Two Target"));
    assert_eq!(
        controller.state.snapshot().mindmap_nodes[&node2_id].parent_id,
        Some(node1_id)
    );
    assert_eq!(controller.forest.children(node1_id), &[node2_id]);

    // Switch back to page 0 so Step 6 tests jumping from page 0 -> page 1.
    controller.handle_intent(UiIntent::SetPage(0));
    poll_until(
        &mut controller,
        Duration::from_secs(5),
        "return to page 0",
        |c| {
            c.pending_page_texture
                .as_ref()
                .is_some_and(|t| t.page_idx == 0)
        },
    );
    controller.pending_page_texture.take();

    // 3. Region crop excerpt -> verify PNG blob file exists, Region anchor & Card & child node created.
    controller.handle_intent(UiIntent::SelectMindMapNode(node1_id));
    controller.handle_intent(UiIntent::CropRegionExcerpt {
        doc_id,
        page_idx: 0,
        norm_rect: NormRect::new(0.10, 0.04, 0.35, 0.12).unwrap(),
        caption: "Figure 1 Architecture".to_owned(),
        add_to_mindmap: true,
    });
    poll_until(
        &mut controller,
        Duration::from_secs(5),
        "region crop excerpt",
        |c| c.state.snapshot().cards.len() == 3,
    );

    let anchor3_id = *controller
        .state
        .snapshot()
        .anchors
        .keys()
        .find(|&&id| id != anchor1_id && id != anchor2_id)
        .unwrap();
    let card3_id = *controller
        .state
        .snapshot()
        .cards
        .keys()
        .find(|&&id| id != card1_id && id != card2_id)
        .unwrap();
    let node3_id = *controller
        .state
        .snapshot()
        .mindmap_nodes
        .keys()
        .find(|&&id| id != node1_id && id != node2_id)
        .unwrap();

    let blob_hash = match &controller.state.snapshot().anchors[&anchor3_id].payload {
        AnchorPayload::Region {
            image_blob_hash, ..
        } => image_blob_hash.clone(),
        other => panic!("expected Region anchor, got {other:?}"),
    };
    controller.flush_storage().unwrap();
    let blob_png_path = controller.blob_dir.join(format!("{blob_hash}.png"));
    assert!(
        blob_png_path.exists(),
        "missing PNG blob at {blob_png_path:?}"
    );
    let png_header = fs::read(&blob_png_path).unwrap();
    assert!(png_header.starts_with(b"\x89PNG\r\n\x1a\n"));

    let card3 = &controller.state.snapshot().cards[&card3_id];
    assert_eq!(card3.excerpt_text, "Figure 1 Architecture");
    assert_eq!(card3.anchor_id, Some(anchor3_id));
    assert_eq!(
        controller.state.snapshot().mindmap_nodes[&node3_id].parent_id,
        Some(node1_id)
    );

    // Also verify non-blocking async region preview decode works without UI-thread disk I/O.
    controller.handle_intent(UiIntent::SelectCard(card3_id));
    controller.request_region_preview_if_needed();
    poll_until(
        &mut controller,
        Duration::from_secs(5),
        "async region preview decode",
        |c| {
            c.pending_region_textures
                .iter()
                .any(|tex| tex.blob_hash == blob_hash)
        },
    );
    let region_tex = controller.pending_region_textures.pop().unwrap();
    assert!(region_tex.width > 0 && region_tex.height > 0);

    // 4. Drag mindmap node repeatedly via MoveMindMapNodeLive + CommitMindMapNodeMove -> verify debounce persistence.
    let (orig_x, orig_y) = {
        let n = &controller.state.snapshot().mindmap_nodes[&node3_id];
        (n.x, n.y)
    };
    for step in 1..=5 {
        let step_f = step as f32;
        controller.handle_intent(UiIntent::MoveMindMapNodeLive {
            node_id: node3_id,
            x: orig_x + step_f * 25.0,
            y: orig_y + step_f * 15.0,
        });
    }
    controller.handle_intent(UiIntent::CommitMindMapNodeMove {
        node_id: node3_id,
        from_x: orig_x,
        from_y: orig_y,
        to_x: 720.0,
        to_y: 360.0,
    });
    let moved_node = &controller.state.snapshot().mindmap_nodes[&node3_id];
    assert_eq!((moved_node.x, moved_node.y), (720.0, 360.0));

    // Wait past the 40ms debounce window and verify SQLite committed the coalesced position.
    thread::sleep(Duration::from_millis(100));
    controller.flush_storage().unwrap();
    let db_path = data_dir.join("glossgraph.db");
    {
        let reader = StorageEngine::open(&db_path).unwrap();
        let persisted = reader.load_snapshot().unwrap();
        let persisted_node = &persisted.mindmap_nodes[&node3_id];
        assert_eq!((persisted_node.x, persisted_node.y), (720.0, 360.0));
    }

    // 5. Reparent child node validly, then attempt illegal cycle reparent -> CoreError::CycleDetected.
    controller
        .try_handle_intent(UiIntent::ReparentMindMapNode {
            node_id: node3_id,
            new_parent_id: Some(node2_id),
        })
        .unwrap();
    assert_eq!(controller.forest.parent(node3_id), Some(node2_id));
    assert_eq!(controller.forest.children(node2_id), &[node3_id]);

    let cycle_err = controller
        .try_handle_intent(UiIntent::ReparentMindMapNode {
            node_id: node1_id,
            new_parent_id: Some(node3_id),
        })
        .unwrap_err();
    assert!(
        matches!(cycle_err, AppError::Core(CoreError::CycleDetected)),
        "expected CycleDetected, got {cycle_err:?}"
    );
    // Valid hierarchy remains untouched after rejected cycle attempt.
    assert_eq!(controller.forest.parent(node1_id), None);
    assert_eq!(controller.forest.parent(node2_id), Some(node1_id));
    assert_eq!(controller.forest.parent(node3_id), Some(node2_id));

    // 6. Click mindmap node (JumpToCardSource) on Page 2 excerpt -> active_page_idx switches to 1 & focused_anchor_id matches.
    assert_eq!(controller.active_page_idx, 0);
    controller.pending_page_texture.take();
    controller.handle_intent(UiIntent::JumpToCardSource { card_id: card2_id });
    assert_eq!(controller.active_doc_id, Some(doc_id));
    assert_eq!(controller.active_page_idx, 1);
    assert_eq!(controller.focused_anchor_id, Some(anchor2_id));
    assert_eq!(controller.selected_card_id, Some(card2_id));
    poll_until(
        &mut controller,
        Duration::from_secs(5),
        "jump-to-source page 2 render",
        |c| {
            c.pending_page_texture
                .as_ref()
                .is_some_and(|t| t.page_idx == 1)
        },
    );

    // Update note & tags on card1 before testing node removal + link undo/redo.
    controller.handle_intent(UiIntent::UpdateCardNote {
        card_id: card1_id,
        note_markdown: "Key architectural insight".to_owned(),
    });
    controller.handle_intent(UiIntent::UpdateCardTags {
        card_id: card1_id,
        tags: vec!["architecture".to_owned(), "core".to_owned()],
    });

    // 7. Remove mindmap node -> verify node gone from ForestIndex while Card & Anchor remain intact.
    controller.handle_intent(UiIntent::RemoveMindMapNode {
        node_id: node3_id,
        reparent_children: true,
    });
    assert!(!controller.forest.contains(node3_id));
    assert!(!controller
        .state
        .snapshot()
        .mindmap_nodes
        .contains_key(&node3_id));
    assert!(controller.state.snapshot().cards.contains_key(&card3_id));
    assert!(controller
        .state
        .snapshot()
        .anchors
        .contains_key(&anchor3_id));

    // 8. Create bidirectional link between two cards -> verify outgoing, backlinks, self-link & duplicate rejection.
    controller
        .try_handle_intent(UiIntent::CreateCardLink {
            source_id: card1_id,
            target_id: card2_id,
            label: Some("supports".to_owned()),
        })
        .unwrap();
    let outgoing = controller.link_index.outgoing_links(card1_id);
    assert_eq!(outgoing.len(), 1);
    assert_eq!(outgoing[0].target_id, card2_id);
    assert_eq!(outgoing[0].label.as_deref(), Some("supports"));

    let backlinks = controller.link_index.incoming_links(card2_id);
    assert_eq!(backlinks.len(), 1);
    assert_eq!(backlinks[0].source_id, card1_id);
    assert_eq!(backlinks[0].label.as_deref(), Some("supports"));

    let self_link_err = controller
        .try_handle_intent(UiIntent::CreateCardLink {
            source_id: card1_id,
            target_id: card1_id,
            label: None,
        })
        .unwrap_err();
    assert!(matches!(
        self_link_err,
        AppError::Core(CoreError::SelfLinkNotAllowed(id)) if id == card1_id
    ));

    let dup_link_err = controller
        .try_handle_intent(UiIntent::CreateCardLink {
            source_id: card1_id,
            target_id: card2_id,
            label: Some("duplicate".to_owned()),
        })
        .unwrap_err();
    assert!(matches!(
        dup_link_err,
        AppError::Core(CoreError::DuplicateLink {
            source_id,
            target_id,
        }) if source_id == card1_id && target_id == card2_id
    ));

    // 9. Undo & Redo -> verify WorkspaceState, LinkIndex, ForestIndex, and SQLite stay synchronized.
    // Undo #1: CreateCardLink
    controller.handle_intent(UiIntent::Undo);
    assert!(controller.link_index.outgoing_links(card1_id).is_empty());
    assert!(controller.link_index.incoming_links(card2_id).is_empty());
    assert_eq!(
        controller.link_index,
        LinkIndex::rebuild(controller.state.snapshot())
    );
    assert_eq!(
        controller.forest,
        ForestIndex::rebuild(controller.state.snapshot())
    );
    controller.flush_storage().unwrap();
    {
        let reader = StorageEngine::open(&db_path).unwrap();
        assert_eq!(
            &reader.load_snapshot().unwrap(),
            controller.state.snapshot()
        );
    }

    // Undo #2: RemoveMindMapNode(node3_id)
    controller.handle_intent(UiIntent::Undo);
    assert!(controller.forest.contains(node3_id));
    assert_eq!(controller.forest.parent(node3_id), Some(node2_id));
    assert_eq!(
        controller.forest,
        ForestIndex::rebuild(controller.state.snapshot())
    );
    controller.flush_storage().unwrap();
    {
        let reader = StorageEngine::open(&db_path).unwrap();
        assert_eq!(
            &reader.load_snapshot().unwrap(),
            controller.state.snapshot()
        );
    }

    // Redo #1: RemoveMindMapNode(node3_id)
    controller.handle_intent(UiIntent::Redo);
    assert!(!controller.forest.contains(node3_id));
    assert!(controller.state.snapshot().cards.contains_key(&card3_id));
    assert_eq!(
        controller.forest,
        ForestIndex::rebuild(controller.state.snapshot())
    );

    // Redo #2: CreateCardLink
    controller.handle_intent(UiIntent::Redo);
    assert_eq!(controller.link_index.outgoing_links(card1_id).len(), 1);
    assert_eq!(controller.link_index.incoming_links(card2_id).len(), 1);
    assert_eq!(
        controller.link_index,
        LinkIndex::rebuild(controller.state.snapshot())
    );
    controller.flush_storage().unwrap();
    {
        let reader = StorageEngine::open(&db_path).unwrap();
        assert_eq!(
            &reader.load_snapshot().unwrap(),
            controller.state.snapshot()
        );
    }

    // 10. Shutdown & reopen AppController::open on the SAME data_dir -> full WAL restore.
    let pre_shutdown_snapshot = controller.state.snapshot().clone();
    drop(controller);

    let mut reopened = AppController::open(&data_dir).unwrap();
    assert_eq!(reopened.state.snapshot(), &pre_shutdown_snapshot);
    assert_eq!(
        reopened.link_index,
        LinkIndex::rebuild(reopened.state.snapshot())
    );
    assert_eq!(
        reopened.forest,
        ForestIndex::rebuild(reopened.state.snapshot())
    );
    assert_eq!(reopened.active_doc_id, Some(doc_id));

    poll_until(
        &mut reopened,
        Duration::from_secs(5),
        "reopened workspace transparent PDF load and render",
        |c| {
            c.pending_page_texture
                .as_ref()
                .is_some_and(|t| t.doc_id == doc_id && t.page_idx == 0)
        },
    );

    // 11. Move/rename PDF into subfolder -> relocate_doc_from_dir -> verify auto-heal & subsequent renders.
    let archive_root = temp.path.join("archive");
    let nested_dir = archive_root.join("2026");
    fs::create_dir_all(&nested_dir).unwrap();
    let relocated_pdf = nested_dir.join("renamed_paper.pdf");
    fs::rename(&pdf_path, &relocated_pdf).unwrap();

    reopened.pending_page_texture = None;
    reopened.relocate_doc_from_dir(doc_id, &archive_root);
    let expected_relocated_str = relocated_pdf.to_string_lossy().into_owned();
    poll_until(
        &mut reopened,
        Duration::from_secs(5),
        "PDF relocation and re-render",
        |c| {
            c.state
                .snapshot()
                .documents
                .get(&doc_id)
                .is_some_and(|d| d.file_path == expected_relocated_str)
                && c.pending_page_texture
                    .as_ref()
                    .is_some_and(|t| t.doc_id == doc_id && t.page_idx == 0)
        },
    );

    // Jump to Page 2 source anchor on the relocated document and confirm rendering works.
    reopened.pending_page_texture = None;
    reopened.handle_intent(UiIntent::JumpToCardSource { card_id: card2_id });
    assert_eq!(reopened.active_page_idx, 1);
    assert_eq!(reopened.focused_anchor_id, Some(anchor2_id));
    poll_until(
        &mut reopened,
        Duration::from_secs(5),
        "relocated document page 2 render",
        |c| {
            c.pending_page_texture
                .as_ref()
                .is_some_and(|t| t.doc_id == doc_id && t.page_idx == 1)
        },
    );

    // All historical anchors, cards, mindmap nodes, and bidirectional links remain intact.
    assert_eq!(reopened.state.snapshot().anchors.len(), 3);
    assert_eq!(reopened.state.snapshot().cards.len(), 3);
    assert_eq!(reopened.state.snapshot().mindmap_nodes.len(), 2);
    assert_eq!(reopened.state.snapshot().card_links.len(), 1);

    reopened.flush_storage().unwrap();
    drop(reopened);

    let reader = StorageEngine::open(&db_path).unwrap();
    let final_persisted = reader.load_snapshot().unwrap();
    assert_eq!(
        final_persisted.documents[&doc_id].file_path,
        expected_relocated_str
    );
    assert_eq!(final_persisted.anchors.len(), 3);
    assert_eq!(final_persisted.cards.len(), 3);
    assert_eq!(final_persisted.mindmap_nodes.len(), 2);
    assert_eq!(final_persisted.card_links.len(), 1);
}

#[test]
fn standalone_cards_auto_layout_collapse_and_zoom_cancellation() {
    let temp = TempDirGuard::new("layout-and-zoom");
    let data_dir = temp.path.join("data");
    let pdf_path = temp.path.join("two_page.pdf");
    fs::write(&pdf_path, create_minimal_test_pdf(&["Page A", "Page B"])).unwrap();

    let mut controller = AppController::open_with_debounce(&data_dir, 20).unwrap();
    controller.open_pdf_path(&pdf_path);
    poll_until(
        &mut controller,
        Duration::from_secs(5),
        "open two_page pdf",
        |c| c.pending_page_texture.is_some(),
    );
    controller.pending_page_texture.take();

    // Rapid zoom change cancels previous zoom token and renders final zoom level.
    controller.handle_intent(UiIntent::SetZoom(1.5));
    controller.handle_intent(UiIntent::SetZoom(2.0));
    poll_until(
        &mut controller,
        Duration::from_secs(5),
        "zoom 2.0 page render",
        |c| {
            c.pending_page_texture
                .as_ref()
                .is_some_and(|t| t.zoom_thousandths == 2000)
        },
    );

    // Create standalone root and child cards, collapse, auto-layout, and unlink.
    controller.handle_intent(UiIntent::CreateStandaloneCard {
        title_or_excerpt: "Root Concept".to_owned(),
        parent_node_id: None,
    });
    let root_node = controller.selected_node_id.unwrap();

    controller.handle_intent(UiIntent::CreateStandaloneCard {
        title_or_excerpt: "Child Concept".to_owned(),
        parent_node_id: Some(root_node),
    });
    let child_node = controller.selected_node_id.unwrap();

    controller.handle_intent(UiIntent::ToggleMindMapNodeCollapse { node_id: root_node });
    assert_eq!(
        controller
            .forest
            .visible_node_ids(controller.state.snapshot()),
        vec![root_node]
    );
    controller.handle_intent(UiIntent::ToggleMindMapNodeCollapse { node_id: root_node });
    assert_eq!(
        controller
            .forest
            .visible_node_ids(controller.state.snapshot()),
        vec![root_node, child_node]
    );

    controller.handle_intent(UiIntent::AutoLayoutMindMap);
    let r = &controller.state.snapshot().mindmap_nodes[&root_node];
    let c = &controller.state.snapshot().mindmap_nodes[&child_node];
    assert!(c.x > r.x);

    controller.flush_storage().unwrap();
}

#[test]
fn e2e_marginnote_mindmap_merge_group_color_sync_hoist_detach_and_auto_expand_persistence() {
    let temp = TempDirGuard::new("mn-mindmap");
    let data_dir = temp.path.join("workspace_data");
    let pdf_path = temp.path.join("marginnote_study.pdf");
    let pdf_bytes = create_minimal_test_pdf(&[
        "Alpha Concept Page One",
        "Beta Evidence Page Two",
        "Gamma Heading Page Three",
    ]);
    fs::write(&pdf_path, &pdf_bytes).unwrap();

    let mut controller = AppController::open_with_debounce(&data_dir, 30).unwrap();

    // 1. Open minimal 3-page PDF and create 3 text excerpts (cards A, B, C) with mindmap nodes.
    controller.open_pdf_path(&pdf_path);
    poll_until(
        &mut controller,
        Duration::from_secs(5),
        "open 3-page study PDF",
        |c| c.state.snapshot().documents.len() == 1 && c.pending_page_texture.is_some(),
    );
    let doc_id = *controller.state.snapshot().documents.keys().next().unwrap();
    controller.pending_page_texture.take();

    // Excerpt A (page 0)
    controller.selected_node_id = None;
    controller.handle_intent(UiIntent::CropRegionExcerpt {
        doc_id,
        page_idx: 0,
        norm_rect: NormRect::new(0.05, 0.03, 0.60, 0.12).unwrap(),
        caption: "Alpha Concept Page One".to_owned(),
        add_to_mindmap: true,
    });
    poll_until(
        &mut controller,
        Duration::from_secs(5),
        "crop card A",
        |c| c.state.snapshot().cards.len() == 1,
    );
    let card_a = *controller.state.snapshot().cards.keys().next().unwrap();
    let anchor_a = controller.state.snapshot().cards[&card_a]
        .anchor_id
        .unwrap();
    let node_a = controller.state.nodes_for_card(card_a)[0].id;

    // Excerpt B (page 1)
    controller.selected_node_id = None;
    controller.handle_intent(UiIntent::CropRegionExcerpt {
        doc_id,
        page_idx: 1,
        norm_rect: NormRect::new(0.05, 0.03, 0.60, 0.12).unwrap(),
        caption: "Beta Evidence Page Two".to_owned(),
        add_to_mindmap: true,
    });
    poll_until(
        &mut controller,
        Duration::from_secs(5),
        "crop card B",
        |c| c.state.snapshot().cards.len() == 2,
    );
    let card_b = *controller
        .state
        .snapshot()
        .cards
        .keys()
        .find(|&&id| id != card_a)
        .unwrap();
    let anchor_b = controller.state.snapshot().cards[&card_b]
        .anchor_id
        .unwrap();
    let node_b = controller.state.nodes_for_card(card_b)[0].id;

    // Excerpt C (page 2)
    controller.selected_node_id = None;
    controller.handle_intent(UiIntent::CropRegionExcerpt {
        doc_id,
        page_idx: 2,
        norm_rect: NormRect::new(0.05, 0.03, 0.60, 0.12).unwrap(),
        caption: "Gamma Heading Page Three".to_owned(),
        add_to_mindmap: true,
    });
    poll_until(
        &mut controller,
        Duration::from_secs(5),
        "crop card C",
        |c| c.state.snapshot().cards.len() == 3,
    );
    let card_c = *controller
        .state
        .snapshot()
        .cards
        .keys()
        .find(|&&id| id != card_a && id != card_b)
        .unwrap();
    let node_c = controller.state.nodes_for_card(card_c)[0].id;

    // 2. Test SetCardTitle (inline edit) & SetCardsColor on screenshot cards.
    controller.handle_intent(UiIntent::SetCardTitle {
        card_id: card_a,
        title: Some("核心论点 A".to_owned()),
    });
    assert_eq!(
        controller.state.snapshot().cards[&card_a]
            .custom_title
            .as_deref(),
        Some("核心论点 A")
    );
    assert_eq!(controller.status_message.as_deref(), Some("已更新节点标题"));
    assert!(controller.status_undoable);

    controller.handle_intent(UiIntent::SetCardTitle {
        card_id: card_c,
        title: Some("Gamma Heading Page Three".to_owned()),
    });
    assert_eq!(
        controller.state.snapshot().cards[&card_c]
            .custom_title
            .as_deref(),
        Some("Gamma Heading Page Three")
    );
    assert_eq!(
        controller.state.snapshot().cards.len(),
        3,
        "SetCardTitle must not create an extra card"
    );

    controller.handle_intent(UiIntent::SetCardsColor {
        card_ids: vec![card_a, card_b],
        color: AnnotationColor::Green,
    });
    assert_eq!(
        controller.state.snapshot().cards[&card_a].color,
        Some(AnnotationColor::Green)
    );
    assert_eq!(
        controller.state.snapshot().cards[&card_b].color,
        Some(AnnotationColor::Green)
    );
    assert!(matches!(
        &controller.state.snapshot().anchors[&anchor_a].payload,
        AnchorPayload::Region { .. }
    ));
    assert!(matches!(
        &controller.state.snapshot().anchors[&anchor_b].payload,
        AnchorPayload::Region { .. }
    ));

    // 3. Test GroupMindMapNodes (Ctrl+G) -> verify parent group node & atomic Undo/Redo.
    controller.handle_intent(UiIntent::GroupMindMapNodes {
        node_ids: vec![node_a, node_b],
        group_title: "论证分组".to_owned(),
    });
    let group_node = controller.selected_node_id.unwrap();
    assert_ne!(group_node, node_a);
    assert_ne!(group_node, node_b);
    assert_eq!(
        controller.state.snapshot().mindmap_nodes[&node_a].parent_id,
        Some(group_node)
    );
    assert_eq!(
        controller.state.snapshot().mindmap_nodes[&node_b].parent_id,
        Some(group_node)
    );
    assert_eq!(controller.forest.parent(node_a), Some(group_node));
    assert_eq!(controller.forest.parent(node_b), Some(group_node));

    controller.handle_intent(UiIntent::Undo);
    assert!(!controller
        .state
        .snapshot()
        .mindmap_nodes
        .contains_key(&group_node));
    assert_eq!(
        controller.state.snapshot().mindmap_nodes[&node_a].parent_id,
        None
    );
    assert_eq!(
        controller.state.snapshot().mindmap_nodes[&node_b].parent_id,
        None
    );

    controller.handle_intent(UiIntent::Redo);
    assert!(controller
        .state
        .snapshot()
        .mindmap_nodes
        .contains_key(&group_node));
    assert_eq!(
        controller.state.snapshot().mindmap_nodes[&node_a].parent_id,
        Some(group_node)
    );
    assert_eq!(
        controller.state.snapshot().mindmap_nodes[&node_b].parent_id,
        Some(group_node)
    );

    // 4. Test MergeCards (merge B into A) -> verify 1 Card : N Anchors, combined text, atomic Undo/Redo.
    controller.handle_intent(UiIntent::MergeCards {
        source_node_id: node_b,
        target_node_id: node_a,
    });
    assert_eq!(controller.selected_node_id, Some(node_a));
    assert!(!controller
        .state
        .snapshot()
        .mindmap_nodes
        .contains_key(&node_b));
    assert!(!controller.state.snapshot().cards.contains_key(&card_b));
    {
        let merged = &controller.state.snapshot().cards[&card_a];
        assert_eq!(merged.all_anchor_ids().len(), 2);
        assert!(merged.has_anchor(anchor_a));
        assert!(merged.has_anchor(anchor_b));
        assert!(merged.excerpt_text.contains("Alpha Concept Page One"));
        assert!(merged.excerpt_text.contains("Beta Evidence Page Two"));
    }

    // Undo restores card B, node B, and card A's single anchor atomically.
    controller.handle_intent(UiIntent::Undo);
    assert!(controller.state.snapshot().cards.contains_key(&card_b));
    assert!(controller
        .state
        .snapshot()
        .mindmap_nodes
        .contains_key(&node_b));
    assert_eq!(
        controller.state.snapshot().cards[&card_a]
            .all_anchor_ids()
            .len(),
        1
    );

    // Redo re-merges B into A.
    controller.handle_intent(UiIntent::Redo);
    assert!(!controller.state.snapshot().cards.contains_key(&card_b));
    assert!(!controller
        .state
        .snapshot()
        .mindmap_nodes
        .contains_key(&node_b));
    assert_eq!(
        controller.state.snapshot().cards[&card_a]
            .all_anchor_ids()
            .len(),
        2
    );

    // 5. Collapse group_node, then click merged PDF anchor_b -> auto-expand & focus_mindmap_node_request == Some(node_a).
    controller.handle_intent(UiIntent::ToggleMindMapNodeCollapse {
        node_id: group_node,
    });
    assert!(controller.state.snapshot().mindmap_nodes[&group_node].collapsed);
    assert!(!controller
        .forest
        .visible_node_ids(controller.state.snapshot())
        .contains(&node_a));

    controller.focus_mindmap_node_request = None;
    controller.handle_intent(UiIntent::SelectAnchor(anchor_b));
    assert!(!controller.state.snapshot().mindmap_nodes[&group_node].collapsed);
    assert!(controller
        .forest
        .visible_node_ids(controller.state.snapshot())
        .contains(&node_a));
    assert_eq!(controller.selected_node_id, Some(node_a));
    assert_eq!(controller.focus_mindmap_node_request, Some(node_a));
    let empty_page_tex = HashMap::new();
    let empty_region_tex = HashMap::new();
    assert_eq!(
        controller
            .view_model(None, &empty_page_tex, None, &empty_region_tex)
            .focus_mindmap_node_request,
        Some(node_a)
    );

    // 6. Test DetachMindMapNode -> node_a becomes root (parent_id == None).
    controller.handle_intent(UiIntent::DetachMindMapNode { node_id: node_a });
    assert_eq!(
        controller.state.snapshot().mindmap_nodes[&node_a].parent_id,
        None
    );
    assert_eq!(controller.forest.parent(node_a), None);

    // Reparent node_c under group_node and collapse group_node to verify collapsed persistence across restart.
    controller.handle_intent(UiIntent::ReparentMindMapNode {
        node_id: node_c,
        new_parent_id: Some(group_node),
    });
    controller.handle_intent(UiIntent::ToggleMindMapNodeCollapse {
        node_id: group_node,
    });
    assert!(controller.state.snapshot().mindmap_nodes[&group_node].collapsed);

    // 7. Flush, drop AppController, reopen on same data_dir -> verify Schema v2 SQLite restores everything identically.
    controller.flush_storage().unwrap();
    let expected_snapshot = controller.state.snapshot().clone();
    drop(controller);

    let reopened = AppController::open(&data_dir).unwrap();
    assert_eq!(reopened.state.snapshot(), &expected_snapshot);
    let restored_a = &reopened.state.snapshot().cards[&card_a];
    assert_eq!(restored_a.custom_title.as_deref(), Some("核心论点 A"));
    assert_eq!(restored_a.color, Some(AnnotationColor::Green));
    assert_eq!(restored_a.all_anchor_ids().len(), 2);
    assert!(restored_a.has_anchor(anchor_a));
    assert!(restored_a.has_anchor(anchor_b));
    assert_eq!(restored_a.extra_anchor_ids, vec![anchor_b]);
    assert!(reopened.state.snapshot().cards[&card_c]
        .custom_title
        .as_deref()
        .is_some_and(|t| t.contains("Gamma Heading Page Three")));
    assert!(reopened.state.snapshot().mindmap_nodes[&group_node].collapsed);
    assert_eq!(
        reopened.state.snapshot().mindmap_nodes[&node_a].parent_id,
        None
    );
    assert!(matches!(
        &reopened.state.snapshot().anchors[&anchor_a].payload,
        AnchorPayload::Region { .. }
    ));
    assert_eq!(
        reopened.forest,
        ForestIndex::rebuild(reopened.state.snapshot())
    );
}

#[test]
fn e2e_card_pool_permanent_delete_region_recrop_drag_order_and_remove_document() {
    let temp = TempDirGuard::new("card-pool-recrop-remove");
    let data_dir = temp.path.join("workspace_data");
    let pdf_dir = temp.path.join("pdfs");
    fs::create_dir_all(&pdf_dir).unwrap();

    let pdf1_path = pdf_dir.join("doc1.pdf");
    let pdf2_path = pdf_dir.join("doc2.pdf");
    fs::write(
        &pdf1_path,
        create_minimal_test_pdf(&["Document One Primary Excerpt"]),
    )
    .unwrap();
    fs::write(
        &pdf2_path,
        create_minimal_test_pdf(&["Document Two Secondary Excerpt"]),
    )
    .unwrap();

    let mut controller = AppController::open_with_debounce(&data_dir, 25).unwrap();

    // 1. Open 2 minimal PDFs on disk (`doc1`, `doc2`).
    controller.open_pdf_path(&pdf1_path);
    poll_until(&mut controller, Duration::from_secs(5), "open doc1", |c| {
        c.state.snapshot().documents.len() == 1 && c.pending_page_texture.is_some()
    });
    let doc1 = controller.active_doc_id.unwrap();
    controller.pending_page_texture.take();
    assert_eq!(controller.doc_path_exists.get(&doc1), Some(&true));

    controller.open_pdf_path(&pdf2_path);
    poll_until(&mut controller, Duration::from_secs(5), "open doc2", |c| {
        c.state.snapshot().documents.len() == 2
            && c.active_doc_id != Some(doc1)
            && c.pending_page_texture.is_some()
    });
    let doc2 = controller.active_doc_id.unwrap();
    controller.pending_page_texture.take();
    assert_eq!(controller.doc_path_exists.get(&doc2), Some(&true));

    // Switch back to doc1 so active_doc_id == Some(doc1).
    controller.handle_intent(UiIntent::SelectDocument(doc1));
    poll_until(
        &mut controller,
        Duration::from_secs(5),
        "switch back to doc1",
        |c| {
            c.pending_page_texture
                .as_ref()
                .is_some_and(|t| t.doc_id == doc1)
        },
    );
    controller.pending_page_texture.take();

    // 2. Create a region crop excerpt on doc1 -> verify initial blob_hash, then RecropRegionAnchor -> verify update & Undo.
    let initial_rect = NormRect::new(0.05, 0.03, 0.25, 0.12).unwrap();
    controller.handle_intent(UiIntent::CropRegionExcerpt {
        doc_id: doc1,
        page_idx: 0,
        norm_rect: initial_rect,
        caption: "初始截图".to_owned(),
        add_to_mindmap: true,
    });
    poll_until(
        &mut controller,
        Duration::from_secs(5),
        "initial region crop on doc1",
        |c| c.state.snapshot().cards.len() == 1,
    );

    let region_card_id = *controller.state.snapshot().cards.keys().next().unwrap();
    let region_anchor_id = controller.state.snapshot().cards[&region_card_id]
        .anchor_id
        .unwrap();
    let region_node_id = controller.state.nodes_for_card(region_card_id)[0].id;
    let initial_blob_hash = match &controller.state.snapshot().anchors[&region_anchor_id].payload {
        AnchorPayload::Region {
            norm_rect,
            image_blob_hash,
            ..
        } => {
            assert_eq!(*norm_rect, initial_rect);
            image_blob_hash.clone()
        }
        other => panic!("expected Region anchor, got {other:?}"),
    };

    let adjusted_rect = NormRect::new(0.08, 0.04, 0.45, 0.22).unwrap();
    controller.handle_intent(UiIntent::RecropRegionAnchor {
        anchor_id: region_anchor_id,
        doc_id: doc1,
        page_idx: 0,
        norm_rect: adjusted_rect,
    });
    poll_until(
        &mut controller,
        Duration::from_secs(5),
        "recrop region anchor on doc1",
        |c| match &c.state.snapshot().anchors[&region_anchor_id].payload {
            AnchorPayload::Region {
                norm_rect,
                image_blob_hash,
                ..
            } => *norm_rect == adjusted_rect && *image_blob_hash != initial_blob_hash,
            _ => false,
        },
    );
    let recropped_blob_hash = match &controller.state.snapshot().anchors[&region_anchor_id].payload
    {
        AnchorPayload::Region {
            norm_rect,
            image_blob_hash,
            ..
        } => {
            assert_eq!(*norm_rect, adjusted_rect);
            assert_ne!(*image_blob_hash, initial_blob_hash);
            image_blob_hash.clone()
        }
        other => panic!("expected Region anchor, got {other:?}"),
    };
    assert_eq!(controller.status_message.as_deref(), Some("已更新截图范围"));
    assert!(controller.status_undoable);

    // Verify background per-card region decoder fetches the newly recropped PNG once.
    controller.request_all_card_region_previews();
    poll_until(
        &mut controller,
        Duration::from_secs(5),
        "decode recropped region PNG",
        |c| {
            c.pending_region_textures
                .iter()
                .any(|tex| tex.blob_hash == recropped_blob_hash)
        },
    );
    controller.pending_region_textures.clear();

    // Undo restores old norm_rect and old blob_hash atomically.
    controller.handle_intent(UiIntent::Undo);
    match &controller.state.snapshot().anchors[&region_anchor_id].payload {
        AnchorPayload::Region {
            norm_rect,
            image_blob_hash,
            ..
        } => {
            assert_eq!(*norm_rect, initial_rect);
            assert_eq!(*image_blob_hash, initial_blob_hash);
        }
        other => panic!("expected Region anchor after undo, got {other:?}"),
    }

    // 3. Create a region excerpt on doc1 and a region excerpt on doc2; test DeleteCardPermanently + atomic Undo.
    controller.selected_node_id = None;
    controller.handle_intent(UiIntent::CropRegionExcerpt {
        doc_id: doc1,
        page_idx: 0,
        norm_rect: NormRect::new(0.05, 0.03, 0.65, 0.12).unwrap(),
        caption: "Doc 1 Region Excerpt".to_owned(),
        add_to_mindmap: true,
    });
    poll_until(
        &mut controller,
        Duration::from_secs(5),
        "region excerpt on doc1",
        |c| c.state.snapshot().cards.len() == 2,
    );
    let doc1_text_card = *controller
        .state
        .snapshot()
        .cards
        .keys()
        .find(|&&id| id != region_card_id)
        .unwrap();
    let doc1_text_anchor = controller.state.snapshot().cards[&doc1_text_card]
        .anchor_id
        .unwrap();
    let doc1_text_node = controller.state.nodes_for_card(doc1_text_card)[0].id;

    controller.selected_node_id = None;
    controller.handle_intent(UiIntent::CropRegionExcerpt {
        doc_id: doc2,
        page_idx: 0,
        norm_rect: NormRect::new(0.05, 0.03, 0.65, 0.12).unwrap(),
        caption: "Doc 2 Region Excerpt".to_owned(),
        add_to_mindmap: true,
    });
    poll_until(
        &mut controller,
        Duration::from_secs(5),
        "region excerpt on doc2",
        |c| c.state.snapshot().cards.len() == 3,
    );
    let doc2_text_card = *controller
        .state
        .snapshot()
        .cards
        .keys()
        .find(|&&id| id != region_card_id && id != doc1_text_card)
        .unwrap();
    let doc2_text_anchor = controller.state.snapshot().cards[&doc2_text_card]
        .anchor_id
        .unwrap();
    let doc2_text_node = controller.state.nodes_for_card(doc2_text_card)[0].id;

    // DeleteCardPermanently removes Card, MindMapNode, and PDF Anchor together.
    controller.handle_intent(UiIntent::DeleteCardPermanently {
        card_id: doc1_text_card,
    });
    assert_eq!(
        controller.status_message.as_deref(),
        Some("已彻底删除卡片及相关锚点")
    );
    assert!(controller.status_undoable);
    assert!(!controller
        .state
        .snapshot()
        .cards
        .contains_key(&doc1_text_card));
    assert!(!controller
        .state
        .snapshot()
        .mindmap_nodes
        .contains_key(&doc1_text_node));
    assert!(!controller
        .state
        .snapshot()
        .anchors
        .contains_key(&doc1_text_anchor));
    assert!(!controller.forest.contains(doc1_text_node));

    // Undo restores Card, MindMapNode, and PDF Anchor atomically!
    controller.handle_intent(UiIntent::Undo);
    assert!(controller
        .state
        .snapshot()
        .cards
        .contains_key(&doc1_text_card));
    assert!(controller
        .state
        .snapshot()
        .mindmap_nodes
        .contains_key(&doc1_text_node));
    assert!(controller
        .state
        .snapshot()
        .anchors
        .contains_key(&doc1_text_anchor));
    assert!(controller.forest.contains(doc1_text_node));

    // 4. Flush, drop, and reopen to verify persistence before RemoveDocument.
    controller.flush_storage().unwrap();
    drop(controller);

    let mut reopened = AppController::open_with_debounce(&data_dir, 25).unwrap();
    assert_eq!(reopened.doc_path_exists.get(&doc1), Some(&true));
    assert_eq!(reopened.doc_path_exists.get(&doc2), Some(&true));

    // Ensure doc1 is active before removing it so we test automatic fallback to doc2.
    reopened.handle_intent(UiIntent::SelectDocument(doc1));
    assert_eq!(reopened.active_doc_id, Some(doc1));

    // 5. RemoveDocument { doc_id: doc1, move_to_trash: false } -> verify cascade removal in memory & SQLite, active_doc_id switches to doc2, and doc1.pdf untouched on disk.
    reopened.handle_intent(UiIntent::RemoveDocument {
        doc_id: doc1,
        move_to_trash: false,
    });
    assert_eq!(
        reopened.status_message.as_deref(),
        Some("已从文档库移除文档（本地原文件未受影响）")
    );
    assert!(!reopened.status_undoable);
    assert!(!reopened.state.snapshot().documents.contains_key(&doc1));
    assert!(reopened.state.snapshot().documents.contains_key(&doc2));
    assert!(!reopened
        .state
        .snapshot()
        .anchors
        .contains_key(&region_anchor_id));
    assert!(!reopened
        .state
        .snapshot()
        .anchors
        .contains_key(&doc1_text_anchor));
    assert!(!reopened
        .state
        .snapshot()
        .cards
        .contains_key(&region_card_id));
    assert!(!reopened
        .state
        .snapshot()
        .cards
        .contains_key(&doc1_text_card));
    assert!(!reopened
        .state
        .snapshot()
        .mindmap_nodes
        .contains_key(&region_node_id));
    assert!(!reopened
        .state
        .snapshot()
        .mindmap_nodes
        .contains_key(&doc1_text_node));
    // doc2 and its excerpt remain completely intact.
    assert!(reopened
        .state
        .snapshot()
        .anchors
        .contains_key(&doc2_text_anchor));
    assert!(reopened
        .state
        .snapshot()
        .cards
        .contains_key(&doc2_text_card));
    assert!(reopened
        .state
        .snapshot()
        .mindmap_nodes
        .contains_key(&doc2_text_node));
    assert_eq!(reopened.active_doc_id, Some(doc2));
    assert!(!reopened.doc_path_exists.contains_key(&doc1));
    assert_eq!(reopened.doc_path_exists.get(&doc2), Some(&true));

    // Original doc1.pdf file STILL EXISTS untouched on disk!
    assert!(
        pdf1_path.exists(),
        "RemoveDocument must never delete the user's original PDF on disk"
    );

    reopened.flush_storage().unwrap();
    drop(reopened);

    // Verify SQLite persisted the removal cleanly.
    let db_path = data_dir.join("glossgraph.db");
    let reader = StorageEngine::open(&db_path).unwrap();
    let persisted = reader.load_snapshot().unwrap();
    assert!(!persisted.documents.contains_key(&doc1));
    assert!(persisted.documents.contains_key(&doc2));
    assert_eq!(persisted.anchors.len(), 1);
    assert!(persisted.anchors.contains_key(&doc2_text_anchor));
    assert_eq!(persisted.cards.len(), 1);
    assert!(persisted.cards.contains_key(&doc2_text_card));
    assert_eq!(persisted.mindmap_nodes.len(), 1);
    assert!(persisted.mindmap_nodes.contains_key(&doc2_text_node));
}

#[test]
fn e2e_folder_vault_auto_scan_seq_no_multipage_scroll_and_trash_remove() {
    let temp = TempDirGuard::new("folder-vault-e2e");
    let vault_dir = temp.path.join("MyResearchVault");
    let sub_dir = vault_dir.join("chapters");
    fs::create_dir_all(&sub_dir).unwrap();

    let paper_a_path = vault_dir.join("paper_a.pdf");
    let paper_b_path = sub_dir.join("paper_b.pdf");
    fs::write(
        &paper_a_path,
        create_minimal_test_pdf(&[
            "Vault Paper A Page One",
            "Vault Paper A Page Two",
            "Vault Paper A Page Three",
        ]),
    )
    .unwrap();
    fs::write(
        &paper_b_path,
        create_minimal_test_pdf(&["Vault Paper B Only Page"]),
    )
    .unwrap();

    // 1. Open Folder-First Vault -> DB lives inside `<vault>/.glossgraph/glossgraph.db` and
    //    auto-scan discovers both PDFs with normalized relative_path.
    let mut ctrl = AppController::open_vault_with_debounce(&vault_dir, 25).unwrap();
    assert_eq!(ctrl.vault_dir_name(), Some("MyResearchVault"));
    assert_eq!(
        ctrl.vault_dir_path(),
        Some(vault_dir.to_string_lossy().as_ref())
    );
    let vault_db_path = vault_dir.join(".glossgraph").join("glossgraph.db");
    assert!(
        vault_db_path.exists(),
        "vault SQLite DB must be created inside <vault>/.glossgraph/"
    );

    poll_until(
        &mut ctrl,
        Duration::from_secs(5),
        "initial vault scan discovers both PDFs",
        |c| c.state.snapshot().documents.len() == 2 && !c.has_pending_background_work(),
    );

    let paper_a_id = ctrl
        .state
        .snapshot()
        .documents
        .values()
        .find(|d| d.relative_path.as_deref() == Some("paper_a.pdf"))
        .expect("paper_a.pdf must be discovered with relative_path")
        .id;
    let paper_b_id = ctrl
        .state
        .snapshot()
        .documents
        .values()
        .find(|d| d.relative_path.as_deref() == Some("chapters/paper_b.pdf"))
        .expect("chapters/paper_b.pdf must be discovered with normalized relative_path")
        .id;
    assert_eq!(ctrl.doc_path_exists.get(&paper_a_id), Some(&true));
    assert_eq!(ctrl.doc_path_exists.get(&paper_b_id), Some(&true));

    // 2. Select 3-page paper_a and verify SyncVisiblePages renders multiple pages concurrently.
    ctrl.handle_intent(UiIntent::SelectDocument(paper_a_id));
    poll_until(
        &mut ctrl,
        Duration::from_secs(5),
        "paper_a loaded and initial render complete",
        |c| {
            c.doc_page_sizes_pt
                .get(&paper_a_id)
                .is_some_and(|sizes| sizes.len() == 3)
        },
    );
    ctrl.pending_page_textures.clear();
    ctrl.pending_page_texture = None;

    ctrl.handle_intent(UiIntent::SyncVisiblePages {
        active_page_idx: 1,
        visible_range: (0, 2),
        window_range: (0, 2),
        render_pages: vec![(0, 1.25), (1, 1.25), (2, 1.25)],
        render_plan: Vec::new(),
        hires_ready: true,
        sub_rects: Vec::new(),
    });
    assert_eq!(ctrl.active_page_idx, 1);

    poll_until(
        &mut ctrl,
        Duration::from_secs(5),
        "multi-page SyncVisiblePages renders pages 0, 1, 2",
        |c| {
            let pages: std::collections::HashSet<u32> = c
                .pending_page_textures
                .iter()
                .filter(|t| t.doc_id == paper_a_id && t.zoom_thousandths == 1250)
                .map(|t| t.page_idx)
                .collect();
            pages.contains(&0) && pages.contains(&1) && pages.contains(&2)
        },
    );

    // Verify UiViewModel exposes active_doc_page_sizes_pt, vault metadata, and scroll_to_target.
    ctrl.handle_intent(UiIntent::SetPage(2));
    let empty_page_tex = HashMap::new();
    let empty_region_tex = HashMap::new();
    {
        let vm = ctrl.view_model(None, &empty_page_tex, None, &empty_region_tex);
        assert_eq!(vm.active_doc_page_sizes_pt.len(), 3);
        assert_eq!(vm.vault_dir_name, Some("MyResearchVault"));
        assert_eq!(vm.scroll_to_target, Some((2, None)));
    }

    // 3. Create excerpts with custom_title == None and verify monotonic seq_no persistence across restart.
    ctrl.handle_intent(UiIntent::CropRegionExcerpt {
        doc_id: paper_a_id,
        page_idx: 0,
        norm_rect: NormRect::new(0.05, 0.03, 0.65, 0.12).unwrap(),
        caption: "Paper A Page 1".to_owned(),
        add_to_mindmap: true,
    });
    poll_until(
        &mut ctrl,
        Duration::from_secs(5),
        "excerpt 1 on paper_a",
        |c| c.state.snapshot().cards.len() == 1,
    );
    let card1_id = *ctrl.state.snapshot().cards.keys().next().unwrap();
    assert_eq!(ctrl.state.snapshot().cards[&card1_id].seq_no, 1);
    assert_eq!(ctrl.state.snapshot().cards[&card1_id].custom_title, None);
    assert_eq!(ctrl.state.snapshot().cards[&card1_id].display_label(), "#1");

    ctrl.handle_intent(UiIntent::CropRegionExcerpt {
        doc_id: paper_a_id,
        page_idx: 1,
        norm_rect: NormRect::new(0.05, 0.03, 0.65, 0.12).unwrap(),
        caption: "Paper A Page 2".to_owned(),
        add_to_mindmap: true,
    });
    poll_until(
        &mut ctrl,
        Duration::from_secs(5),
        "excerpt 2 on paper_a",
        |c| c.state.snapshot().cards.len() == 2,
    );
    let card2_id = *ctrl
        .state
        .snapshot()
        .cards
        .keys()
        .find(|&&id| id != card1_id)
        .unwrap();
    assert_eq!(ctrl.state.snapshot().cards[&card2_id].seq_no, 2);
    assert_eq!(ctrl.state.snapshot().cards[&card2_id].custom_title, None);

    // 4. Move paper_b inside the vault -> RefreshVaultFolder auto-heals by fingerprint!
    let moved_dir = vault_dir.join("archive");
    fs::create_dir_all(&moved_dir).unwrap();
    let moved_paper_b = moved_dir.join("paper_b_renamed.pdf");
    fs::rename(&paper_b_path, &moved_paper_b).unwrap();

    ctrl.handle_intent(UiIntent::RefreshVaultFolder);
    poll_until(
        &mut ctrl,
        Duration::from_secs(5),
        "fingerprint auto-heal for moved paper_b",
        |c| {
            c.state
                .snapshot()
                .documents
                .get(&paper_b_id)
                .is_some_and(|d| d.relative_path.as_deref() == Some("archive/paper_b_renamed.pdf"))
        },
    );
    assert_eq!(
        ctrl.state.snapshot().documents.len(),
        2,
        "fingerprint auto-heal must update existing Document rather than creating a duplicate"
    );
    assert_eq!(
        ctrl.state.snapshot().documents[&paper_b_id].file_path,
        moved_paper_b.to_string_lossy()
    );
    assert_eq!(ctrl.doc_path_exists.get(&paper_b_id), Some(&true));

    // 5. Flush, restart AppController::open_vault -> verify seq_no, custom_title == None, and next_card_seq_no persist.
    ctrl.flush_storage().unwrap();
    drop(ctrl);

    let mut reopened = AppController::open_vault_with_debounce(&vault_dir, 25).unwrap();
    poll_until(
        &mut reopened,
        Duration::from_secs(5),
        "reopened vault scan completes",
        |c| !c.has_pending_background_work(),
    );
    assert_eq!(reopened.state.snapshot().cards[&card1_id].seq_no, 1);
    assert_eq!(
        reopened.state.snapshot().cards[&card1_id].custom_title,
        None
    );
    assert_eq!(reopened.state.snapshot().cards[&card2_id].seq_no, 2);
    assert_eq!(
        reopened.state.snapshot().cards[&card2_id].custom_title,
        None
    );
    assert_eq!(reopened.state.snapshot().next_card_seq_no, 3);
    assert_eq!(
        reopened.state.snapshot().documents[&paper_b_id]
            .relative_path
            .as_deref(),
        Some("archive/paper_b_renamed.pdf")
    );

    // 6. RemoveDocument { doc_id: paper_a_id, move_to_trash: true } -> moves local PDF into
    //    `<vault>/.glossgraph/trash/` and cascades deletion of its cards/anchors/nodes in SQLite.
    reopened.handle_intent(UiIntent::RemoveDocument {
        doc_id: paper_a_id,
        move_to_trash: true,
    });
    assert_eq!(
        reopened.status_message.as_deref(),
        Some("已移除文档并将本地 PDF 移入回收目录")
    );
    assert!(
        !paper_a_path.exists(),
        "original paper_a.pdf must be moved out of vault root"
    );
    let trashed_path = vault_dir
        .join(".glossgraph")
        .join("trash")
        .join("paper_a.pdf");
    assert!(
        trashed_path.exists(),
        "paper_a.pdf must be safely moved into <vault>/.glossgraph/trash/"
    );
    assert!(!reopened
        .state
        .snapshot()
        .documents
        .contains_key(&paper_a_id));
    assert!(reopened.state.snapshot().cards.is_empty());
    assert!(reopened.state.snapshot().anchors.is_empty());
    assert!(reopened
        .state
        .snapshot()
        .documents
        .contains_key(&paper_b_id));

    reopened.flush_storage().unwrap();
    drop(reopened);

    let reader = StorageEngine::open(&vault_db_path).unwrap();
    let persisted = reader.load_snapshot().unwrap();
    assert!(!persisted.documents.contains_key(&paper_a_id));
    assert!(persisted.documents.contains_key(&paper_b_id));
    assert!(persisted.cards.is_empty());
    assert!(persisted.anchors.is_empty());
}

#[test]
fn e2e_adaptive_mindmap_layout_prevents_overlap_and_silent_relayout_preserves_undo() {
    let temp = TempDirGuard::new("adaptive-layout");
    let data_dir = temp.path.join("workspace_data");
    let mut ctrl = AppController::open_with_debounce(&data_dir, 20).unwrap();

    // Build a parent with 3 mixed siblings:
    // 1. Tall region screenshot sibling (256 x 280)
    // 2. Standard text sibling (220 x 72)
    // 3. Expanded-note sibling (256 x 190)
    ctrl.handle_intent(UiIntent::CreateStandaloneCard {
        title_or_excerpt: "主题父节点".to_owned(),
        parent_node_id: None,
    });
    let parent_node = ctrl.selected_node_id.unwrap();

    ctrl.handle_intent(UiIntent::CreateStandaloneCard {
        title_or_excerpt: "截图卡片".to_owned(),
        parent_node_id: Some(parent_node),
    });
    let screenshot_node = ctrl.selected_node_id.unwrap();

    ctrl.handle_intent(UiIntent::CreateStandaloneCard {
        title_or_excerpt: "文本卡片".to_owned(),
        parent_node_id: Some(parent_node),
    });
    let text_node = ctrl.selected_node_id.unwrap();

    ctrl.handle_intent(UiIntent::CreateStandaloneCard {
        title_or_excerpt: "批注展开卡片".to_owned(),
        parent_node_id: Some(parent_node),
    });
    let note_node = ctrl.selected_node_id.unwrap();

    // Intentionally stack all siblings at the same overlapping origin before auto-layout.
    for &nid in &[parent_node, screenshot_node, text_node, note_node] {
        ctrl.handle_intent(UiIntent::MoveMindMapNodeLive {
            node_id: nid,
            x: 10.0,
            y: 10.0,
        });
    }
    let pre_layout_parent_pos = {
        let n = &ctrl.state.snapshot().mindmap_nodes[&parent_node];
        (n.x, n.y)
    };
    assert_eq!(pre_layout_parent_pos, (10.0, 10.0));

    let mut sizes_initial = HashMap::new();
    sizes_initial.insert(parent_node, (220.0_f32, 72.0_f32));
    sizes_initial.insert(screenshot_node, (256.0_f32, 280.0_f32));
    sizes_initial.insert(text_node, (220.0_f32, 72.0_f32));
    sizes_initial.insert(note_node, (256.0_f32, 190.0_f32));

    // 1. Explicit auto-layout (record_undo = true)
    ctrl.handle_intent(UiIntent::AutoLayoutMindMapWithSizes {
        node_sizes: sizes_initial.clone(),
        record_undo: true,
    });
    assert_eq!(ctrl.status_message.as_deref(), Some("已完成脑图自动排版"));
    assert!(ctrl.status_undoable);

    let assert_zero_overlap_and_clearance = |ctrl: &AppController,
                                             sizes: &HashMap<
        gloss_core::MindMapNodeId,
        (f32, f32),
    >| {
        let nodes = &ctrl.state.snapshot().mindmap_nodes;
        let all_ids = [parent_node, screenshot_node, text_node, note_node];
        for i in 0..all_ids.len() {
            let a_id = all_ids[i];
            let a = &nodes[&a_id];
            let (aw, ah) = sizes[&a_id];
            for &b_id in &all_ids[(i + 1)..] {
                let b = &nodes[&b_id];
                let (bw, bh) = sizes[&b_id];
                let overlaps = a.x < b.x + bw && b.x < a.x + aw && a.y < b.y + bh && b.y < a.y + ah;
                assert!(
                        !overlaps,
                        "AABB overlap detected between {a_id} at ({}, {}) [{aw}x{ah}] and {b_id} at ({}, {}) [{bw}x{bh}]",
                        a.x, a.y, b.x, b.y
                    );
            }
        }

        let s = &nodes[&screenshot_node];
        let t = &nodes[&text_node];
        let n = &nodes[&note_node];
        let (_, sh) = sizes[&screenshot_node];
        let (_, th) = sizes[&text_node];
        assert!(
            t.y - (s.y + sh) >= 16.0 - 1e-4,
            "expected >= 16pt clearance between screenshot and text siblings, got {}",
            t.y - (s.y + sh)
        );
        assert!(
            n.y - (t.y + th) >= 16.0 - 1e-4,
            "expected >= 16pt clearance between text and note siblings, got {}",
            n.y - (t.y + th)
        );
    };

    assert_zero_overlap_and_clearance(&ctrl, &sizes_initial);
    let parent_y_after_initial = ctrl.state.snapshot().mindmap_nodes[&parent_node].y;

    // 2. Silent incremental re-layout (record_undo = false) after note expands taller (256 x 260)
    let mut sizes_expanded = sizes_initial.clone();
    sizes_expanded.insert(note_node, (256.0_f32, 260.0_f32));
    ctrl.status_message = None;
    ctrl.status_undoable = false;

    ctrl.handle_intent(UiIntent::AutoLayoutMindMapWithSizes {
        node_sizes: sizes_expanded.clone(),
        record_undo: false,
    });
    assert!(
        ctrl.status_message.is_none(),
        "silent incremental re-layout must not emit a status toast"
    );
    assert_zero_overlap_and_clearance(&ctrl, &sizes_expanded);
    let parent_y_after_silent = ctrl.state.snapshot().mindmap_nodes[&parent_node].y;
    assert!(
        (parent_y_after_silent - parent_y_after_initial).abs() > 1.0,
        "parent vertical centering should adjust when bottom sibling grows taller"
    );

    // 3. Single Undo must revert the explicit auto-layout back to pre-layout (10.0, 10.0),
    //    proving the silent re-layout did NOT pollute the undo stack.
    ctrl.handle_intent(UiIntent::Undo);
    let parent_after_undo = &ctrl.state.snapshot().mindmap_nodes[&parent_node];
    assert_eq!((parent_after_undo.x, parent_after_undo.y), (10.0, 10.0));
}

#[test]
fn e2e_delete_card_permanently_clears_db_region_anchor_and_disk_png_blob() {
    let temp = TempDirGuard::new("hard-delete-blob");
    let vault_dir = temp.path.join("HardDeleteVault");
    fs::create_dir_all(&vault_dir).unwrap();

    let pdf_path = vault_dir.join("figure_paper.pdf");
    fs::write(
        &pdf_path,
        create_minimal_test_pdf(&["GlossGraph Hard Delete Region Figure Page"]),
    )
    .unwrap();

    let mut ctrl = AppController::open_vault_with_debounce(&vault_dir, 25).unwrap();
    poll_until(
        &mut ctrl,
        Duration::from_secs(5),
        "vault scan lazily registers figure_paper.pdf",
        |c| c.state.snapshot().documents.len() == 1 && !c.has_pending_background_work(),
    );
    let doc_id = *ctrl.state.snapshot().documents.keys().next().unwrap();

    // Explicitly select the lazily scanned document so it opens on demand before cropping.
    ctrl.handle_intent(UiIntent::SelectDocument(doc_id));
    poll_until(
        &mut ctrl,
        Duration::from_secs(5),
        "figure_paper.pdf opened on demand",
        |c| c.doc_page_sizes_pt.contains_key(&doc_id),
    );

    // Crop a region excerpt -> writes <vault>/.glossgraph/blobs/<hash>.png on disk.
    ctrl.handle_intent(UiIntent::CropRegionExcerpt {
        doc_id,
        page_idx: 0,
        norm_rect: NormRect::new(0.10, 0.05, 0.40, 0.18).unwrap(),
        caption: "架构图摘录".to_owned(),
        add_to_mindmap: true,
    });
    poll_until(
        &mut ctrl,
        Duration::from_secs(5),
        "region excerpt created",
        |c| c.state.snapshot().cards.len() == 1 && c.state.snapshot().anchors.len() == 1,
    );

    let card_id = *ctrl.state.snapshot().cards.keys().next().unwrap();
    let anchor_id = *ctrl.state.snapshot().anchors.keys().next().unwrap();
    let blob_hash = match &ctrl.state.snapshot().anchors[&anchor_id].payload {
        AnchorPayload::Region {
            image_blob_hash, ..
        } => image_blob_hash.clone(),
        other => panic!("expected Region anchor, got {other:?}"),
    };
    assert!(!blob_hash.is_empty());

    // Decode the region preview so memory caches are populated before hard delete.
    ctrl.request_all_card_region_previews();
    poll_until(
        &mut ctrl,
        Duration::from_secs(5),
        "region blob decoded into controller cache",
        |c| {
            c.pending_region_textures
                .iter()
                .any(|tex| tex.blob_hash == blob_hash)
        },
    );

    ctrl.flush_storage().unwrap();
    let blob_png_path = vault_dir
        .join(".glossgraph")
        .join("blobs")
        .join(format!("{blob_hash}.png"));
    assert!(
        blob_png_path.exists(),
        "expected region PNG blob on disk at {blob_png_path:?}"
    );
    let db_path = vault_dir.join(".glossgraph").join("glossgraph.db");
    {
        let reader = StorageEngine::open(&db_path).unwrap();
        let persisted = reader.load_snapshot().unwrap();
        assert_eq!(persisted.cards.len(), 1);
        assert_eq!(persisted.mindmap_nodes.len(), 1);
        assert_eq!(persisted.anchors.len(), 1);
        assert!(matches!(
            &persisted.anchors[&anchor_id].payload,
            AnchorPayload::Region {
                image_blob_hash, ..
            } if image_blob_hash == &blob_hash
        ));
    }

    // Hard-delete card permanently and flush storage -> DB records AND disk PNG must both be gone.
    ctrl.handle_intent(UiIntent::DeleteCardPermanently { card_id });
    ctrl.flush_storage().unwrap();

    assert!(ctrl.state.snapshot().cards.is_empty());
    assert!(ctrl.state.snapshot().mindmap_nodes.is_empty());
    assert!(ctrl.state.snapshot().anchors.is_empty());
    assert!(ctrl.pending_region_textures.is_empty());

    {
        let reader = StorageEngine::open(&db_path).unwrap();
        let persisted = reader.load_snapshot().unwrap();
        assert!(persisted.cards.is_empty(), "SQLite cards must be empty");
        assert!(
            persisted.mindmap_nodes.is_empty(),
            "SQLite mindmap_nodes must be empty"
        );
        assert!(
            persisted.anchors.is_empty(),
            "SQLite region anchors must be empty"
        );
    }

    assert!(
        !blob_png_path.exists(),
        "orphaned region PNG blob at {blob_png_path:?} must be synchronously deleted from disk"
    );
}

fn crc32_ieee(bytes: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn build_stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central_dir = Vec::new();

    for &(name, data) in entries {
        let name_bytes = name.as_bytes();
        let crc = crc32_ieee(data);
        let size = data.len() as u32;
        let local_offset = out.len() as u32;

        // Local file header (method 0 = stored)
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);

        // Central directory header
        central_dir.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central_dir.extend_from_slice(&20u16.to_le_bytes());
        central_dir.extend_from_slice(&20u16.to_le_bytes());
        central_dir.extend_from_slice(&0u16.to_le_bytes());
        central_dir.extend_from_slice(&0u16.to_le_bytes());
        central_dir.extend_from_slice(&0u16.to_le_bytes());
        central_dir.extend_from_slice(&0u16.to_le_bytes());
        central_dir.extend_from_slice(&crc.to_le_bytes());
        central_dir.extend_from_slice(&size.to_le_bytes());
        central_dir.extend_from_slice(&size.to_le_bytes());
        central_dir.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        central_dir.extend_from_slice(&0u16.to_le_bytes());
        central_dir.extend_from_slice(&0u16.to_le_bytes());
        central_dir.extend_from_slice(&0u16.to_le_bytes());
        central_dir.extend_from_slice(&0u16.to_le_bytes());
        central_dir.extend_from_slice(&0u32.to_le_bytes());
        central_dir.extend_from_slice(&local_offset.to_le_bytes());
        central_dir.extend_from_slice(name_bytes);
    }

    let cd_offset = out.len() as u32;
    let cd_size = central_dir.len() as u32;
    let count = entries.len() as u16;
    out.extend_from_slice(&central_dir);

    // End of central directory record
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn build_minimal_test_epub(title: &str, paragraph: &str) -> Vec<u8> {
    let container_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles>
    <rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#;

    let content_opf = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
  <metadata><dc:title xmlns:dc="http://purl.org/dc/elements/1.1/">{title}</dc:title></metadata>
  <manifest>
    <item id="ch1" href="chapter1.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine>
    <itemref idref="ch1"/>
  </spine>
</package>"#
    );

    let chapter_xhtml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
  <body>
    <h1>{title}</h1>
    <p>{paragraph}</p>
  </body>
</html>"#
    );

    build_stored_zip(&[
        ("mimetype", b"application/epub+zip"),
        ("META-INF/container.xml", container_xml.as_bytes()),
        ("OEBPS/content.opf", content_opf.as_bytes()),
        ("OEBPS/chapter1.xhtml", chapter_xhtml.as_bytes()),
    ])
}

#[test]
fn e2e_multi_format_copy_import_dedup_rename_and_open_md_img_epub() {
    let temp = TempDirGuard::new("multi-format-import");
    let vault_dir = temp.path.join("MultiFormatVault");
    let external_dir = temp.path.join("external_sources");
    let external_dir_v2 = temp.path.join("external_sources_v2");
    let png_scratch_dir = temp.path.join("png_scratch");
    fs::create_dir_all(&vault_dir).unwrap();
    fs::create_dir_all(&external_dir).unwrap();
    fs::create_dir_all(&external_dir_v2).unwrap();
    fs::create_dir_all(&png_scratch_dir).unwrap();

    // Create external .md, .png, and .epub files outside the vault.
    let md_v1_content = "# GlossGraph 多格式精读\n\n支持 **Markdown** 虚拟分页与锚点。\n";
    let md_src = external_dir.join("notes.md");
    fs::write(&md_src, md_v1_content).unwrap();

    let rgba_16x16 = [64u8, 128, 220, 255].repeat(16 * 16);
    let cropped = crop_rgba_to_png_blob(
        &rgba_16x16,
        16,
        16,
        NormRect::new(0.0, 0.0, 1.0, 1.0).unwrap(),
        &png_scratch_dir,
    )
    .unwrap();
    let png_src = external_dir.join("diagram.png");
    fs::copy(&cropped.path, &png_src).unwrap();

    let epub_src = external_dir.join("book.epub");
    fs::write(
        &epub_src,
        build_minimal_test_epub("EPUB 第一章", "GlossGraph pure Rust EPUB reflow content."),
    )
    .unwrap();

    // Open vault and import all 3 external files via UiIntent::ImportExternalDocuments.
    let mut ctrl = AppController::open_vault_with_debounce(&vault_dir, 25).unwrap();
    poll_until(
        &mut ctrl,
        Duration::from_secs(5),
        "initial empty vault scan",
        |c| !c.has_pending_background_work(),
    );

    ctrl.handle_intent(UiIntent::ImportExternalDocuments(vec![
        md_src.clone(),
        png_src.clone(),
        epub_src.clone(),
    ]));

    poll_until(
        &mut ctrl,
        Duration::from_secs(10),
        "all 3 multi-format documents imported, registered, and last rendered",
        |c| {
            c.state.snapshot().documents.len() == 3
                && !c.has_pending_background_work()
                && c.pending_page_texture.is_some()
        },
    );

    // Verify all 3 files were copied into <vault_dir>/.
    assert!(vault_dir.join("notes.md").exists());
    assert!(vault_dir.join("diagram.png").exists());
    assert!(vault_dir.join("book.epub").exists());

    let find_doc = |c: &AppController, rel: &str| {
        c.state
            .snapshot()
            .documents
            .values()
            .find(|d| d.relative_path.as_deref() == Some(rel))
            .cloned()
            .unwrap_or_else(|| panic!("expected registered document '{rel}'"))
    };

    let md_doc = find_doc(&ctrl, "notes.md");
    let png_doc = find_doc(&ctrl, "diagram.png");
    let epub_doc = find_doc(&ctrl, "book.epub");

    assert_eq!(md_doc.format, DocumentFormat::Markdown);
    assert_eq!(png_doc.format, DocumentFormat::Image);
    assert_eq!(epub_doc.format, DocumentFormat::Epub);

    // Last imported document (book.epub) must automatically become active and render RGBA texture.
    assert_eq!(ctrl.active_doc_id, Some(epub_doc.id));
    let epub_tex = ctrl.pending_page_texture.take().unwrap();
    assert_eq!(epub_tex.doc_id, epub_doc.id);
    assert!(epub_tex.width > 0 && epub_tex.height > 0);
    assert_eq!(
        epub_tex.rgba.len(),
        (epub_tex.width as usize) * (epub_tex.height as usize) * 4
    );

    // Select Markdown and Image documents and verify each renders to a valid RGBA page texture.
    ctrl.handle_intent(UiIntent::SelectDocument(md_doc.id));
    poll_until(
        &mut ctrl,
        Duration::from_secs(5),
        "Markdown page 0 RGBA render",
        |c| {
            c.pending_page_texture
                .as_ref()
                .is_some_and(|t| t.doc_id == md_doc.id)
        },
    );
    let md_tex = ctrl.pending_page_texture.take().unwrap();
    assert!(md_tex.width > 0 && md_tex.height > 0);
    assert_eq!(
        md_tex.rgba.len(),
        (md_tex.width as usize) * (md_tex.height as usize) * 4
    );

    ctrl.handle_intent(UiIntent::SelectDocument(png_doc.id));
    poll_until(
        &mut ctrl,
        Duration::from_secs(5),
        "Image page 0 RGBA render",
        |c| {
            c.pending_page_texture
                .as_ref()
                .is_some_and(|t| t.doc_id == png_doc.id)
        },
    );
    let png_tex = ctrl.pending_page_texture.take().unwrap();
    assert!(png_tex.width > 0 && png_tex.height > 0);
    assert_eq!(
        png_tex.rgba.len(),
        (png_tex.width as usize) * (png_tex.height as usize) * 4
    );

    // Re-import the identical notes.md -> BLAKE3 dedup reuses existing file (no notes-1.md created)
    // and switches active_doc_id back to md_doc.
    ctrl.handle_intent(UiIntent::ImportExternalDocuments(vec![md_src]));
    poll_until(
        &mut ctrl,
        Duration::from_secs(5),
        "duplicate notes.md reused without creating notes-1.md",
        |c| !c.has_pending_background_work() && c.active_doc_id == Some(md_doc.id),
    );
    assert!(
        !vault_dir.join("notes-1.md").exists(),
        "BLAKE3 duplicate import must reuse existing notes.md rather than creating notes-1.md"
    );
    assert_eq!(ctrl.state.snapshot().documents.len(), 3);

    // Import a DIFFERENT notes.md with the SAME filename -> collision-safe rename to notes-1.md!
    let md_v2_content = "# GlossGraph 修订版\n\n这是同名但内容不同的第二份 Markdown 文档。\n";
    let md_src_v2 = external_dir_v2.join("notes.md");
    fs::write(&md_src_v2, md_v2_content).unwrap();

    ctrl.pending_page_texture = None;
    ctrl.handle_intent(UiIntent::ImportExternalDocuments(vec![md_src_v2]));
    poll_until(
        &mut ctrl,
        Duration::from_secs(5),
        "collision-safe renamed notes-1.md registered and rendered",
        |c| {
            c.state.snapshot().documents.len() == 4
                && !c.has_pending_background_work()
                && c.pending_page_texture.is_some()
        },
    );

    assert!(vault_dir.join("notes.md").exists());
    assert!(vault_dir.join("notes-1.md").exists());
    assert_eq!(
        fs::read_to_string(vault_dir.join("notes.md")).unwrap(),
        md_v1_content
    );
    assert_eq!(
        fs::read_to_string(vault_dir.join("notes-1.md")).unwrap(),
        md_v2_content
    );

    let renamed_md_doc = find_doc(&ctrl, "notes-1.md");
    assert_eq!(renamed_md_doc.format, DocumentFormat::Markdown);
    assert_eq!(ctrl.active_doc_id, Some(renamed_md_doc.id));
    let renamed_tex = ctrl.pending_page_texture.take().unwrap();
    assert_eq!(renamed_tex.doc_id, renamed_md_doc.id);
    assert!(renamed_tex.width > 0 && renamed_tex.height > 0);

    // Flush and reopen vault to verify all DocumentFormat variants persist cleanly in SQLite v4.
    ctrl.flush_storage().unwrap();
    drop(ctrl);

    let reopened = AppController::open_vault_with_debounce(&vault_dir, 25).unwrap();
    assert_eq!(reopened.state.snapshot().documents.len(), 4);
    assert_eq!(
        reopened.state.snapshot().documents[&md_doc.id].format,
        DocumentFormat::Markdown
    );
    assert_eq!(
        reopened.state.snapshot().documents[&png_doc.id].format,
        DocumentFormat::Image
    );
    assert_eq!(
        reopened.state.snapshot().documents[&epub_doc.id].format,
        DocumentFormat::Epub
    );
    assert_eq!(
        reopened.state.snapshot().documents[&renamed_md_doc.id].format,
        DocumentFormat::Markdown
    );
}

#[test]
fn e2e_lazy_vault_scan_does_not_open_pdfs_and_close_tab_releases_memory() {
    let temp = TempDirGuard::new("lazy-scan-close-tab");
    let vault_dir = temp.path.join("LazyVault");
    fs::create_dir_all(&vault_dir).unwrap();

    let valid_pdf = vault_dir.join("valid.pdf");
    let corrupt_pdf = vault_dir.join("corrupt.pdf");
    fs::write(
        &valid_pdf,
        create_minimal_test_pdf(&["Lazy Valid Page One", "Lazy Valid Page Two"]),
    )
    .unwrap();
    fs::write(&corrupt_pdf, b"not a valid pdf file at all").unwrap();

    let mut ctrl = AppController::open_vault_with_debounce(&vault_dir, 25).unwrap();
    ctrl.handle_intent(UiIntent::RefreshVaultFolder);

    poll_until(
        &mut ctrl,
        Duration::from_secs(5),
        "lazy vault scan registers both valid and corrupt PDFs without parsing",
        |c| c.state.snapshot().documents.len() == 2 && !c.has_pending_background_work(),
    );

    // Both documents must be registered lazily with page_count == 0 and 0 open backend instances.
    assert_eq!(
        ctrl.docs.open_document_count(),
        0,
        "lazy vault scan must never open or parse PDFs eagerly"
    );
    assert!(ctrl.open_doc_tabs.is_empty());
    assert!(ctrl.active_doc_id.is_none());

    let valid_doc = ctrl
        .state
        .snapshot()
        .documents
        .values()
        .find(|d| d.relative_path.as_deref() == Some("valid.pdf"))
        .expect("valid.pdf must be lazily registered")
        .clone();
    let corrupt_doc = ctrl
        .state
        .snapshot()
        .documents
        .values()
        .find(|d| d.relative_path.as_deref() == Some("corrupt.pdf"))
        .expect("corrupt.pdf must be lazily registered")
        .clone();
    assert_eq!(valid_doc.page_count, 0);
    assert_eq!(corrupt_doc.page_count, 0);

    // Selecting valid.pdf opens it on demand, updates page_count to 2, populates open_doc_tabs and tile cache.
    ctrl.handle_intent(UiIntent::SelectDocument(valid_doc.id));
    poll_until(
        &mut ctrl,
        Duration::from_secs(5),
        "valid.pdf opened on demand and page 0 rendered",
        |c| {
            c.state
                .snapshot()
                .documents
                .get(&valid_doc.id)
                .is_some_and(|d| d.page_count == 2)
                && c.pending_page_texture
                    .as_ref()
                    .is_some_and(|t| t.doc_id == valid_doc.id)
        },
    );

    assert_eq!(ctrl.open_doc_tabs, vec![valid_doc.id]);
    assert_eq!(ctrl.active_doc_id, Some(valid_doc.id));
    assert_eq!(ctrl.docs.open_document_count(), 1);
    assert!(
        ctrl.docs.cache_bytes() > 0,
        "tile cache must be populated after rendering valid.pdf"
    );

    // Create an excerpt card so we can verify closing the tab preserves all DB cards/anchors/documents.
    ctrl.handle_intent(UiIntent::CropRegionExcerpt {
        doc_id: valid_doc.id,
        page_idx: 0,
        norm_rect: NormRect::new(0.05, 0.03, 0.65, 0.12).unwrap(),
        caption: "Valid Doc Region".to_owned(),
        add_to_mindmap: true,
    });
    poll_until(
        &mut ctrl,
        Duration::from_secs(5),
        "region excerpt created on valid.pdf",
        |c| c.state.snapshot().cards.len() == 1,
    );

    // Close the document tab -> destroys backend parser instance and evicts all tile cache bytes.
    ctrl.handle_intent(UiIntent::CloseDocumentTab(valid_doc.id));
    assert!(ctrl.open_doc_tabs.is_empty());
    assert!(ctrl.active_doc_id.is_none());
    assert!(!ctrl.doc_page_metrics.contains_key(&valid_doc.id));
    assert!(!ctrl.doc_page_sizes_pt.contains_key(&valid_doc.id));

    poll_until(
        &mut ctrl,
        Duration::from_secs(5),
        "CloseDocumentTab releases backend parser and CPU tile cache",
        |c| c.docs.open_document_count() == 0 && c.docs.cache_bytes() == 0,
    );

    // DB documents and cards remain completely intact (and page_count == 2 persisted to SQLite).
    assert_eq!(ctrl.state.snapshot().documents.len(), 2);
    assert_eq!(ctrl.state.snapshot().cards.len(), 1);
    ctrl.flush_storage().unwrap();
    let db_path = vault_dir.join(".glossgraph").join("glossgraph.db");
    let reader = StorageEngine::open(&db_path).unwrap();
    let persisted = reader.load_snapshot().unwrap();
    assert_eq!(persisted.documents.len(), 2);
    assert_eq!(persisted.documents[&valid_doc.id].page_count, 2);
    assert_eq!(persisted.cards.len(), 1);
}

#[test]
fn e2e_locate_anchor_in_mindmap_expands_collapsed_ancestors_and_handles_unmapped_card() {
    let temp = TempDirGuard::new("locate-anchor-mindmap");
    let data_dir = temp.path.join("workspace_data");
    let pdf_path = temp.path.join("locate_test.pdf");
    fs::write(
        &pdf_path,
        create_minimal_test_pdf(&["GlossGraph Locate Anchor Figure Page"]),
    )
    .unwrap();

    let mut ctrl = AppController::open_with_debounce(&data_dir, 25).unwrap();
    ctrl.open_pdf_path(&pdf_path);
    poll_until(
        &mut ctrl,
        Duration::from_secs(5),
        "open locate_test.pdf",
        |c| c.state.snapshot().documents.len() == 1 && c.pending_page_texture.is_some(),
    );
    let doc_id = ctrl.active_doc_id.unwrap();
    ctrl.pending_page_texture.take();

    // 1. Create a parent node and a child region excerpt card nested under it.
    ctrl.handle_intent(UiIntent::CreateStandaloneCard {
        title_or_excerpt: "父级主题节点".to_owned(),
        parent_node_id: None,
    });
    let parent_node_id = ctrl.selected_node_id.unwrap();

    ctrl.handle_intent(UiIntent::CropRegionExcerpt {
        doc_id,
        page_idx: 0,
        norm_rect: NormRect::new(0.10, 0.05, 0.40, 0.18).unwrap(),
        caption: "子节点截图摘录".to_owned(),
        add_to_mindmap: true,
    });
    poll_until(
        &mut ctrl,
        Duration::from_secs(5),
        "child region excerpt created under parent",
        |c| c.state.snapshot().cards.len() == 2 && c.state.snapshot().anchors.len() == 1,
    );

    let anchor_id = *ctrl.state.snapshot().anchors.keys().next().unwrap();
    let card_id = ctrl.state.card_for_anchor(anchor_id).unwrap().id;
    let child_node_id = ctrl.state.nodes_for_card(card_id)[0].id;
    assert_eq!(
        ctrl.state.snapshot().mindmap_nodes[&child_node_id].parent_id,
        Some(parent_node_id)
    );

    // 2. Collapse parent node, then send UiIntent::LocateAnchorInMindMap { anchor_id }.
    ctrl.handle_intent(UiIntent::ToggleMindMapNodeCollapse {
        node_id: parent_node_id,
    });
    assert!(ctrl.state.snapshot().mindmap_nodes[&parent_node_id].collapsed);

    ctrl.selected_node_id = None;
    ctrl.focus_mindmap_node_request = None;
    ctrl.focus_sidebar_card_request = None;

    ctrl.handle_intent(UiIntent::LocateAnchorInMindMap { anchor_id });
    assert!(
        !ctrl.state.snapshot().mindmap_nodes[&parent_node_id].collapsed,
        "LocateAnchorInMindMap must auto-expand collapsed ancestors"
    );
    assert_eq!(ctrl.selected_node_id, Some(child_node_id));
    assert_eq!(ctrl.focus_mindmap_node_request, Some(child_node_id));
    assert_eq!(ctrl.focus_sidebar_card_request, None);

    // 3. Remove the child node from mindmap -> LocateAnchorInMindMap falls back to sidebar card + Chinese Toast.
    ctrl.handle_intent(UiIntent::RemoveMindMapNode {
        node_id: child_node_id,
        reparent_children: true,
    });
    ctrl.focus_mindmap_node_request = None;
    ctrl.focus_sidebar_card_request = None;
    ctrl.status_message = None;

    ctrl.handle_intent(UiIntent::LocateAnchorInMindMap { anchor_id });
    assert_eq!(ctrl.selected_node_id, None);
    assert_eq!(ctrl.focus_mindmap_node_request, None);
    assert_eq!(ctrl.focus_sidebar_card_request, Some(card_id));
    assert!(
        ctrl.status_message
            .as_deref()
            .is_some_and(|s| s.contains("已移出脑图")),
        "expected non-blocking Chinese Toast containing '已移出脑图', got {:?}",
        ctrl.status_message
    );
}

#[test]
fn e2e_optimistic_region_excerpt_zero_rerender_direct_gpu_and_async_flush() {
    let temp = TempDirGuard::new("optimistic-region-excerpt");
    let vault_dir = temp.path.join("vault");
    fs::create_dir_all(&vault_dir).unwrap();

    let pdf_path = vault_dir.join("fast_excerpt.pdf");
    fs::write(
        &pdf_path,
        create_minimal_test_pdf(&["GlossGraph Optimistic Fast Region Excerpt Page"]),
    )
    .unwrap();

    let mut controller = AppController::open_vault_with_debounce(&vault_dir, 25).unwrap();

    // Wait for vault scan to discover fast_excerpt.pdf, then select it and render page 0 into cached_page_rgba.
    poll_until(
        &mut controller,
        Duration::from_secs(5),
        "vault discovers fast_excerpt.pdf",
        |c| c.state.snapshot().documents.len() == 1,
    );
    let doc_id = *controller.state.snapshot().documents.keys().next().unwrap();
    controller.handle_intent(UiIntent::SelectDocument(doc_id));
    poll_until(
        &mut controller,
        Duration::from_secs(5),
        "page 0 rendered into cached_page_rgba",
        |c| {
            c.pending_page_texture
                .as_ref()
                .is_some_and(|t| t.doc_id == doc_id && t.page_idx == 0)
        },
    );
    controller.pending_page_texture.take();
    assert!(controller.take_pending_region_textures().is_empty());

    // Invoke CropRegionExcerpt and assert IMMEDIATELY WITHOUT polling DocWorker at all!
    let norm_rect = NormRect::new(0.10, 0.05, 0.40, 0.20).unwrap();
    let started = Instant::now();
    controller.handle_intents(vec![UiIntent::CropRegionExcerpt {
        doc_id,
        page_idx: 0,
        norm_rect,
        caption: "极速零往返截图".to_owned(),
        add_to_mindmap: true,
    }]);
    let main_thread_elapsed = started.elapsed();
    assert!(
        main_thread_elapsed < Duration::from_millis(100),
        "optimistic main-thread region excerpt took unexpectedly long: {main_thread_elapsed:?}"
    );

    // 1. Card, Anchor, and MindMapNode are IMMEDIATELY present in authoritative state (same-frame creation).
    let snapshot = controller.state.snapshot();
    assert_eq!(snapshot.cards.len(), 1);
    assert_eq!(snapshot.anchors.len(), 1);
    assert_eq!(snapshot.mindmap_nodes.len(), 1);
    assert_eq!(
        controller.status_message.as_deref(),
        Some("已创建区域截图摘录")
    );
    assert!(controller.status_undoable);

    let (&card_id, card) = snapshot.cards.iter().next().unwrap();
    assert_eq!(card.excerpt_text, "极速零往返截图");
    let anchor_id = card.anchor_id.unwrap();
    let blob_hash = match &snapshot.anchors[&anchor_id].payload {
        AnchorPayload::Region {
            norm_rect: saved_rect,
            image_blob_hash,
            ..
        } => {
            assert_eq!(*saved_rect, norm_rect);
            image_blob_hash.clone()
        }
        other => panic!("expected Region anchor, got {other:?}"),
    };
    assert!(!blob_hash.is_empty());

    // 2. take_pending_region_textures() IMMEDIATELY yields raw RGBA pixels (zero PNG decode round-trip!).
    let pending_textures = controller.take_pending_region_textures();
    assert_eq!(pending_textures.len(), 1);
    let tex = &pending_textures[0];
    assert_eq!(tex.blob_hash, blob_hash);
    assert!(tex.width > 0 && tex.height > 0);
    assert_eq!(
        tex.rgba.len(),
        (tex.width as usize) * (tex.height as usize) * 4
    );

    // 3. flush_storage() drains both async PNG persist and SQLite WAL; disk PNG decodes cleanly and reopen recovers state.
    controller.flush_storage().unwrap();
    let blob_dir = vault_dir.join(".glossgraph").join("blobs");
    let blob_png_path = blob_dir.join(format!("{blob_hash}.png"));
    assert!(
        blob_png_path.exists(),
        "expected persisted PNG blob at {blob_png_path:?}"
    );
    let (decoded_w, decoded_h, decoded_rgba) =
        gloss_doc::load_blob_rgba(&blob_dir, &blob_hash).unwrap();
    assert_eq!((decoded_w, decoded_h), (tex.width, tex.height));
    assert_eq!(decoded_rgba.as_slice(), &*tex.rgba);

    drop(controller);

    let reopened = AppController::open_vault_with_debounce(&vault_dir, 25).unwrap();
    let reopened_snap = reopened.state.snapshot();
    assert_eq!(reopened_snap.cards.len(), 1);
    assert_eq!(reopened_snap.anchors.len(), 1);
    assert_eq!(reopened_snap.mindmap_nodes.len(), 1);
    assert_eq!(reopened_snap.cards[&card_id].excerpt_text, "极速零往返截图");
    assert!(matches!(
        &reopened_snap.anchors[&anchor_id].payload,
        AnchorPayload::Region {
            image_blob_hash, ..
        } if image_blob_hash == &blob_hash
    ));
}

#[test]
fn e2e_two_pass_render_1_page_ram_budget_and_incremental_vault_scan() {
    use gloss_doc::{RenderPass, PASS1_PREVIEW_SCALE};

    let temp = TempDirGuard::new("two-pass-1page-incremental");
    let vault_dir = temp.path.join("PerfVault");
    fs::create_dir_all(&vault_dir).unwrap();

    // Populate vault with 3 PDFs (one 5-page PDF + two 1-page PDFs).
    let multi_pdf = vault_dir.join("five_pages.pdf");
    fs::write(
        &multi_pdf,
        create_minimal_test_pdf(&["Page 1", "Page 2", "Page 3", "Page 4", "Page 5"]),
    )
    .unwrap();
    fs::write(
        vault_dir.join("notes_a.pdf"),
        create_minimal_test_pdf(&["Notes A"]),
    )
    .unwrap();
    fs::write(
        vault_dir.join("notes_b.pdf"),
        create_minimal_test_pdf(&["Notes B"]),
    )
    .unwrap();

    // 1. Open vault -> incremental ScanVaultMetadata registers all 3 files lazily (page_count == 0,
    //    meta-* fingerprint, 0 open PDFs in worker pool).
    let mut ctrl = AppController::open_vault_with_debounce(&vault_dir, 25).unwrap();
    poll_until(
        &mut ctrl,
        Duration::from_secs(5),
        "incremental vault metadata scan registers all 3 files lazily",
        |c| c.state.snapshot().documents.len() == 3 && !c.has_pending_background_work(),
    );

    assert_eq!(
        ctrl.docs.open_document_count(),
        0,
        "incremental vault scan must not open PDF files"
    );
    for doc in ctrl.state.snapshot().documents.values() {
        assert_eq!(
            doc.page_count, 0,
            "unopened vault docs must remain lazily registered with page_count == 0"
        );
        assert!(
            doc.fingerprint.head_tail_blake3.starts_with("meta-"),
            "incremental vault scan must use lightweight metadata fingerprint without BLAKE3"
        );
    }

    let multi_doc_id = ctrl
        .state
        .snapshot()
        .documents
        .values()
        .find(|d| d.relative_path.as_deref() == Some("five_pages.pdf"))
        .unwrap()
        .id;

    // 2. Select five_pages.pdf -> opens document and renders initial page 0.
    ctrl.handle_intent(UiIntent::SelectDocument(multi_doc_id));
    poll_until(
        &mut ctrl,
        Duration::from_secs(5),
        "five_pages.pdf opened with 5 pages",
        |c| {
            c.doc_page_sizes_pt
                .get(&multi_doc_id)
                .is_some_and(|sizes| sizes.len() == 5)
                && c.pending_page_texture.is_some()
        },
    );
    assert!(
        ctrl.cached_page_rgba_len() <= 1,
        "RAM cache must strictly retain at most 1 page, got {}",
        ctrl.cached_page_rgba_len()
    );
    ctrl.pending_page_textures.clear();
    ctrl.pending_page_texture = None;

    // 3. Pass 1 fast preview (hires_ready = false) across pages 1..=3.
    let target_scale = 2.0_f32;
    let expected_pass1_t =
        AppController::zoom_to_thousandths((target_scale * PASS1_PREVIEW_SCALE).max(0.25));
    ctrl.handle_intent(UiIntent::SyncVisiblePages {
        active_page_idx: 2,
        visible_range: (1, 3),
        window_range: (1, 3),
        render_pages: vec![(1, target_scale), (2, target_scale), (3, target_scale)],
        render_plan: Vec::new(),
        hires_ready: false,
        sub_rects: Vec::new(),
    });
    poll_until(
        &mut ctrl,
        Duration::from_secs(5),
        "Pass 1 preview renders active page 2",
        |c| {
            c.pending_page_texture.as_ref().is_some_and(|t| {
                t.doc_id == multi_doc_id
                    && t.page_idx == 2
                    && t.pass == RenderPass::PreviewPass1
                    && t.zoom_thousandths == expected_pass1_t
                    && t.sub_rect.is_none()
            })
        },
    );
    assert!(
        ctrl.cached_page_rgba_len() <= 1,
        "Pass 1 multi-page render must strictly keep <= 1 page in RAM, got {}",
        ctrl.cached_page_rgba_len()
    );

    // 4. Pass 2 HiRes with >1.5x localized sub_rect on active page 2.
    let sub_rect = NormRect::new(0.10, 0.20, 0.60, 0.50).unwrap();
    ctrl.pending_page_textures.clear();
    ctrl.pending_page_texture = None;
    ctrl.handle_intent(UiIntent::SyncVisiblePages {
        active_page_idx: 2,
        visible_range: (1, 3),
        window_range: (1, 3),
        render_pages: vec![(1, target_scale), (2, target_scale), (3, target_scale)],
        render_plan: Vec::new(),
        hires_ready: true,
        sub_rects: vec![(2, sub_rect)],
    });
    poll_until(
        &mut ctrl,
        Duration::from_secs(5),
        "Pass 2 HiRes sub-tile renders active page 2",
        |c| {
            c.pending_page_texture.as_ref().is_some_and(|t| {
                t.doc_id == multi_doc_id
                    && t.page_idx == 2
                    && t.pass == RenderPass::HiResPass2
                    && t.zoom_thousandths == 2000
                    && t.sub_rect == Some(sub_rect)
            })
        },
    );
    assert!(
        ctrl.cached_page_rgba_len() <= 1,
        "Pass 2 multi-page render must strictly keep <= 1 page in RAM, got {}",
        ctrl.cached_page_rgba_len()
    );

    // 5. Scroll to page 4 -> RAM cache remains strictly <= 1 page.
    ctrl.pending_page_textures.clear();
    ctrl.pending_page_texture = None;
    ctrl.handle_intent(UiIntent::SyncVisiblePages {
        active_page_idx: 4,
        visible_range: (3, 4),
        window_range: (3, 4),
        render_pages: vec![(3, 1.0), (4, 1.0)],
        render_plan: Vec::new(),
        hires_ready: true,
        sub_rects: Vec::new(),
    });
    poll_until(
        &mut ctrl,
        Duration::from_secs(5),
        "Pass 2 HiRes renders scrolled page 4",
        |c| {
            c.pending_page_texture.as_ref().is_some_and(|t| {
                t.doc_id == multi_doc_id && t.page_idx == 4 && t.pass == RenderPass::HiResPass2
            })
        },
    );
    assert!(
        ctrl.cached_page_rgba_len() <= 1,
        "scrolling across pages must strictly retain <= 1 page in RAM, got {}",
        ctrl.cached_page_rgba_len()
    );
}

#[test]
fn e2e_inflight_cleanup_on_window_cancel_and_page_render_failure() {
    use gloss_core::Command;
    use gloss_ui::{PageRenderPlanItem, ReaderRenderPriority};

    let temp = TempDirGuard::new("inflight-cancel-fail-e2e");
    let data_dir = temp.path.join("workspace_data");
    let pdf_path = temp.path.join("ten_pages.pdf");
    let labels: Vec<String> = (1..=10).map(|i| format!("Page {i}")).collect();
    let label_refs: Vec<&str> = labels.iter().map(String::as_str).collect();
    fs::write(&pdf_path, create_minimal_test_pdf(&label_refs)).unwrap();

    let mut ctrl = AppController::open_with_debounce(&data_dir, 25).unwrap();
    ctrl.open_pdf_path(&pdf_path);
    poll_until(
        &mut ctrl,
        Duration::from_secs(5),
        "ten_pages.pdf opened and page 0 rendered",
        |c| c.state.snapshot().documents.len() == 1 && c.pending_page_texture.is_some(),
    );
    let doc_id = ctrl.active_doc_id.unwrap();
    ctrl.pending_page_texture.take();
    ctrl.pending_page_textures.clear();

    // 1. Submit window (0..=6), then immediately move window to (7..=9) -> old jobs cancel cleanly.
    let plan_old: Vec<PageRenderPlanItem> = (0..=6)
        .map(|p| PageRenderPlanItem {
            page_idx: p,
            scale: 1.5,
            priority: if p <= 1 {
                ReaderRenderPriority::P0Visible
            } else {
                ReaderRenderPriority::P1NearPrefetch
            },
            want_hires: true,
        })
        .collect();
    ctrl.handle_intent(UiIntent::SyncVisiblePages {
        active_page_idx: 1,
        visible_range: (0, 1),
        window_range: (0, 6),
        render_pages: (0..=6).map(|p| (p, 1.5)).collect(),
        render_plan: plan_old,
        hires_ready: true,
        sub_rects: Vec::new(),
    });
    assert!(ctrl.inflight_page_renders_len() > 0);

    let plan_new: Vec<PageRenderPlanItem> = (7..=9)
        .map(|p| PageRenderPlanItem {
            page_idx: p,
            scale: 1.5,
            priority: if p == 8 {
                ReaderRenderPriority::P0Visible
            } else {
                ReaderRenderPriority::P1NearPrefetch
            },
            want_hires: true,
        })
        .collect();
    ctrl.handle_intent(UiIntent::SyncVisiblePages {
        active_page_idx: 8,
        visible_range: (8, 8),
        window_range: (7, 9),
        render_pages: (7..=9).map(|p| (p, 1.5)).collect(),
        render_plan: plan_new,
        hires_ready: true,
        sub_rects: Vec::new(),
    });

    poll_until(
        &mut ctrl,
        Duration::from_secs(5),
        "window move cancels 0..=6 and finishes 7..=9 with zero inflight leaks",
        |c| {
            !c.has_pending_background_work()
                && c.inflight_page_renders_len() == 0
                && (7..=9).all(|p| c.has_rendered_page_record(doc_id, p))
        },
    );
    assert_eq!(ctrl.inflight_page_renders_len(), 0);

    // 2. Failing / out-of-bounds page emits PageRenderFailed, clears inflight & records active_page_errors.
    ctrl.dispatch_command(Command::UpdateDocumentMetadata {
        doc_id,
        page_count: 15,
    })
    .unwrap();
    ctrl.handle_intent(UiIntent::SyncVisiblePages {
        active_page_idx: 12,
        visible_range: (12, 12),
        window_range: (12, 12),
        render_pages: vec![(12, 1.5)],
        render_plan: vec![PageRenderPlanItem {
            page_idx: 12,
            scale: 1.5,
            priority: ReaderRenderPriority::P0Visible,
            want_hires: true,
        }],
        hires_ready: true,
        sub_rects: Vec::new(),
    });

    poll_until(
        &mut ctrl,
        Duration::from_secs(5),
        "out-of-bounds page 12 emits PageRenderFailed and clears inflight",
        |c| !c.has_pending_background_work() && c.active_page_errors().contains_key(&12),
    );
    assert_eq!(ctrl.inflight_page_renders_len(), 0);
    assert!(!ctrl.has_pending_background_work());
    let empty_page_tex = HashMap::new();
    let empty_region_tex = HashMap::new();
    let vm = ctrl.view_model(None, &empty_page_tex, None, &empty_region_tex);
    assert!(vm
        .active_page_errors
        .is_some_and(|errs| errs.contains_key(&12)));

    // Re-syncing the exact same broken page must NOT busy-loop re-submit inflight renders.
    ctrl.handle_intent(UiIntent::SyncVisiblePages {
        active_page_idx: 12,
        visible_range: (12, 12),
        window_range: (12, 12),
        render_pages: vec![(12, 1.5)],
        render_plan: vec![PageRenderPlanItem {
            page_idx: 12,
            scale: 1.5,
            priority: ReaderRenderPriority::P0Visible,
            want_hires: true,
        }],
        hires_ready: true,
        sub_rects: Vec::new(),
    });
    assert_eq!(ctrl.inflight_page_renders_len(), 0);

    // Changing zoom clears page_render_errors so user can retry valid pages cleanly.
    ctrl.handle_intent(UiIntent::SetPage(0));
    ctrl.handle_intent(UiIntent::SetZoom(1.25));
    assert!(ctrl.active_page_errors().is_empty());
    poll_until(
        &mut ctrl,
        Duration::from_secs(5),
        "valid page 0 renders after zoom retry",
        |c| !c.has_pending_background_work() && c.inflight_page_renders_len() == 0,
    );
}

#[test]
fn e2e_gpu_eviction_sync_prevents_revisit_page_7_deadlock() {
    use gloss_doc::RenderPass;
    use gloss_ui::{PageRenderPlanItem, ReaderRenderPriority};

    let temp = TempDirGuard::new("revisit-page7-no-deadlock");
    let data_dir = temp.path.join("workspace_data");
    let pdf_path = temp.path.join("ten_pages.pdf");
    let labels: Vec<String> = (1..=10).map(|i| format!("Page {i}")).collect();
    let label_refs: Vec<&str> = labels.iter().map(String::as_str).collect();
    fs::write(&pdf_path, create_minimal_test_pdf(&label_refs)).unwrap();

    let mut ctrl = AppController::open_with_debounce(&data_dir, 25).unwrap();
    ctrl.open_pdf_path(&pdf_path);
    poll_until(
        &mut ctrl,
        Duration::from_secs(5),
        "open ten_pages.pdf",
        |c| c.state.snapshot().documents.len() == 1 && c.pending_page_texture.is_some(),
    );
    let doc_id = ctrl.active_doc_id.unwrap();
    ctrl.pending_page_texture.take();
    ctrl.pending_page_textures.clear();

    // 1. Render Page 6 (0-based 6 = 第7页).
    ctrl.handle_intent(UiIntent::SyncVisiblePages {
        active_page_idx: 6,
        visible_range: (6, 6),
        window_range: (5, 7),
        render_pages: vec![(6, 1.0)],
        render_plan: vec![PageRenderPlanItem {
            page_idx: 6,
            scale: 1.0,
            priority: ReaderRenderPriority::P0Visible,
            want_hires: true,
        }],
        hires_ready: true,
        sub_rects: Vec::new(),
    });
    poll_until(
        &mut ctrl,
        Duration::from_secs(5),
        "initial render of page 6 (第7页)",
        |c| {
            !c.has_pending_background_work()
                && c.pending_page_texture
                    .as_ref()
                    .is_some_and(|t| t.doc_id == doc_id && t.page_idx == 6)
        },
    );
    assert!(ctrl.has_rendered_page_record(doc_id, 6));
    ctrl.pending_page_texture.take();
    ctrl.pending_page_textures.clear();

    // 2. Scroll away to Page 0, then simulate GPU eviction of Page 6.
    ctrl.handle_intent(UiIntent::SyncVisiblePages {
        active_page_idx: 0,
        visible_range: (0, 0),
        window_range: (0, 2),
        render_pages: vec![(0, 1.0)],
        render_plan: vec![PageRenderPlanItem {
            page_idx: 0,
            scale: 1.0,
            priority: ReaderRenderPriority::P0Visible,
            want_hires: true,
        }],
        hires_ready: true,
        sub_rects: Vec::new(),
    });
    poll_until(
        &mut ctrl,
        Duration::from_secs(5),
        "scroll to page 0 completes",
        |c| !c.has_pending_background_work(),
    );
    ctrl.pending_page_texture.take();
    ctrl.pending_page_textures.clear();

    ctrl.on_page_texture_evicted(doc_id, 6);
    assert!(!ctrl.has_rendered_page_record(doc_id, 6));

    // 3. Revisit Page 6 -> MUST re-submit & finish rendering Page 6 without deadlock!
    ctrl.handle_intent(UiIntent::SyncVisiblePages {
        active_page_idx: 6,
        visible_range: (6, 6),
        window_range: (5, 7),
        render_pages: vec![(6, 1.0)],
        render_plan: vec![PageRenderPlanItem {
            page_idx: 6,
            scale: 1.0,
            priority: ReaderRenderPriority::P0Visible,
            want_hires: true,
        }],
        hires_ready: true,
        sub_rects: Vec::new(),
    });
    assert!(
        ctrl.inflight_page_renders_len() > 0,
        "revisiting evicted page 6 must submit a new render task rather than deadlocking"
    );

    poll_until(
        &mut ctrl,
        Duration::from_secs(5),
        "revisit evicted page 6 finishes rendering",
        |c| {
            !c.has_pending_background_work()
                && c.inflight_page_renders_len() == 0
                && c.pending_page_texture.as_ref().is_some_and(|t| {
                    t.doc_id == doc_id && t.page_idx == 6 && t.pass == RenderPass::HiResPass2
                })
        },
    );
    assert!(ctrl.has_rendered_page_record(doc_id, 6));
}

#[test]
fn e2e_direction_aware_downward_prefetch_and_wake_callback() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    use gloss_doc::RenderPass;
    use gloss_ui::{build_direction_prefetch_plan, ReaderRenderPriority, ScrollDirection};

    let temp = TempDirGuard::new("direction-prefetch-wake");
    let data_dir = temp.path.join("workspace_data");
    let pdf_path = temp.path.join("ten_pages.pdf");
    let labels: Vec<String> = (1..=10).map(|i| format!("Prefetch Page {i}")).collect();
    let label_refs: Vec<&str> = labels.iter().map(String::as_str).collect();
    fs::write(&pdf_path, create_minimal_test_pdf(&label_refs)).unwrap();

    let mut ctrl = AppController::open_with_debounce(&data_dir, 25).unwrap();
    let wake_count = Arc::new(AtomicUsize::new(0));
    let wake_count_cb = Arc::clone(&wake_count);
    ctrl.set_wake_callback(Arc::new(move || {
        wake_count_cb.fetch_add(1, Ordering::AcqRel);
    }));

    ctrl.open_pdf_path(&pdf_path);
    poll_until(&mut ctrl, Duration::from_secs(5), "open 10-page PDF", |c| {
        c.state.snapshot().documents.len() == 1 && c.pending_page_texture.is_some()
    });
    let doc_id = ctrl.active_doc_id.unwrap();
    ctrl.pending_page_texture.take();
    ctrl.pending_page_textures.clear();
    wake_count.store(0, Ordering::Release);

    let scales = vec![1.0_f32; 10];
    let (win_min, win_max, plan) =
        build_direction_prefetch_plan(2, 2, 10, ScrollDirection::Down, &scales, true);
    assert_eq!((win_min, win_max), (1, 7));
    assert!(plan
        .iter()
        .any(|i| i.page_idx == 2 && i.priority == ReaderRenderPriority::P0Visible && i.want_hires));
    assert!(plan.iter().any(|i| i.page_idx == 3
        && i.priority == ReaderRenderPriority::P1NearPrefetch
        && i.want_hires));
    assert!(plan.iter().any(|i| i.page_idx == 4
        && i.priority == ReaderRenderPriority::P1NearPrefetch
        && i.want_hires));
    for p in [1, 5, 6, 7] {
        assert!(plan.iter().any(|i| i.page_idx == p
            && i.priority == ReaderRenderPriority::P2FarPrefetch
            && !i.want_hires));
    }

    let vp_gen_before = ctrl.docs.current_viewport_gen();
    let render_pages: Vec<(u32, f32)> = plan.iter().map(|i| (i.page_idx, i.scale)).collect();
    ctrl.handle_intent(UiIntent::SyncVisiblePages {
        active_page_idx: 2,
        visible_range: (2, 2),
        window_range: (win_min, win_max),
        render_pages,
        render_plan: plan,
        hires_ready: true,
        sub_rects: Vec::new(),
    });
    // SyncVisiblePages must NOT bump viewport_gen on scroll.
    assert_eq!(ctrl.docs.current_viewport_gen(), vp_gen_before);
    assert_eq!(ctrl.visible_page_range(), (2, 2));
    assert_eq!(ctrl.window_page_range(), (1, 7));

    poll_until(
        &mut ctrl,
        Duration::from_secs(10),
        "all 7 pages in downward [-1, +5] window render",
        |c| !c.has_pending_background_work() && c.pending_page_textures.len() == 7,
    );

    let by_page: HashMap<u32, _> = ctrl
        .pending_page_textures
        .iter()
        .filter(|t| t.doc_id == doc_id)
        .map(|t| (t.page_idx, t.clone()))
        .collect();

    for p in 1..=7u32 {
        assert!(
            by_page.contains_key(&p),
            "page {p} inside [-1, +5] window must render"
        );
    }
    for p in [2u32, 3, 4] {
        assert_eq!(
            by_page[&p].pass,
            RenderPass::HiResPass2,
            "page {p} (P0/P1) must render at HiResPass2"
        );
        assert_eq!(by_page[&p].zoom_thousandths, 1000);
    }
    for p in [1u32, 5, 6, 7] {
        assert_eq!(
            by_page[&p].pass,
            RenderPass::PrefetchPreview,
            "page {p} (P2) must render at PrefetchPreview"
        );
        assert_eq!(by_page[&p].zoom_thousandths, 500);
    }

    assert_eq!(ctrl.inflight_page_renders_len(), 0);
    assert!(ctrl.cached_page_rgba_len() <= 1);
    assert!(
        wake_count.load(Ordering::Acquire) > 0,
        "wake_callback must be invoked when background worker finishes page renders"
    );

    // Sending a non-hires SyncVisiblePages at the same scale must NOT downgrade already-HiRes pages
    // or bump viewport_gen.
    let (_, _, preview_plan) =
        build_direction_prefetch_plan(2, 2, 10, ScrollDirection::Down, &scales, false);
    let preview_pages: Vec<(u32, f32)> =
        preview_plan.iter().map(|i| (i.page_idx, i.scale)).collect();
    ctrl.pending_page_textures.clear();
    ctrl.handle_intent(UiIntent::SyncVisiblePages {
        active_page_idx: 2,
        visible_range: (2, 2),
        window_range: (win_min, win_max),
        render_pages: preview_pages,
        render_plan: preview_plan,
        hires_ready: false,
        sub_rects: Vec::new(),
    });
    assert_eq!(ctrl.docs.current_viewport_gen(), vp_gen_before);
    assert_eq!(ctrl.inflight_page_renders_len(), 0);
    assert!(ctrl.pending_page_textures.is_empty());
}
