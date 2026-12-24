//! Editing by the words: what a person reads, searches, cuts and groups in the Captions tab.

use super::*;
use crate::captions;
use crate::graphics::Graphics;
use crate::project::{Caption, CaptionMode, Item, ItemBody, TrackKind, Word};

#[test]
fn words_and_pauses_are_cut_by_hand_as_the_actions_cut_them() {
    let desk = desk();
    let scene = desk.scene(0.0, &[]);
    measure(&scene, &Stop::default()).unwrap();
    let said = spoken(&scene).unwrap();
    let words = said.words();
    assert_eq!(words.len(), desk.words().words.len());
    assert!(words.windows(2).all(|w| w[0].start <= w[1].start));

    // The marks between the words are the pauses the button takes out, all of them.
    let all = cut(&desk.p, said.pauses.clone()).unwrap();
    assert_eq!(all.tracks, desk.run("cut_pauses").project.tracks);
    // One of them alone takes only its own time.
    let (from, to) = said.pauses[0];
    let one = cut(&desk.p, vec![(from, to)]).unwrap();
    assert!((desk.p.duration() - one.duration() - (to - from)).abs() < 0.05);

    // A few words go with the quiet around them, as a phrase does.
    let phrase: Vec<&str> = words[3..6].iter().map(|w| w.text.as_str()).collect();
    let phrase = phrase.join(" ");
    let by_hand = cut(&desk.p, vec![said.stretch(&(3..6))]).unwrap();
    let by_name = desk.run(&format!("cut_phrase phrase={phrase}")).project;
    assert_eq!(by_hand.tracks, by_name.tracks);
    let everything = said.stretch(&(0..words.len()));
    assert!(cut(&desk.p, vec![everything]).is_err());
    assert!(cut(&desk.p, Vec::new()).unwrap_err().is::<NothingToDo>());
}

#[test]
fn a_search_finds_words_while_they_are_typed() {
    let desk = desk();
    let said = spoken(&desk.scene(0.0, &[])).unwrap();
    let words = said.words();
    let text = |i: usize| {
        let letters = words[i].text.chars().filter(|c| c.is_alphanumeric());
        letters.collect::<String>().to_lowercase()
    };
    // The longest word, half typed after the one before it.
    let long = (1..words.len()).max_by_key(|&i| text(i).len()).unwrap();
    let typed = format!("{} {}", text(long - 1), &text(long)[..4]);
    let (found, near) = said.search(&typed);
    assert!(
        !near && found.contains(&(long - 1..long + 1)),
        "{typed}: {found:?}"
    );
    // A slip of the finger still finds it, and nonsense does not.
    let slip = format!("{}q", text(long));
    let (found, near) = said.search(&slip);
    let same = |range: &std::ops::Range<usize>| range.clone().any(|i| text(i) == text(long));
    assert!(near && found.len() == 1 && same(&found[0]), "{slip}");
    assert!(said.search("xylophone quartz").0.is_empty());
    assert!(said.search("  ").0.is_empty());
}

#[test]
fn a_look_can_be_chosen_for_captions_without_a_video() {
    let desk = desk();
    let looks = caption_looks();
    // The one a first cut has comes first, so that there is a way back to it.
    let first = &looks[0];
    assert_eq!(first.0, "White and yellow");
    let mut fresh = Project::new("t", VideoKind::default(), Canvas::vertical());
    crate::style::Style::default().apply_to(&mut fresh);
    let position = first.1.position;
    fresh.captions.position = position;
    assert_eq!(fresh.captions, first.1);
    // Only a voice so far: the captions are there and nothing is on the main track.
    let mut p = desk.p.clone();
    p.main_mut().items.clear();
    let shown = |p: &Project| -> Vec<String> {
        let words = captions::current(p)
            .iter()
            .flat_map(|page| match &page.body {
                ItemBody::Caption(page) => page.words.iter().map(|w| w.text.clone()),
                _ => unreachable!(),
            });
        words.collect()
    };
    for (name, look) in &looks {
        let styled = restyle_captions(&p, look).unwrap();
        assert_eq!(styled.captions.mode, look.mode, "{name}");
        assert_eq!(shown(&styled), shown(&p), "{name}");
        p = styled;
    }
    // With a video, by its name and by its look are the same.
    let by_name = desk.run("caption_style style=karaoke").project;
    let karaoke = &looks.iter().find(|look| look.0 == "Karaoke").unwrap().1;
    assert_eq!(restyle_captions(&desk.p, karaoke).unwrap(), by_name);

    // Fewer words a page take effect at once, and hidden captions show again.
    let mut few = desk.p.clone();
    few.captions.max_words = 1;
    few.captions.mode = CaptionMode::Off;
    let single = regroup_captions(&few).unwrap();
    assert_ne!(single.captions.mode, CaptionMode::Off);
    let pages = captions::current(&single).len();
    assert!(pages > captions::current(&desk.p).len());
    assert_eq!(shown(&single), shown(&desk.p));
}

