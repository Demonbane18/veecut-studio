//! The same transition on every cut.

use serde_json::{Map, Value, json};

use super::{EPS, Op};
use crate::derive::same_recording;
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
/// blends with what the file holds after the cut, so no clip, caption or sound moves. Where that was
/// cut out, the last picture before the cut stands still instead, and nothing of it is heard.
pub fn every_cut(project: &Project, transition: Option<&Transition>) -> EveryCut {
    cuts(project, transition, None, 1)
}

/// [`every_cut`] for each `nth` cut, counted from the start. The others stay as they are.
pub(crate) fn each_cut(project: &Project, nth: usize, transition: &Transition) -> EveryCut {
    cuts(project, Some(transition), None, nth.max(1))
}

/// [`every_cut`] for the one cut that main clip `item` starts with. The others stay as they are.
pub fn one_cut(project: &Project, item: &str, transition: Option<&Transition>) -> EveryCut {
    cuts(project, transition, Some(item), 1)
}

/// The most seconds a transition of this kind can last on the cut main clip `item` starts with.
/// 0 where it does not fit at all.
pub fn longest(project: &Project, item: &str, kind: TransitionKind) -> f64 {
    let items = &project.main().items;
    let at = items.iter().position(|other| other.id == item).unwrap_or(0);
    if at == 0 {
        return 0.0;
    }
    let (before, cut) = (&items[at - 1], items[at].start);
    let end = items.get(at + 1).map_or(items[at].end(), |next| next.start);
    let shorter = (cut - before.start).min(end - cut);
    room(
        project,
        before,
        (before.end() - cut).max(0.0),
        kind,
        shorter,
    )
    .unwrap_or(0.0)
}

