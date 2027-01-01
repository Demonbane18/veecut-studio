//! Runs a coding agent headless inside a workspace. Agent specs own command and readiness
//! policy; protocol states turn wire events into the shared output and run outcome.

mod acp;
mod antigravity;
mod claude;
mod codex;
mod decode;
mod everywhere;
mod free_hand;
mod gemini;
mod grok;
mod hermes;
mod keys;
mod models;
mod oh_my_pi;
mod opencode;
mod picks;
mod process;
mod prompt;
mod protocol;
mod qwen;
mod readiness;
mod spec;

use std::fmt;
use std::fmt::Write as _;
use std::io::{self, IsTerminal};
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::time::Duration;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::project::PROJECT_FILE;
use crate::workspace::Workspace;

pub use decode::{Output, PlanItem, PlanState, StepKind};
pub use everywhere::{Commands, EntryState, Everywhere};
pub use keys::{Provider, forget_keys};
pub use models::{
    EffortChoice, ModelChoice, ModelCost, efforts, known_models, lists_models, models,
};
use picks::Picks;
pub use picks::names_it;
pub(crate) use process::{Group, find_program, spawn_group};
use process::{Leash, Spawn, agent_command, launch};
pub use process::{Stop, end_with_the_run};
pub use prompt::{NoteAnnotation, NoteSection, SelectedItem, format_timecode, studio_prompt};
use protocol::{Decoder, Protocol, acp::Setup};
pub use readiness::{AgentStatus, Readiness, detect, installed};
pub use spec::About;
use spec::Scope;

/// A coding agent VeeCut can drive. Written everywhere as its [`AgentKind::name`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AgentKind {
    OpenCode,
    Claude,
    Codex,
    Antigravity,
    Gemini,
    Grok,
    Qwen,
    Hermes,
    OhMyPi,
    Acp,
    /// OpenCode on the models of a provider the person has a key for.
    Key(Provider),
}

impl Serialize for AgentKind {
    fn serialize<S: serde::Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        to.serialize_str(self.name())
    }
}

impl<'de> Deserialize<'de> for AgentKind {
    fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let name = String::deserialize(from)?;
        Self::from_name(&name)
            .ok_or_else(|| serde::de::Error::custom(format!("unknown agent {name:?}")))
    }
}

/// Stands for the prompt in agent commands, including overrides in config.toml.
const PROMPT: &str = "{prompt}";

/// The one MCP server a Claude run may load: `veecut mcp`, as the workspace's opencode.json
/// registers it for OpenCode. It gets [`AGENT_RUN_ENV`] by name, because an agent need not pass
/// its own environment on.
const VEECUT_MCP_JSON: &str = r#"{"mcpServers":{"veecut":{"command":"veecut","args":["mcp"],"env":{"VEECUT_AGENT_RUN":"1"}}}}"#;

/// The same server for Codex, as a `-c` override: Codex runs with `--ignore-user-config`, so
/// nothing else registers it. The tools are pre-approved like Claude's `mcp__veecut` rule,
/// because an `exec` run has nobody to ask.
const CODEX_VEECUT_MCP: &str = r#"mcp_servers.veecut={command="veecut",args=["mcp"],env={VEECUT_AGENT_RUN="1"},default_tools_approval_mode="approve"}"#;

/// The Antigravity model available on a free Google account.
pub const ANTIGRAVITY_DEFAULT_MODEL: &str = "gemini-4-hydrogen-medium";

const ANTIGRAVITY_HYDROGEN: [&str; 4] = [
    ANTIGRAVITY_DEFAULT_MODEL,
    "gemini-4-hydrogen-low",
    "gemini-4-hydrogen-high",
    "gemini-4-hydrogen-xhigh",
];
const ANTIGRAVITY_SETTINGS: &str = ".gemini/antigravity-cli/settings.json";
const ANTIGRAVITY_ALLOW_FIX: &str =
    r#"Add "command(veecut)" to permissions.allow in ~/.gemini/antigravity-cli/settings.json."#;
const ANTIGRAVITY_SIGN_IN: &str = "Run agy once to sign in.";

/// The Claude Code effort choice that turns on ultracode: `--effort max`, the `ultracode`
/// setting, and `Workflow` among the allowed tools.
pub const ULTRACODE: &str = "ultracode";

/// Which model and effort an agent runs with. `None` leaves the choice to the agent's CLI,
/// except for models VeeCut pins in [`AgentKind::default_model`] and for OpenCode, which then
/// gets one of its free models that keep text private, or none at all. Callers resolve the selection
/// (usually via `Config::agent_selection`) and pass it to [`run`]. A custom command override
/// ignores it. Gemini CLI has no effort control.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Selection {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

/// Tokens and cost one run reported. `input_tokens` leaves out cached tokens, so
/// [`Usage::total_tokens`] counts every token once. [`Output::Usage`] carries running totals
/// for the call so far.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    /// Fresh input tokens (not read from or written to the prompt cache).
    pub input_tokens: u64,
    /// Output tokens, including reasoning tokens.
    pub output_tokens: u64,
    /// Prompt tokens read from or written to the cache.
    pub cached_tokens: u64,
    /// Reported or API-equivalent cost in US dollars; `Some(0.0)` is free, `None` unreported.
    pub cost_usd: Option<f64>,
    /// The selected model is available on a free plan quota, not an actual billing report.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub free_plan_quota: bool,
    /// Model turns (OpenCode steps, Codex turns, Claude `num_turns`) when reported.
    pub turns: Option<u64>,
    /// Prompt size of the run's first model request: fresh plus cached input tokens, counted
    /// once. It is the fixed context the agent loads before any work, not a total. `None` when
    /// the agent does not report it (Gemini, custom commands, or a Codex session file that
    /// cannot be read).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_request_input_tokens: Option<u64>,
    /// Current context occupancy, not cumulative billed tokens (ACP's `usage_update.used`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_tokens: Option<u64>,
    /// Context window capacity when the agent reports it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_capacity: Option<u64>,
    /// The model that answered last, as the agent calls it. An agent can go on with another one
    /// than was asked for. `None` when it does not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

impl Usage {
    /// Input, output and cached tokens, each counted once.
    pub fn total_tokens(&self) -> u64 {
        self.input_tokens + self.output_tokens + self.cached_tokens
    }

    /// One line for a person, such as `42 s, 61k tokens, free`. Cost shows only when reported;
    /// tokens only when counted.
    pub fn summary(&self, seconds: f64) -> String {
        let seconds = seconds.max(0.0).round() as u64;
        let mut parts = vec![if seconds < 60 {
            format!("{seconds} s")
        } else {
            format!("{} min {} s", seconds / 60, seconds % 60)
        }];
        let tokens = self.total_tokens();
        if tokens > 0 {
            parts.push(format!(
                "{} tokens",
                match tokens {
                    0..1_000 => tokens.to_string(),
                    1_000..10_000 => format!("{:.1}k", tokens as f64 / 1e3),
                    10_000..999_500 => format!("{}k", (tokens + 500) / 1_000),
                    _ => format!("{:.1}M", tokens as f64 / 1e6),
                }
            ));
        }
        if tokens == 0
            && let Some(used) = self.context_tokens
        {
            parts.push(match self.context_capacity {
                Some(size) => format!("context {used}/{size} tokens"),
                None => format!("{used} context tokens"),
            });
        }
        match self.cost_usd {
            Some(cost) if cost <= 0.0 => parts.push("free".into()),
            Some(cost) if cost < 0.01 => parts.push(format!("${cost:.3}")),
            Some(cost) => parts.push(format!("${cost:.2}")),
            None if self.free_plan_quota => parts.push("free plan quota available".into()),
            None => {}
        }
        parts.join(", ")
    }

    /// Two attempts of one call added up, `later` last, for the running total of
    /// [`run_with_fallback`]. An attempt that used no tokens failed at its first request and adds
    /// nothing, so the other keeps its own cost, first request and quota note. When both used
    /// tokens, tokens and turns add and the cost is unknown, because the figures can be of
    /// different kinds (Claude's is an API-equivalent estimate); the first request and the quota
    /// note are `later`'s, the agent that went on with the work.
    fn plus(&self, later: &Usage) -> Usage {
        if self.total_tokens() == 0 && self.context_tokens.is_none() {
            return later.clone();
        }
        if later.total_tokens() == 0 && later.context_tokens.is_none() {
            return self.clone();
        }
        Usage {
            input_tokens: self.input_tokens + later.input_tokens,
            output_tokens: self.output_tokens + later.output_tokens,
            cached_tokens: self.cached_tokens + later.cached_tokens,
            cost_usd: None,
            free_plan_quota: later.free_plan_quota,
            turns: match (self.turns, later.turns) {
                (Some(a), Some(b)) => Some(a + b),
                (a, b) => a.or(b),
            },
            first_request_input_tokens: later.first_request_input_tokens,
            context_tokens: later.context_tokens,
            context_capacity: later.context_capacity,
            model: later.model.clone(),
        }
    }
}

impl AgentKind {
    pub const ALL: [AgentKind; 10 + keys::COUNT] = {
        let mut all = [AgentKind::OpenCode; 10 + keys::COUNT];
        all[1] = AgentKind::Claude;
        all[2] = AgentKind::Codex;
        all[3] = AgentKind::Antigravity;
        all[4] = AgentKind::Gemini;
        all[5] = AgentKind::Grok;
        all[6] = AgentKind::Qwen;
        all[7] = AgentKind::Hermes;
        all[8] = AgentKind::OhMyPi;
        all[9] = AgentKind::Acp;
        let mut place = 0;
        while place < keys::COUNT {
            all[10 + place] = AgentKind::Key(Provider::at(place));
            place += 1;
        }
        all
    };

