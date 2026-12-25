//! What a viewer sees: a bright "person" in front of fine stripes. The network is replaced by a rule
//! that calls bright pixels a person, so nothing is downloaded.

use std::path::PathBuf;

use super::*;
use crate::derive::{self, Made, STOPPED};
use crate::media;
use crate::project::{
    Backdrop, Canvas, Color, Ease, FaceSample, Fit, KenBurns, Key, Motion, Point, VideoKind, Zoom,
};
use crate::render::{self, math::pose_at};

/// Finds the person by a rule: they are the bright pixels.
pub(super) struct Bright;

impl Finder for Bright {
    fn prepare(&self, _: &Stop) -> Result<()> {
        Ok(())
    }

    fn size(&self, (w, h): Size) -> Result<Size> {
        Ok((w / 2, h / 2))
    }

    fn looker(&self, _: Size) -> Result<model::Looker> {
        Ok(Box::new(|rgb: &[u8]| {
            let on = |p: &[u8; 3]| if p[0] > 128 { 255 } else { 0 };
            Ok(rgb.as_chunks::<3>().0.iter().map(on).collect())
        }))
    }
}

struct Desk {
    _tmp: tempfile::TempDir,
    ws: Workspace,
    dir: PathBuf,
    p: Project,
}

impl Desk {
    /// Six seconds of a bright box, 40 pixels wide, that moves three pixels a frame over stripes, cut
    /// into three clips: the second plays twice as fast, the third is mirrored. None where there is
    /// no ffmpeg.
    fn new() -> Option<Desk> {
        media::ffmpeg().ok()?;
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(&tmp.path().join("ws")).unwrap();
        let canvas = Canvas::new(640, 180);
        let (dir, p) = ws
            .create_project("t", VideoKind::TalkingHeadShort, canvas)
            .unwrap();
        let file = ws.inbox().join("box.mov");
        let scene = "nullsrc=s=640x180:r=30:d=6,geq=lum='if(mod(floor(X/3),2),100,40)':cb=128:cr=128[a];\
             color=c=white:s=40x100:r=30:d=6[b];[a][b]overlay=x=20+90*t:y=60:format=rgb,\
             scale=out_color_matrix=bt709:out_range=tv,format=yuv420p,setparams=colorspace=bt709[v]";
        let mut cmd = media::ffmpeg_command().unwrap();
        cmd.args(["-y", "-filter_complex", scene, "-map", "[v]"])
            .args(["-c:v", "libx264", "-crf", "6", "-g", "50"])
            .arg(&file);
        media::run(&mut cmd).unwrap();
        let mut desk = Desk {
            _tmp: tmp,
            ws,
            dir,
            p,
        };
        let asset = desk
            .ws
            .add_asset(&mut desk.p, &desk.dir, &file, AssetRole::Source)
            .unwrap();
        desk.see(&asset, &[1.0, 4.0]);
        let clip = |src_in: f64, seconds: f64| json!({"op": "add_clip", "asset": asset, "src_in": src_in, "duration": seconds});
        desk.ops(json!([clip(0.2, 1.5), clip(2.0, 2.0), clip(4.4, 1.5)]));
        let id = |i: usize| desk.p.main().items[i].id.clone();
        let (fast, mirrored) = (id(1), id(2));
        desk.ops(json!([
            {"op": "set_speed", "item": fast, "speed": 2.0},
            {"op": "patch", "item": mirrored, "patch": {"flip_x": true}},
        ]));
        Some(desk)
    }

    /// Says that a face was seen in `asset` at these seconds.
    fn see(&mut self, asset: &str, at: &[f64]) {
        let (x, y, w, h) = (0.2, 0.2, 0.2, 0.2);
        let faces = at.iter().map(|t| FaceSample { t: *t, x, y, w, h });
        self.p.faces.insert(asset.into(), faces.collect());
    }

    fn ops(&mut self, ops: serde_json::Value) {
        let ops: Vec<Op> = serde_json::from_value(ops).unwrap();
        ops::apply_all(&mut self.p, &ops).unwrap();
    }

