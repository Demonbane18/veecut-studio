//! The Guide tab: six steps from a recording to an exported video. Each step's state comes from
//! what Studio already knows, so nobody ticks anything off by hand. On the welcome screen the
//! first two steps are the new-edit form itself; this tab and the status-bar line take over once
//! a project is open.
use veecut_engine::config::Config;

use super::*;
use crate::notes::State;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Add,
    AutoEdit,
    Watch,
    Review,
    Ask,
    Export,
}

const STEPS: [Step; 6] = [
    Step::Add,
    Step::AutoEdit,
    Step::Watch,
    Step::Review,
    Step::Ask,
    Step::Export,
];

impl Step {
    fn heading(self, playing: bool) -> String {
        let title = if self == Step::Watch && playing {
            "Playing the draft"
        } else {
            self.title()
        };
        format!("Step {} of {}: {title}", self as usize + 1, STEPS.len())
    }

    fn title(self) -> &'static str {
        match self {
            Step::Add => "Add your recording",
            Step::AutoEdit => "Let VeeCut make the first cut",
            Step::Watch => "Play the draft",
            Step::Review => "Check what VeeCut was unsure about",
            Step::Ask => "Ask for a change",
            Step::Export => "Export your video",
        }
    }
}

/// Everything the guide reads; built by Studio each frame from fields it already has.
#[derive(Default)]
pub(crate) struct Facts<'a> {
    /// A recording is chosen, or a project is open.
    pub has_source: bool,
    /// The open project has something to play.
    pub has_draft: bool,
    /// The first line of what Auto-edit did, shown under its step.
    pub first_cut: Option<&'a str>,
    pub watched: bool,
    pub playing: bool,
    pub pending_reviews: usize,
    /// The draft stored an auto-edit receipt. Older drafts have none.
    pub review_saved: bool,
    /// An agent note finished, or the draft was edited.
    pub changed: bool,
    /// An agent, or one of its backups, can take a note.
    pub agent_ready: bool,
    pub ask_skipped: bool,
    pub exported: bool,
}

pub(crate) enum Act {
    Play,
    ShowReviews,
    FindSpeech,
    TryPrompt,
    SetUpAgent,
    SkipAsk,
    ShowStyles,
    Export,
    PreviousExports,
    OpenVideo,
    ShowFolder,
    Hide,
}

const TRY_PROMPT: &str = crate::notes::EXAMPLE_PROMPTS[0];

pub(crate) fn done(step: Step, facts: &Facts) -> bool {
    match step {
        Step::Add => facts.has_source,
        Step::AutoEdit => facts.has_draft,
        Step::Watch => facts.watched,
        // Not before Watch, even when this draft has no open notes.
        Step::Review => facts.watched && facts.pending_reviews == 0,
        Step::Ask => facts.changed || facts.ask_skipped,
        Step::Export => facts.exported,
    }
}

/// The first step not done. None once all six are.
pub(crate) fn current(facts: &Facts) -> Option<Step> {
    STEPS.into_iter().find(|&step| !done(step, facts))
}

/// The current step and its button first, so they stay in view in a small window, then the end
/// card once all are done, then every step with its check box under a fold. `saved` is the
/// exported video.
pub(crate) fn ui(ui: &mut egui::Ui, facts: &Facts, saved: Option<&Path>) -> Option<Act> {
    let next = current(facts);
    let mut act = None;
    ui.horizontal_wrapped(|ui| {
        ui.heading("Your first video");
        if ui
            .link(egui::RichText::new("Hide the guide").small())
            .clicked()
        {
            act = Some(Act::Hide);
        }
    });
    if let Some(step) = next {
        ui.strong(step.heading(facts.playing));
        if let Some(chosen) = next_ui(ui, step, facts) {
            act = Some(chosen);
        }
    } else {
        ui.strong(match saved.and_then(Path::parent) {
            Some(folder) => format!("Your video is saved in {}.", folder.display()),
            None => "Your video is saved.".to_owned(),
        });
        ui.horizontal_wrapped(|ui| {
            if saved.is_some() {
                if ui.button("Open video").clicked() {
                    act = Some(Act::OpenVideo);
                }
                if ui.button("Show in folder").clicked() {
                    act = Some(Act::ShowFolder);
                }
                if ui.button("Previous exports").clicked() {
                    act = Some(Act::PreviousExports);
                }
            }
        });
    }
    egui::CollapsingHeader::new("All steps")
        .default_open(false)
        .show(ui, |ui| {
            for (index, step) in STEPS.into_iter().enumerate() {
                let mut checked = done(step, facts);
                ui.horizontal(|ui| {
                    ui.add_enabled(false, egui::Checkbox::without_text(&mut checked));
                    let title = format!("{}. {}", index + 1, step.title());
                    ui.add(egui::Label::new(title).wrap());
                });
                if step == Step::AutoEdit
                    && checked
                    && let Some(line) = facts.first_cut
                {
                    ui.indent(step.title(), |ui| {
                        ui.weak(line);
                    });
                } else if step == Step::Review && checked && facts.has_draft {
                    ui.indent(step.title(), |ui| {
                        ui.weak(if facts.review_saved {
                            "Nothing to check on this draft."
                        } else {
                            "No review information saved."
                        });
                    });
                }
            }
        });
    act
}

