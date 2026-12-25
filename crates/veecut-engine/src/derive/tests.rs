//! What a viewer would notice, on small clips made here: a box that moves two pixels a frame, a
//! click track, a picture that shakes.

use std::io::Write as _;
use std::path::PathBuf;
use std::process::Stdio;

use super::*;
use crate::media;
use crate::ops::{self, Op};
use crate::project::{AssetRole, Canvas, ItemBody, VideoKind, Word};
use crate::render;
use crate::transcript::{Transcript, TranscriptWord};

const FPS: f64 = 30.0;

struct Edit {
    _tmp: tempfile::TempDir,
    ws: Workspace,
    dir: PathBuf,
    p: Project,
}

impl Edit {
    /// An empty edit, or None where there is no ffmpeg to test with.
    fn new(canvas: Canvas) -> Option<Edit> {
        media::ffmpeg().ok()?;
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(&tmp.path().join("ws")).unwrap();
        let (dir, mut p) = ws.create_project("t", VideoKind::Vlog, canvas).unwrap();
        // It blurs where a sound begins.
        p.audio.voice_cleanup = false;
        Some(Edit {
            _tmp: tmp,
            ws,
            dir,
            p,
        })
    }

    /// Makes `name` in the inbox from ffmpeg arguments split at spaces and adds it as an asset.
    fn add(&mut self, name: &str, args: &str, role: AssetRole) -> String {
        let file = self.ws.inbox().join(name);
        let mut cmd = media::ffmpeg_command().unwrap();
        media::run(cmd.arg("-y").args(args.split_whitespace()).arg(&file)).unwrap();
        self.ws
            .add_asset(&mut self.p, &self.dir, &file, role)
            .unwrap()
    }

    fn ops(&mut self, ops: serde_json::Value) {
        let ops: Vec<Op> = serde_json::from_value(ops).unwrap();
        ops::apply_all(&mut self.p, &ops).unwrap();
    }

    fn run(&self, tool: impl FnOnce(&mut Job, &Project) -> Result<Made>) -> Made {
        self.stopped_at(f64::INFINITY, tool).unwrap()
    }

    /// Runs a tool and stops it once it says it is `most` done.
    fn stopped_at(
        &self,
        most: f64,
        tool: impl FnOnce(&mut Job, &Project) -> Result<Made>,
    ) -> Result<Made> {
        let stop = Stop::default();
        let handle = stop.clone();
        let mut progress = move |done: f64| {
            assert!((0.0..=1.0).contains(&done));
            if done >= most {
                handle.stop();
            }
        };
        let mut job = Job {
            ws: &self.ws,
            dir: &self.dir,
            stop: &stop,
            progress: &mut progress,
        };
        tool(&mut job, &self.p)
    }

    /// What a viewer sees at timeline second `t`.
    fn seen(&self, p: &Project, t: f64) -> tiny_skia::Pixmap {
        let (w, h) = (p.canvas.width, p.canvas.height);
        render::render_frame(p, &self.dir, t, w, h).unwrap()
    }

    /// Which frame of the box clip is on screen: the box is at `10 + 2 n` on frame `n`.
    fn frame(&self, p: &Project, t: f64) -> f64 {
        let mut p = p.clone();
        for track in p.tracks.iter_mut().skip(1) {
            track.hidden = true;
        }
        (middle(&self.seen(&p, t)).unwrap().0 - 11.5 - 10.0) / 2.0
    }

    fn files(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.dir.join("media"))
            .into_iter()
            .flatten()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}

/// A white box on grey, 24 pixels wide, that moves 2 pixels a frame, with a short beep at 0.5 s.
/// Four seconds of 320x180.
const BOX: &str = "-f lavfi -i color=c=0x303030:s=320x180:r=30:d=4 -f lavfi -i color=c=white:s=24x24:r=30:d=4 \
     -f lavfi -i aevalsrc=0.5*sin(880*PI*t)*between(t\\,0.5\\,0.55):d=4:s=48000 \
     -filter_complex [0][1]overlay=x=10.5+60*t:y=80:format=rgb,scale=out_color_matrix=bt709:out_range=tv,format=yuv420p,setparams=colorspace=bt709[v] \
     -map [v] -map 2:a -c:v libx264 -crf 8 -c:a pcm_s16le -f mov";

/// The middle of the bright pixels, when there are some.
fn middle(picture: &tiny_skia::Pixmap) -> Option<(f64, f64)> {
    let w = picture.width() as usize;
    let (mut n, mut x, mut y) = (0.0, 0.0, 0.0);
    for (i, px) in picture.data().as_chunks::<4>().0.iter().enumerate() {
        if px[0] > 180 {
            n += 1.0;
            x += (i % w) as f64;
            y += (i / w) as f64;
        }
    }
    (n > 20.0).then(|| (x / n, y / n))
}

/// The largest and the average difference between two pictures, of 255.
fn difference(a: &tiny_skia::Pixmap, b: &tiny_skia::Pixmap) -> (u8, f64) {
    let off = a.data().iter().zip(b.data()).map(|(a, b)| a.abs_diff(*b));
    let sum: u64 = off.clone().map(u64::from).sum();
    (off.max().unwrap(), sum as f64 / a.data().len() as f64)
}

/// The mixed sound of a project, both channels added.
fn heard(p: &Project, dir: &Path) -> Vec<f32> {
    let wav = tempfile::Builder::new().suffix(".wav").tempfile().unwrap();
    render::mix_audio(p, dir, wav.path(), None, false).unwrap();
    media::pcm_mono(wav.path(), 48_000, None).unwrap()
}

/// Seconds where a sound over `level` begins, at least 0.1 s after the last one ended.
fn begins(pcm: &[f32], level: f32) -> Vec<f64> {
    let mut out = Vec::new();
    let mut last = f64::NEG_INFINITY;
    for (i, s) in pcm.iter().enumerate() {
        let t = i as f64 / 48_000.0;
        if s.abs() > level {
            if t - last > 0.1 {
                out.push(t);
            }
            last = t;
        }
    }
    out
}

/// Every caption word with its timeline time.
fn words(p: &Project) -> Vec<(String, f64, f64)> {
    p.tracks
        .iter()
        .flat_map(|t| &t.items)
        .filter_map(|i| match &i.body {
            ItemBody::Caption(c) => Some((i.start, c)),
            _ => None,
        })
        .flat_map(|(at, c)| {
            c.words
                .iter()
                .map(move |w| (w.text.clone(), at + w.start, at + w.end))
        })
        .collect()
}

