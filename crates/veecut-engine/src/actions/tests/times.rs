//! Random edits under random cuts, speeds, freezes and crossfades: every word that is meant to stay
//! is heard once with its caption on it, the music has no hole and notes stay on their moment.
//!
//! Every word of the recordings is a tone of its own, so that the finished sound can be asked which
//! words are in it, and when.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use super::*;
use crate::project::{Item, ItemBody, Track, TrackKind};
use crate::recipes;
use crate::render;
use crate::transcript::TranscriptWord;

/// A small random generator, the same numbers for the same seed on every computer.
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// 0 to `n`, without `n`.
    fn below(&mut self, n: usize) -> usize {
        (self.next() >> 8) as usize % n.max(1)
    }

    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }

    fn between(&mut self, a: f64, b: f64) -> f64 {
        a + (b - a) * (self.below(10_000) as f64 / 10_000.0)
    }
}

const RATE: u32 = 16_000;

/// The recordings, by the first letter of their words.
const FILES: [(&str, &str); 3] = [("a", "talk.mov"), ("g", "guest.mov"), ("o", "over.wav")];

/// The pitch of word `text`, "a12." for example. No two words share one.
fn pitch(text: &str) -> f64 {
    let number: f64 = text[1..].trim_end_matches('.').parse().unwrap();
    let first = match &text[..1] {
        "a" => 300.0,
        "g" => 2_900.0,
        _ => 3_800.0,
    };
    first + number * 40.0
}

/// Words of a third of a second from `from` to `to`, with a longer pause after each sentence.
fn say(words: &mut Vec<TranscriptWord>, letter: &str, from: f64, to: f64) {
    let mut t = from;
    let mut line = 0;
    while t + 0.3 < to {
        let n = words.len();
        line += 1;
        let ends = line == 3 + n % 4;
        words.push(TranscriptWord {
            text: format!("{letter}{n}{}", if ends { "." } else { "" }),
            start: t,
            end: t + 0.3,
            confidence: None,
        });
        t += 0.38;
        if ends {
            line = 0;
            t += 0.35 + (n % 3) as f64 * 0.45;
        }
    }
}

fn script(letter: &str) -> (Vec<TranscriptWord>, f64) {
    let mut words = Vec::new();
    match letter {
        // Nobody talks from 6 to 15 seconds.
        "a" => {
            say(&mut words, "a", 0.4, 6.0);
            say(&mut words, "a", 15.0, 28.0);
            (words, 30.0)
        }
        "g" => {
            say(&mut words, "g", 0.5, 5.0);
            (words, 6.0)
        }
        _ => {
            say(&mut words, "o", 0.3, 7.0);
            (words, 7.5)
        }
    }
}