/// What to do on the current step, with its one button.
fn next_ui(ui: &mut egui::Ui, step: Step, facts: &Facts) -> Option<Act> {
    match step {
        // These happen in the welcome screen's form; an open project only stops here when it
        // has nothing to play.
        Step::Add | Step::AutoEdit => {
            ui.label(
                "This project has no video yet. Press Projects at the top, then start a new edit \
                 from your recording.",
            );
            None
        }
        Step::Watch => {
            if facts.playing {
                ui.label("Watch the first few seconds. Press Space to pause and check a frame.");
            } else {
                ui.label("Press Space or Play to watch your draft. The blocks below the picture show your clips in order.");
            }
            ui.button(if facts.playing { "Pause" } else { "Play" })
                .clicked()
                .then_some(Act::Play)
        }
        Step::Review => {
            let count = facts.pending_reviews;
            let notes = if count == 1 { "note" } else { "notes" };
            ui.label(format!(
                "Check {count} {notes} from the first cut. Dismiss each one when you’re happy with the edit."
            ));
            let reviews = ui.button("Review notes").clicked();
            ui.label("Not sure which take to keep? Find the words and play each match.");
            let speech = ui.button("Find speech").clicked();
            reviews
                .then_some(Act::ShowReviews)
                .or(speech.then_some(Act::FindSpeech))
        }
        Step::Ask => {
            let act = if facts.agent_ready {
                ui.label(
                    "Type what you want in plain words, for example: Make the captions bigger. \
                     To point at something, pause and drag a circle on the picture first. You \
                     can undo any change the agent makes.",
                );
                ui.button(format!("Try: {TRY_PROMPT}"))
                    .clicked()
                    .then_some(Act::TryPrompt)
            } else {
                ui.label(
                    "Changes in plain words need a coding agent, and none is ready on this \
                     computer. OpenCode is free and needs no account.",
                );
                ui.button("Set up an agent")
                    .clicked()
                    .then_some(Act::SetUpAgent)
            };
            ui.label("Or edit it yourself. Find a spoken line to cut, pick a look, or click any block on the timeline.");
            let speech = ui.button("Find speech").clicked();
            let styles = ui.button("Pick a look").clicked();
            let skip = ui.small_button("Skip this step").clicked();
            act.or(speech.then_some(Act::FindSpeech))
                .or(styles.then_some(Act::ShowStyles))
                .or(skip.then_some(Act::SkipAsk))
        }
        Step::Export => {
            ui.label(
                "Press Export, keep Best quality, and choose where to save. VeeCut checks the \
                 finished file and tells you if something looks wrong.",
            );
            ui.horizontal_wrapped(|ui| {
                let export = ui.button("Export").clicked();
                let previous = ui.button("Previous exports").clicked();
                export
                    .then_some(Act::Export)
                    .or(previous.then_some(Act::PreviousExports))
            })
            .inner
        }
    }
}

/// What the guide remembers for this session beyond what Studio already knows.
pub(super) struct Guide {
    /// `[studio] guide` in config.toml.
    pub(super) on: bool,
    /// Playback went past three seconds, or to the end.
    pub(super) watched: bool,
    pub(super) ask_skipped: bool,
    /// The last exported video, kept when Export starts over.
    pub(super) exported: Option<PathBuf>,
}

impl Guide {
    pub(super) fn load() -> Self {
        Self::new(Config::load().map_or(true, |config| config.studio.guide))
    }

