//! The parts every panel is made of, one look for each. `cargo run -p veecut-studio --example kit`
//! shows them all. Each has a name that tests and screen readers find it by, also when it shows
//! only an icon. A plain button is egui's own: `ui.button((Icon::PLUS, "Add"))`.

use std::ops::RangeInclusive;

use eframe::egui::{
    self, Align, Align2, Button, Color32, Id, IntoAtoms, Layout, Popup, PopupCloseBehavior, Rect,
    Response, RichText, Role, Sense, Shape, Stroke, StrokeKind, TextStyle, TextWrapMode, Ui,
    UiBuilder, Vec2, Widget, WidgetInfo, WidgetText,
    class::HasClasses as _,
    collapsing_header::CollapsingState,
    emath::Numeric,
    pos2,
    text::{LayoutJob, TextFormat},
    vec2,
};

use crate::{
    icons::{self, Icon},
    theme,
};

/// The height of a row of a panel, and the corners of a preview card.
const ROW: f32 = 30.0;
const CARD_RADIUS: u8 = 8;

// Icons to click ------------------------------------------------------------------------------

/// An icon to click, with `name` as its tooltip. See [`tool`] and [`icon_button`].
#[must_use = "add it with `ui.add`"]
pub(crate) struct Tool<'a> {
    icon: Icon,
    name: &'a str,
    keys: String,
    on: Option<bool>,
    side: f32,
    picture: Option<egui::Image<'static>>,
}

/// A tool of a toolbar. `ui.add_enabled(fits, …)` dims one that does not fit the selection.
pub(crate) fn tool(icon: Icon, name: &str) -> Tool<'_> {
    Tool {
        icon: icon.size(icons::TOOLBAR),
        name,
        keys: String::new(),
        on: None,
        side: ROW,
        picture: None,
    }
}

/// A smaller one, for a row, a corner, or beside a title.
pub(crate) fn icon_button(icon: Icon, name: &str) -> Tool<'_> {
    Tool {
        icon: icon.size(icons::ROW),
        side: 26.0,
        ..tool(icon, name)
    }
}

impl Tool<'_> {
    /// Its shortcut, shown after its name.
    pub fn keys(mut self, keys: impl Into<String>) -> Self {
        self.keys = keys.into();
        self
    }

    /// Shows a picture in place of its icon.
    pub fn picture(mut self, picture: egui::Image<'static>) -> Self {
        self.picture = Some(picture);
        self
    }

    /// A switch, lit while it is on.
    pub fn on(mut self, on: bool) -> Self {
        self.on = Some(on);
        self
    }
}

impl Widget for Tool<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let lit = self.on == Some(true);
        let icon = if lit {
            self.icon.filled(true)
        } else {
            self.icon
        };
        let button = match &self.picture {
            Some(_) => Button::selectable(lit, ""),
            None => Button::selectable(lit, icon),
        };
        let button = button.min_size(Vec2::splat(self.side));
        let response = ui.add(button.with_class(theme::TOOL));
        if let Some(picture) = self.picture {
            let size = picture.size().unwrap_or(Vec2::splat(self.side));
            picture.paint_at(ui, Rect::from_center_size(response.rect.center(), size));
        }
        response.widget_info(|| match self.on {
            Some(on) => WidgetInfo::selected(Role::Button, ui.is_enabled(), on, self.name),
            None => WidgetInfo::labeled(Role::Button, ui.is_enabled(), self.name),
        });
        tip(response, self.name, &self.keys)
    }
}

/// A short line between two groups of tools.
pub(crate) fn divider(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(9.0, 18.0), Sense::hover());
    let line = Stroke::new(1.0, theme::LINE_STRONG);
    ui.painter().vline(rect.center().x, rect.y_range(), line);
}

/// The tooltip of something without words: its name, then its shortcut.
pub(crate) fn tip(response: Response, name: &str, keys: &str) -> Response {
    let show = |ui: &mut Ui| {
        ui.horizontal(|ui| {
            ui.label(name);
            if !keys.is_empty() {
                ui.weak(keys);
            }
        });
    };
    response.on_hover_ui(show).on_disabled_hover_ui(show)
}

// Buttons with words --------------------------------------------------------------------------

/// Export, Send, and the start screen's main button. Everything else that leads is [`filled`].
pub(crate) fn primary<'a>(atoms: impl IntoAtoms<'a>) -> Primary<'a> {
    Primary(Button::new(atoms).with_class(theme::PRIMARY), None)
}

/// The same as a square with only an icon: Send.
pub(crate) fn primary_icon(icon: Icon, name: &'static str) -> Primary<'static> {
    let button = Button::new(icon.size(icons::TOOLBAR))
        .with_class(theme::PRIMARY)
        .with_class(theme::TOOL)
        .min_size(Vec2::splat(ROW));
    Primary(button, Some(name))
}

#[must_use = "add it with `ui.add`"]
pub(crate) struct Primary<'a>(Button<'a>, Option<&'static str>);

impl Primary<'_> {
    pub fn min_size(self, size: Vec2) -> Self {
        Self(self.0.min_size(size), self.1)
    }
}

impl Widget for Primary<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let behind = ui.painter().add(Shape::Noop);
        let response = ui.add(self.0);
        if let Some(name) = self.1 {
            response.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), name));
        }
        let fill = theme::gradient(ui.ctx(), response.rect, theme::RADIUS);
        let shade = if response.is_pointer_button_down_on() {
            Color32::from_black_alpha(50)
        } else if response.hovered() {
            Color32::from_white_alpha(26)
        } else {
            Color32::TRANSPARENT
        };
        let shade = Shape::rect_filled(response.rect, theme::RADIUS, shade);
        ui.painter().set(behind, vec![fill.into(), shade]);
        ring(ui, &response, response.rect.expand(2.0), theme::RADIUS + 2);
        response
    }
}

/// What a dialog or an offer is for: "Add captions", "Apply".
pub(crate) fn filled<'a>(atoms: impl IntoAtoms<'a>) -> Button<'a> {
    Button::new(atoms).with_class(theme::FILLED)
}

/// Words alone until the pointer is on them: "Cancel", "Not now".
pub(crate) fn quiet<'a>(atoms: impl IntoAtoms<'a>) -> Button<'a> {
    Button::new(atoms)
        .frame_when_inactive(false)
        .with_class(theme::QUIET)
}

/// A suggestion, a filter or a thing in use: `chip((Icon::SCISSORS.tint(theme::ACCENT), "Cut pauses"))`.
pub(crate) fn chip<'a>(atoms: impl IntoAtoms<'a>) -> Button<'a> {
    Button::new(atoms).with_class(theme::CHIP)
}

/// Rings what has the keyboard, for parts that paint themselves.
pub(crate) fn ring(ui: &Ui, response: &Response, rect: Rect, radius: u8) {
    if response.has_focus() {
        ui.painter()
            .rect_stroke(rect, radius, theme::RING, StrokeKind::Inside);
    }
}

// Choosing one of a few -----------------------------------------------------------------------

/// Words that switch what a card shows. True when another one was chosen, as for the three below.
pub(crate) fn tabs<T: Copy + PartialEq>(ui: &mut Ui, current: &mut T, all: &[(T, &str)]) -> bool {
    let before = *current;
    let words: f32 = all.iter().map(|(_, word)| width(ui, word)).sum();
    let gaps = 2.0 * (all.len() as f32 - 1.0);
    let room = (ui.available_width() - words - gaps) / (2.0 * all.len() as f32);
    // Large text in a narrow panel takes a second row. Cut off words cannot be pressed.
    let wrap = room < 2.0;
    let layout = Layout::left_to_right(Align::Center).with_main_wrap(wrap);
    let size = vec2(ui.available_width(), ui.spacing().interact_size.y);
    ui.allocate_ui_with_layout(size, layout, |ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(2.0);
        ui.spacing_mut().button_padding.x = room.floor().clamp(2.0, 10.0);
        for (value, word) in all {
            let on = *value == *current;
            let tab = ui.add(Button::selectable(on, *word).with_class(theme::QUIET));
            tab.widget_info(|| WidgetInfo::selected(Role::Tab, ui.is_enabled(), on, *word));
            if tab.clicked() {
                *current = *value;
            }
        }
    });
    *current != before
}

/// How wide `words` are in a button.
fn width(ui: &Ui, words: &str) -> f32 {
    let font = TextStyle::Button.resolve(ui.style());
    ui.painter()
        .layout_no_wrap(words.into(), font, theme::TEXT)
        .size()
        .x
}

