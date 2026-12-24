//! Cutting and changing the speed of stretches of the timeline without leaving marks a viewer
//! notices: captions stay on their words, a title is not split in two, the music plays on.

use std::collections::HashSet;

use anyhow::{Result, bail};
use serde_json::json;

use super::{Edit, nothing};
use crate::captions;
use crate::ops::{self, Op};
use crate::project::{
    AssetKind, AssetRole, Caption, Item, ItemBody, Project, TextPreset, Track, TrackKind, Word,
};

const EPS: f64 = 1e-6;
/// An opening title or an end card within this of the start or the end belongs there.
const ANCHOR: f64 = 0.75;
/// Shorter leftovers of a cutaway only flash by.
const MIN_OVERLAY: f64 = 0.4;
/// The least time a text needs to be read, when it had that before.
const MIN_TEXT: f64 = 2.0;
/// A caption page shorter than this joins its neighbour.
const MIN_PAGE: f64 = 0.45;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Change {
    Cut,
    /// Plays this much faster; below 1 is slow motion.
    Speed {
        by: f64,
        mute: bool,
    },
}

/// One changed stretch, in timeline seconds before the change.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Span {
    pub from: f64,
    pub to: f64,
    pub change: Change,
}

impl Span {
    pub fn cut(from: f64, to: f64) -> Self {
        Span {
            from,
            to,
            change: Change::Cut,
        }
    }

    fn len(&self) -> f64 {
        match self.change {
            Change::Cut => 0.0,
            Change::Speed { by, .. } => (self.to - self.from) / by,
        }
    }
}

/// Sorts cuts and joins those that touch.
pub(super) fn merged(mut cuts: Vec<(f64, f64)>) -> Vec<Span> {
    cuts.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out: Vec<Span> = Vec::new();
    for (from, to) in cuts {
        match out.last_mut() {
            Some(last) if from <= last.to + EPS => last.to = last.to.max(to),
            _ if to - from > EPS => out.push(Span::cut(from, to)),
            _ => {}
        }
    }
    out
}

/// Where timeline time `t` lands once `spans` (in order, not overlapping) are applied.
pub(super) fn moved(spans: &[Span], t: f64) -> f64 {
    let mut shift = 0.0;
    for span in spans {
        if t <= span.from {
            break;
        }
        if t < span.to {
            return span.from + shift + (t - span.from) / (span.to - span.from) * span.len();
        }
        shift += span.len() - (span.to - span.from);
    }
    t + shift
}

fn cut_away(spans: &[Span], t: f64) -> bool {
    spans
        .iter()
        .any(|s| s.change == Change::Cut && t >= s.from && t < s.to)
}

/// Applies `spans` to the whole edit. The picture and the voice are cut or retimed together;
/// everything laid over them keeps its place against what is said and shown.
pub(super) fn reshape(p: &mut Project, spans: &[Span]) -> Result<()> {
    let old_end = super::length(p);
    let new_end = moved(spans, old_end);
    if new_end < 0.5 {
        bail!("That would cut the whole video.");
    }
    let shown: HashSet<String> = p
        .main()
        .items
        .iter()
        .filter_map(|item| Some(item.clip()?.asset.clone()))
        .collect();
    let synced: Vec<HashSet<String>> = p
        .tracks
        .iter()
        .map(|track| {
            track
                .items
                .iter()
                .filter(|item| follows_picture(p, track, item, &shown))
                .map(|item| item.id.clone())
                .collect()
        })
        .collect();
    let mut loose: Vec<Vec<Item>> = Vec::new();
    let mut ops = Vec::new();
    for (ti, track) in p.tracks.iter().enumerate() {
        let (stay, go): (Vec<Item>, Vec<Item>) = track
            .items
            .iter()
            .cloned()
            .partition(|item| ti == 0 || synced[ti].contains(&item.id));
        if !go.is_empty() {
            ops.push(set_items(ti, &stay)?);
        }
        loose.push(go);
    }
    ops::apply_all(p, &ops)?;

    // From the last to the first, so the times of the others stay what they were.
    for span in spans.iter().rev() {
        match span.change {
            Change::Cut => {
                ops::apply(
                    p,
                    &Op::CutRange {
                        from: span.from,
                        to: span.to.min(old_end),
                    },
                )?;
            }
            Change::Speed { by, mute } => retime(p, span, by, mute)?,
        }
    }

    free_ids(p, &loose)?;
    let mut ops = Vec::new();
    for (ti, go) in loose.iter().enumerate().filter(|(_, go)| !go.is_empty()) {
        let track = &p.tracks[ti];
        let mut items = track.items.clone();
        if track.kind == TrackKind::Captions {
            items.extend(move_pages(go, spans, p.captions.max_words));
        } else {
            let (beds, others): (Vec<&Item>, Vec<&Item>) = go.iter().partition(|item| {
                track.kind == TrackKind::Audio && role(p, item) == Some(AssetRole::Music)
            });
            items.extend(
                others
                    .into_iter()
                    .filter_map(|item| move_item(p, item, spans, old_end, new_end)),
            );
            items.extend(move_beds(p, &beds, spans, old_end, new_end));
        }
        items.sort_by(|a, b| a.start.total_cmp(&b.start));
        hold_texts(&mut items, go, new_end);
        ops.push(set_items(ti, &items)?);
    }
    ops::apply_all(p, &ops)?;
    Ok(())
}

