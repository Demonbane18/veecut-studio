use super::*;
use crate::project::{Canvas, Caption, FaceSample, TextPreset, VideoKind, Word};
use crate::render::render_frame;

/// Ten seconds of a grey picture.
fn edit(canvas: Canvas) -> (tempfile::TempDir, Project) {
    let dir = tempfile::tempdir().unwrap();
    let grey = image::RgbaImage::from_pixel(64, 64, image::Rgba([90, 90, 90, 255]));
    grey.save(dir.path().join("grey.png")).unwrap();
    let mut project = Project::new("Stickers", VideoKind::default(), canvas);
    project.assets.push(Asset {
        id: "grey".into(),
        path: "grey.png".into(),
        kind: AssetKind::Image,
        role: AssetRole::Source,
        duration: 0.0,
        width: 64,
        height: 64,
        fps: 0.0,
        has_audio: false,
    });
    let clip = ItemBody::Clip(Clip::new("grey", 0.0));
    let main = project.main_mut();
    main.items.push(Item::new("clip-1", 0.0, 10.0, clip));
    project.normalize();
    project.validate().unwrap();
    (dir, project)
}

/// How many pixels are not the grey of the picture at `t`.
fn drawn(project: &Project, dir: &Path, t: f64) -> usize {
    let (w, h) = (project.canvas.width / 8, project.canvas.height / 8);
    let frame = render_frame(project, dir, t, w, h).unwrap();
    let (pixels, _) = frame.data().as_chunks::<4>();
    let grey = |p: &&[u8; 4]| p[..3].iter().any(|v| v.abs_diff(90) > 12);
    pixels.iter().filter(grey).count()
}

#[test]
fn every_sticker_lands_whole_on_a_tall_and_a_wide_video() {
    let mut ids = std::collections::HashSet::new();
    assert!(
        all()
            .map(|s| s.picture().map_or(0, <[u8]>::len))
            .sum::<usize>()
            < 2_500_000
    );
    for canvas in [Canvas::vertical(), Canvas::landscape()] {
        ids.clear();
        let (dir, empty) = edit(canvas);
        let pixels = (empty.canvas.width / 8 * empty.canvas.height / 8) as usize;
        for sticker in all() {
            assert!(ids.insert(sticker.id()), "{} is there twice", sticker.id());
            let mut project = empty.clone();
            let id = add(&mut project, dir.path(), sticker, &Put::at(2.0)).unwrap();
            let item = project.item(&id).unwrap();
            assert_eq!((item.start, item.duration), (2.0, 3.0));
            assert!(is_sticker(&project, item));
            let seen = drawn(&project, dir.path(), 3.5);
            assert!(
                seen * 250 > pixels && seen * 4 < pixels,
                "{}: {seen} of {pixels} pixels",
                sticker.id()
            );
            assert_eq!(drawn(&project, dir.path(), 5.5), 0, "{}", sticker.id());
        }
    }
}

#[test]
fn people_find_a_sticker_in_english_and_tagalog() {
    for (words, name) in [
        ("fire", "Fire"),
        ("a fire sticker", "Fire"),
        ("apoy", "Fire"),
        ("heart", "Red heart"),
        ("puso", "Red heart"),
        ("red hearts", "Red heart"),
        ("thumbs up", "Like"),
        ("ok", "OK"),
        ("salamat", "Thank you"),
        ("tawa", "Laughing"),
        ("iyak", "Crying"),
        ("pera", "Money bag"),
        ("kape", "Coffee"),
        ("pasko", "Christmas tree"),
        ("kanin", "Rice"),
        ("bagyo", "Rain"),
        ("star", "Star"),
        ("arrow", "Arrow right"),
        ("tama", "Check"),
        ("bago", "New"),
        ("sundan", "Follow"),
        ("subscribe", "Subscribe"),
        ("100", "100"),
        ("hand_with_index_finger_and_thumb_crossed", "Finger heart"),
    ] {
        assert_eq!(find(words).map(|s| s.name), Some(name), "{words}");
    }
    assert!(find("quarterly report").is_none() && find("").is_none() && find("sticker").is_none());
    let names = |words: &str| -> Vec<&str> { search(words).iter().map(|s| s.name).collect() };
    assert!(names("christ").contains(&"Santa"), "half a word is enough");
    assert_eq!(names("food").first(), Some(&"Pizza"));
    assert!(names("food").len() >= 12, "a kind finds all of it");
}

