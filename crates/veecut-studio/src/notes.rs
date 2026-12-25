//! What people asked for in the prompt box, kept beside the project: the words, what they point at,
//! who did it, and the edit before and after. `note_flow.rs` runs them, `ask.rs` shows them.
use std::{
    collections::hash_map::DefaultHasher,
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
    actions::{self, InputKind, Inputs, Match},
    agent::{AgentKind, NoteSection, Selection, format_timecode},
    project::{Item, ItemBody, Marker, Project, Rect, Track, TrackKind},
    render,
};

use crate::{changes::Changes, landing::Moments, playback, theme};

const DIR: &str = ".veecut/notes";
pub(crate) const GONE: &str = "This request is not in the list any more.";
/// More than this many go, the oldest finished one first.
const LIMIT: usize = 64;
/// The time of a request about the whole video: nowhere on the ruler.
const NOWHERE: f64 = -1e6;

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

/// One of the engine's actions, for a request VeeCut does itself.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Step {
    pub action: String,
    pub inputs: Inputs,
    /// "Cut pauses, tight"
    pub text: String,
}

impl Step {
    /// As the engine takes it. None when this VeeCut has no such action.
    pub fn matched(&self) -> Option<Match> {
        Some(Match {
            action: actions::find(&self.action)?.id,
            inputs: self.inputs.clone(),
            text: self.text.clone(),
        })
    }
}

impl From<&Match> for Step {
    fn from(step: &Match) -> Self {
        Self {
            action: step.action.into(),
            inputs: step.inputs.clone(),
            text: step.text.clone(),
        }
    }
}

/// Something a request points at, with the number it has in the words: "clip 1", "area 2".
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Thing {
    pub n: u32,
    pub what: What,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum What {
    /// An item of the timeline, by its id: clip numbers change with a cut.
    Item(String),
    Moment(f64),
    Area {
        at: f64,
        region: Rect,
    },
    Part {
        from: f64,
        to: f64,
    },
}

impl Thing {
    fn item<'a>(&self, project: &'a Project) -> Option<(&'a Track, &'a Item)> {
        let What::Item(id) = &self.what else {
            return None;
        };
        let (track, item) = project.find(id)?;
        let track = &project.tracks[track];
        Some((track, &track.items[item]))
    }

    /// What the words call it.
    pub fn word(&self, project: &Project) -> String {
        let kind = match &self.what {
            What::Item(_) => match self.item(project) {
                Some((track, item)) => kind(track, item),
                None => "item",
            },
            What::Moment(_) => "moment",
            What::Area { .. } => "area",
            What::Part { .. } => "part",
        };
        format!("{kind} {}", self.n)
    }

    /// How a person knows it again: its first words, and when it is.
    pub fn label(&self, project: &Project) -> String {
        let clock = crate::timeline::format_clock;
        match &self.what {
            What::Item(_) => self.item(project).map_or("gone".into(), |(track, item)| {
                let words = crate::timeline::item_label(item, project, track.kind);
                format!("{} {}", crate::changes::quote(&words), clock(item.start))
            }),
            What::Moment(at) | What::Area { at, .. } => clock(*at),
            What::Part { from, to } => format!("{} to {}", clock(*from), clock(*to)),
        }
    }

    /// The time to be at when somebody looks at it.
    pub fn at(&self, project: &Project) -> Option<f64> {
        match &self.what {
            What::Item(_) => self.item(project).map(|(_, item)| item.start),
            What::Moment(at) | What::Area { at, .. } => Some(*at),
            What::Part { from, .. } => Some(*from),
        }
    }

    /// For an agent, which finds items by id.
    pub fn line(&self, project: &Project) -> String {
        let name = self.word(project);
        match &self.what {
            What::Item(id) => match self.item(project) {
                Some((track, item)) => format!(
                    "{name}: item {id:?} on track {:?}, {:.3} to {:.3} s, {:?}",
                    track.id,
                    item.start,
                    item.end(),
                    crate::timeline::item_label(item, project, track.kind)
                ),
                None => format!("{name}: item {id:?}, which is no longer there"),
            },
            What::Moment(at) => format!("{name}: {at:.3} s"),
            What::Area { at, region: r } => format!(
                "{name}: at {at:.3} s, x={:.4}, y={:.4}, width={:.4}, height={:.4} as fractions of the canvas from its top left",
                r.x, r.y, r.w, r.h
            ),
            What::Part { from, to } => format!("{name}: {from:.3} to {to:.3} s"),
        }
    }

    /// Goes along when an earlier request moves the footage.
    fn follow(&mut self, moments: &Moments) {
        match &mut self.what {
            What::Item(_) => {}
            What::Moment(at) | What::Area { at, .. } => *at = moments.follow(*at),
            What::Part { from, to } => {
                (*from, *to) = (moments.follow(*from), moments.follow(*to));
            }
        }
    }
}

