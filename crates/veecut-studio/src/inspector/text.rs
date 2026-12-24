//! A title: its words and letters, how they are dressed, and where they stand. Also the fonts
//! there are, each in its own letters.
use super::*;
use pictures::Pictures;

/// The words, and everything about the letters.
pub(super) fn words_form(
    ui: &mut Ui,
    state: &mut Inspector,
    scene: &Scene,
    kind: TrackKind,
    item: &mut Item,
) -> bool {
    let ItemBody::Text(text) = &mut item.body else {
        return false;
    };
    let mut changed = false;
    if !state.many {
        changed |= draft_widget(ui, &mut text.text, |ui, words| {
            ui.add(
                TextEdit::multiline(words)
                    .desired_rows(3)
                    .desired_width(f32::INFINITY)
                    .hint_text("*Accent* a word with asterisks"),
            )
            .accessible_name("Words")
        });
        ui.add_space(4.0);
    }
    let used = letters(text);
    changed |= kit::row(ui, "Font", |ui| {
        let mut font = used.font.clone();
        let picked = font_menu(ui, state, scene, &mut font);
        if picked {
            text.style.font = Some(font);
        }
        picked
    });
    let mut ink = used.color;
    if color(ui, "Color", &mut ink) {
        text.style.color = Some(ink);
        changed = true;
    }
    // A meter is only bars.
    if text.preset != TextPreset::Meter {
        let mut stroke = used.stroke;
        if slider(ui, "Outline", &mut stroke, 0.0..=0.3, Unit::PERCENT, 0.0) {
            text.style.stroke = Some(stroke);
            dress_plain(text);
            changed = true;
        }
    }
    if state.many {
        // Their words and places are their own, their size is not.
        let height = scene.project.canvas.height as f32;
        let mut size = Graphics::text_size(text, &scene.project.canvas);
        if size_slider(ui, "Size", &mut size, size::LETTERS, height) {
            text.style.size = Some(size);
            changed = true;
        }
    }
    let letters = |ui: &mut Ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        let mut changed = false;
        let caps = used.uppercase;
        if ui
            .add(kit::tool(Icon::TEXT_AA, "Capitals").on(caps))
            .clicked()
        {
            text.style.uppercase = Some(!caps);
            changed = true;
        }
        let bold = used.weight >= 700;
        if ui.add(kit::tool(Icon::TEXT_B, "Bold").on(bold)).clicked() {
            text.style.weight = Some(if bold { 400 } else { 800 });
            changed = true;
        }
        kit::divider(ui);
        for (icon, name, side) in [
            (Icon::TEXT_ALIGN_RIGHT, "Align right", Align::Right),
            (Icon::TEXT_ALIGN_CENTER, "Align center", Align::Center),
            (Icon::TEXT_ALIGN_LEFT, "Align left", Align::Left),
        ] {
            let on = used.align == side;
            if ui.add(kit::tool(icon, name).on(on)).clicked() && !on {
                text.style.align = Some(side);
                changed = true;
            }
        }
        changed
    };
    let room = ui.available_width();
    changed |= if room < 190.0 {
        // Large text in a small window: the icons say it without their name.
        let layout = egui::Layout::right_to_left(egui::Align::Center);
        ui.allocate_ui_with_layout(egui::vec2(room, 28.0), layout, letters)
            .inner
    } else {
        kit::row(ui, "Letters", letters)
    };
    let mut spacing = text.style.tracking.unwrap_or(0.0);
    if slider(ui, "Spacing", &mut spacing, -0.1..=0.5, Unit::PERCENT, 0.0) {
        text.style.tracking = (spacing != 0.0).then_some(spacing);
        changed = true;
    }
    if state.many {
        return changed;
    }
    ui.add_space(4.0);
    changed |= size::form(ui, state, scene, kind, item);
    changed | spots(ui, scene, kind, item)
}

/// Plain letters show an outline and a background only once their shadow is spoken of.
fn dress_plain(text: &mut Text) {
    let s = &mut text.style;
    if text.preset == TextPreset::Plain && (s.stroke.is_some() || s.background.is_some()) {
        s.shadow.get_or_insert(false);
    }
}

