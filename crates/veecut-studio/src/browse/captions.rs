//! Captions: how they look, the words that are said, and the captions line by line. An edit
//! without captions gets them from here.
use super::*;
use veecut_engine::{actions, captions as pages, recipes, subtitles};

mod files;
mod lines;
mod styles;
mod words;

pub(in crate::app) use words::SEARCH;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(in crate::app) enum Part {
    #[default]
    Styles,
    Words,
    Lines,
}

const PARTS: [(Part, &str); 3] = [
    (Part::Styles, "Styles"),
    (Part::Words, "Words"),
    (Part::Lines, "Lines"),
];

#[derive(Default)]
pub(in crate::app) struct Captions {
    pub part: Part,
    pub words: words::Words,
    lines: lines::Lines,
    styles: styles::Styles,
    translate: Option<files::Translate>,
    import: Option<files::Import>,
    /// Whether somebody speaks in the edit whom VeeCut did not listen to, for a state of it.
    unheard: Option<((u64, u64), Job<bool>)>,
    /// Add captions, while VeeCut listens to an edit.
    pub listening: Option<listening::Listening>,
    /// Why Add captions did not work the last time, for the open project.
    pub listening_error: Option<String>,
    /// The spoken language in the style file at this path, once shown.
    pub language: Option<(PathBuf, String)>,
}

impl Captions {
    /// For another project: its own words, and nothing left over from the last one. Listening
    /// goes on for the project it began in.
    pub fn reopen(&mut self) {
        *self = Self {
            part: self.part,
            listening: self.listening.take(),
            language: self.language.take(),
            ..Self::default()
        };
    }

    /// A part by its word, with something searched for in the words, for a screenshot.
    pub fn go_to(&mut self, place: &str, typed: String) {
        self.part = match place {
            "words" => Part::Words,
            "styles" => Part::Styles,
            _ => Part::Lines,
        };
        self.words.find(typed);
    }

    /// The part of the edit whose words are selected, which the timeline marks.
    pub fn marked(&self, tab: Tab) -> Option<(f64, f64)> {
        let shown = tab == Tab::Captions && self.part == Part::Words;
        self.words.marked().filter(|_| shown)
    }

    /// The words and the moving cards have arrived, for a screenshot.
    pub fn ready(&self) -> bool {
        match self.part {
            Part::Styles => self.styles.ready(),
            Part::Words => self.words.ready(),
            Part::Lines => true,
        }
    }
}

impl Studio {
    pub(super) fn captions(&mut self, ui: &mut egui::Ui) {
        let mut room = parts(ui, &mut self.browse.captions.part, &PARTS);
        let ui = &mut room;
        if self.style_trial.is_some() {
            ui.label("Apply or cancel the style you are trying first.");
            return;
        }
        self.unheard_ui(ui);
        match self.browse.captions.part {
            Part::Styles => self.caption_styles(ui),
            Part::Words => self.spoken_ui(ui),
            Part::Lines => self.lines_ui(ui),
        }
        self.translate_dialog(ui.ctx());
        self.import_dialog(ui.ctx());
    }

    /// Whether VeeCut has to listen before it can caption this edit. Until that is known, it has.
    pub(in crate::app) fn unheard(&mut self) -> bool {
        let Some(doc) = &self.document else {
            return false;
        };
        let of = (self.epoch, doc.revision);
        let unheard = &mut self.browse.captions.unheard;
        if unheard.as_ref().is_none_or(|(state, _)| *state != of) {
            let (project, dir) = (doc.project.clone(), doc.dir().to_owned());
            let ask = Job::spawn(move |_| recipes::unheard(&dir, &project));
            *unheard = Some((of, ask));
        }
        unheard.as_mut().is_none_or(|(_, ask)| {
            ask.poll();
            !matches!(ask.result, Some(Ok(false)))
        })
    }

    /// People who speak without captions, in an edit that has some from a voice-over.
    fn unheard_ui(&mut self, ui: &mut egui::Ui) {
        if !self.has_captions() || !self.unheard() {
            return;
        }
        let known = self.browse.captions.unheard.as_ref();
        if !known.is_some_and(|(_, ask)| matches!(ask.result, Some(Ok(true)))) {
            return;
        }
        let mut listen = false;
        let words = "Not every clip has captions";
        kit::finding(ui, kit::Tone::Plain, words, |ui| {
            listen = ui.button("Add them").clicked();
        });
        ui.add_space(4.0);
        if listen {
            self.listen_again();
        }
    }

