//! Words on screen: the hook, titles, a name tag and the end card, all clear of the face.

use anyhow::Result;
use serde_json::json;

use super::said::Said;
use super::{Edit, Report, Scene, cameras, captions, nothing, quote};
use crate::graphics::{Graphics, safe_area};
use crate::ops::{self, Op};
use crate::project::{
    Anim, Item, ItemBody, Point, Project, Text, TextPreset, TextStyle, TrackKind,
};
use crate::{recipes, stickers};

/// Adds text and moves it clear of the face. Returns the item's id.
fn put(
    edit: &mut Edit,
    text: &str,
    preset: TextPreset,
    (start, duration): (f64, f64),
    anims: (Anim, Anim),
    prefer: Point,
) -> Result<String> {
    edit.find_faces()?;
    let start = start.clamp(0.0, (edit.length() - 0.5).max(0.0));
    let duration = duration.min(edit.length() - start).max(0.3);
    let done = ops::apply(
        &mut edit.p,
        &Op::AddText {
            text: text.into(),
            start,
            duration,
            preset,
            position: Some(prefer),
            style: None,
            anim_in: Some(anims.0),
            anim_out: Some(anims.1),
            track: None,
        },
    )?;
    let id = done.items[0].clone();
    edit.place_text(&id, prefer)?;
    edit.changed.push(id.clone());
    edit.look_at = Some(start + (duration / 2.0).min(1.0));
    Ok(id)
}

fn texts<'e>(edit: &'e Edit, preset: TextPreset) -> impl Iterator<Item = &'e Item> {
    edit.p
        .tracks
        .iter()
        // One with an effect stands on an overlay track.
        .filter(|track| matches!(track.kind, TrackKind::Text | TrackKind::Overlay))
        .flat_map(|track| &track.items)
        .filter(move |item| matches!(&item.body, ItemBody::Text(text) if text.preset == preset))
}

/// The words somebody put on the picture. Captions are none of them, and no sticker is.
pub(super) fn written(p: &Project) -> impl Iterator<Item = (&Item, &Text)> {
    let tracks = p.tracks.iter().filter(|track| !track.hidden);
    tracks
        .flat_map(|track| &track.items)
        .filter(|item| !stickers::is_sticker(p, item))
        .filter_map(|item| match &item.body {
            ItemBody::Text(text) if !text.text.trim().is_empty() => Some((item, text)),
            _ => None,
        })
}

/// Changes the style of all of them. `clear` moves those that reach a face now off it.
fn style_all(edit: &mut Edit, styles: Vec<(String, TextStyle)>, clear: bool) -> Result<()> {
    for (id, style) in styles {
        let op = Op::Patch {
            item: id.clone(),
            patch: json!({ "style": style }),
        };
        ops::apply(&mut edit.p, &op)?;
        let item = edit.p.item(&id).expect("just changed");
        let middle = item.start + (item.duration / 2.0).min(1.0);
        edit.look_at.get_or_insert(middle);
        if clear {
            settle(edit, &id)?;
        }
        edit.changed.push(id);
    }
    Ok(())
}

/// Moves a text that may reach a face now off it, to the nearest free place.
pub(super) fn settle(edit: &mut Edit, id: &str) -> Result<()> {
    edit.find_faces()?;
    let Some(item) = edit.p.item(id) else {
        return Ok(());
    };
    // A callout points at a place, so it stays.
    let points = matches!(&item.body, ItemBody::Text(t) if t.preset == TextPreset::Callout);
    let size = (edit.p.canvas.width, edit.p.canvas.height);
    let now = edit.graphics().text_box(&edit.p.canvas, item, size);
    if let Some(now) = now.filter(|_| !points) {
        let middle = Point::new(now.x + now.w / 2.0, now.y + now.h / 2.0);
        edit.place_text(id, middle)?;
    }
    Ok(())
}

pub(super) fn resize(edit: &mut Edit, bigger: bool) -> Result<Report> {
    let (by, word) = if bigger {
        (1.25, "bigger")
    } else {
        (0.8, "smaller")
    };
    let new: Vec<(String, TextStyle)> = written(&edit.p)
        .filter_map(|(item, text)| {
            let now = Graphics::text_size(text, &edit.p.canvas);
            let size = (now * by).clamp(0.015, 0.3);
            let style = TextStyle {
                size: Some((size * 1000.0).round() / 1000.0),
                ..text.style.clone()
            };
            ((size - now).abs() > 0.001).then(|| (item.id.clone(), style))
        })
        .collect();
    if new.is_empty() {
        return nothing(match written(&edit.p).next() {
            None => "There is no title in this edit.".to_string(),
            Some(_) => format!("The titles cannot get any {word}."),
        });
    }
    style_all(edit, new, bigger)?;
    Ok((format!("Made the titles {word}"), Some(String::new())))
}

