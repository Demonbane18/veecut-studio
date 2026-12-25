//! The Editor API. Every change to a project, whether it comes from the CLI, the MCP server, the
//! desktop editor or an agent, is one of these operations. Ops are plain JSON, for example
//! `{"op":"cut_range","from":2.0,"to":3.5}`, and atomic: an op either applies fully and leaves a
//! valid project, or returns an error and changes nothing.

use anyhow::{Context, Result, anyhow, bail};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::LazyLock;

use crate::graphics;
use crate::project::{
    Anim, AssetKind, AssetRole, Clip, Item, ItemBody, MAX_MOTION_KEYS, Marker, Point, Project,
    Rect, SCENERY, Text, TextPreset, TextStyle, Track, TrackKind, Transition, TransitionKind, Word,
    Zoom, check_speed,
};
use crate::render::math::pose_at;
use crate::voices;

mod beds;
mod carry;
mod clock;
mod crossfades;
mod cuts;
mod place;
mod split;

pub(crate) use beds::{is_bed, play_on};
pub use carry::along;
pub(crate) use crossfades::Crossfades;
pub(crate) use cuts::each_cut;
pub use cuts::{EveryCut, every_cut, longest, one_cut};
pub use place::{added, free_track, time_for};
pub(crate) use split::Side;

const EPS: f64 = 1e-6;
/// Times are read and written with three decimals, so nearer than this is the same moment.
pub(crate) const ROUNDED: f64 = 1e-3;
/// A split nearer than this to the edge of a main clip, or than half a frame, splits nothing.
const BESIDE: f64 = 0.02;

/// Seconds in which music comes in and goes out.
pub(crate) const MUSIC_FADE: f64 = 1.5;

fn punch() -> f32 {
    1.12
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
// A misspelled field would otherwise be dropped and the op applied without it.
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Op {
    /// Remove the timeline range [from, to) from every track and close the gap (ripple).
    /// A range past the end stops there.
    CutRange { from: f64, to: f64 },
    /// Split items at a timeline time. Without `track`, every item crossing `at` is split.
    Split {
        at: f64,
        #[serde(default)]
        track: Option<String>,
    },
    /// Move an item's timeline edges. On the main track the change ripples through every track:
    /// trimmed time is cut everywhere (captions, text, music stay in sync), added time makes room.
    /// A crossfade goes when the end of its first clip is trimmed.
    Trim {
        item: String,
        #[serde(default)]
        start: Option<f64>,
        #[serde(default)]
        end: Option<f64>,
    },
    /// Move an item. Main-track clips move by `index` (their position in the sequence) and take
    /// their captions, titles, overlays, sounds and notes along; music stays. Other items move by
    /// `start`. `track` moves the item to another track.
    Move {
        item: String,
        #[serde(default)]
        start: Option<f64>,
        #[serde(default)]
        track: Option<String>,
        #[serde(default)]
        index: Option<usize>,
    },
    /// Delete an item. Deleting a main-track clip also cuts its stretch of time from every
    /// other track, so everything after it stays in sync.
    Delete { item: String },
    /// Copy an item and place the copy right after it (on the main track, later items on every
    /// track move along).
    Duplicate { item: String },
    /// Put part of an asset on a track. Defaults: the track that suits the asset's role, the
    /// end of the main track (or `start`), and the rest of the asset (3 s for images). Music
    /// stops where the rest of the edit ends.
    AddClip {
        asset: String,
        #[serde(default)]
        track: Option<String>,
        #[serde(default)]
        start: Option<f64>,
        #[serde(default)]
        index: Option<usize>,
        #[serde(default)]
        src_in: f64,
        #[serde(default)]
        duration: Option<f64>,
        /// Placement on the canvas (overlay tracks); omit to fill the canvas. With only `w` and
        /// `h` the clip goes where it covers no face.
        #[serde(default, deserialize_with = "place")]
        #[schemars(with = "Option<Place>")]
        frame: Option<Rect>,
        #[serde(default)]
        volume: Option<f32>,
        /// Music beds: dip under speech.
        #[serde(default)]
        duck: Option<bool>,
    },
    /// Put a fully specified item on a track. The id must be new.
    AddItem { track: String, item: Item },
    /// Add on-screen text. Wrap words in *asterisks* to draw them in the accent color. Without
    /// `position` it goes to the usual place of its preset, or beside it when a face is there.
    AddText {
        text: String,
        start: f64,
        duration: f64,
        #[serde(default)]
        preset: TextPreset,
        #[serde(default)]
        position: Option<Point>,
        #[serde(default)]
        style: Option<TextStyle>,
        #[serde(default)]
        anim_in: Option<Anim>,
        #[serde(default)]
        anim_out: Option<Anim>,
        #[serde(default)]
        track: Option<String>,
    },
    /// Zoom the main-track picture at a timeline time. `ease` 0 is an instant punch-in.
    AddZoom {
        at: f64,
        duration: f64,
        #[serde(default = "punch")]
        scale: f32,
        #[serde(default)]
        focus: Option<Point>,
        #[serde(default)]
        ease: f64,
    },
    /// Play a clip faster (2) or slower (0.5). It keeps showing the same part of its file, so
    /// its length changes. On the main track everything after it moves along, and captions, text,
    /// overlays and sounds over it stay with the picture. Speeds run from 0.05 to 16.
    SetSpeed { item: String, speed: f64 },
    /// JSON merge patch (RFC 7386) on one item, for example
    /// `{"op":"patch","item":"clip-3","patch":{"volume":0.5}}`, or `{"words":"The new line"}` for
    /// what a caption says; VeeCut gives each word its time.
    Patch { item: String, patch: Value },
    /// Set any project value by JSON pointer, for example
    /// `{"op":"set","path":"/captions/position","value":0.3}`.
    Set { path: String, value: Value },
    /// Pin a note to a moment.
    AddMarker { at: f64, note: String },
    /// Add a track. The new track draws on top of the existing ones.
    AddTrack {
        kind: TrackKind,
        #[serde(default)]
        name: Option<String>,
    },
}

/// Part of the canvas. Leave out `x`, `y` or both for a place clear of the speaker's face.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Place {
    x: Option<f32>,
    y: Option<f32>,
    w: f32,
    h: f32,
}

/// A side nobody gave is not a number until the op applies.
fn place<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Option<Rect>, D::Error> {
    let place = Option::<Place>::deserialize(from)?;
    Ok(place.map(|place| Rect {
        x: place.x.unwrap_or(f32::NAN),
        y: place.y.unwrap_or(f32::NAN),
        w: place.w,
        h: place.h,
    }))
}

impl Op {
    pub fn name(&self) -> &'static str {
        match self {
            Op::CutRange { .. } => "cut_range",
            Op::Split { .. } => "split",
            Op::Trim { .. } => "trim",
            Op::Move { .. } => "move",
            Op::Delete { .. } => "delete",
            Op::Duplicate { .. } => "duplicate",
            Op::AddClip { .. } => "add_clip",
            Op::AddItem { .. } => "add_item",
            Op::AddText { .. } => "add_text",
            Op::AddZoom { .. } => "add_zoom",
            Op::SetSpeed { .. } => "set_speed",
            Op::Patch { .. } => "patch",
            Op::Set { .. } => "set",
            Op::AddMarker { .. } => "add_marker",
            Op::AddTrack { .. } => "add_track",
        }
    }
}

/// What an op did, in words an agent can relay, plus the ids it created or changed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Applied {
    pub summary: String,
    pub items: Vec<String>,
}

fn applied(summary: impl Into<String>, items: Vec<String>) -> Applied {
    Applied {
        summary: summary.into(),
        items,
    }
}

/// Applies one op atomically.
pub fn apply(project: &mut Project, op: &Op) -> Result<Applied> {
    let mut next = project.clone();
    let done = apply_checked(&mut next, op)?;
    next.version = next.save_version();
    *project = next;
    Ok(done)
}

/// Applies a batch atomically: all of them or none. Unchanged patches are not listed.
/// Every time in the batch means the edit as it was before the batch.
pub fn apply_all(project: &mut Project, ops: &[Op]) -> Result<Vec<Applied>> {
    if ops.is_empty() {
        return Ok(Vec::new());
    }
    let mut next = project.clone();
    let mut clock = clock::Clock::new();
    let mut out = Vec::with_capacity(ops.len());
    for (i, op) in ops.iter().enumerate() {
        let done = clock
            .apply(project, &mut next, op)
            .with_context(|| format!("op {} ({})", i + 1, op.name()))?;
        if !matches!(op, Op::Patch { .. }) || !done.items.is_empty() {
            out.push(done);
        }
    }
    next.version = next.save_version();
    *project = next;
    Ok(out)
}

/// Refuses what a list of ops put behind the end of the video, where it would only make a long
/// stretch without a picture. `touched` are the items the list named. An item may start where the
/// one before it ends, so a title or an end card can follow the last clip.
pub fn check_starts(before: &Project, after: &Project, touched: &[String]) -> Result<()> {
    if after.main().items.is_empty() {
        return Ok(());
    }
    let moved = |item: &&Item| {
        let was = before.item(&item.id).map(|was| was.start);
        touched.contains(&item.id) && was.is_none_or(|was| (was - item.start).abs() > EPS)
    };
    let others = after.tracks.iter().skip(1).filter(|t| t.id != SCENERY);
    let others = others.flat_map(|track| &track.items);
    // Times are shown with one decimal, so the end may have been read a little late.
    const LATE: f64 = 0.1;
    let (mut placed, there): (Vec<&Item>, Vec<&Item>) = others.partition(moved);
    placed.sort_by(|a, b| a.start.total_cmp(&b.start));
    let ends = there.iter().map(|item| item.end());
    let mut end = ends.fold(main_end(after), f64::max);
    for item in placed {
        if item.start > end + LATE {
            bail!(
                "{} would start at {:.1} s, past the end of the video, which is {end:.1} s long",
                item.id,
                item.start
            );
        }
        end = end.max(item.end());
    }
    Ok(())
}

/// How long the video goes on after its last picture. 0 for an edit without any, which is made of
/// text on a plain ground.
pub fn without_picture(p: &Project) -> f64 {
    let pictures = p.tracks.iter().filter(|track| !track.hidden);
    let pictures = pictures.filter(|t| matches!(t.kind, TrackKind::Main | TrackKind::Overlay));
    let pictures = pictures.filter(|t| t.id != SCENERY);
    let pictures = pictures.flat_map(|track| &track.items);
    let pictures = pictures.filter(|item| !matches!(item.body, ItemBody::Adjust(_)));
    pictures
        .map(Item::end)
        .reduce(f64::max)
        .map_or(0.0, |end| p.duration() - end)
}

/// Whether an op can cut, move or stretch time on the main track.
fn moves_time(op: &Op) -> bool {
    matches!(
        op,
        Op::CutRange { .. }
            | Op::Split { .. }
            | Op::Trim { .. }
            | Op::Move { .. }
            | Op::Delete { .. }
            | Op::Duplicate { .. }
            | Op::AddClip { .. }
            | Op::SetSpeed { .. }
    )
}

fn apply_checked(project: &mut Project, op: &Op) -> Result<Applied> {
    let mut fades = Crossfades::default();
    if moves_time(op) {
        fades = Crossfades::lift(project);
    }
    let done = match op {
        Op::Trim {
            item,
            start,
            end: Some(end),
        } => {
            let end = Some(fades.trimmed(item, *end));
            let (item, start) = (item.clone(), *start);
            apply_inner(project, &Op::Trim { item, start, end })?
        }
        _ => apply_inner(project, op)?,
    };
    // `normalize` moves a start before 0 to 0, which would shift or stretch what the op asked
    // for, so an item the op placed there is refused. Main-track starts are computed instead.
    for (ti, ii) in done.items.iter().filter_map(|id| project.find(id)) {
        let item = &project.tracks[ti].items[ii];
        if ti > 0 && !(item.start >= 0.0) {
            bail!(
                "at /tracks/{ti}/items/{ii}/start: {} would start {} at {}s, before the timeline begins at 0s",
                op.name(),
                item.id,
                item.start
            );
        }
    }
    fades.put_back(project);
    project.normalize();
    crate::recipes::retime(project);
    project.validate().with_context(|| {
        let mut problem = format!("{} would leave the project invalid", op.name());
        // A new speed over the old length asks for more or less of the file than before.
        if let Op::Patch { item, patch } = op
            && patch.get("duration").is_none()
            && let Some(speed) = patch.get("speed").and_then(Value::as_f64)
            && check_speed("", item, speed).is_ok()
        {
            problem += &format!(
                " (to play the same part of the file faster or slower, use {{\"op\":\"set_speed\",\"item\":{item:?},\"speed\":{speed}}})"
            );
        }
        problem
    })?;
    Ok(done)
}

/// Parses one op, a JSON array of ops, or JSON lines. Errors name the line, never echo it.
/// `captions.size` is another way to write the path `/captions/size`.
pub fn parse_ops(text: &str) -> Result<Vec<Op>> {
    let mut ops: Vec<Op> = if text.trim_start().starts_with('[') {
        serde_json::from_str(text.trim()).context("ops must be a JSON array of op objects")?
    } else {
        text.lines()
            .enumerate()
            .filter(|(_, l)| !l.trim().is_empty())
            .map(|(i, l)| {
                serde_json::from_str(l.trim())
                    .with_context(|| format!("line {} is not a valid op", i + 1))
            })
            .collect::<Result<_>>()?
    };
    // Here and not where a path is followed: what may not be set is refused by its path.
    for op in &mut ops {
        if let Op::Set { path, .. } = op
            && !path.is_empty()
            && !path.starts_with('/')
        {
            let dotted = path.trim_start_matches(['$', '.']);
            *path = match dotted.contains('/') {
                true => format!("/{dotted}"),
                false => format!("/{}", dotted.replace('.', "/")),
            };
        }
    }
    Ok(ops)
}

/// `patch` with timed words where it has plain text for those of a caption.
fn with_word_times(item: &Item, patch: &Value) -> Result<Value> {
    let mut patch = patch.clone();
    if let ItemBody::Caption(caption) = &item.body
        && let Some(text) = patch.get("words").and_then(Value::as_str)
    {
        let words: Vec<String> = text.split_whitespace().map(String::from).collect();
        if words.is_empty() {
            bail!("patch field /words: a caption needs words; use delete to take it off");
        }
        let length = patch.get("duration").and_then(Value::as_f64);
        let length = length.unwrap_or(item.duration);
        let words = crate::subtitles::reworded(&caption.words, words, length);
        patch["words"] = serde_json::to_value(words)?;
    }
    Ok(patch)
}

