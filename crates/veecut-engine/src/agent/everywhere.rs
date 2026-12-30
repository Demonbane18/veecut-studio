//! "Use VeeCut in any folder": an agent the person starts by hand finds `veecut mcp` in its own user
//! settings, not only in a VeeCut workspace. Nothing here runs until the person has seen the file
//! and the entry and asked for it. The agent's own command makes the change where it has one that
//! asks nothing, so the settings file keeps its other entries, order and comments.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};

use super::AgentKind;
use super::process::find_program;
use super::readiness::check_command;

/// VeeCut in one agent's user settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Everywhere {
    pub kind: AgentKind,
    /// The agent's settings file.
    pub file: PathBuf,
    /// The entry as it stands in that file, to show before anything changes and to paste when
    /// there is no command.
    pub entry: String,
    /// The agent's own commands that add and remove the entry. `None` when its command asks
    /// questions, so the person pastes `entry` instead.
    pub commands: Option<Commands>,
    pub state: EntryState,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commands {
    pub add: Vec<String>,
    pub remove: Vec<String>,
}

/// What the settings file holds under the name `veecut`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EntryState {
    Absent,
    /// It starts a `veecut` program, for this workspace when it names one.
    Ours {
        workspace: Option<PathBuf>,
    },
    /// The person's own entry for something else; VeeCut leaves it alone.
    Different,
    /// The file is there and could not be read or understood.
    Unreadable,
}

impl Everywhere {
    /// Whether VeeCut has a verified way for `kind`, so [`Everywhere::plan`] gives one.
    pub fn offers(kind: AgentKind) -> bool {
        matches!(
            kind,
            AgentKind::OpenCode
                | AgentKind::Claude
                | AgentKind::Codex
                | AgentKind::Antigravity
                | AgentKind::Hermes
        )
    }

    /// The plan for `kind` and the workspace in `root`; `None` for an agent VeeCut has no
    /// verified way for. Reads the settings file and starts nothing.
    pub fn plan(kind: AgentKind, root: &Path) -> Result<Option<Self>> {
        let home = dirs::home_dir().context("finding your home folder")?;
        let veecut = find_program("veecut")
            .context("The veecut program is missing. Put it on PATH, then try again.")?;
        Ok(plan_in(
            kind,
            &home,
            std::env::var_os("CODEX_HOME").map(PathBuf::from),
            &std::path::absolute(veecut)?,
            &std::path::absolute(root)?,
        ))
    }

    /// Adds the entry with the agent's own command, then checks the file.
    pub fn add(&self) -> Result<()> {
        match self.state {
            EntryState::Absent | EntryState::Ours { .. } => {}
            EntryState::Different => bail!(
                "{} already has its own veecut entry in {}. VeeCut leaves it alone.",
                self.kind.label(),
                self.file.display()
            ),
            EntryState::Unreadable => bail!("Could not read {}.", self.file.display()),
        }
        // Claude refuses to add a name it has; the others replace it.
        if matches!(self.state, EntryState::Ours { .. }) {
            self.run(|commands| &commands.remove)?;
        }
        self.run(|commands| &commands.add)?;
        ensure!(
            matches!(state(self.kind, &self.file), EntryState::Ours { .. }),
            "{} said it added VeeCut, but {} does not show it.",
            self.kind.label(),
            self.file.display()
        );
        Ok(())
    }

    /// Removes the entry when it is VeeCut's.
    pub fn remove(&self) -> Result<()> {
        ensure!(
            matches!(self.state, EntryState::Ours { .. }),
            "{} has no VeeCut entry to remove.",
            self.file.display()
        );
        self.run(|commands| &commands.remove)?;
        ensure!(
            state(self.kind, &self.file) == EntryState::Absent,
            "{} still lists VeeCut in {}.",
            self.kind.label(),
            self.file.display()
        );
        Ok(())
    }

    fn run(&self, pick: impl Fn(&Commands) -> &Vec<String>) -> Result<()> {
        let argv = self.commands.as_ref().map(pick).with_context(|| {
            format!(
                "{} has no command for this. Paste the entry into {} yourself.",
                self.kind.label(),
                self.file.display()
            )
        })?;
        let program = find_program(&argv[0])
            .with_context(|| format!("{} is not installed.", self.kind.label()))?;
        // Home, not the workspace: a project's own settings must not decide where this goes.
        let home = dirs::home_dir().context("finding your home folder")?;
        let output = check_command(
            &program,
            &argv[1..],
            &home,
            Duration::from_secs(30),
            256 << 10,
        )?;
        ensure!(
            output.success,
            "`{}` failed: {}",
            argv.join(" "),
            super::capped(output.stderr.trim().to_owned())
        );
        Ok(())
    }
}

