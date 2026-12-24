//! The Connections window: the agents and services VeeCut may use, one card each, which always says what
//! it costs and what leaves this computer. Connect first shows what it gets and may do; only the button
//! under those words looks for a program, checks it or asks a service. An agent or Higgsfield counts as connected, and is saved
//! as such, once it can run. A key is saved once its service accepts it.

use std::{
    collections::{HashMap, HashSet},
    path::Path,
    thread,
    time::{Duration, Instant},
};

use veecut_engine::{
    agent::{EntryState, Everywhere, Readiness},
    config, footage, generate, transcribe,
    workspace::Workspace,
};

use super::{
    AgentKind, AgentStatus, Event, Services, agent,
    agent_panel::{readiness_word, sign_in_flag},
    egui,
};
use crate::{
    icons::Icon,
    kit::{self, Tone},
    theme::{
        BG_APP, BG_PANEL, BG_RAISED, CARD_RADIUS, OK, PANEL_MARGIN, RADIUS, TEXT, TEXT_MUTED, WARN,
    },
};

/// Two columns once each card gets this much.
const CARD_WIDTH: f32 = 300.0;

/// One thing to connect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Card {
    Agent(AgentKind),
    Higgsfield,
    Key(KeyService),
}

impl Card {
    /// The card named the way `veecut connect` names it.
    pub(crate) fn from_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "higgsfield" => Some(Self::Higgsfield),
            "pexels" => Some(Self::Key(KeyService::Pexels)),
            "groq" => Some(Self::Key(KeyService::Groq)),
            name => AgentKind::from_name(name).map(Self::Agent),
        }
    }
}

/// A service that needs only a key, kept in the workspace's `.env`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeyService {
    Pexels,
    Groq,
}

/// What a person learns about a [`KeyService`], and how VeeCut asks it about a key.
struct KeyAbout {
    label: &'static str,
    icon: Icon,
    /// What it is for and costs, and what leaves the computer, in a line each.
    about: &'static str,
    leaves: &'static str,
    gets: &'static str,
    cost: &'static str,
    /// Where to get a key: the link's words and its address.
    site: [&'static str; 2],
    /// What is said once it is gone.
    without: &'static str,
    /// Its name in `.env`.
    variable: &'static str,
    check: fn(&str) -> anyhow::Result<bool>,
}

static PEXELS: KeyAbout = KeyAbout {
    label: "Pexels",
    icon: Icon::IMAGES,
    about: "Free photos and videos, with a free key.",
    leaves: "The words you search for go to Pexels.",
    gets: "The words you search for.",
    cost: "Free.",
    site: ["pexels.com/api", "https://www.pexels.com/api/"],
    without: "Pexels is disconnected. Searches leave it out.",
    variable: "PEXELS_API_KEY",
    check: footage::check_pexels_key,
};

static GROQ: KeyAbout = KeyAbout {
    label: "Groq",
    icon: Icon::WAVEFORM,
    about: "Faster captions, with a free key.",
    leaves: "The sound of your recordings goes to Groq.",
    gets: "The sound of your recordings, each time VeeCut turns speech into text. Your picture stays on this computer.",
    cost: "Free, with limits.",
    site: ["console.groq.com/keys", "https://console.groq.com/keys"],
    without: "Groq is disconnected. Captions are made on this computer.",
    variable: transcribe::GROQ_KEY,
    check: transcribe::check_groq_key,
};

impl KeyService {
    fn about(self) -> &'static KeyAbout {
        match self {
            Self::Pexels => &PEXELS,
            Self::Groq => &GROQ,
        }
    }

    /// The person gave VeeCut its key.
    fn given(self) -> bool {
        config::given_key(self.about().variable).is_some()
    }

    /// Whether VeeCut uses it now. A key that is only in the environment is enough for Pexels,
    /// which gets search words, but never for Groq, which gets the recordings' sound.
    pub(crate) fn usable(self) -> bool {
        match self {
            Self::Pexels => config::provider_key(PEXELS.variable).is_some(),
            Self::Groq => self.given(),
        }
    }
}

/// What a card says at all times: what it costs, and what leaves the computer.
type Lines<'a> = [&'a str; 2];

const HIGGSFIELD: Lines<'_> = [
    "Makes pictures and video with credits from your plan. You see the price first.",
    "Your prompts and start images go to Higgsfield.",
];

/// What the menu of a connected card can do.
#[derive(Clone, Copy, PartialEq)]
enum Act {
    Check,
    SignIn,
    Anywhere,
    Disconnect,
}

