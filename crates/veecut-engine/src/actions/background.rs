//! Blurring and taking away what is behind the people in the edit.

use std::time::Instant;

use anyhow::{Context, Result, bail};

use super::{Edit, Report, clock, nothing};
use crate::derive::{Job, Made};
use crate::matte::{self, Part};
use crate::project::{AssetKind, AssetRole, Backdrop, Color, Item, Project, SCENERY, TrackKind};
use crate::recipes;

pub(super) fn blur(edit: &mut Edit) -> Result<Report> {
    let amount = match edit.values.choice("strength") {
        "soft" => 0.3,
        "strong" => 0.7,
        "off" => return restore(edit),
        _ => 0.45,
    };
    let part = Chosen::of(edit);
    let before = edit.p.clone();
    let report = work(edit, &part, "Blurring the background", |job, p, part| {
        matte::blur_background(job, p, part, amount)
    })?;
    if edit.p.tracks == before.tracks {
        return nothing("The background is blurred like that already.");
    }
    Ok(report)
}

pub(super) fn remove(edit: &mut Edit) -> Result<Report> {
    let part = Chosen::of(edit);
    let picture = edit.file("file", AssetRole::Image)?;
    let color = edit.values.color("color");
    let behind = match (picture, color) {
        (Some(asset), _) => Some(Backdrop::Image { asset }),
        (None, Some(color)) => Some(plain(color, color)),
        // Black behind somebody looks like a mistake.
        (None, None) if edit.p.canvas.backdrop.is_none() => Some(plain(
            Color::rgb(0xF4, 0xF5, 0xF7),
            Color::rgb(0xC3, 0xC9, 0xD4),
        )),
        (None, None) => None,
    };
    let before = edit.p.clone();
    let report = work(edit, &part, "Taking the background away", |job, p, part| {
        matte::remove_background(job, p, part, behind)
    })?;
    if edit.p.tracks == before.tracks && edit.p.canvas == before.canvas {
        return nothing("The background is gone already.");
    }
    Ok(report)
}

/// Whether what is behind somebody is blurred.
pub(super) fn blurred(p: &Project) -> bool {
    let mut clips = p
        .tracks
        .iter()
        .flat_map(|t| &t.items)
        .filter_map(Item::clip);
    clips.any(|clip| clip.mask.as_ref().is_some_and(|mask| mask.blur > 0.0))
}

/// The background of a video without pictures: another color, and circles that stand still or are
/// gone.
pub(super) fn own(edit: &mut Edit) -> Result<Report> {
    let color = edit.values.color("color");
    let circles = edit.values.choice("circles");
    if edit.p.track(SCENERY).is_none() {
        bail!("Only a video without pictures and without a camera has a background of its own.");
    }
    if color.is_none() && circles == "keep" {
        bail!("Say a color, for example “make the background blue”.");
    }
    let before = edit.p.clone();
    recipes::change_scenery(&mut edit.p, color, circles)?;
    if edit.p == before {
        return nothing("The background is like that already.");
    }
    let light = |c: Color| 0.3 * f32::from(c.r) + 0.59 * f32::from(c.g) + 0.11 * f32::from(c.b);
    if color.is_some_and(|c| light(c) > 150.0) && light(edit.p.captions.color) > 150.0 {
        let say = "Light words are hard to read on that. Say “make the captions black”.";
        edit.warnings.push(say.into());
    }
    edit.look_at = Some(edit.scene.at);
    let title = match (color.map(super::understand::color_name), circles) {
        // A shade has no name to say.
        (Some(name), _) if name.starts_with('#') => "Changed the background color".into(),
        (Some(name), _) => format!("Made the background {name}"),
        (None, "none") => "Took the circles off the background".into(),
        (None, _) => "The background stands still".into(),
    };
    Ok((title, Some(String::new())))
}

/// Shows the background as it was filmed again, in the whole video.
pub(super) fn unblur(edit: &mut Edit) -> Result<Report> {
    let made = matte::restore_background(&edit.p, Part::Whole)?;
    take(edit, &Chosen::Whole, made)
}

fn plain(from: Color, to: Color) -> Backdrop {
    let angle = 90.0;
    Backdrop::Gradient { from, to, angle }
}

