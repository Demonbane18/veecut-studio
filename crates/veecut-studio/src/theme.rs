//! The colours, type and motion of the editor, and how egui's own widgets look in them.
//! `kit.rs` builds the editor's parts from these.

use std::time::Instant;

use eframe::egui::{
    self, Button, Color32, ComboBox, CornerRadius, DragValue, FontData, FontDefinitions,
    FontFamily, FontId, Margin, Rect, Stroke, TextStyle, TextureHandle, UiKind,
    class::{ClassName, HasClasses as _},
    theme::{DefaultStyle, StyleProvider},
    widget_style::{ButtonStyle, CheckboxStyle, StyleArgs, TextEditStyle, WidgetState},
};

/// The window behind the cards.
pub const BG_APP: Color32 = Color32::from_rgb(0x0B, 0x0B, 0x0E);
/// The four cards.
pub const BG_PANEL: Color32 = Color32::from_rgb(0x16, 0x16, 0x1B);
/// Fields, preview cards and buttons at rest.
pub const BG_RAISED: Color32 = Color32::from_rgb(0x20, 0x20, 0x27);
pub const BG_HOVER: Color32 = Color32::from_rgb(0x2A, 0x2A, 0x33);
pub const BG_PRESSED: Color32 = Color32::from_rgb(0x11, 0x11, 0x15);
/// Menus, toasts, windows and the prompt box: what floats over the cards.
pub const BG_FLOAT: Color32 = Color32::from_rgb(0x1E, 0x1E, 0x26);
/// Separators, never the edge of a button.
pub const LINE: Color32 = Color32::from_rgb(0x26, 0x26, 0x2E);
/// The edge of what floats.
pub const LINE_STRONG: Color32 = Color32::from_rgb(0x35, 0x35, 0x3F);
/// The edge of a text field at rest: 3.4:1 against a card, as WCAG asks of what must be found.
pub const FIELD_LINE: Color32 = Color32::from_rgb(0x6B, 0x6B, 0x78);
/// The groove of a slider and a switch that is off: 3:1 against a card.
pub const RAIL: Color32 = Color32::from_rgb(0x63, 0x63, 0x6F);
pub const TEXT: Color32 = Color32::from_rgb(0xED, 0xED, 0xF2);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(0xA2, 0xA2, 0xAF);
/// Never for anything a person needs to read.
pub const TEXT_FAINT: Color32 = Color32::from_rgb(0x73, 0x73, 0x7F);
/// The selected icon, the filled part of a slider, the focus ring and links.
pub const ACCENT: Color32 = Color32::from_rgb(0x9A, 0x8B, 0xFF);
/// Small filled controls, with white on them.
pub const FILL: Color32 = Color32::from_rgb(0x6C, 0x5A, 0xE8);
const FILL_HOVER: Color32 = Color32::from_rgb(0x72, 0x60, 0xEB);
const FILL_PRESSED: Color32 = Color32::from_rgb(0x59, 0x49, 0xC6);
const CHIP_FILL: Color32 = Color32::from_rgb(0x26, 0x26, 0x2F);
const TOOL_INK: Color32 = Color32::from_rgb(0xCF, 0xCF, 0xD8);
/// Recording, and circles drawn on the picture.
pub const HOT: Color32 = Color32::from_rgb(0xFF, 0x5F, 0x7A);
pub const OK: Color32 = Color32::from_rgb(0x5B, 0xD9, 0xA0);
pub const WARN: Color32 = Color32::from_rgb(0xF3, 0xB9, 0x5F);
pub const BAD: Color32 = Color32::from_rgb(0xFF, 0x7A, 0x85);
pub const PLAYHEAD: Color32 = Color32::WHITE;
pub const TRACK_CLIP: Color32 = Color32::from_rgb(0x2B, 0x3D, 0x57);
pub const TRACK_TEXT: Color32 = Color32::from_rgb(0xB4, 0x55, 0x2F);
pub const TRACK_CAPTION: Color32 = Color32::from_rgb(0x8A, 0x64, 0x20);
pub const TRACK_SOUND: Color32 = Color32::from_rgb(0x1D, 0x6B, 0x5E);
pub const TRACK_VOICE: Color32 = Color32::from_rgb(0x3F, 0x5F, 0x9E);
pub const TRACK_SHAPE: Color32 = Color32::from_rgb(0x4B, 0x4F, 0x8A);
pub const TRACK_EFFECT: Color32 = Color32::from_rgb(0x7A, 0x3F, 0x7D);
pub const TRACK_STICKER: Color32 = Color32::from_rgb(0x8A, 0x4A, 0x63);
pub const IMAGE_TINT: Color32 = Color32::WHITE;
pub const IMAGE_BADGE: Color32 = Color32::from_black_alpha(170);

