//! Export: one window that asks where the video goes and what to save, then shows how far it is, and
//! ends on the finished video. Rendering runs on a worker thread, which then checks the file it wrote;
//! `poll_export` collects both. The last result stays for the project until the next export.
use std::{
    io::Write as _,
    sync::{Arc, Mutex, OnceLock, atomic::AtomicBool},
};

use veecut_engine::{
    actions, captions,
    fix::{self, Fix},
    generate::Stop,
    media as files,
    qa::{self, QaReport},
    render::{Quality, RenderOptions},
    workspace::ExportName,
};

use super::shortcuts::{Command, keys};
use super::*;
use crate::{
    icons::Icon,
    kit::{self, Tone, Unit},
};

#[path = "export_done.rs"]
mod done;
#[path = "export_section.rs"]
mod section;

pub(super) use done::copy_file;

/// A name and the shape that belongs to it.
type Place = (&'static str, fn() -> Canvas);

/// Where people post, with the shape a video has there.
const PLACES: [Place; 4] = [
    ("TikTok and Reels", Canvas::vertical),
    ("YouTube", Canvas::landscape),
    ("Feed", Canvas::portrait),
    ("Square", Canvas::square),
];

/// Pictures are drawn at about twice the size they show at, so text stays readable on a sharp screen:
/// the large one, and the ones on the cards.
const SHOT_EDGE: u32 = 800;
const CARD_EDGE: u32 = 200;

/// What a file saved beside the video, or without one, ends in.
const BESIDE: [&str; 6] = ["srt", "vtt", "jpg", "mp3", "m4a", "wav"];

type Checked = Result<QaReport, String>;

/// How sharp the video is, and how long making it takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Level {
    Draft,
    Best,
    Uhd,
}

impl Level {
    /// What there is to choose from for a video of `canvas`, the best one with the number people
    /// know it by. Without 4K when that has no more pixels.
    fn choices(canvas: &Canvas) -> Vec<(Self, String)> {
        let short = canvas.width.min(canvas.height);
        let best = match short {
            2160.. => "Best 4K".into(),
            _ => format!("Best {short}p"),
        };
        let mut choices = vec![(Self::Draft, "Quick draft".into()), (Self::Best, best)];
        if Self::Uhd.size(canvas) != [canvas.width, canvas.height] {
            choices.push((Self::Uhd, "Sharp 4K".into()));
        }
        choices
    }

    fn quality(self) -> Quality {
        match self {
            Self::Draft => Quality::Draft,
            Self::Best | Self::Uhd => Quality::Final,
        }
    }

    /// The pixels of the file: those of `canvas`, or for 4K as many as 3840 by 2160 has room for.
    fn size(self, canvas: &Canvas) -> [u32; 2] {
        let sides = [canvas.width, canvas.height];
        let (short, long) = (
            canvas.width.min(canvas.height),
            canvas.width.max(canvas.height),
        );
        let grow = (2160.0 / f64::from(short)).min(3840.0 / f64::from(long));
        if self != Self::Uhd || grow <= 1.0 {
            return sides;
        }
        sides.map(|side| (f64::from(side) * grow / 2.0).round() as u32 * 2)
    }
}

/// What an export writes, all under one name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Save {
    video: bool,
    captions: bool,
    cover: bool,
    /// The sound alone, in place of the video.
    sound: bool,
}

impl Save {
    const VIDEO: Self = Self {
        video: true,
        captions: false,
        cover: false,
        sound: false,
    };

    const CAPTIONS: Self = Self {
        video: false,
        captions: true,
        ..Self::VIDEO
    };

    const COVER: Self = Self {
        video: false,
        cover: true,
        ..Self::VIDEO
    };

    /// Whether something is saved that every file of the edit goes into, and its rights with it.
    fn whole(self) -> bool {
        self.video || self.sound
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CaptionFile {
    Srt,
    Vtt,
}

/// The kinds of sound files, each by its ending.
const SOUND_FILES: [(&str, &str); 3] = [("mp3", "MP3"), ("m4a", "M4A"), ("wav", "WAV")];

/// The files an export wrote.
#[derive(Default)]
pub(super) struct Saved {
    video: Option<PathBuf>,
    beside: Vec<PathBuf>,
    /// What could not be saved although the rest was.
    problem: Option<String>,
}

/// The check of the exported file, which the export worker runs once the render succeeds.
enum Check {
    Running(mpsc::Receiver<Checked>),
    Done(Checked),
}

/// The output frame at the export's own playhead.
struct Shot {
    /// Full output dimensions, frame time and project revision (not the picture's own size).
    key: ([u32; 2], u64, u64),
    rx: Option<mpsc::Receiver<Result<tiny_skia::Pixmap, String>>>,
    texture: Option<egui::TextureHandle>,
    error: Option<String>,
}

/// The edit in every shape, laid out and drawn one after another once the large picture is there.
struct PlaceShots {
    revision: u64,
    stop: Stop,
    rx: Option<mpsc::Receiver<Placed<egui::ColorImage>>>,
    places: Vec<Placed<egui::TextureHandle>>,
}

impl Drop for PlaceShots {
    fn drop(&mut self) {
        self.stop.stop();
    }
}

/// The edit in another shape, or why it cannot have that one.
type Fitted = Result<Arc<Project>, String>;

/// A size, the edit in it, and its picture unless that could not be drawn.
type Placed<P> = ([u32; 2], Fitted, Option<P>);

/// A copy of `project` of this `size`, changed like asking for that shape changes it: a screen stays
/// whole, faces and captions keep their place.
fn fitted(
    ws: &Workspace,
    file: &Path,
    project: &Project,
    size: [u32; 2],
    stop: &Stop,
) -> Result<Project> {
    let [width, height] = size;
    let mut canvas = project.canvas.clone();
    if size == [canvas.width, canvas.height] {
        return Ok(project.clone());
    }
    (canvas.width, canvas.height) = (width, height);
    let shape = canvas.aspect_name();
    if project.duration() <= 0.0 || Canvas::from_aspect(&shape).is_none() {
        let mut project = project.clone();
        project.canvas = canvas;
        return Ok(project);
    }
    let scene = actions::Scene {
        ws,
        project,
        file,
        at: 0.0,
        selection: &[],
    };
    let inputs = actions::Inputs::from([("shape".into(), shape)]);
    let done = actions::run("change_shape", &inputs, &scene, &mut |_| {}, stop)?;
    Ok(done.project)
}

/// What the worker says about itself.
#[derive(Default)]
struct Progress {
    stage: &'static str,
    /// How much of the stage is done, 0 to 1.
    part: f64,
    /// The frame it is on, and at the end one of the finished file.
    picture: Option<egui::ColorImage>,
}

pub(super) struct Export {
    pub(super) open: bool,
    pub(super) history: Option<export_history::History>,
    section: Option<section::Section>,
    /// The range actually handed to the running or last export, not the open picker.
    pub(super) test_range: Option<(f64, f64)>,
    /// Export opens on the form as it was left: someone went to look at something first.
    pub(super) resume: bool,
    /// The project the dialog and its last result belong to.
    project: PathBuf,
    /// None follows the project's exact size, including custom sizes and style changes.
    pub(super) preset: Option<[u32; 2]>,
    at: f64,
    level: Level,
    save: Save,
    caption_file: CaptionFile,
    /// The ending of the file the sound alone goes into.
    sound_file: &'static str,
    /// Where the files go, and their name without its ending.
    folder: PathBuf,
    name: String,
    custom_path: bool,
    pub(super) running: bool,
    began: Instant,
    progress: Arc<Mutex<Progress>>,
    pub(super) cancel: Arc<AtomicBool>,
    rx: Option<mpsc::Receiver<Result<Saved, String>>>,
    /// The last video: the file written, or why the export failed.
    pub(super) result: Option<Result<PathBuf, String>>,
    /// The captions and the cover saved with it, or alone.
    beside: Vec<PathBuf>,
    beside_problem: Option<String>,
    check: Option<Check>,
    /// The window shows the last result and not the form.
    receipt: bool,
    /// The revision of the edit that was exported last.
    exported: u64,
    /// How loud the video was before Make it louder, while and after that runs.
    quiet: Option<f32>,
    /// The size, quality and files of the last export, to make the same again.
    made: (Option<[u32; 2]>, Level, Save),
    bytes: u64,
    /// How the last file's size compares to what was expected. The same footage goes on like that.
    weight: f64,
    /// The picture of a running or finished export.
    live: Option<egui::TextureHandle>,
    /// The finished file is on the clipboard.
    copied: bool,
    /// Why Export did not start, or why the finished video would not open.
    pub(super) problem: Option<String>,
    /// The files last saved for another editor, with what to say about them.
    pub(super) handed_off: Option<(PathBuf, String)>,
    shot: Option<Shot>,
    places: Option<PlaceShots>,
}

impl Default for Export {
    fn default() -> Self {
        Self {
            open: false,
            history: None,
            section: None,
            test_range: None,
            resume: false,
            project: PathBuf::new(),
            preset: None,
            at: 0.0,
            level: Level::Best,
            save: Save::VIDEO,
            caption_file: CaptionFile::Srt,
            sound_file: SOUND_FILES[0].0,
            folder: PathBuf::new(),
            name: String::new(),
            custom_path: false,
            running: false,
            began: Instant::now(),
            progress: Arc::default(),
            cancel: Arc::default(),
            rx: None,
            result: None,
            beside: Vec::new(),
            beside_problem: None,
            check: None,
            receipt: false,
            exported: 0,
            quiet: None,
            made: (None, Level::Best, Save::VIDEO),
            bytes: 0,
            weight: 1.0,
            live: None,
            copied: false,
            problem: None,
            handed_off: None,
            shot: None,
            places: None,
        }
    }
}

impl Export {
    /// The running export in a few words: its stage, and how far that is.
    pub(super) fn status(&self) -> String {
        if self.cancel.load(Ordering::Relaxed) {
            return "Stopping the export".into();
        }
        match self.progress.lock() {
            Ok(progress) if !progress.stage.is_empty() => {
                format!("{}: {:.0}%", progress.stage, progress.part * 100.0)
            }
            _ => "Exporting".into(),
        }
    }

    pub(super) fn belongs_to(&self, doc: &Document) -> bool {
        self.project == doc.path
    }

    /// Opens the window on `project`. A running export shows as it is, and the last one while the edit
    /// is still what was exported. Otherwise the form starts over at the project's size and playhead.
    fn reopen(&mut self, project: &Path, revision: u64, at: f64, path: &Path) {
        self.open = true;
        self.history = None;
        self.section = None;
        if self.running {
            return;
        }
        self.handed_off = None;
        if self.project != project {
            self.project = project.to_owned();
            self.result = None;
            self.beside.clear();
            self.check = None;
            self.test_range = None;
            self.weight = 1.0;
        }
        self.receipt = self.succeeded() && self.exported == revision;
        self.start_over(at, path);
    }

    fn start_over(&mut self, at: f64, path: &Path) {
        self.shot = None;
        self.places = None;
        self.at = at;
        self.preset = None;
        self.level = Level::Best;
        self.save = Save::VIDEO;
        self.set_path(path);
        self.problem = None;
    }

    fn succeeded(&self) -> bool {
        match &self.result {
            Some(result) => result.is_ok(),
            None => !self.beside.is_empty(),
        }
    }

    fn output_canvas(&self, source: &Canvas) -> Canvas {
        let [width, height] = self.preset.unwrap_or([source.width, source.height]);
        Canvas {
            width,
            height,
            ..source.clone()
        }
    }

    /// The edit of this `revision` in another shape, once that is worked out.
    fn fitted(&self, size: [u32; 2], revision: u64) -> Option<&Fitted> {
        let shots = self.places.as_ref()?;
        let mut places = shots.places.iter();
        let place = places.find(|(place, ..)| shots.revision == revision && *place == size);
        place.map(|(_, fitted, _)| fitted)
    }

    /// For captures: what the window shows has its pictures.
    pub(super) fn preview_ready(&self) -> bool {
        if !self.open {
            return true;
        }
        if let Some(history) = &self.history {
            return history.ready();
        }
        if self.running {
            return self.live.is_some();
        }
        if self.receipt {
            return !matches!(self.check, Some(Check::Running(_)));
        }
        let places = |places: &PlaceShots| places.rx.is_none();
        let chosen = |shot: &Shot| self.preset.is_none_or(|size| shot.key.0 == size);
        (self.shot.as_ref()).is_some_and(|shot| shot.rx.is_none() && chosen(shot))
            && (self.section.is_some() || self.places.as_ref().is_some_and(places))
    }

    fn set_path(&mut self, path: &Path) {
        self.custom_path = false;
        self.folder = path.parent().map(Path::to_owned).unwrap_or_default();
        self.name = path
            .file_stem()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    }

    /// The video's file. The captions and the cover have its name with another ending.
    fn path(&self) -> PathBuf {
        let name = self.name.trim();
        let name = name.strip_suffix(".mp4").unwrap_or(name);
        self.folder.join(format!("{name}.mp4"))
    }

    /// The files beside the video, in the order they are written.
    fn beside(&self, project: &Project) -> Vec<PathBuf> {
        let video = self.path();
        let captions = match self.caption_file {
            CaptionFile::Srt => "srt",
            CaptionFile::Vtt => "vtt",
        };
        let wanted = [
            (self.save.captions && has_captions(project), captions),
            (self.save.cover, "jpg"),
            (self.save.sound, self.sound_file),
        ];
        let wanted = wanted.into_iter().filter(|(wanted, _)| *wanted);
        wanted.map(|(_, end)| video.with_extension(end)).collect()
    }

    /// About how large the video will be, once it is known which encoder makes it.
    fn expected_bytes(&self, canvas: &Canvas, seconds: f64) -> Option<f64> {
        let encoder = ENCODER.get()?;
        let size = self.level.size(canvas);
        let quality = self.level.quality();
        let bytes = render::estimated_bytes(encoder, size, canvas.fps, seconds, quality)?;
        Some(bytes as f64)
    }

    /// A render started: it replaces the last result and its check.
    pub(super) fn started(
        &mut self,
        rx: mpsc::Receiver<Result<Saved, String>>,
        check: mpsc::Receiver<Checked>,
        range: Option<(f64, f64)>,
    ) {
        self.close_section();
        self.test_range = range;
        self.running = true;
        self.began = Instant::now();
        self.cancel.store(false, Ordering::Relaxed);
        if let Ok(mut progress) = self.progress.lock() {
            *progress = Progress::default();
        }
        self.rx = Some(rx);
        self.result = None;
        self.beside.clear();
        self.beside_problem = None;
        self.live = None;
        self.quiet = None;
        self.made = (self.preset, self.level, self.save);
        self.copied = false;
        self.check = Some(Check::Running(check));
        self.problem = None;
        self.handed_off = None;
    }

    fn finished(&mut self, result: Result<Saved, String>) {
        self.running = false;
        self.rx = None;
        // Stopping is not a failure: the form comes back as it was.
        self.receipt = result.is_ok() || !self.cancel.load(Ordering::Relaxed);
        match result {
            Ok(saved) => {
                self.result = saved.video.map(Ok);
                self.beside = saved.beside;
                self.beside_problem = saved.problem;
            }
            Err(error) => self.result = Some(Err(error)),
        }
    }

    /// What to say once it is done.
    pub(super) fn said(&self) -> &'static str {
        match (&self.result, self.test_range) {
            (Some(_), Some(_)) => "Part exported.",
            (Some(_), None) => "Video exported.",
            (None, _) => "Saved.",
        }
    }

    /// The last export once its check is in: the file with what the check found, or why the
    /// export or the check failed.
    pub(super) fn outcome(&self) -> Option<Result<(&Path, &QaReport), &str>> {
        match (self.result.as_ref()?, self.check.as_ref()) {
            (Err(error), _) => Some(Err(error)),
            (Ok(path), Some(Check::Done(Ok(report)))) => Some(Ok((path, report))),
            (Ok(_), Some(Check::Done(Err(error)))) => Some(Err(error)),
            (Ok(_), _) => None,
        }
    }
}

/// The encoder exports use, once a worker has asked ffmpeg.
static ENCODER: OnceLock<&'static str> = OnceLock::new();

fn find_encoder() {
    if ENCODER.get().is_none() {
        thread::spawn(|| {
            if let Ok(encoder) = render::encoder() {
                let _ = ENCODER.set(encoder);
                crate::wake();
            }
        });
    }
}

fn has_captions(project: &Project) -> bool {
    let track = project.track_of_kind(TrackKind::Captions);
    track.is_some_and(|track| !project.tracks[track].items.is_empty())
}

/// The cards: the four places, and before them the project's own size when it is none of theirs.
fn places(project: &Canvas) -> Vec<(&'static str, [u32; 2])> {
    let own = [project.width, project.height];
    let mut places: Vec<_> = PLACES
        .iter()
        .map(|(name, canvas)| (*name, canvas()))
        .map(|(name, canvas)| (name, [canvas.width, canvas.height]))
        .collect();
    if places.iter().all(|(_, size)| *size != own) {
        places.insert(0, ("Same as project", own));
    }
    places
}

impl Studio {
    /// Leaves the form as it is to look at what is left to check.
    pub(super) fn review_export(&mut self) {
        self.export.resume = true;
        self.export.open = false;
        self.expanded_preview = false;
        self.menus.review = true;
    }

