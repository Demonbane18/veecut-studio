use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{atomic::Ordering, mpsc},
    thread,
    time::{Duration, Instant, SystemTime},
};

use anyhow::{Context, Result};
use eframe::egui;
use serde_json::json;
use veecut_engine::{
    agent::format_timecode,
    look, media,
    ops::{self, Op},
    project::*,
    recipes::{EditReport, ExplainerMotion},
    render,
    workspace::Workspace,
};

use crate::{
    StudioOptions,
    capture::{self, Capture},
    inspector,
    notes::{self, Draft, Notes},
    playback::{self, Playback},
    services::{Card, Services, StyleTrial},
    strips, theme,
    timeline::{Cut, Timeline},
};

#[path = "bars.rs"]
mod bars;
#[path = "caption_review.rs"]
mod caption_review;
#[path = "closing.rs"]
mod closing;
#[path = "compare.rs"]
mod compare;
#[path = "document.rs"]
mod document;
#[path = "documentary.rs"]
mod documentary;
// The capture hook names a drop zone.
#[path = "drops.rs"]
pub(crate) mod drops;
#[path = "export.rs"]
mod export;
#[path = "export_history.rs"]
mod export_history;
#[path = "flow.rs"]
pub(crate) mod flow;
#[path = "footage_panel.rs"]
mod footage_panel;
#[path = "guide.rs"]
mod guide;
#[path = "handoff.rs"]
mod handoff;
#[path = "library.rs"]
mod library;
#[path = "listening.rs"]
mod listening;
#[path = "note_flow.rs"]
mod note_flow;
#[path = "picture.rs"]
mod picture;
#[path = "preview.rs"]
mod preview;
#[path = "shortcuts.rs"]
mod shortcuts;
#[path = "side_panel.rs"]
mod side_panel;
#[path = "sounds.rs"]
mod sounds;
#[path = "speech.rs"]
mod speech;
#[path = "versions.rs"]
mod versions;
#[path = "welcome.rs"]
mod welcome;

use bars::{Notices, StatusKind};
use document::{Document, mtime};
use export::Export;
use welcome::{Job, ProjectCard, Readiness, Recording, Thumbnail, project_cards};

// Unpinned auto-edit records stay off the timeline and survive ripple cuts: review notes for a
// person to check, and summary lines saying what the recipe did.
pub(crate) const AUTO_REVIEW_AT: f64 = -1.0;
pub(crate) const AUTO_REVIEW_PREFIX: &str = "Auto-edit review: ";
pub(crate) const AUTO_SUMMARY_PREFIX: &str = "Auto-edit summary: ";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Tab {
    Media,
    Text,
    Captions,
    Styles,
    Audio,
}

