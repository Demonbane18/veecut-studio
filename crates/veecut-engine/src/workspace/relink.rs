//! Missing media: which assets point at files that are gone, where they went, and the op that
//! points an asset at its new place. The asset keeps its id, so clips, timing and its
//! `project.sources` provenance stay as they were.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow, bail};
use serde::Serialize;
use serde_json::json;

use super::Workspace;
use crate::media;
use crate::ops::Op;
use crate::project::{Asset, Project};

/// Folders deeper than this under a search folder are not looked in.
const MAX_DEPTH: usize = 6;
/// A search stops after this many folder entries.
// ponytail: fixed cap, an index per search root if people search whole disks.
const MAX_ENTRIES: usize = 50_000;

/// One missing asset and what a search found for it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Relink {
    pub id: String,
    /// Where the project expects the file, resolved against the project folder.
    pub missing: PathBuf,
    /// The one usable file with the same name, when there is exactly one.
    pub found: Option<PathBuf>,
    /// Why there is no `found`: several matches, an unusable match, or none.
    pub problem: Option<String>,
}

/// Assets whose file does not exist.
pub fn missing<'a>(project: &'a Project, project_dir: &Path) -> Vec<&'a Asset> {
    project
        .assets
        .iter()
        .filter(|asset| !project.asset_path(project_dir, asset).is_file())
        .collect()
}

impl Workspace {
    /// Looks for every missing asset under `folders` by file name, probing each match.
    pub fn find_missing(
        &self,
        project: &Project,
        project_dir: &Path,
        folders: &[PathBuf],
    ) -> Vec<Relink> {
        let missing = missing(project, project_dir);
        if missing.is_empty() {
            return Vec::new();
        }
        let names: Vec<String> = missing
            .iter()
            .map(|a| name_key(&recorded_name(&a.path)))
            .collect();
        let mut matches: Vec<(String, PathBuf)> = Vec::new();
        let mut budget = MAX_ENTRIES;
        for folder in folders {
            collect(folder, &names, 0, &mut budget, &mut matches);
        }
        missing
            .into_iter()
            .map(|asset| {
                let name = recorded_name(&asset.path);
                let key = name_key(&name);
                let mut same: Vec<&PathBuf> = matches
                    .iter()
                    .filter(|(found, _)| *found == key)
                    .map(|(_, path)| path)
                    .collect();
                same.sort();
                same.dedup();
                let usable: Vec<&PathBuf> = same
                    .iter()
                    .copied()
                    .filter(|path| fits(asset, path).is_ok())
                    .collect();
                let (found, problem) = match (usable.as_slice(), same.as_slice()) {
                    ([one], _) => (Some((*one).clone()), None),
                    ([], []) => (None, Some(format!("No file named {name} was found."))),
                    ([], [only]) => (None, fits(asset, only).err().map(|e| format!("{e:#}"))),
                    ([], several) | (several, _) => (
                        None,
                        Some(format!(
                            "{} files named {} fit; choose one: {}",
                            several.len(),
                            name,
                            several
                                .iter()
                                .map(|p| p.display().to_string())
                                .collect::<Vec<_>>()
                                .join(", ")
                        )),
                    ),
                };
                Relink {
                    id: asset.id.clone(),
                    missing: lexical(&project.asset_path(project_dir, asset)),
                    found,
                    problem,
                }
            })
            .collect()
    }
}

/// The file name an asset path records, whichever system saved it: a project from Windows keeps
/// `..\..\inbox\clip.mp4`, which `Path::file_name` on macOS reads as one name.
fn recorded_name(path: &Path) -> String {
    let text = path.to_string_lossy();
    text.rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .to_owned()
}

/// How names are compared: without case where the usual file systems are (Windows, macOS).
fn name_key(name: &str) -> String {
    if cfg!(any(windows, target_os = "macos")) {
        name.to_lowercase()
    } else {
        name.to_owned()
    }
}

/// `path` with `.` and `..` steps folded away, for messages: the file does not exist, so it
/// cannot be canonicalized.
pub(super) fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

impl Workspace {
    /// The op that points asset `id` at `file`, after checking the file is the same kind of
    /// media and long enough. Probed fields are refreshed; the id and role stay.
    pub fn relink_op(
        &self,
        project: &Project,
        project_dir: &Path,
        id: &str,
        file: &Path,
    ) -> Result<Op> {
        let index = project
            .assets
            .iter()
            .position(|asset| asset.id == id)
            .ok_or_else(|| anyhow!("no asset {id:?} in this project"))?;
        let file = std::path::absolute(file)?;
        let asset = &project.assets[index];
        let info = fits(asset, &file)?;
        let mut next = asset.clone();
        next.path = self.stored_path(project_dir, &file)?;
        next.duration = info.duration;
        next.width = info.width;
        next.height = info.height;
        next.fps = info.fps;
        next.has_audio = info.has_audio;
        Ok(Op::Set {
            path: format!("/assets/{index}"),
            value: json!(next),
        })
    }
}

/// Probes `file` and refuses another kind of media, or one shorter than the asset by more
/// than half a second (clips past its end would have nothing to show).
fn fits(asset: &Asset, file: &Path) -> Result<media::MediaInfo> {
    let info = media::probe(file)?;
    if info.kind != asset.kind {
        bail!(
            "{} is {:?}, the project expects {:?}.",
            file.display(),
            info.kind,
            asset.kind
        );
    }
    if asset.duration > 0.0 && info.duration + 0.5 < asset.duration {
        bail!(
            "{} is {:.1} s, the project expects {:.1} s.",
            file.display(),
            info.duration,
            asset.duration
        );
    }
    Ok(info)
}

