use std::{borrow::Cow, fs, path::Path};

use anyhow::Context as _;
use veecut_engine::{
    agent::{ModelCost, Readiness},
    config,
    project::ItemBody,
};

use super::{
    AgentKind, AgentStatus, AgentTranscript, HashSet, Instant, ModelChoice, Project, Selection,
    Services, agent, custom_model_id, egui, reason, usage_line,
};
use crate::{
    icons::Icon,
    theme::{BAD, OK, TEXT_MUTED, WARN},
};

/// What the row over the prompt box says about a run.
pub(crate) struct RunLine {
    pub title: String,
    pub detail: String,
    /// Nothing was heard for so long that it may be stuck.
    pub quiet: bool,
}

pub(super) struct StepRow {
    pub(super) id: String,
    pub(super) kind: agent::StepKind,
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

/// What an agent does right now, for somebody who does not know its tools.
fn plain_step(step: &StepRow) -> &str {
    /// Labels of the engine that say more than their kind, in words anybody knows.
    const CLEAR: [&str; 5] = [
        "Cutting spoken words",
        "Making the voice-over",
        "Making media with Higgsfield",
        "Waiting for Higgsfield",
        "Searching the web",
    ];
    if CLEAR.contains(&step.label.as_str()) {
        return &step.label;
    }
    match step.kind {
        agent::StepKind::Read => "Reading your edit",
        agent::StepKind::Search => "Looking for the right spot",
        agent::StepKind::Edit => "Changing the edit",
        agent::StepKind::Frame => "Looking at the picture",
        agent::StepKind::Render => "Making a test video",
        _ => "Working on it",
    }
}

impl AgentTranscript {
    /// Why it stopped, from the last thing it said that is meant for a person: a line that names
    /// an error, or else the last one.
    pub(super) fn last_words(&self) -> Option<String> {
        let log = self.log.iter().map(String::as_str);
        let lines: Vec<String> = log
            .map(without_colors)
            .filter(|line| readable(line))
            .collect();
        let bad = |line: &&String| {
            let line = line.to_lowercase();
            ["error", "limit", "fail"]
                .iter()
                .any(|sign| line.contains(sign))
        };
        let line = lines.iter().rev().find(bad).or(lines.last()).cloned();
        let answer = || {
            self.answer
                .lines()
                .rev()
                .map(str::trim)
                .find(|line| readable(line))
        };
        let line = line.or_else(|| answer().map(str::to_owned))?;
        let plain = match line.split_once(':') {
            Some((sign, rest)) if sign.trim().eq_ignore_ascii_case("error") => rest.trim(),
            _ => &line,
        };
        Some(plain.chars().take(300).collect())
    }
}

/// `line` without what colors it in a terminal.
fn without_colors(line: &str) -> String {
    let mut plain = String::new();
    let mut parts = line.split('\u{1b}');
    plain.push_str(parts.next().unwrap_or_default());
    for part in parts {
        let end = part.find(|c: char| c.is_ascii_alphabetic());
        plain.push_str(end.map_or("", |end| &part[end + 1..]));
    }
    plain.trim().to_owned()
}

/// Neither an event for a program nor a step of a crash report.
fn readable(line: &str) -> bool {
    let line = line.trim();
    let event = line.starts_with('{') || line.starts_with("at ") || line.starts_with("Node.js v");
    !event && line.chars().any(char::is_alphabetic)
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

/// A readiness check in a word or two.
pub(super) fn readiness_word(readiness: Readiness) -> &'static str {
    match readiness {
        Readiness::Ready => "Ready",
        Readiness::SignedOut => "Signed out",
        Readiness::NotInstalled => "Not installed",
        Readiness::NeedsModel => "Needs a model",
        Readiness::CheckFailed => "Check failed",
        Readiness::Unverified => "Not checked",
    }
}

/// Whether Sign in is offered for `status`, and with `--login`: for a built-in agent that is
/// signed out, has no sign-in check ("Not checked", which sign-in alone can settle), or whose last
/// run was not signed in.
pub(super) fn sign_in_flag(status: &AgentStatus, signed_out: bool) -> Option<bool> {
    if status.command_override {
        return None;
    }
    match status.readiness {
        Readiness::SignedOut => Some(signed_out),
        Readiness::Unverified => Some(true),
        Readiness::NotInstalled => None,
        Readiness::Ready | Readiness::NeedsModel | Readiness::CheckFailed => {
            signed_out.then_some(true)
        }
    }
}

/// When a fallback agent starts and what it gets, for the toggles' hover text.
const FALLBACK_HOVER: &str = "When your agent cannot work, the one you tick takes over, with its \
    own model. It gets the request and any shared picture, and may cost money.";

/// The "If it can't run, try:" toggles for a run that starts with `first`: the saved chain in
/// order, then the other connected agents, each with whether it is in the chain.
fn fallback_toggles(
    chain: &[AgentKind],
    first: AgentKind,
    connected: &[AgentKind],
) -> impl Iterator<Item = (AgentKind, bool)> {
    let rest = connected
        .iter()
        .copied()
        .filter(move |kind| *kind != first && !chain.contains(kind));
    chain
        .iter()
        .map(|&kind| (kind, true))
        .chain(rest.map(|kind| (kind, false)))
}

/// Who takes the next note.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Route {
    /// The answer depends on a check that is still running; notes wait for it.
    Checking,
    /// The chosen agent can run.
    Chosen(AgentKind),
    /// The chosen agent cannot run, so the first backup in its chain that can takes the note.
    Backup(AgentKind, AgentKind),
    /// Neither the chosen agent nor a backup can run.
    Nobody(AgentKind),
}

