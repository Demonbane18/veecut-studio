use std::time::Instant;

use eframe::egui::{
    self, Button, Color32, FontId, Stroke, TextStyle,
    class::{ClassName, HasClasses as _},
    theme::{DefaultStyle, StyleProvider},
    widget_style::{ButtonStyle, CheckboxStyle, StyleArgs, WidgetState},
};

pub const BG_APP: Color32 = Color32::from_rgb(0x0E, 0x0F, 0x11);
pub const BG_PANEL: Color32 = Color32::from_rgb(0x15, 0x17, 0x1A);
pub const BG_RAISED: Color32 = Color32::from_rgb(0x1C, 0x1F, 0x24);
pub const BG_HOVER: Color32 = Color32::from_rgb(0x24, 0x28, 0x30);
pub const BG_PRESSED: Color32 = Color32::from_rgb(0x10, 0x12, 0x15);
pub const LINE: Color32 = Color32::from_rgb(0x2A, 0x2E, 0x36);
pub const LINE_STRONG: Color32 = Color32::from_rgb(0x3A, 0x40, 0x4A);
/// The edge of a button or field at rest.
pub const FIELD_LINE: Color32 = Color32::from_rgb(0x6B, 0x72, 0x80);
/// The groove of a slider.
pub const RAIL: Color32 = Color32::from_rgb(0x4A, 0x51, 0x5D);
pub const TEXT: Color32 = Color32::from_rgb(0xE6, 0xE8, 0xEB);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(0x9B, 0xA1, 0xAA);
pub const ACCENT: Color32 = Color32::from_rgb(0x74, 0xC2, 0xFF);
pub const ACCENT_HOVER: Color32 = Color32::from_rgb(0x8F, 0xCE, 0xFF);
pub const ACCENT_PRESSED: Color32 = Color32::from_rgb(0x5A, 0xAE, 0xEE);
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

/// How long the editor's own moves take, in seconds, all with `ease`. A detail under the pointer,
/// such as an edge snapping.
pub const MICRO: f32 = 0.08;
/// Edits a person makes, jumps of the view, and egui's fades.
pub const STANDARD: f32 = 0.16;
/// Edits someone else makes, which the eye has to find first.
pub const LARGE: f32 = 0.32;

pub const PANEL_MARGIN: i8 = 12;
pub const CARD_RADIUS: u8 = 8;
/// The least height of anything to click.
const TARGET: f32 = 24.0;
const PRIMARY: ClassName = ClassName::from_static("veecut::primary");

pub fn title() -> TextStyle {
    TextStyle::Name("Title".into())
}

pub fn content_color(color: veecut_engine::project::Color) -> Color32 {
    Color32::from_rgba_unmultiplied(color.r, color.g, color.b, color.a)
}

/// The main action of a panel. A `fill` would override what hovering and pressing look like, so
/// `Widgets` fills it by class.
pub fn primary(text: impl Into<String>) -> Button<'static> {
    Button::new(egui::RichText::new(text).color(ACCENT_INK)).with_class(PRIMARY)
}

/// What egui's own style leaves out: small buttons tall enough to hit, primary buttons with
/// states, and a pressed look apart from keyboard focus.
struct Widgets;

impl StyleProvider<ButtonStyle> for Widgets {
    fn style(&mut self, args: &StyleArgs<'_>) -> ButtonStyle {
        let mut button: ButtonStyle = DefaultStyle.style(args);
        let atom = &mut button.atom_layout;
        if args.classes.has_class(&Button::CLASS_SMALL) {
            atom.min_size.y = TARGET;
        }
        // egui styles focus like a press. Focus keeps the fill and shows the ring.
        let focused =
            args.state == WidgetState::Active && !args.ctx.input(|i| i.pointer.primary_down());
        if args.classes.has_class(&PRIMARY) {
            atom.frame.fill = match args.state {
                WidgetState::Hovered => ACCENT_HOVER,
                WidgetState::Active if !focused => ACCENT_PRESSED,
                _ => ACCENT,
            };
            atom.frame.stroke.color = if focused { TEXT } else { atom.frame.fill };
        } else if focused && !args.classes.has_class(&Button::CLASS_SELECTED) {
            atom.frame.fill = args.style.visuals.widgets.hovered.weak_bg_fill;
        }
        button
    }
}

impl StyleProvider<CheckboxStyle> for Widgets {
    /// The slider groove shares `bg_fill`; an empty box stays as dark as a field.
    fn style(&mut self, args: &StyleArgs<'_>) -> CheckboxStyle {
        let mut checkbox: CheckboxStyle = DefaultStyle.style(args);
        checkbox.checkbox_frame.fill = args.style.visuals.widgets.state(args.state).weak_bg_fill;
        checkbox
    }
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

/// Something is running: a turning arc, or three dots without motion. It steps ten times a
/// second, where egui's spinner redraws the whole window at the display's rate for as long as
/// an agent or an export takes.
pub fn busy(ui: &mut egui::Ui) -> egui::Response {
    use std::f32::consts::TAU;
    const STEPS: f64 = 10.0;
    let size = egui::Vec2::splat(ui.spacing().interact_size.y);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::hover());
    response.widget_info(|| egui::WidgetInfo::new(egui::Role::ProgressIndicator));
    if !ui.is_rect_visible(rect) {
        return response;
    }
    if still(ui.ctx()) {
        for x in [-6.0, 0.0, 6.0] {
            let dot = rect.center() + egui::vec2(x, 0.0);
            ui.painter().circle_filled(dot, 1.8, TEXT_MUTED);
        }
        return response;
    }
    let time = ui.input(|i| i.time) * STEPS;
    let start = (time.floor() / STEPS).fract() as f32 * TAU;
    let points = (0..=16)
        .map(|n| {
            let angle = start + TAU * 0.7 * n as f32 / 16.0;
            rect.center() + 8.0 * egui::Vec2::angled(angle)
        })
        .collect();
    ui.painter()
        .add(egui::Shape::line(points, Stroke::new(2.0, ACCENT)));
    let next = (1.0 - time.fract()) / STEPS;
    ui.ctx().request_repaint_after_secs(next as f32);
    response
}

