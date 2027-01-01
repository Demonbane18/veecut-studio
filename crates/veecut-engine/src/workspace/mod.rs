//! The user's editing folder: inbox, outbox, projects, style, rules, skills, history and undo.

use std::collections::HashSet;
use std::fmt;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};

use crate::agent::{in_agent_run, run_project};
use crate::fsutil;
use crate::media;
use crate::ops::{self, Op};
use crate::project::{
    Access, Asset, AssetKind, AssetRole, Canvas, PROJECT_FILE, Project, VideoKind,
};
use crate::style::{RULES_HEADER, Style};

pub mod harness;
pub mod relink;

/// The file that marks a workspace root.
const MARKER: &str = ".veecut/workspace.toml";
/// Undo snapshots kept per project.
const HISTORY_KEEP: usize = 50;
/// In the folder of an edit that is not saved yet. The program that makes it holds its lock.
const BEGUN: &str = ".begun";
/// Sidecar file in each project folder whose lock lets one writer at a time touch the project.
const PROJECT_LOCK: &str = ".project.lock";

const GITIGNORE: &str = "inbox/\noutbox/\nprojects/*/.cache/\nprojects/*/.project.lock\nprojects/*/media/\n.env\nmy-sounds/\nfootage/\n.veecut/beats/\n.veecut/find/\n.veecut/skills.lock\n.veecut/agent-config/\n.veecut/higgsfield-jobs.json\n.veecut/higgsfield-jobs.lock\n.veecut/higgsfield-download.lock\n";

const ENV_TEMPLATE: &str = "# Optional keys for VeeCut. This file is never committed or shown.\n# Free Groq key for fast transcription: https://console.groq.com/keys\n# GROQ_API_KEY=\n# Raises GitHub's rate limit for skill installs.\n# GITHUB_TOKEN=\n# Free Pexels key: adds Pexels photos and videos to `veecut find`. https://www.pexels.com/api/\n# PEXELS_API_KEY=\n# Your own keys for voices that run at Google or ElevenLabs. They get your script and may charge you.\n# GEMINI_VOICE_KEY=\n# ELEVENLABS_API_KEY=\n";

/// A VeeCut workspace folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Workspace {
    pub root: PathBuf,
}

/// Automatic outbox names, grouped by purpose. Drafts and test sections share a counter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ExportName {
    Draft(u64),
    Section(u64),
    Final,
    /// One a person exported under a name of its own, in the order they were made.
    Named(u64),
}

/// Where a project notes the [`ExportName::Named`] ones. Copies of the project leave it behind.
const EXPORTED: &str = ".veecut/exports.json";

impl ExportName {
    /// Parse from the right so a project named `talk-v2` or `talk-final` keeps its full slug.
    pub fn from_stem(stem: &str) -> Option<(&str, Self)> {
        let section = stem.strip_suffix("-section");
        let stem = section.unwrap_or(stem);
        let stem = match stem.rsplit_once('-') {
            Some((base, "9x16" | "16x9" | "4x5" | "1x1")) => base,
            _ => stem,
        };
        let (slug, version) = stem.rsplit_once('-')?;
        if slug.is_empty() {
            return None;
        }
        if version == "final" && section.is_none() {
            return Some((slug, Self::Final));
        }
        let number = version.strip_prefix('v')?;
        if number.starts_with('0') || !number.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let n = number.parse().ok()?;
        Some((
            slug,
            if section.is_some() {
                Self::Section(n)
            } else {
                Self::Draft(n)
            },
        ))
    }

    fn parse(slug: &str, file: &std::ffi::OsStr) -> Option<Self> {
        let stem = file.to_str()?.strip_suffix(".mp4")?;
        if !stem.starts_with(slug) {
            return None;
        }
        let (owner, kind) = Self::from_stem(stem)?;
        (owner == slug).then_some(kind)
    }
}

/// A project as read from disk.
#[derive(Clone, Debug, PartialEq)]
pub struct Loaded {
    pub project: Project,
    /// Whether this build may save it.
    pub access: Access,
    /// SHA-256 of the bytes read; pass it to `save_project_if` as `base`.
    pub revision: [u8; 32],
}

/// A save refused because `project.json` changed on disk after the caller read it, for example
/// an agent's edit that landed while Studio held unsaved changes. Travels inside
/// `anyhow::Error`; find it with `error.downcast_ref::<Conflict>()`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
    /// The project file that changed.
    pub path: PathBuf,
}

/// Names the file and the way out.
impl fmt::Display for Conflict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} changed on disk after it was loaded; reload it before saving",
            self.path.display()
        )
    }
}

/// Lets the conflict travel inside `anyhow::Error`.
impl std::error::Error for Conflict {}

/// A save or edit refused because `project.json` has a key this build does not know, which
/// saving would drop. Travels inside `anyhow::Error`; find it with
/// `error.downcast_ref::<ReadOnly>()`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadOnly {
    /// The project file.
    pub path: PathBuf,
    /// The JSON pointer of the first key that would be dropped, for example `/tracks/1/items/0/glow`.
    pub field: String,
}

/// Names the file, the key and the way out.
impl fmt::Display for ReadOnly {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} has {}, which this version of VeeCut does not know and would drop when saving. Update VeeCut to change this project, or remove that key by hand if it is a mistake.",
            self.path.display(),
            self.field
        )
    }
}

/// Lets the refusal travel inside `anyhow::Error`.
impl std::error::Error for ReadOnly {}

impl Workspace {
    /// Creates the workspace layout in `root`. Safe to run again: it never overwrites the user's
    /// style, rules, `.env` or `.gitignore`, keeps their own text in AGENTS.md, CLAUDE.md,
    /// GEMINI.md and opencode.json, and refreshes the built-in skill.
    pub fn init(root: &Path) -> Result<Workspace> {
        let root =
            std::path::absolute(root).with_context(|| format!("resolving {}", root.display()))?;
        let ws = Workspace { root };
        for dir in [
            ".veecut",
            "inbox",
            "outbox",
            "projects",
            "my-sounds/music",
            "my-sounds/sfx",
            ".agents/skills",
            ".claude/skills",
        ] {
            let dir = ws.root.join(dir);
            fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
        }
        write_new(
            &ws.root.join(MARKER),
            "# Marks this folder as a VeeCut workspace.\nversion = 1\n",
        )?;
        if !ws.style_path().exists() {
            Style::default().save(&ws.style_path())?;
        }
        write_new(&ws.rules_path(), RULES_HEADER)?;
        write_new(&ws.root.join(".env"), ENV_TEMPLATE)?;
        write_new(&ws.root.join(".gitignore"), GITIGNORE)?;
        harness::write(&ws)?;
        Ok(ws)
    }

    /// The workspace holding `start`, found by walking up to the folder with `.veecut/workspace.toml`.
    pub fn open(start: &Path) -> Result<Workspace> {
        let start =
            std::path::absolute(start).with_context(|| format!("resolving {}", start.display()))?;
        match start.ancestors().find(|dir| dir.join(MARKER).is_file()) {
            Some(root) => Ok(Workspace {
                root: root.to_path_buf(),
            }),
            None => bail!(
                "{} is not inside a VeeCut workspace. Go to the folder of your videos, or name it with --workspace. `veecut init` makes a new workspace.",
                start.display()
            ),
        }
    }

    pub fn inbox(&self) -> PathBuf {
        self.root.join("inbox")
    }

    pub fn outbox(&self) -> PathBuf {
        self.root.join("outbox")
    }

    /// Downloaded found material (`veecut fetch`), never edited after download.
    pub fn footage(&self) -> PathBuf {
        self.root.join("footage")
    }

    pub fn projects(&self) -> PathBuf {
        self.root.join("projects")
    }

    pub fn style_path(&self) -> PathBuf {
        self.root.join("my-style.toml")
    }

    pub fn rules_path(&self) -> PathBuf {
        self.root.join("my-rules.md")
    }

    /// Skill folders: `.agents/skills` (OpenCode, Codex, Gemini) and `.claude/skills` (Claude Code).
    pub fn skill_dirs(&self) -> [PathBuf; 2] {
        [
            self.root.join(".agents/skills"),
            self.root.join(".claude/skills"),
        ]
    }

    /// A place VeeCut may write an output file to (a frame, a contact sheet, a render): refused
    /// when `path` is a folder or a link to nothing; is, or sits inside, `inbox/`, `.veecut/` or a
    /// skill root; is a file in `my-sounds/` already; is a project's `project.json` or transcript,
    /// or sits in its history; is `my-style.toml`, `my-rules.md`, `skills.lock.json`, `.env`,
    /// `.gitignore` or a file harness wiring writes; or is a file a project in this workspace uses
    /// as an asset. Links are followed first, and names compare without case, as macOS and Windows
    /// treat them. The error names the path and why.
    pub fn check_output(&self, path: &Path) -> Result<()> {
        let real = resolve_output(path)?;
        if real.is_dir() {
            bail!(
                "{} is a folder; give a file name inside it instead",
                path.display()
            );
        }
        let refuse = |why: String| {
            let given = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
            let place = if folded(&given) == folded(&real) {
                String::new()
            } else {
                format!(" (which is {})", plain(&real).display())
            };
            Err(anyhow::anyhow!(
                "refusing to write to {}{place}: {why}. Choose another file, for example in outbox/.",
                path.display()
            ))
        };
        let out = folded(&real);
        let inside = |dir: &Path| out.starts_with(folded(&resolved(dir)));
        let folders = [
            (
                self.inbox(),
                "it is inside inbox/, where recordings wait to be edited",
            ),
            (
                self.root.join(".veecut"),
                "it is inside .veecut/, the workspace's own files",
            ),
        ];
        let skill_dirs = self
            .skill_dirs()
            .map(|dir| (dir, "it is inside a skills folder"));
        for (dir, why) in folders.into_iter().chain(skill_dirs) {
            if inside(&dir) {
                return refuse(why.into());
            }
        }
        if real.exists() && inside(&self.root.join("my-sounds")) {
            return refuse("it is one of the sounds in my-sounds/".into());
        }
        let files = [
            "my-style.toml",
            "my-rules.md",
            crate::skills::LOCK_FILE,
            ".env",
            ".gitignore",
        ];
        for name in files.into_iter().chain(harness::files()) {
            if out == folded(&resolved(&self.root.join(name))) {
                return refuse(format!("it is the workspace's {name}"));
            }
        }
        // ponytail: reads every project.json on each call; keep an asset index if workspaces grow
        // to hundreds of projects.
        for entry in read_dir_or_empty(&self.projects())? {
            let (dir, slug) = (entry.path(), entry.file_name());
            let slug = slug.to_string_lossy();
            let folder = folded(&resolved(&dir));
            if out.starts_with(folder.join(".history")) {
                return refuse(format!("it is in the undo history of project {slug}"));
            }
            if out.parent() == Some(folder.as_path())
                && let Some(name) = out.file_name().and_then(|name| name.to_str())
                && (name == PROJECT_FILE
                    || name.starts_with("transcript") && name.ends_with(".json"))
            {
                return refuse(format!("it is the {name} of project {slug}"));
            }
            for (id, file) in asset_files(&dir) {
                if out == folded(&resolved(&file)) {
                    return refuse(format!("it is {id}, a file project {slug} uses"));
                }
            }
        }
        Ok(())
    }

    /// Whether words may be read from the text file `path`. They end up on the screen, in what an
    /// agent reads and at the company whose voice says them. [`read_words`] has the rules for
    /// everybody; an agent's file also has to be in this workspace.
    pub fn check_words(&self, path: &Path) -> Result<()> {
        words_file(path)?;
        self.check_agent_file(path)
    }

    /// Refuses a file outside this workspace, links followed, that an agent wants to use. A
    /// person may use any.
    pub(crate) fn check_agent_file(&self, path: &Path) -> Result<()> {
        if in_agent_run()
            && !path
                .canonicalize()
                .with_context(|| format!("reading {}", path.display()))?
                .starts_with(self.root.canonicalize()?)
        {
            bail!(
                "{} is outside this workspace; agents can only use files inside it",
                path.display()
            );
        }
        Ok(())
    }

    /// A new, saved project in `projects/<slug>/`. The slug is the name plus today's date, with
    /// `-2`, `-3`... when taken. The workspace style is not applied; see [`Style::apply_to`].
    pub fn create_project(
        &self,
        name: &str,
        kind: VideoKind,
        canvas: Canvas,
    ) -> Result<(PathBuf, Project)> {
        let project = Project::new(or_untitled(name), kind, canvas);
        let dir = self.new_project_dir(&project.name)?;
        self.save_project(&dir, &project)?;
        Ok((dir, project))
    }

