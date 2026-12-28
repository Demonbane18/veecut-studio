//! The box as somebody uses it: words in, a result with a way back out, with no agent, with one
//! that is a script, and in the smallest window.
use std::os::unix::fs::PermissionsExt as _;

use super::super::{tests::Rig, *};
use super::Says;
use crate::{
    icons::Icon,
    notes::{State, Step},
    services::isolated,
    testing::{find, key},
};

/// Twenty seconds of a picture, with captions.
fn edit() -> Rig {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    let ws = Workspace::init(&home.join("videos")).unwrap();
    let kind = VideoKind::TalkingHeadShort;
    let (dir, mut project) = ws
        .create_project("Words", kind, Canvas::vertical())
        .unwrap();
    project.assets.push(Asset {
        id: "talk".into(),
        path: "talk.png".into(),
        kind: AssetKind::Image,
        role: AssetRole::Source,
        duration: 0.0,
        width: 90,
        height: 160,
        fps: 0.0,
        has_audio: false,
    });
    image::RgbaImage::from_pixel(90, 160, image::Rgba([40, 60, 90, 255]))
        .save(dir.join("talk.png"))
        .unwrap();
    for (n, start) in [0.0, 10.0].into_iter().enumerate() {
        let clip = ItemBody::Clip(Clip::new("talk", 0.0));
        let item = Item::new(format!("clip-{n}"), start, 10.0, clip);
        project.main_mut().items.push(item);
    }
    let captions = project.track_of_kind(TrackKind::Captions).unwrap();
    for n in 0..10 {
        let words = vec![Word {
            text: format!("word{n}"),
            start: 0.0,
            end: 1.0,
            emphasis: false,
        }];
        let page = ItemBody::Caption(Caption { words });
        let item = Item::new(format!("page-{n}"), 2.0 * f64::from(n), 2.0, page);
        project.tracks[captions].items.push(item);
    }
    project.save(&dir.join(PROJECT_FILE)).unwrap();
    Rig::on(dir.join(PROJECT_FILE))
}

/// Runs frames until `done`.
fn until(rig: &mut Rig, what: &str, done: impl Fn(&Studio) -> bool) {
    let start = Instant::now();
    while !done(&rig.studio) {
        assert!(start.elapsed() < Duration::from_secs(20), "never: {what}");
        rig.frame(vec![]);
    }
    for _ in 0..2 {
        rig.frame(vec![]);
    }
}

fn write(rig: &mut Rig, words: &str) {
    let ctx = rig.ctx.clone();
    rig.studio.open_ask(&ctx);
    rig.frame(vec![]);
    rig.frame(vec![egui::Event::Text(words.into())]);
    assert_eq!(rig.studio.services.prompt, words);
    // What they mean is asked in the next one. Until then the last answer still counts.
    rig.frame(vec![]);
}

/// Types `words`, presses Enter and waits for what comes of it.
fn ask(rig: &mut Rig, words: &str) {
    write(rig, words);
    rig.key(egui::Key::Enter);
    until(rig, words, |studio| {
        !studio.ask.sending
            && studio.ask.run.is_none()
            && !studio.services.agent_busy
            && studio.notes.waiting().next().is_none()
    });
}

fn title(rig: &Rig) -> String {
    match &rig.studio.ask.says {
        Some(Says::Did(change)) => change.title.clone(),
        Some(Says::Failed(_)) => "failed".into(),
        Some(_) => "a question".into(),
        None => String::new(),
    }
}

fn steps(rig: &Rig) -> usize {
    rig.studio.document.as_ref().unwrap().undo.len()
}

fn shape(rig: &Rig) -> String {
    rig.project().canvas.aspect_name()
}

#[test]
fn a_free_request_is_one_step_and_undo_gives_the_words_back() {
    let name = "a_free_request_is_one_step_and_undo_gives_the_words_back";
    if !isolated(module_path!(), name) {
        return;
    }
    let mut rig = edit();
    let original = rig.project().clone();
    ask(&mut rig, "make it square and bigger captions");
    assert_eq!((shape(&rig).as_str(), steps(&rig)), ("1:1", 1));
    assert!(rig.project().captions.size > original.captions.size);
    let both = "Now square, made the captions bigger";
    assert_eq!(title(&rig), both);
    assert!(rig.studio.services.prompt.is_empty() && !rig.studio.ask.is_open());
    assert!(!rig.studio.services.agent_busy, "no agent took part");

    rig.click("Undo", false);
    rig.frame(vec![]);
    let words = "make it square and bigger captions";
    assert_eq!(*rig.project(), original);
    assert_eq!(rig.studio.services.prompt, words);
    assert_eq!((steps(&rig), title(&rig).as_str()), (0, ""));

    // Redo brings it back, the same as the first time.
    let redo = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
    rig.frame(vec![key(egui::Key::Z, redo)]);
    rig.frame(vec![]);
    assert_eq!((shape(&rig).as_str(), steps(&rig)), ("1:1", 1));
    assert!(rig.studio.services.prompt.is_empty() && title(&rig) == both);
    // And the timeline's own Undo is the same as the one beside the result.
    rig.frame(vec![key(egui::Key::Z, egui::Modifiers::COMMAND)]);
    assert_eq!(rig.studio.services.prompt, words);
    assert_eq!(rig.studio.notes.rows[0].state, State::Undone);
}

