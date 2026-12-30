//! Model providers the person connects with a key of their own, such as DeepSeek or OpenRouter.
//! VeeCut talks to no model itself: OpenCode does it, with this one provider switched on and the
//! key in the environment of that run alone. Another provider is one more row in [`PROVIDERS`].

use std::cmp::Reverse;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use serde_json::json;

use super::free_hand;
use super::models::{ModelChoice, ModelCost};
use super::opencode::{self, Listed};
use super::process::find_program;
use super::readiness::{AgentStatus, Readiness};
use super::spec::{About, Probe, Spec};
use super::{AgentKind, FailureKind, Unavailable};
use crate::config;

/// One of [`PROVIDERS`], by its place there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Provider(u8);

struct Row {
    spec: Spec,
    /// OpenCode's name for it, which its models' ids start with.
    id: &'static str,
    /// The variable OpenCode reads the key from.
    variable: &'static str,
    /// What to start on, best first, as families in OpenCode's catalogue: the newest model of the
    /// first one that is there. A model that is retired so gives way to the next by itself.
    families: &'static [&'static str],
    /// Where to get a key.
    page: &'static str,
    /// Answers only a good key, costs nothing and gets nothing else.
    check: &'static str,
    /// The header the check carries the key in.
    header: &'static str,
}

/// A provider: its short name, its label, then the rest of its [`Row`] in order.
macro_rules! provider {
    ($name:literal, $label:literal, $id:literal, $variable:literal, $families:expr, $page:literal, $check:literal, $header:literal) => {
        Row {
            spec: Spec {
                name: $name,
                label: $label,
                about: About {
                    account: concat!(
                        $label,
                        " bills your key for every request. VeeCut also goes on with it by itself, but only when none of your other agents can work."
                    ),
                    sends_to: $label,
                    own_tools: false,
                },
                sign_in: concat!("veecut connect ", $name, " --login"),
                probe: Probe::Custom(probe),
                models: &[],
                discover_models: Some(models),
                check_covers: "The check reads OpenCode's list of this provider's models. Your key was tried when you gave it; whether there is money left on it only shows when a run starts.",
                ..opencode::SPEC
            },
            id: $id,
            variable: $variable,
            families: &$families,
            page: $page,
            check: $check,
            header: $header,
        }
    };
}

pub(super) const COUNT: usize = 10;

/// Every address here was asked with a wrong key on 2026-12-30 and refused it. Families go for a
/// model that sees pictures and costs little, since it is the person's money; they can pick any.
#[rustfmt::skip]
static PROVIDERS: [Row; COUNT] = [
    provider!("deepseek", "DeepSeek", "deepseek", "DEEPSEEK_API_KEY", ["deepseek-flash", "deepseek-pro"],
        "https://platform.deepseek.com/api_keys", "https://api.deepseek.com/models", "Authorization"),
    provider!("openrouter", "OpenRouter", "openrouter", "OPENROUTER_API_KEY", ["deepseek-flash", "glm-flash"],
        "https://openrouter.ai/settings/keys", "https://openrouter.ai/api/v1/key", "Authorization"),
    provider!("openai", "OpenAI", "openai", "OPENAI_API_KEY", ["gpt-terra", "gpt-sol"],
        "https://platform.openai.com/api-keys", "https://api.openai.com/v1/models", "Authorization"),
    provider!("anthropic", "Anthropic", "anthropic", "ANTHROPIC_API_KEY", ["claude-sonnet"],
        "https://platform.claude.com/settings/keys", "https://api.anthropic.com/v1/models", "x-api-key"),
    provider!("google", "Google", "google", "GEMINI_API_KEY", ["gemini-flash", "gemini"],
        "https://aistudio.google.com/apikey", "https://generativelanguage.googleapis.com/v1beta/models", "x-goog-api-key"),
    provider!("xai", "xAI", "xai", "XAI_API_KEY", ["grok"],
        "https://console.x.ai", "https://api.x.ai/v1/models", "Authorization"),
    provider!("mistral", "Mistral", "mistral", "MISTRAL_API_KEY", ["mistral-large"],
        "https://console.mistral.ai/api-keys", "https://api.mistral.ai/v1/models", "Authorization"),
    provider!("kimi", "Kimi", "moonshotai", "MOONSHOT_API_KEY", ["kimi-flash", "kimi-pro"],
        "https://platform.kimi.ai/console/api-keys", "https://api.moonshot.ai/v1/models", "Authorization"),
    provider!("glm", "Z.ai (GLM)", "zai", "ZHIPU_API_KEY", ["glm-flash", "glm"],
        "https://z.ai/manage-apikey/apikey-list", "https://api.z.ai/api/paas/v4/models", "Authorization"),
    provider!("alibaba", "Alibaba (Qwen)", "alibaba", "DASHSCOPE_API_KEY", ["qwen-flash", "qwen-plus"],
        "https://modelstudio.console.alibabacloud.com/", "https://dashscope-intl.aliyuncs.com/compatible-mode/v1/models", "Authorization"),
];

