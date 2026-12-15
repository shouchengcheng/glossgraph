//! Headless-testable application controller orchestrating core state, graph indices, storage, and doc workers.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::error::Error;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use gloss_core::{
    AnchorId, AnchorPayload, CardId, Command, CoreError, DocumentFingerprint, DocumentFormat,
    DocumentId, DomainEvent, MindMapInsertSpec, MindMapNodeId, NormRect, WorkspaceState,
};
use gloss_doc::{
    compute_file_fingerprint, load_blob_rgba_downsampled, ActiveRenderWindow, CancellationToken,
    DocError, DocRequest, DocResponse, DocWorkerPool, ImportOutcome, PageMetrics, RenderPass,
    RenderPriority, MINDMAP_BLOB_MAX_WIDTH, PASS1_PREVIEW_SCALE, PREFETCH_P2_PREVIEW_SCALE,
};
use gloss_graph::{
    compute_forest_layout_with_sizes, suggest_child_position_with_sizes, ForestIndex, LayoutConfig,
    LinkIndex, NodeSize,
};
use gloss_storage::{StorageEngine, StorageError, StorageWriterHandle, DEFAULT_DEBOUNCE_MS};
use gloss_ui::{
    compute_mindmap_node_total_size, CardRegionTexture, PageRenderPlanItem, PageTextureView,
    ReaderRenderPriority, RegionPreview, UiIntent, UiViewModel,
};

/// Unified error type returned by [`AppController`] and [`crate::GlossDesktopApp`].
#[derive(Debug)]
pub enum AppError {
    Core(CoreError),
    Storage(StorageError),
    Doc(DocError),
    Io(std::io::Error),
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Core(err) => write!(f, "core error: {err}"),
            Self::Storage(err) => write!(f, "storage error: {err}"),
            Self::Doc(err) => write!(f, "document error: {err}"),
            Self::Io(err) => write!(f, "I/O error: {err}"),
        }
    }
}

impl Error for AppError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Core(err) => Some(err),
            Self::Storage(err) => Some(err),
            Self::Doc(err) => Some(err),
            Self::Io(err) => Some(err),
        }
    }
}

impl From<CoreError> for AppError {
    fn from(err: CoreError) -> Self {
        Self::Core(err)
    }
}

impl From<StorageError> for AppError {
    fn from(err: StorageError) -> Self {
        Self::Storage(err)
    }
}

impl From<DocError> for AppError {
    fn from(err: DocError) -> Self {
        Self::Doc(err)
    }
}

impl From<std::io::Error> for AppError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err)
    }
}

/// Newly rasterized PDF page RGBA bitmap waiting for GPU texture upload on the UI thread.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingTextureUpdate {
    pub doc_id: DocumentId,
    pub page_idx: u32,
    pub zoom_thousandths: u32,
    pub width: u32,
    pub height: u32,
    pub rgba: std::sync::Arc<[u8]>,
    pub pass: RenderPass,
    pub sub_rect: Option<NormRect>,
}

/// Newly cropped or decoded region RGBA bitmap waiting for GPU texture upload on the UI thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingRegionTexture {
    pub blob_hash: String,
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<[u8]>,
}

const DOC_MIN_ZOOM: f32 = 0.1;

#[derive(Debug, Clone)]
struct InflightPageRender {
    doc_id: DocumentId,
    base_scale_t: u32,
    zoom_thousandths: u32,
    pass: RenderPass,
    sub_rect: Option<NormRect>,
    submit_vp_gen: u64,
    cancel: CancellationToken,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct RenderedPageRecord {
    base_scale_t: u32,
    zoom_thousandths: u32,
    pass: RenderPass,
    sub_rect: Option<NormRect>,
}

type BlobLoadResult = (String, Result<(u32, u32, Vec<u8>), String>);
type CachedPageRgba = (u32, u32, Arc<[u8]>);

struct BlobLoaderWorker {
    req_tx: Option<Sender<String>>,
    resp_rx: Receiver<BlobLoadResult>,
    join_handle: Option<JoinHandle<()>>,
}

impl BlobLoaderWorker {
    fn spawn(blob_dir: PathBuf) -> Self {
        let (req_tx, req_rx) = mpsc::channel::<String>();
        let (resp_tx, resp_rx) = mpsc::channel::<BlobLoadResult>();

        let join_handle = thread::Builder::new()
            .name("gloss-blob-loader".to_owned())
            .spawn(move || {
                while let Ok(hash) = req_rx.recv() {
                    let result =
                        load_blob_rgba_downsampled(&blob_dir, &hash, MINDMAP_BLOB_MAX_WIDTH)
                            .map_err(|e| e.to_string());
                    if resp_tx.send((hash, result)).is_err() {
                        break;
                    }
                }
            })
            .expect("failed to spawn gloss-blob-loader thread");

        Self {
            req_tx: Some(req_tx),
            resp_rx,
            join_handle: Some(join_handle),
        }
    }

    fn request(&self, hash: String) {
        if let Some(tx) = &self.req_tx {
            let _ = tx.send(hash);
        }
    }

    fn try_recv(&self) -> Option<BlobLoadResult> {
        self.resp_rx.try_recv().ok()
    }
}

impl Drop for BlobLoaderWorker {
    fn drop(&mut self) {
        drop(self.req_tx.take());
        if let Some(handle) = self.join_handle.take() {
            let _ = handle.join();
        }
    }
}

/// Headless application controller coordinating domain state, graph indices, storage, and doc workers.
pub struct AppController {
    pub state: WorkspaceState,
    pub link_index: LinkIndex,
    pub forest: ForestIndex,
    pub storage: StorageWriterHandle,
    pub docs: DocWorkerPool,
    pub data_dir: PathBuf,
    pub blob_dir: PathBuf,
    pub vault_dir: Option<PathBuf>,
    vault_dir_name: Option<String>,
    vault_dir_path: Option<String>,
    pub active_doc_id: Option<DocumentId>,
    pub open_doc_tabs: Vec<DocumentId>,
    pub active_page_idx: u32,
    pub doc_page_metrics: HashMap<DocumentId, Vec<PageMetrics>>,
    pub doc_page_sizes_pt: HashMap<DocumentId, Vec<[f32; 2]>>,
    pub fit_to_width: bool,
    pub zoom: f32,
    pub render_scale: f32,
    pub active_render_cancel: Option<CancellationToken>,
    pub pending_page_texture: Option<PendingTextureUpdate>,
    pub pending_page_textures: Vec<PendingTextureUpdate>,
    pub pending_region_textures: Vec<PendingRegionTexture>,
    pub scroll_to_target: Option<(u32, Option<f32>)>,
    pub focused_anchor_id: Option<AnchorId>,
    pub selected_card_id: Option<CardId>,
    pub selected_node_id: Option<MindMapNodeId>,
    pub focus_mindmap_node_request: Option<MindMapNodeId>,
    pub focus_sidebar_card_request: Option<CardId>,
    pub status_message: Option<String>,
    pub status_undoable: bool,
    pub open_requested_doc_ids: HashSet<DocumentId>,
    pub doc_path_exists: HashMap<DocumentId, bool>,
    loaded_doc_ids: HashSet<DocumentId>,
    last_requested_render_key: Option<(DocumentId, u32, u32)>,
    visible_page_range: (u32, u32),
    window_page_range: (u32, u32),
    desired_render_plan: Vec<PageRenderPlanItem>,
    inflight_page_renders: HashMap<u32, InflightPageRender>,
    desired_render_pages: HashMap<u32, (u32, f32)>,
    desired_render_sub_rects: HashMap<u32, NormRect>,
    rendered_page_scales: HashMap<(DocumentId, u32), RenderedPageRecord>,
    page_render_errors: HashMap<(DocumentId, u32), String>,
    active_page_errors: HashMap<u32, String>,
    render_cancel_retries: HashMap<(DocumentId, u32), u8>,
    cached_page_rgba: HashMap<(DocumentId, u32), CachedPageRgba>,
    vault_file_meta_cache: HashMap<String, (u64, i64)>,
    doc_open_started_at: HashMap<DocumentId, Instant>,
    pending_open_started_at: HashMap<PathBuf, Instant>,
    pending_vault_relative_paths: HashMap<PathBuf, String>,
    pending_open_imported_path: Option<PathBuf>,
    pending_doc_tasks: usize,
    waiting_active_page_render: bool,
    pending_render_retry: bool,
    blob_loader: BlobLoaderWorker,
    queued_blob_hashes: HashSet<String>,
    pub(crate) decoded_blob_hashes: HashSet<String>,
    blob_dimensions: HashMap<String, [u32; 2]>,
    inflight_blob_count: usize,
    failed_blob_hashes: HashSet<String>,
}

impl AppController {
    /// Opens or creates a GlossGraph workspace in `data_dir` with the default 300ms storage debounce.
    pub fn open(data_dir: impl AsRef<Path>) -> Result<Self, AppError> {
        Self::open_with_debounce(data_dir, DEFAULT_DEBOUNCE_MS)
    }

    /// Opens or creates a GlossGraph workspace in `data_dir` with an explicit storage debounce window.
    pub fn open_with_debounce(
        data_dir: impl AsRef<Path>,
        debounce_ms: u64,
    ) -> Result<Self, AppError> {
        Self::open_internal(data_dir.as_ref().to_path_buf(), None, debounce_ms)
    }

    /// Opens or creates a Folder-First Vault workspace backed by `<vault_dir>/.glossgraph/`
    /// and immediately starts a non-blocking background PDF folder scan.
    pub fn open_vault(vault_dir: impl AsRef<Path>) -> Result<Self, AppError> {
        Self::open_vault_with_debounce(vault_dir, DEFAULT_DEBOUNCE_MS)
    }

    /// Opens or creates a Folder-First Vault workspace with an explicit storage debounce window
    /// and immediately starts a non-blocking background PDF folder scan.
    pub fn open_vault_with_debounce(
        vault_dir: impl AsRef<Path>,
        debounce_ms: u64,
    ) -> Result<Self, AppError> {
        let vault_path = vault_dir.as_ref().to_path_buf();
        let data_dir = crate::app_config::vault_data_dir(&vault_path);
        let mut controller = Self::open_internal(data_dir, Some(vault_path), debounce_ms)?;
        controller.refresh_vault_folder();
        Ok(controller)
    }

    fn open_internal(
        data_dir: PathBuf,
        vault_dir: Option<PathBuf>,
        debounce_ms: u64,
    ) -> Result<Self, AppError> {
        std::fs::create_dir_all(&data_dir)?;
        let blob_dir = data_dir.join("blobs");
        std::fs::create_dir_all(&blob_dir)?;
        let db_path = data_dir.join("glossgraph.db");

        let engine = StorageEngine::open_with_blob_dirs(
            &db_path,
            vec![blob_dir.clone(), data_dir.join("assets")],
        )?;
        let snapshot = engine.load_snapshot()?;
        let state = WorkspaceState::from_snapshot(snapshot);
        let link_index = LinkIndex::rebuild(state.snapshot());
        let forest = ForestIndex::rebuild(state.snapshot());
        let storage = StorageWriterHandle::spawn(engine, debounce_ms);
        let docs = DocWorkerPool::new(&blob_dir);
        let blob_loader = BlobLoaderWorker::spawn(blob_dir.clone());

        let doc_path_exists: HashMap<DocumentId, bool> = state
            .snapshot()
            .documents
            .values()
            .map(|doc| (doc.id, Path::new(&doc.file_path).exists()))
            .collect();

        let vault_dir_name = vault_dir.as_ref().map(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| p.to_string_lossy().into_owned())
        });
        let vault_dir_path = vault_dir.as_ref().map(|p| p.to_string_lossy().into_owned());

        let mut controller = Self {
            state,
            link_index,
            forest,
            storage,
            docs,
            data_dir,
            blob_dir,
            vault_dir,
            vault_dir_name,
            vault_dir_path,
            active_doc_id: None,
            open_doc_tabs: Vec::new(),
            active_page_idx: 0,
            doc_page_metrics: HashMap::new(),
            doc_page_sizes_pt: HashMap::new(),
            fit_to_width: true,
            zoom: 1.0,
            render_scale: 1.0,
            active_render_cancel: None,
            pending_page_texture: None,
            pending_page_textures: Vec::new(),
            pending_region_textures: Vec::new(),
            scroll_to_target: None,
            focused_anchor_id: None,
            selected_card_id: None,
            selected_node_id: None,
            focus_mindmap_node_request: None,
            focus_sidebar_card_request: None,
            status_message: None,
            status_undoable: false,
            open_requested_doc_ids: HashSet::new(),
            doc_path_exists,
            loaded_doc_ids: HashSet::new(),
            last_requested_render_key: None,
            visible_page_range: (0, 0),
            window_page_range: (0, 0),
            desired_render_plan: Vec::new(),
            inflight_page_renders: HashMap::new(),
            desired_render_pages: HashMap::new(),
            desired_render_sub_rects: HashMap::new(),
            rendered_page_scales: HashMap::new(),
            page_render_errors: HashMap::new(),
            active_page_errors: HashMap::new(),
            render_cancel_retries: HashMap::new(),
            cached_page_rgba: HashMap::new(),
            vault_file_meta_cache: HashMap::new(),
            doc_open_started_at: HashMap::new(),
            pending_open_started_at: HashMap::new(),
            pending_vault_relative_paths: HashMap::new(),
            pending_open_imported_path: None,
            pending_doc_tasks: 0,
            waiting_active_page_render: false,
            pending_render_retry: false,
            blob_loader,
            queued_blob_hashes: HashSet::new(),
            decoded_blob_hashes: HashSet::new(),
            blob_dimensions: HashMap::new(),
            inflight_blob_count: 0,
            failed_blob_hashes: HashSet::new(),
        };

        if let Some(first_doc) = controller
            .state
            .snapshot()
            .documents
            .values()
            .next()
            .cloned()
        {
            controller.ensure_doc_in_tabs(first_doc.id);
            controller.active_doc_id = Some(first_doc.id);
            controller.active_page_idx = 0;
            let max_page = first_doc.page_count.saturating_sub(1);
            controller.visible_page_range = (0, 0);
            controller.window_page_range = (0, 5u32.min(max_page));
            controller.sync_active_render_window(first_doc.id);
            controller.ensure_doc_open(first_doc.id);
        }

