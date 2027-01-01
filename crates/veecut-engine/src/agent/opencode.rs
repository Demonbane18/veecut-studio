//! OpenCode 1.x and 2.x, both through `opencode acp`: the one command that means the same in
//! either, starts a private server for the run and takes the model and effort over ACP. Unless
//! the person chose a model it runs on a free one that keeps their text private. It also runs the
//! providers of [`super::keys`], each with the person's own key.

use std::ffi::OsString;
use std::path::Path;
use std::time::Duration;

use anyhow::{Result, anyhow};
use serde_json::json;

use crate::config::{self, Config};

use super::models::{EffortChoice, ModelChoice, ModelCost, known_models, levels, model_name};
use super::process::find_program;
use super::protocol::{Protocol, acp::Setup};
use super::readiness::{AgentStatus, Readiness, check_command_with, made_own_folder, own_folder};
use super::spec::{self, About, Probe, Scope, Spec};
use super::{AgentKind, Selection};

/// The free models VeeCut may pick by itself, best first. OpenCode says their providers keep no
/// prompts and do not train on them (https://opencode.ai/docs/console/models, read 2026-12-30). It
/// says the opposite, or nothing, of its other free models, so those are only ever the person's
/// choice.
const FREE: [&str; 2] = [
    "opencode/hy4-flash-free",
    "opencode/deepseek-v4.1-flash-free",
];