/// Splitting names new pieces without seeing the items set aside, so a piece may carry the name of
/// one of them. The piece gets another.
fn free_ids(p: &mut Project, aside: &[Vec<Item>]) -> Result<()> {
    let mut used: HashSet<String> = aside.iter().flatten().map(|item| item.id.clone()).collect();
    let mut ops = Vec::new();
    for (ti, track) in p.tracks.iter().enumerate() {
        if !track.items.iter().any(|item| used.contains(&item.id)) {
            continue;
        }
        let mut items = track.items.clone();
        for item in &mut items {
            if !used.contains(&item.id) {
                continue;
            }
            let stem = item
                .id
                .rsplit_once('-')
                .map_or("clip", |id| id.0)
                .to_string();
            let mut number = 1;
            while p.item(&item.id).is_some() || used.contains(&item.id) {
                number += 1;
                item.id = format!("{stem}-cut-{number}");
            }
            used.insert(item.id.clone());
        }
        ops.push(set_items(ti, &items)?);
    }
    ops::apply_all(p, &ops)?;
    Ok(())
}

fn set_items(track: usize, items: &[Item]) -> Result<Op> {
    Ok(Op::Set {
        path: format!("/tracks/{track}/items"),
        value: serde_json::to_value(items)?,
    })
}

fn role(p: &Project, item: &Item) -> Option<AssetRole> {
    Some(p.asset(&item.clip()?.asset)?.role)
}

/// A voice on its own track, or a layer cut out of the picture below it, has to be cut with it.
fn follows_picture(p: &Project, track: &Track, item: &Item, shown: &HashSet<String>) -> bool {
    let Some(clip) = item.clip() else {
        return false;
    };
    match track.kind {
        TrackKind::Main => true,
        TrackKind::Audio => !matches!(role(p, item), Some(AssetRole::Music | AssetRole::Sfx)),
        _ => {
            clip.mask.is_some()
                || shown.contains(&clip.asset)
                    && p.asset(&clip.asset)
                        .is_some_and(|asset| asset.kind == AssetKind::Video)
        }
    }
}

/// Splits what crosses `span` at its edges and changes the speed of the pieces inside.
fn retime(p: &mut Project, span: &Span, by: f64, mute: bool) -> Result<()> {
    for at in [span.to, span.from] {
        let crosses = p
            .tracks
            .iter()
            .flat_map(|track| &track.items)
            .any(|item| item.start < at - EPS && item.end() > at + EPS);
        if crosses {
            ops::apply(p, &Op::Split { at, track: None })?;
        }
    }
    let shift = span.len() - (span.to - span.from);
    let mut ops = Vec::new();
    for (ti, track) in p.tracks.iter().enumerate() {
        for item in &track.items {
            if item.start >= span.to - EPS {
                if ti > 0 {
                    ops.push(Op::Patch {
                        item: item.id.clone(),
                        patch: json!({ "start": item.start + shift }),
                    });
                }
                continue;
            }
            let Some(clip) = item.clip() else { continue };
            if item.start < span.from - EPS {
                continue;
            }
            let zooms: Vec<_> = clip
                .zooms
                .iter()
                .map(|zoom| crate::project::Zoom {
                    at: zoom.at / by,
                    duration: zoom.duration / by,
                    ease: zoom.ease / by,
                    ..zoom.clone()
                })
                .collect();
            let mut patch = json!({
                "speed": clip.speed * by,
                "duration": item.duration / by,
                "muted": clip.muted || mute && ti == 0,
            });
            if !zooms.is_empty() {
                patch["zooms"] = json!(zooms);
            }
            if ti > 0 {
                patch["start"] = json!(span.from + (item.start - span.from) / by);
            }
            ops.push(Op::Patch {
                item: item.id.clone(),
                patch,
            });
        }
    }
    ops::apply_all(p, &ops)?;
    Ok(())
}

