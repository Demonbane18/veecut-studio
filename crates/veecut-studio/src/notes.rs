//! Project-local review notes. Project markers remain the portable editorial record.
use std::{
    collections::{HashMap, HashSet, hash_map::DefaultHasher},
    fs,
    hash::Hasher,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, bail};
use eframe::egui::{self, Pos2};
use image::RgbaImage;
use serde::{Deserialize, Serialize};
use veecut_engine::{
    agent::{AgentKind, AgentStatus, NoteSection, Selection, format_timecode},
    project::{ItemBody, Marker, Project, Rect},
    render,
};

use crate::{playback, theme};

const DIR: &str = ".veecut/notes";
const LIMIT: usize = 64;
const NO_CHANGE: &str = "No timeline change saved.";

pub(crate) const EXAMPLE_PROMPTS: [&str; 3] = [
    "Make the captions bigger",
    "Cut the long pause at the start",
    "Lower the music when I am talking",
];

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum State {
    Queued,
    Working,
    Done,
    Failed,
    Undone,
    Unknown,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Note {
    pub id: u64,
    project: String,
    pub marker: Marker,
    pub frame: u64,
    pub fps: f64,
    pub revision: Option<u64>,
    pub anchored: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<NoteSection>,
    pub agent: AgentKind,
    pub model: Selection,
    pub state: State,
    pub cost: Option<f64>,
    pub message: Option<String>,
    frame_path: Option<PathBuf>,
    targets: Vec<(String, f64, f64)>,
    can_undo: bool,
    share_frame: bool,
    /// What the ops changed, from the before and after snapshots.
    #[serde(default)]
    changes: Vec<String>,
    /// Short description of the project before this note ran.
    #[serde(default)]
    before_summary: Option<String>,
    /// Rebuilt from after.json on open. Never persist a Rust hasher's output across builds.
    #[serde(skip)]
    after_revision: Option<u64>,
}

impl Note {
    pub fn can_compare(&self) -> bool {
        self.before_summary.is_some()
    }

    /// Recheck only when acting on the note, never on a timeline repaint. An earlier
    /// queued cut can leave every clip ID intact while shifting the marked frames.
    pub fn check_section(&self, project: &Project) -> Result<()> {
        if let Some(section) = self.section {
            let at = self.marker.at;
            anyhow::ensure!(
                self.anchored
                    && self.fps == project.canvas.fps
                    && at >= 0.0
                    && at < section.until
                    && section.until <= project.duration()
                    && self.revision.is_some()
                    && self.revision == revision(project),
                "The edit changed. Mark the section again before sending this note."
            );
        }
        Ok(())
    }

    pub fn target_missing(&self, project: &Project) -> bool {
        self.marker
            .items
            .iter()
            .zip(&self.targets)
            .any(|(id, (track, start, end))| {
                project.find(id).is_none_or(|(ti, ii)| {
                    let now = &project.tracks[ti];
                    let item = &now.items[ii];
                    now.hidden
                        || &now.id != track
                        || (self.marker.region.is_some()
                            && ((item.start - start).abs() > 1e-7
                                || (item.end() - end).abs() > 1e-7))
                })
            })
    }

    /// What the run changed, in one line. None when it changed nothing.
    pub fn changes(&self) -> Option<String> {
        (self.changes.iter().any(|line| line != NO_CHANGE)).then(|| self.changes.join(". "))
    }

    fn path(&self, suffix: &str) -> PathBuf {
        Path::new(DIR).join(format!("{}.{suffix}", self.id))
    }

    pub fn attachment(&self) -> Option<&Path> {
        self.frame_path.as_deref().filter(|_| self.share_frame)
    }

    pub fn local_frame(&self) -> Option<&Path> {
        self.frame_path.as_deref()
    }

    pub fn before(&self, dir: &Path) -> PathBuf {
        dir.join(self.path("before.json"))
    }

    pub fn after(&self, dir: &Path) -> PathBuf {
        dir.join(self.path("after.json"))
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Notes {
    version: u32,
    pub rows: Vec<Note>,
    #[serde(skip)]
    pub paused: bool,
    #[serde(skip)]
    storage_error: bool,
    /// Document edit counter and fingerprint. Opening another project replaces Notes.
    #[serde(skip)]
    undo_cache: Option<(u64, Option<u64>)>,
}

impl Default for Notes {
    fn default() -> Self {
        Self {
            version: 1,
            rows: Vec::new(),
            paused: false,
            storage_error: false,
            undo_cache: None,
        }
    }
}

impl Notes {
    fn undo_revision(&mut self, project: &Project, edit: u64) -> Option<u64> {
        if let Some((cached, value)) = self.undo_cache
            && cached == edit
        {
            return value;
        }
        let value = fingerprint(project);
        self.undo_cache = Some((edit, value));
        value
    }

    pub fn unfinished_edits(&self) -> impl DoubleEndedIterator<Item = &Note> {
        self.rows
            .iter()
            .filter(|note| matches!(note.state, State::Failed | State::Unknown))
    }

    pub fn unavailable() -> Self {
        Self {
            storage_error: true,
            ..Self::default()
        }
    }

    pub fn open(dir: &Path) -> Result<Self> {
        let path = dir.join(DIR).join("index.json");
        let mut notes: Self = match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).context("reading saved notes")?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(error) => return Err(error).context("reading saved notes"),
        };
        if notes.version != 1 {
            bail!("this version of Studio cannot read the saved notes");
        }
        if notes.rows.iter().any(|note| {
            note.targets.len() != note.marker.items.len()
                || note
                    .frame_path
                    .as_ref()
                    .is_some_and(|path| *path != note.path("png"))
        }) {
            bail!("a saved note has invalid targets or a frame path");
        }
        if notes.recover() {
            notes.save(dir)?;
        }
        for note in &mut notes.rows {
            fill_receipt(note, dir);
        }
        Ok(notes)
    }

    fn recover(&mut self) -> bool {
        let mut changed = false;
        for note in &mut self.rows {
            if note.state == State::Working {
                note.state = State::Unknown;
                note.message = Some("Studio closed before this run reported its result.".into());
                changed = true;
            }
        }
        self.paused = self.rows.iter().any(|note| note.state == State::Queued);
        changed
    }

    // ponytail: two Studio windows on one project each replace the whole index, so the last save
    // drops the other window's new rows; reload and merge the index under a lock to fix it.
    fn save(&self, dir: &Path) -> Result<()> {
        let root = self.root(dir)?;
        veecut_engine::fsutil::write_atomic(&root.join("index.json"), &serde_json::to_vec(self)?)
            .context("saving note history")
    }

    fn root(&self, dir: &Path) -> Result<PathBuf> {
        if self.storage_error {
            bail!("saved notes could not be read; their files were not changed");
        }
        let root = dir.join(DIR);
        fs::create_dir_all(&root)?;
        let ignore = root.join(".gitignore");
        if !ignore.exists() {
            fs::write(ignore, "*\n")?;
        }
        Ok(root)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn enqueue(
        &mut self,
        dir: &Path,
        project: &Project,
        marker: Marker,
        revision: Option<u64>,
        anchored: bool,
        agent: AgentKind,
        model: Selection,
        draft: &Draft,
    ) -> Result<u64> {
        let picture = draft.picture()?;
        let id = self.new_id(dir)?;
        let fps = project.canvas.fps;
        let targets = marker
            .items
            .iter()
            .map(|id| {
                let (ti, ii) = project
                    .find(id)
                    .with_context(|| format!("target {id} no longer exists"))?;
                let track = &project.tracks[ti];
                let item = &track.items[ii];
                Ok((track.id.clone(), item.start, item.end()))
            })
            .collect::<Result<_>>()?;
        let note = Note {
            id,
            project: project.name.clone(),
            frame: (marker.at * fps).round().max(0.0) as u64,
            marker,
            fps,
            revision,
            anchored,
            section: draft.section,
            agent,
            model,
            state: State::Queued,
            cost: None,
            message: None,
            frame_path: picture
                .is_some()
                .then(|| Path::new(DIR).join(format!("{id}.png"))),
            share_frame: draft.share,
            targets,
            can_undo: false,
            changes: Vec::new(),
            before_summary: None,
            after_revision: None,
        };
        note.check_section(project)?;
        if let Some(picture) = picture {
            let path = dir.join(note.path("png"));
            let tmp = dir.join(note.path("tmp.png"));
            picture.save(&tmp).context("encoding the review frame")?;
            fs::rename(tmp, path).context("saving the review frame")?;
        }
        self.insert(dir, self.rows.len(), note)
    }

    /// Queues a failed note again for `agent` as a new note: a fresh id, so it gets its own
    /// before and after snapshots, with the same marker, targets and frame. The failed note
    /// stays as it was. The click is the go-ahead: the copy goes ahead of the queued notes, which
    /// may still name the agent that failed, and the queue's pause ends.
    pub fn send_again(
        &mut self,
        dir: &Path,
        id: u64,
        agent: AgentKind,
        model: Selection,
    ) -> Result<u64> {
        let failed = self.get(id).context("note no longer exists")?;
        if failed.state != State::Failed {
            bail!("only a failed note can be sent again");
        }
        let mut note = Note {
            id: self.new_id(dir)?,
            agent,
            model,
            state: State::Queued,
            cost: None,
            message: None,
            can_undo: false,
            changes: Vec::new(),
            before_summary: None,
            after_revision: None,
            ..failed.clone()
        };
        if let Some(frame) = &failed.frame_path {
            let path = note.path("png");
            let tmp = dir.join(note.path("tmp.png"));
            fs::copy(dir.join(frame), &tmp).context("copying the review frame")?;
            fs::rename(tmp, dir.join(&path)).context("saving the review frame")?;
            note.frame_path = Some(path);
        }
        let first_queued = self
            .rows
            .iter()
            .position(|note| note.state == State::Queued)
            .unwrap_or(self.rows.len());
        let id = self.insert(dir, first_queued, note)?;
        self.paused = false;
        Ok(id)
    }

    /// An id for one more note, after checking the notes can be saved and there is room.
    fn new_id(&self, dir: &Path) -> Result<u64> {
        self.root(dir)?;
        if self.rows.len() >= LIMIT {
            bail!("remove an old note before adding another (64 notes maximum)");
        }
        let id = (SystemTime::now().duration_since(UNIX_EPOCH)?.as_micros() as u64)
            .max(self.rows.iter().map(|n| n.id + 1).max().unwrap_or(0));
        Ok(id)
    }

    /// Puts `note` at `index` and saves the list; when that fails, removes the note and its files
    /// again.
    fn insert(&mut self, dir: &Path, index: usize, note: Note) -> Result<u64> {
        let id = note.id;
        self.rows.insert(index, note);
        if let Err(error) = self.save(dir) {
            purge(dir, &self.rows.remove(index))?;
            return Err(error);
        }
        Ok(id)
    }

    pub fn next(&self) -> Option<&Note> {
        if self.paused || self.rows.iter().any(|note| note.state == State::Working) {
            return None;
        }
        self.rows.iter().find(|note| note.state == State::Queued)
    }

    pub fn get(&self, id: u64) -> Option<&Note> {
        self.rows.iter().find(|note| note.id == id)
    }

    pub fn transition(
        &mut self,
        dir: &Path,
        id: u64,
        state: State,
        cost: Option<f64>,
        message: Option<String>,
    ) -> Result<()> {
        let index = self
            .rows
            .iter()
            .position(|note| note.id == id)
            .context("note no longer exists")?;
        let next = &mut self.rows[index];
        if !matches!(
            (next.state, state),
            (State::Queued, State::Working | State::Failed)
                | (State::Working, State::Done | State::Failed | State::Unknown)
                | (State::Done | State::Failed, State::Undone)
        ) {
            bail!("that note cannot change from {:?} to {state:?}", next.state);
        }
        let previous_state = std::mem::replace(&mut next.state, state);
        let previous_cost = std::mem::replace(&mut next.cost, cost);
        let previous_message = std::mem::replace(&mut next.message, message);
        let can_undo =
            previous_state == State::Working && matches!(state, State::Done | State::Failed);
        let previous_undo = std::mem::replace(&mut next.can_undo, can_undo);
        if let Err(error) = self.save(dir) {
            let next = &mut self.rows[index];
            next.state = previous_state;
            next.cost = previous_cost;
            next.message = previous_message;
            next.can_undo = previous_undo;
            return Err(error);
        }
        Ok(())
    }

    /// Ends the working note like `transition`, and records the agent and selection that did
    /// the work, which differ from the ones it was sent with after a fallback switch.
    pub fn finish(
        &mut self,
        dir: &Path,
        id: u64,
        state: State,
        cost: Option<f64>,
        message: Option<String>,
        (agent, model): (AgentKind, Selection),
    ) -> Result<()> {
        let index = self
            .rows
            .iter()
            .position(|note| note.id == id)
            .context("note no longer exists")?;
        fill_receipt(&mut self.rows[index], dir);
        let note = &mut self.rows[index];
        let sent = (
            std::mem::replace(&mut note.agent, agent),
            std::mem::replace(&mut note.model, model),
        );
        let result = self.transition(dir, id, state, cost, message);
        if result.is_err() {
            let note = &mut self.rows[index];
            (note.agent, note.model) = sent;
        }
        result
    }

    pub fn remove(&mut self, dir: &Path, id: u64) -> Result<()> {
        let index = self
            .rows
            .iter()
            .position(|note| note.id == id)
            .context("note no longer exists")?;
        if self.rows[index].state == State::Working {
            bail!("stop the agent before removing this note");
        }
        // The index is saved first, so a failed save never leaves a row pointing at deleted files.
        let note = self.rows.remove(index);
        if let Err(error) = self.save(dir) {
            self.rows.insert(index, note);
            return Err(error);
        }
        purge(dir, &note).context("the note was removed, but its files could not be deleted")
    }
}

fn purge(dir: &Path, note: &Note) -> Result<()> {
    for suffix in ["png", "before.json", "after.json"] {
        match fs::remove_file(dir.join(note.path(suffix))) {
            Ok(()) => (),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
            Err(error) => return Err(error).context("removing note files"),
        }
    }
    Ok(())
}

pub(crate) enum Action {
    Seek(u64),
    Compare(u64),
    Undo(u64),
    Remove(u64),
    OpenFrame(u64),
    Resume,
    /// Queue a copy of a failed note for this agent.
    SendAgain(u64, AgentKind),
}

pub(crate) fn ui(
    ui: &mut egui::Ui,
    notes: &mut Notes,
    project: &Project,
    edit: u64,
    agents: &[AgentStatus],
    agent_busy: bool,
) -> Option<Action> {
    if notes.rows.is_empty() {
        return None;
    }
    let mut action = None;
    // Undo restores the entire saved edit, unlike the visual check for a circled frame.
    let current = if !agent_busy && notes.rows.iter().any(|note| note.can_undo) {
        notes.undo_revision(project, edit)
    } else {
        None
    };
    ui.heading("Notes");
    if notes.paused && notes.rows.iter().any(|note| note.state == State::Queued) {
        ui.label("Queued notes are paused.");
        if ui.small_button("Send queued notes").clicked() {
            action = Some(Action::Resume);
        }
    }
    egui::ScrollArea::vertical()
        .id_salt("review_notes")
        .max_height(280.0)
        .show(ui, |ui| {
            for note in notes.rows.iter().rev() {
                ui.push_id(note.id, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        let label = match note.section {
                            Some(section) => section_label(note.marker.at, section, note.fps),
                            None => time_label(note.marker.at),
                        };
                        if ui.small_button(label).clicked() {
                            action = Some(Action::Seek(note.id));
                        }
                        if ui
                            .add(egui::Label::new(&note.marker.note).sense(egui::Sense::click()))
                            .clicked()
                        {
                            action = Some(Action::Seek(note.id));
                        }
                    });
                    let (state, color) = match note.state {
                        State::Queued => ("Queued", theme::TEXT_MUTED),
                        State::Working => ("Working", theme::ACCENT),
                        State::Done => ("Done", theme::OK),
                        State::Failed => ("Failed", theme::BAD),
                        State::Undone => ("Undone", theme::TEXT_MUTED),
                        State::Unknown => ("Unknown", theme::WARN),
                    };
                    ui.horizontal_wrapped(|ui| {
                        ui.colored_label(color, state);
                        ui.weak(ran_with(note.agent, &note.model));
                        match (note.cost, note.agent.cost_note()) {
                            (Some(cost), Some(what)) => ui.weak(format!("${cost:.4} {what}")),
                            (Some(0.0), _) => ui.weak("Free"),
                            (Some(cost), _) => ui.weak(format!("${cost:.4} reported")),
                            (None, _) => ui.weak("Cost not reported"),
                        };
                    });
                    let blocked = undo_block(note, current, agent_busy);
                    if note.before_summary.is_some() || note.can_undo {
                        ui.horizontal_wrapped(|ui| {
                            if let Some(summary) = &note.before_summary
                                && ui
                                    .button("Compare")
                                    .on_hover_text(format!(
                                        "See both saved edits side by side.\nBefore: {summary}"
                                    ))
                                    .clicked()
                            {
                                action = Some(Action::Compare(note.id));
                            }
                            if note.can_undo
                                && blocked.is_none()
                                && ui
                                    .button("Undo this note")
                                    .on_hover_text("Restore the project before this run.")
                                    .clicked()
                            {
                                action = Some(Action::Undo(note.id));
                            }
                        });
                    }
                    if let Some(message) = &note.message {
                        ui.label(message);
                    }
                    if note.target_missing(project) {
                        ui.colored_label(theme::WARN, "A target was moved or removed.");
                    }
                    if note.state == State::Failed && agents.iter().any(AgentStatus::can_run) {
                        ui.horizontal_wrapped(|ui| {
                            ui.weak("Send again with");
                            for status in agents.iter().filter(|status| status.can_run()) {
                                if ui.small_button(status.kind.label()).clicked() {
                                    action = Some(Action::SendAgain(note.id, status.kind));
                                }
                            }
                        });
                    }
                    for line in &note.changes {
                        ui.label(line);
                    }
                    if let Some(why) = blocked {
                        ui.weak(why);
                    }
                    ui.horizontal_wrapped(|ui| {
                        if note.local_frame().is_some()
                            && ui.small_button("Open original frame").clicked()
                        {
                            action = Some(Action::OpenFrame(note.id));
                        }
                        if note.state != State::Working
                            && ui
                                .small_button(if note.state == State::Queued {
                                    "Cancel"
                                } else {
                                    "Remove"
                                })
                                .clicked()
                        {
                            action = Some(Action::Remove(note.id));
                        }
                    });
                    ui.separator();
                });
            }
        });
    action
}