/// What people call an item of the timeline.
pub(crate) fn kind(track: &Track, item: &Item) -> &'static str {
    match (&item.body, track.kind) {
        (ItemBody::Text(_), _) => "text",
        (ItemBody::Caption(_), _) => "caption",
        (ItemBody::Shape(_), _) => "shape",
        (ItemBody::Adjust(_), _) => "effect",
        (ItemBody::Clip(_), TrackKind::Audio) => "sound",
        (ItemBody::Clip(_), _) => "clip",
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Note {
    pub id: u64,
    project: String,
    /// The words, and what of the timeline they are about.
    pub marker: Marker,
    pub frame: u64,
    pub fps: f64,
    pub revision: Option<u64>,
    /// About its moment and items; otherwise about the whole video.
    pub anchored: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<NoteSection>,
    /// The agent that does it. None: VeeCut does `steps` itself.
    pub agent: Option<AgentKind>,
    pub model: Selection,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<Step>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub things: Vec<Thing>,
    /// Somebody typed the words, so Undo gives them back.
    #[serde(default)]
    pub typed: bool,
    pub state: State,
    pub cost: Option<f64>,
    pub message: Option<String>,
    /// It ended because somebody pressed Stop.
    #[serde(default)]
    pub stopped: bool,
    frame_path: Option<PathBuf>,
    targets: Vec<(String, f64, f64)>,
    can_undo: bool,
    share_frame: bool,
    /// What it did, from the edit before and after.
    #[serde(default)]
    pub changes: Vec<String>,
    #[serde(default)]
    pub times: Vec<f64>,
    /// How long the edit was before and after. None until both are saved.
    #[serde(default)]
    pub lengths: Option<[f64; 2]>,
    /// Edits made by hand while its agent worked. Going back takes them back too.
    #[serde(default)]
    pub mixed: usize,
    /// Fingerprints of the edit before and after, for as long as Undo can meet them.
    #[serde(skip)]
    pub prints: Option<[u64; 2]>,
}

/// A request on its way into the list.
#[derive(Default)]
pub(crate) struct Request {
    pub words: String,
    pub typed: bool,
    /// The moment it is about, or None for the whole video.
    pub at: Option<f64>,
    /// Where the playhead is.
    pub here: f64,
    pub items: Vec<String>,
    pub revision: Option<u64>,
    pub agent: Option<AgentKind>,
    pub model: Selection,
    pub steps: Vec<Step>,
}

impl Note {
    pub fn can_compare(&self) -> bool {
        self.lengths.is_some()
    }

    pub fn can_undo(&self) -> bool {
        self.can_undo
            && !self.changes.is_empty()
            && matches!(self.state, State::Done | State::Failed)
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
                "The edit changed. Mark the section again before you send this."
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

    /// What it changed, in a few words. None when it changed nothing.
    pub fn sentence(&self) -> Option<String> {
        (!self.changes.is_empty()).then(|| Changes::sentence(&self.changes))
    }

    /// "1:09 → 1:00", or nothing when the length is the same.
    pub fn length_change(&self) -> Option<String> {
        let [from, to] = self.lengths?.map(crate::timeline::format_clock);
        (from != to).then(|| format!("{from} → {to}"))
    }

    /// Who did it, or will: the agent with its model and effort, or VeeCut.
    pub fn who(&self) -> String {
        self.agent
            .map_or("VeeCut".into(), |agent| ran_with(agent, &self.model))
    }

    /// VeeCut asks others for something to do it.
    pub fn goes_online(&self) -> bool {
        let online = |step: &Step| actions::goes_online(&step.action);
        self.steps.iter().any(online)
    }

    /// What it cost, as far as anybody knows.
    pub fn price(&self) -> String {
        let Some(agent) = self.agent else {
            return if self.goes_online() {
                "Free, from picture sites".into()
            } else {
                "Free, on this computer".into()
            };
        };
        match (self.cost, agent.cost_note()) {
            (Some(cost), Some(what)) => format!("${cost:.2} {what}"),
            (Some(0.0), None) => "Free".into(),
            (Some(cost), None) => format!("${cost:.2}"),
            (None, _) => "Cost not reported".into(),
        }
    }

    /// Reads what it did from the edits saved before and after it.
    pub fn read_changes(&mut self, dir: &Path) {
        if let (Ok(before), Ok(after)) = (
            Project::load(&self.before(dir)),
            Project::load(&self.after(dir)),
        ) {
            self.set_changes(&before, &after, dir);
        }
    }

    pub fn set_changes(&mut self, before: &Project, after: &Project, dir: &Path) {
        let changes = crate::changes::between(before, after, dir);
        (self.changes, self.times) = (changes.lines, changes.times);
        self.lengths = Some([before.duration(), after.duration()]);
        self.prints = fingerprint(before)
            .zip(fingerprint(after))
            .map(|(a, b)| [a, b]);
    }

    /// The footage it is about moved while it waited.
    pub fn follow(&mut self, moments: &Moments) {
        if self.anchored {
            self.marker.at = moments.follow(self.marker.at);
        }
        for thing in &mut self.things {
            thing.follow(moments);
        }
        for step in &mut self.steps {
            let Some(action) = actions::find(&step.action) else {
                continue;
            };
            // A time without a default is a moment of the edit; the others are lengths.
            let moment = |id: &str| {
                let input = action.inputs.iter().find(|input| input.id == id);
                input.is_some_and(|input| {
                    matches!(input.kind, InputKind::Seconds { default: None, .. })
                        && matches!(id, "at" | "from" | "to")
                })
            };
            for (id, value) in &mut step.inputs {
                if moment(id)
                    && let Ok(at) = value.parse::<f64>()
                {
                    *value = format!("{:.2}", moments.follow(at));
                }
            }
        }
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
    /// The agent's run under way: whether the newest undo step is the edit before it.
    #[serde(skip)]
    pub landed: bool,
}

impl Default for Notes {
    fn default() -> Self {
        Self {
            version: 1,
            rows: Vec::new(),
            paused: false,
            storage_error: false,
            landed: false,
        }
    }
}

impl Notes {
    pub fn unfinished_edits(&self) -> impl DoubleEndedIterator<Item = &Note> {
        self.rows.iter().filter(|note| {
            matches!(note.state, State::Failed | State::Unknown) && !note.changes.is_empty()
        })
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
            bail!("They were saved by a newer VeeCut.");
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
        // One that ran in an older VeeCut, or was cut short, has not read its changes yet.
        for note in notes.rows.iter_mut().filter(|n| n.lengths.is_none()) {
            note.read_changes(dir);
        }
        Ok(notes)
    }

    fn recover(&mut self) -> bool {
        let mut changed = false;
        for note in &mut self.rows {
            if note.state == State::Working {
                if note.agent.is_some() {
                    note.state = State::Unknown;
                    note.message = Some("VeeCut was closed before it was done.".into());
                } else {
                    // VeeCut puts all it did in the edit at once, so there is nothing of it there.
                    note.state = State::Failed;
                    note.stopped = true;
                }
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
            bail!(
                "The earlier requests could not be read, so nothing new can be asked. Their files are as they were."
            );
        }
        let root = dir.join(DIR);
        fs::create_dir_all(&root)?;
        let ignore = root.join(".gitignore");
        if !ignore.exists() {
            fs::write(ignore, "*\n")?;
        }
        Ok(root)
    }

    pub fn enqueue(
        &mut self,
        dir: &Path,
        project: &Project,
        request: Request,
        draft: &Draft,
    ) -> Result<u64> {
        let picture = draft.picture()?;
        let id = self.new_id(dir)?;
        let fps = project.canvas.fps;
        let at = request.at.unwrap_or(NOWHERE);
        let targets = request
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
            frame: (request.at.unwrap_or(request.here) * fps).round().max(0.0) as u64,
            marker: Marker {
                at,
                note: request.words,
                done: false,
                region: draft.region,
                items: request.items,
                words: Vec::new(),
            },
            fps,
            revision: request.revision,
            anchored: request.at.is_some(),
            section: draft.section,
            agent: request.agent,
            model: request.model,
            steps: request.steps,
            things: draft.things.clone(),
            typed: request.typed,
            state: State::Queued,
            cost: None,
            message: None,
            stopped: false,
            frame_path: picture
                .is_some()
                .then(|| Path::new(DIR).join(format!("{id}.png"))),
            share_frame: draft.share,
            targets,
            can_undo: false,
            changes: Vec::new(),
            times: Vec::new(),
            lengths: None,
            mixed: 0,
            prints: None,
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

    /// Queues a request that failed, or that was taken back, again for `agent` as a new note: a
    /// fresh id, so it gets its own before and after snapshots, with the same marker, targets and
    /// frame. The old note stays as it was. The click is the go-ahead: the copy goes ahead of the
    /// queued notes, which may still name the agent that failed, and the queue's pause ends.
    pub fn send_again(
        &mut self,
        dir: &Path,
        id: u64,
        agent: AgentKind,
        model: Selection,
    ) -> Result<u64> {
        let old = self.get(id).context(GONE)?;
        if !matches!(old.state, State::Failed | State::Undone) {
            bail!("Only a request that did not work can be sent again.");
        }
        let mut note = Note {
            agent: Some(agent),
            model,
            steps: Vec::new(),
            state: State::Queued,
            cost: None,
            message: None,
            stopped: false,
            can_undo: false,
            changes: Vec::new(),
            times: Vec::new(),
            lengths: None,
            mixed: 0,
            prints: None,
            ..old.clone()
        };
        note.id = self.new_id(dir)?;
        if let Some(frame) = &note.frame_path {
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

    /// An id for one more note, after checking the notes can be saved and making room.
    fn new_id(&mut self, dir: &Path) -> Result<u64> {
        self.root(dir)?;
        if self.rows.len() >= LIMIT {
            let over = |note: &Note| !matches!(note.state, State::Queued | State::Working);
            let old = self.rows.iter().position(over);
            let old = old.context("Wait until some of the requests are done.")?;
            purge(dir, &self.rows.remove(old))?;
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

    /// The requests that wait, in the order they will run.
    pub fn waiting(&self) -> impl Iterator<Item = &Note> {
        self.rows.iter().filter(|note| note.state == State::Queued)
    }

    pub fn working(&self) -> Option<&Note> {
        self.rows.iter().find(|note| note.state == State::Working)
    }

    /// Somebody edited by hand: what waits goes along with the footage, and what an agent does
    /// from here on is an undo step of its own.
    pub fn edited(&mut self, moments: &Moments) {
        self.landed = false;
        for note in &mut self.rows {
            match note.state {
                State::Queued => note.follow(moments),
                State::Working => note.mixed += 1,
                _ => {}
            }
        }
    }

    pub fn get_mut(&mut self, id: u64) -> Option<&mut Note> {
        self.rows.iter_mut().find(|note| note.id == id)
    }

    pub fn next(&self) -> Option<&Note> {
        if self.paused || self.working().is_some() {
            return None;
        }
        self.waiting().next()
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
            .context(GONE)?;
        let next = &mut self.rows[index];
        if !matches!(
            (next.state, state),
            (State::Queued, State::Working | State::Failed)
                | (State::Working, State::Done | State::Failed | State::Unknown)
                // It has a question first.
                | (State::Working, State::Queued)
                | (State::Done | State::Failed, State::Undone)
                // Redo.
                | (State::Undone, State::Done)
        ) {
            bail!("that note cannot change from {:?} to {state:?}", next.state);
        }
        let previous_state = std::mem::replace(&mut next.state, state);
        let previous_cost = std::mem::replace(&mut next.cost, cost);
        let previous_message = std::mem::replace(&mut next.message, message);
        let can_undo = matches!(previous_state, State::Working | State::Undone)
            && matches!(state, State::Done | State::Failed);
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
        by: Option<(AgentKind, Selection)>,
    ) -> Result<()> {
        let note = self.get_mut(id).context(GONE)?;
        if note.lengths.is_none() {
            note.read_changes(dir);
        }
        let sent = (note.agent, note.model.clone());
        if let Some((agent, model)) = by {
            (note.agent, note.model) = (Some(agent), model);
        }
        let result = self.transition(dir, id, state, cost, message);
        if result.is_err()
            && let Some(note) = self.get_mut(id)
        {
            (note.agent, note.model) = sent;
        }
        result
    }

    pub fn remove(&mut self, dir: &Path, id: u64) -> Result<()> {
        let index = self
            .rows
            .iter()
            .position(|note| note.id == id)
            .context(GONE)?;
        if self.rows[index].state == State::Working {
            bail!("Stop it before you remove it.");
        }
        // The index is saved first, so a failed save never leaves a row pointing at deleted files.
        let note = self.rows.remove(index);
        if let Err(error) = self.save(dir) {
            self.rows.insert(index, note);
            return Err(error);
        }
        purge(dir, &note).context("It was removed, but its files could not be deleted.")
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
    /// Put its words back in the box.
    Reuse(u64),
    Resume,
    /// Queue a copy of a failed note for this agent.
    SendAgain(u64, AgentKind),
}

/// What the request being written points at.
#[derive(Default)]
pub(crate) struct Draft {
    /// The moment on the picture it was begun at. Set as soon as it points at anything.
    pub at: Option<f64>,
    pub section: Option<NoteSection>,
    section_clock: String,
    pub things: Vec<Thing>,
    /// The spot that was circled last, and the frame it is on.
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

    /// "Section 00:03:00–00:03:15"
    pub fn section_name(&self) -> Option<&str> {
        self.section.map(|_| self.section_clock.as_str())
    }

    /// Points at one more thing, and says which number it got. A moment takes the place of the
    /// one before it.
    pub fn point(&mut self, what: What, at: f64) -> u32 {
        let same = |old: &Thing| match (&old.what, &what) {
            (What::Moment(_), What::Moment(_)) => true,
            (What::Item(old), What::Item(new)) => old == new,
            _ => false,
        };
        self.at = Some(at);
        if let Some(old) = self.things.iter_mut().find(|old| same(old)) {
            old.what = what;
            return old.n;
        }
        let n = self.things.iter().map(|thing| thing.n).max().unwrap_or(0) + 1;
        self.things.push(Thing { n, what });
        n
    }

    /// The stretch of time it points at.
    pub fn part(&self) -> Option<(f64, f64)> {
        self.things.iter().rev().find_map(|thing| match thing.what {
            What::Part { from, to } => Some((from, to)),
            _ => None,
        })
    }

    /// Takes a thing off again.
    pub fn forget(&mut self, n: u32) {
        let Some(index) = self.things.iter().position(|thing| thing.n == n) else {
            return;
        };
        let gone = self.things.remove(index).what;
        if let What::Area { region, .. } = gone
            && self.region == Some(region)
        {
            (self.region, self.capture, self.picture) = (None, None, None);
            (self.capture_error, self.share) = (None, false);
            self.candidates.clear();
        }
        if self.things.is_empty() && self.section.is_none() {
            *self = Self::default();
        }
    }

    /// Takes a picture of the frame at `at` with the circled spot on it, and finds what is there.
    pub fn circle(&mut self, at: f64, r: Rect, project: &Project, dir: &Path, ctx: &egui::Context) {
        self.point(What::Area { at, region: r }, at);
        self.region = Some(r);
        (self.picture, self.capture_error, self.share) = (None, None, false);
        self.candidates.clear();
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

    /// The marked frame is still being drawn.
    pub fn capturing(&self) -> bool {
        self.capture.is_some()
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

    /// The items it points at: named ones, and those under the circle.
    pub fn items(&self) -> Vec<String> {
        let named = self.things.iter().filter_map(|thing| match &thing.what {
            What::Item(id) => Some(id),
            _ => None,
        });
        let mut items: Vec<String> = named.cloned().collect();
        for candidate in self.candidates.iter().filter(|c| c.selected) {
            if !items.contains(&candidate.id) {
                items.push(candidate.id.clone());
            }
        }
        items
    }

    /// What is under the circle, to tick, and whether the agent gets the picture of it.
    pub fn circle_ui(&mut self, ui: &mut egui::Ui) {
        if self.capture.is_some() {
            crate::theme::busy(ui);
        }
        if let Some(error) = &self.capture_error {
            ui.colored_label(theme::BAD, error);
        }
        if !self.candidates.is_empty() {
            ui.weak("In the circle");
        }
        for candidate in &mut self.candidates {
            ui.checkbox(&mut candidate.selected, &candidate.label);
        }
        if self.picture.is_some() {
            ui.separator();
            crate::kit::toggle_row(ui, "Send picture", &mut self.share);
            ui.small(if self.share {
                "The agent's company gets this picture."
            } else {
                "The picture stays on this computer."
            });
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

/// "Codex · gpt-5.5 · high": the agent and the model and effort the note ran with.
fn ran_with(agent: AgentKind, model: &Selection) -> String {
    let mut label = agent.label().to_owned();
    for part in [&model.model, &model.effort].into_iter().flatten() {
        label.push_str(" · ");
        label.push_str(part);
    }
    label
}

/// Visual revision of the source project, excluding markers and unrelated workflow state.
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

pub(crate) fn fingerprint(value: &impl Serialize) -> Option<u64> {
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
                    .map_or_else(|| "Clip".into(), crate::app::asset_name),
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

/// The circle around a spot, with its number when it has one.
pub(crate) fn draw(ui: &egui::Ui, picture: egui::Rect, r: Rect, dashed: bool, n: Option<u32>) {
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
    if let Some(n) = n {
        pin(&painter, pt(-0.75 * std::f32::consts::PI), n);
    }
}

/// The number a thing has in the words, where it is on the picture or the timeline.
pub(crate) fn pin(painter: &egui::Painter, at: Pos2, n: u32) {
    painter.circle_filled(at, 9.0, theme::HOT);
    painter.text(
        at,
        egui::Align2::CENTER_CENTER,
        n,
        theme::semibold(11.0),
        egui::Color32::BLACK,
    );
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

    fn request(words: &str, at: f64, agent: AgentKind) -> Request {
        Request {
            words: words.into(),
            typed: true,
            at: Some(at),
            agent: Some(agent),
            ..Default::default()
        }
    }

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
        let draft = Draft {
            picture: Some(picture),
            region: Some(region),
            ..Default::default()
        };
        let asked = request("Move this", 0.0, AgentKind::OpenCode);
        let id = notes.enqueue(dir, &project, asked, &draft).unwrap();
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
            let asked = request(text, 6.0, AgentKind::OpenCode);
            notes
                .enqueue(dir, &project, asked, &Draft::default())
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
        let mut notes = Notes::default();
        let asked = request("Cut the pause", 0.0, AgentKind::Claude);
        let id = notes
            .enqueue(dir, &project, asked, &Draft::default())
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
                Some((AgentKind::Codex, model.clone())),
            )
            .unwrap();
        // A refused change leaves the row as it was.
        let refused = (AgentKind::OpenCode, Selection::default());
        assert!(
            notes
                .finish(dir, id, State::Done, None, None, Some(refused))
                .is_err()
        );
        assert_eq!(notes.get(id).unwrap().agent, Some(AgentKind::Codex));
        let notes = Notes::open(dir).unwrap();
        let note = notes.get(id).unwrap();
        assert_eq!(
            (note.state, note.agent),
            (State::Done, Some(AgentKind::Codex))
        );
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
        let draft = Draft {
            picture: Some(picture),
            region: Some(Rect::FULL),
            share: true,
            ..Default::default()
        };
        let asked = request("Bigger captions", 1.0, AgentKind::Claude);
        let failed = notes.enqueue(dir, &project, asked, &draft).unwrap();
        notes
            .transition(dir, failed, State::Working, None, None)
            .unwrap();
        let reason = Some("Claude hit its limit.".to_string());
        notes
            .transition(dir, failed, State::Failed, Some(0.5), reason.clone())
            .unwrap();
        // A note still addressed to Claude Code waits in the paused queue.
        let asked = request("Then trim the end", 2.0, AgentKind::Claude);
        let waiting = notes
            .enqueue(dir, &project, asked, &Draft::default())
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
        assert_eq!(
            (old.state, old.agent),
            (State::Failed, Some(AgentKind::Claude))
        );
        assert_eq!((old.cost, &old.message), (Some(0.5), &reason));
        assert!(old.can_undo);
        assert_eq!(
            (new.state, new.agent),
            (State::Queued, Some(AgentKind::Codex))
        );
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
        let asked = || Request {
            revision: draft.revision,
            ..request("Move the text up", 1.0, AgentKind::Codex)
        };
        let id = notes.enqueue(dir, &project, asked(), &draft).unwrap();
        let mut notes = Notes::open(dir).unwrap();
        let note = notes.get(id).unwrap();
        assert_eq!(note.section, draft.section);
        assert!(note.local_frame().is_none() && note.attachment().is_none());
        assert!(note.marker.items.is_empty() && note.anchored);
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
        assert!(notes.enqueue(dir, &project, asked(), &draft).is_err());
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
        assert_eq!(
            (note.agent, note.state),
            (Some(AgentKind::Claude), State::Failed)
        );
        assert_eq!(note.model.model.as_deref(), Some("opus"));
        assert_eq!(note.who(), "Claude · opus");
    }

    #[test]
    fn removing_a_note_keeps_its_files_until_the_list_is_saved() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let project = Project::new("remove", VideoKind::default(), Canvas::square());
        let mut notes = Notes::default();
        let picture = RgbaImage::from_pixel(8, 8, image::Rgba([0, 0, 0, 255]));
        let draft = Draft {
            picture: Some(picture),
            ..Default::default()
        };
        let asked = request("Cut this", 0.0, AgentKind::OpenCode);
        let id = notes.enqueue(dir, &project, asked, &draft).unwrap();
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
    fn what_a_request_did_is_read_from_the_edits_and_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let before = Project::new("Before", VideoKind::default(), Canvas::square());
        let mut after = before.clone();
        after.canvas = Canvas::vertical();
        let mut notes = Notes::default();
        let asked = request("Make it vertical", 1.0, AgentKind::OpenCode);
        let id = notes
            .enqueue(dir, &before, asked, &Draft::default())
            .unwrap();
        before.save(&notes.get(id).unwrap().before(dir)).unwrap();
        after.save(&notes.get(id).unwrap().after(dir)).unwrap();
        notes
            .transition(dir, id, State::Working, None, None)
            .unwrap();
        let by = Some((AgentKind::OpenCode, Selection::default()));
        notes
            .finish(dir, id, State::Done, Some(0.0), None, by)
            .unwrap();
        let note = Notes::open(dir).unwrap().get(id).unwrap().clone();
        assert_eq!(note.sentence().as_deref(), Some("Now vertical"));
        assert!(note.can_undo() && note.can_compare());
    }

    #[test]
    fn a_free_request_cut_short_by_closing_studio_left_nothing_behind() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let project = Project::new("Cut", VideoKind::default(), Canvas::square());
        let mut notes = Notes::default();
        let free = Request {
            agent: None,
            ..request("Cut the pauses", 0.0, AgentKind::Claude)
        };
        let paid = request("Make it funny", 0.0, AgentKind::Claude);
        for asked in [free, paid] {
            let id = notes
                .enqueue(dir, &project, asked, &Draft::default())
                .unwrap();
            notes
                .transition(dir, id, State::Working, None, None)
                .unwrap();
        }
        let notes = Notes::open(dir).unwrap();
        let ended: Vec<_> = notes.rows.iter().map(|n| (n.state, n.stopped)).collect();
        // What an agent had saved by then may be there.
        assert_eq!(ended, [(State::Failed, true), (State::Unknown, false)]);
        assert_eq!(notes.unfinished_edits().count(), 0, "neither changed it");
    }
}
