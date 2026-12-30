//! What becomes of a request: pointing at what it is about, sending it, doing it with the engine's
//! simple edits or an agent, saying what came of it, and taking it back.
use veecut_engine::{
    actions::{self, Match, NothingToDo, Paid, Scene},
    agent::AgentKind,
    fix::Fix,
    generate::Media,
};

use super::ask::{Change, Says, mind};
use super::*;
use crate::{
    changes::{self, Changes},
    landing::Moments,
    notes::{GONE, Note, Request, State as NoteState, Step, What},
};

/// More places are named by how many there are.
const PINNED: usize = 4;

/// What was selected and where the playhead was when Point was turned on.
pub(super) struct Pointing {
    selection: HashSet<String>,
    /// Where the playhead was pressed, while it is dragged.
    from: Option<f64>,
}

/// A request VeeCut does itself, on a thread.
pub(super) struct Run {
    pub id: u64,
    /// The edit it began from. Another one by the time it is done means doing it again.
    edit: (u64, u64),
    job: Job<Made>,
}

impl Run {
    /// What it is at.
    pub(super) fn line(&self) -> &str {
        self.job.latest()
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        self.job.cancel();
    }
}

/// What the steps do, as one line: "Cut pauses, bigger captions".
pub(super) fn in_words(steps: &[Step]) -> String {
    let Some((first, rest)) = steps.split_first() else {
        return String::new();
    };
    let mut words = first.text.clone();
    for step in rest {
        words.push_str(", ");
        words.push_str(&changes::go_on(&step.text));
    }
    words
}

/// What came of [`Run`].
enum Made {
    Done(Box<actions::Done>, Changes),
    /// The edit already is what was asked for, and why.
    Nothing(String),
    /// It needs these models first.
    Download(Vec<actions::Download>),
}

impl Studio {
    /// Point is on: a drag circles a spot on the paused picture, and letting go starts the note
    /// about it and turns Point off.
    pub(super) fn circle(&mut self, ui: &egui::Ui, response: &egui::Response, picture: egui::Rect) {
        if !self.preview_current() || !picture.is_positive() {
            self.note_draft.drag = None;
            return;
        }
        if response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        let (pointer, press, release) = ui.input(|input| {
            (
                input.pointer.interact_pos(),
                input.pointer.primary_pressed(),
                input.pointer.primary_released(),
            )
        });
        if press && response.contains_pointer() {
            self.note_draft.drag = pointer;
        }
        if let Some(start) = self.note_draft.drag {
            if let Some(end) = pointer {
                let region = notes::region(picture, start, end);
                if release {
                    self.begin_note(Some(region), ui.ctx());
                } else {
                    notes::draw(ui, picture, region, false, None);
                }
            }
            if release {
                self.note_draft.drag = None;
                self.picture.point = false;
            }
        }
    }

    /// The circles of the request being written, on the frames they belong to, or that of the one
    /// being looked at.
    pub(super) fn draw_circle(&self, ui: &egui::Ui, picture: egui::Rect) {
        if !self.preview_current() || self.note_draft.drag.is_some() {
            return;
        }
        let Some(doc) = &self.document else { return };
        let same_frame = |at: f64| {
            (at - playback::paused_frame_time(&doc.project, self.playhead)).abs()
                < 0.5 / doc.project.canvas.fps
        };
        let mut drawn = false;
        for thing in &self.note_draft.things {
            if let What::Area { at, region } = thing.what
                && same_frame(at)
            {
                notes::draw(ui, picture, region, false, Some(thing.n));
                drawn = true;
            }
        }
        if !drawn
            && let Some(note) = self.ask.shown.and_then(|id| self.notes.get(id))
            && same_frame(note.marker.at)
            && let Some(region) = note.marker.region
        {
            notes::draw(ui, picture, region, true, None);
        }
    }

    /// Opens the box about what is selected.
    pub(super) fn ask_selection(&mut self, ctx: &egui::Context) {
        let Some(doc) = &self.document else { return };
        let Some(at) = selection_time(&doc.project, &self.selection, self.playhead) else {
            self.post_status(
                StatusKind::Warning,
                "Show the selected track to ask about its items.",
            );
            return;
        };
        self.seek(at);
        (self.ask.scope, self.ask.whole) = (None, false);
        let items = self.scope_items();
        if !self.services.prompt.is_empty() {
            self.ask.scope = Some(items);
        }
        self.open_ask(ctx);
    }

    /// Opens the box about this moment, or about `region` of the picture here.
    pub(super) fn begin_note(&mut self, region: Option<Rect>, ctx: &egui::Context) {
        if self.note_draft.section.is_some() {
            self.ask.show();
            self.post_status(
                StatusKind::Warning,
                "Send or clear the marked section first.",
            );
            return;
        }
        if self.playback.playing {
            self.toggle_play(ctx);
        }
        let Some(doc) = &self.document else { return };
        let at = playback::paused_frame_time(&doc.project, self.playhead);
        match region {
            Some(region) => self.attach(What::Area { at, region }, ctx),
            None => self.attach(What::Moment(at), ctx),
        }
    }

    /// Points the request at one more thing, and names it in the words when there are any.
    pub(super) fn attach(&mut self, what: What, ctx: &egui::Context) {
        self.expanded_preview = false;
        let Some(doc) = &self.document else { return };
        let at = playback::paused_frame_time(&doc.project, self.playhead);
        let n = match what {
            What::Area { at, region } => {
                self.note_draft
                    .circle(at, region, &doc.project, doc.dir(), ctx);
                self.note_draft.things.last().map_or(1, |thing| thing.n)
            }
            what => self.note_draft.point(what, at),
        };
        self.note_draft.revision = notes::revision(&doc.project);
        let thing = self.note_draft.things.iter().find(|thing| thing.n == n);
        let word = thing.map(|thing| thing.word(&doc.project));
        self.ask.shown = None;
        let gap = self.ask.gap.take();
        let written = !self.services.prompt.is_empty() || gap.is_some();
        if let Some(word) = word.filter(|word| written && !self.services.prompt.contains(word)) {
            let end = self.services.prompt.chars().count();
            let end = self.put_in(gap.unwrap_or(end), &word);
            ask::set_cursor(ctx, end);
        }
        self.open_ask(ctx);
    }

