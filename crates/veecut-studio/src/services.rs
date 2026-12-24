use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    thread,
    time::Instant,
};

use eframe::egui;
use veecut_engine::{
    agent::{self, AgentKind, AgentStatus, Everywhere, FailureKind, ModelChoice, Selection, Usage},
    config::Config,
    look::{self, LookPack},
    project::{PROJECT_FILE, Project, StyleSource, VideoKind},
    skills,
    workspace::Workspace,
};

#[path = "agent_panel.rs"]
mod agent_panel;
#[path = "connections.rs"]
mod connections;
#[cfg(all(test, unix))]
pub(crate) use connections::tests::isolated;
#[path = "styles_panel.rs"]
mod styles_panel;

use crate::generate_panel::{
    Account, Action as GenerateAction, Event as GenerateEvent, GeneratePanel,
};
use crate::notes::{Note, State};
use crate::theme::{WARN, title};
#[cfg(test)]
use agent_panel::quiet_for;
use connections::Connections;
pub(crate) use connections::{Card, KeyService};
use styles_panel::{ApplyDialog, LibraryPreviews, StyleCard, StyleFilter};
pub(crate) const STYLE_SEARCH: &str = "style_search";
pub(crate) use styles_panel::{
    StyleAction, StyleDrop, StyleNav, StyleShot, StyleTrial, style_title,
};
use veecut_engine::generate::{self, Higgsfield};

struct PartCheck {
    sources: Arc<BTreeMap<String, StyleSource>>,
    result: Option<BTreeMap<String, skills::PartState>>,
}

enum Event {
    Catalog(Result<Option<skills::Catalog>, String>),
    /// One agent's readiness, with the ticket of the check that found it.
    Agent(u64, AgentStatus),
    Output(Instant, agent::Output),
    Models(AgentKind, Result<Vec<ModelChoice>, String>),
    /// Whether the service accepted this key, or why it could not be asked.
    Key(KeyService, String, Result<bool, String>),
    /// What the agent's own settings hold now, and why a change to them failed.
    Anywhere(AgentKind, Result<Everywhere, String>, Option<String>),
    /// The run ended: `Ok`, or the error and, when the agent itself could not work, why.
    AgentDone(Result<(), String>, Option<agent::Unavailable>),
    AgentStopped,
    SkillsDone(Result<String, String>),
    Installed(
        Vec<skills::InstalledSkill>,
        HashMap<String, StyleCard>,
        HashSet<String>,
    ),
    PartsChecked(
        Arc<BTreeMap<String, StyleSource>>,
        BTreeMap<String, skills::PartState>,
    ),
    Checked(String, String),
    Generate(Box<GenerateEvent>),
}

#[derive(Default)]
struct AgentTranscript {
    note: String,
    /// The agent working now; a fallback switch replaces it.
    kind: Option<AgentKind>,
    failed: bool,
    stopped: bool,
    rendering: bool,
    streamed_answer: bool,
    answer: String,
    result: Option<String>,
    /// Agents given up on during this run: (agent, why, the agent that took over).
    switches: Vec<(AgentKind, FailureKind, AgentKind)>,
    /// The run ended because no agent could work.
    unavailable: Option<agent::Unavailable>,
    /// The latest cumulative usage the agent reported during this run.
    usage: Option<Usage>,
    /// Time, tokens and cost of the finished run.
    summary: Option<String>,
    log: VecDeque<String>,
    steps: VecDeque<agent_panel::StepRow>,
    plan: Option<Vec<agent::PlanItem>>,
}

impl AgentTranscript {
    fn record(&mut self, output: agent::Output) {
        match output {
            agent::Output::Answer(text) => {
                if !self.streamed_answer && !self.answer.is_empty() {
                    self.answer.push('\n');
                }
                self.answer.push_str(&text);
            }
            agent::Output::Log(line) => self.push_log(line),
            agent::Output::Usage(usage) => self.usage = Some(usage),
            agent::Output::Rendering(rendering) => self.rendering = rendering,
            agent::Output::Step {
                id,
                kind,
                label,
                detail,
                start,
                end,
                ok,
            } => {
                agent_panel::record_step(
                    &mut self.steps,
                    agent_panel::StepRow {
                        id,
                        kind,
                        label,
                        detail,
                        start,
                        end,
                        ok,
                    },
                );
            }
            agent::Output::Plan(plan) => self.plan = Some(plan),
            agent::Output::Switched { to, after } => {
                self.push_log(format!(
                    "{} could not run: {} Continuing with {}.",
                    after.agent.label(),
                    after.message,
                    to.label()
                ));
                self.switches.push((after.agent, after.kind, to));
                self.kind = Some(to);
                // The next agent starts over: its reply, plan and steps are its own, and a
                // render the agent before had started ended with it.
                self.answer.clear();
                self.plan = None;
                self.steps.clear();
                self.rendering = false;
            }
        }
    }

    fn push_log(&mut self, line: String) {
        // ponytail: retain 2,000 raw records; use a disk log if longer tool history matters.
        if self.log.len() == 2_000 {
            self.log.pop_front();
        }
        self.log.push_back(line);
    }

    /// How the run of a note sent to `sent` with `model` ended. After a switch the note takes the
    /// agent that did the work, with its saved selection; when no agent could work, the agent the
    /// error is about. The message lists each switch in order, then the error.
    fn outcome(&self, sent: AgentKind, model: &Selection, picks: &Picks) -> NoteOutcome {
        let failed = self.stopped || self.failed;
        let agent = self
            .unavailable
            .as_ref()
            .map_or(self.kind.unwrap_or(sent), |error| error.agent);
        let mut parts: Vec<String> = self
            .switches
            .iter()
            .map(|(from, why, _)| format!("{} {}.", from.label(), reason(*why)))
            .collect();
        if !parts.is_empty() && self.unavailable.is_none() {
            parts.push(format!("Ran with {}.", agent.label()));
        }
        if failed {
            parts.extend(self.result.clone());
        }
        let message = (!parts.is_empty()).then(|| parts.join(" "));
        NoteOutcome {
            state: if failed { State::Failed } else { State::Done },
            cost: self.usage.as_ref().and_then(|usage| usage.cost_usd),
            message,
            stopped: self.stopped,
            agent,
            model: if agent == sent {
                model.clone()
            } else {
                picks.get(agent)
            },
            unavailable: self.unavailable.is_some(),
        }
    }
}

/// Why an agent could not work, to follow its name in a sentence.
fn reason(kind: FailureKind) -> &'static str {
    match kind {
        FailureKind::NotInstalled => "is not installed",
        FailureKind::SignedOut => "is not signed in",
        FailureKind::Limit => "hit its limit",
        FailureKind::ModelUnavailable => "cannot use its model",
    }
}

/// The model and effort chosen for each agent, as kept in config.toml.
#[derive(Default)]
pub(crate) struct Picks(HashMap<AgentKind, Selection>);

impl Picks {
    fn from_config(config: &Config) -> Self {
        Self(
            AgentKind::ALL
                .into_iter()
                .map(|kind| (kind, config.agent_selection(kind)))
                .collect(),
        )
    }

    fn get(&self, kind: AgentKind) -> Selection {
        self.0.get(&kind).cloned().unwrap_or_default()
    }

    fn model(&self, kind: AgentKind) -> Option<&str> {
        self.0.get(&kind)?.model.as_deref()
    }

    /// Remembers `new` for `kind`. A new model drops an effort it does not offer.
    fn set(&mut self, kind: AgentKind, mut new: Selection) -> Selection {
        if new.model != self.get(kind).model
            && let Some(effort) = &new.effort
            && !agent::efforts(kind, new.model.as_deref())
                .iter()
                .any(|choice| choice.id == effort)
        {
            new.effort = None;
        }
        self.0.insert(kind, new.clone());
        new
    }

    fn save(&self, kind: AgentKind) -> anyhow::Result<()> {
        let mut config = Config::load()?;
        config.set_agent_selection(kind, self.get(kind));
        config.save()
    }
}

/// Readiness checks, one at a time for each agent. An answer counts only with the ticket of the
/// check still waited for, so one that comes after Cancel or Disconnect changes nothing.
#[derive(Default)]
struct AgentChecks {
    tickets: u64,
    due: HashSet<AgentKind>,
    running: HashMap<AgentKind, u64>,
}

impl AgentChecks {
    /// Checks `kind` soon; when a check of it is running, once more after that.
    fn request(&mut self, kind: AgentKind) {
        self.due.insert(kind);
    }

    fn checking(&self, kind: AgentKind) -> bool {
        self.due.contains(&kind) || self.running.contains_key(&kind)
    }

    /// Queued notes wait until nothing is due or running.
    fn idle(&self) -> bool {
        self.due.is_empty() && self.running.is_empty()
    }

    /// The checks to start now, with their tickets. Some agents list their models to answer one,
    /// so an agent's check waits for its model discovery to finish.
    fn start(
        &mut self,
        first_frame_drawn: bool,
        discovering: &HashSet<AgentKind>,
    ) -> Vec<(AgentKind, u64)> {
        let ready: Vec<_> = self
            .due
            .iter()
            .copied()
            .filter(|kind| {
                first_frame_drawn && !discovering.contains(kind) && !self.running.contains_key(kind)
            })
            .collect();
        ready
            .into_iter()
            .map(|kind| {
                self.due.remove(&kind);
                self.tickets += 1;
                self.running.insert(kind, self.tickets);
                (kind, self.tickets)
            })
            .collect()
    }

    /// Ends the check with `ticket`. False when nobody waits for it any more.
    fn reported(&mut self, kind: AgentKind, ticket: u64) -> bool {
        let awaited = self.running.get(&kind) == Some(&ticket);
        if awaited {
            self.running.remove(&kind);
        }
        awaited
    }

    fn forget(&mut self, kind: AgentKind) {
        self.due.remove(&kind);
        self.running.remove(&kind);
    }
}

#[derive(Default)]
struct ModelRequests {
    requested: HashSet<AgentKind>,
    running: HashSet<AgentKind>,
}

impl ModelRequests {
    fn request(&mut self, kind: AgentKind, checking: bool) -> bool {
        if checking || !self.requested.insert(kind) {
            return false;
        }
        self.running.insert(kind);
        true
    }

    fn reported(&mut self, kind: AgentKind) {
        self.running.remove(&kind);
    }
}

/// Whether `run_with_fallback`'s replay guard watches `project_file`. The guard compares only
/// `projects/<name>/project.json` in the workspace (and its style and rules files), so a project
/// opened from another folder could have an edit repeated by the next agent.
fn guarded_project(ws: &Workspace, project_file: &Path) -> bool {
    let (Ok(projects), Ok(file)) = (ws.projects().canonicalize(), project_file.canonicalize())
    else {
        return false;
    };
    file.ends_with(PROJECT_FILE) && file.parent().and_then(Path::parent) == Some(projects.as_path())
}