/// Nine places to put a title with one click, all clear of what phone apps cover.
fn spots(ui: &mut Ui, scene: &Scene, kind: TrackKind, item: &mut Item) -> bool {
    let Some(place) = scene.place(kind, item) else {
        return false;
    };
    let safe = veecut_engine::graphics::safe_area(&scene.project.canvas);
    let across = |step: f32| {
        let half = (place.width / 2.0).min(safe.w / 2.0);
        egui::lerp(safe.x + half..=safe.x + safe.w - half, step)
    };
    let down = |step: f32| {
        let half = (place.height / 2.0).min(safe.h / 2.0);
        egui::lerp(safe.y + half..=safe.y + safe.h - half, step)
    };
    let canvas = &scene.project.canvas;
    let wide = ui.available_width().min(150.0);
    let tall = (wide * canvas.height as f32 / canvas.width as f32).clamp(64.0, 92.0);
    let mut to = None;
    ui.horizontal(|ui| {
        ui.add_space((ui.available_width() - wide) / 2.0);
        let size = egui::vec2(wide, tall);
        let (grid, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        ui.painter().rect_filled(grid, 7, theme::BG_RAISED);
        for (row, high) in ["Top", "Middle", "Bottom"].into_iter().enumerate() {
            for (column, side) in ["left", "center", "right"].into_iter().enumerate() {
                let cell = egui::vec2(wide, tall) / 3.0;
                let at = grid.min + cell * egui::vec2(column as f32, row as f32);
                let cell = egui::Rect::from_min_size(at, cell);
                let name = format!("{high} {side}");
                let dot = ui.interact(cell, ui.make_persistent_id(&name), egui::Sense::click());
                dot.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), &name)
                });
                let spot = Point::new(across(column as f32 / 2.0), down(row as f32 / 2.0));
                let here = (spot.x - place.center.x).abs() < 0.02
                    && (spot.y - place.center.y).abs() < 0.02;
                let (radius, ink) = if here {
                    (5.0, theme::ACCENT)
                } else if dot.hovered() || dot.has_focus() {
                    (5.0, theme::TEXT)
                } else {
                    (3.0, theme::TEXT_MUTED)
                };
                ui.painter().circle_filled(cell.center(), radius, ink);
                kit::ring(ui, &dot, cell.shrink(2.0), 5);
                if dot.on_hover_text(&name).clicked() {
                    to = Some(spot);
                }
            }
        }
    });
    let Some(to) = to else { return false };
    let by = Change::Move(to.x - place.center.x, to.y - place.center.y);
    *item = scene.changed(kind, item, by);
    true
}

/// What the letters are now: the title's own choice, or else that of its preset.
struct Letters {
    font: String,
    color: Color,
    stroke: f32,
    uppercase: bool,
    weight: u16,
    align: Align,
}

fn letters(text: &Text) -> Letters {
    let usual = preset(text.preset);
    Letters {
        font: text.style.font.clone().unwrap_or(usual.font),
        color: text.style.color.unwrap_or(usual.color),
        stroke: text.style.stroke.unwrap_or(usual.stroke),
        uppercase: text.style.uppercase.unwrap_or(usual.uppercase),
        weight: text.style.weight.unwrap_or(usual.weight),
        align: text.style.align.unwrap_or(usual.align),
    }
}

fn preset(preset: TextPreset) -> Letters {
    let style = Graphics::preset_style(preset);
    Letters {
        font: style.font.unwrap_or_default(),
        color: style.color.unwrap_or(Color::WHITE),
        stroke: style.stroke.unwrap_or_default(),
        uppercase: style.uppercase.unwrap_or_default(),
        weight: style.weight.unwrap_or(400),
        align: style.align.unwrap_or_default(),
    }
}

