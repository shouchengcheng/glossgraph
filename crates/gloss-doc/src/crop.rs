//! Rectangular region cropping, PNG encoding, BLAKE3 content addressing, and blob loading.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use gloss_core::NormRect;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ColorType, ImageEncoder, ImageFormat};

use crate::coords::norm_rect_to_pixel;
use crate::error::DocError;

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Default maximum width in pixels for mindmap region-card thumbnails decoded into VRAM.
pub const MINDMAP_BLOB_MAX_WIDTH: u32 = 480;

/// Raw cropped RGBA bitmap with deterministic `BLAKE3` content hash (no PNG encoding or disk I/O).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawCroppedRgba {
    pub hash: String,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Content-addressed PNG image blob produced from a rectangular document excerpt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CroppedBlob {
    pub hash: String,
    pub png_bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub path: PathBuf,
}

fn validate_rgba_dimensions(rgba: &[u8], img_w: u32, img_h: u32) -> Result<(), DocError> {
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
    Ok(())
}

fn validate_blob_hash(hash: &str) -> Result<(), DocError> {
    if hash.is_empty() || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(DocError::InvalidNormRect(format!(
            "invalid blob hash '{hash}'"
        )));
    }
    Ok(())
}

fn encode_rgba_png_fast(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>, DocError> {
    let mut png_bytes = Vec::with_capacity((rgba.len() / 2).max(256));
    let encoder =
        PngEncoder::new_with_quality(&mut png_bytes, CompressionType::Fast, FilterType::NoFilter);
    encoder.write_image(rgba, width, height, ColorType::Rgba8.into())?;
    Ok(png_bytes)
}

fn write_png_blob_atomic(
    blob_dir: &Path,
    hash: &str,
    png_bytes: &[u8],
) -> Result<PathBuf, DocError> {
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
            tmp_file.write_all(png_bytes)?;
        }
        if let Err(err) = fs::rename(&tmp_path, &final_path) {
            let _ = fs::remove_file(&tmp_path);
            if !final_path.exists() {
                return Err(DocError::Io(err));
            }
        }
    }

    Ok(final_path)
}

/// Crops `rect` from an RGBA page buffer using fast row-wise slice copies (`memcpy`) and computes
/// a deterministic `BLAKE3` content hash over `(width_le, height_le, rgba)` without PNG encoding
/// or disk I/O.
pub fn crop_rgba_raw(
    rgba: &[u8],
    img_w: u32,
    img_h: u32,
    rect: NormRect,
) -> Result<RawCroppedRgba, DocError> {
    validate_rgba_dimensions(rgba, img_w, img_h)?;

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

    let mut hasher = blake3::Hasher::new();
    hasher.update(&pw.to_le_bytes());
    hasher.update(&ph.to_le_bytes());
    hasher.update(&cropped_raw);
    let hash = hasher.finalize().to_hex().to_string();

    Ok(RawCroppedRgba {
        hash,
        width: pw,
        height: ph,
        rgba: cropped_raw,
    })
}

/// Encodes `rgba` as a fast-compression PNG (`CompressionType::Fast`, `FilterType::NoFilter`) and
/// atomically persists it to `<blob_dir>/<hash>.png` via temp file + rename.
///
/// If `<blob_dir>/<hash>.png` already exists on disk, encoding and writing are skipped cleanly.
pub fn encode_and_persist_png_fast(
    rgba: &[u8],
    width: u32,
    height: u32,
    hash: &str,
    blob_dir: &Path,
) -> Result<PathBuf, DocError> {
    validate_blob_hash(hash)?;
    validate_rgba_dimensions(rgba, width, height)?;

    fs::create_dir_all(blob_dir)?;
    let final_path = blob_dir.join(format!("{hash}.png"));
    if final_path.exists() {
        return Ok(final_path);
    }

    let png_bytes = encode_rgba_png_fast(rgba, width, height)?;
    write_png_blob_atomic(blob_dir, hash, &png_bytes)
}

/// Crops `rect` from an RGBA page buffer, encodes it to PNG using fast compression, hashes it with
/// `BLAKE3`, and atomically writes `<blob_dir>/<hash>.png`.
pub fn crop_rgba_to_png_blob(
    rgba: &[u8],
    img_w: u32,
    img_h: u32,
    rect: NormRect,
    blob_dir: &Path,
) -> Result<CroppedBlob, DocError> {
    validate_rgba_dimensions(rgba, img_w, img_h)?;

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

    let png_bytes = encode_rgba_png_fast(&cropped_raw, pw, ph)?;
    let hash = blake3::hash(&png_bytes).to_hex().to_string();
    let final_path = write_png_blob_atomic(blob_dir, &hash, &png_bytes)?;

    Ok(CroppedBlob {
        hash,
        png_bytes,
        width: pw,
        height: ph,
        path: final_path,
    })
}

/// Loads `<blob_dir>/<hash>.png` and decodes it to `(width, height, rgba_bytes)`.
pub fn load_blob_rgba(blob_dir: &Path, hash: &str) -> Result<(u32, u32, Vec<u8>), DocError> {
    validate_blob_hash(hash)?;

    let blob_path = blob_dir.join(format!("{hash}.png"));
    let bytes = fs::read(blob_path)?;
    let decoded = image::load_from_memory_with_format(&bytes, ImageFormat::Png)?.to_rgba8();
    Ok((decoded.width(), decoded.height(), decoded.into_raw()))
}

