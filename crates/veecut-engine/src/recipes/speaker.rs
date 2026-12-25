//! Whom to show: the person who speaks. In one recording with several people the crop goes from one
//! to the other; with several cameras the edit changes to theirs. The mouths tell who it is, also
//! when everybody shares one microphone.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::Result;
use serde_json::json;

use super::{FACE_REACH, edges, face_between, sample};
use crate::analyze::{self, MIN_PIECE, Person, Shot, Watched, same_place};
use crate::generate::Stop;
use crate::ops::{self, Op};
use crate::project::{
    Backdrop, Camera, Canvas, Clip, FaceSample, Fit, Item, Point, Project, Rect, Turn, Zoom,
};
use crate::transcript::TranscriptWord;

/// How soft the picture gets that fills the sides, 0 to 1.
pub(crate) const SOFT: f32 = 0.6;

/// Looks through a recording for people. The presenter of the sample recording is drawn, and no
/// network sees a face in a drawing.
pub(crate) fn look(source: &Path, range: (f64, f64), stop: &Stop) -> Result<Watched> {
    match sample::face_track(source, range) {
        Some(faces) => Ok(Watched {
            shots: vec![Shot {
                from: range.0,
                to: range.1,
                people: vec![Person {
                    faces,
                    mouth: Vec::new(),
                }],
            }],
        }),
        None => analyze::watch(source, range, stop),
    }
}

/// How much one mouth moves: seconds and motion, and how much it does while its owner speaks.
struct Mouth {
    moves: Vec<(f64, f32)>,
    speaking: f32,
}

impl Mouth {
    /// From motion in order of time.
    fn new(moves: Vec<(f64, f32)>) -> Self {
        /// Nobody speaks with less.
        const LEAST: f32 = 0.08;
        let mut parts: Vec<f32> = moves
            .chunk_by(|a, b| (a.0 / 2.0).floor() == (b.0 / 2.0).floor())
            .filter(|two_seconds| two_seconds.len() >= 8)
            .map(mean)
            .collect();
        parts.sort_by(f32::total_cmp);
        let high = parts.get(parts.len() * 9 / 10).copied().unwrap_or(LEAST);
        Mouth {
            moves,
            speaking: high.max(LEAST),
        }
    }

    /// Motion during `spans`, 1 for somebody who speaks, and the seconds it was seen.
    fn during(&self, spans: &[(f64, f64)]) -> (f32, f64) {
        let mut seen = Vec::new();
        for &(from, to) in spans {
            let first = self.moves.partition_point(|m| m.0 < from);
            let past = self.moves.partition_point(|m| m.0 <= to);
            seen.extend_from_slice(&self.moves[first..past.max(first)]);
        }
        match seen.is_empty() {
            true => (0.0, 0.0),
            false => (mean(&seen) / self.speaking, seen.len() as f64 / 10.0),
        }
    }
}

fn mean(moves: &[(f64, f32)]) -> f32 {
    moves.iter().map(|m| m.1).sum::<f32>() / moves.len().max(1) as f32
}

/// Somebody who only listens all along never shows how much they move when they speak. It is not far
/// less than for the others.
fn compared(mut mouths: Vec<Mouth>) -> Vec<Mouth> {
    let most = mouths.iter().map(|m| m.speaking).fold(0.0, f32::max);
    for mouth in &mut mouths {
        mouth.speaking = mouth.speaking.max(0.5 * most);
    }
    mouths
}

/// The moments the picture may change to somebody else: a sentence ends, or a pause. The change
/// comes just before the next word, and never inside one.
fn moments(words: &[TranscriptWord]) -> Vec<f64> {
    let ends = |word: &TranscriptWord| word.text.trim_end().ends_with(['.', '?', '!', '…']);
    words
        .windows(2)
        .filter(|w| ends(&w[0]) || w[1].start - w[0].end >= 0.3)
        .map(|w| (w[1].start - 0.12).max(w[0].end.min(w[1].start)))
        .collect()
}