    /// Turns Point on: the next circle, clip or stretch of time goes to the request.
    pub(super) fn start_pointing(&mut self, ctx: &egui::Context) {
        self.expanded_preview = false;
        self.picture.point = true;
        self.ask.pointing = None;
        if self.playback.playing {
            self.toggle_play(ctx);
        }
        ctx.memory_mut(|memory| memory.surrender_focus(note_field()));
    }

    /// While Point is on, a clicked item or a drag along the ruler is what it marks.
    fn poll_pointing(&mut self, ctx: &egui::Context) {
        if !self.picture.point {
            self.ask.pointing = None;
            return;
        }
        let scrubbing = self.timeline.scrubbing();
        let playhead = self.playhead;
        let pointing = self.ask.pointing.get_or_insert_with(|| Pointing {
            selection: self.selection.clone(),
            from: None,
        });
        if self.selection != pointing.selection && !self.selection.is_empty() {
            let new = self.selection.difference(&pointing.selection);
            let mut items: Vec<String> = new.cloned().collect();
            if items.is_empty() {
                items = self.selection.iter().cloned().collect();
            }
            items.truncate(PINNED);
            self.picture.point = false;
            for id in items {
                self.attach(What::Item(id), ctx);
            }
        } else if scrubbing {
            pointing.from.get_or_insert(playhead);
        } else if let Some(from) = pointing.from {
            let (from, to) = (from.min(playhead), from.max(playhead));
            self.picture.point = false;
            self.attach(
                if to - from < 0.2 {
                    What::Moment(to)
                } else {
                    What::Part { from, to }
                },
                ctx,
            );
        }
    }

    /// Everything a request needs between frames: what the words mean, what is pointed at, the
    /// one that is running and the next one.
    pub(super) fn poll_requests(&mut self, ctx: &egui::Context) {
        self.poll_pointing(ctx);
        self.poll_voice(ctx);
        self.think();
        if self.ask.sending && self.ask.mind.settled() && !self.note_draft.capturing() {
            self.ask.sending = false;
            self.decide(ctx);
        }
        if let Some(run) = &mut self.ask.run
            && let Some(result) = run.job.finished()
        {
            self.finish_run(result);
        }
        self.go_on_with(ctx);
        self.dispatch_note();
    }

    /// Does the button that a request ended with, once the request is done.
    fn go_on_with(&mut self, ctx: &egui::Context) {
        let Some((id, order)) = self.ask.then else {
            return;
        };
        let done = self.notes.get(id).map(|note| note.state);
        if matches!(done, Some(NoteState::Queued | NoteState::Working)) {
            return;
        }
        self.ask.then = None;
        if done == Some(NoteState::Done) {
            self.do_order(order, ctx);
        }
    }

    /// Keeps the box's own understanding up to date with the edit and the words.
    fn think(&mut self) {
        let Some(doc) = &self.document else { return };
        // While it plays the next steps stay what they were.
        let at = if self.playback.playing {
            self.playback.from
        } else {
            self.playhead
        };
        let mut selection = self.scope_items();
        let mut at = at;
        let things = &self.note_draft.things;
        if let [thing] = things.as_slice() {
            at = thing.at(&doc.project).unwrap_or(at);
            if let What::Item(id) = &thing.what {
                selection = vec![id.clone()];
            }
        }
        // A list is open, or it is more than one thing: not words to understand yet.
        let words = self.services.prompt.trim();
        let words = if words.starts_with('/') || self.note_draft.section.is_some() {
            None
        } else {
            mind::plain_words(words, things, &doc.project)
        };
        self.ask.mind.think(
            &self.workspace,
            doc,
            self.epoch,
            at,
            selection,
            words.unwrap_or_default(),
        );
    }

    /// What VeeCut does itself for the words in the box. None when an agent has to.
    pub(super) fn here(&self) -> Option<Vec<Step>> {
        if self.note_draft.section.is_some() {
            return None;
        }
        mind::fit(&self.ask.mind.answer.matches, &self.note_draft.things)
    }

    /// What Higgsfield could make of the words in the box, when they are about nothing else.
    pub(super) fn paid(&self) -> Option<&Paid> {
        let alone = self.note_draft.section.is_none() && self.note_draft.things.is_empty();
        self.ask.mind.answer.paid.as_ref().filter(|_| alone)
    }

    /// Opens the form for something that costs credits, with the words in it. Nothing is asked or
    /// spent before a press there.
    fn open_paid(&mut self, paid: Paid) {
        self.expanded_preview = false;
        self.browse.tab = Tab::Audio;
        let (part, media, words) = match paid {
            Paid::Song(words) => ("music", Media::Song, words),
            Paid::Sound(words) => ("sounds", Media::Sound, words),
            Paid::Voice { text, voice } => {
                self.browse.audio.go_to("voice", String::new());
                return self.browse.audio.voice.prepare(text, voice);
            }
        };
        self.browse.audio.go_to(part, String::new());
        self.open_maker(media, &words);
    }

    /// Sends what is in the box, as soon as VeeCut knows whether it can do it itself.
    pub(super) fn send(&mut self, ctx: &egui::Context) {
        self.finish_typing();
        self.ask.sending = !self.services.prompt.trim().is_empty();
        ctx.request_repaint();
    }