/// A row of that menu: its sign and words, what it does, and whether it can now.
type MenuRow = (Icon, &'static str, Act, bool);

#[derive(Default)]
pub(super) struct Connections {
    pub(super) open: bool,
    /// When it was first drawn since it opened.
    drawn: Option<Instant>,
    /// The agents in the order their cards keep while the window is open, each with whether it is
    /// on this computer.
    agents: Vec<(AgentKind, bool)>,
    /// The agents that are not on this computer show too.
    all: bool,
    /// The card whose terms show.
    terms: Option<Card>,
    /// Scroll to this card once it is laid out.
    reveal: Option<Card>,
    /// The key that opened or closed this card's terms pressed a button that is gone. The next one
    /// takes the focus, so the keyboard goes on from there.
    focus: Option<Card>,
    /// Agents whose terms the person agreed to and whose check has not passed yet.
    asked: HashSet<AgentKind>,
    /// The same for Higgsfield.
    pub(super) higgsfield_asked: bool,
    keys: [KeyForm; 2],
    anywhere: HashMap<AgentKind, Anywhere>,
    /// Groq came or went, so what turns speech into text did too.
    speech_changed: bool,
}

#[derive(Default)]
struct KeyForm {
    /// The key being typed; cleared once it is saved.
    text: String,
    /// The key its service is being asked about. An answer about any other one is ignored.
    checking: Option<String>,
    problem: Option<String>,
}

/// "Use in any folder" on an agent's card, while it is open.
#[derive(Default)]
struct Anywhere {
    /// What the agent's own settings hold; `None` until they are read.
    plan: Option<Result<Everywhere, String>>,
    working: bool,
    problem: Option<String>,
}

impl Connections {
    /// Shows the terms of `card`, or of none. A key check belongs to the terms it was started from.
    fn show_terms(&mut self, card: Option<Card>) {
        self.terms = card;
        for form in &mut self.keys {
            form.checking = None;
            form.problem = None;
        }
    }

    /// The person agreed to use `kind` and its check has not passed yet.
    pub(super) fn asks(&self, kind: AgentKind) -> bool {
        self.asked.contains(&kind)
    }

    pub(super) fn anywhere_read(
        &mut self,
        kind: AgentKind,
        plan: Result<Everywhere, String>,
        problem: Option<String>,
    ) {
        // Gone when the agent was disconnected meanwhile.
        if let Some(row) = self.anywhere.get_mut(&kind) {
            *row = Anywhere {
                plan: Some(plan),
                working: false,
                problem,
            };
        }
    }
}

impl Services {
    /// Opens the window, at `card` with its terms showing unless it is already connected. Looks for
    /// the agents' programs and starts none.
    pub(crate) fn open_connections(&mut self, card: Option<Card>) {
        if let Ok(config) = config::Config::load() {
            self.adopt(config);
        }
        // ponytail: a few hundred file lookups on the UI thread, about a millisecond; a worker if
        // PATH ever holds a slow network folder.
        let mut agents: Vec<_> = AgentKind::ALL
            .into_iter()
            .map(|kind| (kind, agent::installed(kind, &self.config)))
            .collect();
        agents.sort_by_key(|&(kind, installed)| {
            let place = self.connected.iter().position(|other| *other == kind);
            (place.unwrap_or(usize::MAX), !installed)
        });
        let terms = card.filter(|&card| !self.uses(card));
        self.connections.all =
            matches!(card, Some(Card::Agent(kind)) if agents.contains(&(kind, false)));
        self.connections.open = true;
        self.connections.drawn = None;
        self.connections.agents = agents;
        self.connections.reveal = card;
        self.connections.show_terms(terms);
    }

    /// The person agreed to the card's terms, or connected it earlier.
    fn uses(&self, card: Card) -> bool {
        match card {
            Card::Agent(kind) => self.connected.contains(&kind) || self.connections.asks(kind),
            Card::Higgsfield => self.uses_higgsfield(),
            Card::Key(service) => service.usable(),
        }
    }

    /// Connections or Manage skills covers the editor and takes the keyboard.
    pub(crate) fn window_open(&self) -> bool {
        self.connections.open || self.manage_skills
    }

    /// For documentation captures: the window has faded in and scrolled to its card, and nothing in
    /// it is still being checked.
    pub(crate) fn connections_ready(&self) -> bool {
        let settle = Duration::from_millis(300);
        !self.connections.open
            || (self
                .connections
                .drawn
                .is_some_and(|at| at.elapsed() > settle)
                && self.agent_checks.idle()
                && (!self.uses_higgsfield()
                    || (self.generate.readiness.is_some() && !self.generate.checking)))
    }

    /// Draws the window while it is open. True when what turns speech into text has changed.
    pub(crate) fn connections_window(&mut self, ctx: &egui::Context, ws: &Workspace) -> bool {
        if self.connections.open {
            let first = self.connections.drawn.is_none();
            self.connections.drawn.get_or_insert_with(Instant::now);
            // The same height whatever is open inside, so no card moves away from the pointer.
            let height = (ctx.content_rect().height() - 110.0).clamp(180.0, 700.0);
            let dialog = kit::dialog(ctx, "Connections", 800.0, |ui| {
                let mut scroll = egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .max_height(height)
                    .min_scrolled_height(height);
                if first {
                    scroll = scroll.vertical_scroll_offset(0.0);
                }
                scroll.show(ui, |ui| {
                    ui.set_width(ui.available_width() - 8.0);
                    self.cards_ui(ui, ws);
                });
            });
            if dialog.close {
                self.connections.open = false;
            }
        }
        std::mem::take(&mut self.connections.speech_changed)
    }

    fn cards_ui(&mut self, ui: &mut egui::Ui, ws: &Workspace) {
        ui.weak("Everything here is optional.");
        ui.add_space(4.0);
        ui.heading("Agents that edit when you ask");
        let here = |this: &Self, (kind, installed): (AgentKind, bool)| {
            installed || this.uses(Card::Agent(kind))
        };
        let agents = self.connections.agents.iter().copied();
        let (near, far): (Vec<_>, Vec<_>) = agents.partition(|agent| here(self, *agent));
        // With none on this computer there is nothing to put before the others.
        let all = self.connections.all || near.is_empty();
        let shown = if all {
            [&near[..], &far].concat()
        } else {
            near
        };
        grid(ui, shown.len(), |ui, index| {
            let (kind, installed) = shown[index];
            self.agent_card(ui, kind, installed, ws);
        });
        if !all && !far.is_empty() {
            let more = format!("{} more", far.len());
            if ui
                .add(kit::quiet((Icon::CARET_DOWN.size(12.0), more)))
                .clicked()
            {
                self.connections.all = true;
            }
        }
        ui.add_space(8.0);
        ui.heading("Services");
        let services = [
            Card::Higgsfield,
            Card::Key(KeyService::Pexels),
            Card::Key(KeyService::Groq),
        ];
        grid(ui, services.len(), |ui, index| match services[index] {
            Card::Key(service) => self.key_card(ui, service, ws),
            _ => self.higgsfield_card(ui),
        });
    }

    fn agent_card(&mut self, ui: &mut egui::Ui, kind: AgentKind, installed: bool, ws: &Workspace) {
        let card = Card::Agent(kind);
        let connected = self.connected.contains(&kind);
        let used = self.uses(card);
        let status = self
            .readiness(kind)
            .filter(|_| used && !self.agent_checks.checking(kind))
            .cloned();
        let chip = match &status {
            _ if !used && installed => ("Installed", TEXT_MUTED),
            // It runs whatever command config.toml names.
            _ if !used && kind == AgentKind::Acp => ("Not set up", TEXT_MUTED),
            _ if !used => ("Not installed", TEXT_MUTED),
            None => ("Checking", TEXT_MUTED),
            Some(_) if self.signed_out.contains(&kind) => ("Signed out", WARN),
            Some(status) if status.can_run() => ("Connected", OK),
            Some(status) if kind == AgentKind::Acp && !status.command_override => {
                ("Not set up", WARN)
            }
            Some(status) => (readiness_word(status.readiness), WARN),
        };
        let about = kind.about();
        let leaves = format!(
            "Your words, the edit's text and frames go to {}.",
            about.sends_to
        );
        let lines = [about.account, leaves.as_str()];
        let mut menu: Vec<MenuRow> = Vec::new();
        if used {
            let checked = status.is_some();
            menu.push((Icon::ARROWS_CLOCKWISE, "Check again", Act::Check, checked));
        }
        if connected {
            let status = status.as_ref();
            let sign_in = status.and_then(|status| sign_in_flag(status, false));
            if sign_in.is_some() {
                menu.push((Icon::USER, "Sign in", Act::SignIn, true));
            }
            if Everywhere::offers(kind) {
                menu.push((Icon::FOLDER_OPEN, "Use in any folder", Act::Anywhere, true));
            }
            let working = self.agent_busy && self.transcript.kind == Some(kind);
            menu.push((Icon::LINK_BREAK, "Disconnect", Act::Disconnect, !working));
        }
        let act = self.card(ui, card, kind.label(), Icon::ROBOT, chip, lines, &menu, |this, ui| {
            if used {
                this.used_agent_ui(ui, kind, status.as_ref(), connected);
                if this.connections.anywhere.contains_key(&kind) {
                    this.anywhere_ui(ui, kind, ws);
                }
                return;
            }
            let gets = format!(
                "Your request, this project's text and timing, and any frame it looks at go to {}. \
                 Your video files stay on this computer.",
                about.sends_to
            );
            let may = if about.own_tools {
                format!(
                    "Change this project through VeeCut, which you can undo. It also has its own \
                     tools, with the rules you set in {}.",
                    kind.label()
                )
            } else {
                "Change this project through VeeCut. You can undo it. It cannot edit other files \
                 or run other programs."
                    .into()
            };
            let terms = [
                ("Gets", gets.as_str()),
                ("May", may.as_str()),
                ("Cost", about.account),
            ];
            if this.offer_ui(ui, card, kind.label(), &terms, |_, _| true) {
                this.connections.show_terms(None);
                this.connections.asked.insert(kind);
                this.agent_checks.request(kind);
            }
        });
        match act {
            Some(Act::Check) => self.agent_checks.request(kind),
            Some(Act::SignIn) => {
                let sign_in = status.and_then(|status| sign_in_flag(&status, false));
                self.sign_in(kind, sign_in.unwrap_or_default(), ui.ctx());
            }
            Some(Act::Anywhere) => {
                let open = &mut self.connections.anywhere;
                if open.remove(&kind).is_none() {
                    open.insert(kind, Anywhere::default());
                }
            }
            Some(Act::Disconnect) => {
                let gone = self.update_config("the change", |config| config.disconnect_agent(kind));
                if gone {
                    self.forget_agent(kind);
                }
            }
            None => {}
        }
    }

    /// An agent the person agreed to use: whether it takes the requests, or what is wrong with the way
    /// out.
    fn used_agent_ui(
        &mut self,
        ui: &mut egui::Ui,
        kind: AgentKind,
        status: Option<&AgentStatus>,
        connected: bool,
    ) {
        let signed_out = self.signed_out.contains(&kind);
        let fine = !signed_out && status.is_some_and(AgentStatus::can_run);
        let mut command = None;
        if let Some(status) = status.filter(|_| !fine) {
            command = self.finding_ui(ui, status, signed_out);
        }
        let sign_in = status.filter(|_| !fine);
        let sign_in = sign_in.and_then(|status| sign_in_flag(status, signed_out));
        ui.horizontal_wrapped(|ui| {
            if let Some(command) = command
                && ui.button((Icon::COPY, "Copy command")).clicked()
            {
                ui.ctx().copy_text(command.into());
            }
            if let Some(login) = sign_in {
                let button = ui.add(kit::filled("Sign in"));
                let label = kind.label();
                let button =
                    button.on_hover_text(format!("Opens {label}'s own sign-in in a terminal"));
                if button.clicked() {
                    self.sign_in(kind, login, ui.ctx());
                }
            }
            if !fine && status.is_some() {
                let again = ui.button("Check again");
                if again.on_hover_text(kind.check_covers()).clicked() {
                    self.agent_checks.request(kind);
                }
            }
            if !connected {
                if ui.button("Cancel").clicked() {
                    self.forget_agent(kind);
                }
            } else if self.agent == Some(kind) {
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(16.0, 26.0), egui::Sense::hover());
                Icon::CHECK.paint(ui.painter(), rect.center(), OK);
                ui.label("Gets your requests");
            } else if ui
                .add_enabled(!self.agent_busy, egui::Button::new("Use this one"))
                .on_disabled_hover_text("Wait for this request to finish")
                .clicked()
            {
                self.send_notes_to(kind);
            }
        });
    }

    /// What the check of an agent found, in words, and the model picker when that is what it needs.
    /// Returns the command that installs it when it is missing.
    fn finding_ui(
        &mut self,
        ui: &mut egui::Ui,
        status: &AgentStatus,
        signed_out: bool,
    ) -> Option<&'static str> {
        let kind = status.kind;
        let label = kind.label();
        match status.readiness {
            Readiness::NotInstalled if !status.command_override => {
                let hint = kind.install_hint();
                // Antigravity has a download page and no command, so its hint is a sentence.
                if hint.ends_with('.') {
                    ui.label(hint);
                    if let Some(page) = hint.split(' ').find(|word| word.starts_with("https://")) {
                        ui.hyperlink_to("Open the download page", page);
                    }
                    return None;
                }
                ui.label(format!(
                    "{label} is not on this computer. VeeCut never runs installers. Run this in a \
                     terminal, then check again."
                ));
                code(ui, hint);
                return Some(hint);
            }
            Readiness::SignedOut => {
                ui.label(format!("{label} is signed out."));
            }
            Readiness::Ready | Readiness::Unverified if signed_out => {
                ui.label("Its last run was not signed in.");
            }
            Readiness::Ready | Readiness::Unverified => {
                ui.weak(&status.detail);
            }
            Readiness::NotInstalled | Readiness::NeedsModel | Readiness::CheckFailed => {
                ui.label(&status.detail);
                if let Some(fix) = &status.fix {
                    ui.label(fix);
                }
            }
        }
        if status.readiness == Readiness::NeedsModel {
            self.request_models(kind);
            let mut selection = self.note_settings(kind);
            self.model_combo(ui, kind, &mut selection);
            self.pick(kind, selection);
        }
        None
    }

    /// The check passed after the person agreed to the terms: from now on VeeCut uses `kind`.
    pub(super) fn finish_connect(&mut self, kind: AgentKind) {
        if !self.connections.asked.remove(&kind) {
            return;
        }
        let first = self.agent.is_none();
        if self.update_config("the connection", |config| config.connect_agent(kind)) {
            let notes = if first { " It gets your requests." } else { "" };
            self.notice = Some((format!("Connected {}.{notes}", kind.label()), false));
        } else {
            self.forget_agent(kind);
        }
    }

    /// Drops what Studio knows about an agent it no longer uses.
    fn forget_agent(&mut self, kind: AgentKind) {
        self.connections.asked.remove(&kind);
        self.connections.anywhere.remove(&kind);
        self.agent_checks.forget(kind);
        self.signing_in.remove(&kind);
        self.signed_out.remove(&kind);
        self.agents.retain(|status| status.kind != kind);
    }

    /// Registers VeeCut in the agent's own settings. Nothing is read before this is opened from the
    /// card's menu, and nothing written before its button is pressed.
    fn anywhere_ui(&mut self, ui: &mut egui::Ui, kind: AgentKind, ws: &Workspace) {
        let mut close = false;
        ui.separator();
        ui.horizontal(|ui| {
            ui.strong("Use in any folder");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                close = ui.add(kit::icon_button(Icon::X, "Close this")).clicked();
            });
        });
        if close {
            self.connections.anywhere.remove(&kind);
            return;
        }
        let row = self.connections.anywhere.entry(kind).or_default();
        if let Some(problem) = &row.problem {
            kit::finding(ui, Tone::Warn, problem, |_| {});
        }
        if row.working {
            ui.horizontal(|ui| {
                crate::theme::busy(ui);
                ui.label(if row.plan.is_none() {
                    "Reading its settings"
                } else {
                    "Changing its settings"
                });
            });
            return;
        }
        let mut change = None;
        match &row.plan {
            None => {}
            Some(Err(problem)) => {
                kit::finding(ui, Tone::Warn, problem, |_| {});
                if !ui.button("Read again").clicked() {
                    return;
                }
            }
            Some(Ok(plan)) => {
                change = entry_ui(ui, plan, &ws.root).map(|add| (plan.clone(), add));
                if change.is_none() {
                    return;
                }
            }
        }
        row.working = true;
        let (tx, root) = (self.tx.clone(), ws.root.clone());
        thread::spawn(move || {
            let problem = change.and_then(|(plan, add)| {
                let done = if add { plan.add() } else { plan.remove() };
                done.err()
            });
            let plan = Everywhere::plan(kind, &root)
                .transpose()
                .expect("only offered for agents with a plan");
            let words = |error: anyhow::Error| format!("{error:#}");
            let _ = tx.send(Event::Anywhere(
                kind,
                plan.map_err(words),
                problem.map(words),
            ));
            crate::wake();
        });
    }

    fn higgsfield_card(&mut self, ui: &mut egui::Ui) {
        use generate::Readiness;
        let card = Card::Higgsfield;
        let used = self.uses(card);
        let state = match &self.generate.readiness {
            _ if !used => ("Not connected", TEXT_MUTED),
            _ if self.generate.checking => ("Checking", TEXT_MUTED),
            None => ("Checking", TEXT_MUTED),
            Some(Readiness::Ready { .. }) => ("Connected", OK),
            Some(Readiness::NotInstalled) => ("Not installed", WARN),
            Some(Readiness::SignedOut) => ("Signed out", WARN),
            Some(Readiness::NoWorkspace) => ("Needs a workspace", WARN),
            Some(Readiness::CheckFailed(_)) => ("Check failed", WARN),
        };
        let icon = Icon::MAGIC_WAND;
        self.card(ui, card, "Higgsfield", icon, state, HIGGSFIELD, &[], |this, ui| {
            if !used {
                let terms = [
                    (
                        "Gets",
                        "Your prompt, and a start image if you add one, even to check its price.",
                    ),
                    (
                        "May",
                        "Make pictures and video in your Higgsfield account, each time you ask for one.",
                    ),
                    ("Cost", "Credits from your plan. You see the price first."),
                ];
                if this.offer_ui(ui, card, "Higgsfield", &terms, |_, _| true) {
                    this.connections.show_terms(None);
                    this.connections.higgsfield_asked = true;
                    // `generate_active` asks for the account now that it may.
                    this.generate.readiness = None;
                }
                return;
            }
            let (asked, busy) = (this.connections.higgsfield_asked, this.generate.busy());
            let mut leave = false;
            let action = this.generate.connection(ui, |ui| {
                leave = !busy
                    && if asked {
                        ui.button("Cancel").clicked()
                    } else {
                        ui.button("Disconnect")
                            .on_hover_text(
                                "VeeCut stops using it. You stay signed in to Higgsfield.",
                            )
                            .clicked()
                    };
            });
            if let Some(action) = action {
                this.account_action(action, ui.ctx());
            }
            this.generate.progress_ui(ui);
            if !asked {
                this.agents_spend_ui(ui);
            }
            if leave && asked {
                this.connections.higgsfield_asked = false;
            } else if leave {
                this.generate.quote.clear();
                this.update_config("the change", |config| config.higgsfield.connected = false);
            }
        });
    }

    /// Whether agents may spend Higgsfield credits by themselves, and what that comes to.
    fn agents_spend_ui(&mut self, ui: &mut egui::Ui) {
        let mut spend = self.config.higgsfield.agents_may_spend;
        let switched = kit::toggle_row(ui, "Agents may spend credits", &mut spend).changed();
        let limits = self.config.higgsfield_limits();
        ui.weak(if spend {
            format!(
                "Up to {} credits a job and {} a day, without asking you. Generate has the limits.",
                limits.per_job, limits.per_day
            )
        } else {
            "Off: an agent only tells you the price.".into()
        });
        if switched {
            self.update_config("the change", |config| {
                config.higgsfield.agents_may_spend = spend
            });
        }
    }

    /// Higgsfield answered. The first time it is ready after the person agreed to the terms, it is
    /// connected.
    pub(super) fn higgsfield_checked(&mut self) {
        if self.connections.higgsfield_asked
            && matches!(
                self.generate.readiness,
                Some(generate::Readiness::Ready { .. })
            )
        {
            self.connections.higgsfield_asked = false;
            if self.update_config("the connection", |config| {
                config.higgsfield.connected = true
            }) {
                self.notice = Some(("Connected Higgsfield.".into(), false));
            }
        }
    }

    fn key_card(&mut self, ui: &mut egui::Ui, service: KeyService, ws: &Workspace) {
        let card = Card::Key(service);
        let about = service.about();
        let used = self.uses(card);
        let state = if used {
            ("Connected", OK)
        } else {
            ("Not connected", TEXT_MUTED)
        };
        let lines = [about.about, about.leaves];
        let menu = [(Icon::LINK_BREAK, "Disconnect", Act::Disconnect, true)];
        let menu = if used && service.given() {
            &menu[..]
        } else {
            &[]
        };
        let act = self.card(
            ui,
            card,
            about.label,
            about.icon,
            state,
            lines,
            menu,
            |this, ui| {
                if !used {
                    let terms = [("Gets", about.gets), ("Cost", about.cost)];
                    if this.offer_ui(ui, card, about.label, &terms, |this, ui| {
                        this.key_field(ui, service)
                    }) {
                        this.check_key(service);
                    }
                } else if !service.given() {
                    ui.weak(format!(
                        "Uses the {} already set on this computer.",
                        about.variable
                    ));
                }
            },
        );
        if act == Some(Act::Disconnect) {
            match config::remove_key(&ws.root, about.variable) {
                Ok(()) => {
                    self.key_changed(service);
                    self.notice = Some((about.without.into(), false));
                }
                Err(error) => {
                    self.notice = Some((format!("Could not remove the key: {error:#}"), true));
                }
            }
        }
    }

    /// Where to get a key, and the field for it. True when there is one to ask about.
    fn key_field(&mut self, ui: &mut egui::Ui, service: KeyService) -> bool {
        let about = service.about();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.label("Get a key at");
            ui.hyperlink_to(about.site[0], about.site[1]);
            ui.label("and paste it here.");
        });
        let form = &mut self.connections.keys[service as usize];
        let checking = form.checking.is_some();
        let field = ui.add_enabled(
            !checking,
            egui::TextEdit::singleline(&mut form.text)
                .password(true)
                .hint_text(format!("{} key", about.label))
                .desired_width(f32::INFINITY),
        );
        if checking {
            ui.horizontal(|ui| {
                crate::theme::busy(ui);
                ui.label(format!("Asking {} about the key", about.label));
            });
        } else if let Some(problem) = &form.problem {
            kit::finding(ui, Tone::Warn, problem, |_| {});
        }
        ui.small("Kept in this workspace's .env file, which is never shared.");
        let ready = !checking && !form.text.trim().is_empty();
        if ready && field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
            self.check_key(service);
        }
        ready
    }

    /// Asks the service about the typed key, off the UI thread.
    fn check_key(&mut self, service: KeyService) {
        let about = service.about();
        let form = &mut self.connections.keys[service as usize];
        let key = form.text.trim().to_owned();
        if !config::valid_key(&key) {
            form.problem = Some(format!(
                "That does not look like a {} key. Copy it again from {}.",
                about.label, about.site[0]
            ));
            return;
        }
        form.problem = None;
        form.checking = Some(key.clone());
        let tx = self.tx.clone();
        thread::spawn(move || {
            let accepted = (about.check)(&key).map_err(|error| format!("{error:#}"));
            let _ = tx.send(Event::Key(service, key, accepted));
            crate::wake();
        });
    }

    /// Saves a key its service accepted. An answer after Cancel, or about another key, changes
    /// nothing.
    pub(super) fn key_checked(
        &mut self,
        root: &Path,
        service: KeyService,
        key: &str,
        accepted: Result<bool, String>,
    ) {
        let KeyAbout { label, site, .. } = service.about();
        let form = &mut self.connections.keys[service as usize];
        if form.checking.as_deref() != Some(key) {
            return;
        }
        form.checking = None;
        let saved = match accepted {
            Ok(true) => config::save_key(root, service.about().variable, key).map_err(|error| {
                format!("{label} accepted the key, but VeeCut could not save it: {error:#}")
            }),
            Ok(false) => Err(format!(
                "{label} did not accept that key. Copy it again from {}.",
                site[0]
            )),
            Err(error) => Err(format!(
                "Could not reach {label} ({error}). Check your internet connection, then try again."
            )),
        };
        match saved {
            Ok(()) => {
                form.text.clear();
                self.connections.show_terms(None);
                self.key_changed(service);
                self.notice = Some((format!("Connected {label}."), false));
            }
            Err(problem) => form.problem = Some(problem),
        }
    }

    /// A key came or went. Which program turns speech into text follows Groq's key again, whatever
    /// config.toml pinned before.
    fn key_changed(&mut self, service: KeyService) {
        if service != KeyService::Groq {
            return;
        }
        if self.config.transcribe.provider != "auto" {
            self.update_config("how speech is turned into text", |config| {
                config.transcribe.provider = "auto".into();
            });
        }
        self.connections.speech_changed = true;
    }

    /// One card: its sign and name, its state at the right, what it costs and what leaves the
    /// computer, then `add`. The terms say more, so they take the place of the two lines. Gives what
    /// was chosen in the menu beside the state.
    #[expect(clippy::too_many_arguments, reason = "each is one part of the card")]
    fn card(
        &mut self,
        ui: &mut egui::Ui,
        card: Card,
        name: &str,
        icon: Icon,
        (word, color): (&str, egui::Color32),
        lines: Lines<'_>,
        menu: &[MenuRow],
        add: impl FnOnce(&mut Self, &mut egui::Ui),
    ) -> Option<Act> {
        let terms = self.connections.terms == Some(card);
        let mut act = None;
        let shown = egui::Frame::new()
            .fill(BG_PANEL)
            .corner_radius(CARD_RADIUS)
            .inner_margin(PANEL_MARGIN)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                // The column is justified, which would stretch the buttons and the words.
                let inside = egui::UiBuilder::new().id_salt(name);
                let inside = inside.layout(egui::Layout::top_down(egui::Align::Min));
                ui.scope_builder(inside, |ui| {
                    ui.horizontal(|ui| {
                        let side = egui::Vec2::splat(28.0);
                        let (tile, _) = ui.allocate_exact_size(side, egui::Sense::hover());
                        ui.painter().rect_filled(tile, RADIUS, BG_RAISED);
                        icon.paint(ui.painter(), tile.center(), TEXT);
                        ui.heading(name);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if !menu.is_empty() {
                                let more = format!("More for {name}");
                                let more = ui.add(kit::icon_button(Icon::DOTS_THREE, &more));
                                act = kit::menu(&more, |ui| menu_ui(ui, menu)).flatten();
                            }
                            ui.label(egui::RichText::new(word).small().color(color));
                            let (dot, _) = ui
                                .allocate_exact_size(egui::Vec2::splat(8.0), egui::Sense::hover());
                            ui.painter().circle_filled(dot.center(), 3.5, color);
                        });
                    });
                    if !terms {
                        let used = self.uses(card);
                        ui.scope(|ui| {
                            if !used {
                                // Room for two lines of each, so cards side by side line up.
                                let line = |style| ui.text_style_height(&style);
                                let both =
                                    line(egui::TextStyle::Body) + line(egui::TextStyle::Small);
                                ui.set_min_height(2.0 * both + 4.0);
                            }
                            ui.spacing_mut().item_spacing.y = 2.0;
                            let [cost, leaves] = lines;
                            ui.label(cost);
                            ui.label(egui::RichText::new(leaves).small().color(TEXT_MUTED));
                        });
                    }
                    add(self, ui);
                });
            });
        if self.connections.reveal == Some(card) && !ui.is_sizing_pass() {
            self.connections.reveal = None;
            ui.scroll_to_rect_animation(
                shown.response.rect,
                Some(egui::Align::Center),
                egui::style::ScrollAnimation::none(),
            );
        }
        act
    }

    /// Whether `button`, which opens or closes the terms of `card`, was pressed. Hands the keyboard
    /// on to the button that takes its place.
    fn pressed(&mut self, card: Card, button: &egui::Response) -> bool {
        if self
            .connections
            .focus
            .take_if(|other| *other == card)
            .is_some()
        {
            button.request_focus();
        }
        if button.clicked() && !button.clicked_by(egui::PointerButton::Primary) {
            self.connections.focus = Some(card);
        }
        button.clicked()
    }

    /// What a card offers before it is connected: Connect, which only opens `terms`, and under
    /// them the button that starts something. `extra` draws what that button needs and says
    /// whether it is there. True when the person agreed.
    fn offer_ui(
        &mut self,
        ui: &mut egui::Ui,
        card: Card,
        name: &str,
        terms: &[(&str, &str)],
        extra: impl FnOnce(&mut Self, &mut egui::Ui) -> bool,
    ) -> bool {
        let agree = format!("Connect {name}");
        if self.connections.terms != Some(card) {
            let connect = ui.button("Connect");
            connect.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &agree));
            if self.pressed(card, &connect) {
                self.connections.show_terms(Some(card));
            }
            return false;
        }
        for &(lead, text) in terms {
            ui.horizontal_top(|ui| {
                ui.scope(|ui| {
                    ui.set_width(30.0);
                    ui.weak(lead);
                });
                ui.add(egui::Label::new(text).wrap());
            });
        }
        let ready = extra(self, ui);
        ui.horizontal(|ui| {
            let agreed = ui.add_enabled(ready, kit::filled(agree)).clicked();
            // Focused rather than the button that agrees, so a key pressed twice agrees to nothing.
            let cancel = ui.button("Cancel");
            if self.pressed(card, &cancel) {
                self.connections.show_terms(None);
            }
            agreed
        })
        .inner
    }
}

