//! One clock for a list of ops. The times in a list mean the edit as it was before the list, so
//! that one cut does not move the words the next one is about.

use anyhow::Result;
use serde_json::Value;

use super::{Applied, EPS, Op, ROUNDED as NEAR, applied, apply_checked, cut_edges};
use crate::project::{Item, Project};

/// A stretch of the edit before the list, and where it plays now.
#[derive(Clone, Copy, Debug)]
struct Stretch {
    from: f64,
    to: f64,
    now: f64,
    /// Seconds it takes now for each second it took before.
    pace: f64,
}

impl Stretch {
    fn at(&self, t: f64) -> f64 {
        self.now + (t - self.from) * self.pace
    }

    /// The part of it that plays from `a` to `b` now, when `a` moves to `new_a` and time from
    /// there on runs at `pace`.
    fn part(&self, a: f64, b: f64, new_a: f64, pace: f64) -> Option<Stretch> {
        let old = |now: f64| self.from + (now - self.now) / self.pace;
        let (from, to) = (old(a).max(self.from), old(b).min(self.to));
        (to - from > EPS).then(|| Stretch {
            from,
            to,
            now: new_a + (self.at(from) - a) * pace,
            pace: self.pace * pace,
        })
    }
}

/// Where each moment of the edit before the list is now: its stretches in their old order. What
/// lies between two of them was cut out.
pub(super) struct Clock(Vec<Stretch>);

#[derive(PartialEq)]
struct MainClip {
    id: String,
    start: f64,
    /// Up to the next clip. While two clips crossfade, the later one counts.
    end: f64,
    speed: f64,
}

fn main_clips(p: &Project) -> Vec<MainClip> {
    let items = &p.main().items;
    (0..items.len())
        .filter_map(|i| {
            Some(MainClip {
                id: items[i].id.clone(),
                start: items[i].start,
                end: cut_at(items, i),
                speed: items[i].clip()?.speed,
            })
        })
        .collect()
}

/// Where main clip `i` ends, or the next one starts over its end.
fn cut_at(items: &[Item], i: usize) -> f64 {
    let end = items[i].end();
    items.get(i + 1).map_or(end, |next| next.start.min(end))
}

/// The start of an item, where it is cut and where it ends. The last two differ for a clip that
/// crossfades into the next one.
fn edges(p: &Project, id: &str) -> Option<(f64, f64, f64)> {
    let (ti, ii) = p.find(id)?;
    let items = &p.tracks[ti].items;
    let end = items[ii].end();
    let cut = if ti == 0 { cut_at(items, ii) } else { end };
    Some((items[ii].start, cut, end))
}

impl Clock {
    pub(super) fn new() -> Self {
        Clock(vec![Stretch {
            from: 0.0,
            to: f64::INFINITY,
            now: 0.0,
            pace: 1.0,
        }])
    }

    /// Applies the next op of the list to `p`. `before` is the edit before the list.
    pub(super) fn apply(&mut self, before: &Project, p: &mut Project, op: &Op) -> Result<Applied> {
        let nothing_moved =
            matches!(self.0[..], [s] if s.from == s.now && s.pace == 1.0 && s.to.is_infinite());
        if nothing_moved {
            return self.step(p, op);
        }
        let length = p.duration();
        let mut done = applied("", Vec::new());
        for op in self.translate(op, before, p) {
            let part = self.step(p, &op)?;
            done.summary = part.summary;
            done.items.extend(part.items);
        }
        // One op may have become several. Its report keeps to what the caller knows.
        match op {
            Op::CutRange { from, to } => {
                let cut = length - p.duration();
                done.summary = format!("cut {from:.3}s–{to:.3}s ({cut:.3}s) from every track");
            }
            Op::Trim { item, .. } => done = applied(format!("trimmed {item}"), vec![item.clone()]),
            _ => {}
        }
        Ok(done)
    }

