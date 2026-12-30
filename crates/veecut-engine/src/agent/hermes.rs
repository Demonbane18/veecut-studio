//! Hermes Agent: `hermes acp`, an ACP server over stdio that hands the work to Hermes' own
//! background service. The person picks its provider and model with `hermes model`; ACP support is
//! an extra that `hermes acp --check` tests.

use std::path::Path;
use std::time::Duration;

use crate::config::Config;

use super::models::{EffortChoice, ModelChoice, ModelCost, model_name};
use super::protocol::Protocol;
use super::readiness::{AgentStatus, CheckOutput, Readiness, check_command, made_own_folder};
use super::spec::{self, About, Probe, Spec};
use super::{AgentKind, Selection};

pub(super) const SPEC: Spec = Spec {
    name: "hermes",
    label: "Hermes Agent",
    about: About {
        account: "Uses the model provider you set up in Hermes.",
        sends_to: "the provider you chose in Hermes",
        own_tools: true,
    },
    program: "hermes",
    install_hint,
    sign_in: "hermes model",
    default_model: None,
    protocol: Protocol::Acp,
    argv,
    // ponytail: no lean flags; which tools an ACP session gets is only in the person's own
    // `~/.hermes/config.yaml` (`platform_toolsets.acp`).
    lean_args: &[],
    env: spec::no_env,
    prepare: spec::unchanged,
    probe: Probe::Custom(probe),
    // `provider:model` from the person's own Hermes providers, chosen with `hermes model`.
    models: &[],
    model_choice,
    discover_models: None,
    efforts,
    signed_out_note: "",
    cost_note: None,
    check_covers: "The check runs `hermes acp --check`, which proves that Hermes can talk to VeeCut; its provider is only checked when a run starts.",
    streams_answer: true,
};

fn install_hint() -> &'static str {
    if cfg!(windows) {
        "iex (irm https://hermesagent.com/install.ps1)"
    } else {
        "curl -fsSL https://hermesagent.com/install.sh | bash"
    }
}

fn argv(_: &Selection) -> Vec<String> {
    ["hermes", "acp"].map(String::from).into()
}

/// Its ACP support is a separate part of the installation.
const ADD_ACP: &str = "Add Hermes' ACP support: cd ~/.hermes/hermes-agent && python -c \"import pm; pm.sync_venv(['acp'], explicit=True)\"";

fn probe(_: AgentKind, program: &Path, _: &Config) -> AgentStatus {
    let args = ["acp", "--check"].map(String::from);
    // Hermes is a Python program that can take some seconds to start the first time.
    let wait = Duration::from_secs(20);
    let checked =
        made_own_folder().and_then(|root| check_command(program, &args, &root, wait, 64 << 10));
    status(checked.as_ref())
}

/// `hermes acp --check` passes without any provider set up, so it never means "signed in".
fn status(output: Result<&CheckOutput, &anyhow::Error>) -> AgentStatus {
    let status = |readiness, detail: String| AgentStatus::new(AgentKind::Hermes, readiness, detail);
    let detail = match output {
        Ok(output) if output.success => {
            return status(
                Readiness::Unverified,
                "Installed and able to talk to VeeCut. Its model provider is checked when a run starts."
                    .into(),
            );
        }
        // The last line of a Python error names it.
        Ok(output) => match output.stderr.trim().lines().last() {
            Some(line) => format!("Hermes cannot talk to VeeCut yet: {line}"),
            None => "Hermes cannot talk to VeeCut yet.".into(),
        },
        Err(error) => format!("The Hermes check failed: {error:#}"),
    };
    AgentStatus {
        fix: Some(ADD_ACP.into()),
        ..status(Readiness::CheckFailed, detail)
    }
}

pub(super) fn model_choice(id: &str, note: &str) -> ModelChoice {
    ModelChoice {
        id: id.into(),
        name: model_name(id),
        cost: ModelCost::Unknown,
        sees_pictures: false,
        note: note.into(),
    }
}

pub(super) fn efforts(_: Option<&str>) -> Vec<EffortChoice> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_passing_check_is_no_sign_in_and_a_failing_one_names_the_missing_part() {
        let output = |success: bool, stderr: &str| CheckOutput {
            success,
            stdout: "Hermes ACP check OK\n".into(),
            stderr: stderr.into(),
        };
        let ok = status(Ok(&output(true, "")));
        assert_eq!(ok.readiness, Readiness::Unverified);
        assert!(ok.can_run() && ok.fix.is_none());
        let missing = status(Ok(&output(
            false,
            "Traceback (most recent call last):\n  File \"x.py\"\nModuleNotFoundError: No module named 'acp'\n",
        )));
        assert!(!missing.can_run());
        assert!(missing.detail.ends_with("No module named 'acp'"));
        assert!(missing.fix.unwrap().contains("['acp']"));
        assert!(!status(Err(&anyhow::anyhow!("timed out"))).can_run());
    }
}