    pub(super) fn new(on: bool) -> Self {
        Guide {
            on,
            watched: false,
            ask_skipped: false,
            exported: None,
        }
    }
}

impl Studio {
    pub(super) fn guide_facts(&self) -> Facts<'_> {
        let doc = self.document.as_ref();
        let (pending_reviews, review_saved) = doc
            .map(|doc| review_counts(&doc.project))
            .unwrap_or((0, false));
        Facts {
            has_source: self.new_source.is_some() || doc.is_some(),
            has_draft: doc.is_some_and(|doc| doc.project.duration() > 0.0),
            first_cut: doc.and_then(|doc| inspector::summary(&doc.project).next()),
            watched: self.guide.watched,
            playing: self.playback.playing,
            pending_reviews,
            review_saved,
            changed: doc.is_some_and(|doc| !doc.undo.is_empty())
                || self.notes.rows.iter().any(|note| note.state == State::Done),
            // While the first check runs, assume an agent will be ready rather than say none is.
            agent_ready: !self.services.agents_ready()
                || self
                    .services
                    .note_disabled_reason(self.services.agent)
                    .is_none(),
            ask_skipped: self.guide.ask_skipped,
            exported: self.guide.exported.is_some(),
        }
    }

    /// The status bar's line naming the current step, such as "Step 3 of 6: Play the draft".
    /// "Show guide" while it is hidden and a project is open. None on the welcome screen, or
    /// once every step is done.
    pub(super) fn guide_line(&self) -> Option<String> {
        if self.document.is_none() {
            return None;
        }
        if !self.guide.on {
            return Some("Show guide".into());
        }
        let facts = self.guide_facts();
        Some(current(&facts)?.heading(facts.playing))
    }

    pub(super) fn guide_act(&mut self, act: Act, ctx: &egui::Context) {
        match act {
            Act::Play => self.toggle_play(ctx),
            Act::ShowReviews => self.right_tab = RightTab::Review(Review::Draft),
            Act::FindSpeech => self.find_speech(ctx),
            Act::TryPrompt => {
                self.services.prompt = TRY_PROMPT.into();
                if self.inline_prompt(ctx) {
                    ctx.memory_mut(|memory| memory.request_focus(RightTab::Guide.prompt_id()));
                } else {
                    self.right_tab = RightTab::Agent;
                    self.focus_note = true;
                }
            }
            Act::SetUpAgent => self.right_tab = RightTab::Agent,
            Act::SkipAsk => self.guide.ask_skipped = true,
            Act::ShowStyles => self.tab = Tab::Styles,
            Act::Export => self.open_export(),
            Act::PreviousExports => self.open_export_history(),
            Act::OpenVideo => {
                if let Some(path) = &self.guide.exported
                    && let Err(error) = open::that(path)
                {
                    self.notice(format!("Could not open the video: {error}"));
                }
            }
            Act::ShowFolder => {
                if let Some(path) = &self.guide.exported
                    && let Err(error) = export::reveal(path)
                {
                    self.notice(format!("{error:#}"));
                }
            }
            Act::Hide => self.hide_guide(),
        }
    }

    /// Hides the guide now and in later sessions. Saves `[studio] guide = false` the way the
    /// Agent tab saves its choices: read config.toml fresh, change it, write it back.
    fn hide_guide(&mut self) {
        self.guide.on = false;
        if self.right_tab == RightTab::Guide {
            self.right_tab = RightTab::Inspector;
        }
        self.save_guide_flag(false);
    }

    /// Brings the guide back in this session and later ones. The status bar calls this when
    /// its link says "Show guide".
    pub(super) fn show_guide(&mut self) {
        self.right_tab = RightTab::Guide;
        if self.guide.on {
            return;
        }
        self.guide.on = true;
        self.save_guide_flag(true);
    }

    fn save_guide_flag(&mut self, on: bool) {
        let saved = Config::load().and_then(|mut config| {
            config.studio.guide = on;
            config.save()
        });
        if let Err(error) = saved {
            let which = if on { "shown" } else { "hidden" };
            let back = if on {
                "stays hidden next time"
            } else {
                "comes back next time"
            };
            self.notice(format!(
                "Could not save that the guide is {which}, so it {back}: {error:#}"
            ));
        }
    }
}