    fn decide(&mut self, ctx: &egui::Context) {
        if self.services.prompt.trim().is_empty() {
            return;
        }
        if let Some(paid) = self.paid() {
            self.open_paid(paid.clone());
            self.services.prompt.clear();
            self.ask.emptied();
            self.ask.close(ctx);
            return;
        }
        let Some(here) = self.here() else {
            self.decide_who(ctx);
            return;
        };
        // Said more than once, it is asked which one is meant.
        let answer = &self.ask.mind.answer;
        let there = |(at, steps): &(f64, Vec<Match>)| {
            Some((*at, mind::fit(steps, &self.note_draft.things)?))
        };
        let places: Vec<_> = answer.places.iter().filter_map(there).collect();
        if places.len() > 1 {
            self.ask.says = Some(Says::Which(places));
            self.ask.show();
            return;
        }
        self.send_here(here, ctx);
    }

    /// Finds out who does what VeeCut's own edits cannot: a button of the window, the connected
    /// agent, or nobody yet. The words stay in the box until there is someone to send them to.
    fn decide_who(&mut self, ctx: &egui::Context) {
        if let Some(order) = self.order() {
            self.obey(order, ctx);
            return;
        }
        let section = self.note_draft.section.is_some();
        // A thing that is only named is picked by hand, which is free, also with an agent.
        let place = ask::orders::to_pick(&self.services.prompt);
        let near = self.ask.mind.answer.near.open;
        let place = place.or(near.filter(|_| self.services.agent.is_none()));
        if let Some(place) = place.filter(|_| !section) {
            if let Some(at) = ask::orders::which_end(&self.services.prompt) {
                self.seek(at);
            }
            self.words_done(ctx);
            self.open_place(place, ctx);
            return;
        }
        if let Some(kind) = self.services.agent {
            // While they are being checked it can wait in the queue.
            if self.services.agents_ready()
                && let Some(why) = self.services.note_disabled_reason(kind)
            {
                self.ask.says = Some(Says::CannotRun(why));
                return;
            }
            self.send_off(Vec::new(), Some(kind), ctx);
            return;
        }
        let vague = !section && ask::orders::vague(&self.services.prompt);
        let ideas = vague && !self.ask.mind.suggestions(self.ask.last).is_empty();
        self.ask.says = Some(if ideas { Says::Ideas } else { Says::NeedsAgent });
        self.ask.show();
    }

    /// Does the request in the box with `steps`, and then what it ended with.
    pub(super) fn send_here(&mut self, steps: Vec<Step>, ctx: &egui::Context) {
        let then = self.ask.mind.answer.then;
        if self.send_off(steps, None, ctx) {
            self.ask.then = self.ask.shown.zip(then);
        }
    }

    /// Puts what is in the box in the queue and empties it. False when that did not work.
    fn send_off(
        &mut self,
        steps: Vec<Step>,
        agent: Option<AgentKind>,
        ctx: &egui::Context,
    ) -> bool {
        let words = self.services.prompt.trim().to_owned();
        let draft = std::mem::take(&mut self.note_draft);
        match self.enqueue(words, true, steps, agent, &draft) {
            Ok(()) => {
                self.services.prompt.clear();
                self.ask.emptied();
                self.ask.close(ctx);
                true
            }
            Err(error) => {
                self.note_draft = draft;
                self.notice(format!("Could not send this: {error:#}"));
                false
            }
        }
    }

    /// What helps with a note to check.
    pub(super) fn take_way_out(&mut self, fix: &Fix) {
        let act = |id: &str| {
            let action = actions::find(id)?;
            Some(Step {
                action: action.id.into(),
                inputs: actions::Inputs::new(),
                text: action.name.into(),
            })
        };
        // VeeCut finds them for a voice without any. What it finds there can be changed by hand.
        let faceless =
            (self.document.as_ref()).is_some_and(|doc| actions::without_pictures(&doc.project));
        match fix {
            Fix::Pictures if faceless => {
                if let Some(step) = act("find_pictures") {
                    self.run_step(step);
                }
            }
            Fix::OpeningTitle => self.add_opening_title(),
            Fix::Pictures => {
                self.browse.tab = Tab::Media;
                self.browse.media.part = media::Part::Stock;
            }
            Fix::Music => {
                self.browse.tab = Tab::Audio;
                self.browse.audio.go_to("music", String::new());
            }
            Fix::ShowWhole => {
                if let Some(step) = act("fill_sides") {
                    self.run_step(step);
                }
            }
            _ => return,
        }
        self.menus.review = false;
        self.expanded_preview = false;
    }

    /// Does a suggestion at once. What is being written in the box stays there.
    pub(super) fn run_suggestion(&mut self, suggestion: &actions::Suggestion) {
        if suggestion.action == "add_title" {
            // Its words are only an example: here they are typed on the picture.
            self.add_opening_title();
            return;
        }
        self.run_step(Step {
            action: suggestion.action.into(),
            inputs: suggestion.inputs.clone(),
            text: suggestion.text.clone(),
        });
    }

    pub(super) fn run_step(&mut self, step: Step) {
        let words = step.text.clone();
        let sent = self.enqueue(words, false, vec![step], None, &Draft::default());
        if let Err(error) = sent {
            self.notice(format!("{error:#}"));
        }
    }

    /// Does `steps` for the words in the box, which ask for more than that.
    pub(super) fn send_steps(&mut self, steps: Vec<Step>) {
        let words = in_words(&steps);
        let sent = self.enqueue(words, false, steps, None, &Draft::default());
        if let Err(error) = sent {
            self.notice(format!("{error:#}"));
        }
    }