/// An icon over a word for each. The words go when the card is too narrow for them.
pub(crate) fn icon_tabs<T: Copy + PartialEq>(
    ui: &mut Ui,
    current: &mut T,
    all: &[(T, Icon, &str)],
) -> bool {
    let before = *current;
    let word = |ui: &Ui, word: &str, color| {
        ui.painter()
            .layout_no_wrap(word.into(), egui::FontId::proportional(11.0), color)
    };
    let widths: Vec<f32> = all
        .iter()
        .map(|(_, _, name)| word(ui, name, theme::TEXT).size().x)
        .collect();
    let total = ui.available_width();
    let spare = (total - widths.iter().sum::<f32>()) / all.len() as f32;
    let words = spare >= 6.0;
    let height = if words { 50.0 } else { 38.0 };
    let (bar, _) = ui.allocate_exact_size(vec2(total, height), Sense::hover());
    let mut left = bar.left();
    for ((value, icon, name), width) in all.iter().zip(widths) {
        let width = if words {
            width + spare
        } else {
            total / all.len() as f32
        };
        let rect = Rect::from_min_size(pos2(left, bar.top()), vec2(width, height));
        left += width;
        let on = *value == *current;
        let mut tab = ui.interact(rect, ui.make_persistent_id(name), Sense::click());
        tab.widget_info(|| WidgetInfo::selected(Role::Tab, ui.is_enabled(), on, *name));
        let ink = if on || tab.hovered() {
            theme::TEXT
        } else {
            theme::TEXT_MUTED
        };
        let mut center = rect.center();
        if words {
            let galley = word(ui, name, ink);
            let at = pos2(center.x - galley.size().x / 2.0, rect.bottom() - 20.0);
            ui.painter().galley(at, galley, ink);
            center.y = rect.top() + 18.0;
        }
        let color = if on { theme::ACCENT } else { ink };
        icon.size(icons::TAB)
            .filled(on)
            .paint(ui.painter(), center, color);
        ring(ui, &tab, rect.shrink(1.0), theme::RADIUS);
        if !words {
            tab = tab.on_hover_text(*name);
        }
        if tab.clicked() {
            *current = *value;
        }
    }
    *current != before
}

/// A few short choices side by side: "Small", "Medium", "Large". They stand closer together where
/// there is little room.
pub(crate) fn segments<T: Copy + PartialEq>(
    ui: &mut Ui,
    current: &mut T,
    all: &[(T, &str)],
) -> bool {
    let before = *current;
    let font = TextStyle::Button.resolve(ui.style());
    let long = |word: &str| {
        let galley = ui
            .painter()
            .layout_no_wrap(word.into(), font.clone(), theme::TEXT);
        galley.size().x
    };
    let words: f32 = all.iter().map(|(_, word)| long(word) + 2.0).sum();
    let spare = (ui.available_width() - 4.0 - words) / all.len() as f32;
    let pad = (spare / 2.0).floor().clamp(3.0, 10.0);
    egui::Frame::new()
        .fill(theme::BG_RAISED)
        .corner_radius(theme::RADIUS)
        .inner_margin(2)
        .show(ui, |ui| {
            // As tall as its words also under one another, where the layout would take all the
            // height that is left.
            ui.set_max_height(ui.text_style_height(&TextStyle::Button) + 6.0);
            // And no wider, also at the right end of a row.
            ui.set_max_width(words + 2.0 * pad * all.len() as f32);
            // Left to right also at the right end of a row.
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                ui.spacing_mut().button_padding = vec2(pad, 3.0);
                for (value, word) in all {
                    let on = *value == *current;
                    let choice = Button::selectable(on, *word).with_class(theme::QUIET);
                    if ui.add(choice.small()).clicked() {
                        *current = *value;
                    }
                }
            });
        });
    *current != before
}

/// The caret of a combo box: `ComboBox::from_id_salt(…).icon(kit::caret)`.
pub(crate) fn caret(ui: &Ui, rect: Rect, _: &egui::style::WidgetVisuals, _open: bool) {
    let center = rect.center();
    Icon::CARET_DOWN
        .size(12.0)
        .paint(ui.painter(), center, theme::TEXT_MUTED);
}

// Rows of a panel -----------------------------------------------------------------------------

/// A name at the left and its control at the right edge. Several are added from the right.
pub(crate) fn row<R>(ui: &mut Ui, name: &str, control: impl FnOnce(&mut Ui) -> R) -> R {
    row_from(ui, name, Layout::right_to_left(Align::Center), |ui, _| {
        control(ui)
    })
}

/// The controls of a row fill what its name leaves. Gives them the name's id to be labelled by.
fn row_from<R>(
    ui: &mut Ui,
    name: &str,
    layout: Layout,
    control: impl FnOnce(&mut Ui, &Response) -> R,
) -> R {
    let room = ui.available_width();
    let names = (room * 0.34).clamp(56.0, 92.0);
    ui.allocate_ui_with_layout(
        vec2(room, ROW),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.set_min_height(ROW);
            let (rect, label) = ui.allocate_exact_size(vec2(names, ROW), Sense::click());
            let label = named(ui, label, rect, name);
            ui.with_layout(layout, |ui| control(ui, &label)).inner
        },
    )
    .inner
}

/// The name of a row in `rect`, whole in a tooltip when it was cut.
fn named(ui: &Ui, response: Response, rect: Rect, name: &str) -> Response {
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, name));
    if line(ui, rect, name, theme::TEXT_MUTED, Align::Min) {
        response.on_hover_text(name)
    } else {
        response
    }
}

/// Paints one line of words in `rect`, cut with an ellipsis. True when it was cut.
pub(crate) fn line(
    ui: &Ui,
    rect: Rect,
    words: impl Into<WidgetText>,
    color: Color32,
    align: Align,
) -> bool {
    let cut = Some(TextWrapMode::Truncate);
    let galley = words
        .into()
        .into_galley(ui, cut, rect.width(), TextStyle::Body);
    let place = Align2([align, Align::Center]).align_size_within_rect(galley.size(), rect);
    let elided = galley.elided;
    ui.painter().galley(place.min, galley, color);
    elided
}

/// `words` with every digit in a cell as wide as a zero, so that a running clock stands still.
pub(crate) fn digits(
    ctx: &egui::Context,
    words: &str,
    font: egui::FontId,
    color: Color32,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    let format = TextFormat::simple(font.clone(), color);
    ctx.fonts_mut(|fonts| {
        let cell = fonts.glyph_width(&font, '0');
        // What the cell before leaves at its right.
        let mut left = 0.0;
        for letter in words.chars() {
            let spare = if letter.is_ascii_digit() {
                (cell - fonts.glyph_width(&font, letter)) / 2.0
            } else {
                0.0
            };
            job.append(
                letter.encode_utf8(&mut [0; 4]),
                left + spare,
                format.clone(),
            );
            left = spare;
        }
    });
    job
}

/// A time that people watch go by.
pub(crate) fn clock(ui: &mut Ui, time: &str, color: Color32) -> Response {
    let font = TextStyle::Body.resolve(ui.style());
    ui.label(digits(ui.ctx(), time, font, color))
}

/// A line and a quieter one under it, each cut to the room there is and whole in a tooltip.
pub(crate) fn two_lines(ui: &mut Ui, title: &str, detail: &str, color: Color32) {
    let height = if detail.is_empty() { 16.0 } else { 32.0 };
    let layout = Layout::top_down(Align::Min);
    ui.allocate_ui_with_layout(vec2(ui.available_width(), height), layout, |ui| {
        ui.spacing_mut().item_spacing.y = 1.0;
        let title = RichText::new(title).text_style(TextStyle::Button);
        ui.add(egui::Label::new(title).truncate());
        if !detail.is_empty() {
            let detail = RichText::new(detail).small().color(color);
            ui.add(egui::Label::new(detail).truncate());
        }
    });
}

/// What the number beside a slider says: the value times `scale`, with `decimals` and `suffix`.
#[derive(Clone, Copy)]
pub(crate) struct Unit {
    pub scale: f64,
    pub decimals: usize,
    pub suffix: &'static str,
}

impl Unit {
    pub const PERCENT: Self = Self::new(100.0, 0, "%");
    pub const DEGREES: Self = Self::new(1.0, 0, "°");
    pub const TIMES: Self = Self::new(1.0, 2, "x");
    pub const SECONDS: Self = Self::new(1.0, 1, " s");
    pub const DECIBELS: Self = Self::new(1.0, 1, " dB");

    pub const fn new(scale: f64, decimals: usize, suffix: &'static str) -> Self {
        Self {
            scale,
            decimals,
            suffix,
        }
    }

    pub fn show(self, value: f64) -> String {
        let shown = value * self.scale;
        let half = 0.5 / 10_f64.powi(self.decimals as i32);
        let shown = if shown.abs() < half { 0.0 } else { shown };
        format!("{shown:.*}{}", self.decimals, self.suffix)
    }

    pub fn read(self, words: &str) -> Option<f64> {
        let number = words.trim().trim_end_matches(self.suffix.trim()).trim_end();
        let number: f64 = number.replace(',', ".").parse().ok()?;
        Some(number / self.scale)
    }

    /// The least change that shows.
    fn step(self) -> f64 {
        1.0 / (self.scale * 10_f64.powi(self.decimals as i32))
    }
}