    /// Applies an op whose times fit `p`, and follows what it does to time.
    fn step(&mut self, p: &mut Project, op: &Op) -> Result<Applied> {
        let old = main_clips(p);
        let cut = match *op {
            Op::CutRange { from, to } => cut_edges(p, from, to),
            _ => (0.0, 0.0),
        };
        let done = apply_checked(p, op)?;
        match op {
            // These leave time alone, or write a value as it is given.
            Op::Split { .. } | Op::Patch { .. } | Op::Set { .. } => {}
            Op::CutRange { .. } => self.shift(cut.0, cut.0 - cut.1),
            Op::Trim { item, start, .. } => {
                let of = |clips: &[MainClip]| {
                    let clip = clips.iter().find(|clip| clip.id == *item)?;
                    Some((clip.start, clip.end - clip.start))
                };
                if let (Some((at, was)), Some((_, is))) = (of(&old), of(&main_clips(p))) {
                    let start = start.unwrap_or(at);
                    // What it got longer or shorter by at its end.
                    let more = is - was + start - at;
                    self.shift(at + was + more.min(0.0), more);
                    self.shift(at, at - start);
                }
            }
            _ => self.rearrange(&old, &main_clips(p)),
        }
        Ok(done)
    }

    /// Follows `len` seconds put in at `at`, or cut out from there on when it is negative.
    fn shift(&mut self, at: f64, len: f64) {
        if len.abs() > EPS {
            let rest = at + (-len).max(0.0);
            self.follow(&[(0.0, at, 0.0, 1.0), (rest, f64::INFINITY, rest + len, 1.0)]);
        }
    }

    /// Follows every main clip to where it plays now, and what comes after the last one.
    fn rearrange(&mut self, old: &[MainClip], new: &[MainClip]) {
        if old == new {
            return;
        }
        let mut moves = Vec::with_capacity(old.len() + 1);
        let mut end = 0.0_f64;
        for clip in old {
            if let Some(now) = new.iter().find(|now| now.id == clip.id) {
                moves.push((clip.start, clip.end, now.start, clip.speed / now.speed));
                end = end.max(now.end);
            }
        }
        let old_end = old.last().map_or(0.0, |clip| clip.end);
        moves.push((old_end, f64::INFINITY, end, 1.0));
        self.follow(&moves);
    }

    /// Each move takes what plays from its first to its second time now to its third, at the
    /// pace of its fourth. What no move takes along is gone.
    fn follow(&mut self, moves: &[(f64, f64, f64, f64)]) {
        self.0 = (self.0.iter())
            .flat_map(|s| {
                moves
                    .iter()
                    .filter_map(move |&(a, b, new_a, pace)| s.part(a, b, new_a, pace))
            })
            .collect();
    }

    /// Where the old moment `t` plays now. A moment that was cut out is where the cut is.
    fn at(&self, t: f64) -> f64 {
        match self.0.iter().find(|s| t < s.to - NEAR) {
            Some(s) => s.at(t.max(s.from)),
            None => self.0.last().map_or(0.0, |s| s.at(s.to)),
        }
    }

    /// What is left of the old range `from..to`, latest part first, so that cutting one part
    /// does not move the others.
    fn ranges(&self, from: f64, to: f64) -> Vec<(f64, f64)> {
        let mut parts: Vec<(f64, f64)> = (self.0.iter())
            .map(|s| (s.at(from.max(s.from)), s.at(to.min(s.to))))
            .filter(|(a, b)| b - a > NEAR)
            .collect();
        parts.sort_by(|a, b| a.0.total_cmp(&b.0));
        parts.dedup_by(|next, last| {
            let joined = next.0 - last.1 <= EPS;
            if joined {
                last.1 = next.1;
            }
            joined
        });
        parts.reverse();
        parts
    }

