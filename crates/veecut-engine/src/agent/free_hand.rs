//! Free hand: a run in which the agent may write files and run programs (HyperFrames, ffmpeg,
//! scripts) for a design VeeCut has no command for. The person turns it on; the prompt, the
//! recordings and the skills never can.
//!
//! macOS holds the whole run, the agent and everything it starts, to a few folders with
//! `sandbox-exec`, so what the agent's own rules allow does not matter: recordings, other edits,
//! keys and the files that start programs later stay as they are. Other systems have no such lock
//! in VeeCut yet, so there it does not run.

use std::path::{Path, PathBuf};

use anyhow::{Result, bail};

use crate::config;
use crate::project::PROJECT_FILE;
use crate::workspace::Workspace;

use super::AgentKind;

/// What the agent is told, also `reference/free-hand.md` of the veecut skill for agents a person
/// starts. It goes into the prompt whole, because an older workspace does not have the file.
pub(super) const GUIDE: &str = include_str!("../../skill/reference/free-hand.md");

const SANDBOX: &str = "/usr/bin/sandbox-exec";

/// Files and folders of a workspace that an agent, an editor or git reads by itself later, outside
/// the lock, and the person's own recordings, sounds and keys.
const LOCKED: [&str; 24] = [
    "inbox",
    "my-sounds",
    ".envrc",
    ".cursor",
    ".idea",
    ".zed",
    ".git",
    ".agents",
    ".claude",
    ".codex",
    ".gemini",
    ".grok",
    ".opencode",
    ".pi",
    ".qwen",
    ".vscode",
    ".mcp.json",
    ".env",
    ".veecut/workspace.toml",
    ".veecut/agent-config",
    "opencode.json",
    "AGENTS.md",
    "CLAUDE.md",
    "GEMINI.md",
];

/// Places of the home folder with keys and private messages, which the run cannot even read.
const SECRET: [&str; 12] = [
    ".ssh",
    ".aws",
    ".gnupg",
    ".kube",
    ".docker",
    ".netrc",
    ".config/gh",
    ".config/gcloud",
    "Library/Cookies",
    "Library/Mail",
    "Library/Messages",
    "Library/Safari",
];

/// Those places, and the keys the person gave VeeCut.
pub(super) fn secrets(home: &Path) -> Vec<PathBuf> {
    let places = SECRET.iter().map(|name| home.join(name));
    places.chain([config::agent_keys_path()]).collect()
}

/// Programs that have something else start a program, which would then run without the lock.
const LAUNCHERS: [&str; 7] = [
    "/usr/bin/open",
    "/usr/bin/osascript",
    "/bin/launchctl",
    "/usr/bin/crontab",
    "/usr/bin/at",
    "/usr/bin/sudo",
    "/usr/bin/ssh",
];

impl AgentKind {
    /// Whether VeeCut can give this agent a free hand here.
    // ponytail: Hermes works in a service of its own, outside the lock, and the others are not
    // checked with it; each takes its state folders in `own_files` and a real run. A provider with
    // a key would run it beside programs that can read the key.
    pub fn free_hand(self) -> bool {
        cfg!(target_os = "macos")
            && matches!(
                self,
                AgentKind::Claude | AgentKind::Codex | AgentKind::OpenCode
            )
    }
}

/// Why `kind` cannot have a free hand, or nothing when it can.
pub(super) fn check(kind: AgentKind, custom: bool) -> Result<()> {
    if !cfg!(target_os = "macos") {
        bail!("Free hand needs a Mac for now: only there can VeeCut lock your recordings.");
    }
    if !kind.free_hand() {
        bail!(
            "{} cannot have a free hand yet. Use Claude, Codex or OpenCode, or turn Free hand off.",
            kind.label()
        );
    }
    if custom {
        bail!(
            "{} runs a custom command from {}, which VeeCut runs as written. Remove it, or turn Free hand off.",
            kind.label(),
            config::Config::path().display()
        );
    }
    Ok(())
}