    /// The provider whose key it works with, for one that bills every request to a key.
    pub fn provider(self) -> Option<Provider> {
        match self {
            Self::Key(provider) => Some(provider),
            _ => None,
        }
    }

    fn spec(self) -> &'static spec::Spec {
        match self {
            Self::OpenCode => &opencode::SPEC,
            Self::Claude => &claude::SPEC,
            Self::Codex => &codex::SPEC,
            Self::Antigravity => &antigravity::SPEC,
            Self::Gemini => &gemini::SPEC,
            Self::Grok => &grok::SPEC,
            Self::Qwen => &qwen::SPEC,
            Self::Hermes => &hermes::SPEC,
            Self::OhMyPi => &oh_my_pi::SPEC,
            Self::Acp => &acp::SPEC,
            Self::Key(provider) => provider.spec(),
        }
    }

    /// Short name used in config.toml and on the command line.
    pub fn name(self) -> &'static str {
        self.spec().name
    }

    pub fn label(self) -> &'static str {
        self.spec().label
    }

    /// What to tell a person before they connect it.
    pub fn about(self) -> About {
        self.spec().about
    }

    /// Accepts the short name or the label, in any case.
    pub fn from_name(s: &str) -> Option<Self> {
        let s = s.trim().to_ascii_lowercase().replace([' ', '_'], "-");
        let s = s
            .strip_suffix("-code")
            .or_else(|| s.strip_suffix("-cli"))
            .unwrap_or(&s);
        Self::ALL
            .into_iter()
            .find(|k| k.name() == s || k.label().to_ascii_lowercase().replace([' ', '_'], "-") == s)
    }

    fn program(self) -> &'static str {
        self.spec().program
    }

    pub fn default_model(self) -> Option<&'static str> {
        self.spec().default_model
    }

    /// How to install the agent.
    pub fn install_hint(self) -> &'static str {
        (self.spec().install_hint)()
    }

    /// The agent CLI's own sign-in command, for display and copying. Antigravity and Gemini
    /// sign in when their CLI starts interactively.
    pub fn sign_in_command(self) -> &'static str {
        self.spec().sign_in
    }

    /// Qualifier for reported cost, when the amount is not a bill.
    pub fn cost_note(self) -> Option<&'static str> {
        self.spec().cost_note
    }

    /// What a readiness check proves, so a passing check is not mistaken for a working run.
    pub fn check_covers(self) -> &'static str {
        self.spec().check_covers
    }

    /// The headless command for `selection`; ACP sends its prompt separately on stdin.
    fn default_command(self, selection: &Selection) -> Vec<String> {
        (self.spec().argv)(selection)
    }

    /// Per-run environment for the agent's default command. Sign-in remains untouched.
    fn lean_env(self, scope: &Scope) -> Vec<(&'static str, String)> {
        (self.spec().env)(self, scope)
    }
}

/// Whether answer events are successive chunks instead of complete replies.
pub fn streams_answer(kind: AgentKind, custom_command: bool) -> bool {
    (!custom_command || kind.spec().protocol == Protocol::Acp) && kind.spec().streams_answer
}

impl fmt::Display for AgentKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// How [`run`] or [`run_with_fallback`] ended.
#[derive(Debug)]
pub enum Outcome {
    /// The agent exited on its own.
    Finished(ExitStatus),
    /// [`Stop::stop`] ended it, with every process it had started.
    Stopped,
}

/// Why an agent could not do the work. After any kind, [`run_with_fallback`] hands the request
/// to the next agent, but only when the project also did not change during the run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureKind {
    /// Its CLI, or the program of its custom command, is not on this computer.
    NotInstalled,
    /// Signed out, or its saved sign-in or key was rejected.
    SignedOut,
    /// A usage, rate or credit limit.
    Limit,
    /// The chosen model is not available to it.
    ModelUnavailable,
    /// The provider of its model answered with an error that has no kind of its own.
    Refused,
    /// VeeCut did not start it, because this workspace could change what the agent may do.
    Blocked,
}

/// A run that ended because the agent itself was unusable. Travels inside `anyhow::Error`;
/// find it with `error.downcast_ref::<Unavailable>()`. [`run_with_fallback`] hands the request
/// on after one only when the project also did not change during the run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unavailable {
    pub agent: AgentKind,
    pub kind: FailureKind,
    /// The next step, then the CLI's own words; 600 characters at most.
    pub message: String,
}

impl Unavailable {
    /// The one constructor: `message` is cut to 600 characters, so raw CLI text cannot flood a
    /// log line, a note row or a JSON document.
    fn new(agent: AgentKind, kind: FailureKind, message: String) -> Self {
        Unavailable {
            agent,
            kind,
            message: capped(message),
        }
    }

    /// `program`, which runs `agent`, is not on this computer.
    fn not_installed(agent: AgentKind, program: &str) -> Self {
        let label = agent.label();
        let what = match agent {
            AgentKind::Key(_) => format!("{label} runs through OpenCode ({program}), which"),
            _ => format!("{label} ({program})"),
        };
        let hint = agent.install_hint();
        Self::new(
            agent,
            FailureKind::NotInstalled,
            format!("{what} is not installed. Install it with: {hint}"),
        )
    }

    /// A failure the CLI reported: the next step for `kind` first, then the CLI's own words.
    /// `model` is the one the run asked for; `None` is the CLI's default.
    fn reported(agent: AgentKind, kind: FailureKind, model: Option<&str>, said: &str) -> Self {
        let label = agent.label();
        let mut message = match kind {
            FailureKind::NotInstalled => return Self::not_installed(agent, agent.program()),
            FailureKind::SignedOut if agent.provider().is_some() => format!(
                "{label} did not accept your key. Give VeeCut a new one with `{}`.",
                agent.sign_in_command()
            ),
            FailureKind::SignedOut if agent.spec().protocol == Protocol::Acp => {
                if agent == AgentKind::Acp {
                    format!(
                        "{label} is not signed in. Sign in with the CLI configured in [agent].acp, then try again."
                    )
                } else {
                    format!(
                        "{label} is not signed in, or its saved sign-in was rejected. Run `{}`.",
                        agent.sign_in_command()
                    )
                }
            }
            FailureKind::SignedOut => format!(
                "{label} is not signed in, or its saved sign-in was rejected. Run `veecut connect {} --login`.",
                agent.name()
            ),
            FailureKind::Limit if agent.provider().is_some() => format!(
                "Your {label} key has reached a limit or has no money left on it. Use another agent, or add money at {label}."
            ),
            FailureKind::Refused if agent.provider().is_some() => format!(
                "{label} refused the request. Look at your balance and limits there, or use another agent."
            ),
            FailureKind::Refused => format!(
                "The provider of {label}'s model refused the request. Try again, or use another agent."
            ),
            FailureKind::Blocked => format!("VeeCut did not start {label}."),
            FailureKind::Limit => format!(
                "{label} has hit a usage or rate limit. Use another agent or wait for the limit to reset."
            ),
            FailureKind::ModelUnavailable => match model {
                Some(model) => {
                    format!("{label} cannot use the model {model}. Pick another model or agent.")
                }
                None => {
                    format!("{label} cannot use its default model. Pick another model or agent.")
                }
            },
        };
        if kind == FailureKind::SignedOut {
            message.push_str(agent.spec().signed_out_note);
        }
        let _ = write!(message, " {label} said: {}", said.trim());
        Self::new(agent, kind, message)
    }
}

/// Writes [`Unavailable::message`].
impl fmt::Display for Unavailable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

/// Lets the failure travel inside `anyhow::Error`.
impl std::error::Error for Unavailable {}

/// `text` cut to 600 characters, the most a message built from raw CLI output may hold.
fn capped(mut text: String) -> String {
    if let Some((end, _)) = text.char_indices().nth(600) {
        text.truncate(end);
    }
    text
}

/// The command for a run: a configured override ignores `selection`, else use the default.
/// ACP commands run as written and receive their prompt over the protocol. Other overrides
/// use plain output, replacing `{prompt}` or appending the prompt when the marker is absent.
fn build_command(
    kind: AgentKind,
    custom: Option<&[String]>,
    selection: &Selection,
    prompt: &str,
) -> (Vec<String>, Protocol) {
    if kind.spec().protocol == Protocol::Acp {
        return (
            custom.map_or_else(|| kind.default_command(selection), <[String]>::to_vec),
            Protocol::Acp,
        );
    }
    let (mut argv, format) = match custom {
        Some(command) => (command.to_vec(), Protocol::Plain),
        None => (kind.default_command(selection), kind.spec().protocol),
    };
    match argv.iter().position(|arg| arg == PROMPT) {
        Some(i) => argv[i] = prompt.to_string(),
        None => argv.push(prompt.to_string()),
    }
    (argv, format)
}

/// Set in the environment of every agent [`run`] starts (not readiness probes), so a `veecut`
/// command the agent runs can refuse to start another agent inside the run. It is the path of the
/// file by which the command knows that the person stopped the run (see [`end_with_the_run`]), or
/// "1" for the MCP server and where there is no such file.
pub const AGENT_RUN_ENV: &str = "VEECUT_AGENT_RUN";

/// What `veecut mcp` sets [`AGENT_RUN_ENV`] to for itself when an agent VeeCut did not start calls
/// it. That agent can ask its person something, which one in a run cannot.
pub const OUTSIDE_AGENT: &str = "mcp";

