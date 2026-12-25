//! How the picture looks: a ready-made filter, brighter and its friends, smooth skin and effects.

use anyhow::{Context, Result};
use serde_json::json;

use super::clips::Chosen;
use super::picture::{free_track, raise_bars};
use super::{Edit, Report, clock, list, nothing};
use crate::look;
use crate::ops::{self, Op};
use crate::project::{
    Adjust, Asset, AssetRole, Clip, Effect, Filter, FilterLook, Fx, Item, ItemBody, LookPreset,
    TrackKind, Tune,
};

impl Edit<'_> {
    /// The clips that make up the picture: the main track, what covers it, and a speaker who was
    /// cut out of it. A small picture beside them has its own look.
    pub(super) fn pictures(&self) -> Chosen {
        let picked = !self.scene.selection.is_empty();
        let whole = |kind: TrackKind, clip: &Clip, asset: &Asset| {
            kind == TrackKind::Main
                || kind == TrackKind::Overlay
                    && !matches!(asset.role, AssetRole::Mask | AssetRole::Logo)
                    && (picked || clip.frame.is_none())
        };
        let mut chosen = self.chosen(whole);
        self.with_cut_outs(&mut chosen);
        chosen
    }

    /// A speaker cut out of a clip lies on a layer above it and has to look the same.
    fn with_cut_outs(&self, chosen: &mut Chosen) {
        let clips = |id: &String| Some((self.p.item(id)?, self.p.item(id)?.clip()?));
        let under: Vec<_> = chosen.ids.iter().filter_map(clips).collect();
        let above = self.p.tracks.iter().skip(1).flat_map(|track| &track.items);
        let twins = above.filter(|item| {
            item.clip().is_some_and(|over| {
                over.mask.is_some()
                    && under.iter().any(|(below, clip)| {
                        clip.asset == over.asset
                            && item.start < below.end() - 0.001
                            && item.end() > below.start + 0.001
                    })
            })
        });
        let new: Vec<String> = twins
            .map(|item| item.id.clone())
            .filter(|id| !chosen.ids.contains(id))
            .collect();
        chosen.ids.extend(new);
    }
}

pub(super) fn filter(edit: &mut Edit) -> Result<Report> {
    let look = edit.values.choice("look");
    let amount = match edit.values.choice("strength") {
        // Half a black and white picture is only a pale one.
        _ if matches!(look, "silver" | "noir") => 1.0,
        "soft" => 0.45,
        "strong" => 1.0,
        _ => 0.8,
    };
    let filter = if look == "none" {
        None
    } else {
        let look: FilterLook = serde_json::from_value(json!(look))?;
        Some(Filter { look, amount })
    };
    let chosen = edit.pictures();
    let own = |id: &String| edit.p.item(id).and_then(Item::clip)?.filter.as_ref();
    let mut ops = Vec::new();
    for id in &chosen.ids {
        // The filter of the whole edit comes on top of a clip's own, so that one goes.
        let wanted = filter.as_ref().filter(|_| !chosen.whole);
        if own(id) != wanted {
            ops.push(Op::Patch {
                item: id.clone(),
                patch: json!({ "filter": wanted }),
            });
        }
    }
    if chosen.whole && edit.p.look.filter != filter {
        let mut look = edit.p.look.clone();
        look.filter = filter.clone();
        ops.push(Op::Set {
            path: "/look".into(),
            value: json!(look),
        });
    }
    if ops.is_empty() {
        return nothing(match filter {
            None => "There is no filter to take off.",
            Some(_) => "The video has that filter already.",
        });
    }
    ops::apply_all(&mut edit.p, &ops)?;
    let place = edit.place(&chosen);
    edit.look_at = Some(start(edit, &chosen));
    edit.changed = if chosen.whole { Vec::new() } else { chosen.ids };
    Ok((
        match filter {
            None => "Took the filter off".into(),
            Some(filter) => filter.look.words(),
        },
        Some(place),
    ))
}

/// Where to look at a change to `chosen`: the playhead when it is on one of them.
pub(super) fn start(edit: &Edit, chosen: &Chosen) -> f64 {
    let at = edit.scene.at;
    let items = || chosen.ids.iter().filter_map(|id| edit.p.item(id));
    if items().any(|item| item.contains(at)) {
        return at;
    }
    items().next().map_or(at, |item| item.start)
}

