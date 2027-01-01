//! What the clip, colour, framing and sound actions change for somebody who watches the video.

use super::*;
use crate::generate::Stop;
use crate::graphics;
use crate::project::{Item, ItemBody, Rect, TrackKind};
use crate::render;

const SIZE: (u32, u32) = (180, 320);

/// The finished picture at `t`, as rows of colours.
fn frame(desk: &Desk, p: &Project, t: f64) -> Vec<Vec<[f32; 3]>> {
    let (w, h) = if p.canvas.width > p.canvas.height {
        (SIZE.1, SIZE.0)
    } else {
        SIZE
    };
    let dir = desk.file.parent().unwrap();
    let pixels = render::render_frame(p, dir, t, w, h).unwrap();
    let pixels = pixels.data().as_chunks::<4>().0;
    let rows = pixels.chunks(w as usize);
    rows.map(|row| {
        row.iter()
            .map(|p| [p[0], p[1], p[2]].map(f32::from))
            .collect()
    })
    .collect()
}

fn mean(frame: &[Vec<[f32; 3]>]) -> [f32; 3] {
    let all = || frame.iter().flatten();
    let n = all().count() as f32;
    [0, 1, 2].map(|c| all().map(|p| p[c]).sum::<f32>() / n)
}

/// How far two pictures are apart, 0 to 255.
fn apart(a: &[Vec<[f32; 3]>], b: &[Vec<[f32; 3]>]) -> f32 {
    let pairs = a.iter().flatten().zip(b.iter().flatten());
    let n = pairs.clone().count() as f32;
    pairs
        .map(|(a, b)| (0..3).map(|c| (a[c] - b[c]).abs()).sum::<f32>() / 3.0)
        .sum::<f32>()
        / n
}

/// The talk without words on it, cut into three clips.
pub(super) fn three() -> Desk {
    let mut desk = desk();
    desk.keep("remove_captions");
    for at in [6.0, 13.0] {
        apply(&mut desk.p, json!({ "op": "split", "at": at }));
    }
    assert_eq!(desk.p.main().items.len(), 3);
    desk
}

fn at(desk: &Desk, at: f64, selection: &[String], ask: &str) -> Done {
    let (id, inputs) = ask.split_once(' ').unwrap_or((ask, ""));
    let pairs = inputs.split(' ').filter_map(|pair| pair.split_once('='));
    let inputs = pairs.map(|(a, b)| (a.to_string(), b.to_string())).collect();
    let scene = desk.scene(at, selection);
    run(id, &inputs, &scene, &mut |_| {}, &Stop::default())
        .unwrap_or_else(|e| panic!("{ask}: {e:#}"))
}

fn nothing(desk: &Desk, ask: &str) -> String {
    match desk.try_at(0.0, ask) {
        Ok(done) => panic!("{ask} did {}", done.title),
        Err(error) => {
            assert!(error.is::<NothingToDo>(), "{ask}: {error:#}");
            error.to_string()
        }
    }
}

fn seconds_of(desk: &Desk, p: &Project, from: f64, to: f64) -> f32 {
    let dir = desk.file.parent().unwrap();
    let wav = tempfile::Builder::new().suffix(".wav").tempfile().unwrap();
    render::mix_audio(p, dir, wav.path(), None, false).unwrap();
    let pcm = media::pcm_mono(wav.path(), 8000, None).unwrap();
    let part = &pcm[(from * 8000.0) as usize..(to * 8000.0) as usize];
    (part.iter().map(|s| s * s).sum::<f32>() / part.len() as f32).sqrt()
}

#[test]
fn a_filter_covers_the_whole_video_or_one_clip_and_comes_off() {
    let mut desk = three();
    let before = [3.0, 9.0].map(|t| frame(&desk, &desk.p, t));
    assert!(
        mean(&before[0])[2] - mean(&before[0])[0] > 3.0,
        "a colorful picture"
    );
    let gray = |frame: &[Vec<[f32; 3]>]| {
        let most = |p: &[f32; 3]| p.iter().fold(0f32, |m, c| m.max((c - p[0]).abs()));
        frame.iter().flatten().map(most).fold(0.0, f32::max) < 6.0
    };
    let one = at(&desk, 9.0, &[], "filter look=silver clips=this");
    assert!(gray(&frame(&desk, &one.project, 9.0)));
    assert!(apart(&frame(&desk, &one.project, 3.0), &before[0]) < 0.1);
    // What is selected is what is meant.
    let second = vec![desk.p.main().items[1].id.clone()];
    let picked = at(&desk, 0.0, &second, "filter look=silver");
    assert_eq!(picked.project.tracks, one.project.tracks);

    desk.p = one.project;
    desk.keep("filter look=vintage");
    let soft = desk.run("filter look=vintage strength=soft");
    let [full, soft] = [&desk.p, &soft.project].map(|p| apart(&frame(&desk, p, 9.0), &before[1]));
    assert!(full > soft && soft > 1.0, "{full} {soft}");
    assert!(
        !gray(&frame(&desk, &desk.p, 9.0)),
        "the clip's own filter shows through"
    );
    nothing(&desk, "filter look=vintage");
    desk.keep("filter look=none");
    assert!(apart(&frame(&desk, &desk.p, 9.0), &before[1]) < 0.1);
    nothing(&desk, "filter look=none");
}

#[test]
fn colors_go_the_way_people_say_and_stop_at_the_end() {
    let desk = three();
    let light = |c: [f32; 3]| 0.3 * c[0] + 0.6 * c[1] + 0.1 * c[2];
    let was = mean(&frame(&desk, &desk.p, 3.0));
    let now = |ask: &str| {
        let done = desk.run(&format!("colors change={ask}"));
        mean(&frame(&desk, &done.project, 3.0))
    };
    assert!(light(now("brighter")) > light(was) + 6.0);
    assert!(light(now("brighter strength=strong")) > light(now("brighter")) + 4.0);
    assert!(light(now("darker")) < light(was) - 6.0);
    let warm = |c: [f32; 3]| c[0] - c[2];
    assert!(warm(now("warmer")) > warm(was) + 3.0);
    assert!(warm(now("cooler")) < warm(was) - 3.0);
    let pale = desk.run("colors change=less_color strength=strong");
    let spread = |p: &Project| {
        let frame = frame(&desk, p, 3.0);
        let sum = frame
            .iter()
            .flatten()
            .map(|p| (p[0] - p[2]).abs())
            .sum::<f32>();
        sum / frame.iter().flatten().count() as f32
    };
    assert!(spread(&pale.project) < spread(&desk.p) * 0.7);
    let mut desk = desk;
    for _ in 0..3 {
        desk.keep("colors change=brighter strength=strong");
        if desk
            .try_at(0.0, "colors change=brighter strength=strong")
            .is_err()
        {
            break;
        }
    }
    nothing(&desk, "colors change=brighter strength=strong");
}

#[test]
fn an_effect_stays_in_its_part_and_removing_effects_keeps_what_hides_something() {
    let mut desk = three();
    desk.keep("hide_this area=top from=2 to=5");
    let before = desk.p.clone();
    let plain = [3.0, 6.0].map(|t| frame(&desk, &desk.p, t));
    for effect in [
        "vhs", "shake", "glitch", "grain", "glow", "mosaic", "fisheye", "mirror", "blur",
    ] {
        let done = desk.run(&format!("effect effect={effect} from=2.5 to=4"));
        let seen = [3.0, 6.0].map(|t| frame(&desk, &done.project, t));
        assert!(apart(&seen[0], &plain[0]) > 0.7, "{effect} cannot be seen");
        assert_eq!(apart(&seen[1], &plain[1]), 0.0, "{effect} goes on too long");
    }
    let phrase = desk.run("effect effect=shake phrase=you leave long pauses");
    let item = phrase.project.item(&phrase.changed[0]).unwrap();
    assert!((item.start - 8.36).abs() < 0.2 && item.duration < 2.0);
    desk.keep("effect effect=vhs");
    nothing(&desk, "effect effect=vhs");
    let layers = |p: &Project| p.tracks.iter().map(|t| t.items.len()).sum::<usize>();
    let had = layers(&desk.p);
    desk.keep("effect effect=vhs strength=strong");
    assert_eq!(layers(&desk.p), had, "the same effect twice");
    desk.keep("effect effect=none");
    assert_eq!(apart(&frame(&desk, &desk.p, 3.0), &plain[0]), 0.0);
    let texts = |p: &Project| layers(p);
    assert_eq!(
        texts(&desk.p),
        texts(&before),
        "the hidden spot shows again"
    );
    nothing(&desk, "effect effect=none");
}

