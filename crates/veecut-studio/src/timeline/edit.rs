//! What the timeline's tools and gestures do to a project: each takes the project and what is
//! selected and gives the ops, one step to undo, without drawing anything.
//!
//! Tracks a person locked are left alone. Nothing lands under something else: where an item would
//! cover another one on its track it goes to a free track of the same kind, or to a new one.

use std::collections::{HashMap, HashSet};

use anyhow::{Result, ensure};
use serde_json::{Map, Value, json};
use veecut_engine::{
    derive,
    ops::{self, Op},
    project::*,
};

/// Items that share less than this many seconds only touch.
const TOUCH: f64 = 0.02;

/// An edit that was worked out on a copy of the project.
pub(crate) struct Edit {
    pub ops: Vec<Op>,
    /// What is selected once it is done.
    pub selection: HashSet<String>,
}

/// The edit that `work` makes of a copy, as one op for each part of the project it changed.
fn worked(
    project: &Project,
    work: impl FnOnce(&mut Project) -> Result<HashSet<String>>,
) -> Result<Edit> {
    let mut next = project.clone();
    let selection = work(&mut next)?;
    Ok(Edit {
        ops: derive::changes(project, &next),
        selection,
    })
}

/// A piece of a style pack. They lie in a row of their own.
pub(super) fn is_look(item: &Item) -> bool {
    item.id.starts_with("look-")
}

/// Every item with its track.
fn all(project: &Project) -> impl Iterator<Item = (&Track, &Item)> + Clone {
    let tracks = project.tracks.iter();
    tracks.flat_map(|track| track.items.iter().map(move |item| (track, item)))
}

/// The selected items that may be changed by hand, in the project's order.
pub(crate) fn chosen<'a>(
    project: &'a Project,
    selection: &'a HashSet<String>,
) -> impl Iterator<Item = (&'a Track, &'a Item)> + Clone {
    all(project).filter(|(track, item)| !track.locked && selection.contains(&item.id))
}

/// `item` and what is grouped with it.
pub(crate) fn together(project: &Project, item: &Item) -> Vec<String> {
    let Some(group) = &item.group else {
        return vec![item.id.clone()];
    };
    all(project)
        .filter(|(track, other)| !track.locked && other.group.as_ref() == Some(group))
        .map(|(_, other)| other.id.clone())
        .collect()
}

// Cutting ------------------------------------------------------------------------------------

pub(super) fn can_split_at(item: &Item, at: f64) -> bool {
    item.start + 1e-6 < at && item.end() - 1e-6 > at
}

/// What a cutting command does with the clips the playhead is over.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cut {
    Split,
    /// Take off everything before the playhead.
    Before,
    /// Take off everything after it.
    After,
}

/// What S, Q, W and their tools cut: the selected items under `at`, or with none of those, the
/// main clip there. Titles, captions and music over the clip stay whole.
pub(crate) fn cut_targets<'a>(
    project: &'a Project,
    selection: &'a HashSet<String>,
    at: f64,
) -> impl Iterator<Item = (&'a Track, &'a Item)> {
    let under = move |selected: bool| {
        all(project).filter(move |(track, item)| {
            !track.locked
                && can_split_at(item, at)
                && if selected {
                    selection.contains(&item.id)
                } else {
                    track.kind == TrackKind::Main
                }
        })
    };
    under(under(true).next().is_some())
}

