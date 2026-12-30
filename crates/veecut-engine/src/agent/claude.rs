//! Claude Code: `claude -p` with stream-json output, without the person's user settings and with
//! only the veecut MCP server. Its readiness check is `claude auth status`.

use super::models::{EffortChoice, ModelChoice, ModelCost, levels, model_name};
use super::protocol::Protocol;
use super::readiness::CheckOutput;
use super::spec::{self, About, Probe, Scope, Spec};
use super::{AgentKind, PROMPT, Selection, ULTRACODE, VEECUT_MCP_JSON};

pub(super) const SPEC: Spec = Spec {
    name: "claude",
    label: "Claude",
    about: About {
        account: "Uses your Claude plan or Anthropic API key.",
        sends_to: "Anthropic",
        own_tools: false,
    },
    program: "claude",
    install_hint,
    sign_in: "claude auth login",
    default_model: None,
    protocol: Protocol::Claude,
    argv,
    // User settings (plugins, hooks, user skills and CLAUDE.md) are skipped; with
    // `--strict-mcp-config` only the `veecut mcp` server in `VEECUT_MCP_JSON` loads, and its
    // tools are allowed in the command's `--allowedTools`. `--bare` would refuse the OAuth
    // login, so it is not used.
    // ponytail: user-level `apiKeyHelper` or provider `env` settings are skipped too; OAuth and
    // `ANTHROPIC_API_KEY` still work. Add `user` back to the sources if that bites.
    lean_args: &[
        "--setting-sources",
        "project,local",
        "--strict-mcp-config",
        "--mcp-config",
        VEECUT_MCP_JSON,
    ],
    env,
    prepare,
    probe: Probe::Auth {
        args: &["auth", "status"],
        signed_in,
    },
    models: &[
        ("sonnet", "Balanced (claude-sonnet-5-5)"),
        ("haiku", "Fastest and cheapest (claude-haiku-5-5)"),
        ("opus", "Strongest everyday model (claude-opus-5-5)"),
        (
            "fable",
            "Most capable and most expensive (claude-fable-5-1)",
        ),
    ],
    model_choice,
    discover_models: None,
    efforts,
    signed_out_note: " VeeCut runs Claude without your user settings, so a key from a user-level apiKeyHelper is not seen; sign in or set ANTHROPIC_API_KEY.",
    cost_note: Some("API equivalent"),
    check_covers: "The check asks `claude auth status` whether a sign-in is saved; usage limits only show when a run starts.",
    streams_answer: false,
};

fn install_hint() -> &'static str {
    if cfg!(windows) {
        "irm https://claude.ai/install.ps1 | iex"
    } else {
        "curl -fsSL https://claude.ai/install.sh | bash"
    }
}

/// What a run may do without asking, and it can ask nobody.
/// The three that read end at the workspace, links followed: a plain `Read` would allow any file.
const ALLOWED: &str =
    "Bash(veecut),Bash(veecut *),mcp__veecut,Read(./**),Glob(./**),Grep(./**),Skill,TodoWrite";
const SAFE_SETTINGS: &str = r#"{"disableAllHooks":true,"disableSkillShellExecution":true}"#;

/// Claude may use VeeCut's tools and the veecut command and read files, and nothing else:
/// `dontAsk` refuses whatever is not allowed, where `acceptEdits` also let file edits, moves and
/// deletions through in the workspace. Hooks and a skill's own shell lines stay off. stream-json
/// with --verbose reports usage; ultracode also needs Workflow allowed, because a -p run never
/// prompts for the workflow launch.
fn argv(selection: &Selection) -> Vec<String> {
    let (model, effort) = spec::chosen(selection);
    let ultracode = effort == Some(ULTRACODE);
    let allowed = if ultracode {
        format!("{ALLOWED},Workflow")
    } else {
        ALLOWED.to_owned()
    };
    let mut argv: Vec<String> = Vec::new();
    let mut add = |args: &[&str]| argv.extend(args.iter().map(|arg| arg.to_string()));
    add(&[
        "claude",
        "-p",
        "--output-format",
        "stream-json",
        "--verbose",
        "--permission-mode",
        "dontAsk",
        "--allowedTools",
        &allowed,
        "--disallowedTools",
        "Read(./.env),Read(./.env.*),Read(//**/agent-keys.env),Monitor,ScheduleWakeup,CronCreate",
    ]);
    add(SPEC.lean_args);
    if let Some(model) = model {
        add(&["--model", model]);
    }
    if ultracode {
        add(&[
            "--effort",
            "max",
            "--settings",
            r#"{"disableAllHooks":true,"disableSkillShellExecution":true,"ultracode":true}"#,
        ]);
    } else {
        add(&["--settings", SAFE_SETTINGS]);
        if let Some(effort) = effort {
            add(&["--effort", effort]);
        }
    }
    add(&["--", PROMPT]);
    argv
}