fn fill_receipt(note: &mut Note, dir: &Path) {
    let Ok(after) = Project::load(&note.after(dir)) else {
        return;
    };
    note.after_revision = fingerprint(&after);
    if note.changes.is_empty() {
        if let Ok(before) = Project::load(&note.before(dir)) {
            note.changes = change_lines(&before, &after);
            note.before_summary = Some(snapshot_line(&before));
        }
    }
}

fn snapshot_line(project: &Project) -> String {
    format!(
        "{} · {} clips on Main",
        clock(project.duration()),
        project.main().items.len()
    )
}

fn clock(seconds: f64) -> String {
    let total = seconds.max(0.0).round() as u64;
    format!("{}:{:02}", total / 60, total % 60)
}

/// What the ops changed, read from the snapshots the note already saves.
pub(crate) fn change_lines(before: &Project, after: &Project) -> Vec<String> {
    let mut lines = Vec::new();
    let (from, to) = (before.duration(), after.duration());
    if (from - to).abs() >= 0.05 {
        lines.push(format!("Length {} to {}", clock(from), clock(to)));
    }
    if before.canvas != after.canvas {
        lines.push(format!(
            "Shape {} to {}",
            before.canvas.aspect_name(),
            after.canvas.aspect_name()
        ));
    }
    if before.look != after.look {
        lines.push("Colour look changed".into());
    }
    if before.captions != after.captions {
        lines.push("Caption look changed".into());
    }
    if before.audio != after.audio {
        lines.push("Audio mix changed".into());
    }
    for track in &after.tracks {
        let old = before.tracks.iter().find(|item| item.id == track.id);
        if old.is_some_and(|t| t.hidden != track.hidden) {
            let state = if track.hidden { "hidden" } else { "shown" };
            lines.push(format!("{} {state}", track.name));
        }
        if old.is_some_and(|t| t.muted != track.muted) {
            let state = if track.muted { "muted" } else { "unmuted" };
            lines.push(format!("{} {state}", track.name));
        }
        let mut remaining: HashMap<_, _> = old
            .into_iter()
            .flat_map(|t| &t.items)
            .map(|item| (item.id.as_str(), item))
            .collect();
        let (mut added, mut changed) = (0, 0);
        for item in &track.items {
            match remaining.remove(item.id.as_str()) {
                None => added += 1,
                Some(kept) if kept != item => changed += 1,
                Some(_) => {}
            }
        }
        if let Some(line) = count_line(&track.name, added, remaining.len(), changed) {
            lines.push(line);
        }
    }
    for track in &before.tracks {
        if after.tracks.iter().all(|item| item.id != track.id) {
            lines.push(format!("Removed {}", track.name));
        }
    }
    if lines.is_empty() {
        lines.push(NO_CHANGE.into());
    }
    lines
}

