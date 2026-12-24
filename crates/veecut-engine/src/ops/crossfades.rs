//! Crossfades on the main track, while an edit cuts, moves or stretches time.
//!
//! In a crossfade the earlier clip goes on under the later one with footage from after the cut.
//! That footage takes no time of its own: the later clip counts, as in [`Project::main_at`]. Cut or
//! stretched like the rest, it would move the picture away from the captions and the sound. So it is
//! taken off first and every clip ends where the next one starts. Afterwards the crossfade comes
//! back where the end of the earlier clip is still there. Where that was cut it does not: the clips
//! would blend with what was just cut out.

use super::{EPS, slice};
use crate::project::{AssetKind, Item, Project, Transition, TransitionKind};

/// Source seconds closer than this are the same cut.
const SAME: f64 = 1e-4;

/// The end of a clip that goes on under the next one.
struct End {
    /// The clip with the footage it lends, and without.
    whole: Item,
    cut: Item,
    /// The clip after it.
    next: String,
    /// Where it ends without: the file, and the second of it.
    asset: String,
    out: f64,
    /// The most seconds it can lend, when that is less than the file has.
    room: f64,
}

/// A clip that comes in with a crossfade.
struct Start {
    item: String,
    transition: Transition,
    /// Seconds the two clips really share.
    overlap: f64,
    /// Its length then.
    duration: f64,
}

/// The crossfades that were taken off a project. See the module.
#[derive(Default)]
pub(crate) struct Crossfades {
    ends: Vec<End>,
    starts: Vec<Start>,
}

impl Crossfades {
    /// Takes the crossfades off the main track. No clip starts at another time after this.
    pub(crate) fn lift(p: &mut Project) -> Self {
        let mut found = Self::default();
        let fades = |item: &Item| item.clip().is_some_and(|clip| clip.overlap() > 0.0);
        if !p.main().items.iter().any(fades) {
            return found;
        }
        p.normalize();
        let items = &mut p.main_mut().items;
        for i in 0..items.len() {
            if !fades(&items[i]) {
                continue;
            }
            let (start, duration, item) = (items[i].start, items[i].duration, items[i].id.clone());
            let clip = items[i].clip_mut().expect("a clip fades");
            let transition = clip.transition.take().expect("it has one");
            let before = i.checked_sub(1).map(|i| &mut items[i]);
            let overlap = before.as_ref().map_or(0.0, |b| b.end() - start);
            if let Some(before) = before.filter(|_| overlap > EPS) {
                let cut = slice(before, before.start, start);
                let whole = std::mem::replace(before, cut.clone());
                let clip = cut.clip().expect("main track holds clips");
                found.ends.push(End {
                    asset: clip.asset.clone(),
                    out: clip.src_out(cut.duration),
                    room: f64::INFINITY,
                    next: item.clone(),
                    whole,
                    cut,
                });
            }
            found.starts.push(Start {
                item,
                transition,
                overlap: overlap.max(0.0),
                duration,
            });
        }
        found
    }

    /// Where a trim to `end` ends the clip `item` now that it lends nothing. Pulled out, the clip
    /// takes its crossfade along. Pushed in as far as the crossfade reaches, that gets shorter.
    pub(super) fn trimmed(&mut self, item: &str, end: f64) -> f64 {
        let Some(own) = self.ends.iter_mut().find(|e| e.whole.id == item) else {
            return end;
        };
        let (was, cut) = (own.whole.end(), own.cut.end());
        if end >= was - EPS {
            let more = end - was;
            own.out += more * own.cut.clip().map_or(1.0, |clip| clip.speed);
            return cut + more;
        }
        if end > cut + EPS {
            own.room = end - cut;
            for next in self.starts.iter_mut().filter(|s| s.item == own.next) {
                next.overlap = own.room;
            }
            return cut;
        }
        end
    }

    /// Says that what is cut out from `from` to `to` is silence, so that a clip which loses its end
    /// there can still blend with it.
    pub(crate) fn silent(&mut self, from: f64, to: f64) {
        for own in &mut self.ends {
            let cut = own.cut.end();
            if from < cut - EPS && to > cut - EPS && from > own.cut.start {
                own.room = cut - from;
                own.out -= own.room * own.cut.clip().map_or(1.0, |clip| clip.speed);
            }
        }
    }

    /// Says that `next` comes in where `item` did.
    pub(crate) fn hand_on(&mut self, item: &str, next: &str) {
        for start in self.starts.iter_mut().filter(|s| s.item == item) {
            start.item = next.to_owned();
        }
    }