/// The agents to try when `kind` cannot work: those in `[agent] fallback` that are connected, or
/// none for a project the replay guard does not watch.
fn fallback_chain(
    config: &Config,
    connected: &[AgentKind],
    kind: AgentKind,
    guarded: bool,
) -> Vec<AgentKind> {
    if !guarded {
        return Vec::new();
    }
    let mut chain = config.agent.fallback_for(kind);
    chain.retain(|kind| connected.contains(kind));
    chain
}

/// How a note's run ended, for `App::finish_note`.
pub(crate) struct NoteOutcome {
    pub state: State,
    pub cost: Option<f64>,
    /// The failure, or after a switch what happened: "Claude Code hit its limit. Ran with Codex."
    pub message: Option<String>,
    pub stopped: bool,
    /// The agent and selection that did the work; written to the note row.
    pub agent: AgentKind,
    pub model: Selection,
    /// The run ended `Unavailable` with no agent left: pause the queue and check readiness again.
    pub unavailable: bool,
}

pub(crate) struct Services {
    pub prompt: String,
    /// The agents the person connected, the only ones Studio checks, offers or starts, and the
    /// one that gets the notes. Both come from `config`.
    connected: Vec<AgentKind>,
    pub agent: Option<AgentKind>,
    picks: Picks,
    /// `config.toml` as Studio last read or wrote it. Model and effort choices live in `picks`.
    config: Config,
    /// The open project is one the replay guard watches (`guarded_project`); fallback is off for
    /// any other.
    project_guarded: bool,
    /// Known and discovered models per agent.
    models: HashMap<AgentKind, Vec<ModelChoice>>,
    model_errors: HashMap<AgentKind, String>,
    model_requests: ModelRequests,
    custom_model: String,
    custom_error: Option<&'static str>,
    /// The last check of each connected agent, in the same order, and of one being connected.
    agents: Vec<AgentStatus>,
    /// Readiness checks; queued notes wait while one runs.
    agent_checks: AgentChecks,
    pub agent_busy: bool,
    /// Agents whose last run ended signed out: Sign in then runs even when the readiness check
    /// passes, since the saved sign-in may be stale.
    signed_out: HashSet<AgentKind>,
    /// Sign in opened a terminal for these; check them again when the window regains focus.
    signing_in: HashSet<AgentKind>,
    connections: Connections,
    /// Ends the running agent and everything it started.
    agent_stop: Option<agent::Stop>,
    agent_started: Option<Instant>,
    last_agent_output: Option<Instant>,
    transcript: AgentTranscript,
    catalog: Option<skills::Catalog>,
    installed: HashSet<String>,
    query: String,
    category: Option<String>,
    skills_busy: bool,
    /// A note may write a skill even on failure. Coalesce rescans behind any install.
    refresh_due: bool,
    /// All installed skills; only styles also have a card.
    my_skills: Vec<skills::InstalledSkill>,
    style_cards: HashMap<String, StyleCard>,
    part_check: Option<PartCheck>,
    library_previews: LibraryPreviews,
    style_dialog: Option<ApplyDialog>,
    save_mix: Option<styles_panel::MixDialog>,
    style_query: String,
    style_filter: StyleFilter,
    style_part: Option<&'static str>,
    style_rows: Option<styles_panel::StyleRows>,
    manage_skills: bool,
    add_source: String,
    own_name: String,
    own_description: String,
    /// The last check report per skill name.
    checks: HashMap<String, String>,
    pub generate: GeneratePanel,
    pub notice: Option<(String, bool)>,
    tx: mpsc::Sender<Event>,
    rx: mpsc::Receiver<Event>,
}

impl Services {
    pub fn new(root: &Path) -> Self {
        let (tx, rx) = mpsc::channel();
        // Read here, not on the worker: nothing may show a choice the person has not made, or
        // miss one they have, for even a frame.
        let (config, unreadable) = match Config::load() {
            Ok(config) => (config, None),
            Err(error) => (
                Config::default(),
                Some(format!("loading config: {error:#}")),
            ),
        };
        let sync = unreadable.is_none().then(|| config.clone());
        let worker = tx.clone();
        let root = root.to_owned();
        thread::spawn(move || {
            // Local packs are ready before the optional network sync. Sync changes only the
            // global catalog; it must not publish a second, older snapshot of installed styles.
            let result = send_installed(&worker, &Workspace { root });
            let _ = worker.send(Event::SkillsDone(result.map(|()| String::new())));
            crate::wake();
            send_catalog(&worker);
            if let Some(config) = sync
                && matches!(skills::auto_sync_if_stale(&config), Some(Ok(_)))
            {
                send_catalog(&worker);
            }
        });
        let connected = config.agent.connected();
        let mut agent_checks = AgentChecks::default();
        for &kind in &connected {
            agent_checks.request(kind);
        }
        Self {
            prompt: String::new(),
            connected,
            agent: config.default_agent(),
            picks: Picks::from_config(&config),
            config,
            project_guarded: false,
            models: AgentKind::ALL
                .into_iter()
                .map(|kind| (kind, agent::known_models(kind)))
                .collect(),
            model_errors: HashMap::new(),
            model_requests: ModelRequests::default(),
            custom_model: String::new(),
            custom_error: None,
            agents: Vec::new(),
            agent_checks,
            agent_busy: false,
            signed_out: HashSet::new(),
            signing_in: HashSet::new(),
            connections: Connections::default(),
            agent_stop: None,
            agent_started: None,
            last_agent_output: None,
            transcript: AgentTranscript::default(),
            catalog: None,
            installed: HashSet::new(),
            query: String::new(),
            category: None,
            skills_busy: true,
            refresh_due: false,
            my_skills: Vec::new(),
            style_cards: HashMap::new(),
            part_check: None,
            library_previews: LibraryPreviews::default(),
            style_dialog: None,
            save_mix: None,
            style_query: String::new(),
            style_filter: StyleFilter::ForThisVideo,
            style_part: None,
            style_rows: None,
            manage_skills: false,
            add_source: String::new(),
            own_name: String::new(),
            own_description: String::new(),
            checks: HashMap::new(),
            generate: GeneratePanel::default(),
            notice: unreadable.map(|error| (error, true)),
            tx,
            rx,
        }
    }

    pub fn poll(&mut self, ctx: &egui::Context, ws: &Workspace) -> bool {
        self.library_previews.poll(ctx);
        // Back from the terminal Sign in opened: a sign-in there changes what can run, and settles
        // what the last run said about it.
        if !self.signing_in.is_empty() && window_focused(ctx) {
            for kind in self.signing_in.drain() {
                self.signed_out.remove(&kind);
                self.agent_checks.request(kind);
            }
        }
        let mut reload = false;
        while let Ok(event) = self.rx.try_recv() {
            match event {
                Event::Catalog(result) => match result {
                    Ok(catalog) => self.catalog = catalog,
                    Err(error) => self.notice = Some((error, true)),
                },
                Event::Agent(ticket, status) => self.agent_checked(ticket, status),
                Event::Key(service, key, accepted) => {
                    self.key_checked(&ws.root, service, &key, accepted);
                }
                Event::Anywhere(kind, plan, problem) => {
                    self.connections.anywhere_read(kind, plan, problem);
                }
                Event::Models(kind, result) => {
                    self.model_requests.reported(kind);
                    match result {
                        Ok(models) => {
                            self.models.insert(kind, models);
                            self.model_errors.remove(&kind);
                        }
                        Err(error) => {
                            self.models.insert(kind, agent::known_models(kind));
                            self.model_errors.insert(kind, error);
                        }
                    }
                }
                Event::Output(at, output) => {
                    self.last_agent_output = Some(at);
                    if let agent::Output::Switched { to, after } = &output {
                        self.transcript.streamed_answer = self.streams_answer(*to);
                        self.ran(after.agent, after.kind == FailureKind::SignedOut);
                    }
                    self.transcript.record(output);
                }
                Event::AgentDone(result, unavailable) => {
                    let usage = self.agent_finished();
                    reload = true;
                    if let Some(error) = &unavailable {
                        self.ran(error.agent, error.kind == FailureKind::SignedOut);
                        // No agent was left to try, and what can run may have changed.
                        self.refresh_agents();
                    } else if let Some(kind) = self.transcript.kind {
                        self.ran(kind, false);
                    }
                    self.transcript.unavailable = unavailable;
                    self.transcript.failed = result.is_err();
                    let result = match result {
                        Ok(()) => "Agent finished.".into(),
                        Err(error) => error,
                    };
                    // The prompt box says what a request that went well did.
                    if self.transcript.failed {
                        self.notice = Some((format!("{result} {usage}"), true));
                    }
                    self.transcript.result = Some(result);
                }
                Event::AgentStopped => {
                    let usage = self.agent_finished();
                    reload = true;
                    self.transcript.stopped = true;
                    self.transcript.result = Some("Agent stopped.".into());
                    self.notice = Some((format!("Agent stopped. {usage}"), false));
                }
                Event::SkillsDone(result) => {
                    self.skills_busy = false;
                    match result {
                        Ok(message) if !message.is_empty() => self.notice = Some((message, false)),
                        Ok(_) => {}
                        Err(error) => self.notice = Some((error, true)),
                    }
                }
                Event::Installed(list, cards, installed) => {
                    self.installed = installed;
                    if self.my_skills != list || self.style_cards != cards {
                        self.my_skills = list;
                        self.replace_cards(cards);
                        self.style_rows = None;
                    }
                    self.part_check = None;
                    // Thumbnails keyed by name must not survive a pack replacement.
                    self.library_previews = LibraryPreviews::default();
                }
                Event::PartsChecked(sources, states) => {
                    if let Some(check) = &mut self.part_check
                        && Arc::ptr_eq(&check.sources, &sources)
                    {
                        check.result = Some(states);
                    }
                }
                Event::Checked(name, text) => {
                    self.checks.insert(name, text);
                }
                Event::Generate(event) => {
                    self.generate_event(*event);
                    self.higgsfield_checked();
                }
            }
        }
        if self.refresh_due && !self.skills_busy && !self.agent_busy {
            self.refresh_due = false;
            self.skill_job(ws, SkillJob::Refresh);
        }
        for (kind, ticket) in self
            .agent_checks
            .start(ctx.cumulative_frame_nr() > 0, &self.model_requests.running)
        {
            let tx = self.tx.clone();
            thread::spawn(move || {
                let status = agent::detect(&[kind]).remove(0);
                let _ = tx.send(Event::Agent(ticket, status));
                crate::wake();
            });
        }
        reload
    }

