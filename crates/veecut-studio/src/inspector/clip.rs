//! A clip on the picture: how it fills it, what is cut away from it and what stands behind it.
use super::*;
use pictures::Footage;
use veecut_engine::look;

pub(super) fn form(
    ui: &mut Ui,
    state: &mut Inspector,
    scene: &Scene,
    kind: TrackKind,
    item: &mut Item,
    ops: &mut Vec<Op>,
) -> bool {
    let project = scene.project;
    let mut changed = false;
    if !state.many {
        changed |= size::form(ui, state, scene, kind, item);
    }
    if stickers::is_sticker(project, item) {
        return sticker(ui, item) | changed;
    }
    let own = item.clip().and_then(|clip| Footage::of(scene, item, clip));
    let ItemBody::Clip(clip) = &mut item.body else {
        return changed;
    };
    changed |= fit(ui, state, project, kind, clip);
    ui.add_space(4.0);
    if !state.many {
        changed |= cut::form(ui, state, scene, kind, own.clone(), clip);
    }
    changed |= skin(ui, item);
    if kind == TrackKind::Main {
        let before = item.clone();
        backdrop::form(ui, state, project, own, Some(item), ops);
        changed |= *item != before;
    }
    if let Some(clip) = item.clip_mut() {
        changed |= cut::shape(ui, project, kind, clip);
    }
    if kind == TrackKind::Overlay {
        changed |= effects::blend(ui, &mut item.blend);
    }
    changed | effects::form(ui, &mut item.effects, &project.canvas)
}

/// How smooth skin looks. It is an effect, with its place where people look for it.
fn skin(ui: &mut Ui, item: &mut Item) -> bool {
    let mut amount = look::skin(item).unwrap_or(0.0);
    let changed = slider(
        ui,
        "Smooth skin",
        &mut amount,
        0.0..=1.0,
        Unit::PERCENT,
        0.0,
    );
    if changed {
        look::smooth_skin(&mut item.effects, amount);
    }
    changed
}

/// What a sticker has besides its size and place: how it keeps moving, and which way it looks.
fn sticker(ui: &mut Ui, item: &mut Item) -> bool {
    let all = [
        (Some(LoopAnim::None), "Still"),
        (Some(LoopAnim::Pulse), "Pulse"),
        (Some(LoopAnim::Float), "Float"),
        (Some(LoopAnim::Wiggle), "Wiggle"),
    ];
    let now =
        Some(stickers::repeat(item)).filter(|now| all.iter().any(|(kind, _)| *kind == Some(*now)));
    let mut repeat = now;
    let mut changed = choices(ui, "Move", &mut repeat, &all);
    if let Some(repeat) = repeat.filter(|_| changed) {
        moves::keep_doing(item, repeat);
    }
    let Some(clip) = item.clip_mut() else {
        return changed;
    };
    ui.add_space(4.0);
    changed |= kit::row(ui, "Flip", |ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        flips(ui, clip)
    });
    changed
}

/// Upside down and mirrored, from the right.
fn flips(ui: &mut Ui, clip: &mut Clip) -> bool {
    let up = kit::tool(Icon::FLIP_VERTICAL, "Upside down").on(clip.flip_y);
    let up = ui.add(up).clicked();
    let mirror = kit::tool(Icon::FLIP_HORIZONTAL, "Mirror").on(clip.flip_x);
    let mirror = ui.add(mirror).clicked();
    clip.flip_y ^= up;
    clip.flip_x ^= mirror;
    up || mirror
}

/// How the picture stands in its box: filling it or whole, cropped, mirrored, with round corners.
fn fit(
    ui: &mut Ui,
    state: &mut Inspector,
    project: &Project,
    kind: TrackKind,
    clip: &mut Clip,
) -> bool {
    // Footage in the shape of its box is whole when it fills it.
    let mut changed = !backdrop::same_shape(project, kind, clip)
        && kit::row(ui, "Fit", |ui| {
            let fits = [(Fit::Cover, "Fill"), (Fit::Contain, "Whole")];
            kit::segments(ui, &mut clip.fit, &fits)
        });
    changed |= kit::row(ui, "Picture", |ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        let changed = flips(ui, clip);
        if !state.many {
            let crop = kit::tool(Icon::CROP, "Crop").on(clip.crop.is_some());
            if ui.add(crop).clicked() {
                state.wish = Some(Wish::Crop);
            }
        }
        changed
    });
    // Only a clip in a frame of its own has corners to round.
    if kind == TrackKind::Overlay
        && let Some(frame) = clip.frame
    {
        let (width, height) = (project.canvas.width as f32, project.canvas.height as f32);
        let half = (frame.w * width).min(frame.h * height) / width / 2.0;
        changed |= size_slider(ui, "Corners", &mut clip.radius, 0.0..=half.max(0.01), width);
    }
    changed
}