#[test]
fn requests_wait_in_line_and_each_is_its_own_step() {
    let name = "requests_wait_in_line_and_each_is_its_own_step";
    if !isolated(module_path!(), name) {
        return;
    }
    let mut rig = edit();
    for words in ["make it square", "bigger captions"] {
        write(&mut rig, words);
        rig.key(egui::Key::Enter);
        until(&mut rig, "sent", |studio| studio.services.prompt.is_empty());
    }
    until(&mut rig, "both", |studio| {
        studio.ask.run.is_none() && studio.notes.waiting().next().is_none()
    });
    let done: Vec<_> = rig
        .studio
        .notes
        .rows
        .iter()
        .map(|note| note.state)
        .collect();
    assert_eq!(done, [State::Done, State::Done]);
    assert_eq!((shape(&rig).as_str(), steps(&rig)), ("1:1", 2));
    rig.studio.undo(false);
    assert_eq!(rig.studio.services.prompt, "bigger captions");
    assert_eq!((shape(&rig).as_str(), steps(&rig)), ("1:1", 1));
}

#[test]
fn going_back_past_later_edits_asks_with_their_number() {
    let name = "going_back_past_later_edits_asks_with_their_number";
    if !isolated(module_path!(), name) {
        return;
    }
    let mut rig = edit();
    let original = rig.project().clone();
    ask(&mut rig, "make it square");
    for background in ["#112233", "#445566"] {
        rig.studio.apply(vec![Op::Set {
            path: "/canvas/background".into(),
            value: json!(background),
        }]);
    }
    rig.frame(vec![]);
    let edited = rig.project().clone();
    rig.click("Undo", false);
    rig.frame(vec![]);
    let asks = "You've edited since. Going back also takes back 2 later edits.";
    assert!(rig.sees(asks) || rig.sees("You've edited since"));
    assert_eq!(*rig.project(), edited, "nothing went before the answer");
    rig.click("Keep them", false);
    rig.frame(vec![]);
    assert_eq!((*rig.project() == edited, title(&rig).as_str()), (true, ""));

    let id = rig.studio.notes.rows[0].id;
    rig.studio.note_action(notes::Action::Undo(id));
    rig.frame(vec![]);
    rig.frame(vec![]);
    rig.click("Go back", false);
    rig.frame(vec![]);
    assert_eq!(*rig.project(), original);
    assert_eq!(rig.studio.services.prompt, "make it square");
    // Going back is a step too, for whoever changes their mind.
    rig.studio.undo(false);
    assert_eq!(*rig.project(), edited);
}

#[test]
fn without_an_agent_the_box_says_so_only_when_it_needs_one() {
    let name = "without_an_agent_the_box_says_so_only_when_it_needs_one";
    if !isolated(module_path!(), name) {
        return;
    }
    let mut rig = edit();
    let words = "make the middle part funnier";
    let says = "This one needs an AI agent";
    let ctx = rig.ctx.clone();
    rig.studio.open_ask(&ctx);
    until(&mut rig, "next steps", |studio| studio.ask.mind.ready());
    let agent = |rig: &Rig| rig.parts.iter().any(|part| part.name.contains("agent"));
    assert!(!agent(&rig), "nobody asked");
    ask(&mut rig, words);
    assert!(rig.sees(says) && rig.sees("Connect an agent"));
    assert!(rig.studio.notes.rows.is_empty() && steps(&rig) == 0);
    assert_eq!(rig.studio.services.prompt, words, "the words are not lost");
    rig.frame(vec![egui::Event::Text("!".into())]);
    rig.frame(vec![]);
    assert!(!rig.sees(says));
    // Nothing is refused before it is sent, however long the typing takes.
    for begun in [words, "make the cap", "add an end ca", "funnier"] {
        rig.studio.services.prompt.clear();
        write(&mut rig, begun);
        until(&mut rig, begun, |studio| studio.ask.mind.settled());
        assert!(rig.studio.ask.says.is_none() && !agent(&rig), "{begun}");
    }
    rig.studio.services.prompt.clear();
    ask(&mut rig, words);
    rig.click("Connect an agent", false);
    rig.frame(vec![]);
    assert!(rig.studio.services.window_open(), "the row can be pressed");
    rig.key(egui::Key::Escape);
    until(&mut rig, "the window closes", |studio| {
        !studio.services.window_open()
    });
    // Half of it is something VeeCut does.
    rig.studio.services.prompt.clear();
    ask(&mut rig, "make it square and make the middle part funnier");
    rig.click("Do that part", false);
    until(&mut rig, "the part", |studio| studio.ask.run.is_none());
    assert_eq!((shape(&rig).as_str(), steps(&rig)), ("1:1", 1));
}

#[test]
fn words_it_does_not_know_get_the_closest_it_has() {
    let name = "words_it_does_not_know_get_the_closest_it_has";
    if !isolated(module_path!(), name) {
        return;
    }
    let mut rig = edit();
    write(&mut rig, "cut the middle");
    until(&mut rig, "the closest", |studio| studio.ask.mind.settled());
    let instead = note_flow::in_words(&rig.studio.ask.mind.answer.near.say[0]);
    assert!(rig.sees(&instead), "{instead}");
    rig.key(egui::Key::Enter);
    until(&mut rig, "the row", |studio| {
        matches!(studio.ask.says, Some(Says::NeedsAgent))
    });
    assert!(rig.sees("Connect an agent"));
    let before = rig.project().duration();
    // One press does it, and the words it stood for are done with.
    rig.click(&instead, false);
    until(&mut rig, "the cut", |studio| {
        studio.ask.run.is_none() && studio.ask.says.is_some()
    });
    assert_eq!(steps(&rig), 1, "{}", title(&rig));
    assert!(rig.project().duration() < before - 4.0);
    assert!(rig.studio.services.prompt.is_empty());
}

