//! Design tokens, dark HIG visuals, muted academic annotation palette, and CJK system font fallback.

use std::sync::Arc;

use cosmic_text::fontdb;
use gloss_core::AnnotationColor;

use crate::text_shaper::TextShaper;

// ---------------------------------------------------------------------------
// 4pt / 8pt Spacing Grid
// ---------------------------------------------------------------------------

pub const SPACE_XS: f32 = 4.0;
pub const SPACE_SM: f32 = 8.0;
pub const SPACE_MD: f32 = 12.0;
pub const SPACE_LG: f32 = 16.0;
pub const SPACE_XL: f32 = 24.0;
pub const SPACE_2XL: f32 = 32.0;

pub const TOP_BAR_HEIGHT: f32 = 32.0;
pub const INSPECTOR_WIDTH: f32 = 340.0;
pub const POPOVER_OFFSET_Y: f32 = 12.0;
pub const COMMAND_PALETTE_WIDTH: f32 = 480.0;
pub const COMMAND_PALETTE_TOP_OFFSET: f32 = 64.0;
pub const BUTTON_PADDING: egui::Vec2 = egui::vec2(10.0, 5.0);

// ---------------------------------------------------------------------------
// Corner Radii
// ---------------------------------------------------------------------------

pub const RADIUS_SM: u8 = 4;
pub const RADIUS_MD: u8 = 8;
pub const RADIUS_LG: u8 = 12;

#[must_use]
pub const fn corner_sm() -> egui::CornerRadius {
    egui::CornerRadius::same(RADIUS_SM)
}

#[must_use]
pub const fn corner_md() -> egui::CornerRadius {
    egui::CornerRadius::same(RADIUS_MD)
}

#[must_use]
pub const fn corner_lg() -> egui::CornerRadius {
    egui::CornerRadius::same(RADIUS_LG)
}

#[must_use]
pub const fn radius_sm_f32() -> f32 {
    RADIUS_SM as f32
}

#[must_use]
pub const fn radius_md_f32() -> f32 {
    RADIUS_MD as f32
}

#[must_use]
pub const fn radius_lg_f32() -> f32 {
    RADIUS_LG as f32
}

// ---------------------------------------------------------------------------
// Neutral Surfaces & Single Semantic Accent
// ---------------------------------------------------------------------------

pub const SURFACE_CANVAS: egui::Color32 = egui::Color32::from_rgb(22, 23, 26);
pub const SURFACE_PRIMARY: egui::Color32 = egui::Color32::from_rgb(29, 31, 35);
pub const SURFACE_SECONDARY: egui::Color32 = egui::Color32::from_rgb(33, 36, 41);
pub const SURFACE_ELEVATED: egui::Color32 = egui::Color32::from_rgb(37, 40, 46);
pub const SURFACE_HOVER: egui::Color32 = egui::Color32::from_rgb(46, 50, 58);

pub const BORDER_SUBTLE: egui::Color32 =
    egui::Color32::from_rgba_unmultiplied_const(255, 255, 255, 18);
pub const BORDER_STRONG: egui::Color32 =
    egui::Color32::from_rgba_unmultiplied_const(255, 255, 255, 36);

pub const TEXT_PRIMARY: egui::Color32 = egui::Color32::from_rgb(236, 238, 242);
pub const TEXT_SECONDARY: egui::Color32 = egui::Color32::from_rgb(156, 163, 175);
pub const TEXT_TERTIARY: egui::Color32 = egui::Color32::from_rgb(107, 114, 128);

pub const ACCENT: egui::Color32 = egui::Color32::from_rgb(10, 132, 255);
pub const ACCENT_SOFT: egui::Color32 =
    egui::Color32::from_rgba_unmultiplied_const(10, 132, 255, 42);

pub const STATUS_WARNING: egui::Color32 = egui::Color32::from_rgb(217, 155, 38);
pub const STATUS_SUCCESS: egui::Color32 = egui::Color32::from_rgb(94, 184, 122);
pub const STATUS_DANGER: egui::Color32 = egui::Color32::from_rgb(229, 83, 83);
pub const STATUS_DANGER_SOFT: egui::Color32 =
    egui::Color32::from_rgba_unmultiplied_const(229, 83, 83, 36);