#[test]
fn smooth_skin_goes_on_the_speaker_once_and_comes_off_again() {
    let mut desk = three();
    desk.keep("picture_here file=drone.mp4 at=2 seconds=2");
    let before = desk.p.clone();
    let strengths = |p: &Project| -> Vec<Option<f32>> {
        let items = p.tracks.iter().flat_map(|t| &t.items);
        let clips = items.filter(|item| item.clip().is_some());
        let shown = clips.filter(|item| p.asset(&item.clip().unwrap().asset).unwrap().width > 0);
        shown.map(crate::look::skin).collect()
    };
    // The card in the Effects tab puts it over the whole picture.
    let over = json!({ "id": "over", "start": 5, "duration": 5, "type": "adjust",
        "effects": [{ "fx": "smooth_skin", "amount": 0.5 }] });
    apply(
        &mut desk.p,
        json!({ "op": "add_item", "track": "broll", "item": over }),
    );
    desk.keep("smooth_skin");
    assert!(desk.p.item("over").is_none(), "it is there twice");
    let (speaker, picture) = (Some(0.5), None);
    assert_eq!(strengths(&desk.p), [speaker, speaker, speaker, picture]);
    nothing(&desk, "smooth_skin");
    desk.keep("smooth_skin strength=light clips=this");
    assert_eq!(strengths(&desk.p), [Some(0.3), speaker, speaker, picture]);
    desk.keep("effect effect=vhs");
    desk.keep("smooth_skin strength=off");
    assert_eq!(strengths(&desk.p), [None; 4]);
    nothing(&desk, "smooth_skin strength=off");
    assert_eq!(desk.p.main().items, before.main().items);
}

#[test]
fn a_transition_goes_on_every_cut_or_one_and_moves_nothing() {
    let mut desk = desk();
    let one = nothing(&desk, "transition");
    assert!(one.contains("one clip"), "{one}");
    for cut in [6.0, 13.0] {
        apply(&mut desk.p, json!({ "op": "split", "at": cut }));
    }
    let starts = |p: &Project| -> Vec<f64> { p.main().items.iter().map(|i| i.start).collect() };
    let kinds = |p: &Project| -> Vec<bool> {
        let clips = p.main().items.iter().filter_map(Item::clip);
        clips.map(|clip| clip.transition.is_some()).collect()
    };
    for kind in ["crossfade", "zoom_in", "dip", "spin"] {
        let done = desk.run(&format!("transition kind={kind}"));
        assert_eq!(starts(&done.project), starts(&desk.p), "{kind}");
        assert_eq!(kinds(&done.project), [false, true, true], "{kind}");
        assert_eq!(length(&done.project), length(&desk.p));
    }
    assert_eq!(
        kinds(&at(&desk, 12.0, &[], "transition cuts=here").project),
        [false, false, true]
    );
    assert_eq!(
        kinds(&at(&desk, 12.0, &[], "transition at=5").project),
        [false, true, false]
    );
    let before = desk.p.clone();
    desk.keep("transition kind=crossfade");
    nothing(&desk, "transition kind=crossfade");
    desk.keep("transition kind=none");
    assert_eq!(desk.p.tracks, before.tracks);
    nothing(&desk, "transition kind=none");
}

/// The average colour of a row of the picture.
fn row(frame: &[Vec<[f32; 3]>], y: usize) -> [f32; 3] {
    mean(&frame[y..=y])
}

#[test]
fn the_sides_get_what_was_asked_for_and_the_whole_picture_shows() {
    let desk = three();
    let sides = |p: &Project| row(&frame(&desk, p, 3.0), 12);
    let blur = desk.run("fill_sides");
    assert!(
        sides(&blur.project).iter().sum::<f32>() > 30.0,
        "black bars"
    );
    let seen = frame(&desk, &blur.project, 3.0);
    // The picture is 16:9 now: about a third of the height, between the sides.
    assert!(apart(&seen[60..62], &seen[160..162]) > 5.0);
    let white = desk.run("fill_sides fill=color color=#FFFFFF");
    assert!(sides(&white.project).iter().all(|c| *c > 250.0));
    let picture = desk.run("fill_sides fill=picture file=earth.jpg");
    assert!(picture.project.canvas.backdrop.is_some());
    assert!(desk.refuses("fill_sides fill=picture").contains("picture"));

    // The same through the shape: whole with soft sides, or plain bars.
    let mut wide = three();
    wide.keep("change_shape shape=16:9");
    assert!(nothing(&wide, "fill_sides").contains("no sides"));
    let whole = wide.run("change_shape shape=9:16 fill=whole");
    assert!(sides(&whole.project).iter().sum::<f32>() > 30.0);
    let bars = wide.run("change_shape shape=9:16 fill=bars");
    assert!(sides(&bars.project).iter().all(|c| *c < 3.0));
}

#[test]
fn mirrored_twice_is_as_it_was() {
    let mut desk = three();
    let before = frame(&desk, &desk.p, 3.0);
    desk.keep("mirror");
    let mut seen = frame(&desk, &desk.p, 3.0);
    assert!(apart(&seen, &before) > 0.3);
    for row in &mut seen {
        row.reverse();
    }
    assert!(apart(&seen, &before) < 1.5, "{}", apart(&seen, &before));
    desk.keep("mirror");
    assert_eq!(frame(&desk, &desk.p, 3.0), before);
    desk.keep("mirror way=upside_down clips=this");
    let turned: Vec<bool> = (desk.p.main().items.iter())
        .map(|item| item.clip().unwrap().flip_y)
        .collect();
    assert_eq!(turned, [true, false, false]);
}

#[test]
fn cropping_brings_the_face_closer_and_keeps_text_off_it() {
    let mut desk = desk();
    desk.p.canvas = Canvas::from_aspect("16:9").unwrap();
    desk.keep("add_title text=Day one at=3");
    let face = |p: &Project| graphics::faces_between(p, 3.5, 4.0)[0];
    let was = face(&desk.p);
    let close = desk.run("crop_to part=face");
    let now = face(&close.project);
    assert!(now.h > was.h * 1.3, "{was:?} {now:?}");
    assert!(now.x > 0.0 && now.y > 0.0 && now.x + now.w < 1.0 && now.y + now.h < 1.0);
    let title = close.project.tracks.iter().flat_map(|t| &t.items);
    let title = title.filter(|i| matches!(i.body, crate::project::ItemBody::Text(_)));
    let ids: Vec<String> = title.map(|item| item.id.clone()).collect();
    assert!(graphics::covered_faces(&close.project, &ids).is_empty());
    let closer = desk.run("crop_to part=closer");
    assert!((was.h..now.h).contains(&face(&closer.project).h));
    desk.p = close.project;
    desk.keep("crop_to part=whole");
    assert!((face(&desk.p).h - was.h).abs() < 1e-4);
    nothing(&desk, "crop_to part=whole");

    let left = desk.run("crop_to part=left");
    let crop = left.project.main().items[0].clip().unwrap().crop.unwrap();
    assert_eq!((crop.x, crop.w), (0.0, 0.5));
    // Nobody is in a test pattern.
    desk.p.main_mut().items[0].clip_mut().unwrap().asset = "asset-3".into();
    desk.p.main_mut().items[0].duration = 5.0;
    desk.p.tracks.truncate(1);
    assert!(desk.refuses("crop_to part=face").contains("no face"));
}

