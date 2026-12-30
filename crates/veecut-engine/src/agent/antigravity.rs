//! Antigravity CLI (`agy`): stream-json output on the free Gemini model unless another is
//! chosen, with the person's saved permissions plus `command(veecut)` passed inline for each
//! run. Its readiness check lists models, which needs a sign-in.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Result, anyhow};

use crate::config::Config;

use super::models::{EffortChoice, ModelChoice, ModelCost, levels, model_name};
use super::process::find_program;
use super::protocol::Protocol;
use super::readiness::{AgentStatus, CheckOutput, Readiness, check_command};
use super::spec::{self, About, Probe, Scope, Spec};
use super::{
    ANTIGRAVITY_ALLOW_FIX, ANTIGRAVITY_DEFAULT_MODEL, ANTIGRAVITY_HYDROGEN, ANTIGRAVITY_SETTINGS,
    ANTIGRAVITY_SIGN_IN, AgentKind, PROMPT, Selection,
};

pub(super) const SPEC: Spec = Spec {
    name: "antigravity",
    label: "Antigravity CLI",
    about: About {
        account: "Uses your Google account. One model is free.",
        sends_to: "Google",
        own_tools: true,
    },
    program: "agy",
    install_hint,
    sign_in: "agy",
    default_model: Some(ANTIGRAVITY_DEFAULT_MODEL),
    protocol: Protocol::Antigravity,
    argv,
    // Global settings stay; `prepare` passes their `permissions` plus `command(veecut)` for the
    // run only.
    lean_args: &[],
    env: spec::no_env,
    prepare,
    probe: Probe::Custom(probe),
    // No labels, so `model_choice` names each model from its id.
    models: &[
        (ANTIGRAVITY_HYDROGEN[0], ""),
        (ANTIGRAVITY_HYDROGEN[1], ""),
        (ANTIGRAVITY_HYDROGEN[2], ""),
        (ANTIGRAVITY_HYDROGEN[3], ""),
        ("gemini-4-neon-medium", ""),
        ("gemini-4-neon-low", ""),
        ("gemini-4-neon-high", ""),
        ("gemini-4-neon-xhigh", ""),
        ("gemini-4-carbon-medium", ""),
        ("gemini-4-carbon-low", ""),
        ("gemini-4-carbon-high", ""),
        ("gemini-pro-orchestrator", ""),
        ("gemini-pro-orchestrator-neon", ""),
        ("gemini-pro-orchestrator-argon", ""),
    ],
    model_choice,
    discover_models: Some(discover_models),
    efforts,
    signed_out_note: "",
    cost_note: None,
    check_covers: "The check lists models with `agy models`, which needs a sign-in; usage limits only show when a run starts.",
    streams_answer: true,
};

fn install_hint() -> &'static str {
    "Install Antigravity CLI from https://antigravity.google/download (or brew), then run `agy` once to sign in with a Google account."
}

fn argv(selection: &Selection) -> Vec<String> {
    let (model, effort) = spec::chosen(selection);
    let mut argv: Vec<String> = Vec::new();
    let mut add = |args: &[&str]| argv.extend(args.iter().map(|arg| arg.to_string()));
    add(&[
        SPEC.program,
        "-p",
        PROMPT,
        "--output-format",
        "stream-json",
        "--mode",
        "accept-edits",
        "--print-timeout",
        "0s",
        "--model",
        model.unwrap_or(ANTIGRAVITY_DEFAULT_MODEL),
    ]);
    if let Some(effort) = effort {
        add(&["--effort", effort]);
    }
    argv
}

/// Adds `--settings` with the saved permissions plus `command(veecut)` (see [`run_settings`]).
fn prepare(argv: &mut Vec<String>, _: &Scope) {
    let saved = dirs::home_dir().map(|home| home.join(ANTIGRAVITY_SETTINGS));
    if let Some(settings) = run_settings(saved.as_deref()) {
        argv.extend(["--settings".into(), settings]);
    }
}

/// Lists models, which needs a sign-in, and reads the saved settings.
fn probe(_: AgentKind, program: &Path, _: &Config) -> AgentStatus {
    let settings = dirs::home_dir().map(|home| home.join(ANTIGRAVITY_SETTINGS));
    status(check_models(program), settings.as_deref())
}

fn status(output: Result<CheckOutput>, settings: Option<&Path>) -> AgentStatus {
    let kind = AgentKind::Antigravity;
    let mut status = match output {
        Ok(output) if signed_out(&output.stdout) || signed_out(&output.stderr) => {
            let mut status = AgentStatus::new(kind, Readiness::SignedOut, "Signed out.");
            status.fix = Some(ANTIGRAVITY_SIGN_IN.into());
            status
        }
        Ok(output) if output.success && parse_models(&output.stdout).next().is_some() => {
            AgentStatus::new(
                kind,
                Readiness::Ready,
                "Signed in. Usage limits are not checked.",
            )
        }
        other => {
            let detail = match other {
                Ok(output) => model_error(&output),
                Err(error) => format!("{error:#}"),
            };
            let mut status = AgentStatus::new(kind, Readiness::CheckFailed, detail);
            status.fix = Some("Run agy models to inspect the error.".into());
            status
        }
    };
    // Runs add `command(veecut)` to the person's own rules (see `run_settings`), except when
    // their settings file cannot be read as JSON.
    if saved_settings(settings).is_none() {
        let fix = status.fix.get_or_insert_with(String::new);
        if !fix.is_empty() {
            fix.push(' ');
        }
        fix.push_str(ANTIGRAVITY_ALLOW_FIX);
    }
    status
}