    /// Puts a request in the queue: for `agent`, or for VeeCut itself when there is none.
    fn enqueue(
        &mut self,
        words: String,
        typed: bool,
        steps: Vec<Step>,
        agent: Option<AgentKind>,
        draft: &Draft,
    ) -> Result<()> {
        if draft.section.is_some() {
            self.reload_external(false)?;
        }
        let mut items = draft.items();
        if draft.section.is_none() {
            for id in self.scope_items() {
                if !items.contains(&id) {
                    items.push(id);
                }
            }
        }
        let doc = self.document.as_ref().context("no project is open")?;
        if let Some(field) = &doc.locked {
            anyhow::bail!(document::locked_message(field));
        }
        let revision = notes::revision(&doc.project);
        if draft.region.is_some() && draft.revision != revision {
            anyhow::bail!(
                "The picture changed after you circled it. Take the circle off and mark it again."
            );
        }
        let chosen: HashSet<String> = items.iter().cloned().collect();
        let first = draft.things.first();
        let about = first.and_then(|thing| thing.at(&doc.project));
        let here = playback::paused_frame_time(&doc.project, self.playhead);
        let at = about
            .or(draft.at)
            .or_else(|| selection_time(&doc.project, &chosen, here));
        let id = self.notes.enqueue(
            doc.dir(),
            &doc.project,
            Request {
                words,
                typed,
                at,
                here: at.unwrap_or(here),
                items,
                revision: draft.revision.or(revision),
                agent,
                model: agent
                    .map_or_else(Default::default, |kind| self.services.note_settings(kind)),
                steps,
            },
            draft,
        )?;
        self.ask.shown = Some(id);
        // The answer to the new request takes the place of the last one.
        self.ask.says = None;
        self.dispatch_note();
        Ok(())
    }

    /// Starts the next request in the queue, when nothing else runs.
    pub(super) fn dispatch_note(&mut self) {
        let busy = self.services.agent_busy || self.ask.run.is_some();
        // A question about the first one holds up the rest.
        let asks = matches!(self.ask.says, Some(Says::Model(..)));
        let checking = !self.services.agents_ready();
        let Some(note) = due_note(&self.notes, busy || asks, checking).cloned() else {
            return;
        };
        let started = if note.agent.is_some() {
            self.start_agent(&note)
        } else {
            self.start_run(&note)
        };
        if let Err(error) = started {
            let message = format!("{error:#}");
            if let Some(doc) = &self.document
                && let Err(storage) = self.notes.transition(
                    doc.dir(),
                    note.id,
                    NoteState::Failed,
                    None,
                    Some(message.clone()),
                )
            {
                self.notes.paused = true;
                self.notice(format!("{message}; could not save its state: {storage:#}"));
            } else {
                self.ask.says = Some(Says::Failed(note.id));
            }
        }
    }

    fn start_agent(&mut self, note: &Note) -> Result<()> {
        let agent = note.agent.context("an agent does this")?;
        self.services.reread();
        if let Some(reason) = self.services.note_disabled_reason(agent) {
            anyhow::bail!("{reason}");
        }
        self.save()?;
        let doc = self.document.as_ref().context("no project is open")?;
        note.check_section(&doc.project)?;
        if note.target_missing(&doc.project) {
            anyhow::bail!(
                "What this was about was moved or removed. Point at it again and send it."
            );
        }
        if note
            .attachment()
            .is_some_and(|path| !doc.dir().join(path).is_file())
        {
            anyhow::bail!("The shared frame is missing.");
        }
        doc.project.save(&note.before(doc.dir()))?;
        self.notes
            .transition(doc.dir(), note.id, NoteState::Working, None, None)?;
        self.notes.landed = false;
        self.timeline.clear_marks();
        self.ask.says = None;
        self.ask.patient = None;
        let before = self.last_done(note.id);
        let before = before
            .as_ref()
            .map(|(words, did)| (words.as_str(), did.as_str()));
        self.services.start_note(
            &self.workspace,
            &doc.path,
            &doc.project,
            note,
            agent,
            before,
        );
        Ok(())
    }

    /// The words and the changes of the request before `id`, when that one worked.
    fn last_done(&self, id: u64) -> Option<(String, String)> {
        let rows = self.notes.rows.iter().rev();
        let before = rows.skip_while(|note| note.id != id).nth(1)?;
        (before.state == NoteState::Done)
            .then(|| Some((before.marker.note.clone(), before.sentence()?)))
            .flatten()
    }

    /// Does a request with the engine's simple edits, on a copy of the edit.
    fn start_run(&mut self, note: &Note) -> Result<()> {
        let mut steps: Vec<Match> = note
            .steps
            .iter()
            .map(|step| step.matched())
            .collect::<Option<_>>()
            .context("This VeeCut cannot do that.")?;
        let doc = self.document.as_ref().context("no project is open")?;
        let edit = (self.epoch, doc.revision);
        let allowed = self.ask.may_download == Some(note.id);
        if allowed {
            actions::agree(&mut steps);
        }
        if note.state == NoteState::Queued {
            self.notes
                .transition(doc.dir(), note.id, NoteState::Working, None, None)?;
        }
        let (ws, file, project) = (
            self.workspace.clone(),
            doc.path.clone(),
            doc.project.clone(),
        );
        let at = note.frame as f64 / note.fps;
        let mut selection = note.marker.items.clone();
        selection.retain(|id| project.find(id).is_some());
        let job = Job::spawn_cancellable(move |progress, stop| {
            let scene = Scene {
                ws: &ws,
                project: &project,
                file: &file,
                at: at.min(project.duration()),
                selection: &selection,
            };
            if !allowed {
                let first = actions::download_first(&steps, &scene);
                if !first.is_empty() {
                    return Ok(Made::Download(first));
                }
            }
            match actions::run_all(&steps, &scene, progress, stop) {
                Ok(done) => {
                    let dir = file.parent().unwrap_or(Path::new("."));
                    let changes = changes::between(&project, &done.project, dir);
                    Ok(Made::Done(Box::new(done), changes))
                }
                Err(error) => match error.downcast_ref::<NothingToDo>() {
                    Some(why) => Ok(Made::Nothing(why.to_string())),
                    None => Err(error),
                },
            }
        });
        self.ask.run = Some(Run {
            id: note.id,
            edit,
            job,
        });
        Ok(())
    }