fn count_line(name: &str, added: usize, removed: usize, changed: usize) -> Option<String> {
    let mut parts = Vec::new();
    if added > 0 {
        parts.push(format!("{added} added"));
    }
    if removed > 0 {
        parts.push(format!("{removed} removed"));
    }
    if changed > 0 {
        parts.push(format!("{changed} changed"));
    }
    if parts.is_empty() {
        None
    } else {
        Some(format!("{name}: {}", parts.join(", ")))
    }
}

/// Why Undo this note is not shown. None means the button can be pressed.
fn undo_block(
    note: &Note,
    project_revision: Option<u64>,
    agent_busy: bool,
) -> Option<&'static str> {
    if !matches!(note.state, State::Done | State::Failed | State::Undone) {
        return None;
    }
    if note.state == State::Undone {
        return Some("Undo this note is not available: this note was already taken back.");
    }
    if !note.can_undo {
        return Some(
            "Undo this note is not available: this run did not leave an edit to take back.",
        );
    }
    if agent_busy {
        return Some("Undo this note is not available: wait for the agent to finish.");
    }
    if note.after_revision.is_none() {
        return Some("Undo this note is not available: this note did not save its result.");
    }
    if note.after_revision != project_revision {
        return Some(
            "Undo this note is not available: a later edit changed the project. Undo those edits first.",
        );
    }
    None
}

