use std::{borrow::Cow, fs, path::Path, time::Duration};

use anyhow::Context as _;
use veecut_engine::{
    agent::{ModelCost, Readiness},
    config::{self, Config},
    project::ItemBody,
};

use super::{
    AgentKind, AgentStatus, HashSet, Instant, ModelChoice, Project, Services, agent,
    custom_model_id, egui, usage_line,
};
use crate::{
    app::{AGENT_PROMPT_ID, NOTE_PROMPT_ID},
    theme::{BAD, BG_RAISED, CARD_RADIUS, LINE, OK, TEXT_MUTED, WARN, primary},
};

pub(super) struct StepRow {
    pub(super) id: String,
    pub(super) label: String,
    pub(super) detail: String,
    pub(super) start: Option<Instant>,
    pub(super) end: Option<Instant>,
    pub(super) ok: Option<bool>,
}

pub(super) fn record_step(steps: &mut std::collections::VecDeque<StepRow>, step: StepRow) {
    if let Some(current) = steps.iter_mut().rev().find(|row| row.id == step.id) {
        *current = step;
    } else {
        if steps.len() == 140 {
            steps.pop_front();
        }
        steps.push_back(step);
    }
}

pub(super) fn quiet_for(
    started: Instant,
    last_output: Option<Instant>,
    now: Instant,
    rendering: bool,
) -> Option<u64> {
    let seconds = now
        .saturating_duration_since(last_output.unwrap_or(started))
        .as_secs();
    (seconds >= if rendering { 300 } else { 180 }).then_some(seconds)
}

fn clock(seconds: u64) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

pub(super) fn selected_items<'a>(
    project: &'a Project,
    selected: &HashSet<String>,
) -> Vec<agent::SelectedItem<'a>> {
    let mut targets = Vec::with_capacity(selected.len());
    if selected.is_empty() {
        return targets;
    }
    for track in &project.tracks {
        for item in &track.items {
            if !selected.contains(&item.id) {
                continue;
            }
            let label = if let Some(clip) = item.clip() {
                project
                    .asset(&clip.asset)
                    .and_then(|asset| asset.path.file_name())
                    .and_then(|name| name.to_str())
                    .unwrap_or(&clip.asset)
            } else {
                match &item.body {
                    ItemBody::Text(text) => &text.text,
                    ItemBody::Caption(caption) => caption
                        .words
                        .first()
                        .map_or("Caption", |word| word.text.as_str()),
                    _ => "Item",
                }
            };
            let label = label.lines().next().unwrap_or_default().trim();
            let label = label
                .char_indices()
                .nth(60)
                .map_or(label, |(end, _)| &label[..end]);
            targets.push(agent::SelectedItem {
                id: &item.id,
                track_id: &track.id,
                track: &track.name,
                label: if label.is_empty() { &item.id } else { label },
            });
        }
    }
    targets
}

fn model_label(choice: &ModelChoice) -> String {
    let badge: Cow<'_, str> = match choice.cost {
        ModelCost::Free => "FREE".into(),
        ModelCost::Local => "LOCAL".into(),
        ModelCost::Paid { input, output } => format!("PAID ${input}/${output}").into(),
        ModelCost::GoogleAiPro => "Google AI Pro".into(),
        ModelCost::Unknown => "COST UNKNOWN".into(),
    };
    format!("{} · {badge}", choice.name)
}

fn model_tooltip(choice: &ModelChoice) -> String {
    let mut tip = choice.id.clone();
    if choice.sees_pictures {
        tip.push_str("\nSees pictures");
    }
    if let ModelCost::Paid { input, output } = choice.cost {
        use std::fmt::Write as _;
        let _ = write!(
            tip,
            "\n${input} input / ${output} output per million tokens. Advertised rates, not your bill."
        );
    }
    if !choice.note.is_empty() {
        tip.push('\n');
        tip.push_str(&choice.note);
    }
    tip
}

/// The first words of the status line for a readiness check.
fn readiness_word(readiness: Readiness) -> &'static str {
    match readiness {
        Readiness::Ready => "Ready",
        Readiness::SignedOut => "Signed out",
        Readiness::NotInstalled => "Not installed",
        Readiness::CheckFailed => "Check failed",
        Readiness::Unverified => "Not checked",
    }
}

/// What Copy puts on the clipboard: the agent CLI's install or sign-in command. None for a
/// custom command, which is fixed in config.toml.
fn fix_command(status: &AgentStatus, signed_out: bool) -> Option<&'static str> {
    if status.command_override {
        None
    } else if status.readiness == Readiness::NotInstalled {
        Some(status.kind.install_hint())
    } else if status.readiness == Readiness::SignedOut || signed_out {
        Some(status.kind.sign_in_command())
    } else {
        None
    }
}

/// Whether Connect is offered for `status`, and with `--login`: for a built-in agent that is
/// signed out, has no sign-in check ("Not checked", which sign-in alone can settle), or whose last
/// run was not signed in.
fn connect_login(status: &AgentStatus, signed_out: bool) -> Option<bool> {
    if status.command_override {
        return None;
    }
    match status.readiness {
        Readiness::SignedOut => Some(signed_out),
        Readiness::Unverified => Some(true),
        Readiness::NotInstalled => None,
        Readiness::Ready | Readiness::CheckFailed => signed_out.then_some(true),
    }
}

/// When a fallback agent starts and what it gets, for the toggles' hover text.
const FALLBACK_HOVER: &str = "Off until you tick an agent. The next one starts only when the one \
    before could not work: not installed, signed out, at a limit, or without its model. It runs \
    with its own saved model, which may cost money, and gets the note and any shared frame.";

/// The "If it can't run, try:" toggles for a run that starts with `first`: the saved chain in
/// order, then the other agents, each with whether it is in the chain.
fn fallback_toggles(
    chain: &[AgentKind],
    first: AgentKind,
) -> impl Iterator<Item = (AgentKind, bool)> {
    let rest = AgentKind::ALL
        .into_iter()
        .filter(move |kind| *kind != first && !chain.contains(kind));
    chain
        .iter()
        .map(|&kind| (kind, true))
        .chain(rest.map(|kind| (kind, false)))
}

/// Who takes the next note.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Route {
    /// A readiness check is running; notes wait for its answer.
    Checking,
    /// The chosen agent can run.
    Chosen(AgentKind),
    /// The chosen agent cannot run, so the first backup in its chain that can takes the note.
    Backup(AgentKind, AgentKind),
    /// Neither the chosen agent nor a backup can run.
    Nobody(AgentKind),
}