/// The ops for `cut` at `at`; none when there is nothing to cut. Trimming the main clip closes
/// the gap on every track, so when it is one of the targets nothing else is trimmed.
pub(crate) fn cut_ops(
    project: &Project,
    selection: &HashSet<String>,
    at: f64,
    cut: Cut,
) -> Vec<Op> {
    let targets: Vec<_> = cut_targets(project, selection, at).collect();
    if cut == Cut::Split {
        let mut tracks: Vec<&str> = targets.iter().map(|(track, _)| track.id.as_str()).collect();
        tracks.dedup();
        return tracks
            .into_iter()
            .map(|track| Op::Split {
                at,
                track: Some(track.into()),
            })
            .collect();
    }
    let main = targets
        .iter()
        .position(|(track, _)| track.kind == TrackKind::Main);
    let targets = main.map_or(&targets[..], |main| &targets[main..=main]);
    targets
        .iter()
        .map(|(_, item)| {
            // A caption keeps the words whose middle is on the kept side. With none left it goes.
            if let ItemBody::Caption(caption) = &item.body
                && !caption.words.iter().any(|word| {
                    let after = item.start + (word.start + word.end) / 2.0 >= at;
                    after == (cut == Cut::Before)
                })
            {
                return Op::Delete {
                    item: item.id.clone(),
                };
            }
            Op::Trim {
                item: item.id.clone(),
                start: (cut == Cut::Before).then_some(at),
                end: (cut == Cut::After).then_some(at),
            }
        })
        .collect()
}

/// Main track last: deleting a main clip takes its time out of every other track, and with it
/// items that are themselves to be deleted.
pub(crate) fn delete_ops(project: &Project, selection: &HashSet<String>) -> Vec<Op> {
    [false, true]
        .into_iter()
        .flat_map(|main| {
            chosen(project, selection)
                .filter(move |(track, _)| (track.kind == TrackKind::Main) == main)
        })
        .map(|(_, item)| Op::Delete {
            item: item.id.clone(),
        })
        .collect()
}

// Where things land --------------------------------------------------------------------------

/// Whether a file of `kind` may go on a `track` track. A Files card dragged onto a track and a
/// file dropped from outside follow the same rule.
pub(crate) fn takes(track: TrackKind, kind: AssetKind) -> bool {
    matches!(
        track,
        TrackKind::Main | TrackKind::Overlay | TrackKind::Audio
    ) && !(track == TrackKind::Audio && kind == AssetKind::Image)
        && kind != AssetKind::Lut
}

/// Where a clip dropped on `track` at `time` will start. The main track plays its clips back to
/// back, so the engine puts a new one at the next cut at or after `time`, or at the end; every
/// other track takes the time as it is.
pub(crate) fn landing(track: &Track, time: f64) -> f64 {
    if track.kind != TrackKind::Main {
        return time;
    }
    track
        .items
        .iter()
        .map(|item| item.start)
        // The same tolerance `add_clip` uses to find the cut.
        .find(|start| *start >= time - 1e-6)
        .unwrap_or_else(|| track.items.last().map_or(0.0, Item::end))
}

/// The main clip that starts at the cut nearest to `at`.
pub(crate) fn nearest_cut(project: &Project, at: f64) -> Option<&Item> {
    let cuts = project.main().items.iter().skip(1);
    cuts.min_by(|a, b| (a.start - at).abs().total_cmp(&(b.start - at).abs()))
}

/// Whether an item from a `from` track may move to a `to` track. Clips also go from the main
/// video to the layers over it and back.
pub(super) fn moves_to(item: &Item, from: TrackKind, to: TrackKind) -> bool {
    use TrackKind::{Main, Overlay};
    from == to || (item.clip().is_some() && matches!((from, to), (Main, Overlay) | (Overlay, Main)))
}

/// Whether something on the track is in the way of an item from `from` to `to`. Captions share
/// their one track.
fn taken(track: &Track, (from, to): (f64, f64), moving: &HashSet<String>) -> bool {
    track.kind != TrackKind::Captions
        && track.items.iter().any(|item| {
            !is_look(item)
                && !moving.contains(&item.id)
                && item.start < to - TOUCH
                && item.end() > from + TOUCH
        })
}