pub(super) fn change(edit: &mut Edit) -> Result<Report> {
    let by = match edit.values.choice("strength") {
        "soft" => 0.5,
        "strong" => 1.8,
        _ => 1.0,
    };
    let change = edit.values.choice("change");
    let tuned = |tune: &mut Tune| {
        let (what, step) = match change {
            "darker" => (&mut tune.brightness, -0.35),
            "warmer" => (&mut tune.temperature, 0.4),
            "cooler" => (&mut tune.temperature, -0.4),
            "more_color" => (&mut tune.saturation, 0.3),
            "less_color" => (&mut tune.saturation, -0.3),
            "more_contrast" => (&mut tune.contrast, 0.2),
            "less_contrast" => (&mut tune.contrast, -0.2),
            "sharper" => (&mut tune.sharpen, 0.45),
            _ => {
                // Opens up a dark face without burning out the window behind it.
                tune.shadows = (tune.shadows + 0.2 * by).min(1.0);
                (&mut tune.brightness, 0.35)
            }
        };
        *what = (*what + step * by).clamp(-1.0, 1.0);
        *what = (*what * 1000.0).round() / 1000.0;
    };
    let chosen = edit.pictures();
    let mut ops = Vec::new();
    for id in &chosen.ids {
        let clip = edit.p.item(id).and_then(Item::clip);
        let old = clip.context("the clip is gone")?.tune.unwrap_or_default();
        let mut new = old;
        tuned(&mut new);
        if new != old {
            ops.push(Op::Patch {
                item: id.clone(),
                patch: json!({ "tune": (new != Tune::default()).then_some(new) }),
            });
        }
    }
    // The blue shadows of the cinematic look would take the warmth out of a dark shot again.
    if change == "warmer" && chosen.whole && edit.p.look.preset == LookPreset::TealOrange {
        ops.push(Op::Set {
            path: "/look/preset".into(),
            value: json!(LookPreset::Warm),
        });
    }
    let label = list::choice_label("colors", "change", change);
    if ops.is_empty() {
        return nothing("The colors are as far as they go that way.");
    }
    ops::apply_all(&mut edit.p, &ops)?;
    let place = edit.place(&chosen);
    edit.look_at = Some(start(edit, &chosen));
    edit.changed = if chosen.whole { Vec::new() } else { chosen.ids };
    Ok((
        if change.ends_with("er") {
            format!("Made it {}", label.to_lowercase())
        } else {
            label.into()
        },
        Some(place),
    ))
}

pub(super) fn smooth_skin(edit: &mut Edit) -> Result<Report> {
    let amount = match edit.values.choice("strength") {
        "light" => 0.3,
        "strong" => 0.8,
        "off" => 0.0,
        _ => 0.5,
    };
    let mut chosen = edit.pictures();
    if amount > 0.0 {
        edit.find_faces_on(&chosen.ids)?;
    }
    let known = |id: &String| {
        let clip = edit.p.item(id).and_then(Item::clip);
        clip.and_then(|clip| edit.p.faces.get(&clip.asset))
            .is_some_and(|faces| !faces.is_empty())
    };
    let somebody = chosen.ids.iter().any(known);
    if somebody && chosen.whole && amount > 0.0 {
        // The wood and sand in the other pictures stay as they are.
        chosen.ids.retain(known);
    }
    let items = chosen.ids.iter().filter_map(|id| edit.p.item(id));
    let mut ops: Vec<Op> = items
        .flat_map(|item| look::set_skin(item, amount))
        .collect();
    if chosen.whole {
        // Twice over would be too much.
        for item in effect_layers(edit).filter(|item| look::skin(item).is_some()) {
            if item.effects.len() == 1 {
                let item = item.id.clone();
                ops.push(Op::Delete { item });
            } else {
                ops.extend(look::set_skin(item, 0.0));
            }
        }
    }
    if ops.is_empty() {
        return nothing(match amount {
            0.0 => "There is no smooth skin to take off.",
            _ => "The skin is that smooth already.",
        });
    }
    ops::apply_all(&mut edit.p, &ops)?;
    if amount > 0.0 && !somebody {
        let why = "VeeCut found no face there, so check that only skin got smoother.";
        edit.warnings.push(why.into());
    }
    let place = edit.place(&chosen);
    edit.look_at = Some(start(edit, &chosen));
    edit.changed = if chosen.whole { Vec::new() } else { chosen.ids };
    let title = match amount {
        0.0 => "Took smooth skin off",
        _ => "Smooth skin",
    };
    Ok((title.into(), Some(place)))
}

