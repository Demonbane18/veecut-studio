//! Switching between cameras that recorded the same talk.

use super::*;
use crate::project::{Camera, Item, ItemBody, TextPreset, Turn};

/// Camera 1 is the sample recording and camera 2 a picture that began 1.3 s later. The edit shows
/// camera 1 in three clips, with a pause cut out before the second, over one voice.
fn podcast() -> Desk {
    let mut desk = desk();
    let dir = desk.file.parent().unwrap().to_path_buf();
    let other = desk.ws.inbox().join("cam-b.mp4");
    let input = "testsrc2=s=320x180:r=30:d=26.7";
    media::run(
        Command::new(media::ffmpeg().unwrap())
            .args(["-v", "error", "-f", "lavfi", "-i", input])
            .args(["-pix_fmt", "yuv420p"])
            .arg(&other),
    )
    .unwrap();
    let mut p = Project::new("Podcast", VideoKind::Podcast, Canvas::landscape());
    let talk = desk.ws.inbox().join(sample::SAMPLE_NAME);
    for (file, role) in [
        (&talk, AssetRole::Source),
        (&other, AssetRole::Source),
        (&talk, AssetRole::Voice),
    ] {
        desk.ws.add_asset(&mut p, &dir, file, role).unwrap();
    }
    apply(
        &mut p,
        json!({ "op": "add_track", "kind": "audio", "name": "Voice" }),
    );
    let voice = p.tracks.last().unwrap().id.clone();
    let mut start = 0.0;
    for (from, to) in [(0.5, 9.0), (10.0, 20.0), (20.0, 26.0)] {
        apply(
            &mut p,
            json!({ "op": "add_clip", "asset": "asset-1", "src_in": from, "duration": to - from }),
        );
        let id = p.main().items.last().unwrap().id.clone();
        apply(
            &mut p,
            json!({ "op": "patch", "item": id, "patch": { "muted": true } }),
        );
        apply(
            &mut p,
            json!({ "op": "add_clip", "asset": "asset-3", "track": voice, "start": start, "src_in": from, "duration": to - from }),
        );
        start += to - from;
    }
    let mut words = sample::transcript(&talk, "asset-3").unwrap();
    words.asset = "asset-3".into();
    words.save(&dir.join("transcript.json")).unwrap();
    let turn = |from: f64, to: f64| Turn {
        from,
        to,
        ..Turn::default()
    };
    let camera = |offset: f64, turns: Vec<Turn>| Camera {
        offset: Some(offset),
        turns,
    };
    // The second person speaks from 12 to 18 s of the talk.
    let first = camera(0.0, vec![turn(0.0, 12.0), turn(18.0, 28.0)]);
    p.cameras.insert("asset-1".into(), first);
    p.cameras
        .insert("asset-2".into(), camera(-1.3, vec![turn(10.7, 16.7)]));
    p.save(&desk.file).unwrap();
    desk.p = p;
    desk
}

/// The camera at each moment, after checking that every picture is of the moment people hear.
fn on(p: &Project) -> Vec<(f64, usize)> {
    let voice = &p.tracks.last().unwrap().items;
    let mut shots: Vec<(f64, usize)> = Vec::new();
    for item in &p.main().items {
        let clip = item.clip().unwrap();
        let heard = voice.iter().rfind(|v| v.start <= item.start + 0.01);
        let heard = heard.unwrap();
        let moment = heard.clip().unwrap().src_in + item.start - heard.start;
        let offset = p.cameras[&clip.asset].offset.unwrap();
        let late = clip.src_in - offset - moment;
        assert!(late.abs() < 0.01, "{} is {late} s off the sound", item.id);
        let camera = if clip.asset == "asset-1" { 1 } else { 2 };
        if shots.last().is_none_or(|shot| shot.1 != camera) {
            shots.push(((item.start * 10.0).round() / 10.0, camera));
        }
    }
    shots
}

#[test]
fn another_camera_shows_the_same_moment_and_the_edit_stays_as_long() {
    let mut desk = podcast();
    let length = desk.p.duration();
    // The talk goes on: 5 s of the edit are 5.5 s of the talk, and 12 s are 13.5 s.
    desk.keep("switch_camera camera=2 from=5 to=12");
    assert_eq!(on(&desk.p), [(0.0, 1), (5.0, 2), (12.0, 1)]);
    // Live, from the playhead to where the camera changes anyway, and not inside a word.
    let done = desk.try_at(14.0, "switch_camera").unwrap();
    let shots = on(&done.project);
    assert!(
        matches!(shots[..], [_, _, _, (at, 2)] if (13.0..=15.0).contains(&at)),
        "{shots:?}"
    );
    assert!((done.project.duration() - length).abs() < 1e-6);
    // Back to the first camera, all of it.
    desk.keep("switch_camera camera=1 from=0 to=24.5");
    assert_eq!(on(&desk.p), [(0.0, 1)]);
    desk.refuses("switch_camera camera=1 from=0 to=24.5");
    desk.refuses("switch_camera camera=1 from=3 to=6");
    let no = desk.refuses("switch_camera camera=3");
    assert!(no.contains("2 cameras"), "{no}");
}