/// A name, a slider, and its value to type or drag. A double-click on the name or the slider
/// puts `reset` back.
pub(crate) fn slider_row<N: Numeric>(
    ui: &mut Ui,
    name: &str,
    value: &mut N,
    range: RangeInclusive<N>,
    unit: Unit,
    reset: N,
) -> Response {
    const BOX: f32 = 56.0;
    /// With less room for all three, too little is left of the slider to set it.
    const LEAST: f32 = 236.0;
    let number = |ui: &mut Ui, value: &mut N, label: &Response| {
        let speed = (range.end().to_f64() - range.start().to_f64()) / 300.0;
        let number = egui::DragValue::new(value)
            .range(range.clone())
            .clamp_existing_to_range(false)
            .speed(speed.max(unit.step() / 4.0))
            .custom_formatter(move |value, _| unit.show(value))
            .custom_parser(move |words| unit.read(words));
        ui.add_sized(vec2(BOX, 26.0), number).labelled_by(label.id)
    };
    let (rail, number, label) = if ui.available_width() < LEAST {
        let layout = Layout::right_to_left(Align::Center);
        let (number, label) = row_from(ui, name, layout, |ui, label| {
            (number(ui, value, label), label.clone())
        });
        let room = ui.available_width();
        let rail = slider(ui, value, range.clone(), unit, room).labelled_by(label.id);
        (rail, number, label)
    } else {
        let layout = Layout::left_to_right(Align::Center);
        row_from(ui, name, layout, |ui, label| {
            let room = ui.available_width() - BOX - ui.spacing().item_spacing.x;
            let rail = slider(ui, value, range.clone(), unit, room).labelled_by(label.id);
            (rail, number(ui, value, label), label.clone())
        })
    };
    let again = rail.double_clicked() || label.double_clicked();
    // The one with the keyboard speaks for both.
    let mut both = if number.has_focus() {
        number | rail
    } else {
        rail | number
    };
    if again && *value != reset {
        *value = reset;
        both.mark_changed();
    }
    both
}

/// The slider of [`slider_row`] alone, `width` wide.
pub(crate) fn slider<N: Numeric>(
    ui: &mut Ui,
    value: &mut N,
    range: RangeInclusive<N>,
    unit: Unit,
    width: f32,
) -> Response {
    // egui moves the value and hears the keyboard. It paints groove and knob in one colour, so
    // its painting is off and the slider is painted below.
    let response = ui
        .scope(|ui| {
            ui.spacing_mut().interact_size.y = 24.0;
            ui.spacing_mut().slider_width = width;
            let visuals = ui.visuals_mut();
            visuals.slider_trailing_fill = false;
            let widgets = &mut visuals.widgets;
            for state in [
                &mut widgets.inactive,
                &mut widgets.hovered,
                &mut widgets.active,
            ] {
                state.bg_fill = Color32::TRANSPARENT;
                state.fg_stroke = Stroke::NONE;
            }
            // A value between two steps stays as it is until someone moves it.
            let slider = egui::Slider::new(value, range.clone())
                .show_value(false)
                .clamping(egui::SliderClamping::Edits)
                .step_by(unit.step());
            ui.add(slider)
        })
        .inner
        .interact(Sense::click());

    let (from, to) = (range.start().to_f64(), range.end().to_f64());
    let along = |value: f64| ((value - from) / (to - from)).clamp(0.0, 1.0) as f32;
    let travel = response.rect.x_range().shrink(response.rect.height() / 2.5);
    let x = |value| egui::lerp(travel, along(value));
    let (y, knob) = (response.rect.center().y, x(value.to_f64()));
    let groove = |from: f32, to: f32, color| {
        let rect = Rect::from_x_y_ranges(from.min(to)..=from.max(to), y - 2.0..=y + 2.0);
        ui.painter().rect_filled(rect, 2, color);
    };
    groove(travel.min, travel.max, theme::RAIL);
    // Values on both sides of zero fill from there.
    groove(x(0.0_f64.clamp(from, to)), knob, theme::ACCENT);
    let knob = pos2(knob, y);
    let grown = response.hovered() || response.dragged();
    let radius = if grown { 8.0 } else { 7.0 };
    ui.painter().circle_filled(knob, radius, Color32::WHITE);
    if response.has_focus() {
        ui.painter().circle_stroke(knob, radius + 3.0, theme::RING);
    }
    response
}

/// A name and a switch. The whole row flips it.
pub(crate) fn toggle_row(ui: &mut Ui, name: &str, on: &mut bool) -> Response {
    let size = vec2(ui.available_width(), ROW);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let track =
        Rect::from_center_size(pos2(rect.right() - 16.0, rect.center().y), vec2(32.0, 18.0));
    let response = flip(ui, response, track, name, on);
    let mut names = rect;
    names.max.x = track.left() - 8.0;
    let ink = if response.hovered() {
        theme::TEXT
    } else {
        theme::TEXT_MUTED
    };
    if line(ui, names, name, ink, Align::Min) {
        response.on_hover_text(name)
    } else {
        response
    }
}

/// The switch of [`toggle_row`] alone, for a [`row`] with more in it.
pub(crate) fn switch(ui: &mut Ui, name: &str, on: &mut bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(32.0, 26.0), Sense::click());
    let track = Rect::from_center_size(rect.center(), vec2(32.0, 18.0));
    flip(ui, response, track, name, on)
}

fn flip(ui: &Ui, mut response: Response, track: Rect, name: &str, on: &mut bool) -> Response {
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| WidgetInfo::selected(Role::Switch, ui.is_enabled(), *on, name));
    let at = ui.ctx().animate_bool_responsive(response.id, *on);
    let color = theme::RAIL.lerp_to_gamma(theme::FILL, at);
    let knob = egui::lerp(track.left() + 9.0..=track.right() - 9.0, at);
    let painter = ui.painter();
    painter.rect_filled(track, 9, color);
    painter.circle_filled(pos2(knob, track.center().y), 7.0, Color32::WHITE);
    ring(ui, &response, track.expand(3.0), 12);
    response
}

/// A name and a menu of choices.
pub(crate) fn choice_row<T: Copy + PartialEq>(
    ui: &mut Ui,
    name: &str,
    current: &mut T,
    all: &[(T, &str)],
) -> Response {
    row_from(
        ui,
        name,
        Layout::left_to_right(Align::Center),
        |ui, label| {
            let before = *current;
            let chosen = all.iter().find(|(value, _)| *value == before);
            let mut response = egui::ComboBox::from_id_salt(name)
                .width(ui.available_width())
                .truncate()
                .icon(caret)
                .selected_text(chosen.map_or("", |(_, word)| *word))
                .show_ui(ui, |ui| {
                    for (value, word) in all {
                        ui.selectable_value(current, *value, *word);
                    }
                })
                .response
                .labelled_by(label.id);
            if *current != before {
                response.mark_changed();
            }
            response
        },
    )
}

/// A name, the colours people reach for, and the one in use, which opens the picker.
pub(crate) fn color_row(ui: &mut Ui, name: &str, color: &mut Color32) -> Response {
    const SWATCHES: [(Color32, &str); 5] = [
        (Color32::WHITE, "White"),
        (Color32::BLACK, "Black"),
        (Color32::from_rgb(0xFF, 0xD6, 0x0A), "Yellow"),
        (Color32::from_rgb(0xFF, 0x45, 0x5B), "Red"),
        (Color32::from_rgb(0x4F, 0x8C, 0xFF), "Blue"),
    ];
    row_from(
        ui,
        name,
        Layout::right_to_left(Align::Center),
        |ui, label| {
            let alpha = egui::color_picker::Alpha::OnlyBlend;
            ui.spacing_mut().interact_size = vec2(30.0, 22.0);
            ui.spacing_mut().item_spacing.x = 4.0;
            let mut picker =
                egui::color_picker::color_edit_button_srgba(ui, color, alpha).labelled_by(label.id);
            ui.add_space(4.0);
            // White and black last to go in a narrow card.
            let fit = ((ui.available_width() + 4.0) / 26.0) as usize;
            for (swatch, name) in SWATCHES.into_iter().take(fit).rev() {
                let (rect, dot) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::click());
                let on = *color == swatch;
                dot.widget_info(|| WidgetInfo::selected(Role::Button, ui.is_enabled(), on, name));
                ui.painter().circle_filled(rect.center(), 8.0, swatch);
                let edge = if on || dot.has_focus() {
                    Stroke::new(1.5, theme::ACCENT)
                } else {
                    Stroke::new(1.0, theme::LINE_STRONG)
                };
                let radius = if on { 10.0 } else { 8.0 };
                ui.painter().circle_stroke(rect.center(), radius, edge);
                if dot.on_hover_text(name).clicked() {
                    *color = swatch;
                    picker.mark_changed();
                }
            }
            picker
        },
    )
}

/// A titled part of a panel that folds. `actions` are icon buttons at the right of the title,
/// added from the right.
pub(crate) fn section<R>(
    ui: &mut Ui,
    title: &str,
    open: bool,
    actions: impl FnOnce(&mut Ui),
    body: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    let id = ui.make_persistent_id(title);
    let mut state = CollapsingState::load_with_default_open(ui.ctx(), id, open);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
    let header = ui.interact(rect, id, Sense::click());
    if header.clicked() {
        state.toggle(ui);
    }
    header.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), title));
    ui.ctx()
        .accesskit_node_builder(id, |node| node.set_expanded(state.is_open()));
    let ink = if header.hovered() {
        theme::TEXT
    } else {
        theme::TEXT_MUTED
    };
    let caret = if state.is_open() {
        Icon::CARET_DOWN
    } else {
        Icon::CARET_RIGHT
    };
    let at = pos2(rect.left() + 6.0, rect.center().y);
    caret.size(12.0).paint(ui.painter(), at, ink);
    let mut right = ui.new_child(
        UiBuilder::new()
            .max_rect(rect)
            .layout(Layout::right_to_left(Align::Center)),
    );
    right.spacing_mut().item_spacing.x = 2.0;
    actions(&mut right);
    let mut names = rect;
    names.min.x += 18.0;
    names.max.x = right.min_rect().left().max(names.min.x);
    let words = RichText::new(title).text_style(TextStyle::Heading);
    line(ui, names, words, theme::TEXT, Align::Min);
    ring(ui, &header, rect, theme::RADIUS);
    state
        .show_body_unindented(ui, body)
        .map(|shown| shown.inner)
}

