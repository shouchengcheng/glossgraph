//! Integration tests verifying gloss-doc <-> gloss-core end-to-end flow and FFI isolation invariants.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gloss_core::{
    AnnotationColor, AnnotationStyle, Command, DocumentId, DomainEvent, NormRect, WorkspaceState,
};
use gloss_doc::{
    create_minimal_test_pdf, load_blob_rgba, CancellationToken, DocRequest, DocResponse,
    DocWorkerPool, PdfEngine, DEFAULT_TILE_CACHE_MAX_BYTES,
};

fn temp_test_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "gloss-doc-int-{tag}-{}-{}",
        std::process::id(),
        DocumentId::new()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn integration_doc_worker_drives_core_commands() {
    let dir = temp_test_dir("core-sync");
    let blob_dir = dir.join("blobs");
    let pdf_path = dir.join("notes.pdf");
    let pdf_bytes = create_minimal_test_pdf(&["First paragraph line\nSecond line", "Page two"]);
    fs::write(&pdf_path, &pdf_bytes).unwrap();

    let pool = DocWorkerPool::with_engine(
        &blob_dir,
        DEFAULT_TILE_CACHE_MAX_BYTES,
        PdfEngine::fallback_only(),
    );
    let mut state = WorkspaceState::new();

    pool.try_submit(DocRequest::OpenDocument {
        doc_id: None,
        path: pdf_path.clone(),
    })
    .unwrap();

    let doc_id = match pool.recv_timeout(Duration::from_secs(2)).unwrap() {
        DocResponse::DocumentOpened {
            doc_id,
            path,
            title,
            page_count,
            fingerprint,
            ..
        } => {
            let resolved_id = doc_id.expect("worker assigns DocumentId when None passed");
            let events = state
                .apply(Command::RegisterDocument {
                    doc_id: Some(resolved_id),
                    title,
                    file_path: path.display().to_string(),
                    page_count,
                    fingerprint,
                    now_ms: 100,
                })
                .unwrap();
            assert!(matches!(events[0], DomainEvent::DocumentRegistered(_)));
            resolved_id
        }
        other => panic!("unexpected response: {other:?}"),
    };

    pool.try_submit(DocRequest::RenderPage {
        doc_id,
        page_idx: 0,
        zoom: 1.5,
        cancel: CancellationToken::new(),
    })
    .unwrap();
    assert!(matches!(
        pool.recv_timeout(Duration::from_secs(2)).unwrap(),
        DocResponse::PageRendered {
            cache_hit: false,
            zoom_thousandths: 1500,
            ..
        }
    ));

    // Extract text -> CreateTextExcerpt in gloss-core
    pool.try_submit(DocRequest::ExtractText {
        doc_id,
        page_idx: 0,
        selection_rect: NormRect::new(0.05, 0.03, 0.7, 0.12).unwrap(),
        style: AnnotationStyle::Highlight {
            color: AnnotationColor::Blue,
        },
        mindmap: None,
        now_ms: 200,
    })
    .unwrap();

    let text_card_id = match pool.recv_timeout(Duration::from_secs(2)).unwrap() {
        DocResponse::TextExtracted {
            doc_id,
            page_idx,
            style,
            mindmap,
            now_ms,
            selection,
        } => {
            let events = state
                .apply(Command::CreateTextExcerpt {
                    doc_id,
                    page_idx,
                    char_start: selection.char_start,
                    char_end: selection.char_end,
                    quad_points: selection.quads,
                    style,
                    excerpt_text: selection.text,
                    note_markdown: "Key point".to_string(),
                    mindmap,
                    now_ms,
                })
                .unwrap();
            events
                .iter()
                .find_map(|ev| match ev {
                    DomainEvent::CardCreated(card) => Some(card.id),
                    _ => None,
                })
                .unwrap()
        }
        other => panic!("unexpected response: {other:?}"),
    };

    // Crop region -> CreateRegionExcerpt in gloss-core
    pool.try_submit(DocRequest::CropRegion {
        doc_id,
        page_idx: 1,
        norm_rect: NormRect::new(0.08, 0.04, 0.25, 0.08).unwrap(),
        caption: "Page 2 figure".to_string(),
        note_markdown: String::new(),
        mindmap: None,
        now_ms: 300,
    })
    .unwrap();

    match pool.recv_timeout(Duration::from_secs(2)).unwrap() {
        DocResponse::RegionCropped {
            doc_id,
            page_idx,
            norm_rect,
            blob_hash,
            caption,
            note_markdown,
            mindmap,
            now_ms,
        } => {
            let (w, h, _) = load_blob_rgba(&blob_dir, &blob_hash).unwrap();
            assert!(w > 0 && h > 0);
            let events = state
                .apply(Command::CreateRegionExcerpt {
                    doc_id,
                    page_idx,
                    norm_rect,
                    image_blob_hash: blob_hash,
                    caption,
                    note_markdown,
                    mindmap,
                    now_ms,
                })
                .unwrap();
            assert!(events
                .iter()
                .any(|ev| matches!(ev, DomainEvent::AnchorCreated(_))));
        }
        other => panic!("unexpected response: {other:?}"),
    }

    // Backtrack from card to source anchor
    let jump = state
        .apply(Command::NavigateToCardSource {
            card_id: text_card_id,
        })
        .unwrap();
    assert!(matches!(
        jump.as_slice(),
        [DomainEvent::JumpToAnchor { page_idx: 0, .. }]
    ));

    drop(pool);
    let _ = fs::remove_dir_all(&dir);
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect_rs_files(&path, out);
            } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                out.push(path);
            }
        }
    }
}

#[test]
fn zero_unsafe_outside_pdfium_ffi_and_every_unsafe_has_safety_comment() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut rs_files = Vec::new();
    collect_rs_files(&manifest_dir.join("src"), &mut rs_files);
    collect_rs_files(&manifest_dir.join("tests"), &mut rs_files);

    let forbidden_kw = concat!("un", "safe");
    let safety_tag = "// SAFETY:";

    let mut checked_ffi = false;
    for path in rs_files {
        let content = fs::read_to_string(&path).unwrap();
        let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if file_name == "pdfium_ffi.rs" {
            checked_ffi = true;
            let lines: Vec<&str> = content.lines().collect();
            for (idx, line) in lines.iter().enumerate() {
                let trimmed = line.trim_start();
                let is_unsafe_block = trimmed.starts_with(&format!("{forbidden_kw} {{"))
                    || trimmed.contains(&format!("= {forbidden_kw} {{"))
                    || trimmed.starts_with(&format!("{forbidden_kw} impl"));
                if is_unsafe_block {
                    let window_start = idx.saturating_sub(5);
                    let has_safety = lines[window_start..idx]
                        .iter()
                        .any(|prev| prev.trim_start().starts_with(safety_tag));
                    assert!(
                        has_safety,
                        "missing `{safety_tag}` comment above line {} in {}: {}",
                        idx + 1,
                        path.display(),
                        line
                    );
                }
            }
        } else {
            for (idx, line) in content.lines().enumerate() {
                let has_kw = line
                    .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                    .any(|tok| tok == forbidden_kw);
                assert!(
                    !has_kw,
                    "forbidden `{forbidden_kw}` token found outside pdfium_ffi.rs at {}:{}",
                    path.display(),
                    idx + 1
                );
            }
        }
    }

    assert!(checked_ffi, "pdfium_ffi.rs must exist and be audited");
}