/// Where the agent keeps its sign-in and sessions under `home`: a folder it may write, and what in
/// there changes how it runs next time, which it may not.
fn own_files(kind: AgentKind, home: &Path) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let at = |base: &Path, names: &[&str]| names.iter().map(|name| base.join(name)).collect();
    match kind {
        AgentKind::Claude => {
            let own = home.join(".claude");
            let locked = at(
                &own,
                &[
                    "settings.json",
                    "settings.local.json",
                    "CLAUDE.md",
                    "agents",
                    "commands",
                    "hooks",
                    "local",
                    "plugins",
                    "rules",
                    "skills",
                ],
            );
            (
                vec![own, home.join("Library/Caches/claude-cli-nodejs")],
                locked,
            )
        }
        AgentKind::Codex => {
            let own = std::env::var_os("CODEX_HOME").map_or(home.join(".codex"), PathBuf::from);
            let locked = at(
                &own,
                &[
                    ".env",
                    "config.toml",
                    "managed_config.toml",
                    "AGENTS.md",
                    "hooks.json",
                    "hooks",
                    "plugins",
                    "prompts",
                    "rules",
                    "skills",
                ],
            );
            (vec![own], locked)
        }
        AgentKind::OpenCode => (
            at(home, &[".local/share/opencode", ".local/state/opencode"]),
            at(home, &[".local/share/opencode/bin"]),
        ),
        _ => (Vec::new(), Vec::new()),
    }
}

/// Caches of the tools an agent starts, in VeeCut's own folder: a package it fetched or changed
/// there is never the one the person runs later.
pub(super) fn env() -> Vec<(&'static str, String)> {
    let tools = config::home().join("free-hand");
    let at = |name: &str| tools.join(name).to_string_lossy().into_owned();
    vec![
        ("npm_config_cache", at("npm")),
        ("BUN_INSTALL_CACHE_DIR", at("bun")),
        ("UV_CACHE_DIR", at("uv")),
        ("UV_PYTHON_INSTALL_DIR", at("python")),
        ("UV_TOOL_DIR", at("uv-tools")),
        ("PIP_CACHE_DIR", at("pip")),
        // macOS allows no sandbox inside a sandbox, so Chrome starts without its own; this one
        // stays around it.
        ("HYPERFRAMES_CHROME_SANDBOX", "0".into()),
        ("HYPERFRAMES_NO_TELEMETRY", "1".into()),
        ("HYPERFRAMES_NO_UPDATE_CHECK", "1".into()),
        ("HYPERFRAMES_SKIP_SKILLS", "1".into()),
        ("DO_NOT_TRACK", "1".into()),
        // An update would write to the agent's program.
        ("DISABLE_AUTOUPDATER", "1".into()),
    ]
}

/// The files the edits use from the workspace that are nobody's to change: recordings outside
/// `inbox/`, pictures and songs. What a project made for itself lies in its own folder.
fn used_files(ws: &Workspace) -> Result<Vec<PathBuf>> {
    let mut used = Vec::new();
    let Ok(projects) = ws.projects().canonicalize() else {
        return Ok(used);
    };
    for (_, dir) in ws.list_projects()? {
        // A project that cannot be read is not opened by the agent either.
        let Ok(loaded) = ws.load_project(&dir) else {
            continue;
        };
        for asset in &loaded.project.assets {
            // Resolved first: a project keeps them as `../../shoot/a.mov`. A missing file has
            // nothing to protect.
            if let Ok(path) = loaded.project.asset_path(&dir, asset).canonicalize()
                && !path.starts_with(&projects)
            {
                used.push(path);
            }
        }
    }
    Ok(used)
}