/// The agent's settings file, the entry for it, and what can be done: `Some(true)` to add it,
/// `Some(false)` to remove it.
fn entry_ui(ui: &mut egui::Ui, plan: &Everywhere, root: &Path) -> Option<bool> {
    let label = plan.kind.label();
    ui.weak(plan.file.display().to_string());
    code(ui, &plan.entry);
    let mut change = None;
    match &plan.state {
        EntryState::Different => {
            ui.label(format!(
                "{label} has its own veecut entry; VeeCut leaves it alone."
            ));
        }
        EntryState::Unreadable => {
            ui.label("VeeCut could not read this file, so it leaves it alone.");
        }
        EntryState::Absent if plan.commands.is_none() => {
            ui.label("Paste this into the file above.");
            if ui.button("Copy").clicked() {
                ui.ctx().copy_text(plan.entry.clone());
            }
        }
        EntryState::Absent => {
            if ui.button(format!("Add to {label}")).clicked() {
                change = Some(true);
            }
        }
        EntryState::Ours { workspace } => {
            let elsewhere = workspace
                .as_deref()
                .filter(|workspace| !same_folder(workspace, root));
            match elsewhere {
                Some(other) => ui.label(format!(
                    "{label} finds VeeCut now, with the videos in {}.",
                    other.display()
                )),
                None => ui.label(format!("{label} finds VeeCut now.")),
            };
            if plan.commands.is_none() {
                ui.label("To undo this, delete the entry from the file above.");
                return None;
            }
            ui.horizontal_wrapped(|ui| {
                if elsewhere.is_some() && ui.button("Use this workspace").clicked() {
                    change = Some(true);
                }
                if ui.button("Remove").clicked() {
                    change = Some(false);
                }
            });
        }
    }
    change
}

