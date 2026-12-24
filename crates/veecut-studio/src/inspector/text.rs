//! A title: its words, its preset, what differs from the preset, its place and how it comes and
//! goes. Also the fonts there are.
use super::*;
use egui::text::{CCursor, CCursorRange};

pub(super) fn form(ui: &mut Ui, project: &Project, dir: &Path, id: &str, t: &mut Text) -> bool {
    let edit = ui.data_mut(|data| data.remove_temp::<String>(Id::unique(EDIT_WORDS)));
    let edit = edit.is_some_and(|wanted| wanted == id);
    let mut ch = draft_widget(ui, &mut t.text, |ui, text| {
        let mut words = TextEdit::multiline(text)
            .desired_rows(3)
            .desired_width(f32::INFINITY)
            .hint_text("*Accent* a word with asterisks")
            .show(ui);
        let field = words.response.response;
        if edit {
            field.request_focus();
            field.scroll_to_me(None);
            // What is typed first takes the place of the old words.
            let all = words.galley.end();
            let all = CCursorRange::two(CCursor::new(0), all);
            words.state.cursor.set_char_range(Some(all));
            words.state.store(ui.ctx(), field.id);
        }
        field
    });
    let presets = TextPreset::ALL.iter().copied();
    ch |= pick(ui, "Preset", &mut t.preset, presets, TextPreset::label);
    ch |= with_typography(project, dir, |fonts| {
        style(
            ui,
            &mut t.style,
            &fonts.families,
            project.canvas.height as f32,
        )
    });
    ch |= section(ui, "Place and motion", true, |ui| {
        let anims = || Anim::ALL.iter().copied();
        let mut ch = pick(ui, "Comes in", &mut t.anim_in, anims(), Anim::label);
        ch |= pick(ui, "Goes out", &mut t.anim_out, anims(), Anim::label);
        ch |= optional_rows(ui, "Own place", &mut t.position, Point::CENTER, point);
        ch
    });
    ch
}

/// What differs from the preset. A switch that is off leaves it to the preset.
fn style(ui: &mut Ui, s: &mut TextStyle, families: &[String], height: f32) -> bool {
    let mut reset = false;
    let again = |ui: &mut Ui| {
        let icon = Icon::ARROW_COUNTER_CLOCKWISE;
        reset = ui.add(kit::icon_button(icon, "Reset")).clicked();
    };
    let changed = kit::section(ui, "Style", true, again, |ui| {
        let font = "Montserrat".to_string();
        let mut ch = optional(ui, "Font", &mut s.font, font, |ui, font| {
            font_menu(ui, font, families)
        });
        ch |= optional(ui, "Size", &mut s.size, 0.05, |ui, size| {
            number(ui, size, 0.005..=0.5, 0.0005, pixels(height))
        });
        ch |= optional(ui, "Color", &mut s.color, Color::WHITE, color_button);
        ch |= optional(ui, "Accent", &mut s.accent, Color::YELLOW, color_button);
        let shade = Color::BLACK.with_alpha(160);
        ch |= optional(ui, "Background", &mut s.background, shade, color_button);
        ch |= optional(ui, "Outline", &mut s.stroke, 0.1, |ui, stroke| {
            number(ui, stroke, 0.0..=1.0, 0.005, Unit::PERCENT)
        });
        let cases = [None, Some(true), Some(false)];
        ch |= pick(ui, "Capitals", &mut s.uppercase, cases, |on| match on {
            None => "Preset",
            Some(true) => "On",
            Some(false) => "Off",
        });
        let sides = [
            None,
            Some(Align::Left),
            Some(Align::Center),
            Some(Align::Right),
        ];
        ch |= pick(ui, "Align", &mut s.align, sides, |side| match side {
            None => "Preset",
            Some(Align::Left) => "Left",
            Some(Align::Center) => "Center",
            Some(Align::Right) => "Right",
        });
        ch
    });
    if reset && *s != TextStyle::default() {
        *s = TextStyle::default();
        return true;
    }
    changed.unwrap_or(false)
}

const EDIT_WORDS: &str = "edit-words";

/// Selects the words of title `id` to type over when the inspector next shows it.
pub(crate) fn edit_words(ctx: &egui::Context, id: &str) {
    ctx.data_mut(|data| data.insert_temp(Id::unique(EDIT_WORDS), id.to_owned()));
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

/// The fonts there are, in the room that is left.
pub(super) fn font_menu(ui: &mut Ui, selected: &mut String, families: &[String]) -> bool {
    egui::ComboBox::from_id_salt("font")
        .icon(kit::caret)
        .width(ui.available_width())
        .truncate()
        .selected_text(selected.as_str())
        .show_ui(ui, |ui| {
            for family in families {
                if ui
                    .selectable_label(selected.eq_ignore_ascii_case(family), family)
                    .clicked()
                    && !selected.eq_ignore_ascii_case(family)
                {
                    selected.clone_from(family);
                    return true;
                }
            }
            false
        })
        .inner
        .unwrap_or(false)
}