fn apply_inner(p: &mut Project, op: &Op) -> Result<Applied> {
    match op {
        Op::CutRange { from, to } => cut_range(p, *from, *to),
        Op::Split { at, track } => {
            let tracks: Vec<usize> = match track {
                Some(id) => vec![p.track_index(id).ok_or_else(|| no_track(id))?],
                None => (0..p.tracks.len()).collect(),
            };
            let mut ids = Vec::new();
            let at = &on_edge(p, *at, (p.canvas.frame() / 2.0).min(BESIDE));
            for ti in tracks {
                // No word is cut out here, so a caption keeps the word that is said at that moment.
                let at = word_at(&p.tracks[ti], *at)
                    .map_or(*at, |(a, b)| if (a + b) / 2.0 < *at { b } else { a });
                ids.extend(split_track_at(p, ti, at));
            }
            if ids.is_empty() {
                bail!("nothing crosses {at:.3}s, so there is nothing to split");
            }
            Ok(applied(
                format!("split {} item(s) at {at:.3}s", ids.len()),
                ids,
            ))
        }
        Op::Trim { item, start, end } => {
            let (ti, ii) = p.find(item).ok_or_else(|| no_item(item))?;
            let it = &p.tracks[ti].items[ii];
            let (s0, e0) = (it.start, it.end());
            let (s, e) = (start.unwrap_or(s0), end.unwrap_or(e0));
            if e - s <= EPS {
                bail!("trim would leave {item} with no length");
            }
            let trimmed = slice(it, s, e);
            let picture = main_end(p);
            p.tracks[ti].items[ii] = trimmed;
            if ti == 0 {
                // The main track is magnetic, so its edges move every other track with it: time
                // trimmed off is cut from every track, time added makes room on every track.
                // Work from the later edge first so earlier times stay valid.
                if e < e0 - EPS {
                    cut_tracks(p, e, e0, false);
                } else if e > e0 + EPS {
                    ripple_insert(p, e0, e - e0, picture);
                }
                if s > s0 + EPS {
                    cut_tracks(p, s0, s, false);
                } else if s < s0 - EPS {
                    ripple_insert(p, s0, s0 - s, picture + e - e0);
                }
            }
            Ok(applied(
                format!("trimmed {item} to {s:.3}s–{e:.3}s"),
                vec![item.clone()],
            ))
        }
        Op::Move {
            item,
            start,
            track,
            index,
        } => move_item(p, item, *start, track.as_deref(), *index),
        Op::Delete { item } => {
            let (ti, ii) = p.find(item).ok_or_else(|| no_item(item))?;
            let removed = p.tracks[ti].items.remove(ii);
            if ti == 0 {
                // Closing the gap on the main track takes the matching time out of every track,
                // so captions and music stay in sync.
                cut_tracks(p, removed.start, removed.end(), false);
            } else {
                split::fill_again(p, &removed);
            }
            Ok(applied(format!("deleted {item}"), vec![item.clone()]))
        }
        Op::Duplicate { item } => {
            let (ti, ii) = p.find(item).ok_or_else(|| no_item(item))?;
            let mut copy = p.tracks[ti].items[ii].clone();
            copy.id = p.new_id(prefix(&copy));
            // Otherwise dragging the original in Studio would drag its copy along.
            copy.group = None;
            let id = copy.id.clone();
            if ti == 0 {
                if let Some(c) = copy.clip_mut() {
                    c.transition = None;
                }
                let picture = main_end(p);
                p.tracks[0].items.insert(ii + 1, copy);
                let (at, len) = (p.tracks[0].items[ii].end(), p.tracks[0].items[ii].duration);
                ripple_insert(p, at, len, picture);
            } else {
                copy.start = p.tracks[ti].items[ii].end();
                p.tracks[ti].items.push(copy);
            }
            Ok(applied(format!("duplicated {item} as {id}"), vec![id]))
        }
        Op::AddClip {
            asset,
            track,
            start,
            index,
            src_in,
            duration,
            frame,
            volume,
            duck,
        } => {
            let a = p
                .asset(asset)
                .ok_or_else(|| anyhow!("no asset {asset:?}; add the file first"))?
                .clone();
            if a.kind == AssetKind::Lut {
                bail!("{asset} is a color file; set it as a filter instead of adding a clip");
            }
            let ti = match track {
                Some(id) => p.track_index(id).ok_or_else(|| no_track(id))?,
                None => default_track(p, a.kind, a.role)?,
            };
            let dur = match (duration, a.kind) {
                (Some(d), _) => *d,
                (None, AssetKind::Image) => 3.0,
                (None, _) => a.duration - src_in,
            };
            if dur <= EPS {
                bail!(
                    "the clip would have no length (src_in {src_in}s, asset {:.3}s)",
                    a.duration
                );
            }
            let mut clip = Clip::new(asset.clone(), *src_in);
            let dur = if a.role == AssetRole::Music && p.tracks[ti].kind == TrackKind::Audio {
                let room = music_room(p, start.unwrap_or(0.0))?;
                if dur > room + EPS {
                    clip.fade_out = MUSIC_FADE.min(room / 2.0);
                }
                dur.min(room)
            } else {
                dur
            };
            let at = start.unwrap_or(0.0);
            clip.frame = frame.map(|frame| graphics::place_picture(p, frame, (at, at + dur)));
            if let Some(v) = volume {
                clip.volume = *v;
            }
            clip.duck = duck.unwrap_or(a.role == AssetRole::Music);
            let id = p.new_id("clip");
            let item = Item::new(id.clone(), start.unwrap_or(0.0), dur, ItemBody::Clip(clip));
            if ti == 0 {
                let items = &p.tracks[0].items;
                let at = match (index, start) {
                    (Some(i), _) => (*i).min(items.len()),
                    (None, Some(s)) => items
                        .iter()
                        .position(|it| it.start >= s - EPS)
                        .unwrap_or(items.len()),
                    (None, None) => items.len(),
                };
                insert_main(p, at, item);
            } else {
                p.tracks[ti].items.push(item);
            }
            let track_id = p.tracks[ti].id.clone();
            Ok(applied(
                format!("added {id} ({dur:.3}s of {asset}) on {track_id}"),
                vec![id],
            ))
        }
        Op::AddItem { track, item } => {
            let ti = p.track_index(track).ok_or_else(|| no_track(track))?;
            p.tracks[ti].items.push(item.clone());
            Ok(applied(
                format!("added {} on {track}", item.id),
                vec![item.id.clone()],
            ))
        }
        Op::AddText {
            text,
            start,
            duration,
            preset,
            position,
            style,
            anim_in,
            anim_out,
            track,
        } => {
            let ti = match track {
                Some(id) => p.track_index(id).ok_or_else(|| no_track(id))?,
                None => p
                    .track_of_kind(TrackKind::Text)
                    .map(Ok)
                    .unwrap_or_else(|| add_track(p, TrackKind::Text, None))?,
            };
            let id = p.new_id("text");
            // A name tag and an end card come without a box, unless one was asked for.
            let mut style = style.clone().unwrap_or_default();
            if style.background.is_none() {
                let new = preset.new_style();
                style.background = new.background;
                style.stroke = style.stroke.or(new.stroke);
            }
            let mut text = Text {
                text: text.clone(),
                preset: *preset,
                style,
                position: *position,
                anim_in: anim_in.unwrap_or(preset.default_anim()),
                anim_out: anim_out.unwrap_or(preset.default_anim()),
                ..Default::default()
            };
            let mut place = "";
            if text.position.is_none() {
                let resize = text.style.size.is_none();
                graphics::clear_text(p, &mut text, (*start, start + duration), resize);
                if text.position.is_some() {
                    place = ", where there is room";
                }
            }
            let item = Item::new(id.clone(), *start, *duration, ItemBody::Text(text));
            p.tracks[ti].items.push(item);
            Ok(applied(
                format!("added {id} at {start:.3}s for {duration:.3}s{place}"),
                vec![id],
            ))
        }
        Op::AddZoom {
            at,
            duration,
            scale,
            focus,
            ease,
        } => {
            let (ii, item) = p
                .main_at(*at)
                .ok_or_else(|| anyhow!("no main-track clip at {at:.3}s"))?;
            let (rel, room) = (at - item.start, item.end() - at);
            let id = item.id.clone();
            let zoom = Zoom {
                at: rel,
                duration: duration.min(room),
                scale: *scale,
                focus: *focus,
                ease: *ease,
            };
            p.tracks[0].items[ii]
                .clip_mut()
                .expect("main track holds clips")
                .zooms
                .push(zoom);
            Ok(applied(
                format!("zoom {scale}x on {id} at {at:.3}s"),
                vec![id],
            ))
        }
        Op::SetSpeed { item, speed } => set_speed(p, item, *speed),
        Op::Patch { item, patch } => {
            let (ti, ii) = p.find(item).ok_or_else(|| no_item(item))?;
            let original = &p.tracks[ti].items[ii];
            let patch = with_word_times(original, patch)?;
            let mut value = serde_json::to_value(original)?;
            merge_patch(&mut value, &patch);
            let schema = item_patch_schema(&value)?;
            validate_patch_fields(&patch, schema, schema, "")?;
            let patched: Item =
                serde_json::from_value(value).context("the patch does not fit this item")?;
            if patched.id != *item {
                bail!("patch field /id: expected the unchanged item id {item:?}");
            }
            if patched == *original {
                return Ok(applied(format!("no change to {item}"), Vec::new()));
            }
            let was = original.clip().and_then(|clip| clip.transition.clone());
            p.tracks[ti].items[ii] = patched;
            if ti == 0 && patch.get("over_still").is_none() {
                blend(p, ii, was)?;
            }
            Ok(applied(format!("patched {item}"), vec![item.clone()]))
        }
        Op::Set { path, value } => {
            check_path(path)?;
            let mut doc = serde_json::to_value(&*p)?;
            set_pointer(&mut doc, path, value.clone())?;
            let new: Project =
                serde_json::from_value(doc).with_context(|| format!("{path} cannot be {value}"))?;
            let old = std::mem::replace(p, new);
            if path.starts_with("/tracks/0/items/") && path.contains("/transition") {
                for (ii, item) in old.main().items.iter().enumerate() {
                    blend(p, ii, item.clip().and_then(|clip| clip.transition.clone()))?;
                }
            }
            Ok(applied(format!("set {path} = {value}"), Vec::new()))
        }
        Op::AddMarker { at, note } => {
            p.markers.push(Marker {
                at: *at,
                note: note.clone(),
                done: false,
                region: None,
                items: Vec::new(),
                words: Vec::new(),
            });
            Ok(applied(format!("marker at {at:.3}s"), Vec::new()))
        }
        Op::AddTrack { kind, name } => {
            let ti = add_track(p, *kind, name.as_deref())?;
            let id = p.tracks[ti].id.clone();
            Ok(applied(format!("added track {id}"), vec![id]))
        }
    }
}

/// Main clip `ii` was given another transition than the one it `was` in with. A crossfade that
/// comes, goes or changes takes no time: the clip before it lends the footage, and the captions
/// and the sound stay with the picture. See [`every_cut`].
fn blend(p: &mut Project, ii: usize, was: Option<Transition>) -> Result<()> {
    let fades = |transition: &Option<Transition>| {
        (transition.as_ref()).is_some_and(|own| own.kind == TransitionKind::Crossfade)
    };
    let Some(clip) = p.tracks[0].items[ii].clip_mut() else {
        return Ok(());
    };
    if ii == 0 || clip.transition == was || !(fades(&clip.transition) || fades(&was)) {
        return Ok(());
    }
    let wanted = std::mem::replace(&mut clip.transition, was);
    p.normalize();
    let id = p.main().items[ii].id.clone();
    let change = one_cut(p, &id, wanted.as_ref());
    if wanted.is_some() && change.cuts == 0 {
        bail!(
            "there is no room for this transition on the cut before {id}: a clip beside it is too short, or its file has nothing left to blend with"
        );
    }
    for op in &change.ops {
        apply_inner(p, op)?;
        p.normalize();
    }
    Ok(())
}

/// Where the edit ends without its music, which plays under it and never makes it longer.
pub(crate) fn end_without_music(p: &Project) -> f64 {
    let music = |item: &Item| {
        let asset = item.clip().and_then(|clip| p.asset(&clip.asset));
        asset.is_some_and(|asset| asset.role == AssetRole::Music)
    };
    (p.tracks.iter().filter(|track| track.id != SCENERY))
        .flat_map(|track| &track.items)
        .filter(|item| !music(item))
        .map(Item::end)
        .fold(0.0, f64::max)
}

/// How long music from `start` can play before the edit ends. An edit that starts from its song
/// has no end yet.
fn music_room(p: &Project, start: f64) -> Result<f64> {
    let end = end_without_music(p);
    if end > 0.0 && start >= end - EPS {
        bail!("the edit ends at {end:.3}s, so music from {start:.3}s would play over nothing");
    }
    Ok(if end > 0.0 {
        end - start
    } else {
        f64::INFINITY
    })
}

fn no_item(id: &str) -> anyhow::Error {
    anyhow!("no item {id:?} in this project")
}

fn no_track(id: &str) -> anyhow::Error {
    anyhow!("no track {id:?} in this project")
}

fn prefix(item: &Item) -> &'static str {
    match item.body {
        ItemBody::Clip(_) => "clip",
        ItemBody::Text(_) => "text",
        ItemBody::Caption(_) => "cap",
        ItemBody::Shape(_) => "shape",
        ItemBody::Adjust(_) => "adjust",
    }
}

fn add_track(p: &mut Project, kind: TrackKind, name: Option<&str>) -> Result<usize> {
    let (stem, default_name) = match kind {
        TrackKind::Main => bail!("a project has exactly one main track"),
        TrackKind::Overlay => ("overlay", "Overlay"),
        TrackKind::Text => ("text-track", "Text"),
        TrackKind::Captions => ("captions-track", "Captions"),
        TrackKind::Audio => ("audio", "Audio"),
    };
    let id = p.new_id(stem);
    p.tracks.push(Track {
        id,
        kind,
        name: name.unwrap_or(default_name).into(),
        muted: false,
        hidden: false,
        locked: false,
        items: Vec::new(),
    });
    Ok(p.tracks.len() - 1)
}

/// The track a new clip of this asset goes on when the caller does not say.
fn default_track(p: &mut Project, kind: AssetKind, role: AssetRole) -> Result<usize> {
    let named = |p: &Project, id: &str, kind: TrackKind| {
        p.track_index(id)
            .filter(|&i| p.tracks[i].kind == kind)
            .or_else(|| p.track_of_kind(kind))
    };
    let found = match (kind, role) {
        (AssetKind::Audio, AssetRole::Sfx) => named(p, "sfx", TrackKind::Audio),
        (AssetKind::Audio, _) => named(p, "music", TrackKind::Audio),
        (_, AssetRole::Source) => Some(0),
        _ => named(p, "broll", TrackKind::Overlay),
    };
    match found {
        Some(i) => Ok(i),
        None if kind == AssetKind::Audio => add_track(p, TrackKind::Audio, None),
        None => add_track(p, TrackKind::Overlay, None),
    }
}

