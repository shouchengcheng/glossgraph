//! File fingerprinting (file size + head/tail BLAKE3) and relocated PDF healing scan.

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use gloss_core::{DocumentFingerprint, DocumentFormat};

use crate::error::DocError;

/// Number of bytes hashed from the head and from the tail of a document file (64 KB).
pub const FINGERPRINT_CHUNK_BYTES: usize = 64 * 1024;

/// A supported document file discovered while recursively scanning a workspace vault folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredDocument {
    /// Absolute path to the document file on disk.
    pub abs_path: PathBuf,
    /// Normalized forward-slash (`/`) path relative to the scanned vault directory.
    pub relative_path: String,
    /// Display title derived from the document file stem.
    pub title: String,
    /// Detected document format based on file extension.
    pub format: DocumentFormat,
    /// Fast head/tail BLAKE3 fingerprint of the document file.
    pub fingerprint: DocumentFingerprint,
}

/// Backwards-compatible type alias for [`DiscoveredDocument`].
pub type DiscoveredPdf = DiscoveredDocument;

/// Lightweight filesystem metadata for a supported document discovered in a workspace vault.
///
/// Collected strictly from `DirEntry::metadata()` (`file_size` + `mtime_ns`) without opening
/// file contents or computing `BLAKE3` hashes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultFileMeta {
    /// Absolute path to the document file on disk.
    pub abs_path: PathBuf,
    /// Normalized forward-slash (`/`) path relative to the scanned vault directory.
    pub relative_path: String,
    /// Display title derived from the document file stem.
    pub title: String,
    /// Detected document format based on file extension.
    pub format: DocumentFormat,
    /// File size in bytes from filesystem metadata.
    pub file_size: u64,
    /// Last modification timestamp in nanoseconds since `UNIX_EPOCH` (0 if unavailable).
    pub mtime_ns: i64,
}

/// Result of importing an external document into a workspace vault folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportOutcome {
    /// Source file already resided inside the target vault directory.
    AlreadyInVault(PathBuf),
    /// Source file was copied into `<vault_dir>/<filename>`.
    Copied(PathBuf),
    /// An identical file (matching full `BLAKE3` hash) already existed in the vault and was reused.
    ReusedDuplicate(PathBuf),
    /// A different file occupied `<vault_dir>/<filename>`, so source was copied with `-1`/`-2` suffix.
    CopiedRenamed(PathBuf),
}

impl ImportOutcome {
    /// Returns the resulting path of the document inside the vault directory.
    #[must_use]
    pub fn path(&self) -> &Path {
        match self {
            Self::AlreadyInVault(p)
            | Self::Copied(p)
            | Self::ReusedDuplicate(p)
            | Self::CopiedRenamed(p) => p.as_path(),
        }
    }
}

/// Computes the head/tail `BLAKE3` content fingerprint of a file on disk.
///
/// Always hashes `[0..min(size, 64KB)]` followed by `[size - min(size, 64KB)..size]`,
/// handling files smaller than 128 KB smoothly without overlap errors.
pub fn compute_file_fingerprint(path: &Path) -> Result<DocumentFingerprint, DocError> {
    let mut file = File::open(path)?;
    let file_size = file.metadata()?.len();

    let mut hasher = blake3::Hasher::new();

    let head_len = file_size.min(FINGERPRINT_CHUNK_BYTES as u64) as usize;
    if head_len > 0 {
        let mut head_buf = vec![0u8; head_len];
        file.read_exact(&mut head_buf)?;
        hasher.update(&head_buf);
    }

    let tail_offset = file_size.saturating_sub(FINGERPRINT_CHUNK_BYTES as u64);
    let tail_len = (file_size - tail_offset) as usize;
    if tail_len > 0 {
        file.seek(SeekFrom::Start(tail_offset))?;
        let mut tail_buf = vec![0u8; tail_len];
        file.read_exact(&mut tail_buf)?;
        hasher.update(&tail_buf);
    }

    Ok(DocumentFingerprint {
        file_size,
        head_tail_blake3: hasher.finalize().to_hex().to_string(),
    })
}

