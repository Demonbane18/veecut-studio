use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant, SystemTime},
};

use anyhow::{Context, Result};
use eframe::egui::{self, Key, Modifiers};
use serde_json::json;
use veecut_engine::{
    agent::format_timecode,
    look, media,
    ops::{self, Op},
    project::*,
    recipes::{self, EditReport, EditRequest, ExplainerMotion},
    render::{self, Quality, RenderOptions},
    workspace::Workspace,
};

use crate::{
    StudioOptions,
    capture::{self, Capture},
    inspector,
    playback::{self, Playback},
    services::{Services, style_title},
    theme,
    timeline::Timeline,
};

#[path = "documentary.rs"]
mod documentary;
#[path = "footage_panel.rs"]
mod footage_panel;

// Unpinned review records stay off the timeline and survive ripple cuts.
pub(crate) const AUTO_REVIEW_AT: f64 = -1.0;
pub(crate) const AUTO_REVIEW_PREFIX: &str = "Auto-edit review: ";

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Media,
    Text,
    Captions,
    Styles,
    Audio,
}

#[derive(Clone, Copy, PartialEq)]
enum MediaTab {
    Files,
    Footage,
    Rights,
}

#[derive(Clone, Copy, PartialEq)]
enum RightTab {
    Inspector,
    Agent,
}

struct ProjectCard {
    path: PathBuf,
    name: String,
    kind: Option<VideoKind>,
    duration: f64,
    modified: Option<SystemTime>,
    thumbnail: Thumbnail,
}

enum Thumbnail {
    Pending,
    Loading,
    Ready(egui::TextureHandle),
    Unavailable,
}

#[derive(Clone, Copy)]
enum StatusKind {
    Status,
    Success,
    Warning,
}

impl StatusKind {
    fn color(self) -> egui::Color32 {
        match self {
            Self::Status => theme::TEXT_MUTED,
            Self::Success => theme::OK,
            Self::Warning => theme::WARN,
        }
    }
}

struct Status {
    message: String,
    kind: StatusKind,
    at: Instant,
}

impl Status {
    fn active(&self, now: Instant) -> bool {
        now.duration_since(self.at) < Duration::from_secs(12)
    }
}

#[derive(Default)]
struct Notices {
    status: Option<Status>,
    errors: VecDeque<String>,
}

impl Notices {
    fn error(&mut self, message: String) {
        if !self.errors.contains(&message) {
            self.errors.push_back(message);
        }
    }
}

const AGENT_PROMPT_ID: &str = "agent_top_prompt";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    Play,
    BackSecond,
    ForwardSecond,
    BackFrame,
    ForwardFrame,
    BackFive,
    ForwardFive,
    Start,
    End,
    Split,
    DeleteBefore,
    DeleteAfter,
    Delete,
    Duplicate,
    Snap,
    Copy,
    Paste,
    SelectAll,
    Undo,
    Redo,
    Save,
    Export,
    FocusAgent,
    ZoomIn,
    ZoomOut,
    Fit,
    Shortcuts,
    Escape,
}

const PLAIN: Modifiers = Modifiers::NONE;
const CMD: Modifiers = Modifiers::COMMAND;
const SHIFT: Modifiers = Modifiers::SHIFT;
const SHIFT_CMD: Modifiers = Modifiers { shift: true, ..CMD };
type Binding = (Modifiers, Key);

const SHORTCUTS: &[(&str, Command, &[Binding])] = &[
    (
        "Play or pause",
        Command::Play,
        &[(PLAIN, Key::Space), (PLAIN, Key::K)],
    ),
    ("Back one second", Command::BackSecond, &[(PLAIN, Key::J)]),
    (
        "Forward one second",
        Command::ForwardSecond,
        &[(PLAIN, Key::L)],
    ),
    (
        "Back one frame",
        Command::BackFrame,
        &[(PLAIN, Key::ArrowLeft)],
    ),
    (
        "Forward one frame",
        Command::ForwardFrame,
        &[(PLAIN, Key::ArrowRight)],
    ),
    (
        "Back five seconds",
        Command::BackFive,
        &[(SHIFT, Key::ArrowLeft)],
    ),
    (
        "Forward five seconds",
        Command::ForwardFive,
        &[(SHIFT, Key::ArrowRight)],
    ),
    (
        "Start",
        Command::Start,
        &[(PLAIN, Key::Home), (PLAIN, Key::Enter)],
    ),
    ("End", Command::End, &[(PLAIN, Key::End)]),
    ("Split at the playhead", Command::Split, &[(PLAIN, Key::S)]),
    (
        "Delete before the playhead",
        Command::DeleteBefore,
        &[(PLAIN, Key::Q)],
    ),
    (
        "Delete after the playhead",
        Command::DeleteAfter,
        &[(PLAIN, Key::W)],
    ),
    (
        "Delete selection",
        Command::Delete,
        &[(PLAIN, Key::Delete), (PLAIN, Key::Backspace)],
    ),
    ("Duplicate selection", Command::Duplicate, &[(CMD, Key::D)]),
    ("Toggle snapping", Command::Snap, &[(PLAIN, Key::N)]),
    ("Copy selection", Command::Copy, &[(CMD, Key::C)]),
    ("Paste at the playhead", Command::Paste, &[(CMD, Key::V)]),
    ("Select all items", Command::SelectAll, &[(CMD, Key::A)]),
    ("Undo", Command::Undo, &[(CMD, Key::Z)]),
    ("Redo", Command::Redo, &[(SHIFT_CMD, Key::Z), (CMD, Key::Y)]),
    ("Save now", Command::Save, &[(CMD, Key::S)]),
    ("Export", Command::Export, &[(CMD, Key::E)]),
    (
        "Focus the agent prompt",
        Command::FocusAgent,
        &[(CMD, Key::K)],
    ),
    ("Zoom in", Command::ZoomIn, &[(CMD, Key::Equals)]),
    ("Zoom out", Command::ZoomOut, &[(CMD, Key::Minus)]),
    ("Fit the timeline", Command::Fit, &[(SHIFT, Key::Z)]),
    (
        "Keyboard shortcuts",
        Command::Shortcuts,
        &[(PLAIN, Key::Questionmark), (CMD, Key::Slash)],
    ),
    (
        "Close a dialog or leave the prompt; otherwise clear selection",
        Command::Escape,
        &[(PLAIN, Key::Escape)],
    ),
];

fn command_for_key(mut key: Key, mut modifiers: Modifiers) -> Option<Command> {
    // Layouts report '?' as a character, or Shift plus the physical slash key.
    if (key == Key::Slash || key == Key::Questionmark) && modifiers.matches_exact(SHIFT) {
        key = Key::Questionmark;
        modifiers = PLAIN;
    }
    SHORTCUTS.iter().find_map(|&(_, command, keys)| {
        keys.iter()
            .any(|&(chord, candidate)| candidate == key && modifiers.matches_exact(chord))
            .then_some(command)
    })
}

fn shortcut_key(ctx: &egui::Context, (modifiers, key): Binding) -> String {
    ctx.format_shortcut(&egui::KeyboardShortcut::new(modifiers, key))
}

fn shortcut_keys(ctx: &egui::Context, keys: &[Binding]) -> String {
    let mut text = String::new();
    for &key in keys {
        if !text.is_empty() {
            text.push_str(" / ");
        }
        text.push_str(&shortcut_key(ctx, key));
    }
    text
}

fn shortcut_tip(ctx: &egui::Context, command: Command) -> String {
    let &(label, _, keys) = SHORTCUTS
        .iter()
        .find(|entry| entry.1 == command)
        .expect("every command has a shortcut");
    format!("{label} ({})", shortcut_keys(ctx, keys))
}
const MEDIA_WIDTH: f32 = 260.0;
const MEDIA_EXTENSIONS: &[&str] = &[
    "mp4", "mov", "mkv", "webm", "m4v", "mp3", "wav", "m4a", "aac", "flac", "ogg", "aiff", "png",
    "jpg", "jpeg", "webp",
];

type CardJob = (PathBuf, Option<SystemTime>);
type CardResult = (PathBuf, Option<SystemTime>, Option<tiny_skia::Pixmap>);
type InboxCopy = mpsc::Receiver<Vec<Result<(PathBuf, InboxKind), String>>>;

struct Document {
    project: Project,
    path: PathBuf,
    modified: Option<SystemTime>,
    dirty: Option<Instant>,
    undo: Vec<Project>,
    redo: Vec<Project>,
}
impl Document {
    fn dir(&self) -> &Path {
        self.path.parent().unwrap_or(Path::new("."))
    }

    fn apply(&mut self, changes: &[Op]) -> Result<bool> {
        if changes.is_empty() {
            return Ok(false);
        }
        let before = self.project.clone();
        ops::apply_all(&mut self.project, changes)?;
        if self.project == before {
            return Ok(false);
        }
        // ponytail: 100 in-memory undo steps; older saves remain in the workspace history.
        if self.undo.len() == 100 {
            self.undo.remove(0);
        }
        self.undo.push(before);
        self.redo.clear();
        self.dirty = Some(Instant::now());
        Ok(true)
    }

    fn add_reviews(&mut self, review: &[String]) -> Result<bool> {
        let changes: Vec<_> = review
            .iter()
            .map(|text| Op::AddMarker {
                at: AUTO_REVIEW_AT,
                note: format!("{AUTO_REVIEW_PREFIX}{text}"),
            })
            .collect();
        self.apply(&changes)
    }

    fn undo(&mut self, redo: bool) -> bool {
        let snapshot = if redo {
            self.redo.pop()
        } else {
            self.undo.pop()
        };
        let Some(snapshot) = snapshot else {
            return false;
        };
        let current = std::mem::replace(&mut self.project, snapshot);
        if redo {
            self.undo.push(current);
        } else {
            self.redo.push(current);
        }
        self.dirty = Some(Instant::now());
        true
    }
}

struct Export {
    open: bool,
    canvas: Canvas,
    final_quality: bool,
    path: String,
    running: bool,
    progress: Arc<std::sync::Mutex<(String, f64)>>,
    cancel: Arc<AtomicBool>,
    rx: Option<mpsc::Receiver<Result<PathBuf, String>>>,
    result: Option<Result<PathBuf, String>>,
}
impl Default for Export {
    fn default() -> Self {
        Self {
            open: false,
            canvas: Canvas::vertical(),
            final_quality: false,
            path: String::new(),
            running: false,
            progress: Arc::new(std::sync::Mutex::new((String::new(), 0.0))),
            cancel: Arc::new(AtomicBool::new(false)),
            rx: None,
            result: None,
        }
    }
}

/// A recipe running on a worker thread from the welcome screen.
struct AutoEdit {
    rx: mpsc::Receiver<AutoMessage>,
    last: String,
}

enum AutoMessage {
    Progress(String),
    Done(Result<EditReport, String>),
}

type WaveJob = (u64, String, PathBuf);
type WaveResult = (u64, String, Result<Vec<f32>, String>);

pub(crate) struct Studio {
    workspace: Workspace,
    document: Option<Document>,
    selection: HashSet<String>,
    clipboard: Vec<(String, Item)>,
    tab: Tab,
    media_tab: MediaTab,
    right_tab: RightTab,
    shortcuts_open: bool,
    focus_before_prompt: Option<Option<egui::Id>>,
    timeline: Timeline,
    playhead: f64,
    timecode: String,
    playback: Playback,
    texture: Option<egui::TextureHandle>,
    preview_due: Option<Instant>,
    preview_size: [u32; 2],
    last_poll: Instant,
    notices: Notices,
    last_reload_error: Option<String>,
    autosave_failed: bool,
    services: Services,
    export: Export,
    waveforms: HashMap<String, Vec<f32>>,
    wave_pending: HashSet<String>,
    wave_tx: mpsc::Sender<WaveJob>,
    wave_rx: mpsc::Receiver<WaveResult>,
    epoch: u64,
    projects: Vec<ProjectCard>,
    card_tx: mpsc::Sender<CardJob>,
    card_rx: mpsc::Receiver<CardResult>,
    inbox: Vec<PathBuf>,
    inbox_copy: Option<InboxCopy>,
    new_name: String,
    new_kind: VideoKind,
    new_canvas: Canvas,
    new_source: Option<PathBuf>,
    new_find: bool,
    new_broll: Vec<PathBuf>,
    new_music: Option<PathBuf>,
    new_motion: Option<ExplainerMotion>,
    new_skill: Option<String>,
    footage: footage_panel::FootagePanel,
    doc_work: Option<documentary::Work>,
    cutout: documentary::Cutout,
    source_reasons: HashMap<String, String>,
    close_error: Option<String>,
    capture: Option<Capture>,
    auto: Option<AutoEdit>,
}

