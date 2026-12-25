//! What is on the video already, whoever put it there: taking it off, giving it other words, moving
//! it. The next request after "add a title" is often one of these.

use anyhow::{Result, bail};
use serde_json::json;

use super::said::clocks;
use super::{Edit, Inputs, Report, background, captions, clock, list, nothing, picture, quote};
use super::{text, voice};
use crate::graphics::{Graphics, safe_area};
use crate::ops::{self, Op};
use crate::project::{
    Backdrop, Canvas, Fx, Item, ItemBody, Point, Project, Rect, TextPreset, TrackKind,
};
use crate::recipes::count;
use crate::stickers;

/// `remove` for what has an action of its own that takes it off.
pub(super) fn own_action(id: &str, inputs: &Inputs) -> Option<(&'static str, Inputs)> {
    let what = inputs.get("what").filter(|_| id == "remove")?;
    let (action, input) = match what.trim() {
        "captions" => ("remove_captions", None),
        "music" => ("remove_music", None),
        "filter" => ("filter", Some(("look", "none"))),
        "effect" => ("effect", Some(("effect", "none"))),
        "transitions" => ("transition", Some(("kind", "none"))),
        _ => return None,
    };
    let inputs = input.map(|(id, value): (&str, &str)| (id.into(), value.into()));
    Some((action, inputs.into_iter().collect()))
}

/// The items people mean by `what`, in the order they come on.
pub(super) fn named<'p>(p: &'p Project, what: &str) -> Vec<&'p Item> {
    let end = super::length(p);
    let of = |fits: &dyn Fn(&Item, TextPreset) -> bool| -> Vec<&'p Item> {
        let texts = text::written(p).filter(|(item, text)| fits(item, text.preset));
        texts.map(|(item, _)| item).collect()
    };
    let over = |fits: &dyn Fn(&Item) -> bool| -> Vec<&'p Item> {
        let tracks = p.tracks.iter().filter(|t| t.kind == TrackKind::Overlay);
        let items = tracks.flat_map(|track| &track.items);
        items.filter(|item| fits(item)).collect()
    };
    let or = |first: Vec<&'p Item>, other: Vec<&'p Item>| match first.is_empty() {
        true => other,
        false => first,
    };
    let preset = |wanted: TextPreset| of(&|_, preset| preset == wanted);
    let mut items = match what {
        // The one a first draft opens with is a hook, and most people call that the title.
        "title" => or(
            preset(TextPreset::Title),
            of(&|_, preset| !matches!(preset, TextPreset::LowerThird | TextPreset::Cta)),
        ),
        "hook" => or(
            preset(TextPreset::Hook),
            of(&|item, preset| item.start < 1.0 && preset != TextPreset::LowerThird),
        ),
        "name_tag" => preset(TextPreset::LowerThird),
        "end_card" => or(
            preset(TextPreset::Cta),
            of(&|item, _| item.start > end / 2.0 && item.end() > end - 1.0),
        ),
        "text" => of(&|_, _| true),
        "sticker" => over(&|item| stickers::is_sticker(p, item)),
        "picture" => over(&|item| {
            let clip = item.clip().filter(|clip| clip.mask.is_none());
            clip.is_some() && !stickers::is_sticker(p, item)
        }),
        "sounds" => voice::effects(p).collect(),
        _ => Vec::new(),
    };
    items.sort_by(|a, b| a.start.total_cmp(&b.start));
    items
}

/// Whether people would call `item` that: a sticker by its name, a text by its words.
pub(super) fn is_called(p: &Project, item: &Item, name: &str) -> bool {
    let letters = |text: &str| -> String {
        let letters = text.chars().filter(|c| c.is_alphanumeric());
        letters.flat_map(char::to_lowercase).collect()
    };
    let name = letters(name);
    let says = matches!(&item.body, ItemBody::Text(text) if letters(&text.text) == name);
    says || stickers::name(p, item).is_some_and(|known| letters(known) == name)
}