/// Who speaks between `from` and `to`, by the number of their mouth: stretches from one end to the
/// other. `None` where nobody seen seems to, or it could be either.
fn who(
    words: &[TranscriptWord],
    (from, to): (f64, f64),
    mouths: &[Mouth],
) -> Vec<(f64, f64, Option<usize>)> {
    /// What a change has to be worth, in seconds of being sure.
    const CHANGE: f64 = 0.45;
    /// Under this share of how much somebody speaking moves their mouth, nobody seen speaks.
    const SILENT: f64 = 0.6;
    /// And under this one it says nothing for a person that the others move theirs even less.
    const LITTLE: f64 = 0.4;
    /// How sure it has to be of a person over their whole stretch.
    const SURE: f64 = 0.1;
    /// Showing everybody for less than this is a flicker.
    const SHORT: f64 = 3.0;
    let mut edges = vec![from];
    edges.extend(
        moments(words)
            .into_iter()
            .filter(|&t| t > from + 0.2 && t < to - 0.2),
    );
    edges.push(to);
    let nobody = mouths.len();
    // For each part between two moments: how much speaks for each person, and for nobody.
    let mut parts: Vec<(Vec<f64>, f64)> = Vec::new();
    for part in edges.windows(2) {
        let near = words
            .iter()
            .filter(|w| w.end > part[0] && w.start < part[1])
            .map(|w| ((w.start - 0.05).max(part[0]), (w.end + 0.05).min(part[1])));
        let said: Vec<(f64, f64)> = match words.is_empty() {
            true => vec![(part[0], part[1])],
            false => near.collect(),
        };
        let moved: Vec<(f32, f64)> = mouths.iter().map(|m| m.during(&said)).collect();
        let secs = moved.iter().map(|m| m.1).fold(0.0, f64::max);
        let all: f64 = moved.iter().map(|m| f64::from(m.0)).sum();
        let others = mouths.len().saturating_sub(1).max(1) as f64;
        let mut worth: Vec<f64> = moved
            .iter()
            .map(|&(own, _)| {
                let own = f64::from(own);
                secs * (own - (all - own) / others).min(own - LITTLE)
            })
            .collect();
        let most = moved.iter().map(|m| f64::from(m.0)).fold(0.0, f64::max);
        worth.push(secs * (SILENT - most));
        parts.push((worth, secs));
    }
    // The best row of answers, when each change costs something.
    let mut total = parts[0].0.clone();
    let mut came_from = Vec::new();
    for (worth, _) in &parts[1..] {
        let best = (0..=nobody)
            .max_by(|&a, &b| total[a].total_cmp(&total[b]))
            .expect("at least nobody");
        let from: Vec<usize> = (0..=nobody)
            .map(|k| {
                if total[k] >= total[best] - CHANGE {
                    k
                } else {
                    best
                }
            })
            .collect();
        total = (0..=nobody)
            .map(|k| total[k].max(total[best] - CHANGE) + worth[k])
            .collect();
        came_from.push(from);
    }
    let mut now = (0..=nobody)
        .max_by(|&a, &b| total[a].total_cmp(&total[b]))
        .expect("at least nobody");
    let mut answers = vec![now];
    for from in came_from.iter().rev() {
        now = from[now];
        answers.push(now);
    }
    answers.reverse();
    let mut found: Vec<(f64, f64, usize, f64, f64)> = Vec::new();
    for ((part, (worth, secs)), &answer) in edges.windows(2).zip(&parts).zip(&answers) {
        match found.last_mut().filter(|last| last.2 == answer) {
            Some(last) => {
                last.1 = part[1];
                last.3 += worth[answer];
                last.4 += secs;
            }
            None => found.push((part[0], part[1], answer, worth[answer], *secs)),
        }
    }
    let sure = |&(from, to, who, worth, secs): &(f64, f64, usize, f64, f64)| {
        let known = who != nobody && worth >= SURE * secs.max(0.1);
        (from, to, known.then_some(who))
    };
    let mut said: Vec<(f64, f64, Option<usize>)> = found.iter().map(sure).collect();
    // A word or two nobody can place goes with what is said before or after it.
    let unclear = |part: &(f64, f64, Option<usize>)| part.2.is_none() && part.1 - part.0 < SHORT;
    while let Some(i) = said.iter().position(unclear).filter(|_| said.len() > 1) {
        let part = said.remove(i);
        let long = |at: usize| said.get(at).map_or(0.0, |near| near.1 - near.0);
        match i.checked_sub(1).filter(|&before| long(before) >= long(i)) {
            Some(before) => said[before].1 = part.1,
            None => said[i].0 = part.0,
        }
    }
    said.dedup_by(|next, last| {
        let same = next.2 == last.2;
        if same {
            last.1 = next.1;
        }
        same
    });
    said
}

/// The largest face at each moment, and of several people the one who speaks. Everybody where that
/// is not clear, since all of them show then.
fn speaker_faces(seen: &Watched, turns: &[Turn]) -> Vec<FaceSample> {
    let people = seen.shots.iter().flat_map(|shot| &shot.people);
    let mut at: BTreeMap<i64, Vec<FaceSample>> = BTreeMap::new();
    let moment = |face: &FaceSample| (face.t * 100.0).round() as i64;
    for face in people.flat_map(|p| &p.faces) {
        at.entry(moment(face)).or_default().push(*face);
    }
    let mut faces = Vec::new();
    for largest in seen.largest() {
        let turn = turns
            .iter()
            .find(|t| t.from <= largest.t && largest.t < t.to);
        let all = &at[&moment(&largest)];
        match turn.map(|turn| turn.face) {
            None => faces.push(largest),
            Some(None) => faces.extend(all),
            Some(Some(speaker)) => {
                let away = |f: &FaceSample| {
                    f32::hypot(f.x + f.w / 2.0 - speaker.x, f.y + f.h / 2.0 - speaker.y)
                };
                faces.extend(all.iter().min_by(|a, b| away(a).total_cmp(&away(b))));
            }
        }
    }
    faces
}

fn middle(place: Rect) -> Point {
    Point::new(place.x + place.w / 2.0, place.y + place.h / 2.0)
}

