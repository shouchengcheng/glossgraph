//! Bounded-queue document worker pool with cooperative cancellation and tile caching.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crossbeam_channel::{bounded, unbounded, Receiver, Sender, TrySendError};
use gloss_core::{
    AnchorId, AnnotationStyle, DocumentFingerprint, DocumentFormat, DocumentId, MindMapInsertSpec,
    NormRect,
};

use crate::backend::{BackendKind, LoadedPdfDocument, PageMetrics, PdfEngine};
use crate::coords::{extract_text_selection, TextSelectionResult};
use crate::crop::{crop_rgba_raw, encode_and_persist_png_fast};
use crate::error::DocError;
use crate::fingerprint::{
    compute_file_fingerprint, find_relocated_file, import_document_to_vault, scan_vault_documents,
    title_from_path, DiscoveredDocument, ImportOutcome,
};
use crate::tile_cache::{RenderedTile, TileCache, TileKey, DEFAULT_TILE_CACHE_MAX_BYTES};

/// Bounded request queue capacity (`cap = 16`) providing backpressure during rapid scrolling.
pub const RENDER_QUEUE_CAPACITY: usize = 16;

/// Bounded queue capacity for the dedicated background PNG blob persistence worker.
pub const BLOB_PERSIST_QUEUE_CAPACITY: usize = 256;

const CROP_RENDER_ZOOM: f32 = 2.0;

/// Cooperative cancellation token attached to queued rendering tasks.
#[derive(Debug, Clone, Default)]
pub struct CancellationToken {
    cancelled: Arc<AtomicBool>,
}

impl CancellationToken {
    /// Creates an active (non-cancelled) token.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Marks this token as cancelled; all cloned handles observe cancellation immediately.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    /// Returns `true` if [`Self::cancel`] has been called on this token or a clone.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
}

/// Asynchronous requests submitted to [`DocWorkerPool`].
#[derive(Debug, Clone)]
pub enum DocRequest {
    OpenDocument {
        doc_id: Option<DocumentId>,
        path: PathBuf,
    },
    RenderPage {
        doc_id: DocumentId,
        page_idx: u32,
        zoom: f32,
        cancel: CancellationToken,
    },
    ExtractText {
        doc_id: DocumentId,
        page_idx: u32,
        selection_rect: NormRect,
        style: AnnotationStyle,
        mindmap: Option<MindMapInsertSpec>,
        now_ms: i64,
    },
    CropRegion {
        doc_id: DocumentId,
        page_idx: u32,
        norm_rect: NormRect,
        caption: String,
        note_markdown: String,
        mindmap: Option<MindMapInsertSpec>,
        now_ms: i64,
    },
    RecropRegionAnchor {
        doc_id: DocumentId,
        page_idx: u32,
        anchor_id: AnchorId,
        norm_rect: NormRect,
        now_ms: i64,
    },
    CloseDocument {
        doc_id: DocumentId,
    },
    RelocateScan {
        doc_id: DocumentId,
        search_dir: PathBuf,
        target: DocumentFingerprint,
    },
    ScanVaultFolder {
        vault_dir: PathBuf,
    },
    ImportDocumentsToVault {
        sources: Vec<PathBuf>,
        vault_dir: PathBuf,
    },
}

/// Asynchronous responses emitted by [`DocWorkerPool`].
#[derive(Debug, Clone)]
pub enum DocResponse {
    DocumentOpened {
        doc_id: Option<DocumentId>,
        path: PathBuf,
        title: String,
        format: DocumentFormat,
        page_count: u32,
        page_metrics: Vec<PageMetrics>,
        fingerprint: DocumentFingerprint,
        backend: BackendKind,
    },
    PageRendered {
        doc_id: DocumentId,
        page_idx: u32,
        zoom_thousandths: u32,
        width: u32,
        height: u32,
        rgba: Arc<[u8]>,
        cache_hit: bool,
    },
    TextExtracted {
        doc_id: DocumentId,
        page_idx: u32,
        style: AnnotationStyle,
        mindmap: Option<MindMapInsertSpec>,
        now_ms: i64,
        selection: TextSelectionResult,
    },
    RegionCropped {
        doc_id: DocumentId,
        page_idx: u32,
        norm_rect: NormRect,
        blob_hash: String,
        caption: String,
        note_markdown: String,
        mindmap: Option<MindMapInsertSpec>,
        now_ms: i64,
    },
    RegionAnchorRecropped {
        anchor_id: AnchorId,
        norm_rect: NormRect,
        blob_hash: String,
        now_ms: i64,
    },
    RelocateResult {
        doc_id: DocumentId,
        matched_path: Option<PathBuf>,
    },
    VaultFolderScanned {
        vault_dir: PathBuf,
        pdfs: Vec<DiscoveredDocument>,
    },
    DocumentsImported {
        vault_dir: PathBuf,
        imported: Vec<ImportOutcome>,
        errors: Vec<String>,
    },
    RequestFailed {
        context: String,
        error: String,
    },
}

struct WorkerEnvelope {
    req: DocRequest,
    epoch: u64,
}

enum BlobPersistMsg {
    Persist {
        hash: String,
        width: u32,
        height: u32,
        rgba: Arc<[u8]>,
    },
    Flush {
        ack_tx: Sender<()>,
    },
}

fn current_doc_epoch(doc_epochs: &Mutex<HashMap<DocumentId, u64>>, doc_id: DocumentId) -> u64 {
    doc_epochs
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&doc_id)
        .copied()
        .unwrap_or(0)
}

fn bump_doc_epoch(doc_epochs: &Mutex<HashMap<DocumentId, u64>>, doc_id: DocumentId) -> u64 {
    let mut guard = doc_epochs.lock().unwrap_or_else(|e| e.into_inner());
    let entry = guard.entry(doc_id).or_insert(0);
    *entry = entry.wrapping_add(1);
    *entry
}

/// Background document worker pool with bounded queue (`cap = 16`), cancellation, LRU tile cache,
/// and dedicated async PNG blob persistence worker.
pub struct DocWorkerPool {
    req_tx: Option<Sender<WorkerEnvelope>>,
    resp_rx: Receiver<DocResponse>,
    blob_tx: Option<Sender<BlobPersistMsg>>,
    tile_cache: Arc<Mutex<TileCache>>,
    doc_epochs: Arc<Mutex<HashMap<DocumentId, u64>>>,
    open_doc_count: Arc<AtomicUsize>,
    backend_kind: BackendKind,
    backend_status: String,
    worker_handle: Option<JoinHandle<()>>,
    blob_worker_handle: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for DocWorkerPool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DocWorkerPool")
            .field("backend_kind", &self.backend_kind)
            .field("backend_status", &self.backend_status)
            .field("open_doc_count", &self.open_document_count())
            .field("cache_len", &self.cache_len())
            .field("cache_bytes", &self.cache_bytes())
            .finish()
    }
}