/// The project a run is about, in the environment of the agent and of its MCP server, so that a
/// command which names none works on that one and not on the project that was changed last.
pub const AGENT_PROJECT_ENV: &str = "VEECUT_AGENT_PROJECT";

/// The folder of the project that the agent run around this command is about.
pub fn run_project() -> Option<PathBuf> {
    of_the_run(AGENT_PROJECT_ENV)
}

/// The workspace of a run, in the environment of its agent. A command the agent runs works in no
/// other one: what it may read and change ends at the workspace.
pub const AGENT_WORKSPACE_ENV: &str = "VEECUT_AGENT_WORKSPACE";

/// The workspace of the agent run around this command.
pub fn run_workspace() -> Option<PathBuf> {
    of_the_run(AGENT_WORKSPACE_ENV)
}

fn of_the_run(name: &str) -> Option<PathBuf> {
    let dir = std::env::var_os(name).filter(|dir| !dir.is_empty());
    dir.map(PathBuf::from).filter(|_| started_by_veecut())
}

/// What an agent is asked to do.
#[derive(Clone, Copy, Debug)]
pub struct Request<'a> {
    pub prompt: &'a str,
    /// What the person typed, which `prompt` may put more around. Only this can pick a style.
    pub words: &'a str,
    /// The project it is about, its folder or its file. None when that is for the agent to find.
    pub project: Option<&'a Path>,
    /// The agent may write files in the edit's `free-hand/` folder and run programs such as
    /// HyperFrames, held by a lock around the whole run (macOS). Only a person turns this on.
    pub free_hand: bool,
    /// Styles and skills picked beside the words. One that the words name counts too, and the rest
    /// of what is installed stays out of the agent's sight.
    pub skills: &'a [String],
    /// The model is the one the person keeps for this agent, not one named for this run. When it was
    /// one of OpenCode's free models and is gone, the run goes on with another free one.
    pub saved_model: bool,
}

impl<'a> From<&'a str> for Request<'a> {
    fn from(prompt: &'a str) -> Self {
        Self {
            prompt,
            words: prompt,
            project: None,
            free_hand: false,
            skills: &[],
            saved_model: false,
        }
    }
}

impl Request<'_> {
    /// The project's folder, as a command finds it from anywhere.
    fn folder(&self) -> Option<PathBuf> {
        let project = self.project?;
        let folder = match project.file_name() {
            Some(name) if name == PROJECT_FILE => project.parent()?,
            _ => project,
        };
        std::path::absolute(folder).ok()
    }
}

/// Whether an agent runs this command: VeeCut started that agent, or this process is the MCP
/// server, which only agents call.
pub fn in_agent_run() -> bool {
    std::env::var_os(AGENT_RUN_ENV).is_some_and(|value| !value.is_empty())
}

/// Whether VeeCut started the agent that runs this command.
pub fn started_by_veecut() -> bool {
    std::env::var_os(AGENT_RUN_ENV).is_some_and(|value| !value.is_empty() && value != OUTSIDE_AGENT)
}

/// Runs the agent with `request` in the workspace root, with the model and effort in
/// `selection`. Assistant replies and raw logs stay separate. ACP keeps its wire format even
/// with a custom command; other custom commands use plain stdout as the reply. [`Output::Usage`]
/// reports the agent's usage and cost. Blocks until the turn ends, exit or Stop; use a UI worker.
///
/// Default commands limit unrelated context where supported by their agent's spec and leave
/// sign-in untouched. A custom command gets none of that and runs as written. Per-run
/// preparation may add inline settings without editing the user's saved configuration.
/// Every agent gets [`AGENT_RUN_ENV`] (see [`run_env`]). With `request.free_hand` a default command
/// may do more, inside a lock (see [`free_hand`]); an agent that cannot be locked does not start.
///
/// A failure the CLI reports in its own error events or fields is the error instead of a bare
/// exit status: the next step first, then the CLI's words. It is [`Unavailable`] when the kind
/// is certain, as is a missing CLI. Assistant text, tool output and plain output never count.
/// The caller's Stop always gives `Ok(Outcome::Stopped)`, also when it came before the start.
///
/// A run by OpenCode's default command also ends at once with an error when OpenCode says its free
/// allowance is used up, and before anything is sent when the model is not on offer.
pub fn run(
    ws: &Workspace,
    kind: AgentKind,
    request: Request<'_>,
    selection: &Selection,
    stop: &Stop,
    on_output: &mut dyn FnMut(Output),
) -> Result<Outcome> {
    if stop.is_stopped() {
        return Ok(Outcome::Stopped);
    }
    let config = Config::load()?;
    let custom = config.agent.command(kind).filter(|cmd| !cmd.is_empty());
    if kind.program().is_empty() && custom.is_none() {
        anyhow::bail!(
            "{} is not set up. Add this to {}:\n{}",
            kind.label(),
            Config::path().display(),
            kind.install_hint()
        );
    }
    if request.free_hand {
        free_hand::check(kind, custom.is_some())?;
    }
    if kind == AgentKind::Qwen && custom.is_none() {
        qwen::check(&ws.root)?;
    }
    let name = agent_program(&config, kind);
    let mut program = find_program(name).ok_or_else(|| Unavailable::not_installed(kind, name))?;
    let mut setup = match custom {
        Some(_) => Setup::default(),
        None => {
            let (selection, program) = (selection.clone(), program.clone());
            let saved = request.saved_model;
            match unless_stopped(stop, move || setup(kind, &selection, saved, &program)) {
                Some(setup) => setup?,
                None => return Ok(Outcome::Stopped),
            }
        }
    };
    // Last, because a list of models takes a while and the person can take the key back meanwhile.
    if let AgentKind::Key(provider) = kind
        && !provider.has_key()
    {
        return Err(provider.no_key().into());
    }
    let project = request.folder();
    // Without a named project the agent works on the one that was changed last.
    let latest = match project {
        Some(_) => None,
        None => ws.resolve_project(None).ok(),
    };
    let about = project.as_deref().or(latest.as_deref());
    let picks = Picks::of(ws, request.words, about, request.skills);
    let mut prompt = picks.briefing(ws, request.free_hand);
    if request.free_hand {
        prompt.push_str(&free_hand::briefing(project.as_deref()));
    }
    // None of these has a shell here, unless with a free hand, and Grok reads AGENTS.md by itself only
    // in a folder it was told to trust.
    if custom.is_none()
        && !request.free_hand
        && matches!(
            kind,
            AgentKind::OpenCode | AgentKind::Key(_) | AgentKind::Grok | AgentKind::Qwen
        )
    {
        prompt.push_str("Read AGENTS.md in this folder first and follow it. You have no shell: where it or a skill names a `veecut` command, call VeeCut's tool for it. `veecut rules add` is `note` with rule=true. Where no tool does it, give the user the command to run.\n");
    }
    if !prompt.is_empty() {
        prompt.push('\n');
    }
    prompt.push_str(request.prompt);
    let scope = Scope {
        root: &ws.root,
        picks: &picks,
        free_hand: request.free_hand,
    };
    let (mut argv, format) = build_command(kind, custom, selection, &prompt);
    if custom.is_none() {
        (kind.spec().prepare)(&mut argv, &scope);
        if let Some(project) = &project {
            tell_server(&mut argv, project);
        }
    }
    // The model a default command runs with, named in failure messages.
    let model = match custom {
        Some(_) => None,
        None => selection
            .model
            .as_deref()
            .map(str::trim)
            .filter(|model| !model.is_empty())
            .or(kind.default_model()),
    };
    let leash = Leash::new();
    let mark = leash.as_ref().map_or_else(|| "1".into(), Leash::mark);
    let mut env = run_env(kind, custom.is_some(), &scope, mark);
    env.extend(
        project
            .iter()
            .map(|dir| (AGENT_PROJECT_ENV, dir.to_string_lossy().into_owned())),
    );
    let mut args = argv.split_off(1);
    if request.free_hand {
        env.extend(free_hand::env());
        (program, args) = free_hand::lock(ws, kind, project.as_deref(), &program, args)?;
    }
    let spawn = Spawn {
        program: &program,
        args: &args,
        root: &ws.root,
        env: &env,
    };
    let mut outcome = if format == Protocol::Acp {
        let veecut = find_program("veecut")
            .context("VeeCut's MCP server is missing. Put the veecut program on PATH.")?;
        let root = real_path(&ws.root)?;
        let veecut = std::path::absolute(veecut)?;
        let mut decoder = Decoder::new(format);
        decoder.common.agent = Some(kind);
        decoder.common.model = model.map(str::to_owned);
        setup.project = project;
        setup.free_hand = request.free_hand;
        decoder.start_acp(&root, &veecut, setup, &prompt);
        drive_decoder(&spawn, stop, decoder, on_output)
    } else {
        drive(&spawn, stop, format, model, Some(kind), on_output)
    };
    // OpenCode does not say why a provider refused. The provider itself knows about the key.
    if let AgentKind::Key(provider) = kind
        && unavailable(&outcome).is_some_and(|failure| failure.kind == FailureKind::Refused)
    {
        match unless_stopped(stop, move || provider.refuses_saved_key()) {
            Some(true) => {
                let said = "the key is not valid";
                let refused = Unavailable::reported(kind, FailureKind::SignedOut, None, said);
                outcome = Err(refused.into());
            }
            Some(false) => {}
            None => outcome = Ok(Outcome::Stopped),
        }
    }
    match (leash, &outcome) {
        (leash, Ok(Outcome::Finished(_))) => leash.into_iter().for_each(Leash::finish),
        // The first cut it was making ends with it, in a moment.
        (leash, _) => {
            drop(leash);
            let mut looks = 0..20;
            while ws.take_back() && looks.next().is_some() {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        }
    }
    outcome
}

/// What a default command that speaks ACP gets before the prompt.
fn setup(kind: AgentKind, selection: &Selection, saved: bool, program: &Path) -> Result<Setup> {
    match kind {
        AgentKind::OpenCode | AgentKind::Key(_) => opencode::setup(kind, selection, saved, program),
        AgentKind::Grok | AgentKind::Qwen => Ok(Setup {
            model: spec::chosen(selection).0.map(str::to_owned),
            ..Setup::default()
        }),
        _ => Ok(Setup::default()),
    }
}

/// What `work` gives, or nothing once `stop` is used. `work` then goes on by itself, so it has to
/// have an end of its own.
fn unless_stopped<T: Send + 'static>(
    stop: &Stop,
    work: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    if stop.is_stopped() {
        return None;
    }
    let (done, waiting) = std::sync::mpsc::channel();
    std::thread::spawn(move || done.send(work()));
    loop {
        match waiting.recv_timeout(Duration::from_millis(50)) {
            Ok(result) => return (!stop.is_stopped()).then_some(result),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) if !stop.is_stopped() => {}
            Err(_) => return None,
        }
    }
}

