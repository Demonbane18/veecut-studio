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
    look,
    ops::{self, Op},
    project::*,
    render,
    workspace::Workspace,
};

use crate::{
    StudioOptions, inspector,
    notes::{self, Draft, Notes},
    playback::{self, Playback},
    services::{Card, Services, StyleTrial},
    strips, theme,
    timeline::{self, Copied, Cut, Timeline},
};

#[path = "ask.rs"]
mod ask;
#[path = "bars.rs"]
mod bars;
#[path = "browse/mod.rs"]
mod browse;
#[path = "caption_review.rs"]
mod caption_review;
#[path = "capture.rs"]
pub(crate) mod capture;
#[path = "clip_tools.rs"]
mod clip_tools;
#[path = "closing.rs"]
mod closing;
#[path = "compare.rs"]
mod compare;
#[path = "document.rs"]
mod document;
#[path = "documentary.rs"]
mod documentary;
#[path = "drops.rs"]
mod drops;
#[path = "export.rs"]
pub(crate) mod export;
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
#[path = "toasts.rs"]
mod toasts;
#[path = "tools.rs"]
mod tools;
#[path = "versions.rs"]
mod versions;
#[path = "welcome/mod.rs"]
pub(crate) mod welcome;

use ask::note_field;
use bars::Menus;
pub(crate) use browse::audio::sound_name;
use browse::{Browse, Tab, captions, looks, media};
use capture::Capture;
use document::{Document, mtime};
use export::Export;
use side_panel::PanelSize;
use toasts::{Notices, StatusKind};
pub(crate) use welcome::ago;
use welcome::{Job, ProjectCard, Readiness, Start, Thumbnail, on_card, project_cards};

// Unpinned auto-edit records stay off the timeline and survive ripple cuts: review notes for a
// person to check, and summary lines saying what the recipe did.
pub(crate) const AUTO_REVIEW_AT: f64 = -1.0;
#[cfg(test)]
pub(crate) const AUTO_REVIEW_PREFIX: &str = "Auto-edit review: ";
pub(crate) const AUTO_SUMMARY_PREFIX: &str = "Auto-edit summary: ";

const MEDIA_EXTENSIONS: &[&str] = &[
    "mp4", "mov", "mkv", "webm", "m4v", "mp3", "wav", "m4a", "aac", "flac", "ogg", "aiff", "png",
    "jpg", "jpeg", "webp",
];

/// How often to look for edits an agent or the command line made to the open project.
const RELOAD_EVERY: Duration = Duration::from_millis(500);

type CardJob = (PathBuf, Option<SystemTime>);
type CardResult = (PathBuf, Option<SystemTime>, Option<egui::ColorImage>);

type WaveJob = (u64, String, PathBuf);
type WaveResult = (u64, String, PathBuf, Result<Vec<f32>, String>);

pub(crate) struct Studio {
    workspace: Workspace,
    document: Option<Document>,
    /// (asset id, file name) of media the open project cannot find, for (project folder,
    /// revision, two-second tick): files moved or restored outside Studio show within a tick.
    missing: Option<((PathBuf, u64, u64), Vec<(String, String)>)>,
    selection: HashSet<String>,
    browse: Browse,
    ask: ask::Ask,
    menus: Menus,
    caption_review: Option<caption_review::Review>,
    clipboard: Copied,
    shortcuts_open: bool,
    expanded_preview: bool,
    safe_guide: bool,
    timeline: Timeline,
    /// The height the timeline's card was given, and the room there was then.
    timeline_size: Option<(f32, f32)>,
    playhead: f64,
    /// Where a finished draft greets with a picture. Play starts at the beginning from there.
    greets: Option<f64>,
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
    /// When that was.
    save_tried: Instant,
    services: Services,
    notes: Notes,
    note_draft: Draft,
    comparison: Option<compare::Comparison>,
    export: Export,
    waveforms: HashMap<String, Vec<f32>>,
    strips: strips::Reader,
    /// The file each waveform was asked for. After an undo or a swap an id can be of another one.
    wave_files: HashMap<String, PathBuf>,
    wave_tx: mpsc::Sender<WaveJob>,
    wave_rx: mpsc::Receiver<WaveResult>,
    epoch: u64,
    projects: Vec<ProjectCard>,
    card_tx: mpsc::Sender<CardJob>,
    card_rx: mpsc::Receiver<CardResult>,
    start: Start,
    footage: footage_panel::FootagePanel,
    doc_work: Option<documentary::Work>,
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
    /// What this computer has for a first cut, checked once at startup.
    readiness: Job<Readiness>,
    /// Projects the last first cut made, marked New on their cards.
    new_projects: HashSet<PathBuf>,
    guide: guide::Guide,
    drops: drops::Drops,
    clip_tools: clip_tools::ClipTools,
    songs: timeline::beats::Reader,
    inspector: inspector::Inspector,
}