/// Several looks are larger than the first, and a close-up leaves less room.
#[test]
fn a_look_chosen_after_a_punch_in_stays_off_the_face() {
    let mut desk = desk();
    let clip = desk.p.main_mut().items[0].clip_mut().unwrap();
    clip.zooms.push(crate::project::Zoom {
        at: 0.0,
        duration: 10.0,
        scale: 1.25,
        focus: None,
        ease: 0.0,
    });
    let mut graphics = Graphics::new();
    for (name, look) in caption_looks() {
        let styled = restyle_captions(&desk.p, &look).unwrap();
        for page in graphics.caption_placements(&styled) {
            for face in crate::graphics::faces_between(&styled, page.start, page.end) {
                let (top, bottom) = (page.bounds.y, page.bounds.y + page.bounds.h);
                assert!(
                    bottom <= face.y + 0.02 || top >= face.y + face.h - 0.02,
                    "{name}: {top} to {bottom} on a face from {} to {}",
                    face.y,
                    face.y + face.h
                );
            }
        }
    }
}

/// The owner wants no box behind captions, and nobody reads white letters on a white sky.
#[test]
fn no_look_but_the_subtitle_puts_a_box_behind_the_words() {
    let word = |text: &str, start: f64| Word {
        text: text.into(),
        start,
        end: start + 1.0,
        emphasis: false,
    };
    let page = Caption {
        words: vec![word("no....no", 0.0), word("no....no", 1.0)],
    };
    let mut graphics = Graphics::new();
    for (name, look) in caption_looks() {
        let mut p = Project::new("t", VideoKind::default(), Canvas::vertical());
        p.captions = look;
        let track = p.track_of_kind(TrackKind::Captions).unwrap();
        let page = ItemBody::Caption(page.clone());
        p.tracks[track]
            .items
            .push(Item::new("page", 0.0, 2.0, page));
        // A face, sand and a white sky.
        for gray in [120u8, 170, 255] {
            let mut frame = tiny_skia::Pixmap::new(540, 960).unwrap();
            frame.fill(tiny_skia::Color::from_rgba8(gray, gray, gray, 255));
            graphics.draw(&p, 1.5, &mut frame.as_mut());
            // What is nearly black is a box, an outline or dark letters; a shadow is lighter.
            let dark = |at: usize| f32::from(frame.pixels()[at].red()) < f32::from(gray) * 0.4;
            let on: Vec<usize> = (0..540 * 960).filter(|at| dark(*at)).collect();
            if on.is_empty() {
                continue;
            }
            let columns = on.iter().map(|at| at % 540);
            let (left, right) = (columns.clone().min().unwrap(), columns.max().unwrap());
            // Just under its upper edge a box is whole, and over the dots there is nothing.
            let row = (on[0] / 540 + 6) * 540;
            let filled = (row + left..=row + right).filter(|at| dark(*at)).count();
            let whole = filled as f32 / (right - left + 1) as f32 > 0.9;
            assert_eq!(whole, name == "Subtitle", "{name} on {gray}: {filled}");
        }
    }
}
