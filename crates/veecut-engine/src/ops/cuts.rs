//! The same transition on every cut.

use serde_json::{Map, Value, json};

use super::{EPS, Op};
use crate::project::{AssetKind, Item, Project, Transition, TransitionKind};

/// Fewer seconds than this between two flashes could make more than three in a second, which can
/// harm people with photosensitive epilepsy.
const FLASH_GAP: f64 = 0.4;

/// The patches [`every_cut`] makes. [`super::apply_all`] takes them as one step to undo.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EveryCut {
    pub ops: Vec<Op>,
    /// Cuts that have the transition once `ops` are applied.
    pub cuts: usize,
    /// Cuts it leaves as they are: a clip beside them is too short, a crossfade finds no more of
    /// the file to blend with, or flashes would follow each other too fast.
    pub skipped: usize,
}

/// Puts `transition` on every cut of the main track, or with `None` takes all of them away.
///
/// A transition takes at most half of the shorter clip beside it, so part of every clip plays
/// untouched. One that would have to be cut to less than half its length is left out. A crossfade
/// blends with what the file holds after the cut, so no clip, caption or sound moves.
pub fn every_cut(project: &Project, transition: Option<&Transition>) -> EveryCut {
    let mut done = EveryCut::default();
    let items = &project.main().items;
    // What each clip becomes: its length and its transition.
    let mut after: Vec<(f64, Option<Transition>)> = items
        .iter()
        .map(|item| {
            let own = item.clip().and_then(|clip| clip.transition.clone());
            (item.duration, own)
        })
        .collect();
    let mut flashed = f64::NEG_INFINITY;
    for i in 0..items.len() {
        let Some(before) = i.checked_sub(1).map(|i| &items[i]) else {
            // The first clip has no cut before it, but it can come in with a move.
            if transition.is_none() {
                after[i].1 = None;
            }
            continue;
        };
        let cut = items[i].start;
        // What the clip before lends to a crossfade that is there now.
        let overlap = (before.end() - cut).max(0.0);
        let next = match transition {
            None => None,
            Some(wanted) => {
                let end = items.get(i + 1).map_or(items[i].end(), |next| next.start);
                let shorter = (cut - before.start).min(end - cut);
                let fits = fitted(project, before, overlap, wanted, shorter);
                let flashes = wanted.kind.flashes();
                if fits.is_none() || (flashes && cut - flashed < FLASH_GAP) {
                    done.skipped += 1;
                    continue;
                }
                if flashes {
                    flashed = cut;
                }
                done.cuts += 1;
                fits
            }
        };
        let blend = next
            .as_ref()
            .filter(|tr| tr.kind == TransitionKind::Crossfade)
            .map_or(0.0, |tr| tr.duration);
        after[i - 1].0 += blend - overlap;
        after[i].1 = next;
    }
    for (item, (duration, transition)) in items.iter().zip(after) {
        let mut patch = Map::new();
        if (duration - item.duration).abs() > EPS {
            patch.insert("duration".into(), json!(duration));
        }
        if item.clip().is_some_and(|c| c.transition != transition) {
            patch.insert("transition".into(), json!(transition));
        }
        if !patch.is_empty() {
            done.ops.push(Op::Patch {
                item: item.id.clone(),
                patch: Value::Object(patch),
            });
        }
    }
    done
}

