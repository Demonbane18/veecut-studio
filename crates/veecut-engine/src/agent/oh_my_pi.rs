//! oh-my-pi (`omp`): an ACP server over stdio. `omp acp` takes the launch flags, so the model
//! and thinking level go on the command line and the prompt goes over ACP. Its sign-in is
//! `omp login`, which has no read-only check.

use super::Selection;
use super::models::{EffortChoice, ModelChoice, ModelCost, model_name};
use super::protocol::Protocol;
use super::spec::{self, About, Probe, Spec};

pub(super) const SPEC: Spec = Spec {
    name: "omp",
    label: "oh-my-pi",
    about: About {
        account: "Uses the model providers you set up in oh-my-pi.",
        sends_to: "the provider you chose in oh-my-pi",
        own_tools: true,
    },
    program: "omp",
    install_hint,
    sign_in: "omp login",
    default_model: None,
    protocol: Protocol::Acp,
    argv,
    // ponytail: no lean flags yet. `--no-skills` would also hide the workspace's veecut skill;
    // add per-run limits once one is verified to keep workspace context.
    lean_args: &[],
    env: spec::no_env,
    prepare: spec::unchanged,
    probe: Probe::None,
    // Models are `provider/id` from the user's own omp providers; no list is built in, so the
    // picker offers the agent default and a custom id.
    models: &[],
    model_choice,
    discover_models: None,
    efforts,
    signed_out_note: "",
    cost_note: None,
    check_covers: "oh-my-pi has no sign-in check; the first run shows whether a provider is signed in.",
    streams_answer: true,
};

fn install_hint() -> &'static str {
    "bun install -g @oh-my-pi/pi-coding-agent"
}

/// `omp acp`, then `--model provider/id` and `--thinking <level>` when chosen.
fn argv(selection: &Selection) -> Vec<String> {
    let (model, effort) = spec::chosen(selection);
    let mut argv: Vec<String> = vec!["omp".into(), "acp".into()];
    if let Some(model) = model {
        argv.extend(["--model".into(), model.into()]);
    }
    if let Some(effort) = effort {
        argv.extend(["--thinking".into(), effort.into()]);
    }
    argv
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

/// omp's `--thinking` values, lowest first. `off` and `auto` always apply; the levels between
/// depend on the model.
fn efforts(_: Option<&str>) -> Vec<EffortChoice> {
    [
        ("off", "No thinking"),
        ("minimal", "Very little thinking"),
        ("low", "Little thinking, fast"),
        ("medium", "Balanced"),
        ("high", "More thinking"),
        ("xhigh", "Much more thinking"),
        ("max", "Most thinking"),
        ("auto", "omp picks the level per request"),
    ]
    .map(|(id, note)| EffortChoice { id, note })
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn omp_runs_its_acp_server_with_the_chosen_model_and_thinking() {
        let run = |model: Option<&str>, effort: Option<&str>| {
            (SPEC.argv)(&Selection {
                model: model.map(Into::into),
                effort: effort.map(Into::into),
            })
        };
        assert_eq!(run(None, None), ["omp", "acp"]);
        assert_eq!(run(Some("  "), Some("")), ["omp", "acp"]);
        assert_eq!(
            run(Some("apple/on-device"), Some("off")),
            [
                "omp",
                "acp",
                "--model",
                "apple/on-device",
                "--thinking",
                "off"
            ]
        );
        assert_eq!(
            run(None, Some("high")),
            ["omp", "acp", "--thinking", "high"]
        );
        let ids: Vec<_> = efforts(None).iter().map(|effort| effort.id).collect();
        assert_eq!(
            ids,
            [
                "off", "minimal", "low", "medium", "high", "xhigh", "max", "auto"
            ]
        );
    }
}
