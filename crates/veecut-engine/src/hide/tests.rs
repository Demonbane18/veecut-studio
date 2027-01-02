use super::*;
use crate::project::{Canvas, VideoKind};

fn word(text: &str, x: f32, y: f32) -> Word {
    (
        text.into(),
        Rect {
            x,
            y,
            w: 0.1,
            h: 0.02,
        },
    )
}

fn seen(from: usize, to: usize, y: f32) -> Seen {
    let words = vec![
        word("By", 0.1, y),
        word("Maria", 0.2, y),
        word("Santos", 0.31, y),
        word("today", 0.42, y),
    ];
    Seen {
        to,
        words,
        path: vec![(from, 0, 0)],
        lost: None,
        under: false,
    }
}

fn covers(spots: &[Spot], t: f64, x: f32, y: f32) -> bool {
    spots.iter().any(|s| {
        let p = s.place;
        s.from <= t && t < s.to && (p.x..p.x + p.w).contains(&x) && (p.y..p.y + p.h).contains(&y)
    })
}

#[test]
fn a_name_is_covered_where_it_is_and_on_its_way_to_the_next_place() {
    let wanted = Wanted::new(&["Maria Santos".into()], []);
    // It stands, is read in no frame for a moment while the page scrolls, and stands again.
    let page = Page {
        fps: 30.0,
        size: (1280, 720),
        lines: vec![seen(30, 60, 0.5), seen(66, 90, 0.42)],
    };
    let spots = spots(&page, &wanted, false);
    for (t, y) in [
        (1.0, 0.51),
        (1.99, 0.51),
        (2.1, 0.46),
        (2.1, 0.44),
        (2.2, 0.43),
        (2.99, 0.43),
    ] {
        assert!(
            covers(&spots, t, 0.25, y) && covers(&spots, t, 0.4, y),
            "{t} {y}"
        );
    }
    // Neither the words beside it nor another time.
    assert!(!covers(&spots, 1.5, 0.15, 0.51) && !covers(&spots, 1.5, 0.47, 0.51));
    assert!(!covers(&spots, 0.5, 0.25, 0.51) && !covers(&spots, 3.5, 0.25, 0.43));
}

#[test]
fn what_is_covered_survives_the_file_and_an_older_build_refuses_it() {
    let mut p = Project::new("a", VideoKind::Tutorial, Canvas::landscape());
    let before = p.save_version();
    let place = Rect {
        x: -0.01,
        y: 0.25,
        w: 0.5,
        h: 0.0321,
    };
    let spot = Spot {
        from: 1.2345,
        to: 2.5,
        place,
    };
    p.hidden = Some(Hidden {
        what: vec!["names".into()],
        spots: [("asset-1".into(), vec![spot; 2])].into(),
    });
    let json = p.to_json().unwrap();
    assert!(json.contains("1234 2500 -100 2500 5000 321;1234"), "{json}");
    let back: Project = serde_json::from_str(&json).unwrap();
    let spots = &back.hidden.as_ref().unwrap().spots["asset-1"];
    assert!(spots.len() == 2 && spots[0].from <= spot.from && spots[0].to >= spot.to);
    assert!(before < 6 && back.version == 6);
    // Half a file covers half of the names.
    assert!(serde_json::from_str::<Project>(&json.replace("321;1234", "321;12x4")).is_err());
}

