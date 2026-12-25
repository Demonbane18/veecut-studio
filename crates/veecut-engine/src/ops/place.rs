//! Where something added to an edit goes: when, and on which track.

use anyhow::Result;
use serde_json::json;

use super::{Op, apply};
use crate::project::{Project, Track, TrackKind};

/// The start and length of something `seconds` long added at `at`: it ends with the picture, and
/// at the very end it starts early enough to be seen.
pub fn time_for(project: &Project, at: f64, seconds: f64) -> (f64, f64) {
    let end = project.main().items.last().map_or(0.0, |item| item.end());
    if end <= 0.0 {
        return (at.max(0.0), seconds);
    }
    let least = seconds.min(1.0).min(end);
    let start = project.canvas.snap(at.clamp(0.0, end - least));
    (start, seconds.min(end - start))
}

/// A track of `kind` above everything of that kind with nothing on it between `from` and `to`.
/// Adds one called `name` when there is none.
pub fn free_track(
    project: &mut Project,
    kind: TrackKind,
    name: &str,
    from: f64,
    to: f64,
) -> Result<String> {
    let of_kind = || project.tracks.iter().filter(|track| track.kind == kind);
    let last = of_kind()
        .enumerate()
        .filter(|(_, track)| !track.items.is_empty())
        .last();
    let free = of_kind().skip(last.map_or(0, |(i, _)| i)).find(|track| {
        !track.hidden
            && !track.locked
            && track
                .items
                .iter()
                .all(|item| item.end() <= from + 0.001 || item.start >= to - 0.001)
    });
    if let Some(track) = free {
        return Ok(track.id.clone());
    }
    let name = Some(name.into());
    let done = apply(project, &Op::AddTrack { kind, name })?;
    Ok(done.items[0].clone())
}

/// The ops that add to `base` what `next` has more: files, tracks and items. Unlike setting whole
/// lists they leave alone what somebody else changed in between.
pub fn added(base: &Project, next: &Project) -> Vec<Op> {
    let mut ops = Vec::new();
    for asset in next.assets.iter().filter(|a| base.asset(&a.id).is_none()) {
        ops.push(Op::Set {
            path: "/assets/-".into(),
            value: json!(asset),
        });
    }
    for track in &next.tracks {
        if base.track(&track.id).is_none() {
            // `AddTrack` gives it an id of its own choice, and the items below ask for this one.
            let empty = Track {
                items: Vec::new(),
                ..track.clone()
            };
            ops.push(Op::Set {
                path: "/tracks/-".into(),
                value: json!(empty),
            });
        }
        for item in track.items.iter().filter(|i| base.item(&i.id).is_none()) {
            ops.push(Op::AddItem {
                track: track.id.clone(),
                item: item.clone(),
            });
        }
    }
    ops
}
