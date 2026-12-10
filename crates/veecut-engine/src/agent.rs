//! Runs a coding agent headless inside a workspace.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fmt;
use std::fmt::Write as _;
use std::io::{self, BufRead, BufReader, IsTerminal, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE},
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
        },
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject, TerminateJobObject,
        },
        Threading::{CREATE_SUSPENDED, OpenThread, ResumeThread, THREAD_SUSPEND_RESUME},
    },
};

use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::project::PROJECT_FILE;
use crate::workspace::Workspace;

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

/// A model an agent accepts: `id` goes after `--model`/`-m`.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelChoice {
    pub id: String,
    pub name: String,
    pub cost: ModelCost,
    pub sees_pictures: bool,
    /// One line for a picker; empty for models found only by discovery.
    pub note: String,
}

/// Advertised prices in USD per million tokens, not a prediction of the user's bill.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ModelCost {
    Free,
    Local,
    Paid { input: f64, output: f64 },
    GoogleAiPro,
    Unknown,
}

fn model_name(id: &str) -> String {
    let slug = id.rsplit('/').next().unwrap_or(id);
    let slug = slug.strip_suffix("-free").unwrap_or(slug);
    let mut name = String::with_capacity(slug.len());
    for word in slug.split(['-', '_']).filter(|word| !word.is_empty()) {
        if !name.is_empty() {
            name.push(' ');
        }
        if matches!(word, "glm" | "gpt" | "mimo" | "vl") {
            name.extend(word.chars().map(|c| c.to_ascii_uppercase()));
        } else {
            let mut chars = word.chars();
            name.extend(chars.next().unwrap().to_uppercase());
            name.extend(chars);
        }
    }
    name
}

/// An effort level an agent accepts for a model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EffortChoice {
    pub id: &'static str,
    pub note: &'static str,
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

/// Models VeeCut knows for `kind`, best starting point first. Instant and offline; for live
/// OpenCode and Antigravity lists, use [`models`].
pub fn known_models(kind: AgentKind) -> Vec<ModelChoice> {
    let list: &[(&str, &str)] = match kind {
        AgentKind::OpenCode => &[
            (
                OPENCODE_DEFAULT_MODEL,
                "Free, 1M context, reads images (default)",
            ),
            (
                "opencode/deepseek-v4.1-flash-free",
                "Free, 200k context, reads images",
            ),
            (
                "opencode/mimo-v2.6-flash-free",
                "Free, 200k context, reads images",
            ),
            (
                "opencode/nemotron-3.5-super-vl-free",
                "Free, 1M context, reads images; NVIDIA logs prompts to improve its products",
            ),
            ("opencode/beam-free", "Free, 1M context, text only"),
            (
                "opencode/flint-40b-free",
                "Free, 262k context, text only; prompts may be used for training",
            ),
            (
                "opencode/nemotron-3.5-lightning-free",
                "Free, 262k context, text only; NVIDIA logs prompts to improve its products",
            ),
            (
                "opencode/tidepool-alpha-free",
                "Free, 1M context, text only; prompts kept and used for training",
            ),
            (
                "opencode/iceman-free",
                "Free, 262k context, text only; prompts kept and used for training",
            ),
            (
                "opencode/big-pickle",
                "Free, 200k context, text only; prompts may be used for training",
            ),
        ],
        AgentKind::Claude => &[
            ("sonnet", "Balanced (claude-sonnet-5-5)"),
            ("haiku", "Fastest and cheapest (claude-haiku-5-5)"),
            ("opus", "Strongest everyday model (claude-opus-5-5)"),
            (
                "fable",
                "Most capable and most expensive (claude-fable-5-1)",
            ),
        ],
        AgentKind::Codex => &[
            ("gpt-5.6-terra", "Balanced"),
            ("gpt-5.6-luna", "Fast and efficient"),
            ("gpt-reserve", "Fast and affordable"),
            ("gpt-5.6-sol", "Workhorse"),
            ("gpt-6-astra", "Frontier"),
        ],
        AgentKind::Antigravity => {
            return ANTIGRAVITY_HYDROGEN
                .into_iter()
                .chain([
                    "gemini-4-neon-medium",
                    "gemini-4-neon-low",
                    "gemini-4-neon-high",
                    "gemini-4-neon-xhigh",
                    "gemini-4-carbon-medium",
                    "gemini-4-carbon-low",
                    "gemini-4-carbon-high",
                    "gemini-pro-orchestrator",
                    "gemini-pro-orchestrator-neon",
                    "gemini-pro-orchestrator-argon",
                ])
                .map(|id| antigravity_model(id, ""))
                .collect();
        }
        AgentKind::Gemini => &[
            ("gemini-2.5-pro", "Most capable"),
            ("gemini-2.5-flash", "Fast"),
            ("gemini-2.5-flash-lite", "Fastest and cheapest"),
        ],
    };
    list.iter()
        .map(|(id, note)| ModelChoice {
            id: (*id).into(),
            name: if kind == AgentKind::Claude {
                format!("Claude {}", model_name(id))
            } else {
                model_name(id)
            },
            cost: if kind == AgentKind::OpenCode {
                ModelCost::Free
            } else {
                ModelCost::Unknown
            },
            sees_pictures: match kind {
                AgentKind::OpenCode => note.contains("reads images"),
                AgentKind::Claude | AgentKind::Gemini => true,
                AgentKind::Codex => false, // The CLI does not report modalities for these choices.
                AgentKind::Antigravity => false, // Built separately above.
            },
            note: (*note).into(),
        })
        .collect()
}

/// Local model discovery for OpenCode and Antigravity, built-in lists for the rest. Runs the
/// CLI for up to 15 seconds, so call it off the UI thread; use [`known_models`] on error.
pub fn models(kind: AgentKind) -> Result<Vec<ModelChoice>> {
    if kind == AgentKind::Antigravity {
        let program = find_program(kind.program()).ok_or_else(|| anyhow!(kind.install_hint()))?;
        let output = check_antigravity_models(&program)?;
        if antigravity_signed_out(&output.stdout) || antigravity_signed_out(&output.stderr) {
            anyhow::bail!(ANTIGRAVITY_SIGN_IN);
        }
        let mut list: Vec<_> = parse_antigravity_models(&output.stdout)
            .map(|(id, label)| antigravity_model(id, label))
            .collect();
        if !output.success || list.is_empty() {
            anyhow::bail!("{}", antigravity_model_error(&output));
        }
        if let Some(index) = list
            .iter()
            .position(|model| model.id == ANTIGRAVITY_DEFAULT_MODEL)
        {
            list[..=index].rotate_right(1);
        }
        return Ok(list);
    }
    let mut list = known_models(kind);
    if kind == AgentKind::OpenCode {
        for choice in parse_models(&opencode_model_output()?) {
            if let Some(known) = list.iter_mut().find(|model| model.id == choice.id) {
                if choice.cost != ModelCost::Unknown {
                    known.cost = choice.cost;
                }
            } else {
                list.push(choice);
            }
        }
    }
    Ok(list)
}

fn antigravity_model(id: &str, label: &str) -> ModelChoice {
    let (cost, note) = if ANTIGRAVITY_HYDROGEN.contains(&id) {
        (ModelCost::Free, "free Google account, weekly limit")
    } else if [
        "gemini-4-neon-",
        "gemini-4-carbon-",
        "gemini-pro-orchestrator",
    ]
    .iter()
    .any(|prefix| id.starts_with(prefix))
    {
        (ModelCost::GoogleAiPro, "Google AI Pro or Ultra")
    } else {
        (ModelCost::Unknown, "")
    };
    ModelChoice {
        id: id.into(),
        name: if label.is_empty() {
            if id == "gemini-pro-orchestrator" {
                "Orchestrator (Carbon)".into()
            } else if let Some(planner) = id.strip_prefix("gemini-pro-orchestrator-") {
                format!("Orchestrator ({})", model_name(planner))
            } else {
                model_name(id)
            }
        } else {
            label.into()
        },
        sees_pictures: cost != ModelCost::Unknown,
        cost,
        note: note.into(),
    }
}

fn parse_antigravity_models(text: &str) -> impl Iterator<Item = (&str, &str)> {
    text.lines().filter_map(|line| {
        let line = line.trim();
        let (id, column) = line.split_at(line.find(char::is_whitespace)?);
        let label = column.trim_start();
        // Padding or a tab separates columns; a single space usually starts diagnostics.
        (column.starts_with('\t') || column.len() > label.len() + 1).then_some(())?;
        (!label.is_empty()
            && id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-/".contains(&c))
            && !id.starts_with("gemini-3.8-flash"))
        .then_some((id, label))
    })
}

fn check_antigravity_models(program: &Path) -> Result<CheckOutput> {
    let root = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    check_command(
        program,
        &["models".into()],
        &root,
        // A first launch after an agy update took over 5 s on a MacBook Air; warm runs take 1-2 s.
        Duration::from_secs(15),
        64 * 1024,
    )
}

fn antigravity_signed_out(text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    text.contains("please sign in to view available models")
        || text.contains("authentication required")
}

fn antigravity_model_error(output: &CheckOutput) -> String {
    let diagnostic = output.stderr.trim();
    if diagnostic.is_empty() {
        "agy models did not return a model list.".into()
    } else {
        diagnostic.chars().take(600).collect()
    }
}

fn opencode_model_output() -> Result<String> {
    let program = find_program("opencode").ok_or_else(|| {
        anyhow!(
            "OpenCode is not installed. Install it with: {}",
            AgentKind::OpenCode.install_hint()
        )
    })?;
    list_opencode_models(&program, Duration::from_secs(15))
}

fn list_opencode_models(program: &Path, timeout: Duration) -> Result<String> {
    let root = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    // `--verbose` adds each model's JSON metadata (prices, images); parse_models reads both.
    let output = check_command(
        program,
        &["models".into(), "--verbose".into()],
        &root,
        timeout,
        8 << 20,
    )?;
    if !output.success {
        let error = output.stderr.trim();
        anyhow::bail!(
            "opencode models failed: {}",
            if error.is_empty() {
                "no diagnostic output"
            } else {
                error
            }
        );
    }
    Ok(output.stdout)
}

fn is_model_id(line: &str) -> bool {
    let Some((provider, model)) = line.split_once('/') else {
        return false;
    };
    !provider.is_empty()
        && provider
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        && !model.is_empty()
        && !model.contains(|c: char| c.is_whitespace() || "{}\"".contains(c))
}

/// OpenCode prints a `provider/model` line before each JSON object.
fn parse_models(text: &str) -> Vec<ModelChoice> {
    fn choice(id: &str, body: &str) -> ModelChoice {
        let data: serde_json::Value = serde_json::from_str(body.trim()).unwrap_or_default();
        let local = id.split_once('/').is_some_and(|(provider, _)| {
            matches!(
                provider,
                "ollama" | "lmstudio" | "llamacpp" | "llama.cpp" | "local"
            )
        }) || data["api"]["url"].as_str().is_some_and(|url| {
            url.split_once("://").is_some_and(|(_, rest)| {
                let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
                !authority.contains('@')
                    && (authority == "[::1]"
                        || authority.starts_with("[::1]:")
                        || matches!(authority.split(':').next(), Some("localhost" | "127.0.0.1")))
            })
        });
        let cost = if local {
            ModelCost::Local
        } else {
            match (
                data["cost"]["input"].as_f64(),
                data["cost"]["output"].as_f64(),
            ) {
                (Some(0.0), Some(0.0)) => ModelCost::Free,
                (Some(input), Some(output)) if input >= 0.0 && output >= 0.0 => {
                    ModelCost::Paid { input, output }
                }
                _ => ModelCost::Unknown,
            }
        };
        ModelChoice {
            id: id.into(),
            name: data["name"]
                .as_str()
                .filter(|name| !name.is_empty())
                .map_or_else(|| model_name(id), str::to_owned),
            cost,
            sees_pictures: data["capabilities"]["input"]["image"].as_bool() == Some(true),
            note: String::new(),
        }
    }
    let mut models = Vec::new();
    let mut header = None;
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let id = line.trim();
        if is_model_id(id) {
            if let Some((previous, start)) = header.replace((id, offset + line.len())) {
                models.push(choice(previous, &text[start..offset]));
            }
        }
        offset += line.len();
    }
    if let Some((id, start)) = header {
        models.push(choice(id, &text[start..]));
    }
    models
}

/// Effort levels `kind` accepts for `model` (`None` is the agent's own pick), lowest first.
/// Empty means no effort control. Claude ends with [`ULTRACODE`], the most expensive choice.
/// Any effort can still be passed to [`run`]; this list only drives pickers.
pub fn efforts(kind: AgentKind, model: Option<&str>) -> Vec<EffortChoice> {
    fn level(id: &'static str) -> EffortChoice {
        EffortChoice {
            id,
            note: match id {
                "none" => "No extra thinking",
                "low" => "Least thinking, fastest",
                "medium" => "Balanced",
                "high" => "More thinking",
                "xhigh" => "Much more thinking",
                "max" => "Most thinking",
                "ultra" => "Even more thinking than max",
                _ => "",
            },
        }
    }
    let levels = |ids: &[&'static str]| ids.iter().copied().map(level).collect::<Vec<_>>();
    match kind {
        AgentKind::Gemini => Vec::new(),
        AgentKind::Antigravity => match model.unwrap_or(ANTIGRAVITY_DEFAULT_MODEL) {
            id if id.starts_with("gemini-pro-orchestrator") => Vec::new(),
            id if id.starts_with("gemini-4-carbon-") => levels(&["low", "medium", "high"]),
            _ => levels(&["low", "medium", "high", "xhigh"]),
        },
        AgentKind::Claude => {
            // The plan lists these levels for every Claude model; a model that rejects one makes
            // the CLI say so. Ultracode needs a model that supports xhigh.
            let mut list = levels(&["low", "medium", "high", "xhigh", "max"]);
            list.push(EffortChoice {
                id: ULTRACODE,
                note: "Most expensive: about 5x the tokens. Claude plans a workflow with its own subagents. Needs a model that supports xhigh.",
            });
            list
        }
        AgentKind::Codex => {
            let mut list = levels(&["low", "medium", "high", "xhigh", "max"]);
            // ponytail: only gpt-6-astra is known to take ultra.
            if model == Some("gpt-6-astra") {
                list.push(level("ultra"));
            }
            list
        }
        // Variants differ by model; this is what the free models report. Other OpenCode models
        // list none here, and --effort still passes any variant through.
        AgentKind::OpenCode => match model.unwrap_or(OPENCODE_DEFAULT_MODEL) {
            "opencode/hy4-flash-free" => levels(&["none", "high"]),
            "opencode/deepseek-v4.1-flash-free" => levels(&["low", "high", "max"]),
            "opencode/nemotron-3.5-super-vl-free" => {
                levels(&["none", "low", "medium", "high", "xhigh"])
            }
            "opencode/flint-40b-free" | "opencode/beam-free" => {
                levels(&["low", "medium", "high", "xhigh", "max"])
            }
            _ => Vec::new(),
        },
    }
}

/// A selected timeline item's stable IDs and short, human-readable names.
pub struct SelectedItem<'a> {
    pub id: &'a str,
    pub track_id: &'a str,
    pub track: &'a str,
    pub label: &'a str,
}

/// Frame timecode using nominal frames per second, without drop-frame numbering.
pub fn format_timecode(seconds: f64, fps: f64) -> String {
    let nominal = fps.round().max(1.0) as u64;
    let frames = (seconds.max(0.0) * fps).round() as u64;
    let seconds = frames / nominal;
    format!(
        "{:02}:{:02}:{:02}:{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60,
        frames % nominal
    )
}

/// Optional evidence attached to a Studio note. Frame paths are relative to the project folder.
pub struct NoteAnnotation<'a> {
    pub region: Option<crate::project::Rect>,
    pub frame_path: Option<&'a Path>,
}

/// The prompt for a note typed in Studio. The editor previews every change as it lands, so the
/// agent has no reason to render or open a video unless the note asks for one.
pub fn studio_prompt(
    project: &Path,
    note: &str,
    playhead: Option<(f64, f64)>,
    selected: &[SelectedItem<'_>],
    annotation: Option<NoteAnnotation<'_>>,
) -> String {
    let frame = annotation
        .as_ref()
        .and_then(|annotation| annotation.frame_path)
        .filter(|path| {
            path.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
                && path
                    .components()
                    .all(|part| matches!(part, std::path::Component::Normal(_)))
        });
    let region = annotation.and_then(|annotation| annotation.region);
    let mut prompt = format!(
        "This note comes from VeeCut Studio. The editor is open on this project and previews every change as soon as you apply it.\n\
         Apply the note with veecut commands. To remove spoken words, run veecut cut-phrase \"exact words\" (add --occurrence N when the words repeat; veecut transcript-search \"exact words\" lists the matches; the MCP tools are cut_phrase and transcript_search). Use veecut ops for every other edit. To check the result you may run veecut frame, which saves a PNG in the project's .cache folder.\n\
         Do not run veecut render and do not open any file unless the note asks for a video.\n\
         Answer in one or two lines, then stop.\n\
         Project: {}\n",
        project.display()
    );
    if let Some((seconds, fps)) = playhead {
        let tc = format_timecode(seconds, fps);
        let _ = writeln!(prompt, "Playhead: {tc} ({seconds:.3} seconds).");
    } else if selected.is_empty() && region.is_none() && frame.is_none() {
        prompt.push_str("Scope: Whole project.\n");
    }
    if !selected.is_empty() {
        prompt.push_str("Selected items:\n");
        for item in selected {
            let _ = writeln!(
                prompt,
                "- Item {:?} on track {:?} ({:?}), label {:?}",
                item.id, item.track_id, item.track, item.label
            );
        }
    }
    if let Some(region) = region {
        let _ = writeln!(
            prompt,
            "Circled region (fractions of the canvas from its top-left): x={:.4}, y={:.4}, width={:.4}, height={:.4}.",
            region.x, region.y, region.w, region.h,
        );
    }
    if let Some(frame) = frame {
        let _ = writeln!(
            prompt,
            "The note includes a check frame at {frame:?}, relative to the project folder. You may open this PNG to see the marked area.",
        );
    }
    prompt.push_str("\nNote: ");
    prompt.push_str(note);
    prompt
}

/// Read-only readiness, separate from whether a CLI can print a version.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Readiness {
    Ready,
    NotInstalled,
    SignedOut,
    CheckFailed,
    /// Installed, but this CLI or custom command has no supported sign-in check.
    Unverified,
}

#[derive(Clone, Debug, Serialize)]
pub struct AgentStatus {
    pub kind: AgentKind,
    pub readiness: Readiness,
    pub detail: String,
    pub fix: Option<String>,
    pub command_override: bool,
}

