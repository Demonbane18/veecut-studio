//! Free, licence-tracked footage, pictures, music and sounds: search, contact sheets, download and provenance.
//!
//! Providers: NASA Image and Video Library, Wikimedia Commons, Internet Archive, Openverse (all
//! keyless) and Pexels (only with `PEXELS_API_KEY`). Every candidate carries its licence and a
//! flag when a person must check the rights; a final render refuses flagged files nobody
//! approved. The source list and the traps (NASA links that redirect, check pages that look
//! like files) are ideas from NextPhase Editor V1's published notes; the code is VeeCut's own.

mod archive;
mod commons;
mod nasa;
mod openverse;
mod pexels;
mod rights;
mod sheet;

use std::collections::BTreeSet;
use std::fs;
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail, ensure};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::media;
use crate::ops::{self, Op};
use crate::project::{AssetKind, AssetRole, Backdrop, Project, Source};
use crate::workspace::Workspace;

pub use sheet::contact_sheet;

/// Largest video file `fetch` downloads. Documentary shots use a few seconds of each file, so
/// bigger renditions only slow a first `--find` down; a skipped file falls through to the next.
pub const VIDEO_CAP: u64 = 150 * 1024 * 1024;
/// Largest picture file `fetch` downloads.
pub const IMAGE_CAP: u64 = 40 * 1024 * 1024;
/// Largest music or sound file `fetch` downloads: half an hour of good MP3.
pub const AUDIO_CAP: u64 = 80 * 1024 * 1024;

/// Wikimedia asks every client for a descriptive User-Agent with a contact.
const USER_AGENT: &str = "VeeCutStudio/0.1 (https://github.com/Demonbane18/veecut-studio)";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    Nasa,
    Commons,
    Archive,
    Openverse,
    /// Only with `PEXELS_API_KEY`.
    Pexels,
}

impl Provider {
    pub const ALL: [Provider; 5] = [
        Provider::Nasa,
        Provider::Commons,
        Provider::Archive,
        Provider::Openverse,
        Provider::Pexels,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Provider::Nasa => "nasa",
            Provider::Commons => "commons",
            Provider::Archive => "archive",
            Provider::Openverse => "openverse",
            Provider::Pexels => "pexels",
        }
    }

    /// The name used in credit lines.
    pub fn label(self) -> &'static str {
        match self {
            Provider::Nasa => "NASA",
            Provider::Commons => "Wikimedia Commons",
            Provider::Archive => "Internet Archive",
            Provider::Openverse => "Openverse",
            Provider::Pexels => "Pexels",
        }
    }

    /// Every keyless provider, plus Pexels when it has a key (`config::provider_key`).
    pub fn available() -> Vec<Provider> {
        Provider::ALL
            .into_iter()
            .filter(|p| *p != Provider::Pexels || pexels::key().is_some())
            .collect()
    }

    pub fn parse(name: &str) -> Result<Provider> {
        let name = name.trim().to_lowercase();
        Provider::ALL
            .into_iter()
            .find(|p| p.as_str() == name)
            .ok_or_else(|| {
                anyhow!(
                    "unknown provider {name:?}; use nasa, commons, archive, openverse or pexels"
                )
            })
    }

    /// Whether it has music and sounds.
    pub fn has_audio(self) -> bool {
        matches!(self, Provider::Openverse | Provider::Commons)
    }

    /// Asks for sounds only where [`Provider::has_audio`].
    fn search(self, query: &str, kind: Option<MediaKind>, count: usize) -> Result<Vec<Candidate>> {
        let list = match self {
            Provider::Nasa => nasa::search(query, kind, count),
            Provider::Commons => commons::search(query, kind, count),
            Provider::Archive => archive::search(query, kind, count),
            Provider::Openverse => openverse::search(query, kind, count),
            Provider::Pexels => pexels::search(query, kind, count),
        }?;
        Ok(list.into_iter().map(Candidate::tidy).collect())
    }

    /// The candidate with fresh rights, and its downloadable files, best first.
    fn resolve(self, id: &str) -> Result<(Candidate, Vec<String>)> {
        let (c, files) = match self {
            Provider::Nasa => nasa::resolve(id),
            Provider::Commons => commons::resolve(id),
            Provider::Archive => archive::resolve(id),
            Provider::Openverse => openverse::resolve(id),
            Provider::Pexels => pexels::resolve(id),
        }?;
        Ok((c.tidy(), files.iter().map(|f| safe_url(f)).collect()))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    Image,
    Video,
    Music,
    /// A sound effect.
    Sound,
}

impl MediaKind {
    /// Something to hear, not to see.
    pub fn is_audio(self) -> bool {
        matches!(self, MediaKind::Music | MediaKind::Sound)
    }

    /// The id of a music or sound file with what it is in front, `music/123`: no provider can tell
    /// a song from a sound effect by the file, so what it was found as is what it is.
    fn audio_id(self, id: &str) -> String {
        match self {
            MediaKind::Sound => format!("sound/{id}"),
            _ => format!("music/{id}"),
        }
    }

    /// What [`MediaKind::audio_id`] made, apart again. `None` is a picture or a video.
    fn of_audio(id: &str) -> Option<(MediaKind, &str)> {
        match id.split_once('/')? {
            ("music", id) => Some((MediaKind::Music, id)),
            ("sound", id) => Some((MediaKind::Sound, id)),
            _ => None,
        }
    }

    /// The most bytes a file of this kind may have.
    pub(crate) fn cap(self) -> u64 {
        match self {
            MediaKind::Video => VIDEO_CAP,
            MediaKind::Image => IMAGE_CAP,
            MediaKind::Music | MediaKind::Sound => AUDIO_CAP,
        }
    }
}