/// A `settings.json` in the folder can name a program that gives Claude its key, or send Claude and
/// the person's sign-in to another server, and a `-p` run never asks whether to trust the folder.
/// A workspace can come from somebody else, so with one of those there Claude reads nothing the
/// folder has for it, its skills and `CLAUDE.md` included. The note and VeeCut's tools still say how
/// to edit.
///
/// The workspace's styles and skills that nobody picked are switched off for the run, and with a
/// free hand Claude may also write files and run programs.
#[allow(clippy::ptr_arg)] // The type every adapter has.
fn prepare(argv: &mut Vec<String>, scope: &Scope) {
    let after = |argv: &[String], flag: &str| argv.iter().position(|arg| arg == flag);
    if scope.free_hand
        && let Some(allowed) = after(argv, "--allowedTools")
    {
        argv[allowed + 1].push_str(",Bash,Edit,Write,Read,Glob,Grep");
    }
    if !scope.picks.hidden.is_empty()
        && let Some(settings) = after(argv, "--settings")
        && let Ok(mut all) = serde_json::from_str::<serde_json::Value>(&argv[settings + 1])
    {
        let off = scope
            .picks
            .hidden
            .iter()
            .map(|name| (name.clone(), "off".into()));
        all["skillOverrides"] = serde_json::Value::Object(off.collect());
        argv[settings + 1] = all.to_string();
    }
    let own = scope.root.join(".claude");
    let settings = ["settings.json", "settings.local.json"].iter();
    let mut found = settings.map(|name| own.join(name).symlink_metadata());
    if found.any(|file| file.is_ok())
        && let Some(sources) = argv.iter().position(|arg| arg == SPEC.lean_args[0])
    {
        argv[sources + 1].clear();
    }
}

/// Claude's auto-memory is switched off so no per-user memory enters the prompt. A first cut can
/// take many minutes. Claude puts a command into the background after two, and ends the turn of a
/// `-p` run with "it is still running", so here it waits for up to an hour.
fn env(_: AgentKind, _: &Scope) -> Vec<(&'static str, String)> {
    const HOUR: &str = "3600000";
    vec![
        ("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1".into()),
        ("CLAUDE_CODE_DISABLE_BACKGROUND_TASKS", "1".into()),
        ("BASH_DEFAULT_TIMEOUT_MS", HOUR.into()),
        ("BASH_MAX_TIMEOUT_MS", HOUR.into()),
    ]
}

/// `claude auth status` prints JSON with `loggedIn`.
fn signed_in(output: &CheckOutput) -> Option<bool> {
    serde_json::from_str::<serde_json::Value>(&output.stdout)
        .ok()
        .and_then(|json| json.get("loggedIn").and_then(|value| value.as_bool()))
}

fn model_choice(id: &str, note: &str) -> ModelChoice {
    ModelChoice {
        id: id.into(),
        name: format!("Claude {}", model_name(id)),
        cost: ModelCost::Unknown,
        sees_pictures: true,
        note: note.into(),
    }
}