pub const PAPER_BG: egui::Color32 = egui::Color32::WHITE;
pub const PAPER_BORDER: egui::Color32 = egui::Color32::from_gray(205);
pub const PAPER_TEXT_MUTED: egui::Color32 = egui::Color32::from_gray(115);

pub const GRID_HAIRLINE: egui::Color32 =
    egui::Color32::from_rgba_unmultiplied_const(255, 255, 255, 10);
pub const EDGE_STROKE: egui::Color32 = egui::Color32::from_rgb(112, 128, 154);
pub const REGION_FILL: egui::Color32 =
    egui::Color32::from_rgba_unmultiplied_const(10, 132, 255, 28);
pub const TRANSPARENT: egui::Color32 = egui::Color32::TRANSPARENT;
pub const TINT_WHITE: egui::Color32 = egui::Color32::WHITE;
pub const FILTER_DIM_ALPHA: f32 = 0.20;
pub const FILTER_MATCH_STROKE_WIDTH: f32 = 2.0;

#[must_use]
pub fn with_alpha(color: egui::Color32, factor: f32) -> egui::Color32 {
    color.gamma_multiply(factor)
}

pub const SHADOW_OVERLAY: egui::Shadow = egui::Shadow {
    offset: [0, 6],
    blur: 16,
    spread: 0,
    color: egui::Color32::from_rgba_unmultiplied_const(0, 0, 0, 96),
};

// ---------------------------------------------------------------------------
// Typography Scale
// ---------------------------------------------------------------------------

pub const FONT_CAPTION: f32 = 11.0;
pub const FONT_BODY: f32 = 13.0;
pub const FONT_SUBHEAD: f32 = 14.0;
pub const FONT_TITLE: f32 = 16.0;

// ---------------------------------------------------------------------------
// Muted Academic Annotation Palette
// ---------------------------------------------------------------------------

#[must_use]
pub const fn annotation_rgb(color: AnnotationColor) -> (u8, u8, u8) {
    match color {
        AnnotationColor::Yellow => (230, 194, 76),
        AnnotationColor::Green => (94, 184, 122),
        AnnotationColor::Blue => (90, 162, 230),
        AnnotationColor::Pink => (217, 122, 158),
        AnnotationColor::Purple => (164, 132, 217),
    }
}

#[must_use]
pub const fn annotation_fill_color(color: AnnotationColor) -> egui::Color32 {
    let (r, g, b) = annotation_rgb(color);
    egui::Color32::from_rgba_unmultiplied_const(r, g, b, 68)
}

#[must_use]
pub const fn annotation_stroke_color(color: AnnotationColor) -> egui::Color32 {
    let (r, g, b) = annotation_rgb(color);
    egui::Color32::from_rgb(r, g, b)
}

#[must_use]
pub const fn annotation_color_name_zh(color: AnnotationColor) -> &'static str {
    match color {
        AnnotationColor::Yellow => "琥珀黄",
        AnnotationColor::Green => "苔藓绿",
        AnnotationColor::Blue => "晴空蓝",
        AnnotationColor::Pink => "柔玫粉",
        AnnotationColor::Purple => "淡紫",
    }
}

// ---------------------------------------------------------------------------
// Shared Surface Frames
// ---------------------------------------------------------------------------

pub fn floating_pill_frame() -> egui::Frame {
    egui::Frame::NONE
        .fill(SURFACE_ELEVATED)
        .corner_radius(corner_lg())
        .stroke(egui::Stroke::new(1.0, BORDER_STRONG))
        .inner_margin(egui::Margin::symmetric(SPACE_MD as i8, SPACE_SM as i8))
        .shadow(SHADOW_OVERLAY)
}

pub fn compact_pill_frame() -> egui::Frame {
    egui::Frame::NONE
        .fill(SURFACE_ELEVATED)
        .corner_radius(corner_lg())
        .stroke(egui::Stroke::new(1.0, BORDER_STRONG))
        .inner_margin(egui::Margin::symmetric(SPACE_SM as i8, SPACE_XS as i8))
        .shadow(SHADOW_OVERLAY)
}