/// One search result.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Candidate {
    /// `<provider>:<the provider's id>`, for example `nasa:PIA01637`.
    pub id: String,
    pub provider: Provider,
    pub kind: MediaKind,
    pub title: String,
    /// The page that describes the file.
    pub page_url: String,
    /// A small picture of it. For music and sounds the file itself, to listen to it first.
    pub thumb_url: String,
    /// Pixels; 0 when the provider does not say before download.
    pub width: u32,
    pub height: u32,
    /// Seconds; 0 for pictures, or when unknown before download.
    pub duration: f64,
    /// VeeCut's short form: "public domain", "CC0", "CC BY 4.0", "Pexels License", "unknown"...
    pub license: String,
    pub license_url: Option<String>,
    pub author: Option<String>,
    /// The rights are unclear, so a person must check before a final render.
    pub flag: bool,
    pub flag_reason: Option<String>,
}

impl Candidate {
    /// Fills the licence fields from any licence text (see [`rights::classify`]).
    fn set_rights(&mut self, text: &str) {
        let r = match self.kind.is_audio() {
            true => rights::classify_audio(text),
            false => rights::classify(text),
        };
        self.license = r.license;
        self.flag = r.flag.is_some();
        self.flag_reason = r.flag;
    }

    /// Flags the candidate for a reason besides its licence (keeps the first reason).
    fn flag_for(&mut self, reason: Option<String>) {
        if let Some(reason) = reason
            && !self.flag
        {
            self.flag = true;
            self.flag_reason = Some(reason);
        }
    }

    /// Addresses as valid URIs: some providers send spaces and non-ASCII characters raw
    /// (NASA ids like "Moon and Saturn").
    fn tidy(mut self) -> Candidate {
        self.page_url = safe_url(&self.page_url);
        self.thumb_url = safe_url(&self.thumb_url);
        self.license_url = self.license_url.as_deref().map(safe_url);
        self
    }

    /// The provenance record for the project.
    pub fn source(&self) -> Source {
        Source {
            url: self.page_url.clone(),
            title: self.title.clone(),
            author: self.author.clone(),
            license: self.license.clone(),
            license_url: self.license_url.clone(),
            credit: Some(rights::credit(self)),
            provider: self.provider.as_str().to_string(),
            flag: self.flag,
            flag_reason: self.flag_reason.clone(),
            approved: false,
            retrieved: chrono::Local::now().format("%Y-%m-%d").to_string(),
        }
    }

    /// A blank candidate the provider parsers fill in.
    fn new(provider: Provider, id: &str, kind: MediaKind) -> Candidate {
        Candidate {
            id: format!("{}:{id}", provider.as_str()),
            provider,
            kind,
            title: String::new(),
            page_url: String::new(),
            thumb_url: String::new(),
            width: 0,
            height: 0,
            duration: 0.0,
            license: "unknown".into(),
            license_url: None,
            author: None,
            flag: false,
            flag_reason: None,
        }
    }
}

/// Whether Pexels accepts `key`, asked with one tiny search. `Ok(false)` when it refuses;
/// an error when Pexels cannot be reached.
pub fn check_pexels_key(key: &str) -> Result<bool> {
    pexels::check_key(key.trim())
}

#[derive(Clone, Debug, PartialEq)]
pub struct SearchOptions {
    /// `None` is pictures and videos. Music and sounds are only found when asked for.
    pub kind: Option<MediaKind>,
    /// Empty means [`Provider::available`].
    pub providers: Vec<Provider>,
    /// Results asked of each provider (1 to 20).
    pub per_provider: usize,
}

impl Default for SearchOptions {
    fn default() -> Self {
        SearchOptions {
            kind: None,
            providers: Provider::available(),
            per_provider: 4,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SearchResult {
    pub candidates: Vec<Candidate>,
    /// One line per provider that failed or was skipped; the others still answer.
    pub warnings: Vec<String>,
}

/// Searches the providers at the same time. One provider failing never fails the search: its
/// error becomes a warning.
pub fn search(query: &str, opts: &SearchOptions) -> Result<SearchResult> {
    let query = query.trim();
    ensure!(
        !query.is_empty(),
        "say what to look for, for example \"rocket launch\""
    );
    let mut providers = if opts.providers.is_empty() {
        Provider::available()
    } else {
        opts.providers.clone()
    };
    let audio = opts.kind.is_some_and(MediaKind::is_audio);
    if audio {
        providers.retain(|p| p.has_audio());
        ensure!(
            !providers.is_empty(),
            "music and sounds come from openverse and commons; leave the other providers out"
        );
    }
    let count = opts.per_provider.clamp(1, 20);
    let answers: Vec<(Provider, Result<Vec<Candidate>>)> = std::thread::scope(|s| {
        let jobs: Vec<_> = providers
            .iter()
            .map(|&p| (p, s.spawn(move || p.search(query, opts.kind, count))))
            .collect();
        jobs.into_iter()
            .map(|(p, job)| {
                let answer = job
                    .join()
                    .unwrap_or_else(|_| Err(anyhow!("the search crashed")));
                (p, answer)
            })
            .collect()
    });
    let mut out = SearchResult::default();
    let mut seen = BTreeSet::new();
    for (p, answer) in answers {
        match answer {
            Ok(list) => out.candidates.extend(
                list.into_iter()
                    .filter(|c| opts.kind.is_none_or(|k| k == c.kind))
                    // There is enough music that needs nothing but a credit.
                    .filter(|c| !(audio && c.flag))
                    .filter(|c| seen.insert(c.id.clone()))
                    .take(count),
            ),
            Err(e) => out.warnings.push(format!("{}: {e:#}", p.label())),
        }
    }
    Ok(out)
}

/// The first picture of each of these articles of the English Wikipedia, with its rights as Wikimedia
/// Commons has them. Surer than a search where the article is known to be about the thing.
pub fn of_articles(titles: &[String]) -> Result<Vec<(String, Candidate)>> {
    let mut found = Vec::new();
    for some in titles.chunks(50) {
        let answer = commons::of_articles(some)?.into_iter();
        found.extend(answer.map(|(title, c)| (title, c.tidy())));
    }
    Ok(found)
}

/// A downloaded file with its provenance.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Fetched {
    pub path: PathBuf,
    pub source: Source,
    pub candidate: Candidate,
}

/// What `<file>.source.json` holds: the source record plus the candidate it came from.
#[derive(Serialize, Deserialize)]
struct Sidecar {
    #[serde(flatten)]
    source: Source,
    candidate: Candidate,
}

fn download_dir(ws: &Workspace) -> Result<PathBuf> {
    let root = fs::canonicalize(&ws.root)
        .with_context(|| format!("resolving workspace {}", ws.root.display()))?;
    let dir = ws.footage();
    match fs::create_dir(&dir) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e).with_context(|| format!("creating {}", dir.display())),
    }
    let meta = fs::symlink_metadata(&dir)?;
    ensure!(
        !meta.is_symlink(),
        "footage directory must not be a symbolic link: {}",
        dir.display()
    );
    ensure!(
        meta.is_dir(),
        "{} is not a footage directory",
        dir.display()
    );
    ensure!(
        fs::canonicalize(&dir)?.starts_with(&root),
        "footage directory must stay inside workspace {}",
        root.display()
    );
    // ponytail: path checks stop planted links, not live directory swaps; use directory handles
    // for confinement against a writer swapping directories during the download.
    Ok(dir)
}