/// What people can call `items`, and when they come on: "“Day 1” at 0:03 and “Day 2” at 0:12".
fn names(p: &Project, items: &[&Item]) -> String {
    let name = |item: &&Item| {
        let name = match &item.body {
            ItemBody::Text(text) => text.text.replace(['*', '\n'], " "),
            _ => stickers::name(p, item).unwrap_or("one").to_string(),
        };
        format!("{} at {}", quote(&name, 30), clock(item.start))
    };
    let names: Vec<String> = items.iter().take(4).map(name).collect();
    match names.as_slice() {
        [first @ .., last] if !first.is_empty() => format!("{} and {last}", first.join(", ")),
        all => all.concat(),
    }
}

/// Which of several is meant: the one called `name`, those at `at`, the first, the last or all of
/// them. Without a word on that the selected one, or the one on screen at the playhead.
pub(super) fn meant(edit: &Edit, what: &str) -> Result<Vec<String>> {
    let label = list::choice_label("remove", "what", what).to_lowercase();
    let mut items = named(&edit.p, what);
    if let Some(name) = edit.values.text("name")
        && !items.is_empty()
    {
        let there = items.clone();
        items.retain(|item| is_called(&edit.p, item, &name));
        if items.is_empty() {
            return nothing(format!(
                "There is no {label} {} here. There is {}.",
                quote(&name, 40),
                names(&edit.p, &there)
            ));
        }
    }
    let several = |items: &[&Item]| {
        let times: Vec<(f64, f64)> = items.iter().map(|i| (i.start, i.end())).collect();
        format!("There are {} of them, at {}.", items.len(), clocks(&times))
    };
    let chosen: Vec<&Item> = match (edit.values.seconds("at"), edit.values.given("which")) {
        _ if items.is_empty() => {
            return nothing(match what {
                "sounds" => "There are no sound effects in this edit.".into(),
                "text" => "There is no text on the picture in this edit.".into(),
                "end_card" => "There is no end card in this edit.".into(),
                _ => format!("There is no {label} in this edit."),
            });
        }
        (Some(at), _) => {
            let near = |i: &&&Item| i.start < at + 1.0 && i.end() > at - 1.0;
            let far = |i: &Item| (i.start - at).max(at - i.end()).max(0.0);
            let found = items.iter().filter(near);
            let Some(found) = found.min_by(|a, b| far(a).total_cmp(&far(b))) else {
                bail!("There is no {label} at {}. {}", clock(at), several(&items));
            };
            vec![found]
        }
        (None, Some("all")) => items,
        (None, Some("first")) => items[..1].to_vec(),
        (None, Some("last")) => items[items.len() - 1..].to_vec(),
        _ if items.len() == 1 => items,
        _ => {
            let at = edit.scene.at;
            let picked = |i: &&Item| edit.scene.selection.contains(&i.id);
            let here = |i: &&Item| at > 0.0 && i.contains(at);
            let picked: Vec<&Item> = items.iter().copied().filter(picked).collect();
            let here: Vec<&Item> = items.iter().copied().filter(here).collect();
            match (picked.is_empty(), here.len()) {
                (false, _) => picked,
                (true, 1) => here,
                _ => bail!(
                    "{} Say which: the first, the last, all of them, or the one at {}.",
                    several(&items),
                    clock(items[1].start)
                ),
            }
        }
    };
    Ok(chosen.iter().map(|item| item.id.clone()).collect())
}