fn hits(a: Rect, b: Rect) -> bool {
    a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h
}

#[test]
fn a_corner_picture_stays_in_its_corner_and_off_the_face() {
    let mut desk = desk();
    for shape in ["9:16", "16:9", "1:1"] {
        desk.p.canvas = Canvas::from_aspect(shape).unwrap();
        let mut sizes = Vec::new();
        for size in ["small", "medium", "big"] {
            let done = desk.run(&format!("corner_picture file=drone.mp4 size={size}"));
            let item = done.project.item(&done.changed[0]).unwrap();
            let frame = item.clip().unwrap().frame.unwrap();
            for face in graphics::faces_between(&done.project, item.start, item.end()) {
                assert!(!hits(frame, face), "{shape} {size}: {frame:?} on {face:?}");
            }
            // The file is 8 seconds long, in its own shape.
            assert_eq!((item.start, item.duration), (0.0, 8.0));
            let ratio =
                frame.w * desk.p.canvas.width as f32 / (frame.h * desk.p.canvas.height as f32);
            assert!((ratio - 16.0 / 9.0).abs() < 0.02, "{ratio}");
            sizes.push(frame.w);
        }
        assert!(sizes[0] < sizes[1] && sizes[1] < sizes[2], "{sizes:?}");
        for (corner, left, top) in [
            ("top_left", true, true),
            ("top_right", false, true),
            ("bottom_left", true, false),
            ("bottom_right", false, false),
        ] {
            let ask = format!("corner_picture file=earth.jpg corner={corner} size=small at=5");
            let done = desk.run(&ask);
            let item = done.project.item(&done.changed[0]).unwrap();
            let r = item.clip().unwrap().frame.unwrap();
            assert_eq!((r.x + r.w / 2.0 < 0.5, r.y + r.h / 2.0 < 0.5), (left, top));
            assert!(r.x >= 0.0 && r.y >= 0.0 && r.x + r.w <= 1.0 && r.y + r.h <= 1.0);
            // A picture stays to the end.
            assert!((item.end() - length(&desk.p)).abs() < 0.01);
        }
    }
}

#[test]
fn side_by_side_gives_each_a_half_with_the_face_in_its_own() {
    for (shape, side) in [("9:16", "top"), ("16:9", "right"), ("1:1", "right")] {
        let mut desk = desk();
        desk.p.canvas = Canvas::from_aspect(shape).unwrap();
        let words = desk.p.main().items[0].duration;
        let done = desk.keep("side_by_side file=drone.mp4 at=2");
        assert_eq!(
            done.title.contains("above"),
            side == "top",
            "{}",
            done.title
        );
        let over = done.changed.iter().filter_map(|id| desk.p.item(id));
        let over = over
            .filter_map(Item::clip)
            .find_map(|clip| clip.frame)
            .unwrap();
        for face in graphics::faces_between(&desk.p, 3.0, 9.0) {
            assert!(!hits(over, face), "{shape}: {over:?} on {face:?}");
            // In the middle of its half, not only out of the way.
            let (x, y) = (face.x + face.w / 2.0, face.y + face.h / 2.0);
            let off = if side == "top" { y - 0.75 } else { x - 0.25 };
            assert!(off.abs() < 0.08, "{shape}: {face:?}");
        }
        // Before and after it the speaker has the screen.
        let alone = graphics::faces_between(&desk.p, 0.5, 1.5)[0];
        assert!((alone.x + alone.w / 2.0 - 0.5).abs() < 0.05, "{alone:?}");
        assert!((length(&desk.p) - words).abs() < 0.01);
        // Asked again it changes places instead of piling up.
        let count = |p: &Project| {
            let over = p.tracks.iter().skip(1).flat_map(|t| &t.items);
            over.filter(|i| i.clip().is_some_and(|c| c.frame.is_some()))
                .count()
        };
        let again = desk.run("side_by_side file=drone.mp4 at=2 side=left");
        assert_eq!(count(&again.project), 1);
        // Half is half, also where the face does not fit into what is left.
        let below = desk.run("side_by_side file=drone.mp4 at=2 side=bottom");
        let over = below.changed.iter().filter_map(|id| below.project.item(id));
        let over = over.filter_map(Item::clip).find_map(|clip| clip.frame);
        let half = Rect {
            x: 0.0,
            y: 0.5,
            w: 1.0,
            h: 0.5,
        };
        assert_eq!(over, Some(half), "{shape}");
    }
}

#[test]
fn footage_begins_where_there_is_something_to_see() {
    let desk = desk();
    // Two seconds of black, and then the picture.
    let film = "color=black:s=320x180:r=30:d=2[a];testsrc2=s=320x180:r=30:d=6[b];[a][b]concat";
    media::run(
        Command::new(media::ffmpeg().unwrap())
            .args(["-v", "error", "-filter_complex", film])
            .args(["-pix_fmt", "yuv420p"])
            .arg(desk.ws.inbox().join("late.mp4")),
    )
    .unwrap();
    for ask in [
        "picture_here file=late.mp4 side=full at=4",
        "picture_here file=late.mp4 at=4",
        "corner_picture file=late.mp4 at=4",
        "side_by_side file=late.mp4 at=4",
    ] {
        let done = desk.run(ask);
        let clips = done.project.tracks.iter().skip(1).flat_map(|t| &t.items);
        let mut clips = clips.filter_map(|item| Some((item, item.clip()?)));
        let (item, clip) = clips.next().unwrap();
        assert!((2.0..2.3).contains(&clip.src_in), "{ask}: {}", clip.src_in);
        assert!(clip.src_out(item.duration) <= 8.05, "{ask}");
        let file = done.project.asset(&clip.asset).unwrap();
        assert_eq!(file.role, AssetRole::Broll, "{ask}");
    }
}

#[test]
fn a_split_screen_ends_with_the_whole_picture_again() {
    let mut desk = desk();
    desk.p.canvas = Canvas::landscape();
    let whole = |p: &Project| {
        let main = p.main().items.iter();
        main.flat_map(|item| &item.motion)
            .flat_map(|motion| &motion.keys)
            .all(|key| (key.x, key.y) == (0.0, 0.0))
    };
    desk.keep("side_by_side file=drone.mp4 at=2");
    assert!(!whole(&desk.p));
    assert!(whole(&desk.run("remove what=picture").project));
    // A shorter one in its place leaves nothing of the longer one.
    desk.keep("side_by_side file=earth.jpg at=4 seconds=2 side=left");
    for at in [3.0, 5.0, 8.0] {
        let (_, item) = desk.p.main_at(at).unwrap();
        let moved = item.motion.iter().flat_map(|m| &m.keys).any(|k| k.x != 0.0);
        assert_eq!(moved, at == 5.0, "{at}");
    }
}

#[test]
fn a_split_screen_stays_one_in_another_shape() {
    let mut desk = desk();
    desk.keep("side_by_side file=drone.mp4 at=2");
    for (shape, x, y) in [("16:9", 0.25, 0.5), ("1:1", 0.25, 0.5), ("9:16", 0.5, 0.75)] {
        desk.keep(&format!("change_shape shape={shape}"));
        let over = desk.p.tracks.iter().skip(1).flat_map(|track| &track.items);
        let half = over.filter_map(Item::clip).find_map(|clip| clip.frame);
        let half = half.unwrap();
        assert!((half.w * half.h - 0.5).abs() < 0.001, "{shape}: {half:?}");
        for face in graphics::faces_between(&desk.p, 3.0, 9.0) {
            assert!(!hits(half, face), "{shape}: {half:?} on {face:?}");
            let (at_x, at_y) = (face.x + face.w / 2.0, face.y + face.h / 2.0);
            let off = if x < 0.5 { at_x - x } else { at_y - y };
            assert!(off.abs() < 0.08, "{shape}: {face:?}");
        }
    }
}