/// Downloads a candidate into `<ws>/footage/<provider>-<id>.<ext>` through a `.part` file,
/// within [`VIDEO_CAP`] or [`IMAGE_CAP`], checks that ffprobe reads it as the expected kind
/// and writes `<file>.source.json`. An earlier download of the same id is reused.
pub fn fetch(ws: &Workspace, id: &str) -> Result<Fetched> {
    let (provider, key) = id
        .split_once(':')
        .with_context(|| format!("{id:?} is not a footage id; ids look like nasa:PIA01637"))?;
    let provider = Provider::parse(provider)?;
    ensure!(!key.trim().is_empty(), "{id:?} has no id after the colon");
    let dir = download_dir(ws)?;
    let stem = format!("{}-{}", provider.as_str(), file_safe(key));
    if let Some(done) = existing(&dir, &stem)? {
        return Ok(done);
    }
    let (mut candidate, urls) = provider.resolve(key)?;
    ensure!(
        !urls.is_empty(),
        "{id} has no file VeeCut can download (it wants jpg, png or webp pictures, mp4, webm or ogv videos, and mp3, ogg, flac, m4a or wav sound); pick another candidate"
    );
    let cap = candidate.kind.cap();
    let part = dir.join(format!("{stem}.part"));
    let mut errors = Vec::new();
    let mut got = None;
    for url in &urls {
        match download_found(url, &part, cap, candidate.kind) {
            Ok(ext) => {
                got = Some(ext);
                break;
            }
            Err(e) => {
                let _ = fs::remove_file(&part);
                errors.push(format!("{e:#}"));
            }
        }
    }
    let Some(ext) = got else {
        // One line per size tried would repeat the long address; the preferred size's error
        // and the count say enough.
        bail!(
            "could not download {id} (tried {} files; the first: {})",
            errors.len(),
            errors.first().map(String::as_str).unwrap_or("no answer")
        );
    };
    let path = dir.join(format!("{stem}.{ext}"));
    fs::rename(&part, &path).with_context(|| format!("saving {}", path.display()))?;
    let info = check_download(&path, candidate.kind)?;
    candidate.width = info.width;
    candidate.height = info.height;
    candidate.duration = info.duration;
    let source = candidate.source();
    let sidecar = sidecar_path(&path);
    let text = serde_json::to_string_pretty(&Sidecar {
        source: source.clone(),
        candidate: candidate.clone(),
    })?;
    crate::fsutil::write_atomic(&sidecar, (text + "\n").as_bytes())?;
    Ok(Fetched {
        path,
        source,
        candidate,
    })
}

/// Downloads a generated result with the same caps, signature and probe checks as found media.
pub(crate) fn fetch_generated(
    ws: &Workspace,
    id: &str,
    url: &str,
    kind: MediaKind,
    source: &Source,
    stop: &crate::generate::Stop,
    deadline: Instant,
) -> Result<PathBuf> {
    ensure!(
        url.starts_with("https://"),
        "Higgsfield result URL must use https://"
    );
    let dir = download_dir(ws)?;
    let stem = format!("higgsfield-{}", file_safe(id));
    let part = dir.join(format!("{stem}.part"));
    let cap = kind.cap();
    let result = (|| {
        let ext = download(url, &part, cap, kind, true, Some(stop), Some(deadline))?;
        ensure!(
            !stop.is_stopped() && Instant::now() < deadline,
            "Higgsfield download paused; resume the job"
        );
        let path = dir.join(format!("{stem}.{ext}"));
        fs::rename(&part, &path).with_context(|| format!("saving {}", path.display()))?;
        check_download(&path, kind)?;
        crate::fsutil::write_atomic(&sidecar_path(&path), &serde_json::to_vec_pretty(source)?)?;
        Ok(path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&part);
    }
    result
}

fn check_download(path: &Path, kind: MediaKind) -> Result<media::MediaInfo> {
    let want = match kind {
        MediaKind::Image => AssetKind::Image,
        MediaKind::Video => AssetKind::Video,
        MediaKind::Music | MediaKind::Sound => AssetKind::Audio,
    };
    match media::probe(path) {
        Ok(info) if info.kind == want => Ok(info),
        result => {
            let _ = fs::remove_file(path);
            match result {
                Ok(info) => bail!("downloaded {:?}, not {want:?}", info.kind),
                Err(e) => Err(e.context("downloaded media is not readable")),
            }
        }
    }
}

pub(crate) fn sidecar_path(file: &Path) -> PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push(".source.json");
    PathBuf::from(name)
}