/// A field that filters what is below it, with a way to empty it. Shortcuts find it by `id`.
pub(crate) fn search(ui: &mut Ui, id: Id, query: &mut String, hint: &str) -> Response {
    let field = egui::TextEdit::singleline(query)
        .id(id)
        .prefix(Icon::MAGNIFYING_GLASS)
        .hint_text(hint)
        .margin(egui::Margin {
            left: 8,
            right: 28,
            top: 6,
            bottom: 6,
        })
        .desired_width(f32::INFINITY);
    let mut field = ui.add(field).accessible_name(hint);
    if !query.is_empty() {
        let mut corner = field.rect;
        corner.min.x = corner.max.x - corner.height();
        let clear = icon_button(Icon::X.size(12.0), "Clear");
        if ui.place(corner, clear).clicked() {
            query.clear();
            field.mark_changed();
            field.request_focus();
        }
    }
    field
}

// Galleries -----------------------------------------------------------------------------------

/// Cards in as many columns as fit, three in the browser at its usual width. `card` is called
/// only for the ones in sight, so a list may be long. `shape` is a picture's width over its
/// height. `reveal` scrolls to one.
pub(crate) fn card_grid(
    ui: &mut Ui,
    count: usize,
    shape: f32,
    reveal: Option<usize>,
    card: impl FnMut(&mut Ui, usize),
) {
    card_grid_from(ui, 88.0, count, shape, reveal, card);
}

/// [`card_grid`] with cards at least `least` wide: fewer, larger ones for a picture that has to
/// be judged.
pub(crate) fn card_grid_from(
    ui: &mut Ui,
    least: f32,
    count: usize,
    shape: f32,
    reveal: Option<usize>,
    card: impl FnMut(&mut Ui, usize),
) {
    const GAP: f32 = 8.0;
    let room = ui.available_width();
    let columns = (((room + GAP) / (least + GAP)) as usize).clamp(2, 8);
    // A few cards in a wide place get larger and not a gap beside them.
    let columns = columns.min(count.max(3));
    let width = (room - GAP * (columns as f32 - 1.0)) / columns as f32;
    let height = (width / shape).round() + LABEL;
    cells(ui, count, columns, height, Vec2::splat(GAP), reveal, card);
}

/// The width of a tile's picture over its height.
pub(crate) const TILE: f32 = 1.2;

/// Small cards for the few choices of one setting, about four beside each other.
pub(crate) fn tiles(ui: &mut Ui, count: usize, card: impl FnMut(&mut Ui, usize)) {
    const GAP: f32 = 6.0;
    let room = ui.available_width();
    let mut columns = (((room + GAP) / (60.0 + GAP)) as usize).clamp(2, 8);
    let width = |columns: usize| (room - GAP * (columns as f32 - 1.0)) / columns as f32;
    // A last one closes up with the others rather than stand alone in a second row.
    if count == columns + 1 && width(count) >= 46.0 {
        columns = count;
    }
    let height = (width(columns) / TILE).round() + LABEL;
    cells(ui, count, columns, height, Vec2::splat(GAP), None, card);
}

/// Scrolls to what Tab went to, if it is in here and out of sight: egui does not. Call it last
/// inside a scroll area; [`cells`] does it for its own.
pub(crate) fn follow_focus(ui: &Ui) {
    let focused = ui.memory(|memory| memory.focused());
    let Some(at) = focused.and_then(|id| ui.ctx().read_response(id)) else {
        return;
    };
    let here = at.layer_id == ui.layer_id() && ui.min_rect().contains(at.rect.center());
    if at.gained_focus() && here && !ui.clip_rect().contains_rect(at.rect) {
        ui.scroll_to_rect(at.rect, None);
    }
}

/// Rows of `columns` cells, for cards of a size of their own. `cell` is called only for the ones
/// in sight, and for the row before and after them while the keyboard is in use, so that Tab goes
/// on to it.
pub(crate) fn cells(
    ui: &mut Ui,
    count: usize,
    columns: usize,
    height: f32,
    gap: Vec2,
    reveal: Option<usize>,
    mut cell: impl FnMut(&mut Ui, usize),
) {
    let room = ui.available_width();
    let width = (room - gap.x * (columns as f32 - 1.0)) / columns as f32;
    let size = vec2(width, height);
    let step = size + gap;
    let rows = count.div_ceil(columns);
    let height = (rows as f32 * step.y - gap.y).max(0.0);
    let (all, _) = ui.allocate_exact_size(vec2(room, height), Sense::hover());
    let place = |index: usize| {
        let at = vec2((index % columns) as f32, (index / columns) as f32);
        Rect::from_min_size(all.min + at * step, size)
    };
    let seen = ui.clip_rect();
    let mut first = ((seen.top() - all.top()) / step.y).floor().max(0.0) as usize;
    let mut end = ((seen.bottom() - all.top()) / step.y).ceil().max(0.0) as usize;
    // Nothing is focused while Tab hands the keyboard on.
    let tab = ui.input(|input| input.key_pressed(egui::Key::Tab));
    if tab || ui.memory(|memory| memory.focused().is_some()) {
        first = first.min(rows).saturating_sub(1);
        end += 1;
    }
    // The ids of a cell count the ones before it: scrolling must not change them, or what has the
    // keyboard loses it.
    let first = (first * columns).min(count);
    let end = (end * columns).clamp(first, count);
    ui.skip_ahead_auto_ids(first);
    for index in first..end {
        let mut ui = ui.new_child(UiBuilder::new().id_salt(index).max_rect(place(index)));
        cell(&mut ui, index);
    }
    ui.skip_ahead_auto_ids(count - end);
    if let Some(index) = reveal.filter(|index| *index < count) {
        ui.scroll_to_rect(place(index), Some(Align::Center));
    }
    follow_focus(ui);
}

/// The fill of a card: lighter than a panel, darker than a window over the editor.
fn at_rest(ui: &Ui) -> Color32 {
    let mut around = ui.stack().iter();
    if around.any(|ui| ui.kind() == Some(egui::UiKind::Modal)) {
        theme::BG_PANEL
    } else {
        theme::BG_RAISED
    }
}

/// The room for a card's name below its picture.
const LABEL: f32 = 20.0;
/// The same with a line [`Card::under`] the name.
pub(crate) const LABELS: f32 = 38.0;

/// A picture with a name. Click it to try or see it; its plus, or a double-click, adds it.
#[must_use = "show it with `show`"]
pub(crate) struct Card<'a> {
    name: &'a str,
    under: &'a str,
    note: &'a str,
    detail: &'a str,
    selected: bool,
    busy: bool,
    plus: bool,
}

pub(crate) struct Picked {
    /// The card, to read clicks from and to make draggable:
    /// `picked.card.dnd_set_drag_payload(…)`.
    pub card: Response,
    /// Its plus was pressed, or it was double-clicked.
    pub add: bool,
}

impl Picked {
    /// For a card with nothing to try: pressed in any way, once for a double-click.
    pub fn once(&self) -> bool {
        (self.card.clicked() || self.add) && !self.card.double_clicked()
    }
}

impl<'a> Card<'a> {
    pub fn new(name: &'a str) -> Self {
        Self {
            name,
            under: "",
            note: "",
            detail: "",
            selected: false,
            busy: false,
            plus: true,
        }
    }

    /// A quieter line below the name, which is larger then.
    pub fn under(mut self, under: &'a str) -> Self {
        self.under = under;
        self
    }

    /// A few letters on the picture: a length, a size to download.
    pub fn note(mut self, note: &'a str) -> Self {
        self.note = note;
        self
    }

