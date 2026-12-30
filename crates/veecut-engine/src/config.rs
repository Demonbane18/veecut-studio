//! Global settings in ~/.veecut/config.toml.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use std::collections::BTreeMap;

use crate::agent::{AgentKind, Selection};

/// VeeCut's global folder: `VEECUT_HOME`, else `~/.veecut`. Always absolute: an agent that gets a
/// path in it runs in another folder.
pub fn home() -> PathBuf {
    match std::env::var_os("VEECUT_HOME") {
        Some(dir) if !dir.is_empty() => std::path::absolute(&dir).unwrap_or(dir.into()),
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
    pub speak: SpeakConfig,
    pub voices: VoicesConfig,
    pub studio: StudioConfig,
    pub higgsfield: HiggsfieldConfig,
}

/// Whether VeeCut may use Higgsfield, who may spend its credits, and how many, across all
/// workspaces.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HiggsfieldConfig {
    /// The person connected it. Until then Studio neither starts its CLI nor asks it for a plan or
    /// credits.
    pub connected: bool,
    pub max_credits_per_job: f64,
    pub max_credits_per_day: f64,
    /// Lets an agent create paid jobs within these limits. Off, it can only quote a price: nothing
    /// proves to VeeCut that a person approved it.
    pub agents_may_spend: bool,
}

impl Default for HiggsfieldConfig {
    fn default() -> Self {
        Self {
            connected: false,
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

/// The agents requests go to, optional command overrides and the model and effort each agent runs
/// with. An override is the full command as a list; `{prompt}` is replaced with
/// the prompt, which is appended when absent. An override is used as written: it ignores
/// the selection. `acp` is the only way to run another ACP agent: its executable and literal
/// arguments, which get the prompt over ACP instead of on the command line.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentConfig {
    /// The agents the person connected, by [`AgentKind::name`], in the order requests try them;
    /// read it through [`AgentConfig::connected`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connected: Option<Vec<String>>,
    /// Up to VeeCut 0.5 one agent was the default and only those in `fallback` stood in for it.
    /// Both are only read, for their place in `connected`.
    #[serde(skip_serializing)]
    default: Option<String>,
    #[serde(skip_serializing)]
    fallback: Vec<String>,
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
    pub grok: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub qwen: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hermes: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub omp: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub acp: Option<Vec<String>>,
    /// `[agent] free_hand = true`: requests go out with a free hand (see
    /// [`crate::agent::Request::free_hand`]). Off by default.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub free_hand: bool,
    /// `[agent.selection.<name>]` tables with `model` and `effort`, keyed by [`AgentKind::name`].
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub selection: BTreeMap<String, Selection>,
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
            AgentKind::Grok => self.grok.as_deref(),
            AgentKind::Qwen => self.qwen.as_deref(),
            AgentKind::Hermes => self.hermes.as_deref(),
            AgentKind::OhMyPi => self.omp.as_deref(),
            AgentKind::Acp => self.acp.as_deref(),
            AgentKind::Key(_) => None,
        }
    }

    /// The agents the person connected, in the order requests try them. VeeCut checks, starts and
    /// shows only these. Names it does not know are left out, so a typo breaks nothing. A file from
    /// before `connected` was saved counts what its owner had set up: a custom command, a saved
    /// model, a fallback, or a default other than the `opencode` that VeeCut used to write by itself.
    pub fn connected(&self) -> Vec<AgentKind> {
        let named = |name: &String| AgentKind::from_name(name);
        let default = self.default.iter().filter_map(named);
        let fallback = self.fallback.iter().filter_map(named);
        let listed: Vec<AgentKind> = match &self.connected {
            Some(names) => names.iter().filter_map(named).collect(),
            None => {
                let mine = !self.fallback.is_empty();
                let default = default.clone();
                let default = default.filter(|kind| *kind != AgentKind::OpenCode || mine);
                let set_up = AgentKind::ALL.into_iter().filter(|kind| {
                    self.command(*kind).is_some() || self.selection.contains_key(kind.name())
                });
                default.chain(set_up).chain(fallback.clone()).collect()
            }
        };
        // The default went first, or without one the first in the list, and then `fallback`.
        let mut first = default.chain(listed.first().copied());
        let first = first.find(|kind| listed.contains(kind));
        let fallback = fallback.filter(|kind| listed.contains(kind));
        let mut kinds = Vec::with_capacity(listed.len());
        for kind in first.into_iter().chain(fallback).chain(listed.clone()) {
            if !kinds.contains(&kind) {
                kinds.push(kind);
            }
        }
        kinds
    }

