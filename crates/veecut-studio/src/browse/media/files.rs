//! What the Media tab does with a file: find or replace it, rename it, show it, delete it, take
//! in a whole folder or a `.cube` file. Whatever reads or writes the disk runs on a worker, one
//! task at a time, and lands as one undo step.
use std::{collections::HashMap, sync::mpsc};

use veecut_engine::project::{Backdrop, Source};

use super::*;
use crate::kit;

/// Most files taken from one folder.
const MOST_FILES: usize = 2000;

/// What a card or its menu asked for, by asset id.
pub(in crate::app) enum Act {
    Find(String),
    Replace(String),
    Rename(String),
    Reveal(String),
    Delete(String),
}

/// A question that is open about a file.
pub(in crate::app) enum Ask {
    Rename { id: String, name: String },
    Delete { id: String },
}

/// Work on a file that is running off the UI thread.
pub(in crate::app) struct Job {
    /// The project it is for.
    epoch: u64,
    /// The file it is about, whose card shows that it is busy.
    pub asset: Option<String>,
    rx: mpsc::Receiver<Result<Done, String>>,
}

pub(in crate::app) enum Done {
    Relinked {
        id: String,
        value: serde_json::Value,
        words: &'static str,
    },
    Renamed {
        id: String,
        path: PathBuf,
    },
    Folder(Vec<PathBuf>),
    /// The first files of an empty edit, for its timeline.
    First(Vec<PathBuf>),
    /// A color file, and the clip to filter with it; without one, the whole video.
    Lut {
        asset: Box<Asset>,
        source: Option<Box<Source>>,
        clip: Option<String>,
    },
}

/// How often each file of the project is in the edit: on a track, as a cut-out, a filter or the
/// background.
pub(super) fn uses(project: &Project) -> HashMap<String, usize> {
    let mut uses = HashMap::new();
    let mut add = |id: &str| match uses.get_mut(id) {
        Some(count) => *count += 1,
        None => {
            uses.insert(id.to_owned(), 1);
        }
    };
    for item in project.tracks.iter().flat_map(|track| &track.items) {
        let Some(clip) = item.clip() else { continue };
        add(&clip.asset);
        if let Some(mask) = &clip.mask {
            add(&mask.asset);
        }
        if let Some(lut) = clip.filter.as_ref().and_then(|filter| filter.lut()) {
            add(lut);
        }
    }
    if let Some(lut) = project.look.filter.as_ref().and_then(|filter| filter.lut()) {
        add(lut);
    }
    if let Some(Backdrop::Image { asset }) = &project.canvas.backdrop {
        add(asset);
    }
    uses
}

/// Puts `files` on the timeline of an edit with nothing on it: videos and pictures one after
/// another, sounds under them.
pub(in crate::app) fn in_order(project: &Project, files: &[Asset]) -> Vec<Op> {
    let main = &project.main().id;
    let files = files.iter();
    let files = files.filter(|asset| asset.kind != AssetKind::Lut && !own_business(asset));
    files
        .map(|asset| {
            let mut op = add_clip(asset.id.clone(), 0.0);
            if let Op::AddClip { track, start, .. } = &mut op
                && asset.kind != AssetKind::Audio
            {
                *track = Some(main.clone());
                *start = None;
            }
            op
        })
        .collect()
}

