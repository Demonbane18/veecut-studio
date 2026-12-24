//! Keeps the rest of the timeline with the picture when a tool puts time in or changes how fast
//! it runs: captions stay on their words, titles on their moment, and the music plays on.

use anyhow::Result;
use serde::Serialize;

use std::path::Path;

use super::{EPS, Shot};
use crate::ops::{self, Op};
use crate::project::{AssetKind, AssetRole, Item, ItemBody, Project};
use crate::{recipes, voices};

/// Where moments went: straight lines between (before, after) pairs in order, and past either end
/// everything moves along with the last one. Two pairs with the same `before` are time put in.
/// Empty means nothing moved.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct TimeMap(pub(super) Vec<(f64, f64)>);

impl TimeMap {
    /// Where something that starts at `t` starts now.
    pub fn start(&self, t: f64) -> f64 {
        self.on(self.0.partition_point(|p| p.0 <= t + EPS), t)
    }

    /// Where something that ends at `t` ends now. Only time put in at `t` itself makes this
    /// another moment than [`TimeMap::start`].
    pub fn end(&self, t: f64) -> f64 {
        self.on(self.0.partition_point(|p| p.0 < t - EPS), t)
    }

    /// `t` on the line that leads to pair `i`.
    fn on(&self, i: usize, t: f64) -> f64 {
        let before = i.checked_sub(1).and_then(|i| self.0.get(i));
        match (before, self.0.get(i)) {
            (Some(a), Some(b)) if b.0 - a.0 > EPS => a.1 + (t - a.0) / (b.0 - a.0) * (b.1 - a.1),
            (Some(p), _) | (None, Some(p)) => p.1 + (t - p.0),
            (None, None) => t,
        }
    }

    pub(super) fn back(&self) -> TimeMap {
        TimeMap(self.0.iter().map(|&(a, b)| (b, a)).collect())
    }

    /// This change and then `next`.
    pub(super) fn then(&self, next: &TimeMap) -> TimeMap {
        let back = self.back();
        let mut all: Vec<(f64, f64)> = self.0.iter().map(|p| (p.0, next.start(p.1))).collect();
        all.extend(next.0.iter().map(|p| (back.start(p.0), p.1)));
        all.sort_by(|a, b| a.0.total_cmp(&b.0));
        all.dedup_by(|a, b| a.0 - b.0 < EPS);
        TimeMap(all)
    }
}

/// Moves everything that is not on the main track along `map`, which describes what happened
/// to the main track.
pub(super) fn carry(p: &mut Project, map: &TimeMap) {
    let (Some(&first), Some(&last)) = (map.0.first(), map.0.last()) else {
        return;
    };
    let shift = last.1 - last.0;
    let beds: Vec<Vec<Item>> = (1..p.tracks.len()).map(|t| ops::take_beds(p, t)).collect();
    let frame = p.canvas.frame();
    let assets = &p.assets;
    for item in p.tracks.iter_mut().skip(1).flat_map(|t| &mut t.items) {
        let (was, until) = (item.start, item.end());
        if until <= first.0 + EPS {
            continue;
        }
        if was >= last.0 - EPS {
            item.start += shift;
            continue;
        }
        let asset = item
            .clip()
            .and_then(|c| assets.iter().find(|a| a.id == c.asset));
        if asset.is_some_and(|a| a.role == AssetRole::Sfx) {
            // It plays in full, and one that leads over the next cut stays on that cut.
            let leads = was > first.0 - EPS && until > last.0 + EPS;
            item.start = if leads { was + shift } else { map.start(was) };
            continue;
        }
        let start = map.start(was);
        let mut length = (map.end(until) - start).max(frame);
        if let (Some(clip), Some(asset)) = (item.clip(), asset)
            && asset.kind != AssetKind::Image
            && asset.duration > 0.0
        {
            // Cutaways keep their speed, so the file has to last that long.
            let rest = (asset.duration - clip.src_in) / clip.speed;
            length = length.min(rest.max(item.duration));
        }
        let ratio = length / item.duration;
        let at = |t: f64| map.start(was + t) - start;
        for key in item.motion.iter_mut().flat_map(|m| &mut m.keys) {
            key.t = if key.t < 0.0 {
                (map.start(until + key.t) - map.end(until)).min(-EPS)
            } else {
                at(key.t)
            };
        }
        match &mut item.body {
            ItemBody::Caption(caption) => {
                for word in &mut caption.words {
                    word.start = at(word.start);
                    word.end = (map.end(was + word.end) - start).max(word.start);
                }
            }
            ItemBody::Clip(clip) => {
                for zoom in &mut clip.zooms {
                    let end = map.end(was + zoom.at + zoom.duration) - start;
                    zoom.at = at(zoom.at);
                    zoom.duration = (end - zoom.at).max(frame);
                }
                clip.fade_in = clip.fade_in.min(clip.fade_in * ratio);
                clip.fade_out = clip.fade_out.min(clip.fade_out * ratio);
            }
            ItemBody::Text(_) | ItemBody::Shape(_) | ItemBody::Adjust(_) => {}
        }
        item.start = start;
        item.duration = length;
    }
    let picture = p.main().items.last().map_or(0.0, Item::end);
    let ends = (map.back().end(picture), picture);
    for (track, beds) in (1..).zip(beds) {
        let beds = ops::play_on(p, &beds, |t| map.start(t), |t| map.end(t), ends);
        p.tracks[track].items.extend(beds);
    }
    // Notes without a place on the timeline sit before 0.
    for marker in p.markers.iter_mut().filter(|m| m.at >= first.0 - EPS) {
        marker.at = map.start(marker.at);
    }
}