    /// More about it, under its name in the tooltip.
    pub fn detail(mut self, detail: &'a str) -> Self {
        self.detail = detail;
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// Its picture or file is on its way.
    pub fn busy(mut self, busy: bool) -> Self {
        self.busy = busy;
        self
    }

    /// For cards that are chosen, not added.
    pub fn without_plus(mut self) -> Self {
        self.plus = false;
        self
    }

    /// Fills the room it is given. `picture` paints in the rect it gets, over the card's fill.
    pub fn show(self, ui: &mut Ui, picture: impl FnOnce(&mut Ui, Rect)) -> Picked {
        let (all, card) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        card.widget_info(|| {
            WidgetInfo::selected(Role::Button, ui.is_enabled(), self.selected, self.name)
        });
        let mut rect = all;
        rect.max.y -= if self.under.is_empty() { LABEL } else { LABELS };
        // The plus is there for the pointer, and for the keyboard once it is on the card.
        let plus = card.id.with("plus");
        let near = card.contains_pointer() || card.has_focus();
        let near = near || ui.memory(|memory| memory.has_focus(plus));
        let fill = if near { theme::BG_HOVER } else { at_rest(ui) };
        ui.painter().rect_filled(rect, CARD_RADIUS, fill);
        if card.dragged() {
            ui.multiply_opacity(0.5);
        }
        let mut inside = ui.new_child(UiBuilder::new().max_rect(rect));
        inside.shrink_clip_rect(rect);
        picture(&mut inside, rect);
        if !self.note.is_empty() {
            badge_on(ui, rect.left_bottom() + vec2(5.0, -5.0), self.note);
        }
        if self.busy {
            let veil = Color32::from_black_alpha(130);
            ui.painter().rect_filled(rect, CARD_RADIUS, veil);
            ui.place(rect, |ui: &mut Ui| theme::busy(ui));
        }
        if self.selected {
            let edge = Stroke::new(2.0, theme::ACCENT);
            ui.painter()
                .rect_stroke(rect, CARD_RADIUS, edge, StrokeKind::Inside);
        }
        ring(ui, &card, rect, CARD_RADIUS);
        let mut name = Rect::from_min_max(pos2(all.left(), rect.bottom() + 3.0), all.max);
        let cut = if self.under.is_empty() {
            let ink = if self.selected || near {
                theme::TEXT
            } else {
                theme::TEXT_MUTED
            };
            let words = RichText::new(self.name).small();
            line(ui, name, words, ink, Align::Min)
        } else {
            let under = name.split_top_bottom_at_fraction(0.54);
            name = under.0;
            let words = RichText::new(self.under).small();
            line(ui, under.1, words, theme::TEXT_MUTED, Align::Min);
            let words = RichText::new(self.name).text_style(TextStyle::Button);
            line(ui, name, words, theme::TEXT, Align::Min)
        };

        let mut add = card.double_clicked();
        if self.plus && near && !self.busy && ui.is_enabled() {
            let center = rect.right_bottom() - vec2(17.0, 17.0);
            let hit = Rect::from_center_size(center, Vec2::splat(26.0));
            let button = ui.interact(hit, plus, Sense::click());
            let name = format!("Add {}", self.name);
            button.widget_info(|| WidgetInfo::labeled(Role::Button, true, &name));
            let radius = if button.hovered() { 12.0 } else { 11.0 };
            ui.painter().circle_filled(center, radius, theme::FILL);
            let icon = Icon::PLUS.size(14.0);
            icon.paint(ui.painter(), center, Color32::WHITE);
            if button.has_focus() {
                ui.painter().circle_stroke(center, 13.0, theme::RING);
            }
            add |= button.clicked();
        }
        let card = if cut || !self.detail.is_empty() {
            card.on_hover_ui(|ui| {
                ui.label(self.name);
                if !self.detail.is_empty() {
                    ui.weak(self.detail);
                }
            })
        } else {
            card
        };
        Picked { card, add }
    }
}

/// The height of an [`Entry`].
pub(crate) const ENTRY: f32 = 50.0;

/// Something without a picture in a list: an icon, its name and a quieter line about it.
#[must_use = "show it with `show`"]
pub(crate) struct Entry<'a> {
    icon: Option<Icon>,
    name: &'a str,
    under: &'a str,
    chosen: Option<bool>,
}

impl<'a> Entry<'a> {
    pub fn new(name: &'a str, under: &'a str) -> Self {
        Self {
            icon: None,
            name,
            under,
            chosen: None,
        }
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// One that can be pressed, and whether it is the chosen one.
    pub fn chosen(mut self, chosen: bool) -> Self {
        self.chosen = Some(chosen);
        self
    }

    /// Fills the width it is given. `side` is what can be done with it, added from the right.
    pub fn show<R>(self, ui: &mut Ui, side: impl FnOnce(&mut Ui) -> R) -> (Response, R) {
        let sense = match self.chosen {
            Some(_) => Sense::click(),
            None => Sense::hover(),
        };
        let size = vec2(ui.available_width(), ENTRY);
        let (rect, row) = ui.allocate_exact_size(size, sense);
        row.widget_info(|| match self.chosen {
            Some(on) => WidgetInfo::selected(Role::Button, ui.is_enabled(), on, self.name),
            None => WidgetInfo::labeled(Role::Label, true, self.name),
        });
        let near = self.chosen.is_some() && (row.hovered() || row.has_focus());
        let fill = if near { theme::BG_HOVER } else { at_rest(ui) };
        ui.painter().rect_filled(rect, CARD_RADIUS, fill);
        if self.chosen == Some(true) {
            let edge = Stroke::new(2.0, theme::ACCENT);
            ui.painter()
                .rect_stroke(rect, CARD_RADIUS, edge, StrokeKind::Inside);
        }
        ring(ui, &row, rect, CARD_RADIUS);
        let mut room = rect.shrink2(vec2(12.0, 7.0));
        if let Some(icon) = self.icon {
            let center = pos2(room.left() + 10.0, rect.center().y);
            icon.size(icons::TOOLBAR)
                .paint(ui.painter(), center, theme::TEXT);
            room.min.x += 32.0;
        }
        let mut right = ui.new_child(
            UiBuilder::new()
                .max_rect(room)
                .layout(Layout::right_to_left(Align::Center)),
        );
        right.spacing_mut().item_spacing.x = 4.0;
        let given = side(&mut right);
        let used = right.min_rect();
        if used.width() > 0.0 {
            room.max.x = (used.left() - 8.0).max(room.left());
        }
        let (name, under) = room.split_top_bottom_at_fraction(0.54);
        let words = RichText::new(self.name).text_style(TextStyle::Button);
        line(ui, name, words, theme::TEXT, Align::Min);
        let words = RichText::new(self.under).small();
        line(ui, under, words, theme::TEXT_MUTED, Align::Min);
        (row, given)
    }
}

/// One of several things to tick: an icon and a word, lit with a check while it is on. Fills the
/// width it is given.
pub(crate) fn tick(ui: &mut Ui, icon: Icon, word: &str, on: &mut bool) -> Response {
    let size = vec2(ui.available_width(), 40.0);
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| WidgetInfo::selected(Role::CheckBox, ui.is_enabled(), *on, word));
    let fill = if response.hovered() {
        theme::BG_HOVER
    } else {
        at_rest(ui)
    };
    ui.painter().rect_filled(rect, CARD_RADIUS, fill);
    let ink = if *on { theme::TEXT } else { theme::TEXT_MUTED };
    let at = |x| pos2(x, rect.center().y);
    let sign = if *on { theme::ACCENT } else { ink };
    icon.filled(*on)
        .size(icons::TOOLBAR)
        .paint(ui.painter(), at(rect.left() + 20.0), sign);
    let mut words = rect.shrink2(vec2(36.0, 0.0));
    words.max.x = rect.right() - 28.0;
    let word = RichText::new(word).text_style(TextStyle::Button);
    line(ui, words, word, ink, Align::Min);
    if *on {
        let edge = Stroke::new(1.5, theme::ACCENT);
        ui.painter()
            .rect_stroke(rect, CARD_RADIUS, edge, StrokeKind::Inside);
        let check = Icon::CHECK_CIRCLE.filled(true);
        check.paint(ui.painter(), at(rect.right() - 17.0), theme::ACCENT);
    }
    ring(ui, &response, rect.expand(2.0), CARD_RADIUS + 2);
    response
}

/// Paints a picture over `rect`, cut to its shape, with the corners of a card.
pub(crate) fn cover(ui: &Ui, rect: Rect, picture: &egui::TextureHandle) {
    cover_at(ui, rect, picture, WHOLE, MIDDLE);
}

/// [`cover`] with the point `at` of the picture, in fractions of it, as near the middle as it goes.
pub(crate) fn cover_around(ui: &Ui, rect: Rect, picture: &egui::TextureHandle, at: Vec2) {
    cover_at(ui, rect, picture, WHOLE, at);
}

/// [`cover`] with the part `from` of a picture, in fractions of it: one picture of a sheet.
pub(crate) fn cover_part(ui: &Ui, rect: Rect, picture: &egui::TextureHandle, from: Rect) {
    cover_at(ui, rect, picture, from, MIDDLE);
}

/// [`cover`] for footage: of a tall one it shows the upper half, where faces are.
pub(crate) fn cover_face(ui: &Ui, rect: Rect, picture: &egui::TextureHandle) {
    let size = picture.size_vec2();
    let middle = if size.y > size.x { 0.36 } else { 0.5 };
    cover_at(ui, rect, picture, WHOLE, vec2(0.5, middle));
}

const MIDDLE: Vec2 = Vec2::splat(0.5);
const WHOLE: Rect = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));

/// `middle` is the point in `from` that comes to the middle of `rect`, if the picture reaches.
fn cover_at(ui: &Ui, rect: Rect, picture: &egui::TextureHandle, from: Rect, middle: Vec2) {
    let size = picture.size_vec2() * from.size();
    let scale = (rect.width() / size.x).max(rect.height() / size.y);
    let seen = rect.size() / (size * scale);
    let center = middle.max(seen / 2.0).min(Vec2::splat(1.0) - seen / 2.0);
    let part = Rect::from_center_size(from.min + center * from.size(), seen * from.size());
    let shape = egui::epaint::RectShape::filled(rect, CARD_RADIUS, theme::IMAGE_TINT);
    ui.painter().add(shape.with_texture(picture.id(), part));
}

