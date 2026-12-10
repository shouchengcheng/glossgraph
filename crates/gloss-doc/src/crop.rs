//! Rectangular region cropping, PNG encoding, BLAKE3 content addressing, and blob loading.

use std::fs::{self, OpenOptions};
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use gloss_core::NormRect;
use image::{ImageBuffer, ImageFormat, Rgba};

use crate::coords::norm_rect_to_pixel;
use crate::error::DocError;

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Content-addressed PNG image blob produced from a rectangular document excerpt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CroppedBlob {
    pub hash: String,
    pub png_bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub path: PathBuf,
}

/// Crops `rect` from an RGBA page buffer, encodes it to PNG, hashes it with `BLAKE3`,
/// and atomically writes `<blob_dir>/<hash>.png`.
pub fn crop_rgba_to_png_blob(
    rgba: &[u8],
    img_w: u32,
    img_h: u32,
    rect: NormRect,
    blob_dir: &Path,
) -> Result<CroppedBlob, DocError> {
    if img_w == 0 || img_h == 0 {
        return Err(DocError::InvalidNormRect(
            "cannot crop from empty image dimensions".to_string(),
        ));
    }

    let expected_len = (img_w as usize)
        .checked_mul(img_h as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| DocError::InvalidNormRect("image dimensions overflow".to_string()))?;
    if rgba.len() != expected_len {
        return Err(DocError::InvalidNormRect(format!(
            "RGBA buffer length {} does not match {}x{}x4 ({})",
            rgba.len(),
            img_w,
            img_h,
            expected_len
        )));
    }

    let valid_rect = NormRect::new(rect.x, rect.y, rect.width, rect.height)
        .map_err(|err| DocError::InvalidNormRect(err.to_string()))?;

    let (px, py, pw, ph) = norm_rect_to_pixel(valid_rect, img_w, img_h);
    let src_stride = (img_w as usize) * 4;
    let crop_row_bytes = (pw as usize) * 4;
    let mut cropped_raw = Vec::with_capacity(crop_row_bytes * (ph as usize));
    for row in py..(py + ph) {
        let start = (row as usize) * src_stride + (px as usize) * 4;
        cropped_raw.extend_from_slice(&rgba[start..start + crop_row_bytes]);
    }
    let cropped =
        ImageBuffer::<Rgba<u8>, Vec<u8>>::from_raw(pw, ph, cropped_raw).ok_or_else(|| {
            DocError::InvalidNormRect("failed to construct cropped RGBA image".to_string())
        })?;
    let crop_w = cropped.width();
    let crop_h = cropped.height();

    let mut png_bytes = Vec::new();
    cropped.write_to(&mut Cursor::new(&mut png_bytes), ImageFormat::Png)?;

    let hash = blake3::hash(&png_bytes).to_hex().to_string();

    fs::create_dir_all(blob_dir)?;
    let final_path = blob_dir.join(format!("{hash}.png"));

    if !final_path.exists() {
        let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp_path = blob_dir.join(format!(".{hash}.{}.{seq}.tmp", std::process::id()));
        {
            let mut tmp_file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp_path)?;
            tmp_file.write_all(&png_bytes)?;
            tmp_file.sync_all()?;
        }
        if let Err(err) = fs::rename(&tmp_path, &final_path) {
            let _ = fs::remove_file(&tmp_path);
            if !final_path.exists() {
                return Err(DocError::Io(err));
            }
        }
    }

    Ok(CroppedBlob {
        hash,
        png_bytes,
        width: crop_w,
        height: crop_h,
        path: final_path,
    })
}

/// Loads `<blob_dir>/<hash>.png` and decodes it to `(width, height, rgba_bytes)`.
pub fn load_blob_rgba(blob_dir: &Path, hash: &str) -> Result<(u32, u32, Vec<u8>), DocError> {
    if hash.is_empty() || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(DocError::InvalidNormRect(format!(
            "invalid blob hash '{hash}'"
        )));
    }

    let blob_path = blob_dir.join(format!("{hash}.png"));
    let bytes = fs::read(blob_path)?;
    let decoded = image::load_from_memory_with_format(&bytes, ImageFormat::Png)?.to_rgba8();
    Ok((decoded.width(), decoded.height(), decoded.into_raw()))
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
    fn crop_and_reload_png_blob_is_deterministic_and_exact() {
        let dir = temp_test_dir("crop");
        let w = 20u32;
        let h = 20u32;
        let mut rgba = vec![255u8; (w * h * 4) as usize];

        // Paint top-left 10x10 quadrant red [220, 30, 40, 255]
        for y in 0..10u32 {
            for x in 0..10u32 {
                let idx = ((y * w + x) * 4) as usize;
                rgba[idx..idx + 4].copy_from_slice(&[220, 30, 40, 255]);
            }
        }

        let rect = NormRect::new(0.0, 0.0, 0.5, 0.5).unwrap();
        let blob1 = crop_rgba_to_png_blob(&rgba, w, h, rect, &dir).unwrap();
        assert_eq!(blob1.width, 10);
        assert_eq!(blob1.height, 10);
        assert!(blob1.path.exists());
        assert_eq!(
            blob1.hash,
            blake3::hash(&blob1.png_bytes).to_hex().to_string()
        );

        // Deterministic hash on identical pixels
        let blob2 = crop_rgba_to_png_blob(&rgba, w, h, rect, &dir).unwrap();
        assert_eq!(blob1.hash, blob2.hash);

        let (loaded_w, loaded_h, loaded_rgba) = load_blob_rgba(&dir, &blob1.hash).unwrap();
        assert_eq!((loaded_w, loaded_h), (10, 10));
        assert_eq!(loaded_rgba.len(), 10 * 10 * 4);
        assert_eq!(&loaded_rgba[0..4], &[220, 30, 40, 255]);

        // Path traversal / invalid hash rejected
        assert!(load_blob_rgba(&dir, "../evil").is_err());
        assert!(load_blob_rgba(&dir, "").is_err());

        let _ = fs::remove_dir_all(&dir);
    }
}