#[test]
fn a_split_screen_leaves_a_picture_at_another_moment_alone() {
    let mut desk = desk();
    // On the face, where somebody wants it.
    let own = json!({ "op": "add_clip", "asset": "asset-2", "track": "broll", "start": 8.0,
        "duration": 2.0, "frame": { "x": 0.3, "y": 0.3, "w": 0.4, "h": 0.3 } });
    apply(&mut desk.p, own);
    let own = desk.p.track("broll").unwrap().items[0].clone();
    for ask in [
        "side_by_side file=drone.mp4 at=11 seconds=2",
        "punch_ins at=12",
    ] {
        desk.keep(ask);
        assert_eq!(desk.p.item(&own.id), Some(&own), "{ask}");
    }
}

/// A finished voice-over in place of a voice model.
fn say(desk: &Desk, at: f64, inputs: &str, text: &str) -> Result<Done> {
    let spoken = crate::speak::tests::spoken(desk.file.parent().unwrap(), text);
    let mut given: Inputs = [("text".to_string(), text.to_string())].into();
    let pairs = inputs.split(' ').filter_map(|pair| pair.split_once('='));
    given.extend(pairs.map(|(a, b)| (a.to_string(), b.to_string())));
    let scene = desk.scene(at, &[]);
    let action = find("voice_over").unwrap();
    let (stop, mut quiet) = (Stop::default(), |_: &str| {});
    let mut edit = Edit {
        scene: &scene,
        values: inputs::Values::new(action, &given)?,
        p: desk.p.clone(),
        changed: Vec::new(),
        look_at: None,
        warnings: Vec::new(),
        transcripts: Vec::new(),
        progress: &mut quiet,
        stop: &stop,
    };
    let (title, detail) = voice::lay_voice(&mut edit, &spoken, text)?;
    edit.p.validate()?;
    Ok(Done {
        project: edit.p,
        parts: vec![title.clone()],
        title,
        detail: detail.unwrap_or_default(),
        changed: edit.changed,
        look_at: edit.look_at,
        warnings: edit.warnings,
        skipped: Vec::new(),
        transcripts: edit.transcripts,
    })
}

#[test]
fn a_voice_over_starts_where_it_was_asked_for_and_the_next_one_waits() {
    let mut desk = desk();
    let line = "Order now while it lasts";
    let done = say(&desk, 0.0, "at=5", line).unwrap();
    let start = |done: &Done| done.project.item(&done.changed[0]).unwrap().start;
    assert_eq!(start(&done), 5.0);
    let shown: Vec<String> = crate::captions::current(&done.project)
        .iter()
        .filter(|page| page.start >= 4.9 && page.end() < 8.0)
        .filter_map(|page| match &page.body {
            crate::project::ItemBody::Caption(page) => Some(&page.words),
            _ => None,
        })
        .flatten()
        .map(|word| word.text.to_lowercase())
        .collect();
    assert!(shown.join(" ").contains("order now while"), "{shown:?}");
    // The speaker of the video talks at that moment too.
    let next = say(&desk, 0.0, "at=8", line).unwrap();
    assert!(
        next.warnings.iter().any(|w| w.contains("Somebody talks")),
        "{:?}",
        next.warnings
    );
    desk.p = done.project;
    // Without a time the second one finds the next free place.
    let after = say(&desk, 5.0, "captions=off", line).unwrap();
    assert!(start(&after) > desk.p.item(&done.changed[0]).unwrap().end());
    let error = say(&desk, 0.0, "at=6", line).err().unwrap().to_string();
    assert!(error.contains("later time"), "{error}");
    let late = say(&desk, 0.0, "at=27", line).unwrap();
    assert!(
        late.warnings
            .iter()
            .any(|w| w.contains("after the picture ends"))
    );
}

#[test]
fn a_sign_before_a_word_is_written_once() {
    let word = |text: &str| {
        let (text, start, end) = (text.to_owned(), 0.0, 1.0);
        let emphasis = false;
        (
            0,
            crate::project::Word {
                text,
                start,
                end,
                emphasis,
            },
        )
    };
    let mut words = vec![word("Isang"), word("₱45"), word("lang.")];
    for (wrong, right, now) in [("₱45", "₱60", "₱60"), ("₱60", "75", "₱75")] {
        super::super::captions::swap(&mut words, wrong, right);
        assert_eq!(words[1].1.text, now);
    }
}

#[test]
fn an_end_card_on_a_script_comes_after_the_last_word() {
    let mut desk = script();
    desk.keep("add_captions");
    crate::recipes::lay_scenery(&mut desk.p, &["money"], &[0.0], 28.0).unwrap();
    // Words as large as in a first cut, in the middle, up to the end.
    desk.p.captions.size = 0.11;
    desk.p.captions.position = 0.4;
    let (was, said) = (desk.p.duration(), shown_words(&desk.p).len());
    let last = shown_words(&desk.p).last().unwrap().1;
    assert!(last > was - 3.0, "{last} of {was}");
    let done = desk.keep("end_card text=Salamat!");
    let card = desk.p.item(&done.changed[0]).unwrap();
    assert!((card.start - was).abs() < 0.05 && (card.duration - 3.0).abs() < 0.05);
    assert_eq!(shown_words(&desk.p).len(), said);
    let background = desk.p.track(crate::project::SCENERY).unwrap();
    assert!(background.items.iter().all(|item| item.end() == card.end()));
}

#[test]
fn without_a_camera_one_more_sentence_makes_the_video_longer() {
    let mut desk = script();
    crate::recipes::lay_scenery(&mut desk.p, &["money"], &[0.0, 9.0], 28.0).unwrap();
    desk.keep("add_music bed=pads");
    desk.keep("end_card");
    let was = desk.p.duration();
    let colors = |p: &Project| -> Vec<crate::project::ItemBody> {
        let track = p.track(crate::project::SCENERY).unwrap();
        track.items.iter().map(|item| item.body.clone()).collect()
    };
    let begins = |p: &Project| {
        let track = p.track(crate::project::SCENERY).unwrap();
        track.items[0].motion.as_ref().unwrap().keys[0].clone()
    };
    // Wherever the playhead is, and also for a moment past the end.
    for (at, inputs) in [(3.0, ""), (0.0, "at=28"), (0.0, "at=60")] {
        let done = say(&desk, at, inputs, "Follow me for more tips").unwrap();
        let p = &done.project;
        let new = p.item(&done.changed[0]).unwrap();
        assert!(new.start > was && new.start < was + 1.0, "{}", new.start);
        assert!((p.duration() - new.end()).abs() < 0.01);
        assert!(done.warnings.is_empty(), "{:?}", done.warnings);
        let background = p.track(crate::project::SCENERY).unwrap();
        assert!(background.items.iter().all(|item| item.end() == new.end()));
        assert_eq!(colors(p), colors(&desk.p));
        assert_eq!(begins(p), begins(&desk.p));
        let music = p.tracks.iter().flat_map(|track| &track.items);
        let music = music.filter(|item| {
            let asset = item.clip().and_then(|clip| p.asset(&clip.asset));
            asset.is_some_and(|asset| asset.role == AssetRole::Music)
        });
        assert!((music.map(Item::end).fold(0.0, f64::max) - new.end()).abs() < 0.05);
        let card = p.tracks.iter().flat_map(|track| &track.items);
        let card = card.filter(|item| matches!(item.body, ItemBody::Text(_)));
        assert!((card.map(Item::end).fold(0.0, f64::max) - new.end()).abs() < 0.05);
        assert!(crate::captions::current(p).last().unwrap().start >= new.start);
    }
}

/// The words of the captions and when each begins.
fn shown_words(p: &Project) -> Vec<(String, f64)> {
    let pages = crate::captions::current(p).iter();
    let words = pages.flat_map(|page| match &page.body {
        ItemBody::Caption(caption) => (caption.words.iter())
            .map(|word| (word.text.clone(), page.start + word.start))
            .collect(),
        _ => Vec::new(),
    });
    words.collect()
}

