//! `veecut connect` and `veecut disconnect`: which agents VeeCut may use, their readiness, the
//! workspace wiring, Higgsfield and terminal sign-in. Naming an agent here is how a person opts in
//! to it; until then VeeCut starts none, not even to check it. It never installs anything or loads
//! the workspace `.env`.

use std::io::{IsTerminal, Write as _};
use std::path::Path;
use std::process::Stdio;

use anyhow::{Context, Result, bail};
use clap::Args;
use serde_json::{Value, json};
use veecut_engine::agent::{self, AgentKind, AgentStatus, Provider, Readiness};
use veecut_engine::config::Config;
use veecut_engine::generate::{Higgsfield, Readiness as HiggsfieldReadiness};
use veecut_engine::workspace::{Workspace, harness};

use crate::commands::{Out, agent_kind, agent_line, refuse_in_agent_run};

#[derive(Args)]
pub struct ConnectArgs {
    /// higgsfield, opencode, claude, codex, antigravity, gemini, grok, qwen, hermes, omp, or acp for
    /// another ACP agent set in config.toml. With a key of yours: deepseek, openrouter, openai,
    /// anthropic, google, xai, mistral, kimi, glm or alibaba. Without it, the status of what is
    /// connected.
    pub agent: Option<String>,
    /// Run sign-in even when it looks signed in (an expired sign-in, another account), or give
    /// another key.
    #[arg(long, requires = "agent")]
    pub login: bool,
}

/// `veecut connect [AGENT] [--login]`. With `json` (the global --json flag) it only reports.
pub fn connect(args: ConnectArgs, json: bool, workspace: Option<&Path>) -> Result<Out> {
    refuse_in_agent_run("connect", std::env::var_os(agent::AGENT_RUN_ENV).as_deref())?;
    let start = workspace
        .map(Path::to_path_buf)
        .unwrap_or(std::env::current_dir()?);
    let wiring = Workspace::open(&start)
        .map(|ws| harness::check(&ws))
        .unwrap_or_default();
    let Some(name) = args.agent.as_deref() else {
        let config = Config::load()?;
        let mut out = report(&agent::detect(&config.agent.connected()), &wiring);
        append_available(&mut out, &config);
        append_higgsfield(&mut out, higgsfield_status(&config).as_ref());
        return Ok(out);
    };
    if name.eq_ignore_ascii_case("higgsfield") {
        return connect_higgsfield(args.login, json);
    }
    let kind = agent_kind(name)?;
    if let Some(provider) = kind.provider()
        && !json
        && (args.login || !provider.has_key())
    {
        take_key(kind, provider)?;
    }
    let status = check(kind);
    if json {
        return Ok(report(std::slice::from_ref(&status), &wiring));
    }
    let line = agent_line(&status);
    if kind.provider().is_some() {
        let text = format!(
            "{line}\n{}\nTo use another key: veecut connect {} --login",
            kind.check_covers(),
            kind.name()
        );
        return done(&status, text, &wiring);
    }
    if status.command_override {
        // A custom command signs in its own way; VeeCut only knows its configuration.
        if args.login {
            bail!(
                "{line}\n{} runs a custom command from {}; sign in with that tool, or remove the override so VeeCut can sign it in.",
                kind.label(),
                Config::path().display()
            );
        }
        return done(&status, line, &wiring);
    }
    let command = kind.sign_in_command();
    if command.is_empty() {
        // Another ACP agent: VeeCut knows no sign-in for it, so it never offers or starts one.
        let text = format!("{line}\n{}", kind.check_covers());
        return done(&status, text, &wiring);
    }
    match status.readiness {
        // Install hints pipe remote scripts into a shell; running one stays the user's call.
        Readiness::NotInstalled => bail!(
            "{line}\nVeeCut never runs installers. Install it yourself, then run `veecut connect {}` again.",
            kind.name()
        ),
        Readiness::SignedOut => {}
        _ if args.login => {}
        _ => {
            let text = format!(
                "{line}\n{}\nTo run its sign-in anyway: veecut connect {} --login",
                kind.check_covers(),
                kind.name()
            );
            return done(&status, text, &wiring);
        }
    }
    if !std::io::stdin().is_terminal() {
        bail!(
            "{line}\nSigning in needs a terminal: run `veecut connect {}` in one, or run `{command}` yourself.",
            kind.name()
        );
    }
    eprintln!("Signing in to {} with `{command}`.", kind.label());
    let exit = agent::sign_in(kind)?;
    let after = check(kind);
    let text = format!("{}\n{}", agent_line(&after), kind.check_covers());
    if !exit.success() {
        // A passing check (OpenCode's model list, Gemini's "not checked") cannot vouch for a
        // sign-in that failed.
        bail!("`{command}` exited with {exit}.\n{text}");
    }
    done(&after, text, &wiring)
}