impl DocWorkerPool {
    /// Spawns a document worker pool storing region crop PNGs in `blob_dir` with a 256 MB tile cache.
    #[must_use]
    pub fn new(blob_dir: impl Into<PathBuf>) -> Self {
        Self::with_max_cache_bytes(blob_dir, DEFAULT_TILE_CACHE_MAX_BYTES)
    }

    /// Spawns a document worker pool with an explicit LRU tile cache byte limit.
    #[must_use]
    pub fn with_max_cache_bytes(blob_dir: impl Into<PathBuf>, max_cache_bytes: usize) -> Self {
        Self::with_engine(blob_dir, max_cache_bytes, PdfEngine::new())
    }

    /// Spawns a document worker pool backed by a specific [`PdfEngine`].
    #[must_use]
    pub fn with_engine(
        blob_dir: impl Into<PathBuf>,
        max_cache_bytes: usize,
        engine: PdfEngine,
    ) -> Self {
        let blob_dir = blob_dir.into();
        let backend_kind = engine.backend_kind();
        let backend_status = engine.status_message().to_string();
        let tile_cache = Arc::new(Mutex::new(TileCache::new(max_cache_bytes)));
        let worker_cache = Arc::clone(&tile_cache);
        let doc_epochs = Arc::new(Mutex::new(HashMap::new()));
        let worker_epochs = Arc::clone(&doc_epochs);
        let open_doc_count = Arc::new(AtomicUsize::new(0));
        let worker_open_count = Arc::clone(&open_doc_count);

        let (req_tx, req_rx) = bounded::<WorkerEnvelope>(RENDER_QUEUE_CAPACITY);
        let (resp_tx, resp_rx) = unbounded::<DocResponse>();
        let (blob_tx, blob_rx) = bounded::<BlobPersistMsg>(BLOB_PERSIST_QUEUE_CAPACITY);
        let persist_blob_dir = blob_dir.clone();

        let worker_handle = thread::Builder::new()
            .name("gloss-doc-worker".to_string())
            .spawn(move || {
                run_worker_loop(
                    req_rx,
                    resp_tx,
                    engine,
                    worker_cache,
                    worker_epochs,
                    worker_open_count,
                    blob_dir,
                );
            })
            .expect("failed to spawn gloss-doc worker thread");

        let blob_worker_handle = thread::Builder::new()
            .name("gloss-doc-blob-persist".to_string())
            .spawn(move || {
                run_blob_persist_loop(blob_rx, persist_blob_dir);
            })
            .expect("failed to spawn gloss-doc blob persist thread");

        Self {
            req_tx: Some(req_tx),
            resp_rx,
            blob_tx: Some(blob_tx),
            tile_cache,
            doc_epochs,
            open_doc_count,
            backend_kind,
            backend_status,
            worker_handle: Some(worker_handle),
            blob_worker_handle: Some(blob_worker_handle),
        }
    }

    /// Non-blocking submission to the bounded request queue (`cap = 16`).
    ///
    /// Pre-cancelled [`DocRequest::RenderPage`] requests are dropped cleanly without occupying
    /// a queue slot. Submitting [`DocRequest::CloseDocument`] advances that document's epoch so
    /// any queued stale renders for the closed document are skipped cleanly.
    /// Returns [`DocError::QueueFull`] when the queue is at capacity.
    pub fn try_submit(&self, req: DocRequest) -> Result<(), DocError> {
        let (epoch, bumped_doc_id) = match &req {
            DocRequest::RenderPage { doc_id, cancel, .. } => {
                if cancel.is_cancelled() {
                    return Ok(());
                }
                (current_doc_epoch(&self.doc_epochs, *doc_id), None)
            }
            DocRequest::CloseDocument { doc_id } => {
                let next_epoch = bump_doc_epoch(&self.doc_epochs, *doc_id);
                (next_epoch, Some(*doc_id))
            }
            _ => (0, None),
        };

        let tx = self.req_tx.as_ref().ok_or(DocError::DocumentNotLoaded)?;
        match tx.try_send(WorkerEnvelope { req, epoch }) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => {
                if let Some(doc_id) = bumped_doc_id {
                    let mut guard = self.doc_epochs.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(entry) = guard.get_mut(&doc_id) {
                        *entry = entry.wrapping_sub(1);
                    }
                }
                Err(DocError::QueueFull)
            }
            Err(TrySendError::Disconnected(_)) => Err(DocError::DocumentNotLoaded),
        }
    }

    /// Non-blocking poll for the next completed [`DocResponse`].
    #[must_use]
    pub fn try_recv(&self) -> Option<DocResponse> {
        self.resp_rx.try_recv().ok()
    }

    /// Waits up to `timeout` for the next completed [`DocResponse`].
    #[must_use]
    pub fn recv_timeout(&self, timeout: Duration) -> Option<DocResponse> {
        self.resp_rx.recv_timeout(timeout).ok()
    }

    /// Returns the total heap bytes currently used by cached page tiles.
    #[must_use]
    pub fn cache_bytes(&self) -> usize {
        self.tile_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .current_bytes()
    }

    /// Returns the number of rendered page tiles currently stored in the LRU cache.
    #[must_use]
    pub fn cache_len(&self) -> usize {
        self.tile_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len()
    }

    /// Returns the number of currently open document parser instances retained in RAM.
    #[must_use]
    pub fn open_document_count(&self) -> usize {
        self.open_doc_count.load(Ordering::Acquire)
    }

    /// Returns the active [`BackendKind`] used by this worker pool.
    #[must_use]
    pub fn backend_kind(&self) -> BackendKind {
        self.backend_kind
    }

    /// Returns the diagnostic status message for the active backend.
    #[must_use]
    pub fn backend_status(&self) -> &str {
        &self.backend_status
    }

    /// Enqueues a raw cropped RGBA buffer for non-blocking background PNG encoding and atomic
    /// persistence to `<blob_dir>/<hash>.png`.
    ///
    /// Returns [`DocError::QueueFull`] if the bounded persistence queue is currently at capacity.
    pub fn persist_cropped_png_async(
        &self,
        hash: String,
        width: u32,
        height: u32,
        rgba: Arc<[u8]>,
    ) -> Result<(), DocError> {
        let tx = self.blob_tx.as_ref().ok_or(DocError::DocumentNotLoaded)?;
        match tx.try_send(BlobPersistMsg::Persist {
            hash,
            width,
            height,
            rgba,
        }) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Err(DocError::QueueFull),
            Err(TrySendError::Disconnected(_)) => Err(DocError::DocumentNotLoaded),
        }
    }

    /// Synchronously waits until all previously enqueued asynchronous PNG blob persistence jobs
    /// have completed and been atomically written to disk.
    pub fn flush_blobs(&self) -> Result<(), DocError> {
        let tx = self.blob_tx.as_ref().ok_or(DocError::DocumentNotLoaded)?;
        let (ack_tx, ack_rx) = bounded::<()>(1);
        tx.send(BlobPersistMsg::Flush { ack_tx })
            .map_err(|_| DocError::DocumentNotLoaded)?;
        ack_rx.recv().map_err(|_| DocError::DocumentNotLoaded)
    }
}