/// How long the editor's own moves take, in seconds, all with `ease`. A detail under the pointer,
/// such as an edge snapping.
pub const MICRO: f32 = 0.08;
/// Edits a person makes, jumps of the view, and egui's fades.
pub const STANDARD: f32 = 0.16;
/// Edits someone else makes, which the eye has to find first.
pub const LARGE: f32 = 0.32;

/// The room between the cards, and from them to the edge of the window.
pub const GAP: i8 = 6;
pub const PANEL_MARGIN: i8 = 12;
/// The corners of the cards, and of what is inside them.
pub const CARD_RADIUS: u8 = 10;
pub const RADIUS: u8 = 7;
/// The least height of anything to click.
const TARGET: f32 = 24.0;

/// Buttons `Widgets` gives a look of their own. `kit.rs` makes them.
pub(crate) const PRIMARY: ClassName = ClassName::from_static("veecut::primary");
pub(crate) const FILLED: ClassName = ClassName::from_static("veecut::filled");
pub(crate) const QUIET: ClassName = ClassName::from_static("veecut::quiet");
pub(crate) const CHIP: ClassName = ClassName::from_static("veecut::chip");
pub(crate) const TOOL: ClassName = ClassName::from_static("veecut::tool");

/// The type of a window's title, and of the start screen's first line.
pub fn title() -> TextStyle {
    TextStyle::Name("Title".into())
}

pub fn display() -> TextStyle {
    TextStyle::Name("Display".into())
}

pub fn medium(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(MEDIUM.into()))
}

pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(SEMIBOLD.into()))
}

pub fn content_color(color: veecut_engine::project::Color) -> Color32 {
    Color32::from_rgba_unmultiplied(color.r, color.g, color.b, color.a)
}

/// One of the cards the window is made of, and the floating ones' shape.
pub fn card(margin: impl Into<Margin>) -> egui::Frame {
    egui::Frame::new()
        .fill(BG_PANEL)
        .corner_radius(CARD_RADIUS)
        .inner_margin(margin)
}

/// Fills `rect` with the brand's gradient. Only for Export, Send and the start screen's button.
pub fn gradient(
    ctx: &egui::Context,
    rect: Rect,
    radius: impl Into<CornerRadius>,
) -> egui::epaint::RectShape {
    let id = egui::Id::unique("brand gradient");
    let texture = ctx.data(|data| data.get_temp::<TextureHandle>(id));
    let texture = texture.unwrap_or_else(|| {
        const WIDTH: usize = 64;
        // The colours of the mark, deep enough for white words: 4.5:1 or more everywhere.
        let stops = [
            (0.0, Color32::from_rgb(0x6B, 0x4D, 0xF2)),
            (0.55, Color32::from_rgb(0xA8, 0x3B, 0xDB)),
            (1.0, Color32::from_rgb(0xDB, 0x2B, 0x7C)),
        ];
        let pixels = (0..WIDTH).map(|x| {
            let at = x as f32 / (WIDTH - 1) as f32;
            let next = stops[1..].iter().position(|(stop, _)| at <= *stop);
            let next = next.map_or(stops.len() - 1, |n| n + 1);
            let ((from, a), (to, b)) = (stops[next - 1], stops[next]);
            a.lerp_to_gamma(b, (at - from) / (to - from))
        });
        let image = egui::ColorImage::new([WIDTH, 1], pixels.collect());
        let texture = ctx.load_texture("brand gradient", image, egui::TextureOptions::LINEAR);
        ctx.data_mut(|data| data.insert_temp(id, texture.clone()));
        texture
    });
    let whole = Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
    egui::epaint::RectShape::filled(rect, radius, Color32::WHITE).with_texture(texture.id(), whole)
}