/// `path` as an agent sees it once it runs there. OpenCode takes a file named through a symlink
/// for one outside the workspace. Windows keeps the plain form, because many programs cannot open
/// the `\\?\` one.
fn real_path(path: &Path) -> io::Result<PathBuf> {
    if cfg!(windows) {
        std::path::absolute(path)
    } else {
        path.canonicalize()
    }
}

/// The environment [`run`] adds for an agent: a default command's lean context (see
/// [`AgentKind::lean_env`]), and [`AGENT_RUN_ENV`] and [`AGENT_WORKSPACE_ENV`] for every command,
/// custom ones included.
fn run_env(
    kind: AgentKind,
    custom: bool,
    scope: &Scope,
    mark: String,
) -> Vec<(&'static str, String)> {
    let mut env = if custom {
        Vec::new()
    } else {
        kind.lean_env(scope)
    };
    env.push((AGENT_RUN_ENV, mark));
    // A name that is no text would come out as another one, in which no command may work.
    if let Some(root) = scope.root.to_str() {
        env.push((AGENT_WORKSPACE_ENV, root.to_owned()));
    }
    env
}

/// Names the run's project to the MCP server in the arguments of a default command, which some
/// agents start without their own environment.
fn tell_server(argv: &mut [String], project: &Path) {
    // JSON text is a TOML string too.
    let project = serde_json::Value::from(project.to_string_lossy()).to_string();
    for arg in argv {
        let (is, equals) = match arg.as_str() {
            VEECUT_MCP_JSON => (r#""VEECUT_AGENT_RUN":"1""#, ':'),
            CODEX_VEECUT_MCP => (r#"VEECUT_AGENT_RUN="1""#, '='),
            _ => continue,
        };
        *arg = arg.replace(
            is,
            &format!("{is},\"{AGENT_PROJECT_ENV}\"{equals}{project}"),
        );
    }
}

/// The program [`run`] starts for `kind`: the first word of its custom command, else its CLI.
fn agent_program(config: &Config, kind: AgentKind) -> &str {
    match config
        .agent
        .command(kind)
        .filter(|command| !command.is_empty())
    {
        Some(command) => &command[0],
        None => kind.program(),
    }
}

/// [`run`], then each agent in `fallback` in order (see
/// [`crate::config::AgentConfig::fallback_for`]), each with its own saved selection
/// ([`Config::agent_selection`]). The next agent starts only when the last attempt ended
/// [`Unavailable`], `stop` was not used, the next agent is still connected and installed, and the
/// project state (every `projects/*/project.json`, the request's own project, `my-style.toml` and
/// `my-rules.md`) could be read and is
/// byte for byte what it was before that attempt, so no agent repeats another's edit. An
/// [`Output::Switched`] goes out just before each next agent starts, and [`Output::Usage`] stays
/// a running total for the whole call. Its cost is unknown once two agents used tokens, or when
/// the agent the call ends with reported no usage.
///
/// When the chain runs out, the error is the [`Unavailable`] of the last agent that was tried;
/// the earlier failures went out in [`Output::Switched`]. It is the first agent's when none of the
/// others is there. A next agent that fails before or at its start for another reason ends the call
/// with that error, which names the agent.
///
/// No agent is tried in a workspace with a link that leads to somebody's keys. That is
/// [`FailureKind::Blocked`] for `kind`.
pub fn run_with_fallback(
    ws: &Workspace,
    kind: AgentKind,
    request: Request<'_>,
    selection: &Selection,
    fallback: &[AgentKind],
    stop: &Stop,
    on_output: &mut dyn FnMut(Output),
) -> Result<Outcome> {
    // Read anew each time: the person can disconnect an agent while another one works.
    let ready = |agent: AgentKind| {
        Config::load().is_ok_and(|config| {
            config.agent.connected().contains(&agent)
                && config.agent.takes(agent, request.free_hand)
                && readiness::installed(agent, &config)
        })
    };
    let root = ws.root.clone();
    match unless_stopped(stop, move || keys::link(&root)) {
        None => return Ok(Outcome::Stopped),
        Some(None) => {}
        Some(Some(link)) => {
            let why = format!(
                "{} is a link to a place with keys, which an agent could read through it. Remove the link, then try again.",
                link.display()
            );
            return Err(Unavailable::new(kind, FailureKind::Blocked, why).into());
        }
    }
    let project = request.folder();
    fallback_loop(
        &|| project_state(ws, project.as_deref()),
        kind,
        fallback,
        stop,
        &ready,
        on_output,
        &mut |agent, emit| {
            if agent == kind {
                return run(ws, agent, request, selection, stop, emit);
            }
            let saved = Config::load()?.agent_selection(agent);
            let request = Request {
                saved_model: true,
                ..request
            };
            run(ws, agent, request, &saved, stop, emit)
        },
    )
}

/// The files that show whether an attempt changed something, with what is in them.
type ProjectState = Vec<(PathBuf, Vec<u8>)>;

/// One agent's run inside [`fallback_loop`]: the agent and where its output goes.
type Attempt<'a> = dyn FnMut(AgentKind, &mut dyn FnMut(Output)) -> Result<Outcome> + 'a;

/// The loop behind [`run_with_fallback`]. `state` reads the project, `ready` says whether an agent
/// can be next and `attempt` is one agent's run, so a test can fake them.
fn fallback_loop(
    state: &dyn Fn() -> io::Result<ProjectState>,
    first: AgentKind,
    fallback: &[AgentKind],
    stop: &Stop,
    ready: &dyn Fn(AgentKind) -> bool,
    on_output: &mut dyn FnMut(Output),
    attempt: &mut Attempt<'_>,
) -> Result<Outcome> {
    // Only a switch reads the project, so a call without a chain never does. `None` is a state
    // that could not be read, which allows no switch.
    let mut before = if fallback.is_empty() {
        None
    } else {
        state().ok()
    };
    let mut last = forward_attempt(first, None, on_output, attempt);
    // What the attempts before `last` used, and whether any of them sent usage.
    let mut done: Option<Usage> = None;
    let mut sent = false;
    let mut ended: Option<Result<Outcome>> = None;
    for &next in fallback {
        let Some(failure) = unavailable(&last.result).cloned() else {
            break;
        };
        if stop.is_stopped() {
            ended = Some(Ok(Outcome::Stopped));
            break;
        }
        if !ready(next) {
            continue;
        }
        let now = state().ok();
        match (&before, &now) {
            (Some(before), Some(now)) if before == now => {}
            (Some(_), Some(_)) => {
                ended = Some(Err(project_changed(failure).into()));
                break;
            }
            // A state that could not be read: the failed attempt's error stands as it is.
            _ => break,
        }
        before = now;
        sent |= last.usage.is_some();
        // An attempt that used no tokens, or reported none, failed at its first request and adds
        // nothing, so the agent that does the work keeps its own cost.
        // ponytail: Codex reports usage only when a turn completes, so a turn that failed late
        // goes uncounted; read its totals from the session file, as `codex_first_request` does.
        if let Some(usage) = last.usage.take().filter(|usage| usage.total_tokens() > 0) {
            done = Some(match done {
                Some(done) => done.plus(&usage),
                None => usage,
            });
        }
        on_output(Output::Switched {
            to: next,
            after: failure,
        });
        let Attempted {
            result,
            usage,
            spoke,
        } = forward_attempt(next, done.as_ref(), on_output, attempt);
        let result = match result {
            // Without a line of output it never got going: it failed before or at its start. An
            // agent that says why it cannot work is passed over like any other.
            Err(error) if !spoke && !error.is::<Unavailable>() => {
                return Err(error.context(format!("{} could not start", next.label())));
            }
            result => result,
        };
        last = Attempted {
            result,
            usage,
            spoke,
        };
    }
    // The agent the call ended with reported no usage, so the call's cost is unknown; the last
    // snapshot an earlier attempt sent would otherwise stand as the total.
    if sent && last.usage.is_none() {
        on_output(Output::Usage(Usage {
            cost_usd: None,
            first_request_input_tokens: None,
            free_plan_quota: false,
            model: None,
            ..done.unwrap_or_default()
        }));
    }
    ended.unwrap_or(last.result)
}

/// How one attempt of a [`run_with_fallback`] call went.
struct Attempted {
    result: Result<Outcome>,
    /// Its own last usage snapshot, before earlier attempts were added.
    usage: Option<Usage>,
    /// It sent some output.
    spoke: bool,
}

/// Runs one attempt and sends its output on, each usage snapshot added to `done`, the usage of
/// the attempts before it.
fn forward_attempt(
    agent: AgentKind,
    done: Option<&Usage>,
    on_output: &mut dyn FnMut(Output),
    attempt: &mut Attempt<'_>,
) -> Attempted {
    let (mut usage, mut spoke) = (None, false);
    let result = attempt(agent, &mut |output| {
        spoke = true;
        match output {
            Output::Usage(own) => {
                let total = done.map_or_else(|| own.clone(), |done| done.plus(&own));
                on_output(Output::Usage(total));
                usage = Some(own);
            }
            output => on_output(output),
        }
    });
    Attempted {
        result,
        usage,
        spoke,
    }
}

/// The [`Unavailable`] an attempt ended with, when that is why it failed.
fn unavailable(result: &Result<Outcome>) -> Option<&Unavailable> {
    result.as_ref().err()?.downcast_ref()
}

/// What a second agent could repeat an edit in: every `projects/*/project.json`, the one in the
/// folder `project`, which can be elsewhere in the workspace, `my-style.toml` and `my-rules.md`, as
/// sorted (path, bytes) pairs. A missing file or folder is absent; any other error leaves the state
/// unknown, and no agent may take over on that.
/// ponytail: holds every project file in memory for each check; compare hashes if workspaces
/// with many large projects make that slow.
fn project_state(ws: &Workspace, project: Option<&Path>) -> io::Result<ProjectState> {
    // A plain file in `projects/` makes its `project.json` path "not a directory".
    let absent = |error: &io::Error| {
        matches!(
            error.kind(),
            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
        )
    };
    let mut paths = vec![ws.style_path(), ws.rules_path()];
    paths.extend(project.map(|folder| folder.join(PROJECT_FILE)));
    match std::fs::read_dir(ws.projects()) {
        Ok(entries) => {
            for entry in entries {
                paths.push(entry?.path().join(PROJECT_FILE));
            }
        }
        Err(error) if absent(&error) => {}
        Err(error) => return Err(error),
    }
    paths.sort();
    paths.dedup();
    let mut state = Vec::with_capacity(paths.len());
    for path in paths {
        match std::fs::read(&path) {
            Ok(bytes) => state.push((path, bytes)),
            Err(error) if absent(&error) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(state)
}

/// The error when the project changed during a failed attempt, so no other agent may risk
/// repeating its edits. It keeps the agent's failure and does not blame the agent: Studio may
/// have saved the person's own edit meanwhile.
fn project_changed(failure: Unavailable) -> Unavailable {
    Unavailable::new(
        failure.agent,
        failure.kind,
        format!(
            "The project changed during the run, so VeeCut did not pass the request to another agent. Check the project and use Undo if you do not want the change. {}",
            failure.message
        ),
    )
}

/// Runs the agent CLI's own sign-in ([`AgentKind::sign_in_command`]) in this terminal with
/// inherited input and output, in [`readiness::own_folder`].
/// Errors when the CLI is missing, when the agent has a custom command override (VeeCut cannot
/// know how that command signs in) or when stdin is not a terminal. Never installs anything.
/// Finds and starts the CLI the way [`run`] does, npm shims included.
pub fn sign_in(kind: AgentKind) -> Result<ExitStatus> {
    if kind.provider().is_some() {
        anyhow::bail!("{} takes a key and has no sign-in.", kind.label());
    }
    if kind.sign_in_command().is_empty() {
        anyhow::bail!(
            "{} has no built-in sign-in command. Configure its ACP command in {}, then sign in with that CLI's own command.",
            kind.label(),
            Config::path().display()
        );
    }
    if Config::load()?
        .agent
        .command(kind)
        .is_some_and(|command| !command.is_empty())
    {
        anyhow::bail!(
            "{} runs a custom command from {}; sign in the way that command expects.",
            kind.label(),
            Config::path().display()
        );
    }
    let program = find_program(kind.program())
        .ok_or_else(|| Unavailable::not_installed(kind, kind.program()))?;
    if !io::stdin().is_terminal() {
        anyhow::bail!(
            "Signing in to {} needs a terminal. Run `{}` in one.",
            kind.label(),
            kind.sign_in_command()
        );
    }
    let args: Vec<String> = kind
        .sign_in_command()
        .split_whitespace()
        .skip(1)
        .map(str::to_owned)
        .collect();
    let folder = readiness::made_own_folder()?;
    agent_command(&program, &args)
        .current_dir(&folder)
        // As in a run: OpenCode goes by this one.
        .env("PWD", &folder)
        .status()
        .with_context(|| format!("starting {}", program.display()))
}

/// Launches one command. Its protocol owns event decoding, early failures and final results.
fn drive(
    spawn: &Spawn,
    stop: &Stop,
    protocol: Protocol,
    model: Option<&str>,
    agent: Option<AgentKind>,
    on_output: &mut dyn FnMut(Output),
) -> Result<Outcome> {
    let mut decoder = Decoder::new(protocol);
    decoder.common.model = model.map(str::to_owned);
    decoder.common.agent = agent;
    drive_decoder(spawn, stop, decoder, on_output)
}

fn drive_decoder(
    spawn: &Spawn,
    stop: &Stop,
    mut decoder: Decoder,
    on_output: &mut dyn FnMut(Output),
) -> Result<Outcome> {
    let opening = decoder.opening();
    let mut write_error = None;
    let outcome = launch(spawn, stop, opening, &mut |stream, line| {
        decoder.decode(stream, line, on_output);
        if write_error.is_none()
            && let Err(error) = decoder.flush(stop)
        {
            write_error = Some(error);
            stop.end_attempt();
        }
    });
    decoder.finish(write_error.map_or(outcome, Err), stop, on_output)
}

#[cfg(all(test, unix))]
mod acp_process_tests {
    use super::*;
    use std::process::Command;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn run_sends_acp_requests_and_permission_replies() {
        const CHILD: &str = "VEECUT_ACP_RUN_TEST";
        if std::env::var_os(CHILD).is_some() {
            let ws = Workspace {
                root: crate::config::home().join("workspace"),
            };
            for kind in [AgentKind::Acp, AgentKind::OhMyPi] {
                let stop = Stop::default();
                let timeout = stop.clone();
                let (finished, wait) = mpsc::channel();
                std::thread::spawn(move || {
                    if wait.recv_timeout(Duration::from_secs(5)).is_err() {
                        timeout.stop();
                    }
                });
                let mut output = Vec::new();
                let result = run(
                    &ws,
                    kind,
                    "make captions bigger\nkeep the words".into(),
                    &Selection::default(),
                    &stop,
                    &mut |event| output.push(event),
                );
                let _ = finished.send(());
                assert!(matches!(result.unwrap(), Outcome::Finished(status) if status.success()));
                let answer: String = output
                    .iter()
                    .filter_map(|event| match event {
                        Output::Answer(text) => Some(text.as_str()),
                        _ => None,
                    })
                    .collect();
                assert_eq!(answer, "Captions enlarged.");
            }
            let mut config = Config::load().unwrap();
            config.agent.acp = None;
            config.agent.omp = Some(vec![
                "/bin/sh".into(),
                "-c".into(),
                r#"IFS= read -r line; printf '%s\n' '{"jsonrpc":"2.0","id":1,"error":{"code":-32000,"message":"Authentication required"}}'"#.into(),
            ]);
            std::fs::write(Config::path(), toml::to_string(&config).unwrap()).unwrap();
            let setup = run(
                &ws,
                AgentKind::Acp,
                "unused".into(),
                &Selection::default(),
                &Stop::default(),
                &mut |_| {},
            )
            .unwrap_err();
            assert!(setup.to_string().contains("not set up"));
            assert!(setup.to_string().contains("[agent]\nacp ="));
            let mut output = Vec::new();
            let error = run_with_fallback(
                &ws,
                AgentKind::OhMyPi,
                "unused".into(),
                &Selection::default(),
                &[AgentKind::Acp],
                &Stop::default(),
                &mut |event| output.push(event),
            )
            .unwrap_err();
            let failure = error.downcast_ref::<Unavailable>().unwrap();
            assert_eq!(
                (failure.agent, failure.kind),
                (AgentKind::OhMyPi, FailureKind::SignedOut)
            );
            assert!(
                !output
                    .iter()
                    .any(|event| matches!(event, Output::Switched { .. }))
            );
            assert!(error.to_string().contains("omp login"));
            config.agent.acp = Some(vec![
                ws.root
                    .join("missing-acp-program")
                    .to_string_lossy()
                    .into_owned(),
            ]);
            std::fs::write(Config::path(), toml::to_string(&config).unwrap()).unwrap();
            let error = run(
                &ws,
                AgentKind::Acp,
                "unused".into(),
                &Selection::default(),
                &Stop::default(),
                &mut |_| {},
            )
            .unwrap_err();
            assert_eq!(
                error.downcast_ref::<Unavailable>().unwrap().kind,
                FailureKind::NotInstalled
            );
            return;
        }

        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("workspace");
        let bin = tmp.path().join("bin");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        // Discovery only: the fake ACP server records this command, but never starts MCP.
        std::fs::write(bin.join("veecut"), "#!/bin/sh\nexit 0\n").unwrap();
        let script = r#"
set -eu
IFS= read -r line
printf '%s\n' "$line" >> client.jsonl
printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{}}}'
IFS= read -r line
printf '%s\n' "$line" >> client.jsonl
printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"fake-session"}}'
IFS= read -r line
printf '%s\n' "$line" >> client.jsonl
printf '%s\n' '{"jsonrpc":"2.0","id":"permission-1","method":"session/request_permission","params":{"sessionId":"fake-session","toolCall":{"toolCallId":"tool-1","title":"Run veecut ops","kind":"execute","rawInput":{"command":"veecut ops talk"}},"options":[{"optionId":"once","name":"Allow once","kind":"allow_once"},{"optionId":"no","name":"Reject","kind":"reject_once"}]}}'
IFS= read -r line
printf '%s\n' "$line" >> client.jsonl
printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"fake-session","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Captions "}}}}'
printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"fake-session","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"enlarged."}}}}'
printf '%s\n' '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}'
IFS= read -r line
"#;
        let command = vec!["/bin/sh".into(), "-c".into(), script.into()];
        let mut config = Config::default();
        config.agent.acp = Some(command.clone());
        config.agent.omp = Some(command);
        std::fs::write(
            tmp.path().join("config.toml"),
            toml::to_string(&config).unwrap(),
        )
        .unwrap();
        let mut path = vec![bin];
        path.extend(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ));
        let result = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "agent::acp_process_tests::run_sends_acp_requests_and_permission_replies",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("VEECUT_HOME", tmp.path())
            .env("PATH", std::env::join_paths(path).unwrap())
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        let lines: Vec<serde_json::Value> = std::fs::read_to_string(root.join("client.jsonl"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(lines.len(), 8);
        let root = root.canonicalize().unwrap();
        for run in lines.as_chunks::<4>().0 {
            assert_eq!(run[0]["id"], 1);
            assert_eq!(run[0]["method"], "initialize");
            assert_eq!(
                run[0]["params"]["clientCapabilities"],
                serde_json::json!({})
            );
            assert_eq!(run[1]["id"], 2);
            assert_eq!(run[1]["params"]["cwd"], root.to_str().unwrap());
            let server = &run[1]["params"]["mcpServers"][0];
            assert_eq!(server["name"], "veecut");
            assert!(Path::new(server["command"].as_str().unwrap()).is_absolute());
            assert_eq!(
                server["args"],
                serde_json::json!(["mcp", "--workspace", root])
            );
            assert_eq!(
                server["env"],
                serde_json::json!([{ "name": AGENT_RUN_ENV, "value": "1" }])
            );
            assert_eq!(run[2]["id"], 3);
            assert_eq!(
                run[2]["params"]["prompt"][0]["text"],
                "make captions bigger\nkeep the words"
            );
            assert_eq!(run[3]["id"], "permission-1");
            assert_eq!(
                run[3]["result"]["outcome"],
                serde_json::json!({"outcome":"selected","optionId":"once"})
            );
        }
    }
}