    fn finish_run(&mut self, result: Result<Made, String>) {
        let Some(run) = self.ask.run.take() else {
            return;
        };
        let (id, stopped) = (run.id, run.job.cancelling());
        let edit = run.edit;
        drop(run);
        let ended = if stopped {
            // Nothing was changed yet: the whole edit lands at once, or not at all.
            Ok(Err(None))
        } else {
            match result {
                Err(why) => Ok(Err(Some(why))),
                Ok(Made::Done(done, changes)) => self.land_run(id, edit, *done, changes).map(Ok),
                Ok(Made::Nothing(why)) => Ok(Ok(Some(Change {
                    title: "Nothing changed".into(),
                    detail: why,
                    note: Some(id),
                    ..Change::default()
                }))),
                Ok(Made::Download(first)) => {
                    let asked = self.document.as_ref().map(|doc| {
                        let state = NoteState::Queued;
                        self.notes.transition(doc.dir(), id, state, None, None)
                    });
                    self.ask.says = Some(Says::Model(id, first));
                    asked.unwrap_or(Ok(())).map(|()| Ok(None))
                }
            }
        };
        let (state, message, change) = match ended {
            // It goes on: again on the newer edit, or after the question.
            Ok(Ok(None)) => return,
            Ok(Ok(Some(change))) => (NoteState::Done, None, Some(change)),
            Ok(Err(why)) => (NoteState::Failed, why, None),
            Err(error) => (NoteState::Failed, Some(format!("{error:#}")), None),
        };
        if stopped {
            self.notes.paused = true;
            if let Some(note) = self.notes.get_mut(id) {
                note.stopped = true;
            }
        }
        self.end_request(id, state, None, message, None);
        if change.is_none() && !stopped {
            // To say it another way.
            self.give_back(id);
        }
        self.ask.says = Some(match change {
            Some(change) => Says::Did(change),
            None => Says::Failed(id),
        });
    }

    /// Puts what a request made in place of the edit: one undo step, marked on the timeline. None
    /// when the edit is not the one it began from; then it runs again on the edit as it is now.
    fn land_run(
        &mut self,
        id: u64,
        edit: (u64, u64),
        done: actions::Done,
        changes: Changes,
    ) -> Result<Option<Change>> {
        self.save()?;
        let doc = self.document.as_mut().context("no project is open")?;
        if (self.epoch, doc.revision) != edit {
            let note = self.notes.get(id).context(GONE)?.clone();
            self.start_run(&note)?;
            return Ok(None);
        }
        let note = self.notes.get(id).context(GONE)?;
        let first = note.steps.first();
        let note_steps: Vec<String> = note.steps.iter().map(|s| s.action.clone()).collect();
        self.ask.last = first.and_then(|step| Some(actions::find(&step.action)?.group));
        // Done once more, it is only the last answer that counts.
        let again = |note: u64| {
            let steps = self.notes.get(note).map_or(&[][..], |old| &old.steps);
            let mut steps = steps.iter();
            done.skipped.is_empty() && steps.any(|old| note_steps.contains(&old.action))
        };
        self.ask.findings.retain(|finding| !again(finding.note));
        let words = done.warnings.iter().cloned();
        let found = words.map(|words| ask::Finding { words, note: id });
        self.ask.findings.extend(found);
        let before = doc.project.clone();
        let (path_before, path_after) = (note.before(doc.dir()), note.after(doc.dir()));
        if done.project == before {
            // Check video looks and changes nothing.
            return Ok(Some(Change {
                title: done.title,
                detail: done.warnings.first().cloned().unwrap_or_default(),
                note: Some(id),
                ..Change::default()
            }));
        }
        before.save(&path_before)?;
        doc.replace(&done.project)?;
        doc.project.save(&path_after)?;
        // The marks are about this request, not the ones before it.
        self.timeline.clear_marks();
        self.show_landing(&before);
        self.save()?;
        let doc = self.document.as_ref().context("no project is open")?;
        // Not when somebody else's save took its place just now.
        if doc.project == done.project {
            done.keep_words(doc.dir())?;
        }
        let lengths = [before.duration(), doc.project.duration()];
        let prints = [&before, &doc.project].map(notes::fingerprint);
        let is_text = |id: &&String| {
            let item = doc.project.item(id);
            item.is_some_and(|item| matches!(item.body, ItemBody::Text(_)))
        };
        let text = done.changed.iter().find(is_text).cloned();
        let note = self.notes.get_mut(id).context(GONE)?;
        // A new title without words is there to be typed over.
        let empty = |step: &Step| step.action == "add_title" && !step.inputs.contains_key("text");
        let text = text.filter(|_| matches!(note.steps.as_slice(), [step] if empty(step)));
        note.lengths = Some(lengths);
        note.prints = prints[0].zip(prints[1]).map(|(a, b)| [a, b]);
        // What was asked for, by its own names. The edits alone know only how they differ.
        let parts = done.parts.iter().map(|part| changes::go_on(part));
        (note.changes, note.times) = (parts.collect(), changes.times);
        note.mixed = 0;
        let paid = self.services.agent.is_some();
        let change = did(note, done.warnings.len(), &done.skipped, paid).unwrap_or(Change {
            title: done.title,
            detail: done.detail,
            note: Some(id),
            ..Change::default()
        });
        if !self.playback.playing
            && let Some(at) = done.look_at
        {
            self.seek(at);
        }
        if let (Some(id), Some(doc)) = (text, &self.document) {
            self.selection = HashSet::from([id.clone()]);
            self.picture.type_in(&doc.project, &id);
        }
        Ok(Some(change))
    }

    /// Writes down how a request ended.
    fn end_request(
        &mut self,
        id: u64,
        state: NoteState,
        cost: Option<f64>,
        message: Option<String>,
        by: Option<(AgentKind, veecut_engine::agent::Selection)>,
    ) {
        let Some(doc) = &self.document else { return };
        if let Err(error) = self.notes.finish(doc.dir(), id, state, cost, message, by) {
            self.notes.paused = true;
            self.notice(format!("Could not save the request's result: {error:#}"));
        }
    }