/// The titles in the letters of a caption look, or in another color.
pub(super) fn restyle(edit: &mut Edit) -> Result<Report> {
    let color = edit.values.color("color");
    let named = edit.values.given("style");
    let look =
        (named.is_some() || color.is_none()).then(|| captions::look(edit.values.choice("style")));
    let new: Vec<(String, TextStyle)> = written(&edit.p)
        .map(|(item, text)| {
            let mut style = text.style.clone();
            if let Some(look) = &look {
                style.font = Some(look.font.clone());
                style.uppercase = Some(look.uppercase);
                (style.color, style.accent) = (Some(look.color), Some(look.highlight));
            }
            style.color = color.or(style.color);
            (item.id.clone(), text.style.clone(), style)
        })
        .filter(|(_, old, new)| old != new)
        .map(|(id, _, new)| (id, new))
        .collect();
    if new.is_empty() {
        return nothing(match written(&edit.p).next() {
            None => "There is no title in this edit.",
            Some(_) => "The titles already look like that.",
        });
    }
    // Another font can be wider.
    style_all(edit, new, look.is_some())?;
    let title = match (named, color) {
        (None, Some(color)) => format!("Titles in {}", super::understand::color_name(color)),
        _ => format!(
            "{} titles",
            captions::look_name(edit.values.choice("style"))
        ),
    };
    Ok((title, Some(String::new())))
}

/// Takes out what the new text stands in for.
fn replace(edit: &mut Edit, old: Vec<String>) -> Result<()> {
    let ops: Vec<Op> = old.into_iter().map(|item| Op::Delete { item }).collect();
    ops::apply_all(&mut edit.p, &ops)?;
    Ok(())
}

/// The line `add_hook` uses when nobody typed one.
pub(super) fn best_hook(said: &Said) -> Option<String> {
    recipes::hook_from(&said.words).map(|(text, _)| text)
}

/// What a title says that nobody gave words: the best line that was said, when VeeCut knows the
/// words already and it is not on screen yet.
pub fn title_line(scene: &Scene) -> Option<String> {
    let said = Said::saved(scene.dir(), scene.project);
    let line = said.as_ref().and_then(best_hook);
    let line = line.filter(|line| written(scene.project).all(|(_, text)| text.text != *line));
    line.map(|line| line.replace('*', ""))
}

pub(super) fn hook(edit: &mut Edit) -> Result<Report> {
    let text = match edit.values.text("text") {
        Some(text) => text,
        None => {
            let said = edit.said()?;
            best_hook(&said).ok_or_else(|| {
                anyhow::anyhow!(
                    "No short sentence in this edit works as a hook. Type one: add hook “…”."
                )
            })?
        }
    };
    let old = texts(edit, TextPreset::Hook)
        .filter(|item| item.start < 1.0)
        .map(|item| item.id.clone())
        .collect();
    replace(edit, old)?;
    let safe = safe_area(&edit.p.canvas);
    put(
        edit,
        &text,
        TextPreset::Hook,
        (0.0, 3.0),
        (Anim::Pop, Anim::Fade),
        Point::new(safe.x + safe.w / 2.0, safe.y + safe.h * 0.25),
    )?;
    Ok((
        format!("Added the hook {}", quote(&text.replace('*', ""), 40)),
        Some(String::new()),
    ))
}

pub(super) fn title(edit: &mut Edit) -> Result<Report> {
    let text = match edit.values.text("text") {
        Some(text) => text,
        // In the app it is there to be typed over. Elsewhere nobody asks for one without words.
        None => title_line(edit.scene).unwrap_or_else(|| "Your title".into()),
    };
    let at = edit.values.seconds("at").unwrap_or(edit.scene.at);
    let lasts = edit.values.seconds("seconds").unwrap_or(3.0);
    if at > edit.length() - 0.3 {
        anyhow::bail!(
            "{} is past the end of the video, which is {} long.",
            super::clock(at),
            super::clock(edit.length())
        );
    }
    let safe = safe_area(&edit.p.canvas);
    let id = put(
        edit,
        &text,
        TextPreset::Title,
        (at, lasts),
        (Anim::Pop, Anim::Fade),
        Point::new(safe.x + safe.w / 2.0, safe.y + safe.h * 0.3),
    )?;
    let place = edit.values.choice("place");
    if place != "top" {
        let mut graphics = edit.graphics();
        super::added::put_at(edit, &mut graphics, &id, "title", place)?;
    }
    Ok((
        format!("Added {}", quote(&text.replace('*', ""), 40)),
        Some(format!("at {}", super::clock(at))),
    ))
}