#[test]
fn a_script_read_by_somebody_else_keeps_everything_on_its_words() {
    let mut desk = desk();
    let dir = desk.file.parent().unwrap().to_path_buf();
    let text = "Put one bowl by the door. Your keys are always there. Charge your phone at night.";
    let mut p = Project::new("Script", VideoKind::Explainer, Canvas::vertical());
    let first = crate::speak::tests::spoken(&dir, text);
    crate::speak::add_voice_over(&desk.ws, &mut p, &dir, &first, Some(0.0), true).unwrap();
    crate::recipes::lay_scenery(&mut p, &["keys"], &[0.0], first.seconds).unwrap();
    let phone = first
        .transcript
        .words
        .iter()
        .position(|word| word.text == "phone")
        .unwrap();
    let at = first.transcript.words[phone].start;
    apply(
        &mut p,
        json!({ "op": "add_text", "text": "Phone", "start": at, "duration": 0.6, "preset": "label" }),
    );
    p.save(&desk.file).unwrap();
    desk.p = p;

    let scene = desk.scene(0.0, &[]);
    let action = find("change_voice").unwrap();
    let (stop, mut quiet, given) = (Stop::default(), |_: &str| {}, Inputs::new());
    let mut edit = Edit {
        scene: &scene,
        values: inputs::Values::new(action, &given).unwrap(),
        p: desk.p.clone(),
        changed: Vec::new(),
        look_at: None,
        warnings: Vec::new(),
        transcripts: Vec::new(),
        progress: &mut quiet,
        stop: &stop,
    };
    let reading = reading::readings(&edit.p, &scene);
    assert_eq!(reading.len(), 1);
    let slow = crate::speak::tests::spoken_by(&dir, "Rodrigo", text, 0.7);
    assert!(slow.seconds > first.seconds + 0.5);
    reading::lay(&mut edit, &reading[0], &slow).unwrap();
    let p = &edit.p;
    p.validate().unwrap();
    assert!(
        (p.duration() - slow.seconds).abs() < 0.05,
        "{}",
        p.duration()
    );
    let shown = shown_words(p);
    let said = &slow.transcript.words;
    assert_eq!(shown.len(), said.len());
    for ((text, start), word) in shown.iter().zip(said) {
        assert_eq!(*text, word.text);
        assert!(
            (start - word.start).abs() < 0.06,
            "{text}: {start} {}",
            word.start
        );
    }
    let title = p.tracks.iter().flat_map(|track| &track.items);
    let mut title = title.filter(|item| matches!(item.body, ItemBody::Text(_)));
    assert!((title.next().unwrap().start - said[phone].start).abs() < 0.06);
    let background = p.track(crate::project::SCENERY).unwrap();
    assert!((background.items[0].end() - slow.seconds).abs() < 0.05);
    assert_eq!(edit.transcripts.len(), 1);

    // Nobody can read again what somebody recorded.
    let talk = super::desk();
    nothing(&talk, "change_voice");
}

#[test]
fn a_correction_says_that_the_voice_still_says_the_old_word() {
    let mut desk = desk();
    let dir = desk.file.parent().unwrap().to_path_buf();
    let mut p = Project::new("Script", VideoKind::Explainer, Canvas::vertical());
    let spoken = crate::speak::tests::spoken(&dir, "You waste 40 minutes a day.");
    crate::speak::add_voice_over(&desk.ws, &mut p, &dir, &spoken, Some(0.0), true).unwrap();
    p.save(&desk.file).unwrap();
    desk.p = p;
    let done = desk.run("fix_word wrong=40 right=45");
    assert!(
        done.warnings
            .iter()
            .any(|w| w.contains("The voice still says")),
        "{:?}",
        done.warnings
    );
    // Undo brings the captions back, and whoever reads the script again says what they say.
    let before = desk.p.clone();
    desk.keep("fix_word wrong=40 right=45");
    let read = |desk: &Desk| reading::as_written(&desk.p, &desk.scene(0.0, &[]))[0].text();
    assert_eq!(read(&desk), "You waste 45 minutes a day.");
    desk.p = before;
    assert_eq!(read(&desk), "You waste 40 minutes a day.");
}

#[test]
fn a_voice_can_be_cleaned_and_changed_in_one_part_without_a_gap() {
    let mut desk = desk();
    let done = desk.keep("clean_voice strength=strong");
    assert_eq!(done.detail, "the whole video");
    nothing(&desk, "clean_voice strength=strong");
    desk.keep("voice_effect effect=robot from=5 to=8");
    let voices: Vec<(f64, f64, bool)> = (desk.p.main().items.iter())
        .map(|item| (item.start, item.end(), item.clip().unwrap().voice.is_some()))
        .collect();
    assert_eq!(voices.len(), 3);
    assert_eq!(voices[1], (5.0, 8.0, true));
    assert!(!voices[0].2 && !voices[2].2);
    assert!(
        desk.p
            .main()
            .items
            .iter()
            .all(|item| item.clip().unwrap().clean == Some(1.0))
    );
    desk.keep("voice_effect effect=none");
    nothing(&desk, "voice_effect effect=none");
}

#[test]
fn what_is_muted_is_silent_and_the_rest_is_heard() {
    let mut desk = desk();
    desk.keep("add_music bed=pads");
    desk.keep("mute of=music from=3 to=6");
    // The speaker pauses here, so only the music was left to hear.
    let beds: Vec<bool> = sound::beds(&desk.p)
        .map(|bed| bed.clip().unwrap().muted)
        .collect();
    assert_eq!(beds, [false, true, false]);
    desk.keep("mute of=music sound=on");
    desk.keep("mute from=8 to=10");
    desk.keep("mute of=music");
    let level = |a: f64, b: f64| seconds_of(&desk, &desk.p, a, b);
    assert!(level(8.1, 9.9) < 1e-3, "{}", level(8.1, 9.9));
    assert!(level(1.0, 3.0) > 0.01, "{}", level(1.0, 3.0));
    let all = desk.keep("mute of=everything");
    assert!(
        all.warnings
            .iter()
            .any(|w| w.contains("Nothing can be heard"))
    );
    nothing(&desk, "mute of=everything");
    desk.keep("mute sound=on");
    assert!(seconds_of(&desk, &desk.p, 8.1, 9.9) > 0.01);
}

#[test]
fn louder_and_quieter_change_one_sound_against_the_others() {
    let mut desk = desk();
    assert!(nothing(&desk, "volume of=music change=quieter").contains("no music"));
    // A voice alone is as loud as the finished sound.
    let alone = desk.run("volume of=voice change=louder");
    assert!(alone.project.audio.target_lufs > desk.p.audio.target_lufs + 1.0);
    desk.keep("add_music file=sunday-drive.mp3");
    let bed = |p: &Project| sound::beds(p).next().unwrap().clip().unwrap().volume;
    let was = bed(&desk.p);
    desk.keep("volume of=music change=quieter");
    assert!(
        (bed(&desk.p) / was - 0.5).abs() < 0.02,
        "{} {was}",
        bed(&desk.p)
    );
    let talk = |p: &Project| p.main().items[0].clip().unwrap().volume;
    let voice = desk.run("volume of=voice change=louder");
    assert!(talk(&voice.project) > 1.5 && bed(&voice.project) == bed(&desk.p));
    for _ in 0..4 {
        if desk
            .try_at(0.0, "volume change=louder strength=strong")
            .is_err()
        {
            break;
        }
        desk.keep("volume change=louder strength=strong");
    }
    nothing(&desk, "volume change=louder strength=strong");
}

#[test]
fn the_sound_is_saved_beside_the_finished_videos() {
    let desk = desk();
    let done = desk.run("save_sound format=wav");
    assert_eq!(done.project, desk.p);
    let file = desk.ws.root.join(&done.detail);
    let long = media::probe(&file).unwrap().duration;
    assert!((long - length(&desk.p)).abs() < 0.1, "{long}");
}

