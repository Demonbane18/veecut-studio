//! Installed agent skills and native looks, plus the synced community catalog.
//!
//! Imports copy folders containing `SKILL.md` into both workspace skill roots; scripts are never
//! run. GitHub installs pin a commit and the branch it came from; folder/archive imports record
//! their source, SHA-256 and script/licence notes in `skills.lock.json`, and every install records
//! a digest of each folder as installed. Updates ask GitHub once per repository and stop at its
//! rate limit, re-read a path or link source only when it shows a change, and keep a skill changed
//! on this computer. Lock-file names must be safe direct children other than built-in skills; the
//! entire lock is checked before removal or replacement can delete any directory.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::{Read, Seek};
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};

use crate::config::{self, Config};
use crate::project::VideoKind;
use crate::workspace::Workspace;

mod add;
pub use add::{
    CheckReport, InstalledSkill, Origin, PartState, add, applied_source, check, installed_skill,
    installed_skills, new_skill, part_states, validate_name,
};

/// The awesome list the catalog comes from.
pub const LIST_REPO: &str = "zhuyansen/awesome-claude-video-skills";
pub const LOCK_FILE: &str = "skills.lock.json";
const MAX_ARCHIVE: u64 = 200 * 1024 * 1024;
/// A Drive folder page is about 330 KB; the cap only stops a runaway response.
const MAX_FOLDER_PAGE: u64 = 8 * 1024 * 1024;
const MAX_FILE: u64 = 25 * 1024 * 1024;

/// An add-on shipped in the VeeCut repository, not embedded in the binary.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StyleEntry {
    pub name: String,
    pub title: String,
    pub kinds: Vec<VideoKind>,
    pub genre: String,
    pub tags: Vec<String>,
    pub version: String,
    pub requires: Vec<String>,
    pub preview: String,
    pub path: PathBuf,
    pub zip_url: String,
    pub sha256: Option<String>,
}

pub fn style_catalog() -> &'static [StyleEntry] {
    static INDEX: LazyLock<Vec<StyleEntry>> = LazyLock::new(|| {
        serde_json::from_str(include_str!("../../../../looks/index.json"))
            .expect("valid embedded look catalog")
    });
    &INDEX
}

pub(crate) const BUILT_IN_SKILLS: &[&str] = &[
    "veecut",
    "veecut-arcade",
    "veecut-editorial",
    "veecut-skylight",
    "veecut-graphite",
];

fn built_in(name: &str) -> bool {
    BUILT_IN_SKILLS
        .iter()
        .any(|builtin| name.eq_ignore_ascii_case(builtin))
}

/// The synced catalog, saved as `~/.veecut/catalog.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Catalog {
    /// Commit of the awesome list the catalog was read from.
    pub source_commit: String,
    pub fetched_at: DateTime<Utc>,
    pub categories: Vec<Category>,
    pub entries: Vec<Entry>,
}

/// A section of the list, like `editing` titled "✂️ Editing".
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Category {
    pub id: String,
    pub title: String,
}

/// One repo on the list.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// `owner/name`.
    pub repo: String,
    pub url: String,
    pub stars: u32,
    pub description: String,
    /// Agent Skills Hub grade: `SAFE`, `CAUTION`, `pending`...
    pub security: String,
    /// Category ids.
    pub categories: Vec<String>,
    /// Made a film in the list's end-to-end test.
    pub tested: bool,
}

impl Entry {
    pub fn is_safe(&self) -> bool {
        is_safe(&self.security)
    }
}

fn is_safe(grade: &str) -> bool {
    grade.eq_ignore_ascii_case("SAFE")
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SyncReport {
    pub commit: String,
    pub entries: usize,
    pub categories: usize,
}

/// The `skills.lock.json` format this build writes. Raise it with a field an older VeeCut must not
/// drop on rewrite: a build refuses to rewrite a lock newer than it knows.
pub const LOCK_VERSION: u32 = 1;

/// Installed catalog skills, saved as `skills.lock.json` in the workspace.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Lock {
    /// The format version; files from before it was written read as 1.
    #[serde(default = "first_lock_version")]
    pub version: u32,
    pub repos: Vec<LockedRepo>,
}

fn first_lock_version() -> u32 {
    1
}

impl Default for Lock {
    fn default() -> Self {
        Lock {
            version: LOCK_VERSION,
            repos: Vec::new(),
        }
    }
}

/// A repo installed at a pinned commit and the skill folders it added.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LockedRepo {
    pub repo: String,
    pub commit: String,
    /// Folder names under `.agents/skills/` and `.claude/skills/`.
    pub skills: Vec<String>,
    /// SPDX id from GitHub, if it detected one.
    pub license: Option<String>,
    pub security: String,
    pub installed_at: DateTime<Utc>,
    /// None for community GitHub repos; added sources use `path:`, `url:` or `veecut:`.
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub notes: Vec<String>,
    /// The GitHub branch the commit came from (the default branch at install); an update asks
    /// only for its head. None in older locks: the next update asks GitHub once and records it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// SHA-256 of each skill folder as installed, after the script note, so an update can tell
    /// a local edit from a fresh install. Empty in older locks, which update as before.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub installed_sha256: BTreeMap<String, String>,
    /// `ETag` and `Last-Modified` of a link source's download, sent back on update so an
    /// unchanged file is not downloaded again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub etag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_modified: Option<String>,
}

impl Lock {
    pub fn load(path: &Path) -> Result<Lock> {
        match fs::read_to_string(path) {
            Ok(text) => {
                let lock: Lock = serde_json::from_str(&text)
                    .with_context(|| format!("{} is not valid JSON", path.display()))?;
                for repo in &lock.repos {
                    for name in &repo.skills {
                        let mut components = Path::new(name).components();
                        if built_in(name)
                            || safe_name(name).as_deref() != Some(name.as_str())
                            || !matches!(
                                (components.next(), components.next()),
                                (Some(Component::Normal(_)), None)
                            )
                        {
                            bail!(
                                "{} has unsafe skill name {name:?} in {}: expected one safe directory name other than a built-in skill",
                                path.display(),
                                repo.repo
                            );
                        }
                    }
                }
                Ok(lock)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Lock::default()),
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }

    /// Refuses a lock written by a newer VeeCut: rewriting it could drop what that version
    /// added. Reading it for listing still works.
    fn writable(&self) -> Result<()> {
        if self.version > LOCK_VERSION {
            bail!(
                "{LOCK_FILE} was written by a newer VeeCut (lock version {}; this one knows {LOCK_VERSION}). Update VeeCut to install, update or remove skills; listing them still works.",
                self.version
            );
        }
        Ok(())
    }

    /// Writes the lock in this build's format; a lock from a newer VeeCut is refused.
    pub fn save(&self, path: &Path) -> Result<()> {
        self.writable()?;
        #[derive(Serialize)]
        struct Saved<'a> {
            version: u32,
            repos: &'a [LockedRepo],
        }
        let saved = Saved {
            version: LOCK_VERSION,
            repos: &self.repos,
        };
        let json = serde_json::to_string_pretty(&saved)? + "\n";
        crate::fsutil::write_atomic(path, json.as_bytes())
    }