impl Studio {
    pub fn new(opts: StudioOptions) -> Result<Self> {
        let workspace =
            Workspace::open(&opts.workspace).or_else(|_| Workspace::init(&opts.workspace))?;
        let services = Services::new(&workspace.root);
        let (wave_tx, wave_jobs) = mpsc::channel::<WaveJob>();
        let (wave_results, wave_rx) = mpsc::channel();
        thread::spawn(move || {
            while let Ok((epoch, id, path)) = wave_jobs.recv() {
                let result = media::pcm_mono(&path, 8_000, None)
                    .map(|pcm| {
                        pcm.chunks(80)
                            .map(|chunk| {
                                chunk
                                    .iter()
                                    .fold(0.0_f32, |peak, sample| peak.max(sample.abs()))
                            })
                            .collect()
                    })
                    .map_err(|error| format!("waveform for {}: {error:#}", path.display()));
                if wave_results.send((epoch, id, result)).is_err() {
                    break;
                }
            }
        });
        let projects = if opts.project.is_none() {
            project_cards(&workspace)?
        } else {
            Vec::new()
        };
        let (card_tx, card_jobs) = mpsc::channel::<CardJob>();
        let (card_results, card_rx) = mpsc::channel();
        thread::spawn(move || {
            while let Ok((path, modified)) = card_jobs.recv() {
                let thumbnail = (|| {
                    let project = Project::load(&path.join(PROJECT_FILE)).ok()?;
                    project.validate().ok()?;
                    let [width, height] = playback::preview_size(&project.canvas, 240);
                    render::render_frame(&project, &path, project.duration() / 3.0, width, height)
                        .ok()
                })();
                if card_results.send((path, modified, thumbnail)).is_err() {
                    break;
                }
            }
        });
        let inbox = inbox_files(&workspace);
        let mut studio = Self {
            workspace,
            document: None,
            selection: HashSet::new(),
            clipboard: Vec::new(),
            tab: Tab::Media,
            media_tab: MediaTab::Files,
            right_tab: RightTab::Inspector,
            shortcuts_open: false,
            focus_before_prompt: None,
            timeline: Timeline::default(),
            playhead: 0.0,
            timecode: String::new(),
            playback: Playback::new(),
            texture: None,
            preview_due: None,
            preview_size: [270, 480],
            last_poll: Instant::now(),
            notices: Notices::default(),
            last_reload_error: None,
            autosave_failed: false,
            services,
            export: Export::default(),
            waveforms: HashMap::new(),
            wave_pending: HashSet::new(),
            wave_tx,
            wave_rx,
            epoch: 0,
            projects,
            card_tx,
            card_rx,
            inbox,
            inbox_copy: None,
            new_name: "My edit".into(),
            new_kind: VideoKind::default(),
            new_canvas: Canvas::vertical(),
            new_source: None,
            new_find: false,
            new_broll: Vec::new(),
            new_music: None,
            new_motion: None,
            new_skill: None,
            footage: footage_panel::FootagePanel::default(),
            doc_work: None,
            cutout: documentary::Cutout::default(),
            source_reasons: HashMap::new(),
            close_error: None,
            capture: None,
            auto: None,
        };
        if let Some(path) = opts.project {
            let path = if path.is_absolute() || path.exists() {
                path
            } else {
                studio.workspace.root.join(path)
            };
            studio.open_project(path)?;
        }
        studio.capture =
            Capture::from_env(studio.document.as_ref().map(|doc| doc.project.duration()))?;
        if studio.capture.is_some() {
            if let Ok(kind) = std::env::var("VEECUT_STUDIO_NEW_KIND") {
                anyhow::ensure!(
                    studio.document.is_none(),
                    "VEECUT_STUDIO_NEW_KIND needs Studio without a project"
                );
                studio.new_kind = VideoKind::from_slug(&kind)
                    .context("VEECUT_STUDIO_NEW_KIND must be a video kind such as explainer")?;
            }
            match std::env::var("VEECUT_STUDIO_TAB").as_deref() {
                Ok("footage") => studio.media_tab = MediaTab::Footage,
                Ok("sources") => studio.media_tab = MediaTab::Rights,
                Ok("text") => studio.tab = Tab::Text,
                Ok("captions") => studio.tab = Tab::Captions,
                Ok("styles" | "skills") => studio.tab = Tab::Styles,
                Ok("audio" | "look") => studio.tab = Tab::Audio,
                Ok("agent") => studio.right_tab = RightTab::Agent,
                _ => {}
            }
            if let Ok(item) = std::env::var("VEECUT_STUDIO_SELECT") {
                studio.selection.insert(item);
            }
            if let Ok(at) = std::env::var("VEECUT_STUDIO_AT") {
                let at: f64 = at.parse().context("VEECUT_STUDIO_AT must be seconds")?;
                anyhow::ensure!(
                    at.is_finite() && at >= 0.0,
                    "VEECUT_STUDIO_AT must be finite and nonnegative"
                );
                studio.seek(at);
            }
            if studio.media_tab == MediaTab::Footage {
                studio
                    .footage
                    .search(std::env::var("VEECUT_STUDIO_QUERY").unwrap_or_else(|_| "moon".into()));
            }
        }
        Ok(studio)
    }

    fn notice(&mut self, message: impl Into<String>) {
        self.notices.error(message.into());
    }

    fn post_status(&mut self, kind: StatusKind, message: impl Into<String>) {
        self.notices.status = Some(Status {
            message: message.into(),
            kind,
            at: Instant::now(),
        });
    }

    fn refresh_projects(&mut self) {
        match project_cards(&self.workspace) {
            Ok(cards) => self.projects = cards,
            Err(error) => self.notice(format!("Could not list projects: {error:#}")),
        }
    }

    fn open_project(&mut self, path: PathBuf) -> Result<()> {
        self.save()?;
        let path = if path.is_dir() {
            path.join(PROJECT_FILE)
        } else {
            path
        };
        let path = path
            .canonicalize()
            .with_context(|| format!("finding project {}", path.display()))?;
        let project = Project::load(&path)?;
        project.validate()?;
        self.playback.stop();
        self.selection.clear();
        self.clipboard.clear();
        self.waveforms.clear();
        self.wave_pending.clear();
        self.epoch += 1;
        self.texture = None;
        self.preview_size = playback::preview_size(&project.canvas, 480);
        let snapping = self.timeline.snapping;
        self.timeline = Timeline::default();
        self.timeline.snapping = snapping;
        self.timeline.fit_zoom();
        self.right_tab = RightTab::Inspector;
        self.autosave_failed = false;
        self.last_reload_error = None;
        self.playhead = 0.0;
        self.document = Some(Document {
            project,
            modified: mtime(&path),
            path,
            dirty: None,
            undo: Vec::new(),
            redo: Vec::new(),
        });
        self.preview_due = Some(Instant::now());
        self.queue_waveforms();
        Ok(())
    }

    fn invalidate_preview(&mut self) {
        self.playback.stop();
        if let Some(doc) = &self.document {
            if !playback::matches_canvas(&doc.project.canvas, self.preview_size.map(|n| n as usize))
            {
                self.texture = None;
                self.preview_size = playback::preview_size(&doc.project.canvas, 480);
            }
        }
        self.preview_due = Some(Instant::now() + Duration::from_millis(100));
    }

    fn queue_waveforms(&mut self) {
        if let Some(doc) = &self.document {
            for asset in &doc.project.assets {
                if (asset.has_audio || asset.kind == AssetKind::Audio)
                    && self.wave_pending.insert(asset.id.clone())
                {
                    let path = if asset.path.is_absolute() {
                        asset.path.clone()
                    } else {
                        doc.dir().join(&asset.path)
                    };
                    let _ = self.wave_tx.send((self.epoch, asset.id.clone(), path));
                }
            }
        }
    }

    fn apply(&mut self, changes: Vec<Op>) {
        let Some(doc) = &mut self.document else {
            return;
        };
        match doc.apply(&changes) {
            Ok(true) => {
                self.selection.retain(|id| doc.project.find(id).is_some());
                self.playhead = self.playhead.min(doc.project.duration());
                self.autosave_failed = false;
                self.invalidate_preview();
                self.queue_waveforms();
            }
            Ok(false) => {}
            Err(error) => self.notice(format!("{error:#}")),
        }
    }

    /// Applies an installed skill's look as ops, so it is one undo step like any other edit.
    fn apply_look(&mut self, name: &str, skill_dir: &Path) {
        let Some(doc) = &self.document else {
            return;
        };
        match look_ops(&self.workspace, &doc.project, doc.dir(), skill_dir) {
            Ok(changes) => self.apply(changes),
            Err(error) => self.notice(format!("Could not apply {name}: {error:#}")),
        }
    }

    /// A look's first suited kind becomes the default kind of a new edit.
    fn suit_kind(&mut self) {
        let kind = self
            .new_skill
            .as_deref()
            .and_then(|name| self.services.look_skills().find(|skill| skill.name == name))
            .and_then(|skill| look::load(&skill.dir).ok())
            .and_then(|pack| pack.kinds.first().copied());
        if let Some(kind) = kind {
            self.new_kind = kind;
        }
    }

    fn undo(&mut self, redo: bool) {
        let Some(doc) = &mut self.document else {
            return;
        };
        if doc.undo(redo) {
            self.selection.retain(|id| doc.project.find(id).is_some());
            self.playhead = self.playhead.min(doc.project.duration());
            self.autosave_failed = false;
            self.invalidate_preview();
        }
    }

    fn save(&mut self) -> Result<()> {
        self.reload_external(false)?;
        if let Some(doc) = &mut self.document {
            if doc.dirty.is_some() {
                self.workspace.save_project(doc.dir(), &doc.project)?;
                doc.modified = mtime(&doc.path);
                doc.dirty = None;
                self.autosave_failed = false;
            }
        }
        Ok(())
    }