/// Takes a file out of the project with its clips and whatever else used it. Every op leaves a
/// valid project, and together they are one step.
pub(super) fn delete_ops(project: &Project, id: &str) -> Vec<Op> {
    let mut ops = Vec::new();
    let (mut main, mut others) = (Vec::new(), Vec::new());
    for (index, track) in project.tracks.iter().enumerate() {
        for item in &track.items {
            let Some(clip) = item.clip() else { continue };
            let delete = Op::Delete {
                item: item.id.clone(),
            };
            if clip.asset == id {
                match index {
                    0 => main.push(delete),
                    _ => others.push(delete),
                }
                continue;
            }
            let mut patch = serde_json::Map::new();
            if clip.mask.as_ref().is_some_and(|mask| mask.asset == id) {
                patch.insert("mask".into(), serde_json::Value::Null);
            }
            if clip.filter.as_ref().and_then(|filter| filter.lut()) == Some(id) {
                patch.insert("filter".into(), serde_json::Value::Null);
            }
            if !patch.is_empty() {
                ops.push(Op::Patch {
                    item: item.id.clone(),
                    patch: patch.into(),
                });
            }
        }
    }
    // Deleting on the main track closes the gap on every track, so the rest goes first, and the
    // main clips from the last one back.
    ops.append(&mut others);
    ops.extend(main.into_iter().rev());
    if project.look.filter.as_ref().and_then(|filter| filter.lut()) == Some(id) {
        let mut look = project.look.clone();
        look.filter = None;
        ops.push(Op::Set {
            path: "/look".into(),
            value: json!(look),
        });
    }
    if matches!(&project.canvas.backdrop, Some(Backdrop::Image { asset }) if asset == id) {
        let mut canvas = project.canvas.clone();
        canvas.backdrop = None;
        ops.push(Op::Set {
            path: "/canvas".into(),
            value: json!(canvas),
        });
    }
    if project.sources.contains_key(id) {
        let mut sources = project.sources.clone();
        sources.remove(id);
        ops.push(Op::Set {
            path: "/sources".into(),
            value: json!(sources),
        });
    }
    let assets = project.assets.iter().filter(|asset| asset.id != id);
    ops.push(Op::Set {
        path: "/assets".into(),
        value: json!(assets.collect::<Vec<_>>()),
    });
    ops
}

/// The same file under a new name beside the old one, which stays, so that undo and other
/// projects still find it. A link takes no room; a disk without links gets a copy.
fn renamed(from: &Path, name: &str) -> Result<PathBuf, String> {
    let name = name.trim();
    if name.is_empty() || name.starts_with('.') || name.contains(['/', '\\', ':']) {
        return Err("A name cannot be empty, start with a dot or contain / \\ or :.".into());
    }
    let mut file = std::ffi::OsString::from(name);
    if let Some(extension) = from.extension() {
        file.push(".");
        file.push(extension);
    }
    let to = from.with_file_name(file);
    let taken = || format!("{} is already there.", filename(&to));
    match std::fs::hard_link(from, &to) {
        Ok(()) => Ok(to),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Err(taken()),
        Err(_) if to.exists() => Err(taken()),
        Err(_) => match std::fs::copy(from, &to) {
            Ok(_) => Ok(to),
            Err(error) => {
                let _ = std::fs::remove_file(&to);
                Err(format!("Could not rename {}: {error}", filename(from)))
            }
        },
    }
}

/// The videos, pictures and music in `folder` and the folders in it.
fn media_in(folder: &Path) -> Vec<PathBuf> {
    fn walk(folder: &Path, depth: u8, found: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(folder) else {
            return;
        };
        let mut entries: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
        entries.sort_unstable();
        for path in entries {
            if found.len() >= MOST_FILES {
                return;
            }
            if filename(&path).starts_with('.') {
                continue;
            }
            if path.is_dir() {
                if depth > 0 && !path.is_symlink() {
                    walk(&path, depth - 1, found);
                }
            } else if inbox_kind(&path).is_some() {
                found.push(path);
            }
        }
    }
    let mut found = Vec::new();
    walk(folder, 4, &mut found);
    found
}