    /// Stop: ends what is running. What an agent changed so far stays, with Undo beside it.
    pub(super) fn stop_request(&mut self) {
        if let Some(run) = &self.ask.run {
            run.job.cancel();
        }
        self.services.stop_agent();
    }

    /// Yes to a speech model: the request that waits for it goes on, and downloads it first.
    pub(super) fn download_model(&mut self) {
        match self.ask.says.take() {
            Some(Says::Model(id, _)) => {
                self.ask.may_download = Some(id);
                self.dispatch_note();
            }
            Some(Says::VoiceModel(_)) => self.fetch_voice_model(),
            other => self.ask.says = other,
        }
    }

    pub(super) fn decline_model(&mut self) {
        if let Some(Says::Model(id, _)) = self.ask.says.take() {
            self.give_back(id);
            self.note_action(notes::Action::Remove(id));
        }
    }

    /// An agent's run ended and the edit was read again.
    pub(super) fn finish_note(&mut self, reloaded: Result<()>) {
        let Some(doc) = &self.document else { return };
        let Some(note) = self.notes.working() else {
            return;
        };
        let Some(sent) = note.agent else { return };
        let outcome = self.services.note_outcome(note, sent);
        let (mut state, mut message) = (outcome.state, outcome.message);
        let id = note.id;
        let kept = reloaded.and_then(|()| doc.project.save(&note.after(doc.dir())));
        self.notes.paused |= outcome.stopped || outcome.unavailable || kept.is_err();
        if let Err(error) = kept {
            state = NoteState::Unknown;
            message = Some(format!("Could not record the result: {error:#}"));
        }
        self.notes.landed = false;
        if let Some(note) = self.notes.get_mut(id) {
            note.stopped = outcome.stopped;
        }
        let by = (outcome.agent, outcome.model);
        self.end_request(id, state, outcome.cost, message, Some(by));
        // What an agent does next is not known, so the next steps are those of the edit alone.
        self.ask.last = None;
        let done = self.notes.get(id).filter(|_| state == NoteState::Done);
        self.ask.says = Some(match done {
            Some(note) => Says::Did(did(note, 0, &[], true).unwrap_or(Change {
                title: "Nothing changed".into(),
                detail: format!("{} · {}", outcome.agent.label(), note.price()),
                note: Some(id),
                ..Change::default()
            })),
            None => Says::Failed(id),
        });
    }

    /// Says over the box what was done without a request behind it.
    pub(super) fn say_done(&mut self, title: impl Into<String>, detail: String) {
        self.ask.says = Some(Says::Did(Change {
            title: title.into(),
            detail,
            ..Change::default()
        }));
    }

    /// Another program saved the open project, which was `old` before.
    pub(super) fn changed_outside(&mut self, old: &Project) {
        let Some(doc) = &self.document else { return };
        let changes = changes::between(old, &doc.project, doc.dir());
        if changes.lines.is_empty() {
            return;
        }
        self.ask.says = Some(Says::Did(Change {
            title: "Changed outside Studio".into(),
            detail: Changes::sentence(&changes.lines),
            times: changes.times,
            ..Change::default()
        }));
    }

    pub(super) fn note_action(&mut self, action: notes::Action) {
        let result = match action {
            notes::Action::Seek(_) if self.note_draft.section.is_some() => {
                self.ask.show();
                self.post_status(
                    StatusKind::Warning,
                    "Send or clear the marked section first.",
                );
                Ok(())
            }
            notes::Action::Seek(id) => {
                if let Some(note) = self.notes.get(id) {
                    let at = if note.anchored {
                        Some(note.marker.at)
                    } else {
                        note.times.first().copied()
                    };
                    let changed = note.revision.is_some_and(|captured| {
                        self.document
                            .as_ref()
                            .and_then(|doc| notes::revision(&doc.project))
                            .is_some_and(|current| current != captured)
                    });
                    let circled = note.marker.region.is_some();
                    if self.style_trial.take().is_some() {
                        self.invalidate_preview();
                    }
                    if let Some(at) = at {
                        self.seek(at);
                    }
                    self.ask.shown = Some(id);
                    if changed && circled {
                        self.post_status(
                            StatusKind::Warning,
                            "The edit has changed since that request.",
                        );
                    }
                }
                Ok(())
            }
            notes::Action::Compare(id) => {
                if let Some((doc, note)) = self.document.as_ref().zip(self.notes.get(id)) {
                    self.comparison = Some(compare::Comparison::new(note, doc.dir()));
                    if self.playback.playing {
                        self.invalidate_preview();
                    }
                }
                Ok(())
            }
            notes::Action::Undo(id) => self.undo_request(id),
            notes::Action::Remove(id) => {
                let removed = self
                    .document
                    .as_ref()
                    .map_or(Ok(()), |doc| self.notes.remove(doc.dir(), id));
                if removed.is_ok() && self.says_about(id) {
                    self.ask.says = None;
                }
                removed
            }
            notes::Action::OpenFrame(id) => {
                match self
                    .document
                    .as_ref()
                    .zip(self.notes.get(id).and_then(notes::Note::local_frame))
                {
                    Some((doc, frame)) => frame_file(doc.dir(), frame)
                        .and_then(|frame| Ok(open::that(frame)?))
                        .context("Could not open the original frame"),
                    None => Ok(()),
                }
            }
            notes::Action::Reuse(_) if !self.services.prompt.trim().is_empty() => {
                let said = "Send or clear what is in the prompt box first.";
                self.post_status(StatusKind::Warning, said);
                Ok(())
            }
            notes::Action::Reuse(id) => {
                if let Some(note) = self.notes.get(id) {
                    self.services.prompt = note.marker.note.clone();
                    self.ask.emptied();
                    self.ask.edit();
                }
                Ok(())
            }
            notes::Action::Resume => {
                self.notes.paused = false;
                self.dispatch_note();
                Ok(())
            }
            notes::Action::SendAgain(id, agent) => self.send_note_again(id, agent),
        };
        if let Err(error) = result {
            self.notice(format!("{error:#}"));
        }
    }