/// Captions of one word every 0.4 s that says which second it is said at.
fn talk(edit: &mut Edit, until: f64) {
    let n = (until / 0.4) as usize;
    let pages: Vec<_> = (0..n.div_ceil(3))
        .map(|page| {
            let words: Vec<Word> = (page * 3..(page * 3 + 3).min(n))
                .map(|i| Word {
                    text: format!("w{i}"),
                    start: (i - page * 3) as f64 * 0.4,
                    end: (i - page * 3) as f64 * 0.4 + 0.3,
                    emphasis: false,
                })
                .collect();
            let length = words.last().unwrap().end;
            serde_json::json!({"id": format!("cap-{page}"), "start": page as f64 * 1.2,
                "duration": length, "type": "caption", "words": words})
        })
        .collect();
    edit.ops(serde_json::json!([{"op": "set", "path": "/tracks/3/items", "value": pages}]));
}

#[test]
fn a_freeze_holds_the_frame_before_it_and_keeps_everything_on_its_moment() {
    let Some(mut edit) = Edit::new(Canvas::new(320, 180)) else {
        return;
    };
    let clip = edit.add("box.mov", BOX, AssetRole::Source);
    let song = edit.add(
        "song.wav",
        "-f lavfi -i sine=f=200:d=9:r=48000",
        AssetRole::Music,
    );
    edit.ops(serde_json::json!([
        {"op": "add_clip", "asset": clip},
        {"op": "add_clip", "asset": clip, "src_in": 1.0, "duration": 1.0},
        {"op": "add_text", "text": "Title", "start": 1.0, "duration": 2.0, "position": {"x": 0.5, "y": 0.9}},
        {"op": "add_clip", "asset": song, "track": "music", "start": 0.0, "duration": 5.0},
        {"op": "add_marker", "at": 3.0, "note": "after"}
    ]));
    talk(&mut edit, 5.0);
    let before = &edit.p;

    let made = edit.run(|job, p| freeze(job, p, "clip-1", 1.95, 1.5));
    let after = &made.project;
    // Frame 58 is on screen, between two words. The video plays up to it, holds it and goes on
    // with frame 59.
    let cut = 59.0 / FPS;
    let held = edit.seen(after, cut + 0.7);
    let (most, _) = difference(&edit.seen(after, cut - 0.5 / FPS), &held);
    assert!(
        most <= 3,
        "the still is {most} of 255 off the frame before it"
    );
    for (t, frame) in [
        (cut - 0.5 / FPS, 58.0),
        (cut + 1.5 + 0.5 / FPS, 59.0),
        (4.0 + 1.0, 105.0),
    ] {
        assert!((edit.frame(after, t) - frame).abs() < 0.2, "at {t}");
    }
    assert!((after.duration() - before.duration() - 1.5).abs() < 1e-6);
    // Words still start on the picture they started on.
    for ((word, was, was_end), (_, is, is_end)) in words(before).into_iter().zip(words(after)) {
        let (then, now) = (edit.frame(before, was + 0.01), edit.frame(after, is + 0.01));
        assert!(
            (then - now).abs() < 0.6,
            "{word} was on frame {then} and is on {now}"
        );
        assert!(
            was_end <= cut || (is_end - was_end - 1.5).abs() < 1e-6,
            "{word}"
        );
        assert!((is - made.moved.start(was)).abs() < 1e-9, "{word}");
    }
    // The title over the cut and the music last through the freeze.
    let title = after.item("text-1").unwrap();
    assert_eq!((title.start, title.duration), (1.0, 3.5));
    let bed = after.tracks.iter().find(|t| t.id == "music").unwrap();
    assert_eq!((bed.items.len(), bed.items[0].duration), (1, 6.5));
    assert_eq!(after.markers[0].at, 4.5);
    assert!(after.item(&made.items[0]).unwrap().clip().unwrap().muted);

    // On the first and on the last frame no one-frame clip is left over.
    for (at, frame, order) in [(0.0, 0.0, 0), (4.0 - 0.01, 119.0, 1)] {
        let made = edit.run(|job, p| freeze(job, p, "clip-1", at, 1.0));
        let main = &made.project.main().items;
        assert_eq!((main.len(), main[order].duration), (3, 1.0));
        assert_eq!(main[order].id, made.items[0]);
        let t = main[order].start + 0.5;
        assert!((edit.frame(&made.project, t) - frame).abs() < 0.2);
    }
}

#[test]
fn a_freeze_does_not_jump_under_a_crop_a_zoom_and_a_grade() {
    // Wide footage in a tall canvas, in the middle of an eased punch-in with a look on it.
    let Some(mut edit) = Edit::new(Canvas::new(360, 640)) else {
        return;
    };
    let clip = edit.add(
        "test.mov",
        "-f lavfi -i testsrc2=s=426x240:r=30:d=3 -c:v libx264 -crf 10 -pix_fmt yuv420p -f mov",
        AssetRole::Source,
    );
    edit.ops(serde_json::json!([
        {"op": "add_clip", "asset": clip},
        {"op": "patch", "item": "clip-1", "patch": {
            "focus": {"x": 0.41, "y": 0.5}, "grade": {"look": "teal", "vignette": 0.5},
            "zooms": [{"at": 1.0, "duration": 1.6, "scale": 1.4, "ease": 0.5, "focus": {"x": 0.45, "y": 0.4}}]}},
        {"op": "set", "path": "/look/preset", "value": "warm"},
        {"op": "add_clip", "asset": clip, "track": "broll", "start": 1.2, "duration": 1.5, "src_in": 0.5,
            "frame": {"x": 0.6, "y": 0.05, "w": 0.35, "h": 0.2}}
    ]));
    let step = 1.0 / FPS;
    let shown = 39.0 * step;
    // The clip as it is, and mirrored, with a crop of its own, and whole inside that crop.
    let crop = serde_json::json!({"x": 0.1, "y": 0.05, "w": 0.62, "h": 0.8});
    let plain = edit.p.clone();
    for patch in [
        serde_json::json!({"flip_x": true}),
        serde_json::json!({"crop": crop}),
        serde_json::json!({"crop": crop, "flip_x": true, "fit": "contain"}),
    ] {
        edit.p = plain.clone();
        edit.ops(serde_json::json!([{"op": "patch", "item": "clip-1", "patch": patch}]));
        let made = edit.run(|job, p| freeze(job, p, "clip-1", shown, 1.0));
        let held = edit.seen(&made.project, shown + 5.0 * step);
        let (most, off) = difference(&edit.seen(&edit.p, shown), &held);
        // Where a letterboxed picture ends may be off by part of a pixel, on both of its edges.
        let edges = patch.get("fit").is_some();
        assert!(
            if edges {
                off < 0.3
            } else {
                most <= 8 && off < 0.05
            },
            "{patch}: {most} of 255 off, {off} on average"
        );
    }
    edit.p = plain;
    let made = edit.run(|job, p| freeze(job, p, "clip-1", shown, 1.0));
    let after = &made.project;
    let before = edit.seen(&edit.p, shown);
    let cut = shown + step;
    for (what, t) in [
        ("last frame", shown),
        ("still", cut + step),
        ("end", cut + 1.0 - step),
    ] {
        let (most, off) = difference(&before, &edit.seen(after, t));
        assert!(
            most <= 6 && off < 0.05,
            "{what}: {most} of 255 off, {off} on average"
        );
    }
    // Then it goes on, footage in the corner and zoom included, exactly where it was.
    for k in [1.0, 5.0, 20.0] {
        let (most, off) = difference(
            &edit.seen(&edit.p, shown + k * step),
            &edit.seen(after, shown + k * step + 1.0),
        );
        assert!(
            most <= 6 && off < 0.05,
            "{k} frames later: {most} of 255 off, {off} on average"
        );
    }
}