    /// [`Workspace::create_project`] for work that takes a while. The folder is no project until
    /// somebody saves one in it, and [`Workspace::take_back`] removes it when the program that
    /// makes it is ended before.
    pub fn begin_project(
        &self,
        name: &str,
        kind: VideoKind,
        canvas: Canvas,
    ) -> Result<(Begun, Project)> {
        self.take_back();
        let project = Project::new(or_untitled(name), kind, canvas);
        loop {
            let dir = self.new_project_dir(&project.name)?;
            let file = dir.join(BEGUN);
            let lock = fsutil::lock(&file)?;
            // Another program can take the folder for a left one before it is locked.
            if file.exists() {
                let lock = lock.map(Arc::new);
                return Ok((Begun { lock, dir }, project));
            }
        }
    }

    /// Removes the folders of edits whose program was ended in the middle. True while somebody
    /// still makes one.
    pub fn take_back(&self) -> bool {
        let mut busy = false;
        for entry in read_dir_or_empty(&self.projects()).into_iter().flatten() {
            let dir = entry.path();
            let begun = fs::OpenOptions::new().write(true).open(dir.join(BEGUN));
            let Ok(lock) = begun.map(|file| file.try_lock()) else {
                continue;
            };
            match lock {
                Ok(()) if !dir.join(PROJECT_FILE).exists() => {
                    let _ = fs::remove_dir_all(dir);
                }
                Err(fs::TryLockError::WouldBlock) => busy = true,
                _ => {}
            }
        }
        busy
    }

    /// A new empty folder in `projects/` named for `name` and today's date, with `-2`, `-3`...
    /// when taken.
    fn new_project_dir(&self, name: &str) -> Result<PathBuf> {
        let today = chrono::Local::now();
        let slug = slugify(name);
        // "Vlog, Dec 25" says the day already.
        let day = slugify(&today.format("-%b-%-d").to_string());
        let slug = slug.strip_suffix(&format!("-{day}")).unwrap_or(&slug);
        let base = format!("{slug}-{}", today.format("%Y-%m-%d"));
        let projects = self.projects();
        fs::create_dir_all(&projects)
            .with_context(|| format!("creating {}", projects.display()))?;
        let mut n = 1;
        let dir = loop {
            let slug = if n == 1 {
                base.clone()
            } else {
                format!("{base}-{n}")
            };
            let dir = projects.join(slug);
            match fs::create_dir(&dir) {
                Ok(()) => break dir,
                Err(e) if e.kind() == ErrorKind::AlreadyExists => n += 1,
                Err(e) => return Err(e).with_context(|| format!("creating {}", dir.display())),
            }
        };
        // The new folder is an entry in `projects/`; flush it so the project survives a power cut.
        fsutil::sync_dir(&projects);
        Ok(dir)
    }

    /// Copies the project in `dir` to a new folder in `projects/` named `name`: the project file
    /// and the other files it keeps (transcripts, face data), without its undo history, notes or
    /// lock, and of its caches only the files it shows. Media stays where it is; asset paths that leave the project folder are
    /// rewritten for the new folder. A project this build may not save is copied byte for byte
    /// and keeps its name. Returns the new folder.
    pub fn copy_project(&self, dir: &Path, name: &str) -> Result<PathBuf> {
        self.copy_as(dir, name, false)
    }

    /// A separate project for readers of formats 1 to 3. Only the source history of
    /// individual style parts is omitted. Never downgrade an unknown field or feature.
    pub fn copy_project_for_v3(&self, dir: &Path, name: &str) -> Result<PathBuf> {
        self.copy_as(dir, name, true)
    }

    fn copy_as(&self, dir: &Path, name: &str, for_v3: bool) -> Result<PathBuf> {
        let mut loaded = self.load_project(dir)?;
        if for_v3 {
            if let Access::ReadOnly { field } = &loaded.access {
                bail!(
                    "Cannot make a copy for older editors without losing {field}. Make a regular copy instead."
                );
            }
            if !loaded.project.style_parts.is_empty() {
                crate::ops::apply(
                    &mut loaded.project,
                    &crate::ops::Op::Set {
                        path: "/style_parts".into(),
                        value: serde_json::json!({}),
                    },
                )?;
            }
            if loaded.project.save_version() > 3 {
                bail!("This project uses features that require a newer editor.");
            }
        }
        let name = match name.trim() {
            "" if for_v3 => format!("{} (older editors)", loaded.project.name),
            "" => format!("{} copy", loaded.project.name),
            n => n.to_owned(),
        };
        // A folder that holds projects/ (a workspace root saved as a project) would copy its own
        // copy forever.
        let real = |path: &Path| fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if real(&self.projects()).starts_with(real(dir)) {
            bail!(
                "{} holds the workspace's projects folder; copy a project folder instead",
                dir.display()
            );
        }
        let target = self.new_project_dir(&name)?;
        let copied = (|| -> Result<()> {
            for entry in fs::read_dir(dir)? {
                let entry = entry?;
                let file_name = entry.file_name();
                let text = file_name.to_string_lossy();
                // Only the project's own state stays behind; hidden folders of media the
                // project uses are copied with it.
                let state = [".history", ".cache", ".veecut", ".project.lock"]
                    .contains(&text.as_ref())
                    || text.starts_with(".preview-");
                if state || file_name == PROJECT_FILE {
                    continue;
                }
                copy_tree(&entry.path(), &target.join(&file_name))?;
            }
            // Of the caches only what the edit shows: the shapes of people who were cut out.
            // A project from somebody else can name any path, and its folders can be links.
            let cache = real(dir).join(".cache");
            for asset in &loaded.project.assets {
                let (from, to) = (dir.join(&asset.path), target.join(&asset.path));
                let mut parts = asset.path.components();
                let plain = parts.all(|part| matches!(part, std::path::Component::Normal(_)));
                if plain && from.is_file() && real(&from).starts_with(&cache) {
                    fs::create_dir_all(to.parent().unwrap_or(&target))?;
                    fs::copy(&from, &to).with_context(|| format!("copying {}", from.display()))?;
                }
            }
            let file = target.join(PROJECT_FILE);
            match loaded.access {
                Access::ReadWrite => {
                    let mut project = loaded.project;
                    project.name = name;
                    for asset in &mut project.assets {
                        let leaves = asset.path.is_relative()
                            && asset.path.components().next()
                                == Some(std::path::Component::ParentDir);
                        if leaves {
                            asset.path = self.stored_path(&target, &dir.join(&asset.path))?;
                        }
                    }
                    project.save(&file)?;
                }
                Access::ReadOnly { .. } => {
                    fs::copy(dir.join(PROJECT_FILE), &file)?;
                }
            }
            fsutil::sync_dir(&target);
            Ok(())
        })();
        if let Err(error) = copied {
            let _ = fs::remove_dir_all(&target);
            return Err(error.context(format!("copying {}", dir.display())));
        }
        Ok(target)
    }

    /// Probes `file` and adds it as `asset-N`, importing any adjacent `.source.json` provenance.
    /// Files inside the workspace stay relative to the project folder, so the workspace can move
    /// to another folder or computer. Does not save.
    pub fn add_asset(
        &self,
        project: &mut Project,
        project_dir: &Path,
        file: &Path,
        role: AssetRole,
    ) -> Result<String> {
        let file =
            std::path::absolute(file).with_context(|| format!("resolving {}", file.display()))?;
        let info = media::probe(&file)?;
        let source = crate::footage::source_for(&file)?;
        let path = self.stored_path(project_dir, &file)?;
        let id = project.new_id("asset");
        project.assets.push(Asset {
            id: id.clone(),
            path,
            kind: info.kind,
            role,
            duration: info.duration,
            width: info.width,
            height: info.height,
            fps: info.fps,
            has_audio: info.has_audio,
        });
        if let Some(source) = source {
            project.sources.insert(id.clone(), source);
        }
        Ok(id)
    }

    /// The asset of `file` in the project, added through the Editor API when it is new.
    pub(crate) fn asset_for(
        &self,
        project: &mut Project,
        project_dir: &Path,
        file: &Path,
        role: AssetRole,
    ) -> Result<String> {
        let file = fs::canonicalize(file).with_context(|| format!("reading {}", file.display()))?;
        let known = project
            .assets
            .iter()
            .find(|a| fs::canonicalize(project_dir.join(&a.path)).ok().as_ref() == Some(&file));
        if let Some(asset) = known {
            return Ok(asset.id.clone());
        }
        let mut staged = project.clone();
        let id = self.add_asset(&mut staged, project_dir, &file, role)?;
        ops::apply_all(
            project,
            &[
                Op::Set {
                    path: "/assets".into(),
                    value: serde_json::to_value(&staged.assets)?,
                },
                Op::Set {
                    path: "/sources".into(),
                    value: serde_json::to_value(&staged.sources)?,
                },
            ],
        )?;
        Ok(id)
    }

    /// How a project in `project_dir` records the absolute `file`: relative to the project
    /// folder when both are inside the workspace, so the workspace can move, else absolute.
    pub(crate) fn stored_path(&self, project_dir: &Path, file: &Path) -> Result<PathBuf> {
        let project_dir = std::path::absolute(project_dir)?;
        // Compared by real location: a workspace reached through a link (macOS's /tmp is
        // /private/tmp) and a file named by its canonical path are still the same folder.
        let real = |path: &Path| fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let (root, dir, real_file) = (real(&self.root), real(&project_dir), real(file));
        Ok(if real_file.starts_with(&root) && dir.starts_with(&root) {
            relative(&dir, &real_file)
        } else {
            file.to_path_buf()
        })
    }

    /// Reads `project.json` once: the project, whether this build may save it, and the digest of
    /// the exact bytes read, which [`Workspace::save_project_if`] takes as `base`. A file that
    /// cannot be opened, including one with a value no render can use, fails as in
    /// [`Project::load`], with its path and the JSON pointer of the value.
    pub fn load_project(&self, project_dir: &Path) -> Result<Loaded> {
        let file = project_dir.join(PROJECT_FILE);
        let bytes =
            fs::read(&file).with_context(|| format!("reading project {}", file.display()))?;
        let (project, access) = parse_checked(&file, &bytes)?;
        Ok(Loaded {
            project,
            access,
            revision: sha256(&bytes),
        })
    }

    /// Writes `project.json`, first copying the previous version into `.history/` (newest 50 kept).
    /// A save that changes nothing is skipped; any real change clears the redo steps. Fails with
    /// [`ReadOnly`] when the file on disk has a key this build would drop.
    pub fn save_project(&self, project_dir: &Path, project: &Project) -> Result<()> {
        self.save_project_if(project_dir, project, None)?;
        Ok(())
    }

    /// [`Workspace::save_project`] that never overwrites an edit the caller has not seen: `base`
    /// is the SHA-256 of the `project.json` bytes the caller loaded or last saved. When the file
    /// holds other bytes, and not already the ones being saved, the save fails with [`Conflict`]
    /// and writes nothing; `None` saves over whatever is there. Either way a file with a key this
    /// build does not know is refused with [`ReadOnly`], and one with a newer project version
    /// with the upgrade message, so no save strips a newer VeeCut's data. The project's lock is
    /// held from the read to the write. Returns the SHA-256 of the saved file, the next `base`.
    pub fn save_project_if(
        &self,
        project_dir: &Path,
        project: &Project,
        base: Option<&[u8; 32]>,
    ) -> Result<[u8; 32]> {
        fs::create_dir_all(project_dir)
            .with_context(|| format!("creating {}", project_dir.display()))?;
        let _lock = lock_project(project_dir)?;
        save_locked(project_dir, project, base)
    }

    /// Loads the project, runs `f` on it and saves the result under the project's lock, so no
    /// other writer's edit can land in between and be lost. A file this build may not save fails
    /// with [`ReadOnly`] before `f` runs, and nothing is saved when `f` fails. The lock is not
    /// reentrant: `f` must not save, undo, redo or edit this project itself.
    pub fn edit_project<T>(
        &self,
        project_dir: &Path,
        f: impl FnOnce(&mut Project) -> Result<T>,
    ) -> Result<T> {
        let _lock = lock_project(project_dir)?;
        let file = project_dir.join(PROJECT_FILE);
        refuse_link(&file)?;
        let read = || {
            let bytes =
                fs::read(&file).with_context(|| format!("reading project {}", file.display()))?;
            let (project, access) = parse_checked(&file, &bytes)?;
            Ok((bytes, project, access))
        };
        // A program that only reads the file is in the way of a save, not of an edit that changes
        // nothing. What one has half written is no project yet, and is waited for.
        let (bytes, mut project, access) = read().or_else(|_| fsutil::when_free(&file, read))?;
        if let Access::ReadOnly { field } = access {
            return Err(ReadOnly { path: file, field }.into());
        }
        let out = f(&mut project)?;
        // Still compared: a writer that takes no lock (an older VeeCut) may have saved meanwhile.
        save_locked(project_dir, &project, Some(&sha256(&bytes)))?;
        Ok(out)
    }

    /// The project's undo snapshots, oldest first.
    pub fn snapshots(&self, project_dir: &Path) -> Result<Vec<PathBuf>> {
        snapshots(&project_dir.join(".history"))
    }

    /// Restores the newest snapshot. The replaced version becomes a redo step.
    pub fn undo(&self, project_dir: &Path) -> Result<Project> {
        let _lock = lock_project(project_dir)?;
        let history = project_dir.join(".history");
        step(project_dir, &history, &history.join("redo"), "undo")
    }

