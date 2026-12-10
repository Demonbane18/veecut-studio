//! Runs a coding agent headless inside a workspace. Agent specs own command and readiness
//! policy; protocol states turn wire events into the shared output and run outcome.

mod antigravity;
mod claude;
mod codex;
mod decode;
mod gemini;
mod models;
mod opencode;
mod process;
mod prompt;
mod protocol;
mod readiness;
mod spec;

use std::fmt;
use std::fmt::Write as _;
use std::io::{self, IsTerminal};
use std::path::{Path, PathBuf};
use std::process::ExitStatus;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::project::PROJECT_FILE;
use crate::workspace::Workspace;

pub use decode::{Output, PlanItem, PlanState, StepKind};
pub use models::{EffortChoice, ModelChoice, ModelCost, efforts, known_models, models};
pub use process::Stop;
pub(crate) use process::find_program;
use process::{Spawn, agent_command, launch};
pub use prompt::{NoteAnnotation, SelectedItem, format_timecode, studio_prompt};
use protocol::{Decoder, Protocol};
pub use readiness::{AgentStatus, Readiness, detect};

/// A coding agent VeeCut can drive.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentKind {
    OpenCode,
    Claude,
    Codex,
    Antigravity,
    Gemini,
}

/// Stands for the prompt in agent commands, including overrides in config.toml.
const PROMPT: &str = "{prompt}";

/// The one MCP server a Claude run may load: `veecut mcp`, as the workspace's opencode.json
/// registers it for OpenCode.
const VEECUT_MCP_JSON: &str = r#"{"mcpServers":{"veecut":{"command":"veecut","args":["mcp"]}}}"#;

/// The same server for Codex, as a `-c` override: Codex runs with `--ignore-user-config`, so
/// nothing else registers it. The tools are pre-approved like Claude's `mcp__veecut` rule,
/// because an `exec` run has nobody to ask.
const CODEX_VEECUT_MCP: &str =
    r#"mcp_servers.veecut={command="veecut",args=["mcp"],default_tools_approval_mode="approve"}"#;

/// OpenCode's free model, used when no model is chosen so a run never spends money by accident.
pub const OPENCODE_DEFAULT_MODEL: &str = "opencode/hy4-flash-free";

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

/// Models OpenCode no longer serves. A saved choice naming one falls back to
/// [`OPENCODE_DEFAULT_MODEL`] (see `AgentConfig::selection`), so older installs keep working.
pub const OPENCODE_RETIRED_MODELS: [&str; 1] = ["opencode/glm-5.3-flash-free"];

/// The Claude Code effort choice that turns on ultracode: `--effort max`, the `ultracode`
/// setting, and `Workflow` among the allowed tools.
pub const ULTRACODE: &str = "ultracode";

/// Which model and effort an agent runs with. `None` leaves the choice to the agent's CLI,
/// except for models VeeCut pins in [`AgentKind::default_model`]. Callers resolve the selection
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
        if self.total_tokens() == 0 {
            return later.clone();
        }
        if later.total_tokens() == 0 {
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
        }
    }
}

impl AgentKind {
    pub const ALL: [AgentKind; 5] = [
        AgentKind::OpenCode,
        AgentKind::Claude,
        AgentKind::Codex,
        AgentKind::Antigravity,
        AgentKind::Gemini,
    ];

    fn spec(self) -> &'static spec::Spec {
        match self {
            Self::OpenCode => &opencode::SPEC,
            Self::Claude => &claude::SPEC,
            Self::Codex => &codex::SPEC,
            Self::Antigravity => &antigravity::SPEC,
            Self::Gemini => &gemini::SPEC,
        }
    }

    /// Short name used in config.toml and on the command line.
    pub fn name(self) -> &'static str {
        self.spec().name
    }

    pub fn label(self) -> &'static str {
        self.spec().label
    }

    /// Accepts the short name or the label, in any case.
    pub fn from_name(s: &str) -> Option<Self> {
        let s = s.trim().to_ascii_lowercase().replace([' ', '_'], "-");
        let s = s
            .strip_suffix("-code")
            .or_else(|| s.strip_suffix("-cli"))
            .unwrap_or(&s);
        Self::ALL.into_iter().find(|k| k.name() == s)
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

    /// The headless command for `selection`; `{prompt}` marks the prompt.
    fn default_command(self, selection: &Selection) -> Vec<String> {
        (self.spec().argv)(selection)
    }

    /// Per-run environment for the agent's default command. Sign-in remains untouched.
    fn lean_env(self, root: &Path) -> Vec<(&'static str, String)> {
        (self.spec().env)(root)
    }
}