fn same_folder(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

/// `count` cards in one column, or in two that stack on their own, so a card that opens moves only
/// the ones under it.
fn grid(ui: &mut egui::Ui, count: usize, mut card: impl FnMut(&mut egui::Ui, usize)) {
    let gap = ui.spacing().item_spacing.x;
    let columns = if ui.available_width() < 2.0 * CARD_WIDTH + gap {
        1
    } else {
        2
    };
    ui.columns(columns, |columns| {
        for index in 0..count {
            let column = &mut columns[index % columns.len()];
            column.spacing_mut().item_spacing.y = gap;
            column.scope(|ui| {
                ui.reset_style();
                card(ui, index);
            });
        }
    });
}

fn menu_ui(ui: &mut egui::Ui, rows: &[MenuRow]) -> Option<Act> {
    let mut act = None;
    for &(icon, words, does, now) in rows {
        ui.add_enabled_ui(now, |ui| {
            if kit::menu_row(ui, icon, words, "").clicked() {
                act = Some(does);
            }
        });
    }
    act
}

/// A command or a file entry, to read or copy.
fn code(ui: &mut egui::Ui, text: &str) {
    egui::Frame::new()
        .fill(BG_APP)
        .corner_radius(6)
        .inner_margin(egui::Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(
                egui::Label::new(egui::RichText::new(text).monospace())
                    .wrap()
                    .selectable(true),
            );
        });
}