    /// How many undos bring back `before`, the bytes of the `project.json` at an earlier time. None
    /// when that version is no longer among the undo steps.
    pub fn undos_to(&self, project_dir: &Path, before: &[u8]) -> Result<Option<usize>> {
        if fs::read(project_dir.join(PROJECT_FILE))? == before {
            return Ok(Some(0));
        }
        let steps = self.snapshots(project_dir)?.into_iter().rev();
        let mut steps = steps.map(|step| fs::read(step).is_ok_and(|bytes| bytes == before));
        Ok(steps.position(|same| same).map(|at| at + 1))
    }

    /// Brings back the version the last undo replaced.
    pub fn redo(&self, project_dir: &Path) -> Result<Project> {
        let _lock = lock_project(project_dir)?;
        let history = project_dir.join(".history");
        step(project_dir, &history.join("redo"), &history, "redo")
    }

    /// (slug, folder) of every project, most recently saved first.
    pub fn list_projects(&self) -> Result<Vec<(String, PathBuf)>> {
        let mut found = Vec::new();
        for entry in read_dir_or_empty(&self.projects())? {
            let dir = entry.path();
            let Ok(meta) = fs::metadata(dir.join(PROJECT_FILE)) else {
                continue;
            };
            let slug = entry.file_name().to_string_lossy().into_owned();
            found.push((meta.modified().ok(), slug, dir));
        }
        found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        Ok(found
            .into_iter()
            .map(|(_, slug, dir)| (slug, dir))
            .collect())
    }

    /// The projects a sentence or an answer names, most recently saved first, and how many more
    /// there are.
    pub fn named_projects(&self) -> Result<(Vec<Called>, usize)> {
        const NAMED: usize = 10;
        let all = self.list_projects()?;
        let more = all.len().saturating_sub(NAMED);
        let named = all.into_iter().take(NAMED).map(Called::read);
        Ok((named.collect(), more))
    }

    /// The projects that fit `said`: every word of it is in the slug or in the name, best one after
    /// another, so "clip 1" fits `talk-clip-1-2026-12-25` and nothing else.
    fn fitting(&self, said: &str) -> Result<Vec<Called>> {
        let words = |name: &str| -> Vec<String> {
            let words = name.split(|c: char| !c.is_alphanumeric());
            let words = words.filter(|word| !word.is_empty());
            words.map(str::to_lowercase).collect()
        };
        let said = words(undated(said));
        if said.is_empty() {
            return Ok(Vec::new());
        }
        let (mut in_a_row, mut somewhere) = (Vec::new(), Vec::new());
        for project in self.list_projects()? {
            let called = Called::read(project);
            let names = [words(undated(&called.project)), words(&called.name)];
            if names
                .iter()
                .any(|name| name.windows(said.len()).any(|part| part == said))
            {
                in_a_row.push(called);
            } else if names
                .iter()
                .any(|name| said.iter().all(|word| name.contains(word)))
            {
                somewhere.push(called);
            }
        }
        Ok(match in_a_row.is_empty() {
            true => somewhere,
            false => in_a_row,
        })
    }

    /// Resolves a slug, project folder or `project.json` path. Relative paths may start at the
    /// current folder or workspace root. Without a selector, uses the project of the agent run this
    /// program belongs to, else the most recently saved one.
    pub fn resolve_project(&self, selector: Option<&str>) -> Result<PathBuf> {
        let Some(selector) = selector else {
            if let Some(dir) = run_project()
                && let Ok(dir) = self.checked_project_dir(dir)
            {
                return Ok(dir);
            }
            return self
                .list_projects()?
                .into_iter()
                .next()
                .map(|(_, dir)| dir)
                .context("no projects yet; run `veecut edit` first")
                .and_then(|dir| self.checked_project_dir(dir));
        };
        let path = Path::new(selector);
        if !selector.trim().is_empty() {
            for candidate in [
                self.projects().join(path),
                self.root.join(path),
                path.to_path_buf(),
            ] {
                let dir = if candidate
                    .file_name()
                    .is_some_and(|name| name == PROJECT_FILE)
                {
                    candidate.parent().unwrap_or(Path::new(".")).to_path_buf()
                } else {
                    candidate
                };
                if dir.join(PROJECT_FILE).is_file() {
                    return self.checked_project_dir(dir);
                }
            }
        }
        // Slugs end in the creation date (`my-edit-2026-12-11`), so the name alone finds a
        // project when only one carries it.
        let named: Vec<_> = self
            .list_projects()?
            .into_iter()
            .filter(|(slug, _)| undated(slug) == selector)
            .collect();
        if let [(_, dir)] = named.as_slice() {
            return self.checked_project_dir(dir.clone());
        }
        let fitting = self.fitting(selector)?;
        match fitting.as_slice() {
            [] => bail!(
                "there is no project {selector:?}. {}",
                self.projects_here()?
            ),
            [one] => bail!("there is no project {selector:?}. Did you mean {one}?"),
            several => bail!(
                "several projects fit {selector:?}: {}. Say which one.",
                listed(several, several.len().saturating_sub(10))
            ),
        }
    }

    /// Which projects there are, as a sentence.
    fn projects_here(&self) -> Result<String> {
        let (named, more) = self.named_projects()?;
        Ok(match named.is_empty() {
            true => "There are none yet; `veecut edit` makes the first one.".into(),
            false => format!("There are: {}.", listed(&named, more)),
        })
    }

    fn checked_project_dir(&self, dir: PathBuf) -> Result<PathBuf> {
        let dir = dir
            .canonicalize()
            .with_context(|| format!("resolving project {}", dir.display()))?;
        let owner = Workspace::open(&dir).ok();
        match owner {
            Some(owner) if owner.root.canonicalize()? == self.root.canonicalize()? => Ok(dir),
            // It works in one workspace, and a second one is nothing for it to make.
            _ if in_agent_run() => bail!(
                "{} is outside this workspace. {}",
                dir.display(),
                self.projects_here()?
            ),
            Some(owner) => bail!(
                "project {} belongs to another workspace ({}); select that workspace with --workspace, or omit --workspace and pass its project.json path with -p",
                dir.display(),
                owner.root.display()
            ),
            None => bail!(
                "{} is in no VeeCut workspace. A project belongs in projects/ of one, for example {}",
                dir.display(),
                self.projects().display()
            ),
        }
    }

    /// The most recently modified video file directly in `inbox/`.
    pub fn newest_inbox_video(&self) -> Option<PathBuf> {
        read_dir_or_empty(&self.inbox())
            .ok()?
            .into_iter()
            .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
            .map(|e| e.path())
            .filter(|p| media::kind_by_name(p) == Some(AssetKind::Video))
            .filter_map(|p| {
                Some((
                    fs::metadata(&p)
                        .ok()
                        .filter(|m| m.is_file())?
                        .modified()
                        .ok()?,
                    p,
                ))
            })
            .max_by(|a, b| a.0.cmp(&b.0))
            .map(|(_, p)| p)
    }

    /// Videos, pictures and sounds in `inbox/`, and in the folders right in it, that no project
    /// uses yet, by name.
    pub fn waiting(&self) -> Result<Vec<PathBuf>> {
        let mut used = HashSet::new();
        for (_, dir) in self.list_projects()? {
            // A project that does not open uses nothing.
            let Ok(Loaded { project, .. }) = self.load_project(&dir) else {
                continue;
            };
            let files = project.assets.iter().map(|a| project.asset_path(&dir, a));
            used.extend(files.filter_map(|file| fs::canonicalize(file).ok()));
        }
        let mut found = Vec::new();
        for entry in read_dir_or_empty(&self.inbox())? {
            let path = entry.path();
            if path.is_dir() {
                found.extend(read_dir_or_empty(&path)?.iter().map(fs::DirEntry::path));
            } else {
                found.push(path);
            }
        }
        found.retain(|path| {
            let hidden = path
                .file_name()
                .is_none_or(|name| name.to_string_lossy().starts_with('.'));
            !hidden
                && media::kind_by_name(path).is_some()
                && fs::canonicalize(path).is_ok_and(|file| !used.contains(&file))
        });
        found.sort();
        Ok(found)
    }

    /// This project's drafts, section tests and named finals, in numeric order per group.
    pub fn project_exports(&self, slug: &str) -> Result<Vec<(ExportName, PathBuf)>> {
        let mut exports = Vec::new();
        for entry in read_dir_or_empty(&self.outbox())? {
            if let Some(version) = ExportName::parse(slug, &entry.file_name())
                && entry.file_type()?.is_file()
            {
                exports.push((version, entry.path()));
            }
        }
        let noted = noted_exports(&self.projects().join(slug));
        // The list comes with the project, so it can name a program. Only a video is one of these.
        let video = |path: &Path| {
            let file = fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file());
            file && path.extension().is_some_and(|end| end == "mp4")
        };
        for (n, path) in (1..).zip(noted) {
            if video(&path) && exports.iter().all(|(_, known)| *known != path) {
                exports.push((ExportName::Named(n), path));
            }
        }
        exports.sort_unstable();
        Ok(exports)
    }

    /// Notes that `video` was exported from the project in `dir`, for [`Self::project_exports`]:
    /// a name of its own does not say so.
    pub fn note_export(&self, dir: &Path, video: &Path) -> Result<()> {
        let mut noted = noted_exports(dir);
        noted.retain(|old| old != video);
        noted.push(video.to_owned());
        let stored = noted.iter().map(|path| self.stored_path(dir, path));
        let stored = stored.collect::<Result<Vec<_>>>()?;
        let file = dir.join(EXPORTED);
        fs::create_dir_all(file.parent().expect("in a folder"))?;
        fsutil::write_atomic(&file, &serde_json::to_vec_pretty(&stored)?)
    }

    /// All automatically named shapes share one sequence. Even a link or a directory
    /// occupies its name, but is not a video we should report to a user.
    pub fn next_draft_path(&self, slug: &str) -> Result<PathBuf> {
        let outbox = self.outbox();
        let mut last = 0;
        for entry in read_dir_or_empty(&outbox)? {
            if let Some(ExportName::Draft(n) | ExportName::Section(n)) =
                ExportName::parse(slug, &entry.file_name())
            {
                last = last.max(n);
            }
        }
        let next = last
            .checked_add(1)
            .context("No draft number left. Choose a different output name.")?;
        Ok(outbox.join(format!("{slug}-v{next}.mp4")))
    }
}

/// The videos [`Workspace::note_export`] noted, oldest first. A list nobody can read is an empty one.
fn noted_exports(dir: &Path) -> Vec<PathBuf> {
    let noted = fs::read(dir.join(EXPORTED)).unwrap_or_default();
    let noted: Vec<PathBuf> = serde_json::from_slice(&noted).unwrap_or_default();
    noted
        .iter()
        .map(|path| relink::lexical(&dir.join(path)))
        .collect()
}

/// The words in a text file: a script, lines or lyrics. A hidden file is refused, also behind a
/// link: `.env` has the person's keys. So is a link in a workspace that leads out of it, because a
/// workspace can come from somebody else.
pub fn read_words(path: &Path) -> Result<String> {
    const MOST: u64 = 1 << 20;
    let bytes = fsutil::read_up_to(&words_file(path)?, MOST)?;
    let words = String::from_utf8(bytes).ok();
    let words =
        words.with_context(|| format!("{} is not a plain text file (UTF-8)", path.display()))?;
    let lyrics = path.extension().unwrap_or_default();
    if !lyrics.eq_ignore_ascii_case("lrc") {
        return Ok(words);
    }
    // `[ti:The song]` and the like say what the song is. Nobody sings them.
    let about = |line: &str| {
        let tag = line.trim().strip_prefix('[');
        let tag = tag.and_then(|line| line.strip_suffix(']')?.split_once(':'));
        tag.is_some_and(|(name, _)| !name.starts_with(|c: char| c.is_ascii_digit()))
    };
    let sung = words.split_inclusive('\n').filter(|line| !about(line));
    Ok(sung.collect())
}

/// The file behind `path`, once [`read_words`] may read it.
fn words_file(path: &Path) -> Result<PathBuf> {
    let reading = || format!("reading {}", path.display());
    let given = std::path::absolute(path).with_context(reading)?;
    let real = path.canonicalize().with_context(reading)?;
    let root = match Workspace::open(path) {
        Ok(ws) => Some(ws.root.canonicalize()?),
        Err(_) => None,
    };
    let inside = root.as_ref().and_then(|root| real.strip_prefix(root).ok());
    if let (Some(root), None, Some(folder)) = (&root, inside, given.parent())
        // A folder may be on another disk: people link those themselves.
        && folder.canonicalize().with_context(reading)?.starts_with(root)
    {
        bail!(
            "{} is a link that leads out of the workspace; put the file itself there",
            path.display()
        );
    }
    let hidden = |name: &std::ffi::OsStr| name.to_string_lossy().starts_with('.');
    let secret = match inside {
        // `.git` can hold a password.
        Some(inside) => inside.iter().any(hidden),
        // A link may lead into such a folder.
        None => (real.iter()).any(|name| hidden(name) && !given.iter().any(|shown| shown == name)),
    };
    if secret || given.file_name().is_some_and(hidden) {
        bail!(
            "{} is a hidden file, and those can hold keys. Put the words in a file of their own.",
            path.display()
        );
    }
    Ok(real)
}

