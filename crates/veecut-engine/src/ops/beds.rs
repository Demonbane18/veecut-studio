//! Background music while an edit gets shorter or longer: it plays on instead of jumping or leaving
//! a hole.

use std::collections::HashSet;

use crate::project::{AssetRole, Item, Project, Track, TrackKind};

/// Music that ends within this of the picture belongs to its end.
const ANCHOR: f64 = 0.75;

/// Whether an item plays music under the edit.
pub(crate) fn is_bed(p: &Project, track: &Track, item: &Item) -> bool {
    track.kind == TrackKind::Audio
        && item
            .clip()
            .and_then(|clip| p.asset(&clip.asset))
            .is_some_and(|asset| asset.role == AssetRole::Music)
}

/// Lets music that stopped with the picture, which ended at `was`, play on until it ends now.
/// Other music stays, also music that was laid for a picture still to come.
pub(super) fn go_on(p: &mut Project, was: f64, now: f64) {
    for ti in 1..p.tracks.len() {
        let track = &p.tracks[ti];
        let beds = track.items.iter().filter(|item| is_bed(p, track, item));
        let last = beds.map(Item::end).fold(0.0, f64::max);
        if last <= was - ANCHOR || last > was + 0.05 {
            continue;
        }
        let beds = super::take_beds(p, ti);
        let beds = play_on(p, &beds, |t| t, |t| t, (was, now));
        p.tracks[ti].items.extend(beds);
    }
}

/// The music `beds` of one track, in order, once a start is at `start` of itself and an end at
/// `end` of itself. `ends` is where the picture ended and where it ends now: music that reached the
/// end still does, and music that began with the picture too. Music that is repeated, or reached the
/// end, is repeated for as long as it has to last. Other music plays to the end of its file at most.
pub(crate) fn play_on(
    p: &Project,
    beds: &[Item],
    start: impl Fn(f64) -> f64,
    end: impl Fn(f64) -> f64,
    ends: (f64, f64),
) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::new();
    let mut taken = HashSet::new();
    let mut rest = beds;
    while let Some(first) = rest.first() {
        let same = |a: &Item, b: &Item| {
            (b.start - a.end()).abs() < 0.05
                && a.clip().zip(b.clip()).is_some_and(|(a, b)| {
                    a.asset == b.asset && a.speed == b.speed && a.duck == b.duck
                })
        };
        let n = 1 + rest
            .windows(2)
            .take_while(|pair| same(&pair[0], &pair[1]))
            .count();
        let (bed, later) = rest.split_at(n);
        rest = later;
        let head = first.clip().expect("a bed is a clip");
        let long = p
            .asset(&head.asset)
            .map(|asset| asset.duration)
            .filter(|long| *long > 0.1)
            .unwrap_or(f64::INFINITY);
        let last_end = bed[n - 1].end();
        let to_the_end = last_end > ends.0 - ANCHOR;
        let begin = if first.start < 0.05 {
            first.start
        } else {
            start(first.start)
        };
        let stop = if to_the_end { ends.1 } else { end(last_end) };
        // Pieces with their own volume dip where the picture asks for it, over music that goes on
        // underneath.
        let even = bed.windows(2).all(|pair| {
            pair[0].clip().map(|clip| clip.volume) == pair[1].clip().map(|clip| clip.volume)
        });
        let mut t = begin;
        let mut laid: Vec<Item> = Vec::new();
        let mut k = 0;
        while stop - t > 0.05 {
            let mut item = bed[k.min(n - 1)].clone();
            let mut until = stop;
            let clip = item.clip_mut().expect("a bed is a clip");
            if !even {
                if k + 1 < n {
                    until = end(bed[k].end()).min(stop);
                }
                if until - t <= 0.02 {
                    k += 1;
                    continue;
                }
                clip.src_in = (head.src_in + (t - begin) * head.speed) % long;
                if (long - clip.src_in) / clip.speed < 0.03 {
                    clip.src_in = 0.0;
                }
            } else if k >= n {
                clip.src_in = 0.0;
            } else if k + 1 < n {
                until = t + bed[k].duration;
            }
            item.duration = ((long - clip.src_in) / clip.speed).min(until.min(stop) - t);
            // A sliver that a cut left goes.
            if item.duration <= 0.02 {
                if n == 1 && !to_the_end {
                    break;
                }
                k += 1;
                continue;
            }
            item.start = t;
            t = item.end();
            laid.push(item);
            if even || until - t <= 0.02 {
                k += 1;
            }
            if k >= n && n == 1 && !to_the_end {
                break;
            }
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
