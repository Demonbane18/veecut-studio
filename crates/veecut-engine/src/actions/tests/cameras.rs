//! Switching between cameras that recorded the same talk.

use super::*;
use crate::project::{Camera, Turn};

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