#[test]
fn a_reversed_clip_starts_with_its_last_frame_and_turns_back() {
    let Some(mut edit) = Edit::new(Canvas::new(320, 180)) else {
        return;
    };
    let clip = edit.add("box.mov", BOX, AssetRole::Source);
    edit.ops(serde_json::json!([
        {"op": "add_clip", "asset": clip, "src_in": 0.2, "duration": 3.0},
        {"op": "patch", "item": "clip-1", "patch": {"zooms": [{"at": 2.0, "duration": 0.5, "scale": 1.5, "ease": 0.0}]}}
    ]));
    let made = edit.run(|job, p| reverse(job, p, "clip-1", true));
    // Frames 6 to 95 in the opposite order, also where one piece ends and the next begins.
    for n in [0, 1, 40, 41, 42, 47, 48, 49, 88, 89] {
        let t = f64::from(n) / FPS;
        let mirror = f64::from(89 - n) / FPS;
        let (_, off) = difference(&edit.seen(&made.project, t), &edit.seen(&edit.p, mirror));
        assert!(off < 0.6, "frame {n} is {off} of 255 off");
    }
    assert!((edit.frame(&made.project, 0.0) - 95.0).abs() < 0.2);
    // The beep ran from 0.3 to 0.35 s of the clip.
    let beeps = begins(&heard(&made.project, &edit.dir), 0.1);
    assert!(
        beeps.len() == 1 && (beeps[0] - 2.65).abs() < 0.01,
        "{beeps:?}"
    );

    // Cut a second off the front, then turn it back: frames 6 to 65 forwards.
    let mut trimmed = made.project.clone();
    ops::apply(
        &mut trimmed,
        &Op::Trim {
            item: "clip-1".into(),
            start: Some(1.0),
            end: None,
        },
    )
    .unwrap();
    let edit = Edit { p: trimmed, ..edit };
    let back = edit.run(|job, p| reverse(job, p, "clip-1", false));
    for (t, frame) in [(0.0, 6.0), (59.0 / FPS, 65.0)] {
        assert!((edit.frame(&back.project, t) - frame).abs() < 0.2, "at {t}");
    }
    let clip = back.project.item("clip-1").unwrap().clip().unwrap();
    assert_eq!(clip.asset, "asset-1");
    // Silent when nobody asks for the sound.
    let silent = Edit {
        p: back.project,
        ..edit
    };
    let made = silent.run(|job, p| reverse(job, p, "clip-1", false));
    assert!(begins(&heard(&made.project, &silent.dir), 0.01).is_empty());
}

#[test]
fn a_fast_clip_at_sixty_frames_reverses_to_the_frames_it_showed() {
    let Some(mut edit) = Edit::new(Canvas::new(320, 180)) else {
        return;
    };
    let sixty = BOX.replace(
        "r=30:d=4 -f lavfi -i color=c=white",
        "r=60:d=4 -f lavfi -i color=c=white",
    );
    let clip = edit.add("sixty.mov", &sixty, AssetRole::Source);
    for (src_in, speed) in [(0.0, 3.0), (0.4, 1.7), (1.0, 0.6)] {
        edit.p.main_mut().items.clear();
        edit.ops(serde_json::json!([
            {"op": "add_clip", "asset": clip, "src_in": src_in, "duration": 1.0},
        ]));
        let id = edit.p.main().items[0].id.clone();
        edit.p.item_mut(&id).unwrap().clip_mut().unwrap().speed = speed;
        let made = edit.run(|job, p| reverse(job, p, &id, false));
        for n in [0, 1, 13, 28, 29] {
            let (t, mirror) = (f64::from(n) / FPS, f64::from(29 - n) / FPS);
            let (is, was) = (edit.frame(&made.project, t), edit.frame(&edit.p, mirror));
            assert!(
                (is - was).abs() < 0.6,
                "{speed}x, frame {n}: {is}, not {was}"
            );
        }
        let made = Edit {
            p: made.project,
            ws: edit.ws.clone(),
            dir: edit.dir.clone(),
            _tmp: tempfile::tempdir().unwrap(),
        };
        let back = made.run(|job, p| reverse(job, p, &id, false)).project;
        let src_in_now = back.item(&id).unwrap().clip().unwrap().src_in;
        assert!(
            (src_in_now - src_in).abs() < 1e-6,
            "{src_in_now}, not {src_in}"
        );
    }
}

