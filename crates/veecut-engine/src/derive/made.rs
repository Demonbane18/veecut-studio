//! The files the tools make: where they are kept, what they were made from, and the way back.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

use super::shake::Move;
use super::{Curve, Job, Shot, Strength};
use crate::fsutil;
use crate::ops::{self, Op};
use crate::project::{Asset, AssetRole, FaceSample, Point, Project, Rect};
use crate::transcript::{Transcript, TranscriptWord};

/// Part of every cache key: raise it when a tool's result changes.
const VERSION: u32 = 1;
/// The project's own folder for files VeeCut made for it.
const FOLDER: &str = "media";

/// How a file was made.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "tool", rename_all = "snake_case")]
pub enum Tool {
    Freeze {
        /// Left, top, width and height of the source pixels on screen, and the size they are
        /// drawn at.
        crop: [u32; 4],
        size: (u32, u32),
        /// The speed and frame rate it was watched at.
        pace: (f64, f64),
    },
    Reverse {
        sound: bool,
    },
    Ramp {
        curve: Curve,
        strength: Strength,
        /// The clip's speed and length before the ramp.
        speed: f64,
        before: f64,
        /// The ramp begins this far into the file, in seconds. Up to there and after its end the
        /// file runs at the clip's own speed.
        lead: f64,
        /// The ramp kept the clip's length.
        same_length: bool,
        sound: bool,
        fps: f64,
    },
    Steady {
        strength: Strength,
        /// Shake before and after, in thousandths of the picture's width a frame.
        before: f64,
        after: f64,
        /// How much closer the picture is, 1 for not at all.
        zoom: f64,
        /// How frames were moved, a few a second, in pixels.
        way: Vec<Move>,
    },
    Sound,
    Follow {
        /// Width of the crop over its height.
        shape: f64,
        /// The centre of the crop at seconds of the made file, in fractions of the source.
        way: Vec<(f64, Point)>,
        /// The clip's focus and crop before.
        focus: Option<Point>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        crop: Option<Rect>,
    },
}

impl Tool {
    fn name(&self) -> &'static str {
        match self {
            Tool::Freeze { .. } => "freeze",
            Tool::Reverse { .. } => "reverse",
            Tool::Ramp { curve, .. } => curve.slug(),
            Tool::Steady { .. } => "steady",
            Tool::Sound => "sound",
            Tool::Follow { .. } => "follow",
        }
    }

    /// Whether a moment of the made file is as far from its start as it was in the part it was made
    /// from, so what is said in one is said in the other.
    pub(crate) fn keeps_time(&self) -> bool {
        matches!(
            self,
            Tool::Sound | Tool::Steady { .. } | Tool::Follow { .. }
        )
    }

    fn extension(&self, shows: bool) -> &'static str {
        match self {
            Tool::Freeze { .. } => "png",
            Tool::Sound => "wav",
            _ if !shows => "wav",
            _ => "mov",
        }
    }
}

/// What a made file came from. It is kept beside the file as `<file>.made.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MadeFrom {
    /// The asset it was made from, and that asset's path as the project wrote it.
    pub asset: String,
    pub path: PathBuf,
    /// The part that was used, in seconds of that asset.
    pub from: f64,
    pub to: f64,
    #[serde(flatten)]
    pub tool: Tool,
}

fn record(file: &Path) -> PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push(".made.json");
    PathBuf::from(name)
}

fn read(file: &Path) -> Option<MadeFrom> {
    serde_json::from_slice(&fs::read(record(file)).ok()?).ok()
}

/// What `asset` was made from, when one of the tools made it.
pub fn made_from(project: &Project, project_dir: &Path, asset: &str) -> Option<MadeFrom> {
    read(&project.asset_path(project_dir, project.asset(asset)?))
}

/// Makes the file `tool` gives for the shot's part of its source, unless it is there from an
/// earlier run, and adds it to `project` as an asset. `build` writes the file and returns the
/// tool with what it measured. Nothing is left behind when it fails or is stopped.
pub(super) fn make(
    job: &mut Job,
    project: &mut Project,
    shot: &Shot,
    tool: Tool,
    role: AssetRole,
    build: impl FnOnce(&mut Job, &Path, Tool) -> Result<Tool>,
) -> Result<String> {
    let (from, to) = (shot.from, shot.to);
    let folder = job.dir.join(FOLDER);
    let (stem, key) = name(&shot.file, (from, to), &tool)?;
    let extension = tool.extension(shot.shows());
    let file = folder.join(format!("{stem}-{key}.{extension}"));
    // The key in it makes the id the same every time. A transcript saved for this asset can then
    // never be taken for another asset's after an undo.
    let id = format!("{}-{key}", tool.name());
    if !file.is_file() || read(&file).is_none() {
        fs::create_dir_all(&folder).with_context(|| format!("creating {}", folder.display()))?;
        sweep(&folder);
        let part = Part::new(&folder, &format!(".{extension}"))?;
        let tool = build(job, &part, tool)?;
        job.check()?;
        let origin = MadeFrom {
            asset: shot.asset.id.clone(),
            path: shot.asset.path.clone(),
            from,
            to,
            tool,
        };
        // The record first: a file without one counts as unfinished.
        fsutil::write_atomic(&record(&file), &serde_json::to_vec_pretty(&origin)?)?;
        part.keep(&file)?;
    }
    adopt(job, project, &shot.asset.id, &file, id, role)
}