    /// Whether requests can go to `kind` as it is set up: with `free_hand` only to an agent that
    /// can have one, which none can that runs a custom command.
    pub fn takes(&self, kind: AgentKind, free_hand: bool) -> bool {
        let custom = self
            .command(kind)
            .is_some_and(|command| !command.is_empty());
        !free_hand || (kind.free_hand() && !custom)
    }

    /// The saved model and effort, falling back to the model VeeCut pins for the agent.
    pub fn selection(&self, kind: AgentKind) -> Selection {
        let mut selection = self.selection.get(kind.name()).cloned().unwrap_or_default();
        if selection.model.is_none() {
            selection.model = kind.default_model().map(str::to_owned);
        }
        selection
    }

    /// The agents that go on, in order, when `first` cannot: every other connected one.
    pub fn fallback_for(&self, first: AgentKind) -> Vec<AgentKind> {
        let mut others = self.connected();
        others.retain(|kind| *kind != first);
        others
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

/// Voice-over defaults.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpeakConfig {
    /// `[speak] voice = "Ximena"`: the voice for every script in a language it speaks.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voice: Option<String>,
}

/// Who may use voices that cost money.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VoicesConfig {
    /// Lets an agent use the voices of a service with the person's key, which get the script and
    /// may charge for it. Off, it has the free ones: nothing proves to VeeCut that a person chose
    /// the voice an agent names.
    pub agents_may_pay: bool,
}

/// Studio's own settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StudioConfig {
    /// Opens First steps on a new draft: six steps from a recording to an exported video. "Don't
    /// show again" turns it off; the help menu keeps it.
    pub guide: bool,
    /// How large Studio draws its text and controls.
    pub text_size: TextSize,
    /// Draws every move where it ends. None follows the system's setting.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reduce_motion: Option<bool>,
    /// Actions the prompt box no longer suggests by itself, by id: "Don't suggest this".
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub not_suggested: Vec<String>,
}