#[test]
fn a_ramp_keeps_both_ends_and_takes_the_captions_along() {
    let Some(mut edit) = Edit::new(Canvas::new(320, 180)) else {
        return;
    };
    let clip = edit.add("box.mov", BOX, AssetRole::Source);
    edit.ops(serde_json::json!([
        {"op": "add_clip", "asset": clip, "src_in": 0.5, "duration": 0.5},
        {"op": "add_clip", "asset": clip},
        {"op": "add_clip", "asset": clip, "src_in": 2.0, "duration": 1.0},
        {"op": "add_text", "text": "Later", "start": 4.6, "duration": 0.4}
    ]));
    talk(&mut edit, 5.4);
    let transcript = Transcript {
        asset: clip.clone(),
        provider: "test".into(),
        language: None,
        duration: 4.0,
        words: vec![TranscriptWord {
            text: "beep".into(),
            start: 0.5,
            end: 0.55,
            confidence: None,
        }],
    };
    transcript.save(&edit.dir.join("transcript.json")).unwrap();
    for (curve, longer) in Curve::ALL.map(|c| (c, c == Curve::SlowMiddle)) {
        let made = edit.run(|job, p| ramp(job, p, "clip-2", Some(curve), Strength::Medium, false));
        let after = &made.project;
        let (start, end) = {
            let item = after.item("clip-2").unwrap();
            (item.start, item.end())
        };
        assert_eq!(start, 0.5);
        assert_eq!(end - start > 4.0, longer, "{curve:?} lasts {}", end - start);
        // The first and the last frame are the clip's own, and it never runs backwards.
        let frames = ((end - start) * FPS).round() as usize;
        let seen: Vec<f64> = (0..frames)
            .step_by(7)
            .chain([frames - 1])
            .map(|n| edit.frame(after, start + n as f64 / FPS))
            .collect();
        assert!(
            seen[0].abs() < 0.2 && (seen[seen.len() - 1] - 119.0).abs() < 0.2,
            "{seen:?}"
        );
        assert!(seen.is_sorted(), "{curve:?}: {seen:?}");
        // Each word starts where the map says, on the picture it started on.
        assert_eq!(made.moved.end(4.5), end);
        for ((word, was, _), (_, is, _)) in words(&edit.p).into_iter().zip(words(after)) {
            assert!((is - made.moved.start(was)).abs() < 1e-9);
            if was > 0.6 && was < 4.4 {
                let (then, now) = (
                    edit.frame(&edit.p, was + 0.001),
                    edit.frame(after, is + 0.001),
                );
                assert!(
                    (then - now).abs() < 3.0,
                    "{curve:?}, {word}: frame {then}, now {now}"
                );
            }
        }
        let title = after.item("text-1").unwrap();
        assert!((title.start - end - 0.1).abs() < 1e-9 && (title.duration - 0.4).abs() < 1e-9);
        // The beep at 0.5 s of the clip is heard where the map puts it, and so is its word.
        let beep = made.moved.start(1.0);
        let beeps = begins(&heard(after, &edit.dir), 0.1);
        assert!(
            beeps.iter().any(|t| (t - beep).abs() < 0.03),
            "{beeps:?}, not {beep}"
        );
        let known = Transcript::load(&edit.dir.join(format!(
            "transcript-{}.json",
            after.item("clip-2").unwrap().clip().unwrap().asset
        )));
        assert!((known.unwrap().words[0].start - (beep - start)).abs() < 1e-6);
        assert!(crate::captions::build(after, &transcript).len() == 1);

        // Another curve starts from the recording again, and none brings the first edit back.
        let ramped = Edit {
            _tmp: tempfile::tempdir().unwrap(),
            ws: edit.ws.clone(),
            dir: edit.dir.clone(),
            p: made.project,
        };
        let other = ramped.run(|job, p| {
            ramp(
                job,
                p,
                "clip-2",
                Some(Curve::FastIn),
                Strength::Medium,
                false,
            )
        });
        let once = edit.run(|job, p| {
            ramp(
                job,
                p,
                "clip-2",
                Some(Curve::FastIn),
                Strength::Medium,
                false,
            )
        });
        assert_eq!(
            other.project.item("clip-2").unwrap().clip(),
            once.project.item("clip-2").unwrap().clip()
        );
        let none = ramped.run(|job, p| ramp(job, p, "clip-2", None, Strength::Medium, false));
        for (a, b) in words(&edit.p).iter().zip(words(&none.project)) {
            assert!(
                (a.1 - b.1).abs() < 1e-3 && (a.2 - b.2).abs() < 1e-3,
                "{a:?} {b:?}"
            );
        }
        assert_eq!(
            edit.p.item("clip-2").unwrap().clip(),
            none.project.item("clip-2").unwrap().clip()
        );
    }
}

#[test]
fn a_ramp_leaves_a_voice_over_and_its_captions_alone() {
    let Some(mut edit) = Edit::new(Canvas::new(320, 180)) else {
        return;
    };
    let clip = edit.add("box.mov", BOX, AssetRole::Broll);
    let voice = edit.add(
        "voice.wav",
        "-f lavfi -i sine=f=300:d=6:r=48000",
        AssetRole::Voice,
    );
    edit.ops(serde_json::json!([
        {"op": "add_clip", "asset": clip, "track": "main", "duration": 3.217},
        {"op": "add_clip", "asset": clip, "track": "main", "duration": 2.0},
        {"op": "add_clip", "asset": voice, "track": "music", "start": 0.0, "duration": 5.2}
    ]));
    talk(&mut edit, 5.0);
    let made =
        edit.run(|job, p| ramp(job, p, "clip-1", Some(Curve::Pulse), Strength::Strong, true));
    let mut rest = made.project.clone();
    rest.assets.clone_from(&edit.p.assets);
    *rest.item_mut("clip-1").unwrap() = edit.p.item("clip-1").unwrap().clone();
    assert_eq!(rest, edit.p, "only the clip changed");
    assert_eq!(made.project.item("clip-1").unwrap().duration, 3.217);
    assert!((edit.frame(&made.project, 3.2) - 96.0).abs() < 1.2);
    // There is more in the file than the clip shows, so it can still be made longer.
    let mut longer = made.project;
    longer.main_mut().items.truncate(1);
    longer.item_mut("clip-1").unwrap().duration = 3.7;
    let frame = edit.frame(&longer, 3.6);
    assert!((frame - 108.0).abs() < 1.2, "{frame}");
}

/// Saves what is said in a recording, words of 0.3 s, as if VeeCut had listened to it.
fn listened(edit: &Edit, asset: &str, words: &[(&str, f64)]) -> Transcript {
    let transcript = Transcript {
        asset: asset.into(),
        provider: "test".into(),
        language: None,
        duration: 4.0,
        words: words
            .iter()
            .map(|(text, start)| TranscriptWord {
                text: (*text).into(),
                start: *start,
                end: start + 0.3,
                confidence: None,
            })
            .collect(),
    };
    let file = edit.dir.join(format!("transcript-{asset}.json"));
    transcript.save(&file).unwrap();
    transcript
}

#[test]
fn a_ramp_and_a_reverse_take_the_captions_of_their_own_clip_along() {
    let Some(mut edit) = Edit::new(Canvas::new(320, 180)) else {
        return;
    };
    let clip = edit.add("box.mov", BOX, AssetRole::Source);
    let voice = edit.add(
        "voice.wav",
        "-f lavfi -i sine=f=300:d=2:r=48000",
        AssetRole::Voice,
    );
    // Somebody else begins to talk over the end of the clip.
    edit.ops(serde_json::json!([
        {"op": "add_clip", "asset": clip, "track": "main", "duration": 4.0},
        {"op": "add_clip", "asset": clip, "track": "main", "duration": 1.0, "src_in": 3.0},
        {"op": "add_clip", "asset": voice, "track": "music", "start": 3.0, "duration": 2.0}
    ]));
    let own = [
        ("one", 0.3),
        ("two", 0.8),
        ("three", 1.3),
        ("four", 1.8),
        ("five", 2.3),
    ];
    let said = [
        listened(&edit, &clip, &own),
        listened(&edit, &voice, &[("over", 0.2), ("this", 1.0)]),
    ];
    crate::captions::apply(&mut edit.p, &said).unwrap();
    assert_eq!(words(&edit.p).len(), 7);

    let made = edit.run(|job, p| {
        ramp(
            job,
            p,
            "clip-1",
            Some(Curve::FastIn),
            Strength::Strong,
            true,
        )
    });
    let after = words(&made.project);
    let mut furthest = 0.0f64;
    for ((word, was, _), (_, is, _)) in words(&edit.p).into_iter().zip(&after) {
        if own.iter().any(|(own, _)| *own == word) {
            let (then, now) = (edit.frame(&edit.p, was), edit.frame(&made.project, *is));
            assert!(
                (then - now).abs() < 1.6,
                "{word}: frame {then} and now {now}"
            );
            furthest = furthest.max((was - is).abs());
        } else {
            assert!((was - is).abs() < 1e-6, "{word} moved from {was} to {is}");
        }
    }
    assert!(furthest > 0.2, "the ramp moves words by {furthest} s");

    // Backwards nobody can read along. Forwards again the captions are back.
    let made = edit.run(|job, p| reverse(job, p, "clip-1", true));
    let left: Vec<String> = words(&made.project).into_iter().map(|w| w.0).collect();
    assert_eq!(left, ["over", "this"]);
    let backwards = Edit {
        p: made.project,
        ..edit
    };
    let back = backwards.run(|job, p| reverse(job, p, "clip-1", true));
    let starts = |p: &Project| words(p).into_iter().map(|w| (w.0, w.1)).collect::<Vec<_>>();
    let again = starts(&back.project);
    assert_eq!(again.len(), 7, "{again:?}");
    for ((word, at), (_, source)) in again.iter().zip(own) {
        assert!((at - source).abs() < 0.01, "{word} at {at}");
    }
}