/// Imports adjacent fetch provenance; approval must be granted in the receiving project.
pub(crate) fn source_for(file: &Path) -> Result<Option<Source>> {
    let path = sidecar_path(file);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let mut source: Source = serde_json::from_slice(&bytes)
        .with_context(|| format!("reading source record {}", path.display()))?;
    source.approved = false;
    Ok(Some(source))
}

/// An earlier, still readable download of `stem` with its sidecar.
fn existing(dir: &Path, stem: &str) -> Result<Option<Fetched>> {
    let prefix = format!("{stem}.");
    for entry in fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(file) = name
            .strip_suffix(".source.json")
            .filter(|f| f.starts_with(&prefix))
        else {
            continue;
        };
        let path = dir.join(file);
        let Ok(side) = fs::read(entry.path())
            .map_err(anyhow::Error::from)
            .and_then(|b| Ok(serde_json::from_slice::<Sidecar>(&b)?))
        else {
            continue;
        };
        if path.is_file() && media::probe(&path).is_ok() {
            return Ok(Some(Fetched {
                path,
                source: side.source,
                candidate: side.candidate,
            }));
        }
    }
    Ok(None)
}

/// Provider ids as file names: letters, digits, `.`, `_` and `-`; at most 100 characters.
fn file_safe(id: &str) -> String {
    let safe: String = id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '-'
            }
        })
        .take(100)
        .collect();
    safe.trim_matches('.').to_string()
}

/// Adds a fetched file to a project as an asset and records its source through ops. A file the
/// project already uses keeps its asset id and any approval the user gave. Does not save.
pub fn add_to_project(
    ws: &Workspace,
    project: &mut Project,
    project_dir: &Path,
    fetched: &Fetched,
    role: AssetRole,
) -> Result<String> {
    let file = fs::canonicalize(&fetched.path).ok();
    let known = project
        .assets
        .iter()
        .find(|a| file.is_some() && fs::canonicalize(project_dir.join(&a.path)).ok() == file)
        .map(|a| a.id.clone());
    let id = match known {
        Some(id) => id,
        None => ws.add_asset(project, project_dir, &fetched.path, role)?,
    };
    let mut source = fetched.source.clone();
    if let Some(old) = project.sources.get(&id) {
        source.approved = old.approved;
    }
    ops::apply(project, &source_op(project, &id, &source)?)?;
    Ok(id)
}

/// The op that records `source` for `asset`. `set` needs the parent object to exist, and an
/// empty source list is left out of the saved project, so the first source sets the whole map.
pub fn source_op(project: &Project, asset: &str, source: &Source) -> Result<Op> {
    let value = serde_json::to_value(source)?;
    Ok(if project.sources.is_empty() {
        Op::Set {
            path: "/sources".into(),
            value: serde_json::json!({ asset: value }),
        }
    } else {
        Op::Set {
            path: format!("/sources/{}", asset.replace('~', "~0").replace('/', "~1")),
            value,
        }
    })
}

/// Asset ids the edit shows or plays: clips on any track, a picture backdrop and the files
/// filters read.
pub fn used_assets(project: &Project) -> BTreeSet<&str> {
    let clips = || {
        project
            .tracks
            .iter()
            .flat_map(|t| &t.items)
            .filter_map(|i| i.clip())
    };
    let backdrop = match &project.canvas.backdrop {
        Some(Backdrop::Image { asset }) => Some(asset.as_str()),
        _ => None,
    };
    let filters = clips().map(|c| &c.filter).chain([&project.look.filter]);
    clips()
        .map(|c| c.asset.as_str())
        .chain(backdrop)
        .chain(filters.filter_map(|filter| filter.as_ref()?.lut()))
        .collect()
}

/// Flagged sources nobody approved that the edit uses.
pub fn blocking_sources(project: &Project) -> Vec<(String, Source)> {
    let used = used_assets(project);
    project
        .sources
        .iter()
        .filter(|(id, s)| s.blocks_final() && used.contains(id.as_str()))
        .map(|(id, s)| (id.clone(), s.clone()))
        .collect()
}

/// Refuses a final render while [`blocking_sources`] is not empty. Drafts never call this.
pub fn check_final(project: &Project) -> Result<()> {
    let blocking = blocking_sources(project);
    if blocking.is_empty() {
        return Ok(());
    }
    let mut text = String::from(
        "the final render is blocked: the edit uses found files whose rights a person must check first.\n",
    );
    for (id, s) in &blocking {
        text += &format!(
            "- {id} {:?} ({}, {}): {}\n",
            s.title,
            s.license,
            if s.url.is_empty() {
                "no source page"
            } else {
                &s.url
            },
            s.flag_reason.as_deref().unwrap_or("flagged")
        );
    }
    text += "The user must check each licence and then run `veecut sources --approve <asset>` for every file they have the right to use, or replace it. Agents must not approve sources on their own: show this list to the user and ask. Drafts still render.";
    bail!(text)
}