/// Whom to show when in one recording. Empty when it is the same person in the same place from
/// one end to the other.
fn turns(seen: &Watched, words: &[TranscriptWord]) -> Vec<Turn> {
    // Somebody who is seen again in the same place is the same person, so that one who only
    // listens in a short shot is not taken for a speaker.
    let mut known: Vec<(Rect, Vec<(f64, f32)>)> = Vec::new();
    let shots: Vec<Vec<(Rect, usize)>> = seen
        .shots
        .iter()
        .map(|shot| {
            let mut people: Vec<(Rect, usize)> = Vec::new();
            for person in shot.shown() {
                let place = person.place();
                let taken = |i: usize| people.iter().any(|p| p.1 == i);
                let before = (known.iter())
                    .enumerate()
                    .position(|(i, other)| same_place(place, other.0) && !taken(i));
                let i = before.unwrap_or_else(|| {
                    known.push((place, Vec::new()));
                    known.len() - 1
                });
                known[i].1.extend_from_slice(&person.mouth);
                people.push((place, i));
            }
            people
        })
        .collect();
    let mouths: Vec<Mouth> = known
        .into_iter()
        .map(|(_, moves)| Mouth::new(moves))
        .collect();
    // Each turn with the place of its face.
    let mut found: Vec<(Turn, Option<Rect>)> = Vec::new();
    for (shot, people) in seen.shots.iter().zip(&shots) {
        let range = (shot.from, shot.to);
        let said = match people.as_slice() {
            // Nobody there: a slide, or something else to look at.
            [] => continue,
            [(place, _)] => vec![(range.0, range.1, Some(*place))],
            several => {
                let theirs: Vec<Mouth> = several
                    .iter()
                    .map(|&(_, i)| Mouth {
                        moves: mouths[i].moves.clone(),
                        speaking: mouths[i].speaking,
                    })
                    .collect();
                let turns = who(words, range, &compared(theirs)).into_iter();
                turns
                    .map(|(from, to, who)| (from, to, who.map(|i| several[i].0)))
                    .collect()
            }
        };
        for (i, (from, to, place)) in said.into_iter().enumerate() {
            let last = found.last_mut();
            let goes_on = last.filter(|(turn, before)| {
                (turn.to - from).abs() < 1e-6
                    && match (before, place) {
                        (Some(a), Some(b)) => same_place(*a, b),
                        (None, None) => i > 0,
                        _ => false,
                    }
            });
            match goes_on {
                Some((turn, _)) => turn.to = to,
                None => {
                    let face = place.map(middle);
                    let cut = i == 0 && !found.is_empty();
                    found.push((
                        Turn {
                            from,
                            to,
                            face,
                            cut,
                        },
                        place,
                    ));
                }
            }
        }
    }
    if found.len() < 2 && found.iter().all(|(turn, _)| turn.face.is_some()) {
        return Vec::new();
    }
    found.into_iter().map(|(turn, _)| turn).collect()
}

/// `turns` with the changes of the recording's own camera to the frame, or the next shot flashes
/// up in the crop of the one before.
fn to_the_frame(source: &Path, seen: &Watched, turns: &mut [Turn]) {
    let shots = seen.cuts();
    let cuts: Vec<f64> = (turns.iter().map(|turn| turn.from))
        .filter(|from| shots.contains(from))
        .collect();
    let exact = edges::exact(source, &cuts);
    for turn in turns {
        for time in [&mut turn.from, &mut turn.to] {
            if let Some(i) = cuts.iter().position(|cut| cut == time) {
                *time = exact[i];
            }
        }
    }
}

/// Notes in the project whom `asset` shows when, for the crop, the captions and later requests.
pub(crate) fn note(
    project: &mut Project,
    asset: &str,
    faces: Vec<FaceSample>,
    camera: Camera,
) -> Result<()> {
    let mut all = project.faces.clone();
    all.insert(asset.to_string(), faces);
    let mut cameras = project.cameras.clone();
    if camera != Camera::default() || cameras.contains_key(asset) {
        cameras.insert(asset.to_string(), camera);
    }
    let set = |path: &str, value| Op::Set {
        path: path.into(),
        value,
    };
    let ops = [set("/faces", json!(all)), set("/cameras", json!(cameras))];
    ops::apply_all(project, &ops)?;
    Ok(())
}

/// [`note`] for `range` of one recording by itself: the face to follow, and whose it is when.
pub(crate) fn note_people(
    project: &mut Project,
    asset: &str,
    source: &Path,
    seen: &Watched,
    words: &[TranscriptWord],
    range: (f64, f64),
) -> Result<()> {
    // One of several cameras: who speaks when was told by all of them.
    let several = project.cameras.get(asset);
    if let Some(camera) = several.filter(|camera| camera.offset.is_some()).cloned() {
        let mut faces = seen.largest();
        faces.retain(|face| range.0 <= face.t && face.t <= range.1);
        return note(project, asset, faces, camera);
    }
    let mut turns = turns(seen, words);
    let mut faces = speaker_faces(seen, &turns);
    turns.retain(|turn| turn.from < range.1 && turn.to > range.0);
    faces.retain(|face| range.0 <= face.t && face.t <= range.1);
    to_the_frame(source, seen, &mut turns);
    let camera = Camera {
        offset: None,
        turns,
    };
    note(project, asset, faces, camera)
}

impl Camera {
    /// Whom this recording shows at `t`, unless it is one of several cameras.
    pub(crate) fn turn(&self, t: f64) -> Option<&Turn> {
        let turns = self.turns.iter().filter(|_| self.offset.is_none());
        turns.into_iter().find(|turn| turn.from <= t && t < turn.to)
    }
}

/// Whether the canvas cuts off a good part of what this recording shows.
pub(crate) fn cropped(project: &Project, asset: &str) -> bool {
    let shape = |w: u32, h: u32| w as f32 / h.max(1) as f32;
    let canvas = shape(project.canvas.width, project.canvas.height);
    project
        .asset(asset)
        .is_some_and(|asset| asset.height > 0 && shape(asset.width, asset.height) > 1.1 * canvas)
}

/// Whether VeeCut made this zoom of `clip`: it jumps in at the face, by an amount that the strength
/// of the zooms gives, or by the part of it that was left for a caption.
pub(crate) fn punched(project: &Project, clip: &Clip, zoom: &Zoom) -> bool {
    let scale = super::Camera::for_kind(project.kind).scale;
    let amount = |strength: f32, left: f32| 1.0 + (scale - 1.0) * strength * left;
    let usual = [0.55, 1.0, 1.6].into_iter().any(|strength| {
        let near = |left: f32| (zoom.scale - amount(strength, left)).abs() < 0.002;
        [1.0, 0.5, 0.25, 0.0].into_iter().any(near)
    });
    // VeeCut aims its own wherever it sees a face.
    let from = clip.src_in + zoom.at * clip.speed;
    let to = from + zoom.duration * clip.speed;
    let near = |face: &FaceSample| from - FACE_REACH <= face.t && face.t <= to + FACE_REACH;
    let faces = project.faces.get(&clip.asset);
    let face = faces.is_some_and(|faces| faces.iter().any(near));
    usual && zoom.ease == 0.0 && (zoom.focus.is_some() || !face)
}

