//! Browse or search the words still in the cut. A row always identifies one timeline
//! occurrence, not just a string or a position in a source recording.
use super::*;
use crate::timeline::fine_clock;
use veecut_engine::transcript::{SpeechIndex, SpeechRange, Transcript};

pub(super) const SEARCH: &str = "speech_search";

#[derive(Default)]
pub(super) struct Speech {
    pub(super) query: String,
    pub(super) confirming: bool,
    paths: Vec<PathBuf>,
    source: usize,
    checked: Option<Instant>,
    modified: Option<SystemTime>,
    revision: Option<u64>,
    recording: Option<(Transcript, SpeechIndex)>,
    error: Option<String>,
    rows: Vec<SpeechRange>,
    selected: Option<usize>,
    scroll_to: Option<usize>,
    visible_rows: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum Action {
    Seek,
    Listen,
    Ask,
    Cut,
}

impl Speech {
    fn refresh(&mut self, doc: &Document) {
        if self.revision == Some(doc.revision)
            && self
                .checked
                .is_some_and(|t| t.elapsed() < Duration::from_secs(1))
        {
            return;
        }
        self.checked = Some(Instant::now());
        let paths = match Transcript::paths(doc.dir()) {
            Ok(paths) => paths,
            Err(e) => {
                self.paths.clear();
                self.recording = None;
                self.revision = Some(doc.revision);
                self.search();
                self.error = Some(format!("Could not list transcripts: {e:#}"));
                return;
            }
        };
        if paths != self.paths {
            self.source = self
                .paths
                .get(self.source)
                .and_then(|p| paths.iter().position(|v| v == p))
                .unwrap_or(0);
            self.paths = paths;
            self.revision = None;
        }
        let stamp = self.paths.get(self.source).and_then(|p| mtime(p));
        if self.revision == Some(doc.revision) && self.modified == stamp {
            return;
        }
        self.revision = Some(doc.revision);
        self.modified = stamp;
        self.recording = None;
        self.search();
        let Some(path) = self.paths.get(self.source) else {
            return;
        };
        match Transcript::load(path) {
            Ok(t) if doc.project.asset(&t.asset).is_some() => {
                let index = t.speech_index(&doc.project);
                self.recording = Some((t, index));
                self.search();
            }
            Ok(_) => self.error = Some("This transcript belongs to a recording outside this project. Choose its original edit.".into()),
            Err(e) => self.error = Some(format!("Could not read {}: {e:#}", filename(path))),
        }
    }

    fn search(&mut self) {
        self.selected = None;
        self.confirming = false;
        self.scroll_to = Some(0);
        self.rows.clear();
        self.error = None;
        if let Some((_, index)) = &self.recording {
            match index.search(&self.query) {
                Ok(rows) => self.rows = rows,
                Err(_) => self.error = Some("Enter spoken words, not just punctuation.".into()),
            }
        }
    }

    pub(super) fn clear_query(&mut self) {
        self.query.clear();
        self.search();
    }

    pub(super) fn select_at(&mut self, doc: &Document, at: f64) {
        self.refresh(doc);
        self.selected = self.rows.iter().position(|r| (r.from..r.to).contains(&at));
        self.scroll_to = self.selected;
    }

    pub(super) fn range(&self, revision: u64) -> Option<&SpeechRange> {
        if self.revision != Some(revision) {
            return None;
        }
        self.rows.get(self.selected?)
    }

    // The CLI can replace the transcript without editing project.json. Check contents,
    // not only mtime, at the point of committing a cut or pinning a note.
    fn checked_range(&self, doc: &Document) -> Result<&SpeechRange> {
        let range = self
            .range(doc.revision)
            .context("The edit changed. Select the words again.")?;
        let (t, _) = self.recording.as_ref().context("No recording selected.")?;
        anyhow::ensure!(
            Transcript::load(&self.paths[self.source])? == *t,
            "The transcript changed. Select the words again."
        );
        Ok(range)
    }

