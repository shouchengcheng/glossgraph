//! Dynamic `libloading` FFI bindings for PDFium, strictly isolated with global Mutex synchronization.

use std::ffi::{c_char, c_int, c_void, CString};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::{Arc, Mutex, Weak};

use libloading::Library;

use crate::backend::{
    validate_pdf_file, BackendKind, LoadedPdfDocument, PageMetrics, PdfBackend, RenderedPage,
};
use crate::coords::{pdf_rect_to_norm, CharBox};
use crate::error::DocError;

const FPDF_BITMAP_BGRA: c_int = 4;
const FPDF_RENDER_ANNOT: c_int = 0x01;
const FPDF_RENDER_LCD_TEXT: c_int = 0x02;

type FpdfDocument = *mut c_void;
type FpdfPage = *mut c_void;
type FpdfBitmap = *mut c_void;
type FpdfTextPage = *mut c_void;

type FnInitLibrary = unsafe extern "C" fn();
type FnDestroyLibrary = unsafe extern "C" fn();
type FnLoadDocument = unsafe extern "C" fn(*const c_char, *const c_char) -> FpdfDocument;
type FnCloseDocument = unsafe extern "C" fn(FpdfDocument);
type FnGetPageCount = unsafe extern "C" fn(FpdfDocument) -> c_int;
type FnLoadPage = unsafe extern "C" fn(FpdfDocument, c_int) -> FpdfPage;
type FnClosePage = unsafe extern "C" fn(FpdfPage);
type FnGetPageWidthF = unsafe extern "C" fn(FpdfPage) -> f32;
type FnGetPageHeightF = unsafe extern "C" fn(FpdfPage) -> f32;
type FnBitmapCreateEx = unsafe extern "C" fn(c_int, c_int, c_int, *mut c_void, c_int) -> FpdfBitmap;
type FnBitmapFillRect = unsafe extern "C" fn(FpdfBitmap, c_int, c_int, c_int, c_int, u32) -> c_int;
type FnRenderPageBitmap =
    unsafe extern "C" fn(FpdfBitmap, FpdfPage, c_int, c_int, c_int, c_int, c_int, c_int);
type FnBitmapDestroy = unsafe extern "C" fn(FpdfBitmap);
type FnTextLoadPage = unsafe extern "C" fn(FpdfPage) -> FpdfTextPage;
type FnTextClosePage = unsafe extern "C" fn(FpdfTextPage);
type FnTextCountChars = unsafe extern "C" fn(FpdfTextPage) -> c_int;
type FnTextGetUnicode = unsafe extern "C" fn(FpdfTextPage, c_int) -> u32;
type FnTextGetCharBox =
    unsafe extern "C" fn(FpdfTextPage, c_int, *mut f64, *mut f64, *mut f64, *mut f64) -> c_int;

/// Global mutex serializing all PDFium C API calls, since PDFium is not thread-safe.
static PDFIUM_FFI_LOCK: Mutex<()> = Mutex::new(());

/// Weak reference to the active initialized PDFium library handle.
static PDFIUM_INSTANCE: Mutex<Option<Weak<PdfiumLibrary>>> = Mutex::new(None);

struct PdfiumApi {
    init_library: FnInitLibrary,
    destroy_library: FnDestroyLibrary,
    load_document: FnLoadDocument,
    close_document: FnCloseDocument,
    get_page_count: FnGetPageCount,
    load_page: FnLoadPage,
    close_page: FnClosePage,
    get_page_width_f: FnGetPageWidthF,
    get_page_height_f: FnGetPageHeightF,
    bitmap_create_ex: FnBitmapCreateEx,
    bitmap_fill_rect: FnBitmapFillRect,
    render_page_bitmap: FnRenderPageBitmap,
    bitmap_destroy: FnBitmapDestroy,
    text_load_page: FnTextLoadPage,
    text_close_page: FnTextClosePage,
    text_count_chars: FnTextCountChars,
    text_get_unicode: FnTextGetUnicode,
    text_get_char_box: FnTextGetCharBox,
}