impl Provider {
    pub(super) const fn at(place: usize) -> Self {
        assert!(place < COUNT);
        Self(place as u8)
    }

    fn row(self) -> &'static Row {
        &PROVIDERS[usize::from(self.0)]
    }

    pub(super) fn spec(self) -> &'static Spec {
        &self.row().spec
    }

    pub(super) fn id(self) -> &'static str {
        self.row().id
    }

    fn kind(self) -> AgentKind {
        AgentKind::Key(self)
    }

    /// The page where the person gets a key.
    pub fn page(self) -> &'static str {
        self.row().page
    }

    /// The person gave VeeCut a key for it. One that is only in the environment was set for some
    /// other program, so it does not count.
    pub fn has_key(self) -> bool {
        config::agent_key(self.row().variable).is_some()
    }

    /// The key as OpenCode takes it, for a run of this provider alone.
    pub(super) fn environment(self) -> Option<(&'static str, String)> {
        let variable = self.row().variable;
        config::agent_key(variable).map(|key| (variable, key))
    }

    /// Whether the provider accepts `key`; an error when it cannot be asked.
    pub fn check_key(self, key: &str) -> Result<bool> {
        let row = self.row();
        let value = match row.header {
            "Authorization" => format!("Bearer {key}"),
            _ => key.to_owned(),
        };
        let mut request = ureq::get(row.check).header(row.header, &value);
        if row.header == "x-api-key" {
            request = request.header("anthropic-version", "2023-06-01");
        }
        let reply = request
            .config()
            .http_status_as_error(false)
            // The key is for this address alone, and a redirect would take it along.
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(20)))
            .build()
            .call()
            .with_context(|| format!("could not reach {}", row.spec.label))?;
        match reply.status().as_u16() {
            200 => Ok(true),
            // Google and xAI call a wrong key a bad request; nothing else here can be one.
            400 | 401 | 403 => Ok(false),
            status => bail!("{} answered with HTTP {status}", row.spec.label),
        }
    }

    /// Whether the provider says that the saved key is not good. False when it cannot be asked.
    pub(super) fn refuses_saved_key(self) -> bool {
        let key = config::agent_key(self.row().variable);
        key.is_some_and(|key| matches!(self.check_key(&key), Ok(false)))
    }

    /// Keeps `key` on this computer for every workspace.
    pub fn save_key(self, key: &str) -> Result<()> {
        config::save_agent_key(self.row().variable, key)
    }

    pub fn forget_key(self) -> Result<()> {
        config::remove_agent_key(self.row().variable)
    }

    /// Why a run cannot start without a key.
    pub(super) fn no_key(self) -> Unavailable {
        let label = self.kind().label();
        Unavailable::new(
            self.kind(),
            FailureKind::SignedOut,
            format!(
                "{label} has no key. Run `veecut connect {}`.",
                self.kind().name()
            ),
        )
    }

    /// The model a run starts on when the person chose none. Without a key nobody is asked.
    pub(super) fn starting_model(self, program: &Path) -> Result<String> {
        if !self.has_key() {
            return Err(self.no_key().into());
        }
        let label = self.kind().label();
        let why = match self.models(program, Duration::from_secs(15)) {
            Ok((true, models)) if !models.is_empty() => return Ok(models[0].id.clone()),
            Ok(_) => format!("Pick a model for {label} first."),
            Err(error) => format!("OpenCode could not list {label}'s models: {error:#}"),
        };
        Err(Unavailable::new(self.kind(), FailureKind::ModelUnavailable, why).into())
    }

    /// Its models as OpenCode lists them: the one to start on, then the newest first. Without a
    /// model to start on, which is false then, the person has to pick one.
    fn models(self, program: &Path, timeout: Duration) -> Result<(bool, Vec<ModelChoice>)> {
        let row = self.row();
        // OpenCode lists a provider once its variable is set, and asks nobody about the key.
        let env = [
            (row.variable, "listing".to_owned()),
            (
                "OPENCODE_CONFIG_CONTENT",
                json!({ "enabled_providers": [row.id] }).to_string(),
            ),
        ];
        let listed = opencode::list(program, timeout, &env)?;
        Ok(in_order(listed, row.id, row.families))
    }
}

