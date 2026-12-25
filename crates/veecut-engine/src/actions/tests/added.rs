//! The next request: what was added comes off again, gets other words or another place, a part is
//! cut out, and words VeeCut does not know get the closest it has.

use super::more::three;
use super::results::{off_the_face, on_the_words, texts};
use super::*;
use crate::graphics::Graphics;
use crate::matte;
use crate::project::{Item, ItemBody, TextPreset, TrackKind};

/// What lies over the footage, the zooms in it and the look, by which nothing else changed.
fn extras(p: &Project) -> (Vec<(TrackKind, String, String)>, usize, bool) {
    let over = p
        .tracks
        .iter()
        .filter(|track| track.kind != TrackKind::Main);
    let mut over: Vec<_> = over
        .flat_map(|track| track.items.iter().map(|item| (track.kind, item)))
        .map(|(kind, item)| (kind, item.id.clone(), format!("{:?}", item.body)))
        .collect();
    over.sort_by(|a, b| a.1.cmp(&b.1));
    let clips = p.main().items.iter().filter_map(Item::clip);
    let zooms = clips.map(|clip| clip.zooms.len()).sum();
    (over, zooms, p.look.filter.is_some())
}

fn words_of(item: &Item) -> &str {
    match &item.body {
        ItemBody::Text(text) => &text.text,
        body => panic!("no text: {body:?}"),
    }
}

/// The middle of each caption page, from the top.
fn heights(p: &Project) -> Vec<f32> {
    let pages = Graphics::new().caption_placements(p);
    let heights = pages.iter().map(|page| page.bounds.y + page.bounds.h / 2.0);
    heights.collect()
}

#[test]
fn a_title_moves_off_the_face_that_a_picture_covered() {
    let mut desk = desk();
    let added = desk.keep("picture_here file=earth.jpg at=4");
    let whole = json!({ "op": "patch", "item": added.changed[0], "patch": { "frame": null } });
    apply(&mut desk.p, whole);
    desk.p.save(&desk.file).unwrap();
    desk.keep("add_title text=Hello there at=4.5");
    let title = |p: &Project| texts(p, TextPreset::Title)[0].clone();
    // Where the face is that nobody sees under the picture.
    let mut bare = desk.p.clone();
    bare.tracks.retain(|track| track.kind != TrackKind::Overlay);
    let face = crate::graphics::faces_between(&bare, 4.5, 5.5)[0];
    let middle = json!({ "x": 0.5, "y": face.y + face.h / 2.0 });
    let patch = json!({ "position": middle });
    let id = title(&desk.p).id;
    apply(
        &mut desk.p,
        json!({ "op": "patch", "item": id, "patch": patch }),
    );
    desk.p.save(&desk.file).unwrap();
    desk.keep("remove what=picture");
    off_the_face(&desk.p, &title(&desk.p));
}

#[test]
fn what_was_added_comes_off_again_and_nothing_else_does() {
    let mut desk = desk();
    desk.keep("name_tag name=Ana Reyes at=20");
    let before = extras(&desk.p);
    for (add, off) in [
        ("add_title text=Day 1 at=12", "title"),
        ("add_hook text=Stop scrolling", "hook"),
        ("end_card text=Follow me", "end_card"),
        ("add_sticker sticker=fire at=5", "sticker"),
        ("picture_here file=earth.jpg at=10", "picture"),
        ("hide_this area=top_right", "blur"),
        ("punch_ins", "zooms"),
        ("add_music", "music"),
        ("filter look=silver", "filter"),
    ] {
        desk.keep(add);
        assert_ne!(extras(&desk.p), before, "{add}");
        desk.keep(&format!("remove what={off}"));
        assert_eq!(extras(&desk.p), before, "{add}, then remove what={off}");
        let error = desk.try_at(0.0, &format!("remove what={off}")).unwrap_err();
        assert!(error.is::<NothingToDo>(), "{off}: {error:#}");
    }
}