    /// Checks every connected agent again.
    fn refresh_agents(&mut self) {
        for &kind in &self.connected {
            self.agent_checks.request(kind);
        }
    }

    /// A check answered. The first pass after the person agreed to the terms connects the agent.
    fn agent_checked(&mut self, ticket: u64, status: AgentStatus) {
        let kind = status.kind;
        if !self.agent_checks.reported(kind, ticket) {
            return;
        }
        // The list may have changed with whatever changed the answer.
        self.model_requests.requested.remove(&kind);
        let can_run = status.can_run();
        match self.agents.iter_mut().find(|other| other.kind == kind) {
            Some(old) => *old = status,
            None => self.agents.push(status),
        }
        if can_run {
            self.finish_connect(kind);
        }
        let connected = &self.connected;
        self.agents
            .sort_by_key(|status| connected.iter().position(|kind| *kind == status.kind));
    }

    /// Changes `config.toml`: read it fresh, change it, write it back. Says when that fails.
    fn update_config(&mut self, what: &str, change: impl FnOnce(&mut Config)) -> bool {
        let saved = Config::load().and_then(|mut config| {
            change(&mut config);
            config.save().map(|()| config)
        });
        match saved {
            Ok(config) => {
                self.adopt(config);
                true
            }
            Err(error) => {
                self.notice = Some((format!("Could not save {what}: {error:#}"), true));
                false
            }
        }
    }

    /// Goes by `config.toml` as it is on disk now. `veecut connect` and `veecut disconnect` change
    /// it too, so an agent that is new here gets its first check.
    fn adopt(&mut self, config: Config) {
        self.connected = config.agent.connected();
        self.agent = config.default_agent();
        self.config = config;
        self.agents.retain(|status| {
            self.connected.contains(&status.kind) || self.connections.asks(status.kind)
        });
        for &kind in &self.connected {
            if !self.agents.iter().any(|status| status.kind == kind)
                && !self.agent_checks.checking(kind)
            {
                self.agent_checks.request(kind);
            }
        }
    }

    fn request_models(&mut self, kind: AgentKind) {
        if matches!(
            kind,
            AgentKind::Codex | AgentKind::OpenCode | AgentKind::Antigravity
        ) && !self
            .agents
            .iter()
            .any(|status| status.kind == kind && status.command_override)
            && self
                .model_requests
                .request(kind, self.agent_checks.checking(kind))
        {
            fetch_models(&self.tx, kind);
        }
    }

    /// Notes on the project at `path` can fall back to another agent only when the replay guard
    /// watches it.
    pub fn project_opened(&mut self, ws: &Workspace, path: &Path) {
        self.project_guarded = guarded_project(ws, path);
        self.part_check = None;
        self.save_mix = None;
    }

    /// The agents to try when `kind` cannot work on the open project.
    fn fallback(&self, kind: AgentKind) -> Vec<AgentKind> {
        fallback_chain(&self.config, &self.connected, kind, self.project_guarded)
    }

    /// Remembers whether the last run of `kind` ended signed out, for Sign in's `--login`.
    fn ran(&mut self, kind: AgentKind, signed_out: bool) {
        if signed_out {
            self.signed_out.insert(kind);
        } else {
            self.signed_out.remove(&kind);
        }
    }

    /// Whether this agent's reply arrives in fragments that join without line breaks.
    fn streams_answer(&self, kind: AgentKind) -> bool {
        agent::streams_answer(
            kind,
            self.agents
                .iter()
                .any(|status| status.kind == kind && status.command_override),
        )
    }

    /// Ends the run's bookkeeping and returns its time, tokens and cost.
    fn agent_finished(&mut self) -> String {
        self.agent_busy = false;
        self.refresh_due = true;
        self.agent_stop = None;
        let seconds = self
            .agent_started
            .take()
            .map_or(0.0, |start| start.elapsed().as_secs_f64());
        let line = usage_line(
            self.transcript.usage.as_ref(),
            seconds,
            self.transcript.kind,
        );
        self.transcript.summary = Some(line.clone());
        line
    }

    /// The model and effort `kind` runs with now.
    pub fn note_settings(&self, kind: AgentKind) -> Selection {
        self.picks.get(kind)
    }

    /// How the run of `note` ended, which `sent` was started with.
    pub fn note_outcome(&self, note: &Note, sent: AgentKind) -> NoteOutcome {
        self.transcript.outcome(sent, &note.model, &self.picks)
    }

    /// The skills an agent can be told to use, with what they are for.
    pub fn agent_skills(&self) -> impl Iterator<Item = (&str, &str)> {
        let named = self.my_skills.iter();
        named.map(|skill| (skill.name.as_str(), skill.description.as_str()))
    }

    /// Starts `kind` on `note`. `before` is the request before it and what that changed, for words
    /// such as "a bit bigger".
    pub fn start_note(
        &mut self,
        ws: &Workspace,
        path: &Path,
        project: &Project,
        note: &Note,
        kind: AgentKind,
        before: Option<(&str, &str)>,
    ) {
        let things: Vec<String> = note
            .things
            .iter()
            .map(|thing| thing.line(project))
            .collect();
        let selected = note.marker.items.iter().cloned().collect();
        let mut items = agent_panel::selected_items(project, &selected);
        items.sort_by_key(|item| note.marker.items.iter().position(|id| id == item.id));
        let frame_path = note.attachment();
        let context = note.anchored.then_some((note.marker.at, note.fps));
        let annotation = agent::NoteAnnotation {
            section: note.section,
            region: note.marker.region,
            frame_path,
            things: &things,
            before,
        };
        let prompt =
            agent::studio_prompt(path, &note.marker.note, context, &items, Some(annotation));
        let selection = note.model.clone();
        self.transcript = AgentTranscript {
            note: note.marker.note.clone(),
            streamed_answer: self.streams_answer(kind),
            kind: Some(kind),
            ..Default::default()
        };
        self.agent_busy = true;
        self.agent_started = Some(Instant::now());
        self.last_agent_output = None;
        let stop = agent::Stop::default();
        self.agent_stop = Some(stop.clone());
        let (root, path) = (ws.root.clone(), path.to_owned());
        let tx = self.tx.clone();
        thread::spawn(move || {
            let ws = Workspace { root };
            // The chain as config.toml has it when the note is sent; each fallback agent runs
            // with its own saved model and effort.
            // ponytail: a project outside `projects/` runs with one agent, since the replay guard
            // watches only `projects/*/project.json`; the upgrade is an engine parameter for extra
            // watched files.
            let guarded = guarded_project(&ws, &path);
            let fallback = Config::load()
                .map(|config| fallback_chain(&config, &config.agent.connected(), kind, guarded))
                .unwrap_or_default();
            let done = match agent::run_with_fallback(
                &ws,
                kind,
                &prompt,
                &selection,
                &fallback,
                &stop,
                &mut |output| {
                    let _ = tx.send(Event::Output(Instant::now(), output));
                    crate::wake();
                },
            ) {
                Ok(agent::Outcome::Stopped) => Event::AgentStopped,
                Ok(agent::Outcome::Finished(status)) if status.success() => {
                    Event::AgentDone(Ok(()), None)
                }
                Ok(agent::Outcome::Finished(status)) => {
                    Event::AgentDone(Err(format!("agent exited with {status}")), None)
                }
                Err(error) => Event::AgentDone(
                    Err(format!("{error:#}")),
                    error.downcast_ref::<agent::Unavailable>().cloned(),
                ),
            };
            let _ = tx.send(done);
            crate::wake();
        });
    }

    /// Ends the running agent and its helpers, and returns once they are killed. The worker
    /// then reports `Event::AgentStopped`. Does nothing when no agent runs.
    pub fn stop_agent(&self) {
        if let Some(stop) = &self.agent_stop {
            stop.stop();
        }
    }

    /// False while a connected agent is still being checked.
    pub fn agents_ready(&self) -> bool {
        self.agent_checks.idle()
    }

    /// Documentation captures wait for the picker too. Discovery never delays a note.
    pub fn agent_panel_ready(&self) -> bool {
        self.agents_ready()
            && self
                .agent
                .is_none_or(|kind| !self.model_requests.running.contains(&kind))
    }

    pub fn styles_ready(&self) -> bool {
        !self.skills_busy && !self.refresh_due
    }

    pub fn library_previews_ready(&self) -> bool {
        self.library_previews.ready()
            && self.part_check.as_ref().is_none_or(|c| c.result.is_some())
            && self.save_mix.as_ref().is_none_or(|mix| mix.ready())
    }