    pub fn get(&self, repo: &str) -> Option<&LockedRepo> {
        self.repos
            .iter()
            .find(|r| r.repo.eq_ignore_ascii_case(repo))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InstallReport {
    pub repo: String,
    pub commit: String,
    /// Installed skill folder names.
    pub skills: Vec<String>,
    pub license: Option<String>,
    /// Files left out because they are over 25 MB.
    pub skipped: Vec<String>,
    #[serde(default)]
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UpdateReport {
    pub repo: String,
    pub from: String,
    pub to: String,
    pub updated: bool,
    /// Why this repo could not be checked or updated; the others still were.
    pub error: Option<String>,
    /// Why this entry was left as it is, and what to do: GitHub's rate limit was reached before
    /// it was checked, or one of its skills changed on this computer and was kept.
    #[serde(default)]
    pub skipped: Option<String>,
}

impl UpdateReport {
    /// A newer commit was found and not installed.
    pub fn available(&self) -> bool {
        !self.updated && self.to != self.from
    }
}

/// Fetches the awesome list at its newest commit and writes `~/.veecut/catalog.json`.
pub fn sync() -> Result<SyncReport> {
    let commit = head_commit(&mut fetch, LIST_REPO, "main")?;
    let url = format!("https://raw.githubusercontent.com/{LIST_REPO}/{commit}/README.md");
    let readme = fetch(&url, "text/plain")?
        .body_mut()
        .read_to_string()
        .with_context(|| format!("reading {url}"))?;
    let (categories, entries) = parse_readme(&readme);
    if entries.is_empty() {
        bail!(
            "no entries found in {url}; the list's format may have changed. Update VeeCut or report it."
        );
    }
    let catalog = Catalog {
        source_commit: commit,
        fetched_at: Utc::now(),
        categories,
        entries,
    };
    let path = catalog_path();
    fs::create_dir_all(config::home())
        .with_context(|| format!("creating {}", config::home().display()))?;
    crate::fsutil::write_atomic(&path, serde_json::to_string_pretty(&catalog)?.as_bytes())?;
    Ok(SyncReport {
        commit: catalog.source_commit,
        entries: catalog.entries.len(),
        categories: catalog.categories.len(),
    })
}

fn catalog_path() -> PathBuf {
    config::home().join("catalog.json")
}

/// The saved catalog; `None` before the first sync.
pub fn load_catalog() -> Result<Option<Catalog>> {
    let path = catalog_path();
    match fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text).map(Some).with_context(|| {
            format!(
                "{} is damaged; run `veecut skills sync` to rebuild it",
                path.display()
            )
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

/// Syncs when the catalog is missing or older than `auto_sync_hours`; `None` when it is fresh or
/// automatic syncing is off.
pub fn auto_sync_if_stale(config: &Config) -> Option<Result<SyncReport>> {
    let hours = config.skills.auto_sync_hours;
    if hours == 0 {
        return None;
    }
    let fresh = matches!(load_catalog(), Ok(Some(c)) if Utc::now() - c.fetched_at < chrono::TimeDelta::hours(hours.into()));
    (!fresh).then(sync)
}

/// [`auto_sync_if_stale`], then looks for newer commits of the workspace's installed SAFE skills.
/// They are installed only when `auto_update` is on; otherwise each is reported as
/// [`UpdateReport::available`] and nothing in the workspace changes.
pub fn auto_sync_and_update(
    ws: &Workspace,
    config: &Config,
) -> Option<Result<(SyncReport, Vec<UpdateReport>)>> {
    let synced = auto_sync_if_stale(config)?;
    Some(synced.and_then(|report| {
        let updates = update_where(ws, None, true, config.skills.auto_update, &mut fetch)?;
        Ok((report, updates))
    }))
}

/// Entries whose repo or description holds every word of `query`, optionally in one category
/// (id or part of the title). Tested first, then by stars.
pub fn search<'a>(catalog: &'a Catalog, query: &str, category: Option<&str>) -> Vec<&'a Entry> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let category = category.map(|c| {
        let c = c.trim().to_lowercase();
        let c = c.strip_prefix("type-").unwrap_or(&c);
        catalog
            .categories
            .iter()
            .find(|k| k.id == c || k.title.to_lowercase().contains(c))
            .map_or_else(|| c.to_string(), |k| k.id.clone())
    });
    let mut found: Vec<&Entry> = catalog
        .entries
        .iter()
        .filter(|e| category.as_ref().is_none_or(|c| e.categories.contains(c)))
        .filter(|e| {
            let text = format!("{} {}", e.repo, e.description).to_lowercase();
            words.iter().all(|w| text.contains(w.as_str()))
        })
        .collect();
    found.sort_by(|a, b| b.tested.cmp(&a.tested).then(b.stars.cmp(&a.stars)));
    found
}

/// Best catalog entries for a kind of video: SAFE, tested first, then stars. Data-driven, so it
/// follows the catalog as it updates.
pub fn recommended(catalog: &Catalog, kind: VideoKind, n: usize) -> Vec<&Entry> {
    let wanted: &[&str] = match kind {
        VideoKind::TalkingHeadShort
        | VideoKind::TalkingHeadLong
        | VideoKind::Podcast
        | VideoKind::Clips => &["editing", "shorts"],
        VideoKind::Tutorial => &["explainer", "editing"],
        VideoKind::Explainer => &["explainer", "motion"],
        VideoKind::Promo => &["promo", "motion"],
        VideoKind::Vlog | VideoKind::Documentary => &["editing", "motion"],
        VideoKind::MusicVideo => &["music"],
    };
    let mut found: Vec<&Entry> = catalog
        .entries
        .iter()
        .filter(|e| e.is_safe() && e.categories.iter().any(|c| wanted.contains(&c.as_str())))
        .collect();
    found.sort_by(|a, b| b.tested.cmp(&a.tested).then(b.stars.cmp(&a.stars)));
    found.truncate(n);
    found
}

/// Something that goes with a style or skill the person picked. It is only ever suggested.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Match {
    pub name: String,
    pub description: String,
    /// What `veecut skills` takes to add it, such as `install owner/repo`; none when it is here.
    pub add: Option<String>,
}

/// Words that say nothing about what a style or skill looks like.
const COMMON_WORDS: &[&str] = &[
    "agent",
    "agents",
    "animate",
    "animated",
    "animation",
    "animations",
    "apply",
    "audio",
    "claude",
    "clip",
    "clips",
    "code",
    "codex",
    "create",
    "creates",
    "creating",
    "default",
    "edit",
    "editing",
    "footage",
    "free",
    "from",
    "generate",
    "graphics",
    "into",
    "local",
    "look",
    "make",
    "makes",
    "making",
    "motion",
    "open",
    "render",
    "short",
    "shorts",
    "skill",
    "skills",
    "source",
    "style",
    "styles",
    "that",
    "this",
    "tool",
    "turn",
    "turns",
    "using",
    "veecut",
    "vertical",
    "video",
    "videos",
    "when",
    "with",
    "word",
    "words",
    "your",
];

fn telling_words(text: &str) -> std::collections::BTreeSet<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .map(str::to_lowercase)
        .filter(|word| word.chars().count() > 3 && !COMMON_WORDS.contains(&word.as_str()))
        .collect()
}

/// What would help with the installed style or skill `name`, best first: other skills that are
/// here, VeeCut's add-ons and SAFE entries of the catalog that share a word of its name, or two of
/// its description.
// ponytail: plain word overlap; the upgrade is tags in the catalog, which the list does not have.
pub fn goes_with(
    skills: &[InstalledSkill],
    catalog: &Catalog,
    name: &str,
    most: usize,
) -> Vec<Match> {
    let Some(picked) = skills.iter().find(|skill| skill.name == name) else {
        return Vec::new();
    };
    let named = telling_words(&picked.name);
    let about = telling_words(&picked.description);
    let score = |text: &str| {
        let words = telling_words(text);
        let (named, about) = (
            words.intersection(&named).count(),
            words.intersection(&about).count(),
        );
        (named > 0 || about > 1).then_some(named * 10 + about)
    };
    let have = |repo: &str| {
        let of = |origin: &Origin| matches!(origin, Origin::Catalog(from) if from.eq_ignore_ascii_case(repo));
        skills.iter().any(|skill| of(&skill.origin))
    };
    let here = skills
        .iter()
        .filter(|skill| skill.name != name && skill.name != "veecut")
        .map(|skill| {
            let text = format!("{} {}", skill.name, skill.description);
            let found = Match {
                name: skill.name.clone(),
                description: skill.description.clone(),
                add: None,
            };
            (text, 0, found)
        });
    let add_ons = style_catalog()
        .iter()
        .filter(|style| skills.iter().all(|skill| skill.name != style.name))
        .map(|style| {
            let text = format!("{} {} {}", style.title, style.genre, style.tags.join(" "));
            let found = Match {
                name: style.title.clone(),
                description: format!("VeeCut add-on: {}", style.tags.join(", ")),
                add: Some(format!("add veecut:{}", style.name)),
            };
            (text, 0, found)
        });
    let others = catalog
        .entries
        .iter()
        .filter(|entry| entry.is_safe() && !have(&entry.repo))
        .map(|entry| {
            let text = format!("{} {}", entry.repo, entry.description);
            let found = Match {
                name: entry.repo.clone(),
                description: entry.description.clone(),
                add: Some(format!("install {}", entry.repo)),
            };
            (text, entry.stars, found)
        });
    let mut found: Vec<(usize, u32, Match)> = here
        .chain(add_ons)
        .chain(others)
        .filter_map(|(text, stars, found)| Some((score(&text)?, stars, found)))
        .collect();
    found.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
    found.truncate(most);
    found.into_iter().map(|(.., found)| found).collect()
}

/// The workspace's `skills.lock.json`.
pub fn installed(ws: &Workspace) -> Result<Lock> {
    Lock::load(&ws.root.join(LOCK_FILE))
}

/// Installs every skill in `repo` (`owner/name` or a GitHub URL) at its default branch's newest
/// commit. Entries not graded SAFE are refused unless `force` is set or `safe_only` is off.
pub fn install(ws: &Workspace, repo: &str, force: bool) -> Result<InstallReport> {
    let repo = normalize_repo(repo)?;
    let config = Config::load()?;
    let catalog = load_catalog()?;
    let entry = catalog.as_ref().and_then(|c| {
        c.entries
            .iter()
            .find(|e| e.repo.eq_ignore_ascii_case(&repo))
    });
    let security = entry.map(|e| e.security.clone()).unwrap_or_default();
    if config.skills.safe_only && !force && !is_safe(&security) {
        match entry {
            None => bail!(
                "{repo} is not in the skills catalog, so it has no security grade. Run `veecut skills sync`, or install it anyway with --force if you trust it."
            ),
            Some(e) => bail!(
                "{repo} is graded {} on Agent Skills Hub, not SAFE (https://agentskillshub.top/skill/{repo}/). Install it anyway with --force only if you trust it.",
                if e.security.is_empty() {
                    "nothing"
                } else {
                    &e.security
                }
            ),
        }
    }
    let info = repo_info(&mut fetch, &repo)?;
    let commit = head_commit(&mut fetch, &info.full_name, &info.default_branch)?;
    install_at(
        &mut fetch,
        ws,
        &info.full_name,
        &commit,
        &info.default_branch,
        info.license.map(|l| l.spdx_id),
        security,
    )
}

