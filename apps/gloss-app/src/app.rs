//! `eframe` + `wgpu` desktop application shell wrapping [`AppController`] and `gloss-ui`.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use gloss_core::{AnchorPayload, CardId, DocumentId, NormRect};
use gloss_ui::{
    apply_theme, install_cjk_fallback_fonts, render_workspace_ui, CardRegionTexture,
    PageTextureView, RegionPreview, TextShaper, UiIntent, UiLocalState,
};

use crate::app_config::{save_app_config, AppConfig};
use crate::controller::{AppController, AppError};

/// Hard GPU VRAM budget (`16 MB`) for decoded mindmap region-excerpt card textures.
pub const MINDMAP_TEX_VRAM_BUDGET_BYTES: usize = 16 * 1024 * 1024;

/// Hard GPU VRAM budget (`48 MB`) for cached PDF page textures.
pub const PDF_PAGE_TEX_VRAM_BUDGET_BYTES: usize = 48 * 1024 * 1024;

struct CachedPageTexture {
    #[allow(dead_code)]
    zoom_thousandths: u32,
    sub_rect: Option<NormRect>,
    handle: egui::TextureHandle,
    bytes: usize,
    last_used_seq: u64,
}

struct CachedBlobTexture {
    handle: egui::TextureHandle,
    #[allow(dead_code)]
    size_px: [u32; 2],
    bytes: usize,
    last_used_seq: u64,
}

enum DialogOutcome {
    OpenVaultFolder(Option<PathBuf>),
    ImportDocuments(Option<Vec<PathBuf>>),
    RelocateDir(DocumentId, Option<PathBuf>),
}

/// Desktop application shell integrating [`AppController`], `gloss-ui`, GPU texture uploads,
/// and non-blocking native file dialogs.
pub struct GlossDesktopApp {
    controller: AppController,
    egui_ctx: egui::Context,
    config_dir: Option<PathBuf>,
    local: UiLocalState,
    shaper: TextShaper,
    page_textures: HashMap<(DocumentId, u32), CachedPageTexture>,
    page_tex_lru_seq: u64,
    blob_tex_cache: HashMap<String, CachedBlobTexture>,
    blob_lru_seq: u64,
    card_region_tex_cache: HashMap<CardId, (String, egui::TextureHandle)>,
    dialog_tx: Sender<DialogOutcome>,
    dialog_rx: Receiver<DialogOutcome>,
    dialog_in_flight: bool,
}

