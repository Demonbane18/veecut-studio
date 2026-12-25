//! The row over the prompt box: what is being done and how far it is, then what came of it with
//! the way back, or why it did not work and what helps.
use veecut_engine::{
    actions::{Download, Model},
    agent::AgentKind,
    speak::size,
};

use super::super::{shortcuts::Command, *};
use super::list::{self, Choice, Pick};
use crate::{
    icons::{self, Icon},
    kit,
    notes::{Note, State, Step},
};

const ROW: f32 = 46.0;
/// With its buttons under the words, where the player is narrow.
const TALL: f32 = 80.0;

/// What a request did, or another program.
#[derive(Default)]
pub(in crate::app) struct Change {
    /// "6 pauses cut, 9 seconds shorter"
    pub title: String,
    /// Who did it, what it cost, how long the video is now.
    pub detail: String,
    /// Where to look, soonest first.
    pub times: Vec<f64>,
    /// The finished request Undo would take back.
    pub note: Option<u64>,
    /// It says where to go on, and nothing was changed.
    pub hint: bool,
    /// What takes it back, when it was no request: Undo, or Redo after an Undo.
    pub back: Option<Command>,
}

pub(in crate::app) enum Says {
    Did(Change),
    /// This request did not work, or was stopped.
    Failed(u64),
    /// Taking this request back takes later edits with it: how many, when anybody knows.
    GoBack(u64, Option<usize>),
    /// This request needs these models first.
    Model(u64, Vec<Download>),
    /// Dictation needs a speech model of so many bytes.
    VoiceModel(u64),
    /// Nobody here can do what was typed.
    NeedsAgent,
    /// The words want a better video and say nothing about how.
    Ideas,
    /// The words are said more than once: the request for each of the places, latest first.
    Which(Vec<(f64, Vec<Step>)>),
    /// The connected agent cannot run, and why.
    CannotRun(String),
}

/// What the row shows: the first of these that is so.
#[derive(Clone, Copy)]
enum Row {
    Agent,
    VeeCut,
    Did,
    Failed(u64),
    GoBack(u64),
    Model,
    NeedsAgent,
    Ideas,
    Which,
    CannotRun,
    /// VeeCut itself is busy: exporting, fetching, copying.
    Busy,
    /// Requests that wait because the last one was stopped or did not work.
    Waiting,
}

pub(super) enum Act {
    Stop,
    Wait,
    ShowExport,
    Seek(f64),
    Play(f64),
    Note(notes::Action),
    /// Yes to going back past later edits.
    GoBack(u64),
    Download,
    NotNow,
    Do(Vec<Step>),
    /// The closest to what was typed.
    Pick(Pick),
    WhatWorks,
    Connect,
    AskAgent(u64, AgentKind),
    /// This is the place that was meant.
    There(Vec<Step>),
    Command(Command),
    Close,
}

/// The words of a row and what stands before them.
#[derive(Default)]
struct Words {
    /// None: it is running.
    icon: Option<(Icon, egui::Color32)>,
    title: String,
    detail: String,
    warn: bool,
}

impl Words {
    fn new(icon: Icon, color: egui::Color32, title: impl Into<String>) -> Self {
        Self {
            icon: Some((icon, color)),
            title: title.into(),
            ..Default::default()
        }
    }

    fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = detail.into();
        self
    }
}

/// What a request needs before it can run, and what that is for. `what`: "Captions need".
fn needs(what: &str, first: &[Download]) -> Words {
    let (title, does) = match first {
        [one] => match &one.model {
            Model::Speech => (
                format!("{what} a speech model"),
                "It listens on this computer.",
            ),
            Model::Cutout => (
                format!("{what} a cut-out model"),
                "It finds people on this computer.",
            ),
            Model::Voice(name) => (
                format!("{what} the voice {name}"),
                "It speaks on this computer.",
            ),
        },
        several => (
            format!("{what} {} models", several.len()),
            "They work on this computer.",
        ),
    };
    let bytes = first.iter().map(|need| need.bytes).sum();
    Words::new(Icon::DOWNLOAD_SIMPLE, theme::ACCENT, title)
        .detail(format!("{}, once. {does}", size(bytes)))
}