fn plan_in(
    kind: AgentKind,
    home: &Path,
    codex_home: Option<PathBuf>,
    veecut: &Path,
    root: &Path,
) -> Option<Everywhere> {
    let (veecut, root) = (veecut.to_string_lossy(), root.to_string_lossy());
    let args = ["mcp", "--workspace", &root];
    let words = |start: &[&str], server: bool| -> Vec<String> {
        let server: &[&str] = if server {
            &["--", &veecut, args[0], args[1], args[2]]
        } else {
            &[]
        };
        start
            .iter()
            .chain(server)
            .map(|word| (*word).to_owned())
            .collect()
    };
    let commands = |add: &[&str], remove: &[&str]| {
        Some(Commands {
            add: words(add, true),
            remove: words(remove, false),
        })
    };
    let json_entry = |key: &str, entry: Value| {
        serde_json::to_string_pretty(&json!({ key: { "veecut": entry } })).expect("plain JSON")
    };
    let (file, entry, commands) = match kind {
        AgentKind::Codex => (
            codex_home
                .unwrap_or_else(|| home.join(".codex"))
                .join("config.toml"),
            format!(
                "[mcp_servers.veecut]\ncommand = {}\nargs = {}",
                Value::from(&*veecut),
                Value::from(&args[..])
            ),
            commands(
                &["codex", "mcp", "add", "veecut"],
                &["codex", "mcp", "remove", "veecut"],
            ),
        ),
        AgentKind::Claude => (
            home.join(".claude.json"),
            json_entry("mcpServers", json!({ "command": veecut, "args": args })),
            commands(
                &["claude", "mcp", "add", "--scope", "user", "veecut"],
                &["claude", "mcp", "remove", "--scope", "user", "veecut"],
            ),
        ),
        AgentKind::Antigravity => (
            home.join(".gemini/config/mcp_config.json"),
            json_entry("mcpServers", json!({ "command": veecut, "args": args })),
            commands(
                &["agy", "mcp", "add", "veecut"],
                &["agy", "mcp", "remove", "veecut"],
            ),
        ),
        AgentKind::OpenCode => {
            let folder = home.join(".config/opencode");
            let jsonc = folder.join("opencode.jsonc");
            (
                if jsonc.is_file() {
                    jsonc
                } else {
                    folder.join("opencode.json")
                },
                json_entry(
                    "mcp",
                    json!({
                        "type": "local",
                        "command": [veecut, args[0], args[1], args[2]],
                        "enabled": true
                    }),
                ),
                None,
            )
        }
        AgentKind::Hermes => (
            home.join(".hermes/config.yaml"),
            // JSON strings are YAML strings, so any path stays one value.
            format!(
                "mcp_servers:\n  veecut:\n    command: {}\n    args: {}",
                Value::from(&*veecut),
                Value::from(&args[..])
            ),
            None,
        ),
        _ => return None,
    };
    let state = state(kind, &file);
    Some(Everywhere {
        kind,
        file,
        entry,
        commands,
        state,
    })
}

/// What `file` holds under the name `veecut`.
fn state(kind: AgentKind, file: &Path) -> EntryState {
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return EntryState::Absent,
        Err(_) => return EntryState::Unreadable,
    };
    let entry = match kind {
        AgentKind::Codex => toml::from_str::<Value>(&text)
            .ok()
            .map(|settings| settings["mcp_servers"]["veecut"].clone()),
        AgentKind::OpenCode => serde_json::from_str::<Value>(&text)
            .ok()
            .map(|settings| settings["mcp"]["veecut"].clone()),
        // ponytail: no YAML parser for one lookup, so Hermes only tells present from absent.
        AgentKind::Hermes => {
            let present = text.lines().any(|line| line.trim() == "veecut:");
            return if present {
                EntryState::Ours { workspace: None }
            } else {
                EntryState::Absent
            };
        }
        _ => serde_json::from_str::<Value>(&text)
            .ok()
            .map(|settings| settings["mcpServers"]["veecut"].clone()),
    };
    match entry {
        None if text.trim().is_empty() => EntryState::Absent,
        None => EntryState::Unreadable,
        Some(Value::Null) => EntryState::Absent,
        Some(entry) => ours(&entry),
    }
}

