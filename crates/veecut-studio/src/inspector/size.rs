//! Size and place: how large, how far turned and how clear a thing is, and where it stands. The
//! handles on the picture change the same values.
use super::*;

/// What a slider may do to the scale of the main picture, and to something over it.
const MAIN: RangeInclusive<f32> = 0.1..=4.0;
const OVER: RangeInclusive<f32> = 0.05..=2.0;
/// The height of letters, as a fraction of the picture's.
pub(super) const LETTERS: RangeInclusive<f32> = 0.01..=0.3;

pub(super) fn form(
    ui: &mut Ui,
    state: &mut Inspector,
    scene: &Scene,
    kind: TrackKind,
    item: &mut Item,
) -> bool {
    let before = item.clone();
    let here = keys::at_playhead(
        item.motion.as_ref(),
        item,
        scene.playhead,
        scene.project.canvas.fps,
    );
    let on_key = scene.keyed(item) && here.is_some();
    let inside = (item.start..=item.end()).contains(&scene.playhead);
    let (mut key, mut reset) = (false, false);
    let actions = |ui: &mut Ui| {
        let again = kit::icon_button(Icon::ARROW_COUNTER_CLOCKWISE, "Reset");
        reset = ui.add(again).clicked();
        let diamond = kit::icon_button(Icon::DIAMOND, "Keyframe").on(on_key);
        key = ui.add_enabled(inside, diamond).clicked();
    };
    kit::section(ui, "Size and place", true, actions, |ui| {
        sliders(ui, scene, kind, item);
        opacity(ui, scene, kind, item);
        if let Some(place) = scene.place(kind, item) {
            spot(ui, scene, kind, item, place);
            // A title has the grid of places instead.
            if !matches!(item.body, ItemBody::Text(_)) {
                align(ui, scene, kind, item, place);
            }
        }
    });
    if key {
        keys::toggle(state, scene, item);
    }
    if reset {
        state.keyed.remove(&item.id);
        item.motion = None;
        let sticker = stickers::is_sticker(scene.project, item);
        match &mut item.body {
            // Without a frame it fills the video, which no sticker does.
            ItemBody::Clip(clip) if sticker => {
                clip.frame = stickers::usual_frame(scene.project, clip);
                clip.opacity = 1.0;
            }
            ItemBody::Clip(clip) => (clip.frame, clip.opacity) = (None, 1.0),
            ItemBody::Text(text) => (text.position, text.style.size) = (None, None),
            // A shape has no other size than the one it was given.
            ItemBody::Shape(_) | ItemBody::Adjust(_) | ItemBody::Caption(_) => {}
        }
    }
    *item != before
}

pub(super) fn opacity(ui: &mut Ui, scene: &Scene, kind: TrackKind, item: &mut Item) -> bool {
    let mut opacity = scene.opacity(item);
    let changed = slider(ui, "Opacity", &mut opacity, 0.0..=1.0, Unit::PERCENT, 1.0);
    if changed {
        *item = scene.changed(kind, item, Change::Opacity(opacity));
    }
    changed
}

fn sliders(ui: &mut Ui, scene: &Scene, kind: TrackKind, item: &mut Item) {
    if let ItemBody::Text(text) = &item.body
        && text.preset == TextPreset::Mega
    {
        let mut auto = place::fits_itself(text);
        if toggle(ui, "Auto size", &mut auto) {
            let size = (!auto).then(|| scene.letters(kind, item, text));
            if let ItemBody::Text(text) = &mut item.body {
                text.style.size = size;
            }
        }
        if auto {
            turn(ui, scene, kind, item);
            return;
        }
    }
    let was = scene.scale(kind, item);
    let mut scale = was;
    let (name, range, unit, usual) = match &item.body {
        ItemBody::Text(text) => {
            let height = scene.project.canvas.height as f32;
            let preset = Text {
                preset: text.preset,
                ..Text::default()
            };
            let usual = Graphics::text_size(&preset, &scene.project.canvas);
            ("Size", LETTERS, pixels(height), usual)
        }
        _ if kind == TrackKind::Main => ("Scale", MAIN, Unit::PERCENT, 1.0),
        _ => ("Scale", OVER, Unit::PERCENT, 1.0),
    };
    if slider(ui, name, &mut scale, range, unit, usual) && was > 0.0 {
        *item = scene.changed(kind, item, Change::Scale(scale / was));
    }
    if !matches!(item.body, ItemBody::Adjust(_)) {
        turn(ui, scene, kind, item);
    }
}