/// The models of the provider `id` that can use tools, in the order [`Provider::models`] gives.
/// `gpt-6.1-terra-healthcare` and `claude-opus-5-6-fast` are variants of a model that is there too:
/// they come last and are never what to start on.
fn in_order(mut listed: Vec<Listed>, id: &str, families: &[&str]) -> (bool, Vec<ModelChoice>) {
    listed.retain(|one| one.tools && one.model.id.split('/').next() == Some(id));
    let ids: Vec<String> = listed.iter().map(|one| one.model.id.clone()).collect();
    let variant = |id: &str| {
        ids.iter().any(|other| {
            id.strip_prefix(other.as_str())
                .is_some_and(|rest| rest.starts_with(['-', ':', '@']))
        })
    };
    listed.sort_by_cached_key(|one| {
        let price = match one.model.cost {
            ModelCost::Paid { input, .. } => (input * 1e6) as u64,
            _ => 0,
        };
        let id = one.model.id.as_str();
        (variant(id), Reverse(one.released.clone()), price, id.len())
    });
    let start = families.iter().find_map(|family| {
        listed
            .iter()
            .position(|one| one.family == *family && !variant(&one.model.id))
    });
    if let Some(start) = start {
        listed[..=start].rotate_right(1);
        listed[0].model.note = "Picked for you".into();
    }
    let models = listed.into_iter().map(|one| one.model).collect();
    (start.is_some(), models)
}

/// A link in the workspace to a place with keys, or to a folder around one. An agent reads the
/// workspace, some also through its links, and a workspace can come from anybody. One that is itself
/// around those places, such as the home folder, came from nobody and needs no link for that.
/// ponytail: it looks at every folder, some 100,000 files a second; keep what was seen if somebody
/// has a workspace where that takes long.
pub(super) fn link(root: &Path) -> Option<PathBuf> {
    let home = dirs::home_dir().unwrap_or_default();
    let secrets = free_hand::secrets(&home).into_iter();
    // The system knows them by their real names.
    let secrets = secrets.filter_map(|place| place.canonicalize().ok());
    let secrets: Vec<_> = secrets.collect();
    let root = root.canonicalize().ok()?;
    let around = secrets.iter().any(|secret| secret.starts_with(&root));
    if around {
        None
    } else {
        link_to(&root, &secrets)
    }
}

