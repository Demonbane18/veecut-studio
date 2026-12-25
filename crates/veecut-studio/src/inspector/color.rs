//! The colour of one clip: a filter, its own adjustments, a `.cube` file, and the moods
//! documentaries use.
use super::*;
use pictures::Footage;
use veecut_engine::render::Sample;

pub(super) fn form(ui: &mut Ui, state: &mut Inspector, scene: &Scene, item: &mut Item) -> bool {
    let own = item.clip().and_then(|clip| Footage::of(scene, item, clip));
    let height = scene.project.canvas.height as f32;
    let Some(clip) = item.clip_mut() else {
        return false;
    };
    let mut changed = tune(ui, &mut clip.tune);
    changed |= section(ui, "Filter", clip.filter.is_some(), |ui| {
        filter(ui, state, scene.project, &mut clip.filter, own)
    });
    changed |= section(ui, "Mood", clip.grade.is_some(), |ui| {
        grade(ui, &mut clip.grade, height)
    });
    changed
}

/// The filters on the person's own picture, and how much of the chosen one shows.
pub(super) fn filter(
    ui: &mut Ui,
    state: &mut Inspector,
    project: &Project,
    filter: &mut Option<Filter>,
    own: Option<Footage>,
) -> bool {
    let files = project.assets.iter().filter(|a| a.kind == AssetKind::Lut);
    let files: Vec<(String, String)> = files
        .map(|asset| {
            let name = asset.path.file_stem().unwrap_or_default();
            (asset.id.clone(), name.to_string_lossy().into_owned())
        })
        .collect();
    let now = filter.as_ref().map(|filter| filter.look.clone());
    let mut chosen = None;
    let mut changed = false;
    // The strength of what is chosen comes first: the cards under it are many.
    if let Some(filter) = filter {
        changed |= slider(
            ui,
            "Strength",
            &mut filter.amount,
            0.0..=1.0,
            Unit::PERCENT,
            1.0,
        );
    }
    let looks = FilterLook::ALL.len();
    kit::tiles(ui, 1 + looks + files.len() + 1, |ui, index| {
        if index == 0 {
            let card = kit::Card::new("None")
                .selected(now.is_none())
                .without_plus();
            let card = card.show(ui, |ui, rect| moves::nothing(ui, rect));
            if card.card.clicked() {
                chosen = Some(None);
            }
        } else if let Some(look) = FilterLook::ALL.get(index - 1) {
            let sample = Sample::Filter(look.clone());
            let strip = state.pictures.sample(sample, own.clone());
            let card = kit::Card::new(look.label())
                .selected(now.as_ref() == Some(look))
                .without_plus();
            let card = card.show(ui, |ui, rect| {
                if let Some(strip) = strip {
                    strip.paint(ui, rect, ui.rect_contains_pointer(rect));
                }
            });
            if card.card.clicked() {
                chosen = Some(Some(look.clone()));
            }
        } else if let Some((asset, name)) = files.get(index - 1 - looks) {
            let look = FilterLook::Lut {
                asset: asset.clone(),
            };
            let card = kit::Card::new(name)
                .selected(now.as_ref() == Some(&look))
                .without_plus();
            let card = card.show(ui, |ui, rect| backdrop::icon(ui, rect, Icon::PALETTE));
            if card.card.clicked() {
                chosen = Some(Some(look));
            }
        } else {
            let card = kit::Card::new("Color file")
                .detail("A .cube file from another program or a pack")
                .without_plus();
            let card = card.show(ui, |ui, rect| backdrop::icon(ui, rect, Icon::FOLDER_PLUS));
            if card.card.clicked() {
                state.wish = Some(Wish::Lut);
            }
        }
    });
    if let Some(look) = chosen {
        let amount = filter.as_ref().map_or(1.0, |filter| filter.amount);
        *filter = look.map(|look| Filter { look, amount });
        changed = true;
    }
    changed
}

fn tune(ui: &mut Ui, tune: &mut Option<Tune>) -> bool {
    let mut values = tune.unwrap_or_default();
    let mut reset = false;
    let again = |ui: &mut Ui| {
        let icon = Icon::ARROW_COUNTER_CLOCKWISE;
        reset = ui.add(kit::icon_button(icon, "Reset")).clicked();
    };
    let changed = kit::section(ui, "Adjust", true, again, |ui| {
        let unit = Unit::new(100.0, 0, "");
        let mut changed = false;
        for (name, value) in [
            ("Brightness", &mut values.brightness),
            ("Contrast", &mut values.contrast),
            ("Saturation", &mut values.saturation),
            ("Warmth", &mut values.temperature),
            ("Tint", &mut values.tint),
            ("Highlights", &mut values.highlights),
            ("Shadows", &mut values.shadows),
        ] {
            changed |= slider(ui, name, value, -1.0..=1.0, unit, 0.0);
        }
        for (name, value) in [("Sharpen", &mut values.sharpen), ("Fade", &mut values.fade)] {
            changed |= slider(ui, name, value, 0.0..=1.0, unit, 0.0);
        }
        changed
    });
    if reset {
        values = Tune::default();
    }
    if changed == Some(true) || reset {
        *tune = (values != Tune::default()).then_some(values);
        return true;
    }
    false
}

fn grade(ui: &mut Ui, grade: &mut Option<Treatment>, height: f32) -> bool {
    let mut look = grade.as_ref().map(|grade| grade.look);
    let looks = std::iter::once(None).chain(TreatLook::ALL.iter().copied().map(Some));
    let name = |look: Option<TreatLook>| look.map_or("None", TreatLook::label);
    let mut ch = pick(ui, "Look", &mut look, looks, name);
    if ch {
        match look {
            Some(look) => grade.get_or_insert_with(Treatment::default).look = look,
            None => *grade = None,
        }
    }
    let Some(grade) = grade else { return ch };
    let (unit, turn) = (Unit::PERCENT, Unit::DEGREES);
    ch |= slider(ui, "Halftone", &mut grade.halftone, 0.0..=1.0, unit, 0.0);
    ch |= slider(ui, "Vignette", &mut grade.vignette, 0.0..=1.0, unit, 0.0);
    ch |= size_slider(ui, "Pixels", &mut grade.pixelate, 0.0..=0.08, height);
    let default = Recolor {
        from: 0.0,
        to: 30.0,
        target: 120.0,
    };
    ch |= optional_rows(ui, "Recolor", &mut grade.recolor, default, |ui, hues| {
        slider(ui, "From", &mut hues.from, 0.0..=360.0, turn, 0.0)
            | slider(ui, "To", &mut hues.to, 0.0..=360.0, turn, 30.0)
            | slider(ui, "Becomes", &mut hues.target, 0.0..=360.0, turn, 120.0)
    });
    ch
}