/// Who takes a note for `chosen` now, by the last readiness check: `chosen` when it can run,
/// else the first agent in `fallback` that can. A run can still switch later, for a limit the
/// check cannot see.
fn next_route(
    agents: &[AgentStatus],
    chosen: AgentKind,
    fallback: &[AgentKind],
    checking: bool,
) -> Route {
    let can_run = |kind: AgentKind| {
        agents
            .iter()
            .any(|status| status.kind == kind && status.can_run())
    };
    if checking {
        Route::Checking
    } else if can_run(chosen) {
        Route::Chosen(chosen)
    } else if let Some(&backup) = fallback.iter().find(|&&kind| can_run(kind)) {
        Route::Backup(chosen, backup)
    } else {
        Route::Nobody(chosen)
    }
}

/// What the readiness check found about an agent that cannot run, to follow its name.
fn cannot_run(status: Option<&AgentStatus>) -> &'static str {
    match status.map(|status| status.readiness) {
        Some(Readiness::NotInstalled) => "is not installed",
        Some(Readiness::SignedOut) => "is signed out",
        Some(Readiness::CheckFailed) => "cannot run",
        // Ready and unchecked agents can run; no status means no check reported the agent.
        Some(Readiness::Ready | Readiness::Unverified) | None => "was not found",
    }
}

/// The cost of a model in the words of the settings header.
fn cost_word(cost: ModelCost) -> &'static str {
    match cost {
        ModelCost::Free => "free",
        ModelCost::Local => "runs on this computer",
        ModelCost::Paid { .. } => "paid",
        ModelCost::GoogleAiPro => "Google AI Pro",
        ModelCost::Unknown => "cost unknown",
    }
}

/// Said wherever setting up an agent comes up: OpenCode's default model is free.
const FREE_AGENT: &str = "OpenCode is free and needs no account.";

/// The plain sentence that leads the fix for an agent that is missing or signed out, before any
/// command. None for a custom command, which config.toml fixes, and for any other state.
fn setup_sentence(status: &AgentStatus, signed_out: bool) -> Option<String> {
    let label = status.kind.label();
    let mut sentence = match status.readiness {
        _ if status.command_override => return None,
        Readiness::NotInstalled if status.kind == AgentKind::OpenCode => {
            return Some(format!("{FREE_AGENT} Install it, then press Check again."));
        }
        Readiness::NotInstalled => {
            format!("{label} is not installed. Install it, then press Check again.")
        }
        Readiness::SignedOut => {
            format!("{label} is signed out. Press Connect to sign in from a terminal.")
        }
        _ if signed_out => format!(
            "{label} was signed out on its last run. Press Connect to sign in from a terminal."
        ),
        _ => return None,
    };
    if status.kind != AgentKind::OpenCode {
        sentence.push(' ');
        sentence.push_str(FREE_AGENT);
    }
    Some(sentence)
}

/// "At 00:00:03:12 · intro.mp4 +1" for a note about this moment, and the time with every
/// selected item on its own line, for the hover text.
fn scope_summary(project: &Project, playhead: f64, selected: &HashSet<String>) -> (String, String) {
    let time = agent::format_timecode(playhead, project.canvas.fps);
    let targets = selected_items(project, selected);
    let detail = if targets.is_empty() {
        format!("At {time}, no selected items.")
    } else {
        use std::fmt::Write as _;
        let mut text = format!("At {time}");
        for item in &targets {
            let _ = write!(text, "\n{}: {} ({})", item.track, item.label, item.id);
        }
        text
    };
    let summary = match targets.as_slice() {
        [] => format!("At {time}"),
        [item] => format!("At {time} · {}", item.label),
        [item, ..] => format!("At {time} · {} +{}", item.label, targets.len() - 1),
    };
    (summary, detail)
}

/// `connect.command` for macOS Terminal: runs `exe connect <agent>`. The path sits in POSIX
/// single quotes, a `'` written `'\''`, so the shell reading the file is its only parser.
fn connect_command(exe: &Path, agent: &str, login: bool) -> String {
    let exe = exe.to_string_lossy().replace('\'', r"'\''");
    let login = if login { " --login" } else { "" };
    format!("#!/bin/sh\n'{exe}' connect {agent}{login}\n")
}

/// `connect.cmd` for Windows: the same command, the path in double quotes (which a Windows path
/// cannot contain) with `%` doubled so the batch reader keeps it, and delayed expansion off so a
/// `!` survives. Code page 65001 reads a non-ASCII path as UTF-8; `pause` keeps the window open
/// to read the result.
fn connect_cmd(exe: &Path, agent: &str, login: bool) -> String {
    let exe = exe.to_string_lossy().replace('%', "%%");
    let login = if login { " --login" } else { "" };
    format!(
        "@echo off\r\nsetlocal DisableDelayedExpansion\r\nchcp 65001 >nul\r\n\
         \"{exe}\" connect {agent}{login}\r\npause\r\n"
    )
}

/// Writes `text` to a new file at `path`, never through whatever is there: an old file or a link
/// planted at the predictable name is removed first, and `create_new` refuses one that appears
/// meanwhile. On Unix only its owner may run it.
fn write_script(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    match fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o700);
    }
    options.open(path)?.write_all(text.as_bytes())
}

/// Writes the Connect script into VeeCut's folder and opens it, which runs it in a terminal.
/// Not `/tmp`: a predictable name there invites a symlink race.
fn open_connect(kind: AgentKind, login: bool) -> anyhow::Result<()> {
    // ponytail: assumes Studio runs inside the veecut binary (`veecut studio`); the development
    // example launcher has no `connect`, so it would need the CLI's path passed in.
    let exe = std::env::current_exe().context("finding the veecut executable")?;
    let dir = config::home();
    fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    let (path, text) = if cfg!(windows) {
        (
            dir.join("connect.cmd"),
            connect_cmd(&exe, kind.name(), login),
        )
    } else {
        (
            dir.join("connect.command"),
            connect_command(&exe, kind.name(), login),
        )
    };
    write_script(&path, &text).with_context(|| format!("writing {}", path.display()))?;
    open::that(&path).with_context(|| format!("opening {}", path.display()))
}

impl Services {
    fn readiness(&self, kind: AgentKind) -> Option<&AgentStatus> {
        self.agents.iter().find(|status| status.kind == kind)
    }