/// The loudest sample of every hundredth of a second, for a waveform. It is read ten minutes at a
/// time, because a recording of some hours would fill the memory.
fn peaks(path: &Path) -> Result<Vec<f32>> {
    const RATE: u32 = 8_000;
    const PART: usize = 600;
    let mut peaks = Vec::new();
    for part in 0.. {
        let from = (part * PART) as f64;
        let range = Some((from, from + PART as f64));
        let pcm = veecut_engine::media::pcm_mono(path, RATE, range)?;
        let loudest = |chunk: &[f32]| chunk.iter().fold(0.0_f32, |peak, s| peak.max(s.abs()));
        peaks.extend(pcm.chunks(RATE as usize / 100).map(loudest));
        // A full part can be some samples short.
        if pcm.len() < (PART - 1) * RATE as usize {
            break;
        }
        peaks.resize((part + 1) * PART * 100, 0.0);
    }
    Ok(peaks)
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
                let result = peaks(&path).map_err(|error| {
                    format!("Could not read the sound of {}: {error:#}", filename(&path))
                });
                if wave_results.send((epoch, id, path, result)).is_err() {
                    break;
                }
                crate::wake();
            }
        });
        let projects = if opts.project.is_none() {
            project_cards(&workspace, &HashSet::new())?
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
                    let [width, height] = playback::preview_size(&project.canvas, 480);
                    render::render_frame(&project, &path, project.duration() / 3.0, width, height)
                        .ok()
                        .map(on_card)
                })();
                if card_results.send((path, modified, thumbnail)).is_err() {
                    break;
                }
                crate::wake();
            }
        });
        let start = Start::new(&workspace);
        let songs = timeline::beats::Reader::start(workspace.clone());
        let mut studio = Self {
            workspace,
            document: None,
            missing: None,
            selection: HashSet::new(),
            browse: Browse::default(),
            ask: ask::Ask::default(),
            menus: Menus::default(),
            caption_review: None,
            clipboard: Copied::default(),
            shortcuts_open: false,
            expanded_preview: false,
            safe_guide: false,
            timeline: Timeline::default(),
            timeline_size: None,
            playhead: 0.0,
            greets: None,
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
            save_tried: Instant::now(),
            services,
            notes: Notes::default(),
            note_draft: Draft::default(),
            comparison: None,
            export: Export::default(),
            waveforms: HashMap::new(),
            strips: strips::Reader::start(),
            wave_files: HashMap::new(),
            wave_tx,
            wave_rx,
            epoch: 0,
            projects,
            card_tx,
            card_rx,
            start,
            footage: footage_panel::FootagePanel::default(),
            doc_work: None,
            source_reasons: HashMap::new(),
            closing: None,
            quit_anyway: false,
            unsaved: None,
            versions: None,
            context: None,
            capture: None,
            flow: None,
            readiness: Job::spawn(|_| Ok(Readiness::check())),
            new_projects: HashSet::new(),
            guide: guide::Guide::load(),
            drops: drops::Drops::default(),
            clip_tools: clip_tools::ClipTools::default(),
            songs,
            inspector: inspector::Inspector::default(),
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
                "VeeCut closed unexpectedly last time. Help has a way to report it.",
            );
        }
        studio.flow = flow::Flow::from_env()?;
        if studio.flow.is_some() {
            anyhow::ensure!(
                studio.document.is_none() && studio.workspace.list_projects()?.is_empty(),
                "VEECUT_STUDIO_FLOW needs a workspace without projects"
            );
        }
        studio.capture =
            Capture::from_env(studio.document.as_ref().map(|doc| doc.project.duration()))?;
        if studio.capture.is_some() {
            studio.set_scene()?;
        }
        Ok(studio)
    }

    fn refresh_projects(&mut self) {
        match project_cards(&self.workspace, &self.new_projects) {
            Ok(cards) => self.projects = cards,
            Err(error) => self.notice(format!("Could not list projects: {error:#}")),
        }
    }

    fn open_project(&mut self, path: PathBuf) -> Result<()> {
        self.finish_typing();
        self.save_to_leave()?;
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
        self.services.project_opened();
        self.playback.stop();
        self.guide = guide::Guide::new(self.guide.on);
        self.export.resume = false;
        self.export.open = false;
        self.export.history = None;
        self.export.close_section();
        self.notices.clear_status();
        self.selection.clear();
        self.browse.media.reopen();
        self.browse.looks.reopen();
        self.browse.audio.reopen();
        self.browse.captions.reopen();
        self.caption_review = None;
        self.expanded_preview = false;
        self.clipboard = Copied::default();
        self.waveforms.clear();
        self.wave_files.clear();
        self.epoch += 1;
        self.texture = None;
        self.picture = picture::Picture::default();
        self.inspector = inspector::Inspector::default();
        self.preview_size = playback::preview_size(&project.canvas, 480);
        self.still_size = self.preview_size;
        let snapping = self.timeline.snapping;
        self.timeline = Timeline::default();
        self.timeline.snapping = snapping;
        self.timeline.fit_zoom();
        self.timeline_size = None;
        self.greets = None;
        self.ask = ask::Ask::default();
        self.menus = Menus::default();
        // A first cut comes with what to do next.
        let folder = path.parent();
        self.menus.steps = self.guide.on
            && self
                .new_projects
                .iter()
                .any(|made| made.canonicalize().ok().as_deref() == folder);
        self.autosave_failed = false;
        self.last_reload_error = None;
        self.playhead = 0.0;
        self.style_trial = None;
        if let Some(field) = &locked {
            self.notice(document::locked_message(field));
        }
        self.unsaved = closing::Unsaved::find(&path, &project);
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
                self.notice(format!("Could not open the earlier requests: {error:#}"));
                Notes::unavailable()
            }
        };
        self.note_draft = Draft::default();
        self.comparison = None;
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
            let draft = self.picture.draft(project);
            (!draft.is_empty())
                .then(|| {
                    let mut project = project.clone();
                    ops::apply_all(&mut project, &draft).ok()?;
                    Some((project, self.playhead))
                })
                .flatten()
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

    /// Reads the sound, the beats and the pictures the timeline shows for files not read yet.
    fn queue_waveforms(&mut self) {
        if let Some(doc) = &self.document {
            // Only what the timeline shows: reading every listed file held gigabytes of
            // pictures in a project with a few hundred.
            let tracks = doc.project.tracks.iter().flat_map(|track| &track.items);
            let shown: HashSet<&str> = tracks
                .filter_map(|item| Some(item.clip()?.asset.as_str()))
                .collect();
            let beats = &mut self.timeline.beats;
            self.songs.read(self.epoch, &doc.project, doc.dir(), beats);
            for asset in &doc.project.assets {
                if !shown.contains(asset.id.as_str()) {
                    continue;
                }
                let path = doc.project.asset_path(doc.dir(), asset);
                // A missing file is named once by the missing-media banner, not by each reader.
                if !path.is_file() {
                    continue;
                }
                if asset.kind != AssetKind::Audio && self.strips.read(self.epoch, &asset.id, &path)
                {
                    self.timeline.pictures.remove(&asset.id);
                    self.timeline.cards.remove(&asset.id);
                }
                if (asset.has_audio || asset.kind == AssetKind::Audio)
                    && self.wave_files.get(&asset.id) != Some(&path)
                {
                    self.waveforms.remove(&asset.id);
                    self.wave_files.insert(asset.id.clone(), path.clone());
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
            let greets = self.greets.take() == Some(self.playhead);
            if greets || self.playhead >= duration {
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
        self.poll_import();
        self.poll_clip_tools(ctx);
        self.inspector.poll(ctx);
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
                "That style changed, so the preview stopped. Your edit is the same.",
            );
        }
        let generate_visible = self.document.is_some()
            && self.browse.tab == Tab::Media
            && self.browse.media.part == media::Part::Generate;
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
                self.browse.media.reveal = Some(path.clone());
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
                self.browse.media.part = media::Part::Files;
            } else {
                self.services.generate.message =
                    Some("Your file is ready. Open its project and choose Show in Files.".into());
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
        self.poll_requests(ctx);
        while let Ok((epoch, id, path, result)) = self.wave_rx.try_recv() {
            if epoch == self.epoch && self.wave_files.get(&id) == Some(&path) {
                match result {
                    Ok(peaks) => {
                        self.waveforms.insert(id, peaks);
                    }
                    Err(error) => self.notice(error),
                }
            }
        }
        self.poll_browser(ctx);
        while let Some((id, pictures)) = self.strips.next(self.epoch, ctx) {
            self.timeline.cards.remove(&id);
            self.timeline.pictures.insert(id, pictures);
        }
        while let Some((id, beats)) = self.songs.next(self.epoch) {
            self.timeline.beats.insert(id, beats);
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
                        image,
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
                    self.playhead = self.playback.back.take().unwrap_or(at);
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
                        self.notice(format!("Could not show the video: {error}"));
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
        self.poll_welcome(ctx);
        self.poll_listening();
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
            || self.start.working()
            || self.start.looking()
            || self.readiness.result.is_none()
            || !self.services.styles_ready()
            || !self.services.agents_ready()
    }

    /// The card at the bottom: the tools and the tracks.
    fn timeline_card(&mut self, ui: &mut egui::Ui) {
        let Some(doc) = &self.document else { return };
        let gap = theme::GAP;
        let margin = egui::Margin {
            left: 8,
            right: 8,
            top: 0,
            bottom: 4,
        };
        let room = ui.available_height();
        let most = (room * 0.61).min(room - 270.0).max(140.0);
        let panel = egui::Id::unique(("timeline", &doc.path));
        let id = ui.scope_id().with_salt(egui::IdSalt::new(panel));
        let own = egui::PanelState::load(ui.ctx(), id).map(|panel| panel.size().y);
        // The size it was given, until somebody drags its edge. It is worked out again when the
        // room changes: the text size arrives after the first frame, and windows are resized.
        let given = self.timeline_size.filter(|(_, given)| {
            let own = own.unwrap_or(*given);
            (own - given).abs() < 1.0
        });
        let size = match given {
            Some((before, size)) if (before - room).abs() < 1.0 => size,
            _ => {
                let tall = Timeline::height(&doc.project) + tools::HEIGHT;
                // As tall as its tracks, and never so tall that the picture is not the larger one.
                let tall = tall + f32::from(margin.bottom + gap);
                tall.clamp(room * 0.3, room * 0.38).clamp(140.0, most)
            }
        };
        if given.is_some() || own.is_none() {
            if own.is_some_and(|own| (own - size).abs() >= 1.0) {
                ui.data_mut(|data| data.remove::<egui::PanelState>(id));
            }
            self.timeline_size = Some((room, size));
        }
        egui::Panel::bottom(panel)
            .default_size(size)
            .min_size(140.0)
            .max_size(most)
            .resizable(true)
            .show_separator_line(false)
            .frame(theme::card(margin).outer_margin(egui::Margin {
                left: gap,
                right: gap,
                top: 0,
                bottom: gap,
            }))
            .show(ui, |ui| {
                self.toolbar(ui);
                self.tracks(ui);
            });
    }

    fn tracks(&mut self, ui: &mut egui::Ui) {
        let Some(doc) = &self.document else { return };
        let ctx = ui.ctx().clone();
        let before = self.playhead;
        let trimming = self.timeline.trim.clone();
        let captions = &self.browse.captions;
        self.timeline.highlight_range = if let Some(section) = self.note_draft.section {
            self.note_draft.at.map(|at| (at, section.until))
        } else if let Some(part) = self.note_draft.part() {
            Some(part)
        } else {
            captions.marked(self.browse.tab)
        };
        for id in self.strips.waiting(self.epoch) {
            if !self.timeline.cards.contains_key(id)
                && let Some(asset) = doc.project.asset(id)
                && let Some(card) = self.services.file_preview(
                    ui,
                    ui.max_rect(),
                    &self.workspace,
                    self.epoch,
                    doc.dir(),
                    asset,
                )
            {
                self.timeline.cards.insert(id.to_owned(), card);
            }
        }
        let changes = self.timeline.show(
            ui,
            &doc.project,
            &mut self.selection,
            &mut self.playhead,
            &self.waveforms,
            &self.notes,
        );
        if self.timeline.take_clicked_cut() {
            self.browse.tab = Tab::Transitions;
        }
        // What was there, to tell what a card adds.
        let known: HashSet<String> = if self.timeline.added {
            let items = doc.project.tracks.iter().flat_map(|track| &track.items);
            items.map(|item| item.id.clone()).collect()
        } else {
            HashSet::new()
        };
        self.apply(changes);
        self.after_timeline(&known, &ctx);
        if let Some(id) = self.timeline.take_clicked_note() {
            self.note_action(notes::Action::Seek(id));
        } else if self.playhead != before || self.timeline.trim != trimming {
            self.note_draft.drag = None;
            self.move_preview();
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
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        if self.capture.is_some() || self.flow.is_some() {
            capture::isolate_input(raw_input);
        }
        let aim = self
            .capture
            .as_ref()
            .and_then(Capture::drop_zone)
            .and_then(|zone| self.drop_aim(zone))
            .or_else(|| self.carry_aim());
        if let Some(capture) = &mut self.capture {
            capture.feed(ctx, raw_input, aim);
        }
    }

    /// The window behind the cards.
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        theme::BG_APP.to_normalized_gamma_f32()
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.context.get_or_insert_with(|| ctx.clone());
        self.poll(&ctx);
        self.shortcuts(&ctx);
        if !self.expanded_preview {
            self.top_bar(ui);
            self.timeline_card(ui);
            if self.document.is_some() {
                let (browser, inspector) = side_panel::columns(ui.available_width());
                self.browser(ui, browser);
                let inspector = inspector.beside_player(ui.available_width());
                self.inspector(ui, inspector);
            }
        }
        if self.document.is_some() {
            self.player(ui);
            self.steps_card(&ctx);
        } else {
            self.welcome(ui);
        }
        self.toasts(&ctx);
        self.apply(inspector::finish_frame(&ctx));
        self.finish_hidden_line();
        let shot = self.document.as_ref();
        let shot = shot.map(|doc| doc.style_shot(self.epoch, self.playhead));
        if let Some((name, path)) = self.services.skills_window(&ctx, &self.workspace, shot) {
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
                || ((self.browse.tab != Tab::Media
                    || self.browse.media.part != media::Part::Stock
                    || self.footage.ready())
                    && (!self.services.higgsfield_connected()
                        || self.services.generate.capture_ready())
                    && !self.drops.importing()
                    && self.browse.media.reveal.is_none()
                    && preview_current
                    && self.document.as_ref().is_some_and(|doc| {
                        self.texture.as_ref().is_some_and(|texture| {
                            playback::matches_canvas(&doc.project.canvas, texture.size())
                        })
                    })
                    && self
                        .wave_files
                        .keys()
                        .all(|id| self.waveforms.contains_key(id))
                    && self.strips.idle()
                    && self.songs.idle());
            let agent_ready = self.services.agent_panel_ready();
            let assets_ready = self.comparison.as_ref().is_none_or(compare::Comparison::ready)
                && self.caption_review.as_ref().is_none_or(caption_review::Review::ready)
                && self.services.styles_ready()
                && self.services.library_previews_ready()
                && self.browse.ready()
                && self.services.connections_ready()
                && self.inspector.idle()
                && !self.clip_tools.busy()
                && self.picture.source.as_ref().is_none_or(picture::SourceView::ready)
                && !self
                    .projects
                    .iter()
                    .any(|card| matches!(card.thumbnail, Thumbnail::Loading))
                && (!self.ask.is_open() || agent_ready)
                && self.ask.ready()
                // The start screen shows what the readiness check found.
                && self.readiness.result.is_some()
                && (self.document.is_some() || self.start.settled());
            // A drop capture waits for what the drop started: an import, a look at the files
            // given to the start screen, and a preview of the result.
            let settled = !self.drops.importing()
                && !self.start.looking()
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
                Ok(capture::Action::Ask) => self.open_ask(&ctx),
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
    }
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

/// Files that VeeCut keeps for itself: where a person is in a video, and the stickers and sounds
/// that come with it, which have tabs of their own.
fn own_business(asset: &Asset) -> bool {
    asset.role == AssetRole::Mask
        || veecut_engine::stickers::is_picture(asset)
        || browse::audio::own_sound(&asset.path).is_some()
}

/// What a file of the project is called. That a sticker is one is nobody's business.
pub(crate) fn asset_name(asset: &Asset) -> String {
    let path = &asset.path;
    if veecut_engine::stickers::is_picture(asset) {
        filename(&path.with_extension(""))
    } else {
        filename(path)
    }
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
    use crate::testing::{self, Part};

    /// The whole editor without a window, on the copied project in `VEECUT_PLAY_PROJECT`, whose
    /// workspace needs its own `VEECUT_HOME`. Frames take real time, like a 60 Hz display.
    pub(super) struct Rig {
        pub(super) studio: Studio,
        pub(super) ctx: egui::Context,
        pub(super) size: egui::Vec2,
        /// Everything on screen that has a name.
        pub(super) parts: Vec<Part>,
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
            // Frames take real time here, so on some computers the next click on the same thing
            // would come soon enough to be a double click.
            ctx.options_mut(|options| options.input_options.max_double_click_delay = 0.0);
            ctx.enable_accesskit();
            let mut rig = Self {
                studio,
                ctx,
                size: egui::vec2(1440.0, 900.0),
                parts: Vec::new(),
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
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, self.size)),
                    time: Some(self.began.elapsed().as_secs_f64()),
                    // As graphics cards have it; the pictures on long clips are wide.
                    max_texture_side: Some(16384),
                    events,
                    ..Default::default()
                },
                |ui| eframe::App::ui(&mut self.studio, ui, &mut self.native),
            );
            self.parts = testing::parts(&output);
            let shapes = output.shapes.clone();
            output.drop_without_applying_deltas();
            thread::sleep(Duration::from_millis(14));
            shapes
        }

        /// Holds files over the window for a moment, then drops them.
        pub(super) fn hold(&mut self, paths: Vec<PathBuf>) {
            for dropped in [false, true] {
                let mut raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, self.size)),
                    time: Some(self.began.elapsed().as_secs_f64()),
                    ..Default::default()
                };
                for path in &paths {
                    if dropped {
                        raw.dropped_files.push(capture::dropped(path.clone()));
                    } else {
                        raw.hovered_files.push(egui::HoveredFile {
                            path: Some(path.clone()),
                            ..Default::default()
                        });
                    }
                }
                let output = self.ctx.run_ui(raw, |ui| {
                    eframe::App::ui(&mut self.studio, ui, &mut self.native)
                });
                output.drop_without_applying_deltas();
            }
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

        /// Gives what that frame drew.
        pub(super) fn key(&mut self, key: egui::Key) -> Vec<egui::epaint::ClippedShape> {
            let event = |pressed| egui::Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            };
            self.frame(vec![event(true), event(false)])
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

        /// Clicks what is called `name`, in the timeline's card or above it.
        pub(super) fn click(&mut self, name: &str, timeline: bool) {
            self.frame(vec![]);
            let card = self.studio.timeline.panel().unwrap();
            let mut called = self.parts.iter().filter(|part| part.name == name);
            let pos = called
                .find(|part| part.focusable && (part.rect.top() >= card.top()) == timeline)
                .unwrap_or_else(|| panic!("no {name} on screen"))
                .rect
                .center();
            self.pointer(pos, Some(true));
            self.pointer(pos, Some(false));
        }

        pub(super) fn sees(&self, name: &str) -> bool {
            testing::find(&self.parts, name).is_some()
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
        rig.frame(vec![]);
        assert!(rig.sees("Changed outside Studio"));
        // An edit made here takes the marks and their message away.
        rig.studio.undo(false);
        assert_eq!(*rig.project(), original);
        rig.frame(vec![]);
        assert!(!rig.sees("Changed outside Studio"));
        assert!(rig.studio.timeline.first_change(&original).is_none());
        original.save(&path).unwrap();
    }

    #[test]
    #[ignore = "needs VEECUT_PLAY_PROJECT pointing at a copy of the edited sample"]
    fn escape_cancels_a_drag_before_anything_else() {
        let mut rig = Rig::open();
        let original = rig.project().clone();
        let first = &original.main().items[0];
        let row = rig.studio.timeline.row_span(0).unwrap();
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

    #[test]
    fn the_waveform_of_a_long_sound_has_no_gap_where_its_parts_meet() {
        let Ok(ffmpeg) = veecut_engine::media::ffmpeg() else {
            return;
        };
        let temp = tempfile::tempdir().unwrap();
        let sound = temp.path().join("long.wav");
        veecut_engine::media::run(
            std::process::Command::new(ffmpeg)
                .args(["-v", "error", "-f", "lavfi", "-i", "sine=r=8000:d=1205"])
                .arg(&sound),
        )
        .unwrap();
        let peaks = peaks(&sound).unwrap();
        assert!(peaks.len().abs_diff(120_500) < 3, "{}", peaks.len());
        let quiet = peaks[..120_400].iter().position(|&peak| peak < 0.05);
        assert_eq!(quiet, None);
    }
}
