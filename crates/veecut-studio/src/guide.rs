//! First steps: from a recording to an exported video, in a small card that ticks itself. What is
//! done comes from what Studio already knows, so nobody ticks anything off by hand. Closed, it
//! stays closed; Help brings it back.
use veecut_engine::config::Config;

use super::*;
use crate::{icons::Icon, kit, notes::State};

const WIDTH: f32 = 250.0;
/// How tall the card is with all steps, as it opens.
const TALL: f32 = 300.0;
/// The room around the steps in it.
const MARGIN: i8 = 12;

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
            Step::Review => "Check what is unsure",
            Step::Ask => "Say what to change",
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
    pub exported: bool,
}

pub(crate) enum Act {
    ShowMedia,
    Play,
    ShowReviews,
    Ask,
    Export,
    OpenVideo,
    ShowFolder,
    Close,
}

pub(crate) fn done(step: Step, facts: &Facts) -> bool {
    match step {
        Step::Add => facts.has_source,
        Step::AutoEdit => facts.has_draft,
        Step::Watch => facts.watched,
        // Not before Watch, even when this draft has no open notes.
        Step::Review => facts.watched && facts.pending_reviews == 0,
        Step::Ask => facts.changed,
        Step::Export => facts.exported,
    }
}

/// The first step not done. None once all six are.
pub(crate) fn current(facts: &Facts) -> Option<Step> {
    STEPS.into_iter().find(|&step| !done(step, facts))
}

/// The steps in a column, the current one with its buttons. The finished video's buttons come
/// last. `short`: only the current one, where there is no room for all.
pub(crate) fn ui(ui: &mut egui::Ui, facts: &Facts, short: bool) -> Option<Act> {
    let next = current(facts);
    let mut act = None;
    ui.horizontal(|ui| {
        ui.heading("First steps");
        let count = STEPS.iter().filter(|step| done(**step, facts)).count();
        ui.weak(format!("{count} of {}", STEPS.len()));
        let right = egui::Layout::right_to_left(egui::Align::Center);
        ui.with_layout(right, |ui| {
            let close = ui.add(kit::icon_button(Icon::X, "Close first steps"));
            act = close.clicked().then_some(Act::Close);
        });
    });
    ui.spacing_mut().item_spacing.y = 2.0;
    for step in STEPS {
        let now = next == Some(step);
        if short && !now {
            continue;
        }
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
                act = buttons(ui, step, facts).or(act.take());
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
        Step::Ask => lead(ui, Icon::CHAT_CIRCLE_DOTS, "Type a change", Act::Ask),
        Step::Export => lead(ui, Icon::EXPORT, "Export", Act::Export),
    }
}

/// What the steps remember for this session beyond what Studio already knows.
pub(super) struct Guide {
    /// `[studio] guide` in config.toml: the steps open by themselves with a new first cut, until
    /// somebody closes them.
    pub(super) on: bool,
    /// Playback went past three seconds, or to the end.
    pub(super) watched: bool,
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
            exported: None,
        }
    }
}

impl Studio {
    pub(super) fn guide_facts(&self) -> Facts {
        let doc = self.document.as_ref();
        let done = |note: &notes::Note| note.state == State::Done;
        Facts {
            has_source: doc.is_some(),
            has_draft: doc.is_some_and(|doc| doc.project.duration() > 0.0),
            watched: self.guide.watched,
            playing: self.playback.playing,
            pending_reviews: self.to_check(),
            changed: doc.is_some_and(|doc| !doc.undo.is_empty())
                || self.notes.rows.iter().any(done),
            exported: self.guide.exported.is_some(),
        }
    }

    /// The steps, then what VeeCut did to the recording, in the lower left corner over the media.
    pub(super) fn steps_card(&mut self, ctx: &egui::Context) {
        // A window has its own next step; the card would only show through behind it.
        self.menus.steps &= !(self.export.open
            || self.comparison.is_some()
            || self.caption_review.is_some()
            || self.versions.is_some()
            || self.closing.is_some()
            || self.shortcuts_open
            || self.services.window_open()
            || self.services.style_dialog_open());
        let (true, Some(doc)) = (self.menus.steps, &self.document) else {
            return;
        };
        let window = ctx.content_rect();
        let bottom = self
            .timeline
            .panel()
            .map_or(window.bottom(), |panel| panel.top());
        let gap = f32::from(theme::GAP);
        // All of them only under the last file, not over cards someone looks at.
        let media = &self.browse.media;
        let files = self.browse.tab == Tab::Media && media.part == browse::media::Part::Files;
        let short = !files || media.foot > bottom - TALL;
        // Never over the player and the prompt box, which are right of the files.
        let panel = self.drops.files.map_or(WIDTH, |panel| panel.width());
        let width = WIDTH.min(panel - 2.0 * f32::from(MARGIN));
        let act = egui::Area::new(egui::Id::unique("first_steps"))
            .kind(egui::UiKind::Popup)
            .order(egui::Order::Middle)
            .pivot(egui::Align2::LEFT_BOTTOM)
            .fixed_pos(egui::pos2(window.left() + gap + 6.0, bottom - gap - 6.0))
            .show(ctx, |ui| {
                let frame = egui::Frame::popup(ui.style()).inner_margin(MARGIN);
                frame
                    .show(ui, |ui| {
                        ui.set_width(width);
                        let act = self::ui(ui, &self.guide_facts(), short);
                        if !short {
                            inspector::receipt(ui, &doc.project);
                        }
                        act
                    })
                    .inner
            });
        if let Some(act) = act.inner {
            self.guide_act(act, ctx);
        }
    }

    pub(super) fn guide_act(&mut self, act: Act, ctx: &egui::Context) {
        match act {
            Act::ShowMedia => self.browse.tab = Tab::Media,
            Act::Play => self.toggle_play(ctx),
            Act::ShowReviews => self.menus.review = true,
            Act::Ask => self.open_ask(ctx),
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
            Act::Close => {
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
        facts.changed = true;
        assert_eq!(current(&facts), Some(Step::Export));
        facts.exported = true;
        assert_eq!(current(&facts), None);
        assert!(STEPS.iter().all(|&step| done(step, &facts)));

        // Review waits for Watch. An earlier step left open still comes first.
        assert!(!done(Step::Review, &Facts::default()));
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
                ui(panel, &facts, false);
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
                &[],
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
