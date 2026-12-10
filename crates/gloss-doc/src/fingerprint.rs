//! File fingerprinting (file size + head/tail BLAKE3) and relocated PDF healing scan.

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};

use gloss_core::DocumentFingerprint;

use crate::error::DocError;

/// Number of bytes hashed from the head and from the tail of a document file (64 KB).
pub const FINGERPRINT_CHUNK_BYTES: usize = 64 * 1024;

/// A PDF file discovered while recursively scanning a workspace vault folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredPdf {
    /// Absolute path to the PDF file on disk.
    pub abs_path: PathBuf,
    /// Normalized forward-slash (`/`) path relative to the scanned vault directory.
    pub relative_path: String,
    /// Display title derived from the PDF file stem.
    pub title: String,
    /// Fast head/tail BLAKE3 fingerprint of the PDF file.
    pub fingerprint: DocumentFingerprint,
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

/// Recursively scans `vault_dir` for `.pdf` files (case-insensitive).
///
/// Skips all hidden directories whose name starts with `.` (such as `.glossgraph/`
/// and `.git/`) so internal metadata and trashed PDFs are never rediscovered.
/// Unreadable PDF files or subdirectories are gracefully skipped, and results are
/// sorted deterministically by `relative_path`.
pub fn scan_vault_pdfs(vault_dir: &Path) -> Result<Vec<DiscoveredPdf>, DocError> {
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
            } else if file_type.is_file()
                && path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
            {
                let Ok(fingerprint) = compute_file_fingerprint(&path) else {
                    continue;
                };
                let relative_path = normalized_relative_path(vault_dir, &path);
                let title = title_from_path(&path);
                discovered.push(DiscoveredPdf {
                    abs_path: path,
                    relative_path,
                    title,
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
    fn scan_vault_pdfs_discovers_nested_pdfs_skips_dot_glossgraph_and_sorts_deterministically() {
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
        let trashed_pdf = trash_dir.join("deleted.pdf");
        let git_pdf = git_dir.join("ignored.pdf");
        let non_pdf = sub_dir.join("notes.md");

        fs::write(&root_pdf, b"%PDF-1.4\nroot content\n%%EOF\n").unwrap();
        fs::write(&sub_pdf, b"%PDF-1.4\nsub paper content\n%%EOF\n").unwrap();
        fs::write(&deep_pdf, b"%PDF-1.4\ndeep alpha content\n%%EOF\n").unwrap();
        fs::write(&trashed_pdf, b"%PDF-1.4\ntrashed content\n%%EOF\n").unwrap();
        fs::write(&git_pdf, b"%PDF-1.4\ngit content\n%%EOF\n").unwrap();
        fs::write(&non_pdf, b"# Markdown notes").unwrap();

        let discovered = scan_vault_pdfs(&vault_dir).unwrap();
        let rel_paths: Vec<&str> = discovered
            .iter()
            .map(|item| item.relative_path.as_str())
            .collect();

        assert_eq!(
            rel_paths,
            vec!["sub/deep/ALPHA.PDF", "sub/paper.pdf", "z_root.pdf"]
        );

        assert_eq!(discovered[0].abs_path, deep_pdf);
        assert_eq!(discovered[0].title, "ALPHA");
        assert_eq!(
            discovered[0].fingerprint,
            compute_file_fingerprint(&deep_pdf).unwrap()
        );

        assert_eq!(discovered[1].abs_path, sub_pdf);
        assert_eq!(discovered[1].title, "paper");
        assert_eq!(
            discovered[1].fingerprint,
            compute_file_fingerprint(&sub_pdf).unwrap()
        );

        assert_eq!(discovered[2].abs_path, root_pdf);
        assert_eq!(discovered[2].title, "z_root");
        assert_eq!(
            discovered[2].fingerprint,
            compute_file_fingerprint(&root_pdf).unwrap()
        );

        assert!(
            discovered
                .iter()
                .all(|item| !item.relative_path.contains(".glossgraph")
                    && !item.relative_path.contains(".git")),
            "hidden directories must never be scanned"
        );

        let _ = fs::remove_dir_all(&vault_dir);
    }
}