impl GlossDesktopApp {
    /// Initializes the desktop app backed by workspace data inside `data_dir`.
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        data_dir: impl AsRef<Path>,
    ) -> Result<Self, AppError> {
        Self::new_with_config(cc, data_dir, None)
    }

    /// Initializes the desktop app backed by workspace data inside `data_dir` and optional
    /// app-level config directory for persisting `app_config.json`.
    pub fn new_with_config(
        cc: &eframe::CreationContext<'_>,
        data_dir: impl AsRef<Path>,
        config_dir: Option<PathBuf>,
    ) -> Result<Self, AppError> {
        let controller = AppController::open(data_dir)?;
        Ok(Self::from_controller(cc, controller, config_dir))
    }

    /// Initializes the desktop app inside a Folder-First Vault directory (`<vault_dir>/.glossgraph/`).
    pub fn new_in_vault(
        cc: &eframe::CreationContext<'_>,
        vault_dir: impl AsRef<Path>,
        config_dir: Option<PathBuf>,
    ) -> Result<Self, AppError> {
        let controller = AppController::open_vault(vault_dir)?;
        Ok(Self::from_controller(cc, controller, config_dir))
    }

    fn from_controller(
        cc: &eframe::CreationContext<'_>,
        controller: AppController,
        config_dir: Option<PathBuf>,
    ) -> Self {
        let mut shaper = TextShaper::new();
        apply_theme(&cc.egui_ctx);
        let _ = install_cjk_fallback_fonts(&cc.egui_ctx, &mut shaper);

        let wake_ctx = cc.egui_ctx.clone();
        controller.set_wake_callback(std::sync::Arc::new(move || wake_ctx.request_repaint()));

        let (dialog_tx, dialog_rx) = mpsc::channel();

        Self {
            controller,
            egui_ctx: cc.egui_ctx.clone(),
            config_dir,
            local: UiLocalState::new(),
            shaper,
            page_textures: HashMap::new(),
            page_tex_lru_seq: 0,
            blob_tex_cache: HashMap::new(),
            blob_lru_seq: 0,
            card_region_tex_cache: HashMap::new(),
            dialog_tx,
            dialog_rx,
            dialog_in_flight: false,
        }
    }

    /// Returns a read-only reference to the underlying [`AppController`].
    #[must_use]
    pub fn controller(&self) -> &AppController {
        &self.controller
    }

    /// Returns mutable access to the underlying [`AppController`].
    pub fn controller_mut(&mut self) -> &mut AppController {
        &mut self.controller
    }

    /// Returns the total GPU VRAM bytes currently occupied by cached PDF page textures.
    #[must_use]
    pub fn page_tex_bytes(&self) -> usize {
        self.page_textures.values().map(|entry| entry.bytes).sum()
    }

    /// Returns the total GPU VRAM bytes currently occupied by cached mindmap region textures.
    #[must_use]
    pub fn mindmap_tex_bytes(&self) -> usize {
        self.blob_tex_cache.values().map(|entry| entry.bytes).sum()
    }

    /// Switches the active workspace to `new_vault_dir`, flushing current storage, clearing GPU
    /// caches, persisting `last_vault_dir`, and triggering a background vault PDF scan.
    pub fn switch_vault_folder(&mut self, new_vault_dir: PathBuf) {
        let _ = self.controller.flush_storage();

        match AppController::open_vault(&new_vault_dir) {
            Ok(mut next_controller) => {
                if let Some(cfg_dir) = self.config_dir.clone() {
                    let cfg = AppConfig {
                        last_vault_dir: Some(new_vault_dir.clone()),
                    };
                    let _ = thread::Builder::new()
                        .name("gloss-save-config".to_owned())
                        .spawn(move || {
                            let _ = save_app_config(&cfg_dir, &cfg);
                        });
                }

                let wake_ctx = self.egui_ctx.clone();
                next_controller
                    .set_wake_callback(std::sync::Arc::new(move || wake_ctx.request_repaint()));

                let name = next_controller
                    .vault_dir_name()
                    .unwrap_or("工作文件夹")
                    .to_owned();
                next_controller.set_status(format!("已切换工作文件夹「{name}」"), false);

                self.controller = next_controller;
                self.page_textures.clear();
                self.page_tex_lru_seq = 0;
                self.blob_tex_cache.clear();
                self.card_region_tex_cache.clear();
                self.local = UiLocalState::new();
            }
            Err(err) => {
                self.controller
                    .set_status(format!("切换工作文件夹失败：{err}"), false);
            }
        }
    }

    fn poll_dialog_results(&mut self) {
        while let Ok(outcome) = self.dialog_rx.try_recv() {
            self.dialog_in_flight = false;
            match outcome {
                DialogOutcome::OpenVaultFolder(Some(vault_dir)) => {
                    self.switch_vault_folder(vault_dir);
                }
                DialogOutcome::OpenVaultFolder(None) => {
                    self.controller.set_status("已取消选择工作文件夹", false);
                }
                DialogOutcome::ImportDocuments(Some(paths)) if !paths.is_empty() => {
                    self.controller
                        .handle_intent(UiIntent::ImportExternalDocuments(paths));
                }
                DialogOutcome::ImportDocuments(_) => {
                    self.controller.set_status("已取消导入文档", false);
                }
                DialogOutcome::RelocateDir(doc_id, Some(dir)) => {
                    self.controller.relocate_doc_from_dir(doc_id, dir);
                }
                DialogOutcome::RelocateDir(_, None) => {
                    self.controller.set_status("已取消选择重定位目录", false);
                }
            }
        }
    }

    fn spawn_open_vault_folder_dialog(&mut self, ctx: &egui::Context) {
        if self.dialog_in_flight {
            self.controller
                .set_status("已有文件对话框处于打开状态", false);
            return;
        }
        self.dialog_in_flight = true;

        let initial_dir = self.controller.vault_dir.clone().filter(|dir| dir.exists());
        let tx = self.dialog_tx.clone();
        let repaint_ctx = ctx.clone();

        if let Err(err) = thread::Builder::new()
            .name("gloss-open-vault-dialog".to_owned())
            .spawn(move || {
                let mut dialog = rfd::FileDialog::new().set_title("选择 PDF 工作文件夹");
                if let Some(dir) = initial_dir {
                    dialog = dialog.set_directory(dir);
                }
                let picked = dialog.pick_folder();
                let _ = tx.send(DialogOutcome::OpenVaultFolder(picked));
                repaint_ctx.request_repaint();
            })
        {
            self.dialog_in_flight = false;
            self.controller
                .set_status(format!("无法打开文件夹对话框：{err}"), false);
        }
    }

    fn spawn_import_documents_dialog(&mut self, ctx: &egui::Context) {
        if self.dialog_in_flight {
            self.controller
                .set_status("已有文件对话框处于打开状态", false);
            return;
        }
        self.dialog_in_flight = true;

        let initial_dir = self.controller.vault_dir.clone().filter(|dir| dir.exists());
        let tx = self.dialog_tx.clone();
        let repaint_ctx = ctx.clone();

        if let Err(err) = thread::Builder::new()
            .name("gloss-import-docs-dialog".to_owned())
            .spawn(move || {
                let mut dialog = rfd::FileDialog::new()
                    .set_title("导入文档到当前工作文件夹")
                    .add_filter(
                        "支持的文档 (PDF/图片/MD/TXT/EPUB)",
                        &[
                            "pdf", "png", "jpg", "jpeg", "webp", "md", "markdown", "txt", "epub",
                        ],
                    );
                if let Some(dir) = initial_dir {
                    dialog = dialog.set_directory(dir);
                }
                let picked = dialog.pick_files();
                let _ = tx.send(DialogOutcome::ImportDocuments(picked));
                repaint_ctx.request_repaint();
            })
        {
            self.dialog_in_flight = false;
            self.controller
                .set_status(format!("无法打开文件对话框：{err}"), false);
        }
    }

    fn spawn_relocate_dir_dialog(&mut self, ctx: &egui::Context, doc_id: DocumentId) {
        if self.dialog_in_flight {
            self.controller
                .set_status("已有文件对话框处于打开状态", false);
            return;
        }
        self.dialog_in_flight = true;

        let initial_dir = self
            .controller
            .state
            .snapshot()
            .documents
            .get(&doc_id)
            .and_then(|doc| Path::new(&doc.file_path).parent())
            .filter(|dir| dir.exists())
            .map(Path::to_path_buf)
            .or_else(|| self.controller.vault_dir.clone().filter(|dir| dir.exists()));

        let tx = self.dialog_tx.clone();
        let repaint_ctx = ctx.clone();

        if let Err(err) = thread::Builder::new()
            .name("gloss-relocate-dialog".to_owned())
            .spawn(move || {
                let mut dialog = rfd::FileDialog::new().set_title("选择包含已移动 PDF 的文件夹");
                if let Some(dir) = initial_dir {
                    dialog = dialog.set_directory(dir);
                }
                let picked = dialog.pick_folder();
                let _ = tx.send(DialogOutcome::RelocateDir(doc_id, picked));
                repaint_ctx.request_repaint();
            })
        {
            self.dialog_in_flight = false;
            self.controller
                .set_status(format!("无法打开目录对话框：{err}"), false);
        }
    }

    fn upload_pending_textures(&mut self, ctx: &egui::Context) {
        let mut updates = std::mem::take(&mut self.controller.pending_page_textures);
        if let Some(single) = self.controller.pending_page_texture.take() {
            if !updates
                .iter()
                .any(|u| u.doc_id == single.doc_id && u.page_idx == single.page_idx)
            {
                updates.push(single);
            }
        }

        for pending in updates {
            if self.controller.active_doc_id == Some(pending.doc_id) {
                let image = egui::ColorImage::from_rgba_unmultiplied(
                    [pending.width as usize, pending.height as usize],
                    &pending.rgba,
                );
                let tex_name = format!(
                    "gloss_page_{}_{}_{}",
                    pending.doc_id, pending.page_idx, pending.zoom_thousandths
                );
                let handle = ctx.load_texture(tex_name, image, egui::TextureOptions::LINEAR);
                let bytes = (pending.width as usize)
                    .saturating_mul(pending.height as usize)
                    .saturating_mul(4);
                self.page_tex_lru_seq = self.page_tex_lru_seq.wrapping_add(1);
                let seq = self.page_tex_lru_seq;
                self.page_textures.insert(
                    (pending.doc_id, pending.page_idx),
                    CachedPageTexture {
                        zoom_thousandths: pending.zoom_thousandths,
                        sub_rect: pending.sub_rect,
                        handle,
                        bytes,
                        last_used_seq: seq,
                    },
                );
            }
        }

        self.evict_page_textures_within_budget();

        let mut uploaded_blobs = false;
        for pending in self.controller.take_pending_region_textures() {
            let tex_name = format!("gloss_region_{}", pending.blob_hash);
            let width = pending.width;
            let height = pending.height;
            let rgba = pending.rgba;
            if !self.blob_tex_cache.contains_key(&pending.blob_hash) {
                let t_tex = std::time::Instant::now();
                let image = egui::ColorImage::from_rgba_unmultiplied(
                    [width as usize, height as usize],
                    &rgba,
                );
                let handle = ctx.load_texture(tex_name, image, egui::TextureOptions::LINEAR);
                let bytes = (width as usize)
                    .saturating_mul(height as usize)
                    .saturating_mul(4);
                self.blob_lru_seq = self.blob_lru_seq.wrapping_add(1);
                let seq = self.blob_lru_seq;
                self.blob_tex_cache.insert(
                    pending.blob_hash,
                    CachedBlobTexture {
                        handle,
                        size_px: [width, height],
                        bytes,
                        last_used_seq: seq,
                    },
                );
                uploaded_blobs = true;
                tracing::debug!(
                    target: "gloss_app::perf",
                    tex_upload_us = t_tex.elapsed().as_micros(),
                    width,
                    height,
                    "uploaded raw RGBA region texture directly to GPU"
                );
            }
        }

        if uploaded_blobs {
            tracing::info!(
                target: "gloss_app::perf",
                mindmap_tex_bytes = self.mindmap_tex_bytes(),
                pdf_cache_bytes = self.controller.docs.cache_bytes(),
                "texture memory budget"
            );
        }

        let snapshot = self.controller.state.snapshot();
        self.card_region_tex_cache
            .retain(|card_id, _| snapshot.cards.contains_key(card_id));
        for (&card_id, card) in &snapshot.cards {
            let region_hash = card.all_anchor_ids().into_iter().find_map(|aid| {
                snapshot.anchors.get(&aid).and_then(|a| match &a.payload {
                    AnchorPayload::Region {
                        image_blob_hash, ..
                    } if !image_blob_hash.is_empty() => Some(image_blob_hash.as_str()),
                    _ => None,
                })
            });
            match region_hash {
                Some(hash) => {
                    let already_matches = self
                        .card_region_tex_cache
                        .get(&card_id)
                        .is_some_and(|(cached_hash, _)| cached_hash == hash);
                    if !already_matches {
                        if let Some(entry) = self.blob_tex_cache.get(hash) {
                            self.card_region_tex_cache
                                .insert(card_id, (hash.to_owned(), entry.handle.clone()));
                        } else {
                            self.card_region_tex_cache.remove(&card_id);
                        }
                    }
                }
                None => {
                    self.card_region_tex_cache.remove(&card_id);
                }
            }
        }
    }

    /// Enforces the [`PDF_PAGE_TEX_VRAM_BUDGET_BYTES`] (`48 MB`) Pin-Visible GPU LRU cap and
    /// notifies [`AppController::on_page_texture_evicted`] for every evicted page so revisit
    /// scheduling never deadlocks.
    pub fn evict_page_textures_within_budget(&mut self) {
        let Some(active_doc_id) = self.controller.active_doc_id else {
            let all_keys: Vec<(DocumentId, u32)> = self.page_textures.keys().copied().collect();
            for (doc_id, page_idx) in all_keys {
                self.page_textures.remove(&(doc_id, page_idx));
                self.controller.on_page_texture_evicted(doc_id, page_idx);
            }
            return;
        };

        let raw_vis = self.controller.visible_page_range();
        let vis_min = raw_vis.0.min(raw_vis.1);
        let vis_max = raw_vis.0.max(raw_vis.1);
        let raw_win = self.controller.window_page_range();
        let win_min = raw_win.0.min(raw_win.1);
        let win_max = raw_win.0.max(raw_win.1);

        for (&(d, p), entry) in &mut self.page_textures {
            if d == active_doc_id && p >= vis_min && p <= vis_max {
                self.page_tex_lru_seq = self.page_tex_lru_seq.wrapping_add(1);
                entry.last_used_seq = self.page_tex_lru_seq;
            }
        }

        let other_doc_keys: Vec<(DocumentId, u32)> = self
            .page_textures
            .keys()
            .copied()
            .filter(|&(d, _)| d != active_doc_id)
            .collect();
        for (doc_id, page_idx) in other_doc_keys {
            self.page_textures.remove(&(doc_id, page_idx));
            self.controller.on_page_texture_evicted(doc_id, page_idx);
        }

        while self.page_tex_bytes() > PDF_PAGE_TEX_VRAM_BUDGET_BYTES {
            let victim = self
                .page_textures
                .iter()
                .filter(|(&(d, p), _)| !(d == active_doc_id && p >= vis_min && p <= vis_max))
                .max_by_key(|(&(_d, p), entry)| {
                    let outside_window = p < win_min || p > win_max;
                    if outside_window {
                        (1u8, 0u32, std::cmp::Reverse(entry.last_used_seq), p)
                    } else {
                        let dist_from_vis = if p < vis_min {
                            vis_min - p
                        } else {
                            p.saturating_sub(vis_max)
                        };
                        (
                            0u8,
                            dist_from_vis,
                            std::cmp::Reverse(entry.last_used_seq),
                            p,
                        )
                    }
                })
                .map(|(&key, _)| key);

            let Some(victim_key) = victim else {
                // Only pinned visible pages remain; never self-evict visible pages.
                break;
            };
            self.page_textures.remove(&victim_key);
            self.controller
                .on_page_texture_evicted(victim_key.0, victim_key.1);
        }
    }

    /// Immediately releases GPU textures for off-screen mindmap cards and enforces the hard
    /// [`MINDMAP_TEX_VRAM_BUDGET_BYTES`] (`16 MB`) LRU cap.
    pub fn evict_offscreen_and_enforce_vram_budget(&mut self, visible_card_ids: &BTreeSet<CardId>) {
        let active_hashes: HashSet<String> = {
            let snapshot = self.controller.state.snapshot();
            let mut hashes = HashSet::new();
            for card_id in visible_card_ids
                .iter()
                .copied()
                .chain(self.controller.selected_card_id)
            {
                let Some(card) = snapshot.cards.get(&card_id) else {
                    continue;
                };
                for aid in card.all_anchor_ids() {
                    if let Some(anchor) = snapshot.anchors.get(&aid) {
                        if let AnchorPayload::Region {
                            image_blob_hash, ..
                        } = &anchor.payload
                        {
                            if !image_blob_hash.is_empty() {
                                hashes.insert(image_blob_hash.clone());
                            }
                        }
                    }
                }
            }
            hashes
        };

        for hash in &active_hashes {
            if let Some(entry) = self.blob_tex_cache.get_mut(hash) {
                self.blob_lru_seq = self.blob_lru_seq.wrapping_add(1);
                entry.last_used_seq = self.blob_lru_seq;
            }
        }

        let mut evicted_hashes: Vec<String> = self
            .blob_tex_cache
            .keys()
            .filter(|hash| !active_hashes.contains(*hash))
            .cloned()
            .collect();

        for hash in &evicted_hashes {
            self.blob_tex_cache.remove(hash);
            self.controller.decoded_blob_hashes.remove(hash);
        }

        while self.mindmap_tex_bytes() > MINDMAP_TEX_VRAM_BUDGET_BYTES {
            let Some(victim_hash) = self
                .blob_tex_cache
                .iter()
                .min_by_key(|(_, entry)| entry.last_used_seq)
                .map(|(hash, _)| hash.clone())
            else {
                break;
            };
            self.blob_tex_cache.remove(&victim_hash);
            self.controller.decoded_blob_hashes.remove(&victim_hash);
            evicted_hashes.push(victim_hash);
        }

        if !evicted_hashes.is_empty() {
            self.card_region_tex_cache
                .retain(|_, (hash, _)| self.blob_tex_cache.contains_key(hash));
            tracing::info!(
                target: "gloss_app::perf",
                evicted_count = evicted_hashes.len(),
                mindmap_tex_bytes = self.mindmap_tex_bytes(),
                pdf_cache_bytes = self.controller.docs.cache_bytes(),
                "texture memory budget"
            );
        }
    }

    fn evict_unreferenced_blob_textures(&mut self, candidate_hashes: &[String]) {
        if candidate_hashes.is_empty() {
            return;
        }
        let snapshot = self.controller.state.snapshot();
        for hash in candidate_hashes {
            let still_referenced = snapshot
                .anchors
                .values()
                .any(|anchor| match &anchor.payload {
                    AnchorPayload::Region {
                        image_blob_hash, ..
                    } => image_blob_hash == hash,
                    _ => false,
                });
            if !still_referenced {
                self.blob_tex_cache.remove(hash);
                self.controller.decoded_blob_hashes.remove(hash);
            }
        }
    }
}