/// Sends `words` when nobody but VeeCut is there, and what the box says then.
fn alone(rig: &mut Rig, words: &str) {
    rig.studio.services.prompt.clear();
    ask(rig, words);
    rig.frame(vec![]);
    rig.frame(vec![]);
}

#[test]
fn words_for_a_button_do_what_the_button_does() {
    let name = "words_for_a_button_do_what_the_button_does";
    if !isolated(module_path!(), name) {
        return;
    }
    let mut rig = edit();
    alone(&mut rig, "make it square");
    alone(&mut rig, "undo");
    assert_eq!((shape(&rig).as_str(), steps(&rig)), ("9:16", 0));
    alone(&mut rig, "redo");
    assert_eq!((shape(&rig).as_str(), steps(&rig)), ("1:1", 1));

    rig.studio.seek(4.0);
    alone(&mut rig, "split the clip here");
    assert_eq!(rig.project().main().items.len(), 3);
    assert_eq!((title(&rig).as_str(), steps(&rig)), ("Split at 0:04", 2));
    assert!(rig.studio.services.prompt.is_empty(), "the words are done");
    rig.click("Undo", false);
    rig.frame(vec![]);
    assert_eq!(rig.project().main().items.len(), 2);
    alone(&mut rig, "duplicate this clip");
    assert_eq!(rig.project().main().items.len(), 3);

    alone(&mut rig, "remove the caption box");
    assert_eq!(title(&rig), "The captions have no box");
    let boxed = Op::Set {
        path: "/captions/boxed".into(),
        value: json!(true),
    };
    assert!(rig.studio.apply(vec![boxed]));
    alone(&mut rig, "remove the caption box");
    assert!(!rig.project().captions.boxed);

    // What comes after a request waits for it, and stays away when it fails.
    alone(&mut rig, "make it vertical and export it");
    until(&mut rig, "Export", |studio| studio.export.open);
    assert_eq!(shape(&rig), "9:16");
    rig.key(egui::Key::Escape);
    rig.frame(vec![]);
    alone(&mut rig, "make it vertical and export it");
    for _ in 0..5 {
        rig.frame(vec![]);
    }
    assert!(rig.studio.ask.then.is_none());
}

#[test]
fn what_has_to_be_picked_opens_where_it_is_picked() {
    let name = "what_has_to_be_picked_opens_where_it_is_picked";
    if !isolated(module_path!(), name) {
        return;
    }
    let mut rig = edit();
    for (words, tab) in [
        ("add a sticker", Tab::Stickers),
        ("add a filter", Tab::Looks),
        ("change the caption style", Tab::Captions),
        ("add a progress bar", Tab::Text),
    ] {
        rig.studio.browse.tab = Tab::Media;
        alone(&mut rig, words);
        assert!(rig.studio.browse.tab == tab, "{words}: {}", title(&rig));
        assert!(rig.studio.services.prompt.is_empty(), "{words}");
        assert_eq!(steps(&rig), 0, "{words}");
    }
    assert!(rig.sees("Meter"));
}

#[test]
fn words_with_a_mistake_in_them_get_no_agent_and_a_way_to_say_it() {
    let name = "words_with_a_mistake_in_them_get_no_agent_and_a_way_to_say_it";
    if !isolated(module_path!(), name) {
        return;
    }
    let mut rig = edit();
    alone(&mut rig, "add the music nothere.mp3");
    assert!(rig.sees("There is no nothere.mp3 here. Add the file first."));
    assert!(!rig.sees("Connect an agent"));
    alone(&mut rig, "slow down the best moment");
    let like = rig.studio.ask.mind.answer.near.like.clone().unwrap();
    rig.click(&like, false);
    rig.frame(vec![]);
    assert_eq!(rig.studio.services.prompt, like, "to change and send");
    assert_eq!(steps(&rig), 0);
}

#[test]
fn somebody_who_wants_it_better_gets_three_ways() {
    let name = "somebody_who_wants_it_better_gets_three_ways";
    if !isolated(module_path!(), name) {
        return;
    }
    let mut rig = edit();
    until(&mut rig, "next steps", |studio| studio.ask.mind.ready());
    for words in ["make it more engaging", "gandahan mo pa"] {
        alone(&mut rig, words);
        assert!(rig.sees("Try one of these:"), "{words}");
        assert_eq!(rig.studio.services.prompt, words, "until one is taken");
    }
    let first = rig.studio.ask.mind.suggestions(None)[0].text.clone();
    let chip = find(&rig.parts, &first).unwrap().rect;
    let agent = find(&rig.parts, "Connect an agent").unwrap().rect;
    assert!(chip.right() < agent.left(), "the way to an agent is last");
    rig.click(&first, false);
    until(&mut rig, "the step", |studio| {
        studio.ask.run.is_none() && !matches!(studio.ask.says, Some(Says::Ideas))
    });
    assert_eq!(steps(&rig), 1, "{first}");
    assert!(rig.studio.services.prompt.is_empty());
}

#[test]
fn words_that_are_said_twice_are_asked_about() {
    let name = "words_that_are_said_twice_are_asked_about";
    if !isolated(module_path!(), name) {
        return;
    }
    let mut rig = edit();
    let zoom = |at: f64| (at, vec![step("punch_ins", "at", &at.to_string())]);
    let words = "zoom in when I say gold";
    write(&mut rig, words);
    until(&mut rig, "read", |studio| studio.ask.mind.settled());
    rig.studio.ask.says = Some(Says::Which(vec![zoom(12.0), zoom(4.0)]));
    rig.frame(vec![]);
    rig.frame(vec![]);
    let left = |name| find(&rig.parts, name).unwrap().rect.left();
    assert!(left("0:04") < left("0:12") && left("0:12") < left("Both"));
    assert_eq!(rig.studio.services.prompt, words);
    rig.click("Both", false);
    until(&mut rig, "both", |studio| studio.ask.run.is_none());
    assert_eq!(steps(&rig), 1, "{}", title(&rig));
    let clips = rig.project().main().items.iter().filter_map(Item::clip);
    assert_eq!(clips.filter(|clip| !clip.zooms.is_empty()).count(), 2);
    assert!(rig.studio.services.prompt.is_empty());
}