/// The map from the old main track to the new one around a clip that ran from `from` to `to`,
/// where its own time is `inside` (pairs of old and new timeline seconds). `next` is where the
/// clip after it starts, before and after. While two clips crossfade the later one counts.
pub(super) fn main_map(inside: Vec<(f64, f64)>, next: Option<(f64, f64)>) -> TimeMap {
    let mut pairs = inside;
    if let Some(next) = next {
        pairs.retain(|p| p.0 < next.0 - EPS);
        for pair in &mut pairs {
            pair.1 = pair.1.min(next.1);
        }
        pairs.push(next);
    }
    TimeMap(pairs)
}

/// Which caption words, by their times on the timeline, are said in a main-track clip, and not by
/// another voice over it. `dir` is the folder of the project.
pub(super) fn own_words(p: &Project, dir: &Path, shot: &Shot) -> impl Fn(f64, f64) -> bool + use<> {
    let all = voices::all(p);
    let own = (all.iter()).find(|v| v.track == shot.track && v.start == shot.item.start);
    let mut said: Vec<(f64, f64)> = Vec::new();
    let heard = recipes::heard(dir, p).unwrap_or_default();
    if let Some(own) = own
        && let Some(words) = heard.iter().find(|words| words.asset == own.asset)
    {
        let own = std::slice::from_ref(own);
        words.visit_words(own, |_, _, start, end| said.push((start, end)));
    }
    let own = own.map_or((0.0, 0.0), |own| (own.start, own.end));
    let others: Vec<(f64, f64)> = (all.iter().filter(|v| v.track != shot.track))
        .map(|v| (v.start, v.end))
        .collect();
    let near = |a: f64, b: f64| (a - b).abs() < 0.05;
    move |start, end| {
        let middle = (start + end) / 2.0;
        let on = |(from, to): &(f64, f64)| middle >= *from && middle < *to;
        on(&own)
            && (!others.iter().any(on) || said.iter().any(|w| near(w.0, start) && near(w.1, end)))
    }
}

/// The part of `item` from timeline second `from` to `to`, exactly as splitting it there gives,
/// except that an eased zoom goes on where it was instead of starting over.
pub(super) fn piece(p: &Project, track: usize, item: &Item, from: f64, to: f64) -> Result<Item> {
    let mut alone = p.clone();
    for track in &mut alone.tracks {
        track.items.clear();
    }
    alone.tracks[track].items.push(item.clone());
    // On the main track the clip now starts at 0.
    alone.normalize();
    let moved = alone.tracks[track].items[0].start - item.start;
    let id = alone.tracks[track].id.clone();
    let mut split = |at: f64| -> Result<Option<String>> {
        if at <= item.start + EPS || at >= item.end() - EPS {
            return Ok(None);
        }
        let split = Op::Split {
            at: at + moved,
            track: Some(id.clone()),
        };
        Ok(Some(ops::apply(&mut alone, &split)?.items.remove(0)))
    };
    let right = split(from)?;
    split(to)?;
    let name = right.as_deref().unwrap_or(&item.id);
    let mut part = alone.item(name).expect("the split kept it").clone();
    part.start = from.max(item.start);
    part.id.clone_from(&item.id);
    let (off, length) = (part.start - item.start, part.duration);
    if let (Some(whole), Some(clip)) = (item.clip(), part.clip_mut()) {
        let still_on = |z: &&crate::project::Zoom| z.at < off + length && z.at + z.duration > off;
        let eased = whole.zooms.iter().filter(still_on).any(|z| z.ease > 0.0);
        if eased {
            clip.zooms = whole
                .zooms
                .iter()
                .filter(still_on)
                .cloned()
                .map(|mut z| {
                    z.at -= off;
                    z
                })
                .collect();
        }
    }
    Ok(part)
}