/// The main clips somebody aimed at something else than the face VeeCut goes to.
pub(crate) fn aimed_by_hand(project: &Project) -> Vec<String> {
    let by_hand = |item: &&Item| {
        let Some((clip, aim)) = item.clip().and_then(|clip| Some((clip, clip.focus?))) else {
            return false;
        };
        let faces = project
            .faces
            .get(&clip.asset)
            .map_or(&[][..], Vec::as_slice);
        if faces.is_empty() {
            return false;
        }
        let (from, to) = (clip.src_in, clip.src_out(item.duration));
        // A caption that needs room moves the picture up or down a little.
        let there = |face: Point| (face.x - aim.x).abs() < 0.06 && (face.y - aim.y).abs() < 0.15;
        let turns = project
            .cameras
            .get(&clip.asset)
            .map_or(&[][..], |c| &c.turns);
        let speaker = turns.iter().filter(|turn| turn.from < to && turn.to > from);
        let mut known = [analyze::focus(faces), face_between(faces, from, to)]
            .into_iter()
            .chain(speaker.map(|turn| turn.face))
            .flatten();
        // One person who walks about was somewhere else in another part of the clip.
        let near = |face: &&FaceSample| from - FACE_REACH <= face.t && face.t <= to + FACE_REACH;
        let walked = || {
            let middle =
                |face: &FaceSample| Point::new(face.x + face.w / 2.0, face.y + face.h / 2.0);
            // Of several people the faces are the speaker's, where it is clear who speaks.
            let sure = |face: &&FaceSample| {
                let mut turns = turns.iter();
                from <= face.t
                    && face.t <= to
                    && turns.any(|t| t.face.is_some() && t.from <= face.t && face.t < t.to)
            };
            let near = |face: &&FaceSample| near(face) && (turns.is_empty() || sure(face));
            faces.iter().filter(near).any(|face| there(middle(face)))
        };
        !known.any(there) && !walked()
    };
    let items = project.main().items.iter().filter(by_hand);
    items.map(|item| item.id.clone()).collect()
}

/// Cuts the clips where another person speaks or the recording's camera changes, so that each part
/// can be aimed at its own face. Where VeeCut cannot tell who speaks the whole picture shows,
/// between soft sides. Clips that show whole already and those in `by_hand` stay as they are.
/// Returns when it could not tell, in timeline seconds.
pub(crate) fn follow(project: &mut Project, by_hand: &[String]) -> Result<Vec<(f64, f64)>> {
    let mut cuts = Vec::new();
    let follows = |project: &Project, item: &Item| {
        let covers = |clip: &Clip| clip.fit == Fit::Cover && cropped(project, &clip.asset);
        !by_hand.contains(&item.id) && item.clip().is_some_and(covers)
    };
    for item in &project.main().items {
        let Some(clip) = item.clip().filter(|_| follows(project, item)) else {
            continue;
        };
        let Some(camera) = project.cameras.get(&clip.asset) else {
            continue;
        };
        for turn in camera.turns.iter().filter(|_| camera.offset.is_none()) {
            let at = item.start + (turn.from - clip.src_in) / clip.speed;
            // Next to a cut the crop changes with the cut, unless there is another shot to see.
            let least = if turn.cut { 0.02 } else { MIN_PIECE };
            if at - item.start >= least && item.end() - at >= least {
                cuts.push(Op::Split {
                    at,
                    track: Some("main".into()),
                });
            }
        }
    }
    ops::apply_all(project, &cuts)?;
    let (mut ops, mut unsure) = (Vec::new(), Vec::<(f64, f64)>::new());
    for item in &project.main().items {
        let Some(clip) = item.clip().filter(|_| follows(project, item)) else {
            continue;
        };
        let middle = clip.src_in + item.duration * clip.speed / 2.0;
        let camera = project.cameras.get(&clip.asset);
        let Some(turn) = camera.and_then(|camera| camera.turn(middle)) else {
            continue;
        };
        let patch = match turn.face {
            Some(face) => json!({ "focus": face }),
            None => {
                match unsure.last_mut() {
                    Some((_, end)) if item.start - *end < 0.01 => *end = item.end(),
                    _ => unsure.push((item.start, item.end())),
                }
                let own = clip
                    .zooms
                    .iter()
                    .filter(|zoom| !punched(project, clip, zoom));
                json!({ "fit": Fit::Contain, "zooms": own.collect::<Vec<_>>() })
            }
        };
        ops.push(Op::Patch {
            item: item.id.clone(),
            patch,
        });
    }
    if !unsure.is_empty() && project.canvas.backdrop.is_none() {
        ops.push(Op::Set {
            path: "/canvas".into(),
            value: json!(Canvas {
                backdrop: Some(Backdrop::Blur { amount: SOFT }),
                ..project.canvas.clone()
            }),
        });
    }
    ops::apply_all(project, &ops)?;
    Ok(unsure)
}

/// What to tell about the stretches [`follow`] could not tell a speaker in.
pub(crate) fn unsure_note(unsure: &[(f64, f64)]) -> Option<String> {
    let (from, _) = unsure.first()?;
    let more = match unsure.len() {
        1 => String::new(),
        2 => " and once more".into(),
        n => format!(" and {} more times", n - 1),
    };
    Some(format!(
        "VeeCut could not tell who speaks at {}{more}, so everybody shows there. Crop to one person if you like.",
        super::clock(*from)
    ))
}

/// One camera of several that recorded the same talk.
pub(crate) struct Angle<'a> {
    pub seen: &'a Watched,
    /// Add it to a second of the talk for the same moment of this recording.
    pub offset: f64,
}