/// A title, picture, box or sound that lies over the video. `None` when what it was about is gone.
fn move_item(p: &Project, item: &Item, spans: &[Span], old_end: f64, new_end: f64) -> Option<Item> {
    let mut out = item.clone();
    let (start, end) = (moved(spans, item.start), moved(spans, item.end()));
    let text = match &item.body {
        ItemBody::Text(text) => Some(text.preset),
        _ => None,
    };
    let opening = matches!(text, Some(TextPreset::Hook | TextPreset::Title)) && item.start < ANCHOR;
    let closing = text == Some(TextPreset::Cta) && item.end() > old_end - ANCHOR;
    let sound = item
        .clip()
        .and_then(|clip| p.asset(&clip.asset))
        .is_some_and(|asset| asset.role == AssetRole::Sfx);
    // Who is talking stays true when the line under the name goes.
    let name = text == Some(TextPreset::LowerThird);
    let gone = end - start <= EPS && !name;
    if opening || name {
        out.start = start;
        out.duration = item.duration;
    } else if closing {
        out.duration = item.duration;
        out.start = (new_end - item.duration).max(0.0);
    } else if gone {
        return None;
    } else if sound {
        out.start = start;
        out.duration = item.duration;
    } else {
        out.start = start;
        out.duration = end - start;
    }
    if let Some(clip) = out.clip()
        && let Some(asset) = p.asset(&clip.asset)
        && asset.kind != AssetKind::Image
    {
        out.duration = out
            .duration
            .min((asset.duration - clip.src_in) / clip.speed);
        if !sound && out.duration < MIN_OVERLAY && out.duration < item.duration {
            return None;
        }
    }
    out.duration = out.duration.min(new_end - out.start);
    if out.duration <= 0.02 {
        return None;
    }
    let ratio = out.duration / item.duration;
    if let Some(motion) = &mut out.motion {
        for key in &mut motion.keys {
            key.t *= ratio;
        }
    }
    Some(out)
}

/// Text over a stretch that is mostly gone stays long enough to read, up to the next item, and
/// text that came one after the other does not end up on top of each other.
fn hold_texts(items: &mut [Item], old: &[Item], end: f64) {
    let before = |id: &str| old.iter().find(|o| o.id == id);
    for i in 0..items.len() {
        let next = items.get(i + 1).map(|next| (next.start, before(&next.id)));
        let item = &mut items[i];
        let (ItemBody::Text(_), Some(was)) = (&item.body, before(&item.id)) else {
            continue;
        };
        let room = next.map_or(end, |next| next.0.min(end)) - item.start;
        let apart = matches!(next, Some((_, Some(next))) if was.end() <= next.start + EPS);
        if apart {
            item.duration = item.duration.min(room.max(0.1));
        }
        item.duration = item.duration.max(was.duration.min(MIN_TEXT).min(room));
    }
}

/// Caption pages with every word still on its sound. Words that were cut go; a page left with
/// next to nothing joins its neighbour.
fn move_pages(pages: &[Item], spans: &[Span], max_words: u8) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::new();
    for page in pages {
        let ItemBody::Caption(caption) = &page.body else {
            continue;
        };
        let start = moved(spans, page.start).max(out.last().map_or(0.0, Item::end));
        let words: Vec<Word> = caption
            .words
            .iter()
            .filter(|w| !cut_away(spans, page.start + (w.start + w.end) / 2.0))
            .map(|w| Word {
                start: (moved(spans, page.start + w.start) - start).max(0.0),
                end: moved(spans, page.start + w.end) - start,
                ..w.clone()
            })
            .collect();
        let Some(last) = words.last() else { continue };
        let mut item = page.clone();
        item.start = start;
        item.duration = (moved(spans, page.end()) - start).max(last.end).max(0.05);
        item.body = ItemBody::Caption(Caption { words });
        out.push(item);
    }
    let room = usize::from(max_words).max(2) + 2;
    let count = |item: &Item| match &item.body {
        ItemBody::Caption(caption) => caption.words.len(),
        _ => 0,
    };
    let mut i = 0;
    while i < out.len() {
        let next = i + 1;
        let short = |item: &Item| item.duration < MIN_PAGE;
        if next < out.len()
            && (short(&out[i]) || short(&out[next]))
            && out[next].start - out[i].end() < 0.1
            && count(&out[i]) + count(&out[next]) <= room
        {
            let later = out.remove(next);
            let by = later.start - out[i].start;
            out[i].duration = later.end() - out[i].start;
            if let (ItemBody::Caption(a), ItemBody::Caption(b)) = (&mut out[i].body, later.body) {
                a.words.extend(b.words.into_iter().map(|w| Word {
                    start: w.start + by,
                    end: w.end + by,
                    ..w
                }));
            }
            continue;
        }
        i += 1;
    }
    out
}