/// How the words are dressed: ready styles, then what only some of them have. The colour of the
/// letters and their outline are with the words.
pub(super) fn style_form(
    ui: &mut Ui,
    state: &mut Inspector,
    scene: &Scene,
    text: &mut Text,
) -> bool {
    let mut changed = section(ui, "Styles", true, |ui| cards(ui, state, scene, text));
    let mut reset = false;
    let again = |ui: &mut Ui| {
        let icon = Icon::ARROW_COUNTER_CLOCKWISE;
        reset = ui.add(kit::icon_button(icon, "Reset")).clicked();
    };
    let usual = Graphics::preset_style(text.preset);
    let kind = text.preset;
    let s = &mut text.style;
    let own = kit::section(ui, "More", true, again, |ui| {
        let mut changed = false;
        let mut accent = s.accent.or(usual.accent).unwrap_or(Color::YELLOW);
        if color(ui, "Accent", &mut accent) {
            s.accent = Some(accent);
            changed = true;
        }
        // A meter is only bars, and a marker has its band for a background.
        if kind == TextPreset::Meter {
            return changed;
        }
        let mut shadow = s.shadow.or(usual.shadow).unwrap_or(false);
        if toggle(ui, "Shadow", &mut shadow) {
            s.shadow = (Some(shadow) != usual.shadow).then_some(shadow);
            changed = true;
        }
        if !matches!(kind, TextPreset::Marker) {
            changed |= background(ui, &mut s.background, usual.background);
        }
        changed
    });
    changed |= own == Some(true);
    if reset && *s != kind.new_style() {
        *s = kind.new_style();
        changed = true;
    }
    dress_plain(text);
    changed
}

fn background(ui: &mut Ui, own: &mut Option<Color>, usual: Option<Color>) -> bool {
    let shown = own.or(usual).filter(|color| color.a > 0);
    let mut on = shown.is_some();
    let mut changed = toggle(ui, "Background", &mut on);
    if changed {
        *own = match (on, usual) {
            (true, Some(_)) | (false, None) => None,
            (true, None) => Some(Color::BLACK.with_alpha(180)),
            // The preset has one; a clear one stands in for none.
            (false, Some(color)) => Some(color.with_alpha(0)),
        };
    } else if let Some(mut shade) = shown {
        changed |= ui
            .push_id("background", |ui| color(ui, "Fill", &mut shade))
            .inner;
        let mut solid = f32::from(shade.a) / 255.0;
        changed |= slider(ui, "Solid", &mut solid, 0.1..=1.0, Unit::PERCENT, 0.7);
        if changed {
            *own = Some(shade.with_alpha((solid * 255.0).round() as u8));
        }
    }
    changed
}

/// The ready styles, each drawn with the person's own first words.
fn cards(ui: &mut Ui, state: &mut Inspector, scene: &Scene, text: &mut Text) -> bool {
    let own = sample_words(&text.text);
    let mut chosen = None;
    let all = TextPreset::ALL;
    // Edits from before name tags lost their box still have it, which is not what the card shows.
    let old = text.style.background.is_none() && text.preset.new_style().background.is_some();
    let now = (!old).then_some(text.preset);
    kit::tiles(ui, all.len(), |ui, index| {
        let preset = all[index];
        // A meter shows how much, not words.
        let words = if preset == TextPreset::Meter {
            "70"
        } else {
            &own
        };
        let strip = preset_card(&mut state.pictures, scene, preset, words);
        let card = kit::Card::new(preset.label())
            .selected(now == Some(preset))
            .without_plus();
        let card = card.show(ui, |ui, rect| {
            if let Some(strip) = strip {
                strip.paint(ui, rect, false);
            }
        });
        if card.card.clicked() {
            chosen = Some(preset);
        }
    });
    if let Some(preset) = chosen.filter(|preset| now != Some(*preset)) {
        text.preset = preset;
        // The look of the style, not of the one before it. The font stays when it was chosen.
        text.style = TextStyle {
            font: text.style.font.take(),
            ..preset.new_style()
        };
        return true;
    }
    false
}

/// The first one or two words, as many as a card has room for.
fn sample_words(text: &str) -> String {
    let mut words = String::new();
    for word in text.split_whitespace() {
        if !words.is_empty() && words.len() + word.len() > 9 {
            break;
        }
        if !words.is_empty() {
            words.push(' ');
        }
        words.extend(word.chars().filter(|c| *c != '*').take(10));
    }
    if words.is_empty() {
        "Text".into()
    } else {
        words
    }
}

