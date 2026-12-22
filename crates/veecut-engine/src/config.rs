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

/// Who may spend Higgsfield credits through VeeCut, and how many, across all workspaces.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HiggsfieldConfig {
    pub max_credits_per_job: f64,
    pub max_credits_per_day: f64,
    /// Lets an agent create paid jobs within these limits. Off, it can only quote a price: nothing
    /// proves to VeeCut that a person approved it.
    pub agents_may_spend: bool,
}

impl Default for HiggsfieldConfig {
    fn default() -> Self {
        Self {
            max_credits_per_job: 40.0,
            max_credits_per_day: 200.0,
            agents_may_spend: false,
        }
    }
}

/// How the skills catalog stays current.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SkillsConfig {
    /// Re-sync the catalog when it is older than this. 0 turns automatic syncing off.
    pub auto_sync_hours: u32,
    /// After an automatic sync, install the newest commit of installed SAFE skills. Off, VeeCut
    /// only names them: a skill's instructions steer every later agent run.
    pub auto_update: bool,
    /// Refuse to install skills not graded SAFE unless forced.
    pub safe_only: bool,
}

impl Default for SkillsConfig {
    fn default() -> Self {
        SkillsConfig {
            auto_sync_hours: 24,
            auto_update: false,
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
    /// How large Studio draws its text and controls.
    pub text_size: TextSize,
}

impl Default for StudioConfig {
    fn default() -> Self {
        StudioConfig {
            guide: true,
            text_size: TextSize::default(),
        }
    }
}

/// Studio's text size, saved as `[studio] text_size = "small" | "medium" | "large"`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TextSize {
    #[default]
    Small,
    Medium,
    Large,
}

impl TextSize {
    pub const ALL: [TextSize; 3] = [TextSize::Small, TextSize::Medium, TextSize::Large];

