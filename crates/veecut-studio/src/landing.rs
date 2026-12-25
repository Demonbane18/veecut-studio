//! How an edit lands on the timeline: where each item came from, where time was taken out, and
//! which items an agent changed.
use std::{
    collections::{HashMap, HashSet},
    time::Instant,
};

use eframe::egui::lerp;
use veecut_engine::project::{Item, ItemBody, Project, Track, TrackKind};

/// Differences below this many seconds are rounding.
const SAME: f64 = 0.02;

/// Moves the items of a changed edit from where they were to where they are.
pub(crate) struct Landing {
    pub since: Instant,
    pub seconds: f32,
    /// The start and duration an item is drawn at when the landing begins.
    moved: HashMap<String, (f64, f64)>,
    fresh: HashSet<String>,
    /// Both halves of a clip that was split.
    halves: HashSet<String>,
    pub gone: Vec<Gone>,
    duration: f64,
}

pub(crate) struct Gone {
    pub track: String,
    pub start: f64,
    pub duration: f64,
}

impl Landing {
    /// Where `item` is drawn when the landing is `t` of the way.
    pub fn place(&self, item: &Item, t: f32) -> (f64, f64) {
        let t = f64::from(t);
        self.moved
            .get(&item.id)
            .map_or((item.start, item.duration), |&(start, duration)| {
                (
                    lerp(start..=item.start, t),
                    lerp(duration..=item.duration, t),
                )
            })
    }

    /// Starts `id` from where a drag let it go instead of where it was.
    pub fn begin_at(&mut self, id: String, start: f64, duration: f64) {
        self.moved.insert(id, (start, duration));
    }

    pub fn is_fresh(&self, item: &Item) -> bool {
        self.fresh.contains(&item.id)
    }

    pub fn is_half(&self, item: &Item) -> bool {
        self.halves.contains(&item.id)
    }

    /// The length to fit the window to, so that the ruler moves with the items.
    pub fn duration(&self, end: f64, t: f32) -> f64 {
        lerp(self.duration..=end, f64::from(t))
    }

    fn is_still(&self, duration: f64) -> bool {
        self.moved.is_empty()
            && self.fresh.is_empty()
            && self.halves.is_empty()
            && self.gone.is_empty()
            && (self.duration - duration).abs() < 1e-6
    }
}

/// A place on the main track where `removed` seconds were taken out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Seam {
    pub at: f64,
    pub removed: f64,
}

/// A stretch of the old edit and where the new one plays it.
#[derive(Clone, Copy)]
struct Piece {
    from: f64,
    to: f64,
    start: f64,
    end: f64,
}

/// Maps a time in the old edit to the same moment in the new one.
pub(crate) struct Moments(Vec<Piece>);

impl Moments {
    /// The other way: from a time in the new edit to the same moment in the old one.
    pub fn back(&self) -> Self {
        let turned = self.0.iter().map(|piece| Piece {
            from: piece.start,
            to: piece.end,
            start: piece.from,
            end: piece.to,
        });
        let mut pieces: Vec<_> = turned.collect();
        pieces.sort_by(|a, b| a.from.total_cmp(&b.from));
        Self(pieces)
    }

    pub fn follow(&self, at: f64) -> f64 {
        let Some(last) = self.0.last() else { return at };
        if at >= last.to {
            return last.end + at - last.to;
        }
        self.0
            .iter()
            .find(|piece| at < piece.to)
            .map_or(at, |piece| {
                let part = (at - piece.from).max(0.0) / (piece.to - piece.from).max(1e-9);
                lerp(piece.start..=piece.end, part)
            })
    }
}

pub(crate) struct Diff {
    pub landing: Option<Landing>,
    pub moments: Moments,
    /// Items that differ by more than being moved or cut along with the main track.
    pub changed: HashSet<String>,
    pub seams: Vec<Seam>,
}