/// The size of a card's picture, twice what is on screen.
const CARD: (u32, u32) = (132, 108);

fn preset_card(
    pictures: &mut Pictures,
    scene: &Scene,
    preset: TextPreset,
    words: &str,
) -> Option<pictures::Strip> {
    let text = Text {
        text: words.to_owned(),
        preset,
        position: Some(Point::CENTER),
        style: TextStyle {
            // Letters as large on every card, whatever the style's usual size is.
            size: (preset != TextPreset::Meter).then_some(0.24),
            ..preset.new_style()
        },
        anim_in: Anim::None,
        anim_out: Anim::None,
        ..Text::default()
    };
    let project = blank(CARD);
    pictures.letters(
        scene.project,
        scene.dir,
        ("preset", preset.label(), words),
        CARD,
        move |graphics, picture| {
            let item = Item::new("card", 0.0, 10.0, ItemBody::Text(text));
            if let ItemBody::Text(text) = &item.body {
                graphics.draw_text_item(picture, &project, &item, text, 6.0, None);
            }
        },
    )
}

/// An empty project the size of a card.
pub(super) fn blank((width, height): (u32, u32)) -> Project {
    Project::new("card", VideoKind::default(), Canvas::new(width, height))
}

/// Where a title is drawn, as its `position`. See [`Graphics::text_position`].
pub(crate) fn text_position(
    project: &Project,
    dir: &Path,
    item: &Item,
    [width, height]: [u32; 2],
) -> Option<Point> {
    with_typography(project, dir, |fonts| {
        fonts
            .graphics
            .text_position(&project.canvas, item, (width, height))
    })
}

pub(super) struct Typography {
    dir: PathBuf,
    fonts: Vec<String>,
    pub graphics: Graphics,
    pub families: Vec<String>,
}

thread_local! {
    // ponytail: one loaded font set per UI thread; cache more only if Studio opens multiple projects.
    static TYPOGRAPHY: RefCell<Option<Typography>> = const { RefCell::new(None) };
}

pub(super) fn with_typography<R>(
    project: &Project,
    dir: &Path,
    f: impl FnOnce(&mut Typography) -> R,
) -> R {
    TYPOGRAPHY.with_borrow_mut(|cached| {
        if !cached
            .as_ref()
            .is_some_and(|t| t.dir == dir && t.fonts == project.fonts)
        {
            let mut graphics = Graphics::new();
            graphics.load_project_fonts(project, dir);
            let families = graphics.font_families();
            *cached = Some(Typography {
                dir: dir.to_owned(),
                fonts: project.fonts.clone(),
                graphics,
                families,
            });
        }
        f(cached.as_mut().expect("typography initialized"))
    })
}

/// The fonts that come with VeeCut, which look the same on every computer.
const OURS: [&str; 13] = [
    "Montserrat",
    "Anton",
    "Bebas Neue",
    "Poppins",
    "Archivo Black",
    "Inter",
    "DM Sans",
    "Plus Jakarta Sans",
    "Playfair Display",
    "Bodoni Moda",
    "Abril Fatface",
    "Kaushan Script",
    "Press Start 2P",
];