/// Takes the project's lock (see [`fsutil::lock`]) for one save, edit, undo or redo. A lock that
/// cannot be taken is an error, returned before anything is read or changed.
fn lock_project(project_dir: &Path) -> Result<Option<fs::File>> {
    fsutil::lock(&project_dir.join(PROJECT_LOCK))
}

/// Refuses a linked `project.json`. Saves and undo replace directory entries, so accepting a
/// link would silently detach this project from its target; history requires a real project file.
fn refuse_link(file: &Path) -> Result<()> {
    if let Ok(target) = fs::read_link(file) {
        bail!(
            "{} is a link to {}. VeeCut saves, undoes and redoes only a real project.json; replace the link with a copy of that file.",
            file.display(),
            target.display()
        );
    }
    Ok(())
}

/// `path` as a write will reach it: absolute, with every link followed. Folders that do not exist
/// yet are taken as written, as a write that creates them would. A link to nothing is an error
/// that names the link, since writing through it would create a file somewhere else.
fn resolve_output(path: &Path) -> Result<PathBuf> {
    use std::path::Component;
    let absolute =
        std::path::absolute(path).with_context(|| format!("resolving {}", path.display()))?;
    let mut real = PathBuf::new();
    let mut exists = true;
    for part in absolute.components() {
        match part {
            Component::Prefix(_) | Component::RootDir => real.push(part),
            Component::CurDir => {}
            Component::ParentDir => {
                real.pop();
            }
            Component::Normal(name) => {
                real.push(name);
                if !exists {
                    continue;
                }
                match fs::symlink_metadata(&real) {
                    Ok(meta) if meta.file_type().is_symlink() => match real.canonicalize() {
                        Ok(target) => real = target,
                        Err(error) => {
                            let target = fs::read_link(&real).unwrap_or_default();
                            let why = if error.kind() == ErrorKind::NotFound {
                                "which does not exist".to_string()
                            } else {
                                format!("which cannot be followed ({error})")
                            };
                            bail!(
                                "{} is a link to {}, {why}. Point it at a real file, or choose another path.",
                                real.display(),
                                target.display()
                            );
                        }
                    },
                    Ok(_) => {}
                    Err(error) if error.kind() == ErrorKind::NotFound => exists = false,
                    Err(error) => {
                        return Err(error).with_context(|| format!("checking {}", real.display()));
                    }
                }
            }
        }
    }
    // A folder can have a second spelling that is not a link: a short name on Windows
    // (`RUNNER~1`), another case on macOS. The deepest part that exists has one true spelling,
    // and every path is compared in it, or a protected file is missed under its other name.
    let mut base = real.clone();
    let mut tail = Vec::new();
    loop {
        if let Ok(mut canonical) = base.canonicalize() {
            canonical.extend(tail.iter().rev());
            return Ok(canonical);
        }
        match base.file_name().map(ToOwned::to_owned) {
            Some(name) if base.pop() => tail.push(name),
            _ => return Ok(real),
        }
    }
}

/// [`resolve_output`] for a place being protected: a link to nothing protects the link itself.
fn resolved(path: &Path) -> PathBuf {
    resolve_output(path).unwrap_or_else(|_| path.to_path_buf())
}

/// `path` without the `\\?\` that Windows puts before a resolved path, so it reads and compares
/// as the plain path.
fn plain(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    PathBuf::from(
        text.replacen(r"\\?\UNC\", r"\\", 1)
            .replacen(r"\\?\", "", 1),
    )
}

/// [`plain`] in lower case, for comparing names the way macOS and Windows do. On a file system
/// that tells case apart this also refuses a few harmless names, and lets no protected one
/// through.
fn folded(path: &Path) -> PathBuf {
    PathBuf::from(plain(path).to_string_lossy().to_lowercase())
}

/// (id, file) of every asset in the `project.json` of `project_dir`, read without validating, so
/// the media of a project that fails to load stays protected too.
fn asset_files(project_dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(bytes) = fs::read(project_dir.join(PROJECT_FILE)) else {
        return Vec::new();
    };
    let Ok(json) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return Vec::new();
    };
    json["assets"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|asset| {
            let file = project_dir.join(asset["path"].as_str()?);
            Some((asset["id"].as_str().unwrap_or("an asset").to_string(), file))
        })
        .collect()
}

/// The bytes of `file`, or `None` when there is no project yet. Any other read error stands: a
/// file that exists but cannot be read must not be replaced without its undo step.
fn read_project(file: &Path) -> Result<Option<Vec<u8>>> {
    match fs::read(file) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("reading project {}", file.display())),
    }
}

/// The project in `bytes`, read from `file`, and whether this build may save it.
fn parse_checked(file: &Path, bytes: &[u8]) -> Result<(Project, Access)> {
    let text = std::str::from_utf8(bytes)
        .with_context(|| format!("{} is not a valid VeeCut project", file.display()))?;
    Project::from_json_checked(file, text)
}

/// [`Workspace::save_project_if`] for a caller that holds the project's lock. The previous
/// version becomes an undo step before the new one is written, and redo is cleared only after,
/// so a failed save leaves the project and both stacks as they were. While another program has the
/// file open this waits, and then reads and compares it again.
fn save_locked(project_dir: &Path, project: &Project, base: Option<&[u8; 32]>) -> Result<[u8; 32]> {
    let file = project_dir.join(PROJECT_FILE);
    refuse_link(&file)?;
    let json = project.to_json()?;
    let digest = sha256(json.as_bytes());
    if fs::read(&file).is_ok_and(|now| now == json.as_bytes()) {
        return Ok(digest);
    }
    let history = project_dir.join(".history");
    // Kept from one try to the next: a virus scanner looks at every new file, and is done with these
    // some time.
    let mut new: Option<tempfile::TempPath> = None;
    let mut undo = UndoStep::default();
    let saved = fsutil::when_free(&file, || {
        let old = read_project(&file)?;
        if old.as_deref() == Some(json.as_bytes()) {
            return Ok(digest);
        }
        if let Some(base) = base
            && old.as_deref().map(sha256).as_ref() != Some(base)
        {
            return Err(Conflict { path: file.clone() }.into());
        }
        if let Some(text) = old.as_deref().and_then(|old| std::str::from_utf8(old).ok())
            && let Some(field) = Project::dropped_on_save(&file, text)?
        {
            let path = file.clone();
            return Err(ReadOnly { path, field }.into());
        }
        let new: &Path = match &mut new {
            Some(new) => new,
            none => none.insert(fsutil::next_version(&file, json.as_bytes())?),
        };
        if fsutil::in_use(new) {
            return Err(fsutil::in_the_way()).context(format!("saving {}", file.display()));
        }
        undo.keep(&history, old.as_deref(), &file)?;
        swap(new, &file, old.as_deref()).with_context(|| format!("saving {}", file.display()))?;
        fsutil::sync_dir(project_dir);
        if old.is_some() {
            // The save is done and every version is still on disk, so a failure from here on leaves at
            // most a stale redo step or an extra old snapshot, and the next save tries both again.
            let _ = fs::remove_dir_all(history.join("redo"));
            let _ = prune(&history);
        }
        Ok(digest)
    });
    if saved.is_err() {
        undo.take_out();
    }
    saved
}

/// The snapshot of the version that a save or an undo replaces. Such a change can take several
/// tries, and has one step all the same: a step that a virus scanner holds cannot be removed, so it
/// is used again.
#[derive(Default)]
struct UndoStep(Option<(Vec<u8>, PathBuf)>);

impl UndoStep {
    /// Has `old`, the bytes of the project `file`, as the newest snapshot in `dir`, and no other of
    /// this change.
    fn keep(&mut self, dir: &Path, old: Option<&[u8]>, file: &Path) -> Result<()> {
        if self.0.as_ref().map(|(of, _)| &of[..]) != old {
            self.take_out();
            if let Some(old) = old {
                self.0 = Some((old.to_vec(), add_snapshot(dir, old, file)?));
            }
        }
        Ok(())
    }

    /// For a change that did not happen.
    fn take_out(&mut self) {
        if let Some((_, step)) = self.0.take() {
            let _ = fsutil::once_free(|| fs::remove_file(&step));
        }
    }
}

/// Gives `new` the name of the project `file`, which held `seen` when the caller read it. Writing the
/// undo step took a while, so it looks again before every try: for a file that has changed the caller
/// begins again.
fn swap(new: &Path, file: &Path, seen: Option<&[u8]>) -> Result<()> {
    let same = || match fs::read(file) {
        Ok(bytes) => Ok(Some(&bytes[..]) == seen),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(seen.is_none()),
        Err(error) => Err(error),
    };
    Ok(fsutil::rename_now(new, file, same)?)
}

fn sha256(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

/// Puts the newest readable snapshot in `from` back as project.json, after adding the current
/// version to `to`. The snapshot moves back with one rename, so a failure leaves the project and
/// both stacks as they were. Snapshots that cannot be opened (not a project, or holding a value
/// `Project::validate` refuses) are skipped and kept, so a damaged one cannot hide the older ones;
/// the error names them when nothing readable is left. Like a save, it refuses to replace a
/// project from a newer VeeCut or one with a key this build does not know; a damaged project.json
/// is replaced, since undo is how it is recovered. While another program has the file open this waits
/// and begins again, so what that one wrote becomes the step to go back to, and never half of it.
fn step(project_dir: &Path, from: &Path, to: &Path, what: &str) -> Result<Project> {
    let file = project_dir.join(PROJECT_FILE);
    refuse_link(&file)?;
    fsutil::ensure_writable(&file)?;
    let mut pushed = UndoStep::default();
    let done = fsutil::when_free(&file, || {
        step_now(project_dir, &file, from, (to, &mut pushed), what)
    });
    if done.is_err() {
        pushed.take_out();
    }
    done
}

fn step_now(
    project_dir: &Path,
    file: &Path,
    from: &Path,
    (to, pushed): (&Path, &mut UndoStep),
    what: &str,
) -> Result<Project> {
    let current = read_project(file)?;
    if let Some(text) = current
        .as_deref()
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        && let Some(field) = Project::dropped_on_save(file, text)?
    {
        let path = file.to_path_buf();
        return Err(ReadOnly { path, field }.into());
    }
    let mut damaged = Vec::new();
    let mut found = None;
    for snapshot in snapshots(from)?.into_iter().rev() {
        let bytes = fs::read(&snapshot)
            .with_context(|| format!("reading undo snapshot {}", snapshot.display()))?;
        let parsed = std::str::from_utf8(&bytes)
            .with_context(|| format!("{} is not a valid VeeCut project", snapshot.display()))
            .and_then(|text| Project::from_json(&snapshot, text));
        match parsed {
            Ok(project) => {
                found = Some((snapshot, project));
                break;
            }
            Err(error) => damaged.push(format!("{error:#}")),
        }
    }
    let Some((snapshot, project)) = found else {
        if damaged.is_empty() {
            bail!("nothing to {what} in {}", project_dir.display());
        }
        bail!(
            "nothing to {what} in {}: {}",
            project_dir.display(),
            damaged.join("; ")
        );
    };
    pushed.keep(to, current.as_deref(), file)?;
    swap(&snapshot, file, current.as_deref())
        .with_context(|| format!("restoring {}", file.display()))?;
    fsutil::sync_dir(project_dir);
    fsutil::sync_dir(from);
    let _ = prune(to);
    Ok(project)
}

/// Snapshot files (`000001.json`, ...) oldest first.
fn snapshots(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut found: Vec<(u64, PathBuf)> = read_dir_or_empty(dir)?
        .into_iter()
        .filter_map(|e| {
            let n = e
                .file_name()
                .to_str()?
                .strip_suffix(".json")?
                .parse()
                .ok()?;
            Some((n, e.path()))
        })
        .collect();
    found.sort();
    Ok(found.into_iter().map(|(_, p)| p).collect())
}

/// Adds `bytes` to `dir` as its newest undo snapshot and returns its path. It gets the
/// permissions of `project`, the file it is a version of, and is written like a save, so an
/// interrupted write never leaves a damaged numbered file.
fn add_snapshot(dir: &Path, bytes: &[u8], project: &Path) -> Result<PathBuf> {
    let created: Vec<PathBuf> = dir
        .ancestors()
        .take_while(|folder| !folder.exists())
        .map(Path::to_path_buf)
        .collect();
    fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    // A new folder is an entry in its parent; flush that too, so the snapshot survives a power cut.
    for folder in &created {
        if let Some(parent) = folder.parent() {
            fsutil::sync_dir(parent);
        }
    }
    let next = snapshots(dir)?
        .last()
        .and_then(|p| p.file_stem()?.to_str()?.parse::<u64>().ok())
        .unwrap_or(0)
        + 1;
    let target = dir.join(format!("{next:06}.json"));
    fsutil::write_atomic_like(&target, bytes, project)
        .with_context(|| format!("saving undo snapshot {}", target.display()))?;
    Ok(target)
}

/// Deletes the oldest snapshots in `dir` beyond the newest [`HISTORY_KEEP`].
fn prune(dir: &Path) -> Result<()> {
    let existing = snapshots(dir)?;
    let over = existing.len().saturating_sub(HISTORY_KEEP);
    for old in &existing[..over] {
        fs::remove_file(old).with_context(|| format!("pruning {}", old.display()))?;
    }
    Ok(())
}

fn read_dir_or_empty(dir: &Path) -> Result<Vec<fs::DirEntry>> {
    match fs::read_dir(dir) {
        Ok(entries) => Ok(entries.filter_map(Result::ok).collect()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e).with_context(|| format!("reading {}", dir.display())),
    }
}

/// Writes `text` only when `path` does not exist yet.
fn write_new(path: &Path, text: &str) -> Result<()> {
    use std::io::Write;
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
    {
        Ok(mut f) => f
            .write_all(text.as_bytes())
            .with_context(|| format!("writing {}", path.display())),
        Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(e).with_context(|| format!("creating {}", path.display())),
    }
}

/// Copies a file, or a folder and everything in it, to `to`. Links are not followed or copied.
fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    let kind = fs::symlink_metadata(from)?.file_type();
    if kind.is_symlink() {
        return Ok(());
    }
    if kind.is_dir() {
        fs::create_dir_all(to).with_context(|| format!("creating {}", to.display()))?;
        for entry in fs::read_dir(from).with_context(|| format!("reading {}", from.display()))? {
            let entry = entry?;
            copy_tree(&entry.path(), &to.join(entry.file_name()))?;
        }
    } else {
        fs::copy(from, to).with_context(|| format!("copying to {}", to.display()))?;
    }
    Ok(())
}