    pub(super) fn open_export(&mut self) {
        self.finish_typing();
        let Some(doc) = &self.document else { return };
        self.menus.review = false;
        let kept = std::mem::take(&mut self.export.resume) && self.export.belongs_to(doc);
        if kept || self.export.running {
            self.export.open = true;
        } else {
            find_encoder();
            let next = self.next_export_path(doc);
            let folder = self.workspace.outbox();
            let path = next.as_deref().unwrap_or(&folder);
            self.export
                .reopen(&doc.path, doc.revision, self.playhead, path);
            if let Err(error) = next {
                // Keep the folder picker usable even if the outbox cannot be read.
                self.export.folder = folder;
                self.export.name.clear();
                self.export.problem = Some(error);
            }
        }
        if self.playback.playing {
            self.invalidate_preview();
        }
    }

    /// Opens the window on the last export, also when the edit has moved on since.
    pub(super) fn show_exported(&mut self) {
        self.open_export();
        self.export.receipt = self.export.succeeded();
    }

    pub(super) fn open_export_history(&mut self) {
        if !self.export.open {
            self.open_export();
        }
        if let Some(doc) = &self.document
            && self.export.belongs_to(doc)
            && !self.export.running
        {
            self.export.history = Some(export_history::History::new(&self.workspace, doc.dir()));
        }
    }

    /// While the form was open another renderer may have taken the suggested name.
    fn suggest_next_export(&mut self) {
        let Some(doc) = &self.document else { return };
        match self.next_export_path(doc) {
            Ok(next) => self.export.set_path(&next),
            Err(error) => {
                self.export.name.clear();
                self.export.problem = Some(error);
            }
        }
    }

