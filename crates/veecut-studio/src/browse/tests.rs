//! What people do in the galleries: click a card, drag it, change their mind.
use super::super::tests::Rig;
use super::*;
use crate::services::isolated;
use crate::testing;
use veecut_engine::project::{Asset, Clip};

/// The editor on three pictures of four seconds each.
fn rig() -> Rig {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    let ws = Workspace::init(&home.join("videos")).unwrap();
    let (dir, _) = ws
        .create_project("Galleries", VideoKind::default(), Canvas::vertical())
        .unwrap();
    let path = dir.join(PROJECT_FILE);
    let mut project = Project::load(&path).unwrap();
    for (i, colour) in [[200, 40, 40], [40, 200, 40], [40, 40, 200]]
        .iter()
        .enumerate()
    {
        let name = format!("{i}.png");
        image::RgbImage::from_pixel(90, 160, image::Rgb(*colour))
            .save(dir.join(&name))
            .unwrap();
        project.assets.push(Asset {
            id: name.clone(),
            path: name.clone().into(),
            kind: AssetKind::Image,
            role: AssetRole::Source,
            duration: 0.0,
            width: 90,
            height: 160,
            fps: 0.0,
            has_audio: false,
        });
        let clip = ItemBody::Clip(Clip::new(name, 0.0));
        let item = Item::new(format!("clip-{}", i + 1), i as f64 * 4.0, 4.0, clip);
        project.main_mut().items.push(item);
    }
    project.normalize();
    project.save(&path).unwrap();
    Rig::on(path)
}

fn open(rig: &mut Rig, tab: &str) {
    rig.click(tab, false);
    for _ in 0..3 {
        rig.frame(vec![]);
    }
}

/// What is not on the main track.
fn added(rig: &Rig) -> Vec<Item> {
    let tracks = rig.project().tracks.iter();
    let others = tracks.filter(|track| track.kind != TrackKind::Main);
    others.flat_map(|track| track.items.clone()).collect()
}

fn place(rig: &Rig, name: &str) -> egui::Pos2 {
    let part = testing::find(&rig.parts, name);
    part.unwrap_or_else(|| panic!("no {name}")).rect.center()
}

#[test]
fn a_click_adds_at_the_playhead_and_one_undo_takes_it_away() {
    if !isolated(
        module_path!(),
        "a_click_adds_at_the_playhead_and_one_undo_takes_it_away",
    ) {
        return;
    }
    let mut rig = rig();
    let empty = rig.project().clone();
    for (tab, card) in [
        ("Text", "Quote"),
        ("Effects", "VHS"),
        ("Stickers", "Laughing"),
    ] {
        rig.studio.seek(1.0);
        open(&mut rig, tab);
        if tab == "Text" {
            open(&mut rig, "Basic");
        }
        // Looking at a card changes nothing.
        let over = place(&rig, card);
        for _ in 0..4 {
            rig.pointer(over, None);
        }
        assert!(*rig.project() == empty, "hovering {card} changed the edit");

        rig.click(card, false);
        let [item] = &added(&rig)[..] else {
            panic!("{card} added {:?}", added(&rig));
        };
        assert_eq!((item.start, item.duration), (1.0, 3.0), "{card}");
        assert_eq!(rig.studio.selection, HashSet::from([item.id.clone()]));
        if tab == "Text" {
            // It is ready to type over.
            for _ in 0..3 {
                rig.frame(vec![]);
            }
            rig.frame(vec![egui::Event::Text("Hello".into())]);
            // Going on with something else keeps the words.
            rig.click("Text", false);
            rig.frame(vec![]);
            let ItemBody::Text(text) = &added(&rig)[0].body else {
                panic!("not a text");
            };
            assert_eq!(text.text, "Hello");
            rig.studio.undo(false);
        }
        rig.studio.undo(false);
        assert!(
            rig.project().tracks == empty.tracks,
            "{card} is still there"
        );
    }
}