struct PdfiumLibrary {
    api: PdfiumApi,
    // Declared after `api` so `_lib` is dropped last, after `Drop::drop` runs `FPDF_DestroyLibrary`.
    _lib: Library,
}

impl Drop for PdfiumLibrary {
    fn drop(&mut self) {
        let _guard = PDFIUM_FFI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: `PDFIUM_FFI_LOCK` is held, all `PdfiumDocument` instances hold an `Arc<PdfiumLibrary>`
        // and have therefore already closed and dropped before this `Drop` runs, and `_lib` has not yet
        // been unloaded.
        unsafe {
            (self.api.destroy_library)();
        }
    }
}

fn os_pdfium_library_name() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "pdfium.dll"
    }
    #[cfg(target_os = "macos")]
    {
        "libpdfium.dylib"
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        "libpdfium.so"
    }
}

fn candidate_library_paths() -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(env_path) = std::env::var("GLOSS_PDFIUM_PATH") {
        let trimmed = env_path.trim();
        if !trimmed.is_empty() {
            candidates.push(PathBuf::from(trimmed));
        }
    }

    let lib_name = os_pdfium_library_name();
    if let Ok(exe_path) = std::env::current_exe() {
        if let Some(exe_dir) = exe_path.parent() {
            candidates.push(exe_dir.join(lib_name));
        }
    }
    candidates.push(PathBuf::from(lib_name));
    candidates
}

fn resolve_api(lib: &Library) -> Result<PdfiumApi, libloading::Error> {
    // SAFETY: Each symbol name and `extern "C"` function pointer type matches PDFium's C ABI
    // headers (`fpdfview.h` and `fpdf_text.h`). Extracted function pointers are stored inside
    // `PdfiumLibrary` alongside `_lib: Library`, which outlives every pointer and every FFI call.
    unsafe {
        Ok(PdfiumApi {
            init_library: *lib.get::<FnInitLibrary>(b"FPDF_InitLibrary\0")?,
            destroy_library: *lib.get::<FnDestroyLibrary>(b"FPDF_DestroyLibrary\0")?,
            load_document: *lib.get::<FnLoadDocument>(b"FPDF_LoadDocument\0")?,
            close_document: *lib.get::<FnCloseDocument>(b"FPDF_CloseDocument\0")?,
            get_page_count: *lib.get::<FnGetPageCount>(b"FPDF_GetPageCount\0")?,
            load_page: *lib.get::<FnLoadPage>(b"FPDF_LoadPage\0")?,
            close_page: *lib.get::<FnClosePage>(b"FPDF_ClosePage\0")?,
            get_page_width_f: *lib.get::<FnGetPageWidthF>(b"FPDF_GetPageWidthF\0")?,
            get_page_height_f: *lib.get::<FnGetPageHeightF>(b"FPDF_GetPageHeightF\0")?,
            bitmap_create_ex: *lib.get::<FnBitmapCreateEx>(b"FPDFBitmap_CreateEx\0")?,
            bitmap_fill_rect: *lib.get::<FnBitmapFillRect>(b"FPDFBitmap_FillRect\0")?,
            render_page_bitmap: *lib.get::<FnRenderPageBitmap>(b"FPDF_RenderPageBitmap\0")?,
            bitmap_destroy: *lib.get::<FnBitmapDestroy>(b"FPDFBitmap_Destroy\0")?,
            text_load_page: *lib.get::<FnTextLoadPage>(b"FPDFText_LoadPage\0")?,
            text_close_page: *lib.get::<FnTextClosePage>(b"FPDFText_ClosePage\0")?,
            text_count_chars: *lib.get::<FnTextCountChars>(b"FPDFText_CountChars\0")?,
            text_get_unicode: *lib.get::<FnTextGetUnicode>(b"FPDFText_GetUnicode\0")?,
            text_get_char_box: *lib.get::<FnTextGetCharBox>(b"FPDFText_GetCharBox\0")?,
        })
    }
}

/// PDF backend backed by a dynamically loaded native PDFium shared library.
#[derive(Clone)]
pub struct PdfiumBackend {
    lib: Arc<PdfiumLibrary>,
}

impl std::fmt::Debug for PdfiumBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PdfiumBackend").finish_non_exhaustive()
    }
}

