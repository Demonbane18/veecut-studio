//! Cutting and changing the speed of stretches of the timeline without leaving marks a viewer
//! notices: captions stay on their words, a title is not split in two, the music plays on.

use std::collections::{HashMap, HashSet};

use anyhow::{Result, bail};

use super::{Edit, nothing};
use crate::derive::CUTAWAY;
use crate::ops::{self, Crossfades, Op};
use crate::project::{
    AssetKind, AssetRole, Caption, Item, ItemBody, Project, TextPreset, Track, TrackKind, Word,
};
use crate::{captions, voices};

const EPS: f64 = 1e-6;
/// An opening title or an end card within this of the start or the end belongs there.
const ANCHOR: f64 = 0.75;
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

/// `spans` without the slivers they would leave: less than two frames of a clip only flash by,
/// and no transition fits beside them. An edge that a rounded time puts next to a clip's edge is
/// that edge, and what is left of a clip next to a cut goes with it.
fn settled(p: &Project, spans: &[Span]) -> Vec<Span> {
    let frame = p.canvas.frame();
    let sliver = 2.0 * frame - EPS;
    let edges = ops::main_edges(p);
    // The clip edge nearest to `t` that is less than `inside` into the span or a sliver outside it.
    let edge = |t: f64, inside: f64, into: f64| {
        let near = edges.iter().copied().filter(|edge| {
            let deep = (edge - t) * into;
            deep > -sliver && deep < inside
        });
        near.min_by(|a, b| (a - t).abs().total_cmp(&(b - t).abs()))
            .unwrap_or(t)
    };
    let mut out: Vec<Span> = Vec::new();
    for span in spans {
        let last = out.last().map_or(0.0, |last| last.to);
        // What gets faster can become a sliver too.
        let inside = match span.change {
            Change::Cut => frame / 2.0,
            Change::Speed { by, .. } => (sliver * by).max(frame / 2.0),
        };
        let from = edge(span.from, inside, 1.0).max(last);
        let to = edge(span.to, inside, -1.0);
        if to - from <= EPS {
            continue;
        }
        let span = Span { from, to, ..*span };
        match out.last_mut() {
            Some(last) if span.from - last.to < sliver => {
                if last.change == span.change {
                    last.to = span.to;
                } else if last.change == Change::Cut {
                    last.to = span.from;
                    out.push(span);
                } else {
                    let from = last.to;
                    out.push(Span { from, ..span });
                }
            }
            _ => out.push(span),
        }
    }
    out
}

fn cut_away(spans: &[Span], t: f64) -> bool {
    spans
        .iter()
        .any(|s| s.change == Change::Cut && t >= s.from && t < s.to)
}

/// Applies `spans` to the whole edit. The picture and the voices are cut or retimed together;
/// everything laid over them keeps its place against what is said and shown. When what is cut is
/// `silent`, a crossfade at its edge stays: the clips can blend with it unheard.
pub(super) fn reshape(p: &mut Project, spans: &[Span], silent: bool) -> Result<()> {
    let spans = &settled(p, spans)[..];
    if spans.is_empty() {
        return nothing("That part is too short to change.");
    }
    let old_end = super::length(p);
    let new_end = moved(spans, old_end);
    if new_end < 0.5 {
        bail!("That would cut the whole video.");
    }
    let mut fades = Crossfades::lift(p);
    for span in spans.iter().filter(|s| silent && s.change == Change::Cut) {
        fades.silent(span.from, span.to);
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
    // Whose picture each name stands in.
    let named: HashMap<String, String> = (p.tracks.iter().flat_map(|track| &track.items))
        .filter(|item| is_name(item))
        .filter_map(|item| {
            let (_, under) = p.main_at(item.start + item.duration.min(1.0) / 2.0)?;
            Some((item.id.clone(), under.clip()?.asset.clone()))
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
            // Everything that plays there was set aside.
            Change::Cut
                if p.duration() <= span.from && p.markers.iter().all(|m| m.at < span.from) => {}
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
            let (beds, others): (Vec<Item>, Vec<Item>) = go
                .iter()
                .cloned()
                .partition(|item| ops::is_bed(p, track, item));
            items.extend(others.iter().filter_map(|item| {
                let moved = move_item(p, item, spans, old_end, new_end)?;
                match named.get(&item.id) {
                    Some(whose) => beside(p, moved, whose),
                    None => Some(moved),
                }
            }));
            let place = |t: f64| moved(spans, t);
            items.extend(ops::play_on(p, &beds, place, place, (old_end, new_end)));
        }
        items.sort_by(|a, b| a.start.total_cmp(&b.start));
        hold_texts(&mut items, go, new_end);
        ops.push(set_items(ti, &items)?);
    }
    ops::apply_all(p, &ops)?;
    fades.put_back(p);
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

pub(super) fn set_items(track: usize, items: &[Item]) -> Result<Op> {
    Ok(Op::Set {
        path: format!("/tracks/{track}/items"),
        value: serde_json::to_value(items)?,
    })
}

fn role(p: &Project, item: &Item) -> Option<AssetRole> {
    Some(p.asset(&item.clip()?.asset)?.role)
}

/// A voice on another track, or a layer cut out of the picture below it, has to be cut with it.
fn follows_picture(p: &Project, track: &Track, item: &Item, shown: &HashSet<String>) -> bool {
    let Some(clip) = item.clip() else {
        return false;
    };
    match track.kind {
        TrackKind::Main => true,
        TrackKind::Audio => !matches!(role(p, item), Some(AssetRole::Music | AssetRole::Sfx)),
        _ => {
            clip.mask.is_some()
                || voices::heard_on(p, track, clip)
                || shown.contains(&clip.asset)
                    && p.asset(&clip.asset)
                        .is_some_and(|asset| asset.kind == AssetKind::Video)
        }
    }
}

/// Splits what crosses `span` at its edges and changes the speed of the pieces inside. Notes stay
/// on their moment.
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
        let mut items = track.items.clone();
        for item in &mut items {
            let from = item.start;
            if from >= span.to - EPS {
                item.start += shift;
            } else if from >= span.from - EPS
                && let Some(clip) = item.clip_mut()
            {
                clip.muted |= mute;
                let speed = clip.speed * by;
                ops::retime(item, speed);
                item.start = span.from + (from - span.from) / by;
            }
        }
        if items != track.items {
            ops.push(set_items(ti, &items)?);
        }
    }
    ops::apply_all(p, &ops)?;
    for marker in p.markers.iter_mut().filter(|m| m.at >= span.from) {
        marker.at = moved(std::slice::from_ref(span), marker.at);
    }
    Ok(())
}

