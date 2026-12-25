//! What is selected over the video: how large it is, how it moves, and how strong an effect is.

use anyhow::{Result, bail};
use serde_json::json;

use super::{Edit, Report, clock, nothing};
use crate::graphics::{self, Graphics};
use crate::ops::{self, Op};
use crate::project::{
    Effect, Fx, Item, ItemBody, LoopAnim, ParamField, ParamValue, Point, Project, Rect, TextPreset,
    TrackKind,
};
use crate::stickers;

/// One press on Bigger, and the way back.
const STEP: f32 = 1.25;
/// A picture smaller than this share of the canvas is lost on a phone.
const LEAST: f32 = 0.04;
/// Letters as a share of the height of the canvas.
const LETTERS: (f32, f32) = (0.015, 0.5);

/// Whether the size of an item over the video is up to a person: a title, sticker, picture or
/// shape. Words behind the speaker are fitted by VeeCut, and a black card fills the picture.
pub(super) fn has_size(item: &Item) -> bool {
    match &item.body {
        ItemBody::Text(text) => !matches!(text.preset, TextPreset::Mega | TextPreset::BlackCard),
        ItemBody::Clip(clip) => clip.frame.is_some(),
        ItemBody::Shape(shape) => shape.frame.is_some(),
        ItemBody::Caption(_) | ItemBody::Adjust(_) => false,
    }
}

/// The selected items that `fits` is true for, or else the topmost one at the playhead.
fn chosen(edit: &Edit, fits: impl Fn(&Item) -> bool) -> Vec<Item> {
    let over = |kind| matches!(kind, TrackKind::Overlay | TrackKind::Text);
    let tracks = edit.p.tracks.iter().rev();
    let shown = tracks.filter(|track| over(track.kind) && !track.hidden);
    let items = shown.flat_map(|track| &track.items);
    let items = items.filter(|item| fits(item));
    let at = edit.values.seconds("at");
    let selected = |item: &&Item| at.is_none() && edit.scene.selection.contains(&item.id);
    let picked: Vec<Item> = items.clone().filter(selected).cloned().collect();
    if !picked.is_empty() {
        return picked;
    }
    let at = at.unwrap_or(edit.scene.at);
    let here = items.clone().find(|item| item.contains(at));
    here.cloned().into_iter().collect()
}

/// What was done to `items`, for the row that says it.
fn report(edit: &mut Edit, items: &[Item], title: &str) -> Report {
    let first = items.iter().map(|item| item.start).fold(f64::MAX, f64::min);
    edit.changed
        .extend(items.iter().map(|item| item.id.clone()));
    let seen = |item: &Item| item.contains(edit.scene.at);
    // Once it has come in.
    let middle = |item: &Item| item.start + (item.duration / 2.0).min(1.0);
    edit.look_at = Some(match items.first() {
        Some(item) if !items.iter().any(seen) => middle(item),
        _ => edit.scene.at,
    });
    (title.into(), Some(format!("at {}", clock(first))))
}

pub(super) fn resize(edit: &mut Edit) -> Result<Report> {
    let bigger = edit.values.choice("size") == "bigger";
    let by = if bigger { STEP } else { 1.0 / STEP };
    let items = match edit.values.choice("what") {
        "selected" => chosen(edit, has_size),
        what => {
            let ids = super::added::meant(edit, what)?;
            let items = ids.iter().filter_map(|id| edit.p.item(id));
            items.filter(|item| has_size(item)).cloned().collect()
        }
    };
    if items.is_empty() {
        bail!("Select a title, a sticker or a picture first.");
    }
    let sized = |item: &Item| resized(&edit.p, item, by);
    let ops: Vec<Op> = items.iter().filter_map(sized).collect();
    if ops.is_empty() {
        return nothing(if bigger {
            "It is as big as it gets."
        } else {
            "It is as small as it gets."
        });
    }
    ops::apply_all(&mut edit.p, &ops)?;
    let title = if bigger {
        "Made it bigger"
    } else {
        "Made it smaller"
    };
    Ok(report(edit, &items, title))
}

/// The change that makes `item` larger or smaller around its middle, clear of the face where there
/// is room. None at the end of the way.
fn resized(p: &Project, item: &Item, by: f32) -> Option<Op> {
    let round = |v: f32| (v * 10_000.0).round() / 10_000.0;
    let patch = match &item.body {
        ItemBody::Text(text) => {
            let old = Graphics::text_size(text, &p.canvas);
            let size = round((old * by).clamp(LETTERS.0, LETTERS.1));
            if (size - old).abs() < 1e-4 {
                return None;
            }
            let mut next = text.clone();
            if next.position.is_none() {
                let frame = graphics::text_frame(text, &p.canvas);
                next.position = frame.map(|f| Point::new(f.x + f.w / 2.0, f.y + f.h / 2.0));
            }
            next.style.size = Some(size);
            if item.motion.is_none() {
                let mut rest = p.clone();
                let (track, index) = rest.find(&item.id)?;
                rest.tracks[track].items.remove(index);
                graphics::clear_text(&rest, &mut next, (item.start, item.end()), false);
            }
            json!({ "position": next.position, "style": { "size": size } })
        }
        ItemBody::Clip(clip) => json!({ "frame": framed(p, item, clip.frame?, by)? }),
        ItemBody::Shape(shape) => json!({ "frame": framed(p, item, shape.frame?, by)? }),
        ItemBody::Caption(_) | ItemBody::Adjust(_) => return None,
    };
    Some(Op::Patch {
        item: item.id.clone(),
        patch,
    })
}

