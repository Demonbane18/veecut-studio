//! The models and effort levels each agent accepts: built-in lists, plus live lists from the
//! OpenCode and Antigravity CLIs.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Result, anyhow};

use super::process::find_program;
use super::readiness::{CheckOutput, check_command};
use super::{
    ANTIGRAVITY_DEFAULT_MODEL, ANTIGRAVITY_HYDROGEN, ANTIGRAVITY_SIGN_IN, AgentKind,
    OPENCODE_DEFAULT_MODEL, ULTRACODE,
};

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

fn model_name(id: &str) -> String {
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
/// OpenCode and Antigravity lists, use [`models`].
pub fn known_models(kind: AgentKind) -> Vec<ModelChoice> {
    let list: &[(&str, &str)] = match kind {
        AgentKind::OpenCode => &[
            (
                OPENCODE_DEFAULT_MODEL,
                "Free, 1M context, reads images (default)",
            ),
            (
                "opencode/deepseek-v4.1-flash-free",
                "Free, 200k context, reads images",
            ),
            (
                "opencode/mimo-v2.6-flash-free",
                "Free, 200k context, reads images",
            ),
            (
                "opencode/nemotron-3.5-super-vl-free",
                "Free, 1M context, reads images; NVIDIA logs prompts to improve its products",
            ),
            ("opencode/beam-free", "Free, 1M context, text only"),
            (
                "opencode/flint-40b-free",
                "Free, 262k context, text only; prompts may be used for training",
            ),
            (
                "opencode/nemotron-3.5-lightning-free",
                "Free, 262k context, text only; NVIDIA logs prompts to improve its products",
            ),
            (
                "opencode/tidepool-alpha-free",
                "Free, 1M context, text only; prompts kept and used for training",
            ),
            (
                "opencode/iceman-free",
                "Free, 262k context, text only; prompts kept and used for training",
            ),
            (
                "opencode/big-pickle",
                "Free, 200k context, text only; prompts may be used for training",
            ),
        ],
        AgentKind::Claude => &[
            ("sonnet", "Balanced (claude-sonnet-5-5)"),
            ("haiku", "Fastest and cheapest (claude-haiku-5-5)"),
            ("opus", "Strongest everyday model (claude-opus-5-5)"),
            (
                "fable",
                "Most capable and most expensive (claude-fable-5-1)",
            ),
        ],
        AgentKind::Codex => &[
            ("gpt-5.6-terra", "Balanced"),
            ("gpt-5.6-luna", "Fast and efficient"),
            ("gpt-reserve", "Fast and affordable"),
            ("gpt-5.6-sol", "Workhorse"),
            ("gpt-6-astra", "Frontier"),
        ],
        AgentKind::Antigravity => {
            return ANTIGRAVITY_HYDROGEN
                .into_iter()
                .chain([
                    "gemini-4-neon-medium",
                    "gemini-4-neon-low",
                    "gemini-4-neon-high",
                    "gemini-4-neon-xhigh",
                    "gemini-4-carbon-medium",
                    "gemini-4-carbon-low",
                    "gemini-4-carbon-high",
                    "gemini-pro-orchestrator",
                    "gemini-pro-orchestrator-neon",
                    "gemini-pro-orchestrator-argon",
                ])
                .map(|id| antigravity_model(id, ""))
                .collect();
        }
        AgentKind::Gemini => &[
            ("gemini-2.5-pro", "Most capable"),
            ("gemini-2.5-flash", "Fast"),
            ("gemini-2.5-flash-lite", "Fastest and cheapest"),
        ],
    };
    list.iter()
        .map(|(id, note)| ModelChoice {
            id: (*id).into(),
            name: if kind == AgentKind::Claude {
                format!("Claude {}", model_name(id))
            } else {
                model_name(id)
            },
            cost: if kind == AgentKind::OpenCode {
                ModelCost::Free
            } else {
                ModelCost::Unknown
            },
            sees_pictures: match kind {
                AgentKind::OpenCode => note.contains("reads images"),
                AgentKind::Claude | AgentKind::Gemini => true,
                AgentKind::Codex => false, // The CLI does not report modalities for these choices.
                AgentKind::Antigravity => false, // Built separately above.
            },
            note: (*note).into(),
        })
        .collect()
}

/// Local model discovery for OpenCode and Antigravity, built-in lists for the rest. Runs the
/// CLI for up to 15 seconds, so call it off the UI thread; use [`known_models`] on error.
pub fn models(kind: AgentKind) -> Result<Vec<ModelChoice>> {
    if kind == AgentKind::Antigravity {
        let program = find_program(kind.program()).ok_or_else(|| anyhow!(kind.install_hint()))?;
        let output = check_antigravity_models(&program)?;
        if antigravity_signed_out(&output.stdout) || antigravity_signed_out(&output.stderr) {
            anyhow::bail!(ANTIGRAVITY_SIGN_IN);
        }
        let mut list: Vec<_> = parse_antigravity_models(&output.stdout)
            .map(|(id, label)| antigravity_model(id, label))
            .collect();
        if !output.success || list.is_empty() {
            anyhow::bail!("{}", antigravity_model_error(&output));
        }
        if let Some(index) = list
            .iter()
            .position(|model| model.id == ANTIGRAVITY_DEFAULT_MODEL)
        {
            list[..=index].rotate_right(1);
        }
        return Ok(list);
    }
    let mut list = known_models(kind);
    if kind == AgentKind::OpenCode {
        for choice in parse_models(&opencode_model_output()?) {
            if let Some(known) = list.iter_mut().find(|model| model.id == choice.id) {
                if choice.cost != ModelCost::Unknown {
                    known.cost = choice.cost;
                }
            } else {
                list.push(choice);
            }
        }
    }
    Ok(list)
}

fn antigravity_model(id: &str, label: &str) -> ModelChoice {
    let (cost, note) = if ANTIGRAVITY_HYDROGEN.contains(&id) {
        (ModelCost::Free, "free Google account, weekly limit")
    } else if [
        "gemini-4-neon-",
        "gemini-4-carbon-",
        "gemini-pro-orchestrator",
    ]
    .iter()
    .any(|prefix| id.starts_with(prefix))
    {
        (ModelCost::GoogleAiPro, "Google AI Pro or Ultra")
    } else {
        (ModelCost::Unknown, "")
    };
    ModelChoice {
        id: id.into(),
        name: if label.is_empty() {
            if id == "gemini-pro-orchestrator" {
                "Orchestrator (Carbon)".into()
            } else if let Some(planner) = id.strip_prefix("gemini-pro-orchestrator-") {
                format!("Orchestrator ({})", model_name(planner))
            } else {
                model_name(id)
            }
        } else {
            label.into()
        },
        sees_pictures: cost != ModelCost::Unknown,
        cost,
        note: note.into(),
    }
}

pub(super) fn parse_antigravity_models(text: &str) -> impl Iterator<Item = (&str, &str)> {
    text.lines().filter_map(|line| {
        let line = line.trim();
        let (id, column) = line.split_at(line.find(char::is_whitespace)?);
        let label = column.trim_start();
        // Padding or a tab separates columns; a single space usually starts diagnostics.
        (column.starts_with('\t') || column.len() > label.len() + 1).then_some(())?;
        (!label.is_empty()
            && id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-/".contains(&c))
            && !id.starts_with("gemini-3.8-flash"))
        .then_some((id, label))
    })
}

pub(super) fn check_antigravity_models(program: &Path) -> Result<CheckOutput> {
    let root = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    check_command(
        program,
        &["models".into()],
        &root,
        // A first launch after an agy update took over 5 s on a MacBook Air; warm runs take 1-2 s.
        Duration::from_secs(15),
        64 * 1024,
    )
}

pub(super) fn antigravity_signed_out(text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    text.contains("please sign in to view available models")
        || text.contains("authentication required")
}

pub(super) fn antigravity_model_error(output: &CheckOutput) -> String {
    let diagnostic = output.stderr.trim();
    if diagnostic.is_empty() {
        "agy models did not return a model list.".into()
    } else {
        diagnostic.chars().take(600).collect()
    }
}

fn opencode_model_output() -> Result<String> {
    let program = find_program("opencode").ok_or_else(|| {
        anyhow!(
            "OpenCode is not installed. Install it with: {}",
            AgentKind::OpenCode.install_hint()
        )
    })?;
    list_opencode_models(&program, Duration::from_secs(15))
}

pub(super) fn list_opencode_models(program: &Path, timeout: Duration) -> Result<String> {
    let root = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    // `--verbose` adds each model's JSON metadata (prices, images); parse_models reads both.
    let output = check_command(
        program,
        &["models".into(), "--verbose".into()],
        &root,
        timeout,
        8 << 20,
    )?;
    if !output.success {
        let error = output.stderr.trim();
        anyhow::bail!(
            "opencode models failed: {}",
            if error.is_empty() {
                "no diagnostic output"
            } else {
                error
            }
        );
    }
    Ok(output.stdout)
}

fn is_model_id(line: &str) -> bool {
    let Some((provider, model)) = line.split_once('/') else {
        return false;
    };
    !provider.is_empty()
        && provider
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        && !model.is_empty()
        && !model.contains(|c: char| c.is_whitespace() || "{}\"".contains(c))
}

/// OpenCode prints a `provider/model` line before each JSON object.
pub(super) fn parse_models(text: &str) -> Vec<ModelChoice> {
    fn choice(id: &str, body: &str) -> ModelChoice {
        let data: serde_json::Value = serde_json::from_str(body.trim()).unwrap_or_default();
        let local = id.split_once('/').is_some_and(|(provider, _)| {
            matches!(
                provider,
                "ollama" | "lmstudio" | "llamacpp" | "llama.cpp" | "local"
            )
        }) || data["api"]["url"].as_str().is_some_and(|url| {
            url.split_once("://").is_some_and(|(_, rest)| {
                let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
                !authority.contains('@')
                    && (authority == "[::1]"
                        || authority.starts_with("[::1]:")
                        || matches!(authority.split(':').next(), Some("localhost" | "127.0.0.1")))
            })
        });
        let cost = if local {
            ModelCost::Local
        } else {
            match (
                data["cost"]["input"].as_f64(),
                data["cost"]["output"].as_f64(),
            ) {
                (Some(0.0), Some(0.0)) => ModelCost::Free,
                (Some(input), Some(output)) if input >= 0.0 && output >= 0.0 => {
                    ModelCost::Paid { input, output }
                }
                _ => ModelCost::Unknown,
            }
        };
        ModelChoice {
            id: id.into(),
            name: data["name"]
                .as_str()
                .filter(|name| !name.is_empty())
                .map_or_else(|| model_name(id), str::to_owned),
            cost,
            sees_pictures: data["capabilities"]["input"]["image"].as_bool() == Some(true),
            note: String::new(),
        }
    }
    let mut models = Vec::new();
    let mut header = None;
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let id = line.trim();
        if is_model_id(id) {
            if let Some((previous, start)) = header.replace((id, offset + line.len())) {
                models.push(choice(previous, &text[start..offset]));
            }
        }
        offset += line.len();
    }
    if let Some((id, start)) = header {
        models.push(choice(id, &text[start..]));
    }
    models
}