    /// Runs a tool on `p` and stops it once it says it is `most` done.
    fn stopped_at(
        &self,
        most: f64,
        p: &Project,
        tool: impl FnOnce(&mut Job, &Project) -> Result<Made>,
    ) -> Result<Made> {
        let stop = Stop::default();
        let handle = stop.clone();
        let mut job = Job {
            ws: &self.ws,
            dir: &self.dir,
            stop: &stop,
            progress: &mut |done| {
                if done >= most {
                    handle.stop();
                }
            },
        };
        tool(&mut job, p)
    }

    fn blur(&self, p: &Project, part: Part, amount: f32) -> Result<Made> {
        let tool = |job: &mut Job, p: &Project| blur_background(job, p, part, amount);
        self.stopped_at(f64::INFINITY, p, tool)
    }

    fn remove(&self, p: &Project, part: Part, behind: Option<Backdrop>) -> Result<Made> {
        let tool = |job: &mut Job, p: &Project| remove_background(job, p, part, behind);
        self.stopped_at(f64::INFINITY, p, tool)
    }

    /// The row through the middle of the box at timeline second `t`, red only.
    fn row(&self, p: &Project, t: f64) -> Vec<u8> {
        let frame = render::render_frame(p, &self.dir, t, 640, 180).unwrap();
        let row = &frame.data()[110 * 640 * 4..][..640 * 4];
        row.as_chunks::<4>().0.iter().map(|px| px[0]).collect()
    }

    /// The files of the masks and when each was made.
    fn masks(&self) -> Vec<(String, std::time::SystemTime)> {
        let mut all: Vec<_> = std::fs::read_dir(self.dir.join(".cache/masks"))
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                let changed = entry.metadata().unwrap().modified().unwrap();
                (entry.file_name().into_string().unwrap(), changed)
            })
            .collect();
        all.sort();
        all
    }
}

fn plain(from: Color, to: Color) -> Option<Backdrop> {
    let angle = 0.0;
    Some(Backdrop::Gradient { from, to, angle })
}

/// How much of the stripes is left away from the box, from 0 to 1.
fn stripes(row: &[u8], before: &[u8]) -> f64 {
    let far = |x: &usize| {
        let near = x.saturating_sub(12)..(x + 12).min(before.len());
        before[near].iter().all(|v| *v < 150)
    };
    let sum = |row: &[u8]| -> f64 {
        (4..row.len() - 4)
            .filter(far)
            .map(|x| f64::from(row[x].abs_diff(row[x - 3])))
            .sum()
    };
    sum(row) / sum(before)
}

/// The box: its first and last bright pixel.
fn person(row: &[u8]) -> (usize, usize) {
    let bright = |v: &u8| *v > 180;
    let first = row.iter().position(bright).expect("a box");
    (first, row.iter().rposition(bright).unwrap())
}

#[test]
fn a_range_is_blurred_over_its_cuts_and_nothing_else_changes() {
    let Some(desk) = Desk::new() else { return };
    // From inside the first clip, over the fast one, into the mirrored one.
    let made = desk.blur(&desk.p, Part::Range(0.8, 3.3), 0.4).unwrap();
    let (old, new) = (&desk.p, &made.project);
    assert_eq!(new.duration(), old.duration());
    assert_eq!(new.tracks.len(), old.tracks.len());
    assert_eq!(made.items.len(), 3);
    for tenth in 0..(old.duration() * 10.0) as usize {
        let t = tenth as f64 / 10.0 + 0.05;
        let (before, after) = (desk.row(old, t), desk.row(new, t));
        let left = stripes(&after, &before);
        let inside = (0.8..3.3).contains(&t);
        assert!(
            if inside { left < 0.25 } else { left > 0.95 },
            "{left} at {t}"
        );
        let ((a, b), (c, d)) = (person(&before), person(&after));
        assert!(
            a.abs_diff(c) <= 1 && b.abs_diff(d) <= 1,
            "{a}..{b} became {c}..{d} at {t}"
        );
        let mut inside = after.iter().take(b.saturating_sub(2)).skip(a + 3);
        assert!(inside.all(|v| *v > 225), "{t}");
    }
}