#[test]
fn another_style_right_after_replaces_the_first_and_the_plus_adds() {
    if !isolated(
        module_path!(),
        "another_style_right_after_replaces_the_first_and_the_plus_adds",
    ) {
        return;
    }
    let mut rig = rig();
    rig.studio.seek(1.0);
    open(&mut rig, "Text");
    open(&mut rig, "Basic");
    rig.click("Label", false);
    rig.click("Quote", false);
    let items = added(&rig);
    assert_eq!(items.len(), 1);
    assert!(matches!(&items[0].body, ItemBody::Text(text) if text.preset == TextPreset::Quote));
    assert_eq!(items[0].start, 1.0, "where the first was asked for");
    // Changing their mind is one step too.
    rig.studio.undo(false);
    let items = added(&rig);
    assert!(matches!(&items[0].body, ItemBody::Text(text) if text.preset == TextPreset::Label));

    rig.studio.undo(false);
    rig.click("Label", false);
    let over = place(&rig, "Quote");
    rig.pointer(over, None);
    rig.pointer(over, None);
    rig.click("Add Quote", false);
    assert_eq!(added(&rig).len(), 2);
    // Several stickers are what people want of stickers.
    open(&mut rig, "Stickers");
    rig.click("Laughing", false);
    rig.click("Crying", false);
    assert_eq!(added(&rig).len(), 4);
}

#[test]
fn a_transition_goes_on_the_nearest_cut_on_every_cut_and_off_again() {
    if !isolated(
        module_path!(),
        "a_transition_goes_on_the_nearest_cut_on_every_cut_and_off_again",
    ) {
        return;
    }
    let mut rig = rig();
    rig.studio.seek(7.0);
    open(&mut rig, "Transitions");
    let on = |rig: &Rig| -> Vec<Option<TransitionKind>> {
        let clips = rig.project().main().items.iter().skip(1);
        let kinds = clips.map(|item| item.clip().unwrap().transition.as_ref());
        kinds.map(|transition| transition.map(|t| t.kind)).collect()
    };
    let fade = Some(TransitionKind::Crossfade);
    rig.click("Crossfade", false);
    assert_eq!(on(&rig), [None, fade]);
    // Still the same cut, although the edit now plays there.
    rig.click("Dip to black", false);
    assert!(on(&rig)[0].is_none() && on(&rig)[1] != fade);
    rig.click("Crossfade", false);

    // One drag of its length is one step.
    let short = rig.project().clone();
    let slider = place(&rig, "Length");
    for x in 0..4 {
        let to = slider + egui::vec2(x as f32 * 10.0, 0.0);
        rig.pointer(to, (x == 0).then_some(true));
    }
    rig.pointer(slider + egui::vec2(30.0, 0.0), Some(false));
    rig.frame(vec![]);
    assert!(*rig.project() != short, "the length did not change");
    rig.studio.undo(false);
    assert!(*rig.project() == short, "a drag took several steps");

    rig.click("On every cut", false);
    assert_eq!(on(&rig), [fade, fade]);
    rig.studio.undo(false);
    assert_eq!(on(&rig), [None, fade]);
    rig.click("None", false);
    assert_eq!(on(&rig), [None, None]);
}

#[test]
fn an_effect_goes_on_the_selected_clip_and_off_again() {
    if !isolated(
        module_path!(),
        "an_effect_goes_on_the_selected_clip_and_off_again",
    ) {
        return;
    }
    let mut rig = rig();
    rig.studio.selection = HashSet::from(["clip-2".to_owned()]);
    open(&mut rig, "Effects");
    rig.click("VHS", false);
    rig.click("Glow", false);
    let on = |rig: &Rig| -> Vec<Fx> {
        let effects = &rig.project().item("clip-2").unwrap().effects;
        effects.iter().map(|effect| effect.fx).collect()
    };
    assert_eq!(on(&rig), [Fx::Vhs, Fx::Glow]);
    rig.click("VHS", false);
    assert_eq!(on(&rig), [Fx::Glow]);
    assert!(added(&rig).is_empty());
    rig.click("Whole picture", false);
    rig.click("VHS", false);
    assert_eq!(added(&rig).len(), 1);
}