pub fn card_group_frame() -> egui::Frame {
    egui::Frame::NONE
        .fill(SURFACE_ELEVATED)
        .corner_radius(corner_md())
        .stroke(egui::Stroke::new(1.0, BORDER_SUBTLE))
        .inner_margin(egui::Margin::same(SPACE_MD as i8))
}

// ---------------------------------------------------------------------------
// Theme & Font Application
// ---------------------------------------------------------------------------

/// Applies the Apple HIG-inspired neutral dark theme and 4pt/8pt spacing grid to `ctx`.
pub fn apply_theme(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = egui::vec2(SPACE_SM, SPACE_SM);
        style.spacing.button_padding = BUTTON_PADDING;
        style.spacing.window_margin = egui::Margin::same(SPACE_MD as i8);
        style.spacing.menu_margin = egui::Margin::same(SPACE_SM as i8);
        style.spacing.indent = SPACE_LG;

        style.text_styles.insert(
            egui::TextStyle::Small,
            egui::FontId::new(FONT_CAPTION, egui::FontFamily::Proportional),
        );
        style.text_styles.insert(
            egui::TextStyle::Body,
            egui::FontId::new(FONT_BODY, egui::FontFamily::Proportional),
        );
        style.text_styles.insert(
            egui::TextStyle::Button,
            egui::FontId::new(FONT_BODY, egui::FontFamily::Proportional),
        );
        style.text_styles.insert(
            egui::TextStyle::Heading,
            egui::FontId::new(FONT_TITLE, egui::FontFamily::Proportional),
        );
        style.text_styles.insert(
            egui::TextStyle::Monospace,
            egui::FontId::new(FONT_BODY, egui::FontFamily::Monospace),
        );

        let mut v = egui::Visuals::dark();
        v.panel_fill = SURFACE_PRIMARY;
        v.window_fill = SURFACE_ELEVATED;
        v.faint_bg_color = SURFACE_ELEVATED;
        v.extreme_bg_color = SURFACE_CANVAS;
        v.text_edit_bg_color = Some(SURFACE_CANVAS);
        v.window_corner_radius = corner_lg();
        v.menu_corner_radius = corner_md();
        v.window_stroke = egui::Stroke::new(1.0, BORDER_STRONG);
        v.window_shadow = SHADOW_OVERLAY;
        v.popup_shadow = SHADOW_OVERLAY;
        v.warn_fg_color = STATUS_WARNING;
        v.hyperlink_color = ACCENT;
        v.override_text_color = Some(TEXT_PRIMARY);
        v.weak_text_color = Some(TEXT_SECONDARY);
        v.selection = egui::style::Selection {
            bg_fill: ACCENT_SOFT,
            stroke: egui::Stroke::new(1.0, ACCENT),
        };

        v.widgets.noninteractive.bg_fill = SURFACE_PRIMARY;
        v.widgets.noninteractive.weak_bg_fill = SURFACE_PRIMARY;
        v.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0, BORDER_SUBTLE);
        v.widgets.noninteractive.fg_stroke = egui::Stroke::new(1.0, TEXT_SECONDARY);
        v.widgets.noninteractive.corner_radius = corner_md();

        v.widgets.inactive.bg_fill = SURFACE_ELEVATED;
        v.widgets.inactive.weak_bg_fill = SURFACE_ELEVATED;
        v.widgets.inactive.bg_stroke = egui::Stroke::new(1.0, BORDER_SUBTLE);
        v.widgets.inactive.fg_stroke = egui::Stroke::new(1.0, TEXT_PRIMARY);
        v.widgets.inactive.corner_radius = corner_md();

        v.widgets.hovered.bg_fill = SURFACE_HOVER;
        v.widgets.hovered.weak_bg_fill = SURFACE_HOVER;
        v.widgets.hovered.bg_stroke = egui::Stroke::new(1.0, BORDER_STRONG);
        v.widgets.hovered.fg_stroke = egui::Stroke::new(1.5, TEXT_PRIMARY);
        v.widgets.hovered.corner_radius = corner_md();

        v.widgets.active.bg_fill = ACCENT_SOFT;
        v.widgets.active.weak_bg_fill = ACCENT_SOFT;
        v.widgets.active.bg_stroke = egui::Stroke::new(1.0, ACCENT);
        v.widgets.active.fg_stroke = egui::Stroke::new(1.5, TEXT_PRIMARY);
        v.widgets.active.corner_radius = corner_md();

        v.widgets.open.bg_fill = SURFACE_HOVER;
        v.widgets.open.weak_bg_fill = SURFACE_HOVER;
        v.widgets.open.bg_stroke = egui::Stroke::new(1.0, ACCENT);
        v.widgets.open.fg_stroke = egui::Stroke::new(1.0, TEXT_PRIMARY);
        v.widgets.open.corner_radius = corner_md();

        style.visuals = v;
    });
}