fn link_to(root: &Path, secrets: &[PathBuf]) -> Option<PathBuf> {
    let leads_to_keys = |link: &Path| {
        link.canonicalize().is_ok_and(|there| {
            // No agent may read a file that is called like one with keys, so that link is harmless.
            let harmless = config::names_keys(link) && there.is_file();
            let near = |secret: &PathBuf| there.starts_with(secret) || secret.starts_with(&there);
            !harmless && (config::names_keys(&there) || secrets.iter().any(near))
        })
    };
    let mut folders = vec![root.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => folders.push(path),
                Ok(kind) if kind.is_symlink() && leads_to_keys(&path) => return Some(path),
                _ => {}
            }
        }
    }
    None
}

/// Takes these keys out of the environment of a `veecut` command that an agent runs. It inherits
/// the one its agent works with, and no program it starts in turn has a use for it.
///
/// # Safety
/// No other thread may run yet.
pub unsafe fn forget_keys() {
    if super::started_by_veecut() {
        for row in &PROVIDERS {
            // SAFETY: the caller's promise.
            unsafe { std::env::remove_var(row.variable) };
        }
    }
}

fn provider(kind: AgentKind) -> Result<Provider> {
    match kind {
        AgentKind::Key(provider) => Ok(provider),
        _ => Err(anyhow!("{} takes no key", kind.label())),
    }
}

fn models(kind: AgentKind) -> Result<Vec<ModelChoice>> {
    let provider = provider(kind)?;
    let program = find_program(opencode::SPEC.program)
        .ok_or_else(|| Unavailable::not_installed(kind, opencode::SPEC.program))?;
    Ok(provider.models(&program, Duration::from_secs(15))?.1)
}

/// Whether there is a key, and the model a run would use.
fn probe(kind: AgentKind, program: &Path, config: &config::Config) -> AgentStatus {
    let Ok(provider) = provider(kind) else {
        return AgentStatus::new(kind, Readiness::CheckFailed, "It takes no key.");
    };
    if !provider.has_key() {
        return AgentStatus {
            fix: Some(format!("Run `veecut connect {}`.", kind.name())),
            ..AgentStatus::new(kind, Readiness::SignedOut, "No key saved.")
        };
    }
    let chosen = config.agent.selection(kind).model;
    // A list that cannot be read proves nothing, so it stops nobody.
    let Ok((starts, models)) = provider.models(program, Duration::from_secs(5)) else {
        return AgentStatus::new(
            kind,
            Readiness::Unverified,
            "Your key is saved; the list of models could not be read.",
        );
    };
    status(kind, chosen.as_deref(), starts, &models)
}