/// A mask that is a frame off would cut the box on one side and leave stripes on the other.
#[test]
fn the_mask_stays_on_the_person_in_every_frame() {
    let Some(desk) = Desk::new() else { return };
    let black = plain(Color::BLACK, Color::BLACK);
    let made = desk.remove(&desk.p, Part::Whole, black).unwrap();
    assert_eq!(made.items.len(), 3);
    for frame in 0..(desk.p.duration() * 30.0) as usize {
        let t = (frame as f64 + 0.5) / 30.0;
        let (before, after) = (desk.row(&desk.p, t), desk.row(&made.project, t));
        let ((a, b), (c, d)) = (person(&before), person(&after));
        assert!(
            a.abs_diff(c) <= 1 && b.abs_diff(d) <= 1,
            "{a}..{b} became {c}..{d} at {t}"
        );
        let mut around = after[..a.saturating_sub(1)]
            .iter()
            .chain(&after[(b + 2).min(640)..]);
        assert!(around.all(|v| *v < 40), "not gone at {t}: {after:?}");
    }
}

#[test]
fn a_new_amount_or_a_shorter_part_needs_no_new_mask() {
    let Some(desk) = Desk::new() else { return };
    let seconds = |p: &Project, part| estimate(p, &desk.dir, part).unwrap().seconds;
    assert!(seconds(&desk.p, Part::Whole) > 0.0);
    let soft = desk.blur(&desk.p, Part::Whole, 0.1).unwrap().project;
    let masks = desk.masks();
    assert_eq!(seconds(&soft, Part::Whole), 0.0);
    let strong = desk.blur(&soft, Part::Whole, 0.6).unwrap().project;
    let gone = desk.remove(&strong, Part::Whole, None).unwrap().project;
    // After an undo the clips have no mask, but it is still there.
    let part = Part::Range(0.5, 2.0);
    let again = desk.blur(&desk.p, part, 0.3).unwrap().project;
    assert_eq!(desk.masks(), masks);
    assert_eq!(strong.assets, soft.assets);
    assert_eq!(gone.assets, soft.assets);
    let before = desk.row(&desk.p, 1.0);
    let left = |p: &Project| stripes(&desk.row(p, 1.0), &before);
    assert!(
        left(&soft) > left(&strong) + 0.02,
        "{} {}",
        left(&soft),
        left(&strong)
    );
    assert!(left(&again) < 0.5);
    let back = restore_background(&strong, Part::Whole).unwrap().project;
    assert_eq!(back.tracks, desk.p.tracks);
}

#[test]
fn a_stopped_run_leaves_nothing_half_made_and_the_next_one_is_whole() {
    let Some(desk) = Desk::new() else { return };
    let blur = |job: &mut Job, p: &Project| blur_background(job, p, Part::Whole, 0.5);
    let error = desk.stopped_at(0.3, &desk.p, blur).unwrap_err();
    assert_eq!(error.to_string(), STOPPED);
    let left = desk.masks();
    let half = |(name, _): &(String, _)| name.starts_with(derive::made::PART);
    assert!(!left.iter().any(half), "{left:?}");
    let made = desk.blur(&desk.p, Part::Whole, 0.5).unwrap();
    let whole = Desk::new().unwrap();
    let other = whole.blur(&whole.p, Part::Whole, 0.5).unwrap();
    for t in [0.5, 1.9, 3.0] {
        let (a, b) = (desk.row(&made.project, t), whole.row(&other.project, t));
        assert_eq!(a, b, "{t}");
    }
    // The pieces have become one file for each stretch of the recording.
    assert!(desk.masks().iter().all(|(name, _)| !name.contains("-p")));
}

#[test]
fn it_is_one_step_to_undo() {
    let Some(desk) = Desk::new() else { return };
    desk.ws.save_project(&desk.dir, &desk.p).unwrap();
    let load = || desk.ws.load_project(&desk.dir).unwrap().project;
    let from = load();
    let behind = plain(Color::BLACK, Color::WHITE);
    let made = desk.remove(&from, Part::Range(0.5, 1.0), behind).unwrap();
    let list = derive::changes(&from, &made.project);
    let apply = |p: &mut Project| ops::apply_all(p, &list).map(drop);
    desk.ws.edit_project(&desk.dir, apply).unwrap();
    assert_eq!(load(), made.project);
    desk.ws.undo(&desk.dir).unwrap();
    assert_eq!(load(), from);
}