fn extensions(kind: AssetKind) -> (&'static str, &'static [&'static str]) {
    match kind {
        AssetKind::Video => ("Video", &["mp4", "mov", "mkv", "webm", "m4v"]),
        AssetKind::Audio => (
            "Audio",
            &["mp3", "wav", "m4a", "aac", "flac", "ogg", "aiff"],
        ),
        AssetKind::Image => ("Picture", &["png", "jpg", "jpeg", "webp"]),
        AssetKind::Lut => ("Color file", &["cube"]),
    }
}

impl Studio {
    /// Runs `work` off the UI thread; [`Studio::poll_browser`] takes what it did.
    pub(in crate::app) fn run_file_job(
        &mut self,
        ctx: &egui::Context,
        asset: Option<String>,
        work: impl FnOnce() -> Result<Done, String> + Send + 'static,
    ) {
        if self.browse.job.is_some() {
            self.post_status(StatusKind::Warning, "Wait for the file before this one.");
            return;
        }
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(work());
            ctx.request_repaint();
        });
        self.browse.job = Some(Job {
            epoch: self.epoch,
            asset,
            rx,
        });
    }

    pub(super) fn file_act(&mut self, ctx: &egui::Context, act: Act) {
        let Some(doc) = &self.document else { return };
        let id = match &act {
            Act::Find(id)
            | Act::Replace(id)
            | Act::Rename(id)
            | Act::Reveal(id)
            | Act::Delete(id) => id,
        };
        let Some(asset) = doc.project.asset(id) else {
            return;
        };
        let path = doc.project.asset_path(doc.dir(), asset);
        match act {
            Act::Find(id) => self.relink(ctx, id, "Found the file. Undo takes it back."),
            Act::Replace(id) => self.relink(ctx, id, "Replaced. Undo takes it back."),
            Act::Rename(id) => {
                let name = path.file_stem().map(|stem| stem.to_string_lossy());
                let name = name.unwrap_or_default().into_owned();
                self.browse.media.ask = Some(Ask::Rename { id, name });
            }
            Act::Reveal(_) => {
                if let Err(error) = export::reveal(&path) {
                    self.notice(format!("Could not show the file: {error:#}"));
                }
            }
            Act::Delete(id) => {
                if uses(&doc.project).contains_key(&id) {
                    self.browse.media.ask = Some(Ask::Delete { id });
                } else {
                    self.delete_file(&id);
                }
            }
        }
    }

    /// Asks for the file to use instead of `id` and checks it off the UI thread.
    fn relink(&mut self, ctx: &egui::Context, id: String, words: &'static str) {
        let Some(doc) = &self.document else { return };
        let Some(asset) = doc.project.asset(&id) else {
            return;
        };
        let (name, extensions) = extensions(asset.kind);
        let Some(file) = rfd::FileDialog::new()
            .add_filter(name, extensions)
            .pick_file()
        else {
            return;
        };
        self.relink_to(ctx, id, file, words);
    }

    pub(super) fn relink_to(
        &mut self,
        ctx: &egui::Context,
        id: String,
        file: PathBuf,
        words: &'static str,
    ) {
        let Some(doc) = &self.document else { return };
        let (workspace, project) = (self.workspace.clone(), doc.project.clone());
        let dir = doc.dir().to_owned();
        self.run_file_job(ctx, Some(id.clone()), move || {
            match workspace.relink_op(&project, &dir, &id, &file) {
                Ok(Op::Set { value, .. }) => Ok(Done::Relinked { id, value, words }),
                Ok(_) => Err("That file cannot take its place.".into()),
                Err(error) => Err(format!("{error:#}")),
            }
        });
    }

    fn rename_file(&mut self, ctx: &egui::Context, id: String, name: String) {
        let Some(doc) = &self.document else { return };
        let Some(asset) = doc.project.asset(&id) else {
            return;
        };
        let (path, stored) = (doc.project.asset_path(doc.dir(), asset), asset.path.clone());
        if path.file_stem().is_some_and(|stem| stem == name.trim()) {
            return;
        }
        self.run_file_job(ctx, Some(id.clone()), move || {
            let to = renamed(&path, &name)?;
            let path = stored.with_file_name(to.file_name().unwrap_or_default());
            Ok(Done::Renamed { id, path })
        });
    }

    fn delete_file(&mut self, id: &str) {
        let Some(doc) = &self.document else { return };
        let Some(asset) = doc.project.asset(id) else {
            return;
        };
        let name = filename(&asset.path);
        let ops = delete_ops(&doc.project, id);
        if self.apply(ops) {
            self.post_status(
                StatusKind::Success,
                format!("Deleted {name}. Undo brings it back."),
            );
        }
    }

    /// Asks for a folder and imports what is in it.
    pub(super) fn import_folder(&mut self, ctx: &egui::Context) {
        if let Some(folder) = rfd::FileDialog::new().pick_folder() {
            self.import_from(ctx, folder);
        }
    }

    /// Imports what is in `folder`.
    pub(in crate::app) fn import_from(&mut self, ctx: &egui::Context, folder: PathBuf) {
        self.run_file_job(ctx, None, move || Ok(Done::Folder(media_in(&folder))));
    }

    /// Reads a `.cube` file and filters `clip`, or the whole video, with it.
    pub(in crate::app) fn import_lut(
        &mut self,
        ctx: &egui::Context,
        file: PathBuf,
        clip: Option<String>,
    ) {
        let Some(doc) = &self.document else { return };
        let (workspace, dir) = (self.workspace.clone(), doc.dir().to_owned());
        self.run_file_job(ctx, None, move || {
            let mut probed = Project::new("", VideoKind::default(), Canvas::vertical());
            let id = workspace
                .add_asset(&mut probed, &dir, &file, AssetRole::Image)
                .map_err(|error| format!("Could not add {}: {error:#}", filename(&file)))?;
            let asset = probed
                .asset(&id)
                .cloned()
                .filter(|a| a.kind == AssetKind::Lut);
            Ok(Done::Lut {
                asset: Box::new(asset.ok_or("That is not a .cube color file.")?),
                source: probed.sources.remove(&id).map(Box::new),
                clip,
            })
        });
    }

    /// Lands what a file job did, if its project is still open.
    pub(in crate::app) fn poll_file_job(&mut self, ctx: &egui::Context) {
        let Some(job) = &self.browse.job else { return };
        let done = match job.rx.try_recv() {
            Ok(done) => done,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err("The file task stopped.".into()),
        };
        let epoch = job.epoch;
        self.browse.job = None;
        if epoch != self.epoch {
            return;
        }
        match done {
            Err(error) => self.notice(error),
            Ok(Done::Relinked { id, value, words }) => {
                let Some(index) = self.asset_index(&id) else {
                    return;
                };
                // Read its sound and pictures again.
                self.wave_pending.remove(&id);
                self.waveforms.remove(&id);
                self.strips.forget(self.epoch, &id);
                self.missing = None;
                let path = format!("/assets/{index}");
                if self.apply(vec![Op::Set { path, value }]) {
                    self.post_status(StatusKind::Success, words);
                }
            }
            Ok(Done::Renamed { id, path }) => {
                let Some(index) = self.asset_index(&id) else {
                    return;
                };
                self.missing = None;
                let changed = self.apply(vec![Op::Set {
                    path: format!("/assets/{index}/path"),
                    value: json!(path),
                }]);
                if changed {
                    self.post_status(StatusKind::Success, "Renamed. Undo takes it back.");
                }
            }
            Ok(Done::Folder(files)) => {
                if files.is_empty() {
                    self.notice("No videos, pictures or music in that folder.");
                } else {
                    self.import_files(ctx, files);
                }
            }
            Ok(Done::First(files)) => self.add_first(ctx, files),
            Ok(Done::Lut {
                asset,
                source,
                clip,
            }) => self.add_lut(*asset, source.map(|source| *source), clip),
        }
    }

    fn asset_index(&self, id: &str) -> Option<usize> {
        let assets = &self.document.as_ref()?.project.assets;
        assets.iter().position(|asset| asset.id == id)
    }

    /// The dialog of an open question about a file.
    pub(super) fn file_ask(&mut self, ctx: &egui::Context) {
        let Some(doc) = &self.document else { return };
        match self.browse.media.ask.take() {
            None => {}
            Some(Ask::Rename { id, mut name }) => {
                let dialog = kit::dialog(ctx, "Rename", 320.0, |ui| {
                    let field = egui::TextEdit::singleline(&mut name).desired_width(f32::INFINITY);
                    let field = ui.add(field).accessible_name("New name");
                    let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if !enter && ui.memory(|memory| memory.focused().is_none()) {
                        field.request_focus();
                    }
                    kit::buttons(ui, |ui| {
                        let ok = ui.add(kit::filled("Rename")).clicked();
                        let cancel = ui.add(kit::quiet("Cancel")).clicked();
                        (ok || enter, cancel)
                    })
                });
                let (ok, cancel) = dialog.inner;
                if ok {
                    self.rename_file(ctx, id, name);
                } else if !cancel && !dialog.close {
                    self.browse.media.ask = Some(Ask::Rename { id, name });
                }
            }
            Some(Ask::Delete { id }) => {
                let Some(asset) = doc.project.asset(&id) else {
                    return;
                };
                let title = format!("Delete {}?", filename(&asset.path));
                let count = uses(&doc.project).get(&id).copied().unwrap_or(0);
                // Deleting on the main track also takes the captions over those clips.
                let main = doc.project.main().items.iter();
                let main = main
                    .filter_map(|item| item.clip())
                    .any(|clip| clip.asset == id);
                let used = match (count, main) {
                    (1, false) => "It is in the video once. That goes too.".to_owned(),
                    (1, true) => {
                        "It is in the video once. That clip and its captions go too.".into()
                    }
                    (_, false) => format!("It is in the video {count} times. Those go too."),
                    (_, true) => {
                        format!(
                            "It is in the video {count} times. Those and their captions go too."
                        )
                    }
                };
                let dialog = kit::dialog(ctx, &title, 360.0, |ui| {
                    ui.label(format!("{used} Your file stays on disk."));
                    kit::buttons(ui, |ui| {
                        let ok = ui.add(kit::filled("Delete")).clicked();
                        (ok, ui.add(kit::quiet("Cancel")).clicked())
                    })
                });
                let (ok, cancel) = dialog.inner;
                if ok {
                    self.delete_file(&id);
                } else if !cancel && !dialog.close {
                    self.browse.media.ask = Some(Ask::Delete { id });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renaming_leaves_the_old_file_and_refuses_a_taken_or_broken_name() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("IMG_0001.mp4");
        std::fs::write(&file, b"video").unwrap();
        std::fs::write(tmp.path().join("taken.mp4"), b"other").unwrap();
        let to = renamed(&file, "  Sa palengke  ").unwrap();
        assert_eq!(to, tmp.path().join("Sa palengke.mp4"));
        assert_eq!(std::fs::read(&to).unwrap(), b"video");
        assert!(file.exists(), "undo must still find the old name");
        for name in ["taken", "", ".hidden", "../up", "a:b"] {
            assert!(renamed(&file, name).is_err(), "{name}");
        }
        assert_eq!(
            std::fs::read(tmp.path().join("taken.mp4")).unwrap(),
            b"other"
        );
    }

    #[test]
    fn a_folder_gives_its_media_and_those_of_folders_inside_it() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("day 1/raw")).unwrap();
        std::fs::create_dir_all(tmp.path().join(".cache")).unwrap();
        for name in [
            "b.jpg",
            "a.MP4",
            "notes.txt",
            "day 1/raw/c.wav",
            ".cache/d.mp4",
            "._e.mov",
        ] {
            std::fs::write(tmp.path().join(name), b"x").unwrap();
        }
        let names: Vec<_> = media_in(tmp.path()).iter().map(|p| filename(p)).collect();
        assert_eq!(names, ["a.MP4", "b.jpg", "c.wav"]);
    }

    #[test]
    fn deleting_a_file_removes_every_use_and_leaves_a_valid_project() {
        use veecut_engine::project::{Filter, FilterLook};
        let mut project = Project::new("Delete", VideoKind::Vlog, Canvas::vertical());
        let asset = |id: &str, kind| Asset {
            id: id.into(),
            path: format!("{id}.x").into(),
            kind,
            role: AssetRole::Source,
            width: 80,
            height: 80,
            fps: 30.0,
            duration: if kind == AssetKind::Video { 20.0 } else { 0.0 },
            has_audio: false,
        };
        project.assets = vec![
            asset("talk", AssetKind::Video),
            asset("other", AssetKind::Video),
            asset("pic", AssetKind::Image),
            asset("cube", AssetKind::Lut),
        ];
        let add = |id: &str, start: f64| {
            let mut op = add_clip(id.into(), start);
            if let Op::AddClip { duration, .. } = &mut op {
                *duration = Some(2.0);
            }
            op
        };
        let mut ops = vec![add("talk", 0.0), add("other", 2.0), add("talk", 4.0)];
        ops.push(add("pic", 1.0));
        veecut_engine::ops::apply_all(&mut project, &ops).unwrap();
        project.look.filter = Some(Filter {
            look: FilterLook::Lut {
                asset: "cube".into(),
            },
            amount: 1.0,
        });
        project.canvas.backdrop = Some(Backdrop::Image {
            asset: "pic".into(),
        });
        assert_eq!(uses(&project)["talk"], 2);
        assert_eq!(uses(&project)["pic"], 2);
        for id in ["talk", "pic", "cube", "other"] {
            let mut next = project.clone();
            veecut_engine::ops::apply_all(&mut next, &delete_ops(&project, id)).unwrap();
            assert!(next.asset(id).is_none(), "{id}");
            assert!(!uses(&next).contains_key(id), "{id}");
            assert_eq!(next.assets.len(), 3, "{id}");
        }
    }
}