impl AgentStatus {
    pub fn can_run(&self) -> bool {
        matches!(self.readiness, Readiness::Ready | Readiness::Unverified)
    }

    fn new(kind: AgentKind, readiness: Readiness, detail: impl Into<String>) -> Self {
        Self {
            kind,
            readiness,
            detail: detail.into(),
            fix: None,
            command_override: false,
        }
    }
}

/// Every agent in [`AgentKind::ALL`] order. Checks never sign in or edit settings.
/// Supported auth checks take at most five seconds, plus the bounded pipe drain.
pub fn detect() -> Vec<AgentStatus> {
    let config = Config::load().map_err(|error| format!("{error:#}"));
    thread::scope(|scope| {
        let handles: Vec<_> = AgentKind::ALL
            .into_iter()
            .map(|kind| {
                let config = config.as_ref().map_err(String::as_str);
                scope.spawn(move || detect_kind(kind, config))
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().expect("agent readiness check panicked"))
            .collect()
    })
}

fn detect_kind(kind: AgentKind, config: std::result::Result<&Config, &str>) -> AgentStatus {
    let config = match config {
        Ok(config) => config,
        Err(error) => {
            let mut status = AgentStatus::new(
                kind,
                Readiness::CheckFailed,
                format!("Cannot read VeeCut configuration: {error}"),
            );
            status.fix = Some(format!("Fix {}", Config::path().display()));
            return status;
        }
    };
    if let Some(command) = config.agent.command(kind).filter(|cmd| !cmd.is_empty()) {
        let mut status = if find_program(&command[0]).is_some() {
            AgentStatus::new(
                kind,
                Readiness::Unverified,
                "Custom command found; sign-in and output format are not verified.",
            )
        } else {
            let mut status = AgentStatus::new(
                kind,
                Readiness::NotInstalled,
                format!("Custom command not found: {}", command[0]),
            );
            status.fix = Some(format!(
                "Install {} or fix the command override in {}",
                command[0],
                Config::path().display()
            ));
            status
        };
        status.command_override = true;
        return status;
    }
    let Some(program) = find_program(kind.program()) else {
        let mut status = AgentStatus::new(kind, Readiness::NotInstalled, "Not installed.");
        status.fix = Some(kind.install_hint().into());
        return status;
    };
    let args = match kind {
        AgentKind::Claude => &["auth", "status"][..],
        AgentKind::Codex => &["login", "status"][..],
        AgentKind::OpenCode => {
            let model = config
                .agent
                .selection(kind)
                .model
                .unwrap_or_else(|| OPENCODE_DEFAULT_MODEL.into());
            // A slow or failing `opencode models` leaves the model unchecked, never fails doctor.
            let listed = list_opencode_models(&program, Duration::from_secs(5))
                .ok()
                .map(|text| {
                    parse_models(&text)
                        .into_iter()
                        .map(|m| m.id)
                        .collect::<Vec<_>>()
                })
                .filter(|ids| !ids.is_empty());
            return opencode_status(&model, listed.as_deref());
        }
        AgentKind::Antigravity => {
            let settings = dirs::home_dir().map(|home| home.join(ANTIGRAVITY_SETTINGS));
            return antigravity_status(check_antigravity_models(&program), settings.as_deref());
        }
        _ => {
            return AgentStatus::new(
                kind,
                Readiness::Unverified,
                "Installed; sign-in and provider access are not verified.",
            );
        }
    };
    let args: Vec<_> = args.iter().map(|arg| (*arg).to_owned()).collect();
    let root = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    match check_command(&program, &args, &root, Duration::from_secs(5), 64 * 1024) {
        Ok(output) => auth_status(kind, &output),
        Err(error) => {
            let mut status = AgentStatus::new(
                kind,
                Readiness::CheckFailed,
                format!("{} sign-in check failed: {error:#}", kind.label()),
            );
            status.fix = Some(format!(
                "Run {} {} status to inspect the error; fix CLI configuration and retry.",
                kind.name(),
                if kind == AgentKind::Claude {
                    "auth"
                } else {
                    "login"
                }
            ));
            status
        }
    }
}

/// OpenCode needs no sign-in for its free models, so the one useful check is that the model a
/// run would use is still offered. `listed` is `None` when the list could not be read.
fn opencode_status(model: &str, listed: Option<&[String]>) -> AgentStatus {
    if listed.is_some_and(|ids| !ids.iter().any(|id| id == model)) {
        let mut status = AgentStatus::new(
            AgentKind::OpenCode,
            Readiness::CheckFailed,
            format!("Model {model} is not in `opencode models`"),
        );
        status.fix = Some("Pick one from `veecut agent --models --with opencode`".into());
        return status;
    }
    AgentStatus::new(
        AgentKind::OpenCode,
        Readiness::Ready,
        "Default free model needs no sign-in. Provider availability is not checked.",
    )
}

fn antigravity_status(output: Result<CheckOutput>, settings: Option<&Path>) -> AgentStatus {
    let kind = AgentKind::Antigravity;
    let mut status = match output {
        Ok(output)
            if antigravity_signed_out(&output.stdout) || antigravity_signed_out(&output.stderr) =>
        {
            let mut status = AgentStatus::new(kind, Readiness::SignedOut, "Signed out.");
            status.fix = Some(ANTIGRAVITY_SIGN_IN.into());
            status
        }
        Ok(output)
            if output.success && parse_antigravity_models(&output.stdout).next().is_some() =>
        {
            AgentStatus::new(
                kind,
                Readiness::Ready,
                "Signed in. Usage limits are not checked.",
            )
        }
        other => {
            let detail = match other {
                Ok(output) => antigravity_model_error(&output),
                Err(error) => format!("{error:#}"),
            };
            let mut status = AgentStatus::new(kind, Readiness::CheckFailed, detail);
            status.fix = Some("Run agy models to inspect the error.".into());
            status
        }
    };
    // Runs add `command(veecut)` to the person's own rules (see `antigravity_run_settings`),
    // except when their settings file cannot be read as JSON.
    if saved_antigravity_settings(settings).is_none() {
        let fix = status.fix.get_or_insert_with(String::new);
        if !fix.is_empty() {
            fix.push(' ');
        }
        fix.push_str(ANTIGRAVITY_ALLOW_FIX);
    }
    status
}

/// Whether the `allow` rules of Antigravity `permissions` already cover every VeeCut command.
fn antigravity_allows_veecut(permissions: &serde_json::Value) -> bool {
    permissions["allow"].as_array().is_some_and(|rules| {
        rules
            .iter()
            .filter_map(serde_json::Value::as_str)
            .any(|rule| {
                let Some(target) = rule
                    .trim()
                    .strip_prefix("command(")
                    .and_then(|rule| rule.strip_suffix(')'))
                else {
                    return false;
                };
                let target = target.trim();
                if let Some(pattern) = target.strip_prefix("regex:")
                    && !pattern.contains(char::is_whitespace)
                {
                    return regex::Regex::new(&format!("^(?:{pattern})$"))
                        .is_ok_and(|regex| regex.is_match("veecut"));
                }
                // A subcommand rule does not cover all VeeCut commands.
                matches!(target, "veecut" | "*")
            })
    })
}

/// The person's saved Antigravity settings: `Null` when there is no file (or no home folder),
/// `None` when the file exists but cannot be read as JSON.
fn saved_antigravity_settings(path: Option<&Path>) -> Option<serde_json::Value> {
    let Some(path) = path else {
        return Some(serde_json::Value::Null);
    };
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).ok(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Some(serde_json::Value::Null),
        Err(_) => None,
    }
}

/// The `--settings` value for one Antigravity run, as one line of JSON: the saved `permissions`
/// with `command(veecut)` added to `allow`, because a per-run `permissions.allow` replaces the
/// saved list. `None` when the saved file exists but cannot be read as JSON: settings rebuilt
/// without it would drop the person's own rules, deny rules included, for the run. The saved
/// file is only read, and the value goes inline, so nothing is written where a planted link or a
/// second run could change it.
fn antigravity_run_settings(saved: Option<&Path>) -> Option<String> {
    let saved = saved_antigravity_settings(saved)?;
    let mut permissions = match saved.get("permissions") {
        Some(permissions @ serde_json::Value::Object(_)) => permissions.clone(),
        _ => serde_json::json!({}),
    };
    if !antigravity_allows_veecut(&permissions) {
        match permissions["allow"].as_array_mut() {
            Some(allow) => allow.push("command(veecut)".into()),
            None => permissions["allow"] = serde_json::json!(["command(veecut)"]),
        }
    }
    Some(serde_json::json!({ "permissions": permissions }).to_string())
}

#[derive(Debug)]
struct CheckOutput {
    success: bool,
    stdout: String,
    stderr: String,
}

fn auth_status(kind: AgentKind, output: &CheckOutput) -> AgentStatus {
    let signed_in = match kind {
        AgentKind::Claude => serde_json::from_str::<serde_json::Value>(&output.stdout)
            .ok()
            .and_then(|json| json.get("loggedIn").and_then(|value| value.as_bool())),
        AgentKind::Codex => {
            let text = format!("{}\n{}", output.stdout, output.stderr).to_ascii_lowercase();
            if text.lines().any(|line| line.trim() == "not logged in") {
                Some(false)
            } else if text
                .lines()
                .any(|line| line.trim().starts_with("logged in using "))
            {
                Some(true)
            } else {
                None
            }
        }
        _ => None,
    };
    match signed_in {
        Some(true) if output.success => AgentStatus::new(
            kind,
            Readiness::Ready,
            "Signed in. Usage limits and provider access are not checked.",
        ),
        Some(false) => {
            let mut status = AgentStatus::new(kind, Readiness::SignedOut, "Signed out.");
            status.fix = Some(kind.sign_in_command().into());
            status
        }
        _ => {
            let detail = if output.success {
                "Unrecognized sign-in status output.".into()
            } else {
                let error = output.stderr.trim();
                format!(
                    "Sign-in check failed: {}",
                    if error.is_empty() {
                        "no diagnostic output".into()
                    } else {
                        error.chars().take(600).collect::<String>()
                    }
                )
            };
            let mut status = AgentStatus::new(kind, Readiness::CheckFailed, detail);
            status.fix = Some(format!(
                "Run {} {} status; fix CLI configuration or check errors, then retry.",
                kind.name(),
                if kind == AgentKind::Claude {
                    "auth"
                } else {
                    "login"
                }
            ));
            status
        }
    }
}

fn check_command(
    program: &Path,
    args: &[String],
    root: &Path,
    timeout: Duration,
    max_output: usize,
) -> Result<CheckOutput> {
    let stop = Stop::default();
    let timer_stop = stop.clone();
    let (done, timer) = mpsc::channel();
    thread::spawn(move || {
        if matches!(
            timer.recv_timeout(timeout),
            Err(mpsc::RecvTimeoutError::Timeout)
        ) {
            timer_stop.stop();
        }
    });
    let mut output = CheckOutput {
        success: false,
        stdout: String::new(),
        stderr: String::new(),
    };
    let mut too_large = false;
    let spawn = Spawn {
        program,
        args,
        root,
        env: &[],
    };
    let result = launch(&spawn, &stop, &mut |stream, line| {
        if output.stdout.len() + output.stderr.len() + line.len() + 1 > max_output {
            too_large = true;
            stop.stop();
            return;
        }
        let text = match stream {
            Stream::Stdout => &mut output.stdout,
            Stream::Stderr => &mut output.stderr,
        };
        text.push_str(&line);
        text.push('\n');
    });
    let _ = done.send(());
    if too_large {
        anyhow::bail!("command output exceeded {} KiB", max_output / 1024);
    }
    match result? {
        Outcome::Finished(status) => output.success = status.success(),
        Outcome::Stopped => anyhow::bail!(
            "sign-in check timed out after {} seconds",
            timeout.as_secs_f32()
        ),
    }
    Ok(output)
}