/// Begins the name of a file that is still being made.
pub(crate) const PART: &str = ".making-";

/// A file that is still being made. It goes with its owner, unless somebody keeps it.
pub(crate) struct Part(Option<tempfile::TempPath>);

impl Part {
    pub fn new(folder: &Path, suffix: &str) -> Result<Self> {
        let file = tempfile::Builder::new()
            .prefix(PART)
            .suffix(suffix)
            .tempfile_in(folder)
            .with_context(|| format!("creating a file in {}", folder.display()))?;
        Ok(Self(Some(file.into_temp_path())))
    }

    /// Gives a finished file its name.
    pub fn keep(mut self, file: &Path) -> Result<()> {
        let part = self.0.take().expect("nobody took it");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&part, fs::Permissions::from_mode(0o644))?;
        }
        fsutil::put_in_place(part, |part| part.persist(file))
            .map_err(|refused| {
                // Its drop tidies up, also when the file is held a little longer.
                self.0 = Some(refused.path);
                refused.error
            })
            .with_context(|| format!("saving {}", file.display()))
    }
}

impl std::ops::Deref for Part {
    type Target = Path;

    fn deref(&self) -> &Path {
        self.0.as_ref().expect("nobody took it")
    }
}

impl Drop for Part {
    fn drop(&mut self) {
        let Some(part) = self.0.take() else { return };
        let path = part.to_path_buf();
        drop(part);
        // Windows holds on to a file for a moment after the program that wrote it has ended.
        for _ in 0..40 {
            if !path.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
            let _ = fs::remove_file(&path);
        }
    }
}

/// Removes what killed runs left behind.
pub(crate) fn sweep(folder: &Path) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let ours = entry.file_name().to_string_lossy().starts_with(PART);
        if ours && fsutil::untouched(&entry.path()) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// What a made file is called, for example `beach-reverse`, and the key that follows: it stands
/// for the source file, the part of it and the settings.
fn name(source: &Path, (from, to): (f64, f64), tool: &Tool) -> Result<(String, String)> {
    let meta = fs::metadata(source).with_context(|| format!("reading {}", source.display()))?;
    let changed = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .unwrap_or_default();
    let name = source.file_name().unwrap_or_default().to_string_lossy();
    // Its name, size and date rather than its place: a moved workspace finds its files again.
    let key = Sha256::digest(format!(
        "{VERSION}|{name}|{}|{}|{from:.6}|{to:.6}|{}",
        meta.len(),
        changed.as_nanos(),
        serde_json::to_string(tool)?
    ));
    let mut stem = source.file_stem().unwrap_or_default().to_string_lossy();
    if read(source).is_some()
        && let Some((root, _)) = stem.rsplit_once('-')
    {
        // Made from a made file: name the recording once.
        stem = root.to_owned().into();
    }
    let key: String = key.iter().take(4).map(|b| format!("{b:02x}")).collect();
    Ok((format!("{}-{}", plain(&stem), tool.name()), key))
}

/// A recording's name as the files made from it begin.
fn plain(stem: &str) -> String {
    let stem: String = stem
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .take(40)
        .collect();
    stem.trim_matches('-').to_owned()
}

/// Whether two files show one recording: they are the same, or a tool made one of them from it. It
/// goes by the names of made files, so nothing has to be read.
pub(crate) fn same_recording(a: &Asset, b: &Asset) -> bool {
    let name = |asset: &Asset| {
        let stem = asset.path.file_stem().unwrap_or_default().to_string_lossy();
        let folder = asset.path.parent();
        let Some((mut name, _key)) =
            (stem.rsplit_once('-')).filter(|_| folder.is_some_and(|f| f.ends_with(FOLDER)))
        else {
            return (plain(&stem), false);
        };
        let tools = ["freeze", "reverse", "steady", "sound", "follow"];
        let tools = || tools.into_iter().chain(Curve::ALL.map(Curve::slug));
        while let Some(rest) = tools().find_map(|tool| name.strip_suffix(tool)?.strip_suffix('-')) {
            name = rest;
        }
        (name.to_owned(), true)
    };
    let ((one, made), (two, too)) = (name(a), name(b));
    a.id == b.id || (made || too) && one == two
}

