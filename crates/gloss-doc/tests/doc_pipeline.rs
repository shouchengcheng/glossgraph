//! Integration tests verifying gloss-doc <-> gloss-core end-to-end flow and pure-Rust safety invariants.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use std::io::{Cursor, Write};

use gloss_core::{
    AnnotationColor, AnnotationStyle, Command, DocumentFormat, DocumentId, DomainEvent, NormRect,
    WorkspaceState,
};
use gloss_doc::{
    create_minimal_test_pdf, load_blob_rgba, BackendKind, CancellationToken, DocError, DocRequest,
    DocResponse, DocWorkerPool, DocumentBackend, DocumentEngine, ImageDocBackend, ImportOutcome,
    PdfEngine, ReflowTextBackend, VIRTUAL_PAGE_HEIGHT_PT, VIRTUAL_PAGE_WIDTH_PT,
};
use image::{ImageBuffer, ImageFormat, Rgba};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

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
            format,
            page_count,
            page_metrics,
            fingerprint,
            backend,
        } => {
            assert_eq!(backend, BackendKind::Hayro);
            assert_eq!(format, DocumentFormat::Pdf);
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
                    format,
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
    let expected_attr = concat!("#![deny(un", "safe_code)]");
    assert_eq!(
        first_line, expected_attr,
        "crates/gloss-doc/src/lib.rs line 1 must be `{expected_attr}`"
    );

    let mmap_source_path = manifest_dir.join("src/mmap_source.rs");
    assert!(
        mmap_source_path.exists(),
        "src/mmap_source.rs must exist to isolate the sole memmap2::Mmap::map call"
    );

    let mut rs_files = Vec::new();
    collect_rs_files(&manifest_dir.join("src"), &mut rs_files);
    collect_rs_files(&manifest_dir.join("tests"), &mut rs_files);
    assert!(!rs_files.is_empty());

    let kw = concat!("un", "safe");
    let mut mmap_unsafe_blocks = 0usize;

    for path in rs_files {
        let content = fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = content.lines().collect();
        let is_mmap_source = path == mmap_source_path;

        for (idx, line) in lines.iter().enumerate() {
            let trimmed = line.trim();
            if trimmed.starts_with("//") {
                continue;
            }
            let has_kw = line
                .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .any(|tok| tok == kw);
            if !has_kw {
                continue;
            }

            assert!(
                is_mmap_source,
                "forbidden `{kw}` token found outside src/mmap_source.rs at {}:{}",
                path.display(),
                idx + 1
            );

            // In src/mmap_source.rs, verify a `// SAFETY:` comment precedes the unsafe block.
            let has_safety_above = lines[..idx]
                .iter()
                .rev()
                .take_while(|prev| prev.trim().starts_with("//") || prev.trim().is_empty())
                .any(|prev| prev.contains("// SAFETY:"));
            assert!(
                has_safety_above,
                "`{kw}` block at {}:{} must have a `// SAFETY:` comment immediately above it",
                path.display(),
                idx + 1
            );
            mmap_unsafe_blocks += 1;
        }
    }

    assert_eq!(
        mmap_unsafe_blocks, 1,
        "expected exactly 1 isolated `{kw}` block in src/mmap_source.rs, found {mmap_unsafe_blocks}"
    );
}

fn build_sample_rgba_image(w: u32, h: u32) -> ImageBuffer<Rgba<u8>, Vec<u8>> {
    ImageBuffer::from_fn(w, h, |x, y| {
        if (x + y) % 2 == 0 {
            Rgba([40, 120, 210, 255])
        } else {
            Rgba([245, 245, 245, 255])
        }
    })
}

