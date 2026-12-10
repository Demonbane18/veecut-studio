//! Global settings in ~/.veecut/config.toml.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use std::collections::BTreeMap;

use crate::agent::{AgentKind, OPENCODE_RETIRED_MODELS, Selection, efforts};

/// VeeCut's global folder: `VEECUT_HOME`, else `~/.veecut`.
pub fn home() -> PathBuf {
    match std::env::var_os("VEECUT_HOME") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".veecut"),
    }
}

/// Settings from `config.toml` in [`home`]. Missing keys take their defaults.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub skills: SkillsConfig,
    pub agent: AgentConfig,
    pub transcribe: TranscribeConfig,
    pub studio: StudioConfig,
    pub higgsfield: HiggsfieldConfig,
}

/// Credit ceilings for jobs created by VeeCut, across all workspaces.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HiggsfieldConfig {
    pub max_credits_per_job: f64,
    pub max_credits_per_day: f64,
}

impl Default for HiggsfieldConfig {
    fn default() -> Self {
        Self {
            max_credits_per_job: 40.0,
            max_credits_per_day: 200.0,
        }
    }
}

/// How the skills catalog stays current.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SkillsConfig {
    /// Re-sync the catalog when it is older than this. 0 turns automatic syncing off.
    pub auto_sync_hours: u32,
    /// After an automatic sync, update installed SAFE skills whose upstream moved.
    pub auto_update: bool,
    /// Refuse to install skills not graded SAFE unless forced.
    pub safe_only: bool,
}

impl Default for SkillsConfig {
    fn default() -> Self {
        SkillsConfig {
            auto_sync_hours: 24,
            auto_update: true,
            safe_only: true,
        }
    }
}

/// Which coding agent runs by default, optional command overrides and the model and effort
/// each agent runs with. An override is the full command as a list; `{prompt}` is replaced with
/// the prompt, which is appended when absent. An override is used as written: it ignores
/// the selection. `acp` is the only way to run another ACP agent: its executable and literal
/// arguments, which get the prompt over ACP instead of on the command line.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentConfig {
    pub default: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opencode: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub claude: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub codex: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gemini: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub antigravity: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub omp: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub acp: Option<Vec<String>>,
    /// `[agent] fallback = ["codex", "opencode"]`: agents to try, in order, when the chosen one
    /// cannot run. Empty by default. Names VeeCut does not know are ignored (a typo must not
    /// break the config).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub fallback: Vec<String>,
    /// `[agent.selection.<name>]` tables with `model` and `effort`, keyed by [`AgentKind::name`].
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub selection: BTreeMap<String, Selection>,
}

impl Default for AgentConfig {
    fn default() -> Self {
        AgentConfig {
            default: "opencode".into(),
            opencode: None,
            claude: None,
            codex: None,
            gemini: None,
            antigravity: None,
            omp: None,
            acp: None,
            fallback: Vec::new(),
            selection: BTreeMap::new(),
        }
    }
}

impl AgentConfig {
    /// The user's command override for an agent, if any.
    pub fn command(&self, kind: AgentKind) -> Option<&[String]> {
        match kind {
            AgentKind::OpenCode => self.opencode.as_deref(),
            AgentKind::Claude => self.claude.as_deref(),
            AgentKind::Codex => self.codex.as_deref(),
            AgentKind::Gemini => self.gemini.as_deref(),
            AgentKind::Antigravity => self.antigravity.as_deref(),
            AgentKind::OhMyPi => self.omp.as_deref(),
            AgentKind::Acp => self.acp.as_deref(),
        }
    }

    /// The saved model and effort, falling back to VeeCut's default when it pins a model.
    /// A retired OpenCode model falls back to the default and drops unsupported effort.
    pub fn selection(&self, kind: AgentKind) -> Selection {
        let mut selection = self.selection.get(kind.name()).cloned().unwrap_or_default();
        if kind == AgentKind::OpenCode
            && selection
                .model
                .as_deref()
                .is_some_and(|model| OPENCODE_RETIRED_MODELS.contains(&model))
        {
            selection.model = None;
            selection.effort = selection
                .effort
                .filter(|effort| efforts(kind, None).iter().any(|choice| choice.id == effort));
        }
        if selection.model.is_none() {
            selection.model = kind.default_model().map(str::to_owned);
        }
        selection
    }