#[cfg(test)]
mod output_tests {
    use super::*;
    use anyhow::anyhow;

    #[test]
    fn acp_names_and_streaming_commands_round_trip() {
        for (kind, name, alias) in [
            (AgentKind::OhMyPi, "omp", "oh-my-pi"),
            (AgentKind::Acp, "acp", "Other agent (ACP)"),
        ] {
            assert_eq!(AgentKind::from_name(name), Some(kind));
            assert_eq!(AgentKind::from_name(alias), Some(kind));
            let json = serde_json::to_string(&kind).unwrap();
            assert_eq!(json, format!("\"{name}\""));
            assert_eq!(serde_json::from_str::<AgentKind>(&json).unwrap(), kind);
            assert!(streams_answer(kind, false));
            assert!(streams_answer(kind, true));
            let custom = ["server".into(), "--flag".into()];
            let (command, protocol) = build_command(
                kind,
                Some(&custom),
                &Selection::default(),
                "never an argument",
            );
            assert_eq!(command, custom);
            assert_eq!(protocol, Protocol::Acp);
        }
        assert_eq!(
            serde_json::from_str::<AgentKind>("\"oh-my-pi\"").unwrap(),
            AgentKind::OhMyPi
        );
    }

    #[test]
    fn context_usage_is_not_billed_token_usage() {
        let context = Usage {
            context_tokens: Some(53_000),
            context_capacity: Some(200_000),
            cost_usd: Some(0.045),
            ..Usage::default()
        };
        assert_eq!(context.total_tokens(), 0);
        assert_eq!(
            context.summary(1.0),
            "1 s, context 53000/200000 tokens, $0.04"
        );
        let later = Usage {
            input_tokens: 200,
            ..Usage::default()
        };
        assert_eq!(context.plus(&later).total_tokens(), 200);
        assert_eq!(context.plus(&later).cost_usd, None);
        assert_eq!(later.plus(&context).context_tokens, Some(53_000));
        assert_eq!(later.plus(&context).total_tokens(), 200);
    }