fn restore(edit: &mut Edit) -> Result<Report> {
    let part = Chosen::of(edit);
    match matte::restore_background(&edit.p, part.part()) {
        Ok(made) => take(edit, &part, made),
        Err(why) => nothing(why.to_string()),
    }
}

/// What the person means: the times they gave, a picture in picture they selected, or everything.
enum Chosen {
    Times(f64, f64),
    Clips(Vec<String>),
    Whole,
}

impl Chosen {
    fn of(edit: &Edit) -> Chosen {
        let (from, to) = (edit.values.seconds("from"), edit.values.seconds("to"));
        if from.is_some() || to.is_some() {
            return Chosen::Times(from.unwrap_or(0.0), to.unwrap_or(edit.length()));
        }
        // A clip of the main track is often selected without meaning anything by it.
        let above = |id: &&String| {
            edit.p.find(id).is_some_and(|(track, item)| {
                let track = &edit.p.tracks[track];
                let asset = track.items[item]
                    .clip()
                    .and_then(|clip| edit.p.asset(&clip.asset));
                track.kind == TrackKind::Overlay
                    && asset.is_some_and(|asset| asset.kind == AssetKind::Video)
            })
        };
        let picked: Vec<String> = (edit.scene.selection.iter())
            .filter(above)
            .cloned()
            .collect();
        if picked.is_empty() {
            Chosen::Whole
        } else {
            Chosen::Clips(picked)
        }
    }

    fn part(&self) -> Part<'_> {
        match self {
            Chosen::Times(from, to) => Part::Range(*from, *to),
            Chosen::Clips(ids) => Part::Clips(ids),
            Chosen::Whole => Part::Whole,
        }
    }
}

/// Says how long it will take, then runs `tool` and says how far it is.
fn work(
    edit: &mut Edit,
    part: &Chosen,
    doing: &str,
    tool: impl FnOnce(&mut Job, &Project, Part) -> Result<Made>,
) -> Result<Report> {
    if !matches!(part, Chosen::Clips(_)) {
        edit.find_faces()?;
    }
    let dir = edit.scene.dir();
    let time = |edit: &Edit| matte::estimate(&edit.p, dir, part.part());
    let mut estimate = time(edit)?;
    if estimate.download {
        matte::get_ready(edit.progress, edit.stop)?;
        estimate = time(edit)?;
    }
    if estimate.seconds > 0.0 {
        (edit.progress)(&format!("{doing} takes {}", estimate.text()));
    }
    let began = Instant::now();
    let mut said = 0;
    let progress = &mut *edit.progress;
    let mut job = Job {
        ws: edit.scene.ws,
        dir,
        stop: edit.stop,
        progress: &mut |done| {
            let tens = (done * 10.0) as u32 * 10;
            if tens <= said || tens >= 100 {
                return;
            }
            said = tens;
            let left = began.elapsed().as_secs_f64() * (1.0 - done) / done;
            let left = match left {
                // The first pieces are finished late and all at once.
                left if left < 5.0 || tens < 30 => String::new(),
                left if left < 60.0 => format!(", {} left", super::seconds(left)),
                left => format!(", {} min left", (left / 60.0).ceil()),
            };
            progress(&format!("{doing}: {tens}%{left}"));
        },
    };
    let made = tool(&mut job, &edit.p, part.part());
    // A stop is told the same way by every action.
    edit.gate()?;
    take(edit, part, made?)
}

fn take(edit: &mut Edit, part: &Chosen, made: Made) -> Result<Report> {
    let title = match made.said.split_once(". ") {
        Some((title, more)) => {
            edit.warnings.push(format!("{more}."));
            title.to_string()
        }
        None => made.said,
    };
    edit.p = made.project;
    let first = made.items.first().and_then(|id| edit.p.item(id));
    let first = first.context("no clip was changed")?;
    edit.look_at = Some(first.start + (first.duration / 2.0).min(1.0));
    edit.changed.extend(made.items);
    let detail = match part {
        Chosen::Times(from, to) => {
            format!("{} to {}", clock(*from), clock(to.min(edit.length())))
        }
        Chosen::Clips(ids) if ids.len() == 1 => "the selected clip".into(),
        Chosen::Clips(_) => "the selected clips".into(),
        Chosen::Whole => "the whole video".into(),
    };
    Ok((title, Some(detail)))
}