impl Drop for DocWorkerPool {
    fn drop(&mut self) {
        drop(self.req_tx.take());
        if let Some(handle) = self.worker_handle.take() {
            let _ = handle.join();
        }
        drop(self.blob_tx.take());
        if let Some(handle) = self.blob_worker_handle.take() {
            let _ = handle.join();
        }
    }
}

fn run_blob_persist_loop(rx: Receiver<BlobPersistMsg>, blob_dir: PathBuf) {
    while let Ok(msg) = rx.recv() {
        match msg {
            BlobPersistMsg::Persist {
                hash,
                width,
                height,
                rgba,
            } => {
                let _ = encode_and_persist_png_fast(&rgba, width, height, &hash, &blob_dir);
            }
            BlobPersistMsg::Flush { ack_tx } => {
                let _ = ack_tx.send(());
            }
        }
    }
}

fn zoom_to_thousandths(zoom: f32) -> u32 {
    let clamped = if zoom.is_finite() {
        zoom.clamp(0.05, 16.0)
    } else {
        1.0
    };
    (clamped * 1000.0).round().max(1.0) as u32
}

fn run_worker_loop(
    req_rx: Receiver<WorkerEnvelope>,
    resp_tx: Sender<DocResponse>,
    engine: PdfEngine,
    tile_cache: Arc<Mutex<TileCache>>,
    doc_epochs: Arc<Mutex<HashMap<DocumentId, u64>>>,
    open_doc_count: Arc<AtomicUsize>,
    blob_dir: PathBuf,
) {
    let mut open_docs: HashMap<DocumentId, Box<dyn LoadedPdfDocument>> = HashMap::new();

    while let Ok(WorkerEnvelope { req, epoch }) = req_rx.recv() {
        match req {
            DocRequest::OpenDocument { doc_id, path } => {
                let response =
                    match handle_open_document(doc_id, &path, &engine, &tile_cache, &mut open_docs)
                    {
                        Ok(resp) => {
                            open_doc_count.store(open_docs.len(), Ordering::Release);
                            resp
                        }
                        Err(err) => DocResponse::RequestFailed {
                            context: format!("open_document({})", path.display()),
                            error: err.to_string(),
                        },
                    };
                if resp_tx.send(response).is_err() {
                    break;
                }
            }
            DocRequest::RenderPage {
                doc_id,
                page_idx,
                zoom,
                cancel,
            } => {
                if cancel.is_cancelled() || current_doc_epoch(&doc_epochs, doc_id) != epoch {
                    continue;
                }
                if let Some(response) = handle_render_page(
                    doc_id,
                    page_idx,
                    zoom,
                    &cancel,
                    epoch,
                    &doc_epochs,
                    &tile_cache,
                    &open_docs,
                ) {
                    if resp_tx.send(response).is_err() {
                        break;
                    }
                }
            }
            DocRequest::ExtractText {
                doc_id,
                page_idx,
                selection_rect,
                style,
                mindmap,
                now_ms,
            } => {
                let response = match handle_extract_text(
                    doc_id,
                    page_idx,
                    selection_rect,
                    style,
                    mindmap,
                    now_ms,
                    &open_docs,
                ) {
                    Ok(resp) => resp,
                    Err(err) => DocResponse::RequestFailed {
                        context: format!("extract_text(doc={doc_id}, page={page_idx})"),
                        error: err.to_string(),
                    },
                };
                if resp_tx.send(response).is_err() {
                    break;
                }
            }
            DocRequest::CropRegion {
                doc_id,
                page_idx,
                norm_rect,
                caption,
                note_markdown,
                mindmap,
                now_ms,
            } => {
                let response = match handle_crop_region(
                    doc_id,
                    page_idx,
                    norm_rect,
                    caption,
                    note_markdown,
                    mindmap,
                    now_ms,
                    &tile_cache,
                    &open_docs,
                    &blob_dir,
                ) {
                    Ok(resp) => resp,
                    Err(err) => DocResponse::RequestFailed {
                        context: format!("crop_region(doc={doc_id}, page={page_idx})"),
                        error: err.to_string(),
                    },
                };
                if resp_tx.send(response).is_err() {
                    break;
                }
            }
            DocRequest::RecropRegionAnchor {
                doc_id,
                page_idx,
                anchor_id,
                norm_rect,
                now_ms,
            } => {
                let response = match handle_recrop_region_anchor(
                    doc_id,
                    page_idx,
                    anchor_id,
                    norm_rect,
                    now_ms,
                    &tile_cache,
                    &open_docs,
                    &blob_dir,
                ) {
                    Ok(resp) => resp,
                    Err(err) => DocResponse::RequestFailed {
                        context: format!(
                            "recrop_region_anchor(doc={doc_id}, page={page_idx}, anchor={anchor_id})"
                        ),
                        error: err.to_string(),
                    },
                };
                if resp_tx.send(response).is_err() {
                    break;
                }
            }
            DocRequest::CloseDocument { doc_id } => {
                // Immediately drop the backend parser instance to release document RAM
                // and evict every cached CPU tile belonging to this document.
                open_docs.remove(&doc_id);
                open_doc_count.store(open_docs.len(), Ordering::Release);
                tile_cache
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .evict_document(doc_id);
            }
            DocRequest::RelocateScan {
                doc_id,
                search_dir,
                target,
            } => {
                let response = match find_relocated_file(&search_dir, &target) {
                    Ok(matched_path) => DocResponse::RelocateResult {
                        doc_id,
                        matched_path,
                    },
                    Err(err) => DocResponse::RequestFailed {
                        context: format!("relocate_scan({})", search_dir.display()),
                        error: err.to_string(),
                    },
                };
                if resp_tx.send(response).is_err() {
                    break;
                }
            }
            DocRequest::ScanVaultFolder { vault_dir } => {
                let response = match scan_vault_documents(&vault_dir) {
                    Ok(pdfs) => DocResponse::VaultFolderScanned { vault_dir, pdfs },
                    Err(err) => DocResponse::RequestFailed {
                        context: format!("scan_vault_folder({})", vault_dir.display()),
                        error: err.to_string(),
                    },
                };
                if resp_tx.send(response).is_err() {
                    break;
                }
            }
            DocRequest::ImportDocumentsToVault { sources, vault_dir } => {
                let mut imported = Vec::new();
                let mut errors = Vec::new();
                for source in sources {
                    match import_document_to_vault(&source, &vault_dir) {
                        Ok(outcome) => imported.push(outcome),
                        Err(err) => errors.push(format!("{}: {err}", source.display())),
                    }
                }
                let response = DocResponse::DocumentsImported {
                    vault_dir,
                    imported,
                    errors,
                };
                if resp_tx.send(response).is_err() {
                    break;
                }
            }
        }
    }
}

