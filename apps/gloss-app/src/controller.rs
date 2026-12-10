//! Headless-testable application controller orchestrating core state, graph indices, storage, and doc workers.

use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::{SystemTime, UNIX_EPOCH};

use gloss_core::{
    AnchorId, AnchorPayload, AnnotationColor, AnnotationStyle, CardId, Command, CoreError,
    DocumentId, DomainEvent, MindMapInsertSpec, MindMapNodeId, WorkspaceState,
};
use gloss_doc::{
    load_blob_rgba, CancellationToken, DocError, DocRequest, DocResponse, DocWorkerPool,
    PageMetrics,
};
use gloss_graph::{
    compute_forest_layout, suggest_child_position, ForestIndex, LayoutConfig, LinkIndex,
};
use gloss_storage::{StorageEngine, StorageError, StorageWriterHandle, DEFAULT_DEBOUNCE_MS};
use gloss_ui::{CardRegionTexture, PageTextureView, RegionPreview, UiIntent, UiViewModel};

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
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingTextureUpdate {
    pub doc_id: DocumentId,
    pub page_idx: u32,
    pub zoom_thousandths: u32,
    pub width: u32,
    pub height: u32,
    pub rgba: std::sync::Arc<[u8]>,
}

/// Newly decoded region crop PNG RGBA bitmap waiting for GPU texture upload on the UI thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingRegionTexture {
    pub blob_hash: String,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