/// Asks for a key, lets its provider say whether it is good, and keeps it.
fn take_key(kind: AgentKind, provider: Provider) -> Result<()> {
    let label = kind.label();
    let stdin = std::io::stdin();
    let asks = stdin.is_terminal();
    if asks {
        eprintln!("{}", kind.about().account);
        eprintln!("Get a key at {}", provider.page());
        // Ctrl+C would leave a terminal that hides what is typed.
        let _ = ctrlc::set_handler(|| {
            echo(true);
            std::process::exit(130);
        });
        let shows = if echo(false) {
            "stays hidden"
        } else {
            "will show here"
        };
        eprint!("Paste your {label} key and press Enter (it {shows}): ");
        let _ = std::io::stderr().flush();
    }
    let mut key = String::new();
    let read = stdin.read_line(&mut key);
    if asks {
        echo(true);
        eprintln!();
    }
    read.context("reading the key")?;
    let key = key.trim();
    if key.is_empty() {
        bail!(
            "No key given. Run `veecut connect {}` in a terminal and paste it there.",
            kind.name()
        );
    }
    if !provider.check_key(key)? {
        bail!(
            "{label} did not accept that key. Copy it again from {}",
            provider.page()
        );
    }
    provider.save_key(key)
}

/// Whether the terminal shows what is typed. False when it could not be told.
#[cfg(unix)]
fn echo(on: bool) -> bool {
    let mode = if on { "echo" } else { "-echo" };
    let told = std::process::Command::new("stty").arg(mode).status();
    told.is_ok_and(|status| status.success())
}

#[cfg(windows)]
fn echo(on: bool) -> bool {
    use windows_sys::Win32::System::Console::{
        ENABLE_ECHO_INPUT, GetConsoleMode, GetStdHandle, STD_INPUT_HANDLE, SetConsoleMode,
    };
    // SAFETY: the handle is this program's own input, and `mode` outlives the call that fills it.
    unsafe {
        let input = GetStdHandle(STD_INPUT_HANDLE);
        let mut mode = 0;
        if GetConsoleMode(input, &mut mode) == 0 {
            return false;
        }
        let mode = match on {
            true => mode | ENABLE_ECHO_INPUT,
            false => mode & !ENABLE_ECHO_INPUT,
        };
        SetConsoleMode(input, mode) != 0
    }
}

/// `veecut disconnect NAME`: VeeCut stops using the agent, or Higgsfield. Its sign-in stays its own;
/// a key was given to VeeCut, so it goes.
pub fn disconnect(name: &str) -> Result<Out> {
    refuse_in_agent_run(
        "disconnect",
        std::env::var_os(agent::AGENT_RUN_ENV).as_deref(),
    )?;
    let mut config = Config::load()?;
    if name.eq_ignore_ascii_case("higgsfield") {
        let text = if config.higgsfield.connected {
            config.higgsfield.connected = false;
            config.save()?;
            "Disconnected Higgsfield. VeeCut no longer starts it. You stay signed in to Higgsfield itself."
        } else {
            "Higgsfield is not connected."
        };
        return Ok(Out::new(
            text,
            json!({ "service": "higgsfield", "connected": false }),
        ));
    }
    let kind = agent_kind(name)?;
    let had_key = kind.provider().is_some_and(Provider::has_key);
    if let Some(provider) = kind.provider() {
        provider.forget_key()?;
    }
    if !config.agent.connected().contains(&kind) && !had_key {
        return Ok(Out::new(
            format!("{} is not connected.", kind.label()),
            json!({ "agent": kind.name(), "connected": false }),
        ));
    }
    config.disconnect_agent(kind);
    config.save()?;
    let label = kind.label();
    let mut text = if had_key {
        format!("Disconnected {label} and removed your key from this computer.")
    } else {
        format!(
            "Disconnected {label}. VeeCut no longer checks or starts it. You stay signed in to {label} itself."
        )
    };
    let next = first(&config);
    if let Some(next) = next {
        text.push_str(&format!("\nRequests now go to {} first.", next.label()));
    }
    Ok(Out::new(
        text,
        json!({ "agent": kind.name(), "connected": false, "default": next.map(AgentKind::name) }),
    ))
}