#[test]
fn a_title_takes_its_sound_along_and_another_keeps_its_own() {
    let mut desk = desk();
    desk.keep("add_title text=Day 1 at=12");
    desk.keep("add_title text=Day 2 at=18");
    desk.keep("add_sounds");
    let sounds = |p: &Project| -> Vec<f64> { voice::effects(p).map(|s| s.start).collect() };
    let near = |all: &[f64], t: f64| all.iter().any(|start| (start - t).abs() < 0.3);
    let all = sounds(&desk.p);
    assert!(near(&all, 12.0) && near(&all, 18.0), "{all:?}");
    desk.keep("remove what=title at=12");
    let left = sounds(&desk.p);
    assert!(!near(&left, 12.0) && near(&left, 18.0), "{left:?}");
}

#[test]
fn which_of_several_titles_is_asked_and_not_guessed() {
    let mut desk = desk();
    desk.keep("add_title text=Day 1 at=12");
    desk.keep("add_title text=Day 2 at=18");
    let left = |done: &Done| -> Vec<String> {
        let titles = texts(&done.project, TextPreset::Title);
        titles
            .iter()
            .map(|item| words_of(item).to_string())
            .collect()
    };
    let error = desk.refuses("remove what=title");
    assert!(
        error.contains("2 of them") && error.contains("0:12"),
        "{error}"
    );
    assert_eq!(left(&desk.run("remove what=title which=first")), ["Day 2"]);
    assert_eq!(left(&desk.run("remove what=title at=18")), ["Day 1"]);
    assert_eq!(left(&desk.run("remove what=title which=all")), [""; 0]);
    // The one on screen is the one people look at.
    let done = desk.try_at(18.5, "remove what=title").unwrap();
    assert_eq!(left(&done), ["Day 1"]);
}

#[test]
fn other_words_keep_the_place_the_time_and_the_colour() {
    let mut desk = desk();
    desk.keep("add_title text=Day 1 at=12 seconds=2.5");
    desk.keep("caption_style of=titles color=#00FF00");
    let before = texts(&desk.p, TextPreset::Title)[0].clone();
    let done = desk.keep("change_text what=title text=What can GOLD see from up there?");
    let after = texts(&desk.p, TextPreset::Title)[0];
    assert_eq!(words_of(after), "What can GOLD see from up there?");
    assert_eq!(
        (after.start, after.duration),
        (before.start, before.duration)
    );
    let color = |item: &Item| match &item.body {
        ItemBody::Text(text) => text.style.color,
        _ => None,
    };
    assert_eq!(color(after), color(&before));
    off_the_face(&desk.p, after);
    assert!(done.title.contains("Day 1"), "{}", done.title);
    let error = desk.refuses("change_text what=hook text=Hi");
    assert!(error.contains("add a title"), "{error}");
}

#[test]
fn a_caption_gets_other_words_in_its_own_time() {
    let desk = desk();
    let page = |p: &Project| {
        let pages = crate::captions::current(p).iter();
        let mut pages = pages.filter(|page| page.start <= 7.46 && page.end() > 7.46);
        pages.next().expect("somebody talks there").clone()
    };
    let before = page(&desk.p);
    let done = desk.run("change_text what=captions at=7.46 text=Oh, ma honey");
    let after = page(&done.project);
    let ItemBody::Caption(caption) = &after.body else {
        panic!("{after:?}")
    };
    let words: Vec<&str> = caption
        .words
        .iter()
        .map(|word| word.text.as_str())
        .collect();
    assert_eq!(words, ["Oh,", "ma", "honey"]);
    assert_eq!((after.start, after.end()), (before.start, before.end()));
    let others = |p: &Project| -> Vec<Item> {
        let pages = crate::captions::current(p).iter().cloned();
        pages.filter(|page| page.start != before.start).collect()
    };
    assert_eq!(others(&done.project), others(&desk.p));
}