    fn reload_external(&mut self, force: bool) -> Result<()> {
        let Some(doc) = &mut self.document else {
            return Ok(());
        };
        let modified = mtime(&doc.path);
        if !force && modified == doc.modified {
            return Ok(());
        }
        let next = Project::load(&doc.path)?;
        next.validate()?;
        doc.modified = modified;
        if next == doc.project {
            return Ok(());
        }
        let unsaved = doc.dirty.is_some();
        let mut message = "Project updated outside Studio.".to_owned();
        if doc.dirty.is_some() {
            let stamp = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)?
                .as_nanos();
            let recovery = doc
                .dir()
                .join(".history")
                .join(format!("studio-unsaved-{stamp}.json"));
            doc.project.save(&recovery)?;
            message = format!(
                "Project updated outside Studio. Your unsaved edit is in {}",
                recovery.display()
            );
        }
        if doc.undo.len() == 100 {
            doc.undo.remove(0);
        }
        doc.undo.push(std::mem::replace(&mut doc.project, next));
        doc.redo.clear();
        doc.dirty = None;
        self.selection.retain(|id| doc.project.find(id).is_some());
        self.playhead = self.playhead.min(doc.project.duration());
        self.invalidate_preview();
        self.queue_waveforms();
        self.post_status(
            if unsaved {
                StatusKind::Warning
            } else {
                StatusKind::Status
            },
            message,
        );
        Ok(())
    }

    fn seek(&mut self, at: f64) {
        if let Some(doc) = &self.document {
            self.playhead = doc
                .project
                .canvas
                .snap(at)
                .clamp(0.0, doc.project.duration());
            self.invalidate_preview();
        }
    }

    fn toggle_play(&mut self, ctx: &egui::Context) {
        if self.playback.playing {
            if let Some(at) = self.playback.position() {
                self.playhead = at;
            }
            self.invalidate_preview();
        } else if let Some(doc) = &self.document {
            if doc.project.duration() <= 0.0 {
                return;
            }
            if self.playhead >= doc.project.duration() {
                self.playhead = 0.0;
            }
            self.preview_due = None;
            self.playback.request(
                &doc.project,
                doc.dir(),
                self.playhead,
                self.preview_size,
                true,
                ctx,
            );
        }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        self.poll_documentary();
        self.poll_inbox_copy();
        let reload = self.services.poll();
        if let Some((message, error)) = self.services.notice.take() {
            if error {
                self.notice(message);
            } else {
                self.post_status(StatusKind::Success, message);
            }
        }
        if reload {
            if let Err(error) = self.reload_external(true) {
                self.notice(format!("{error:#}"));
            }
        }
        while let Ok((epoch, id, result)) = self.wave_rx.try_recv() {
            if epoch == self.epoch {
                match result {
                    Ok(peaks) => {
                        self.waveforms.insert(id, peaks);
                    }
                    Err(error) => self.notice(error),
                }
            }
        }
        while let Ok((path, modified, image)) = self.card_rx.try_recv() {
            if let Some(card) = self
                .projects
                .iter_mut()
                .find(|card| card.path == path && card.modified == modified)
            {
                card.thumbnail = image.map_or(Thumbnail::Unavailable, |image| {
                    Thumbnail::Ready(ctx.load_texture(
                        "project thumbnail",
                        pixmap_image(&image),
                        egui::TextureOptions::LINEAR,
                    ))
                });
            }
        }
        while let Ok(event) = self.playback.events.try_recv() {
            match event {
                playback::Event::Ready(generation, player, from)
                    if generation == self.playback.generation() =>
                {
                    self.playback.player = Some(player);
                    self.playback.from = from;
                }
                playback::Event::End(generation, at)
                    if generation == self.playback.generation() =>
                {
                    self.playhead = at;
                    self.playback.stop();
                }
                playback::Event::Error(generation, error)
                    if generation == self.playback.generation() =>
                {
                    self.playback.stop();
                    self.notice(error);
                }
                _ => {}
            }
        }
        let frame = self
            .playback
            .frame
            .lock()
            .ok()
            .and_then(|mut frame| frame.take());
        if let Some(frame) = frame {
            let size = [
                frame.pixels.width() as usize,
                frame.pixels.height() as usize,
            ];
            if frame.generation == self.playback.generation()
                && self
                    .document
                    .as_ref()
                    .is_some_and(|doc| playback::matches_canvas(&doc.project.canvas, size))
            {
                let image = pixmap_image(&frame.pixels);
                if let Some(texture) = &mut self.texture {
                    texture.set(image, egui::TextureOptions::LINEAR);
                } else {
                    self.texture =
                        Some(ctx.load_texture("preview", image, egui::TextureOptions::LINEAR));
                }
            }
        }
        if let Some(at) = self.playback.position() {
            self.playhead = self
                .document
                .as_ref()
                .map(|doc| at.min(doc.project.duration()))
                .unwrap_or(at);
        }
        if self.last_poll.elapsed() >= Duration::from_millis(500) {
            self.last_poll = Instant::now();
            match self.reload_external(false) {
                Ok(()) => self.last_reload_error = None,
                Err(error) => {
                    let message = format!("Could not reload the project: {error:#}");
                    if self.last_reload_error.as_ref() != Some(&message) {
                        self.last_reload_error = Some(message.clone());
                        self.notice(message);
                    }
                }
            }
        }
        if !self.autosave_failed
            && self
                .document
                .as_ref()
                .and_then(|doc| doc.dirty)
                .is_some_and(|dirty| dirty.elapsed() >= Duration::from_millis(800))
        {
            if let Err(error) = self.save() {
                self.autosave_failed = true;
                self.notice(format!("Could not save the project: {error:#}"));
            }
        }
        if self.preview_due.is_some_and(|due| Instant::now() >= due) {
            self.preview_due = None;
            if let Some(doc) = &self.document {
                self.playback.request(
                    &doc.project,
                    doc.dir(),
                    self.playhead,
                    self.preview_size,
                    false,
                    ctx,
                );
            }
        }
        let auto = self.auto.as_mut().map(|auto| {
            let mut done = None;
            while let Ok(message) = auto.rx.try_recv() {
                match message {
                    AutoMessage::Progress(line) => auto.last = line,
                    AutoMessage::Done(result) => done = Some(result),
                }
            }
            done
        });
        if let Some(Some(result)) = auto {
            self.auto = None;
            self.refresh_projects();
            match result {
                Ok(report) => {
                    let mut error = None;
                    if let Some(dir) = report.projects.first() {
                        let result = self.open_project(dir.clone()).and_then(|_| {
                            if let Some(doc) = &mut self.document {
                                doc.add_reviews(&report.review)?;
                            }
                            self.save()
                        });
                        if let Err(failure) = result {
                            error = Some(format!(
                                "Could not open the draft or save its review notes: {failure:#}"
                            ));
                        }
                    }
                    if let Some(error) = error {
                        self.notice(error);
                    } else if !report.review.is_empty() {
                        self.post_status(
                            StatusKind::Warning,
                            "Draft ready. Check Needs review in the Inspector.",
                        );
                    } else {
                        self.post_status(StatusKind::Success, "Draft ready.");
                    }
                }
                Err(error) => self.notice(format!("Auto-edit failed: {error}")),
            }
        }
        if self.auto.is_some() {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
        if let Some(rx) = &self.export.rx {
            if let Ok(result) = rx.try_recv() {
                self.export.running = false;
                match &result {
                    Ok(_) => self.post_status(StatusKind::Success, "Video exported."),
                    Err(_) if self.export.cancel.load(Ordering::Relaxed) => {
                        self.post_status(StatusKind::Status, "Export cancelled.");
                    }
                    Err(error) => self.notice(format!("Export failed: {error}")),
                }
                self.export.result = Some(result);
                self.export.rx = None;
            }
        }
        ctx.request_repaint_after(Duration::from_millis(if self.playback.playing {
            16
        } else {
            100
        }));
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        if self.document.is_none() {
            return;
        }
        egui::Panel::top("top")
            .frame(panel_frame(ui))
            .show(ui, |ui| {
                let mut back = false;
                let mut send = false;
                let mut export = false;
                ui.horizontal(|ui| {
                    back = ui.button("Projects").clicked();
                    let Some(doc) = &self.document else { return };
                    ui.allocate_ui_with_layout(
                        egui::vec2(134.0, 0.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.add(
                                egui::Label::new(egui::RichText::new(&doc.project.name).strong())
                                    .truncate(),
                            )
                            .on_hover_text(&doc.project.name);
                            let (save, color) = if self.autosave_failed {
                                ("Not saved", theme::BAD)
                            } else if doc.dirty.is_some() {
                                ("Saving...", theme::TEXT_MUTED)
                            } else {
                                ("Saved", theme::OK)
                            };
                            ui.colored_label(color, egui::RichText::new(save).small())
                                .on_hover_ui(|ui| {
                                    ui.label(shortcut_tip(ui.ctx(), Command::Save));
                                });
                            if let Some(style) = &doc.project.style {
                                let label = format!("Style: {}", style_title(&style.name));
                                ui.add(
                                    egui::Label::new(egui::RichText::new(&label).small())
                                        .truncate(),
                                )
                                .on_hover_text(&label);
                            }
                        },
                    );
                    let mut canvas = doc.project.canvas.clone();
                    let can_undo = !doc.undo.is_empty();
                    let can_redo = !doc.redo.is_empty();
                    if canvas_combo(ui, "top_canvas", &mut canvas) {
                        self.apply(vec![Op::Set {
                            path: "/canvas".into(),
                            value: json!(canvas),
                        }]);
                    }
                    if ui
                        .add_enabled(can_undo, egui::Button::new("Undo"))
                        .on_hover_ui(|ui| {
                            ui.label(shortcut_tip(ui.ctx(), Command::Undo));
                        })
                        .on_disabled_hover_text("No changes to undo.")
                        .clicked()
                    {
                        self.apply(inspector::take_draft(ui.ctx()));
                        self.undo(false);
                        // A draft belongs to the edit that preceded this Undo gesture.
                    }
                    if ui
                        .add_enabled(can_redo, egui::Button::new("Redo"))
                        .on_hover_ui(|ui| {
                            ui.label(shortcut_tip(ui.ctx(), Command::Redo));
                        })
                        .on_disabled_hover_text("No changes to redo.")
                        .clicked()
                    {
                        self.apply(inspector::take_draft(ui.ctx()));
                        self.undo(true);
                    }
                    let doc = self.document.as_ref().expect("project is open");
                    // Reserve room for the pill and Export before sizing the only flexible control.
                    send = self.services.agent_composer(
                        ui,
                        (ui.available_width() - 275.0).max(168.0),
                        &doc.project,
                        self.playhead,
                        &self.selection,
                    );
                    ui.allocate_ui_with_layout(
                        egui::vec2(180.0, 24.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                            self.services.agent_pill(ui, self.export.running);
                        },
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        export = ui
                            .add(theme::primary("Export"))
                            .on_hover_ui(|ui| {
                                ui.label(shortcut_tip(ui.ctx(), Command::Export));
                            })
                            .clicked();
                    });
                });
                if send {
                    self.run_agent(ui.ctx());
                }
                if export {
                    self.open_export();
                }
                if back {
                    self.apply(inspector::take_draft(ui.ctx()));
                    match self.save() {
                        Ok(()) => {
                            self.playback.stop();
                            self.document = None;
                            self.preview_due = None;
                            self.texture = None;
                            self.refresh_projects();
                            self.inbox = inbox_files(&self.workspace);
                        }
                        Err(error) => self.notice(format!("Could not save the project: {error:#}")),
                    }
                }
            });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::bottom("status")
            .exact_size(38.0)
            .frame(panel_frame(ui).inner_margin(egui::Margin::symmetric(theme::PANEL_MARGIN, 5)))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let open = ui.button("Shortcuts").on_hover_ui(|ui| {
                        ui.label(shortcut_tip(ui.ctx(), Command::Shortcuts));
                    });
                    if open.clicked() {
                        self.shortcuts_open = true;
                    }
                    ui.separator();
                    if !self.notices.errors.is_empty() {
                        if ui.button("Dismiss error").clicked() {
                            self.notices.errors.pop_front();
                        }
                        if let Some(message) = self.notices.errors.front() {
                            status_label(ui, message, theme::BAD);
                        }
                    } else if let Some(work) = &self.doc_work {
                        ui.spinner();
                        status_label(ui, &work.progress, theme::TEXT_MUTED);
                    } else if self.inbox_copy.is_some() || self.export.running {
                        ui.spinner();
                        ui.label(if self.inbox_copy.is_some() {
                            "Copying files to the inbox..."
                        } else {
                            "Exporting video..."
                        });
                    } else if let Some(status) = self
                        .notices
                        .status
                        .as_ref()
                        .filter(|status| status.active(Instant::now()))
                    {
                        status_label(ui, &status.message, status.kind.color());
                    }
                });
            });
    }

    fn welcome(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default()
            .frame(panel_frame(ui))
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new("Your editing workspace")
                                .text_style(theme::title()),
                        );
                        if ui.button("Manage skills").clicked() {
                            self.services.open_manage_skills();
                        }
                    });
                    ui.separator();
                    if self.projects.is_empty() {
                        self.new_edit_ui(ui);
                        // First run has no empty Projects column.
                        self.open_other_project(ui);
                    } else {
                        ui.columns(2, |columns| {
                            self.projects_ui(&mut columns[0]);
                            self.new_edit_ui(&mut columns[1]);
                        });
                    }
                });
            });
    }

    fn open_other_project(&mut self, ui: &mut egui::Ui) {
        if ui.button("Open a project from another folder...").clicked() {
            if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                if let Err(error) = self.open_project(folder) {
                    self.notice(format!("Could not open the project: {error:#}"));
                }
            }
        }
    }

    fn projects_ui(&mut self, ui: &mut egui::Ui) {
        ui.heading("Projects");
        self.open_other_project(ui);
        let mut open = None;
        let width = ui.available_width().min(340.0);
        let gap = ui.spacing().item_spacing.x;
        let columns = ((ui.available_width() + gap) / (width + gap))
            .floor()
            .max(1.0) as usize;
        let body_width = width - 2.0 * (f32::from(theme::PANEL_MARGIN) + 1.0);
        for row in self.projects.chunks_mut(columns) {
            ui.horizontal(|ui| {
                for card in row {
                    let shown = egui::Frame::new()
                        .fill(theme::BG_RAISED)
                        .stroke(egui::Stroke::new(1.0, theme::LINE_STRONG))
                        .corner_radius(theme::CARD_RADIUS)
                        .inner_margin(egui::Margin::same(theme::PANEL_MARGIN))
                        .show(ui, |ui| {
                            ui.set_width(body_width);
                            ui.horizontal(|ui| {
                                let (rect, _) = ui.allocate_exact_size(
                                    egui::vec2(112.0, 72.0),
                                    egui::Sense::hover(),
                                );
                                ui.painter()
                                    .rect_filled(rect, theme::CARD_RADIUS, theme::BG_APP);
                                match &card.thumbnail {
                                    Thumbnail::Ready(texture) => paint_texture(ui, rect, texture),
                                    state => {
                                        let text = match state {
                                            Thumbnail::Unavailable => "No preview",
                                            _ => "Loading preview...",
                                        };
                                        ui.painter().text(
                                            rect.center(),
                                            egui::Align2::CENTER_CENTER,
                                            text,
                                            egui::TextStyle::Small.resolve(ui.style()),
                                            theme::TEXT_MUTED,
                                        );
                                    }
                                }
                                ui.vertical(|ui| {
                                    if ui
                                        .add(egui::Button::new(&card.name).truncate())
                                        .on_hover_text(&card.name)
                                        .clicked()
                                    {
                                        open = Some(card.path.clone());
                                    }
                                    let facts = if let Some(kind) = card.kind {
                                        egui::RichText::new(format!(
                                            "{}, {}",
                                            kind.label(),
                                            short_duration(card.duration)
                                        ))
                                    } else {
                                        egui::RichText::new("Project details unavailable.")
                                            .color(theme::WARN)
                                    };
                                    let label = facts.text().to_owned();
                                    ui.add(egui::Label::new(facts).truncate())
                                        .on_hover_text(label);
                                    ui.weak(edited_label(
                                        card.modified.and_then(|time| time.elapsed().ok()),
                                    ));
                                });
                            });
                        });
                    if matches!(card.thumbnail, Thumbnail::Pending)
                        && ui.is_rect_visible(shown.response.rect)
                    {
                        card.thumbnail = if self
                            .card_tx
                            .send((card.path.clone(), card.modified))
                            .is_ok()
                        {
                            Thumbnail::Loading
                        } else {
                            Thumbnail::Unavailable
                        };
                    }
                }
            });
        }
        if let Some(path) = open {
            if let Err(error) = self.open_project(path) {
                self.notice(format!("Could not open the project: {error:#}"));
            }
        }
    }

    fn new_edit_ui(&mut self, ui: &mut egui::Ui) {
        ui.label(egui::RichText::new("New edit").text_style(theme::title()));
        ui.heading("1. Choose a recording");
        let narration = self.new_kind == VideoKind::Explainer;
        ui.horizontal_wrapped(|ui| {
            ui.label(if narration { "Narration" } else { "Recording" });
            if ui
                .button(if narration {
                    "Choose narration..."
                } else {
                    "Choose recording..."
                })
                .clicked()
            {
                let mut dialog = rfd::FileDialog::new().add_filter("Video", &MEDIA_EXTENSIONS[..5]);
                if accepts_recording(self.new_kind, InboxKind::Audio) {
                    dialog = dialog.add_filter("Audio or video", &MEDIA_EXTENSIONS[..12]);
                }
                if let Some(path) = dialog.pick_file() {
                    if inbox_kind(&path).is_some_and(|kind| accepts_recording(self.new_kind, kind))
                    {
                        self.new_source = Some(path);
                    } else {
                        self.notice("This kind of video cannot use that recording.");
                    }
                }
            }
            if let Some(path) = &self.new_source {
                ui.label(filename(path))
                    .on_hover_text(path.display().to_string());
            }
        });
        if self.projects.is_empty() {
            let hovering = ui.input(|input| !input.raw.hovered_files.is_empty());
            egui::Frame::new()
                .fill(if hovering {
                    theme::BG_HOVER
                } else {
                    theme::BG_RAISED
                })
                .stroke(egui::Stroke::new(
                    1.0,
                    if hovering {
                        theme::ACCENT
                    } else {
                        theme::LINE_STRONG
                    },
                ))
                .corner_radius(theme::CARD_RADIUS)
                .inner_margin(egui::Margin::same(theme::PANEL_MARGIN))
                .show(ui, |ui| {
                    ui.strong("Drop files here");
                    ui.weak(
                        "VeeCut copies them to your inbox. Your originals stay where they are.",
                    );
                });
        }
        self.inbox_ui(ui);

        ui.heading("2. Choose a kind and style");
        ui.label("Kind of video");
        egui::ComboBox::from_id_salt("new_kind")
            .selected_text(self.new_kind.label())
            .show_ui(ui, |ui| {
                for &kind in VideoKind::ALL.iter() {
                    ui.selectable_value(&mut self.new_kind, kind, kind.label());
                }
            });
        ui.label(recipe_summary(self.new_kind));
        ui.horizontal_wrapped(|ui| {
            ui.label("Shape");
            canvas_combo(ui, "new_canvas", &mut self.new_canvas);
            ui.label("Style");
            let chosen = self.new_skill.clone();
            egui::ComboBox::from_id_salt("new_skill")
                .selected_text(
                    self.new_skill
                        .as_deref()
                        .map_or_else(|| "No style".into(), style_title),
                )
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.new_skill, None, "No style");
                    for skill in self.services.look_skills() {
                        ui.selectable_value(
                            &mut self.new_skill,
                            Some(skill.name.clone()),
                            style_title(&skill.name),
                        );
                    }
                });
            if self.new_skill != chosen {
                self.suit_kind();
            }
        });
        ui.horizontal(|ui| {
            ui.label("Project name");
            ui.text_edit_singleline(&mut self.new_name);
        });
        if self
            .new_source
            .as_deref()
            .and_then(inbox_kind)
            .is_some_and(|kind| !accepts_recording(self.new_kind, kind))
        {
            self.new_source = None;
        }
        if matches!(self.new_kind, VideoKind::Documentary | VideoKind::Explainer) {
            egui::CollapsingHeader::new("More editing options")
                .default_open(!self.new_broll.is_empty())
                .show(ui, |ui| self.recipe_options(ui));
        }

        ui.heading("3. Make the edit");
        let blocked = if self.auto.is_some() {
            Some("Auto-edit is already running.")
        } else if self.inbox_copy.is_some() {
            Some("Wait for the inbox files to finish copying.")
        } else if self.new_source.is_none() {
            Some("Choose a recording first.")
        } else if self.new_name.trim().is_empty() {
            Some("Name your project first.")
        } else {
            None
        };
        ui.horizontal(|ui| {
            if ui
                .add_enabled(blocked.is_none(), theme::primary("Auto-edit"))
                .clicked()
            {
                self.start_auto_edit();
            }
            if ui
                .add_enabled(blocked.is_none(), egui::Button::new("Start empty"))
                .on_hover_text("Open the recording without automatic cuts or captions.")
                .clicked()
            {
                if let Err(error) = self.create_project() {
                    self.notice(format!("Could not start the edit: {error:#}"));
                }
            }
        });
        if let Some(auto) = &self.auto {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(format!("Auto-editing: {}", auto.last));
            });
        } else if let Some(reason) = blocked {
            ui.label(reason);
        } else {
            ui.weak("Auto-edit opens a draft in the editor. Longer recordings take more time.");
        }
    }

    fn inbox_ui(&mut self, ui: &mut egui::Ui) {
        let explainer = self.new_kind == VideoKind::Explainer;
        let pictures = explainer || self.new_kind == VideoKind::Documentary;
        let mut hidden_pictures = 0;
        ui.horizontal(|ui| {
            ui.strong("Inbox");
            if ui.button("Refresh").clicked() {
                self.inbox = inbox_files(&self.workspace);
            }
        });
        if self.inbox.is_empty() {
            ui.weak("No files in your inbox yet.");
            return;
        }
        let mut shown = false;
        egui::ScrollArea::vertical()
            .id_salt("welcome_inbox")
            .max_height(126.0)
            .show(ui, |ui| {
                for path in &self.inbox {
                    let Some(kind) = inbox_kind(path) else {
                        continue;
                    };
                    let recording = accepts_recording(self.new_kind, kind);
                    if !recording && !(pictures && kind == InboxKind::Image) {
                        hidden_pictures += usize::from(kind == InboxKind::Image);
                        continue;
                    }
                    shown = true;
                    ui.horizontal_wrapped(|ui| {
                        ui.label(filename(path));
                        if recording {
                            let selected = self.new_source.as_ref() == Some(path);
                            let label = if selected {
                                "Selected"
                            } else if explainer {
                                "Use as narration"
                            } else {
                                "Use as recording"
                            };
                            if ui
                                .add_enabled(!selected, egui::Button::new(label))
                                .on_disabled_hover_text("This is already your recording.")
                                .clicked()
                            {
                                self.new_source = Some(path.clone());
                            }
                        }
                        if pictures && kind != InboxKind::Audio {
                            let already_added = self.new_broll.contains(path);
                            if ui
                                .add_enabled(
                                    !already_added,
                                    egui::Button::new(if kind == InboxKind::Image {
                                        "Add as picture"
                                    } else {
                                        "Add as footage"
                                    }),
                                )
                                .on_disabled_hover_text("Already in the edit's visuals.")
                                .clicked()
                            {
                                self.new_broll.push(path.clone());
                            }
                        }
                        if explainer && kind == InboxKind::Audio {
                            let selected = self.new_music.as_ref() == Some(path);
                            if ui
                                .add_enabled(!selected, egui::Button::new("Use as music"))
                                .on_disabled_hover_text("This is already your music.")
                                .clicked()
                            {
                                self.new_music = Some(path.clone());
                            }
                        }
                    });
                }
            });
        if !shown {
            ui.weak("No recordings in the inbox for this kind of video.");
        }
        if hidden_pictures > 0 {
            let noun = if hidden_pictures == 1 {
                "picture"
            } else {
                "pictures"
            };
            ui.weak(format!("{hidden_pictures} {noun} not used by this kind"));
        }
    }

    fn recipe_options(&mut self, ui: &mut egui::Ui) {
        let ordered = self.new_kind == VideoKind::Explainer;
        if !ordered {
            ui.checkbox(&mut self.new_find, "Find free footage online");
        }
        ui.label(if ordered {
            "Pictures and footage in playback order"
        } else {
            "Extra footage"
        });
        if ui.button("Choose videos or pictures...").clicked() {
            if let Some(paths) = rfd::FileDialog::new()
                .add_filter(
                    "Videos and pictures",
                    &[
                        "mp4", "mov", "mkv", "webm", "m4v", "png", "jpg", "jpeg", "webp",
                    ],
                )
                .pick_files()
            {
                self.new_broll.extend(paths);
            }
        }
        let mut remove = None;
        let mut reorder = None;
        for (index, path) in self.new_broll.iter().enumerate() {
            ui.horizontal_wrapped(|ui| {
                ui.label(if ordered {
                    format!("{}. {}", index + 1, filename(path))
                } else {
                    filename(path)
                });
                if ordered {
                    if ui
                        .add_enabled(index > 0, egui::Button::new("Up").small())
                        .on_disabled_hover_text("Already first.")
                        .clicked()
                    {
                        reorder = Some((index, index - 1));
                    }
                    if ui
                        .add_enabled(
                            index + 1 < self.new_broll.len(),
                            egui::Button::new("Down").small(),
                        )
                        .on_disabled_hover_text("Already last.")
                        .clicked()
                    {
                        reorder = Some((index, index + 1));
                    }
                }
                if ui.small_button("Remove").clicked() {
                    remove = Some(index);
                }
            });
        }
        if let Some(index) = remove {
            self.new_broll.remove(index);
        } else if let Some((from, to)) = reorder {
            self.new_broll.swap(from, to);
        }
        if ordered {
            ui.label("Music (optional)");
            if ui.button("Choose music...").clicked() {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("Audio", &MEDIA_EXTENSIONS[5..12])
                    .pick_file()
                {
                    self.new_music = Some(path);
                }
            }
            if let Some(path) = &self.new_music {
                if ui
                    .horizontal_wrapped(|ui| {
                        ui.label(filename(path));
                        ui.small_button("Remove music").clicked()
                    })
                    .inner
                {
                    self.new_music = None;
                }
            }
            ui.label("Picture movement");
            egui::ComboBox::from_id_salt("new_motion")
                .selected_text(self.new_motion.map_or("Automatic", |motion| motion.label()))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.new_motion, None, "Automatic");
                    for motion in ExplainerMotion::ALL {
                        ui.selectable_value(&mut self.new_motion, Some(motion), motion.label());
                    }
                });
        }
    }

    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let paths = ctx.input_mut(|input| std::mem::take(&mut input.raw.dropped_files));
        if paths.is_empty() {
            return;
        }
        // egui 0.37 always gives a path; only native absolute ones are files on this computer.
        let paths = paths
            .iter()
            .map(|file| file.path().to_path_buf())
            .filter(|path| path.is_absolute())
            .collect::<Vec<_>>();
        if paths.is_empty() {
            self.notice("Save the files to your computer before dropping them here.");
        } else if self.document.is_some() {
            if let Err(error) = self.import_files(paths) {
                self.notice(format!("Could not import files: {error:#}"));
            }
        } else if self.inbox_copy.is_some() {
            self.post_status(
                StatusKind::Warning,
                "Wait for the current files, then drop the next batch.",
            );
        } else {
            let inbox = self.workspace.inbox();
            let (tx, rx) = mpsc::channel();
            let ctx = ctx.clone();
            thread::spawn(move || {
                let copies = paths
                    .into_iter()
                    .map(|path| {
                        copy_to_inbox(&path, &inbox).map_err(|error| {
                            format!("Could not add {} to the inbox: {error:#}", filename(&path))
                        })
                    })
                    .collect();
                let _ = tx.send(copies);
                ctx.request_repaint();
            });
            self.inbox_copy = Some(rx);
        }
    }

    fn poll_inbox_copy(&mut self) {
        let Some(rx) = &self.inbox_copy else { return };
        let result = match rx.try_recv() {
            Ok(copies) => Ok(copies),
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err("Copying stopped before the files reached the inbox.")
            }
        };
        self.inbox_copy = None;
        self.inbox = inbox_files(&self.workspace);
        match result {
            Ok(copies) => {
                let mut copied = false;
                for copy in copies {
                    match copy {
                        Ok((destination, kind)) => {
                            copied = true;
                            if self.new_source.is_none() && accepts_recording(self.new_kind, kind) {
                                self.new_source = Some(destination);
                            }
                        }
                        Err(error) => self.notice(error),
                    }
                }
                if copied {
                    self.post_status(StatusKind::Success, "Files are in the inbox.");
                }
            }
            Err(message) => self.notice(message),
        }
    }

    fn create_project(&mut self) -> Result<()> {
        let source = self.new_source.as_ref().context("choose a recording")?;
        let (dir, mut project) = self.workspace.create_project(
            self.new_name.trim(),
            self.new_kind,
            self.new_canvas.clone(),
        )?;
        let asset = self
            .workspace
            .add_asset(&mut project, &dir, source, AssetRole::Source)?;
        ops::apply(&mut project, &add_clip(asset, 0.0))?;
        if let Some(name) = &self.new_skill {
            let skill = self
                .services
                .look_skills()
                .find(|skill| &skill.name == name)
                .with_context(|| {
                    format!("the {} style is no longer installed", style_title(name))
                })?;
            look::apply(
                &self.workspace,
                &mut project,
                &dir,
                &skill.dir,
                &look::ApplyInput::default(),
            )?;
        }
        self.workspace.save_project(&dir, &project)?;
        self.open_project(dir)
    }

    /// Runs the recipe for the chosen kind on a worker thread; `poll` opens the result.
    fn start_auto_edit(&mut self) {
        let Some(source) = self.new_source.clone() else {
            return;
        };
        let mut request = EditRequest::new(self.new_kind);
        request.sources = vec![source];
        request.canvas = Some(self.new_canvas.clone());
        request.skill = self.new_skill.clone();
        request.name = Some(self.new_name.trim().to_string());
        if self.new_kind == VideoKind::Documentary {
            request.find = self.new_find;
        }
        if matches!(self.new_kind, VideoKind::Documentary | VideoKind::Explainer) {
            request.broll = self.new_broll.clone();
        }
        if self.new_kind == VideoKind::Explainer {
            request.music = self.new_music.clone();
            request.motion = self.new_motion;
        }
        // The editor previews in place; render from Export when the edit looks right.
        request.render = false;
        let workspace = self.workspace.clone();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let progress_tx = tx.clone();
            let result = recipes::edit(&workspace, &request, &mut |line| {
                let _ = progress_tx.send(AutoMessage::Progress(line.to_string()));
            })
            .map_err(|error| format!("{error:#}"));
            let _ = tx.send(AutoMessage::Done(result));
        });
        self.auto = Some(AutoEdit {
            rx,
            last: "starting".into(),
        });
    }

    fn left_panel(&mut self, ui: &mut egui::Ui) {
        egui::Panel::left("library")
            .exact_size(MEDIA_WIDTH)
            .resizable(false)
            .frame(panel_frame(ui))
            .show(ui, |ui| {
                compact_tabs(
                    ui,
                    &mut self.tab,
                    [
                        (Tab::Media, "Media"),
                        (Tab::Text, "Text"),
                        (Tab::Captions, "Captions"),
                        (Tab::Styles, "Styles"),
                        (Tab::Audio, "Audio"),
                    ],
                );
                ui.separator();
                if self.tab == Tab::Media {
                    let flagged = self.document.as_ref().map_or(0, |doc| {
                        doc.project
                            .sources
                            .values()
                            .filter(|source| source.blocks_final())
                            .count()
                    });
                    let rights = if flagged == 0 {
                        "Rights".into()
                    } else {
                        format!("Rights ({flagged})")
                    };
                    compact_tabs(
                        ui,
                        &mut self.media_tab,
                        [
                            (MediaTab::Files, "Files"),
                            (MediaTab::Footage, "Find footage"),
                            (MediaTab::Rights, rights.as_str()),
                        ],
                    );
                }
                egui::ScrollArea::vertical()
                    .id_salt("library_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| match self.tab {
                        Tab::Media => match self.media_tab {
                            MediaTab::Files => self.media_ui(ui),
                            MediaTab::Footage => {
                                if let Some((id, at_playhead)) =
                                    self.footage.show(ui, self.doc_work.is_none())
                                {
                                    self.fetch_footage(id, at_playhead);
                                }
                            }
                            MediaTab::Rights => {
                                if self.sources_ui(ui) {
                                    self.media_tab = MediaTab::Footage;
                                }
                            }
                        },
                        Tab::Text => {
                            ui.heading("Text presets");
                            ui.label("Pick a preset to add text at the playhead.");
                            ui.horizontal_wrapped(|ui| {
                                for &preset in TextPreset::ALL {
                                    let label = preset.label();
                                    if ui.button(label).clicked() {
                                        self.apply(vec![Op::AddText {
                                            text: format!("Your {} here", label.to_lowercase()),
                                            start: self.playhead,
                                            duration: 3.0,
                                            preset,
                                            position: None,
                                            style: None,
                                            anim_in: None,
                                            anim_out: None,
                                            track: None,
                                        }]);
                                    }
                                }
                            });
                        }
                        Tab::Captions => {
                            if let Some(doc) = &self.document {
                                let changes = inspector::captions(ui, &doc.project, doc.dir());
                                self.apply(changes);
                            }
                        }
                        Tab::Styles => {
                            if let Some(doc) = &self.document {
                                if let Some((name, path)) =
                                    self.services.styles_tab(ui, &doc.project)
                                {
                                    self.apply(inspector::take_draft(ui.ctx()));
                                    self.apply_look(&name, &path);
                                }
                            }
                            egui::CollapsingHeader::new("Adjust")
                                .default_open(false)
                                .show(ui, |ui| {
                                    if let Some(doc) = &self.document {
                                        let changes = inspector::adjust(ui, &doc.project);
                                        self.apply(changes);
                                    }
                                });
                        }
                        Tab::Audio => {
                            if let Some(doc) = &self.document {
                                let changes = inspector::audio(ui, &doc.project);
                                self.apply(changes);
                            }
                        }
                    });
            });
    }

    fn right_panel(&mut self, ui: &mut egui::Ui) {
        egui::Panel::right("inspection")
            .default_size(270.0)
            .size_range(220.0..=420.0)
            .resizable(true)
            .frame(panel_frame(ui))
            .show(ui, |ui| {
                compact_tabs(
                    ui,
                    &mut self.right_tab,
                    [
                        (RightTab::Inspector, "Inspector"),
                        (RightTab::Agent, "Agent"),
                    ],
                );
                ui.separator();
                egui::ScrollArea::vertical()
                    .id_salt("inspection_scroll")
                    .show(ui, |ui| {
                        if let Some(doc) = &self.document {
                            match self.right_tab {
                                RightTab::Inspector => {
                                    let selected = self.selection.iter().next().map(String::as_str);
                                    let changes = inspector::show(
                                        ui,
                                        &doc.project,
                                        selected,
                                        doc.dir(),
                                        self.playhead,
                                    );
                                    self.apply(changes);
                                    self.cutout_ui(ui);
                                }
                                RightTab::Agent => {
                                    if self.services.agent_panel(
                                        ui,
                                        &doc.project,
                                        self.playhead,
                                        &self.selection,
                                        self.export.running,
                                    ) {
                                        self.run_agent(ui.ctx());
                                    }
                                }
                            }
                        }
                    });
            });
    }

    fn media_ui(&mut self, ui: &mut egui::Ui) {
        ui.heading("Files");
        if ui.button("Import files...").clicked() {
            if let Some(paths) = rfd::FileDialog::new()
                .add_filter("Media", MEDIA_EXTENSIONS)
                .pick_files()
            {
                if let Err(error) = self.import_files(paths) {
                    self.notice(format!("Could not import files: {error:#}"));
                }
            }
        }
        if self
            .document
            .as_ref()
            .is_some_and(|doc| doc.project.assets.is_empty())
        {
            ui.label("Nothing here yet. Import files or drag them in.");
        } else {
            ui.weak("Drag a file onto a track, or add it at the playhead.");
        }
        let mut add = None;
        if let Some(doc) = &self.document {
            for asset in &doc.project.assets {
                ui.group(|ui| {
                    ui.dnd_drag_source(
                        egui::Id::unique(("asset", &asset.id)),
                        asset.id.clone(),
                        |ui| {
                            ui.strong(filename(&asset.path));
                        },
                    );
                    ui.weak(asset_details(asset));
                    if ui.button("Add at playhead").clicked() {
                        add = Some(asset.id.clone());
                    }
                });
            }
        }
        if let Some(asset) = add {
            self.apply(vec![add_clip(asset, self.playhead)]);
        }
    }

    fn import_files(&mut self, paths: Vec<PathBuf>) -> Result<()> {
        let Some(doc) = &self.document else {
            return Ok(());
        };
        let mut next = doc.project.clone();
        for path in paths {
            let role = match inbox_kind(&path) {
                Some(InboxKind::Audio) => AssetRole::Music,
                Some(InboxKind::Image) => AssetRole::Image,
                _ => AssetRole::Source,
            };
            self.workspace
                .add_asset(&mut next, doc.dir(), &path, role)?;
        }
        // add_asset also imports a fetched file's `.source.json` licence record into sources.
        self.apply(vec![
            Op::Set {
                path: "/assets".into(),
                value: json!(next.assets),
            },
            Op::Set {
                path: "/sources".into(),
                value: json!(next.sources),
            },
        ]);
        Ok(())
    }

    fn preview(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        egui::CentralPanel::default()
            .frame(panel_frame(ui).fill(theme::BG_APP))
            .show(ui, |ui| {
                let Some(doc) = &self.document else { return };
                let canvas = &doc.project.canvas;
                let fps = canvas.fps;
                let duration = doc.project.duration();
                let available = egui::vec2(
                    ui.available_width(),
                    (ui.available_height() - 34.0).max(1.0),
                );
                let ratio = egui::vec2(canvas.width as f32, canvas.height as f32);
                let size = ratio * (available.x / ratio.x).min(available.y / ratio.y);
                let edge = size.x.max(size.y).clamp(64.0, 640.0) as u32;
                let new_size = playback::preview_size(canvas, edge);
                if self.preview_size != new_size && !self.playback.playing {
                    self.preview_size = new_size;
                    self.preview_due = Some(Instant::now() + Duration::from_millis(120));
                }
                let (rect, _) = ui.allocate_exact_size(available, egui::Sense::hover());
                if let Some(texture) = self
                    .texture
                    .as_ref()
                    .filter(|texture| playback::matches_canvas(canvas, texture.size()))
                {
                    paint_texture(ui, rect, texture);
                } else {
                    let mut placeholder =
                        ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(
                            egui::Layout::centered_and_justified(egui::Direction::TopDown),
                        ));
                    placeholder.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Preparing preview...");
                    });
                }
                ui.horizontal(|ui| {
                    if transport_button(ui, Transport::Start) {
                        self.seek(0.0);
                    }
                    if transport_button(ui, Transport::Back) {
                        self.seek(self.playhead - 1.0 / fps);
                    }
                    if transport_button(ui, Transport::Play(self.playback.playing)) {
                        self.toggle_play(&ctx);
                    }
                    if transport_button(ui, Transport::Forward) {
                        self.seek(self.playhead + 1.0 / fps);
                    }
                    let id = egui::Id::new("preview_timecode");
                    if !ui.memory(|memory| memory.has_focus(id)) {
                        self.timecode = format_timecode(self.playhead, fps);
                    }
                    let response = ui.add(
                        egui::TextEdit::singleline(&mut self.timecode)
                            .id(id)
                            .font(egui::TextStyle::Monospace)
                            .desired_width(110.0),
                    );
                    if response.lost_focus() {
                        match parse_timecode(&self.timecode, fps) {
                            Some(at) => self.seek(at),
                            None => self
                                .post_status(StatusKind::Warning, "Enter a time as HH:MM:SS:FF."),
                        }
                    }
                    ui.monospace(format!("/ {}", format_timecode(duration, fps)));
                    if self.playback.playing && self.playback.player.is_none() {
                        ui.spinner();
                        ui.label("Preparing audio...");
                    }
                });
            });
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        loop {
            let focused = ctx.memory(|memory| memory.focused());
            let typing =
                focused.is_some_and(|id| egui::text_edit::TextEditState::load(ctx, id).is_some());
            let in_dialog = self.shortcuts_open || self.export.open || self.close_error.is_some();
            let open = self.document.is_some();
            let command = ctx.input_mut(|input| {
                let (index, command) =
                    input.events.iter().enumerate().find_map(|(index, event)| {
                        let command = match event {
                            egui::Event::Copy if !typing => Command::Copy,
                            egui::Event::Paste(_) if !typing => Command::Paste,
                            egui::Event::Key {
                                key,
                                modifiers,
                                pressed: true,
                                ..
                            } => {
                                if focused.is_some() && matches!(key, Key::Enter | Key::Space) {
                                    // Let the focused widget handle keyboard activation.
                                    return None;
                                }
                                command_for_key(*key, *modifiers)?
                            }
                            _ => return None,
                        };
                        if in_dialog && command != Command::Escape {
                            return None;
                        }
                        if !open && !matches!(command, Command::Shortcuts | Command::Escape) {
                            return None;
                        }
                        if typing
                            && !matches!(
                                command,
                                Command::Save
                                    | Command::Export
                                    | Command::FocusAgent
                                    | Command::Escape
                            )
                        {
                            return None;
                        }
                        Some((index, command))
                    })?;
                input.events.remove(index);
                if matches!(command, Command::Copy | Command::Paste) {
                    // Some platforms emit a clipboard event and the keystroke together.
                    input.events.retain(|event| match event {
                        egui::Event::Copy => command != Command::Copy,
                        egui::Event::Paste(_) => command != Command::Paste,
                        egui::Event::Key {
                            key,
                            modifiers,
                            pressed: true,
                            ..
                        } => command_for_key(*key, *modifiers) != Some(command),
                        _ => true,
                    });
                }
                Some(command)
            });
            let Some(command) = command else { break };
            let fps = self
                .document
                .as_ref()
                .map_or(30.0, |doc| doc.project.canvas.fps);
            match command {
                Command::Play => self.toggle_play(ctx),
                Command::BackSecond => self.seek(self.playhead - 1.0),
                Command::ForwardSecond => self.seek(self.playhead + 1.0),
                Command::BackFrame => self.seek(self.playhead - 1.0 / fps),
                Command::ForwardFrame => self.seek(self.playhead + 1.0 / fps),
                Command::BackFive => self.seek(self.playhead - 5.0),
                Command::ForwardFive => self.seek(self.playhead + 5.0),
                Command::Start => self.seek(0.0),
                Command::End => {
                    if let Some(doc) = &self.document {
                        self.seek(doc.project.duration());
                    }
                }
                Command::Split => self.split(None),
                Command::DeleteBefore => self.split(Some(true)),
                Command::DeleteAfter => self.split(Some(false)),
                Command::Delete | Command::Duplicate => {
                    let changes = self
                        .selection
                        .iter()
                        .map(|item| {
                            if command == Command::Duplicate {
                                Op::Duplicate { item: item.clone() }
                            } else {
                                Op::Delete { item: item.clone() }
                            }
                        })
                        .collect();
                    self.apply(changes);
                }
                Command::Snap => self.timeline.snapping = !self.timeline.snapping,
                Command::Undo | Command::Redo => {
                    self.apply(inspector::take_draft(ctx));
                    self.undo(command == Command::Redo);
                }
                Command::Copy => self.copy(),
                Command::Paste => self.paste(),
                Command::SelectAll => {
                    if let Some(doc) = &self.document {
                        self.selection = doc
                            .project
                            .tracks
                            .iter()
                            .flat_map(|track| track.items.iter().map(|item| item.id.clone()))
                            .collect();
                        self.right_tab = RightTab::Inspector;
                    }
                }
                Command::Save => {
                    self.apply(inspector::take_draft(ctx));
                    match self.save() {
                        Ok(()) => self.post_status(StatusKind::Success, "Saved"),
                        Err(error) => {
                            self.autosave_failed = true;
                            self.notice(format!("Could not save the project: {error:#}"));
                        }
                    }
                }
                Command::Export => self.open_export(),
                Command::ZoomIn => self.timeline.zoom_in(),
                Command::ZoomOut => self.timeline.zoom_out(),
                Command::Fit => self.timeline.fit_zoom(),
                Command::Shortcuts => self.shortcuts_open = true,
                Command::FocusAgent => {
                    let prompt = egui::Id::new(AGENT_PROMPT_ID);
                    if focused != Some(prompt) {
                        self.focus_before_prompt = Some(focused);
                        ctx.memory_mut(|memory| memory.request_focus(prompt));
                    }
                }
                Command::Escape => {
                    if self.shortcuts_open {
                        self.shortcuts_open = false;
                    } else if self.export.open {
                        self.export.open = false;
                    } else if self.close_error.is_some() {
                        self.close_error = None;
                    } else if focused == Some(egui::Id::new(AGENT_PROMPT_ID))
                        || self.focus_before_prompt.is_some()
                    {
                        ctx.memory_mut(|memory| {
                            memory.surrender_focus(egui::Id::new(AGENT_PROMPT_ID));
                            if let Some(Some(id)) = self.focus_before_prompt.take() {
                                memory.request_focus(id);
                            }
                        });
                    } else if !typing {
                        self.selection.clear();
                    }
                }
            }
        }
    }

    fn shortcut_sheet(&mut self, ctx: &egui::Context) {
        if !self.shortcuts_open {
            return;
        }
        egui::Window::new(egui::RichText::new("Keyboard shortcuts").text_style(theme::title()))
            .open(&mut self.shortcuts_open)
            .collapsible(false)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    egui::Grid::new("shortcut_list")
                        .striped(true)
                        .show(ui, |ui| {
                            for &(label, _, keys) in SHORTCUTS {
                                ui.label(label);
                                ui.monospace(shortcut_keys(ctx, keys));
                                ui.end_row();
                            }
                        });
                });
            });
    }

    fn copy(&mut self) {
        if let Some(doc) = &self.document {
            self.clipboard = doc
                .project
                .tracks
                .iter()
                .flat_map(|track| {
                    track
                        .items
                        .iter()
                        .filter(|item| self.selection.contains(&item.id))
                        .map(|item| (track.id.clone(), item.clone()))
                })
                .collect();
        }
    }

    fn paste(&mut self) {
        let Some(doc) = &self.document else {
            return;
        };
        let mut scratch = doc.project.clone();
        let start = self
            .clipboard
            .iter()
            .map(|(_, item)| item.start)
            .fold(f64::INFINITY, f64::min);
        let mut changes = Vec::new();
        let mut ids = HashSet::new();
        for (track, original) in &self.clipboard {
            let Some(index) = scratch.track_index(track) else {
                continue;
            };
            let mut copy = original.clone();
            copy.id = scratch.new_id("copy");
            copy.start = self.playhead + original.start - start;
            let id = copy.id.clone();
            let insertion = scratch.tracks[index]
                .items
                .iter()
                .position(|item| item.start >= copy.start)
                .unwrap_or(scratch.tracks[index].items.len());
            let op = Op::Set {
                path: format!("/tracks/{index}/items/-"),
                value: json!(copy),
            };
            if let Err(error) = ops::apply(&mut scratch, &op) {
                self.notice(format!("{error:#}"));
                return;
            }
            changes.push(op);
            if index == 0 {
                let op = Op::Move {
                    item: id.clone(),
                    start: None,
                    track: None,
                    index: Some(insertion),
                };
                if let Err(error) = ops::apply(&mut scratch, &op) {
                    self.notice(format!("{error:#}"));
                    return;
                }
                changes.push(op);
            }
            ids.insert(id);
        }
        self.apply(changes);
        self.selection = ids;
        if !self.selection.is_empty() {
            self.right_tab = RightTab::Inspector;
        }
    }

    fn split(&mut self, delete_left: Option<bool>) {
        let Some(doc) = &self.document else {
            return;
        };
        let mut scratch = doc.project.clone();
        let mut changes = Vec::new();
        for track in &doc.project.tracks {
            let crossing: Vec<_> = track
                .items
                .iter()
                .filter(|item| {
                    item.start < self.playhead
                        && item.end() > self.playhead
                        && (self.selection.is_empty() || self.selection.contains(&item.id))
                })
                .map(|item| item.id.clone())
                .collect();
            if crossing.is_empty() {
                continue;
            }
            let op = Op::Split {
                at: self.playhead,
                track: Some(track.id.clone()),
            };
            let applied = match ops::apply(&mut scratch, &op) {
                Ok(applied) => applied,
                Err(error) => {
                    self.notice(format!("{error:#}"));
                    return;
                }
            };
            changes.push(op);
            if let Some(left) = delete_left {
                let delete = if left { crossing } else { applied.items };
                for item in delete {
                    let op = Op::Delete { item };
                    if let Err(error) = ops::apply(&mut scratch, &op) {
                        self.notice(format!("{error:#}"));
                        return;
                    }
                    changes.push(op);
                }
            }
        }
        self.apply(changes);
    }

    fn run_agent(&mut self, ctx: &egui::Context) {
        self.apply(inspector::take_draft(ctx));
        if let Err(error) = self.save() {
            self.notice(format!(
                "Could not save before sending to the agent: {error:#}"
            ));
            return;
        }
        if let Some(doc) = &self.document {
            if self.services.send(
                &self.workspace,
                &doc.path,
                &doc.project,
                self.playhead,
                &self.selection,
            ) {
                self.right_tab = RightTab::Agent;
            }
        }
    }

    fn open_export(&mut self) {
        if self.export.running {
            self.export.open = true;
            return;
        }
        if let Some(doc) = &self.document {
            let slug = doc
                .dir()
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("edit");
            self.export = Export {
                open: true,
                canvas: doc.project.canvas.clone(),
                path: self.workspace.next_draft_path(slug).display().to_string(),
                ..Export::default()
            };
        }
    }

    fn export_dialog(&mut self, ctx: &egui::Context) {
        if !self.export.open {
            return;
        }
        let mut open = true;
        let mut start = false;
        egui::Window::new(egui::RichText::new("Export video").text_style(theme::title()))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.add_enabled_ui(!self.export.running, |ui| {
                    ui.label("Shape");
                    canvas_combo(ui, "export_canvas", &mut self.export.canvas);
                    ui.small("9:16 Reels/TikTok/Shorts · 16:9 YouTube · 4:5 Feed · 1:1 Square");
                    ui.horizontal(|ui| {
                        ui.radio_value(&mut self.export.final_quality, false, "Draft");
                        ui.radio_value(&mut self.export.final_quality, true, "Final");
                    });
                    ui.label("Save video as");
                    ui.text_edit_singleline(&mut self.export.path);
                    if ui.button("Choose where to save...").clicked() {
                        if let Some(path) = rfd::FileDialog::new()
                            .set_file_name("edit.mp4")
                            .add_filter("MP4 video", &["mp4"])
                            .save_file()
                        {
                            self.export.path = path.display().to_string();
                        }
                    }
                    let blockers = if self.export.final_quality {
                        self.document
                            .as_ref()
                            .map(|doc| veecut_engine::footage::blocking_sources(&doc.project))
                            .unwrap_or_default()
                    } else {
                        Vec::new()
                    };
                    for (asset, source) in &blockers {
                        ui.colored_label(
                            theme::WARN,
                            format!(
                                "{}: {}",
                                source.title,
                                source
                                    .flag_reason
                                    .as_deref()
                                    .unwrap_or("Rights need review")
                            ),
                        );
                        if ui.button("Approve rights for this footage").clicked() {
                            self.apply(vec![documentary::source_set(
                                asset,
                                "approved",
                                json!(true),
                            )]);
                        }
                    }
                    if ui
                        .add_enabled(blockers.is_empty(), theme::primary("Export"))
                        .on_disabled_hover_text(
                            "Review flagged rights before exporting a final video.",
                        )
                        .clicked()
                    {
                        start = true;
                    }
                });
                if self.export.running {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Exporting video...");
                    });
                    if let Ok(progress) = self.export.progress.lock() {
                        ui.add(
                            egui::ProgressBar::new(progress.1 as f32)
                                .show_percentage()
                                .text(&progress.0),
                        );
                    }
                    if ui.button("Cancel export").clicked() {
                        self.export.cancel.store(true, Ordering::Relaxed);
                    }
                }
                if let Some(result) = self.export.result.clone() {
                    match result {
                        Ok(path) => {
                            ui.label(format!("Saved {}", path.display()));
                            if ui.button("Open video").clicked() {
                                if let Err(error) = open::that(&path) {
                                    self.notice(format!("{error:#}"));
                                }
                            }
                            if ui.button("Show in folder").clicked() {
                                if let Err(error) = reveal(&path) {
                                    self.notice(format!("{error:#}"));
                                }
                            }
                        }
                        Err(error) => {
                            if self.export.cancel.load(Ordering::Relaxed) {
                                ui.label("Export cancelled.");
                            } else {
                                ui.colored_label(theme::BAD, error);
                            }
                        }
                    }
                }
            });
        self.export.open = open;
        if start {
            self.start_export(ctx);
        }
    }

    fn start_export(&mut self, ctx: &egui::Context) {
        let Some(doc) = &self.document else {
            return;
        };
        if self.export.final_quality {
            if let Err(error) = veecut_engine::footage::check_final(&doc.project) {
                self.notice(format!("{error:#}"));
                return;
            }
        }
        let out = PathBuf::from(self.export.path.trim());
        if out.as_os_str().is_empty() {
            self.notice("Choose where to save the video.");
            return;
        }
        if out.exists() {
            self.notice(
                "Output already exists. Choose a new filename to keep the previous export.",
            );
            return;
        }
        let project = doc.project.clone();
        let dir = doc.dir().to_owned();
        let opts = RenderOptions::for_canvas(
            &self.export.canvas,
            if self.export.final_quality {
                Quality::Final
            } else {
                Quality::Draft
            },
        );
        let (tx, rx) = mpsc::channel();
        self.export.rx = Some(rx);
        self.export.cancel.store(false, Ordering::Relaxed);
        self.export.result = None;
        self.export.running = true;
        let cancel = Arc::clone(&self.export.cancel);
        let progress = Arc::clone(&self.export.progress);
        let ctx = ctx.clone();
        thread::spawn(move || {
            let result = render::export(&project, &dir, &out, &opts, &mut |update| {
                if let Ok(mut state) = progress.lock() {
                    *state = (
                        update.stage.into(),
                        if update.total > 0.0 {
                            (update.done / update.total).clamp(0.0, 1.0)
                        } else {
                            0.0
                        },
                    );
                }
                ctx.request_repaint();
                !cancel.load(Ordering::Relaxed)
            })
            .map(|report| report.path)
            .map_err(|error| format!("{error:#}"));
            let _ = tx.send(result);
            ctx.request_repaint();
        });
    }
}