/// When the person of each camera speaks, in seconds of the talk.
pub(crate) struct Speakers {
    pub turns: Vec<(f64, f64, Option<usize>)>,
    /// A camera that shows several people.
    pub wide: Option<usize>,
}

/// Who speaks, by the mouths. `None` when the pictures tell it for too little of the talk.
pub(crate) fn speakers(
    angles: &[Angle],
    words: &[TranscriptWord],
    length: f64,
) -> Option<Speakers> {
    let mut mouths: Vec<(usize, Mouth)> = Vec::new();
    let mut wide = None;
    for (k, angle) in angles.iter().enumerate() {
        let mut moves = Vec::new();
        let (mut seen, mut together) = (0.0, 0.0);
        for shot in &angle.seen.shots {
            // Half a face at the edge belongs to the person beside the one this camera is for.
            let inside = |p: &&Person| {
                let place = p.place();
                place.x > 0.01 && place.x + place.w < 0.99
            };
            let people: Vec<&Person> = shot.shown().into_iter().filter(inside).collect();
            let size = |p: &Person| p.place().w * p.place().h;
            let Some(main) = people.iter().max_by(|a, b| size(a).total_cmp(&size(b))) else {
                continue;
            };
            let long = shot.to - shot.from;
            seen += long;
            let beside = |p: &&&Person| p.place().h >= 0.6 * main.place().h;
            if people.iter().filter(beside).count() > 1 {
                together += long;
            }
            moves.extend(main.mouth.iter().map(|&(t, m)| (t - angle.offset, m)));
        }
        if together > 0.5 * seen {
            wide = wide.or(Some(k));
        } else if seen > 0.3 * length {
            mouths.push((k, Mouth::new(moves)));
        }
    }
    if mouths.len() < 2 {
        return None;
    }
    let (cameras, mouths): (Vec<usize>, Vec<Mouth>) = mouths.into_iter().unzip();
    let turns: Vec<_> = who(words, (0.0, length), &compared(mouths))
        .into_iter()
        .map(|(from, to, who)| (from, to, who.map(|i| cameras[i])))
        .collect();
    let known = turns.iter().filter(|t| t.2.is_some());
    let known: f64 = known.map(|t| t.1 - t.0).sum();
    (known >= 0.3 * length).then_some(Speakers { turns, wide })
}

/// The least a camera stays on, in seconds.
const LEAST: f64 = 3.0;
/// The longest it stays on somebody who does not speak.
const MOST: f64 = 20.0;

impl Speakers {
    /// Which camera is on from when. While nobody in the pictures speaks, as when somebody behind
    /// the camera asks something, the one who listens shows, and then the one who answers.
    pub fn shots(&self, words: &[TranscriptWord], cameras: usize) -> Vec<(f64, usize)> {
        let mut shots: Vec<(f64, usize)> = Vec::new();
        for (i, &(from, to, who)) in self.turns.iter().enumerate() {
            let before = shots.last().map(|shot| shot.1);
            let after = self.turns[i + 1..].iter().find_map(|turn| turn.2);
            let next = who.or(after).or(before).unwrap_or(0);
            if who.is_some() || to - from < LEAST {
                shots.push((from, next));
                continue;
            }
            let other = (0..cameras).find(|k| *k != next).unwrap_or(next);
            let long = to - from > MOST;
            shots.push(match (self.wide, before) {
                (Some(wide), _) => (from, wide),
                (None, Some(before)) if before != next && long => (from, before),
                (None, Some(before)) if before == next => (from, other),
                _ => (from, next),
            });
            // Nobody watches somebody listen for longer than that.
            let half = nearest(&moments(words), (from + to) / 2.0);
            shots.extend(half.filter(|_| long).map(|half| (half, next)));
        }
        steadied(shots)
    }
}

fn nearest(moments: &[f64], to: f64) -> Option<f64> {
    let away = |t: &f64| (t - to).abs();
    (moments.iter().copied()).min_by(|a, b| away(a).total_cmp(&away(b)))
}

/// `shots` without those too short to see, and without changes to the camera that is on already.
fn steadied(shots: Vec<(f64, usize)>) -> Vec<(f64, usize)> {
    let mut kept: Vec<(f64, usize)> = Vec::new();
    for (at, camera) in shots {
        // One that was on for a moment only was not worth the change.
        while kept.len() > 1 && kept.last().is_some_and(|last| at - last.0 < LEAST) {
            kept.pop();
        }
        match kept.last_mut() {
            Some(last) if at - last.0 < LEAST => last.1 = camera,
            Some(last) if last.1 == camera => {}
            _ => kept.push((at, camera)),
        }
    }
    kept
}

/// The cameras in turns, for when nobody can tell who speaks: a change where a sentence ends after
/// about `every` seconds, none sooner than [`LEAST`] and none inside a word.
pub(crate) fn in_turns(
    words: &[TranscriptWord],
    (from, to): (f64, f64),
    every: f64,
    cameras: usize,
    first: usize,
) -> Vec<(f64, usize)> {
    let every = every.max(LEAST);
    let ends = moments(words);
    let gaps = words.windows(2).map(|w| w[1].start.max(w[0].end));
    let gaps: Vec<f64> = gaps.collect();
    let mut shots = vec![(from, first)];
    loop {
        let (start, camera) = *shots.last().expect("one is on");
        let wanted = start + every;
        if wanted + LEAST > to {
            return shots;
        }
        let within = |range: f64| {
            move |t: &f64| *t >= start + LEAST && *t < to - LEAST && (t - wanted).abs() <= range
        };
        // A sentence end nearby, else any gap between two words.
        let slack = (every * 0.5).clamp(1.5, 6.0);
        let near = |all: &[f64], range: f64| {
            let all: Vec<f64> = all.iter().copied().filter(within(range)).collect();
            nearest(&all, wanted)
        };
        let next = near(&ends, slack).or_else(|| near(&gaps, slack * 2.0));
        shots.push((next.unwrap_or(wanted), (camera + 1) % cameras));
    }
}