/// The height of a [`SoundRow`].
pub(crate) const SOUND_ROW: f32 = 48.0;

/// Something to hear, in a list: a press plays it or stops it, its plus adds it.
#[must_use = "show it with `show`"]
pub(crate) struct SoundRow<'a> {
    name: &'a str,
    under: &'a str,
    note: &'a str,
    detail: &'a str,
    wave: &'a [f32],
    heard: Option<f32>,
    color: Color32,
    icon: Icon,
    selected: bool,
    busy: bool,
    plus: bool,
}

impl<'a> SoundRow<'a> {
    pub fn new(name: &'a str) -> Self {
        Self {
            name,
            under: "",
            note: "",
            detail: "",
            wave: &[],
            heard: None,
            color: theme::TRACK_SOUND,
            icon: Icon::PLAY,
            selected: false,
            busy: false,
            plus: true,
        }
    }

    /// A quieter line below the name, where there is no [`SoundRow::wave`].
    pub fn under(mut self, under: &'a str) -> Self {
        self.under = under;
        self
    }

    /// A few letters at the right of the name: its length.
    pub fn note(mut self, note: &'a str) -> Self {
        self.note = note;
        self
    }

    /// More about it, in the tooltip.
    pub fn detail(mut self, detail: &'a str) -> Self {
        self.detail = detail;
        self
    }

    /// How loud it is over time, each from 0 to 1.
    pub fn wave(mut self, wave: &'a [f32]) -> Self {
        self.wave = wave;
        self
    }

    /// How much of it was heard, from 0 to 1, while it plays.
    pub fn heard(mut self, heard: Option<f32>) -> Self {
        self.heard = heard;
        self
    }

    /// The colour of its kind, as on the timeline.
    pub fn color(mut self, color: Color32) -> Self {
        self.color = color;
        self
    }

    /// For one that cannot be heard before it is there.
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = icon;
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// It is being added.
    pub fn busy(mut self, busy: bool) -> Self {
        self.busy = busy;
        self
    }

    /// For sounds that are chosen, not added.
    pub fn without_plus(mut self) -> Self {
        self.plus = false;
        self
    }

    /// Fills the width it is given.
    pub fn show(self, ui: &mut Ui) -> Picked {
        let size = vec2(ui.available_width(), SOUND_ROW);
        let (rect, row) = ui.allocate_exact_size(size, Sense::click_and_drag());
        let on = self.selected || self.heard.is_some();
        row.widget_info(|| WidgetInfo::selected(Role::Button, ui.is_enabled(), on, self.name));
        let near = row.contains_pointer() || row.has_focus();
        let fill = if near {
            theme::BG_HOVER
        } else {
            theme::BG_RAISED
        };
        let painter = ui.painter().clone();
        painter.rect_filled(rect, CARD_RADIUS, fill);
        let center = pos2(rect.left() + 22.0, rect.center().y);
        let (disc, glyph) = match self.heard {
            Some(_) => (theme::FILL, Icon::STOP),
            None => (self.color, self.icon),
        };
        painter.circle_filled(center, 14.0, disc);
        glyph
            .filled(true)
            .size(13.0)
            .paint(&painter, center, Color32::WHITE);
        let mut room = rect.shrink2(vec2(0.0, 7.0));
        room.min.x += 44.0;
        room.max.x -= if self.plus { 32.0 } else { 12.0 };
        let alone = self.under.is_empty() && self.wave.is_empty();
        let share = if alone { 1.0 } else { 0.54 };
        let (mut name, below) = room.split_top_bottom_at_fraction(share);
        if !self.note.is_empty() {
            let words = RichText::new(self.note).small();
            let wide = WidgetText::from(words.clone()).into_galley(
                ui,
                Some(TextWrapMode::Extend),
                f32::INFINITY,
                TextStyle::Small,
            );
            line(ui, name, words, theme::TEXT_MUTED, Align::Max);
            name.max.x -= wide.size().x + 6.0;
        }
        let words = RichText::new(self.name).text_style(TextStyle::Button);
        let mut cut = line(ui, name, words, theme::TEXT, Align::Min);
        if self.wave.is_empty() {
            let words = RichText::new(self.under).small();
            cut |= line(ui, below, words, theme::TEXT_MUTED, Align::Min);
            if let Some(heard) = self.heard {
                let edge = rect.bottom() - 2.0;
                let to = egui::lerp(room.x_range(), heard.clamp(0.0, 1.0));
                let done = Rect::from_min_max(pos2(room.left(), edge - 2.0), pos2(to, edge));
                painter.rect_filled(done, 1, theme::ACCENT);
            }
        } else {
            wave(ui, below.shrink2(vec2(0.0, 1.0)), self.wave, self.heard);
        }
        if self.selected {
            let edge = Stroke::new(2.0, theme::ACCENT);
            painter.rect_stroke(rect, CARD_RADIUS, edge, StrokeKind::Inside);
        }
        ring(ui, &row, rect, CARD_RADIUS);
        let mut add = false;
        let center = pos2(rect.right() - 18.0, rect.center().y);
        let hit = Rect::from_center_size(center, Vec2::splat(28.0));
        if self.busy {
            ui.place(hit, |ui: &mut Ui| theme::busy(ui));
        } else if self.plus {
            let button = ui.interact(hit, row.id.with("plus"), Sense::click());
            let name = format!("Add {}", self.name);
            button.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), &name));
            let ink = if button.hovered() {
                painter.circle_filled(center, 12.0, theme::FILL);
                Color32::WHITE
            } else {
                theme::TEXT_MUTED
            };
            Icon::PLUS.size(16.0).paint(&painter, center, ink);
            if button.has_focus() {
                painter.circle_stroke(center, 13.0, theme::RING);
            }
            add = button.on_hover_text("Add").clicked();
        }
        let row = if cut || !self.detail.is_empty() {
            row.on_hover_ui(|ui| {
                ui.label(self.name);
                for more in [self.under, self.detail] {
                    if !more.is_empty() {
                        ui.weak(more);
                    }
                }
            })
        } else {
            row
        };
        Picked { card: row, add }
    }
}

/// Paints how loud something is over time as bars across `rect`, the part that was heard
/// brighter.
pub(crate) fn wave(ui: &Ui, rect: Rect, levels: &[f32], heard: Option<f32>) {
    wave_in(ui, rect, levels, heard, theme::RAIL);
}

/// [`wave`] with bars of another colour, for a picture of a sound.
pub(crate) fn wave_in(ui: &Ui, rect: Rect, levels: &[f32], heard: Option<f32>, color: Color32) {
    const STEP: f32 = 4.0;
    let bars = (rect.width() / STEP) as usize;
    if bars == 0 || levels.is_empty() {
        return;
    }
    let most = levels.iter().copied().fold(0.05, f32::max);
    for bar in 0..bars {
        let from = bar * levels.len() / bars;
        let to = ((bar + 1) * levels.len() / bars).max(from + 1);
        // Half as loud as a number is nearly as loud to the ear.
        let loud = (levels[from..to].iter().copied().fold(0.0, f32::max) / most).sqrt();
        let height = (loud * rect.height()).max(2.0);
        let center = pos2(
            rect.left() + (bar as f32 + 0.5) * STEP - 1.0,
            rect.center().y,
        );
        let ink = if heard.is_some_and(|heard| (bar as f32) < heard * bars as f32) {
            theme::ACCENT
        } else {
            color
        };
        let bar = Rect::from_center_size(center, vec2(2.0, height));
        ui.painter().rect_filled(bar, 1, ink);
    }
}

/// The other things a card can do: under a button at its top right while the pointer or the
/// keyboard is on it, and on a right-click. `name` is the card's.
pub(crate) fn card_menu(ui: &mut Ui, card: &Response, name: &str, mut rows: impl FnMut(&mut Ui)) {
    card.context_menu(|ui| {
        ui.set_width(200.0);
        ui.spacing_mut().item_spacing.y = 2.0;
        rows(ui);
    });
    let id = card.id.with("more");
    let near = card.contains_pointer() || card.has_focus();
    let near = near || ui.memory(|memory| memory.has_focus(id));
    if !near && !Popup::is_id_open(ui.ctx(), id.with("popup")) {
        return;
    }
    let center = card.rect.right_top() + vec2(-15.0, 15.0);
    let button = ui.interact(
        Rect::from_center_size(center, Vec2::splat(24.0)),
        id,
        Sense::click(),
    );
    let words = format!("More for {name}");
    button.widget_info(|| WidgetInfo::labeled(Role::Button, true, &words));
    ui.painter().circle_filled(center, 11.0, theme::IMAGE_BADGE);
    let icon = Icon::DOTS_THREE.size(14.0);
    icon.paint(ui.painter(), center, Color32::WHITE);
    if button.has_focus() {
        ui.painter().circle_stroke(center, 12.0, theme::RING);
    }
    menu(&button, rows);
}