impl Diff {
    /// `shown` is where an item of `old` is on screen, which during a landing is not where it is.
    pub fn new(
        old: &Project,
        new: &Project,
        seconds: f32,
        shown: impl Fn(&Item) -> (f64, f64),
    ) -> Self {
        let before: HashMap<&str, &Item> = old
            .tracks
            .iter()
            .flat_map(|track| &track.items)
            .map(|item| (item.id.as_str(), item))
            .collect();
        let after: HashSet<&str> = new
            .tracks
            .iter()
            .flat_map(|track| &track.items)
            .map(|item| item.id.as_str())
            .collect();
        let origin = |track: &Track, item: &Item| {
            before.get(item.id.as_str()).copied().or_else(|| {
                let was = old.tracks.iter().find(|was| was.id == track.id)?;
                was.items.iter().find(|was| continues(was, item))
            })
        };
        let mut landing = Landing {
            since: Instant::now(),
            seconds,
            moved: HashMap::new(),
            fresh: HashSet::new(),
            halves: HashSet::new(),
            gone: Vec::new(),
            duration: old.duration(),
        };
        let (moments, seams, mut changed) = main_track(old, new, &origin);
        let restyled = old.captions != new.captions;
        // How many items each old one became: a cut inside a title leaves two.
        let mut kept: HashMap<&str, usize> = HashMap::new();
        for track in &new.tracks {
            for was in track.items.iter().filter_map(|item| origin(track, item)) {
                *kept.entry(was.id.as_str()).or_default() += 1;
            }
        }
        for track in &new.tracks {
            for item in &track.items {
                let Some(was) = origin(track, item) else {
                    landing.fresh.insert(item.id.clone());
                    changed.insert(item.id.clone());
                    continue;
                };
                let from = piece(was, item);
                let (start, duration) = shown(was);
                let place = match &item.body {
                    ItemBody::Clip(_) => (start + from.from - was.start, item.duration),
                    _ if was.id == item.id => (start, duration),
                    _ => (start + from.from - was.start, item.duration),
                };
                if (place.0 - item.start).abs() > 1e-6 || (place.1 - item.duration).abs() > 1e-6 {
                    landing.moved.insert(item.id.clone(), place);
                } else if was.id != item.id && after.contains(was.id.as_str()) {
                    landing.halves.extend([was.id.clone(), item.id.clone()]);
                }
                // Other tracks follow the main track's cuts; anything else someone did.
                let along = track.kind == TrackKind::Main
                    || was.id != item.id
                    || ((moments.follow(was.start) - item.start).abs() < SAME
                        && (kept[was.id.as_str()] > 1
                            || (moments.follow(was.end()) - item.end()).abs() < SAME));
                if !along || !only_cut(was, item) || (restyled && track.kind == TrackKind::Captions)
                {
                    changed.insert(item.id.clone());
                }
            }
        }
        for track in &old.tracks {
            for item in &track.items {
                if !after.contains(item.id.as_str()) && !kept.contains_key(item.id.as_str()) {
                    let (start, duration) = shown(item);
                    landing.gone.push(Gone {
                        track: track.id.clone(),
                        start,
                        duration,
                    });
                }
            }
        }
        Self {
            landing: (!landing.is_still(new.duration())).then_some(landing),
            moments,
            changed,
            seams,
        }
    }
}

/// What the main track kept, in the new order: the old time of each clip, the cuts between
/// them, and the clips that changed places.
fn main_track<'a>(
    old: &Project,
    new: &Project,
    origin: &impl Fn(&Track, &Item) -> Option<&'a Item>,
) -> (Moments, Vec<Seam>, HashSet<String>) {
    let mut pieces = Vec::with_capacity(new.main().items.len());
    let mut seams = Vec::new();
    let mut swapped = HashSet::new();
    // The end of the last kept stretch, while nothing new came after it.
    let mut last = Some(0.0);
    let mut latest: f64 = 0.0;
    // In a crossfade the clip before goes on under this one.
    let overlap = |item: &Item| item.clip().map_or(0.0, |clip| clip.overlap());
    for item in &new.main().items {
        let Some(was) = origin(new.main(), item) else {
            last = None;
            continue;
        };
        let piece = piece(was, item);
        if piece.from < latest - overlap(was).max(overlap(item)) - SAME {
            swapped.insert(item.id.clone());
        }
        if let Some(end) = last {
            seams.push(Seam {
                at: item.start,
                removed: piece.from - end,
            });
        }
        latest = latest.max(piece.to);
        last = Some(piece.to);
        pieces.push(piece);
    }
    let main_end = |project: &Project| project.main().items.last().map_or(0.0, Item::end);
    if let Some(end) = last.filter(|_| !pieces.is_empty()) {
        seams.push(Seam {
            at: main_end(new),
            removed: main_end(old) - end,
        });
    }
    // Between clips that changed places a gap is not a cut.
    seams.retain(|seam| swapped.is_empty() && seam.removed > SAME);
    pieces.sort_by(|a, b| a.from.total_cmp(&b.from));
    (Moments(pieces), seams, swapped)
}