#[test]
fn stickers_keep_off_the_face_and_off_each_other() {
    let (dir, mut project) = edit(Canvas::vertical());
    let film = &mut project.assets[0];
    (film.kind, film.duration) = (AssetKind::Video, 10.0);
    (film.width, film.height, film.fps) = (1080, 1920, 30.0);
    // A face where the first sticker would go.
    let face = |t| FaceSample {
        t,
        x: 0.55,
        y: 0.12,
        w: 0.4,
        h: 0.25,
    };
    project.faces.insert(
        "grey".into(),
        (0..=10).map(|t| face(f64::from(t))).collect(),
    );
    let before = project.clone();
    let mut frames: Vec<Rect> = Vec::new();
    for _ in 0..4 {
        let base = project.clone();
        let id = add(
            &mut project,
            dir.path(),
            find("fire").unwrap(),
            &Put::at(1.0),
        )
        .unwrap();
        // What Studio applies makes the same edit, and keeps what somebody else changed meanwhile.
        let changes = ops::added(&base, &project);
        let mut other = base.clone();
        other.name = "Renamed".into();
        ops::apply_all(&mut other, &changes).unwrap();
        assert_eq!(other.name, "Renamed");
        assert_eq!(
            (&other.tracks, &other.assets),
            (&project.tracks, &project.assets)
        );
        frames.push(project.item(&id).unwrap().clip().unwrap().frame.unwrap());
    }
    let apart = |a: &Rect, b: &Rect| {
        a.x + a.w <= b.x + 1e-4
            || b.x + b.w <= a.x + 1e-4
            || a.y + a.h <= b.y + 1e-4
            || b.y + b.h <= a.y + 1e-4
    };
    let face = Rect {
        x: 0.55,
        y: 0.12,
        w: 0.4,
        h: 0.25,
    };
    for (i, frame) in frames.iter().enumerate() {
        assert!(apart(frame, &face), "{i} lies on the face: {frame:?}");
        assert!(frames[..i].iter().all(|other| apart(frame, other)), "{i}");
    }
    assert_eq!(
        project.assets.len(),
        before.assets.len() + 1,
        "one file for all"
    );
    // They keep off a title that is already there.
    let mut titled = before.clone();
    let title = Op::AddText {
        text: "A long title at the top".into(),
        start: 0.0,
        duration: 5.0,
        preset: TextPreset::Title,
        position: Some(Point::new(0.5, 0.2)),
        style: None,
        anim_in: None,
        anim_out: None,
        track: None,
    };
    let done = ops::apply(&mut titled, &title).unwrap();
    let ItemBody::Text(title) = &titled.item(&done.items[0]).unwrap().body else {
        panic!("not a text");
    };
    let words = graphics::text_frame(title, &titled.canvas).unwrap();
    let fire = find("fire").unwrap();
    let id = add(&mut titled, dir.path(), fire, &Put::at(1.0)).unwrap();
    let frame = titled.item(&id).unwrap().clip().unwrap().frame.unwrap();
    assert!(apart(&frame, &words), "over the title: {frame:?}");
    // Close up, a face and a title leave little room: it gets smaller before it covers either.
    let mut close = before.clone();
    let large = |t| FaceSample {
        t: f64::from(t),
        x: 0.1,
        y: 0.1,
        w: 0.8,
        h: 0.5,
    };
    let faces = (0..=10).map(large).collect();
    close.faces.insert("grey".into(), faces);
    let title = Op::AddText {
        text: "Big news".into(),
        start: 0.0,
        duration: 5.0,
        preset: TextPreset::Hook,
        position: Some(Point::new(0.48, 0.74)),
        style: None,
        anim_in: None,
        anim_out: None,
        track: None,
    };
    let done = ops::apply(&mut close, &title).unwrap();
    let ItemBody::Text(title) = &close.item(&done.items[0]).unwrap().body else {
        panic!("not a text");
    };
    let words = graphics::text_frame(title, &close.canvas).unwrap();
    for name in ["fire", "new"] {
        let mut close = close.clone();
        let sticker = find(name).unwrap();
        let id = add(&mut close, dir.path(), sticker, &Put::at(1.0)).unwrap();
        let frame = match &close.item(&id).unwrap().body {
            ItemBody::Clip(clip) => clip.frame.unwrap(),
            ItemBody::Text(text) => graphics::text_frame(text, &close.canvas).unwrap(),
            _ => panic!("neither"),
        };
        let share = |other: Rect| {
            let w = (frame.x + frame.w).min(other.x + other.w) - frame.x.max(other.x);
            let h = (frame.y + frame.h).min(other.y + other.h) - frame.y.max(other.y);
            w.max(0.0) * h.max(0.0) / (frame.w * frame.h)
        };
        let face = Rect {
            x: 0.1,
            y: 0.1,
            w: 0.8,
            h: 0.5,
        };
        assert!(
            share(words) < 0.25,
            "{name} on the title: {frame:?} {words:?}"
        );
        assert!(share(face) < 0.1, "{name} on the face: {frame:?}");
    }
    // While somebody speaks they keep off the words as well.
    let mut spoken = before.clone();
    spoken.captions.position = 0.5;
    let track = spoken.track_of_kind(TrackKind::Captions).unwrap();
    let word = json!({ "words": [{ "text": "Hello", "start": 0.0, "end": 4.0 }] });
    let words = serde_json::from_value(word).unwrap();
    let caption = Item::new("cap-1", 0.0, 5.0, ItemBody::Caption(words));
    spoken.tracks[track].items.push(caption);
    let words = Rect {
        x: 0.0,
        y: 0.45,
        w: 1.0,
        h: 0.1,
    };
    for _ in 0..2 {
        let fire = find("fire").unwrap();
        let id = add(&mut spoken, dir.path(), fire, &Put::at(1.0)).unwrap();
        let frame = spoken.item(&id).unwrap().clip().unwrap().frame.unwrap();
        assert!(apart(&frame, &words), "over the captions: {frame:?}");
    }
    // A place of its own choosing wins, and near the end it starts earlier instead of running on.
    let put = Put {
        center: Some(Point::CENTER),
        ..Put::at(9.9)
    };
    let id = add(&mut project, dir.path(), find("ok").unwrap(), &put).unwrap();
    let item = project.item(&id).unwrap();
    assert_eq!((item.start, item.end()), (9.0, 10.0));
    let frame = item.clip().unwrap().frame.unwrap();
    assert!((frame.x + frame.w / 2.0 - 0.5).abs() < 1e-6);
    let before = project.clone();
    let late = add(
        &mut project,
        dir.path(),
        find("ok").unwrap(),
        &Put::at(500.0),
    );
    assert!(late.unwrap_err().to_string().contains("past the end"));
    assert_eq!(project, before);
}