/// A few letters on a picture, from its lower left corner `at`.
pub(crate) fn badge_on(ui: &Ui, at: egui::Pos2, words: &str) {
    let font = egui::FontId::proportional(10.5);
    let galley = ui
        .painter()
        .layout_no_wrap(words.into(), font, Color32::WHITE);
    let size = galley.size() + vec2(8.0, 3.0);
    let rect = Rect::from_min_size(at - vec2(0.0, size.y), size);
    ui.painter().rect_filled(rect, 4, theme::IMAGE_BADGE);
    let words = rect.min + vec2(4.0, 1.5);
    ui.painter().galley(words, galley, Color32::WHITE);
}

/// A count or a word beside a title: "3", "New".
pub(crate) fn badge(ui: &mut Ui, words: &str) -> Response {
    let font = theme::medium(11.0);
    let galley = ui.painter().layout_no_wrap(words.into(), font, theme::TEXT);
    let size = vec2((galley.size().x + 12.0).max(18.0), 18.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, words));
    ui.painter().rect_filled(rect, 9, theme::BG_HOVER);
    let at = Align2::CENTER_CENTER.align_size_within_rect(galley.size(), rect);
    ui.painter().galley(at.min, galley, theme::TEXT);
    response
}

/// A place with nothing in it yet: an icon, a few words, and the one way to fill it. True when
/// that was pressed.
pub(crate) fn empty(ui: &mut Ui, icon: Icon, words: &str, button: Option<&str>) -> bool {
    ui.vertical_centered(|ui| {
        ui.add_space(28.0);
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(36.0), Sense::hover());
        icon.size(32.0)
            .paint(ui.painter(), rect.center(), theme::TEXT_FAINT);
        ui.weak(words);
        ui.add_space(4.0);
        button.is_some_and(|button| ui.button(button).clicked())
    })
    .inner
}

// What floats ---------------------------------------------------------------------------------

/// A menu under `button`, opened by it and closed by a click.
pub(crate) fn menu<R>(button: &Response, rows: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    let menu = Popup::menu(button).gap(4.0).width(220.0);
    menu.show(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        rows(ui)
    })
    .map(|shown| shown.inner)
}

/// A row of a menu: an icon, words, and a quiet note at the right such as a shortcut.
pub(crate) fn menu_row(ui: &mut Ui, icon: Icon, words: &str, note: &str) -> Response {
    let note = RichText::new(note).small().color(theme::TEXT_MUTED);
    let row = Button::selectable(false, (icon, words))
        .truncate()
        .right_text(note)
        .gap(10.0)
        .min_size(vec2(ui.available_width(), 32.0));
    let row = ui.add(row);
    row.widget_info(|| WidgetInfo::labeled(Role::MenuItem, ui.is_enabled(), words));
    row
}

/// A row of a list the arrow keys walk through. `on`: they are on this one. The note at the right
/// gives way to the words; cut short, it is whole in a tooltip.
pub(crate) fn pick_row(ui: &mut Ui, icon: Icon, words: &str, note: &str, on: bool) -> Response {
    let width = ui.available_width();
    let font = TextStyle::Button.resolve(ui.style());
    let taken = ui
        .painter()
        .layout_no_wrap(words.to_owned(), font, theme::TEXT)
        .size()
        .x;
    let row = Button::selectable(on, (icon, words))
        .truncate()
        .gap(10.0)
        .min_size(vec2(width, 32.0));
    let row = ui.add(row);
    row.widget_info(|| WidgetInfo::labeled(Role::MenuItem, ui.is_enabled(), words));
    let mut place = row.rect.shrink2(vec2(12.0, 0.0));
    place.min.x += taken + 46.0;
    let small = RichText::new(note).small();
    if note.is_empty() {
        row
    } else if place.width() < 40.0 || line(ui, place, small, theme::TEXT_MUTED, Align::Max) {
        row.on_hover_text(note)
    } else {
        row
    }
}

/// A small panel under `button` while `open`. The caller flips that when the button is clicked;
/// a click elsewhere or Escape closes it, and using what is in it does not.
pub(crate) fn popover<R>(
    button: &Response,
    open: &mut bool,
    width: f32,
    body: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    popover_at(button, open, width, egui::RectAlign::BOTTOM_START, body)
}

/// A [`popover`] over `button`, for one at the lower edge of what it belongs to.
pub(crate) fn popover_up<R>(
    button: &Response,
    open: &mut bool,
    width: f32,
    body: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    popover_at(button, open, width, egui::RectAlign::TOP_END, body)
}

fn popover_at<R>(
    button: &Response,
    open: &mut bool,
    width: f32,
    align: egui::RectAlign,
    body: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    // A choice in a menu inside it is not a click elsewhere.
    let close = if Popup::is_any_open(&button.ctx) {
        PopupCloseBehavior::IgnoreClicks
    } else {
        PopupCloseBehavior::CloseOnClickOutside
    };
    let style = button.ctx.global_style();
    Popup::from_response(button)
        .open_bool(open)
        .close_behavior(close)
        .align(align)
        .gap(6.0)
        .frame(egui::Frame::popup(&style).inner_margin(14))
        .show(|ui| {
            ui.set_width(width);
            body(ui)
        })
        .map(|shown| shown.inner)
}

/// The long part of a popover: as tall as what it holds, up to `most` or the window, then it
/// scrolls.
pub(crate) fn scroll<R>(ui: &mut Ui, id: &str, most: f32, body: impl FnOnce(&mut Ui) -> R) -> R {
    let most = most.min(ui.ctx().content_rect().height() - 130.0);
    egui::ScrollArea::vertical()
        .id_salt(id)
        .max_height(most)
        // Or it would keep the height it had when it was opened.
        .min_scrolled_height(most)
        .show(ui, body)
        .inner
}

/// A window over the editor with a layout of its own. [`dialog`] is one with a title.
pub(crate) fn modal(ctx: &egui::Context, id: &str) -> egui::Modal {
    let frame = egui::Frame::popup(&ctx.global_style()).inner_margin(18);
    egui::Modal::new(Id::unique(id)).frame(frame)
}

pub(crate) struct Dialog<R> {
    pub inner: R,
    /// Escape, its cross, or a click beside it.
    pub close: bool,
}

/// A window over the editor: a title, what `body` adds, and [`buttons`] last.
pub(crate) fn dialog<R>(
    ctx: &egui::Context,
    title: &str,
    width: f32,
    body: impl FnOnce(&mut Ui) -> R,
) -> Dialog<R> {
    let window = ctx.content_rect().shrink(20.0);
    let modal = modal(ctx, title).show(ctx, |ui| {
        ui.set_width(width.min(window.width() - 36.0));
        ui.set_max_height(window.height() - 36.0);
        let close = ui
            .allocate_ui_with_layout(
                vec2(ui.available_width(), 26.0),
                Layout::right_to_left(Align::Center),
                |ui| {
                    let close = ui.add(icon_button(Icon::X, "Close")).clicked();
                    let rest = ui.available_size_before_wrap();
                    let (rect, name) = ui.allocate_exact_size(rest, Sense::hover());
                    name.widget_info(|| WidgetInfo::labeled(Role::Label, true, title));
                    let words = RichText::new(title).text_style(theme::title());
                    line(ui, rect, words, theme::TEXT, Align::Min);
                    close
                },
            )
            .inner;
        ui.add_space(6.0);
        (body(ui), close)
    });
    let close = modal.should_close() || modal.inner.1;
    Dialog {
        inner: modal.inner.0,
        close,
    }
}

/// The buttons that end a dialog, at the right, added from the right: the one it is for first.
pub(crate) fn buttons<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.add_space(10.0);
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), ROW),
        Layout::right_to_left(Align::Center),
        add,
    )
    .inner
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Tone {
    Plain,
    Good,
    Warn,
    Bad,
}

impl Tone {
    fn sign(self) -> (Icon, Color32) {
        match self {
            Self::Plain => (Icon::INFO, theme::TEXT_MUTED),
            Self::Good => (Icon::CHECK_CIRCLE, theme::OK),
            Self::Warn => (Icon::WARNING, theme::WARN),
            Self::Bad => (Icon::WARNING_CIRCLE, theme::BAD),
        }
    }
}

/// A row of a list of checks: a sign, words that wrap, and at the right what can be done about them,
/// added from the right.
pub(crate) fn finding(ui: &mut Ui, tone: Tone, words: &str, buttons: impl FnOnce(&mut Ui)) {
    const LEAST: f32 = 26.0;
    let (icon, color) = tone.sign();
    let room = vec2(ui.available_width(), LEAST);
    ui.allocate_ui_with_layout(room, Layout::right_to_left(Align::Center), |ui| {
        buttons(ui);
        let rest = vec2(ui.available_width(), LEAST);
        ui.allocate_ui_with_layout(rest, Layout::left_to_right(Align::Center), |ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
            let icon = icon.filled(true);
            icon.paint(ui.painter(), rect.center(), color);
            ui.add(egui::Label::new(words).wrap().selectable(tone == Tone::Bad));
        });
    });
}

/// One sentence with what can be done about it, over everything else. The words wrap at `width`.
/// True when it was closed.
pub(crate) fn toast(
    ui: &mut Ui,
    tone: Tone,
    words: &str,
    width: f32,
    buttons: impl FnOnce(&mut Ui),
) -> bool {
    let mut close = false;
    lasting(ui, tone, words, width, |ui| {
        buttons(ui);
        let cross = icon_button(Icon::X.size(14.0), "Close");
        close = ui.add(cross).clicked();
    });
    close
}