    fn check_parts(&mut self, ws: &Workspace, project: &Project) {
        let sources = Arc::new(project.style_parts.clone());
        self.part_check = Some(PartCheck {
            sources: Arc::clone(&sources),
            result: None,
        });
        let root = ws.root.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let states = skills::part_states(&Workspace { root }, &sources);
            let _ = tx.send(Event::PartsChecked(sources, states));
            crate::wake();
        });
    }

    /// Installed skills that carry a valid style, for the New edit picker.
    pub fn look_skills(&self) -> impl Iterator<Item = &skills::InstalledSkill> {
        self.my_skills.iter().filter(|skill| {
            self.style_cards
                .get(&skill.name)
                .is_some_and(StyleCard::available)
        })
    }

    pub fn open_manage_skills(&mut self) {
        self.manage_skills = true;
    }

    pub fn manage_skills_window(
        &mut self,
        ctx: &egui::Context,
        ws: &Workspace,
        project: Option<&Project>,
    ) -> Option<(String, PathBuf)> {
        if std::env::var_os("VEECUT_STUDIO_SKILLS").is_some() {
            self.manage_skills = true;
        }
        if !self.manage_skills {
            return None;
        }
        let mut apply = None;
        let mut close = false;
        let modal = crate::kit::modal(ctx, "manage_skills").show(ctx, |ui| {
            ui.set_width(480.0);
            ui.label(egui::RichText::new("Manage skills").text_style(title()));
            let max_height = (ctx.content_rect().height() - 120.0).max(180.0);
            egui::ScrollArea::vertical()
                .max_height(max_height)
                .show(ui, |ui| {
                    apply = self.manage_skills_ui(ui, ws, project);
                });
            ui.separator();
            close = ui.button("Close").clicked();
        });
        if close || modal.should_close() || apply.is_some() {
            self.manage_skills = false;
        }
        apply
    }

    fn manage_skills_ui(
        &mut self,
        ui: &mut egui::Ui,
        ws: &Workspace,
        project: Option<&Project>,
    ) -> Option<(String, PathBuf)> {
        let mut apply = None;
        let mut job = None;
        let mut open_error = None;
        ui.horizontal(|ui| {
            ui.heading("Installed");
            if self.skills_busy {
                crate::theme::busy(ui);
                ui.label("Checking skills…");
            } else if ui
                .button("Refresh installed")
                .on_hover_text(
                    "Read local skills again, including mixes saved by an agent. No downloads.",
                )
                .clicked()
            {
                job = Some(SkillJob::Refresh);
            }
        });
        if self.my_skills.is_empty() {
            ui.label("No skills installed yet.");
        } else {
            let style_rows: Vec<usize> = self
                .my_skills
                .iter()
                .enumerate()
                .filter(|(_, skill)| skill.has_look)
                .map(|(index, _)| index)
                .collect();
            let agent_rows: Vec<usize> = self
                .my_skills
                .iter()
                .enumerate()
                .filter(|(_, skill)| !skill.has_look)
                .map(|(index, _)| index)
                .collect();
            if style_rows.is_empty() {
                ui.label("No styles installed yet.");
            }
            for index in style_rows {
                self.installed_skill_row(ui, index, project, &mut apply, &mut job, &mut open_error);
            }
            egui::CollapsingHeader::new("For agents")
                .default_open(false)
                .show(ui, |ui| {
                    if agent_rows.is_empty() {
                        ui.label("No agent skills installed.");
                    }
                    for index in agent_rows {
                        self.installed_skill_row(
                            ui,
                            index,
                            project,
                            &mut apply,
                            &mut job,
                            &mut open_error,
                        );
                    }
                });
        }
        if let Some(install) = self.style_catalog_ui(ui, ws) {
            job = Some(install);
        }
        ui.separator();
        ui.heading("Add a skill");
        ui.add(
            egui::TextEdit::singleline(&mut self.add_source)
                .hint_text("Folder, .zip, GitHub owner/repo, Google Drive or https link")
                .desired_width(f32::INFINITY),
        );
        ui.horizontal_wrapped(|ui| {
            let ready = !self.skills_busy && !self.add_source.trim().is_empty();
            if ui.add_enabled(ready, egui::Button::new("Add")).clicked() {
                job = Some(SkillJob::Add(self.add_source.trim().to_string()));
                self.add_source.clear();
            }
            if ui.button("Choose folder...").clicked() {
                if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                    self.add_source = folder.display().to_string();
                }
            }
            if ui.button("Choose zip...").clicked() {
                if let Some(file) = rfd::FileDialog::new()
                    .add_filter("Skill archive", &["zip", "tgz", "gz"])
                    .pick_file()
                {
                    self.add_source = file.display().to_string();
                }
            }
        });
        ui.small("Skills are copied here and inspected, never run. Scripts inside stay inert.");
        ui.separator();
        ui.heading("Make your own");
        ui.add(
            egui::TextEdit::singleline(&mut self.own_name)
                .hint_text("Name, for example my-style")
                .desired_width(f32::INFINITY),
        );
        ui.add(
            egui::TextEdit::singleline(&mut self.own_description)
                .hint_text("When to use it")
                .desired_width(f32::INFINITY),
        );
        let named = !self.skills_busy && !self.own_name.trim().is_empty();
        ui.horizontal_wrapped(|ui| {
            let description = if self.own_description.trim().is_empty() {
                "My VeeCut style".to_string()
            } else {
                self.own_description.trim().to_string()
            };
            let mut make = |look: Option<LookPack>| {
                job = Some(SkillJob::New {
                    name: self.own_name.trim().to_string(),
                    description: description.clone(),
                    look,
                });
                self.own_name.clear();
                self.own_description.clear();
            };
            if ui
                .add_enabled(
                    named && project.is_some(),
                    egui::Button::new("Save this project's style as a skill"),
                )
                .clicked()
            {
                make(project.map(look::capture));
            }
            if ui
                .add_enabled(named, egui::Button::new("Start blank"))
                .clicked()
            {
                make(None);
            }
        });
        ui.separator();
        ui.heading("Video skills catalog");
        ui.label("VeeCut never runs a skill's scripts, but your coding agent may. Install only sources you trust.");
        if ui
            .add_enabled(!self.skills_busy, egui::Button::new("Sync now"))
            .clicked()
        {
            job = Some(SkillJob::Sync);
        }
        if let Some(catalog) = &self.catalog {
            ui.small(format!(
                "Last sync: {}",
                catalog.fetched_at.format("%Y-%m-%d %H:%M UTC")
            ));
        }
        ui.add(egui::TextEdit::singleline(&mut self.query).hint_text("Search skills"));
        if let Some(catalog) = &self.catalog {
            egui::ComboBox::from_id_salt("skill_category")
                .icon(crate::kit::caret)
                .selected_text(self.category.as_deref().unwrap_or("All categories"))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.category, None, "All categories");
                    for category in &catalog.categories {
                        ui.selectable_value(
                            &mut self.category,
                            Some(category.id.clone()),
                            &category.title,
                        );
                    }
                });
            ui.separator();
            ui.strong("Recommended for this video");
            let kind = project.map_or_else(VideoKind::default, |project| project.kind);
            for entry in skills::recommended(catalog, kind, 3) {
                if let Some(next) = skill_entry(
                    ui,
                    entry,
                    self.installed.contains(&entry.repo),
                    self.skills_busy,
                ) {
                    job = Some(next);
                }
            }
            ui.separator();
            ui.strong("Catalog");
            for entry in skills::search(catalog, &self.query, self.category.as_deref()) {
                if let Some(next) = skill_entry(
                    ui,
                    entry,
                    self.installed.contains(&entry.repo),
                    self.skills_busy,
                ) {
                    job = Some(next);
                }
            }
        } else {
            ui.label("No catalog yet. Sync to load available skills.");
        }
        if let Some(error) = open_error {
            self.notice = Some((error, true));
        }
        if let Some(job) = job {
            self.skill_job(ws, job);
        }
        apply
    }

    fn installed_skill_row(
        &mut self,
        ui: &mut egui::Ui,
        index: usize,
        project: Option<&Project>,
        apply: &mut Option<(String, PathBuf)>,
        job: &mut Option<SkillJob>,
        open_error: &mut Option<String>,
    ) {
        let name = self.my_skills[index].name.clone();
        let description = self.my_skills[index].description.clone();
        let origin = self.my_skills[index].origin.clone();
        let notes = self.my_skills[index].notes.clone();
        let dir = self.my_skills[index].dir.clone();
        let has_look = self.my_skills[index].has_look;
        ui.group(|ui| {
            // Every card as wide as the list, so the cards line up.
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                if has_look {
                    ui.strong(style_title(&name)).on_hover_text(&name);
                    if let Some(card) = self.style_cards.get(&name) {
                        ui.small(if card.is_mix() { "Mix" } else { "Style" });
                        card.show_unavailable(ui);
                    } else {
                        ui.colored_label(WARN, "Style could not be loaded. Check for details.");
                    }
                } else {
                    ui.strong(&name);
                }
                ui.small(origin_line(&origin));
            });
            if !description.is_empty() {
                ui.label(&description);
            }
            for note in &notes {
                if note.contains("path:") {
                    continue;
                }
                if note.starts_with("No licence file") {
                    ui.colored_label(WARN, note);
                } else {
                    ui.small(note);
                }
            }
            ui.add_enabled_ui(!self.skills_busy, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if project.is_some()
                        && self
                            .style_cards
                            .get(&name)
                            .is_some_and(StyleCard::available)
                        && ui
                            .button("Apply style")
                            .on_hover_text("Restyle this project. Undo takes it back.")
                            .clicked()
                    {
                        *apply = Some((name.clone(), dir.clone()));
                    }
                    if ui.button("Check").clicked() {
                        *job = Some(SkillJob::Check(name.clone()));
                    }
                    if matches!(origin, skills::Origin::Added(_) | skills::Origin::Own)
                        && ui.button("Remove").clicked()
                    {
                        *job = Some(SkillJob::Remove(name.clone()));
                    }
                    if ui.button("Open folder").clicked()
                        && let Err(error) = open::that(&dir)
                    {
                        *open_error = Some(format!("Could not open that folder: {error}"));
                    }
                });
            });
            if let Some(report) = self.checks.get(&name) {
                ui.small(report);
            }
        });
    }

    pub(crate) fn skill_job(&mut self, ws: &Workspace, job: SkillJob) {
        if self.skills_busy {
            if matches!(job, SkillJob::Refresh) {
                self.refresh_due = true;
            } else {
                self.notice = Some((
                    "Wait for the current skill job to finish, then try again.".into(),
                    false,
                ));
            }
            return;
        }
        self.skills_busy = true;
        let root = ws.root.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let ws = Workspace { root };
            let sync = matches!(job, SkillJob::Sync);
            let result = match job {
                SkillJob::Install(repo) => skills::install(&ws, &repo, false)
                    .map(|report| format!("Installed {}.", report.skills.join(", "))),
                SkillJob::Update(repo) => {
                    skills::update(&ws, Some(repo.as_str())).and_then(|reports| {
                        for report in reports {
                            if let Some(error) = report.error {
                                anyhow::bail!("{}: {error}", report.repo);
                            }
                        }
                        Ok(format!("Updated {repo}."))
                    })
                }
                SkillJob::Remove(name) => {
                    skills::remove(&ws, &name).map(|()| format!("Removed {name}."))
                }
                SkillJob::Add(source) => skills::add(&ws, &source).map(|report| {
                    format!(
                        "Added {}. Its scripts are never run.",
                        report.skills.join(", ")
                    )
                }),
                SkillJob::Check(name) => {
                    let report = skills::check(&ws, &name);
                    let text = match &report {
                        Ok(report) => check_text(report),
                        Err(error) => format!("Problem: {error:#}"),
                    };
                    let _ = tx.send(Event::Checked(name.clone(), text));
                    report.map(|_| format!("Checked {name}."))
                }
                SkillJob::New {
                    name,
                    description,
                    look,
                } => {
                    let mix = look.as_ref().is_some_and(|p| p.parts_only);
                    skills::new_skill(&ws, &name, &description, look).map(|_| {
                        if mix {
                            format!("Saved {name}. Try it in Styles on any project in this workspace.")
                        } else {
                            format!("Created skill {name}. Edit its SKILL.md and veecut.toml in Open folder.")
                        }
                    })
                }
                SkillJob::Sync => skills::sync().map(|_| "Catalog synced.".to_string()),
                SkillJob::Refresh => Ok(String::new()),
            }
            .map_err(|error| format!("{error:#}"));
            let scan = send_installed(&tx, &ws);
            if sync {
                send_catalog(&tx);
            }
            let _ = tx.send(Event::SkillsDone(
                result.and_then(|message| scan.map(|()| message)),
            ));
            crate::wake();
        });
    }
}