    /// `outbox/<the project's name>.mp4`, with a number when that is taken, also by captions or a
    /// cover saved without a video.
    fn next_export_path(&self, doc: &Document) -> Result<PathBuf, String> {
        let outbox = self.workspace.outbox();
        // An outbox nobody can read is said before anything is made for it.
        match std::fs::read_dir(&outbox) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(format!("{}: {error}", outbox.display()));
            }
            _ => {}
        }
        let slug = filename(doc.dir());
        let name = match file_name_of(&doc.project.name) {
            name if name.is_empty() => slug,
            name => name,
        };
        let numbered = |n: u32| match n {
            1 => name.clone(),
            n => format!("{name} {n}"),
        };
        let free = |stem: &String| {
            let mut ends = BESIDE.iter().chain(&["mp4"]);
            // A project called "talk-v2" does not take the name of another one's second draft.
            ExportName::from_stem(stem).is_none()
                && !ends.any(|end| {
                    outbox
                        .join(format!("{stem}.{end}"))
                        .symlink_metadata()
                        .is_ok()
                })
        };
        let stem = (1..).map(numbered).find(free).expect("numbers go on");
        Ok(outbox.join(format!("{stem}.mp4")))
    }

    pub(super) fn export_dialog(&mut self, ctx: &egui::Context) {
        if !self.export.open {
            return;
        }
        let Some(doc) = &self.document else {
            self.export.open = false;
            return;
        };
        if self.export.running {
            // Also one started in another project, which can still be watched and stopped here.
            self.export_progress(ctx);
            return;
        }
        if !self.export.belongs_to(doc) {
            self.export.open = false;
            return;
        }
        if let Some(history) = &mut self.export.history {
            if history.show(ctx, &self.workspace, doc) {
                self.export.history = None;
                if !self.export.custom_path {
                    self.suggest_next_export();
                }
            }
            return;
        }
        if let Some(section) = self.export.section {
            self.section_dialog(ctx, section);
        } else if self.export.receipt {
            self.export_done(ctx);
        } else {
            self.export_form(ctx);
        }
    }

    /// A style being tried is settled first, so the video has the version on screen. True while it
    /// is not.
    fn settle_trial(&mut self, ctx: &egui::Context) -> bool {
        let Some(doc) = &self.document else {
            return false;
        };
        let trial = self.style_trial.as_ref();
        let Some(trial) = trial.filter(|trial| trial.revision == doc.revision) else {
            return false;
        };
        let mut settle = None;
        let title = format!("Keep {}?", trial.title);
        let dialog = kit::dialog(ctx, &title, 360.0, |ui| {
            ui.label("You are only trying it. Export needs to know.");
            kit::buttons(ui, |ui| {
                if ui.add(kit::filled("Keep")).clicked() {
                    settle = Some(true);
                }
                if ui.add(kit::quiet("Leave it out")).clicked() {
                    settle = Some(false);
                }
            });
        });
        if let Some(keep) = settle {
            if keep {
                self.finish_typing();
            }
            self.finish_style_trial(keep);
        } else if dialog.close {
            self.export.open = false;
        }
        true
    }

    fn export_form(&mut self, ctx: &egui::Context) {
        if self.settle_trial(ctx) {
            return;
        }
        let Some(doc) = &self.document else { return };
        let canvas = doc.project.canvas.clone();
        let seconds = doc.project.duration();
        let last = self.export.save.sound || self.export.level.quality() == Quality::Final;
        let blockers = if self.export.save.whole() && last {
            veecut_engine::footage::blocking_sources(&doc.project)
        } else {
            Vec::new()
        };
        let missing = self.missing_media();
        let (mut start, mut act) = (false, None);
        let window = ctx.content_rect();
        let dialog = kit::dialog(ctx, "Export", 800.0, |ui| {
            let height = (window.height() - 190.0).clamp(180.0, 430.0);
            let left = (ui.available_width() * 0.36).min(300.0);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 18.0;
                let down = egui::Layout::top_down(egui::Align::Min);
                ui.allocate_ui_with_layout(egui::vec2(left, height), down, |ui| {
                    let output = self.export.output_canvas(&canvas);
                    self.shot_ui(ui, &output, height - 34.0);
                    self.scrub_ui(ui);
                });
                let rest = egui::vec2(ui.available_width(), height);
                ui.allocate_ui_with_layout(rest, down, |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    egui::ScrollArea::vertical()
                        .max_height(height)
                        .min_scrolled_height(height)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width() - 8.0);
                            self.place_ui(ui, &canvas);
                            self.save_ui(ui);
                            ui.separator();
                            act = self.checks_ui(ui, &missing, &blockers);
                        });
                });
            });
            self.handed_off_ui(ui);
            if let Some(problem) = &self.export.problem {
                error_ui(ui, problem);
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                act = self.more_menu(ui, &canvas).or(act.take());
                ui.weak(self.facts(&canvas, seconds));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let save = self.export.save;
                    let why = if self.ask.run.is_some() {
                        Some("VeeCut is still changing the video.")
                    } else if save.whole() && !missing.is_empty() {
                        Some("Find the missing file first.")
                    } else if !blockers.is_empty() && save.sound {
                        Some("Check the rights first.")
                    } else if !blockers.is_empty() {
                        Some("Check the rights first, or choose Quick draft.")
                    } else {
                        None
                    };
                    let ready = why.is_none();
                    let export = kit::primary((Icon::EXPORT, "Export"));
                    let export = ui
                        .add_enabled(ready, export)
                        .on_disabled_hover_text(why.unwrap_or_default());
                    // Nothing else has the keyboard, so Enter means the one button that leads.
                    let enter = ui.memory(|memory| memory.focused().is_none())
                        && ui.input(|input| input.key_pressed(egui::Key::Enter));
                    start = export.clicked() || ready && enter;
                });
            });
        });
        if dialog.close {
            self.export.open = false;
        }
        match act {
            Some(Act::Earlier) => self.open_export_history(),
            Some(Act::Part) => {
                self.open_section();
            }
            Some(Act::HandOff) => {
                self.finish_typing();
                self.hand_off();
            }
            Some(Act::Only(save)) => {
                self.export.save = save;
                start = true;
            }
            Some(Act::Review) => self.review_export(),
            Some(Act::Look(note)) => {
                self.review_export();
                let doc = self.document.as_ref();
                if let Some(at) = doc.and_then(|doc| inspector::moment(&note, &doc.project)) {
                    self.seek(at);
                }
            }
            Some(Act::Fix(fix)) => self.take_way_out(&fix),
            Some(Act::Find) => {
                if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                    self.relink_from(folder);
                }
            }
            Some(Act::Allow(asset)) => {
                let yes = documentary::source_set(&asset, "approved", json!(true));
                self.apply(vec![yes]);
            }
            None => {}
        }
        if start && let Err(problem) = self.start_export(ctx) {
            self.export.problem = Some(problem);
        }
        // The form itself is always for a video or its sound.
        if !self.export.running && !self.export.save.whole() {
            self.export.save = Save::VIDEO;
        }
    }

    /// "1:09, about 45 MB".
    fn facts(&self, canvas: &Canvas, seconds: f64) -> String {
        let length = short_duration(seconds);
        if self.export.save.sound {
            return length;
        }
        if !self.export.save.video {
            return String::new();
        }
        let output = self.export.output_canvas(canvas);
        match self.export.expected_bytes(&output, seconds) {
            Some(bytes) => format!("{length}, about {}", rounded(bytes * self.export.weight)),
            None => length,
        }
    }

    /// Where it goes, as pictures, and how sharp.
    fn place_ui(&mut self, ui: &mut egui::Ui, project: &Canvas) {
        let places = places(project);
        let own = [project.width, project.height];
        let chosen = self.export.preset.unwrap_or(own);
        let drawn = self.export.places.as_ref().map(|shots| &shots.places);
        let mut picked = None;
        kit::card_grid(ui, places.len(), 1.15, None, |ui, index| {
            let (name, size) = places[index];
            let shape = Canvas::new(size[0], size[1]);
            let (note, detail) = (shape.aspect_name(), format!("{} x {}", size[0], size[1]));
            let card = kit::Card::new(name)
                .detail(&detail)
                .selected(size == chosen)
                .without_plus();
            // A custom size can have a long ratio, which says nothing.
            let card = if note.len() <= 5 {
                card.note(&note)
            } else {
                card
            };
            let card = card.show(ui, |ui, rect| {
                match drawn.and_then(|drawn| drawn.get(index)) {
                    Some((_, _, Some(texture))) => {
                        paint_texture(ui, rect.shrink(8.0), texture);
                    }
                    _ => {
                        // The shape alone, until the picture is there.
                        let sides = egui::vec2(size[0] as f32, size[1] as f32);
                        let room = rect.shrink(8.0).size() / sides;
                        let shape = sides * room.x.min(room.y);
                        let shape = egui::Rect::from_center_size(rect.center(), shape);
                        ui.painter().rect_filled(shape, 2, theme::LINE_STRONG);
                    }
                }
            });
            if card.once() {
                picked = Some(size);
            }
        });
        if let Some(size) = picked {
            self.export.preset = (size != own).then_some(size);
        }
        ui.add_space(2.0);
        let save = &mut self.export.save;
        kit::row(ui, "Save", |ui| {
            let kinds = [(false, "Video"), (true, "Sound")];
            if kit::segments(ui, &mut save.sound, &kinds) {
                save.video = !save.sound;
            }
        });
        if save.sound {
            kit::row(ui, "File", |ui| {
                kit::segments(ui, &mut self.export.sound_file, &SOUND_FILES);
            });
            return;
        }
        let output = self.export.output_canvas(project);
        let levels = Level::choices(&output);
        if levels.iter().all(|(level, _)| *level != self.export.level) {
            self.export.level = Level::Best;
        }
        let levels: Vec<_> = levels
            .iter()
            .map(|(level, name)| (*level, &name[..]))
            .collect();
        kit::row(ui, "Quality", |ui| {
            kit::segments(ui, &mut self.export.level, &levels);
        });
    }

    /// What is saved, and under which name.
    fn save_ui(&mut self, ui: &mut egui::Ui) {
        kit::row(ui, "Name", |ui| {
            let place = self.export.folder.display().to_string();
            let folder = ui.add(kit::icon_button(Icon::FOLDER_OPEN, "Folder"));
            if folder.on_hover_text(&place).clicked()
                && let Some(folder) = rfd::FileDialog::new()
                    .set_directory(&self.export.folder)
                    .pick_folder()
            {
                self.export.folder = folder;
                self.export.custom_path = true;
            }
            let name = egui::TextEdit::singleline(&mut self.export.name)
                .desired_width(ui.available_width() - 16.0);
            if ui.add(name).accessible_name("File name").changed() {
                self.export.custom_path = true;
            }
        });
        ui.separator();
        let save = &mut self.export.save;
        if self
            .document
            .as_ref()
            .is_some_and(|doc| has_captions(&doc.project))
        {
            let row = kit::toggle_row(ui, "Captions file", &mut save.captions)
                .on_hover_text("For YouTube's own captions. The ones on the picture stay.");
            if save.captions {
                let mut place = row.rect;
                place.max.x -= 44.0;
                place.min.x = place.max.x - 104.0;
                ui.place(place, |ui: &mut egui::Ui| {
                    let kinds = [(CaptionFile::Srt, "SRT"), (CaptionFile::Vtt, "VTT")];
                    kit::segments(ui, &mut self.export.caption_file, &kinds);
                    ui.response()
                });
            }
        }
        kit::toggle_row(ui, "Cover picture", &mut save.cover)
            .on_hover_text("The moment you see here");
    }

    /// The names of the files the video needs and that are not there.
    fn missing_media(&self) -> Vec<String> {
        let (Some(doc), Some((_, missing))) = (&self.document, &self.missing) else {
            return Vec::new();
        };
        if missing.is_empty() {
            return Vec::new();
        }
        let used = veecut_engine::footage::used_assets(&doc.project);
        let missing = missing.iter().filter(|(id, _)| used.contains(id.as_str()));
        missing.map(|(_, name)| name.clone()).collect()
    }

    /// The notes that the button over the editor counts, in their own words.
    fn notes_to_check(&self) -> Vec<String> {
        let project = self.document.as_ref().map(|doc| &doc.project);
        let kept = project.into_iter().flat_map(inspector::pending_reviews);
        let notes = kept.chain(self.open_findings());
        notes
            .map(|(_, words)| crate::timeline::strip_emphasis(words))
            .collect()
    }

    /// What is still open, each with the way to it.
    fn checks_ui(
        &self,
        ui: &mut egui::Ui,
        missing: &[String],
        blockers: &[(String, Source)],
    ) -> Option<Act> {
        let mut act = None;
        let unfinished = self.notes.unfinished_edits().count();
        let checks = checks(missing, &self.notes_to_check(), unfinished);
        if let Some(run) = &self.ask.run {
            let doing = self.notes.get(run.id);
            let doing = doing.map_or_else(String::new, |note| note_flow::in_words(&note.steps));
            kit::finding(ui, Tone::Plain, &doing, |ui| {
                theme::busy(ui);
            });
        }
        for (words, name, jump) in &checks {
            kit::finding(ui, Tone::Warn, words, |ui| {
                let free = !matches!(jump, Act::Fix(_)) || self.ask.run.is_none();
                let button = egui::Button::new(*name).small();
                if ui.add_enabled(free, button).clicked() {
                    act = Some(jump.clone());
                }
            });
        }
        for (asset, source) in blockers {
            let unclear = "The rights are not clear.";
            let why = source.flag_reason.as_deref().unwrap_or(unclear);
            let mut words = format!("{}: {why}", source.title);
            if !source.license.is_empty() {
                words += &format!(" Licence: {}.", source.license);
            }
            // The evidence for the decision sits next to the button that makes it.
            kit::finding(ui, Tone::Warn, &words, |ui| {
                let allow = ui.small_button("Allow");
                if allow.on_hover_text("I checked and may use it").clicked() {
                    act = Some(Act::Allow(asset.clone()));
                }
                let page = kit::icon_button(Icon::ARROW_SQUARE_OUT, "Open the page");
                if !source.url.is_empty() && ui.add(page).clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(&source.url));
                }
            });
        }
        if checks.is_empty() && blockers.is_empty() {
            kit::finding(ui, Tone::Good, "Nothing left to check", |_| {});
        }
        act
    }

    /// What few people need: a part of the video, the ones before it, another editor, and the
    /// technical side.
    fn more_menu(&self, ui: &mut egui::Ui, project: &Canvas) -> Option<Act> {
        let doc = self.document.as_ref()?;
        let frames = (doc.project.duration() * project.fps).round();
        let output = self.export.output_canvas(project);
        let [width, height] = self.export.level.size(&output);
        let mut act = None;
        let more = ui.add(kit::icon_button(Icon::DOTS_THREE, "More"));
        kit::menu(&more, |ui| {
            ui.add_enabled_ui(frames >= 2.0, |ui| {
                if kit::menu_row(ui, Icon::SELECTION, "Only a part", "").clicked() {
                    act = Some(Act::Part);
                }
            });
            let earlier = Icon::CLOCK_COUNTER_CLOCKWISE;
            if kit::menu_row(ui, earlier, "Earlier exports", "").clicked() {
                act = Some(Act::Earlier);
            }
            if has_captions(&doc.project)
                && kit::menu_row(ui, Icon::SUBTITLES, "Only the captions", "").clicked()
            {
                act = Some(Act::Only(Save::CAPTIONS));
            }
            if kit::menu_row(ui, Icon::IMAGE, "Only the cover", "").clicked() {
                act = Some(Act::Only(Save::COVER));
            }
            let other = kit::menu_row(ui, Icon::SHARE_NETWORK, "Resolve or Final Cut", "");
            let other = other.on_hover_text("Cuts, layers and sound as FCPXML, captions as SRT");
            if other.clicked() {
                act = Some(Act::HandOff);
            }
            ui.separator();
            for words in [
                format!("{width} x {height}, {} fps", output.fps),
                "MP4, H.264 and AAC".into(),
            ] {
                ui.horizontal(|ui| {
                    // In line with the rows.
                    ui.add_space(10.0);
                    ui.small(egui::RichText::new(words).color(theme::TEXT_MUTED));
                });
            }
        });
        act
    }

    /// One render in flight. When the person scrubs or changes the shape, discard a superseded
    /// result and start just the newest request. Never label an old shot with a new time.
    fn shot(&mut self, ctx: &egui::Context, canvas: &Canvas, at: f64) -> Option<&Shot> {
        let doc = self.document.as_ref()?;
        let key = ([canvas.width, canvas.height], at.to_bits(), doc.revision);
        if let Some(shot) = &mut self.export.shot
            && let Some(rx) = &shot.rx
        {
            let frame = match rx.try_recv() {
                Ok(frame) => frame,
                Err(mpsc::TryRecvError::Empty) => return None,
                Err(mpsc::TryRecvError::Disconnected) => {
                    Err("The picture could not be drawn.".into())
                }
            };
            shot.rx = None;
            if shot.key == key {
                match frame {
                    Ok(pixels) => {
                        shot.texture = Some(ctx.load_texture(
                            "export shape",
                            pixmap_image(&pixels),
                            egui::TextureOptions::LINEAR,
                        ));
                    }
                    Err(error) => shot.error = Some(error),
                }
            }
        }
        if self.export.shot.as_ref().is_none_or(|shot| shot.key != key) {
            let mut shot = Shot {
                key,
                rx: None,
                texture: None,
                error: None,
            };
            if *canvas == doc.project.canvas
                && at == playback::paused_frame_time(&doc.project, self.playhead)
                && self.preview_due.is_none()
                && self.texture_generation == Some(self.playback.generation())
                && let Some(texture) = &self.texture
                && texture.size().into_iter().max().unwrap() >= SHOT_EDGE as usize
            {
                shot.texture = Some(texture.clone());
            } else {
                let project = if canvas.width == doc.project.canvas.width
                    && canvas.height == doc.project.canvas.height
                {
                    Ok(Arc::new(doc.project.clone()))
                } else {
                    // Until it is there, the busy sign stands for it.
                    self.export.fitted(key.0, doc.revision)?.clone()
                };
                match project {
                    Ok(project) => {
                        let (tx, rx) = mpsc::channel();
                        let [width, height] = playback::preview_size(canvas, SHOT_EDGE);
                        let dir = doc.dir().to_owned();
                        let ctx = ctx.clone();
                        thread::spawn(move || {
                            let frame = render::render_frame(&project, &dir, at, width, height)
                                .map_err(|error| format!("{error:#}"));
                            let _ = tx.send(frame);
                            ctx.request_repaint();
                        });
                        shot.rx = Some(rx);
                    }
                    Err(error) => shot.error = Some(error),
                }
            }
            self.export.shot = Some(shot);
        }
        self.export.shot.as_ref()
    }

    /// Asks for the edit in every shape and its picture on the card, after the large one, and takes
    /// those that are done.
    fn draw_places(&mut self, ctx: &egui::Context) {
        let Some(doc) = &self.document else { return };
        let current = |shots: &PlaceShots| shots.revision == doc.revision;
        if !self.export.places.as_ref().is_some_and(current) {
            // In another shape the large one waits for this.
            let first = match &self.export.shot {
                Some(shot) => shot.rx.is_some(),
                None => self.export.preset.is_none(),
            };
            if first {
                return;
            }
            let (tx, rx) = mpsc::channel();
            let (mut project, file) = (doc.project.clone(), doc.path.clone());
            let (ws, dir) = (self.workspace.clone(), doc.dir().to_owned());
            let at = playback::paused_frame_time(&doc.project, self.export.at);
            let places = places(&project.canvas);
            let sizes: Vec<_> = places.into_iter().map(|(_, size)| size).collect();
            let stop = Stop::default();
            let stopped = stop.clone();
            thread::spawn(move || {
                for size in sizes {
                    let fitted = fitted(&ws, &file, &project, size, &stopped);
                    let fitted = fitted.map(Arc::new).map_err(|error| format!("{error:#}"));
                    let mut picture = None;
                    if let Ok(fitted) = &fitted {
                        // Whom one shape was aimed at, the next one need not look for.
                        project.faces.clone_from(&fitted.faces);
                        project.cameras.clone_from(&fitted.cameras);
                        let [width, height] = playback::preview_size(&fitted.canvas, CARD_EDGE);
                        // Without one, the card keeps the plain shape.
                        let frame = render::render_frame(fitted, &dir, at, width, height);
                        picture = frame.ok().map(|frame| pixmap_image(&frame));
                    }
                    if stopped.is_stopped() || tx.send((size, fitted, picture)).is_err() {
                        return;
                    }
                    crate::wake();
                }
            });
            self.export.places = Some(PlaceShots {
                revision: doc.revision,
                stop,
                rx: Some(rx),
                places: Vec::new(),
            });
        }
        let Some(shots) = &mut self.export.places else {
            return;
        };
        while let Some(rx) = &shots.rx {
            match rx.try_recv() {
                Ok((size, fitted, image)) => {
                    let linear = egui::TextureOptions::LINEAR;
                    let texture =
                        image.map(|image| ctx.load_texture("export place", image, linear));
                    shots.places.push((size, fitted, texture));
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => shots.rx = None,
            }
        }
    }

    /// The picture as it will be exported, `height` tall, or why there is none.
    fn shot_ui(&mut self, ui: &mut egui::Ui, canvas: &Canvas, height: f32) {
        let size = egui::vec2(ui.available_width(), height);
        let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        ui.painter()
            .rect_filled(rect, theme::CARD_RADIUS, theme::BG_APP);
        let guide = self.safe_guide;
        let missing = missing_words(&self.missing_media());
        let cover = self.export.section.is_none() && self.export.save.cover;
        self.draw_places(ui.ctx());
        let shot = self.shot(ui.ctx(), canvas, self.export.at);
        if let Some(error) = shot.and_then(|shot| shot.error.as_ref()) {
            let words = missing.unwrap_or("This moment could not be drawn".into());
            no_picture(ui, rect, &words).on_hover_text(error);
        } else if let Some(texture) = shot.and_then(|shot| shot.texture.as_ref()) {
            let picture = paint_texture(ui, rect, texture);
            if guide {
                preview::draw_safe_area(ui, picture, canvas);
            }
            if cover {
                kit::badge_on(ui, picture.left_bottom() + egui::vec2(8.0, -8.0), "Cover");
            }
        } else {
            ui.put(rect, theme::busy);
        }
    }

    /// Looks at other moments without moving the timeline. A double-click goes back to it.
    fn scrub_ui(&mut self, ui: &mut egui::Ui) {
        let Some(doc) = &self.document else { return };
        let end = doc.project.duration();
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let guide = kit::icon_button(Icon::FRAME_CORNERS, "Safe area")
                .keys(keys(ui.ctx(), Command::SafeArea));
            self.safe_guide ^= ui.add(guide.on(self.safe_guide)).clicked();
            kit::clock(
                ui,
                &crate::timeline::fine_clock(self.export.at),
                theme::TEXT,
            );
            let unit = Unit::new(1.0, 2, " s");
            let room = ui.available_width();
            let moment = kit::slider(ui, &mut self.export.at, 0.0..=end, unit, room);
            if moment.double_clicked() {
                self.export.at = self.playhead;
            }
            moment.accessible_name("Moment");
            self.export.at = playback::paused_frame_time(&doc.project, self.export.at);
        });
    }

    /// Starts rendering on a worker thread, which then checks the file it wrote. Errs with the
    /// reason, for the dialog, when the form cannot export.
    pub(super) fn start_export(&mut self, ctx: &egui::Context) -> Result<(), String> {
        if self.export.section.is_some() {
            self.reload_external(false)
                .map_err(|e| format!("Could not check the edit: {e:#}"))?;
        }
        let Some(doc) = &self.document else {
            return Ok(());
        };
        let range = self
            .export
            .section
            .map(|section| section.range(doc.revision))
            .transpose()
            .map_err(str::to_owned)?;
        // A part is a test: only ever a video, under a name that says so.
        let video = range.is_some() || self.export.save.video;
        let sound = !video && self.export.save.sound;
        if (video || sound)
            && let Some(name) = self.missing_media().first()
        {
            return Err(format!("{name} is missing. Find it first."));
        }
        if sound || video && self.export.level.quality() == Quality::Final {
            veecut_engine::footage::check_final(&doc.project)
                .map_err(|error| format!("{error:#}"))?;
        }
        let (out, beside) = if range.is_some() {
            let slug = filename(doc.dir());
            let next = self.workspace.next_draft_path(&slug);
            let next = next.map_err(|error| format!("{error:#}"))?;
            let mut stem = next.file_stem().expect("numbered draft").to_owned();
            stem.push("-section.mp4");
            let path = next.with_file_name(stem);
            if path == self.export.path() {
                return Err(
                    "Choose a different name for the full video before exporting this part.".into(),
                );
            }
            (path, Vec::new())
        } else {
            let name = self.export.name.trim();
            if name.is_empty() {
                return Err("Type a name for the video first.".into());
            }
            if let Some(sign) = name.chars().find(|sign| "/\\:".contains(*sign)) {
                return Err(format!("A file name cannot have {sign} in it."));
            }
            (self.export.path(), self.export.beside(&doc.project))
        };
        let mut taken = video.then_some(&out).into_iter().chain(&beside);
        if let Some(taken) = taken.find(|file| file.exists()) {
            return Err(format!(
                "{} is already there. Choose another name to keep both.",
                filename(taken)
            ));
        }
        if !video && beside.is_empty() {
            return Err("Choose what to save first.".into());
        }
        let canvas = self.export.output_canvas(&doc.project.canvas);
        let size = [canvas.width, canvas.height];
        let project = match self.export.fitted(size, doc.revision) {
            Some(Ok(project)) => Arc::clone(project),
            // Not worked out yet: the worker does that first.
            _ => Arc::new(doc.project.clone()),
        };
        let (ws, file) = (self.workspace.clone(), doc.path.clone());
        let dir = doc.dir().to_owned();
        let mut opts = RenderOptions::for_canvas(&canvas, self.export.level.quality());
        [opts.width, opts.height] = self.export.level.size(&canvas);
        opts.replace_existing = false;
        opts.range = range;
        let at = playback::paused_frame_time(&doc.project, self.export.at);
        let (tx, rx) = mpsc::channel();
        let (check_tx, check_rx) = mpsc::channel();
        self.export.exported = doc.revision;
        self.export.started(rx, check_rx, range);
        let cancel = Arc::clone(&self.export.cancel);
        let progress = Arc::clone(&self.export.progress);
        let ctx = ctx.clone();
        thread::spawn(move || {
            let say = |stage, part| {
                if let Ok(mut state) = progress.lock() {
                    (state.stage, state.part) = (stage, part);
                }
            };
            let show = |picture| {
                if let Ok(mut state) = progress.lock() {
                    state.picture = Some(picture);
                }
            };
            let mut loudness = None;
            let unread = veecut_engine::hide::warning(&project);
            let work = || -> Result<Saved> {
                let mut saved = Saved::default();
                let project = if size == [project.canvas.width, project.canvas.height] {
                    project
                } else {
                    say("Fitting the picture", 0.0);
                    let stop = Arc::clone(&cancel).into();
                    Arc::new(fitted(&ws, &file, &project, size, &stop)?)
                };
                if video {
                    // The window reads this ten times a second; a redraw for every encoded frame
                    // would take that time from the export.
                    let mut tick = |update: &render::Progress| {
                        let stage = match update.stage {
                            "video" => "Making the picture",
                            "audio" => "Finishing the sound",
                            _ => "Saving",
                        };
                        let part = if update.total > 0.0 {
                            (update.done / update.total).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        say(stage, part);
                        !cancel.load(Ordering::Relaxed)
                    };
                    let mut look = |frame: &tiny_skia::Pixmap| {
                        if let Some(frame) = smaller(frame) {
                            show(pixmap_image(&frame));
                        }
                    };
                    let report =
                        render::export_shown(&project, &dir, &out, &opts, &mut tick, &mut look)?;
                    loudness = report.loudness;
                    saved.video = Some(report.path);
                }
                let mut problems = Vec::new();
                for file in beside {
                    let ending = file.extension().and_then(|end| end.to_str());
                    let written = if SOUND_FILES.iter().any(|(end, _)| Some(*end) == ending) {
                        save_sound(&project, &dir, &file, &mut |update| {
                            let part = update.done / update.total.max(f64::MIN_POSITIVE);
                            say("Making the sound", part.clamp(0.0, 1.0));
                            !cancel.load(Ordering::Relaxed)
                        })
                    } else {
                        say("Saving", 0.0);
                        save_beside(&project, &dir, at, &file)
                    };
                    match written {
                        Ok(()) => saved.beside.push(file),
                        Err(error) => problems.push(format!(
                            "{} could not be saved: {error:#}.",
                            filename(&file)
                        )),
                    }
                }
                if !problems.is_empty() {
                    let problems = problems.join(" ");
                    let some = saved.video.is_some() || !saved.beside.is_empty();
                    anyhow::ensure!(some, "{problems}");
                    saved.problem = Some(problems);
                }
                Ok(saved)
            };
            let result = work().map_err(|error| format!("{error:#}"));
            let video = result.as_ref().ok().and_then(|saved| saved.video.clone());
            let _ = tx.send(result);
            ctx.request_repaint();
            if let Some(video) = video {
                // A frame of the finished file itself. Without it the last one stays.
                let at = at - range.map_or(0.0, |(from, _)| from);
                if let Ok(frame) = files::frame_rgba(&video, at.max(0.0), SHOT_EDGE) {
                    let size = [frame.width() as usize, frame.height() as usize];
                    show(egui::ColorImage::from_rgba_unmultiplied(size, &frame));
                }
                // Export measured the sound already; the check decodes only the picture.
                let mut checked = qa::check_with(&video, loudness);
                if let Ok(report) = &mut checked {
                    report.problems.extend(unread);
                }
                let _ = check_tx.send(checked.map_err(|error| format!("{error:#}")));
                ctx.request_repaint();
            }
        });
        Ok(())
    }

    /// Collects the export worker's result, then its check of the file.
    pub(super) fn poll_export(&mut self) {
        let result = self.export.rx.as_ref().and_then(|rx| match rx.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Empty) => None,
            // The worker died without an answer, so it never comes.
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(
                "The export stopped unexpectedly. Your project is safe. Try again, and if it happens again, Help has a way to report it.".into(),
            )),
        });
        if let Some(result) = result {
            self.export_ended(result);
        }
        if let Some(Check::Running(rx)) = &self.export.check {
            match rx.try_recv() {
                Ok(checked) => self.export.check = Some(Check::Done(checked)),
                // The render failed, so no check comes.
                Err(mpsc::TryRecvError::Disconnected) => self.export.check = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
    }

    fn export_ended(&mut self, result: Result<Saved, String>) {
        let current = self
            .document
            .as_ref()
            .is_some_and(|doc| self.export.belongs_to(doc));
        if !current {
            self.export.open = false;
        }
        let stopped = self.export.cancel.load(Ordering::Relaxed);
        self.export.finished(result);
        if let Some(Ok(video)) = &self.export.result
            && self.export.test_range.is_none()
            && let Some(dir) = self.export.project.parent()
        {
            // Without the note it is only missing from the earlier exports.
            let _ = self.workspace.note_export(dir, video);
        }
        match &self.export.result {
            Some(Err(_)) if stopped => {
                self.post_status(StatusKind::Status, "Export stopped.");
                return;
            }
            // An open window shows the error itself.
            Some(Err(error)) => {
                if !self.export.open {
                    self.notice(format!("Export failed: {error}"));
                }
                return;
            }
            Some(Ok(path)) if !current => {
                let words = format!("Previous project exported to {}", path.display());
                self.post_status(StatusKind::Success, words);
                return;
            }
            _ => {}
        }
        if !self.export.open {
            self.post_exported();
        }
        let video = self.export.result.as_ref().and_then(|it| it.as_ref().ok());
        if let Some(video) = video {
            self.export.bytes = std::fs::metadata(video).map_or(0, |file| file.len());
        }
        if video.is_some()
            && self.export.test_range.is_none()
            && let Some(doc) = &self.document
        {
            let output = self.export.output_canvas(&doc.project.canvas);
            let expected = self.export.expected_bytes(&output, doc.project.duration());
            if let Some(expected) = expected.filter(|expected| *expected > 0.0) {
                self.export.weight = self.export.bytes as f64 / expected;
            }
        }
        // The form is ready for another export under a name not yet taken.
        if !self.export.custom_path || self.export.path().exists() {
            self.suggest_next_export();
        }
    }
}