#[test]
fn a_cover_leaves_nothing_of_the_letters() {
    let mut p = Project::new("a", VideoKind::Tutorial, Canvas::landscape());
    let place = Rect {
        x: 0.25,
        y: 0.25,
        w: 0.5,
        h: 0.5,
    };
    let spot = Spot {
        from: 1.0,
        to: 2.0,
        place,
    };
    p.hidden = Some(Hidden {
        what: vec![],
        spots: [("a".into(), vec![spot])].into(),
    });
    let asset = Asset {
        id: "a".into(),
        path: "a.mp4".into(),
        kind: AssetKind::Video,
        role: crate::project::AssetRole::Source,
        duration: 9.0,
        width: 40,
        height: 20,
        fps: 30.0,
        has_audio: false,
    };
    let stripes: Vec<u8> = (0..40 * 20)
        .flat_map(|i| {
            [if i % 3 == 0 { 255 } else { 0 }; 3]
                .into_iter()
                .chain([255])
        })
        .collect();
    let covered_near = |t: f64, off: f64| {
        let mut px = stripes.clone();
        cover(
            p.hidden.as_ref().unwrap(),
            &asset,
            (t, off),
            &mut px,
            (40, 20),
            |r| r,
        );
        px
    };
    let covered = |t: f64| covered_near(t, 0.0);
    assert_eq!(covered(0.5), stripes);
    // Sped up, the picture can be a little ahead.
    assert!(covered(0.98) == stripes && covered_near(0.98, 1.0 / 30.0) != stripes);
    let px = covered(1.5);
    let at = |x: usize, y: usize| px[(y * 40 + x) * 4];
    let inside: Vec<u8> = (10..30)
        .flat_map(|x| (5..15).map(move |y| (x, y)))
        .map(|(x, y)| at(x, y))
        .collect();
    assert!(
        inside.iter().all(|v| *v == inside[0]) && (70..100).contains(&inside[0]),
        "{inside:?}"
    );
    assert_eq!((at(0, 0), at(3, 1)), (stripes[0], stripes[(40 + 3) * 4]));
}