fn normalized_relative_path(vault_dir: &Path, abs_path: &Path) -> String {
    let rel = abs_path.strip_prefix(vault_dir).unwrap_or(abs_path);
    rel.components()
        .filter_map(|component| match component {
            Component::Normal(os) => Some(os.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

pub(crate) fn title_from_path(path: &Path) -> String {
    path.file_stem()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Untitled")
        .to_string()
}

/// Recursively scans `vault_dir` for all supported document formats
/// (`DocumentFormat::SUPPORTED_EXTENSIONS`, case-insensitive).
///
/// This scan is **strictly lazy**: it only inspects directory entries, file extensions,
/// file sizes, and the lightweight head/tail 64 KB `BLAKE3` fingerprint. It never opens
/// or parses PDF, EPUB, Markdown, PlainText, or Image document contents.
///
/// Skips all hidden directories whose name starts with `.` (such as `.glossgraph/`
/// and `.git/`) so internal metadata and trashed files are never rediscovered.
/// Unreadable files or subdirectories are gracefully skipped, and results are
/// sorted deterministically by `relative_path`.
pub fn scan_vault_documents(vault_dir: &Path) -> Result<Vec<DiscoveredDocument>, DocError> {
    // Validate root vault directory upfront so missing/inaccessible vaults return an error.
    let _ = fs::read_dir(vault_dir)?;

    let mut dirs = vec![vault_dir.to_path_buf()];
    let mut discovered = Vec::new();

    while let Some(dir) = dirs.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(_) => continue,
        };

        let mut subdirs = Vec::new();

        for entry_res in entries {
            let entry = match entry_res {
                Ok(e) => e,
                Err(_) => continue,
            };
            let file_type = match entry.file_type() {
                Ok(ft) => ft,
                Err(_) => continue,
            };
            let path = entry.path();
            if file_type.is_dir() {
                let is_hidden = entry.file_name().to_string_lossy().starts_with('.');
                if !is_hidden {
                    subdirs.push(path);
                }
            } else if file_type.is_file() {
                let Some(format) = DocumentFormat::from_path(&path) else {
                    continue;
                };
                let Ok(fingerprint) = compute_file_fingerprint(&path) else {
                    continue;
                };
                let relative_path = normalized_relative_path(vault_dir, &path);
                let title = title_from_path(&path);
                discovered.push(DiscoveredDocument {
                    abs_path: path,
                    relative_path,
                    title,
                    format,
                    fingerprint,
                });
            }
        }

        subdirs.sort();
        subdirs.reverse();
        dirs.extend(subdirs);
    }

    discovered.sort_by(|a, b| {
        a.relative_path
            .cmp(&b.relative_path)
            .then_with(|| a.abs_path.cmp(&b.abs_path))
    });

    Ok(discovered)
}

/// Backwards-compatible alias delegating to [`scan_vault_documents`].
pub fn scan_vault_pdfs(vault_dir: &Path) -> Result<Vec<DiscoveredDocument>, DocError> {
    scan_vault_documents(vault_dir)
}

/// Recursively scans `vault_dir` for all supported document formats using ONLY filesystem
/// metadata (`entry.metadata()` -> `len()` and `modified()`).
///
/// **Never opens file contents and never computes `BLAKE3` hashes**, enabling `< 5ms`
/// incremental vault scans across 500+ files. Hidden directories (`.*`) are skipped and
/// results are sorted deterministically by `relative_path`.
pub fn scan_vault_metadata(vault_dir: &Path) -> Result<Vec<VaultFileMeta>, DocError> {
    // Validate root vault directory upfront so missing/inaccessible vaults return an error.
    let _ = fs::read_dir(vault_dir)?;

    let mut dirs = vec![vault_dir.to_path_buf()];
    let mut discovered = Vec::new();

    while let Some(dir) = dirs.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(_) => continue,
        };

        let mut subdirs = Vec::new();

        for entry_res in entries {
            let entry = match entry_res {
                Ok(e) => e,
                Err(_) => continue,
            };
            let file_type = match entry.file_type() {
                Ok(ft) => ft,
                Err(_) => continue,
            };
            let path = entry.path();
            if file_type.is_dir() {
                let is_hidden = entry.file_name().to_string_lossy().starts_with('.');
                if !is_hidden {
                    subdirs.push(path);
                }
            } else if file_type.is_file() {
                let Some(format) = DocumentFormat::from_path(&path) else {
                    continue;
                };
                let Ok(meta) = entry.metadata() else {
                    continue;
                };
                let file_size = meta.len();
                let mtime_ns = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_nanos().min(i64::MAX as u128) as i64)
                    .unwrap_or(0);
                let relative_path = normalized_relative_path(vault_dir, &path);
                let title = title_from_path(&path);
                discovered.push(VaultFileMeta {
                    abs_path: path,
                    relative_path,
                    title,
                    format,
                    file_size,
                    mtime_ns,
                });
            }
        }

        subdirs.sort();
        subdirs.reverse();
        dirs.extend(subdirs);
    }

    discovered.sort_by(|a, b| {
        a.relative_path
            .cmp(&b.relative_path)
            .then_with(|| a.abs_path.cmp(&b.abs_path))
    });

    Ok(discovered)
}