/// The agent that gets a request first.
fn first(config: &Config) -> Option<AgentKind> {
    config.first_agent(config.agent.free_hand)
}

/// One agent's readiness.
fn check(kind: AgentKind) -> AgentStatus {
    agent::detect(&[kind]).remove(0)
}

/// Connects the agent and gives `text` as the result when it can run, else as the error, so the
/// exit code says whether the agent is usable.
fn done(status: &AgentStatus, mut text: String, wiring: &[harness::Wiring]) -> Result<Out> {
    if status.can_run() {
        let mut config = Config::load()?;
        config.connect_agent(status.kind);
        config.save()?;
        text.push_str(&format!("\nConnected {}.", status.kind.label()));
        text.push_str(&match first(&config) {
            Some(first) if first != status.kind => format!(
                " Requests go to {} first, and to this one when it cannot work.",
                first.label()
            ),
            _ => " It gets your requests.".into(),
        });
    }
    if status.readiness == Readiness::NeedsModel {
        let name = status.kind.name();
        text.push_str(&format!(
            "\nPick one in Studio, or write it into {} yourself:\n[agent.selection.{name}]\nmodel = \"...\"\n`veecut agent --models --with {name}` lists them.",
            Config::path().display()
        ));
    }
    if !wiring.is_empty() {
        text.push('\n');
        text.push_str(&harness::summary(wiring));
    }
    if !status.can_run() {
        bail!("{text}");
    }
    let mut out = report(std::slice::from_ref(status), wiring);
    out.text = text;
    Ok(out)
}

/// Each agent's readiness followed by the same wiring data in text and JSON.
fn report(statuses: &[AgentStatus], wiring: &[harness::Wiring]) -> Out {
    let mut lines: Vec<String> = statuses.iter().map(agent_line).collect();
    if !wiring.is_empty() {
        lines.push(harness::summary(wiring));
    }
    lines.push("Connect an agent: veecut connect <agent>".into());
    let agents: Vec<Value> = statuses
        .iter()
        .map(|status| {
            // A custom command is installed and signed in its own way.
            let built_in = !status.command_override;
            json!({
                "name": status.kind.name(),
                "label": status.kind.label(),
                "readiness": status.readiness,
                "detail": status.detail,
                "fix": status.fix,
                "sign_in": built_in
                    .then(|| status.kind.sign_in_command())
                    .filter(|command| !command.is_empty()),
                "install": built_in.then(|| status.kind.install_hint()),
                "command_override": status.command_override,
            })
        })
        .collect();
    Out::new(
        lines.join("\n"),
        json!({ "agents": agents, "wiring": (!wiring.is_empty()).then_some(wiring) }),
    )
}

/// Names the agents that are not connected, and which of them are on this computer; then the
/// providers that only need a key. Looking for a program starts nothing.
fn append_available(out: &mut Out, config: &Config) {
    let connected = config.agent.connected();
    let others: Vec<AgentKind> = AgentKind::ALL
        .into_iter()
        .filter(|kind| !connected.contains(kind))
        .collect();
    let (mut names, mut keys) = (Vec::new(), Vec::new());
    for &kind in &others {
        if kind.provider().is_some() {
            keys.push(kind.name().to_owned());
        } else if agent::installed(kind, config) {
            names.push(format!("{} (installed)", kind.name()));
        } else {
            names.push(kind.name().to_owned());
        }
    }
    for (what, names) in [("Not connected", names), ("With a key of yours", keys)] {
        if !names.is_empty() {
            out.text
                .push_str(&format!("\n{what}: {}", names.join(", ")));
        }
    }
    out.json["default"] = json!(first(config).map(AgentKind::name));
    out.json["not_connected"] = others
        .iter()
        .map(|&kind| {
            json!({
                "name": kind.name(),
                "label": kind.label(),
                "installed": agent::installed(kind, config),
            })
        })
        .collect();
}