    /// Who takes a note sent to `kind` now.
    fn route(&self, kind: AgentKind) -> Route {
        next_route(
            &self.agents,
            kind,
            &self.fallback(kind),
            self.agent_checks.running,
        )
    }

    /// None when `kind` or an agent in its fallback chain can run.
    pub(crate) fn note_disabled_reason(&self, kind: AgentKind) -> Option<&str> {
        match self.route(kind) {
            Route::Checking => Some("Checking which agents are ready."),
            Route::Chosen(_) | Route::Backup(..) => None,
            Route::Nobody(_) => Some(match self.readiness(kind) {
                Some(status) => status.fix.as_deref().unwrap_or(&status.detail),
                None => "No agent is ready. Open Agent to check again.",
            }),
        }
    }

    pub(super) fn send_disabled_reason(&self) -> Option<&str> {
        self.note_disabled_reason(self.agent).or_else(|| {
            self.prompt
                .trim()
                .is_empty()
                .then_some("Tell the agent what to change first.")
        })
    }

    /// Don't mistake an offline suggestion, a pending lookup or a command override
    /// for a successful Codex catalog lookup.
    fn unlisted_codex_id(&self) -> Option<&str> {
        let kind = AgentKind::Codex;
        if self.agent != kind
            || self.readiness(kind).is_some_and(|s| s.command_override)
            || !self.model_requests.requested.contains(&kind)
            || self.model_requests.running.contains(&kind)
            || self.model_errors.contains_key(&kind)
        {
            return None;
        }
        let id = self.picks.model(kind)?;
        self.models
            .get(&kind)?
            .iter()
            .all(|m| m.id != id)
            .then_some(id)
    }

    /// The line above Send naming the agent that takes the next note, while one can.
    fn route_line(&self) -> Option<(String, egui::Color32)> {
        match self.route(self.agent) {
            Route::Chosen(kind) => {
                if let Some(id) = self.unlisted_codex_id() {
                    return Some((
                        format!("Codex didn’t list {id}. Sending with this ID may fail."),
                        WARN,
                    ));
                }
                let unchecked = self
                    .readiness(kind)
                    .is_some_and(|status| status.readiness == Readiness::Unverified);
                let caveat = if unchecked {
                    " Its sign-in is not checked."
                } else {
                    ""
                };
                Some((
                    format!("{} will take this note.{caveat}", kind.label()),
                    TEXT_MUTED,
                ))
            }
            Route::Backup(chosen, backup) => Some((
                format!(
                    "{} {}. {} will take this note.",
                    chosen.label(),
                    cannot_run(self.readiness(chosen)),
                    backup.label()
                ),
                WARN,
            )),
            Route::Checking | Route::Nobody(_) => None,
        }
    }

    /// Why no agent can take a note now, and whether setting one up is the fix.
    fn blocked(&self) -> Option<(String, bool)> {
        match self.route(self.agent) {
            Route::Checking => Some(("Checking which agents are ready.".into(), false)),
            Route::Nobody(kind) => {
                let backups = if self.fallback(kind).is_empty() {
                    ""
                } else {
                    ", and no backup can run"
                };
                let state = cannot_run(self.readiness(kind));
                Some((format!("{} {state}{backups}.", kind.label()), true))
            }
            Route::Chosen(_) | Route::Backup(..) => None,
        }
    }

    /// The reason Send is off, as text beside it, with Set up when an agent needs setting up.
    /// True when Set up was pressed; the Agent tab then opens its settings at the status row.
    fn blocked_ui(&mut self, ui: &mut egui::Ui) -> bool {
        let Some((reason, set_up)) = self.blocked() else {
            return false;
        };
        if !set_up {
            ui.spinner();
        }
        let color = if set_up { WARN } else { TEXT_MUTED };
        ui.label(egui::RichText::new(reason).small().color(color));
        let pressed = set_up && ui.button("Set up").clicked();
        self.reveal_settings |= pressed;
        pressed
    }

    fn quiet(&self, now: Instant, rendering: bool) -> Option<u64> {
        quiet_for(
            self.agent_started?,
            self.last_agent_output,
            now,
            rendering || self.transcript.rendering,
        )
    }

    /// No agent has run or answered yet, so the Agent tab has no status to show.
    fn idle(&self) -> bool {
        self.agent_started.is_none()
            && !self.transcript.failed
            && !self.transcript.stopped
            && self.transcript.result.is_none()
            && self.transcript.switches.is_empty()
            && self.transcript.summary.is_none()
    }

    fn activity_label(&self, now: Instant) -> String {
        let kind = self.transcript.kind.unwrap_or(self.agent).label();
        if let Some(start) = self.agent_started {
            let elapsed = clock(now.saturating_duration_since(start).as_secs());
            if self.last_agent_output.is_none() {
                format!("Starting {kind}… {elapsed}")
            } else if self.transcript.rendering {
                format!("{kind} is rendering {elapsed}")
            } else {
                format!("{kind} is working {elapsed}")
            }
        } else if self.transcript.failed || self.transcript.stopped {
            format!("{kind} stopped")
        } else if self.transcript.result.is_some() {
            "Waiting for you".into()
        } else {
            "Nothing running".into()
        }
    }

    /// Show the destination before a send and the run status afterwards.
    pub fn agent_pill(&self, ui: &mut egui::Ui, rendering: bool) -> bool {
        let now = Instant::now();
        let quiet = self.quiet(now, rendering);
        let (label, color) = if self.idle() {
            match self.route(self.agent) {
                Route::Chosen(agent) => (format!("Agent: {}", agent.label()), TEXT_MUTED),
                Route::Backup(_, agent) => (format!("Backup: {}", agent.label()), WARN),
                Route::Checking => ("Agents".into(), TEXT_MUTED),
                Route::Nobody(_) => ("Set up agent".into(), WARN),
            }
        } else {
            let color = if quiet.is_some() {
                WARN
            } else if self.transcript.failed {
                BAD
            } else {
                TEXT_MUTED
            };
            (self.activity_label(now), color)
        };
        if self.agent_busy {
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        }
        let response =
            ui.add(egui::Button::new(egui::RichText::new(label).small().color(color)).truncate());
        if let Some(seconds) = quiet {
            response.on_hover_text(format!(
                "No news for {}. Open Agent to stop it.",
                clock(seconds)
            ))
        } else if let Some(error) = self
            .transcript
            .result
            .as_deref()
            .filter(|_| self.transcript.failed)
        {
            response.on_hover_text(error)
        } else {
            response.on_hover_text("Open agent notes and settings")
        }
        .clicked()
    }