    /// The zoom factor Studio applies.
    pub fn zoom(self) -> f32 {
        match self {
            TextSize::Small => 1.0,
            TextSize::Medium => 1.15,
            TextSize::Large => 1.3,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            TextSize::Small => "Small",
            TextSize::Medium => "Medium",
            TextSize::Large => "Large",
        }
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

/// Loads supported provider keys from `<root>/.env` without replacing existing process values.
/// Other parsed keys warn by name only. Missing files and malformed lines are skipped.
pub fn load_dotenv(root: &Path) {
    let Ok(text) = std::fs::read_to_string(root.join(".env")) else {
        return;
    };
    for (key, value) in parse_dotenv(&text) {
        if !DOTENV_KEYS.contains(&key.as_str()) {
            eprintln!("warning: ignoring unsupported workspace .env key: {key}");
            continue;
        }
        if std::env::var_os(&key).is_none() {
            // SAFETY: called at startup before VeeCut starts threads that read the environment.
            unsafe { std::env::set_var(key, value) };
        }
    }
}

/// The provider keys `load_dotenv` reads and `save_key` writes.
const DOTENV_KEYS: [&str; 5] = [
    "GROQ_API_KEY",
    "PEXELS_API_KEY",
    "PIXABAY_API_KEY",
    "FREESOUND_API_KEY",
    "GITHUB_TOKEN",
];

/// Keys saved with `save_key` during this run. They win over the environment.
static SAVED_KEYS: std::sync::Mutex<Vec<(String, String)>> = std::sync::Mutex::new(Vec::new());

/// A provider key: one saved in this run, else the environment's (which includes `.env`).
pub fn provider_key(name: &str) -> Option<String> {
    let saved = SAVED_KEYS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.clone());
    saved
        .or_else(|| std::env::var(name).ok())
        .map(|key| key.trim().to_string())
        .filter(|key| !key.is_empty())
}

/// Text that can be a provider key: printable ASCII without spaces, quotes, `#` or `\`.
pub fn valid_key(value: &str) -> bool {
    let value = value.trim();
    !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_graphic() && !matches!(c, '"' | '\'' | '#' | '\\'))
}

/// Saves a provider key as `NAME=value` in `<root>/.env` and uses it for the rest of this run.
/// The first `NAME=` line, live or commented out, is replaced in place; other lines stay.
/// On Unix the file is readable only by its owner.
pub fn save_key(root: &Path, name: &str, value: &str) -> Result<()> {
    let value = value.trim();
    anyhow::ensure!(DOTENV_KEYS.contains(&name), "VeeCut does not store {name}");
    anyhow::ensure!(
        valid_key(value),
        "That does not look like a key. Copy it again."
    );
    let path = root.join(".env");
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).with_context(|| format!("could not read {}", path.display())),
    };
    let assigns = |line: &str, commented: bool| {
        let mut line = line.trim();
        if commented {
            let Some(rest) = line.strip_prefix('#') else {
                return false;
            };
            line = rest.trim_start();
        }
        let line = line.strip_prefix("export ").unwrap_or(line);
        line.split_once('=')
            .is_some_and(|(key, _)| key.trim() == name)
    };
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let entry = format!("{name}={value}");
    match lines
        .iter()
        .position(|line| assigns(line, false))
        .or_else(|| lines.iter().position(|line| assigns(line, true)))
    {
        Some(i) => lines[i] = entry,
        None => lines.push(entry),
    }
    let mut text = lines.join("\n");
    text.push('\n');
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        // Private before the key lands; the atomic replace keeps these mode bits.
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(&path)
            .with_context(|| format!("could not create {}", path.display()))?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    }
    crate::fsutil::write_atomic(&path, text.as_bytes())?;
    let mut saved = SAVED_KEYS.lock().unwrap_or_else(|e| e.into_inner());
    saved.retain(|(key, _)| key != name);
    saved.push((name.to_owned(), value.to_owned()));
    Ok(())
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
    fn studio_text_size_round_trips_and_old_files_keep_the_default() {
        let mut config = Config::default();
        assert_eq!(config.studio.text_size, TextSize::Small);
        config.studio.text_size = TextSize::Large;
        let text = toml::to_string_pretty(&config).unwrap();
        assert!(text.contains("text_size = \"large\""), "{text}");
        let loaded: Config = toml::from_str(&text).unwrap();
        assert_eq!(loaded.studio, config.studio);
        let old: Config = toml::from_str("[studio]\nguide = false\n").unwrap();
        assert!(!old.studio.guide);
        assert_eq!(old.studio.text_size, TextSize::Small);
    }

    #[test]
    fn skill_updates_and_agent_spending_are_off_unless_the_config_turns_them_on() {
        let fresh = Config::default();
        assert!(!fresh.skills.auto_update && !fresh.higgsfield.agents_may_spend);
        // Saved before the spending switch existed.
        let saved: Config = toml::from_str(
            "[skills]\nauto_update = true\n[higgsfield]\nmax_credits_per_job = 5.0\n",
        )
        .unwrap();
        assert!(saved.skills.auto_update && !saved.higgsfield.agents_may_spend);
        assert_eq!(saved.higgsfield.max_credits_per_job, 5.0);
        let allowed: Config = toml::from_str("[higgsfield]\nagents_may_spend = true\n").unwrap();
        assert!(allowed.higgsfield.agents_may_spend && !allowed.skills.auto_update);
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

    #[test]
    fn a_saved_key_replaces_its_template_line_and_is_used_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let env = dir.path().join(".env");
        // FREESOUND_API_KEY has no consumer, so this cannot change another test's providers.
        std::fs::write(
            &env,
            "# Keys\n# FREESOUND_API_KEY=\nGROQ_API_KEY=gsk_keep # note\n",
        )
        .unwrap();
        save_key(dir.path(), "FREESOUND_API_KEY", "  fs_123abc  ").unwrap();
        assert_eq!(
            std::fs::read_to_string(&env).unwrap(),
            "# Keys\nFREESOUND_API_KEY=fs_123abc\nGROQ_API_KEY=gsk_keep # note\n"
        );
        assert_eq!(
            provider_key("FREESOUND_API_KEY").as_deref(),
            Some("fs_123abc")
        );
        save_key(dir.path(), "FREESOUND_API_KEY", "fs_456").unwrap();
        assert_eq!(
            std::fs::read_to_string(&env).unwrap(),
            "# Keys\nFREESOUND_API_KEY=fs_456\nGROQ_API_KEY=gsk_keep # note\n"
        );
        assert_eq!(provider_key("FREESOUND_API_KEY").as_deref(), Some("fs_456"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&env).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        for bad in ["", "two words", "quote\"d", "a#b", "line\nbreak"] {
            assert!(
                save_key(dir.path(), "FREESOUND_API_KEY", bad).is_err(),
                "{bad:?}"
            );
        }
        assert!(save_key(dir.path(), "VEECUT_HOME", "x").is_err());
        let fresh = tempfile::tempdir().unwrap();
        save_key(fresh.path(), "FREESOUND_API_KEY", "fs_new").unwrap();
        assert_eq!(
            std::fs::read_to_string(fresh.path().join(".env")).unwrap(),
            "FREESOUND_API_KEY=fs_new\n"
        );
    }

    const DOTENV_PROVIDER_KEYS: &[&str] = &[
        "GROQ_API_KEY",
        "PEXELS_API_KEY",
        "PIXABAY_API_KEY",
        "FREESOUND_API_KEY",
        "GITHUB_TOKEN",
    ];
    const DOTENV_PROCESS_KEYS: &[&str] = &[
        "VEECUT_HIGGSFIELD",
        "VEECUT_HOME",
        "VEECUT_FFMPEG",
        "VEECUT_FFPROBE",
        "VEECUT_LOCAL_CPU_ONLY",
        "VEECUT_AGENT_RUN",
        "VEECUT_FUTURE_SETTING",
        "PATH",
        "PATHEXT",
        "HOME",
        "USERPROFILE",
        "APPDATA",
        "XDG_CONFIG_HOME",
        "CODEX_HOME",
        "LD_PRELOAD",
        "LD_LIBRARY_PATH",
        "DYLD_INSERT_LIBRARIES",
        "DYLD_LIBRARY_PATH",
        "NODE_OPTIONS",
        "NODE_PATH",
        "PYTHONPATH",
        "PYTHONHOME",
        "BASH_ENV",
        "ENV",
        "HIGGSFIELD_INSTALL_METHOD",
        "UNSUPPORTED_API_KEY",
        "UNSUPPORTED_TOKEN",
        "GROQ_API_KEY_EXTRA",
    ];

    fn dotenv_subprocess(case: &str) {
        let root = tempfile::tempdir().unwrap();
        let text = DOTENV_PROVIDER_KEYS
            .iter()
            .chain(DOTENV_PROCESS_KEYS)
            .map(|key| format!("{key}=workspace-value-must-stay-private\n"))
            .collect::<String>();
        std::fs::write(root.path().join(".env"), text).unwrap();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child
            .args([
                "--exact",
                "config::tests::hf_env_001_dotenv_child",
                "--nocapture",
                "--test-threads=1",
            ])
            .env_clear()
            .env("VEECUT_TEST_DOTENV_CASE", case)
            .current_dir(root.path());
        #[cfg(windows)]
        if let Some(system_root) = std::env::var_os("SystemRoot") {
            child.env("SystemRoot", system_root);
        }
        if case == "inherited" {
            for key in DOTENV_PROVIDER_KEYS {
                child.env(key, "inherited-provider-value");
            }
            child
                .env("GITHUB_TOKEN", "")
                .env("VEECUT_HIGGSFIELD", std::env::current_exe().unwrap())
                .env("VEECUT_HOME", root.path().join("trusted-spend-home"))
                .env("PATH", root.path().join("trusted-programs"));
        }
        let output = child.output().unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(!stderr.contains("workspace-value-must-stay-private"));
        assert!(!stderr.contains("inherited-provider-value"));
        let warnings: Vec<_> = stderr.lines().collect();
        assert_eq!(warnings.len(), DOTENV_PROCESS_KEYS.len(), "{stderr}");
        for key in DOTENV_PROCESS_KEYS {
            assert_eq!(
                warnings
                    .iter()
                    .filter(|line| line.ends_with(&format!(": {key}")))
                    .count(),
                1,
                "one key-only warning required for {key}: {stderr}"
            );
        }
    }

    #[test]
    fn hf_env_001_dotenv_rejects_process_controls_and_loads_provider_keys() {
        dotenv_subprocess("workspace");
    }

    #[test]
    fn hf_env_001_dotenv_preserves_inherited_overrides() {
        dotenv_subprocess("inherited");
    }

    #[test]
    fn hf_env_001_dotenv_child() {
        let Ok(case) = std::env::var("VEECUT_TEST_DOTENV_CASE") else {
            return;
        };
        let before: Vec<_> = DOTENV_PROCESS_KEYS.iter().map(std::env::var_os).collect();
        let original_home = home();
        load_dotenv(&std::env::current_dir().unwrap());
        let changed: Vec<_> = DOTENV_PROCESS_KEYS
            .iter()
            .zip(before)
            .filter(|(key, value)| std::env::var_os(key) != *value)
            .map(|(key, _)| *key)
            .collect();
        assert!(
            changed.is_empty(),
            "workspace .env set process controls: {changed:?}"
        );
        assert_eq!(home(), original_home, "workspace changed global spend home");
        for key in DOTENV_PROVIDER_KEYS {
            let expected = if case == "inherited" {
                if *key == "GITHUB_TOKEN" {
                    ""
                } else {
                    "inherited-provider-value"
                }
            } else {
                "workspace-value-must-stay-private"
            };
            assert!(
                std::env::var(key).is_ok_and(|value| value == expected),
                "provider key missing or inherited value replaced: {key}"
            );
        }
        if case == "inherited" {
            let hf = crate::generate::Higgsfield::find().expect("inherited executable kept");
            assert_eq!(
                hf.login().get_program(),
                std::env::current_exe().unwrap().canonicalize().unwrap()
            );
        } else {
            assert!(crate::generate::Higgsfield::find().is_none());
        }
    }
}