#[test]
fn a_camera_shows_only_while_it_was_recording() {
    let mut desk = podcast();
    // Camera 2 began 1.3 s into the talk, the edit at 0.5 s.
    let done = desk.keep("switch_camera camera=2 from=0 to=12");
    assert_eq!(on(&desk.p), [(0.0, 1), (0.8, 2), (12.0, 1)]);
    assert_eq!(done.warnings.len(), 1, "{:?}", done.warnings);
    let no = podcast().refuses("switch_camera camera=2 from=0 to=0.5");
    assert!(no.contains("not recording"), "{no}");
}

#[test]
fn cameras_go_to_whoever_speaks_or_take_turns() {
    let mut desk = podcast();
    desk.keep("switch_camera camera=speaker");
    // 12 and 18 s of the talk, where a pause of 1.5 s was cut out before.
    assert_eq!(on(&desk.p), [(0.0, 1), (10.5, 2), (16.5, 1)]);
    let pieces = desk.p.main().items.len();
    desk.keep("switch_camera camera=turns every=5");
    let shots = on(&desk.p);
    let ends: Vec<f64> = shots
        .iter()
        .skip(1)
        .map(|s| s.0)
        .chain([desk.p.duration()])
        .collect();
    for (shot, end) in shots.iter().zip(&ends) {
        assert!((2.5..=10.0).contains(&(end - shot.0)), "{shots:?}");
    }
    assert!(shots.len() >= 4, "{shots:?}");
    // Back again, and no cuts are left behind.
    let length = desk.p.duration();
    desk.keep("switch_camera camera=speaker");
    assert_eq!(on(&desk.p), [(0.0, 1), (10.5, 2), (16.5, 1)]);
    assert_eq!(desk.p.main().items.len(), pieces);
    assert!((desk.p.duration() - length).abs() < 1e-6);
}

#[test]
fn one_camera_is_no_choice() {
    let no = desk().refuses("switch_camera");
    assert!(no.contains("one camera"), "{no}");
}

#[test]
fn another_camera_brings_its_own_framing() {
    let mut desk = podcast();
    let face = crate::project::FaceSample {
        t: 5.0,
        x: 0.6,
        y: 0.2,
        w: 0.1,
        h: 0.2,
    };
    desk.p.faces.insert("asset-2".into(), vec![face]);
    let clip = desk.p.main().items[1].id.clone();
    let own = json!({
        "mask": { "asset": "asset-1", "offset": 10.0, "blur": 0.5 },
        "crop": { "x": 0.0, "y": 0.0, "w": 0.5, "h": 0.5 },
        "turn": 1,
        "zooms": [{ "at": 1.0, "duration": 2.0, "scale": 1.3, "focus": { "x": 0.1, "y": 0.1 } }],
    });
    apply(
        &mut desk.p,
        json!({ "op": "patch", "item": clip, "patch": own }),
    );
    let done = desk.keep("switch_camera camera=2 from=8.5 to=18.5");
    let shown = desk.p.main().items.iter().filter_map(Item::clip);
    let shown = shown.filter(|clip| clip.asset == "asset-2").next().unwrap();
    assert_eq!((&shown.mask, shown.crop, shown.turn), (&None, None, 0));
    let aim = shown.zooms[0].focus.unwrap();
    assert!((aim.x - 0.65).abs() < 0.01 && (aim.y - 0.3).abs() < 0.01);
    assert!(done.warnings.iter().any(|w| w.contains("background")));
}

