//! How fast a clip plays: one speed, a curve, or backwards.
use super::*;
use veecut_engine::derive::{Curve, Strength, Tool, made_from};

const SPEEDS: [(f64, &str); 6] = [
    (0.25, "¼x"),
    (0.5, "½x"),
    (1.0, "1x"),
    (1.5, "1.5x"),
    (2.0, "2x"),
    (4.0, "4x"),
];

/// A new speed changes how long the clip is, so it is an op of its own.
pub(super) fn form(
    ui: &mut Ui,
    state: &mut Inspector,
    scene: &Scene,
    item: &mut Item,
    ops: &mut Vec<Op>,
) -> bool {
    let (id, duration) = (item.id.clone(), item.duration);
    let Some(clip) = item.clip_mut() else {
        return false;
    };
    let asset = scene.project.asset(&clip.asset);
    let was = clip.speed;
    let mut speed = was;
    let length = clip.src_len(duration);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::Vec2::splat(4.0);
        ui.spacing_mut().button_padding.x = 8.0;
        for (value, word) in SPEEDS {
            if ui.add(kit::chip(word).selected(value == speed)).clicked() {
                speed = value;
            }
        }
    });
    ui.add_space(2.0);
    let mut changed = speed != was;
    changed |= slider(ui, "Speed", &mut speed, 0.1..=8.0, Unit::TIMES, 1.0);
    let mut seconds = length / speed;
    let long = length / 16.0..=length / 0.05;
    if drag(ui, "Length", &mut seconds, long, 0.02, TIME) {
        speed = length / seconds;
        changed = true;
    }
    if changed && speed != was {
        ops.push(Op::SetSpeed { item: id, speed });
    }

    let made = made_from(scene.project, scene.dir, &clip.asset);
    ui.add_space(4.0);
    section(ui, "Curve", true, |ui| {
        curves(ui, state, made.as_ref().map(|made| &made.tool));
        false
    });
    let mut backwards = matches!(
        made.as_ref().map(|made| &made.tool),
        Some(Tool::Reverse { .. })
    );
    if toggle(ui, "Backwards", &mut backwards) {
        state.wish = Some(Wish::Reverse);
    }
    let file = asset.map(|asset| asset.duration).filter(|long| *long > 0.0);
    // How far into its file the clip starts: the same length of another part.
    let latest = file.map_or(1e6, |file| (file - length).max(clip.src_in));
    drag(ui, "Starts at", &mut clip.src_in, 0.0..=latest, 0.02, TIME)
}

/// The named curves, drawn as the speed they give, and how strong they are.
fn curves(ui: &mut Ui, state: &mut Inspector, tool: Option<&Tool>) {
    let now = match tool {
        Some(Tool::Ramp {
            curve, strength, ..
        }) => Some((*curve, *strength)),
        _ => None,
    };
    if let Some((_, strength)) = now
        && state.ramped != Some(strength)
    {
        state.ramped = Some(strength);
        state.strength = strength;
    }
    let before = state.strength;
    let mut chosen = None;
    kit::tiles(ui, 1 + Curve::ALL.len(), |ui, index| {
        let curve = index.checked_sub(1).map(|index| Curve::ALL[index]);
        let on = now.map(|(curve, _)| curve) == curve;
        let card = kit::Card::new(curve.map_or("None", Curve::label))
            .selected(on)
            .without_plus();
        let strength = state.strength;
        let card = card.show(ui, |ui, rect| match curve {
            None => moves::nothing(ui, rect),
            Some(_) => curve_picture(ui, rect, curve, strength),
        });
        if card.card.clicked() && !on {
            chosen = Some(curve);
        }
    });
    if now.is_some() {
        ui.add_space(2.0);
        kit::row(ui, "Strength", |ui| {
            let all = Strength::ALL.map(|strength| (strength, strength.label()));
            kit::segments(ui, &mut state.strength, &all);
        });
    }
    if state.strength != before
        && let Some((curve, _)) = now
    {
        chosen = Some(Some(curve));
    }
    if let Some(curve) = chosen {
        state.wish = Some(Wish::Ramp(curve, state.strength));
    }
}

/// A speed curve as a line over the clip's length, on the scale its strongest form needs.
fn curve_picture(ui: &Ui, rect: egui::Rect, curve: Option<Curve>, strength: Strength) {
    let room = rect.shrink2(egui::vec2(10.0, 9.0));
    let speed = |u: f64| curve.map_or(1.0, |curve| curve.speed(strength, u));
    // As speed is felt: from half to normal is as far as from normal to double.
    let y = |speed: f64| {
        let part = ((speed.log2() + 2.0) / 4.4).clamp(0.0, 1.0);
        egui::lerp(room.bottom()..=room.top(), part as f32)
    };
    let line = egui::Stroke::new(1.0, theme::LINE_STRONG);
    ui.painter().hline(room.x_range(), y(1.0), line);
    let points = (0..=32).map(|step| {
        let u = f64::from(step) / 32.0;
        egui::pos2(egui::lerp(room.x_range(), u as f32), y(speed(u)))
    });
    let ink = egui::Stroke::new(2.0, theme::ACCENT);
    ui.painter().add(egui::Shape::line(points.collect(), ink));
}
