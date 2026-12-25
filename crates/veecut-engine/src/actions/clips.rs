//! Tools for whole clips: a freeze, a clip backwards, ramps, a steady picture, the sound on its own
//! track, the beat, and how one clip hands over to the next.

use std::time::Instant;

use anyhow::{Context, Result, bail};
use serde_json::json;

use super::{Edit, NothingToDo, Report, clock, nothing, seconds, sound};
use crate::analyze::Beats;
use crate::derive::{self, Curve, Job, Made, Strength};
use crate::ops::{self, Op};
use crate::project::{
    Asset, AssetKind, AssetRole, Clip, Item, TrackKind, Transition, TransitionKind,
};
use crate::recipes::{self, count};

/// The clips an action works on.
pub(super) struct Chosen {
    pub ids: Vec<String>,
    /// Nobody pointed at a clip.
    pub whole: bool,
}

impl Edit<'_> {
    /// The clips `clips` means among those that `fits`: the selected ones, the one at the
    /// playhead for "this clip", or all of them.
    pub(super) fn chosen(&self, fits: impl Fn(TrackKind, &Clip, &Asset) -> bool) -> Chosen {
        let good = |id: &str| {
            self.p.find(id).is_some_and(|(t, i)| {
                let track = &self.p.tracks[t];
                track.items[i].clip().is_some_and(|clip| {
                    let asset = self.p.asset(&clip.asset);
                    asset.is_some_and(|asset| fits(track.kind, clip, asset))
                })
            })
        };
        let picked = || -> Vec<String> {
            let picked = self.scene.selection.iter().filter(|id| good(id));
            picked.cloned().collect()
        };
        let some = match self.values.given("clips") {
            Some("all") => Vec::new(),
            Some(_) if picked().is_empty() => {
                let at = self.p.main_at(self.scene.at.min(self.length() - 0.01));
                let here = at.map(|(_, item)| item.id.clone());
                return Chosen {
                    ids: here.into_iter().filter(|id| good(id)).collect(),
                    whole: false,
                };
            }
            _ => picked(),
        };
        if !some.is_empty() {
            return Chosen {
                ids: some,
                whole: false,
            };
        }
        let all = self
            .p
            .tracks
            .iter()
            .filter(|track| !track.hidden)
            .flat_map(|track| &track.items)
            .filter(|item| good(&item.id));
        Chosen {
            ids: all.map(|item| item.id.clone()).collect(),
            whole: true,
        }
    }

    /// "the whole video", "the clip at 0:05", "3 clips"
    pub(super) fn place(&self, chosen: &Chosen) -> String {
        match chosen.ids.as_slice() {
            _ if chosen.whole => "the whole video".into(),
            [one] => match self.p.item(one) {
                Some(item) => format!("the clip at {}", clock(item.start)),
                None => String::new(),
            },
            several => count(several.len(), "clip"),
        }
    }

    /// The selected clip people see, or the main clip at the playhead.
    fn one(&self) -> Result<String> {
        let shown = |id: &&String| {
            self.p.find(id).is_some_and(|(t, i)| {
                let track = &self.p.tracks[t];
                track.kind.is_visual() && track.items[i].clip().is_some()
            })
        };
        if let Some(id) = self.scene.selection.iter().find(shown) {
            return Ok(id.clone());
        }
        derive::clip_at(&self.p, self.scene.at.min(self.length())).map(str::to_string)
    }

    /// Where the asked stretch is: the words of `phrase`, or `from` and `to`. None when nobody
    /// gave one.
    pub(super) fn asked(&mut self, phrase: bool) -> Result<Option<(f64, f64)>> {
        if phrase && let Some(words) = self.values.text("phrase") {
            let at = self.scene.at;
            return self.said()?.once(&words, at).map(Some);
        }
        let end = self.length();
        let (from, to) = (self.values.seconds("from"), self.values.seconds("to"));
        if from.is_none() && to.is_none() {
            return Ok(None);
        }
        let (from, to) = (from.unwrap_or(0.0), to.unwrap_or(end).min(end));
        if to - from < 0.1 {
            bail!(
                "Choose a part inside the video, which is {} long.",
                clock(end)
            );
        }
        Ok(Some((from, to)))
    }

    /// Cuts a track at two moments and names the clips between them.
    pub(super) fn isolate(&mut self, track: &str, from: f64, to: f64) -> Result<Vec<String>> {
        let frame = self.p.canvas.frame();
        let (from, to) = (self.p.canvas.snap(from), self.p.canvas.snap(to));
        for at in [from, to] {
            let items = &self.p.track(track).context("the track is gone")?.items;
            // What a clip lends to a crossfade after its cut is not there to be split.
            let ends = items.iter().skip(1).map(|next| next.start);
            let mut on = items.iter().zip(ends.chain([f64::INFINITY]));
            if on.any(|(item, next)| item.start < at - frame && item.end().min(next) > at + frame) {
                let track = Some(track.to_string());
                ops::apply(&mut self.p, &Op::Split { at, track })?;
            }
        }
        let items = &self.p.track(track).context("the track is gone")?.items;
        let inside = |item: &&Item| {
            let middle = item.start + item.duration / 2.0;
            item.clip().is_some() && middle > from && middle < to
        };
        Ok(items.iter().filter(inside).map(|i| i.id.clone()).collect())
    }

    /// The one clip a tool plays differently: a part that was asked for, or [`Edit::one`].
    fn single(&mut self) -> Result<String> {
        let Some((from, to)) = self.asked(false)? else {
            return self.one();
        };
        let main = self.p.main().id.clone();
        let mut ids = self.isolate(&main, from, to)?;
        match ids.len() {
            1 => Ok(ids.remove(0)),
            _ => bail!(
                "There is a cut between {} and {}. Choose a part of one clip.",
                clock(from),
                clock(to)
            ),
        }
    }
}