/// The font in use, and under it all there are, each written in itself. Only the rows in sight
/// are drawn, so hundreds of fonts on a computer cost nothing.
pub(super) fn font_menu(
    ui: &mut Ui,
    state: &mut Inspector,
    scene: &Scene,
    font: &mut String,
) -> bool {
    let button = egui::Button::new((font.as_str(), Icon::CARET_DOWN.size(12.0))).truncate();
    let width = ui.available_width();
    let button = ui.add_sized(egui::vec2(width, 28.0), button);
    button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, "Choose font"));
    let mut open = state.fonts_open == Some(button.id);
    if button.clicked() {
        open = !open;
        state.fonts_open = open.then_some(button.id);
        state.font_query.clear();
    }
    let mut chosen = None;
    kit::popover(&button, &mut open, 240.0, |ui| {
        let id = Id::unique("font search");
        kit::search(ui, id, &mut state.font_query, "Search fonts");
        ui.add_space(4.0);
        let query = state.font_query.to_lowercase();
        let families = with_typography(scene.project, scene.dir, |fonts| {
            let ours = OURS.iter().map(|name| (*name).to_owned());
            let others = fonts.families.iter().filter(|name| {
                // Fonts of the system's own menus and symbols start with a dot.
                !OURS.contains(&name.as_str()) && !name.starts_with('.')
            });
            let all = ours.chain(others.cloned());
            all.filter(|name| name.to_lowercase().contains(&query))
                .collect::<Vec<_>>()
        });
        if families.is_empty() {
            ui.weak("No font is called that");
        }
        const ROW: f32 = 30.0;
        egui::ScrollArea::vertical()
            .max_height(300.0)
            .auto_shrink([false, true])
            .show_rows(ui, ROW - 3.0, families.len(), |ui, rows| {
                ui.spacing_mut().item_spacing.y = 3.0;
                for family in &families[rows] {
                    if row(ui, &mut state.pictures, scene, family, family == font) {
                        chosen = Some(family.clone());
                    }
                }
            });
    });
    if state.fonts_open == Some(button.id) && (!open || chosen.is_some()) {
        state.fonts_open = None;
    }
    match chosen {
        Some(name) if name != *font => {
            *font = name;
            true
        }
        _ => false,
    }
}

fn row(ui: &mut Ui, pictures: &mut Pictures, scene: &Scene, family: &str, selected: bool) -> bool {
    let size = egui::vec2(ui.available_width(), 27.0);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::ListBoxOption, true, selected, family)
    });
    if selected || response.hovered() || response.has_focus() {
        ui.painter().rect_filled(rect, 5, theme::BG_HOVER);
    }
    let room = rect.shrink2(egui::vec2(8.0, 0.0));
    let name = family.to_owned();
    let drawn = pictures.letters(
        scene.project,
        scene.dir,
        ("font", family),
        FONT_ROW,
        move |graphics, picture| {
            let project = blank(FONT_ROW);
            let text = Text {
                text: name.clone(),
                preset: TextPreset::Plain,
                position: Some(Point::CENTER),
                style: TextStyle {
                    font: Some(name),
                    size: Some(0.5),
                    ..TextStyle::default()
                },
                anim_in: Anim::None,
                anim_out: Anim::None,
                ..Text::default()
            };
            let item = Item::new("font", 0.0, 1.0, ItemBody::Text(text));
            if let ItemBody::Text(text) = &item.body {
                graphics.draw_text_item(picture, &project, &item, text, 0.5, None);
            }
            // From the left edge, as names in a list stand.
            let inked = |x: &u32| (0..picture.height()).any(|y| picture.get_pixel(*x, y)[3] > 0);
            let left = (0..picture.width()).find(inked).unwrap_or(0);
            for row in picture.rows_mut() {
                let mut pixels: Vec<_> = row.map(|pixel| &mut *pixel).collect();
                for x in 0..pixels.len() {
                    let from = pixels.get(x + left as usize).map(|pixel| **pixel);
                    *pixels[x] = from.unwrap_or(image::Rgba([0; 4]));
                }
            }
        },
    );
    match drawn {
        Some(strip) => {
            let height = room.height();
            let wide = height * FONT_ROW.0 as f32 / FONT_ROW.1 as f32;
            let place = egui::Rect::from_min_size(room.min, egui::vec2(wide, height));
            let whole = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
            strip.view(
                &ui.new_child(egui::UiBuilder::new().max_rect(rect)),
                place,
                whole,
            );
        }
        None => {
            kit::line(ui, room, family, theme::TEXT, egui::Align::Min);
        }
    }
    response.clicked()
}

const FONT_ROW: (u32, u32) = (448, 54);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_has_room_for_its_words() {
        assert_eq!(sample_words("Wait for it to happen"), "Wait for");
        assert_eq!(sample_words("*Pinakamagandang* araw"), "Pinakamaga");
        assert_eq!(sample_words("  "), "Text");
    }
}