fn cuts(
    project: &Project,
    transition: Option<&Transition>,
    only: Option<&str>,
    nth: usize,
) -> EveryCut {
    let mut done = EveryCut::default();
    let items = &project.main().items;
    // What each clip becomes: its length, its transition and whether that blends with a still.
    let mut after: Vec<(f64, Option<Transition>, bool)> = items
        .iter()
        .map(|item| {
            let own = item.clip().and_then(|clip| clip.transition.clone());
            let still = item.clip().is_some_and(|clip| clip.over_still);
            (item.duration, own, still)
        })
        .collect();
    let mut flashed = f64::NEG_INFINITY;
    for i in 0..items.len() {
        if only.is_some_and(|id| items[i].id != id) || i % nth != 0 {
            continue;
        }
        let Some(before) = i.checked_sub(1).map(|i| &items[i]) else {
            // The first clip has no cut before it, but it can come in with a move.
            if transition.is_none() {
                (after[i].1, after[i].2) = (None, false);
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
                let near = cut - flashed < FLASH_GAP
                    || (only.is_some() || nth > 1)
                        && items.iter().enumerate().any(|(other, item)| {
                            let own = item.clip().and_then(|clip| clip.transition.as_ref());
                            other != i
                                && (item.start - cut).abs() < FLASH_GAP
                                && own.is_some_and(|own| own.kind.flashes())
                        });
                if fits.is_none() || (flashes && near) {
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
        after[i].2 = next.as_ref().is_some_and(|next| {
            next.kind == TransitionKind::Crossfade && left_out(project, before, &items[i])
        });
        after[i].1 = next;
    }
    // What each clip lends to the crossfade after it. No clip shares more than half of itself, and
    // a crossfade that is taken off can leave less to share with the one before it.
    for i in (1..items.len()).rev() {
        let own = items[i].start - items[i - 1].start;
        let half = after[i].0 / 2.0;
        let fade = after[i].1.as_mut();
        let blend = fade
            .filter(|fade| fade.kind == TransitionKind::Crossfade)
            .map_or(0.0, |fade| {
                fade.duration = fade.duration.min(half).min(own);
                fade.duration
            });
        after[i - 1].0 = own + blend;
    }
    for (item, (duration, transition, still)) in items.iter().zip(after) {
        let mut patch = Map::new();
        if (duration - item.duration).abs() > EPS {
            patch.insert("duration".into(), json!(duration));
        }
        let Some(clip) = item.clip() else { continue };
        if clip.transition != transition || clip.over_still != still {
            // Together they are taken as they are, see `ops::blend`.
            patch.insert("transition".into(), json!(transition));
            patch.insert("over_still".into(), json!(still));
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

/// Whether something was cut out between two main clips that show one recording.
fn left_out(project: &Project, before: &Item, next: &Item) -> bool {
    let (Some(a), Some(b)) = (before.clip(), next.clip()) else {
        return false;
    };
    let (Some(from), Some(to)) = (project.asset(&a.asset), project.asset(&b.asset)) else {
        return false;
    };
    // The seconds of a file a tool made are not the recording's, and it holds only the part it was
    // made for and what was cut out around that.
    from.kind != AssetKind::Image
        && same_recording(from, to)
        && (from.id != to.id || (b.src_in - a.src_out(next.start - before.start)).abs() > 0.001)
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
    let room = room(project, before, overlap, wanted.kind, shorter)?;
    let duration = wanted.duration.min(room);
    (duration > 0.0 && duration * 2.0 >= wanted.duration - EPS).then_some(Transition {
        kind: wanted.kind,
        duration,
    })
}

/// How long a transition of `kind` can be, in whole frames.
fn room(
    project: &Project,
    before: &Item,
    overlap: f64,
    kind: TransitionKind,
    shorter: f64,
) -> Option<f64> {
    let fps = project.canvas.fps.max(1.0);
    let mut room = shorter * 0.5;
    if kind == TransitionKind::Crossfade {
        let clip = before.clip()?;
        let asset = project.asset(&clip.asset)?;
        if asset.kind != AssetKind::Image && asset.duration > 0.0 {
            let rest = (asset.duration - clip.src_out(before.duration)) / clip.speed;
            room = room.min(rest + overlap);
        }
    }
    Some((room * fps + EPS).floor() / fps)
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
    fn a_crossfade_blends_with_a_still_only_where_something_was_cut_out() {
        let mut p = edit(&[2.0, 2.0, 2.0, 2.0, 2.0]);
        for (id, path) in [
            ("other", "other.mp4"),
            ("steady", "media/film-steady-0a1b2c3d.mov"),
        ] {
            let mut asset = p.assets[0].clone();
            (asset.id, asset.path) = (id.into(), path.into());
            p.assets.push(asset);
        }
        // Split, a part cut out, the same recording steadied, another recording.
        let clips = [
            ("film", 5.0),
            ("film", 7.0),
            ("film", 10.0),
            ("steady", 1.0),
            ("other", 3.0),
        ];
        for (item, (asset, src_in)) in p.main_mut().items.iter_mut().zip(clips) {
            let clip = item.clip_mut().unwrap();
            (clip.asset, clip.src_in) = (asset.into(), src_in);
        }
        let before = p.clone();
        let stills = |p: &Project| -> Vec<bool> {
            let clips = p.main().items.iter().filter_map(Item::clip);
            clips.map(|clip| clip.over_still).collect()
        };
        put(&mut p, Some(tr(TransitionKind::Crossfade, 0.5)));
        assert_eq!(stills(&p), [false, false, true, true, false]);
        put(&mut p, Some(tr(TransitionKind::ZoomIn, 0.5)));
        assert_eq!(stills(&p), [false; 5], "it lends nothing");
        put(&mut p, None);
        assert_eq!(p, before);
    }

    #[test]
    fn one_cut_leaves_the_others_and_knows_how_long_it_can_be() {
        let before = edit(&[2.0, 1.5, 0.6, 2.0]);
        let mut p = before.clone();
        put(&mut p, Some(tr(TransitionKind::Dip, 0.3)));
        let kinds = |p: &Project| -> Vec<Option<TransitionKind>> {
            let clips = p.main().items.iter().filter_map(Item::clip);
            clips
                .map(|c| c.transition.as_ref().map(|t| t.kind))
                .collect()
        };
        let one = |p: &mut Project, id: &str, wanted: Option<Transition>| {
            let change = one_cut(p, id, wanted.as_ref());
            apply_all(p, &change.ops).unwrap();
            (change.cuts, change.skipped)
        };
        let (dip, fade) = (Some(TransitionKind::Dip), TransitionKind::Crossfade);
        assert_eq!(one(&mut p, "c1", Some(tr(fade, 0.5))), (1, 0));
        assert_eq!(kinds(&p), [None, Some(fade), dip, dip]);
        assert_eq!(p.item("c1").unwrap().start, 2.0, "nothing moved");
        one(&mut p, "c1", None);
        assert_eq!(kinds(&p), [None, None, dip, dip]);
        assert_eq!(p.item("c0").unwrap().duration, 2.0);
        // Half of the shorter clip beside the cut; the first clip has no cut.
        for (id, most) in [("c0", 0.0), ("c1", 0.75 - 0.5 / 30.0), ("c2", 0.3)] {
            let got = longest(&p, id, TransitionKind::Dip);
            assert!((got - most).abs() < 1e-9, "{id}: {got}");
            assert_eq!(
                one(&mut p.clone(), id, Some(tr(fade, got))).0,
                usize::from(got > 0.0)
            );
        }
        // A flash next to a flash would be one too many.
        let mut p = edit(&[2.0, 0.3, 2.0]);
        assert_eq!(
            one(&mut p, "c2", Some(tr(TransitionKind::Flash, 0.1))),
            (1, 0)
        );
        assert_eq!(
            one(&mut p, "c1", Some(tr(TransitionKind::Flash, 0.1))),
            (0, 1)
        );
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