fn status(
    kind: AgentKind,
    chosen: Option<&str>,
    starts: bool,
    models: &[ModelChoice],
) -> AgentStatus {
    let found = match chosen {
        Some(id) => models.iter().find(|model| model.id == id),
        None => models.first().filter(|_| starts),
    };
    let label = kind.label();
    match (found, chosen) {
        (Some(model), _) => AgentStatus::new(
            kind,
            Readiness::Ready,
            format!("Runs on {}, billed to your {label} key.", model.name),
        ),
        (None, chosen) => AgentStatus {
            fix: Some("Pick a model.".into()),
            ..AgentStatus::new(
                kind,
                Readiness::NeedsModel,
                match chosen {
                    Some(id) => format!("{label} does not list the model {id}."),
                    None => format!("Choose which of {label}'s models to use."),
                },
            )
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What OpenCode 1.19.4 printed for these on 2026-12-30, without the parts nothing reads.
    const LISTED: &str = include_str!("testdata/opencode-models.txt");

    fn order(id: &str, families: &[&str]) -> (bool, Vec<String>) {
        let (starts, models) = in_order(opencode::parse(LISTED), id, families);
        (starts, models.into_iter().map(|model| model.id).collect())
    }

    #[test]
    fn a_provider_starts_on_the_newest_model_of_a_family_and_never_on_a_variant() {
        let (starts, openai) = order("openai", &["gpt-terra", "gpt-sol"]);
        assert!(starts);
        // The healthcare one is newer, and still not for everybody.
        assert_eq!(openai[0], "openai/gpt-6.1-terra");
        // What follows is newest first with the variants at the end, and nothing that cannot use
        // VeeCut's tools.
        assert_eq!(
            openai[1..],
            [
                "openai/gpt-6.3-astra",
                "openai/gpt-6.2-sol",
                "openai/gpt-6.1-terra-healthcare",
                "openai/gpt-6.3-astra-fast"
            ]
        );
        assert!(!openai.contains(&"openai/text-embedding-3-small".into()));
        let (starts, deepseek) = order("deepseek", &["deepseek-flash"]);
        assert!(starts && deepseek[0] == "deepseek/deepseek-flash");
        // A family that is gone gives way to the next one; with none left the person picks.
        assert_eq!(
            order("deepseek", &["gone", "deepseek-pro"]).1[0],
            "deepseek/deepseek-v4-pro"
        );
        assert!(!order("deepseek", &["gone"]).0);
        assert!(order("mistral", &["mistral-large"]).1.is_empty());
    }

    #[test]
    fn readiness_names_the_model_that_gets_billed_or_asks_for_one() {
        let kind = AgentKind::from_name("deepseek").unwrap();
        let (starts, models) = in_order(opencode::parse(LISTED), "deepseek", &["deepseek-flash"]);
        let ready = status(kind, None, starts, &models);
        assert_eq!(ready.readiness, Readiness::Ready);
        assert!(ready.detail.contains("billed to your DeepSeek key"));
        for (chosen, starts) in [(None, false), (Some("deepseek/gone"), true)] {
            let asks = status(kind, chosen, starts, &models);
            assert_eq!(asks.readiness, Readiness::NeedsModel);
            assert!(!asks.can_run());
        }
        let pro = status(kind, Some("deepseek/deepseek-v4-pro"), false, &models);
        assert!(pro.can_run() && pro.detail.contains("V4 Pro"), "{pro:?}");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_keys_is_found_wherever_it_is_and_whatever_it_is_called() {
        use std::os::unix::fs::symlink;
        let (workspace, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (root, home) = (workspace.path(), home.path().canonicalize().unwrap());
        let keys = home.join(".veecut/agent-keys.env");
        for folder in [".veecut", ".ssh", "Movies"] {
            std::fs::create_dir(home.join(folder)).unwrap();
        }
        for file in [&keys, &home.join(".ssh/id"), &root.join(".env")] {
            std::fs::write(file, "").unwrap();
        }
        std::fs::create_dir_all(root.join("projects/cut")).unwrap();
        let find = || link_to(root, &[home.join(".ssh"), keys.clone()]);
        // A folder of recordings elsewhere, a link that leads nowhere and a shared `.env` are fine:
        // an agent cannot read the last one by its own name either.
        symlink(home.join("Movies"), root.join("recordings")).unwrap();
        symlink(home.join("gone"), root.join("gone")).unwrap();
        symlink(&keys, root.join("projects/.env")).unwrap();
        assert_eq!(find(), None);
        for (name, target) in [
            ("notes.txt", keys.clone()),
            ("talk.srt", root.join(".env")),
            ("letter", home.join(".ssh/id")),
            ("shoot", home.join(".ssh")),
            ("home", home.clone()),
            (".env", home.join(".ssh")),
        ] {
            let planted = root.join("projects/cut").join(name);
            symlink(target, &planted).unwrap();
            assert_eq!(find().as_ref(), Some(&planted));
            std::fs::remove_file(planted).unwrap();
        }
    }

    #[test]
    fn every_provider_is_told_apart_and_asked_over_https() {
        let mut variables = std::collections::HashSet::new();
        for place in 0..COUNT {
            let row = Provider::at(place).row();
            assert!(variables.insert(row.variable), "{}", row.variable);
            assert!(row.check.starts_with("https://") && row.page.starts_with("https://"));
            assert!(!row.families.is_empty());
            // What it costs is said before anything is sent.
            assert!(row.spec.about.account.contains("bills your key"));
        }
    }
}