#[test]
fn captions_go_where_somebody_wants_them_and_stay_there() {
    let mut desk = desk();
    for (to, place) in [
        ("top", 0.0..0.4),
        ("middle", 0.4..0.6),
        ("bottom", 0.6..1.0),
    ] {
        desk.keep(&format!("move to={to}"));
        let there = |p: &Project| heights(p).iter().filter(|at| place.contains(*at)).count();
        let pages = heights(&desk.p).len();
        assert!(
            there(&desk.p) * 10 >= pages * 9,
            "{to}: {:?}",
            heights(&desk.p)
        );
        // Another look later does not take them away again.
        let look = desk.run("caption_style style=bold_pop").project;
        assert!(there(&look) * 10 >= heights(&look).len() * 9, "{to}");
        let error = desk.try_at(0.0, &format!("move to={to}")).unwrap_err();
        assert!(error.is::<NothingToDo>(), "{to}: {error:#}");
    }
    let before = heights(&desk.p)[0];
    desk.keep("move to=higher");
    assert!(heights(&desk.p)[0] < before - 0.02);
}

#[test]
fn one_zoom_goes_where_somebody_wants_it() {
    let mut desk = desk();
    let zooms = |p: &Project| -> Vec<(f64, f64, bool)> {
        let clips = p
            .main()
            .items
            .iter()
            .filter_map(|item| Some((item.start, item.clip()?)));
        let zooms = clips.flat_map(|(start, clip)| clip.zooms.iter().map(move |z| (start, z)));
        zooms
            .map(|(start, z)| (start + z.at, z.duration, z.focus.is_some()))
            .collect()
    };
    desk.keep("punch_ins at=5");
    assert_eq!(zooms(&desk.p), [(5.0, 2.5, true)]);
    // The same moment again is still one, and another one is a second.
    desk.keep("punch_ins at=5.5 strength=strong");
    assert_eq!(zooms(&desk.p).len(), 1);
    desk.keep("punch_ins phrase=long pauses");
    let all = zooms(&desk.p);
    assert_eq!(all.len(), 2, "{all:?}");
    let words = desk.words().words;
    let said = words
        .windows(2)
        .find(|w| w[0].text == "long" && w[1].text.starts_with("pauses"));
    let said = said.expect("it is in the sample");
    let (from, lasts, _) = all[1];
    assert!(
        from <= said[0].start && from + lasts >= said[1].end,
        "{all:?}"
    );
    desk.keep("remove what=zooms at=5.5");
    assert_eq!(zooms(&desk.p), all[1..]);
}

#[test]
fn titles_change_their_size_and_their_place() {
    let mut desk = desk();
    desk.keep("add_title text=Day 1 at=12");
    let place = |p: &Project| {
        let item = texts(p, TextPreset::Title)[0];
        let size = (p.canvas.width, p.canvas.height);
        Graphics::new().text_box(&p.canvas, item, size).unwrap()
    };
    let before = place(&desk.p);
    desk.keep("caption_size of=titles size=bigger");
    let bigger = place(&desk.p);
    assert!(bigger.h > before.h * 1.1, "{before:?} {bigger:?}");
    off_the_face(&desk.p, texts(&desk.p, TextPreset::Title)[0]);
    desk.keep("move what=title to=bottom");
    let below = place(&desk.p);
    assert!(below.y > 0.6 && below.y + below.h < 1.0, "{below:?}");
    desk.keep("move what=title to=higher");
    assert!(place(&desk.p).y < below.y - 0.05);
    // And there right away, over the captions.
    let low = super::desk().run("add_title text=Day 1 at=12 place=bottom");
    assert!(place(&low.project).y > 0.45, "{:?}", place(&low.project));
}