/// Loads `<blob_dir>/<hash>.png` and downsamples it proportionally using a triangle filter
/// when its width exceeds `max_width` (e.g. [`MINDMAP_BLOB_MAX_WIDTH`] = 480 px).
///
/// Images whose width is already `<= max_width` (or when `max_width == 0`) are returned at
/// their original dimensions without resampling.
pub fn load_blob_rgba_downsampled(
    blob_dir: &Path,
    hash: &str,
    max_width: u32,
) -> Result<(u32, u32, Vec<u8>), DocError> {
    validate_blob_hash(hash)?;

    let blob_path = blob_dir.join(format!("{hash}.png"));
    let bytes = fs::read(blob_path)?;
    let decoded = image::load_from_memory_with_format(&bytes, ImageFormat::Png)?.to_rgba8();
    let orig_w = decoded.width();
    let orig_h = decoded.height();

    if max_width > 0 && orig_w > max_width {
        let new_h = ((f64::from(orig_h) * (f64::from(max_width) / f64::from(orig_w)))
            .round()
            .max(1.0)) as u32;
        let resized = image::imageops::resize(
            &decoded,
            max_width,
            new_h,
            image::imageops::FilterType::Triangle,
        );
        Ok((resized.width(), resized.height(), resized.into_raw()))
    } else {
        Ok((orig_w, orig_h, decoded.into_raw()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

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

    #[test]
    fn crop_rgba_raw_fast_memcpy_and_encode_persist_png_fast_roundtrip() {
        let dir = temp_test_dir("crop-raw-fast");
        let w = 1920u32;
        let h = 1080u32;
        let mut rgba = vec![240u8; (w * h * 4) as usize];

        // Paint a distinct pattern inside the target region [x: 480..960, y: 270..540]
        for y in 270..540u32 {
            for x in 480..960u32 {
                let idx = ((y * w + x) * 4) as usize;
                rgba[idx] = (x & 0xFF) as u8;
                rgba[idx + 1] = (y & 0xFF) as u8;
                rgba[idx + 2] = ((x ^ y) & 0xFF) as u8;
                rgba[idx + 3] = 255;
            }
        }

        let rect = NormRect::new(0.25, 0.25, 0.25, 0.25).unwrap();
        let started = Instant::now();
        let raw = crop_rgba_raw(&rgba, w, h, rect).unwrap();
        let elapsed = started.elapsed();

        assert_eq!(raw.width, 480);
        assert_eq!(raw.height, 270);
        assert_eq!(raw.rgba.len(), (480 * 270 * 4) as usize);
        assert!(!raw.hash.is_empty());
        // Even in debug builds, raw row-memcpy + BLAKE3 on 480x270 should complete well under 50ms
        assert!(
            elapsed.as_millis() < 50,
            "crop_rgba_raw took unexpectedly long: {elapsed:?}"
        );

        // Deterministic hash across repeated calls
        let raw2 = crop_rgba_raw(&rgba, w, h, rect).unwrap();
        assert_eq!(raw.hash, raw2.hash);

        // Fast PNG encode + atomic persist
        let persisted_path =
            encode_and_persist_png_fast(&raw.rgba, raw.width, raw.height, &raw.hash, &dir).unwrap();
        assert!(persisted_path.exists());
        assert_eq!(persisted_path, dir.join(format!("{}.png", raw.hash)));

        // Calling again when file already exists succeeds idempotently
        let persisted_again =
            encode_and_persist_png_fast(&raw.rgba, raw.width, raw.height, &raw.hash, &dir).unwrap();
        assert_eq!(persisted_again, persisted_path);

        // Decoded PNG must match raw RGBA pixels exactly
        let (dec_w, dec_h, dec_rgba) = load_blob_rgba(&dir, &raw.hash).unwrap();
        assert_eq!((dec_w, dec_h), (raw.width, raw.height));
        assert_eq!(dec_rgba, raw.rgba);

        // Invalid hash rejected
        assert!(
            encode_and_persist_png_fast(&raw.rgba, raw.width, raw.height, "../bad", &dir).is_err()
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_blob_rgba_downsampled_caps_width_at_480px_preserving_aspect_ratio() {
        let dir = temp_test_dir("downsample-480");
        assert_eq!(MINDMAP_BLOB_MAX_WIDTH, 480);

        // 1. Wide 1920x960 (2:1) image -> downsampled to 480x240
        let wide_w = 1920u32;
        let wide_h = 960u32;
        let wide_rgba = vec![128u8; (wide_w * wide_h * 4) as usize];
        let wide_hash = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        encode_and_persist_png_fast(&wide_rgba, wide_w, wide_h, wide_hash, &dir).unwrap();

        let (dw, dh, drgba) =
            load_blob_rgba_downsampled(&dir, wide_hash, MINDMAP_BLOB_MAX_WIDTH).unwrap();
        assert_eq!(dw, 480);
        assert_eq!(dh, 240);
        assert_eq!(drgba.len(), (480 * 240 * 4) as usize);

        // 2. Small 200x100 image -> returned untouched without upscaling
        let small_w = 200u32;
        let small_h = 100u32;
        let small_rgba = vec![200u8; (small_w * small_h * 4) as usize];
        let small_hash = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        encode_and_persist_png_fast(&small_rgba, small_w, small_h, small_hash, &dir).unwrap();

        let (sw, sh, srgba) =
            load_blob_rgba_downsampled(&dir, small_hash, MINDMAP_BLOB_MAX_WIDTH).unwrap();
        assert_eq!((sw, sh), (200, 100));
        assert_eq!(srgba.len(), (200 * 100 * 4) as usize);

        let _ = fs::remove_dir_all(&dir);
    }
}