/// `frame` larger or smaller around its middle, no larger than the canvas and all of it inside.
fn framed(p: &Project, item: &Item, frame: Rect, by: f32) -> Option<Rect> {
    let long = frame.w.max(frame.h);
    let by = by.min(1.0 / long).max((LEAST / long).min(1.0));
    if (by - 1.0).abs() < 0.01 {
        return None;
    }
    let (w, h) = (frame.w * by, frame.h * by);
    let inside = |middle: f32, side: f32| (middle - side / 2.0).clamp(0.0, 1.0 - side);
    let next = Rect {
        x: inside(frame.x + frame.w / 2.0, w),
        y: inside(frame.y + frame.h / 2.0, h),
        w,
        h,
    };
    Some(if item.motion.is_none() {
        graphics::clear_frame(p, item, next)
    } else {
        next
    })
}

/// Whether an item over the video can keep moving in a way of its own.
pub(super) fn can_move(item: &Item) -> bool {
    match &item.body {
        ItemBody::Text(text) => text.preset != TextPreset::Meter,
        ItemBody::Clip(clip) => clip.frame.is_some(),
        ItemBody::Shape(_) => true,
        ItemBody::Caption(_) | ItemBody::Adjust(_) => false,
    }
}

pub(super) fn keep_moving(edit: &mut Edit) -> Result<Report> {
    let (way, title) = match edit.values.choice("move") {
        "float" => (LoopAnim::Float, "Made it float"),
        "pulse" => (LoopAnim::Pulse, "Made it pulse"),
        "still" => (LoopAnim::None, "Made it stand still"),
        _ => (LoopAnim::Wiggle, "Made it wiggle"),
    };
    let items = chosen(edit, can_move);
    if items.is_empty() {
        bail!("Select a title or a sticker first.");
    }
    let new = items.iter().filter(|item| stickers::repeat(item) != way);
    let ops: Vec<Op> = new.map(|item| stickers::set_repeat(item, way)).collect();
    if ops.is_empty() {
        return nothing("It does that already.");
    }
    ops::apply_all(&mut edit.p, &ops)?;
    Ok(report(edit, &items, title))
}

pub(super) fn effect_strength(edit: &mut Edit) -> Result<Report> {
    let up = edit.values.choice("change") == "stronger";
    let layer = |item: &Item| {
        matches!(&item.body, ItemBody::Adjust(own) if own.frame.is_none())
            && !item.effects.is_empty()
    };
    let items = chosen(edit, layer);
    if items.is_empty() {
        bail!("Select an effect first.");
    }
    let turned = |item: &Item| {
        let effects = stronger(&item.effects, up)?;
        Some(Op::Patch {
            item: item.id.clone(),
            patch: json!({ "effects": effects }),
        })
    };
    let ops: Vec<Op> = items.iter().filter_map(turned).collect();
    if ops.is_empty() {
        return nothing(if up {
            "It is as strong as it gets."
        } else {
            "It is as soft as it gets."
        });
    }
    ops::apply_all(&mut edit.p, &ops)?;
    let title = if up {
        "Made it stronger"
    } else {
        "Made it softer"
    };
    Ok(report(edit, &items, title))
}

/// `effects` one step stronger or softer. None when none of them has any way to go.
pub(super) fn stronger(effects: &[Effect], up: bool) -> Option<Vec<Effect>> {
    let next: Vec<Effect> = effects.iter().map(|effect| turned(*effect, up)).collect();
    (next != effects).then_some(next)
}

fn turned(mut effect: Effect, up: bool) -> Effect {
    /// Less than this is not there any more.
    const FAINT: f32 = 0.15;
    let number = |field| {
        let mut params = effect.fx.params().iter();
        let param = params.find(|param| param.field == field)?;
        match (param.range, param.default) {
            (Some((_, most)), ParamValue::Number(usual)) => Some((most as f32, usual as f32)),
            _ => None,
        }
    };
    let round = |v: f32| (v * 10_000.0).round() / 10_000.0;
    // Half see-through they show the picture twice, so what they do gets smaller instead.
    let redraws = matches!(
        effect.fx,
        Fx::Blur | Fx::Mosaic | Fx::RgbSplit | Fx::Shake | Fx::ZoomBlur
    );
    let size = number(ParamField::Size).map(|(most, usual)| {
        let now = if effect.size > 0.0 {
            effect.size
        } else {
            usual
        };
        let by = if up { 1.5 } else { 1.0 / 1.5 };
        // At the end of the way it stays exactly what it is.
        let next = round((now * by).clamp(usual * 0.2, most));
        if (next - now).abs() < 1e-4 {
            effect.size
        } else {
            next
        }
    });
    match (effect.fx, up) {
        // There is no half of a mirror.
        (Fx::Mirror, _) => {}
        (_, true) if !redraws && effect.amount < 1.0 => {
            effect.amount = round((effect.amount * 1.4).clamp(FAINT, 1.0));
        }
        (_, false) if !redraws => {
            effect.amount = round((effect.amount * 0.7).max(FAINT.min(effect.amount)));
        }
        _ => effect.size = size.unwrap_or(effect.size),
    }
    effect
}