#[test]
fn a_freeze_adds_its_time_and_the_words_wait_for_it() {
    let desk = desk();
    let before = frame(&desk, &desk.p, 5.0);
    let done = desk.run("freeze at=5 seconds=3");
    assert!((length(&done.project) - length(&desk.p) - 3.0).abs() < 0.04);
    let mut bare = done.project.clone();
    bare.captions.mode = crate::project::CaptionMode::Off;
    let held = [5.5, 7.5].map(|t| frame(&desk, &bare, t));
    assert!(apart(&held[0], &held[1]) < 0.01, "the picture moves");
    assert!(apart(&held[0], &before) < 12.0);
    let said = desk.run("freeze phrase=you leave long pauses");
    let still = said.project.item(&said.changed[0]).unwrap();
    assert!((still.start - 9.55).abs() < 0.15, "{}", still.start);
    let last = desk.run(&format!("freeze at={}", length(&desk.p)));
    assert!((length(&last.project) - length(&desk.p) - 2.0).abs() < 0.04);
    assert!(desk.refuses("freeze at=60").contains("past the end"));
}

#[test]
fn a_part_plays_backwards_without_captions_and_forwards_with_them_again() {
    let mut desk = desk();
    let words = |p: &Project, from: f64, to: f64| {
        crate::captions::current(p)
            .iter()
            .filter(|page| page.start > from && page.end() < to)
            .count()
    };
    let before = (words(&desk.p, 7.0, 10.0), words(&desk.p, 10.0, 28.0));
    assert!(before.0 > 0);
    let done = desk.keep("reverse from=7 to=10");
    assert_eq!(done.detail, "0:07 to 0:10");
    assert_eq!(words(&desk.p, 7.0, 10.0), 0);
    assert!(words(&desk.p, 10.0, 28.0) >= before.1 - 1);
    assert_eq!(length(&desk.p), length(&three().p));
    let error = desk.refuses("reverse from=5 to=8");
    assert!(error.contains("cut between"), "{error}");
    desk.keep("reverse from=7 to=10");
    assert!(words(&desk.p, 7.0, 10.0) > 0);
}

#[test]
fn a_ramp_comes_off_again() {
    let mut desk = desk();
    let long = length(&desk.p);
    desk.keep("speed_ramp shape=fast_middle from=20 to=24");
    assert!(
        length(&desk.p) < long - 0.5,
        "{} of {long}",
        length(&desk.p)
    );
    let ramp = desk
        .p
        .main()
        .items
        .iter()
        .find(|i| i.start >= 19.9)
        .unwrap();
    let ramp = vec![ramp.id.clone()];
    let off = at(&desk, 0.0, &ramp, "speed_ramp shape=none");
    assert!((length(&off.project) - long).abs() < 0.1);
    // Without a clip all of them come off.
    desk.keep("speed_ramp shape=none");
    assert!((length(&desk.p) - long).abs() < 0.1);
    nothing(&desk, "speed_ramp shape=none");
}

#[test]
fn a_shot_that_does_not_shake_is_left_alone() {
    let mut desk = three();
    apply(
        &mut desk.p,
        json!({ "op": "cut_range", "from": 3.0, "to": 28.0 }),
    );
    assert!(nothing(&desk, "steady").contains("steady"));
}

#[test]
fn the_sound_of_every_clip_gets_its_own_track_and_the_words_are_still_known() {
    let mut desk = desk();
    apply(&mut desk.p, json!({ "op": "split", "at": 6.0 }));
    desk.keep("clip_sound");
    let clips = |p: &Project, kind: TrackKind| -> Vec<(f64, f64, bool)> {
        let tracks = p.tracks.iter().filter(|t| t.kind == kind);
        let items = tracks.flat_map(|t| &t.items);
        items
            .filter_map(|i| Some((i.start, i.end(), i.clip()?.muted)))
            .collect()
    };
    let (main, sound) = (
        clips(&desk.p, TrackKind::Main),
        clips(&desk.p, TrackKind::Audio),
    );
    assert!(main.iter().all(|clip| clip.2) && sound.iter().all(|clip| !clip.2));
    let times = |clips: &[(f64, f64, bool)]| clips.iter().map(|c| (c.0, c.1)).collect::<Vec<_>>();
    assert_eq!(times(&main), times(&sound));
    nothing(&desk, "clip_sound");
    // Cutting the pauses takes them out of both.
    desk.keep("cut_pauses");
    let both = [TrackKind::Main, TrackKind::Audio].map(|kind| times(&clips(&desk.p, kind)));
    assert_eq!(both[0].len(), both[1].len());
    for (picture, sound) in both[0].iter().zip(&both[1]) {
        assert!((picture.0 - sound.0).abs() < 0.01 && (picture.1 - sound.1).abs() < 0.01);
    }
}

#[test]
fn cuts_move_to_the_beat_of_the_music_on_the_timeline() {
    let mut desk = desk();
    assert!(desk.refuses("cut_to_beat").contains("no music"));
    let song = desk.ws.inbox().join("beat.wav");
    let click = "aevalsrc='if(lt(mod(t,0.5),0.04),0.8*sin(2*PI*180*t),0)':s=48000:d=20";
    media::run(
        Command::new(media::ffmpeg().unwrap())
            .args(["-v", "error", "-f", "lavfi", "-i", click])
            .arg(&song),
    )
    .unwrap();
    // A montage: three pieces of one clip, cut anywhere.
    desk.p.kind = VideoKind::Vlog;
    for track in &mut desk.p.tracks {
        track.items.clear();
    }
    let main = desk.p.main().id.clone();
    for (src_in, duration) in [(1.0, 2.2), (4.0, 1.65), (2.0, 2.4)] {
        apply(
            &mut desk.p,
            json!({ "op": "add_clip", "asset": "asset-3", "track": main,
                "src_in": src_in, "duration": duration }),
        );
    }
    desk.keep("add_music file=beat.wav");
    desk.keep("cut_to_beat");
    for cut in desk.p.main().items.iter().skip(1).map(|item| item.start) {
        let off = (cut / 0.5 - (cut / 0.5).round()).abs() * 0.5;
        assert!(off < 0.05, "a cut at {cut}");
    }
    nothing(&desk, "cut_to_beat");
    desk.keep("beat_marks");
    assert!(
        (11..=14).contains(&desk.p.markers.len()),
        "{}",
        desk.p.markers.len()
    );
    nothing(&desk, "beat_marks");
}

/// Eight shots of three seconds, silent, with music under them.
fn montage(kind: VideoKind) -> Desk {
    let mut desk = desk();
    desk.p.kind = kind;
    desk.p.canvas = Canvas::landscape();
    for track in &mut desk.p.tracks {
        track.items.clear();
    }
    let song = desk.ws.inbox().join("beat.wav");
    let click = "aevalsrc='if(lt(mod(t,0.5),0.04),0.8*sin(2*PI*180*t),0)':s=48000:d=30";
    media::run(
        Command::new(media::ffmpeg().unwrap())
            .args(["-v", "error", "-f", "lavfi", "-i", click])
            .arg(&song),
    )
    .unwrap();
    let main = desk.p.main().id.clone();
    for shot in 0..8 {
        apply(
            &mut desk.p,
            json!({ "op": "add_clip", "asset": "asset-3", "track": main,
                "src_in": 0.5 * f64::from(shot), "duration": 3.0 }),
        );
    }
    desk.keep("add_music file=beat.wav");
    desk
}