impl PdfiumBackend {
    /// Attempts to locate and initialize PDFium from `GLOSS_PDFIUM_PATH`, the executable
    /// directory, or standard OS shared library search paths.
    pub fn try_load() -> Result<Self, DocError> {
        let candidates = candidate_library_paths();
        Self::try_load_from_paths(&candidates)
    }

    pub(crate) fn try_load_from_paths(candidates: &[PathBuf]) -> Result<Self, DocError> {
        {
            let guard = PDFIUM_INSTANCE.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(existing) = guard.as_ref().and_then(Weak::upgrade) {
                return Ok(Self { lib: existing });
            }
        }

        let _ffi_guard = PDFIUM_FFI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        {
            let guard = PDFIUM_INSTANCE.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(existing) = guard.as_ref().and_then(Weak::upgrade) {
                return Ok(Self { lib: existing });
            }
        }

        let mut errors = Vec::new();
        for candidate in candidates {
            // SAFETY: Loading a dynamic library runs OS loader initializers; called exclusively
            // while holding `PDFIUM_FFI_LOCK` for candidate PDFium library paths.
            let lib_res = unsafe { Library::new(candidate) };
            let lib = match lib_res {
                Ok(l) => l,
                Err(err) => {
                    errors.push(format!("{}: {err}", candidate.display()));
                    continue;
                }
            };

            let api = match resolve_api(&lib) {
                Ok(api) => api,
                Err(err) => {
                    errors.push(format!("{} (missing symbol): {err}", candidate.display()));
                    continue;
                }
            };

            // SAFETY: `PDFIUM_FFI_LOCK` is held, all 18 required PDFium symbols resolved cleanly
            // from `lib`, and `FPDF_InitLibrary` initializes the library prior to any document calls.
            unsafe {
                (api.init_library)();
            }

            let arc_lib = Arc::new(PdfiumLibrary { api, _lib: lib });
            let mut guard = PDFIUM_INSTANCE.lock().unwrap_or_else(|e| e.into_inner());
            *guard = Some(Arc::downgrade(&arc_lib));
            return Ok(Self { lib: arc_lib });
        }

        Err(DocError::PdfiumUnavailable(errors.join("; ")))
    }
}

impl PdfBackend for PdfiumBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Pdfium
    }

    fn open_file(&self, path: &Path) -> Result<Box<dyn LoadedPdfDocument>, DocError> {
        // Pre-validate magic header and minimal PDF structure BEFORE invoking any FFI call.
        validate_pdf_file(path)?;

        let path_str = path.to_str().ok_or_else(|| {
            DocError::InvalidPdf(format!("non-UTF-8 file path '{}'", path.display()))
        })?;
        let c_path = CString::new(path_str).map_err(|_| {
            DocError::InvalidPdf(format!(
                "file path '{}' contains interior NUL byte",
                path.display()
            ))
        })?;

        let _ffi_guard = PDFIUM_FFI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: `PDFIUM_FFI_LOCK` is held, `self.lib` keeps PDFium initialized and loaded,
        // `path` passed `validate_pdf_file`, `c_path` is a valid NUL-terminated UTF-8 C string,
        // and null password is permitted by `FPDF_LoadDocument`.
        let raw_doc = unsafe { (self.lib.api.load_document)(c_path.as_ptr(), std::ptr::null()) };

        let doc = NonNull::new(raw_doc).ok_or_else(|| {
            DocError::InvalidPdf(format!(
                "PDFium failed to load document '{}'",
                path.display()
            ))
        })?;

        // SAFETY: `PDFIUM_FFI_LOCK` is held and `doc` is a valid non-null `FPDF_DOCUMENT`.
        let count_raw = unsafe { (self.lib.api.get_page_count)(doc.as_ptr()) };
        let page_count = if count_raw < 0 {
            // SAFETY: `PDFIUM_FFI_LOCK` is held and `doc` is valid; clean up before returning error.
            unsafe { (self.lib.api.close_document)(doc.as_ptr()) };
            return Err(DocError::InvalidPdf(format!(
                "PDFium returned negative page count ({count_raw})"
            )));
        } else {
            count_raw as u32
        };

        Ok(Box::new(PdfiumDocument {
            doc,
            page_count,
            lib: Arc::clone(&self.lib),
        }))
    }
}