/// Adds a made file as asset `id`, with the rights its source came with.
fn adopt(
    job: &Job,
    project: &mut Project,
    parent: &str,
    file: &Path,
    id: String,
    role: AssetRole,
) -> Result<String> {
    if project.asset(&id).is_none() {
        job.ws.add_asset(project, job.dir, file, role)?;
        project.assets.last_mut().context("no asset was added")?.id = id.clone();
    }
    if let Some(source) = project.sources.get(parent).cloned() {
        project.sources.insert(id.clone(), source);
    }
    Ok(id)
}

/// The asset `origin` names, added again when the project no longer has it.
pub(super) fn source_of(job: &Job, project: &mut Project, origin: &MadeFrom) -> Result<Asset> {
    let known = |a: &&Asset| a.path == origin.path;
    let found = project
        .asset(&origin.asset)
        .filter(known)
        .or_else(|| project.assets.iter().find(known));
    if let Some(asset) = found {
        return Ok(asset.clone());
    }
    let file = job.dir.join(&origin.path);
    let id = job
        .ws
        .add_asset(project, job.dir, &file, AssetRole::Source)?;
    Ok(project.asset(&id).expect("just added").clone())
}

/// Keeps what is known about the shot for the file made from it: with `words` what is said, so
/// captions can be rebuilt, and the faces captions stay off. `time` turns source seconds into
/// seconds of the file, `place` a face box into its box in that picture.
pub(super) fn keep_known(
    job: &Job,
    project: &mut Project,
    shot: &Shot,
    asset: &str,
    words: bool,
    time: impl Fn(f64) -> f64,
    place: impl Fn(FaceSample) -> FaceSample,
) -> Result<()> {
    let (from, to) = (shot.from, shot.to);
    if words {
        for path in Transcript::paths(job.dir)? {
            let Ok(transcript) = Transcript::load(&path) else {
                continue;
            };
            if transcript.asset != shot.asset.id {
                continue;
            }
            let kept = transcript.words.iter().filter(|w| {
                let middle = (w.start + w.end) / 2.0;
                middle >= from && middle < to
            });
            Transcript {
                asset: asset.to_owned(),
                duration: time(to),
                words: kept
                    .map(|w| TranscriptWord {
                        start: time(w.start.max(from)),
                        end: time(w.end.min(to)),
                        ..w.clone()
                    })
                    .collect(),
                ..transcript.clone()
            }
            .save(&job.dir.join(format!("transcript-{asset}.json")))?;
            break;
        }
    }
    let near = 1.0;
    let mut faces: Vec<FaceSample> = project
        .faces
        .get(&shot.asset.id)
        .into_iter()
        .flatten()
        .filter(|f| f.t >= from - near && f.t <= to + near)
        .map(|f| FaceSample {
            t: time(f.t),
            ..place(*f)
        })
        .collect();
    if !faces.is_empty() {
        faces.sort_by(|a, b| a.t.total_cmp(&b.t));
        project.faces.insert(asset.to_owned(), faces);
    }
    Ok(())
}

/// The ops that turn `base` into `next`, one for each part of the project a tool can change.
pub fn changes(base: &Project, next: &Project) -> Vec<Op> {
    let mut list = Vec::new();
    let mut set = |path: &str, value: serde_json::Value, changed: bool| {
        if changed {
            list.push(Op::Set {
                path: path.into(),
                value,
            });
        }
    };
    set("/assets", json!(next.assets), base.assets != next.assets);
    set(
        "/sources",
        json!(next.sources),
        base.sources != next.sources,
    );
    set("/faces", json!(next.faces), base.faces != next.faces);
    set("/canvas", json!(next.canvas), base.canvas != next.canvas);
    set("/look", json!(next.look), base.look != next.look);
    set("/tracks", json!(next.tracks), base.tracks != next.tracks);
    set(
        "/canvas/backdrop",
        json!(next.canvas.backdrop),
        base.canvas.backdrop != next.canvas.backdrop,
    );
    set(
        "/markers",
        json!(next.markers),
        base.markers != next.markers,
    );
    list
}

/// `next` as the ops make it, so what a tool returns has passed every check an op does.
pub(crate) fn checked(base: &Project, next: &Project) -> Result<Project> {
    let mut project = base.clone();
    ops::apply_all(&mut project, &changes(base, next))?;
    Ok(project)
}