#[test]
fn a_crossfade_on_the_beat_and_a_split_screen_stay_where_they_are() {
    let mut desk = montage(VideoKind::Vlog);
    desk.keep("cut_to_beat");
    desk.keep("transition kind=crossfade");
    nothing(&desk, "cut_to_beat");
    // One cut a little before its beat, alone and with a picture that comes with it.
    let mut desk = montage(VideoKind::Vlog);
    desk.keep("cut_to_beat");
    let cut = |p: &Project| p.main().items[3].start;
    let on_beat = cut(&desk.p);
    for (at, by) in [(2, -0.2), (3, 0.2)] {
        let item = desk.p.main().items[at].clone();
        let patch = json!({ "duration": item.duration + by });
        apply(
            &mut desk.p,
            json!({ "op": "patch", "item": item.id, "patch": patch }),
        );
    }
    let off = cut(&desk.p);
    assert!((on_beat - off - 0.2).abs() < 1e-6);
    let mut tied = desk.p.clone();
    apply(
        &mut tied,
        json!({ "op": "add_clip", "asset": "asset-2", "track": "broll", "start": off,
            "duration": 2.0 }),
    );
    desk.keep("cut_to_beat");
    assert!((cut(&desk.p) - on_beat).abs() < 1e-6, "{}", cut(&desk.p));
    desk.p = tied;
    let done = desk.try_at(0.0, "cut_to_beat");
    assert_eq!(done.map_or(off, |done| cut(&done.project)), off);
}

#[test]
fn a_faster_clip_moves_and_fades_faster() {
    let mut desk = desk();
    let clip = desk.p.main().items[0].id.clone();
    apply(
        &mut desk.p,
        json!({ "op": "patch", "item": clip, "patch": {
            "fade_out": 2.0, "motion": { "keys": [{ "t": 0.0 }, { "t": 20.0, "x": 0.2 }] } } }),
    );
    let length = length(&desk.p);
    desk.keep(&format!("speed_up from=0 to={length} speed=2"));
    let items = &desk.p.main().items;
    assert_eq!(items.len(), 1);
    let motion = items[0].motion.as_ref().unwrap();
    assert!((motion.keys[1].t - 10.0).abs() < 1e-6, "{motion:?}");
    assert!((items[0].clip().unwrap().fade_out - 1.0).abs() < 1e-6);
}

#[test]
fn a_corrected_word_comes_back_right() {
    let mut desk = desk();
    let done = desk.keep("fix_word wrong=sample right=example");
    done.keep_words(desk.file.parent().unwrap()).unwrap();
    let says = |desk: &Desk, word: &str| {
        let words = crate::actions::timemap::caption_words(&desk.p);
        words.iter().any(|w| w.text.to_lowercase().contains(word))
    };
    assert!(says(&desk, "example") && !says(&desk, "sample"));
    desk.keep("remove_captions");
    desk.keep("add_captions");
    assert!(says(&desk, "example") && !says(&desk, " sample"));
}

#[test]
fn warm_stays_warm_in_a_cinematic_look() {
    use crate::project::LookPreset;
    for asks in [
        ["colors change=warmer", "cinematic"],
        ["cinematic", "colors change=warmer"],
    ] {
        let mut desk = desk();
        for ask in asks {
            desk.keep(ask);
        }
        assert_eq!(desk.p.look.preset, LookPreset::Warm, "{asks:?}");
    }
    assert_eq!(
        desk().keep("cinematic").project.look.preset,
        LookPreset::TealOrange
    );
}

#[test]
fn an_edit_without_a_main_clip_gets_shorter() {
    let mut desk = script();
    for track in &mut desk.p.tracks {
        track.items.clear();
    }
    apply(
        &mut desk.p,
        json!({ "op": "add_text", "text": "Hello", "start": 0.0, "duration": 9.0 }),
    );
    desk.keep("make_shorter length=5");
    assert!(length(&desk.p) <= 5.0);
}

fn texts(p: &Project) -> Vec<(String, f64, f64)> {
    let items = p.tracks.iter().flat_map(|track| &track.items);
    let mut texts: Vec<_> = items
        .filter_map(|item| match &item.body {
            crate::project::ItemBody::Text(text) => {
                Some((text.text.clone(), item.start, item.end()))
            }
            _ => None,
        })
        .collect();
    texts.sort_by(|a, b| a.1.total_cmp(&b.1));
    texts
}

#[test]
fn a_shorter_promo_tells_all_its_lines_in_order_up_to_the_last() {
    let lines = [
        "Meet it",
        "It rolls out at night",
        "Stage by stage",
        "Watch it live",
    ];
    // A line with an effect stands on a track over the video, and is one of them all the same.
    for glows in [false, true] {
        let mut desk = montage(VideoKind::Promo);
        if glows {
            apply(
                &mut desk.p,
                json!({ "op": "add_track", "kind": "overlay", "name": "Glow" }),
            );
        }
        for (i, line) in lines.iter().enumerate() {
            let preset = if i == 3 { "cta" } else { "title" };
            let mut op = json!({ "op": "add_text", "text": line, "start": 6.0 * i as f64,
                "duration": 5.95, "preset": preset });
            if glows && i == 1 {
                let glow = desk.p.tracks.iter().find(|track| track.name == "Glow");
                op["track"] = json!(glow.unwrap().id);
            }
            apply(&mut desk.p, op);
        }
        let done = desk.run("make_shorter length=15");
        let end = length(&done.project);
        assert!((13.5..=15.0).contains(&end), "{end}");
        let told = texts(&done.project);
        let words: Vec<&str> = told.iter().map(|line| line.0.as_str()).collect();
        assert_eq!(words, lines);
        for pair in told.windows(2) {
            assert!(
                pair[0].2 <= pair[1].1 && pair[0].2 - pair[0].1 > 1.0,
                "{told:?}"
            );
        }
        assert!((told[3].2 - end).abs() < 0.05, "{told:?}");
        // So short that nobody could read them all: the first and the last one stay.
        let done = desk.run("make_shorter length=5");
        let told = texts(&done.project);
        assert_eq!(
            (told[0].0.as_str(), told.last().unwrap().0.as_str()),
            (lines[0], lines[3])
        );
        assert!(
            done.warnings
                .iter()
                .any(|line| line.contains("Stage by stage"))
        );
    }
}

#[test]
fn a_shorter_music_video_ends_with_a_sung_line_and_moves_no_word() {
    let mut desk = montage(VideoKind::MusicVideo);
    let captions = desk.p.track_of_kind(TrackKind::Captions).unwrap();
    let line = |i: usize| {
        json!({ "id": format!("cap-{i}"), "start": 2.6 * i as f64, "duration": 2.6,
            "type": "caption", "words": [{ "text": format!("line{i}"), "start": 0.0, "end": 2.0 }] })
    };
    let sung: Vec<_> = (0..9).map(line).collect();
    apply(
        &mut desk.p,
        json!({ "op": "set", "path": format!("/tracks/{captions}/items"), "value": sung }),
    );
    let pages = |p: &Project| -> Vec<(String, f64)> {
        let items = &p.tracks[captions].items;
        items
            .iter()
            .map(|item| (item.id.clone(), item.start))
            .collect()
    };
    let done = desk.run("make_shorter length=15");
    let end = length(&done.project);
    // Lines begin at 13 and 15.6 s.
    assert!((12.9..=13.0).contains(&end), "{end}");
    assert_eq!(pages(&done.project), pages(&desk.p)[..5]);
    let song = done
        .project
        .tracks
        .iter()
        .find(|track| track.kind == TrackKind::Audio);
    let song = &song.unwrap().items[0];
    assert!((song.end() - end).abs() < 0.05 && song.clip().unwrap().fade_out > 0.5);
}

#[test]
fn faster_cuts_cut_every_shot_in_two_on_the_beat() {
    let mut desk = montage(VideoKind::Vlog);
    let was = desk.p.clone();
    let done = desk.keep("cut_faster");
    let main = &desk.p.main().items;
    assert_eq!((main.len(), done.changed.len()), (16, 8));
    assert_eq!(length(&desk.p), length(&was));
    for cut in main.iter().map(|item| item.start) {
        let off = (cut / 0.5 - (cut / 0.5).round()).abs() * 0.5;
        assert!(off < 0.05, "a cut at {cut}");
    }
    // Nobody sees the same picture go on over a cut.
    for pair in main.windows(2) {
        let [a, b] = [&pair[0], &pair[1]].map(|item| item.clip().unwrap());
        let on = (a.src_out(pair[0].duration) - b.src_in).abs() < 0.1 && a.zooms == b.zooms;
        assert!(!on, "{a:?} {b:?}");
    }
    // A cut on every beat is as fast as it gets.
    while desk.try_at(0.0, "cut_faster").is_ok() {
        desk.keep("cut_faster");
        assert_eq!(length(&desk.p), length(&was));
    }
    nothing(&desk, "cut_faster");
    let shortest = desk.p.main().items.iter().map(|item| item.duration);
    assert!(shortest.fold(f64::MAX, f64::min) > 0.45);
}