/// Jobs requested in Manage skills.
pub(crate) enum SkillJob {
    Sync,
    Refresh,
    Install(String),
    Update(String),
    Remove(String),
    Add(String),
    Check(String),
    New {
        name: String,
        description: String,
        look: Option<LookPack>,
    },
}

fn check_text(report: &skills::CheckReport) -> String {
    let mut lines = vec![if report.has_look {
        "Style is valid.".to_string()
    } else {
        "Instructions for agents (no style).".to_string()
    }];
    if !report.kinds.is_empty() {
        let kinds: Vec<&str> = report.kinds.iter().map(|kind| kind.label()).collect();
        lines.push(format!("Suits: {}", kinds.join(", ")));
    }
    if !report.fonts.is_empty() {
        lines.push(format!("Fonts: {}", report.fonts.join(", ")));
    }
    lines.extend(report.notes.iter().cloned());
    lines.join("\n")
}

fn origin_line(origin: &skills::Origin) -> String {
    match origin {
        skills::Origin::BuiltIn => "Built in".into(),
        skills::Origin::Catalog(repo) => format!("Catalog: {repo}"),
        skills::Origin::Added(source) => added_from(source),
        skills::Origin::Own => "Your skill".into(),
    }
}

fn added_from(source: &str) -> String {
    if let Some(path) = source.strip_prefix("path:") {
        match Path::new(path)
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| !name.is_empty())
        {
            Some(name) => format!("Added from {name}"),
            None => "Added from a folder".into(),
        }
    } else if source.starts_with("url:")
        || source.starts_with("http://")
        || source.starts_with("https://")
    {
        "Added from a link".into()
    } else if source.starts_with("veecut:") {
        "Added from VeeCut".into()
    } else if source.contains('/') || source.contains('\\') {
        "Added from a folder".into()
    } else {
        format!("Added from {source}")
    }
}

fn send_installed(tx: &mpsc::Sender<Event>, ws: &Workspace) -> Result<(), String> {
    let failure = |error: anyhow::Error| format!("reading installed skills: {error:#}");
    let lock = skills::installed(ws).map_err(failure)?;
    let list = skills::installed_skills(ws).map_err(failure)?;
    let cards = list
        .iter()
        .filter(|skill| skill.has_look)
        .filter_map(|skill| StyleCard::load(skill, &lock).map(|card| (skill.name.clone(), card)))
        .collect();
    let installed = lock.repos.into_iter().map(|entry| entry.repo).collect();
    let _ = tx.send(Event::Installed(list, cards, installed));
    Ok(())
}

fn send_catalog(tx: &mpsc::Sender<Event>) {
    let _ = tx.send(Event::Catalog(
        skills::load_catalog().map_err(|error| format!("{error:#}")),
    ));
    crate::wake();
}

fn fetch_models(tx: &mpsc::Sender<Event>, kind: AgentKind) {
    let tx = tx.clone();
    thread::spawn(move || {
        let _ = tx.send(Event::Models(
            kind,
            agent::models(kind).map_err(|error| format!("{error:#}")),
        ));
        crate::wake();
    });
}

/// A report, not a guess from the model's advertised pricing.
fn usage_line(usage: Option<&Usage>, seconds: f64, kind: Option<AgentKind>) -> String {
    let Some(usage) = usage else {
        return format!("{seconds:.0} s, cost not reported");
    };
    let mut line = usage.summary(seconds);
    if usage.cost_usd.is_none() {
        line.push_str(", cost not reported");
    } else if usage.cost_usd.is_some_and(|cost| cost > 0.0)
        && let Some(note) = kind.and_then(AgentKind::cost_note)
    {
        line.push_str(&format!(" ({note})"));
    }
    line
}

fn custom_model_id(text: &str) -> Result<String, &'static str> {
    let id = text.trim();
    if id.is_empty() {
        Err("Type a model id.")
    } else if id.starts_with('-') || id.chars().any(|c| c.is_whitespace() || c.is_control()) {
        Err("A model id has no spaces and does not start with -.")
    } else {
        Ok(id.to_string())
    }
}

fn skill_entry(
    ui: &mut egui::Ui,
    entry: &skills::Entry,
    installed: bool,
    busy: bool,
) -> Option<SkillJob> {
    let mut job = None;
    ui.group(|ui| {
        ui.set_width(ui.available_width());
        ui.hyperlink_to(&entry.repo, &entry.url);
        ui.small(format!(
            "{} stars · {} · {}",
            entry.stars,
            entry.security,
            if entry.tested { "Tested" } else { "Untested" }
        ));
        ui.label(&entry.description);
        ui.add_enabled_ui(!busy, |ui| {
            ui.horizontal(|ui| {
                if installed {
                    if ui.button("Update").clicked() {
                        job = Some(SkillJob::Update(entry.repo.clone()));
                    }
                    if ui.button("Remove").clicked() {
                        job = Some(SkillJob::Remove(entry.repo.clone()));
                    }
                } else if ui.button("Install").clicked() {
                    job = Some(SkillJob::Install(entry.repo.clone()));
                }
            });
        });
    });
    job
}

impl Services {
    pub fn higgsfield_connected(&self) -> bool {
        self.config.higgsfield.connected
    }

    /// The person connected Higgsfield, or agreed to and is on the way there. Until then nothing
    /// starts its CLI.
    fn uses_higgsfield(&self) -> bool {
        self.higgsfield_connected() || self.connections.higgsfield_asked
    }

    /// Asks Higgsfield for the account only while Generate or Connections shows it. A focus event
    /// asks again.
    pub fn generate_active(&mut self, ctx: &egui::Context, ws: &Workspace, active: bool) {
        let active = (active || self.connections.open) && self.uses_higgsfield();
        if active && (!self.generate.active || window_focused(ctx)) {
            self.generate.check_due = true;
        }
        self.generate.active = active;
        if active && self.generate.check_due && !self.generate.checking && !self.generate.busy() {
            self.check_higgsfield(ws, ctx);
        }
    }

    fn generate_worker(
        &self,
        ctx: &egui::Context,
        work: impl FnOnce(mpsc::Sender<Event>, egui::Context) -> GenerateEvent + Send + 'static,
    ) {
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        thread::spawn(move || {
            let event = work(tx.clone(), ctx.clone());
            let _ = tx.send(Event::Generate(Box::new(event)));
            ctx.request_repaint();
        });
    }

    fn check_higgsfield(&mut self, ws: &Workspace, ctx: &egui::Context) {
        self.generate.checking = true;
        self.generate.check_due = false;
        self.generate.quote.clear();
        let ws = ws.clone();
        self.generate_worker(ctx, move |_, _| {
            let hf = Higgsfield::find();
            let readiness = hf
                .as_ref()
                .map_or(generate::Readiness::NotInstalled, Higgsfield::status);
            let workspaces = if matches!(readiness, generate::Readiness::NoWorkspace) {
                hf.as_ref()
                    .expect("checked CLI")
                    .workspaces()
                    .map_err(generate_error)
            } else {
                Ok(Vec::new())
            };
            GenerateEvent::Checked {
                readiness,
                workspaces,
                jobs: generate::jobs(&ws).map_err(generate_error),
                spent: generate::spent_today(&veecut_engine::config::home()),
                limits: Config::load()
                    .map(|c| c.higgsfield_limits())
                    .map_err(generate_error),
            }
        });
    }

    pub fn generate_action(
        &mut self,
        action: GenerateAction,
        ws: &Workspace,
        project: &Project,
        file: &Path,
        at: f64,
        ctx: &egui::Context,
    ) {
        if let GenerateAction::Account(action) = action {
            self.account_action(action, ctx);
            return;
        }
        if self.generate.busy() || self.generate.checking {
            return;
        }
        let (ws, file) = (ws.clone(), file.to_owned());
        match action {
            GenerateAction::Models => {
                let media = self.generate.media;
                let model = self.generate.model.clone();
                self.generate.begin("Loading models", false);
                self.generate_worker(ctx, move |_, _| {
                    GenerateEvent::Models(
                        media,
                        model.clone(),
                        (|| {
                            let hf = higgsfield()?;
                            Ok((hf.models(media)?, hf.params(&model)?))
                        })()
                        .map_err(generate_error),
                    )
                });
            }
            GenerateAction::Quote => {
                let (media, model, prompt, image, params, revision, canvas) = (
                    self.generate.media,
                    self.generate.model.clone(),
                    self.generate.prompt.clone(),
                    self.generate.start_image.clone(),
                    self.generate.input_params(),
                    self.generate.quote.revision,
                    project.canvas.clone(),
                );
                self.generate.begin("Checking price", false);
                self.generate_worker(ctx, move |_, _| {
                    GenerateEvent::Quoted(
                        revision,
                        (|| {
                            let hf = higgsfield()?;
                            let mut job = generate::prepare_job(
                                &hf,
                                media,
                                Some(&model),
                                &prompt,
                                image,
                                params,
                                Some(&canvas),
                            )?;
                            job.project =
                                file.parent().map(|dir| dir.to_string_lossy().into_owned());
                            let price = hf.quote(&job)?;
                            Ok((job, price))
                        })()
                        .map_err(generate_error),
                    )
                });
            }
            GenerateAction::Generate | GenerateAction::Resume(_) => {
                let resume = if let GenerateAction::Resume(id) = action {
                    Some(id)
                } else {
                    None
                };
                let origin = resume.as_deref().and_then(|id| {
                    self.generate
                        .jobs
                        .iter()
                        .find(|record| record.job_id == id)
                        .and_then(|record| record.project.as_deref())
                });
                let file = job_project(origin, &file);
                let quoted = self.generate.quote.value.clone();
                if resume.is_none() && quoted.is_none() {
                    return;
                }
                let limits = self.generate.limits.clone();
                let stop = self.generate.begin("Generating", true);
                self.generate.quote.clear();
                self.generate_worker(ctx, move |tx, ctx| {
                    let result = (|| {
                        let hf = higgsfield()?;
                        let mut progress = |line: &str| {
                            let _ = tx.send(Event::Generate(Box::new(GenerateEvent::Progress(
                                line.into(),
                            ))));
                            ctx.request_repaint();
                        };
                        let wait = std::time::Duration::from_secs(120);
                        match resume {
                            Some(id) => generate::resume(&ws, &hf, &id, wait, &stop, &mut progress),
                            None => {
                                let (job, accepted) = quoted.expect("checked quote");
                                generate::generate(
                                    &ws,
                                    &hf,
                                    &job,
                                    accepted,
                                    &limits,
                                    wait,
                                    &stop,
                                    &mut progress,
                                )
                            }
                        }
                    })()
                    .map_err(generate_error);
                    GenerateEvent::Finished(
                        file,
                        result,
                        generate::jobs(&ws).unwrap_or_default(),
                        generate::spent_today(&veecut_engine::config::home()),
                    )
                });
            }
            GenerateAction::Frame => {
                self.generate_frame(project, file, at, ctx);
            }
            GenerateAction::Import(path) => self.generate.imports.push((file, path)),
            GenerateAction::SaveLimits => {
                let limits = self.generate.limits.clone();
                self.generate.begin("Saving limits", false);
                self.generate_worker(ctx, move |_, _| {
                    GenerateEvent::Limits(
                        (|| {
                            anyhow::ensure!(
                                limits.per_job.is_finite()
                                    && limits.per_day.is_finite()
                                    && limits.per_job >= 0.0
                                    && limits.per_day >= 0.0,
                                "Credit limits must be finite and nonnegative."
                            );
                            let mut config = Config::load()?;
                            config.higgsfield.max_credits_per_job = limits.per_job;
                            config.higgsfield.max_credits_per_day = limits.per_day;
                            config.save()?;
                            Ok(limits)
                        })()
                        .map_err(generate_error),
                    )
                });
            }
            // Handled above, where a running job does not stop it.
            GenerateAction::Account(_) => {}
        }
    }