#[test]
fn a_freeze_at_the_edge_of_a_clip_takes_its_move_along() {
    let Some(mut edit) = Edit::new(Canvas::new(320, 180)) else {
        return;
    };
    let clip = edit.add("box.mov", BOX, AssetRole::Source);
    edit.ops(serde_json::json!([
        {"op": "add_clip", "asset": clip},
        {"op": "patch", "item": "clip-1", "patch":
            {"anim": {"enter": "slide_up", "exit": "fade", "seconds": 0.3}}}
    ]));
    use crate::project::Anim;
    for (at, still, clip) in [
        (0.0, (Anim::SlideUp, Anim::None), (Anim::None, Anim::Fade)),
        (4.0, (Anim::None, Anim::Fade), (Anim::SlideUp, Anim::None)),
    ] {
        let made = edit.run(|job, p| freeze(job, p, "clip-1", at, 1.0));
        let moves = |id: &str| {
            let item = made.project.item(id).unwrap();
            let anim = item.clip().unwrap().anim.as_ref().unwrap();
            (anim.enter, anim.exit)
        };
        assert_eq!((moves(&made.items[0]), moves("clip-1")), (still, clip));
    }
}

#[test]
fn a_ramped_sound_has_no_clicks_and_keeps_its_pitch() {
    if media::ffmpeg().is_err() {
        return;
    }
    let tone = tempfile::Builder::new().suffix(".wav").tempfile().unwrap();
    let mut cmd = media::ffmpeg_command().unwrap();
    let args = "-y -f lavfi -i sine=f=440:d=4:r=48000 -af volume=4 -ac 2";
    media::run(cmd.args(args.split(' ')).arg(tone.path())).unwrap();
    let level = 0.5;
    let source = sound::Pcm::read(tone.path(), 0.0, 4.0).unwrap();
    // From normal speed to five times and back.
    let len = 48_000 * 2;
    let place = |n: f64| {
        let u = n / len as f64;
        (u - 0.35 * (std::f64::consts::TAU * u).sin() / std::f64::consts::TAU) * 4.0 * 48_000.0
    };
    let out = tempfile::Builder::new().suffix(".wav").tempfile().unwrap();
    sound::save(&source.follow(len, place).unwrap(), out.path()).unwrap();
    let pcm = media::pcm_mono(out.path(), 48_000, None).unwrap();
    assert_eq!(pcm.len(), len);
    // A sine this loud steps this much from one sample to the next, and a click much more.
    let steepest = std::f32::consts::TAU * 440.0 / 48_000.0 * level;
    let jump = pcm
        .windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .fold(0.0, f32::max);
    assert!(
        jump < steepest * 1.6,
        "a step of {jump}, a sine makes {steepest}"
    );
    let crossings = pcm.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count();
    let pitch = crossings as f64 / 2.0;
    assert!((pitch - 440.0).abs() < 6.0, "{pitch} Hz");
    let loud = (pcm.iter().map(|s| s * s).sum::<f32>() / len as f32).sqrt();
    assert!(
        (loud / (level / 2f32.sqrt()) - 1.0).abs() < 0.1,
        "level {loud}"
    );
}

#[test]
fn a_detached_sound_is_heard_exactly_as_before() {
    let Some(mut edit) = Edit::new(Canvas::new(320, 180)) else {
        return;
    };
    let clip = edit.add(
        "talk.mov",
        "-f lavfi -i color=c=gray:s=64x36:r=30:d=14 \
         -f lavfi -i aevalsrc=0.4*sin(2*PI*(200+60*t)*t)*(0.6+0.4*sin(9*t)):d=14:s=48000 \
         -c:v libx264 -c:a pcm_s16le -shortest -f mov",
        AssetRole::Source,
    );
    let song = edit.add(
        "song.wav",
        "-f lavfi -i sine=f=90:d=9:r=48000",
        AssetRole::Music,
    );
    edit.ops(serde_json::json!([
        {"op": "add_clip", "asset": clip, "src_in": 11.0, "duration": 2.0},
        {"op": "add_clip", "asset": clip, "src_in": 1.0, "duration": 3.0},
        {"op": "patch", "item": "clip-2", "patch": {"volume": 0.7, "speed": 1.5, "fade_out": 0.4,
            "clean": 0.5, "voice": "deep", "transition": {"kind": "crossfade", "duration": 0.5}}},
        {"op": "add_clip", "asset": song, "track": "music", "start": 0.0, "duration": 4.0}
    ]));
    let made = edit.run(|job, p| sound::sound(job, p, "clip-2"));
    assert!(made.project.item("clip-2").unwrap().clip().unwrap().muted);
    let (was, is) = (heard(&edit.p, &edit.dir), heard(&made.project, &edit.dir));
    assert_eq!(was.len(), is.len());
    let off = was
        .iter()
        .zip(&is)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0, f32::max);
    // The crossfade's other side fades a little differently: the first clip no longer meets a
    // sound on its own track.
    assert!(off < 0.02, "{off}");
    // It holds more of the recording than the picture shows, for a sound that leads or lingers.
    let item = made.project.item(&made.items[0]).unwrap();
    let asset = made.project.asset(&item.clip().unwrap().asset).unwrap();
    assert!((asset.duration - 14.0).abs() < 0.1, "{}", asset.duration);
    let again = Edit {
        p: made.project,
        ..edit
    };
    assert!(
        again
            .stopped_at(2.0, |job, p| sound::sound(job, p, "clip-2"))
            .is_err()
    );
}