#[derive(Default)]
pub(crate) struct Draft {
    pub at: Option<f64>,
    pub section: Option<NoteSection>,
    section_clock: String,
    pub region: Option<Rect>,
    pub revision: Option<u64>,
    pub drag: Option<Pos2>,
    capture: Option<mpsc::Receiver<Result<Capture>>>,
    picture: Option<RgbaImage>,
    candidates: Vec<Candidate>,
    capture_error: Option<String>,
    pub share: bool,
}

struct Capture {
    picture: RgbaImage,
    candidates: Vec<Candidate>,
}

struct Candidate {
    id: String,
    label: String,
    selected: bool,
}

impl Draft {
    pub fn pin_section(project: &Project, at: f64, until: f64, preview: [u32; 2]) -> Self {
        let section = NoteSection { until, preview };
        Self {
            at: Some(at),
            section: Some(section),
            section_clock: section_label(at, section, project.canvas.fps),
            revision: revision(project),
            ..Default::default()
        }
    }

    /// Freeze the target IDs shown in the composer, even when the user selects another clip.
    pub fn pin(project: &Project, at: f64, selection: &HashSet<String>) -> Self {
        let mut draft = Self {
            at: Some(at),
            ..Default::default()
        };
        if !selection.is_empty() {
            for track in project.tracks.iter().filter(|track| !track.hidden) {
                for item in track
                    .items
                    .iter()
                    .filter(|item| selection.contains(&item.id))
                {
                    let label = crate::timeline::item_label(item, project, track.kind);
                    draft.candidates.push(Candidate {
                        id: item.id.clone(),
                        label: label.chars().take(24).collect(),
                        selected: true,
                    });
                }
            }
        }
        draft
    }

    pub fn start(&mut self, at: f64, r: Rect, project: &Project, dir: &Path, ctx: &egui::Context) {
        *self = Self {
            at: Some(at),
            region: Some(r),
            ..Self::default()
        };
        let (tx, rx) = mpsc::channel();
        self.capture = Some(rx);
        let (project, dir, ctx) = (project.clone(), dir.to_owned(), ctx.clone());
        thread::spawn(move || {
            let [w, h] = playback::preview_size(&project.canvas, 640);
            let result =
                render::render_review_frame(&project, &dir, at, w, h).map(|(frame, bounds)| {
                    let mut picture = RgbaImage::from_raw(w, h, frame.take())
                        .expect("compositor dimensions match");
                    annotate(&mut picture, r);
                    Capture {
                        picture,
                        candidates: rank(&project, r, bounds),
                    }
                });
            let _ = tx.send(result);
            ctx.request_repaint();
        });
    }

    pub fn poll(&mut self) {
        let Some(rx) = &self.capture else {
            return;
        };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(anyhow::anyhow!("review frame worker stopped"))
            }
        };
        self.capture = None;
        match result {
            Ok(capture) => {
                self.picture = Some(capture.picture);
                self.candidates = capture.candidates;
            }
            Err(error) => {
                self.capture_error = Some(format!("Could not capture the marked frame: {error:#}"))
            }
        }
    }

    pub fn picture(&self) -> Result<Option<&RgbaImage>> {
        if self.capture.is_some() {
            bail!("Wait for the marked frame to finish.");
        }
        if let Some(error) = &self.capture_error {
            bail!("{error}");
        }
        Ok(self.picture.as_ref())
    }

    pub fn items(&self) -> Vec<String> {
        self.candidates
            .iter()
            .filter(|candidate| candidate.selected)
            .map(|candidate| candidate.id.clone())
            .collect()
    }

    pub fn section_header(&mut self, ui: &mut egui::Ui, compact: bool) {
        let Some(section) = self.section else { return };
        let [w, h] = section.preview;
        ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new(&self.section_clock).small().strong())
                .on_hover_text(format!(
                    "Both frames included. {w} × {h} preview, no attachment."
                ));
            if ui
                .small_button("Clear")
                .on_hover_text("Remove the section, keep the text.")
                .clicked()
            {
                *self = Self::default();
            }
        });
        if !compact {
            ui.small(format!("{w} × {h} preview · No attachment"));
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let Some(at) = self.at else {
            return;
        };
        ui.horizontal_wrapped(|ui| {
            ui.weak(format!(
                "At {}{}",
                time_label(at),
                if self.region.is_some() {
                    ", circled:"
                } else {
                    ""
                }
            ));
            for candidate in self
                .candidates
                .iter_mut()
                .filter(|candidate| candidate.selected)
                .take(2)
            {
                if ui
                    .small_button(&candidate.label)
                    .on_hover_text(format!("{} · Remove this target", candidate.id))
                    .clicked()
                {
                    candidate.selected = false;
                }
            }
            if !self.candidates.is_empty() {
                let count = self.candidates.iter().filter(|c| c.selected).count();
                ui.menu_button(format!("Targets ({count})"), |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(240.0)
                        .show(ui, |ui| {
                            for candidate in &mut self.candidates {
                                ui.checkbox(&mut candidate.selected, &candidate.label)
                                    .on_hover_text(&candidate.id);
                            }
                        });
                });
            }
            if ui.small_button("Clear").clicked() {
                *self = Self::default();
            }
        });
        if self.capture.is_some() {
            ui.weak("Capturing the frame…");
        }
        if let Some(error) = &self.capture_error {
            ui.colored_label(theme::BAD, error);
        }
        if self.picture.is_some() {
            ui.checkbox(&mut self.share, "Share this frame with the agent")
                .on_hover_text("The agent may send the frame to its model provider. The frame stays local unless you share it.");
        }
    }
}