fn short(words: &str, most: usize) -> String {
    let words = words.lines().next().unwrap_or_default().trim();
    if words.chars().count() <= most {
        return words.into();
    }
    let cut: String = words.chars().take(most).collect();
    format!("{}…", cut.trim_end())
}

/// What an engine message says first, as a sentence without its trail of causes.
fn reason(message: &str) -> String {
    let message = toasts::plain(message);
    let first = message.lines().next().unwrap_or_default().trim();
    let mut letters = first.chars();
    letters
        .next()
        .map_or_else(String::new, |c| c.to_uppercase().chain(letters).collect())
}

impl Studio {
    fn row(&self) -> Option<Row> {
        if self.services.agent_busy {
            return Some(Row::Agent);
        }
        if self.ask.run.is_some() {
            return Some(Row::VeeCut);
        }
        match &self.ask.says {
            Some(Says::Did(_)) => Some(Row::Did),
            Some(Says::Failed(id)) => Some(Row::Failed(*id)),
            Some(Says::GoBack(id, _)) => Some(Row::GoBack(*id)),
            Some(Says::Model(..) | Says::VoiceModel(_)) => Some(Row::Model),
            Some(Says::NeedsAgent) => Some(Row::NeedsAgent),
            Some(Says::Ideas) => Some(Row::Ideas),
            Some(Says::Which(_)) => Some(Row::Which),
            Some(Says::CannotRun(_)) => Some(Row::CannotRun),
            None if self.work_line().is_some() => Some(Row::Busy),
            None => {
                let waits = self.notes.paused && self.notes.waiting().next().is_some();
                waits.then_some(Row::Waiting)
            }
        }
    }

    pub(super) fn row_height(&self) -> Option<f32> {
        let simple = matches!(
            self.row()?,
            Row::Agent | Row::VeeCut | Row::Did | Row::Busy | Row::Waiting
        );
        // The closest to what was typed goes under the words, and so do the buttons beside a reason.
        let known = &self.ask.mind.answer.near;
        let reason = known.why.is_some() && !known.mistake;
        let near = matches!(self.row()?, Row::NeedsAgent | Row::Ideas)
            && (reason || !self.near().is_empty());
        Some(if self.ask.narrow && !simple || near {
            TALL
        } else {
            ROW
        })
    }