#[derive(Clone, Copy, Debug, PartialEq, Hash)]
enum MediaTab {
    Files,
    Footage,
    Generate,
    Rights,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Review {
    Draft,
    Agent,
}

#[derive(Clone, Copy, PartialEq)]
enum RightTab {
    Guide,
    Inspector,
    Agent,
    Review(Review),
}

/// The note field in the Agent tab.
pub(crate) fn note_field() -> egui::Id {
    egui::Id::unique("agent_side_prompt")
}

const MEDIA_EXTENSIONS: &[&str] = &[
    "mp4", "mov", "mkv", "webm", "m4v", "mp3", "wav", "m4a", "aac", "flac", "ogg", "aiff", "png",
    "jpg", "jpeg", "webp",
];

/// How often to look for edits an agent or the command line made to the open project.
const RELOAD_EVERY: Duration = Duration::from_millis(500);

type CardJob = (PathBuf, Option<SystemTime>);
type CardResult = (PathBuf, Option<SystemTime>, Option<tiny_skia::Pixmap>);
type InboxCopy = mpsc::Receiver<Vec<Result<(PathBuf, InboxKind), String>>>;

type WaveJob = (u64, String, PathBuf);
type WaveResult = (u64, String, Result<Vec<f32>, String>);

pub(crate) struct Studio {
    workspace: Workspace,
    document: Option<Document>,
    /// (asset id, file name) of media the open project cannot find, for (project folder,
    /// revision, two-second tick): files moved or restored outside Studio show within a tick.
    missing: Option<((PathBuf, u64, u64), Vec<(String, String)>)>,
    selection: HashSet<String>,
    selected_file: Option<String>,
    file_filter: library::FileFilter,
    caption_bar: library::CaptionBar,
    caption_review: Option<caption_review::Review>,
    speech: speech::Speech,
    reveal_file: Option<PathBuf>,
    clipboard: Vec<(String, Item)>,
    tab: Tab,
    media_tab: MediaTab,
    right_tab: RightTab,
    shortcuts_open: bool,
    expanded_preview: bool,
    safe_guide: bool,
    focus_before_prompt: Option<Option<egui::Id>>,
    timeline: Timeline,
    playhead: f64,
    timecode: String,
    playback: Playback,
    /// An agent's edit interrupted playback; go on from the playhead.
    resume: bool,
    texture: Option<egui::TextureHandle>,
    picture: picture::Picture,
    style_trial: Option<StyleTrial>,
    texture_generation: Option<u64>,
    preview_due: Option<Instant>,
    preview_size: [u32; 2],
    still_size: [u32; 2],
    last_poll: Instant,
    notices: Notices,
    last_reload_error: Option<String>,
    autosave_failed: bool,
    services: Services,
    notes: Notes,
    note_draft: Draft,
    comparison: Option<compare::Comparison>,
    shown_note: Option<u64>,
    focus_note: bool,
    export: Export,
    waveforms: HashMap<String, Vec<f32>>,
    strips: strips::Reader,
    wave_pending: HashSet<String>,
    wave_tx: mpsc::Sender<WaveJob>,
    wave_rx: mpsc::Receiver<WaveResult>,
    epoch: u64,
    projects: Vec<ProjectCard>,
    card_tx: mpsc::Sender<CardJob>,
    card_rx: mpsc::Receiver<CardResult>,
    inbox: Vec<(PathBuf, InboxKind)>,
    inbox_copy: Option<InboxCopy>,
    new_name: String,
    new_kind: VideoKind,
    new_canvas: Canvas,
    new_source: Option<PathBuf>,
    new_find: bool,
    new_broll: Vec<PathBuf>,
    new_music: Option<PathBuf>,
    new_motion: Option<ExplainerMotion>,
    new_pictures: welcome::PictureSetup,
    new_skill: Option<String>,
    footage: footage_panel::FootagePanel,
    doc_work: Option<documentary::Work>,
    cutout: documentary::Cutout,
    source_reasons: HashMap<String, String>,
    /// Why the window is still open after a close request.
    closing: Option<closing::Closing>,
    /// The person chose to quit although something was lost or still running.
    quit_anyway: bool,
    /// An edit from the last session that could not be saved, on offer.
    unsaved: Option<closing::Unsaved>,
    /// The Earlier versions window, while it is open.
    versions: Option<versions::Versions>,
    /// Kept for the last save, which runs after the last frame.
    context: Option<egui::Context>,
    capture: Option<Capture>,
    flow: Option<flow::Flow>,
    /// What this computer has for Auto-edit, checked once at startup.
    readiness: Job<Readiness>,
    /// The chosen recording and what probing it found.
    probe: Option<(PathBuf, Job<Recording>)>,
    sample: Option<Job<PathBuf>>,
    auto: Option<Job<EditReport>>,
    /// Add captions, while VeeCut listens to an edit.
    listening: Option<listening::Listening>,
    /// Why Add captions did not work the last time, for the open project.
    listening_error: Option<String>,
    /// The spoken language in the style file at this path, once shown.
    language: Option<(PathBuf, String)>,
    sounds: sounds::Sounds,
    /// The last auto-edit failure, shown under its button until the next try.
    auto_error: Option<String>,
    /// The project name follows the chosen file until the person types one.
    name_auto: bool,
    /// The kinds the chosen style says it suits.
    new_style_kinds: Vec<VideoKind>,
    /// Projects the last auto-edit made, marked New on their cards.
    new_projects: HashSet<PathBuf>,
    guide: guide::Guide,
    drops: drops::Drops,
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
                crate::wake();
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
                crate::wake();
            }
        });
        let inbox = inbox_files(&workspace);
        let mut studio = Self {
            workspace,
            document: None,
            missing: None,
            selection: HashSet::new(),
            selected_file: None,
            file_filter: library::FileFilter::default(),
            caption_bar: library::CaptionBar::default(),
            caption_review: None,
            speech: speech::Speech::default(),
            reveal_file: None,
            clipboard: Vec::new(),
            tab: Tab::Media,
            media_tab: MediaTab::Files,
            right_tab: RightTab::Inspector,
            shortcuts_open: false,
            expanded_preview: false,
            safe_guide: false,
            focus_before_prompt: None,
            timeline: Timeline::default(),
            playhead: 0.0,
            timecode: String::new(),
            playback: Playback::new(),
            resume: false,
            texture: None,
            picture: picture::Picture::default(),
            style_trial: None,
            texture_generation: None,
            preview_due: None,
            preview_size: [270, 480],
            still_size: [270, 480],
            last_poll: Instant::now(),
            notices: Notices::default(),
            last_reload_error: None,
            autosave_failed: false,
            services,
            notes: Notes::default(),
            note_draft: Draft::default(),
            comparison: None,
            shown_note: None,
            focus_note: false,
            export: Export::default(),
            waveforms: HashMap::new(),
            strips: strips::Reader::start(),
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
            new_pictures: welcome::PictureSetup::default(),
            new_skill: None,
            footage: footage_panel::FootagePanel::default(),
            doc_work: None,
            cutout: documentary::Cutout::default(),
            source_reasons: HashMap::new(),
            closing: None,
            quit_anyway: false,
            unsaved: None,
            versions: None,
            context: None,
            capture: None,
            flow: None,
            readiness: Job::spawn(|_| Ok(Readiness::check())),
            probe: None,
            sample: None,
            auto: None,
            listening: None,
            listening_error: None,
            language: None,
            sounds: sounds::Sounds::default(),
            auto_error: None,
            name_auto: true,
            new_style_kinds: Vec::new(),
            new_projects: HashSet::new(),
            guide: guide::Guide::load(),
            drops: drops::Drops::default(),
        };
        if let Some(path) = opts.project {
            let path = if path.is_absolute() || path.exists() {
                path
            } else {
                studio.workspace.root.join(path)
            };
            studio.open_project(path)?;
        }
        if crate::diagnostics::crashed_last_time() {
            studio.post_status(
                StatusKind::Warning,
                "VeeCut closed unexpectedly last time. Shortcuts has the details for a bug report.",
            );
        }
        studio.flow = flow::Flow::from_env()?;
        if studio.flow.is_some() {
            anyhow::ensure!(
                studio.document.is_none() && studio.workspace.list_projects()?.is_empty(),
                "VEECUT_STUDIO_FLOW needs a workspace without projects"
            );
            studio.use_sample();
        }
        studio.capture =
            Capture::from_env(studio.document.as_ref().map(|doc| doc.project.duration()))?;
        if studio.capture.is_some() {
            studio.safe_guide = std::env::var("VEECUT_STUDIO_SAFE_AREA").as_deref() == Ok("1");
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
                Ok("generate") => {
                    studio.media_tab = MediaTab::Generate;
                    studio.services.generate.capture = Some(capture::GenerateShot::from_env()?);
                    studio.services.generate.prompt = std::env::var("VEECUT_STUDIO_QUERY")
                        .unwrap_or_else(|_| {
                            "A quiet forest at sunrise, soft mist between the trees".into()
                        });
                }
                Ok("text") => studio.tab = Tab::Text,
                Ok("captions") => studio.tab = Tab::Captions,
                Ok("speech") => {
                    studio.tab = Tab::Captions;
                    studio.speech.open = true;
                    studio.speech.query = std::env::var("VEECUT_STUDIO_QUERY").unwrap_or_default();
                }
                Ok(tab @ ("styles" | "skills" | "mixes")) => {
                    studio.tab = Tab::Styles;
                    let query = std::env::var("VEECUT_STUDIO_QUERY").unwrap_or_default();
                    if let Ok(part) = std::env::var("VEECUT_STUDIO_PART") {
                        let section = look::SECTION_NAMES.into_iter().find(|&name| name == part)
                            .context("VEECUT_STUDIO_PART must be a style section, such as captions or music")?;
                        anyhow::ensure!(
                            tab == "styles",
                            "VEECUT_STUDIO_PART requires the styles tab"
                        );
                        studio.services.browse_part(Some(section), query);
                    } else if tab == "mixes" || !query.is_empty() {
                        studio.services.set_style_search(query, tab == "mixes");
                    }
                }
                Ok("audio" | "look") => studio.tab = Tab::Audio,
                Ok("agent") => studio.right_tab = RightTab::Agent,
                Ok("preview") => studio.expanded_preview = true,
                Ok("media") => {
                    studio.file_filter.query =
                        std::env::var("VEECUT_STUDIO_QUERY").unwrap_or_default();
                }
                Ok("inspector") => studio.right_tab = RightTab::Inspector,
                Ok("guide") => {
                    studio.guide.on = true;
                    studio.right_tab = RightTab::Guide;
                }
                _ => {}
            }
            if let Ok(item) = std::env::var("VEECUT_STUDIO_SELECT") {
                studio.selection.insert(item);
            }
            match std::env::var("VEECUT_STUDIO_PICTURE").as_deref() {
                Ok("point") => studio.picture.point = true,
                Ok("drag") => studio.picture.demo = true,
                _ => {}
            }
            if let Ok(at) = std::env::var("VEECUT_STUDIO_AT") {
                let at: f64 = at.parse().context("VEECUT_STUDIO_AT must be seconds")?;
                anyhow::ensure!(
                    at.is_finite() && at >= 0.0,
                    "VEECUT_STUDIO_AT must be finite and nonnegative"
                );
                studio.seek(at);
                if studio.speech.open
                    && let Some(doc) = &studio.document
                {
                    studio.speech.select_at(doc, at);
                }
            }
            if studio.media_tab == MediaTab::Footage {
                if std::env::var_os("VEECUT_STUDIO_SOURCES").is_some() {
                    studio.footage.show_sources();
                } else {
                    studio.footage.search(
                        std::env::var("VEECUT_STUDIO_QUERY").unwrap_or_else(|_| "moon".into()),
                    );
                }
            }
            if let Ok(dialog) = std::env::var("VEECUT_STUDIO_DIALOG") {
                anyhow::ensure!(
                    studio.document.is_some() || dialog == "connections",
                    "A dialog capture needs an open project"
                );
                match dialog.as_str() {
                    "connections" => {
                        let card = std::env::var("VEECUT_STUDIO_CONNECT").ok().map(|name| {
                            Card::from_name(&name).with_context(|| {
                                format!("VEECUT_STUDIO_CONNECT names no agent or service: {name}")
                            })
                        });
                        studio.services.open_connections(card.transpose()?);
                    }
                    "rebuild" => {
                        studio.tab = Tab::Captions;
                        studio.speech.open = false;
                        studio.review_captions()?;
                    }
                    "exports" => studio.open_export_history(),
                    "handoff" => {
                        studio.open_export();
                        let out = studio.workspace.outbox().join("handoff.fcpxml");
                        studio.save_hand_off(&out);
                    }
                    "versions" => studio.open_versions(),
                    "shortcuts" => studio.shortcuts_open = true,
                    "quit" => {
                        studio.export.running = true;
                        studio.closing = Some(closing::Closing::Working(closing::Work::Export));
                    }
                    "export" | "section" | "section-note" => {
                        studio.open_export();
                        if let Ok(aspect) = std::env::var("VEECUT_STUDIO_EXPORT_ASPECT") {
                            let size = Canvas::from_aspect(&aspect).context(
                                "VEECUT_STUDIO_EXPORT_ASPECT must be 9:16, 16:9, 4:5 or 1:1",
                            )?;
                            studio.export.preset = Some([size.width, size.height]);
                        }
                        if dialog != "export" {
                            anyhow::ensure!(
                                studio.open_section(),
                                "Testing a section needs at least two frames"
                            );
                            if dialog == "section-note" {
                                studio.ask_section().map_err(anyhow::Error::msg)?;
                            }
                        }
                    }
                    "mix" => {
                        studio.tab = Tab::Styles;
                        let doc = studio
                            .document
                            .as_ref()
                            .context("Save mix needs a project")?;
                        studio.services.open_mix(
                            &studio.workspace,
                            &doc.style_shot(studio.epoch, studio.playhead),
                        );
                    }
                    "review" | "failed" => {
                        studio.open_export();
                        studio.review_export(if dialog == "review" {
                            Review::Draft
                        } else {
                            Review::Agent
                        });
                    }
                    "compare" => {
                        let note = studio
                            .notes
                            .rows
                            .iter()
                            .rev()
                            .find(|note| note.can_compare())
                            .context("Compare needs a note with saved edits")?;
                        studio.right_tab = RightTab::Agent;
                        studio.note_action(notes::Action::Compare(note.id));
                    }
                    _ => anyhow::bail!(
                        "VEECUT_STUDIO_DIALOG must be connections, export, section, section-note, exports, handoff, versions, shortcuts, quit, rebuild, review, failed, mix or compare"
                    ),
                }
            }
            if let Ok(message) = std::env::var("VEECUT_STUDIO_ERROR") {
                studio.notice(message);
            }
            if let Some(folder) = std::env::var_os("VEECUT_STUDIO_RELINK") {
                studio.relink_from(folder.into());
            }
        }
        Ok(studio)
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
        let loaded = self
            .workspace
            .load_project(path.parent().context("the project file has no folder")?)?;
        loaded.project.validate()?;
        let project = loaded.project;
        let locked = document::locked(loaded.access);
        self.services.project_opened(&self.workspace, &path);
        self.playback.stop();
        self.guide = guide::Guide::new(self.guide.on);
        self.export.resume_tab = None;
        self.export.open = false;
        self.export.history = None;
        self.export.close_section();
        self.notices.clear_status();
        self.selection.clear();
        self.selected_file = None;
        self.file_filter = library::FileFilter::default();
        self.caption_bar = library::CaptionBar::default();
        self.caption_review = None;
        self.speech = speech::Speech::default();
        self.expanded_preview = false;
        self.reveal_file = None;
        self.clipboard.clear();
        self.waveforms.clear();
        self.wave_pending.clear();
        self.epoch += 1;
        self.texture = None;
        self.picture = picture::Picture::default();
        self.preview_size = playback::preview_size(&project.canvas, 480);
        self.still_size = self.preview_size;
        let snapping = self.timeline.snapping;
        self.timeline = Timeline::default();
        self.timeline.snapping = snapping;
        self.timeline.fit_zoom();
        self.right_tab = if self.guide.on {
            RightTab::Guide
        } else {
            RightTab::Inspector
        };
        self.autosave_failed = false;
        self.last_reload_error = None;
        self.playhead = 0.0;
        self.style_trial = None;
        if let Some(field) = &locked {
            self.notice(document::locked_message(field));
        }
        self.unsaved = closing::Unsaved::find(&path, &project);
        self.listening_error = None;
        self.document = Some(Document {
            project,
            modified: mtime(&path),
            path,
            base: loaded.revision,
            locked,
            dirty: None,
            revision: 0,
            undo: Vec::new(),
            redo: Vec::new(),
        });
        self.notes = match Notes::open(self.document.as_ref().expect("project just opened").dir()) {
            Ok(notes) => notes,
            Err(error) => {
                self.notice(format!("Could not open saved notes: {error:#}"));
                Notes::unavailable()
            }
        };
        if self.notes.paused {
            self.right_tab = RightTab::Agent;
        }
        self.note_draft = Draft::default();
        self.comparison = None;
        self.shown_note = None;
        self.focus_note = false;
        self.texture_generation = None;
        self.preview_due = Some(Instant::now());
        self.queue_waveforms();
        Ok(())
    }

    fn invalidate_preview(&mut self) {
        self.playback.stop();
        if let Some(doc) = &self.document {
            if self
                .style_trial
                .as_ref()
                .is_some_and(|trial| trial.revision != doc.revision)
            {
                self.style_trial = None;
                self.texture = None;
            }
            let canvas = &doc.preview_project(self.style_trial.as_ref()).canvas;
            if !playback::matches_canvas(canvas, self.preview_size.map(|n| n as usize)) {
                self.texture = None;
                self.preview_size = playback::preview_size(canvas, 480);
                self.still_size = self.preview_size;
            }
        }
        self.preview_due = Some(Instant::now() + Duration::from_millis(100));
    }

    /// The playhead moved and the edit did not, so a picture still being drawn may finish and
    /// show; the next one is drawn at the newest time. An edit calls `invalidate_preview`.
    fn move_preview(&mut self) {
        if self.playback.playing {
            self.playback.stop();
        }
        self.preview_due.get_or_insert_with(Instant::now);
    }

    /// Requests the paused picture when it is due: the edit at the playhead, or while something is
    /// being dragged, what letting go would make of it: the frame a trimmed edge would leave, or
    /// an item in its new place on the picture.
    fn draw_still(&mut self, ctx: &egui::Context) {
        let Some(doc) = &self.document else { return };
        let dragging =
            self.timeline.scrubbing() || self.timeline.trim.is_some() || self.picture.dragging();
        let Some(mode) = self
            .playback
            .still_due(&mut self.preview_due, dragging, ctx)
        else {
            return;
        };
        let project = doc.preview_project(self.style_trial.as_ref());
        let changed = if let Some(trim) = &self.timeline.trim {
            trim_picture(project, trim)
        } else {
            self.picture.moving().and_then(|change| {
                let mut project = project.clone();
                ops::apply(&mut project, &change).ok()?;
                Some((project, self.playhead))
            })
        };
        let (project, at) = changed
            .as_ref()
            .map_or((project, self.playhead), |(project, at)| (project, *at));
        self.playback
            .request(project, doc.dir(), at, self.still_size, mode, ctx);
    }

    /// The picture on screen is the edit at the playhead.
    fn preview_current(&self) -> bool {
        self.preview_due.is_none() && self.texture_generation == Some(self.playback.generation())
    }

    /// Reads the sound and the pictures the timeline shows for files not read yet.
    fn queue_waveforms(&mut self) {
        if let Some(doc) = &self.document {
            for asset in &doc.project.assets {
                let path = doc.project.asset_path(doc.dir(), asset);
                // A missing file is named once by the missing-media banner, not by each reader.
                if !path.is_file() {
                    continue;
                }
                if asset.kind != AssetKind::Audio {
                    self.strips.read(self.epoch, &asset.id, path.clone());
                }
                if (asset.has_audio || asset.kind == AssetKind::Audio)
                    && self.wave_pending.insert(asset.id.clone())
                {
                    let _ = self.wave_tx.send((self.epoch, asset.id.clone(), path));
                }
            }
        }
    }

    fn configure_style(&mut self, name: String, dir: PathBuf) {
        let Some(doc) = &self.document else { return };
        if let Some((name, dir)) = self.services.configure_style(
            &self.workspace,
            doc.style_shot(self.epoch, self.playhead),
            name,
            dir,
        ) {
            self.apply_look(&name, &dir, &look::ApplyInput::default());
        }
    }

    fn try_style(&mut self, title: &str, skill: &Path, only: Option<&str>) {
        let Some(doc) = &self.document else { return };
        let Some(pack) = self.services.checked_style(skill) else {
            return;
        };
        match StyleTrial::new(
            &self.workspace,
            doc.style_shot(self.epoch, self.playhead),
            title,
            skill,
            pack,
            only,
        ) {
            Ok(trial) if trial.project == doc.project => {
                self.finish_style_trial(false);
                self.post_status(
                    StatusKind::Status,
                    format!("{} makes no change to this edit.", trial.title),
                );
            }
            Ok(trial) => {
                self.playhead = self.playhead.min(trial.project.duration());
                self.style_trial = Some(trial);
                self.texture = None;
                self.invalidate_preview();
            }
            Err(error) => self.notice(format!("Could not try {title}: {error:#}")),
        }
    }

    fn finish_style_trial(&mut self, apply: bool) {
        if apply && let Err(error) = self.reload_external(false) {
            self.notice(format!("Could not reload the project: {error:#}"));
            return;
        }
        let Some(trial) = self.style_trial.take() else {
            return;
        };
        if let Some(doc) = &self.document {
            self.playhead = self.playhead.min(doc.project.duration());
        }
        self.texture = None;
        self.invalidate_preview();
        if apply {
            if !self.services.same_card(&trial.skill, &trial.pack)
                || !trial.files_match(&self.workspace)
            {
                self.services.stale_style();
            } else if self.services.checked_style(&trial.skill).is_some() {
                self.apply(trial.changes);
            }
        }
    }

    /// Applies an installed skill's look as ops, so it is one undo step like any other edit.
    fn apply_look(&mut self, name: &str, skill_dir: &Path, input: &look::ApplyInput) {
        let Some(doc) = &self.document else {
            return;
        };
        let Some(pack) = self.services.checked_style(skill_dir) else {
            return;
        };
        match look::ops_for_with_input(
            &self.workspace,
            &doc.project,
            doc.dir(),
            skill_dir,
            &pack,
            input,
        ) {
            Ok(changes) => {
                self.finish_style_trial(false);
                self.apply(changes);
            }
            Err(error) => self.notice(format!("Could not apply {name}: {error:#}")),
        }
    }

    fn seek(&mut self, at: f64) {
        self.note_draft.drag = None;
        if let Some(doc) = &self.document {
            let project = doc.preview_project(self.style_trial.as_ref());
            self.playhead = project.canvas.snap(at).clamp(0.0, project.duration());
            self.timeline.reveal(self.playhead);
            self.move_preview();
        }
    }

    fn toggle_play(&mut self, ctx: &egui::Context) {
        if self.playback.playing {
            if let Some(at) = self.playback.position() {
                self.playhead = at;
            }
            self.invalidate_preview();
        } else if let Some(doc) = &self.document {
            self.note_draft.drag = None;
            self.picture.forget_press();
            let project = doc.preview_project(self.style_trial.as_ref());
            let duration = project.duration();
            if duration <= 0.0 {
                return;
            }
            if self.playhead >= duration {
                self.playhead = 0.0;
            }
            self.timeline.reveal(self.playhead);
            self.preview_due = None;
            self.playback.request(
                project,
                doc.dir(),
                self.playhead,
                self.preview_size,
                playback::Mode::Play,
                ctx,
            );
        }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if self.capture.is_none()
            && self.flow.is_none()
            && ctx.input(|input| input.events.contains(&egui::Event::WindowFocused(true)))
        {
            crate::motion::follow_system(ctx);
        }
        self.poll_documentary();
        self.poll_inbox_copy();
        self.poll_import();
        self.note_draft.poll();
        let reload = self.services.poll(ctx, &self.workspace);
        if self
            .style_trial
            .as_ref()
            .is_some_and(|trial| !self.services.same_card(&trial.skill, &trial.pack))
        {
            self.finish_style_trial(false);
            self.post_status(
                StatusKind::Warning,
                "The style changed. Preview cancelled; the edit is unchanged.",
            );
        }
        let generate_visible = self.document.is_some()
            && self.tab == Tab::Media
            && self.media_tab == MediaTab::Generate;
        self.services
            .generate_active(ctx, &self.workspace, generate_visible);
        if !self.drops.importing()
            && let Some((project, path)) = self.services.generate.imports.pop()
        {
            if let Some(doc) = self.document.as_ref().filter(|doc| {
                doc.path == project
                    || doc
                        .path
                        .canonicalize()
                        .ok()
                        .zip(project.canonicalize().ok())
                        .is_some_and(|(current, origin)| current == origin)
            }) {
                self.reveal_file = Some(path.clone());
                let imported = doc.project.assets.iter().any(|asset| {
                    doc.dir()
                        .join(&asset.path)
                        .canonicalize()
                        .ok()
                        .zip(path.canonicalize().ok())
                        .is_some_and(|(existing, generated)| existing == generated)
                });
                if !imported {
                    self.import_files(ctx, vec![path]);
                }
                self.media_tab = MediaTab::Files;
            } else {
                self.services.generate.message = Some("Finished file is in the workspace. Reopen its project and choose Show in Files.".into());
            }
        }
        if let Some((message, error)) = self.services.notice.take() {
            if error {
                self.notice(message);
            } else {
                self.post_status(StatusKind::Success, message);
            }
        }
        if reload {
            let reloaded = self.reload_external(true);
            self.finish_note(reloaded);
        }
        if !self.services.agent_busy {
            self.dispatch_note();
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
        while let Some((id, pictures)) = self.strips.next(self.epoch, ctx) {
            self.timeline.pictures.insert(id, pictures);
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
                    // A short speech audition ends too, but it isn't the end of the draft.
                    self.guide.watched |= self.document.as_ref().is_some_and(|doc| {
                        at >= doc.preview_project(self.style_trial.as_ref()).duration()
                    });
                    self.invalidate_preview();
                }
                playback::Event::Error(generation, error)
                    if generation == self.playback.generation() =>
                {
                    self.playback.stop();
                    // With media missing, the banner already says why nothing plays.
                    if !self
                        .missing
                        .as_ref()
                        .is_some_and(|(_, names)| !names.is_empty())
                    {
                        self.notice(error);
                    }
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
                && self.document.as_ref().is_some_and(|doc| {
                    playback::matches_canvas(
                        &doc.preview_project(self.style_trial.as_ref()).canvas,
                        size,
                    )
                })
            {
                self.texture_generation = Some(frame.generation);
                self.picture.boxes = frame.boxes;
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
            // Three seconds of playback finish the guide's "Play the draft" step.
            if at - self.playback.from >= 3.0 {
                self.guide.watched = true;
            }
            let before = self.playhead;
            self.playhead = self
                .document
                .as_ref()
                .map(|doc| at.min(doc.preview_project(self.style_trial.as_ref()).duration()))
                .unwrap_or(at);
            self.timeline.follow(before, self.playhead);
        }
        if self.last_poll.elapsed() >= RELOAD_EVERY {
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
        self.autosave(ctx);
        if std::mem::take(&mut self.resume) && !self.playback.playing {
            self.toggle_play(ctx);
        }
        self.poll_welcome();
        self.poll_listening();
        self.poll_sounds();
        self.poll_export();
        // The guide's last step stays done when Export starts over.
        if let Some(Ok(path)) = &self.export.result
            && self.export.test_range.is_none()
            && self
                .document
                .as_ref()
                .is_some_and(|doc| self.export.belongs_to(doc))
            && self.guide.exported.as_ref() != Some(path)
        {
            self.guide.exported = Some(path.clone());
        }
        ctx.request_repaint_after(if self.playback.playing {
            Duration::from_millis(16)
        } else if self.working() {
            Duration::from_millis(100)
        } else {
            // Workers wake the window. What is left is looking for edits made outside Studio.
            RELOAD_EVERY
        });
    }

    /// Something is running whose progress only this loop picks up.
    fn working(&self) -> bool {
        self.export.running
            || self.doc_work.is_some()
            || self.sample.is_some()
            || self.auto.is_some()
            || self.readiness.result.is_none()
            || self
                .probe
                .as_ref()
                .is_some_and(|(_, job)| job.result.is_none())
            || !self.services.styles_ready()
            || !self.services.agents_ready()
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

    /// S, Q and W: one undo step on the clips the playhead is over (see `timeline::cut_ops`).
    fn cut(&mut self, cut: Cut) {
        let Some(doc) = &self.document else {
            return;
        };
        let changes = crate::timeline::cut_ops(&doc.project, &self.selection, self.playhead, cut);
        if changes.is_empty() {
            self.post_status(
                StatusKind::Warning,
                "Nothing to cut here. Move the playhead onto a clip.",
            );
            return;
        }
        // The main track closes up behind a clip that loses its start, so what was under the
        // playhead is now at the cut before it.
        let start = match changes.as_slice() {
            [
                Op::Trim {
                    item,
                    start: Some(_),
                    ..
                },
            ] => doc
                .project
                .main()
                .items
                .iter()
                .find(|main| main.id == *item)
                .map(|main| main.start),
            _ => None,
        };
        if !self.apply(changes) {
            return;
        }
        if let Some(start) = start {
            self.seek(start);
        }
        // Both halves stay where the clip was, so a split has to be said as well as shown.
        if matches!(cut, Cut::Split) {
            let at = crate::timeline::fine_clock(self.playhead);
            self.post_status(StatusKind::Status, format!("Split at {at}."));
        }
    }
}

impl eframe::App for Studio {
    fn on_exit(&mut self) {
        self.services.stop_agent();
        self.save_at_exit();
    }

    /// A drop capture plays the system's part through the same input a real drop arrives in.
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        if self.capture.is_some() || self.flow.is_some() {
            capture::isolate_input(raw_input);
        }
        let aim = self
            .capture
            .as_ref()
            .and_then(Capture::drop_zone)
            .and_then(|zone| self.drop_aim(zone));
        if let Some(capture) = &mut self.capture {
            capture.feed(raw_input, aim);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.context.get_or_insert_with(|| ctx.clone());
        self.poll(&ctx);
        self.shortcuts(&ctx);
        // Draw both composers from the same tab snapshot when a click changes tabs mid-pass.
        let visible_right_tab = self.right_tab;
        self.status_bar(ui);
        if !self.expanded_preview {
            self.top_bar(ui);
        }
        if let Some(doc) = &self.document
            && !self.expanded_preview
        {
            egui::Panel::bottom(egui::Id::unique(("timeline", &doc.path)))
                // Opens tall enough for every track on a full-size window, but never takes more
                // than ~45% on small ones, so the preview stays the larger area (960x640 minimum).
                .default_size(
                    Timeline::panel_height(&doc.project)
                        .min((ui.available_height() * 0.45).max(140.0)),
                )
                .min_size(140.0)
                // A text zoom can shrink the viewport after the initial sizing pass.
                .max_size(
                    (ui.available_height() * 0.61)
                        .min(ui.available_height() - 235.0)
                        .max(140.0),
                )
                .frame(panel_frame(ui))
                .resizable(true)
                .show(ui, |ui| {
                    if let Some(doc) = &self.document {
                        let before = self.playhead;
                        let trimming = self.timeline.trim.clone();
                        self.timeline.highlight_range = if self.right_tab == RightTab::Agent
                            && self.note_draft.section.is_some()
                        {
                            self.note_draft
                                .at
                                .zip(self.note_draft.section.map(|s| s.until))
                        } else if self.tab == Tab::Captions && self.speech.open {
                            self.speech.range(doc.revision).map(|r| (r.from, r.to))
                        } else {
                            None
                        };
                        let changes = self.timeline.show(
                            ui,
                            &doc.project,
                            &mut self.selection,
                            &mut self.playhead,
                            &self.waveforms,
                            &self.notes,
                        );
                        if self.timeline.clicked_item() {
                            self.right_tab = RightTab::Inspector;
                        }
                        self.apply(changes);
                        if self.timeline.ask_selection {
                            self.ask_selection(&ctx);
                        } else if let Some(id) = self.timeline.take_clicked_note() {
                            self.note_action(notes::Action::Seek(id));
                        } else if self.playhead != before || self.timeline.trim != trimming {
                            self.note_draft.drag = None;
                            self.move_preview();
                        }
                    }
                });
            self.left_panel(ui);
            self.right_panel(ui, visible_right_tab);
        }
        if self.document.is_some() {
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
            self.configure_style(name, path);
        }
        if self.services.connections_window(&ctx, &self.workspace) {
            self.readiness = Job::spawn(|_| Ok(Readiness::check()));
        }
        let revision = self.document.as_ref().map(|doc| (self.epoch, doc.revision));
        if let Some((name, path, input)) =
            self.services.style_dialog(&ctx, &self.workspace, revision)
        {
            self.apply_look(&name, &path, &input);
        }
        self.shortcut_sheet(&ctx);
        self.export_dialog(&ctx);
        if self.caption_review.is_some() {
            self.caption_dialog(&ctx);
        } else if let Some(comparison) = &mut self.comparison {
            if comparison.show(&ctx) {
                self.comparison = None;
            }
        } else if !self.expanded_preview {
            // After the panels, so the hover layer knows where each drop zone is this frame.
            self.file_drops(&ctx);
        }
        if self.right_tab != visible_right_tab {
            ctx.request_repaint();
        }
        // Last, so a playhead moved this frame is drawn at once.
        self.draw_still(&ctx);
        let preview_current = self.preview_current();
        if let Some(capture) = &mut self.capture
            && !ctx.will_discard()
        {
            // With media missing, no preview frame or waveform will arrive; the banner is the shot.
            let preview_ready = self.document.is_none()
                || self
                    .missing
                    .as_ref()
                    .is_some_and(|(_, names)| !names.is_empty())
                || ((self.tab != Tab::Media
                    || self.media_tab != MediaTab::Footage
                    || self.footage.ready())
                    && (!self.services.higgsfield_connected()
                        || self.services.generate.capture_ready())
                    && !self.drops.importing()
                    && self.reveal_file.is_none()
                    && preview_current
                    && self.document.as_ref().is_some_and(|doc| {
                        self.texture.as_ref().is_some_and(|texture| {
                            playback::matches_canvas(&doc.project.canvas, texture.size())
                        })
                    })
                    && self
                        .wave_pending
                        .iter()
                        .all(|id| self.waveforms.contains_key(id))
                    && self.strips.idle());
            let agent_ready = self.services.agent_panel_ready();
            let assets_ready = self.comparison.as_ref().is_none_or(compare::Comparison::ready)
                && self.caption_review.as_ref().is_none_or(caption_review::Review::ready)
                && self.services.styles_ready()
                && self.services.library_previews_ready()
                && self.services.connections_ready()
                && !self
                    .projects
                    .iter()
                    .any(|card| matches!(card.thumbnail, Thumbnail::Loading))
                && (visible_right_tab != RightTab::Agent || agent_ready)
                // The welcome screen shows what the readiness check found.
                && self.readiness.result.is_some();
            // A drop capture waits for what the drop started: an import, a copy to the inbox,
            // the probe of the chosen recording and a preview of the result.
            let settled = !self.drops.importing()
                && self.inbox_copy.is_none()
                && self
                    .probe
                    .as_ref()
                    .is_none_or(|(_, job)| job.result.is_some())
                && (self.document.is_none() || preview_current);
            match capture.advance(
                &ctx,
                preview_ready && self.export.preview_ready(),
                assets_ready,
                Some(self.playhead),
                agent_ready,
                settled,
            ) {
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
        if !ctx.will_discard() {
            self.advance_flow(&ctx);
        }
        if ctx.input(|input| input.viewport().close_requested()) {
            self.close_requested(&ctx);
        }
        self.closing_dialog(&ctx);
        self.versions_window(&ctx);
        if !self.focus_note && !ctx.memory(|memory| memory.focused().is_some_and(prompt_widget)) {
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
        ui.spacing_mut().button_padding.x = 2.0;
        ui.spacing_mut().interact_size.x = 0.0;
        for (tab, title) in tabs {
            ui.selectable_value(selected, tab, title);
        }
    });
}

pub(crate) fn paint_texture(
    ui: &egui::Ui,
    rect: egui::Rect,
    texture: &egui::TextureHandle,
) -> egui::Rect {
    let size = texture.size_vec2();
    let scale = (rect.width() / size.x).min(rect.height() / size.y);
    let picture = egui::Rect::from_center_size(rect.center(), size * scale);
    ui.painter().image(
        texture.id(),
        picture,
        egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
        theme::IMAGE_TINT,
    );
    picture
}

/// The edit as `trim` would leave it, and the time of the frame at the trimmed edge: the first
/// one kept on the left, the last one on the right.
fn trim_picture(project: &Project, trim: &Op) -> Option<(Project, f64)> {
    let Op::Trim { item, start, .. } = trim else {
        return None;
    };
    let mut project = project.clone();
    ops::apply(&mut project, trim).ok()?;
    let item = project.item(item)?;
    let at = if start.is_some() {
        item.start
    } else {
        item.end() - 1.0 / project.canvas.fps
    };
    Some((project, at))
}

fn prompt_widget(id: egui::Id) -> bool {
    id == note_field()
}

pub(crate) fn pixmap_image(image: &tiny_skia::Pixmap) -> egui::ColorImage {
    egui::ColorImage::from_rgba_premultiplied(
        [image.width() as usize, image.height() as usize],
        image.data(),
    )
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

pub(crate) fn filename(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum InboxKind {
    Video,
    Audio,
    Image,
}

pub(crate) fn inbox_kind(path: &Path) -> Option<InboxKind> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    match extension.as_str() {
        "mp4" | "mov" | "mkv" | "webm" | "m4v" => Some(InboxKind::Video),
        "mp3" | "wav" | "m4a" | "aac" | "flac" | "ogg" | "aiff" => Some(InboxKind::Audio),
        "png" | "jpg" | "jpeg" | "webp" => Some(InboxKind::Image),
        _ => None,
    }
}

/// Videos and audio in inbox/, then pictures, each group sorted by name.
pub(crate) fn inbox_files(workspace: &Workspace) -> Vec<(PathBuf, InboxKind)> {
    let mut files: Vec<_> = std::fs::read_dir(workspace.inbox())
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .filter_map(|path| inbox_kind(&path).map(|kind| (path, kind)))
        .collect();
    files.sort_unstable_by(|(a, a_kind), (b, b_kind)| {
        (*a_kind == InboxKind::Image)
            .cmp(&(*b_kind == InboxKind::Image))
            .then_with(|| a.cmp(b))
    });
    files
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The whole editor without a window, on the copied project in `VEECUT_PLAY_PROJECT`, whose
    /// workspace needs its own `VEECUT_HOME`. Frames take real time, like a 60 Hz display.
    pub(super) struct Rig {
        pub(super) studio: Studio,
        pub(super) ctx: egui::Context,
        native: eframe::Frame,
        began: Instant,
    }

    impl Rig {
        fn open() -> Self {
            Self::on(PathBuf::from(
                std::env::var_os("VEECUT_PLAY_PROJECT").expect("project path"),
            ))
        }

        /// On the project file `path`, in its workspace's `projects/<name>/`.
        pub(super) fn on(path: PathBuf) -> Self {
            let studio = Studio::new(StudioOptions {
                workspace: path.ancestors().nth(3).unwrap().to_owned(),
                project: Some(path),
            })
            .unwrap();
            let ctx = egui::Context::default();
            theme::apply(&ctx);
            let mut rig = Self {
                studio,
                ctx,
                native: eframe::Frame::_new_kittest(),
                began: Instant::now(),
            };
            rig.settle();
            rig
        }

        pub(super) fn frame(
            &mut self,
            events: Vec<egui::Event>,
        ) -> Vec<egui::epaint::ClippedShape> {
            let output = self.ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1440.0, 900.0),
                    )),
                    time: Some(self.began.elapsed().as_secs_f64()),
                    events,
                    ..Default::default()
                },
                |ui| eframe::App::ui(&mut self.studio, ui, &mut self.native),
            );
            let shapes = output.shapes.clone();
            output.drop_without_applying_deltas();
            thread::sleep(Duration::from_millis(14));
            shapes
        }

        /// Runs until the picture on screen is the edit at the playhead.
        pub(super) fn settle(&mut self) {
            let start = Instant::now();
            loop {
                self.frame(vec![]);
                if self.studio.preview_current() {
                    break;
                }
                assert!(start.elapsed() < Duration::from_secs(30), "no picture");
            }
        }

        pub(super) fn key(&mut self, key: egui::Key) {
            let event = |pressed| egui::Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            };
            self.frame(vec![event(true), event(false)]);
        }

        pub(super) fn pointer(&mut self, pos: egui::Pos2, pressed: Option<bool>) {
            let mut events = vec![egui::Event::PointerMoved(pos)];
            events.extend(pressed.map(|pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }));
            self.frame(events);
        }

        /// Clicks the text `label`, in the timeline's panel or above it.
        pub(super) fn click(&mut self, label: &str, timeline: bool) {
            let shapes = self.frame(vec![]);
            let panel = self.studio.timeline.panel().unwrap();
            let pos = shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(t)
                        if t.galley.text() == label && (t.pos.y > panel.top()) == timeline =>
                    {
                        Some(egui::Rect::from_min_size(t.pos, t.galley.size()).center())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("no {label} on screen"));
            self.pointer(pos, Some(true));
            self.pointer(pos, Some(false));
        }

        pub(super) fn project(&self) -> &Project {
            &self.studio.document.as_ref().unwrap().project
        }
    }

    /// Drags across the ruler for three seconds at 60 Hz and counts the pictures that arrive.
    /// `VEECUT_HOME=<dir> VEECUT_PLAY_PROJECT=<copy>/project.json cargo test -p veecut-studio
    /// scrub_picture_rate -- --ignored --nocapture`
    #[test]
    #[ignore = "needs VEECUT_PLAY_PROJECT pointing at a copied project in its workspace"]
    fn scrub_picture_rate() {
        let mut rig = Rig::open();
        let tracks = rig.studio.timeline.tracks().unwrap();
        let at = |x: f32| egui::pos2(tracks.left() + x * tracks.width(), tracks.top() - 8.0);
        rig.pointer(at(0.05), Some(true));
        let (start, mut shown, mut pictures) = (Instant::now(), rig.studio.texture_generation, 0);
        while start.elapsed() < Duration::from_secs(3) {
            rig.pointer(at(0.05 + 0.85 * start.elapsed().as_secs_f32() / 3.0), None);
            if rig.studio.texture_generation != shown {
                shown = rig.studio.texture_generation;
                pictures += 1;
            }
        }
        println!(
            "{:.1} pictures per second while scrubbing",
            pictures as f64 / 3.0
        );
        rig.pointer(at(0.9), Some(false));
        let released = Instant::now();
        rig.settle();
        println!(
            "exact picture {:.0} ms after release",
            released.elapsed().as_secs_f64() * 1e3
        );
    }

    /// Presses the real keys and buttons on the bundled sample's first edit, whose title and
    /// captions lie over the main clips.
    #[test]
    #[ignore = "needs VEECUT_PLAY_PROJECT pointing at a copy of the edited sample"]
    fn cutting_keys_and_buttons_keep_titles_and_captions() {
        use egui::Key;
        let mut rig = Rig::open();
        let original = rig.project().clone();
        let count = |project: &Project, kind: TrackKind| -> usize {
            let tracks = project.tracks.iter().filter(|track| track.kind == kind);
            tracks.map(|track| track.items.len()).sum()
        };
        let one_step = |rig: &mut Rig, what: &str| {
            assert_eq!(rig.studio.notices.first_error(), None, "{what}");
            let doc = rig.studio.document.as_ref().unwrap();
            assert_eq!(doc.undo.len(), 1, "{what} is one undo step");
            rig.studio.undo(false);
            assert_eq!(*rig.project(), original, "{what} undone");
        };
        for (key, at) in [(Key::Q, 1.5), (Key::W, 1.5), (Key::Q, 4.0)] {
            rig.studio.seek(at);
            rig.key(key);
            let what = format!("{key:?} at {at}");
            assert!(
                rig.project().duration() < original.duration() - 0.5,
                "{what}"
            );
            assert_eq!(count(rig.project(), TrackKind::Main), 5, "{what}");
            assert_eq!(count(rig.project(), TrackKind::Text), 1, "{what}");
            let start = if at < 2.0 {
                0.0
            } else {
                original.main().items[1].start
            };
            let want = if key == Key::Q { start } else { at };
            assert!((rig.studio.playhead - want).abs() < 0.02, "{what}");
            one_step(&mut rig, &what);
        }
        for button in [false, true] {
            rig.studio.seek(1.5);
            if button {
                rig.click("Split", true);
            } else {
                rig.key(Key::S);
            }
            assert_eq!(count(rig.project(), TrackKind::Main), 6);
            for kind in [TrackKind::Text, TrackKind::Captions, TrackKind::Audio] {
                assert_eq!(
                    count(rig.project(), kind),
                    count(&original, kind),
                    "{kind:?}"
                );
            }
            one_step(&mut rig, "Split");
        }
        let clip = &original.main().items[1];
        let captions = original
            .tracks
            .iter()
            .find(|t| t.kind == TrackKind::Captions);
        let caption = captions
            .unwrap()
            .items
            .iter()
            .find(|item| item.start >= clip.start && item.end() <= clip.end())
            .unwrap();
        for button in [false, true] {
            // The key's order came from a hash set, so one try proves little.
            for _ in 0..4 {
                rig.studio.selection = [clip.id.clone(), caption.id.clone()].into();
                if button {
                    rig.click("Delete", true);
                } else {
                    rig.key(Key::Delete);
                }
                assert!(rig.project().item(&clip.id).is_none(), "button {button}");
                assert!(rig.project().item(&caption.id).is_none(), "button {button}");
                one_step(&mut rig, "Delete");
            }
        }
    }

    #[test]
    #[ignore = "needs VEECUT_PLAY_PROJECT pointing at a copy of the edited sample"]
    fn a_group_is_deleted_or_duplicated_as_one_step_from_the_inspector() {
        let mut rig = Rig::open();
        rig.studio.right_tab = RightTab::Inspector;
        let original = rig.project().clone();
        let ids = [0, 1].map(|n| original.main().items[n].id.clone());
        for (label, clips) in [("Delete", 3), ("Duplicate", 7)] {
            rig.studio.selection = ids.clone().into();
            rig.frame(vec![]);
            // The timeline toolbar has a Delete of its own.
            rig.click(label, false);
            assert_eq!(rig.project().main().items.len(), clips, "{label}");
            assert_eq!(rig.studio.document.as_ref().unwrap().undo.len(), 1);
            rig.studio.undo(false);
            assert_eq!(*rig.project(), original);
        }
    }

    /// Another program cuts a second out while the edit plays.
    #[test]
    #[ignore = "needs VEECUT_PLAY_PROJECT pointing at a copy of the edited sample, and sound"]
    fn an_outside_edit_lands_marked_and_playback_goes_on() {
        let mut rig = Rig::open();
        // SAFETY: a silent run; nothing reads the environment at the same time.
        unsafe { std::env::set_var("VEECUT_STUDIO_FLOW", "1") };
        let original = rig.project().clone();
        let path = rig.studio.document.as_ref().unwrap().path.clone();
        rig.studio.seek(6.0);
        rig.key(egui::Key::Space);
        let start = Instant::now();
        while rig.studio.playhead < 6.5 {
            assert!(start.elapsed() < Duration::from_secs(20), "no playback");
            rig.frame(vec![]);
        }
        let mut edited = original.clone();
        ops::apply(&mut edited, &Op::CutRange { from: 1.0, to: 2.0 }).unwrap();
        edited.save(&path).unwrap();
        let before = rig.studio.playhead;
        while *rig.project() == original {
            assert!(start.elapsed() < Duration::from_secs(20), "no reload");
            rig.frame(vec![]);
        }
        let landed = Instant::now();
        // The same words go on, a second earlier in the edit.
        assert!(rig.studio.playback.playing, "playback stopped");
        assert!(rig.studio.playhead < before + 0.6 - 1.0 + 0.1);
        assert_eq!(rig.studio.timeline.first_change(rig.project()), Some(1.0));
        while rig.studio.playhead < before {
            assert!(
                landed.elapsed() < Duration::from_secs(10),
                "playback did not go on"
            );
            rig.frame(vec![]);
        }
        let status = |rig: &mut Rig| {
            let shapes = rig.frame(vec![]);
            shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::Text(t) if t.galley.text().starts_with("Outside Studio: Length"))
            })
        };
        assert!(status(&mut rig));
        // An edit made here takes the marks and their message away.
        rig.studio.undo(false);
        assert_eq!(*rig.project(), original);
        assert!(!status(&mut rig) && rig.studio.timeline.first_change(&original).is_none());
        original.save(&path).unwrap();
        // SAFETY: as above; another test in this process opens a project.
        unsafe { std::env::remove_var("VEECUT_STUDIO_FLOW") };
    }

    /// A note ends as `poll` ends it, without an agent running: the file changed and the run is
    /// done. The status bar names the agent, and its buttons work.
    #[test]
    #[ignore = "needs VEECUT_PLAY_PROJECT pointing at a copy of the edited sample"]
    fn a_finished_note_names_its_agent_and_can_be_shown_and_undone() {
        use crate::notes::{Draft, State};
        use veecut_engine::agent::AgentKind;
        let mut rig = Rig::open();
        let original = rig.project().clone();
        let (path, dir) = {
            let doc = rig.studio.document.as_ref().unwrap();
            (doc.path.clone(), doc.dir().to_owned())
        };
        let marker = veecut_engine::project::Marker {
            at: 0.0,
            note: "Cut the pause".into(),
            done: false,
            region: None,
            items: Vec::new(),
        };
        let (agent, model) = (AgentKind::Claude, Default::default());
        let id = rig
            .studio
            .notes
            .enqueue(
                &dir,
                &original,
                marker,
                None,
                false,
                agent,
                model,
                &Draft::default(),
            )
            .unwrap();
        let note = rig.studio.notes.get(id).unwrap().clone();
        original.save(&note.before(&dir)).unwrap();
        rig.studio
            .notes
            .transition(&dir, id, State::Working, None, None)
            .unwrap();
        let mut edited = original.clone();
        ops::apply(&mut edited, &Op::CutRange { from: 4.5, to: 5.5 }).unwrap();
        edited.save(&path).unwrap();
        let reloaded = rig.studio.reload_external(true);
        rig.studio.finish_note(reloaded);
        let line = format!("{}: Length 0:18 to 0:17", agent.label());
        let named = |rig: &mut Rig| {
            let shapes = rig.frame(vec![]);
            shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::Text(t) if t.galley.text().starts_with(&line))
            })
        };
        assert!(named(&mut rig));
        rig.click("Show", true);
        assert!((rig.studio.playhead - 4.5).abs() < 0.02);
        assert!(named(&mut rig), "looking at the change keeps its message");
        rig.click("Undo", true);
        assert_eq!(rig.project().tracks, original.tracks);
        assert_eq!(rig.studio.notes.get(id).unwrap().state, State::Undone);
        assert!(!named(&mut rig));
        assert_eq!(rig.studio.timeline.first_change(rig.project()), None);
        rig.studio.notes.remove(&dir, id).unwrap();
        original.save(&path).unwrap();
    }

    #[test]
    #[ignore = "needs VEECUT_PLAY_PROJECT pointing at a copy of the edited sample"]
    fn escape_cancels_a_drag_before_anything_else() {
        let mut rig = Rig::open();
        let original = rig.project().clone();
        let first = &original.main().items[0];
        let row = rig.studio.timeline.row_span(&original, 0).unwrap();
        let edge = egui::pos2(
            rig.studio.timeline.x_at(first.end()).unwrap() - 2.0,
            row.center(),
        );
        rig.pointer(edge, Some(true));
        rig.pointer(edge - egui::vec2(60.0, 0.0), None);
        assert!(rig.studio.timeline.trim.is_some());
        rig.key(egui::Key::Escape);
        assert_eq!(
            rig.studio.selection.len(),
            1,
            "the selection stays for the next Escape"
        );
        rig.pointer(edge - egui::vec2(80.0, 0.0), Some(false));
        assert_eq!(*rig.project(), original);
        assert!(rig.studio.document.as_ref().unwrap().undo.is_empty());
        rig.settle();
        rig.key(egui::Key::Escape);
        assert!(rig.studio.selection.is_empty());
    }

    /// Ten seconds of video that no test decodes.
    fn test_asset() -> veecut_engine::project::Asset {
        veecut_engine::project::Asset {
            id: "asset-1".into(),
            path: "a.mp4".into(),
            kind: AssetKind::Video,
            role: veecut_engine::project::AssetRole::Source,
            duration: 10.0,
            width: 1920,
            height: 1080,
            fps: 30.0,
            has_audio: true,
        }
    }

    #[test]
    fn a_trim_shows_the_first_or_the_last_frame_the_edge_would_leave() {
        let mut project = Project::new("Trim", VideoKind::default(), Canvas::vertical());
        project.assets.push(test_asset());
        for (id, start) in [("clip-1", 0.0), ("clip-2", 4.0)] {
            let clip = Clip::new("asset-1", start);
            project
                .main_mut()
                .items
                .push(Item::new(id, start, 4.0, ItemBody::Clip(clip)));
        }
        let frame = 1.0 / project.canvas.fps;
        let trim = |start, end| Op::Trim {
            item: "clip-2".into(),
            start,
            end,
        };
        // The main track closes up, so the clip still starts at its cut, on a later source frame.
        let (edit, at) = trim_picture(&project, &trim(Some(5.0), None)).unwrap();
        assert!((at - 4.0).abs() < 1e-6, "{at}");
        assert_eq!(edit.item("clip-2").unwrap().clip().unwrap().src_in, 5.0);
        let (edit, at) = trim_picture(&project, &trim(None, Some(7.0))).unwrap();
        assert!((at - (7.0 - frame)).abs() < 1e-6, "{at}");
        assert!((edit.duration() - 7.0).abs() < 1e-6);
        assert_eq!(project.duration(), 8.0, "only a copy is trimmed");
        assert!(trim_picture(&project, &trim(Some(8.0), None)).is_none());
    }

    #[test]
    fn inbox_lists_audio_and_video_before_pictures() {
        let temp = tempfile::tempdir().unwrap();
        let workspace = Workspace {
            root: temp.path().into(),
        };
        let inbox = workspace.inbox();
        std::fs::create_dir(&inbox).unwrap();
        for name in ["z.wav", "a.jpg", "c.mp4", "b.PNG", "d.txt", "e.aac"] {
            std::fs::write(inbox.join(name), b"").unwrap();
        }
        let names: Vec<_> = inbox_files(&workspace)
            .iter()
            .map(|(path, _)| filename(path))
            .collect();
        assert_eq!(names, ["c.mp4", "e.aac", "z.wav", "a.jpg", "b.PNG"]);
    }
}
