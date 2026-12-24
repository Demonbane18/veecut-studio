//! The project: its shape, what is behind the picture and its sound. Its colours are in the Looks
//! tab, whose rows are here too.
use super::*;
use crate::app::welcome::kinds;
use pictures::Footage;

pub(super) fn form(ui: &mut Ui, state: &mut Inspector, scene: &Scene, ops: &mut Vec<Op>) {
    let project = scene.project;
    head(ui, project.kind);
    let mut canvas = project.canvas.clone();
    let shapes = ["9:16", "16:9", "4:5", "1:1"];
    let now = canvas.aspect_name();
    let mut shape = shapes.into_iter().find(|shape| *shape == now).unwrap_or("");
    let mut ch = false;
    kit::row(ui, "Shape", |ui| {
        if kit::segments(ui, &mut shape, &shapes.map(|shape| (shape, shape)))
            && let Some(preset) = Canvas::from_aspect(shape)
        {
            canvas.width = preset.width;
            canvas.height = preset.height;
            ch = true;
        }
    });
    if ch {
        ops.push(set("/canvas", json!(canvas)));
    }
    if project.main().items.is_empty() {
        // Nothing shows behind a video that is not there, and nothing is heard.
        return;
    }
    let first = project.main_at(scene.playhead).map(|(_, item)| item);
    let own = first.and_then(|item| Footage::of(scene, item, item.clip()?));
    backdrop::form(ui, state, project, own, None, ops);
    sound::levels(ui, project, ops);
    section(ui, "Details", false, |ui| {
        let mut name = project.name.clone();
        let renamed = kit::row(ui, "Name", |ui| {
            draft_widget(ui, &mut name, |ui, name| {
                ui.add(TextEdit::singleline(name).desired_width(f32::INFINITY))
            })
        });
        if renamed {
            ops.push(set("/name", json!(name)));
        }
        let mut kind = project.kind;
        let name = |kind| kinds::about(kind).name;
        if pick(ui, "Kind", &mut kind, kinds::ORDER, name) {
            ops.push(set("/kind", json!(kind)));
        }
        sound::loudness(ui, project, ops);
        let mut canvas = project.canvas.clone();
        let pixels = Unit::new(1.0, 0, " px");
        let mut ch = drag(ui, "Width", &mut canvas.width, 16..=8192, 2.0, pixels);
        ch |= drag(ui, "Height", &mut canvas.height, 16..=8192, 2.0, pixels);
        if ch {
            canvas.width &= !1;
            canvas.height &= !1;
        }
        let rate = Unit::new(1.0, 2, " fps");
        ch |= drag(ui, "Frame rate", &mut canvas.fps, 1.0..=120.0, 0.1, rate);
        if ch {
            ops.push(set("/canvas", json!(canvas)));
        }
        false
    });
}

/// The picture of its kind from the start screen, with its name beside it.
fn head(ui: &mut Ui, kind: VideoKind) {
    let name = kinds::about(kind).name;
    let width = ui.available_width();
    let size = egui::vec2(width, (width * 0.27).round());
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, name));
    let tall = rect.height();
    let middle = egui::pos2(rect.right() - tall * 0.85, rect.center().y);
    kinds::paint_at(ui, rect, middle, kind);
    // In two lines where the card is narrow.
    let room = middle.x - tall * 0.65 - rect.left() - 14.0;
    let font = theme::semibold(15.0);
    let white = egui::Color32::WHITE;
    let name = ui.painter().layout(name.to_owned(), font, white, room);
    let at = egui::pos2(rect.left() + 14.0, rect.center().y - name.size().y / 2.0);
    ui.painter().galley(at, name, white);
    ui.add_space(6.0);
}

const LOOKS: &[LookPreset] = &[
    LookPreset::Natural,
    LookPreset::Warm,
    LookPreset::Cool,
    LookPreset::BlackWhite,
    LookPreset::TealOrange,
    LookPreset::Vivid,
    LookPreset::Matte,
];

fn look_label(look: LookPreset) -> &'static str {
    match look {
        LookPreset::Natural => "Natural",
        LookPreset::Warm => "Warm",
        LookPreset::Cool => "Cool",
        LookPreset::BlackWhite => "Black and white",
        LookPreset::TealOrange => "Teal and orange",
        LookPreset::Vivid => "Vivid",
        LookPreset::Matte => "Matte",
    }
}

/// The colour of the whole video.
pub(crate) fn adjust(ui: &mut Ui, project: &Project) -> Vec<Op> {
    let mut ops = Vec::new();
    ui.push_id("inspector_adjust", |ui| {
        let mut look = project.look.clone();
        let mut reset = false;
        let again = |ui: &mut Ui| {
            let icon = Icon::ARROW_COUNTER_CLOCKWISE;
            reset = ui.add(kit::icon_button(icon, "Reset")).clicked();
        };
        let changed = kit::section(ui, "Color", true, again, |ui| {
            let looks = LOOKS.iter().copied();
            let mut ch = pick(ui, "Preset", &mut look.preset, looks, look_label);
            for (name, value) in [
                ("Brightness", &mut look.brightness),
                ("Contrast", &mut look.contrast),
                ("Saturation", &mut look.saturation),
                ("Warmth", &mut look.temperature),
            ] {
                ch |= slider(ui, name, value, -1.0..=1.0, Unit::new(100.0, 0, ""), 0.0);
            }
            let percent = Unit::PERCENT;
            ch |= slider(ui, "Vignette", &mut look.vignette, 0.0..=1.0, percent, 0.0);
            ch
        });
        if reset && look != Look::default() {
            ops.push(set("/look", json!(Look::default())));
        } else if changed == Some(true) {
            ops.push(set("/look", json!(look)));
        }
    });
    finish_form(ui, ops)
}

/// How strong a filter is, for the Looks tab. A drag is one edit; `with` makes it.
pub(crate) fn strength(ui: &mut Ui, amount: f32, with: impl FnOnce(f32) -> Op) -> Vec<Op> {
    let mut next = amount;
    let changed = slider(ui, "Strength", &mut next, 0.0..=1.0, Unit::PERCENT, 1.0);
    let ops = changed.then(|| with(next)).into_iter().collect();
    finish_form(ui, ops)
}