#[test]
fn a_no_of_veecut_gives_the_words_back_and_goes_when_they_change() {
    let name = "a_no_of_veecut_gives_the_words_back_and_goes_when_they_change";
    if !isolated(module_path!(), name) {
        return;
    }
    let mut rig = edit();
    let words = "add music from nowhere.mp3";
    write(&mut rig, words);
    until(&mut rig, "read", |studio| studio.ask.mind.settled());
    let step = step("add_music", "file", "nowhere.mp3");
    let ctx = rig.ctx.clone();
    rig.studio.send_here(vec![step], &ctx);
    until(&mut rig, "the answer", |studio| {
        studio.ask.run.is_none() && studio.ask.says.is_some()
    });
    assert_eq!(title(&rig), "failed");
    assert!(!rig.sees("That didn't work"), "the reason is the answer");
    assert_eq!(rig.studio.services.prompt, words);
    write_more(&mut rig, "!");
    assert!(rig.studio.ask.says.is_none());
}

fn step(action: &str, name: &str, value: &str) -> Step {
    Step {
        action: action.into(),
        inputs: [(name.to_owned(), value.to_owned())].into(),
        text: String::new(),
    }
}

fn write_more(rig: &mut Rig, words: &str) {
    let ctx = rig.ctx.clone();
    rig.studio.open_ask(&ctx);
    rig.frame(vec![]);
    rig.frame(vec![egui::Event::Text(words.into())]);
    rig.frame(vec![]);
}

#[test]
fn a_title_nobody_gave_words_is_typed_right_away() {
    let name = "a_title_nobody_gave_words_is_typed_right_away";
    if !isolated(module_path!(), name) {
        return;
    }
    let mut rig = edit();
    ask(&mut rig, "add a title");
    assert_eq!(steps(&rig), 1, "{}", title(&rig));
    for _ in 0..3 {
        rig.frame(vec![]);
    }
    rig.frame(vec![egui::Event::Text("Day 1".into())]);
    rig.frame(vec![]);
    rig.click("Done", false);
    rig.frame(vec![]);
    let titles = rig.project().tracks.iter().flat_map(|track| &track.items);
    let mut titles = titles.filter_map(|item| match &item.body {
        ItemBody::Text(text) => Some(text.text.as_str()),
        _ => None,
    });
    assert_eq!((titles.next(), titles.next()), (Some("Day 1"), None));
}

/// Connects a script in place of Claude Code, which puts each of `edits` in the project's place, a
/// moment apart, and then says `last`.
fn agent(rig: &mut Rig, edits: &[Project], last: &str) {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    let file = rig.studio.document.as_ref().unwrap().path.clone();
    let mut script = String::from(
        "#!/bin/sh\ncase \"$*\" in\n\"auth status\"*) echo '{\"loggedIn\":true}'; exit 0 ;;\n\
         *stream-json*) ;;\n*) exit 1 ;;\nesac\n\
         echo '{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"s1\"}'\n",
    );
    for (n, edit) in edits.iter().enumerate() {
        let step = home.join(format!("step-{n}.json"));
        edit.save(&step).unwrap();
        script.push_str(&format!(
            "/bin/sleep 0.7\n/bin/cp '{}' '{}.new'\n/bin/mv '{1}.new' '{1}'\n",
            step.display(),
            file.display()
        ));
    }
    script.push_str("/bin/sleep 0.7\n");
    script.push_str(last);
    let program = home.join("programs/claude");
    std::fs::write(&program, script).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(
        home.join("config.toml"),
        "[skills]\nauto_sync_hours = 0\n[agent]\nconnected = [\"claude\"]\ndefault = \"claude\"\n",
    )
    .unwrap();
}

const SAID: &str = "echo '{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\
    \"result\":\"Done\",\"total_cost_usd\":0.02}'\n";

/// Two edits an agent saves one after the other: the first wider captions, then a square video.
fn two_saves(rig: &Rig) -> [Project; 2] {
    let mut first = rig.project().clone();
    first.captions.size *= 1.5;
    let mut second = first.clone();
    second.canvas = Canvas::square();
    [first, second]
}

#[test]
fn everything_an_agent_saves_for_one_request_is_one_step() {
    let name = "everything_an_agent_saves_for_one_request_is_one_step";
    if !isolated(module_path!(), name) {
        return;
    }
    let rig = edit();
    let (original, saves) = (rig.project().clone(), two_saves(&rig));
    let path = rig.studio.document.as_ref().unwrap().path.clone();
    let mut rig = rig;
    agent(&mut rig, &saves, SAID);
    let mut rig = Rig::on(path);
    let words = "make it feel alive";
    write(&mut rig, words);
    rig.key(egui::Key::Enter);
    until(&mut rig, "started", |studio| studio.services.agent_busy);
    let working = |rig: &Rig| {
        let mut names = rig.parts.iter().map(|part| part.name.as_str());
        names.any(|name| name.starts_with("Claude is working") || name.starts_with("Starting"))
    };
    assert!(working(&rig) && rig.sees("Stop"));
    until(&mut rig, "done", |studio| !studio.services.agent_busy);
    assert_eq!((shape(&rig).as_str(), steps(&rig)), ("1:1", 1));
    let (says, cost) = (title(&rig), rig.studio.notes.rows[0].cost);
    assert_eq!((says.as_str(), cost), ("Now square", Some(0.02)));
    rig.click("Undo", false);
    assert_eq!(*rig.project(), original);
    assert_eq!(rig.studio.services.prompt, words);
}