    fn send_note_again(&mut self, id: u64, agent: AgentKind) -> Result<()> {
        let model = self.services.note_settings(agent);
        let doc = self.document.as_ref().context("no project is open")?;
        if let Some(note) = self.notes.get(id) {
            note.check_section(&doc.project)?;
        }
        self.notes.send_again(doc.dir(), id, agent, model)?;
        self.ask.says = None;
        self.dispatch_note();
        Ok(())
    }

    /// VeeCut did this itself, and not the way it was meant: takes it back and asks `agent`.
    pub(super) fn ask_agent_instead(&mut self, id: u64, agent: AgentKind) {
        let asked = match self.notes.get(id) {
            Some(note) if note.can_undo() => self.undo_request(id),
            _ => Ok(()),
        };
        // Later edits: the question about them comes first.
        if matches!(self.ask.says, Some(Says::GoBack(..))) {
            return;
        }
        let words = self.notes.get(id).map(|note| note.marker.note.clone());
        let sent = asked.and_then(|()| match self.notes.get(id).map(|note| note.state) {
            Some(NoteState::Undone) => self.send_note_again(id, agent),
            // It changed nothing, so there was nothing to take back.
            _ => {
                let words = words.clone().unwrap_or_default();
                self.enqueue(words, true, Vec::new(), Some(agent), &Draft::default())
            }
        });
        match sent {
            // Undo has put the words in the box; they are on their way again.
            Ok(()) if words.as_deref() == Some(self.services.prompt.as_str()) => {
                self.services.prompt.clear();
                self.ask.emptied();
            }
            Ok(()) => {}
            Err(error) => self.notice(format!("{error:#}")),
        }
    }

    fn says_about(&self, id: u64) -> bool {
        match &self.ask.says {
            Some(Says::Did(change)) => change.note == Some(id),
            Some(Says::Failed(of) | Says::GoBack(of, _) | Says::Model(of, _)) => *of == id,
            _ => false,
        }
    }

    /// Takes a request back, or asks first when that would take later edits with it.
    fn undo_request(&mut self, id: u64) -> Result<()> {
        if self.services.agent_busy || self.ask.run.is_some() {
            anyhow::bail!("Stop what is running first.");
        }
        self.save()?;
        let doc = self.document.as_ref().context("no project is open")?;
        let note = self.notes.get(id).context(GONE)?;
        if !note.after(doc.dir()).is_file() {
            anyhow::bail!("This request did not run, so there is nothing to take back.");
        }
        let after = Project::load(&note.after(doc.dir()))?;
        let later = doc.edits_since(&after).map(|later| later + note.mixed);
        if later != Some(0) {
            self.ask.history = false;
            self.ask.says = Some(Says::GoBack(id, later));
            return Ok(());
        }
        self.take_back(id)
    }

    /// Back to the edit before a request. The step that made it is undone, so that Redo brings it
    /// back; when it is not the last step, going back is one step of its own.
    pub(super) fn take_back(&mut self, id: u64) -> Result<()> {
        self.save()?;
        let doc = self.document.as_mut().context("no project is open")?;
        let note = self.notes.get(id).context(GONE)?;
        let before = Project::load(&note.before(doc.dir()))?;
        let whole = note.mixed == 0 && doc.undo.last() == Some(&before);
        if whole && doc.edits_since(&Project::load(&note.after(doc.dir()))?) == Some(0) {
            self.undo(false);
            self.save()?;
            // The files are the proof when no fingerprints are left from an earlier session.
            if self.notes.get(id).is_some_and(Note::can_undo) {
                self.taken_back(id);
            }
            return Ok(());
        }
        let old = doc.project.clone();
        doc.replace(&before)?;
        let moments: Moments = self.timeline.landed(&old, &doc.project, false);
        self.notes.edited(&moments);
        self.selection
            .retain(|item| doc.project.find(item).is_some());
        self.playhead = self.playhead.min(doc.project.duration());
        self.invalidate_preview();
        self.queue_waveforms();
        self.save()?;
        self.taken_back(id);
        Ok(())
    }

    /// Writes down that a request was taken back, and puts its words in the box again.
    fn taken_back(&mut self, id: u64) {
        let Some(doc) = &self.document else { return };
        let cost = self.notes.get(id).and_then(|note| note.cost);
        let marked = self
            .notes
            .transition(doc.dir(), id, NoteState::Undone, cost, None);
        if let Err(error) = marked {
            self.notice(format!("Could not save the request's state: {error:#}"));
        }
        self.ask.says = None;
        self.ask.shown = None;
        let words = if self.give_back(id) {
            "Undone. Your request is back in the box."
        } else {
            "Undone."
        };
        self.post_status(StatusKind::Success, words);
    }

    /// Puts the words of a request, and what they pointed at, back in the box when it is empty.
    /// False when the box holds something else, or nobody typed them.
    fn give_back(&mut self, id: u64) -> bool {
        let Some((note, doc)) = self.notes.get(id).zip(self.document.as_ref()) else {
            return false;
        };
        if !note.typed || !self.services.prompt.is_empty() || !self.note_draft.things.is_empty() {
            return false;
        }
        self.services.prompt = note.marker.note.clone();
        self.ask.emptied();
        let there = |thing: &&notes::Thing| thing.at(&doc.project).is_some();
        // A circle needs a picture of its frame, which is made when it is drawn.
        let circle = |thing: &&notes::Thing| !matches!(thing.what, What::Area { .. });
        self.note_draft = Draft::default();
        self.note_draft.things = note
            .things
            .iter()
            .filter(there)
            .filter(circle)
            .cloned()
            .collect();
        self.note_draft.at = self
            .note_draft
            .things
            .first()
            .and_then(|thing| thing.at(&doc.project));
        self.ask.scope = Some(note.marker.items.clone());
        true
    }