const CJK_FONT_PRIORITY: &[&str] = &[
    "Microsoft YaHei UI",
    "Microsoft YaHei",
    "PingFang SC",
    "Hiragino Sans GB",
    "Noto Sans CJK SC",
    "Noto Sans SC",
    "Source Han Sans SC",
    "WenQuanYi Micro Hei",
    "SimHei",
];

/// Registers the highest-priority installed Simplified Chinese system font into `egui`'s
/// `Proportional` and `Monospace` fallback chains using `cosmic-text`'s `fontdb`.
///
/// Gracefully returns `None` if no matching system CJK font is available (e.g., stripped CI containers).
pub fn install_cjk_fallback_fonts(ctx: &egui::Context, shaper: &mut TextShaper) -> Option<String> {
    let db = shaper.font_system_mut().db_mut();

    for &target_family in CJK_FONT_PRIORITY {
        let mut fallback_face_id: Option<fontdb::ID> = None;
        let mut regular_face_id: Option<fontdb::ID> = None;

        for face in db.faces() {
            if face
                .families
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case(target_family))
            {
                if fallback_face_id.is_none() {
                    fallback_face_id = Some(face.id);
                }
                if face.style == fontdb::Style::Normal && face.weight == fontdb::Weight::NORMAL {
                    regular_face_id = Some(face.id);
                    break;
                }
            }
        }

        let Some(face_id) = regular_face_id.or(fallback_face_id) else {
            continue;
        };

        let Some((bytes, index)) = db.with_face_data(face_id, |bytes, idx| (bytes.to_vec(), idx))
        else {
            continue;
        };

        if bytes.is_empty() {
            continue;
        }

        let mut font_data = egui::FontData::from_owned(bytes);
        font_data.index = index;

        let mut defs = egui::FontDefinitions::default();
        defs.font_data
            .insert("gloss_cjk".to_owned(), Arc::new(font_data));
        defs.families
            .entry(egui::FontFamily::Proportional)
            .or_default()
            .push("gloss_cjk".to_owned());
        defs.families
            .entry(egui::FontFamily::Monospace)
            .or_default()
            .push("gloss_cjk".to_owned());

        ctx.set_fonts(defs);
        return Some(target_family.to_owned());
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spacing_and_radius_tokens_adhere_to_grid() {
        for space in [SPACE_XS, SPACE_SM, SPACE_MD, SPACE_LG, SPACE_XL, SPACE_2XL] {
            assert_eq!(space % 4.0, 0.0);
        }
        assert_eq!(RADIUS_SM, 4);
        assert_eq!(RADIUS_MD, 8);
        assert_eq!(RADIUS_LG, 12);
        assert_eq!(annotation_color_name_zh(AnnotationColor::Yellow), "琥珀黄");
        assert_eq!(annotation_color_name_zh(AnnotationColor::Purple), "淡紫");
        assert_eq!(annotation_fill_color(AnnotationColor::Blue).a(), 68);
    }

    #[test]
    fn apply_theme_and_install_cjk_fallback_fonts_do_not_panic() {
        let ctx = egui::Context::default();
        apply_theme(&ctx);
        let style = ctx.style_of(egui::Theme::Dark);
        assert_eq!(style.visuals.panel_fill, SURFACE_PRIMARY);
        assert_eq!(style.visuals.hyperlink_color, ACCENT);
        assert_eq!(style.spacing.item_spacing, egui::vec2(SPACE_SM, SPACE_SM));

        let mut shaper = TextShaper::new();
        let matched = install_cjk_fallback_fonts(&ctx, &mut shaper);
        if let Some(family) = matched {
            assert!(!family.is_empty());
        }
    }
}
