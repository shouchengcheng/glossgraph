//! Integration tests verifying gloss-doc <-> gloss-core end-to-end flow and pure-Rust safety invariants.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gloss_core::{
    AnnotationColor, AnnotationStyle, Command, DocumentId, DomainEvent, NormRect, WorkspaceState,
};
use gloss_doc::{
    create_minimal_test_pdf, load_blob_rgba, BackendKind, CancellationToken, DocError, DocRequest,
    DocResponse, DocWorkerPool, PdfEngine,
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
    let pdf_bytes = create_minimal_test_pdf(&[
        "GlossGraph Page One Anchor\nSecond line",
        "GlossGraph Page Two Target",
    ]);
    fs::write(&pdf_path, &pdf_bytes).unwrap();

    let pool = DocWorkerPool::new(&blob_dir);
    assert_eq!(pool.backend_kind(), BackendKind::Hayro);
    assert_eq!(pool.backend_status(), "纯 Rust Hayro 引擎");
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
            page_metrics,
            fingerprint,
            backend,
        } => {
            assert_eq!(backend, BackendKind::Hayro);
            assert_eq!(page_count, 2);
            assert_eq!(page_metrics.len(), 2);
            for m in &page_metrics {
                assert!((m.width_pt - 612.0).abs() < 1e-3);
                assert!((m.height_pt - 792.0).abs() < 1e-3);
            }
            let resolved_id = doc_id.expect("worker assigns DocumentId when None passed");
            let events = state
                .apply(Command::RegisterDocument {
                    doc_id: Some(resolved_id),
                    title,
                    file_path: path.display().to_string(),
                    relative_path: None,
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
    match pool.recv_timeout(Duration::from_secs(2)).unwrap() {
        DocResponse::PageRendered {
            cache_hit,
            zoom_thousandths,
            width,
            height,
            rgba,
            ..
        } => {
            assert!(!cache_hit);
            assert_eq!(zoom_thousandths, 1500);
            assert_eq!(width, 918);
            assert_eq!(height, 1188);
            assert_eq!(rgba.len(), (width * height * 4) as usize);
            let has_white = rgba
                .as_chunks::<4>()
                .0
                .iter()
                .any(|px| px[0] == 255 && px[1] == 255 && px[2] == 255 && px[3] == 255);
            let has_dark = rgba
                .as_chunks::<4>()
                .0
                .iter()
                .any(|px| px[0] < 128 && px[1] < 128 && px[2] < 128 && px[3] == 255);
            assert!(has_white, "hayro render must include white background");
            assert!(has_dark, "hayro render must include dark text glyphs");
        }
        other => panic!("unexpected response: {other:?}"),
    }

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
            assert!(
                selection.text.contains("GlossGraph Page One Anchor"),
                "unexpected extracted text: {:?}",
                selection.text
            );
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

#[test]
fn zero_page_and_corrupt_pdfs_rejected_by_engine_and_worker() {
    let dir = temp_test_dir("invalid-pdfs");
    let blob_dir = dir.join("blobs");

    // Valid %PDF-1.4 header + /Type /Pages /Count 0 /Kids []
    let zero_page_path = dir.join("zero_pages.pdf");
    fs::write(&zero_page_path, create_minimal_test_pdf(&[])).unwrap();

    // Corrupt/truncated PDF
    let corrupt_path = dir.join("corrupt.pdf");
    fs::write(
        &corrupt_path,
        b"%PDF-1.4\n1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\ntruncated %%EOF\n",
    )
    .unwrap();

    let engine = PdfEngine::new();
    assert!(matches!(
        engine.open_file(&zero_page_path),
        Err(DocError::InvalidPdf(_))
    ));
    assert!(matches!(
        engine.open_file(&corrupt_path),
        Err(DocError::InvalidPdf(_))
    ));

    let pool = DocWorkerPool::new(&blob_dir);

    pool.try_submit(DocRequest::OpenDocument {
        doc_id: None,
        path: zero_page_path,
    })
    .unwrap();
    let resp_zero = pool.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(
        matches!(resp_zero, DocResponse::RequestFailed { .. }),
        "0-page PDF must emit RequestFailed, got: {resp_zero:?}"
    );

    pool.try_submit(DocRequest::OpenDocument {
        doc_id: None,
        path: corrupt_path,
    })
    .unwrap();
    let resp_corrupt = pool.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(
        matches!(resp_corrupt, DocResponse::RequestFailed { .. }),
        "corrupt PDF must emit RequestFailed, got: {resp_corrupt:?}"
    );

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
fn zero_unsafe_anywhere_in_gloss_doc_and_forbid_attribute_present() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    assert!(
        !manifest_dir.join("src/pdfium_ffi.rs").exists(),
        "pdfium_ffi.rs must be completely deleted"
    );

    let lib_rs = fs::read_to_string(manifest_dir.join("src/lib.rs")).unwrap();
    let first_line = lib_rs.lines().next().unwrap_or("");
    let expected_attr = concat!("#![forbid(un", "safe_code)]");
    assert_eq!(
        first_line, expected_attr,
        "crates/gloss-doc/src/lib.rs line 1 must be `{expected_attr}`"
    );

    let mut rs_files = Vec::new();
    collect_rs_files(&manifest_dir.join("src"), &mut rs_files);
    collect_rs_files(&manifest_dir.join("tests"), &mut rs_files);
    assert!(!rs_files.is_empty());

    let forbidden_kw = concat!("un", "safe");
    for path in rs_files {
        let content = fs::read_to_string(&path).unwrap();
        for (idx, line) in content.lines().enumerate() {
            let has_kw = line
                .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .any(|tok| tok == forbidden_kw);
            assert!(
                !has_kw,
                "forbidden `{forbidden_kw}` token found at {}:{}",
                path.display(),
                idx + 1
            );
        }
    }
}