struct PdfiumDocument {
    doc: NonNull<c_void>,
    page_count: u32,
    lib: Arc<PdfiumLibrary>,
}

// SAFETY: Every FFI access to `doc` and `Drop` acquires the global `PDFIUM_FFI_LOCK` mutex,
// serializing all PDFium calls across threads, and `lib` prevents unloading while `doc` exists.
unsafe impl Send for PdfiumDocument {}

impl Drop for PdfiumDocument {
    fn drop(&mut self) {
        let _ffi_guard = PDFIUM_FFI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: `PDFIUM_FFI_LOCK` is held, `self.doc` is a valid open `FPDF_DOCUMENT` not yet
        // closed, and `self.lib` keeps the loaded library and `FPDF_CloseDocument` symbol alive.
        unsafe {
            (self.lib.api.close_document)(self.doc.as_ptr());
        }
    }
}

struct PageGuard<'a> {
    page: NonNull<c_void>,
    api: &'a PdfiumApi,
}

impl Drop for PageGuard<'_> {
    fn drop(&mut self) {
        // SAFETY: Constructed only with a valid `FPDF_PAGE` while holding `PDFIUM_FFI_LOCK`,
        // which remains locked throughout the guard's scope until drop completes.
        unsafe {
            (self.api.close_page)(self.page.as_ptr());
        }
    }
}

struct TextPageGuard<'a> {
    text_page: NonNull<c_void>,
    api: &'a PdfiumApi,
}

impl Drop for TextPageGuard<'_> {
    fn drop(&mut self) {
        // SAFETY: Constructed only with a valid `FPDF_TEXTPAGE` while holding `PDFIUM_FFI_LOCK`,
        // and dropped before `PageGuard` closes the parent page.
        unsafe {
            (self.api.text_close_page)(self.text_page.as_ptr());
        }
    }
}

struct BitmapGuard<'a> {
    bitmap: NonNull<c_void>,
    api: &'a PdfiumApi,
}

impl Drop for BitmapGuard<'_> {
    fn drop(&mut self) {
        // SAFETY: Constructed only with a valid `FPDF_BITMAP` while holding `PDFIUM_FFI_LOCK`,
        // and dropped before the backing Rust RGBA buffer is read or freed.
        unsafe {
            (self.api.bitmap_destroy)(self.bitmap.as_ptr());
        }
    }
}

impl PdfiumDocument {
    fn load_page_guard(&self, page_idx: u32) -> Result<PageGuard<'_>, DocError> {
        if page_idx >= self.page_count {
            return Err(DocError::InvalidPageIndex {
                page_idx,
                page_count: self.page_count,
            });
        }
        let idx_i32 = c_int::try_from(page_idx).map_err(|_| DocError::InvalidPageIndex {
            page_idx,
            page_count: self.page_count,
        })?;
        // SAFETY: `PDFIUM_FFI_LOCK` is held by caller, `self.doc` is valid, and `idx_i32 < page_count`.
        let raw_page = unsafe { (self.lib.api.load_page)(self.doc.as_ptr(), idx_i32) };
        let page = NonNull::new(raw_page).ok_or(DocError::InvalidPageIndex {
            page_idx,
            page_count: self.page_count,
        })?;
        Ok(PageGuard {
            page,
            api: &self.lib.api,
        })
    }

    fn page_metrics_locked(api: &PdfiumApi, page: &PageGuard<'_>) -> PageMetrics {
        // SAFETY: `PDFIUM_FFI_LOCK` is held and `page.page` is a valid open `FPDF_PAGE`.
        let width_pt = unsafe { (api.get_page_width_f)(page.page.as_ptr()) };
        // SAFETY: `PDFIUM_FFI_LOCK` is held and `page.page` is a valid open `FPDF_PAGE`.
        let height_pt = unsafe { (api.get_page_height_f)(page.page.as_ptr()) };
        PageMetrics {
            width_pt: if width_pt.is_finite() && width_pt > 0.0 {
                width_pt
            } else {
                612.0
            },
            height_pt: if height_pt.is_finite() && height_pt > 0.0 {
                height_pt
            } else {
                792.0
            },
        }
    }
}