    /// Undo and Redo reached the edit before or after a request: that takes it back, or brings it
    /// again, the same as its own button.
    pub(super) fn follow_request(&mut self, redo: bool) {
        let Some(doc) = &self.document else { return };
        let left = if redo {
            doc.undo.last()
        } else {
            doc.redo.last()
        };
        let could = |note: &&Note| {
            note.prints.is_some()
                && if redo {
                    note.state == NoteState::Undone
                } else {
                    note.can_undo()
                }
        };
        let (Some(left), true) = (left, self.notes.rows.iter().any(|note| could(&note))) else {
            return;
        };
        let step = [left, &doc.project].map(notes::fingerprint);
        let step = if redo { step } else { [step[1], step[0]] };
        let same = |note: &&Note| note.prints.is_some_and(|[a, b]| [Some(a), Some(b)] == step);
        let Some(note) = self.notes.rows.iter().rev().filter(could).find(same) else {
            return;
        };
        let (id, cost) = (note.id, note.cost);
        if !redo {
            self.taken_back(id);
            return;
        }
        let words = note.marker.note.clone();
        let marked = self
            .notes
            .transition(doc.dir(), id, NoteState::Done, cost, None);
        if let Err(error) = marked {
            self.notice(format!("Could not save the request's state: {error:#}"));
        }
        if self.services.prompt == words {
            self.services.prompt.clear();
            self.note_draft = Draft::default();
            self.ask.emptied();
        }
        let paid = self.services.agent.is_some();
        let change = self.notes.get(id);
        let change = change.and_then(|note| did(note, 0, &[], paid));
        self.ask.says = change.map(Says::Did);
    }
}

/// The row for a request that changed something: what, why the rest of it was left out, in how long
/// a video, by whom, for how much, and how much of it to check. What VeeCut does itself is always
/// free, so that is said only where something else is `paid`.
fn did(note: &Note, warnings: usize, skipped: &[String], paid: bool) -> Option<Change> {
    let (title, rest) = Changes::title(&note.changes);
    if title.is_empty() {
        return None;
    }
    let mut detail = Vec::new();
    detail.extend((!rest.is_empty()).then_some(rest));
    detail.extend(skipped.iter().map(|why| why.trim_end_matches('.').into()));
    detail.extend(note.length_change());
    detail.extend(note.agent.map(|agent| agent.label().to_owned()));
    if paid || note.goes_online() {
        detail.push(note.price());
    }
    if warnings > 0 {
        detail.push(format!("{warnings} to check"));
    }
    Some(Change {
        title,
        detail: detail.join(" · "),
        times: note.times.clone(),
        note: Some(note.id),
        ..Change::default()
    })
}

/// Keep the frame the editor chose if it's on a target. Otherwise show the first target
/// away from its entrance transition, independent of the order of the selection set.
fn selection_time(project: &Project, selected: &HashSet<String>, playhead: f64) -> Option<f64> {
    let mut first: Option<&Item> = None;
    for item in project
        .tracks
        .iter()
        .filter(|t| !t.hidden)
        .flat_map(|t| &t.items)
        .filter(|item| selected.contains(&item.id))
    {
        if (item.start..item.end()).contains(&playhead) {
            return Some(playhead);
        }
        if first.is_none_or(|old| item.start < old.start) {
            first = Some(item);
        }
    }
    first.map(|item| item.start + item.duration * 0.5)
}

/// The queued note to send now: none while an agent runs or readiness is being checked, so a
/// note waits for the check instead of failing against it.
/// The request that starts now. One for an agent waits until it is known which of them are here.
fn due_note(notes: &Notes, busy: bool, checking: bool) -> Option<&Note> {
    let note = notes.next().filter(|_| !busy)?;
    (note.agent.is_none() || !checking).then_some(note)
}

/// The picture of a spot somebody circled. A project can come from somebody else, and a link in its
/// place could lead to a program.
fn frame_file(dir: &Path, frame: &Path) -> Result<PathBuf> {
    let file = dir.join(frame);
    anyhow::ensure!(file.symlink_metadata()?.is_file(), "it is a link");
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asking_about_a_selection_shows_the_frame_of_a_visible_item() {
        let mut project = Project::new("Selection", VideoKind::default(), Canvas::square());
        let track = project
            .tracks
            .iter_mut()
            .find(|t| t.kind == TrackKind::Captions)
            .unwrap();
        for (id, start) in [("earlier", 2.0), ("later", 12.0)] {
            track.items.push(Item::new(
                id,
                start,
                2.0,
                ItemBody::Caption(Caption {
                    words: vec![Word {
                        text: id.into(),
                        start: 0.0,
                        end: 1.0,
                        emphasis: false,
                    }],
                }),
            ));
        }
        let selection = HashSet::from(["earlier".to_owned(), "later".to_owned()]);
        assert_eq!(selection_time(&project, &selection, 12.5), Some(12.5));
        let at = selection_time(&project, &selection, 0.0).unwrap();
        assert_eq!(at, 3.0);
        project
            .tracks
            .iter_mut()
            .find(|t| t.kind == TrackKind::Captions)
            .unwrap()
            .hidden = true;
        assert_eq!(selection_time(&project, &selection, 1.0), None);
    }

    #[test]
    fn a_request_for_an_agent_waits_for_its_check_and_a_free_one_does_not() {
        let tmp = tempfile::tempdir().unwrap();
        let project = Project::new("Queue", VideoKind::default(), Canvas::square());
        for (agent, waits) in [(Some(AgentKind::Claude), true), (None, false)] {
            let mut notes = Notes::default();
            let request = Request {
                words: "Tighten the intro".into(),
                agent,
                ..Default::default()
            };
            let id = notes
                .enqueue(tmp.path(), &project, request, &Draft::default())
                .unwrap();
            assert_eq!(due_note(&notes, false, true).is_none(), waits);
            assert!(due_note(&notes, true, false).is_none());
            assert_eq!(due_note(&notes, false, false).map(|note| note.id), Some(id));
        }
    }
}