        Ok(controller)
    }

    /// Returns the display name of the active vault folder, if any.
    #[must_use]
    pub fn vault_dir_name(&self) -> Option<&str> {
        self.vault_dir_name.as_deref()
    }

    /// Returns the full path string of the active vault folder, if any.
    #[must_use]
    pub fn vault_dir_path(&self) -> Option<&str> {
        self.vault_dir_path.as_deref()
    }

    /// Registers the UI repaint wake callback invoked whenever a background worker emits a response.
    pub fn set_wake_callback(&self, cb: Arc<dyn Fn() + Send + Sync>) {
        self.docs.set_wake_callback(Some(cb));
    }

    /// Returns the inclusive `(visible_min, visible_max)` page range currently displayed.
    #[must_use]
    pub fn visible_page_range(&self) -> (u32, u32) {
        self.visible_page_range
    }

    /// Returns the inclusive `(window_min, window_max)` lookahead render window for the active document.
    #[must_use]
    pub fn window_page_range(&self) -> (u32, u32) {
        self.window_page_range
    }

    /// Returns the number of per-page render jobs currently tracked as in-flight.
    #[must_use]
    pub fn inflight_page_renders_len(&self) -> usize {
        self.inflight_page_renders.len()
    }

    /// Returns per-page render errors for the currently active document.
    #[must_use]
    pub fn active_page_errors(&self) -> &HashMap<u32, String> {
        &self.active_page_errors
    }

    /// Returns `true` when `(doc_id, page_idx)` currently has a cached rendered-page record.
    #[must_use]
    pub fn has_rendered_page_record(&self, doc_id: DocumentId, page_idx: u32) -> bool {
        self.rendered_page_scales.contains_key(&(doc_id, page_idx))
    }

    /// Synchronizes GPU texture eviction back to controller state so revisiting an evicted page
    /// cleanly re-submits rasterization without deadlocking on `rendered_page_scales`.
    pub fn on_page_texture_evicted(&mut self, doc_id: DocumentId, page_idx: u32) {
        self.rendered_page_scales.remove(&(doc_id, page_idx));
        self.pending_page_textures
            .retain(|t| !(t.doc_id == doc_id && t.page_idx == page_idx));
        if self
            .pending_page_texture
            .as_ref()
            .is_some_and(|t| t.doc_id == doc_id && t.page_idx == page_idx)
        {
            self.pending_page_texture = None;
        }
        if !(self.active_doc_id == Some(doc_id) && page_idx == self.active_page_idx) {
            self.cached_page_rgba.remove(&(doc_id, page_idx));
        }
    }

    fn sync_active_page_errors(&mut self) {
        self.active_page_errors.clear();
        if let Some(active_doc_id) = self.active_doc_id {
            for (&(doc_id, page_idx), err) in &self.page_render_errors {
                if doc_id == active_doc_id {
                    self.active_page_errors.insert(page_idx, err.clone());
                }
            }
        }
    }

    /// Returns the inclusive `(min_page, max_page)` bounds of the currently requested continuous-scroll window.
    #[must_use]
    pub fn desired_render_page_bounds(&self) -> Option<(u32, u32)> {
        let mut iter = self.desired_render_pages.keys().copied();
        let first = iter.next()?;
        let (min_p, max_p) = iter.fold((first, first), |(lo, hi), p| (lo.min(p), hi.max(p)));
        Some((min_p, max_p))
    }

    /// Returns the number of full-page RGBA buffers currently retained in UI RAM (strictly `<= 1`).
    #[must_use]
    pub fn cached_page_rgba_len(&self) -> usize {
        self.cached_page_rgba.len()
    }

    /// Current Unix epoch timestamp in milliseconds.
    #[must_use]
    pub fn now_ms() -> i64 {
        let duration = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
    }

    /// Quantizes a zoom scale factor into thousandths matching [`DocWorkerPool`] tile keys.
    #[must_use]
    pub fn zoom_to_thousandths(zoom: f32) -> u32 {
        let clamped = if zoom.is_finite() {
            zoom.clamp(0.05, 16.0)
        } else {
            1.0
        };
        (clamped * 1000.0).round().max(1.0) as u32
    }

    fn expected_pass_zoom_thousandths(base_zoom: f32, pass: RenderPass) -> u32 {
        let base = if base_zoom.is_finite() {
            base_zoom
        } else {
            1.0
        };
        let effective = match pass {
            RenderPass::PreviewPass1 => (base * PASS1_PREVIEW_SCALE).max(DOC_MIN_ZOOM),
            RenderPass::PrefetchPreview => (base * PREFETCH_P2_PREVIEW_SCALE).max(DOC_MIN_ZOOM),
            RenderPass::HiResPass2 => base.max(DOC_MIN_ZOOM),
        };
        Self::zoom_to_thousandths(effective)
    }

    /// Returns the clamped physical render scale used for background page rasterization.
    #[must_use]
    pub fn effective_render_scale(&self) -> f32 {
        if self.render_scale.is_finite() {
            self.render_scale.clamp(0.25, 6.0)
        } else {
            1.0
        }
    }

    /// Returns the quantized physical render scale (thousandths) for the active reader page.
    #[must_use]
    pub fn render_scale_thousandths(&self) -> u32 {
        Self::zoom_to_thousandths(self.effective_render_scale())
    }

    /// Returns the quantized zoom level (thousandths) for the active reader zoom.
    #[must_use]
    pub fn zoom_thousandths(&self) -> u32 {
        Self::zoom_to_thousandths(self.zoom)
    }

    /// Returns a diagnostic string describing the active PDF backend.
    #[must_use]
    pub fn backend_status(&self) -> &str {
        self.docs.backend_status()
    }

    /// Returns `true` when background workers (doc tasks, active render, or blob loads) have work in flight.
    #[must_use]
    pub fn has_pending_background_work(&self) -> bool {
        self.pending_doc_tasks > 0
            || self.waiting_active_page_render
            || !self.inflight_page_renders.is_empty()
            || self.pending_render_retry
            || self.inflight_blob_count > 0
    }

    /// Updates the status notification message and whether a quick Undo button should appear on its toast.
    pub fn set_status(&mut self, msg: impl Into<String>, undoable: bool) {
        self.status_message = Some(msg.into());
        self.status_undoable = undoable;
    }

    /// Applies a domain [`Command`] to authoritative state, updates indices/selection, and enqueues persistence.
    pub fn dispatch_command(&mut self, cmd: Command) -> Result<Vec<DomainEvent>, CoreError> {
        let events = self.state.apply(cmd)?;
        let mut jump_target: Option<(DocumentId, u32)> = None;
        let mut active_doc_removed = false;

        for ev in &events {
            self.link_index.apply_event(ev);
            self.forest.apply_event(ev, self.state.snapshot());

            match ev {
                DomainEvent::DocumentRegistered(doc) => {
                    self.doc_path_exists
                        .insert(doc.id, Path::new(&doc.file_path).exists());
                }
                DomainEvent::DocumentRelocated {
                    doc_id, new_path, ..
                } => {
                    self.doc_path_exists
                        .insert(*doc_id, Path::new(new_path).exists());
                }
                DomainEvent::DocumentRemoved(doc_id) => {
                    self.open_doc_tabs.retain(|&id| id != *doc_id);
                    self.doc_page_metrics.remove(doc_id);
                    self.doc_page_sizes_pt.remove(doc_id);
                    self.rendered_page_scales.retain(|&(d, _), _| d != *doc_id);
                    self.page_render_errors.retain(|&(d, _), _| d != *doc_id);
                    self.render_cancel_retries.retain(|&(d, _), _| d != *doc_id);
                    self.cached_page_rgba.retain(|&(d, _), _| d != *doc_id);
                    self.loaded_doc_ids.remove(doc_id);
                    self.open_requested_doc_ids.remove(doc_id);
                    self.doc_path_exists.remove(doc_id);
                    if self
                        .last_requested_render_key
                        .is_some_and(|(d, _, _)| d == *doc_id)
                    {
                        self.last_requested_render_key = None;
                    }
                    let _ = self
                        .docs
                        .try_submit(DocRequest::CloseDocument { doc_id: *doc_id });
                    if self.active_doc_id == Some(*doc_id) {
                        active_doc_removed = true;
                    } else {
                        self.sync_active_page_errors();
                    }
                }
                DomainEvent::AnchorCreated(anchor) => {
                    self.focused_anchor_id = Some(anchor.id);
                }
                DomainEvent::AnchorUpdated(anchor) => {
                    if let AnchorPayload::Region {
                        image_blob_hash, ..
                    } = &anchor.payload
                    {
                        self.failed_blob_hashes.remove(image_blob_hash);
                    }
                }
                DomainEvent::AnchorRemoved(anchor_id) => {
                    if self.focused_anchor_id == Some(*anchor_id) {
                        self.focused_anchor_id = None;
                    }
                }
                DomainEvent::CardCreated(card) => {
                    self.selected_card_id = Some(card.id);
                }
                DomainEvent::CardRemoved(card_id) => {
                    if self.selected_card_id == Some(*card_id) {
                        self.selected_card_id = None;
                    }
                }
                DomainEvent::MindMapNodeCreated(node) => {
                    self.selected_node_id = Some(node.id);
                    self.selected_card_id = Some(node.card_id);
                }
                DomainEvent::MindMapNodeRemoved(node_id) => {
                    if self.selected_node_id == Some(*node_id) {
                        self.selected_node_id = None;
                    }
                }
                DomainEvent::JumpToAnchor {
                    doc_id,
                    page_idx,
                    anchor_id,
                    focus_rect,
                } => {
                    self.ensure_doc_in_tabs(*doc_id);
                    if self.active_doc_id != Some(*doc_id) {
                        self.cancel_all_page_renders();
                        self.desired_render_pages.clear();
                        self.desired_render_plan.clear();
                        self.desired_render_sub_rects.clear();
                        self.pending_page_textures.clear();
                        self.pending_page_texture = None;
                    }
                    self.active_doc_id = Some(*doc_id);
                    self.active_page_idx = *page_idx;
                    self.visible_page_range = (*page_idx, *page_idx);
                    self.window_page_range = (*page_idx, *page_idx);
                    self.page_render_errors.remove(&(*doc_id, *page_idx));
                    self.sync_active_page_errors();
                    self.focused_anchor_id = Some(*anchor_id);
                    self.scroll_to_target = Some((*page_idx, focus_rect.map(|r| r.y)));
                    if let Some(card) = self.state.card_for_anchor(*anchor_id) {
                        self.selected_card_id = Some(card.id);
                        self.selected_node_id =
                            self.state.nodes_for_card(card.id).first().map(|n| n.id);
                    }
                    jump_target = Some((*doc_id, *page_idx));
                }
                DomainEvent::DocumentMetadataUpdated { .. }
                | DomainEvent::CardUpdated(_)
                | DomainEvent::MindMapNodeMoved { .. }
                | DomainEvent::MindMapNodeUpdated(_)
                | DomainEvent::CardLinkCreated(_)
                | DomainEvent::CardLinkRemoved(_) => {}
            }
        }

        if active_doc_removed {
            self.cancel_all_page_renders();
            self.desired_render_pages.clear();
            self.desired_render_plan.clear();
            self.desired_render_sub_rects.clear();
            self.waiting_active_page_render = false;
            self.active_page_idx = 0;
            self.visible_page_range = (0, 0);
            self.window_page_range = (0, 0);
            self.focused_anchor_id = None;
            self.scroll_to_target = None;
            self.pending_page_texture = None;
            self.pending_page_textures.clear();
            let next_doc_id = self
                .open_doc_tabs
                .first()
                .copied()
                .or_else(|| self.state.snapshot().documents.keys().next().copied());
            self.active_doc_id = next_doc_id;
            self.sync_active_page_errors();
            if let Some(next_id) = next_doc_id {
                self.ensure_doc_in_tabs(next_id);
                self.request_active_page_render_or_open(next_id);
            } else {
                self.docs.set_active_render_window(None);
            }
        }

        let has_persistent_events = events
            .iter()
            .any(|ev| !matches!(ev, DomainEvent::JumpToAnchor { .. }));
        if has_persistent_events {
            if let Err(err) = self.storage.enqueue_events(events.clone()) {
                self.set_status(format!("写入本地存储队列失败：{err}"), false);
            }
        }

        if let Some((doc_id, _page_idx)) = jump_target {
            self.request_active_page_render_or_open(doc_id);
        }

        Ok(events)
    }

    /// Processes a [`UiIntent`], updating status message in Simplified Chinese on error.
    pub fn handle_intent(&mut self, intent: UiIntent) {
        if let Err(err) = self.try_handle_intent(intent) {
            self.set_status(format_app_error_zh(&err), false);
        }
    }

    /// Processes a batch of [`UiIntent`]s in order, updating status message on error.
    pub fn handle_intents(&mut self, intents: impl IntoIterator<Item = UiIntent>) {
        for intent in intents {
            self.handle_intent(intent);
        }
    }

    /// Drains and returns all pending region crop RGBA textures waiting for GPU upload.
    pub fn take_pending_region_textures(&mut self) -> Vec<PendingRegionTexture> {
        std::mem::take(&mut self.pending_region_textures)
    }

    /// Processes a [`UiIntent`], returning any validation, core, or worker submission error.
    pub fn try_handle_intent(&mut self, intent: UiIntent) -> Result<(), AppError> {
        match intent {
            UiIntent::RequestOpenVaultFolderDialog => {
                self.set_status("正在请求选择 PDF 工作文件夹…", false);
            }
            UiIntent::RefreshVaultFolder => {
                self.refresh_vault_folder();
            }
            UiIntent::RequestOpenDocumentDialog => {
                self.set_status("正在请求导入文档…", false);
            }
            UiIntent::ImportExternalDocuments(paths) => {
                if paths.is_empty() {
                    return Ok(());
                }
                if let Some(vault_dir) = self.vault_dir.clone() {
                    self.docs.try_submit(DocRequest::ImportDocumentsToVault {
                        sources: paths,
                        vault_dir,
                    })?;
                    self.pending_doc_tasks += 1;
                    self.set_status("正在导入文档到当前工作文件夹…", false);
                } else {
                    let supported: Vec<PathBuf> = paths
                        .into_iter()
                        .filter(|p| DocumentFormat::from_path(p).is_some())
                        .collect();
                    if supported.is_empty() {
                        self.set_status(
                            "所选文件均不是支持的文档格式（PDF/图片/MD/TXT/EPUB）",
                            false,
                        );
                    } else {
                        for path in supported {
                            self.open_pdf_path(path);
                        }
                    }
                }
            }
            UiIntent::RequestRelocateDocumentDialog { doc_id } => {
                self.set_status(format!("正在请求重定位文档 {doc_id}…"), false);
            }
            UiIntent::SelectDocument(doc_id) => {
                if !self.state.snapshot().documents.contains_key(&doc_id) {
                    return Err(CoreError::DocumentNotFound(doc_id).into());
                }
                self.activate_document_tab(doc_id);
            }
            UiIntent::CloseDocumentTab(doc_id) => {
                let closed_idx = self.open_doc_tabs.iter().position(|&id| id == doc_id);
                if let Some(idx) = closed_idx {
                    self.open_doc_tabs.remove(idx);
                }

                if self.active_doc_id == Some(doc_id) {
                    self.cancel_all_page_renders();
                    self.desired_render_pages.clear();
                    self.desired_render_plan.clear();
                    self.desired_render_sub_rects.clear();
                    self.visible_page_range = (0, 0);
                    self.window_page_range = (0, 0);
                    self.waiting_active_page_render = false;
                }

                let _ = self.docs.try_submit(DocRequest::CloseDocument { doc_id });

                self.loaded_doc_ids.remove(&doc_id);
                self.open_requested_doc_ids.remove(&doc_id);
                self.doc_page_metrics.remove(&doc_id);
                self.doc_page_sizes_pt.remove(&doc_id);
                self.rendered_page_scales.retain(|&(d, _), _| d != doc_id);
                self.page_render_errors.retain(|&(d, _), _| d != doc_id);
                self.render_cancel_retries.retain(|&(d, _), _| d != doc_id);
                self.cached_page_rgba.retain(|&(d, _), _| d != doc_id);
                self.pending_page_textures.retain(|t| t.doc_id != doc_id);
                if self
                    .pending_page_texture
                    .as_ref()
                    .is_some_and(|t| t.doc_id == doc_id)
                {
                    self.pending_page_texture = None;
                }
                if self
                    .last_requested_render_key
                    .is_some_and(|(d, _, _)| d == doc_id)
                {
                    self.last_requested_render_key = None;
                }

                if self.active_doc_id == Some(doc_id) {
                    let next_doc_id = if self.open_doc_tabs.is_empty() {
                        None
                    } else {
                        let next_idx = closed_idx.unwrap_or(0).min(self.open_doc_tabs.len() - 1);
                        Some(self.open_doc_tabs[next_idx])
                    };
                    self.active_doc_id = next_doc_id;
                    self.active_page_idx = 0;
                    self.focused_anchor_id = None;
                    self.scroll_to_target = None;
                    self.pending_page_texture = None;
                    self.sync_active_page_errors();
                    if let Some(next_id) = next_doc_id {
                        self.request_active_page_render_or_open(next_id);
                    } else {
                        self.docs.set_active_render_window(None);
                    }
                } else {
                    self.sync_active_page_errors();
                }
            }
            UiIntent::SetPage(page_idx) => {
                let Some(doc_id) = self.active_doc_id else {
                    return Ok(());
                };
                let Some(doc) = self.state.snapshot().documents.get(&doc_id) else {
                    return Err(CoreError::DocumentNotFound(doc_id).into());
                };
                if doc.page_count == 0 {
                    return Ok(());
                }
                let clamped = page_idx.min(doc.page_count - 1);
                self.scroll_to_target = Some((clamped, None));
                if self.active_page_idx != clamped {
                    self.active_page_idx = clamped;
                    self.page_render_errors.remove(&(doc_id, clamped));
                    self.sync_active_page_errors();
                    if let Some(aid) = self.focused_anchor_id {
                        let keep_focus = self
                            .state
                            .snapshot()
                            .anchors
                            .get(&aid)
                            .is_some_and(|a| a.doc_id == doc_id && a.page_idx == clamped);
                        if !keep_focus {
                            self.focused_anchor_id = None;
                        }
                    }
                    self.request_active_page_render_or_open(doc_id);
                }
            }
            UiIntent::SetZoom(zoom) => {
                let clamped = if zoom.is_finite() {
                    zoom.clamp(0.25, 4.0)
                } else {
                    1.0
                };
                if (self.zoom - clamped).abs() > 1.0e-4 {
                    let prev_zoom = if self.zoom.is_finite() && self.zoom > 1.0e-4 {
                        self.zoom
                    } else {
                        1.0
                    };
                    self.zoom = clamped;
                    self.render_scale =
                        (self.effective_render_scale() * (clamped / prev_zoom)).clamp(0.25, 6.0);
                    if let Some(doc_id) = self.active_doc_id {
                        self.page_render_errors.retain(|&(d, _), _| d != doc_id);
                        self.sync_active_page_errors();
                        self.request_active_page_render_or_open(doc_id);
                    }
                }
            }
            UiIntent::SetFitToWidth(enabled) => {
                if self.fit_to_width != enabled {
                    self.fit_to_width = enabled;
                    if !enabled {
                        self.render_scale = self.zoom.clamp(0.25, 6.0);
                    }
                    if let Some(doc_id) = self.active_doc_id {
                        self.page_render_errors.retain(|&(d, _), _| d != doc_id);
                        self.sync_active_page_errors();
                        self.request_active_page_render_or_open(doc_id);
                    }
                }
            }
            UiIntent::RequestRenderScale { scale } => {
                let clamped = if scale.is_finite() {
                    scale.clamp(0.25, 6.0)
                } else {
                    1.0
                };
                let next_t = Self::zoom_to_thousandths(clamped);
                let current_t = self.render_scale_thousandths();
                let needs_render = current_t != next_t
                    || self.active_doc_id.is_some_and(|doc_id| {
                        self.last_requested_render_key
                            != Some((doc_id, self.active_page_idx, next_t))
                    });
                self.render_scale = clamped;
                if needs_render {
                    if let Some(doc_id) = self.active_doc_id {
                        self.page_render_errors.retain(|&(d, _), _| d != doc_id);
                        self.sync_active_page_errors();
                        self.request_active_page_render_or_open(doc_id);
                    }
                }
            }
            UiIntent::SyncVisiblePages {
                active_page_idx,
                visible_range,
                window_range,
                render_pages,
                render_plan,
                hires_ready,
                sub_rects,
            } => {
                let Some(doc_id) = self.active_doc_id else {
                    self.docs.set_active_render_window(None);
                    return Ok(());
                };
                let Some(doc) = self.state.snapshot().documents.get(&doc_id) else {
                    return Err(CoreError::DocumentNotFound(doc_id).into());
                };
                if doc.page_count == 0 {
                    return Ok(());
                }
                let max_page = doc.page_count - 1;
                let clamped_active = active_page_idx.min(max_page);
                self.active_page_idx = clamped_active;

                let vis_lo = visible_range.0.min(visible_range.1).min(max_page);
                let vis_hi = visible_range.0.max(visible_range.1).min(max_page);
                let win_lo = window_range.0.min(window_range.1).min(max_page).min(vis_lo);
                let win_hi = window_range.0.max(window_range.1).min(max_page).max(vis_hi);
                self.visible_page_range = (vis_lo, vis_hi);
                self.window_page_range = (win_lo, win_hi);

                let mut plan: Vec<PageRenderPlanItem> = if !render_plan.is_empty() {
                    let mut filtered: Vec<PageRenderPlanItem> = render_plan
                        .into_iter()
                        .filter(|item| item.page_idx <= max_page)
                        .collect();
                    filtered.sort_by_key(|item| item.priority);
                    filtered
                } else {
                    let mut synthesized: Vec<PageRenderPlanItem> = render_pages
                        .iter()
                        .filter(|&&(page_idx, _)| page_idx <= max_page)
                        .map(|&(page_idx, scale)| PageRenderPlanItem {
                            page_idx,
                            scale,
                            priority: if page_idx == clamped_active {
                                ReaderRenderPriority::P0Visible
                            } else {
                                ReaderRenderPriority::P1NearPrefetch
                            },
                            want_hires: hires_ready,
                        })
                        .collect();
                    synthesized.sort_by_key(|item| {
                        (
                            item.priority,
                            item.page_idx.abs_diff(clamped_active),
                            item.page_idx,
                        )
                    });
                    synthesized
                };

                for item in &mut plan {
                    item.scale = if item.scale.is_finite() {
                        item.scale.clamp(0.25, 6.0)
                    } else {
                        1.0
                    };
                }

                let mut next_desired: HashMap<u32, (u32, f32)> = HashMap::with_capacity(plan.len());
                for item in &plan {
                    let scale_t = Self::zoom_to_thousandths(item.scale);
                    next_desired.insert(item.page_idx, (scale_t, item.scale));
                    if item.page_idx == clamped_active {
                        self.render_scale = item.scale;
                    }
                }

                let mut next_sub_rects: HashMap<u32, NormRect> =
                    HashMap::with_capacity(sub_rects.len());
                for (page_idx, rect) in sub_rects {
                    if page_idx <= max_page {
                        next_sub_rects.insert(page_idx, rect);
                    }
                }
                self.desired_render_pages = next_desired;
                self.desired_render_sub_rects = next_sub_rects;
                self.desired_render_plan = plan;
                self.render_cancel_retries.retain(|&(d, _), _| d != doc_id);

                // Sync ActiveRenderWindow without bumping viewport_gen on scroll.
                self.sync_active_render_window(doc_id);
                let vp_gen = self.docs.current_viewport_gen();

                let desired_plan_map: HashMap<u32, PageRenderPlanItem> = self
                    .desired_render_plan
                    .iter()
                    .map(|&item| (item.page_idx, item))
                    .collect();

                // Cancel ONLY stale/out-of-window/upgraded inflight renders; never cancel an
                // equal-or-higher pass already in flight for the same base_scale_t and sub_rect.
                let stale_pages: Vec<u32> = self
                    .inflight_page_renders
                    .iter()
                    .filter(|&(&page_idx, entry)| {
                        if entry.doc_id != doc_id || page_idx < win_lo || page_idx > win_hi {
                            return true;
                        }
                        let Some(item) = desired_plan_map.get(&page_idx) else {
                            return true;
                        };
                        let hires_scale_t = Self::zoom_to_thousandths(item.scale);
                        if entry.base_scale_t != hires_scale_t {
                            return true;
                        }
                        let desired_sub_rect =
                            self.desired_render_sub_rects.get(&page_idx).copied();
                        let target_pass = if item.want_hires {
                            RenderPass::HiResPass2
                        } else if item.priority == ReaderRenderPriority::P2FarPrefetch {
                            RenderPass::PrefetchPreview
                        } else {
                            RenderPass::PreviewPass1
                        };
                        if target_pass == RenderPass::HiResPass2 {
                            entry.sub_rect != desired_sub_rect
                                || target_pass.quality_rank() > entry.pass.quality_rank()
                        } else if entry.pass == RenderPass::HiResPass2 {
                            entry.sub_rect != desired_sub_rect
                        } else {
                            entry.sub_rect.is_some()
                                || target_pass.quality_rank() > entry.pass.quality_rank()
                        }
                    })
                    .map(|(&page_idx, _)| page_idx)
                    .collect();
                for page_idx in stale_pages {
                    if let Some(entry) = self.inflight_page_renders.remove(&page_idx) {
                        entry.cancel.cancel();
                    }
                }
                if !self.inflight_page_renders.contains_key(&clamped_active) {
                    self.waiting_active_page_render = false;
                }

                self.prune_cached_page_rgba();

                if !self.loaded_doc_ids.contains(&doc_id) {
                    self.ensure_doc_open(doc_id);
                    return Ok(());
                }

                self.submit_desired_page_renders(doc_id, vp_gen);
            }
            UiIntent::CropRegionExcerpt {
                doc_id,
                page_idx,
                norm_rect,
                caption,
                add_to_mindmap,
            } => {
                let mindmap = self.suggest_mindmap_insert_spec(add_to_mindmap, None);
                if let Some((img_w, img_h, page_rgba)) =
                    self.cached_page_rgba.get(&(doc_id, page_idx)).cloned()
                {
                    let t0 = Instant::now();
                    let raw = gloss_doc::crop_rgba_raw(&page_rgba, img_w, img_h, norm_rect)?;
                    let crop_us = t0.elapsed().as_micros();
                    let raw_rgba: Arc<[u8]> = Arc::from(raw.rgba);

                    let valid_mindmap = self.sanitize_mindmap_spec(mindmap);
                    self.dispatch_command(Command::CreateRegionExcerpt {
                        doc_id,
                        page_idx,
                        norm_rect,
                        image_blob_hash: raw.hash.clone(),
                        caption,
                        note_markdown: String::new(),
                        mindmap: valid_mindmap,
                        now_ms: Self::now_ms(),
                    })?;

                    self.decoded_blob_hashes.insert(raw.hash.clone());
                    self.blob_dimensions
                        .insert(raw.hash.clone(), [raw.width, raw.height]);
                    self.failed_blob_hashes.remove(&raw.hash);
                    self.pending_region_textures
                        .retain(|item| item.blob_hash != raw.hash);
                    self.pending_region_textures.push(PendingRegionTexture {
                        blob_hash: raw.hash.clone(),
                        width: raw.width,
                        height: raw.height,
                        rgba: Arc::clone(&raw_rgba),
                    });

                    let _ = self
                        .docs
                        .persist_cropped_png_async(raw.hash, raw.width, raw.height, raw_rgba);
                    tracing::debug!(
                        target: "gloss_app::perf",
                        crop_us,
                        total_main_thread_us = t0.elapsed().as_micros(),
                        width = raw.width,
                        height = raw.height,
                        "optimistic region excerpt created on main thread"
                    );
                    self.set_status("已创建区域截图摘录", true);
                } else {
                    self.docs.try_submit(DocRequest::CropRegion {
                        doc_id,
                        page_idx,
                        norm_rect,
                        caption,
                        note_markdown: String::new(),
                        mindmap,
                        now_ms: Self::now_ms(),
                    })?;
                    self.pending_doc_tasks += 1;
                }
            }
            UiIntent::SelectAnchor(anchor_id) => {
                if let Some(anchor) = self.state.snapshot().anchors.get(&anchor_id).cloned() {
                    self.focused_anchor_id = Some(anchor.id);
                    if let Some(card_id) = self.state.card_for_anchor(anchor.id).map(|c| c.id) {
                        self.selected_card_id = Some(card_id);
                        let target_node_id =
                            self.state.nodes_for_card(card_id).first().map(|n| n.id);
                        if let Some(node_id) = target_node_id {
                            self.dispatch_command(Command::ExpandMindMapPath { node_id })?;
                            self.selected_node_id = Some(node_id);
                            self.focus_mindmap_node_request = Some(node_id);
                        } else {
                            self.selected_node_id = None;
                        }
                    }
                }
            }
            UiIntent::SelectCard(card_id) => {
                let Some(card) = self.state.snapshot().cards.get(&card_id).cloned() else {
                    return Err(CoreError::CardNotFound(card_id).into());
                };
                self.selected_card_id = Some(card_id);
                self.selected_node_id = self.state.nodes_for_card(card_id).first().map(|n| n.id);
                self.focused_anchor_id = card.anchor_id;
            }
            UiIntent::SelectMindMapNode(node_id) => {
                let Some(node) = self.state.snapshot().mindmap_nodes.get(&node_id).cloned() else {
                    return Err(CoreError::NodeNotFound(node_id).into());
                };
                self.selected_node_id = Some(node.id);
                self.selected_card_id = Some(node.card_id);
                self.focused_anchor_id = self
                    .state
                    .snapshot()
                    .cards
                    .get(&node.card_id)
                    .and_then(|c| c.anchor_id);
            }
            UiIntent::CreateStandaloneCard {
                title_or_excerpt,
                parent_node_id,
            } => {
                let valid_parent = parent_node_id
                    .filter(|id| self.state.snapshot().mindmap_nodes.contains_key(id));
                let config = LayoutConfig::default();
                let (x, y) = self.suggest_child_pos(
                    valid_parent,
                    NodeSize::new(config.node_width, config.node_height),
                );
                self.dispatch_command(Command::CreateStandaloneCard {
                    title_or_excerpt,
                    note_markdown: String::new(),
                    tags: Vec::new(),
                    mindmap: Some(MindMapInsertSpec {
                        parent_id: valid_parent,
                        x,
                        y,
                    }),
                    now_ms: Self::now_ms(),
                })?;
                self.set_status("已新建卡片", true);
            }
            UiIntent::CreateSiblingCard {
                reference_node_id,
                title_or_excerpt,
            } => {
                let parent_id = self
                    .state
                    .snapshot()
                    .mindmap_nodes
                    .get(&reference_node_id)
                    .and_then(|n| n.parent_id);
                let config = LayoutConfig::default();
                let (x, y) = self.suggest_child_pos(
                    parent_id,
                    NodeSize::new(config.node_width, config.node_height),
                );
                self.dispatch_command(Command::CreateStandaloneCard {
                    title_or_excerpt,
                    note_markdown: String::new(),
                    tags: Vec::new(),
                    mindmap: Some(MindMapInsertSpec { parent_id, x, y }),
                    now_ms: Self::now_ms(),
                })?;
                self.set_status("已新建同级卡片", true);
            }
            UiIntent::AddCardToMindMap { card_id, parent_id } => {
                let valid_parent =
                    parent_id.filter(|id| self.state.snapshot().mindmap_nodes.contains_key(id));
                let new_size = self.estimate_card_node_size(card_id);
                let (x, y) = self.suggest_child_pos(valid_parent, new_size);
                let order_index = self.next_order_index(valid_parent, None);
                self.dispatch_command(Command::AddCardToMindMap {
                    card_id,
                    parent_id: valid_parent,
                    x,
                    y,
                    order_index,
                })?;
                self.set_status("已添加到脑图", true);
            }
            UiIntent::MoveMindMapNodeLive { node_id, x, y } => {
                self.dispatch_command(Command::MoveMindMapNode { node_id, x, y })?;
            }
            UiIntent::CommitMindMapNodeMove {
                node_id,
                from_x,
                from_y,
                to_x,
                to_y,
            } => {
                self.dispatch_command(Command::CommitMindMapNodeMove {
                    node_id,
                    from_x,
                    from_y,
                    to_x,
                    to_y,
                })?;
            }
            UiIntent::ReparentMindMapNode {
                node_id,
                new_parent_id,
            } => {
                let new_order_index = self.next_order_index(new_parent_id, Some(node_id));
                self.dispatch_command(Command::ReparentMindMapNode {
                    node_id,
                    new_parent_id,
                    new_order_index,
                })?;
                self.set_status("已调整节点父级关系", true);
            }
            UiIntent::ToggleMindMapNodeCollapse { node_id } => {
                self.dispatch_command(Command::ToggleMindMapNodeCollapse { node_id })?;
            }
            UiIntent::RemoveMindMapNode {
                node_id,
                reparent_children,
            } => {
                self.dispatch_command(Command::RemoveMindMapNode {
                    node_id,
                    reparent_children,
                })?;
                self.set_status("已从脑图移出节点（保留底层卡片与原文锚点）", true);
            }
            UiIntent::AutoLayoutMindMap => {
                let sizes = self.estimate_mindmap_node_sizes();
                let positions = compute_forest_layout_with_sizes(
                    self.state.snapshot(),
                    &self.forest,
                    &LayoutConfig::default(),
                    &sizes,
                );
                if !positions.is_empty() {
                    self.dispatch_command(Command::ApplyMindMapLayout { positions })?;
                    self.set_status("已完成脑图自动排版", true);
                }
            }
            UiIntent::AutoLayoutMindMapWithSizes {
                node_sizes,
                record_undo,
            } => {
                let sizes: HashMap<MindMapNodeId, NodeSize> = node_sizes
                    .into_iter()
                    .map(|(id, (w, h))| (id, NodeSize::new(w, h)))
                    .collect();
                let positions = compute_forest_layout_with_sizes(
                    self.state.snapshot(),
                    &self.forest,
                    &LayoutConfig::default(),
                    &sizes,
                );
                if !positions.is_empty() {
                    if record_undo {
                        self.dispatch_command(Command::ApplyMindMapLayout { positions })?;
                        self.set_status("已完成脑图自动排版", true);
                    } else {
                        self.dispatch_command(Command::ApplyMindMapLayoutSilent { positions })?;
                    }
                }
            }
            UiIntent::JumpToCardSource { card_id } => {
                self.dispatch_command(Command::NavigateToCardSource { card_id })?;
            }
            UiIntent::UpdateCardNote {
                card_id,
                note_markdown,
            } => {
                self.dispatch_command(Command::UpdateCardNote {
                    card_id,
                    note_markdown,
                    now_ms: Self::now_ms(),
                })?;
                self.set_status("已保存批注", true);
            }
            UiIntent::UpdateCardTags { card_id, tags } => {
                self.dispatch_command(Command::UpdateCardTags {
                    card_id,
                    tags,
                    now_ms: Self::now_ms(),
                })?;
                self.set_status("已更新标签", true);
            }
            UiIntent::SetCardTitle { card_id, title } => {
                self.dispatch_command(Command::SetCardTitle {
                    card_id,
                    title,
                    now_ms: Self::now_ms(),
                })?;
                self.set_status("已更新节点标题", true);
            }
            UiIntent::SetCardsColor { card_ids, color } => {
                self.dispatch_command(Command::SetCardsColor {
                    card_ids,
                    color,
                    now_ms: Self::now_ms(),
                })?;
                self.set_status("已更新语义颜色（已同步文档高亮）", true);
            }
            UiIntent::BatchMoveMindMapNodesLive { moves } => {
                self.dispatch_command(Command::BatchMoveMindMapNodes { moves })?;
            }
            UiIntent::CommitBatchMindMapNodeMove { deltas } => {
                self.dispatch_command(Command::CommitBatchMindMapNodeMove { deltas })?;
            }
            UiIntent::BatchRemoveMindMapNodes { node_ids, cascade } => {
                self.dispatch_command(Command::BatchRemoveMindMapNodes { node_ids, cascade })?;
                self.set_status("已批量移出脑图节点（底层卡片与锚点已保留）", true);
            }
            UiIntent::GroupMindMapNodes {
                node_ids,
                group_title,
            } => {
                let events = self.dispatch_command(Command::GroupMindMapNodes {
                    node_ids,
                    group_title,
                    now_ms: Self::now_ms(),
                })?;
                if let Some(group_node) = events.iter().find_map(|ev| match ev {
                    DomainEvent::MindMapNodeCreated(node) => Some(node),
                    _ => None,
                }) {
                    self.selected_node_id = Some(group_node.id);
                    self.selected_card_id = Some(group_node.card_id);
                }
                self.set_status("已创建分组节点", true);
            }
            UiIntent::MergeCards {
                source_node_id,
                target_node_id,
            } => {
                self.dispatch_command(Command::MergeCards {
                    source_node_id,
                    target_node_id,
                    now_ms: Self::now_ms(),
                })?;
                self.selected_node_id = Some(target_node_id);
                if let Some(target_node) = self.state.snapshot().mindmap_nodes.get(&target_node_id)
                {
                    self.selected_card_id = Some(target_node.card_id);
                    self.focused_anchor_id = self
                        .state
                        .snapshot()
                        .cards
                        .get(&target_node.card_id)
                        .and_then(|c| c.anchor_id);
                }
                self.set_status("已合并卡片与原文锚点", true);
            }
            UiIntent::DetachMindMapNode { node_id } => {
                self.dispatch_command(Command::DetachMindMapNode { node_id })?;
                self.set_status("已脱离父级成为独立根节点", true);
            }
            UiIntent::ExpandMindMapPath { node_id } => {
                self.dispatch_command(Command::ExpandMindMapPath { node_id })?;
            }
            UiIntent::LocateAnchorInMindMap { anchor_id } => {
                if let Some(card_id) = self.state.card_for_anchor(anchor_id).map(|c| c.id) {
                    self.selected_card_id = Some(card_id);
                    self.focused_anchor_id = Some(anchor_id);
                    let target_node_id = self.state.nodes_for_card(card_id).first().map(|n| n.id);
                    if let Some(node_id) = target_node_id {
                        let events =
                            self.dispatch_command(Command::ExpandMindMapPath { node_id })?;
                        if !events.is_empty() {
                            let sizes = self.estimate_mindmap_node_sizes();
                            let positions = compute_forest_layout_with_sizes(
                                self.state.snapshot(),
                                &self.forest,
                                &LayoutConfig::default(),
                                &sizes,
                            );
                            if !positions.is_empty() {
                                let _ = self.dispatch_command(Command::ApplyMindMapLayoutSilent {
                                    positions,
                                });
                            }
                        }
                        self.selected_node_id = Some(node_id);
                        self.focus_mindmap_node_request = Some(node_id);
                    } else {
                        self.selected_node_id = None;
                        self.focus_sidebar_card_request = Some(card_id);
                        self.set_status(
                            "该摘录卡片已移出脑图，已在侧边栏卡片列表中为您定位",
                            false,
                        );
                    }
                }
            }
            UiIntent::CreateCardLink {
                source_id,
                target_id,
                label,
            } => {
                self.dispatch_command(Command::CreateCardLink {
                    source_id,
                    target_id,
                    label,
                    now_ms: Self::now_ms(),
                })?;
                self.set_status("已创建双链", true);
            }
            UiIntent::RemoveCardLink { link_id } => {
                self.dispatch_command(Command::RemoveCardLink { link_id })?;
                self.set_status("已移除双链", true);
            }
            UiIntent::DeleteCardPermanently { card_id } => {
                let candidate_hashes = self.collect_card_region_blob_hashes(card_id);
                self.dispatch_command(Command::DeleteCardPermanently { card_id })?;
                self.evict_unreferenced_blob_caches(&candidate_hashes);
                self.set_status("已彻底删除卡片及相关锚点", true);
            }
            UiIntent::RecropRegionAnchor {
                anchor_id,
                doc_id,
                page_idx,
                norm_rect,
            } => {
                if let Some((img_w, img_h, page_rgba)) =
                    self.cached_page_rgba.get(&(doc_id, page_idx)).cloned()
                {
                    let t0 = Instant::now();
                    let raw = gloss_doc::crop_rgba_raw(&page_rgba, img_w, img_h, norm_rect)?;
                    let crop_us = t0.elapsed().as_micros();
                    let raw_rgba: Arc<[u8]> = Arc::from(raw.rgba);

                    self.dispatch_command(Command::UpdateRegionAnchorRect {
                        anchor_id,
                        norm_rect,
                        image_blob_hash: raw.hash.clone(),
                        now_ms: Self::now_ms(),
                    })?;

                    self.decoded_blob_hashes.insert(raw.hash.clone());
                    self.blob_dimensions
                        .insert(raw.hash.clone(), [raw.width, raw.height]);
                    self.failed_blob_hashes.remove(&raw.hash);
                    self.pending_region_textures
                        .retain(|item| item.blob_hash != raw.hash);
                    self.pending_region_textures.push(PendingRegionTexture {
                        blob_hash: raw.hash.clone(),
                        width: raw.width,
                        height: raw.height,
                        rgba: Arc::clone(&raw_rgba),
                    });

                    let _ = self
                        .docs
                        .persist_cropped_png_async(raw.hash, raw.width, raw.height, raw_rgba);
                    tracing::debug!(
                        target: "gloss_app::perf",
                        crop_us,
                        total_main_thread_us = t0.elapsed().as_micros(),
                        width = raw.width,
                        height = raw.height,
                        "optimistic region anchor recropped on main thread"
                    );
                    self.set_status("已更新截图范围", true);
                } else {
                    self.docs.try_submit(DocRequest::RecropRegionAnchor {
                        doc_id,
                        page_idx,
                        anchor_id,
                        norm_rect,
                        now_ms: Self::now_ms(),
                    })?;
                    self.pending_doc_tasks += 1;
                }
            }
            UiIntent::RemoveDocument {
                doc_id,
                move_to_trash,
            } => {
                let file_path = self
                    .state
                    .snapshot()
                    .documents
                    .get(&doc_id)
                    .map(|doc| PathBuf::from(&doc.file_path));

                let mut moved_to_trash = false;
                if move_to_trash {
                    if let Some(src) = file_path {
                        let trash_dir = self.data_dir.join("trash");
                        moved_to_trash = move_file_to_trash(&src, &trash_dir)?.is_some();
                    }
                }

                self.dispatch_command(Command::RemoveDocument { doc_id })?;
                if move_to_trash {
                    if moved_to_trash {
                        self.set_status("已移除文档并将本地 PDF 移入回收目录", false);
                    } else {
                        self.set_status("已从文档库移除文档（本地原文件已不存在）", false);
                    }
                } else {
                    self.set_status("已从文档库移除文档（本地原文件未受影响）", false);
                }
            }
            UiIntent::Undo => {
                self.dispatch_command(Command::Undo)?;
                self.set_status("已撤销", false);
            }
            UiIntent::Redo => {
                self.dispatch_command(Command::Redo)?;
                self.set_status("已重做", false);
            }
        }
        Ok(())
    }

    /// Non-blockingly queues opening a PDF file at `path` on the background document worker.
    pub fn open_pdf_path(&mut self, path: impl AsRef<Path>) {
        let path_buf = path.as_ref().to_path_buf();
        let path_str = path_buf.to_string_lossy().into_owned();

        if let Some(existing_id) = self
            .state
            .snapshot()
            .documents
            .values()
            .find(|doc| doc.file_path == path_str)
            .map(|doc| doc.id)
        {
            self.activate_document_tab(existing_id);
            return;
        }

        match self.docs.try_submit(DocRequest::OpenDocument {
            doc_id: None,
            path: path_buf.clone(),
        }) {
            Ok(()) => {
                self.pending_open_started_at
                    .insert(path_buf, Instant::now());
                self.pending_doc_tasks += 1;
                self.set_status("正在打开 PDF 文档…", false);
            }
            Err(err) => {
                self.set_status(format!("打开文档队列失败：{err}"), false);
            }
        }
    }

    /// Non-blockingly scans `search_dir` on the background worker to relocate `doc_id` by fingerprint.
    pub fn relocate_doc_from_dir(&mut self, doc_id: DocumentId, search_dir: impl AsRef<Path>) {
        let Some(target) = self
            .state
            .snapshot()
            .documents
            .get(&doc_id)
            .map(|doc| doc.fingerprint.clone())
        else {
            self.set_status(format!("未找到文档：{doc_id}"), false);
            return;
        };

        match self.docs.try_submit(DocRequest::RelocateScan {
            doc_id,
            search_dir: search_dir.as_ref().to_path_buf(),
            target,
        }) {
            Ok(()) => {
                self.pending_doc_tasks += 1;
                self.set_status("正在扫描目录匹配文档指纹…", false);
            }
            Err(err) => {
                self.set_status(format!("提交重定位扫描失败：{err}"), false);
            }
        }
    }

    /// Non-blockingly scans the active vault folder metadata (`file_size` + `mtime_ns`) on the
    /// background worker without opening file contents or computing BLAKE3 hashes.
    pub fn refresh_vault_folder(&mut self) {
        let Some(vault_dir) = self.vault_dir.clone() else {
            return;
        };
        match self
            .docs
            .try_submit(DocRequest::ScanVaultMetadata { vault_dir })
        {
            Ok(()) => {
                self.pending_doc_tasks += 1;
            }
            Err(err) => {
                self.set_status(format!("提交工作文件夹扫描失败：{err}"), false);
            }
        }
    }

    /// Drains all completed background document and blob events without blocking.
    ///
    /// Returns `true` if domain state, selections, status, or pending GPU textures changed.
    pub fn poll_background_events(&mut self) -> bool {
        let mut changed = false;

        while let Some(resp) = self.docs.try_recv() {
            changed = true;
            match resp {
                DocResponse::DocumentOpened {
                    doc_id,
                    path,
                    title,
                    format,
                    page_count,
                    page_metrics,
                    fingerprint,
                    backend: _,
                } => {
                    self.pending_doc_tasks = self.pending_doc_tasks.saturating_sub(1);
                    let vault_rel_path = self.pending_vault_relative_paths.remove(&path);
                    let was_vault_discovered = vault_rel_path.is_some();
                    let is_pending_import = self
                        .pending_open_imported_path
                        .as_deref()
                        .is_some_and(|pending| self.paths_refer_to_same_doc(pending, &path));
                    if is_pending_import {
                        self.pending_open_imported_path = None;
                    }

                    if page_count == 0 || page_metrics.is_empty() {
                        if let Some(id) = doc_id {
                            self.open_requested_doc_ids.remove(&id);
                        }
                        self.set_status("无法打开文档：PDF 页数为 0 或内容已损坏", false);
                        continue;
                    }

                    let page_sizes_pt: Vec<[f32; 2]> = page_metrics
                        .iter()
                        .map(|m| [m.width_pt, m.height_pt])
                        .collect();
                    let path_str = path.to_string_lossy().into_owned();
                    let existing_id = doc_id
                        .and_then(|id| self.state.snapshot().documents.get(&id).map(|doc| doc.id))
                        .or_else(|| self.find_registered_doc_by_path(&path));

                    if let Some(existing_id) = existing_id {
                        if doc_id != Some(existing_id) {
                            if is_pending_import {
                                self.pending_open_imported_path = Some(path.clone());
                            }
                            self.open_requested_doc_ids.insert(existing_id);
                            if self
                                .docs
                                .try_submit(DocRequest::OpenDocument {
                                    doc_id: Some(existing_id),
                                    path,
                                })
                                .is_ok()
                            {
                                self.pending_doc_tasks += 1;
                            }
                            continue;
                        }

                        let current_page_count = self
                            .state
                            .snapshot()
                            .documents
                            .get(&existing_id)
                            .map_or(0, |d| d.page_count);
                        if current_page_count != page_count {
                            let _ = self.dispatch_command(Command::UpdateDocumentMetadata {
                                doc_id: existing_id,
                                page_count,
                            });
                        }

                        self.open_requested_doc_ids.insert(existing_id);
                        self.loaded_doc_ids.insert(existing_id);
                        self.doc_page_metrics.insert(existing_id, page_metrics);
                        self.doc_page_sizes_pt.insert(existing_id, page_sizes_pt);
                        self.page_render_errors
                            .retain(|&(d, _), _| d != existing_id);
                        if is_pending_import && self.active_doc_id != Some(existing_id) {
                            self.ensure_doc_in_tabs(existing_id);
                            self.cancel_all_page_renders();
                            self.desired_render_pages.clear();
                            self.desired_render_plan.clear();
                            self.desired_render_sub_rects.clear();
                            self.active_doc_id = Some(existing_id);
                            self.active_page_idx = 0;
                            self.visible_page_range = (0, 0);
                            self.window_page_range = (0, 0);
                            self.focused_anchor_id = None;
                            self.scroll_to_target = None;
                            self.pending_page_texture = None;
                            self.pending_page_textures.clear();
                        } else if self.active_doc_id.is_none() {
                            self.ensure_doc_in_tabs(existing_id);
                            self.active_doc_id = Some(existing_id);
                            self.active_page_idx = 0;
                            self.visible_page_range = (0, 0);
                            self.window_page_range = (0, 0);
                        }
                        if let Some(started_at) = self.pending_open_started_at.remove(&path) {
                            self.doc_open_started_at
                                .entry(existing_id)
                                .or_insert(started_at);
                        }
                        if self.active_doc_id == Some(existing_id) {
                            self.sync_active_page_errors();
                            self.ensure_doc_in_tabs(existing_id);
                            let max_page = self
                                .state
                                .snapshot()
                                .documents
                                .get(&existing_id)
                                .map_or(0, |d| d.page_count.saturating_sub(1));
                            self.active_page_idx = self.active_page_idx.min(max_page);
                            if !self.desired_render_plan.is_empty() {
                                self.sync_active_render_window(existing_id);
                                let vp_gen = self.docs.current_viewport_gen();
                                self.submit_desired_page_renders(existing_id, vp_gen);
                            } else {
                                self.request_active_page_render();
                            }
                        }
                        self.set_status(format!("已打开文档「{title}」"), false);
                    } else {
                        let relative_path = vault_rel_path
                            .or_else(|| self.compute_relative_path_if_in_vault(&path));
                        match self.dispatch_command(Command::RegisterDocument {
                            doc_id,
                            title: title.clone(),
                            file_path: path_str,
                            relative_path,
                            format,
                            page_count,
                            fingerprint,
                            now_ms: Self::now_ms(),
                        }) {
                            Ok(events) => {
                                let registered_id = events.iter().find_map(|ev| match ev {
                                    DomainEvent::DocumentRegistered(doc) => Some(doc.id),
                                    _ => None,
                                });
                                if let Some(new_doc_id) = registered_id {
                                    if let Some(started_at) =
                                        self.pending_open_started_at.remove(&path)
                                    {
                                        self.doc_open_started_at.insert(new_doc_id, started_at);
                                    }
                                    self.open_requested_doc_ids.insert(new_doc_id);
                                    self.loaded_doc_ids.insert(new_doc_id);
                                    self.doc_page_metrics.insert(new_doc_id, page_metrics);
                                    self.doc_page_sizes_pt.insert(new_doc_id, page_sizes_pt);
                                    self.page_render_errors.retain(|&(d, _), _| d != new_doc_id);
                                    if is_pending_import
                                        || !was_vault_discovered
                                        || self.active_doc_id.is_none()
                                    {
                                        self.ensure_doc_in_tabs(new_doc_id);
                                        self.cancel_all_page_renders();
                                        self.desired_render_pages.clear();
                                        self.desired_render_plan.clear();
                                        self.desired_render_sub_rects.clear();
                                        self.active_doc_id = Some(new_doc_id);
                                        self.active_page_idx = 0;
                                        self.visible_page_range = (0, 0);
                                        self.window_page_range = (0, 0);
                                        self.sync_active_page_errors();
                                        self.focused_anchor_id = None;
                                        self.scroll_to_target = None;
                                        self.pending_page_texture = None;
                                        self.pending_page_textures.clear();
                                        self.request_active_page_render();
                                    }
                                }
                                if was_vault_discovered && !is_pending_import {
                                    self.set_status(
                                        format!("已同步工作文件夹文档「{title}」"),
                                        false,
                                    );
                                } else {
                                    self.set_status(format!("已打开文档「{title}」"), false);
                                }
                            }
                            Err(err) => {
                                self.set_status(format!("注册文档失败：{err}"), false);
                            }
                        }
                    }
                }
                DocResponse::PageRendered {
                    doc_id,
                    page_idx,
                    zoom_thousandths,
                    width,
                    height,
                    rgba,
                    cache_hit: _,
                    pass,
                    sub_rect,
                } => {
                    if let Some(started_at) = self.doc_open_started_at.remove(&doc_id) {
                        tracing::info!(
                            target: "gloss_app::perf",
                            doc_open_first_paint_ms = started_at.elapsed().as_secs_f64() * 1000.0,
                            pdf_cache_bytes = self.docs.cache_bytes(),
                            "document first paint"
                        );
                    }

                    let mut matched_inflight_base_scale_t: Option<u32> = None;
                    let matches_inflight =
                        self.inflight_page_renders
                            .get(&page_idx)
                            .is_some_and(|entry| {
                                entry.doc_id == doc_id
                                    && entry.zoom_thousandths == zoom_thousandths
                                    && entry.pass == pass
                                    && entry.sub_rect == sub_rect
                            });
                    if matches_inflight {
                        if let Some(entry) = self.inflight_page_renders.remove(&page_idx) {
                            matched_inflight_base_scale_t = Some(entry.base_scale_t);
                        }
                    }
                    if self.active_doc_id == Some(doc_id)
                        && page_idx == self.active_page_idx
                        && !self.inflight_page_renders.contains_key(&page_idx)
                    {
                        self.waiting_active_page_render = false;
                    }
                    if self
                        .page_render_errors
                        .remove(&(doc_id, page_idx))
                        .is_some()
                    {
                        self.sync_active_page_errors();
                    }
                    self.render_cancel_retries.remove(&(doc_id, page_idx));

                    if self.active_doc_id == Some(doc_id) {
                        let desired_item = self
                            .desired_render_plan
                            .iter()
                            .find(|item| item.page_idx == page_idx)
                            .copied();
                        let desired_sub = self.desired_render_sub_rects.get(&page_idx).copied();
                        let sub_ok = match pass {
                            RenderPass::HiResPass2 => desired_sub == sub_rect,
                            RenderPass::PreviewPass1 | RenderPass::PrefetchPreview => {
                                sub_rect.is_none()
                            }
                        };
                        let matches_desired = desired_item.is_some_and(|item| {
                            Self::expected_pass_zoom_thousandths(item.scale, pass)
                                == zoom_thousandths
                                && sub_ok
                        }) || self
                            .desired_render_pages
                            .get(&page_idx)
                            .is_some_and(|&(_, want_scale)| {
                                Self::expected_pass_zoom_thousandths(want_scale, pass)
                                    == zoom_thousandths
                                    && sub_ok
                            });
                        let in_window = self.window_page_range.0 <= self.window_page_range.1
                            && page_idx >= self.window_page_range.0
                            && page_idx <= self.window_page_range.1
                            && self.desired_render_plan.is_empty()
                            && Self::expected_pass_zoom_thousandths(
                                self.effective_render_scale(),
                                pass,
                            ) == zoom_thousandths
                            && sub_ok;
                        let matches_active = self.active_page_idx == page_idx
                            && Self::expected_pass_zoom_thousandths(
                                self.effective_render_scale(),
                                pass,
                            ) == zoom_thousandths
                            && sub_ok;

                        if matches_inflight || matches_desired || in_window || matches_active {
                            let resolved_base_scale_t = matched_inflight_base_scale_t
                                .or_else(|| {
                                    desired_item.map(|item| Self::zoom_to_thousandths(item.scale))
                                })
                                .or_else(|| {
                                    self.desired_render_pages.get(&page_idx).map(|&(wt, _)| wt)
                                })
                                .unwrap_or_else(|| {
                                    if pass == RenderPass::HiResPass2 {
                                        zoom_thousandths
                                    } else {
                                        self.render_scale_thousandths()
                                    }
                                });

                            let would_downgrade_existing = self
                                .rendered_page_scales
                                .get(&(doc_id, page_idx))
                                .is_some_and(|rec| {
                                    rec.base_scale_t == resolved_base_scale_t
                                        && rec.sub_rect == desired_sub
                                        && rec.pass.quality_rank() > pass.quality_rank()
                                });

                            if !would_downgrade_existing {
                                self.rendered_page_scales.insert(
                                    (doc_id, page_idx),
                                    RenderedPageRecord {
                                        base_scale_t: resolved_base_scale_t,
                                        zoom_thousandths,
                                        pass,
                                        sub_rect,
                                    },
                                );
                                if sub_rect.is_none() && page_idx == self.active_page_idx {
                                    self.cached_page_rgba.insert(
                                        (doc_id, page_idx),
                                        (width, height, Arc::clone(&rgba)),
                                    );
                                }
                                self.prune_cached_page_rgba();
                                let update = PendingTextureUpdate {
                                    doc_id,
                                    page_idx,
                                    zoom_thousandths,
                                    width,
                                    height,
                                    rgba,
                                    pass,
                                    sub_rect,
                                };
                                self.pending_page_textures.retain(|item| {
                                    !(item.doc_id == doc_id && item.page_idx == page_idx)
                                });
                                self.pending_page_textures.push(update.clone());
                                if page_idx == self.active_page_idx {
                                    self.waiting_active_page_render =
                                        self.inflight_page_renders.contains_key(&page_idx);
                                    self.pending_page_texture = Some(update);
                                }
                            }
                        }
                    }
                }
                DocResponse::PageRenderCancelled {
                    doc_id,
                    page_idx,
                    zoom_thousandths,
                    pass,
                    sub_rect,
                } => {
                    let mut retry_unexpected_cancel = false;
                    let matches_inflight =
                        self.inflight_page_renders
                            .get(&page_idx)
                            .is_some_and(|entry| {
                                entry.doc_id == doc_id
                                    && entry.zoom_thousandths == zoom_thousandths
                                    && entry.pass == pass
                                    && entry.sub_rect == sub_rect
                            });
                    if matches_inflight {
                        if let Some(entry) = self.inflight_page_renders.remove(&page_idx) {
                            if !entry.cancel.is_cancelled()
                                && entry.submit_vp_gen == self.docs.current_viewport_gen()
                                && self.active_doc_id == Some(doc_id)
                                && self.loaded_doc_ids.contains(&doc_id)
                                && page_idx >= self.window_page_range.0
                                && page_idx <= self.window_page_range.1
                                && !self.page_render_errors.contains_key(&(doc_id, page_idx))
                            {
                                let count = self
                                    .render_cancel_retries
                                    .entry((doc_id, page_idx))
                                    .or_insert(0);
                                if *count < 8 {
                                    *count = count.saturating_add(1);
                                    retry_unexpected_cancel = true;
                                }
                            }
                        }
                    }
                    if retry_unexpected_cancel {
                        self.pending_render_retry = true;
                    }
                    if self.active_doc_id == Some(doc_id)
                        && page_idx == self.active_page_idx
                        && !self.inflight_page_renders.contains_key(&page_idx)
                    {
                        self.waiting_active_page_render = false;
                    }
                }
                DocResponse::PageRenderFailed {
                    doc_id,
                    page_idx,
                    zoom_thousandths: _,
                    pass: _,
                    sub_rect: _,
                    error,
                } => {
                    if self
                        .inflight_page_renders
                        .get(&page_idx)
                        .is_some_and(|entry| entry.doc_id == doc_id)
                    {
                        self.inflight_page_renders.remove(&page_idx);
                    }
                    self.render_cancel_retries.remove(&(doc_id, page_idx));
                    if self.active_doc_id == Some(doc_id) && page_idx == self.active_page_idx {
                        self.waiting_active_page_render = false;
                    }
                    if self.state.snapshot().documents.contains_key(&doc_id)
                        || self.active_doc_id == Some(doc_id)
                    {
                        self.page_render_errors
                            .insert((doc_id, page_idx), error.clone());
                        self.sync_active_page_errors();
                        self.set_status(format!("第 {} 页渲染失败：{error}", page_idx + 1), false);
                    }
                }
                DocResponse::TextExtracted { .. } => {
                    self.pending_doc_tasks = self.pending_doc_tasks.saturating_sub(1);
                }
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
                    self.pending_doc_tasks = self.pending_doc_tasks.saturating_sub(1);
                    self.failed_blob_hashes.remove(&blob_hash);
                    let valid_mindmap = self.sanitize_mindmap_spec(mindmap);
                    match self.dispatch_command(Command::CreateRegionExcerpt {
                        doc_id,
                        page_idx,
                        norm_rect,
                        image_blob_hash: blob_hash,
                        caption,
                        note_markdown,
                        mindmap: valid_mindmap,
                        now_ms,
                    }) {
                        Ok(_) => {
                            self.set_status("已创建区域截图摘录", true);
                        }
                        Err(err) => {
                            self.set_status(format!("创建区域截图摘录失败：{err}"), false);
                        }
                    }
                }
                DocResponse::RegionAnchorRecropped {
                    anchor_id,
                    norm_rect,
                    blob_hash,
                    now_ms,
                } => {
                    self.pending_doc_tasks = self.pending_doc_tasks.saturating_sub(1);
                    self.failed_blob_hashes.remove(&blob_hash);
                    match self.dispatch_command(Command::UpdateRegionAnchorRect {
                        anchor_id,
                        norm_rect,
                        image_blob_hash: blob_hash,
                        now_ms,
                    }) {
                        Ok(_) => {
                            self.set_status("已更新截图范围", true);
                        }
                        Err(err) => {
                            self.set_status(format!("更新截图范围失败：{err}"), false);
                        }
                    }
                }
                DocResponse::RelocateResult {
                    doc_id,
                    matched_path,
                } => {
                    self.pending_doc_tasks = self.pending_doc_tasks.saturating_sub(1);
                    match matched_path {
                        Some(path) => {
                            let new_path = path.to_string_lossy().into_owned();
                            let new_relative_path = self.compute_relative_path_if_in_vault(&path);
                            match self.dispatch_command(Command::RelocateDocument {
                                doc_id,
                                new_path,
                                new_relative_path,
                            }) {
                                Ok(_) => {
                                    self.loaded_doc_ids.remove(&doc_id);
                                    self.open_requested_doc_ids.insert(doc_id);
                                    match self.docs.try_submit(DocRequest::OpenDocument {
                                        doc_id: Some(doc_id),
                                        path,
                                    }) {
                                        Ok(()) => {
                                            self.pending_doc_tasks += 1;
                                            self.set_status("已自动重新定位文档路径", false);
                                        }
                                        Err(err) => {
                                            self.set_status(
                                                format!("已更新路径，但重新打开文档失败：{err}"),
                                                false,
                                            );
                                        }
                                    }
                                }
                                Err(err) => {
                                    self.set_status(format!("重定位文档路径失败：{err}"), false);
                                }
                            }
                        }
                        None => {
                            self.set_status("未在所选目录找到指纹匹配的 PDF", false);
                        }
                    }
                }
                DocResponse::VaultFolderScanned { vault_dir, pdfs } => {
                    self.pending_doc_tasks = self.pending_doc_tasks.saturating_sub(1);
                    if self.vault_dir.as_deref() != Some(vault_dir.as_path()) {
                        continue;
                    }

                    let discovered_abs_paths: HashSet<String> = pdfs
                        .iter()
                        .map(|pdf| pdf.abs_path.to_string_lossy().into_owned())
                        .collect();
                    let mut matched_doc_ids: HashSet<DocumentId> = HashSet::new();
                    let mut healed_count: usize = 0;

                    for pdf in pdfs {
                        let abs_str = pdf.abs_path.to_string_lossy().into_owned();

                        let existing_by_path = self
                            .state
                            .snapshot()
                            .documents
                            .values()
                            .find(|doc| {
                                doc.file_path == abs_str
                                    || doc.relative_path.as_deref()
                                        == Some(pdf.relative_path.as_str())
                            })
                            .map(|doc| (doc.id, doc.file_path.clone(), doc.relative_path.clone()));

                        if let Some((doc_id, old_path, old_rel)) = existing_by_path {
                            matched_doc_ids.insert(doc_id);
                            self.doc_path_exists.insert(doc_id, true);
                            if old_path != abs_str
                                || old_rel.as_deref() != Some(pdf.relative_path.as_str())
                            {
                                let _ = self.dispatch_command(Command::RelocateDocument {
                                    doc_id,
                                    new_path: abs_str,
                                    new_relative_path: Some(pdf.relative_path),
                                });
                            }
                            continue;
                        }

                        let existing_by_fp = self
                            .state
                            .snapshot()
                            .documents
                            .values()
                            .find(|doc| {
                                doc.fingerprint == pdf.fingerprint
                                    && !matched_doc_ids.contains(&doc.id)
                                    && !discovered_abs_paths.contains(&doc.file_path)
                            })
                            .map(|doc| doc.id);

                        if let Some(doc_id) = existing_by_fp {
                            matched_doc_ids.insert(doc_id);
                            if self
                                .dispatch_command(Command::RelocateDocument {
                                    doc_id,
                                    new_path: abs_str,
                                    new_relative_path: Some(pdf.relative_path),
                                })
                                .is_ok()
                            {
                                self.doc_path_exists.insert(doc_id, true);
                                self.loaded_doc_ids.remove(&doc_id);
                                self.open_requested_doc_ids.remove(&doc_id);
                                if self.active_doc_id == Some(doc_id) {
                                    self.ensure_doc_open(doc_id);
                                }
                                healed_count += 1;
                            }
                            continue;
                        }

                        let is_pending_import = self
                            .pending_open_imported_path
                            .as_deref()
                            .is_some_and(|pending| {
                                self.paths_refer_to_same_doc(pending, &pdf.abs_path)
                            });

                        match self.dispatch_command(Command::RegisterDocument {
                            doc_id: None,
                            title: pdf.title,
                            file_path: abs_str,
                            relative_path: Some(pdf.relative_path),
                            format: pdf.format,
                            page_count: 0,
                            fingerprint: pdf.fingerprint,
                            now_ms: Self::now_ms(),
                        }) {
                            Ok(events) => {
                                if let Some(new_doc_id) = events.iter().find_map(|ev| match ev {
                                    DomainEvent::DocumentRegistered(doc) => Some(doc.id),
                                    _ => None,
                                }) {
                                    matched_doc_ids.insert(new_doc_id);
                                    self.doc_path_exists.insert(new_doc_id, true);
                                    if is_pending_import {
                                        self.pending_open_imported_path = None;
                                        self.activate_document_tab(new_doc_id);
                                    }
                                }
                            }
                            Err(err) => {
                                self.set_status(format!("注册文档失败：{err}"), false);
                            }
                        }
                    }

                    // Refresh existence flags for all documents so missing vault files display "缺失".
                    let doc_checks: Vec<(DocumentId, bool)> = self
                        .state
                        .snapshot()
                        .documents
                        .values()
                        .map(|doc| {
                            let in_vault = Path::new(&doc.file_path).starts_with(&vault_dir)
                                || doc.relative_path.is_some();
                            let exists = if in_vault {
                                discovered_abs_paths.contains(&doc.file_path)
                            } else {
                                Path::new(&doc.file_path).exists()
                            };
                            (doc.id, exists)
                        })
                        .collect();
                    for (doc_id, exists) in doc_checks {
                        self.doc_path_exists.insert(doc_id, exists);
                    }

                    if healed_count > 0 {
                        self.set_status(
                            format!("已自动修复 {healed_count} 份移动的文档路径"),
                            false,
                        );
                    }
                }
                DocResponse::VaultMetadataScanned {
                    vault_dir,
                    files,
                    scan_ms,
                } => {
                    self.pending_doc_tasks = self.pending_doc_tasks.saturating_sub(1);
                    if self.vault_dir.as_deref() != Some(vault_dir.as_path()) {
                        continue;
                    }

                    tracing::info!(
                        target: "gloss_app::perf",
                        vault_scan_ms = scan_ms,
                        file_count = files.len(),
                        "incremental vault metadata scan"
                    );

                    let discovered_abs_paths: HashSet<String> = files
                        .iter()
                        .map(|meta| meta.abs_path.to_string_lossy().into_owned())
                        .collect();
                    let mut matched_doc_ids: HashSet<DocumentId> = HashSet::new();
                    let mut healed_count: usize = 0;

                    for meta in files {
                        let abs_str = meta.abs_path.to_string_lossy().into_owned();

                        let existing_by_path = self
                            .state
                            .snapshot()
                            .documents
                            .values()
                            .find(|doc| {
                                doc.file_path == abs_str
                                    || doc.relative_path.as_deref()
                                        == Some(meta.relative_path.as_str())
                            })
                            .map(|doc| (doc.id, doc.file_path.clone(), doc.relative_path.clone()));

                        if let Some((doc_id, old_path, old_rel)) = existing_by_path {
                            matched_doc_ids.insert(doc_id);
                            self.doc_path_exists.insert(doc_id, true);
                            self.vault_file_meta_cache.insert(
                                meta.relative_path.clone(),
                                (meta.file_size, meta.mtime_ns),
                            );
                            if old_path != abs_str
                                || old_rel.as_deref() != Some(meta.relative_path.as_str())
                            {
                                let _ = self.dispatch_command(Command::RelocateDocument {
                                    doc_id,
                                    new_path: abs_str,
                                    new_relative_path: Some(meta.relative_path),
                                });
                            }
                            continue;
                        }

                        let meta_fp = DocumentFingerprint {
                            file_size: meta.file_size,
                            head_tail_blake3: format!("meta-{}-{}", meta.file_size, meta.mtime_ns),
                        };

                        let missing_same_size: Vec<(DocumentId, DocumentFingerprint)> = self
                            .state
                            .snapshot()
                            .documents
                            .values()
                            .filter(|doc| {
                                doc.fingerprint.file_size == meta.file_size
                                    && !matched_doc_ids.contains(&doc.id)
                                    && !discovered_abs_paths.contains(&doc.file_path)
                            })
                            .map(|doc| (doc.id, doc.fingerprint.clone()))
                            .collect();

                        let healed_doc_id = if missing_same_size.is_empty() {
                            None
                        } else if let Some((doc_id, _)) =
                            missing_same_size.iter().find(|(_, fp)| *fp == meta_fp)
                        {
                            Some(*doc_id)
                        } else {
                            let has_hashed_candidate = missing_same_size
                                .iter()
                                .any(|(_, fp)| !fp.head_tail_blake3.starts_with("meta-"));
                            if has_hashed_candidate {
                                compute_file_fingerprint(&meta.abs_path)
                                    .ok()
                                    .and_then(|fp| {
                                        missing_same_size
                                            .iter()
                                            .find(|(_, cand_fp)| *cand_fp == fp)
                                            .map(|(doc_id, _)| *doc_id)
                                    })
                            } else {
                                None
                            }
                        };

                        if let Some(doc_id) = healed_doc_id {
                            matched_doc_ids.insert(doc_id);
                            self.vault_file_meta_cache.insert(
                                meta.relative_path.clone(),
                                (meta.file_size, meta.mtime_ns),
                            );
                            if self
                                .dispatch_command(Command::RelocateDocument {
                                    doc_id,
                                    new_path: abs_str,
                                    new_relative_path: Some(meta.relative_path),
                                })
                                .is_ok()
                            {
                                self.doc_path_exists.insert(doc_id, true);
                                self.loaded_doc_ids.remove(&doc_id);
                                self.open_requested_doc_ids.remove(&doc_id);
                                if self.active_doc_id == Some(doc_id) {
                                    self.ensure_doc_open(doc_id);
                                }
                                healed_count += 1;
                            }
                            continue;
                        }

                        let is_pending_import = self
                            .pending_open_imported_path
                            .as_deref()
                            .is_some_and(|pending| {
                                self.paths_refer_to_same_doc(pending, &meta.abs_path)
                            });

                        self.vault_file_meta_cache
                            .insert(meta.relative_path.clone(), (meta.file_size, meta.mtime_ns));

                        match self.dispatch_command(Command::RegisterDocument {
                            doc_id: None,
                            title: meta.title,
                            file_path: abs_str,
                            relative_path: Some(meta.relative_path),
                            format: meta.format,
                            page_count: 0,
                            fingerprint: meta_fp,
                            now_ms: Self::now_ms(),
                        }) {
                            Ok(events) => {
                                if let Some(new_doc_id) = events.iter().find_map(|ev| match ev {
                                    DomainEvent::DocumentRegistered(doc) => Some(doc.id),
                                    _ => None,
                                }) {
                                    matched_doc_ids.insert(new_doc_id);
                                    self.doc_path_exists.insert(new_doc_id, true);
                                    if is_pending_import {
                                        self.pending_open_imported_path = None;
                                        self.activate_document_tab(new_doc_id);
                                    }
                                }
                            }
                            Err(err) => {
                                self.set_status(format!("注册文档失败：{err}"), false);
                            }
                        }
                    }

                    // Refresh existence flags for all documents so missing vault files display "缺失".
                    let doc_checks: Vec<(DocumentId, bool)> = self
                        .state
                        .snapshot()
                        .documents
                        .values()
                        .map(|doc| {
                            let in_vault = Path::new(&doc.file_path).starts_with(&vault_dir)
                                || doc.relative_path.is_some();
                            let exists = if in_vault {
                                discovered_abs_paths.contains(&doc.file_path)
                            } else {
                                Path::new(&doc.file_path).exists()
                            };
                            (doc.id, exists)
                        })
                        .collect();
                    for (doc_id, exists) in doc_checks {
                        self.doc_path_exists.insert(doc_id, exists);
                    }

                    if healed_count > 0 {
                        self.set_status(
                            format!("已自动修复 {healed_count} 份移动的文档路径"),
                            false,
                        );
                    }
                }
                DocResponse::DocumentsImported {
                    vault_dir,
                    imported,
                    errors,
                } => {
                    self.pending_doc_tasks = self.pending_doc_tasks.saturating_sub(1);
                    if self.vault_dir.as_deref() != Some(vault_dir.as_path()) {
                        continue;
                    }

                    let copied_count = imported
                        .iter()
                        .filter(|o| {
                            matches!(
                                o,
                                ImportOutcome::Copied(_) | ImportOutcome::CopiedRenamed(_)
                            )
                        })
                        .count();
                    let reused_count = imported
                        .iter()
                        .filter(|o| {
                            matches!(
                                o,
                                ImportOutcome::ReusedDuplicate(_)
                                    | ImportOutcome::AlreadyInVault(_)
                            )
                        })
                        .count();
                    let total_ok = imported.len();
                    let err_count = errors.len();

                    let status = if total_ok == 0 && err_count > 0 {
                        format!("导入失败（{err_count} 个文件不支持或无法读取）")
                    } else if total_ok == 0 {
                        "未导入任何文档".to_owned()
                    } else if copied_count == 0 && reused_count > 0 {
                        if err_count > 0 {
                            format!(
                                "文档已存在，直接复用（{reused_count} 份）；另有 {err_count} 个文件导入失败"
                            )
                        } else if reused_count == 1 {
                            "文档已存在，直接复用".to_owned()
                        } else {
                            format!("{reused_count} 份文档已存在，直接复用")
                        }
                    } else if err_count > 0 {
                        format!("已导入 {total_ok} 份文档（{err_count} 个文件失败）")
                    } else {
                        format!("已导入 {total_ok} 份文档")
                    };
                    self.set_status(status, false);

                    if let Some(last_outcome) = imported.last() {
                        let target_path = last_outcome.path().to_path_buf();
                        if let Some(existing_doc_id) =
                            self.find_registered_doc_by_path(&target_path)
                        {
                            self.pending_open_imported_path = None;
                            self.activate_document_tab(existing_doc_id);
                        } else {
                            self.pending_open_imported_path = Some(target_path);
                        }
                    }

                    self.refresh_vault_folder();
                }
                DocResponse::RequestFailed { context, error } => {
                    if context.starts_with("render_page(") {
                        self.waiting_active_page_render = false;
                        if let Some(page_idx) = parse_failed_render_page_idx(&context) {
                            self.inflight_page_renders.remove(&page_idx);
                            if let Some(doc_id) = self.active_doc_id {
                                self.page_render_errors
                                    .insert((doc_id, page_idx), error.clone());
                                self.sync_active_page_errors();
                            }
                        } else {
                            self.inflight_page_renders.clear();
                        }
                    } else {
                        self.pending_doc_tasks = self.pending_doc_tasks.saturating_sub(1);
                    }
                    if context.starts_with("open_document(") {
                        if let Some(path_str) = context
                            .strip_prefix("open_document(")
                            .and_then(|s| s.strip_suffix(')'))
                        {
                            let failed_path = Path::new(path_str);
                            self.pending_vault_relative_paths.remove(failed_path);
                            if self
                                .pending_open_imported_path
                                .as_deref()
                                .is_some_and(|p| self.paths_refer_to_same_doc(p, failed_path))
                            {
                                self.pending_open_imported_path = None;
                            }
                        }
                        // Allow future selection attempts to retry opening if file appears later.
                        if let Some(active_id) = self.active_doc_id {
                            if !self.loaded_doc_ids.contains(&active_id) {
                                self.open_requested_doc_ids.remove(&active_id);
                            }
                        }
                    }
                    if context.starts_with("extract_text(")
                        && error.contains("no characters matched")
                    {
                        self.set_status("所选区域未检测到可选中文本", false);
                    } else if context.starts_with("open_document(")
                        && (error.contains("0 pages") || error.contains("invalid PDF"))
                    {
                        self.set_status("无法打开文档：PDF 页数为 0 或内容已损坏", false);
                    } else {
                        self.set_status(format!("操作失败（{context}）：{error}"), false);
                    }
                }
            }
        }

        while let Some((hash, result)) = self.blob_loader.try_recv() {
            self.inflight_blob_count = self.inflight_blob_count.saturating_sub(1);
            self.queued_blob_hashes.remove(&hash);
            changed = true;
            match result {
                Ok((width, height, rgba)) => {
                    self.failed_blob_hashes.remove(&hash);
                    self.decoded_blob_hashes.insert(hash.clone());
                    self.blob_dimensions.insert(hash.clone(), [width, height]);
                    self.pending_region_textures
                        .retain(|item| item.blob_hash != hash);
                    self.pending_region_textures.push(PendingRegionTexture {
                        blob_hash: hash,
                        width,
                        height,
                        rgba: Arc::from(rgba),
                    });
                }
                Err(err) => {
                    self.failed_blob_hashes.insert(hash);
                    self.set_status(format!("加载截图预览失败：{err}"), false);
                }
            }
        }

        if self.pending_render_retry {
            self.pending_render_retry = false;
            if let Some(doc_id) = self.active_doc_id {
                if !self.desired_render_plan.is_empty() {
                    let vp_gen = self.docs.current_viewport_gen();
                    self.submit_desired_page_renders(doc_id, vp_gen);
                } else {
                    self.request_active_page_render();
                }
            }
        }

        changed
    }

    /// Triggers non-blocking background downsampled PNG decoding ONLY for currently visible mindmap
    /// cards (`visible_card_ids`) plus the currently selected card (`selected_card_id`).
    pub fn queue_missing_card_region_blobs(&mut self, visible_card_ids: &BTreeSet<CardId>) {
        let hashes_to_request: Vec<String> = {
            let snapshot = self.state.snapshot();
            let mut seen = HashSet::new();
            let mut pending = Vec::new();
            for card_id in visible_card_ids
                .iter()
                .copied()
                .chain(self.selected_card_id)
            {
                let Some(card) = snapshot.cards.get(&card_id) else {
                    continue;
                };
                for anchor_id in card.all_anchor_ids() {
                    if let Some(anchor) = snapshot.anchors.get(&anchor_id) {
                        if let AnchorPayload::Region {
                            image_blob_hash, ..
                        } = &anchor.payload
                        {
                            if !image_blob_hash.is_empty()
                                && !self.decoded_blob_hashes.contains(image_blob_hash)
                                && !self.queued_blob_hashes.contains(image_blob_hash)
                                && !self.failed_blob_hashes.contains(image_blob_hash)
                                && seen.insert(image_blob_hash.clone())
                            {
                                pending.push(image_blob_hash.clone());
                            }
                        }
                    }
                }
            }
            pending
        };

        for hash in hashes_to_request {
            self.queued_blob_hashes.insert(hash.clone());
            self.inflight_blob_count += 1;
            self.blob_loader.request(hash);
        }
    }

    /// Triggers non-blocking background PNG decoding for all cards with uncached region anchors.
    pub fn request_all_card_region_previews(&mut self) {
        let all_card_ids: BTreeSet<CardId> = self.state.snapshot().cards.keys().copied().collect();
        self.queue_missing_card_region_blobs(&all_card_ids);
    }

    /// Triggers asynchronous background PNG decoding for any uncached region anchors.
    pub fn request_region_preview_if_needed(&mut self) {
        self.request_all_card_region_previews();
    }

    /// Flushes all pending asynchronous PNG blob writes and SQLite storage transactions synchronously.
    pub fn flush_storage(&self) -> Result<(), AppError> {
        let _ = self.docs.flush_blobs();
        self.storage.flush()?;
        Ok(())
    }

    /// Projects current controller state into a read-only [`UiViewModel`] for rendering.
    #[must_use]
    pub fn view_model<'a>(
        &'a self,
        page_tex: Option<PageTextureView>,
        active_page_textures: &'a HashMap<u32, PageTextureView>,
        region_tex: Option<RegionPreview<'a>>,
        card_region_textures: &'a HashMap<CardId, CardRegionTexture>,
    ) -> UiViewModel<'a> {
        let active_page_size_pt = self.active_doc_id.and_then(|doc_id| {
            self.doc_page_metrics
                .get(&doc_id)
                .and_then(|metrics| metrics.get(self.active_page_idx as usize))
                .map(|m| [m.width_pt, m.height_pt])
        });
        let active_doc_page_sizes_pt: &[[f32; 2]] = self
            .active_doc_id
            .and_then(|doc_id| self.doc_page_sizes_pt.get(&doc_id))
            .map_or(&[], Vec::as_slice);

        UiViewModel {
            snapshot: self.state.snapshot(),
            forest: &self.forest,
            link_index: &self.link_index,
            active_doc_id: self.active_doc_id,
            open_doc_tabs: &self.open_doc_tabs,
            active_page_idx: self.active_page_idx,
            active_page_size_pt,
            active_doc_page_sizes_pt,
            fit_to_width: self.fit_to_width,
            zoom: self.zoom,
            active_page_texture: page_tex,
            active_page_textures,
            active_page_errors: Some(&self.active_page_errors),
            region_preview: region_tex,
            card_region_textures,
            doc_path_exists: &self.doc_path_exists,
            vault_dir_name: self.vault_dir_name.as_deref(),
            vault_dir_path: self.vault_dir_path.as_deref(),
            scroll_to_target: self.scroll_to_target,
            focused_anchor_id: self.focused_anchor_id,
            selected_card_id: self.selected_card_id,
            selected_node_id: self.selected_node_id,
            focus_mindmap_node_request: self.focus_mindmap_node_request,
            focus_sidebar_card_request: self.focus_sidebar_card_request,
            can_undo: self.state.can_undo(),
            can_redo: self.state.can_redo(),
            backend_status: self.docs.backend_status(),
            status_message: self.status_message.as_deref(),
            status_undoable: self.status_undoable,
        }
    }

    fn doc_max_page_idx(&self, doc_id: DocumentId) -> u32 {
        let count = self
            .state
            .snapshot()
            .documents
            .get(&doc_id)
            .map_or(0, |d| d.page_count)
            .max(
                self.doc_page_metrics
                    .get(&doc_id)
                    .map_or(0, |m| m.len() as u32),
            );
        count.saturating_sub(1)
    }

    fn sync_active_render_window(&mut self, doc_id: DocumentId) {
        self.docs.set_active_render_window(Some(ActiveRenderWindow {
            doc_id,
            visible_min: self.visible_page_range.0,
            visible_max: self.visible_page_range.1,
            window_min: self.window_page_range.0,
            window_max: self.window_page_range.1,
        }));
    }

    fn ensure_doc_in_tabs(&mut self, doc_id: DocumentId) {
        if !self.open_doc_tabs.contains(&doc_id) {
            self.open_doc_tabs.push(doc_id);
        }
    }

    fn activate_document_tab(&mut self, doc_id: DocumentId) {
        self.ensure_doc_in_tabs(doc_id);
        if self.active_doc_id != Some(doc_id) {
            self.cancel_all_page_renders();
            self.desired_render_pages.clear();
            self.desired_render_plan.clear();
            self.desired_render_sub_rects.clear();
            self.page_render_errors.retain(|&(d, _), _| d != doc_id);
            self.active_doc_id = Some(doc_id);
            self.active_page_idx = 0;
            let max_page = self.doc_max_page_idx(doc_id);
            self.visible_page_range = (0, 0);
            self.window_page_range = (0, 5u32.min(max_page));
            self.sync_active_page_errors();
            self.sync_active_render_window(doc_id);
            self.focused_anchor_id = None;
            self.scroll_to_target = None;
            self.pending_page_texture = None;
            self.pending_page_textures.clear();
            self.request_active_page_render_or_open(doc_id);
        } else if !self.loaded_doc_ids.contains(&doc_id) {
            self.ensure_doc_open(doc_id);
        } else {
            self.request_active_page_render();
        }
    }

    fn ensure_doc_open(&mut self, doc_id: DocumentId) {
        if self.loaded_doc_ids.contains(&doc_id) || self.open_requested_doc_ids.contains(&doc_id) {
            return;
        }
        let Some(doc) = self.state.snapshot().documents.get(&doc_id) else {
            return;
        };
        let path = PathBuf::from(&doc.file_path);
        match self.docs.try_submit(DocRequest::OpenDocument {
            doc_id: Some(doc_id),
            path,
        }) {
            Ok(()) => {
                self.doc_open_started_at.insert(doc_id, Instant::now());
                self.open_requested_doc_ids.insert(doc_id);
                self.pending_doc_tasks += 1;
            }
            Err(err) => {
                self.set_status(format!("打开文档队列失败：{err}"), false);
            }
        }
    }

    fn request_active_page_render_or_open(&mut self, doc_id: DocumentId) {
        if self.loaded_doc_ids.contains(&doc_id) {
            self.request_active_page_render();
        } else {
            self.ensure_doc_open(doc_id);
        }
    }

    fn cancel_all_page_renders(&mut self) {
        if let Some(prev) = self.active_render_cancel.take() {
            prev.cancel();
        }
        for (_, entry) in self.inflight_page_renders.drain() {
            entry.cancel.cancel();
        }
        self.waiting_active_page_render = false;
    }

    fn submit_desired_page_renders(&mut self, doc_id: DocumentId, vp_gen: u64) {
        if !self.loaded_doc_ids.contains(&doc_id) {
            return;
        }
        let plan = self.desired_render_plan.clone();
        for item in plan {
            let page_idx = item.page_idx;
            let hires_scale = if item.scale.is_finite() {
                item.scale.clamp(0.25, 6.0)
            } else {
                1.0
            };
            let hires_scale_t = Self::zoom_to_thousandths(hires_scale);
            let desired_sub_rect = self.desired_render_sub_rects.get(&page_idx).copied();

            let (target_pass, submit_zoom, target_zoom_t, target_sub_rect) = if item.want_hires {
                (
                    RenderPass::HiResPass2,
                    hires_scale,
                    hires_scale_t,
                    desired_sub_rect,
                )
            } else if item.priority == ReaderRenderPriority::P2FarPrefetch {
                (
                    RenderPass::PrefetchPreview,
                    hires_scale,
                    Self::expected_pass_zoom_thousandths(hires_scale, RenderPass::PrefetchPreview),
                    None,
                )
            } else {
                (
                    RenderPass::PreviewPass1,
                    hires_scale,
                    Self::expected_pass_zoom_thousandths(hires_scale, RenderPass::PreviewPass1),
                    None,
                )
            };

            if self.page_render_errors.contains_key(&(doc_id, page_idx)) {
                continue;
            }

            if self
                .rendered_page_scales
                .get(&(doc_id, page_idx))
                .is_some_and(|rec| {
                    rec.base_scale_t == hires_scale_t
                        && ((rec.pass == RenderPass::HiResPass2
                            && rec.sub_rect == desired_sub_rect)
                            || (rec.sub_rect == target_sub_rect
                                && rec.pass.quality_rank() >= target_pass.quality_rank()))
                })
            {
                continue;
            }
            if self
                .inflight_page_renders
                .get(&page_idx)
                .is_some_and(|entry| {
                    entry.doc_id == doc_id
                        && entry.base_scale_t == hires_scale_t
                        && ((entry.pass == RenderPass::HiResPass2
                            && entry.sub_rect == desired_sub_rect)
                            || (entry.sub_rect == target_sub_rect
                                && entry.pass.quality_rank() >= target_pass.quality_rank()))
                })
            {
                continue;
            }
            if let Some(old_entry) = self.inflight_page_renders.remove(&page_idx) {
                old_entry.cancel.cancel();
            }

            let doc_priority = match item.priority {
                ReaderRenderPriority::P0Visible => RenderPriority::P0Visible,
                ReaderRenderPriority::P1NearPrefetch => RenderPriority::P1NearPrefetch,
                ReaderRenderPriority::P2FarPrefetch => RenderPriority::P2FarPrefetch,
            };
            let cancel = CancellationToken::new();
            match self.docs.try_submit(DocRequest::RenderPagePass {
                doc_id,
                page_idx,
                zoom: submit_zoom,
                pass: target_pass,
                priority: doc_priority,
                viewport_gen: vp_gen,
                sub_rect: target_sub_rect,
                cancel: cancel.clone(),
            }) {
                Ok(()) => {
                    self.inflight_page_renders.insert(
                        page_idx,
                        InflightPageRender {
                            doc_id,
                            base_scale_t: hires_scale_t,
                            zoom_thousandths: target_zoom_t,
                            pass: target_pass,
                            sub_rect: target_sub_rect,
                            submit_vp_gen: vp_gen,
                            cancel: cancel.clone(),
                        },
                    );
                    if page_idx == self.active_page_idx {
                        self.active_render_cancel = Some(cancel);
                        self.last_requested_render_key = Some((doc_id, page_idx, target_zoom_t));
                        self.waiting_active_page_render = true;
                    }
                }
                Err(DocError::QueueFull) => {
                    self.pending_render_retry = true;
                    break;
                }
                Err(err) => {
                    self.set_status(format!("请求渲染页面失败：{err}"), false);
                }
            }
        }
    }

    fn request_active_page_render(&mut self) {
        let Some(doc_id) = self.active_doc_id else {
            self.docs.set_active_render_window(None);
            return;
        };
        if !self.loaded_doc_ids.contains(&doc_id) {
            return;
        }

        let max_page = self.doc_max_page_idx(doc_id);
        let active = self.active_page_idx.min(max_page);
        self.active_page_idx = active;
        if self.desired_render_plan.is_empty()
            || active < self.visible_page_range.0
            || active > self.visible_page_range.1
        {
            self.visible_page_range = (active, active);
            self.window_page_range = (
                active.saturating_sub(1),
                active.saturating_add(5).min(max_page),
            );
        } else {
            let win_min = self.window_page_range.0.min(active.saturating_sub(1));
            let win_max = self
                .window_page_range
                .1
                .max(active.saturating_add(5).min(max_page))
                .min(max_page);
            self.window_page_range = (win_min, win_max);
        }
        self.sync_active_render_window(doc_id);

        if let Some(prev) = self.active_render_cancel.take() {
            prev.cancel();
        }
        if let Some(prev_inflight) = self.inflight_page_renders.remove(&active) {
            prev_inflight.cancel.cancel();
        }
        let cancel = CancellationToken::new();
        self.active_render_cancel = Some(cancel.clone());
        let scale = self.effective_render_scale();
        let scale_thousandths = Self::zoom_to_thousandths(scale);
        let vp_gen = self.docs.bump_viewport_gen();

        match self.docs.try_submit(DocRequest::RenderPagePass {
            doc_id,
            page_idx: active,
            zoom: scale,
            pass: RenderPass::HiResPass2,
            priority: RenderPriority::P0Visible,
            viewport_gen: vp_gen,
            sub_rect: None,
            cancel: cancel.clone(),
        }) {
            Ok(()) => {
                self.inflight_page_renders.insert(
                    active,
                    InflightPageRender {
                        doc_id,
                        base_scale_t: scale_thousandths,
                        zoom_thousandths: scale_thousandths,
                        pass: RenderPass::HiResPass2,
                        sub_rect: None,
                        submit_vp_gen: vp_gen,
                        cancel,
                    },
                );
                self.last_requested_render_key = Some((doc_id, active, scale_thousandths));
                self.waiting_active_page_render = true;
                self.pending_render_retry = false;
            }
            Err(DocError::QueueFull) => {
                self.pending_render_retry = true;
            }
            Err(err) => {
                self.waiting_active_page_render = false;
                self.set_status(format!("请求渲染页面失败：{err}"), false);
            }
        }
    }

    fn compute_relative_path_if_in_vault(&self, path: &Path) -> Option<String> {
        let vault_dir = self.vault_dir.as_deref()?;
        let rel = path.strip_prefix(vault_dir).ok()?;
        let joined = rel
            .components()
            .filter_map(|c| match c {
                std::path::Component::Normal(os) => Some(os.to_string_lossy().into_owned()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("/");
        (!joined.is_empty()).then_some(joined)
    }

    fn paths_refer_to_same_doc(&self, a: &Path, b: &Path) -> bool {
        if a == b {
            return true;
        }
        if let (Some(ra), Some(rb)) = (
            self.compute_relative_path_if_in_vault(a),
            self.compute_relative_path_if_in_vault(b),
        ) {
            return ra == rb;
        }
        false
    }

    fn find_registered_doc_by_path(&self, path: &Path) -> Option<DocumentId> {
        let path_str = path.to_string_lossy();
        let rel_path = self.compute_relative_path_if_in_vault(path);
        self.state
            .snapshot()
            .documents
            .values()
            .find(|doc| {
                doc.file_path == path_str.as_ref()
                    || (rel_path.is_some() && doc.relative_path == rel_path)
            })
            .map(|doc| doc.id)
    }

    fn estimate_card_node_size(&self, card_id: CardId) -> NodeSize {
        let snapshot = self.state.snapshot();
        let config = LayoutConfig::default();
        match snapshot.cards.get(&card_id) {
            Some(card) => {
                let region_size_px = card.all_anchor_ids().into_iter().find_map(|aid| {
                    snapshot.anchors.get(&aid).and_then(|a| match &a.payload {
                        AnchorPayload::Region {
                            image_blob_hash, ..
                        } if !image_blob_hash.is_empty() => {
                            self.blob_dimensions.get(image_blob_hash).copied()
                        }
                        _ => None,
                    })
                });
                let (w, h) = compute_mindmap_node_total_size(card, region_size_px, true, false);
                NodeSize::new(w, h)
            }
            None => NodeSize::new(config.node_width, config.node_height),
        }
    }

    fn estimate_mindmap_node_sizes(&self) -> HashMap<MindMapNodeId, NodeSize> {
        let snapshot = self.state.snapshot();
        let mut sizes = HashMap::with_capacity(snapshot.mindmap_nodes.len());
        for (&node_id, node) in &snapshot.mindmap_nodes {
            sizes.insert(node_id, self.estimate_card_node_size(node.card_id));
        }
        sizes
    }

    fn suggest_child_pos(
        &self,
        parent_id: Option<MindMapNodeId>,
        new_node_size: NodeSize,
    ) -> (f32, f32) {
        let existing_sizes = self.estimate_mindmap_node_sizes();
        suggest_child_position_with_sizes(
            self.state.snapshot(),
            &self.forest,
            parent_id,
            &LayoutConfig::default(),
            &existing_sizes,
            new_node_size,
        )
    }

    fn collect_card_region_blob_hashes(&self, card_id: CardId) -> Vec<String> {
        let snapshot = self.state.snapshot();
        let Some(card) = snapshot.cards.get(&card_id) else {
            return Vec::new();
        };
        let mut hashes = Vec::new();
        for anchor_id in card.all_anchor_ids() {
            if let Some(anchor) = snapshot.anchors.get(&anchor_id) {
                if let AnchorPayload::Region {
                    image_blob_hash, ..
                } = &anchor.payload
                {
                    if !image_blob_hash.is_empty() && !hashes.contains(image_blob_hash) {
                        hashes.push(image_blob_hash.clone());
                    }
                }
            }
        }
        hashes
    }

    fn evict_unreferenced_blob_caches(&mut self, candidate_hashes: &[String]) {
        if candidate_hashes.is_empty() {
            return;
        }
        let still_referenced: HashSet<&str> = self
            .state
            .snapshot()
            .anchors
            .values()
            .filter_map(|anchor| match &anchor.payload {
                AnchorPayload::Region {
                    image_blob_hash, ..
                } if !image_blob_hash.is_empty() => Some(image_blob_hash.as_str()),
                _ => None,
            })
            .collect();

        for hash in candidate_hashes {
            if !still_referenced.contains(hash.as_str()) {
                self.decoded_blob_hashes.remove(hash);
                self.queued_blob_hashes.remove(hash);
                self.failed_blob_hashes.remove(hash);
                self.blob_dimensions.remove(hash);
                self.pending_region_textures
                    .retain(|tex| tex.blob_hash != *hash);
            }
        }
    }

    fn suggest_mindmap_insert_spec(
        &self,
        add_to_mindmap: bool,
        explicit_parent: Option<MindMapNodeId>,
    ) -> Option<MindMapInsertSpec> {
        if !add_to_mindmap {
            return None;
        }
        let parent_id = explicit_parent
            .or(self.selected_node_id)
            .filter(|id| self.state.snapshot().mindmap_nodes.contains_key(id));
        let config = LayoutConfig::default();
        let (x, y) = self.suggest_child_pos(
            parent_id,
            NodeSize::new(config.node_width, config.node_height),
        );
        Some(MindMapInsertSpec { parent_id, x, y })
    }

    fn sanitize_mindmap_spec(
        &self,
        mindmap: Option<MindMapInsertSpec>,
    ) -> Option<MindMapInsertSpec> {
        mindmap.map(|mut spec| {
            if let Some(pid) = spec.parent_id {
                if !self.state.snapshot().mindmap_nodes.contains_key(&pid) {
                    spec.parent_id = None;
                }
            }
            spec
        })
    }

    fn next_order_index(
        &self,
        parent_id: Option<MindMapNodeId>,
        exclude_node: Option<MindMapNodeId>,
    ) -> i32 {
        self.state
            .snapshot()
            .mindmap_nodes
            .values()
            .filter(|n| n.parent_id == parent_id && Some(n.id) != exclude_node)
            .map(|n| n.order_index)
            .max()
            .map_or(0, |max_idx| max_idx.saturating_add(1))
    }

    fn prune_cached_page_rgba(&mut self) {
        if let Some(active_doc_id) = self.active_doc_id {
            let active_page = self.active_page_idx;
            self.cached_page_rgba.retain(|&(doc_id, page_idx), _| {
                doc_id == active_doc_id && page_idx == active_page
            });
        } else {
            self.cached_page_rgba.clear();
        }
    }
}

impl Drop for AppController {
    fn drop(&mut self) {
        let _ = self.docs.flush_blobs();
        let _ = self.storage.flush();
    }
}

fn format_app_error_zh(err: &AppError) -> String {
    match err {
        AppError::Core(CoreError::CycleDetected) => "检测到循环挂载，已拒绝重挂".to_owned(),
        AppError::Core(CoreError::SelfLinkNotAllowed(_)) => "不能将卡片链接到自身".to_owned(),
        AppError::Core(CoreError::DuplicateLink { .. }) => "该双向链接已存在".to_owned(),
        AppError::Core(CoreError::NothingToUndo) => "当前没有可撤销的操作".to_owned(),
        AppError::Core(CoreError::NothingToRedo) => "当前没有可重做的操作".to_owned(),
        AppError::Core(CoreError::CardHasNoSourceAnchor(_)) => "该卡片暂无原文锚点".to_owned(),
        AppError::Core(CoreError::CannotMergeSameNode(_)) => "不能将节点与自身合并".to_owned(),
        AppError::Core(CoreError::EmptyBatch) => "未选中可操作的节点".to_owned(),
        other => format!("操作失败：{other}"),
    }
}

fn parse_failed_render_page_idx(context: &str) -> Option<u32> {
    let idx_part = context.split("page=").nth(1)?;
    let digits: String = idx_part
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse::<u32>().ok()
}

/// Safely moves `src` into `trash_dir`, appending `-1`, `-2`, ... if a file with the same name
/// already exists, and falling back to copy + remove across mount points.
fn move_file_to_trash(src: &Path, trash_dir: &Path) -> Result<Option<PathBuf>, std::io::Error> {
    if !src.exists() {
        return Ok(None);
    }
    std::fs::create_dir_all(trash_dir)?;

    let file_name = src
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "removed.pdf".to_owned());
    let stem = src
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "removed".to_owned());
    let ext = src.extension().map(|e| e.to_string_lossy().into_owned());

    let mut dest = trash_dir.join(&file_name);
    let mut suffix: u32 = 1;
    while dest.exists() {
        let candidate = match &ext {
            Some(e) if !e.is_empty() => format!("{stem}-{suffix}.{e}"),
            _ => format!("{stem}-{suffix}"),
        };
        dest = trash_dir.join(candidate);
        suffix = suffix.saturating_add(1);
    }

    if std::fs::rename(src, &dest).is_err() {
        std::fs::copy(src, &dest)?;
        std::fs::remove_file(src)?;
    }

    Ok(Some(dest))
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use gloss_core::NormRect;
    use gloss_doc::create_minimal_test_pdf;

    use super::*;

    fn wait_for<F>(controller: &mut AppController, label: &str, mut pred: F)
    where
        F: FnMut(&AppController) -> bool,
    {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let _ = controller.poll_background_events();
            if pred(controller) {
                return;
            }
            assert!(Instant::now() < deadline, "timed out waiting for {label}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn multi_doc_reopen_select_document_and_blank_region_status() {
        let dir = std::env::temp_dir().join(format!(
            "gloss-ctrl-unit-{}-{}",
            std::process::id(),
            DocumentId::new()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let data_dir = dir.join("data");
        let pdf_a = dir.join("a.pdf");
        let pdf_b = dir.join("b.pdf");
        std::fs::write(&pdf_a, create_minimal_test_pdf(&["Doc A Page 1"])).unwrap();
        std::fs::write(&pdf_b, create_minimal_test_pdf(&["Doc B Page 1"])).unwrap();

        let (doc_a_id, doc_b_id) = {
            let mut ctrl = AppController::open_with_debounce(&data_dir, 20).unwrap();
            ctrl.open_pdf_path(&pdf_a);
            wait_for(&mut ctrl, "doc A open", |c| {
                c.state.snapshot().documents.len() == 1 && c.pending_page_texture.is_some()
            });
            let doc_a = ctrl.active_doc_id.unwrap();

            // Re-opening same path activates existing doc without DuplicateDocument error.
            ctrl.open_pdf_path(&pdf_a);
            let _ = ctrl.poll_background_events();
            assert_eq!(ctrl.state.snapshot().documents.len(), 1);

            // Region crop excerpt on doc A -> creates screenshot card cleanly.
            ctrl.handle_intent(UiIntent::CropRegionExcerpt {
                doc_id: doc_a,
                page_idx: 0,
                norm_rect: NormRect::new(0.10, 0.10, 0.30, 0.20).unwrap(),
                caption: "Doc A Region".to_owned(),
                add_to_mindmap: true,
            });
            wait_for(&mut ctrl, "doc A region crop excerpt", |c| {
                c.state.snapshot().cards.len() == 1
            });

            ctrl.open_pdf_path(&pdf_b);
            wait_for(&mut ctrl, "doc B open", |c| {
                c.state.snapshot().documents.len() == 2 && c.active_doc_id != Some(doc_a)
            });
            let doc_b = ctrl.active_doc_id.unwrap();
            ctrl.flush_storage().unwrap();
            (doc_a, doc_b)
        };

        // Reopen workspace: first doc opens automatically; selecting doc_b transparently loads it.
        let mut reopened = AppController::open_with_debounce(&data_dir, 20).unwrap();
        wait_for(&mut reopened, "initial reopened doc render", |c| {
            c.pending_page_texture.is_some()
        });
        reopened.pending_page_texture.take();

        let other_doc = if reopened.active_doc_id == Some(doc_a_id) {
            doc_b_id
        } else {
            doc_a_id
        };
        reopened.handle_intent(UiIntent::SelectDocument(other_doc));
        wait_for(&mut reopened, "transparent second doc open+render", |c| {
            c.pending_page_texture
                .as_ref()
                .is_some_and(|t| t.doc_id == other_doc)
        });

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn create_sibling_card_shares_parent_for_root_and_child_nodes() {
        let dir = std::env::temp_dir().join(format!(
            "gloss-ctrl-sibling-{}-{}",
            std::process::id(),
            DocumentId::new()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let mut ctrl = AppController::open_with_debounce(dir.join("data"), 20).unwrap();

        // 1. Root reference node -> sibling is also a root (`parent_id == None`).
        ctrl.handle_intent(UiIntent::CreateStandaloneCard {
            title_or_excerpt: "根节点甲".to_owned(),
            parent_node_id: None,
        });
        let root1 = ctrl.selected_node_id.unwrap();
        assert_eq!(ctrl.state.snapshot().mindmap_nodes[&root1].parent_id, None);

        ctrl.handle_intent(UiIntent::CreateSiblingCard {
            reference_node_id: root1,
            title_or_excerpt: "同级根节点乙".to_owned(),
        });
        let root2 = ctrl.selected_node_id.unwrap();
        assert_ne!(root1, root2);
        assert_eq!(ctrl.state.snapshot().mindmap_nodes[&root2].parent_id, None);
        assert_eq!(ctrl.forest.roots(), &[root1, root2]);
        assert_eq!(ctrl.status_message.as_deref(), Some("已新建同级卡片"));
        assert!(ctrl.status_undoable);

        // 2. Child reference node -> sibling shares `parent_id == Some(root1)`.
        ctrl.handle_intent(UiIntent::CreateStandaloneCard {
            title_or_excerpt: "子节点一".to_owned(),
            parent_node_id: Some(root1),
        });
        let child1 = ctrl.selected_node_id.unwrap();
        assert_eq!(
            ctrl.state.snapshot().mindmap_nodes[&child1].parent_id,
            Some(root1)
        );

        ctrl.handle_intent(UiIntent::CreateSiblingCard {
            reference_node_id: child1,
            title_or_excerpt: "同级子节点二".to_owned(),
        });
        let child2 = ctrl.selected_node_id.unwrap();
        assert_ne!(child1, child2);
        assert_eq!(
            ctrl.state.snapshot().mindmap_nodes[&child2].parent_id,
            Some(root1)
        );
        assert_eq!(ctrl.forest.children(root1), &[child1, child2]);

        // 3. Cycle rejection sets Chinese warning status with status_undoable == false.
        ctrl.handle_intent(UiIntent::ReparentMindMapNode {
            node_id: root1,
            new_parent_id: Some(child1),
        });
        assert_eq!(
            ctrl.status_message.as_deref(),
            Some("检测到循环挂载，已拒绝重挂")
        );
        assert!(!ctrl.status_undoable);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_zero_page_and_corrupt_pdf_without_registering_document() {
        let dir = std::env::temp_dir().join(format!(
            "gloss-ctrl-invalid-pdf-{}-{}",
            std::process::id(),
            DocumentId::new()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let data_dir = dir.join("data");

        let corrupt_pdf = dir.join("corrupt.pdf");
        std::fs::write(&corrupt_pdf, b"not a valid pdf document").unwrap();

        // Syntactically structured PDF whose /Pages tree has /Count 0 and /Kids [].
        let zero_page_pdf = dir.join("zero_pages.pdf");
        let zero_page_bytes = b"%PDF-1.4\n\
1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n\
2 0 obj\n<< /Type /Pages /Kids [] /Count 0 >>\nendobj\n\
xref\n0 3\n0000000000 65535 f \n0000000009 00000 n \n0000000058 00000 n \n\
trailer\n<< /Size 3 /Root 1 0 R >>\nstartxref\n109\n%%EOF\n";
        std::fs::write(&zero_page_pdf, zero_page_bytes).unwrap();

        let mut ctrl = AppController::open_with_debounce(&data_dir, 20).unwrap();

        // 1. Corrupt PDF is strictly rejected with Chinese status and 0 registered docs.
        ctrl.open_pdf_path(&corrupt_pdf);
        wait_for(&mut ctrl, "corrupt PDF rejection status", |c| {
            !c.has_pending_background_work()
                && c.status_message
                    .as_deref()
                    .is_some_and(|s| s != "正在打开 PDF 文档…")
        });
        assert!(ctrl.state.snapshot().documents.is_empty());
        assert!(ctrl.active_doc_id.is_none());
        assert!(!ctrl.status_undoable);
        assert_eq!(
            ctrl.status_message.as_deref(),
            Some("无法打开文档：PDF 页数为 0 或内容已损坏")
        );

        // 2. Zero-page PDF is strictly rejected with Chinese status and 0 registered docs.
        ctrl.status_message = None;
        ctrl.open_pdf_path(&zero_page_pdf);
        wait_for(&mut ctrl, "zero-page PDF rejection status", |c| {
            !c.has_pending_background_work()
                && c.status_message
                    .as_deref()
                    .is_some_and(|s| s != "正在打开 PDF 文档…")
        });
        assert!(ctrl.state.snapshot().documents.is_empty());
        assert!(ctrl.active_doc_id.is_none());
        assert!(!ctrl.status_undoable);
        assert_eq!(
            ctrl.status_message.as_deref(),
            Some("无法打开文档：PDF 页数为 0 或内容已损坏")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn request_render_scale_and_view_model_expose_page_metrics_and_fit_to_width() {
        let dir = std::env::temp_dir().join(format!(
            "gloss-ctrl-hidpi-{}-{}",
            std::process::id(),
            DocumentId::new()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let data_dir = dir.join("data");
        let pdf_path = dir.join("letter.pdf");
        std::fs::write(&pdf_path, create_minimal_test_pdf(&["HiDPI Letter Page"])).unwrap();

        let empty_page_tex = HashMap::new();
        let empty_region_tex = HashMap::new();
        let mut ctrl = AppController::open_with_debounce(&data_dir, 20).unwrap();
        assert!(ctrl.fit_to_width);
        assert!(
            ctrl.view_model(None, &empty_page_tex, None, &empty_region_tex)
                .fit_to_width
        );

        ctrl.open_pdf_path(&pdf_path);
        wait_for(&mut ctrl, "initial letter.pdf open and 1x render", |c| {
            c.state.snapshot().documents.len() == 1 && c.pending_page_texture.is_some()
        });

        let vm = ctrl.view_model(None, &empty_page_tex, None, &empty_region_tex);
        assert!(vm.fit_to_width);
        assert_eq!(vm.active_page_size_pt, Some([612.0, 792.0]));
        assert_eq!(vm.active_doc_page_sizes_pt, &[[612.0, 792.0]]);

        let base_tex = ctrl.pending_page_texture.take().unwrap();
        assert_eq!(base_tex.zoom_thousandths, 1000);
        assert!(base_tex.width > 0 && base_tex.height > 0);

        ctrl.handle_intent(UiIntent::RequestRenderScale { scale: 2.0 });
        wait_for(&mut ctrl, "2x HiDPI render", |c| {
            c.pending_page_texture
                .as_ref()
                .is_some_and(|t| t.zoom_thousandths == 2000)
        });

        let hidpi_tex = ctrl.pending_page_texture.take().unwrap();
        assert_eq!(hidpi_tex.zoom_thousandths, 2000);
        assert!(
            hidpi_tex.width.abs_diff(base_tex.width * 2) <= 2,
            "expected ~2x width: base={} hidpi={}",
            base_tex.width,
            hidpi_tex.width
        );
        assert!(
            hidpi_tex.height.abs_diff(base_tex.height * 2) <= 2,
            "expected ~2x height: base={} hidpi={}",
            base_tex.height,
            hidpi_tex.height
        );

        ctrl.handle_intent(UiIntent::SetFitToWidth(false));
        assert!(
            !ctrl
                .view_model(None, &empty_page_tex, None, &empty_region_tex)
                .fit_to_width
        );
        ctrl.handle_intent(UiIntent::SetFitToWidth(true));
        assert!(
            ctrl.view_model(None, &empty_page_tex, None, &empty_region_tex)
                .fit_to_width
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn small_zoom_preview_pass_matches_worker_min_zoom_and_clears_inflight() {
        let dir = std::env::temp_dir().join(format!(
            "gloss-ctrl-small-zoom-{}-{}",
            std::process::id(),
            DocumentId::new()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let pdf_path = dir.join("small_zoom.pdf");
        std::fs::write(&pdf_path, create_minimal_test_pdf(&["Page 1", "Page 2"])).unwrap();

        let mut ctrl = AppController::open_with_debounce(dir.join("data"), 20).unwrap();
        ctrl.open_pdf_path(&pdf_path);
        wait_for(&mut ctrl, "small_zoom open", |c| {
            c.state.snapshot().documents.len() == 1 && c.pending_page_texture.is_some()
        });
        ctrl.pending_page_texture.take();
        ctrl.pending_page_textures.clear();

        // Base scale 0.50 -> PreviewPass1 effective zoom is (0.50 * 0.35).max(0.1) = 0.175 (175),
        // which is < 0.25 and must match worker.rs exactly so inflight clears deterministically.
        ctrl.handle_intent(UiIntent::SyncVisiblePages {
            active_page_idx: 1,
            visible_range: (1, 1),
            window_range: (0, 1),
            render_pages: vec![(0, 0.5), (1, 0.5)],
            render_plan: vec![
                PageRenderPlanItem {
                    page_idx: 1,
                    scale: 0.5,
                    priority: ReaderRenderPriority::P0Visible,
                    want_hires: false,
                },
                PageRenderPlanItem {
                    page_idx: 0,
                    scale: 0.5,
                    priority: ReaderRenderPriority::P2FarPrefetch,
                    want_hires: false,
                },
            ],
            hires_ready: false,
            sub_rects: Vec::new(),
        });

        wait_for(&mut ctrl, "small zoom preview clears inflight", |c| {
            !c.has_pending_background_work()
                && c.inflight_page_renders_len() == 0
                && c.pending_page_texture
                    .as_ref()
                    .is_some_and(|t| t.page_idx == 1 && t.zoom_thousandths == 175)
        });

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn inflight_clears_on_page_render_failed_and_cancelled() {
        let dir = std::env::temp_dir().join(format!(
            "gloss-ctrl-cancel-fail-{}-{}",
            std::process::id(),
            DocumentId::new()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let pdf_path = dir.join("two_pages.pdf");
        std::fs::write(&pdf_path, create_minimal_test_pdf(&["Page 1", "Page 2"])).unwrap();

        let mut ctrl = AppController::open_with_debounce(dir.join("data"), 20).unwrap();
        ctrl.open_pdf_path(&pdf_path);
        wait_for(&mut ctrl, "open two_pages.pdf", |c| {
            c.state.snapshot().documents.len() == 1 && c.pending_page_texture.is_some()
        });
        let doc_id = ctrl.active_doc_id.unwrap();
        ctrl.pending_page_texture.take();
        ctrl.pending_page_textures.clear();

        // 1. Out-of-bounds page via stale metadata -> worker emits PageRenderFailed, clearing inflight.
        ctrl.dispatch_command(Command::UpdateDocumentMetadata {
            doc_id,
            page_count: 5,
        })
        .unwrap();
        ctrl.handle_intent(UiIntent::SetPage(4));
        assert_eq!(ctrl.inflight_page_renders_len(), 1);
        wait_for(&mut ctrl, "out-of-bounds PageRenderFailed", |c| {
            !c.has_pending_background_work() && c.active_page_errors().contains_key(&4)
        });
        assert_eq!(ctrl.inflight_page_renders_len(), 0);
        assert!(!ctrl.has_pending_background_work());
        assert!(ctrl
            .status_message
            .as_deref()
            .is_some_and(|s| s.contains("第 5 页渲染失败")));

        // 2. Bumping viewport_gen cancels queued pass tasks via PageRenderCancelled and clears inflight.
        ctrl.handle_intent(UiIntent::SetZoom(1.5));
        ctrl.handle_intent(UiIntent::SyncVisiblePages {
            active_page_idx: 0,
            visible_range: (0, 1),
            window_range: (0, 1),
            render_pages: vec![(0, 1.5), (1, 1.5)],
            render_plan: vec![
                PageRenderPlanItem {
                    page_idx: 0,
                    scale: 1.5,
                    priority: ReaderRenderPriority::P0Visible,
                    want_hires: true,
                },
                PageRenderPlanItem {
                    page_idx: 1,
                    scale: 1.5,
                    priority: ReaderRenderPriority::P0Visible,
                    want_hires: true,
                },
            ],
            hires_ready: true,
            sub_rects: Vec::new(),
        });
        assert!(ctrl.inflight_page_renders_len() > 0);
        ctrl.docs.bump_viewport_gen();
        wait_for(&mut ctrl, "cancelled jobs clear inflight", |c| {
            !c.has_pending_background_work() && c.inflight_page_renders_len() == 0
        });
        assert_eq!(ctrl.inflight_page_renders_len(), 0);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
