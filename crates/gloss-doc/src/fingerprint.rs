//! File fingerprinting (file size + head/tail BLAKE3) and relocated PDF healing scan.

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use gloss_core::DocumentFingerprint;

use crate::error::DocError;

/// Number of bytes hashed from the head and from the tail of a document file (64 KB).
pub const FINGERPRINT_CHUNK_BYTES: usize = 64 * 1024;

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
}