static HTTP: LazyLock<ureq::Agent> = LazyLock::new(|| {
    ureq::Agent::config_builder()
        .user_agent(USER_AGENT)
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .timeout_per_read(Some(Duration::from_secs(60)))
        .build()
        .into()
});

/// A failed request as a readable error.
fn http_error(url: &str, e: ureq::Error) -> anyhow::Error {
    let host = url
        .split("://")
        .nth(1)
        .and_then(|r| r.split('/').next())
        .unwrap_or(url);
    match e {
        ureq::Error::StatusCode(429) => {
            anyhow!("{host} is rate limiting VeeCut; wait a few minutes and search again")
        }
        ureq::Error::StatusCode(401 | 403) => anyhow!("{host} refused the request (HTTP 403)"),
        ureq::Error::StatusCode(code) => anyhow!("{host} answered HTTP {code}"),
        ureq::Error::Timeout(_) => anyhow!("{host} did not answer in time"),
        e => anyhow!("could not reach {host}: {e}"),
    }
}

/// GETs JSON with query parameters and extra headers, within 20 seconds, so one slow provider
/// does not hold a search for long.
fn get_json<T: DeserializeOwned>(
    url: &str,
    query: &[(&str, &str)],
    headers: &[(&str, &str)],
) -> Result<T> {
    let mut req = HTTP
        .get(&safe_url(url))
        .header("Accept", "application/json")
        .query_pairs(query.iter().copied());
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let mut resp = req
        .config()
        .timeout_global(Some(Duration::from_secs(20)))
        .build()
        .call()
        .map_err(|e| http_error(url, e))?;
    resp.body_mut()
        .with_config()
        .limit(16 * 1024 * 1024)
        .read_json()
        .with_context(|| format!("{url} sent an answer VeeCut could not read"))
}

/// GETs a small file (a thumbnail) into memory.
fn get_bytes(url: &str, cap: u64) -> Result<Vec<u8>> {
    let mut resp = HTTP
        .get(&safe_url(&nasa::https(url)))
        .config()
        .https_only(true)
        .timeout_global(Some(Duration::from_secs(20)))
        .build()
        .call()
        .map_err(|e| http_error(url, e))?;
    Ok(resp.body_mut().with_config().limit(cap).read_to_vec()?)
}

fn create_download_part(part: &Path) -> Result<fs::File> {
    match fs::remove_file(part) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e).with_context(|| format!("removing {}", part.display())),
    }
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(part)
        .with_context(|| format!("creating {}", part.display()))
}

/// [`download`] from an address a provider gave. Somebody on the same network could swap a file
/// that comes without encryption, and ffmpeg opens it next.
fn download_found(url: &str, part: &Path, cap: u64, kind: MediaKind) -> Result<&'static str> {
    download(&nasa::https(url), part, cap, kind, true, None, None)
}

/// Streams `url` into `part`, at most `cap` bytes, and returns the file extension its first
/// bytes show. Redirects are followed, with `https_only` never to a plain `http://` address; an
/// HTML check page or the wrong kind of file is refused. Only a generated result has a `stop`.
fn download(
    url: &str,
    part: &Path,
    cap: u64,
    kind: MediaKind,
    https_only: bool,
    stop: Option<&crate::generate::Stop>,
    deadline: Option<Instant>,
) -> Result<&'static str> {
    let remaining = deadline.map(|deadline| deadline.saturating_duration_since(Instant::now()));
    ensure!(
        !stop.is_some_and(crate::generate::Stop::is_stopped)
            && remaining.is_none_or(|time| !time.is_zero()),
        "Higgsfield download paused; resume the job"
    );
    let generated = stop.is_some();
    let label = if generated { "Higgsfield result" } else { url };
    let resp = HTTP
        .get(&safe_url(url))
        .config()
        .https_only(https_only)
        .timeout_global(remaining)
        .timeout_connect(Some(
            remaining
                .map(|time| time.min(Duration::from_secs(5)))
                .unwrap_or(Duration::from_secs(15)),
        ))
        // Stop and the deadline are checked between chunks. A read may wait up to 15 s, so a
        // stalled connection can hold a Stop that long; one second failed healthy but slow CDN
        // answers (a paid batch lost a finished picture to it).
        .timeout_per_read(Some(if stop.is_some() {
            Duration::from_secs(15)
        } else {
            Duration::from_secs(60)
        }))
        .build()
        .call()
        .map_err(|e| {
            if generated {
                match e {
                    ureq::Error::StatusCode(code) => {
                        anyhow!("Higgsfield result answered HTTP {code}")
                    }
                    ureq::Error::Timeout(_) => anyhow!("Higgsfield result download timed out"),
                    _ => anyhow!("could not download the Higgsfield result over HTTPS"),
                }
            } else {
                http_error(url, e)
            }
        })?;
    let mb = |b: u64| b / (1024 * 1024);
    if let Some(len) = resp.body().content_length() {
        ensure!(
            len <= cap,
            "{label} is {} MB, over the {} MB limit",
            mb(len),
            mb(cap)
        );
    }
    let mut body = resp.into_body().into_reader();
    let mut file = BufWriter::new(create_download_part(part)?);
    let mut buf = vec![0u8; 1 << 16];
    let mut head = Vec::with_capacity(16);
    let mut total = 0u64;
    loop {
        ensure!(
            !stop.is_some_and(crate::generate::Stop::is_stopped)
                && deadline.is_none_or(|deadline| Instant::now() < deadline),
            "Higgsfield download paused; resume the job"
        );
        let n = body
            .read(&mut buf)
            .with_context(|| format!("the download of {label} was interrupted; try again"))?;
        if n == 0 {
            break;
        }
        total += n as u64;
        ensure!(total <= cap, "{label} is over the {} MB limit", mb(cap));
        if head.len() < 16 {
            head.extend_from_slice(&buf[..n.min(16 - head.len())]);
        }
        file.write_all(&buf[..n])?;
    }
    file.flush()?;
    let found = match sniff(&head) {
        // One container for both; `check_download` sees what is in it.
        Some(("ogv", _)) if kind.is_audio() => Some(("ogg", kind)),
        Some(("mp4", _)) if kind.is_audio() => Some(("m4a", kind)),
        Some((ext, found)) if kind.is_audio() && found.is_audio() => Some((ext, kind)),
        found => found,
    };
    match found {
        Some((ext, k)) if k == kind => Ok(ext),
        Some((ext, _)) => bail!("{label} sent a {ext} file, not the expected {kind:?}"),
        None => {
            bail!(
                "{label} did not send a picture, video or sound (it may be a check page or an error page)"
            )
        }
    }
}