#[test]
fn a_sound_that_begins_during_a_crossfade_is_heard_once() {
    let Some(mut edit) = Edit::new(Canvas::new(320, 180)) else {
        return;
    };
    let clip = edit.add(
        "word.mov",
        "-f lavfi -i color=c=gray:s=64x36:r=30:d=4 \
         -f lavfi -i aevalsrc=0.5*sin(880*PI*t)*between(t\\,1.5\\,1.6):d=4:s=48000 \
         -c:v libx264 -c:a pcm_s16le -shortest -f mov",
        AssetRole::Source,
    );
    // A pause of 0.3 s was cut out, and the clip before it lends 0.5 s to the crossfade.
    edit.ops(serde_json::json!([
        {"op": "add_clip", "asset": clip, "duration": 1.6},
        {"op": "add_clip", "asset": clip, "src_in": 1.4, "duration": 2.0},
        {"op": "patch", "item": "clip-2",
            "patch": {"transition": {"kind": "crossfade", "duration": 0.5}, "over_still": false}}
    ]));
    let once = |p: &Project| {
        let found = begins(&heard(p, &edit.dir), 0.02);
        assert!(
            found.len() == 1 && (found[0] - 1.2).abs() < 0.01,
            "{found:?}"
        );
    };
    once(&edit.p);
    let apart = edit.run(|job, p| sound::sound(job, p, "clip-1"));
    once(&apart.project);
}

/// A pointer that comes to a button in the top right corner and trembles there, words that are typed
/// below, and somebody who moves in the other corner all the time.
#[test]
fn a_zoom_on_a_screen_finds_the_pointer() {
    let Some(mut edit) = Edit::new(Canvas::new(320, 180)) else {
        return;
    };
    let screen = edit.add(
        "screen.mp4",
        "-f lavfi -i color=c=gray:s=640x360:r=30:d=10 -f lavfi -i color=c=white:s=8x12:r=30:d=10 \
         -f lavfi -i color=c=yellow:s=24x20:r=30:d=10 -f lavfi -i testsrc2=s=80x80:r=30:d=10 \
         -filter_complex [0][3]overlay=x=8:y=272[a];[a][2]overlay=x=120+mod(t\\,3)*120:y=310[b];[b][1]overlay=x=if(lt(t\\,4)\\,300\\,572+3*mod(floor(t*5)\\,2)):y=if(lt(t\\,4)\\,180\\,50) \
         -pix_fmt yuv420p",
        AssetRole::Source,
    );
    let file = edit.p.asset_path(&edit.dir, edit.p.asset(&screen).unwrap());
    let there = |from, to| super::on_screen(&file, (from, to)).unwrap().unwrap();
    let point = there(4.5, 6.5);
    assert!(
        (point.x - 0.9).abs() < 0.04 && (point.y - 0.155).abs() < 0.04,
        "{point:?}"
    );
}

/// Writes a 640x360 video of a big textured picture seen through a window that `at` moves, with a
/// person-sized plain box walking through it. A small white square is part of the picture.
fn shaky(file: &Path, frames: usize, at: impl Fn(usize) -> (f64, f64, f64)) {
    let (w, h) = (640usize, 360usize);
    // Smooth blobs, the same every time.
    let big = |x: f64, y: f64| {
        let wave = |f: f64, a: f64, b: f64| ((x * a + y * b) * f).sin();
        let mark = (x - 60.0).abs() < 7.0 && (y + 90.0).abs() < 7.0;
        if mark {
            return 255.0;
        }
        90.0 + 25.0 * wave(0.11, 1.0, 0.4)
            + 25.0 * wave(0.17, -0.3, 1.0)
            + 20.0 * wave(0.07, 0.8, -0.9)
    };
    let mut cmd = media::ffmpeg_command().unwrap();
    let args = "-y -f rawvideo -pix_fmt gray -s 640x360 -r 30 -i pipe:0 -c:v libx264 -crf 10 -pix_fmt yuv420p";
    let mut child = cmd
        .args(args.split(' '))
        .arg(file)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut px = vec![0u8; w * h];
    for n in 0..frames {
        let (dx, dy, turn) = at(n);
        let (sin, cos) = turn.sin_cos();
        let walk = -330.0 + n as f64 * 6.0;
        for (i, px) in px.iter_mut().enumerate() {
            let (x, y) = ((i % w) as f64 - 319.5, (i / w) as f64 - 179.5);
            let person = (x - walk).abs() < 60.0 && y > -60.0;
            *px = if person {
                (60.0 + 40.0 * (y * 0.2 + n as f64).sin()) as u8
            } else {
                big(cos * x - sin * y + dx, sin * x + cos * y + dy) as u8
            };
        }
        input.write_all(&px).unwrap();
    }
    drop(input);
    assert!(child.wait().unwrap().success());
}

/// Where the white square is on each frame, and how much it jumps about beyond a slow drift.
fn jumps(edit: &Edit, p: &Project, frames: usize) -> f64 {
    let at: Vec<(f64, f64)> = (0..frames)
        .map(|n| middle(&edit.seen(p, n as f64 / FPS)).expect("the square is in view"))
        .collect();
    let steps: Vec<(f64, f64)> = at
        .windows(2)
        .map(|w| (w[1].0 - w[0].0, w[1].1 - w[0].1))
        .collect();
    (steps.iter().map(|s| s.0 * s.0 + s.1 * s.1).sum::<f64>() / steps.len() as f64).sqrt()
}

#[test]
fn a_shaky_shot_gets_steady_whoever_walks_through_it() {
    let Some(mut edit) = Edit::new(Canvas::new(640, 360)) else {
        return;
    };
    let file = edit.ws.inbox().join("shaky.mp4");
    let frames = 100;
    shaky(&file, frames, |n| {
        let t = n as f64 / FPS;
        let s = |f: f64, p: f64| (std::f64::consts::TAU * f * t + p).sin();
        (
            7.0 * s(2.3, 0.0) + 3.0 * s(5.1, 1.0),
            5.0 * s(1.9, 2.0) + 3.0 * s(6.3, 0.3),
            0.012 * s(1.7, 0.7),
        )
    });
    let asset = edit
        .ws
        .add_asset(&mut edit.p, &edit.dir, &file, AssetRole::Source)
        .unwrap();
    edit.ops(serde_json::json!([{"op": "add_clip", "asset": asset}]));
    let before = jumps(&edit, &edit.p, frames);
    let made = edit.run(|job, p| steady(job, p, "clip-1", Some(Strength::Medium)));
    let after = jumps(&edit, &made.project, frames);
    assert!(
        after < before * 0.3,
        "{before} pixels a frame, still {after}"
    );
    let clip = made.project.item("clip-1").unwrap().clip().unwrap().clone();
    let Some(Tool::Steady {
        before,
        after,
        zoom,
        ..
    }) = made_from(&made.project, &edit.dir, &clip.asset).map(|m| m.tool)
    else {
        panic!("no record");
    };
    assert!(after < before * 0.3, "measured {before}, then {after}");
    assert!((1.0..=1.12).contains(&zoom), "{zoom}");

    // A steady shot is left as it is, a stronger try starts from the recording, off goes back.
    let steadied = Edit {
        p: made.project,
        ..edit
    };
    let strong = steadied.run(|job, p| steady(job, p, "clip-1", Some(Strength::Strong)));
    let strong = strong
        .project
        .item("clip-1")
        .unwrap()
        .clip()
        .unwrap()
        .asset
        .clone();
    assert_eq!(
        made_from(
            &steadied
                .run(|job, p| steady(job, p, "clip-1", Some(Strength::Strong)))
                .project,
            &steadied.dir,
            &strong
        )
        .unwrap()
        .asset,
        asset
    );
    let off = steadied.run(|job, p| steady(job, p, "clip-1", None));
    assert_eq!(
        off.project.item("clip-1").unwrap().clip().unwrap().asset,
        asset
    );
    let still = steadied.ws.inbox().join("still.mp4");
    shaky(&still, 30, |_| (0.0, 0.0, 0.0));
    let mut calm = Edit {
        p: Project::new("c", VideoKind::Vlog, Canvas::new(640, 360)),
        ..steadied
    };
    let asset = calm
        .ws
        .add_asset(&mut calm.p, &calm.dir, &still, AssetRole::Source)
        .unwrap();
    calm.ops(serde_json::json!([{"op": "add_clip", "asset": asset}]));
    let error = calm
        .stopped_at(2.0, |job, p| {
            steady(job, p, "clip-1", Some(Strength::Medium))
        })
        .unwrap_err();
    assert!(format!("{error:#}").contains("steady already"), "{error:#}");
}