    fn step(&mut self, backwards: bool) {
        let count = self.rows.len();
        if count == 0 {
            return;
        }
        let next = match (self.selected, backwards) {
            (None, true) => count - 1,
            (None, false) => 0,
            (Some(i), true) => (i + count - 1) % count,
            (Some(i), false) => (i + 1) % count,
        };
        self.selected = Some(next);
        self.scroll_to = Some(next);
        self.confirming = false;
    }

    fn show(&mut self, ui: &mut egui::Ui, doc: &Document, playing: bool) -> Option<Action> {
        self.refresh(doc);
        if self.paths.len() > 1 {
            let label = |i: usize| {
                let name = filename(&self.paths[i]);
                if name == "transcript.json" {
                    return "First recording".to_owned();
                }
                let id = name
                    .trim_start_matches("transcript-")
                    .trim_end_matches(".json");
                doc.project
                    .asset(id)
                    .map_or_else(|| id.to_owned(), |a| filename(&a.path))
            };
            if egui::ComboBox::from_id_salt("speech_source")
                .icon(crate::kit::caret)
                .width(ui.available_width())
                .show_index(ui, &mut self.source, self.paths.len(), label)
                .changed()
            {
                self.revision = None;
                self.refresh(doc);
            }
        }
        let Some(_) = self.recording else {
            ui.label(
                self.error
                    .as_deref()
                    .unwrap_or("VeeCut has not listened to this edit yet. Add captions first."),
            );
            return None;
        };
        let id = egui::Id::unique(SEARCH);
        // Read the chord from the key event, not the modifier state at frame end.
        let mut backwards = false;
        let enter = ui.memory(|m| m.has_focus(id))
            && ui.input_mut(|input| {
                backwards = input.consume_key(egui::Modifiers::SHIFT, egui::Key::Enter);
                backwards || input.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
            });
        let field = ui.add(egui::TextEdit::singleline(&mut self.query)
            .id(id).desired_width(f32::INFINITY)
            .hint_text("Find spoken words"))
            .on_hover_text("Finds whole words, or the nearest ones. Enter goes to the next match, Shift+Enter to the previous one. Esc clears the search.");
        if field.changed() {
            self.search();
        }
        let mut action = None;
        if enter {
            self.step(backwards);
            action = Some(Action::Seek);
        }
        let Some((t, _)) = &self.recording else {
            return None;
        };
        if self.rows.is_empty() {
            ui.label(
                self.error
                    .as_deref()
                    .unwrap_or(if self.query.trim().is_empty() {
                        "None of this recording’s words are on the timeline."
                    } else {
                        "No match in this edit. Try fewer words or check the recording."
                    }),
            );
            return None;
        }
        if let Some(i) = self.selected {
            let r = &self.rows[i];
            if self.confirming {
                return egui::ScrollArea::vertical()
                    .id_salt("confirm_speech")
                    .show(ui, |ui| {
                        ui.strong(format!("Cut {:.2} s from every track?", r.to - r.from));
                        ui.label(format!(
                            "{} to {} · Undo restores it.",
                            fine_clock(r.from),
                            fine_clock(r.to)
                        ));
                        let mut action = None;
                        ui.horizontal(|ui| {
                            if ui.button("Cancel").clicked() {
                                self.confirming = false;
                            }
                            if ui.button("Cut this part").clicked() {
                                action = Some(Action::Cut);
                            }
                        });
                        ui.label(quote(t, r));
                        action
                    })
                    .inner;
            }
            ui.label(format!(
                "{} of {}    {} – {}",
                i + 1,
                self.rows.len(),
                fine_clock(r.from),
                fine_clock(r.to)
            ));
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().button_padding.x = 6.0;
                if ui
                    .add(crate::kit::filled(if playing {
                        "Stop"
                    } else {
                        "Play line"
                    }))
                    .on_hover_text("Hear the line with a little context on each side.")
                    .clicked()
                {
                    action = Some(Action::Listen);
                }
                if ui.button("Ask").clicked() {
                    action = Some(Action::Ask);
                }
                if ui
                    .add_enabled(
                        doc.locked.is_none() && r.to > r.from,
                        egui::Button::new("Cut…"),
                    )
                    .on_hover_text("Review this cut before removing time from every track.")
                    .clicked()
                {
                    self.confirming = true;
                }
            });
        } else if self.query.trim().is_empty() {
            ui.weak("Pick a line to listen, ask or cut.");
        } else if self.rows[0].near {
            ui.label("Nobody says exactly that. These are the nearest words.");
        } else {
            ui.weak(format!(
                "{} found · Enter steps through matches",
                self.rows.len()
            ));
        }
        let height = ui
            .spacing()
            .interact_size
            .y
            .max(ui.text_style_height(&egui::TextStyle::Button) + 8.0);
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("speech_results")
            .auto_shrink([false, false]);
        let stride = height + ui.spacing().item_spacing.y;
        let visible = (ui.available_height() / stride) as usize;
        // The first pass can precede a text zoom. Keep the selection in view when the
        // panel shrinks, without fighting manual scroll on subsequent frames.
        if visible < self.visible_rows && self.scroll_to.is_none() {
            self.scroll_to = self.selected;
        }
        self.visible_rows = visible;
        if let Some(i) = self.scroll_to.take() {
            scroll = scroll.vertical_scroll_offset(i as f32 * stride);
        }
        scroll.show_rows(ui, height, self.rows.len(), |ui, rows| {
            for i in rows {
                let r = &self.rows[i];
                let mut label = egui::text::LayoutJob::default();
                let font = egui::TextStyle::Button.resolve(ui.style());
                let mut append = |s: &str, color| {
                    label.append(s, 0.0, egui::TextFormat::simple(font.clone(), color))
                };
                append(&format!("{}   ", fine_clock(r.from)), theme::ACCENT);
                for j in r.context.clone() {
                    let color = if r.words.contains(&j) {
                        theme::TEXT
                    } else {
                        theme::TEXT_MUTED
                    };
                    if j != r.context.start {
                        append(" ", color);
                    }
                    append(&t.words[j].text, color);
                }
                let row = egui::Button::selectable(self.selected == Some(i), label)
                    .truncate()
                    .min_size(egui::vec2(ui.available_width(), height));
                if ui
                    .add(row)
                    .on_hover_ui(|ui| {
                        ui.label(quote(t, r));
                    })
                    .clicked()
                {
                    self.selected = Some(i);
                    self.scroll_to = Some(i);
                    action = Some(Action::Seek);
                }
            }
        });
        action
    }
}