#[test]
fn a_sticker_is_seen_beside_the_title_and_captions_stay() {
    let (dir, mut project) = edit(Canvas::vertical());
    let film = &mut project.assets[0];
    (film.kind, film.duration) = (AssetKind::Video, 10.0);
    (film.width, film.height, film.fps) = (1080, 1920, 30.0);
    let face = |t| FaceSample {
        t: f64::from(t),
        x: 0.35,
        y: 0.28,
        w: 0.3,
        h: 0.18,
    };
    let faces = (0..=10).map(face).collect();
    project.faces.insert("grey".into(), faces);
    // Where the first cut has them: low, because of the face.
    project.captions.position = 0.25;
    project.captions.size = 0.045;
    let track = project.track_of_kind(TrackKind::Captions).unwrap();
    for page in 0..5 {
        let words = vec![Word {
            text: "geomagnetic storms".into(),
            start: 0.0,
            end: 2.0,
            emphasis: false,
        }];
        let body = ItemBody::Caption(Caption { words });
        let item = Item::new(format!("page-{page}"), f64::from(page) * 2.0, 2.0, body);
        project.tracks[track].items.push(item);
    }
    let title = Op::AddText {
        text: "What the sun does to us".into(),
        start: 0.0,
        duration: 3.0,
        preset: TextPreset::Hook,
        position: None,
        style: None,
        anim_in: None,
        anim_out: None,
        track: None,
    };
    let title = ops::apply(&mut project, &title).unwrap().items[0].clone();
    let mut graphics = graphics::Graphics::new();
    let captions = graphics.caption_placements(&project);
    let size = (project.canvas.width, project.canvas.height);
    let title = project.item(&title).unwrap();
    let words = graphics.text_box(&project.canvas, title, size).unwrap();
    for name in ["sparkles", "fire", "new", "arrow"] {
        let mut project = project.clone();
        let id = add(&mut project, dir.path(), find(name).unwrap(), &Put::at(1.0));
        let item = project.item(&id.unwrap()).unwrap().clone();
        let frame = match &item.body {
            ItemBody::Clip(clip) => clip.frame.unwrap(),
            ItemBody::Shape(shape) => shape.frame.unwrap(),
            _ => graphics.text_box(&project.canvas, &item, size).unwrap(),
        };
        assert_eq!(graphics.caption_placements(&project), captions, "{name}");
        let pages = captions.iter().filter(|page| page.start < item.end());
        for other in pages.map(|page| page.bounds).chain([words]) {
            let apart = frame.x + frame.w <= other.x
                || other.x + other.w <= frame.x
                || frame.y + frame.h <= other.y
                || other.y + other.h <= frame.y;
            assert!(apart, "{name} at {frame:?} is under {other:?}");
        }
    }
}

