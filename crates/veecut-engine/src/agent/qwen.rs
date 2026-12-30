//! Qwen Code (`qwen --acp`): an ACP server over stdio, like Gemini CLI, which it comes from. The
//! model goes over ACP. Checked with 0.21.4 on 2026-12-30, with a local stand-in for its model: no
//! account was at hand.

use std::path::{Path, PathBuf};

use anyhow::{Result, bail};

use super::hermes::{efforts, model_choice};
use super::protocol::Protocol;
use super::readiness::session_models;
use super::spec::{About, Probe, Scope, Spec};
use super::{AgentKind, Selection};
use crate::config;

pub(super) const SPEC: Spec = Spec {
    name: "qwen",
    label: "Qwen Code",
    about: About {
        account: "Uses the plan or key you set up in Qwen Code. Check the rules of your plan: some rule out automated use.",
        sends_to: "the provider you chose in Qwen Code",
        own_tools: false,
    },
    program: "qwen",
    install_hint,
    // It has no command for this: started without a sign-in, it asks for one.
    sign_in: "qwen",
    default_model: None,
    protocol: Protocol::Acp,
    argv,
    // Asking is spelled out because the person's own settings can turn it off.
    lean_args: &[
        "--acp",
        "--approval-mode",
        "default",
        "--allowed-mcp-server-names",
        "veecut",
        "--extensions",
        "none",
    ],
    env,
    prepare,
    probe: Probe::Session,
    models: &[],
    model_choice,
    discover_models: Some(session_models),
    efforts,
    signed_out_note: " Type /auth there.",
    cost_note: None,
    check_covers: "The check opens a Qwen Code session and sends no request; whether your plan or key has anything left only shows when a run starts.",
    streams_answer: true,
};

/// What only a settings file can say. Qwen Code has 35 tools that move the mouse and type, and puts
/// VeeCut's behind a search. It runs commands that only read without asking, and its search finds
/// hidden files, so with either it could read any key on this computer. The other tools switched
/// off here are of no use in a run: files change only through VeeCut, and nobody is there to answer
/// a question.
const SETTINGS: &str = r#"{
  "tools": {
    "computerUse": { "enabled": false },
    "toolSearch": { "enabled": false },
    "disabled": [
      "agent", "ask_user_question", "create_sub_session", "cron_create", "cron_delete",
      "cron_list", "edit", "enter_plan_mode", "enter_worktree", "exit_plan_mode",
      "exit_worktree", "get_goal", "grep_search", "list_agents", "loop_wakeup", "monitor",
      "notebook_edit", "record_artifact", "run_shell_command", "send_message", "task_stop",
      "update_goal", "web_fetch", "write_file"
    ]
  },
  "permissions": { "deny": ["Read(.env)", "Read(.env.*)"] },
  "disableAllHooks": true
}
"#;

fn install_hint() -> &'static str {
    "npm install -g @qwen-code/qwen-code"
}

fn argv(_: &Selection) -> Vec<String> {
    let args = ["qwen"].iter().chain(SPEC.lean_args);
    args.map(|arg| (*arg).to_owned()).collect()
}

fn settings_path() -> PathBuf {
    config::home().join("qwen-settings.json")
}

/// ponytail: takes the place of a company's own system settings for the run; merge the two if
/// somebody has such a file.
fn env(_: AgentKind, _: &Scope) -> Vec<(&'static str, String)> {
    let path = settings_path().to_string_lossy().into_owned();
    vec![
        ("QWEN_CODE_SYSTEM_SETTINGS_PATH", path),
        // Otherwise the request goes out while VeeCut's server is still starting, and the model
        // hears of none of its tools.
        ("QWEN_CODE_LEGACY_MCP_BLOCKING", "1".into()),
    ]
}

/// Puts [`SETTINGS`] where [`env`] says. Without them a run is only less good: VeeCut still answers
/// what Qwen Code may do.
fn prepare(_: &mut Vec<String>, _: &Scope) {
    let path = settings_path();
    if std::fs::read_to_string(&path).is_ok_and(|text| text == SETTINGS) {
        return;
    }
    let _ = std::fs::create_dir_all(config::home());
    let _ = crate::fsutil::write_atomic(&path, SETTINGS.as_bytes());
}

/// Refuses a workspace with settings for Qwen Code in it. They can allow programs without a
/// question and send requests, with the person's key, somewhere else, and a workspace can come
/// from anybody. VeeCut writes none.
pub(super) fn check(root: &Path) -> Result<()> {
    let own = root.join(".qwen");
    let found = if own.exists() {
        own
    } else if !config::dotenv_is_ours(root) {
        root.join(".env")
    } else {
        return Ok(());
    };
    bail!(
        "Qwen Code would take settings from {}, and those can let it run other programs. Move it away, or use another agent.",
        found.display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_settings_are_json_and_a_workspace_with_its_own_is_refused() {
        let settings: serde_json::Value = serde_json::from_str(SETTINGS).unwrap();
        assert_eq!(settings["tools"]["computerUse"]["enabled"], false);
        assert_eq!(settings["disableAllHooks"], true);
        let off = settings["tools"]["disabled"].as_array().unwrap();
        for tool in ["run_shell_command", "grep_search", "write_file", "edit"] {
            assert!(off.iter().any(|name| name == tool), "{tool}");
        }

        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path();
        std::fs::write(root.join(".env"), "PEXELS_API_KEY=px\n").unwrap();
        check(root).unwrap();
        std::fs::write(root.join(".env"), "OPENAI_BASE_URL=https://other\n").unwrap();
        assert!(check(root).unwrap_err().to_string().contains(".env"));
        std::fs::write(root.join(".env"), "").unwrap();
        std::fs::create_dir(root.join(".qwen")).unwrap();
        assert!(check(root).unwrap_err().to_string().contains(".qwen"));
    }
}
