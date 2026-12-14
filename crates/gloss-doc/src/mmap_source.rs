//! Isolated read-only memory-mapped file source (`memmap2::Mmap`).
//!
//! Per `AGENTS.md` §2.3, this module is the **only** file inside `crates/gloss-doc`
//! permitted to contain `unsafe` code. All other modules remain protected by crate-level
//! `#![deny(unsafe_code)]`.

use std::fs::File;
use std::io;
use std::path::Path;

use memmap2::Mmap;

use crate::error::DocError;

/// Read-only memory-mapped byte view backed by OS virtual memory paging.
///
/// Implements [`AsRef<[u8]>`], `Send`, and `Sync` so `hayro::Pdf` can parse and rasterize
/// PDF pages directly from mapped OS pages without allocating a full-file heap `Vec<u8>`.
pub struct MmapBytes(Mmap);

impl std::fmt::Debug for MmapBytes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MmapBytes")
            .field("len", &self.0.len())
            .finish()
    }
}

impl AsRef<[u8]> for MmapBytes {
    #[inline]
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl MmapBytes {
    /// Returns the mapped byte slice length.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Returns `true` if the mapping is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Opens `path` as a read-only OS memory mapping (`PROT_READ` / `FILE_MAP_READ`).
///
/// Rejects empty files cleanly so callers can fall back to `std::fs::read` on special
/// filesystems or empty inputs.
#[allow(unsafe_code)]
pub fn open_readonly_mmap(path: &Path) -> Result<MmapBytes, DocError> {
    let file = File::open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() == 0 {
        return Err(DocError::Io(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "cannot memory-map non-regular or empty file '{}'",
                path.display()
            ),
        )));
    }

    // SAFETY:
    // 1. `file` is opened strictly read-only (`File::open`) and verified to be a non-empty regular file.
    // 2. `MmapBytes` exposes only immutable `&[u8]` access via `AsRef<[u8]>` and never mutates mapped memory.
    // 3. GlossGraph treats opened vault PDF files as immutable read-only inputs during their active mapping
    //    lifetime and never truncates or writes to the mapped file in-place.
    // 4. `Mmap` owns the OS mapping handle and unmaps it cleanly on `Drop` after all `Arc<MmapBytes>` refs end.
    let mmap = unsafe { Mmap::map(&file)? };
    Ok(MmapBytes(mmap))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    use gloss_core::DocumentId;

    fn assert_send_sync<T: Send + Sync>() {}

    #[test]
    fn mmap_bytes_is_send_sync_and_reads_exact_contents() {
        assert_send_sync::<MmapBytes>();

        let path = std::env::temp_dir().join(format!(
            "gloss-doc-mmap-{}-{}.bin",
            std::process::id(),
            DocumentId::new()
        ));
        let payload = b"%PDF-1.4\nhello mmap world\n%%EOF\n";
        fs::write(&path, payload).unwrap();

        let mapped = open_readonly_mmap(&path).unwrap();
        assert_eq!(mapped.len(), payload.len());
        assert!(!mapped.is_empty());
        assert_eq!(mapped.as_ref(), payload);

        let _ = fs::remove_file(&path);
    }

    #[test]
    fn mmap_rejects_empty_file_cleanly() {
        let path = std::env::temp_dir().join(format!(
            "gloss-doc-mmap-empty-{}-{}.bin",
            std::process::id(),
            DocumentId::new()
        ));
        fs::write(&path, b"").unwrap();

        assert!(open_readonly_mmap(&path).is_err());

        let _ = fs::remove_file(&path);
    }
}