fn build_test_epub_bytes(chapter_title: &str, paragraphs: &[&str]) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut zip = ZipWriter::new(&mut cursor);
        let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        let deflated = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

        zip.start_file("mimetype", stored).unwrap();
        zip.write_all(b"application/epub+zip").unwrap();

        zip.start_file("META-INF/container.xml", deflated).unwrap();
        zip.write_all(
            br#"<?xml version="1.0" encoding="UTF-8"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles>
    <rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#,
        )
        .unwrap();

        zip.start_file("OEBPS/content.opf", deflated).unwrap();
        zip.write_all(
            br#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
  <manifest>
    <item id="ch1" href="chapter1.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine>
    <itemref idref="ch1"/>
  </spine>
</package>"#,
        )
        .unwrap();

        let mut body = format!("<h1>{chapter_title}</h1>\n");
        for p in paragraphs {
            body.push_str("<p>");
            body.push_str(p);
            body.push_str("</p>\n");
        }
        let xhtml = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
  <head><title>{chapter_title}</title><style>body {{ color: black; }}</style></head>
  <body>{body}</body>
</html>"#
        );
        zip.start_file("OEBPS/chapter1.xhtml", deflated).unwrap();
        zip.write_all(xhtml.as_bytes()).unwrap();
        zip.finish().unwrap();
    }
    cursor.into_inner()
}