/// What a row of the checks, or of the menu, asks for.
#[derive(Clone, Debug, PartialEq)]
enum Act {
    Earlier,
    Part,
    HandOff,
    /// These files alone, at once.
    Only(Save),
    /// The list of what is left to check.
    Review,
    /// The same, at the moment this note is about.
    Look(String),
    /// What helps with a note, at once.
    Fix(Fix),
    /// The folder missing files are in.
    Find,
    Allow(String),
}

/// "greer.mp4 is missing"
fn missing_words(missing: &[String]) -> Option<String> {
    match missing {
        [] => None,
        [name] => Some(format!("{name} is missing")),
        more => Some(format!("{} files are missing", more.len())),
    }
}

/// In place of a picture: a sign, and under it why there is none.
fn no_picture(ui: &mut egui::Ui, rect: egui::Rect, words: &str) -> egui::Response {
    let sign = rect.center() - egui::vec2(0.0, 16.0);
    let icon = Icon::WARNING.size(22.0).filled(true);
    icon.paint(ui.painter(), sign, theme::WARN);
    let line = egui::Rect::from_center_size(
        rect.center() + egui::vec2(0.0, 12.0),
        egui::vec2(rect.width() - 24.0, 20.0),
    );
    kit::line(ui, line, words, theme::TEXT, egui::Align::Center);
    let shown = ui.interact(rect, ui.scope_id().with("no picture"), egui::Sense::hover());
    shown.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, words));
    shown
}

