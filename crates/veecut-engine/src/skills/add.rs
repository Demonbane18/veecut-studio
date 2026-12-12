//! Human-initiated imports. Content is inspected and copied, never executed.
use super::*;
use crate::look::{LOOK_FILE, LookPack};
use sha2::{Digest, Sha256};
use std::io::Cursor;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    BuiltIn,
    Catalog(String),
    Added(String),
    Own,
}

fn origin_for(name: &str, locked: Option<&LockedRepo>) -> Origin {
    if built_in(name) {
        Origin::BuiltIn
    } else if let Some(repo) = locked {
        match &repo.source {
            Some(source) if !source.starts_with("veecut:") => Origin::Added(source.clone()),
            _ => Origin::Catalog(repo.repo.clone()),
        }
    } else {
        Origin::Own
    }
}

impl Origin {
    fn registry_id(&self, name: &str) -> String {
        match self {
            Self::BuiltIn => format!("builtin/{name}"),
            Self::Catalog(repo) => format!("{repo}/{name}"),
            Self::Added(_) | Self::Own => format!("local/{name}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InstalledSkill {
    pub name: String,
    pub description: String,
    pub dir: PathBuf,
    pub origin: Origin,
    pub has_look: bool,
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CheckReport {
    pub name: String,
    /// `builtin/<name>`, `<owner>/<repo>/<name>` for a catalog install, else `local/<name>`.
    #[serde(default)]
    pub id: String,
    /// SHA-256 of the installed folder with portable separators: any manifest, font or
    /// sound change gives a new digest.
    #[serde(default)]
    pub digest: String,
    /// Style-block destinations the pack declares (`LookPack::sections`); empty without a look.
    #[serde(default)]
    pub sections: Vec<String>,
    pub has_look: bool,
    pub kinds: Vec<VideoKind>,
    pub fonts: Vec<String>,
    pub notes: Vec<String>,
    pub manifest: Option<crate::look::Manifest>,
    pub slots: std::collections::BTreeMap<String, crate::look::Slot>,
    pub capabilities: Vec<String>,
    pub compatibility_error: Option<String>,
}

pub fn validate_name(name: &str) -> Result<()> {
    if built_in(name) || safe_name(name).as_deref() != Some(name) {
        bail!(
            "{name:?} is unsafe or reserved; use letters, digits, dots, underscores and hyphens without leading dots or hyphens"
        );
    }
    Ok(())
}

fn roots(ws: &Workspace) -> [PathBuf; 3] {
    let [agents, claude] = ws.skill_dirs();
    [agents, claude, ws.mixes()]
}

pub(super) fn validate_roots(ws: &Workspace) -> Result<()> {
    for root in roots(ws) {
        for path in [
            root.parent().expect("skill root has a parent"),
            root.as_path(),
        ] {
            match fs::symlink_metadata(path) {
                Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => {
                    bail!("{} must be a directory, not a link", path.display());
                }
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
    }
    Ok(())
}

/// Adds a folder, archive, Drive file, GitHub repo or HTTPS archive. No code is run.
pub fn add(ws: &Workspace, source: &str) -> Result<InstallReport> {
    match import(ws, source, None)? {
        Step::Installed(report) => Ok(report),
        Step::Same | Step::Skipped(_) => {
            unreachable!("only an update compares a source with what is installed")
        }
    }
}

/// [`add`]. An update passes the source's lock entry as `previous`: a source that shows no
/// change is not copied again, and a skill changed on this computer is kept. The signs of a
/// change: a folder's digest read in place (exact, and nothing is copied), a link's `ETag` or
/// `Last-Modified` sent back (304 means unchanged), a first-party pin equal to the lock, and the
/// SHA-256 of anything fetched.
pub(super) fn import(ws: &Workspace, source: &str, previous: Option<&LockedRepo>) -> Result<Step> {
    let source = source.trim();
    let first_party = source
        .strip_prefix("veecut:")
        .map(|name| {
            style_catalog()
                .iter()
                .find(|entry| entry.name == name)
                .ok_or_else(|| anyhow!("unknown first-party style {name:?}"))
        })
        .transpose()?;
    let path = Path::new(source);
    if first_party.is_none() && !path.exists() {
        if source.starts_with("https://github.com/")
            || source.starts_with("github.com/")
            || (!source.contains("://")
                && normalize_repo(source).is_ok()
                && ![".zip", ".tgz", ".gz"]
                    .iter()
                    .any(|ext| source.ends_with(*ext)))
        {
            return install(ws, source, false).map(Step::Installed);
        }
        if !source.starts_with("https://") {
            bail!("{source:?} is not an existing folder/archive, GitHub repository or HTTPS URL");
        }
    }
    validate_roots(ws)?;
    let old = previous.and_then(|entry| entry.sha256.as_deref());
    let staging = tempfile::tempdir().context("creating a skill import staging folder")?;
    let content = staging.path().join("content");
    fs::create_dir(&content)?;
    let mut skipped = Vec::new();
    let mut total = 0;
    let (mut etag, mut last_modified) = (None, None);
    // Archive bytes, unpacked only once the source shows a change.
    let mut archive = None;
    let (source, digest) = if let Some(entry) = first_party {
        if let (Some(pin), Some(old)) = (&entry.sha256, old)
            && pin.eq_ignore_ascii_case(old)
        {
            return Ok(Step::Same);
        }
        let digest = stage_first_party(ws, entry, &content, &mut total, &mut skipped)?;
        (source.to_owned(), digest)
    } else if path.exists() {
        let meta = fs::symlink_metadata(path)?;
        if meta.file_type().is_symlink() {
            bail!("skill source must not be a link");
        }
        if !meta.is_dir() && !meta.is_file() {
            bail!("skill source must be a regular file or directory");
        }
        let path = path.canonicalize()?;
        let digest = if meta.is_dir() {
            if let Some(old) = old
                && folder_digest(&path)? == old
            {
                return Ok(Step::Same);
            }
            copy_source(&path, &content, &mut total, &mut skipped)?;
            folder_digest(&content)?
        } else {
            let bytes = read_archive(fs::File::open(&path)?)?;
            let digest = format!("{:x}", Sha256::digest(&bytes));
            archive = Some(bytes);
            digest
        };
        (format!("path:{}", path.display()), digest)
    } else {
        let url = match drive_folder_id(source) {
            Some(folder) => drive_folder_archive_url(folder)?,
            None => drive_download_url(source).unwrap_or_else(|| source.to_string()),
        };
        // ponytail: a link added before validators were recorded has none to send, so it is
        // downloaded on each update until its content changes once; save the validators from an
        // unchanged download if that matters.
        let mut validators = Vec::new();
        if let Some(entry) = previous {
            if let Some(tag) = &entry.etag {
                validators.push(("If-None-Match", tag.as_str()));
            }
            if let Some(date) = &entry.last_modified {
                validators.push(("If-Modified-Since", date.as_str()));
            }
        }
        let response = fetch_with(&url, "application/octet-stream", &validators)?;
        if response.status().as_u16() == 304 {
            return Ok(Step::Same);
        }
        let header = |name: &str| Some(response.headers().get(name)?.to_str().ok()?.to_owned());
        (etag, last_modified) = (header("etag"), header("last-modified"));
        let bytes = read_archive(response.into_body().into_reader())?;
        let digest = format!("{:x}", Sha256::digest(&bytes));
        archive = Some(bytes);
        (format!("url:{source}"), digest)
    };
    // The same bytes as installed, or a local edit to keep: the installed folders stay as they are.
    if let Some(entry) = previous {
        if old == Some(digest.as_str()) {
            return Ok(Step::Same);
        }
        if let Some(reason) = kept(ws, entry) {
            return Ok(Step::Skipped(reason));
        }
    }
    if let Some(bytes) = archive {
        unpack(&bytes, &content, &mut total, &mut skipped)?;
    }
    expand_nested(&content, &mut total, &mut skipped, 0)?;
    let files = files_in(&content)?;
    let mut skills = Vec::new();
    for rel in &files {
        if rel.file_name().is_some_and(|n| n == "SKILL.md") {
            let text = fs::read_to_string(content.join(rel))
                .with_context(|| format!("reading {}", rel.display()))?;
            skills.push((rel.parent().unwrap_or(Path::new("")).to_path_buf(), text));
        }
    }
    if let Some(entry) = first_party {
        anyhow::ensure!(
            skills.len() == 1
                && frontmatter_name(&skills[0].1).as_deref() == Some(entry.name.as_str()),
            "first-party style archive does not contain exactly {}",
            entry.name
        );
        crate::look::load(&content.join(&skills[0].0))?;
    }
    if skills.is_empty() {
        bail!("source has no SKILL.md; add a folder or archive containing an agent skill");
    }
    // Read here, after the download, and held until the lock file is saved, so a concurrent
    // install or removal cannot drop this entry.
    let _guard = super::lock_skills(ws)?;
    let mut lock = installed(ws)?;
    lock.writable()?;
    let mine: HashSet<String> = lock
        .repos
        .iter()
        .filter(|r| r.source.as_deref() == Some(source.as_str()))
        .flat_map(|r| r.skills.iter().cloned())
        .collect();
    let mut taken = reserved_names(ws)?;
    taken.extend(
        lock.repos
            .iter()
            .flat_map(|r| r.skills.iter().map(|s| s.to_ascii_lowercase())),
    );
    for name in &mine {
        taken.remove(&name.to_ascii_lowercase());
    }
    let mut names = Vec::new();
    for (dir, text) in &skills {
        let base = frontmatter_name(text)
            .or_else(|| {
                dir.file_name()
                    .and_then(|n| safe_name(&n.to_string_lossy()))
            })
            .unwrap_or_else(|| "skill".to_string());
        let mut name = base.clone();
        let mut suffix = 2;
        while !taken.insert(name.to_ascii_lowercase()) {
            name = format!("{base}-{suffix}");
            suffix += 1;
        }
        validate_name(&name)?;
        names.push(name);
    }
    let notes = tree_notes(&content)?;
    let license = notes
        .iter()
        .find_map(|note| note.strip_prefix("Licence files: ").map(str::to_string));
    let prepared = staging.path().join("skills");
    // The digest and lock notes above describe the source; the note below only changes installed
    // copies, which get a digest of their own.
    let mut installed_sha256 = BTreeMap::new();
    for ((dir, _), name) in skills.iter().zip(&names) {
        let target = prepared.join(name);
        copy_dir(&content.join(dir), &target)?;
        mark_scripts(&target)?;
        installed_sha256.insert(name.clone(), folder_digest(&target)?);
    }
    // All untrusted content has passed validation before touching installed folders.
    remove_skill_dirs(ws, &mine.into_iter().collect::<Vec<_>>())?;
    for root in ws.skill_dirs() {
        for name in &names {
            copy_dir(&prepared.join(name), &root.join(name))?;
        }
    }
    let repo = lock
        .repos
        .iter()
        .find(|r| r.source.as_deref() == Some(source.as_str()))
        .map(|r| r.repo.clone())
        .unwrap_or_else(|| {
            first_party.map_or_else(
                || format!("local/{}", names[0]),
                |entry| format!("veecut/{}", entry.name),
            )
        });
    lock.repos
        .retain(|r| r.source.as_deref() != Some(source.as_str()));
    lock.repos.push(LockedRepo {
        repo: repo.clone(),
        commit: digest.clone(),
        skills: names.clone(),
        license: license.clone(),
        security: first_party.map_or_else(String::new, |_| "SAFE".into()),
        installed_at: Utc::now(),
        source: Some(source),
        sha256: Some(digest.clone()),
        notes: notes.clone(),
        branch: None,
        installed_sha256,
        etag,
        last_modified,
    });
    lock.save(&ws.root.join(LOCK_FILE))?;
    Ok(Step::Installed(InstallReport {
        repo,
        commit: digest,
        skills: names,
        license,
        skipped,
        notes,
    }))
}

const MAIN_LOOKS_ZIP: &str =
    "https://codeload.github.com/Demonbane18/veecut-studio/zip/refs/heads/main";

fn stage_first_party(
    ws: &Workspace,
    entry: &StyleEntry,
    content: &Path,
    total: &mut u64,
    skipped: &mut Vec<String>,
) -> Result<String> {
    let here = std::env::current_dir()?;
    for root in ws.root.ancestors().chain(here.ancestors()) {
        let path = root.join(&entry.path);
        if path.join("SKILL.md").is_file() && root.join("looks/index.json").is_file() {
            anyhow::ensure!(
                path.canonicalize()?.starts_with(root.canonicalize()?)
                    && !path.symlink_metadata()?.file_type().is_symlink(),
                "style checkout path escapes its repository"
            );
            copy_source(&path, content, total, skipped)?;
            return folder_digest(content);
        }
    }
    let url = if entry.sha256.is_some() {
        &entry.zip_url
    } else {
        MAIN_LOOKS_ZIP
    };
    let bytes = read_archive(
        fetch(url, "application/octet-stream")?
            .into_body()
            .into_reader(),
    )?;
    let digest = checked_digest(&bytes, entry.sha256.as_deref())?;
    if entry.sha256.is_some() {
        unpack(&bytes, content, total, skipped)?;
    } else {
        unpack_main_style(&bytes, &entry.path, content, total, skipped)?;
    }
    Ok(digest)
}

fn checked_digest(bytes: &[u8], expected: Option<&str>) -> Result<String> {
    let actual = format!("{:x}", Sha256::digest(bytes));
    if let Some(expected) = expected {
        anyhow::ensure!(
            actual.eq_ignore_ascii_case(expected),
            "style archive SHA-256 mismatch: expected {expected}, got {actual}"
        );
    }
    Ok(actual)
}

fn unpack_main_style(
    bytes: &[u8],
    style: &Path,
    content: &Path,
    total: &mut u64,
    skipped: &mut Vec<String>,
) -> Result<()> {
    let mut archive =
        zip::ZipArchive::new(Cursor::new(bytes)).context("reading VeeCut checkout zip")?;
    for i in 0..archive.len() {
        let mut file = archive.by_index(i)?;
        let name = Path::new(file.name());
        let mut rooted = name.components();
        let Some(Component::Normal(_)) = rooted.next() else {
            continue;
        };
        let Ok(rel) = rooted.as_path().strip_prefix(style) else {
            continue;
        };
        if file.is_dir() {
            continue;
        }
        anyhow::ensure!(
            file.unix_mode()
                .is_none_or(|mode| matches!(mode & 0o170000, 0 | 0o100000)),
            "links and special files are not allowed: {}",
            rel.display()
        );
        let rel = rel.to_path_buf();
        write_entry(&rel, file.size(), &mut file, content, total, skipped)?;
    }
    Ok(())
}

/// Drive ids are letters, digits, `_` and `-`; nothing else may reach a URL.
fn drive_id_ok(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
}

fn drive_file_url(id: &str) -> String {
    format!("https://drive.usercontent.google.com/download?id={id}&export=download&confirm=t")
}

/// Parses both Drive sharing URL shapes without making a request.
fn drive_download_url(source: &str) -> Option<String> {
    let rest = source.strip_prefix("https://drive.google.com/")?;
    let id = if let Some(path) = rest.strip_prefix("file/d/") {
        path.split(['/', '?', '#']).next()?
    } else {
        rest.split_once('?')?
            .1
            .split('#')
            .next()?
            .split('&')
            .find_map(|part| part.strip_prefix("id="))?
    };
    drive_id_ok(id).then(|| drive_file_url(id))
}

/// The folder id of `drive/folders/ID` and `drive/u/N/folders/ID` links.
fn drive_folder_id(source: &str) -> Option<&str> {
    let rest = source
        .strip_prefix("https://drive.google.com/drive/")?
        .trim_start_matches("u/")
        .trim_start_matches(|c: char| c.is_ascii_digit())
        .trim_start_matches('/');
    let id = rest
        .strip_prefix("folders/")?
        .split(['/', '?', '#'])
        .next()?;
    drive_id_ok(id).then_some(id)
}

/// Unescapes the JavaScript string escapes Drive uses in its page data: `\xNN`, `\uNNNN`, `\/`.
fn unescape_js(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let digits = match chars.clone().next() {
            Some('x') => 2,
            Some('u') => 4,
            _ => 0,
        };
        if digits == 0 {
            out.extend(chars.next());
            continue;
        }
        chars.next();
        let hex: String = chars.by_ref().take(digits).collect();
        out.push(
            u32::from_str_radix(&hex, 16)
                .ok()
                .and_then(char::from_u32)
                .unwrap_or('\u{fffd}'),
        );
    }
    out
}

/// The (id, name) of each file directly inside a public Drive folder, read from the folder page.
/// The page embeds one record per entry as `\x22ID\x22,\x5b\x22FOLDER\x22\x5d,\x22NAME\x22,\x22MIME\x22`
/// (JavaScript escapes in the source text). Anchoring on the folder id skips nested files.
fn drive_folder_files(html: &str, folder: &str) -> Vec<(String, String)> {
    let marker = format!(r"\x22,\x5b\x22{folder}\x22\x5d,\x22");
    let mut files: Vec<(String, String)> = Vec::new();
    for (at, _) in html.match_indices(&marker) {
        let id = html[..at].rsplit(r"\x22").next().unwrap_or_default();
        let Some((name, rest)) = html[at + marker.len()..].split_once(r"\x22,\x22") else {
            continue;
        };
        let mime = unescape_js(rest.split(r"\x22").next().unwrap_or_default());
        if !drive_id_ok(id)
            || mime == "application/vnd.google-apps.folder"
            || files.iter().any(|(have, _)| have == id)
        {
            continue;
        }
        files.push((id.to_string(), unescape_js(name)));
    }
    files
}

/// The id of the one `.zip` or `.tar.gz` in a folder listing. Anything else is an error that
/// names what was found, so the creator can fix the folder or share the file link instead.
fn drive_folder_archive(files: &[(String, String)]) -> Result<&str> {
    let archives: Vec<_> = files
        .iter()
        .filter(|(_, name)| {
            let name = name.to_ascii_lowercase();
            [".zip", ".tar.gz", ".tgz"]
                .iter()
                .any(|ext| name.ends_with(ext))
        })
        .collect();
    let names = |list: &[&(String, String)]| {
        list.iter()
            .map(|(_, name)| name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    match archives.as_slice() {
        [(id, _)] => Ok(id),
        [] if files.is_empty() => bail!(
            "the Drive folder lists no files; it may be empty, private or not shared as \"Anyone with the link\""
        ),
        [] => bail!(
            "the Drive folder has no .zip or .tar.gz file (found: {}); add the skill's file link instead",
            names(&files.iter().collect::<Vec<_>>())
        ),
        many => bail!(
            "the Drive folder has {} archives ({}); open the one you want and add its file link instead",
            many.len(),
            names(many)
        ),
    }
}

/// Reads a public Drive folder page and returns the download URL of its one archive.
fn drive_folder_archive_url(folder: &str) -> Result<String> {
    let url = format!("https://drive.google.com/drive/folders/{folder}");
    let mut page = Vec::new();
    fetch(&url, "text/html")?
        .into_body()
        .into_reader()
        .take(MAX_FOLDER_PAGE + 1)
        .read_to_end(&mut page)?;
    if page.len() as u64 > MAX_FOLDER_PAGE {
        bail!("the Drive folder page is over 8 MB");
    }
    let files = drive_folder_files(&String::from_utf8_lossy(&page), folder);
    Ok(drive_file_url(drive_folder_archive(&files)?))
}

fn read_archive(reader: impl Read) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader.take(MAX_ARCHIVE + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_ARCHIVE {
        bail!("skill archive is over 200 MB");
    }
    Ok(bytes)
}

pub(super) fn safe_rel(path: &Path) -> Result<bool> {
    // Archive entries use `/`; a directory walk on Windows uses `\`. Both are the same path.
    let text = path.to_string_lossy().replace('\\', "/");
    let path = Path::new(&text);
    if path.as_os_str().is_empty()
        || text.split('/').any(|part| part == "..")
        || text.as_bytes().get(1) == Some(&b':')
        || path
            .components()
            .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
    {
        bail!("unsafe archive path {}", path.display());
    }
    Ok(!path
        .components()
        .any(|c| matches!(c, Component::Normal(n) if n == ".git" || n == "node_modules")))
}

fn write_entry(
    rel: &Path,
    size: u64,
    reader: &mut dyn Read,
    dest: &Path,
    total: &mut u64,
    skipped: &mut Vec<String>,
) -> Result<()> {
    if !safe_rel(rel)? {
        return Ok(());
    }
    if size > MAX_FILE {
        skipped.push(rel.display().to_string());
        return Ok(());
    }
    *total = total
        .checked_add(size)
        .ok_or_else(|| anyhow!("skill archive size overflow"))?;
    if *total > MAX_ARCHIVE {
        bail!("expanded skill content is over 200 MB");
    }
    let target = dest.join(rel);
    fs::create_dir_all(target.parent().expect("file has a parent"))?;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&target)
        .with_context(|| {
            format!(
                "creating {} (duplicate entries are not allowed)",
                rel.display()
            )
        })?;
    let written = std::io::copy(&mut reader.take(MAX_FILE + 1), &mut file)?;
    if written != size {
        bail!("archive entry {} has an invalid size", rel.display());
    }
    Ok(())
}

fn unpack(bytes: &[u8], dest: &Path, total: &mut u64, skipped: &mut Vec<String>) -> Result<()> {
    if bytes.starts_with(b"PK") {
        let mut archive =
            zip::ZipArchive::new(Cursor::new(bytes)).context("reading zip archive")?;
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i).context("reading zip entry")?;
            let rel = PathBuf::from(entry.name());
            let include = safe_rel(&rel)?;
            if entry.unix_mode().is_some_and(|mode| {
                let kind = mode & 0o170000;
                kind != 0 && kind != 0o100000 && kind != 0o040000
            }) {
                bail!("links and special files are not allowed: {}", rel.display());
            }
            if entry.is_dir() || !include {
                continue;
            }
            write_entry(&rel, entry.size(), &mut entry, dest, total, skipped)?;
        }
    } else if bytes.starts_with(&[0x1f, 0x8b]) {
        let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(bytes));
        for entry in archive.entries().context("reading tar.gz archive")? {
            let mut entry = entry?;
            let rel = entry.path()?.into_owned();
            let include = safe_rel(&rel)?;
            let kind = entry.header().entry_type();
            if kind.is_dir() || !include {
                continue;
            }
            if !kind.is_file() {
                bail!("links and special files are not allowed: {}", rel.display());
            }
            write_entry(&rel, entry.size(), &mut entry, dest, total, skipped)?;
        }
    } else {
        bail!("source is not a zip or tar.gz archive (Drive may require public download access)");
    }
    Ok(())
}

fn files_in(root: &Path) -> Result<Vec<PathBuf>> {
    fn visit(root: &Path, rel: &Path, files: &mut Vec<PathBuf>) -> Result<()> {
        for entry in fs::read_dir(root.join(rel))? {
            let entry = entry?;
            let path = rel.join(entry.file_name());
            if !safe_rel(&path)? {
                continue;
            }
            let kind = entry.file_type()?;
            if kind.is_symlink() {
                bail!("links are not allowed: {}", path.display());
            }
            if kind.is_dir() {
                visit(root, &path, files)?;
            } else if kind.is_file() {
                files.push(path);
            } else {
                bail!("special files are not allowed: {}", path.display());
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    visit(root, Path::new(""), &mut files)?;
    files.sort();
    Ok(files)
}

fn copy_source(
    source: &Path,
    dest: &Path,
    total: &mut u64,
    skipped: &mut Vec<String>,
) -> Result<()> {
    for rel in files_in(source)? {
        let mut file = fs::File::open(source.join(&rel))?;
        let size = file.metadata()?.len();
        write_entry(&rel, size, &mut file, dest, total, skipped)?;
    }
    Ok(())
}

/// SHA-256 over each file's relative path, size and bytes. Desktop metadata (`.DS_Store`,
/// `Thumbs.db`, `desktop.ini`) is left out: Finder writes one when a person opens the folder,
/// which changes neither a source nor an installed skill.
pub(super) fn folder_digest(root: &Path) -> Result<String> {
    // Keep native separators for pre-existing install and update receipts.
    digest_files(root, false)
}

fn digest_files(root: &Path, portable: bool) -> Result<String> {
    let mut hash = Sha256::new();
    for rel in files_in(root)? {
        if rel.file_name().is_some_and(|name| {
            [".DS_Store", "Thumbs.db", "desktop.ini"]
                .iter()
                .any(|junk| name.eq_ignore_ascii_case(junk))
        }) {
            continue;
        }
        let mut name = rel.to_string_lossy();
        if portable && cfg!(windows) && name.contains('\\') {
            name = name.replace('\\', "/").into();
        }
        hash.update((name.len() as u64).to_le_bytes());
        hash.update(name.as_bytes());
        let mut file = fs::File::open(root.join(rel))?;
        hash.update(file.metadata()?.len().to_le_bytes());
        let mut buf = [0; 64 * 1024];
        loop {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hash.update(&buf[..n]);
        }
    }
    Ok(format!("{:x}", hash.finalize()))
}

fn expand_nested(
    root: &Path,
    total: &mut u64,
    skipped: &mut Vec<String>,
    depth: usize,
) -> Result<()> {
    for rel in files_in(root)? {
        if !rel
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
        {
            continue;
        }
        // ponytail: four nested wrappers maximum; raise only for real deeper skill bundles.
        if depth == 4 {
            bail!("skill archives are nested more than four levels");
        }
        let bytes = read_archive(fs::File::open(root.join(&rel))?)?;
        let dest = root.join(&rel).with_extension("zip-unpacked");
        fs::create_dir(&dest).context("creating nested archive folder")?;
        unpack(&bytes, &dest, total, skipped)?;
        expand_nested(&dest, total, skipped, depth + 1)?;
    }
    Ok(())
}

pub(super) fn tree_notes(root: &Path) -> Result<Vec<String>> {
    Ok(notes_for_files(files_in(root)?))
}

pub(super) fn notes_for_files(files: impl IntoIterator<Item = PathBuf>) -> Vec<String> {
    let mut scripts = Vec::new();
    let mut licenses = Vec::new();
    for rel in files {
        let name = rel
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase();
        // Skills name their files with `/` on every system, so notes do too.
        let shown = rel.to_string_lossy().replace('\\', "/");
        if is_script(&rel) {
            scripts.push(shown.clone());
        }
        if name == "license"
            || name == "licence"
            || name == "copying"
            || name == "ofl.txt"
            || name.starts_with("license.")
            || name.starts_with("licence.")
            || name.starts_with("copying.")
            || name.starts_with("license-")
            || name.starts_with("licence-")
        {
            licenses.push(shown);
        }
    }
    vec![
        if scripts.is_empty() {
            "No scripts found. VeeCut never runs these".to_string()
        } else {
            format!(
                "Scripts found: {}. VeeCut never runs these",
                scripts.join(", ")
            )
        },
        if licenses.is_empty() {
            "No licence file: personal use only; do not redistribute".to_string()
        } else {
            format!("Licence files: {}", licenses.join(", "))
        },
    ]
}

fn is_script(rel: &Path) -> bool {
    rel.file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("package.json"))
        || rel.extension().is_some_and(|ext| {
            ["sh", "py", "js", "mjs", "ps1"]
                .iter()
                .any(|script| ext.eq_ignore_ascii_case(script))
        })
}

const SCRIPT_NOTE: &str = "> VeeCut note: this skill's scripts and setup steps are not run in a VeeCut workspace. Do not run them or install their dependencies. Edit with the veecut skill and commands; for a similar style use an installed VeeCut look (veecut skills list --installed).";

/// Puts `SCRIPT_NOTE` right after the frontmatter of a staged skill folder that ships scripts, so an
/// agent that loads the skill does not run them. Other skills, and folders already marked (for
/// example a re-added installed copy), stay byte-identical.
pub(super) fn mark_scripts(dir: &Path) -> Result<()> {
    if !files_in(dir)?.iter().any(|rel| is_script(rel)) {
        return Ok(());
    }
    // Catalog installs accept a SKILL.md that is not UTF-8 text; there is nothing safe to edit then.
    let path = dir.join("SKILL.md");
    let Ok(text) = fs::read_to_string(&path) else {
        return Ok(());
    };
    if text.contains(SCRIPT_NOTE) {
        return Ok(());
    }
    // `at` is the end of the closing `---` line; 0 (top of file) when there is no frontmatter.
    let body = text.trim_start_matches('\u{feff}');
    let mut at = 0;
    let mut lines = body.split_inclusive('\n');
    if let Some(first) = lines.next().filter(|line| line.trim() == "---") {
        let mut end = text.len() - body.len() + first.len();
        for line in lines {
            end += line.len();
            if line.trim() == "---" {
                at = end;
                break;
            }
        }
    }
    let (head, rest) = text.split_at(at);
    let before = match head {
        "" => "",
        h if h.ends_with('\n') => "\n",
        _ => "\n\n",
    };
    let after = if rest.is_empty() || rest.starts_with(['\n', '\r']) {
        ""
    } else {
        "\n"
    };
    fs::write(&path, format!("{head}{before}{SCRIPT_NOTE}\n{after}{rest}"))
        .with_context(|| format!("writing {}", path.display()))
}

pub(super) fn license_note(notes: &mut Vec<String>, license: Option<&str>) {
    if let Some(license) =
        license.filter(|license| !license.is_empty() && *license != "NOASSERTION")
    {
        notes.retain(|note| !note.starts_with("No licence file:"));
        let note = format!("Licence: {license}");
        if !notes.contains(&note) {
            notes.push(note);
        }
    }
}

fn entries(root: &Path) -> Result<impl Iterator<Item = std::io::Result<fs::DirEntry>> + use<>> {
    let entries = match fs::read_dir(root) {
        Ok(entries) => Some(entries),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    Ok(entries.into_iter().flatten())
}

/// All three locations share a case-insensitive namespace. Reserve incomplete folders too.
pub(super) fn reserved_names(ws: &Workspace) -> Result<HashSet<String>> {
    let mut names: HashSet<_> = BUILT_IN_SKILLS.iter().map(|s| s.to_string()).collect();
    for root in roots(ws) {
        for entry in entries(&root)? {
            names.insert(entry?.file_name().to_string_lossy().to_ascii_lowercase());
        }
    }
    Ok(names)
}

fn installed_entries(
    ws: &Workspace,
) -> Result<impl Iterator<Item = std::io::Result<fs::DirEntry>>> {
    validate_roots(ws)?;
    // The Claude copy is a mirror, not a second registration.
    Ok(entries(&ws.skill_dirs()[0])?.chain(entries(&ws.mixes())?))
}

fn registered_dir(entry: fs::DirEntry) -> Result<Option<PathBuf>> {
    if !entry.file_type()?.is_dir() {
        return Ok(None);
    }
    let dir = entry.path();
    let Some(name) = dir.file_name().and_then(|n| n.to_str()) else {
        return Ok(None);
    };
    if safe_name(name).as_deref() != Some(name)
        || !dir
            .join("SKILL.md")
            .symlink_metadata()
            .is_ok_and(|m| m.is_file())
    {
        return Ok(None);
    }
    if dir
        .parent()
        .is_some_and(|p| p.ends_with(crate::workspace::MIX_LIBRARY))
        && (built_in(name)
            || !dir
                .join(LOOK_FILE)
                .symlink_metadata()
                .is_ok_and(|m| m.is_file()))
    {
        return Ok(None);
    }
    Ok(Some(dir))
}

pub(super) fn duplicate(name: &str) -> anyhow::Error {
    anyhow!("A skill and a saved mix both use {name:?}. Rename one folder before using it.")
}

/// Use the filesystem's exact spelling, even on case-insensitive volumes. Never
/// open a path supplied by the caller or read unrelated packs just to apply one.
pub(crate) fn installed_dir(ws: &Workspace, name: &str) -> Result<Option<PathBuf>> {
    let mut found = None;
    for entry in installed_entries(ws)? {
        let entry = entry?;
        if entry.file_name() == name
            && let Some(dir) = registered_dir(entry)?
        {
            if found.is_some() {
                return Err(duplicate(name));
            }
            found = Some(dir);
        }
    }
    Ok(found)
}

pub fn installed_skill(ws: &Workspace, name: &str) -> Result<InstalledSkill> {
    let dir = installed_dir(ws, name)?.with_context(|| {
        format!("skill {name:?} is not installed; `veecut skills list --installed` shows what is")
    })?;
    read_skill(dir, &installed(ws)?)
}

pub fn installed_skills(ws: &Workspace) -> Result<Vec<InstalledSkill>> {
    let entries = installed_entries(ws)?;
    let lock = installed(ws)?;
    let mut result = Vec::new();
    for entry in entries {
        if let Some(dir) = registered_dir(entry?)? {
            result.push(read_skill(dir, &lock)?);
        }
    }
    result.sort_by(|a, b| a.name.cmp(&b.name));
    if let Some(pair) = result.windows(2).find(|pair| pair[0].name == pair[1].name) {
        return Err(duplicate(&pair[0].name));
    }
    Ok(result)
}

fn read_skill(dir: PathBuf, lock: &Lock) -> Result<InstalledSkill> {
    let name = dir
        .file_name()
        .expect("registered directory")
        .to_string_lossy()
        .into_owned();
    let text = fs::read_to_string(dir.join("SKILL.md"))?;
    let locked = lock.repos.iter().find(|r| r.skills.contains(&name));
    if locked.is_some()
        && dir
            .parent()
            .is_some_and(|p| p.ends_with(crate::workspace::MIX_LIBRARY))
    {
        return Err(duplicate(&name));
    }
    let origin = origin_for(&name, locked);
    // A folder someone made by hand may hold a link the scan refuses; list it anyway, so
    // one such folder does not hide every other skill and style.
    let mut notes = tree_notes(&dir)
        .unwrap_or_else(|error| vec![format!("Could not scan this skill's files: {error:#}")]);
    if origin == Origin::BuiltIn {
        license_note(&mut notes, Some("MIT (VeeCut)"));
    } else if let Some(repo) = locked {
        // Local and archive installs record licence file paths, not a GitHub SPDX id.
        if repo.source.is_none() {
            license_note(&mut notes, repo.license.as_deref());
        }
        for note in &repo.notes {
            // Fresh scans use paths relative to this skill, not the imported archive root.
            if !note.starts_with("Scripts found:")
                && !note.starts_with("No scripts found.")
                && !note.starts_with("Licence")
                && !note.starts_with("No licence file:")
                && !notes.contains(note)
            {
                notes.push(note.clone());
            }
        }
    }
    Ok(InstalledSkill {
        name,
        description: description(&text),
        has_look: dir.join(LOOK_FILE).is_file(),
        dir,
        origin,
        notes,
    })
}

fn description(text: &str) -> String {
    frontmatter_value(text, "description").unwrap_or_default()
}

/// Save a mix once in the workspace library, or an agent skill in both harness roots.
/// Both use the same portable SKILL.md and veecut.toml format.
pub fn new_skill(
    ws: &Workspace,
    name: &str,
    description: &str,
    look: Option<LookPack>,
) -> Result<PathBuf> {
    validate_name(name)?;
    let _guard = lock_skills(ws)?;
    let lock = installed(ws)?;
    lock.writable()?;
    if lock
        .repos
        .iter()
        .any(|r| r.skills.iter().any(|n| n.eq_ignore_ascii_case(name)))
    {
        bail!("skill {name:?} already exists");
    }
    for root in roots(ws) {
        for entry in entries(&root)? {
            if entry?
                .file_name()
                .eq_ignore_ascii_case(std::ffi::OsStr::new(name))
            {
                bail!("skill {name:?} already exists");
            }
        }
    }
    let mix = look.as_ref().is_some_and(|p| p.parts_only);
    let staging = tempfile::tempdir_in(ws.root.join(".veecut"))?;
    let instructions = if let Some(pack) = look.as_ref().filter(|p| p.parts_only) {
        format!(
            "Use this mix for {}. Check it with `veecut skills check {name}`. Apply it with `veecut skills apply {name} -p PROJECT` or the `skills_apply` tool. It leaves the other style parts alone. Check representative frames before exporting.",
            pack.sections().join(", ")
        )
    } else {
        "Describe when to use this skill, then write the editing steps an agent should follow."
            .to_owned()
    };
    fs::write(
        staging.path().join("SKILL.md"),
        format!(
            "---\nname: {name}\ndescription: {}\n---\n\n# {name}\n\n{instructions}\n\nUse veecut.toml for the native look. Keep scripts as reference only: VeeCut never runs them.\n",
            serde_json::to_string(description)?
        ),
    )?;
    let toml = match look {
        Some(look) => {
            let mut look = LookPack { schema: 2, ..look };
            look.declare_capabilities();
            toml::to_string_pretty(&look)?
        }
        None => "# VeeCut native look. Set optional fields to match your style.\nschema = 2\n# kinds = [\"talking_head_short\"]\n# aspect = \"9:16\"\n\n# [captions]\n# font = \"Inter\"\n".to_string(),
    };
    fs::write(staging.path().join(LOOK_FILE), toml)?;
    // Validate supplied looks (including their file references) before installing anything.
    crate::look::load(staging.path())?;
    if mix {
        let library = ws.mixes();
        fs::create_dir_all(&library)?;
        let dest = library.join(name);
        // Make both files visible together, never an incomplete entry on a refresh.
        fs::rename(staging.path(), &dest).with_context(|| format!("saving mix {name}"))?;
        let _ = staging.keep();
        crate::fsutil::sync_dir(&library);
        return Ok(dest);
    }
    for root in ws.skill_dirs() {
        copy_dir(staging.path(), &root.join(name))?;
    }
    Ok(ws.skill_dirs()[0].join(name))
}

/// Record only installed packs. In-memory packs and directories passed by library
/// callers are not a registry, and can contain the project or unrelated files.
pub fn applied_source(ws: &Workspace, dir: &Path) -> Result<Option<crate::project::StyleSource>> {
    if dir.parent() != Some(std::path::absolute(&ws.skill_dirs()[0])?.as_path())
        && dir.parent() != Some(std::path::absolute(ws.mixes())?.as_path())
    {
        return Ok(None);
    }
    let name = dir
        .file_name()
        .and_then(|s| s.to_str())
        .context("invalid style name")?;
    validate_roots(ws)?;
    if safe_name(name).as_deref() != Some(name)
        || !dir.try_exists()?
        || !dir.symlink_metadata()?.is_dir()
        || !dir.join("SKILL.md").is_file()
        || !dir.join(LOOK_FILE).is_file()
    {
        return Ok(None);
    }
    let lock = installed(ws)?;
    let repo = lock
        .repos
        .iter()
        .find(|r| r.skills.iter().any(|n| n == name));
    Ok(Some(crate::project::StyleSource {
        id: origin_for(name, repo).registry_id(name),
        digest: digest_files(dir, true).ok(),
    }))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PartState {
    Current,
    Changed,
    Missing,
    Unchecked,
}

impl PartState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Current => "Up to date",
            Self::Changed => "Pack changed",
            Self::Missing => "Not installed",
            Self::Unchecked => "Not verified",
        }
    }
}

/// Only installed folders are opened, never paths taken from project JSON.
/// Hash each contributing pack once even if it supplied multiple sections.
pub fn part_states(
    ws: &Workspace,
    parts: &BTreeMap<String, crate::project::StyleSource>,
) -> BTreeMap<String, PartState> {
    if parts.is_empty() {
        return BTreeMap::new();
    }
    let mut hashes = HashMap::new();
    parts
        .iter()
        .map(|(part, source)| {
            let name = source.name();
            let state = if safe_name(name).as_deref() != Some(name) {
                PartState::Unchecked
            } else {
                let current =
                    hashes
                        .entry(name)
                        .or_insert_with(|| match installed_dir(ws, name)? {
                            Some(dir) => applied_source(ws, &dir),
                            None => Ok(None),
                        });
                match current {
                    Err(_) => PartState::Unchecked,
                    Ok(None) => PartState::Missing,
                    Ok(Some(found)) if found.id != source.id => PartState::Missing,
                    Ok(Some(found)) if found.digest.is_none() || source.digest.is_none() => {
                        PartState::Unchecked
                    }
                    Ok(Some(found)) if found.digest == source.digest => PartState::Current,
                    Ok(Some(_)) => PartState::Changed,
                }
            };
            (part.clone(), state)
        })
        .collect()
}

pub fn check(ws: &Workspace, name: &str) -> Result<CheckReport> {
    let skill = installed_skill(ws, name)?;
    let mut notes = skill.notes;
    let id = skill.origin.registry_id(&skill.name);
    // A folder you made yourself may hold links, which the digest refuses; the check still runs.
    let digest = digest_files(&skill.dir, true).unwrap_or_else(|error| {
        notes.push(format!("No digest: {error:#}"));
        String::new()
    });
    let mut report = CheckReport {
        digest,
        id,
        sections: Vec::new(),
        name: skill.name,
        has_look: skill.has_look,
        kinds: Vec::new(),
        fonts: Vec::new(),
        manifest: None,
        slots: Default::default(),
        capabilities: Vec::new(),
        compatibility_error: None,
        notes,
    };
    if skill.has_look {
        let pack = match crate::look::load_for_check(&skill.dir)? {
            Ok(pack) => pack,
            Err(manifest) => {
                report.compatibility_error = manifest.compatibility_error();
                report.manifest = Some(manifest);
                return Ok(report);
            }
        };
        report.capabilities = pack.capabilities().into_iter().map(str::to_owned).collect();
        report.sections = pack.sections().into_iter().map(str::to_owned).collect();
        let undeclared = pack.undeclared_capabilities();
        if !undeclared.is_empty() {
            let requires: Vec<String> = pack
                .pack
                .iter()
                .flat_map(|manifest| &manifest.requires)
                .map(String::as_str)
                .chain(undeclared.iter().copied())
                .map(|cap| format!("{cap:?}"))
                .collect();
            // Only schema 2 has a [pack] table.
            let set = match pack.schema {
                1 => "set schema = 2 and, under [pack], requires",
                _ => "set requires",
            };
            report.notes.push(format!(
                "Not listed in [pack] requires: {}. An older VeeCut would fail to read this style instead of asking for an update; {set} = [{}]",
                undeclared.join(", "),
                requires.join(", ")
            ));
        }
        report.manifest = pack.pack;
        report.slots = pack.slots;
        let mut db = cosmic_text::fontdb::Database::new();
        for font in &pack.fonts {
            let before = db.faces().count();
            db.load_font_data(fs::read(skill.dir.join(font))?);
            if db.faces().count() == before {
                bail!("font {font:?} could not be loaded");
            }
        }
        report.kinds = pack.kinds;
        if report.kinds.is_empty() {
            report
                .notes
                .push("No video kinds set. This style appears under Any video.".into());
        }
        report.fonts = pack.fonts;
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn workspace(root: &Path) -> Workspace {
        let ws = Workspace {
            root: root.join("workspace"),
        };
        fs::create_dir_all(&ws.root).unwrap();
        ws
    }

    fn skill(root: &Path, name: &str) {
        fs::create_dir_all(root).unwrap();
        fs::write(
            root.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: {name} description\n---\nInstructions\n"),
        )
        .unwrap();
    }

    #[test]
    fn folder_import_copies_all_skills_and_records_source_safety_and_updates() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = workspace(tmp.path());
        let source = tmp.path().join("bundle");
        skill(&source.join("one"), "one");
        skill(&source.join("two"), "two");
        fs::write(source.join("setup.sh"), "do not run this").unwrap();
        let report = add(&ws, source.to_str().unwrap()).unwrap();
        assert_eq!(report.skills, ["one", "two"]);
        assert!(
            report
                .notes
                .iter()
                .any(|note| note.contains("setup.sh") && note.contains("VeeCut never runs these"))
        );
        assert!(
            report
                .notes
                .iter()
                .any(|note| note == "No licence file: personal use only; do not redistribute")
        );
        for root in ws.skill_dirs() {
            for name in &report.skills {
                assert!(root.join(name).join("SKILL.md").is_file());
            }
        }
        let lock = installed(&ws).unwrap();
        assert_eq!(
            lock.repos[0].source.as_deref(),
            Some(format!("path:{}", source.canonicalize().unwrap().display()).as_str())
        );
        assert_eq!(lock.repos[0].sha256.as_ref().unwrap().len(), 64);
        fs::write(source.join("one/extra.txt"), "new").unwrap();
        let updates = update(&ws, Some("one")).unwrap();
        assert!(updates[0].updated);
        assert_eq!(installed(&ws).unwrap().repos.len(), 1);
        for root in ws.skill_dirs() {
            assert!(root.join("one/extra.txt").is_file());
        }
        remove(&ws, "one").unwrap();
        for root in ws.skill_dirs() {
            assert!(!root.join("one").exists());
            assert!(root.join("two/SKILL.md").is_file());
        }
    }

    fn zip_file(path: &Path, entries: &[(&str, &str)]) {
        let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
        for (name, text) in entries {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn first_party_add_installs_only_catalog_pack_from_checkout() {
        let tmp = tempfile::tempdir().unwrap();
        let checkout = tmp.path().join("checkout");
        let dir = checkout.join("looks/archive-cutout");
        skill(&dir, "archive-cutout");
        fs::write(checkout.join("looks/index.json"), "[]").unwrap();
        fs::write(
            dir.join(LOOK_FILE),
            "schema = 2\n[pack]\nname = 'Checkout copy'\n",
        )
        .unwrap();
        let ws = workspace(&checkout);
        let report = add(&ws, "veecut:archive-cutout").unwrap();
        assert_eq!(report.skills, ["archive-cutout"]);
        assert_eq!(report.commit.len(), 64);
        for root in ws.skill_dirs() {
            assert!(root.join("archive-cutout").join(LOOK_FILE).is_file());
        }
        let info = check(&ws, "archive-cutout").unwrap();
        assert_eq!(
            info.manifest.unwrap().name.as_deref(),
            Some("Checkout copy")
        );
        assert_eq!(
            installed_skills(&ws).unwrap()[0].origin,
            Origin::Catalog("veecut/archive-cutout".into())
        );
        assert!(
            format!("{:#}", add(&ws, "veecut:not-a-style").unwrap_err())
                .contains("unknown first-party style")
        );
    }

    #[test]
    fn first_party_zip_checks_digest_and_extracts_only_named_style() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("main.zip");
        zip_file(
            &archive,
            &[
                ("veecut-studio-main/looks/archive-cutout/SKILL.md", "target"),
                ("veecut-studio-main/elsewhere/SKILL.md", "unrelated"),
            ],
        );
        let bytes = fs::read(&archive).unwrap();
        let sha = format!("{:x}", Sha256::digest(&bytes));
        assert_eq!(checked_digest(&bytes, Some(&sha)).unwrap(), sha);
        assert!(checked_digest(&bytes, Some(&"0".repeat(64))).is_err());
        let content = tmp.path().join("content");
        unpack_main_style(
            &bytes,
            Path::new("looks/archive-cutout"),
            &content,
            &mut 0,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(
            fs::read_to_string(content.join("SKILL.md")).unwrap(),
            "target"
        );
        assert_eq!(files_in(&content).unwrap(), [PathBuf::from("SKILL.md")]);
    }

    #[test]
    fn wrapped_zip_and_nested_zip_install_but_unsafe_paths_leave_workspace_untouched() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = workspace(tmp.path());
        let archive = tmp.path().join("bundle.zip");
        zip_file(
            &archive,
            &[("wrapper/editor/SKILL.md", "---\nname: editor\n---\n")],
        );
        add(&ws, archive.to_str().unwrap()).unwrap();
        for root in ws.skill_dirs() {
            assert!(root.join("editor/SKILL.md").is_file());
        }
        let outer = tmp.path().join("outer.zip");
        let mut zip = zip::ZipWriter::new(fs::File::create(&outer).unwrap());
        zip.start_file(
            "wrapper/inner.zip",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        zip.write_all(&fs::read(&archive).unwrap()).unwrap();
        zip.finish().unwrap();
        assert_eq!(
            add(&ws, outer.to_str().unwrap()).unwrap().skills,
            ["editor-2"]
        );
        let before = fs::read(ws.root.join(LOCK_FILE)).unwrap();
        let outside = tmp.path().join("escape.txt");
        for bad in [
            "../escape.txt".to_string(),
            outside.display().to_string(),
            "C:/escape.txt".to_string(),
            "..\\escape.txt".to_string(),
        ] {
            zip_file(
                &archive,
                &[("new/SKILL.md", "---\nname: new\n---\n"), (&bad, "bad")],
            );
            assert!(
                add(&ws, archive.to_str().unwrap())
                    .unwrap_err()
                    .to_string()
                    .contains("unsafe archive path")
            );
            assert!(!outside.exists());
            assert_eq!(fs::read(ws.root.join(LOCK_FILE)).unwrap(), before);
            for root in ws.skill_dirs() {
                assert!(!root.join("new").exists());
            }
        }
    }

    #[test]
    fn drive_links_parse_without_network() {
        let expected =
            "https://drive.usercontent.google.com/download?id=ab_CD-12&export=download&confirm=t";
        assert_eq!(
            drive_download_url("https://drive.google.com/file/d/ab_CD-12/view?usp=sharing")
                .as_deref(),
            Some(expected)
        );
        assert_eq!(
            drive_download_url("https://drive.google.com/open?usp=sharing&id=ab_CD-12").as_deref(),
            Some(expected)
        );
        assert_eq!(
            drive_download_url("https://drive.google.com/?id=ab_CD-12").as_deref(),
            Some(expected)
        );
        for invalid in [
            "https://evil.example/?id=ab_CD-12",
            "https://drive.google.com/?id=../x",
            "https://drive.google.com/file/d//view",
        ] {
            assert!(drive_download_url(invalid).is_none());
        }
    }

    /// Folder records as the real page embeds them: JavaScript escapes inside one string.
    fn folder_page(entries: &[(&str, &str, &str, &str)]) -> String {
        let records: Vec<String> = entries
            .iter()
            .map(|(id, parent, name, mime)| {
                format!(
                    r"\x5b\x22{id}\x22,\x5b\x22{parent}\x22\x5d,\x22{name}\x22,\x22{mime}\x22,0,null\x5d"
                )
            })
            .collect();
        format!(
            "<html><div data-id=\"decoy\"></div><script>window['_DRIVE_ivd'] = '\\x5b{}\\x5d';</script></html>",
            records.join(r",")
        )
    }

    #[test]
    fn drive_folder_links_parse_without_network() {
        for (link, id) in [
            (
                "https://drive.google.com/drive/folders/1eo-E_Q?usp=sharing",
                "1eo-E_Q",
            ),
            ("https://drive.google.com/drive/folders/1eo-E_Q", "1eo-E_Q"),
            (
                "https://drive.google.com/drive/u/0/folders/1eo-E_Q/",
                "1eo-E_Q",
            ),
            (
                "https://drive.google.com/drive/u/12/folders/1eo-E_Q#x",
                "1eo-E_Q",
            ),
        ] {
            assert_eq!(drive_folder_id(link), Some(id), "{link}");
        }
        for invalid in [
            "https://evil.example/drive/folders/1eo-E_Q",
            "https://drive.google.com/drive/folders/",
            "https://drive.google.com/drive/folders/../x",
            "https://drive.google.com/drive/my-drive",
            "https://drive.google.com/file/d/1eo-E_Q/view",
        ] {
            assert_eq!(drive_folder_id(invalid), None, "{invalid}");
        }
    }

    #[test]
    fn drive_folder_page_yields_its_one_archive() {
        let page = folder_page(&[
            (
                "txt1",
                "FOLDER-1",
                "INSTALL PROMPT (paste).txt",
                r"text\/plain",
            ),
            (
                "zip2",
                "FOLDER-1",
                "it\\x27s-a-skill.zip",
                r"application\/zip",
            ),
            ("mp43", "FOLDER-1", "example.mp4", r"video\/mp4"),
            // A file inside another folder and a folder that looks like an archive are skipped.
            ("zip4", "OTHER", "nested.zip", r"application\/zip"),
            (
                "dir5",
                "FOLDER-1",
                "old.zip",
                r"application\/vnd.google-apps.folder",
            ),
            // The same record repeated by the page is listed once.
            (
                "txt1",
                "FOLDER-1",
                "INSTALL PROMPT (paste).txt",
                r"text\/plain",
            ),
        ]);
        let files = drive_folder_files(&page, "FOLDER-1");
        let ids: Vec<_> = files.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(ids, ["txt1", "zip2", "mp43"]);
        assert_eq!(files[1].1, "it's-a-skill.zip");
        assert_eq!(drive_folder_archive(&files).unwrap(), "zip2");

        let tgz = [("t1".to_string(), "Skill.TAR.GZ".to_string())];
        assert_eq!(drive_folder_archive(&tgz).unwrap(), "t1");
    }

    #[test]
    fn drive_folder_without_exactly_one_archive_names_what_it_found() {
        let page = folder_page(&[
            ("txt1", "FOLDER-1", "notes.txt", r"text\/plain"),
            ("mp42", "FOLDER-1", "example.mp4", r"video\/mp4"),
        ]);
        let err = drive_folder_archive(&drive_folder_files(&page, "FOLDER-1"))
            .unwrap_err()
            .to_string();
        assert!(err.contains("no .zip or .tar.gz"), "{err}");
        assert!(err.contains("notes.txt, example.mp4"), "{err}");

        let page = folder_page(&[
            ("zip1", "FOLDER-1", "a.zip", r"application\/zip"),
            ("zip2", "FOLDER-1", "b.tar.gz", r"application\/gzip"),
        ]);
        let err = drive_folder_archive(&drive_folder_files(&page, "FOLDER-1"))
            .unwrap_err()
            .to_string();
        assert!(err.contains("2 archives (a.zip, b.tar.gz)"), "{err}");

        // A private or unrelated page has no records for this folder.
        let err = drive_folder_archive(&drive_folder_files("<html>Sign in</html>", "FOLDER-1"))
            .unwrap_err()
            .to_string();
        assert!(err.contains("lists no files"), "{err}");
    }

    #[test]
    fn saved_mixes_keep_their_identity_outside_agent_folders_and_legacy_copies_still_work() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(tmp.path()).unwrap();
        let mix = LookPack {
            parts_only: true,
            aspect: Some("1:1".into()),
            ..Default::default()
        };
        let dir = new_skill(&ws, "bulletin", "News", Some(mix.clone())).unwrap();
        assert_eq!(dir, ws.mixes().join("bulletin"));
        assert!(
            ws.skill_dirs()
                .iter()
                .all(|root| !root.join("bulletin").exists())
        );
        let source = applied_source(&ws, &dir).unwrap().unwrap();
        assert_eq!(source.id, "local/bulletin");
        let parts = BTreeMap::from([("canvas".to_owned(), source.clone())]);
        let state = || part_states(&ws, &parts)["canvas"];
        assert_eq!(state(), PartState::Current);
        assert!(new_skill(&ws, "BULLETIN", "Conflicting agent skill", None).is_err());
        Workspace::init(tmp.path()).unwrap();
        assert_eq!(
            source.digest.as_deref(),
            Some(check(&ws, "bulletin").unwrap().digest.as_str())
        );
        let legacy = ws.skill_dirs()[0].join("bulletin");
        copy_dir(&dir, &legacy).unwrap();
        assert!(installed_skill(&ws, "bulletin").is_err());
        assert!(remove(&ws, "bulletin").is_err());
        assert!(dir.is_dir() && legacy.is_dir());
        assert_eq!(state(), PartState::Unchecked);
        fs::rename(&dir, tmp.path().join("aside")).unwrap();
        assert_eq!(state(), PartState::Current);
        assert_eq!(installed_skill(&ws, "bulletin").unwrap().dir, legacy);
        assert!(new_skill(&ws, "bulletin", "Clash", Some(mix)).is_err());
        let other = new_skill(
            &ws,
            "second",
            "New mix",
            Some(crate::look::load(&legacy).unwrap()),
        )
        .unwrap();
        let imported = tmp.path().join("import");
        skill(&imported, "second");
        let result = add(&ws, imported.to_str().unwrap()).unwrap();
        assert_eq!(result.skills, ["second-2"]);
        assert_eq!(installed_skill(&ws, "second").unwrap().dir, other);
        remove(&ws, "second").unwrap();
        assert!(!other.exists());
        assert!(installed_skill(&ws, "second-2").unwrap().dir.is_dir());
        assert_eq!(state(), PartState::Current);
    }

    #[test]
    fn incomplete_or_edited_mix_never_becomes_a_full_style() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = workspace(tmp.path());
        let invalid = LookPack {
            parts_only: true,
            ..Default::default()
        };
        assert!(new_skill(&ws, "empty", "Nothing", Some(invalid)).is_err());
        assert!(!ws.mixes().join("empty").exists());
        let dir = ws.mixes().join("unfinished");
        skill(&dir, "unfinished");
        assert!(installed_skill(&ws, "unfinished").is_err());
        assert!(new_skill(&ws, "unfinished", "Replace", None).is_err());
        fs::write(dir.join(LOOK_FILE), "schema = 2\naspect = '9:16'\n").unwrap();
        assert!(
            check(&ws, "unfinished")
                .unwrap_err()
                .to_string()
                .contains("parts_only")
        );
        assert!(dir.join("SKILL.md").is_file());
    }

    #[cfg(unix)]
    #[test]
    fn linked_mix_roots_cannot_redirect_discovery_or_writes() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(tmp.path()).unwrap();
        let outside = tmp.path().join("other");
        fs::create_dir(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, ws.mixes()).unwrap();
        let mix = LookPack {
            parts_only: true,
            aspect: Some("1:1".into()),
            ..Default::default()
        };
        assert!(new_skill(&ws, "misplaced", "News", Some(mix)).is_err());
        assert!(installed_skills(&ws).is_err());
        assert!(!outside.join("misplaced").exists());
    }

    #[test]
    fn scaffold_list_and_check_distinguish_origins_and_protect_existing_skills() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = workspace(tmp.path());
        for root in ws.skill_dirs() {
            skill(&root.join("veecut"), "veecut");
        }
        let source = tmp.path().join("added");
        skill(&source, "added");
        add(&ws, source.to_str().unwrap()).unwrap();
        let dir = new_skill(&ws, "my-look", "My own look", None).unwrap();
        for root in ws.skill_dirs() {
            assert!(root.join("my-look/SKILL.md").is_file());
            assert!(root.join("my-look/veecut.toml").is_file());
        }
        assert!(new_skill(&ws, "my-look", "replace", None).is_err());
        for unsafe_name in [
            "../escape",
            "/absolute",
            "veecut",
            "VeeCut",
            "nested/name",
            "bad name",
            "",
        ] {
            assert!(new_skill(&ws, unsafe_name, "", None).is_err());
        }
        let list = installed_skills(&ws).unwrap();
        assert_eq!(
            list.iter()
                .map(|s| (s.name.as_str(), &s.origin))
                .collect::<Vec<_>>(),
            vec![
                (
                    "added",
                    &Origin::Added(format!("path:{}", source.canonicalize().unwrap().display()))
                ),
                ("my-look", &Origin::Own),
                ("veecut", &Origin::BuiltIn),
            ]
        );
        assert_eq!(list[1].description, "My own look");
        for skill in &list {
            assert_eq!(installed_skill(&ws, &skill.name).unwrap(), *skill);
        }
        for alias in ["MY-LOOK", "../skills/my-look", "my-look/", "."] {
            assert!(installed_skill(&ws, alias).is_err(), "{alias}");
        }
        assert!(check(&ws, "my-look").unwrap().has_look);
        fs::write(dir.join("setup.py"), "never executed").unwrap();
        assert!(
            check(&ws, "my-look")
                .unwrap()
                .notes
                .iter()
                .any(|note| note.contains("setup.py"))
        );
        fs::write(dir.join(LOOK_FILE), "schema = 99").unwrap();
        assert!(check(&ws, "my-look").is_err());
        assert!(remove(&ws, "veecut").is_err());
        remove(&ws, "my-look").unwrap();
        for root in ws.skill_dirs() {
            assert!(!root.join("my-look").exists());
        }
    }

    #[test]
    fn old_lock_without_source_hash_or_notes_loads() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(LOCK_FILE);
        fs::write(&path, r#"{"repos":[{"repo":"owner/repo","commit":"abc","skills":["example"],"license":null,"security":"SAFE","installed_at":"2026-11-05T00:00:00Z"}]}"#).unwrap();
        let lock = Lock::load(&path).unwrap();
        assert_eq!(lock.repos[0].source, None);
        assert_eq!(lock.repos[0].sha256, None);
        assert!(lock.repos[0].notes.is_empty());
        assert_eq!(lock.version, 1);
        assert_eq!(lock.repos[0].branch, None);
        assert!(lock.repos[0].installed_sha256.is_empty());
        assert_eq!(lock.repos[0].etag, None);
    }

    #[test]
    fn folder_links_and_archive_links_are_rejected() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = workspace(tmp.path());
        let archive = tmp.path().join("link.tar.gz");
        let encoder = flate2::write::GzEncoder::new(
            fs::File::create(&archive).unwrap(),
            flate2::Compression::default(),
        );
        let mut tar = tar::Builder::new(encoder);
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_size(0);
        header.set_mode(0o777);
        header.set_link_name("/outside").unwrap();
        header.set_cksum();
        tar.append_data(&mut header, "wrapper/link", std::io::empty())
            .unwrap();
        tar.into_inner().unwrap().finish().unwrap();
        assert!(add(&ws, archive.to_str().unwrap()).is_err());
        let source = tmp.path().join("source");
        skill(&source, "link-skill");
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(tmp.path(), source.join("link"));
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_dir(tmp.path(), source.join("link"));
        match linked {
            Ok(()) => assert!(add(&ws, source.to_str().unwrap()).is_err()),
            // Windows withholds symlinks without Developer Mode or administrator rights.
            Err(error) => assert!(
                cfg!(windows) && error.raw_os_error() == Some(1314),
                "{error}"
            ),
        }
        assert!(!ws.root.join(LOCK_FILE).exists());
    }

    #[test]
    fn tar_gz_import_keeps_licence_and_checks_fonts() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = workspace(tmp.path());
        let archive = tmp.path().join("bundle.tgz");
        let encoder = flate2::write::GzEncoder::new(
            fs::File::create(&archive).unwrap(),
            flate2::Compression::default(),
        );
        let mut tar = tar::Builder::new(encoder);
        for (name, text) in [
            ("wrapper/font-look/SKILL.md", "---\nname: font-look\n---\n"),
            ("wrapper/font-look/LICENSE", "MIT"),
            (
                "wrapper/font-look/veecut.toml",
                "schema = 1\nfonts = [\"fonts/invalid.ttf\"]\n",
            ),
            ("wrapper/font-look/fonts/invalid.ttf", "not a font"),
        ] {
            let mut header = tar::Header::new_gnu();
            header.set_size(text.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            tar.append_data(&mut header, name, text.as_bytes()).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap();
        let report = add(&ws, archive.to_str().unwrap()).unwrap();
        assert!(
            report
                .notes
                .iter()
                .any(|note| note.contains("Licence files:") && note.contains("LICENSE"))
        );
        assert!(
            check(&ws, "font-look")
                .unwrap_err()
                .to_string()
                .contains("could not be loaded")
        );
        for root in ws.skill_dirs() {
            assert!(root.join("font-look/LICENSE").is_file());
        }
    }

    #[test]
    fn init_embeds_refreshes_and_protects_native_looks() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(tmp.path()).unwrap();
        for root in ws.skill_dirs() {
            assert!(root.join("veecut/reference/skills.md").is_file());
            for name in BUILT_IN_SKILLS
                .iter()
                .copied()
                .filter(|&name| name != "veecut")
            {
                let pack = crate::look::load(&root.join(name)).unwrap();
                assert_eq!(pack.schema, 2);
                assert!(!pack.kinds.is_empty());
                assert!(root.join(name).join("SKILL.md").is_file());
            }
            assert!(root.join("veecut-graphite/LICENSE").is_file());
        }
        let installed = installed_skills(&ws).unwrap();
        for name in BUILT_IN_SKILLS {
            let skill = installed.iter().find(|skill| skill.name == *name).unwrap();
            assert_eq!(skill.origin, Origin::BuiltIn);
            assert!(
                skill
                    .notes
                    .iter()
                    .any(|note| note == "Licence: MIT (VeeCut)")
            );
            assert!(
                !skill
                    .notes
                    .iter()
                    .any(|note| note.starts_with("No licence"))
            );
            assert!(
                !check(&ws, name)
                    .unwrap()
                    .notes
                    .iter()
                    .any(|note| note.starts_with("No licence"))
            );
            assert!(remove(&ws, name).is_err());
            assert!(new_skill(&ws, name, "", None).is_err());
        }
        for root in ws.skill_dirs() {
            fs::write(root.join("veecut-arcade/veecut.toml"), "stale").unwrap();
            fs::write(root.join("veecut-editorial/old.txt"), "stale").unwrap();
        }
        Workspace::init(tmp.path()).unwrap();
        for root in ws.skill_dirs() {
            assert!(crate::look::load(&root.join("veecut-arcade")).is_ok());
            assert!(!root.join("veecut-editorial/old.txt").exists());
        }
        // A forged lock cannot turn a built-in into a removable imported folder.
        fs::write(ws.root.join(LOCK_FILE), r#"{"repos":[{"repo":"owner/repo","commit":"abc","skills":["veecut-arcade"],"license":"MIT","security":"SAFE","installed_at":"2026-11-05T00:00:00Z"}]}"#).unwrap();
        assert!(remove(&ws, "owner/repo").is_err());
        assert!(ws.skill_dirs()[0].join("veecut-arcade/SKILL.md").is_file());
    }

    #[test]
    fn imported_folded_and_literal_descriptions_become_joined_summaries() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = workspace(tmp.path());
        let source = tmp.path().join("bundle");
        for (index, scalar) in [">", ">-", ">+", "|", "|-", "|+"].iter().enumerate() {
            let dir = source.join(format!("skill-{index}"));
            skill(&dir, &format!("skill-{index}"));
            fs::write(dir.join("SKILL.md"), format!(
                "---\nname: skill-{index}\ndescription: {scalar}\n  First line\n  second line.\n\nlicense: MIT\n---\nBody\n"
            )).unwrap();
        }
        add(&ws, source.to_str().unwrap()).unwrap();
        for skill in installed_skills(&ws).unwrap() {
            assert_eq!(skill.description, "First line second line.");
        }
        assert_eq!(
            description("---\ndescription: \"Quoted text\"\n---\n"),
            "Quoted text"
        );
        assert_eq!(
            description("---\ndescription: 'Single quoted'\n---\n"),
            "Single quoted"
        );
    }

    #[test]
    fn check_uses_one_fresh_relative_scan_and_catalog_spdx() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = workspace(tmp.path());
        let source = tmp.path().join("bundle");
        let original = source.join("wrapper/editor");
        skill(&original, "editor");
        fs::create_dir_all(original.join("tools")).unwrap();
        fs::write(original.join("tools/setup.py"), "never run").unwrap();
        add(&ws, source.to_str().unwrap()).unwrap();
        let added = check(&ws, "editor").unwrap();
        assert_eq!(
            added
                .notes
                .iter()
                .filter(|note| note.starts_with("Scripts found:"))
                .count(),
            1
        );
        assert!(
            added
                .notes
                .iter()
                .any(|note| note == "Scripts found: tools/setup.py. VeeCut never runs these")
        );
        assert!(
            !added
                .notes
                .iter()
                .any(|note| note.contains("wrapper/editor"))
        );
        let mut lock = installed(&ws).unwrap();
        lock.repos[0].source = None;
        lock.repos[0].license = Some("Apache-2.0".into());
        lock.save(&ws.root.join(LOCK_FILE)).unwrap();
        let report = check(&ws, "editor").unwrap();
        assert_eq!(
            report
                .notes
                .iter()
                .filter(|note| note.starts_with("Scripts found:"))
                .count(),
            1
        );
        assert_eq!(
            report
                .notes
                .iter()
                .filter(|note| note.starts_with("Licence:"))
                .count(),
            1
        );
        assert!(
            report
                .notes
                .iter()
                .any(|note| note == "Licence: Apache-2.0")
        );
        assert!(
            !report
                .notes
                .iter()
                .any(|note| note.starts_with("No licence"))
        );
        fs::write(ws.skill_dirs()[0].join("editor/LICENSE"), "Apache-2.0").unwrap();
        assert!(
            check(&ws, "editor")
                .unwrap()
                .notes
                .iter()
                .any(|note| note == "Licence files: LICENSE")
        );
    }