#[cfg(all(test, unix))]
mod editor_tests {
    use veecut_engine::project::PROJECT_FILE;

    use super::*;
    use crate::app::tests::Rig;

    /// The editor on a project with one picture on the timeline and listed in Files.
    fn one_picture() -> (Rig, PathBuf) {
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        let ws = Workspace::init(&home.join("videos")).unwrap();
        let (dir, mut project) = ws
            .create_project("Files", VideoKind::Vlog, Canvas::vertical())
            .unwrap();
        let file = ws.inbox().join("beach.png");
        image::RgbImage::from_pixel(64, 96, image::Rgb([20, 90, 160]))
            .save(&file)
            .unwrap();
        let asset = ws
            .add_asset(&mut project, &dir, &file, AssetRole::Image)
            .unwrap();
        veecut_engine::ops::apply(&mut project, &add_clip(asset, 0.0)).unwrap();
        ws.save_project(&dir, &project).unwrap();
        (Rig::on(dir.join(PROJECT_FILE)), file)
    }

    fn finish(rig: &mut Rig) {
        let start = Instant::now();
        while rig.studio.browse.job.is_some() {
            rig.frame(vec![]);
            assert!(start.elapsed() < Duration::from_secs(20), "the task hangs");
        }
        rig.frame(vec![]);
    }