pub(super) const SPEC: Spec = Spec {
    name: "opencode",
    label: "OpenCode",
    about: About {
        account: "Free models, no account needed. Other models use your OpenCode sign-in.",
        sends_to: "OpenCode and the company behind the model",
        own_tools: false,
    },
    program: "opencode",
    install_hint,
    sign_in: "opencode auth login",
    default_model: None,
    protocol: Protocol::Acp,
    argv,
    // Both versions read their lean settings from `env`; their flags for them differ.
    lean_args: &[],
    env,
    prepare: spec::unchanged,
    probe: Probe::Custom(probe),
    models: &[
        (
            FREE[0],
            "Free and private, 1M context, reads images; picked for you",
        ),
        (
            FREE[1],
            "Free and private, 200k context, reads images; picked for you when Hy4 is gone",
        ),
        (
            "opencode/mimo-v2.6-flash-free",
            "Free, 200k context, reads images",
        ),
        (
            "opencode/muse-ember-1.1-free",
            "Free, 1M context, reads images; prompts kept for 30 days",
        ),
        (
            "opencode/nemotron-3.5-super-vl-free",
            "Free, 1M context, reads images; NVIDIA logs prompts to improve its products",
        ),
        (
            "opencode/nemotron-3.5-lightning-free",
            "Free, 262k context, text only; NVIDIA logs prompts to improve its products",
        ),
        (
            "opencode/flint-v1.1-free",
            "Free, 262k context, text only; prompts may be used for training",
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
    model_choice,
    discover_models: Some(discover_models),
    efforts,
    signed_out_note: "",
    cost_note: None,
    check_covers: "The check reads OpenCode's model list; a used-up free allowance only shows when a run starts.",
    streams_answer: true,
};

fn install_hint() -> &'static str {
    if cfg!(windows) {
        "npm install -g opencode-ai"
    } else {
        "curl -fsSL https://opencode.ai/install | bash"
    }
}

fn argv(_: &Selection) -> Vec<String> {
    ["opencode", "acp"].map(String::from).into()
}

/// The chosen model and effort. Without a model it is [`FREE`], or for a provider with a key the
/// one of its models to start on, which `program` lists. Only a `saved` model may give way: one
/// that was named for this run is the one it has to be.
pub(super) fn setup(
    kind: AgentKind,
    selection: &Selection,
    saved: bool,
    program: &Path,
) -> Result<Setup> {
    let (model, effort) = spec::chosen(selection);
    let mut setup = Setup {
        model: model.map(str::to_owned),
        effort: effort.map(str::to_owned),
        ..Setup::default()
    };
    if let AgentKind::Key(provider) = kind {
        if setup.model.is_none() {
            setup.model = Some(provider.starting_model(program)?);
        }
    } else {
        setup.free = &FREE;
        setup.gives_way = saved && model.is_some_and(comes_and_goes);
    }
    Ok(setup)
}

/// Whether `id` is one of OpenCode's own free models. They are offered for a while and then gone,
/// so a saved one that is no longer there gives way to [`FREE`]: that costs nothing either and
/// keeps nothing. Any other model the person chose never gives way.
pub(super) fn comes_and_goes(id: &str) -> bool {
    (id.starts_with("opencode/") && id.ends_with("-free"))
        || SPEC.models.iter().any(|(known, _)| *known == id)
}

/// What an OpenCode run reads and may do, in settings 1.x and 2.x share.
///
/// Its permission rules let it use VeeCut's tools and read the workspace, `.env` aside; its `grep`
/// would show that too, whatever the rules for reading say. Anything else is refused without a
/// question: without rules OpenCode allows every command, so words in a recording or a downloaded
/// skill could run one. It gets no shell at all, not even for `veecut`: rules for single commands
/// depend on how OpenCode reads a line, and VeeCut's tools check what they are given. In 2.x the
/// rules also switch off its scripting tool, which puts VeeCut's tools straight in its list. The last
/// rule that fits counts.
///
/// OpenCode reads skills from `~/.agents/skills` and `~/.claude/skills` (472 on the owner's
/// machine) plus `.agents/skills` and `.claude/skills` in the project.
/// `OPENCODE_DISABLE_EXTERNAL_SKILLS` turns all of those off, project folders included, so the
/// workspace's own skills are added back through the inline config's `skills.paths`;
/// `OPENCODE_DISABLE_CLAUDE_CODE` also drops `~/.claude/CLAUDE.md`. [`apart`] keeps every other
/// setting out, the workspace's and the person's; VeeCut's own server comes over ACP. Errors go to
/// stderr, where the run catches a used-up free allowance that 1.x reports nowhere else.
///
/// Of the workspace's skills it finds only VeeCut's own and the ones picked for the run. With a free
/// hand it may also write files and run any command, and its config folder is one that no other run
/// reads.
///
/// The rules stand twice: for everything, and last for the one agent of OpenCode's that a run uses.
/// What the person set for their own agents counts after the rules for everything, and its name is
/// VeeCut's, so they have set nothing for it.
///
/// A provider with a key is the only one switched on in its run, so nothing goes to another one,
/// and its key is in the environment of no other agent.
fn env(kind: AgentKind, scope: &Scope) -> Vec<(&'static str, String)> {
    let root = scope.root;
    let skill = |name: &str| {
        let dir = root.join(".agents/skills").join(name);
        dir.to_string_lossy().into_owned()
    };
    let picked = scope.picks.seen().map(|name| skill(name));
    let skills: Vec<String> = std::iter::once(skill("veecut")).chain(picked).collect();
    let mut rules = json!({
        "skills": { "paths": skills },
        "permission": {
            "*": "deny",
            "read": { "*": "allow" },
            "glob": "allow",
            "list": "allow",
            "skill": "allow",
            "todoread": "allow",
            "todowrite": "allow",
            "veecut_*": "allow",
            "bash": "deny"
        }
    });
    // The rules know only exact letters, and macOS and Windows open `.ENV` as `.env`.
    for upper in 0..8 {
        let letters = "env"
            .char_indices()
            .map(|(at, letter)| match upper >> at & 1 {
                1 => letter.to_ascii_uppercase(),
                _ => letter,
            });
        let name: String = letters.collect();
        rules["permission"]["read"][format!("*.{name}")] = "deny".into();
        rules["permission"]["read"][format!("*.{name}.*")] = "deny".into();
    }
    let own_config = if scope.free_hand {
        rules["permission"]["bash"] = "allow".into();
        rules["permission"]["edit"] = "allow".into();
        config::home().join("free-hand/opencode")
    } else {
        own_folder()
    };
    let key = match kind {
        AgentKind::Key(provider) => {
            rules["enabled_providers"] = json!([provider.id()]);
            provider.environment()
        }
        _ => None,
    };
    rules["default_agent"] = AGENT.into();
    rules["agent"] = json!({ AGENT: { "mode": "primary", "permission": rules["permission"] } });
    let mut env = vec![
        ("OPENCODE_DISABLE_CLAUDE_CODE", "1".into()),
        ("OPENCODE_DISABLE_EXTERNAL_SKILLS", "1".into()),
        ("OPENCODE_PRINT_LOGS", "1".into()),
        ("OPENCODE_LOG_LEVEL", "ERROR".into()),
        ("OPENCODE_CONFIG_CONTENT", rules.to_string()),
    ];
    env.extend(apart(&own_config));
    env.extend(key);
    env
}

/// Keeps out settings that can start programs or send the requests somewhere else, with the key in
/// them. `OPENCODE_DISABLE_PROJECT_CONFIG` skips the workspace's own `opencode.json` and
/// `.opencode`, whose MCP servers and plugins would start with a workspace that came from someone
/// else, and [`PURE`] external plugins. `settings` takes the place of the person's two folders
/// (`$XDG_CONFIG_HOME/opencode` and `~/.opencode`: plugins, tools, MCP servers, providers, agents,
/// AGENTS.md) and for the same reason is never in the workspace. OpenCode has no other way to leave
/// out the second one than the variable its own tests use; a version without it still has the rules
/// of [`env`]. [`left_out`] is the rest. The data folder, where the sign-in lives, is untouched.
/// ponytail: custom providers defined only in the person's global config are not seen.
fn apart(settings: &Path) -> [(&'static str, String); 4] {
    let settings = settings.to_string_lossy().into_owned();
    [
        ("OPENCODE_DISABLE_PROJECT_CONFIG", "1".into()),
        (PURE, "1".into()),
        ("OPENCODE_TEST_HOME", settings.clone()),
        ("XDG_CONFIG_HOME", settings),
    ]
}

/// What OpenCode calls the agent of a run.
const AGENT: &str = "veecut";
const PURE: &str = "OPENCODE_PURE";

/// The variables around VeeCut that OpenCode does not get when it starts with `env`: all of its own
/// but those of the sign-in, the password of its local server, the data and the program. Many name
/// more settings, which count beside or above the rules, and every version brings new ones. Empty for
/// another agent and for a command the person wrote.
pub(super) fn left_out(env: &[(&'static str, String)]) -> Vec<OsString> {
    if !env.iter().any(|(name, _)| *name == PURE) {
        return Vec::new();
    }
    std::env::vars_os()
        .map(|(name, _)| name)
        .filter(|name| is_setting(&name.to_string_lossy()))
        .collect()
}

fn is_setting(name: &str) -> bool {
    const KEPT: [&str; 7] = [
        "OPENCODE_API_KEY",
        "OPENCODE_AUTH_CONTENT",
        "OPENCODE_BIN_PATH",
        "OPENCODE_CONSOLE_TOKEN",
        "OPENCODE_DB",
        "OPENCODE_SERVER_PASSWORD",
        "OPENCODE_SERVER_USERNAME",
    ];
    // Windows does not tell capitals from small letters here.
    let name = name.to_ascii_uppercase();
    name.starts_with("OPENCODE_") && !KEPT.contains(&name.as_str())
}

/// Whether the model a run would use is on offer.
fn probe(_: AgentKind, program: &Path, config: &Config) -> AgentStatus {
    let chosen = config.agent.selection(AgentKind::OpenCode).model;
    let listed = list_models(program, Duration::from_secs(5)).unwrap_or_default();
    status(chosen.as_deref(), &listed)
}

/// OpenCode needs no sign-in for its free models, so the one useful check is that the model a run
/// would use is offered. `listed` is empty when the list could not be read, which proves nothing.
fn status(chosen: Option<&str>, listed: &[ModelChoice]) -> AgentStatus {
    let status =
        |readiness, detail: String| AgentStatus::new(AgentKind::OpenCode, readiness, detail);
    if listed.is_empty() {
        return status(
            Readiness::Unverified,
            "Installed; its model list could not be read.".into(),
        );
    }
    let offered = |id: &str| listed.iter().find(|model| model.id == id);
    if let Some(model) = chosen.and_then(offered) {
        return status(Readiness::Ready, format!("Runs on {}.", model.name));
    }
    let (found, missing) = match chosen {
        Some(id) if !comes_and_goes(id) => {
            (None, format!("OpenCode does not list the model {id}."))
        }
        _ => (
            FREE.iter().find_map(|id| offered(id)),
            "OpenCode lists no free model that keeps your text private.".into(),
        ),
    };
    match found {
        Some(model) => {
            let gone = chosen.map_or(String::new(), |id| {
                format!("{} is no longer free there. ", model_name(id))
            });
            status(
                Readiness::Ready,
                format!(
                    "{gone}Runs on {}, free and without an account.",
                    model.name.trim_end_matches(" Free")
                ),
            )
        }
        // Its list is a saved copy that can be weeks old on a slow connection.
        None => AgentStatus {
            fix: Some("Pick a model, or run `opencode models --refresh` and check again.".into()),
            ..status(Readiness::NeedsModel, missing)
        },
    }
}

fn model_choice(id: &str, note: &str) -> ModelChoice {
    ModelChoice {
        id: id.into(),
        name: model_name(id),
        cost: ModelCost::Free,
        sees_pictures: note.contains("reads images"),
        note: note.into(),
    }
}

/// The models OpenCode offers now: the built-in ones first, in their order and with their notes,
/// then the rest. A built-in model it no longer lists is left out.
fn discover_models(_: AgentKind) -> Result<Vec<ModelChoice>> {
    let program = find_program(SPEC.program).ok_or_else(|| {
        anyhow!(
            "OpenCode is not installed. Install it with: {}",
            install_hint()
        )
    })?;
    let mut listed = list_models(&program, Duration::from_secs(15))?;
    let mut models = Vec::with_capacity(listed.len());
    for known in known_models(AgentKind::OpenCode) {
        if let Some(at) = listed.iter().position(|model| model.id == known.id) {
            let live = listed.remove(at);
            models.push(ModelChoice {
                cost: live.cost,
                ..known
            });
        }
    }
    models.append(&mut listed);
    Ok(models)
}

fn list_models(program: &Path, timeout: Duration) -> Result<Vec<ModelChoice>> {
    let listed = list(program, timeout, &[])?;
    Ok(listed.into_iter().map(|one| one.model).collect())
}

/// `opencode models` with `env` added, and each model's JSON details where the version can add
/// them.
pub(super) fn list(
    program: &Path,
    timeout: Duration,
    env: &[(&'static str, String)],
) -> Result<Vec<Listed>> {
    let root = made_own_folder()?;
    let env = [&apart(&root), env].concat();
    let run = |args: &[&str]| {
        let args: Vec<String> = args.iter().map(|arg| (*arg).into()).collect();
        check_command_with(program, &args, &root, &env, timeout, 8 << 20)
    };
    let mut output = run(&["models", "--verbose"])?;
    if !output.success {
        // OpenCode 2 lists ids only and refuses the flag.
        output = run(&["models"])?;
    }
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
    Ok(parse(&output.stdout))
}

/// A model as OpenCode lists it, with what [`super::keys`] orders them by. The last three are empty
/// or true where a version lists ids only.
pub(super) struct Listed {
    pub(super) model: ModelChoice,
    pub(super) family: String,
    /// The day it came out, as `2026-12-14`.
    pub(super) released: String,
    /// It can use tools, without which it can change nothing.
    pub(super) tools: bool,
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

/// OpenCode prints a `provider/model` line for each model, before its JSON object when asked for
/// one.
pub(super) fn parse(text: &str) -> Vec<Listed> {
    fn choice(id: &str, body: &str) -> Listed {
        let data: serde_json::Value = serde_json::from_str(body.trim()).unwrap_or_default();
        let provider = id.split_once('/').map_or("", |(provider, _)| provider);
        let local = matches!(
            provider,
            "ollama" | "lmstudio" | "llamacpp" | "llama.cpp" | "local"
        ) || data["api"]["url"].as_str().is_some_and(|url| {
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
                // Without prices, the name of OpenCode's own free models still says it.
                _ if data.is_null() && provider == "opencode" && id.ends_with("-free") => {
                    ModelCost::Free
                }
                _ => ModelCost::Unknown,
            }
        };
        let text = |key: &str| data[key].as_str().unwrap_or_default().to_owned();
        let name = text("name");
        Listed {
            family: text("family"),
            released: text("release_date"),
            tools: data["capabilities"]["toolcall"] != false,
            model: ModelChoice {
                id: id.into(),
                name: if name.is_empty() {
                    model_name(id)
                } else {
                    name
                },
                cost,
                sees_pictures: data["capabilities"]["input"]["image"] == true,
                note: String::new(),
            },
        }
    }
    let mut models = Vec::new();
    let mut header = None;
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let id = line.trim();
        if is_model_id(id)
            && let Some((previous, start)) = header.replace((id, offset + line.len()))
        {
            models.push(choice(previous, &text[start..offset]));
        }
        offset += line.len();
    }
    if let Some((id, start)) = header {
        models.push(choice(id, text.get(start..).unwrap_or_default()));
    }
    models
}

/// Efforts differ by model; these are what OpenCode lists for the free ones. Other models list
/// none here, and --effort still passes any effort on. Without a chosen model only an effort that
/// both of [`FREE`] have is offered.
fn efforts(model: Option<&str>) -> Vec<EffortChoice> {
    match model {
        None => levels(&["high"]),
        Some("opencode/hy4-flash-free") => levels(&["none", "high"]),
        Some("opencode/deepseek-v4.1-flash-free") => levels(&["low", "high", "max"]),
        Some("opencode/nemotron-3.5-super-vl-free") => {
            levels(&["none", "low", "medium", "high", "xhigh"])
        }
        Some("opencode/muse-ember-1.1-free") => levels(&["low", "medium", "high", "xhigh", "max"]),
        Some(_) => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::output_tests::argv;

    fn models(text: &str) -> Vec<ModelChoice> {
        parse(text).into_iter().map(|one| one.model).collect()
    }

    #[test]
    fn opencode_takes_its_model_and_effort_over_acp() {
        assert_eq!(
            argv(
                AgentKind::OpenCode,
                Some("opencode/big-pickle"),
                Some("max")
            ),
            ["opencode", "acp"]
        );
        let chosen = |model: Option<&str>, effort: Option<&str>| {
            let selection = Selection {
                model: model.map(str::to_owned),
                effort: effort.map(str::to_owned),
            };
            setup(AgentKind::OpenCode, &selection, true, Path::new("opencode")).unwrap()
        };
        assert_eq!(
            chosen(Some("vendor/paid"), Some("max")),
            Setup {
                model: Some("vendor/paid".into()),
                free: &FREE,
                effort: Some("max".into()),
                ..Setup::default()
            }
        );
        assert_eq!(chosen(Some(" "), None).model, None);
        // Only one of its own free models may be replaced: they come and go, and cost nothing.
        for (id, gives_way) in [
            ("opencode/glm-5.3-flash-free", true),
            ("opencode/big-pickle", true),
            ("opencode/gpt-6.3-astra", false),
            ("openrouter/x-free", false),
        ] {
            assert_eq!(chosen(Some(id), None).gives_way, gives_way, "{id}");
        }
        // One named for this run never is, or an evaluation would measure another model.
        let named = Selection {
            model: Some("opencode/glm-5.3-flash-free".into()),
            effort: None,
        };
        let program = Path::new("opencode");
        assert!(
            !setup(AgentKind::OpenCode, &named, false, program)
                .unwrap()
                .gives_way
        );
    }

    #[test]
    fn an_opencode_run_may_only_use_veecut_and_read_the_workspace() {
        let root = Path::new("/work/space");
        let env = env(AgentKind::OpenCode, &Scope::plain(root));
        let get = |name: &str| {
            let (_, value) = env.iter().find(|(key, _)| *key == name).unwrap();
            value.as_str()
        };
        let config: serde_json::Value =
            serde_json::from_str(get("OPENCODE_CONFIG_CONTENT")).unwrap();
        let rules = &config["permission"];
        assert_eq!(rules["*"], "deny");
        // No exceptions: VeeCut's tools do what an edit needs.
        assert_eq!(rules["bash"], "deny");
        let read = rules["read"].as_object().unwrap();
        assert_eq!(read["*"], "allow");
        for name in ["*.env", "*.env.*", "*.ENV", "*.eNv.*"] {
            assert_eq!(read[name], "deny", "{name}");
        }
        assert_eq!(read.len(), 1 + 2 * 8);
        assert_eq!(rules["veecut_*"], "allow");
        // Its search shows what is in `.env`.
        for tool in [
            "edit", "write", "webfetch", "task", "execute", "shell", "grep",
        ] {
            assert!(rules[tool].is_null(), "{tool} falls under the refusal");
        }
        assert_eq!(
            config["skills"]["paths"],
            serde_json::json!([root.join(".agents/skills").join("veecut")])
        );
        // What the person allowed their own agents comes after the rules for everything.
        let agent = config["default_agent"].as_str().unwrap();
        assert!(!["build", "plan", "general"].contains(&agent));
        assert_eq!(&config["agent"][agent]["permission"], rules);
        // Settings in the workspace, wherever they are, could start a program, and so could those in
        // the home folder.
        assert_eq!(get("OPENCODE_DISABLE_PROJECT_CONFIG"), "1");
        for home in ["XDG_CONFIG_HOME", "OPENCODE_TEST_HOME"] {
            assert!(!Path::new(get(home)).starts_with(root));
            assert_eq!(Path::new(get(home)), own_folder());
        }
        // 1.x says that a free allowance is used up only in this log.
        assert_eq!(
            (get("OPENCODE_PRINT_LOGS"), get("OPENCODE_LOG_LEVEL")),
            ("1", "ERROR")
        );
    }

    #[test]
    fn a_run_gets_no_settings_from_the_environment_but_keeps_the_sign_in() {
        for name in [
            "OPENCODE_CONFIG",
            "OPENCODE_CONFIG_DIR",
            "opencode_permission",
            "OPENCODE_CONFIG_PROJECT_DISABLE",
            "OPENCODE_TEST_MANAGED_CONFIG_DIR",
            "OPENCODE_ONE_OF_NEXT_YEAR",
        ] {
            assert!(is_setting(name), "{name}");
        }
        for name in [
            "OPENCODE_API_KEY",
            "OPENCODE_DB",
            "OPENCODE_SERVER_PASSWORD",
            "OPENAI_API_KEY",
            "PATH",
        ] {
            assert!(!is_setting(name), "{name}");
        }
        // Another agent, or a command the person wrote, keeps everything.
        assert!(left_out(&[("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1".into())]).is_empty());
    }

    #[test]
    fn a_free_hand_opens_the_shell_but_no_folder_another_run_reads() {
        let root = Path::new("/work/space");
        let picks = crate::agent::picks::Picks {
            asked: vec!["roblox-shorts".into()],
            hidden: vec!["veecut-arcade".into()],
            ..Default::default()
        };
        let scope = Scope {
            root,
            picks: &picks,
            free_hand: true,
        };
        let env = env(AgentKind::OpenCode, &scope);
        let get = |name: &str| env.iter().find(|(key, _)| *key == name).unwrap().1.as_str();
        let config: serde_json::Value =
            serde_json::from_str(get("OPENCODE_CONFIG_CONTENT")).unwrap();
        let skills = root.join(".agents/skills");
        assert_eq!(
            config["skills"]["paths"],
            serde_json::json!([skills.join("veecut"), skills.join("roblox-shorts")])
        );
        let rules = &config["permission"];
        assert_eq!(
            (&rules["bash"], &rules["edit"]),
            (&"allow".into(), &"allow".into())
        );
        assert_eq!(
            (&rules["*"], &rules["read"]["*.env"]),
            (&"deny".into(), &"deny".into())
        );
        assert_eq!(&config["agent"][AGENT]["permission"], rules);
        assert!(!Path::new(get("XDG_CONFIG_HOME")).starts_with(root));
    }

    #[test]
    fn advertised_model_prices_require_both_rates_before_claiming_free() {
        let choices = models(
            "vendor/paid\n{\"name\":\"Studio Vision\",\"cost\":{\"input\":2,\"output\":8},\"capabilities\":{\"input\":{\"image\":true}}}\n\
             vendor/nodata\n{\"cost\":{\"input\":0}}\n\
             vendor/free\n{\"cost\":{\"input\":0,\"output\":0}}\n\
             opencode/odd-free\n{\"cost\":{\"input\":1,\"output\":1}}\n\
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
        assert!(matches!(choices[3].cost, ModelCost::Paid { .. }));
        assert_eq!(choices[4].cost, ModelCost::Local);
        assert_eq!(choices[4].id, "custom/llama:latest");
    }

    #[test]
    fn opencode_2_lists_ids_only() {
        let choices = models(
            "ollama/qwen3:4b-instruct\nopencode/big-pickle\nopencode/hy4-flash-free\nvendor/x-free\n",
        );
        let costs: Vec<_> = choices.iter().map(|m| (m.id.as_str(), m.cost)).collect();
        assert_eq!(
            costs,
            [
                ("ollama/qwen3:4b-instruct", ModelCost::Local),
                ("opencode/big-pickle", ModelCost::Unknown),
                ("opencode/hy4-flash-free", ModelCost::Free),
                ("vendor/x-free", ModelCost::Unknown),
            ]
        );
    }

    #[test]
    fn readiness_follows_the_model_a_run_would_use() {
        let ready = |chosen, ids| {
            let status = status(chosen, &models(ids));
            (status.readiness, status.detail)
        };
        assert_eq!(
            ready(None, "opencode/big-pickle\nopencode/hy4-flash-free\n"),
            (
                Readiness::Ready,
                "Runs on Hy4 Flash, free and without an account.".into()
            )
        );
        // An older saved list without the first pick still has the second.
        assert!(
            ready(None, "opencode/deepseek-v4.1-flash-free\n")
                .1
                .contains("Deepseek V4.1 Flash")
        );
        // Free models that keep or train on prompts are never picked for anyone.
        let trained = "opencode/big-pickle\nopencode/iceman-free\nvendor/paid\n";
        assert_eq!(ready(None, trained).0, Readiness::NeedsModel);
        assert_eq!(
            ready(Some("opencode/iceman-free"), trained).0,
            Readiness::Ready
        );
        let gone = status(Some("vendor/gone"), &models(trained));
        assert_eq!(gone.readiness, Readiness::NeedsModel);
        assert!(!gone.can_run() && gone.detail.contains("vendor/gone"));
        assert!(gone.fix.unwrap().contains("opencode models --refresh"));
        // A free model that is gone gives way to one VeeCut may pick, and says so. Without one of
        // those it is the person's choice again.
        let glm = Some("opencode/glm-5.3-flash-free");
        assert_eq!(ready(glm, trained).0, Readiness::NeedsModel);
        assert_eq!(
            ready(glm, "opencode/big-pickle\nopencode/hy4-flash-free\n"),
            (
                Readiness::Ready,
                "GLM 5.3 Flash is no longer free there. Runs on Hy4 Flash, free and without an account."
                    .into()
            )
        );
        // A list that could not be read never blocks a run.
        assert!(status(Some("opencode/gone-free"), &[]).can_run());
    }
}