    pub(super) fn row_ui(&mut self, ui: &mut egui::Ui) -> Option<Act> {
        let tall = self.row_height()? > ROW;
        let mut act = None;
        let frame = egui::Frame::new()
            .fill(theme::BG_FLOAT)
            .stroke(egui::Stroke::new(1.0, theme::LINE_STRONG))
            .corner_radius(12)
            .inner_margin(egui::Margin::symmetric(11, 0));
        frame.show(ui, |ui| {
            let line = |ui: &mut egui::Ui, height, layout, add: &mut dyn FnMut(&mut egui::Ui)| {
                ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), height), layout, add);
            };
            let words = self.row_words();
            let (from_right, from_left) = (
                egui::Layout::right_to_left(egui::Align::Center),
                egui::Layout::left_to_right(egui::Align::Center),
            );
            ui.spacing_mut().item_spacing.y = 0.0;
            if tall {
                line(ui, ROW - 4.0, from_right, &mut |ui| {
                    ui.with_layout(from_left, |ui| words_ui(ui, &words));
                });
                line(ui, TALL - ROW, from_right, &mut |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    act = self.row_buttons(ui, true).or(act.take());
                });
            } else {
                line(ui, ROW - 2.0, from_right, &mut |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    act = self.row_buttons(ui, !self.ask.narrow).or(act.take());
                    ui.with_layout(from_left, |ui| words_ui(ui, &words));
                });
            }
        });
        act
    }

    fn row_words(&self) -> Words {
        match self.row() {
            None => Words::default(),
            Some(Row::Agent) => {
                let run = self
                    .services
                    .run_line(self.export.running, self.ask.patient);
                Words {
                    title: run.title,
                    detail: run.detail,
                    warn: run.quiet,
                    ..Default::default()
                }
            }
            Some(Row::VeeCut) => {
                let run = self.ask.run.as_ref();
                let note = run.and_then(|run| self.notes.get(run.id));
                let steps = note.map_or(&[][..], |note| &note.steps);
                Words {
                    title: note_flow::in_words(steps),
                    detail: run.map_or("", |run| run.line()).to_owned(),
                    ..Default::default()
                }
            }
            Some(Row::Busy) => Words {
                title: self.work_line().unwrap_or_default(),
                ..Default::default()
            },
            Some(Row::Waiting) => {
                let waiting = self.notes.waiting().count();
                let title = format!("{} waiting", crate::changes::count(waiting, "request"));
                Words::new(Icon::PAUSE, theme::WARN, title)
            }
            Some(_) => self
                .ask
                .says
                .as_ref()
                .map(|says| self.says_words(says))
                .unwrap_or_default(),
        }
    }

    fn says_words(&self, says: &Says) -> Words {
        match says {
            Says::Did(change) => {
                let same = change.note.and_then(|id| self.notes.get(id));
                let same = same.is_some_and(|note| note.changes.is_empty());
                let (icon, color) = if change.hint {
                    (Icon::INFO, theme::ACCENT)
                } else if same {
                    (Icon::INFO, theme::TEXT_MUTED)
                } else {
                    (Icon::CHECK_CIRCLE, theme::OK)
                };
                Words::new(icon, color, change.title.as_str()).detail(change.detail.as_str())
            }
            Says::Failed(id) => {
                let Some(note) = self.notes.get(*id) else {
                    return Words::new(Icon::WARNING_CIRCLE, theme::BAD, "That didn't work");
                };
                failed_words(note)
            }
            Says::GoBack(_, later) => {
                let detail = match later {
                    Some(1) => "Going back also takes back 1 later edit.".into(),
                    Some(n) => format!("Going back also takes back {n} later edits."),
                    None => "Going back also takes back every later edit.".into(),
                };
                Words::new(Icon::WARNING_CIRCLE, theme::WARN, "You've edited since").detail(detail)
            }
            Says::Model(id, first) => {
                let captions = self.notes.get(*id).is_some_and(|note| {
                    note.steps.iter().any(|step| step.action == "add_captions")
                });
                let what = if captions {
                    "Captions need"
                } else {
                    "This needs"
                };
                needs(what, first)
            }
            Says::VoiceModel(bytes) => {
                let model = Download {
                    model: Model::Speech,
                    bytes: *bytes,
                };
                needs("Speaking needs", &[model])
            }
            Says::NeedsAgent => {
                let part = self.part();
                let near = &self.ask.mind.answer.near;
                if !part.is_empty() {
                    let title = format!("VeeCut can do this part: {}", note_flow::in_words(&part));
                    Words::new(Icon::ROBOT, theme::ACCENT, title).detail("The rest needs an agent.")
                } else if let Some(why) = &near.why {
                    Words::new(Icon::INFO, theme::ACCENT, why.as_str())
                } else if near.is_empty() {
                    Words::new(Icon::ROBOT, theme::ACCENT, "This one needs an AI agent")
                } else {
                    Words::new(Icon::INFO, theme::ACCENT, "VeeCut can't do exactly that")
                        .detail("Closest:")
                }
            }
            Says::Ideas => Words::new(Icon::LIGHTNING, theme::ACCENT, "Try one of these:"),
            Says::Which(places) => {
                let mut steps = places.iter().flat_map(|(_, steps)| steps);
                let phrase = steps.find_map(|step| step.inputs.get("phrase"));
                let title = phrase.map_or_else(
                    || "Which one?".into(),
                    |phrase| format!("Which {}?", crate::changes::quote(phrase)),
                );
                let times = crate::changes::count(places.len(), "time");
                Words::new(Icon::INFO, theme::ACCENT, title).detail(format!("It is said {times}."))
            }
            Says::CannotRun(why) => Words::new(Icon::WARNING_CIRCLE, theme::WARN, why.as_str()),
        }
    }

    /// What VeeCut could do of the words in the box.
    fn part(&self) -> Vec<Step> {
        self.ask.mind.answer.part.iter().map(Step::from).collect()
    }

    /// What it has that comes closest to them, when it can do no part of them.
    fn near(&self) -> Vec<Choice> {
        const MOST: usize = 3;
        if matches!(self.ask.says, Some(Says::Ideas)) {
            let next = self.ask.mind.suggestions(self.ask.last);
            return next.into_iter().take(MOST).map(list::suggested).collect();
        }
        match self.ask.mind.answer.part.is_empty() {
            true => self.closest(),
            false => Vec::new(),
        }
    }

    /// The buttons, from the right. `words`: there is room for their names.
    fn row_buttons(&mut self, ui: &mut egui::Ui, words: bool) -> Option<Act> {
        let press = |ui: &mut egui::Ui, icon: Icon, name: &str| {
            if words {
                ui.add(kit::quiet((icon, name))).clicked()
            } else {
                ui.add(kit::icon_button(icon, name)).clicked()
            }
        };
        let close = |ui: &mut egui::Ui| {
            let cross = kit::icon_button(Icon::X, "Close");
            ui.add(cross).clicked().then_some(Act::Close)
        };
        let mut act = None;
        match self.row()? {
            Row::Agent | Row::VeeCut => {
                if press(ui, Icon::STOP, "Stop") {
                    act = Some(Act::Stop);
                }
                if self.services.agent_busy {
                    let run = self
                        .services
                        .run_line(self.export.running, self.ask.patient);
                    if run.quiet && press(ui, Icon::TIMER, "Keep waiting") {
                        act = Some(Act::Wait);
                    }
                    self.steps_button(ui);
                }
                if let Some(next) = self.notes.waiting().next() {
                    let more = self.notes.waiting().count() - 1;
                    let more = if more > 0 {
                        format!(" +{more}")
                    } else {
                        String::new()
                    };
                    let name = format!("Next: {}{more}", short(&next.marker.note, 22));
                    let cross = Icon::X.size(12.0).tint(theme::TEXT_MUTED);
                    let id = next.id;
                    let chip = if words {
                        ui.add(kit::chip((name.as_str(), cross)))
                    } else {
                        ui.add(kit::chip((
                            format!("+{}", self.notes.waiting().count()),
                            cross,
                        )))
                    };
                    if chip
                        .on_hover_text(format!("Don't do it: {}", next.marker.note))
                        .clicked()
                    {
                        act = Some(Act::Note(notes::Action::Remove(id)));
                    }
                }
            }
            Row::Busy => {
                if self.export.running && press(ui, Icon::EYE, "Show") {
                    act = Some(Act::ShowExport);
                }
            }
            Row::Waiting => {
                if ui.add(kit::filled("Go on")).clicked() {
                    act = Some(Act::Note(notes::Action::Resume));
                }
            }
            Row::Did => {
                act = close(ui);
                act = self.did_buttons(ui, &press).or(act);
            }
            Row::Failed(id) => {
                act = close(ui);
                let note = self.notes.get(id)?;
                if note.can_undo() && press(ui, Icon::ARROW_U_UP_LEFT, "Undo") {
                    act = Some(Act::Note(notes::Action::Undo(id)));
                }
                if let Some(kind) = self.send_again(ui, words, note) {
                    act = Some(Act::Note(notes::Action::SendAgain(id, kind)));
                }
                if note.agent.is_some() {
                    self.steps_button(ui);
                }
            }
            Row::GoBack(id) => {
                if ui.add(kit::filled("Go back")).clicked() {
                    act = Some(Act::GoBack(id));
                }
                if ui.add(kit::quiet("Keep them")).clicked() {
                    act = Some(Act::Close);
                }
            }
            Row::Model => {
                if ui.add(kit::filled("Download")).clicked() {
                    act = Some(Act::Download);
                }
                if ui.add(kit::quiet("Not now")).clicked() {
                    act = Some(Act::NotNow);
                }
            }
            Row::Which => {
                act = close(ui);
                act = self.places_ui(ui).or(act);
            }
            Row::NeedsAgent | Row::Ideas => {
                act = close(ui);
                let part = self.part();
                let agent = !self.ask.mind.answer.near.mistake;
                let mut near = self.near();
                if matches!(self.ask.says, Some(Says::Ideas)) {
                    // Two short ones are more help than a long one alone.
                    let wide = |choice: &Choice| wide(ui, &choice.words) + 48.0;
                    let two: f32 = near.iter().take(2).map(wide).sum();
                    if two + 80.0 > ui.available_width() {
                        near.sort_by(|a, b| wide(a).total_cmp(&wide(b)));
                    }
                }
                if !near.is_empty() {
                    let from_left = egui::Layout::left_to_right(egui::Align::Center);
                    act = ui
                        .with_layout(from_left, |ui| near_ui(ui, &near, agent))
                        .inner
                        .or(act);
                } else if part.is_empty() {
                    if agent && ui.add(kit::filled("Connect an agent")).clicked() {
                        act = Some(Act::Connect);
                    }
                    if second(ui, "What VeeCut can do") {
                        act = Some(Act::WhatWorks);
                    }
                } else {
                    if ui.add(kit::filled("Do that part")).clicked() {
                        act = Some(Act::Do(part));
                    }
                    if second(ui, "Connect an agent") {
                        act = Some(Act::Connect);
                    }
                }
            }
            Row::CannotRun => {
                act = close(ui);
                if ui.add(kit::filled("Connections")).clicked() {
                    act = Some(Act::Connect);
                }
            }
        }
        act
    }

    /// The places a request could mean, soonest first, and all of them.
    fn places_ui(&self, ui: &mut egui::Ui) -> Option<Act> {
        let Some(Says::Which(places)) = &self.ask.says else {
            return None;
        };
        let mut act = None;
        let all = if places.len() == 2 { "Both" } else { "All" };
        if ui.add(kit::chip(all)).clicked() {
            // Latest first, so that a cut does not move the places after it.
            let steps = places.iter().flat_map(|(_, steps)| steps.clone());
            act = Some(Act::There(steps.collect()));
        }
        let room = ui.available_width() - if self.ask.narrow { 0.0 } else { 150.0 };
        let fits = ((room / 58.0) as usize).clamp(1, places.len());
        // The soonest are the last in the list.
        for (at, steps) in &places[places.len() - fits..] {
            let clock = crate::timeline::format_clock(*at);
            if ui.add(kit::chip(clock)).clicked() {
                act = Some(Act::There(steps.clone()));
            }
        }
        act
    }

    /// Undo, Compare, the places to look at, and what else there is to do about a result.
    fn did_buttons(
        &mut self,
        ui: &mut egui::Ui,
        press: &dyn Fn(&mut egui::Ui, Icon, &str) -> bool,
    ) -> Option<Act> {
        let Some(Says::Did(change)) = &self.ask.says else {
            return None;
        };
        /// With more places than these it is about the whole video.
        const FEW: usize = 8;
        let mut times = change.times.clone();
        let few = times.len() <= FEW;
        if !few {
            times.truncate(1);
        }
        let font = egui::TextStyle::Button.resolve(ui.style());
        let title = ui
            .painter()
            .layout_no_wrap(change.title.clone(), font, theme::TEXT);
        let note = change.note.and_then(|id| self.notes.get(id));
        let mut act = None;
        if let Some(back) = change.back {
            let (icon, name) = match back {
                Command::Redo => (Icon::ARROW_U_UP_RIGHT, "Redo"),
                _ => (Icon::ARROW_U_UP_LEFT, "Undo"),
            };
            if press(ui, icon, name) {
                act = Some(Act::Command(back));
            }
        }
        if let Some(note) = note {
            let id = note.id;
            let agent = note.agent;
            // A row to click says what it does already.
            let instead = self
                .services
                .agent
                .filter(|_| agent.is_none() && note.typed);
            if note.can_undo() {
                if press(ui, Icon::ARROW_U_UP_LEFT, "Undo") {
                    act = Some(Act::Note(notes::Action::Undo(id)));
                }
                if note.can_compare() && press(ui, Icon::EYE, "Compare") {
                    act = Some(Act::Note(notes::Action::Compare(id)));
                }
            }
            if agent.is_some() {
                self.steps_button(ui);
            }
            if let Some(kind) = instead {
                let more = ui.add(kit::icon_button(Icon::DOTS_THREE, "More"));
                let name = format!("Ask {} instead", kind.label());
                kit::menu(&more, |ui| {
                    if kit::menu_row(ui, Icon::ROBOT, &name, "").clicked() {
                        act = Some(Act::AskAgent(id, kind));
                    }
                });
            }
        }
        // The words come first; the places fill what is left beside them.
        let first = times.first();
        if let Some(first) =
            first.filter(|_| ui.available_width() > title.size().x.min(170.0) + 70.0)
        {
            if ui.add(kit::icon_button(Icon::PLAY, "Play it")).clicked() {
                act = Some(Act::Play((first - 1.0).max(0.0)));
            }
            let room = ui.available_width() - title.size().x.max(200.0) - 70.0;
            let most = if few { 3 } else { 0 };
            let shown = times.len().min(((room / 46.0).max(0.0) as usize).min(most));
            if shown > 0 && times.len() > shown {
                ui.weak(format!("+{}", times.len() - shown));
            }
            for at in times[..shown].iter().rev() {
                let clock = crate::timeline::format_clock(*at);
                let time = ui.add(kit::quiet(egui::RichText::new(clock).color(theme::ACCENT)));
                if time.clicked() {
                    act = Some(Act::Seek(*at));
                }
            }
        }
        act
    }

    /// What the last or running agent did, step by step.
    fn steps_button(&mut self, ui: &mut egui::Ui) {
        if !self.services.has_run() {
            return;
        }
        let button = ui.add(kit::icon_button(Icon::LIST_CHECKS, "Steps").on(self.ask.steps));
        if button.clicked() {
            self.ask.steps = !self.ask.steps;
        }
        kit::popover_up(&button, &mut self.ask.steps, 320.0, |ui| {
            self.services.run_ui(ui);
        });
    }

    /// Send again, to whichever agent can run.
    fn send_again(&self, ui: &mut egui::Ui, words: bool, note: &Note) -> Option<AgentKind> {
        let able: Vec<_> = self.services.able_agents().collect();
        let first = *able.first()?;
        let name = if note.agent.is_some() {
            "Send again".to_owned()
        } else {
            format!("Ask {}", first.label())
        };
        let icon = Icon::ARROWS_CLOCKWISE;
        let button = if words {
            ui.add(kit::quiet((icon, name.as_str())))
        } else {
            ui.add(kit::icon_button(icon, &name))
        };
        if able.len() == 1 {
            return button.clicked().then_some(first);
        }
        kit::menu(&button, |ui| {
            able.into_iter()
                .find(|kind| kit::menu_row(ui, Icon::ROBOT, kind.label(), "").clicked())
        })
        .flatten()
    }

    pub(super) fn row_act(&mut self, act: Act, ctx: &egui::Context) {
        match act {
            Act::Stop => self.stop_request(),
            Act::Wait => self.ask.patient = Some(Instant::now()),
            Act::ShowExport => self.open_export(),
            Act::Seek(at) => self.seek(at),
            Act::Play(at) => {
                if self.playback.playing {
                    self.toggle_play(ctx);
                }
                self.seek(at);
                self.toggle_play(ctx);
            }
            Act::Note(action) => self.note_action(action),
            Act::GoBack(id) => {
                if let Err(error) = self.take_back(id) {
                    self.notice(format!("{error:#}"));
                }
            }
            Act::Download => self.download_model(),
            Act::NotNow => self.decline_model(),
            Act::Do(steps) => {
                self.ask.says = None;
                self.send_steps(steps);
            }
            Act::Pick(pick) => {
                self.ask.says = None;
                self.take_pick(pick, ctx);
            }
            Act::WhatWorks => {
                self.ask.says = None;
                self.open_actions(ctx);
            }
            Act::Connect => {
                self.ask.says = None;
                self.services.open_connections(None);
            }
            Act::AskAgent(id, kind) => self.ask_agent_instead(id, kind),
            Act::There(steps) => self.send_here(steps, ctx),
            Act::Command(command) => {
                self.ask.says = None;
                self.run_command(command, ctx);
            }
            Act::Close => self.ask.says = None,
        }
        ctx.request_repaint();
    }
}