pub fn apply(ctx: &egui::Context) {
    ctx.options_mut(|options| options.zoom_with_keyboard = false);
    ctx.set_theme(egui::Theme::Dark);
    ctx.replace_widget_theme::<ButtonStyle>(Widgets);
    ctx.replace_widget_theme::<CheckboxStyle>(Widgets);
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
            (&mut v.widgets.active, BG_PRESSED, Stroke::new(2.0, ACCENT)),
            (&mut v.widgets.open, BG_HOVER, Stroke::new(1.5, ACCENT)),
        ] {
            widget.bg_fill = fill;
            widget.weak_bg_fill = fill;
            widget.bg_stroke = border;
            widget.fg_stroke.color = TEXT;
            widget.corner_radius = 6.into();
            widget.expansion = 0.0;
        }
        v.widgets.inactive.bg_fill = RAIL;
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Key, Modifiers, PointerButton, Rect, Shape, vec2};

    /// The fill, edge and size of a lone button after `frames` of input.
    fn button(make: fn() -> Button<'static>, frames: &[Vec<Event>]) -> (Color32, Stroke, Rect) {
        let ctx = egui::Context::default();
        apply(&ctx);
        let mut drawn = None;
        // Each state shows from the frame after the input that caused it.
        for events in std::iter::once(&vec![]).chain(frames).chain([&vec![]]) {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(200.0, 100.0))),
                    events: events.clone(),
                    ..Default::default()
                },
                |ui| {
                    ui.put(
                        Rect::from_min_size(egui::pos2(20.0, 20.0), vec2(80.0, 40.0)),
                        make(),
                    );
                },
            );
            drawn = output.shapes.iter().find_map(|shape| match &shape.shape {
                Shape::Rect(rect) => Some((rect.fill, rect.stroke, rect.rect)),
                _ => None,
            });
            output.drop_without_applying_deltas();
        }
        drawn.expect("a button")
    }

    #[test]
    fn buttons_show_hover_press_and_focus() {
        let pos = egui::pos2(60.0, 40.0);
        let hover = vec![Event::PointerMoved(pos)];
        let press = vec![Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        }];
        let tab = vec![Event::Key {
            key: Key::Tab,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }];
        let main = || primary("Export");
        let plain = || Button::new("Undo");
        assert_eq!(button(main, &[]).0, ACCENT);
        assert_eq!(button(main, std::slice::from_ref(&hover)).0, ACCENT_HOVER);
        assert_eq!(
            button(main, &[hover.clone(), press.clone()]).0,
            ACCENT_PRESSED
        );
        assert_eq!(button(plain, &[]).0, BG_RAISED);
        assert_eq!(button(plain, std::slice::from_ref(&hover)).0, BG_HOVER);
        assert_eq!(button(plain, &[hover, press]).0, BG_PRESSED);
        // Focus is a ring that stands out from the fill, not a press.
        let (fill, ring, _) = button(main, std::slice::from_ref(&tab));
        assert_eq!((fill, ring.color, ring.width), (ACCENT, TEXT, 2.0));
        let (fill, ring, _) = button(plain, &[tab]);
        assert_eq!((fill, ring.color, ring.width), (BG_HOVER, ACCENT, 2.0));
    }

    #[test]
    fn small_buttons_are_tall_enough_to_hit() {
        let ctx = egui::Context::default();
        apply(&ctx);
        let mut height = 0.0;
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            height = ui.small_button("Copy").rect.height();
        });
        output.drop_without_applying_deltas();
        assert!(height >= TARGET, "{height}");
    }

    #[test]
    fn waiting_steps_ten_times_a_second_and_rests_without_motion() {
        let ctx = egui::Context::default();
        apply(&ctx);
        let wait = |time| {
            let input = egui::RawInput {
                time: Some(time),
                ..Default::default()
            };
            let output = ctx.run_ui(input, |ui| {
                busy(ui);
            });
            let delay = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
            output.drop_without_applying_deltas();
            delay
        };
        // The first passes may ask for more while egui settles.
        for n in 0..5 {
            wait(f64::from(n));
        }
        let next = wait(5.03).as_secs_f64();
        assert!((next - 0.07).abs() < 1e-3, "{next}");
        set_motion(&ctx, true);
        wait(6.0);
        assert!(wait(7.0).as_secs() > 60);
    }

    #[test]
    fn moves_start_fast_end_softly_and_stop() {
        assert_eq!(ease(0.0, STANDARD), 0.0);
        assert!(ease(0.08, STANDARD) > 0.8);
        assert_eq!(ease(STANDARD, STANDARD), 1.0);
        assert_eq!(ease(9.0, STANDARD), 1.0);
        let ctx = egui::Context::default();
        apply(&ctx);
        assert!(!still(&ctx) && glide(&ctx, Instant::now(), 60.0) < 0.1);
        set_motion(&ctx, true);
        assert!(still(&ctx) && glide(&ctx, Instant::now(), 60.0) == 1.0);
    }
}