/// A toast without a cross, for what stays until it is dealt with.
pub(crate) fn lasting(
    ui: &mut Ui,
    tone: Tone,
    words: &str,
    width: f32,
    buttons: impl FnOnce(&mut Ui),
) {
    let (icon, color) = tone.sign();
    let margin = egui::Margin {
        left: 12,
        right: 6,
        top: 6,
        bottom: 6,
    };
    let frame = egui::Frame::popup(ui.style()).inner_margin(margin);
    frame.show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
            let icon = icon.size(icons::TOOLBAR).filled(true);
            icon.paint(ui.painter(), rect.center(), color);
            let wrap = Some(TextWrapMode::Wrap);
            let galley = WidgetText::from(words).into_galley(ui, wrap, width, TextStyle::Body);
            let size = galley.size().max(vec2(0.0, 26.0));
            let (rect, sentence) = ui.allocate_exact_size(size, Sense::hover());
            sentence.widget_info(|| WidgetInfo::labeled(Role::Label, true, words));
            let at = Align2::LEFT_CENTER.align_size_within_rect(galley.size(), rect);
            ui.painter().galley(at.min, galley, theme::TEXT);
            buttons(ui);
        });
    });
}

/// How far something is, from 0 to 1, or that it is running when nobody can say.
pub(crate) fn progress(ui: &mut Ui, part: Option<f32>) -> Response {
    let size = vec2(ui.available_width(), 4.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    response.widget_info(|| {
        let mut info = WidgetInfo::new(Role::ProgressIndicator);
        info.value = part.map(f64::from);
        info
    });
    ui.painter().rect_filled(rect, 2, theme::BG_HOVER);
    let (from, to) = match part {
        Some(part) => (0.0, part.clamp(0.0, 1.0)),
        None if theme::still(ui.ctx()) => (0.3, 0.7),
        None => {
            // Twenty steps a second, not the display's rate, for as long as the work takes.
            ui.ctx().request_repaint_after_secs(0.05);
            let at = (ui.input(|i| i.time) / 1.6).fract() as f32 * 1.3 - 0.3;
            (at.max(0.0), (at + 0.3).min(1.0))
        }
    };
    let x = |part| egui::lerp(rect.x_range(), part);
    let done = Rect::from_x_y_ranges(x(from)..=x(to), rect.y_range());
    ui.painter().rect_filled(done, 2, theme::ACCENT);
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Stage, focused, key};
    use egui::{Event, Key, Modifiers};

    #[test]
    fn every_part_that_can_be_pressed_has_a_name() {
        let mut stage = Stage::new([1440.0, 900.0]);
        let mut sheet = crate::sheet::Sheet::new();
        stage.settle(|ui| sheet.show(ui));
        assert!(stage.parts.len() > 60);
        for part in &stage.parts {
            // The edges of a panel, to drag, are egui's and have no name.
            let edge = part.role == Role::Splitter;
            assert!(!part.focusable || edge || !part.name.is_empty(), "{part:?}");
        }
        // An icon is found by its name, not by the letter it is drawn with.
        assert_eq!(stage.part("Split").role, Role::Button);
        assert_eq!(stage.part("Export").role, Role::Button);
        assert!(!stage.part("Freeze").enabled);
    }

    #[test]
    fn a_slider_row_takes_a_typed_value_in_its_own_unit_and_resets_by_double_click() {
        let mut stage = Stage::new([300.0, 100.0]);
        let mut scale = 1.0_f64;
        let mut draw = |ui: &mut Ui| {
            slider_row(ui, "Scale", &mut scale, 0.1..=3.0, Unit::PERCENT, 1.0);
        };
        stage.settle(&mut draw);
        let number = stage.parts.iter().rev();
        let number = number.clone().find(|part| part.role == Role::SpinButton);
        let at = number.expect("the value").rect.center();
        stage.click_at(at, &mut draw);
        stage.frame(vec![Event::Text("150 %".into())], &mut draw);
        stage.frame(vec![key(Key::Enter, Modifiers::NONE)], &mut draw);
        stage.settle(&mut draw);
        let name = stage.part("Scale").rect;
        let _ = draw;
        assert!((scale - 1.5).abs() < 1e-9, "{scale}");

        let mut draw = |ui: &mut Ui| {
            slider_row(ui, "Scale", &mut scale, 0.1..=3.0, Unit::PERCENT, 1.0);
        };
        let label = pos2(20.0, name.center().y);
        stage.click_at(label, &mut draw);
        stage.click_at(label, &mut draw);
        let _ = draw;
        assert_eq!(scale, 1.0);
    }

    #[test]
    fn units_read_back_what_they_show() {
        for (unit, value, shown) in [
            (Unit::PERCENT, 0.73, "73%"),
            (Unit::DEGREES, -12.0, "-12°"),
            (Unit::DECIBELS, -0.01, "0.0 dB"),
            (Unit::new(1920.0, 0, " px"), 0.045, "86 px"),
        ] {
            assert_eq!(unit.show(value), shown);
            let back = unit.read(shown).unwrap();
            assert!((back - value).abs() <= unit.step(), "{shown}: {back}");
        }
        assert_eq!(Unit::TIMES.read("1,5"), Some(1.5));
        assert_eq!(Unit::TIMES.read("fast"), None);
    }

    /// What pressing a card did: tried, added.
    fn pressed(double: bool, plus: bool) -> (u32, u32) {
        let mut stage = Stage::new([120.0, 140.0]);
        let (mut tried, mut added) = (0, 0);
        let mut draw = |ui: &mut Ui| {
            let picked = Card::new("Hook").show(ui, |_, _| {});
            tried += u32::from(picked.card.clicked());
            added += u32::from(picked.add);
        };
        stage.settle(&mut draw);
        let middle = stage.part("Hook").rect.center();
        if plus {
            stage.frame(vec![Event::PointerMoved(middle)], &mut draw);
            stage.frame(vec![], &mut draw);
            stage.click("Add Hook", &mut draw);
        } else {
            stage.click_at(middle, &mut draw);
            if double {
                stage.click_at(middle, &mut draw);
            }
        }
        (tried, added)
    }

    #[test]
    fn a_card_is_tried_by_a_click_and_added_by_its_plus_or_a_double_click() {
        assert_eq!(pressed(false, false), (1, 0));
        assert_eq!(pressed(true, false), (2, 1));
        assert_eq!(pressed(false, true), (0, 1));
    }

    #[test]
    fn a_long_gallery_builds_only_the_cards_in_sight_and_scrolls_to_one() {
        let mut stage = Stage::new([320.0, 300.0]);
        let mut built = vec![];
        let mut reveal = None;
        for wanted in [None, Some(500), None, None] {
            reveal = wanted.or(reveal.take());
            built.clear();
            stage.frame(vec![], |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    card_grid(ui, 900, 1.0, wanted, |_, index| built.push(index));
                });
            });
            assert!((6..40).contains(&built.len()), "{built:?}");
        }
        assert!(built.contains(&500), "{built:?}");
    }

    #[test]
    fn tab_goes_on_through_a_long_gallery_and_keeps_what_it_reaches_in_sight() {
        let mut stage = Stage::new([320.0, 300.0]);
        let mut draw = |ui: &mut Ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                card_grid(ui, 60, 1.0, None, |ui, index| {
                    let _ = ui.button(format!("Card {index}"));
                });
            });
        };
        let on = (0..45).map(|card| (card, Modifiers::NONE));
        let back = (14..44).rev().map(|card| (card, Modifiers::SHIFT));
        let seen = Rect::from_min_size(pos2(0.0, 0.0), vec2(320.0, 300.0));
        for (card, modifiers) in on.chain(back) {
            stage.frame(vec![key(Key::Tab, modifiers)], &mut draw);
            stage.settle(&mut draw);
            stage.settle(&mut draw);
            let name = focused(&stage.ctx, &stage.parts);
            assert_eq!(name, Some(format!("Card {card}")), "{modifiers:?}");
            assert!(seen.contains_rect(stage.part(&name.unwrap()).rect));
        }
    }

    #[test]
    fn choosing_in_a_popover_keeps_it_open_and_a_click_elsewhere_closes_it() {
        let mut stage = Stage::new([400.0, 400.0]);
        let (mut open, mut font) = (false, 0);
        let mut draw = |ui: &mut Ui| {
            let button = ui.button("Settings");
            if button.clicked() {
                open = !open;
            }
            popover(&button, &mut open, 200.0, |ui| {
                choice_row(ui, "Font", &mut font, &[(0, "Inter"), (1, "Anton")]);
            });
        };
        stage.settle(&mut draw);
        stage.click("Settings", &mut draw);
        stage.click("Font", &mut draw);
        stage.settle(&mut draw);
        stage.click("Anton", &mut draw);
        stage.settle(&mut draw);
        assert!(stage.parts.iter().any(|part| part.name == "Font"));
        stage.click_at(pos2(390.0, 390.0), &mut draw);
        let _ = draw;
        assert_eq!((open, font), (false, 1));
    }
}
