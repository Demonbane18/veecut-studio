//! Grok Build (`grok`): an ACP server over stdio. The model goes over ACP. Checked with 2.0.31 on
//! 2026-12-30, with a local stand-in for its model: no account was at hand.

use super::Selection;
use super::hermes::{efforts, model_choice};
use super::protocol::Protocol;
use super::readiness::session_models;
use super::spec::{self, About, Probe, Spec};

pub(super) const SPEC: Spec = Spec {
    name: "grok",
    label: "Grok Build",
    about: About {
        account: "Uses your Grok account. A free one has a small allowance, a paid plan more.",
        sends_to: "xAI",
        own_tools: false,
    },
    program: "grok",
    install_hint,
    sign_in: "grok login",
    default_model: None,
    protocol: Protocol::Acp,
    argv,
    // Asking is spelled out because the person's own settings can turn it off. Grok runs commands
    // that only read without asking, and its Grep searches hidden files, so with either it could
    // read any key on this computer; VeeCut's tools and Read are enough. A shared background process
    // would go on after Stop.
    lean_args: &[
        "--no-auto-update",
        "--permission-mode",
        "default",
        "--deny",
        "Read(**/.env)",
        "--deny",
        "Read(**/.env.*)",
        "--deny",
        "Read(**/agent-keys.env)",
        "--deny",
        "Bash",
        "--deny",
        "Grep",
        "--no-subagents",
        "--disable-web-search",
        "--no-memory",
        "agent",
        "--no-leader",
        "stdio",
    ],
    env: spec::no_env,
    prepare: spec::unchanged,
    probe: Probe::Session,
    models: &[],
    model_choice,
    discover_models: Some(session_models),
    efforts,
    signed_out_note: "",
    cost_note: None,
    check_covers: "The check opens a Grok session and sends no request; your allowance only shows when a run starts.",
    streams_answer: true,
};

fn install_hint() -> &'static str {
    if cfg!(windows) {
        "irm https://x.ai/cli/unified/install.ps1 | iex"
    } else {
        "curl -fsSL https://x.ai/cli/unified/install.sh | bash"
    }
}

fn argv(_: &Selection) -> Vec<String> {
    let args = ["grok"].iter().chain(SPEC.lean_args);
    args.map(|arg| (*arg).to_owned()).collect()
}
