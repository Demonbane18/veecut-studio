//! The beats of a song, cuts that land on them, and marks to see them by.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use sha2::{Digest, Sha256};

use super::{EPS, Made, TimeMap, Tool, made, made_from};
use crate::actions::NothingToDo;
use crate::analyze::{self, Beats};
use crate::project::{AssetKind, Item, ItemBody, Marker, Project, TrackKind};
use crate::transcript::Transcript;
use crate::workspace::Workspace;
use crate::{fsutil, media, recipes, sfx, voices};

/// The beats of a song or of a video's sound, in seconds of the file. They are worked out once
/// and kept in the workspace. Those of music VeeCut made are known.
pub fn beats(ws: &Workspace, file: &Path) -> Result<Beats> {
    if let Some(known) = sfx::bed_beats(file) {
        return Ok(known);
    }
    let cache = cache(ws, file)?;
    if let Some(known) = read(&cache) {
        return Ok(known);
    }
    const RATE: u32 = 22_050;
    let found = analyze::beats(&media::pcm_mono(file, RATE, None)?, RATE);
    // Only a cache: a folder that cannot be written costs time, not the answer.
    if let Some(folder) = cache.parent()
        && fs::create_dir_all(folder).is_ok()
    {
        let _ = fsutil::write_atomic(&cache, &serde_json::to_vec(&found)?);
    }
    Ok(found)
}

/// [`beats`] without listening: None until somebody asked for them.
pub fn known_beats(ws: &Workspace, file: &Path) -> Option<Beats> {
    sfx::bed_beats(file).or_else(|| read(&cache(ws, file).ok()?))
}

fn read(cache: &Path) -> Option<Beats> {
    serde_json::from_slice(&fs::read(cache).ok()?).ok()
}

fn cache(ws: &Workspace, file: &Path) -> Result<PathBuf> {
    let meta = fs::metadata(file).with_context(|| format!("reading {}", file.display()))?;
    let changed = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .unwrap_or_default();
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let key = Sha256::digest(format!("1|{name}|{}|{}", meta.len(), changed.as_nanos()));
    let key: String = key.iter().take(8).map(|b| format!("{b:02x}")).collect();
    Ok(ws.root.join(".veecut/beats").join(format!("{key}.json")))
}

/// The beats of every clip on the timeline that plays asset `asset`, in timeline seconds.
pub fn on_timeline(project: &Project, asset: &str, beats: &Beats) -> Vec<f64> {
    let playing = project
        .tracks
        .iter()
        .flat_map(|t| &t.items)
        .filter_map(|item| Some((item, item.clip().filter(|c| c.asset == asset)?)));
    let mut all: Vec<f64> = playing
        .flat_map(|(item, clip)| {
            beats
                .beats
                .iter()
                .map(|beat| item.start + (beat - clip.src_in) / clip.speed)
                .filter(|t| *t >= item.start - EPS && *t < item.end() - EPS)
        })
        .collect();
    all.sort_by(f64::total_cmp);
    all
}

/// What [`snap`] did with the cuts of its range.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Snapped {
    pub moved: usize,
    /// On a beat before.
    pub on_beat: usize,
    /// Left where they are: too far from a beat, no footage left to move into, a word there, a
    /// freeze, or a picture that begins or ends with the cut.
    pub left: usize,
}

/// A cut moves at most this far.
const REACH: f64 = 0.5;
/// No clip gets shorter than this.
const SHORTEST: f64 = 0.2;

/// Moves the main-track cuts between timeline seconds `from` and `to` to the nearest beat. One
/// clip gets longer by what its neighbour gets shorter, so nothing else moves, the music least of
/// all. `dir` is the folder of the project.
pub fn snap(
    project: &Project,
    dir: &Path,
    beats: &[f64],
    (from, to): (f64, f64),
) -> Result<(Made, Snapped)> {
    ensure!(!beats.is_empty(), "There are no beats here to cut on.");
    // A freeze has to begin and end on the frame it holds.
    let frozen = |item: &Item| {
        let made = item.clip().and_then(|c| made_from(project, dir, &c.asset));
        made.is_some_and(|made| matches!(made.tool, Tool::Freeze { .. }))
    };
    let said = recipes::heard(dir, project).unwrap_or_default();
    let mut next = project.clone();
    let mut count = Snapped::default();
    let mut items = Vec::new();
    for right in 1..next.main().items.len() {
        let both = &next.main().items[right - 1..=right];
        // Where the next clip starts, also when the two crossfade from there on.
        let cut = both[1].start;
        if cut < from - EPS || cut > to + EPS {
            continue;
        }
        let frame = next.canvas.frame();
        let mut near: Vec<f64> = beats
            .iter()
            .map(|beat| next.canvas.snap(*beat) - cut)
            .filter(|by| by.abs() <= REACH)
            .collect();
        near.sort_by(|a, b| a.abs().total_cmp(&b.abs()));
        if near.first().is_some_and(|by| by.abs() < frame / 2.0) {
            count.on_beat += 1;
            continue;
        }
        // A picture beside or over the clip, such as the other half of a split screen, begins or
        // ends with it.
        let mut over = (next.tracks.iter()).filter(|track| track.kind == TrackKind::Overlay);
        let tied = over.any(|track| {
            let ends = |t: f64| (t - cut).abs() < frame / 2.0;
            let mut items = track.items.iter().filter(|item| item.clip().is_some());
            items.any(|item| ends(item.start) || ends(item.end()))
        });
        // The nearest beat, or the one on the other side when there is no footage that way.
        let held = tied || both.iter().any(frozen);
        let free = |by: &f64| !held && can_roll(&next, &said, right, *by);
        let Some(by) = near.into_iter().take(2).find(free) else {
            count.left += 1;
            continue;
        };
        roll(&mut next, right, by);
        count.moved += 1;
        items.push(next.main().items[right].id.clone());
    }
    if count.moved == 0 {
        let why = match count {
            Snapped {
                left: 0,
                on_beat: 0,
                ..
            } => "There are no cuts here.",
            Snapped { left: 0, .. } => "Every cut is on the beat already.",
            _ => "No cut here can move to a beat without losing words or running out of footage.",
        };
        bail!(NothingToDo(why.into()));
    }
    next.normalize();
    let cuts = |n: usize| format!("{n} cut{}", if n == 1 { "" } else { "s" });
    let mut said = format!("Moved {} to the beat", cuts(count.moved));
    if count.left > 0 {
        said += &format!(". {} could not move", cuts(count.left));
    }
    Ok((
        Made {
            said,
            items,
            moved: TimeMap::default(),
            project: made::checked(project, &next)?,
        },
        count,
    ))
}