/// A page with a name on it that scrolls, made by ffmpeg, and read by what this computer has for it.
#[test]
#[ignore = "needs a font and the text reader of this computer: cargo test -- --ignored hide::"]
fn a_scrolling_name_is_covered_in_every_frame() {
    let dir = tempfile::tempdir().unwrap();
    let ws = crate::workspace::Workspace::init(dir.path()).unwrap();
    let (folder, mut p) = ws
        .create_project("page", VideoKind::Tutorial, Canvas::landscape())
        .unwrap();
    let mut page = Project::new("page", VideoKind::Tutorial, Canvas::new(1280, 1440));
    let lines = [
        "Recent posts",
        "Maria Santos",
        "Hello everyone",
        "www.example.com/in/maria-santos-6b8",
        // Windows skips such a short one when it stands alone.
        "MJ V.",
    ];
    for (i, text) in lines.iter().enumerate() {
        let op = serde_json::json!({
            "op": "add_text", "text": text, "start": 0.0, "duration": 1.0, "preset": "plain",
            "position": { "x": 0.5, "y": (518.0 + i as f32 * 60.0) / 1440.0 },
            "style": { "size": 0.02, "color": "#101010" },
        });
        crate::ops::apply(&mut page, &serde_json::from_value(op).unwrap()).unwrap();
    }
    let mut picture = tiny_skia::Pixmap::new(1280, 1440).unwrap();
    picture.fill(tiny_skia::Color::WHITE);
    crate::graphics::Graphics::new().draw(&page, 0.5, &mut picture.as_mut());
    picture.save_png(dir.path().join("page.png")).unwrap();
    let file = dir.path().join("page.mp4");
    let mut cmd = crate::media::ffmpeg_command().unwrap();
    cmd.args(["-y", "-loop", "1", "-t", "3", "-r", "30", "-i"])
        .arg(dir.path().join("page.png"))
        .args([
            "-vf",
            "crop=1280:720:0:'if(lt(t,1),300,min(300+(t-1)*600,700))'",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(&file);
    crate::media::run(&mut cmd).unwrap();
    let id = ws
        .add_asset(&mut p, &folder, &file, crate::project::AssetRole::Source)
        .unwrap();
    crate::recipes::lay_main(&mut p, &id, &[(0.0, 3.0)]).unwrap();
    let stop = Stop::default();
    let mut job = Job {
        ws: &ws,
        dir: &folder,
        stop: &stop,
        progress: &mut |_| {},
    };
    let done = hide(
        &mut job,
        &mut p,
        &["names".into(), "links".into(), "MJ V".into()],
    )
    .unwrap();
    assert_eq!(done.names, ["MJ V", "Maria Santos"]);
    assert!(done.missing.is_empty());
    // What is not there is never said to be covered, whatever else is.
    let more = ["Hello everyone".to_string(), "Syra Velasco".to_string()];
    let done = hide(&mut job, &mut p.clone(), &more).unwrap();
    assert_eq!(done.missing, ["Syra Velasco"]);
    let mut tried = p.clone();
    hide(&mut job, &mut tried, &more).unwrap();
    assert!(!tried.hidden.unwrap().what.contains(&more[1]));
    assert!(unread(&p).is_empty() && warning(&p).is_none());
    // A file that came later was not read.
    std::fs::copy(&file, dir.path().join("later.mp4")).unwrap();
    let later = dir.path().join("later.mp4");
    let mut more = p.clone();
    let new = ws
        .add_asset(
            &mut more,
            &folder,
            &later,
            crate::project::AssetRole::Source,
        )
        .unwrap();
    crate::recipes::lay_main(&mut more, &new, &[(0.0, 1.0)]).unwrap();
    assert!(warning(&more).unwrap().contains("later.mp4"));
    let spots = &p.hidden.as_ref().unwrap().spots[&id];
    for frame in 0..90 {
        let t = f64::from(frame) / 30.0;
        let top = if t < 1.0 {
            300.0
        } else {
            (300.0 + (t - 1.0) * 600.0).min(700.0)
        };
        for line in [1.0, 3.0, 4.0] {
            let y = (500.0 + line * 60.0 + 18.0 - top) / 720.0;
            if (0.03..0.97).contains(&y) {
                assert!(covers(spots, t, 0.5, y as f32), "line {line} at {t}");
            }
        }
    }
}

#[test]
fn many_places_become_few_and_none_is_lost() {
    let place = |y: f32| Rect {
        x: 0.2,
        y,
        w: 0.2,
        h: 0.03,
    };
    // One that stands, read in two ways, and one that scrolls through for a second.
    let mut all = vec![(0, 300, place(0.5)), (100, 104, place(0.501))];
    all.extend((0..30).map(|i| (i, i + 1, place(0.9 - i as f32 * 0.01))));
    let few = fewer(all.clone(), Vec::new());
    assert!(few.len() <= 16, "{}", few.len());
    for (from, to, place) in all {
        for frame in from..to {
            let (x, y) = (place.x + place.w / 2.0, place.y + place.h / 2.0);
            let over = |r: Rect| (r.x..r.x + r.w).contains(&x) && (r.y..r.y + r.h).contains(&y);
            assert!(
                few.iter()
                    .any(|(a, b, r)| (*a..*b).contains(&frame) && over(*r)),
                "{frame} {y}"
            );
        }
    }
}

#[test]
fn the_same_name_on_every_line_is_not_one_tall_bar() {
    let wanted = Wanted::new(&["Maria Santos".into()], []);
    // Three comments of hers, read again and again while a camera picture moves beside them.
    let lines = (0..10).flat_map(|i| [0.3, 0.36, 0.42].map(|y| seen(i * 9, i * 9 + 9, y)));
    let page = Page {
        fps: 30.0,
        size: (1280, 720),
        lines: lines.collect(),
    };
    let spots = spots(&page, &wanted, false);
    for t in [0.9, 1.5, 2.5] {
        assert!(covers(&spots, t, 0.3, 0.31) && covers(&spots, t, 0.3, 0.37));
        assert!(
            !covers(&spots, t, 0.3, 0.34) && !covers(&spots, t, 0.3, 0.4),
            "{t}"
        );
    }
}

#[test]
fn a_line_that_moves_twice_in_a_minute_is_covered_where_it_is() {
    let wanted = Wanted::new(&["Maria Santos".into()], []);
    let mut line = seen(0, 1800, 0.2);
    line.path.extend([(600, 0, 144), (1200, 0, 288)]);
    let page = Page {
        fps: 30.0,
        size: (1280, 720),
        lines: vec![line],
    };
    let spots = spots(&page, &wanted, false);
    for (t, y) in [(10.0, 0.21), (30.0, 0.41), (50.0, 0.61)] {
        for other in [0.21, 0.41, 0.61] {
            assert_eq!(covers(&spots, t, 0.3, other), other == y, "{t} {other}");
        }
    }
}

#[test]
fn a_cover_does_not_grow_while_the_page_scrolls() {
    let wanted = Wanted::new(&["Maria Santos".into()], []);
    // Three pixels a frame for ten seconds, read again every nine frames as another line.
    let at = |from: usize| {
        let mut line = seen(from, from + 9, 0.9);
        line.path = (from..from + 9).map(|f| (f, 0, -3 * f as i32)).collect();
        line
    };
    let page = Page {
        fps: 30.0,
        size: (1920, 1080),
        lines: (0..300).step_by(9).map(at).collect(),
    };
    let spots = spots(&page, &wanted, false);
    for frame in 20..290 {
        let (t, y) = (frame as f64 / 30.0, 0.91 - 3.0 * frame as f32 / 1080.0);
        assert!(covers(&spots, t, 0.3, y), "{frame}");
        assert!(
            !covers(&spots, t, 0.3, y - 0.07) && !covers(&spots, t, 0.3, y + 0.07),
            "{frame}"
        );
    }
}

/// Stripes that no other place of the picture has.
fn letters(at: usize) -> Vec<u8> {
    let mut picture = vec![255; 400 * 300];
    for y in at..at + 12 {
        for x in 40..160 {
            picture[y * 400 + x] = ((x * 7919 + (y - at) * 104_729) % 251) as u8;
        }
    }
    picture
}

#[test]
fn text_of_the_next_page_is_not_covered_while_the_last_one_stands() {
    let words = |y: f32| {
        let place = Rect {
            x: 0.1,
            y: y / 300.0,
            w: 0.3,
            h: 0.04,
        };
        vec![vec![("Maria".to_owned(), place)]]
    };
    let (old, new) = (letters(20), letters(250));
    let mut starts = Vec::new();
    for (moved, waited) in [
        // Read at 0. Nothing moved up to 149, and 150 is another page.
        (vec![(0, old.clone()), (149, old), (150, new.clone())], true),
        // It came at some time while hardly anything moved, and was there before the page did.
        (
            vec![(0, vec![255; 400 * 300]), (149, new.clone()), (150, new)],
            true,
        ),
    ] {
        let (mut there, mut ended) = (Vec::new(), Vec::new());
        let size = (400, 300);
        look(
            words(250.0),
            200,
            (&moved, waited),
            size,
            &mut there,
            &mut ended,
        );
        starts.push(there[0].path[0].0);
    }
    assert_eq!(starts, [150, 1]);
}

#[test]
fn what_cannot_be_followed_is_covered_around_its_last_place() {
    let wanted = Wanted::new(&["Maria Santos".into()], []);
    // A zoom took it along, and nobody read it again.
    let mut line = seen(0, 33, 0.5);
    line.lost = Some(30);
    let page = Page {
        fps: 30.0,
        size: (1280, 720),
        lines: vec![line],
    };
    let spots = spots(&page, &wanted, false);
    assert!(!covers(&spots, 0.9, 0.3, 0.45));
    assert!(covers(&spots, 1.05, 0.3, 0.485) && covers(&spots, 1.1, 0.3, 0.45));
    assert!(!covers(&spots, 1.5, 0.3, 0.45));
}

#[test]
fn between_two_frames_that_were_read_the_whole_way_is_covered() {
    let wanted = Wanted::new(&["Maria Santos".into()], []);
    let mut line = seen(0, 60, 0.5);
    line.path.push((30, 0, -144));
    let page = Page {
        fps: 30.0,
        size: (1280, 720),
        lines: vec![line],
    };
    let half = |between| covers(&spots(&page, &wanted, between), 0.99, 0.3, 0.41);
    assert!(half(true) && !half(false));
}

/// The same letters as [`letters`], `right` pixels further right, in a picture of 1000 x 300.
fn slid(right: usize) -> Vec<u8> {
    let mut picture = vec![255; 1000 * 300];
    for y in 0..12 {
        for x in (0..120).filter(|x| right + x < 1000) {
            picture[(200 + y) * 1000 + right + x] = ((x * 7919 + y * 104_729) % 251) as u8;
        }
    }
    picture
}

#[test]
fn a_message_that_slides_in_from_the_side_is_covered_on_its_way() {
    // Nobody read it before it stood still.
    let moved: Vec<(usize, Vec<u8>)> = [1000, 930, 850, 760, 700]
        .iter()
        .enumerate()
        .map(|(i, x)| (i * 2, slid(*x)))
        .collect();
    let place = Rect {
        x: 0.7,
        y: 200.0 / 300.0,
        w: 0.12,
        h: 0.04,
    };
    let (mut there, mut ended) = (Vec::new(), Vec::new());
    let words = vec![vec![("Maria".to_owned(), place)]];
    let size = (1000, 300);
    look(words, 20, (&moved, false), size, &mut there, &mut ended);
    let wanted = Wanted::new(&["Maria".into()], []);
    let page = Page {
        fps: 30.0,
        size,
        lines: there,
    };
    let spots = spots(&page, &wanted, false);
    for (frame, x) in [(2, 0.935), (4, 0.9), (4, 0.94), (6, 0.8), (6, 0.85)] {
        assert!(
            covers(&spots, (frame as f64 + 0.5) / 30.0, x, 0.68),
            "{frame} {x}"
        );
    }
}

#[test]
fn what_goes_under_a_bar_leaves_no_large_cover() {
    // Three lines scroll up by 20 pixels a frame, and the top one goes under a bar of 60.
    let size = (400, 300);
    let page = |by: usize| {
        let mut picture = vec![255u8; 400 * 300];
        for (line, top) in [80, 140, 200, 260].iter().enumerate() {
            for y in 0..12 {
                for x in 40..160 {
                    let at = (top + y - by) * 400 + x;
                    picture[at] = ((x * 7919 + y * 104_729 + line * 31) % 251) as u8;
                }
            }
        }
        picture[..60 * 400].fill(200);
        picture
    };
    let line = |y: f32| Seen {
        to: 9,
        words: vec![(
            "Maria".into(),
            Rect {
                x: 0.1,
                y: y / 300.0,
                w: 0.3,
                h: 0.04,
            },
        )],
        path: vec![(0, 0, 0)],
        lost: None,
        under: false,
    };
    let mut there: Vec<Seen> = [80.0, 140.0, 200.0, 260.0].map(line).into();
    for at in 1..4 {
        let frames = (page(at * 20 - 20), page(at * 20));
        follow(&mut there, at, (&frames.0, &frames.1), size);
    }
    let top = there.iter().find(|seen| seen.words[0].1.y < 0.3).unwrap();
    assert!(top.under && top.lost.is_none());
    assert_eq!(top.path.last(), Some(&(3, 0, -60)));
    // Nobody reads it there, so it is over.
    let moved = vec![(2, page(40)), (3, page(60))];
    let (mut there, mut ended) = (there, Vec::new());
    look(vec![], 9, (&moved, false), size, &mut there, &mut ended);
    assert!(there.len() == 3 && ended.len() == 1);
}

#[test]
fn it_says_in_how_many_places_a_name_is_at_once() {
    let wanted = Wanted::new(&["Maria Santos".into()], []);
    // Two at once, one of them read twice, and a third one later.
    let page = Page {
        fps: 30.0,
        size: (1280, 720),
        lines: vec![
            seen(0, 60, 0.2),
            seen(10, 60, 0.5),
            seen(12, 60, 0.501),
            seen(80, 90, 0.8),
        ],
    };
    assert_eq!(at_once(&page, &wanted), 2);
    assert_eq!(
        at_once(&page, &Wanted::new(&["Syra Velasco".into()], [])),
        0
    );
}