impl eframe::App for Studio {
    fn on_exit(&mut self) {
        self.services.stop_agent();
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
        self.shortcuts(&ctx);
        self.handle_dropped_files(&ctx);
        self.status_bar(ui);
        self.top_bar(ui);
        if let Some(doc) = &self.document {
            egui::Panel::bottom(egui::Id::new(("timeline", &doc.path)))
                .default_size(Timeline::panel_height(&doc.project))
                .min_size(140.0)
                .max_size((ui.available_height() * 0.61).max(140.0))
                .frame(panel_frame(ui))
                .resizable(true)
                .show(ui, |ui| {
                    if let Some(doc) = &self.document {
                        let before = self.playhead;
                        let changes = self.timeline.show(
                            ui,
                            &doc.project,
                            &mut self.selection,
                            &mut self.playhead,
                            &self.waveforms,
                        );
                        if self.timeline.clicked_item() {
                            self.right_tab = RightTab::Inspector;
                        }
                        self.apply(changes);
                        if self.playhead != before {
                            self.invalidate_preview();
                        }
                    }
                });
            self.left_panel(ui);
            self.right_panel(ui);
            self.preview(ui);
        } else {
            self.welcome(ui);
        }
        self.apply(inspector::finish_frame(&ctx));
        if let Some((name, path)) = self.services.manage_skills_window(
            &ctx,
            &self.workspace,
            self.document.as_ref().map(|doc| &doc.project),
        ) {
            self.apply_look(&name, &path);
        }
        self.shortcut_sheet(&ctx);
        self.export_dialog(&ctx);
        if let Some(capture) = &mut self.capture {
            let preview_ready = self.document.is_none()
                || ((self.tab != Tab::Media
                    || self.media_tab != MediaTab::Footage
                    || self.footage.ready())
                    && self.document.as_ref().is_some_and(|doc| {
                        self.texture.as_ref().is_some_and(|texture| {
                            playback::matches_canvas(&doc.project.canvas, texture.size())
                        })
                    })
                    && self
                        .wave_pending
                        .iter()
                        .all(|id| self.waveforms.contains_key(id)));
            let agent_ready = self.services.agents_ready();
            match capture.advance(&ctx, preview_ready, Some(self.playhead), agent_ready) {
                Ok(capture::Action::Play) => self.toggle_play(&ctx),
                Ok(capture::Action::ShowAgent) => {
                    self.right_tab = RightTab::Agent;
                    ctx.request_repaint();
                }
                Ok(capture::Action::Close) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                Ok(capture::Action::None) => {}
                Err(error) => {
                    eprintln!("Studio documentation capture failed: {error:#}");
                    self.capture = None;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
        if ctx.input(|input| input.viewport().close_requested()) {
            self.apply(inspector::take_draft(&ctx));
            if let Err(error) = self.save() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.close_error = Some(format!("{error:#}"));
            } else {
                self.playback.stop();
                self.export.cancel.store(true, Ordering::Relaxed);
            }
        }
        if let Some(error) = self.close_error.clone() {
            egui::Window::new(
                egui::RichText::new("Project was not saved").text_style(theme::title()),
            )
            .collapsible(false)
            .show(&ctx, |ui| {
                ui.label(error);
                ui.label("Keep the editor open to preserve your changes.");
                if ui.button("Keep editing").clicked() {
                    self.close_error = None;
                }
            });
        }
        if !ctx.memory(|memory| memory.has_focus(egui::Id::new(AGENT_PROMPT_ID))) {
            self.focus_before_prompt = None;
        }
    }
}

fn panel_frame(ui: &egui::Ui) -> egui::Frame {
    egui::Frame::side_top_panel(ui.style()).inner_margin(egui::Margin::same(theme::PANEL_MARGIN))
}

fn compact_tabs<T: Copy + PartialEq, const N: usize>(
    ui: &mut egui::Ui,
    selected: &mut T,
    tabs: [(T, &str); N],
) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.spacing_mut().button_padding.x = 4.0;
        ui.spacing_mut().interact_size.x = 0.0;
        for (tab, title) in tabs {
            ui.selectable_value(selected, tab, title);
        }
    });
}