#[test]
fn a_stabilized_camera_is_still_that_camera() {
    let mut desk = podcast();
    // As stabilizing the second clip leaves it: a file made from 10 to 20 s of camera 1.
    let dir = desk.file.parent().unwrap().to_path_buf();
    std::fs::create_dir_all(dir.join("media")).unwrap();
    let file = dir.join("media/talk-steady-1.mov");
    std::fs::copy(desk.ws.inbox().join(sample::SAMPLE_NAME), &file).unwrap();
    let origin = json!({ "asset": "asset-1", "path": "x.mp4", "from": 10.0, "to": 20.0,
        "tool": "steady", "strength": "medium", "before": 1.0, "after": 0.1, "zoom": 1.0, "way": [] });
    std::fs::write(
        dir.join("media/talk-steady-1.mov.made.json"),
        origin.to_string(),
    )
    .unwrap();
    let steady = (desk
        .ws
        .add_asset(&mut desk.p, &dir, &file, AssetRole::Source))
    .unwrap();
    let clip = desk.p.main().items[1].id.clone();
    apply(
        &mut desk.p,
        json!({ "op": "patch", "item": clip, "patch": { "asset": steady, "src_in": 0.0 } }),
    );
    // Its moment is the one people hear.
    let done = desk.try_at(12.0, "switch_camera camera=other").unwrap();
    let (_, item) = done.project.main_at(13.0).unwrap();
    let shown = item.clip().unwrap();
    assert_eq!(shown.asset, "asset-2");
    let moment = shown.src_in + 13.0 - item.start + 1.3;
    assert!((moment - 14.5).abs() < 0.05, "{moment}");
    let (_, before) = done.project.main_at(9.0).unwrap();
    assert_eq!(before.clip().unwrap().asset, steady);
}

/// From when to when the name `name` stands in the picture.
fn tag(p: &Project, name: &str) -> (f64, f64) {
    let named = |item: &&Item| match &item.body {
        ItemBody::Text(text) => is_name(item) && text.text.starts_with(name),
        _ => false,
    };
    let mut items = p.tracks.iter().flat_map(|track| &track.items);
    let tag = items.find(named).unwrap();
    (tag.start, tag.end())
}

fn is_name(item: &Item) -> bool {
    matches!(&item.body, ItemBody::Text(text) if text.preset == TextPreset::LowerThird)
}

#[test]
fn a_name_stays_beside_its_person_when_the_talk_gets_shorter() {
    let mut desk = podcast();
    desk.keep("switch_camera camera=speaker");
    desk.keep("name_tag name=Ana Reyes");
    desk.keep("name_tag name=Bea Cruz");
    // Ana's first turn goes, and with it the moment her name was on.
    desk.keep("cut_part from=0 to=10.5");
    assert_eq!(on(&desk.p), [(0.0, 2), (6.0, 1)]);
    let (from, to) = tag(&desk.p, "Ana");
    assert!(from >= 6.0 - 1e-6 && to - from >= 2.0, "{from} {to}");
    let (from, to) = tag(&desk.p, "Bea");
    assert!(to <= 6.0 + 1e-6 && to - from >= 2.0, "{from} {to}");
    // Nobody of that name is left in the video.
    let done = desk.run("cut_part from=6 to=14");
    let items = done.project.tracks.iter().flat_map(|track| &track.items);
    let names: Vec<&Item> = items.filter(|item| is_name(item)).collect();
    assert_eq!(names.len(), 1, "{names:?}");
}

#[test]
fn a_name_goes_to_the_one_who_speaks_and_the_next_to_somebody_else() {
    let mut desk = podcast();
    desk.keep("switch_camera camera=speaker");
    let done = desk.keep("name_tag name=Ana Reyes");
    // Two people, and nothing says which of them is Ana.
    assert_eq!(done.warnings.len(), 1, "{:?}", done.warnings);
    assert!(tag(&desk.p, "Ana").1 < 10.5);
    desk.keep("name_tag name=Bea Cruz");
    let (from, to) = tag(&desk.p, "Bea");
    assert!((10.4..12.0).contains(&from) && to <= 16.51, "{from} {to}");
    let no = desk.refuses("name_tag name=Carla");
    assert!(no.contains("at 0:"), "{no}");
    desk.keep("name_tag name=Bea Cruz role=Guest");
    assert_eq!(tag(&desk.p, "Bea"), (from, to));
    // The name of a file says whose camera it is.
    let mut desk = podcast();
    desk.keep("switch_camera camera=speaker");
    desk.p.assets[1].path = "inbox/bea-cam.mp4".into();
    let done = desk.run("name_tag name=Bea Cruz");
    assert_eq!(tag(&done.project, "Bea"), (from, to));
    assert!(done.warnings.is_empty(), "{:?}", done.warnings);
}

#[test]
fn a_clip_that_slipped_is_in_step_again() {
    let mut desk = podcast();
    desk.keep("switch_camera camera=speaker");
    let slip = |p: &mut Project| {
        for i in [1, 2] {
            let item = &p.main().items[i];
            let (id, at) = (item.id.clone(), item.clip().unwrap().src_in + 0.8);
            apply(
                p,
                json!({ "op": "patch", "item": id, "patch": { "src_in": at } }),
            );
        }
    };
    slip(&mut desk.p);
    for ask in [
        "switch_camera camera=speaker",
        "switch_camera camera=2 from=0 to=24.5",
    ] {
        // `on` checks that every picture is of the moment people hear.
        assert!(!on(&desk.run(ask).project).is_empty());
    }
}