/// Whether the cut before main-track clip `right` can move by `by` seconds. `said` are the words of
/// the recordings.
fn can_roll(p: &Project, said: &[Transcript], right: usize, by: f64) -> bool {
    let items = &p.main().items;
    let (left, right) = (&items[right - 1], &items[right]);
    let crossfade = (left.end() - right.start).max(0.0);
    let least = SHORTEST.max(2.0 * crossfade);
    if left.duration + by < least || right.duration - by < least {
        return false;
    }
    let spare = |item: &Item, before: bool| -> f64 {
        let Some(clip) = item.clip() else { return 0.0 };
        match p.asset(&clip.asset) {
            Some(asset) if asset.kind == AssetKind::Image => f64::INFINITY,
            Some(_) if before => clip.src_in / clip.speed,
            Some(asset) => (asset.duration - clip.src_out(item.duration)) / clip.speed,
            None => 0.0,
        }
    };
    if (by > 0.0 && spare(left, false) < by) || (by < 0.0 && spare(right, true) < -by) {
        return false;
    }
    // Moving a cut through somebody's words would swallow them, or bring back a piece of what was
    // cut out.
    let cut = right.start;
    let (from, to) = (cut.min(cut + by), cut.max(cut + by));
    let crosses = |a: f64, b: f64, (from, to): (f64, f64)| a < to - EPS && b > from + EPS;
    let shown = || {
        let tracks = p.tracks.iter().filter(|t| t.kind == TrackKind::Captions);
        let pages = tracks.flat_map(|t| &t.items);
        pages
            .filter_map(|item| match &item.body {
                ItemBody::Caption(caption) => Some((item.start, &caption.words)),
                _ => None,
            })
            .flat_map(|(at, words)| words.iter().map(move |w| (at + w.start, at + w.end)))
            .any(|(a, b)| crosses(a, b, (from, to)))
    };
    let spoken = |item: &Item| {
        let Some(clip) = (item.clip()).filter(|clip| voices::heard_on(p, p.main(), clip)) else {
            return false;
        };
        let Some(words) = said.iter().find(|words| words.asset == clip.asset) else {
            // The captions are all there is to go by.
            return shown();
        };
        let source = |t: f64| clip.src_in + (t - item.start) * clip.speed;
        let part = (source(from), source(to));
        (words.words.iter()).any(|w| crosses(w.start, w.end, part))
    };
    !spoken(left) && !spoken(right)
}

/// Moves the cut before main-track clip `right` by `by` seconds.
fn roll(p: &mut Project, right: usize, by: f64) {
    let items = &mut p.main_mut().items;
    items[right - 1].duration += by;
    let item = &mut items[right];
    item.start += by;
    item.duration -= by;
    if let Some(clip) = item.clip_mut() {
        clip.src_in = (clip.src_in + by * clip.speed).max(0.0);
        for zoom in &mut clip.zooms {
            zoom.at -= by;
        }
    }
}

/// The note on a beat's mark.
const BEAT: &str = "Beat";

/// Marks the beats between timeline seconds `from` and `to` on the timeline, in place of the marks
/// that were there.
pub fn mark_beats(project: &Project, beats: &[f64], (from, to): (f64, f64)) -> Result<Made> {
    let inside = |t: f64| t >= from - EPS && t <= to + EPS;
    let mut next = project.clone();
    next.markers.retain(|m| m.note != BEAT || !inside(m.at));
    let marks: Vec<Marker> = beats
        .iter()
        .filter(|t| inside(**t))
        .map(|&at| Marker {
            at,
            note: BEAT.into(),
            // A note is open until somebody deals with it. This one asks for nothing.
            done: true,
            region: None,
            items: Vec::new(),
            words: Vec::new(),
        })
        .collect();
    ensure!(!marks.is_empty(), "There are no beats here.");
    let said = format!("Marked {} beats", marks.len());
    next.markers.extend(marks);
    next.normalize();
    Ok(Made {
        said,
        items: Vec::new(),
        moved: TimeMap::default(),
        project: made::checked(project, &next)?,
    })
}