impl Default for StudioConfig {
    fn default() -> Self {
        StudioConfig {
            guide: true,
            text_size: TextSize::default(),
            reduce_motion: None,
            not_suggested: Vec::new(),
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
            Ok(text) => Self::parse(&text).with_context(|| {
                format!(
                    "{} is not valid; fix the line named above or delete the file to reset it",
                    path.display()
                )
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }

    /// An older file shows who is connected only through its other settings. The list stands on
    /// its own from here on, so changing one of those does not disconnect an agent.
    fn parse(text: &str) -> Result<Config, toml::de::Error> {
        let mut config: Config = toml::from_str(text)?;
        let connected = config.agent.connected();
        if !connected.is_empty() {
            config.set_connected(&connected);
        }
        Ok(config)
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

    /// The agent that gets a request when none is named: the first connected one, with `free_hand`
    /// the first that can have it. `None` until the person connects an agent.
    pub fn first_agent(&self, free_hand: bool) -> Option<AgentKind> {
        let connected = self.agent.connected();
        let able = connected.iter();
        let able = able
            .copied()
            .find(|kind| self.agent.takes(*kind, free_hand));
        able.or(connected.first().copied())
    }

    /// Remembers in memory that the person connected `kind`; call [`Config::save`] to persist it.
    /// It comes after the others, but before those that bill every request to a key: these work
    /// only when nobody else can, unless the person puts one first.
    pub fn connect_agent(&mut self, kind: AgentKind) {
        let mut connected = self.agent.connected();
        if !connected.contains(&kind) {
            let billed = connected.iter().rev();
            let billed = billed
                .take_while(|other| other.provider().is_some())
                .count();
            let place = match kind.provider() {
                Some(_) => connected.len(),
                None => connected.len() - billed,
            };
            connected.insert(place, kind);
        }
        self.set_connected(&connected);
    }

    /// Lets requests try `kind`, a connected agent, before the others.
    pub fn put_first(&mut self, kind: AgentKind) {
        let mut connected = self.agent.connected();
        if let Some(place) = connected.iter().position(|other| *other == kind) {
            connected[..=place].rotate_right(1);
            self.set_connected(&connected);
        }
    }

    /// Forgets `kind` as a connected agent. Its sign-in, its command override and the model saved
    /// for it stay.
    pub fn disconnect_agent(&mut self, kind: AgentKind) {
        self.set_connected(&self.agent.fallback_for(kind));
    }

    fn set_connected(&mut self, kinds: &[AgentKind]) {
        self.agent.connected = Some(kinds.iter().map(|kind| kind.name().into()).collect());
        self.agent.default = None;
        self.agent.fallback.clear();
    }

    /// The model and effort `kind` runs with: the saved choice, else the model VeeCut pins, else
    /// whatever the agent's CLI picks.
    pub fn agent_selection(&self, kind: AgentKind) -> Selection {
        self.agent.selection(kind)
    }

    /// Remembers the choice for `kind` in memory; call [`Config::save`] to persist it. An
    /// empty selection returns the agent to its default. It connects nobody: without a list a saved
    /// model would count as one (see [`AgentConfig::connected`]).
    pub fn set_agent_selection(&mut self, kind: AgentKind, selection: Selection) {
        self.set_connected(&self.agent.connected());
        if selection == Selection::default() {
            self.agent.selection.remove(kind.name());
        } else {
            self.agent.selection.insert(kind.name().into(), selection);
        }
    }
}

/// Reads supported provider keys from `<root>/.env`. They stay inside VeeCut (see [`KEYS`]) and
/// give way to a value the process already has in its environment. Other parsed keys warn by
/// name only. Missing files and malformed lines are skipped.
pub fn load_dotenv(root: &Path) {
    let Ok(text) = std::fs::read_to_string(root.join(".env")) else {
        return;
    };
    for (name, value) in parse_dotenv(&text) {
        if !DOTENV_KEYS.contains(&name.as_str()) {
            eprintln!("warning: ignoring unsupported workspace .env key: {name}");
        } else if !value.trim().is_empty() {
            set_key(Key {
                name,
                value,
                saved: false,
            });
        }
    }
}

/// True when the workspace `.env` is missing or sets nothing but VeeCut's provider keys, so another
/// program that loads it takes no settings from it. Stricter than [`load_dotenv`]: a line in any
/// other form counts as a setting.
pub(crate) fn dotenv_is_ours(root: &Path) -> bool {
    let text = match std::fs::read_to_string(root.join(".env")) {
        Ok(text) => text,
        Err(error) => return error.kind() == std::io::ErrorKind::NotFound,
    };
    text.split(['\n', '\r'])
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .all(|line| {
            line.split_once('=')
                .is_some_and(|(name, _)| DOTENV_KEYS.contains(&name.trim_end()))
        })
}

/// The provider keys `load_dotenv` reads and `save_key` writes.
const DOTENV_KEYS: [&str; 7] = [
    "GROQ_API_KEY",
    "PEXELS_API_KEY",
    "PIXABAY_API_KEY",
    "FREESOUND_API_KEY",
    "GITHUB_TOKEN",
    // Not GEMINI_API_KEY: Gemini CLI reads that name from the workspace `.env` and would then bill
    // its own work to it.
    "GEMINI_VOICE_KEY",
    "ELEVENLABS_API_KEY",
];

struct Key {
    name: String,
    value: String,
    /// Saved with [`save_key`] in this run, so it wins over the environment.
    saved: bool,
}

/// The keys the person gave VeeCut, from the workspace `.env` or saved in this run. They never
/// become environment variables, so no agent or other program VeeCut starts inherits them; a
/// `veecut` command inside an agent run reads the workspace `.env` again.
static KEYS: std::sync::Mutex<Vec<Key>> = std::sync::Mutex::new(Vec::new());

fn set_key(key: Key) {
    let mut keys = KEYS.lock().unwrap_or_else(|e| e.into_inner());
    keys.retain(|other| other.name != key.name);
    keys.push(key);
}

/// A provider key: one saved in this run, else the environment's, else the workspace `.env`'s.
pub fn provider_key(name: &str) -> Option<String> {
    let given = {
        let keys = KEYS.lock().unwrap_or_else(|e| e.into_inner());
        keys.iter()
            .find(|key| key.name == name)
            .map(|key| (key.value.clone(), key.saved))
    };
    match given {
        Some((value, true)) => Some(value),
        given => std::env::var(name).ok().or(given.map(|(value, _)| value)),
    }
    .map(|key| key.trim().to_string())
    .filter(|key| !key.is_empty())
}

/// [`provider_key`], but only for a key the person gave VeeCut. One that is just in the
/// environment was set for some other program, so it is no permission to send anything.
pub fn given_key(name: &str) -> Option<String> {
    // Its own statement, so the lock is free again for `provider_key`.
    let given = KEYS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .any(|key| key.name == name);
    if given { provider_key(name) } else { None }
}

/// Text that can be a provider key: printable ASCII without spaces, quotes, `#` or `\`.
pub fn valid_key(value: &str) -> bool {
    let value = value.trim();
    !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_graphic() && !matches!(c, '"' | '\'' | '#' | '\\'))
}

/// Saves a provider key in `<root>/.env` and uses it for the rest of this run.
pub fn save_key(root: &Path, name: &str, value: &str) -> Result<()> {
    anyhow::ensure!(DOTENV_KEYS.contains(&name), "VeeCut does not store {name}");
    write_key(&root.join(".env"), name, value)?;
    set_key(Key {
        name: name.to_owned(),
        value: value.trim().to_owned(),
        saved: true,
    });
    Ok(())
}

/// The keys of the model providers agents run on, one for all workspaces. They are not in a
/// workspace's `.env`, because Gemini CLI and Qwen Code read that by themselves and would bill
/// their own work to them.
pub(crate) fn agent_keys_path() -> PathBuf {
    home().join(AGENT_KEYS)
}

const AGENT_KEYS: &str = "agent-keys.env";

/// Whether a file of this name holds keys: a workspace's `.env`, or the one for model providers. No
/// agent that VeeCut starts may read it.
pub(crate) fn names_keys(path: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    // macOS and Windows open `.ENV` as `.env`.
    let name = name.to_lowercase();
    name == ".env" || name.starts_with(".env.") || name == AGENT_KEYS
}

/// The key the person gave VeeCut for the model provider that knows it as `name`.
pub(crate) fn agent_key(name: &str) -> Option<String> {
    let text = std::fs::read_to_string(agent_keys_path()).ok()?;
    let mut keys = parse_dotenv(&text).into_iter();
    let (_, key) = keys.find(|(other, key)| other == name && !key.trim().is_empty())?;
    Some(key.trim().to_owned())
}

pub(crate) fn save_agent_key(name: &str, value: &str) -> Result<()> {
    std::fs::create_dir_all(home()).with_context(|| format!("creating {}", home().display()))?;
    write_key(&agent_keys_path(), name, value)
}

pub(crate) fn remove_agent_key(name: &str) -> Result<()> {
    drop_key(&agent_keys_path(), name)
}

/// Writes `NAME=value` into the dotenv file at `path`. The first `NAME=` line, live or commented
/// out, is replaced in place; other lines stay. On Unix the file is readable only by its owner.
fn write_key(path: &Path, name: &str, value: &str) -> Result<()> {
    let value = value.trim();
    anyhow::ensure!(
        valid_key(value),
        "That does not look like a key. Copy it again."
    );
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).with_context(|| format!("could not read {}", path.display())),
    };
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let entry = format!("{name}={value}");
    match lines
        .iter()
        .position(|line| assigns(line, name))
        .or_else(|| {
            lines.iter().position(|line| {
                line.trim()
                    .strip_prefix('#')
                    .is_some_and(|line| assigns(line, name))
            })
        }) {
        Some(i) => lines[i] = entry,
        None => lines.push(entry),
    }
    let mut text = lines.join("\n");
    text.push('\n');
    crate::fsutil::write_private(path, text.as_bytes())
}

/// Removes every live `NAME=` line from `<root>/.env` and forgets the key for this run. A key in
/// the environment is not VeeCut's to remove.
pub fn remove_key(root: &Path, name: &str) -> Result<()> {
    drop_key(&root.join(".env"), name)?;
    KEYS.lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|key| key.name != name);
    Ok(())
}