/// The file type from its first bytes.
pub(crate) fn sniff(head: &[u8]) -> Option<(&'static str, MediaKind)> {
    use MediaKind::{Image, Music, Video};
    let at = |i: usize, s: &[u8]| head.get(i..i + s.len()) == Some(s);
    Some(if at(0, &[0xFF, 0xD8, 0xFF]) {
        ("jpg", Image)
    } else if at(0, b"\x89PNG") {
        ("png", Image)
    } else if at(0, b"RIFF") && at(8, b"WEBP") {
        ("webp", Image)
    } else if at(4, b"ftyp") && at(8, b"qt  ") {
        ("mov", Video)
    } else if at(4, b"ftyp") {
        ("mp4", Video)
    } else if at(0, &[0x1A, 0x45, 0xDF, 0xA3]) {
        ("webm", Video)
    } else if at(0, b"OggS") {
        ("ogv", Video)
    } else if at(0, &[0, 0, 1, 0xBA]) || at(0, &[0, 0, 1, 0xB3]) {
        ("mpg", Video)
    } else if at(0, b"RIFF") && at(8, b"AVI ") {
        ("avi", Video)
    } else if at(0, b"RIFF") && at(8, b"WAVE") {
        ("wav", Music)
    } else if at(0, b"fLaC") {
        ("flac", Music)
    } else if at(0, b"ID3") || (at(0, &[0xFF]) && head.get(1).is_some_and(|b| b & 0xE6 == 0xE2)) {
        // A tag, or the sync word of MPEG layer 3.
        ("mp3", Music)
    } else {
        return None;
    })
}

/// Percent-encodes a URL path segment.
fn encode(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    for b in segment.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out += &format!("%{b:02X}");
        }
    }
    out
}

/// A whole URL with every byte a URI may not hold raw (spaces, quotes, non-ASCII) percent-encoded.
/// Reserved characters and existing `%XX` escapes stay, so it is safe to apply twice.
pub fn safe_url(url: &str) -> String {
    let mut out = String::with_capacity(url.len());
    for b in url.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~:/?#[]@!$&'()*+,;=%".contains(&b) {
            out.push(b as char);
        } else {
            out += &format!("%{b:02X}");
        }
    }
    out
}