/// Assistant text is kept separately from tool output and diagnostics.
#[derive(Clone, Debug, PartialEq)]
pub enum Output {
    Answer(String),
    Log(String),
    /// Running totals for this call so far, earlier attempts included, sent after each line
    /// that reports usage. The last one is the total.
    Usage(Usage),
    /// The CLI reported an active render tool, or reported the last such tool finished.
    Rendering(bool),
    /// A tool started or finished. Updates for the same tool carry the same id.
    Step {
        id: String,
        kind: StepKind,
        label: String,
        detail: String,
        start: Option<Instant>,
        end: Option<Instant>,
        /// None while the step is running.
        ok: Option<bool>,
    },
    /// The latest checklist reported by the agent.
    Plan(Vec<PlanItem>),
    /// [`run_with_fallback`] gave up on `after.agent` and is starting `to`, whose program it
    /// found. Sent just before `to` starts, silent agents included; everything that follows
    /// comes from `to`.
    Switched {
        to: AgentKind,
        after: Unavailable,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepKind {
    Command,
    Edit,
    Frame,
    Read,
    Render,
    Search,
    Tool,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanItem {
    pub text: String,
    pub state: PlanState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlanState {
    Pending,
    InProgress,
    Done,
    Cancelled,
}

impl Output {
    /// The text of an answer or log line; empty for structured updates.
    pub fn text(&self) -> &str {
        match self {
            Self::Answer(text) | Self::Log(text) => text,
            Self::Usage(_)
            | Self::Rendering(_)
            | Self::Step { .. }
            | Self::Plan(_)
            | Self::Switched { .. } => "",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stream {
    Stdout,
    Stderr,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OutputFormat {
    Plain,
    Codex,
    OpenCode,
    Claude,
    Antigravity,
}

fn command_parts(command: &str) -> impl Iterator<Item = (&str, &str)> {
    fn words(segment: &str) -> Option<(&str, &str)> {
        let (exe, args) = segment.trim().split_once(char::is_whitespace)?;
        let exe = exe.trim_matches(['\'', '"']).rsplit(['/', '\\']).next()?;
        Some((exe, args.trim_start()))
    }
    command.split([';', '&', '|', '\n']).filter_map(|segment| {
        let (exe, args) = words(segment)?;
        if matches!(exe, "sh" | "bash" | "zsh") {
            let (flag, body) = args.split_once(char::is_whitespace)?;
            if matches!(flag, "-c" | "-lc" | "-cl") {
                return words(body.trim().trim_start_matches(['\'', '"']));
            }
        }
        Some((exe, args))
    })
}

fn veecut_action<'a>(exe: &str, args: &'a str) -> Option<&'a str> {
    if matches!(exe, "veecut" | "veecut.exe") {
        Some(args.split_whitespace().next()?.trim_matches(['\'', '"']))
    } else {
        None
    }
}

fn is_render_command(command: &str) -> bool {
    command_parts(command).any(|(exe, args)| veecut_action(exe, args) == Some("render"))
}

struct StepDescription {
    kind: StepKind,
    running: &'static str,
    done: &'static str,
    count_ops: bool,
    input: String,
}

impl StepDescription {
    fn new(kind: StepKind, running: &'static str, done: &'static str, input: &str) -> Self {
        let mut excerpt = String::new();
        append_step_excerpt(&mut excerpt, input);
        Self {
            kind,
            running,
            done,
            count_ops: false,
            input: excerpt,
        }
    }

    fn output(
        &self,
        id: String,
        start: Option<Instant>,
        end: Option<Instant>,
        ok: Option<bool>,
        result: &str,
    ) -> Output {
        let label = if ok == Some(true)
            && self.count_ops
            && let Some(changes) = ops_count(result)
        {
            let unit = if changes == 1 { "change" } else { "changes" };
            format!("{}, {changes} {unit}", self.done)
        } else {
            if end.is_some() {
                self.done
            } else {
                self.running
            }
            .into()
        };
        let mut detail = String::new();
        if ok == Some(false) {
            append_step_excerpt(&mut detail, result);
            append_step_excerpt(&mut detail, &self.input);
        } else {
            append_step_excerpt(&mut detail, &self.input);
            append_step_excerpt(&mut detail, result);
        }
        Output::Step {
            id,
            kind: self.kind,
            label,
            detail,
            start,
            end,
            ok,
        }
    }
}

// ponytail: keep readable excerpts; the agent's existing raw log has full records.
fn append_step_excerpt(detail: &mut String, text: &str) {
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    if !detail.is_empty() {
        detail.push_str("\n\n");
    }
    let end = text.floor_char_boundary(4_000);
    detail.push_str(&text[..end]);
    if end < text.len() {
        detail.push_str("\n…");
    }
}

fn ops_count(result: &str) -> Option<usize> {
    if result.trim_start().starts_with('{') {
        let report: serde_json::Value = serde_json::from_str(result).ok()?;
        return Some(report["applied"].as_array()?.len());
    }
    // The text receipt starts with one bullet per applied operation.
    let count = result
        .lines()
        .take_while(|line| line.starts_with("- "))
        .count();
    (count > 0).then_some(count)
}

fn describe_veecut(action: &str, input: &str) -> Option<StepDescription> {
    use StepKind::*;
    let (kind, running, done) = match action {
        "ops" => (Edit, "Running veecut ops", "Ran veecut ops"),
        "cut-phrase" | "cut_phrase" => (Edit, "Cutting spoken words", "Cut spoken words"),
        "transcript-search" | "transcript_search" => {
            (Read, "Searching the transcript", "Searched the transcript")
        }
        "frame" | "frames" => (Frame, "Making a check frame", "Made a check frame"),
        "render" => (Render, "Rendering the video", "Rendered the video"),
        "status" => (Read, "Checking the project", "Checked the project"),
        _ => return None,
    };
    let mut step = StepDescription::new(kind, running, done, input);
    step.count_ops = action == "ops";
    Some(step)
}

fn describe_command(command: &str) -> StepDescription {
    use StepKind::*;
    for (exe, args) in command_parts(command) {
        if let Some(step) =
            veecut_action(exe, args).and_then(|action| describe_veecut(action, command))
        {
            return step;
        }
        if matches!(exe, "cat" | "head" | "tail" | "sed" | "jq" | "rg" | "grep")
            && args.contains("transcript.json")
        {
            return StepDescription::new(
                Read,
                "Reading the transcript",
                "Read the transcript",
                command,
            );
        }
    }
    StepDescription::new(Command, "Running a command", "Ran a command", command)
}

fn describe_tool(tool: &str, input: &serde_json::Value) -> StepDescription {
    use StepKind::*;
    if let Some(command) = input["command"].as_str() {
        return describe_command(command);
    }
    let path = input["file_path"]
        .as_str()
        .or(input["filePath"].as_str())
        .or(input["path"].as_str());
    if let Some(action) = tool
        .strip_prefix("mcp__veecut__")
        .or_else(|| tool.strip_prefix("veecut_"))
        && let Some(step) = describe_veecut(action, path.unwrap_or(tool))
    {
        return step;
    }
    let (kind, running, done) = match tool {
        "Read" | "read" if path.is_some_and(|path| path.ends_with("transcript.json")) => {
            (Read, "Reading the transcript", "Read the transcript")
        }
        "Read" | "read"
            if path.is_some_and(|path| {
                [".png", ".jpg", ".jpeg", ".webp"]
                    .iter()
                    .any(|ext| path.ends_with(ext))
            }) =>
        {
            (Frame, "Looking at a frame", "Looked at a frame")
        }
        "view_image" => (Frame, "Looking at a frame", "Looked at a frame"),
        "Read" | "read" => (Read, "Reading a file", "Read a file"),
        "Edit" | "edit" | "Write" | "write" => (Edit, "Updating a file", "Updated a file"),
        "Grep" | "grep" | "Glob" | "glob" => {
            (Search, "Searching project files", "Searched project files")
        }
        "WebSearch" | "websearch" => (Search, "Searching the web", "Searched the web"),
        "Bash" | "bash" => (Command, "Running a command", "Ran a command"),
        "TodoWrite" | "todowrite" => (Tool, "Updating the plan", "Updated the plan"),
        _ => (Tool, "Using a tool", "Used a tool"),
    };
    StepDescription::new(kind, running, done, path.unwrap_or(tool))
}

fn emit_plan(items: &serde_json::Value, emit: &mut dyn FnMut(Output)) {
    let Some(items) = items.as_array() else {
        return;
    };
    emit(Output::Plan(
        items
            .iter()
            .filter_map(|item| {
                let text = item["content"]
                    .as_str()
                    .or(item["text"].as_str())?
                    .to_owned();
                let state = match item["status"].as_str() {
                    Some("completed") => PlanState::Done,
                    Some("in_progress") => PlanState::InProgress,
                    Some("cancelled" | "canceled") => PlanState::Cancelled,
                    _ if item["completed"] == true => PlanState::Done,
                    _ => PlanState::Pending,
                };
                Some(PlanItem { text, state })
            })
            .collect(),
    ));
}

fn result_text(value: &serde_json::Value) -> &str {
    value
        .as_str()
        .or_else(|| {
            value
                .as_array()?
                .iter()
                .find_map(|block| block["text"].as_str())
        })
        .unwrap_or("")
}

fn describe_codex_item(item: &serde_json::Value) -> Option<StepDescription> {
    use StepKind::*;
    let step = match item["type"].as_str()? {
        "command_execution" => describe_command(item["command"].as_str().unwrap_or_default()),
        "mcp_tool_call" => {
            let tool = item["tool"].as_str()?;
            if item["server"] == "veecut"
                && let Some(step) = describe_veecut(tool, tool)
            {
                return Some(step);
            }
            describe_tool(tool, &item["arguments"])
        }
        "file_change" => {
            let paths = item["changes"]
                .as_array()?
                .iter()
                .filter_map(|change| change["path"].as_str())
                .collect::<Vec<_>>()
                .join("\n");
            StepDescription::new(Edit, "Updating files", "Updated files", &paths)
        }
        "web_search" => StepDescription::new(
            Search,
            "Searching the web",
            "Searched the web",
            item["query"].as_str().unwrap_or_default(),
        ),
        "collab_tool_call" => StepDescription::new(
            Tool,
            "Working with another agent",
            "Worked with another agent",
            item["tool"].as_str().unwrap_or_default(),
        ),
        "error" => StepDescription::new(Error, "Agent hit an error", "Agent hit an error", ""),
        _ => return None,
    };
    Some(step)
}

fn command_error(exit: Option<i64>, status: &str) -> String {
    if status == "declined" {
        "Command was declined.".into()
    } else if let Some(code) = exit {
        format!("Command exited with code {code}.")
    } else {
        "The agent reported that this step failed.".into()
    }
}

/// [`FailureKind::SignedOut`] or [`FailureKind::Limit`] when the lowercased `text` holds one of
/// their phrases.
fn phrase_kind(text: &str, signed_out: &[&str], limit: &[&str]) -> Option<FailureKind> {
    let has = |phrases: &[&str]| phrases.iter().any(|phrase| text.contains(phrase));
    if has(signed_out) {
        Some(FailureKind::SignedOut)
    } else if has(limit) {
        Some(FailureKind::Limit)
    } else {
        None
    }
}

/// The kind the text of an `is_error` Claude result names, for a run whose assistant-level
/// `error` code named none.
fn claude_result_kind(text: &str) -> Option<FailureKind> {
    phrase_kind(
        &text.to_lowercase(),
        &[
            "not logged in",
            "please run /login",
            "invalid api key",
            "oauth token",
        ],
        &[
            "usage limit reached",
            "hit your limit",
            "credit balance is too low",
            "rate limit",
        ],
    )
}

/// The kind the message of a Codex `turn.failed` names.
fn codex_failure_kind(message: &str) -> Option<FailureKind> {
    let text = message.to_lowercase();
    phrase_kind(
        &text,
        &["401 unauthorized", "not logged in", "missing bearer"],
        &[
            "usage limit",
            "usage_limit_reached",
            "quota exceeded",
            "429 too many requests",
        ],
    )
    .or_else(|| {
        let missing = text.contains("model_not_found")
            || (text.contains("model") && text.contains("does not exist"));
        missing.then_some(FailureKind::ModelUnavailable)
    })
}

/// Antigravity's own test for a used-up quota or a rate limit, on its `result.error`.
fn antigravity_limit(error: &str) -> bool {
    regex::Regex::new(r"(?i)resource_exhausted|quota|\b429\b|exhausted your capacity|rate.?limit")
        .is_ok_and(|regex| regex.is_match(error))
}

/// Turns an agent's output lines into [`Output`] and keeps the run's running usage.
struct Decoder {
    format: OutputFormat,
    /// The model the default command runs with, named in failure messages.
    model: Option<String>,
    usage: Usage,
    /// Claude: the latest usage per assistant message id, so a stopped run still counts.
    claude_messages: HashMap<String, Usage>,
    /// Claude: the `result` event has set the final totals.
    claude_done: bool,
    /// Claude: the kind its latest main-thread assistant-level `error` code names.
    claude_error: Option<FailureKind>,
    /// Codex: the thread id from `thread.started`.
    codex_thread: Option<String>,
    antigravity_sent_answer: bool,
    antigravity_denied_veecut: bool,
    /// Antigravity: command lines its permission check refused, from its failed tool steps.
    antigravity_denied: Vec<String>,
    /// A failure the CLI reported in its own error events or fields.
    failure: Option<Reported>,
    render_tools: HashSet<String>,
    pending_steps: HashMap<String, (Instant, StepDescription)>,
}

fn count(value: &serde_json::Value) -> u64 {
    value.as_u64().unwrap_or(0)
}

/// Claude's `usage` object (also the shape inside each assistant message).
fn claude_usage(usage: &serde_json::Value) -> Usage {
    Usage {
        input_tokens: count(&usage["input_tokens"]),
        output_tokens: count(&usage["output_tokens"]),
        cached_tokens: count(&usage["cache_creation_input_tokens"])
            + count(&usage["cache_read_input_tokens"]),
        ..Usage::default()
    }
}

impl Decoder {
    fn new(format: OutputFormat) -> Self {
        Decoder {
            format,
            model: None,
            usage: Usage::default(),
            claude_messages: HashMap::new(),
            claude_done: false,
            claude_error: None,
            codex_thread: None,
            antigravity_sent_answer: false,
            antigravity_denied_veecut: false,
            antigravity_denied: Vec::new(),
            failure: None,
            render_tools: HashSet::new(),
            pending_steps: HashMap::new(),
        }
    }

    /// Sends what `line` means: its answer or else the line as a log, then the running usage
    /// when the line reported any.
    fn decode(&mut self, stream: Stream, line: String, emit: &mut dyn FnMut(Output)) {
        if stream == Stream::Stderr {
            if self.format == OutputFormat::Antigravity {
                self.antigravity_denied_veecut |= antigravity_veecut_denied(&line);
                if antigravity_signed_out(&line) {
                    let signed_out = Unavailable::reported(
                        AgentKind::Antigravity,
                        FailureKind::SignedOut,
                        None,
                        &line,
                    );
                    // As before, it fails the run whatever the exit code.
                    self.failure = Some(Reported {
                        error: signed_out.into(),
                        terminal: true,
                    });
                }
            }
            return emit(Output::Log(line));
        }
        if self.format == OutputFormat::Plain {
            return emit(Output::Answer(line));
        }
        let Ok(mut json) = serde_json::from_str::<serde_json::Value>(&line) else {
            return emit(Output::Log(line));
        };
        if self.format == OutputFormat::Antigravity {
            return self.decode_antigravity(&mut json, line, emit);
        }
        let reported = self.record(&json);
        self.note_failure(&json);
        let was_rendering = !self.render_tools.is_empty();
        self.track_render(&json);
        let answer = match self.format {
            OutputFormat::Codex
                if json["type"] == "item.completed" && json["item"]["type"] == "agent_message" =>
            {
                json.pointer_mut("/item/text").map(serde_json::Value::take)
            }
            OutputFormat::OpenCode if json["type"] == "text" => {
                json.pointer_mut("/part/text").map(serde_json::Value::take)
            }
            // Subagent (sidechain) text stays in the log, and so does the synthetic message
            // that carries Claude's own error (a top-level `error`).
            OutputFormat::Claude
                if json["type"] == "assistant"
                    && json["parent_tool_use_id"].is_null()
                    && json["error"].is_null() =>
            {
                let text: Vec<&str> = json["message"]["content"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|block| block["type"] == "text")
                    .filter_map(|block| block["text"].as_str())
                    .filter(|text| !text.is_empty())
                    .collect();
                (!text.is_empty()).then(|| text.join("\n\n").into())
            }
            _ => None,
        };
        emit(match answer {
            Some(serde_json::Value::String(text)) => Output::Answer(text),
            _ => Output::Log(line),
        });
        if reported {
            emit(Output::Usage(self.usage.clone()));
        }
        let rendering = !self.render_tools.is_empty();
        if rendering != was_rendering {
            emit(Output::Rendering(rendering));
        }
        self.activity(&json, emit);
    }

    fn decode_antigravity(
        &mut self,
        event: &mut serde_json::Value,
        line: String,
        emit: &mut dyn FnMut(Output),
    ) {
        let answer = match event["event"].as_str() {
            Some("init") => {
                self.usage.free_plan_quota = event["init"]["model"]
                    .as_str()
                    .is_some_and(|model| ANTIGRAVITY_HYDROGEN.contains(&model));
                None
            }
            Some("step_update") if event["step_update"]["step_type"] == "agent_response" => {
                event.pointer_mut("/step_update/text_delta")
            }
            Some("result")
                if !self.antigravity_sent_answer && event["result"]["status"] == "SUCCESS" =>
            {
                event.pointer_mut("/result/response")
            }
            _ => None,
        };
        if let Some(serde_json::Value::String(text)) = answer.map(serde_json::Value::take)
            && !text.is_empty()
        {
            self.antigravity_sent_answer = true;
            emit(Output::Answer(text));
        } else {
            emit(Output::Log(line));
        }
        match event["event"].as_str() {
            Some("step_update") if event["step_update"]["step_type"] == "tool" => {
                self.antigravity_step(&event["step_update"], emit);
            }
            Some("result") => {
                let result = &event["result"];
                // The final event decides: it replaces a sign-in failure read from stderr before
                // it, and a denied action outranks the status it ends with.
                let failure = if result["denied_actions"]
                    .as_array()
                    .is_some_and(|denied| !denied.is_empty())
                {
                    // `denied_actions` names only the tool; the command lines come from the
                    // steps that failed the permission check.
                    let what = if self.antigravity_denied.is_empty() {
                        "was denied a shell action".to_owned()
                    } else {
                        let commands: Vec<String> = self
                            .antigravity_denied
                            .iter()
                            .map(|command| format!("`{command}`"))
                            .collect();
                        format!("was not allowed to run {}", commands.join(", "))
                    };
                    Some(anyhow!(capped(format!(
                        "{} {what}. In VeeCut runs it may run `veecut` commands, each on its own, and what your own Antigravity rules allow.",
                        AgentKind::Antigravity.label()
                    ))))
                } else if let Some(status) = result["status"]
                    .as_str()
                    .filter(|status| *status != "SUCCESS")
                {
                    let error = result["error"].as_str().unwrap_or_default().trim();
                    let kind = if antigravity_signed_out(error) {
                        Some(FailureKind::SignedOut)
                    } else if antigravity_limit(error) {
                        Some(FailureKind::Limit)
                    } else {
                        None
                    };
                    Some(match kind {
                        Some(kind) => {
                            Unavailable::reported(AgentKind::Antigravity, kind, None, error).into()
                        }
                        None if error.is_empty() => {
                            anyhow!("Antigravity ended with status {status}.")
                        }
                        None => anyhow!(error.to_owned()),
                    })
                } else {
                    None
                };
                self.failure = failure.map(|error| Reported {
                    error,
                    terminal: true,
                });
                let reported = &result["usage"];
                if reported.is_object() {
                    // Google's totals include cache reads in input and thinking in output.
                    self.usage.cached_tokens = count(&reported["cache_read_tokens"]);
                    self.usage.input_tokens =
                        count(&reported["input_tokens"]).saturating_sub(self.usage.cached_tokens);
                    self.usage.output_tokens = count(&reported["output_tokens"]);
                    self.usage.turns = result["num_turns"].as_u64();
                    emit(Output::Usage(self.usage.clone()));
                }
            }
            _ => {}
        }
    }

    fn antigravity_step(&mut self, update: &serde_json::Value, emit: &mut dyn FnMut(Output)) {
        let Some(index) = update["step_index"].as_u64() else {
            return;
        };
        let id = index.to_string();
        let info = &update["tool_info"];
        let describe = || {
            let tool = info["name"]
                .as_str()
                .or(update["tool_name"].as_str())
                .unwrap_or_default();
            let inputs = &info["parameters"];
            match tool {
                "run_command" => describe_command(
                    inputs["CommandLine"]
                        .as_str()
                        .or(inputs["command"].as_str())
                        .unwrap_or_default(),
                ),
                "view_file" => describe_tool("read", inputs),
                "write_to_file" | "replace_file_content" | "multi_replace_file_content" => {
                    describe_tool("edit", inputs)
                }
                _ => describe_tool(tool, inputs),
            }
        };
        let now = Instant::now();
        let was_rendering = !self.render_tools.is_empty();
        match update["state"].as_str() {
            Some("ACTIVE") if !self.pending_steps.contains_key(&id) => {
                let step = describe();
                // An ACTIVE event may announce the tool before supplying its command.
                if step.kind == StepKind::Command && info["parameters"].is_null() {
                    return;
                }
                let rendering = step.kind == StepKind::Render;
                self.begin_step(&id, step, now, emit);
                if rendering {
                    self.render_tools.insert(id);
                }
            }
            // ERROR is a finished step that failed.
            Some(state @ ("DONE" | "ERROR")) => {
                self.render_tools.remove(&id);
                let (observed, step) = self
                    .pending_steps
                    .remove(&id)
                    .map_or_else(|| (None, describe()), |(start, step)| (Some(start), step));
                let start = update["duration_seconds"]
                    .as_f64()
                    .and_then(|seconds| Duration::try_from_secs_f64(seconds).ok())
                    .and_then(|duration| now.checked_sub(duration))
                    .or(observed);
                let ok = state == "DONE" && info["error"].is_null();
                let result = if ok {
                    result_text(&info["output"])
                } else {
                    info["error"]["message"]
                        .as_str()
                        .unwrap_or("The agent reported that this step failed.")
                };
                let inputs = &info["parameters"];
                if state == "ERROR"
                    && result
                        .trim_start()
                        .to_ascii_lowercase()
                        .starts_with("permission check failed")
                    && let Some(command) = inputs["CommandLine"]
                        .as_str()
                        .or(inputs["command"].as_str())
                {
                    let command = command.split_whitespace().collect::<Vec<_>>().join(" ");
                    if !command.is_empty() && !self.antigravity_denied.contains(&command) {
                        self.antigravity_denied.push(command);
                    }
                }
                emit(step.output(id, start, Some(now), Some(ok), result));
            }
            _ => {}
        }
        let rendering = !self.render_tools.is_empty();
        if rendering != was_rendering {
            emit(Output::Rendering(rendering));
        }
    }

    fn activity(&mut self, event: &serde_json::Value, emit: &mut dyn FnMut(Output)) {
        let event_type = event["type"].as_str().unwrap_or_default();
        match self.format {
            OutputFormat::Claude if matches!(event_type, "assistant" | "user") => {
                for block in event["message"]["content"].as_array().into_iter().flatten() {
                    match block["type"].as_str() {
                        Some("tool_use") => {
                            let (Some(id), Some(tool)) =
                                (block["id"].as_str(), block["name"].as_str())
                            else {
                                continue;
                            };
                            if tool == "TodoWrite" && event["parent_tool_use_id"].is_null() {
                                emit_plan(&block["input"]["todos"], emit);
                            }
                            self.begin_step(
                                id,
                                describe_tool(tool, &block["input"]),
                                Instant::now(),
                                emit,
                            );
                        }
                        Some("tool_result") => {
                            let Some(id) = block["tool_use_id"].as_str() else {
                                continue;
                            };
                            let Some((start, step)) = self.pending_steps.remove(id) else {
                                continue;
                            };
                            let ok = block["is_error"] != true;
                            let mut result = result_text(&block["content"]);
                            if !ok && result.trim().is_empty() {
                                result = "The agent reported that this step failed.";
                            }
                            emit(step.output(
                                id.into(),
                                Some(start),
                                Some(Instant::now()),
                                Some(ok),
                                result,
                            ));
                        }
                        _ => {}
                    }
                }
            }
            OutputFormat::OpenCode if event_type == "tool_use" => {
                let part = &event["part"];
                let state = &part["state"];
                let (Some(tool), Some(status)) = (part["tool"].as_str(), state["status"].as_str())
                else {
                    return;
                };
                if tool == "todowrite" && status == "completed" {
                    emit_plan(&state["input"]["todos"], emit);
                }
                let Some(id) = part["id"].as_str().or(part["callID"].as_str()) else {
                    return;
                };
                let now = Instant::now();
                match status {
                    "running" => {
                        self.begin_step(id, describe_tool(tool, &state["input"]), now, emit);
                    }
                    "completed" | "error" => {
                        let exit = if tool == "bash" {
                            state["metadata"].get("exit")
                        } else {
                            None
                        };
                        let ok = status == "completed"
                            && exit.is_none_or(|code| code.as_i64() == Some(0));
                        let output = if status == "error" {
                            &state["error"]
                        } else {
                            &state["output"]
                        };
                        let start = state["time"]["end"]
                            .as_u64()
                            .zip(state["time"]["start"].as_u64())
                            .and_then(|(end, start)| {
                                now.checked_sub(Duration::from_millis(end.checked_sub(start)?))
                            });
                        let fallback;
                        let mut result = result_text(output);
                        if !ok && result.trim().is_empty() {
                            fallback =
                                command_error(exit.and_then(serde_json::Value::as_i64), status);
                            result = &fallback;
                        }
                        let (start, step) = match self.pending_steps.remove(id) {
                            Some((observed, step)) => (start.or(Some(observed)), step),
                            None => (start, describe_tool(tool, &state["input"])),
                        };
                        emit(step.output(id.into(), start, Some(now), Some(ok), result));
                    }
                    _ => {}
                }
            }
            OutputFormat::Codex
                if matches!(
                    event_type,
                    "item.started" | "item.updated" | "item.completed"
                ) =>
            {
                let item = &event["item"];
                if item["type"] == "todo_list" {
                    return emit_plan(&item["items"], emit);
                }
                let Some(id) = item["id"].as_str() else {
                    return;
                };
                let now = Instant::now();
                if event_type == "item.started" {
                    if let Some(step) = describe_codex_item(item) {
                        self.begin_step(id, step, now, emit);
                    }
                } else if event_type == "item.completed" {
                    let (start, step) = match self.pending_steps.remove(id) {
                        Some((start, step)) => (Some(start), step),
                        None => {
                            let Some(step) = describe_codex_item(item) else {
                                return;
                            };
                            (None, step)
                        }
                    };
                    let status = item["status"].as_str().unwrap_or_default();
                    let exit = item["exit_code"].as_i64();
                    let ok = step.kind != StepKind::Error
                        && !matches!(status, "failed" | "declined")
                        && exit.unwrap_or(0) == 0;
                    let fallback;
                    let mut result = item["error"]["message"]
                        .as_str()
                        .or(item["message"].as_str())
                        .or(item["aggregated_output"].as_str())
                        .unwrap_or_else(|| result_text(&item["result"]["content"]));
                    if !ok && result.trim().is_empty() {
                        fallback = command_error(exit, status);
                        result = &fallback;
                    }
                    emit(step.output(id.into(), start, Some(now), Some(ok), result));
                }
            }
            _ => {}
        }
    }

    fn begin_step(
        &mut self,
        id: &str,
        step: StepDescription,
        now: Instant,
        emit: &mut dyn FnMut(Output),
    ) {
        if self.pending_steps.contains_key(id) {
            return;
        }
        emit(step.output(id.into(), Some(now), None, None, ""));
        self.pending_steps.insert(id.into(), (now, step));
    }

    /// ponytail: only explicit VeeCut render commands and reported tool lifecycles. A CLI
    /// without tool-start events still gets the normal timeout; don't infer work from prose.
    fn track_render(&mut self, event: &serde_json::Value) {
        use serde_json::Value;
        let event_type = event["type"].as_str().unwrap_or_default();
        let mut tool = |id: &Value, command: &Value, started: bool| {
            if let Some(id) = id.as_str() {
                if started {
                    if command.as_str().is_some_and(is_render_command) {
                        self.render_tools.insert(id.to_owned());
                    }
                } else {
                    self.render_tools.remove(id);
                }
            }
        };
        match (self.format, event_type) {
            (OutputFormat::Codex, "item.started" | "item.completed")
                if event["item"]["type"] == "command_execution" =>
            {
                let item = &event["item"];
                tool(&item["id"], &item["command"], event_type == "item.started");
            }
            (OutputFormat::OpenCode, "tool_use") if event["part"]["tool"] == "bash" => {
                let part = &event["part"];
                let state = &part["state"];
                match state["status"].as_str() {
                    Some("running") => tool(&part["id"], &state["input"]["command"], true),
                    Some("completed" | "error") => tool(&part["id"], &Value::Null, false),
                    _ => {}
                }
            }
            (OutputFormat::Claude, "assistant" | "user") => {
                for block in event["message"]["content"].as_array().into_iter().flatten() {
                    match block["type"].as_str() {
                        Some("tool_use") if block["name"] == "Bash" => {
                            tool(&block["id"], &block["input"]["command"], true);
                        }
                        Some("tool_result") => tool(&block["tool_use_id"], &Value::Null, false),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    /// Keeps a failure the CLI reports in its own error events and fields: Claude's main-thread
    /// assistant-level `error` and an `is_error` result, Codex's `turn.failed` and OpenCode's
    /// `error` events (Antigravity's are read in [`Decoder::decode_antigravity`]). Assistant
    /// text and tool output are never read, so a reply that quotes "rate limit" cannot fail a
    /// run or switch agents; Codex's `error` events only report reconnects.
    fn note_failure(&mut self, event: &serde_json::Value) {
        match (self.format, event["type"].as_str().unwrap_or_default()) {
            (OutputFormat::Claude, "assistant") if event["parent_tool_use_id"].is_null() => {
                let Some(code) = event["error"].as_str() else {
                    return;
                };
                let kind = match code {
                    "authentication_failed" | "oauth_org_not_allowed" => {
                        Some(FailureKind::SignedOut)
                    }
                    "rate_limit" | "billing_error" => Some(FailureKind::Limit),
                    _ => None,
                };
                self.claude_error = kind;
                let text = result_text(&event["message"]["content"]);
                let said = if text.trim().is_empty() { code } else { text };
                self.failure = Some(self.reported(AgentKind::Claude, kind, said, false));
            }
            (OutputFormat::Claude, "result") => {
                self.failure = (event["is_error"] == true).then(|| {
                    let said = event["result"]
                        .as_str()
                        .filter(|text| !text.trim().is_empty())
                        .or(event["subtype"].as_str())
                        .unwrap_or("an error");
                    let kind = self.claude_error.or_else(|| claude_result_kind(said));
                    self.reported(AgentKind::Claude, kind, said, true)
                });
            }
            (OutputFormat::Codex, "turn.failed") => {
                let said = event["error"]["message"]
                    .as_str()
                    .unwrap_or("the turn failed");
                let kind = codex_failure_kind(said);
                self.failure = Some(self.reported(AgentKind::Codex, kind, said, true));
            }
            (OutputFormat::OpenCode, "error") => {
                let error = &event["error"];
                let name = error["name"].as_str().unwrap_or_default();
                let kind = match error["data"]["statusCode"].as_u64() {
                    Some(401 | 403) => Some(FailureKind::SignedOut),
                    Some(429) => Some(FailureKind::Limit),
                    _ if matches!(name, "ProviderModelNotFoundError" | "ModelNotFoundError") => {
                        Some(FailureKind::ModelUnavailable)
                    }
                    _ => None,
                };
                let said = error["data"]["message"]
                    .as_str()
                    .filter(|message| !message.trim().is_empty())
                    .or(Some(name).filter(|name| !name.is_empty()))
                    .unwrap_or("an error");
                self.failure = Some(self.reported(AgentKind::OpenCode, kind, said, false));
            }
            _ => {}
        }
    }

    /// `said`, the CLI's own words, as the run's error: [`Unavailable`] when `kind` is known,
    /// else an ordinary error that names who said it.
    fn reported(
        &self,
        agent: AgentKind,
        kind: Option<FailureKind>,
        said: &str,
        terminal: bool,
    ) -> Reported {
        let error: anyhow::Error = match kind {
            Some(kind) => Unavailable::reported(agent, kind, self.model.as_deref(), said).into(),
            None => anyhow!(capped(format!("{} said: {}", agent.label(), said.trim()))),
        };
        Reported { error, terminal }
    }

    /// Adds the usage `json` reports to the running totals; false when it reports none.
    fn record(&mut self, json: &serde_json::Value) -> bool {
        let usage = &mut self.usage;
        match (self.format, json["type"].as_str().unwrap_or("")) {
            (OutputFormat::OpenCode, "step_finish") => {
                let tokens = &json["part"]["tokens"];
                usage.input_tokens += count(&tokens["input"]);
                usage.output_tokens += count(&tokens["output"]) + count(&tokens["reasoning"]);
                usage.cached_tokens +=
                    count(&tokens["cache"]["read"]) + count(&tokens["cache"]["write"]);
                if let Some(cost) = json["part"]["cost"].as_f64() {
                    *usage.cost_usd.get_or_insert(0.0) += cost;
                }
                *usage.turns.get_or_insert(0) += 1;
                let prompt = count(&tokens["input"])
                    + count(&tokens["cache"]["read"])
                    + count(&tokens["cache"]["write"]);
                if usage.first_request_input_tokens.is_none() && prompt > 0 {
                    usage.first_request_input_tokens = Some(prompt);
                }
            }
            (OutputFormat::Codex, "thread.started") => {
                // The native session file for this thread holds the first request's size.
                self.codex_thread = json["thread_id"].as_str().map(str::to_owned);
                return false;
            }
            (OutputFormat::Codex, "turn.completed") => {
                // Codex counts cached tokens inside input_tokens.
                let reported = &json["usage"];
                let cached = count(&reported["cached_input_tokens"]);
                usage.input_tokens += count(&reported["input_tokens"]).saturating_sub(cached);
                usage.output_tokens += count(&reported["output_tokens"]);
                usage.cached_tokens += cached;
                *usage.turns.get_or_insert(0) += 1;
            }
            (OutputFormat::Claude, "assistant") if !self.claude_done => {
                let message = &json["message"];
                let Some(id) = message["id"]
                    .as_str()
                    .filter(|_| message["usage"].is_object())
                else {
                    return false;
                };
                self.claude_messages
                    .insert(id.to_owned(), claude_usage(&message["usage"]));
                usage.input_tokens = self.claude_messages.values().map(|u| u.input_tokens).sum();
                usage.output_tokens = self.claude_messages.values().map(|u| u.output_tokens).sum();
                usage.cached_tokens = self.claude_messages.values().map(|u| u.cached_tokens).sum();
                let first = claude_usage(&message["usage"]);
                if usage.first_request_input_tokens.is_none()
                    && json["parent_tool_use_id"].is_null()
                    && first.input_tokens + first.cached_tokens > 0
                {
                    usage.first_request_input_tokens =
                        Some(first.input_tokens + first.cached_tokens);
                }
            }
            (OutputFormat::Claude, "result") => {
                // modelUsage covers subagents too (ultracode); usage is the main thread.
                let mut total = Usage::default();
                for model in json["modelUsage"]
                    .as_object()
                    .into_iter()
                    .flat_map(|m| m.values())
                {
                    total.input_tokens += count(&model["inputTokens"]);
                    total.output_tokens += count(&model["outputTokens"]);
                    total.cached_tokens += count(&model["cacheReadInputTokens"])
                        + count(&model["cacheCreationInputTokens"]);
                }
                if total.total_tokens() == 0 {
                    total = claude_usage(&json["usage"]);
                }
                if total.total_tokens() > 0 {
                    usage.input_tokens = total.input_tokens;
                    usage.output_tokens = total.output_tokens;
                    usage.cached_tokens = total.cached_tokens;
                }
                usage.cost_usd = json["total_cost_usd"].as_f64().or(usage.cost_usd);
                usage.turns = json["num_turns"].as_u64().or(usage.turns);
                self.claude_done = true;
            }
            _ => return false,
        }
        true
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

/// A failure the CLI reported in its own error events or fields, and whether it came from the
/// event that ends the run, which makes it fail even a zero exit.
struct Reported {
    error: anyhow::Error,
    terminal: bool,
}

/// Ends a [`run`] or [`run_with_fallback`] call from any thread. Clones share one call: create
/// one per call, hand a clone to the thread that wants to stop it and pass the other in.
///
/// Calling [`Stop::stop`] before an agent starts means it never starts, and neither does any
/// later agent of that call. Calling it after the call ended does nothing.
#[derive(Clone, Default)]
pub struct Stop(Arc<Mutex<Tree>>);

#[derive(Default)]
struct Tree {
    /// The caller called [`Stop::stop`]; it stays set.
    stopped: bool,
    /// Everything the running agent starts, while it runs.
    group: Option<Group>,
}

impl Stop {
    fn lock(&self) -> MutexGuard<'_, Tree> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Kills the running agent and everything it started (MCP servers, hooks, shells), then
    /// returns, and keeps every later agent of the call from starting. [`run`] returns
    /// [`Outcome::Stopped`] once the agent is reaped and its output drained.
    pub fn stop(&self) {
        let mut tree = self.lock();
        tree.stopped = true;
        if let Some(group) = tree.group.take() {
            group.kill();
        }
    }

    /// Ends the running attempt only, for a failure the agent reported, so a fallback agent may
    /// still start on this Stop. Kills under the lock, as [`Stop::stop`] does, so the agent is
    /// not reaped before its group is gone.
    fn end_attempt(&self) {
        let mut tree = self.lock();
        if let Some(group) = tree.group.take() {
            group.kill();
        }
    }

    /// True once the caller called [`Stop::stop`].
    fn is_stopped(&self) -> bool {
        self.lock().stopped
    }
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

/// What the threads around one agent tell [`launch`].
enum Msg {
    Line(Stream, String),
    /// The agent was reaped; true when [`Stop::stop`] was called while it ran.
    Exit(io::Result<ExitStatus>, bool),
}

/// How long output that is still in the pipes may take to arrive after the agent is gone.
const DRAIN: Duration = Duration::from_secs(2);

/// The process one run starts: `program args` in `root`, plus `env` on top of the inherited
/// environment.
struct Spawn<'a> {
    program: &'a Path,
    args: &'a [String],
    root: &'a Path,
    env: &'a [(&'static str, String)],
}

/// `program args`, started the way every agent CLI starts, by [`launch`] and [`sign_in`]
/// alike: an npm `.cmd` shim (Codex, Gemini, OpenCode from npm) runs what it wraps, because
/// cmd.exe would refuse a multi-line prompt, and the PATH is the agent search path.
fn agent_command(program: &Path, args: &[String]) -> Command {
    let unwrapped = if cfg!(windows) {
        npm_shim(program)
    } else {
        None
    };
    let mut command = match unwrapped {
        Some((exe, lead)) => {
            let mut command = Command::new(exe);
            command.args(lead);
            command
        }
        None => Command::new(program),
    };
    command.args(args).env("PATH", search_path());
    command
}

fn launch(spawn: &Spawn, stop: &Stop, on_line: &mut dyn FnMut(Stream, String)) -> Result<Outcome> {
    let Spawn {
        program,
        args,
        root,
        env,
    } = *spawn;
    let mut command = agent_command(program, args);
    command
        .current_dir(root)
        // OpenCode takes its project folder from PWD, which the child would otherwise inherit
        // from wherever the editor or CLI was started.
        .env("PWD", root)
        .envs(env.iter().map(|(key, value)| (key, value)))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // The agent starts in a group that Stop can kill as a whole: a process group of its own on
    // Unix, a job object on Windows (the agent starts suspended and joins it before it runs).
    // ponytail: on Unix a helper that makes its own group or session escapes Stop; the upgrade
    // is walking the process tree before the kill.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_SUSPENDED);
    }
    let mut child = {
        // Spawning under the lock means a concurrent stop() either wins and nothing starts,
        // or finds the group registered and kills it.
        let mut tree = stop.lock();
        if tree.stopped {
            return Ok(Outcome::Stopped);
        }
        let mut child = command
            .spawn()
            .with_context(|| format!("starting {}", program.display()))?;
        match Group::adopt(&child) {
            Ok(group) => tree.group = Some(group),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error).context("grouping the agent's processes");
            }
        }
        child
    };
    // Bounded, so a flood of output waits in the pipe instead of in front of the Exit message.
    let (tx, rx) = mpsc::sync_channel(256);
    forward(
        child.stdout.take().expect("stdout is piped"),
        Stream::Stdout,
        tx.clone(),
    );
    forward(
        child.stderr.take().expect("stderr is piped"),
        Stream::Stderr,
        tx.clone(),
    );
    let watcher = stop.clone();
    thread::spawn(move || {
        wait_for_exit(&mut child);
        let stopped = {
            let mut tree = watcher.lock();
            // An agent that exits on its own can leave helpers behind that hold its pipes open.
            if let Some(group) = tree.group.take() {
                group.kill();
            }
            tree.stopped
        };
        let _ = tx.send(Msg::Exit(child.wait(), stopped));
    });
    // The readers and the watcher own their threads: a helper that escaped the kill and still
    // holds a pipe cannot block this function, it only keeps one idle reader alive.
    let mut exit = None;
    let mut deadline: Option<Instant> = None;
    loop {
        let msg = match deadline {
            None => rx.recv().ok(),
            Some(deadline) => {
                // Queued lines would satisfy even a zero timeout, so check the clock first.
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    None
                } else {
                    rx.recv_timeout(left).ok()
                }
            }
        };
        match msg {
            Some(Msg::Line(stream, line)) => on_line(stream, line),
            Some(Msg::Exit(status, stopped)) => {
                exit = Some((status, stopped));
                deadline = Some(Instant::now() + DRAIN);
            }
            None => break,
        }
    }
    let (status, stopped) = exit.ok_or_else(|| anyhow!("lost track of {}", program.display()))?;
    let status = status.with_context(|| format!("waiting for {}", program.display()))?;
    Ok(if stopped {
        Outcome::Stopped
    } else {
        Outcome::Finished(status)
    })
}

/// Sends every line of `stream` to `tx` until the stream closes or nobody listens.
fn forward(stream: impl Read + Send + 'static, source: Stream, tx: mpsc::SyncSender<Msg>) {
    thread::spawn(move || {
        let mut reader = BufReader::new(stream);
        let mut buf = Vec::new();
        while matches!(reader.read_until(b'\n', &mut buf), Ok(n) if n > 0) {
            let line = String::from_utf8_lossy(&buf)
                .trim_end_matches(['\r', '\n'])
                .to_string();
            buf.clear();
            if tx.send(Msg::Line(source, line)).is_err() {
                break;
            }
        }
    });
}

/// Everything one agent starts, so that Stop and a normal exit can end it all.
#[cfg(unix)]
struct Group(libc::pid_t);

#[cfg(unix)]
impl Group {
    /// The agent leads a process group of its own (see `launch`), which its pid names.
    fn adopt(child: &Child) -> io::Result<Self> {
        Ok(Group(child.id() as libc::pid_t))
    }

    fn kill(&self) {
        // SAFETY: kill(2) takes plain integers. The negative pid names the process group; it
        // outlives a leader that exited first, and `wait_for_exit` keeps the leader unreaped
        // until this ran, so the number cannot belong to another process by now.
        unsafe {
            libc::kill(-self.0, libc::SIGKILL);
        }
    }
}

/// Waits for the agent to exit without reaping it, so that its pid stays reserved while the
/// group is killed.
#[cfg(unix)]
fn wait_for_exit(child: &mut Child) {
    // SAFETY: waitid only writes the zeroed siginfo_t it is given.
    unsafe {
        let mut info: libc::siginfo_t = std::mem::zeroed();
        while libc::waitid(
            libc::P_PID,
            child.id() as libc::id_t,
            &mut info,
            libc::WEXITED | libc::WNOWAIT,
        ) == -1
            && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted
        {}
    }
}

/// A job object that kills every process in it when it is terminated or its last handle closes.
#[cfg(windows)]
struct Group(HANDLE);

// SAFETY: a job handle can be used from any thread.
#[cfg(windows)]
unsafe impl Send for Group {}

#[cfg(windows)]
impl Group {
    /// Puts `child`, which `launch` started suspended, in a new job and lets it run, so it
    /// cannot start a helper before it belongs to the job.
    fn adopt(child: &Child) -> io::Result<Self> {
        use std::os::windows::io::AsRawHandle;
        // SAFETY: plain Win32 calls on handles owned here; `Group`'s Drop closes the job on
        // every early return.
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return Err(io::Error::last_os_error());
            }
            let group = Group(job);
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            ) == 0
                || AssignProcessToJobObject(job, child.as_raw_handle()) == 0
            {
                return Err(io::Error::last_os_error());
            }
            resume(child.id())?;
            Ok(group)
        }
    }

    fn kill(&self) {
        // SAFETY: the handle is a job object owned by `self`.
        unsafe {
            TerminateJobObject(self.0, 1);
        }
    }
}

#[cfg(windows)]
impl Drop for Group {
    fn drop(&mut self) {
        // SAFETY: the handle is owned by `self` and closed once.
        unsafe {
            CloseHandle(self.0);
        }
    }
}

/// Resumes the thread of the suspended process `pid`; std does not hand out its thread handle.
#[cfg(windows)]
fn resume(pid: u32) -> io::Result<()> {
    // SAFETY: plain Win32 calls; every handle opened here is closed here.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let mut entry: THREADENTRY32 = std::mem::zeroed();
        entry.dwSize = size_of::<THREADENTRY32>() as u32;
        let mut resumed = false;
        let mut more = Thread32First(snapshot, &mut entry);
        while more != 0 {
            if entry.th32OwnerProcessID == pid {
                let thread = OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID);
                if !thread.is_null() {
                    resumed |= ResumeThread(thread) != u32::MAX;
                    CloseHandle(thread);
                }
            }
            more = Thread32Next(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
        if resumed {
            Ok(())
        } else {
            Err(io::Error::other("the agent's thread could not be resumed"))
        }
    }
}

/// Waits for the agent to exit. std remembers the status, so reaping later is instant.
#[cfg(windows)]
fn wait_for_exit(child: &mut Child) {
    let _ = child.wait();
}

/// PATH plus the folder of the running veecut and the usual install folders, so agents and the
/// tools they need are found even when a desktop app starts with a minimal PATH.
fn search_dirs() -> Vec<PathBuf> {
    search_dirs_for(std::env::current_exe().ok().as_deref())
}

/// The folder next to `exe` when `exe` is a VeeCut product executable (the CLI or Studio),
/// which ships its helpers beside it. Any other executable that links the engine, such as the
/// evaluation harness or a test binary, has no bundled helpers; its folder (`target/debug`)
/// can hold a stale `veecut` that must not shadow the installed one.
fn bundled_dir(exe: &Path) -> Option<&Path> {
    let product = matches!(
        exe.file_stem().and_then(|name| name.to_str()),
        Some("veecut" | "veecut-studio")
    );
    product.then(|| exe.parent()).flatten()
}

fn search_dirs_for(exe: Option<&Path>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(dir) = exe.and_then(bundled_dir) {
        out.push(dir.to_path_buf());
    }
    if let Some(path) = std::env::var_os("PATH") {
        out.extend(std::env::split_paths(&path));
    }
    if let Some(home) = dirs::home_dir() {
        for dir in [
            ".opencode/bin",
            ".local/bin",
            ".bun/bin",
            ".npm-global/bin",
            ".volta/bin",
            ".cargo/bin",
        ] {
            out.push(home.join(dir));
        }
    }
    out.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    let mut seen = std::collections::HashSet::new();
    out.retain(|d| seen.insert(d.clone()));
    out
}

fn search_path() -> OsString {
    std::env::join_paths(search_dirs())
        .unwrap_or_else(|_| std::env::var_os("PATH").unwrap_or_default())
}

pub(crate) fn find_program(name: &str) -> Option<PathBuf> {
    let direct = Path::new(name);
    if direct.components().count() > 1 {
        return direct.is_file().then(|| direct.to_path_buf());
    }
    let exts: &[&str] = if cfg!(windows) {
        &[".exe", ".cmd", ".bat", ""]
    } else {
        &[""]
    };
    search_dirs()
        .into_iter()
        .flat_map(|dir| exts.iter().map(move |ext| dir.join(format!("{name}{ext}"))))
        .find(|p| p.is_file())
}

/// The program and leading arguments an npm `.cmd` shim at `shim` runs, if it is one.
fn npm_shim(shim: &Path) -> Option<(PathBuf, Vec<String>)> {
    if !shim
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd"))
    {
        return None;
    }
    parse_npm_shim(shim.parent()?, &std::fs::read_to_string(shim).ok()?)
}

/// Reads npm cmd-shim's last line: `... "%_prog%" ARGS "%dp0%\TARGET" %*` runs TARGET with the
/// shebang program (`%dp0%\node.exe` when present, else `node` from the PATH), and a shim
/// without `%_prog%` runs `"%dp0%\TARGET" %*` directly.
fn parse_npm_shim(dir: &Path, text: &str) -> Option<(PathBuf, Vec<String>)> {
    let line = text.lines().rev().find(|l| l.trim_end().ends_with("%*"))?;
    let (before, rest) = line.split_once("\"%dp0%\\")?;
    let target = dir.join(rest.split_once('"')?.0);
    let Some((_, args)) = before.split_once("\"%_prog%\"") else {
        return Some((target, Vec::new()));
    };
    let prog = text
        .lines()
        .filter_map(|l| l.trim().strip_prefix("SET \"_prog="))
        .last()?
        .trim_end_matches('"');
    let bundled = dir.join(format!("{prog}.exe"));
    let program = if bundled.is_file() {
        bundled
    } else {
        find_program(prog)?
    };
    let mut lead: Vec<String> = args.split_whitespace().map(str::to_owned).collect();
    lead.push(target.to_string_lossy().into_owned());
    Some((program, lead))
}

#[cfg(test)]
mod search_tests {
    use super::*;

    #[test]
    fn only_a_product_executable_puts_its_folder_ahead_of_the_installed_tools() {
        let build = Path::new("/nowhere/target/debug");
        for product in ["veecut", "veecut-studio", "veecut.exe", "veecut-studio.exe"] {
            let dirs = search_dirs_for(Some(&build.join(product)));
            assert_eq!(dirs.first().map(PathBuf::as_path), Some(build), "{product}");
        }
        // The harness and test binaries sit beside whatever `cargo build` left there, which can
        // be an older `veecut` than the installed one, so their folder is not searched.
        for helper in ["veecut-eval", "veecut-eval.exe", "veecut_engine-3f9a1c2b7d"] {
            let dirs = search_dirs_for(Some(&build.join(helper)));
            assert!(!dirs.iter().any(|dir| dir == build), "{helper}: {dirs:?}");
        }
        assert!(!search_dirs_for(None).iter().any(|dir| dir == build));
    }

    /// The shims `npm install -g` writes (npm/cmd-shim), for a node script and a native binary.
    #[test]
    fn npm_shims_resolve_to_the_program_they_run() {
        const HEAD: &str = "@ECHO off\r\nGOTO start\r\n:find_dp0\r\nSET dp0=%~dp0\r\nEXIT /b\r\n:start\r\nSETLOCAL\r\nCALL :find_dp0\r\n";
        let dir = tempfile::tempdir().unwrap();
        let node = dir.path().join("node.exe");
        std::fs::write(&node, b"").unwrap();
        let script = format!(
            "{HEAD}\r\nIF EXIST \"%dp0%\\node.exe\" (\r\n  SET \"_prog=%dp0%\\node.exe\"\r\n) ELSE (\r\n  SET \"_prog=node\"\r\n)\r\n\r\nendLocal & goto #_undefined_# 2>NUL || title %COMSPEC% & set PATHEXT=%PATHEXT:;.JS;=;% & \"%_prog%\" --no-warnings \"%dp0%\\node_modules\\@openai\\codex\\bin\\codex.js\" %*\r\n"
        );
        let (program, lead) = parse_npm_shim(dir.path(), &script).unwrap();
        assert_eq!(program, node);
        let target = dir.path().join(r"node_modules\@openai\codex\bin\codex.js");
        assert_eq!(
            lead,
            ["--no-warnings".to_string(), target.display().to_string()]
        );

        let native = format!("{HEAD}\"%dp0%\\node_modules\\tool\\bin\\tool.exe\"   %*\r\n");
        let (program, lead) = parse_npm_shim(dir.path(), &native).unwrap();
        assert_eq!(program, dir.path().join(r"node_modules\tool\bin\tool.exe"));
        assert!(lead.is_empty());

        assert!(parse_npm_shim(dir.path(), "@echo off\r\nnode tool.js %*\r\n").is_none());
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// Runs `launch` on a fake agent (`sh -c script`); fails instead of hanging when it does.
    fn run_sh(
        root: &Path,
        script: &str,
        stop: &Stop,
        mut on_line: impl FnMut(&str) + Send + 'static,
    ) -> Outcome {
        let (root, script, stop) = (root.to_owned(), script.to_owned(), stop.clone());
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let args = ["-c".to_string(), script];
            let spawn = Spawn {
                program: Path::new("/bin/sh"),
                args: &args,
                root: &root,
                env: &[],
            };
            let result = launch(&spawn, &stop, &mut |_, line| on_line(&line));
            let _ = tx.send(result);
        });
        rx.recv_timeout(Duration::from_secs(20))
            .expect("run did not return")
            .unwrap()
    }

    /// The fake agents print `helper <pid>` for the `sleep 300` they leave in the background.
    fn note_helper(pid: &AtomicU32, line: &str) {
        if let Some(n) = line.strip_prefix("helper ") {
            pid.store(n.trim().parse().unwrap(), Ordering::SeqCst);
        }
    }

    /// A zombie that init has not reaped yet counts as gone.
    fn alive(pid: u32) -> bool {
        let out = Command::new("ps")
            .args(["-o", "stat=", "-p", &pid.to_string()])
            .output()
            .unwrap();
        let stat = String::from_utf8_lossy(&out.stdout);
        !stat.trim().is_empty() && !stat.trim().starts_with('Z')
    }

    fn assert_gone(pid: u32) {
        assert_ne!(pid, 0, "the agent printed no helper pid");
        for _ in 0..100 {
            if !alive(pid) {
                return;
            }
            thread::sleep(Duration::from_millis(50));
        }
        let _ = Command::new("kill").arg(pid.to_string()).status();
        panic!("helper {pid} is still running");
    }

    #[test]
    fn stop_ends_the_agent_and_its_helpers() {
        let tmp = tempfile::tempdir().unwrap();
        let stop = Stop::default();
        let pid = Arc::new(AtomicU32::new(0));
        let (stopper, seen) = (stop.clone(), pid.clone());
        let outcome = run_sh(
            tmp.path(),
            "sleep 300 & echo helper $!; wait",
            &stop,
            move |line| {
                note_helper(&seen, line);
                if seen.load(Ordering::SeqCst) != 0 {
                    stopper.stop();
                }
            },
        );
        assert!(matches!(outcome, Outcome::Stopped));
        assert_gone(pid.load(Ordering::SeqCst));
    }

    #[test]
    fn stop_from_another_thread_ends_a_silent_agent() {
        let tmp = tempfile::tempdir().unwrap();
        let stop = Stop::default();
        let stopper = stop.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(300));
            stopper.stop();
        });
        let outcome = run_sh(tmp.path(), "sleep 300", &stop, |_| {});
        assert!(matches!(outcome, Outcome::Stopped));
    }

