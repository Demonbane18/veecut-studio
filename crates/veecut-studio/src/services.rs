use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::Instant,
};

use eframe::egui;
use veecut_engine::{
    agent::{self, AgentKind, AgentStatus, ModelChoice, Selection, Usage},
    config::Config,
    look::{self, LookPack},
    project::{Project, VideoKind},
    skills,
    workspace::Workspace,
};

#[path = "agent_panel.rs"]
mod agent_panel;
#[path = "styles_panel.rs"]
mod styles_panel;

use crate::notes::{Note, State};
use crate::theme::{WARN, title};
#[cfg(test)]
use agent_panel::quiet_for;
use styles_panel::{ApplyDialog, StyleCard, StyleFilter, StylePreviews};
pub(crate) use styles_panel::{StyleAction, StyleShot, StyleTrial, style_title};

enum Event {
    Catalog(Result<Option<skills::Catalog>, String>, HashSet<String>),
    Agents(Vec<AgentStatus>, Option<AgentKind>),
    Output(Instant, agent::Output),
    Models(AgentKind, Result<Vec<ModelChoice>, String>),
    Picks(Picks),
    AgentDone(Result<(), String>),
    AgentStopped,
    SkillsDone(Result<String, String>),
    Installed(Vec<skills::InstalledSkill>, HashMap<String, StyleCard>),
    Checked(String, String),
}

#[derive(Default)]
struct AgentTranscript {
    note: String,
    kind: Option<AgentKind>,
    failed: bool,
    stopped: bool,
    rendering: bool,
    streamed_answer: bool,
    answer: String,
    result: Option<String>,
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
            agent::Output::Log(line) => {
                // ponytail: retain 2,000 raw records; use a disk log if longer tool history matters.
                if self.log.len() == 2_000 {
                    self.log.pop_front();
                }
                self.log.push_back(line);
            }
            agent::Output::Usage(usage) => self.usage = Some(usage),
            agent::Output::Rendering(rendering) => self.rendering = rendering,
            agent::Output::Step {
                id,
                label,
                detail,
                start,
                end,
                ok,
                ..
            } => {
                agent_panel::record_step(
                    &mut self.steps,
                    agent_panel::StepRow {
                        id,
                        label,
                        detail,
                        start,
                        end,
                        ok,
                    },
                );
            }
            agent::Output::Plan(plan) => self.plan = Some(plan),
        }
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

pub(crate) struct Services {
    pub prompt: String,
    pub agent: AgentKind,
    picks: Picks,
    /// Known and discovered models per agent.
    models: HashMap<AgentKind, Vec<ModelChoice>>,
    model_errors: HashMap<AgentKind, String>,
    custom_model: String,
    custom_error: Option<&'static str>,
    agents: Vec<AgentStatus>,
    agents_busy: bool,
    pub agent_busy: bool,
    /// Ends the running agent and everything it started.
    agent_stop: Option<agent::Stop>,
    agent_started: Option<Instant>,
    last_agent_output: Option<Instant>,
    anchor_agent: bool,
    transcript: AgentTranscript,
    catalog: Option<skills::Catalog>,
    installed: HashSet<String>,
    query: String,
    category: Option<String>,
    skills_busy: bool,
    /// All installed skills; only styles also have a card.
    my_skills: Vec<skills::InstalledSkill>,
    style_cards: HashMap<String, StyleCard>,
    style_previews: StylePreviews,
    style_dialog: Option<ApplyDialog>,
    style_query: String,
    style_filter: StyleFilter,
    manage_skills: bool,
    add_source: String,
    own_name: String,
    own_description: String,
    /// The last check report per skill name.
    checks: HashMap<String, String>,
    pub notice: Option<(String, bool)>,
    tx: mpsc::Sender<Event>,
    rx: mpsc::Receiver<Event>,
}