    /// Signs in or out, picks the billing workspace, or asks for the account again.
    fn account_action(&mut self, action: Account, ctx: &egui::Context) {
        match action {
            Account::Check => self.generate.check_due = true,
            _ if self.generate.busy() || self.generate.checking => {}
            Account::Login => {
                let stop = self.generate.begin("Approve VeeCut in your browser…", true);
                self.generate.sign_in_page = None;
                self.generate_worker(ctx, move |tx, ctx| {
                    GenerateEvent::Connected(
                        login_higgsfield(&stop, &tx, &ctx).map_err(generate_error),
                    )
                });
            }
            Account::Logout | Account::Workspace(_) => {
                self.generate.begin("Updating connection", false);
                self.generate.quote.clear();
                self.generate_worker(ctx, move |_, _| {
                    GenerateEvent::Connected(
                        (|| {
                            let hf = higgsfield()?;
                            match action {
                                Account::Workspace(id) => hf.set_workspace(&id),
                                _ => hf.logout(),
                            }
                        })()
                        .map_err(generate_error),
                    )
                });
            }
        }
    }

    pub fn generate_frame(
        &mut self,
        project: &Project,
        file: PathBuf,
        at: f64,
        ctx: &egui::Context,
    ) {
        if self.generate.busy() || self.generate.checking {
            return;
        }
        let project = project.clone();
        let dir = file.parent().expect("project folder").to_owned();
        let at = crate::playback::paused_frame_time(&project, at);
        self.generate.quote.clear();
        let revision = self.generate.quote.revision;
        self.generate.begin("Drawing this frame", false);
        self.generate_worker(ctx, move |_, _| {
            GenerateEvent::Frame(
                file,
                revision,
                (|| {
                    let cache = dir.join(".cache");
                    std::fs::create_dir_all(&cache)?;
                    let stamp = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)?
                        .as_nanos();
                    let path = cache.join(format!("higgsfield-frame-{stamp}.png"));
                    let frame = veecut_engine::render::render_frame(
                        &project,
                        &dir,
                        at,
                        project.canvas.width,
                        project.canvas.height,
                    )?;
                    veecut_engine::fsutil::write_atomic(&path, &frame.encode_png()?)?;
                    Ok(path)
                })()
                .map_err(generate_error),
            )
        });
    }

    fn generate_event(&mut self, event: GenerateEvent) {
        let state = &mut self.generate;
        match event {
            GenerateEvent::Checked {
                readiness,
                workspaces,
                jobs,
                spent,
                limits,
            } => {
                state.checking = false;
                state.models_due |= matches!(readiness, generate::Readiness::Ready { .. })
                    && (state.models.is_empty() || state.params.is_empty());
                state.readiness = Some(readiness);
                match workspaces {
                    Ok(workspaces) => state.workspaces = workspaces,
                    Err(error) => state.error = Some(error),
                }
                state.spent = spent;
                match jobs {
                    Ok(jobs) => state.jobs = jobs,
                    Err(e) => state.error = Some(e),
                }
                match limits {
                    Ok(limits) => state.limits = limits,
                    Err(e) => state.error = Some(e),
                }
            }
            GenerateEvent::Models(media, model, result) => {
                state.work = None;
                if state.media == media && state.model == model {
                    match result {
                        Ok((models, params)) => {
                            state.models = models;
                            state.params = params;
                        }
                        Err(error) => state.error = Some(error),
                    }
                }
            }
            GenerateEvent::Quoted(revision, result) => {
                state.work = None;
                if revision == state.quote.revision {
                    match result {
                        Ok((job, price)) => state.quote.receive(revision, job, price),
                        Err(error) => state.error = Some(error),
                    }
                }
            }
            GenerateEvent::Progress(line) => state.progress = line,
            GenerateEvent::SignInPage(path) => state.sign_in_page = Some(path),
            GenerateEvent::Connected(result) => {
                state.work = None;
                state.sign_in_page = None;
                state.check_due = true;
                if let Err(error) = result {
                    state.error = Some(error);
                }
            }
            GenerateEvent::Finished(project, result, jobs, spent) => {
                state.work = None;
                state.jobs = jobs;
                state.spent = spent;
                match result {
                    Ok(generate::Outcome::Done(generated)) => {
                        state.imports.push((project, generated.path));
                        state.message = Some("Made with Higgsfield. Find it in Files.".into());
                        if let Some(crate::app::capture::GenerateShot::Finished { done, .. }) =
                            &mut state.capture
                        {
                            *done = true;
                        }
                    }
                    Ok(generate::Outcome::Running { job_id }) => {
                        state.message = Some(format!(
                            "Still running: {job_id}. Check again below to resume."
                        ))
                    }
                    Err(error) => state.error = Some(error),
                }
            }
            GenerateEvent::Frame(project, revision, result) => {
                state.work = None;
                if state.project_is(&project) && state.quote.revision == revision {
                    match result {
                        Ok(path) => {
                            state.start_image = Some(path);
                            state.quote.clear();
                        }
                        Err(error) => state.error = Some(error),
                    }
                }
            }
            GenerateEvent::Limits(result) => {
                state.work = None;
                match result {
                    Ok(limits) => {
                        state.limits = limits;
                        state.message = Some("Credit limits saved.".into());
                    }
                    Err(error) => state.error = Some(error),
                }
            }
        }
    }
}

/// The person came back to Studio from another window.
fn window_focused(ctx: &egui::Context) -> bool {
    ctx.input(|input| {
        input
            .events
            .iter()
            .any(|event| matches!(event, egui::Event::WindowFocused(true)))
    })
}

fn job_project(recorded: Option<&str>, current: &Path) -> PathBuf {
    let Some(recorded) = recorded else {
        return current.to_owned();
    };
    let path = PathBuf::from(recorded);
    if path.file_name().is_some_and(|name| name == PROJECT_FILE) {
        path
    } else {
        path.join(PROJECT_FILE)
    }
}

fn higgsfield() -> anyhow::Result<Higgsfield> {
    Higgsfield::find().ok_or_else(|| {
        anyhow::anyhow!("Higgsfield CLI was not found. Install it, then check again.")
    })
}

fn generate_error(error: anyhow::Error) -> String {
    generate::safe_error(&format!("Error: {error:#}"))
        .trim_start_matches("Error: ")
        .to_owned()
}

/// The only login output retained is a local HTML fallback and a redacted failure. The CLI
/// owns browser OAuth and its credentials; VeeCut never reads either.
fn login_higgsfield(
    stop: &generate::Stop,
    tx: &mpsc::Sender<Event>,
    ctx: &egui::Context,
) -> anyhow::Result<()> {
    login_command(higgsfield()?.login(), stop, tx, ctx)
}

fn login_command(
    mut command: std::process::Command,
    stop: &generate::Stop,
    tx: &mpsc::Sender<Event>,
    ctx: &egui::Context,
) -> anyhow::Result<()> {
    use std::io::{BufRead, BufReader, Read};
    use std::process::Stdio;
    if stop.is_stopped() {
        anyhow::bail!("Higgsfield sign-in cancelled.");
    }
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let (lines, rx) = mpsc::channel();
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    for pipe in [Box::new(stdout) as Box<dyn Read + Send>, Box::new(stderr)] {
        let lines = lines.clone();
        thread::spawn(move || {
            for line in BufReader::new(pipe.take(64 * 1024))
                .lines()
                .map_while(Result::ok)
            {
                if lines.send(line).is_err() {
                    break;
                }
            }
        });
    }
    drop(lines);
    let started = Instant::now();
    let mut error = String::new();
    loop {
        for line in rx.try_iter() {
            if let Some(path) = sign_in_page(&line) {
                let _ = tx.send(Event::Generate(Box::new(GenerateEvent::SignInPage(path))));
                ctx.request_repaint();
            } else if (line.starts_with("Error:") || line.starts_with("Hint:"))
                && error.len() < 4096
            {
                error.push_str(&line);
                error.push('\n');
            }
        }
        if stop.is_stopped() || started.elapsed() > std::time::Duration::from_secs(600) {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("Higgsfield sign-in cancelled. Connect again when ready.");
        }
        if let Some(status) = child.try_wait()? {
            // Readers can finish just after the child exits; collect their final error/hint.
            while let Ok(line) = rx.recv_timeout(std::time::Duration::from_millis(100)) {
                if (line.starts_with("Error:") || line.starts_with("Hint:")) && error.len() < 4096 {
                    error.push_str(&line);
                    error.push('\n');
                } else if let Some(path) = sign_in_page(&line) {
                    let _ = tx.send(Event::Generate(Box::new(GenerateEvent::SignInPage(path))));
                }
            }
            anyhow::ensure!(status.success(), "{}", generate::safe_error(&error));
            return Ok(());
        }
        thread::sleep(std::time::Duration::from_millis(80));
    }
}