fn status_label(ui: &mut egui::Ui, message: &str, color: egui::Color32) {
    ui.add(egui::Label::new(egui::RichText::new(message).color(color)).truncate())
        .on_hover_text(message);
}

enum Transport {
    Start,
    Back,
    Play(bool),
    Forward,
}

fn transport_button(ui: &mut egui::Ui, kind: Transport) -> bool {
    let (label, command) = match kind {
        Transport::Start => ("Start", Command::Start),
        Transport::Back => ("Back one frame", Command::BackFrame),
        Transport::Play(false) => ("Play", Command::Play),
        Transport::Play(true) => ("Pause", Command::Play),
        Transport::Forward => ("Forward one frame", Command::ForwardFrame),
    };
    let response = ui
        .add_sized([28.0, 26.0], egui::Button::new(""))
        .on_hover_ui(|ui| {
            ui.label(shortcut_tip(ui.ctx(), command));
        });
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    let center = response.rect.center();
    let painter = ui.painter();
    let stroke = egui::Stroke::new(1.5, theme::TEXT);
    let line = |a, b| painter.line_segment([center + a, center + b], stroke);
    match kind {
        Transport::Play(true) => {
            for x in [-2.5, 2.5] {
                line(egui::vec2(x, -5.0), egui::vec2(x, 5.0));
            }
        }
        _ => {
            let (base, tip) = if matches!(kind, Transport::Forward | Transport::Play(false)) {
                (-3.5, 4.0)
            } else {
                (4.0, -3.5)
            };
            line(egui::vec2(base, -5.0), egui::vec2(tip, 0.0));
            line(egui::vec2(tip, 0.0), egui::vec2(base, 5.0));
            line(egui::vec2(base, 5.0), egui::vec2(base, -5.0));
            if matches!(kind, Transport::Start) {
                line(egui::vec2(-6.0, -5.0), egui::vec2(-6.0, 5.0));
            }
        }
    }
    response.clicked()
}