/// The folder of an edit that is being made.
#[derive(Clone, Debug)]
pub struct Begun {
    lock: Option<Arc<fs::File>>,
    pub dir: PathBuf,
}

impl Begun {
    /// The project is saved, so the folder stays.
    pub fn done(self) {
        drop(self.lock);
        let _ = fs::remove_file(self.dir.join(BEGUN));
    }
}

fn or_untitled(name: &str) -> &str {
    match name.trim() {
        "" => "Untitled",
        name => name,
    }
}

/// A project by its folder in `projects/`, which every command takes, and by the name a person gave
/// it. That one can change while the folder keeps its own.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct Called {
    pub project: String,
    pub name: String,
}

impl Called {
    fn read((slug, dir): (String, PathBuf)) -> Self {
        #[derive(serde::Deserialize)]
        struct Named {
            name: String,
        }
        // One that does not open still has its folder.
        let text = fs::read(dir.join(PROJECT_FILE)).ok();
        let named = text.and_then(|text| serde_json::from_slice::<Named>(&text).ok());
        let name = named.map_or_else(|| slug.clone(), |named| named.name);
        Self {
            project: slug,
            name,
        }
    }
}

/// The folder, and the name when that says something else.
impl fmt::Display for Called {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.project)?;
        match self.project.starts_with(&slugify(&self.name)) {
            true => Ok(()),
            false => write!(f, " ({:?})", self.name),
        }
    }
}

/// "a, b and 14 more", where `more` of them are not in the list or at its end.
fn listed(projects: &[Called], more: usize) -> String {
    let shown: Vec<String> = projects.iter().take(10).map(Called::to_string).collect();
    match more {
        0 => shown.join(", "),
        more => format!("{} and {more} more", shown.join(", ")),
    }
}

/// A slug without the day it ends with, `talk` of `talk-2026-12-25` and of `talk-2026-12-25-2`.
fn undated(slug: &str) -> &str {
    let is_day = |at: &usize| {
        let day = slug[*at..].as_bytes();
        let digits = |part: &[u8]| part.iter().all(u8::is_ascii_digit);
        day.len() >= 11
            && day[5] == b'-'
            && day[8] == b'-'
            && digits(&day[1..5])
            && digits(&day[6..8])
            && digits(&day[9..11])
    };
    let mut dashes = slug.match_indices('-').map(|(at, _)| at);
    dashes.find(is_day).map_or(slug, |at| &slug[..at])
}

/// Lowercase ASCII words joined by dashes, at most 40 characters; `video` when nothing is left.
pub fn slugify(name: &str) -> String {
    let mut slug = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    slug.truncate(40);
    let slug = slug.trim_end_matches('-');
    if slug.is_empty() {
        "video".into()
    } else {
        slug.into()
    }
}

