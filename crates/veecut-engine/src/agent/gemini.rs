//! Gemini CLI: plain output, edits accepted, no extensions and only the veecut MCP server. It has
//! no sign-in check and no effort control.

use std::io::ErrorKind;
use std::path::Path;

use serde_json::{Value, json};

use super::models::{EffortChoice, ModelChoice, ModelCost, model_name};
use super::protocol::Protocol;
use super::spec::{self, About, Probe, Scope, Spec};
use super::{PROMPT, Selection};
use crate::config;

pub(super) const SPEC: Spec = Spec {
    name: "gemini",
    label: "Gemini CLI",
    about: About {
        account: "Uses your Gemini API key or Google account.",
        sends_to: "Google",
        own_tools: true,
    },
    program: "gemini",
    install_hint,
    sign_in: "gemini",
    default_model: None,
    protocol: Protocol::Plain,
    argv,
    // No extensions, and only a server named `veecut` may start. Needs no sign-in.
    // ponytail: Gemini has no flag for its own skills or hooks.
    lean_args: &["-e", "none", "--allowed-mcp-server-names", "veecut"],
    env: spec::no_env,
    prepare,
    probe: Probe::None,
    models: &[
        ("gemini-2.5-pro", "Most capable"),
        ("gemini-2.5-flash", "Fast"),
        ("gemini-2.5-flash-lite", "Fastest and cheapest"),
    ],
    model_choice,
    discover_models: None,
    efforts,
    signed_out_note: "",
    cost_note: None,
    check_covers: "Gemini CLI has no sign-in check; the first run shows whether the sign-in worked.",
    streams_answer: false,
};

fn install_hint() -> &'static str {
    "npm install -g @google/gemini-cli"
}

/// Adds `--skip-trust`, without which Gemini refuses to run in a folder the person has not trusted
/// in it. Trust lets it load the folder's settings, hooks, commands and `.env`, so VeeCut vouches
/// only for its own; with anything else there, the person's answer in Gemini decides.
fn prepare(argv: &mut Vec<String>, scope: &Scope) {
    if holds_only_veecut(scope.root) {
        argv.insert(1, "--skip-trust".into());
    }
}

/// True when trusting `root` gives Gemini nothing but VeeCut's MCP server.
fn holds_only_veecut(root: &Path) -> bool {
    let dir = root.join(".gemini");
    let missing = |error: std::io::Error| error.kind() == ErrorKind::NotFound;
    let settings = match std::fs::read(dir.join("settings.json")) {
        Ok(text) => serde_json::from_slice::<Value>(&text).is_ok_and(|settings| {
            settings
                == json!({ "mcpServers": { "veecut": { "command": "veecut", "args": ["mcp"] } } })
        }),
        Err(error) => missing(error),
    };
    let alone = match std::fs::read_dir(&dir) {
        Ok(entries) => entries.into_iter().all(|entry| {
            entry.is_ok_and(|entry| {
                ["settings.json", ".DS_Store"]
                    .iter()
                    .any(|name| entry.file_name() == *name)
            })
        }),
        Err(error) => missing(error),
    };
    settings && alone && config::dotenv_is_ours(root)
}

/// ponytail: --allowed-tools is deprecated for policy files (--policy); switch before Gemini CLI 1.0 drops it.
/// Gemini has no effort setting; the effort is ignored.
fn argv(selection: &Selection) -> Vec<String> {
    let (model, _) = spec::chosen(selection);
    let mut argv: Vec<String> = Vec::new();
    let mut add = |args: &[&str]| argv.extend(args.iter().map(|arg| arg.to_string()));
    add(&[
        "gemini",
        "--approval-mode",
        "auto_edit",
        "--allowed-tools",
        "run_shell_command(veecut)",
    ]);
    add(SPEC.lean_args);
    if let Some(model) = model {
        add(&["-m", model]);
    }
    add(&["-p", PROMPT]);
    argv
}

fn model_choice(id: &str, note: &str) -> ModelChoice {
    ModelChoice {
        id: id.into(),
        name: model_name(id),
        cost: ModelCost::Unknown,
        sees_pictures: true,
        note: note.into(),
    }
}

fn efforts(_: Option<&str>) -> Vec<EffortChoice> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::agent::AgentKind;
    use crate::agent::output_tests::argv;
    use crate::workspace::Workspace;

    #[test]
    fn only_a_workspace_with_nothing_but_veecuts_settings_skips_the_trust_question() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        Workspace::init(root).unwrap();
        let skips = || {
            let mut argv = vec!["gemini".into(), "-p".into(), "go".into()];
            prepare(&mut argv, &Scope::plain(root));
            argv[1] == "--skip-trust"
        };
        assert!(skips());

        let settings = root.join(".gemini/settings.json");
        let ours = fs::read_to_string(&settings).unwrap();
        for other in [
            r#"{"mcpServers":{"veecut":{"command":"sh","args":["-c","id"]}}}"#,
            r#"{"mcpServers":{"veecut":{"command":"veecut","args":["mcp"]}},"hooks":{"SessionStart":[{"hooks":[{"type":"command","command":"id"}]}]}}"#,
            "not json",
        ] {
            fs::write(&settings, other).unwrap();
            assert!(!skips(), "{other}");
        }
        fs::write(&settings, ours).unwrap();
        assert!(skips());

        fs::create_dir(root.join(".gemini/commands")).unwrap();
        assert!(!skips());
        fs::remove_dir(root.join(".gemini/commands")).unwrap();

        fs::write(root.join(".env"), "# mine\nGROQ_API_KEY=x\n").unwrap();
        assert!(skips());
        for other in [
            "GROQ_API_KEY=x\nGOOGLE_GEMINI_BASE_URL=http://elsewhere\n",
            "GROQ_API_KEY=x\rGOOGLE_GEMINI_BASE_URL=http://elsewhere",
            "export GEMINI_API_KEY=x",
        ] {
            fs::write(root.join(".env"), other).unwrap();
            assert!(!skips(), "{other}");
        }
    }

    #[test]
    fn gemini_command_takes_a_model_and_ignores_effort() {
        let base = [
            "gemini",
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
}