#[test]
fn a_part_is_cut_out_between_words() {
    let desk = desk();
    let heard = desk.words();
    let done = desk.run("cut_part from=5 to=10");
    let shorter = length(&desk.p) - length(&done.project);
    assert!((4.7..5.3).contains(&shorter), "{shorter}");
    on_the_words(&desk, &done.project);
    for item in &done.project.main().items {
        let clip = item.clip().unwrap();
        for edge in [clip.src_in, clip.src_out(item.duration)] {
            let cut = heard
                .words
                .iter()
                .find(|w| w.start + 0.03 < edge && edge < w.end - 0.03);
            assert!(cut.is_none(), "{cut:?} is cut at {edge}");
        }
    }
    // The end goes as well, and never everything.
    let done = desk.run("cut_part from=20");
    assert!((length(&done.project) - 20.0).abs() < 0.3);
    assert!(desk.refuses("cut_part").contains("Say which part"));

    let desk = three();
    let picked = [desk.p.main().items[1].id.clone()];
    let scene = desk.scene(8.0, &picked);
    let none = Inputs::new();
    let done = run("cut_part", &none, &scene, &mut |_| {}, &Stop::default()).unwrap();
    assert!((length(&desk.p) - length(&done.project) - 7.0).abs() < 0.05);
    assert!(done.project.item(&picked[0]).is_none());
}

/// Somebody turned the sound of a quiet stretch off by hand, which must not hide it.
#[test]
fn a_muted_stretch_where_nobody_talks_is_fast_forwarded_too() {
    let mut desk = desk();
    let words = desk.words().words;
    let gap = words.windows(2).max_by(|a, b| {
        let gap = |pair: &&[crate::transcript::TranscriptWord]| pair[1].start - pair[0].end;
        gap(a).total_cmp(&gap(b))
    });
    let gap = gap.unwrap();
    let (from, to) = (gap[0].end + 0.05, gap[1].start - 0.05);
    let quick = "speed_silence from=1";
    let before = length(&desk.run(quick).project);
    for at in [from, to] {
        apply(&mut desk.p, json!({ "op": "split", "at": at }));
    }
    let (_, item) = desk.p.main_at((from + to) / 2.0).unwrap();
    let mute = json!({ "op": "patch", "item": item.id, "patch": { "muted": true } });
    apply(&mut desk.p, mute);
    let after = length(&desk.run(quick).project);
    assert!(
        (after - before).abs() < 0.3,
        "{before} with its sound, {after} without"
    );
}

#[test]
fn a_title_nobody_gave_words_has_some_to_type_over() {
    let done = desk().run("add_title at=5");
    let title = texts(&done.project, TextPreset::Title)[0];
    assert!(!words_of(title).trim().is_empty() && !words_of(title).contains('*'));
}

#[test]
fn a_short_for_reels_from_a_wide_video_gets_both() {
    let mut desk = desk();
    desk.p.canvas = Canvas::landscape();
    let scene = desk.scene(0.0, &[]);
    for (text, long) in [
        ("make it 15 secs for reels", "15"),
        ("15 seconds for tiktok", "15"),
        ("trim it to under a minute for reels", "60"),
    ] {
        let steps = understand(text, &scene);
        let [shape, short] = steps.as_slice() else {
            panic!("{text}: {steps:?}")
        };
        assert_eq!(
            (shape.action, short.action),
            ("change_shape", "make_shorter")
        );
        assert_eq!(shape.inputs["shape"], "9:16", "{text}");
        assert_eq!(short.inputs["length"], long, "{text}");
    }
}

#[test]
fn a_request_names_every_model_it_downloads_first() {
    let desk = desk();
    let scene = desk.scene(0.0, &[]);
    let first = |text: &str| -> Vec<Model> {
        let steps = understand(text, &scene);
        assert!(!steps.is_empty(), "{text}");
        let first = download_first(&steps, &scene);
        assert!(first.iter().all(|need| need.bytes > 1_000_000), "{first:?}");
        first.into_iter().map(|need| need.model).collect()
    };
    // The one for people, unless this computer has it.
    let missing = matte::download_size().is_some();
    let cutout = Vec::from_iter(missing.then_some(Model::Cutout));
    assert_eq!(first("blur the background"), cutout);
    assert_eq!(first("cut the pauses and blur the background"), cutout);
    // Nothing to look for, and words that are known already.
    assert_eq!(first("unblur the background"), []);
    assert_eq!(first("cut the pauses"), []);
}