    #[test]
    fn stop_before_the_agent_starts_means_it_never_starts() {
        let tmp = tempfile::tempdir().unwrap();
        let marker = tmp.path().join("ran");
        let stop = Stop::default();
        stop.stop();
        let outcome = run_sh(
            tmp.path(),
            &format!("touch '{}'", marker.display()),
            &stop,
            |_| {},
        );
        assert!(matches!(outcome, Outcome::Stopped));
        assert!(!marker.exists());
    }

    #[test]
    fn a_drive_failure_ends_only_its_attempt_and_a_caller_stop_ends_the_call() {
        let tmp = tempfile::tempdir().unwrap();
        let stop = Stop::default();
        let error = {
            let args = [
                "-c".to_string(),
                "echo 'Error: FreeUsageLimitError' >&2; sleep 300".to_string(),
            ];
            let spawn = Spawn {
                program: Path::new("/bin/sh"),
                args: &args,
                root: tmp.path(),
                env: &[],
            };
            let model = Some(OPENCODE_DEFAULT_MODEL);
            drive(&spawn, &stop, OutputFormat::OpenCode, model, &mut |_| {}).unwrap_err()
        };
        assert_eq!(
            error
                .downcast_ref::<Unavailable>()
                .map(|failure| failure.kind),
            Some(FailureKind::Limit)
        );
        // The failure ended that attempt, not the call: the next agent on this Stop runs.
        let ran = tmp.path().join("ran");
        let outcome = run_sh(
            tmp.path(),
            &format!("touch '{}'", ran.display()),
            &stop,
            |_| {},
        );
        assert!(matches!(outcome, Outcome::Finished(status) if status.success()));
        assert!(ran.exists());
        // The caller's stop between attempts means the next one never starts.
        stop.stop();
        let later = tmp.path().join("later");
        let outcome = run_sh(
            tmp.path(),
            &format!("touch '{}'", later.display()),
            &stop,
            |_| {},
        );
        assert!(matches!(outcome, Outcome::Stopped));
        assert!(!later.exists());
    }