pub(super) fn remove(edit: &mut Edit) -> Result<Report> {
    let what = edit.values.choice("what");
    match what {
        "zooms" => return unzoom(edit),
        "bars" => return unbar(edit),
        "blur" => return unblur(edit),
        _ => {}
    }
    let ids = match what {
        "sounds" => named(&edit.p, what).iter().map(|i| i.id.clone()).collect(),
        _ => Vec::new(),
    };
    let ids = if ids.is_empty() {
        meant(edit, what)?
    } else {
        ids
    };
    let items: Vec<&Item> = ids.iter().filter_map(|id| edit.p.item(id)).collect();
    let title = match (what, items.as_slice()) {
        (_, [one]) => match &one.body {
            ItemBody::Text(text) => {
                format!(
                    "Removed {}",
                    quote(&text.text.replace(['*', '\n'], " "), 40)
                )
            }
            ItemBody::Clip(clip) if what == "picture" => {
                format!("Removed {}", picture::file_name(&edit.p, &clip.asset))
            }
            _ if what == "sticker" && stickers::name(&edit.p, one).is_some() => {
                let name = stickers::name(&edit.p, one).unwrap_or_default();
                format!("Removed the {name} sticker")
            }
            _ => format!("Removed the {}", list::choice_label("remove", "what", what))
                .to_lowercase()
                .replacen('r', "R", 1),
        },
        ("sounds", all) => format!("Removed {}", count(all.len(), "sound effect")),
        (_, all) => {
            let label = list::choice_label("remove", "what", what).to_lowercase();
            format!("Removed {}", count(all.len(), &label))
        }
    };
    let starts: Vec<f64> = items.iter().map(|item| item.start).collect();
    let covered: Vec<(f64, f64)> = (items.iter())
        .filter(|item| what == "picture" && item.clip().is_some_and(|clip| clip.frame.is_none()))
        .map(|item| (item.start, item.end()))
        .collect();
    delete(edit, ids)?;
    if what != "sounds" {
        quiet_again(edit, &starts)?;
    }
    if !covered.is_empty() {
        // Whoever was under it is seen now, and a title may lie on the face.
        edit.find_faces()?;
        picture::keep_clear(edit, &covered)?;
    }
    edit.look_at = starts.first().copied();
    Ok((title, Some(String::new())))
}

fn delete(edit: &mut Edit, ids: Vec<String>) -> Result<()> {
    let ops: Vec<Op> = ids.into_iter().map(|item| Op::Delete { item }).collect();
    ops::apply_all(&mut edit.p, &ops)?;
    Ok(())
}

/// Takes out the small sounds of what came on at `starts` and is gone, unless something else comes
/// on there.
fn quiet_again(edit: &mut Edit, starts: &[f64]) -> Result<()> {
    /// As close as `add_sounds` puts them.
    const WITH: f64 = 0.2;
    let near = |a: f64, b: f64| (a - b).abs() < WITH;
    let over = |t: &&crate::project::Track| matches!(t.kind, TrackKind::Text | TrackKind::Overlay);
    let left: Vec<f64> = (edit.p.tracks.iter().filter(over))
        .flat_map(|track| track.items.iter().map(|item| item.start))
        .collect();
    let alone = |item: &&Item| {
        starts.iter().any(|start| near(*start, item.start))
            && !left.iter().any(|start| near(*start, item.start))
    };
    let ids = voice::effects(&edit.p).filter(alone);
    let ids = ids.map(|item| item.id.clone()).collect();
    delete(edit, ids)
}

fn unzoom(edit: &mut Edit) -> Result<Report> {
    let at = edit.values.seconds("at");
    let mut ops = Vec::new();
    let mut gone = 0;
    for item in &edit.p.main().items {
        let Some(clip) = item.clip() else { continue };
        let stays = |zoom: &&crate::project::Zoom| {
            let from = item.start + zoom.at;
            at.is_some_and(|at| !(from - 0.5..from + zoom.duration + 0.5).contains(&at))
        };
        let left: Vec<_> = clip.zooms.iter().filter(stays).collect();
        if left.len() < clip.zooms.len() {
            gone += clip.zooms.len() - left.len();
            edit.look_at.get_or_insert(item.start);
            ops.push(Op::Patch {
                item: item.id.clone(),
                patch: json!({ "zooms": left }),
            });
        }
    }
    if gone == 0 {
        return nothing("There are no zooms in this edit.");
    }
    ops::apply_all(&mut edit.p, &ops)?;
    Ok((
        format!("Removed {}", count(gone, "zoom")),
        Some(String::new()),
    ))
}