/// `to` written relative to the folder `from` (both absolute and sharing a root).
pub(crate) fn relative(from: &Path, to: &Path) -> PathBuf {
    let from: Vec<_> = from.components().collect();
    let to: Vec<_> = to.components().collect();
    let common = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    let mut out = PathBuf::new();
    for _ in common..from.len() {
        out.push("..");
    }
    out.extend(&to[common..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn an_export_with_a_name_of_its_own_belongs_to_its_project() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(&tmp.path().join("videos")).unwrap();
        let kind = VideoKind::default();
        let make = |name| ws.create_project(name, kind, Canvas::vertical()).unwrap().0;
        let (one, other) = (make("Trip"), make("Trip"));
        let slug = |dir: &Path| dir.file_name().unwrap().to_str().unwrap().to_owned();
        let outbox = ws.outbox();
        for name in ["Trip.mp4", "Trip 2.mp4", "Trip 3.mp4"] {
            fs::write(outbox.join(name), b"x").unwrap();
        }
        ws.note_export(&one, &outbox.join("Trip 2.mp4")).unwrap();
        ws.note_export(&one, &outbox.join("Trip.mp4")).unwrap();
        ws.note_export(&other, &outbox.join("Trip 3.mp4")).unwrap();
        let named = |ws: &Workspace, dir: &Path| -> Vec<String> {
            let exports = ws.project_exports(&slug(dir)).unwrap();
            let names = exports.iter().map(|(_, path)| path.file_stem().unwrap());
            names
                .map(|name| name.to_str().unwrap().to_owned())
                .collect()
        };
        assert_eq!(named(&ws, &one), ["Trip 2", "Trip"]);
        assert_eq!(named(&ws, &other), ["Trip 3"]);
        // A copy made nothing yet, and a file that is gone is no export.
        let copy = ws.copy_project(&one, "Trip again").unwrap();
        assert!(named(&ws, &copy).is_empty());
        fs::remove_file(outbox.join("Trip.mp4")).unwrap();
        // The workspace can move.
        let moved = tmp.path().join("moved");
        fs::rename(&ws.root, &moved).unwrap();
        let ws = Workspace { root: moved };
        assert_eq!(named(&ws, &one), ["Trip 2"]);
    }

    #[test]
    fn project_selectors_accept_slugs_folders_and_project_files() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace {
            root: tmp.path().to_path_buf(),
        };
        fs::create_dir_all(ws.root.join(".veecut")).unwrap();
        fs::write(ws.root.join(MARKER), "version = 1\n").unwrap();
        let dir = ws.projects().join("my-edit");
        fs::create_dir_all(&dir).unwrap();
        Project::new("My edit", VideoKind::default(), Canvas::new(1080, 1920))
            .save(&dir.join(PROJECT_FILE))
            .unwrap();
        let expected = dir.canonicalize().unwrap();
        for selector in [
            "my-edit".to_string(),
            "projects/my-edit".into(),
            "projects/my-edit/project.json".into(),
            dir.display().to_string(),
            dir.join(PROJECT_FILE).display().to_string(),
        ] {
            assert_eq!(
                ws.resolve_project(Some(&selector)).unwrap(),
                expected,
                "{selector}"
            );
        }
        assert_eq!(
            ws.resolve_project(None).unwrap().canonicalize().unwrap(),
            expected
        );
        fs::write(dir.join("other.json"), "{}").unwrap();
        for selector in ["", "missing", "projects/my-edit/other.json"] {
            let error = ws.resolve_project(Some(selector)).unwrap_err().to_string();
            assert!(error.contains("There are: my-edit."), "{error}");
        }
    }

    #[test]
    fn a_project_that_is_not_found_is_answered_with_those_that_fit() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(tmp.path()).unwrap();
        let refused = |said: &str| ws.resolve_project(Some(said)).unwrap_err().to_string();
        assert!(refused("talk").contains("none yet"), "{}", refused("talk"));
        let save = |slug: &str, name: &str| {
            Project::new(name, VideoKind::default(), Canvas::new(1080, 1920))
                .save(&ws.projects().join(slug).join(PROJECT_FILE))
                .unwrap();
        };
        for n in 1..=3 {
            let name = format!("talk clip {n}");
            save(&format!("talk-clip-{n}-2026-12-25"), &name);
        }
        save("img-0130-2026-12-25", "Our Trip");
        for (said, one) in [
            ("clip 1", "talk-clip-1-2026-12-25"),
            ("Talk Clip 3", "talk-clip-3-2026-12-25"),
            ("talk-clip-2-2026-12-24", "talk-clip-2-2026-12-25"),
            ("clip 2 talk", "talk-clip-2-2026-12-25"),
            ("our trip", "img-0130-2026-12-25 (\"Our Trip\")"),
        ] {
            let error = refused(said);
            assert!(error.contains(&format!("Did you mean {one}?")), "{error}");
        }
        // Three fit, and a day is no clip number.
        let error = refused("talk");
        assert!(
            error.starts_with("several") && error.contains("clip-3"),
            "{error}"
        );
        for n in 4..=20 {
            save(&format!("other-{n}-2026-12-25"), &format!("Other {n}"));
        }
        let error = refused("clip 25");
        assert!(error.ends_with(" and 11 more."), "{error}");
        assert_eq!(error.matches("2026-12-25").count(), 10, "{error}");
    }

    #[test]
    fn a_project_name_without_its_date_finds_the_only_match() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(tmp.path()).unwrap();
        let save = |slug: &str| {
            let dir = ws.projects().join(slug);
            fs::create_dir_all(&dir).unwrap();
            Project::new(slug, VideoKind::default(), Canvas::new(1080, 1920))
                .save(&dir.join(PROJECT_FILE))
                .unwrap();
            dir.canonicalize().unwrap()
        };
        let talk = save("talk-2026-12-11");
        save("talk-short-2026-12-11");
        assert_eq!(ws.resolve_project(Some("talk")).unwrap(), talk);
        // "talk" must not reach a different name that merely starts with it.
        assert!(ws.resolve_project(Some("talk-sh")).is_err());
        save("talk-2026-12-12");
        let error = ws.resolve_project(Some("talk")).unwrap_err().to_string();
        assert!(
            error.contains("talk-2026-12-11") && error.contains("talk-2026-12-12"),
            "{error}"
        );
    }

    /// The other program lets nobody replace the file while it writes: half at once, the rest later.
    #[cfg(windows)]
    #[test]
    fn what_another_program_writes_during_the_wait_is_never_lost() {
        use std::io::Write;
        use std::os::windows::fs::OpenOptionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(tmp.path()).unwrap();
        let kind = VideoKind::Podcast;
        let (dir, mut ours) = ws
            .create_project("ours", kind, Canvas::landscape())
            .unwrap();
        let file = dir.join(PROJECT_FILE);
        let on_disk = || Project::load(&file).unwrap().name;
        let theirs = |name: &str| {
            let mut project = Project::load(&file).unwrap();
            project.name = name.into();
            let json = project.to_json().unwrap().into_bytes();
            let mut options = fs::OpenOptions::new();
            let mut open = options.write(true).share_mode(3).open(&file).unwrap();
            open.set_len(0).unwrap();
            let (begin, rest) = json.split_at(json.len() / 2);
            open.write_all(begin).unwrap();
            let rest = rest.to_vec();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(500));
                open.write_all(&rest).unwrap();
            })
        };

        let base = ws.load_project(&dir).unwrap().revision;
        ours.name = "ours 1".into();
        let writing = theirs("theirs 1");
        let error = ws.save_project_if(&dir, &ours, Some(&base)).unwrap_err();
        writing.join().unwrap();
        assert!(error.downcast_ref::<Conflict>().is_some(), "{error:#}");
        assert_eq!(on_disk(), "theirs 1");

        let writing = theirs("theirs 2");
        ws.save_project(&dir, &ours).unwrap();
        writing.join().unwrap();
        assert_eq!(on_disk(), "ours 1");

        // Undo goes back to what was saved over, and what they write now can be brought back.
        let writing = theirs("theirs 3");
        assert_eq!(ws.undo(&dir).unwrap().name, "theirs 2");
        writing.join().unwrap();
        let writing = theirs("theirs 4");
        assert_eq!(ws.redo(&dir).unwrap().name, "theirs 3");
        writing.join().unwrap();
        assert_eq!(ws.undo(&dir).unwrap().name, "theirs 4");

        let writing = theirs("theirs 5");
        ws.edit_project(&dir, |project| {
            project.name.push_str(" and ours");
            Ok(())
        })
        .unwrap();
        writing.join().unwrap();
        assert_eq!(on_disk(), "theirs 5 and ours");
        let left = fs::read_dir(&dir).unwrap().flatten();
        let mut left = left.map(|entry| entry.file_name().to_string_lossy().into_owned());
        assert!(!left.any(|name| name.ends_with(".tmp")));

        // One that only reads the file is in the way of a change, and not of none.
        let steps = ws.snapshots(&dir).unwrap();
        let mut options = fs::OpenOptions::new();
        let reader = options.read(true).share_mode(3).open(&file).unwrap();
        let start = std::time::Instant::now();
        ws.edit_project(&dir, |_| Ok(())).unwrap();
        ws.save_project(&dir, &ws.load_project(&dir).unwrap().project)
            .unwrap();
        assert!(start.elapsed() < std::time::Duration::from_secs(1));
        assert!(ws.save_project(&dir, &ours).is_err());
        drop(reader);
        assert_eq!(ws.snapshots(&dir).unwrap(), steps);
    }

    #[test]
    fn a_change_that_takes_several_tries_has_one_undo_step() {
        let tmp = tempfile::tempdir().unwrap();
        let (dir, file) = (tmp.path().join(".history"), tmp.path().join(PROJECT_FILE));
        fs::write(&file, "one").unwrap();
        let held = || -> Vec<Vec<u8>> {
            let steps = snapshots(&dir).unwrap();
            steps.iter().map(|step| fs::read(step).unwrap()).collect()
        };
        let mut step = UndoStep::default();
        for _ in 0..3 {
            step.keep(&dir, Some(b"one"), &file).unwrap();
        }
        assert_eq!(held(), [b"one"]);
        // Another program saved meanwhile.
        step.keep(&dir, Some(b"two"), &file).unwrap();
        assert_eq!(held(), [b"two"]);
        step.take_out();
        assert!(held().is_empty());
    }

    #[test]
    fn undo_then_redo_walks_the_history() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(tmp.path()).unwrap();
        let (dir, mut project) = ws
            .create_project("My Talk!", VideoKind::Podcast, Canvas::landscape())
            .unwrap();
        assert!(
            dir.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("my-talk-")
        );
        assert!(ws.undo(&dir).is_err());
        for name in ["two", "three"] {
            project.name = name.into();
            ws.save_project(&dir, &project).unwrap();
            ws.save_project(&dir, &project).unwrap(); // unchanged: no extra undo step
        }
        assert_eq!(ws.undo(&dir).unwrap().name, "two");
        assert_eq!(ws.undo(&dir).unwrap().name, "My Talk!");
        assert!(ws.undo(&dir).is_err());
        assert_eq!(ws.redo(&dir).unwrap().name, "two");
        assert_eq!(ws.redo(&dir).unwrap().name, "three");
        assert!(ws.redo(&dir).is_err());
        assert_eq!(ws.undo(&dir).unwrap().name, "two");
        project.name = "four".into();
        ws.save_project(&dir, &project).unwrap();
        assert!(ws.redo(&dir).is_err(), "a new save clears redo");
        assert_eq!(Project::load(&dir.join(PROJECT_FILE)).unwrap().name, "four");
        assert_eq!(
            ws.list_projects().unwrap(),
            vec![(
                dir.file_name().unwrap().to_string_lossy().into_owned(),
                dir.clone()
            )]
        );
        assert_eq!(
            ws.next_draft_path("talk").unwrap(),
            ws.outbox().join("talk-v1.mp4")
        );
        fs::write(ws.outbox().join("talk-v3.mp4"), "").unwrap();
        assert_eq!(
            ws.next_draft_path("talk").unwrap(),
            ws.outbox().join("talk-v4.mp4")
        );
    }

    #[test]
    fn draft_numbers_include_shape_only_versions_but_not_another_edit_or_a_final() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(tmp.path()).unwrap();
        let out = ws.outbox();
        for other in [
            "talk-2-v99.mp4",
            "talk-v90-unknown.mp4",
            "talk-v42.mp4.tmp",
            "talk-v+9.mp4",
            "talk-v0.mp4",
            "talk-notes.txt",
            "talk-final-9x16.mp4",
            "talk-final-section.mp4",
            "talk-final-4x5-section.mp4",
            "talk-v99-unknown-section.mp4",
            "talk-v99-section-section.mp4",
            "talk-v99-section-4x5.mp4",
            "talk-v2-v90-4x5-section.mp4",
        ] {
            fs::write(out.join(other), []).unwrap();
        }
        for (i, shape) in ["9x16", "16x9", "4x5", "1x1"].iter().enumerate() {
            let n = i + 1;
            assert_eq!(
                ws.next_draft_path("talk").unwrap(),
                out.join(format!("talk-v{n}.mp4"))
            );
            fs::write(out.join(format!("talk-v{n}-{shape}.mp4")), []).unwrap();
        }
        fs::create_dir(out.join("talk-v5.mp4")).unwrap();
        assert_eq!(ws.next_draft_path("talk").unwrap(), out.join("talk-v6.mp4"));
        assert_eq!(ws.project_exports("talk").unwrap().len(), 5);
        fs::write(out.join("talk-v6-section.mp4"), []).unwrap();
        assert_eq!(ws.next_draft_path("talk").unwrap(), out.join("talk-v7.mp4"));
        assert!(
            ws.project_exports("talk")
                .unwrap()
                .contains(&(ExportName::Section(6), out.join("talk-v6-section.mp4")))
        );
        for (i, shape) in ["9x16", "16x9", "4x5", "1x1"].iter().enumerate() {
            let n = i + 7;
            fs::write(out.join(format!("talk-v{n}-{shape}-section.mp4")), []).unwrap();
            assert_eq!(
                ws.next_draft_path("talk").unwrap(),
                out.join(format!("talk-v{}.mp4", n + 1))
            );
        }
        assert_eq!(
            ws.next_draft_path("talk-v2").unwrap(),
            out.join("talk-v2-v91.mp4")
        );
        assert_eq!(ws.project_exports("talk").unwrap().len(), 10);
        fs::write(out.join(format!("talk-v{}.mp4", u64::MAX)), []).unwrap();
        assert!(ws.next_draft_path("talk").is_err());
    }

    #[test]
    fn undo_and_redo_never_replace_a_project_this_build_may_not_save() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(tmp.path()).unwrap();
        let (dir, mut project) = ws
            .create_project("Old", VideoKind::Podcast, Canvas::landscape())
            .unwrap();
        project.name = "two".into();
        ws.save_project(&dir, &project).unwrap();
        let file = dir.join(PROJECT_FILE);
        let steps = || snapshots(&dir.join(".history")).unwrap().len();
        let before = steps();
        // A newer VeeCut saved over it; an undo here would put an old snapshot over its work and
        // leave that work where this build's redo cannot reach it.
        let mut json: serde_json::Value =
            serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        let version = json["version"].clone();
        json["version"] = 99.into();
        let newer = serde_json::to_vec_pretty(&json).unwrap();
        fs::write(&file, &newer).unwrap();
        let error = format!("{:#}", ws.undo(&dir).unwrap_err());
        assert!(error.contains("newer VeeCut"), "{error}");
        assert_eq!(fs::read(&file).unwrap(), newer);
        assert_eq!(steps(), before);
        // A key this build does not know is refused the same way, by undo and by redo.
        json["version"] = version;
        json["from_a_newer_build"] = "kept".into();
        let unknown = serde_json::to_vec_pretty(&json).unwrap();
        fs::write(&file, &unknown).unwrap();
        for refused in [ws.undo(&dir), ws.redo(&dir)] {
            let error = refused.unwrap_err();
            assert!(error.downcast_ref::<ReadOnly>().is_some(), "{error:#}");
        }
        assert_eq!(fs::read(&file).unwrap(), unknown);
        assert_eq!(steps(), before);
        // A damaged project.json is still what undo recovers.
        fs::write(&file, "{ not a project").unwrap();
        assert_eq!(ws.undo(&dir).unwrap().name, "Old");
    }

    #[test]
    fn inbox_assets_get_paths_relative_to_the_project() {
        let Ok(ffmpeg) = media::ffmpeg() else { return };
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(tmp.path()).unwrap();
        let clip = ws.inbox().join("clip.mp4");
        let made = std::process::Command::new(ffmpeg)
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=64x64:duration=1",
                "-f",
                "lavfi",
                "-i",
                "sine=duration=1",
            ])
            .args(["-shortest", "-pix_fmt", "yuv420p"])
            .arg(&clip)
            .status()
            .unwrap();
        assert!(made.success());
        assert_eq!(ws.newest_inbox_video(), Some(clip.clone()));
        let (dir, mut project) = ws
            .create_project("a", VideoKind::Vlog, Canvas::vertical())
            .unwrap();
        let id = ws
            .add_asset(&mut project, &dir, &clip, AssetRole::Source)
            .unwrap();
        let asset = project.asset(&id).unwrap();
        assert_eq!(asset.path, Path::new("../../inbox/clip.mp4"));
        assert!(project.asset_path(&dir, asset).is_file());
        assert!(asset.has_audio && asset.duration > 0.9);
    }

    #[cfg(unix)]
    #[test]
    fn assets_stay_relative_when_the_workspace_is_reached_through_a_link() {
        let Ok(ffmpeg) = media::ffmpeg() else { return };
        let tmp = tempfile::tempdir().unwrap();
        let real = tmp.path().join("real");
        Workspace::init(&real).unwrap();
        let link = tmp.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        // Opened through the link, given the file by its canonical path, as an importer that
        // canonicalizes would.
        let ws = Workspace::init(&link).unwrap();
        let picture = real.join("footage").join("still.png");
        fs::create_dir_all(picture.parent().unwrap()).unwrap();
        let made = std::process::Command::new(ffmpeg)
            .args(["-v", "error", "-f", "lavfi", "-i", "color=c=red:s=16x16"])
            .args(["-frames:v", "1"])
            .arg(&picture)
            .status()
            .unwrap();
        assert!(made.success());
        let (dir, mut project) = ws
            .create_project("a", VideoKind::Explainer, Canvas::vertical())
            .unwrap();
        let canonical = fs::canonicalize(&picture).unwrap();
        let id = ws
            .add_asset(&mut project, &dir, &canonical, AssetRole::Broll)
            .unwrap();
        let asset = project.asset(&id).unwrap();
        assert_eq!(asset.path, Path::new("../../footage/still.png"));
        assert!(project.asset_path(&dir, asset).is_file());
    }

    #[test]
    fn a_project_from_somebody_else_reaches_no_file_outside_it() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(&tmp.path().join("videos")).unwrap();
        let thesis = tmp.path().join("thesis.docx");
        fs::write(&thesis, b"mine").unwrap();
        let asset = |id: &str, path: &str| Asset {
            id: id.into(),
            path: path.into(),
            kind: crate::project::AssetKind::Image,
            role: AssetRole::Mask,
            duration: 0.0,
            width: 64,
            height: 64,
            fps: 0.0,
            has_audio: false,
        };
        let (dir, mut project) = ws
            .create_project("Theirs", VideoKind::Vlog, Canvas::vertical())
            .unwrap();
        // Copied onto itself, a file is empty.
        project.assets = vec![asset("asset-1", ".cache/../../../../thesis.docx")];
        ws.save_project(&dir, &project).unwrap();
        fs::create_dir_all(dir.join(".cache")).unwrap();
        ws.copy_project(&dir, "").unwrap();
        assert_eq!(fs::read(&thesis).unwrap(), b"mine");
        // Files are named after an id.
        let ours = project.clone();
        project.assets = vec![asset("x/../../../thesis", "a.png")];
        project.save(&dir.join(PROJECT_FILE)).unwrap();
        assert!(ws.load_project(&dir).is_err());
        ours.save(&dir.join(PROJECT_FILE)).unwrap();
        // The list of exports can name a program, or a link that leads to one.
        let program = ws.outbox().join("Final cut.command");
        fs::write(&program, b"#!/bin/sh\n").unwrap();
        ws.note_export(&dir, &program).unwrap();
        #[cfg(unix)]
        {
            let link = ws.outbox().join("Final.mp4");
            std::os::unix::fs::symlink(&program, &link).unwrap();
            ws.note_export(&dir, &link).unwrap();
        }
        let slug = dir.file_name().unwrap().to_str().unwrap();
        assert!(ws.project_exports(slug).unwrap().is_empty());
    }

    #[test]
    fn a_copied_project_keeps_its_media_and_files_but_not_its_history() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(tmp.path()).unwrap();
        fs::write(ws.inbox().join("clip.mp4"), b"not decoded here").unwrap();
        let asset = |path: &str| Asset {
            id: "asset-1".into(),
            path: path.into(),
            kind: crate::project::AssetKind::Video,
            role: AssetRole::Source,
            duration: 1.0,
            width: 64,
            height: 64,
            fps: 30.0,
            has_audio: false,
        };
        let (dir, mut project) = ws
            .create_project("Talk", VideoKind::Vlog, Canvas::vertical())
            .unwrap();
        project.assets.push(asset("../../inbox/clip.mp4"));
        ws.save_project(&dir, &project).unwrap();
        fs::write(dir.join("transcript.json"), b"{}").unwrap();
        assert!(dir.join(".history").is_dir());
        // A blurred background is a mask among the caches, and the edit cannot do without it.
        let mask = Path::new(".cache/masks/who.mov");
        fs::create_dir_all(dir.join(".cache/masks")).unwrap();
        fs::write(dir.join(mask), b"shape").unwrap();
        fs::write(dir.join(".cache/loudness.json"), b"{}").unwrap();
        let mut person = asset(".cache/masks/who.mov");
        person.id = "asset-2".into();
        person.role = AssetRole::Mask;
        project.assets.push(person);
        ws.save_project(&dir, &project).unwrap();

        let copy = ws.copy_project(&dir, "").unwrap();
        assert_ne!(copy, dir);
        let copied = Project::load(&copy.join(PROJECT_FILE)).unwrap();
        assert_eq!(copied.name, "Talk copy");
        assert!(copied.asset_path(&copy, &copied.assets[0]).is_file());
        assert_eq!(fs::read(copy.join(mask)).unwrap(), b"shape");
        assert!(!copy.join(".cache/loudness.json").exists());
        assert!(copy.join("transcript.json").is_file());
        assert!(!copy.join(".history").exists());
        assert_eq!(Project::load(&dir.join(PROJECT_FILE)).unwrap().name, "Talk");

        // A project kept outside projects/ gets its media paths rewritten for the new folder.
        let outside = tmp.path().join("x/y/talk");
        fs::create_dir_all(&outside).unwrap();
        let mut far = project.clone();
        far.assets = vec![asset("../../../inbox/clip.mp4")];
        far.save(&outside.join(PROJECT_FILE)).unwrap();
        let copy = ws.copy_project(&outside, "Talk again").unwrap();
        let copied = Project::load(&copy.join(PROJECT_FILE)).unwrap();
        assert_eq!(copied.name, "Talk again");
        assert!(copied.asset_path(&copy, &copied.assets[0]).is_file());
        assert_eq!(copied.assets[0].path, Path::new("../../inbox/clip.mp4"));
    }

    #[test]
    fn compatible_copy_preserves_the_edit_and_refuses_unknown_fields_before_writing() {
        use crate::project::{AppliedStyle, Marker, StyleSource};
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(tmp.path()).unwrap();
        let (dir, mut project) = ws
            .create_project("Talk", VideoKind::Vlog, Canvas::vertical())
            .unwrap();
        project.style = Some(AppliedStyle {
            name: "base".into(),
            ..Default::default()
        });
        project.captions.size = 0.062;
        project.markers.push(Marker {
            at: 1.0,
            note: "Check this".into(),
            done: false,
            region: Some(crate::project::Rect {
                x: 0.1,
                y: 0.2,
                w: 0.3,
                h: 0.4,
            }),
            items: vec![],
            words: Vec::new(),
        });
        project.style_parts.insert(
            "captions".into(),
            StyleSource {
                id: "local/custom".into(),
                digest: None,
            },
        );
        ws.save_project(&dir, &project).unwrap();
        let path = dir.join(PROJECT_FILE);
        let original = fs::read(&path).unwrap();
        let regular = ws.copy_project(&dir, "unchanged").unwrap();
        let regular = Project::load(&regular.join(PROJECT_FILE)).unwrap();
        assert_eq!(regular.version, 4);
        assert_eq!(regular.style_parts, project.style_parts);

        let older = ws.copy_project_for_v3(&dir, "").unwrap();
        let copy = Project::load(&older.join(PROJECT_FILE)).unwrap();
        assert_eq!(copy.name, "Talk (older editors)");
        assert_eq!(copy.version, 3);
        assert!(copy.style_parts.is_empty());
        assert_eq!(copy.style, project.style);
        assert_eq!(copy.captions, project.captions);
        assert_eq!(copy.markers, project.markers);
        assert_eq!(fs::read(&path).unwrap(), original);
        assert!(!older.join(".history").exists());

        let mut unknown: serde_json::Value = serde_json::from_slice(&original).unwrap();
        unknown["future_setting"] = true.into();
        fs::write(&path, unknown.to_string()).unwrap();
        let before = ws.list_projects().unwrap().len();
        let err = ws.copy_project_for_v3(&dir, "not created").unwrap_err();
        assert!(err.to_string().contains("/future_setting"));
        assert_eq!(ws.list_projects().unwrap().len(), before);
        let normal = ws.copy_project(&dir, "").unwrap();
        assert_eq!(
            fs::read(normal.join(PROJECT_FILE)).unwrap(),
            fs::read(path).unwrap()
        );
    }

    #[test]
    fn a_copy_keeps_hidden_project_media_and_refuses_a_folder_holding_projects() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(tmp.path()).unwrap();
        let (dir, mut project) = ws
            .create_project("Talk", VideoKind::Vlog, Canvas::vertical())
            .unwrap();
        fs::create_dir_all(dir.join(".media")).unwrap();
        fs::write(dir.join(".media/clip.mp4"), b"not decoded here").unwrap();
        project.assets.push(Asset {
            id: "asset-1".into(),
            path: ".media/clip.mp4".into(),
            kind: crate::project::AssetKind::Video,
            role: AssetRole::Source,
            duration: 1.0,
            width: 64,
            height: 64,
            fps: 30.0,
            has_audio: false,
        });
        ws.save_project(&dir, &project).unwrap();
        let copy = ws.copy_project(&dir, "").unwrap();
        let copied = Project::load(&copy.join(PROJECT_FILE)).unwrap();
        assert!(copied.asset_path(&copy, &copied.assets[0]).is_file());
        assert!(!copy.join(".history").exists());

        // The workspace root saved as a project would copy its own copy forever.
        Project::new("root", VideoKind::Vlog, Canvas::vertical())
            .save(&ws.root.join(PROJECT_FILE))
            .unwrap();
        let before = ws.list_projects().unwrap().len();
        assert!(ws.copy_project(&ws.root, "").is_err());
        assert_eq!(ws.list_projects().unwrap().len(), before);
    }

    #[test]
    fn history_keeps_the_newest_fifty() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("p.json");
        fs::write(&file, "{}").unwrap();
        let dir = tmp.path().join("h");
        for _ in 0..HISTORY_KEEP + 3 {
            add_snapshot(&dir, b"{}", &file).unwrap();
            prune(&dir).unwrap();
        }
        let kept = snapshots(&dir).unwrap();
        assert_eq!(kept.len(), HISTORY_KEEP);
        assert!(kept[0].ends_with("000004.json"));
    }

    /// The project file and every file in both history folders, byte for byte.
    fn disk_state(dir: &Path) -> (Vec<u8>, Vec<(PathBuf, Vec<u8>)>) {
        let mut files = Vec::new();
        for stack in [dir.join(".history"), dir.join(".history/redo")] {
            for entry in read_dir_or_empty(&stack).unwrap() {
                if entry.file_type().unwrap().is_file() {
                    files.push((entry.path(), fs::read(entry.path()).unwrap()));
                }
            }
        }
        files.sort();
        (fs::read(dir.join(PROJECT_FILE)).unwrap(), files)
    }

    #[test]
    fn a_failed_save_after_undo_keeps_the_project_and_both_stacks() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(tmp.path()).unwrap();
        let (dir, mut project) = ws
            .create_project("a", VideoKind::Podcast, Canvas::landscape())
            .unwrap();
        let file = dir.join(PROJECT_FILE);
        project.name = "b".into();
        ws.save_project(&dir, &project).unwrap();
        assert_eq!(ws.undo(&dir).unwrap().name, "a");
        let before = disk_state(&dir);
        // A read-only project file stops the replacement after the undo step is staged.
        let writable = fs::metadata(&file).unwrap().permissions();
        let mut read_only = writable.clone();
        read_only.set_readonly(true);
        fs::set_permissions(&file, read_only).unwrap();
        project.name = "c".into();
        let failed = ws.save_project(&dir, &project);
        fs::set_permissions(&file, writable).unwrap();
        assert!(failed.is_err());
        assert_eq!(disk_state(&dir), before);

        ws.save_project(&dir, &project).unwrap();
        let kept = snapshots(&dir.join(".history")).unwrap();
        assert_eq!(kept.len(), 1, "one undo step for a, not one per attempt");
        assert_eq!(fs::read(&kept[0]).unwrap(), before.0);
        assert!(ws.redo(&dir).is_err(), "the save that landed cleared redo");
    }

    #[test]
    fn of_two_saves_from_one_revision_exactly_one_lands() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(tmp.path()).unwrap();
        let (dir, project) = ws
            .create_project("Talk", VideoKind::Podcast, Canvas::landscape())
            .unwrap();
        let file = dir.join(PROJECT_FILE);
        for round in 0..16 {
            // Like Studio and an agent that both loaded this revision, released together.
            let base = sha256(&fs::read(&file).unwrap());
            let start = std::sync::Barrier::new(2);
            let results = std::thread::scope(|scope| {
                let save = |writer: &str| {
                    let mut edit = project.clone();
                    edit.name = format!("{writer} {round}");
                    let (ws, dir, start) = (&ws, &dir, &start);
                    scope.spawn(move || {
                        start.wait();
                        ws.save_project_if(dir, &edit, Some(&base))
                    })
                };
                let (a, b) = (save("a"), save("b"));
                [a.join().unwrap(), b.join().unwrap()]
            });
            let landed: Vec<_> = results.iter().filter_map(|r| r.as_ref().ok()).collect();
            assert_eq!(landed.len(), 1, "round {round}: both saves landed");
            let refused = results.iter().find_map(|r| r.as_ref().err()).unwrap();
            assert_eq!(
                refused.downcast_ref::<Conflict>(),
                Some(&Conflict { path: file.clone() })
            );
            assert_eq!(*landed[0], sha256(&fs::read(&file).unwrap()));
            assert_eq!(snapshots(&dir.join(".history")).unwrap().len(), round + 1);
        }
    }

    #[test]
    fn edits_from_two_threads_all_land_with_their_own_snapshots() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(tmp.path()).unwrap();
        let (dir, _) = ws
            .create_project("Talk", VideoKind::Podcast, Canvas::landscape())
            .unwrap();
        std::thread::scope(|scope| {
            for writer in ["a", "b"] {
                let (ws, dir) = (&ws, &dir);
                scope.spawn(move || {
                    for i in 0..10 {
                        ws.edit_project(dir, |p| {
                            p.fonts.push(format!("{writer}{i}.ttf"));
                            Ok(())
                        })
                        .unwrap();
                    }
                });
            }
        });
        assert_eq!(
            Project::load(&dir.join(PROJECT_FILE)).unwrap().fonts.len(),
            20
        );
        let kept = snapshots(&dir.join(".history")).unwrap();
        assert_eq!(kept.len(), 20);
        assert!(kept[19].ends_with("000020.json"));
    }

    #[test]
    fn undo_waits_for_a_save_in_progress() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(tmp.path()).unwrap();
        let (dir, mut project) = ws
            .create_project("one", VideoKind::Podcast, Canvas::landscape())
            .unwrap();
        project.name = "two".into();
        let lock = lock_project(&dir)
            .unwrap()
            .expect("a local folder takes the lock");
        let about_to_lock = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            let undo = scope.spawn(|| {
                about_to_lock.wait();
                ws.undo(&dir)
            });
            about_to_lock.wait();
            save_locked(&dir, &project, None).unwrap();
            assert!(!undo.is_finished(), "undo ran while a save held the lock");
            drop(lock);
            // The undo saw the finished save: it takes back exactly that save.
            assert_eq!(undo.join().unwrap().unwrap().name, "one");
        });
        assert_eq!(ws.redo(&dir).unwrap().name, "two");
    }

    #[test]
    fn a_lock_that_cannot_be_made_stops_every_change() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(tmp.path()).unwrap();
        let (dir, mut project) = ws
            .create_project("one", VideoKind::Podcast, Canvas::landscape())
            .unwrap();
        let file = dir.join(PROJECT_FILE);
        let before = fs::read(&file).unwrap();
        // A folder where the lock file goes can be neither opened nor locked.
        fs::remove_file(dir.join(PROJECT_LOCK)).unwrap();
        fs::create_dir(dir.join(PROJECT_LOCK)).unwrap();
        project.name = "two".into();
        let error = ws.save_project(&dir, &project).unwrap_err();
        assert!(format!("{error:#}").contains(PROJECT_LOCK), "{error:#}");
        let mut ran = false;
        let edited = ws.edit_project(&dir, |_| {
            ran = true;
            Ok(())
        });
        assert!(edited.is_err() && !ran);
        assert!(ws.undo(&dir).is_err() && ws.redo(&dir).is_err());
        assert_eq!(fs::read(&file).unwrap(), before);
        assert!(!dir.join(".history").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_project_file_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(tmp.path()).unwrap();
        let (dir, mut project) = ws
            .create_project("one", VideoKind::Podcast, Canvas::landscape())
            .unwrap();
        project.name = "two".into();
        ws.save_project(&dir, &project).unwrap();
        let file = dir.join(PROJECT_FILE);
        let shared = tmp.path().join("shared.json");
        fs::rename(&file, &shared).unwrap();
        std::os::unix::fs::symlink(&shared, &file).unwrap();
        let before = fs::read(&shared).unwrap();
        project.name = "three".into();
        let results = [
            ws.save_project(&dir, &project),
            ws.edit_project(&dir, |_| Ok(())),
            ws.undo(&dir).map(drop),
            ws.redo(&dir).map(drop),
        ];
        for result in results {
            let error = format!("{:#}", result.unwrap_err());
            assert!(error.contains(&file.display().to_string()), "{error}");
        }
        assert!(fs::symlink_metadata(&file).unwrap().is_symlink());
        assert_eq!(fs::read(&shared).unwrap(), before);
        assert_eq!(snapshots(&dir.join(".history")).unwrap().len(), 1);
    }

    #[test]
    fn a_key_this_build_does_not_know_stops_saves_and_edits() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(tmp.path()).unwrap();
        let (dir, _) = ws
            .create_project("one", VideoKind::Podcast, Canvas::landscape())
            .unwrap();
        let file = dir.join(PROJECT_FILE);
        let mut json: serde_json::Value =
            serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        json["glow"] = serde_json::json!({ "radius": 0.2 });
        fs::write(&file, serde_json::to_vec_pretty(&json).unwrap()).unwrap();
        let before = fs::read(&file).unwrap();
        let refusal = ReadOnly {
            path: file.clone(),
            field: "/glow".into(),
        };
        let loaded = ws.load_project(&dir).unwrap();
        assert_eq!(
            loaded.access,
            Access::ReadOnly {
                field: refusal.field.clone()
            }
        );
        assert_eq!(loaded.revision, sha256(&before));
        let mut ran = false;
        let error = ws
            .edit_project(&dir, |_| {
                ran = true;
                Ok(())
            })
            .unwrap_err();
        assert_eq!(error.downcast_ref::<ReadOnly>(), Some(&refusal));
        assert!(!ran);
        let mut changed = loaded.project;
        changed.name = "two".into();
        for base in [None, Some(&loaded.revision)] {
            let error = ws.save_project_if(&dir, &changed, base).unwrap_err();
            assert_eq!(error.downcast_ref::<ReadOnly>(), Some(&refusal));
        }
        assert_eq!(fs::read(&file).unwrap(), before);
        assert!(!dir.join(".history").exists());
    }

    #[test]
    fn a_damaged_newest_snapshot_does_not_block_undo() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(tmp.path()).unwrap();
        let (dir, mut project) = ws
            .create_project("one", VideoKind::Podcast, Canvas::landscape())
            .unwrap();
        for name in ["two", "three"] {
            project.name = name.into();
            ws.save_project(&dir, &project).unwrap();
        }
        // Cut short, as an interrupted copy by an older VeeCut could leave it.
        let newest = snapshots(&dir.join(".history")).unwrap().pop().unwrap();
        let bytes = fs::read(&newest).unwrap();
        fs::write(&newest, &bytes[..bytes.len() / 2]).unwrap();
        assert_eq!(ws.undo(&dir).unwrap().name, "one");
        assert_eq!(ws.redo(&dir).unwrap().name, "three");
        assert_eq!(ws.undo(&dir).unwrap().name, "one");
        // Only the damaged one is left: undo says so and changes nothing.
        let before = disk_state(&dir);
        assert!(ws.undo(&dir).is_err());
        assert_eq!(disk_state(&dir), before);
    }

    #[test]
    fn a_project_no_render_can_use_is_refused_on_load_and_edit() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(tmp.path()).unwrap();
        let (dir, _) = ws
            .create_project("one", VideoKind::Podcast, Canvas::landscape())
            .unwrap();
        let file = dir.join(PROJECT_FILE);
        let mut json: serde_json::Value =
            serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        json["canvas"]["width"] = serde_json::json!(0);
        fs::write(&file, serde_json::to_vec_pretty(&json).unwrap()).unwrap();
        let before = fs::read(&file).unwrap();
        let mut ran = false;
        let results = [
            ws.load_project(&dir).map(drop),
            ws.edit_project(&dir, |_| {
                ran = true;
                Ok(())
            }),
        ];
        for result in results {
            let error = format!("{:#}", result.unwrap_err());
            assert!(
                error.contains(&file.display().to_string()) && error.contains("/canvas/width"),
                "{error}"
            );
        }
        assert!(!ran);
        assert_eq!(fs::read(&file).unwrap(), before);
    }

    /// A workspace whose project keeps a transcript, an undo step, a source outside the workspace
    /// and B-roll stored relative to the project: (workspace, project folder, the places an
    /// output must not replace).
    fn kept_places(tmp: &Path) -> (Workspace, PathBuf, Vec<PathBuf>) {
        let ws = Workspace::init(&tmp.join("ws")).unwrap();
        let (dir, mut project) = ws
            .create_project("one", VideoKind::Podcast, Canvas::landscape())
            .unwrap();
        let source = tmp.join("talk.mp4");
        let broll = ws.footage().join("broll.mp4");
        fs::create_dir_all(ws.footage()).unwrap();
        for file in [&source, &broll, &ws.inbox().join("next.mp4")] {
            fs::write(file, "media").unwrap();
        }
        for (id, path) in [
            ("asset-1", source.clone()),
            ("asset-2", relative(&dir, &broll)),
        ] {
            project.assets.push(Asset {
                id: id.into(),
                path,
                kind: AssetKind::Video,
                role: AssetRole::Source,
                duration: 3.0,
                width: 1280,
                height: 720,
                fps: 30.0,
                has_audio: true,
            });
        }
        project.name = "two".into();
        ws.save_project(&dir, &project).unwrap();
        fs::write(dir.join("transcript.json"), "{}").unwrap();
        let snapshot = snapshots(&dir.join(".history")).unwrap().pop().unwrap();
        let shouted = ws
            .root
            .join("PROJECTS")
            .join(dir.file_name().unwrap())
            .join("Project.JSON");
        let places = vec![
            ws.inbox().join("next.mp4"),
            ws.inbox().join("new/frame.png"),
            dir.join(PROJECT_FILE),
            dir.join("transcript.json"),
            snapshot,
            dir.join(".history/000099.json"),
            ws.style_path(),
            ws.root.join(".veecut/workspace.toml"),
            ws.root.join(".claude/skills/frame.png"),
            ws.root.join("AGENTS.md"),
            ws.root.join("my-sounds/music/song.mp3"),
            source,
            broll,
            shouted,
        ];
        fs::write(ws.root.join("my-sounds/music/song.mp3"), "mine").unwrap();
        (ws, dir, places)
    }

    #[test]
    fn outputs_never_replace_what_a_workspace_keeps() {
        let tmp = tempfile::tempdir().unwrap();
        let (ws, dir, places) = kept_places(tmp.path());
        for place in &places {
            let error = format!("{:#}", ws.check_output(place).unwrap_err());
            assert!(error.contains(&place.display().to_string()), "{error}");
        }
        let error = format!("{:#}", ws.check_output(&ws.outbox()).unwrap_err());
        assert!(error.contains("folder"), "{error}");
        for allowed in [
            ws.outbox().join("x.png"),
            dir.join(".cache/frame.png"),
            ws.root.join("my-sounds/music/new song.mp3"),
            tmp.path().join("elsewhere.png"),
        ] {
            ws.check_output(&allowed).unwrap();
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_link_cannot_lead_an_output_to_what_a_workspace_keeps() {
        let tmp = tempfile::tempdir().unwrap();
        let (ws, _, places) = kept_places(tmp.path());
        for (n, place) in places.iter().enumerate() {
            let link = ws.outbox().join(format!("link-{n}.png"));
            std::os::unix::fs::symlink(place, &link).unwrap();
            let error = format!("{:#}", ws.check_output(&link).unwrap_err());
            assert!(error.contains(&link.display().to_string()), "{error}");
        }
        let dangling = ws.outbox().join("dangling.png");
        std::os::unix::fs::symlink(tmp.path().join("gone/frame.png"), &dangling).unwrap();
        let error = format!("{:#}", ws.check_output(&dangling).unwrap_err());
        assert!(error.contains(&dangling.display().to_string()), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn what_an_lrc_file_says_about_the_song_is_no_lyric() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("song.lrc");
        let text = "[ti:Moon River]\n[ar: Audrey]\n[re:x]\n[00:01.5] Moon river\n[00:04.0]\n";
        fs::write(&file, text).unwrap();
        let sung = "[00:01.5] Moon river\n[00:04.0]\n";
        assert_eq!(read_words(&file).unwrap(), sung);
    }

    #[cfg(unix)]
    #[test]
    fn words_never_come_from_a_hidden_file_or_through_a_link_out_of_the_workspace() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(&tmp.path().join("ws")).unwrap();
        let at = |name: &str| ws.root.join(name);
        let outside = tmp.path().join("outside.txt");
        for file in [&at(".env"), &at("inbox/lines.txt"), &outside] {
            fs::write(file, "KEY=1234").unwrap();
        }
        fs::create_dir(at(".git")).unwrap();
        fs::write(at(".git/config"), "password").unwrap();
        for (link, to) in [
            ("inbox/keys.txt", at(".env")),
            ("inbox/leaves.txt", outside.clone()),
            ("inbox/stays.txt", at("inbox/lines.txt")),
        ] {
            symlink(to, at(link)).unwrap();
        }
        // A person may keep recordings on another disk.
        let disk = tmp.path().join("disk");
        fs::create_dir(&disk).unwrap();
        fs::write(disk.join("lines.txt"), "KEY=1234").unwrap();
        symlink(&disk, at("inbox/disk")).unwrap();
        fs::create_dir(tmp.path().join(".ssh")).unwrap();
        fs::write(tmp.path().join(".ssh/config"), "KEY=1234").unwrap();
        symlink(tmp.path().join(".ssh"), at("inbox/shoot")).unwrap();

        for refused in [
            ".env",
            "inbox/../.env",
            ".git/config",
            "inbox/keys.txt",
            "inbox/leaves.txt",
            "inbox/shoot/config",
        ] {
            let error = read_words(&at(refused)).unwrap_err().to_string();
            assert!(error.contains(refused), "{refused}: {error}");
            assert!(ws.check_words(&at(refused)).is_err(), "{refused}");
        }
        for fine in ["inbox/lines.txt", "inbox/stays.txt", "inbox/disk/lines.txt"] {
            assert_eq!(read_words(&at(fine)).unwrap(), "KEY=1234", "{fine}");
        }
        assert_eq!(read_words(&outside).unwrap(), "KEY=1234");
    }

    /// Damaged project files (cut short, a value swapped for another type or an extreme number)
    /// load with an error or as a project that validates; reading one never panics.
    #[test]
    fn damaged_project_files_never_panic_when_read() {
        let mut project = Project::new("Talk", VideoKind::TalkingHeadShort, Canvas::vertical());
        project.markers.push(crate::project::Marker {
            at: 1.0,
            note: "n".into(),
            done: false,
            region: None,
            items: Vec::new(),
            words: Vec::new(),
        });
        let good = project.to_json().unwrap();
        let file = Path::new("project.json");
        let mut state: u64 = 0x2545_F491_4F6C_DD1D;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let replacements = ["-1", "1e308", "null", "\"x\"", "[]", "{}", "0", "true"];
        for round in 0..3_000 {
            let mut text = good.clone();
            if next() % 4 == 0 {
                // Cut short somewhere, as a crash mid-write would.
                let mut at = (next() % text.len() as u64) as usize;
                while !text.is_char_boundary(at) {
                    at -= 1;
                }
                text.truncate(at);
            } else {
                // Replace one number or literal with something of another kind.
                let spots: Vec<usize> = text
                    .match_indices(": ")
                    .map(|(i, _)| i + 2)
                    .filter(|&i| !text[i..].starts_with(['{', '[', '"']))
                    .collect();
                let at = spots[(next() % spots.len() as u64) as usize];
                let end = text[at..]
                    .find([',', '\n', '}'])
                    .map_or(text.len(), |n| at + n);
                let with = replacements[(next() % replacements.len() as u64) as usize];
                text.replace_range(at..end, with);
            }
            let read = std::panic::catch_unwind(|| parse_checked(file, text.as_bytes()));
            let Ok(read) = read else {
                panic!("round {round} panicked on:\n{text}");
            };
            if let Ok((project, _)) = read {
                assert!(
                    project.validate().is_ok(),
                    "round {round} loaded an invalid project"
                );
            }
        }
    }
}