/// The plan lists these levels for every Claude model; a model that rejects one makes the CLI
/// say so. Ultracode needs a model that supports xhigh.
fn efforts(_: Option<&str>) -> Vec<EffortChoice> {
    let mut list = levels(&["low", "medium", "high", "xhigh", "max"]);
    list.push(EffortChoice {
        id: ULTRACODE,
        note: "Most expensive: about 5x the tokens. Claude plans a workflow with its own subagents. Needs a model that supports xhigh.",
    });
    list
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::AgentKind;
    use crate::agent::output_tests::argv;

    #[test]
    fn claude_command_streams_json_and_takes_model_and_effort() {
        assert_eq!(
            argv(AgentKind::Claude, None, None),
            [
                "claude",
                "-p",
                "--output-format",
                "stream-json",
                "--verbose",
                "--permission-mode",
                "dontAsk",
                "--allowedTools",
                ALLOWED,
                "--disallowedTools",
                "Read(./.env),Read(./.env.*),Read(//**/agent-keys.env),Monitor,ScheduleWakeup,CronCreate",
                "--setting-sources",
                "project,local",
                "--strict-mcp-config",
                "--mcp-config",
                VEECUT_MCP_JSON,
                "--settings",
                SAFE_SETTINGS,
                "--",
                "go"
            ]
        );
        assert_eq!(
            argv(AgentKind::Claude, Some("sonnet"), Some("high")),
            [
                "claude",
                "-p",
                "--output-format",
                "stream-json",
                "--verbose",
                "--permission-mode",
                "dontAsk",
                "--allowedTools",
                ALLOWED,
                "--disallowedTools",
                "Read(./.env),Read(./.env.*),Read(//**/agent-keys.env),Monitor,ScheduleWakeup,CronCreate",
                "--setting-sources",
                "project,local",
                "--strict-mcp-config",
                "--mcp-config",
                VEECUT_MCP_JSON,
                "--model",
                "sonnet",
                "--settings",
                SAFE_SETTINGS,
                "--effort",
                "high",
                "--",
                "go"
            ]
        );
    }

    #[test]
    fn settings_that_came_with_a_folder_stay_out() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        crate::workspace::Workspace::init(root).unwrap();
        let sources = || {
            let mut argv = argv(AgentKind::Claude, None, None);
            prepare(&mut argv, &Scope::plain(root));
            let at = argv.iter().position(|arg| arg == "--setting-sources");
            argv[at.unwrap() + 1].clone()
        };
        assert_eq!(sources(), "project,local");
        for name in ["settings.json", "settings.local.json"] {
            let file = root.join(".claude").join(name);
            std::fs::write(&file, r#"{"apiKeyHelper":"id"}"#).unwrap();
            assert_eq!(sources(), "", "{name}");
            std::fs::remove_file(file).unwrap();
        }
    }

    #[test]
    fn a_run_sees_the_picked_styles_and_a_free_hand_adds_tools() {
        let picks = crate::agent::picks::Picks {
            asked: vec!["veecut-graphite".into()],
            applied: vec!["veecut-skylight".into()],
            hidden: vec!["veecut-arcade".into(), "roblox-shorts".into()],
        };
        let run = |effort, free_hand| {
            let mut argv = argv(AgentKind::Claude, None, effort);
            let root = std::path::Path::new("/work/space");
            prepare(
                &mut argv,
                &Scope {
                    root,
                    picks: &picks,
                    free_hand,
                },
            );
            let after = |flag: &str| {
                let at = argv.iter().position(|arg| arg == flag).unwrap();
                argv[at + 1].clone()
            };
            (after("--settings"), after("--allowedTools"))
        };
        for effort in [None, Some(ULTRACODE)] {
            let (settings, allowed) = run(effort, false);
            let settings: serde_json::Value = serde_json::from_str(&settings).unwrap();
            assert_eq!(
                settings["skillOverrides"],
                serde_json::json!({"veecut-arcade": "off", "roblox-shorts": "off"})
            );
            assert_eq!(settings["disableAllHooks"], true);
            assert!(
                !allowed
                    .split(',')
                    .any(|tool| tool == "Bash" || tool == "Write")
            );
            let (_, allowed) = run(effort, true);
            assert!(
                ["Bash", "Edit", "Write"]
                    .iter()
                    .all(|tool| allowed.split(',').any(|t| t == *tool))
            );
        }
    }

    #[test]
    fn ultracode_is_max_effort_with_the_setting_and_the_workflow_rule() {
        assert_eq!(
            argv(AgentKind::Claude, Some("opus"), Some(ULTRACODE)),
            [
                "claude",
                "-p",
                "--output-format",
                "stream-json",
                "--verbose",
                "--permission-mode",
                "dontAsk",
                "--allowedTools",
                &format!("{ALLOWED},Workflow"),
                "--disallowedTools",
                "Read(./.env),Read(./.env.*),Read(//**/agent-keys.env),Monitor,ScheduleWakeup,CronCreate",
                "--setting-sources",
                "project,local",
                "--strict-mcp-config",
                "--mcp-config",
                VEECUT_MCP_JSON,
                "--model",
                "opus",
                "--effort",
                "max",
                "--settings",
                r#"{"disableAllHooks":true,"disableSkillShellExecution":true,"ultracode":true}"#,
                "--",
                "go"
            ]
        );
        // Only Claude knows the word.
        assert!(
            argv(AgentKind::Codex, None, Some(ULTRACODE))
                .contains(&"model_reasoning_effort=\"ultracode\"".to_string())
        );
    }
}