/// Whether answer events are successive chunks instead of complete replies.
pub fn streams_answer(kind: AgentKind, custom_command: bool) -> bool {
    !custom_command && kind.spec().streams_answer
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
        Self::new(
            agent,
            FailureKind::NotInstalled,
            format!(
                "{} ({program}) is not installed. Install it with: {}",
                agent.label(),
                agent.install_hint()
            ),
        )
    }

    /// A failure the CLI reported: the next step for `kind` first, then the CLI's own words.
    /// `model` is the one the run asked for; `None` is the CLI's default.
    fn reported(agent: AgentKind, kind: FailureKind, model: Option<&str>, said: &str) -> Self {
        let label = agent.label();
        let mut message = match kind {
            FailureKind::NotInstalled => return Self::not_installed(agent, agent.program()),
            FailureKind::SignedOut => format!(
                "{label} is not signed in, or its saved sign-in was rejected. Run `veecut connect {} --login`.",
                agent.name()
            ),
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

/// The command for a run: the user's override as written (the selection is ignored and stdout
/// is the reply), else the default command for `selection`. `{prompt}` is replaced with
/// `prompt`, which is appended when absent.
fn build_command(
    kind: AgentKind,
    custom: Option<&[String]>,
    selection: &Selection,
    prompt: &str,
) -> (Vec<String>, Protocol) {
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

/// Set to "1" in the environment of every agent [`run`] starts (not readiness probes), so a
/// `veecut` command the agent runs can refuse to start another agent inside the run.
pub const AGENT_RUN_ENV: &str = "VEECUT_AGENT_RUN";

/// Runs the agent with `prompt` in the workspace root, with the model and effort in
/// `selection`. Assistant replies and raw logs stay separate; custom commands keep plain stdout
/// as the reply without assuming a JSON format. [`Output::Usage`] reports tokens and cost as the
/// agent gives them. Blocks until exit or Stop; call from a worker thread in a UI.
///
/// Default commands limit unrelated context where supported by their agent's spec and leave
/// sign-in untouched. A custom command gets none of that and runs as written. Per-run
/// preparation may add inline settings without editing the user's saved configuration.
/// Every agent gets [`AGENT_RUN_ENV`] (see [`run_env`]).
///
/// A failure the CLI reports in its own error events or fields is the error instead of a bare
/// exit status: the next step first, then the CLI's words. It is [`Unavailable`] when the kind
/// is certain, as is a missing CLI. Assistant text, tool output and plain output never count.
/// The caller's Stop always gives `Ok(Outcome::Stopped)`, also when it came before the start.
///
/// The default OpenCode command also stops at once with an error when OpenCode says its free
/// allowance is used up or the model is unavailable. It runs with `--print-logs --log-level
/// ERROR`, so provider errors reach stderr, where they are caught; a run that ends without
/// edits or an answer can still be a refused model.
pub fn run(
    ws: &Workspace,
    kind: AgentKind,
    prompt: &str,
    selection: &Selection,
    stop: &Stop,
    on_output: &mut dyn FnMut(Output),
) -> Result<Outcome> {
    if stop.is_stopped() {
        return Ok(Outcome::Stopped);
    }
    let config = Config::load()?;
    let custom = config.agent.command(kind).filter(|cmd| !cmd.is_empty());
    let (mut argv, format) = build_command(kind, custom, selection, prompt);
    let name = agent_program(&config, kind);
    let program = find_program(name).ok_or_else(|| Unavailable::not_installed(kind, name))?;
    if custom.is_none() {
        (kind.spec().prepare)(&mut argv);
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
    let env = run_env(kind, custom.is_some(), &ws.root);
    drive(
        &Spawn {
            program: &program,
            args: &argv[1..],
            root: &ws.root,
            env: &env,
        },
        stop,
        format,
        model,
        Some(kind),
        on_output,
    )
}

/// The environment [`run`] adds for an agent: a default command's lean context (see
/// [`AgentKind::lean_env`]), and [`AGENT_RUN_ENV`] for every command, custom ones included.
fn run_env(kind: AgentKind, custom: bool, root: &Path) -> Vec<(&'static str, String)> {
    let mut env = if custom {
        Vec::new()
    } else {
        kind.lean_env(root)
    };
    env.push((AGENT_RUN_ENV, "1".into()));
    env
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
/// [`Unavailable`], `stop` was not used, the next agent's program is found and the project state
/// (every `projects/*/project.json`, `my-style.toml` and `my-rules.md`) could be read and is
/// byte for byte what it was before that attempt, so no agent repeats another's edit. An
/// [`Output::Switched`] goes out just before each next agent starts, and [`Output::Usage`] stays
/// a running total for the whole call. Its cost is unknown once two agents used tokens, or when
/// the agent the call ends with reported no usage.
///
/// When the chain runs out, the error is the [`Unavailable`] of the last agent that started;
/// the earlier failures went out in [`Output::Switched`]. It is the first agent's when no
/// fallback agent's program was found. A next agent that fails before or at its start ends the
/// call with that error, which names the agent.
pub fn run_with_fallback(
    ws: &Workspace,
    kind: AgentKind,
    prompt: &str,
    selection: &Selection,
    fallback: &[AgentKind],
    stop: &Stop,
    on_output: &mut dyn FnMut(Output),
) -> Result<Outcome> {
    let config = Config::load()?;
    let installed = |agent| find_program(agent_program(&config, agent)).is_some();
    fallback_loop(
        ws,
        kind,
        fallback,
        stop,
        &installed,
        on_output,
        &mut |agent, emit| {
            let saved;
            let selection = if agent == kind {
                selection
            } else {
                saved = config.agent_selection(agent);
                &saved
            };
            run(ws, agent, prompt, selection, stop, emit)
        },
    )
}

/// One agent's run inside [`fallback_loop`]: the agent and where its output goes.
type Attempt<'a> = dyn FnMut(AgentKind, &mut dyn FnMut(Output)) -> Result<Outcome> + 'a;

/// The loop behind [`run_with_fallback`]. `installed` is the program lookup [`run`] makes and
/// `attempt` one agent's run, so a test can fake both.
fn fallback_loop(
    ws: &Workspace,
    first: AgentKind,
    fallback: &[AgentKind],
    stop: &Stop,
    installed: &dyn Fn(AgentKind) -> bool,
    on_output: &mut dyn FnMut(Output),
    attempt: &mut Attempt<'_>,
) -> Result<Outcome> {
    // Only a switch reads the project, so a call without a chain never does. `None` is a state
    // that could not be read, which allows no switch.
    let mut before = if fallback.is_empty() {
        None
    } else {
        project_state(ws).ok()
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
        if !installed(next) {
            continue;
        }
        let now = project_state(ws).ok();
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
            // Without a line of output it never got going: it failed before or at its start.
            Err(error) if !spoke => {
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

/// What a second agent could repeat an edit in: every `projects/*/project.json`,
/// `my-style.toml` and `my-rules.md`, as sorted (path, bytes) pairs. A missing file or folder is
/// absent; any other error leaves the state unknown, and no agent may take over on that.
/// ponytail: holds every project file in memory for each check; compare hashes if workspaces
/// with many large projects make that slow.
fn project_state(ws: &Workspace) -> io::Result<Vec<(PathBuf, Vec<u8>)>> {
    // A plain file in `projects/` makes its `project.json` path "not a directory".
    let absent = |error: &io::Error| {
        matches!(
            error.kind(),
            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
        )
    };
    let mut paths = vec![ws.style_path(), ws.rules_path()];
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
/// inherited input and output, in the current folder and without the workspace's `.env`.
/// Errors when the CLI is missing, when the agent has a custom command override (VeeCut cannot
/// know how that command signs in) or when stdin is not a terminal. Never installs anything.
/// Finds and starts the CLI the way [`run`] does, npm shims included.
pub fn sign_in(kind: AgentKind) -> Result<ExitStatus> {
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
    agent_command(&program, &args)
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
    let outcome = launch(spawn, stop, &mut |stream, line| {
        decoder.line(stream, line, stop, on_output);
    });
    decoder.finish(outcome, stop, on_output)
}

#[cfg(test)]
mod output_tests {
    use super::*;
    use anyhow::anyhow;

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
        assert!(flags(AgentKind::OpenCode).contains("--pure --print-logs --log-level ERROR"));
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
        let env = |kind: AgentKind| kind.lean_env(root);
        let opencode = env(AgentKind::OpenCode);
        assert!(opencode.contains(&("OPENCODE_DISABLE_CLAUDE_CODE", "1".to_string())));
        assert!(opencode.contains(&("OPENCODE_DISABLE_EXTERNAL_SKILLS", "1".to_string())));
        let (_, config) = opencode
            .iter()
            .find(|(key, _)| *key == "OPENCODE_CONFIG_CONTENT")
            .expect("inline config");
        let config: serde_json::Value = serde_json::from_str(config).unwrap();
        let skills = Path::new("/work/space").join(".agents/skills");
        assert_eq!(
            config,
            serde_json::json!({ "skills": { "paths": [skills.to_string_lossy()] } })
        );
        assert_eq!(
            env(AgentKind::Claude),
            [("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1".to_string())]
        );
        assert!(env(AgentKind::Codex).is_empty() && env(AgentKind::Gemini).is_empty());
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
                "mcpServers": { "veecut": { "command": "veecut", "args": ["mcp"] } }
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
        assert_eq!(
            servers["veecut"]["default_tools_approval_mode"].as_str(),
            Some("approve")
        );
        // OpenCode: the workspace's opencode.json carries the server and the person's global
        // config folder is replaced by one inside the workspace.
        let env = AgentKind::OpenCode.lean_env(Path::new("/work/space"));
        let (_, config_home) = env
            .iter()
            .find(|(key, _)| *key == "XDG_CONFIG_HOME")
            .expect("config home");
        assert_eq!(
            Path::new(config_home),
            Path::new("/work/space").join(".veecut/agent-config")
        );
        assert!(
            env.iter()
                .all(|(key, _)| *key != "XDG_DATA_HOME" && *key != "HOME")
        );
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
            ws,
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
    }

    #[test]
    fn fallback_never_passes_on_an_ordinary_error_a_stop_or_an_untrusted_project() {
        use AgentKind::{Claude, OpenCode};
        let (_tmp, ws) = fallback_workspace();
        let chain = [OpenCode];

        // An ordinary error is no reason to switch.
        let (result, seen, tried) = fake_chain(&ws, &chain, &[], &Stop::default(), |_, _| {
            Err(anyhow!("Claude Code said: Prompt is too long"))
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
        assert!(blocked.message.ends_with("Claude Code is limited."));

        // A project state that cannot be read allows no switch either: the failure stands as it
        // is. A folder where `my-rules.md` should be cannot be read as a file.
        std::fs::create_dir(ws.rules_path()).unwrap();
        assert!(project_state(&ws).is_err());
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
                Output::Log("Claude Code log".into()),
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
                spec.program,
                (spec.install_hint)(),
                spec.sign_in,
                spec.check_covers,
            ] {
                assert!(!value.trim().is_empty(), "{kind:?}");
            }
            let command = (spec.argv)(&Selection::default());
            assert_eq!(command.first().map(String::as_str), Some(spec.program));
            assert_eq!(
                command.iter().filter(|arg| arg.as_str() == PROMPT).count(),
                1
            );
            assert!(!spec.models.is_empty(), "{kind:?}");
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
            let program = kind.sign_in_command().split_whitespace().next();
            assert_eq!(program, Some(kind.program()), "{kind:?}");
        }
    }

    #[test]
    fn every_agent_a_run_starts_carries_the_run_marker() {
        let root = Path::new("/work/space");
        let marker = (AGENT_RUN_ENV, "1".to_string());
        for kind in AgentKind::ALL {
            let default = run_env(kind, false, root);
            let custom = run_env(kind, true, root);
            assert!(default.contains(&marker), "{kind:?}");
            assert!(custom.contains(&marker), "{kind:?}");
            // Only a default command adds the lean context.
            assert_eq!(default.len(), kind.lean_env(root).len() + 1, "{kind:?}");
            assert_eq!(custom, std::slice::from_ref(&marker), "{kind:?}");
        }
    }
}
