//! Notes for the agent: circling part of the preview, queueing a note, sending one at a time and
//! undoing a run.
use super::*;
use crate::notes::State as NoteState;

impl Studio {
    pub(super) fn preview_note(&mut self, ui: &egui::Ui, picture: egui::Rect) {
        if self.texture_generation != Some(self.playback.generation()) || !picture.is_positive() {
            self.note_draft.drag = None;
            return;
        }
        let response = ui.interact(
            picture,
            ui.id().with("mark_preview"),
            egui::Sense::click_and_drag(),
        );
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
            }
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
        } else if let Some(note) = self.shown_note.and_then(|id| self.notes.get(id))
            && same_frame(note.marker.at)
            && let Some(region) = note.marker.region
        {
            notes::draw(ui, picture, region, true);
        }
    }

    pub(super) fn begin_note(&mut self, region: Option<Rect>, ctx: &egui::Context) {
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
            self.note_draft = Draft::default();
            self.note_draft.at = Some(at);
        }
        self.note_draft.revision = notes::revision(&doc.project);
        self.shown_note = None;
        self.right_tab = RightTab::Agent;
        let focused = ctx.memory(|memory| memory.focused());
        if !focused.is_some_and(prompt_widget) {
            self.focus_before_prompt = Some(focused);
        }
        self.focus_note = true;
        ctx.request_repaint();
    }

    pub(super) fn run_agent(&mut self, ctx: &egui::Context) {
        self.apply(inspector::take_draft(ctx));
        if let Err(error) = self.enqueue_note() {
            self.notice(format!("Could not send note: {error:#}"));
        }
    }

    fn enqueue_note(&mut self) -> Result<()> {
        let text = self.services.prompt.trim();
        if text.is_empty() {
            anyhow::bail!("Tell the agent what to change first.");
        }
        if let Some(reason) = self.services.note_disabled_reason(self.services.agent) {
            anyhow::bail!("{reason}");
        }
        let Some(doc) = &self.document else {
            return Ok(());
        };
        let picture = self.note_draft.picture()?;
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
        let items: Vec<_> = if region.is_some() {
            self.note_draft.items()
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
            self.services.agent,
            self.services.note_settings(self.services.agent),
            picture,
            self.note_draft.share,
        )?;
        self.services.prompt.clear();
        self.note_draft = Draft::default();
        self.shown_note = Some(id);
        self.right_tab = RightTab::Agent;
        self.dispatch_note();
        Ok(())
    }

    pub(super) fn dispatch_note(&mut self) {
        let (busy, checking) = (self.services.agent_busy, !self.services.agents_ready());
        let Some(note) = due_note(&self.notes, busy, checking).cloned() else {
            return;
        };
        if let Err(error) = self.try_dispatch_note(&note) {
            let message = format!("Could not send this note: {error:#}");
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
                self.notice(message);
            }
        }
    }

    fn try_dispatch_note(&mut self, note: &notes::Note) -> Result<()> {
        if let Some(reason) = self.services.note_disabled_reason(note.agent) {
            anyhow::bail!("{reason}");
        }
        self.save()?;
        let doc = self.document.as_mut().context("no project is open")?;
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
        self.notes
            .transition(doc.dir(), note.id, NoteState::Working, None, None)?;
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
        if let Err(error) = self.notes.finish(
            doc.dir(),
            note.id,
            state,
            outcome.cost,
            message,
            (outcome.agent, outcome.model),
        ) {
            self.notes.paused = true;
            self.notice(format!("Could not save the note result: {error:#}"));
        }
    }

    pub(super) fn note_action(&mut self, action: notes::Action) {
        let result = match action {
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
                    self.style_trial = None;
                    self.seek(at);
                    self.shown_note = Some(id);
                    self.right_tab = RightTab::Agent;
                    if changed {
                        self.post_status(
                            StatusKind::Warning,
                            "This note was captured on an earlier edit.",
                        );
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
                None,
                false,
            )
            .unwrap();
        assert!(due_note(&notes, false, true).is_none());
        assert!(due_note(&notes, true, false).is_none());
        assert_eq!(notes.get(id).unwrap().state, NoteState::Queued);
        assert_eq!(due_note(&notes, false, false).map(|note| note.id), Some(id));
    }
}