    fn now_card(&self, ui: &mut egui::Ui, rendering: bool) {
        let now = Instant::now();
        let quiet = self.quiet(now, rendering);
        let border = if quiet.is_some() {
            WARN
        } else if self.transcript.failed {
            BAD
        } else {
            LINE
        };
        egui::Frame::new()
            .fill(BG_RAISED)
            .stroke(egui::Stroke::new(1.0, border))
            .corner_radius(CARD_RADIUS)
            .inner_margin(egui::Margin::same(8))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if self.agent_busy {
                        ui.spinner();
                    }
                    ui.strong(self.activity_label(now));
                    if self.agent_busy
                        && ui
                            .button(if quiet.is_some() { "Stop it" } else { "Stop" })
                            .clicked()
                    {
                        self.stop_agent();
                    }
                });
                for (from, _, to) in &self.transcript.switches {
                    ui.colored_label(
                        WARN,
                        format!(
                            "{} could not run. Continuing with {}.",
                            from.label(),
                            to.label()
                        ),
                    );
                }
                if let Some(seconds) = quiet {
                    ui.colored_label(
                        WARN,
                        format!("No news for {}. It may be stuck.", clock(seconds)),
                    );
                }
                if let Some(error) = self
                    .transcript
                    .result
                    .as_deref()
                    .filter(|_| self.transcript.failed)
                {
                    ui.colored_label(BAD, error);
                }
                if let Some(start) = self.agent_started {
                    ui.small(usage_line(
                        self.transcript.usage.as_ref(),
                        start.elapsed().as_secs_f64(),
                        self.transcript.kind,
                    ));
                } else if let Some(summary) = &self.transcript.summary {
                    ui.small(summary);
                }
            });
    }

    fn activity_ui(&self, ui: &mut egui::Ui) {
        if let Some(plan) = &self.transcript.plan {
            use agent::PlanState;
            let done = plan
                .iter()
                .filter(|item| item.state == PlanState::Done)
                .count();
            ui.horizontal_wrapped(|ui| {
                ui.strong("Plan");
                ui.small(format!("{done} of {} done", plan.len()));
            });
            for item in plan {
                ui.horizontal(|ui| {
                    let mut done = item.state == PlanState::Done;
                    ui.add_enabled(false, egui::Checkbox::without_text(&mut done));
                    ui.vertical(|ui| {
                        ui.label(&item.text);
                        match item.state {
                            PlanState::InProgress => {
                                ui.small("In progress");
                            }
                            PlanState::Cancelled => {
                                ui.small("Cancelled");
                            }
                            _ => {}
                        }
                    });
                });
            }
        }
        if self.agent_busy || !self.transcript.steps.is_empty() {
            ui.strong("Steps");
            egui::ScrollArea::vertical()
                .id_salt("agent_steps")
                .auto_shrink([false, true])
                .max_height(220.0)
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    if self.transcript.steps.is_empty() {
                        ui.small("No steps reported yet.");
                    }
                    for step in &self.transcript.steps {
                        step.ui(ui, self.agent_busy);
                    }
                });
        }
    }

    /// "About this moment only"; ticked, the time and selected items the note will name.
    fn scope_ui(
        &mut self,
        ui: &mut egui::Ui,
        project: &Project,
        playhead: f64,
        selected: &HashSet<String>,
    ) {
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.anchor_agent, "About this moment only")
                .on_hover_text("Include this time and the selected items with your note.");
            if self.anchor_agent {
                let (summary, detail) = scope_summary(project, playhead, selected);
                ui.add(
                    egui::Label::new(egui::RichText::new(summary).small().color(TEXT_MUTED))
                        .truncate(),
                )
                .on_hover_text(detail);
            }
        });
    }

    /// The top bar's prompt and Send. Under them, the reason Send is off with Set up, or the
    /// moment checkbox. Returns whether to send, and whether Set up asks for the Agent tab.
    pub fn agent_composer(
        &mut self,
        ui: &mut egui::Ui,
        width: f32,
        project: &Project,
        playhead: f64,
        selected: &HashSet<String>,
    ) -> (bool, bool) {
        ui.vertical(|ui| {
            ui.set_max_width(width);
            let send = ui
                .horizontal(|ui| {
                    let field_width = (width - 57.0 - ui.spacing().item_spacing.x).max(24.0);
                    let edit = ui
                        .add_sized(
                            [field_width, ui.spacing().interact_size.y],
                            egui::TextEdit::singleline(&mut self.prompt)
                                .id(egui::Id::new(AGENT_PROMPT_ID))
                                .hint_text("Tell the agent what to change..."),
                        )
                        .on_hover_ui(|ui| {
                            let shortcut =
                                egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::K);
                            ui.label(format!(
                                "Focus the agent prompt ({})",
                                ui.ctx().format_shortcut(&shortcut)
                            ));
                        });
                    let enter =
                        edit.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                    self.send_button(ui, false) || (enter && self.send_disabled_reason().is_none())
                })
                .inner;
            let set_up = if self.blocked().is_some() {
                ui.horizontal_wrapped(|ui| self.blocked_ui(ui)).inner
            } else {
                self.scope_ui(ui, project, playhead, selected);
                false
            };
            (send, set_up)
        })
        .inner
    }

    /// The Agent tab's pinned part: who takes the note, the circled frame, the note field, the
    /// moment checkbox, and Send with the reason it is off.
    fn note_composer(
        &mut self,
        ui: &mut egui::Ui,
        project: &Project,
        playhead: f64,
        selected: &HashSet<String>,
        draft: &mut crate::notes::Draft,
    ) -> bool {
        if let Some((line, color)) = self.route_line() {
            ui.label(egui::RichText::new(line).small().color(color));
        }
        if draft.section.is_none() {
            draft.ui(ui);
        }
        ui.add(
            egui::TextEdit::multiline(&mut self.prompt)
                .id(egui::Id::new(NOTE_PROMPT_ID))
                .desired_rows(if draft.section.is_some() { 2 } else { 3 })
                .desired_width(f32::INFINITY)
                .hint_text("Tell the agent what to change..."),
        );
        if draft.at.is_none() {
            self.scope_ui(ui, project, playhead, selected);
        }
        ui.horizontal_wrapped(|ui| {
            let send = self.send_button(ui, true);
            self.blocked_ui(ui);
            send
        })
        .inner
    }

    fn send_button(&self, ui: &mut egui::Ui, filled: bool) -> bool {
        let reason = self.send_disabled_reason();
        let label = if self.agent_busy { "Queue" } else { "Send" };
        // Disabled Send stays unfilled, the same way a blocked Auto-edit does.
        let button = if filled && reason.is_none() {
            primary(label)
        } else {
            egui::Button::new(label)
        };
        let response = ui.add_enabled(reason.is_none(), button);
        match reason {
            Some(reason) => response.on_disabled_hover_text(reason).clicked(),
            None => response.clicked(),
        }
    }

    /// The Agent tab. The caller gives it the panel's whole remaining height, outside any
    /// scroll area: the note field and Send are pinned to the bottom, and the rest scrolls above.
    #[allow(clippy::too_many_arguments)]
    pub fn agent_panel(
        &mut self,
        ui: &mut egui::Ui,
        project: &Project,
        edit: u64,
        playhead: f64,
        selected: &HashSet<String>,
        rendering: bool,
        notes: &mut crate::notes::Notes,
        draft: &mut crate::notes::Draft,
    ) -> (bool, Option<crate::notes::Action>) {
        self.request_models(self.agent);
        // The composer takes the height it needed last pass, but leaves the part above a strip
        // to scroll in; past that it scrolls itself, held at its end so Send stays in view.
        let full = ui.available_height();
        let height_id = egui::Id::new("agent_composer_height");
        let wanted = ui
            .data(|data| data.get_temp::<f32>(height_id))
            .unwrap_or(full);
        let mut send = false;
        let composer = egui::Panel::bottom("agent_composer")
            .exact_size(wanted.min(full - (full * 0.3).min(60.0)))
            .frame(egui::Frame::new().inner_margin(egui::Margin {
                top: 8,
                ..egui::Margin::ZERO
            }))
            .show(ui, |ui| {
                // Keep the scope and Clear visible even when the note is long.
                draft.section_header(ui, full < 215.0);
                egui::ScrollArea::vertical()
                    .id_salt("agent_composer_scroll")
                    .auto_shrink([false, false])
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        send = self.note_composer(ui, project, playhead, selected, draft);
                    })
            });
        let scroll = &composer.inner;
        let needed =
            scroll.content_size.y + composer.response.rect.height() - scroll.inner_rect.height();
        if (needed - wanted).abs() >= 1.0 {
            ui.data_mut(|data| data.insert_temp(height_id, needed));
            ui.ctx()
                .request_discard("the agent composer changed height");
        }
        let action = egui::ScrollArea::vertical()
            .id_salt("agent_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                // At the smallest window the idle card would push the settings out of view.
                if !self.idle() {
                    self.now_card(ui, rendering);
                }
                if self.agent_busy {
                    self.activity_ui(ui);
                } else if self.transcript.plan.is_some() || !self.transcript.steps.is_empty() {
                    ui.collapsing("Run details", |ui| self.activity_ui(ui));
                }
                if notes.rows.is_empty() && draft.at.is_none() {
                    ui.label("Try asking:");
                    for prompt in crate::notes::EXAMPLE_PROMPTS {
                        if ui.small_button(prompt).clicked() {
                            self.prompt = prompt.to_owned();
                            ui.memory_mut(|memory| {
                                memory.request_focus(egui::Id::new(NOTE_PROMPT_ID))
                            });
                        }
                    }
                }
                let action =
                    crate::notes::ui(ui, notes, project, edit, &self.agents, self.agent_busy);
                if !self.transcript.note.is_empty() {
                    egui::ScrollArea::vertical()
                        .id_salt("agent_conversation")
                        .auto_shrink([false, true])
                        .max_height(140.0)
                        .show(ui, |ui| {
                            if !self.transcript.answer.is_empty() {
                                ui.strong("Latest reply");
                                ui.label(&self.transcript.answer);
                            }
                            egui::CollapsingHeader::new("Details")
                                .id_salt("agent_raw_log")
                                .show(ui, |ui| {
                                    for line in &self.transcript.log {
                                        ui.monospace(line);
                                    }
                                });
                        });
                }
                ui.separator();
                self.settings_ui(ui);
                action
            })
            .inner;
        (send, action)
    }

    /// Agent, readiness, model, effort and fallback, folded under one header that names the
    /// current choice. Set up opens it and scrolls to the readiness row.
    fn settings_ui(&mut self, ui: &mut egui::Ui) {
        let reveal = std::mem::take(&mut self.reveal_settings);
        egui::CollapsingHeader::new(self.settings_summary())
            // The salt keeps it open while a new choice changes its title.
            .id_salt("agent_settings")
            .open(reveal.then_some(true))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.add_enabled_ui(!self.agent_busy, |ui| {
                        egui::ComboBox::from_id_salt("agent_kind")
                            .selected_text(self.agent.label())
                            .show_ui(ui, |ui| {
                                for status in &self.agents {
                                    let word = readiness_word(status.readiness).to_lowercase();
                                    let label = format!("{} · {word}", status.kind.label());
                                    ui.selectable_value(&mut self.agent, status.kind, label);
                                }
                            });
                        let kind = self.agent;
                        if kind != self.config.default_agent()
                            && ui
                                .button("Use by default")
                                .on_hover_text("Studio and veecut agent start with this agent.")
                                .clicked()
                        {
                            self.update_config("the default agent", |config| {
                                config.agent.default = kind.name().into();
                            });
                        }
                        if ui
                            .add_enabled(
                                !self.agent_checks.running,
                                egui::Button::new("Check again"),
                            )
                            .on_disabled_hover_text("Checking which agents are ready.")
                            .clicked()
                        {
                            self.refresh_agents();
                        }
                    });
                    if self.agent_checks.running {
                        ui.spinner();
                    }
                });
                let status = ui.scope(|ui| self.status_ui(ui)).response;
                if reveal {
                    status.scroll_to_me(Some(egui::Align::Center));
                }
                let custom_command = self
                    .readiness(self.agent)
                    .is_some_and(|status| status.command_override);
                self.pick_ui(ui, custom_command);
                self.fallback_ui(ui);
            });
    }

    /// "OpenCode · Hy4 Flash · free": the agent and the model, cost and effort it runs with.
    fn settings_summary(&self) -> String {
        let kind = self.agent;
        if self
            .readiness(kind)
            .is_some_and(|status| status.command_override)
        {
            return format!("{} · custom command", kind.label());
        }
        let selection = self.picks.get(kind);
        let mut parts = vec![Cow::Borrowed(kind.label())];
        match selection.model.as_deref().or(kind.default_model()) {
            Some(id) => match self
                .models
                .get(&kind)
                .and_then(|models| models.iter().find(|choice| choice.id == id))
            {
                Some(choice) => {
                    parts.push(Cow::Borrowed(choice.name.as_str()));
                    parts.push(Cow::Borrowed(cost_word(choice.cost)));
                }
                None => parts.push(Cow::Borrowed(id)),
            },
            None => parts.push(Cow::Borrowed("default model")),
        }
        if let Some(effort) = &selection.effort {
            parts.push(Cow::Owned(format!("{effort} effort")));
        }
        parts.join(" · ")
    }

    fn pick_ui(&mut self, ui: &mut egui::Ui, custom_command: bool) {
        let kind = self.agent;
        if !custom_command {
            self.request_models(kind);
        }
        let before = self.picks.get(kind);
        let default_model = kind.default_model();
        let mut selection = before.clone();
        let models = self.models.get(&kind).map_or(&[][..], Vec::as_slice);
        let selected_id = before.model.as_deref().or(default_model);
        let unlisted = selected_id.filter(|_| self.unlisted_codex_id().is_some());
        let selected = selected_id.and_then(|id| models.iter().find(|choice| choice.id == id));
        let selected_label = selected.map_or_else(
            || {
                if let Some(id) = selected_id {
                    format!("{id} · COST UNKNOWN")
                } else {
                    "Agent default · COST UNKNOWN".into()
                }
            },
            model_label,
        );
        let tip = selected.map_or_else(
            || selected_id.unwrap_or("Set by the agent").into(),
            model_tooltip,
        );
        if custom_command {
            ui.small("The custom command chooses its own model and effort.");
            return;
        }
        ui.add_enabled_ui(!self.agent_busy, |ui| {
            let width = ui.available_width();
            ui.label("Model");
            egui::ComboBox::from_id_salt("agent_model")
                .width(width)
                .truncate()
                .selected_text(selected_label)
                .show_ui(ui, |ui| {
                    if default_model.is_none() {
                        ui.selectable_value(
                            &mut selection.model,
                            None,
                            "Agent default · COST UNKNOWN",
                        );
                    }
                    if let Some(id) = unlisted {
                        ui.selectable_value(
                            &mut selection.model,
                            Some(id.to_owned()),
                            format!("{id} · Not listed"),
                        );
                    }
                    for choice in models {
                        let mut label = model_label(choice);
                        if choice.sees_pictures {
                            label.push_str(" · Sees pictures");
                        }
                        let current = selection.model.as_deref().or(default_model);
                        if ui
                            .selectable_label(current == Some(choice.id.as_str()), label)
                            .on_hover_text(model_tooltip(choice))
                            .clicked()
                        {
                            selection.model = Some(choice.id.clone());
                        }
                    }
                })
                .response
                .on_hover_text(tip);
            if kind == AgentKind::Codex {
                if self.model_errors.contains_key(&kind) {
                    ui.small("Codex couldn't list models. These are built-in suggestions.");
                } else if self.model_requests.running.contains(&kind) {
                    ui.small("Checking the Codex model list…");
                }
            }
            egui::CollapsingHeader::new("Advanced").show(ui, |ui| {
                ui.label("Custom model id");
                ui.horizontal(|ui| {
                    let edit = ui.add(
                        egui::TextEdit::singleline(&mut self.custom_model)
                            .desired_width((width - 64.0).max(20.0)),
                    );
                    let enter =
                        edit.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                    if ui.button("Use").clicked() || enter {
                        match custom_model_id(&self.custom_model) {
                            Ok(id) => {
                                selection.model = Some(id);
                                self.custom_model.clear();
                                self.custom_error = None;
                            }
                            Err(error) => self.custom_error = Some(error),
                        }
                    }
                });
                if let Some(error) = self.custom_error {
                    ui.colored_label(BAD, error);
                }
                if let Some(error) = self.model_errors.get(&kind) {
                    ui.small(format!("Showing built-in models only: {error}"));
                }
            });
            let efforts = agent::efforts(kind, selection.model.as_deref());
            if !efforts.is_empty() {
                ui.horizontal(|ui| {
                    ui.label("Effort");
                    egui::ComboBox::from_id_salt("agent_effort")
                        .width(110.0)
                        .selected_text(selection.effort.as_deref().unwrap_or("Agent default"))
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut selection.effort, None, "Agent default");
                            for choice in &efforts {
                                let label =
                                    egui::RichText::new(format!("{} · {}", choice.id, choice.note));
                                let label = if choice.id == agent::ULTRACODE {
                                    label.color(WARN)
                                } else {
                                    label
                                };
                                ui.selectable_value(
                                    &mut selection.effort,
                                    Some(choice.id.into()),
                                    label,
                                );
                            }
                        });
                });
                if let Some(choice) = efforts.iter().find(|choice| {
                    choice.id == agent::ULTRACODE && selection.effort.as_deref() == Some(choice.id)
                }) {
                    ui.colored_label(WARN, choice.note);
                }
            }
        });
        if selection != before {
            self.picks.set(kind, selection);
            if let Err(error) = self.picks.save(kind) {
                self.notice = Some((
                    format!("Could not save {} choice: {error:#}", kind.label()),
                    true,
                ));
            }
        }
    }

    /// The selected agent's readiness, led by one plain sentence when it is missing or signed
    /// out, then its fix, with Copy and Connect when they help.
    fn status_ui(&mut self, ui: &mut egui::Ui) {
        let Some(status) = self.readiness(self.agent) else {
            ui.weak("Checking agent readiness...");
            return;
        };
        let kind = status.kind;
        let signed_out = self.signed_out.contains(&kind);
        match setup_sentence(status, signed_out) {
            Some(sentence) => {
                ui.label(sentence);
            }
            None if signed_out => {
                ui.colored_label(WARN, "Its last run was not signed in.");
            }
            None => {}
        }
        let word = readiness_word(status.readiness);
        let color = match status.readiness {
            Readiness::Ready => OK,
            Readiness::Unverified => TEXT_MUTED,
            _ => WARN,
        };
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(color, word);
            // "Signed out." and "Not installed." would only repeat the word.
            if status.detail.trim_end_matches('.') != word {
                ui.label(&status.detail);
            }
        });
        if let Some(fix) = &status.fix {
            ui.label(fix);
        }
        let command = fix_command(status, signed_out);
        let login = connect_login(status, signed_out);
        if command.is_none() && login.is_none() {
            return;
        }
        ui.horizontal(|ui| {
            if let Some(command) = command
                && ui.button("Copy").on_hover_text(command).clicked()
            {
                ui.ctx().copy_text(command.into());
                self.notice = Some((format!("Copied: {command}"), false));
            }
            if let Some(login) = login
                && ui
                    .button("Connect")
                    .on_hover_text("Sign in from a terminal.")
                    .clicked()
            {
                self.connect(kind, login, ui.ctx());
            }
        });
    }

    /// The fallback agents on one row, "If it can't run: stop" until one is ticked; opened, a
    /// toggle for each other agent, saved to `[agent] fallback`. A project the replay guard does
    /// not watch runs with one agent, so it gets a line saying so instead.
    fn fallback_ui(&mut self, ui: &mut egui::Ui) {
        if !self.project_guarded {
            ui.small(
                "If it can't run: stop. Only projects in this workspace's projects folder can \
                 switch to another agent.",
            );
            return;
        }
        let chain = self.fallback(self.agent);
        let summary = if chain.is_empty() {
            "If it can't run: stop".to_owned()
        } else {
            let names: Vec<&str> = chain.iter().map(|kind| kind.label()).collect();
            format!("If it can't run: try {}", names.join(", then "))
        };
        let mut toggled = None;
        ui.add_enabled_ui(!self.agent_busy, |ui| {
            // The salt keeps the row open while ticking changes its title.
            egui::CollapsingHeader::new(summary)
                .id_salt("agent_fallback")
                .show(ui, |ui| {
                    for (kind, mut on) in fallback_toggles(&chain, self.agent) {
                        if ui.checkbox(&mut on, kind.label()).changed() {
                            toggled = Some((kind, on));
                        }
                    }
                    ui.small(FALLBACK_HOVER);
                });
        });
        if let Some((kind, on)) = toggled {
            self.update_config("the fallback agents", |config| {
                let fallback = &mut config.agent.fallback;
                fallback.retain(|name| AgentKind::from_name(name) != Some(kind));
                if on {
                    fallback.push(kind.name().into());
                }
            });
        }
    }

    /// Runs `veecut connect` for `kind` in a terminal, with `--login` when `login`. On Linux, or
    /// when no terminal opens, copies the command instead. Either way readiness is checked again
    /// when the window regains focus.
    fn connect(&mut self, kind: AgentKind, login: bool, ctx: &egui::Context) {
        self.connect_pending = true;
        let failure = if cfg!(any(target_os = "macos", windows)) {
            match open_connect(kind, login) {
                Ok(()) => {
                    let message = format!(
                        "Sign in to {} in the terminal. Studio checks again when you come back.",
                        kind.label()
                    );
                    self.notice = Some((message, false));
                    return;
                }
                Err(error) => format!(" No terminal opened: {error:#}"),
            }
        } else {
            // ponytail: Linux copies the command; launch a terminal emulator if users ask for it.
            String::new()
        };
        let login = if login { " --login" } else { "" };
        let command = format!("veecut connect {}{login}", kind.name());
        ctx.copy_text(command.clone());
        let message = format!("Copied `{command}`. Run it in a terminal, then come back.{failure}");
        self.notice = Some((message, !failure.is_empty()));
    }

    /// Changes `config.toml` as `Picks::save` does: read it fresh, change it, write it back.
    fn update_config(&mut self, what: &str, change: impl FnOnce(&mut Config)) {
        let saved = Config::load().and_then(|mut config| {
            change(&mut config);
            config.save().map(|()| config)
        });
        match saved {
            Ok(config) => self.config = config,
            Err(error) => self.notice = Some((format!("Could not save {what}: {error:#}"), true)),
        }
    }
}

