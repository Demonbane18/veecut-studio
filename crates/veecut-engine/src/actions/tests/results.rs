//! What each action leaves on the timeline.

use super::*;
use crate::graphics::{self, Graphics};
use crate::project::{CaptionMode, Item, ItemBody, Rect, TextPreset, TrackKind, Zoom};
use crate::recipes::{self, EditRequest};
use crate::transcript::TranscriptWord;

fn plain(word: &str) -> String {
    word.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Every caption word with its timeline start.
fn shown(p: &Project) -> Vec<(String, f64)> {
    let mut words: Vec<(String, f64)> = crate::captions::current(p)
        .iter()
        .filter_map(|item| match &item.body {
            ItemBody::Caption(page) => Some(
                page.words
                    .iter()
                    .map(|w| (w.text.clone(), item.start + w.start))
                    .collect::<Vec<_>>(),
            ),
            _ => None,
        })
        .flatten()
        .collect();
    words.sort_by(|a, b| a.1.total_cmp(&b.1));
    words
}

fn text(p: &Project) -> String {
    let words: Vec<String> = shown(p).iter().map(|w| plain(&w.0)).collect();
    words.join(" ")
}

/// What the main track plays at `t`: the asset and its second.
fn source(p: &Project, t: f64) -> Option<(String, f64)> {
    let (_, item) = p.main_at(t)?;
    let clip = item.clip()?;
    Some((
        clip.asset.clone(),
        clip.src_in + (t - item.start) * clip.speed,
    ))
}

/// Every caption word is on screen when the recording says it.
pub(super) fn on_the_words(desk: &Desk, p: &Project) {
    let heard = desk.words();
    let shown = shown(p);
    assert!(!shown.is_empty());
    for (word, at) in shown {
        let (_, from) =
            source(p, at + 0.02).unwrap_or_else(|| panic!("{word} at {at} plays nothing"));
        let near = heard
            .words
            .iter()
            .any(|w| plain(&w.text) == plain(&word) && (w.start - from).abs() < 0.15);
        assert!(
            near,
            "{word} shows at {at:.2}, where {from:.2} of the recording plays"
        );
    }
}

/// The words the main track still plays whole, in order.
fn spoken(desk: &Desk, p: &Project) -> String {
    let heard = desk.words();
    let mut words = Vec::new();
    for item in &p.main().items {
        let clip = item.clip().unwrap();
        let (a, b) = (clip.src_in, clip.src_out(item.duration));
        let inside = heard.words.iter().filter(|w| {
            let middle = (w.start + w.end) / 2.0;
            (a..b).contains(&middle)
        });
        words.extend(inside.map(|w| plain(&w.text)));
    }
    words.join(" ")
}

pub(super) fn texts(p: &Project, preset: TextPreset) -> Vec<&Item> {
    p.tracks
        .iter()
        .flat_map(|t| &t.items)
        .filter(|item| matches!(&item.body, ItemBody::Text(t) if t.preset == preset))
        .collect()
}

fn overlap(a: Rect, b: Rect) -> f32 {
    let w = (a.x + a.w).min(b.x + b.w) - a.x.max(b.x);
    let h = (a.y + a.h).min(b.y + b.h) - a.y.max(b.y);
    w.max(0.0) * h.max(0.0)
}

/// Nothing `item` shows lies on the speaker's face.
pub(super) fn off_the_face(p: &Project, item: &Item) {
    let size = (p.canvas.width, p.canvas.height);
    let place = match &item.body {
        ItemBody::Clip(clip) => clip.frame.expect("a frame"),
        _ => Graphics::new().text_box(&p.canvas, item, size).unwrap(),
    };
    let faces = graphics::faces_between(p, item.start, item.end());
    assert!(!faces.is_empty(), "no face known at {}", item.start);
    for face in faces {
        assert!(overlap(place, face) < 1e-4, "{place:?} covers {face:?}");
    }
    assert!(
        place.x >= 0.0
            && place.y >= 0.0
            && place.x + place.w <= 1.001
            && place.y + place.h <= 1.001,
        "{place:?} leaves the picture"
    );
}

#[test]
fn cutting_pauses_keeps_every_word_and_says_what_it_saves() {
    let desk = desk();
    let scene = desk.scene(0.0, &[]);
    measure(&scene, &Stop::default()).unwrap();
    let offered = suggest(&scene, 20)
        .into_iter()
        .find(|s| s.action == "cut_pauses")
        .unwrap();
    let before = spoken(&desk, &desk.p);
    let done = desk.run("cut_pauses");
    assert_eq!(offered.text, done.title);
    let saved = length(&desk.p) - length(&done.project);
    assert!(saved > 4.0, "{saved}");
    assert_eq!(offered.detail, format!("saves {}", seconds(saved)));
    assert_eq!(spoken(&desk, &done.project), before);
    assert_eq!(text(&done.project), text(&desk.p));
    on_the_words(&desk, &done.project);
    // Nothing is left to cut, and that changes nothing.
    let mut again = desk;
    again.p = done.project;
    let error = again.try_at(0.0, "cut_pauses pace=natural").unwrap_err();
    assert!(error.is::<NothingToDo>(), "{error:#}");
}

#[test]
fn long_pauses_only_leaves_short_pauses_even_on_a_second_pass() {
    let mut desk = desk();
    let before = text(&desk.p);
    let natural = desk.run("cut_pauses");
    let scene = desk.scene(0.0, &[]);
    let steps = understand("long pauses lang ang tanggalin", &scene);
    let done = run_all(&steps, &scene, &mut |_| {}, &Stop::default()).unwrap();
    let saved = length(&desk.p) - length(&done.project);
    assert!(saved > 2.5 && length(&done.project) > length(&natural.project));
    assert_eq!(done.project.main().items.len(), 2);
    assert_eq!(source(&done.project, 0.0), source(&desk.p, 0.0));
    assert_eq!(text(&done.project), before);
    on_the_words(&desk, &done.project);
    desk.p = done.project;
    let error = desk.try_at(0.0, "cut_pauses pace=calm").unwrap_err();
    assert!(error.is::<NothingToDo>());
    assert!(length(&desk.run("cut_pauses pace=tight").project) < length(&desk.p));
}

#[test]
fn cutting_less_after_a_first_cut_keeps_the_words_and_the_long_cut() {
    let mut desk = desk();
    desk.keep("cut_retakes");
    desk.keep("cut_pauses pace=tight");
    let kept = spoken(&desk, &desk.p);
    let done = desk.run("bring_back_pauses");
    assert!(done.project.main().items.len() < desk.p.main().items.len());
    assert!(length(&done.project) > length(&desk.p));
    assert_eq!(spoken(&desk, &done.project), kept);
    assert_eq!(text(&done.project), text(&desk.p));
    on_the_words(&desk, &done.project);
    let long = done.project.main().items.windows(2).any(|pair| {
        let end = pair[0].clip().unwrap().src_out(pair[0].duration);
        end < 4.0 && pair[1].clip().unwrap().src_in - end > 2.5
    });
    assert!(long);
}

#[test]
fn pauses_go_after_changes_by_hand() {
    let mut desk = desk();
    // The second sentence first, the rest of the recording in between, and a title over a pause.
    for op in [
        json!({ "op": "split", "at": 6.9 }),
        json!({ "op": "split", "at": 11.0 }),
    ] {
        apply(&mut desk.p, op);
    }
    let second = desk.p.main().items[1].id.clone();
    apply(
        &mut desk.p,
        json!({ "op": "move", "item": second, "index": 0 }),
    );
    let words = desk.words();
    crate::captions::apply(&mut desk.p, std::slice::from_ref(&words)).unwrap();
    desk.keep("add_title text=Day one at=7 seconds=3");
    let (before, order) = (length(&desk.p), spoken(&desk, &desk.p));
    let done = desk.keep("cut_pauses");
    assert!(length(&done.project) < before - 3.0);
    assert_eq!(spoken(&desk, &desk.p), order);
    assert!(order.starts_with("when you record yourself"), "{order}");
    on_the_words(&desk, &desk.p);
    let title = texts(&desk.p, TextPreset::Title);
    assert_eq!(title.len(), 1, "a cut under it splits the title");
    assert!(title[0].duration >= 2.0, "{}", title[0].duration);
}

#[test]
fn text_survives_what_is_cut_under_it() {
    let mut desk = desk();
    desk.keep("add_title text=Welcome at=0 seconds=3");
    desk.keep("name_tag name=Ana Reyes at=7.5");
    desk.keep("add_title text=Step one at=15");
    desk.keep("cut_phrase phrase=when you record yourself you leave long pauses like that one");
    desk.keep("cut_phrase phrase=hi this is the sample recording for");
    let tag = texts(&desk.p, TextPreset::LowerThird);
    assert_eq!(tag.len(), 1, "the name went with the line");
    assert!(tag[0].duration >= 2.0);
    let mut items: Vec<&Item> = desk
        .p
        .tracks
        .iter()
        .filter(|t| t.kind == TrackKind::Text)
        .flat_map(|t| &t.items)
        .collect();
    items.sort_by(|a, b| a.start.total_cmp(&b.start));
    assert_eq!(items.len(), 3);
    for pair in items.windows(2) {
        assert!(pair[0].end() <= pair[1].start + 0.01, "{pair:?}");
    }
}

#[test]
fn a_name_tag_waits_until_the_person_is_seen() {
    let mut desk = desk();
    for (start, duration) in [(0.0, 3.0), (3.5, 2.0), (8.0, 4.0)] {
        apply(
            &mut desk.p,
            json!({ "op": "add_clip", "asset": "asset-2", "track": "broll",
                "start": start, "duration": duration }),
        );
    }
    let tag = |ask: &str| {
        let done = desk.run(ask);
        let tag = texts(&done.project, TextPreset::LowerThird)[0];
        (tag.start, tag.duration)
    };
    // Half a second between two pictures is too short to read a name.
    assert_eq!(tag("name_tag name=Ana Cruz"), (5.5, 2.5));
    assert_eq!(tag("name_tag name=Ana Cruz at=1"), (1.0, 4.0));
}

#[test]
fn a_voice_with_captions_and_no_picture_can_be_edited() {
    let mut desk = desk();
    // As a script leaves it: the voice on a sound track and nothing on the main one.
    let clip = desk.p.main_mut().items.remove(0);
    let voice = desk.p.track_of_kind(TrackKind::Audio).unwrap();
    desk.p.tracks[voice].items.push(clip);
    let long = length(&desk.p);
    assert!(long > 20.0);
    let ids: Vec<_> = suggest(&desk.scene(0.0, &[]), 9);
    assert!(!ids.is_empty());
    let titled = desk.run("add_title text=Hello");
    assert!(texts(&titled.project, TextPreset::Title)[0].duration > 2.0);
    let ended = desk.run("end_card");
    let card = texts(&ended.project, TextPreset::Cta)[0].end();
    assert!((card - long).abs() < 0.05, "{card} in {long}");
    let shorter = desk.run("cut_pauses").project;
    assert!(length(&shorter) < long - 1.0);
    assert_eq!(text(&shorter), text(&desk.p), "no word is lost");
    desk.keep("cinematic");
}

#[test]
fn a_line_said_twice_is_heard_once() {
    let desk = desk();
    let line = "and sometimes you say a line twice";
    assert_eq!(spoken(&desk, &desk.p).matches(line).count(), 2);
    let done = desk.run("cut_retakes");
    assert_eq!(done.title, "Cut 1 retake");
    assert_eq!(spoken(&desk, &done.project).matches(line).count(), 1);
    assert_eq!(text(&done.project).matches(line).count(), 1);
    on_the_words(&desk, &done.project);
}

#[test]
fn a_phrase_goes_where_it_was_meant() {
    let desk = desk();
    let line = "phrase=and sometimes you say a line twice";
    let which = desk.refuses(&format!("cut_phrase {line}"));
    assert!(
        which.contains("2 times") && which.contains("0:11"),
        "{which}"
    );
    // The playhead on one of them is an answer too.
    let there = desk.try_at(15.0, &format!("cut_phrase {line}")).unwrap();
    let last = desk.run(&format!("cut_phrase {line} which=last"));
    assert_eq!(there.project, last.project);
    assert!((source(&last.project, 11.6).unwrap().1 - 11.6).abs() < 0.5);
    let all = desk.run(&format!("cut_phrase {line} which=all"));
    assert!(!text(&all.project).contains("twice"));
    on_the_words(&desk, &all.project);
    let missing = desk.refuses("cut_phrase phrase=buy my course");
    assert!(missing.contains("buy my course"), "{missing}");
}

#[test]
fn a_shorter_edit_is_whole_sentences_in_order() {
    let desk = desk();
    for target in [20.0, 15.0, 10.0] {
        let done = desk.run(&format!("make_shorter length={target}"));
        let after = length(&done.project);
        // An app that takes 15 seconds takes no more.
        assert!(
            (target * 0.9..=target).contains(&after),
            "{target}: {after}"
        );
        on_the_words(&desk, &done.project);
        let (whole, kept) = (spoken(&desk, &desk.p), spoken(&desk, &done.project));
        // In order: each kept word is found after the one before it.
        let mut rest = whole.split(' ');
        assert!(kept.split(' ').all(|w| rest.any(|r| r == w)), "{kept}");
        let heard = desk.words();
        for sentence in heard.sentences() {
            let words: Vec<String> = heard.words[sentence.first..sentence.end_word]
                .iter()
                .map(|w| plain(&w.text))
                .collect();
            let first = format!("{} {}", words[0], words[1]);
            let line = words.join(" ");
            assert!(
                !kept.contains(&line[..line.len() / 2])
                    || kept.contains(&line)
                    || !kept.contains(&first),
                "{target}: “{line}” was cut short in “{kept}”"
            );
        }
    }
    let long = desk.try_at(0.0, "make_shorter length=60").unwrap_err();
    assert!(long.is::<NothingToDo>());
}

#[test]
fn a_new_speed_keeps_captions_on_the_words() {
    let desk = desk();
    let slow = desk.run("slow_motion phrase=you leave long pauses");
    assert!((length(&slow.project) - length(&desk.p) - 1.16).abs() < 0.1);
    assert_eq!(
        slow.project.main_at(9.0).unwrap().1.clip().unwrap().speed,
        0.5
    );
    on_the_words(&desk, &slow.project);
    let fast = desk.run("speed_up from=11 to=14 speed=3");
    assert!((length(&desk.p) - length(&fast.project) - 2.0).abs() < 0.05);
    on_the_words(&desk, &fast.project);
    assert_eq!(text(&fast.project), text(&desk.p));
    // Fast-forwarded silence keeps the words at their own speed, unlike a cut.
    let silence = desk.run("speed_silence");
    assert!(length(&silence.project) < length(&desk.p) - 1.0);
    on_the_words(&desk, &silence.project);
    for (word, at) in shown(&silence.project) {
        let speed = silence.project.main_at(at).unwrap().1.clip().unwrap().speed;
        assert!(speed == 1.0 || at < 1.0, "{word} plays at {speed}×");
    }
}

#[test]
fn a_speed_change_leaves_the_music_alone() {
    let mut desk = desk();
    desk.keep("add_music file=sunday-drive.mp3");
    desk.keep("slow_motion from=5 to=7");
    let main = length(&desk.p);
    let mut at = 0.0;
    for bed in sound::beds(&desk.p) {
        assert!((bed.start - at).abs() < 0.05, "the music stops at {at}");
        assert_eq!(bed.clip().unwrap().speed, 1.0);
        at = bed.end();
    }
    assert!((at - main).abs() < 0.05, "music to {at}, picture to {main}");
}

#[test]
fn captions_come_go_and_change_their_look() {
    let mut desk = desk();
    let words = text(&desk.p);
    assert!(
        desk.try_at(0.0, "add_captions")
            .unwrap_err()
            .is::<NothingToDo>()
    );
    let look = desk.p.captions.clone();
    desk.keep("remove_captions");
    assert!(shown(&desk.p).is_empty());
    desk.keep("add_captions");
    assert_eq!(text(&desk.p), words);
    assert_eq!(desk.p.captions, look);
    for style in [
        "big_yellow",
        "clean",
        "karaoke",
        "bold_pop",
        "subtitle",
        "minimal",
        "hype",
        "candy",
        "handwritten",
        "elegant",
        "storytime",
        "arcade",
        "white_yellow",
    ] {
        let before = desk.p.captions.clone();
        desk.keep(&format!("caption_style style={style}"));
        assert_ne!(desk.p.captions, before, "{style}");
        assert_eq!(text(&desk.p), words, "{style}");
        on_the_words(&desk, &desk.p);
        for item in crate::captions::current(&desk.p) {
            if let ItemBody::Caption(page) = &item.body {
                let (n, most) = (page.words.len(), desk.p.captions.max_words);
                // One more than asked keeps a last word from standing alone, and words said in a
                // rush stay together: on two pages neither could be read.
                let fits = n <= usize::from(most) + 1 || item.duration < 1.5;
                assert!(fits, "{style}: {n} words of {most}");
            }
        }
        assert!(
            desk.try_at(0.0, &format!("caption_style style={style}"))
                .is_err()
        );
    }
    // A colour alone keeps the look.
    desk.keep("caption_style style=karaoke");
    let font = desk.p.captions.font.clone();
    desk.keep("caption_style color=#FF6FB5");
    assert_eq!(desk.p.captions.font, font);
    assert_eq!(desk.p.captions.mode, CaptionMode::Highlight);
    assert_eq!(desk.p.captions.color.to_string(), "#FF6FB5");
    // The size people see, not only the number.
    let mut graphics = Graphics::new();
    let drawn = |p: &Project, g: &mut Graphics| captions::drawn(g, p);
    let small = drawn(&desk.p, &mut graphics);
    desk.keep("caption_size size=bigger");
    let big = drawn(&desk.p, &mut graphics);
    assert!(big > small * 1.08, "{small} → {big}");
    desk.keep("caption_size size=smaller");
    assert!(drawn(&desk.p, &mut graphics) < big * 0.95);
}

#[test]
fn bigger_captions_are_bigger_on_every_page() {
    let mut desk = desk();
    // Words that have hardly room as they are.
    desk.keep("fix_word wrong=recording right=misunderstanding");
    desk.keep("fix_word wrong=sample right=uncomfortably");
    let mut graphics = Graphics::new();
    let mut sizes = |p: &Project| -> Vec<f32> {
        let pages = graphics.caption_placements(p);
        let at = |t: f64| {
            pages
                .iter()
                .find(|page| page.start <= t + 0.01 && t < page.end)
        };
        shown(p)
            .iter()
            .map(|word| at(word.1).map_or(0.0, |page| page.size))
            .collect()
    };
    let small = sizes(&desk.p);
    desk.keep("caption_size size=bigger");
    let big = sizes(&desk.p);
    assert_eq!(small.len(), big.len());
    for (word, (small, big)) in shown(&desk.p).iter().zip(small.iter().zip(&big)) {
        assert!(*big > 1.08 * small, "{}: {small} → {big}", word.0);
    }
}

#[test]
fn the_last_caption_ends_with_the_picture() {
    let mut desk = desk();
    // The talk ends in the middle of its last word.
    let words = desk.words();
    let last = &words.words[words.words.len() - 1];
    let clip = desk.p.main().items[0].id.clone();
    let to = last.start + 0.6 * (last.end - last.start);
    apply(
        &mut desk.p,
        json!({ "op": "trim", "item": clip, "end": to }),
    );
    crate::captions::apply(&mut desk.p, std::slice::from_ref(&words)).unwrap();
    for ask in [
        "caption_size size=bigger",
        "caption_size size=smaller",
        "caption_style style=hype",
        "caption_style style=clean",
        "change_shape shape=16:9",
        "add_music",
        "end_card",
        "add_sounds",
    ] {
        desk.keep(ask);
    }
    // An edit from before that has a page running on is as long as its picture, too.
    let picture = length(&desk.p);
    let track = desk.p.track_of_kind(TrackKind::Captions).unwrap();
    desk.p.tracks[track].items.last_mut().unwrap().duration += 0.4;
    assert_eq!(desk.p.duration(), picture);
}

#[test]
fn a_new_size_keeps_every_word_of_a_long_talk() {
    let mut desk = desk();
    let words = desk.words();
    for _ in 0..11 {
        apply(&mut desk.p, json!({ "op": "add_clip", "asset": "asset-1" }));
    }
    crate::captions::apply(&mut desk.p, std::slice::from_ref(&words)).unwrap();
    let before = text(&desk.p);
    assert!(crate::captions::current(&desk.p).len() > 200);
    for ask in ["caption_size size=bigger", "caption_style style=hype"] {
        desk.keep(ask);
        assert_eq!(text(&desk.p), before, "{ask}");
    }
}

#[test]
fn a_sung_line_never_runs_into_the_next() {
    let mut desk = desk();
    desk.p.kind = VideoKind::MusicVideo;
    let track = desk.p.track_of_kind(TrackKind::Captions).unwrap();
    let song = [
        "Come on and hear, come on and hear",
        "Alexander's Ragtime Band",
        "therefore it is the best band what am",
    ];
    let lines: Vec<crate::captions::Line> = (0..)
        .zip(song)
        .map(|(i, line)| {
            let word = |(k, text): (usize, &str)| crate::project::Word {
                text: text.into(),
                start: f64::from(i) * 4.0 + k as f64 * 0.4,
                end: f64::from(i) * 4.0 + k as f64 * 0.4 + 0.3,
                emphasis: false,
            };
            let words = line.split(' ').enumerate().map(word).collect();
            let to = f64::from(i + 1) * 4.0;
            crate::captions::Line { to, words }
        })
        .collect();
    desk.p.tracks[track].items = crate::captions::lyrics(&desk.p, &lines, crate::captions::ROWS);
    for ask in [
        "caption_size size=bigger",
        "caption_style style=hype",
        "change_shape shape=16:9",
        "caption_style style=big_yellow",
        "change_shape shape=9:16",
    ] {
        desk.keep(ask);
        let pages = crate::captions::current(&desk.p);
        let mut all = String::new();
        for page in pages {
            let ItemBody::Caption(caption) = &page.body else {
                continue;
            };
            let words: Vec<&str> = caption.words.iter().map(|w| w.text.as_str()).collect();
            let words = words.join(" ");
            assert!(
                song.iter().any(|line| line.contains(&words)),
                "{ask}: {words}"
            );
            all = format!("{all} {words}");
        }
        assert_eq!(all.trim(), song.join(" "), "{ask}");
    }
}

#[test]
fn captions_leave_a_face_nobody_had_looked_for() {
    let mut desk = desk();
    let face = desk.p.faces["asset-1"][4];
    desk.p.faces.clear();
    desk.p.captions.position = face.y + face.h / 2.0;
    let done = desk.keep("move what=captions to=clear");
    assert_eq!(done.title, "Moved the captions off the face");
    assert!(!desk.p.faces.is_empty());
    assert!(
        desk.refuses("move what=captions to=clear")
            .contains("already")
    );
}

#[test]
fn a_title_is_larger_than_the_captions_and_apart_from_them() {
    let mut desk = desk();
    desk.keep("caption_size size=bigger");
    let from = crate::captions::current(&desk.p)[3].start;
    let ask = format!("add_title text=The floor started to shake at={from:.2} seconds=5");
    let done = desk.keep(&ask);
    let mut graphics = Graphics::new();
    let title = desk.p.item(&done.changed[0]).unwrap().clone();
    let ItemBody::Text(text) = &title.body else {
        unreachable!()
    };
    let (letters, captions) = (
        Graphics::text_size(text, &desk.p.canvas),
        crate::graphics::asked_size(&desk.p.captions),
    );
    // Narrow letters have taller capitals: 0.86 of their size, the others 0.70.
    let taller = match text.style.font.as_deref() {
        Some("Anton") => 0.86 / 0.70,
        _ => 1.0,
    };
    assert!(
        letters * taller > 1.1 * captions,
        "{letters} beside {captions}"
    );
    let size = (desk.p.canvas.width, desk.p.canvas.height);
    let place = graphics.text_box(&desk.p.canvas, &title, size).unwrap();
    let pages = graphics.caption_placements(&desk.p);
    let with: Vec<_> = (pages.iter())
        .filter(|page| page.start < title.end() - 0.4 && page.end > title.start + 0.4)
        .collect();
    assert!(with.len() > 1, "{title:?} beside {pages:?}");
    for page in &with {
        let under = page.bounds.y - (place.y + place.h);
        let over = place.y - (page.bounds.y + page.bounds.h);
        assert!(under.max(over) > 0.0, "{page:?} on {place:?}");
        // One place for as long as the title is there.
        let middle = |page: &crate::graphics::CaptionPlacement| page.bounds.y + page.bounds.h / 2.0;
        assert!((middle(page) - middle(with[0])).abs() < 0.03, "{with:?}");
    }
    // Longer words stay about there.
    let before = place.y + place.h / 2.0;
    desk.keep("change_text what=title text=The floor started to shake under all of us");
    let title = desk.p.item(&done.changed[0]).unwrap();
    let place = graphics.text_box(&desk.p.canvas, title, size).unwrap();
    assert!((place.y + place.h / 2.0 - before).abs() < 0.09, "{place:?}");
}

#[test]
fn a_title_at_the_very_end_starts_early_enough_to_be_seen() {
    let desk = desk();
    let end = length(&desk.p);
    for ask in [
        "add_title text=Bye",
        "picture_here file=earth.jpg",
        "add_sticker sticker=apoy",
    ] {
        let done = desk.try_at(end, ask).unwrap();
        let item = done.project.item(&done.changed[0]).unwrap();
        assert!(
            item.duration > 0.9 && item.end() < end + 0.001,
            "{ask}: {item:?}"
        );
    }
    let late = desk.refuses("add_title text=Bye at=99");
    assert!(late.contains("past the end"), "{late}");
}

#[test]
fn an_end_card_does_not_read_as_a_caption() {
    let mut desk = desk();
    let done = desk.keep("end_card text=Follow for more");
    let card = desk.p.item(&done.changed[0]).unwrap().clone();
    let ItemBody::Text(text) = &card.body else {
        unreachable!()
    };
    assert_ne!(
        text.style.font.as_deref(),
        Some(desk.p.captions.font.as_str())
    );
    let mut graphics = Graphics::new();
    let size = (desk.p.canvas.width, desk.p.canvas.height);
    let place = graphics.text_box(&desk.p.canvas, &card, size).unwrap();
    for page in graphics.caption_placements(&desk.p) {
        if page.end > card.start + 0.01 {
            assert_eq!(overlap(page.bounds, place), 0.0, "{page:?} on {place:?}");
        }
    }
}

#[test]
fn a_misheard_word_is_fixed_everywhere_it_shows() {
    let mut desk = desk();
    desk.keep("add_title text=The sample, explained");
    let done = desk.run("fix_word wrong=sample right=demo");
    assert!(!text(&done.project).contains("sample"));
    assert!(text(&done.project).contains("this is the demo recording"));
    let title = texts(&done.project, TextPreset::Title)[0].body.clone();
    assert!(matches!(title, ItemBody::Text(t) if t.text == "The demo, explained"));
    on_time(&desk.p, &done.project);
    // Punctuation and capitals belong to the place, not to the word.
    let done = desk.run("fix_word wrong=twice right=two times");
    assert!(shown(&done.project).iter().any(|(w, _)| w == "times."));
    let error = desk.refuses("fix_word wrong=samples right=demo");
    assert!(error.contains("sample"), "{error}");
}

/// The words before and after a fix show at the same moments.
fn on_time(before: &Project, after: &Project) {
    let starts =
        |p: &Project| -> Vec<i64> { shown(p).iter().map(|w| (w.1 * 1000.0) as i64).collect() };
    assert_eq!(starts(before), starts(after));
}

#[test]
fn text_stays_off_the_face() {
    let mut desk = desk();
    desk.keep("add_hook text=Stop leaving pauses in");
    desk.keep("add_title text=A much longer title about editing at=5 seconds=2");
    desk.keep("name_tag name=Ana Reyes role=Creator");
    desk.keep("end_card text=Follow for part 2");
    let shown: Vec<Item> = [
        TextPreset::Hook,
        TextPreset::Title,
        TextPreset::LowerThird,
        TextPreset::Cta,
    ]
    .into_iter()
    .flat_map(|preset| {
        texts(&desk.p, preset)
            .into_iter()
            .cloned()
            .collect::<Vec<_>>()
    })
    .collect();
    assert_eq!(shown.len(), 4);
    for item in &shown {
        off_the_face(&desk.p, item);
        assert!(item.end() <= length(&desk.p) + 0.01);
    }
    // No two of them share the screen, or they share no place.
    let mut graphics = Graphics::new();
    let size = (desk.p.canvas.width, desk.p.canvas.height);
    for (i, a) in shown.iter().enumerate() {
        for b in &shown[i + 1..] {
            if a.start < b.end() - 0.01 && b.start < a.end() - 0.01 {
                let place =
                    |item, g: &mut Graphics| g.text_box(&desk.p.canvas, item, size).unwrap();
                assert!(overlap(place(a, &mut graphics), place(b, &mut graphics)) < 0.002);
            }
        }
    }
    // A second hook or end card stands in for the first.
    desk.keep("add_hook text=Save hours on every video");
    desk.keep("end_card");
    assert_eq!(texts(&desk.p, TextPreset::Hook).len(), 1);
    assert_eq!(texts(&desk.p, TextPreset::Cta).len(), 1);
    // By itself the hook is something the speaker says.
    let own = desk.run("add_hook");
    let ItemBody::Text(hook) = &texts(&own.project, TextPreset::Hook)[0].body else {
        unreachable!()
    };
    let words = spoken(&desk, &desk.p);
    let hook: Vec<String> = hook.text.split_whitespace().map(plain).collect();
    assert!(words.contains(&hook.join(" ")), "{hook:?}");
}

#[test]
fn music_fits_the_edit_and_gives_way_to_the_voice() {
    let mut desk = desk();
    let main = length(&desk.p);
    for ask in ["add_music", "add_music file=sunday-drive.mp3"] {
        let done = desk.keep(ask);
        let beds: Vec<&Item> = sound::beds(&desk.p).collect();
        let end = beds.iter().map(|bed| bed.end()).fold(0.0, f64::max);
        assert!((end - main).abs() < 0.05, "{ask}: {end} of {main}");
        assert_eq!(length(&done.project), main);
        assert!(desk.p.duration() <= main + 0.01);
        assert!(beds.iter().all(|bed| bed.clip().unwrap().duck));
        // The same file does not pile up in Files.
        assert_eq!(desk.p.assets.len(), 5);
        // What gave way to the song is named.
        assert!(done.title.contains("calm"), "{}", done.title);
        assert_eq!(done.title.contains("sunday drive"), ask != "add_music");
    }
    assert!(sound::beds(&desk.p).all(|bed| bed.clip().unwrap().asset == "asset-4"));
    let same = desk.try_at(0.0, "add_music file=asset-4").unwrap_err();
    assert!(same.is::<NothingToDo>(), "{same}");
    desk.keep("remove_music");
    assert!(sound::beds(&desk.p).next().is_none());
    assert!(
        desk.try_at(0.0, "remove_music")
            .unwrap_err()
            .is::<NothingToDo>()
    );
    let error = desk.refuses("add_music file=earth.jpg");
    assert!(error.contains("sound file"), "{error}");
}

#[test]
fn sounds_land_with_the_text() {
    let mut desk = desk();
    let error = desk.refuses("add_sounds");
    assert!(error.contains("title"), "{error}");
    desk.keep("add_title text=Day one at=5");
    let done = desk.keep("add_sounds");
    let starts: Vec<f64> = done
        .changed
        .iter()
        .map(|id| desk.p.item(id).unwrap().start)
        .collect();
    assert_eq!(starts.len(), 1);
    assert!((starts[0] - 5.0).abs() < 0.2, "{starts:?}");
    assert!(
        desk.try_at(0.0, "add_sounds")
            .unwrap_err()
            .is::<NothingToDo>()
    );
}

#[test]
fn captions_stay_where_they_are_when_something_is_asked_for() {
    let mut desk = desk();
    let mut graphics = Graphics::new();
    let captions = graphics.caption_placements(&desk.p);
    for ask in [
        "add_hook text=Stop leaving pauses in",
        "add_title text=A much longer title about editing at=9 seconds=2",
        "name_tag name=Ana Reyes role=Creator",
        "end_card text=Follow for part 2",
        "add_sticker sticker=apoy at=1 seconds=2",
        "add_sticker sticker=new at=5 seconds=2",
    ] {
        let done = desk.keep(ask);
        let now = graphics.caption_placements(&desk.p);
        let moved = now.iter().zip(&captions).find(|(now, was)| now != was);
        let added = done.changed.first().and_then(|id| desk.p.item(id));
        assert!(moved.is_none(), "{ask}: {moved:?} for {added:?}");
    }
}

#[test]
fn a_picture_shows_beside_the_face_while_the_words_are_said() {
    let desk = desk();
    let done = desk.run("picture_here file=earth.jpg phrase=you leave long pauses");
    let item = done.project.item(&done.changed[0]).unwrap();
    off_the_face(&done.project, item);
    assert!(
        item.start <= 8.36 && item.end() >= 9.52,
        "{} to {}",
        item.start,
        item.end()
    );
    let frame = item.clip().unwrap().frame.unwrap();
    // As large as the room allows, in its own shape.
    let shape = frame.w * 1080.0 / (frame.h * 1920.0);
    assert!((shape - 1200.0 / 900.0).abs() < 0.02, "{shape}");
    assert!(frame.w > 0.3, "{frame:?}");
    // Captions make room for it, or stay where they are.
    for page in Graphics::new().caption_placements(&done.project) {
        if page.start < item.end() && page.end > item.start {
            assert!(overlap(page.bounds, frame) < 0.002, "{page:?}");
        }
    }
    let mut wide = desk;
    wide.p.canvas = Canvas::from_aspect("16:9").unwrap();
    for (side, left) in [("left", true), ("right", false)] {
        let done = wide.run(&format!(
            "picture_here file=earth.jpg at=5 seconds=2 side={side}"
        ));
        let item = done.project.item(&done.changed[0]).unwrap();
        off_the_face(&done.project, item);
        let frame = item.clip().unwrap().frame.unwrap();
        assert_eq!(frame.x + frame.w / 2.0 < 0.5, left, "{side}: {frame:?}");
        assert_eq!((item.start, item.duration), (5.0, 2.0));
    }
    let error = wide.refuses("picture_here file=moon.jpg");
    assert!(
        error.contains("moon.jpg") && error.contains("media"),
        "{error}"
    );
}

#[test]
fn b_roll_covers_lines_and_leaves_the_voice() {
    let desk = desk();
    let done = desk.run("add_broll");
    assert_eq!(done.title, "Added 2 B-roll shots");
    for id in &done.changed {
        let item = done.project.item(id).unwrap();
        assert!(item.start >= 3.0 && item.end() < length(&desk.p));
        assert!(item.duration <= 3.01);
        assert!(item.clip().unwrap().muted || item.clip().unwrap().volume == 0.0);
    }
    assert_eq!(done.project.main(), desk.p.main());
    let mut full = desk;
    full.p = done.project;
    let error = full.refuses("add_broll");
    assert!(error.contains("Files"), "{error}");
}

#[test]
fn a_spot_is_hidden_for_as_long_as_asked() {
    let desk = desk();
    let done = desk.run("hide_this area=top_right from=2 to=4");
    let item = done.project.item(&done.changed[0]).unwrap();
    assert_eq!((item.start, item.duration), (2.0, 2.0));
    let ItemBody::Adjust(adjust) = &item.body else {
        panic!("not a blur")
    };
    let frame = adjust.frame.unwrap();
    assert!(frame.x > 0.5 && frame.y == 0.0);
    let whole = desk.run("hide_this x=0.1 y=0.2 w=0.3 h=0.1");
    let item = whole.project.item(&whole.changed[0]).unwrap();
    assert!((item.duration - length(&desk.p)).abs() < 0.01);
    assert!(desk.refuses("hide_this x=0.1").contains("x, y, w and h"));
}

#[test]
fn the_background_blurs_goes_and_comes_back() {
    let mut desk = desk();
    let main = |p: &Project| p.main().clone();
    let first = main(&desk.p);
    let blur = |p: &Project| -> Vec<f32> {
        let mask = |item: &Item| item.clip().unwrap().mask.as_ref().unwrap().blur;
        p.main().items.iter().map(mask).collect()
    };
    let done = desk.keep("blur_background from=2 to=4");
    assert_eq!(done.detail, "0:02 to 0:04");
    assert_eq!(desk.p.main().items.len(), 3);
    assert!((2.0..4.0).contains(&done.look_at.unwrap()));
    assert!(desk.p.main().items[0].clip().unwrap().mask.is_none());

    desk.p.tracks[0] = first.clone();
    desk.keep("blur_background");
    let medium = blur(&desk.p);
    assert!(
        desk.refuses("blur_background")
            .contains("like that already")
    );
    desk.keep("blur_background strength=strong");
    assert!(blur(&desk.p)[0] > medium[0]);
    desk.keep("remove_background file=earth.jpg");
    assert_eq!(blur(&desk.p), [0.0]);
    assert_eq!(
        desk.p.canvas.backdrop,
        Some(crate::project::Backdrop::Image {
            asset: "asset-2".into()
        })
    );
    desk.keep("blur_background strength=off");
    assert_eq!(main(&desk.p), first);
    assert!(
        desk.refuses("blur_background strength=off")
            .contains("as it was filmed")
    );
}

#[test]
fn the_cinematic_bars_stay_on_top_and_come_once() {
    let mut desk = desk();
    desk.keep("cinematic");
    let bars = |p: &Project| -> Vec<usize> {
        p.tracks
            .iter()
            .enumerate()
            .filter(|(_, t)| t.items.iter().any(|i| matches!(i.body, ItemBody::Shape(_))))
            .map(|(i, _)| i)
            .collect()
    };
    assert_eq!(bars(&desk.p).len(), 1);
    assert!(
        desk.try_at(0.0, "cinematic")
            .unwrap_err()
            .is::<NothingToDo>()
    );
    desk.keep("add_broll");
    desk.keep("picture_here file=earth.jpg at=4 side=full");
    let top = bars(&desk.p);
    assert_eq!(top.len(), 1);
    let above = desk.p.tracks[top[0] + 1..]
        .iter()
        .filter(|t| t.kind == TrackKind::Overlay)
        .any(|t| !t.items.is_empty());
    assert!(!above, "something covers the bars");
    desk.keep("cinematic strength=soft bars=off");
    assert!(bars(&desk.p).is_empty());
}

#[test]
fn a_new_shape_keeps_the_face_and_clears_it() {
    let mut desk = desk();
    desk.keep("add_title text=Day one at=3");
    desk.keep("picture_here file=earth.jpg at=9 seconds=2");
    let words = text(&desk.p);
    for (shape, size) in [
        ("16:9", (1920, 1080)),
        ("1:1", (1080, 1080)),
        ("4:5", (1080, 1350)),
        ("9:16", (1080, 1920)),
    ] {
        desk.keep(&format!("change_shape shape={shape}"));
        assert_eq!((desk.p.canvas.width, desk.p.canvas.height), size);
        assert_eq!(text(&desk.p), words);
        let face = graphics::faces_between(&desk.p, 5.0, 6.0)[0];
        assert!(face.x > 0.0 && face.x + face.w < 1.0, "{shape}: {face:?}");
        off_the_face(&desk.p, texts(&desk.p, TextPreset::Title)[0]);
        let picture = desk
            .p
            .tracks
            .iter()
            .flat_map(|t| &t.items)
            .find(|i| i.clip().is_some_and(|c| c.asset == "asset-2"));
        off_the_face(&desk.p, picture.unwrap());
    }
}

#[test]
fn captions_go_under_a_picture_that_does_not_fill_a_tall_video() {
    let mut desk = desk();
    desk.keep("change_shape shape=16:9");
    desk.keep("change_shape shape=9:16 fill=whole");
    // The recording is 16:9.
    let bottom = 0.5 + 0.5 * (9.0f32 / 16.0).powi(2);
    let pages = Graphics::new().caption_placements(&desk.p);
    assert!(!pages.is_empty());
    for page in pages {
        // The box has room for the shadow over the letters.
        let letters = page.bounds.y + 0.66 * page.size;
        assert!(letters > bottom - 0.01, "{page:?}");
        assert!(page.size > 0.04, "{page:?}");
    }
}

#[test]
fn punch_ins_zoom_on_the_face_between_words() {
    let desk = desk();
    let done = desk.run("punch_ins");
    let zooms: Vec<_> = done
        .project
        .main()
        .items
        .iter()
        .flat_map(|item| {
            let clip = item.clip().unwrap();
            clip.zooms.iter().map(move |z| (item.start + z.at, z.focus))
        })
        .collect();
    assert!(zooms.len() >= 2, "{zooms:?}");
    let words = desk.words().words;
    for (at, focus) in zooms {
        assert!(focus.is_some_and(|f| (f.x - 0.5).abs() < 0.1));
        let inside = words
            .iter()
            .any(|w| w.start + 0.05 < at && at < w.end - 0.05);
        assert!(!inside, "a zoom starts inside a word at {at}");
    }
    assert_eq!(length(&done.project), length(&desk.p));
}

#[test]
fn punch_ins_leave_zooms_made_by_hand_alone() {
    let mut desk = desk();
    let clip = desk.p.main().items[0].id.clone();
    let own = json!([{ "at": 6.0, "duration": 3.0, "scale": 1.4 }]);
    apply(
        &mut desk.p,
        json!({ "op": "patch", "item": clip, "patch": { "zooms": own } }),
    );
    let mut counts = Vec::new();
    // The second time the stronger ones take the place of VeeCut's own.
    for ask in ["punch_ins", "punch_ins strength=strong"] {
        desk.keep(ask);
        let zooms = &desk.p.main().items[0].clip().unwrap().zooms;
        let own = |z: &&Zoom| (z.at, z.duration, z.scale) == (6.0, 3.0, 1.4);
        assert_eq!(zooms.iter().filter(own).count(), 1, "{ask}: {zooms:?}");
        let apart = |pair: &[Zoom]| pair[0].at + pair[0].duration < pair[1].at + 0.001;
        assert!(zooms.windows(2).all(apart), "{ask}: {zooms:?}");
        counts.push(zooms.len());
    }
    assert!(counts[0] > 1 && counts[0] == counts[1], "{counts:?}");
}

#[test]
fn punch_ins_know_their_own_where_no_face_was_found() {
    let mut desk = desk();
    // VeeCut looked and saw nobody.
    desk.p.faces.insert("asset-1".into(), Vec::new());
    let mut scales = Vec::new();
    for ask in ["punch_ins strength=strong", "punch_ins"] {
        desk.keep(ask);
        let zooms = &desk.p.main().items[0].clip().unwrap().zooms;
        assert!(zooms.len() > 1, "{ask}");
        assert!(zooms.iter().all(|z| z.scale == zooms[0].scale), "{zooms:?}");
        scales.push(zooms[0].scale);
    }
    assert!(scales[1] < scales[0], "{scales:?}");
}

#[test]
fn a_picture_wider_than_the_video_goes_into_any_shape() {
    let mut desk = desk();
    desk.p.canvas = Canvas::landscape();
    let banner = json!({ "op": "add_clip", "asset": "asset-2", "track": "broll", "start": 1.0,
        "duration": 3.0, "frame": { "x": -0.1, "y": 0.4, "w": 1.2, "h": 0.1 } });
    apply(&mut desk.p, banner);
    let over = desk.p.track("broll").unwrap().items[0].id.clone();
    for shape in ["9:16", "1:1", "16:9"] {
        desk.keep(&format!("change_shape shape={shape}"));
        let frame = desk.p.item(&over).unwrap().clip().unwrap().frame.unwrap();
        assert!(frame.x <= 0.0 && frame.x + frame.w >= 1.0, "{frame:?}");
    }
}

#[test]
fn styles_apply_by_their_short_name() {
    let desk = desk();
    let done = desk.run("apply_style style=arcade");
    assert_eq!(text(&done.project), text(&desk.p));
    assert_ne!(done.project.captions, desk.p.captions);
    let error = desk.refuses("apply_style style=vaporwave");
    assert!(
        error.contains("arcade") && error.contains("skylight"),
        "{error}"
    );
}

#[test]
fn starting_over_brings_back_the_recipes_draft() {
    let desk = desk();
    let error = desk.refuses("start_over");
    assert!(error.contains("no first draft"), "{error}");
    let source = desk
        .p
        .asset_path(desk.file.parent().unwrap(), &desk.p.assets[0]);
    let report = recipes::edit(
        &desk.ws,
        &EditRequest {
            sources: vec![source],
            render: false,
            ..EditRequest::new(VideoKind::TalkingHeadShort)
        },
        &mut |_| {},
        &mut |_| unreachable!(),
    )
    .unwrap();
    let dir = report.projects[0].clone();
    let file = dir.join(PROJECT_FILE);
    let draft = Project::load(&file).unwrap();
    let mut made = Desk {
        file,
        p: draft.clone(),
        ..desk
    };
    assert!(
        made.try_at(0.0, "start_over")
            .unwrap_err()
            .is::<NothingToDo>()
    );
    made.keep("caption_style color=#FFE100");
    assert_eq!(made.run("start_over").project.tracks, draft.tracks);
    for ask in [
        "remove_captions",
        "add_title text=Oops",
        "speed_up from=2 to=4",
    ] {
        made.keep(ask);
        made.ws.save_project(&dir, &made.p).unwrap();
    }
    let done = made.run("start_over");
    assert_eq!(done.project.tracks, draft.tracks);
    // Without the saved versions the recipe runs again, and leaves no second project behind.
    std::fs::remove_dir_all(dir.join(".history")).unwrap();
    let projects = || std::fs::read_dir(made.ws.projects()).unwrap().count();
    let before = projects();
    let heard = made.words();
    let mut corrected = heard.clone();
    corrected.words[0].text = "Corrected".into();
    let words = made.file.with_file_name("transcript.json");
    corrected.save(&words).unwrap();
    let again = made.run("start_over");
    assert_eq!(projects(), before);
    // A try leaves the corrections alone. The draft's own words come once it is saved, and the
    // edit that Undo goes back to still has the corrected ones.
    assert_eq!(made.words(), corrected);
    again.keep_words(&dir).unwrap();
    let words = |p: &Project| -> Vec<Vec<TranscriptWord>> {
        let heard = recipes::heard(&dir, p).unwrap();
        heard
            .into_iter()
            .map(|transcript| transcript.words)
            .collect()
    };
    assert_eq!(words(&again.project), [heard.words]);
    assert_eq!(words(&made.p), [corrected.words]);
    assert_eq!(length(&again.project), length(&draft));
    assert_eq!(text(&again.project), text(&draft));
}

#[test]
fn the_check_names_what_a_viewer_would_see() {
    let mut desk = desk();
    let done = desk.run("check_video");
    assert_eq!(done.project, desk.p);
    assert!(
        done.warnings.iter().all(|w| !w.contains("face")),
        "{:?}",
        done.warnings
    );
    // A title on the face, and a cut through a word.
    apply(
        &mut desk.p,
        json!({
            "op": "add_text", "text": "Right on the face", "start": 5.0, "duration": 2.0,
            "position": { "x": 0.5, "y": 0.45 }
        }),
    );
    apply(
        &mut desk.p,
        json!({ "op": "cut_range", "from": 2.05, "to": 2.45 }),
    );
    let found = desk.run("check_video").warnings.join(" ");
    assert!(found.contains("covers the face at 0:05"), "{found}");
    assert!(found.contains("cut goes through"), "{found}");
}

#[test]
fn bad_inputs_are_named_and_change_nothing() {
    let desk = desk();
    for (ask, says) in [
        ("cut_silence", "cut_pauses"),
        ("cut_pauses speed=fast", "pace"),
        ("cut_pauses pace=fast", "natural"),
        ("cut_phrase", "words"),
        ("make_shorter length=soon", "5 to 3600"),
        ("make_shorter length=0.2", "5 to 3600"),
        ("slow_motion speed=3", "0.9"),
        ("speed_up from=90 to=95", "0:28"),
        ("change_text", "text"),
        ("add_title text=Late at=5:00", "past the end"),
        ("name_tag role=Chef", "name"),
        ("picture_here", "file"),
        ("caption_style color=greenish", "#"),
        ("change_shape shape=round", "9:16"),
    ] {
        let error = desk.refuses(ask);
        assert!(error.to_lowercase().contains(says), "{ask}: {error}");
    }
    let empty = Project::new("Empty", VideoKind::TalkingHeadShort, Canvas::vertical());
    let empty = Desk { p: empty, ..desk };
    assert!(empty.refuses("add_music").contains("video first"));
    assert!(suggest(&empty.scene(0.0, &[]), 6).is_empty());
}

#[test]
fn several_requests_are_one_change_or_none() {
    let desk = desk();
    let scene = desk.scene(0.0, &[]);
    let ask = |text: &str| {
        let steps = understand(text, &scene);
        assert!(steps.len() > 1, "{text}: {steps:?}");
        run_all(&steps, &scene, &mut |_| {}, &Stop::default())
    };
    let done = ask("cut the pauses, big yellow captions, add an end card").unwrap();
    assert!(length(&done.project) < length(&desk.p) - 4.0);
    assert_eq!(done.project.captions.font, "Anton");
    // Every part is named, the cut first, however it was asked.
    let all = ask("add an end card, big yellow captions and cut the pauses").unwrap();
    let first: Vec<&str> = (all.parts.iter())
        .map(|part| part.split(' ').next().unwrap())
        .collect();
    assert_eq!((first[0], first.len()), ("Cut", 3), "{:?}", all.parts);
    let end = texts(&done.project, TextPreset::Cta)[0].end();
    assert!((end - length(&done.project)).abs() < 0.05);
    on_the_words(&desk, &done.project);
    // What is there already is told, not an error.
    let done = ask("add captions and add music").unwrap();
    assert!(done.skipped.iter().any(|w| w.contains("captions")));
    assert_eq!(done.parts.len(), 1, "{:?}", done.parts);
    assert!(sound::beds(&done.project).next().is_some());
    assert!(
        ask("add captions and remove the music")
            .unwrap_err()
            .is::<NothingToDo>()
    );
    let stop = Stop::default();
    stop.stop();
    let steps = understand("cut the pauses", &scene);
    assert!(run_all(&steps, &scene, &mut |_| {}, &stop).is_err());
}

/// Edits in different states: nothing on them, finished, wide, another kind.
fn states() -> Vec<(&'static str, Desk)> {
    let mut bare = desk();
    bare.keep("remove_captions");
    let mut finished = desk();
    for ask in [
        "cut_retakes",
        "cut_pauses pace=tight",
        "caption_style style=clean",
        "add_hook",
        "add_title text=Day one at=6",
        "add_sounds",
        "end_card",
        "add_music",
        "add_broll",
        "punch_ins",
        "cinematic",
    ] {
        finished.keep(ask);
    }
    let mut out = vec![
        ("bare", bare),
        ("captioned", desk()),
        ("finished", finished),
    ];
    for (name, kind) in [
        ("podcast", VideoKind::Podcast),
        ("tutorial", VideoKind::Tutorial),
        ("vlog", VideoKind::Vlog),
        ("explainer", VideoKind::Explainer),
        ("music video", VideoKind::MusicVideo),
    ] {
        let mut desk = desk();
        desk.p.kind = kind;
        desk.p.canvas = Canvas::from_aspect("16:9").unwrap();
        out.push((name, desk));
    }
    // Three shots of a trip with black bars and a song they are not cut to.
    let mut trip = desk();
    trip.keep("remove_captions");
    trip.p.kind = VideoKind::Vlog;
    let main = trip.p.main().id.clone();
    let talk = trip.p.main().items[0].id.clone();
    apply(&mut trip.p, json!({ "op": "delete", "item": talk }));
    for (src_in, duration) in [(0.0, 1.4), (4.0, 2.3), (1.0, 1.3), (5.0, 1.7)] {
        apply(
            &mut trip.p,
            json!({ "op": "add_clip", "asset": "asset-3", "track": main,
                "src_in": src_in, "duration": duration }),
        );
    }
    for item in trip.p.main().items.clone() {
        apply(
            &mut trip.p,
            json!({ "op": "patch", "item": item.id, "patch": { "fit": "contain" } }),
        );
    }
    trip.keep("add_music bed=beat");
    out.push(("trip", trip));
    out
}

#[test]
fn every_suggestion_changes_the_edit() {
    for (name, desk) in states() {
        let first = desk.p.main().items[0].id.clone();
        for selection in [vec![], vec![first]] {
            let scene = desk.scene(8.5, &selection);
            measure(&scene, &Stop::default()).unwrap();
            let next = suggest(&scene, 50);
            let least = if selection.is_empty() { 3 } else { 2 };
            assert!(next.len() >= least, "{name}: {next:?}");
            // Two leave the edit alone. Blurring the background has a test of its own: this one would
            // make eight masks.
            let skipped = ["check_video", "save_sound", "blur_background"];
            for s in next.iter().filter(|s| !skipped.contains(&s.action)) {
                let done = run(s.action, &s.inputs, &scene, &mut |_| {}, &Stop::default())
                    .unwrap_or_else(|e| panic!("{name}: {s:?}: {e:#}"));
                assert_ne!(done.project, desk.p, "{name}: {s:?}");
            }
        }
    }
}

#[test]
fn suggestions_follow_the_edit() {
    // Pauses in a song are music.
    let mut song = desk();
    song.p.kind = VideoKind::MusicVideo;
    let scene = song.scene(0.0, &[]);
    measure(&scene, &Stop::default()).unwrap();
    assert!(
        suggest(&scene, 50)
            .iter()
            .all(|s| !s.action.starts_with("cut_"))
    );

    let first = |desk: &Desk| -> Vec<&'static str> {
        let scene = desk.scene(0.0, &[]);
        measure(&scene, &Stop::default()).unwrap();
        suggest(&scene, 3).iter().map(|s| s.action).collect()
    };
    let states = states();
    let of = |name: &str| first(&states.iter().find(|s| s.0 == name).unwrap().1);
    assert!(of("bare").contains(&"add_captions"));
    assert!(of("captioned").contains(&"cut_pauses"));
    assert!(
        !of("finished")
            .iter()
            .any(|a| ["cut_pauses", "add_music", "add_captions"].contains(a))
    );
    assert!(of("tutorial").contains(&"speed_silence"));
    assert_eq!(of("trip"), ["fill_sides", "cut_to_beat", "cinematic"]);
    // Without a line that would do as a hook, the words of a title are the person's own.
    let mut vague = desk();
    let mut words = vague.words();
    for word in &mut words.words {
        word.text = "it".into();
    }
    words
        .save(&vague.file.with_file_name("transcript.json"))
        .unwrap();
    crate::captions::apply(&mut vague.p, std::slice::from_ref(&words)).unwrap();
    let offered: Vec<_> = suggest(&vague.scene(0.0, &[]), 50);
    let has = |id: &str| offered.iter().any(|s| s.action == id);
    assert!(has("add_title") && !has("add_hook"), "{offered:?}");
    // A selected caption is what the person is working on.
    let desk = desk();
    let page = vec![crate::captions::current(&desk.p)[0].id.clone()];
    assert_eq!(
        suggest(&desk.scene(8.5, &page), 1)[0].action,
        "caption_size"
    );
}