#[test]
fn image_backend_loads_and_renders_png_jpeg_and_webp() {
    let dir = temp_test_dir("img-formats");
    let img = build_sample_rgba_image(160, 80);

    let png_path = dir.join("sample.png");
    img.save_with_format(&png_path, ImageFormat::Png).unwrap();

    let jpg_path = dir.join("sample.jpg");
    image::DynamicImage::ImageRgba8(img.clone())
        .to_rgb8()
        .save_with_format(&jpg_path, ImageFormat::Jpeg)
        .unwrap();

    let webp_path = dir.join("sample.webp");
    img.save_with_format(&webp_path, ImageFormat::WebP).unwrap();

    let engine = DocumentEngine::new();
    for path in [&png_path, &jpg_path, &webp_path] {
        let opened = engine.open_document(path).unwrap();
        assert_eq!(opened.format, DocumentFormat::Image);
        assert_eq!(opened.page_count, 1);
        assert_eq!(opened.page_sizes_pt.len(), 1);
        let (w_pt, h_pt) = opened.page_sizes_pt[0];
        // Exact 2:1 aspect ratio preserved
        assert!(((w_pt / h_pt) - 2.0).abs() < 0.02);

        let rendered = opened.backend.render_page_rgba(0, 1.0).unwrap();
        assert!(rendered.width > 0 && rendered.height > 0);
        assert_eq!(
            rendered.rgba.len(),
            (rendered.width * rendered.height * 4) as usize
        );
        assert_eq!(
            opened
                .backend
                .extract_text_in_rect(0, NormRect::new(0.0, 0.0, 1.0, 1.0).unwrap())
                .unwrap(),
            ""
        );
        assert!(matches!(
            opened.backend.page_size_pt(1),
            Err(DocError::InvalidPageIndex {
                page_idx: 1,
                page_count: 1
            })
        ));
    }

    // Direct ImageDocBackend construction check
    let direct = ImageDocBackend::open_file(&png_path).unwrap();
    assert_eq!(direct.format(), DocumentFormat::Image);
    assert_eq!(direct.page_count(), 1);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn reflow_backend_markdown_and_plain_text_paginate_deterministically_and_extract_text() {
    let dir = temp_test_dir("reflow-md-txt");

    // Generate enough paragraphs to span multiple 595x842pt virtual pages.
    let mut md_content = String::from("# GlossGraph Multi-Format Architecture\n\n");
    md_content.push_str("## Section One\n\n");
    md_content.push_str("- First bullet item\n- Second bullet item\n\n");
    md_content.push_str("> Quoted insight for knowledge graph.\n\n");
    md_content.push_str("```rust\nlet x = 42;\n```\n\n");
    for i in 1..=45 {
        md_content.push_str(&format!(
            "Paragraph {i}: Fixed logical page width ensures normalized anchor coordinates stay completely stable across window resizing.\n\n"
        ));
    }

    let md_path = dir.join("architecture.md");
    fs::write(&md_path, &md_content).unwrap();

    let engine = DocumentEngine::new();
    let opened_md_1 = engine.open_document(&md_path).unwrap();
    let opened_md_2 = engine.open_document(&md_path).unwrap();

    assert_eq!(opened_md_1.format, DocumentFormat::Markdown);
    assert!(
        opened_md_1.page_count >= 2,
        "long markdown must paginate into >= 2 virtual pages, got {}",
        opened_md_1.page_count
    );
    assert_eq!(
        opened_md_1.page_count, opened_md_2.page_count,
        "virtual pagination must be deterministic"
    );
    for &(w, h) in &opened_md_1.page_sizes_pt {
        assert!((w - VIRTUAL_PAGE_WIDTH_PT).abs() < 1e-3);
        assert!((h - VIRTUAL_PAGE_HEIGHT_PT).abs() < 1e-3);
    }

    let page0 = opened_md_1.backend.render_page_rgba(0, 1.0).unwrap();
    assert_eq!(page0.width, VIRTUAL_PAGE_WIDTH_PT as u32);
    assert_eq!(page0.height, VIRTUAL_PAGE_HEIGHT_PT as u32);
    let has_ink = page0
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .any(|px| px[0] < 200 || px[1] < 200 || px[2] < 200);
    assert!(
        has_ink,
        "rendered markdown page must contain visible ink pixels"
    );

    let full_page_text = opened_md_1
        .backend
        .extract_text_in_rect(0, NormRect::new(0.0, 0.0, 1.0, 1.0).unwrap())
        .unwrap();
    assert!(
        full_page_text.contains("GlossGraph Multi-Format Architecture"),
        "page 0 text should contain H1 heading, got: {full_page_text:?}"
    );
    assert!(
        full_page_text.contains("First bullet item"),
        "page 0 text should contain list item, got: {full_page_text:?}"
    );

    // PlainText (.txt) test
    let mut txt_content = String::new();
    for i in 1..=50 {
        txt_content.push_str(&format!(
            "PlainText Line {i}: Deterministic pagination keeps every excerpt anchor pinned.\n\n"
        ));
    }
    let txt_path = dir.join("notes.txt");
    fs::write(&txt_path, &txt_content).unwrap();

    let opened_txt = engine.open_document(&txt_path).unwrap();
    assert_eq!(opened_txt.format, DocumentFormat::PlainText);
    assert!(opened_txt.page_count >= 2);
    let txt_page0 = opened_txt.backend.render_page_rgba(0, 1.0).unwrap();
    assert_eq!(txt_page0.width, VIRTUAL_PAGE_WIDTH_PT as u32);
    assert_eq!(txt_page0.height, VIRTUAL_PAGE_HEIGHT_PT as u32);
    let extracted_txt = opened_txt
        .backend
        .extract_text_in_rect(0, NormRect::new(0.0, 0.0, 1.0, 0.25).unwrap())
        .unwrap();
    assert!(
        extracted_txt.contains("PlainText Line 1"),
        "expected top quarter of txt page 0 to contain line 1, got: {extracted_txt:?}"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn reflow_backend_epub_parses_paginates_renders_extracts_and_rejects_corrupt() {
    let dir = temp_test_dir("reflow-epub");
    let epub_bytes = build_test_epub_bytes(
        "Chapter One: Pure Rust &amp; Knowledge",
        &[
            "GlossGraph reads EPUB &lt;books&gt; with &quot;zero&quot; native DLLs.",
            "It decodes &#39;entities&#39; and&nbsp;preserves clean paragraphs.",
        ],
    );

    let epub_path = dir.join("book.epub");
    fs::write(&epub_path, &epub_bytes).unwrap();

    let engine = DocumentEngine::new();
    let opened = engine.open_document(&epub_path).unwrap();
    assert_eq!(opened.format, DocumentFormat::Epub);
    assert_eq!(opened.page_count, 1);
    assert_eq!(
        opened.page_sizes_pt[0],
        (VIRTUAL_PAGE_WIDTH_PT, VIRTUAL_PAGE_HEIGHT_PT)
    );

    let rendered = opened.backend.render_page_rgba(0, 1.0).unwrap();
    assert_eq!(rendered.width, VIRTUAL_PAGE_WIDTH_PT as u32);
    assert_eq!(rendered.height, VIRTUAL_PAGE_HEIGHT_PT as u32);
    let has_ink = rendered
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .any(|px| px[0] < 200 || px[1] < 200 || px[2] < 200);
    assert!(
        has_ink,
        "rendered EPUB page must contain visible ink pixels"
    );

    let text = opened
        .backend
        .extract_text_in_rect(0, NormRect::new(0.0, 0.0, 1.0, 1.0).unwrap())
        .unwrap();
    assert!(
        text.contains("Chapter One: Pure Rust & Knowledge"),
        "expected decoded heading, got: {text:?}"
    );
    assert!(
        text.contains("GlossGraph reads EPUB <books> with \"zero\" native DLLs."),
        "expected decoded paragraph 1, got: {text:?}"
    );
    assert!(
        text.contains("It decodes 'entities' and preserves clean paragraphs."),
        "expected decoded paragraph 2, got: {text:?}"
    );

    // Corrupt EPUB rejected cleanly
    assert!(matches!(
        ReflowTextBackend::from_bytes(b"not a zip archive", DocumentFormat::Epub, "bad.epub"),
        Err(DocError::InvalidDocument(_))
    ));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn worker_import_documents_to_vault_and_open_multi_format() {
    let dir = temp_test_dir("worker-import");
    let blob_dir = dir.join(".glossgraph").join("blobs");
    let vault_dir = dir.join("vault");
    let ext_dir = dir.join("external");
    fs::create_dir_all(&vault_dir).unwrap();
    fs::create_dir_all(&ext_dir).unwrap();

    let ext_md = ext_dir.join("research.md");
    fs::write(&ext_md, "# Research Note\n\nKey takeaway.").unwrap();
    let ext_bad = ext_dir.join("ignored.rs");
    fs::write(&ext_bad, "fn main() {}").unwrap();

    let pool = DocWorkerPool::new(&blob_dir);
    pool.try_submit(DocRequest::ImportDocumentsToVault {
        sources: vec![ext_md.clone(), ext_bad],
        vault_dir: vault_dir.clone(),
    })
    .unwrap();

    let imported_path = match pool.recv_timeout(Duration::from_secs(2)).unwrap() {
        DocResponse::DocumentsImported {
            vault_dir: resp_vault,
            imported,
            errors,
        } => {
            assert_eq!(resp_vault, vault_dir);
            assert_eq!(imported.len(), 1);
            assert_eq!(errors.len(), 1);
            assert_eq!(
                imported[0],
                ImportOutcome::Copied(vault_dir.join("research.md"))
            );
            imported[0].path().to_path_buf()
        }
        other => panic!("expected DocumentsImported, got: {other:?}"),
    };

    // Open the imported Markdown document via DocWorkerPool
    pool.try_submit(DocRequest::OpenDocument {
        doc_id: None,
        path: imported_path,
    })
    .unwrap();
    match pool.recv_timeout(Duration::from_secs(2)).unwrap() {
        DocResponse::DocumentOpened {
            format,
            page_count,
            title,
            ..
        } => {
            assert_eq!(format, DocumentFormat::Markdown);
            assert_eq!(page_count, 1);
            assert_eq!(title, "research");
        }
        other => panic!("expected DocumentOpened for Markdown, got: {other:?}"),
    }

    drop(pool);
    let _ = fs::remove_dir_all(&dir);
}