/// Brings installed entries (all, or one) up to date with their sources. A GitHub repo costs one
/// request on its recorded branch unless it moved; see [`UpdateReport`] for what is skipped.
pub fn update(ws: &Workspace, repo: Option<&str>) -> Result<Vec<UpdateReport>> {
    update_where(ws, repo, false, true, &mut fetch)
}

/// What an update did with one lock entry.
enum Step {
    /// The source shows no change.
    Same,
    /// Left as it is, with the reason and what to do.
    Skipped(String),
    /// A newer commit, not installed because this was only a check.
    Available(String),
    Installed(InstallReport),
}

/// Without `install` this only checks: one or two small requests per GitHub repository, nothing
/// written. An added source would have to be read whole, so a check leaves it out.
fn update_where(
    ws: &Workspace,
    repo: Option<&str>,
    safe_only: bool,
    install: bool,
    get: &mut Get<'_>,
) -> Result<Vec<UpdateReport>> {
    let lock = installed(ws)?;
    if install {
        lock.writable()?;
    }
    let wanted: Vec<LockedRepo> = match repo {
        Some(r) => {
            let r = match lock.repos.iter().find(|entry| {
                entry.repo.eq_ignore_ascii_case(r)
                    || entry.source.as_deref() == Some(r)
                    || entry.skills.iter().any(|name| name == r)
            }) {
                Some(entry) => entry.repo.clone(),
                None => normalize_repo(r)?,
            };
            vec![
                lock.get(&r)
                    .cloned()
                    .ok_or_else(|| anyhow!("{r} is not installed in this workspace"))?,
            ]
        }
        None => lock.repos.clone(),
    };
    let catalog = load_catalog().ok().flatten();
    let mut reports = Vec::new();
    // After GitHub's first rate-limit answer the remaining repos are not asked.
    let mut limited: Option<String> = None;
    let mut learned = Vec::new();
    for locked in wanted {
        let security = catalog
            .as_ref()
            .and_then(|c| {
                c.entries
                    .iter()
                    .find(|e| e.repo.eq_ignore_ascii_case(&locked.repo))
            })
            .map_or_else(|| locked.security.clone(), |e| e.security.clone());
        if safe_only && !is_safe(&security) {
            continue;
        }
        if !install && locked.source.is_some() {
            continue;
        }
        let mut report = UpdateReport {
            repo: locked.repo.clone(),
            from: locked.commit.clone(),
            to: locked.commit.clone(),
            updated: false,
            error: None,
            skipped: None,
        };
        let step = match (&locked.source, &limited) {
            (Some(source), _) => source
                .strip_prefix("path:")
                .or_else(|| source.strip_prefix("url:"))
                .or_else(|| source.starts_with("veecut:").then_some(source.as_str()))
                .ok_or_else(|| anyhow!("unknown skill source {source:?}"))
                .and_then(|source| add::import(ws, source, Some(&locked))),
            (None, Some(reason)) => Ok(Step::Skipped(reason.clone())),
            (None, None) => github_step(ws, &locked, security, install, get, &mut learned),
        };
        match step {
            Ok(Step::Same) => {}
            // One named update that did not happen is an error, like any failure.
            Ok(Step::Skipped(reason)) if repo.is_some() => bail!("{reason}"),
            Ok(Step::Skipped(reason)) => report.skipped = Some(reason),
            Ok(Step::Available(head)) => report.to = head,
            Ok(Step::Installed(done)) => {
                report.updated = done.commit != locked.commit;
                report.to = done.commit;
            }
            Err(e) if repo.is_some() => return Err(e),
            Err(e) => match e.downcast_ref::<RateLimited>() {
                Some(limit) => {
                    let reason = format!("Not checked: {limit}");
                    report.skipped = Some(reason.clone());
                    limited = Some(reason);
                }
                None => report.error = Some(format!("{e:#}")),
            },
        }
        reports.push(report);
    }
    if install {
        record_branches(ws, &learned)?;
    }
    Ok(reports)
}

/// One GitHub entry: a head lookup on its recorded branch, and the repository details only when
/// the branch is not recorded yet or the update is installed.
fn github_step(
    ws: &Workspace,
    locked: &LockedRepo,
    security: String,
    install: bool,
    get: &mut Get<'_>,
    learned: &mut Vec<(String, String)>,
) -> Result<Step> {
    let mut info = None;
    let branch = match &locked.branch {
        Some(branch) => branch.clone(),
        None => {
            let details = repo_info(get, &locked.repo)?;
            let branch = details.default_branch.clone();
            learned.push((locked.repo.clone(), branch.clone()));
            info = Some(details);
            branch
        }
    };
    // ponytail: a renamed default branch reads as not found until the repo is installed again;
    // re-learn it through repo_info on a 404 if that turns up.
    let head = head_commit(get, &locked.repo, &branch)?;
    if head == locked.commit {
        return Ok(Step::Same);
    }
    if let Some(reason) = kept(ws, locked) {
        return Ok(Step::Skipped(reason));
    }
    if !install {
        return Ok(Step::Available(head));
    }
    let info = match info {
        Some(info) => info,
        None => repo_info(get, &locked.repo)?,
    };
    install_at(
        get,
        ws,
        &locked.repo,
        &head,
        &branch,
        info.license.map(|l| l.spdx_id),
        security,
    )
    .map(Step::Installed)
}

/// The skipped reason for an entry whose skills changed on this computer since VeeCut installed
/// them: a copy in either root differs from the digest recorded at install. None when nothing
/// changed, or for an entry from a lock without that record, which updates as before.
fn kept(ws: &Workspace, locked: &LockedRepo) -> Option<String> {
    let changed: Vec<&str> = locked
        .skills
        .iter()
        .filter(|name| {
            locked
                .installed_sha256
                .get(name.as_str())
                .is_some_and(|digest| {
                    ws.skill_dirs().iter().any(|root| {
                        let dir = root.join(name.as_str());
                        // A folder that cannot be read counts as changed: keeping it loses nothing.
                        dir.exists() && add::folder_digest(&dir).ok().as_ref() != Some(digest)
                    })
                })
        })
        .map(String::as_str)
        .collect();
    match changed.as_slice() {
        [] => None,
        [one] => Some(format!(
            "{one} changed on this computer; kept. Remove it and add it again to take the new version."
        )),
        many => Some(format!(
            "{} changed on this computer; kept. Remove them and add them again to take the new version.",
            many.join(", ")
        )),
    }
}

/// Saves the branches learned for entries from before branches were recorded, so the next
/// update asks GitHub once per repository.
fn record_branches(ws: &Workspace, learned: &[(String, String)]) -> Result<()> {
    if learned.is_empty() {
        return Ok(());
    }
    let _guard = lock_skills(ws)?;
    let path = ws.root.join(LOCK_FILE);
    let mut lock = Lock::load(&path)?;
    let mut changed = false;
    for entry in lock
        .repos
        .iter_mut()
        .filter(|entry| entry.source.is_none() && entry.branch.is_none())
    {
        if let Some((_, branch)) = learned
            .iter()
            .find(|(repo, _)| entry.repo.eq_ignore_ascii_case(repo))
        {
            entry.branch = Some(branch.clone());
            changed = true;
        }
    }
    if changed {
        lock.save(&path)?;
    }
    Ok(())
}

/// Removes a catalog repo, an added source, or one installed skill by name. The lock file is
/// saved before any folder is deleted, so a folder that cannot be deleted is left as the user's
/// own skill instead of a lock entry for files that are gone.
pub fn remove(ws: &Workspace, target: &str) -> Result<()> {
    let _guard = lock_skills(ws)?;
    let path = ws.root.join(LOCK_FILE);
    let mut lock = Lock::load(&path)?;
    add::validate_roots(ws)?;
    let normalized = normalize_repo(target).ok();
    let names = if let Some(i) = lock.repos.iter().position(|r| {
        r.repo.eq_ignore_ascii_case(target)
            || r.source.as_deref() == Some(target)
            || normalized
                .as_ref()
                .is_some_and(|name| r.repo.eq_ignore_ascii_case(name))
    }) {
        lock.repos.remove(i).skills
    } else {
        add::validate_name(target)?;
        if !ws
            .skill_dirs()
            .iter()
            .any(|base| base.join(target).join("SKILL.md").is_file())
        {
            bail!("{target} is not installed in this workspace");
        }
        for entry in &mut lock.repos {
            entry.skills.retain(|name| name != target);
            entry.installed_sha256.remove(target);
        }
        lock.repos.retain(|entry| !entry.skills.is_empty());
        vec![target.to_string()]
    };
    lock.save(&path)?;
    remove_skill_dirs(ws, &names)
}

/// Takes the workspace's skills lock (see [`crate::fsutil::lock`]), held while `skills.lock.json`
/// is read, changed and saved, so two installs or removals at once cannot drop each other's
/// entries. Never held while another call takes it: the lock is not reentrant.
fn lock_skills(ws: &Workspace) -> Result<Option<fs::File>> {
    let dir = ws.root.join(".veecut");
    fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    crate::fsutil::lock(&dir.join("skills.lock"))
}