    /// `op` with its times in the edit as it is `now`. A cut can become several, or none when
    /// all of it is gone already.
    fn translate(&self, op: &Op, before: &Project, now: &Project) -> Vec<Op> {
        if let Op::CutRange { from, to } = *op
            && from.is_finite()
            && to.is_finite()
            && from < to
        {
            let parts = self.ranges(from, to).into_iter();
            return parts.map(|(from, to)| Op::CutRange { from, to }).collect();
        }
        // The start of the edit stays the start, whatever plays there now.
        let place = |t: f64| if t <= EPS { t } else { self.at(t) };
        let mut op = op.clone();
        match &mut op {
            Op::Split { at, .. } | Op::AddZoom { at, .. } => *at = self.at(*at),
            Op::Trim { item, start, end } => {
                let (Some((s, e, last)), Some((s_now, e_now, last_now))) =
                    (edges(before, item), edges(now, item))
                else {
                    return vec![op];
                };
                let near = |a: f64, b: f64| (a - b).abs() < NEAR;
                let whole =
                    matches!(self.ranges(s, e)[..], [(a, b)] if near(a, s_now) && near(b, e_now));
                // Past the cut a clip only goes on under the next one.
                let cut = |t: f64| if t > last { t - last + e } else { t.min(e) };
                if !whole && now.main().items.iter().any(|i| i.id == *item) {
                    let (start, end) = (start.unwrap_or(s), end.map_or(e, cut));
                    return self.trim_pieces(item, (s, e), (start, end), now);
                }
                if end.is_some_and(|t| t > e + EPS) && last > e + EPS {
                    *start = start.map(|t| t + s_now - s);
                    *end = end.map(|t| {
                        if t < last {
                            (t - e + e_now).min(last_now)
                        } else {
                            t - last + last_now
                        }
                    });
                    return vec![op];
                }
                let at = |t: f64| {
                    // Outside the edges it had, a trim brings back more of the item.
                    if t <= s + NEAR || near(e - s, e_now - s_now) {
                        t + s_now - s
                    } else if t >= e - NEAR {
                        t + e_now - e
                    } else {
                        self.at(t)
                    }
                };
                (*start, *end) = (start.map(at), end.map(at));
            }
            Op::Move { start, .. } | Op::AddClip { start, .. } => *start = start.map(place),
            Op::AddItem { item, .. } => item.start = place(item.start),
            Op::AddText { start, .. } => *start = place(*start),
            Op::AddMarker { at, .. } => *at = place(*at),
            Op::Patch { patch, .. } => {
                if let Some(start) = patch.get_mut("start")
                    && let Some(t) = start.as_f64()
                {
                    *start = Value::from(place(t));
                }
            }
            // `set` writes a value as it is given. The others hold no time.
            _ => {}
        }
        vec![op]
    }