#[test]
fn a_free_hand_is_the_persons_to_turn_on_and_a_picked_skill_brings_suggestions() {
    let name = "a_free_hand_is_the_persons_to_turn_on_and_a_picked_skill_brings_suggestions";
    if !isolated(module_path!(), name) {
        return;
    }
    let mut rig = edit();
    let path = rig.studio.document.as_ref().unwrap().path.clone();
    agent(&mut rig, &[], SAID);
    // A skill of the person's own, and the list of others.
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    let skill = home.join("videos/.agents/skills/minecraft-animation");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(
        skill.join("SKILL.md"),
        "---\nname: minecraft-animation\ndescription: Blocky stories\n---\n",
    )
    .unwrap();
    let entry = |repo: &str, description: &str, security: &str| {
        serde_json::json!({
            "repo": repo, "url": "", "stars": 5, "description": description,
            "security": security, "categories": [], "tested": false,
        })
    };
    let catalog = serde_json::json!({
        "source_commit": "x", "fetched_at": "2026-12-28T00:00:00Z", "categories": [],
        "entries": [
            entry("one/block-worlds", "Minecraft shorts in three.js", "SAFE"),
            entry("two/shady", "Minecraft too", "CAUTION"),
            entry("three/podcasts", "Podcast cutter", "SAFE"),
        ],
    });
    std::fs::write(home.join("catalog.json"), catalog.to_string()).unwrap();
    let mut rig = Rig::on(path);
    until(&mut rig, "the list", |studio| {
        studio
            .services
            .goes_with("use the minecraft-animation skill")
            .is_some()
    });

    write(&mut rig, "make it feel alive");
    assert!(!rig.sees("one/block-worlds"));
    if cfg!(target_os = "macos") {
        let on = || {
            let config = veecut_engine::config::Config::load().unwrap();
            config.agent.free_hand
        };
        assert!(!on());
        // The menu under the agent's name in the box. The top bar has a button of that name too.
        rig.studio.ask.who = true;
        rig.frame(vec![]);
        rig.click("Free hand", false);
        assert!(on());
        rig.studio.ask.who = false;
    }
    rig.studio.services.prompt.clear();
    write(
        &mut rig,
        "Use the minecraft-animation skill: build a castle",
    );
    rig.frame(vec![]);
    assert!(rig.sees("one/block-worlds"));
    assert!(!rig.sees("two/shady") && !rig.sees("three/podcasts"));
    // It is only shown, never added.
    rig.click("one/block-worlds", false);
    assert!(rig.studio.services.skills_open());
}

#[test]
fn an_agent_that_gives_up_says_why_in_its_own_words() {
    let name = "an_agent_that_gives_up_says_why_in_its_own_words";
    if !isolated(module_path!(), name) {
        return;
    }
    let mut rig = edit();
    let path = rig.studio.document.as_ref().unwrap().path.clone();
    for (last, says) in [
        (
            "echo 'Error: usage limit reached' >&2\necho '    at run (cli.js:1)' >&2\nexit 1\n",
            "Usage limit reached",
        ),
        ("exit 1\n", "Claude stopped. Nothing changed."),
    ] {
        agent(&mut rig, &[], last);
        rig = Rig::on(path.clone());
        ask(&mut rig, "make it feel alive");
        assert_eq!(title(&rig), "failed");
        rig.frame(vec![]);
        assert!(rig.sees("That didn't work") && rig.sees(says), "{says}");
    }
}

#[test]
fn an_answer_to_half_of_a_request_stands_with_the_result() {
    let name = "an_answer_to_half_of_a_request_stands_with_the_result";
    if !isolated(module_path!(), name) {
        return;
    }
    let mut rig = edit();
    ask(&mut rig, "make it square");
    let notes = rig.studio.to_check();
    ask(&mut rig, "make it square and bigger captions");
    let Some(Says::Did(change)) = &rig.studio.ask.says else {
        panic!("{}", title(&rig));
    };
    assert_eq!(change.title, "Made the captions bigger");
    assert!(change.detail.contains("already"), "{}", change.detail);
    assert_eq!(
        rig.studio.to_check(),
        notes,
        "an answer is nothing to check"
    );
}

#[test]
fn the_timeline_marks_what_the_last_request_changed() {
    let name = "the_timeline_marks_what_the_last_request_changed";
    if !isolated(module_path!(), name) {
        return;
    }
    let mut rig = edit();
    let first = |rig: &Rig| rig.studio.timeline.first_change(rig.project());
    ask(&mut rig, "bigger captions");
    assert_eq!(first(&rig), Some(0.0));
    rig.studio.seek(12.0);
    ask(&mut rig, "add a title that says Hello");
    assert_eq!(first(&rig), Some(12.0), "{}", title(&rig));
}