impl StepRow {
    fn ui(&self, ui: &mut egui::Ui, running: bool) {
        let elapsed = self.start.map(|start| {
            self.end
                .unwrap_or_else(Instant::now)
                .saturating_duration_since(start)
        });
        let failed = self.ok == Some(false);
        let mut heading = if failed {
            format!("Failed: {}", self.label)
        } else {
            self.label.clone()
        };
        if self.end.is_none() && !running {
            heading.push_str(" (interrupted)");
        } else if let Some(elapsed) = elapsed {
            use std::fmt::Write as _;
            let _ = write!(heading, " · {:.1} s", elapsed.as_secs_f64());
        }
        let heading = if failed {
            egui::RichText::new(heading).color(BAD)
        } else {
            heading.into()
        };
        egui::CollapsingHeader::new(heading)
            .id_salt((&self.id, self.start.or(self.end)))
            .show(ui, |ui| {
                if !self.detail.is_empty() {
                    ui.add(egui::Label::new(&self.detail).wrap().selectable(true));
                }
            });
        if failed {
            let mut lines = self.detail.lines();
            let error = lines
                .clone()
                .find(|line| line.trim_start().starts_with("Error:"))
                .or_else(|| lines.find(|line| !line.trim().is_empty()))
                .unwrap_or("The agent reported that this step failed.");
            ui.colored_label(BAD, error);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    #[test]
    fn step_feed_updates_rows_in_place_and_keeps_only_the_last_140() {
        let row = |index: usize, ok| StepRow {
            id: index.to_string(),
            label: "Read a file".into(),
            detail: String::new(),
            start: None,
            end: None,
            ok,
        };
        let mut steps = VecDeque::new();
        for index in 0..145 {
            record_step(&mut steps, row(index, None));
        }
        record_step(&mut steps, row(50, Some(false)));
        assert_eq!(steps.len(), 140);
        assert_eq!(steps[0].id, "5");
        assert_eq!(steps[45].ok, Some(false));
        assert_eq!(steps[139].id, "144");
    }

    #[test]
    fn antigravity_picker_labels_free_and_subscription_models() {
        let models = agent::known_models(AgentKind::Antigravity);
        assert_eq!(models[0].id, "gemini-4-hydrogen-medium");
        assert!(model_label(&models[0]).ends_with(" · FREE"));
        assert!(model_tooltip(&models[0]).contains("free Google account, weekly limit"));
        let paid = models
            .iter()
            .find(|m| m.id == "gemini-4-neon-medium")
            .unwrap();
        assert!(model_label(paid).ends_with(" · Google AI Pro"));
    }

    #[test]
    fn fallback_toggles_list_the_chain_in_order_then_the_rest() {
        use AgentKind::*;
        let toggles: Vec<_> = fallback_toggles(&[Codex, OpenCode], Claude).collect();
        let expected = [
            (Codex, true),
            (OpenCode, true),
            (Antigravity, false),
            (Gemini, false),
            (OhMyPi, false),
            (Acp, false),
        ];
        assert_eq!(toggles, expected);
        let toggles: Vec<_> = fallback_toggles(&[], Codex).collect();
        let expected = [
            (OpenCode, false),
            (Claude, false),
            (Antigravity, false),
            (Gemini, false),
            (OhMyPi, false),
            (Acp, false),
        ];
        assert_eq!(toggles, expected);
    }

    #[test]
    fn the_next_note_goes_to_the_chosen_agent_or_its_first_backup_that_can_run() {
        use AgentKind::*;
        let status = |kind, readiness| AgentStatus {
            kind,
            readiness,
            detail: String::new(),
            fix: None,
            command_override: false,
        };
        let agents = [
            status(OpenCode, Readiness::Ready),
            status(Claude, Readiness::SignedOut),
            status(Codex, Readiness::NotInstalled),
            status(Gemini, Readiness::Unverified),
        ];
        assert_eq!(
            next_route(&agents, OpenCode, &[], false),
            Route::Chosen(OpenCode)
        );
        assert_eq!(
            next_route(&agents, Gemini, &[], false),
            Route::Chosen(Gemini)
        );
        assert_eq!(
            next_route(&agents, Claude, &[Codex, OpenCode, Gemini], false),
            Route::Backup(Claude, OpenCode)
        );
        assert_eq!(
            next_route(&agents, Claude, &[Codex], false),
            Route::Nobody(Claude)
        );
        assert_eq!(
            next_route(&agents, Claude, &[], false),
            Route::Nobody(Claude)
        );
        assert_eq!(next_route(&agents, OpenCode, &[], true), Route::Checking);
        assert_eq!(
            next_route(&[], OpenCode, &[Claude], false),
            Route::Nobody(OpenCode)
        );
    }

    #[test]
    fn connect_scripts_quote_the_executable_once_inside_the_file() {
        let unix = connect_command(Path::new("/a b/it's/veecut"), "claude", true);
        assert_eq!(
            unix,
            "#!/bin/sh\n'/a b/it'\\''s/veecut' connect claude --login\n"
        );
        let windows = connect_cmd(Path::new(r"C:\a b\R&D 100%!\veecut.exe"), "codex", false);
        let lines: Vec<_> = windows.split("\r\n").collect();
        let expected = [
            "@echo off",
            "setlocal DisableDelayedExpansion",
            "chcp 65001 >nul",
            r#""C:\a b\R&D 100%%!\veecut.exe" connect codex"#,
            "pause",
            "",
        ];
        assert_eq!(lines, expected);
    }

    #[test]
    fn connect_signs_in_agents_without_a_sign_in_check() {
        let status = |kind, readiness, command_override| AgentStatus {
            kind,
            readiness,
            detail: String::new(),
            fix: None,
            command_override,
        };
        let gemini = status(AgentKind::Gemini, Readiness::Unverified, false);
        assert_eq!(connect_login(&gemini, false), Some(true));
        let custom = status(AgentKind::Gemini, Readiness::Unverified, true);
        assert_eq!(connect_login(&custom, true), None);
        let claude = status(AgentKind::Claude, Readiness::SignedOut, false);
        assert_eq!(connect_login(&claude, false), Some(false));
        let codex = status(AgentKind::Codex, Readiness::Ready, false);
        assert_eq!(connect_login(&codex, false), None);
        assert_eq!(connect_login(&codex, true), Some(true));
        let missing = status(AgentKind::Codex, Readiness::NotInstalled, false);
        assert_eq!(connect_login(&missing, true), None);
    }

    #[cfg(unix)]
    #[test]
    fn the_connect_script_replaces_a_planted_link_instead_of_writing_through_it() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("target");
        fs::write(&target, "keep").unwrap();
        let script = dir.path().join("connect.command");
        std::os::unix::fs::symlink(&target, &script).unwrap();
        write_script(&script, "new").unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "keep");
        let file = fs::symlink_metadata(&script).unwrap();
        assert!(file.file_type().is_file());
        assert_eq!(file.permissions().mode() & 0o777, 0o700);
        assert_eq!(fs::read_to_string(&script).unwrap(), "new");
    }