fn paint_texture(ui: &egui::Ui, rect: egui::Rect, texture: &egui::TextureHandle) {
    let size = texture.size_vec2();
    let scale = (rect.width() / size.x).min(rect.height() / size.y);
    ui.painter().image(
        texture.id(),
        egui::Rect::from_center_size(rect.center(), size * scale),
        egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
        theme::IMAGE_TINT,
    );
}

fn pixmap_image(image: &tiny_skia::Pixmap) -> egui::ColorImage {
    egui::ColorImage::from_rgba_premultiplied(
        [image.width() as usize, image.height() as usize],
        image.data(),
    )
}

fn project_cards(workspace: &Workspace) -> Result<Vec<ProjectCard>> {
    Ok(workspace
        .list_projects()?
        .into_iter()
        .map(|(slug, path)| {
            let file = path.join(PROJECT_FILE);
            let project = Project::load(&file).ok();
            let duration = project.as_ref().map_or(0.0, Project::duration);
            let kind = project.as_ref().map(|project| project.kind);
            ProjectCard {
                path,
                name: project.map_or(slug, |project| project.name),
                kind,
                duration,
                modified: mtime(&file),
                thumbnail: if duration > 0.0 {
                    Thumbnail::Pending
                } else {
                    Thumbnail::Unavailable
                },
            }
        })
        .collect())
}