/// What helps with words VeeCut did not understand, the best at the left and whole, and then the
/// way to an `agent`, when one could do it.
fn near_ui(ui: &mut egui::Ui, near: &[Choice], agent: bool) -> Option<Act> {
    const AGENT: &str = "Connect an agent";
    /// What the way to an agent takes as an icon.
    const LEAST: f32 = 34.0;
    let mut act = None;
    // Under the words, not under their icon, where there is room.
    if ui.available_width() > 320.0 {
        ui.add_space(24.0);
    }
    let gap = ui.spacing().item_spacing.x;
    let least = if agent { LEAST } else { 0.0 };
    for (n, choice) in near.iter().enumerate() {
        let room = ui.available_width() - gap - least;
        let wide = wide(ui, &choice.words) + 48.0;
        // The first is cut rather than left out.
        if n > 0 && wide > room {
            break;
        }
        let icon = choice.icon.tint(theme::ACCENT);
        let chip = kit::chip((icon, choice.words.as_str())).truncate();
        let size = egui::vec2(room.max(0.0), ui.spacing().interact_size.y);
        let layout = *ui.layout();
        let chip = ui.allocate_ui_with_layout(size, layout, |ui| ui.add(chip));
        if chip.inner.clicked() {
            act = Some(Act::Pick(choice.pick.clone()));
        }
    }
    if agent {
        let whole = ui.available_width() > wide(ui, AGENT) + 24.0;
        let agent = if whole {
            ui.add(kit::quiet(AGENT))
        } else {
            ui.add(kit::icon_button(Icon::ROBOT, AGENT))
        };
        if agent.clicked() {
            act = Some(Act::Connect);
        }
    }
    act
}