    /// The chain for a run that starts with `first`: known names in order, without `first`, no
    /// repeats.
    pub fn fallback_for(&self, first: AgentKind) -> Vec<AgentKind> {
        let mut chain = Vec::new();
        for kind in self
            .fallback
            .iter()
            .filter_map(|name| AgentKind::from_name(name))
        {
            if kind != first && !chain.contains(&kind) {
                chain.push(kind);
            }
        }
        chain
    }
}

/// Transcription defaults. `provider` is `auto`, `groq` or `local`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TranscribeConfig {
    pub provider: String,
    pub local_model: String,
}

impl Default for TranscribeConfig {
    fn default() -> Self {
        TranscribeConfig {
            provider: "auto".into(),
            local_model: "large-v3-turbo".into(),
        }
    }
}

/// Studio's own settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StudioConfig {
    /// Shows the Guide tab and its status-bar line: six steps from a recording to an exported
    /// video. "Hide the guide" turns it off.
    pub guide: bool,
}

impl Default for StudioConfig {
    fn default() -> Self {
        StudioConfig { guide: true }
    }
}

impl Config {
    pub fn path() -> PathBuf {
        home().join("config.toml")
    }

    /// Reads `config.toml`; defaults when the file does not exist.
    pub fn load() -> Result<Config> {
        let path = Self::path();
        match std::fs::read_to_string(&path) {
            Ok(text) => toml::from_str(&text).with_context(|| {
                format!(
                    "{} is not valid; fix the line named above or delete the file to reset it",
                    path.display()
                )
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }

    pub fn save(&self) -> Result<()> {
        let path = Self::path();
        std::fs::create_dir_all(home())
            .with_context(|| format!("creating {}", home().display()))?;
        crate::fsutil::write_atomic(&path, toml::to_string_pretty(self)?.as_bytes())
    }

    pub fn higgsfield_limits(&self) -> crate::generate::Limits {
        crate::generate::Limits {
            per_job: self.higgsfield.max_credits_per_job,
            per_day: self.higgsfield.max_credits_per_day,
        }
    }

    /// The default agent, OpenCode when the name is not one VeeCut knows.
    pub fn default_agent(&self) -> AgentKind {
        AgentKind::from_name(&self.agent.default).unwrap_or(AgentKind::OpenCode)
    }

    /// The model and effort `kind` runs with: the saved choice, else OpenCode's free default
    /// model, else (for the other agents) whatever their CLI picks.
    pub fn agent_selection(&self, kind: AgentKind) -> Selection {
        self.agent.selection(kind)
    }

    /// Remembers the choice for `kind` in memory; call [`Config::save`] to persist it. An
    /// empty selection returns the agent to its default.
    pub fn set_agent_selection(&mut self, kind: AgentKind, selection: Selection) {
        if selection == Selection::default() {
            self.agent.selection.remove(kind.name());
        } else {
            self.agent.selection.insert(kind.name().into(), selection);
        }
    }
}

/// Sets variables from `<root>/.env` that are not already set. Missing file is fine; lines that
/// do not parse are skipped. Never prints values.
pub fn load_dotenv(root: &Path) {
    let Ok(text) = std::fs::read_to_string(root.join(".env")) else {
        return;
    };
    for (key, value) in parse_dotenv(&text) {
        if std::env::var_os(&key).is_none() {
            // SAFETY: called at startup before VeeCut starts threads that read the environment.
            unsafe { std::env::set_var(key, value) };
        }
    }
}

/// `KEY=value` pairs from dotenv text: `#` comments, blank lines, an optional `export ` prefix,
/// single or double quotes (double quotes understand `\n`, `\"` and `\\`), and trailing
/// ` # comments` after unquoted values.
fn parse_dotenv(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line);
        let Some((key, raw)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            continue;
        }
        let raw = raw.trim();
        let value = if let Some(rest) = raw.strip_prefix('"') {
            let mut value = String::new();
            let mut chars = rest.chars();
            let mut closed = false;
            while let Some(c) = chars.next() {
                match c {
                    '"' => {
                        closed = true;
                        break;
                    }
                    '\\' => match chars.next() {
                        Some('n') => value.push('\n'),
                        Some(other) => value.push(other),
                        None => break,
                    },
                    c => value.push(c),
                }
            }
            if !closed {
                continue;
            }
            value
        } else if let Some(rest) = raw.strip_prefix('\'') {
            let Some(end) = rest.find('\'') else { continue };
            rest[..end].to_string()
        } else {
            raw.split(" #").next().unwrap_or("").trim_end().to_string()
        };
        out.push((key.to_string(), value));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::OPENCODE_DEFAULT_MODEL;

    #[test]
    fn selections_default_by_agent_and_persist_in_agent_tables() {
        let mut config = Config::default();
        assert_eq!(
            config.agent_selection(AgentKind::OpenCode),
            Selection {
                model: Some(OPENCODE_DEFAULT_MODEL.into()),
                effort: None
            }
        );
        for kind in [
            AgentKind::Claude,
            AgentKind::Codex,
            AgentKind::Gemini,
            AgentKind::OhMyPi,
            AgentKind::Acp,
        ] {
            assert_eq!(config.agent_selection(kind), Selection::default());
        }
        assert_eq!(
            config
                .agent_selection(AgentKind::Antigravity)
                .model
                .as_deref(),
            Some("gemini-4-hydrogen-medium")
        );

        let claude = Selection {
            model: Some("opus".into()),
            effort: Some("ultracode".into()),
        };
        config.set_agent_selection(AgentKind::Claude, claude.clone());
        config.set_agent_selection(
            AgentKind::OpenCode,
            Selection {
                model: None,
                effort: Some("high".into()),
            },
        );
        let text = toml::to_string_pretty(&config).unwrap();
        assert!(text.contains("[agent.selection.claude]") && text.contains("ultracode"));
        let loaded: Config = toml::from_str(&text).unwrap();
        assert_eq!(loaded, config);
        assert_eq!(loaded.agent_selection(AgentKind::Claude), claude);
        // A saved effort keeps OpenCode on its free model.
        assert_eq!(
            loaded.agent_selection(AgentKind::OpenCode),
            Selection {
                model: Some(OPENCODE_DEFAULT_MODEL.into()),
                effort: Some("high".into())
            }
        );

        config.set_agent_selection(AgentKind::Claude, Selection::default());
        assert!(!config.agent.selection.contains_key("claude"));
        // Configs written before selections existed still load, and a command override stays.
        let old: Config =
            toml::from_str("[agent]\ndefault = \"codex\"\ncodex = [\"my-codex\"]\n").unwrap();
        assert!(old.agent.selection.is_empty());
        assert_eq!(
            old.agent.command(AgentKind::Codex),
            Some(&["my-codex".to_string()][..])
        );
    }

    #[test]
    fn a_saved_retired_opencode_model_resolves_to_the_default() {
        let saved = |effort: &str| -> Config {
            toml::from_str(&format!(
                "[agent.selection.opencode]\nmodel = \"{}\"\neffort = \"{effort}\"\n",
                OPENCODE_RETIRED_MODELS[0]
            ))
            .unwrap()
        };
        // An effort the default offers survives; one only the retired model had is dropped.
        assert_eq!(
            saved("high").agent_selection(AgentKind::OpenCode),
            Selection {
                model: Some(OPENCODE_DEFAULT_MODEL.into()),
                effort: Some("high".into())
            }
        );
        assert_eq!(
            saved("max").agent_selection(AgentKind::OpenCode),
            Selection {
                model: Some(OPENCODE_DEFAULT_MODEL.into()),
                effort: None
            }
        );
        // Any other saved model is left alone.
        let other: Config = toml::from_str(
            "[agent.selection.opencode]\nmodel = \"opencode/beam-free\"\neffort = \"max\"\n",
        )
        .unwrap();
        assert_eq!(
            other.agent_selection(AgentKind::OpenCode),
            Selection {
                model: Some("opencode/beam-free".into()),
                effort: Some("max".into())
            }
        );
    }

    #[test]
    fn the_fallback_chain_round_trips_and_skips_unknown_names() {
        let mut config = Config::default();
        assert!(config.agent.fallback.is_empty());
        assert!(
            !toml::to_string_pretty(&config)
                .unwrap()
                .contains("fallback")
        );
        config.agent.fallback = ["codex", "Claude Code", "opencdoe", "codex", "opencode"]
            .map(String::from)
            .into();
        config.set_agent_selection(
            AgentKind::Claude,
            Selection {
                model: Some("opus".into()),
                effort: None,
            },
        );
        // The list is a plain value, written before the selection tables.
        let text = toml::to_string_pretty(&config).unwrap();
        let loaded: Config = toml::from_str(&text).unwrap();
        assert_eq!(loaded, config);
        assert_eq!(
            loaded.agent.fallback_for(AgentKind::Claude),
            [AgentKind::Codex, AgentKind::OpenCode]
        );
        assert_eq!(
            loaded.agent.fallback_for(AgentKind::OpenCode),
            [AgentKind::Codex, AgentKind::Claude]
        );
        // Configs written before the key existed still load, with no chain.
        let old: Config = toml::from_str("[agent]\ndefault = \"claude\"\n").unwrap();
        assert!(old.agent.fallback.is_empty());
        assert!(old.agent.fallback_for(AgentKind::Claude).is_empty());
    }

    #[test]
    fn omp_and_acp_commands_default_and_fallback_round_trip() {
        let mut config: Config = toml::from_str(
            "[agent]\ndefault = \"omp\"\nacp = [\"grok\", \"agent\", \"stdio\"]\nfallback = [\"oh-my-pi\", \"acp\", \"claude\"]\n",
        )
        .unwrap();
        assert_eq!(config.default_agent(), AgentKind::OhMyPi);
        assert_eq!(config.agent.command(AgentKind::OhMyPi), None);
        assert_eq!(
            config.agent.command(AgentKind::Acp),
            Some(&["grok".to_string(), "agent".into(), "stdio".into()][..])
        );
        assert_eq!(
            config.agent.fallback_for(AgentKind::Claude),
            [AgentKind::OhMyPi, AgentKind::Acp]
        );
        config.agent.omp = Some(vec!["my-omp".into()]);
        config.agent.default = AgentKind::Acp.name().into();
        let text = toml::to_string_pretty(&config).unwrap();
        assert!(text.contains("omp = [\"my-omp\"]") && text.contains("default = \"acp\""));
        let loaded: Config = toml::from_str(&text).unwrap();
        assert_eq!(loaded, config);
        assert_eq!(loaded.default_agent(), AgentKind::Acp);
        // Both names serialize the way config.toml spells them; the label also reads back.
        assert_eq!(
            serde_json::to_string(&AgentKind::OhMyPi).unwrap(),
            "\"omp\""
        );
        assert_eq!(serde_json::to_string(&AgentKind::Acp).unwrap(), "\"acp\"");
        assert_eq!(
            serde_json::from_str::<AgentKind>("\"oh-my-pi\"").unwrap(),
            AgentKind::OhMyPi
        );
    }

    #[test]
    fn dotenv_handles_quotes_comments_and_export() {
        let text = r#"
# a comment
GROQ_API_KEY=gsk_plain # trailing note
export GITHUB_TOKEN="ghp_x\"y\nz"
SINGLE='raw $value # kept' # note
EMPTY=
URL=https://example.com/#anchor
not a pair
BAD KEY=1
UNCLOSED="oops
"#;
        let pairs = parse_dotenv(text);
        let get = |k: &str| {
            pairs
                .iter()
                .find(|(key, _)| key == k)
                .map(|(_, v)| v.as_str())
        };
        assert_eq!(get("GROQ_API_KEY"), Some("gsk_plain"));
        assert_eq!(get("GITHUB_TOKEN"), Some("ghp_x\"y\nz"));
        assert_eq!(get("SINGLE"), Some("raw $value # kept"));
        assert_eq!(get("EMPTY"), Some(""));
        assert_eq!(get("URL"), Some("https://example.com/#anchor"));
        assert_eq!(get("BAD KEY"), None);
        assert_eq!(get("UNCLOSED"), None);
        assert_eq!(pairs.len(), 5);
    }
}