#[test]
fn a_frozen_picture_is_framed_like_the_clips_beside_it() {
    let Some(mut edit) = Edit::new(Canvas::new(180, 320)) else {
        return;
    };
    let clip = edit.add("box.mov", BOX, AssetRole::Source);
    edit.ops(serde_json::json!([
        {"op": "add_clip", "asset": clip},
        {"op": "patch", "item": "clip-1", "patch": {"fit": "contain"}},
    ]));
    let frozen = edit.run(|job, p| freeze(job, p, "clip-1", 3.0, 1.0));
    let edit = Edit {
        p: frozen.project,
        ..edit
    };
    let still = frozen.items[0].clone();
    let made = edit.run(|job, p| follow(job, p, "clip-1"));
    let mut p = made.project;
    let reframed = stills(&p, &edit.dir, &made.items);
    ops::apply_all(&mut p, &reframed).unwrap();
    let start = p.item(&still).unwrap().start;
    let at = |t: f64| middle(&edit.seen(&p, t)).expect("the box shows");
    let (before, held) = (at(start - 1.0 / FPS), at(start + 0.5));
    let jump = (before.0 - held.0).hypot(before.1 - held.1);
    assert!(jump < 6.0, "from {before:?} to {held:?}");
}

#[test]
fn a_tall_crop_follows_what_moves_and_stays_when_it_does_not() {
    let Some(mut edit) = Edit::new(Canvas::new(180, 320)) else {
        return;
    };
    let clip = edit.add("box.mov", BOX, AssetRole::Source);
    edit.ops(serde_json::json!([{"op": "add_clip", "asset": clip}]));
    // The box crosses 240 of 320 pixels; a tall crop shows 101 of them.
    let made = edit.run(|job, p| follow(job, p, "clip-1"));
    for n in (0..120).step_by(10) {
        let (x, _) = middle(&edit.seen(&made.project, f64::from(n) / FPS))
            .unwrap_or_else(|| panic!("the box is gone at frame {n}"));
        assert!((20.0..=160.0).contains(&x), "at {x} of 180 on frame {n}");
    }
    // In a canvas that shows the whole picture the clip is itself again, whoever changes the shape.
    let mut wide = Edit {
        p: made.project.clone(),
        ..edit
    };
    wide.p.canvas = Canvas::new(320, 180);
    let (whole, clips) = let_go(&wide.ws, &wide.dir, &wide.p).unwrap();
    assert_eq!(clips, ["clip-1"]);
    let own = |p: &Project| p.item("clip-1").unwrap().clip().unwrap().asset.clone();
    assert_eq!(own(&whole), clip);
    let asked = wide.run(|job, p| follow(job, p, "clip-1"));
    assert_eq!(own(&asked.project), clip);
    // A speaker that was cut out of the whole picture would show twice over a part of it.
    let before = {
        let mut p = whole;
        p.canvas = Canvas::new(180, 320);
        p
    };
    let mut layered = Edit { p: before, ..wide };
    let before = layered.p.clone();
    let mut matte = layered.p.asset(&clip).unwrap().clone();
    (matte.id, matte.role) = ("matte".into(), AssetRole::Mask);
    layered.p.assets.push(matte);
    layered.ops(serde_json::json!([
        {"op": "add_clip", "asset": clip, "track": "broll", "start": 0.0, "duration": 2.0},
        {"op": "patch", "item": "clip-2", "patch": {"mask": {"asset": "matte"}}}
    ]));
    let refused = layered.stopped_at(f64::INFINITY, |job, p| follow(job, p, "clip-1"));
    assert!(refused.unwrap_err().to_string().contains("cut-out"));
    let edit = Edit {
        p: before,
        ..layered
    };
    // With a crop of its own the clip never shows what that left out, and gets it back.
    let mut cropped = Edit { ..edit };
    let whole = cropped.p.clone();
    cropped.ops(
        serde_json::json!([{"op": "patch", "item": "clip-1", "patch":
        {"crop": {"x": 0.25, "y": 0.0, "w": 0.75, "h": 1.0}}}]),
    );
    let inside = cropped.run(|job, p| follow(job, p, "clip-1"));
    let edge = |p: &Project, t| cropped.seen(p, t).pixel(1, 160).unwrap().red();
    assert_eq!(edge(&inside.project, 0.0), edge(&cropped.p, 0.0));
    for n in (40..120).step_by(10) {
        let (x, _) = middle(&cropped.seen(&inside.project, f64::from(n) / FPS))
            .unwrap_or_else(|| panic!("the box is gone at frame {n}"));
        assert!((10.0..=170.0).contains(&x), "at {x} of 180 on frame {n}");
    }
    let edit = Edit {
        p: whole,
        ..cropped
    };
    let again = Edit {
        p: made.project,
        ..edit
    };
    let twice = again.run(|job, p| follow(job, p, "clip-1"));
    assert_eq!(
        twice.project, again.p,
        "a second run starts from the recording"
    );

    let sway = again.ws.inbox().join("sway.mov");
    let mut cmd = media::ffmpeg_command().unwrap();
    let args = "-y -f lavfi -i color=c=0x303030:s=320x180:r=30:d=3 -f lavfi -i color=c=white:s=24x24:r=30:d=3 \
         -filter_complex [0][1]overlay=x=230+8*sin(n/3):y=80 -c:v libx264 -pix_fmt yuv420p";
    media::run(cmd.args(args.split_whitespace()).arg(&sway)).unwrap();
    let mut still = Edit {
        p: Project::new("s", VideoKind::Vlog, Canvas::new(180, 320)),
        ..again
    };
    let asset = still
        .ws
        .add_asset(&mut still.p, &still.dir, &sway, AssetRole::Source)
        .unwrap();
    still.ops(serde_json::json!([{"op": "add_clip", "asset": asset}]));
    let files = still.files();
    let made = still.run(|job, p| follow(job, p, "clip-1"));
    assert_eq!(still.files(), files, "a crop that stays needs no new file");
    let clip = made.project.item("clip-1").unwrap().clip().unwrap();
    let focus = clip.focus.unwrap();
    assert!((focus.x - 242.0 / 320.0).abs() < 0.06, "{focus:?}");
}

