//! `veecut connect`: coding-agent readiness, workspace wiring and sign-in from this terminal.
//! It never installs anything or loads the workspace `.env`.

use std::io::IsTerminal;
use std::path::Path;

use anyhow::{Result, bail};
use clap::Args;
use serde_json::{Value, json};
use veecut_engine::agent::{self, AgentKind, AgentStatus, Readiness};
use veecut_engine::config::Config;
use veecut_engine::workspace::{Workspace, harness};

use crate::commands::{Out, agent_kind, agent_line, refuse_in_agent_run};

#[derive(Args)]
pub struct ConnectArgs {
    /// opencode, claude, codex, antigravity, gemini, omp, or acp for another ACP agent set in
    /// config.toml. Without it, every agent's status.
    pub agent: Option<String>,
    /// Run the agent's sign-in even when it looks signed in (an expired sign-in, another account).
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
        return Ok(report(&agent::detect(), &wiring));
    };
    let kind = agent_kind(name)?;
    let status = check(kind);
    if json {
        return Ok(report(std::slice::from_ref(&status), &wiring));
    }
    let line = agent_line(&status);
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

/// One agent's readiness.
// ponytail: detect() checks every agent (in parallel, about five seconds at most) to read
// one; add an engine `detect_one` when that wait matters.
fn check(kind: AgentKind) -> AgentStatus {
    agent::detect()
        .into_iter()
        .find(|status| status.kind == kind)
        .expect("detect() reports every agent")
}

/// `text` as the result when the agent can run, else as the error, so the exit code says
/// whether the agent is usable.
fn done(status: &AgentStatus, mut text: String, wiring: &[harness::Wiring]) -> Result<Out> {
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

#[cfg(test)]
mod tests {
    use super::*;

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
            "signed out Claude Code: Signed out. Fix: claude auth login\n\
             missing Codex: Custom command not found: my-codex. Fix: Install my-codex or fix the command override in config.toml\n\
             Connect an agent: veecut connect <agent>"
        );
        assert_eq!(
            out.json,
            json!({ "agents": [
                {
                    "name": "claude",
                    "label": "Claude Code",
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