impl eframe::App for GlossDesktopApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        self.poll_dialog_results();
        let _bg_changed = self.controller.poll_background_events();
        self.upload_pending_textures(&ctx);

        let active_page_textures: HashMap<u32, PageTextureView> = self
            .controller
            .active_doc_id
            .map(|active_doc_id| {
                self.page_textures
                    .iter()
                    .filter_map(|(&(doc_id, page_idx), cached)| {
                        if doc_id == active_doc_id {
                            let size = cached.handle.resolution();
                            Some((
                                page_idx,
                                PageTextureView::with_sub_rect(
                                    cached.handle.id(),
                                    [size[0] as u32, size[1] as u32],
                                    cached.sub_rect,
                                ),
                            ))
                        } else {
                            None
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();

        let page_tex_view = active_page_textures
            .get(&self.controller.active_page_idx)
            .copied();

        let card_region_textures: HashMap<CardId, CardRegionTexture> = self
            .card_region_tex_cache
            .iter()
            .map(|(&card_id, (_, handle))| {
                let size = handle.resolution();
                (
                    card_id,
                    CardRegionTexture {
                        texture_id: handle.id(),
                        size_px: [size[0] as u32, size[1] as u32],
                    },
                )
            })
            .collect();

        let region_tex_view = self
            .controller
            .selected_card_id
            .and_then(|card_id| self.card_region_tex_cache.get(&card_id))
            .map(|(hash, handle)| {
                let size = handle.resolution();
                RegionPreview {
                    blob_hash: hash.as_str(),
                    texture_id: handle.id(),
                    size_px: [size[0] as u32, size[1] as u32],
                }
            });

        let intents = {
            let vm = self.controller.view_model(
                page_tex_view,
                &active_page_textures,
                region_tex_view,
                &card_region_textures,
            );
            render_workspace_ui(ui, &vm, &mut self.local, &mut self.shaper)
        };
        self.controller.focus_mindmap_node_request = None;
        self.controller.focus_sidebar_card_request = None;
        self.controller.scroll_to_target = None;

        for intent in intents {
            match intent {
                UiIntent::RequestOpenVaultFolderDialog => self.spawn_open_vault_folder_dialog(&ctx),
                UiIntent::RequestOpenDocumentDialog => self.spawn_import_documents_dialog(&ctx),
                UiIntent::RequestRelocateDocumentDialog { doc_id } => {
                    self.spawn_relocate_dir_dialog(&ctx, doc_id);
                }
                UiIntent::CloseDocumentTab(doc_id) => {
                    self.page_textures.retain(|&(d, _), _| d != doc_id);
                    self.controller
                        .handle_intent(UiIntent::CloseDocumentTab(doc_id));
                }
                UiIntent::RemoveDocument {
                    doc_id,
                    move_to_trash,
                } => {
                    self.page_textures.retain(|&(d, _), _| d != doc_id);
                    self.controller.handle_intent(UiIntent::RemoveDocument {
                        doc_id,
                        move_to_trash,
                    });
                }
                UiIntent::DeleteCardPermanently { card_id } => {
                    let mut candidate_hashes = Vec::new();
                    if let Some((hash, _)) = self.card_region_tex_cache.remove(&card_id) {
                        candidate_hashes.push(hash);
                    }
                    {
                        let snapshot = self.controller.state.snapshot();
                        if let Some(card) = snapshot.cards.get(&card_id) {
                            for aid in card.all_anchor_ids() {
                                if let Some(anchor) = snapshot.anchors.get(&aid) {
                                    if let AnchorPayload::Region {
                                        image_blob_hash, ..
                                    } = &anchor.payload
                                    {
                                        if !image_blob_hash.is_empty()
                                            && !candidate_hashes.contains(image_blob_hash)
                                        {
                                            candidate_hashes.push(image_blob_hash.clone());
                                        }
                                    }
                                }
                            }
                        }
                    }
                    self.controller
                        .handle_intent(UiIntent::DeleteCardPermanently { card_id });
                    self.evict_unreferenced_blob_textures(&candidate_hashes);
                }
                other => self.controller.handle_intent(other),
            }
        }

        let visible_cards = self.local.visible_mindmap_card_ids.clone();
        self.evict_offscreen_and_enforce_vram_budget(&visible_cards);
        self.controller
            .queue_missing_card_region_blobs(&visible_cards);

        if self.local.split_anim.is_some() {
            ctx.request_repaint();
        } else if self.controller.has_pending_background_work()
            || self.local.focus_pulse.is_some()
            || self.local.camera_focus_target.is_some()
            || self.local.node_focus_pulse.is_some()
            || self.local.mindmap_node_pulse.is_some()
            || self.local.toast.current().is_some()
            || self.controller.focus_mindmap_node_request.is_some()
            || self.controller.focus_sidebar_card_request.is_some()
            || self.controller.scroll_to_target.is_some()
        {
            ctx.request_repaint_after(Duration::from_millis(16));
        } else if self.local.pending_key_prefix.is_some() {
            ctx.request_repaint_after(Duration::from_millis(120));
        }
    }

    fn on_exit(&mut self) {
        let _ = self.controller.flush_storage();
    }
}

#[cfg(test)]
mod tests {
    use eframe::App as _;
    use gloss_core::DocumentId;

    use super::*;

    #[test]
    fn headless_desktop_app_initializes_and_renders_frame_without_blocking() {
        let temp_dir = std::env::temp_dir().join(format!(
            "gloss-app-ui-smoke-{}-{}",
            std::process::id(),
            DocumentId::new()
        ));
        std::fs::create_dir_all(&temp_dir).unwrap();

        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = GlossDesktopApp::new(&cc, &temp_dir).unwrap();
        let mut frame = eframe::Frame::_new_kittest();

        // Startup must apply Apple HIG theme cleanly and keep status_message empty (no Renderer banner).
        assert_eq!(
            ctx.style_of(egui::Theme::Dark).visuals.panel_fill,
            gloss_ui::theme::SURFACE_PRIMARY
        );
        assert!(app.controller().status_message.is_none());

        let doc_id = DocumentId::new();
        let ctrl = app.controller_mut();
        ctrl.active_doc_id = Some(doc_id);
        ctrl.active_page_idx = 0;
        ctrl.pending_page_texture = Some(crate::controller::PendingTextureUpdate {
            doc_id,
            page_idx: 0,
            zoom_thousandths: ctrl.zoom_thousandths(),
            width: 4,
            height: 4,
            rgba: std::sync::Arc::from(vec![255u8; 4 * 4 * 4]),
            pass: gloss_doc::RenderPass::HiResPass2,
            sub_rect: None,
        });
        ctrl.pending_region_textures
            .push(crate::controller::PendingRegionTexture {
                blob_hash: "deadbeef".to_owned(),
                width: 2,
                height: 2,
                rgba: std::sync::Arc::from(vec![128u8; 2 * 2 * 4]),
            });

        let screen_rect = Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(1280.0, 800.0),
        ));
        let out = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.1),
                ..Default::default()
            },
            |ui| {
                app.ui(ui, &mut frame);
            },
        );
        out.drop_without_applying_deltas();
        assert!(app.controller().pending_page_texture.is_none());
        assert!(app.controller().pending_region_textures.is_empty());
        assert!(
            app.page_textures.contains_key(&(doc_id, 0)),
            "active page texture must be uploaded into multi-page cache"
        );

        // Changing render_scale (e.g. during divider drag) must NOT drop or blank out page_textures.
        app.controller_mut()
            .handle_intent(UiIntent::RequestRenderScale { scale: 1.75 });
        let resize_out = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.15),
                ..Default::default()
            },
            |ui| {
                app.ui(ui, &mut frame);
            },
        );
        resize_out.drop_without_applying_deltas();
        assert!(
            app.page_textures.contains_key(&(doc_id, 0)),
            "existing texture must remain visible while higher-DPI render is in flight"
        );

        // Create two standalone cards and verify Cmd/Ctrl+Z triggers exactly ONE Undo (no double-undo).
        app.controller_mut()
            .handle_intent(UiIntent::CreateStandaloneCard {
                title_or_excerpt: "卡片一".to_owned(),
                parent_node_id: None,
            });
        app.controller_mut()
            .handle_intent(UiIntent::CreateStandaloneCard {
                title_or_excerpt: "卡片二".to_owned(),
                parent_node_id: None,
            });
        assert_eq!(app.controller().state.snapshot().cards.len(), 2);

        let undo_out = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.2),
                events: vec![egui::Event::Key {
                    key: egui::Key::Z,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::COMMAND,
                }],
                ..Default::default()
            },
            |ui| {
                app.ui(ui, &mut frame);
            },
        );
        undo_out.drop_without_applying_deltas();
        assert_eq!(
            app.controller().state.snapshot().cards.len(),
            1,
            "Cmd/Ctrl+Z must undo exactly once, not double-undo"
        );

        app.on_exit();
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn mindmap_vram_eviction_enforces_16mb_budget_and_releases_offscreen_textures() {
        use gloss_core::{Command, DocumentFingerprint, DocumentFormat};

        let temp_dir = std::env::temp_dir().join(format!(
            "gloss-app-vram-budget-{}-{}",
            std::process::id(),
            DocumentId::new()
        ));
        std::fs::create_dir_all(&temp_dir).unwrap();

        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = GlossDesktopApp::new(&cc, &temp_dir).unwrap();

        let doc_id = DocumentId::new();
        app.controller_mut()
            .dispatch_command(Command::RegisterDocument {
                doc_id: Some(doc_id),
                title: "VRAM Test".to_owned(),
                file_path: temp_dir.join("vram.pdf").to_string_lossy().into_owned(),
                relative_path: None,
                format: DocumentFormat::Pdf,
                page_count: 1,
                fingerprint: DocumentFingerprint {
                    file_size: 1024,
                    head_tail_blake3: "vram-test-fp".to_owned(),
                },
                now_ms: 1,
            })
            .unwrap();

        // Create 6 region-excerpt cards each backed by a ~4 MB RGBA texture (1024x1024x4 = 4 MB).
        // Total = 24 MB > 16 MB hard budget.
        let mut card_ids = Vec::new();
        let mut hashes = Vec::new();
        for idx in 0..6u32 {
            let hash = format!("{idx:064x}");
            app.controller_mut()
                .dispatch_command(Command::CreateRegionExcerpt {
                    doc_id,
                    page_idx: 0,
                    norm_rect: NormRect::new(0.1, 0.1, 0.2, 0.2).unwrap(),
                    image_blob_hash: hash.clone(),
                    caption: format!("Region {idx}"),
                    note_markdown: String::new(),
                    mindmap: None,
                    now_ms: 10 + i64::from(idx),
                })
                .unwrap();
            let card_id = app.controller().selected_card_id.unwrap();
            card_ids.push(card_id);
            hashes.push(hash.clone());
            app.controller_mut()
                .decoded_blob_hashes
                .insert(hash.clone());
            app.controller_mut().pending_region_textures.push(
                crate::controller::PendingRegionTexture {
                    blob_hash: hash,
                    width: 1024,
                    height: 1024,
                    rgba: std::sync::Arc::from(vec![64u8; 1024 * 1024 * 4]),
                },
            );
        }
        // Clear selected_card_id so eviction strictly follows visible_card_ids.
        app.controller_mut().selected_card_id = None;

        // Upload all 6 textures (~24 MB total).
        app.upload_pending_textures(&ctx);
        assert_eq!(app.blob_tex_cache.len(), 6);
        assert_eq!(app.mindmap_tex_bytes(), 6 * 4 * 1024 * 1024);

        // 1. All 6 visible -> LRU eviction enforces strict <= 16 MB VRAM cap (at most 4 textures).
        let all_visible: BTreeSet<CardId> = card_ids.iter().copied().collect();
        app.evict_offscreen_and_enforce_vram_budget(&all_visible);
        assert!(
            app.mindmap_tex_bytes() <= MINDMAP_TEX_VRAM_BUDGET_BYTES,
            "mindmap VRAM {} must be <= {} bytes",
            app.mindmap_tex_bytes(),
            MINDMAP_TEX_VRAM_BUDGET_BYTES
        );
        assert_eq!(app.blob_tex_cache.len(), 4);
        assert_eq!(app.controller().decoded_blob_hashes.len(), 4);

        // 2. Pan away so only 1 card remains visible -> off-screen textures are released immediately.
        let remaining_hash = app.blob_tex_cache.keys().next().unwrap().clone();
        let remaining_idx = hashes.iter().position(|h| h == &remaining_hash).unwrap();
        let mut single_visible = BTreeSet::new();
        single_visible.insert(card_ids[remaining_idx]);
        app.evict_offscreen_and_enforce_vram_budget(&single_visible);
        assert_eq!(app.blob_tex_cache.len(), 1);
        assert!(app.blob_tex_cache.contains_key(&remaining_hash));
        assert_eq!(app.mindmap_tex_bytes(), 4 * 1024 * 1024);

        // 3. Pan completely off-screen (empty visible set) -> 0 bytes resident, decoded_blob_hashes cleared.
        app.evict_offscreen_and_enforce_vram_budget(&BTreeSet::new());
        assert_eq!(app.blob_tex_cache.len(), 0);
        assert_eq!(app.card_region_tex_cache.len(), 0);
        assert_eq!(app.mindmap_tex_bytes(), 0);
        assert!(app.controller().decoded_blob_hashes.is_empty());

        app.on_exit();
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn page_textures_48mb_lru_pins_visible_pages_and_syncs_eviction_to_controller() {
        use gloss_doc::{create_minimal_test_pdf, RenderPass};
        use gloss_ui::{PageRenderPlanItem, ReaderRenderPriority};

        let temp_dir = std::env::temp_dir().join(format!(
            "gloss-app-page-vram-48mb-{}-{}",
            std::process::id(),
            DocumentId::new()
        ));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let data_dir = temp_dir.join("data");
        let pdf_path = temp_dir.join("ten_pages.pdf");
        let labels: Vec<String> = (1..=10).map(|i| format!("Page {i}")).collect();
        let label_refs: Vec<&str> = labels.iter().map(String::as_str).collect();
        std::fs::write(&pdf_path, create_minimal_test_pdf(&label_refs)).unwrap();

        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = GlossDesktopApp::new(&cc, &data_dir).unwrap();

        app.controller_mut().open_pdf_path(&pdf_path);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            let _ = app.controller_mut().poll_background_events();
            if app.controller().state.snapshot().documents.len() == 1
                && app.controller().pending_page_texture.is_some()
            {
                break;
            }
            assert!(std::time::Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }
        let doc_id = app.controller().active_doc_id.unwrap();
        app.controller_mut().pending_page_texture.take();
        app.controller_mut().pending_page_textures.clear();

        // Render real pages 0..=7 across two SyncVisiblePages passes so `rendered_page_scales`
        // tracks all 8 pages genuinely.
        let plan_low: Vec<PageRenderPlanItem> = (0..=4)
            .map(|p| PageRenderPlanItem {
                page_idx: p,
                scale: 1.0,
                priority: ReaderRenderPriority::P0Visible,
                want_hires: true,
            })
            .collect();
        app.controller_mut()
            .handle_intent(UiIntent::SyncVisiblePages {
                active_page_idx: 2,
                visible_range: (0, 4),
                window_range: (0, 4),
                render_pages: (0..=4).map(|p| (p, 1.0)).collect(),
                render_plan: plan_low,
                hires_ready: true,
                sub_rects: Vec::new(),
            });
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            let _ = app.controller_mut().poll_background_events();
            if !app.controller().has_pending_background_work()
                && (0..=4).all(|p| app.controller().has_rendered_page_record(doc_id, p))
            {
                break;
            }
            assert!(std::time::Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }

        let plan_high: Vec<PageRenderPlanItem> = (4..=9)
            .map(|p| PageRenderPlanItem {
                page_idx: p,
                scale: 1.0,
                priority: if p == 5 || p == 6 {
                    ReaderRenderPriority::P0Visible
                } else {
                    ReaderRenderPriority::P1NearPrefetch
                },
                want_hires: true,
            })
            .collect();
        app.controller_mut()
            .handle_intent(UiIntent::SyncVisiblePages {
                active_page_idx: 5,
                visible_range: (5, 6),
                window_range: (4, 9),
                render_pages: (4..=9).map(|p| (p, 1.0)).collect(),
                render_plan: plan_high,
                hires_ready: true,
                sub_rects: Vec::new(),
            });
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            let _ = app.controller_mut().poll_background_events();
            if !app.controller().has_pending_background_work()
                && (4..=7).all(|p| app.controller().has_rendered_page_record(doc_id, p))
            {
                break;
            }
            assert!(std::time::Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }
        app.controller_mut().pending_page_texture.take();
        app.controller_mut().pending_page_textures.clear();

        // Inject 8 page textures of 8 MB each (2048x1024x4 = 8 MB -> 64 MB total > 48 MB).
        // Visible range is (5, 6), window range is (4, 9), so pages 0..=3 are outside window.
        let big_rgba: std::sync::Arc<[u8]> = std::sync::Arc::from(vec![200u8; 2048 * 1024 * 4]);
        for p in 0..=7u32 {
            app.controller_mut().pending_page_textures.push(
                crate::controller::PendingTextureUpdate {
                    doc_id,
                    page_idx: p,
                    zoom_thousandths: 1000,
                    width: 2048,
                    height: 1024,
                    rgba: std::sync::Arc::clone(&big_rgba),
                    pass: RenderPass::HiResPass2,
                    sub_rect: None,
                },
            );
        }
        app.upload_pending_textures(&ctx);

        assert!(
            app.page_tex_bytes() <= PDF_PAGE_TEX_VRAM_BUDGET_BYTES,
            "page texture VRAM {} must be <= {}",
            app.page_tex_bytes(),
            PDF_PAGE_TEX_VRAM_BUDGET_BYTES
        );
        // Visible pages 5 and 6 MUST remain pinned.
        assert!(app.page_textures.contains_key(&(doc_id, 5)));
        assert!(app.page_textures.contains_key(&(doc_id, 6)));
        assert!(app.controller().has_rendered_page_record(doc_id, 5));
        assert!(app.controller().has_rendered_page_record(doc_id, 6));

        // At least 2 outside-window pages (0, 1) must be evicted AND synchronized with controller.
        let evicted_pages: Vec<u32> = (0..=7u32)
            .filter(|&p| !app.page_textures.contains_key(&(doc_id, p)))
            .collect();
        assert_eq!(evicted_pages, vec![0, 1]);
        for p in &evicted_pages {
            assert!(
                !app.controller().has_rendered_page_record(doc_id, *p),
                "evicted page {p} must be cleared from controller.rendered_page_scales"
            );
        }

        // Revisiting evicted page 0 must re-submit and complete rendering cleanly (zero deadlock).
        app.controller_mut()
            .handle_intent(UiIntent::SyncVisiblePages {
                active_page_idx: 0,
                visible_range: (0, 0),
                window_range: (0, 2),
                render_pages: vec![(0, 1.0)],
                render_plan: vec![PageRenderPlanItem {
                    page_idx: 0,
                    scale: 1.0,
                    priority: ReaderRenderPriority::P0Visible,
                    want_hires: true,
                }],
                hires_ready: true,
                sub_rects: Vec::new(),
            });
        assert!(app.controller().inflight_page_renders_len() > 0);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            let _ = app.controller_mut().poll_background_events();
            if !app.controller().has_pending_background_work()
                && app.controller().has_rendered_page_record(doc_id, 0)
            {
                break;
            }
            assert!(std::time::Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }

        // Extreme Pin-Visible test: even if ONLY pinned visible pages exist and exceed 48 MB
        // (7 visible pages * 8 MB = 56 MB > 48 MB), visible pages MUST NEVER self-evict.
        let vis_7_plan: Vec<PageRenderPlanItem> = (0..=6)
            .map(|p| PageRenderPlanItem {
                page_idx: p,
                scale: 1.0,
                priority: ReaderRenderPriority::P0Visible,
                want_hires: true,
            })
            .collect();
        app.controller_mut()
            .handle_intent(UiIntent::SyncVisiblePages {
                active_page_idx: 3,
                visible_range: (0, 6),
                window_range: (0, 6),
                render_pages: (0..=6).map(|p| (p, 1.0)).collect(),
                render_plan: vis_7_plan,
                hires_ready: true,
                sub_rects: Vec::new(),
            });
        app.controller_mut().pending_page_textures.clear();
        for p in 0..=6u32 {
            app.controller_mut().pending_page_textures.push(
                crate::controller::PendingTextureUpdate {
                    doc_id,
                    page_idx: p,
                    zoom_thousandths: 1000,
                    width: 2048,
                    height: 1024,
                    rgba: std::sync::Arc::clone(&big_rgba),
                    pass: RenderPass::HiResPass2,
                    sub_rect: None,
                },
            );
        }
        app.upload_pending_textures(&ctx);
        for p in 0..=6u32 {
            assert!(
                app.page_textures.contains_key(&(doc_id, p)),
                "pinned visible page {p} must NEVER self-evict even when visible pages exceed 48 MB"
            );
        }

        app.on_exit();
        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
