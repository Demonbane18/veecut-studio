//! Any other agent that speaks ACP over stdio. VeeCut knows no program for it: the command comes
//! only from `[agent] acp` in config.toml, runs as written and gets the prompt over ACP. Until
//! one is set, readiness fails with the line to add. Its sign-in is that agent's own business.

use super::Selection;
use super::models::{EffortChoice, ModelChoice, ModelCost, model_name};
use super::protocol::Protocol;
use super::spec::{self, About, Probe, Spec};

pub(super) const SPEC: Spec = Spec {
    name: "acp",
    label: "Other agent (ACP)",
    about: About {
        account: "Any agent that speaks the Agent Client Protocol, with its own account.",
        sends_to: "whoever runs that agent's model",
        own_tools: true,
    },
    // No default program: an empty one means "configure a command" (see `readiness`).
    program: "",
    install_hint,
    sign_in: "",
    default_model: None,
    protocol: Protocol::Acp,
    argv,
    lean_args: &[],
    env: spec::no_env,
    prepare: spec::unchanged,
    probe: Probe::None,
    // The configured command chooses its own model and effort.
    models: &[],
    model_choice,
    discover_models: None,
    efforts,
    signed_out_note: "",
    cost_note: None,
    check_covers: "VeeCut cannot check sign-in for another ACP agent; sign in with that agent's own command, and the first run shows whether it worked.",
    streams_answer: true,
};

/// What sets the agent up: its ACP command in config.toml, as an example.
fn install_hint() -> &'static str {
    "[agent]\nacp = [\"grok\", \"agent\", \"stdio\"]"
}

/// No default command; the configured one replaces it.
fn argv(_: &Selection) -> Vec<String> {
    Vec::new()
}

fn model_choice(id: &str, note: &str) -> ModelChoice {
    ModelChoice {
        id: id.into(),
        name: model_name(id),
        cost: ModelCost::Unknown,
        sees_pictures: false,
        note: note.into(),
    }
}

fn efforts(_: Option<&str>) -> Vec<EffortChoice> {
    Vec::new()
}