#[test]
fn a_loop_moves_pictures_shapes_and_labels() {
    for name in ["fire", "arrow_right", "new"] {
        let (dir, mut project) = edit(Canvas::vertical());
        let id = add(&mut project, dir.path(), find(name).unwrap(), &Put::at(0.0)).unwrap();
        let sizes = |project: &Project| {
            let at = [1.0, 1.2, 1.4, 1.6].map(|t| drawn(project, dir.path(), t));
            (*at.iter().min().unwrap(), *at.iter().max().unwrap())
        };
        let (least, most) = sizes(&project);
        assert_eq!(least, most, "{name} is still");
        let op = set_repeat(project.item(&id).unwrap(), LoopAnim::Pulse);
        ops::apply(&mut project, &op).unwrap();
        assert_eq!(repeat(project.item(&id).unwrap()), LoopAnim::Pulse);
        let (least, most) = sizes(&project);
        assert!(
            most as f64 > least as f64 * 1.05,
            "{name}: {least} to {most}"
        );
        let same = Put {
            repeat: LoopAnim::Pulse,
            ..Put::at(0.0)
        };
        let id = add(&mut project, dir.path(), find(name).unwrap(), &same).unwrap();
        assert_eq!(repeat(project.item(&id).unwrap()), LoopAnim::Pulse);
    }
}

#[test]
fn own_pictures_of_one_name_do_not_replace_each_other() {
    let (dir, mut project) = edit(Canvas::vertical());
    let from = tempfile::tempdir().unwrap();
    let file = from.path().join("logo.png");
    let mut paths = Vec::new();
    for side in [40, 80, 80] {
        image::RgbaImage::from_pixel(side, 20, image::Rgba([250, 0, 0, 255]))
            .save(&file)
            .unwrap();
        let id = add_file(&mut project, dir.path(), &file, &Put::at(0.0)).unwrap();
        let clip = project.item(&id).unwrap().clip().unwrap().clone();
        let asset = project.asset(&clip.asset).unwrap();
        assert_eq!(asset.width, side);
        let frame = clip.frame.unwrap();
        let shape = frame.w * 1080.0 / (frame.h * 1920.0);
        assert!((shape - side as f32 / 20.0).abs() < 0.01, "keeps its shape");
        paths.push(asset.path.clone());
    }
    assert!(paths[0] != paths[1] && paths[1] == paths[2], "{paths:?}");
    let text = from.path().join("notes.png");
    std::fs::write(&text, "no picture").unwrap();
    let before = project.clone();
    assert!(add_file(&mut project, dir.path(), &text, &Put::at(0.0)).is_err());
    assert_eq!(project, before);
}

/// Every sticker on one sheet, to look at: `VEECUT_PROOF=<file.png> cargo test -p veecut-engine
/// sticker_sheet -- --ignored`.
#[test]
#[ignore = "writes a picture to look at"]
fn sticker_sheet() {
    let out = std::env::var_os("VEECUT_PROOF").expect("VEECUT_PROOF");
    let (dir, empty) = edit(Canvas::square());
    let (side, across) = (150, 12);
    let every: Vec<_> = all().collect();
    let down = every.len().div_ceil(across) as u32;
    let mut sheet = image::RgbaImage::new(side * across as u32, side * down);
    for (i, sticker) in every.iter().enumerate() {
        let mut project = empty.clone();
        let put = Put {
            center: Some(Point::CENTER),
            ..Put::at(0.0)
        };
        add(&mut project, dir.path(), sticker, &put).unwrap();
        let frame = render_frame(&project, dir.path(), 1.5, 300, 300).unwrap();
        let frame = image::RgbaImage::from_raw(300, 300, frame.take()).unwrap();
        let part = image::imageops::crop_imm(&frame, 75, 75, side, side).to_image();
        let (x, y) = (i % across, i / across);
        let (x, y) = (x as i64 * i64::from(side), y as i64 * i64::from(side));
        image::imageops::overlay(&mut sheet, &part, x, y);
    }
    sheet.save(out).unwrap();
}