/// The stretch of `was` that `item` still plays.
fn piece(was: &Item, item: &Item) -> Piece {
    let (from, to) = match (&was.body, &item.body) {
        (ItemBody::Clip(a), ItemBody::Clip(b)) if a.asset == b.asset && a.speed == b.speed => {
            let from = was.start + (b.src_in - a.src_in) / a.speed;
            (from, from + item.duration)
        }
        // Without source time, a new id is the part after a cut.
        _ if was.id != item.id => (was.end() - item.duration, was.end()),
        _ => (was.start, was.end()),
    };
    Piece {
        from,
        to,
        start: item.start,
        end: item.end(),
    }
}

/// Whether `item`, which has a new id, is what a cut left of `was`.
fn continues(was: &Item, item: &Item) -> bool {
    match (&was.body, &item.body) {
        (ItemBody::Clip(a), ItemBody::Clip(b)) => {
            let end = |src_in: f64, item: &Item| src_in + item.duration * a.speed;
            a.asset == b.asset
                && a.speed == b.speed
                && b.src_in >= a.src_in - SAME
                && end(b.src_in, item) <= end(a.src_in, was) + SAME
        }
        (ItemBody::Text(a), ItemBody::Text(b)) => a == b && item.duration <= was.duration,
        (ItemBody::Caption(a), ItemBody::Caption(b)) => {
            let (a, b) = (&a.words, &b.words);
            let tail = a.len().checked_sub(b.len());
            tail.is_some_and(|skip| a[skip..].iter().zip(b).all(|(a, b)| a.text == b.text))
        }
        _ => false,
    }
}