/// Music plays on through a cut instead of jumping. A bed that reached the end still does.
fn move_beds(p: &Project, beds: &[&Item], spans: &[Span], old_end: f64, new_end: f64) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::new();
    let mut taken = HashSet::new();
    let mut rest = beds;
    while let Some(first) = rest.first() {
        let Some(asset) = first.clip().and_then(|clip| p.asset(&clip.asset)) else {
            break;
        };
        let same = |a: &Item, b: &Item| {
            (b.start - a.end()).abs() < 0.05
                && a.clip().zip(b.clip()).is_some_and(|(a, b)| {
                    a.asset == b.asset && a.speed == b.speed && a.duck == b.duck
                })
        };
        let n = 1 + rest
            .windows(2)
            .take_while(|pair| same(pair[0], pair[1]))
            .count();
        let (bed, later) = rest.split_at(n);
        rest = later;
        let (start, old_stop) = (bed[0].start, bed[n - 1].end());
        let begin = moved(spans, start);
        let stop = if old_stop > old_end - ANCHOR {
            new_end
        } else {
            moved(spans, old_stop)
        };
        let even = bed.windows(2).all(|pair| {
            pair[0].clip().map(|clip| clip.volume) == pair[1].clip().map(|clip| clip.volume)
        });
        let head = bed[0].clip().expect("a bed is a clip");
        let mut t = begin;
        let mut laid: Vec<Item> = Vec::new();
        let mut k = 0;
        while stop - t > 0.05 {
            let source = bed[k.min(n - 1)];
            let mut item = source.clone();
            let clip = item.clip_mut().expect("a bed is a clip");
            if !even {
                // Pieces with their own volume dip where the picture asks for it, over music
                // that goes on underneath.
                if k >= n {
                    break;
                }
                let until = moved(spans, source.end()).min(stop);
                clip.src_in = (head.src_in + (t - begin) * head.speed) % asset.duration.max(0.1);
                item.duration = (until - t)
                    .min((asset.duration - item.clip().expect("a clip").src_in) / head.speed);
            } else {
                if k >= n {
                    clip.src_in = 0.0;
                }
                let left = (asset.duration - clip.src_in) / clip.speed;
                item.duration = if k + 1 >= n { left } else { source.duration }.min(stop - t);
            }
            k += 1;
            if item.duration <= 0.02 {
                if even {
                    break;
                }
                continue;
            }
            item.start = t;
            t = item.end();
            laid.push(item);
        }
        let last = laid.len().saturating_sub(1);
        for (i, item) in laid.iter_mut().enumerate() {
            let duration = item.duration;
            let clip = item.clip_mut().expect("a bed is a clip");
            clip.fade_in = if i == 0 { head.fade_in } else { 0.0 };
            clip.fade_out = if i == last {
                bed[n - 1].clip().map_or(0.0, |clip| clip.fade_out)
            } else {
                0.0
            }
            .min(duration / 2.0);
            if !taken.insert(item.id.clone()) {
                let mut number = 2;
                while p.item(&format!("{}-{number}", item.id)).is_some()
                    || taken.contains(&format!("{}-{number}", item.id))
                {
                    number += 1;
                }
                item.id = format!("{}-{number}", item.id);
                taken.insert(item.id.clone());
            }
        }
        out.extend(laid);
    }
    out
}

impl Edit<'_> {
    /// [`reshape`] on the working copy; refuses spans that change nothing.
    pub(super) fn reshape(&mut self, spans: &[Span]) -> Result<()> {
        if spans.is_empty() {
            return nothing("There is nothing to cut.");
        }
        reshape(&mut self.p, spans)
    }
}

/// The caption words on the timeline with absolute times, in order.
pub(super) fn caption_words(p: &Project) -> Vec<Word> {
    captions::current(p)
        .iter()
        .filter_map(|item| match &item.body {
            ItemBody::Caption(page) => Some((item.start, page)),
            _ => None,
        })
        .flat_map(|(start, page)| {
            page.words.iter().map(move |w| Word {
                start: start + w.start,
                end: start + w.end,
                ..w.clone()
            })
        })
        .collect()
}