#[test]
fn an_effect_goes_on_the_selected_title_and_off_again() {
    let name = "an_effect_goes_on_the_selected_title_and_off_again";
    if !isolated(module_path!(), name) {
        return;
    }
    let mut rig = rig();
    rig.studio.seek(1.0);
    open(&mut rig, "Text");
    open(&mut rig, "Basic");
    // Neon comes with its glow.
    for (card, effects) in [("Title", 0), ("Neon", 1)] {
        if card == "Neon" {
            rig.click("Titles", false);
            rig.frame(vec![]);
        }
        rig.click(card, false);
        let [title] = &added(&rig)[..] else {
            panic!("{card} added {:?}", added(&rig));
        };
        assert_eq!(title.effects.len(), effects, "{card}");
        if card == "Neon" {
            break;
        }
        let steps = rig.studio.document.as_ref().unwrap().undo.len();
        open(&mut rig, "Effects");
        rig.click("Shake", false);
        rig.click("Glow", false);
        let [title] = &added(&rig)[..] else {
            panic!("one title, {:?}", added(&rig));
        };
        let on: Vec<Fx> = title.effects.iter().map(|effect| effect.fx).collect();
        assert_eq!(on, [Fx::Shake, Fx::Glow]);
        assert_eq!((title.start, title.duration), (1.0, 3.0));
        // Each effect is one step.
        let now = rig.studio.document.as_ref().unwrap().undo.len();
        assert_eq!(now, steps + 2);
        rig.studio.undo(false);
        rig.studio.undo(false);
        assert!(added(&rig)[0].effects.is_empty());
        open(&mut rig, "Text");
    }
    assert_eq!(rig.studio.notices.first_error(), None);
}

#[test]
fn a_new_title_begins_over_the_head_of_somebody_who_talks() {
    let name = "a_new_title_begins_over_the_head_of_somebody_who_talks";
    if !isolated(module_path!(), name) {
        return;
    }
    let mut rig = rig();
    let faces: Vec<_> = (0..8)
        .map(|n| json!({ "t": f64::from(n) * 0.5, "x": 0.35, "y": 0.35, "w": 0.3, "h": 0.12 }))
        .collect();
    let faces = Op::Set {
        path: "/faces".into(),
        value: json!({ "0.png": faces }),
    };
    assert!(rig.studio.apply(vec![faces]));
    open(&mut rig, "Text");
    open(&mut rig, "Basic");
    let mut height = |at: f64| {
        rig.studio.seek(at);
        rig.click("Title", false);
        let title = added(&rig).pop().expect("a title");
        let ItemBody::Text(text) = &title.body else {
            panic!("not a text");
        };
        let frame = veecut_engine::graphics::text_frame(text, &rig.project().canvas).unwrap();
        rig.studio.undo(false);
        frame.y + frame.h / 2.0
    };
    let (talking, nobody) = (height(0.5), height(9.0));
    assert!(talking < 0.35, "{talking}");
    assert!(nobody > 0.4, "{nobody}");
}

#[test]
fn a_card_let_go_over_the_picture_lands_there() {
    if !isolated(module_path!(), "a_card_let_go_over_the_picture_lands_there") {
        return;
    }
    let mut rig = rig();
    rig.studio.seek(2.0);
    open(&mut rig, "Stickers");
    let card = place(&rig, "Laughing");
    let picture = rig.studio.browse.picture.unwrap();
    let to = picture.lerp_inside(egui::vec2(0.3, 0.7));
    rig.pointer(card, Some(true));
    rig.pointer(card + egui::vec2(12.0, 0.0), None);
    rig.pointer(to, None);
    assert!(added(&rig).is_empty(), "nothing before letting go");
    rig.pointer(to, Some(false));
    let items = added(&rig);
    let frame = items[0].clip().unwrap().frame.unwrap();
    let center = (frame.x + frame.w / 2.0, frame.y + frame.h / 2.0);
    assert!(
        (center.0 - 0.3).abs() < 0.01 && (center.1 - 0.7).abs() < 0.01,
        "{center:?}"
    );
    assert_eq!(items[0].start, 2.0);

    // Let go anywhere else it is only put back.
    let card = place(&rig, "Crying");
    rig.pointer(card, Some(true));
    rig.pointer(card + egui::vec2(12.0, 0.0), None);
    rig.pointer(egui::pos2(700.0, 20.0), None);
    rig.pointer(egui::pos2(700.0, 20.0), Some(false));
    assert_eq!(added(&rig).len(), 1);
}

/// Drags the card called `name` to `at` seconds in the row of `track`, with `meanwhile` between
/// taking it and letting it go.
fn drag(rig: &mut Rig, name: &str, at: f64, track: usize, meanwhile: impl FnOnce(&mut Studio)) {
    let card = place(rig, name);
    rig.pointer(card, Some(true));
    rig.pointer(card + egui::vec2(12.0, 0.0), None);
    meanwhile(&mut rig.studio);
    rig.frame(vec![]);
    let to = egui::pos2(
        rig.studio.timeline.x_at(at).unwrap(),
        rig.studio.timeline.row_span(track).unwrap().center(),
    );
    rig.pointer(to, None);
    rig.pointer(to, Some(false));
    rig.frame(vec![]);
}