fn edited_label(elapsed: Option<Duration>) -> String {
    let Some(minutes) = elapsed.map(|elapsed| elapsed.as_secs() / 60) else {
        return "Last edit unknown".into();
    };
    let hours = minutes / 60;
    let days = hours / 24;
    match (minutes, hours, days) {
        (0, _, _) => "Edited just now".into(),
        (_, 0, _) => format!("Edited {minutes} min ago"),
        (_, _, 0) => format!("Edited {hours} h ago"),
        (_, _, 1) => "Edited yesterday".into(),
        (_, _, 2..=13) => format!("Edited {days} days ago"),
        _ => format!("Edited {} weeks ago", days / 7),
    }
}

fn short_duration(seconds: f64) -> String {
    let seconds = seconds.round() as u64;
    if seconds >= 3600 {
        format!(
            "{}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }
}

fn asset_details(asset: &Asset) -> String {
    match asset.kind {
        AssetKind::Image => format!("Picture, {}x{}", asset.width, asset.height),
        AssetKind::Video => format!(
            "Video, {}, {}x{}",
            short_duration(asset.duration),
            asset.width,
            asset.height
        ),
        AssetKind::Audio => format!("Audio, {}", short_duration(asset.duration)),
    }
}

fn recipe_summary(kind: VideoKind) -> &'static str {
    match kind {
        VideoKind::TalkingHeadShort => {
            "Cuts pauses and retakes, adds punch-ins, a hook and captions."
        }
        VideoKind::TalkingHeadLong => "Cuts naturally, adds occasional punch-ins and captions.",
        VideoKind::Tutorial => "Speeds up long silences and keeps captions low on the screen.",
        VideoKind::Podcast => {
            "Adds gentle punch-ins or syncs several cameras and cuts to the speaker."
        }
        VideoKind::Clips => "Finds strong moments and turns each into a short vertical video.",
        VideoKind::Vlog => "Cuts footage to the beat and adds movement to pictures.",
        VideoKind::Explainer => {
            "Pairs pictures and footage with narration, or uses large captions on their own."
        }
        VideoKind::Promo => "Times your copy to the beat and ends with a call to action.",
        VideoKind::MusicVideo => "Cuts footage to the beat and can add lyrics.",
        VideoKind::Documentary => {
            "Cuts between the speaker and found footage, with captions and sound effects."
        }
    }
}

fn accepts_recording(kind: VideoKind, file: InboxKind) -> bool {
    match file {
        InboxKind::Video => true,
        InboxKind::Image => false,
        InboxKind::Audio => matches!(
            kind,
            VideoKind::Explainer | VideoKind::Vlog | VideoKind::Promo | VideoKind::MusicVideo
        ),
    }
}

fn copy_to_inbox(path: &Path, inbox: &Path) -> Result<(PathBuf, InboxKind)> {
    let kind = inbox_kind(path).context("choose a video, picture or audio file")?;
    let path = path.canonicalize()?;
    anyhow::ensure!(path.is_file(), "choose a file, not a folder");
    if path.parent() == Some(inbox.canonicalize()?.as_path()) {
        return Ok((path, kind));
    }
    let name = path.file_name().context("file has no name")?;
    let stem = path.file_stem().unwrap_or(name).to_string_lossy();
    let ext = path
        .extension()
        .context("file has no extension")?
        .to_string_lossy();
    let mut from = std::fs::File::open(&path)?;
    for index in 1.. {
        let destination = if index == 1 {
            inbox.join(name)
        } else {
            inbox.join(format!("{stem} ({index}).{ext}"))
        };
        let mut target = match std::fs::File::create_new(&destination) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        };
        if let Err(error) = std::io::copy(&mut from, &mut target) {
            drop(target);
            let _ = std::fs::remove_file(&destination);
            return Err(error.into());
        }
        return Ok((destination, kind));
    }
    unreachable!()
}