type BlobLoadResult = (String, Result<(u32, u32, Vec<u8>), String>);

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
                    let result = load_blob_rgba(&blob_dir, &hash).map_err(|e| e.to_string());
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
    pub active_doc_id: Option<DocumentId>,
    pub active_page_idx: u32,
    pub doc_page_metrics: HashMap<DocumentId, Vec<PageMetrics>>,
    pub fit_to_width: bool,
    pub zoom: f32,
    pub render_scale: f32,
    pub active_render_cancel: Option<CancellationToken>,
    pub pending_page_texture: Option<PendingTextureUpdate>,
    pub pending_region_textures: Vec<PendingRegionTexture>,
    pub focused_anchor_id: Option<AnchorId>,
    pub selected_card_id: Option<CardId>,
    pub selected_node_id: Option<MindMapNodeId>,
    pub focus_mindmap_node_request: Option<MindMapNodeId>,
    pub status_message: Option<String>,
    pub status_undoable: bool,
    pub open_requested_doc_ids: HashSet<DocumentId>,
    pub doc_path_exists: HashMap<DocumentId, bool>,
    loaded_doc_ids: HashSet<DocumentId>,
    last_requested_render_key: Option<(DocumentId, u32, u32)>,
    pending_doc_tasks: usize,
    pending_title_extracts: HashMap<i64, CardId>,
    waiting_active_page_render: bool,
    pending_render_retry: bool,
    blob_loader: BlobLoaderWorker,
    queued_blob_hashes: HashSet<String>,
    decoded_blob_hashes: HashSet<String>,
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
        let data_dir = data_dir.as_ref().to_path_buf();
        std::fs::create_dir_all(&data_dir)?;
        let blob_dir = data_dir.join("blobs");
        std::fs::create_dir_all(&blob_dir)?;
        let db_path = data_dir.join("glossgraph.db");

        let engine = StorageEngine::open(&db_path)?;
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

        let mut controller = Self {
            state,
            link_index,
            forest,
            storage,
            docs,
            data_dir,
            blob_dir,
            active_doc_id: None,
            active_page_idx: 0,
            doc_page_metrics: HashMap::new(),
            fit_to_width: true,
            zoom: 1.0,
            render_scale: 1.0,
            active_render_cancel: None,
            pending_page_texture: None,
            pending_region_textures: Vec::new(),
            focused_anchor_id: None,
            selected_card_id: None,
            selected_node_id: None,
            focus_mindmap_node_request: None,
            status_message: None,
            status_undoable: false,
            open_requested_doc_ids: HashSet::new(),
            doc_path_exists,
            loaded_doc_ids: HashSet::new(),
            last_requested_render_key: None,
            pending_doc_tasks: 0,
            pending_title_extracts: HashMap::new(),
            waiting_active_page_render: false,
            pending_render_retry: false,
            blob_loader,
            queued_blob_hashes: HashSet::new(),
            decoded_blob_hashes: HashSet::new(),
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
            controller.active_doc_id = Some(first_doc.id);
            controller.active_page_idx = 0;
            controller.ensure_doc_open(first_doc.id);
        }

        Ok(controller)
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
                DomainEvent::DocumentRelocated { doc_id, new_path } => {
                    self.doc_path_exists
                        .insert(*doc_id, Path::new(new_path).exists());
                }
                DomainEvent::DocumentRemoved(doc_id) => {
                    self.doc_page_metrics.remove(doc_id);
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
                    ..
                } => {
                    self.active_doc_id = Some(*doc_id);
                    self.active_page_idx = *page_idx;
                    self.focused_anchor_id = Some(*anchor_id);
                    if let Some(card) = self.state.card_for_anchor(*anchor_id) {
                        self.selected_card_id = Some(card.id);
                        self.selected_node_id =
                            self.state.nodes_for_card(card.id).first().map(|n| n.id);
                    }
                    jump_target = Some((*doc_id, *page_idx));
                }
                DomainEvent::CardUpdated(_)
                | DomainEvent::MindMapNodeMoved { .. }
                | DomainEvent::MindMapNodeUpdated(_)
                | DomainEvent::CardLinkCreated(_)
                | DomainEvent::CardLinkRemoved(_) => {}
            }
        }

        if active_doc_removed {
            if let Some(prev) = self.active_render_cancel.take() {
                prev.cancel();
            }
            self.waiting_active_page_render = false;
            self.active_page_idx = 0;
            self.focused_anchor_id = None;
            self.pending_page_texture = None;
            let next_doc_id = self.state.snapshot().documents.keys().next().copied();
            self.active_doc_id = next_doc_id;
            if let Some(next_id) = next_doc_id {
                self.request_active_page_render_or_open(next_id);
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

    /// Processes a [`UiIntent`], returning any validation, core, or worker submission error.
    pub fn try_handle_intent(&mut self, intent: UiIntent) -> Result<(), AppError> {
        match intent {
            UiIntent::RequestOpenDocumentDialog => {
                self.set_status("正在请求打开 PDF 文档…", false);
            }
            UiIntent::RequestRelocateDocumentDialog { doc_id } => {
                self.set_status(format!("正在请求重定位文档 {doc_id}…"), false);
            }
            UiIntent::SelectDocument(doc_id) => {
                if !self.state.snapshot().documents.contains_key(&doc_id) {
                    return Err(CoreError::DocumentNotFound(doc_id).into());
                }
                if self.active_doc_id != Some(doc_id) {
                    self.active_doc_id = Some(doc_id);
                    self.active_page_idx = 0;
                    self.focused_anchor_id = None;
                    self.pending_page_texture = None;
                    self.request_active_page_render_or_open(doc_id);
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
                if self.active_page_idx != clamped {
                    self.active_page_idx = clamped;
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
                        self.request_active_page_render_or_open(doc_id);
                    }
                }
            }
            UiIntent::ExtractTextExcerpt {
                doc_id,
                page_idx,
                selection_rect,
                style,
                add_to_mindmap,
            } => {
                let mindmap = self.suggest_mindmap_insert_spec(add_to_mindmap, None);
                self.docs.try_submit(DocRequest::ExtractText {
                    doc_id,
                    page_idx,
                    selection_rect,
                    style,
                    mindmap,
                    now_ms: Self::now_ms(),
                })?;
                self.pending_doc_tasks += 1;
            }
            UiIntent::CropRegionExcerpt {
                doc_id,
                page_idx,
                norm_rect,
                caption,
                add_to_mindmap,
            } => {
                let mindmap = self.suggest_mindmap_insert_spec(add_to_mindmap, None);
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
                let (x, y) = suggest_child_position(
                    self.state.snapshot(),
                    &self.forest,
                    valid_parent,
                    &LayoutConfig::default(),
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
                let (x, y) = suggest_child_position(
                    self.state.snapshot(),
                    &self.forest,
                    parent_id,
                    &LayoutConfig::default(),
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
                let (x, y) = suggest_child_position(
                    self.state.snapshot(),
                    &self.forest,
                    valid_parent,
                    &LayoutConfig::default(),
                );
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
            UiIntent::ReparentMindMapNodeAtOrder {
                node_id,
                new_parent_id,
                new_order_index,
            } => {
                self.dispatch_command(Command::ReparentMindMapNode {
                    node_id,
                    new_parent_id,
                    new_order_index,
                })?;
                self.set_status("已调整节点位置", true);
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
                let positions = compute_forest_layout(
                    self.state.snapshot(),
                    &self.forest,
                    &LayoutConfig::default(),
                );
                if !positions.is_empty() {
                    self.dispatch_command(Command::ApplyMindMapLayout { positions })?;
                    self.set_status("已完成脑图自动排版", true);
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
            UiIntent::ExtractTextAsNodeTitle {
                doc_id,
                page_idx,
                selection_rect,
                target_card_id,
            } => {
                let mut nonce = Self::now_ms();
                while self.pending_title_extracts.contains_key(&nonce) {
                    nonce = nonce.saturating_add(1);
                }
                self.docs.try_submit(DocRequest::ExtractText {
                    doc_id,
                    page_idx,
                    selection_rect,
                    style: AnnotationStyle::Highlight {
                        color: AnnotationColor::Yellow,
                    },
                    mindmap: None,
                    now_ms: nonce,
                })?;
                self.pending_title_extracts.insert(nonce, target_card_id);
                self.pending_doc_tasks += 1;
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
                self.dispatch_command(Command::DeleteCardPermanently { card_id })?;
                self.set_status("已彻底删除卡片及相关锚点", true);
            }
            UiIntent::RecropRegionAnchor {
                anchor_id,
                doc_id,
                page_idx,
                norm_rect,
            } => {
                self.docs.try_submit(DocRequest::RecropRegionAnchor {
                    doc_id,
                    page_idx,
                    anchor_id,
                    norm_rect,
                    now_ms: Self::now_ms(),
                })?;
                self.pending_doc_tasks += 1;
            }
            UiIntent::RemoveDocument { doc_id } => {
                self.dispatch_command(Command::RemoveDocument { doc_id })?;
                self.set_status("已从文档库移除文档（本地原文件未受影响）", false);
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
            self.active_doc_id = Some(existing_id);
            self.active_page_idx = 0;
            self.focused_anchor_id = None;
            if self.loaded_doc_ids.contains(&existing_id) {
                self.request_active_page_render();
            } else {
                self.ensure_doc_open(existing_id);
            }
            return;
        }

        match self.docs.try_submit(DocRequest::OpenDocument {
            doc_id: None,
            path: path_buf,
        }) {
            Ok(()) => {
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
                    page_count,
                    page_metrics,
                    fingerprint,
                    backend: _,
                } => {
                    self.pending_doc_tasks = self.pending_doc_tasks.saturating_sub(1);
                    if page_count == 0 || page_metrics.is_empty() {
                        if let Some(id) = doc_id {
                            self.open_requested_doc_ids.remove(&id);
                        }
                        self.set_status("无法打开文档：PDF 页数为 0 或内容已损坏", false);
                        continue;
                    }
                    let path_str = path.to_string_lossy().into_owned();
                    let existing_id = doc_id
                        .and_then(|id| self.state.snapshot().documents.get(&id).map(|doc| doc.id))
                        .or_else(|| {
                            self.state
                                .snapshot()
                                .documents
                                .values()
                                .find(|doc| doc.file_path == path_str)
                                .map(|doc| doc.id)
                        });

                    if let Some(existing_id) = existing_id {
                        if doc_id != Some(existing_id) {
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

                        self.open_requested_doc_ids.insert(existing_id);
                        self.loaded_doc_ids.insert(existing_id);
                        self.doc_page_metrics.insert(existing_id, page_metrics);
                        if self.active_doc_id.is_none() {
                            self.active_doc_id = Some(existing_id);
                            self.active_page_idx = 0;
                        }
                        if self.active_doc_id == Some(existing_id) {
                            let max_page = self
                                .state
                                .snapshot()
                                .documents
                                .get(&existing_id)
                                .map_or(0, |d| d.page_count.saturating_sub(1));
                            self.active_page_idx = self.active_page_idx.min(max_page);
                            self.request_active_page_render();
                        }
                        self.set_status(format!("已打开文档「{title}」"), false);
                    } else {
                        match self.dispatch_command(Command::RegisterDocument {
                            doc_id,
                            title: title.clone(),
                            file_path: path_str,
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
                                    self.open_requested_doc_ids.insert(new_doc_id);
                                    self.loaded_doc_ids.insert(new_doc_id);
                                    self.doc_page_metrics.insert(new_doc_id, page_metrics);
                                    self.active_doc_id = Some(new_doc_id);
                                    self.active_page_idx = 0;
                                    self.focused_anchor_id = None;
                                    self.request_active_page_render();
                                }
                                self.set_status(format!("已打开文档「{title}」"), false);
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
                    ..
                } => {
                    if self.active_doc_id == Some(doc_id)
                        && self.active_page_idx == page_idx
                        && zoom_thousandths == self.render_scale_thousandths()
                    {
                        self.waiting_active_page_render = false;
                        self.pending_page_texture = Some(PendingTextureUpdate {
                            doc_id,
                            page_idx,
                            zoom_thousandths,
                            width,
                            height,
                            rgba,
                        });
                    }
                }
                DocResponse::TextExtracted {
                    doc_id,
                    page_idx,
                    style,
                    mindmap,
                    now_ms,
                    selection,
                } => {
                    self.pending_doc_tasks = self.pending_doc_tasks.saturating_sub(1);
                    if let Some(target_card_id) = self.pending_title_extracts.remove(&now_ms) {
                        let trimmed = selection.text.trim().to_owned();
                        if !trimmed.is_empty() {
                            match self.dispatch_command(Command::SetCardTitle {
                                card_id: target_card_id,
                                title: Some(trimmed),
                                now_ms: Self::now_ms(),
                            }) {
                                Ok(_) => {
                                    self.set_status("已更新节点标题", true);
                                }
                                Err(err) => {
                                    self.set_status(format!("更新节点标题失败：{err}"), false);
                                }
                            }
                        } else {
                            self.set_status("所选区域未检测到可选中文本", false);
                        }
                    } else if !selection.quads.is_empty()
                        && selection.char_start < selection.char_end
                    {
                        let valid_mindmap = self.sanitize_mindmap_spec(mindmap);
                        match self.dispatch_command(Command::CreateTextExcerpt {
                            doc_id,
                            page_idx,
                            char_start: selection.char_start,
                            char_end: selection.char_end,
                            quad_points: selection.quads,
                            style,
                            excerpt_text: selection.text,
                            note_markdown: String::new(),
                            mindmap: valid_mindmap,
                            now_ms,
                        }) {
                            Ok(_) => {
                                self.set_status("已创建文本摘录", true);
                            }
                            Err(err) => {
                                self.set_status(format!("创建文本摘录失败：{err}"), false);
                            }
                        }
                    } else {
                        self.set_status("所选区域未检测到可选中文本", false);
                    }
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
                            match self
                                .dispatch_command(Command::RelocateDocument { doc_id, new_path })
                            {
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
                DocResponse::RequestFailed { context, error } => {
                    if context.starts_with("render_page(") {
                        self.waiting_active_page_render = false;
                    } else {
                        self.pending_doc_tasks = self.pending_doc_tasks.saturating_sub(1);
                    }
                    if context.starts_with("open_document(") {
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
                    self.pending_region_textures
                        .retain(|item| item.blob_hash != hash);
                    self.pending_region_textures.push(PendingRegionTexture {
                        blob_hash: hash,
                        width,
                        height,
                        rgba,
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
            self.request_active_page_render();
        }

        changed
    }

    /// Triggers non-blocking background PNG decoding for all cards with uncached region anchors.
    pub fn request_all_card_region_previews(&mut self) {
        let hashes_to_request: Vec<String> = {
            let snapshot = self.state.snapshot();
            let mut seen = HashSet::new();
            let mut pending = Vec::new();
            for card in snapshot.cards.values() {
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

    /// Triggers asynchronous background PNG decoding for any uncached region anchors.
    pub fn request_region_preview_if_needed(&mut self) {
        self.request_all_card_region_previews();
    }

    /// Flushes all pending SQLite storage transactions synchronously.
    pub fn flush_storage(&self) -> Result<(), AppError> {
        self.storage.flush()?;
        Ok(())
    }

    /// Projects current controller state into a read-only [`UiViewModel`] for rendering.
    #[must_use]
    pub fn view_model<'a>(
        &'a self,
        page_tex: Option<PageTextureView>,
        region_tex: Option<RegionPreview<'a>>,
        card_region_textures: &'a HashMap<CardId, CardRegionTexture>,
    ) -> UiViewModel<'a> {
        let active_page_size_pt = self.active_doc_id.and_then(|doc_id| {
            self.doc_page_metrics
                .get(&doc_id)
                .and_then(|metrics| metrics.get(self.active_page_idx as usize))
                .map(|m| [m.width_pt, m.height_pt])
        });

        UiViewModel {
            snapshot: self.state.snapshot(),
            forest: &self.forest,
            link_index: &self.link_index,
            active_doc_id: self.active_doc_id,
            active_page_idx: self.active_page_idx,
            active_page_size_pt,
            fit_to_width: self.fit_to_width,
            zoom: self.zoom,
            active_page_texture: page_tex,
            region_preview: region_tex,
            card_region_textures,
            doc_path_exists: &self.doc_path_exists,
            focused_anchor_id: self.focused_anchor_id,
            selected_card_id: self.selected_card_id,
            selected_node_id: self.selected_node_id,
            focus_mindmap_node_request: self.focus_mindmap_node_request,
            can_undo: self.state.can_undo(),
            can_redo: self.state.can_redo(),
            backend_status: self.docs.backend_status(),
            status_message: self.status_message.as_deref(),
            status_undoable: self.status_undoable,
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

    fn request_active_page_render(&mut self) {
        let Some(doc_id) = self.active_doc_id else {
            return;
        };
        if !self.loaded_doc_ids.contains(&doc_id) {
            return;
        }

        if let Some(prev) = self.active_render_cancel.take() {
            prev.cancel();
        }
        let cancel = CancellationToken::new();
        self.active_render_cancel = Some(cancel.clone());
        let scale = self.effective_render_scale();
        let scale_thousandths = Self::zoom_to_thousandths(scale);

        match self.docs.try_submit(DocRequest::RenderPage {
            doc_id,
            page_idx: self.active_page_idx,
            zoom: scale,
            cancel,
        }) {
            Ok(()) => {
                self.last_requested_render_key =
                    Some((doc_id, self.active_page_idx, scale_thousandths));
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
        let (x, y) = suggest_child_position(
            self.state.snapshot(),
            &self.forest,
            parent_id,
            &LayoutConfig::default(),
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

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use gloss_core::{AnnotationColor, AnnotationStyle, NormRect};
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

            // Extract blank whitespace region -> friendly status message, zero cards created.
            ctrl.handle_intent(UiIntent::ExtractTextExcerpt {
                doc_id: doc_a,
                page_idx: 0,
                selection_rect: NormRect::new(0.75, 0.75, 0.15, 0.15).unwrap(),
                style: AnnotationStyle::Highlight {
                    color: AnnotationColor::Yellow,
                },
                add_to_mindmap: true,
            });
            wait_for(&mut ctrl, "blank text status", |c| {
                c.status_message.as_deref() == Some("所选区域未检测到可选中文本")
            });
            assert!(ctrl.state.snapshot().cards.is_empty());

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

        let empty_region_tex = HashMap::new();
        let mut ctrl = AppController::open_with_debounce(&data_dir, 20).unwrap();
        assert!(ctrl.fit_to_width);
        assert!(ctrl.view_model(None, None, &empty_region_tex).fit_to_width);

        ctrl.open_pdf_path(&pdf_path);
        wait_for(&mut ctrl, "initial letter.pdf open and 1x render", |c| {
            c.state.snapshot().documents.len() == 1 && c.pending_page_texture.is_some()
        });

        let vm = ctrl.view_model(None, None, &empty_region_tex);
        assert!(vm.fit_to_width);
        assert_eq!(vm.active_page_size_pt, Some([612.0, 792.0]));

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
        assert!(!ctrl.view_model(None, None, &empty_region_tex).fit_to_width);
        ctrl.handle_intent(UiIntent::SetFitToWidth(true));
        assert!(ctrl.view_model(None, None, &empty_region_tex).fit_to_width);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