/// The track of this kind with room for an item from `span.0` to `span.1`: `prefer`, else the
/// next one above it, else any. None: it takes a new one.
fn free_track(
    project: &Project,
    kind: TrackKind,
    prefer: Option<usize>,
    span: (f64, f64),
    moving: &HashSet<String>,
) -> Option<usize> {
    let room = |index: usize| {
        let track = &project.tracks[index];
        track.kind == kind && !track.locked && !taken(track, span, moving)
    };
    if let Some(index) = prefer.filter(|index| room(*index)) {
        return Some(index);
    }
    let first = prefer.unwrap_or(0);
    let last = project.tracks.len();
    (first..last).chain((0..first).rev()).find(|index| {
        let track = &project.tracks[*index];
        let off = if kind == TrackKind::Audio {
            track.muted
        } else {
            track.hidden
        };
        !off && room(*index)
    })
}

/// The op that adds a track of `kind` on top of the others, with a name of its own.
fn new_track(project: &Project, kind: TrackKind) -> Op {
    let word = match kind {
        TrackKind::Text => "Text",
        TrackKind::Captions => "Captions",
        TrackKind::Audio => "Sound",
        TrackKind::Main | TrackKind::Overlay => "Layer",
    };
    let named = |name: &str| project.tracks.iter().any(|track| track.name == name);
    let mut name = word.to_owned();
    let mut n = 2;
    while named(&name) {
        name = format!("{word} {n}");
        n += 1;
    }
    Op::AddTrack {
        kind,
        name: Some(name),
    }
}

/// The id of a track with room for something new, and the op that makes it when there was none.
pub(crate) fn room_for(
    project: &Project,
    kind: TrackKind,
    prefer: Option<usize>,
    span: (f64, f64),
) -> (Vec<Op>, String) {
    if let Some(index) = free_track(project, kind, prefer, span, &HashSet::new()) {
        return (Vec::new(), project.tracks[index].id.clone());
    }
    let add = new_track(project, kind);
    let mut next = project.clone();
    let id = ops::apply(&mut next, &add).map_or_else(|_| String::new(), |done| done.items.concat());
    (vec![add], id)
}

/// Like [`room_for`], in a copy that is being worked on.
fn make_room(
    p: &mut Project,
    kind: TrackKind,
    prefer: Option<usize>,
    span: (f64, f64),
    moving: &HashSet<String>,
) -> Result<String> {
    if let Some(index) = free_track(p, kind, prefer, span, moving) {
        return Ok(p.tracks[index].id.clone());
    }
    let add = new_track(p, kind);
    Ok(ops::apply(p, &add)?.items.concat())
}

/// Where items that are being dragged would be let go.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Onto {
    Track(usize),
    /// Above the top row, or below the last one for a sound.
    New,
}

/// An empty track of `kind` that nothing lies above, so it can stand in for a new one.
fn spare_track(project: &Project, kind: TrackKind, moving: &HashSet<String>) -> Option<usize> {
    let empty = |track: &Track| track.items.iter().all(|item| moving.contains(&item.id));
    let spare = |track: &Track| {
        track.kind == kind && empty(track) && !track.locked && !track.hidden && !track.muted
    };
    let above = |index: usize| project.tracks[index + 1..].iter();
    (0..project.tracks.len()).rev().find(|&index| {
        let sound = |track: &Track| track.kind == TrackKind::Audio;
        spare(&project.tracks[index])
            && (kind == TrackKind::Audio || above(index).all(|track| sound(track) || empty(track)))
    })
}

