//! `eframe` + `wgpu` desktop application shell wrapping [`AppController`] and `gloss-ui`.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use gloss_core::DocumentId;
use gloss_ui::{
    describe_wgpu_adapter, render_workspace_ui, PageTextureView, RegionPreview, TextShaper,
    UiIntent, UiLocalState,
};

use crate::controller::{AppController, AppError};

enum DialogOutcome {
    OpenPdf(Option<PathBuf>),
    RelocateDir(DocumentId, Option<PathBuf>),
}

/// Desktop application shell integrating [`AppController`], `gloss-ui`, GPU texture uploads,
/// and non-blocking native file dialogs.
pub struct GlossDesktopApp {
    controller: AppController,
    local: UiLocalState,
    shaper: TextShaper,
    active_page_tex: Option<(DocumentId, u32, u32, egui::TextureHandle)>,
    cached_region_tex: Option<(String, egui::TextureHandle)>,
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
        let mut controller = AppController::open(data_dir)?;
        let adapter_summary = describe_wgpu_adapter(cc.wgpu_render_state.as_ref());
        if controller.status_message.is_none() {
            controller.status_message = Some(format!("Renderer: {adapter_summary}"));
        }

        let (dialog_tx, dialog_rx) = mpsc::channel();

        Ok(Self {
            controller,
            local: UiLocalState::new(),
            shaper: TextShaper::new(),
            active_page_tex: None,
            cached_region_tex: None,
            dialog_tx,
            dialog_rx,
            dialog_in_flight: false,
        })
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

    fn poll_dialog_results(&mut self) {
        while let Ok(outcome) = self.dialog_rx.try_recv() {
            self.dialog_in_flight = false;
            match outcome {
                DialogOutcome::OpenPdf(Some(path)) => {
                    self.controller.open_pdf_path(path);
                }
                DialogOutcome::OpenPdf(None) => {
                    self.controller.status_message = Some("Open PDF cancelled".to_owned());
                }
                DialogOutcome::RelocateDir(doc_id, Some(dir)) => {
                    self.controller.relocate_doc_from_dir(doc_id, dir);
                }
                DialogOutcome::RelocateDir(_, None) => {
                    self.controller.status_message =
                        Some("Relocate folder selection cancelled".to_owned());
                }
            }
        }
    }

    fn spawn_open_pdf_dialog(&mut self, ctx: &egui::Context) {
        if self.dialog_in_flight {
            self.controller.status_message = Some("A file dialog is already open".to_owned());
            return;
        }
        self.dialog_in_flight = true;
        let tx = self.dialog_tx.clone();
        let repaint_ctx = ctx.clone();

        if let Err(err) = thread::Builder::new()
            .name("gloss-open-pdf-dialog".to_owned())
            .spawn(move || {
                let picked = rfd::FileDialog::new()
                    .set_title("Open PDF Document")
                    .add_filter("PDF", &["pdf"])
                    .pick_file();
                let _ = tx.send(DialogOutcome::OpenPdf(picked));
                repaint_ctx.request_repaint();
            })
        {
            self.dialog_in_flight = false;
            self.controller.status_message = Some(format!("Failed to launch file dialog: {err}"));
        }
    }

