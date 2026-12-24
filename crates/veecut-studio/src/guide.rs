//! First steps: from a recording to an exported video in six, in a small panel under Help. What
//! is done comes from what Studio already knows, so nobody ticks anything off by hand.
use veecut_engine::config::Config;

use super::*;
use crate::{icons::Icon, kit, notes::State};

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
    fn title(self) -> &'static str {
        match self {
            Step::Add => "Add your recording",
            Step::AutoEdit => "Make the first cut",
            Step::Watch => "Play it",
            Step::Review => "Check what VeeCut was unsure about",
            Step::Ask => "Ask for a change",
            Step::Export => "Export your video",
        }
    }
}

/// Everything the steps read; built by Studio each frame from fields it already has.
#[derive(Default)]
pub(crate) struct Facts {
    /// A recording is chosen, or a project is open.
    pub has_source: bool,
    /// The open project has something to play.
    pub has_draft: bool,
    pub watched: bool,
    pub playing: bool,
    pub pending_reviews: usize,
    /// A request was carried out, or the draft was edited.
    pub changed: bool,
    pub has_agent: bool,
    pub ask_skipped: bool,
    pub exported: bool,
}

pub(crate) enum Act {
    ShowMedia,
    Play,
    ShowReviews,
    TryPrompt,
    ChooseAgent,
    SkipAsk,
    Export,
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

/// The steps in a column, the current one with its buttons. The finished video's buttons come
/// last.
pub(crate) fn ui(ui: &mut egui::Ui, facts: &Facts) -> Option<Act> {
    let next = current(facts);
    let mut act = None;
    ui.heading("First steps");
    ui.spacing_mut().item_spacing.y = 4.0;
    for step in STEPS {
        let now = next == Some(step);
        let (icon, ink) = if done(step, facts) {
            let check = Icon::CHECK_CIRCLE.filled(true).tint(theme::OK);
            (check, theme::TEXT_MUTED)
        } else if now {
            (Icon::CIRCLE.tint(theme::ACCENT), theme::TEXT)
        } else {
            (Icon::CIRCLE.tint(theme::TEXT_FAINT), theme::TEXT_MUTED)
        };
        ui.horizontal(|ui| {
            ui.spacing_mut().interact_size.y = 0.0;
            let (rect, _) = ui.allocate_exact_size(egui::vec2(18.0, 22.0), egui::Sense::hover());
            icon.paint(ui.painter(), rect.center(), ink);
            ui.add(egui::Label::new(egui::RichText::new(step.title()).color(ink)).truncate());
        });
        if now {
            ui.horizontal_wrapped(|ui| {
                ui.add_space(26.0);
                act = buttons(ui, step, facts);
            });
            ui.add_space(4.0);
        }
    }
    if next.is_none() {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if ui.add(kit::filled((Icon::PLAY, "Open video"))).clicked() {
                act = Some(Act::OpenVideo);
            }
            if ui.button((Icon::FOLDER_OPEN, "Show file")).clicked() {
                act = Some(Act::ShowFolder);
            }
        });
    }
    act
}

fn buttons(ui: &mut egui::Ui, step: Step, facts: &Facts) -> Option<Act> {
    let lead = |ui: &mut egui::Ui, icon: Icon, word: &str, act: Act| {
        ui.add(kit::filled((icon, word))).clicked().then_some(act)
    };
    match step {
        Step::Add | Step::AutoEdit => lead(ui, Icon::FILM_STRIP, "Open Media", Act::ShowMedia),
        Step::Watch if facts.playing => lead(ui, Icon::PAUSE, "Pause", Act::Play),
        Step::Watch => lead(ui, Icon::PLAY, "Play", Act::Play),
        Step::Review => {
            let words = format!("{} to check", facts.pending_reviews);
            lead(ui, Icon::LIST_CHECKS, &words, Act::ShowReviews)
        }
        Step::Ask => {
            let ask = if facts.has_agent {
                lead(ui, Icon::LIGHTNING, TRY_PROMPT, Act::TryPrompt)
            } else {
                lead(ui, Icon::ROBOT, "Connect an agent", Act::ChooseAgent)
            };
            let skip = ui.add(kit::quiet("Skip")).clicked();
            ask.or(skip.then_some(Act::SkipAsk))
        }
        Step::Export => lead(ui, Icon::EXPORT, "Export", Act::Export),
    }
}