fn sign_in_page(line: &str) -> Option<PathBuf> {
    let line = line.trim();
    let url = line
        .strip_prefix("file://")
        .or_else(|| line.split_once("file://").map(|(_, p)| p));
    let value = match url {
        Some(rest) => file_url_path(rest.trim().trim_matches(['\'', '"']), cfg!(windows)),
        None => line
            .rsplit_once(": ")
            .map_or(line, |(_, p)| p)
            .trim()
            .trim_matches(['\'', '"'])
            .to_owned(),
    };
    let path = Path::new(&value);
    if !path.is_absolute()
        || !matches!(
            path.extension().and_then(|e| e.to_str()),
            Some("html" | "htm")
        )
    {
        return None;
    }
    path.canonicalize().ok().filter(|p| {
        p.is_file() && matches!(p.extension().and_then(|e| e.to_str()), Some("html" | "htm"))
    })
}

/// The local path in a `file://` URL's remainder: an optional `localhost`, percent escapes
/// decoded, and on Windows `/C:/x` becomes `C:/x`. Other hosts (UNC shares) are not local pages.
fn file_url_path(rest: &str, windows: bool) -> String {
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    let bytes = rest.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        match (
            bytes[i],
            bytes.get(i + 1).copied().and_then(hex),
            bytes.get(i + 2).copied().and_then(hex),
        ) {
            (b'%', Some(high), Some(low)) => {
                decoded.push((high * 16 + low) as u8);
                i += 3;
            }
            (byte, ..) => {
                decoded.push(byte);
                i += 1;
            }
        }
    }
    let path = String::from_utf8_lossy(&decoded).into_owned();
    let drive = path.as_bytes();
    if windows
        && drive.len() > 2
        && drive[0] == b'/'
        && drive[1].is_ascii_alphabetic()
        && drive[2] == b':'
    {
        path[1..].to_owned()
    } else {
        path
    }
}

impl Drop for Services {
    /// Closing the editor must not leave an agent running unattended.
    fn drop(&mut self) {
        self.stop_agent();
        if let Some(work) = &self.generate.work {
            work.stop.stop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires an isolated VEECUT_HOME for Studio services"]
    fn agent_terminal_events_refresh_the_local_library_and_close_only_stale_inputs() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(tmp.path()).unwrap();
        let ctx = egui::Context::default();
        let mut services = Services::new(&ws.root);
        let ready = |services: &mut Services| {
            let start = Instant::now();
            while !services.styles_ready() {
                assert!(start.elapsed() < std::time::Duration::from_secs(10));
                services.poll(&ctx, &ws);
                thread::yield_now();
            }
        };
        ready(&mut services);
        let project = Project::new(
            "Local",
            VideoKind::Vlog,
            veecut_engine::project::Canvas::vertical(),
        );
        let mut pack = look::capture(&project);
        pack.vars.insert("ink".into(), "#112233".into());
        let dir = skills::new_skill(&ws, "local-news", "Local", Some(pack)).unwrap();
        let terminal = |s: &mut Services, event| {
            s.tx.send(event).unwrap();
            assert!(s.poll(&ctx, &ws));
            ready(s);
        };
        terminal(&mut services, Event::AgentDone(Ok(()), None));
        let original = services.checked_style(&dir).unwrap();
        let shot = || StyleShot {
            project: &project,
            dir: tmp.path(),
            revision: (1, 0),
            at: 0.0,
        };
        services.configure_style(&ws, shot(), "local-news".into(), dir.clone());
        assert!(services.style_dialog_open());

        // Completed, failed and interrupted agents can all leave local changes.
        skills::new_skill(&ws, "other", "Other", Some(look::capture(&project))).unwrap();
        services.skill_job(&ws, SkillJob::Refresh);
        services.skill_job(&ws, SkillJob::Refresh);
        assert!(services.refresh_due && services.skills_busy);
        terminal(
            &mut services,
            Event::AgentDone(Err("stopped after saving".into()), None),
        );
        assert!(services.look_skills().any(|skill| skill.name == "other"));
        assert!(services.same_card(&dir, &original) && services.style_dialog_open());
        std::fs::write(
            dir.join(look::LOOK_FILE),
            "schema = 2\n[captions]\nsize = 0.09\n",
        )
        .unwrap();
        terminal(&mut services, Event::AgentStopped);
        assert!(!services.same_card(&dir, &original));
        assert!(!services.style_dialog_open());
        assert_eq!(
            services
                .checked_style(&dir)
                .unwrap()
                .captions
                .as_ref()
                .unwrap()
                .size,
            Some(0.09)
        );
        std::fs::rename(&dir, tmp.path().join("removed")).unwrap();
        terminal(&mut services, Event::AgentDone(Ok(()), None));
        assert!(
            !services
                .look_skills()
                .any(|skill| skill.name == "local-news")
        );
        assert!(services.look_skills().any(|skill| skill.name == "other"));
    }

    #[test]
    fn added_skills_do_not_show_raw_paths() {
        let line = added_from("path:/private/tmp/pack");
        assert_eq!(line, "Added from pack");
        assert!(!line.contains("path:"));
        assert!(!line.contains("/private"));
        assert_eq!(
            added_from("url:https://example.com/pack.zip"),
            "Added from a link"
        );
        assert_eq!(origin_line(&skills::Origin::BuiltIn), "Built in");
        assert_eq!(origin_line(&skills::Origin::Own), "Your skill");
    }

    #[test]
    fn resumed_jobs_keep_origin_for_directory_and_file_metadata() {
        let current = Path::new("/workspace/projects/new/project.json");
        let origin = Path::new("/workspace/projects/original/project.json");
        assert_eq!(
            job_project(Some("/workspace/projects/original"), current),
            origin
        );
        assert_eq!(job_project(origin.to_str(), current), origin);
        assert_eq!(job_project(None, current), current);
    }

    #[test]
    fn higgsfield_errors_keep_price_changes_but_not_account_data() {
        let price = generate_error(anyhow::anyhow!("the price changed to 16 credits"));
        assert!(price.contains("16 credits"));
        let private = generate_error(anyhow::anyhow!("Error: rejected for person@example.test"));
        assert!(!private.contains("person@example.test"));
    }

    #[test]
    fn file_urls_become_local_paths_on_each_system() {
        assert_eq!(
            file_url_path("/C:/Users/Alice/sign%20in.html", true),
            "C:/Users/Alice/sign in.html"
        );
        assert_eq!(file_url_path("localhost/C:/x.html", true), "C:/x.html");
        assert_eq!(
            file_url_path("/tmp/sign%20in.html", false),
            "/tmp/sign in.html"
        );
        // A drive-like start stays as it is on macOS and Linux, and a broken escape is kept.
        assert_eq!(file_url_path("/C:/x.html", false), "/C:/x.html");
        assert_eq!(file_url_path("/a%2.html", false), "/a%2.html");
    }

    #[cfg(unix)]
    #[test]
    fn higgsfield_login_shows_local_fallback_and_cancels_without_secrets() {
        use std::{fs, os::unix::fs::PermissionsExt, process::Command, time::Duration};
        let dir = tempfile::tempdir().unwrap();
        let page = dir.path().join("sign in.html");
        fs::write(&page, "<!doctype html><title>Fixture</title>").unwrap();
        assert_eq!(
            sign_in_page(&format!("Open sign-in page: {}", page.display())),
            Some(page.canonicalize().unwrap())
        );
        let fake = dir.path().join("higgsfield");
        fs::write(&fake, "#!/bin/sh\nprintf 'Open sign-in page: %s\\n' \"$1\"\nprintf '{\"email\":\"private@example.test\",\"token\":\"do-not-show\"}\\n'\nexec sleep 30\n").unwrap();
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o700)).unwrap();
        let (tx, rx) = mpsc::channel();
        let stop = generate::Stop::default();
        let cancel = stop.clone();
        let canceller = thread::spawn(move || {
            let event = rx.recv_timeout(Duration::from_secs(3));
            cancel.stop();
            event
        });
        let mut command = Command::new(&fake);
        command.arg(&page);
        let start = Instant::now();
        let error = login_command(command, &stop, &tx, &egui::Context::default()).unwrap_err();
        let event = canceller.join().unwrap().expect("sign-in fallback event");
        assert!(start.elapsed() < Duration::from_secs(4));
        assert!(error.to_string().contains("cancelled"));
        assert!(
            matches!(&event, Event::Generate(event) if matches!(event.as_ref(), GenerateEvent::SignInPage(path) if *path == page.canonicalize().unwrap()))
        );
        assert!(sign_in_page("https://example.test/login.html").is_none());
        assert!(sign_in_page("file:///missing.html").is_none());
        assert!(sign_in_page(fake.to_str().unwrap()).is_none());
        let spaced = format!("file://{}", page.display()).replace(' ', "%20");
        assert_eq!(sign_in_page(&spaced), Some(page.canonicalize().unwrap()));