/// A copy of `item` covering the timeline range [from, to). The range may extend past the
/// item's edges (trimming outward); validation then checks the source is long enough.
pub(crate) fn slice(item: &Item, from: f64, to: f64) -> Item {
    let off = from - item.start;
    let dur = to - from;
    let mut out = item.clone();
    out.start = from;
    out.duration = dur;
    let keeps_head = off.abs() <= EPS;
    let keeps_tail = (to - item.end()).abs() <= EPS;
    if let Some(motion) = &mut out.motion
        && !motion.keys.is_empty()
    {
        motion.keys.retain_mut(|key| {
            let end_relative = keeps_tail && key.t < 0.0;
            let local = if end_relative {
                key.time(dur)
            } else {
                key.time(item.duration) - off
            };
            if end_relative {
                // End-relative keys remain anchored to the retained end.
                return off <= 0.0 || local != 0.0;
            }
            // When the end is cut off, keep each key's original phase on the left
            // instead of pulling the former ending animation up to the cut.
            key.t = if local < 0.0 { local - dur } else { local };
            off <= 0.0 || local > 0.0
        });
        if off > 0.0 {
            // ponytail: retain the cut pose, then restart the destination key's easing.
            // Preserving the entire sliced curve would need a stored phase per segment.
            let at = motion.keys.partition_point(|key| key.time(dur) < 0.0);
            if motion.keys.len() < MAX_MOTION_KEYS {
                motion.keys.insert(at, pose_at(item, off).key(0.0));
            } else if at > 0 {
                // At capacity, replace a pre-start key with the cut pose. If all keys
                // are later, their first pose already holds at the new start.
                motion.keys[at - 1] = pose_at(item, off).key(0.0);
            }
        }
    }
    match &mut out.body {
        ItemBody::Clip(c) => {
            c.src_in = (c.src_in + off * c.speed).max(0.0);
            if !keeps_head {
                c.fade_in = 0.0;
                c.transition = None;
            }
            if !keeps_tail {
                c.fade_out = 0.0;
            }
            if let Some(anim) = &mut c.anim {
                if !keeps_head {
                    anim.enter = Anim::None;
                }
                if !keeps_tail {
                    anim.exit = Anim::None;
                }
            }
            c.zooms = c
                .zooms
                .iter()
                .filter_map(|z| {
                    let (s, e) = ((z.at - off).max(0.0), (z.at - off + z.duration).min(dur));
                    (e - s > EPS).then(|| Zoom {
                        at: s,
                        duration: e - s,
                        ..z.clone()
                    })
                })
                .collect();
            if let Some(kb) = &mut c.ken_burns {
                kb.retain_phase(off / item.duration, (off + dur) / item.duration);
            }
        }
        ItemBody::Caption(cap) => {
            cap.words = cap
                .words
                .iter()
                .filter_map(|w| {
                    let (s, e) = (w.start - off, w.end - off);
                    let mid = (s + e) / 2.0;
                    (mid >= 0.0 && mid < dur).then(|| Word {
                        start: s.max(0.0),
                        end: e.min(dur),
                        ..w.clone()
                    })
                })
                .collect();
        }
        ItemBody::Text(_) | ItemBody::Shape(_) | ItemBody::Adjust(_) => {}
    }
    out
}

fn is_empty_caption(item: &Item) -> bool {
    matches!(&item.body, ItemBody::Caption(c) if c.words.is_empty())
}

/// Splits every item on track `ti` that strictly crosses `at`. Returns the new right-hand ids.
fn split_track_at(p: &mut Project, ti: usize, at: f64) -> Vec<String> {
    split_where(p, ti, at, |_| true)
}

/// Splits a track right there, also when next to nothing is left on one side: for a tool that needs
/// one of the parts, and not an edit that has both.
pub(crate) fn split_exactly(p: &mut Project, ti: usize, at: f64) -> Vec<String> {
    let new = split_track_at(p, ti, at);
    p.normalize();
    new
}

/// [`split_track_at`] for the items `chosen` accepts.
fn split_where(p: &mut Project, ti: usize, at: f64, chosen: impl Fn(&Item) -> bool) -> Vec<String> {
    let mut new_ids = Vec::new();
    let mut ii = 0;
    while ii < p.tracks[ti].items.len() {
        let item = &p.tracks[ti].items[ii];
        if item.start < at - EPS && item.end() > at + EPS && chosen(item) {
            let mut left = slice(item, item.start, at);
            let mut right = slice(item, at, item.end());
            right.id = p.new_id(prefix(&right));
            // It does not leave and come back where it is only split.
            if let (ItemBody::Text(left), ItemBody::Text(right)) = (&mut left.body, &mut right.body)
            {
                (left.anim_out, right.anim_in) = (Anim::None, Anim::None);
            }
            if let (ItemBody::Shape(left), ItemBody::Shape(right)) =
                (&mut left.body, &mut right.body)
                && let (Some(left), Some(right)) = (&mut left.anim, &mut right.anim)
            {
                (left.exit, right.enter) = (Anim::None, Anim::None);
            }
            if let Some(c) = right.clip_mut() {
                c.transition = None;
            }
            let (left_empty, right_empty) = (is_empty_caption(&left), is_empty_caption(&right));
            let track = &mut p.tracks[ti].items;
            track.remove(ii);
            if !right_empty {
                new_ids.push(right.id.clone());
                track.insert(ii, right);
            }
            if !left_empty {
                track.insert(ii, left);
                ii += 1;
            }
            if !right_empty {
                ii += 1;
            }
        } else {
            ii += 1;
        }
    }
    new_ids
}

/// Where main clips start and where the last one ends.
pub(crate) fn main_edges(p: &Project) -> Vec<f64> {
    let items = &p.main().items;
    let ends = items.iter().map(Item::end).reduce(f64::max);
    items.iter().map(|item| item.start).chain(ends).collect()
}

/// `t`, or the nearest edge of a main clip that is less than `within` seconds from it. Times are
/// written with three decimals, and what is left of a clip beside such a cut would flash by.
fn on_edge(p: &Project, t: f64, within: f64) -> f64 {
    let near = |edge: &f64| (edge - t).abs() < within;
    let edges = main_edges(p).into_iter().filter(near);
    edges
        .min_by(|a, b| (a - t).abs().total_cmp(&(b - t).abs()))
        .unwrap_or(t)
}

/// Where a cut from `from` to `to` really goes: an edge within half a frame of a clip's is that one.
fn cut_edges(p: &Project, from: f64, to: f64) -> (f64, f64) {
    let within = p.canvas.frame() / 2.0;
    (on_edge(p, from, within), on_edge(p, to, within))
}

fn cut_range(p: &mut Project, from: f64, to: f64) -> Result<Applied> {
    if !(from.is_finite() && to.is_finite() && from >= 0.0 && to - from > EPS) {
        bail!("cut_range needs finite times with 0 <= from < to (got {from}..{to})");
    }
    let length = p.duration();
    // Only the part that overlaps the project is cut. Past its end there is nothing to remove
    // except markers pinned there, which a range starting past the end still takes out.
    let to = if length > from + EPS {
        to.min(length)
    } else if p.markers.iter().any(|m| m.at >= from) {
        to
    } else {
        bail!("nothing to cut from {from:.3}s to {to:.3}s: the project is {length:.3}s long");
    };
    let (from, to) = cut_edges(p, from, to);
    if to - from <= EPS {
        bail!("cut_range from {from:.3}s to {to:.3}s is less than a frame");
    }
    let removed = cut_tracks(p, from, to, true);
    Ok(applied(
        format!(
            "cut {from:.3}s–{to:.3}s ({:.3}s) from every track",
            to - from
        ),
        removed,
    ))
}

/// Removes [from, to) from the tracks (the main track only when `with_main`), closes the gap
/// and shifts markers. Returns the ids of items removed whole.
fn cut_tracks(p: &mut Project, from: f64, to: f64, with_main: bool) -> Vec<String> {
    let len = to - from;
    let mut removed = Vec::new();
    let first = if with_main { 0 } else { 1 };
    for ti in first..p.tracks.len() {
        // An item that only loses its head is still the same item, so it keeps its id.
        p.tracks[ti].items.retain_mut(|item| {
            if item.start < from - EPS || item.start >= to - EPS || item.end() <= to + EPS {
                return true;
            }
            *item = slice(item, to, item.end());
            let empty = is_empty_caption(item);
            if empty {
                removed.push(item.id.clone());
            }
            !empty
        });
        // Preserve the original curve at both boundaries: slicing the left tail does
        // not restart easing, but slicing the right head does.
        split_track_at(p, ti, to);
        split_track_at(p, ti, from);
        let track = &mut p.tracks[ti];
        track.items.retain(|it| {
            let inside = it.start >= from - EPS && it.end() <= to + EPS;
            if inside {
                removed.push(it.id.clone());
            }
            !inside
        });
        if ti != 0 {
            for it in &mut track.items {
                if it.start >= to - EPS {
                    it.start -= len;
                }
            }
        }
    }
    p.markers.retain(|m| !(m.at >= from && m.at < to));
    for m in &mut p.markers {
        if m.at >= to {
            m.at -= len;
        }
    }
    removed
}

/// The start and end of the caption word that is said at `at`, not only beginning or ending then.
fn word_at(track: &Track, at: f64) -> Option<(f64, f64)> {
    caption_times(track).find(|(start, end)| *start < at - EPS && *end > at + EPS)
}

/// The start and end of every caption word on a track.
fn caption_times(track: &Track) -> impl Iterator<Item = (f64, f64)> {
    let pages = track.items.iter().filter_map(|item| match &item.body {
        ItemBody::Caption(caption) => Some((item.start, &caption.words)),
        _ => None,
    });
    pages.flat_map(|(at, words)| words.iter().map(move |w| (at + w.start, at + w.end)))
}

/// Where a voice on a track of its own stops when it has to wait at `at`: after the word that is
/// said then, going by the captions, unless somebody begins another word before that is out.
pub(crate) fn after_word(p: &Project, at: f64) -> f64 {
    let tracks = || p.tracks.iter().filter(|t| t.kind == TrackKind::Captions);
    let Some((_, end)) = tracks().find_map(|track| word_at(track, at)) else {
        return at;
    };
    let begins = |(start, _): (f64, f64)| start >= at - EPS && start < end - EPS;
    if tracks().flat_map(caption_times).any(begins) {
        return at;
    }
    end
}

/// Puts the caption word that is said at `at` on one side of a pause that comes there: before it
/// when the voice `finishes` it, or else where most of it is said.
pub(crate) fn settle_word(p: &mut Project, at: f64, finishes: bool) {
    for item in p.tracks.iter_mut().flat_map(|track| &mut track.items) {
        let ItemBody::Caption(caption) = &mut item.body else {
            continue;
        };
        let at = at - item.start;
        for word in &mut caption.words {
            if word.start > at - EPS || word.end < at + EPS {
                continue;
            }
            if finishes || (word.start + word.end) / 2.0 < at {
                word.end = at;
            } else {
                word.start = at;
            }
        }
    }
}

/// Where the first caption word begins between two moments, or the later one.
pub(crate) fn before_word(p: &Project, from: f64, to: f64) -> f64 {
    let tracks = p.tracks.iter().filter(|t| t.kind == TrackKind::Captions);
    let starts = tracks.flat_map(caption_times).map(|(start, _)| start);
    starts
        .filter(|start| *start > from - EPS)
        .fold(to, f64::min)
}

/// Where the picture ends.
fn main_end(p: &Project) -> f64 {
    p.main().items.last().map_or(0.0, Item::end)
}

/// A note this close before a cut, less than a frame, is about what comes after it: a word can
/// begin there.
const NOTE: f64 = 0.02;

/// Makes room for `len` seconds inserted at `at` on the main track, which ended at `picture`: items
/// on other tracks that start at or after `at`, and markers, move later. So do the captions of
/// what is said after `at`. A voice of its own that is being heard at `at` waits when it belongs to
/// the pictures. When it tells the story it goes on, with its captions. Music plays on.
fn ripple_insert(p: &mut Project, at: f64, len: f64, picture: f64) {
    let ties = carry::Ties::of(p);
    let waits = after_word(p, at);
    let mut captions_from = at;
    for voice in voices::all(p) {
        let over = voice.track > 0 && voice.start < at - EPS && voice.end > at + EPS;
        let crosses = |item: &Item| item.start == voice.start && item.end() > at + EPS;
        let track = &p.tracks[voice.track];
        if !over {
            continue;
        }
        if (track.items.iter()).any(|item| crosses(item) && ties.belongs(track, item)) {
            split_where(p, voice.track, waits, crosses);
            captions_from = captions_from.max(waits);
        } else {
            captions_from = captions_from.max(voice.end);
        }
    }
    for ti in 1..p.tracks.len() {
        let mut from = at;
        if p.tracks[ti].kind == TrackKind::Captions {
            from = captions_from;
            split_track_at(p, ti, from);
        }
        let beds = take_beds(p, ti);
        for it in &mut p.tracks[ti].items {
            if it.start >= from - EPS {
                it.start += len;
            }
        }
        let start = |t: f64| if t >= at - EPS { t + len } else { t };
        let end = |t: f64| if t > at + EPS { t + len } else { t };
        let beds = play_on(p, &beds, start, end, (picture, picture + len));
        p.tracks[ti].items.extend(beds);
    }
    for m in &mut p.markers {
        if m.at >= at - NOTE {
            m.at += len;
        }
    }
}

/// Takes the music off a track, for [`play_on`].
pub(crate) fn take_beds(p: &mut Project, track: usize) -> Vec<Item> {
    let items = std::mem::take(&mut p.tracks[track].items);
    let (beds, rest) = items
        .into_iter()
        .partition(|item| is_bed(p, &p.tracks[track], item));
    p.tracks[track].items = rest;
    beds
}

/// Makes `item` `ratio` times as long and keeps its motion keys, zooms and fades at the same
/// fraction of its length. Ken Burns moves already count in fractions, and a mask follows the
/// source.
fn stretch(item: &mut Item, ratio: f64) {
    item.duration *= ratio;
    for key in item.motion.iter_mut().flat_map(|motion| &mut motion.keys) {
        key.t *= ratio;
    }
    if let Some(clip) = item.clip_mut() {
        clip.fade_in *= ratio;
        clip.fade_out *= ratio;
        for zoom in &mut clip.zooms {
            zoom.at *= ratio;
            zoom.duration *= ratio;
            zoom.ease *= ratio;
        }
    }
}