    #[test]
    fn usage_summary_reads_like_a_receipt() {
        let usage = |input, cost| Usage {
            input_tokens: input,
            cost_usd: cost,
            ..Usage::default()
        };
        assert_eq!(
            usage(61_000, Some(0.0)).summary(42.0),
            "42 s, 61k tokens, free"
        );
        assert_eq!(
            usage(1_234, Some(0.2)).summary(125.0),
            "2 min 5 s, 1.2k tokens, $0.20"
        );
        assert_eq!(
            usage(500, Some(0.009)).summary(3.0),
            "3 s, 500 tokens, $0.009"
        );
        assert_eq!(usage(2_500_000, None).summary(0.0), "0 s, 2.5M tokens");
        assert_eq!(Usage::default().summary(9.4), "9 s");
    }

    pub(super) fn argv(kind: AgentKind, model: Option<&str>, effort: Option<&str>) -> Vec<String> {
        let selection = Selection {
            model: model.map(Into::into),
            effort: effort.map(Into::into),
        };
        build_command(kind, None, &selection, "go").0
    }

    #[test]
    fn a_custom_command_is_used_as_written_whatever_the_selection() {
        let selection = Selection {
            model: Some("opus".into()),
            effort: Some(ULTRACODE.into()),
        };
        let with_marker = ["my-agent".to_string(), "--x".into(), PROMPT.into()];
        let (argv, format) = build_command(AgentKind::Claude, Some(&with_marker), &selection, "go");
        assert_eq!(argv, ["my-agent", "--x", "go"]);
        assert_eq!(format, Protocol::Plain);
        let without_marker = ["my-agent".to_string()];
        let (argv, format) =
            build_command(AgentKind::Codex, Some(&without_marker), &selection, "go");
        assert_eq!(argv, ["my-agent", "go"]);
        assert_eq!(format, Protocol::Plain);
        assert_eq!(
            build_command(AgentKind::Claude, None, &selection, "go").1,
            Protocol::Claude
        );
    }

    #[test]
    fn default_commands_load_only_veecut_context_and_keep_the_login() {
        let flags = |kind: AgentKind| argv(kind, None, None).join(" ");
        assert!(
            flags(AgentKind::Claude)
                .contains("--setting-sources project,local --strict-mcp-config")
        );
        assert!(
            flags(AgentKind::Codex)
                .contains("--ignore-user-config -c skills.include_instructions=false")
        );
        assert!(flags(AgentKind::Gemini).contains("-e none --allowed-mcp-server-names veecut"));
        for kind in AgentKind::ALL {
            // --bare would refuse Claude's OAuth login; nothing may copy or replace credentials.
            let command = flags(kind);
            assert!(!command.contains("--bare"), "{command}");
            assert!(!command.contains("CODEX_HOME"), "{command}");
        }

        let root = Path::new("/work/space");
        let env = |kind: AgentKind| kind.lean_env(&Scope::plain(root));
        let opencode = env(AgentKind::OpenCode);
        assert!(opencode.contains(&("OPENCODE_DISABLE_CLAUDE_CODE", "1".to_string())));
        assert!(opencode.contains(&("OPENCODE_DISABLE_EXTERNAL_SKILLS", "1".to_string())));
        assert!(opencode.contains(&("OPENCODE_PURE", "1".to_string())));
        let claude = env(AgentKind::Claude);
        assert!(claude.contains(&("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1".to_string())));
        // A first cut takes minutes, and a `-p` run is over before a background task is.
        assert!(claude.contains(&("CLAUDE_CODE_DISABLE_BACKGROUND_TASKS", "1".to_string())));
        for limit in ["BASH_DEFAULT_TIMEOUT_MS", "BASH_MAX_TIMEOUT_MS"] {
            let (_, ms) = claude.iter().find(|(name, _)| *name == limit).unwrap();
            assert!(ms.parse::<u64>().unwrap() >= 3_600_000, "{limit} {ms}");
        }
        assert!(env(AgentKind::Codex).is_empty() && env(AgentKind::Gemini).is_empty());
    }