fn remove_skill_dirs(ws: &Workspace, names: &[String]) -> Result<()> {
    for base in ws.skill_dirs() {
        for name in names {
            let dir = base.join(name);
            match fs::remove_dir_all(&dir) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return Err(e).with_context(|| format!("removing {}", dir.display()));
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// Downloads `repo` at `commit`, swaps in its skill folders and records it in the lock file with
/// the branch it follows and a digest of each folder as installed.
fn install_at(
    get: &mut Get<'_>,
    ws: &Workspace,
    repo: &str,
    commit: &str,
    branch: &str,
    license: Option<String>,
    security: String,
) -> Result<InstallReport> {
    let mut archive = tempfile::tempfile().context("creating a temporary file for the download")?;
    let url = format!("https://codeload.github.com/{repo}/tar.gz/{commit}");
    let mut body = get(&url, "application/octet-stream")?
        .into_body()
        .into_reader()
        .take(MAX_ARCHIVE + 1);
    let size =
        std::io::copy(&mut body, &mut archive).with_context(|| format!("downloading {url}"))?;
    if size > MAX_ARCHIVE {
        bail!("{repo} is over 200 MB as an archive; VeeCut does not install repos that large");
    }

    // Pass 1: find every folder holding a SKILL.md.
    archive.rewind()?;
    let mut skills: Vec<(PathBuf, String)> = Vec::new();
    let mut source_files = Vec::new();
    let mut unpacked = 0;
    for_each_file(&archive, |rel, size, reader| {
        source_files.push(rel.to_path_buf());
        if rel.file_name().is_some_and(|n| n == "SKILL.md") && size <= MAX_FILE {
            add::count_unpacked(&mut unpacked, size)?;
            let mut text = String::new();
            reader.read_to_string(&mut text).ok();
            skills.push((rel.parent().unwrap_or(Path::new("")).to_path_buf(), text));
        }
        Ok(())
    })?;
    if skills.is_empty() {
        bail!(
            "{repo} has no SKILL.md, so it is not an agent skill VeeCut can install. See how to use it: https://github.com/{repo}#readme"
        );
    }

    // Folder names: frontmatter `name:`, else the folder name; `<owner>-<name>` on a clash.
    // The lock file is read here, after the download, and held until it is saved.
    let _guard = lock_skills(ws)?;
    let lock_path = ws.root.join(LOCK_FILE);
    let mut lock = Lock::load(&lock_path)?;
    lock.writable()?;
    let mine: HashSet<String> = lock
        .get(repo)
        .map(|r| r.skills.iter().cloned().collect())
        .unwrap_or_default();
    let mut taken: HashSet<String> = BUILT_IN_SKILLS
        .iter()
        .map(|name| name.to_string())
        .collect();
    for base in ws.skill_dirs() {
        if let Ok(entries) = fs::read_dir(&base) {
            taken.extend(entries.filter_map(|e| e.ok()?.file_name().into_string().ok()));
        }
    }
    taken.extend(
        lock.repos
            .iter()
            .filter(|r| !r.repo.eq_ignore_ascii_case(repo))
            .flat_map(|r| r.skills.iter().cloned()),
    );
    taken.retain(|n| !mine.contains(n));
    let (owner, repo_name) = repo
        .split_once('/')
        .expect("normalized repos are owner/name");
    let mut names = Vec::new();
    for (dir, text) in &skills {
        let base = frontmatter_name(text)
            .or_else(|| {
                dir.file_name()
                    .and_then(|n| safe_name(&n.to_string_lossy()))
            })
            .or_else(|| safe_name(repo_name))
            .unwrap_or_else(|| "skill".into());
        let mut name = base.clone();
        if built_in(&name) || taken.contains(&name) {
            name = format!("{}-{base}", safe_name(owner).unwrap_or_default());
        }
        let mut n = 2;
        while taken.contains(&name) {
            name = format!("{}-{base}-{n}", safe_name(owner).unwrap_or_default());
            n += 1;
        }
        taken.insert(name.clone());
        names.push(name);
    }

    // Pass 2: stage the skill folders, then swap them in.
    let staging_root = ws.root.join(".veecut");
    fs::create_dir_all(&staging_root)?;
    let staging = tempfile::tempdir_in(&staging_root).context("creating a staging folder")?;
    let mut skipped = Vec::new();
    let mut unpacked = 0;
    archive.rewind()?;
    for_each_file(&archive, |rel, size, reader| {
        let owners: Vec<usize> = (0..skills.len())
            .filter(|&i| rel.starts_with(&skills[i].0))
            .collect();
        if owners.is_empty() {
            return Ok(());
        }
        if size > MAX_FILE {
            skipped.push(rel.display().to_string());
            return Ok(());
        }
        // A skill inside another skill's folder is copied into both.
        add::count_unpacked(&mut unpacked, size.saturating_mul(owners.len() as u64))?;
        let mut data = Vec::new();
        reader.read_to_end(&mut data)?;
        for i in owners {
            let dest = staging
                .path()
                .join(&names[i])
                .join(rel.strip_prefix(&skills[i].0).expect("checked above"));
            fs::create_dir_all(dest.parent().expect("files sit in a folder"))?;
            fs::write(&dest, &data).with_context(|| format!("writing {}", dest.display()))?;
        }
        Ok(())
    })?;
    let mut installed_sha256 = BTreeMap::new();
    for name in &names {
        let dir = staging.path().join(name);
        add::mark_scripts(&dir)?;
        installed_sha256.insert(name.clone(), add::folder_digest(&dir)?);
    }
    let mut notes = add::notes_for_files(source_files);
    add::license_note(&mut notes, license.as_deref());
    add::validate_roots(ws)?;
    remove_skill_dirs(ws, &mine.into_iter().collect::<Vec<_>>())?;
    for base in ws.skill_dirs() {
        for name in &names {
            copy_dir(&staging.path().join(name), &base.join(name))?;
        }
    }

    lock.repos.retain(|r| !r.repo.eq_ignore_ascii_case(repo));
    lock.repos.push(LockedRepo {
        repo: repo.to_string(),
        commit: commit.to_string(),
        skills: names.clone(),
        license: license.clone(),
        security,
        installed_at: Utc::now(),
        source: None,
        sha256: None,
        notes: notes.clone(),
        branch: Some(branch.to_string()),
        installed_sha256,
        etag: None,
        last_modified: None,
    });
    lock.save(&lock_path)?;
    Ok(InstallReport {
        repo: repo.to_string(),
        commit: commit.to_string(),
        skills: names,
        license,
        skipped,
        notes,
    })
}

/// Calls `f(path inside the repo, size, contents)` for every regular file in a GitHub tarball,
/// skipping `.git`, `node_modules`, links and any path that tries to leave the repo.
fn for_each_file(
    archive: &fs::File,
    mut f: impl FnMut(&Path, u64, &mut dyn Read) -> Result<()>,
) -> Result<()> {
    let unpacked = flate2::read::GzDecoder::new(archive).take(2 * MAX_ARCHIVE);
    let mut tar = tar::Archive::new(unpacked);
    for entry in tar
        .entries()
        .context("the download is not a valid tar.gz archive")?
    {
        let mut entry = entry.context("reading the archive")?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let path = entry
            .path()
            .context("reading a path in the archive")?
            .into_owned();
        if !add::safe_rel(&path)? {
            continue;
        }
        // The first component is the `<repo>-<commit>/` folder GitHub wraps everything in.
        let rel: PathBuf = path.components().skip(1).collect();
        let safe = rel
            .components()
            .all(|c| matches!(c, Component::Normal(n) if n != ".git" && n != "node_modules"));
        if !safe || rel.as_os_str().is_empty() {
            continue;
        }
        let size = entry.size();
        f(&rel, size, &mut entry)?;
    }
    Ok(())
}

fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    if fs::symlink_metadata(from)?.file_type().is_symlink()
        || fs::symlink_metadata(to).is_ok_and(|m| m.file_type().is_symlink())
    {
        bail!("skill folders must not be links");
    }
    fs::create_dir_all(to).with_context(|| format!("creating {}", to.display()))?;
    for entry in fs::read_dir(from).with_context(|| format!("reading {}", from.display()))? {
        let entry = entry?;
        if entry.file_type()?.is_symlink() {
            bail!("skill files must not be links: {}", entry.path().display());
        }
        let target = to.join(entry.file_name());
        if fs::symlink_metadata(&target).is_ok_and(|m| m.file_type().is_symlink()) {
            bail!("skill files must not be links: {}", target.display());
        }
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), &target)
                .with_context(|| format!("copying to {}", target.display()))?;
        }
    }
    Ok(())
}

/// `name:` from a SKILL.md's YAML frontmatter, made safe as a folder name.
fn frontmatter_name(text: &str) -> Option<String> {
    frontmatter_value(text, "name").and_then(|value| safe_name(&value))
}

/// Reads scalar metadata without interpreting the rest of the community skill's YAML.
/// Folded and literal descriptions are both joined for the one-line installed skill summary.
fn frontmatter_value(text: &str, key: &str) -> Option<String> {
    let mut lines = text.trim_start_matches('\u{feff}').lines();
    if lines.next()?.trim() != "---" {
        return None;
    }
    let prefix = format!("{key}:");
    while let Some(line) = lines.next() {
        if line.trim() == "---" {
            break;
        }
        let Some(value) = line.strip_prefix(prefix.as_str()) else {
            continue;
        };
        let value = value.trim();
        if value.starts_with(['>', '|']) {
            return Some(
                lines
                    .take_while(|line| line.is_empty() || line.starts_with([' ', '\t']))
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .collect::<Vec<_>>()
                    .join(" "),
            );
        }
        return Some(
            serde_json::from_str::<String>(value)
                .unwrap_or_else(|_| value.trim_matches(['\'', '"']).to_string()),
        );
    }
    None
}

