//! Notes for the agent: circling part of the preview, queueing a note, sending one at a time and
//! undoing a run.
use super::*;
use crate::notes::State as NoteState;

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
                    notes::draw(ui, picture, region, false);
                }
            }
            if release {
                self.note_draft.drag = None;
                self.picture.point = false;
            }
        }
    }

    /// The circle of the note being written or looked at, on the frame it belongs to.
    pub(super) fn draw_circle(&self, ui: &egui::Ui, picture: egui::Rect) {
        if !self.preview_current() || self.note_draft.drag.is_some() {
            return;
        }
        let Some(doc) = &self.document else { return };
        let same_frame = |at: f64| {
            (at - playback::paused_frame_time(&doc.project, self.playhead)).abs()
                < 0.5 / doc.project.canvas.fps
        };
        if self.note_draft.at.is_some_and(same_frame)
            && let Some(region) = self.note_draft.region
        {
            notes::draw(ui, picture, region, false);
        } else if let Some(note) = self.ask.shown.and_then(|id| self.notes.get(id))
            && same_frame(note.marker.at)
            && let Some(region) = note.marker.region
        {
            notes::draw(ui, picture, region, true);
        }
    }

    pub(super) fn ask_selection(&mut self, ctx: &egui::Context) {
        if self.note_draft.at.is_some() {
            self.ask.show();
            self.post_status(
                StatusKind::Warning,
                "Send or clear what is marked before marking something else.",
            );
            return;
        }
        let Some(doc) = &self.document else { return };
        let Some(at) = selection_time(&doc.project, &self.selection, self.playhead) else {
            self.post_status(
                StatusKind::Warning,
                "Show the selected track to ask about its items.",
            );
            return;
        };
        self.seek(at);
        self.begin_note(None, ctx);
    }

    pub(super) fn begin_note(&mut self, region: Option<Rect>, ctx: &egui::Context) {
        if self.note_draft.section.is_some() {
            self.ask.show();
            self.post_status(
                StatusKind::Warning,
                "Send or clear the marked section first.",
            );
            return;
        }
        self.expanded_preview = false;
        if self.playback.playing {
            self.toggle_play(ctx);
        }
        let Some(doc) = &self.document else { return };
        let at = playback::paused_frame_time(&doc.project, self.playhead);
        self.playhead = at;
        if let Some(region) = region {
            self.note_draft
                .start(at, region, &doc.project, doc.dir(), ctx);
        } else {
            self.note_draft = Draft::pin(&doc.project, at, &self.selection);
        }
        self.note_draft.revision = notes::revision(&doc.project);
        self.ask.shown = None;
        self.open_ask(ctx);
    }

    pub(super) fn run_agent(&mut self, ctx: &egui::Context) {
        self.apply(inspector::take_draft(ctx));
        if self.services.agent.is_none() && !self.services.prompt.trim().is_empty() {
            // The words stay in the box until there is someone to send them to.
            self.ask.needs_agent = true;
            return;
        }
        match self.enqueue_note() {
            Ok(()) => {
                self.ask.leave(ctx);
            }
            Err(error) => self.notice(format!("Could not send this: {error:#}")),
        }
    }

    fn enqueue_note(&mut self) -> Result<()> {
        if self.note_draft.section.is_some() {
            self.reload_external(false)?;
        }
        let text = self.services.prompt.trim();
        if text.is_empty() {
            anyhow::bail!("Say what to change first.");
        }
        let agent = self.services.agent.context("Connect an agent first.")?;
        if let Some(reason) = self.services.note_disabled_reason(agent) {
            anyhow::bail!("{reason}");
        }
        let Some(doc) = &self.document else {
            return Ok(());
        };
        let anchored = self.note_draft.at.is_some() || self.services.note_at_playhead();
        let at = self
            .note_draft
            .at
            .unwrap_or_else(|| playback::paused_frame_time(&doc.project, self.playhead));
        let region = self.note_draft.region;
        let revision = notes::revision(&doc.project);
        if region.is_some() && self.note_draft.revision != revision {
            anyhow::bail!(
                "The picture changed after you circled it. Clear the circle and mark it again."
            );
        }
        let items: Vec<_> = if self.note_draft.at.is_some() {
            let pinned = self.note_draft.items();
            if !pinned.is_empty() && self.note_draft.revision != revision {
                anyhow::bail!("The edit changed. Clear the pinned targets and select them again.");
            }
            pinned
        } else if anchored {
            doc.project
                .tracks
                .iter()
                .filter(|track| !track.hidden)
                .flat_map(|track| &track.items)
                .filter(|item| self.selection.contains(&item.id))
                .map(|item| item.id.clone())
                .collect()
        } else {
            Vec::new()
        };
        let marker = Marker {
            at,
            note: text.into(),
            done: false,
            region,
            items,
        };
        let id = self.notes.enqueue(
            doc.dir(),
            &doc.project,
            marker,
            self.note_draft.revision.or(revision),
            anchored,
            agent,
            self.services.note_settings(agent),
            &self.note_draft,
        )?;
        self.services.prompt.clear();
        self.note_draft = Draft::default();
        self.ask.shown = Some(id);
        self.ask.failed = None;
        self.dispatch_note();
        Ok(())
    }

    pub(super) fn dispatch_note(&mut self) {
        let (busy, checking) = (self.services.agent_busy, !self.services.agents_ready());
        let Some(note) = due_note(&self.notes, busy, checking).cloned() else {
            return;
        };
        if let Err(error) = self.try_dispatch_note(&note) {
            let message = format!("Could not send this: {error:#}");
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
                self.ask.failed = Some(note.id);
            }
        }
    }

    fn try_dispatch_note(&mut self, note: &notes::Note) -> Result<()> {
        if let Some(reason) = self.services.note_disabled_reason(note.agent) {
            anyhow::bail!("{reason}");
        }
        self.save()?;
        let doc = self.document.as_mut().context("no project is open")?;
        note.check_section(&doc.project)?;
        if note.target_missing(&doc.project) {
            anyhow::bail!(
                "A target moved or was removed. Review the note before sending it again."
            );
        }
        if note
            .attachment()
            .is_some_and(|path| !doc.dir().join(path).is_file())
        {
            anyhow::bail!("The shared frame is missing.");
        }
        doc.project.save(&note.before(doc.dir()))?;
        if !doc.project.markers.contains(&note.marker) {
            let (path, value) = if doc.project.markers.is_empty() {
                ("/markers", json!([&note.marker]))
            } else {
                ("/markers/-", json!(&note.marker))
            };
            doc.apply(&[Op::Set {
                path: path.into(),
                value,
            }])?;
        }
        self.save()?;
        let doc = self.document.as_ref().context("no project is open")?;
        if !doc.project.markers.contains(&note.marker) {
            anyhow::bail!("The project changed while Studio saved the note.");
        }
        note.check_section(&doc.project)?;
        self.notes
            .transition(doc.dir(), note.id, NoteState::Working, None, None)?;
        self.timeline.clear_marks();
        self.ask.change = None;
        self.services
            .start_note(&self.workspace, &doc.path, &doc.project, note);
        Ok(())
    }

    pub(super) fn finish_note(&mut self, reloaded: Result<()>) {
        let Some(doc) = &self.document else { return };
        let Some(note) = self
            .notes
            .rows
            .iter()
            .find(|note| note.state == NoteState::Working)
        else {
            return;
        };
        let outcome = self.services.note_outcome(note);
        let (mut state, mut message) = (outcome.state, outcome.message);
        if outcome.stopped || outcome.unavailable {
            self.notes.paused = true;
        }
        if let Err(error) = reloaded.and_then(|()| doc.project.save(&note.after(doc.dir()))) {
            self.notes.paused = true;
            state = NoteState::Unknown;
            message = Some(format!("Could not record the result: {error:#}"));
        }
        let (id, agent) = (note.id, outcome.agent.label());
        if let Err(error) = self.notes.finish(
            doc.dir(),
            id,
            state,
            outcome.cost,
            message,
            (outcome.agent, outcome.model),
        ) {
            self.notes.paused = true;
            self.notice(format!("Could not save the note result: {error:#}"));
        } else if state != NoteState::Done {
            self.ask.failed = Some(id);
        } else if let Some(note) = self.notes.get(id) {
            let changes = note.changes().unwrap_or_else(|| "Nothing changed".into());
            // The steps beside it say what kind of cost that is.
            let cost = outcome
                .cost
                .map_or(String::new(), |cost| format!(", ${cost:.2}"));
            let detail = format!("{agent}{cost} · {changes}");
            self.post_change(note.marker.note.clone(), detail, Some(id));
        }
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
                    let at = note.marker.at;
                    let changed = note.revision.is_some_and(|captured| {
                        self.document
                            .as_ref()
                            .and_then(|doc| notes::revision(&doc.project))
                            .is_some_and(|current| current != captured)
                    });
                    self.note_draft = Draft::default();
                    if self.style_trial.take().is_some() {
                        self.invalidate_preview();
                    }
                    self.seek(at);
                    self.ask.shown = Some(id);
                    if changed {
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
            notes::Action::Undo(id) => self.undo_note(id),
            notes::Action::Remove(id) => self
                .document
                .as_ref()
                .map_or(Ok(()), |doc| self.notes.remove(doc.dir(), id)),
            notes::Action::OpenFrame(id) => {
                match self
                    .document
                    .as_ref()
                    .zip(self.notes.get(id).and_then(notes::Note::local_frame))
                {
                    Some((doc, frame)) => open::that(doc.dir().join(frame))
                        .context("Could not open the original frame"),
                    None => Ok(()),
                }
            }
            notes::Action::Resume => {
                self.notes.paused = false;
                self.dispatch_note();
                Ok(())
            }
            notes::Action::SendAgain(id, agent) => {
                let model = self.services.note_settings(agent);
                let sent = self.document.as_ref().map_or(Ok(()), |doc| {
                    if let Some(note) = self.notes.get(id) {
                        note.check_section(&doc.project)?;
                    }
                    self.notes
                        .send_again(doc.dir(), id, agent, model)
                        .map(|_| ())
                });
                if sent.is_ok() {
                    self.dispatch_note();
                }
                sent
            }
        };
        if let Err(error) = result {
            self.notice(format!("{error:#}"));
        }
    }

    fn undo_note(&mut self, id: u64) -> Result<()> {
        if self.services.agent_busy {
            anyhow::bail!("Wait for the agent to finish before undoing a note.");
        }
        self.save()?;
        let doc = self.document.as_mut().context("no project is open")?;
        let note = self.notes.get(id).context("note no longer exists")?;
        if !note.after(doc.dir()).is_file() {
            anyhow::bail!("This note did not run, so there are no edits to undo.");
        }
        let after = Project::load(&note.after(doc.dir()))?;
        let before = Project::load(&note.before(doc.dir()))?;
        let cost = note.cost;
        doc.restore_note(&before, &after)?;
        self.timeline.landed(&after, &doc.project, false);
        self.ask.change = None;
        self.save()?;
        let doc = self.document.as_ref().context("no project is open")?;
        self.notes
            .transition(doc.dir(), id, NoteState::Undone, cost, None)?;
        self.selection
            .retain(|item| doc.project.find(item).is_some());
        self.playhead = self.playhead.min(doc.project.duration());
        self.invalidate_preview();
        self.queue_waveforms();
        Ok(())
    }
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
fn due_note(notes: &Notes, agent_busy: bool, checking: bool) -> Option<&notes::Note> {
    if agent_busy || checking {
        return None;
    }
    notes.next()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asking_about_a_selection_pins_visible_targets_and_shows_their_frame() {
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
        let mut selection = HashSet::from(["earlier".to_owned(), "later".to_owned()]);
        assert_eq!(selection_time(&project, &selection, 12.5), Some(12.5));
        let at = selection_time(&project, &selection, 0.0).unwrap();
        assert_eq!(at, 3.0);
        let draft = Draft::pin(&project, at, &selection);
        selection.remove("earlier");
        assert_eq!(draft.items(), ["earlier", "later"]);
        assert!(draft.picture().unwrap().is_none() && !draft.share);
        project
            .tracks
            .iter_mut()
            .find(|t| t.kind == TrackKind::Captions)
            .unwrap()
            .hidden = true;
        assert_eq!(selection_time(&project, &selection, 1.0), None);
        assert!(Draft::pin(&project, at, &selection).items().is_empty());
    }

    #[test]
    fn a_queued_note_waits_while_readiness_is_being_checked() {
        use veecut_engine::agent::{AgentKind, Selection};
        let tmp = tempfile::tempdir().unwrap();
        let project = Project::new("Queue", VideoKind::default(), Canvas::square());
        let marker = Marker {
            at: 0.0,
            note: "Tighten the intro".into(),
            done: false,
            region: None,
            items: Vec::new(),
        };
        let mut notes = Notes::default();
        let id = notes
            .enqueue(
                tmp.path(),
                &project,
                marker,
                None,
                false,
                AgentKind::Claude,
                Selection::default(),
                &Draft::default(),
            )
            .unwrap();
        assert!(due_note(&notes, false, true).is_none());
        assert!(due_note(&notes, true, false).is_none());
        assert_eq!(notes.get(id).unwrap().state, NoteState::Queued);
        assert_eq!(due_note(&notes, false, false).map(|note| note.id), Some(id));
    }
}