#[test]
fn clips_without_a_person_stay_as_they_are_unless_one_is_picked() {
    let Some(mut desk) = Desk::new() else { return };
    let asset = desk.p.main().items[0].clip().unwrap().asset.clone();
    desk.see(&asset, &[]);
    let error = desk.blur(&desk.p, Part::Whole, 0.5).unwrap_err();
    assert!(error.to_string().contains("Select a clip"), "{error}");
    let picked = [desk.p.main().items[1].id.clone()];
    let made = desk.blur(&desk.p, Part::Clips(&picked), 0.5).unwrap();
    assert_eq!(made.items, picked);
    let has_mask = |item: &Item| item.clip().unwrap().mask.is_some();
    let blurred: Vec<bool> = made.project.main().items.iter().map(has_mask).collect();
    assert_eq!(blurred, [false, true, false]);
}

#[test]
fn a_person_in_a_picture_loses_the_background_too() {
    let Some(mut desk) = Desk::new() else { return };
    let mut picture = image::RgbImage::from_fn(640, 180, |x, _| {
        image::Rgb([if x / 3 % 2 == 1 { 100 } else { 40 }; 3])
    });
    for (x, y) in (200..240).flat_map(|x| (60..160).map(move |y| (x, y))) {
        picture.put_pixel(x, y, image::Rgb([255; 3]));
    }
    let file = desk.ws.inbox().join("me.png");
    picture.save(&file).unwrap();
    let asset = desk
        .ws
        .add_asset(&mut desk.p, &desk.dir, &file, AssetRole::Image)
        .unwrap();
    desk.ops(json!([{"op": "add_clip", "asset": asset, "start": 5.0, "duration": 2.0}]));
    let mut items = desk.p.tracks.iter().flat_map(|track| &track.items);
    let on = |item: &&Item| item.clip().is_some_and(|clip| clip.asset == asset);
    let id = items.find(on).unwrap().id.clone();
    let t = desk.p.item(&id).unwrap().start + 1.0;
    let before = desk.row(&desk.p, t);
    let run = |p: &Project, blur| {
        let tool = |job: &mut Job, p: &Project| super::person(job, p, &id, blur);
        desk.stopped_at(f64::INFINITY, p, tool).unwrap().project
    };
    for (blur, most) in [(0.5, 0.25), (0.0, 0.02)] {
        let now = desk.row(&run(&desk.p, blur), t);
        let ((a, b), (c, d)) = (person(&before), person(&now));
        assert!(
            a.abs_diff(c) <= 1 && b.abs_diff(d) <= 1,
            "{a}..{b} became {c}..{d}"
        );
        assert!(stripes(&now, &before) < most, "{}", stripes(&now, &before));
    }
}

#[test]
fn the_cutout_moves_with_the_main_clip() {
    let key = |t, x, scale| Key {
        t,
        x,
        y: 0.0,
        scale,
        scale_x: 1.0,
        rotate: 0.0,
        opacity: 1.0,
        reveal: 1.0,
        ease: Ease::Linear,
    };
    let mut main = Item::new("one", 1.0, 8.0, ItemBody::Clip(Clip::new("camera", 0.0)));
    main.motion = Some(Motion {
        keys: vec![key(0.0, 0.0, 1.0), key(4.0, 0.2, 2.0), key(-1.0, 0.0, 1.0)],
        ..Motion::default()
    });
    for (from, to) in [(1.0, 9.0), (3.0, 7.0), (6.0, 9.0)] {
        let cut = over_main(&main, "cut".into(), from, to, Clip::new("camera", 0.0));
        let mut t = from;
        while t < to {
            let (a, b) = (pose_at(&cut, t - from), pose_at(&main, t - main.start));
            assert!(
                (a.x - b.x).abs() < 1e-4 && (a.scale - b.scale).abs() < 1e-4,
                "{from}..{to} at {t}: {a:?} and {b:?}"
            );
            t += 0.25;
        }
    }
}