/// The effects one name stands for, at `by` of their full strength.
fn layers(name: &str, by: f32) -> Result<Vec<Effect>> {
    let effect = |fx: Fx, amount: f32, size: f32, speed: f32| Effect {
        fx,
        amount,
        size,
        speed,
        color: None,
        seed: 1,
    };
    // Effects that move or redraw the picture take a smaller step instead of a see-through one.
    Ok(match name {
        "glitch" => vec![
            effect(Fx::RgbSplit, 1.0, 0.012 * by, 0.0),
            effect(Fx::Shake, 1.0, 0.012 * by, 10.0),
        ],
        "shake" => vec![effect(Fx::Shake, 1.0, 0.02 * by, 12.0)],
        "zoom_blur" => vec![effect(Fx::ZoomBlur, 1.0, 0.1 * by, 0.0)],
        "mosaic" => vec![effect(Fx::Mosaic, 1.0, 0.04 * by, 0.0)],
        "blur" => vec![effect(Fx::Blur, 1.0, 0.02 * by, 0.0)],
        "mirror" => vec![effect(Fx::Mirror, 1.0, 0.0, 0.0)],
        "grain" => vec![effect(Fx::Grain, 0.45 * by, 0.0, 12.0)],
        name => {
            let fx: Fx = serde_json::from_value(json!(name))?;
            vec![effect(fx, by, 0.0, 0.0)]
        }
    })
}

pub(super) fn effect(edit: &mut Edit) -> Result<Report> {
    let name = edit.values.choice("effect");
    let asked = edit.asked(true)?;
    let end = edit.length();
    let picked = || {
        let on = |id: &String| edit.p.main().items.iter().find(|item| item.id == *id);
        edit.scene.selection.iter().find_map(on)
    };
    // One word is over before anybody has seen what changed.
    let least = match edit.values.given("phrase") {
        Some(_) => 1.0,
        None => 0.5,
    };
    let (from, to) = match (asked, picked()) {
        (Some((from, to)), _) => {
            let to = to.max(from + least).min(end);
            (from.min(to - least).max(0.0), to)
        }
        (None, Some(item)) => (item.start, item.end()),
        (None, None) => (0.0, end),
    };
    let place = if to - from > end - 0.1 {
        "the whole video".to_string()
    } else {
        format!("{} to {}", clock(from), clock(to))
    };
    if name == "none" {
        return no_effect(edit, from, to, place);
    }
    let by = match edit.values.choice("strength") {
        "soft" => 0.4,
        "strong" => 1.0,
        _ => 0.7,
    };
    let effects = layers(name, by)?;
    edit.look_at = Some(from + ((to - from) / 2.0).min(0.5));
    // The same effect again over the same part only changes its strength.
    let same = effect_layers(edit).find(|item| {
        (item.start - from).abs() < 0.05
            && (item.end() - to).abs() < 0.05
            && item
                .effects
                .iter()
                .map(|e| e.fx)
                .eq(effects.iter().map(|e| e.fx))
    });
    if let Some(old) = same {
        if old.effects == effects {
            return nothing("That effect is there already.");
        }
        let item = old.id.clone();
        let patch = json!({ "effects": effects });
        edit.changed.push(item.clone());
        ops::apply(&mut edit.p, &Op::Patch { item, patch })?;
    } else {
        let track = free_track(&mut edit.p, "Effects", from, to)?;
        let id = edit.p.new_id("effect");
        let body = ItemBody::Adjust(Adjust::default());
        let mut item = Item::new(id.clone(), from, to - from, body);
        item.effects = effects;
        ops::apply(&mut edit.p, &Op::AddItem { track, item })?;
        edit.changed.push(id);
        raise_bars(&mut edit.p)?;
    }
    let label = list::choice_label("effect", "effect", name);
    Ok((format!("{label} effect"), Some(place)))
}

/// Layers that change the whole picture below them. One with a frame hides something, and stays.
fn effect_layers<'e>(edit: &'e Edit) -> impl Iterator<Item = &'e Item> {
    let items = edit.p.tracks.iter().flat_map(|track| &track.items);
    items.filter(|item| matches!(&item.body, ItemBody::Adjust(a) if a.frame.is_none()))
}

fn no_effect(edit: &mut Edit, from: f64, to: f64, place: String) -> Result<Report> {
    let touched = |item: &&Item| item.start < to - 0.01 && item.end() > from + 0.01;
    let mut ops: Vec<Op> = effect_layers(edit)
        .filter(touched)
        .map(|item| Op::Delete {
            item: item.id.clone(),
        })
        .collect();
    let clips = edit.p.tracks.iter().flat_map(|track| &track.items);
    ops.extend(
        clips
            .filter(|item| item.clip().is_some() && !item.effects.is_empty())
            .filter(touched)
            .map(|item| Op::Patch {
                item: item.id.clone(),
                patch: json!({ "effects": [] }),
            }),
    );
    if ops.is_empty() {
        return nothing("There is no effect to remove.");
    }
    ops::apply_all(&mut edit.p, &ops)?;
    edit.look_at = Some(from);
    Ok(("Removed the effects".into(), Some(place)))
}
