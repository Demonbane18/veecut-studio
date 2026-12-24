//! Words on screen: the hook, titles, a name tag and the end card, all clear of the face.

use anyhow::Result;

use super::{Edit, Report, nothing, quote};
use crate::graphics::safe_area;
use crate::ops::{self, Op};
use crate::project::{Anim, Item, ItemBody, Point, TextPreset, TrackKind};
use crate::recipes;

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

/// Takes out what the new text stands in for.
fn replace(edit: &mut Edit, old: Vec<String>) -> Result<()> {
    let ops: Vec<Op> = old.into_iter().map(|item| Op::Delete { item }).collect();
    ops::apply_all(&mut edit.p, &ops)?;
    Ok(())
}

/// The line `add_hook` uses when nobody typed one.
pub(super) fn best_hook(said: &super::said::Said) -> Option<String> {
    recipes::hook_from(&said.words).map(|(text, _)| text)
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
    let text = edit.values.text("text").expect("required");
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
    put(
        edit,
        &text,
        TextPreset::Title,
        (at, lasts),
        (Anim::Pop, Anim::Fade),
        Point::new(safe.x + safe.w / 2.0, safe.y + safe.h * 0.3),
    )?;
    Ok((
        format!("Added {}", quote(&text, 40)),
        Some(format!("at {}", super::clock(at))),
    ))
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
    let at = edit
        .values
        .seconds("at")
        .unwrap_or_else(|| after_hook.min((edit.length() - 4.0).max(0.0)));
    let safe = safe_area(&edit.p.canvas);
    put(
        edit,
        &text,
        TextPreset::LowerThird,
        (at, 4.0),
        (Anim::SlideRight, Anim::Fade),
        Point::new(safe.x + safe.w * 0.35, safe.y + safe.h * 0.83),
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