        fs::write(&fake, "#!/bin/sh\nprintf 'Error: rejected for private@example.test\\nHint: Connect again\\n' >&2\nexit 2\n").unwrap();
        let error = login_command(
            Command::new(&fake),
            &generate::Stop::default(),
            &tx,
            &egui::Context::default(),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("Connect again"), "{error}");
        assert!(!error.contains("private@example.test"), "{error}");
    }

    #[test]
    fn tool_flood_cannot_evict_note_reply_or_run_result() {
        let mut transcript = AgentTranscript {
            note: "Make captions bigger.".into(),
            ..Default::default()
        };
        transcript.record(agent::Output::Answer("Updated captions.".into()));
        for index in 0..2_501 {
            transcript.record(agent::Output::Log(format!("tool result {index}")));
        }
        transcript.result = Some("stopped".into());
        assert_eq!(transcript.note, "Make captions bigger.");
        assert_eq!(transcript.answer, "Updated captions.");
        assert_eq!(transcript.log.len(), 2_000);
        assert_eq!(transcript.log.front().unwrap(), "tool result 501");
        assert_eq!(transcript.result.as_deref(), Some("stopped"));
        transcript.record(agent::Output::Answer("Review in Studio.".into()));
        assert_eq!(transcript.answer, "Updated captions.\nReview in Studio.");
    }

    #[test]
    fn streamed_replies_join_fragments_without_added_line_breaks() {
        let mut transcript = AgentTranscript {
            streamed_answer: true,
            ..Default::default()
        };
        transcript.record(agent::Output::Answer("Updated ".into()));
        transcript.record(agent::Output::Answer("captions.\n".into()));
        assert_eq!(transcript.answer, "Updated captions.\n");
    }

    #[test]
    fn latest_usage_snapshot_wins_and_next_run_starts_clean() {
        let mut transcript = AgentTranscript::default();
        for tokens in [10, 25] {
            transcript.record(agent::Output::Usage(Usage {
                output_tokens: tokens,
                ..Default::default()
            }));
        }
        assert_eq!(transcript.usage.as_ref().unwrap().output_tokens, 25);
        let next = AgentTranscript {
            note: "again".into(),
            ..Default::default()
        };
        assert!(next.usage.is_none() && next.summary.is_none());
        assert_eq!(usage_line(None, 41.6, None), "42 s, cost not reported");
    }

    #[test]
    fn stuck_warning_uses_last_output_and_allows_more_time_for_renders() {
        use std::time::Duration;
        let started = Instant::now();
        let at = |seconds| started + Duration::from_secs(seconds);
        assert_eq!(quiet_for(started, None, at(179), false), None);
        assert_eq!(quiet_for(started, None, at(180), false), Some(180));
        assert_eq!(quiet_for(started, Some(at(179)), at(300), false), None);
        assert_eq!(quiet_for(started, Some(at(20)), at(319), true), None);
        assert_eq!(quiet_for(started, Some(at(20)), at(320), true), Some(300));
    }

    #[test]
    fn picks_follow_config_and_stay_per_agent() {
        let mut config = Config::default();
        let saved = Selection {
            model: Some("opus".into()),
            effort: Some("high".into()),
        };
        config.set_agent_selection(AgentKind::Claude, saved.clone());
        let mut picks = Picks::from_config(&config);
        assert_eq!(picks.get(AgentKind::Claude), saved);
        assert_eq!(picks.get(AgentKind::Codex), Selection::default());
        assert_eq!(
            picks.get(AgentKind::Antigravity).model.as_deref(),
            Some(agent::ANTIGRAVITY_DEFAULT_MODEL)
        );
        // A model change keeps an effort the model offers.
        let kept = picks.set(
            AgentKind::Claude,
            Selection {
                model: Some("sonnet".into()),
                ..saved
            },
        );
        assert_eq!(kept.effort.as_deref(), Some("high"));
        // Gemini has no effort control, so a model change drops the effort.
        let dropped = picks.set(
            AgentKind::Gemini,
            Selection {
                model: Some("gemini-custom".into()),
                effort: Some("high".into()),
            },
        );
        assert_eq!(dropped.effort, None);
        assert_eq!(picks.get(AgentKind::Claude), kept);
    }

    #[test]
    fn custom_model_ids_are_checked() {
        assert_eq!(
            custom_model_id("  acme/model-1 "),
            Ok("acme/model-1".into())
        );
        for bad in ["", "  ", "-x", "two words"] {
            assert!(custom_model_id(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_switch_hands_the_run_and_the_note_row_to_the_agent_that_did_the_work() {
        let opus = Selection {
            model: Some("opus".into()),
            effort: None,
        };
        let codex = Selection {
            model: Some("gpt-5.5".into()),
            effort: Some("high".into()),
        };
        let mut config = Config::default();
        config.set_agent_selection(AgentKind::Codex, codex.clone());
        let picks = Picks::from_config(&config);
        let limit = agent::Unavailable {
            agent: AgentKind::Claude,
            kind: FailureKind::Limit,
            message: "Out of quota.".into(),
        };
        let mut transcript = AgentTranscript {
            kind: Some(AgentKind::Claude),
            ..Default::default()
        };
        transcript.record(agent::Output::Rendering(true));
        transcript.record(agent::Output::Switched {
            to: AgentKind::Codex,
            after: limit.clone(),
        });
        assert_eq!(transcript.kind, Some(AgentKind::Codex));
        assert!(!transcript.rendering);
        assert_eq!(
            transcript.log.back().unwrap(),
            "Claude Code could not run: Out of quota. Continuing with Codex."
        );
        let usage = Usage {
            cost_usd: Some(0.02),
            ..Default::default()
        };
        assert!(!usage_line(Some(&usage), 3.0, transcript.kind).contains("API equivalent"));

        let done = transcript.outcome(AgentKind::Claude, &opus, &picks);
        assert_eq!((done.state, done.agent), (State::Done, AgentKind::Codex));
        assert_eq!(done.model, codex);
        assert_eq!(
            done.message.as_deref(),
            Some("Claude Code hit its limit. Ran with Codex.")
        );
        assert!(!done.unavailable && !done.stopped);

        transcript.stopped = true;
        transcript.result = Some("Agent stopped.".into());
        let stopped = transcript.outcome(AgentKind::Claude, &opus, &picks);
        assert_eq!(
            (stopped.state, stopped.agent),
            (State::Failed, AgentKind::Codex)
        );
        assert_eq!(
            stopped.message.as_deref(),
            Some("Claude Code hit its limit. Ran with Codex. Agent stopped.")
        );

        // Codex could not work either: the row takes Codex and its own error, after the switch.
        let signed_out = agent::Unavailable {
            agent: AgentKind::Codex,
            kind: FailureKind::SignedOut,
            message: "Codex is not signed in.".into(),
        };
        transcript.stopped = false;
        transcript.failed = true;
        transcript.result = Some(signed_out.message.clone());
        transcript.unavailable = Some(signed_out);
        let failed = transcript.outcome(AgentKind::Claude, &opus, &picks);
        assert_eq!(
            (failed.state, failed.agent),
            (State::Failed, AgentKind::Codex)
        );
        assert_eq!(failed.model, codex);
        assert_eq!(
            failed.message.as_deref(),
            Some("Claude Code hit its limit. Codex is not signed in.")
        );
        assert!(failed.unavailable && !failed.stopped);

        // Without a switch the note keeps the agent and model it was sent with.
        let alone = AgentTranscript {
            kind: Some(AgentKind::Claude),
            failed: true,
            result: Some(limit.message.clone()),
            unavailable: Some(limit),
            ..Default::default()
        };
        let alone = alone.outcome(AgentKind::Claude, &opus, &picks);
        assert_eq!((alone.agent, alone.model), (AgentKind::Claude, opus));
        assert_eq!(alone.message.as_deref(), Some("Out of quota."));
        assert!(alone.unavailable);
    }

    #[test]
    fn a_fallback_agent_starts_its_own_reply_plan_and_steps() {
        let mut transcript = AgentTranscript {
            kind: Some(AgentKind::Claude),
            ..Default::default()
        };
        transcript.record(agent::Output::Answer("I will trim the".into()));
        transcript.record(agent::Output::Plan(vec![agent::PlanItem {
            text: "Trim the intro".into(),
            state: agent::PlanState::InProgress,
        }]));
        transcript.record(agent::Output::Step {
            id: "1".into(),
            kind: agent::StepKind::Read,
            label: "Read the project".into(),
            detail: String::new(),
            start: None,
            end: None,
            ok: None,
        });
        transcript.record(agent::Output::Switched {
            to: AgentKind::Codex,
            after: agent::Unavailable {
                agent: AgentKind::Claude,
                kind: FailureKind::Limit,
                message: "Out of quota.".into(),
            },
        });
        transcript.record(agent::Output::Answer("Trimmed the intro.".into()));
        assert_eq!(transcript.answer, "Trimmed the intro.");
        assert!(transcript.plan.is_none() && transcript.steps.is_empty());
        assert!(
            transcript
                .log
                .back()
                .unwrap()
                .ends_with("Continuing with Codex.")
        );
    }

    #[test]
    fn agent_checks_wait_for_first_frame_and_that_agents_model_discovery() {
        use AgentKind::{Claude, OpenCode};
        let none = HashSet::new();
        let mut checks = AgentChecks::default();
        assert!(
            checks.idle(),
            "nothing is checked until an agent is connected"
        );
        checks.request(Claude);
        assert!(!checks.idle(), "notes wait even before the check starts");
        assert!(
            checks.start(false, &none).is_empty(),
            "first frame stays probe-free"
        );
        let first = checks.start(true, &none);
        assert_eq!(first, [(Claude, 1)]);
        // Two more requests while it runs make one more check, after it.
        checks.request(Claude);
        checks.request(Claude);
        assert!(checks.start(true, &none).is_empty());
        assert!(checks.reported(Claude, 1));
        assert!(checks.checking(Claude) && !checks.idle());
        assert_eq!(checks.start(true, &none), [(Claude, 2)]);
        assert!(checks.start(true, &none).is_empty());
        assert!(!checks.reported(Claude, 1), "an old answer is not taken");
        assert!(checks.reported(Claude, 2) && checks.idle());

        // Only the agent whose models are being listed waits.
        checks.request(OpenCode);
        checks.request(Claude);
        assert_eq!(
            checks.start(true, &HashSet::from([OpenCode])),
            [(Claude, 3)]
        );
        checks.forget(Claude);
        assert!(!checks.reported(Claude, 3), "nobody waits for it any more");
        assert_eq!(checks.start(true, &none), [(OpenCode, 4)]);
    }

    #[test]
    fn model_discovery_is_lazy_and_single_flight_even_on_error() {
        let mut requests = ModelRequests::default();
        assert!(requests.requested.is_empty());
        assert!(!requests.request(AgentKind::OpenCode, true));
        assert!(requests.request(AgentKind::OpenCode, false));
        assert!(!requests.request(AgentKind::OpenCode, false));
        assert!(requests.request(AgentKind::Antigravity, false));
        requests.reported(AgentKind::OpenCode);
        assert!(!requests.request(AgentKind::OpenCode, false));
        assert!(requests.running.contains(&AgentKind::Antigravity));
        requests.reported(AgentKind::Antigravity);
        assert!(requests.running.is_empty());
        // A completed readiness refresh makes a later picker request eligible again.
        requests.requested.clear();
        assert!(requests.request(AgentKind::OpenCode, false));
    }

    #[test]
    fn fallback_is_off_for_a_project_outside_the_projects_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace {
            root: tmp.path().join("workspace"),
        };
        let project = |dir: PathBuf| {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(PROJECT_FILE), "{}").unwrap();
            dir.join(PROJECT_FILE)
        };
        let inside = project(ws.projects().join("talk"));
        let nested = project(ws.projects().join("talk").join("old"));
        let outside = project(tmp.path().join("elsewhere"));
        assert!(guarded_project(&ws, &inside));
        assert!(!guarded_project(&ws, &nested));
        assert!(!guarded_project(&ws, &outside));
        assert!(!guarded_project(
            &ws,
            &tmp.path().join("missing").join(PROJECT_FILE)
        ));

        let mut config = Config::default();
        config.agent.fallback = vec!["codex".into(), "hermes".into()];
        // Hermes is written there by hand and was never connected, so it never takes a note.
        let connected = [AgentKind::Claude, AgentKind::Codex];
        let chain = |file: &Path| {
            let guarded = guarded_project(&ws, file);
            fallback_chain(&config, &connected, AgentKind::Claude, guarded)
        };
        assert_eq!(chain(&inside), [AgentKind::Codex]);
        assert!(chain(&outside).is_empty());
    }
}