/// What [`each`] did.
#[derive(Default)]
struct Tally {
    done: usize,
    /// What the tool said of the last clip.
    said: String,
    /// Why nothing was done to a clip, the first time.
    why: Option<String>,
}

/// Runs a clip tool on each clip in turn and says how far it is. A clip that needs nothing is
/// passed over; so is one the tool cannot work on, with a note, as long as another one worked.
fn each(
    edit: &mut Edit,
    doing: &str,
    ids: &[String],
    mut tool: impl FnMut(&mut Job, &crate::project::Project, &str) -> Result<Made>,
) -> Result<Tally> {
    let long = |edit: &Edit, id: &str| edit.p.item(id).map_or(0.0, |item| item.duration);
    let total: f64 = ids.iter().map(|id| long(edit, id)).sum();
    let began = Instant::now();
    let (mut before, mut told) = (0.0, 0);
    let mut tally = Tally::default();
    let mut failed: Vec<(f64, anyhow::Error)> = Vec::new();
    (edit.progress)(doing);
    for id in ids {
        edit.gate()?;
        let own = long(edit, id);
        let progress = &mut *edit.progress;
        let mut job = Job {
            ws: edit.scene.ws,
            dir: edit.scene.dir(),
            stop: edit.stop,
            progress: &mut |done| {
                let all = (before + done * own) / total.max(1e-6);
                let tens = (all * 10.0) as u32 * 10;
                if tens <= told || tens >= 100 {
                    return;
                }
                told = tens;
                let left = began.elapsed().as_secs_f64() * (1.0 - all) / all;
                let left = match left {
                    left if left < 5.0 => String::new(),
                    left if left < 60.0 => format!(", {} left", seconds(left)),
                    left => format!(", {} min left", (left / 60.0).ceil()),
                };
                progress(&format!("{doing}: {tens}%{left}"));
            },
        };
        let made = tool(&mut job, &edit.p, id);
        before += own;
        // A stop is told the same way by every action.
        edit.gate()?;
        let start = edit.p.item(id).map_or(0.0, |item| item.start);
        match made {
            Ok(made) => {
                edit.p = made.project;
                edit.changed.extend(made.items);
                edit.look_at.get_or_insert(start + (own / 2.0).min(0.5));
                tally.done += 1;
                tally.said = made.said;
            }
            Err(error) if error.is::<NothingToDo>() => {
                tally.why.get_or_insert(error.to_string());
            }
            Err(error) => failed.push((start, error)),
        }
    }
    if tally.done == 0 && !failed.is_empty() {
        return Err(failed.remove(0).1);
    }
    let mut reasons: Vec<(String, f64, usize)> = Vec::new();
    for (start, error) in failed {
        let why = error.to_string();
        match reasons.iter_mut().find(|(known, ..)| *known == why) {
            Some((_, _, clips)) => *clips += 1,
            None => reasons.push((why, start, 1)),
        }
    }
    for (why, first, clips) in reasons {
        let first = clock(first);
        edit.warnings.push(match clips {
            1 => format!("The clip at {first} stays as it is. {why}"),
            n => format!("{n} clips stay as they are, the first at {first}. {why}"),
        });
    }
    Ok(tally)
}