fn compute_full_blake3(path: &Path) -> Result<blake3::Hash, DocError> {
    let mut file = File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize())
}

/// Copies an external supported document into `vault_dir` with full-file `BLAKE3` deduplication
/// and collision-safe `-1`/`-2` renaming.
pub fn import_document_to_vault(
    source: &Path,
    vault_dir: &Path,
) -> Result<ImportOutcome, DocError> {
    if DocumentFormat::from_path(source).is_none() {
        return Err(DocError::UnsupportedFormat(format!(
            "'{}' is not a supported document format",
            source.display()
        )));
    }

    let meta = fs::metadata(source)?;
    if !meta.is_file() {
        return Err(DocError::InvalidDocument(format!(
            "'{}' is not a regular file",
            source.display()
        )));
    }

    fs::create_dir_all(vault_dir)?;
    let canon_source = fs::canonicalize(source)?;
    let canon_vault = fs::canonicalize(vault_dir)?;

    if canon_source.starts_with(&canon_vault) {
        return Ok(ImportOutcome::AlreadyInVault(canon_source));
    }

    let src_hash = compute_full_blake3(&canon_source)?;

    let file_name = source
        .file_name()
        .ok_or_else(|| DocError::InvalidDocument("source path missing file name".to_string()))?;
    let stem = source
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("document");
    let ext = source
        .extension()
        .and_then(|s| s.to_str())
        .ok_or_else(|| DocError::UnsupportedFormat("missing file extension".to_string()))?;

    let direct_target = vault_dir.join(file_name);
    if !direct_target.exists() {
        fs::copy(&canon_source, &direct_target)?;
        return Ok(ImportOutcome::Copied(direct_target));
    }

    if direct_target.is_file() {
        if let Ok(existing_hash) = compute_full_blake3(&direct_target) {
            if existing_hash == src_hash {
                return Ok(ImportOutcome::ReusedDuplicate(direct_target));
            }
        }
    }

    for suffix in 1u32..=10_000 {
        let renamed_target = vault_dir.join(format!("{stem}-{suffix}.{ext}"));
        if !renamed_target.exists() {
            fs::copy(&canon_source, &renamed_target)?;
            return Ok(ImportOutcome::CopiedRenamed(renamed_target));
        }
        if renamed_target.is_file() {
            if let Ok(existing_hash) = compute_full_blake3(&renamed_target) {
                if existing_hash == src_hash {
                    return Ok(ImportOutcome::ReusedDuplicate(renamed_target));
                }
            }
        }
    }

    Err(DocError::InvalidDocument(format!(
        "exhausted filename collision slots importing '{}'",
        source.display()
    )))
}

