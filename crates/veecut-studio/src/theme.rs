use std::time::Instant;

use eframe::egui::{self, Color32, FontId, Stroke, TextStyle};

pub const BG_APP: Color32 = Color32::from_rgb(0x0E, 0x0F, 0x11);
pub const BG_PANEL: Color32 = Color32::from_rgb(0x15, 0x17, 0x1A);
pub const BG_RAISED: Color32 = Color32::from_rgb(0x1C, 0x1F, 0x24);
pub const BG_HOVER: Color32 = Color32::from_rgb(0x24, 0x28, 0x30);
pub const LINE: Color32 = Color32::from_rgb(0x2A, 0x2E, 0x36);
pub const LINE_STRONG: Color32 = Color32::from_rgb(0x3A, 0x40, 0x4A);
/// The edge of a button or field at rest.
pub const FIELD_LINE: Color32 = Color32::from_rgb(0x6B, 0x72, 0x80);
pub const TEXT: Color32 = Color32::from_rgb(0xE6, 0xE8, 0xEB);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(0x9B, 0xA1, 0xAA);
pub const ACCENT: Color32 = Color32::from_rgb(0x74, 0xC2, 0xFF);
pub const ACCENT_INK: Color32 = Color32::from_rgb(0x06, 0x13, 0x1F);
pub const OK: Color32 = Color32::from_rgb(0x4A, 0xDE, 0x80);
pub const WARN: Color32 = Color32::from_rgb(0xF5, 0xB9, 0x4A);
pub const BAD: Color32 = Color32::from_rgb(0xF8, 0x71, 0x71);
pub const PLAYHEAD: Color32 = Color32::from_rgb(0xFF, 0x6C, 0x77);
pub const TRACK_CLIP: Color32 = Color32::from_rgb(0x2B, 0x47, 0x6E);
pub const TRACK_TEXT: Color32 = Color32::from_rgb(0x5D, 0x41, 0x7C);
pub const TRACK_CAPTION: Color32 = Color32::from_rgb(0x70, 0x53, 0x26);
pub const TRACK_AUDIO: Color32 = Color32::from_rgb(0x26, 0x5B, 0x4C);
pub const TRACK_SHAPE: Color32 = Color32::from_rgb(0x32, 0x55, 0x6C);
pub const TRACK_ADJUST: Color32 = Color32::from_rgb(0x64, 0x3E, 0x5D);
pub const TRACK_LOOK: Color32 = Color32::from_rgb(0x3B, 0x45, 0x62);
pub const IMAGE_TINT: Color32 = Color32::WHITE;
pub const IMAGE_BADGE: Color32 = Color32::from_black_alpha(170);

/// How long the editor's own moves take, in seconds, all with `ease`: edits a person makes and
/// jumps of the view.
pub const STANDARD: f32 = 0.16;

pub const PANEL_MARGIN: i8 = 12;
pub const CARD_RADIUS: u8 = 8;

pub fn title() -> TextStyle {
    TextStyle::Name("Title".into())
}

pub fn content_color(color: veecut_engine::project::Color) -> Color32 {
    Color32::from_rgba_unmultiplied(color.r, color.g, color.b, color.a)
}

pub fn primary(text: impl Into<String>) -> egui::Button<'static> {
    egui::Button::new(egui::RichText::new(text).color(ACCENT_INK)).fill(ACCENT)
}

/// With `reduced`, every move jumps to where it ends. `animation_time` is the one switch, so
/// egui's own fades and folds follow it too.
pub fn set_motion(ctx: &egui::Context, reduced: bool) {
    use egui::style::ScrollAnimation;
    ctx.style_mut_of(egui::Theme::Dark, |style| {
        (style.animation_time, style.scroll_animation) = if reduced {
            (0.0, ScrollAnimation::none())
        } else {
            (STANDARD, ScrollAnimation::default())
        };
    });
}

pub fn still(ctx: &egui::Context) -> bool {
    ctx.global_style().animation_time == 0.0
}

/// How far a move of `seconds` is after `elapsed` of them, 0 to 1: a fast start and a soft end.
pub fn ease(elapsed: f32, seconds: f32) -> f32 {
    if elapsed >= seconds {
        1.0
    } else {
        egui::emath::easing::cubic_out(elapsed / seconds)
    }
}

/// [`ease`] for a move that began at `since`. Asks for the next frame until it ends.
pub fn glide(ctx: &egui::Context, since: Instant, seconds: f32) -> f32 {
    let t = if still(ctx) {
        1.0
    } else {
        ease(since.elapsed().as_secs_f32(), seconds)
    };
    if t < 1.0 {
        ctx.request_repaint();
    }
    t
}

pub fn apply(ctx: &egui::Context) {
    ctx.options_mut(|options| options.zoom_with_keyboard = false);
    ctx.set_theme(egui::Theme::Dark);
    set_motion(ctx, false);
    ctx.style_mut_of(egui::Theme::Dark, |style| {
        for (key, font) in [
            (title(), FontId::proportional(18.0)),
            (TextStyle::Heading, FontId::proportional(14.0)),
            (TextStyle::Body, FontId::proportional(13.0)),
            (TextStyle::Button, FontId::proportional(13.0)),
            (TextStyle::Small, FontId::proportional(11.0)),
            (TextStyle::Monospace, FontId::monospace(12.0)),
        ] {
            style.text_styles.insert(key, font);
        }
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(10.0, 5.0);
        style.spacing.interact_size.y = 26.0;
        style.spacing.window_margin = egui::Margin::same(PANEL_MARGIN);
        let v = &mut style.visuals;
        v.extreme_bg_color = BG_APP;
        v.panel_fill = BG_PANEL;
        v.window_fill = BG_PANEL;
        v.text_edit_bg_color = Some(BG_RAISED);
        v.faint_bg_color = BG_RAISED;
        v.code_bg_color = BG_RAISED;
        v.hyperlink_color = ACCENT;
        v.weak_text_color = Some(TEXT_MUTED);
        v.warn_fg_color = WARN;
        v.error_fg_color = BAD;
        v.window_corner_radius = CARD_RADIUS.into();
        v.menu_corner_radius = 6.into();
        v.window_stroke = Stroke::new(1.0, LINE_STRONG);
        v.selection.bg_fill = ACCENT.gamma_multiply(0.25);
        v.selection.stroke = Stroke::new(1.5, ACCENT);
        v.disabled_alpha = 0.45;
        for (widget, fill, border) in [
            (
                &mut v.widgets.noninteractive,
                BG_PANEL,
                Stroke::new(1.0, LINE),
            ),
            // Buttons and fields keep a visible edge: about 3.4:1 against BG_RAISED, the
            // contrast WCAG asks of control boundaries (LINE_STRONG was about 1.5:1).
            (
                &mut v.widgets.inactive,
                BG_RAISED,
                Stroke::new(1.0, FIELD_LINE),
            ),
            (
                &mut v.widgets.hovered,
                BG_HOVER,
                Stroke::new(1.0, TEXT_MUTED),
            ),
            (&mut v.widgets.active, BG_HOVER, Stroke::new(1.5, ACCENT)),
            (&mut v.widgets.open, BG_HOVER, Stroke::new(1.5, ACCENT)),
        ] {
            widget.bg_fill = fill;
            widget.weak_bg_fill = fill;
            widget.bg_stroke = border;
            widget.fg_stroke.color = TEXT;
            widget.corner_radius = 6.into();
            widget.expansion = 0.0;
        }
    });
}