fn set_speed(p: &mut Project, id: &str, speed: f64) -> Result<Applied> {
    let (ti, ii) = p.find(id).ok_or_else(|| no_item(id))?;
    let item = &p.tracks[ti].items[ii];
    let Some(clip) = item.clip() else {
        bail!("{id} is not a clip, so it has no speed");
    };
    if p.asset(&clip.asset)
        .is_some_and(|a| a.kind == AssetKind::Image)
    {
        bail!("{id} is a picture, so it has no speed; trim it to change how long it stays");
    }
    check_speed(&format!("/tracks/{ti}/items/{ii}"), id, speed)?;
    let (start, end, old) = (item.start, item.end(), clip.speed);
    if speed == old {
        return Ok(applied(
            format!("{id} already plays at {speed}x"),
            Vec::new(),
        ));
    }
    let ratio = old / speed;
    let length = item.duration * ratio;
    let mut changed = vec![id.to_owned()];
    if ti == 0 {
        changed.extend(set_main_speed(p, ii, speed));
    } else {
        let next = p.tracks[ti]
            .items
            .iter()
            .filter(|other| other.id != id && other.start >= end - EPS)
            .min_by(|a, b| a.start.total_cmp(&b.start));
        if let Some(next) = next
            && ratio > 1.0
            && start + length > next.start + EPS
        {
            bail!(
                "at {speed}x {id} would last until {:.3}s and run into {}, which starts at {:.3}s; move or trim one of them first",
                start + length,
                next.id,
                next.start
            );
        }
        retime(&mut p.tracks[ti].items[ii], speed);
    }
    Ok(applied(
        format!("{id} plays at {speed}x and lasts {length:.3}s (it was {old}x)"),
        changed,
    ))
}

/// Gives a clip a new speed over the same part of its file.
pub(crate) fn retime(item: &mut Item, speed: f64) {
    let clip = item.clip_mut().expect("the caller chose a clip");
    let ratio = clip.speed / speed;
    clip.speed = speed;
    stretch(item, ratio);
}

/// Gives main-track clip `ii` a new speed and moves the other tracks and the markers with the
/// picture. Returns the ids of the clips on other tracks that changed speed with it.
///
/// A moment on the clip keeps its place in the picture, one after it keeps its distance to the next
/// clip.
fn set_main_speed(p: &mut Project, ii: usize, speed: f64) -> Vec<String> {
    let main = p.tracks[0].items[ii].clone();
    let (from, to, picture) = (main.start, main.end(), main_end(p));
    let ratio = main.clip().map_or(1.0, |c| c.speed) / speed;

    // What plays in step with the picture has to change speed with it: a cut-out or the detached
    // sound of the same recording, and every voice, whose words the captions show. Only the part
    // over this clip does, so a longer item is split first.
    let mut in_step = Vec::new();
    for ti in 1..p.tracks.len() {
        let track = &p.tracks[ti];
        let found: Vec<String> = track
            .items
            .iter()
            .filter(|item| {
                let Some(clip) = item.clip() else {
                    return false;
                };
                let voice = || p.asset(&clip.asset).map(|a| a.role) == Some(AssetRole::Voice);
                item.start < to - EPS
                    && item.end() > from + EPS
                    && (same_moment(&main, item, p.canvas.frame())
                        || track.kind == TrackKind::Audio && voice()
                        || voices::heard_on(p, track, clip))
            })
            .map(|item| item.id.clone())
            .collect();
        for id in found {
            split_where(p, ti, to, |item| item.id == id);
            let right = split_where(p, ti, from, |item| item.id == id).pop();
            in_step.push(right.unwrap_or(id));
        }
    }

    retime(&mut p.tracks[0].items[ii], speed);
    p.normalize();
    let new_to = p.tracks[0].items[ii].end();
    let place = |t: f64| {
        if t >= to - EPS {
            t + (new_to - to)
        } else if t >= from - EPS {
            (from + (t - from) * ratio).min(new_to)
        } else {
            t
        }
    };
    let beds: Vec<Vec<Item>> = (1..p.tracks.len()).map(|ti| take_beds(p, ti)).collect();
    let frame = p.canvas.frame();
    let assets = &p.assets;
    for item in p.tracks.iter_mut().skip(1).flat_map(|t| &mut t.items) {
        let (start, end) = (item.start, item.end());
        if end <= from + EPS {
            continue;
        }
        if in_step.contains(&item.id) {
            let clip = item.clip().expect("only clips play in step");
            let speed = clip.speed / ratio;
            retime(item, speed);
            item.start = from + (start - from).max(0.0) * ratio;
            continue;
        }
        let new_start = place(start);
        let new_length = (place(end) - new_start).max(frame);
        match &mut item.body {
            // Words over two clips each stay with the picture they were said in.
            ItemBody::Caption(caption) => {
                for word in &mut caption.words {
                    word.start = place(start + word.start) - new_start;
                    word.end = place(start + word.end) - new_start;
                }
                item.duration = new_length;
                item.start = new_start;
            }
            ItemBody::Clip(clip) => {
                let asset = assets.iter().find(|a| a.id == clip.asset);
                if asset.is_some_and(|a| a.role == AssetRole::Sfx) {
                    // A sound effect plays in full, and one that leads over the cut stays on it.
                    let leads = start >= from - EPS && start < to - EPS && end > to + EPS;
                    item.start = if leads {
                        (start + new_to - to).max(0.0)
                    } else {
                        new_start
                    };
                    continue;
                }
                // Overlays keep their speed, so the file has to last that long.
                let rest = asset
                    .filter(|a| a.kind != AssetKind::Image && a.duration > 0.0)
                    .map_or(f64::INFINITY, |a| (a.duration - clip.src_in) / clip.speed);
                let length = new_length.min(rest.max(item.duration));
                stretch(item, length / item.duration);
                item.start = new_start;
            }
            ItemBody::Text(_) | ItemBody::Shape(_) | ItemBody::Adjust(_) => {
                stretch(item, new_length / item.duration);
                item.start = new_start;
            }
        }
    }
    for (ti, beds) in (1..).zip(beds) {
        let beds = play_on(p, &beds, place, place, (picture, place(picture)));
        p.tracks[ti].items.extend(beds);
    }
    for marker in p.markers.iter_mut().filter(|m| m.at >= from - EPS) {
        marker.at = place(marker.at);
    }
    in_step
}

/// Whether two items play the same file at the same speed and within `slack` of the same moment.
fn same_moment(a: &Item, b: &Item, slack: f64) -> bool {
    let (Some(x), Some(y)) = (a.clip(), b.clip()) else {
        return false;
    };
    // The source second each would show at timeline 0.
    let origin = |item: &Item, clip: &Clip| clip.src_in - item.start * clip.speed;
    x.asset == y.asset
        && (x.speed - y.speed).abs() < EPS
        && (origin(a, x) - origin(b, y)).abs() < slack
}

fn move_item(
    p: &mut Project,
    id: &str,
    start: Option<f64>,
    track: Option<&str>,
    index: Option<usize>,
) -> Result<Applied> {
    let (ti, ii) = p.find(id).ok_or_else(|| no_item(id))?;
    let target = match track {
        Some(t) => p.track_index(t).ok_or_else(|| no_track(t))?,
        None => ti,
    };
    if ti == 0 && target == 0 {
        let Some(index) = index else {
            bail!("main-track clips sit back to back; move them with \"index\" (0 is first)");
        };
        let at = index.min(p.tracks[0].items.len() - 1);
        carry::reorder(p, ii, at);
        return Ok(applied(
            format!("moved {id} to position {at} on the main track"),
            vec![id.into()],
        ));
    }
    let mut item = p.tracks[ti].items.remove(ii);
    let (from, to) = (item.start, item.end());
    if let Some(s) = start {
        item.start = s;
    }
    // Off the overlay tracks a clip always plays its sound, so the switch goes.
    if p.tracks[target].kind != TrackKind::Overlay
        && let Some(clip) = item.clip_mut()
    {
        clip.heard = false;
    }
    if ti == 0 {
        // As when it is deleted, its words and its time go. What it is put on closes up too.
        cut_tracks(p, from, to, false);
        if item.start >= to - EPS {
            item.start -= to - from;
        } else {
            item.start = item.start.min(from);
        }
    }
    if target == 0 {
        let items = &p.tracks[0].items;
        let at = index
            .unwrap_or_else(|| {
                items
                    .iter()
                    .position(|it| it.start >= item.start - EPS)
                    .unwrap_or(items.len())
            })
            .min(items.len());
        insert_main(p, at, item);
    } else {
        p.tracks[target].items.push(item);
    }
    let name = p.tracks[target].id.clone();
    Ok(applied(format!("moved {id} on {name}"), vec![id.into()]))
}

/// Puts a clip among the main clips. Everything after it moves along on every track; at the end
/// of the main track nothing moves, and music that ended with the picture plays on.
fn insert_main(p: &mut Project, at: usize, item: Item) {
    let (next, len) = (p.tracks[0].items.get(at).map(|it| it.start), item.duration);
    let picture = main_end(p);
    p.tracks[0].items.insert(at, item);
    match next {
        Some(t) => ripple_insert(p, t, len, picture),
        None if picture > EPS => beds::go_on(p, picture, picture + len),
        None => {}
    }
}

/// Validate patch keys and JSON shapes before serde can discard unknown fields. The model's
/// schemas supply optional fields too, including fields omitted from serialized items.
fn item_patch_schema(value: &Value) -> Result<&'static Value> {
    static SCHEMAS: LazyLock<[Value; 5]> = LazyLock::new(|| {
        let common =
            serde_json::to_value(schemars::schema_for!(Item)).expect("item schema is JSON");
        [
            serde_json::to_value(schemars::schema_for!(Clip)),
            serde_json::to_value(schemars::schema_for!(Text)),
            serde_json::to_value(schemars::schema_for!(crate::project::Caption)),
            serde_json::to_value(schemars::schema_for!(crate::project::Shape)),
            serde_json::to_value(schemars::schema_for!(crate::project::Adjust)),
        ]
        .map(|schema| {
            let mut schema = schema.expect("item body schema is JSON");
            // Common fields such as `motion` and `effects` reference the Item schema's $defs.
            let defs = schema
                .as_object_mut()
                .expect("item body schema")
                .entry("$defs")
                .or_insert_with(|| serde_json::json!({}));
            if let (Some(defs), Some(common_defs)) =
                (defs.as_object_mut(), common["$defs"].as_object())
            {
                for (name, def) in common_defs {
                    defs.entry(name.clone()).or_insert_with(|| def.clone());
                }
            }
            let fields = schema["properties"].as_object_mut().expect("item fields");
            fields.extend(
                common["properties"]
                    .as_object()
                    .expect("common item fields")
                    .clone(),
            );
            fields.insert("type".into(), serde_json::json!({"type": "string"}));
            schema
        })
    });
    match value["type"].as_str() {
        Some("clip") => Ok(&SCHEMAS[0]),
        Some("text") => Ok(&SCHEMAS[1]),
        Some("caption") => Ok(&SCHEMAS[2]),
        Some("shape") => Ok(&SCHEMAS[3]),
        Some("adjust") => Ok(&SCHEMAS[4]),
        _ => bail!("patch field /type: expected clip, text, caption, shape or adjust"),
    }
}

fn patch_schema_node<'a>(mut schema: &'a Value, root: &'a Value) -> &'a Value {
    loop {
        if let Some(reference) = schema["$ref"].as_str() {
            schema = root
                .pointer(reference.strip_prefix('#').expect("local schema reference"))
                .expect("referenced item schema");
        } else if let Some(choices) = schema["anyOf"].as_array() {
            // Item fields use anyOf only for an optional value and null.
            schema = choices
                .iter()
                .find(|s| s["type"] != "null")
                .expect("value schema");
        } else {
            return schema;
        }
    }
}

fn validate_patch_fields(patch: &Value, schema: &Value, root: &Value, path: &str) -> Result<()> {
    // In a merge patch null deletes a field; required-field checks remain serde's job.
    if patch.is_null() {
        return Ok(());
    }
    let schema = patch_schema_node(schema, root);
    // Tagged enums (a `Fill` is `{color}` or `{gradient}`): a merge patch may clear one variant
    // and set another, so each key is checked against whichever variant declares it.
    if let (Some(variants), Some(fields)) = (schema["oneOf"].as_array(), patch.as_object()) {
        let variants: Vec<&Value> = variants
            .iter()
            .map(|v| patch_schema_node(v, root))
            .collect();
        for (key, value) in fields {
            let field_path = format!("{path}/{}", key.replace('~', "~0").replace('/', "~1"));
            let Some(field_schema) = variants.iter().find_map(|v| v["properties"].get(key)) else {
                let names = variants
                    .iter()
                    .filter_map(|v| v["properties"].as_object())
                    .flat_map(|p| p.keys().cloned())
                    .collect::<Vec<_>>()
                    .join(", ");
                bail!("patch field {field_path}: unknown field; expected one of: {names}");
            };
            validate_patch_fields(value, field_schema, root, &field_path)?;
        }
        return Ok(());
    }
    let expected = schema["type"].as_str().or_else(|| {
        schema["type"]
            .as_array()?
            .iter()
            .filter_map(Value::as_str)
            .find(|s| *s != "null")
    });
    let fits = match expected {
        Some("object") => patch.is_object(),
        Some("array") => patch.is_array(),
        Some("string") => patch.is_string(),
        Some("number") => patch.is_number(),
        Some("integer") => patch.is_i64() || patch.is_u64(),
        Some("boolean") => patch.is_boolean(),
        _ => true,
    };
    if !fits {
        if expected == Some("array") {
            let element = patch_schema_node(&schema["items"], root);
            if let Some(fields) = element["properties"].as_object() {
                let names = fields.keys().cloned().collect::<Vec<_>>().join(", ");
                bail!("patch field {path}: expected array of objects with fields: {names}");
            }
        }
        bail!(
            "patch field {path}: expected {}",
            expected.unwrap_or("item object")
        );
    }
    if let Some(values) = schema["enum"].as_array()
        && !values.contains(patch)
    {
        bail!("patch field {path}: expected one of {}", schema["enum"]);
    }
    if let Some(fields) = patch.as_object() {
        for (key, value) in fields {
            let field_path = format!("{path}/{}", key.replace('~', "~0").replace('/', "~1"));
            let Some(field_schema) = schema["properties"].get(key) else {
                let names = schema["properties"]
                    .as_object()
                    .map(|p| p.keys().cloned().collect::<Vec<_>>().join(", "))
                    .unwrap_or_default();
                bail!("patch field {field_path}: unknown field; expected fields: {names}");
            };
            validate_patch_fields(value, field_schema, root, &field_path)?;
        }
    } else if let Some(items) = patch.as_array()
        && schema["items"].is_object()
    {
        for (i, value) in items.iter().enumerate() {
            validate_patch_fields(value, &schema["items"], root, &format!("{path}/{i}"))?;
        }
    }
    Ok(())
}