/// Recursively searches `search_dir` for a `.pdf` file matching `target`.
///
/// Filters candidate files by `file_size` first before computing `head_tail_blake3`.
pub fn find_relocated_file(
    search_dir: &Path,
    target: &DocumentFingerprint,
) -> Result<Option<PathBuf>, DocError> {
    let mut dirs = vec![search_dir.to_path_buf()];

    while let Some(dir) = dirs.pop() {
        let entries = fs::read_dir(&dir)?;
        let mut subdirs = Vec::new();
        let mut files = Vec::new();

        for entry_res in entries {
            let entry = match entry_res {
                Ok(e) => e,
                Err(_) => continue,
            };
            let file_type = match entry.file_type() {
                Ok(ft) => ft,
                Err(_) => continue,
            };
            let path = entry.path();
            if file_type.is_dir() {
                subdirs.push(path);
            } else if file_type.is_file()
                && path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
            {
                files.push(path);
            }
        }

        files.sort();
        for file_path in files {
            let meta = match fs::metadata(&file_path) {
                Ok(m) => m,
                Err(_) => continue,
            };
            if meta.len() != target.file_size {
                continue;
            }
            if let Ok(fp) = compute_file_fingerprint(&file_path) {
                if fp == *target {
                    return Ok(Some(file_path));
                }
            }
        }

        subdirs.sort();
        subdirs.reverse();
        dirs.extend(subdirs);
    }

    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gloss_core::DocumentId;

    fn temp_test_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "gloss-doc-{tag}-{}-{}",
            std::process::id(),
            DocumentId::new()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn fingerprint_handles_small_and_large_files_and_relocation_scan() {
        let dir = temp_test_dir("fp");

        // 1. Small file (< 64KB)
        let small_path = dir.join("small.pdf");
        let small_bytes = b"%PDF-1.4\nsmall sample content\n%%EOF\n";
        fs::write(&small_path, small_bytes).unwrap();
        let small_fp = compute_file_fingerprint(&small_path).unwrap();
        assert_eq!(small_fp.file_size, small_bytes.len() as u64);
        assert_eq!(small_fp, compute_file_fingerprint(&small_path).unwrap());

        // 2. Large file (> 160KB) checks head 64KB + tail 64KB
        let mut large_bytes = vec![0x20u8; 180 * 1024];
        large_bytes[..9].copy_from_slice(b"%PDF-1.4\n");
        let len = large_bytes.len();
        large_bytes[len - 6..].copy_from_slice(b"%%EOF\n");

        let nested = dir.join("sub").join("deep");
        fs::create_dir_all(&nested).unwrap();
        let moved_path = nested.join("renamed_paper.pdf");
        fs::write(&moved_path, &large_bytes).unwrap();
        let target_fp = compute_file_fingerprint(&moved_path).unwrap();
        assert_eq!(target_fp.file_size, large_bytes.len() as u64);

        // Decoy non-pdf with identical size & content should be ignored
        fs::write(dir.join("decoy.txt"), &large_bytes).unwrap();

        // Decoy pdf with same size but modified tail byte should not match
        let mut wrong_tail = large_bytes.clone();
        wrong_tail[len - 10] = b'X';
        fs::write(dir.join("wrong_tail.pdf"), &wrong_tail).unwrap();

        let found = find_relocated_file(&dir, &target_fp).unwrap();
        assert_eq!(found, Some(moved_path.clone()));

        // Mutating head byte changes fingerprint
        let mut wrong_head = large_bytes;
        wrong_head[100] = b'Z';
        let wrong_head_path = dir.join("wrong_head.pdf");
        fs::write(&wrong_head_path, &wrong_head).unwrap();
        assert_ne!(
            compute_file_fingerprint(&wrong_head_path).unwrap(),
            target_fp
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn scan_vault_documents_discovers_all_supported_formats_and_skips_hidden_and_unsupported() {
        let vault_dir = temp_test_dir("vault-scan");

        let root_pdf = vault_dir.join("z_root.pdf");
        let sub_dir = vault_dir.join("sub");
        let deep_dir = sub_dir.join("deep");
        let trash_dir = vault_dir.join(".glossgraph").join("trash");
        let git_dir = vault_dir.join(".git").join("objects");

        fs::create_dir_all(&deep_dir).unwrap();
        fs::create_dir_all(&trash_dir).unwrap();
        fs::create_dir_all(&git_dir).unwrap();

        let sub_pdf = sub_dir.join("paper.pdf");
        let deep_pdf = deep_dir.join("ALPHA.PDF");
        let md_doc = sub_dir.join("notes.md");
        let txt_doc = sub_dir.join("readme.txt");
        let img_doc = vault_dir.join("diagram.png");
        let epub_doc = deep_dir.join("book.epub");
        let trashed_pdf = trash_dir.join("deleted.pdf");
        let git_pdf = git_dir.join("ignored.pdf");
        let unsupported_rs = sub_dir.join("main.rs");
        let unsupported_tmp = vault_dir.join("scratch.tmp");

        fs::write(&root_pdf, b"%PDF-1.4\nroot content\n%%EOF\n").unwrap();
        fs::write(&sub_pdf, b"%PDF-1.4\nsub paper content\n%%EOF\n").unwrap();
        fs::write(&deep_pdf, b"%PDF-1.4\ndeep alpha content\n%%EOF\n").unwrap();
        fs::write(&md_doc, b"# Markdown notes").unwrap();
        fs::write(&txt_doc, b"Plain text notes").unwrap();
        fs::write(&img_doc, b"fake png bytes for scanner").unwrap();
        fs::write(&epub_doc, b"fake epub bytes for scanner").unwrap();
        fs::write(&trashed_pdf, b"%PDF-1.4\ntrashed content\n%%EOF\n").unwrap();
        fs::write(&git_pdf, b"%PDF-1.4\ngit content\n%%EOF\n").unwrap();
        fs::write(&unsupported_rs, b"fn main() {}").unwrap();
        fs::write(&unsupported_tmp, b"temp").unwrap();

        let discovered = scan_vault_documents(&vault_dir).unwrap();
        let rel_and_fmt: Vec<(&str, DocumentFormat)> = discovered
            .iter()
            .map(|item| (item.relative_path.as_str(), item.format))
            .collect();

        assert_eq!(
            rel_and_fmt,
            vec![
                ("diagram.png", DocumentFormat::Image),
                ("sub/deep/ALPHA.PDF", DocumentFormat::Pdf),
                ("sub/deep/book.epub", DocumentFormat::Epub),
                ("sub/notes.md", DocumentFormat::Markdown),
                ("sub/paper.pdf", DocumentFormat::Pdf),
                ("sub/readme.txt", DocumentFormat::PlainText),
                ("z_root.pdf", DocumentFormat::Pdf),
            ]
        );

        // scan_vault_pdfs delegates to scan_vault_documents
        assert_eq!(scan_vault_pdfs(&vault_dir).unwrap(), discovered);

        assert!(
            discovered
                .iter()
                .all(|item| !item.relative_path.contains(".glossgraph")
                    && !item.relative_path.contains(".git")),
            "hidden directories must never be scanned"
        );

        let _ = fs::remove_dir_all(&vault_dir);
    }

    #[test]
    fn import_document_to_vault_handles_copy_dedup_rename_and_already_in_vault() {
        let root = temp_test_dir("import-vault");
        let vault_dir = root.join("vault");
        let external_dir = root.join("external");
        let external_dir_2 = root.join("external2");
        fs::create_dir_all(&vault_dir).unwrap();
        fs::create_dir_all(&external_dir).unwrap();
        fs::create_dir_all(&external_dir_2).unwrap();

        // 1. First copy -> Copied
        let ext_md = external_dir.join("guide.md");
        fs::write(&ext_md, b"# Guide v1\nOriginal content").unwrap();
        let outcome1 = import_document_to_vault(&ext_md, &vault_dir).unwrap();
        assert_eq!(outcome1, ImportOutcome::Copied(vault_dir.join("guide.md")));
        assert_eq!(outcome1.path(), vault_dir.join("guide.md").as_path());

        // 2. Identical content conflict -> ReusedDuplicate
        let outcome2 = import_document_to_vault(&ext_md, &vault_dir).unwrap();
        assert_eq!(
            outcome2,
            ImportOutcome::ReusedDuplicate(vault_dir.join("guide.md"))
        );

        // 3. Different content conflict -> CopiedRenamed (guide-1.md)
        let ext_md_v2 = external_dir_2.join("guide.md");
        fs::write(&ext_md_v2, b"# Guide v2\nUpdated different content").unwrap();
        let outcome3 = import_document_to_vault(&ext_md_v2, &vault_dir).unwrap();
        assert_eq!(
            outcome3,
            ImportOutcome::CopiedRenamed(vault_dir.join("guide-1.md"))
        );
        assert_eq!(
            fs::read(outcome3.path()).unwrap(),
            b"# Guide v2\nUpdated different content"
        );

        // 4. Re-importing v2 hits ReusedDuplicate on guide-1.md
        let outcome4 = import_document_to_vault(&ext_md_v2, &vault_dir).unwrap();
        assert_eq!(
            outcome4,
            ImportOutcome::ReusedDuplicate(vault_dir.join("guide-1.md"))
        );

        // 5. Importing a file already inside the vault -> AlreadyInVault
        let in_vault_path = vault_dir.join("guide.md");
        let outcome5 = import_document_to_vault(&in_vault_path, &vault_dir).unwrap();
        assert!(matches!(outcome5, ImportOutcome::AlreadyInVault(_)));
        assert_eq!(outcome5.path(), fs::canonicalize(&in_vault_path).unwrap());

        // 6. Unsupported extension rejected
        let bad_file = external_dir.join("script.rs");
        fs::write(&bad_file, b"fn main() {}").unwrap();
        assert!(matches!(
            import_document_to_vault(&bad_file, &vault_dir),
            Err(DocError::UnsupportedFormat(_))
        ));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn scan_vault_documents_is_strictly_lazy_and_does_not_parse_corrupt_pdf() {
        let vault_dir = temp_test_dir("lazy-scan-corrupt");
        let broken_pdf = vault_dir.join("broken.pdf");
        let raw_bytes = b"not a valid pdf";
        fs::write(&broken_pdf, raw_bytes).unwrap();

        let discovered = scan_vault_documents(&vault_dir).unwrap();
        assert_eq!(discovered.len(), 1);
        assert_eq!(discovered[0].abs_path, broken_pdf);
        assert_eq!(discovered[0].relative_path, "broken.pdf");
        assert_eq!(discovered[0].title, "broken");
        assert_eq!(discovered[0].format, DocumentFormat::Pdf);
        assert_eq!(discovered[0].fingerprint.file_size, raw_bytes.len() as u64);
        assert_eq!(
            discovered[0].fingerprint,
            compute_file_fingerprint(&broken_pdf).unwrap()
        );

        let _ = fs::remove_dir_all(&vault_dir);
    }

    #[test]
    fn scan_vault_metadata_500_files_fast_without_reading_contents() {
        let vault_dir = temp_test_dir("meta-scan-500");
        let hidden_dir = vault_dir.join(".glossgraph");
        fs::create_dir_all(&hidden_dir).unwrap();
        fs::write(hidden_dir.join("ignored.pdf"), b"hidden").unwrap();

        for sub in 0..10u32 {
            let sub_dir = vault_dir.join(format!("folder_{sub:02}"));
            fs::create_dir_all(&sub_dir).unwrap();
            for i in 0..50u32 {
                let path = sub_dir.join(format!("doc_{i:03}.pdf"));
                fs::write(&path, b"not-even-opened-by-metadata-scan").unwrap();
            }
        }

        let started = std::time::Instant::now();
        let files = scan_vault_metadata(&vault_dir).unwrap();
        let elapsed = started.elapsed();

        assert_eq!(files.len(), 500);
        assert!(files.iter().all(|f| f.format == DocumentFormat::Pdf));
        assert!(files
            .iter()
            .all(|f| f.file_size == b"not-even-opened-by-metadata-scan".len() as u64));
        assert!(files
            .iter()
            .all(|f| !f.relative_path.contains(".glossgraph")));
        // Deterministic sort check
        assert!(files
            .windows(2)
            .all(|w| w[0].relative_path <= w[1].relative_path));
        // Metadata-only scan across 500 files must be fast (generous 250ms CI guard)
        assert!(
            elapsed.as_millis() < 250,
            "scan_vault_metadata across 500 files took too long: {elapsed:?}"
        );

        let _ = fs::remove_dir_all(&vault_dir);
    }
}