/// How egui's widgets look here: a fill and no outline, a ring for the keyboard, an edge only
/// where a person has to find a field, and everything tall enough to hit.
struct Widgets;

/// egui styles keyboard focus like a press. Here a press darkens and focus is a ring.
fn focused(args: &StyleArgs<'_>) -> bool {
    args.state == WidgetState::Active && !args.ctx.input(|i| i.pointer.primary_down())
}

/// Around what has the keyboard.
pub const RING: Stroke = Stroke {
    width: 1.5,
    color: ACCENT,
};

impl StyleProvider<ButtonStyle> for Widgets {
    fn style(&mut self, args: &StyleArgs<'_>) -> ButtonStyle {
        let mut button: ButtonStyle = DefaultStyle.style(args);
        let atom = &mut button.atom_layout;
        let is = |class: &str| args.classes.has_class(class);
        let inside = |kinds: &[UiKind]| {
            args.stack
                .iter()
                .any(|ui| ui.kind().is_some_and(|kind| kinds.contains(&kind)))
        };
        let menu = inside(&[UiKind::Menu]);
        let floats = menu || inside(&[UiKind::Modal, UiKind::Popup, UiKind::Window]);
        let selected = is(&Button::CLASS_SELECTED);
        let focused = focused(args);
        // What the pointer does to a colour. Focus alone does nothing to it.
        let lit = |rest, hover, pressed| match args.state {
            WidgetState::Hovered => hover,
            WidgetState::Active if !focused => pressed,
            _ => rest,
        };

        let small = is(&Button::CLASS_SMALL);
        if small {
            atom.min_size.y = TARGET;
        }
        let hidden = is(&Button::CLASS_NO_FRAME)
            || is(&Button::CLASS_HIDE_FRAME_WHEN_INACTIVE) && args.state == WidgetState::Inactive;
        if !hidden {
            atom.frame.fill = if selected || is(&ComboBox::CLASS_OPEN) {
                BG_HOVER
            } else if menu {
                lit(Color32::TRANSPARENT, BG_HOVER, BG_PRESSED)
            } else if floats {
                lit(BG_HOVER, LINE_STRONG, BG_PRESSED)
            } else {
                lit(BG_RAISED, BG_HOVER, BG_PRESSED)
            };
        }
        if selected {
            atom.text_style.color = TEXT;
        }
        if is(&TOOL) {
            atom.min_size = egui::Vec2::ZERO;
            atom.align2 = Some(egui::Align2::CENTER_CENTER);
            atom.frame.inner_margin = Margin::ZERO;
        }
        let mut font = TextStyle::Button.resolve(args.style);
        let mut ring = RING;
        if is(&PRIMARY) {
            // `kit::primary` paints the gradient, and its ring around it.
            atom.frame.fill = Color32::TRANSPARENT;
            atom.text_style.color = Color32::WHITE;
            font = semibold(13.0);
            ring = Stroke::NONE;
        } else if is(&FILLED) {
            atom.frame.fill = lit(FILL, FILL_HOVER, FILL_PRESSED);
            atom.text_style.color = Color32::WHITE;
            ring.color = TEXT;
        } else if is(&CHIP) {
            atom.frame.corner_radius = 14.into();
            if !selected {
                atom.frame.fill = lit(CHIP_FILL, LINE_STRONG, BG_PRESSED);
            }
        } else if is(&TOOL) {
            atom.text_style.color = if selected {
                ACCENT
            } else {
                lit(TOOL_INK, TEXT, TEXT)
            };
        } else if is(&DragValue::CLASS) {
            atom.align2 = Some(egui::Align2::CENTER_CENTER);
            atom.frame.inner_margin = Margin::symmetric(6, 4);
            font = TextStyle::Body.resolve(args.style);
        } else if menu || is(&ComboBox::CLASS) {
            atom.frame.inner_margin = Margin::symmetric(10, if small { 0 } else { 5 });
            font = TextStyle::Body.resolve(args.style);
        }
        if is(&QUIET) && !selected {
            atom.text_style.color = lit(TEXT_MUTED, TEXT, TEXT);
        }
        atom.text_style.font_id = font;
        // Its fill alone would not tell the chosen one of a few framed buttons from the others.
        let chosen = selected && !menu && !is(&TOOL) && !is(&QUIET);
        if focused || chosen {
            atom.frame = atom
                .frame
                .apply_stroke_and_expansion_without_layout_shift(ring, 0.0);
        }
        button
    }
}

