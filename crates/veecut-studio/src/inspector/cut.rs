//! Cutting a clip out: a person from what is behind them, a green screen, or a shape.
use super::*;

pub(super) fn form(
    ui: &mut Ui,
    state: &mut Inspector,
    scene: &Scene,
    kind: TrackKind,
    clip: &mut Clip,
) -> bool {
    section(
        ui,
        "Cut out",
        clip.mask.is_some() || clip.key.is_some(),
        |ui| {
            let mut changed = person(ui, state, scene, clip);
            let video = |asset: &Asset| asset.kind == AssetKind::Video;
            if kind == TrackKind::Main && scene.project.asset(&clip.asset).is_some_and(video) {
                let behind = egui::Button::new((Icon::TEXT_T, "Words behind them"));
                if ui.add_enabled(!state.cutting, behind).clicked() {
                    state.wish = Some(Wish::Behind);
                }
                ui.add_space(4.0);
            }
            let mut on = clip.key.is_some();
            if toggle(ui, "Green screen", &mut on) {
                clip.key = on.then(ColorKey::default);
                if on {
                    // The green of one studio is not that of another.
                    state.wish = Some(Wish::Dropper);
                }
                changed = true;
            }
            if let Some(key) = &mut clip.key {
                changed |= ui.push_id("key", |ui| screen(ui, state, key)).inner;
            }
            changed
        },
    )
}

fn person(ui: &mut Ui, state: &mut Inspector, scene: &Scene, clip: &mut Clip) -> bool {
    let has = clip.mask.is_some();
    let working = state.cutting;
    let note = if state.person_ready(ui.ctx()) {
        ""
    } else {
        "26 MB"
    };
    let mut chosen = None;
    kit::tiles(ui, 2, |ui, index| {
        let person = index == 1;
        let name = if person { "Person" } else { "None" };
        let card = kit::Card::new(name)
            .selected(person == has)
            .busy(person && working)
            .note(if person && !has { note } else { "" })
            .detail(if person && !note.is_empty() {
                "Downloads once, then works offline"
            } else {
                ""
            })
            .without_plus();
        let card = card.show(ui, |ui, rect| {
            if person {
                backdrop::icon(ui, rect, Icon::USER_FOCUS);
            } else {
                moves::nothing(ui, rect);
            }
        });
        if card.card.clicked() && person != has {
            chosen = Some(person);
        }
    });
    let mut changed = false;
    match chosen {
        Some(true) if !working => state.wish = Some(Wish::Person),
        Some(false) => {
            clip.mask = None;
            changed = true;
        }
        _ => {}
    }
    if let Some(mask) = &mut clip.mask {
        let height = scene.project.canvas.height as f32;
        changed |= size_slider(ui, "Outline", &mut mask.outline, 0.0..=0.05, height);
    }
    changed
}

fn screen(ui: &mut Ui, state: &mut Inspector, key: &mut ColorKey) -> bool {
    let mut changed = kit::row(ui, "Color", |ui| {
        let changed = color_button(ui, &mut key.color);
        let dropper = kit::icon_button(Icon::EYEDROPPER, "Pick from the picture");
        if ui.add(dropper).clicked() {
            state.wish = Some(Wish::Dropper);
        }
        changed
    });
    let usual = ColorKey::default();
    for (name, value, usual) in [
        ("Strength", &mut key.similarity, usual.similarity),
        ("Softness", &mut key.smooth, usual.smooth),
        ("Remove glow", &mut key.spill, usual.spill),
    ] {
        changed |= slider(ui, name, value, 0.0..=1.0, Unit::PERCENT, usual);
    }
    changed
}

/// Cuts the clip to a circle, a heart and so on.
pub(super) fn shape(ui: &mut Ui, project: &Project, kind: TrackKind, clip: &mut Clip) -> bool {
    let frame = crop::frame(project, kind, clip);
    section(ui, "Shape", clip.shape.is_some(), |ui| {
        let now = clip.shape.map(|shape| shape.kind);
        let all: Vec<Option<MaskShape>> = std::iter::once(None)
            .chain(MaskShape::ALL.iter().copied().map(Some))
            .collect();
        let mut chosen = None;
        kit::tiles(ui, all.len(), |ui, index| {
            let kind = all[index];
            let card = kit::Card::new(kind.map_or("None", MaskShape::label))
                .selected(kind == now)
                .without_plus();
            let card = card.show(ui, |ui, rect| match kind {
                None => moves::nothing(ui, rect),
                Some(kind) => outline(ui, rect, kind),
            });
            if card.card.clicked() {
                chosen = Some(kind);
            }
        });
        let mut changed = false;
        if let Some(kind) = chosen.filter(|kind| *kind != now) {
            clip.shape = kind.map(|kind| {
                let (width, height) = even(kind, frame);
                ShapeMask {
                    kind,
                    width,
                    height,
                    ..clip.shape.unwrap_or_default()
                }
            });
            changed = true;
        }
        let Some(shape) = &mut clip.shape else {
            return changed;
        };
        let percent = Unit::PERCENT;
        let sizes = 0.05..=2.0;
        if !matches!(shape.kind, MaskShape::Band | MaskShape::Half) {
            changed |= slider(ui, "Width", &mut shape.width, sizes.clone(), percent, 0.8);
        }
        if shape.kind != MaskShape::Half {
            changed |= slider(ui, "Height", &mut shape.height, sizes, percent, 0.8);
        }
        changed |= point(ui, &mut shape.center);
        let turn = -180.0..=180.0;
        changed |= slider(ui, "Rotate", &mut shape.rotate, turn, Unit::DEGREES, 0.0);
        changed |= slider(ui, "Soft edge", &mut shape.feather, 0.0..=1.0, percent, 0.0);
        changed |= toggle(ui, "Inside out", &mut shape.invert);
        changed
    })
}

/// The size a shape starts with in a box of these sides: a circle is round and a heart a heart on
/// a tall video too.
fn even(kind: MaskShape, (w, h): (f32, f32)) -> (f32, f32) {
    let usual = ShapeMask::default();
    match kind {
        MaskShape::Circle | MaskShape::Heart | MaskShape::Star => {
            let side = usual.width * w.min(h);
            (side / w, side / h)
        }
        MaskShape::Rect | MaskShape::Band | MaskShape::Half => (usual.width, usual.height),
    }
}

/// The shape itself, drawn on its card.
fn outline(ui: &Ui, rect: egui::Rect, kind: MaskShape) {
    let painter = ui.painter();
    let ink = theme::TEXT;
    let c = rect.center();
    let r = rect.height() * 0.3;
    match kind {
        MaskShape::Circle => {
            painter.circle_filled(c, r, ink);
        }
        MaskShape::Rect => {
            let size = egui::vec2(r * 2.6, r * 1.7);
            painter.rect_filled(egui::Rect::from_center_size(c, size), 2, ink);
        }
        MaskShape::Band => {
            let size = egui::vec2(rect.width(), r * 0.9);
            painter.rect_filled(egui::Rect::from_center_size(c, size), 0, ink);
        }
        MaskShape::Half => {
            let top = egui::Rect::from_min_max(rect.min, egui::pos2(rect.right(), c.y));
            painter.rect_filled(top.shrink(2.0), 6, ink);
        }
        MaskShape::Heart | MaskShape::Star => {
            let icon = if kind == MaskShape::Heart {
                Icon::HEART
            } else {
                Icon::STAR
            };
            icon.filled(true).size(r * 2.4).paint(painter, c, ink);
        }
    }
}