/// `name` as a file can be called on every system. Empty when nothing of it is left.
fn file_name_of(name: &str) -> String {
    let sign = |c: char| c.is_control() || "/\\:*?\"<>|".contains(c);
    let clean: String = name
        .chars()
        .map(|c| if sign(c) { ' ' } else { c })
        .collect();
    let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    let short: String = clean.trim_matches('.').chars().take(80).collect();
    short.trim().to_owned()
}

/// What is still open in the edit: its words, and a button with what it does.
fn checks(
    missing: &[String],
    notes: &[String],
    unfinished: usize,
) -> Vec<(String, &'static str, Act)> {
    /// More notes than this are counted. They have a list of their own.
    const MOST: usize = 2;
    let mut rows = Vec::new();
    rows.extend(missing_words(missing).map(|words| (words, "Find", Act::Find)));
    // A picture that is cut off is seen in all of the video, and one press shows it whole.
    let cut_off = |note: &&String| fix::of_line(note) == Some(Fix::ShowWhole);
    let (cut_off, others): (Vec<_>, Vec<_>) = notes.iter().partition(cut_off);
    if let Some(note) = cut_off.first() {
        let whole = Act::Fix(Fix::ShowWhole);
        rows.push(((*note).clone(), "Show all of it", whole));
    }
    if others.len() > MOST {
        let words = format!("{} notes to check", others.len());
        rows.push((words, "Look", Act::Review));
    } else {
        let row = |note: &String| (note.clone(), "Look", Act::Look(note.clone()));
        rows.extend(others.into_iter().map(row));
    }
    if unfinished > 0 {
        let requests = if unfinished == 1 {
            "request"
        } else {
            "requests"
        };
        let words = format!("{unfinished} {requests} did not finish");
        rows.push((words, "Look", Act::Review));
    }
    rows
}

/// Writes the sound of the edit alone, at the loudness it has in the video.
fn save_sound(
    project: &Project,
    dir: &Path,
    file: &Path,
    progress: &mut dyn FnMut(&render::Progress) -> bool,
) -> Result<()> {
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder)?;
    }
    render::export_sound(project, dir, file, None, false, progress)?;
    Ok(())
}

/// Writes the captions or the cover, by what `file` ends in, and never over another file.
fn save_beside(project: &Project, dir: &Path, at: f64, file: &Path) -> Result<()> {
    let bytes = match file.extension().and_then(|end| end.to_str()) {
        Some("srt") => captions::to_srt(project).into_bytes(),
        Some("vtt") => captions::to_vtt(project).into_bytes(),
        _ => cover(project, dir, at)?,
    };
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let mut new = std::fs::File::create_new(file)?;
    let written = new.write_all(&bytes);
    if written.is_err() {
        // Half a file is worth less than none, and it is this export's own.
        let _ = std::fs::remove_file(file);
    }
    Ok(written?)
}