/// Letters, digits, `.`, `_` and `-` only, without leading dots or dashes.
fn safe_name(raw: &str) -> Option<String> {
    let name: String = raw
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let name = name.trim_matches(['-', '.']);
    (!name.is_empty()).then(|| name.to_string())
}

/// `owner/name` from `owner/name`, a GitHub URL or `owner/name.git`.
fn normalize_repo(input: &str) -> Result<String> {
    let s = input.trim();
    let s = s
        .strip_prefix("https://")
        .or_else(|| s.strip_prefix("http://"))
        .unwrap_or(s);
    let s = s.strip_prefix("www.").unwrap_or(s);
    let s = s.strip_prefix("github.com/").unwrap_or(s);
    let mut parts = s.split('/');
    let valid = |p: &str| {
        !p.is_empty()
            && p != "."
            && p != ".."
            && p.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    match (
        parts.next(),
        parts.next().map(|r| r.trim_end_matches(".git")),
    ) {
        (Some(owner), Some(name)) if valid(owner) && valid(name) => Ok(format!("{owner}/{name}")),
        _ => bail!("{input:?} is not a GitHub repository; write it as owner/name"),
    }
}

static HTTP: LazyLock<ureq::Agent> = LazyLock::new(|| {
    ureq::Agent::config_builder()
        .user_agent("veecut")
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .timeout_per_read(Some(Duration::from_secs(60)))
        // Redirects included.
        .https_only(true)
        // Every status reaches `answer`, so a rate limit's headers can be read.
        .http_status_as_error(false)
        .build()
        .into()
});

/// One GET with readable errors: [`fetch`] in use; tests answer from memory.
type Get<'a> = dyn FnMut(&str, &str) -> Result<ureq::http::Response<ureq::Body>> + 'a;

/// GET with readable errors. Sends `GITHUB_TOKEN` to api.github.com when it is set.
fn fetch(url: &str, accept: &str) -> Result<ureq::http::Response<ureq::Body>> {
    fetch_with(url, accept, &[])
}

/// [`fetch`] with more request headers, such as the validators of a conditional download.
fn fetch_with(
    url: &str,
    accept: &str,
    headers: &[(&str, &str)],
) -> Result<ureq::http::Response<ureq::Body>> {
    let mut req = HTTP.get(url).header("Accept", accept);
    for &(name, value) in headers {
        req = req.header(name, value);
    }
    if url.starts_with("https://api.github.com/")
        && let Some(token) = crate::config::provider_key("GITHUB_TOKEN")
    {
        req = req.header("Authorization", format!("Bearer {token}"));
    }
    let response = req.call().map_err(|e| match e {
        ureq::Error::RequireHttpsOnly(plain) => {
            anyhow!("{url} leads to {plain}, which is not HTTPS; VeeCut does not download from it")
        }
        e => anyhow!("could not reach {url}: {e}. Check the internet connection."),
    })?;
    answer(url, response)
}

/// Passes success through, and 304 for a conditional download; any other answer becomes a
/// readable error. GitHub's API rate limit becomes [`RateLimited`], so an update can stop asking.
fn answer(
    url: &str,
    mut response: ureq::http::Response<ureq::Body>,
) -> Result<ureq::http::Response<ureq::Body>> {
    match response.status().as_u16() {
        200..=299 | 304 => Ok(response),
        code @ (403 | 429) if url.starts_with("https://api.github.com/") => {
            match rate_limit(&mut response) {
                Some(limit) => Err(limit.into()),
                None => bail!("GitHub refused {url} (HTTP {code})"),
            }
        }
        code @ (403 | 429) => bail!(
            "{url} refused the request (HTTP {code}); check that it is shared publicly, or try again later"
        ),
        404 => bail!("{url} was not found; check the repository name"),
        code => bail!("{url} answered HTTP {code}"),
    }
}

/// GitHub refused an API request for its rate limit; `until` is when GitHub said it lifts.
#[derive(Debug)]
struct RateLimited {
    until: Option<DateTime<Utc>>,
}

impl std::fmt::Display for RateLimited {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GitHub's limit on requests was reached. Add GITHUB_TOKEN=<a token> to the workspace .env, or try again ")?;
        match self.until {
            Some(until) => write!(
                f,
                "after {}.",
                until.with_timezone(&chrono::Local).format("%H:%M")
            ),
            None => f.write_str("in an hour."),
        }
    }
}

impl std::error::Error for RateLimited {}

/// GitHub's rate limit in a 403 or 429 answer, with the time it lifts when GitHub gives one:
/// `retry-after` seconds, or `x-ratelimit-reset` once no requests remain. Another refusal is None.
fn rate_limit(response: &mut ureq::http::Response<ureq::Body>) -> Option<RateLimited> {
    let number = |name: &str| -> Option<i64> {
        response
            .headers()
            .get(name)?
            .to_str()
            .ok()?
            .trim()
            .parse()
            .ok()
    };
    let (retry, remaining, reset) = (
        number("retry-after"),
        number("x-ratelimit-remaining"),
        number("x-ratelimit-reset"),
    );
    if let Some(seconds) = retry {
        let until =
            TimeDelta::try_seconds(seconds).and_then(|wait| Utc::now().checked_add_signed(wait));
        return Some(RateLimited { until });
    }
    if remaining == Some(0) {
        let until = reset.and_then(|at| DateTime::from_timestamp(at, 0));
        return Some(RateLimited { until });
    }
    // A secondary limit can come without either header; GitHub's message names it.
    let limited = response.status().as_u16() == 429
        || response
            .body_mut()
            .read_to_string()
            .is_ok_and(|text| text.contains("rate limit"));
    limited.then_some(RateLimited { until: None })
}

/// The commit sha a branch or tag points to.
fn head_commit(get: &mut Get<'_>, repo: &str, git_ref: &str) -> Result<String> {
    let url = format!("https://api.github.com/repos/{repo}/commits/{git_ref}");
    let sha = get(&url, "application/vnd.github.sha")?
        .body_mut()
        .read_to_string()?;
    let sha = sha.trim();
    if sha.len() != 40 || !sha.chars().all(|c| c.is_ascii_hexdigit()) {
        bail!("GitHub returned an unexpected commit id for {repo}");
    }
    Ok(sha.to_string())
}

#[derive(Deserialize)]
struct RepoInfo {
    full_name: String,
    default_branch: String,
    license: Option<License>,
}

#[derive(Deserialize)]
struct License {
    spdx_id: String,
}

fn repo_info(get: &mut Get<'_>, repo: &str) -> Result<RepoInfo> {
    let url = format!("https://api.github.com/repos/{repo}");
    get(&url, "application/vnd.github+json")?
        .body_mut()
        .read_json()
        .with_context(|| format!("unexpected answer from {url}"))
}

/// Categories and merged entries from the list's README: every `<a id="type-…">` section, the
/// tested table (`<a id="tested">`) and the "Made with Claude Opus" table.
fn parse_readme(text: &str) -> (Vec<Category>, Vec<Entry>) {
    enum Section {
        Other,
        Category(String),
        Tested,
        Opus,
    }
    let mut categories = Vec::new();
    let mut entries: Vec<Entry> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut anchor: Option<String> = None;
    let mut section = Section::Other;
    let mut columns: Option<Vec<String>> = None;
    for line in text.lines() {
        let line = line.trim();
        if let Some(id) = line
            .strip_prefix("<a id=\"")
            .and_then(|r| r.split('"').next())
        {
            anchor = Some(id.to_string());
            continue;
        }
        if let Some(title) = line.strip_prefix("## ") {
            section = match anchor.take() {
                Some(id) if id == "tested" => Section::Tested,
                Some(id) if id.starts_with("made-with") => Section::Opus,
                Some(id) if id.starts_with("type-") => {
                    let id = id["type-".len()..].to_string();
                    categories.push(Category {
                        id: id.clone(),
                        title: title.trim().to_string(),
                    });
                    Section::Category(id)
                }
                _ => Section::Other,
            };
            continue;
        }
        if !line.starts_with('|') {
            columns = None;
            continue;
        }
        if matches!(section, Section::Other) {
            continue;
        }
        let cells = split_row(line);
        let Some(cols) = &columns else {
            columns = Some(cells.iter().map(|c| c.to_lowercase()).collect());
            continue;
        };
        if cells
            .iter()
            .all(|c| !c.is_empty() && c.chars().all(|ch| matches!(ch, '-' | ':')))
        {
            continue;
        }
        let col = |names: &[&str]| {
            cols.iter()
                .position(|c| names.contains(&c.as_str()))
                .and_then(|i| cells.get(i))
        };
        let Some(url) = col(&["repo", "skill"]).and_then(|c| link_target(c)) else {
            continue;
        };
        let Ok(repo) = normalize_repo(&url) else {
            continue;
        };
        let entry = Entry {
            url: format!("https://github.com/{repo}"),
            repo,
            stars: col(&["stars", "★"])
                .and_then(|c| parse_stars(c))
                .unwrap_or(0),
            description: col(&["what it does", "description"])
                .cloned()
                .unwrap_or_default(),
            security: col(&["security"]).map(|c| grade(c)).unwrap_or_default(),
            categories: match &section {
                Section::Category(id) => vec![id.clone()],
                _ => Vec::new(),
            },
            tested: matches!(section, Section::Tested),
        };
        match index.get(&entry.repo.to_lowercase()) {
            Some(&i) => {
                let e = &mut entries[i];
                e.stars = e.stars.max(entry.stars);
                if e.description.is_empty() {
                    e.description = entry.description;
                }
                if e.security.is_empty() {
                    e.security = entry.security;
                }
                for c in entry.categories {
                    if !e.categories.contains(&c) {
                        e.categories.push(c);
                    }
                }
                e.tested |= entry.tested;
            }
            None => {
                index.insert(entry.repo.to_lowercase(), entries.len());
                entries.push(entry);
            }
        }
    }
    (categories, entries)
}