/// With a title, a sticker, an effect or a clip selected, every chip is about that one thing.
#[test]
fn suggestions_are_about_what_is_selected() {
    let mut desk = desk();
    let added = |desk: &mut Desk, ask: &str| desk.keep(ask).changed[0].clone();
    let title = added(&mut desk, "add_title text=Hello at=9 seconds=3");
    let sticker = added(&mut desk, "add_sticker sticker=apoy at=5 seconds=2");
    let effect = added(&mut desk, "effect effect=glow from=2 to=4");
    let clip = desk.p.main().items[0].id.clone();
    for (id, wanted) in [
        (&title, &["Bigger", "Make it wiggle", "Smaller"][..]),
        (&sticker, &["Bigger", "Make it wiggle", "Smaller"]),
        (&effect, &["Stronger", "Softer"]),
        (
            &clip,
            &["Blur the background", "Smooth the skin", "Speed this up"],
        ),
    ] {
        let selection = [id.clone()];
        let scene = desk.scene(8.5, &selection);
        let next = suggest(&scene, 50);
        let first = next.iter().take(wanted.len());
        let first: Vec<_> = first.map(|s| s.text.as_str()).collect();
        assert_eq!(first, wanted, "{id}");
        if id == &clip {
            continue;
        }
        for s in next.iter().filter(|s| s.action != "add_sounds") {
            let done = run(s.action, &s.inputs, &scene, &mut |_| {}, &Stop::default()).unwrap();
            assert_ne!(done.project.item(id), desk.p.item(id), "{s:?}");
            for old in desk.p.tracks.iter().flat_map(|track| &track.items) {
                assert!(
                    old.id == *id || done.project.item(&old.id) == Some(old),
                    "{s:?}"
                );
            }
        }
    }
}

