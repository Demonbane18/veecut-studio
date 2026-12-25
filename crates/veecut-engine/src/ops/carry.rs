//! A main clip that changes places takes along what belongs to it.

use super::{EPS, NOTE, after_word, slice, split_where};
use crate::project::{
    Asset, AssetRole, Clip, Item, ItemBody, Project, Track, TrackKind, VideoKind,
};
use crate::voices::{heard_on, speaks};

/// The main clips in order: id, start and end.
type Spans = Vec<(String, f64, f64)>;

fn spans(p: &Project) -> Spans {
    let items = p.main().items.iter();
    items.map(|i| (i.id.clone(), i.start, i.end())).collect()
}

/// What in an edit is about the pictures under it. Where a voice of its own or a song tells the
/// story, the pictures follow it: its words stay where they are heard. A montage has no such
/// voice, but its titles are about the pictures.
pub(super) struct Ties {
    words: bool,
    titles: bool,
    assets: Vec<Asset>,
}

impl Ties {
    pub(super) fn of(p: &Project) -> Self {
        let on_camera = (p.main().items.iter())
            .filter_map(Item::clip)
            .any(|clip| speaks(p, clip));
        let told = matches!(
            p.kind,
            VideoKind::Explainer
                | VideoKind::Promo
                | VideoKind::MusicVideo
                | VideoKind::Documentary
        );
        Self {
            words: on_camera || !(told || p.kind == VideoKind::Vlog),
            titles: on_camera || !told,
            assets: p.assets.clone(),
        }
    }

    pub(super) fn belongs(&self, track: &Track, item: &Item) -> bool {
        let role = |clip: &Clip| {
            let asset = self.assets.iter().find(|a| a.id == clip.asset);
            asset.map(|a| a.role)
        };
        match (track.kind, item.clip()) {
            (TrackKind::Captions, _) => self.words,
            (TrackKind::Text, _) => self.titles,
            // A title with an effect stands on a track over the video.
            (_, None) if matches!(item.body, ItemBody::Text(_)) => self.titles,
            (TrackKind::Audio, Some(clip)) => match role(clip) {
                Some(AssetRole::Sfx) => self.titles,
                Some(AssetRole::Music) | None => false,
                Some(_) => self.words && !clip.duck,
            },
            _ => true,
        }
    }
}

/// The clip that most of `start..end` lies on. Something that runs over the whole of another clip
/// belongs to neither.
fn owner(clips: &Spans, start: f64, end: f64) -> Option<usize> {
    let on = |clip: &(String, f64, f64)| end.min(clip.2) - start.max(clip.1);
    let whole = |clip: &(String, f64, f64)| on(clip) >= clip.2 - clip.1 - EPS;
    let owner = clips
        .iter()
        .rposition(|clip| on(clip) * 2.0 >= end - start - EPS)?;
    let mut others = clips.iter().enumerate().filter(|(i, _)| *i != owner);
    (!others.any(|(_, clip)| whole(clip))).then_some(owner)
}

/// What goes along when the main clip `id` changes its place: its captions, titles, layers and
/// sounds.
pub fn along(p: &Project, id: &str) -> Vec<String> {
    let clips = spans(p);
    let Some(at) = clips.iter().position(|clip| clip.0 == id) else {
        return Vec::new();
    };
    let ties = Ties::of(p);
    let (from, to) = (clips[at].1, clips[at].2);
    let mut found = Vec::new();
    for track in &p.tracks[1..] {
        let over = track.items.iter().filter(|item| {
            item.start < to
                && item.end() > from
                && ties.belongs(track, item)
                && owner(&clips, item.start, item.end()) == Some(at)
        });
        found.extend(over.map(|item| item.id.clone()));
    }
    found
}

/// Whether an item is words: captions, or a voice people hear.
fn said(p: &Project, track: &Track, item: &Item) -> bool {
    track.kind == TrackKind::Captions || item.clip().is_some_and(|clip| heard_on(p, track, clip))
}