fn unbar(edit: &mut Edit) -> Result<Report> {
    if !picture::has_bars(&edit.p) {
        return nothing(
            "There are no black bars over the video. Those beside it go with “blur the sides”.",
        );
    }
    picture::remove_bars(&mut edit.p)?;
    edit.look_at = Some(edit.scene.at);
    Ok(("Removed the black bars".into(), Some(String::new())))
}

/// Every spot `hide_this` blurred, the blur behind people, or the one beside the video: the one
/// kind there is.
fn unblur(edit: &mut Edit) -> Result<Report> {
    let blurs = |item: &&Item| {
        matches!(item.body, ItemBody::Adjust(_)) && item.effects.iter().any(|e| e.fx == Fx::Blur)
    };
    let tracks = edit
        .p
        .tracks
        .iter()
        .filter(|t| t.kind == TrackKind::Overlay);
    let spots: Vec<String> = (tracks.flat_map(|track| &track.items).filter(blurs))
        .map(|item| item.id.clone())
        .collect();
    let behind = background::blurred(&edit.p);
    let beside = matches!(edit.p.canvas.backdrop, Some(Backdrop::Blur { .. }));
    match (!spots.is_empty(), behind, beside) {
        (true, false, false) => {
            let n = spots.len();
            edit.look_at = edit.p.item(&spots[0]).map(|item| item.start);
            delete(edit, spots)?;
            Ok((
                format!("Removed {}", count(n, "blurred spot")),
                Some(String::new()),
            ))
        }
        (false, true, false) => background::unblur(edit),
        (false, false, true) => {
            let canvas = Canvas {
                backdrop: None,
                ..edit.p.canvas.clone()
            };
            let op = Op::Set {
                path: "/canvas".into(),
                value: json!(canvas),
            };
            ops::apply(&mut edit.p, &op)?;
            Ok(("Removed the blurred sides".into(), Some(String::new())))
        }
        (false, false, false) => nothing("Nothing is blurred in this edit."),
        _ => bail!(
            "More than one thing is blurred. Say “unblur the background”, or select the spot and delete it."
        ),
    }
}

/// Gives a text other words and leaves everything else about it as it is.
pub(super) fn change(edit: &mut Edit) -> Result<Report> {
    let new = edit.values.text("text").expect("required");
    let what = edit.values.choice("what");
    if what == "captions" {
        return captions::rewrite(edit, &new);
    }
    if named(&edit.p, what).is_empty() {
        let label = list::choice_label("change_text", "what", what).to_lowercase();
        bail!(
            "There is no {} in this edit yet. Say “add a title {new}” to make one.",
            if what == "text" { "text" } else { &label }
        );
    }
    let ids = meant(edit, what)?;
    let mut old = String::new();
    for id in ids {
        let Some(ItemBody::Text(text)) = edit.p.item(&id).map(|item| &item.body) else {
            continue;
        };
        old = text.text.replace(['*', '\n'], " ");
        // "Maria Santos, host" is a name and what she does.
        let new = match text.preset {
            TextPreset::LowerThird => new.replacen(", ", "\n", 1),
            _ => new.clone(),
        };
        if text.text == new {
            return nothing("It says that already.");
        }
        let longer = new.chars().count() > text.text.chars().count();
        let op = Op::Patch {
            item: id.clone(),
            patch: json!({ "text": new }),
        };
        ops::apply(&mut edit.p, &op)?;
        if longer {
            text::settle(edit, &id, true)?;
        }
        let start = edit.p.item(&id).map(|item| item.start);
        edit.look_at = edit.look_at.or(start.map(|start| start + 0.5));
        edit.changed.push(id);
    }
    let (old, new) = apart(&old, &new);
    Ok((format!("Changed {old} to {new}"), Some(String::new())))
}

/// Two texts in quotes, short. Long ones begin where they differ, so that nobody reads the same
/// words twice.
fn apart(old: &str, new: &str) -> (String, String) {
    const MOST: usize = 30;
    let same = old.split(' ').zip(new.split(' '));
    let same = same.take_while(|(a, b)| a == b).count();
    let long = |text: &str| text.chars().count() > MOST;
    let short = |text: &str| match same > 1 && (long(old) || long(new)) {
        true => {
            let rest: Vec<&str> = text.split(' ').skip(same - 1).collect();
            quote(&format!("… {}", rest.join(" ")), MOST)
        }
        false => quote(text, MOST),
    };
    (short(old), short(new))
}