/// Room noise with a tone for every word, as the sound of a WAV file.
fn wav(words: &[TranscriptWord], seconds: f64) -> Vec<u8> {
    let mut noise = Dice(7);
    let mut samples: Vec<f64> = (0..(seconds * f64::from(RATE)) as usize)
        .map(|_| noise.between(-0.001, 0.001))
        .collect();
    for word in words {
        let (from, to) = (word.start * f64::from(RATE), word.end * f64::from(RATE));
        for (n, sample) in (from as usize..to as usize).enumerate() {
            let t = n as f64 / f64::from(RATE);
            samples[sample] += 0.3 * (std::f64::consts::TAU * pitch(&word.text) * t).sin();
        }
    }
    let data = samples.len() as u32 * 2;
    let mut out = Vec::new();
    out.extend(b"RIFF");
    out.extend((36 + data).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend([1, 0, 1, 0]);
    out.extend(RATE.to_le_bytes());
    out.extend((RATE * 2).to_le_bytes());
    out.extend([2, 0, 16, 0]);
    out.extend(b"data");
    out.extend(data.to_le_bytes());
    for sample in samples {
        out.extend(((sample * 32_767.0) as i16).to_le_bytes());
    }
    out
}

struct Bench {
    _temp: tempfile::TempDir,
    ws: Workspace,
    file: PathBuf,
    empty: Project,
}

/// The recordings, listened to, a song of five seconds and an edit without anything in it.
fn bench() -> Bench {
    let temp = tempfile::tempdir().unwrap();
    let ws = Workspace::init(temp.path()).unwrap();
    let dir = ws.projects().join("random");
    std::fs::create_dir_all(&dir).unwrap();
    let mut empty = Project::new("Random", VideoKind::TalkingHeadShort, Canvas::new(64, 36));
    empty.audio.voice_cleanup = false;
    for (letter, name) in FILES {
        let (words, seconds) = script(letter);
        let sound = ws.root.join(format!("{letter}.wav"));
        std::fs::write(&sound, wav(&words, seconds)).unwrap();
        let file = ws.inbox().join(name);
        if name.ends_with(".wav") {
            std::fs::rename(&sound, &file).unwrap();
        } else {
            let picture = format!("color=c=gray:s=64x36:r=30:d={seconds}");
            media::run(
                Command::new(media::ffmpeg().unwrap())
                    .args(["-v", "error", "-f", "lavfi", "-i", &picture, "-i"])
                    .arg(&sound)
                    .args([
                        "-c:v",
                        "libx264",
                        "-preset",
                        "ultrafast",
                        "-c:a",
                        "pcm_s16le",
                    ])
                    .arg(&file),
            )
            .unwrap();
        }
        let role = if letter == "o" {
            AssetRole::Voice
        } else {
            AssetRole::Source
        };
        let id = ws.add_asset(&mut empty, &dir, &file, role).unwrap();
        let saved = Transcript {
            asset: id.clone(),
            provider: "test".into(),
            language: None,
            duration: seconds,
            words,
        };
        let name = match letter {
            "a" => "transcript.json".into(),
            _ => format!("transcript-{id}.json"),
        };
        saved.save(&dir.join(name)).unwrap();
    }
    let song = ws.inbox().join("song.wav");
    std::fs::write(&song, wav(&[], 5.0)).unwrap();
    ws.add_asset(&mut empty, &dir, &song, AssetRole::Music)
        .unwrap();
    Bench {
        file: dir.join(PROJECT_FILE),
        _temp: temp,
        ws,
        empty,
    }
}

impl Bench {
    fn dir(&self) -> &Path {
        self.file.parent().unwrap()
    }

    fn scene<'a>(&'a self, project: &'a Project) -> Scene<'a> {
        Scene {
            ws: &self.ws,
            project,
            file: &self.file,
            at: 0.0,
            selection: &[],
        }
    }

    /// Talk on the main track, cut in a few places, shots nobody talks in, a voice-over where the
    /// speaker is silent, a guest laid over the video, music to the end, captions and notes on
    /// words.
    fn edit(&self, dice: &mut Dice) -> Project {
        let mut p = self.empty.clone();
        p.kind = [
            VideoKind::TalkingHeadShort,
            VideoKind::Podcast,
            VideoKind::Vlog,
            VideoKind::Explainer,
        ][dice.below(4)];
        let main = p.main().id.clone();
        let add = |p: &mut Project, op: serde_json::Value| {
            let op = serde_json::from_value::<Op>(op).unwrap();
            ops::apply(p, &op).unwrap().items.remove(0)
        };
        let clip = |asset: &str, from: f64, to: f64| {
            json!({ "op": "add_clip", "asset": asset, "track": main, "src_in": from,
                "duration": to - from })
        };
        let (words, _) = script("a");
        // Between two sentences, so that no word is cut to begin with.
        let mut cuts: Vec<f64> = (words.windows(2))
            .filter(|pair| pair[1].start - pair[0].end > 0.3 && pair[0].end > 15.0)
            .map(|pair| (pair[0].end + pair[1].start) / 2.0)
            .collect();
        cuts.retain(|_| !dice.one_in(3));
        let silence = add(&mut p, clip("asset-1", 0.0, 14.8));
        let quiet_shot = dice.one_in(2);
        if quiet_shot {
            // The voice-over is all there is to hear here.
            let shot = add(&mut p, clip("asset-2", 0.0, 6.0));
            patch(&mut p, &shot, json!({ "muted": true }));
        }
        let mut from = 14.8;
        for to in cuts.into_iter().chain([29.0]) {
            add(&mut p, clip("asset-1", from, to));
            from = to + if dice.one_in(3) { 0.1 } else { 0.0 };
        }
        if dice.one_in(3) {
            patch(&mut p, &silence, json!({ "volume": 0.6 }));
        }
        if quiet_shot {
            // A guest in the corner while the shot under them is silent.
            let guest = add(
                &mut p,
                json!({ "op": "add_clip", "asset": "asset-2", "track": "broll", "start": 14.9,
                    "duration": 5.7, "frame": { "x": 0.6, "y": 0.1, "w": 0.3, "h": 0.3 } }),
            );
            patch(&mut p, &guest, json!({ "heard": true }));
        }
        let track = add(
            &mut p,
            json!({ "op": "add_track", "kind": "audio", "name": "Voice" }),
        );
        add(
            &mut p,
            json!({ "op": "add_clip", "asset": "asset-3", "track": track,
                "start": dice.between(6.1, 6.9) }),
        );
        let end = length(&p);
        let mut t = 0.0;
        while end - t > 0.05 {
            add(
                &mut p,
                json!({ "op": "add_clip", "asset": "asset-4", "track": "music", "start": t,
                    "duration": (end - t).min(5.0) }),
            );
            t += 5.0;
        }
        if dice.one_in(3) {
            // Turned down under the first words.
            let first = p.track("music").unwrap().items[0].id.clone();
            patch(&mut p, &first, json!({ "volume": 0.4 }));
        }
        let heard = recipes::heard(self.dir(), &p).unwrap();
        crate::captions::apply(&mut p, &heard).unwrap();
        for (word, at) in heard_words(&p) {
            if dice.one_in(4) {
                apply(
                    &mut p,
                    json!({ "op": "add_marker", "at": at.start, "note": word }),
                );
            }
        }
        apply(
            &mut p,
            json!({ "op": "add_text", "text": "Hello", "start": 1.0, "duration": 2.5 }),
        );
        p
    }
}

fn patch(p: &mut Project, item: &str, patch: serde_json::Value) {
    apply(p, json!({ "op": "patch", "item": item, "patch": patch }));
}

/// Where a word is heard, and how much of it: 1 for all of it, once.
#[derive(Clone, Debug, Default)]
struct Heard {
    start: f64,
    share: f64,
    /// Where each part of it begins, as when a pause was put in the middle of the word.
    parts: Vec<f64>,
}

impl Heard {
    fn begins_at(&self, t: f64) -> bool {
        self.parts.iter().any(|part| (part - t).abs() <= 0.06)
    }
}

/// What a listener hears, worked out from the timeline alone. In a crossfade the clip that comes in
/// counts.
fn heard_words(p: &Project) -> BTreeMap<String, Heard> {
    let mut all: BTreeMap<String, Heard> = BTreeMap::new();
    let plays = |track: &Track, item: &Item| {
        let clip = item.clip()?;
        let on = match track.kind {
            TrackKind::Main | TrackKind::Audio => true,
            _ => clip.heard,
        };
        let letter = ["asset-1", "asset-2", "asset-3"]
            .iter()
            .position(|id| clip.asset == **id)?;
        (on && !clip.muted && clip.volume > 0.0).then_some((clip.clone(), FILES[letter].0))
    };
    for track in &p.tracks {
        for (i, item) in track.items.iter().enumerate() {
            let Some((clip, letter)) = plays(track, item) else {
                continue;
            };
            let next = track.items.get(i + 1).map_or(f64::INFINITY, |n| n.start);
            let end = item.end().min(next);
            let source = |t: f64| clip.src_in + (t - item.start) * clip.speed;
            for word in script(letter).0 {
                let (from, to) = (word.start.max(clip.src_in), word.end.min(source(end)));
                if to - from < 0.005 {
                    continue;
                }
                let at = item.start + (from - clip.src_in) / clip.speed;
                let heard = all.entry(word.text.clone()).or_insert(Heard {
                    start: at,
                    ..Heard::default()
                });
                heard.start = heard.start.min(at);
                heard.parts.push(at);
                heard.share += (to - from) / (word.end - word.start);
            }
        }
    }
    all
}

fn whole(heard: &Heard) -> bool {
    (0.93..1.07).contains(&heard.share)
}

/// Every caption word and its start.
fn shown(p: &Project) -> Vec<(String, f64)> {
    let pages = p.tracks.iter().filter(|t| t.kind == TrackKind::Captions);
    pages
        .flat_map(|t| &t.items)
        .filter_map(|item| match &item.body {
            ItemBody::Caption(page) => Some((item.start, page)),
            _ => None,
        })
        .flat_map(|(at, page)| {
            (page.words.iter()).map(move |word| (word.text.clone(), at + word.start))
        })
        .collect()
}

/// What a step may take out.
enum Out {
    /// Nothing that is said.
    Nothing,
    /// Nothing either, but a clip that is pulled out may bring back words that play elsewhere.
    More,
    /// Nothing, but a word that a cut went through can end up in two places.
    Apart,
    /// Words that play between two moments of the edit before it.
    Between(f64, f64),
    /// Whole words, whichever.
    Whole,
}

/// One random step. `None` when it did not change anything.
fn step(bench: &Bench, dice: &mut Dice, p: &Project) -> Option<(String, Project, Out)> {
    let end = length(p);
    let items = &p.main().items;
    let at = dice.below(items.len());
    let (item, next) = (&items[at], items.get(at + 1).map(|next| next.start));
    let cut = next.unwrap_or(item.end());
    let a = dice.between(0.0, (end - 1.0).max(0.1));
    let b = dice.between(0.3, 4.0);
    let (from, to) = (a, (a + b).min(end));
    let op = |op: serde_json::Value| {
        let mut next = p.clone();
        let done = ops::apply(
            &mut next,
            &serde_json::from_value::<Op>(op.clone()).unwrap(),
        );
        done.ok().map(|_| (op.to_string(), next))
    };
    let ask = |ask: String| {
        let (id, inputs) = ask.split_once(' ').unwrap_or((&ask, ""));
        let pairs = inputs.split(' ').filter_map(|pair| pair.split_once('='));
        let inputs = pairs.map(|(a, b)| (a.to_string(), b.to_string())).collect();
        let done = run(id, &inputs, &bench.scene(p), &mut |_| {}, &Stop::default());
        match done {
            Ok(done) => Some((ask, done.project)),
            Err(error) if error.is::<NothingToDo>() => None,
            Err(error) => {
                let said = format!("{error:#}");
                let fine = [
                    "No line in this edit",
                    "faster or slower",
                    "whole video",
                    "still picture already",
                    "inside the video",
                ];
                assert!(fine.iter().any(|f| said.contains(f)), "{ask}: {said}");
                None
            }
        }
    };
    let id = &item.id;
    let (done, out) = match dice.below(22) {
        0 => (ask("cut_pauses".into()), Out::Nothing),
        1 => (ask("cut_pauses pace=tight".into()), Out::Nothing),
        2 => (ask("speed_silence".into()), Out::Nothing),
        3 => {
            let length = (end * dice.between(0.4, 0.9)).max(5.0);
            (ask(format!("make_shorter length={length}")), Out::Whole)
        }
        4 => (
            ask(format!("slow_motion from={from} to={to}")),
            Out::Nothing,
        ),
        5 => (ask(format!("speed_up from={from} to={to}")), Out::Nothing),
        6 | 7 => (ask("transition kind=crossfade".into()), Out::Nothing),
        8 => {
            let first = dice.below(items.len());
            let at = items[first].start;
            (
                ask(format!("transition kind=none cuts=here at={at}")),
                Out::Nothing,
            )
        }
        9 => {
            let long = dice.between(0.5, 2.0);
            let moment = heard_words(p)
                .values()
                .map(|w| w.start - 0.02)
                .collect::<Vec<_>>();
            let word = moment[dice.below(moment.len())].max(0.0);
            let at = if dice.one_in(3) { a } else { word };
            (ask(format!("freeze at={at} seconds={long}")), Out::Nothing)
        }
        10 => (
            op(json!({ "op": "cut_range", "from": from, "to": to })),
            Out::Between(from, to),
        ),
        11 => (op(json!({ "op": "split", "at": from })), Out::Nothing),
        12 => {
            // The end of a clip, inwards.
            let by = dice.between(0.0, item.duration);
            let new = item.end() - by;
            (
                op(json!({ "op": "trim", "item": id, "end": new })),
                Out::Between(new.min(cut), cut),
            )
        }
        13 => {
            // Its start, inwards, or either edge outwards.
            let by = dice.between(0.0, item.duration * 0.8);
            match dice.below(3) {
                0 => (
                    op(json!({ "op": "trim", "item": id, "start": item.start + by })),
                    Out::Between(item.start, item.start + by),
                ),
                1 => {
                    let clip = item.clip().unwrap();
                    let more = clip.src_in.min(1.0) / clip.speed;
                    let start = item.start - more;
                    (
                        op(json!({ "op": "trim", "item": id, "start": start })),
                        Out::More,
                    )
                }
                _ => (
                    op(json!({ "op": "trim", "item": id, "end": item.end() + 0.7 })),
                    Out::More,
                ),
            }
        }
        14 if items.len() > 2 => (
            op(json!({ "op": "delete", "item": id })),
            Out::Between(item.start, cut),
        ),
        15 => {
            let speed = [0.5, 0.8, 1.25, 2.0][dice.below(4)];
            (
                op(json!({ "op": "set_speed", "item": id, "speed": speed })),
                Out::Nothing,
            )
        }
        16 => {
            // A shot nobody talks in, between two clips or after the last one.
            let shot = json!({ "op": "add_clip", "asset": "asset-2", "src_in": 5.2,
                "duration": 0.7, "index": dice.below(items.len() + 1) });
            (op(shot), Out::Nothing)
        }
        18 => {
            // The way an agent asks for it.
            let fade = json!({ "kind": "crossfade", "duration": 0.5 });
            let fade = if dice.one_in(4) { json!(null) } else { fade };
            (
                op(json!({ "op": "patch", "item": id, "patch": { "transition": fade } })),
                Out::Nothing,
            )
        }
        19 if items.len() > 2 => {
            // A clip by its times, as they are written.
            let round = |t: f64| (t * 100.0).round() / 100.0;
            let (from, to) = (round(item.start), round(cut));
            (
                ask(format!("cut_part from={from} to={to}")),
                Out::Between(from - 0.02, to + 0.02),
            )
        }
        20 if items.len() > 2 => {
            let round = |t: f64| (t * 100.0).round() / 100.0;
            let (from, to) = (round(item.start), round(cut));
            (ask(format!("speed_up from={from} to={to}")), Out::Nothing)
        }
        17 => (
            op(json!({ "op": "move", "item": id, "index": dice.below(items.len()) })),
            Out::Apart,
        ),
        _ => {
            let words = heard_words(p);
            let whole: Vec<&String> = (words.iter()).filter(|w| whole(w.1)).map(|w| w.0).collect();
            let word = whole.get(dice.below(whole.len()))?;
            (ask(format!("cut_phrase phrase={word}")), Out::Whole)
        }
    };
    let (what, next) = done?;
    (next != *p).then_some((what, next, out))
}

/// A clip that only flashes by, which `before` did not have. An action leaves none, and neither do
/// an agent's cuts and splits, but for a clip that was that short and plays faster. A trim makes a
/// clip as short as somebody wants it.
fn sliver(before: &Project, after: &Project, what: &str) -> Option<String> {
    let frame = 1.0 / 30.0;
    let (least, faster) = match what {
        _ if what.starts_with("speed_up") => (2.0 * frame, 2.0),
        _ if what.starts_with("speed_silence") => (2.0 * frame, 8.0),
        _ if !what.starts_with('{') => (2.0 * frame, 1.0),
        _ if what.contains("split") || what.contains("cut_range") => (0.5 * frame, 1.0),
        _ => return None,
    };
    let least = least - 1e-6;
    let shortest = |p: &Project| {
        let items = &p.main().items;
        let ends = items.iter().skip(1).map(|next| next.start);
        let ends = ends.chain([f64::INFINITY]);
        let on = items.iter().zip(ends);
        on.map(|(item, end)| item.end().min(end) - item.start)
            .fold(f64::INFINITY, f64::min)
    };
    let (was, is) = (shortest(before), shortest(after));
    (is < least && was >= least * faster).then(|| format!("a clip is on for {is:.4} s"))
}

/// What is wrong with `after`, which `what` made of `before`.
fn wrong(before: &Project, after: &Project, out: &Out, loose: &BTreeSet<String>) -> Option<String> {
    let (was, is) = (heard_words(before), heard_words(after));
    let known = |w: &(&String, &Heard)| whole(w.1) && !loose.contains(w.0);
    for (word, old) in was.iter().filter(known) {
        let now = is.get(word).cloned().unwrap_or_default();
        if matches!(out, Out::More) && now.share >= 0.93 {
            continue;
        }
        let may_go = match out {
            Out::Nothing | Out::More | Out::Apart => false,
            Out::Between(from, to) => {
                (old.parts.iter()).any(|at| *at < to + 0.02 && at + 0.7 > from - 0.02)
            }
            Out::Whole => now.share < 0.07,
        };
        if !whole(&now) && !(may_go && now.share < 1.07) {
            return Some(format!(
                "{word} at {:.2} was heard once and now {:.2} times at {:.2}",
                old.start, now.share, now.start
            ));
        }
    }
    let shown = shown(after);
    for (word, now) in is.iter().filter(known) {
        let captions: Vec<f64> = (shown.iter().filter(|s| s.0 == *word))
            .map(|s| s.1)
            .collect();
        if captions.len() != 1 || !now.begins_at(captions[0]) {
            return Some(format!(
                "{word} is heard at {:.3} and shown at {captions:.3?}",
                now.start
            ));
        }
    }
    for (word, at) in &shown {
        if !is.contains_key(word) {
            return Some(format!("{word} is shown at {at:.2} and not heard"));
        }
    }
    for note in &after.markers {
        if let Some((_, word)) = is.get_key_value(&note.note).filter(known)
            && !word.begins_at(note.at)
        {
            return Some(format!(
                "the note on {} is at {:.2}, the word at {:.2}",
                note.note, note.at, word.start
            ));
        }
    }
    let mut music = 0.0;
    for bed in &after.track("music").unwrap().items {
        if (bed.start - music).abs() > 0.06 {
            return Some(format!(
                "the music stops at {music:.2} until {:.2}",
                bed.start
            ));
        }
        music = bed.end();
    }
    if (music - length(after)).abs() > 0.06 {
        return Some(format!(
            "the music ends at {music:.2}, the picture at {:.2}",
            length(after)
        ));
    }
    let mut again = after.clone();
    again.normalize();
    if again != *after {
        return Some("it is not in order".into());
    }
    after.validate().err().map(|error| format!("{error:#}"))
}

/// How many random edits to make, and how many steps on each. `VEECUT_TIMES=2000` runs more.
fn edits() -> u64 {
    let more = std::env::var("VEECUT_TIMES").ok();
    more.and_then(|n| n.parse().ok()).unwrap_or(40)
}
const STEPS: usize = 8;

#[test]
fn bringing_back_short_pauses_joins_clips_but_keeps_mistakes_out() {
    let bench = bench();
    let mut p = bench.empty.clone();
    // A missing word, two short silences and a long silence.
    for (from, to) in [(0.0, 1.5), (1.9, 6.4), (6.9, 7.1), (8.6, 9.2), (10.1, 20.0)] {
        apply(
            &mut p,
            json!({ "op": "add_clip", "asset": "asset-1",
            "src_in": from, "duration": to - from }),
        );
    }
    let heard = recipes::heard(bench.dir(), &p).unwrap();
    crate::captions::apply(&mut p, &heard).unwrap();
    let at = length(&p) - 2.0;
    apply(
        &mut p,
        json!({ "op": "add_marker", "at": at, "note": "Here" }),
    );
    apply(
        &mut p,
        json!({ "op": "add_text", "text": "Here", "start": at, "duration": 1.0 }),
    );
    let mut t = 0.0;
    while t < length(&p) {
        let duration = (length(&p) - t).min(5.0);
        apply(
            &mut p,
            json!({ "op": "add_clip", "asset": "asset-4", "track": "music",
            "start": t, "duration": duration }),
        );
        t += duration;
    }
    let scene = bench.scene(&p);
    let steps = understand("cut less", &scene);
    let done = run_all(&steps, &scene, &mut |_| {}, &Stop::default()).unwrap();
    let next = &done.project;
    assert_eq!(next.main().items.len(), 3);
    assert!((next.main().items[0].duration - 1.5).abs() < 1e-6);
    assert!((next.main().items[1].clip().unwrap().src_in - 1.9).abs() < 1e-6);
    assert!((next.main().items[2].clip().unwrap().src_in - 8.6).abs() < 1e-6);
    assert_eq!(done.title, "Brought back 2 pauses");
    assert!((next.markers[0].at - at - 1.4).abs() < 1e-6);
    let title = next
        .tracks
        .iter()
        .flat_map(|t| &t.items)
        .find(|i| matches!(i.body, ItemBody::Text(_)))
        .unwrap();
    assert!((title.start - next.markers[0].at).abs() < 1e-6);
    assert!(heard_words(next).keys().eq(heard_words(&p).keys()));
    assert_eq!(wrong(&p, next, &Out::Nothing, &BTreeSet::new()), None);
    let again = run_all(&steps, &bench.scene(next), &mut |_| {}, &Stop::default()).unwrap_err();
    assert!(again.is::<NothingToDo>());
    bench.ws.save_project(bench.dir(), &p).unwrap();
    bench.ws.save_project(bench.dir(), next).unwrap();
    assert_eq!(bench.ws.undo(bench.dir()).unwrap(), p);
}

#[test]
fn every_kept_word_is_heard_once_with_its_caption_after_any_edit() {
    let bench = bench();
    let (mut steps, mut failed) = (0, Vec::new());
    for seed in 1..=edits() {
        let mut dice = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let mut p = bench.edit(&mut dice);
        // Words that a clip brought back when it was pulled out. They have no captions, or play
        // twice.
        let mut loose = BTreeSet::new();
        let fault = wrong(&p, &p, &Out::Nothing, &loose);
        assert_eq!(fault, None, "seed {seed}, before any step");
        let mut path = Vec::new();
        for _ in 0..STEPS {
            let Some((what, next, out)) = step(&bench, &mut dice, &p) else {
                continue;
            };
            path.push(what);
            steps += 1;
            if matches!(out, Out::Apart) {
                let torn = heard_words(&p).into_iter().filter(|w| w.1.parts.len() > 1);
                loose.extend(torn.map(|w| w.0));
            }
            if matches!(out, Out::More) {
                let was = heard_words(&p);
                for (word, now) in heard_words(&next) {
                    if was.get(&word).is_none_or(|w| now.share > w.share + 0.02) {
                        loose.insert(word);
                    }
                }
            }
            let problem = wrong(&p, &next, &out, &loose);
            if let Some(problem) = problem.or_else(|| sliver(&p, &next, &path[path.len() - 1])) {
                failed.push(format!(
                    "seed {seed}: {problem}\n    {}",
                    path.join("\n    ")
                ));
                break;
            }
            // One undo gives back the same project.
            bench.ws.save_project(bench.dir(), &p).unwrap();
            bench.ws.save_project(bench.dir(), &next).unwrap();
            assert_eq!(
                bench.ws.undo(bench.dir()).unwrap(),
                p,
                "seed {seed}: {path:?}"
            );
            p = next;
        }
    }
    println!("{} edits, {steps} steps, {} failed", edits(), failed.len());
    let few: Vec<&str> = failed.iter().take(12).map(String::as_str).collect();
    assert!(
        failed.is_empty(),
        "{} failed\n{}",
        failed.len(),
        few.join("\n")
    );
}

/// How much of the sound in `pcm` is a tone of `pitch`, 0 to 1.
fn tone(pcm: &[f32], pitch: f64) -> f64 {
    let (mut a, mut b) = (0f64, 0f64);
    let k = 2.0 * (std::f64::consts::TAU * pitch / f64::from(RATE)).cos();
    for sample in pcm {
        (a, b) = (f64::from(*sample) + k * a - b, a);
    }
    let own = a * a + b * b - k * a * b;
    let all: f64 = pcm.iter().map(|s| f64::from(*s).powi(2)).sum();
    if all < 1e-6 * pcm.len() as f64 {
        return 0.0;
    }
    2.0 * own / (all * pcm.len() as f64)
}

/// The same with the sound itself: the mixed file is asked for the tone of each word at its caption.
#[test]
fn the_finished_sound_has_each_word_under_its_caption() {
    let bench = bench();
    let wav = tempfile::Builder::new().suffix(".wav").tempfile().unwrap();
    let mut words = 0;
    for seed in 1..=6 {
        let mut dice = Dice(1_000 + seed);
        let mut p = bench.edit(&mut dice);
        let scene = |p: &Project, id: &str| {
            let done = run(
                id.split(' ').next().unwrap(),
                &(id.split(' ').skip(1))
                    .filter_map(|pair| pair.split_once('='))
                    .map(|(a, b)| (a.to_string(), b.to_string()))
                    .collect(),
                &bench.scene(p),
                &mut |_| {},
                &Stop::default(),
            );
            match done {
                Ok(done) => done.project,
                Err(error) if error.is::<NothingToDo>() => p.clone(),
                Err(error) => panic!("{id}: {error:#}"),
            }
        };
        for ask in [
            "transition kind=crossfade",
            ["cut_pauses", "cut_pauses pace=tight", "speed_silence"][seed as usize % 3],
            "slow_motion from=2 to=4",
            ["make_shorter length=15", "freeze at=9 seconds=1"][seed as usize % 2],
        ] {
            p = scene(&p, ask);
        }
        for bed in &mut p.tracks {
            bed.muted = bed.id == "music";
        }
        render::mix_audio(&p, bench.dir(), wav.path(), None, false).unwrap();
        let pcm = media::pcm_mono(wav.path(), RATE, None).unwrap();
        let heard = heard_words(&p);
        for (word, at) in shown(&p) {
            let Some(own) = heard.get(&word).filter(|own| whole(own)) else {
                continue;
            };
            assert!((own.start - at).abs() < 0.06, "{word}");
            words += 1;
            let part = |from: f64, to: f64| {
                let sample = |t: f64| ((t * f64::from(RATE)) as usize).min(pcm.len());
                &pcm[sample(from)..sample(to)]
            };
            let there = tone(part(at + 0.04, at + 0.24), pitch(&word));
            assert!(
                there > 0.3,
                "seed {seed}: {word} at {at:.2} is {there:.2} of the sound"
            );
        }
    }
    assert!(words > 100, "{words}");
}