#[test]
fn what_a_request_left_to_check_is_in_export_too_until_it_is_settled() {
    let name = "what_a_request_left_to_check_is_in_export_too_until_it_is_settled";
    if !isolated(module_path!(), name) {
        return;
    }
    let mut rig = edit();
    // A wide shot, of which a tall video shows a third.
    let wide = [("/assets/0/width", 1600), ("/assets/0/height", 900)];
    let wide = wide.map(|(path, value)| Op::Set {
        path: path.into(),
        value: json!(value),
    });
    let mut wide = wide.to_vec();
    wide.push(Op::Set {
        path: "/canvas".into(),
        value: json!(Canvas::landscape()),
    });
    assert!(rig.studio.apply(wide));
    ask(&mut rig, "make it vertical");
    assert_eq!(rig.studio.to_check(), 1);
    rig.studio.open_export();
    for _ in 0..3 {
        rig.frame(vec![]);
    }
    assert!(!rig.sees("Nothing left to check"));
    // Taken back, there is nothing to look at.
    rig.studio.undo(false);
    rig.frame(vec![]);
    assert_eq!(rig.studio.to_check(), 0);
    assert!(rig.sees("Nothing left to check"));
    rig.studio.undo(true);
    rig.frame(vec![]);
    assert_eq!(rig.studio.to_check(), 1);
    // Its button repairs it without leaving Export.
    rig.click("Show all of it", false);
    until(&mut rig, "the whole picture", |studio| {
        studio.ask.run.is_none() && studio.notes.waiting().next().is_none()
    });
    let fits = rig.project().main().items.iter().filter_map(Item::clip);
    assert!(fits.clone().all(|clip| clip.fit == Fit::Contain));
    assert_eq!(rig.studio.to_check(), 0);
    assert!(rig.sees("Nothing left to check"));
}

#[test]
fn a_next_step_that_is_too_long_for_the_box_makes_way_for_a_shorter_one() {
    let name = "a_next_step_that_is_too_long_for_the_box_makes_way_for_a_shorter_one";
    if !isolated(module_path!(), name) {
        return;
    }
    let mut rig = edit();
    until(&mut rig, "next steps", |studio| studio.ask.mind.ready());
    let steps = rig.studio.ask.mind.suggestions(None);
    let steps: Vec<String> = steps.iter().map(|step| step.text.clone()).collect();
    let mut shown = Vec::new();
    for size in [[960.0, 640.0], [1440.0, 900.0]] {
        rig.size = size.into();
        // As a window that opens at this size, with cards of their usual width.
        rig.ctx.data_mut(|data| data.clear());
        for _ in 0..3 {
            rig.frame(vec![]);
        }
        let seen = steps.iter().filter(|step| rig.sees(step)).cloned();
        shown.push(seen.collect::<Vec<_>>());
    }
    assert!(shown[1].contains(&steps[0]), "{steps:?} {shown:?}");
    assert!(!shown[0].contains(&steps[0]), "it is too long: {steps:?}");
    assert!(!shown[0].is_empty(), "{steps:?}");
}

#[test]
fn a_missing_opening_title_is_one_press_away_and_the_note_goes_with_it() {
    let name = "a_missing_opening_title_is_one_press_away_and_the_note_goes_with_it";
    if !isolated(module_path!(), name) {
        return;
    }
    let mut rig = edit();
    // As 0.3 left it.
    let note = "Auto-edit review: No complete short sentence fit an automatic hook, so the hook was left out. Add your own hook.";
    let note = Op::AddMarker {
        at: -1.0,
        note: note.into(),
    };
    assert!(rig.studio.apply(vec![note]));
    rig.studio.seek(12.0);
    rig.click("1 to check", false);
    for _ in 0..3 {
        rig.frame(vec![]);
    }
    rig.click("Add a title", false);
    rig.frame(vec![]);
    let titles = |rig: &Rig| -> Vec<f64> {
        let tracks = rig.project().tracks.iter();
        let items = tracks.flat_map(|track| &track.items);
        items
            .filter(|item| matches!(item.body, ItemBody::Text(_)))
            .map(|item| item.start)
            .collect()
    };
    assert_eq!(titles(&rig), [0.0]);
    assert!(
        !rig.sees("Nothing left to check."),
        "the note is out of the way"
    );
    // What is typed next are its words.
    rig.settle();
    rig.frame(vec![]);
    rig.frame(vec![egui::Event::Text("Wait for it".into())]);
    let beside = rig.studio.drops.picture.unwrap().left_top() + egui::vec2(6.0, 6.0);
    rig.pointer(beside, Some(true));
    rig.pointer(beside, Some(false));
    let words = rig.project().tracks.iter().flat_map(|track| &track.items);
    let words: Vec<_> = words.filter_map(crate::inspector::words).collect();
    assert!(words.contains(&"Wait for it".to_owned()), "{words:?}");
    assert_eq!(rig.studio.to_check(), 0);
    while !titles(&rig).is_empty() {
        rig.studio.undo(false);
    }
    assert_eq!(
        rig.studio.to_check(),
        1,
        "without the title it is open again"
    );
}

#[test]
fn stop_keeps_what_is_done_with_a_way_back_and_holds_the_queue() {
    let name = "stop_keeps_what_is_done_with_a_way_back_and_holds_the_queue";
    if !isolated(module_path!(), name) {
        return;
    }
    let mut rig = edit();
    let (original, saves) = (rig.project().clone(), two_saves(&rig));
    let path = rig.studio.document.as_ref().unwrap().path.clone();
    agent(&mut rig, &saves[..1], "/bin/sleep 60\n");
    let mut rig = Rig::on(path);
    for words in ["make it feel alive", "make it square"] {
        write(&mut rig, words);
        rig.key(egui::Key::Enter);
        until(&mut rig, "sent", |studio| studio.services.prompt.is_empty());
    }
    until(&mut rig, "its first save", |studio| {
        !studio.document.as_ref().unwrap().undo.is_empty()
    });
    rig.click("Stop", false);
    until(&mut rig, "stopped", |studio| !studio.services.agent_busy);
    assert_eq!((title(&rig).as_str(), steps(&rig)), ("failed", 1));
    assert!(rig.studio.notes.rows[0].stopped);
    // What waits does not run on something that was only half meant.
    assert_eq!(rig.studio.notes.waiting().count(), 1);
    assert_eq!(shape(&rig), original.canvas.aspect_name());
    rig.click("Undo", false);
    assert_eq!(*rig.project(), original);
    rig.studio.ask.says = None;
    rig.frame(vec![]);
    rig.frame(vec![]);
    rig.click("Go on", false);
    until(&mut rig, "the next one", |studio| {
        studio.ask.run.is_none() && studio.notes.waiting().next().is_none()
    });
    assert_eq!(shape(&rig), "1:1");
}