/// Refuses the path of a field the project does not have, and names those there are. Serde would
/// leave it out without a word.
fn check_path(path: &str) -> Result<()> {
    static SCHEMA: LazyLock<Value> = LazyLock::new(|| {
        serde_json::to_value(schemars::schema_for!(Project)).expect("project schema is JSON")
    });
    let mut node = &*SCHEMA;
    let mut parent = String::new();
    for key in path.split('/').skip(1).filter(|key| !key.is_empty()) {
        node = patch_schema_node(node, &SCHEMA);
        // A clip and a text have fields of their own beside those of every item.
        let variants = node["oneOf"].as_array().into_iter().flatten();
        let variants = variants.flat_map(|one| [one, patch_schema_node(one, &SCHEMA)]);
        let known: Vec<_> = (std::iter::once(node).chain(variants))
            .filter_map(|of| of["properties"].as_object())
            .collect();
        let name = key.replace("~1", "/").replace("~0", "~");
        node = if let Some(field) = known.iter().find_map(|fields| fields.get(&name)) {
            field
        } else if node["items"].is_object() {
            &node["items"]
        } else if node["additionalProperties"].is_object() {
            &node["additionalProperties"]
        } else if known.is_empty() {
            return Ok(());
        } else {
            let mut names: Vec<&str> = known
                .iter()
                .flat_map(|f| f.keys())
                .map(String::as_str)
                .collect();
            names.sort_unstable();
            names.dedup();
            if parent.is_empty() {
                parent = "the project".into();
            }
            bail!(
                "{parent} has no field {name:?}; it has: {}",
                names.join(", ")
            );
        };
        parent = format!("{parent}/{key}");
    }
    Ok(())
}

/// RFC 7386 JSON merge patch.
pub fn merge_patch(target: &mut Value, patch: &Value) {
    let Value::Object(patch) = patch else {
        *target = patch.clone();
        return;
    };
    if !target.is_object() {
        *target = Value::Object(Default::default());
    }
    let map = target.as_object_mut().expect("just made an object");
    for (key, value) in patch {
        if value.is_null() {
            map.remove(key);
        } else {
            merge_patch(map.entry(key.clone()).or_insert(Value::Null), value);
        }
    }
}