fn drop_key(path: &Path, name: &str) -> Result<()> {
    match std::fs::read_to_string(path) {
        Ok(text) => {
            let kept: String = text
                .split_inclusive('\n')
                .filter(|line| !assigns(line, name))
                .collect();
            if kept != text {
                crate::fsutil::write_private(path, kept.as_bytes())?;
            }
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e).with_context(|| format!("could not read {}", path.display())),
    }
}

/// Whether a dotenv line sets `name`.
fn assigns(line: &str, name: &str) -> bool {
    let line = line.trim();
    line.strip_prefix("export ")
        .unwrap_or(line)
        .split_once('=')
        .is_some_and(|(key, _)| key.trim() == name)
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

    #[test]
    fn requests_go_to_connected_agents_in_order_and_to_a_billed_key_last() {
        let deepseek = AgentKind::from_name("deepseek").unwrap();
        let openai = AgentKind::from_name("openai").unwrap();
        let mut config = Config::default();
        assert!(config.agent.connected().is_empty());
        assert_eq!(config.first_agent(false), None);

        // A key was first, and everybody who comes later still goes before it.
        for kind in [
            deepseek,
            AgentKind::Codex,
            openai,
            AgentKind::Hermes,
            AgentKind::Codex,
        ] {
            config.connect_agent(kind);
        }
        let text = toml::to_string_pretty(&config).unwrap();
        let mut config = Config::parse(&text).unwrap();
        assert_eq!(
            config.agent.connected(),
            [AgentKind::Codex, AgentKind::Hermes, deepseek, openai]
        );
        assert_eq!(config.first_agent(false), Some(AgentKind::Codex));
        assert_eq!(
            config.agent.fallback_for(AgentKind::Hermes),
            [AgentKind::Codex, deepseek, openai]
        );

        // Unless the person puts it first.
        config.put_first(deepseek);
        config.connect_agent(AgentKind::Claude);
        let order = [
            deepseek,
            AgentKind::Codex,
            AgentKind::Hermes,
            AgentKind::Claude,
            openai,
        ];
        assert_eq!(config.agent.connected(), order);
        config.put_first(AgentKind::Grok);
        assert_eq!(config.agent.connected(), order, "it is not connected");
        // Free hand goes to the first that can have it, which a custom command cannot.
        let free = |config: &Config| config.first_agent(true).unwrap();
        let on_a_mac = |able| {
            if cfg!(target_os = "macos") {
                able
            } else {
                deepseek
            }
        };
        assert_eq!(free(&config), on_a_mac(AgentKind::Codex));
        config.agent.codex = Some(vec!["my-codex".into()]);
        assert_eq!(free(&config), on_a_mac(AgentKind::Claude));
        config.agent.codex = None;

        // Disconnecting hands the requests to the next one.
        config.set_agent_selection(
            AgentKind::Codex,
            Selection {
                model: Some("gpt-6-astra".into()),
                effort: None,
            },
        );
        for kind in order {
            config.disconnect_agent(kind);
        }
        let text = toml::to_string_pretty(&config).unwrap();
        let none = Config::parse(&text).unwrap();
        // The model saved for Codex stays and does not count as a connection.
        assert_eq!(none.first_agent(false), None);
        assert!(none.agent.selection.contains_key("codex"));
    }

    #[test]
    fn older_configs_keep_their_order_and_only_agents_their_owner_set_up() {
        use AgentKind::*;
        let connected = |text: &str| {
            let config = Config::parse(text).unwrap();
            // The old settings end with the first save, and change nothing by it.
            let text = toml::to_string_pretty(&config).unwrap();
            assert!(!text.contains("default =") && !text.contains("fallback"));
            let saved = Config::parse(&text).unwrap().agent.connected();
            assert_eq!(saved, config.agent.connected());
            saved
        };
        // VeeCut wrote this line by itself.
        assert_eq!(connected("[agent]\ndefault = \"opencode\"\n"), []);
        assert_eq!(connected(""), []);
        // Any of these was the person's doing.
        assert_eq!(connected("[agent]\ndefault = \"claude\"\n"), [Claude]);
        assert_eq!(
            connected(
                "[agent]\ndefault = \"opencode\"\n[agent.selection.opencode]\neffort = \"high\"\n"
            ),
            [OpenCode]
        );
        assert_eq!(
            connected("[agent]\ndefault = \"opencode\"\nfallback = [\"codex\"]\n"),
            [OpenCode, Codex]
        );
        assert_eq!(
            connected(
                "[agent]\ndefault = \"claude\"\nfallback = [\"opencode\"]\n[agent.selection.codex]\nmodel = \"gpt-6-astra\"\n"
            ),
            [Claude, OpenCode, Codex]
        );
        // The default went first, then its stand-ins. One that is not connected, or not known,
        // connects nothing.
        assert_eq!(
            connected(
                "[agent]\ndefault = \"claude\"\nconnected = [\"opencode\", \"claude\", \"codex\"]\nfallback = [\"codex\", \"hermes\", \"opencdoe\"]\n"
            ),
            [Claude, Codex, OpenCode]
        );
        assert_eq!(
            connected("[agent]\ndefault = \"claude\"\nconnected = [\"omp\"]\n"),
            [OhMyPi]
        );
        // Without a default that counts, the first connected one went first.
        assert_eq!(
            connected(
                "[agent]\nconnected = [\"claude\", \"opencode\", \"codex\"]\nfallback = [\"codex\"]\n"
            ),
            [Claude, Codex, OpenCode]
        );
    }

    #[test]
    fn choosing_a_model_connects_nobody() {
        let mut config = Config::default();
        let model = Selection {
            model: Some("deepseek/deepseek-v4.1-flash".into()),
            effort: None,
        };
        config.set_agent_selection(AgentKind::OpenCode, model);
        let text = toml::to_string_pretty(&config).unwrap();
        let saved = Config::parse(&text).unwrap();
        assert!(saved.agent.selection.contains_key("opencode"));
        assert_eq!(saved.agent.connected(), []);
    }

    #[test]
    fn selections_default_by_agent_and_persist_in_agent_tables() {
        let mut config = Config::default();
        for kind in [
            AgentKind::OpenCode,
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
        // A saved effort leaves OpenCode's model to be picked when a run starts.
        assert_eq!(
            loaded.agent_selection(AgentKind::OpenCode),
            Selection {
                model: None,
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
    fn omp_and_acp_commands_round_trip() {
        let mut config: Config =
            toml::from_str("[agent]\nacp = [\"other\", \"agent\", \"stdio\"]\n").unwrap();
        assert_eq!(config.first_agent(false), Some(AgentKind::Acp));
        assert_eq!(config.agent.command(AgentKind::OhMyPi), None);
        assert_eq!(
            config.agent.command(AgentKind::Acp),
            Some(&["other".to_string(), "agent".into(), "stdio".into()][..])
        );
        config.agent.omp = Some(vec!["my-omp".into()]);
        let text = toml::to_string_pretty(&config).unwrap();
        assert!(text.contains("omp = [\"my-omp\"]"));
        let loaded: Config = toml::from_str(&text).unwrap();
        assert_eq!(loaded, config);
        // Every name is written the way config.toml spells it; the label also reads back.
        for kind in AgentKind::ALL {
            let json = serde_json::to_string(&kind).unwrap();
            assert_eq!(json, format!("\"{}\"", kind.name()));
            assert_eq!(serde_json::from_str::<AgentKind>(&json).unwrap(), kind);
        }
        assert_eq!(
            serde_json::from_str::<AgentKind>("\"oh-my-pi\"").unwrap(),
            AgentKind::OhMyPi
        );
        assert!(serde_json::from_str::<AgentKind>("\"nobody\"").is_err());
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
        assert!(given_key("FREESOUND_API_KEY").is_some());
        remove_key(dir.path(), "FREESOUND_API_KEY").unwrap();
        assert_eq!(
            std::fs::read_to_string(&env).unwrap(),
            "# Keys\nGROQ_API_KEY=gsk_keep # note\n"
        );
        assert_eq!(given_key("FREESOUND_API_KEY"), None);
        // Nothing to remove, or no file at all, is fine.
        remove_key(dir.path(), "FREESOUND_API_KEY").unwrap();
        remove_key(&dir.path().join("missing"), "FREESOUND_API_KEY").unwrap();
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
        "GEMINI_VOICE_KEY",
        "ELEVENLABS_API_KEY",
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
            let expected = match (case.as_str(), *key) {
                // Set but empty: the person switched this key off.
                ("inherited", "GITHUB_TOKEN") => None,
                ("inherited", _) => Some("inherited-provider-value"),
                _ => Some("workspace-value-must-stay-private"),
            };
            assert!(
                provider_key(key).as_deref() == expected,
                "provider key missing or inherited value replaced: {key}"
            );
            assert!(
                given_key(key).as_deref() == expected,
                "the workspace gave VeeCut this key: {key}"
            );
            // An agent or tool VeeCut starts inherits the environment, so no key may enter it.
            assert!(
                std::env::var(key).ok().as_deref() != Some("workspace-value-must-stay-private"),
                "workspace key reached the environment: {key}"
            );
        }
        // A key that is only in the environment is usable by name, but nobody gave it.
        if case == "inherited" {
            remove_key(&std::env::current_dir().unwrap(), "GROQ_API_KEY").unwrap();
            assert!(provider_key("GROQ_API_KEY").is_some());
            assert!(given_key("GROQ_API_KEY").is_none());
        }
        if case == "inherited" {
            let hf = crate::generate::Higgsfield::find().expect("inherited executable kept");
            assert_eq!(
                hf.login().get_program(),
                std::env::current_exe().unwrap().canonicalize().unwrap()
            );
        }
    }
}