fn handle_open_document(
    doc_id: Option<DocumentId>,
    path: &Path,
    engine: &PdfEngine,
    tile_cache: &Arc<Mutex<TileCache>>,
    open_docs: &mut HashMap<DocumentId, Box<dyn LoadedPdfDocument>>,
) -> Result<DocResponse, DocError> {
    let loaded = engine.open_file(path)?;
    let format = loaded.format();
    let page_count = loaded.page_count();
    if page_count == 0 {
        return Err(DocError::InvalidPdf(format!(
            "document '{}' contains 0 pages",
            path.display()
        )));
    }
    let mut page_metrics = Vec::with_capacity(page_count as usize);
    for page_idx in 0..page_count {
        page_metrics.push(loaded.page_metrics(page_idx)?);
    }

    let fingerprint = compute_file_fingerprint(path)?;
    let title = title_from_path(path);
    let resolved_id = doc_id.unwrap_or_default();

    tile_cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .invalidate_doc(resolved_id);
    open_docs.insert(resolved_id, loaded);

    Ok(DocResponse::DocumentOpened {
        doc_id: Some(resolved_id),
        path: path.to_path_buf(),
        title,
        format,
        page_count,
        page_metrics,
        fingerprint,
        backend: engine.backend_kind(),
    })
}

#[allow(clippy::too_many_arguments)]
fn handle_render_page(
    doc_id: DocumentId,
    page_idx: u32,
    zoom: f32,
    cancel: &CancellationToken,
    expected_epoch: u64,
    doc_epochs: &Mutex<HashMap<DocumentId, u64>>,
    tile_cache: &Arc<Mutex<TileCache>>,
    open_docs: &HashMap<DocumentId, Box<dyn LoadedPdfDocument>>,
) -> Option<DocResponse> {
    if cancel.is_cancelled() || current_doc_epoch(doc_epochs, doc_id) != expected_epoch {
        return None;
    }

    let zoom_thousandths = zoom_to_thousandths(zoom);
    let key = TileKey {
        doc_id,
        page_idx,
        zoom_thousandths,
    };

    if let Some(hit) = tile_cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)
    {
        return Some(DocResponse::PageRendered {
            doc_id,
            page_idx,
            zoom_thousandths,
            width: hit.width,
            height: hit.height,
            rgba: hit.rgba,
            cache_hit: true,
        });
    }

    let Some(doc) = open_docs.get(&doc_id) else {
        return Some(DocResponse::RequestFailed {
            context: format!("render_page(doc={doc_id}, page={page_idx})"),
            error: DocError::DocumentNotLoaded.to_string(),
        });
    };

    if cancel.is_cancelled() || current_doc_epoch(doc_epochs, doc_id) != expected_epoch {
        return None;
    }

    let rendered = match doc.render_page(page_idx, zoom) {
        Ok(r) => r,
        Err(err) => {
            return Some(DocResponse::RequestFailed {
                context: format!("render_page(doc={doc_id}, page={page_idx})"),
                error: err.to_string(),
            });
        }
    };

    if cancel.is_cancelled() || current_doc_epoch(doc_epochs, doc_id) != expected_epoch {
        return None;
    }

    let tile = RenderedTile {
        width: rendered.width,
        height: rendered.height,
        rgba: Arc::clone(&rendered.rgba),
    };
    tile_cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(key, tile);

    Some(DocResponse::PageRendered {
        doc_id,
        page_idx,
        zoom_thousandths,
        width: rendered.width,
        height: rendered.height,
        rgba: rendered.rgba,
        cache_hit: false,
    })
}

fn handle_extract_text(
    doc_id: DocumentId,
    page_idx: u32,
    selection_rect: NormRect,
    style: AnnotationStyle,
    mindmap: Option<MindMapInsertSpec>,
    now_ms: i64,
    open_docs: &HashMap<DocumentId, Box<dyn LoadedPdfDocument>>,
) -> Result<DocResponse, DocError> {
    let valid_rect = NormRect::new(
        selection_rect.x,
        selection_rect.y,
        selection_rect.width,
        selection_rect.height,
    )
    .map_err(|err| DocError::InvalidNormRect(err.to_string()))?;

    let doc = open_docs.get(&doc_id).ok_or(DocError::DocumentNotLoaded)?;
    let chars = doc.extract_chars(page_idx)?;
    let selection = extract_text_selection(&chars, valid_rect).ok_or_else(|| {
        DocError::InvalidNormRect("no characters matched selection rectangle".to_string())
    })?;

    Ok(DocResponse::TextExtracted {
        doc_id,
        page_idx,
        style,
        mindmap,
        now_ms,
        selection,
    })
}

fn crop_page_region_to_blob(
    doc_id: DocumentId,
    page_idx: u32,
    norm_rect: NormRect,
    tile_cache: &Arc<Mutex<TileCache>>,
    open_docs: &HashMap<DocumentId, Box<dyn LoadedPdfDocument>>,
    blob_dir: &Path,
) -> Result<(NormRect, String), DocError> {
    let valid_rect = NormRect::new(norm_rect.x, norm_rect.y, norm_rect.width, norm_rect.height)
        .map_err(|err| DocError::InvalidNormRect(err.to_string()))?;

    let doc = open_docs.get(&doc_id).ok_or(DocError::DocumentNotLoaded)?;

    let (width, height, rgba) = {
        let cached = tile_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_latest_for_page(doc_id, page_idx);
        if let Some(tile) = cached {
            (tile.width, tile.height, tile.rgba)
        } else {
            let rendered = doc.render_page(page_idx, CROP_RENDER_ZOOM)?;
            let key = TileKey {
                doc_id,
                page_idx,
                zoom_thousandths: zoom_to_thousandths(CROP_RENDER_ZOOM),
            };
            tile_cache.lock().unwrap_or_else(|e| e.into_inner()).insert(
                key,
                RenderedTile {
                    width: rendered.width,
                    height: rendered.height,
                    rgba: Arc::clone(&rendered.rgba),
                },
            );
            (rendered.width, rendered.height, rendered.rgba)
        }
    };

    let raw = crop_rgba_raw(&rgba, width, height, valid_rect)?;
    encode_and_persist_png_fast(&raw.rgba, raw.width, raw.height, &raw.hash, blob_dir)?;
    Ok((valid_rect, raw.hash))
}