/// Cells of a markdown table row, with `\|` turned back into `|`.
fn split_row(line: &str) -> Vec<String> {
    let inner = line.trim().trim_start_matches('|');
    let inner = inner
        .strip_suffix('|')
        .filter(|s| !s.ends_with('\\'))
        .unwrap_or(inner);
    let mut cells = vec![String::new()];
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'|') => {
                cells.last_mut().expect("never empty").push('|');
                chars.next();
            }
            '|' => cells.push(String::new()),
            c => cells.last_mut().expect("never empty").push(c),
        }
    }
    cells.into_iter().map(|c| c.trim().to_string()).collect()
}

/// The URL of the first markdown link in a cell.
fn link_target(cell: &str) -> Option<String> {
    let start = cell.find("](")? + 2;
    let end = cell[start..].find(')')? + start;
    Some(cell[start..end].to_string())
}

/// `[SAFE](…)` or `*pending*` to the grade text.
fn grade(cell: &str) -> String {
    let text = match (cell.find('['), cell.find("](")) {
        (Some(open), Some(close)) if open < close => &cell[open + 1..close],
        _ => cell,
    };
    text.trim_matches(['*', '_', ' ']).to_string()
}

/// `73.6k`, `1,315`, `2.1m` or `5`.
fn parse_stars(cell: &str) -> Option<u32> {
    let s = cell.trim().replace(',', "").to_lowercase();
    let (num, scale) = match s.strip_suffix('k') {
        Some(n) => (n, 1e3),
        None => match s.strip_suffix('m') {
            Some(n) => (n, 1e6),
            None => (s.as_str(), 1.0),
        },
    };
    num.trim()
        .parse::<f64>()
        .ok()
        .map(|n| (n * scale).round() as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    const README: &str = r#"# Awesome Claude Video Skills

## Contents

- [Made with Claude Opus 5.5](#made-with-opus-55)

<a id="tested"></a>
## 🧪 Tested end to end

| # | Skill | ★ | Checks passed (of 4) | Lines of copy readable (of 5) | Sound | Look, by eye | Time to make |  |
|---|---|---|---|---|---|---|---|---|
| 1 | [explainroo](https://github.com/vincentsch/explainroo) | 523 | 4/4 | 5/5 | Yes | A look of its own | 2.0 min | [evidence](https://agentskillshub.top/best-runs/video/vincentsch__explainroo.html) |
| 3 | [skills](https://github.com/vibe-motion/skills) | 1,315 | 4/4 | 5/5 | Yes | A look of its own | 4.4 min | [evidence](https://agentskillshub.top/x.html) |

<a id="made-with-opus-55"></a>
## Made with Claude Opus 5.5

| Repo | Stars | What it does | Security |
|---|---:|---|---|
| [JohnHeibel/PDoomVideo](https://github.com/JohnHeibel/PDoomVideo) | 2.6k | Source code for the music video | [SAFE](https://agentskillshub.top/skill/JohnHeibel/PDoomVideo/) |

<a id="type-general"></a>
## 🧱 Frameworks & toolkits

<table><tr>
<td align="center" valign="top"><a href="https://github.com/heygen-com/hyperframes"><img src="x.jpg"></a></td>
</tr></table>

| Repo | Stars | What it does | Security |
|---|---:|---|---|
| [heygen-com/hyperframes](https://github.com/heygen-com/hyperframes) | 73.6k | Write HTML. Render video. Built for agents. | [SAFE](https://agentskillshub.top/skill/heygen-com/hyperframes/) |
| [vibe-motion/skills](https://github.com/vibe-motion/skills) | 1.4k | agent skills for vibe motion | [SAFE](https://agentskillshub.top/skill/vibe-motion/skills/) |
| [kangarooking/director-skills](https://github.com/kangarooking/director-skills) | 245 | 导演Skill \| Director Skills: Open-source Agent Skills | [SAFE](https://agentskillshub.top/skill/kangarooking/director-skills/) |

<a id="type-promo"></a>
## 📣 Promo & demos

| Repo | Stars | What it does | Security |
|---|---:|---|---|
| [vincentsch/explainroo](https://github.com/vincentsch/explainroo) | 600 | Brief to film in two minutes | [SAFE](https://agentskillshub.top/skill/vincentsch/explainroo/) |
| [vibe-motion/skills](https://github.com/vibe-motion/skills) | 1.4k | agent skills for vibe motion | [SAFE](https://agentskillshub.top/skill/vibe-motion/skills/) |
| [someone/risky](https://github.com/someone/risky) | 9,999 | Big but risky | [CAUTION](https://agentskillshub.top/skill/someone/risky/) |
| [someone/new](https://github.com/someone/new) | 7 | Not graded yet | *pending* |

**Security** is the grade of the repo's README.

## Related collections

| Repo | Stars | What it does | Security |
|---|---:|---|---|
| [not/listed](https://github.com/not/listed) | 1 | ignored | [SAFE](https://x) |
"#;

    #[test]
    fn parses_the_awesome_list_readme() {
        let (categories, entries) = parse_readme(README);
        assert_eq!(
            categories,
            vec![
                Category {
                    id: "general".into(),
                    title: "🧱 Frameworks & toolkits".into()
                },
                Category {
                    id: "promo".into(),
                    title: "📣 Promo & demos".into()
                },
            ]
        );
        let get = |repo: &str| entries.iter().find(|e| e.repo == repo).unwrap();
        assert_eq!(entries.len(), 7, "{entries:#?}");
        let hyper = get("heygen-com/hyperframes");
        assert_eq!(
            (hyper.stars, hyper.security.as_str(), hyper.tested),
            (73_600, "SAFE", false)
        );
        assert_eq!(hyper.url, "https://github.com/heygen-com/hyperframes");
        let vibe = get("vibe-motion/skills");
        assert_eq!((vibe.stars, vibe.tested), (1_400, true));
        assert_eq!(vibe.categories, vec!["general", "promo"]);
        assert_eq!(vibe.description, "agent skills for vibe motion");
        let explainroo = get("vincentsch/explainroo");
        assert_eq!(
            (
                explainroo.stars,
                explainroo.tested,
                explainroo.categories.clone()
            ),
            (600, true, vec!["promo".to_string()])
        );
        assert_eq!(
            get("kangarooking/director-skills").description,
            "导演Skill | Director Skills: Open-source Agent Skills"
        );
        assert_eq!(get("someone/risky").security, "CAUTION");
        assert_eq!(get("someone/new").security, "pending");
        let opus = get("JohnHeibel/PDoomVideo");
        assert_eq!((opus.stars, opus.categories.is_empty()), (2_600, true));
        assert_eq!(parse_stars("1,315"), Some(1_315));

        let catalog = Catalog {
            source_commit: "x".into(),
            fetched_at: Utc::now(),
            categories,
            entries,
        };
        let promo: Vec<&str> = recommended(&catalog, VideoKind::Promo, 10)
            .iter()
            .map(|e| e.repo.as_str())
            .collect();
        assert_eq!(
            promo,
            ["vibe-motion/skills", "vincentsch/explainroo"],
            "SAFE only, tested first, then stars"
        );

        // Only what shares something telling with the picked one, and nothing without a SAFE grade.
        let skill = |name: &str, description: &str| InstalledSkill {
            name: name.into(),
            description: description.into(),
            dir: PathBuf::new(),
            origin: Origin::Own,
            has_look: false,
            notes: Vec::new(),
        };
        let mine = [
            skill("doom-animation", "Make animated videos in code"),
            skill("moonlit-horror", "Glowing eyes in the woods"),
            skill("director-notes", "Directs a scene like a movie director"),
        ];
        let goes = |name: &str| -> Vec<Option<String>> {
            let found = goes_with(&mine, &catalog, name, 5);
            found.into_iter().map(|found| found.add).collect()
        };
        assert!(
            goes("doom-animation").is_empty(),
            "code and video say nothing"
        );
        assert_eq!(goes("moonlit-horror"), [Some("add veecut:eyeshine".into())]);
        assert!(goes("not-here").is_empty());
        let found: Vec<&str> = search(&catalog, "director", Some("frameworks"))
            .iter()
            .map(|e| e.repo.as_str())
            .collect();
        assert_eq!(found, ["kangarooking/director-skills"]);
    }

    #[test]
    fn lock_round_trips() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(LOCK_FILE);
        assert_eq!(Lock::load(&path).unwrap(), Lock::default());
        let lock = Lock {
            repos: vec![LockedRepo {
                repo: "remotion-dev/skills".into(),
                commit: "0123456789abcdef0123456789abcdef01234567".into(),
                skills: vec!["remotion".into(), "remotion-dev-video".into()],
                license: Some("MIT".into()),
                security: "SAFE".into(),
                installed_at: Utc::now(),
                source: None,
                sha256: None,
                notes: Vec::new(),
                branch: Some("main".into()),
                installed_sha256: BTreeMap::from([("remotion".into(), "0".repeat(64))]),
                etag: None,
                last_modified: None,
            }],
            ..Lock::default()
        };
        lock.save(&path).unwrap();
        assert!(
            fs::read_to_string(&path)
                .unwrap()
                .starts_with("{\n  \"version\": 1,")
        );
        let loaded = Lock::load(&path).unwrap();
        assert_eq!(loaded, lock);
        assert!(loaded.get("Remotion-Dev/Skills").is_some());
    }

    #[test]
    fn unsafe_lock_names_fail_before_removing_any_skill_dirs() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace {
            root: tmp.path().join("workspace"),
        };
        fs::create_dir_all(&ws.root).unwrap();
        let outside = tmp.path().join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("sentinel"), "keep").unwrap();
        for base in ws.skill_dirs() {
            fs::create_dir_all(base.join("valid-skill")).unwrap();
            fs::create_dir_all(base.join("veecut")).unwrap();
            fs::create_dir_all(base.parent().unwrap().join("outside")).unwrap();
        }
        let mut lock = Lock {
            repos: vec![github_entry("repo", 1, None)],
            ..Lock::default()
        };
        let lock_path = ws.root.join(LOCK_FILE);
        for unsafe_name in [
            "../outside",
            outside.to_str().unwrap(),
            "",
            ".",
            "..",
            "nested/skill",
            "nested\\skill",
            "veecut",
            "VeeCut",
            "valid-skill/",
        ] {
            lock.repos[0].skills = vec!["valid-skill".into(), unsafe_name.into()];
            lock.save(&lock_path).unwrap();
            for result in [remove(&ws, "owner/repo"), update(&ws, None).map(|_| ())] {
                let error = result.unwrap_err();
                assert!(error.to_string().contains("unsafe skill name"), "{error:#}");
            }
            assert_eq!(
                fs::read_to_string(outside.join("sentinel")).unwrap(),
                "keep"
            );
            for base in ws.skill_dirs() {
                assert!(base.join("valid-skill").is_dir());
                assert!(base.join("veecut").is_dir());
                assert!(base.parent().unwrap().join("outside").is_dir());
            }
        }

        lock.repos[0].skills = vec!["valid-skill".into()];
        lock.save(&lock_path).unwrap();
        remove(&ws, "owner/repo").unwrap();
        for base in ws.skill_dirs() {
            assert!(!base.join("valid-skill").exists());
            assert!(base.join("veecut").is_dir());
        }
        assert!(outside.join("sentinel").is_file());
        assert!(installed(&ws).unwrap().repos.is_empty());
    }

    #[test]
    fn names_and_repos_are_sanitized() {
        assert_eq!(
            frontmatter_name("---\nname: \"My Skill/../x\"\ndescription: d\n---\n# x"),
            Some("My-Skill-..-x".into())
        );
        assert_eq!(frontmatter_name("# no frontmatter\nname: x"), None);
        assert_eq!(
            normalize_repo("https://github.com/remotion-dev/skills.git").unwrap(),
            "remotion-dev/skills"
        );
        assert_eq!(normalize_repo("github.com/a/b/tree/main").unwrap(), "a/b");
        assert!(normalize_repo("../etc").is_err());
        assert!(normalize_repo("justone").is_err());
    }

    /// A GitHub entry for skill `name`, pinned to commit `n`.
    fn github_entry(name: &str, n: u64, branch: Option<&str>) -> LockedRepo {
        LockedRepo {
            repo: format!("owner/{name}"),
            commit: format!("{n:040x}"),
            skills: vec![name.to_string()],
            license: None,
            security: "SAFE".into(),
            installed_at: Utc::now(),
            source: None,
            sha256: None,
            notes: Vec::new(),
            branch: branch.map(str::to_owned),
            installed_sha256: BTreeMap::new(),
            etag: None,
            last_modified: None,
        }
    }

    /// An HTTP answer as GitHub would send it.
    fn reply(
        status: u16,
        headers: &[(&str, &str)],
        body: impl Into<Vec<u8>>,
    ) -> ureq::http::Response<ureq::Body> {
        let mut builder = ureq::http::Response::builder().status(status);
        for &(name, value) in headers {
            builder = builder.header(name, value);
        }
        builder.body(ureq::Body::builder().data(body)).unwrap()
    }

    /// A gzipped tar of `files`, as codeload.github.com serves a commit.
    fn tarball(files: &[(&str, &str)]) -> Vec<u8> {
        let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(
            Vec::new(),
            flate2::Compression::default(),
        ));
        for (name, text) in files {
            let mut header = tar::Header::new_gnu();
            header.set_size(text.len() as u64);
            header.set_mode(0o644);
            tar.append_data(&mut header, name, text.as_bytes()).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap()
    }

    /// `update` of every entry with `answers` standing in for the network; returns the reports
    /// and every URL asked, in order. `answers` also gets the number of the request.
    fn update_offline(
        ws: &Workspace,
        answers: impl Fn(&str, usize) -> ureq::http::Response<ureq::Body>,
    ) -> (Vec<UpdateReport>, Vec<String>) {
        let mut asked = Vec::new();
        let reports = update_where(ws, None, false, true, &mut |url: &str, _: &str| {
            asked.push(url.to_string());
            answer(url, answers(url, asked.len()))
        })
        .unwrap();
        (reports, asked)
    }

    #[test]
    fn update_asks_github_once_per_repo_and_stops_at_its_rate_limit() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace {
            root: tmp.path().to_path_buf(),
        };
        let lock = Lock {
            repos: (0..40)
                .map(|n| github_entry(&format!("skill-{n}"), n, Some("main")))
                .collect(),
            ..Lock::default()
        };
        lock.save(&ws.root.join(LOCK_FILE)).unwrap();
        let reset = (Utc::now() + TimeDelta::minutes(20))
            .timestamp()
            .to_string();
        let (reports, asked) = update_offline(&ws, |url, n| {
            if n > 25 {
                return reply(
                    403,
                    &[
                        ("x-ratelimit-remaining", "0"),
                        ("x-ratelimit-reset", reset.as_str()),
                    ],
                    r#"{"message":"API rate limit exceeded"}"#,
                );
            }
            let n: u64 = url
                .split("skill-")
                .nth(1)
                .unwrap()
                .split('/')
                .next()
                .unwrap()
                .parse()
                .unwrap();
            reply(200, &[], format!("{n:040x}"))
        });
        assert_eq!(asked.len(), 26, "{asked:#?}");
        assert!(
            asked.iter().all(
                |url| url.starts_with("https://api.github.com/repos/owner/skill-")
                    && url.ends_with("/commits/main")
            ),
            "only head lookups: {asked:#?}"
        );
        assert_eq!(reports.len(), 40);
        for report in &reports[..25] {
            assert!(
                !report.updated && report.skipped.is_none() && report.error.is_none(),
                "{report:?}"
            );
        }
        for report in &reports[25..] {
            let reason = report.skipped.as_deref().unwrap_or_default();
            assert!(
                reason.starts_with("Not checked: ")
                    && reason.contains("GITHUB_TOKEN=<a token> to the workspace .env")
                    && reason.contains("try again after "),
                "{report:?}"
            );
            assert!(!report.updated && report.error.is_none() && report.to == report.from);
        }
    }

    #[test]
    fn old_lock_learns_its_branch_and_update_keeps_local_edits() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace {
            root: tmp.path().to_path_buf(),
        };
        for root in ws.skill_dirs() {
            for name in ["tool", "still"] {
                fs::create_dir_all(root.join(name)).unwrap();
                fs::write(
                    root.join(name).join("SKILL.md"),
                    format!("---\nname: {name}\n---\nold\n"),
                )
                .unwrap();
            }
        }
        // Written before the lock had a version, branches or folder digests.
        let old = |name: &str, n: u64| {
            format!(
                r#"{{"repo":"owner/{name}","commit":"{n:040x}","skills":["{name}"],"license":null,"security":"SAFE","installed_at":"2026-11-05T00:00:00Z"}}"#
            )
        };
        fs::write(
            ws.root.join(LOCK_FILE),
            format!(r#"{{"repos":[{},{}]}}"#, old("tool", 1), old("still", 7)),
        )
        .unwrap();
        let new = "---\nname: tool\n---\nnew\n";
        let archive = tarball(&[("tool-0002/SKILL.md", new)]);
        let tool_head = std::cell::Cell::new(2u64);
        let answers = |url: &str, _: usize| {
            let body: Vec<u8> = match url {
                "https://api.github.com/repos/owner/tool" => {
                    r#"{"full_name":"owner/tool","default_branch":"trunk","license":{"spdx_id":"MIT"}}"#.into()
                }
                "https://api.github.com/repos/owner/still" => {
                    r#"{"full_name":"owner/still","default_branch":"main","license":null}"#.into()
                }
                "https://api.github.com/repos/owner/tool/commits/trunk" => {
                    format!("{:040x}", tool_head.get()).into_bytes()
                }
                "https://api.github.com/repos/owner/still/commits/main" => {
                    format!("{:040x}", 7).into_bytes()
                }
                _ if url.starts_with("https://codeload.github.com/owner/tool/tar.gz/") => {
                    archive.clone()
                }
                _ => panic!("unexpected request {url}"),
            };
            reply(200, &[], body)
        };
        let heads = [
            "https://api.github.com/repos/owner/tool/commits/trunk",
            "https://api.github.com/repos/owner/still/commits/main",
        ];

        // Repository details once for each entry without a branch, reused for the install.
        let (reports, asked) = update_offline(&ws, answers);
        let download = format!("https://codeload.github.com/owner/tool/tar.gz/{:040x}", 2);
        assert_eq!(
            asked,
            [
                "https://api.github.com/repos/owner/tool",
                heads[0],
                download.as_str(),
                "https://api.github.com/repos/owner/still",
                heads[1],
            ]
        );
        assert!(reports[0].updated && reports[0].to == format!("{:040x}", 2));
        assert!(!reports[1].updated && reports[1].skipped.is_none() && reports[1].error.is_none());
        let lock = installed(&ws).unwrap();
        let tool = lock.get("owner/tool").unwrap();
        assert_eq!(
            (tool.branch.as_deref(), tool.license.as_deref()),
            (Some("trunk"), Some("MIT"))
        );
        assert!(tool.installed_sha256.contains_key("tool"));
        assert_eq!(
            lock.get("owner/still").unwrap().branch.as_deref(),
            Some("main")
        );
        for root in ws.skill_dirs() {
            assert_eq!(fs::read_to_string(root.join("tool/SKILL.md")).unwrap(), new);
        }

        // With branches recorded, one head lookup each. An update moves its entry to the end of
        // the lock, so the order of the lookups is not part of the promise.
        let mut sorted_heads = heads;
        sorted_heads.sort_unstable();
        let (reports, mut asked) = update_offline(&ws, answers);
        asked.sort_unstable();
        assert_eq!(asked, sorted_heads);
        assert!(
            reports
                .iter()
                .all(|r| !r.updated && r.skipped.is_none() && r.error.is_none())
        );

        // A skill edited on this computer is kept: no details, no download, same bytes.
        let mine = ws.skill_dirs()[1].join("tool/SKILL.md");
        let edited = "---\nname: tool\n---\nmy own steps\n";
        fs::write(&mine, edited).unwrap();
        tool_head.set(3);
        let (reports, mut asked) = update_offline(&ws, answers);
        asked.sort_unstable();
        assert_eq!(asked, sorted_heads);
        let kept = reports
            .iter()
            .find(|report| report.repo == "owner/tool")
            .unwrap();
        assert!(
            kept.skipped
                .as_deref()
                .is_some_and(|why| why.contains("changed on this computer")),
            "{:?}",
            kept.skipped
        );
        assert!(!kept.updated);
        assert_eq!(fs::read_to_string(&mine).unwrap(), edited);
        assert_eq!(
            fs::read_to_string(ws.skill_dirs()[0].join("tool/SKILL.md")).unwrap(),
            new
        );
        assert_eq!(
            installed(&ws).unwrap().get("owner/tool").unwrap().commit,
            format!("{:040x}", 2)
        );
    }

    #[test]
    fn an_archive_that_unpacks_past_the_limit_installs_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace {
            root: tmp.path().to_path_buf(),
        };
        // Nine skills, each inside the last. A 24 MB file in the innermost belongs to all of them,
        // so an archive of a few KB unpacks to 216 MB.
        let folders: Vec<_> = (0..9)
            .map(|n| format!("tool-1/{}", "a/".repeat(n)))
            .collect();
        let big = "x".repeat(24 * 1024 * 1024);
        let mut files: Vec<_> = folders
            .iter()
            .map(|folder| (format!("{folder}SKILL.md"), "---\nname: tool\n---\n"))
            .collect();
        files.push((format!("{}big.txt", folders[8]), &big));
        let files: Vec<_> = files
            .iter()
            .map(|(name, text)| (name.as_str(), *text))
            .collect();
        let archive = tarball(&files);
        assert!(archive.len() < 100_000);
        let error = install_at(
            &mut |_, _| Ok(reply(200, &[], archive.clone())),
            &ws,
            "owner/tool",
            "1",
            "main",
            None,
            "SAFE".into(),
        )
        .unwrap_err();
        assert!(error.to_string().contains("over 200 MB"), "{error:#}");
        assert!(ws.skill_dirs().iter().all(|dir| !dir.exists()));
        assert!(!ws.root.join(LOCK_FILE).exists());
    }

    #[test]
    fn plain_http_is_refused_before_connecting() {
        let error = fetch("http://127.0.0.1:9/skill.zip", "application/octet-stream").unwrap_err();
        assert!(error.to_string().contains("not HTTPS"), "{error:#}");
    }

    #[test]
    fn a_check_names_newer_safe_skills_and_changes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace {
            root: tmp.path().to_path_buf(),
        };
        let mut risky = github_entry("risky", 3, Some("main"));
        risky.security = "CAUTION".into();
        let mut added = github_entry("added", 4, None);
        added.source = Some("url:https://example.org/added.zip".into());
        let lock = Lock {
            // The first entry is from before branches were recorded; a check must not save one.
            repos: vec![
                github_entry("moved", 1, None),
                github_entry("still", 2, Some("main")),
                risky,
                added,
            ],
            ..Lock::default()
        };
        let path = ws.root.join(LOCK_FILE);
        lock.save(&path).unwrap();
        let before = fs::read(&path).unwrap();
        let reports = update_where(&ws, None, true, false, &mut |url: &str, _: &str| {
            let body = match url {
                "https://api.github.com/repos/owner/moved" => {
                    r#"{"full_name":"owner/moved","default_branch":"trunk","license":null}"#.into()
                }
                "https://api.github.com/repos/owner/moved/commits/trunk" => format!("{:040x}", 9),
                "https://api.github.com/repos/owner/still/commits/main" => format!("{:040x}", 2),
                _ => panic!("unexpected request {url}"),
            };
            Ok(reply(200, &[], body))
        })
        .unwrap();
        let named: Vec<_> = reports
            .iter()
            .map(|r| (r.repo.as_str(), r.available(), r.updated))
            .collect();
        assert_eq!(
            named,
            [("owner/moved", true, false), ("owner/still", false, false)]
        );
        assert_eq!(fs::read(&path).unwrap(), before);
    }

    #[test]
    fn lock_from_a_newer_veecut_is_listed_but_never_rewritten() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace {
            root: tmp.path().join("workspace"),
        };
        for root in ws.skill_dirs() {
            fs::create_dir_all(root.join("kept")).unwrap();
            fs::write(root.join("kept/SKILL.md"), "---\nname: kept\n---\n").unwrap();
        }
        let path = ws.root.join(LOCK_FILE);
        let newer = format!(
            r#"{{"version":{},"repos":[{{"repo":"local/kept","commit":"abc","skills":["kept"],"license":null,"security":"","installed_at":"2026-12-01T00:00:00Z","source":"path:/nowhere","added_later":true}}]}}"#,
            LOCK_VERSION + 1
        );
        fs::write(&path, &newer).unwrap();
        let lock = installed(&ws).unwrap();
        assert_eq!(lock.version, LOCK_VERSION + 1);
        assert_eq!(
            installed_skills(&ws).unwrap()[0].origin,
            Origin::Added("path:/nowhere".into())
        );
        let source = tmp.path().join("other");
        fs::create_dir_all(&source).unwrap();
        fs::write(source.join("SKILL.md"), "---\nname: other\n---\n").unwrap();
        for error in [
            remove(&ws, "kept").unwrap_err(),
            update(&ws, None).unwrap_err(),
            add(&ws, source.to_str().unwrap()).unwrap_err(),
            lock.save(&path).unwrap_err(),
        ] {
            assert!(
                error.to_string().contains("written by a newer VeeCut"),
                "{error:#}"
            );
        }
        assert_eq!(fs::read_to_string(&path).unwrap(), newer);
        for root in ws.skill_dirs() {
            assert!(root.join("kept/SKILL.md").is_file());
            assert!(!root.join("other").exists());
        }
    }

    #[test]
    fn rate_limit_answers_are_told_from_other_refusals() {
        let api = "https://api.github.com/repos/owner/x/commits/main";
        // Some(true): rate limit with a time to try again; Some(false): without one.
        let limited = |result: Result<ureq::http::Response<ureq::Body>>| {
            result
                .err()
                .unwrap()
                .downcast_ref::<RateLimited>()
                .map(|limit| limit.until.is_some())
        };
        assert_eq!(
            limited(answer(api, reply(429, &[("retry-after", "60")], ""))),
            Some(true)
        );
        let secondary = r#"{"message":"You have exceeded a secondary rate limit"}"#;
        assert_eq!(
            limited(answer(api, reply(403, &[], secondary))),
            Some(false)
        );
        let blocked = r#"{"message":"Repository access blocked"}"#;
        assert_eq!(limited(answer(api, reply(403, &[], blocked))), None);
        let drive = "https://drive.usercontent.google.com/download?id=x";
        assert_eq!(limited(answer(drive, reply(429, &[], ""))), None);
        assert!(answer(drive, reply(304, &[], "")).is_ok());
    }
}
