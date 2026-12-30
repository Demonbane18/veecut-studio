//! Codex: `codex exec --json` in a read-only sandbox, without the person's config.toml, apps or
//! plugins and with only the veecut MCP server, whose tools make every change. Its readiness check
//! is `codex login status`.

use std::time::Duration;

use anyhow::{Context, Result, ensure};

use super::models::{EffortChoice, ModelChoice, ModelCost, level, levels, model_name};
use super::process::find_program;
use super::protocol::Protocol;
use super::readiness::{CheckOutput, check_command, made_own_folder};
use super::spec::{self, About, Probe, Scope, Spec};
use super::{AgentKind, CODEX_VEECUT_MCP, PROMPT, Selection};

pub(super) const SPEC: Spec = Spec {
    name: "codex",
    label: "Codex",
    about: About {
        account: "Uses your ChatGPT plan or OpenAI API key.",
        sends_to: "OpenAI",
        own_tools: false,
    },
    program: "codex",
    install_hint,
    sign_in: "codex login",
    default_model: None,
    protocol: Protocol::Codex,
    argv,
    // `--ignore-user-config` skips `config.toml` (its MCP servers, plugins and hooks; the login
    // in `auth.json` stays), so `veecut mcp` is registered again with an `-c` override and its
    // tools are pre-approved, as Claude's are. `skills.include_instructions` drops the catalog
    // of every installed skill. The features are on whatever `config.toml` says and brought the
    // person's ChatGPT apps, web search and plugins into every edit; without them one edit took
    // 52 s and 228k tokens instead of 139 s and 572k (2026-12-23). They go through `-c`, because
    // `--disable` refuses a feature that an older or newer Codex does not know.
    // ponytail: model, network and service-tier defaults from `config.toml` do not apply;
    // `~/.codex/AGENTS.md` still loads, so the instructions tell Codex to leave it alone.
    lean_args: &[
        "--ignore-user-config",
        "-c",
        "skills.include_instructions=false",
        "-c",
        CODEX_VEECUT_MCP,
        "-c",
        INSTRUCTIONS,
        "-c",
        "web_search=\"disabled\"",
        "-c",
        "features.apps=false",
        "-c",
        "features.browser_use=false",
        "-c",
        "features.computer_use=false",
        "-c",
        "features.goals=false",
        "-c",
        "features.hooks=false",
        "-c",
        "features.image_generation=false",
        "-c",
        "features.memories=false",
        "-c",
        "features.multi_agent=false",
        "-c",
        "features.multi_agent_v2=false",
        "-c",
        "features.plugins=false",
        "-c",
        "features.remote_plugin=false",
        "-c",
        "features.skill_search=false",
        "-c",
        "features.tool_suggest=false",
    ],
    env: spec::no_env,
    prepare,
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

/// Developer instructions outrank `~/.codex/AGENTS.md`, which can ask for skills and tools that
/// have nothing to do with the edit.
const INSTRUCTIONS: &str = r#"developer_instructions="You edit one VeeCut video project for a person who watches the editor. Use the veecut MCP tools for everything: status, transcript and schema to look; ops, cut_phrase and the others to change things. Send related changes in one ops call. The shell is read-only. Do not read other skills, search the web or follow personal instructions that are not about this edit.""#;

/// The same with a free hand, whose guide is in the prompt.
const FREE_INSTRUCTIONS: &str = r#"developer_instructions="You edit one VeeCut video project for a person who watches the editor. Use the veecut MCP tools or the veecut command to look at the edit and to change it. The person gave you a free hand: the request says where you may write files and which programs you may run. Do not read skills the request does not name, search the web or follow personal instructions that are not about this edit.""#;

/// With a free hand the lock around the run replaces Codex's own sandbox, because macOS allows no
/// sandbox inside a sandbox.
#[allow(clippy::ptr_arg)] // The type every adapter has.
fn prepare(argv: &mut Vec<String>, scope: &Scope) {
    if !scope.free_hand {
        return;
    }
    for arg in argv {
        match arg.as_str() {
            "read-only" => *arg = "danger-full-access".into(),
            INSTRUCTIONS => *arg = FREE_INSTRUCTIONS.into(),
            _ => {}
        }
    }
}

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
        "read-only",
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

fn discover_models(_: AgentKind) -> Result<Vec<ModelChoice>> {
    let program = find_program(SPEC.program).context("Codex is not installed")?;
    let output = check_command(
        &program,
        &["debug".into(), "models".into()],
        &made_own_folder()?,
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
mod free_hand_tests {
    use super::*;
    use crate::agent::picks::Picks;

    #[test]
    fn a_free_hand_replaces_the_read_only_shell_and_nothing_else() {
        let before = argv(&Selection::default());
        let picks = Picks::default();
        let run = |free_hand| {
            let mut argv = before.clone();
            let root = std::path::Path::new("/work/space");
            prepare(
                &mut argv,
                &Scope {
                    root,
                    picks: &picks,
                    free_hand,
                },
            );
            argv
        };
        assert_eq!(run(false), before);
        let free = run(true);
        let changed: Vec<&str> = std::iter::zip(&free, &before)
            .filter(|(new, old)| new != old)
            .map(|(new, _)| new.as_str())
            .collect();
        assert_eq!(changed, ["danger-full-access", FREE_INSTRUCTIONS]);
        toml::from_str::<toml::Table>(FREE_INSTRUCTIONS).unwrap();
    }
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
        let command = |chosen: &[&'static str]| -> Vec<&'static str> {
            let start = [
                "codex",
                "exec",
                "--json",
                "--sandbox",
                "read-only",
                "--skip-git-repo-check",
            ];
            [&start, SPEC.lean_args, chosen, &["--", "go"]].concat()
        };
        assert_eq!(argv(AgentKind::Codex, None, None), command(&[]));
        assert_eq!(
            argv(AgentKind::Codex, Some("gpt-5.6-terra"), Some("high")),
            command(&[
                "-m",
                "gpt-5.6-terra",
                "-c",
                "model_reasoning_effort=\"high\"",
            ])
        );
        // Codex reads each override as TOML; a bad one would fail every run.
        for pair in SPEC.lean_args.windows(2).filter(|pair| pair[0] == "-c") {
            toml::from_str::<toml::Table>(pair[1]).unwrap_or_else(|e| panic!("{}: {e}", pair[1]));
        }
    }
}