/// The parts of `keep` during which a camera was recording. `on` is when each of them was, in
/// seconds of the talk.
pub(crate) fn filmed(keep: &[(f64, f64)], on: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let mut all: Vec<(f64, f64)> = on.to_vec();
    all.sort_by(|a, b| a.0.total_cmp(&b.0));
    all.dedup_by(|next, last| {
        let joins = next.0 <= last.1;
        if joins {
            last.1 = last.1.max(next.1);
        }
        joins
    });
    let shared = |&(from, to): &(f64, f64)| {
        let parts = all.iter().map(move |on| (from.max(on.0), to.min(on.1)));
        parts.filter(|(from, to)| to - from > 0.1)
    };
    keep.iter().flat_map(shared).collect()
}

/// `shots` (from, to, camera) of a talk, with each camera only while it was recording (`on`, as for
/// [`filmed`]). The change to it or away from it comes where a sentence ends, if one does nearby.
pub(crate) fn recorded(
    shots: Vec<(f64, f64, usize)>,
    on: &[(f64, f64)],
    words: &[TranscriptWord],
) -> Vec<(f64, f64, usize)> {
    /// How far a change moves to the end of a sentence.
    const REACH: f64 = 6.0;
    let ends = moments(words);
    let mut all: Vec<(f64, f64, usize)> = Vec::new();
    for (from, to, wanted) in shots {
        let (mut at, mut gone) = (from, None);
        while to - at > 1e-6 {
            let left = |k: usize| on[k].1.min(to) - at;
            let films = |k: &usize| on[*k].0 <= at + 0.001 && left(*k) > 0.001;
            let shows = |k: &usize| films(k) && gone != Some(*k) && left(*k) >= LEAST.min(to - at);
            let before = all.last().map(|shot| shot.2);
            let longest = (0..on.len()).filter(films);
            let longest = longest.max_by(|&a, &b| on[a].1.total_cmp(&on[b].1));
            let shown = [Some(wanted), before].into_iter().flatten().find(shows);
            let Some(camera) = shown.or(longest) else {
                break;
            };
            let stops = on[camera].1;
            // It waits for the one that is wanted, or it stops.
            let begins = on[wanted].0;
            let waits = camera != wanted && at + 0.001 < begins && begins < stops.min(to);
            let mut until = if waits { begins } else { stops.min(to) };
            if until < to - 1e-6 {
                let reach = match waits {
                    true => (until, (until + REACH).min(stops)),
                    false => (until - REACH, until),
                };
                let near = ends.iter().copied().filter(|&end| {
                    (reach.0..=reach.1).contains(&end)
                        && end - at >= MIN_PIECE
                        && to - end >= MIN_PIECE
                });
                until = nearest(&near.collect::<Vec<_>>(), until).unwrap_or(until);
                if !waits {
                    gone = Some(camera);
                }
            }
            match all.last_mut() {
                Some(last) if last.2 == camera && (last.1 - at).abs() < 1e-6 => last.1 = until,
                _ => all.push((at, until, camera)),
            }
            at = until;
        }
    }
    // One that is on for a moment only, as it began or stopped then, is not worth two changes.
    let mut first = 0;
    while first < all.len() {
        let camera = all[first].2;
        let on_for = all[first..].iter().take_while(|shot| shot.2 == camera);
        let (many, long) = on_for.fold((0, 0.0), |(n, long), s| (n + 1, long + s.1 - s.0));
        let (from, to) = (all[first].0, all[first + many - 1].1);
        let limit = |t: f64| from - REACH < t && t < to + REACH;
        let limited = limit(on[camera].0) || limit(on[camera].1);
        let before = first.checked_sub(1).map(|i| all[i].2);
        let goes_on = before.filter(|&k| on[k].0 <= from && to <= on[k].1);
        if let Some(before) = goes_on.filter(|_| limited && long < LEAST) {
            for shot in &mut all[first..first + many] {
                shot.2 = before;
            }
        }
        first += many;
    }
    all
}