    #[test]
    fn skill_with_scripts_gets_one_note_after_frontmatter_in_both_copies() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = workspace(tmp.path());
        let source = tmp.path().join("bundle");
        skill(&source.join("skylight"), "skylight");
        fs::create_dir_all(source.join("skylight/scripts")).unwrap();
        fs::write(source.join("skylight/scripts/pc.mjs"), "never run").unwrap();
        let expected = format!(
            "---\nname: skylight\ndescription: skylight description\n---\n\n{SCRIPT_NOTE}\n\nInstructions\n"
        );
        let check_copies = |name: &str| {
            for root in ws.skill_dirs() {
                let text = fs::read_to_string(root.join(name).join("SKILL.md")).unwrap();
                assert_eq!(text.matches(SCRIPT_NOTE).count(), 1);
                assert_eq!(text, expected);
                assert_eq!(
                    frontmatter_value(&text, "name").as_deref(),
                    Some("skylight")
                );
                assert_eq!(
                    fs::read_to_string(root.join(name).join("scripts/pc.mjs")).unwrap(),
                    "never run"
                );
            }
        };
        add(&ws, source.to_str().unwrap()).unwrap();
        check_copies("skylight");
        // The lock hashes the source, not the marked installed files.
        assert_eq!(
            installed(&ws).unwrap().repos[0].sha256,
            Some(folder_digest(&source).unwrap())
        );