/// Adds Higgsfield to the existing doctor report without changing its other checks.
pub fn doctor(workspace: Option<&Path>) -> Result<Out> {
    let mut out = crate::commands::doctor(workspace)?;
    let status = higgsfield_status(&Config::load().unwrap_or_default());
    append_higgsfield(&mut out, status.as_ref());
    // Not connected is a choice, not a fault, so it gets no check.
    if let (Some(status), Some(checks)) = (status, out.json["checks"].as_array_mut()) {
        checks.push(json!({
            "name": "higgsfield",
            "ok": matches!(status, HiggsfieldReadiness::Ready { .. }),
            "detail": higgsfield_line(&status),
            "readiness": status,
        }));
    }
    Ok(out)
}

/// Higgsfield's readiness once the person connected it; `None` before that, when nothing may start
/// its CLI.
fn higgsfield_status(config: &Config) -> Option<HiggsfieldReadiness> {
    config.higgsfield.connected.then(|| {
        Higgsfield::find()
            .map(|hf| hf.status())
            .unwrap_or(HiggsfieldReadiness::NotInstalled)
    })
}

fn higgsfield_line(status: &HiggsfieldReadiness) -> String {
    match status {
        HiggsfieldReadiness::Ready { plan, credits } => {
            format!("ok      Higgsfield: {plan} plan, {credits} credits")
        }
        HiggsfieldReadiness::NotInstalled => {
            "missing Higgsfield: install it yourself with `npm install -g @higgsfield/cli` (https://higgsfield.ai/cli). VeeCut never runs installers.".into()
        }
        HiggsfieldReadiness::SignedOut => {
            "signed out Higgsfield: run `veecut connect higgsfield` in a terminal.".into()
        }
        HiggsfieldReadiness::NoWorkspace => {
            "needs workspace Higgsfield: run `higgsfield workspace list`, then `higgsfield workspace set <workspace_id>`.".into()
        }
        HiggsfieldReadiness::CheckFailed(error) => {
            format!("check failed Higgsfield: {error}")
        }
    }
}

fn append_higgsfield(out: &mut Out, status: Option<&HiggsfieldReadiness>) {
    if !out.text.is_empty() {
        out.text.push('\n');
    }
    match status {
        Some(status) => {
            out.text.push_str(&higgsfield_line(status));
            out.json["higgsfield"] = json!(status);
        }
        None => {
            out.text.push_str(
                "Not connected: Higgsfield, for AI pictures, video, voices and songs (`veecut connect higgsfield`)",
            );
            out.json["higgsfield"] = json!({ "status": "not_connected" });
        }
    }
}

/// Naming Higgsfield is how a person opts in to it; says what that allows.
fn use_higgsfield(mut out: Out) -> Result<Out> {
    let mut config = Config::load()?;
    if !config.higgsfield.connected {
        config.higgsfield.connected = true;
        config.save()?;
    }
    out.text.push_str(
        "\nConnected Higgsfield. It gets your prompt, and a start image if you add one, even to check a price. You see the price in credits before anything is made.",
    );
    out.text.push_str(if config.higgsfield.agents_may_spend {
        " Agents may spend credits within your limits."
    } else {
        " Agents can ask for a price but not spend credits."
    });
    Ok(out)
}