    fn listen_again(&mut self) {
        if let Err(error) = self.review_captions() {
            self.notice(format!("{error:#}"));
        }
    }

    /// What the workers of this tab finished, and the keys that act on what is selected in it.
    /// Before the shortcuts, which mean the timeline.
    pub(super) fn poll_captions(&mut self, ctx: &egui::Context) {
        self.browse.captions.styles.poll(ctx);
        self.poll_words(ctx);
    }

    /// Puts `next` in place of the edit, as one step to undo. Its words can stand in other captions,
    /// so the one at the time of a selected caption is selected after it.
    fn replace_edit(&mut self, next: Result<Project>) -> bool {
        let next = match next {
            Ok(next) => next,
            Err(error) => {
                self.refused(&error);
                return false;
            }
        };
        let old = self.document.as_ref().map(|doc| &doc.project);
        let mut old = old.map_or(&[][..], pages::current).iter();
        let selected = old.find(|page| self.selection.contains(&page.id));
        let selected = selected.map(|page| page.start + page.duration / 2.0);
        let there = |page: &&Item| selected.is_some_and(|at| page.start <= at && at < page.end());
        let page = pages::current(&next).iter().find(there);
        let page = page.map(|page| page.id.clone());
        let done = self.apply(vec![Op::Set {
            path: "/".into(),
            value: json!(next),
        }]);
        if done && self.selection.is_empty() {
            self.selection.extend(page);
        }
        done
    }