impl Services {
    pub fn new(root: &Path) -> Self {
        let (tx, rx) = mpsc::channel();
        let worker = tx.clone();
        let root = root.to_owned();
        thread::spawn(move || {
            let config = Config::load();
            let agent = config
                .as_ref()
                .map(Config::default_agent)
                .unwrap_or(AgentKind::OpenCode);
            if let Ok(config) = &config {
                let _ = worker.send(Event::Picks(Picks::from_config(config)));
            }
            let _ = worker.send(Event::Agents(agent::detect(), Some(agent)));
            send_catalog(&worker, &Workspace { root: root.clone() });
            let result = match config {
                Ok(config) => skills::auto_sync_if_stale(&config)
                    .transpose()
                    .map(|_| String::new()),
                Err(error) => Err(error.context("loading config")),
            }
            .map_err(|error| format!("{error:#}"));
            send_catalog(&worker, &Workspace { root });
            let _ = worker.send(Event::SkillsDone(result));
        });
        for kind in AgentKind::ALL {
            fetch_models(&tx, kind);
        }
        Self {
            prompt: String::new(),
            agent: AgentKind::OpenCode,
            picks: Picks::default(),
            models: AgentKind::ALL
                .into_iter()
                .map(|kind| (kind, agent::known_models(kind)))
                .collect(),
            model_errors: HashMap::new(),
            custom_model: String::new(),
            custom_error: None,
            agents: Vec::new(),
            agents_busy: true,
            agent_busy: false,
            agent_stop: None,
            agent_started: None,
            last_agent_output: None,
            anchor_agent: false,
            transcript: AgentTranscript::default(),
            catalog: None,
            installed: HashSet::new(),
            query: String::new(),
            category: None,
            skills_busy: true,
            my_skills: Vec::new(),
            style_cards: HashMap::new(),
            style_previews: StylePreviews::default(),
            style_dialog: None,
            style_query: String::new(),
            style_filter: StyleFilter::ForThisVideo,
            manage_skills: false,
            add_source: String::new(),
            own_name: String::new(),
            own_description: String::new(),
            checks: HashMap::new(),
            notice: None,
            tx,
            rx,
        }
    }