/// Lets go of `items`, each at its new start, on `onto` or on the tracks they are from.
pub(super) fn drop_items(
    project: &Project,
    items: &[(String, f64)],
    onto: Option<Onto>,
) -> Result<Edit> {
    let moving: HashSet<String> = items.iter().map(|(id, _)| id.clone()).collect();
    let stays = |(id, start): &(String, f64)| {
        project.find(id).is_none_or(|(t, i)| {
            let (track, item) = (&project.tracks[t], &project.tracks[t].items[i]);
            let covers = |item: &Item, start: f64| {
                let span = (start, start + item.duration);
                taken(track, span, &moving)
            };
            // Lying over something already it may go on doing so.
            onto.is_none_or(|onto| onto == Onto::Track(t))
                && (!covers(item, *start) || covers(item, item.start))
        })
    };
    if items.iter().all(stays) {
        let ops = items.iter().map(|(id, start)| Op::Move {
            item: id.clone(),
            start: Some(*start),
            track: None,
            index: None,
        });
        return Ok(Edit {
            ops: ops.collect(),
            selection: moving,
        });
    }
    worked(project, |p| {
        let mut made = None;
        for (id, start) in items {
            let Some((t, i)) = p.find(id) else { continue };
            let (from, item) = (p.tracks[t].kind, p.tracks[t].items[i].clone());
            let span = (*start, start + item.duration);
            let track = match (onto, &made) {
                (Some(Onto::New), Some(track)) => String::clone(track),
                (Some(Onto::New), None) => {
                    let kind = if from == TrackKind::Main {
                        TrackKind::Overlay
                    } else {
                        from
                    };
                    let track = match spare_track(p, kind, &moving) {
                        Some(index) => p.tracks[index].id.clone(),
                        None => {
                            let add = new_track(p, kind);
                            ops::apply(p, &add)?.items.concat()
                        }
                    };
                    made = Some(track.clone());
                    track
                }
                (Some(Onto::Track(to)), _) if p.tracks[to].kind != TrackKind::Main => {
                    let kind = p.tracks[to].kind;
                    make_room(p, kind, Some(to), span, &moving)?
                }
                _ => make_room(p, from, Some(t), span, &moving)?,
            };
            leave(p, &item, from, *start, &track)?;
        }
        Ok(moving.clone())
    })
}

/// Moves one item to `start` on another track. A main clip keeps its sound as a layer.
fn leave(p: &mut Project, item: &Item, from: TrackKind, start: f64, track: &str) -> Result<()> {
    let op = Op::Move {
        item: item.id.clone(),
        start: Some(start),
        track: Some(track.into()),
        index: None,
    };
    ops::apply(p, &op)?;
    let heard = item.clip().is_some_and(|clip| {
        let asset = p.asset(&clip.asset);
        !clip.muted && asset.is_some_and(|asset| asset.kind == AssetKind::Video && asset.has_audio)
    });
    if from == TrackKind::Main && heard {
        ops::apply(p, &patch(&item.id, json!({"heard": true})))?;
    }
    Ok(())
}

/// Puts a layer among the main clips, at position `index`. One that was silent stays so.
pub(super) fn join_main(project: &Project, id: &str, index: usize) -> Result<Edit> {
    worked(project, |p| {
        let heard = p
            .item(id)
            .and_then(Item::clip)
            .is_none_or(|clip| clip.heard);
        let main = p.main().id.clone();
        // What only a layer has.
        ops::apply(p, &patch(id, json!({"blend": "normal", "frame": null})))?;
        ops::apply(
            p,
            &Op::Move {
                item: id.into(),
                start: None,
                track: Some(main),
                index: Some(index),
            },
        )?;
        if !heard {
            ops::apply(p, &patch(id, json!({"muted": true})))?;
        }
        Ok(HashSet::from([id.to_owned()]))
    })
}

/// Puts the selected main clips, in their order, before the `before`th of the others.
pub(super) fn reorder_ops(
    project: &Project,
    selection: &HashSet<String>,
    before: usize,
) -> Vec<Op> {
    let mut order: Vec<&str> = (project.main().items.iter())
        .map(|item| item.id.as_str())
        .collect();
    let (moving, others): (Vec<&str>, Vec<&str>) =
        order.iter().partition(|id| selection.contains(**id));
    let next = others.get(before).copied();
    let mut moves = Vec::new();
    for id in moving {
        let place = |order: &[&str], id: &str| order.iter().position(|other| *other == id);
        let Some(from) = place(&order, id) else {
            continue;
        };
        order.remove(from);
        let to = next
            .and_then(|next| place(&order, next))
            .unwrap_or(order.len());
        order.insert(to, id);
        if to != from {
            moves.push(Op::Move {
                item: id.into(),
                start: None,
                track: None,
                index: Some(to),
            });
        }
    }
    moves
}