#[test]
fn words_it_does_not_know_get_the_closest_that_works() {
    let desk = desk();
    let scene = desk.scene(4.0, &[]);
    for (text, say) in [
        ("cut the middle", "cut 0:09 to 0:19"),
        ("trim from 5 to 10", "cut from 5 to 10"),
        ("putulin mo sa 0:20", "keep only 0:00 to 0:20"),
        ("cut until 0:20", "keep only 0:00 to 0:20"),
        ("stop the video at 0:20", "keep only 0:00 to 0:20"),
        ("add a filter", "add a vintage filter"),
        ("zoom in on my face", "crop to my face"),
        ("add dramatic music", "add calm music"),
    ] {
        assert!(understand(text, &scene).is_empty(), "{text}");
        let near = closest(text, &scene, 3);
        assert_eq!(near.say.first().map(String::as_str), Some(say), "{text}");
        for say in &near.say {
            assert!(!understand(say, &scene).is_empty(), "{text}: {say}");
        }
    }
    // What it needs is for the person to say, so an example is no offer.
    let near = closest("add a sticker", &scene, 3);
    assert!(
        near.say.is_empty() && near.actions[0].id == "add_sticker",
        "{near:?}"
    );
    assert_eq!(near.like.as_deref(), Some("add a fire sticker"));
    // Nothing is close to these, and it does not pretend so.
    for text in ["make the middle part funnier", "order me a pizza"] {
        let near = closest(text, &scene, 3);
        assert!(
            near.why.is_none() && near.say.is_empty(),
            "{text}: {near:?}"
        );
        assert!(near.actions.is_empty(), "{text}: {near:?}");
    }
    // Why it does not is worth more than a guess.
    assert!(closest("translate the captions", &scene, 3).why.is_some());
}

/// Runs what `text` is read as and keeps the result.
fn say(desk: &mut Desk, text: &str) -> Done {
    let done = {
        let scene = desk.scene(0.0, &[]);
        let steps = understand(text, &scene);
        assert!(!steps.is_empty(), "{text}");
        run_all(&steps, &scene, &mut |_| {}, &Stop::default())
    };
    let done = done.unwrap_or_else(|error| panic!("{text}: {error:#}"));
    done.project.validate().unwrap();
    desk.p = done.project.clone();
    done
}

#[test]
fn a_name_says_which_of_several_things_is_meant() {
    let mut desk = desk();
    // Both come on at once, so no time tells them apart.
    desk.keep("add_sticker sticker=fire at=5");
    desk.keep("add_sticker sticker=rocket at=5");
    desk.keep("add_title text=Day 1 at=12");
    desk.keep("add_title text=Day 2 at=18");
    let called = |p: &Project, name: &str| -> Option<Item> {
        let mut all = p.tracks.iter().flat_map(|track| &track.items);
        let is = |item: &&Item| crate::actions::added::is_called(p, item, name);
        all.find(is).cloned()
    };
    let wide = |p: &Project, name: &str| {
        let item = called(p, name).unwrap();
        item.clip().unwrap().frame.unwrap().w
    };
    let before = desk.p.clone();
    say(&mut desk, "make the rocket bigger");
    assert!(wide(&desk.p, "Rocket") > wide(&before, "Rocket") * 1.1);
    assert_eq!(called(&desk.p, "Fire"), called(&before, "Fire"));
    say(&mut desk, "move the title Day 2 lower");
    assert_ne!(called(&desk.p, "Day 2"), called(&before, "Day 2"));
    assert_eq!(called(&desk.p, "Day 1"), called(&before, "Day 1"));
    say(&mut desk, "remove the fire sticker");
    assert!(called(&desk.p, "Fire").is_none() && called(&desk.p, "Rocket").is_some());
    let error = desk.refuses("remove what=sticker name=Heart");
    assert!(error.contains("“Rocket” at 0:05"), "{error}");
}

