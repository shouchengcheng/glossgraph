//! Non-blocking auto-dismissing bottom toast capsule with one-click Chinese Undo support.

use std::time::Duration;

use crate::theme;
use crate::view_model::{clamp_to_viewport, UiIntent, VIEWPORT_CLAMP_MARGIN};

/// Default auto-dismiss duration for floating toast notifications in seconds.
pub const DEFAULT_TOAST_DURATION_SECS: f64 = 3.5;

/// Semantic category for toast styling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Success,
    Warning,
}

/// Active toast notification payload.
#[derive(Debug, Clone, PartialEq)]
pub struct ToastMessage {
    pub text: String,
    pub kind: ToastKind,
    pub created_at_secs: f64,
    pub duration_secs: f64,
    pub undoable: bool,
}

/// Transient toast queue/slot managed inside [`crate::UiLocalState`].
#[derive(Debug, Clone, Default)]
pub struct ToastState {
    current: Option<ToastMessage>,
}

impl ToastState {
    /// Creates an empty [`ToastState`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Displays a toast using [`DEFAULT_TOAST_DURATION_SECS`].
    pub fn show(
        &mut self,
        text: impl Into<String>,
        kind: ToastKind,
        now_secs: f64,
        undoable: bool,
    ) {
        self.show_with_duration(text, kind, now_secs, DEFAULT_TOAST_DURATION_SECS, undoable);
    }

    /// Displays a toast with an explicit auto-dismiss duration.
    pub fn show_with_duration(
        &mut self,
        text: impl Into<String>,
        kind: ToastKind,
        now_secs: f64,
        duration_secs: f64,
        undoable: bool,
    ) {
        let safe_now = if now_secs.is_finite() { now_secs } else { 0.0 };
        let safe_dur = if duration_secs.is_finite() && duration_secs > 0.1 {
            duration_secs
        } else {
            DEFAULT_TOAST_DURATION_SECS
        };
        self.current = Some(ToastMessage {
            text: text.into(),
            kind,
            created_at_secs: safe_now,
            duration_secs: safe_dur,
            undoable,
        });
    }

    /// Immediately clears the active toast, if any.
    pub fn dismiss(&mut self) {
        self.current = None;
    }

    /// Returns the currently visible toast message, if not yet dismissed/expired.
    #[must_use]
    pub fn current(&self) -> Option<&ToastMessage> {
        self.current.as_ref()
    }

    /// Expires the active toast if `now_secs` has reached its deadline.
    pub fn prune_expired(&mut self, now_secs: f64) {
        if let Some(msg) = &self.current {
            let elapsed = now_secs - msg.created_at_secs;
            if elapsed >= msg.duration_secs {
                self.current = None;
            }
        }
    }
}

/// Renders the bottom-center toast capsule when an active message is present.
pub fn render_toast_overlay(
    ctx: &egui::Context,
    toast_state: &mut ToastState,
    can_undo: bool,
    intents: &mut Vec<UiIntent>,
) {
    let _ = render_toast_overlay_inner(ctx, toast_state, can_undo, intents);
}

