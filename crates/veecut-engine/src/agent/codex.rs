//! Codex: `codex exec --json` in a workspace-write sandbox, without the person's config.toml and
//! with only the veecut MCP server. Its readiness check is `codex login status`.

use super::models::{EffortChoice, ModelChoice, ModelCost, level, levels, model_name};
use super::protocol::Protocol;
use super::readiness::CheckOutput;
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
    discover_models: None,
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
        sees_pictures: false, // The CLI does not report modalities for these choices.
        note: note.into(),
    }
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