// Copies -------------------------------------------------------------------------------------

/// Copied items with the track each is from.
#[derive(Clone, Default)]
pub(crate) struct Copied(Vec<(TrackKind, String, Item)>);

impl Copied {
    pub fn of(project: &Project, selection: &HashSet<String>) -> Self {
        let items = all(project).filter(|(_, item)| selection.contains(&item.id));
        Self(
            items
                .map(|(track, item)| (track.kind, track.id.clone(), item.clone()))
                .collect(),
        )
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether any selected item can take the look of what was copied.
    pub fn suits(&self, project: &Project, selection: &HashSet<String>) -> bool {
        chosen(project, selection).any(|(track, item)| self.look_for(track.kind, item).is_some())
    }

    /// The first copied item that can lend its look to `item`.
    fn look_for(&self, kind: TrackKind, item: &Item) -> Option<Map<String, Value>> {
        self.0
            .iter()
            .find_map(|(from, _, copied)| look(copied, *from, item, kind))
    }

    /// The captions, titles and files in words, for the system's clipboard.
    pub fn words(&self) -> String {
        let words = self.0.iter().map(|(_, _, item)| match &item.body {
            ItemBody::Text(text) => super::strip_emphasis(&text.text),
            ItemBody::Caption(caption) => {
                let words: Vec<_> = caption.words.iter().map(|word| word.text.trim()).collect();
                words.join(" ")
            }
            ItemBody::Clip(clip) => clip.asset.clone(),
            ItemBody::Shape(_) | ItemBody::Adjust(_) => item.id.clone(),
        });
        words.collect::<Vec<_>>().join("\n")
    }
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

/// Puts the copied items in at `at`, as far apart as they were. Main clips go in at the next cut,
/// and what was copied with them stays over them.
pub(crate) fn paste(project: &Project, copied: &Copied, at: f64) -> Result<Edit> {
    worked(project, |p| {
        let mut fresh = HashSet::new();
        let mut groups: HashMap<&str, String> = HashMap::new();
        let first = (copied.0.iter())
            .map(|(_, _, item)| item.start)
            .fold(f64::INFINITY, f64::min);
        // Where each copied main clip was, and where its copy is.
        let mut clips: Vec<(f64, f64, String)> = Vec::new();
        let (main, mut index) = {
            let main = p.main();
            let next = main.items.iter().position(|item| item.start >= at - 1e-6);
            (main.id.clone(), next.unwrap_or(main.items.len()))
        };
        let (mains, others): (Vec<_>, Vec<_>) =
            (copied.0.iter()).partition(|(kind, _, _)| *kind == TrackKind::Main);
        ensure!(
            mains.is_empty() || !p.main().locked,
            "The main video is locked."
        );
        for (_, track, item) in mains.into_iter().chain(others) {
            let mut copy = item.clone();
            copy.id = p.new_id(prefix(item));
            if let Some(group) = &item.group {
                let taken = groups.len();
                let name = groups
                    .entry(group.as_str())
                    .or_insert_with(|| new_group(p, taken));
                copy.group = Some(name.clone());
            }
            let id = copy.id.clone();
            fresh.insert(id.clone());
            let kind = kind_of(copied, item);
            if kind == TrackKind::Main {
                if clips.is_empty()
                    && let Some(clip) = copy.clip_mut()
                {
                    clip.transition = None;
                }
                let track = main.clone();
                ops::apply(p, &Op::AddItem { track, item: copy })?;
                let to = Op::Move {
                    item: id.clone(),
                    start: None,
                    track: None,
                    index: Some(index),
                };
                ops::apply(p, &to)?;
                index += 1;
                clips.push((item.start, item.end(), id));
                continue;
            }
            let over = clips
                .iter()
                .rfind(|(from, _, _)| *from <= item.start + 1e-6)
                .or(clips.first());
            copy.start = match over {
                Some((from, _, id)) => {
                    let now = p.item(id).map_or(at, |clip| clip.start);
                    (now + item.start - from).max(0.0)
                }
                None => at + item.start - first,
            };
            let span = (copy.start, copy.end());
            let prefer = p
                .track_index(track)
                .filter(|index| p.tracks[*index].kind == kind);
            let track = make_room(p, kind, prefer, span, &HashSet::new())?;
            ops::apply(p, &Op::AddItem { track, item: copy })?;
        }
        // A group of one is none.
        for name in groups.values() {
            let members: Vec<String> = all(p)
                .filter(|(_, item)| item.group.as_ref() == Some(name))
                .map(|(_, item)| item.id.clone())
                .collect();
            if let [one] = &members[..] {
                ops::apply(p, &patch(one, json!({"group": null})))?;
            }
        }
        Ok(fresh)
    })
}

fn kind_of(copied: &Copied, item: &Item) -> TrackKind {
    let of = copied.0.iter().find(|(_, _, other)| other.id == item.id);
    of.map_or(TrackKind::Overlay, |(kind, _, _)| *kind)
}

/// One item is copied right behind itself; several go in together behind the last one.
pub(crate) fn duplicate(project: &Project, selection: &HashSet<String>) -> Result<Edit> {
    let ids: Vec<_> = chosen(project, selection)
        .map(|(_, item)| item.id.clone())
        .collect();
    if let [id] = &ids[..] {
        let op = Op::Duplicate { item: id.clone() };
        let mut next = project.clone();
        let made = ops::apply(&mut next, &op)?.items;
        return Ok(Edit {
            ops: vec![op],
            selection: made.into_iter().collect(),
        });
    }
    let copied = Copied::of(project, &ids.into_iter().collect());
    let main = copied.0.iter().any(|(kind, _, _)| *kind == TrackKind::Main);
    let end = (copied.0.iter())
        .filter(|(kind, _, _)| !main || *kind == TrackKind::Main)
        .map(|(_, _, item)| item.end())
        .fold(0.0, f64::max);
    paste(project, &copied, end)
}

/// What of `from` can be put on `onto` as a patch: how it looks and sounds, not what it is, when
/// it plays or which part of the footage it shows.
fn look(
    from: &Item,
    from_kind: TrackKind,
    onto: &Item,
    kind: TrackKind,
) -> Option<Map<String, Value>> {
    const SOUND: &[&str] = &["volume", "fade_in", "fade_out", "clean", "voice"];
    const PICTURE: &[&str] = &[
        "opacity", "fit", "radius", "grade", "flip_x", "flip_y", "tune", "filter", "shape", "key",
        "anim", "motion", "effects",
    ];
    const LETTERS: &[&str] = &[
        "preset",
        "style",
        "position",
        "anim_in",
        "anim_out",
        "anim_loop",
        "anim_secs",
        "motion",
    ];
    const DRAWN: &[&str] = &["fill", "stroke", "radius", "motion", "effects", "blend"];
    let seen = |kind: TrackKind| kind.is_visual();
    let mut names: Vec<&str> = match (&from.body, &onto.body) {
        (ItemBody::Clip(_), ItemBody::Clip(_)) if seen(from_kind) && seen(kind) => {
            let layers = from_kind == TrackKind::Overlay && kind == TrackKind::Overlay;
            let own = layers.then_some(["frame", "blend"]);
            let own = own.iter().flatten();
            SOUND.iter().chain(PICTURE).chain(own).copied().collect()
        }
        (ItemBody::Clip(_), ItemBody::Clip(_)) => SOUND.to_vec(),
        (ItemBody::Text(_), ItemBody::Text(_)) => LETTERS.to_vec(),
        (ItemBody::Shape(_), ItemBody::Shape(_)) => DRAWN.to_vec(),
        (ItemBody::Adjust(_), ItemBody::Adjust(_)) => vec!["effects"],
        _ => return None,
    };
    // Keyframes past the end of a shorter item would be out of order.
    let keys = from.motion.iter().flat_map(|motion| &motion.keys);
    if keys.clone().count() > 1 && keys.map(|key| key.t.abs()).any(|t| t >= onto.duration) {
        names.retain(|name| *name != "motion");
    }
    let mut value = serde_json::to_value(from).ok()?;
    let values = value.as_object_mut()?;
    let mut patch: Map<String, Value> = names
        .into_iter()
        .map(|name| (name.to_owned(), values.remove(name).unwrap_or(Value::Null)))
        .collect();
    for fade in ["fade_in", "fade_out"] {
        if let Some(value) = patch.get_mut(fade)
            && let Some(long) = value.as_f64()
        {
            *value = json!(long.min(onto.duration / 2.0));
        }
    }
    Some(patch)
}

/// Gives every selected item the look of what was copied.
pub(crate) fn paste_look(
    project: &Project,
    copied: &Copied,
    selection: &HashSet<String>,
) -> Vec<Op> {
    chosen(project, selection)
        .filter_map(|(track, item)| {
            let look = copied.look_for(track.kind, item)?;
            Some(patch(&item.id, Value::Object(look)))
        })
        .collect()
}

// Groups and quick changes -------------------------------------------------------------------

fn patch(item: &str, patch: Value) -> Op {
    Op::Patch {
        item: item.into(),
        patch,
    }
}

fn new_group(project: &Project, more: usize) -> String {
    let known = all(project).filter_map(|(_, item)| {
        let number = item.group.as_ref()?.strip_prefix("group-")?;
        number.parse::<usize>().ok()
    });
    format!("group-{}", known.max().unwrap_or(0) + 1 + more)
}

/// Whether grouping what is selected would change anything.
pub(crate) fn can_group(project: &Project, selection: &HashSet<String>) -> bool {
    let mut groups = chosen(project, selection).map(|(_, item)| &item.group);
    let (Some(first), Some(second)) = (groups.next(), groups.next()) else {
        return false;
    };
    first.is_none() || second != first || groups.any(|group| group != first)
}

pub(crate) fn group_ops(project: &Project, selection: &HashSet<String>) -> Vec<Op> {
    if !can_group(project, selection) {
        return Vec::new();
    }
    let name = new_group(project, 0);
    chosen(project, selection)
        .map(|(_, item)| patch(&item.id, json!({ "group": name })))
        .collect()
}

pub(crate) fn ungroup_ops(project: &Project, selection: &HashSet<String>) -> Vec<Op> {
    chosen(project, selection)
        .filter(|(_, item)| item.group.is_some())
        .map(|(_, item)| patch(&item.id, json!({"group": null})))
        .collect()
}

/// The selected clips that show a picture.
pub(crate) fn pictures<'a>(
    project: &'a Project,
    selection: &'a HashSet<String>,
) -> impl Iterator<Item = (&'a Item, &'a Clip)> {
    chosen(project, selection).filter_map(|(track, item)| {
        let clip = item.clip().filter(|_| track.kind.is_visual())?;
        let asset = project.asset(&clip.asset)?;
        (asset.kind != AssetKind::Audio).then_some((item, clip))
    })
}

/// Mirrors the selected clips, or shows them as filmed when the first one is mirrored.
pub(crate) fn mirror_ops(project: &Project, selection: &HashSet<String>) -> Vec<Op> {
    let on = !pictures(project, selection)
        .next()
        .is_some_and(|(_, clip)| clip.flip_x);
    pictures(project, selection)
        .filter(|(_, clip)| clip.flip_x != on)
        .map(|(item, _)| patch(&item.id, json!({ "flip_x": on })))
        .collect()
}

/// Turns the selected clips a quarter to the right, as they are on screen.
pub(crate) fn turn_ops(project: &Project, selection: &HashSet<String>) -> Vec<Op> {
    pictures(project, selection)
        .map(|(item, clip)| {
            // The picture is mirrored after it is turned, and in a mirror right is left.
            let by = if clip.flip_x == clip.flip_y { 1 } else { 3 };
            patch(&item.id, json!({ "turn": (clip.turn + by) % 4 }))
        })
        .collect()
}

/// The selected clips that have a speed.
pub(crate) fn playing<'a>(
    project: &'a Project,
    selection: &'a HashSet<String>,
) -> impl Iterator<Item = (&'a Track, &'a Item, &'a Clip)> {
    chosen(project, selection).filter_map(|(track, item)| {
        let clip = item.clip()?;
        let asset = project.asset(&clip.asset)?;
        (asset.kind != AssetKind::Image).then_some((track, item, clip))
    })
}

