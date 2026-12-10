//! Read-only readiness checks for each agent, and the Antigravity settings a run passes inline.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use anyhow::Result;
use serde::Serialize;

use crate::config::Config;

use super::models::{
    antigravity_model_error, antigravity_signed_out, check_antigravity_models,
    list_opencode_models, parse_antigravity_models, parse_models,
};
use super::process::{Spawn, Stop, Stream, find_program, launch};
use super::{
    ANTIGRAVITY_ALLOW_FIX, ANTIGRAVITY_SETTINGS, ANTIGRAVITY_SIGN_IN, AgentKind,
    OPENCODE_DEFAULT_MODEL, Outcome,
};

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
pub(super) fn antigravity_run_settings(saved: Option<&Path>) -> Option<String> {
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
pub(super) struct CheckOutput {
    pub(super) success: bool,
    pub(super) stdout: String,
    pub(super) stderr: String,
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

pub(super) fn check_command(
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

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::time::Instant;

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
}