#[cfg(all(test, unix))]
pub(super) mod tests {
    use std::{fs, os::unix::fs::PermissionsExt as _, path::PathBuf, process::Command};

    use super::*;

    const CHILD: &str = "VEECUT_TEST_CONNECTIONS";

    /// Runs the calling test again, by its `module_path!()` and name, in a process with a home, keys
    /// and programs of its own. True in that process. Every program is a fake that notes in
    /// `~/started` how it was started.
    pub(crate) fn isolated(module: &str, test: &str) -> bool {
        if std::env::var_os(CHILD).is_some() {
            return true;
        }
        let home = tempfile::tempdir().unwrap();
        let programs = home.path().join("programs");
        fs::create_dir(&programs).unwrap();
        for name in [
            "agy",
            "claude",
            "codex",
            "gemini",
            "hermes",
            "higgsfield",
            "omp",
            "opencode",
            "veecut",
        ] {
            let program = programs.join(name);
            let script = r#"#!/bin/sh
echo "${0##*/} $*" >> "$HOME/started"
case "${0##*/} $1 $2" in
"claude auth status") echo '{"loggedIn":true}' ;;
"claude mcp add") echo '{"mcpServers":{"veecut":{"command":"'"$7"'","args":["mcp"]}}}' > "$HOME/.claude.json" ;;
"claude mcp remove") echo '{}' > "$HOME/.claude.json" ;;
"codex login status") echo 'Logged in using ChatGPT' >&2 ;;
*) exit 1 ;;
esac
"#;
            fs::write(&program, script).unwrap();
            fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        }
        // The skill catalog would come from the network.
        fs::write(
            home.path().join("config.toml"),
            "[skills]\nauto_sync_hours = 0\n",
        )
        .unwrap();
        let module = module.split_once("::").unwrap().1;
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                &format!("{module}::{test}"),
                "--nocapture",
                "--test-threads=1",
            ])
            .env_clear()
            .env(CHILD, "1")
            .env("HOME", home.path())
            .env("VEECUT_HOME", home.path())
            .env("PATH", &programs)
            .current_dir(home.path())
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && said.contains("1 passed"),
            "{said}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        false
    }

    /// Connections over an empty editor, at first in the smallest window at Large text.
    struct Window {
        size: egui::Vec2,
        ctx: egui::Context,
        ws: Workspace,
        services: Services,
    }

    impl Window {
        fn new() -> Self {
            let ctx = egui::Context::default();
            crate::theme::apply(&ctx);
            crate::theme::set_motion(&ctx, true);
            ctx.enable_accesskit();
            let ws = Workspace::init(&home().join("videos")).unwrap();
            let services = Services::new(&ws.root);
            Self {
                size: egui::vec2(738.0, 492.0),
                ctx,
                ws,
                services,
            }
        }

        /// Draws a frame as if Generate were open behind the window. Returns everything with a name,
        /// and its middle.
        fn frame(&mut self, events: Vec<egui::Event>) -> Vec<(String, egui::Pos2)> {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, self.size)),
                events,
                ..Default::default()
            };
            let output = self.ctx.run_ui(input, |ui| {
                self.services.poll(ui.ctx(), &self.ws);
                self.services.generate_active(ui.ctx(), &self.ws, true);
                self.services.connections_window(ui.ctx(), &self.ws);
            });
            let parts = crate::testing::parts(&output);
            output.drop_without_applying_deltas();
            let named = parts.into_iter().filter(|part| part.enabled);
            named.map(|part| (part.name, part.rect.center())).collect()
        }

        fn click(&mut self, label: &str) {
            // Measuring the window and scrolling to the card it was opened at take three frames.
            for _ in 0..3 {
                self.frame(vec![]);
            }
            let texts = self.frame(vec![]);
            let found = texts.iter().rev().find(|(text, _)| text == label);
            let pos = found
                .unwrap_or_else(|| panic!("nothing is called {label}: {texts:?}"))
                .1;
            for pressed in [true, false] {
                let button = egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                };
                self.frame(vec![egui::Event::PointerMoved(pos), button]);
            }
        }

        /// Chooses `label` in the menu of the card called `card`.
        fn choose(&mut self, card: &str, label: &str) {
            self.click(&format!("More for {card}"));
            self.click(label);
        }

        fn press(&mut self, key: egui::Key) {
            for pressed in [true, false] {
                self.frame(vec![egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }]);
            }
        }

        fn wait_for(&mut self, label: &str) {
            let start = Instant::now();
            while !self.frame(vec![]).iter().any(|(text, _)| text == label) {
                assert!(start.elapsed() < Duration::from_secs(20), "no {label}");
                thread::sleep(Duration::from_millis(5));
            }
        }

        fn connect(&mut self, kind: AgentKind) {
            self.services.open_connections(Some(Card::Agent(kind)));
            self.click(&format!("Connect {}", kind.label()));
            let start = Instant::now();
            while !self.services.connected.contains(&kind) {
                assert!(start.elapsed() < Duration::from_secs(20));
                self.frame(vec![]);
                thread::sleep(Duration::from_millis(5));
            }
        }
    }

    fn home() -> PathBuf {
        std::env::var_os("HOME").unwrap().into()
    }

    fn started() -> Vec<String> {
        let log = fs::read_to_string(home().join("started")).unwrap_or_default();
        log.lines().map(str::to_owned).collect()
    }

    #[test]
    fn nothing_starts_before_its_terms_are_agreed_to() {
        if !isolated(
            module_path!(),
            "nothing_starts_before_its_terms_are_agreed_to",
        ) {
            return;
        }
        let mut window = Window::new();
        let agents = AgentKind::ALL.into_iter().map(Card::Agent);
        let services = [KeyService::Pexels, KeyService::Groq].map(Card::Key);
        for card in agents.chain([Card::Higgsfield]).chain(services) {
            window.services.open_connections(Some(card));
            assert_eq!(window.services.connections.terms, Some(card));
            window.click("Cancel");
            assert_eq!(window.services.connections.terms, None, "{card:?}");
        }
        // Connect only shows what the button under it would agree to, also for a key held too long.
        window.services.open_connections(None);
        let first = window.services.connections.agents[0].0.label();
        let connect = format!("Connect {first}");
        window.click(&connect);
        assert!(window.services.connections.terms.is_some());
        window.click("Close");
        assert!(!window.services.window_open());
        window.services.open_connections(None);
        window.wait_for(&connect);
        // Past the cross that closes the window.
        window.press(egui::Key::Tab);
        window.press(egui::Key::Tab);
        for open in [true, false, true, false] {
            window.press(egui::Key::Enter);
            assert_eq!(window.services.connections.terms.is_some(), open);
        }

        assert_eq!(started(), Vec::<String>::new());
        assert_eq!(window.services.agent, None);
        assert!(window.services.agents.is_empty());
        assert_eq!(config::Config::load().unwrap().agent.connected(), []);
    }

    #[test]
    fn an_agent_that_can_run_is_connected_and_the_first_gets_the_notes() {
        if !isolated(
            module_path!(),
            "an_agent_that_can_run_is_connected_and_the_first_gets_the_notes",
        ) {
            return;
        }
        let saved = || config::Config::load().unwrap();
        let mut window = Window::new();
        window.connect(AgentKind::Claude);
        window.connect(AgentKind::Codex);
        let both = [AgentKind::Claude, AgentKind::Codex];
        assert_eq!(saved().agent.connected(), both);
        assert_eq!(saved().default_agent(), Some(AgentKind::Claude));
        assert_eq!(started(), ["claude auth status", "codex login status"]);

        window.click("Use this one");
        assert_eq!(saved().default_agent(), Some(AgentKind::Codex));
        assert_eq!(window.services.agent, Some(AgentKind::Codex));

        // `veecut connect` in a terminal counts the next time the window opens.
        let mut config = saved();
        config.connect_agent(AgentKind::Gemini);
        config.save().unwrap();
        window.services.open_connections(None);
        assert!(window.services.agent_checks.checking(AgentKind::Gemini));
        config.disconnect_agent(AgentKind::Gemini);
        config.save().unwrap();

        for (gone, left) in [
            (AgentKind::Claude, vec![AgentKind::Codex]),
            (AgentKind::Codex, vec![]),
        ] {
            window.services.open_connections(Some(Card::Agent(gone)));
            window.choose(gone.label(), "Disconnect");
            assert_eq!(saved().agent.connected(), left);
            assert_eq!(saved().default_agent(), left.first().copied());
            assert_eq!(window.services.agents.len(), left.len());
        }
        assert_eq!(window.services.agent, None);
        assert_eq!(started().len(), 2);
    }

    #[test]
    fn an_agents_own_settings_change_only_when_asked() {
        if !isolated(
            module_path!(),
            "an_agents_own_settings_change_only_when_asked",
        ) {
            return;
        }
        let mut window = Window::new();
        window.size = egui::vec2(1440.0, 1000.0);
        window.connect(AgentKind::Claude);
        window.choose("Claude Code", "Use in any folder");
        window.wait_for("Add to Claude Code");
        let settings = home().join(".claude.json");
        assert!(!settings.exists());
        assert_eq!(started(), ["claude auth status"]);

        window.click("Add to Claude Code");
        window.wait_for("Remove");
        assert!(settings.exists());
        window.click("Remove");
        window.wait_for("Add to Claude Code");
        assert_eq!(fs::read_to_string(settings).unwrap(), "{}\n");

        // An entry VeeCut did not write is not its to change.
        let own = r#"{"mcpServers":{"veecut":{"command":"/other/tool"}}}"#;
        fs::write(home().join(".claude.json"), own).unwrap();
        window.choose("Claude Code", "Disconnect");
        window.connect(AgentKind::Claude);
        window.choose("Claude Code", "Use in any folder");
        window.wait_for("Claude Code has its own veecut entry; VeeCut leaves it alone.");
        let texts = window.frame(vec![]);
        assert!(
            !texts
                .iter()
                .any(|(text, _)| text == "Remove" || text.starts_with("Add to"))
        );
    }

    #[test]
    fn a_key_is_kept_once_its_service_accepts_it_until_disconnect() {
        if !isolated(
            module_path!(),
            "a_key_is_kept_once_its_service_accepts_it_until_disconnect",
        ) {
            return;
        }
        let mut window = Window::new();
        let root = window.ws.root.clone();
        let others = "# Keys\nGROQ_API_KEY=gsk_other\n";
        fs::write(root.join(".env"), others).unwrap();
        let service = KeyService::Pexels;
        window
            .services
            .open_connections(Some(Card::Key(KeyService::Pexels)));
        let mut answer = |asked: &str, about: &str, accepted| {
            window.services.connections.keys[service as usize].checking = Some(asked.into());
            window
                .services
                .key_checked(&root, service, about, Ok(accepted));
            service.usable()
        };
        assert!(!answer("px_new", "px_new", false), "a refused key");
        assert!(!answer("px_new", "px_old", true), "an answer about another");
        assert!(answer("px_new", "px_new", true));
        assert_eq!(
            fs::read_to_string(root.join(".env")).unwrap(),
            format!("{others}PEXELS_API_KEY=px_new\n")
        );
        window.services.open_connections(Some(Card::Key(service)));
        window.choose("Pexels", "Disconnect");
        assert!(!service.usable());
        assert_eq!(fs::read_to_string(root.join(".env")).unwrap(), others);
    }
}
