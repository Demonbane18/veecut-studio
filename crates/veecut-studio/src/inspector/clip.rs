//! A clip on the picture: how it fills it, what is cut away from it and what stands behind it.
use super::*;
use pictures::Footage;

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
    let own = item.clip().and_then(|clip| Footage::of(scene, item, clip));
    // A clip that fills the picture leaves nothing of the background to see.
    let covers = kind == TrackKind::Main
        && scene.place(kind, item).is_some_and(|place| {
            place.width >= 0.999 && place.height >= 0.999 && place.rotate == 0.0
        })
        && item
            .clip()
            .is_some_and(|clip| clip.mask.is_none() && clip.key.is_none() && clip.shape.is_none());
    let ItemBody::Clip(clip) = &mut item.body else {
        return changed;
    };
    changed |= fit(ui, state, project, kind, clip);
    ui.add_space(4.0);
    if !state.many {
        changed |= cut::form(ui, state, scene, kind, own.clone(), clip);
    }
    if kind == TrackKind::Main {
        let covering = covers.then_some(&mut *clip);
        changed |= backdrop::form(ui, state, project, own, covering, ops);
    }
    changed |= cut::shape(ui, project, kind, clip);
    if kind == TrackKind::Overlay {
        changed |= section(ui, "Mix", item.blend != Blend::default(), |ui| {
            effects::blend(ui, &mut item.blend)
        });
    }
    changed | effects::form(ui, &mut item.effects)
}

/// How the picture stands in its box: filling it or whole, cropped, mirrored, with round corners.
fn fit(
    ui: &mut Ui,
    state: &mut Inspector,
    project: &Project,
    kind: TrackKind,
    clip: &mut Clip,
) -> bool {
    let mut changed = kit::row(ui, "Fit", |ui| {
        let fits = [(Fit::Cover, "Fill"), (Fit::Contain, "Whole")];
        kit::segments(ui, &mut clip.fit, &fits)
    });
    if changed && clip.fit == Fit::Contain {
        show_whole(clip);
    }
    changed |= kit::row(ui, "Picture", |ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        let mut changed = false;
        let up = kit::tool(Icon::FLIP_VERTICAL, "Upside down").on(clip.flip_y);
        if ui.add(up).clicked() {
            clip.flip_y = !clip.flip_y;
            changed = true;
        }
        let mirror = kit::tool(Icon::FLIP_HORIZONTAL, "Mirror").on(clip.flip_x);
        if ui.add(mirror).clicked() {
            clip.flip_x = !clip.flip_x;
            changed = true;
        }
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

/// All of the footage in the middle of the picture. What the filled picture looked at would push
/// it aside.
pub(super) fn show_whole(clip: &mut Clip) {
    clip.fit = Fit::Contain;
    clip.focus = None;
}