/// `item` is `was` apart from its id, its place and what a cut took off.
fn only_cut(was: &Item, item: &Item) -> bool {
    let source = |item: &Item| item.clip().map(|clip| clip.src_in);
    if (was.duration - item.duration).abs() < 1e-6 && source(was) == source(item) {
        let mut same = was.clone();
        (same.id, same.start, same.duration) = (item.id.clone(), item.start, item.duration);
        return same == *item;
    }
    // A cut also re-times fades, punch-ins and keyframes, so those say nothing here.
    was.effects == item.effects
        && was.blend == item.blend
        && match (&was.body, &item.body) {
            (ItemBody::Clip(a), ItemBody::Clip(b)) => {
                a.asset == b.asset
                    && a.speed == b.speed
                    && (a.volume, a.muted, a.opacity) == (b.volume, b.muted, b.opacity)
                    && (a.fit, a.focus, a.frame) == (b.fit, b.focus, b.frame)
                    && a.grade == b.grade
                    // It can take a transition off or make it shorter, but brings none.
                    && b.transition.as_ref().is_none_or(|new| {
                        a.transition.as_ref().is_some_and(|old| old.kind == new.kind)
                    })
            }
            (ItemBody::Caption(a), ItemBody::Caption(b)) => a
                .words
                .windows(b.words.len().max(1))
                .any(|run| run.iter().zip(&b.words).all(|(a, b)| a.text == b.text)),
            (a, b) => a == b,
        }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{LARGE, ease};
    use veecut_engine::{
        ops::{self, Op},
        project::{Asset, AssetKind, AssetRole, Canvas, Caption, Clip, VideoKind, Word},
    };

    /// Three 4-second main clips of one recording, each with a caption over its middle.
    fn edit() -> Project {
        let mut project = Project::new("Landing", VideoKind::default(), Canvas::vertical());
        project.assets.push(Asset {
            id: "asset-1".into(),
            path: "a.mp4".into(),
            kind: AssetKind::Video,
            role: AssetRole::Source,
            duration: 20.0,
            width: 1080,
            height: 1920,
            fps: 30.0,
            has_audio: true,
        });
        let captions = project
            .tracks
            .iter()
            .position(|track| track.kind == TrackKind::Captions)
            .unwrap();
        for n in 0..3 {
            let start = f64::from(n) * 4.0;
            project.main_mut().items.push(Item::new(
                format!("clip-{n}"),
                start,
                4.0,
                ItemBody::Clip(Clip::new("asset-1", start)),
            ));
            let words = ["one", "two"].map(|text| Word {
                text: format!("{text}{n}"),
                start: if text == "one" { 0.0 } else { 0.5 },
                end: if text == "one" { 0.4 } else { 1.0 },
                emphasis: false,
            });
            project.tracks[captions].items.push(Item::new(
                format!("cap-{n}"),
                start + 1.0,
                1.0,
                ItemBody::Caption(Caption {
                    words: words.into(),
                }),
            ));
        }
        project
    }

    fn after(old: &Project, ops: &[Op]) -> (Project, Diff) {
        let mut new = old.clone();
        ops::apply_all(&mut new, ops).unwrap();
        let diff = Diff::new(old, &new, LARGE, |item| (item.start, item.duration));
        (new, diff)
    }

    #[test]
    fn a_cut_closes_from_where_the_footage_was() {
        let old = edit();
        // One second out of the middle of the second clip.
        let (new, diff) = after(&old, &[Op::CutRange { from: 5.5, to: 6.5 }]);
        let landing = diff.landing.unwrap();
        let ids: Vec<_> = new.main().items.iter().map(|item| &item.id).collect();
        assert_eq!(ids.len(), 4, "the cut left two parts of clip-1");
        let place = |n: usize, ms: f32| {
            let t = ease(ms / 1000.0, LARGE);
            landing.place(&new.main().items[n], t).0
        };
        // The part after the cut and the next clip start a second later and slide up to it.
        for (n, from, to) in [(1, 4.0, 4.0), (2, 6.5, 5.5), (3, 8.0, 7.0)] {
            assert!((place(n, 0.0) - from).abs() < 1e-6, "{n} starts");
            let half = to + (from - to) * 0.125;
            assert!((place(n, 160.0) - half).abs() < 1e-6, "{n} half way");
            assert!((place(n, 320.0) - to).abs() < 1e-6, "{n} ends");
        }
        assert!((landing.duration(new.duration(), 0.0) - 12.0).abs() < 1e-6);
        assert!((landing.duration(new.duration(), 1.0) - 11.0).abs() < 1e-6);
        // It is one seam, and nothing else counts as changed.
        assert_eq!(diff.seams.len(), 1);
        assert!((diff.seams[0].at - 5.5).abs() < 1e-6);
        assert!((diff.seams[0].removed - 1.0).abs() < 1e-6);
        assert!(diff.changed.is_empty(), "{:?}", diff.changed);
        // A moment keeps its footage. One inside the cut goes to the seam.
        for (at, now) in [(2.0, 2.0), (6.0, 5.5), (9.0, 8.0), (13.0, 12.0)] {
            assert!((diff.moments.follow(at) - now).abs() < 1e-6, "{at}");
        }
    }

    #[test]
    fn what_an_agent_changed_is_told_from_what_only_moved() {
        let old = edit();
        let patch = |path: &str, value: serde_json::Value| Op::Set {
            path: path.into(),
            value,
        };
        let captions = old.find("cap-2").unwrap().0;
        let (new, diff) = after(
            &old,
            &[
                Op::Delete {
                    item: "clip-0".into(),
                },
                patch("/tracks/0/items/1/volume", 0.5.into()),
            ],
        );
        // The first clip and its caption are gone, the rest moved up, one clip is quieter.
        assert_eq!(diff.changed, HashSet::from(["clip-2".to_owned()]));
        assert_eq!(
            diff.seams,
            [Seam {
                at: 0.0,
                removed: 4.0
            }]
        );
        let landing = diff.landing.unwrap();
        let gone: Vec<_> = landing.gone.iter().map(|gone| gone.start).collect();
        assert_eq!(gone, [0.0, 1.0]);
        let caption = new.item("cap-2").unwrap();
        assert_eq!(landing.place(caption, 0.0).0, 9.0);
        assert_eq!(landing.place(caption, 1.0).0, 5.0);
        // A caption moved by itself is changed; restyled captions all are.
        let (_, diff) = after(
            &old,
            &[Op::Move {
                item: "cap-2".into(),
                start: Some(10.0),
                track: None,
                index: None,
            }],
        );
        assert_eq!(diff.changed, HashSet::from(["cap-2".to_owned()]));
        let (_, diff) = after(&old, &[patch("/captions/size", 0.09.into())]);
        assert_eq!(diff.changed.len(), old.tracks[captions].items.len());
        assert!(diff.landing.is_none() && diff.seams.is_empty());
        // Clips that change places are marked, and leave no seams.
        let (_, diff) = after(
            &old,
            &[Op::Move {
                item: "clip-2".into(),
                start: None,
                track: None,
                index: Some(0),
            }],
        );
        assert!(diff.seams.is_empty() && !diff.changed.is_empty());
        // A marker or a new name moves nothing.
        let (_, diff) = after(&old, &[patch("/name", "Other".into())]);
        assert!(diff.landing.is_none() && diff.changed.is_empty());
    }

    #[test]
    fn after_a_crossfade_only_what_changed_is_marked() {
        let patch = |id: &str, patch: serde_json::Value| Op::Patch {
            item: id.into(),
            patch,
        };
        let fade = serde_json::json!({ "kind": "crossfade", "duration": 0.5 });
        let title = Op::AddText {
            text: "Space weather".into(),
            start: 5.0,
            duration: 2.0,
            preset: Default::default(),
            position: None,
            style: None,
            anim_in: None,
            anim_out: None,
            track: None,
        };
        // A clip gets longer to go on under the next one. That alone is not what was asked for.
        let both = [
            patch("clip-0", serde_json::json!({ "duration": 4.5 })),
            patch(
                "clip-1",
                serde_json::json!({ "duration": 4.5, "transition": fade, "over_still": false }),
            ),
            patch(
                "clip-2",
                serde_json::json!({ "transition": fade, "over_still": false }),
            ),
        ];
        let (old, diff) = after(&edit(), &both);
        assert_eq!(
            diff.changed,
            HashSet::from(["clip-1".into(), "clip-2".into()])
        );
        let ends = |project: &Project, n: usize| project.main().items[n].end();
        assert!(
            ends(&old, 0) > old.main().items[1].start + 0.4,
            "they overlap"
        );
        let (new, diff) = after(&old, std::slice::from_ref(&title));
        let titles = new.track_of_kind(TrackKind::Text).unwrap();
        let added = new.tracks[titles].items[0].id.clone();
        assert_eq!(diff.changed, HashSet::from([added]));
        assert!(diff.seams.is_empty());
        // Clips that change places are still told apart from ones that overlap.
        let first = Op::Move {
            item: "clip-2".into(),
            start: None,
            track: None,
            index: Some(0),
        };
        assert!(!after(&old, &[first]).1.changed.is_empty());
    }

    #[test]
    fn a_split_keeps_both_halves_in_place_and_names_them() {
        let old = edit();
        let (new, diff) = after(
            &old,
            &[Op::Split {
                at: 6.0,
                track: Some(old.main().id.clone()),
            }],
        );
        let landing = diff.landing.unwrap();
        let halves: Vec<_> = new
            .main()
            .items
            .iter()
            .map(|item| landing.is_half(item))
            .collect();
        assert_eq!(halves, [false, true, true, false]);
        assert!(landing.moved.is_empty() && landing.gone.is_empty());
        assert!(diff.changed.is_empty() && diff.seams.is_empty());
    }

    #[test]
    fn an_edit_during_a_landing_goes_on_from_what_is_on_screen() {
        let old = edit();
        let (middle, first) = after(
            &old,
            &[Op::Delete {
                item: "clip-0".into(),
            }],
        );
        let first = first.landing.unwrap();
        let mut last = middle.clone();
        ops::apply(
            &mut last,
            &Op::Delete {
                item: "clip-1".into(),
            },
        )
        .unwrap();
        let t = ease(0.08, LARGE);
        let on_screen = first.place(middle.item("clip-2").unwrap(), t).0;
        assert!(on_screen > 4.0 && on_screen < 8.0);
        let second = Diff::new(&middle, &last, LARGE, |item| first.place(item, t));
        let landing = second.landing.unwrap();
        let start = landing.place(last.item("clip-2").unwrap(), 0.0).0;
        assert!((start - on_screen).abs() < 1e-9);
    }
}