    pub fn poll(&mut self) -> bool {
        let mut reload = false;
        while let Ok(event) = self.rx.try_recv() {
            match event {
                Event::Catalog(result, installed) => {
                    match result {
                        Ok(catalog) => self.catalog = catalog,
                        Err(error) => self.notice = Some((error, true)),
                    }
                    self.installed = installed;
                }
                Event::Agents(agents, selected) => {
                    self.agents = agents;
                    self.agents_busy = false;
                    if let Some(selected) = selected {
                        self.agent = selected;
                    }
                }
                Event::Picks(picks) => self.picks = picks,
                Event::Models(kind, result) => match result {
                    Ok(models) => {
                        self.models.insert(kind, models);
                        self.model_errors.remove(&kind);
                    }
                    Err(error) => {
                        self.model_errors.insert(kind, error);
                    }
                },
                Event::Output(at, output) => {
                    self.last_agent_output = Some(at);
                    self.transcript.record(output);
                }
                Event::AgentDone(result) => {
                    let usage = self.agent_finished();
                    reload = true;
                    self.transcript.failed = result.is_err();
                    let result = match result {
                        Ok(()) => "Agent finished.".into(),
                        Err(error) => error,
                    };
                    self.transcript.result = Some(result.clone());
                    self.notice = Some((format!("{result} {usage}"), self.transcript.failed));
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
                Event::Installed(list, cards) => {
                    self.my_skills = list;
                    self.style_cards = cards;
                }
                Event::Checked(name, text) => {
                    self.checks.insert(name, text);
                }
            }
        }
        reload
    }

    fn refresh_agents(&mut self) {
        self.agents_busy = true;
        fetch_models(&self.tx, self.agent);
        let tx = self.tx.clone();
        thread::spawn(move || {
            let _ = tx.send(Event::Agents(agent::detect(), None));
        });
    }

    /// Ends the run's bookkeeping and returns its time, tokens and cost.
    fn agent_finished(&mut self) -> String {
        self.agent_busy = false;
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

    pub fn note_settings(&self) -> Selection {
        self.picks.get(self.agent)
    }

    pub fn note_at_playhead(&self) -> bool {
        self.anchor_agent
    }

    pub fn note_outcome(&self) -> (State, Option<f64>, Option<String>, bool) {
        let stopped = self.transcript.stopped;
        let failed = stopped || self.transcript.failed;
        (
            if failed { State::Failed } else { State::Done },
            self.transcript
                .usage
                .as_ref()
                .and_then(|usage| usage.cost_usd),
            if failed {
                self.transcript.result.clone()
            } else {
                None
            },
            stopped,
        )
    }

    pub fn start_note(&mut self, ws: &Workspace, path: &Path, project: &Project, note: &Note) {
        let selected = note.marker.items.iter().cloned().collect();
        let mut items = agent_panel::selected_items(project, &selected);
        items.sort_by_key(|item| note.marker.items.iter().position(|id| id == item.id));
        let frame_path = note.attachment();
        let context = note.anchored.then_some((note.marker.at, note.fps));
        let annotation = agent::NoteAnnotation {
            region: note.marker.region,
            frame_path,
        };
        let prompt =
            agent::studio_prompt(path, &note.marker.note, context, &items, Some(annotation));
        let kind = note.agent;
        let selection = note.model.clone();
        self.transcript = AgentTranscript {
            note: note.marker.note.clone(),
            streamed_answer: kind == AgentKind::Antigravity
                && !self
                    .agents
                    .iter()
                    .any(|status| status.kind == kind && status.command_override),
            kind: Some(kind),
            ..Default::default()
        };
        self.agent_busy = true;
        self.agent_started = Some(Instant::now());
        self.last_agent_output = None;
        let stop = agent::Stop::default();
        self.agent_stop = Some(stop.clone());
        let root = ws.root.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let done = match agent::run(
                &Workspace { root },
                kind,
                &prompt,
                &selection,
                &stop,
                &mut |output| {
                    let _ = tx.send(Event::Output(Instant::now(), output));
                },
            ) {
                Ok(agent::Outcome::Stopped) => Event::AgentStopped,
                Ok(agent::Outcome::Finished(status)) if status.success() => {
                    Event::AgentDone(Ok(()))
                }
                Ok(agent::Outcome::Finished(status)) => {
                    Event::AgentDone(Err(format!("agent exited with {status}")))
                }
                Err(error) => Event::AgentDone(Err(format!("{error:#}"))),
            };
            let _ = tx.send(done);
        });
    }

    /// Ends the running agent and its helpers, and returns once they are killed. The worker
    /// then reports `Event::AgentStopped`. Does nothing when no agent runs.
    pub fn stop_agent(&self) {
        if let Some(stop) = &self.agent_stop {
            stop.stop();
        }
    }

    /// False while the agent list is still being checked.
    pub fn agents_ready(&self) -> bool {
        !self.agents_busy
    }

    pub fn styles_ready(&self) -> bool {
        !self.skills_busy
    }