/// The frame at `at` as a JPEG in the video's own size, which every site takes as a cover.
fn cover(project: &Project, dir: &Path, at: f64) -> Result<Vec<u8>> {
    let (width, height) = (project.canvas.width, project.canvas.height);
    let frame = render::render_frame(project, dir, at, width, height)?;
    // The canvas has no holes, so its premultiplied colours are the colours.
    let pixels = frame.data().as_chunks::<4>().0;
    let rgb: Vec<u8> = pixels.iter().flat_map(|&[r, g, b, _]| [r, g, b]).collect();
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 92).encode(
        &rgb,
        width,
        height,
        image::ExtendedColorType::Rgb8,
    )?;
    Ok(jpeg)
}

/// `frame` no larger than the window shows it.
fn smaller(frame: &tiny_skia::Pixmap) -> Option<tiny_skia::Pixmap> {
    let long = frame.width().max(frame.height());
    let scale = (SHOT_EDGE as f32 / long as f32).min(1.0);
    let side = |side: u32| ((side as f32 * scale).round() as u32).max(1);
    let mut small = tiny_skia::Pixmap::new(side(frame.width()), side(frame.height()))?;
    let paint = tiny_skia::PixmapPaint {
        quality: tiny_skia::FilterQuality::Bilinear,
        ..Default::default()
    };
    let shrink = tiny_skia::Transform::from_scale(scale, scale);
    small.draw_pixmap(0, 0, frame.as_ref(), &paint, shrink, None);
    Some(small)
}

/// "850 KB", "12.4 MB" or "1.2 GB".
pub(super) fn size_text(bytes: u64) -> String {
    match bytes as f64 {
        size if size >= 1e9 => format!("{:.1} GB", size / 1e9),
        size if size >= 1e6 => format!("{:.1} MB", size / 1e6),
        _ => format!("{} KB", bytes.div_ceil(1000)),
    }
}

/// A size nobody knows exactly, to two digits: "45 MB".
fn rounded(bytes: f64) -> String {
    let step = 10_f64.powf(bytes.max(1.0).log10().floor() - 1.0);
    let bytes = (bytes / step).round() * step;
    if bytes >= 1e9 {
        format!("{:.1} GB", bytes / 1e9)
    } else {
        format!("{:.0} MB", (bytes / 1e6).max(1.0))
    }
}

/// An error in full, wrapped and selectable, with a way to copy it.
fn error_ui(ui: &mut egui::Ui, error: &str) {
    kit::finding(ui, Tone::Bad, &toasts::plain(error), |ui| {
        if ui.add(kit::icon_button(Icon::COPY, "Copy")).clicked() {
            ui.ctx().copy_text(error.to_owned());
        }
    });
}