impl LoadedPdfDocument for PdfiumDocument {
    fn page_count(&self) -> u32 {
        self.page_count
    }

    fn page_metrics(&self, page_idx: u32) -> Result<PageMetrics, DocError> {
        let _ffi_guard = PDFIUM_FFI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let page = self.load_page_guard(page_idx)?;
        Ok(Self::page_metrics_locked(&self.lib.api, &page))
    }

    fn render_page(&self, page_idx: u32, zoom: f32) -> Result<RenderedPage, DocError> {
        let _ffi_guard = PDFIUM_FFI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let page = self.load_page_guard(page_idx)?;
        let metrics = Self::page_metrics_locked(&self.lib.api, &page);

        let clamped_zoom = if zoom.is_finite() {
            zoom.clamp(0.1, 8.0)
        } else {
            1.0
        };
        let width = ((metrics.width_pt * clamped_zoom).round() as u32).clamp(1, 8192);
        let height = ((metrics.height_pt * clamped_zoom).round() as u32).clamp(1, 8192);

        let width_i32 = c_int::try_from(width)
            .map_err(|_| DocError::InvalidNormRect("bitmap width overflow".to_string()))?;
        let height_i32 = c_int::try_from(height)
            .map_err(|_| DocError::InvalidNormRect("bitmap height overflow".to_string()))?;
        let stride_usize = (width as usize)
            .checked_mul(4)
            .ok_or_else(|| DocError::InvalidNormRect("bitmap stride overflow".to_string()))?;
        let stride_i32 = c_int::try_from(stride_usize)
            .map_err(|_| DocError::InvalidNormRect("bitmap stride overflow".to_string()))?;
        let byte_len = stride_usize
            .checked_mul(height as usize)
            .ok_or_else(|| DocError::InvalidNormRect("bitmap buffer overflow".to_string()))?;

        let mut buffer = vec![0u8; byte_len];

        {
            // SAFETY: `PDFIUM_FFI_LOCK` is held; `buffer` has `height * stride` writable bytes and
            // remains pinned in memory without reallocation until `BitmapGuard` drops at block end.
            let raw_bitmap = unsafe {
                (self.lib.api.bitmap_create_ex)(
                    width_i32,
                    height_i32,
                    FPDF_BITMAP_BGRA,
                    buffer.as_mut_ptr().cast::<c_void>(),
                    stride_i32,
                )
            };
            let bitmap = NonNull::new(raw_bitmap).ok_or_else(|| {
                DocError::InvalidPdf("FPDFBitmap_CreateEx returned null".to_string())
            })?;
            let bitmap_guard = BitmapGuard {
                bitmap,
                api: &self.lib.api,
            };

            // SAFETY: `PDFIUM_FFI_LOCK` is held and `bitmap_guard.bitmap` is valid with exact
            // dimensions `width_i32 x height_i32`.
            unsafe {
                (self.lib.api.bitmap_fill_rect)(
                    bitmap_guard.bitmap.as_ptr(),
                    0,
                    0,
                    width_i32,
                    height_i32,
                    0xFFFF_FFFF,
                );
            }

            // SAFETY: `PDFIUM_FFI_LOCK` is held, `bitmap_guard.bitmap` and `page.page` are valid,
            // and `buffer` stays alive and exclusively borrowed until `bitmap_guard` drops.
            unsafe {
                (self.lib.api.render_page_bitmap)(
                    bitmap_guard.bitmap.as_ptr(),
                    page.page.as_ptr(),
                    0,
                    0,
                    width_i32,
                    height_i32,
                    0,
                    FPDF_RENDER_ANNOT | FPDF_RENDER_LCD_TEXT,
                );
            }
        }

        // Convert PDFium native BGRA pixel layout into standard RGBA.
        for px in buffer.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
        }