#[allow(clippy::too_many_arguments)]
fn handle_crop_region(
    doc_id: DocumentId,
    page_idx: u32,
    norm_rect: NormRect,
    caption: String,
    note_markdown: String,
    mindmap: Option<MindMapInsertSpec>,
    now_ms: i64,
    tile_cache: &Arc<Mutex<TileCache>>,
    open_docs: &HashMap<DocumentId, Box<dyn LoadedPdfDocument>>,
    blob_dir: &Path,
) -> Result<DocResponse, DocError> {
    let (valid_rect, blob_hash) =
        crop_page_region_to_blob(doc_id, page_idx, norm_rect, tile_cache, open_docs, blob_dir)?;

    Ok(DocResponse::RegionCropped {
        doc_id,
        page_idx,
        norm_rect: valid_rect,
        blob_hash,
        caption,
        note_markdown,
        mindmap,
        now_ms,
    })
}

#[allow(clippy::too_many_arguments)]
fn handle_recrop_region_anchor(
    doc_id: DocumentId,
    page_idx: u32,
    anchor_id: AnchorId,
    norm_rect: NormRect,
    now_ms: i64,
    tile_cache: &Arc<Mutex<TileCache>>,
    open_docs: &HashMap<DocumentId, Box<dyn LoadedPdfDocument>>,
    blob_dir: &Path,
) -> Result<DocResponse, DocError> {
    let (valid_rect, blob_hash) =
        crop_page_region_to_blob(doc_id, page_idx, norm_rect, tile_cache, open_docs, blob_dir)?;

    Ok(DocResponse::RegionAnchorRecropped {
        anchor_id,
        norm_rect: valid_rect,
        blob_hash,
        now_ms,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::mpsc;

    use gloss_core::{AnnotationColor, NormRect};

    use crate::backend::{create_minimal_test_pdf, PageMetrics, PdfBackend, RenderedPage};
    use crate::coords::CharBox;
    use crate::crop::load_blob_rgba;

    fn temp_test_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "gloss-doc-{tag}-{}-{}",
            std::process::id(),
            DocumentId::new()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    struct BlockingMockBackend {
        started_tx: mpsc::Sender<()>,
        release_rx: Mutex<Option<mpsc::Receiver<()>>>,
    }

    impl PdfBackend for BlockingMockBackend {
        fn kind(&self) -> BackendKind {
            BackendKind::Hayro
        }

        fn open_file(&self, _path: &Path) -> Result<Box<dyn LoadedPdfDocument>, DocError> {
            let _ = self.started_tx.send(());
            if let Some(rx) = self.release_rx.lock().unwrap().take() {
                let _ = rx.recv_timeout(Duration::from_secs(5));
            }
            Ok(Box::new(MockDoc))
        }
    }

    struct MockDoc;
    impl LoadedPdfDocument for MockDoc {
        fn page_count(&self) -> u32 {
            1
        }
        fn page_metrics(&self, _page_idx: u32) -> Result<PageMetrics, DocError> {
            Ok(PageMetrics {
                width_pt: 100.0,
                height_pt: 100.0,
            })
        }
        fn render_page(&self, _page_idx: u32, _zoom: f32) -> Result<RenderedPage, DocError> {
            Ok(RenderedPage {
                width: 100,
                height: 100,
                rgba: Arc::from(vec![255u8; 100 * 100 * 4]),
            })
        }
        fn extract_chars(&self, _page_idx: u32) -> Result<Vec<CharBox>, DocError> {
            Ok(Vec::new())
        }
    }

    #[test]
    fn worker_drops_precancelled_and_enforces_bounded_queue_capacity_16() {
        let dir = temp_test_dir("worker-cap");
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let mock = BlockingMockBackend {
            started_tx,
            release_rx: Mutex::new(Some(release_rx)),
        };
        let engine = PdfEngine::with_backend(Box::new(mock), "blocking mock");
        let pool = DocWorkerPool::with_engine(&dir, DEFAULT_TILE_CACHE_MAX_BYTES, engine);

        let dummy_pdf = dir.join("dummy.pdf");
        fs::write(&dummy_pdf, create_minimal_test_pdf(&["Mock page"])).unwrap();

        let doc_id = DocumentId::new();
        // Job 0 blocks the worker inside open_file
        pool.try_submit(DocRequest::OpenDocument {
            doc_id: Some(doc_id),
            path: dummy_pdf,
        })
        .unwrap();
        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();

        // Pre-cancelled requests are dropped cleanly without taking queue slots
        for _ in 0..5 {
            let cancel = CancellationToken::new();
            cancel.cancel();
            pool.try_submit(DocRequest::RenderPage {
                doc_id,
                page_idx: 0,
                zoom: 1.0,
                cancel,
            })
            .unwrap();
        }

        // Fill all 16 bounded queue slots
        let mut active_tokens = Vec::new();
        for _ in 0..RENDER_QUEUE_CAPACITY {
            let cancel = CancellationToken::new();
            pool.try_submit(DocRequest::RenderPage {
                doc_id,
                page_idx: 0,
                zoom: 1.0,
                cancel: cancel.clone(),
            })
            .unwrap();
            active_tokens.push(cancel);
        }

        // 17th submission must fail with QueueFull
        let overflow_cancel = CancellationToken::new();
        let overflow_res = pool.try_submit(DocRequest::RenderPage {
            doc_id,
            page_idx: 0,
            zoom: 1.0,
            cancel: overflow_cancel,
        });
        assert!(matches!(overflow_res, Err(DocError::QueueFull)));

        // Cancel all 16 queued requests before unblocking worker
        for token in active_tokens {
            token.cancel();
        }
        let _ = release_tx.send(());

        // Expect DocumentOpened, and ZERO PageRendered messages for cancelled tokens
        let first = pool.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(matches!(first, DocResponse::DocumentOpened { .. }));
        assert!(pool.recv_timeout(Duration::from_millis(100)).is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn worker_end_to_end_open_render_extract_crop_and_relocate() {
        let dir = temp_test_dir("worker-e2e");
        let blob_dir = dir.join("blobs");
        let docs_dir = dir.join("docs");
        fs::create_dir_all(&docs_dir).unwrap();

        let pdf_path = docs_dir.join("paper.pdf");
        let pdf_bytes = create_minimal_test_pdf(&["GlossGraph Research\nSecond line"]);
        fs::write(&pdf_path, &pdf_bytes).unwrap();

        let pool = DocWorkerPool::new(&blob_dir);
        assert_eq!(pool.backend_kind(), BackendKind::Hayro);
        assert_eq!(pool.backend_status(), "纯 Rust Hayro 引擎");

        let doc_id = DocumentId::new();
        pool.try_submit(DocRequest::OpenDocument {
            doc_id: Some(doc_id),
            path: pdf_path.clone(),
        })
        .unwrap();

        let opened = pool.recv_timeout(Duration::from_secs(2)).unwrap();
        let fp = match opened {
            DocResponse::DocumentOpened {
                doc_id: opened_id,
                title,
                format,
                page_count,
                page_metrics,
                fingerprint,
                backend,
                ..
            } => {
                assert_eq!(opened_id, Some(doc_id));
                assert_eq!(title, "paper");
                assert_eq!(format, DocumentFormat::Pdf);
                assert_eq!(page_count, 1);
                assert_eq!(page_metrics.len(), 1);
                assert!((page_metrics[0].width_pt - 612.0).abs() < 1e-3);
                assert!((page_metrics[0].height_pt - 792.0).abs() < 1e-3);
                assert_eq!(backend, BackendKind::Hayro);
                fingerprint
            }
            other => panic!("unexpected response: {other:?}"),
        };

        // Pre-cancelled render emits nothing
        let pre_cancel = CancellationToken::new();
        pre_cancel.cancel();
        pool.try_submit(DocRequest::RenderPage {
            doc_id,
            page_idx: 0,
            zoom: 1.0,
            cancel: pre_cancel,
        })
        .unwrap();
        assert!(pool.recv_timeout(Duration::from_millis(60)).is_none());

        // First render -> cache miss, populates LRU cache
        pool.try_submit(DocRequest::RenderPage {
            doc_id,
            page_idx: 0,
            zoom: 1.0,
            cancel: CancellationToken::new(),
        })
        .unwrap();
        match pool.recv_timeout(Duration::from_secs(2)).unwrap() {
            DocResponse::PageRendered {
                cache_hit,
                width,
                height,
                rgba,
                zoom_thousandths,
                ..
            } => {
                assert!(!cache_hit);
                assert_eq!(zoom_thousandths, 1000);
                assert_eq!(width, 612);
                assert_eq!(height, 792);
                assert_eq!(rgba.len(), 612 * 792 * 4);
            }
            other => panic!("unexpected response: {other:?}"),
        }
        assert!(pool.cache_bytes() > 0);

        // Second render -> cache hit
        pool.try_submit(DocRequest::RenderPage {
            doc_id,
            page_idx: 0,
            zoom: 1.0,
            cancel: CancellationToken::new(),
        })
        .unwrap();
        match pool.recv_timeout(Duration::from_secs(2)).unwrap() {
            DocResponse::PageRendered { cache_hit, .. } => assert!(cache_hit),
            other => panic!("unexpected response: {other:?}"),
        }

        // ExtractText
        pool.try_submit(DocRequest::ExtractText {
            doc_id,
            page_idx: 0,
            selection_rect: NormRect::new(0.05, 0.03, 0.6, 0.12).unwrap(),
            style: AnnotationStyle::Highlight {
                color: AnnotationColor::Yellow,
            },
            mindmap: None,
            now_ms: 42,
        })
        .unwrap();
        match pool.recv_timeout(Duration::from_secs(2)).unwrap() {
            DocResponse::TextExtracted { selection, .. } => {
                assert_eq!(selection.text, "GlossGraph Research\nSecond line");
                assert_eq!(selection.quads.len(), 2);
            }
            other => panic!("unexpected response: {other:?}"),
        }

        // CropRegion
        pool.try_submit(DocRequest::CropRegion {
            doc_id,
            page_idx: 0,
            norm_rect: NormRect::new(0.1, 0.04, 0.3, 0.08).unwrap(),
            caption: "Title crop".to_string(),
            note_markdown: "Note".to_string(),
            mindmap: None,
            now_ms: 99,
        })
        .unwrap();
        match pool.recv_timeout(Duration::from_secs(2)).unwrap() {
            DocResponse::RegionCropped { blob_hash, .. } => {
                let (cw, ch, rgba) = load_blob_rgba(&blob_dir, &blob_hash).unwrap();
                assert!(cw > 0 && ch > 0);
                assert_eq!(rgba.len(), (cw * ch * 4) as usize);
            }
            other => panic!("unexpected response: {other:?}"),
        }

        // RelocateScan
        let moved_path = docs_dir.join("moved_paper.pdf");
        fs::rename(&pdf_path, &moved_path).unwrap();
        pool.try_submit(DocRequest::RelocateScan {
            doc_id,
            search_dir: dir.clone(),
            target: fp,
        })
        .unwrap();
        match pool.recv_timeout(Duration::from_secs(2)).unwrap() {
            DocResponse::RelocateResult { matched_path, .. } => {
                assert_eq!(matched_path, Some(moved_path));
            }
            other => panic!("unexpected response: {other:?}"),
        }

        drop(pool);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn worker_recrop_region_anchor_and_close_document_evicts_cache() {
        let dir = temp_test_dir("worker-recrop-close");
        let blob_dir = dir.join("blobs");
        let docs_dir = dir.join("docs");
        fs::create_dir_all(&docs_dir).unwrap();

        let pdf_path = docs_dir.join("recrop.pdf");
        fs::write(
            &pdf_path,
            create_minimal_test_pdf(&["GlossGraph Recrop Test\nMore text below"]),
        )
        .unwrap();

        let pool = DocWorkerPool::new(&blob_dir);
        let doc_id = DocumentId::new();

        pool.try_submit(DocRequest::OpenDocument {
            doc_id: Some(doc_id),
            path: pdf_path,
        })
        .unwrap();
        assert!(matches!(
            pool.recv_timeout(Duration::from_secs(2)),
            Some(DocResponse::DocumentOpened { .. })
        ));

        // Render page to populate tile cache for doc_id
        pool.try_submit(DocRequest::RenderPage {
            doc_id,
            page_idx: 0,
            zoom: 1.0,
            cancel: CancellationToken::new(),
        })
        .unwrap();
        assert!(matches!(
            pool.recv_timeout(Duration::from_secs(2)),
            Some(DocResponse::PageRendered {
                cache_hit: false,
                ..
            })
        ));
        assert!(pool.cache_bytes() > 0);

        // Initial crop
        let initial_rect = NormRect::new(0.05, 0.03, 0.25, 0.06).unwrap();
        pool.try_submit(DocRequest::CropRegion {
            doc_id,
            page_idx: 0,
            norm_rect: initial_rect,
            caption: "Initial".to_string(),
            note_markdown: String::new(),
            mindmap: None,
            now_ms: 100,
        })
        .unwrap();
        let initial_hash = match pool.recv_timeout(Duration::from_secs(2)).unwrap() {
            DocResponse::RegionCropped { blob_hash, .. } => blob_hash,
            other => panic!("unexpected response: {other:?}"),
        };

        // RecropRegionAnchor with adjusted norm_rect
        let anchor_id = AnchorId::new();
        let adjusted_rect = NormRect::new(0.05, 0.03, 0.55, 0.14).unwrap();
        pool.try_submit(DocRequest::RecropRegionAnchor {
            doc_id,
            page_idx: 0,
            anchor_id,
            norm_rect: adjusted_rect,
            now_ms: 250,
        })
        .unwrap();
        match pool.recv_timeout(Duration::from_secs(2)).unwrap() {
            DocResponse::RegionAnchorRecropped {
                anchor_id: resp_anchor_id,
                norm_rect: resp_rect,
                blob_hash: new_hash,
                now_ms,
            } => {
                assert_eq!(resp_anchor_id, anchor_id);
                assert_eq!(resp_rect, adjusted_rect);
                assert_eq!(now_ms, 250);
                assert_ne!(new_hash, initial_hash);

                let (w, h, rgba) = load_blob_rgba(&blob_dir, &new_hash).unwrap();
                assert!(w > 0 && h > 0);
                assert_eq!(rgba.len(), (w * h * 4) as usize);
            }
            other => panic!("unexpected response: {other:?}"),
        }

        // CloseDocument unloads open_docs entry and evicts cached tiles for doc_id
        pool.try_submit(DocRequest::CloseDocument { doc_id })
            .unwrap();

        // Subsequent RenderPage acts as a barrier and proves doc_id was removed from open_docs
        pool.try_submit(DocRequest::RenderPage {
            doc_id,
            page_idx: 0,
            zoom: 1.0,
            cancel: CancellationToken::new(),
        })
        .unwrap();
        match pool.recv_timeout(Duration::from_secs(2)).unwrap() {
            DocResponse::RequestFailed { error, .. } => {
                assert!(
                    error.contains("not loaded"),
                    "expected DocumentNotLoaded error, got: {error}"
                );
            }
            other => panic!("expected RequestFailed after CloseDocument, got: {other:?}"),
        }
        assert_eq!(pool.cache_bytes(), 0);

        drop(pool);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn worker_scan_vault_folder_emits_discovered_pdfs_and_handles_missing_dir() {
        let dir = temp_test_dir("worker-vault-scan");
        let blob_dir = dir.join(".glossgraph").join("blobs");
        let trash_dir = dir.join(".glossgraph").join("trash");
        let nested_dir = dir.join("papers").join("2026");

        fs::create_dir_all(&blob_dir).unwrap();
        fs::create_dir_all(&trash_dir).unwrap();
        fs::create_dir_all(&nested_dir).unwrap();

        let root_pdf = dir.join("intro.pdf");
        let nested_pdf = nested_dir.join("survey.pdf");
        let trashed_pdf = trash_dir.join("deleted.pdf");

        fs::write(&root_pdf, create_minimal_test_pdf(&["Intro"])).unwrap();
        fs::write(&nested_pdf, create_minimal_test_pdf(&["Survey"])).unwrap();
        fs::write(&trashed_pdf, create_minimal_test_pdf(&["Deleted"])).unwrap();

        let pool = DocWorkerPool::new(&blob_dir);

        pool.try_submit(DocRequest::ScanVaultFolder {
            vault_dir: dir.clone(),
        })
        .unwrap();

        match pool.recv_timeout(Duration::from_secs(2)).unwrap() {
            DocResponse::VaultFolderScanned { vault_dir, pdfs } => {
                assert_eq!(vault_dir, dir);
                let rels: Vec<&str> = pdfs.iter().map(|p| p.relative_path.as_str()).collect();
                assert_eq!(rels, vec!["intro.pdf", "papers/2026/survey.pdf"]);
                assert_eq!(pdfs[0].title, "intro");
                assert_eq!(pdfs[1].title, "survey");
                assert_eq!(
                    pdfs[1].fingerprint,
                    compute_file_fingerprint(&nested_pdf).unwrap()
                );
            }
            other => panic!("expected VaultFolderScanned, got: {other:?}"),
        }

        // Missing directory emits RequestFailed
        let missing_dir = dir.join("does_not_exist");
        pool.try_submit(DocRequest::ScanVaultFolder {
            vault_dir: missing_dir,
        })
        .unwrap();
        match pool.recv_timeout(Duration::from_secs(2)).unwrap() {
            DocResponse::RequestFailed { context, .. } => {
                assert!(context.contains("scan_vault_folder"));
            }
            other => panic!("expected RequestFailed for missing dir, got: {other:?}"),
        }

        drop(pool);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn close_document_destroys_backend_and_evicts_all_cpu_tiles() {
        let dir = temp_test_dir("close-destroy-evict");
        let blob_dir = dir.join("blobs");
        let docs_dir = dir.join("docs");
        fs::create_dir_all(&docs_dir).unwrap();

        let pdf_path = docs_dir.join("paper.pdf");
        fs::write(&pdf_path, create_minimal_test_pdf(&["Page 1", "Page 2"])).unwrap();

        // 1. Real Hayro PDF backend: open -> render -> close -> verify 0 tiles & DocumentNotLoaded.
        let pool = DocWorkerPool::new(&blob_dir);
        let doc_id = DocumentId::new();

        pool.try_submit(DocRequest::OpenDocument {
            doc_id: Some(doc_id),
            path: pdf_path.clone(),
        })
        .unwrap();
        assert!(matches!(
            pool.recv_timeout(Duration::from_secs(2)),
            Some(DocResponse::DocumentOpened { .. })
        ));
        assert_eq!(pool.open_document_count(), 1);

        pool.try_submit(DocRequest::RenderPage {
            doc_id,
            page_idx: 0,
            zoom: 1.0,
            cancel: CancellationToken::new(),
        })
        .unwrap();
        assert!(matches!(
            pool.recv_timeout(Duration::from_secs(2)),
            Some(DocResponse::PageRendered {
                cache_hit: false,
                ..
            })
        ));
        assert!(pool.cache_bytes() > 0);
        assert_eq!(pool.cache_len(), 1);

        // CloseDocument must immediately drop the backend parser instance and evict all CPU tiles.
        pool.try_submit(DocRequest::CloseDocument { doc_id })
            .unwrap();

        // Subsequent RenderPage acts as a barrier and must fail with DocumentNotLoaded.
        pool.try_submit(DocRequest::RenderPage {
            doc_id,
            page_idx: 0,
            zoom: 1.0,
            cancel: CancellationToken::new(),
        })
        .unwrap();
        match pool.recv_timeout(Duration::from_secs(2)).unwrap() {
            DocResponse::RequestFailed { error, .. } => {
                assert!(
                    error.contains("not loaded"),
                    "expected DocumentNotLoaded error after CloseDocument, got: {error}"
                );
            }
            other => panic!("expected RequestFailed after CloseDocument, got: {other:?}"),
        }
        assert_eq!(pool.cache_bytes(), 0);
        assert_eq!(pool.cache_len(), 0);
        assert_eq!(pool.open_document_count(), 0);
        drop(pool);

        // 2. Drop-tracking mock backend: prove LoadedPdfDocument::drop is invoked and queued
        //    stale RenderPage jobs submitted before CloseDocument are skipped cleanly.
        struct DropTrackingDoc {
            dropped: Arc<AtomicBool>,
            render_calls: Arc<AtomicUsize>,
        }
        impl Drop for DropTrackingDoc {
            fn drop(&mut self) {
                self.dropped.store(true, Ordering::Release);
            }
        }
        impl LoadedPdfDocument for DropTrackingDoc {
            fn page_count(&self) -> u32 {
                2
            }
            fn page_metrics(&self, _page_idx: u32) -> Result<PageMetrics, DocError> {
                Ok(PageMetrics {
                    width_pt: 100.0,
                    height_pt: 100.0,
                })
            }
            fn render_page(&self, _page_idx: u32, _zoom: f32) -> Result<RenderedPage, DocError> {
                self.render_calls.fetch_add(1, Ordering::AcqRel);
                Ok(RenderedPage {
                    width: 64,
                    height: 64,
                    rgba: Arc::from(vec![0xAAu8; 64 * 64 * 4]),
                })
            }
            fn extract_chars(&self, _page_idx: u32) -> Result<Vec<CharBox>, DocError> {
                Ok(Vec::new())
            }
        }
        struct DropTrackingBackend {
            started_tx: mpsc::Sender<()>,
            release_rx: Mutex<Option<mpsc::Receiver<()>>>,
            dropped: Arc<AtomicBool>,
            render_calls: Arc<AtomicUsize>,
        }
        impl PdfBackend for DropTrackingBackend {
            fn kind(&self) -> BackendKind {
                BackendKind::Hayro
            }
            fn open_file(&self, _path: &Path) -> Result<Box<dyn LoadedPdfDocument>, DocError> {
                let _ = self.started_tx.send(());
                if let Some(rx) = self.release_rx.lock().unwrap().take() {
                    let _ = rx.recv_timeout(Duration::from_secs(5));
                }
                Ok(Box::new(DropTrackingDoc {
                    dropped: Arc::clone(&self.dropped),
                    render_calls: Arc::clone(&self.render_calls),
                }))
            }
        }

        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let dropped = Arc::new(AtomicBool::new(false));
        let render_calls = Arc::new(AtomicUsize::new(0));
        let engine = PdfEngine::with_backend(
            Box::new(DropTrackingBackend {
                started_tx,
                release_rx: Mutex::new(Some(release_rx)),
                dropped: Arc::clone(&dropped),
                render_calls: Arc::clone(&render_calls),
            }),
            "drop-tracking mock",
        );
        let mock_pool = DocWorkerPool::with_engine(&blob_dir, DEFAULT_TILE_CACHE_MAX_BYTES, engine);
        let mock_doc_id = DocumentId::new();

        mock_pool
            .try_submit(DocRequest::OpenDocument {
                doc_id: Some(mock_doc_id),
                path: pdf_path,
            })
            .unwrap();
        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();

        // Queue a stale RenderPage behind OpenDocument, then queue CloseDocument before unblocking.
        mock_pool
            .try_submit(DocRequest::RenderPage {
                doc_id: mock_doc_id,
                page_idx: 0,
                zoom: 1.0,
                cancel: CancellationToken::new(),
            })
            .unwrap();
        mock_pool
            .try_submit(DocRequest::CloseDocument {
                doc_id: mock_doc_id,
            })
            .unwrap();
        mock_pool
            .try_submit(DocRequest::RenderPage {
                doc_id: mock_doc_id,
                page_idx: 0,
                zoom: 1.0,
                cancel: CancellationToken::new(),
            })
            .unwrap();
        let _ = release_tx.send(());

        assert!(matches!(
            mock_pool.recv_timeout(Duration::from_secs(2)),
            Some(DocResponse::DocumentOpened { .. })
        ));
        // The stale RenderPage queued before CloseDocument is skipped (no PageRendered emitted);
        // the next response is the post-CloseDocument RenderPage failing with DocumentNotLoaded.
        match mock_pool.recv_timeout(Duration::from_secs(2)).unwrap() {
            DocResponse::RequestFailed { error, .. } => {
                assert!(error.contains("not loaded"), "unexpected error: {error}");
            }
            other => panic!("expected RequestFailed after CloseDocument, got: {other:?}"),
        }
        assert!(
            dropped.load(Ordering::Acquire),
            "CloseDocument must drop LoadedPdfDocument backend instance immediately"
        );
        assert_eq!(
            render_calls.load(Ordering::Acquire),
            0,
            "stale RenderPage queued before CloseDocument must be skipped without rendering"
        );
        assert_eq!(mock_pool.cache_bytes(), 0);
        assert_eq!(mock_pool.cache_len(), 0);
        assert_eq!(mock_pool.open_document_count(), 0);

        drop(mock_pool);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn doc_worker_pool_persist_cropped_png_async_and_flush_blobs_writes_to_disk() {
        let dir = temp_test_dir("worker-async-blob-persist");
        let blob_dir = dir.join("blobs");
        let pool = DocWorkerPool::new(&blob_dir);

        // Create two distinct synthetic RGBA crops.
        let w = 64u32;
        let h = 64u32;
        let mut buf1 = vec![0u8; (w * h * 4) as usize];
        for (i, chunk) in buf1.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            chunk[0] = (i & 0xFF) as u8;
            chunk[1] = ((i >> 4) & 0xFF) as u8;
            chunk[2] = 180;
            chunk[3] = 255;
        }
        let raw1 = crop_rgba_raw(&buf1, w, h, NormRect::new(0.0, 0.0, 0.5, 0.5).unwrap()).unwrap();

        let buf2 = vec![99u8; (w * h * 4) as usize];
        let raw2 =
            crop_rgba_raw(&buf2, w, h, NormRect::new(0.25, 0.25, 0.5, 0.5).unwrap()).unwrap();
        assert_ne!(raw1.hash, raw2.hash);

        // 1. Enqueue raw1 and verify flush_blobs() waits until PNG is persisted and decodable.
        pool.persist_cropped_png_async(
            raw1.hash.clone(),
            raw1.width,
            raw1.height,
            Arc::from(raw1.rgba.clone()),
        )
        .unwrap();
        pool.flush_blobs().unwrap();

        let (dec_w1, dec_h1, dec_rgba1) = load_blob_rgba(&blob_dir, &raw1.hash).unwrap();
        assert_eq!((dec_w1, dec_h1), (raw1.width, raw1.height));
        assert_eq!(dec_rgba1, raw1.rgba);

        // 2. Enqueue raw2 and drop pool WITHOUT calling flush_blobs(); Drop must drain the queue.
        pool.persist_cropped_png_async(
            raw2.hash.clone(),
            raw2.width,
            raw2.height,
            Arc::from(raw2.rgba.clone()),
        )
        .unwrap();
        drop(pool);

        let (dec_w2, dec_h2, dec_rgba2) = load_blob_rgba(&blob_dir, &raw2.hash).unwrap();
        assert_eq!((dec_w2, dec_h2), (raw2.width, raw2.height));
        assert_eq!(dec_rgba2, raw2.rgba);

        let _ = fs::remove_dir_all(&dir);
    }
}