    fn spawn_relocate_dir_dialog(&mut self, ctx: &egui::Context, doc_id: DocumentId) {
        if self.dialog_in_flight {
            self.controller.status_message = Some("A file dialog is already open".to_owned());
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
            .map(Path::to_path_buf);

        let tx = self.dialog_tx.clone();
        let repaint_ctx = ctx.clone();

        if let Err(err) = thread::Builder::new()
            .name("gloss-relocate-dialog".to_owned())
            .spawn(move || {
                let mut dialog =
                    rfd::FileDialog::new().set_title("Select Folder Containing Relocated PDF");
                if let Some(dir) = initial_dir {
                    dialog = dialog.set_directory(dir);
                }
                let picked = dialog.pick_folder();
                let _ = tx.send(DialogOutcome::RelocateDir(doc_id, picked));
                repaint_ctx.request_repaint();
            })
        {
            self.dialog_in_flight = false;
            self.controller.status_message = Some(format!("Failed to launch folder dialog: {err}"));
        }
    }

    fn upload_pending_textures(&mut self, ctx: &egui::Context) {
        if let Some(pending) = self.controller.pending_page_texture.take() {
            if self.controller.active_doc_id == Some(pending.doc_id)
                && self.controller.active_page_idx == pending.page_idx
                && self.controller.zoom_thousandths() == pending.zoom_thousandths
            {
                let image = egui::ColorImage::from_rgba_unmultiplied(
                    [pending.width as usize, pending.height as usize],
                    &pending.rgba,
                );
                let tex_name = format!(
                    "gloss_page_{}_{}_{}",
                    pending.doc_id, pending.page_idx, pending.zoom_thousandths
                );
                let handle = ctx.load_texture(tex_name, image, egui::TextureOptions::LINEAR);
                self.active_page_tex = Some((
                    pending.doc_id,
                    pending.page_idx,
                    pending.zoom_thousandths,
                    handle,
                ));
            }
        }

        for pending in self.controller.pending_region_textures.drain(..) {
            let image = egui::ColorImage::from_rgba_unmultiplied(
                [pending.width as usize, pending.height as usize],
                &pending.rgba,
            );
            let tex_name = format!("gloss_region_{}", pending.blob_hash);
            let handle = ctx.load_texture(tex_name, image, egui::TextureOptions::LINEAR);
            self.cached_region_tex = Some((pending.blob_hash, handle));
        }
    }

    fn handle_keyboard_shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        let (undo_pressed, redo_pressed) = ctx.input(|i| {
            let undo = i.modifiers.command && !i.modifiers.shift && i.key_pressed(egui::Key::Z);
            let redo = i.modifiers.command
                && ((i.modifiers.shift && i.key_pressed(egui::Key::Z))
                    || (!i.modifiers.shift && i.key_pressed(egui::Key::Y)));
            (undo, redo)
        });
        if undo_pressed && self.controller.state.can_undo() {
            self.controller.handle_intent(UiIntent::Undo);
        } else if redo_pressed && self.controller.state.can_redo() {
            self.controller.handle_intent(UiIntent::Redo);
        }
    }
}

impl eframe::App for GlossDesktopApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        self.poll_dialog_results();
        let _bg_changed = self.controller.poll_background_events();
        self.controller.request_region_preview_if_needed();
        self.upload_pending_textures(&ctx);
        self.handle_keyboard_shortcuts(&ctx);

        let active_zoom_t = self.controller.zoom_thousandths();
        let page_tex_view =
            self.active_page_tex
                .as_ref()
                .and_then(|(doc_id, page_idx, zoom_t, handle)| {
                    if self.controller.active_doc_id == Some(*doc_id)
                        && self.controller.active_page_idx == *page_idx
                        && *zoom_t == active_zoom_t
                    {
                        let size = handle.resolution();
                        Some(PageTextureView::new(
                            handle.id(),
                            [size[0] as u32, size[1] as u32],
                        ))
                    } else {
                        None
                    }
                });

        let region_tex_view = self.cached_region_tex.as_ref().map(|(hash, handle)| {
            let size = handle.resolution();
            RegionPreview {
                blob_hash: hash.as_str(),
                texture_id: handle.id(),
                size_px: [size[0] as u32, size[1] as u32],
            }
        });

        let intents = {
            let vm = self.controller.view_model(page_tex_view, region_tex_view);
            render_workspace_ui(ui, &vm, &mut self.local, &mut self.shaper)
        };

        for intent in intents {
            match intent {
                UiIntent::RequestOpenDocumentDialog => self.spawn_open_pdf_dialog(&ctx),
                UiIntent::RequestRelocateDocumentDialog { doc_id } => {
                    self.spawn_relocate_dir_dialog(&ctx, doc_id);
                }
                other => self.controller.handle_intent(other),
            }
        }

        if self.controller.has_pending_background_work() {
            ctx.request_repaint_after(Duration::from_millis(16));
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
        ctx.set_fonts(egui::FontDefinitions::empty());
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = GlossDesktopApp::new(&cc, &temp_dir).unwrap();
        let mut frame = eframe::Frame::_new_kittest();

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
                rgba: vec![128u8; 2 * 2 * 4],
            });

        let out = ctx.run_ui(egui::RawInput::default(), |ui| {
            app.ui(ui, &mut frame);
        });
        out.drop_without_applying_deltas();
        assert!(app.controller().pending_page_texture.is_none());
        assert!(app.controller().pending_region_textures.is_empty());
        app.on_exit();

        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