fn quote(t: &Transcript, r: &SpeechRange) -> String {
    t.words[r.words.clone()]
        .iter()
        .map(|w| w.text.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

impl Studio {
    pub(super) fn find_speech(&mut self, ctx: &egui::Context) {
        self.expanded_preview = false;
        self.browse.tab = Tab::Captions;
        self.browse.captions.part = captions::Part::Lines;
        self.browse.captions.speech.confirming = false;
        ctx.memory_mut(|m| m.request_focus(egui::Id::unique(SEARCH)));
    }

    pub(super) fn speech_ui(&mut self, ui: &mut egui::Ui) {
        let Some(doc) = &self.document else { return };
        if self.style_trial.is_some() {
            ui.label("Apply or cancel the style preview before reviewing speech.");
            return;
        }
        if let Some(action) = self
            .browse
            .captions
            .speech
            .show(ui, doc, self.playback.playing)
            && let Err(e) = self.speech_action(action, ui.ctx())
        {
            self.notice(format!("{e:#}"));
        }
    }

    fn speech_action(&mut self, action: Action, ctx: &egui::Context) -> Result<()> {
        let commit = matches!(action, Action::Cut | Action::Ask);
        if commit {
            self.browse.captions.speech.confirming = false;
            self.apply(inspector::take_draft(ctx));
            self.reload_external(false)?;
        }
        let Some(doc) = &self.document else {
            return Ok(());
        };
        let r = if commit {
            match self.browse.captions.speech.checked_range(doc) {
                Ok(r) => r,
                Err(e) => {
                    self.browse.captions.speech.revision = None;
                    return Err(e);
                }
            }
        } else {
            let Some(r) = self.browse.captions.speech.range(doc.revision) else {
                return Ok(());
            };
            r
        };
        let (from, to) = (r.from, r.to);
        self.timeline.reveal(from);
        match action {
            Action::Seek => self.seek(from),
            Action::Listen if self.playback.playing => self.toggle_play(ctx),
            Action::Listen => {
                self.playhead = (from - 0.4).max(0.0);
                self.preview_due = None;
                self.playback.request(
                    &doc.project,
                    doc.dir(),
                    self.playhead,
                    self.preview_size,
                    playback::Mode::Audition { until: to + 0.4 },
                    ctx,
                );
            }
            Action::Cut => {
                let revision = doc.revision;
                self.apply(vec![Op::CutRange { from, to }]);
                if self
                    .document
                    .as_ref()
                    .is_some_and(|doc| doc.revision != revision)
                {
                    self.seek(from);
                    self.post_status(
                        StatusKind::Success,
                        format!("Cut {:.2} s from every track. Undo restores it.", to - from),
                    );
                }
            }
            Action::Ask => {
                if self.note_draft.at.is_some() || !self.services.prompt.trim().is_empty() {
                    self.ask.show();
                    self.post_status(
                        StatusKind::Warning,
                        "Send or clear what is in the box first.",
                    );
                    return Ok(());
                }
                let (t, _) = self
                    .browse
                    .captions
                    .speech
                    .recording
                    .as_ref()
                    .expect("checked recording");
                let track = if doc
                    .project
                    .main()
                    .items
                    .iter()
                    .any(|it| it.clip().is_some_and(|c| c.asset == t.asset))
                {
                    TrackKind::Main
                } else {
                    TrackKind::Audio
                };
                let targets: HashSet<_> = doc
                    .project
                    .tracks
                    .iter()
                    .filter(|tr| !tr.hidden && tr.kind == track)
                    .flat_map(|tr| &tr.items)
                    .filter(|item| {
                        item.start < to
                            && item.end() > from
                            && item.clip().is_some_and(|c| c.asset == t.asset)
                    })
                    .map(|item| item.id.clone())
                    .collect();
                anyhow::ensure!(
                    !targets.is_empty(),
                    "Show the recording’s track to pin this line."
                );
                self.services.prompt = format!(
                    "Spoken line at {from:.3}–{to:.3} s: {}. ",
                    json!(quote(t, r))
                );
                self.selection = targets;
                self.seek(from);
                self.begin_note(None, ctx);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use veecut_engine::transcript::TranscriptWord;

    /// Use a disposable copy of the built-in Auto-edit sample in its workspace.
    /// This walk never sends a note or saves the edit.
    #[test]
    #[ignore = "needs VEECUT_PLAY_PROJECT pointing at the edited sample and an audio device"]
    fn audition_a_repeat_pin_cut_and_undo() {
        use egui::{Event, Key, Modifiers};
        let path = PathBuf::from(std::env::var_os("VEECUT_PLAY_PROJECT").unwrap());
        let mut studio = Studio::new(StudioOptions {
            workspace: path.ancestors().nth(3).unwrap().to_owned(),
            project: Some(path),
        })
        .unwrap();
        let before = studio.document.as_ref().unwrap().project.clone();
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let key = |key, modifiers| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        let frame = |studio: &mut Studio, events: Vec<Event>| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(960.0, 320.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    studio.shortcuts(&ctx);
                    studio.browser(ui, side_panel::columns(960.0).0);
                    studio.caption_dialog(&ctx);
                },
            );
            output.textures_delta.clear();
            output
        };
        let click = |studio: &mut Studio, text: &str| {
            let output = frame(studio, vec![]);
            let pos = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(t) if t.galley.text() == text => {
                        Some(egui::Rect::from_min_size(t.pos, t.galley.size()).center())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing {text}"));
            let button = |pressed| Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            frame(studio, vec![Event::PointerMoved(pos), button(true)]);
            frame(studio, vec![button(false)]);
        };
        frame(
            &mut studio,
            vec![key(
                Key::F,
                Modifiers {
                    shift: true,
                    ..Modifiers::COMMAND
                },
            )],
        );
        frame(&mut studio, vec![Event::Text("you".into())]);
        assert_eq!(studio.browse.captions.speech.rows.len(), 4);
        for shift in [false, false, false, true] {
            frame(
                &mut studio,
                vec![key(
                    Key::Enter,
                    Modifiers {
                        shift,
                        ..Modifiers::NONE
                    },
                )],
            );
            frame(
                &mut studio,
                vec![Event::Key {
                    key: Key::Enter,
                    physical_key: None,
                    pressed: false,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                }],
            );
        }
        assert_eq!(studio.browse.captions.speech.selected, Some(1));
        assert!((studio.playhead - 4.78).abs() < 1.0 / 30.0);
        click(&mut studio, "Play line");
        let mut ready = false;
        loop {
            match studio
                .playback
                .events
                .recv_timeout(Duration::from_secs(5))
                .unwrap_or_else(|e| {
                    panic!(
                        "{e}: ready={ready}, position={:?}, paused={:?}, mixing={}",
                        studio.playback.position(),
                        studio.playback.player.as_ref().map(|p| p.is_paused()),
                        studio.playback.preparing_audio()
                    )
                }) {
                playback::Event::Ready(_, player, from) => {
                    assert!((from - 4.38).abs() < 1e-6);
                    studio.playback.player = Some(player);
                    studio.playback.from = from;
                    ready = true;
                }
                playback::Event::End(_, at) => {
                    assert!(ready && (at - 5.4).abs() < 1e-6);
                    let cache = studio.document.as_ref().unwrap().dir().join(".cache");
                    let prefix = format!(".preview-{}-", std::process::id());
                    assert!(
                        !std::fs::read_dir(cache).unwrap().any(|file| {
                            file.unwrap()
                                .file_name()
                                .to_string_lossy()
                                .starts_with(&prefix)
                        }),
                        "the audition must release its temporary files before End"
                    );
                    break;
                }
                playback::Event::Error(_, error) => panic!("{error}"),
            }
        }
        studio.playback.stop();
        click(&mut studio, "Ask");
        assert!(studio.services.prompt.contains("4.780–5.000"));
        assert_eq!(studio.note_draft.items(), ["clip-2"]);
        assert!(studio.notes.rows.is_empty());
        click(&mut studio, "Cut…");
        assert_eq!(studio.document.as_ref().unwrap().project, before);
        click(&mut studio, "Cut this part");
        let doc = studio.document.as_ref().unwrap();
        assert!((doc.project.duration() - before.duration() + 0.22).abs() < 1e-6);
        studio.undo(false);
        assert_eq!(studio.document.as_ref().unwrap().project, before);

        let ti = before.track_of_kind(TrackKind::Captions).unwrap();
        studio.apply(vec![
            Op::Duplicate {
                item: "clip-1".into(),
            },
            Op::Set {
                path: format!("/tracks/{ti}/items/0/words/0/text"),
                value: json!("Greetings,"),
            },
            Op::Set {
                path: format!("/tracks/{ti}/items/1/words/0/text"),
                value: json!("corrected"),
            },
        ]);
        let duplicated = studio.document.as_ref().unwrap().project.clone();
        let pages = |p: &Project| {
            p.tracks[p.track_of_kind(TrackKind::Captions).unwrap()]
                .items
                .len()
        };
        let review = |studio: &mut Studio| {
            click(studio, "Rebuild from speech…");
            let start = Instant::now();
            while !studio.caption_review.as_ref().unwrap().ready() {
                frame(studio, vec![]);
                assert!(start.elapsed() < Duration::from_secs(10));
                thread::yield_now();
            }
            frame(studio, vec![]);
            frame(studio, vec![]);
        };
        click(&mut studio, "Words");
        frame(&mut studio, vec![]);
        review(&mut studio);
        frame(&mut studio, vec![key(Key::Escape, Modifiers::NONE)]);
        assert!(studio.caption_review.is_none());
        assert_eq!(studio.document.as_ref().unwrap().project, duplicated);
        frame(&mut studio, vec![]);
        review(&mut studio);
        click(&mut studio, "Keep all matching");
        click(&mut studio, "Use transcript");
        click(&mut studio, "Cancel");
        assert_eq!(studio.document.as_ref().unwrap().project, duplicated);
        frame(&mut studio, vec![]);
        review(&mut studio);
        click(&mut studio, "Keep");
        click(&mut studio, "Rebuild captions");
        let rebuilt = &studio.document.as_ref().unwrap().project;
        assert!(pages(rebuilt) > pages(&duplicated));
        let srt = veecut_engine::captions::to_srt(rebuilt);
        assert_eq!(srt.matches("Greetings,").count(), 1);
        assert!(!srt.contains("corrected"));
        assert!(studio.caption_review.is_none());
        studio.undo(false);
        assert_eq!(studio.document.as_ref().unwrap().project, duplicated);
        studio.undo(false);
        assert_eq!(studio.document.as_ref().unwrap().project, before);
    }

    #[test]
    fn speech_review_tracks_one_occurrence_and_invalidates_stale_cuts() {
        let dir = tempfile::tempdir().unwrap();
        let mut project = Project::new("Speech", VideoKind::default(), Canvas::square());
        project.assets.push(Asset {
            id: "voice".into(),
            path: "source.mp4".into(),
            kind: AssetKind::Video,
            role: AssetRole::Source,
            duration: 6.0,
            width: 320,
            height: 320,
            fps: 30.0,
            has_audio: true,
        });
        for id in ["take1", "take2"] {
            let start = project.duration();
            project.main_mut().items.push(Item::new(
                id,
                start,
                3.0,
                ItemBody::Clip(Clip::new("voice", 0.0)),
            ));
        }
        let mut doc = Document {
            project,
            path: dir.path().join(PROJECT_FILE),
            modified: None,
            base: [0; 32],
            locked: None,
            dirty: None,
            revision: 0,
            undo: Vec::new(),
            redo: Vec::new(),
        };
        let mut speech = Speech {
            query: "hey".into(),
            ..Speech::default()
        };
        speech.refresh(&doc);
        assert!(speech.rows.is_empty() && speech.checked_range(&doc).is_err());
        let mut t = Transcript {
            asset: "voice".into(),
            provider: "test".into(),
            duration: 6.0,
            language: None,
            words: vec![TranscriptWord {
                text: "Hey!".into(),
                start: 1.125,
                end: 1.5,
                confidence: None,
            }],
        };
        let main = dir.path().join("transcript.json");
        t.save(&main).unwrap();
        speech.checked = None;
        speech.refresh(&doc);
        assert!(
            speech.checked_range(&doc).is_err(),
            "no implicit choice among repeats"
        );
        speech.step(true);
        let r = speech.checked_range(&doc).unwrap();
        assert_eq!((r.from, r.to), (4.125, 4.5));
        let op = Op::CutRange {
            from: r.from,
            to: r.to,
        };
        speech.step(false);
        assert_eq!(speech.checked_range(&doc).unwrap().from, 1.125);
        speech.step(false);
        t.words[0].start = 0.125;
        t.save(&main).unwrap();
        assert!(speech.checked_range(&doc).is_err());
        t.words[0].start = 1.125;
        t.save(&main).unwrap();
        speech.confirming = true;
        doc.apply(&[op]).unwrap();
        assert!(speech.checked_range(&doc).is_err());
        speech.refresh(&doc);
        assert!(!speech.confirming && speech.selected.is_none());
        assert_eq!(speech.rows.len(), 1);
        assert_eq!(speech.rows[0].from, 1.125);
        assert_eq!(doc.project.duration(), 5.625);
        assert_eq!(doc.undo.len(), 1);
        assert_eq!(doc.undo[0].duration(), 6.0);

        t.asset = "different".into();
        t.save(&dir.path().join("transcript-other.json")).unwrap();
        speech.checked = None;
        speech.refresh(&doc);
        speech.source = 1;
        speech.revision = None;
        speech.refresh(&doc);
        assert!(speech.error.is_some() && speech.rows.is_empty());
    }
}