/// Plain text from a provider's HTML snippet: tags dropped, common entities decoded,
/// whitespace collapsed.
fn plain(html: &str) -> String {
    let mut text = String::with_capacity(html.len());
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => text.push(c),
            _ => {}
        }
    }
    let text = text
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#039;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ");
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `text` cut to `max` characters on a character boundary, with an ellipsis when cut.
fn clip_text(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut cut: String = text.chars().take(max.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{Asset, Canvas, Item, VideoKind};

    #[test]
    fn a_download_that_can_be_stopped_waits_for_a_slow_first_byte() {
        // A server that takes 1.5 s to answer, as a busy CDN can.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/result.png", listener.local_addr().unwrap());
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image::RgbaImage::new(2, 2))
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let body = png.into_inner();
        let server = std::thread::spawn(move || {
            use std::io::{Read as _, Write as _};
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0u8; 1024];
            let _ = stream.read(&mut request).unwrap();
            std::thread::sleep(Duration::from_millis(1500));
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            stream.write_all(head.as_bytes()).unwrap();
            stream.write_all(&body).unwrap();
        });
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("result.part");
        let stop = crate::generate::Stop::default();
        let deadline = Instant::now() + Duration::from_secs(20);
        let ext = download(
            &url,
            &part,
            IMAGE_CAP,
            MediaKind::Image,
            false,
            Some(&stop),
            Some(deadline),
        )
        .unwrap();
        assert_eq!(ext, "png");
        server.join().unwrap();
    }

    #[test]
    fn found_files_are_asked_for_with_encryption() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let url = format!("http://{address}/song.mp3");
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0u8; 3];
            std::io::Read::read_exact(&mut stream, &mut request).unwrap();
            request
        });
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("song.part");
        assert!(download_found(&url, &part, IMAGE_CAP, MediaKind::Music).is_err());
        // When nobody asked the server, as behind a proxy, this ends its wait and fails the test.
        let _ = std::net::TcpStream::connect(address);
        assert_ne!(&server.join().unwrap(), b"GET");
        // Nor does a server get a request that a redirect or a caller left without it.
        let plain = download(&url, &part, IMAGE_CAP, MediaKind::Music, true, None, None);
        assert!(plain.unwrap_err().to_string().contains("https"));
    }

    #[cfg(unix)]
    fn download_over_planted_part(stem: &str) {
        use std::os::unix::fs::symlink;
        let workspace = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let dir = workspace.path().join("footage");
        fs::create_dir(&dir).unwrap();
        let target = outside.path().join("keep.bin");
        fs::write(&target, b"outside bytes").unwrap();
        let part = dir.join(format!("{stem}.part"));
        symlink(&target, &part).unwrap();
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image::RgbaImage::new(2, 2))
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let png = png.into_inner();
        // The real streaming writer uses this same held file, without a network fixture.
        let mut file = create_download_part(&part).unwrap();
        file.write_all(&png).unwrap();
        drop(file);

        assert_eq!(fs::read(&target).unwrap(), b"outside bytes");
        assert!(!fs::symlink_metadata(&part).unwrap().is_symlink());
        assert_eq!(fs::read(&part).unwrap(), png);
        assert!(
            part.canonicalize()
                .unwrap()
                .starts_with(workspace.path().canonicalize().unwrap())
        );
    }

    #[cfg(unix)]
    #[test]
    fn hf_download_001_generated_part_preserves_outside_target() {
        download_over_planted_part("higgsfield-synthetic");
    }

    #[cfg(unix)]
    #[test]
    fn hf_download_001_found_part_preserves_outside_target() {
        download_over_planted_part("nasa-synthetic");
    }

    #[cfg(unix)]
    fn write_over_planted_sidecar(stem: &str) {
        let workspace = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("keep.json");
        fs::write(&target, b"outside bytes").unwrap();
        let media = workspace.path().join(format!("{stem}.png"));
        image::RgbaImage::new(2, 2).save(&media).unwrap();
        let sidecar = sidecar_path(&media);
        std::os::unix::fs::symlink(&target, &sidecar).unwrap();
        let bytes = serde_json::to_vec(&Source::default()).unwrap();

        crate::fsutil::write_atomic(&sidecar, &bytes).unwrap();

        assert_eq!(fs::read(&target).unwrap(), b"outside bytes");
        assert!(!fs::symlink_metadata(&sidecar).unwrap().is_symlink());
        assert_eq!(fs::read(&sidecar).unwrap(), bytes);
        assert!(
            sidecar
                .canonicalize()
                .unwrap()
                .starts_with(workspace.path().canonicalize().unwrap())
        );
    }

    #[cfg(unix)]
    #[test]
    fn hf_download_001_generated_sidecar_preserves_outside_target() {
        write_over_planted_sidecar("higgsfield-synthetic");
    }

    #[cfg(unix)]
    #[test]
    fn hf_download_001_found_sidecar_preserves_outside_target() {
        write_over_planted_sidecar("nasa-synthetic");
    }

    #[cfg(unix)]
    #[test]
    fn hf_download_001_generated_refuses_symlinked_footage_before_download() {
        let workspace = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let ws = Workspace {
            root: workspace.path().into(),
        };
        let target = outside.path().join("higgsfield-synthetic.part");
        fs::write(&target, b"outside bytes").unwrap();
        std::os::unix::fs::symlink(outside.path(), ws.footage()).unwrap();
        let stop = crate::generate::Stop::default();
        stop.stop(); // Baseline stops before networking, but misses the planted folder.

        let error = fetch_generated(
            &ws,
            "synthetic",
            "https://127.0.0.1:9/synthetic.png",
            MediaKind::Image,
            &Source::default(),
            &stop,
            Instant::now() + Duration::from_secs(1),
        )
        .unwrap_err();

        assert_eq!(fs::read(&target).unwrap(), b"outside bytes");
        assert!(error.to_string().contains("symbolic link"), "{error:#}");
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn hf_download_001_found_refuses_symlinked_footage_before_cache_reuse() {
        let workspace = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let ws = Workspace {
            root: workspace.path().into(),
        };
        let media = outside.path().join("nasa-synthetic.png");
        image::RgbaImage::new(2, 2).save(&media).unwrap();
        // A failed fixture probe must stop this test before provider resolution can run.
        media::probe(&media).expect("synthetic PNG must be readable");
        let bytes = fs::read(&media).unwrap();
        let sidecar = serde_json::to_vec(&Sidecar {
            source: Source::default(),
            candidate: Candidate::new(Provider::Nasa, "synthetic", MediaKind::Image),
        })
        .unwrap();
        fs::write(sidecar_path(&media), &sidecar).unwrap();
        std::os::unix::fs::symlink(outside.path(), ws.footage()).unwrap();

        let result = fetch(&ws, "nasa:synthetic");

        assert_eq!(fs::read(&media).unwrap(), bytes);
        assert_eq!(fs::read(sidecar_path(&media)).unwrap(), sidecar);
        let error = result.expect_err("symlinked footage must be refused");
        assert!(error.to_string().contains("symbolic link"), "{error:#}");
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 2);
    }

    fn flagged(reason: &str) -> Source {
        Source {
            url: "https://example.org/a".into(),
            title: "A tap".into(),
            license: "CC BY-NC 2.0".into(),
            flag: true,
            flag_reason: Some(reason.into()),
            provider: "openverse".into(),
            ..Source::default()
        }
    }

    fn project_with(sources: &[(&str, Source, bool)]) -> Project {
        let mut p = Project::new("t", VideoKind::Documentary, Canvas::vertical());
        for (id, source, used) in sources {
            p.assets.push(Asset {
                id: id.to_string(),
                path: PathBuf::from(format!("{id}.jpg")),
                kind: AssetKind::Image,
                role: AssetRole::Broll,
                duration: 0.0,
                width: 100,
                height: 100,
                fps: 0.0,
                has_audio: false,
            });
            if *used {
                let item: Item = serde_json::from_value(serde_json::json!({
                    "id": format!("clip-{id}"), "start": 0.0, "duration": 1.0, "type": "clip", "asset": id
                }))
                .unwrap();
                p.tracks[1].items.push(item);
            }
            let op = source_op(&p, id, source).unwrap();
            ops::apply(&mut p, &op).unwrap();
        }
        p
    }

    #[test]
    fn final_render_blocks_only_used_flagged_unapproved_sources() {
        let ok = Source {
            license: "CC0".into(),
            ..Source::default()
        };
        let mut approved = flagged("no commercial use (NC)");
        approved.approved = true;
        let p = project_with(&[
            ("asset-1", flagged("no commercial use (NC)"), true),
            ("asset-2", flagged("unused"), false),
            ("asset-3", approved, true),
            ("asset-4", ok, true),
        ]);
        let blocking = blocking_sources(&p);
        assert_eq!(
            blocking
                .iter()
                .map(|(id, _)| id.as_str())
                .collect::<Vec<_>>(),
            ["asset-1"]
        );
        let message = format!("{:#}", check_final(&p).unwrap_err());
        assert!(message.contains("asset-1") && message.contains("CC BY-NC 2.0"));
        assert!(message.contains("veecut sources --approve <asset>"));
        assert!(message.contains("Agents must not approve"));
        assert!(!message.contains("asset-2"));

        let mut cleared = p.clone();
        let approve = Op::Set {
            path: "/sources/asset-1/approved".into(),
            value: serde_json::json!(true),
        };
        ops::apply(&mut cleared, &approve).unwrap();
        assert!(check_final(&cleared).is_ok());

        // The edit also shows a picture behind it and the colors of a filter's file.
        for (path, value) in [
            (
                "/canvas/backdrop",
                serde_json::json!({"image": {"asset": "asset-2"}}),
            ),
            (
                "/look/filter",
                serde_json::json!({"look": {"lut": {"asset": "asset-2"}}}),
            ),
        ] {
            let mut p = cleared.clone();
            if path == "/look/filter" {
                p.assets[1].kind = AssetKind::Lut;
            }
            let path = path.into();
            ops::apply(&mut p, &Op::Set { path, value }).unwrap();
            assert!(check_final(&p).unwrap_err().to_string().contains("asset-2"));
        }
    }

    #[test]
    fn recipe_asset_import_keeps_sidecar_credits_and_blocks_flagged_finals() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(tmp.path()).unwrap();
        fs::create_dir_all(ws.footage()).unwrap();
        let file = ws.footage().join("nasa-synthetic.png");
        image::RgbaImage::new(32, 32).save(&file).unwrap();
        let mut source = flagged("third-party credit needs review");
        source.credit = Some("Synthetic credit, CC BY-NC 2.0".into());
        source.approved = true;
        fs::write(
            sidecar_path(&file),
            serde_json::to_vec(&Sidecar {
                source,
                candidate: Candidate::new(Provider::Nasa, "synthetic", MediaKind::Image),
            })
            .unwrap(),
        )
        .unwrap();
        let (dir, mut project) = ws
            .create_project("recipe", VideoKind::Explainer, Canvas::vertical())
            .unwrap();
        // Recipes and `veecut add` share this import path, not `add_to_project`.
        let id = ws
            .add_asset(&mut project, &dir, &file, AssetRole::Broll)
            .unwrap();
        assert_eq!(
            project.sources[&id].credit.as_deref(),
            Some("Synthetic credit, CC BY-NC 2.0")
        );
        assert!(
            !project.sources[&id].approved,
            "approval belongs to this project"
        );
        assert!(check_final(&project).is_ok(), "unused files do not block");
        let clip: Op = serde_json::from_value(serde_json::json!({
            "op": "add_clip", "asset": id, "track": "main", "duration": 2.0
        }))
        .unwrap();
        ops::apply(&mut project, &clip).unwrap();
        ws.save_project(&dir, &project).unwrap();
        let saved = Project::load(&dir.join(crate::project::PROJECT_FILE)).unwrap();
        assert!(check_final(&saved).unwrap_err().to_string().contains(&id));
    }

    #[test]
    fn sniff_names_files_by_their_first_bytes() {
        assert_eq!(
            sniff(b"\xFF\xD8\xFF\xE0rest"),
            Some(("jpg", MediaKind::Image))
        );
        assert_eq!(
            sniff(b"\x00\x00\x00\x20ftypisom"),
            Some(("mp4", MediaKind::Video))
        );
        assert_eq!(sniff(b"\x1A\x45\xDF\xA3"), Some(("webm", MediaKind::Video)));
        assert_eq!(
            sniff(b"RIFF\x00\x00\x00\x00WEBPVP8 "),
            Some(("webp", MediaKind::Image))
        );
        assert_eq!(sniff(b"<!DOCTYPE html>"), None);
        assert_eq!(sniff(b""), None);
    }

    #[test]
    fn helpers_clean_ids_and_html() {
        assert_eq!(file_safe("File:A b/c.jpg"), "File-A-b-c.jpg");
        assert_eq!(encode("a b&c.mp4"), "a%20b%26c.mp4");
        let raw = "https://images-assets.nasa.gov/video/Moon and Saturn/Moon and Saturn~thumb.jpg";
        let safe = "https://images-assets.nasa.gov/video/Moon%20and%20Saturn/Moon%20and%20Saturn~thumb.jpg";
        assert_eq!(safe_url(raw), safe);
        assert_eq!(safe_url(safe), safe, "applying twice changes nothing");
        assert_eq!(
            safe_url("https://x.org/ü?q=a\"b"),
            "https://x.org/%C3%BC?q=a%22b"
        );
        assert_eq!(
            plain("<a href=\"x\">United States Air Force</a> photo by &amp; <b>Joe</b>\n  Smith"),
            "United States Air Force photo by & Joe Smith"
        );
        assert_eq!(clip_text("abcdef", 4), "abc…");
    }
}
