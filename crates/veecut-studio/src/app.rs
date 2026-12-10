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
    recipes::ExplainerMotion,
    render,
    workspace::Workspace,
};

use crate::{
    StudioOptions,
    capture::{self, Capture},
    inspector,
    notes::{self, Draft, Notes},
    playback::{self, Playback},
    services::{Services, StyleTrial},
    theme,
    timeline::Timeline,
};

#[path = "bars.rs"]
mod bars;
#[path = "document.rs"]
mod document;
#[path = "documentary.rs"]
mod documentary;
#[path = "drops.rs"]
mod drops;
#[path = "export.rs"]
mod export;
#[path = "footage_panel.rs"]
mod footage_panel;
#[path = "library.rs"]
mod library;
#[path = "note_flow.rs"]
mod note_flow;
#[path = "preview.rs"]
mod preview;
#[path = "shortcuts.rs"]
mod shortcuts;
#[path = "welcome.rs"]
mod welcome;

use bars::{Notices, StatusKind};
use document::{Document, mtime};
use export::Export;
use welcome::{AutoEdit, AutoMessage, ProjectCard, Thumbnail, project_cards};

// Unpinned review records stay off the timeline and survive ripple cuts.
pub(crate) const AUTO_REVIEW_AT: f64 = -1.0;
pub(crate) const AUTO_REVIEW_PREFIX: &str = "Auto-edit review: ";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

impl RightTab {
    fn prompt_id(self) -> egui::Id {
        egui::Id::new(match self {
            Self::Inspector => AGENT_PROMPT_ID,
            Self::Agent => NOTE_PROMPT_ID,
        })
    }
}

pub(super) const AGENT_PROMPT_ID: &str = "agent_top_prompt";
pub(super) const NOTE_PROMPT_ID: &str = "agent_side_prompt";

const MEDIA_EXTENSIONS: &[&str] = &[
    "mp4", "mov", "mkv", "webm", "m4v", "mp3", "wav", "m4a", "aac", "flac", "ogg", "aiff", "png",
    "jpg", "jpeg", "webp",
];