#[test]
fn a_card_let_go_where_there_is_no_room_gets_a_track() {
    let name = "a_card_let_go_where_there_is_no_room_gets_a_track";
    if !isolated(module_path!(), name) {
        return;
    }
    let mut rig = rig();
    rig.studio.seek(1.0);
    open(&mut rig, "Text");
    open(&mut rig, "Basic");
    rig.click("Title", false);
    rig.frame(vec![]);
    let title = added(&rig).pop().unwrap();
    for (tab, card) in [("Text", "Quote"), ("Stickers", "Laughing")] {
        open(&mut rig, tab);
        let before = rig.project().clone();
        let (track, _) = before.find(&title.id).unwrap();
        // The second sticker has no room either: it is over the first one.
        for times in 1..=2 {
            let count = added(&rig).len();
            drag(&mut rig, card, 2.0, track, |_| {});
            assert_eq!(added(&rig).len(), count + 1, "{card} {times}");
        }
        rig.studio.undo(false);
        rig.studio.undo(false);
        assert_eq!(rig.project().tracks, before.tracks, "each is one step");
    }
}

#[test]
fn a_sound_let_go_after_somebody_else_saved_leaves_their_edit() {
    let name = "a_sound_let_go_after_somebody_else_saved_leaves_their_edit";
    if !isolated(module_path!(), name) {
        return;
    }
    let mut rig = rig();
    open(&mut rig, "Audio");
    open(&mut rig, "Sounds");
    let start = Instant::now();
    while !rig.sees("Pop") {
        assert!(start.elapsed() < Duration::from_secs(30), "no sounds");
        rig.frame(vec![]);
    }
    drag(&mut rig, "Pop", 2.0, 0, |studio| {
        let mut theirs = studio.document.as_ref().unwrap().project.clone();
        theirs.name = "Theirs".into();
        let path = studio.document.as_ref().unwrap().path.clone();
        theirs.save(&path).unwrap();
        studio.reload_external(true).unwrap();
    });
    assert_eq!(rig.project().name, "Theirs");
    let [sound] = &added(&rig)[..] else {
        panic!("one sound, {:?}", added(&rig));
    };
    assert!((sound.start - 2.0).abs() < 0.2, "{}", sound.start);
}

#[test]
fn another_file_under_the_same_id_is_read_anew() {
    let name = "another_file_under_the_same_id_is_read_anew";
    if !testing::with_ffmpeg(module_path!(), name, &[]) {
        return;
    }
    let mut rig = rig();
    let dir = rig.studio.document.as_ref().unwrap().dir().to_owned();
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 8_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    for (name, loud) in [("wrong.wav", 20_000), ("right.wav", 200)] {
        let mut wav = hound::WavWriter::create(dir.join(name), spec).unwrap();
        for n in 0..16_000 {
            wav.write_sample(if n % 20 < 10 { loud } else { -loud })
                .unwrap();
        }
        wav.finalize().unwrap();
    }
    let add = |name: &str| {
        let asset = Asset {
            id: "song".into(),
            path: name.into(),
            kind: AssetKind::Audio,
            role: AssetRole::Voice,
            duration: 2.0,
            width: 0,
            height: 0,
            fps: 0.0,
            has_audio: true,
        };
        let asset = Op::Set {
            path: "/assets/-".into(),
            value: json!(asset),
        };
        vec![asset, add_clip("song".into(), 0.0)]
    };
    let peak = |rig: &mut Rig| {
        let start = Instant::now();
        loop {
            if let Some(wave) = rig.studio.waveforms.get("song") {
                return wave.iter().fold(0.0, |peak: f32, value| peak.max(*value));
            }
            assert!(start.elapsed() < Duration::from_secs(30), "no waveform");
            rig.frame(vec![]);
        }
    };
    assert!(rig.studio.apply(add("wrong.wav")));
    assert!(peak(&mut rig) > 0.5);
    rig.studio.undo(false);
    assert!(rig.studio.apply(add("right.wav")));
    assert!(peak(&mut rig) < 0.1, "the first file's waveform");
    // Going back and forth reads it each time.
    rig.studio.undo(false);
    rig.studio.undo(true);
    assert!(peak(&mut rig) < 0.1);
}

