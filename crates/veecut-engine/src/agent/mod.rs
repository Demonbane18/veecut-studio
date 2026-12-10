//! Runs a coding agent headless inside a workspace.

mod decode;
mod models;
mod process;
mod prompt;
mod readiness;

use std::fmt;
use std::fmt::Write as _;
use std::io::{self, BufRead, BufReader, IsTerminal};
use std::path::{Path, PathBuf};
use std::process::ExitStatus;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::project::PROJECT_FILE;
use crate::workspace::Workspace;

use decode::{Decoder, OutputFormat};
pub use decode::{Output, PlanItem, PlanState, StepKind};
pub use models::{EffortChoice, ModelChoice, ModelCost, efforts, known_models, models};
pub use process::Stop;
pub(crate) use process::find_program;
use process::{Spawn, agent_command, launch};
pub use prompt::{NoteAnnotation, SelectedItem, format_timecode, studio_prompt};
use readiness::antigravity_run_settings;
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

    /// Short name used in config.toml and on the command line.
    pub fn name(self) -> &'static str {
        match self {
            AgentKind::OpenCode => "opencode",
            AgentKind::Claude => "claude",
            AgentKind::Codex => "codex",
            AgentKind::Antigravity => "antigravity",
            AgentKind::Gemini => "gemini",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            AgentKind::OpenCode => "OpenCode",
            AgentKind::Claude => "Claude Code",
            AgentKind::Codex => "Codex",
            AgentKind::Antigravity => "Antigravity CLI",
            AgentKind::Gemini => "Gemini CLI",
        }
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
        match self {
            Self::Antigravity => "agy",
            _ => self.name(),
        }
    }

    pub fn default_model(self) -> Option<&'static str> {
        match self {
            Self::OpenCode => Some(OPENCODE_DEFAULT_MODEL),
            Self::Antigravity => Some(ANTIGRAVITY_DEFAULT_MODEL),
            _ => None,
        }
    }

    /// How to install the agent.
    pub fn install_hint(self) -> &'static str {
        match self {
            AgentKind::OpenCode if cfg!(windows) => "npm install -g opencode-ai",
            AgentKind::OpenCode => "curl -fsSL https://opencode.ai/install | bash",
            AgentKind::Claude if cfg!(windows) => "irm https://claude.ai/install.ps1 | iex",
            AgentKind::Claude => "curl -fsSL https://claude.ai/install.sh | bash",
            AgentKind::Codex => "npm install -g @openai/codex",
            AgentKind::Antigravity => {
                "Install Antigravity CLI from https://antigravity.google/download (or brew), then run `agy` once to sign in with a Google account."
            }
            AgentKind::Gemini => "npm install -g @google/gemini-cli",
        }
    }

    /// The agent CLI's own sign-in command, for display and copying. Antigravity and Gemini
    /// sign in when their CLI starts interactively.
    pub fn sign_in_command(self) -> &'static str {
        match self {
            AgentKind::OpenCode => "opencode auth login",
            AgentKind::Claude => "claude auth login",
            AgentKind::Codex => "codex login",
            AgentKind::Antigravity => "agy",
            AgentKind::Gemini => "gemini",
        }
    }

    /// The headless command for `selection`, checked against each CLI's `--help`. `{prompt}`
    /// marks the prompt.
    fn default_command(self, selection: &Selection) -> Vec<String> {
        let clean = |value: &Option<String>| {
            value
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        };
        let (model, effort) = (clean(&selection.model), clean(&selection.effort));
        let mut argv: Vec<String> = Vec::new();
        let mut add = |args: &[&str]| argv.extend(args.iter().map(|arg| arg.to_string()));
        match self {
            // The free model needs no account.
            AgentKind::OpenCode => {
                add(&["opencode", "run", "--format", "json"]);
                add(self.lean_args());
                add(&["--model"]);
                add(&[model.as_deref().unwrap_or(OPENCODE_DEFAULT_MODEL)]);
                if let Some(effort) = &effort {
                    add(&["--variant", effort]);
                }
                add(&[PROMPT]);
            }
            // Edits are accepted; the only shell command allowed without asking is veecut.
            // stream-json with --verbose reports usage; ultracode also needs Workflow allowed,
            // because a -p run never prompts for the workflow launch.
            AgentKind::Claude => {
                let ultracode = effort.as_deref() == Some(ULTRACODE);
                add(&[
                    "claude",
                    "-p",
                    "--output-format",
                    "stream-json",
                    "--verbose",
                    "--permission-mode",
                    "acceptEdits",
                    "--allowedTools",
                    if ultracode {
                        "Bash(veecut),Bash(veecut *),mcp__veecut,Workflow"
                    } else {
                        "Bash(veecut),Bash(veecut *),mcp__veecut"
                    },
                ]);
                add(self.lean_args());
                if let Some(model) = &model {
                    add(&["--model", model]);
                }
                if ultracode {
                    add(&["--effort", "max", "--settings", r#"{"ultracode":true}"#]);
                } else if let Some(effort) = &effort {
                    add(&["--effort", effort]);
                }
                add(&["--", PROMPT]);
            }
            AgentKind::Codex => {
                add(&[
                    "codex",
                    "exec",
                    "--json",
                    "--sandbox",
                    "workspace-write",
                    "--skip-git-repo-check",
                ]);
                add(self.lean_args());
                if let Some(model) = &model {
                    add(&["-m", model]);
                }
                if let Some(effort) = &effort {
                    // A TOML string, so the value stays one value whatever it contains.
                    let value = serde_json::to_string(effort).expect("a string serializes");
                    add(&["-c", &format!("model_reasoning_effort={value}")]);
                }
                add(&["--", PROMPT]);
            }
            AgentKind::Antigravity => {
                add(&[
                    self.program(),
                    "-p",
                    PROMPT,
                    "--output-format",
                    "stream-json",
                    "--mode",
                    "accept-edits",
                    "--print-timeout",
                    "0s",
                    "--model",
                    model.as_deref().unwrap_or(ANTIGRAVITY_DEFAULT_MODEL),
                ]);
                if let Some(effort) = &effort {
                    add(&["--effort", effort]);
                }
            }
            // --skip-trust: Gemini resets the approval mode in folders it has not been told to trust.
            // ponytail: --allowed-tools is deprecated for policy files (--policy); switch before Gemini CLI 1.0 drops it.
            // Gemini has no effort setting; the effort is ignored.
            AgentKind::Gemini => {
                add(&[
                    "gemini",
                    "--skip-trust",
                    "--approval-mode",
                    "auto_edit",
                    "--allowed-tools",
                    "run_shell_command(veecut)",
                ]);
                add(self.lean_args());
                if let Some(model) = &model {
                    add(&["-m", model]);
                }
                add(&["-p", PROMPT]);
            }
        }
        argv
    }

    /// Per-run flags that keep a default command to VeeCut's own context instead of loading
    /// the owner's global skills, plugins and MCP servers into every request. Each is a
    /// documented CLI option; none writes settings, and sign-in is never touched (Claude's
    /// `--bare` would refuse the OAuth login, so it is not used).
    ///
    /// - OpenCode: `--pure` skips external plugins; `--print-logs --log-level ERROR` sends
    ///   provider errors (such as a used-up free allowance) to stderr, where
    ///   [`opencode_failure`] reads them. Skills come from [`AgentKind::lean_env`].
    /// - Claude: user settings (plugins, hooks, user skills and CLAUDE.md) are skipped; with
    ///   `--strict-mcp-config` only the `veecut mcp` server in [`VEECUT_MCP_JSON`] loads, and
    ///   its tools are allowed in the command's `--allowedTools`.
    ///   ponytail: user-level `apiKeyHelper` or provider `env` settings are skipped too; OAuth
    ///   and `ANTHROPIC_API_KEY` still work. Add `user` back to the sources if that bites.
    /// - Codex: `--ignore-user-config` skips `config.toml` (its MCP servers, plugins and hooks;
    ///   the login in `auth.json` stays), so `veecut mcp` is registered again with an `-c`
    ///   override and its tools are pre-approved, as Claude's are. `skills.include_instructions`
    ///   drops the catalog of every installed skill; the workspace AGENTS.md names the veecut
    ///   skill by path.
    ///   ponytail: model, network and service-tier defaults from `config.toml` do not apply;
    ///   `~/.codex/AGENTS.md` still loads.
    /// - Gemini: no extensions, and only a server named `veecut` may start. Needs no sign-in.
    ///   ponytail: Gemini has no flag for its own skills or hooks.
    /// - Antigravity: retains global settings; [`run`] passes their `permissions` plus
    ///   `command(veecut)` for that run only (see [`antigravity_run_settings`]).
    fn lean_args(self) -> &'static [&'static str] {
        match self {
            AgentKind::OpenCode => &["--pure", "--print-logs", "--log-level", "ERROR"],
            AgentKind::Claude => &[
                "--setting-sources",
                "project,local",
                "--strict-mcp-config",
                "--mcp-config",
                VEECUT_MCP_JSON,
            ],
            AgentKind::Codex => &[
                "--ignore-user-config",
                "-c",
                "skills.include_instructions=false",
                "-c",
                CODEX_VEECUT_MCP,
            ],
            AgentKind::Gemini => &["-e", "none", "--allowed-mcp-server-names", "veecut"],
            AgentKind::Antigravity => &[],
        }
    }

    /// Environment that goes with [`AgentKind::lean_args`] for a run in `root`.
    ///
    /// OpenCode reads skills from `~/.agents/skills` and `~/.claude/skills` (472 on the
    /// owner's machine) plus `.agents/skills` and `.claude/skills` in the project.
    /// `OPENCODE_DISABLE_EXTERNAL_SKILLS` turns all of those off, project folders included,
    /// so the workspace's own `.agents/skills` is added back through the inline config's
    /// `skills.paths`; `OPENCODE_DISABLE_CLAUDE_CODE` also drops `~/.claude/CLAUDE.md`.
    /// OpenCode's global config folder (`$XDG_CONFIG_HOME/opencode`: plugins, MCP servers,
    /// providers, AGENTS.md) is pointed at the workspace's own `.veecut/agent-config`, which
    /// OpenCode creates empty; its data folder, where the sign-in lives, is untouched, and the
    /// workspace's `opencode.json` still registers the veecut MCP server.
    /// ponytail: custom providers defined only in the person's global config are not seen.
    ///
    /// Claude's auto-memory is switched off so no per-user memory enters the prompt.
    fn lean_env(self, root: &Path) -> Vec<(&'static str, String)> {
        match self {
            AgentKind::OpenCode => vec![
                ("OPENCODE_DISABLE_CLAUDE_CODE", "1".into()),
                ("OPENCODE_DISABLE_EXTERNAL_SKILLS", "1".into()),
                (
                    "XDG_CONFIG_HOME",
                    root.join(".veecut/agent-config")
                        .to_string_lossy()
                        .into_owned(),
                ),
                (
                    "OPENCODE_CONFIG_CONTENT",
                    serde_json::json!({
                        "skills": { "paths": [root.join(".agents/skills").to_string_lossy()] }
                    })
                    .to_string(),
                ),
            ],
            AgentKind::Claude => vec![("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1".into())],
            AgentKind::Codex | AgentKind::Gemini | AgentKind::Antigravity => Vec::new(),
        }
    }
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
        if kind == FailureKind::SignedOut && agent == AgentKind::Claude {
            message.push_str(
                " VeeCut runs Claude without your user settings, so a key from a user-level apiKeyHelper is not seen; sign in or set ANTHROPIC_API_KEY.",
            );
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
) -> (Vec<String>, OutputFormat) {
    let (mut argv, format) = match custom {
        Some(command) => (command.to_vec(), OutputFormat::Plain),
        None => (
            kind.default_command(selection),
            match kind {
                AgentKind::Codex => OutputFormat::Codex,
                AgentKind::OpenCode => OutputFormat::OpenCode,
                AgentKind::Claude => OutputFormat::Claude,
                AgentKind::Antigravity => OutputFormat::Antigravity,
                AgentKind::Gemini => OutputFormat::Plain,
            },
        ),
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
/// Default commands limit unrelated context where supported (see [`AgentKind::lean_args`])
/// and leave sign-in untouched. A custom command gets none of that and runs as written. A
/// default Antigravity run gets `--settings` with the saved permissions plus `command(veecut)`,
/// inline (see [`antigravity_run_settings`]). Every agent gets [`AGENT_RUN_ENV`] (see
/// [`run_env`]).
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
    if kind == AgentKind::Antigravity && custom.is_none() {
        let saved = dirs::home_dir().map(|home| home.join(ANTIGRAVITY_SETTINGS));
        if let Some(settings) = antigravity_run_settings(saved.as_deref()) {
            argv.extend(["--settings".into(), settings]);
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

/// Launches the agent and decodes its output. A failure the CLI reports in its own error events
/// or fields becomes the error once it exits (see [`Decoder::note_failure`]); OpenCode's two
/// known failures end the attempt at once, after the output and usage seen so far. Only that
/// attempt ends: the caller's [`Stop`] stays free for a fallback agent. `model` is the model the
/// default command runs with, for messages.
fn drive(
    spawn: &Spawn,
    stop: &Stop,
    format: OutputFormat,
    model: Option<&str>,
    on_output: &mut dyn FnMut(Output),
) -> Result<Outcome> {
    let mut decoder = Decoder {
        model: model.map(str::to_owned),
        ..Decoder::new(format)
    };
    let mut found: Option<Unavailable> = None;
    let started = chrono::Local::now().date_naive();
    let outcome = launch(spawn, stop, &mut |stream, line| {
        let failure = match model {
            Some(model) if format == OutputFormat::OpenCode && found.is_none() => {
                opencode_failure(&line, model)
            }
            _ => None,
        };
        decoder.decode(stream, line, on_output);
        if failure.is_some() {
            found = failure;
            stop.end_attempt();
        }
    });
    // Codex's JSON stream sums the turn's requests; the first request's size is only in the
    // session file Codex keeps for the thread.
    if let Some(thread) = &decoder.codex_thread
        && let Some(dir) = codex_sessions_dir()
        && let Some(first) =
            codex_first_request(&dir, thread, [started, chrono::Local::now().date_naive()])
    {
        decoder.usage.first_request_input_tokens = Some(first);
        on_output(Output::Usage(decoder.usage.clone()));
    }
    // The caller's stop wins, then a failure the CLI reported, then the exit status.
    if stop.is_stopped() {
        return Ok(Outcome::Stopped);
    }
    if let Some(failure) = found {
        return Err(failure.into());
    }
    let Outcome::Finished(status) = outcome? else {
        return Ok(Outcome::Stopped);
    };
    if decoder.antigravity_denied_veecut {
        anyhow::bail!("Antigravity did not run a veecut command. {ANTIGRAVITY_ALLOW_FIX}");
    }
    match decoder.failure {
        // From the CLI's final event it fails even a zero exit; any other only a non-zero one.
        Some(reported) if reported.terminal || !status.success() => Err(reported.error),
        _ => Ok(Outcome::Finished(status)),
    }
}

fn antigravity_veecut_denied(line: &str) -> bool {
    let line = line.to_ascii_lowercase();
    (line.contains("command") || line.contains("headless"))
        && (line.contains("denied")
            || line.contains("requires approval")
            || line.contains("requires confirmation")
            || line.contains("permission required"))
        && line
            .split(|c: char| c.is_whitespace() || "'\"`():,;=".contains(c))
            .any(|word| {
                matches!(
                    word.rsplit(['/', '\\']).next(),
                    Some("veecut" | "veecut.exe")
                )
            })
}

/// `$CODEX_HOME/sessions` (`~/.codex/sessions` unless `CODEX_HOME` is set), where Codex writes
/// one `rollout-<time>-<thread id>.jsonl` per thread under `YYYY/MM/DD`.
fn codex_sessions_dir() -> Option<PathBuf> {
    let home = std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".codex")))?;
    Some(home.join("sessions"))
}

/// The prompt size of the first model request in the Codex session file for `thread`: the
/// first `token_count` event's `last_token_usage.input_tokens`, which already includes the
/// cached tokens. Only that number is read from the file. `days` are the local dates the run
/// may have been filed under (start and end, in case it crossed midnight).
fn codex_first_request(sessions: &Path, thread: &str, days: [chrono::NaiveDate; 2]) -> Option<u64> {
    use chrono::Datelike;
    let suffix = format!("-{thread}.jsonl");
    let file = days.iter().enumerate().find_map(|(i, day)| {
        if i == 1 && days[0] == days[1] {
            return None;
        }
        let dir = sessions
            .join(format!("{:04}", day.year()))
            .join(format!("{:02}", day.month()))
            .join(format!("{:02}", day.day()));
        std::fs::read_dir(dir).ok()?.flatten().find_map(|entry| {
            let name = entry.file_name();
            let name = name.to_str()?;
            (name.starts_with("rollout-") && name.ends_with(&suffix)).then(|| entry.path())
        })
    })?;
    BufReader::new(std::fs::File::open(file).ok()?)
        .lines()
        .map_while(Result::ok)
        // The file also holds the conversation; skip every line that is not a token count
        // before parsing it.
        .filter(|line| line.contains("\"token_count\""))
        .find_map(|line| {
            let json: serde_json::Value = serde_json::from_str(&line).ok()?;
            (json["payload"]["type"] == "token_count")
                .then(|| json["payload"]["info"]["last_token_usage"]["input_tokens"].as_u64())?
        })
}

/// The failure for a line in which OpenCode reports that the free allowance is used up or the
/// model is unavailable. Only OpenCode's own `error` events and lines that are not JSON objects
/// (its stderr log) count, on either stream, so a reply, tool record or log record that merely
/// quotes the words does not end the attempt.
fn opencode_failure(line: &str, model: &str) -> Option<Unavailable> {
    if let Ok(json) = serde_json::from_str::<serde_json::Value>(line)
        && json.is_object()
        && json["type"] != "error"
    {
        return None;
    }
    let line = line.to_ascii_lowercase();
    if line.contains("free usage limit reached") || line.contains("freeusagelimiterror") {
        Some(Unavailable::new(
            AgentKind::OpenCode,
            FailureKind::Limit,
            "OpenCode's free allowance is used up. It can take a day or more to come back; pick another agent or model."
                .into(),
        ))
    } else if line.contains("model is unavailable") {
        Some(Unavailable::new(
            AgentKind::OpenCode,
            FailureKind::ModelUnavailable,
            format!("OpenCode says the model {model} is unavailable. Pick another model or agent."),
        ))
    } else {
        None
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn drive_sh(
        root: &Path,
        script: &str,
        format: OutputFormat,
        opencode_model: Option<&str>,
        on_output: &mut dyn FnMut(Output),
    ) -> Result<Outcome> {
        let args = ["-c".to_string(), script.to_string()];
        let spawn = Spawn {
            program: Path::new("/bin/sh"),
            args: &args,
            root,
            env: &[],
        };
        drive(&spawn, &Stop::default(), format, opencode_model, on_output)
    }

    #[test]
    fn antigravity_errors_and_soft_denials_reach_the_run_status() {
        let tmp = tempfile::tempdir().unwrap();
        let run = |script| {
            drive_sh(
                tmp.path(),
                script,
                OutputFormat::Antigravity,
                None,
                &mut |_| {},
            )
        };
        let error = run(r#"printf '%s\n' '{"event":"result","result":{"status":"ERROR","error":"invalid model selection"}}'; exit 1"#)
            .unwrap_err();
        assert!(error.to_string().contains("invalid model selection"));
        let denied = run(r#"printf '%s\n' 'Permission denied in headless mode for run_command: veecut ops. Add command(veecut) to permissions.allow.' >&2; printf '%s\n' '{"event":"result","result":{"status":"SUCCESS"}}'"#)
            .unwrap_err();
        assert!(denied.to_string().contains(ANTIGRAVITY_ALLOW_FIX));
        let other = run(r#"printf '%s\n' 'Permission denied in headless mode for run_command: git status.' >&2; printf '%s\n' '{"event":"result","result":{"status":"SUCCESS"}}'"#)
            .unwrap();
        assert!(matches!(other, Outcome::Finished(status) if status.success()));
    }

    #[test]
    fn the_run_environment_reaches_the_agent_and_stderr_error_logs_stop_opencode() {
        let tmp = tempfile::tempdir().unwrap();
        let args = ["-c".to_string(), r#"echo "$LEAN_PROBE""#.to_string()];
        let env = [("LEAN_PROBE", "on".to_string())];
        let spawn = Spawn {
            program: Path::new("/bin/sh"),
            args: &args,
            root: tmp.path(),
            env: &env,
        };
        let mut seen = Vec::new();
        drive(
            &spawn,
            &Stop::default(),
            OutputFormat::Plain,
            None,
            &mut |output| seen.push(output),
        )
        .unwrap();
        assert_eq!(seen, [Output::Answer("on".into())]);

        // `--print-logs --log-level ERROR` puts OpenCode's private error log on stderr.
        let error = drive_sh(
            tmp.path(),
            r#"echo 'ERROR 2026-10-29T01:00:00 +12ms service=llm providerID=opencode error=FreeUsageLimitError: Free usage limit reached' >&2; sleep 300"#,
            OutputFormat::OpenCode,
            Some(OPENCODE_DEFAULT_MODEL),
            &mut |_| {},
        )
        .unwrap_err();
        assert!(error.to_string().contains("free allowance is used up"));
    }

    #[test]
    fn opencode_free_limit_stops_the_run_and_keeps_earlier_usage() {
        let tmp = tempfile::tempdir().unwrap();
        let script = r#"echo '{"type":"step_finish","part":{"cost":0,"tokens":{"input":5,"output":2,"reasoning":0,"cache":{"read":0,"write":0}}}}'; echo 'Error: FreeUsageLimitError' >&2; sleep 300"#;
        let mut seen = Vec::new();
        let started = Instant::now();
        let error = drive_sh(
            tmp.path(),
            script,
            OutputFormat::OpenCode,
            Some(OPENCODE_DEFAULT_MODEL),
            &mut |output| seen.push(output),
        )
        .unwrap_err();
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "the run was not stopped"
        );
        assert_eq!(
            error.to_string(),
            "OpenCode's free allowance is used up. It can take a day or more to come back; pick another agent or model."
        );
        assert!(
            seen.iter()
                .any(|o| matches!(o, Output::Usage(u) if u.total_tokens() == 7))
        );
        assert!(seen.contains(&Output::Log("Error: FreeUsageLimitError".into())));

        // The same text from a custom command (no OpenCode watch) is only output.
        let outcome = drive_sh(
            tmp.path(),
            "echo 'Free usage limit reached'",
            OutputFormat::Plain,
            None,
            &mut |_| {},
        )
        .unwrap();
        assert!(matches!(outcome, Outcome::Finished(status) if status.success()));
    }

    #[test]
    fn opencode_unavailable_model_stops_the_run_with_its_name() {
        let tmp = tempfile::tempdir().unwrap();
        let error = drive_sh(
            tmp.path(),
            r#"echo '{"type":"error","error":{"data":{"message":"Model is unavailable"}}}'; sleep 300"#,
            OutputFormat::OpenCode,
            Some("opencode/big-pickle"),
            &mut |_| {},
        )
        .unwrap_err();
        assert_eq!(
            error.to_string(),
            "OpenCode says the model opencode/big-pickle is unavailable. Pick another model or agent."
        );
    }

    #[test]
    fn a_reported_failure_counts_after_the_final_event_or_a_non_zero_exit() {
        let tmp = tempfile::tempdir().unwrap();
        let run = |format, line: &str, exit: u8| {
            let script = format!("echo '{line}'; exit {exit}");
            drive_sh(
                tmp.path(),
                &script,
                format,
                Some("vendor/model"),
                &mut |_| {},
            )
        };
        let kind = |result: Result<Outcome>| {
            let error = result.unwrap_err();
            error
                .downcast_ref::<Unavailable>()
                .map(|failure| failure.kind)
        };
        let succeeded = |result: Result<Outcome>| match result.unwrap() {
            Outcome::Finished(status) => status.success(),
            Outcome::Stopped => panic!("the run was stopped"),
        };
        // OpenCode's error events count once OpenCode exits non-zero.
        let opencode = r#"{"type":"error","error":{"name":"APIError","data":{"message":"Invalid credential","statusCode":401}}}"#;
        assert_eq!(
            kind(run(OutputFormat::OpenCode, opencode, 1)),
            Some(FailureKind::SignedOut)
        );
        assert!(succeeded(run(OutputFormat::OpenCode, opencode, 0)));
        // The CLI's final event fails even a zero exit.
        let claude = r#"{"type":"result","subtype":"success","is_error":true,"result":"Not logged in · Please run /login","num_turns":1}"#;
        assert_eq!(
            kind(run(OutputFormat::Claude, claude, 0)),
            Some(FailureKind::SignedOut)
        );
        let codex = r#"{"type":"turn.failed","error":{"message":"unexpected status 401 Unauthorized: Missing bearer or basic authentication in header"}}"#;
        assert_eq!(
            kind(run(OutputFormat::Codex, codex, 0)),
            Some(FailureKind::SignedOut)
        );
        let antigravity = r#"{"event":"result","result":{"status":"SUCCESS","response":"","denied_actions":[{"action":"command","display_name":"Bash"}]}}"#;
        assert_eq!(kind(run(OutputFormat::Antigravity, antigravity, 0)), None);
        // Without a recognised failure, a non-zero exit stays the exit status.
        let reconnect = r#"{"type":"error","message":"Reconnecting... 1/5 (unexpected status 401 Unauthorized)"}"#;
        assert!(!succeeded(run(OutputFormat::Codex, reconnect, 1)));
    }
}

#[cfg(test)]
mod opencode_failure_tests {
    use super::*;

    #[test]
    fn only_opencode_errors_and_plain_lines_count_not_quoted_text() {
        let m = OPENCODE_DEFAULT_MODEL;
        let text =
            r#"{"type":"text","part":{"text":"The Free usage limit reached message means..."}}"#;
        let tool = r#"{"type":"tool_use","part":{"state":{"output":"FreeUsageLimitError"}}}"#;
        let error = r#"{"type":"error","error":{"name":"FreeUsageLimitError"}}"#;
        assert_eq!(opencode_failure(text, m), None);
        assert_eq!(opencode_failure(tool, m), None);
        assert!(opencode_failure(error, m).is_some());
        assert!(opencode_failure("Free usage limit reached", m).is_some());
        // A JSON record that is not OpenCode's `error` event never counts, on stderr either.
        let record = r#"{"level":"error","message":"FreeUsageLimitError"}"#;
        assert_eq!(opencode_failure(record, m), None);
        assert_eq!(opencode_failure("all good", m), None);
    }

    #[test]
    fn the_two_known_failures_are_unavailable_with_their_kinds() {
        let free = opencode_failure("Error: FreeUsageLimitError", "m").unwrap();
        assert_eq!(
            (free.agent, free.kind),
            (AgentKind::OpenCode, FailureKind::Limit)
        );
        let gone = opencode_failure("Model is unavailable", "opencode/beam-free");
        assert_eq!(
            gone.map(|failure| failure.kind),
            Some(FailureKind::ModelUnavailable)
        );
    }
}

#[cfg(test)]
mod output_tests {
    use super::process::Stream;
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

    fn argv(kind: AgentKind, model: Option<&str>, effort: Option<&str>) -> Vec<String> {
        let selection = Selection {
            model: model.map(Into::into),
            effort: effort.map(Into::into),
        };
        build_command(kind, None, &selection, "go").0
    }

    #[test]
    fn antigravity_command_pins_the_free_model_and_accepts_workspace_edits_only() {
        assert_eq!(
            argv(AgentKind::Antigravity, None, None),
            [
                "agy",
                "-p",
                "go",
                "--output-format",
                "stream-json",
                "--mode",
                "accept-edits",
                "--print-timeout",
                "0s",
                "--model",
                "gemini-4-hydrogen-medium"
            ]
        );
        assert_eq!(
            argv(
                AgentKind::Antigravity,
                Some("gemini-4-neon-medium"),
                Some("xhigh")
            ),
            [
                "agy",
                "-p",
                "go",
                "--output-format",
                "stream-json",
                "--mode",
                "accept-edits",
                "--print-timeout",
                "0s",
                "--model",
                "gemini-4-neon-medium",
                "--effort",
                "xhigh"
            ]
        );
    }

    #[test]
    fn opencode_command_pins_the_free_model_and_passes_the_variant() {
        assert_eq!(
            argv(AgentKind::OpenCode, None, None),
            [
                "opencode",
                "run",
                "--format",
                "json",
                "--pure",
                "--print-logs",
                "--log-level",
                "ERROR",
                "--model",
                "opencode/hy4-flash-free",
                "go"
            ]
        );
        assert_eq!(
            argv(AgentKind::OpenCode, Some("opencode/beam-free"), Some("max")),
            [
                "opencode",
                "run",
                "--format",
                "json",
                "--pure",
                "--print-logs",
                "--log-level",
                "ERROR",
                "--model",
                "opencode/beam-free",
                "--variant",
                "max",
                "go"
            ]
        );
    }

    #[test]
    fn claude_command_streams_json_and_takes_model_and_effort() {
        assert_eq!(
            argv(AgentKind::Claude, None, None),
            [
                "claude",
                "-p",
                "--output-format",
                "stream-json",
                "--verbose",
                "--permission-mode",
                "acceptEdits",
                "--allowedTools",
                "Bash(veecut),Bash(veecut *),mcp__veecut",
                "--setting-sources",
                "project,local",
                "--strict-mcp-config",
                "--mcp-config",
                VEECUT_MCP_JSON,
                "--",
                "go"
            ]
        );
        assert_eq!(
            argv(AgentKind::Claude, Some("sonnet"), Some("high")),
            [
                "claude",
                "-p",
                "--output-format",
                "stream-json",
                "--verbose",
                "--permission-mode",
                "acceptEdits",
                "--allowedTools",
                "Bash(veecut),Bash(veecut *),mcp__veecut",
                "--setting-sources",
                "project,local",
                "--strict-mcp-config",
                "--mcp-config",
                VEECUT_MCP_JSON,
                "--model",
                "sonnet",
                "--effort",
                "high",
                "--",
                "go"
            ]
        );
    }

    #[test]
    fn ultracode_is_max_effort_with_the_setting_and_the_workflow_rule() {
        assert_eq!(
            argv(AgentKind::Claude, Some("opus"), Some(ULTRACODE)),
            [
                "claude",
                "-p",
                "--output-format",
                "stream-json",
                "--verbose",
                "--permission-mode",
                "acceptEdits",
                "--allowedTools",
                "Bash(veecut),Bash(veecut *),mcp__veecut,Workflow",
                "--setting-sources",
                "project,local",
                "--strict-mcp-config",
                "--mcp-config",
                VEECUT_MCP_JSON,
                "--model",
                "opus",
                "--effort",
                "max",
                "--settings",
                r#"{"ultracode":true}"#,
                "--",
                "go"
            ]
        );
        // Only Claude knows the word.
        assert!(
            argv(AgentKind::Codex, None, Some(ULTRACODE))
                .contains(&"model_reasoning_effort=\"ultracode\"".to_string())
        );
    }

    #[test]
    fn codex_command_takes_model_and_reasoning_effort() {
        assert_eq!(
            argv(AgentKind::Codex, None, None),
            [
                "codex",
                "exec",
                "--json",
                "--sandbox",
                "workspace-write",
                "--skip-git-repo-check",
                "--ignore-user-config",
                "-c",
                "skills.include_instructions=false",
                "-c",
                CODEX_VEECUT_MCP,
                "--",
                "go"
            ]
        );
        assert_eq!(
            argv(AgentKind::Codex, Some("gpt-5.6-terra"), Some("high")),
            [
                "codex",
                "exec",
                "--json",
                "--sandbox",
                "workspace-write",
                "--skip-git-repo-check",
                "--ignore-user-config",
                "-c",
                "skills.include_instructions=false",
                "-c",
                CODEX_VEECUT_MCP,
                "-m",
                "gpt-5.6-terra",
                "-c",
                "model_reasoning_effort=\"high\"",
                "--",
                "go"
            ]
        );
    }

    #[test]
    fn gemini_command_takes_a_model_and_ignores_effort() {
        let base = [
            "gemini",
            "--skip-trust",
            "--approval-mode",
            "auto_edit",
            "--allowed-tools",
            "run_shell_command(veecut)",
            "-e",
            "none",
            "--allowed-mcp-server-names",
            "veecut",
        ];
        let with = |tail: &[&'static str]| [&base[..], tail].concat();
        let expected = with(&["-m", "gemini-2.5-pro", "-p", "go"]);
        assert_eq!(
            argv(AgentKind::Gemini, Some("gemini-2.5-pro"), None),
            expected
        );
        assert_eq!(
            argv(AgentKind::Gemini, Some("gemini-2.5-pro"), Some("high")),
            expected
        );
        assert_eq!(
            argv(AgentKind::Gemini, Some("  "), Some("")),
            with(&["-p", "go"])
        );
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
        assert_eq!(format, OutputFormat::Plain);
        let without_marker = ["my-agent".to_string()];
        let (argv, format) =
            build_command(AgentKind::Codex, Some(&without_marker), &selection, "go");
        assert_eq!(argv, ["my-agent", "go"]);
        assert_eq!(format, OutputFormat::Plain);
        assert_eq!(
            build_command(AgentKind::Claude, None, &selection, "go").1,
            OutputFormat::Claude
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
    fn codex_first_request_is_read_from_its_own_session_file_only() {
        use chrono::NaiveDate;
        let tmp = tempfile::tempdir().unwrap();
        let day = NaiveDate::from_ymd_opt(2026, 10, 29).unwrap();
        let other = NaiveDate::from_ymd_opt(2026, 10, 28).unwrap();
        let dir = tmp.path().join("2026/10/29");
        std::fs::create_dir_all(&dir).unwrap();
        let rollout = |input: u64, last: u64| {
            [
                r#"{"type":"session_meta","payload":{"id":"t1"}}"#.to_string(),
                // Rate-limit-only event before any request: no info yet.
                r#"{"type":"event_msg","payload":{"type":"token_count","info":null}}"#.into(),
                format!(
                    r#"{{"type":"event_msg","payload":{{"type":"token_count","info":{{"total_token_usage":{{"input_tokens":{input}}},"last_token_usage":{{"input_tokens":{input},"cached_input_tokens":6528}}}}}}}}"#
                ),
                format!(
                    r#"{{"type":"event_msg","payload":{{"type":"token_count","info":{{"total_token_usage":{{"input_tokens":{last}}},"last_token_usage":{{"input_tokens":{last}}}}}}}}}"#
                ),
            ]
            .join("\n")
        };
        std::fs::write(
            dir.join("rollout-2026-10-29T01-36-15-thread-a.jsonl"),
            rollout(37_301, 80_487),
        )
        .unwrap();
        std::fs::write(
            dir.join("rollout-2026-10-29T01-40-00-thread-b.jsonl"),
            rollout(11, 22),
        )
        .unwrap();
        let find = |thread, days| codex_first_request(tmp.path(), thread, days);
        assert_eq!(find("thread-a", [day, day]), Some(37_301));
        assert_eq!(find("thread-b", [other, day]), Some(11));
        assert_eq!(find("thread-c", [day, day]), None);
        assert_eq!(find("thread-a", [other, other]), None);

        let mut decoder = Decoder::new(OutputFormat::Codex);
        decoder.decode(
            Stream::Stdout,
            r#"{"type":"thread.started","thread_id":"thread-a"}"#.into(),
            &mut |_| {},
        );
        assert_eq!(decoder.codex_thread.as_deref(), Some("thread-a"));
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
