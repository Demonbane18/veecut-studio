//! Codex: `codex exec --json` in a workspace-write sandbox, without the person's config.toml and
//! with only the veecut MCP server. Its readiness check is `codex login status`.

use std::time::Duration;

use anyhow::{Context, Result, ensure};

use super::models::{EffortChoice, ModelChoice, ModelCost, level, levels, model_name};
use super::process::find_program;
use super::protocol::Protocol;
use super::readiness::{CheckOutput, check_command};
use super::spec::{self, Probe, Spec};
use super::{CODEX_VEECUT_MCP, PROMPT, Selection};

pub(super) const SPEC: Spec = Spec {
    name: "codex",
    label: "Codex",
    program: "codex",
    install_hint,
    sign_in: "codex login",
    default_model: None,
    protocol: Protocol::Codex,
    argv,
    // `--ignore-user-config` skips `config.toml` (its MCP servers, plugins and hooks; the login
    // in `auth.json` stays), so `veecut mcp` is registered again with an `-c` override and its
    // tools are pre-approved, as Claude's are. `skills.include_instructions` drops the catalog
    // of every installed skill; the workspace AGENTS.md names the veecut skill by path.
    // ponytail: model, network and service-tier defaults from `config.toml` do not apply;
    // `~/.codex/AGENTS.md` still loads.
    lean_args: &[
        "--ignore-user-config",
        "-c",
        "skills.include_instructions=false",
        "-c",
        CODEX_VEECUT_MCP,
    ],
    env: spec::no_env,
    prepare: spec::unchanged,
    probe: Probe::Auth {
        args: &["login", "status"],
        signed_in,
    },
    models: &[
        ("gpt-5.6-terra", "Balanced"),
        ("gpt-5.6-luna", "Fast and efficient"),
        ("gpt-reserve", "Fast and affordable"),
        ("gpt-5.6-sol", "Workhorse"),
        ("gpt-6-astra", "Frontier"),
    ],
    model_choice,
    discover_models: Some(discover_models),
    efforts,
    signed_out_note: "",
    cost_note: None,
    check_covers: "The check asks `codex login status` whether a sign-in is saved; usage limits only show when a run starts.",
    streams_answer: false,
};

fn install_hint() -> &'static str {
    "npm install -g @openai/codex"
}

fn argv(selection: &Selection) -> Vec<String> {
    let (model, effort) = spec::chosen(selection);
    let mut argv: Vec<String> = Vec::new();
    let mut add = |args: &[&str]| argv.extend(args.iter().map(|arg| arg.to_string()));
    add(&[
        "codex",
        "exec",
        "--json",
        "--sandbox",
        "workspace-write",
        "--skip-git-repo-check",
    ]);
    add(SPEC.lean_args);
    if let Some(model) = model {
        add(&["-m", model]);
    }
    if let Some(effort) = effort {
        // A TOML string, so the value stays one value whatever it contains.
        let value = serde_json::to_string(effort).expect("a string serializes");
        add(&["-c", &format!("model_reasoning_effort={value}")]);
    }
    add(&["--", PROMPT]);
    argv
}

/// `codex login status` says `Logged in using ...` or `Not logged in`, on either stream.
fn signed_in(output: &CheckOutput) -> Option<bool> {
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

fn model_choice(id: &str, note: &str) -> ModelChoice {
    ModelChoice {
        id: id.into(),
        name: model_name(id),
        cost: ModelCost::Unknown,
        sees_pictures: false, // Only advertise images when the installed CLI reports them.
        note: note.into(),
    }
}

fn discover_models() -> Result<Vec<ModelChoice>> {
    let program = find_program(SPEC.program).context("Codex is not installed")?;
    let output = check_command(
        &program,
        &["debug".into(), "models".into()],
        &std::env::current_dir()?,
        Duration::from_secs(15),
        8 << 20,
    )?;
    ensure!(
        output.success,
        "this Codex CLI could not list models with `codex debug models`"
    );
    parse_models(&output.stdout)
}

fn parse_models(text: &str) -> Result<Vec<ModelChoice>> {
    // The catalog also carries long prompts. Read only picker metadata.
    #[derive(serde::Deserialize)]
    struct Catalog {
        models: Vec<Entry>,
    }
    #[derive(serde::Deserialize)]
    struct Entry {
        slug: String,
        visibility: String,
        #[serde(default)]
        input_modalities: Vec<String>,
    }
    let catalog: Catalog = serde_json::from_str(text).context("reading the Codex model list")?;
    let mut models = Vec::new();
    for entry in catalog.models {
        let id = entry.slug;
        if entry.visibility != "list"
            || id.is_empty()
            || id.starts_with('-')
            || id.chars().any(|c| c.is_control() || c.is_whitespace())
        {
            continue;
        }
        let mut choice = model_choice(
            &id,
            "Listed by the Codex CLI. Access depends on your account.",
        );
        choice.sees_pictures = entry.input_modalities.iter().any(|m| m == "image");
        models.push(choice);
    }
    ensure!(!models.is_empty(), "Codex returned no visible models");
    Ok(models)
}

fn efforts(model: Option<&str>) -> Vec<EffortChoice> {
    let mut list = levels(&["low", "medium", "high", "xhigh", "max"]);
    // ponytail: only gpt-6-astra is known to take ultra.
    if model == Some("gpt-6-astra") {
        list.push(level("ultra"));
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::AgentKind;
    use crate::agent::output_tests::argv;

    #[test]
    fn the_picked_codex_version_reaches_exec_without_substitution() {
        let models = parse_models(
            r#"{"models":[
            {"slug":"gpt-6-astra","visibility":"hide"},
            {"slug":"gpt-6.3-astra","visibility":"list","input_modalities":["text","image"]},
            {"slug":"--not-a-model","visibility":"list"}
        ]}"#,
        )
        .unwrap();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].name, "GPT 6.3 Astra");
        assert!(models[0].sees_pictures);
        let args = argv(AgentKind::Codex, Some(&models[0].id), Some("high"));
        assert!(args.windows(2).any(|a| a == ["-m", "gpt-6.3-astra"]));
        assert!(parse_models(r#"{"models":[{"slug":"hidden","visibility":"hide"}]}"#).is_err());
        assert!(parse_models("not a catalog").is_err());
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
}