/// The title for `tally`: what the tool said of one clip, or `many` with their number.
fn title(edit: &mut Edit, tally: Tally, many: impl Fn(&str) -> String) -> Result<Report> {
    match tally.done {
        0 => nothing(tally.why.unwrap_or("There is nothing to do.".into())),
        1 => {
            // The first sentence is the title; what follows is worth a look.
            let title = match tally.said.split_once(". ") {
                Some((title, more)) => {
                    edit.warnings.push(format!("{more}."));
                    title.to_string()
                }
                None => tally.said,
            };
            Ok((title, None))
        }
        n => Ok((many(&count(n, "clip")), None)),
    }
}

fn films(kind: TrackKind, _: &Clip, asset: &Asset) -> bool {
    kind.is_visual() && asset.kind == AssetKind::Video && asset.role != AssetRole::Mask
}

fn main_films(kind: TrackKind, clip: &Clip, asset: &Asset) -> bool {
    kind == TrackKind::Main && films(kind, clip, asset)
}

fn strength(edit: &Edit) -> Strength {
    match edit.values.choice("strength") {
        "soft" => Strength::Light,
        "strong" => Strength::Strong,
        _ => Strength::Medium,
    }
}

pub(super) fn freeze(edit: &mut Edit) -> Result<Report> {
    let lasts = edit.values.seconds("seconds").unwrap_or(2.0);
    let end = edit.length();
    let at = match edit.values.text("phrase") {
        // Once it is said, so the voice stops between two words.
        Some(words) => {
            let at = edit.scene.at;
            edit.said()?.once(&words, at)?.1 + 0.05
        }
        None => edit.values.seconds("at").unwrap_or(edit.scene.at),
    };
    if at > end + 0.5 {
        bail!(
            "{} is past the end of the video, which is {} long.",
            clock(at),
            clock(end)
        );
    }
    let at = at.min(end);
    let id = derive::clip_at(&edit.p, at)?.to_string();
    let at = at.min(edit.p.item(&id).map_or(at, Item::end));
    let tally = each(edit, "Freezing the picture", &[id], |job, p, id| {
        derive::freeze(job, p, id, at, lasts)
    })?;
    edit.look_at = Some(at + (lasts / 2.0).min(0.5));
    Ok((tally.said, Some(format!("at {}", clock(at)))))
}

pub(super) fn reverse(edit: &mut Edit) -> Result<Report> {
    let id = edit.single()?;
    let sound = edit.values.choice("sound") == "on";
    let item = edit.p.item(&id).context("the clip is gone")?;
    let (from, to) = (item.start, item.end());
    let tally = each(edit, "Turning the clip round", &[id], |job, p, id| {
        derive::reverse(job, p, id, sound)
    })?;
    edit.look_at = Some(from);
    Ok((
        tally.said,
        Some(format!("{} to {}", clock(from), clock(to))),
    ))
}