    /// Words in a recording, a file name or a downloaded skill reach the agent, so a run by
    /// default can change nothing but the project, and only through VeeCut.
    #[test]
    fn default_runs_cannot_edit_files_or_run_other_programs() {
        let claude = argv(AgentKind::Claude, None, None);
        let after = |flag: &str| {
            let at = claude.iter().position(|arg| arg == flag).unwrap();
            claude[at + 1].as_str()
        };
        // `acceptEdits` would also let file edits and deletions through.
        assert_eq!(after("--permission-mode"), "dontAsk");
        let allowed: Vec<&str> = after("--allowedTools").split(',').collect();
        for tool in ["Bash", "Edit", "Write", "WebFetch", "WebSearch", "Task"] {
            assert!(!allowed.contains(&tool), "{tool}");
        }
        assert!(after("--disallowedTools").contains("Read(./.env)"));
        for effort in [None, Some("low"), Some(ULTRACODE)] {
            let args = argv(AgentKind::Claude, None, effort);
            let at = args.iter().position(|arg| arg == "--settings").unwrap();
            let settings: serde_json::Value = serde_json::from_str(&args[at + 1]).unwrap();
            assert_eq!(settings["disableAllHooks"], true);
            assert_eq!(settings["disableSkillShellExecution"], true);
            assert_eq!(args.iter().filter(|arg| *arg == "--settings").count(), 1);
        }

        let codex = argv(AgentKind::Codex, None, None).join(" ");
        assert!(codex.contains("--sandbox read-only"));
        for feature in ["apps", "plugins", "browser_use", "computer_use", "hooks"] {
            assert!(
                codex.contains(&format!("-c features.{feature}=false")),
                "{feature}"
            );
        }
        assert!(codex.contains(r#"-c web_search="disabled""#));
        // An unknown feature must not end the run, as `--disable` would.
        assert!(!codex.contains("--disable"));

        let grok = argv(AgentKind::Grok, None, None).join(" ");
        assert!(grok.contains("--permission-mode default") && grok.contains("--deny Bash"));
    }

    #[test]
    fn lean_runs_register_only_the_veecut_mcp_server() {
        let after = |kind: AgentKind, flag: &str| -> String {
            let args = argv(kind, None, None);
            let at = args.iter().position(|arg| arg == flag).unwrap();
            args[at + 1].clone()
        };
        // Claude: strict config, exactly one server, and its tools allowed without a prompt.
        assert!(argv(AgentKind::Claude, None, None).contains(&"--strict-mcp-config".into()));
        let claude: serde_json::Value =
            serde_json::from_str(&after(AgentKind::Claude, "--mcp-config")).unwrap();
        assert_eq!(
            claude,
            serde_json::json!({
                "mcpServers": { "veecut": {
                    "command": "veecut", "args": ["mcp"], "env": { AGENT_RUN_ENV: "1" }
                } }
            })
        );
        assert!(
            after(AgentKind::Claude, "--allowedTools")
                .split(',')
                .any(|rule| rule == "mcp__veecut")
        );
        // Codex: its config.toml is ignored, so the one server comes from the override.
        let codex = argv(AgentKind::Codex, None, None);
        assert!(codex.contains(&"--ignore-user-config".into()));
        let overrides: Vec<&String> = codex
            .iter()
            .enumerate()
            .filter(|(i, _)| *i > 0 && codex[*i - 1] == "-c")
            .map(|(_, value)| value)
            .filter(|value| value.starts_with("mcp_servers."))
            .collect();
        assert_eq!(overrides.len(), 1);
        let table: toml::Table = toml::from_str(overrides[0]).unwrap();
        let servers = table["mcp_servers"].as_table().unwrap();
        assert_eq!(servers.keys().collect::<Vec<_>>(), ["veecut"]);
        assert_eq!(servers["veecut"]["command"].as_str(), Some("veecut"));
        assert_eq!(servers["veecut"]["args"][0].as_str(), Some("mcp"));
        assert_eq!(servers["veecut"]["env"][AGENT_RUN_ENV].as_str(), Some("1"));
        assert_eq!(
            servers["veecut"]["default_tools_approval_mode"].as_str(),
            Some("approve")
        );
        // OpenCode: the server comes over ACP, and VeeCut's own folder stands in for the person's
        // global config folder. One in the workspace could come with it from somebody else, and
        // start programs.
        let env = AgentKind::OpenCode.lean_env(&Scope::plain(Path::new("/work/space")));
        let (_, config_home) = env
            .iter()
            .find(|(key, _)| *key == "XDG_CONFIG_HOME")
            .expect("config home");
        assert_eq!(Path::new(config_home), readiness::own_folder());
        assert!(
            env.iter()
                .all(|(key, _)| *key != "XDG_DATA_HOME" && *key != "HOME")
        );
    }

    #[test]
    fn the_server_of_a_run_is_told_its_project() {
        let project = Path::new("/my videos/projects/say \"hi\"");
        let after = |kind, flag: &str| {
            let mut argv = argv(kind, None, None);
            tell_server(&mut argv, project);
            let at = argv.iter().rposition(|arg| arg == flag).unwrap();
            argv[at + 1].clone()
        };
        let claude: serde_json::Value =
            serde_json::from_str(&after(AgentKind::Claude, "--mcp-config")).unwrap();
        let env = &claude["mcpServers"]["veecut"]["env"];
        assert_eq!(env[AGENT_RUN_ENV], "1");
        assert_eq!(env[AGENT_PROJECT_ENV], project.to_str().unwrap());
        let codex = argv(AgentKind::Codex, None, None);
        let server = codex
            .iter()
            .position(|arg| arg == CODEX_VEECUT_MCP)
            .unwrap();
        let mut codex = codex[server..=server].to_vec();
        tell_server(&mut codex, project);
        let table: toml::Table = toml::from_str(&codex[0]).unwrap();
        let env = &table["mcp_servers"]["veecut"]["env"];
        assert_eq!(env[AGENT_RUN_ENV].as_str(), Some("1"));
        assert_eq!(env[AGENT_PROJECT_ENV].as_str(), project.to_str());
    }

    #[test]
    fn unavailable_survives_context_and_its_message_is_capped() {
        let long = format!("{}xyz", "é".repeat(599));
        let failure = Unavailable::new(AgentKind::Codex, FailureKind::Limit, long);
        let error = anyhow::Error::new(failure).context("running the note");
        let found = error
            .downcast_ref::<Unavailable>()
            .expect("found through the context");
        assert_eq!(
            (found.agent, found.kind),
            (AgentKind::Codex, FailureKind::Limit)
        );
        assert_eq!(found.message.chars().count(), 600);
        assert!(found.message.ends_with("éx"));
        assert_eq!(found.to_string(), found.message);
        assert_eq!(
            format!("{error:#}"),
            format!("running the note: {}", found.message)
        );
    }

    /// A workspace with one project, for the fallback tests.
    fn fallback_workspace() -> (tempfile::TempDir, Workspace) {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace {
            root: tmp.path().to_path_buf(),
        };
        let project = ws.projects().join("talk").join(PROJECT_FILE);
        std::fs::create_dir_all(project.parent().unwrap()).unwrap();
        std::fs::write(&project, "{}").unwrap();
        (tmp, ws)
    }

    /// A fallback call from Claude over `chain` with fake attempts, where the agents in `missing`
    /// are not installed: its result, what went out and which agents were tried.
    fn fake_chain(
        ws: &Workspace,
        chain: &[AgentKind],
        missing: &[AgentKind],
        stop: &Stop,
        mut attempt: impl FnMut(AgentKind, &mut dyn FnMut(Output)) -> Result<Outcome>,
    ) -> (Result<Outcome>, Vec<Output>, Vec<AgentKind>) {
        let (mut seen, mut tried) = (Vec::new(), Vec::new());
        let result = fallback_loop(
            &|| project_state(ws, None),
            AgentKind::Claude,
            chain,
            stop,
            &|agent| !missing.contains(&agent),
            &mut |output| seen.push(output),
            &mut |agent, emit| {
                tried.push(agent);
                attempt(agent, emit)
            },
        );
        (result, seen, tried)
    }

    fn limited(agent: AgentKind) -> Unavailable {
        Unavailable::new(agent, FailureKind::Limit, format!("{agent} is limited."))
    }

    fn spent(input_tokens: u64, cost_usd: Option<f64>) -> Output {
        Output::Usage(Usage {
            input_tokens,
            cost_usd,
            turns: Some(1),
            ..Usage::default()
        })
    }

    fn finished() -> Result<Outcome> {
        Ok(Outcome::Finished(ExitStatus::default()))
    }

    #[test]
    fn fallback_announces_the_next_agent_before_it_starts_and_skips_missing_ones() {
        use AgentKind::{Claude, Codex, OpenCode};
        let (_tmp, ws) = fallback_workspace();
        let stop = Stop::default();
        // Claude hits its limit after spending tokens; Codex is not installed, so it is skipped
        // without a word; OpenCode does the work. Both used tokens: tokens and turns add up, and
        // the cost of the two together is unknown.
        let chain = [Codex, OpenCode];
        let (result, seen, tried) = fake_chain(&ws, &chain, &[Codex], &stop, |agent, emit| {
            if agent == Claude {
                emit(spent(10, Some(0.5)));
                return Err(limited(agent).into());
            }
            emit(Output::Answer("Done.".into()));
            emit(spent(5, Some(0.0)));
            finished()
        });
        assert!(matches!(result, Ok(Outcome::Finished(status)) if status.success()));
        assert_eq!(tried, [Claude, OpenCode]);
        let switched = Output::Switched {
            to: OpenCode,
            after: limited(Claude),
        };
        let total = Usage {
            input_tokens: 15,
            turns: Some(2),
            ..Usage::default()
        };
        assert_eq!(
            seen,
            [
                spent(10, Some(0.5)),
                switched.clone(),
                Output::Answer("Done.".into()),
                Output::Usage(total),
            ]
        );

        // A silent agent is announced before it runs. It reported no usage, so one final usage
        // keeps the earlier tokens and makes the cost unknown.
        let (result, seen, _) = fake_chain(&ws, &[OpenCode], &[], &stop, |agent, emit| {
            if agent == Claude {
                emit(spent(10, Some(0.5)));
                return Err(limited(agent).into());
            }
            finished()
        });
        assert!(result.is_ok());
        let earlier = Usage {
            input_tokens: 10,
            turns: Some(1),
            ..Usage::default()
        };
        assert_eq!(
            seen,
            [
                spent(10, Some(0.5)),
                switched.clone(),
                Output::Usage(earlier)
            ]
        );

        // One that fails without a word never got going: the call ends with its error, named.
        let (result, seen, tried) =
            fake_chain(
                &ws,
                &[OpenCode, Codex],
                &[],
                &stop,
                |agent, _| match agent {
                    Claude => Err(limited(agent).into()),
                    _ => Err(anyhow!("starting /bin/opencode: Permission denied")),
                },
            );
        assert_eq!(tried, [Claude, OpenCode]);
        assert_eq!(seen, [switched]);
        assert_eq!(
            format!("{:#}", result.unwrap_err()),
            "OpenCode could not start: starting /bin/opencode: Permission denied"
        );

        // One that says without starting why it cannot work, such as a provider whose key is gone,
        // is passed over.
        let deepseek = AgentKind::from_name("deepseek").unwrap();
        let chain = [deepseek, OpenCode];
        let (result, _, tried) = fake_chain(&ws, &chain, &[], &stop, |agent, _| match agent {
            OpenCode => finished(),
            _ => Err(limited(agent).into()),
        });
        assert!(result.is_ok());
        assert_eq!(tried, [Claude, deepseek, OpenCode]);
    }

    #[test]
    fn fallback_never_passes_on_an_ordinary_error_a_stop_or_an_untrusted_project() {
        use AgentKind::{Claude, OpenCode};
        let (_tmp, ws) = fallback_workspace();
        let chain = [OpenCode];

        // An ordinary error is no reason to switch.
        let (result, seen, tried) = fake_chain(&ws, &chain, &[], &Stop::default(), |_, _| {
            Err(anyhow!("Claude said: Prompt is too long"))
        });
        assert_eq!(tried, [Claude]);
        assert!(result.is_err() && unavailable(&result).is_none());
        assert!(seen.is_empty());

        // The caller's stop before the next attempt ends the call, and no switch is announced.
        let stop = Stop::default();
        let (result, seen, tried) = fake_chain(&ws, &chain, &[], &stop, |agent, _| {
            stop.stop();
            Err(limited(agent).into())
        });
        assert!(matches!(result, Ok(Outcome::Stopped)));
        assert_eq!(tried, [Claude]);
        assert!(seen.is_empty());

        // A project that changed during the attempt blocks the switch and keeps the failure.
        let project = ws.projects().join("talk").join(PROJECT_FILE);
        let (result, seen, tried) = fake_chain(&ws, &chain, &[], &Stop::default(), |agent, _| {
            std::fs::write(&project, r#"{"changed":true}"#).unwrap();
            Err(limited(agent).into())
        });
        assert_eq!(tried, [Claude]);
        assert!(seen.is_empty());
        let blocked = unavailable(&result).expect("still the agent's failure");
        assert_eq!((blocked.agent, blocked.kind), (Claude, FailureKind::Limit));
        assert!(
            blocked
                .message
                .starts_with("The project changed during the run")
        );
        assert!(blocked.message.contains("Undo"));
        assert!(blocked.message.ends_with("Claude is limited."));

        // A project state that cannot be read allows no switch either: the failure stands as it
        // is. A folder where `my-rules.md` should be cannot be read as a file.
        std::fs::create_dir(ws.rules_path()).unwrap();
        assert!(project_state(&ws, None).is_err());
        let (result, seen, tried) = fake_chain(&ws, &chain, &[], &Stop::default(), |agent, _| {
            Err(limited(agent).into())
        });
        assert_eq!(tried, [Claude]);
        assert!(seen.is_empty());
        assert_eq!(unavailable(&result), Some(&limited(Claude)));
    }

    #[test]
    fn fallback_ends_with_the_last_agent_that_started_and_counts_only_spent_tokens() {
        use AgentKind::{Claude, Codex, OpenCode};
        let (_tmp, ws) = fallback_workspace();
        let stop = Stop::default();
        // When the chain runs out, the error is the last agent that started.
        let chain = [OpenCode, Codex];
        let (result, seen, _) = fake_chain(&ws, &chain, &[Codex], &stop, |agent, emit| {
            emit(Output::Log(format!("{agent} log")));
            Err(limited(agent).into())
        });
        assert_eq!(unavailable(&result), Some(&limited(OpenCode)));
        assert_eq!(
            seen,
            [
                Output::Log("Claude log".into()),
                Output::Switched {
                    to: OpenCode,
                    after: limited(Claude)
                },
                Output::Log("OpenCode log".into()),
            ]
        );
        // With no other agent installed, it is the first agent's.
        let (result, seen, tried) = fake_chain(&ws, &[Codex], &[Codex], &stop, |agent, _| {
            Err(limited(agent).into())
        });
        assert_eq!(unavailable(&result), Some(&limited(Claude)));
        assert_eq!(tried, [Claude]);
        assert!(seen.is_empty());

        // An attempt that used no tokens adds nothing: the agent that does the work keeps its
        // own cost, first request and quota note.
        let signed_out = Usage {
            cost_usd: Some(0.0),
            turns: Some(1),
            ..Usage::default()
        };
        let own = Usage {
            input_tokens: 5,
            cost_usd: Some(0.0),
            turns: Some(1),
            first_request_input_tokens: Some(5),
            free_plan_quota: true,
            ..Usage::default()
        };
        let (result, seen, _) = fake_chain(&ws, &[OpenCode], &[], &stop, |agent, emit| {
            if agent == Claude {
                emit(Output::Usage(signed_out.clone()));
                return Err(limited(agent).into());
            }
            emit(Output::Usage(own.clone()));
            finished()
        });
        assert!(result.is_ok());
        assert_eq!(seen.last(), Some(&Output::Usage(own)));
    }

    #[test]
    fn every_agent_spec_is_complete_and_consistent() {
        let mut names = std::collections::HashSet::new();
        for kind in AgentKind::ALL {
            let spec = kind.spec();
            assert!(names.insert(spec.name), "duplicate name: {}", spec.name);
            assert_eq!(AgentKind::from_name(spec.name), Some(kind));
            for value in [
                spec.name,
                spec.label,
                (spec.install_hint)(),
                spec.check_covers,
            ] {
                assert!(!value.trim().is_empty(), "{kind:?}");
            }
            let command = (spec.argv)(&Selection::default());
            if kind == AgentKind::Acp {
                assert!(command.is_empty());
            } else {
                assert!(!spec.program.is_empty());
                assert!(!spec.sign_in.is_empty());
                assert_eq!(command.first().map(String::as_str), Some(spec.program));
            }
            assert_eq!(
                command.iter().filter(|arg| arg.as_str() == PROMPT).count(),
                usize::from(spec.protocol != Protocol::Acp)
            );
            assert!(
                spec.protocol == Protocol::Acp || !spec.models.is_empty(),
                "{kind:?}"
            );
            let mut models = std::collections::HashSet::new();
            for &(id, _) in spec.models {
                assert!(!id.is_empty() && models.insert(id), "{kind:?}: {id}");
            }
            if let Some(model) = spec.default_model {
                assert!(models.contains(model), "{kind:?}: {model}");
            }
            if let Some(note) = spec.cost_note {
                assert!(!note.is_empty(), "{kind:?}");
            }
        }
    }

    #[test]
    fn sign_in_commands_start_with_the_program_veecut_looks_up() {
        for kind in AgentKind::ALL {
            if kind == AgentKind::Acp {
                continue;
            }
            // A key goes to VeeCut itself.
            let expected = match kind.provider() {
                Some(_) => "veecut",
                None => kind.program(),
            };
            let program = kind.sign_in_command().split_whitespace().next();
            assert_eq!(program, Some(expected), "{kind:?}");
        }
    }

    #[test]
    fn every_agent_a_run_starts_carries_the_run_marker() {
        let scope = &Scope::plain(Path::new("/work/space"));
        let markers = [
            (AGENT_RUN_ENV, "1".to_string()),
            (AGENT_WORKSPACE_ENV, "/work/space".into()),
        ];
        for kind in AgentKind::ALL {
            let default = run_env(kind, false, scope, "1".into());
            let custom = run_env(kind, true, scope, "1".into());
            assert!(default.ends_with(&markers), "{kind:?}");
            // Only a default command adds the lean context.
            assert_eq!(default.len(), kind.lean_env(scope).len() + 2, "{kind:?}");
            assert_eq!(custom, markers, "{kind:?}");
        }
    }

    #[test]
    fn a_project_outside_the_projects_folder_is_watched_too() {
        let (_tmp, ws) = fallback_workspace();
        let archived = ws.root.join("archive/cut");
        std::fs::create_dir_all(&archived).unwrap();
        std::fs::write(archived.join(PROJECT_FILE), "{}").unwrap();
        let state = || project_state(&ws, Some(&archived)).unwrap();
        let before = state();
        assert_eq!(before.len(), 2);
        std::fs::write(archived.join(PROJECT_FILE), r#"{"changed":true}"#).unwrap();
        assert_ne!(before, state());
        let named = ws.projects().join("talk");
        assert_eq!(project_state(&ws, Some(&named)).unwrap().len(), 1);
    }

    #[test]
    fn stop_ends_the_wait_for_work_that_goes_on() {
        let stop = Stop::default();
        assert_eq!(unless_stopped(&stop, || 1), Some(1));
        let (release, held) = std::sync::mpsc::channel::<()>();
        stop.stop();
        assert_eq!(unless_stopped(&stop, move || held.recv().is_ok()), None);
        drop(release);
    }
}