    #[cfg(unix)]
    #[test]
    fn connect_command_runs_the_executable_from_a_folder_with_a_space_and_a_quote() {
        use std::{os::unix::fs::PermissionsExt, process::Command};
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("Joe's apps");
        fs::create_dir(&bin).unwrap();
        let fake = bin.join("veecut");
        let prints_its_arguments = "#!/bin/sh\nprintf '%s\\n' \"$@\"\n";
        fs::write(&fake, prints_its_arguments).unwrap();
        let mode = fs::Permissions::from_mode(0o755);
        fs::set_permissions(&fake, mode).unwrap();
        let script = dir.path().join("connect.command");
        write_script(&script, &connect_command(&fake, "claude", false)).unwrap();
        let output = Command::new("sh").arg(&script).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(String::from_utf8_lossy(&output.stdout), "connect\nclaude\n");
    }

    #[cfg(windows)]
    #[test]
    fn connect_cmd_runs_the_executable_from_a_folder_with_a_space_ampersand_percent_and_bang() {
        use std::process::Command;
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("R&D 100%!");
        fs::create_dir(&bin).unwrap();
        let fake = bin.join("fake.cmd");
        fs::write(&fake, "@echo %*\r\n").unwrap();
        // Without the closing `pause`, which would wait for a key.
        let text = connect_cmd(&fake, "claude", true);
        let text = text.strip_suffix("pause\r\n").unwrap();
        let run = dir.path().join("connect.cmd");
        fs::write(&run, text).unwrap();
        // With delayed expansion on, as some machines set it, the script must turn it off.
        let output = Command::new("cmd")
            .args(["/V:ON", "/C"])
            .arg(&run)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(stdout.trim_end(), "connect claude --login", "{output:?}");
    }
}