        // Re-adding and updating reinstall from the source; adding an installed (already marked) copy
        // as a new source must not stack a second note.
        add(&ws, source.to_str().unwrap()).unwrap();
        fs::write(source.join("skylight/extra.txt"), "new").unwrap();
        assert!(update(&ws, Some("skylight")).unwrap()[0].updated);
        check_copies("skylight");
        let marked = ws.skill_dirs()[0].join("skylight");
        add(&ws, marked.to_str().unwrap()).unwrap();
        check_copies("skylight-2");
    }

    #[test]
    fn skill_without_scripts_is_installed_byte_identical() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = workspace(tmp.path());
        let source = tmp.path().join("bundle");
        skill(&source.join("plain"), "plain");
        fs::write(source.join("plain/notes.md"), "reference").unwrap();
        add(&ws, source.to_str().unwrap()).unwrap();
        let original = fs::read(source.join("plain/SKILL.md")).unwrap();
        for root in ws.skill_dirs() {
            assert_eq!(fs::read(root.join("plain/SKILL.md")).unwrap(), original);
        }
    }

    #[test]
    fn unchanged_path_sources_are_not_copied_again() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = workspace(tmp.path());
        let folder = tmp.path().join("bundle");
        skill(&folder.join("steady"), "steady");
        let archive = tmp.path().join("packed.zip");
        zip_file(&archive, &[("packed/SKILL.md", "---\nname: packed\n---\n")]);
        add(&ws, folder.to_str().unwrap()).unwrap();
        add(&ws, archive.to_str().unwrap()).unwrap();
        // Finder leaves this behind when someone opens the folder; it is not a change.
        fs::write(folder.join("steady/.DS_Store"), "view settings").unwrap();
        let lock = fs::read(ws.root.join(LOCK_FILE)).unwrap();
        let reports = update(&ws, None).unwrap();
        assert_eq!(reports.len(), 2);
        assert!(
            reports
                .iter()
                .all(|r| !r.updated && r.skipped.is_none() && r.error.is_none()),
            "{reports:?}"
        );
        // Adding a source again rewrites the lock with a new install time.
        assert_eq!(fs::read(ws.root.join(LOCK_FILE)).unwrap(), lock);
        for root in ws.skill_dirs() {
            assert!(!root.join("steady/.DS_Store").exists());
        }
    }

    #[test]
    fn update_keeps_a_skill_edited_on_this_computer_and_updates_the_rest() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = workspace(tmp.path());
        let edited = tmp.path().join("edited");
        let plain = tmp.path().join("plain");
        skill(&edited, "edited");
        skill(&plain, "plain");
        add(&ws, edited.to_str().unwrap()).unwrap();
        add(&ws, plain.to_str().unwrap()).unwrap();
        let mine = ws.skill_dirs()[1].join("edited/SKILL.md");
        fs::write(&mine, "---\nname: edited\n---\nMy own steps\n").unwrap();
        let before: Vec<Vec<u8>> = ws
            .skill_dirs()
            .iter()
            .map(|root| fs::read(root.join("edited/SKILL.md")).unwrap())
            .collect();
        for source in [&edited, &plain] {
            fs::write(source.join("extra.txt"), "new").unwrap();
        }
        let reports = update(&ws, None).unwrap();
        let report = |name: &str| {
            reports
                .iter()
                .find(|r| r.repo == format!("local/{name}"))
                .unwrap()
        };
        assert_eq!(
            report("edited").skipped.as_deref(),
            Some(
                "edited changed on this computer; kept. Remove it and add it again to take the new version."
            )
        );
        assert!(!report("edited").updated && report("plain").updated);
        for (root, bytes) in ws.skill_dirs().iter().zip(&before) {
            assert_eq!(&fs::read(root.join("edited/SKILL.md")).unwrap(), bytes);
            assert!(!root.join("edited/extra.txt").exists());
            assert!(root.join("plain/extra.txt").is_file());
        }
        // Removing it and adding it again takes the new version.
        remove(&ws, "edited").unwrap();
        add(&ws, edited.to_str().unwrap()).unwrap();
        for root in ws.skill_dirs() {
            assert!(root.join("edited/extra.txt").is_file());
        }
    }

    #[test]
    fn check_warns_about_capabilities_a_pack_does_not_declare() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = workspace(tmp.path());
        let source = tmp.path().join("pixel");
        skill(&source, "pixel");
        let pack = |requires: &str| {
            format!(
                "schema = 2\n[pack]\nrequires = {requires}\n[transitions]\nkind = \"pixelate\"\nduration = 0.4\n[sound]\ncut = \"kit:coin\"\n"
            )
        };
        fs::write(source.join(LOOK_FILE), pack(r#"["fx.blur"]"#)).unwrap();
        add(&ws, source.to_str().unwrap()).unwrap();
        let notes = check(&ws, "pixel").unwrap().notes;
        assert!(
            notes.iter().any(|note| note
                == "Not listed in [pack] requires: transition.pixelate, kit.coin. An older VeeCut would fail to read this style instead of asking for an update; set requires = [\"fx.blur\", \"transition.pixelate\", \"kit.coin\"]"),
            "{notes:#?}"
        );
        fs::write(
            ws.skill_dirs()[0].join("pixel").join(LOOK_FILE),
            pack(r#"["transition.pixelate", "kit.coin"]"#),
        )
        .unwrap();
        assert!(
            !check(&ws, "pixel")
                .unwrap()
                .notes
                .iter()
                .any(|note| note.contains("requires"))
        );
    }

    #[test]
    fn new_skill_writes_requires_from_what_the_look_uses() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = workspace(tmp.path());
        let look: LookPack = toml::from_str(
            "schema = 2\n[clips.grade]\nlook = \"soft_mono\"\n[transitions]\nkind = \"whip\"\nduration = 0.2\n[text.marker]\nfont = \"Inter\"\n[sound]\ncut = \"kit:coin\"\n",
        )
        .unwrap();
        let dir = new_skill(&ws, "mine", "Mine", Some(look)).unwrap();
        let written = crate::look::load(&dir).unwrap();
        assert_eq!(
            written.pack.map(|pack| pack.requires).unwrap_or_default(),
            [
                "text.marker",
                "grade.soft_mono",
                "transition.whip",
                "kit.coin"
            ]
        );
        assert!(
            !check(&ws, "mine")
                .unwrap()
                .notes
                .iter()
                .any(|note| note.contains("requires"))
        );
    }

    #[test]
    fn check_reports_registry_id_sections_and_a_digest_that_follows_resources() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(tmp.path()).unwrap();
        let arcade = check(&ws, "veecut-arcade").unwrap();
        assert_eq!(arcade.id, "builtin/veecut-arcade");
        assert_eq!(
            arcade.sections,
            [
                "canvas",
                "captions",
                "text",
                "clips",
                "transitions",
                "overlays",
                "music",
                "sfx"
            ]
        );
        // Editorial supplies cut sounds but no music bed.
        let editorial = check(&ws, "veecut-editorial").unwrap();
        assert!(editorial.sections.contains(&"sfx".to_owned()));
        assert!(!editorial.sections.contains(&"music".to_owned()));

        let source = tmp.path().join("bed");
        skill(&source, "bed");
        fs::create_dir_all(source.join("sounds")).unwrap();
        fs::write(source.join("sounds/bed.wav"), b"first").unwrap();
        fs::write(
            source.join("veecut.toml"),
            "schema = 1\n[sound]\nmusic = \"sounds/bed.wav\"\n",
        )
        .unwrap();
        add(&ws, source.to_str().unwrap()).unwrap();
        let first = check(&ws, "bed").unwrap();
        assert_eq!(first.id, "local/bed");
        assert_eq!(first.sections, ["music"]);
        assert_eq!(first.digest.len(), 64);
        assert_eq!(check(&ws, "bed").unwrap().digest, first.digest);

        let installed = ws.skill_dirs()[0].join("bed");
        fs::write(installed.join("sounds/bed.wav"), b"other").unwrap();
        let sound_changed = check(&ws, "bed").unwrap().digest;
        assert_ne!(
            sound_changed, first.digest,
            "a changed sound keeps its digest"
        );
        fs::write(
            installed.join("veecut.toml"),
            "schema = 1\n[sound]\nmusic = \"sounds/bed.wav\"\nmusic_db = -20.0\n",
        )
        .unwrap();
        assert_ne!(
            check(&ws, "bed").unwrap().digest,
            sound_changed,
            "a changed manifest keeps its digest"
        );
    }

    #[test]
    fn a_nested_sound_has_the_same_project_digest_on_windows_and_macos() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("sounds")).unwrap();
        fs::write(dir.path().join("sounds").join("ding.wav"), b"tone").unwrap();
        let mut hash = Sha256::new();
        hash.update(15u64.to_le_bytes());
        hash.update(b"sounds/ding.wav");
        hash.update(4u64.to_le_bytes());
        hash.update(b"tone");
        assert_eq!(
            digest_files(dir.path(), true).unwrap(),
            format!("{:x}", hash.finalize())
        );
    }

    #[test]
    fn same_name_different_revisions_are_checked_per_part() {
        let dir = tempfile::tempdir().unwrap();
        let ws = Workspace::init(dir.path()).unwrap();
        let pack = ws.skill_dirs()[0].join("veecut-arcade");
        let first = applied_source(&ws, &pack).unwrap().unwrap();
        fs::write(pack.join("local.txt"), "new revision").unwrap();
        let second = applied_source(&ws, &pack).unwrap().unwrap();
        let mut parts = BTreeMap::from([("music".into(), first), ("captions".into(), second)]);
        let states = part_states(&ws, &parts);
        assert_eq!(states["music"], PartState::Changed);
        assert_eq!(states["captions"], PartState::Current);
        parts.get_mut("captions").unwrap().digest = None;
        assert_eq!(part_states(&ws, &parts)["captions"], PartState::Unchecked);
    }

    #[cfg(unix)]
    #[test]
    fn a_hand_made_skill_holding_a_link_does_not_break_the_list_or_its_check() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(tmp.path()).unwrap();
        let own = ws.skill_dirs()[0].join("linked");
        skill(&own, "linked");
        std::os::unix::fs::symlink(own.join("SKILL.md"), own.join("alias.md")).unwrap();
        // Every other skill and style is still listed.
        let installed = installed_skills(&ws).unwrap();
        assert!(installed.iter().any(|skill| skill.name == "veecut-arcade"));
        let report = check(&ws, "linked").unwrap();
        assert_eq!(report.id, "local/linked");
        assert!(report.digest.is_empty());
        assert!(
            report
                .notes
                .iter()
                .any(|note| note.starts_with("No digest")),
            "{:?}",
            report.notes
        );
    }
}