#[test]
fn another_shape_keeps_the_background() {
    if !isolated(module_path!(), "another_shape_keeps_the_background") {
        return;
    }
    let mut rig = rig();
    let blur = json!(Backdrop::Blur { amount: 0.5 });
    assert!(rig.studio.apply(vec![Op::Set {
        path: "/canvas/backdrop".into(),
        value: blur,
    }]));
    let before = rig.project().canvas.clone();
    rig.click("Ratio", false);
    rig.frame(vec![]);
    rig.frame(vec![]);
    // The menu can lie over the timeline.
    let square = testing::find(&rig.parts, "Square").unwrap().rect.center();
    rig.pointer(square, Some(true));
    rig.pointer(square, Some(false));
    let start = std::time::Instant::now();
    while rig.project().canvas.width != rig.project().canvas.height {
        assert!(start.elapsed().as_secs() < 60, "{:?}", rig.project().canvas);
        rig.frame(vec![]);
    }
    let now = &rig.project().canvas;
    assert_eq!((now.width, now.height), (1080, 1080));
    assert_eq!(now.backdrop, before.backdrop);
}

#[test]
fn a_narrow_card_reaches_its_last_kind_by_the_arrow() {
    if !isolated(
        module_path!(),
        "a_narrow_card_reaches_its_last_kind_by_the_arrow",
    ) {
        return;
    }
    let mut rig = rig();
    rig.size = egui::vec2(960.0, 640.0);
    open(&mut rig, "Stickers");
    for _ in 0..8 {
        if !rig.sees("More kinds") {
            break;
        }
        rig.click("More kinds", false);
        for _ in 0..30 {
            rig.frame(vec![]);
        }
    }
    rig.click("Mine", false);
    for _ in 0..30 {
        rig.frame(vec![]);
    }
    assert!(rig.sees("Add a picture"));
    assert!(rig.sees("Back") && !rig.sees("More kinds"));
}

#[test]
fn a_title_and_what_is_typed_in_it_leave_the_captions_alone() {
    if !isolated(
        module_path!(),
        "a_title_and_what_is_typed_in_it_leave_the_captions_alone",
    ) {
        return;
    }
    let mut rig = rig();
    // Captions where a title goes by itself.
    let mut changes = vec![Op::Set {
        path: "/captions/position".into(),
        value: json!(0.4),
    }];
    for page in 0..4 {
        let words = vec![Word {
            text: "geomagnetic storms".into(),
            start: 0.0,
            end: 3.0,
            emphasis: false,
        }];
        let body = ItemBody::Caption(Caption { words });
        let start = f64::from(page) * 3.0;
        changes.push(Op::AddItem {
            track: "captions".into(),
            item: Item::new(format!("page-{page}"), start, 3.0, body),
        });
    }
    assert!(rig.studio.apply(changes));
    let mut graphics = veecut_engine::graphics::Graphics::new();
    let captions = graphics.caption_placements(rig.project());
    let title = |rig: &Rig| {
        let texts = added(rig).into_iter();
        let mut texts = texts.filter(|item| matches!(item.body, ItemBody::Text(_)));
        texts.next().expect("a title")
    };

    rig.studio.seek(4.0);
    open(&mut rig, "Text");
    open(&mut rig, "Basic");
    rig.click("Title", false);
    for _ in 0..3 {
        rig.frame(vec![]);
    }
    assert_eq!(graphics.caption_placements(rig.project()), captions);
    // Many more words need another place, and find it while they are typed.
    let long = "Why nobody ever tells you what the sun does to your phone at night";
    rig.frame(vec![egui::Event::Text(long.into())]);
    rig.frame(vec![]);
    let draft = rig.studio.picture.draft(rig.project());
    let mut shown = rig.project().clone();
    ops::apply_all(&mut shown, &draft).unwrap();
    assert_eq!(graphics.caption_placements(&shown), captions);
    rig.click("Done", false);
    rig.frame(vec![]);
    assert!(*rig.project() == shown, "it stays where it was seen");
    let ItemBody::Text(text) = title(&rig).body else {
        unreachable!()
    };
    assert_eq!(text.text, long);

    // Once somebody moved it, it is theirs, and the captions make room.
    let id = title(&rig).id;
    let to = Point::new(0.5, 0.4);
    let moved = Op::Patch {
        item: id.clone(),
        patch: json!({ "position": to }),
    };
    assert!(rig.studio.apply(vec![moved]));
    let typed = Op::Patch {
        item: id,
        patch: json!({ "text": "Short" }),
    };
    assert!(rig.studio.apply(vec![typed]));
    let ItemBody::Text(text) = title(&rig).body else {
        unreachable!()
    };
    assert_eq!(text.position, Some(to));
    assert_ne!(graphics.caption_placements(rig.project()), captions);
}