    /// The other things to do with captions, under a button at the right of a part's first row.
    fn captions_menu(&mut self, ui: &mut egui::Ui) {
        let button = ui.add(kit::icon_button(Icon::DOTS_THREE, "More for captions"));
        let has = self.has_captions();
        let mut act = None;
        kit::menu(&button, |ui| {
            let mut row = |ui: &mut egui::Ui, now, icon, words, does| {
                ui.add_enabled_ui(now, |ui| {
                    if kit::menu_row(ui, icon, words, "").clicked() {
                        act = Some(does);
                    }
                });
            };
            row(ui, has, Icon::TRANSLATE, "Translate", files::Act::Translate);
            row(
                ui,
                true,
                Icon::UPLOAD_SIMPLE,
                "Import subtitles",
                files::Act::Import,
            );
            row(
                ui,
                has,
                Icon::DOWNLOAD_SIMPLE,
                "Save as .srt",
                files::Act::Save("srt"),
            );
            row(
                ui,
                has,
                Icon::DOWNLOAD_SIMPLE,
                "Save as .vtt",
                files::Act::Save("vtt"),
            );
            ui.separator();
            row(
                ui,
                has,
                Icon::ARROWS_CLOCKWISE,
                "Listen again",
                files::Act::Listen,
            );
            row(ui, has, Icon::TRASH, "Remove captions", files::Act::Remove);
        });
        if let Some(act) = act {
            self.captions_act(act);
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::app::tests::Rig;
    use crate::testing;
    use egui::Key;
    use veecut_engine::transcript::Transcript;

    /// Eight seconds of the recording that comes with VeeCut, which brings its words along.
    fn studio() -> Rig {
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        let ws = Workspace::init(&home.join("videos")).unwrap();
        let talk = recipes::sample::install(&ws, &mut |_| {}).unwrap();
        let (dir, mut project) = ws
            .create_project("Talk", VideoKind::default(), Canvas::vertical())
            .unwrap();
        let role = AssetRole::Source;
        let asset = ws.add_asset(&mut project, &dir, &talk, role).unwrap();
        ops::apply(&mut project, &add_clip(asset, 0.0)).unwrap();
        let clip = project.main().items[0].id.clone();
        let trim = Op::Trim {
            item: clip,
            start: None,
            end: Some(8.0),
        };
        ops::apply(&mut project, &trim).unwrap();
        ws.save_project(&dir, &project).unwrap();
        let mut rig = Rig::on(dir.join(PROJECT_FILE));
        rig.studio.browse.tab = Tab::Captions;
        rig
    }

    fn until(rig: &mut Rig, what: &str, done: impl Fn(&Studio) -> bool) {
        let start = Instant::now();
        while !done(&rig.studio) {
            assert!(start.elapsed() < Duration::from_secs(40), "{what}");
            rig.frame(vec![]);
        }
    }

    fn captioned() -> Rig {
        let mut rig = studio();
        rig.frame(vec![]);
        rig.click("Add captions", false);
        until(&mut rig, "the captions", |s| {
            s.browse.captions.listening.is_none() && s.has_captions()
        });
        assert_eq!(steps(&rig), 1, "one step takes them away again");
        rig
    }

    fn steps(rig: &Rig) -> usize {
        rig.studio.document.as_ref().unwrap().undo.len()
    }

    fn lines(rig: &Rig) -> Vec<String> {
        let line = |page: &Item| match &page.body {
            ItemBody::Caption(page) => {
                let words: Vec<_> = page.words.iter().map(|w| w.text.as_str()).collect();
                words.join(" ")
            }
            _ => unreachable!("captions only"),
        };
        pages::current(rig.project()).iter().map(line).collect()
    }

    /// Shows the words as they are in the edit now.
    fn read(rig: &mut Rig) {
        rig.studio.browse.captions.part = Part::Words;
        rig.frame(vec![]);
        until(rig, "the words", |s| {
            !s.words_are_stale() && s.browse.captions.words.ready()
        });
        rig.frame(vec![]);
    }

    /// Where on screen the first word `text` is.
    fn word(rig: &Rig, text: &str) -> egui::Pos2 {
        let said = rig
            .parts
            .iter()
            .find(|part| part.name == text && !part.focusable);
        said.unwrap_or_else(|| panic!("nobody says {text}"))
            .rect
            .center()
    }

    #[test]
    fn words_are_cut_fixed_and_found_where_they_are_said() {
        let name = "words_are_cut_fixed_and_found_where_they_are_said";
        if !testing::with_ffmpeg(module_path!(), name, &[]) {
            return;
        }
        let mut rig = captioned();
        read(&mut rig);
        let before = rig.project().clone();
        let words: Vec<_> = {
            let all = rig.studio.browse.captions.words.words();
            all.iter()
                .map(|word| (word.text.clone(), word.start))
                .collect()
        };
        // One that is said once, some way into it.
        let once = |text: &str| words.iter().filter(|(word, _)| word == text).count() == 1;
        let (text, at) = words[4..].iter().find(|(text, _)| once(text)).unwrap();

        // A click goes there, and the timeline shows where that is.
        let pos = word(&rig, text);
        rig.pointer(pos, Some(true));
        rig.pointer(pos, Some(false));
        assert!(
            (rig.studio.playhead - at).abs() < 0.05,
            "{text}: {}",
            rig.studio.playhead
        );
        let marked = rig.studio.browse.captions.marked(Tab::Captions).unwrap();
        assert!((marked.0 - at).abs() < 1e-6 && marked.1 > marked.0);
        assert_eq!(steps(&rig), 1, "looking changes nothing");

        // Delete takes the word out of the picture, the sound and the captions.
        rig.key(Key::Delete);
        assert_eq!(steps(&rig), 2);
        assert!(rig.project().duration() < before.duration() - 0.1);
        assert!(!lines(&rig).join(" ").contains(text));
        rig.studio.undo(false);
        assert_eq!(rig.project().tracks, before.tracks);

        // A drag selects from the first word to the last.
        read(&mut rig);
        let (from, to) = (word(&rig, &words[0].0), word(&rig, text));
        rig.pointer(from, Some(true));
        rig.pointer(from + egui::vec2(12.0, 0.0), None);
        rig.pointer(to, None);
        rig.pointer(to, Some(false));
        let marked = rig.studio.browse.captions.marked(Tab::Captions).unwrap();
        assert!((marked.0 - words[0].1).abs() < 1e-6 && marked.1 > *at);
        rig.key(Key::Escape);
        assert!(rig.studio.browse.captions.marked(Tab::Captions).is_none());

        // The right spelling goes in everywhere at once.
        let pos = word(&rig, text);
        rig.pointer(pos, Some(true));
        rig.pointer(pos, Some(false));
        rig.frame(vec![]);
        rig.click("Fix", false);
        rig.frame(vec![]);
        rig.frame(vec![testing::key(Key::A, egui::Modifiers::COMMAND)]);
        rig.frame(vec![egui::Event::Text("Pangkabuhayan".into())]);
        rig.key(Key::Enter);
        assert_eq!(steps(&rig), 2);
        assert!(lines(&rig).join(" ").contains("Pangkabuhayan"));
        assert_eq!(rig.project().duration(), before.duration());

        // The search finds it by its beginning, and Enter goes there.
        read(&mut rig);
        rig.studio.browse.captions.words.find("pangkab".into());
        rig.frame(vec![]);
        assert!(rig.sees("1 found"));
        rig.studio.seek(0.0);
        rig.studio.find_speech(&rig.ctx.clone());
        rig.frame(vec![]);
        rig.key(Key::Enter);
        assert!((rig.studio.playhead - at).abs() < 0.05);

        // The project's own words stay as they were heard.
        let dir = rig.studio.document.as_ref().unwrap().dir().to_owned();
        let saved = Transcript::load(&Transcript::paths(&dir).unwrap()[0]).unwrap();
        assert!(saved.words.iter().any(|word| word.text == *text));
    }

    #[test]
    fn a_line_is_typed_over_split_and_joined_from_the_keyboard() {
        let name = "a_line_is_typed_over_split_and_joined_from_the_keyboard";
        if !testing::with_ffmpeg(module_path!(), name, &[]) {
            return;
        }
        let mut rig = captioned();
        rig.studio.browse.captions.part = Part::Lines;
        rig.frame(vec![]);
        let before = lines(&rig);
        let first = before
            .iter()
            .position(|line| line.split(' ').count() > 1)
            .unwrap();
        rig.click(&before[first], false);
        rig.frame(vec![]);
        // The cursor is behind the last word: what is typed goes there.
        rig.frame(vec![egui::Event::Text(" na".into())]);
        rig.key(Key::ArrowDown);
        rig.frame(vec![]);
        let typed = format!("{} na", before[first]);
        assert_eq!(lines(&rig)[first], typed);
        assert_eq!(steps(&rig), 2);

        // Enter between two words makes two captions, Backspace makes them one again.
        rig.click(&typed, false);
        rig.frame(vec![]);
        rig.key(Key::Home);
        let right = typed.split(' ').next().unwrap().chars().count() + 1;
        for _ in 0..right {
            rig.key(Key::ArrowRight);
        }
        rig.key(Key::Enter);
        let two = lines(&rig);
        assert_eq!(two.len(), before.len() + 1);
        assert_eq!(format!("{} {}", two[first], two[first + 1]), typed);
        assert_eq!(steps(&rig), 3);
        rig.frame(vec![]);
        rig.key(Key::Backspace);
        assert_eq!(lines(&rig).len(), before.len());
        assert_eq!(lines(&rig)[first], typed);
        assert_eq!(steps(&rig), 4);
        rig.studio.undo(false);
        assert_eq!(lines(&rig), two);
    }

    /// Opens the first caption of more than one word, with the cursor behind the last.
    fn open_line(rig: &mut Rig) -> usize {
        let all = lines(rig);
        let index = all.iter().position(|line| line.contains(' ')).unwrap();
        rig.click(&all[index], false);
        rig.frame(vec![]);
        index
    }

    #[test]
    fn what_is_still_being_typed_is_saved_and_exported() {
        let name = "what_is_still_being_typed_is_saved_and_exported";
        if !testing::with_ffmpeg(module_path!(), name, &[]) {
            return;
        }
        let mut rig = captioned();
        rig.studio.browse.captions.part = Part::Lines;
        rig.frame(vec![]);
        let line = open_line(&mut rig);
        let first = lines(&rig)[line].clone();
        let path = rig.studio.document.as_ref().unwrap().path.clone();
        let saved = || Project::load(&path).unwrap();

        rig.frame(vec![egui::Event::Text(" na".into())]);
        assert_eq!(lines(&rig)[line], first, "it is a draft while it is typed");
        rig.frame(vec![testing::key(Key::S, egui::Modifiers::COMMAND)]);
        assert_eq!(lines(&rig)[line], format!("{first} na"));
        assert_eq!(saved(), *rig.project());

        rig.frame(vec![]);
        rig.frame(vec![egui::Event::Text(" po".into())]);
        rig.studio.menus.rename = Some("Sa palengke".into());
        rig.click("Export", false);
        assert!(rig.studio.export.open);
        assert_eq!(lines(&rig)[line], format!("{first} na po"));
        assert_eq!(rig.project().name, "Sa palengke");
        rig.studio.export.open = false;

        // Another tab hides the line. What the inspector says after that is not put back.
        rig.frame(vec![]);
        rig.key(Key::Escape);
        rig.frame(vec![]);
        open_line(&mut rig);
        rig.frame(vec![egui::Event::Text(" ba".into())]);
        rig.studio.browse.tab = Tab::Media;
        rig.frame(vec![]);
        assert_eq!(lines(&rig)[line], format!("{first} na po ba"));

        // Words on the picture, when the window closes.
        let id = pages::current(rig.project())[line].id.clone();
        let project = rig.project().clone();
        rig.studio.picture.type_in(&project, &id);
        rig.frame(vec![]);
        rig.frame(vec![]);
        rig.frame(vec![egui::Event::Text("Salamat".into())]);
        let ctx = rig.ctx.clone();
        rig.studio.close_requested(&ctx);
        assert_eq!(rig.studio.closing, None);
        assert_eq!(lines(&rig)[line], "Salamat");
        assert_eq!(saved(), *rig.project());
    }

    #[test]
    fn keys_belong_to_the_question_over_the_edit() {
        let name = "keys_belong_to_the_question_over_the_edit";
        if !testing::with_ffmpeg(module_path!(), name, &[]) {
            return;
        }
        let mut rig = captioned();
        let clip = rig.project().main().items[0].id.clone();
        rig.studio.selection = HashSet::from([clip]);
        let before = rig.project().clone();
        rig.studio.captions_act(files::Act::Translate);
        rig.frame(vec![]);
        rig.frame(vec![]);
        assert!(rig.sees("Translate captions"));
        for key in [Key::Delete, Key::Space, Key::S] {
            rig.key(key);
            assert_eq!(*rig.project(), before, "{key:?}");
            assert!(!rig.studio.playback.playing, "{key:?}");
        }
        rig.key(Key::Escape);
        rig.frame(vec![]);
        assert!(!rig.sees("Translate captions"));
        assert_eq!(rig.studio.selection.len(), 1, "Escape did one thing");
        rig.key(Key::Delete);
        assert_ne!(*rig.project(), before);
    }

    #[test]
    fn a_colour_that_is_dragged_is_one_step() {
        let name = "a_colour_that_is_dragged_is_one_step";
        if !testing::with_ffmpeg(module_path!(), name, &[]) {
            return;
        }
        let mut rig = captioned();
        rig.studio.browse.captions.part = Part::Lines;
        let marked = Op::Set {
            path: "/captions/mode".into(),
            value: json!(CaptionMode::Highlight),
        };
        rig.studio.apply(vec![marked]);
        rig.frame(vec![]);
        let (was, before) = (rig.project().captions.highlight, steps(&rig));
        rig.click("Marked word", false);
        rig.frame(vec![]);
        rig.frame(vec![]);
        // The square of the picker, in the one popup there is.
        let popup = rig.ctx.memory(|memory| {
            let layers = memory.layer_ids();
            let popup = layers.filter(|layer| layer.order == egui::Order::Foreground);
            memory.area_rect(popup.last()?.id)
        });
        let popup = popup.expect("the picker");
        let from = popup.lerp_inside(egui::vec2(0.3, 0.75));
        rig.pointer(from, Some(true));
        for step in 1..12 {
            rig.pointer(from + egui::vec2(6.0 * step as f32, 0.0), None);
        }
        assert_eq!(steps(&rig), before, "nothing yet");
        rig.pointer(from + egui::vec2(66.0, 0.0), Some(false));
        rig.frame(vec![]);
        assert_eq!(steps(&rig), before + 1);
        assert_ne!(rig.project().captions.highlight, was);
    }

    #[test]
    fn a_look_chosen_at_the_right_groups_the_words_too() {
        let name = "a_look_chosen_at_the_right_groups_the_words_too";
        if !testing::with_ffmpeg(module_path!(), name, &[]) {
            return;
        }
        let mut rig = captioned();
        let before = rig.project().clone();
        let looks = actions::caption_looks();
        let (_, look) = looks.iter().find(|(name, _)| *name == "Subtitle").unwrap();
        let page = pages::current(&before)[0].id.clone();
        rig.studio.browse.tab = Tab::Media;
        rig.studio.selection = HashSet::from([page]);
        rig.frame(vec![]);
        rig.click("Style", false);
        rig.frame(vec![]);
        rig.click("Subtitle", false);
        rig.frame(vec![]);
        let wanted = actions::restyle_captions(&before, look).unwrap();
        assert_eq!(rig.project().captions, wanted.captions);
        assert_eq!(pages::to_srt(rig.project()), pages::to_srt(&wanted));
        assert!(lines(&rig).len() < pages::current(&before).len());
        assert!(rig.sees("Style"), "the settings of the caption stay open");
        assert_eq!(rig.studio.selection.len(), 1);
    }

    #[test]
    fn subtitles_come_back_the_same_and_another_language_goes_under_them() {
        let name = "subtitles_come_back_the_same_and_another_language_goes_under_them";
        if !testing::with_ffmpeg(module_path!(), name, &[]) {
            return;
        }
        let mut rig = captioned();
        let before = rig.project().clone();
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        for (ending, words) in [
            ("srt", pages::to_srt(&before)),
            ("vtt", pages::to_vtt(&before)),
        ] {
            let file = home.join(format!("talk.{ending}"));
            std::fs::write(&file, words).unwrap();
            // Into an edit without captions they go right away.
            rig.studio.captions_act(files::Act::Remove);
            assert!(!rig.studio.has_captions());
            rig.studio.import_subtitles(&file);
            assert_eq!(
                pages::to_vtt(rig.project()),
                pages::to_vtt(&before),
                "{ending}"
            );
        }
        // With captions there, somebody says what they are for.
        let steps_before = steps(&rig);
        let file = home.join("english.srt");
        let words = pages::to_srt(&before).to_uppercase();
        std::fs::write(&file, words).unwrap();
        rig.studio.import_subtitles(&file);
        rig.frame(vec![]);
        rig.frame(vec![]);
        assert_eq!(steps(&rig), steps_before);
        rig.click("Add as second line", false);
        until(&mut rig, "the second line", |s| !s.browse.audio.making());
        assert_eq!(steps(&rig), steps_before + 1);
        let second = rig.project().tracks.last().unwrap();
        assert_eq!(second.kind, TrackKind::Text);
        assert_eq!(second.items.len(), lines(&rig).len());
        assert_eq!(pages::to_srt(rig.project()), pages::to_srt(&before));
        rig.studio.undo(false);
        rig.studio.import_subtitles(&file);
        rig.frame(vec![]);
        rig.frame(vec![]);
        rig.click("Replace captions", false);
        assert_eq!(
            pages::to_srt(rig.project()),
            pages::to_srt(&before).to_uppercase()
        );
    }

    #[test]
    fn a_style_is_one_press_and_keeps_every_word() {
        let name = "a_style_is_one_press_and_keeps_every_word";
        if !testing::with_ffmpeg(module_path!(), name, &[]) {
            return;
        }
        let mut rig = captioned();
        let before = lines(&rig).join(" ");
        rig.frame(vec![]);
        let mut pages = Vec::new();
        for look in ["Bold pop", "Subtitle"] {
            let had = steps(&rig);
            rig.click(look, false);
            assert_eq!(steps(&rig), had + 1, "{look}");
            assert_eq!(lines(&rig).join(" "), before, "{look}");
            pages.push(lines(&rig).len());
        }
        assert!(
            pages[0] > pages[1],
            "a few words at a time, or a line of them: {pages:?}"
        );
    }

    #[test]
    fn a_look_of_their_own_has_a_card_to_come_back_to() {
        let name = "a_look_of_their_own_has_a_card_to_come_back_to";
        if !testing::with_ffmpeg(module_path!(), name, &[]) {
            return;
        }
        let mut rig = captioned();
        rig.frame(vec![]);
        // The look a first cut comes with is one of the cards.
        assert!(rig.sees("White and yellow") && !rig.sees("Yours"));
        rig.studio.apply(vec![Op::Set {
            path: "/captions/font".into(),
            value: json!("Bangers"),
        }]);
        rig.frame(vec![]);
        assert!(rig.sees("Yours"));
        let own = rig.project().captions.clone();
        rig.click("Karaoke", false);
        assert_ne!(rig.project().captions.font, own.font);
        rig.frame(vec![]);
        rig.click("Yours", false);
        let now = &rig.project().captions;
        assert_eq!((&now.font, now.mode), (&own.font, own.mode));
    }
}