#[test]
fn the_box_and_its_lists_stay_in_the_window_at_every_size() {
    let name = "the_box_and_its_lists_stay_in_the_window_at_every_size";
    if !isolated(module_path!(), name) {
        return;
    }
    let mut rig = edit();
    let ctx = rig.ctx.clone();
    until(&mut rig, "next steps", |studio| studio.ask.mind.ready());
    // Every question fits the smallest one, with a way to say no.
    rig.size = egui::vec2(738.0, 492.0);
    for (says, names) in [
        (Says::NeedsAgent, ["Connect an agent", "Close"]),
        (Says::Ideas, ["Connect an agent", "Close"]),
        (Says::GoBack(1, Some(2)), ["Go back", "Keep them"]),
        (Says::VoiceModel(574_000_000), ["Download", "Not now"]),
    ] {
        rig.studio.ask.says = Some(says);
        for _ in 0..3 {
            rig.frame(vec![]);
        }
        let field = find(&rig.parts, "What should change").unwrap().rect;
        for name in names {
            let part = find(&rig.parts, name).unwrap_or_else(|| panic!("no {name}"));
            assert!(part.rect.left() > field.left() - 40.0, "{name}");
        }
    }
    rig.studio.ask.says = None;
    for size in [[738.0, 492.0], [960.0, 640.0], [1440.0, 900.0]] {
        rig.size = size.into();
        for words in ["", "/", "@", "make it square"] {
            rig.studio.services.prompt.clear();
            rig.studio.open_ask(&ctx);
            rig.frame(vec![]);
            if !words.is_empty() {
                rig.frame(vec![egui::Event::Text(words.into())]);
            }
            until(&mut rig, "settled", |studio| studio.ask.mind.settled());
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, rig.size);
            // The first row is in the window, under the top bar, and as wide as the box.
            let field = find(&rig.parts, "What should change").unwrap().rect;
            let first = match words {
                "/" => "Cut pauses",
                "@" => "This moment",
                "make it square" => "Make it square",
                _ => "Everything VeeCut can do",
            };
            // Beside what somebody opened it for, the picture is still there.
            let card = rig.studio.drops.picture.unwrap();
            let rows = rig.parts.iter().filter(|part| {
                let over = part.rect.bottom() < field.top() && part.rect.top() > card.top();
                over && part.focusable && part.rect.width() > field.width() * 0.8
            });
            let top = rows.map(|part| part.rect.top()).fold(field.top(), f32::min);
            if size[1] >= 640.0 && !["/", "@"].contains(&words) {
                let seen = (top - card.top()) / (field.top() - card.top());
                assert!(
                    seen > 0.5,
                    "{seen} of the picture at {size:?} with {words:?}"
                );
            }

            let row = find(&rig.parts, first).unwrap_or_else(|| panic!("no {first} at {size:?}"));
            assert!(screen.contains_rect(row.rect), "{first} at {size:?}");
            assert!(row.rect.top() > 46.0 && row.rect.bottom() < field.top());
        }
        rig.key(egui::Key::Escape);
        rig.key(egui::Key::Escape);
        assert!(!rig.studio.ask.is_open());
    }
}

#[test]
fn a_thing_that_is_pointed_at_gets_a_name_in_the_words() {
    let name = "a_thing_that_is_pointed_at_gets_a_name_in_the_words";
    if !isolated(module_path!(), name) {
        return;
    }
    let mut rig = edit();
    let ctx = rig.ctx.clone();
    write(&mut rig, "make @clip");
    until(&mut rig, "the list", |studio| studio.ask.mind.settled());
    rig.key(egui::Key::Enter);
    rig.frame(vec![]);
    assert_eq!(rig.studio.services.prompt, "make clip 1");
    assert_eq!(rig.studio.note_draft.items(), ["clip-0"]);
    // While Point is on, a clip that is clicked is the next one, wherever the cursor was.
    rig.studio.start_pointing(&ctx);
    rig.frame(vec![]);
    rig.studio.selection = HashSet::from(["clip-1".to_owned()]);
    rig.frame(vec![]);
    rig.frame(vec![]);
    assert!(!rig.studio.picture.point);
    assert_eq!(rig.studio.services.prompt, "make clip 1 clip 2");
    // Its cross takes the name out again.
    rig.studio.forget_thing(1);
    assert_eq!(rig.studio.services.prompt, "make clip 2");
    assert_eq!(rig.studio.note_draft.items(), ["clip-1"]);
}

#[test]
fn a_free_edit_of_the_whole_video_says_so_though_a_clip_is_selected() {
    let name = "a_free_edit_of_the_whole_video_says_so_though_a_clip_is_selected";
    if !isolated(module_path!(), name) {
        return;
    }
    let mut rig = edit();
    rig.studio.selection = HashSet::from(["clip-1".to_owned()]);
    for (words, whole) in [("make it square", true), ("make this funnier", false)] {
        rig.studio.services.prompt.clear();
        write(&mut rig, words);
        until(&mut rig, "read", |studio| studio.ask.mind.settled());
        assert_eq!(rig.sees("Whole video"), whole, "{words}");
    }
}