fn collect(
    dir: &Path,
    names: &[String],
    depth: usize,
    budget: &mut usize,
    out: &mut Vec<(String, PathBuf)>,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if *budget == 0 {
            return;
        }
        *budget -= 1;
        let name = entry.file_name();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            let skip = name.to_string_lossy().starts_with('.') || name == "node_modules";
            if !skip && depth < MAX_DEPTH {
                collect(&entry.path(), names, depth + 1, budget, out);
            }
        } else {
            let key = name_key(&name.to_string_lossy());
            if names.contains(&key) {
                // One file reached by two spellings (/tmp and /private/tmp, or a `\\?\` path)
                // must not look like two.
                let path = entry.path();
                out.push((key, fs::canonicalize(&path).unwrap_or(path)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops;
    use crate::project::{AssetRole, Canvas, VideoKind};
    use std::process::Command;

    fn tone(path: &Path, seconds: f64) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let status = Command::new(media::ffmpeg().unwrap())
            .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
            .arg(format!("sine=frequency=440:duration={seconds}"))
            .arg(path)
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[test]
    fn a_moved_file_is_found_by_name_and_relinked_as_one_op() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(&tmp.path().join("ws")).unwrap();
        let (dir, mut project) = ws
            .create_project("rl", VideoKind::Podcast, Canvas::vertical())
            .unwrap();
        let original = ws.inbox().join("voice.m4a");
        tone(&original, 3.0);
        let id = ws
            .add_asset(&mut project, &dir, &original, AssetRole::Voice)
            .unwrap();
        // Two decoys: a shorter file with the same name and an unrelated file.
        tone(&tmp.path().join("elsewhere/short/voice.m4a"), 1.0);
        tone(&tmp.path().join("elsewhere/other.m4a"), 3.0);
        let moved = tmp.path().join("elsewhere/kept/voice.m4a");
        fs::create_dir_all(moved.parent().unwrap()).unwrap();
        fs::rename(&original, &moved).unwrap();

        assert_eq!(missing(&project, &dir).len(), 1);
        let found = ws.find_missing(&project, &dir, &[tmp.path().join("elsewhere")]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, id);
        let canonical = fs::canonicalize(&moved).unwrap();
        assert_eq!(found[0].found.as_deref(), Some(canonical.as_path()));
        // The same folder named twice, once through a link where the system has one, is one file.
        let again = ws.find_missing(
            &project,
            &dir,
            &[
                tmp.path().join("elsewhere"),
                canonical.parent().unwrap().to_path_buf(),
            ],
        );
        assert_eq!(again[0].found.as_deref(), Some(canonical.as_path()));

        let op = ws.relink_op(&project, &dir, &id, &moved).unwrap();
        ops::apply_all(&mut project, &[op]).unwrap();
        assert!(missing(&project, &dir).is_empty());
        assert_eq!(project.assets[0].id, id);
        assert_eq!(project.assets[0].role, AssetRole::Voice);

        // A file that is too short is refused with the reason.
        let short = tmp.path().join("elsewhere/short/voice.m4a");
        let error = ws.relink_op(&project, &dir, &id, &short).unwrap_err();
        assert!(
            format!("{error:#}").contains("the project expects 3.0 s"),
            "{error:#}"
        );
    }

    #[test]
    fn two_fitting_files_with_the_same_name_are_not_guessed() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(&tmp.path().join("ws")).unwrap();
        let (dir, mut project) = ws
            .create_project("rl", VideoKind::Podcast, Canvas::vertical())
            .unwrap();
        let original = ws.inbox().join("voice.m4a");
        tone(&original, 2.0);
        ws.add_asset(&mut project, &dir, &original, AssetRole::Voice)
            .unwrap();
        fs::remove_file(&original).unwrap();
        tone(&tmp.path().join("a/voice.m4a"), 2.0);
        tone(&tmp.path().join("b/voice.m4a"), 2.0);
        let found = ws.find_missing(&project, &dir, &[tmp.path().to_path_buf()]);
        assert_eq!(found[0].found, None);
        assert!(
            found[0]
                .problem
                .as_deref()
                .unwrap()
                .starts_with("2 files named voice.m4a fit")
        );
    }

    #[test]
    fn names_saved_on_windows_and_case_changes_still_match() {
        assert_eq!(
            recorded_name(Path::new("..\\..\\inbox\\Clip.MP4")),
            "Clip.MP4"
        );
        assert_eq!(recorded_name(Path::new("../../inbox/clip.mp4")), "clip.mp4");
        assert_eq!(
            recorded_name(Path::new("C:\\Media\\take 2.mov")),
            "take 2.mov"
        );
        if cfg!(any(windows, target_os = "macos")) {
            assert_eq!(name_key("Clip.MP4"), name_key("clip.mp4"));
        } else {
            assert_ne!(name_key("Clip.MP4"), name_key("clip.mp4"));
        }

        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(&tmp.path().join("ws")).unwrap();
        let (dir, mut project) = ws
            .create_project("rl", VideoKind::Podcast, Canvas::vertical())
            .unwrap();
        let original = ws.inbox().join("voice.m4a");
        tone(&original, 2.0);
        let id = ws
            .add_asset(&mut project, &dir, &original, AssetRole::Voice)
            .unwrap();
        fs::remove_file(&original).unwrap();
        // As a project saved on Windows records it.
        project.assets[0].path = PathBuf::from("..\\..\\inbox\\Voice.M4A");
        tone(&tmp.path().join("moved/voice.m4a"), 2.0);
        let found = ws.find_missing(&project, &dir, &[tmp.path().join("moved")]);
        assert_eq!(found[0].id, id);
        if cfg!(any(windows, target_os = "macos")) {
            assert!(found[0].found.is_some(), "{:?}", found[0].problem);
        }
    }
}
