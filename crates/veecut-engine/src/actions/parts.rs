//! Cutting a part out, and the parts that people name instead of timing: the start, the middle, the
//! second half, the last clip. Their edges go to a cut or a pause close by, never through a word.

use anyhow::{Result, bail};

use super::said::Said;
use super::timemap::{Span, merged, moved};
use super::understand::{Ask, Reader, Slot};
use super::{Edit, Report, clock, seconds};
use crate::ops::{self, Op};
use crate::project::Project;
use crate::recipes::count;
use crate::transcript::TranscriptWord;

/// How far a cut draws the edge of a part nobody gave a time for, as "the middle".
pub(super) const NEAR: f64 = 1.0;

/// The actions whose place can be the start, the middle or the end of the video. The middle of the
/// picture is something else.
const PARTS: [&str; 7] = [
    "slow_motion",
    "speed_up",
    "mute",
    "voice_effect",
    "blur_background",
    "remove_background",
    "reverse",
];

/// Cuts `from` to `to` out, or the selected clips and what else is selected over them. A whole
/// second can be in the middle of a word, so such an edge goes between the words beside it. Whoever
/// says 0:05.3 means that.
pub(super) fn cut(edit: &mut Edit) -> Result<Report> {
    let (from, to) = (edit.values.seconds("from"), edit.values.seconds("to"));
    if from.is_none() && to.is_none() {
        return cut_selected(edit);
    }
    let end = edit.length();
    let said = Said::saved(edit.scene.dir(), &edit.p);
    let words = said.as_ref().map_or(&[][..], |said| &said.words.words);
    let edge = |t: f64| match (t - t.round()).abs() < 0.01 {
        true => off_words(&edit.p, words, 0.15, t),
        false => t.clamp(0.0, end),
    };
    let (a, b) = (edge(from.unwrap_or(0.0)), edge(to.unwrap_or(end)));
    if b - a < 0.05 {
        bail!(
            "Choose a part inside the video, which is {} long.",
            clock(end)
        );
    }
    edit.reshape(&[Span::cut(a, b)], false)?;
    edit.look_at = Some(a - 1.0);
    let title = if clock(a) == clock(b) {
        format!("Cut {} at {}", seconds(b - a), clock(a))
    } else {
        format!("Cut {} to {}", clock(a), clock(b))
    };
    Ok((title, None))
}

fn cut_selected(edit: &mut Edit) -> Result<Report> {
    let chosen = |id: &String| edit.scene.selection.contains(id);
    let main = &edit.p.main().items;
    let clips: Vec<(f64, f64)> = (0..main.len())
        .filter(|&i| chosen(&main[i].id))
        .filter_map(|i| clip_at(&edit.p, i))
        .collect();
    let over = edit.p.tracks.iter().skip(1).flat_map(|track| &track.items);
    let over: Vec<Op> = over
        .filter(|item| chosen(&item.id))
        .map(|item| Op::Delete {
            item: item.id.clone(),
        })
        .collect();
    if clips.is_empty() && over.is_empty() {
        bail!("Say which part, for example “cut 0:05 to 0:10”, or select a clip first.");
    }
    let what = match (clips.len(), over.len()) {
        (0, 1) => "Removed it".into(),
        (0, n) => format!("Removed {}", count(n, "item")),
        (1, 0) => "Cut the clip".into(),
        (n, 0) => format!("Cut {}", count(n, "clip")),
        (n, m) => format!("Cut {}", count(n + m, "item")),
    };
    ops::apply_all(&mut edit.p, &over)?;
    if !clips.is_empty() {
        let spans = merged(clips);
        edit.reshape(&spans, false)?;
        edit.look_at = Some(moved(&spans, spans[0].from) - 1.0);
    }
    Ok((what, None))
}

/// When clip `i` of the main track is on, up to where the next one begins: they overlap while one
/// fades into the other.
fn clip_at(p: &Project, i: usize) -> Option<(f64, f64)> {
    let clips = &p.main().items;
    let clip = clips.get(i)?;
    let next = clips.get(i + 1).map_or(f64::MAX, |next| next.start);
    Some((clip.start, clip.end().min(next)))
}