/// When the person on the main track is seen from `from` on: the first moment without another
/// picture over all of it, and for how many of `lasts` seconds. `from` when there is none.
pub(super) fn seen(p: &Project, from: f64, lasts: f64) -> (f64, f64) {
    /// Long enough to read a name.
    const READ: f64 = 1.5;
    let mut over: Vec<(f64, f64)> = (p.tracks.iter())
        .filter(|track| track.kind == TrackKind::Overlay && !track.hidden)
        .flat_map(|track| &track.items)
        .filter(|item| (item.clip()).is_some_and(|clip| clip.frame.is_none() && !clip.cut_out()))
        .map(|item| (item.start, item.end()))
        .collect();
    over.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut at = from;
    for &(start, end) in &over {
        if start - at >= READ {
            break;
        }
        at = at.max(end);
    }
    let next = over
        .iter()
        .map(|&(start, _)| start)
        .find(|&start| start > at);
    let until = next.unwrap_or(f64::MAX).min(super::length(p));
    match until - at >= READ {
        true => (at, lasts.min(until - at)),
        false => (from, lasts),
    }
}

pub(super) fn name_tag(edit: &mut Edit) -> Result<Report> {
    let name = edit.values.text("name").expect("required");
    let role = edit.values.text("role").unwrap_or_default();
    let text = if role.is_empty() {
        name.clone()
    } else {
        format!("{name}\n{role}")
    };
    // Once people have seen who it is: after the hook, while the speaker is on screen.
    let after_hook = texts(edit, TextPreset::Hook)
        .chain(texts(edit, TextPreset::Title))
        .filter(|item| item.start < 1.0)
        .map(Item::end)
        .fold(0.5, f64::max);
    let same = |item: &&Item| {
        let ItemBody::Text(text) = &item.body else {
            return false;
        };
        let line = text.text.lines().next().unwrap_or_default();
        line.trim().eq_ignore_ascii_case(name.trim())
    };
    let own = texts(edit, TextPreset::LowerThird).find(same).cloned();
    let safe = safe_area(&edit.p.canvas);
    let mut side = 0.35;
    let (at, lasts) = match (edit.values.seconds("at"), own) {
        (Some(at), _) => (at, 4.0),
        // Asked again, with a role perhaps: it stays when it was.
        (None, Some(own)) => {
            if matches!(&own.body, ItemBody::Text(now) if now.text == text) {
                return nothing("That name tag is there already.");
            }
            let when = (own.start, own.duration);
            replace(edit, vec![own.id])?;
            when
        }
        (None, None) => {
            edit.find_faces()?;
            let from = after_hook.min((edit.length() - 4.0).max(0.0));
            let tags: Vec<f64> = texts(edit, TextPreset::LowerThird)
                .map(|item| item.start + item.duration / 2.0)
                .collect();
            match cameras::introduce(edit, &name, from, &tags)? {
                Some(found) => {
                    if found.x.is_some_and(|x| x > 0.55) {
                        side = 0.65;
                    }
                    if found.unsure {
                        edit.warnings.push(format!(
                            "VeeCut does not know faces. Check that it is {name} at {}.",
                            super::clock(found.at)
                        ));
                    }
                    (found.at, found.lasts)
                }
                None => seen(&edit.p, from, 4.0),
            }
        }
    };
    put(
        edit,
        &text,
        TextPreset::LowerThird,
        (at, lasts),
        (Anim::SlideRight, Anim::Fade),
        Point::new(safe.x + safe.w * side, safe.y + safe.h * 0.83),
    )?;
    Ok((
        format!("Added a name tag for {name}"),
        Some(format!("at {}", super::clock(at))),
    ))
}

pub(super) fn end_card(edit: &mut Edit) -> Result<Report> {
    let text = edit.values.text("text").expect("has a default");
    let lasts = edit.values.seconds("seconds").unwrap_or(3.0);
    let end = edit.length();
    let old: Vec<String> = texts(edit, TextPreset::Cta)
        .filter(|item| item.end() > end - 1.0)
        .map(|item| item.id.clone())
        .collect();
    let same = old.iter().any(|id| {
        matches!(edit.p.item(id).map(|item| &item.body), Some(ItemBody::Text(t)) if t.text == text)
    });
    if same {
        return nothing("That end card is already there.");
    }
    replace(edit, old)?;
    let safe = safe_area(&edit.p.canvas);
    put(
        edit,
        &text,
        TextPreset::Cta,
        ((end - lasts).max(0.0), lasts),
        (Anim::Pop, Anim::None),
        Point::new(safe.x + safe.w / 2.0, safe.y + safe.h * 0.53),
    )?;
    Ok((
        format!("Added the end card {}", quote(&text, 40)),
        Some(format!("last {}", super::seconds(lasts))),
    ))
}