impl StyleProvider<TextEditStyle> for Widgets {
    fn style(&mut self, args: &StyleArgs<'_>) -> TextEditStyle {
        let mut field: TextEditStyle = DefaultStyle.style(args);
        let edge = if args.state == WidgetState::Active {
            RING
        } else if args.classes.has_class(&egui::TextEdit::CLASS_READ_ONLY) {
            Stroke::NONE
        } else if args.state == WidgetState::Hovered {
            Stroke::new(1.0, TEXT_MUTED)
        } else {
            Stroke::new(1.0, FIELD_LINE)
        };
        let atom = &mut field.atom_layout;
        if args.classes.has_class(&DragValue::CLASS) {
            atom.frame.inner_margin = Margin::symmetric(6, 4);
        }
        atom.frame = atom
            .frame
            .apply_stroke_and_expansion_without_layout_shift(edge, 0.0);
        field.prefix_suffix_color = TEXT_MUTED;
        field
    }
}

impl StyleProvider<CheckboxStyle> for Widgets {
    fn style(&mut self, args: &StyleArgs<'_>) -> CheckboxStyle {
        let mut checkbox: CheckboxStyle = DefaultStyle.style(args);
        let edge = match args.state {
            WidgetState::Active if focused(args) => RING,
            WidgetState::Hovered => Stroke::new(1.0, TEXT_MUTED),
            _ => Stroke::new(1.0, FIELD_LINE),
        };
        checkbox.checkbox_frame.stroke = edge;
        checkbox.checkbox_frame.fill = args.style.visuals.widgets.state(args.state).weak_bg_fill;
        checkbox.check_stroke = Stroke::new(2.0, ACCENT);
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

const MEDIUM: &str = "Inter Medium";
const SEMIBOLD: &str = "Inter SemiBold";

/// Inter for words and numbers, egui's monospace for code, and the icons. egui's own fonts
/// stay behind Inter for the signs it lacks.
fn fonts() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    let behind = fonts.families[&FontFamily::Proportional].clone();
    for (name, family, bytes) in [
        (
            "Inter",
            FontFamily::Proportional,
            &include_bytes!("../assets/fonts/Inter/Inter-Regular.ttf")[..],
        ),
        (
            MEDIUM,
            FontFamily::Name(MEDIUM.into()),
            include_bytes!("../assets/fonts/Inter/Inter-Medium.ttf"),
        ),
        (
            SEMIBOLD,
            FontFamily::Name(SEMIBOLD.into()),
            include_bytes!("../assets/fonts/Inter/Inter-SemiBold.ttf"),
        ),
    ] {
        fonts
            .font_data
            .insert(name.into(), FontData::from_static(bytes).into());
        let mut names = behind.clone();
        names.insert(0, name.into());
        fonts.families.insert(family, names);
    }
    crate::icons::install(&mut fonts);
    fonts
}

pub fn apply(ctx: &egui::Context) {
    ctx.options_mut(|options| options.zoom_with_keyboard = false);
    // A press in a test is a click, however long a slow computer takes to let go.
    #[cfg(test)]
    ctx.options_mut(|options| options.input_options.max_click_duration = 60.0);
    ctx.set_theme(egui::Theme::Dark);
    ctx.set_fonts(fonts());
    ctx.replace_widget_theme::<ButtonStyle>(Widgets);
    ctx.replace_widget_theme::<TextEditStyle>(Widgets);
    ctx.replace_widget_theme::<CheckboxStyle>(Widgets);
    set_motion(ctx, false);
    ctx.style_mut_of(egui::Theme::Dark, |style| {
        for (key, font) in [
            (display(), semibold(26.0)),
            (title(), semibold(18.0)),
            (TextStyle::Heading, semibold(13.5)),
            (TextStyle::Body, FontId::proportional(13.0)),
            (TextStyle::Button, medium(13.0)),
            (TextStyle::Small, FontId::proportional(11.5)),
            (TextStyle::Monospace, FontId::monospace(12.0)),
        ] {
            style.text_styles.insert(key, font);
        }
        // Icons have no words, so their names come up sooner than egui's half a second.
        style.interaction.tooltip_delay = 0.3;
        let spacing = &mut style.spacing;
        spacing.item_spacing = egui::vec2(8.0, 6.0);
        spacing.button_padding = egui::vec2(12.0, 6.0);
        spacing.interact_size.y = 28.0;
        spacing.icon_spacing = 6.0;
        spacing.window_margin = Margin::same(PANEL_MARGIN);
        spacing.menu_margin = Margin::same(6);
        spacing.scroll = egui::style::ScrollStyle {
            floating_width: 4.0,
            floating_allocated_width: 8.0,
            bar_width: 8.0,
            ..egui::style::ScrollStyle::thin()
        };
        let v = &mut style.visuals;
        v.extreme_bg_color = BG_APP;
        v.panel_fill = BG_PANEL;
        v.window_fill = BG_FLOAT;
        v.text_edit_bg_color = Some(BG_RAISED);
        v.faint_bg_color = BG_RAISED;
        v.code_bg_color = BG_RAISED;
        v.hyperlink_color = ACCENT;
        v.weak_text_color = Some(TEXT_MUTED);
        v.warn_fg_color = WARN;
        v.error_fg_color = BAD;
        v.window_corner_radius = 12.into();
        v.menu_corner_radius = 12.into();
        v.window_stroke = Stroke::new(1.0, LINE_STRONG);
        v.popup_shadow = egui::Shadow {
            offset: [0, 10],
            blur: 34,
            spread: 0,
            color: Color32::from_black_alpha(150),
        };
        v.window_shadow = v.popup_shadow;
        v.selection.bg_fill = FILL;
        v.selection.stroke = Stroke::new(1.5, Color32::WHITE);
        v.slider_trailing_fill = true;
        v.disabled_alpha = 0.45;
        for (widget, fill) in [
            (&mut v.widgets.noninteractive, BG_PANEL),
            (&mut v.widgets.inactive, BG_RAISED),
            (&mut v.widgets.hovered, BG_HOVER),
            (&mut v.widgets.active, BG_PRESSED),
            (&mut v.widgets.open, BG_HOVER),
        ] {
            widget.bg_fill = fill;
            widget.weak_bg_fill = fill;
            widget.bg_stroke = Stroke::NONE;
            widget.fg_stroke.color = TEXT;
            widget.corner_radius = RADIUS.into();
            widget.expansion = 0.0;
        }
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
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
        let main = || crate::kit::filled("Apply");
        let plain = || Button::new("Undo");
        assert_eq!(button(main, &[]).0, FILL);
        assert_eq!(button(main, std::slice::from_ref(&hover)).0, FILL_HOVER);
        assert_eq!(
            button(main, &[hover.clone(), press.clone()]).0,
            FILL_PRESSED
        );
        assert_eq!(button(plain, &[]).0, BG_RAISED);
        assert_eq!(button(plain, std::slice::from_ref(&hover)).0, BG_HOVER);
        assert_eq!(button(plain, &[hover, press]).0, BG_PRESSED);
        // Focus is a ring that stands out from the fill, not a press.
        let (fill, ring, _) = button(main, std::slice::from_ref(&tab));
        assert_eq!((fill, ring.color, ring.width), (FILL, TEXT, 1.5));
        let (fill, ring, _) = button(plain, &[tab]);
        assert_eq!((fill, ring.color, ring.width), (BG_RAISED, ACCENT, 1.5));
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