fn review_counts(project: &Project) -> (usize, bool) {
    (
        inspector::pending_reviews(project).count(),
        project.markers.iter().any(|marker| {
            marker.at == AUTO_REVIEW_AT
                && (marker.note.starts_with(AUTO_SUMMARY_PREFIX)
                    || marker.note.starts_with(AUTO_REVIEW_PREFIX))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_complete_in_order_from_what_studio_knows() {
        let mut facts = Facts {
            pending_reviews: 2,
            agent_ready: true,
            ..Facts::default()
        };
        // Each fact finishes its step and moves the guide to the next one.
        assert_eq!(current(&facts), Some(Step::Add));
        facts.has_source = true;
        assert_eq!(current(&facts), Some(Step::AutoEdit));
        facts.has_draft = true;
        assert_eq!(current(&facts), Some(Step::Watch));
        facts.watched = true;
        assert_eq!(current(&facts), Some(Step::Review));
        facts.pending_reviews = 0;
        assert_eq!(current(&facts), Some(Step::Ask));
        facts.ask_skipped = true;
        assert_eq!(current(&facts), Some(Step::Export));
        facts.exported = true;
        assert_eq!(current(&facts), None);
        assert!(STEPS.iter().all(|&step| done(step, &facts)));

        // A finished note or an edit completes asking as well as skipping does; whether an agent
        // is ready only changes what the step says.
        for (changed, skipped, agent_ready, asked) in [
            (false, false, true, false),
            (false, false, false, false),
            (true, false, false, true),
            (false, true, true, true),
        ] {
            let facts = Facts {
                changed,
                ask_skipped: skipped,
                agent_ready,
                ..Facts::default()
            };
            assert_eq!(done(Step::Ask, &facts), asked);
        }

        // Review waits for Watch. An earlier step left open still comes first.
        assert!(!done(Step::Review, &Facts::default()));
        assert!(done(
            Step::Review,
            &Facts {
                watched: true,
                ..Facts::default()
            }
        ));
        let skipped_ahead = Facts {
            has_source: true,
            watched: true,
            exported: true,
            ..Facts::default()
        };
        assert_eq!(current(&skipped_ahead), Some(Step::AutoEdit));
    }

    #[test]
    fn watch_step_offers_pause_only_while_playing() {
        let ctx = egui::Context::default();
        for playing in [false, true, false] {
            let facts = Facts {
                has_source: true,
                has_draft: true,
                playing,
                ..Facts::default()
            };
            let mut output = ctx.run_ui(Default::default(), |panel| {
                ui(panel, &facts, None);
            });
            output.textures_delta.clear();
            let has = |text: &str| {
                output
                    .shapes
                    .iter()
                    .any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == text))
            };
            assert_eq!(has("Pause"), playing);
            assert_eq!(has("Play"), !playing);
            assert_eq!(has("Step 3 of 6: Playing the draft"), playing);
        }
    }

    #[test]
    fn a_cli_draft_review_appears_in_the_guide() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace {
            root: tmp.path().into(),
        };
        let (dir, _) = ws
            .create_project("cli", VideoKind::TalkingHeadShort, Canvas::vertical())
            .unwrap();
        let review = "Automatic hook: \"Hi!\". Check that it works as the opener.".to_string();
        veecut_engine::recipes::save_edit_receipt(
            &ws,
            &dir,
            &["Cut 4 pauses: 28.0s to 17.6s".into()],
            &[review],
        )
        .unwrap();
        // A second save, as Studio does after edit, must not duplicate the notes.
        veecut_engine::recipes::save_edit_receipt(
            &ws,
            &dir,
            &["Cut 4 pauses: 28.0s to 17.6s".into()],
            &["Automatic hook: \"Hi!\". Check that it works as the opener.".into()],
        )
        .unwrap();
        let project = Project::load(&dir.join(PROJECT_FILE)).unwrap();
        let (pending, saved) = review_counts(&project);
        assert!(saved);
        assert_eq!(pending, 1);
        let stored = inspector::pending_reviews(&project).next().unwrap().1;
        assert!(stored.note.contains("Automatic hook"));
        let before_watch = Facts {
            has_source: true,
            has_draft: true,
            watched: false,
            pending_reviews: pending,
            review_saved: saved,
            ..Facts::default()
        };
        assert!(!done(Step::Review, &before_watch));
        assert_eq!(current(&before_watch), Some(Step::Watch));
        let after_watch = Facts {
            watched: true,
            ..before_watch
        };
        assert!(!done(Step::Review, &after_watch));
        assert_eq!(current(&after_watch), Some(Step::Review));
    }
}