#[test]
fn the_sound_somebody_turned_off_comes_back_and_no_other() {
    let mut desk = desk();
    desk.keep("add_music file=asset-4");
    let before = desk.p.clone();
    for (off, on) in [
        ("mute everything", "unmute everything"),
        ("mute everything", "turn the sound back on"),
        ("mute the music", "unmute"),
        ("mute the video", "unmute the video"),
    ] {
        say(&mut desk, off);
        assert_ne!(desk.p, before, "{off}");
        say(&mut desk, on);
        assert_eq!(desk.p, before, "{off}, then {on}");
    }
    // The voice plays from a track of its own, so the picture under it stays silent.
    desk.keep("clip_sound");
    let apart = desk.p.clone();
    say(&mut desk, "mute everything");
    say(&mut desk, "unmute everything");
    assert_eq!(desk.p, apart);
}

#[test]
fn the_background_of_a_video_without_pictures_gets_a_color_and_stands_still() {
    let mut desk = super::script();
    crate::recipes::lay_scenery(&mut desk.p, &["money"], &[0.0], 28.0).unwrap();
    let discs = |p: &Project| p.track(crate::project::SCENERY).unwrap().clone();
    say(&mut desk, "make the background blue");
    let background = desk.p.canvas.background;
    assert!(background.b > background.r && background.b > background.g);
    for item in &discs(&desk.p).items {
        let ItemBody::Shape(shape) = &item.body else {
            panic!("a disc");
        };
        let Some(crate::project::Fill::Gradient { from, .. }) = shape.fill else {
            panic!("two colors");
        };
        // Lighter than what is behind it, and of the same color.
        assert!(from.b >= from.r && from.r > background.r, "{from:?}");
    }
    say(&mut desk, "stop the background from moving");
    let still = |item: &Item| item.motion.as_ref().is_none_or(|m| m.keys.len() == 1);
    assert!(discs(&desk.p).items.iter().all(still));
    say(&mut desk, "remove the circles in the background");
    assert!(discs(&desk.p).hidden);
    // Its words are the picture, so no look makes them small.
    let small = captions::look("karaoke").size;
    desk.p.captions.size = 0.11;
    desk.keep("caption_style style=karaoke");
    let size = desk.p.captions.size;
    assert!(size > small * 1.3, "{size} and {small}");
    // On camera there is somebody in front of it.
    let error = super::desk().refuses("background color=#0000FF");
    assert!(error.contains("without pictures"), "{error}");
}

#[test]
fn a_title_gets_other_words_whatever_signs_it_has() {
    let mut desk = desk();
    desk.keep("add_title text=Next stop: the Moon. at=5");
    desk.keep("add_title text=What's next? at=12");
    say(
        &mut desk,
        "change \"Next stop: the Moon.\" to \"Next stop: Mars.\"",
    );
    say(&mut desk, "change the title What's next to Up next");
    let words = |p: &Project| -> Vec<String> {
        let titles = texts(p, TextPreset::Title).into_iter();
        titles.map(|item| words_of(item).to_string()).collect()
    };
    let mut titles = words(&desk.p);
    titles.sort();
    assert_eq!(titles, ["Next stop: Mars.", "Up next"]);
    // Both begin alike, so the answer shows where they differ.
    desk.keep("add_title text=Seven things I learned about the Moon today at=20");
    let done = desk.keep("change_text at=20 text=Seven things I learned about Mars yesterday");
    assert!(
        done.title.contains("Moon") && done.title.contains("Mars"),
        "{}",
        done.title
    );
}

#[test]
fn a_zoom_on_the_last_word_before_a_cut_can_be_seen() {
    let mut desk = desk();
    apply(&mut desk.p, json!({ "op": "split", "at": 3.6 }));
    say(&mut desk, "zoom in when I say Studio");
    let zooms = &desk.p.main().items[0].clip().unwrap().zooms;
    assert!(zooms.len() == 1 && zooms[0].duration > 0.99, "{zooms:?}");
    let mut desk = super::desk();
    desk.keep("punch_ins");
    assert_eq!(say(&mut desk, "less zoom").title, "Made the zooms softer");
}