    pub fn style_previews_ready(&self) -> bool {
        self.style_previews.ready()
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
        if !self.manage_skills {
            return None;
        }
        let mut open = self.manage_skills;
        let mut apply = None;
        egui::Window::new(egui::RichText::new("Manage skills").text_style(title()))
            .open(&mut open)
            .default_width(560.0)
            .default_height(540.0)
            .scroll([false, true])
            .show(ctx, |ui| {
                apply = self.manage_skills_ui(ui, ws, project);
            });
        self.manage_skills = open && apply.is_none();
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
                ui.spinner();
                ui.label("Checking skills…");
            }
        });
        if self.my_skills.is_empty() {
            ui.label("No skills installed yet.");
        }
        for skill in &self.my_skills {
            ui.group(|ui| {
                ui.horizontal_wrapped(|ui| {
                    if skill.has_look {
                        ui.strong(style_title(&skill.name))
                            .on_hover_text(&skill.name);
                        ui.small("Style");
                        if let Some(card) = self.style_cards.get(&skill.name) {
                            card.show_unavailable(ui);
                        } else {
                            ui.colored_label(WARN, "Style could not be loaded. Check for details.");
                        }
                    } else {
                        ui.strong(&skill.name);
                        ui.small("Instructions for agents (no style)");
                    }
                    ui.small(match &skill.origin {
                        skills::Origin::BuiltIn => "Built in".to_string(),
                        skills::Origin::Catalog(repo) => format!("Catalog: {repo}"),
                        skills::Origin::Added(source) => format!("Added from {source}"),
                        skills::Origin::Own => "Your skill".to_string(),
                    });
                });
                if !skill.description.is_empty() {
                    ui.label(&skill.description);
                }
                for note in &skill.notes {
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
                                .get(&skill.name)
                                .is_some_and(StyleCard::available)
                            && ui
                                .button("Apply style")
                                .on_hover_text("Restyle this project. Undo takes it back.")
                                .clicked()
                        {
                            apply = Some((skill.name.clone(), skill.dir.clone()));
                        }
                        if ui.button("Check").clicked() {
                            job = Some(SkillJob::Check(skill.name.clone()));
                        }
                        if matches!(skill.origin, skills::Origin::Added(_) | skills::Origin::Own)
                            && ui.button("Remove").clicked()
                        {
                            job = Some(SkillJob::Remove(skill.name.clone()));
                        }
                        if ui.button("Open folder").clicked()
                            && let Err(error) = open::that(&skill.dir)
                        {
                            open_error =
                                Some(format!("Could not open {}: {error}", skill.dir.display()));
                        }
                    });
                });
                if let Some(report) = self.checks.get(&skill.name) {
                    ui.small(report);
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

    fn skill_job(&mut self, ws: &Workspace, job: SkillJob) {
        self.skills_busy = true;
        let root = ws.root.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let ws = Workspace { root };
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
                } => skills::new_skill(&ws, &name, &description, look).map(|_| {
                    format!(
                        "Created skill {name}. Edit its SKILL.md and veecut.toml in Open folder."
                    )
                }),
                SkillJob::Sync => skills::sync().map(|_| "Catalog synced.".to_string()),
            }
            .map_err(|error| format!("{error:#}"));
            send_catalog(&tx, &ws);
            let _ = tx.send(Event::SkillsDone(result));
        });
    }
}

/// Jobs requested in Manage skills.
enum SkillJob {
    Sync,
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

fn send_catalog(tx: &mpsc::Sender<Event>, ws: &Workspace) {
    let lock = match skills::installed(ws) {
        Ok(lock) => lock,
        Err(error) => {
            let _ = tx.send(Event::SkillsDone(Err(format!(
                "reading installed skills: {error:#}"
            ))));
            return;
        }
    };
    match skills::installed_skills(ws) {
        Ok(list) => {
            let cards = list
                .iter()
                .filter(|skill| skill.has_look)
                .filter_map(|skill| {
                    StyleCard::load(skill, &lock).map(|card| (skill.name.clone(), card))
                })
                .collect();
            let _ = tx.send(Event::Installed(list, cards));
        }
        Err(error) => {
            let _ = tx.send(Event::SkillsDone(Err(format!(
                "reading installed skills: {error:#}"
            ))));
        }
    }
    let installed = lock.repos.into_iter().map(|entry| entry.repo).collect();
    let _ = tx.send(Event::Catalog(
        skills::load_catalog().map_err(|error| format!("{error:#}")),
        installed,
    ));
}

fn fetch_models(tx: &mpsc::Sender<Event>, kind: AgentKind) {
    let tx = tx.clone();
    thread::spawn(move || {
        let _ = tx.send(Event::Models(
            kind,
            agent::models(kind).map_err(|error| format!("{error:#}")),
        ));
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
    } else if kind == Some(AgentKind::Claude) && usage.cost_usd.is_some_and(|cost| cost > 0.0) {
        line.push_str(" (API equivalent)");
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

impl Drop for Services {
    /// Closing the editor must not leave an agent running unattended.
    fn drop(&mut self) {
        self.stop_agent();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            picks.get(AgentKind::OpenCode).model.as_deref(),
            Some("opencode/hy4-flash-free")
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
}