/// The place closest to `t` where nobody is in the middle of a word: in a pause or between two
/// words, or on a cut of the main track, when one is less than `near` farther away.
fn off_words(p: &Project, words: &[TranscriptWord], near: f64, t: f64) -> f64 {
    /// What a cut keeps clear of a word where the pause is long enough.
    const BREATH: f64 = 0.08;
    let end = super::length(p);
    if t <= 0.0 || t >= end {
        return t.clamp(0.0, end);
    }
    let cuts = p.main().items.iter().skip(1).map(|item| item.start);
    let mut places: Vec<(f64, f64)> = cuts.map(|cut| (cut, near)).collect();
    // Where the words so far end.
    let mut last = 0.0f64;
    for word in words {
        if word.start >= last {
            let breath = ((word.start - last) / 2.0).min(BREATH);
            let from = if last > 0.0 { last + breath } else { 0.0 };
            places.push((t.clamp(from, (word.start - breath).max(from)), 0.0));
        }
        last = last.max(word.end);
    }
    places.push((t.max(last + BREATH).min(end), 0.0));
    let far = |(place, nearer): &(f64, f64)| ((place - t).abs() - nearer).max(0.0);
    let best = places.into_iter().min_by(|a, b| far(a).total_cmp(&far(b)));
    best.map_or(t, |(place, _)| place)
}

impl Reader<'_> {
    /// [`off_words`] in this edit.
    pub(super) fn edge(&self, t: f64, near: f64) -> f64 {
        let words = self.said().map_or(&[][..], |said| &said.words.words);
        off_words(self.scene.project, words, near, t)
    }

    /// From when to when `slot` lasts, when it says that.
    pub(super) fn stretch(&self, slot: &Slot) -> Option<(f64, f64)> {
        let end = super::length(self.scene.project);
        match slot {
            Slot::Range(from, to) => Some((*from, *to)),
            Slot::Past(t) if *t < end => Some((*t, end)),
            Slot::Until(t) => Some((0.0, t.min(end))),
            Slot::Nth(nth) => {
                let p = self.scene.project;
                let last = p.main().items.len().checked_sub(1)?;
                clip_at(p, nth.checked_sub(1).unwrap_or(last))
            }
            Slot::Line(nth) => {
                let sentences = self.said()?.words.sentences();
                let last = sentences.len().checked_sub(1)?;
                let line = sentences.get(nth.checked_sub(1).unwrap_or(last))?;
                Some((
                    self.edge(line.start - 0.04, 0.15),
                    self.edge(line.end + 0.04, 0.15),
                ))
            }
            _ => None,
        }
    }

    /// Puts the times of a stretch that is named in `ask` in the place of its name, for `action`.
    /// False when it is named twice or is not there.
    pub(super) fn name_stretch(&self, action: &str, ask: &mut Ask) -> bool {
        // "At 0:20 for 2 seconds", "2 seconds at 0:20". A camera also changes every 2 seconds.
        let at = |s: &Slot| matches!(s, Slot::At(_) | Slot::Here);
        let long = |s: &Slot| matches!(s, Slot::For(_) | Slot::Length(_, false));
        let one = |fits: &dyn Fn(&Slot) -> bool| ask.slots.iter().filter(|s| fits(s)).count() == 1;
        if action != "switch_camera" && one(&at) && one(&long) {
            let from = match ask.pull(at) {
                Some(Slot::At(t)) => t,
                _ => self.scene.at,
            };
            if let Some(Slot::For(d) | Slot::Length(d, _)) = ask.pull(long) {
                ask.slots.push(Slot::Range(from, from + d));
            }
        }
        let named = |s: &Slot| {
            matches!(
                s,
                Slot::Past(_) | Slot::Until(_) | Slot::Nth(_) | Slot::Line(_)
            )
        };
        if let Some(slot) = ask.pull(named) {
            let Some((from, to)) = self.stretch(&slot) else {
                return false;
            };
            ask.slots.push(Slot::Range(from, to));
        }
        if !PARTS.contains(&action) {
            return true;
        }
        let mut names = |list: &[&str]| {
            let taken = list.iter().filter(|name| ask.take(name)).count();
            taken > 0
        };
        let start = names(&["ATSTART", "START", "STARTWITH", "ONLYFIRST"]);
        let last = names(&["ATEND", "END", "ONLYLAST"]);
        let middle = names(&["MIDDLE"]);
        let middle = ask.pull(|s| *s == Slot::Area("center")).is_some() || middle;
        if !(start || middle || last) {
            return true;
        }
        let part = self.named_part(start, middle, last);
        ask.slots
            .extend(part.map(|(from, to)| Slot::Range(from, to)));
        part.is_some()
    }

    /// When the first fifth, the middle third or the last fifth of the video is, with its edges at
    /// a cut or a pause close by. None for more than one of them.
    pub(super) fn named_part(&self, start: bool, middle: bool, last: bool) -> Option<(f64, f64)> {
        let end = super::length(self.scene.project);
        let (from, to) = match (start, middle, last) {
            (true, false, false) => (0.0, end / 5.0),
            (false, true, false) => (end / 3.0, end * 2.0 / 3.0),
            (false, false, true) => (end * 0.8, end),
            _ => return None,
        };
        let (from, to) = (self.edge(from, NEAR), self.edge(to, NEAR));
        (to - from > 0.3).then_some((from, to))
    }
}