pub(super) fn ramp(edit: &mut Edit) -> Result<Report> {
    let curve = match edit.values.choice("shape") {
        "none" => None,
        shape => Some(shape.parse::<Curve>()?),
    };
    let strength = strength(edit);
    let ids = if curve.is_none() && edit.scene.selection.is_empty() {
        edit.chosen(films).ids
    } else {
        vec![edit.single()?]
    };
    let doing = "Making the speed ramp";
    let tally = each(edit, doing, &ids, |job, p, id| {
        derive::ramp(job, p, id, curve, strength, false)
    })?;
    title(edit, tally, |n| format!("Took the ramp off {n}"))
}

pub(super) fn steady(edit: &mut Edit) -> Result<Report> {
    let off = edit.values.choice("strength") == "off";
    let strength = (!off).then(|| strength(edit));
    let ids = edit.chosen(films).ids;
    if ids.is_empty() {
        return nothing("There is no video here, only still pictures.");
    }
    let doing = "Stabilizing the picture";
    let tally = each(edit, doing, &ids, |job, p, id| {
        derive::steady(job, p, id, strength)
    })?;
    title(edit, tally, |n| {
        if off {
            format!("Put {n} back as filmed")
        } else {
            format!("Stabilized {n}")
        }
    })
}

pub(super) fn follow(edit: &mut Edit) -> Result<Report> {
    edit.find_faces()?;
    let ids = edit.chosen(main_films).ids;
    if ids.is_empty() {
        return nothing("There is no video here, only still pictures.");
    }
    let doing = "Finding you in the picture";
    let tally = each(edit, doing, &ids, derive::follow)?;
    let stills = derive::stills(&edit.p, edit.scene.dir(), &edit.changed);
    ops::apply_all(&mut edit.p, &stills)?;
    title(edit, tally, |n| format!("Followed you in {n}"))
}

pub(super) fn own_sound(edit: &mut Edit) -> Result<Report> {
    let ids = edit
        .chosen(|kind, clip, asset| kind == TrackKind::Main && asset.has_audio && !clip.muted)
        .ids;
    if ids.is_empty() {
        return nothing("The video has no sound of its own to take apart.");
    }
    let tally = each(edit, "Taking the sound apart", &ids, derive::sound)?;
    title(edit, tally, |n| {
        format!("Put the sound of {n} on its own track")
    })
}

/// The beats of the music under the edit, on the timeline.
fn beats(edit: &mut Edit) -> Result<Vec<f64>> {
    let bed = sound::beds(&edit.p).next().and_then(Item::clip);
    let song = bed.and_then(|clip| edit.p.asset(&clip.asset));
    let Some(song) = song else {
        bail!("There is no music in this edit yet. Add some first.");
    };
    let file = edit.p.asset_path(edit.scene.dir(), song);
    let song = song.id.clone();
    (edit.progress)("Listening for the beat");
    let beats: Beats = derive::beats(edit.scene.ws, &file)?;
    let mut on = derive::on_timeline(&edit.p, &song, &beats);
    let end = edit.length();
    on.retain(|at| *at < end);
    if on.is_empty() {
        bail!("This music has no steady beat.");
    }
    Ok(on)
}

pub(super) fn cut_to_beat(edit: &mut Edit) -> Result<Report> {
    let beats = beats(edit)?;
    let all = (0.0, edit.length());
    let (made, _) = derive::snap(&edit.p, edit.scene.dir(), &beats, all)?;
    edit.p = made.project;
    let first = made.items.first().and_then(|id| edit.p.item(id));
    edit.look_at = first.map(|item| item.start - 0.5);
    edit.changed = made.items;
    let title = match made.said.split_once(". ") {
        Some((title, more)) => {
            edit.warnings.push(format!("{more}."));
            title.to_string()
        }
        None => made.said,
    };
    Ok((title, Some(String::new())))
}