    /// A trim to `new` edges of the main clip that ran over `old` and is in pieces now. What it
    /// takes off is cut out, and what it adds goes on the piece at that edge.
    fn trim_pieces(&self, id: &str, old: (f64, f64), new: (f64, f64), now: &Project) -> Vec<Op> {
        let trim = |id: &str, start, end| Op::Trim {
            item: id.into(),
            start,
            end,
        };
        if new.1 - new.0 <= EPS {
            return vec![trim(id, Some(new.0), Some(new.1))];
        }
        let piece = |t: f64| now.main_at(self.at(t)).map(|(_, piece)| piece);
        let mut ops: Vec<(f64, Op)> = (self.ranges(new.1, old.1).into_iter())
            .chain(self.ranges(old.0, new.0))
            .map(|(from, to)| (from, Op::CutRange { from, to }))
            .collect();
        if let Some(first) = piece(old.0 + 2.0 * NEAR).filter(|_| new.0 < old.0 - EPS) {
            let start = first.start + new.0 - old.0;
            ops.push((first.start, trim(&first.id, Some(start), None)));
        }
        if let Some(last) = piece(old.1 - 2.0 * NEAR).filter(|_| new.1 > old.1 + EPS) {
            let end = last.end() + new.1 - old.1;
            ops.push((last.end(), trim(&last.id, None, Some(end))));
        }
        // Later in the edit first, so that the times of the others stay right.
        ops.sort_by(|a, b| b.0.total_cmp(&a.0));
        ops.into_iter().map(|(_, op)| op).collect()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::ops::tests::{caption_words, project};
    use crate::ops::{apply, apply_all};

    fn run(p: &mut Project, ops: Value) -> Result<Vec<Applied>> {
        apply_all(p, &serde_json::from_value::<Vec<Op>>(ops).unwrap())
    }

    /// The second of the source that shows at `t`.
    fn shown(p: &Project, t: f64) -> f64 {
        let (_, item) = p.main_at(t).unwrap();
        let clip = item.clip().unwrap();
        clip.src_in + (t - item.start) * clip.speed
    }

    /// The words that are left, each still over the picture it was said in.
    fn words(p: &Project) -> Vec<usize> {
        let before = project();
        let left = caption_words(p).into_iter().map(|(word, at)| {
            let i: usize = word[1..].parse().unwrap();
            let (was, is) = (shown(&before, i as f64), shown(p, at));
            assert!((was - is).abs() < NEAR, "{word} moved from {was} to {is}");
            i
        });
        left.collect()
    }

    #[test]
    fn several_cuts_in_one_list_take_out_what_they_name() {
        let mut p = project();
        let done = run(
            &mut p,
            json!([
                {"op": "cut_range", "from": 0.0, "to": 1.0},
                {"op": "cut_range", "from": 2.0, "to": 3.0},
                {"op": "cut_range", "from": 9.0, "to": 12.0},
                {"op": "cut_range", "from": 5.0, "to": 6.0},
                // Overlaps the second one, and names a range that is gone already.
                {"op": "cut_range", "from": 11.0, "to": 13.0},
                {"op": "cut_range", "from": 9.5, "to": 10.5},
            ]),
        )
        .unwrap();
        let left: Vec<usize> = (0..20)
            .filter(|i| ![0, 2, 5, 9, 10, 11, 12].contains(i))
            .collect();
        assert_eq!(words(&p), left);
        assert!((p.duration() - 13.0).abs() < NEAR);
        assert_eq!(
            done[4].summary,
            "cut 11.000s–13.000s (1.000s) from every track"
        );
    }

    #[test]
    fn every_time_in_a_list_means_the_edit_before_it() {
        let before = project();
        let mut p = before.clone();
        run(
            &mut p,
            json!([
                {"op": "cut_range", "from": 2.0, "to": 5.0},
                {"op": "duplicate", "item": "clip-1"},
                {"op": "add_text", "text": "a", "start": 12.0, "duration": 1.0},
                {"op": "add_zoom", "at": 14.0, "duration": 1.0},
                {"op": "add_marker", "at": 16.0, "note": "here"},
                {"op": "patch", "item": "text-1", "patch": {"start": 17.0}},
                {"op": "split", "at": 18.0, "track": "main"},
                {"op": "add_clip", "asset": "a", "track": "broll", "start": 19.0, "duration": 1.0},
                {"op": "add_text", "text": "b", "start": 0.0, "duration": 1.0},
                {"op": "add_text", "text": "c", "start": 3.0, "duration": 1.0},
            ]),
        )
        .unwrap();
        let start = |id: &str| p.item(id).unwrap().start;
        for (id, old) in [("text-2", 12.0), ("text-1", 17.0), ("clip-6", 19.0)] {
            assert_eq!(shown(&p, start(id)), shown(&before, old), "{id}");
        }
        let zoomed = p
            .main()
            .items
            .iter()
            .find(|i| !i.clip().unwrap().zooms.is_empty());
        let zoomed = zoomed.unwrap();
        let zoom = zoomed.clip().unwrap().zooms[0].at;
        assert_eq!(shown(&p, zoomed.start + zoom), shown(&before, 14.0));
        assert_eq!(shown(&p, p.markers[0].at), shown(&before, 16.0));
        assert_eq!(p.main().items.last().unwrap().clip().unwrap().src_in, 28.0);
        assert_eq!(start("text-3"), 0.0, "the start stays the start");
        // The third second is gone. The first two play again before the fifth goes on.
        assert_eq!(start("text-4"), 4.0);
    }

    /// (first, last) source second of every main clip.
    fn sources(p: &Project) -> Vec<(f64, f64)> {
        let clips = p.main().items.iter().map(|item| {
            let clip = item.clip().unwrap();
            (clip.src_in, clip.src_out(item.duration))
        });
        clips.collect()
    }

    #[test]
    fn trims_in_a_list_mean_the_clip_before_it() {
        let mut p = project();
        run(
            &mut p,
            json!([
                {"op": "cut_range", "from": 1.0, "to": 3.0},
                {"op": "trim", "item": "clip-1", "end": 8.0},
                {"op": "trim", "item": "clip-2", "start": 12.0, "end": 19.0},
            ]),
        )
        .unwrap();
        assert_eq!(sources(&p), [(0.0, 1.0), (3.0, 8.0), (22.0, 29.0)]);
        assert_eq!(words(&p), [0, 3, 4, 5, 6, 7, 12, 13, 14, 15, 16, 17, 18]);
        assert_eq!(p.main().items[2].id, "clip-2");

        // Outwards, on a clip that an earlier cut left in two pieces.
        let mut p = project();
        run(
            &mut p,
            json!([
                {"op": "cut_range", "from": 13.0, "to": 15.0},
                {"op": "trim", "item": "clip-2", "start": 9.0, "end": 21.0},
                {"op": "trim", "item": "text-1", "end": 18.0},
            ]),
        )
        .unwrap();
        assert_eq!(sources(&p), [(0.0, 10.0), (19.0, 23.0), (25.0, 31.0)]);
        // The title kept to its picture: 2 s cut before it, 1 s put in, and 1 s longer.
        let title = p.item("text-1").unwrap();
        assert_eq!((title.start, title.duration), (14.0, 3.0));

        let mut p = project();
        let nothing_left = json!([
            {"op": "cut_range", "from": 1.0, "to": 3.0},
            {"op": "trim", "item": "clip-1", "start": 9.0, "end": 8.0},
        ]);
        assert!(run(&mut p, nothing_left).is_err());
        assert_eq!(p, project());
    }

    #[test]
    fn a_cut_finds_the_words_a_move_took_along() {
        let mut p = project();
        run(
            &mut p,
            json!([
                {"op": "move", "item": "clip-2", "index": 0},
                {"op": "cut_range", "from": 8.0, "to": 12.0},
                {"op": "add_text", "text": "a", "start": 14.0, "duration": 1.0},
            ]),
        )
        .unwrap();
        assert_eq!(sources(&p), [(22.0, 30.0), (0.0, 8.0)]);
        assert_eq!(p.item("text-2").unwrap().start, 2.0);
    }

    #[test]
    fn a_list_that_builds_an_edit_counts_from_its_start() {
        let mut p = project();
        let assets = p.assets.clone();
        p = Project::new("new", p.kind, p.canvas);
        p.assets = assets;
        run(
            &mut p,
            json!([
                {"op": "add_clip", "asset": "a", "duration": 10.0},
                {"op": "add_clip", "asset": "a", "src_in": 20.0, "duration": 10.0},
                {"op": "add_text", "text": "a", "start": 12.0, "duration": 1.0},
                {"op": "cut_range", "from": 1.0, "to": 2.0},
            ]),
        )
        .unwrap();
        assert_eq!(p.item("text-1").unwrap().start, 11.0);
        assert_eq!(p.main().items.len(), 3);
    }

    #[test]
    fn a_list_of_one_is_the_same_as_the_op() {
        let op = Op::CutRange { from: 4.0, to: 6.0 };
        let (mut one, mut list) = (project(), project());
        let done = apply(&mut one, &op).unwrap();
        assert_eq!(apply_all(&mut list, &[op]).unwrap(), [done]);
        assert_eq!(one, list);
    }
}
