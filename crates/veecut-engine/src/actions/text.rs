//! Words on screen: the hook, titles, a name tag and the end card, all clear of the face.

use anyhow::Result;
use serde_json::json;

use super::said::Said;
use super::{Edit, Report, Scene, cameras, captions, nothing, quote};
use crate::graphics::{Graphics, safe_area};
use crate::ops::{self, Op};
use crate::project::{
    Anim, Canvas, Item, ItemBody, Point, Project, Rect, SCENERY, Text, TextPreset, TextStyle,
    TrackKind, VideoKind,
};
use crate::{recipes, stickers};

/// Adds text and moves it clear of the face. Returns the item's id.
fn put(
    edit: &mut Edit,
    text: &str,
    (preset, style): (TextPreset, Option<TextStyle>),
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
            style,
            anim_in: Some(anims.0),
            anim_out: Some(anims.1),
            track: None,
        },
    )?;
    let id = done.items[0].clone();
    edit.place_text(&id, prefer, false)?;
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

/// Those of [`written`] that a person means by "the text": not the "7× SPEED" a first cut puts there.
pub(super) fn meant(p: &Project) -> impl Iterator<Item = (&Item, &Text)> {
    written(p).filter(|(_, text)| {
        text.preset != TextPreset::Label || !text.text.ends_with(recipes::SPEED_LABEL)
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
            settle(edit, &id, false)?;
        }
        edit.changed.push(id);
    }
    Ok(())
}

/// Moves a text that may reach a face now off it, to the nearest free place. `stays`: only a little.
pub(super) fn settle(edit: &mut Edit, id: &str, stays: bool) -> Result<()> {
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
        edit.place_text(id, middle, stays)?;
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

/// The largest letters for the lines of a promo, a share of the height: about two words on a line in
/// a tall video, and nearly all of a line in a wide one.
fn promo_letters(canvas: &Canvas) -> f32 {
    match canvas.width as f32 / canvas.height.max(1) as f32 {
        ..0.7 => 0.062,
        ..1.2 => 0.075,
        _ => 0.085,
    }
}

/// The one size for all lines of a promo on this canvas.
pub(crate) fn promo_size(lines: &[String], canvas: &Canvas) -> f32 {
    let texts: Vec<Text> = (lines.iter())
        .map(|line| Text {
            text: line.clone(),
            preset: TextPreset::Title,
            ..Text::default()
        })
        .collect();
    crate::graphics::one_size(&texts, canvas, promo_letters(canvas))
}

/// Gives the lines of a promo, which have one size, the one for the new shape of the video.
pub(super) fn in_new_shape(edit: &mut Edit) -> Result<()> {
    if edit.p.kind != VideoKind::Promo {
        return Ok(());
    }
    let lines: Vec<(String, String, Option<f32>)> = written(&edit.p)
        .filter(|(_, text)| matches!(text.preset, TextPreset::Title | TextPreset::Cta))
        .map(|(item, text)| (item.id.clone(), text.text.clone(), text.style.size))
        .collect();
    let same = lines.windows(2).all(|pair| pair[0].2 == pair[1].2);
    if lines.len() < 2 || !same || lines[0].2.is_none() {
        return Ok(());
    }
    let texts: Vec<String> = lines.iter().map(|line| line.1.clone()).collect();
    let size = promo_size(&texts, &edit.p.canvas);
    let ops: Vec<Op> = lines
        .into_iter()
        .map(|(item, ..)| Op::Patch {
            item,
            patch: json!({ "style": { "size": size } }),
        })
        .collect();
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
        (TextPreset::Hook, None),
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
    let (at, lasts) = edit.time_for(at, lasts)?;
    let safe = safe_area(&edit.p.canvas);
    let id = put(
        edit,
        &text,
        (TextPreset::Title, None),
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
        (TextPreset::LowerThird, None),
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
    edit.find_faces()?;
    let mut graphics = edit.graphics();
    let start = (end - lasts).max(0.0);
    // After the caption that is there, when that is soon over. It is on for a moment longer than
    // its words.
    let mut pages = graphics.caption_placements(&edit.p).into_iter();
    let there = pages.find(|page| page.start < start && page.end > start);
    let over = there.map(|page| page.end);
    let start = over
        .filter(|over| *over < start + 0.35 * lasts)
        .unwrap_or(start);
    let asked = lasts;
    let lasts = end - start;
    let mut said = |p: &Project| -> Vec<Rect> {
        let pages = graphics.caption_placements(p).into_iter();
        let pages = pages.filter(|page| page.end > start + 0.2);
        pages.map(|page| page.bounds).collect()
    };
    let before = said(&edit.p);
    // Letters of its own, larger than those of the captions, or it reads as one more line of them.
    let captions = match captions::shown(&edit.p) {
        true => crate::graphics::asked_size(&edit.p.captions),
        false => 0.0,
    };
    let style = TextStyle {
        font: Some("Anton".into()),
        size: Some((captions * 1.4).max(0.075)),
        ..TextStyle::unboxed()
    };
    let safe = safe_area(&edit.p.canvas);
    let prefer = Point::new(safe.x + safe.w / 2.0, safe.y + safe.h * 0.3);
    let card = put(
        edit,
        &text,
        (TextPreset::Cta, Some(style)),
        (start, lasts),
        (Anim::Pop, Anim::None),
        prefer,
    )?;
    let mut detail = format!("last {}", super::seconds(lasts));
    if said(&edit.p) != before {
        if edit.p.main().items.is_empty() && edit.p.track(SCENERY).is_some() {
            // Without a camera the voice is the video, and the card comes after its last word.
            let (ws, dir) = (edit.scene.ws, edit.scene.dir());
            let later = [
                Op::Move {
                    item: card.clone(),
                    start: Some(end),
                    track: None,
                    index: None,
                },
                Op::Patch {
                    item: card.clone(),
                    patch: json!({ "duration": asked }),
                },
            ];
            ops::apply_all(&mut edit.p, &later)?;
            let voices = recipes::heard(dir, &edit.p)?;
            recipes::go_on(ws, &mut edit.p, dir, end, &voices)?;
            edit.place_text(&card, prefer, false)?;
            edit.look_at = Some(end + asked / 2.0);
            detail = "after the last word".into();
        } else {
            // There is no room for both, and the card has the last word.
            let tail = crate::captions::TAIL;
            crate::captions::rework(&mut edit.p, |_, to| (to > start - tail).then_some(None));
            detail.push_str(", without captions");
            edit.warnings.push(format!(
                "The captions of the last {} are gone: there is no room for both.",
                super::seconds(lasts)
            ));
        }
    }
    Ok((
        format!("Added the end card {}", quote(&text, 40)),
        Some(detail),
    ))
}