/// The title a change puts an effect on that is not on an overlay track yet, which is where text
/// with an effect is drawn.
fn dressed<'a>(project: &'a Project, change: &Op) -> Option<&'a Item> {
    let Op::Patch { item, patch } = change else {
        return None;
    };
    patch.get("effects")?.as_array()?.first()?;
    let (track, index) = project.find(item)?;
    let track = &project.tracks[track];
    (track.kind == TrackKind::Text).then(|| &track.items[index])
}

/// The same changes, but what has no room for them where it is moves to a track that has: a layer
/// that gets slower, and a title that gets an effect.
pub(crate) fn with_room(project: &Project, changes: Vec<Op>) -> Vec<Op> {
    if !(changes.iter())
        .any(|change| matches!(change, Op::SetSpeed { .. }) || dressed(project, change).is_some())
    {
        return changes;
    }
    let edit = worked(project, |p| {
        for change in &changes {
            if let Some(title) = dressed(p, change) {
                let (id, start, end) = (title.id.clone(), title.start, title.end());
                let track = ops::free_track(p, TrackKind::Overlay, "Text", start, end)?;
                let to = Op::Move {
                    item: id,
                    start: None,
                    track: Some(track),
                    index: None,
                };
                ops::apply(p, &to)?;
            }
            if let Op::SetSpeed { item: id, speed } = change
                && let Some((track, index)) = p.find(id).filter(|(track, _)| *track > 0)
                && let item = &p.tracks[track].items[index]
                && let Some(clip) = item.clip()
            {
                let start = item.start;
                let span = (start, start + clip.src_len(item.duration) / speed);
                let moving = HashSet::from([id.clone()]);
                if taken(&p.tracks[track], span, &moving) {
                    let kind = p.tracks[track].kind;
                    let track = make_room(p, kind, Some(track), span, &moving)?;
                    let to = Op::Move {
                        item: id.clone(),
                        start: Some(start),
                        track: Some(track),
                        index: None,
                    };
                    ops::apply(p, &to)?;
                }
            }
            ops::apply(p, change)?;
        }
        Ok(HashSet::new())
    });
    // What cannot be done says so where it is applied.
    edit.map_or(changes, |edit| edit.ops)
}

/// What a marker of one's own says. Nobody has to deal with it.
const MARKER: &str = "Marker";

/// The marker that stands at `at`, if a person or the beat finder put one there.
pub(crate) fn marker_at(project: &Project, at: f64) -> Option<usize> {
    let near = project.canvas.frame() / 2.0;
    project
        .markers
        .iter()
        .position(|marker| plain(marker) && (marker.at - at).abs() <= near)
}

/// A mark on the ruler that asks for nothing.
pub(super) fn plain(marker: &Marker) -> bool {
    marker.at >= 0.0 && marker.done && marker.region.is_none() && marker.items.is_empty()
}

/// Puts a marker at `at`, or takes away the one there.
pub(crate) fn marker_op(project: &Project, at: f64) -> Op {
    let mut markers = project.markers.clone();
    match marker_at(project, at) {
        Some(index) => drop(markers.remove(index)),
        None => markers.push(Marker {
            at,
            note: MARKER.into(),
            done: true,
            region: None,
            items: Vec::new(),
            words: Vec::new(),
        }),
    }
    Op::Set {
        path: "/markers".into(),
        value: json!(markers),
    }
}