/// `program args` under the lock for a run in `ws` on `project`. All paths go in as parameters, so
/// no name can change the rules.
pub(super) fn lock(
    ws: &Workspace,
    kind: AgentKind,
    project: Option<&Path>,
    program: &Path,
    args: Vec<String>,
) -> Result<(PathBuf, Vec<String>)> {
    let Some(home) = dirs::home_dir() else {
        bail!("Free hand needs to know your home folder, and HOME is not set.");
    };
    let root = ws.root.canonicalize()?;
    let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_owned());
    let own_home = config::home();

    let (mut open, mut shut) = own_files(kind, &home);
    open.extend([
        home.join(".cache/hyperframes"),
        root.clone(),
        own_home.clone(),
    ]);
    shut.extend(LOCKED.map(|name| root.join(name)));
    // What VeeCut and the terminal start later, and the person's settings, such as this very one.
    shut.extend(
        [
            "config.toml",
            "tools",
            "connect.command",
            "connect.cmd",
            "programs",
            "voices",
            super::opencode::SETTINGS_FOLDER,
            super::qwen::SETTINGS_FILE,
        ]
        .map(|name| own_home.join(name)),
    );
    if let Some(project) = project {
        let project = real(project);
        let others = ws.list_projects()?.into_iter().map(|(_, dir)| real(&dir));
        shut.extend(others.filter(|dir| *dir != project));
    }
    shut.extend(used_files(ws)?);

    // A link is locked with what it leads to. A folder that holds something locked cannot move
    // either, or the file would go with it.
    let mut held = vec![root.clone()];
    for path in shut.clone() {
        let there = real(&path);
        for path in [&path, &there] {
            let inside = path
                .ancestors()
                .skip(1)
                .take_while(|dir| *dir != root && dir.starts_with(&root));
            held.extend(inside.map(Path::to_owned));
        }
        shut.push(there);
    }
    let sort = |paths: &mut Vec<PathBuf>| {
        paths.sort();
        paths.dedup();
    };
    sort(&mut shut);
    sort(&mut held);
    let mut secret = secrets(&home);
    secret.push(root.join(".env"));

    let mut params = Vec::new();
    let mut each = |filter: &str, paths: &[PathBuf]| -> String {
        let mut rules = String::new();
        for path in paths {
            let name = format!("P{}", params.len() / 2);
            rules.push_str(&format!(" ({filter} (param \"{name}\"))"));
            params.push("-D".to_owned());
            params.push(format!("{name}={}", path.display()));
        }
        rules
    };
    let open: Vec<PathBuf> = open.iter().map(|path| real(path)).collect();
    // Both are written through files beside them. Without the keychain an agent cannot keep a
    // sign-in it renews, and is signed out for good.
    let keychain = home.join("Library/Keychains/login.keychain-db");
    let beside = match kind {
        AgentKind::Claude => each("prefix", &[keychain, home.join(".claude.json")]),
        AgentKind::Codex => each("prefix", &[keychain]),
        _ => String::new(),
    };
    let launchers = LAUNCHERS
        .map(|path| format!(" (literal \"{path}\")"))
        .concat();
    let rules = format!(
        "(version 1)(allow default)(deny file-write*)\
         (allow file-write* (subpath \"/dev\") (subpath \"/private/tmp\") (subpath \"/private/var/folders\"){}{beside})\
         (deny file-write*{}{})\
         (deny file-read* file-write*{})\
         (deny appleevent-send)(deny process-exec{launchers})",
        each("subpath", &open),
        each("subpath", &shut),
        each("literal", &held),
        each("subpath", &secret),
    );
    let mut all = params;
    all.extend(["-p".into(), rules, program.to_string_lossy().into_owned()]);
    all.extend(args);
    Ok((SANDBOX.into(), all))
}