    /// Chooses `row` in the menu of the file called `name`.
    fn choose(rig: &mut Rig, name: &str, row: &str) {
        rig.click(name, false);
        rig.frame(vec![]);
        rig.click(&format!("More for {name}"), false);
        rig.frame(vec![]);
        rig.click(row, false);
        rig.frame(vec![]);
        rig.frame(vec![]);
    }

    #[test]
    fn deleting_a_used_file_asks_first_and_one_undo_brings_everything_back() {
        if !crate::services::isolated(
            module_path!(),
            "deleting_a_used_file_asks_first_and_one_undo_brings_everything_back",
        ) {
            return;
        }
        let (mut rig, file) = one_picture();
        let before = rig.project().clone();
        choose(&mut rig, "beach.png", "Delete");
        assert_eq!(*rig.project(), before, "nothing goes before the answer");
        rig.click("Delete", false);
        rig.frame(vec![]);
        assert!(rig.project().assets.is_empty());
        assert!(rig.project().main().items.is_empty());
        assert!(file.exists(), "the file itself stays");
        rig.studio.undo(false);
        assert_eq!(*rig.project(), before);
    }

    #[test]
    fn renaming_and_finding_a_file_keep_its_clips() {
        if !crate::services::isolated(module_path!(), "renaming_and_finding_a_file_keep_its_clips")
        {
            return;
        }
        let (mut rig, file) = one_picture();
        let before = rig.project().clone();
        choose(&mut rig, "beach.png", "Rename");
        rig.studio.browse.media.ask = Some(Ask::Rename {
            id: before.assets[0].id.clone(),
            name: "Boracay".into(),
        });
        rig.frame(vec![]);
        rig.frame(vec![]);
        rig.key(egui::Key::Enter);
        finish(&mut rig);
        assert_eq!(filename(&rig.project().assets[0].path), "Boracay.png");
        assert_eq!(rig.project().tracks, before.tracks);
        rig.studio.undo(false);
        assert_eq!(*rig.project(), before);

        // The file moved outside VeeCut: its card offers Find, and finding it mends the clips.
        let moved = file.with_file_name("moved.png");
        std::fs::rename(&file, &moved).unwrap();
        std::fs::remove_file(file.with_file_name("Boracay.png")).unwrap();
        let start = Instant::now();
        while !rig.sees("Find") {
            rig.frame(vec![]);
            assert!(start.elapsed() < Duration::from_secs(10), "no Find");
        }
        let ctx = rig.ctx.clone();
        let id = before.assets[0].id.clone();
        rig.studio.relink_to(&ctx, id, moved, "Found the file.");
        finish(&mut rig);
        assert_eq!(filename(&rig.project().assets[0].path), "moved.png");
        assert_eq!(rig.project().tracks, before.tracks);
    }
}