pub(crate) fn reveal(path: &Path) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        let status = std::process::Command::new("open")
            .arg("-R")
            .arg(path)
            .status()?;
        anyhow::ensure!(status.success(), "Finder could not reveal the video");
    }
    #[cfg(not(target_os = "macos"))]
    {
        open::that(path.parent().unwrap_or(Path::new(".")))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn canvas(width: u32, height: u32) -> Canvas {
        Canvas::new(width, height)
    }

    #[test]
    fn the_checks_name_what_is_open_and_lead_to_it() {
        assert!(checks(&[], &[], 0).is_empty());
        let gone = |name: &str| name.to_owned();
        let note = "The face fills the picture, so the text covers part of it.";
        let off = "A lot of the picture is cut off now. Say “without cropping” to show all of it.";
        let rows = checks(&[gone("greer.mp4")], &[gone(note), gone(off)], 2);
        let words: Vec<_> = rows
            .iter()
            .map(|(words, _, act)| (&words[..], act))
            .collect();
        assert_eq!(
            words,
            [
                ("greer.mp4 is missing", &Act::Find),
                (off, &Act::Fix(Fix::ShowWhole)),
                (note, &Act::Look(note.into())),
                ("2 requests did not finish", &Act::Review),
            ]
        );
        let rows = checks(
            &[gone("a"), gone("b")],
            &["one", "two", "three"].map(gone),
            0,
        );
        assert_eq!(rows[0].0, "2 files are missing");
        assert_eq!(rows[1].0, "3 notes to check");
    }

    #[test]
    fn a_size_of_its_own_gets_a_card_and_a_common_one_is_not_there_twice() {
        let names = |canvas: Canvas| -> Vec<&str> {
            places(&canvas).into_iter().map(|(name, _)| name).collect()
        };
        assert_eq!(
            names(Canvas::landscape()),
            ["TikTok and Reels", "YouTube", "Feed", "Square"]
        );
        let own = places(&canvas(720, 1280));
        assert_eq!((own.len(), own[0]), (5, ("Same as project", [720, 1280])));
    }

    #[test]
    fn sharp_4k_grows_every_shape_to_even_sides_and_never_shrinks_one() {
        for (from, to) in [
            (Canvas::vertical(), [2160, 3840]),
            (Canvas::landscape(), [3840, 2160]),
            (Canvas::portrait(), [2160, 2700]),
            (Canvas::square(), [2160, 2160]),
            (canvas(854, 480), [3840, 2158]),
            (canvas(3840, 2160), [3840, 2160]),
            (canvas(4096, 2304), [4096, 2304]),
        ] {
            assert_eq!(Level::Uhd.size(&from), to);
            assert_eq!(Level::Best.size(&from), [from.width, from.height]);
        }
    }

    #[test]
    fn a_guess_is_said_in_two_digits_and_a_size_as_it_is() {
        assert_eq!(rounded(123_456_789.0), "120 MB");
        assert_eq!(rounded(45_400_000.0), "45 MB");
        assert_eq!(rounded(1_260_000_000.0), "1.3 GB");
        assert_eq!(rounded(90_000.0), "1 MB");
        assert_eq!(size_text(12_340_000), "12.3 MB");
        assert_eq!(size_text(400), "1 KB");
    }

    #[test]
    fn output_shape_reflows_graphics_but_keeps_timing_background_and_the_original() {
        let folder = tempfile::tempdir().unwrap();
        let ws = Workspace::init(folder.path()).unwrap();
        let file = folder.path().join("projects/a").join(PROJECT_FILE);
        let snapshot = |export: &Export, source: &Project| {
            let canvas = export.output_canvas(&source.canvas);
            let size = [canvas.width, canvas.height];
            fitted(&ws, &file, source, size, &Stop::default()).unwrap()
        };
        let mut custom = canvas(2160, 3840);
        custom.fps = 23.976;
        custom.background = Color::rgb(20, 30, 40);
        let source = Project::new("Custom", VideoKind::default(), custom.clone());
        let mut export = Export::default();
        for (_, dest) in PLACES {
            let dest = dest();
            export.preset = Some([dest.width, dest.height]);
            let output = snapshot(&export, &source);
            assert_eq!(
                (output.canvas.width, output.canvas.height),
                (dest.width, dest.height)
            );
            assert_eq!(output.canvas.background, custom.background);
            assert_eq!(output.canvas.fps, custom.fps);
            assert_eq!(source.canvas, custom);
        }
        export.reopen(
            Path::new("/w/projects/a/project.json"),
            0,
            2.4,
            Path::new("/w/outbox/a.mp4"),
        );
        assert_eq!(snapshot(&export, &source), source);
    }

    fn ended(export: &mut Export, video: &str) {
        export.started(mpsc::channel().1, mpsc::channel().1, None);
        export.finished(Ok(Saved {
            video: Some(video.into()),
            ..Saved::default()
        }));
    }

    #[test]
    fn the_last_video_shows_until_the_edit_changes_and_is_kept_until_the_next_one() {
        let project = Path::new("/w/projects/a/project.json");
        let mut export = Export::default();
        export.reopen(project, 7, 0.0, Path::new("/w/outbox/a-v1.mp4"));
        assert!(!export.receipt);
        export.exported = 7;
        ended(&mut export, "/w/outbox/a-v1.mp4");
        assert!(export.receipt);

        let next = Path::new("/w/outbox/a-v2.mp4");
        export.reopen(project, 7, 1.0, next);
        assert!(export.open && export.receipt, "nothing changed since");
        export.reopen(project, 8, 1.0, next);
        assert!(!export.receipt, "a changed edit is there to be exported");
        assert_eq!(export.result, Some(Ok("/w/outbox/a-v1.mp4".into())));
        assert_eq!(export.path(), next);

        export.started(mpsc::channel().1, mpsc::channel().1, None);
        assert_eq!(export.result, None);
        // Reopened while it runs, the window shows that export as it is.
        export.reopen(project, 9, 2.0, Path::new("/w/outbox/a-v3.mp4"));
        assert!(export.running);
        assert_eq!(export.path(), next);

        ended(&mut export, "/w/outbox/a-v2.mp4");
        let other = Path::new("/w/projects/b/project.json");
        export.reopen(other, 8, 0.0, Path::new("/w/outbox/b-v1.mp4"));
        assert!(!export.receipt);
        assert_eq!(export.result, None);
    }

    #[test]
    fn stopping_goes_back_to_the_form_and_failing_says_why() {
        let mut export = Export::default();
        for (stopped, receipt) in [(true, false), (false, true)] {
            export.started(mpsc::channel().1, mpsc::channel().1, None);
            export.cancel.store(stopped, Ordering::Relaxed);
            export.finished(Err("no room on the disk".into()));
            assert_eq!(export.receipt, receipt);
            assert!(!export.succeeded());
        }
    }

    #[test]
    fn best_quality_is_the_final_encode_and_every_form_starts_on_it() {
        assert_eq!(Level::Best.quality(), Quality::Final);
        assert_eq!(Level::Uhd.quality(), Quality::Final);
        assert_eq!(Level::Draft.quality(), Quality::Draft);
        let mut export = Export::default();
        assert_eq!(export.level, Level::Best);
        export.level = Level::Draft;
        export.save.cover = true;
        export.reopen(
            Path::new("/w/projects/a/project.json"),
            0,
            0.0,
            Path::new("/w/outbox/a-v1.mp4"),
        );
        assert_eq!((export.level, export.save), (Level::Best, Save::VIDEO));
    }

    /// A project with two captions over a plain background: nothing in it needs ffmpeg.
    fn captioned() -> Project {
        let mut project = Project::new("Talk", VideoKind::default(), Canvas::square());
        let track = project.track_of_kind(TrackKind::Captions).unwrap();
        for (id, start, text) in [("cap-1", 0.5, "Hello"), ("cap-2", 2.0, "Q&A")] {
            let word = Word {
                text: text.into(),
                start: 0.0,
                end: 0.8,
                emphasis: false,
            };
            let caption = Caption { words: vec![word] };
            let item = Item::new(id, start, 1.0, ItemBody::Caption(caption));
            project.tracks[track].items.push(item);
        }
        project
    }

    #[test]
    fn captions_and_a_cover_are_written_once_and_never_over_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let project = captioned();
        let save = |name: &str| {
            let file = dir.path().join("new").join(name);
            save_beside(&project, dir.path(), 1.0, &file).map(|()| std::fs::read(&file).unwrap())
        };
        let text = |name| String::from_utf8(save(name).unwrap()).unwrap();
        assert!(text("talk.srt").contains("00:00:00,500 --> 00:00:01,500\nHello"));
        let vtt = text("talk.vtt");
        assert!(vtt.starts_with("WEBVTT\n\n") && vtt.contains("Q&amp;A"));
        let cover = image::load_from_memory(&save("talk.jpg").unwrap()).unwrap();
        assert_eq!((cover.width(), cover.height()), (1080, 1080));
        // The background is black, so what is bright is the caption.
        let cover = cover.to_rgb8();
        assert!(cover.pixels().any(|pixel| pixel.0[0] > 200));

        let taken = dir.path().join("taken.srt");
        std::fs::write(&taken, "mine").unwrap();
        assert!(save_beside(&project, dir.path(), 1.0, &taken).is_err());
        assert_eq!(std::fs::read_to_string(taken).unwrap(), "mine");
    }

    #[cfg(unix)]
    mod window {
        use super::super::super::tests::Rig;
        use super::*;
        use crate::testing;

        /// Clicks what is called `name`, in the window that lies over everything else.
        fn press(rig: &mut Rig, name: &str) {
            for _ in 0..3 {
                rig.frame(vec![]);
            }
            // The window covers buttons that are called the same.
            let layer = rig.ctx.memory(|memory| memory.top_modal_layer());
            let on_top: Vec<egui::Rect> = rig.ctx.viewport(|viewport| {
                let widgets = &viewport.prev_pass.widgets;
                let all = layer.into_iter().flat_map(|it| widgets.get_layer(it));
                all.map(|widget| widget.rect).collect()
            });
            let part = rig
                .parts
                .iter()
                .find(|part| part.name == name && part.focusable && on_top.contains(&part.rect));
            let part = part.or_else(|| testing::find(&rig.parts, name));
            let part = part.unwrap_or_else(|| {
                let names: Vec<_> = rig.parts.iter().map(|part| &part.name).collect();
                panic!("nothing is called {name}: {names:?}")
            });
            assert!(part.enabled, "{name} cannot be pressed");
            let at = part.rect.center();
            rig.pointer(at, Some(true));
            rig.pointer(at, Some(false));
            rig.frame(vec![]);
        }

        fn until(rig: &mut Rig, what: &str, done: impl Fn(&Studio) -> bool) {
            let start = Instant::now();
            while !done(&rig.studio) {
                assert!(start.elapsed() < Duration::from_secs(90), "{what}");
                rig.frame(vec![]);
            }
        }

        fn names(folder: &Path) -> Vec<String> {
            let files = std::fs::read_dir(folder).unwrap();
            let mut names: Vec<_> = files.map(|file| filename(&file.unwrap().path())).collect();
            names.sort();
            names
        }

        /// There is no ffmpeg here, which only the video needs.
        #[test]
        fn captions_and_a_cover_can_be_saved_without_the_video() {
            if !crate::services::isolated(
                module_path!(),
                "captions_and_a_cover_can_be_saved_without_the_video",
            ) {
                return;
            }
            let home = PathBuf::from(std::env::var_os("HOME").unwrap());
            let ws = Workspace::init(&home.join("videos")).unwrap();
            let kind = VideoKind::default();
            let (dir, _) = ws.create_project("Talk", kind, Canvas::square()).unwrap();
            ws.save_project(&dir, &captioned()).unwrap();
            let mut rig = Rig::on(dir.join(PROJECT_FILE));
            // The smallest window at Large text.
            rig.size = egui::vec2(738.0, 492.0);
            // Files are called what the project is called now, as far as a file can be.
            let name = Op::Set {
                path: "/name".into(),
                value: json!("Q&A: day 1/2"),
            };
            assert!(rig.studio.apply(vec![name]));
            rig.studio.open_export();
            press(&mut rig, "Feed");
            assert_eq!(rig.studio.export.preset, Some([1080, 1350]));
            press(&mut rig, "Captions file");
            press(&mut rig, "VTT");
            press(&mut rig, "Captions file");
            press(&mut rig, "More");
            press(&mut rig, "Only the captions");
            until(&mut rig, "the captions", |studio| studio.export.receipt);
            assert_eq!(names(&ws.outbox()), ["Q&A day 1 2.vtt"]);
            // The next one gets a number of its own, and the form is for a video again.
            press(&mut rig, "Export another");
            assert_eq!(rig.studio.export.name, "Q&A day 1 2 2");
            press(&mut rig, "Feed");
            assert_eq!(rig.studio.export.save, Save::VIDEO);
            press(&mut rig, "More");
            press(&mut rig, "Only the cover");
            until(&mut rig, "the cover", |studio| studio.export.receipt);
            let cover = image::open(ws.outbox().join("Q&A day 1 2 2.jpg")).unwrap();
            assert_eq!((cover.width(), cover.height()), (1080, 1350));
            assert!(rig.studio.guide.exported.is_none(), "that was no video");
            press(&mut rig, "Export another");
            for (name, problem) in [("", "Type a name"), ("one/two", "cannot have /")] {
                rig.studio.export.name = name.into();
                let error = rig.studio.start_export(&rig.ctx.clone()).unwrap_err();
                assert!(error.contains(problem), "{error}");
            }
            assert_eq!(names(&ws.outbox()).len(), 2);
        }

        /// The card, the large picture and the file are the edit as asking for the shape makes it.
        #[test]
        fn a_tutorial_is_whole_in_every_shape_and_its_edit_stays() {
            let name = "a_tutorial_is_whole_in_every_shape_and_its_edit_stays";
            if !testing::with_ffmpeg(module_path!(), name, &[]) {
                return;
            }
            let home = PathBuf::from(std::env::var_os("HOME").unwrap());
            let ws = Workspace::init(&home.join("videos")).unwrap();
            let (dir, mut project) = ws
                .create_project("How to", VideoKind::Tutorial, Canvas::landscape())
                .unwrap();
            // Gray, with a red bar down its left side.
            let clip = ws.inbox().join("screen.mp4");
            let screen = "color=gray:s=128x72:d=2,drawbox=w=16:c=red:t=fill";
            let made = std::process::Command::new(veecut_engine::media::ffmpeg().unwrap())
                .args(["-v", "error", "-f", "lavfi", "-i", screen])
                .args(["-pix_fmt", "yuv420p"])
                .arg(&clip)
                .status();
            assert!(made.unwrap().success());
            let role = AssetRole::Source;
            let asset = ws.add_asset(&mut project, &dir, &clip, role).unwrap();
            ops::apply(&mut project, &add_clip(asset, 0.0)).unwrap();
            ws.save_project(&dir, &project).unwrap();
            let mut rig = Rig::on(dir.join(PROJECT_FILE));
            let before = rig.project().clone();
            rig.studio.open_export();
            press(&mut rig, "TikTok and Reels");
            until(&mut rig, "the tall picture", |studio| {
                let shot = studio.export.shot.as_ref();
                shot.is_some_and(|shot| shot.key.0 == [1080, 1920] && shot.texture.is_some())
            });
            let revision = rig.studio.document.as_ref().unwrap().revision;
            let tall = rig.studio.export.fitted([1080, 1920], revision).unwrap();
            let clip = tall.as_ref().unwrap().main().items[0].clip().unwrap();
            assert_eq!(clip.fit, Fit::Contain);
            press(&mut rig, "More");
            press(&mut rig, "Only the cover");
            until(&mut rig, "the cover", |studio| studio.export.receipt);
            let cover = image::open(ws.outbox().join("How to.jpg")).unwrap();
            let cover = cover.to_rgb8();
            assert_eq!(cover.dimensions(), (1080, 1920));
            let [red, green, _] = cover.get_pixel(20, 960).0;
            assert!(
                red > 150 && green < 80,
                "the side is cut off: {red} {green}"
            );
            assert_eq!(*rig.project(), before);
        }

        #[test]
        fn the_sound_alone_is_saved_in_place_of_the_video() {
            let name = "the_sound_alone_is_saved_in_place_of_the_video";
            if !testing::with_ffmpeg(module_path!(), name, &[]) {
                return;
            }
            let home = PathBuf::from(std::env::var_os("HOME").unwrap());
            let ws = Workspace::init(&home.join("videos")).unwrap();
            let kind = VideoKind::default();
            let (dir, mut project) = ws
                .create_project("Podcast", kind, Canvas::square())
                .unwrap();
            let clip = ws.inbox().join("talk.mp4");
            let made = std::process::Command::new(veecut_engine::media::ffmpeg().unwrap())
                .args(["-v", "error", "-f", "lavfi", "-i", "color=s=128x72:d=3"])
                .args(["-f", "lavfi", "-i", "sine=f=220:d=3", "-pix_fmt", "yuv420p"])
                .arg(&clip)
                .status();
            assert!(made.unwrap().success());
            let role = AssetRole::Source;
            let asset = ws.add_asset(&mut project, &dir, &clip, role).unwrap();
            ops::apply(&mut project, &add_clip(asset, 0.0)).unwrap();
            ws.save_project(&dir, &project).unwrap();
            let mut rig = Rig::on(dir.join(PROJECT_FILE));
            rig.studio.open_export();
            press(&mut rig, "Sound");
            let save = rig.studio.export.save;
            assert!(save.sound && !save.video, "one or the other");
            for (kind, ending) in [("MP3", "mp3"), ("WAV", "wav")] {
                press(&mut rig, kind);
                press(&mut rig, "Export");
                until(&mut rig, "the sound", |studio| studio.export.receipt);
                let [file] = &rig.studio.export.beside[..] else {
                    panic!("{:?}", rig.studio.export.beside);
                };
                assert_eq!(file.extension().unwrap(), ending);
                let sound = veecut_engine::media::probe(file).unwrap();
                assert_eq!((sound.kind, sound.has_audio), (AssetKind::Audio, true));
                assert!((sound.duration - 3.0).abs() < 0.1, "{}", sound.duration);
                rig.frame(vec![]);
                assert!(rig.sees("Play"));
                press(&mut rig, "Export another");
            }
            assert_eq!(names(&ws.outbox()), ["Podcast 2.wav", "Podcast.mp3"]);
            assert!(rig.studio.guide.exported.is_none(), "that was no video");
            // With the video there is no second file for its sound.
            press(&mut rig, "Video");
            assert!(!rig.studio.export.save.sound);
        }

        #[test]
        fn a_quiet_video_gets_louder_with_one_press_and_stays_so() {
            let name = "a_quiet_video_gets_louder_with_one_press_and_stays_so";
            if !testing::with_ffmpeg(module_path!(), name, &[]) {
                return;
            }
            let home = PathBuf::from(std::env::var_os("HOME").unwrap());
            let ws = Workspace::init(&home.join("videos")).unwrap();
            let canvas = Canvas::new(128, 72);
            let (dir, mut project) = ws
                .create_project("Hush", VideoKind::default(), canvas)
                .unwrap();
            let clip = ws.inbox().join("talk.mp4");
            let made = std::process::Command::new(veecut_engine::media::ffmpeg().unwrap())
                .args([
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "color=gray:s=128x72:d=3",
                ])
                .args(["-f", "lavfi", "-i", "sine=f=220:d=3", "-pix_fmt", "yuv420p"])
                .arg(&clip)
                .status();
            assert!(made.unwrap().success());
            let role = AssetRole::Source;
            let asset = ws.add_asset(&mut project, &dir, &clip, role).unwrap();
            ops::apply(&mut project, &add_clip(asset, 0.0)).unwrap();
            project.audio.target_lufs = -20.0;
            ws.save_project(&dir, &project).unwrap();
            let mut rig = Rig::on(dir.join(PROJECT_FILE));
            rig.studio.open_export();
            press(&mut rig, "Export");
            let checked = |studio: &Studio| studio.export.outcome().is_some();
            until(&mut rig, "the first video", checked);
            press(&mut rig, "Make it louder");
            until(&mut rig, "the second video", |studio| {
                studio.export.running || checked(studio)
            });
            until(&mut rig, "its check", checked);
            rig.frame(vec![]);
            let (video, report) = rig.studio.export.outcome().unwrap().unwrap();
            assert!((report.integrated_lufs.unwrap() + 14.0).abs() < 1.0);
            assert_eq!(filename(video), "Hush 2.mp4");
            assert!(
                rig.parts
                    .iter()
                    .any(|part| { part.name.ends_with("% louder than before") })
            );
            assert!(!rig.sees("Make it louder"));
            // The next export is as loud, and both are among the earlier ones.
            assert_eq!(rig.project().audio.target_lufs, -14.0);
            let exports = ws.project_exports(&filename(&dir)).unwrap();
            assert_eq!(exports.len(), 2);
        }

        /// Exercise actual egui input and the async renderer, without touching the open project.
        /// `VEECUT_HOME=<dir> VEECUT_PLAY_PROJECT=<copy>/project.json cargo test -p veecut-studio
        /// export::tests::window -- --ignored --test-threads=1`
        fn play() -> (Rig, PathBuf) {
            let path =
                PathBuf::from(std::env::var_os("VEECUT_PLAY_PROJECT").expect("project path"));
            (Rig::on(path.clone()), path)
        }

        #[test]
        #[ignore = "needs VEECUT_PLAY_PROJECT pointing at the edited sample and ffmpeg"]
        fn the_form_stays_as_it_was_while_someone_looks_at_something_else() {
            use egui::Key;
            let (mut rig, path) = play();
            let original = std::fs::read(&path).unwrap();
            rig.studio.seek(1.0);
            rig.studio.open_export();
            press(&mut rig, "YouTube");
            press(&mut rig, "Quick draft");
            press(&mut rig, "File name");
            rig.frame(vec![egui::Event::Text("g".into())]);
            assert!(
                !rig.studio.safe_guide,
                "a letter in a name is not a shortcut"
            );
            // The slider moves the picture and not the timeline.
            press(&mut rig, "Moment");
            assert!(rig.studio.export.at > 2.0);
            assert_eq!(rig.studio.playhead, 1.0);
            let left = |studio: &Studio| {
                let export = &studio.export;
                (export.preset, export.level, export.path(), export.at)
            };
            let form = left(&rig.studio);
            assert_eq!((form.0, form.1), (Some([1920, 1080]), Level::Draft));

            press(&mut rig, "More");
            press(&mut rig, "Only a part");
            rig.studio.export.at = 2.0;
            rig.key(Key::I);
            rig.studio.export.at = 3.0;
            rig.key(Key::O);
            let revision = rig.studio.document.as_ref().unwrap().revision;
            let range = rig.studio.export.section.unwrap().range(revision);
            assert_eq!(range, Ok((2.0, 91.0 / 30.0)));
            rig.key(Key::Escape);
            assert!(rig.studio.export.open && rig.studio.export.section.is_none());
            assert_eq!(left(&rig.studio), form);

            press(&mut rig, "More");
            press(&mut rig, "Earlier exports");
            assert!(rig.studio.export.history.is_some());
            press(&mut rig, "Back");
            assert_eq!(left(&rig.studio), form);

            // What is left to check: there, and back again.
            press(&mut rig, "Look");
            assert!(!rig.studio.export.open && rig.studio.menus.review);
            press(&mut rig, "Back to export");
            assert!(rig.studio.export.open);
            assert_eq!(left(&rig.studio), form);

            // A part asked about takes its range along, and never someone's unfinished words.
            press(&mut rig, "More");
            press(&mut rig, "Only a part");
            rig.studio.services.prompt = "An unfinished request".into();
            press(&mut rig, "Ask");
            assert!(rig.studio.export.open && rig.studio.note_draft.at.is_none());
            rig.studio.services.prompt.clear();
            press(&mut rig, "Ask");
            assert!(!rig.studio.export.open && rig.studio.ask.is_open());
            assert!(rig.studio.note_draft.section.is_some());
            rig.studio.open_export();
            assert_eq!(left(&rig.studio), form);
            assert_eq!(std::fs::read(path).unwrap(), original);
        }

        #[test]
        #[ignore = "needs VEECUT_PLAY_PROJECT pointing at the edited sample and ffmpeg"]
        fn a_video_can_be_stopped_then_saved_with_its_cover_and_without_the_guides() {
            let (mut rig, path) = play();
            let original = std::fs::read(&path).unwrap();
            let outbox = rig.studio.workspace.outbox();
            let before = names(&outbox);
            rig.studio.seek(1.0);
            rig.studio.open_export();
            press(&mut rig, "Square");
            press(&mut rig, "Export");
            until(&mut rig, "a picture", |studio| studio.export.live.is_some());
            assert!(rig.sees("Keep editing"));
            press(&mut rig, "Stop");
            until(&mut rig, "to stop", |studio| !studio.export.running);
            assert_eq!(names(&outbox), before, "nothing is left of it");
            assert!(rig.studio.export.open && !rig.studio.export.receipt);
            assert_eq!(
                rig.studio.export.preset,
                Some([1080, 1080]),
                "the form is as it was"
            );

            press(&mut rig, "Quick draft");
            press(&mut rig, "Cover picture");
            press(&mut rig, "Captions file");
            let mut videos = Vec::new();
            for guide in [true, false] {
                rig.studio.safe_guide = guide;
                press(&mut rig, "Export");
                until(&mut rig, "a checked video", |studio| {
                    studio.export.outcome().is_some()
                });
                let (video, report) = rig.studio.export.outcome().unwrap().unwrap();
                assert_eq!((report.width, report.height), (1080, 1080));
                assert!((report.duration - 17.6).abs() < 0.1);
                let beside = &rig.studio.export.beside;
                assert_eq!(
                    *beside,
                    [video.with_extension("srt"), video.with_extension("jpg")]
                );
                assert!(beside.iter().all(|file| file.is_file()));
                let hashes = std::process::Command::new("ffmpeg")
                    .args(["-v", "error", "-i"])
                    .arg(video)
                    .args(["-map", "0:v:0", "-f", "framemd5", "-"])
                    .output()
                    .unwrap();
                assert!(hashes.status.success() && hashes.stdout.len() > 300);
                videos.push(hashes.stdout);
                rig.frame(vec![]);
                assert!(rig.sees("Play") && rig.sees("Copy"));
                press(&mut rig, "Export another");
            }
            assert_eq!(videos[0], videos[1]);
            assert!(rig.studio.document.as_ref().unwrap().undo.is_empty());
            assert_eq!(std::fs::read(&path).unwrap(), original);

            // Another edit must not inherit this one's result, and gets a name of its own.
            let other = tempfile::tempdir().unwrap();
            let other = Workspace::init(other.path()).unwrap();
            let (next, _) = other
                .create_project("New cut", VideoKind::Vlog, Canvas::square())
                .unwrap();
            rig.studio.guide.watched = true;
            rig.studio.workspace = other;
            rig.studio.open_project(next).unwrap();
            let ctx = rig.ctx.clone();
            rig.studio.poll(&ctx);
            assert!(!rig.studio.guide.watched && rig.studio.guide.exported.is_none());
            assert!(!rig.studio.export.open);
            rig.studio.open_export();
            assert!(!rig.studio.export.receipt && rig.studio.export.result.is_none());
            assert_eq!(rig.studio.export.preset, None);
            // An agent can take the suggested name while someone looks at the earlier ones.
            let taken = rig.studio.export.path();
            std::fs::write(&taken, b"another writer").unwrap();
            rig.studio.open_export_history();
            press(&mut rig, "Back");
            assert!(rig.studio.export.name.ends_with(" 2"));
            assert_eq!(std::fs::read(taken).unwrap(), b"another writer");
        }

        /// Prints how large each file came out and how large it was expected to be.
        #[test]
        #[ignore = "needs VEECUT_PLAY_PROJECT pointing at an edited project and ffmpeg; slow"]
        fn a_wide_video_and_a_tall_one_in_4k_are_what_the_form_said() {
            let (mut rig, _) = play();
            rig.studio.seek(5.0);
            rig.studio.open_export();
            for (place, quality, captions, size) in [
                ("YouTube", "Best 1080p", "SRT", (1920, 1080)),
                ("TikTok and Reels", "Sharp 4K", "VTT", (2160, 3840)),
            ] {
                press(&mut rig, place);
                press(&mut rig, quality);
                let export = &rig.studio.export;
                for (name, on) in [
                    ("Captions file", export.save.captions),
                    ("Cover picture", export.save.cover),
                ] {
                    if !on {
                        press(&mut rig, name);
                    }
                }
                press(&mut rig, captions);
                let project = rig.project();
                let output = rig.studio.export.output_canvas(&project.canvas);
                let expected = rig
                    .studio
                    .export
                    .expected_bytes(&output, project.duration());
                press(&mut rig, "Export");
                let start = Instant::now();
                while rig.studio.export.outcome().is_none() {
                    assert!(start.elapsed() < Duration::from_secs(900));
                    rig.frame(vec![]);
                }
                let (video, _) = rig.studio.export.outcome().unwrap().unwrap();
                let made = files::probe_export(video).unwrap();
                assert_eq!(
                    (made.width, made.height, made.has_audio),
                    (size.0, size.1, true)
                );
                assert!((made.duration - rig.project().duration()).abs() < 0.1);
                println!(
                    "{place}, {quality}: {} in {:.0} s, expected about {}: {}",
                    size_text(rig.studio.export.bytes),
                    start.elapsed().as_secs_f64(),
                    rounded(expected.unwrap()),
                    video.display()
                );
                press(&mut rig, "Export another");
            }
        }

        #[test]
        #[ignore = "needs VEECUT_PLAY_PROJECT pointing at the edited sample and ffmpeg"]
        fn unclear_rights_hold_back_a_final_video_and_not_a_draft() {
            let (mut rig, _) = play();
            let doc = rig.studio.document.as_mut().unwrap();
            let asset = doc.project.main().items[0].clip().unwrap().asset.clone();
            let source = Source {
                url: "https://example.org/sample".into(),
                title: "Moon".into(),
                license: "unknown".into(),
                flag: true,
                ..Source::default()
            };
            let flag = veecut_engine::footage::source_op(&doc.project, &asset, &source).unwrap();
            assert!(doc.apply(&[flag]).unwrap());
            let ctx = rig.ctx.clone();
            rig.studio.open_export();
            assert!(
                rig.studio
                    .start_export(&ctx)
                    .unwrap_err()
                    .contains("rights")
            );
            assert!(rig.studio.open_section());
            assert!(
                rig.studio
                    .start_export(&ctx)
                    .unwrap_err()
                    .contains("rights")
            );
            rig.studio.export.close_section();
            for _ in 0..3 {
                rig.frame(vec![]);
            }
            assert!(!testing::find(&rig.parts, "Export").unwrap().enabled);
            press(&mut rig, "Quick draft");
            rig.frame(vec![]);
            assert!(testing::find(&rig.parts, "Export").unwrap().enabled);
            press(&mut rig, "Best 1080p");
            press(&mut rig, "Allow");
            rig.frame(vec![]);
            assert!(testing::find(&rig.parts, "Export").unwrap().enabled);
            rig.studio.undo(false);
            rig.studio.undo(false);
            assert!(!rig.studio.export.running);
        }
    }
}