#[test]
fn bigger_and_softer_go_on_until_the_end_of_the_way() {
    let mut desk = desk();
    let title = desk.keep("add_title text=Hello at=9 seconds=3").changed[0].clone();
    let sticker = desk.keep("add_sticker sticker=apoy at=5 seconds=2").changed[0].clone();
    let effect = desk.keep("effect effect=shake from=2 to=4").changed[0].clone();
    for (id, action, inputs) in [
        (title, "resize", ["size=bigger", "size=smaller"]),
        (sticker, "resize", ["size=bigger", "size=smaller"]),
        (
            effect,
            "effect_strength",
            ["change=stronger", "change=softer"],
        ),
    ] {
        for way in inputs {
            let way = way.split_once('=').unwrap();
            let inputs = [(way.0.to_string(), way.1.to_string())].into();
            let mut steps = 0;
            loop {
                let selection = [id.clone()];
                let scene = desk.scene(0.0, &selection);
                match run(action, &inputs, &scene, &mut |_| {}, &Stop::default()) {
                    Ok(done) => desk.p = done.project,
                    Err(end) => {
                        assert!(end.is::<NothingToDo>(), "{id} {way:?}: {end:#}");
                        break;
                    }
                }
                steps += 1;
                assert!(steps < 30, "{id} never ends {way:?}");
            }
            assert!(steps > 1, "{id} {way:?}");
        }
    }
}