/// Moves something to another place on the picture.
pub(super) fn shift(edit: &mut Edit) -> Result<Report> {
    let (what, to) = (edit.values.choice("what"), edit.values.choice("to"));
    let label = list::choice_label("move", "what", what).to_lowercase();
    let way = match to {
        "top" => "to the top",
        "middle" => "to the middle",
        "bottom" => "to the bottom",
        "left" => "to the left",
        "right" => "to the right",
        "higher" => "up",
        "clear" => "off the face",
        _ => "down",
    };
    if what == "captions" {
        return captions::shift(edit, to, way);
    }
    let ids = meant(edit, what)?;
    edit.find_faces()?;
    let mut graphics = edit.graphics();
    for id in ids {
        let item = edit.p.item(&id).expect("just found");
        let look_at = item.start + (item.duration / 2.0).min(1.0);
        if to == "clear" && matches!(item.body, ItemBody::Text(_)) {
            text::settle(edit, &id, false)?;
        } else if !put_at(edit, &mut graphics, &id, &label, to)? {
            return nothing(format!("The {label} is there already."));
        }
        edit.look_at.get_or_insert(look_at);
        edit.changed.push(id);
    }
    Ok((format!("Moved the {label} {way}"), Some(String::new())))
}

/// Puts `id`, which people call `label`, where `to` says. Captions there make room for it. False
/// when it is there already.
pub(super) fn put_at(
    edit: &mut Edit,
    graphics: &mut Graphics,
    id: &str,
    label: &str,
    to: &str,
) -> Result<bool> {
    let item = edit.p.item(id).expect("just found").clone();
    let size = (edit.p.canvas.width, edit.p.canvas.height);
    let place = match &item.body {
        ItemBody::Text(_) => graphics.text_box(&edit.p.canvas, &item, size),
        ItemBody::Clip(clip) => clip.frame,
        ItemBody::Shape(shape) => shape.frame,
        _ => None,
    };
    let Some(now) = place else {
        bail!("The {label} fills the whole picture, so it cannot move.");
    };
    let next = aim(now, safe_area(&edit.p.canvas), to);
    if (next.x - now.x).abs() < 0.005 && (next.y - now.y).abs() < 0.005 {
        return Ok(false);
    }
    let middle = Point::new(next.x + next.w / 2.0, next.y + next.h / 2.0);
    let patch = match &item.body {
        ItemBody::Text(_) => json!({ "position": middle }),
        _ => json!({ "frame": next }),
    };
    let op = Op::Patch {
        item: id.into(),
        patch,
    };
    ops::apply(&mut edit.p, &op)?;
    let busy = edit.busy(graphics, item.start, item.end(), id);
    if busy
        .faces
        .iter()
        .any(|face| super::place::overlap(*face, next) > 0.002)
    {
        edit.warnings
            .push(format!("The {label} covers a face there."));
    }
    Ok(true)
}

/// `now` moved the way `to` says, inside `safe`, which apps do not cover.
fn aim(now: Rect, safe: Rect, to: &str) -> Rect {
    /// What "higher" and "lower" move by.
    const STEP: f32 = 0.12;
    let (left, right) = (safe.x, safe.x + safe.w - now.w);
    let (top, bottom) = (safe.y, safe.y + safe.h - now.h);
    let middle = |a: f32, b: f32| (a + b) / 2.0;
    let (x, y) = match to {
        "left" => (left, now.y),
        "right" => (right, now.y),
        "top" => (now.x, top),
        "bottom" => (now.x, bottom),
        "middle" => (middle(left, right), middle(top, bottom)),
        "higher" => (now.x, (now.y - STEP).max(top.min(now.y))),
        "lower" => (now.x, (now.y + STEP).min(bottom.max(now.y))),
        _ => (now.x, now.y),
    };
    Rect { x, y, ..now }
}