fn is_name(item: &Item) -> bool {
    matches!(&item.body, ItemBody::Text(text) if text.preset == TextPreset::LowerThird)
}

/// A name goes where the recording of its person shows for long enough to read it, from its place
/// on or else before. `None` when they are not in the video any more.
fn beside(p: &Project, mut name: Item, whose: &str) -> Option<Item> {
    let needs = name.duration.min(MIN_TEXT);
    let mut shown: Vec<(f64, f64)> = Vec::new();
    for item in &p.main().items {
        if item.clip().is_none_or(|clip| clip.asset != whose) {
            continue;
        }
        match shown.last_mut() {
            Some(last) if item.start - last.1 < EPS => last.1 = item.end(),
            _ => shown.push((item.start, item.end())),
        }
    }
    let fits = |from: f64, to: f64| to - from >= needs - EPS;
    let on = shown.iter().find(|on| fits(on.0.max(name.start), on.1));
    let (from, to) = *on.or(shown.iter().rfind(|on| fits(on.0, on.1)))?;
    if !fits(from.max(name.start), to) || name.start < from {
        name.start = from;
    }
    name.duration = name.duration.min(to - name.start);
    Some(name)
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
    let name = is_name(item);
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
    }
    if out.clip().is_some() && !sound && out.duration < CUTAWAY && out.duration < item.duration {
        return None;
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
fn hold_texts(items: &mut Vec<Item>, old: &[Item], end: f64) {
    let before = |id: &str| old.iter().find(|o| o.id == id);
    let text = |item: &Item| matches!(item.body, ItemBody::Text(_));
    // What stayed at the end comes after everything it came after. Names go with their person.
    for i in 0..items.len() {
        let Some(was) = before(&items[i].id).filter(|was| text(was) && !is_name(was)) else {
            continue;
        };
        let earlier = items.iter().filter(|item| {
            text(item)
                && !is_name(item)
                && before(&item.id).is_some_and(|other| other.end() <= was.start + EPS)
        });
        let free = earlier.map(Item::end).fold(0.0, f64::max);
        let item = &mut items[i];
        if free > item.start + EPS {
            let start = free.min(item.end() - item.duration.min(MIN_TEXT));
            (item.start, item.duration) = (start, item.end() - start);
        }
    }
    items.sort_by(|a, b| a.start.total_cmp(&b.start));
    for i in 0..items.len() {
        let next = items.get(i + 1).map(|next| (next.start, before(&next.id)));
        let item = &mut items[i];
        let (ItemBody::Text(_), Some(was)) = (&item.body, before(&item.id)) else {
            continue;
        };
        let room = next.map_or(end, |next| next.0.min(end)) - item.start;
        let apart = matches!(next, Some((_, Some(next)))
            if was.end() <= next.start + EPS || next.end() <= was.start + EPS);
        if apart {
            item.duration = item.duration.min(room.max(0.1));
        }
        item.duration = item.duration.max(was.duration.min(MIN_TEXT).min(room));
    }
    // Nobody can read what is gone at once.
    items.retain(|item| {
        !text(item) || item.duration >= before(&item.id).map_or(0.0, |was| was.duration.min(0.3))
    });
}

/// Caption pages with every word still on its sound. Words that were cut go; a page left with
/// next to nothing joins its neighbour.
fn move_pages(pages: &[Item], spans: &[Span], max_words: u8) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::new();
    for page in pages {
        let ItemBody::Caption(caption) = &page.body else {
            continue;
        };
        let start = moved(spans, page.start);
        // A page that lasts longer than its words makes room for the next one.
        if let Some(last) = out.last_mut() {
            last.duration = last.duration.min((start - last.start).max(0.05));
        }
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

impl Edit<'_> {
    /// [`reshape`] on the working copy; refuses spans that change nothing.
    pub(super) fn reshape(&mut self, spans: &[Span], silent: bool) -> Result<()> {
        if spans.is_empty() {
            return nothing("There is nothing to cut.");
        }
        reshape(&mut self.p, spans, silent)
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