    /// Says that main clip `item` still ends on the same moment, in another file or at another
    /// second of it.
    pub(crate) fn same_end(&mut self, p: &Project, item: &str) {
        let now = p.main().items.iter().find(|now| now.id == item);
        let own = self.ends.iter_mut().find(|e| e.whole.id == item);
        if let (Some(now), Some(own)) = (now, own)
            && let Some(clip) = now.clip()
        {
            own.asset.clone_from(&clip.asset);
            own.out = clip.src_out(now.duration);
        }
    }

    /// Puts the crossfades back whose two clips still meet. No clip starts at another time after
    /// this.
    pub(crate) fn put_back(mut self, p: &mut Project) {
        if self.starts.is_empty() {
            return;
        }
        p.normalize();
        for track in p.tracks.iter_mut().skip(1) {
            for item in &mut track.items {
                // Above the main track it only says how the clip comes in.
                if let Some(at) = self.starts.iter().position(|s| s.item == item.id)
                    && let Some(clip) = item.clip_mut()
                {
                    clip.transition = Some(self.starts.remove(at).transition);
                }
            }
        }
        let assets = &p.assets;
        let items = &mut p.tracks[0].items;
        // From the last to the first: how much a clip can share depends on its own length.
        for i in (0..items.len()).rev() {
            let Some(own) = self.starts.iter().find(|s| s.item == items[i].id) else {
                continue;
            };
            let (duration, after) = (items[i].duration, items[i].id.clone());
            let Some(before) = i.checked_sub(1) else {
                items[i].clip_mut().expect("a clip").transition = Some(own.transition.clone());
                continue;
            };
            let before = &mut items[before];
            let clip = before.clip().expect("main track holds clips");
            let end = self.ends.iter().find(|end| {
                end.asset == clip.asset && (end.out - clip.src_out(before.duration)).abs() < SAME
            });
            let asset = assets.iter().find(|a| a.id == clip.asset);
            let still = asset.is_some_and(|a| a.kind == AssetKind::Image);
            if let Some(end) = end
                && before.id == end.whole.id
                && after == end.next
                && before.duration == end.cut.duration
                && before.body == end.cut.body
                && end.room.is_infinite()
                && duration == own.duration
            {
                let start = before.start;
                *before = Item {
                    start,
                    ..end.whole.clone()
                };
                items[i].clip_mut().expect("a clip").transition = Some(own.transition.clone());
                continue;
            }
            let rest = match asset {
                _ if still => f64::INFINITY,
                Some(a) if a.duration > 0.0 => {
                    (a.duration - clip.src_out(before.duration)) / clip.speed
                }
                _ => 0.0,
            };
            let room = match end {
                Some(end) => rest.min(end.room),
                None if still => rest,
                None => 0.0,
            };
            // As the transition tools do: half of a clip at most, and not much shorter than asked.
            let overlap = (own.overlap.min(room))
                .min(before.duration)
                .min(duration / 2.0);
            if overlap <= EPS || overlap * 2.0 < own.overlap - EPS {
                continue;
            }
            lend(before, end, overlap);
            items[i].clip_mut().expect("a clip").transition = Some(Transition {
                kind: TransitionKind::Crossfade,
                duration: overlap,
            });
        }
        p.normalize();
    }
}

/// Lets `clip` go on for `overlap` seconds, moving and fading as it did there before.
fn lend(clip: &mut Item, end: Option<&End>, overlap: f64) {
    let cut = clip.duration;
    clip.duration += overlap;
    let Some(End {
        whole, cut: was, ..
    }) = end
    else {
        return;
    };
    let share = (overlap / (whole.duration - was.duration)).min(1.0);
    let (Some(old), Some(own)) = (whole.clip(), clip.clip_mut()) else {
        return;
    };
    own.fade_out = (old.fade_out * old.speed / own.speed).min(cut);
    if let (Some(now), Some(old)) = (&mut own.anim, &old.anim) {
        now.exit = old.exit;
    }
    if let (Some(now), Some(old)) = (&mut own.ken_burns, &old.ken_burns) {
        let [_, until] = &mut now.phase;
        *until = if share < 1.0 {
            *until + (old.phase[1] - *until) * share as f32
        } else {
            old.phase[1]
        };
    }
    for zoom in &mut own.zooms {
        let on = |old: &crate::project::Zoom| old.at + old.duration > was.duration + EPS;
        if (zoom.at + zoom.duration - cut).abs() < SAME && old.zooms.iter().any(on) {
            zoom.duration += overlap;
        }
    }
}