/// Moves the main clip at `from` to position `to`. Every clip that changes its place takes along
/// the captions, titles, overlays and sounds that belong to it, and the notes pinned there.
pub(super) fn reorder(p: &mut Project, from: usize, to: usize) {
    let old = spans(p);
    let clip = p.tracks[0].items.remove(from);
    p.tracks[0].items.insert(to, clip);
    p.normalize();
    let new = spans(p);
    let ties = Ties::of(p);

    // Words that run over a cut stay with the clip they begin in, and a voice of its own finishes
    // the word it is in.
    let is_next = |a: &str, b: &str| new.windows(2).any(|w| w[0].0 == a && w[1].0 == b);
    for pair in old.windows(2).filter(|w| !is_next(&w[0].0, &w[1].0)) {
        let cut = pair[1].1;
        let voice = p.tracks[1..].iter().any(|track| {
            track.kind != TrackKind::Captions
                && track.items.iter().any(|item| {
                    let over = item.start < cut - EPS && item.end() > cut + EPS;
                    over && ties.belongs(track, item) && said(p, track, item)
                })
        });
        let at = if voice { after_word(p, cut) } else { cut };
        for ti in 1..p.tracks.len() {
            let track = &p.tracks[ti];
            let sound = |item: &&Item| track.kind == TrackKind::Audio || said(p, track, item);
            let goes: Vec<String> = (track.items.iter().filter(sound))
                .filter(|item| ties.belongs(track, item))
                .map(|item| item.id.clone())
                .collect();
            split_where(p, ti, at, |item| goes.contains(&item.id));
        }
    }

    // How far the clip that `start..end` belongs to moved.
    let shift = |start: f64, end: f64| -> f64 {
        let owner = owner(&old, start, end).map(|at| &old[at]);
        owner
            .and_then(|clip| Some((clip, new.iter().find(|now| now.0 == clip.0)?)))
            .map_or(0.0, |(clip, now)| now.1 - clip.1)
    };
    let ends = |clips: &Spans| clips.last().map_or(0.0, |clip| clip.2);
    let (old_end, new_end) = (ends(&old), ends(&new));
    for ti in 1..p.tracks.len() {
        let track = &p.tracks[ti];
        // Words go with the clip they begin in, other things with the one most of them lies on.
        let goes: Vec<Option<f64>> = (track.items.iter())
            .map(|item| {
                let end = if said(p, track, item) {
                    item.start
                } else {
                    item.end()
                };
                ties.belongs(track, item).then(|| shift(item.start, end))
            })
            .collect();
        for (item, shift) in p.tracks[ti].items.iter_mut().zip(goes) {
            let Some(shift) = shift else { continue };
            let ended_inside = item.end() <= old_end + EPS;
            item.start += shift;
            // What stood out over the edge of its clip has no room at the start or end of the edit.
            let (start, mut end) = (item.start.max(0.0), item.end());
            if ended_inside {
                end = end.min(new_end);
            }
            if start > item.start || end < item.end() {
                *item = slice(item, start, end);
            }
        }
    }
    for marker in p.markers.iter_mut().filter(|marker| marker.at >= 0.0) {
        marker.at += shift(marker.at + NOTE, marker.at + NOTE);
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::ops::tests::{caption_words, project};
    use crate::ops::{Op, apply_all};
    use crate::project::AssetKind;

    /// The usual edit: 10 s of source seconds 0 to 10 and then 20 to 30, a word each second and a
    /// title at 15 s. On top: a picture over the second clip, a tick with the title, music.
    fn edit() -> Project {
        let mut p = project();
        for (id, kind, role) in [
            ("pic", AssetKind::Image, AssetRole::Broll),
            ("tick", AssetKind::Audio, AssetRole::Sfx),
            ("song", AssetKind::Audio, AssetRole::Music),
            ("mic", AssetKind::Audio, AssetRole::Voice),
        ] {
            p.assets.push(Asset {
                id: id.into(),
                kind,
                role,
                ..p.assets[0].clone()
            });
        }
        run(
            &mut p,
            json!([
                {"op": "add_clip", "asset": "pic", "track": "broll", "start": 12.0, "duration": 3.0},
                {"op": "add_clip", "asset": "tick", "track": "sfx", "start": 15.0, "duration": 0.5},
                {"op": "add_clip", "asset": "song", "track": "music", "start": 0.0, "duration": 20.0},
                {"op": "add_marker", "at": 16.0, "note": "here"},
            ]),
        );
        p
    }

    fn run(p: &mut Project, ops: serde_json::Value) {
        apply_all(p, &serde_json::from_value::<Vec<Op>>(ops).unwrap()).unwrap();
    }

    fn last_first(p: &mut Project) {
        run(p, json!([{"op": "move", "item": "clip-2", "index": 0}]));
    }

    /// (start, duration) of the item that shows or plays `asset`.
    fn of(p: &Project, asset: &str) -> (f64, f64) {
        let mut items = p.tracks.iter().flat_map(|t| &t.items);
        let item = items.find(|i| i.clip().is_some_and(|c| c.asset == asset));
        item.map(|i| (i.start, i.duration)).unwrap()
    }

    #[test]
    fn a_clip_takes_along_what_is_on_it() {
        let mut p = edit();
        // The picture, the title and the tick over the second clip, not the song.
        let along = along(&p, "clip-2");
        for (id, goes) in [
            ("clip-3", true),
            ("text-1", true),
            ("clip-4", true),
            ("clip-5", false),
        ] {
            assert_eq!(along.contains(&id.to_owned()), goes, "{id}");
        }
        last_first(&mut p);
        // Every word is still over the second it was said in.
        for (word, at) in caption_words(&p) {
            let i: f64 = word[1..].parse().unwrap();
            let said = if i < 10.0 { i + 10.0 } else { i - 10.0 };
            assert!((at - said).abs() < EPS, "{word} is at {at}");
        }
        assert_eq!(caption_words(&p).len(), 20);
        assert_eq!(p.item("text-1").unwrap().start, 5.0);
        assert_eq!((of(&p, "pic"), of(&p, "tick")), ((2.0, 3.0), (5.0, 0.5)));
        assert_eq!(p.markers[0].at, 6.0);
        // The music plays on.
        assert_eq!(of(&p, "song"), (0.0, 20.0));
        assert_eq!(p.duration(), 20.0);
    }

    #[test]
    fn a_recording_on_its_own_track_stays_in_step_with_the_cameras() {
        let mut p = edit();
        p.kind = VideoKind::Podcast;
        run(
            &mut p,
            json!([
                {"op": "patch", "item": "clip-1", "patch": {"muted": true}},
                {"op": "patch", "item": "clip-2", "patch": {"muted": true}},
                {"op": "add_track", "kind": "audio", "name": "Voice"},
            ]),
        );
        let voice = p.tracks.last().unwrap().id.clone();
        run(
            &mut p,
            json!([{"op": "add_clip", "asset": "mic", "track": voice, "start": 0.0, "duration": 20.0}]),
        );
        last_first(&mut p);
        let track = p.tracks.iter().find(|t| t.id == voice).unwrap();
        let heard: Vec<(f64, f64)> = (track.items.iter())
            .map(|i| (i.start, i.clip().unwrap().src_in))
            .collect();
        assert_eq!(heard, [(0.0, 10.0), (10.0, 0.0)]);
        assert_eq!(caption_words(&p)[0], ("w10".into(), 0.0));
    }

    #[test]
    fn a_narration_keeps_its_words_while_the_pictures_change_places() {
        let mut p = edit();
        p.kind = VideoKind::Explainer;
        run(
            &mut p,
            json!([
                {"op": "patch", "item": "clip-1", "patch": {"muted": true}},
                {"op": "patch", "item": "clip-2", "patch": {"volume": 0.0}},
                {"op": "add_clip", "asset": "mic", "track": "music", "start": 0.0, "duration": 20.0},
            ]),
        );
        let (words, title) = (caption_words(&p), p.item("text-1").unwrap().clone());
        last_first(&mut p);
        assert_eq!(caption_words(&p), words);
        assert_eq!(p.item("text-1"), Some(&title));
        assert_eq!((of(&p, "mic"), of(&p, "tick")), ((0.0, 20.0), (15.0, 0.5)));
        assert_eq!(
            of(&p, "pic"),
            (2.0, 3.0),
            "a picture on a clip is about the clip"
        );
    }

    #[test]
    fn what_runs_over_other_clips_stays_and_nothing_makes_the_video_longer() {
        let mut p = edit();
        run(
            &mut p,
            json!([
                {"op": "add_clip", "asset": "a", "src_in": 40.0, "duration": 2.0},
                {"op": "add_text", "text": "over all", "start": 0.0, "duration": 22.0},
                {"op": "add_text", "text": "over two", "start": 14.0, "duration": 8.0},
                {"op": "add_text", "text": "early", "start": 9.5, "duration": 2.0},
                {"op": "add_text", "text": "late", "start": 8.0, "duration": 2.5},
            ]),
        );
        last_first(&mut p);
        let at = |id: &str| p.item(id).map(|i| (i.start, i.end())).unwrap();
        assert_eq!(at("text-2"), (0.0, 22.0));
        assert_eq!(at("text-3"), (14.0, 22.0));
        assert_eq!(at("text-4"), (0.0, 1.5), "no room before the start");
        run(
            &mut p,
            json!([{"op": "move", "item": "clip-1", "index": 2}]),
        );
        assert_eq!(
            p.item("text-5").unwrap().end(),
            22.0,
            "no room after the end"
        );
        assert_eq!(p.duration(), 22.0);
    }

    #[test]
    fn a_clip_that_leaves_or_joins_the_main_track_keeps_the_rest_together() {
        let mut p = edit();
        run(
            &mut p,
            json!([{"op": "move", "item": "clip-1", "track": "broll", "start": 14.0}]),
        );
        // Its time and its words are gone, and it lies where it was put: 4 s into the other clip.
        assert_eq!(p.main().items.len(), 1);
        assert_eq!(caption_words(&p)[0], ("w10".into(), 0.0));
        assert_eq!(p.item("text-1").unwrap().start, 5.0);
        assert_eq!(p.item("clip-1").unwrap().start, 4.0);
        run(
            &mut p,
            json!([{"op": "move", "item": "clip-1", "track": "main", "index": 0}]),
        );
        assert_eq!(p.main().items[0].id, "clip-1");
        assert_eq!(caption_words(&p)[0], ("w10".into(), 10.0));
        assert_eq!(p.item("text-1").unwrap().start, 15.0);
    }
}