/// `VEECUT_HOME=<dir> VEECUT_PLAY_PROJECT=<copy>/project.json cargo test -p veecut-studio
/// real_requests -- --ignored --nocapture`
#[test]
#[ignore = "needs VEECUT_PLAY_PROJECT pointing at a copy of an edited sample with captions"]
fn real_requests_on_a_real_edit() {
    let mut rig = Rig::on(std::env::var_os("VEECUT_PLAY_PROJECT").unwrap().into());
    let mut edits = vec![rig.project().clone()];
    let requests = [
        "make it 30 seconds",
        "gawing mas malaki ang captions",
        "add music",
        "gawing square",
        "remove the captions and add an end card",
    ];
    for words in requests {
        let start = Instant::now();
        write(&mut rig, words);
        rig.key(egui::Key::Enter);
        until(&mut rig, words, |studio| {
            studio.services.prompt.is_empty() && studio.ask.run.is_none()
        });
        let Some(Says::Did(change)) = &rig.studio.ask.says else {
            panic!("{words}: {}", title(&rig));
        };
        let took = start.elapsed().as_secs_f64();
        eprintln!(
            "{words} -> {} ({}) in {took:.1} s",
            change.title, change.detail
        );
        assert_ne!(rig.project(), edits.last().unwrap(), "{words}");
        edits.push(rig.project().clone());
        assert_eq!(steps(&rig), edits.len() - 1, "{words} is one step");
    }
    for words in requests.iter().rev() {
        edits.pop();
        rig.studio.undo(false);
        assert_eq!(rig.project(), edits.last().unwrap(), "{words}");
        assert_eq!(rig.studio.services.prompt, *words);
        rig.studio.services.prompt.clear();
    }
}

#[test]
fn first_steps_stay_off_the_right_card_and_close_under_a_window() {
    let name = "first_steps_stay_off_the_right_card_and_close_under_a_window";
    if !isolated(module_path!(), name) {
        return;
    }
    let mut rig = edit();
    for size in [[738.0, 492.0], [960.0, 640.0], [1440.0, 900.0]] {
        rig.size = size.into();
        rig.studio.menus.steps = true;
        for _ in 0..3 {
            rig.frame(vec![]);
        }
        let card = find(&rig.parts, "Close first steps").unwrap().rect;
        assert!(card.right() < rig.size.x / 2.0, "{size:?}");
        rig.studio.open_export();
        rig.frame(vec![]);
        rig.studio.export.open = false;
        rig.frame(vec![]);
        rig.frame(vec![]);
        assert!(!rig.sees("First steps"), "{size:?}");
        assert!(
            rig.studio.guide.on,
            "it opens again with the next first cut"
        );
    }
}

#[test]
fn while_it_listens_the_box_shows_only_that_and_escape_ends_it() {
    let name = "while_it_listens_the_box_shows_only_that_and_escape_ends_it";
    if !isolated(module_path!(), name) {
        return;
    }
    let mut rig = edit();
    write(&mut rig, "make it");
    until(&mut rig, "next steps", |studio| studio.ask.mind.ready());
    // No microphone is opened: this one never answers.
    let waits = Job::spawn(|_| {
        thread::sleep(Duration::from_secs(60));
        Ok(())
    });
    rig.studio.ask.voice = super::voice::Voice::Fetching(waits);
    for _ in 0..3 {
        rig.frame(vec![]);
    }
    assert!(rig.sees("Cancel") && !rig.sees("Send") && !rig.sees("Make it square"));
    // Enter ends what is said; it does not go to the start of the video, as elsewhere.
    rig.studio.seek(5.0);
    rig.key(egui::Key::Enter);
    assert_eq!(rig.studio.playhead, 5.0);
    rig.key(egui::Key::Escape);
    rig.frame(vec![]);
    assert!(!rig.studio.ask.voice.busy() && rig.sees("Send"));
    assert_eq!(rig.studio.services.prompt, "make it", "the words stay");
}

#[cfg(unix)]
#[test]
fn what_is_said_is_recorded_where_nobody_else_can_look() {
    use std::os::unix::fs::PermissionsExt;
    let folder = super::voice::private_folder().unwrap();
    let mode = folder.path().metadata().unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
}

#[test]
fn a_recording_is_read_on_this_computer_or_says_what_is_missing() {
    let tmp = tempfile::tempdir().unwrap();
    let wav = tmp.path().join("said.wav");
    let Ok(said) = std::env::var("VEECUT_TEST_VOICE") else {
        // Without a model nothing is sent anywhere, and the recording does not stay behind.
        if isolated(
            module_path!(),
            "a_recording_is_read_on_this_computer_or_says_what_is_missing",
        ) {
            std::fs::write(&wav, b"RIFF").unwrap();
            let stop = Default::default();
            let heard = super::voice::words_in(&wav, "en", &mut |_| {}, &stop);
            assert!(heard.unwrap_err().to_string().contains("speech model"));
            assert!(!wav.exists());
        }
        return;
    };
    std::fs::copy(said, &wav).unwrap();
    let heard = super::voice::words_in(&wav, "en", &mut |_| {}, &Default::default());
    eprintln!("heard: {heard:?}");
    assert!(heard.unwrap().to_lowercase().contains("captions"));
}

#[test]
fn every_action_has_a_drawn_icon() {
    let named = |action: &&veecut_engine::actions::Action| Icon::named(action.icon).is_none();
    let missing = veecut_engine::actions::all().iter().filter(named);
    let missing: Vec<_> = missing.map(|action| (action.id, action.icon)).collect();
    assert!(missing.is_empty(), "{missing:?}");
}