/// Who takes a note for `chosen` now, by the last readiness checks: `chosen` when it can run,
/// else the first agent in `fallback` that can. A run can still switch later, for a limit the
/// check cannot see.
fn next_route(
    agents: &[AgentStatus],
    chosen: AgentKind,
    fallback: &[AgentKind],
    checking: impl Fn(AgentKind) -> bool,
) -> Route {
    for &kind in std::iter::once(&chosen).chain(fallback) {
        if checking(kind) {
            return Route::Checking;
        }
        if agents
            .iter()
            .any(|status| status.kind == kind && status.can_run())
        {
            return if kind == chosen {
                Route::Chosen(kind)
            } else {
                Route::Backup(chosen, kind)
            };
        }
    }
    Route::Nobody(chosen)
}

/// What the readiness check found about an agent that cannot run, to follow its name.
fn cannot_run(status: Option<&AgentStatus>) -> &'static str {
    match status.map(|status| status.readiness) {
        Some(Readiness::NotInstalled) => "is not installed",
        Some(Readiness::SignedOut) => "is signed out",
        Some(Readiness::NeedsModel) => "needs a model",
        Some(Readiness::CheckFailed) => "cannot run",
        // Ready and unchecked agents can run; no status means no check reported the agent.
        Some(Readiness::Ready | Readiness::Unverified) | None => "was not found",
    }
}

/// The picker entry for a run without a chosen model.
fn no_model_label(kind: AgentKind) -> &'static str {
    match kind {
        // The engine then picks one of OpenCode's free models that keep text private.
        AgentKind::OpenCode => "Picked for you · FREE",
        _ => "Agent default · COST UNKNOWN",
    }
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