/// Cuts a video that plays to music twice as often.
pub(super) fn cut_faster(edit: &mut Edit) -> Result<Report> {
    if !recipes::speakers(&edit.p).is_empty() {
        return nothing("Somebody talks here. Say “cut the pauses” or “make it shorter” instead.");
    }
    let beats = beats(edit)?;
    (edit.progress)("Looking for more shots");
    let (ws, dir) = (edit.scene.ws, edit.scene.dir());
    let new = recipes::cut_twice_as_often(ws, dir, edit.stop, &mut edit.p, &beats)?;
    if new.is_empty() {
        return nothing("The cuts are as fast as the beat already.");
    }
    edit.look_at = edit.p.item(&new[0]).map(|item| item.start - 0.5);
    edit.changed = new;
    let cuts = count(edit.changed.len(), "cut");
    Ok((format!("Added {cuts}, on the beat"), Some(String::new())))
}

pub(super) fn beat_marks(edit: &mut Edit) -> Result<Report> {
    let beats = beats(edit)?;
    let made = derive::mark_beats(&edit.p, &beats, (0.0, edit.length()))?;
    if made.project.markers == edit.p.markers {
        return nothing("The beats are marked already.");
    }
    edit.p = made.project;
    edit.look_at = beats.first().copied();
    Ok((made.said, Some(String::new())))
}

pub(super) fn transition(edit: &mut Edit) -> Result<Report> {
    let kind = edit.values.choice("kind");
    let wanted = match kind {
        "none" => None,
        kind => {
            let kind: TransitionKind = serde_json::from_value(json!(kind))?;
            Some(Transition {
                kind,
                duration: kind.usual_length(edit.p.canvas.fps),
            })
        }
    };
    let label = super::list::choice_label("transition", "kind", kind);
    let items = &edit.p.main().items;
    if items.len() < 2 {
        return nothing("There is only one clip, so there is no cut for a transition.");
    }
    let at = edit.values.seconds("at");
    let one = (at.is_some() || edit.values.choice("cuts") == "here").then(|| {
        let picked = |item: &&Item| at.is_none() && edit.scene.selection.contains(&item.id);
        let near = |item: &&Item| (item.start - at.unwrap_or(edit.scene.at)).abs();
        let cuts = || items.iter().skip(1);
        let nearest = cuts().min_by(|a, b| near(a).total_cmp(&near(b)));
        cuts().find(picked).or(nearest).expect("two clips").clone()
    });
    let change = match &one {
        Some(item) => ops::one_cut(&edit.p, &item.id, wanted.as_ref()),
        None => ops::every_cut(&edit.p, wanted.as_ref()),
    };
    if wanted.is_some() && change.cuts == 0 {
        return nothing(match kind {
            "crossfade" => {
                "The clips are too short to blend, or nothing more was filmed after them."
            }
            _ => "The clips beside the cuts are too short for that.",
        });
    }
    if change.ops.is_empty() {
        return nothing(match kind {
            "none" => "There is no transition to remove.",
            _ => "The cuts have that already.",
        });
    }
    ops::apply_all(&mut edit.p, &change.ops)?;
    let changed = change.ops.iter().filter_map(|op| match op {
        Op::Patch { item, patch } if patch.get("transition").is_some() => Some(item.clone()),
        _ => None,
    });
    edit.changed = changed.collect();
    let first = edit.changed.first().and_then(|id| edit.p.item(id));
    edit.look_at = first.map(|item| item.start);
    if change.skipped > 0 {
        edit.warnings.push(format!(
            "{} the plain cut, because the clips there are too short.",
            match change.skipped {
                1 => "1 cut keeps".to_string(),
                n => format!("{n} cuts keep"),
            }
        ));
    }
    let place = match &one {
        Some(item) => format!("the cut at {}", clock(item.start)),
        None if wanted.is_some() => count(change.cuts, "cut"),
        None => "every cut".into(),
    };
    Ok((
        match wanted {
            Some(_) => format!("{label} on {place}"),
            None => format!("Took the transition off {place}"),
        },
        Some(String::new()),
    ))
}