#[test]
fn rejects_cut_crossings_and_preserves_subrange_framing() {
    let mut p = Project::new("test", VideoKind::Documentary, Canvas::landscape());
    let mut clip = Clip::new("camera", 10.0);
    clip.speed = 2.0;
    clip.fit = Fit::Contain;
    clip.focus = Some(Point { x: 0.3, y: 0.6 });
    clip.zooms.push(Zoom {
        at: 1.0,
        duration: 4.0,
        scale: 1.5,
        focus: None,
        ease: 1.0,
    });
    clip.ken_burns = Some(KenBurns {
        from_scale: 1.0,
        to_scale: 2.0,
        from_focus: None,
        to_focus: Some(Point::CENTER),
        smooth: false,
        phase: [0.0, 1.0],
    });
    p.main_mut()
        .items
        .push(Item::new("one", 0.0, 8.0, ItemBody::Clip(clip.clone())));
    p.main_mut()
        .items
        .push(Item::new("two", 8.0, 2.0, ItemBody::Clip(clip)));
    assert!(
        covering(&p, 7.0, 9.0)
            .unwrap_err()
            .to_string()
            .contains("crosses a cut")
    );
    assert!(covering(&p, 0.0, 8.0).is_ok());
    assert!(covering(&p, f64::NAN, 2.0).is_err());
    for smooth in [false, true] {
        p.main_mut().items[0]
            .clip_mut()
            .unwrap()
            .ken_burns
            .as_mut()
            .unwrap()
            .smooth = smooth;
        let main = covering(&p, 2.0, 4.0).unwrap();
        let cut = subclip(main, 2.0, 4.0).unwrap();
        assert_eq!(cut.asset, "camera");
        assert_eq!(cut.src_in, 14.0);
        assert_eq!(cut.speed, 2.0);
        assert_eq!(cut.fit, Fit::Contain);
        assert_eq!(cut.focus, main.clip().unwrap().focus);
        assert_eq!(cut.zooms[0].at, -1.0);
        assert_eq!(cut.zooms[0].duration, 4.0);
        assert_eq!(cut.ken_burns.as_ref().unwrap().from_scale, 1.0);
        assert_eq!(cut.ken_burns.as_ref().unwrap().to_scale, 2.0);
        assert_eq!(cut.ken_burns.as_ref().unwrap().phase, [0.25, 0.5]);
        for t in [0.0, 0.2, 0.8, 1.9] {
            let rect = crate::project::Rect {
                x: 0.2,
                y: 0.2,
                w: 0.3,
                h: 0.3,
            };
            let a = crate::render::canvas_rect(&cut, (1280, 720), (1280, 720), t, 2.0, rect);
            let b = crate::render::canvas_rect(
                main.clip().unwrap(),
                (1280, 720),
                (1280, 720),
                t + 2.0,
                8.0,
                rect,
            );
            assert!(
                [a.x - b.x, a.y - b.y, a.w - b.w, a.h - b.h]
                    .iter()
                    .all(|d| d.abs() < 1e-6)
            );
        }
    }
}

/// The real network on a real recording, for a look at its speed and masks. Needs the model:
/// `CLIP=talk.mp4 cargo test -p veecut-engine -- --ignored modnet --nocapture`
#[test]
#[ignore = "runs the network for as long as the clip needs"]
fn modnet_masks_a_recording() {
    let clip = PathBuf::from(std::env::var("CLIP").expect("CLIP names a video"));
    let finder = model::Modnet::default();
    finder.prepare(&Stop::default()).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let ws = Workspace::init(tmp.path()).unwrap();
    let to = media::probe(&clip).unwrap().duration;
    let whole = Stretch {
        file: clip,
        from: 0.0,
        to,
    };
    let plan = Plan::new(tmp.path(), 30.0, &finder, &[whole]).unwrap();
    let mut job = Job {
        ws: &ws,
        dir: tmp.path(),
        stop: &Stop::default(),
        progress: &mut |_| {},
    };
    let began = Instant::now();
    let mask = plan.make(&mut job, &finder).unwrap().remove(0);
    let took = began.elapsed().as_secs_f64();
    let frames = mask.frames() as f64;
    println!(
        "{frames} frames in {took:.1} s, {:.1} ms each",
        took * 1e3 / frames
    );
    assert!(mask.cover(0.0, to) > 0.01, "nobody found");
    if let Ok(out) = std::env::var("OUT") {
        std::fs::copy(&mask.file, out).unwrap();
    }
}