#[test]
fn the_screen_fills_the_frame_again_with_captions_on_it() {
    use crate::project::{Backdrop, Key, Motion};
    let mut desk = desk();
    desk.p.kind = VideoKind::Tutorial;
    desk.p.canvas = Canvas::new(desk.p.assets[0].width, desk.p.assets[0].height);
    desk.p.canvas.backdrop = Some(Backdrop::Blur {
        amount: frame::SOFT,
    });
    desk.p.captions.position = 0.92;
    desk.p.captions.max_chars = 60;
    let key = Key {
        scale: 0.84,
        y: -0.08,
        ..Key::default()
    };
    desk.p.main_mut().items[0].motion = Some(Motion {
        keys: vec![key],
        ..Motion::default()
    });
    let scene = desk.scene(0.0, &[]);
    let steps = understand("make the screen bigger", &scene);
    let done = run_all(&steps, &scene, &mut |_| {}, &Stop::default()).unwrap();
    let full = &done.project;
    assert!(full.main().items[0].motion.is_none());
    assert!(full.canvas.backdrop.is_none());
    assert_eq!(full.captions.position, 0.88);
    assert_eq!(full.captions.max_chars, 42);
    super::results::on_the_words(&desk, full);
    assert!(apart(&frame(&desk, &desk.p, 4.0), &frame(&desk, full, 4.0)) > 1.0);
    desk.p = done.project;
    nothing(&desk, "fill_frame");
    desk.p.canvas = Canvas::new(900, 900);
    desk.p.main_mut().items[0].clip_mut().unwrap().fit = crate::project::Fit::Contain;
    assert!(desk.refuses("fill_frame").contains("edges"));
}

#[test]
fn a_screen_made_vertical_shows_whole_with_its_captions_under_it() {
    let mut desk = montage(VideoKind::Tutorial);
    desk.p.captions.position = 0.88;
    let done = desk.keep("change_shape shape=9:16");
    let main = &done.project.main().items;
    assert!(
        main.iter()
            .all(|item| item.clip().unwrap().fit == crate::project::Fit::Contain)
    );
    assert!(done.project.canvas.backdrop.is_some());
    // The picture ends at 66% of the height.
    assert!((0.68..0.83).contains(&desk.p.captions.position));
    desk.keep("change_shape shape=16:9");
    assert_eq!(desk.p.captions.position, 0.88);
}

#[test]
fn words_with_no_room_behind_the_head_go_and_it_is_said() {
    let mut desk = desk();
    desk.p.canvas = Canvas::landscape();
    apply(
        &mut desk.p,
        json!({ "op": "add_text", "text": "SPACE", "start": 3.0, "duration": 1.2, "preset": "mega" }),
    );
    desk.keep("crop_to part=face");
    let done = desk.run("change_shape shape=9:16");
    let shown = texts(&done.project).iter().any(|text| text.0 == "SPACE");
    let said = done.warnings.iter().any(|line| line.contains("SPACE"));
    assert!(!shown && said, "{:?}", done.warnings);
}

/// Each of them is one step that Undo takes back.
#[test]
fn every_one_of_them_is_one_step_to_undo() {
    let mut desk = three();
    desk.keep("add_music bed=beat");
    desk.p.save(&desk.file).unwrap();
    let dir = desk.file.parent().unwrap().to_path_buf();
    for ask in [
        "filter look=golden",
        "colors change=warmer",
        "effect effect=grain",
        "smooth_skin",
        "mirror",
        "crop_to part=closer",
        "corner_picture file=earth.jpg",
        "side_by_side file=drone.mp4",
        "transition kind=slide_left",
        "freeze at=4",
        "reverse from=0 to=2",
        "speed_ramp from=0 to=3",
        "clip_sound clips=this",
        "beat_marks",
        "fill_sides",
        "clean_voice",
        "voice_effect effect=phone",
        "volume of=music change=quieter",
        "mute from=1 to=2",
    ] {
        let done = desk.run(ask);
        assert_ne!(done.project, desk.p, "{ask}");
        let saves = desk.ws.snapshots(&dir).unwrap().len();
        desk.ws.save_project(&dir, &done.project).unwrap();
        assert_eq!(desk.ws.snapshots(&dir).unwrap().len(), saves + 1, "{ask}");
        let back = desk.ws.undo(&dir).unwrap();
        assert_eq!(back.tracks, desk.p.tracks, "{ask}");
        assert_eq!(
            (back.canvas, back.look),
            (desk.p.canvas.clone(), desk.p.look.clone()),
            "{ask}"
        );
    }
}

#[test]
fn a_recording_that_was_added_later_is_listened_to_before_anything_is_cut() {
    let mut desk = desk();
    let dir = desk.file.parent().unwrap().to_path_buf();
    let file = desk.ws.inbox().join("later.mp4");
    std::fs::copy(desk.ws.inbox().join(sample::SAMPLE_NAME), &file).unwrap();
    let id = desk
        .ws
        .add_asset(&mut desk.p, &dir, &file, AssetRole::Source)
        .unwrap();
    let end = length(&desk.p);
    apply(
        &mut desk.p,
        json!({ "op": "add_clip", "asset": id, "duration": 9.0 }),
    );
    assert!(crate::recipes::unheard(&dir, &desk.p).unwrap());

    let shown = |p: &Project| {
        let pages = crate::captions::current(p).iter();
        pages.filter(|page| page.start > end).count()
    };
    assert_eq!(shown(&desk.p), 0);
    let done = desk.run("add_captions");
    assert!(shown(&done.project) > 1, "the new recording has captions");
    let first = |p: &Project| crate::captions::current(p)[0].body.clone();
    assert_eq!(first(&done.project), first(&desk.p), "the others stay");
    // A second time there is nothing left to do.
    desk.p = done.project;
    assert!(desk.refuses("add_captions").contains("already there"));

    // Nothing said in it goes when the video gets shorter by its pauses alone.
    std::fs::remove_file(dir.join(format!("transcript-{id}.json"))).unwrap();
    let words = |p: &Project| {
        let heard = crate::recipes::heard(&dir, p).unwrap();
        heard.iter().map(|t| t.placed_words(p).len()).sum::<usize>()
    };
    let done = desk.run("cut_pauses");
    assert_eq!(words(&done.project), words(&desk.p));
    assert!(dir.join(format!("transcript-{id}.json")).is_file());
}

#[test]
fn everything_the_prompt_box_offers_is_understood() {
    let mut desk = three();
    desk.keep("add_captions");
    let first = desk.p.main().items[1].id.clone();
    let mut lost = Vec::new();
    for selection in [vec![], vec![first]] {
        let scene = desk.scene(4.0, &selection);
        for action in all() {
            if action.inputs.iter().any(|input| input.required) {
                continue;
            }
            // These need a clip to be chosen, that one a place in the picture, and the last a video
            // without pictures.
            let slower = ["slow_motion", "speed_up"].contains(&action.id);
            if (slower && selection.is_empty()) || ["hide_this", "background"].contains(&action.id)
            {
                continue;
            }
            for way in action.words {
                let found: Vec<&str> = understand(way, &scene).iter().map(|m| m.action).collect();
                if found != [action.id] {
                    lost.push(format!("{way}: {found:?}"));
                }
            }
        }
    }
    assert!(lost.is_empty(), "{}", lost.join("\n"));
}