fn section_label(at: f64, section: NoteSection, fps: f64) -> String {
    let first = format_timecode(at, fps);
    let last = format_timecode(((section.until * fps).round() - 1.0) / fps, fps);
    let first = first.strip_prefix("00:").unwrap_or(&first);
    let last = last.strip_prefix("00:").unwrap_or(&last);
    if first == last {
        format!("Frame {first}")
    } else {
        format!("Section {first}–{last}")
    }
}

fn time_label(at: f64) -> String {
    let tenths = (at.max(0.0) * 10.0).round() as u64;
    format!("{}:{:02}.{}", tenths / 600, tenths / 10 % 60, tenths % 10)
}

/// "Codex · gpt-5.5 · high": the agent and the model and effort the note ran with.
fn ran_with(agent: AgentKind, model: &Selection) -> String {
    let mut label = agent.label().to_owned();
    for part in [&model.model, &model.effort].into_iter().flatten() {
        label.push_str(" · ");
        label.push_str(part);
    }
    label
}

/// Visual revision of the source project, excluding note markers and unrelated workflow state.
pub(crate) fn revision(project: &Project) -> Option<u64> {
    fingerprint(&(
        &project.canvas,
        &project.look,
        &project.captions,
        &project.assets,
        &project.tracks,
        &project.faces,
        &project.fonts,
    ))
}