fn mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).ok()?.modified().ok()
}
fn filename(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum InboxKind {
    Video,
    Audio,
    Image,
}

fn inbox_kind(path: &Path) -> Option<InboxKind> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    match extension.as_str() {
        "mp4" | "mov" | "mkv" | "webm" | "m4v" => Some(InboxKind::Video),
        "mp3" | "wav" | "m4a" | "aac" | "flac" | "ogg" | "aiff" => Some(InboxKind::Audio),
        "png" | "jpg" | "jpeg" | "webp" => Some(InboxKind::Image),
        _ => None,
    }
}

/// Videos, audio and pictures in inbox/, sorted by name.
fn inbox_files(workspace: &Workspace) -> Vec<PathBuf> {
    let mut paths: Vec<_> = std::fs::read_dir(workspace.inbox())
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_file() && inbox_kind(path).is_some())
        .collect();
    paths.sort();
    paths
}
fn add_clip(asset: String, start: f64) -> Op {
    Op::AddClip {
        asset,
        track: None,
        start: Some(start),
        index: None,
        src_in: 0.0,
        duration: None,
        frame: None,
        volume: None,
        duck: None,
    }
}
fn canvas_combo(ui: &mut egui::Ui, id: &str, canvas: &mut Canvas) -> bool {
    let mut changed = false;
    egui::ComboBox::from_id_salt(id)
        .width(52.0)
        .selected_text(canvas.aspect_name())
        .show_ui(ui, |ui| {
            for aspect in ["9:16", "16:9", "4:5", "1:1"] {
                if ui
                    .selectable_label(canvas.aspect_name() == aspect, aspect)
                    .clicked()
                {
                    let fps = canvas.fps;
                    let background = canvas.background;
                    *canvas = Canvas::from_aspect(aspect).expect("listed aspect");
                    canvas.fps = fps;
                    canvas.background = background;
                    changed = true;
                }
            }
        });
    changed
}
fn parse_timecode(text: &str, fps: f64) -> Option<f64> {
    let mut parts = text.split(':');
    let hours = parts.next()?.parse::<u64>().ok()?;
    let minutes = parts.next()?.parse::<u64>().ok()?;
    let seconds = parts.next()?.parse::<u64>().ok()?;
    let frames = parts.next()?.parse::<u64>().ok()?;
    let nominal = fps.round().max(1.0) as u64;
    if parts.next().is_some() || minutes >= 60 || seconds >= 60 || frames >= nominal {
        return None;
    }
    let frames = hours
        .checked_mul(3600)?
        .checked_add(minutes * 60)?
        .checked_add(seconds)?
        .checked_mul(nominal)?
        .checked_add(frames)?;
    Some(frames as f64 / fps)
}
fn reveal(path: &Path) -> Result<()> {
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

fn look_ops(
    ws: &Workspace,
    project: &Project,
    project_dir: &Path,
    skill_dir: &Path,
) -> Result<Vec<Op>> {
    let pack = look::load(skill_dir)?;
    look::ops_for(ws, project, project_dir, skill_dir, &pack)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_bindings_match_the_sheet() {
        for &(_, command, keys) in SHORTCUTS {
            for &(modifiers, key) in keys {
                assert_eq!(command_for_key(key, modifiers), Some(command));
            }
        }
        assert_eq!(command_for_key(Key::Slash, SHIFT), Some(Command::Shortcuts));
        assert_eq!(command_for_key(Key::S, CMD), Some(Command::Save));
        assert_eq!(command_for_key(Key::S, PLAIN), Some(Command::Split));
    }

    #[test]
    fn errors_wait_for_dismissal_even_after_status_expires() {
        let now = Instant::now();
        let status = Status {
            message: "Saved".into(),
            kind: StatusKind::Success,
            at: now,
        };
        let mut notices = Notices {
            status: Some(status),
            ..Default::default()
        };
        notices.error("Could not save.".into());
        notices.error("Could not save.".into());
        notices.error("Could not export.".into());
        assert!(
            !notices
                .status
                .as_ref()
                .unwrap()
                .active(now + Duration::from_secs(61))
        );
        assert_eq!(
            notices.errors.pop_front().as_deref(),
            Some("Could not save.")
        );
        assert_eq!(
            notices.errors.pop_front().as_deref(),
            Some("Could not export.")
        );
    }

    #[test]
    fn keeps_inbox_original_and_existing_file_on_name_collision() {
        let temp = tempfile::tempdir().unwrap();
        let inbox = temp.path().join("inbox");
        std::fs::create_dir(&inbox).unwrap();
        let origin = temp.path().join("recording.mov");
        let existing = inbox.join("recording.mov");
        std::fs::write(&origin, b"new").unwrap();
        std::fs::write(&existing, b"existing").unwrap();
        let (copy, _) = copy_to_inbox(&origin, &inbox).unwrap();
        assert_eq!(copy, inbox.join("recording (2).mov"));
        assert_eq!(std::fs::read(copy).unwrap(), b"new");
        assert_eq!(std::fs::read(origin).unwrap(), b"new");
        assert_eq!(std::fs::read(existing).unwrap(), b"existing");
    }

    #[test]
    fn project_card_age_is_readable() {
        let label = |seconds| edited_label(Some(Duration::from_secs(seconds)));
        assert_eq!(label(59), "Edited just now");
        assert_eq!(label(60), "Edited 1 min ago");
        assert_eq!(label(86_400), "Edited yesterday");
        assert_eq!(label(1_209_600), "Edited 2 weeks ago");
    }
    #[test]
    fn timecode_round_trip_and_invalid_fields() {
        for fps in [24.0, 29.97, 30.0, 60.0] {
            let at = 3_661.0 + 7.0 / fps;
            let roundtrip = parse_timecode(&format_timecode(at, fps), fps).unwrap();
            assert!((roundtrip - at).abs() <= 0.5 / fps + 1e-6);
        }
        assert_eq!(parse_timecode("00:60:00:00", 30.0), None);
        assert_eq!(parse_timecode("00:00:00:30", 30.0), None);
        assert_eq!(parse_timecode("invalid", 30.0), None);
    }

    #[test]
    fn auto_edit_review_survives_cuts_reopen_and_undoable_dismissal() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace {
            root: tmp.path().into(),
        };
        let (dir, project) = ws
            .create_project("review", VideoKind::TalkingHeadShort, Canvas::vertical())
            .unwrap();
        let path = dir.join(PROJECT_FILE);
        let document = |project| Document {
            project,
            path: path.clone(),
            modified: mtime(&path),
            dirty: None,
            undo: Vec::new(),
            redo: Vec::new(),
        };
        let mut doc = document(project);
        doc.apply(&[Op::AddMarker {
            at: 1.0,
            note: "Pinned user note".into(),
        }])
        .unwrap();
        let review = vec![
            "Possible retake kept at 17.00-19.00s of the source.".into(),
            "Caption hidden at timeline 2.0 s.".into(),
        ];
        doc.add_reviews(&review).unwrap();
        doc.apply(&[Op::CutRange { from: 0.0, to: 2.0 }]).unwrap();
        assert_eq!(doc.project.markers.len(), review.len());
        for (marker, text) in doc.project.markers.iter().zip(&review) {
            assert_eq!(marker.at, AUTO_REVIEW_AT);
            assert_eq!(
                marker.note.strip_prefix(AUTO_REVIEW_PREFIX),
                Some(text.as_str())
            );
            assert!(!marker.done);
        }
        ws.save_project(&dir, &doc.project).unwrap();

        let mut doc = document(Project::load(&path).unwrap());
        assert_eq!(doc.project.markers.len(), review.len());
        assert!(doc.project.markers.iter().all(|marker| !marker.done));
        doc.apply(&[Op::Set {
            path: "/markers/0/done".into(),
            value: json!(true),
        }])
        .unwrap();
        ws.save_project(&dir, &doc.project).unwrap();
        let reopened = Project::load(&path).unwrap();
        assert!(reopened.markers[0].done);
        assert!(!reopened.markers[1].done);

        assert!(doc.undo(false));
        assert!(doc.project.markers.iter().all(|marker| !marker.done));
        ws.save_project(&dir, &doc.project).unwrap();
        assert!(
            Project::load(&path)
                .unwrap()
                .markers
                .iter()
                .all(|marker| !marker.done)
        );
        assert!(doc.undo(true));
        assert!(doc.project.markers[0].done);
    }

    #[test]
    fn applying_a_look_is_one_undo_step() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace {
            root: tmp.path().into(),
        };
        let (dir, mut project) = ws
            .create_project("look", VideoKind::TalkingHeadShort, Canvas::vertical())
            .unwrap();
        project.captions.size = 0.07;
        let skill = veecut_engine::skills::new_skill(
            &ws,
            "mine",
            "test look",
            Some(look::capture(&project)),
        )
        .unwrap();
        project.captions.size = 0.03;
        let before = project.clone();
        let mut doc = Document {
            project,
            path: dir.join(PROJECT_FILE),
            modified: None,
            dirty: None,
            undo: Vec::new(),
            redo: Vec::new(),
        };
        let ops = look_ops(&ws, &doc.project, &dir, &skill).unwrap();
        assert!(doc.apply(&ops).unwrap());
        assert!(
            doc.project
                .style
                .as_ref()
                .is_some_and(|style| style.name == "mine")
        );
        ws.save_project(&dir, &doc.project).unwrap();
        assert_eq!(Project::load(&doc.path).unwrap().style, doc.project.style);
        assert!((doc.project.captions.size - 0.07).abs() < 1e-6);
        assert_eq!(doc.undo.len(), 1);
        assert!(doc.undo(false));
        assert_eq!(doc.project, before);
    }
}
