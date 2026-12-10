//! OpenCode: `opencode run --format json`, on a free model unless another is chosen. Its
//! readiness check is that the model a run would use is still offered.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Result, anyhow};

use crate::config::Config;

use super::models::{EffortChoice, ModelChoice, ModelCost, known_models, levels, model_name};
use super::process::find_program;
use super::protocol::Protocol;
use super::readiness::{AgentStatus, Readiness, check_command};
use super::spec::{self, Probe, Spec};
use super::{AgentKind, OPENCODE_DEFAULT_MODEL, PROMPT, Selection};

pub(super) const SPEC: Spec = Spec {
    name: "opencode",
    label: "OpenCode",
    program: "opencode",
    install_hint,
    sign_in: "opencode auth login",
    default_model: Some(OPENCODE_DEFAULT_MODEL),
    protocol: Protocol::OpenCode,
    argv,
    // `--pure` skips external plugins; `--print-logs --log-level ERROR` sends provider errors
    // (such as a used-up free allowance) to stderr, where the run catches them. Skills come
    // from `env`.
    lean_args: &["--pure", "--print-logs", "--log-level", "ERROR"],
    env,
    prepare: spec::unchanged,
    probe: Probe::Custom(probe),
    models: &[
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
    model_choice,
    discover_models: Some(discover_models),
    efforts,
    signed_out_note: "",
    cost_note: None,
    check_covers: "The check reads the model list with `opencode models`; credentials are only checked when a run starts.",
    streams_answer: false,
};

fn install_hint() -> &'static str {
    if cfg!(windows) {
        "npm install -g opencode-ai"
    } else {
        "curl -fsSL https://opencode.ai/install | bash"
    }
}

/// The free model needs no account.
fn argv(selection: &Selection) -> Vec<String> {
    let (model, effort) = spec::chosen(selection);
    let mut argv: Vec<String> = Vec::new();
    let mut add = |args: &[&str]| argv.extend(args.iter().map(|arg| arg.to_string()));
    add(&["opencode", "run", "--format", "json"]);
    add(SPEC.lean_args);
    add(&["--model", model.unwrap_or(OPENCODE_DEFAULT_MODEL)]);
    if let Some(effort) = effort {
        add(&["--variant", effort]);
    }
    add(&[PROMPT]);
    argv
}

/// OpenCode reads skills from `~/.agents/skills` and `~/.claude/skills` (472 on the owner's
/// machine) plus `.agents/skills` and `.claude/skills` in the project.
/// `OPENCODE_DISABLE_EXTERNAL_SKILLS` turns all of those off, project folders included, so the
/// workspace's own `.agents/skills` is added back through the inline config's `skills.paths`;
/// `OPENCODE_DISABLE_CLAUDE_CODE` also drops `~/.claude/CLAUDE.md`. OpenCode's global config
/// folder (`$XDG_CONFIG_HOME/opencode`: plugins, MCP servers, providers, AGENTS.md) is pointed
/// at the workspace's own `.veecut/agent-config`, which OpenCode creates empty; its data folder,
/// where the sign-in lives, is untouched, and the workspace's `opencode.json` still registers
/// the veecut MCP server.
/// ponytail: custom providers defined only in the person's global config are not seen.
fn env(root: &Path) -> Vec<(&'static str, String)> {
    vec![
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
    ]
}

/// Checks the model a run would use against `opencode models`.
fn probe(program: &Path, config: &Config) -> AgentStatus {
    let model = config
        .agent
        .selection(AgentKind::OpenCode)
        .model
        .unwrap_or_else(|| OPENCODE_DEFAULT_MODEL.into());
    // A slow or failing `opencode models` leaves the model unchecked, never fails doctor.
    let listed = list_models(program, Duration::from_secs(5))
        .ok()
        .map(|text| {
            parse_models(&text)
                .into_iter()
                .map(|m| m.id)
                .collect::<Vec<_>>()
        })
        .filter(|ids| !ids.is_empty());
    status(&model, listed.as_deref())
}

/// OpenCode needs no sign-in for its free models, so the one useful check is that the model a
/// run would use is still offered. `listed` is `None` when the list could not be read.
fn status(model: &str, listed: Option<&[String]>) -> AgentStatus {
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

fn model_choice(id: &str, note: &str) -> ModelChoice {
    ModelChoice {
        id: id.into(),
        name: model_name(id),
        cost: ModelCost::Free,
        sees_pictures: note.contains("reads images"),
        note: note.into(),
    }
}

/// The built-in list with the prices `opencode models` reports, then every other model it
/// lists.
fn discover_models() -> Result<Vec<ModelChoice>> {
    let mut list = known_models(AgentKind::OpenCode);
    for choice in parse_models(&model_output()?) {
        if let Some(known) = list.iter_mut().find(|model| model.id == choice.id) {
            if choice.cost != ModelCost::Unknown {
                known.cost = choice.cost;
            }
        } else {
            list.push(choice);
        }
    }
    Ok(list)
}

fn model_output() -> Result<String> {
    let program = find_program("opencode").ok_or_else(|| {
        anyhow!(
            "OpenCode is not installed. Install it with: {}",
            install_hint()
        )
    })?;
    list_models(&program, Duration::from_secs(15))
}

fn list_models(program: &Path, timeout: Duration) -> Result<String> {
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

/// Variants differ by model; this is what the free models report. Other OpenCode models list
/// none here, and --effort still passes any variant through.
fn efforts(model: Option<&str>) -> Vec<EffortChoice> {
    match model.unwrap_or(OPENCODE_DEFAULT_MODEL) {
        "opencode/hy4-flash-free" => levels(&["none", "high"]),
        "opencode/deepseek-v4.1-flash-free" => levels(&["low", "high", "max"]),
        "opencode/nemotron-3.5-super-vl-free" => {
            levels(&["none", "low", "medium", "high", "xhigh"])
        }
        "opencode/flint-40b-free" | "opencode/beam-free" => {
            levels(&["low", "medium", "high", "xhigh", "max"])
        }
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::output_tests::argv;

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
    fn doctor_flags_an_opencode_model_that_the_cli_no_longer_lists() {
        let listed = |ids: &[&str]| -> Vec<String> { ids.iter().map(|id| (*id).into()).collect() };
        let gone = status(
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

        let there = status(
            OPENCODE_DEFAULT_MODEL,
            Some(&listed(&["opencode/hy4-flash-free"])),
        );
        assert_eq!(there.readiness, Readiness::Ready);
        // A list that could not be read never fails the check.
        assert_eq!(
            status("opencode/gone-free", None).readiness,
            Readiness::Ready
        );
    }
}