    #[test]
    fn an_agent_that_exits_cannot_leave_helpers_holding_its_output() {
        let tmp = tempfile::tempdir().unwrap();
        let pid = Arc::new(AtomicU32::new(0));
        let seen = pid.clone();
        let outcome = run_sh(
            tmp.path(),
            "sleep 300 & echo helper $!",
            &Stop::default(),
            move |line| note_helper(&seen, line),
        );
        assert!(matches!(outcome, Outcome::Finished(status) if status.success()));
        assert_gone(pid.load(Ordering::SeqCst));
    }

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

    /// Kills a helper that escaped the group on purpose, even when the test fails.
    struct KillOnDrop(Arc<AtomicU32>);

    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            let pid = self.0.load(Ordering::SeqCst);
            if pid != 0 {
                let _ = Command::new("kill").arg(pid.to_string()).status();
            }
        }
    }

    #[test]
    fn a_helper_outside_the_group_cannot_hold_run_open() {
        let tmp = tempfile::tempdir().unwrap();
        let pid = Arc::new(AtomicU32::new(0));
        let _cleanup = KillOnDrop(pid.clone());
        let seen = pid.clone();
        // `set -m` gives the background job a process group of its own, out of reach of Stop.
        let outcome = run_sh(
            tmp.path(),
            "set -m; sleep 300 & echo helper $!",
            &Stop::default(),
            move |line| note_helper(&seen, line),
        );
        assert!(matches!(outcome, Outcome::Finished(status) if status.success()));
    }
}