        Ok(RenderedPage {
            width,
            height,
            rgba: Arc::from(buffer),
        })
    }

    fn extract_chars(&self, page_idx: u32) -> Result<Vec<CharBox>, DocError> {
        let _ffi_guard = PDFIUM_FFI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let page = self.load_page_guard(page_idx)?;
        let metrics = Self::page_metrics_locked(&self.lib.api, &page);

        // SAFETY: `PDFIUM_FFI_LOCK` is held and `page.page` is a valid open `FPDF_PAGE`.
        let raw_text = unsafe { (self.lib.api.text_load_page)(page.page.as_ptr()) };
        let text_page = NonNull::new(raw_text)
            .ok_or_else(|| DocError::InvalidPdf("FPDFText_LoadPage returned null".to_string()))?;
        let text_guard = TextPageGuard {
            text_page,
            api: &self.lib.api,
        };

        // SAFETY: `PDFIUM_FFI_LOCK` is held and `text_guard.text_page` is a valid `FPDF_TEXTPAGE`.
        let raw_count = unsafe { (self.lib.api.text_count_chars)(text_guard.text_page.as_ptr()) };
        if raw_count <= 0 {
            return Ok(Vec::new());
        }

        let mut chars: Vec<CharBox> = Vec::with_capacity(raw_count as usize);
        let mut emitted_idx = 0u32;

        for idx in 0..raw_count {
            // SAFETY: `PDFIUM_FFI_LOCK` is held, `text_guard.text_page` is valid, and `0 <= idx < raw_count`.
            let code =
                unsafe { (self.lib.api.text_get_unicode)(text_guard.text_page.as_ptr(), idx) };
            let Some(ch) = char::from_u32(code) else {
                continue;
            };
            if ch == '\0' || ch == '\r' {
                continue;
            }

            let mut left = 0.0f64;
            let mut right = 0.0f64;
            let mut bottom = 0.0f64;
            let mut top = 0.0f64;

            // SAFETY: `PDFIUM_FFI_LOCK` is held, `text_guard.text_page` is valid, `0 <= idx < raw_count`,
            // and all four output pointers refer to distinct stack `f64` variables.
            let ok = unsafe {
                (self.lib.api.text_get_char_box)(
                    text_guard.text_page.as_ptr(),
                    idx,
                    &mut left,
                    &mut right,
                    &mut bottom,
                    &mut top,
                )
            };

            let norm_rect = if ok != 0 {
                let l = (left as f32).clamp(0.0, metrics.width_pt);
                let r = (right as f32).clamp(0.0, metrics.width_pt);
                let b = (bottom as f32).clamp(0.0, metrics.height_pt);
                let t = (top as f32).clamp(0.0, metrics.height_pt);
                pdf_rect_to_norm(l, t, r, b, metrics.width_pt, metrics.height_pt)
            } else {
                None
            };

            let resolved_rect = match norm_rect {
                Some(rect) => rect,
                None if ch == ' ' => {
                    if let Some(prev) = chars.last() {
                        let prev_r: gloss_core::NormRect = prev.norm_rect;
                        let x = (prev_r.x + prev_r.width).min(0.995);
                        let w = (0.004f32).min(1.0 - x);
                        if w > 0.0 {
                            match gloss_core::NormRect::new(x, prev_r.y, w, prev_r.height) {
                                Ok(r) => r,
                                Err(_) => continue,
                            }
                        } else {
                            continue;
                        }
                    } else {
                        continue;
                    }
                }
                None => continue,
            };

            chars.push(CharBox {
                char_index: emitted_idx,
                ch,
                norm_rect: resolved_rect,
            });
            emitted_idx = emitted_idx.saturating_add(1);
        }

        Ok(chars)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_pdfium_library_returns_unavailable_error() {
        let missing = PathBuf::from("/nonexistent/path/to/libpdfium_missing_test.so");
        let res = PdfiumBackend::try_load_from_paths(&[missing]);
        assert!(matches!(res, Err(DocError::PdfiumUnavailable(_))));
    }

    #[test]
    fn candidate_paths_include_os_library_name() {
        let candidates = candidate_library_paths();
        let expected_name = os_pdfium_library_name();
        assert!(candidates
            .iter()
            .any(|p| p.file_name().and_then(|n| n.to_str()) == Some(expected_name)));
    }
}