fn connect_higgsfield(login: bool, json: bool) -> Result<Out> {
    let hf = Higgsfield::find();
    let before = hf
        .as_ref()
        .map(|hf| hf.status())
        .unwrap_or(HiggsfieldReadiness::NotInstalled);
    let mut out = Out::new("", json!({}));
    append_higgsfield(&mut out, Some(&before));
    // Machine-readable status must never launch OAuth or inherit account-status output.
    if json {
        return Ok(out);
    }
    let Some(hf) = hf else {
        bail!("{}", out.text);
    };
    if !login && !matches!(before, HiggsfieldReadiness::SignedOut) {
        if matches!(before, HiggsfieldReadiness::Ready { .. }) {
            out.text.push_str("\nVeeCut never sees your Higgsfield password or token. The Higgsfield CLI keeps your sign-in.\nTo sign in again: veecut connect higgsfield --login");
            return use_higgsfield(out);
        }
        bail!("{}", out.text);
    }
    if !std::io::stdin().is_terminal()
        || !std::io::stdout().is_terminal()
        || !std::io::stderr().is_terminal()
    {
        bail!(
            "Signing in needs a terminal. Run `veecut connect higgsfield` there, or run `higgsfield auth login` yourself."
        );
    }
    eprintln!(
        "Signing in with `higgsfield auth login`. Approve sign-in in your browser.\nVeeCut never sees your Higgsfield password or token. The Higgsfield CLI keeps your sign-in."
    );
    // Only the explicit auth login command inherits terminal output. Account checks stay piped
    // inside the engine, which returns the plan and credits without the email.
    let exit = hf
        .login()
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .context("could not start Higgsfield sign-in; run `higgsfield auth login` yourself")?;
    if !exit.success() {
        bail!(
            "Higgsfield sign-in exited with {exit}. Run `veecut connect higgsfield` in a terminal to try again."
        );
    }
    let after = hf.status();
    let mut out = Out::new("", json!({}));
    append_higgsfield(&mut out, Some(&after));
    if !matches!(after, HiggsfieldReadiness::Ready { .. }) {
        bail!("{}", out.text);
    }
    use_higgsfield(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn higgsfield_readiness_has_actionable_text_and_structured_status() {
        for (status, name, hint) in [
            (
                HiggsfieldReadiness::NotInstalled,
                "not_installed",
                "npm install -g @higgsfield/cli",
            ),
            (
                HiggsfieldReadiness::SignedOut,
                "signed_out",
                "veecut connect higgsfield",
            ),
            (
                HiggsfieldReadiness::NoWorkspace,
                "no_workspace",
                "higgsfield workspace set",
            ),
            (
                HiggsfieldReadiness::CheckFailed("Service unavailable".into()),
                "check_failed",
                "Service unavailable",
            ),
            (
                HiggsfieldReadiness::Ready {
                    plan: "ultra".into(),
                    credits: 3.25,
                },
                "ready",
                "ultra plan, 3.25 credits",
            ),
        ] {
            let mut out = report(&[], &[]);
            append_higgsfield(&mut out, Some(&status));
            assert_eq!(out.json["higgsfield"]["status"], name);
            assert!(out.text.contains(hint), "{}", out.text);
            assert!(out.json["agents"].as_array().unwrap().is_empty());
        }
    }

    #[test]
    fn report_gives_each_agent_its_next_step_and_never_a_sign_in_for_custom_commands() {
        let statuses = [
            AgentStatus {
                kind: AgentKind::Claude,
                readiness: Readiness::SignedOut,
                detail: "Signed out.".into(),
                fix: Some("claude auth login".into()),
                command_override: false,
            },
            AgentStatus {
                kind: AgentKind::Codex,
                readiness: Readiness::NotInstalled,
                detail: "Custom command not found: my-codex".into(),
                fix: Some("Install my-codex or fix the command override in config.toml".into()),
                command_override: true,
            },
        ];
        let out = report(&statuses, &[]);
        assert_eq!(
            out.text,
            "signed out Claude: Signed out. Fix: claude auth login\n\
             missing Codex: Custom command not found: my-codex. Fix: Install my-codex or fix the command override in config.toml\n\
             Connect an agent: veecut connect <agent>"
        );
        assert_eq!(
            out.json,
            json!({ "agents": [
                {
                    "name": "claude",
                    "label": "Claude",
                    "readiness": "signed_out",
                    "detail": "Signed out.",
                    "fix": "claude auth login",
                    "sign_in": AgentKind::Claude.sign_in_command(),
                    "install": AgentKind::Claude.install_hint(),
                    "command_override": false,
                },
                {
                    "name": "codex",
                    "label": "Codex",
                    "readiness": "not_installed",
                    "detail": "Custom command not found: my-codex",
                    "fix": "Install my-codex or fix the command override in config.toml",
                    "sign_in": null,
                    "install": null,
                    "command_override": true,
                },
            ], "wiring": null})
        );
    }

    #[test]
    fn report_includes_workspace_wiring_in_text_and_json() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(tmp.path()).unwrap();
        let wiring = harness::check(&ws);
        let out = report(&[], &wiring);
        // The section is there: it is the only place the text names a wiring file.
        assert!(out.text.contains(".mcp.json: current"));
        assert_eq!(out.json["wiring"], serde_json::to_value(&wiring).unwrap());
        assert!(
            out.json["wiring"]
                .as_array()
                .unwrap()
                .iter()
                .all(|row| { row["file_present"] == true && row["state"] == "current" })
        );
    }
}