/// `wanted` as long as the clips allow, in whole frames, or nothing where it does not fit.
/// `shorter` is the length of the shorter clip beside the cut.
fn fitted(
    project: &Project,
    before: &Item,
    overlap: f64,
    wanted: &Transition,
    shorter: f64,
) -> Option<Transition> {
    let fps = project.canvas.fps.max(1.0);
    let mut room = shorter * 0.5;
    if wanted.kind == TransitionKind::Crossfade {
        let clip = before.clip()?;
        let asset = project.asset(&clip.asset)?;
        if asset.kind != AssetKind::Image && asset.duration > 0.0 {
            let rest = (asset.duration - clip.src_out(before.duration)) / clip.speed;
            room = room.min(rest + overlap);
        }
    }
    let duration = if wanted.duration <= room + EPS {
        wanted.duration
    } else {
        (room * fps + EPS).floor() / fps
    };
    (duration > 0.0 && duration * 2.0 >= wanted.duration - EPS).then_some(Transition {
        kind: wanted.kind,
        duration,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::apply_all;
    use crate::project::{Asset, AssetRole, Canvas, Clip, ItemBody, VideoKind};

    /// Clips of these lengths, each from the 5th second of a 20 s file, and a word at 1.7 s.
    fn edit(lengths: &[f64]) -> Project {
        let mut p = Project::new("cuts", VideoKind::default(), Canvas::new(180, 320));
        p.assets.push(Asset {
            id: "film".into(),
            path: "film.mp4".into(),
            kind: AssetKind::Video,
            role: AssetRole::Source,
            duration: 20.0,
            width: 180,
            height: 320,
            fps: 30.0,
            has_audio: true,
        });
        for (i, &length) in lengths.iter().enumerate() {
            let clip = ItemBody::Clip(Clip::new("film", 5.0));
            let item = Item::new(format!("c{i}"), 0.0, length, clip);
            p.main_mut().items.push(item);
        }
        let word = json!({
            "id": "cap", "start": 1.7, "duration": 0.4, "type": "caption",
            "words": [{"text": "hi", "start": 0.0, "end": 0.4}]
        });
        let captions = p.tracks.iter_mut().find(|t| t.id == "captions").unwrap();
        captions.items.push(serde_json::from_value(word).unwrap());
        p.normalize();
        p.validate().unwrap();
        p
    }

    fn tr(kind: TransitionKind, duration: f64) -> Transition {
        Transition { kind, duration }
    }

    /// Applies the change and returns how many cuts it took and left.
    fn put(p: &mut Project, transition: Option<Transition>) -> (usize, usize) {
        let change = every_cut(p, transition.as_ref());
        apply_all(p, &change.ops).unwrap();
        (change.cuts, change.skipped)
    }

    fn near(a: &[f64], b: &[f64]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-9)
    }

    #[test]
    fn every_cut_shortens_or_skips_beside_short_clips_and_removing_restores_the_edit() {
        let before = edit(&[2.0, 1.5, 0.6, 2.0, 0.3, 2.0]);
        let mut p = before.clone();
        let slide = tr(TransitionKind::SlideLeft, 0.4);
        assert_eq!(put(&mut p, Some(slide.clone())), (3, 2));
        let got: Vec<f64> = (p.main().items.iter())
            .map(|i| {
                i.clip()
                    .unwrap()
                    .transition
                    .as_ref()
                    .map_or(0.0, |t| t.duration)
            })
            .collect();
        assert!(near(&got, &[0.0, 0.4, 0.3, 0.3, 0.0, 0.0]), "{got:?}");
        assert_eq!(every_cut(&p, Some(&slide)).ops, [], "asking twice");
        put(&mut p, None);
        assert_eq!(p, before);
    }

    #[test]
    fn crossfading_every_cut_moves_nothing_and_needs_more_of_the_file() {
        let mut before = edit(&[2.0, 0.6, 2.0, 2.0]);
        // The third clip plays its file to the end, so nothing is left to blend with.
        before.main_mut().items[2].clip_mut().unwrap().src_in = 18.0;
        let starts = |p: &Project| -> Vec<f64> { p.main().items.iter().map(|i| i.start).collect() };
        let mut p = before.clone();
        let fade = tr(TransitionKind::Crossfade, 0.5);
        assert_eq!(put(&mut p, Some(fade.clone())), (2, 1));
        assert!(near(&starts(&p), &starts(&before)), "{:?}", starts(&p));
        assert!((p.main().items[0].end() - 2.3).abs() < 1e-9);
        assert_eq!(p.duration(), before.duration());
        assert_eq!(p.tracks[1..], before.tracks[1..]);
        assert_eq!(every_cut(&p, Some(&fade)).ops, [], "asking twice");
        // Another kind gives the borrowed seconds back.
        assert_eq!(put(&mut p, Some(tr(TransitionKind::SlideUp, 0.3))), (3, 0));
        put(&mut p, None);
        let lengths =
            |p: &Project| -> Vec<f64> { p.main().items.iter().map(|i| i.duration).collect() };
        assert!(near(&lengths(&p), &lengths(&before)), "{:?}", lengths(&p));
    }

    #[test]
    fn flashes_on_every_cut_stay_at_three_a_second() {
        let before = edit(&[0.25; 12]);
        for &kind in TransitionKind::ALL {
            let mut p = before.clone();
            put(&mut p, Some(tr(kind, kind.usual_length(30.0).min(0.1))));
            let cuts: Vec<f64> = (p.main().items.iter())
                .filter(|i| i.clip().is_some_and(|c| c.transition.is_some()))
                .map(|i| i.start)
                .collect();
            let within = |t: f64| cuts.iter().filter(|&&c| c >= t && c < t + 1.0).count();
            let most = cuts
                .iter()
                .map(|&t| within(t))
                .max()
                .expect("some cuts have it");
            assert!(
                most <= if kind.flashes() { 3 } else { 4 },
                "{kind:?}: {most}"
            );
        }
    }
}