fn fingerprint(value: &impl Serialize) -> Option<u64> {
    struct Sink(DefaultHasher);
    impl Write for Sink {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.write(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut hash = Sink(DefaultHasher::new());
    serde_json::to_writer(&mut hash, value).ok()?;
    Some(hash.0.finish())
}

fn rank(project: &Project, region: Rect, painted: Vec<(String, Rect)>) -> Vec<Candidate> {
    let mut hits: Vec<_> = painted
        .into_iter()
        .rev()
        .filter_map(|(id, bounds)| {
            let width = (region.x + region.w).min(bounds.x + bounds.w) - region.x.max(bounds.x);
            let height = (region.y + region.h).min(bounds.y + bounds.h) - region.y.max(bounds.y);
            let area = bounds.w * bounds.h;
            if width <= 0.0 || height <= 0.0 {
                return None;
            }
            let overlap = ((width * height) / area.min(region.w * region.h)).clamp(0.0, 1.0);
            let item = project.item(&id)?;
            let label = match &item.body {
                ItemBody::Caption(_) => "Caption".into(),
                ItemBody::Text(text) => text.text.chars().take(28).collect(),
                ItemBody::Clip(clip) => project
                    .asset(&clip.asset)
                    .and_then(|asset| asset.path.file_name())
                    .map_or_else(|| "Clip".into(), |name| name.to_string_lossy().into_owned()),
                ItemBody::Shape(_) => "Shape".into(),
                ItemBody::Adjust(_) => {
                    let effect = item.effects.first();
                    effect.map_or("Adjustment", |e| e.fx.label()).into()
                }
            };
            Some((
                Candidate {
                    id,
                    label,
                    selected: false,
                },
                (overlap * 1000.0).round() as u16,
                area,
            ))
        })
        .collect();
    hits.sort_by(|a, b| b.1.cmp(&a.1).then(a.2.total_cmp(&b.2)));
    let mut candidates: Vec<Candidate> = Vec::new();
    for (mut hit, score, area) in hits {
        if candidates.iter().any(|candidate| candidate.id == hit.id) {
            continue;
        }
        hit.selected = candidates.is_empty() || (score >= 750 && area < 0.85);
        candidates.push(hit);
    }
    candidates
}

/// Drag/click mapped through the actual picture, never through its surrounding panel.
pub(crate) fn region(picture: egui::Rect, from: Pos2, to: Pos2) -> Rect {
    let inside = |p: Pos2| picture.clamp(p);
    let (from, to) = (inside(from), inside(to));
    let (a, b) = if from.distance(to) < 4.0 {
        let r = picture.width().min(picture.height()) * 0.045;
        let d = egui::vec2(r, r);
        (inside(from - d), inside(from + d))
    } else {
        let a = from.min(to);
        let b = from.max(to).max(a + egui::vec2(2.0, 2.0));
        (inside(a.min(b - egui::vec2(2.0, 2.0))), inside(b))
    };
    let x = (a.x - picture.left()) / picture.width();
    let y = (a.y - picture.top()) / picture.height();
    Rect {
        x,
        y,
        w: ((b.x - a.x) / picture.width()).min(1.0 - x),
        h: ((b.y - a.y) / picture.height()).min(1.0 - y),
    }
}

fn curve(r: Rect, angle: f32) -> (f32, f32) {
    (
        r.x + 0.5 * r.w * (1.0 + angle.cos()),
        r.y + 0.5 * r.h * (1.0 + angle.sin()),
    )
}

pub(crate) fn draw(ui: &egui::Ui, picture: egui::Rect, r: Rect, dashed: bool) {
    let painter = ui.painter().with_clip_rect(picture);
    let pt = |angle| {
        let (x, y) = curve(r, angle);
        picture.min + egui::vec2(x * picture.width(), y * picture.height())
    };
    let step = std::f32::consts::TAU / 72.0;
    for i in 0..72 {
        if dashed && i % 6 >= 4 {
            continue;
        }
        painter.line_segment(
            [pt(i as f32 * step), pt((i + 1) as f32 * step)],
            egui::Stroke::new(2.0, theme::HOT),
        );
    }
}

fn annotate(picture: &mut RgbaImage, r: Rect) {
    let (w, h) = picture.dimensions();
    let rgb = theme::HOT;
    let color = image::Rgba([rgb.r(), rgb.g(), rgb.b(), 255]);
    let steps = ((r.w * w as f32 + r.h * h as f32) * 3.2).ceil().max(36.0) as usize;
    for i in 0..steps {
        let (x, y) = curve(r, i as f32 / steps as f32 * std::f32::consts::TAU);
        let (x, y) = ((x * w as f32).round() as i32, (y * h as f32).round() as i32);
        for (dx, dy) in [(0, 0), (-1, 0), (1, 0), (0, -1), (0, 1)] {
            if let Some(pixel) = picture.get_pixel_mut_checked((x + dx) as u32, (y + dy) as u32) {
                *pixel = color;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use veecut_engine::{
        ops::{self, Op},
        project::{Asset, AssetKind, AssetRole, Canvas, Caption, Item, VideoKind, Word},
    };

    #[test]
    fn maps_the_picture_inside_letterbox() {
        let picture = egui::Rect::from_min_max(egui::pos2(250.0, 0.0), egui::pos2(550.0, 600.0));
        let r = region(picture, egui::pos2(325.0, 150.0), egui::pos2(700.0, 450.0));
        assert_eq!(
            r,
            Rect {
                x: 0.25,
                y: 0.25,
                w: 0.75,
                h: 0.5
            }
        );
    }

    #[test]
    fn caption_ranks_ahead_of_full_frame_picture() {
        let dir = tempfile::tempdir().unwrap();
        let picture = dir.path().join("source.png");
        RgbaImage::from_pixel(192, 96, image::Rgba([20, 40, 70, 255]))
            .save(&picture)
            .unwrap();
        let mut project = Project::new("note", VideoKind::default(), Canvas::square());
        project.assets.push(Asset {
            id: "photo".into(),
            path: picture,
            kind: AssetKind::Image,
            role: AssetRole::Source,
            duration: 0.0,
            width: 192,
            height: 96,
            fps: 0.0,
            has_audio: false,
        });
        ops::apply_all(
            &mut project,
            &[
                Op::AddClip {
                    asset: "photo".into(),
                    track: Some("main".into()),
                    start: None,
                    index: None,
                    src_in: 0.0,
                    duration: Some(2.0),
                    frame: None,
                    volume: None,
                    duck: None,
                },
                Op::AddItem {
                    track: "captions".into(),
                    item: Item::new(
                        "caption-1",
                        0.0,
                        2.0,
                        ItemBody::Caption(Caption {
                            words: vec![Word {
                                text: "Bigger".into(),
                                start: 0.0,
                                end: 2.0,
                                emphasis: false,
                            }],
                        }),
                    ),
                },
            ],
        )
        .unwrap();
        let (_, painted) =
            render::render_review_frame(&project, dir.path(), 1.0, 320, 320).unwrap();
        let hits = rank(&project, Rect::FULL, painted);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].id, "caption-1");
        assert!(hits[0].selected && !hits[1].selected);

        let clip = project.main().items[0].id.clone();
        ops::apply(
            &mut project,
            &Op::Patch {
                item: clip.clone(),
                patch: serde_json::json!({"fit": "contain"}),
            },
        )
        .unwrap();
        let (_, painted) =
            render::render_review_frame(&project, dir.path(), 1.0, 320, 320).unwrap();
        let (_, fitted) = painted.iter().find(|(id, _)| *id == clip).unwrap();
        assert!((fitted.y - 0.25).abs() < 0.01);
        assert!((fitted.h - 0.5).abs() < 0.01);
        assert!(
            rank(
                &project,
                Rect {
                    x: 0.48,
                    y: 0.02,
                    w: 0.04,
                    h: 0.04
                },
                painted
            )
            .is_empty()
        );
    }

    #[test]
    fn original_frame_is_annotated_but_not_shared_by_default() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let project = Project::new("review", VideoKind::default(), Canvas::square());
        let mut notes = Notes::default();
        let mut picture = RgbaImage::from_pixel(64, 64, image::Rgba([0, 0, 0, 255]));
        let region = Rect {
            x: 0.25,
            y: 0.25,
            w: 0.5,
            h: 0.5,
        };
        annotate(&mut picture, region);
        let marker = Marker {
            at: 0.0,
            note: "Move this".into(),
            done: false,
            region: Some(region),
            items: Vec::new(),
        };
        let id = notes
            .enqueue(
                dir,
                &project,
                marker,
                None,
                true,
                AgentKind::OpenCode,
                Selection::default(),
                &Draft {
                    picture: Some(picture),
                    ..Default::default()
                },
            )
            .unwrap();
        let notes = Notes::open(dir).unwrap();
        let note = notes.get(id).unwrap();
        assert!(note.attachment().is_none());
        let saved = image::open(dir.join(note.local_frame().unwrap()))
            .unwrap()
            .to_rgba8();
        assert_ne!(saved[(48, 32)], image::Rgba([0, 0, 0, 255]));
        assert_eq!(saved[(32, 32)], image::Rgba([0, 0, 0, 255]));
    }

    #[test]
    fn queue_serializes_runs_and_never_replays_interrupted_work() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let mut notes = Notes::default();
        let project = Project::new("queue", VideoKind::default(), Canvas::vertical());
        let add = |notes: &mut Notes, text: &str| {
            notes
                .enqueue(
                    dir,
                    &project,
                    Marker {
                        at: 6.0,
                        note: text.into(),
                        done: false,
                        region: None,
                        items: Vec::new(),
                    },
                    None,
                    true,
                    AgentKind::OpenCode,
                    Selection::default(),
                    &Draft::default(),
                )
                .unwrap()
        };
        let first = add(&mut notes, "First");
        let second = add(&mut notes, "Second");
        assert_eq!(notes.next().unwrap().id, first);
        notes
            .transition(dir, first, State::Working, None, None)
            .unwrap();
        assert!(notes.next().is_none());
        let mut reopened = Notes::open(dir).unwrap();
        assert_eq!(reopened.get(first).unwrap().state, State::Unknown);
        assert!(reopened.next().is_none());
        reopened.paused = false;
        assert_eq!(reopened.next().unwrap().id, second);
        reopened
            .transition(dir, second, State::Working, None, None)
            .unwrap();
        reopened
            .transition(dir, second, State::Done, Some(0.01), None)
            .unwrap();
        reopened
            .transition(dir, second, State::Undone, Some(0.01), None)
            .unwrap();
        assert_eq!(
            Notes::open(dir).unwrap().get(second).unwrap().cost,
            Some(0.01)
        );
        assert!(reopened.next().is_none());
        assert!(
            reopened
                .transition(dir, first, State::Working, None, None)
                .is_err()
        );
    }

    #[test]
    fn finishing_a_note_records_the_agent_that_did_the_work() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let project = Project::new("finish", VideoKind::default(), Canvas::square());
        let marker = Marker {
            at: 0.0,
            note: "Cut the pause".into(),
            done: false,
            region: None,
            items: Vec::new(),
        };
        let mut notes = Notes::default();
        let id = notes
            .enqueue(
                dir,
                &project,
                marker,
                None,
                false,
                AgentKind::Claude,
                Selection::default(),
                &Draft::default(),
            )
            .unwrap();
        notes
            .transition(dir, id, State::Working, None, None)
            .unwrap();
        let model = Selection {
            model: Some("gpt-5.5".into()),
            effort: None,
        };
        notes
            .finish(
                dir,
                id,
                State::Done,
                None,
                None,
                (AgentKind::Codex, model.clone()),
            )
            .unwrap();
        // A refused change leaves the row as it was.
        let refused = (AgentKind::OpenCode, Selection::default());
        assert!(
            notes
                .finish(dir, id, State::Done, None, None, refused)
                .is_err()
        );
        assert_eq!(notes.get(id).unwrap().agent, AgentKind::Codex);
        let notes = Notes::open(dir).unwrap();
        let note = notes.get(id).unwrap();
        assert_eq!((note.state, note.agent), (State::Done, AgentKind::Codex));
        assert_eq!(note.model, model);
        assert!(note.can_undo);
    }

    #[test]
    fn send_again_queues_a_new_note_and_leaves_the_failed_one_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let project = Project::new("again", VideoKind::default(), Canvas::square());
        let mut notes = Notes::default();
        let picture = RgbaImage::from_pixel(8, 8, image::Rgba([0, 0, 0, 255]));
        let marker = Marker {
            at: 1.0,
            note: "Bigger captions".into(),
            done: false,
            region: Some(Rect::FULL),
            items: Vec::new(),
        };
        let failed = notes
            .enqueue(
                dir,
                &project,
                marker,
                None,
                true,
                AgentKind::Claude,
                Selection::default(),
                &Draft {
                    picture: Some(picture),
                    share: true,
                    ..Default::default()
                },
            )
            .unwrap();
        notes
            .transition(dir, failed, State::Working, None, None)
            .unwrap();
        let reason = Some("Claude Code hit its limit.".to_string());
        notes
            .transition(dir, failed, State::Failed, Some(0.5), reason.clone())
            .unwrap();
        // A note still addressed to Claude Code waits in the paused queue.
        let waiting = notes
            .enqueue(
                dir,
                &project,
                Marker {
                    at: 2.0,
                    note: "Then trim the end".into(),
                    done: false,
                    region: None,
                    items: Vec::new(),
                },
                None,
                true,
                AgentKind::Claude,
                Selection::default(),
                &Draft::default(),
            )
            .unwrap();
        notes.paused = true;
        let model = Selection {
            model: Some("gpt-5.5".into()),
            effort: None,
        };
        let again = notes
            .send_again(dir, failed, AgentKind::Codex, model.clone())
            .unwrap();
        // The copy runs now, ahead of the waiting note.
        assert_eq!(notes.next().map(|note| note.id), Some(again));
        let order: Vec<u64> = notes.rows.iter().map(|note| note.id).collect();
        assert_eq!(order, [failed, again, waiting]);
        assert!(
            notes
                .send_again(dir, again, AgentKind::OpenCode, Selection::default())
                .is_err()
        );

        let notes = Notes::open(dir).unwrap();
        let (old, new) = (notes.get(failed).unwrap(), notes.get(again).unwrap());
        assert_eq!((old.state, old.agent), (State::Failed, AgentKind::Claude));
        assert_eq!((old.cost, &old.message), (Some(0.5), &reason));
        assert!(old.can_undo);
        assert_eq!((new.state, new.agent), (State::Queued, AgentKind::Codex));
        assert_eq!(new.model, model);
        assert!(new.cost.is_none() && new.message.is_none() && !new.can_undo);
        assert_eq!(new.marker, old.marker);
        assert_eq!(new.targets, old.targets);
        assert_ne!(new.before(dir), old.before(dir));
        assert!(dir.join(new.attachment().unwrap()).is_file());
        assert!(dir.join(old.attachment().unwrap()).is_file());
    }

    #[test]
    fn queued_section_survives_reopen_and_retry_but_not_a_new_edit() {
        use veecut_engine::project::TextPreset;
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let mut project = Project::new("Section", VideoKind::default(), Canvas::vertical());
        ops::apply(
            &mut project,
            &crate::timeline::preset_text(TextPreset::Hook, 0.0),
        )
        .unwrap();
        let draft = Draft::pin_section(&project, 1.0, 2.0, [1920, 1080]);
        let mut notes = Notes::default();
        let marker = Marker {
            at: draft.at.unwrap(),
            note: "Move the text up".into(),
            done: false,
            region: None,
            items: draft.items(),
        };
        let id = notes
            .enqueue(
                dir,
                &project,
                marker.clone(),
                draft.revision,
                true,
                AgentKind::Codex,
                Selection::default(),
                &draft,
            )
            .unwrap();
        let mut notes = Notes::open(dir).unwrap();
        let note = notes.get(id).unwrap();
        assert_eq!(note.section, draft.section);
        assert!(note.local_frame().is_none() && note.attachment().is_none());
        assert!(note.marker.items.is_empty() && note.anchored);
        project.markers.push(marker.clone());
        note.check_section(&project).unwrap();
        notes
            .transition(dir, id, State::Failed, None, None)
            .unwrap();
        let retry = notes
            .send_again(dir, id, AgentKind::Codex, Selection::default())
            .unwrap();
        let note = notes.get(retry).unwrap();
        assert_eq!(note.section, draft.section);
        note.check_section(&project).unwrap();
        project.captions.size *= 1.1;
        assert!(note.check_section(&project).is_err());
        assert!(
            notes
                .enqueue(
                    dir,
                    &project,
                    marker,
                    draft.revision,
                    true,
                    AgentKind::Codex,
                    Selection::default(),
                    &draft
                )
                .is_err()
        );
        assert_eq!(Notes::open(dir).unwrap().rows.len(), 2);
    }

    #[test]
    fn notes_saved_by_an_older_studio_still_load() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join(DIR);
        fs::create_dir_all(&root).unwrap();
        let index = r#"{"version": 1, "rows": [{
            "id": 7, "project": "old", "marker": {"at": 2.5, "note": "Trim the intro"},
            "frame": 75, "fps": 30.0, "revision": null, "anchored": true,
            "agent": "claude", "model": {"model": "opus"}, "state": "failed", "cost": 0.12,
            "message": "agent exited with exit status: 1", "frame_path": null, "targets": [],
            "can_undo": true, "share_frame": false}]}"#;
        fs::write(root.join("index.json"), index).unwrap();
        let notes = Notes::open(dir.path()).unwrap();
        let note = notes.get(7).unwrap();
        assert!(note.section.is_none());
        assert_eq!((note.agent, note.state), (AgentKind::Claude, State::Failed));
        assert_eq!(note.model.model.as_deref(), Some("opus"));
        assert_eq!(ran_with(note.agent, &note.model), "Claude Code · opus");
    }

    #[test]
    fn removing_a_note_keeps_its_files_until_the_list_is_saved() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let project = Project::new("remove", VideoKind::default(), Canvas::square());
        let mut notes = Notes::default();
        let picture = RgbaImage::from_pixel(8, 8, image::Rgba([0, 0, 0, 255]));
        let marker = Marker {
            at: 0.0,
            note: "Cut this".into(),
            done: false,
            region: None,
            items: Vec::new(),
        };
        let id = notes
            .enqueue(
                dir,
                &project,
                marker,
                None,
                true,
                AgentKind::OpenCode,
                Selection::default(),
                &Draft {
                    picture: Some(picture),
                    ..Default::default()
                },
            )
            .unwrap();
        let frame = dir.join(notes.get(id).unwrap().local_frame().unwrap());
        // A list that cannot be saved keeps the row, so its frame must stay too.
        notes.storage_error = true;
        assert!(notes.remove(dir, id).is_err());
        assert!(notes.get(id).is_some() && frame.is_file());
        notes.storage_error = false;
        notes.remove(dir, id).unwrap();
        assert!(notes.get(id).is_none() && !frame.exists());
    }

    #[test]
    fn receipt_counts_changes_by_identity_and_includes_track_controls() {
        let mut before = Project::new("Mix", VideoKind::Podcast, Canvas::landscape());
        let clip = |id, start| {
            Item::new(
                id,
                start,
                2.0,
                ItemBody::Clip(veecut_engine::project::Clip::new("source", 0.0)),
            )
        };
        before.main_mut().items = vec![clip("same", 0.0), clip("old", 2.0), clip("end", 4.0)];
        let mut after = before.clone();
        after.main_mut().items[1] = clip("new", 2.0);
        after.main_mut().items[2].duration = 1.0;
        after.main_mut().muted = true;
        let changes = change_lines(&before, &after);
        assert!(changes.contains(&"Main muted".to_string()));
        assert!(changes.contains(&"Main: 1 added, 1 removed, 1 changed".to_string()));
    }

    /// `cargo test -p veecut-studio note_history_repaint -- --ignored --nocapture`
    #[test]
    #[ignore = "measures the Agent tab on a long captioned edit"]
    fn note_history_repaint() {
        let tmp = tempfile::tempdir().unwrap();
        let mut project = Project::new("Interview", VideoKind::Podcast, Canvas::landscape());
        let captions = project
            .tracks
            .iter_mut()
            .find(|t| t.kind == veecut_engine::project::TrackKind::Captions)
            .unwrap();
        for i in 0..600 {
            captions.items.push(Item::new(
                format!("page-{i}"),
                2.0 * f64::from(i),
                2.0,
                ItemBody::Caption(Caption {
                    words: vec![Word {
                        text: "Interview".into(),
                        start: 0.0,
                        end: 1.0,
                        emphasis: false,
                    }],
                }),
            ));
        }
        let mut notes = Notes::default();
        let id = notes
            .enqueue(
                tmp.path(),
                &project,
                Marker {
                    at: 1.0,
                    note: "Make the captions larger".into(),
                    done: false,
                    region: None,
                    items: Vec::new(),
                },
                None,
                true,
                AgentKind::Codex,
                Selection::default(),
                &Draft::default(),
            )
            .unwrap();
        let mut note = notes.get(id).unwrap().clone();
        note.state = State::Done;
        note.can_undo = true;
        note.after_revision = fingerprint(&project);
        notes.rows = (1..=32).map(|id| Note { id, ..note.clone() }).collect();

        let ctx = egui::Context::default();
        let mut times = Vec::new();
        for frame in 0..15 {
            let start = std::time::Instant::now();
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        Pos2::ZERO,
                        egui::vec2(260.0, 480.0),
                    )),
                    ..Default::default()
                },
                |panel| {
                    ui(panel, &mut notes, &project, 0, &[], false);
                },
            );
            output.drop_without_applying_deltas();
            if frame > 1 {
                times.push(start.elapsed());
            }
        }
        times.sort_unstable();
        eprintln!(
            "Agent notes (32 runs, 600 caption pages): median {:?}",
            times[times.len() / 2]
        );
    }

    #[test]
    fn a_finished_note_lists_the_ops_change_and_why_undo_is_gone() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let before = Project::new("Before", VideoKind::default(), Canvas::square());
        let mut after = before.clone();
        after.captions.size = 0.08;
        let mut notes = Notes::default();
        let id = notes
            .enqueue(
                dir,
                &before,
                Marker {
                    at: 1.0,
                    note: "Bigger captions".into(),
                    done: false,
                    region: None,
                    items: Vec::new(),
                },
                None,
                true,
                AgentKind::OpenCode,
                Selection::default(),
                &Draft::default(),
            )
            .unwrap();
        before.save(&notes.get(id).unwrap().before(dir)).unwrap();
        after.save(&notes.get(id).unwrap().after(dir)).unwrap();
        notes
            .transition(dir, id, State::Working, None, None)
            .unwrap();
        notes
            .finish(
                dir,
                id,
                State::Done,
                None,
                None,
                (AgentKind::OpenCode, Selection::default()),
            )
            .unwrap();
        let note = Notes::open(dir).unwrap().get(id).unwrap().clone();
        assert!(
            note.changes
                .iter()
                .any(|line| line == "Caption look changed"),
            "{:?}",
            note.changes
        );
        assert_eq!(
            note.before_summary.as_deref(),
            Some("0:00 · 0 clips on Main")
        );
        let mut history = Notes::open(dir).unwrap();
        assert!(undo_block(&note, history.undo_revision(&after, 0), false).is_none());
        let mut renamed = after.clone();
        renamed.name = "Newer edit".into();
        assert_eq!(revision(&renamed), revision(&after));
        assert!(undo_block(&note, history.undo_revision(&renamed, 1), false).is_some());
        assert!(undo_block(&note, history.undo_revision(&after, 2), false).is_none());
        assert_eq!(
            undo_block(&note, history.undo_revision(&before, 3), false),
            Some(
                "Undo this note is not available: a later edit changed the project. Undo those edits first."
            )
        );
        assert_eq!(
            undo_block(&note, fingerprint(&after), true),
            Some("Undo this note is not available: wait for the agent to finish.")
        );
    }
}