/// Sets `value` at a JSON pointer. The parent must exist; `-` appends to an array.
pub fn set_pointer(doc: &mut Value, path: &str, value: Value) -> Result<()> {
    if path.is_empty() || path == "/" {
        *doc = value;
        return Ok(());
    }
    let Some(rest) = path.strip_prefix('/') else {
        bail!("path {path:?} must start with /, for example /captions/size");
    };
    let mut keys: Vec<String> = rest
        .split('/')
        .map(|k| k.replace("~1", "/").replace("~0", "~"))
        .collect();
    let last = keys.pop().expect("split yields at least one piece");
    let mut node = doc;
    for key in &keys {
        node = match node {
            Value::Object(m) => m.get_mut(key),
            Value::Array(a) => key.parse::<usize>().ok().and_then(|i| a.get_mut(i)),
            _ => None,
        }
        .ok_or_else(|| anyhow!("{path}: nothing at {key:?}"))?;
    }
    match node {
        Value::Object(m) => {
            m.insert(last, value);
        }
        Value::Array(a) if last == "-" => a.push(value),
        Value::Array(a) => {
            let i: usize = last
                .parse()
                .with_context(|| format!("{path}: {last:?} is not an index"))?;
            let slot = a
                .get_mut(i)
                .ok_or_else(|| anyhow!("{path}: index {i} is past the end"))?;
            *slot = value;
        }
        _ => bail!("{path}: the parent is not an object or array"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{
        Adjust, Asset, Blend, Canvas, Caption, Color, Ease, Key, Motion, Shape, ShapeKind,
        VideoKind,
    };
    use crate::render::math::Pose;

    #[test]
    fn a_split_title_stays_on_screen_at_the_split() {
        let mut p = Project::new("title", VideoKind::default(), Canvas::vertical());
        let text = Op::AddText {
            text: "Hello".into(),
            start: 1.0,
            duration: 4.0,
            preset: TextPreset::Title,
            position: None,
            style: None,
            anim_in: Some(Anim::Pop),
            anim_out: Some(Anim::Fade),
            track: None,
        };
        let id = apply(&mut p, &text).unwrap().items[0].clone();
        let split = Op::Split {
            at: 3.0,
            track: None,
        };
        let right = apply(&mut p, &split).unwrap().items[0].clone();
        let anims = |id: &str| match &p.item(id).unwrap().body {
            ItemBody::Text(text) => (text.anim_in, text.anim_out),
            _ => unreachable!(),
        };
        assert_eq!(anims(&id), (Anim::Pop, Anim::None));
        assert_eq!(anims(&right), (Anim::None, Anim::Fade));
    }

    #[test]
    fn a_path_is_refused_when_no_project_has_the_field() {
        for (path, says) in [
            (
                "/captions/sise",
                "/captions has no field \"sise\"; it has: ",
            ),
            ("/look/lut", "it has: "),
            ("/caption/size", "the project has no field \"caption\""),
            ("/tracks/0/items/0/volum", "volume"),
            ("/tracks/0/items/0/position/z", "it has: x, y"),
        ] {
            let error = check_path(path).unwrap_err().to_string();
            assert!(error.contains(says), "{error}");
        }
        // Every field a project is saved with, and some that are left out while they are empty.
        let example: Value =
            serde_json::from_str(include_str!("testdata/project-v4.json")).unwrap();
        fn walk(value: &Value, path: String) {
            check_path(&path).unwrap_or_else(|error| panic!("{error:#}"));
            let escaped = |key: &str| key.replace('~', "~0").replace('/', "~1");
            match value {
                Value::Object(fields) => {
                    fields
                        .iter()
                        .for_each(|(k, v)| walk(v, format!("{path}/{}", escaped(k))));
                }
                Value::Array(items) => {
                    items
                        .iter()
                        .enumerate()
                        .for_each(|(i, v)| walk(v, format!("{path}/{i}")));
                }
                _ => {}
            }
        }
        walk(&example, String::new());
        walk(&serde_json::to_value(blended()).unwrap(), String::new());
        for path in [
            "/markers/-",
            "/audio/duck_db",
            "/style_parts/captions",
            "/faces/asset-1/0/x",
        ] {
            assert!(check_path(path).is_ok(), "{path}");
        }
    }

    #[test]
    fn marker_context_is_optional_versioned_and_validated() {
        let mut project = Project::new("review", VideoKind::default(), Canvas::vertical());
        apply(
            &mut project,
            &Op::AddMarker {
                at: 0.5,
                note: "Move it".into(),
            },
        )
        .unwrap();
        let plain = serde_json::to_value(&project).unwrap();
        assert_eq!(plain["version"], 1);
        assert!(plain["markers"][0].get("region").is_none());
        assert!(plain["markers"][0].get("items").is_none());
        let set = |path: &str, value| Op::Set {
            path: path.into(),
            value,
        };
        apply_all(
            &mut project,
            &[
                set(
                    "/markers/0/region",
                    serde_json::json!({"x": 0.2, "y": 0.6, "w": 0.4, "h": 0.2}),
                ),
                set("/markers/0/items", serde_json::json!(["caption-1"])),
            ],
        )
        .unwrap();
        assert_eq!(serde_json::to_value(&project).unwrap()["version"], 3);
        assert!(
            apply(
                &mut project,
                &set(
                    "/markers/0/region",
                    serde_json::json!({"x": 0.9, "y": 0.6, "w": 0.4, "h": 0.2})
                )
            )
            .is_err()
        );
        assert!(
            apply(
                &mut project,
                &set("/markers/0/items", serde_json::json!(["", "caption-1"]))
            )
            .is_err()
        );
        apply(&mut project, &set("/markers", plain["markers"].clone())).unwrap();
        assert_eq!(serde_json::to_value(&project).unwrap(), plain);
    }

    fn add_shape(id: impl Into<String>, start: f64) -> Op {
        Op::AddItem {
            track: "broll".into(),
            item: Item::new(
                id,
                start,
                8.0,
                ItemBody::Shape(Shape {
                    kind: ShapeKind::Rect,
                    frame: None,
                    fill: None,
                    stroke: None,
                    radius: 0.0,
                    anim: None,
                }),
            ),
        }
    }

    #[test]
    fn add_item_schema_and_validation() {
        let mut p = project();
        let input = r#"{"op":"add_item","track":"broll","item":{"id":"rect","type":"shape","kind":"rect","start":0.0,"duration":8.0}}"#;
        let op = parse_ops(input).unwrap().remove(0);
        assert_eq!(apply(&mut p, &op).unwrap().items, ["rect"]);
        assert_eq!(p.version, 2);
        assert!(matches!(p.item("rect").unwrap().body, ItemBody::Shape(_)));
        assert!(format!("{:#}", apply(&mut p, &op).unwrap_err()).contains("used twice"));
        let op = Op::AddItem {
            track: "text".into(),
            item: Item::new("adjust", 0.0, 2.0, ItemBody::Adjust(Adjust::default())),
        };
        assert!(format!("{:#}", apply(&mut p, &op).unwrap_err()).contains("cannot go on"));
        let Op::AddItem { mut item, track } = add_shape("too-many", 0.0) else {
            unreachable!()
        };
        item.motion = Some(Motion {
            keys: (0..=MAX_MOTION_KEYS)
                .map(|i| Key {
                    t: i as f64,
                    ..Key::default()
                })
                .collect(),
            ..Motion::default()
        });
        assert!(
            format!(
                "{:#}",
                apply(&mut p, &Op::AddItem { track, item }).unwrap_err()
            )
            .contains("at most 64 keys")
        );

        let mut audio = Item::new("audio", 0.0, 1.0, ItemBody::Clip(Clip::new("a", 0.0)));
        audio.blend = Blend::Screen;
        let audio = Op::AddItem {
            track: "music".into(),
            item: audio,
        };
        assert!(format!("{:#}", apply(&mut p, &audio).unwrap_err()).contains("captions and audio"));
        let cap = Op::Patch {
            item: "cap-1".into(),
            patch: serde_json::json!({ "motion": {"keys": []} }),
        };
        assert!(format!("{:#}", apply(&mut p, &cap).unwrap_err()).contains("captions and audio"));
        let schema = serde_json::to_value(schemars::schema_for!(Op)).unwrap();
        assert!(
            schema["oneOf"]
                .as_array()
                .unwrap()
                .iter()
                .any(|entry| { entry["properties"]["op"]["const"] == "add_item" })
        );
    }

    #[test]
    fn motion_boundaries_survive_split_trim_and_cut_range() {
        let Op::AddItem { mut item, track } = add_shape("motion", 2.0) else {
            unreachable!()
        };
        item.motion = Some(Motion {
            keys: vec![
                Key {
                    opacity: 0.0,
                    ..Key::default()
                },
                Key {
                    t: 2.0,
                    x: 0.6,
                    opacity: 0.6,
                    scale: 1.5,
                    ease: Ease::In,
                    ..Key::default()
                },
                Key {
                    t: 4.0,
                    x: 0.6,
                    opacity: 0.6,
                    scale: 1.5,
                    ..Key::default()
                },
                Key {
                    t: -0.5,
                    y: 0.5,
                    scale: 2.0,
                    scale_x: 0.8,
                    rotate: 45.0,
                    reveal: 0.3,
                    ..Key::default()
                },
            ],
            ..Motion::default()
        });
        let mut initial = project();
        apply(
            &mut initial,
            &Op::AddItem {
                track,
                item: item.clone(),
            },
        )
        .unwrap();
        let near = |a: Pose, b: Pose| {
            assert!(
                [
                    a.x - b.x,
                    a.y - b.y,
                    a.scale - b.scale,
                    a.scale_x - b.scale_x,
                    a.rotate - b.rotate,
                    a.opacity - b.opacity,
                    a.reveal - b.reveal
                ]
                .into_iter()
                .all(|d| d.abs() <= 1e-6),
                "{a:?} != {b:?}"
            );
        };

        let mut split = initial.clone();
        apply(
            &mut split,
            &Op::Split {
                at: 3.0,
                track: Some("broll".into()),
            },
        )
        .unwrap();
        let [left, right] = split.tracks[1].items.as_slice() else {
            unreachable!()
        };
        let left_pose = pose_at(left, left.duration);
        assert!((left_pose.x - 0.075).abs() < 1e-6, "expected cubic ease-in");
        near(left_pose, pose_at(right, 0.0));
        let right_keys = &right.motion.as_ref().unwrap().keys;
        assert_eq!(right_keys[0].t, 0.0);
        assert_eq!(right_keys[1].t, 1.0);
        assert_eq!(right_keys.last().unwrap().t, -0.5);

        let mut trimmed = initial.clone();
        apply(
            &mut trimmed,
            &Op::Trim {
                item: item.id.clone(),
                start: Some(3.0),
                end: None,
            },
        )
        .unwrap();
        near(pose_at(trimmed.item("motion").unwrap(), 0.0), left_pose);

        for (from, to) in [(4.5, 5.5), (2.5, 3.5), (7.0, 9.75)] {
            let mut cut = initial.clone();
            apply(&mut cut, &Op::CutRange { from, to }).unwrap();
            let [left, right] = cut.tracks[1].items.as_slice() else {
                unreachable!()
            };
            assert!((left.end() - right.start).abs() < 1e-6);
            near(
                pose_at(left, left.duration),
                pose_at(&item, from - item.start),
            );
            near(pose_at(right, 0.0), pose_at(&item, to - item.start));
            if from == 4.5 {
                near(pose_at(left, left.duration), pose_at(right, 0.0));
            }
        }
    }

    #[test]
    fn large_batch_is_fast_and_rolls_back_on_failure() {
        let mut p = project();
        let mut batch = (0..500)
            .map(|i| add_shape(format!("shape-{i}"), i as f64))
            .collect::<Vec<_>>();
        let before = std::time::Instant::now();
        assert_eq!(apply_all(&mut p, &batch).unwrap().len(), 500);
        let elapsed = before.elapsed();
        eprintln!("500 AddItem ops: {elapsed:?}");
        assert!(elapsed < std::time::Duration::from_secs(1), "{elapsed:?}");
        let mut other = project();
        let empty = other.clone();
        batch.push(batch[249].clone());
        let error = format!("{:#}", apply_all(&mut other, &batch).unwrap_err());
        assert!(
            error.contains("op 501 (add_item)") && error.contains("used twice"),
            "{error}"
        );
        assert_eq!(other, empty);
    }

    #[test]
    fn ken_burns_slices_preserve_nested_motion() {
        for smooth in [false, true] {
            let mut p = project();
            let original = &mut p.main_mut().items[0];
            let clip = original.clip_mut().unwrap();
            clip.focus = Some(Point::new(0.3, 0.6));
            clip.ken_burns = Some(crate::project::KenBurns {
                from_scale: 1.0,
                to_scale: 1.8,
                from_focus: None,
                to_focus: Some(Point::new(0.6, 0.4)),
                smooth,
                phase: [0.0, 1.0],
            });
            let cut = slice(original, 2.0, 8.0);
            let nested = slice(&cut, 3.0, 6.0);
            assert_eq!(
                nested.clip().unwrap().ken_burns.as_ref().unwrap().phase,
                [0.3, 0.6]
            );
            let rect = Rect {
                x: 0.4,
                y: 0.3,
                w: 0.1,
                h: 0.2,
            };
            for part in [&cut, &nested] {
                for fraction in [0.0, 0.1, 0.25, 0.5, 0.9, 1.0] {
                    let t = fraction * part.duration;
                    let a = crate::render::canvas_rect(
                        part.clip().unwrap(),
                        (1920, 1080),
                        (1080, 1920),
                        t,
                        part.duration,
                        rect,
                    );
                    let b = crate::render::canvas_rect(
                        original.clip().unwrap(),
                        (1920, 1080),
                        (1080, 1920),
                        part.start + t,
                        original.duration,
                        rect,
                    );
                    assert!(
                        [a.x - b.x, a.y - b.y, a.w - b.w, a.h - b.h]
                            .iter()
                            .all(|d| d.abs() < 1e-6)
                    );
                }
            }
        }
    }

    pub(super) fn project() -> Project {
        let mut p = Project::new("t", VideoKind::TalkingHeadShort, Canvas::vertical());
        p.assets.push(Asset {
            id: "a".into(),
            path: "a.mp4".into(),
            kind: AssetKind::Video,
            role: AssetRole::Source,
            duration: 60.0,
            width: 1920,
            height: 1080,
            fps: 30.0,
            has_audio: true,
        });
        apply(
            &mut p,
            &Op::AddClip {
                asset: "a".into(),
                track: None,
                start: None,
                index: None,
                src_in: 0.0,
                duration: Some(10.0),
                frame: None,
                volume: None,
                duck: None,
            },
        )
        .unwrap();
        apply(
            &mut p,
            &Op::AddClip {
                asset: "a".into(),
                track: None,
                start: None,
                index: None,
                src_in: 20.0,
                duration: Some(10.0),
                frame: None,
                volume: None,
                duck: None,
            },
        )
        .unwrap();
        let words = (0..20)
            .map(|i| Word {
                text: format!("w{i}"),
                start: i as f64,
                end: i as f64 + 0.8,
                emphasis: false,
            })
            .collect();
        p.tracks[3].items.push(Item::new(
            "cap-1",
            0.0,
            20.0,
            ItemBody::Caption(Caption { words }),
        ));
        apply(
            &mut p,
            &Op::AddText {
                text: "late".into(),
                start: 15.0,
                duration: 2.0,
                preset: TextPreset::Card,
                position: None,
                style: None,
                anim_in: None,
                anim_out: None,
                track: None,
            },
        )
        .unwrap();
        p
    }

    #[test]
    fn a_name_tag_and_an_end_card_get_a_box_only_when_asked_for_one() {
        let dark = TextStyle {
            background: Some(Color::BLACK),
            ..TextStyle::default()
        };
        for preset in [TextPreset::LowerThird, TextPreset::Cta] {
            for (style, box_) in [
                (None, 0),
                (Some(TextStyle::default()), 0),
                (Some(dark.clone()), 255),
            ] {
                let mut p = project();
                let done = apply(
                    &mut p,
                    &Op::AddText {
                        text: "Ana Cruz".into(),
                        start: 1.0,
                        duration: 2.0,
                        preset,
                        position: None,
                        style,
                        anim_in: None,
                        anim_out: None,
                        track: None,
                    },
                )
                .unwrap();
                let ItemBody::Text(text) = &p.item(&done.items[0]).unwrap().body else {
                    unreachable!()
                };
                assert_eq!(text.style.background.unwrap().a, box_, "{preset:?}");
            }
        }
    }

    #[test]
    fn cut_range_ripples_every_track() {
        let mut p = project();
        apply(
            &mut p,
            &Op::CutRange {
                from: 8.0,
                to: 12.0,
            },
        )
        .unwrap();
        let main = &p.main().items;
        assert_eq!(main.len(), 2);
        assert!((main[0].duration - 8.0).abs() < EPS);
        let second = main[1].clip().unwrap();
        assert!((second.src_in - 22.0).abs() < EPS && (main[1].start - 8.0).abs() < EPS);
        let text = &p.tracks[2].items[0];
        assert!((text.start - 11.0).abs() < EPS, "text shifted left by 4s");
        let caps: Vec<&str> = p.tracks[3]
            .items
            .iter()
            .flat_map(|i| match &i.body {
                ItemBody::Caption(c) => c.words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>(),
                _ => vec![],
            })
            .collect();
        assert!(!caps.contains(&"w9") && !caps.contains(&"w10") && caps.contains(&"w12"));
        assert!((p.duration() - 16.0).abs() < EPS);
    }

    pub(super) fn caption_words(p: &Project) -> Vec<(String, f64)> {
        p.tracks[3]
            .items
            .iter()
            .flat_map(|i| match &i.body {
                ItemBody::Caption(c) => c
                    .words
                    .iter()
                    .map(|w| (w.text.clone(), i.start + w.start))
                    .collect::<Vec<_>>(),
                _ => vec![],
            })
            .collect()
    }

    #[test]
    fn main_track_edits_keep_other_tracks_in_sync() {
        // Deleting the first clip takes its 10 s out of every track.
        let mut p = project();
        apply(
            &mut p,
            &Op::Delete {
                item: "clip-1".into(),
            },
        )
        .unwrap();
        let words = caption_words(&p);
        assert_eq!(words.first().map(|w| w.0.as_str()), Some("w10"));
        assert!(words[0].1.abs() < EPS);
        assert!(
            (p.tracks[2].items[0].start - 5.0).abs() < EPS,
            "text moved from 15 s to 5 s"
        );

        // Trimming the main track's edges inward cuts that time everywhere.
        let mut p = project();
        apply(
            &mut p,
            &Op::Trim {
                item: "clip-1".into(),
                start: Some(2.0),
                end: None,
            },
        )
        .unwrap();
        assert_eq!(
            p.item("clip-1").map(|i| i.clip().unwrap().src_in),
            Some(2.0),
            "the trimmed clip keeps its id"
        );
        assert_eq!(caption_words(&p).first().map(|w| w.0.as_str()), Some("w2"));
        assert!((p.tracks[2].items[0].start - 13.0).abs() < EPS);

        // Inserting before the end pushes everything after the insertion point along.
        let mut p = project();
        apply(
            &mut p,
            &Op::AddClip {
                asset: "a".into(),
                track: None,
                start: None,
                index: Some(0),
                src_in: 40.0,
                duration: Some(3.0),
                frame: None,
                volume: None,
                duck: None,
            },
        )
        .unwrap();
        assert!((p.tracks[2].items[0].start - 18.0).abs() < EPS);
        assert!((caption_words(&p)[0].1 - 3.0).abs() < EPS);
    }

    #[test]
    fn music_ends_with_the_edit() {
        let mut p = project();
        let song = Asset {
            id: "song".into(),
            kind: AssetKind::Audio,
            role: AssetRole::Music,
            duration: 120.0,
            ..p.assets[0].clone()
        };
        p.assets.push(song);
        let add = |start: f64, duration: Option<f64>| -> Op {
            serde_json::from_value(serde_json::json!({
                "op": "add_clip", "asset": "song", "start": start, "duration": duration
            }))
            .unwrap()
        };
        let mut empty = Project::new("t", p.kind, p.canvas.clone());
        empty.assets = p.assets.clone();
        // The whole song, a part that is too long, and a part that fits.
        for (op, length, fades) in [
            (add(0.0, None), 20.0, true),
            (add(12.0, Some(30.0)), 8.0, true),
            (add(3.0, Some(5.0)), 5.0, false),
        ] {
            let done = apply(&mut p, &op).unwrap();
            let item = p.item(&done.items[0]).unwrap();
            assert_eq!(item.duration, length);
            assert_eq!(item.clip().unwrap().fade_out > 0.0, fades);
            assert_eq!(p.duration(), 20.0);
        }
        let before = p.clone();
        let error = apply(&mut p, &add(20.0, None)).unwrap_err();
        assert!(format!("{error:#}").contains("20.000s"), "{error:#}");
        assert_eq!(p, before);
        // An edit that starts from its song has nothing to end with yet.
        apply(&mut empty, &add(0.0, None)).unwrap();
        assert_eq!(empty.duration(), 120.0);
    }

    #[test]
    fn failed_ops_change_nothing() {
        let mut p = project();
        let before = p.clone();
        assert!(
            apply(
                &mut p,
                &Op::Trim {
                    item: "clip-2".into(),
                    start: None,
                    end: Some(60.0)
                }
            )
            .is_err(),
            "runs past the source"
        );
        assert!(
            apply_all(
                &mut p,
                &[
                    Op::Delete {
                        item: "clip-1".into()
                    },
                    Op::Delete {
                        item: "nope".into()
                    }
                ]
            )
            .is_err()
        );
        assert_eq!(p, before);
    }

    #[test]
    fn caption_patches_reject_ignored_fields_and_no_changes_atomically() {
        let mut p = project();
        let before = p.clone();
        for (patch, field, expected) in [
            (
                serde_json::json!({"item": {"words": "I'll set up VeeCut."}}),
                "/item",
                "unknown field",
            ),
            (serde_json::json!({"words": 5}), "/words", "array"),
            (serde_json::json!({"words": " "}), "/words", "delete"),
            (
                serde_json::json!({"words": [{
                    "text": "VeeCut", "start": 0.0, "end": 0.8, "typo": true
                }]}),
                "/words/0/typo",
                "unknown field",
            ),
            (
                serde_json::json!({"words": [{
                    "text": "VeeCut", "start": 0.0, "end": "later"
                }]}),
                "/words/0/end",
                "number",
            ),
            (serde_json::json!({"typo": null}), "/typo", "unknown field"),
        ] {
            let error = apply_all(
                &mut p,
                &[
                    Op::AddMarker {
                        at: 1.0,
                        note: "must roll back".into(),
                    },
                    Op::Patch {
                        item: "cap-1".into(),
                        patch,
                    },
                ],
            )
            .unwrap_err();
            let message = format!("{error:#}");
            assert!(message.contains(field), "{message}");
            assert!(message.contains(expected), "{message}");
            assert_eq!(p, before);
        }
        for patch in [serde_json::json!({}), serde_json::json!({"duration": 20.0})] {
            let op = Op::Patch {
                item: "cap-1".into(),
                patch,
            };
            let done = apply(&mut p, &op).unwrap();
            assert!(done.summary.contains("no change"), "{done:?}");
            assert!(done.items.is_empty());
            assert!(apply_all(&mut p, &[op]).unwrap().is_empty());
            assert_eq!(p, before);
        }

        apply(
            &mut p,
            &Op::Patch {
                item: "cap-1".into(),
                patch: serde_json::json!({"words": [{
                    "text": "VeeCut", "start": 0.0, "end": 0.8, "emphasis": true
                }]}),
            },
        )
        .unwrap();
        assert_eq!(caption_words(&p), vec![("VeeCut".into(), 0.0)]);
    }

    #[test]
    fn a_caption_takes_plain_text_and_a_path_takes_dots() {
        let mut p = project();
        let words = |p: &Project| match &p.item("cap-1").unwrap().body {
            ItemBody::Caption(page) => page.words.clone(),
            _ => unreachable!(),
        };
        let (before, length) = (words(&p), p.item("cap-1").unwrap().duration);
        let mut say = |text: &str| {
            let op = serde_json::json!({"op": "patch", "item": "cap-1", "patch": {"words": text}});
            let ops = parse_ops(&op.to_string()).unwrap();
            apply_all(&mut p, &ops).unwrap();
            words(&p)
        };
        // As many words keep the times of those before them.
        let as_many = vec!["Yes"; before.len()].join(" ");
        let now = say(&as_many);
        let times = |words: &[Word]| -> Vec<_> { words.iter().map(|w| (w.start, w.end)).collect() };
        assert_eq!(times(&now), times(&before));
        assert!(now.iter().all(|word| word.text == "Yes"));
        let long = say("Now it says something much longer than that");
        assert_eq!(long.len(), 8);
        assert!(long.is_sorted_by(|a, b| a.end <= b.start + 1e-9));
        assert!((long[7].end - length).abs() < 1e-6);

        for path in [
            "captions.size",
            "captions/size",
            "/captions/size",
            ".captions.size",
        ] {
            let op = serde_json::json!({"op": "set", "path": path, "value": 0.07});
            let ops = parse_ops(&op.to_string()).unwrap();
            assert_eq!(
                ops,
                [Op::Set {
                    path: "/captions/size".into(),
                    value: 0.07.into()
                }]
            );
        }
    }

    #[test]
    fn split_trim_move_patch_and_set() {
        let mut p = project();
        let done = apply(
            &mut p,
            &Op::Split {
                at: 5.0,
                track: Some("main".into()),
            },
        )
        .unwrap();
        assert_eq!(p.main().items.len(), 3);
        let right = &done.items[0];
        assert!((p.item(right).unwrap().clip().unwrap().src_in - 5.0).abs() < EPS);
        apply(
            &mut p,
            &Op::Move {
                item: right.clone(),
                start: None,
                track: None,
                index: Some(0),
            },
        )
        .unwrap();
        assert_eq!(&p.main().items[0].id, right);
        apply(
            &mut p,
            &Op::Trim {
                item: "clip-1".into(),
                start: Some(6.0),
                end: None,
            },
        )
        .unwrap();
        apply(
            &mut p,
            &Op::Patch {
                item: "clip-1".into(),
                patch: serde_json::json!({"volume": 0.5}),
            },
        )
        .unwrap();
        assert_eq!(p.item("clip-1").unwrap().clip().unwrap().volume, 0.5);
        apply(
            &mut p,
            &Op::Set {
                path: "/captions/position".into(),
                value: serde_json::json!(0.3),
            },
        )
        .unwrap();
        assert_eq!(p.captions.position, 0.3);
        assert!(
            apply(
                &mut p,
                &Op::Set {
                    path: "/captions/position".into(),
                    value: serde_json::json!("high")
                }
            )
            .is_err()
        );
        let ops = parse_ops(r#"{"op":"add_zoom","at":1.0,"duration":2.0}"#).unwrap();
        apply_all(&mut p, &ops).unwrap();
        assert_eq!(p.main().items[0].clip().unwrap().zooms[0].scale, 1.12);
    }

    fn run(p: &mut Project, ops: Value) -> Result<Vec<Applied>> {
        apply_all(p, &serde_json::from_value::<Vec<Op>>(ops).unwrap())
    }

    /// The source file and second the main track shows at timeline time `t`.
    fn shown_at(p: &Project, t: f64) -> (String, f64) {
        let (_, item) = p.main_at(t).unwrap();
        let clip = item.clip().unwrap();
        let source = clip.src_in + (t - item.start) * clip.speed;
        (clip.asset.clone(), source)
    }

    #[test]
    fn set_speed_keeps_the_source_and_every_word_on_its_picture() {
        let before = project();
        let mut p = before.clone();
        for (speed, length) in [(2.0, 5.0), (0.5, 20.0)] {
            let ops = serde_json::json!([{"op": "set_speed", "item": "clip-1", "speed": speed}]);
            let done = run(&mut p, ops).unwrap();
            assert_eq!(done[0].items, ["clip-1"]);
            let [first, second] = p.main().items.as_slice() else {
                panic!("two clips")
            };
            assert_eq!((first.start, first.duration), (0.0, length));
            let clip = first.clip().unwrap();
            assert_eq!((clip.src_in, clip.src_out(length)), (0.0, 10.0));
            assert_eq!((second.start, second.duration), (length, 10.0));
            // The one caption page runs over both clips. Its words are 1 s apart: over the first
            // clip they close up or spread out with it, over the second they only move along.
            for (i, (word, at)) in caption_words(&p).into_iter().enumerate() {
                assert_eq!(word, format!("w{i}"));
                let old = i as f64;
                let expected = if i < 10 {
                    old / speed
                } else {
                    length + old - 10.0
                };
                assert!(
                    (at - expected).abs() < EPS,
                    "{word} at {at}, not {expected}"
                );
                let (was, is) = (shown_at(&before, old), shown_at(&p, at));
                assert!(was.0 == is.0 && (was.1 - is.1).abs() < EPS, "{word}");
            }
            let ItemBody::Caption(page) = &p.item("cap-1").unwrap().body else {
                unreachable!()
            };
            assert!((page.words[3].end - page.words[3].start - 0.8 / speed).abs() < EPS);
            assert!((page.words[12].end - page.words[12].start - 0.8).abs() < EPS);
            // The title over the second clip keeps its length and its picture.
            let title = &p.tracks[2].items[0];
            assert_eq!((title.start, title.duration), (length + 5.0, 2.0));
        }
        // Back at the first speed everything is where it was.
        let ops = serde_json::json!([{"op": "set_speed", "item": "clip-1", "speed": 1.0}]);
        run(&mut p, ops).unwrap();
        assert_eq!(p, before);
    }

    #[test]
    fn set_speed_carries_what_is_on_the_clip_and_across_its_edges() {
        let mut p = project();
        for (id, kind, role, duration) in [
            ("pic", AssetKind::Image, AssetRole::Image, 0.0),
            ("bed", AssetKind::Audio, AssetRole::Music, 21.0),
            ("hit", AssetKind::Audio, AssetRole::Sfx, 0.6),
            ("roll", AssetKind::Video, AssetRole::Broll, 5.0),
            ("matte", AssetKind::Video, AssetRole::Mask, 60.0),
        ] {
            let source = p.assets[0].clone();
            p.assets.push(Asset {
                id: id.into(),
                kind,
                role,
                duration,
                ..source
            });
        }
        // The middle clip runs from 9.5 s to 19.5 s; the last one crossfades in at 19 s.
        run(
            &mut p,
            serde_json::json!([
                {"op": "delete", "item": "cap-1"},
                {"op": "add_clip", "asset": "a", "src_in": 40.0, "duration": 6.0},
                {"op": "patch", "item": "clip-2", "patch": {
                    "transition": {"kind": "crossfade", "duration": 0.5}, "over_still": false,
                    "fade_in": 0.4, "fade_out": 1.0,
                    "zooms": [{"at": 2.0, "duration": 4.0, "scale": 1.2, "ease": 0.5}],
                    "ken_burns": {"from_scale": 1.0, "to_scale": 1.2},
                    "mask": {"asset": "matte", "offset": 20.0},
                    "motion": {"keys": [{"t": 1.0}, {"t": -1.0, "x": 0.1}]}}},
                {"op": "patch", "item": "clip-3", "patch": {
                    "transition": {"kind": "crossfade", "duration": 0.5}, "over_still": false}},
                {"op": "patch", "item": "text-1", "patch": {"start": 13.5, "duration": 2.0}},
                {"op": "add_item", "track": "broll", "item": {"id": "over", "start": 8.5, "duration": 3.0,
                    "type": "shape", "kind": "rect",
                    "motion": {"keys": [{"t": 0.0}, {"t": 1.4}, {"t": -1.5}]}}},
                {"op": "add_item", "track": "broll", "item": {"id": "view", "start": 11.5, "duration": 4.0,
                    "type": "clip", "asset": "roll"}},
                {"op": "add_item", "track": "music", "item": {"id": "song", "start": 0.0, "duration": 20.0,
                    "type": "clip", "asset": "bed", "fade_out": 1.0}},
                {"op": "add_item", "track": "sfx", "item": {"id": "in", "start": 11.5, "duration": 0.6,
                    "type": "clip", "asset": "hit"}},
                {"op": "add_item", "track": "sfx", "item": {"id": "cut", "start": 18.8, "duration": 0.6,
                    "type": "clip", "asset": "hit"}},
                {"op": "add_marker", "at": -1.0, "note": "unpinned"},
                {"op": "add_marker", "at": 5.0, "note": "before"},
                {"op": "add_marker", "at": 13.5, "note": "on it"},
                {"op": "add_marker", "at": 22.0, "note": "after"},
            ]),
        )
        .unwrap();
        assert_eq!(
            (p.main().items[1].start, p.main().items[2].start),
            (9.5, 19.0)
        );
        let at = |p: &Project, id: &str| {
            let item = p.item(id).unwrap();
            let round = |x: f64| (x * 1e6).round() / 1e6;
            (round(item.start), round(item.duration))
        };
        let markers = |p: &Project| p.markers.iter().map(|m| m.at).collect::<Vec<_>>();
        let keys = |p: &Project, id: &str| {
            let motion = p.item(id).unwrap().motion.clone().unwrap();
            motion.keys.iter().map(|k| k.t).collect::<Vec<_>>()
        };
        // The clip after the crossfade counts, so of the middle clip 9.5 s are its own.

        let mut fast = p.clone();
        let ops =
            |speed| serde_json::json!([{"op": "set_speed", "item": "clip-2", "speed": speed}]);
        run(&mut fast, ops(2.0)).unwrap();
        // Both crossfades still take 0.5 s. What is said up to the last one takes half as long.
        assert_eq!(at(&fast, "clip-2"), (9.5, 5.25));
        assert_eq!(at(&fast, "clip-3"), (14.25, 6.0));
        let clip = fast.item("clip-2").unwrap().clip().unwrap();
        assert_eq!(
            (clip.overlap(), clip.fade_in, clip.fade_out),
            (0.5, 0.2, 0.5)
        );
        let zoom = &clip.zooms[0];
        assert_eq!((zoom.at, zoom.duration, zoom.ease), (1.0, 2.0, 0.25));
        assert_eq!(clip.ken_burns.as_ref().unwrap().phase, [0.0, 1.0]);
        assert_eq!(clip.mask.as_ref().unwrap().offset, 20.0);
        assert_eq!(keys(&fast, "clip-2"), [0.5, 4.5]);
        // Inside: half as far in and half as long. Across the start: only the part over the clip.
        assert_eq!(at(&fast, "text-1"), (11.5, 1.0));
        assert_eq!(at(&fast, "over"), (8.5, 2.0));
        assert!(keys(&fast, "over").is_sorted_by(|a, b| *b < 0.0 || a < b));
        // Footage keeps its own speed and is cut to fit; a sound effect always plays in full.
        assert_eq!(at(&fast, "view"), (10.5, 2.0));
        assert_eq!(at(&fast, "in"), (10.5, 0.6));
        // The sound leading over the cut keeps its distance to the cut.
        assert_eq!(at(&fast, "cut"), (14.05, 0.6));
        // Music still ends with the same picture.
        assert_eq!(at(&fast, "song"), (0.0, 15.25));
        assert_eq!(markers(&fast), [-1.0, 5.0, 11.5, 17.25]);

        let mut slow = p.clone();
        run(&mut slow, ops(0.5)).unwrap();
        assert_eq!(at(&slow, "clip-2"), (9.5, 19.5));
        assert_eq!(at(&slow, "clip-3"), (28.5, 6.0));
        assert_eq!(at(&slow, "text-1"), (17.5, 4.0));
        // Files that are too short play to their end and no further.
        assert_eq!(at(&slow, "view"), (13.5, 5.0));
        assert_eq!(at(&slow, "song"), (0.0, 21.0));
        assert_eq!(at(&slow, "in"), (13.5, 0.6));
        assert_eq!(at(&slow, "cut"), (28.3, 0.6));
        assert_eq!(markers(&slow), [-1.0, 5.0, 17.5, 31.5]);

        // Back at the first speed the edit is as it was, crossfades and all.
        let mut back = fast;
        run(&mut back, ops(1.0)).unwrap();
        for id in ["clip-1", "clip-2", "clip-3", "text-1", "song"] {
            assert_eq!(at(&back, id), at(&p, id), "{id}");
        }
    }

    /// Four seconds of each second clip, a word each second, and a crossfade of 0.5 s on both cuts.
    fn blended() -> Project {
        let mut p = project();
        run(
            &mut p,
            serde_json::json!([
                {"op": "add_clip", "asset": "a", "src_in": 40.0, "duration": 4.0},
                {"op": "set", "path": "/tracks/3/items", "value": (0..24).map(|i| serde_json::json!({
                    "id": format!("cap-{i}"), "start": i, "duration": 0.8, "type": "caption",
                    "words": [{"text": format!("w{i}"), "start": 0.0, "end": 0.8}]
                })).collect::<Vec<_>>()},
            ]),
        )
        .unwrap();
        let fade = crate::project::Transition {
            kind: crate::project::TransitionKind::Crossfade,
            duration: 0.5,
        };
        let change = every_cut(&p, Some(&fade));
        assert_eq!(change.cuts, 2);
        apply_all(&mut p, &change.ops).unwrap();
        p
    }

    /// The words left, each of them on the second of the file it was said at.
    fn on_picture(before: &Project, after: &Project) -> Vec<usize> {
        let words = caption_words(after).into_iter().map(|(word, at)| {
            let i: usize = word[1..].parse().unwrap();
            let (was, is) = (shown_at(before, i as f64 + 0.4), shown_at(after, at + 0.4));
            assert!(
                (was.1 - is.1).abs() < 0.41,
                "{word} moved from {} to {}",
                was.1,
                is.1
            );
            i
        });
        words.collect()
    }

    #[test]
    fn an_edit_at_a_crossfade_keeps_every_word_on_its_picture() {
        let before = blended();
        let starts = |p: &Project| p.main().items.iter().map(|i| i.start).collect::<Vec<_>>();
        assert_eq!(starts(&before), [0.0, 10.0, 20.0]);
        let overlaps = |p: &Project| {
            let clips = p.main().items.windows(2);
            clips.map(|w| w[0].end() - w[1].start).collect::<Vec<_>>()
        };
        for (op, end, fades, gone) in [
            // Beside both of them, up to the first one, over it, and a piece of its middle.
            (
                serde_json::json!({"op": "cut_range", "from": 3.0, "to": 5.0}),
                22.0,
                2,
                3..5,
            ),
            (
                serde_json::json!({"op": "cut_range", "from": 9.0, "to": 10.0}),
                23.0,
                1,
                9..10,
            ),
            (
                serde_json::json!({"op": "cut_range", "from": 10.0, "to": 12.0}),
                22.0,
                2,
                10..12,
            ),
            (
                serde_json::json!({"op": "cut_range", "from": 9.0, "to": 12.0}),
                21.0,
                1,
                9..12,
            ),
            (
                serde_json::json!({"op": "split", "at": 10.2}),
                24.0,
                1,
                0..0,
            ),
            (serde_json::json!({"op": "split", "at": 9.9}), 24.0, 1, 0..0),
            (
                serde_json::json!({"op": "delete", "item": "clip-2"}),
                14.0,
                1,
                10..20,
            ),
            // The end of the first clip: before the cut, inside the crossfade and outwards.
            (
                serde_json::json!({"op": "trim", "item": "clip-1", "end": 8.0}),
                22.0,
                1,
                8..10,
            ),
            (
                serde_json::json!({"op": "trim", "item": "clip-1", "end": 10.3}),
                24.0,
                2,
                0..0,
            ),
            (
                serde_json::json!({"op": "trim", "item": "clip-1", "end": 11.5}),
                25.0,
                2,
                0..0,
            ),
            (
                serde_json::json!({"op": "trim", "item": "clip-2", "start": 12.0}),
                22.0,
                2,
                10..12,
            ),
            (
                serde_json::json!({"op": "trim", "item": "clip-2", "start": 9.0}),
                25.0,
                2,
                0..0,
            ),
            (
                serde_json::json!({"op": "set_speed", "item": "clip-2", "speed": 2.0}),
                19.0,
                2,
                0..0,
            ),
            (
                serde_json::json!({"op": "duplicate", "item": "clip-1"}),
                34.0,
                2,
                0..0,
            ),
        ] {
            let mut p = before.clone();
            run(&mut p, serde_json::json!([op])).unwrap();
            assert!((main_end(&p) - end).abs() < EPS, "{op}: {}", main_end(&p));
            let left = on_picture(&before, &p);
            let wanted: Vec<usize> = (0..24).filter(|i| !gone.contains(i)).collect();
            assert_eq!(left, wanted, "{op}");
            let own = overlaps(&p).into_iter().filter(|o| *o > EPS).count();
            assert_eq!(own, fades, "{op}: {:?}", overlaps(&p));
        }
        // One that is not near an edit stays to the last bit.
        let mut p = before.clone();
        run(
            &mut p,
            serde_json::json!([{"op": "cut_range", "from": 1.0, "to": 2.0}]),
        )
        .unwrap();
        assert_eq!(
            p.item("clip-2").unwrap().body,
            before.item("clip-2").unwrap().body
        );
        assert_eq!(p.item("clip-2").unwrap().duration, 10.5);
    }

    #[test]
    fn time_put_in_moves_the_words_after_it_and_not_a_narration_that_goes_on() {
        // One caption page over both clips.
        let longer = serde_json::json!([{"op": "trim", "item": "clip-1", "end": 12.0}]);
        let mut p = project();
        run(&mut p, longer.clone()).unwrap();
        let at = |p: &Project, word: usize| {
            let words = caption_words(p);
            words
                .into_iter()
                .find(|w| w.0 == format!("w{word}"))
                .unwrap()
                .1
        };
        assert!((at(&p, 9) - 9.0).abs() < EPS && (at(&p, 10) - 12.0).abs() < EPS);

        // A voice tells the story over silent pictures. It goes on, and so do its captions.
        let mut p = project();
        p.kind = VideoKind::Explainer;
        p.assets.push(Asset {
            id: "mic".into(),
            role: AssetRole::Voice,
            kind: AssetKind::Audio,
            ..p.assets[0].clone()
        });
        run(
            &mut p,
            serde_json::json!([
                {"op": "patch", "item": "clip-1", "patch": {"muted": true}},
                {"op": "patch", "item": "clip-2", "patch": {"muted": true}},
                {"op": "add_item", "track": "sfx", "item": {"id": "voice", "start": 0.0,
                    "duration": 15.0, "type": "clip", "asset": "mic"}},
                {"op": "add_item", "track": "sfx", "item": {"id": "later", "start": 15.0,
                    "duration": 5.0, "type": "clip", "asset": "mic", "src_in": 15.0}},
            ]),
        )
        .unwrap();
        run(&mut p, longer).unwrap();
        assert_eq!(p.item("voice").unwrap().duration, 15.0);
        assert_eq!(p.item("later").unwrap().start, 17.0);
        assert!((at(&p, 12) - 12.0).abs() < EPS && (at(&p, 16) - 18.0).abs() < EPS);
    }

    #[test]
    fn repeated_music_has_no_hole_when_time_is_put_in() {
        let mut p = project();
        p.assets.push(Asset {
            id: "song".into(),
            kind: AssetKind::Audio,
            role: AssetRole::Music,
            duration: 12.0,
            ..p.assets[0].clone()
        });
        run(
            &mut p,
            serde_json::json!([
                {"op": "add_clip", "asset": "song", "start": 0.0, "duration": 12.0},
                {"op": "add_clip", "asset": "song", "start": 12.0, "duration": 8.0},
            ]),
        )
        .unwrap();
        for op in [
            serde_json::json!({"op": "set_speed", "item": "clip-1", "speed": 0.5}),
            serde_json::json!({"op": "trim", "item": "clip-1", "end": 14.0}),
            serde_json::json!({"op": "duplicate", "item": "clip-1"}),
            serde_json::json!({"op": "add_clip", "asset": "a", "index": 1, "duration": 3.0}),
            serde_json::json!({"op": "add_clip", "asset": "a", "duration": 9.0}),
            serde_json::json!({"op": "cut_range", "from": 4.0, "to": 15.0}),
        ] {
            let mut p = p.clone();
            run(&mut p, serde_json::json!([op])).unwrap();
            let mut t = 0.0;
            for bed in &p.track("music").unwrap().items {
                assert!(
                    (bed.start - t).abs() < EPS,
                    "{op}: silent from {t} to {}",
                    bed.start
                );
                t = bed.end();
            }
            assert!((t - main_end(&p)).abs() < EPS, "{op}: music to {t}");
        }
    }

    #[test]
    fn set_speed_takes_a_separate_voice_and_a_cut_out_along() {
        let mut p = project();
        let mic = Asset {
            id: "mic".into(),
            role: AssetRole::Voice,
            kind: AssetKind::Audio,
            ..p.assets[0].clone()
        };
        p.assets.push(mic);
        run(
            &mut p,
            serde_json::json!([
                {"op": "add_item", "track": "music", "item": {"id": "voice", "start": 0.0, "duration": 20.0,
                    "type": "clip", "asset": "mic", "src_in": 1.0}},
                // The same recording at the same moment, and at another one.
                {"op": "add_item", "track": "broll", "item": {"id": "cutout", "start": 12.0, "duration": 3.0,
                    "type": "clip", "asset": "a", "src_in": 22.0}},
                {"op": "add_item", "track": "broll", "item": {"id": "flashback", "start": 16.0, "duration": 2.0,
                    "type": "clip", "asset": "a", "src_in": 3.0}},
            ]),
        )
        .unwrap();
        let before = p.clone();
        let ops = serde_json::json!([{"op": "set_speed", "item": "clip-2", "speed": 1.25}]);
        let changed = run(&mut p, ops).unwrap().remove(0).items;
        // What the voice says at each word is what it said there before.
        let said = |p: &Project, t: f64| {
            let item = p.tracks[4].items.iter().find(|i| i.contains(t)).unwrap();
            let clip = item.clip().unwrap();
            clip.src_in + (t - item.start) * clip.speed
        };
        for ((word, old), (_, new)) in caption_words(&before).into_iter().zip(caption_words(&p)) {
            let (was, is) = (said(&before, old + 0.01), said(&p, new + 0.01));
            assert!((was - is).abs() < 0.01, "{word}: {was} s, now {is} s");
        }
        let speed = |id: &str| p.item(id).unwrap().clip().unwrap().speed;
        assert_eq!((speed("voice"), speed("flashback")), (1.0, 1.0));
        assert_eq!(speed("cutout"), 1.25);
        let cutout = p.item("cutout").unwrap();
        assert!((cutout.start - 11.6).abs() < EPS && (cutout.duration - 2.4).abs() < EPS);
        assert_eq!(
            changed.len(),
            3,
            "the clip, the voice over it and the cut-out: {changed:?}"
        );
    }

    #[test]
    fn set_speed_on_another_track_changes_that_clip_only() {
        let mut p = project();
        p.assets.push(Asset {
            id: "pic".into(),
            kind: AssetKind::Image,
            duration: 0.0,
            ..p.assets[0].clone()
        });
        run(
            &mut p,
            serde_json::json!([
                {"op": "add_clip", "asset": "a", "track": "broll", "start": 1.0, "duration": 2.0},
                {"op": "add_clip", "asset": "a", "track": "broll", "start": 5.0, "duration": 2.0},
                {"op": "add_clip", "asset": "pic", "track": "broll", "start": 9.0, "duration": 2.0},
            ]),
        )
        .unwrap();
        let before = p.clone();
        let set = |item: &str, speed: f64| serde_json::json!([{"op": "set_speed", "item": item, "speed": speed}]);
        run(&mut p, set("clip-3", 0.5)).unwrap();
        assert_eq!(
            p.item("clip-3").unwrap().duration,
            4.0,
            "it may touch the next clip"
        );
        let mut rest = p.clone();
        *rest.item_mut("clip-3").unwrap() = before.item("clip-3").unwrap().clone();
        assert_eq!(rest, before);

        let p = &mut before.clone();
        for (item, speed, why) in [
            ("clip-3", 0.4, "run into clip-4"),
            ("clip-3", 0.04, "must be from 0.05 to 16"),
            ("clip-3", 0.0, "must be from 0.05 to 16"),
            ("clip-5", 2.0, "picture"),
            ("text-1", 2.0, "not a clip"),
            ("nope", 2.0, "no item"),
        ] {
            let error = format!("{:#}", run(p, set(item, speed)).unwrap_err());
            assert!(error.contains(why), "{item} at {speed}: {error}");
            assert_eq!(*p, before);
        }
        // The old way keeps the length, and says how to change it when the file is too short.
        let faster =
            serde_json::json!([{"op": "patch", "item": "clip-1", "patch": {"speed": 2.0}}]);
        run(p, faster).unwrap();
        assert_eq!(p.item("clip-1").unwrap().duration, 10.0);
        let too_far =
            serde_json::json!([{"op": "patch", "item": "clip-2", "patch": {"speed": 5.0}}]);
        let error = format!("{:#}", run(p, too_far).unwrap_err());
        assert!(
            error.contains("past the end")
                && error.contains(r#"{"op":"set_speed","item":"clip-2","speed":5}"#),
            "{error}"
        );
    }

    #[test]
    fn values_no_render_can_use_are_refused_and_change_nothing() {
        let mut p = project();
        let before = p.clone();
        for op in [
            r#"{"op":"add_text","text":"far","start":1e300,"duration":1}"#,
            r#"{"op":"add_text","text":"early","start":-5,"duration":1}"#,
            r#"{"op":"patch","item":"clip-1","patch":{"volume":-1}}"#,
            r#"{"op":"set","path":"/canvas/width","value":100000}"#,
            r#"{"op":"patch","item":"clip-1","patch":{"speed":0.02}}"#,
        ] {
            let ops = parse_ops(op).unwrap();
            let error = format!("{:#}", apply_all(&mut p, &ops).unwrap_err());
            assert!(error.contains("at /"), "{op}: {error}");
            assert_eq!(p, before, "{op}");
        }
        // A good op ahead of a bad one is undone with it.
        let ops = parse_ops(
            r#"[{"op":"add_marker","at":1,"note":"kept?"},{"op":"add_text","text":"early","start":-5,"duration":1}]"#,
        )
        .unwrap();
        assert!(apply_all(&mut p, &ops).is_err());
        assert_eq!(p, before);
    }

    #[test]
    fn cut_range_cuts_only_what_the_project_holds() {
        let mut p = project();
        let before = p.clone();
        let length = p.duration();
        for (from, to) in [
            (100.0, 200.0),
            (length, length + 1.0),
            (3.0, 2.0),
            (f64::NAN, 1.0),
            (0.0, f64::INFINITY),
        ] {
            let error = format!(
                "{:#}",
                apply(&mut p, &Op::CutRange { from, to }).unwrap_err()
            );
            assert_eq!(p, before, "{from}..{to}: {error}");
            if from >= length {
                assert!(error.contains(&format!("{length:.3}")), "{error}");
            }
        }
        let done = apply(
            &mut p,
            &Op::CutRange {
                from: length - 1.0,
                to: length + 5.0,
            },
        )
        .unwrap();
        assert!(done.summary.contains("(1.000s)"), "{}", done.summary);
        assert!((p.duration() - (length - 1.0)).abs() < EPS);
        // A note pinned past the end is still there to cut.
        let mut p = before;
        let at = length + 3.0;
        apply(
            &mut p,
            &Op::AddMarker {
                at,
                note: "late".into(),
            },
        )
        .unwrap();
        apply(
            &mut p,
            &Op::CutRange {
                from: at - 1.0,
                to: at + 1.0,
            },
        )
        .unwrap();
        assert!(p.markers.is_empty());
    }

    #[test]
    fn a_misspelled_op_field_is_refused() {
        let error = format!(
            "{:#}",
            parse_ops(r#"{"op":"cut_range","from":1,"to":2,"bogus":true}"#).unwrap_err()
        );
        assert!(error.contains("bogus"), "{error}");
    }

    /// Thousands of random op batches, edge values included (zero, negative, NaN, past the end):
    /// a batch either fails and leaves the project exactly as it was, or succeeds and leaves a
    /// project that validates. Nothing panics. Seeded, so a failure names its batch.
    #[test]
    fn random_op_batches_never_panic_or_corrupt_the_project() {
        let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let time = |next: &mut dyn FnMut() -> u64| match next() % 8 {
            0 => 0.0,
            1 => -1.5,
            2 => f64::NAN,
            3 => 1e9,
            4 => f64::INFINITY,
            _ => (next() % 3_000) as f64 / 100.0,
        };
        let mut applied = 0;
        for batch in 0..2_000 {
            let mut p = project();
            let ids: Vec<String> = p
                .tracks
                .iter()
                .flat_map(|t| &t.items)
                .map(|i| i.id.clone())
                .chain(["missing".to_string()])
                .collect();
            let mut ops = Vec::new();
            for _ in 0..(1 + next() % 6) {
                let item = ids[(next() % ids.len() as u64) as usize].clone();
                let a = time(&mut next);
                let b = time(&mut next);
                // JSON numbers cannot be NaN or infinite; those become null.
                let num = |x: f64| serde_json::json!(x);
                ops.push(match next() % 14 {
                    13 => Op::SetSpeed {
                        item,
                        speed: [0.05, 0.5, 1.5, 2.0, 16.0, a][(next() % 6) as usize],
                    },
                    10 => Op::Patch {
                        item,
                        patch: match next() % 4 {
                            0 => serde_json::json!({ "duration": num(a) }),
                            1 => serde_json::json!({ "start": num(a) }),
                            2 => serde_json::json!({ "speed": num(b) }),
                            _ => serde_json::json!({ "src_in": num(a) }),
                        },
                    },
                    11 => Op::Set {
                        path: [
                            "/canvas/fps",
                            "/captions/size",
                            "/canvas/width",
                            "/captions/position",
                        ][(next() % 4) as usize]
                            .into(),
                        value: num(a),
                    },
                    12 => Op::Set {
                        path: format!("/tracks/{}/items/0/duration", next() % 7),
                        value: num(b),
                    },
                    0 => Op::CutRange { from: a, to: b },
                    1 => Op::Split { at: a, track: None },
                    2 => Op::Trim {
                        item,
                        start: Some(a),
                        end: (next() % 2 == 0).then_some(b),
                    },
                    3 => Op::Move {
                        item,
                        start: Some(a),
                        track: None,
                        index: (next() % 2 == 0).then_some((next() % 4) as usize),
                    },
                    4 => Op::Delete { item },
                    5 => Op::Duplicate { item },
                    6 => Op::AddClip {
                        asset: "a".into(),
                        track: None,
                        start: (next() % 2 == 0).then_some(a),
                        index: None,
                        src_in: b.abs().min(80.0),
                        duration: Some(a),
                        frame: None,
                        volume: None,
                        duck: None,
                    },
                    7 => Op::AddText {
                        text: "x".into(),
                        start: a,
                        duration: b,
                        preset: TextPreset::default(),
                        position: None,
                        style: None,
                        anim_in: None,
                        anim_out: None,
                        track: None,
                    },
                    8 => Op::AddZoom {
                        at: a,
                        duration: b,
                        scale: 1.2,
                        focus: None,
                        ease: 0.2,
                    },
                    _ => Op::AddMarker {
                        at: a,
                        note: "n".into(),
                    },
                });
            }
            let before = p.clone();
            let result =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| apply_all(&mut p, &ops)));
            let Ok(result) = result else {
                panic!("batch {batch} panicked: {ops:?}");
            };
            match result {
                Ok(_) => {
                    applied += 1;
                    assert!(
                        p.validate().is_ok(),
                        "batch {batch} left an invalid project: {:?}\n{ops:?}",
                        p.validate().err()
                    );
                    assert!(p.duration().is_finite(), "batch {batch}: {ops:?}");
                }
                Err(_) => assert_eq!(p, before, "batch {batch} failed but changed the project"),
            }
        }
        // The edge values must not make every batch fail; most batches have to do something.
        assert!(applied > 200, "only {applied} of 2000 batches applied");
    }
}