/// Ten minutes of talk in 120 shots with captions.
#[test]
fn suggestions_are_instant_on_a_long_edit() {
    let mut desk = desk();
    let mut words = desk.words();
    let (one, length) = (words.words.clone(), words.duration);
    words.words = (0..22)
        .flat_map(|k| {
            let by = f64::from(k) * length;
            one.iter().cloned().map(move |mut w| {
                (w.start, w.end) = (w.start + by, w.end + by);
                w
            })
        })
        .collect();
    words.duration = length * 22.0;
    words
        .save(&desk.file.with_file_name("transcript.json"))
        .unwrap();
    desk.p.assets[0].duration = words.duration;
    let clip = desk.p.main().items[0].id.clone();
    apply(
        &mut desk.p,
        json!({ "op": "trim", "item": clip, "end": words.duration }),
    );
    let main = desk.p.main().id.clone();
    for k in 1..120 {
        apply(
            &mut desk.p,
            json!({ "op": "split", "at": f64::from(k) * 5.1, "track": main }),
        );
    }
    crate::captions::apply(&mut desk.p, std::slice::from_ref(&words)).unwrap();
    let scene = desk.scene(100.0, &[]);
    measure(&scene, &Stop::default()).unwrap();
    let mut fastest = f64::MAX;
    for _ in 0..5 {
        let start = std::time::Instant::now();
        assert!(!suggest(&scene, 6).is_empty());
        fastest = fastest.min(start.elapsed().as_secs_f64());
    }
    println!("suggest on 10 minutes: {:.1} ms", fastest * 1000.0);
    assert!(fastest < 0.05, "{fastest} s");
}

#[test]
fn a_sticker_lands_at_its_moment_clear_of_the_face() {
    let mut desk = desk();
    let done = desk.keep("add_sticker sticker=apoy at=5 seconds=2");
    assert_eq!(done.title, "Added the Fire sticker");
    let item = desk.p.item(&done.changed[0]).unwrap();
    assert_eq!((item.start, item.duration), (5.0, 2.0));
    assert!(!desk.p.faces.is_empty());
    assert!(crate::graphics::covered_faces(&desk.p, &done.changed).is_empty());
    let error = desk.refuses("add_sticker sticker=dinosaur");
    assert!(error.contains("no sticker"), "{error}");
}