/// The other choice in a question, where there is room for it. True when it was pressed.
fn second(ui: &mut egui::Ui, name: &str) -> bool {
    ui.available_width() > wide(ui, name) + 24.0 && ui.add(kit::quiet(name)).clicked()
}

/// How wide `words` are on a button.
fn wide(ui: &egui::Ui, words: &str) -> f32 {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let words = words.to_owned();
    ui.painter()
        .layout_no_wrap(words, font, theme::TEXT)
        .size()
        .x
}

fn failed_words(note: &Note) -> Words {
    // VeeCut's own no is the whole answer.
    if let (false, None, Some(why)) = (note.stopped, note.agent, &note.message) {
        return Words::new(Icon::INFO, theme::WARN, reason(why));
    }
    let done = note
        .sentence()
        .map(|changes| format!("Already done: {changes}."));
    if note.stopped {
        return Words::new(Icon::STOP, theme::TEXT_MUTED, "Stopped")
            .detail(done.unwrap_or_else(|| "Nothing changed.".into()));
    }
    let title = match (note.state, note.agent) {
        (State::Unknown, Some(agent)) => format!("{} was interrupted", agent.label()),
        _ => "That didn't work".into(),
    };
    let why = match (&note.message, note.agent) {
        (Some(why), _) => reason(why),
        (None, Some(agent)) => format!("{} stopped", agent.label()),
        (None, None) => String::new(),
    };
    let nothing = note.message.is_none().then(|| "Nothing changed.".into());
    let detail = match done.or(nothing) {
        None => why,
        Some(after) if why.is_empty() => after,
        Some(after) => format!("{}. {after}", why.trim_end_matches('.')),
    };
    Words::new(Icon::WARNING_CIRCLE, theme::BAD, title).detail(detail)
}

fn words_ui(ui: &mut egui::Ui, words: &Words) {
    ui.spacing_mut().item_spacing.x = 8.0;
    match words.icon {
        Some((icon, color)) => {
            let size = egui::Vec2::splat(20.0);
            let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
            icon.size(icons::TOOLBAR)
                .filled(true)
                .paint(ui.painter(), rect.center(), color);
        }
        None => {
            theme::busy(ui);
        }
    }
    let color = if words.warn {
        theme::WARN
    } else {
        theme::TEXT_MUTED
    };
    if words.detail.is_empty() {
        // A reason can be longer than one line.
        let font = egui::TextStyle::Button.resolve(ui.style());
        let room = ui.available_width();
        let mut text = egui::text::LayoutJob::simple(words.title.clone(), font, theme::TEXT, room);
        text.wrap.max_rows = 2;
        let text = ui.painter().layout_job(text);
        ui.add(egui::Label::new(text).selectable(false));
    } else {
        kit::two_lines(ui, &words.title, &words.detail, color);
    }
}
