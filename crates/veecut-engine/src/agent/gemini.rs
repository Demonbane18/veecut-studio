//! Gemini CLI: plain output, edits accepted, no extensions and only the veecut MCP server. It has
//! no sign-in check and no effort control.

use super::models::{EffortChoice, ModelChoice, ModelCost, model_name};
use super::protocol::Protocol;
use super::spec::{self, About, Probe, Spec};
use super::{PROMPT, Selection};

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
    prepare: spec::unchanged,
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

/// --skip-trust: Gemini resets the approval mode in folders it has not been told to trust.
/// ponytail: --allowed-tools is deprecated for policy files (--policy); switch before Gemini CLI 1.0 drops it.
/// Gemini has no effort setting; the effort is ignored.
fn argv(selection: &Selection) -> Vec<String> {
    let (model, _) = spec::chosen(selection);
    let mut argv: Vec<String> = Vec::new();
    let mut add = |args: &[&str]| argv.extend(args.iter().map(|arg| arg.to_string()));
    add(&[
        "gemini",
        "--skip-trust",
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
    use crate::agent::AgentKind;
    use crate::agent::output_tests::argv;

    #[test]
    fn gemini_command_takes_a_model_and_ignores_effort() {
        let base = [
            "gemini",
            "--skip-trust",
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