type CardJob = (PathBuf, Option<SystemTime>);
type CardResult = (PathBuf, Option<SystemTime>, Option<tiny_skia::Pixmap>);
type InboxCopy = mpsc::Receiver<Vec<Result<(PathBuf, InboxKind), String>>>;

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
    style_trial: Option<StyleTrial>,
    texture_generation: Option<u64>,
    preview_due: Option<Instant>,
    preview_size: [u32; 2],
    last_poll: Instant,
    notices: Notices,
    last_reload_error: Option<String>,
    autosave_failed: bool,
    services: Services,
    notes: Notes,
    note_draft: Draft,
    shown_note: Option<u64>,
    focus_note: bool,
    export: Export,
    waveforms: HashMap<String, Vec<f32>>,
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
            style_trial: None,
            texture_generation: None,
            preview_due: None,
            preview_size: [270, 480],
            last_poll: Instant::now(),
            notices: Notices::default(),
            last_reload_error: None,
            autosave_failed: false,
            services,
            notes: Notes::default(),
            note_draft: Draft::default(),
            shown_note: None,
            focus_note: false,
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
            if let Ok(dialog) = std::env::var("VEECUT_STUDIO_DIALOG") {
                anyhow::ensure!(dialog == "export", "VEECUT_STUDIO_DIALOG must be export");
                anyhow::ensure!(
                    studio.document.is_some(),
                    "VEECUT_STUDIO_DIALOG=export needs an open project"
                );
                studio.open_export();
            }
            if let Ok(message) = std::env::var("VEECUT_STUDIO_ERROR") {
                studio.notice(message);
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
        let project = Project::load(&path)?;
        project.validate()?;
        self.services.project_opened(&self.workspace, &path);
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
        self.style_trial = None;
        self.document = Some(Document {
            project,
            modified: mtime(&path),
            path,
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

    fn try_style(&mut self, name: &str, skill: &Path) {
        let Some(doc) = &self.document else { return };
        match StyleTrial::new(
            &self.workspace,
            &doc.project,
            doc.dir(),
            doc.revision,
            name,
            skill,
        ) {
            Ok(trial) => {
                self.playhead = self.playhead.min(trial.project.duration());
                self.style_trial = Some(trial);
                self.texture = None;
                self.invalidate_preview();
            }
            Err(error) => self.notice(format!("Could not try {name}: {error:#}")),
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
            self.apply(trial.changes);
        }
    }

    /// Applies an installed skill's look as ops, so it is one undo step like any other edit.
    fn apply_look(&mut self, name: &str, skill_dir: &Path, input: &look::ApplyInput) {
        let Some(doc) = &self.document else {
            return;
        };
        match look_ops(&self.workspace, &doc.project, doc.dir(), skill_dir, input) {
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
            self.note_draft.drag = None;
            let project = doc.preview_project(self.style_trial.as_ref());
            let duration = project.duration();
            if duration <= 0.0 {
                return;
            }
            if self.playhead >= duration {
                self.playhead = 0.0;
            }
            self.preview_due = None;
            self.playback.request(
                project,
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
        self.note_draft.poll();
        let reload = self.services.poll(ctx);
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
                    self.invalidate_preview();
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
                && self.document.as_ref().is_some_and(|doc| {
                    playback::matches_canvas(
                        &doc.preview_project(self.style_trial.as_ref()).canvas,
                        size,
                    )
                })
            {
                self.texture_generation = Some(frame.generation);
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
                .map(|doc| at.min(doc.preview_project(self.style_trial.as_ref()).duration()))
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
        self.autosave();
        if self.preview_due.is_some_and(|due| Instant::now() >= due) {
            self.preview_due = None;
            if let Some(doc) = &self.document {
                self.playback.request(
                    doc.preview_project(self.style_trial.as_ref()),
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

    fn right_panel(&mut self, ui: &mut egui::Ui, visible_tab: RightTab) {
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
                            match visible_tab {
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
                                    if std::mem::take(&mut self.focus_note) {
                                        ui.memory_mut(|memory| {
                                            memory.request_focus(RightTab::Agent.prompt_id())
                                        });
                                    }
                                    let (send, action) = self.services.agent_panel(
                                        ui,
                                        &doc.project,
                                        self.playhead,
                                        &self.selection,
                                        self.export.running,
                                        &self.notes,
                                        &mut self.note_draft,
                                    );
                                    if let Some(action) = action {
                                        self.note_action(action);
                                    }
                                    if send {
                                        self.run_agent(ui.ctx());
                                    }
                                }
                            }
                        }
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
        // Draw both composers from the same tab snapshot when a click changes tabs mid-pass.
        let visible_right_tab = self.right_tab;
        self.status_bar(ui);
        self.top_bar(ui);
        if let Some(doc) = &self.document {
            egui::Panel::bottom(egui::Id::new(("timeline", &doc.path)))
                // Opens tall enough for every track on a full-size window, but never takes more
                // than ~45% on small ones, so the preview stays the larger area (960x640 minimum).
                .default_size(
                    Timeline::panel_height(&doc.project)
                        .min((ui.available_height() * 0.45).max(140.0)),
                )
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
                            &self.notes,
                        );
                        if self.timeline.clicked_item() {
                            self.right_tab = RightTab::Inspector;
                        }
                        self.apply(changes);
                        if let Some(id) = self.timeline.take_clicked_note() {
                            self.note_action(notes::Action::Seek(id));
                        } else if self.playhead != before {
                            self.note_draft.drag = None;
                            self.invalidate_preview();
                        }
                    }
                });
            self.left_panel(ui);
            self.right_panel(ui, visible_right_tab);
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
        let revision = self.document.as_ref().map(|doc| (self.epoch, doc.revision));
        if let Some((name, path, input)) = self.services.style_dialog(&ctx, revision) {
            self.apply_look(&name, &path, &input);
        }
        self.shortcut_sheet(&ctx);
        self.export_dialog(&ctx);
        if self.right_tab != visible_right_tab {
            ctx.request_repaint();
        }
        if let Some(capture) = &mut self.capture
            && !ctx.will_discard()
        {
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
            let assets_ready = self.services.styles_ready()
                && (self.tab != Tab::Styles || self.services.style_previews_ready())
                && !self
                    .projects
                    .iter()
                    .any(|card| matches!(card.thumbnail, Thumbnail::Loading))
                && (visible_right_tab != RightTab::Agent || agent_ready);
            match capture.advance(
                &ctx,
                preview_ready,
                assets_ready,
                Some(self.playhead),
                agent_ready,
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
        ui.spacing_mut().button_padding.x = 4.0;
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

fn prompt_widget(id: egui::Id) -> bool {
    id == egui::Id::new(AGENT_PROMPT_ID) || id == egui::Id::new(NOTE_PROMPT_ID)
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

fn look_ops(
    ws: &Workspace,
    project: &Project,
    project_dir: &Path,
    skill_dir: &Path,
    input: &look::ApplyInput,
) -> Result<Vec<Op>> {
    let pack = look::load(skill_dir)?;
    look::ops_for_with_input(ws, project, project_dir, skill_dir, &pack, input)
}

#[cfg(test)]
mod tests {
    use super::*;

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
