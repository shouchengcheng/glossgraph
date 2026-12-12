//! `eframe` + `wgpu` desktop application shell wrapping [`AppController`] and `gloss-ui`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use gloss_core::{AnchorPayload, CardId, DocumentId};
use gloss_ui::{
    apply_theme, install_cjk_fallback_fonts, render_workspace_ui, CardRegionTexture,
    PageTextureView, RegionPreview, TextShaper, UiIntent, UiLocalState,
};

use crate::app_config::{save_app_config, AppConfig};
use crate::controller::{AppController, AppError};

enum DialogOutcome {
    OpenVaultFolder(Option<PathBuf>),
    ImportDocuments(Option<Vec<PathBuf>>),
    RelocateDir(DocumentId, Option<PathBuf>),
}

/// Desktop application shell integrating [`AppController`], `gloss-ui`, GPU texture uploads,
/// and non-blocking native file dialogs.
pub struct GlossDesktopApp {
    controller: AppController,
    config_dir: Option<PathBuf>,
    local: UiLocalState,
    shaper: TextShaper,
    page_textures: HashMap<(DocumentId, u32), (u32, egui::TextureHandle)>,
    blob_tex_cache: HashMap<String, egui::TextureHandle>,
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

        let (dialog_tx, dialog_rx) = mpsc::channel();

        Self {
            controller,
            config_dir,
            local: UiLocalState::new(),
            shaper,
            page_textures: HashMap::new(),
            blob_tex_cache: HashMap::new(),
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

                let name = next_controller
                    .vault_dir_name()
                    .unwrap_or("工作文件夹")
                    .to_owned();
                next_controller.set_status(format!("已切换工作文件夹「{name}」"), false);

                self.controller = next_controller;
                self.page_textures.clear();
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
                self.page_textures.insert(
                    (pending.doc_id, pending.page_idx),
                    (pending.zoom_thousandths, handle),
                );
            }
        }

        // Keep GPU page texture cache strictly bounded around the active visible window.
        if let Some(active_doc_id) = self.controller.active_doc_id {
            let active_page = self.controller.active_page_idx;
            let (mut keep_min, mut keep_max) =
                (active_page.saturating_sub(2), active_page.saturating_add(2));
            if let Some((win_min, win_max)) = self.controller.desired_render_page_bounds() {
                keep_min = keep_min.min(win_min.saturating_sub(1));
                keep_max = keep_max.max(win_max.saturating_add(1));
            }
            self.page_textures.retain(|&(doc_id, page_idx), _| {
                doc_id == active_doc_id && page_idx >= keep_min && page_idx <= keep_max
            });
        } else {
            self.page_textures.clear();
        }

        for pending in self.controller.take_pending_region_textures() {
            let tex_name = format!("gloss_region_{}", pending.blob_hash);
            let width = pending.width;
            let height = pending.height;
            let rgba = pending.rgba;
            self.blob_tex_cache
                .entry(pending.blob_hash)
                .or_insert_with(|| {
                    let t_tex = std::time::Instant::now();
                    let image = egui::ColorImage::from_rgba_unmultiplied(
                        [width as usize, height as usize],
                        &rgba,
                    );
                    let handle = ctx.load_texture(tex_name, image, egui::TextureOptions::LINEAR);
                    tracing::debug!(
                        target: "gloss_app::perf",
                        tex_upload_us = t_tex.elapsed().as_micros(),
                        width,
                        height,
                        "uploaded raw RGBA region texture directly to GPU"
                    );
                    handle
                });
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
                        if let Some(handle) = self.blob_tex_cache.get(hash) {
                            self.card_region_tex_cache
                                .insert(card_id, (hash.to_owned(), handle.clone()));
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
            }
        }
    }
}

impl eframe::App for GlossDesktopApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        self.poll_dialog_results();
        let _bg_changed = self.controller.poll_background_events();
        self.controller.request_all_card_region_previews();
        self.upload_pending_textures(&ctx);

        let active_page_textures: HashMap<u32, PageTextureView> = self
            .controller
            .active_doc_id
            .map(|active_doc_id| {
                self.page_textures
                    .iter()
                    .filter_map(|(&(doc_id, page_idx), (_, handle))| {
                        if doc_id == active_doc_id {
                            let size = handle.resolution();
                            Some((
                                page_idx,
                                PageTextureView::new(handle.id(), [size[0] as u32, size[1] as u32]),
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
}