fn turn(ui: &mut Ui, scene: &Scene, kind: TrackKind, item: &mut Item) {
    let mut turn = pose_at(item, scene.local(item)).rotate;
    if slider(ui, "Rotate", &mut turn, -180.0..=180.0, Unit::DEGREES, 0.0) {
        *item = scene.changed(kind, item, Change::Turn(turn));
    }
}

/// The middle in numbers, for when it has to be exact.
fn spot(ui: &mut Ui, scene: &Scene, kind: TrackKind, item: &mut Item, place: Place) {
    kit::row(ui, "Place", |ui| {
        let mut middle = place.center;
        let unit = Unit::PERCENT;
        let wide = ((ui.available_width() - ui.spacing().item_spacing.x) / 2.0).min(72.0);
        let changed = [("Y ", &mut middle.y), ("X ", &mut middle.x)]
            .map(|(name, value)| {
                draft_widget(ui, value, |ui, value| {
                    let number = DragValue::new(value)
                        .prefix(name)
                        .speed(0.002)
                        .custom_formatter(move |value, _| unit.show(value))
                        .custom_parser(move |words| unit.read(words));
                    ui.add_sized(egui::vec2(wide, 26.0), number)
                        .accessible_name(name.trim())
                })
            })
            .contains(&true);
        if changed {
            let by = (middle.x - place.center.x, middle.y - place.center.y);
            *item = scene.changed(kind, item, Change::Move(by.0, by.1));
        }
    });
}

/// Puts the box at an edge or in the middle. Words stay where phone apps do not cover them.
fn align(ui: &mut Ui, scene: &Scene, kind: TrackKind, item: &mut Item, place: Place) {
    let canvas = &scene.project.canvas;
    let size = egui::vec2(canvas.width as f32, canvas.height as f32);
    let corners = place.corners(egui::Rect::from_min_size(egui::Pos2::ZERO, size));
    let bounds = egui::Rect::from_points(&corners);
    let room = if matches!(item.body, ItemBody::Text(_)) {
        let safe = veecut_engine::graphics::safe_area(canvas);
        egui::Rect::from_min_size(egui::pos2(safe.x, safe.y), egui::vec2(safe.w, safe.h))
    } else {
        egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::splat(1.0))
    };
    let (min, max) = (bounds.min.to_vec2() / size, bounds.max.to_vec2() / size);
    let mut to = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = (ui.available_width() - 6.0 * 30.0) / 5.0;
        let (x, y) = (place.center.x, place.center.y);
        for (icon, name, dx, dy) in [
            (Icon::ALIGN_LEFT, "Left edge", room.min.x - min.x, 0.0),
            (Icon::ALIGN_CENTER_HORIZONTAL, "Center", 0.5 - x, 0.0),
            (Icon::ALIGN_RIGHT, "Right edge", room.max.x - max.x, 0.0),
            (Icon::ALIGN_TOP, "Top edge", 0.0, room.min.y - min.y),
            (Icon::ALIGN_CENTER_VERTICAL, "Middle", 0.0, 0.5 - y),
            (Icon::ALIGN_BOTTOM, "Bottom edge", 0.0, room.max.y - max.y),
        ] {
            if ui.add(kit::tool(icon, name)).clicked() {
                to = Some((dx, dy));
            }
        }
    });
    if let Some((dx, dy)) = to {
        *item = scene.changed(kind, item, Change::Move(dx, dy));
    }
}