fn ours(entry: &Value) -> EntryState {
    // OpenCode puts the program and its arguments in one list.
    let words: Vec<&str> = match &entry["command"] {
        Value::Array(words) => words.iter().filter_map(Value::as_str).collect(),
        command => command
            .as_str()
            .into_iter()
            .chain(
                entry["args"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str),
            )
            .collect(),
    };
    let program = words
        .first()
        .and_then(|program| Path::new(program).file_stem())
        .and_then(|name| name.to_str());
    if program != Some("veecut") || !words.contains(&"mcp") {
        return EntryState::Different;
    }
    let workspace = words
        .iter()
        .position(|word| *word == "--workspace")
        .and_then(|at| words.get(at + 1))
        .map(PathBuf::from);
    EntryState::Ours { workspace }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(kind: AgentKind, home: &Path) -> Everywhere {
        let (veecut, root) = (Path::new("/opt/bin/veecut"), Path::new("/work/my videos"));
        plan_in(kind, home, None, veecut, root).unwrap()
    }

    #[test]
    fn each_agent_gets_an_absolute_program_and_a_named_workspace() {
        let home = tempfile::tempdir().unwrap();
        let server = [
            "--",
            "/opt/bin/veecut",
            "mcp",
            "--workspace",
            "/work/my videos",
        ];
        for (kind, add, remove) in [
            (
                AgentKind::Codex,
                "codex mcp add veecut",
                "codex mcp remove veecut",
            ),
            (
                AgentKind::Claude,
                "claude mcp add --scope user veecut",
                "claude mcp remove --scope user veecut",
            ),
            (
                AgentKind::Antigravity,
                "agy mcp add veecut",
                "agy mcp remove veecut",
            ),
        ] {
            let commands = plan(kind, home.path()).commands.unwrap();
            assert_eq!(commands.add[..commands.add.len() - 5].join(" "), add);
            assert_eq!(commands.add[commands.add.len() - 5..], server);
            assert_eq!(commands.remove.join(" "), remove);
        }
        // Their commands ask questions, so there is only text to paste.
        for kind in [AgentKind::OpenCode, AgentKind::Hermes] {
            let plan = plan(kind, home.path());
            assert_eq!(plan.commands, None);
            assert!(plan.add().unwrap_err().to_string().contains("Paste"));
        }
        for kind in AgentKind::ALL {
            let (veecut, root) = (Path::new("/v"), Path::new("/w"));
            let plan = plan_in(kind, home.path(), None, veecut, root);
            assert_eq!(plan.is_some(), Everywhere::offers(kind), "{kind:?}");
        }
    }

    /// The text shown is the entry that ends up in the file: written there, it reads as VeeCut's.
    #[test]
    fn the_entry_shown_is_recognised_in_the_settings_file() {
        let home = tempfile::tempdir().unwrap();
        for kind in [
            AgentKind::Codex,
            AgentKind::Claude,
            AgentKind::Antigravity,
            AgentKind::OpenCode,
        ] {
            let before = plan(kind, home.path());
            assert_eq!(before.state, EntryState::Absent, "{kind:?}");
            std::fs::create_dir_all(before.file.parent().unwrap()).unwrap();
            std::fs::write(&before.file, &before.entry).unwrap();
            assert_eq!(
                plan(kind, home.path()).state,
                EntryState::Ours {
                    workspace: Some("/work/my videos".into())
                },
                "{kind:?}: {}",
                before.entry
            );
        }
        let hermes = plan(AgentKind::Hermes, home.path());
        assert_eq!(
            hermes.entry,
            "mcp_servers:\n  veecut:\n    command: \"/opt/bin/veecut\"\n    args: [\"mcp\",\"--workspace\",\"/work/my videos\"]"
        );
        std::fs::create_dir_all(hermes.file.parent().unwrap()).unwrap();
        std::fs::write(&hermes.file, &hermes.entry).unwrap();
        assert_ne!(
            plan(AgentKind::Hermes, home.path()).state,
            EntryState::Absent
        );
    }

    #[test]
    fn an_entry_or_file_that_is_not_veecuts_is_left_alone() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join(".claude.json");
        let state_of = |text: &str| {
            std::fs::write(&file, text).unwrap();
            plan(AgentKind::Claude, home.path())
        };
        // Written by hand, with the flag before the command.
        let by_hand = state_of(
            r#"{"mcpServers":{"veecut":{"command":"/x/veecut","args":["--workspace","/w","mcp"]}}}"#,
        );
        assert_eq!(
            by_hand.state,
            EntryState::Ours {
                workspace: Some("/w".into())
            }
        );
        let other = state_of(r#"{"mcpServers":{"veecut":{"command":"npx","args":["mcp"]}}}"#);
        assert_eq!(other.state, EntryState::Different);
        assert!(other.add().unwrap_err().to_string().contains("leaves it"));
        assert!(other.remove().is_err());
        let broken = state_of("{ not json");
        assert_eq!(broken.state, EntryState::Unreadable);
        assert!(broken.add().is_err() && broken.remove().is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{ not json");
        assert_eq!(state_of(r#"{"theme":"dark"}"#).state, EntryState::Absent);
        assert_eq!(state_of("").state, EntryState::Absent);
    }
}