/// The Unix tests above, on Windows: PowerShell is the fake agent, `ping` the helper it leaves.
#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};
    use windows_sys::Win32::Foundation::WAIT_TIMEOUT;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };

    /// Starts a helper that outlives the script unless its job is killed, and prints its pid.
    /// Single quotes only: PowerShell 5.1 mangles escaped double quotes in `-Command`.
    const HELPER: &str = "$p = Start-Process ping.exe -ArgumentList '-n','300','127.0.0.1' -NoNewWindow -PassThru; 'helper ' + $p.Id";

    fn run_ps(
        root: &Path,
        script: &str,
        stop: &Stop,
        mut on_line: impl FnMut(&str) + Send + 'static,
    ) -> Outcome {
        let (root, script, stop) = (root.to_owned(), script.to_owned(), stop.clone());
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let args = ["-NoProfile", "-NonInteractive", "-Command", &script].map(String::from);
            let spawn = Spawn {
                program: Path::new("powershell.exe"),
                args: &args,
                root: &root,
                env: &[],
            };
            let result = launch(&spawn, &stop, &mut |_, line| on_line(&line));
            let _ = tx.send(result);
        });
        rx.recv_timeout(Duration::from_secs(60))
            .expect("run did not return")
            .unwrap()
    }

    fn note_helper(pid: &AtomicU32, line: &str) {
        if let Some(n) = line.strip_prefix("helper ") {
            pid.store(n.trim().parse().unwrap(), Ordering::SeqCst);
        }
    }

    fn assert_gone(pid: u32) {
        assert_ne!(pid, 0, "the agent printed no helper pid");
        // SAFETY: plain Win32 calls; the handle is closed here.
        unsafe {
            let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
            if process.is_null() {
                return; // already gone
            }
            let waited = WaitForSingleObject(process, 5_000);
            CloseHandle(process);
            assert_ne!(waited, WAIT_TIMEOUT, "helper {pid} is still running");
        }
    }

    #[test]
    fn stop_ends_the_agent_and_its_helpers() {
        let tmp = tempfile::tempdir().unwrap();
        let stop = Stop::default();
        let pid = Arc::new(AtomicU32::new(0));
        let (stopper, seen) = (stop.clone(), pid.clone());
        let outcome = run_ps(
            tmp.path(),
            &format!("{HELPER}; Wait-Process -Id $p.Id"),
            &stop,
            move |line| {
                note_helper(&seen, line);
                if seen.load(Ordering::SeqCst) != 0 {
                    stopper.stop();
                }
            },
        );
        assert!(matches!(outcome, Outcome::Stopped));
        assert_gone(pid.load(Ordering::SeqCst));
    }

    #[test]
    fn stop_from_another_thread_ends_a_silent_agent() {
        let tmp = tempfile::tempdir().unwrap();
        let stop = Stop::default();
        let stopper = stop.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(300));
            stopper.stop();
        });
        let outcome = run_ps(tmp.path(), "Start-Sleep 300", &stop, |_| {});
        assert!(matches!(outcome, Outcome::Stopped));
    }

    #[test]
    fn stop_before_the_agent_starts_means_it_never_starts() {
        let tmp = tempfile::tempdir().unwrap();
        let marker = tmp.path().join("ran");
        let stop = Stop::default();
        stop.stop();
        let script = format!("New-Item -ItemType File '{}'", marker.display());
        let outcome = run_ps(tmp.path(), &script, &stop, |_| {});
        assert!(matches!(outcome, Outcome::Stopped));
        assert!(!marker.exists());
    }

    #[test]
    fn a_drive_failure_ends_only_its_attempt_and_a_caller_stop_ends_the_call() {
        let tmp = tempfile::tempdir().unwrap();
        let stop = Stop::default();
        let error = {
            // Single quotes only, as in HELPER.
            let script =
                "[Console]::Error.WriteLine('Error: FreeUsageLimitError'); Start-Sleep 300";
            let args = ["-NoProfile", "-NonInteractive", "-Command", script].map(String::from);
            let spawn = Spawn {
                program: Path::new("powershell.exe"),
                args: &args,
                root: tmp.path(),
                env: &[],
            };
            let model = Some(OPENCODE_DEFAULT_MODEL);
            drive(&spawn, &stop, OutputFormat::OpenCode, model, &mut |_| {}).unwrap_err()
        };
        assert_eq!(
            error
                .downcast_ref::<Unavailable>()
                .map(|failure| failure.kind),
            Some(FailureKind::Limit)
        );
        // The failure ended that attempt, not the call: the next agent on this Stop runs.
        let ran = tmp.path().join("ran");
        let script = format!("New-Item -ItemType File '{}'", ran.display());
        let outcome = run_ps(tmp.path(), &script, &stop, |_| {});
        assert!(matches!(outcome, Outcome::Finished(status) if status.success()));
        assert!(ran.exists());
        // The caller's stop between attempts means the next one never starts.
        stop.stop();
        let later = tmp.path().join("later");
        let script = format!("New-Item -ItemType File '{}'", later.display());
        let outcome = run_ps(tmp.path(), &script, &stop, |_| {});
        assert!(matches!(outcome, Outcome::Stopped));
        assert!(!later.exists());
    }

    #[test]
    fn an_agent_that_exits_cannot_leave_helpers_holding_its_output() {
        let tmp = tempfile::tempdir().unwrap();
        let pid = Arc::new(AtomicU32::new(0));
        let seen = pid.clone();
        let outcome = run_ps(tmp.path(), HELPER, &Stop::default(), move |line| {
            note_helper(&seen, line)
        });
        assert!(matches!(outcome, Outcome::Finished(status) if status.success()));
        assert_gone(pid.load(Ordering::SeqCst));
    }

    #[test]
    fn the_run_environment_reaches_the_agent() {
        let tmp = tempfile::tempdir().unwrap();
        let args = ["-NoProfile", "-Command", "$env:LEAN_PROBE"].map(String::from);
        let env = [("LEAN_PROBE", "on".to_string())];
        let spawn = Spawn {
            program: Path::new("powershell.exe"),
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
    }

    /// A multi-line prompt reaches an agent installed by npm, whose `.cmd` shim cmd.exe would
    /// refuse to pass it to.
    #[test]
    fn a_multi_line_prompt_reaches_an_npm_installed_agent() {
        // The shim's other branch, node from the PATH; the bundled node.exe is unit-tested.
        if find_program("node").is_none() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let bin = tmp.path().join("npm");
        std::fs::create_dir_all(bin.join("node_modules/fake/bin")).unwrap();
        std::fs::write(
            bin.join("node_modules/fake/bin/fake.js"),
            "console.log(process.argv[2])\n",
        )
        .unwrap();
        let shim = bin.join("fake.cmd");
        std::fs::write(
            &shim,
            "@ECHO off\r\nGOTO start\r\n:find_dp0\r\nSET dp0=%~dp0\r\nEXIT /b\r\n:start\r\nSETLOCAL\r\nCALL :find_dp0\r\n\r\nIF EXIST \"%dp0%\\node.exe\" (\r\n  SET \"_prog=%dp0%\\node.exe\"\r\n) ELSE (\r\n  SET \"_prog=node\"\r\n)\r\n\r\nendLocal & goto #_undefined_# 2>NUL || title %COMSPEC% & set PATHEXT=%PATHEXT:;.JS;=;% & \"%_prog%\"  \"%dp0%\\node_modules\\fake\\bin\\fake.js\" %*\r\n",
        )
        .unwrap();
        let args = ["first line\nsecond \"line\" 100%".to_string()];
        let spawn = Spawn {
            program: &shim,
            args: &args,
            root: tmp.path(),
            env: &[],
        };
        let mut lines = Vec::new();
        let outcome = launch(&spawn, &Stop::default(), &mut |_, line| lines.push(line)).unwrap();
        assert!(matches!(outcome, Outcome::Finished(status) if status.success()));
        assert_eq!(lines, ["first line", "second \"line\" 100%"]);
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
    use super::*;

    /// Decodes every line as stdout, in order.
    fn decode_all(format: OutputFormat, lines: &[&str]) -> Vec<Output> {
        let mut decoder = Decoder::new(format);
        let mut out = Vec::new();
        for line in lines {
            decoder.decode(Stream::Stdout, (*line).into(), &mut |o| out.push(o));
        }
        out
    }

    fn last_usage(out: &[Output]) -> Usage {
        out.iter()
            .rev()
            .find_map(|o| match o {
                Output::Usage(usage) => Some(usage.clone()),
                _ => None,
            })
            .expect("a usage snapshot")
    }

    /// Decodes every line as stdout for a run of `model`; returns the output and the failure
    /// the CLI reported.
    fn decode_failure(
        format: OutputFormat,
        model: Option<&str>,
        lines: &[&str],
    ) -> (Vec<Output>, Option<Reported>) {
        let mut decoder = Decoder {
            model: model.map(str::to_owned),
            ..Decoder::new(format)
        };
        let mut out = Vec::new();
        for line in lines {
            decoder.decode(Stream::Stdout, (*line).into(), &mut |o| out.push(o));
        }
        (out, decoder.failure)
    }

    /// The [`Unavailable`] a reported failure is; `None` for an ordinary error.
    fn unavailable_in(reported: &Reported) -> Option<&Unavailable> {
        reported.error.downcast_ref()
    }

    #[test]
    fn antigravity_stream_preserves_deltas_tools_and_final_usage() {
        let out = decode_all(
            OutputFormat::Antigravity,
            &[
                r#"{"event":"init","init":{"model":"gemini-4-hydrogen-medium"}}"#,
                r#"{"event":"step_update","step_update":{"step_index":4,"state":"ACTIVE","step_type":"tool","tool_name":"run_command","tool_info":{"parameters":{"CommandLine":"veecut ops --json"}}}}"#,
                r#"{"event":"step_update","step_update":{"step_index":4,"state":"DONE","step_type":"tool","tool_name":"run_command","duration_seconds":0.07,"tool_info":{"name":"run_command","output":"{\"applied\":[{}]}"}}}"#,
                r#"{"event":"step_update","step_update":{"step_index":5,"state":"ACTIVE","step_type":"agent_response","text_delta":"Captions "}}"#,
                r#"{"event":"step_update","step_update":{"step_index":5,"state":"DONE","step_type":"agent_response","text_delta":"updated.\n","usage":{"input_tokens":10302,"output_tokens":582,"thinking_tokens":551,"cache_read_tokens":8113,"total_tokens":10884}}}"#,
                r#"{"event":"result","result":{"status":"SUCCESS","response":"Captions updated.\n","num_turns":1,"usage":{"input_tokens":10418,"output_tokens":589,"thinking_tokens":551,"cache_read_tokens":8113,"total_tokens":11007}}}"#,
            ],
        );
        let labels = out
            .iter()
            .filter_map(|event| match event {
                Output::Step {
                    kind: StepKind::Edit,
                    label,
                    ok,
                    ..
                } => Some((label.as_str(), *ok)),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            labels,
            [
                ("Running veecut ops", None),
                ("Ran veecut ops, 1 change", Some(true))
            ]
        );
        let answer: String = out
            .iter()
            .filter_map(|event| match event {
                Output::Answer(text) => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(answer, "Captions updated.\n");
        let usage = last_usage(&out);
        assert_eq!(
            (usage.input_tokens, usage.output_tokens, usage.cached_tokens),
            (2305, 589, 8113)
        );
        assert_eq!(usage.total_tokens(), 11007);
        assert_eq!(usage.turns, Some(1));
        assert!(usage.summary(7.0).contains("free plan quota"));
    }

    #[test]
    fn antigravity_model_choices_include_live_labels_and_the_free_badge() {
        let list = parse_antigravity_models(
            "Available models:\ngemini-4-hydrogen-medium  Gemini 4 Hydrogen (Medium)\n\
             gemini-4-neon-xhigh  Gemini 4 Neon (XHigh)\n\
             gemini-3.8-flash-high  Gemini 3.8 Flash (High)\n",
        )
        .collect::<Vec<_>>();
        assert_eq!(list.len(), 2);
        let free = antigravity_model(list[0].0, list[0].1);
        assert_eq!(free.cost, ModelCost::Free);
        assert_eq!(free.note, "free Google account, weekly limit");
        assert!(free.sees_pictures);
        assert_eq!(free.name, "Gemini 4 Hydrogen (Medium)");
        assert_eq!(
            antigravity_model(list[1].0, list[1].1).cost,
            ModelCost::GoogleAiPro
        );
    }

    #[test]
    fn antigravity_doctor_checks_the_users_veecut_allow_rule_read_only() {
        let tmp = tempfile::tempdir().unwrap();
        let settings = tmp.path().join("settings.json");
        let status = |signed_in| {
            antigravity_status(
                Ok(if signed_in {
                    CheckOutput {
                        success: true,
                        stdout: "gemini-4-hydrogen-medium  Gemini 4 Hydrogen (Medium)".into(),
                        stderr: String::new(),
                    }
                } else {
                    CheckOutput { success: false, stdout: String::new(), stderr: "Error: Please sign in to view available models. Launch the CLI without arguments to sign in.".into() }
                }),
                Some(&settings),
            )
        };
        // Runs add the rule themselves, so neither a missing file nor a missing rule needs a fix.
        assert_eq!(status(true).fix, None);
        let signed_out = status(false);
        assert_eq!(signed_out.readiness, Readiness::SignedOut);
        assert!(signed_out.fix.unwrap().contains("Run agy once to sign in"));
        let rule = r#"{"permissions":{"allow":["command(veecut-extra)","command(git)"]}}"#;
        std::fs::write(&settings, rule).unwrap();
        assert_eq!(status(true).fix, None);
        std::fs::write(
            &settings,
            r#"{"permissions":{"allow":["command(regex:veecut)"]}}"#,
        )
        .unwrap();
        assert_eq!(status(true).fix, None);
        // A file that does not parse leaves runs without the rule, so doctor still asks for it.
        std::fs::write(&settings, r#"{"permissions":{"allow":["command(veecut)"]"#).unwrap();
        assert_eq!(status(true).readiness, Readiness::Ready);
        assert_eq!(status(true).fix.as_deref(), Some(ANTIGRAVITY_ALLOW_FIX));
        let rule = r#"{"permissions":{"allow":["command(veecut)"]}}"#;
        std::fs::write(&settings, rule).unwrap();
        assert_eq!(status(true).readiness, Readiness::Ready);
        assert_eq!(status(true).fix, None);
        assert_eq!(std::fs::read_to_string(settings).unwrap(), rule);
    }

    #[test]
    fn claude_tool_use_results_and_todo_write_make_a_live_feed() {
        let out = decode_all(
            OutputFormat::Claude,
            &[
                r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"tool_use","id":"todo1","name":"TodoWrite","input":{"todos":[{"content":"Read captions","status":"completed","activeForm":"Reading captions"},{"content":"Check the result","status":"in_progress","activeForm":"Checking the result"}]}},{"type":"tool_use","id":"read1","name":"Read","input":{"file_path":"projects/edit/transcript.json"}},{"type":"tool_use","id":"frame1","name":"Read","input":{"file_path":"projects/edit/.cache/frame.png"}}]}}"#,
                r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"read1","content":[{"type":"text","text":"Caption transcript"}]},{"type":"tool_result","tool_use_id":"frame1","content":[{"type":"text","text":"File not found"}],"is_error":true}]}}"#,
                r#"{"type":"assistant","message":{"id":"m2","content":[{"type":"tool_use","id":"frame2","name":"Read","input":{"file_path":"projects/edit/.cache/check.png"}}]}}"#,
                r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"frame2","content":[{"type":"image","source":{"type":"base64","media_type":"image/png","data":"sample"}}]}]}}"#,
            ],
        );
        assert!(out.contains(&Output::Plan(vec![
            PlanItem {
                text: "Read captions".into(),
                state: PlanState::Done
            },
            PlanItem {
                text: "Check the result".into(),
                state: PlanState::InProgress
            },
        ])));
        assert!(out.iter().any(|event| matches!(
            event,
            Output::Step { id, kind: StepKind::Read, label, start: Some(_), end: None, ok: None, .. }
                if id == "read1" && label == "Reading the transcript"
        )));
        assert!(out.iter().any(|event| matches!(
            event,
            Output::Step { id, label, start: Some(start), end: Some(end), ok: Some(true), .. }
                if id == "read1" && label == "Read the transcript" && end >= start
        )));
        assert!(out.iter().any(|event| matches!(
            event,
            Output::Step { id, kind: StepKind::Frame, detail, ok: Some(false), .. }
                if id == "frame1" && detail.starts_with("File not found\n\n")
        )));
        assert!(out.iter().any(|event| matches!(
            event,
            Output::Step { id, kind: StepKind::Frame, label, detail, ok: Some(true), .. }
                if id == "frame2" && label == "Looked at a frame" && !detail.contains("sample")
        )));
    }

    #[test]
    fn opencode_reports_tool_duration_exit_and_todos() {
        let out = decode_all(
            OutputFormat::OpenCode,
            &[
                r#"{"type":"tool_use","timestamp":1793200001000,"sessionID":"ses_1","part":{"id":"prt_todo","type":"tool","tool":"todowrite","state":{"status":"completed","input":{"todos":[{"content":"Check captions","status":"pending","priority":"high"}]},"output":"[]","time":{"start":1793200000900,"end":1793200001000}}}}"#,
                r#"{"type":"tool_use","timestamp":1793200002250,"sessionID":"ses_1","part":{"id":"prt_bash","type":"tool","tool":"bash","state":{"status":"completed","input":{"command":"veecut ops --file edits.json"},"output":"Error: clip was not found","metadata":{"exit":1},"time":{"start":1793200001000,"end":1793200002250}}}}"#,
            ],
        );
        assert!(out.contains(&Output::Plan(vec![PlanItem {
            text: "Check captions".into(),
            state: PlanState::Pending
        },])));
        assert!(out.iter().any(|event| matches!(
            event,
            Output::Step { id, kind: StepKind::Edit, detail, start: Some(start), end: Some(end), ok: Some(false), .. }
                if id == "prt_bash" && detail.starts_with("Error: clip was not found\n\n")
                    && end.duration_since(*start) == Duration::from_millis(1250)
        )));
    }

    #[test]
    fn codex_reports_command_and_updated_checklist() {
        let out = decode_all(
            OutputFormat::Codex,
            &[
                r#"{"type":"item.started","item":{"id":"item_1","type":"todo_list","items":[{"text":"Apply edits","completed":false}]}}"#,
                r#"{"type":"item.started","item":{"id":"item_2","type":"command_execution","command":"/bin/zsh -lc 'veecut ops --json --file edits.json'","aggregated_output":"","exit_code":null,"status":"in_progress"}}"#,
                r#"{"type":"item.completed","item":{"id":"item_2","type":"command_execution","command":"/bin/zsh -lc 'veecut ops --json --file edits.json'","aggregated_output":"{\"applied\":[{},{},{}]}","exit_code":0,"status":"completed"}}"#,
                r#"{"type":"item.updated","item":{"id":"item_1","type":"todo_list","items":[{"text":"Apply edits","completed":true}]}}"#,
                r#"{"type":"item.completed","item":{"id":"item_3","type":"error","message":"Could not reconnect"}}"#,
            ],
        );
        assert!(out.contains(&Output::Plan(vec![PlanItem {
            text: "Apply edits".into(),
            state: PlanState::Pending
        },])));
        assert!(out.contains(&Output::Plan(vec![PlanItem {
            text: "Apply edits".into(),
            state: PlanState::Done
        },])));
        assert!(out.iter().any(|event| matches!(
            event,
            Output::Step { id, kind: StepKind::Edit, label, start: Some(start), end: Some(end), ok: Some(true), .. }
                if id == "item_2" && label == "Ran veecut ops, 3 changes" && end >= start
        )));
        assert!(out.iter().any(|event| matches!(
            event,
            Output::Step { id, kind: StepKind::Error, detail, ok: Some(false), .. }
                if id == "item_3" && detail == "Could not reconnect"
        )));
    }

    #[test]
    fn render_activity_tracks_overlapping_cli_tools_until_the_last_result() {
        let output = decode_all(
            OutputFormat::Codex,
            &[
                r#"{"type":"item.started","item":{"id":"a","type":"command_execution","command":"veecut render --draft"}}"#,
                r#"{"type":"item.started","item":{"id":"b","type":"command_execution","command":"/bin/sh -c 'veecut render --final'"}}"#,
                r#"{"type":"item.started","item":{"id":"c","type":"command_execution","command":"echo 'veecut render'"}}"#,
                r#"{"type":"item.completed","item":{"id":"a","type":"command_execution"}}"#,
                r#"{"type":"item.completed","item":{"id":"b","type":"command_execution"}}"#,
            ],
        );
        assert_eq!(
            output
                .into_iter()
                .filter(|event| matches!(event, Output::Rendering(_)))
                .collect::<Vec<_>>(),
            [Output::Rendering(true), Output::Rendering(false)],
        );
    }

    #[test]
    fn advertised_model_prices_require_both_rates_before_claiming_free() {
        let choices = parse_models(
            "vendor/paid\n{\"name\":\"Studio Vision\",\"cost\":{\"input\":2,\"output\":8},\"capabilities\":{\"input\":{\"image\":true}}}\n\
             vendor/nodata\n{\"cost\":{\"input\":0}}\n\
             vendor/free\n{\"cost\":{\"input\":0,\"output\":0}}\n\
             custom/llama:latest\n{\"api\":{\"url\":\"http://127.0.0.1:11434/v1\"}}\n",
        );
        assert_eq!(choices[0].name, "Studio Vision");
        assert!(choices[0].sees_pictures);
        assert_eq!(
            choices[0].cost,
            ModelCost::Paid {
                input: 2.0,
                output: 8.0
            }
        );
        assert_eq!(choices[1].cost, ModelCost::Unknown);
        assert_eq!(choices[2].cost, ModelCost::Free);
        assert_eq!(choices[3].cost, ModelCost::Local);
        assert_eq!(choices[3].id, "custom/llama:latest");
    }

    #[test]
    fn codex_tool_records_and_noise_are_not_assistant_answers() {
        let records = [
            r#"{"type":"thread.started","thread_id":"thread-1"}"#,
            r#"{"type":"item.completed","item":{"id":"item_1","type":"command_execution","command":"veecut status --json","aggregated_output":"{\"duration\":124.5}","exit_code":0,"status":"completed"}}"#,
            "hook output before final answer",
            r#"{"type":"item.completed","item":{"id":"item_2","type":"agent_message","text":"Captions are bigger. Review them in Studio."}}"#,
            r#"{"type":"turn.completed","usage":{"input_tokens":1200,"cached_input_tokens":1000,"output_tokens":20}}"#,
        ];
        let output = decode_all(OutputFormat::Codex, &records);
        assert_eq!(output.len(), 7);
        assert!(matches!(&output[2], Output::Step { id, .. } if id == "item_1"));
        assert_eq!(
            output[4],
            Output::Answer("Captions are bigger. Review them in Studio.".into())
        );
        assert!(
            [0, 1, 3, 5]
                .into_iter()
                .all(|i| matches!(output[i], Output::Log(_)))
        );
        // Codex counts cached tokens inside input_tokens; the total counts them once.
        let usage = last_usage(&output);
        assert_eq!(
            usage,
            Usage {
                input_tokens: 200,
                output_tokens: 20,
                cached_tokens: 1000,
                cost_usd: None,
                turns: Some(1),
                // Codex's stream sums the turn; the first request is read from its session file.
                first_request_input_tokens: None,
                ..Usage::default()
            }
        );
        assert_eq!(usage.total_tokens(), 1220);
        let mut stderr = Vec::new();
        Decoder::new(OutputFormat::Codex)
            .decode(Stream::Stderr, records[3].into(), &mut |o| stderr.push(o));
        assert!(matches!(stderr.as_slice(), [Output::Log(_)]));
    }

    #[test]
    fn opencode_text_parts_survive_tool_output_and_malformed_records() {
        let records = [
            r#"{"type":"tool_use","timestamp":1793200000000,"sessionID":"ses_1","part":{"type":"tool","tool":"veecut_ops","state":{"status":"completed","output":"{\"ok\":true}"}}}"#,
            "{broken json",
            r#"{"type":"text","timestamp":1793200000001,"sessionID":"ses_1","part":{"id":"prt_1","type":"text","text":"Applied the note."}}"#,
            r#"{"type":"step_finish","part":{"type":"step-finish","reason":"stop","cost":0}}"#,
        ];
        let output = decode_all(OutputFormat::OpenCode, &records);
        assert!(matches!(output[0], Output::Log(_)));
        assert!(matches!(output[1], Output::Log(_)));
        assert_eq!(output[2], Output::Answer("Applied the note.".into()));
        assert!(matches!(output[3], Output::Log(_)));
        // A free step: cost reported as zero, no tokens in the record.
        let usage = last_usage(&output);
        assert_eq!(usage.cost_usd, Some(0.0));
        assert_eq!(usage.turns, Some(1));
    }

    #[test]
    fn opencode_steps_add_up_run_by_run() {
        let records = [
            r#"{"type":"step_finish","part":{"type":"step-finish","cost":0,"tokens":{"input":100,"output":10,"reasoning":5,"cache":{"read":50,"write":0}}}}"#,
            r#"{"type":"step_finish","part":{"type":"step-finish","cost":0.25,"tokens":{"input":20,"output":3,"reasoning":0,"cache":{"read":70,"write":5}}}}"#,
        ];
        let output = decode_all(OutputFormat::OpenCode, &records);
        let snapshots: Vec<_> = output
            .iter()
            .filter_map(|o| match o {
                Output::Usage(usage) => Some(usage.total_tokens()),
                _ => None,
            })
            .collect();
        assert_eq!(snapshots, [165, 263]);
        assert_eq!(
            last_usage(&output),
            Usage {
                input_tokens: 120,
                output_tokens: 18,
                cached_tokens: 125,
                cost_usd: Some(0.25),
                turns: Some(2),
                // The first step only: 100 fresh + 50 read + 0 written.
                first_request_input_tokens: Some(150),
                ..Usage::default()
            }
        );
    }

    #[test]
    fn claude_stream_json_gives_answers_and_usage_that_survives_a_stop() {
        let init = r#"{"type":"system","subtype":"init","session_id":"s1","tools":["Bash"]}"#;
        let text = r#"{"type":"assistant","message":{"id":"m1","role":"assistant","content":[{"type":"text","text":"Working."}],"usage":{"input_tokens":10,"cache_creation_input_tokens":20,"cache_read_input_tokens":30,"output_tokens":5}},"parent_tool_use_id":null}"#;
        // The same message id again (one event per content block) with its final output count.
        let tool = r#"{"type":"assistant","message":{"id":"m1","role":"assistant","content":[{"type":"tool_use","name":"Bash","input":{}}],"usage":{"input_tokens":10,"cache_creation_input_tokens":20,"cache_read_input_tokens":30,"output_tokens":8}},"parent_tool_use_id":null}"#;
        let sub = r#"{"type":"assistant","message":{"id":"s9","role":"assistant","content":[{"type":"text","text":"subagent chatter"}],"usage":{"input_tokens":1,"output_tokens":1}},"parent_tool_use_id":"toolu_1"}"#;
        let result = r#"{"type":"result","subtype":"success","is_error":false,"result":"Done.","total_cost_usd":0.2,"num_turns":2,"usage":{"input_tokens":15,"cache_creation_input_tokens":20,"cache_read_input_tokens":80,"output_tokens":20}}"#;

        let output = decode_all(OutputFormat::Claude, &[init, text, tool, sub]);
        assert!(matches!(output[0], Output::Log(_)));
        assert_eq!(output[1], Output::Answer("Working.".into()));
        // A stop here still has the tokens spent so far, counted once per message.
        assert_eq!(
            output[2],
            Output::Usage(Usage {
                input_tokens: 10,
                output_tokens: 5,
                cached_tokens: 50,
                first_request_input_tokens: Some(60),
                ..Usage::default()
            })
        );
        assert!(matches!(output[3], Output::Log(_)));
        assert_eq!(last_usage(&output[..5]).output_tokens, 8);
        assert!(
            matches!(output[5], Output::Log(_)),
            "subagent text is a log"
        );
        assert_eq!(last_usage(&output).output_tokens, 9);

        let output = decode_all(OutputFormat::Claude, &[text, tool, result]);
        assert_eq!(
            last_usage(&output),
            Usage {
                input_tokens: 15,
                output_tokens: 20,
                cached_tokens: 100,
                cost_usd: Some(0.2),
                turns: Some(2),
                // The first message: 10 fresh + 20 written + 30 read.
                first_request_input_tokens: Some(60),
                ..Usage::default()
            }
        );
    }

    #[test]
    fn claude_result_counts_subagents_through_model_usage() {
        let result = r#"{"type":"result","subtype":"success","total_cost_usd":1.5,"num_turns":9,"usage":{"input_tokens":1,"output_tokens":1},"modelUsage":{"claude-opus-5-5":{"inputTokens":7,"outputTokens":3,"cacheReadInputTokens":10,"cacheCreationInputTokens":2,"costUSD":1.0},"claude-haiku-5-5":{"inputTokens":1,"outputTokens":2,"cacheReadInputTokens":0,"cacheCreationInputTokens":0,"costUSD":0.5}}}"#;
        let usage = last_usage(&decode_all(OutputFormat::Claude, &[result]));
        assert_eq!(
            (usage.input_tokens, usage.output_tokens, usage.cached_tokens),
            (8, 5, 12)
        );
        assert_eq!(usage.cost_usd, Some(1.5));
    }

    #[test]
    fn plain_stdout_is_reply_without_json_guessing_and_stderr_is_log() {
        for line in [
            "Applied the note.",
            r#"{"type":"text","part":{"text":"literal JSON"}}"#,
            r#"{"type":"item.started","item":{"type":"command_execution","id":"item_1","command":"veecut ops"}}"#,
        ] {
            assert_eq!(
                decode_all(OutputFormat::Plain, &[line]),
                [Output::Answer(line.into())]
            );
            let mut out = Vec::new();
            Decoder::new(OutputFormat::Plain)
                .decode(Stream::Stderr, line.into(), &mut |o| out.push(o));
            assert_eq!(out, [Output::Log(line.into())]);
        }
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
    fn studio_prompt_sends_spoken_phrase_cuts_to_the_phrase_tools() {
        let prompt = studio_prompt(
            Path::new("/work/projects/talk"),
            "cut the part about pricing",
            None,
            &[],
            None,
        );
        for needle in [
            "veecut cut-phrase \"exact words\"",
            "--occurrence N",
            "veecut transcript-search",
            "cut_phrase and transcript_search",
            "Use veecut ops for every other edit",
            "Do not run veecut render",
            "Project: /work/projects/talk\nScope: Whole project.\n\nNote: cut the part about pricing",
        ] {
            assert!(prompt.contains(needle), "missing {needle:?} in {prompt}");
        }
        // The old blanket instruction sent phrase cuts through manual ops.
        assert!(!prompt.contains("Apply the note with veecut ops"));
    }

    #[test]
    fn studio_prompt_names_time_and_selected_items() {
        let prompt = studio_prompt(
            Path::new("/work/projects/talk"),
            "Make this bigger",
            Some((5.1, 30.0)),
            &[
                SelectedItem {
                    id: "text-12",
                    track_id: "text",
                    track: "Titles",
                    label: "Opening",
                },
                SelectedItem {
                    id: "caption-3",
                    track_id: "captions",
                    track: "Captions",
                    label: "Welcome",
                },
            ],
            None,
        );
        for needle in [
            "00:00:05:03 (5.100 seconds)",
            "text-12",
            "Titles",
            "Opening",
            "caption-3",
            "Captions",
            "Welcome",
            "Make this bigger",
        ] {
            assert!(prompt.contains(needle), "missing {needle:?} in {prompt}");
        }
        let wide = studio_prompt(
            Path::new("/work/projects/talk"),
            "Tighten this",
            None,
            &[],
            None,
        );
        assert!(wide.contains("Scope: Whole project."));
        assert!(!wide.contains("Playhead:"));
    }

    #[test]
    fn studio_note_prompt_names_the_region_and_only_includes_a_project_relative_frame() {
        let prompt = |frame_path| {
            studio_prompt(
                Path::new("/work/projects/talk"),
                "Make this bigger",
                Some((6.0, 30.0)),
                &[],
                Some(NoteAnnotation {
                    region: Some(crate::project::Rect {
                        x: 0.125,
                        y: 0.5,
                        w: 0.25,
                        h: 0.25,
                    }),
                    frame_path: Some(Path::new(frame_path)),
                }),
            )
        };
        let anchored = prompt(".cache/notes/frame.png");
        assert!(anchored.contains("00:00:06:00 (6.000 seconds)"));
        assert!(anchored.contains("x=0.1250, y=0.5000, width=0.2500, height=0.2500"));
        assert!(anchored.contains(r#"check frame at ".cache/notes/frame.png""#));
        assert!(!prompt("../secret.png").contains("secret.png"));
        assert!(!prompt("/tmp/secret.png").contains("secret.png"));
        assert!(!prompt("notes.txt").contains("notes.txt"));
        let wide = studio_prompt(
            Path::new("/work/projects/talk"),
            "Tighten this",
            None,
            &[],
            Some(NoteAnnotation {
                region: None,
                frame_path: None,
            }),
        );
        assert!(wide.contains("Scope: Whole project."));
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
    fn first_request_tokens_come_from_the_first_request_only() {
        let first =
            |format, lines: &[&str]| last_usage_of(format, lines).first_request_input_tokens;
        let step = |input: u64, read: u64| {
            format!(
                r#"{{"type":"step_finish","part":{{"cost":0,"tokens":{{"input":{input},"output":3,"reasoning":0,"cache":{{"read":{read},"write":10}}}}}}}}"#
            )
        };
        let (one, two) = (step(100, 40), step(500, 400));
        assert_eq!(
            first(OutputFormat::OpenCode, &[one.as_str(), two.as_str()]),
            Some(100 + 40 + 10)
        );

        // Claude: the first main-thread message, cache read and written counted once; a later
        // message, a subagent message and the final result do not replace it.
        let main = |id: &str, input: u64, read: u64, parent: &str| {
            format!(
                r#"{{"type":"assistant","parent_tool_use_id":{parent},"message":{{"id":"{id}","content":[],"usage":{{"input_tokens":{input},"cache_creation_input_tokens":7,"cache_read_input_tokens":{read},"output_tokens":2}}}}}}"#
            )
        };
        let result = r#"{"type":"result","usage":{"input_tokens":900,"output_tokens":9},"total_cost_usd":0.1,"num_turns":2}"#;
        let (side, a, b) = (
            main("s", 5, 5, r#""toolu_1""#),
            main("a", 20, 1000, "null"),
            main("b", 30, 5000, "null"),
        );
        assert_eq!(
            first(
                OutputFormat::Claude,
                &[side.as_str(), a.as_str(), b.as_str(), result]
            ),
            Some(20 + 1000 + 7)
        );
        assert_eq!(first(OutputFormat::Claude, &[result]), None);
        assert_eq!(
            first(
                OutputFormat::Codex,
                &[
                    r#"{"type":"turn.completed","usage":{"input_tokens":900,"cached_input_tokens":100,"output_tokens":9}}"#
                ]
            ),
            None
        );
        assert_eq!(Usage::default().first_request_input_tokens, None);
        assert!(
            !serde_json::to_string(&Usage::default())
                .unwrap()
                .contains("first_request")
        );
    }

    /// The running usage after every line, decoded as stdout.
    fn last_usage_of(format: OutputFormat, lines: &[&str]) -> Usage {
        let mut decoder = Decoder::new(format);
        for line in lines {
            decoder.decode(Stream::Stdout, (*line).into(), &mut |_| {});
        }
        decoder.usage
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
    fn model_and_effort_lists_follow_the_agent_and_model() {
        let ids = |kind, model| -> Vec<&'static str> {
            efforts(kind, model).iter().map(|e| e.id).collect()
        };
        for kind in AgentKind::ALL {
            assert!(!known_models(kind).is_empty());
        }
        assert_eq!(
            known_models(AgentKind::OpenCode)[0].id,
            OPENCODE_DEFAULT_MODEL
        );
        assert_eq!(ids(AgentKind::Gemini, None), Vec::<&str>::new());
        assert_eq!(
            ids(AgentKind::Claude, Some("opus")),
            ["low", "medium", "high", "xhigh", "max", ULTRACODE]
        );
        assert!(ids(AgentKind::Claude, Some("haiku")).contains(&ULTRACODE));
        let ultracode = efforts(AgentKind::Claude, None).pop().unwrap();
        assert!(ultracode.note.contains("Most expensive") && ultracode.note.contains("5x"));
        assert_eq!(
            ids(AgentKind::Codex, Some("gpt-5.6-sol")).last(),
            Some(&"max")
        );
        assert_eq!(
            ids(AgentKind::Codex, Some("gpt-6-astra")).last(),
            Some(&"ultra")
        );
        assert_eq!(ids(AgentKind::OpenCode, None), ["none", "high"]);
        assert!(ids(AgentKind::OpenCode, Some("opencode/big-pickle")).is_empty());
        // Retired ids are no longer offered in pickers.
        for retired in OPENCODE_RETIRED_MODELS {
            assert!(
                known_models(AgentKind::OpenCode)
                    .iter()
                    .all(|m| m.id != retired)
            );
        }
    }

    #[test]
    fn doctor_flags_an_opencode_model_that_the_cli_no_longer_lists() {
        let listed = |ids: &[&str]| -> Vec<String> { ids.iter().map(|id| (*id).into()).collect() };
        let gone = opencode_status(
            "opencode/gone-free",
            Some(&listed(&["opencode/hy4-flash-free", "opencode/big-pickle"])),
        );
        assert_eq!(gone.readiness, Readiness::CheckFailed);
        assert!(!gone.can_run());
        assert!(gone.detail.contains("opencode/gone-free"));
        assert!(
            gone.fix
                .unwrap()
                .contains("veecut agent --models --with opencode")
        );

        let there = opencode_status(
            OPENCODE_DEFAULT_MODEL,
            Some(&listed(&["opencode/hy4-flash-free"])),
        );
        assert_eq!(there.readiness, Readiness::Ready);
        // A list that could not be read never fails the check.
        assert_eq!(
            opencode_status("opencode/gone-free", None).readiness,
            Readiness::Ready
        );
    }

    #[test]
    fn auth_records_distinguish_signed_out_config_failure_and_unknown_output() {
        let check = |success, stdout: &str, stderr: &str| CheckOutput {
            success,
            stdout: stdout.into(),
            stderr: stderr.into(),
        };
        for (kind, output, readiness) in [
            (
                AgentKind::Claude,
                check(true, r#"{"loggedIn":true,"authMethod":"claude.ai"}"#, ""),
                Readiness::Ready,
            ),
            (
                AgentKind::Claude,
                check(false, r#"{"loggedIn":false,"authMethod":"none"}"#, ""),
                Readiness::SignedOut,
            ),
            (
                AgentKind::Claude,
                check(true, r#"{"loggedIn":"yes"}"#, ""),
                Readiness::CheckFailed,
            ),
            (
                AgentKind::Claude,
                check(false, "", "Error: invalid settings JSON"),
                Readiness::CheckFailed,
            ),
            (
                AgentKind::Codex,
                check(true, "", "Logged in using ChatGPT"),
                Readiness::Ready,
            ),
            (
                AgentKind::Codex,
                check(false, "", "Not logged in"),
                Readiness::SignedOut,
            ),
            (
                AgentKind::Codex,
                check(false, "", "Error loading configuration: invalid TOML"),
                Readiness::CheckFailed,
            ),
            (
                AgentKind::Codex,
                check(true, "codex-cli 0.50.0", ""),
                Readiness::CheckFailed,
            ),
        ] {
            let status = auth_status(kind, &output);
            assert_eq!(status.readiness, readiness);
            assert_eq!(status.can_run(), readiness == Readiness::Ready);
            if readiness == Readiness::SignedOut {
                assert_eq!(
                    status.fix.as_deref(),
                    Some(if kind == AgentKind::Claude {
                        "claude auth login"
                    } else {
                        "codex login"
                    })
                );
            }
        }
    }

    #[test]
    fn configured_command_is_unverified_without_checking_default_cli_auth() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let mut config = Config::default();
        config.agent.claude = Some(vec![file.path().to_string_lossy().into_owned()]);
        let status = detect_kind(AgentKind::Claude, Ok(&config));
        assert_eq!(status.readiness, Readiness::Unverified);
        assert!(status.command_override);
        assert!(status.can_run());
        assert_eq!(
            detect_kind(AgentKind::Claude, Err("invalid TOML")).readiness,
            Readiness::CheckFailed
        );
        config.agent.claude = Some(vec![
            file.path().join("missing").to_string_lossy().into_owned(),
        ]);
        let status = detect_kind(AgentKind::Claude, Ok(&config));
        assert_eq!(status.readiness, Readiness::NotInstalled);
        assert!(!status.can_run());
    }

    #[cfg(unix)]
    #[test]
    fn readiness_check_stops_a_hung_cli_and_its_inherited_pipes() {
        let tmp = tempfile::tempdir().unwrap();
        let started = Instant::now();
        let result = check_command(
            Path::new("/bin/sh"),
            &["-c".into(), "sleep 30 & wait".into()],
            tmp.path(),
            Duration::from_millis(100),
            64 * 1024,
        );
        assert!(result.unwrap_err().to_string().contains("timed out"));
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn claude_signed_out_is_unavailable_and_its_synthetic_reply_stays_a_log() {
        let synthetic = r#"{"type":"assistant","error":"authentication_failed","parent_tool_use_id":null,"session_id":"s1","message":{"id":"m0","model":"<synthetic>","role":"assistant","content":[{"type":"text","text":"Not logged in · Please run /login"}]}}"#;
        let result = r#"{"type":"result","subtype":"success","is_error":true,"result":"Not logged in · Please run /login","terminal_reason":"api_error","api_error_status":null,"num_turns":1,"total_cost_usd":0,"usage":{"input_tokens":0,"output_tokens":0}}"#;
        let (out, failure) = decode_failure(OutputFormat::Claude, None, &[synthetic, result]);
        assert!(
            !out.iter().any(|o| matches!(o, Output::Answer(_))),
            "{out:?}"
        );
        // The result's usage still counts.
        assert_eq!(last_usage(&out).turns, Some(1));
        let failure = failure.expect("a failure");
        assert!(failure.terminal);
        let signed_out = unavailable_in(&failure).expect("an Unavailable");
        assert_eq!(
            (signed_out.agent, signed_out.kind),
            (AgentKind::Claude, FailureKind::SignedOut)
        );
        assert!(signed_out.message.starts_with(
            "Claude Code is not signed in, or its saved sign-in was rejected. Run `veecut connect claude --login`. VeeCut runs Claude without your user settings"
        ));
        assert!(
            signed_out
                .message
                .ends_with("Claude Code said: Not logged in · Please run /login")
        );

        // A limit by its code or by the result's own words; any other error stays ordinary.
        let failed = |lines: &[&str]| {
            let (_, failure) = decode_failure(OutputFormat::Claude, None, lines);
            failure.expect("a failure")
        };
        let kind = |reported: &Reported| unavailable_in(reported).map(|failure| failure.kind);
        let limited = r#"{"type":"assistant","error":"rate_limit","parent_tool_use_id":null,"message":{"content":[{"type":"text","text":"API Error: Rate limit reached"}]}}"#;
        let ended = r#"{"type":"result","is_error":true,"result":"API Error"}"#;
        assert_eq!(kind(&failed(&[limited, ended])), Some(FailureKind::Limit));
        let credit = r#"{"type":"result","is_error":true,"result":"Credit balance is too low"}"#;
        assert_eq!(kind(&failed(&[credit])), Some(FailureKind::Limit));
        let other = failed(&[r#"{"type":"result","is_error":true,"result":"Prompt is too long"}"#]);
        assert_eq!(kind(&other), None);
        assert_eq!(
            other.error.to_string(),
            "Claude Code said: Prompt is too long"
        );
    }

    #[test]
    fn codex_signed_out_comes_from_turn_failed_not_from_its_reconnect_noise() {
        let reconnects: Vec<String> = (1..=5)
            .map(|n| format!(r#"{{"type":"error","message":"Reconnecting... {n}/5 (unexpected status 401 Unauthorized: Missing bearer or basic authentication in header, url: https://api.openai.com/v1/responses)"}}"#))
            .collect();
        let mut lines = vec![
            r#"{"type":"thread.started","thread_id":"t1"}"#,
            r#"{"type":"turn.started"}"#,
        ];
        lines.extend(reconnects.iter().map(String::as_str));
        let (_, failure) = decode_failure(OutputFormat::Codex, None, &lines);
        assert!(failure.is_none(), "reconnects are progress, not failures");
        lines.push(r#"{"type":"turn.failed","error":{"message":"unexpected status 401 Unauthorized: Missing bearer or basic authentication in header, url: https://api.openai.com/v1/responses"}}"#);
        let (out, failure) = decode_failure(OutputFormat::Codex, None, &lines);
        assert!(out.iter().all(|o| matches!(o, Output::Log(_))), "{out:?}");
        let failure = failure.expect("a failure");
        assert!(failure.terminal);
        let signed_out = unavailable_in(&failure).expect("an Unavailable");
        assert_eq!(
            (signed_out.agent, signed_out.kind),
            (AgentKind::Codex, FailureKind::SignedOut)
        );
        assert!(signed_out.message.starts_with(
            "Codex is not signed in, or its saved sign-in was rejected. Run `veecut connect codex --login`. Codex said: unexpected status 401 Unauthorized"
        ));

        // A used-up plan and a missing model come from the same field.
        let failed = |message: &str| {
            let line =
                serde_json::json!({ "type": "turn.failed", "error": { "message": message } });
            let line = line.to_string();
            let (_, failure) = decode_failure(OutputFormat::Codex, Some("gpt-5.6-sol"), &[&line]);
            unavailable_in(&failure.expect("a failure")).cloned()
        };
        let limit =
            failed("You've hit your usage limit. Upgrade to Pro or try again later.").unwrap();
        assert_eq!(limit.kind, FailureKind::Limit);
        assert!(limit.message.starts_with(
            "Codex has hit a usage or rate limit. Use another agent or wait for the limit to reset. Codex said: You've hit"
        ));
        let quota = failed("Quota exceeded. Check your plan and billing details.");
        assert_eq!(quota.map(|failure| failure.kind), Some(FailureKind::Limit));
        let model = failed("The model `gpt-9` does not exist.").unwrap();
        assert_eq!(model.kind, FailureKind::ModelUnavailable);
        assert!(
            model
                .message
                .starts_with("Codex cannot use the model gpt-5.6-sol. Pick another model")
        );
        assert_eq!(failed("stream disconnected before completion"), None);
    }

    #[test]
    fn opencode_rejected_credentials_and_rate_limits_come_from_its_error_events() {
        let event = |status: u16, message: &str| {
            format!(
                r#"{{"type":"error","timestamp":1793200000000,"sessionID":"ses_1","error":{{"name":"APIError","data":{{"message":"{message}","statusCode":{status},"isRetryable":false,"responseBody":"Unauthorized"}}}}}}"#
            )
        };
        let failed = |line: &str| {
            let model = Some(OPENCODE_DEFAULT_MODEL);
            let (_, failure) = decode_failure(OutputFormat::OpenCode, model, &[line]);
            failure.expect("a failure")
        };
        let rejected = failed(&event(401, "Invalid credential"));
        // An error event fails the run only if OpenCode then exits non-zero.
        assert!(!rejected.terminal);
        let signed_out = unavailable_in(&rejected).expect("an Unavailable");
        assert_eq!(
            (signed_out.agent, signed_out.kind),
            (AgentKind::OpenCode, FailureKind::SignedOut)
        );
        assert_eq!(
            signed_out.message,
            "OpenCode is not signed in, or its saved sign-in was rejected. Run `veecut connect opencode --login`. OpenCode said: Invalid credential"
        );
        let limited = failed(&event(429, "Too Many Requests"));
        let limit = unavailable_in(&limited).expect("an Unavailable");
        assert_eq!(limit.kind, FailureKind::Limit);
        assert!(limit.message.ends_with("OpenCode said: Too Many Requests"));
        let missing = failed(
            r#"{"type":"error","error":{"name":"ProviderModelNotFoundError","data":{"providerID":"opencode","modelID":"gone"}}}"#,
        );
        let model = unavailable_in(&missing).expect("an Unavailable");
        assert_eq!(model.kind, FailureKind::ModelUnavailable);
        assert!(model.message.starts_with(
            "OpenCode cannot use the model opencode/hy4-flash-free. Pick another model or agent."
        ));
        let other = failed(
            r#"{"type":"error","error":{"name":"UnknownError","data":{"message":"socket hang up"}}}"#,
        );
        assert!(unavailable_in(&other).is_none());
        assert_eq!(other.error.to_string(), "OpenCode said: socket hang up");
    }

    #[test]
    fn antigravity_denied_actions_fail_the_run_and_name_the_refused_command() {
        let lines = [
            r#"{"event":"init","init":{"model":"gemini-4-hydrogen-medium"}}"#,
            r#"{"event":"step_update","step_update":{"step_index":2,"state":"ACTIVE","step_type":"tool","tool_name":"run_command","tool_info":{"name":"run_command","parameters":{"CommandLine":"uname -s"}}}}"#,
            r#"{"event":"step_update","step_update":{"step_index":2,"state":"ERROR","step_type":"tool","tool_name":"run_command","tool_info":{"name":"run_command","parameters":{"CommandLine":"uname -s"},"error":{"type":"TOOL_ERROR","message":"permission check failed for unsandboxed \"uname -s\": user denied permission to run command:\nuname -s\n"}}}}"#,
            r#"{"event":"result","result":{"status":"SUCCESS","response":"","denied_actions":[{"action":"command","display_name":"Bash"}],"num_turns":1}}"#,
        ];
        let jetski = "jetski: no output produced — a tool required the \"command\" permission that headless mode cannot prompt for, so it was auto-denied.";
        let mut decoder = Decoder::new(OutputFormat::Antigravity);
        let mut out = Vec::new();
        decoder.decode(Stream::Stderr, jetski.into(), &mut |o| out.push(o));
        for line in lines {
            decoder.decode(Stream::Stdout, line.into(), &mut |o| out.push(o));
        }
        // The refused step is a finished, failed step.
        assert!(out.iter().any(|o| matches!(
            o,
            Output::Step { id, end: Some(_), ok: Some(false), detail, .. }
                if id == "2" && detail.starts_with("permission check failed")
        )));
        assert!(!decoder.antigravity_denied_veecut);
        let failure = decoder.failure.expect("a failure");
        assert!(failure.terminal);
        assert!(unavailable_in(&failure).is_none());
        assert_eq!(
            failure.error.to_string(),
            "Antigravity CLI was not allowed to run `uname -s`. In VeeCut runs it may run `veecut` commands, each on its own, and what your own Antigravity rules allow."
        );
        // Without a refused step it names a shell action; a bare success stays a success.
        let (_, failure) = decode_failure(OutputFormat::Antigravity, None, &[lines[3]]);
        let failure = failure.expect("a failure").error.to_string();
        assert!(failure.contains("was denied a shell action"), "{failure}");
        let success = r#"{"event":"result","result":{"status":"SUCCESS"}}"#;
        assert!(
            decode_failure(OutputFormat::Antigravity, None, &[success])
                .1
                .is_none()
        );
        // A failed result is signed out or limited by its own error text.
        let ended = |error: &str| {
            let line = serde_json::json!({ "event": "result", "result": { "status": "ERROR", "error": error } });
            let line = line.to_string();
            let (_, failure) = decode_failure(OutputFormat::Antigravity, None, &[&line]);
            unavailable_in(&failure.expect("a failure")).map(|failure| failure.kind)
        };
        assert_eq!(
            ended("RESOURCE_EXHAUSTED: You have exhausted your capacity on this model."),
            Some(FailureKind::Limit)
        );
        assert_eq!(
            ended("Authentication required. Please sign in."),
            Some(FailureKind::SignedOut)
        );
        assert_eq!(ended("invalid model selection"), None);
    }

    #[test]
    fn antigravity_final_result_decides_over_an_earlier_sign_in_line() {
        let decoded = |lines: &[&str]| {
            let mut decoder = Decoder::new(OutputFormat::Antigravity);
            let auth = "Error: Authentication required. Please sign in.";
            decoder.decode(Stream::Stderr, auth.into(), &mut |_| {});
            for line in lines {
                decoder.decode(Stream::Stdout, (*line).into(), &mut |_| {});
            }
            decoder.failure
        };
        // Without a result, the stderr line still fails the run as signed out.
        let alone = decoded(&[]).expect("a failure");
        assert!(alone.terminal);
        let kind = unavailable_in(&alone).map(|failure| failure.kind);
        assert_eq!(kind, Some(FailureKind::SignedOut));
        // A later SUCCESS is a success, not a reason to switch agents.
        let success = r#"{"event":"result","result":{"status":"SUCCESS","response":"Done."}}"#;
        assert!(decoded(&[success]).is_none());
        // A denied action outranks the status and its quota error, and stays an ordinary error.
        let both = r#"{"event":"result","result":{"status":"ERROR","error":"RESOURCE_EXHAUSTED: quota exceeded","denied_actions":[{"action":"command","display_name":"Bash"}]}}"#;
        let denial = decoded(&[both]).expect("a failure");
        assert!(denial.terminal);
        assert!(unavailable_in(&denial).is_none());
        let message = denial.error.to_string();
        assert!(message.contains("was denied a shell action"), "{message}");
    }

    #[test]
    fn quoted_limit_words_in_replies_and_tool_output_are_no_failure() {
        let cases: [(OutputFormat, &[&str]); 4] = [
            (
                OutputFormat::Claude,
                &[
                    r#"{"type":"assistant","parent_tool_use_id":null,"message":{"id":"m1","content":[{"type":"text","text":"You've hit your limit means a rate limit: usage limit reached."},{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"veecut status"}}]}}"#,
                    r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"Not logged in · Please run /login. Credit balance is too low.","is_error":true}]}}"#,
                    r#"{"type":"result","subtype":"success","is_error":false,"result":"Rate limit explained.","num_turns":2}"#,
                ],
            ),
            (
                OutputFormat::Codex,
                &[
                    r#"{"type":"error","message":"Reconnecting... 1/5 (429 Too Many Requests: usage limit)"}"#,
                    r#"{"type":"item.completed","item":{"id":"i1","type":"command_execution","command":"veecut status","aggregated_output":"401 Unauthorized, quota exceeded","exit_code":1,"status":"failed"}}"#,
                    r#"{"type":"item.completed","item":{"id":"i2","type":"agent_message","text":"You've hit your usage limit, Codex says."}}"#,
                    r#"{"type":"turn.completed","usage":{"input_tokens":1,"output_tokens":1}}"#,
                ],
            ),
            (
                OutputFormat::OpenCode,
                &[
                    r#"{"type":"text","part":{"text":"statusCode 429: Too Many Requests. Invalid credential."}}"#,
                    r#"{"type":"tool_use","part":{"id":"p1","tool":"bash","state":{"status":"completed","input":{"command":"veecut status"},"output":"401 Unauthorized"}}}"#,
                ],
            ),
            (
                OutputFormat::Antigravity,
                &[
                    r#"{"event":"step_update","step_update":{"step_index":1,"state":"ACTIVE","step_type":"agent_response","text_delta":"RESOURCE_EXHAUSTED quota 429 rate limit "}}"#,
                    r#"{"event":"step_update","step_update":{"step_index":2,"state":"DONE","step_type":"tool","tool_name":"run_command","tool_info":{"name":"run_command","parameters":{"CommandLine":"veecut status"},"output":"permission check failed: quota exhausted"}}}"#,
                    r#"{"event":"result","result":{"status":"SUCCESS","response":"rate limit"}}"#,
                ],
            ),
        ];
        for (format, lines) in cases {
            let (out, failure) = decode_failure(format, None, lines);
            assert!(
                out.iter().any(|o| matches!(o, Output::Answer(_))),
                "{format:?}"
            );
            assert!(failure.is_none(), "{format:?}: {out:?}");
        }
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
    fn antigravity_runs_get_the_veecut_rule_on_top_of_the_saved_permissions() {
        let tmp = tempfile::tempdir().unwrap();
        let saved = tmp.path().join("settings.json");
        // The value goes inline after `--settings`, as one line of JSON.
        let parsed = |text: Option<String>| {
            text.map(|text| {
                assert!(!text.contains('\n'), "{text}");
                serde_json::from_str::<serde_json::Value>(&text).unwrap()
            })
        };
        let settings = || parsed(antigravity_run_settings(Some(&saved)));
        let only_rule = serde_json::json!({ "permissions": { "allow": ["command(veecut)"] } });
        // No saved file, or no home folder to hold one: the rule alone.
        assert_eq!(settings(), Some(only_rule.clone()));
        assert_eq!(parsed(antigravity_run_settings(None)), Some(only_rule));
        // The person's own permissions stay, deny rules included, and the rule is added once.
        std::fs::write(
            &saved,
            r#"{"theme":"dark","permissions":{"allow":["command(git)"],"deny":["command(rm)"]}}"#,
        )
        .unwrap();
        assert_eq!(
            settings(),
            Some(serde_json::json!({
                "permissions": { "allow": ["command(git)", "command(veecut)"], "deny": ["command(rm)"] }
            }))
        );
        for covered in [
            r#"{"permissions":{"allow":["command(veecut)"]}}"#,
            r#"{"permissions":{"allow":["command(regex:veecut)"]}}"#,
        ] {
            std::fs::write(&saved, covered).unwrap();
            assert_eq!(settings(), serde_json::from_str(covered).ok());
        }
        // A file that does not parse gets no settings at all, so none of the person's rules is
        // dropped for the run; the file is only read.
        let broken = r#"{"permissions":{"deny":["command(rm)"]"#;
        std::fs::write(&saved, broken).unwrap();
        assert_eq!(settings(), None);
        assert_eq!(std::fs::read_to_string(&saved).unwrap(), broken);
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