/// Effort levels `kind` accepts for `model` (`None` is the agent's own pick), lowest first.
/// Empty means no effort control. Claude ends with [`ULTRACODE`], the most expensive choice.
/// Any effort can still be passed to [`run`]; this list only drives pickers.
///
/// [`run`]: super::run
pub fn efforts(kind: AgentKind, model: Option<&str>) -> Vec<EffortChoice> {
    fn level(id: &'static str) -> EffortChoice {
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
    let levels = |ids: &[&'static str]| ids.iter().copied().map(level).collect::<Vec<_>>();
    match kind {
        AgentKind::Gemini => Vec::new(),
        AgentKind::Antigravity => match model.unwrap_or(ANTIGRAVITY_DEFAULT_MODEL) {
            id if id.starts_with("gemini-pro-orchestrator") => Vec::new(),
            id if id.starts_with("gemini-4-carbon-") => levels(&["low", "medium", "high"]),
            _ => levels(&["low", "medium", "high", "xhigh"]),
        },
        AgentKind::Claude => {
            // The plan lists these levels for every Claude model; a model that rejects one makes
            // the CLI say so. Ultracode needs a model that supports xhigh.
            let mut list = levels(&["low", "medium", "high", "xhigh", "max"]);
            list.push(EffortChoice {
                id: ULTRACODE,
                note: "Most expensive: about 5x the tokens. Claude plans a workflow with its own subagents. Needs a model that supports xhigh.",
            });
            list
        }
        AgentKind::Codex => {
            let mut list = levels(&["low", "medium", "high", "xhigh", "max"]);
            // ponytail: only gpt-6-astra is known to take ultra.
            if model == Some("gpt-6-astra") {
                list.push(level("ultra"));
            }
            list
        }
        // Variants differ by model; this is what the free models report. Other OpenCode models
        // list none here, and --effort still passes any variant through.
        AgentKind::OpenCode => match model.unwrap_or(OPENCODE_DEFAULT_MODEL) {
            "opencode/hy4-flash-free" => levels(&["none", "high"]),
            "opencode/deepseek-v4.1-flash-free" => levels(&["low", "high", "max"]),
            "opencode/nemotron-3.5-super-vl-free" => {
                levels(&["none", "low", "medium", "high", "xhigh"])
            }
            "opencode/flint-40b-free" | "opencode/beam-free" => {
                levels(&["low", "medium", "high", "xhigh", "max"])
            }
            _ => Vec::new(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::OPENCODE_RETIRED_MODELS;

    #[test]
    fn antigravity_model_choices_include_live_labels_and_the_free_badge() {
        let list = parse_antigravity_models(
            "Available models:\ngemini-4-hydrogen-medium  Gemini 4 Hydrogen (Medium)\n\
             gemini-4-neon-xhigh  Gemini 4 Neon (XHigh)\n\
             gemini-3.8-flash-high  Gemini 3.8 Flash (High)\n",
        )
        .collect::<Vec<_>>();
        assert_eq!(list.len(), 2);
        let free = antigravity_model(list[0].0, list[0].1);
        assert_eq!(free.cost, ModelCost::Free);
        assert_eq!(free.note, "free Google account, weekly limit");
        assert!(free.sees_pictures);
        assert_eq!(free.name, "Gemini 4 Hydrogen (Medium)");
        assert_eq!(
            antigravity_model(list[1].0, list[1].1).cost,
            ModelCost::GoogleAiPro
        );
    }

    #[test]
    fn advertised_model_prices_require_both_rates_before_claiming_free() {
        let choices = parse_models(
            "vendor/paid\n{\"name\":\"Studio Vision\",\"cost\":{\"input\":2,\"output\":8},\"capabilities\":{\"input\":{\"image\":true}}}\n\
             vendor/nodata\n{\"cost\":{\"input\":0}}\n\
             vendor/free\n{\"cost\":{\"input\":0,\"output\":0}}\n\
             custom/llama:latest\n{\"api\":{\"url\":\"http://127.0.0.1:11434/v1\"}}\n",
        );
        assert_eq!(choices[0].name, "Studio Vision");
        assert!(choices[0].sees_pictures);
        assert_eq!(
            choices[0].cost,
            ModelCost::Paid {
                input: 2.0,
                output: 8.0
            }
        );
        assert_eq!(choices[1].cost, ModelCost::Unknown);
        assert_eq!(choices[2].cost, ModelCost::Free);
        assert_eq!(choices[3].cost, ModelCost::Local);
        assert_eq!(choices[3].id, "custom/llama:latest");
    }

    #[test]
    fn model_and_effort_lists_follow_the_agent_and_model() {
        let ids = |kind, model| -> Vec<&'static str> {
            efforts(kind, model).iter().map(|e| e.id).collect()
        };
        for kind in AgentKind::ALL {
            assert!(!known_models(kind).is_empty());
        }
        assert_eq!(
            known_models(AgentKind::OpenCode)[0].id,
            OPENCODE_DEFAULT_MODEL
        );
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
        assert_eq!(ids(AgentKind::OpenCode, None), ["none", "high"]);
        assert!(ids(AgentKind::OpenCode, Some("opencode/big-pickle")).is_empty());
        // Retired ids are no longer offered in pickers.
        for retired in OPENCODE_RETIRED_MODELS {
            assert!(
                known_models(AgentKind::OpenCode)
                    .iter()
                    .all(|m| m.id != retired)
            );
        }
    }
}