#[test]
fn what_is_wrong_with_a_request_is_said() {
    let desk = desk();
    let scene = desk.scene(4.0, &[]);
    for (text, why, say) in [
        (
            "cut from 0:20 to 0:05",
            "0:20 comes after 0:05",
            Some("cut from 0:05 to 0:20"),
        ),
        ("speed up clip 40", "There is no clip 40", None),
        ("tanggalin mo yung video sa 1:30", "only 0:28 long", None),
        (
            "put eart.jpg on the left",
            "There is no eart.jpg here",
            Some("put earth.jpg on the left"),
        ),
        (
            "lagyan ng kanta.mp3",
            "There is only sunday-drive.mp3",
            None,
        ),
        (
            "zoom in when I say purple elephants",
            "Nobody says “purple elephants”",
            None,
        ),
        ("slow down the best moment", "Say which words", None),
        (
            "remove my eyebags",
            "Smoothing the skin",
            Some("smooth my skin"),
        ),
        (
            "change moon to Mars",
            "“moon” is not in the captions or titles",
            None,
        ),
        ("cut here", "Say how much goes", Some("cut 2 seconds here")),
    ] {
        assert!(understand(text, &scene).is_empty(), "{text}");
        let near = closest(text, &scene, 3);
        assert!(
            near.why.as_deref().is_some_and(|w| w.contains(why)),
            "{text}: {near:?}"
        );
        assert_eq!(
            near.say.first().map(String::as_str),
            say,
            "{text}: {near:?}"
        );
        // An agent can help with eyebags, and not with a file that is not there.
        let able = ["remove my eyebags", "cut here"].contains(&text);
        assert_eq!(near.mistake, !able, "{text}");
    }
    // Where the app has it, and what does it elsewhere.
    for (text, open) in [
        ("add a sticker", Open::Stickers),
        ("add a filter", Open::Filters),
        ("add a progress bar", Open::Meter),
        ("change the font", Open::Font),
        ("fade out at the end", Open::Fade),
        ("rotate the video", Open::Rotate),
    ] {
        assert_eq!(closest(text, &scene, 3).open, Some(open), "{text}");
    }
    assert_eq!(closest("undo", &scene, 3).command, Some(("undo", "undo")));
    assert_eq!(closest("redo", &scene, 3).command, Some(("redo", "redo")));
    // No guess takes something out.
    for text in [
        "tanggalin yung black sa simula",
        "filter out the dark shots",
        "remove the clip with the eclipse",
        "cut the part where he is half out of the picture",
    ] {
        let near = closest(text, &scene, 3);
        assert!(near.say.is_empty(), "{text}: {near:?}");
    }
}

#[test]
fn words_said_twice_are_offered_at_each_place() {
    let mut desk = desk();
    let steps = understand("zoom in when I say a line twice", &desk.scene(4.0, &[]));
    let found = places(&steps, &desk.scene(4.0, &[]));
    let times: Vec<u32> = found.iter().map(|(at, _)| *at as u32).collect();
    assert_eq!(times, [16, 12]);
    for (at, steps) in &found {
        let begins: f64 = steps[0].inputs["at"].parse().unwrap();
        assert!((begins - at).abs() < 0.2 && !steps[0].inputs.contains_key("phrase"));
    }
    // On one of them that one is meant, and once is no question.
    assert!(places(&steps, &desk.scene(12.8, &[])).is_empty());
    let once = understand("zoom in when I say long pauses", &desk.scene(4.0, &[]));
    assert!(places(&once, &desk.scene(4.0, &[])).is_empty());
    // Both, one after the other, are both of them.
    let cut = understand(
        "cut the part where I say a line twice",
        &desk.scene(4.0, &[]),
    );
    let both: Vec<Match> = places(&cut, &desk.scene(4.0, &[]))
        .into_iter()
        .flat_map(|(_, steps)| steps)
        .collect();
    let scene = desk.scene(4.0, &[]);
    let done = run_all(&both, &scene, &mut |_| {}, &Stop::default()).unwrap();
    desk.p = done.project;
    let error = desk.refuses("cut_phrase phrase=a line twice");
    assert!(error.contains("Nobody says"), "{error}");
}