/// Whether the `allow` rules of Antigravity `permissions` already cover every VeeCut command.
fn allows_veecut(permissions: &serde_json::Value) -> bool {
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
fn saved_settings(path: Option<&Path>) -> Option<serde_json::Value> {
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
fn run_settings(saved: Option<&Path>) -> Option<String> {
    let saved = saved_settings(saved)?;
    let mut permissions = match saved.get("permissions") {
        Some(permissions @ serde_json::Value::Object(_)) => permissions.clone(),
        _ => serde_json::json!({}),
    };
    if !allows_veecut(&permissions) {
        match permissions["allow"].as_array_mut() {
            Some(allow) => allow.push("command(veecut)".into()),
            None => permissions["allow"] = serde_json::json!(["command(veecut)"]),
        }
    }
    Some(serde_json::json!({ "permissions": permissions }).to_string())
}

/// The picker entry for `id`, named `label` when `agy models` gave one.
fn model_choice(id: &str, label: &str) -> ModelChoice {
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

/// The models `agy models` lists, the free default first.
fn discover_models(_: AgentKind) -> Result<Vec<ModelChoice>> {
    let program = find_program(SPEC.program).ok_or_else(|| anyhow!(install_hint()))?;
    let output = check_models(&program)?;
    if signed_out(&output.stdout) || signed_out(&output.stderr) {
        anyhow::bail!(ANTIGRAVITY_SIGN_IN);
    }
    let mut list: Vec<_> = parse_models(&output.stdout)
        .map(|(id, label)| model_choice(id, label))
        .collect();
    if !output.success || list.is_empty() {
        anyhow::bail!("{}", model_error(&output));
    }
    if let Some(index) = list
        .iter()
        .position(|model| model.id == ANTIGRAVITY_DEFAULT_MODEL)
    {
        list[..=index].rotate_right(1);
    }
    Ok(list)
}

fn parse_models(text: &str) -> impl Iterator<Item = (&str, &str)> {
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

fn check_models(program: &Path) -> Result<CheckOutput> {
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

/// Whether Antigravity's words say it needs a sign-in.
pub(super) fn signed_out(text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    text.contains("please sign in to view available models")
        || text.contains("authentication required")
}

fn model_error(output: &CheckOutput) -> String {
    let diagnostic = output.stderr.trim();
    if diagnostic.is_empty() {
        "agy models did not return a model list.".into()
    } else {
        diagnostic.chars().take(600).collect()
    }
}

fn efforts(model: Option<&str>) -> Vec<EffortChoice> {
    match model.unwrap_or(ANTIGRAVITY_DEFAULT_MODEL) {
        id if id.starts_with("gemini-pro-orchestrator") => Vec::new(),
        id if id.starts_with("gemini-4-carbon-") => levels(&["low", "medium", "high"]),
        _ => levels(&["low", "medium", "high", "xhigh"]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::output_tests::argv;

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
    fn antigravity_model_choices_include_live_labels_and_the_free_badge() {
        let list = parse_models(
            "Available models:\ngemini-4-hydrogen-medium  Gemini 4 Hydrogen (Medium)\n\
             gemini-4-neon-xhigh  Gemini 4 Neon (XHigh)\n\
             gemini-3.8-flash-high  Gemini 3.8 Flash (High)\n",
        )
        .collect::<Vec<_>>();
        assert_eq!(list.len(), 2);
        let free = model_choice(list[0].0, list[0].1);
        assert_eq!(free.cost, ModelCost::Free);
        assert_eq!(free.note, "free Google account, weekly limit");
        assert!(free.sees_pictures);
        assert_eq!(free.name, "Gemini 4 Hydrogen (Medium)");
        assert_eq!(
            model_choice(list[1].0, list[1].1).cost,
            ModelCost::GoogleAiPro
        );
    }

    #[test]
    fn antigravity_doctor_checks_the_users_veecut_allow_rule_read_only() {
        let tmp = tempfile::tempdir().unwrap();
        let settings = tmp.path().join("settings.json");
        let status = |signed_in| {
            status(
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
        let settings = || parsed(run_settings(Some(&saved)));
        let only_rule = serde_json::json!({ "permissions": { "allow": ["command(veecut)"] } });
        // No saved file, or no home folder to hold one: the rule alone.
        assert_eq!(settings(), Some(only_rule.clone()));
        assert_eq!(parsed(run_settings(None)), Some(only_rule));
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