/// What the steps remember for this session beyond what Studio already knows.
pub(super) struct Guide {
    /// `[studio] guide` in config.toml: the steps open by themselves with a new first cut.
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
    pub(super) fn guide_facts(&self) -> Facts {
        let doc = self.document.as_ref();
        let done = |note: &notes::Note| note.state == State::Done;
        Facts {
            has_source: self.new_source.is_some() || doc.is_some(),
            has_draft: doc.is_some_and(|doc| doc.project.duration() > 0.0),
            watched: self.guide.watched,
            playing: self.playback.playing,
            pending_reviews: doc.map_or(0, |doc| inspector::pending_reviews(&doc.project).count()),
            changed: doc.is_some_and(|doc| !doc.undo.is_empty())
                || self.notes.rows.iter().any(done),
            has_agent: self.services.agent.is_some(),
            ask_skipped: self.guide.ask_skipped,
            exported: self.guide.exported.is_some(),
        }
    }

    /// The panel under Help: the steps, then what VeeCut did to the recording.
    pub(super) fn steps_ui(&mut self, ui: &mut egui::Ui) -> Option<Act> {
        let doc = self.document.as_ref()?;
        kit::scroll(ui, "steps", 460.0, |ui| {
            let act = self::ui(ui, &self.guide_facts());
            inspector::receipt(ui, &doc.project);
            let hide = self.guide.on && ui.add(kit::quiet("Don't open by itself")).clicked();
            act.or(hide.then_some(Act::Hide))
        })
    }

    pub(super) fn guide_act(&mut self, act: Act, ctx: &egui::Context) {
        match act {
            Act::ShowMedia => self.browse.tab = Tab::Media,
            Act::Play => self.toggle_play(ctx),
            Act::ShowReviews => {
                self.menus.steps = false;
                self.menus.review = true;
            }
            Act::TryPrompt => {
                self.services.prompt = TRY_PROMPT.into();
                self.open_ask(ctx);
            }
            Act::ChooseAgent => self.services.open_connections(None),
            Act::SkipAsk => self.guide.ask_skipped = true,
            Act::Export => self.open_export(),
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
            Act::Hide => {
                self.menus.steps = false;
                self.guide.on = false;
                self.save_setting(|config| config.studio.guide = false);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_complete_in_order_from_what_studio_knows() {
        let mut facts = Facts {
            pending_reviews: 2,
            has_agent: true,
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
        // is connected only changes what the step says.
        for (changed, skipped, has_agent, asked) in [
            (false, false, true, false),
            (false, false, false, false),
            (true, false, false, true),
            (false, true, true, true),
        ] {
            let facts = Facts {
                changed,
                ask_skipped: skipped,
                has_agent,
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
    fn the_step_to_play_offers_pause_only_while_playing() {
        let mut stage = crate::testing::Stage::new([400.0, 400.0]);
        for playing in [false, true, false] {
            let facts = Facts {
                has_source: true,
                has_draft: true,
                playing,
                ..Facts::default()
            };
            stage.settle(|panel| {
                ui(panel, &facts);
            });
            let has = |name| crate::testing::find(&stage.parts, name).is_some();
            assert_eq!((has("Pause"), has("Play")), (playing, !playing));
        }
    }

    #[test]
    fn what_a_first_cut_was_unsure_about_waits_until_it_was_watched() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace {
            root: tmp.path().into(),
        };
        let (dir, _) = ws
            .create_project("cli", VideoKind::TalkingHeadShort, Canvas::vertical())
            .unwrap();
        let review = "Automatic hook: \"Hi!\". Check that it works as the opener.".to_string();
        // A second save, as Studio does after edit, must not duplicate the notes.
        for _ in 0..2 {
            veecut_engine::recipes::save_edit_receipt(
                &ws,
                &dir,
                &["Cut 4 pauses: 28.0s to 17.6s".into()],
                std::slice::from_ref(&review),
            )
            .unwrap();
        }
        let project = Project::load(&dir.join(PROJECT_FILE)).unwrap();
        assert_eq!(inspector::summary(&project).count(), 1);
        let pending_reviews = inspector::pending_reviews(&project).count();
        assert_eq!(pending_reviews, 1);
        let mut facts = Facts {
            has_source: true,
            has_draft: true,
            pending_reviews,
            ..Facts::default()
        };
        assert_eq!(current(&facts), Some(Step::Watch));
        facts.watched = true;
        assert_eq!(current(&facts), Some(Step::Review));
    }
}
