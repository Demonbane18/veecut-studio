//! Read-only readiness checks for each agent, run the way its spec's probe says.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::Serialize;

use crate::config::Config;

use super::models::ModelChoice;
use super::process::{Spawn, Stop, Stream, find_program, launch};
use super::protocol::{Decoder, Protocol, acp};
use super::spec::Probe;
use super::{
    AgentKind, FailureKind, Outcome, Output, Selection, Unavailable, drive_decoder, unavailable,
};

/// Read-only readiness, separate from whether a CLI can print a version.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Readiness {
    Ready,
    NotInstalled,
    SignedOut,
    /// Installed, but the model a run would use is not on offer; the person picks another.
    NeedsModel,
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

    pub(super) fn new(kind: AgentKind, readiness: Readiness, detail: impl Into<String>) -> Self {
        Self {
            kind,
            readiness,
            detail: detail.into(),
            fix: None,
            command_override: false,
        }
    }
}

/// The state of `kinds`, in that order. Only these programs start; checks never sign in or edit
/// settings. Supported auth checks take at most five seconds, plus the bounded pipe drain.
pub fn detect(kinds: &[AgentKind]) -> Vec<AgentStatus> {
    let config = Config::load().map_err(|error| format!("{error:#}"));
    thread::scope(|scope| {
        let handles: Vec<_> = kinds
            .iter()
            .map(|&kind| {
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

/// Whether `kind`'s CLI, or the program of its custom command, is on this computer. Starts
/// nothing.
pub fn installed(kind: AgentKind, config: &Config) -> bool {
    let program = super::agent_program(config, kind);
    !program.is_empty() && find_program(program).is_some()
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
    if kind.program().is_empty() {
        // An agent with no built-in program runs only a configured command.
        let mut status = AgentStatus::new(kind, Readiness::CheckFailed, "No command configured.");
        status.fix = Some(format!(
            "Add your agent's command to {}, for example:\n{}",
            Config::path().display(),
            kind.install_hint()
        ));
        return status;
    }
    let Some(program) = find_program(kind.program()) else {
        let missing = match kind {
            AgentKind::Key(_) => "It runs through OpenCode, which is not installed.",
            _ => "Not installed.",
        };
        let mut status = AgentStatus::new(kind, Readiness::NotInstalled, missing);
        status.fix = Some(kind.install_hint().into());
        return status;
    };
    let args = match kind.spec().probe {
        Probe::Auth { args, .. } => args,
        Probe::Custom(check) => return check(kind, &program, config),
        Probe::Session => return session_status(kind, opens_session(kind, &program).1),
        Probe::None => {
            return AgentStatus::new(
                kind,
                Readiness::Unverified,
                "Installed; sign-in and provider access are not verified.",
            );
        }
    };
    let owned: Vec<_> = args.iter().map(|arg| (*arg).to_owned()).collect();
    let checked = made_own_folder()
        .and_then(|root| check_command(&program, &owned, &root, Duration::from_secs(5), 64 * 1024));
    match checked {
        Ok(output) => auth_status(kind, &output),
        Err(error) => {
            let mut status = AgentStatus::new(
                kind,
                Readiness::CheckFailed,
                format!("{} sign-in check failed: {error:#}", kind.label()),
            );
            status.fix = Some(run_fix(
                kind,
                args,
                " to inspect the error; fix CLI configuration and retry.",
            ));
            status
        }
    }
}

/// VeeCut's own folder for agents: the settings they get in VeeCut's runs are here, and their
/// programs run here for anything but a request. The folder VeeCut was started in can be a workspace
/// from somebody else, with settings for the agent in it. Only VeeCut and OpenCode write here; a
/// free hand cannot.
pub(super) fn own_folder() -> PathBuf {
    crate::config::home().join("agent-config")
}

/// [`own_folder`], made when it is not there yet.
pub(super) fn made_own_folder() -> Result<PathBuf> {
    let folder = own_folder();
    std::fs::create_dir_all(&folder).with_context(|| format!("creating {}", folder.display()))?;
    Ok(folder)
}

#[derive(Debug)]
pub(super) struct CheckOutput {
    pub(super) success: bool,
    pub(super) stdout: String,
    pub(super) stderr: String,
}

/// The status for the answer to `kind`'s [`Probe::Auth`] command.
fn auth_status(kind: AgentKind, output: &CheckOutput) -> AgentStatus {
    // An agent without an auth probe has nothing that reads the output, so it is unrecognized.
    let (args, signed_in): (&[&str], Option<bool>) = match kind.spec().probe {
        Probe::Auth { args, signed_in } => (args, signed_in(output)),
        Probe::None | Probe::Custom(_) | Probe::Session => (&[], None),
    };
    match signed_in {
        Some(true) if output.success => signed_in_status(kind, true),
        Some(false) => signed_in_status(kind, false),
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
            status.fix = Some(run_fix(
                kind,
                args,
                "; fix CLI configuration or check errors, then retry.",
            ));
            status
        }
    }
}

fn signed_in_status(kind: AgentKind, signed_in: bool) -> AgentStatus {
    if signed_in {
        return AgentStatus::new(
            kind,
            Readiness::Ready,
            "Signed in. Usage limits and provider access are not checked.",
        );
    }
    AgentStatus {
        fix: Some(kind.sign_in_command().into()),
        ..AgentStatus::new(kind, Readiness::SignedOut, "Signed out.")
    }
}

/// Opens an ACP session of `kind` and ends it again. It gets no server and no prompt, so nothing is
/// sent to a model; an agent that is signed out refuses it. Gives the models it offers, by id and
/// name, and how it ended.
fn opens_session(kind: AgentKind, program: &Path) -> (Vec<(String, String)>, Result<Outcome>) {
    let args = kind.default_command(&Selection::default()).split_off(1);
    let root = match made_own_folder() {
        Ok(root) => root,
        Err(error) => return (Vec::new(), Err(error)),
    };
    let spawn = Spawn {
        program,
        args: &args,
        root: &root,
        env: &[],
    };
    let mut decoder = Decoder::new(Protocol::Acp);
    decoder.common.agent = Some(kind);
    let setup = acp::Setup {
        only_opens: true,
        ..acp::Setup::default()
    };
    decoder.start_acp(&root, Path::new(""), setup, "");
    let stop = Stop::default();
    let done = stop_after(&stop, Duration::from_secs(20));
    let mut models = Vec::new();
    let outcome = drive_decoder(&spawn, &stop, decoder, &mut |output| {
        if let Output::Log(line) = output {
            models.extend(acp::offered_models(&line));
        }
    });
    let _ = done.send(());
    (models, outcome)
}

/// The models an agent names when it opens a session, for one that has no command to list them.
pub(super) fn session_models(kind: AgentKind) -> Result<Vec<ModelChoice>> {
    let program = find_program(kind.program())
        .ok_or_else(|| Unavailable::not_installed(kind, kind.program()))?;
    let (models, outcome) = opens_session(kind, &program);
    if matches!(outcome?, Outcome::Stopped) {
        bail!(no_answer(kind));
    }
    let choice = |(id, name): (String, String)| ModelChoice {
        name,
        ..(kind.spec().model_choice)(&id, "")
    };
    Ok(models.into_iter().map(choice).collect())
}

fn no_answer(kind: AgentKind) -> String {
    format!("{} did not answer within 20 seconds.", kind.label())
}

/// The status for how [`opens_session`] ended.
fn session_status(kind: AgentKind, outcome: Result<Outcome>) -> AgentStatus {
    let signed_out = |kind| kind == FailureKind::SignedOut;
    match &outcome {
        Ok(Outcome::Finished(_)) => signed_in_status(kind, true),
        _ if unavailable(&outcome).is_some_and(|failure| signed_out(failure.kind)) => {
            signed_in_status(kind, false)
        }
        Ok(Outcome::Stopped) => AgentStatus::new(kind, Readiness::CheckFailed, no_answer(kind)),
        Err(error) => AgentStatus::new(kind, Readiness::CheckFailed, format!("{error:#}")),
    }
}

/// The fix for a failed sign-in check: `Run <name> <args>`, then `then`, in one allocation.
fn run_fix(kind: AgentKind, args: &[&str], then: &str) -> String {
    let name = kind.name();
    let words: usize = args.iter().map(|arg| arg.len() + 1).sum();
    let mut fix = String::with_capacity("Run ".len() + name.len() + words + then.len());
    fix.push_str("Run ");
    fix.push_str(name);
    for arg in args {
        fix.push(' ');
        fix.push_str(arg);
    }
    fix.push_str(then);
    fix
}

/// Stops `stop` after `timeout`, unless something is sent before.
fn stop_after(stop: &Stop, timeout: Duration) -> mpsc::Sender<()> {
    let stop = stop.clone();
    let (done, timer) = mpsc::channel();
    thread::spawn(move || {
        if matches!(
            timer.recv_timeout(timeout),
            Err(mpsc::RecvTimeoutError::Timeout)
        ) {
            stop.stop();
        }
    });
    done
}

pub(super) fn check_command(
    program: &Path,
    args: &[String],
    root: &Path,
    timeout: Duration,
    max_output: usize,
) -> Result<CheckOutput> {
    check_command_with(program, args, root, &[], timeout, max_output)
}

/// [`check_command`] with `env` added to the environment.
pub(super) fn check_command_with(
    program: &Path,
    args: &[String],
    root: &Path,
    env: &[(&'static str, String)],
    timeout: Duration,
    max_output: usize,
) -> Result<CheckOutput> {
    let stop = Stop::default();
    let done = stop_after(&stop, timeout);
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
        env,
    };
    let result = launch(&spawn, &stop, None, &mut |stream, line| {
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

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::time::Instant;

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

    #[test]
    fn an_acp_agent_needs_a_configured_command() {
        let mut config = Config::default();
        let status = detect_kind(AgentKind::Acp, Ok(&config));
        assert_eq!(status.readiness, Readiness::CheckFailed);
        assert!(!status.can_run() && !status.command_override);
        let fix = status.fix.unwrap();
        let snippet = "[agent]\nacp = [\"grok\", \"agent\", \"stdio\"]";
        assert!(
            fix.ends_with(&format!(", for example:\n{snippet}")),
            "{fix}"
        );
        // The example pastes into config.toml as is.
        let pasted: Config = toml::from_str(snippet).unwrap();
        assert_eq!(
            pasted.agent.command(AgentKind::Acp),
            Some(&["grok".to_string(), "agent".into(), "stdio".into()][..])
        );
        let file = tempfile::NamedTempFile::new().unwrap();
        config.agent.acp = Some(vec![file.path().to_string_lossy().into_owned()]);
        let status = detect_kind(AgentKind::Acp, Ok(&config));
        assert_eq!(status.readiness, Readiness::Unverified);
        assert!(status.command_override && status.can_run());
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
}