fn render_toast_overlay_inner(
    ctx: &egui::Context,
    toast_state: &mut ToastState,
    can_undo: bool,
    intents: &mut Vec<UiIntent>,
) -> Option<egui::Rect> {
    let now_secs = ctx.input(|i| i.time);
    toast_state.prune_expired(now_secs);

    let toast = toast_state.current().cloned()?;

    let remaining = (toast.duration_secs - (now_secs - toast.created_at_secs)).max(0.05);
    ctx.request_repaint_after(Duration::from_secs_f64(remaining.min(0.25)));

    let dot_color = match toast.kind {
        ToastKind::Info => theme::ACCENT,
        ToastKind::Success => theme::STATUS_SUCCESS,
        ToastKind::Warning => theme::STATUS_WARNING,
    };

    let mut undo_btn_rect = None;

    let area_id = egui::Id::unique("gloss_toast_overlay");
    let viewport = ctx.content_rect();
    let est_size = ctx
        .memory(|m| m.area_rect(area_id))
        .map_or(egui::vec2(260.0, 40.0), |r| r.size());
    let desired = egui::Rect::from_min_size(
        egui::pos2(
            viewport.center().x - est_size.x * 0.5,
            viewport.max.y - theme::SPACE_LG - est_size.y,
        ),
        est_size,
    );
    let clamped = clamp_to_viewport(desired, viewport, VIEWPORT_CLAMP_MARGIN);
    let safe_viewport = clamp_to_viewport(viewport, viewport, VIEWPORT_CLAMP_MARGIN);

    egui::Area::new(area_id)
        .order(egui::Order::Foreground)
        .fixed_pos(clamped.min)
        .constrain_to(safe_viewport)
        .show(ctx, |ui| {
            theme::floating_pill_frame().show(ui, |ui| {
                ui.horizontal(|ui| {
                    let (dot_rect, _) = ui.allocate_exact_size(
                        egui::vec2(theme::SPACE_SM, theme::SPACE_SM),
                        egui::Sense::hover(),
                    );
                    ui.painter()
                        .circle_filled(dot_rect.center(), theme::SPACE_XS, dot_color);

                    ui.label(
                        egui::RichText::new(&toast.text)
                            .color(theme::TEXT_PRIMARY)
                            .size(theme::FONT_BODY),
                    );

                    if toast.undoable && can_undo {
                        let resp = ui.button(egui::RichText::new("撤销").color(theme::ACCENT));
                        undo_btn_rect = Some(resp.rect);
                        if resp.clicked() {
                            intents.push(UiIntent::Undo);
                            toast_state.dismiss();
                        }
                    }

                    if ui.small_button("×").on_hover_text("关闭提示").clicked() {
                        toast_state.dismiss();
                    }
                });
            });
        });

    undo_btn_rect
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toast_expires_after_default_duration_and_can_be_dismissed() {
        let mut state = ToastState::new();
        state.show("已移除脑图节点", ToastKind::Success, 10.0, true);
        assert!(state.current().is_some());

        state.prune_expired(13.0);
        assert!(state.current().is_some());

        state.prune_expired(10.0 + DEFAULT_TOAST_DURATION_SECS);
        assert!(state.current().is_none());

        state.show("已创建高亮摘录", ToastKind::Info, 20.0, true);
        state.dismiss();
        assert!(state.current().is_none());
    }

    #[test]
    fn toast_undo_button_emits_undo_intent_in_headless_pass() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::empty());

        let mut toast = ToastState::new();
        toast.show(
            "已移除脑图节点（已保留卡片）",
            ToastKind::Success,
            0.0,
            true,
        );

        let screen_rect = Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(800.0, 600.0),
        ));

        let mut intents = Vec::new();
        let mut undo_rect = None;
        for frame_i in 0..2 {
            let out = ctx.run_pass(
                egui::RawInput {
                    screen_rect,
                    time: Some(0.1 + f64::from(frame_i) * 0.05),
                    ..Default::default()
                },
                |ctx| {
                    undo_rect = render_toast_overlay_inner(ctx, &mut toast, true, &mut intents);
                },
            );
            out.drop_without_applying_deltas();
        }

        let undo_click_pos = undo_rect.expect("undo button rect should exist").center();
        for (idx, pressed) in [true, false].into_iter().enumerate() {
            let out = ctx.run_pass(
                egui::RawInput {
                    screen_rect,
                    time: Some(0.3 + idx as f64 * 0.05),
                    events: vec![
                        egui::Event::PointerMoved(undo_click_pos),
                        egui::Event::PointerButton {
                            pos: undo_click_pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                    ..Default::default()
                },
                |ctx| render_toast_overlay(ctx, &mut toast, true, &mut intents),
            );
            out.drop_without_applying_deltas();
        }
        assert_eq!(intents, vec![UiIntent::Undo]);
        assert!(toast.current().is_none());
    }
}
