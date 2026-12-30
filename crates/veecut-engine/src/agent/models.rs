//! The models and effort levels each agent accepts: built-in lists from each agent's spec, plus
//! live lists from the CLIs that report them.

use anyhow::Result;

use super::AgentKind;

/// A model an agent accepts: `id` goes after `--model`/`-m`.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelChoice {
    pub id: String,
    pub name: String,
    pub cost: ModelCost,
    pub sees_pictures: bool,
    /// One line for a picker; empty for models found only by discovery.
    pub note: String,
}

/// Advertised prices in USD per million tokens, not a prediction of the user's bill.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ModelCost {
    Free,
    Local,
    Paid { input: f64, output: f64 },
    GoogleAiPro,
    Unknown,
}

/// A readable name made from a model id, such as `GPT 5.6 Terra` for `gpt-5.6-terra`.
pub(super) fn model_name(id: &str) -> String {
    let slug = id.rsplit('/').next().unwrap_or(id);
    let slug = slug.strip_suffix("-free").unwrap_or(slug);
    let mut name = String::with_capacity(slug.len());
    for word in slug.split(['-', '_']).filter(|word| !word.is_empty()) {
        if !name.is_empty() {
            name.push(' ');
        }
        if matches!(word, "glm" | "gpt" | "mimo" | "vl") {
            name.extend(word.chars().map(|c| c.to_ascii_uppercase()));
        } else {
            let mut chars = word.chars();
            name.extend(chars.next().unwrap().to_uppercase());
            name.extend(chars);
        }
    }
    name
}

/// An effort level an agent accepts for a model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EffortChoice {
    pub id: &'static str,
    pub note: &'static str,
}

/// Models VeeCut knows for `kind`, best starting point first. Instant and offline; for live
/// lists, use [`models`].
pub fn known_models(kind: AgentKind) -> Vec<ModelChoice> {
    let spec = kind.spec();
    spec.models
        .iter()
        .map(|&(id, text)| (spec.model_choice)(id, text))
        .collect()
}

/// Whether `kind`'s own program can say which models there are, so [`models`] is worth asking.
pub fn lists_models(kind: AgentKind) -> bool {
    kind.spec().discover_models.is_some()
}

/// The models the CLI lists where [`lists_models`] says it can, built-in lists for the rest. Runs the
/// CLI for up to 15 seconds, so call it off the UI thread; use [`known_models`] on error.
pub fn models(kind: AgentKind) -> Result<Vec<ModelChoice>> {
    match kind.spec().discover_models {
        Some(discover) => discover(kind),
        None => Ok(known_models(kind)),
    }
}

/// Effort levels `kind` accepts for `model` (`None` is the agent's own pick), lowest first.
/// Empty means no effort control. Claude ends with [`ULTRACODE`], the most expensive choice.
/// Any effort can still be passed to [`run`]; this list only drives pickers.
///
/// [`ULTRACODE`]: super::ULTRACODE
/// [`run`]: super::run
pub fn efforts(kind: AgentKind, model: Option<&str>) -> Vec<EffortChoice> {
    (kind.spec().efforts)(model)
}

/// The effort level `id` with its picker note.
pub(super) fn level(id: &'static str) -> EffortChoice {
    EffortChoice {
        id,
        note: match id {
            "none" => "No extra thinking",
            "low" => "Least thinking, fastest",
            "medium" => "Balanced",
            "high" => "More thinking",
            "xhigh" => "Much more thinking",
            "max" => "Most thinking",
            "ultra" => "Even more thinking than max",
            _ => "",
        },
    }
}

/// The effort levels `ids`, in order.
pub(super) fn levels(ids: &[&'static str]) -> Vec<EffortChoice> {
    ids.iter().copied().map(level).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::ULTRACODE;

    #[test]
    fn model_and_effort_lists_follow_the_agent_and_model() {
        let ids = |kind, model| -> Vec<&'static str> {
            efforts(kind, model).iter().map(|e| e.id).collect()
        };
        for kind in AgentKind::ALL {
            // These have no built-in list; their models are the user's own, or change too often.
            let none = matches!(
                kind,
                AgentKind::Hermes
                    | AgentKind::OhMyPi
                    | AgentKind::Acp
                    | AgentKind::Grok
                    | AgentKind::Qwen
                    | AgentKind::Key(_)
            );
            assert_eq!(known_models(kind).is_empty(), none, "{kind:?}");
        }
        assert_eq!(ids(AgentKind::Gemini, None), Vec::<&str>::new());
        assert_eq!(
            ids(AgentKind::Claude, Some("opus")),
            ["low", "medium", "high", "xhigh", "max", ULTRACODE]
        );
        assert!(ids(AgentKind::Claude, Some("haiku")).contains(&ULTRACODE));
        let ultracode = efforts(AgentKind::Claude, None).pop().unwrap();
        assert!(ultracode.note.contains("Most expensive") && ultracode.note.contains("5x"));
        assert_eq!(
            ids(AgentKind::Codex, Some("gpt-5.6-sol")).last(),
            Some(&"max")
        );
        assert_eq!(
            ids(AgentKind::Codex, Some("gpt-6-astra")).last(),
            Some(&"ultra")
        );
        assert!(ids(AgentKind::OpenCode, Some("opencode/big-pickle")).is_empty());
        // Without a chosen model OpenCode gets one of its first two, so each must have the effort.
        for model in &known_models(AgentKind::OpenCode)[..2] {
            for effort in ids(AgentKind::OpenCode, None) {
                assert!(
                    ids(AgentKind::OpenCode, Some(&model.id)).contains(&effort),
                    "{} has no {effort}",
                    model.id
                );
            }
        }
    }
}