/// Writes the sign-in script into VeeCut's folder and opens it, which runs it in a terminal.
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
    pub(super) fn readiness(&self, kind: AgentKind) -> Option<&AgentStatus> {
        self.agents.iter().find(|status| status.kind == kind)
    }

    /// Who takes a note sent to `kind` now.
    fn route(&self, kind: AgentKind) -> Route {
        next_route(&self.agents, kind, &self.fallback(kind), |kind| {
            self.agent_checks.checking(kind)
        })
    }

    /// Why a note for `kind` cannot run now. None when `kind` or an agent in its fallback chain can
    /// take it.
    pub(crate) fn note_disabled_reason(&self, kind: AgentKind) -> Option<String> {
        if !self.connected.contains(&kind) {
            return Some(format!("{} is not connected.", kind.label()));
        }
        match self.route(kind) {
            Route::Checking => Some("Checking which agents are ready.".into()),
            Route::Chosen(_) | Route::Backup(..) => None,
            Route::Nobody(_) => {
                let state = cannot_run(self.readiness(kind));
                let backups = if self.fallback(kind).is_empty() {
                    ""
                } else {
                    ", and no backup can run"
                };
                Some(format!("{} {state}{backups}.", kind.label()))
            }
        }
    }

    /// Don't mistake an offline suggestion, a pending lookup or a command override
    /// for a successful Codex catalog lookup.
    fn unlisted_codex_id(&self, kind: AgentKind) -> Option<&str> {
        if kind != AgentKind::Codex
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
    fn route_line(&self, kind: AgentKind) -> Option<(String, egui::Color32)> {
        match self.route(kind) {
            Route::Chosen(kind) => {
                if let Some(id) = self.unlisted_codex_id(kind) {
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
                    format!("{} will take this request.{caveat}", kind.label()),
                    TEXT_MUTED,
                ))
            }
            Route::Backup(chosen, backup) => Some((
                format!(
                    "{} {}. {} will take this request.",
                    chosen.label(),
                    cannot_run(self.readiness(chosen)),
                    backup.label()
                ),
                WARN,
            )),
            Route::Checking | Route::Nobody(_) => None,
        }
    }

    fn quiet(&self, now: Instant, rendering: bool) -> Option<u64> {
        quiet_for(
            self.agent_started?,
            self.last_agent_output,
            now,
            rendering || self.transcript.rendering,
        )
    }

    /// No agent has run or answered yet.
    fn idle(&self) -> bool {
        self.agent_started.is_none()
            && !self.transcript.failed
            && !self.transcript.stopped
            && self.transcript.result.is_none()
            && self.transcript.switches.is_empty()
            && self.transcript.summary.is_none()
    }

    fn activity_label(&self, now: Instant) -> String {
        let kind = self
            .transcript
            .kind
            .or(self.agent)
            .map_or("Agent", AgentKind::label);
        if let Some(start) = self.agent_started {
            let elapsed = clock(now.saturating_duration_since(start).as_secs());
            if self.last_agent_output.is_none() {
                format!("Starting {kind}… {elapsed}")
            } else {
                format!("{kind} is working… {elapsed}")
            }
        } else if self.transcript.failed || self.transcript.stopped {
            format!("{kind} stopped")
        } else if self.transcript.result.is_some() {
            "Waiting for you".into()
        } else {
            "Nothing running".into()
        }
    }

    /// The row over the prompt box while an agent works: who for how long, and at what. Somebody
    /// chose at `patient` to go on waiting for one that says nothing.
    pub(crate) fn run_line(&self, rendering: bool, patient: Option<Instant>) -> RunLine {
        let now = Instant::now();
        let title = self.activity_label(now);
        let waits = patient.is_some_and(|since| {
            quiet_for(since, None, now, rendering || self.transcript.rendering).is_none()
        });
        if let Some(seconds) = self.quiet(now, rendering).filter(|_| !waits) {
            return RunLine {
                title,
                detail: format!("No news for {}. It may be stuck.", clock(seconds)),
                quiet: true,
            };
        }
        let steps = &self.transcript.steps;
        let step = steps.iter().rev().find(|step| step.end.is_none());
        let detail = match (step.or(steps.back()), self.transcript.switches.last()) {
            (None, Some((from, why, to))) => format!(
                "{} {}. {} is doing it instead.",
                from.label(),
                reason(*why),
                to.label()
            ),
            _ if self.transcript.rendering => "Making a test video".into(),
            (Some(step), _) => plain_step(step).into(),
            (None, None) => String::new(),
        };
        RunLine {
            title,
            detail,
            quiet: false,
        }
    }

    /// An agent has run, so there is something to say about it.
    pub(crate) fn has_run(&self) -> bool {
        !self.idle()
    }

    /// The agents a failed request can go to.
    pub(crate) fn able_agents(&self) -> impl Iterator<Item = AgentKind> {
        let able = self.agents.iter().filter(|status| status.can_run());
        able.map(|status| status.kind)
    }

    /// The dot beside the agent's name, and what it means.
    pub(crate) fn agent_state(&self, kind: AgentKind) -> (egui::Color32, &'static str) {
        let checked = self.readiness(kind);
        match checked.map(|status| status.readiness) {
            None => (TEXT_MUTED, "Checking"),
            Some(readiness @ Readiness::Unverified) => (TEXT_MUTED, readiness_word(readiness)),
            Some(Readiness::Ready) if self.signed_out.contains(&kind) => (WARN, "Signed out"),
            Some(readiness @ Readiness::Ready) => (OK, readiness_word(readiness)),
            Some(readiness) => (WARN, readiness_word(readiness)),
        }
    }

    /// Why `kind` will not take the next request, or that a backup will.
    pub(crate) fn agent_warning(&self, kind: AgentKind) -> Option<String> {
        if let Route::Nobody(_) = self.route(kind) {
            return self.note_disabled_reason(kind);
        }
        let (line, color) = self.route_line(kind)?;
        (color == WARN).then_some(line)
    }

    /// What the running or last request did: who switched to whom, the plan, every step, what it
    /// used and what it answered.
    pub(crate) fn run_ui(&self, ui: &mut egui::Ui) {
        crate::kit::scroll(ui, "agent_run", 400.0, |ui| {
            ui.heading(self.activity_label(Instant::now()));
            ui.weak(&self.transcript.note);
            for (from, _, to) in &self.transcript.switches {
                let line = format!(
                    "{} could not run. Continuing with {}.",
                    from.label(),
                    to.label()
                );
                ui.colored_label(WARN, line);
            }
            let error = self.transcript.result.as_deref();
            if let Some(error) = error.filter(|_| self.transcript.failed) {
                ui.colored_label(BAD, error);
            }
            if let Some(start) = self.agent_started {
                ui.weak(usage_line(
                    self.transcript.usage.as_ref(),
                    start.elapsed().as_secs_f64(),
                    self.transcript.kind,
                ));
            } else if let Some(summary) = &self.transcript.summary {
                ui.weak(summary);
            }
            self.activity_ui(ui);
            if !self.transcript.answer.is_empty() {
                ui.strong("Reply");
                ui.label(&self.transcript.answer);
            }
            if !self.transcript.log.is_empty() {
                egui::CollapsingHeader::new("Log")
                    .id_salt("agent_raw_log")
                    .show(ui, |ui| {
                        for line in &self.transcript.log {
                            ui.monospace(line);
                        }
                    });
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

    /// Who takes the requests, whether they can, and with which model, effort and backup.
    pub(crate) fn who_ui(&mut self, ui: &mut egui::Ui, kind: AgentKind) {
        self.request_models(kind);
        let mut chosen = kind;
        ui.add_enabled_ui(!self.agent_busy, |ui| {
            egui::ComboBox::from_id_salt("agent_kind")
                .width(ui.available_width())
                .icon(crate::kit::caret)
                .selected_text(kind.label())
                .show_ui(ui, |ui| {
                    for &other in &self.connected {
                        let label = match self.readiness(other) {
                            Some(status) if !status.can_run() => format!(
                                "{} · {}",
                                other.label(),
                                readiness_word(status.readiness).to_lowercase()
                            ),
                            _ => other.label().into(),
                        };
                        ui.selectable_value(&mut chosen, other, label);
                    }
                })
                .response
                .accessible_name("Agent");
        });
        if chosen != kind {
            self.send_notes_to(chosen);
        }
        self.status_ui(ui, kind);
        self.pick_ui(ui, kind);
        self.free_hand_ui(ui, kind);
        self.fallback_ui(ui, kind);
        ui.separator();
        if ui.button((Icon::PLUGS_CONNECTED, "Connections")).clicked() {
            self.open_connections(None);
        }
    }

    /// Whether the agent may design outside VeeCut's commands. Off until the person says so, and
    /// not there on a computer where VeeCut cannot lock the recordings.
    fn free_hand_ui(&mut self, ui: &mut egui::Ui, kind: AgentKind) {
        if !cfg!(target_os = "macos") {
            return;
        }
        let mut on = self.config.agent.free_hand;
        let row = |ui: &mut egui::Ui| crate::kit::toggle_row(ui, "Free hand", &mut on).changed();
        let switched = ui.add_enabled_ui(!self.agent_busy, row).inner;
        ui.small(if !on {
            "Off: it edits with VeeCut's own tools."
        } else if kind.free_hand() {
            "It can design its own graphics, write files and run programs for them, and download \
             tools. Your recordings, other edits and keys stay locked. Use it with footage and \
             skills you trust."
        } else {
            "Works with Claude, Codex and OpenCode. Choose one, or turn this off."
        });
        if switched {
            self.update_config("Free hand", |config| config.agent.free_hand = on);
        }
    }

    /// Makes `kind` the agent that gets the notes, here and in `veecut agent`.
    pub(super) fn send_notes_to(&mut self, kind: AgentKind) {
        self.update_config("who takes your requests", |config| {
            config.agent.default = Some(kind.name().into());
        });
    }

    /// The models `kind` offers, as last listed. The caller saves what is picked.
    pub(super) fn model_combo(
        &self,
        ui: &mut egui::Ui,
        kind: AgentKind,
        selection: &mut Selection,
    ) {
        let default_model = kind.default_model();
        let models = self.models.get(&kind).map_or(&[][..], Vec::as_slice);
        let selected_id = selection.model.clone().or(default_model.map(str::to_owned));
        let selected_id = selected_id.as_deref();
        let unlisted = selected_id.filter(|_| self.unlisted_codex_id(kind).is_some());
        let selected = selected_id.and_then(|id| models.iter().find(|choice| choice.id == id));
        let needs_model = self
            .readiness(kind)
            .is_some_and(|status| status.readiness == Readiness::NeedsModel);
        let selected_label = match (selected, selected_id) {
            (Some(choice), _) => model_label(choice),
            (None, Some(id)) => format!("{id} · COST UNKNOWN"),
            (None, None) if needs_model => "Choose a model".into(),
            (None, None) => no_model_label(kind).into(),
        };
        let tip = selected.map_or_else(
            || selected_id.unwrap_or("Set by the agent").into(),
            model_tooltip,
        );
        egui::ComboBox::from_id_salt("agent_model")
            .icon(crate::kit::caret)
            .width(ui.available_width())
            .truncate()
            .selected_text(selected_label)
            .show_ui(ui, |ui| {
                if default_model.is_none() {
                    ui.selectable_value(&mut selection.model, None, no_model_label(kind));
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
    }

    /// Remembers a changed model or effort for `kind`. An agent that needs a model is checked
    /// again, since the choice decides that check.
    pub(super) fn pick(&mut self, kind: AgentKind, selection: Selection) {
        if selection == self.picks.get(kind) {
            return;
        }
        self.picks.set(kind, selection);
        if let Err(error) = self.picks.save(kind) {
            self.notice = Some((
                format!("Could not save {} choice: {error:#}", kind.label()),
                true,
            ));
        }
        if self
            .readiness(kind)
            .is_some_and(|status| status.readiness == Readiness::NeedsModel)
        {
            self.agent_checks.request(kind);
        }
    }

    fn pick_ui(&mut self, ui: &mut egui::Ui, kind: AgentKind) {
        if self
            .readiness(kind)
            .is_some_and(|status| status.command_override)
        {
            ui.small("The custom command chooses its own model and effort.");
            return;
        }
        self.request_models(kind);
        let mut selection = self.picks.get(kind);
        ui.add_enabled_ui(!self.agent_busy, |ui| {
            let width = ui.available_width();
            ui.label("Model");
            self.model_combo(ui, kind, &mut selection);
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
                        .icon(crate::kit::caret)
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
        self.pick(kind, selection);
    }

    /// What the last check found. The agent's card in Connections has the way to fix it.
    fn status_ui(&self, ui: &mut egui::Ui, kind: AgentKind) {
        let Some(status) = self
            .readiness(kind)
            .filter(|_| !self.agent_checks.checking(kind))
        else {
            ui.weak("Checking...");
            return;
        };
        if self.signed_out.contains(&kind) {
            ui.colored_label(WARN, "Its last run was not signed in.");
        }
        let word = readiness_word(status.readiness);
        let (color, _) = self.agent_state(kind);
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(color, word);
            // "Signed out." and "Not installed." would only repeat the word.
            if status.detail.trim_end_matches('.') != word {
                ui.label(&status.detail);
            }
        });
    }

    /// The fallback agents on one row, "If it can't run: stop" until one is ticked; opened, a
    /// toggle for each other connected agent, saved to `[agent] fallback`. With no other agent, or
    /// in a project the replay guard does not watch, a line says so instead.
    fn fallback_ui(&mut self, ui: &mut egui::Ui, kind: AgentKind) {
        if self.connected.len() < 2 {
            ui.small("If it can't run: stop. Connect another agent to have a backup.");
            return;
        }
        if !self.project_guarded {
            ui.small("If it can't run: stop. A backup needs a project from this workspace.");
            return;
        }
        let chain = self.fallback(kind);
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
                    for (kind, mut on) in fallback_toggles(&chain, kind, &self.connected) {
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
    /// when no terminal opens, copies the command instead. Either way `kind` is checked again when
    /// the window regains focus.
    pub(super) fn sign_in(&mut self, kind: AgentKind, login: bool, ctx: &egui::Context) {
        self.signing_in.insert(kind);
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
            kind: agent::StepKind::Tool,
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
    fn fallback_toggles_list_the_chain_in_order_then_the_other_connected_agents() {
        use AgentKind::*;
        let connected = [Claude, Hermes, OpenCode, Codex];
        let toggles: Vec<_> = fallback_toggles(&[Codex, OpenCode], Claude, &connected).collect();
        assert_eq!(toggles, [(Codex, true), (OpenCode, true), (Hermes, false)]);
        let toggles: Vec<_> = fallback_toggles(&[], Codex, &connected).collect();
        assert_eq!(
            toggles,
            [(Claude, false), (Hermes, false), (OpenCode, false)]
        );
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
            status(Hermes, Readiness::NeedsModel),
        ];
        let route = |chosen, fallback: &[AgentKind], checking: &[AgentKind]| {
            next_route(&agents, chosen, fallback, |kind| checking.contains(&kind))
        };
        assert_eq!(route(OpenCode, &[], &[]), Route::Chosen(OpenCode));
        assert_eq!(route(Gemini, &[], &[]), Route::Chosen(Gemini));
        assert_eq!(
            route(Claude, &[Codex, OpenCode, Gemini], &[]),
            Route::Backup(Claude, OpenCode)
        );
        assert_eq!(route(Claude, &[Codex, Hermes], &[]), Route::Nobody(Claude));
        assert_eq!(route(Claude, &[], &[]), Route::Nobody(Claude));
        assert_eq!(route(OhMyPi, &[Claude], &[]), Route::Nobody(OhMyPi));
        // Only a check the answer depends on is worth waiting for.
        assert_eq!(route(OpenCode, &[], &[OpenCode]), Route::Checking);
        assert_eq!(route(Claude, &[OpenCode], &[OpenCode]), Route::Checking);
        assert_eq!(
            route(OpenCode, &[Codex], &[Codex, Claude]),
            Route::Chosen(OpenCode)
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
    fn sign_in_is_offered_to_agents_without_a_sign_in_check() {
        let status = |kind, readiness, command_override| AgentStatus {
            kind,
            readiness,
            detail: String::new(),
            fix: None,
            command_override,
        };
        let gemini = status(AgentKind::Gemini, Readiness::Unverified, false);
        assert_eq!(sign_in_flag(&gemini, false), Some(true));
        let custom = status(AgentKind::Gemini, Readiness::Unverified, true);
        assert_eq!(sign_in_flag(&custom, true), None);
        let claude = status(AgentKind::Claude, Readiness::SignedOut, false);
        assert_eq!(sign_in_flag(&claude, false), Some(false));
        let codex = status(AgentKind::Codex, Readiness::Ready, false);
        assert_eq!(sign_in_flag(&codex, false), None);
        assert_eq!(sign_in_flag(&codex, true), Some(true));
        let missing = status(AgentKind::Codex, Readiness::NotInstalled, false);
        assert_eq!(sign_in_flag(&missing, true), None);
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