/// How often the cameras take turns when VeeCut cannot tell who speaks, in seconds.
pub(crate) const RHYTHM: f64 = 10.0;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{Asset, AssetKind, AssetRole};

    /// Sentences of 2 s with three words each, and half a second between them.
    fn sentences(n: usize) -> Vec<TranscriptWord> {
        let word = |i: usize, k: usize| TranscriptWord {
            text: ["one", "two", "three."][k].into(),
            start: i as f64 * 2.5 + k as f64 * 0.7,
            end: i as f64 * 2.5 + k as f64 * 0.7 + 0.6,
            confidence: None,
        };
        (0..n)
            .flat_map(|i| (0..3).map(move |k| word(i, k)))
            .collect()
    }

    /// Ten times a second how much a mouth moves: a lot in the sentences of `speaks`, a little
    /// else.
    fn moves(n: usize, speaks: impl Fn(usize) -> bool) -> Vec<(f64, f32)> {
        let at = |i: usize| i as f64 / 10.0;
        let much = |i: usize| match speaks((at(i) / 2.5) as usize) {
            true => 0.2 + 0.05 * (i % 3) as f32,
            false => 0.04 + 0.01 * (i % 4) as f32,
        };
        (0..n * 25).map(|i| (at(i), much(i))).collect()
    }

    fn person(x: f32, seconds: usize, mouth: Vec<(f64, f32)>) -> Person {
        let faces = (0..=seconds * 2).map(|i| FaceSample {
            t: i as f64 / 2.0,
            x,
            y: 0.2,
            w: 0.1,
            h: 0.2,
        });
        Person {
            faces: faces.collect(),
            mouth,
        }
    }

    fn talk(people: Vec<Person>) -> Watched {
        let shot = Shot {
            from: 0.0,
            to: 25.0,
            people,
        };
        Watched { shots: vec![shot] }
    }

    fn project(turns: Vec<Turn>) -> Project {
        let mut p = Project::new("two", crate::project::VideoKind::Clips, Canvas::vertical());
        p.assets.push(Asset {
            id: "a".into(),
            path: "a.mp4".into(),
            kind: AssetKind::Video,
            role: AssetRole::Source,
            duration: 25.0,
            width: 1280,
            height: 720,
            fps: 30.0,
            has_audio: true,
        });
        super::super::lay_main(&mut p, "a", &[(1.0, 9.0), (10.0, 25.0)]).unwrap();
        p.cameras.insert(
            "a".into(),
            Camera {
                offset: None,
                turns,
            },
        );
        p
    }

    #[test]
    fn the_one_whose_mouth_moves_speaks_and_the_change_waits_for_a_sentence_end() {
        let words = sentences(10);
        let left = person(0.1, 25, moves(10, |s| s < 4 || s == 9));
        let right = person(0.7, 25, moves(10, |s| (4..9).contains(&s)));
        let turns = turns(&talk(vec![left, right]), &words);
        let faces: Vec<f32> = turns.iter().map(|t| t.face.unwrap().x).collect();
        assert_eq!(faces, [0.15, 0.75, 0.15], "{turns:?}");
        for (turn, sentence) in turns[1..].iter().zip([4.0, 9.0]) {
            let begins = sentence * 2.5;
            assert!((begins - 0.4..=begins).contains(&turn.from), "{turns:?}");
        }
    }

    #[test]
    fn nobody_is_named_when_it_could_be_either_or_neither() {
        let words = sentences(10);
        let both = |speaks: fn(usize) -> bool| {
            let people = [0.1, 0.7].map(|x| person(x, 25, moves(10, speaks)));
            turns(&talk(people.into()), &words)
        };
        for turns in [both(|_| true), both(|_| false)] {
            assert!(turns.iter().all(|turn| turn.face.is_none()), "{turns:?}");
            assert!(!turns.is_empty());
        }
        // A nod in between does not make the picture flicker to everybody and back.
        let nod = [0.1, 0.7].map(|x| person(x, 25, moves(10, |s| x < 0.5 && s != 4)));
        let turns_of_nod = turns(&talk(nod.into()), &words);
        assert_eq!(turns_of_nod, [], "the left one all along");
        // One person by themselves needs no turns, silent or not.
        let alone = talk(vec![person(0.4, 25, moves(10, |_| false))]);
        assert_eq!(turns(&alone, &words), []);
    }

    #[test]
    fn a_crop_goes_to_the_speaker_and_shows_everybody_when_that_is_not_clear() {
        let turn = |from, to, x: Option<f32>| Turn {
            from,
            to,
            face: x.map(|x| Point::new(x, 0.3)),
            cut: false,
        };
        let mut p = project(vec![
            turn(0.0, 5.0, Some(0.15)),
            turn(5.0, 15.0, Some(0.75)),
            turn(15.0, 20.0, None),
            turn(20.0, 25.0, Some(0.15)),
        ]);
        let length = p.duration();
        let unsure = follow(&mut p, &[]).unwrap();
        let shown: Vec<(f64, Option<f32>)> = (p.main().items.iter())
            .map(|item| {
                let clip = item.clip().unwrap();
                let covers = clip.fit == Fit::Cover;
                (item.start, clip.focus.filter(|_| covers).map(|f| f.x))
            })
            .collect();
        let expected = [
            (0.0, Some(0.15)),
            (4.0, Some(0.75)),
            (8.0, Some(0.75)),
            (13.0, None),
            (18.0, Some(0.15)),
        ];
        assert_eq!(shown, expected);
        assert_eq!(unsure, [(13.0, 18.0)]);
        assert!(p.canvas.backdrop.is_some() && p.duration() == length);
        // Beside a cut another speaker waits for it, and another shot has its own crop at once.
        for (cut, parts) in [(false, 2), (true, 3)] {
            let next = Turn {
                cut,
                ..turn(8.8, 25.0, Some(0.75))
            };
            let mut p = project(vec![turn(0.0, 8.8, Some(0.15)), next]);
            follow(&mut p, &[]).unwrap();
            assert_eq!(p.main().items.len(), parts);
        }
        // The whole picture fits a wide canvas, so nothing is cut there.
        let mut wide = project(vec![turn(0.0, 5.0, Some(0.15)), turn(5.0, 25.0, None)]);
        wide.canvas = Canvas::landscape();
        let before = wide.clone();
        assert_eq!(follow(&mut wide, &[]).unwrap(), []);
        assert_eq!(wide, before);
    }

    #[test]
    fn cameras_show_the_speaker_and_the_listener_during_a_question() {
        let words = sentences(24);
        // Camera 1 speaks, somebody behind the cameras asks, camera 1 answers, then camera 2.
        let speaker = |s: usize| match s {
            0..6 | 10..16 => Some(0),
            6..10 => None,
            _ => Some(1),
        };
        let seen = [0, 1].map(|k| {
            // Camera 2 started 1.3 s after the talk did.
            let offset = -1.3 * k as f64;
            let mut mouth = moves(24, |s| speaker(s) == Some(k));
            mouth.iter_mut().for_each(|m| m.0 += offset);
            let mut own = person(0.4, 60, mouth);
            own.faces.iter_mut().for_each(|f| f.t += offset);
            // Half of the other one at the edge of the picture, whose mouth moves as well.
            let mut beside = person(0.9, 60, moves(24, |s| speaker(s) != Some(k)));
            beside
                .faces
                .iter_mut()
                .for_each(|f| (f.w, f.h) = (0.1, 0.3));
            let mut seen = talk(vec![own, beside]);
            seen.shots[0].to = 60.0;
            seen
        });
        let angles = [(&seen[0], 0.0), (&seen[1], -1.3)];
        let angles = angles.map(|(seen, offset)| Angle { seen, offset });
        let speakers = speakers(&angles, &words, 60.0).unwrap();
        let shots = speakers.shots(&words, 2);
        let cameras: Vec<usize> = shots.iter().map(|s| s.1).collect();
        assert_eq!(cameras, [0, 1, 0, 1], "{shots:?}");
        for (shot, begins) in shots[1..].iter().zip([15.0, 25.0, 40.0]) {
            assert!((shot.0 - begins).abs() < 0.5, "{shots:?}");
        }
    }

    #[test]
    fn cameras_in_turns_change_at_sentence_ends_and_keep_a_rhythm() {
        let words = sentences(40);
        let shots = in_turns(&words, (0.0, 100.0), RHYTHM, 2, 0);
        assert!(shots.len() >= 8);
        let ends = shots.iter().skip(1).map(|s| s.0).chain([100.0]);
        for (shot, end) in shots.iter().zip(ends) {
            assert!((LEAST..=MOST).contains(&(end - shot.0)), "{shots:?}");
        }
        for pair in shots.windows(2) {
            let at = pair[1].0;
            assert_ne!(pair[0].1, pair[1].1);
            assert!(!words.iter().any(|w| w.start < at && at < w.end), "{at}");
            assert!(
                (at % 2.5) > 2.0 || (at % 2.5) < 0.01,
                "{at} is no sentence end"
            );
        }
        // One long breath: between two words, and not much later.
        let mut breath = words.clone();
        breath.iter_mut().for_each(|w| {
            w.text = "and".into();
            w.end = w.start + 0.69;
        });
        for pair in in_turns(&breath, (0.0, 100.0), RHYTHM, 2, 0).windows(2) {
            assert!((LEAST..=MOST).contains(&(pair[1].0 - pair[0].0)));
        }
    }
    #[test]
    fn a_camera_shows_only_what_it_recorded() {
        // Sentences begin at 0, 2.5, 5, 7.5 and so on.
        let words = sentences(24);
        // The second began at 9 s and stopped at 41 s of a talk of 60 s.
        let on = [(0.0, 60.0), (9.0, 41.0)];
        let shots = vec![
            (0.0, 6.0, 0),
            (6.0, 20.0, 1),
            (20.0, 30.0, 0),
            (30.0, 60.0, 1),
        ];
        let shown = recorded(shots, &on, &words);
        let cameras: Vec<usize> = shown.iter().map(|shot| shot.2).collect();
        assert_eq!(cameras, [0, 1, 0, 1, 0], "{shown:?}");
        // The changes come between two sentences.
        assert!((9.0..10.0).contains(&shown[1].0), "{shown:?}");
        assert!((39.0..40.0).contains(&shown[4].0), "{shown:?}");
        assert!(
            shown.windows(2).all(|two| two[0].1 == two[1].0),
            "{shown:?}"
        );
        assert_eq!((shown[0].0, shown[4].1), (0.0, 60.0));
        for (from, to, camera) in shown {
            assert!(on[camera].0 <= from && to <= on[camera].1);
        }
        // Not for the last second before somebody else speaks.
        let shots = vec![
            (0.0, 7.0, 1),
            (8.5, 10.0, 1),
            (10.0, 20.0, 0),
            (20.0, 30.0, 1),
        ];
        let cameras: Vec<usize> = (recorded(shots, &on, &words).iter())
            .map(|shot| shot.2)
            .collect();
        assert_eq!(cameras, [0, 0, 0, 0, 1]);
        // What none of them recorded goes.
        let keep = [(0.0, 5.0), (8.0, 30.0), (50.0, 70.0)];
        let part = filmed(&keep, &[(2.0, 10.0), (9.0, 28.0), (55.0, 90.0)]);
        assert_eq!(part, [(2.0, 5.0), (8.0, 28.0), (55.0, 70.0)]);
    }

    #[test]
    fn what_somebody_framed_stays_as_it_is() {
        let face = |x: f32| Some(Point::new(x, 0.3));
        let turn = |from: f64, to: f64, face| Turn {
            from,
            to,
            face,
            cut: false,
        };
        let turns = vec![turn(0.0, 12.0, face(0.15)), turn(12.0, 25.0, face(0.75))];
        let mut p = project(turns);
        let seen = |i: u32| FaceSample {
            t: f64::from(i),
            x: if i < 12 { 0.1 } else { 0.7 },
            y: 0.2,
            w: 0.1,
            h: 0.2,
        };
        p.faces.insert("a".into(), (0..25).map(seen).collect());
        let [first, second] = [0, 1].map(|i| p.main().items[i].id.clone());
        let aim = |p: &mut Project, id: &str, x: f32| {
            p.item_mut(id).unwrap().clip_mut().unwrap().focus = face(x);
        };
        aim(&mut p, &first, 0.15);
        aim(&mut p, &second, 0.45);
        let by_hand = aimed_by_hand(&p);
        assert_eq!(by_hand, std::slice::from_ref(&second));
        follow(&mut p, &by_hand).unwrap();
        assert_eq!(p.main().items.len(), 2);
        assert_eq!(p.item(&second).unwrap().clip().unwrap().focus, face(0.45));
        // Where it shows whole already, that stays too.
        for item in &mut p.main_mut().items {
            item.clip_mut().unwrap().fit = Fit::Contain;
        }
        let before = p.clone();
        follow(&mut p, &[]).unwrap();
        assert_eq!(p, before);
    }
}