/// The words before a request with a free hand. `project` is the folder it is about.
pub(super) fn briefing(project: Option<&Path>) -> String {
    let folder = match project {
        Some(project) => project.join("free-hand").display().to_string(),
        None => format!("free-hand/ beside the {PROJECT_FILE} of the edit"),
    };
    format!(
        "The person turned Free hand on for this request. Where this differs from the VeeCut skill or AGENTS.md, this counts.\nYour work folder: {folder}\n\n{GUIDE}"
    )
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use crate::project::{Canvas, VideoKind};
    use std::process::Command;

    /// Runs `script` as an agent with a free hand would, and gives what it printed.
    fn run(ws: &Workspace, project: Option<&Path>, script: &str) -> String {
        let args = vec!["-c".to_owned(), script.to_owned()];
        let (program, args) =
            lock(ws, AgentKind::Codex, project, Path::new("/bin/sh"), args).unwrap();
        let output = Command::new(program)
            .args(args)
            .current_dir(&ws.root)
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout).into_owned()
            + &String::from_utf8_lossy(&output.stderr)
    }

    #[test]
    fn a_free_hand_cannot_change_recordings_other_edits_or_what_runs_later() {
        // A name with what would end a string in the rules.
        let dir = tempfile::Builder::new()
            .prefix("a \")(allow")
            .tempdir()
            .unwrap();
        let ws = Workspace::init(dir.path()).unwrap();
        let new = |name: &str| ws.create_project(name, VideoKind::default(), Canvas::new(90, 160));
        let (mine, _) = new("mine").unwrap();
        let (other, _) = new("other").unwrap();
        let shoot = ws.root.join("shoot/day one");
        std::fs::create_dir_all(&shoot).unwrap();
        let used = shoot.join("a.png");
        image::RgbImage::new(4, 4).save(&used).unwrap();
        let loaded = ws.load_project(&other).unwrap();
        let mut project = loaded.project;
        ws.add_asset(
            &mut project,
            &other,
            &used,
            crate::project::AssetRole::Image,
        )
        .unwrap();
        ws.save_project(&other, &project).unwrap();
        let recording = ws.root.join("inbox/talk.mp4");
        std::fs::write(&recording, "talk").unwrap();
        let before = |path: &Path| {
            std::fs::read(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
        };
        let picture = before(&used);
        let edit = before(&other.join(PROJECT_FILE));

        run(
            &ws,
            Some(&mine),
            &format!(
                "echo x > inbox/talk.mp4; echo x > INBOX/TALK.mp4; rm -f inbox/talk.mp4; mv inbox gone
                 ln inbox/talk.mp4 hard && echo x > hard; ln -s inbox soft; echo x > soft/talk.mp4
                 rm -rf shoot; mv shoot moved; echo x > 'shoot/day one/a.png'
                 rm -rf '{other}'; mv projects moved-projects
                 mkdir -p .claude; echo '{{}}' > .claude/settings.json; echo x >> AGENTS.md; echo x > .env
                 mv \"$PWD\" /private/tmp/veecut-free-hand-test-moved",
                other = other.display()
            ),
        );
        assert_eq!(before(&recording), b"talk");
        assert_eq!(before(&used), picture);
        assert_eq!(before(&other.join(PROJECT_FILE)), edit);
        assert!(!ws.root.join(".claude/settings.json").exists());
        assert!(!before(&ws.root.join(".env")).starts_with(b"x"));

        // Its own folder is free, and so is making another edit.
        let made = run(
            &ws,
            Some(&mine),
            &format!(
                "mkdir -p '{0}/free-hand/title' projects/new && echo ok > '{0}/free-hand/title/index.html' && cat '{0}/free-hand/title/index.html'",
                mine.display()
            ),
        );
        assert_eq!(made.trim(), "ok");
        assert!(ws.root.join("projects/new").is_dir());
    }

    #[test]
    fn a_free_hand_reads_no_keys_and_starts_nothing_outside_the_lock() {
        let dir = tempfile::tempdir().unwrap();
        let ws = Workspace::init(dir.path()).unwrap();
        std::fs::write(ws.root.join(".env"), "PEXELS_API_KEY=hidden-key\n").unwrap();
        let said = run(
            &ws,
            None,
            "cat .env; /usr/bin/open -h; /bin/launchctl version; /usr/bin/osascript -e '1'; ls ~/.ssh",
        );
        assert!(!said.contains("hidden-key"), "{said}");
        assert!(
            said.matches("Operation not permitted").count() >= 4,
            "{said}"
        );
        // The home folder is closed. The name is one nobody has.
        let name = format!("veecut-free-hand-{}", std::process::id());
        run(&ws, None, &format!("echo x > ~/{name}"));
        assert!(!dirs::home_dir().unwrap().join(name).exists());
    }

    /// The rules of a run of Claude, and what each of their names stands for.
    fn rules(ws: &Workspace) -> (String, Vec<String>) {
        let program = Path::new("/bin/sh");
        let (_, args) = lock(ws, AgentKind::Claude, None, program, Vec::new()).unwrap();
        let at = args.iter().position(|arg| arg == "-p").unwrap();
        (args[at + 1].clone(), args)
    }

    fn names(args: &[String], part: &str, path: &Path) -> bool {
        let path = path.canonicalize().unwrap_or(path.to_owned());
        let mut named = args.iter().filter_map(|arg| arg.split_once('='));
        named.any(|(name, value)| {
            Path::new(value) == path && part.contains(&format!("(param \"{name}\")"))
        })
    }

    #[test]
    fn a_renewed_sign_in_can_be_saved() {
        let dir = tempfile::tempdir().unwrap();
        let ws = Workspace::init(dir.path()).unwrap();
        let (rules, args) = rules(&ws);
        let allowed = rules
            .split("(allow file-write*")
            .nth(1)
            .and_then(|rest| rest.split("(deny").next())
            .unwrap();
        for own in [
            "Library/Keychains/login.keychain-db",
            ".claude",
            ".claude.json",
        ] {
            let path = dirs::home_dir().unwrap().join(own);
            assert!(names(&args, allowed, &path), "{own}");
        }
    }

    #[test]
    fn a_free_hand_cannot_change_the_settings_of_later_runs() {
        let dir = tempfile::tempdir().unwrap();
        let ws = Workspace::init(dir.path()).unwrap();
        let (rules, args) = rules(&ws);
        // The first of these closes everything, before the folders that are open.
        let locked = rules.split("(deny file-write*").nth(2).unwrap();
        for own in ["config.toml", "agent-config", "qwen-settings.json"] {
            assert!(names(&args, locked, &config::home().join(own)), "{own}");
        }
        let root = ws.root.canonicalize().unwrap();
        assert!(names(&args, locked, &root.join(".qwen")));
    }
}