#[test]
fn cuts_land_on_the_beat_and_nothing_else_moves() {
    let Some(mut edit) = Edit::new(Canvas::new(320, 180)) else {
        return;
    };
    // A click every half second from 0.25 s on.
    let song = edit.add(
        "clicks.wav",
        "-f lavfi -i aevalsrc=0.8*sin(3000*t)*exp(-90*mod(t+0.25\\,0.5)):d=12:s=48000",
        AssetRole::Music,
    );
    let clip = edit.add("box.mov", BOX, AssetRole::Broll);
    let mut list = vec![
        serde_json::json!({"op": "add_clip", "asset": song, "track": "music",
        "start": 0.0, "duration": 9.0}),
    ];
    for _ in 0..5 {
        list.push(
            serde_json::json!({"op": "add_clip", "asset": clip, "track": "main",
            "src_in": 1.0, "duration": 1.6}),
        );
    }
    // The last clip starts with the first frame of its file: its cut can only move later.
    list.push(
        serde_json::json!({"op": "add_clip", "asset": clip, "track": "main", "duration": 1.6}),
    );
    edit.ops(serde_json::Value::Array(list));
    // A cut next to a made clip moves as easily.
    edit.p = edit.run(|job, p| reverse(job, p, "clip-4", false)).project;
    let file = edit.p.asset_path(&edit.dir, edit.p.asset(&song).unwrap());
    let found = beats(&edit.ws, &file).unwrap();
    assert!((found.tempo - 120.0).abs() < 1.0, "{}", found.tempo);
    assert_eq!(
        beats(&edit.ws, &file).unwrap(),
        found,
        "kept from the first time"
    );
    let on = on_timeline(&edit.p, &song, &found);
    let (made, count) = snap(&edit.p, &edit.dir, &on, (0.0, 8.0)).unwrap();
    assert_eq!((count.moved + count.on_beat, count.left), (5, 0));
    for item in &made.project.main().items[1..] {
        let off = (0..20)
            .map(|k| (item.start - 0.25 - f64::from(k) * 0.5).abs())
            .fold(9.0, f64::min);
        assert!(
            off < 0.03,
            "a cut at {} is {off} s off the beat",
            item.start
        );
    }
    // Each clip shows, at any moment both have it, the frame it showed there before.
    for t in [0.9, 2.4, 4.0, 5.6, 7.5] {
        let (was, is) = (edit.frame(&edit.p, t), edit.frame(&made.project, t));
        assert!((was - is).abs() < 0.3, "frame {was}, now {is} at {t}");
    }
    assert_eq!(made.project.duration(), edit.p.duration());
    let marked = mark_beats(&made.project, &on, (1.0, 3.0)).unwrap().project;
    let twice = mark_beats(&marked, &on, (1.0, 3.0)).unwrap().project;
    assert_eq!((marked.markers.len(), twice.markers.len()), (4, 4));
    assert!(snap(&made.project, &edit.dir, &on, (0.0, 8.0)).is_err());

    // A freeze begins and ends on the frame it holds, so its cuts stay.
    let frozen = edit
        .run(|job, p| freeze(job, p, "clip-3", 2.4, 0.5))
        .project;
    let (_, count) = snap(&frozen, &edit.dir, &on, (0.0, 4.0)).unwrap();
    assert_eq!((count.moved + count.on_beat, count.left), (2, 2));

    // A cut inside somebody's word stays, with captions and without them.
    let silent = edit.p.clone();
    talk(&mut edit, 9.0);
    let left = |p: &Project| snap(p, &edit.dir, &on, (0.0, 8.0)).map_or(5, |(_, count)| count.left);
    assert!(left(&edit.p) > 0);
    assert_eq!(left(&silent), 0);
    // One word goes on until the first cut, so that a cut before it would take the end of it.
    listened(&edit, &clip, &[("up", 1.0), ("to", 1.4), ("here.", 2.25)]);
    assert!(left(&silent) > 0, "a word would lose its end");
}

#[test]
fn stopping_half_way_leaves_nothing_behind_and_a_second_run_makes_nothing_new() {
    let Some(mut edit) = Edit::new(Canvas::new(320, 180)) else {
        return;
    };
    let clip = edit.add("box.mov", BOX, AssetRole::Source);
    edit.ops(serde_json::json!([{"op": "add_clip", "asset": clip}]));
    let file = edit.ws.inbox().join("box.mov");
    let original = std::fs::read(&file).unwrap();
    type Run = fn(&mut Job, &Project) -> Result<Made>;
    let tools: [Run; 3] = [
        |job, p| reverse(job, p, "clip-1", true),
        |job, p| {
            ramp(
                job,
                p,
                "clip-1",
                Some(Curve::FastOut),
                Strength::Strong,
                false,
            )
        },
        |job, p| {
            let mut p = p.clone();
            p.canvas = Canvas::new(180, 320);
            follow(job, &p, "clip-1")
        },
    ];
    for tool in tools {
        let before = edit.files();
        for at in [0.0, 0.5] {
            let error = edit.stopped_at(at, tool).unwrap_err();
            assert_eq!(format!("{error:#}"), STOPPED);
            assert_eq!(edit.files(), before);
        }
        let first = edit.run(tool);
        let made = edit.files();
        assert_eq!(
            made.len(),
            before.len() + 2,
            "a file and what it was made from: {made:?}"
        );
        let second = edit.run(tool);
        assert_eq!(second.project, first.project);
        assert_eq!(edit.files(), made);
    }
    assert_eq!(std::fs::read(&file).unwrap(), original);
}

#[test]
fn a_made_clip_keeps_the_rights_of_its_source() {
    let Some(mut edit) = Edit::new(Canvas::new(320, 180)) else {
        return;
    };
    let clip = edit.add("box.mov", BOX, AssetRole::Source);
    edit.ops(serde_json::json!([{"op": "add_clip", "asset": clip}]));
    let source = crate::project::Source {
        license: "unknown".into(),
        flag: true,
        ..Default::default()
    };
    edit.p.sources.insert(clip, source);
    let made = edit.run(|job, p| reverse(job, p, "clip-1", false));
    assert!(crate::footage::check_final(&made.project).is_err());
}
