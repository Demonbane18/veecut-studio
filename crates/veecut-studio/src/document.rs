//! The open project and its undo history. Saves and reloads go through here because the CLI and
//! agents edit the same file.
use veecut_engine::{derive, fsutil, project::Access, workspace::Conflict};

use super::*;
use crate::services::StyleShot;

pub(super) struct Document {
    pub(super) project: Project,
    pub(super) path: PathBuf,
    pub(super) modified: Option<SystemTime>,
    /// SHA-256 of the `project.json` bytes this was loaded from or last saved as. A save names
    /// it, so it never overwrites an edit the CLI or an agent made since.
    pub(super) base: [u8; 32],
    /// The key a newer VeeCut wrote that this build would drop on save. Set, it refuses edits.
    pub(super) locked: Option<String>,
    pub(super) dirty: Option<Instant>,
    pub(super) revision: u64,
    pub(super) undo: Vec<Project>,
    pub(super) redo: Vec<Project>,
}
impl Document {
    pub(super) fn dir(&self) -> &Path {
        self.path.parent().unwrap_or(Path::new("."))
    }

    pub(super) fn style_shot(&self, epoch: u64, at: f64) -> StyleShot<'_> {
        StyleShot {
            project: &self.project,
            dir: self.dir(),
            revision: (epoch, self.revision),
            at,
        }
    }

    pub(super) fn preview_project<'a>(&'a self, trial: Option<&'a StyleTrial>) -> &'a Project {
        trial
            .filter(|trial| trial.revision == self.revision)
            .map_or(&self.project, |trial| &trial.project)
    }

    pub(super) fn apply(&mut self, changes: &[Op]) -> Result<bool> {
        if changes.is_empty() {
            return Ok(false);
        }
        if let Some(field) = &self.locked {
            anyhow::bail!(locked_message(field));
        }
        let before = self.project.clone();
        ops::apply_all(&mut self.project, changes)?;
        if self.project == before {
            return Ok(false);
        }
        // ponytail: 100 in-memory undo steps; older saves are in Earlier versions.
        if self.undo.len() == 100 {
            self.undo.remove(0);
        }
        self.undo.push(before);
        self.redo.clear();
        self.dirty = Some(Instant::now());
        self.revision += 1;
        Ok(true)
    }

    /// Puts `project` in place of the edit, as one undo step. False when it is the same.
    pub(super) fn replace(&mut self, project: &Project) -> Result<bool> {
        self.apply(&[Op::Set {
            path: "/".into(),
            value: json!(project),
        }])
    }

    /// How many edits were made since the edit was `then`. None when nobody knows any more: it was
    /// in another session, or more than a hundred edits ago.
    pub(super) fn edits_since(&self, then: &Project) -> Option<usize> {
        if self.project == *then {
            return Some(0);
        }
        let at = self.undo.iter().rposition(|old| old == then)?;
        Some(self.undo.len() - at)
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
        self.revision += 1;
        true
    }
}

impl Studio {
    /// Applies `changes` as one undo step. False when nothing changed.
    pub(super) fn apply(&mut self, mut changes: Vec<Op>) -> bool {
        let Some(doc) = &mut self.document else {
            return false;
        };
        // In another shape, a clip that follows somebody shows its whole picture again.
        let shape = |op: &Op| matches!(op, Op::Set { path, .. } if path.starts_with("/canvas"));
        if changes.iter().any(shape) {
            let mut next = doc.project.clone();
            if ops::apply_all(&mut next, &changes).is_ok()
                && let Ok((whole, _)) = derive::let_go(&self.workspace, doc.dir(), &next)
            {
                changes.extend(derive::changes(&next, &whole));
            }
        }
        let changes = self.picture.keep_clear(&doc.project, changes);
        let changes = timeline::edit::with_room(&doc.project, changes);
        match doc.apply(&changes) {
            Ok(true) => {
                if let Some(old) = doc.undo.last() {
                    let moments = self.timeline.landed(old, &doc.project, false);
                    self.notes.edited(&moments);
                }
                self.ask.edited();
                self.selection.retain(|id| doc.project.find(id).is_some());
                self.playhead = self.playhead.min(doc.project.duration());
                self.autosave_failed = false;
                self.invalidate_preview();
                self.queue_waveforms();
                true
            }
            Ok(false) => false,
            // Why a project from a newer VeeCut stays as it is was written for a person.
            Err(error) if doc.locked.is_some() => {
                self.notice(format!("{error:#}"));
                false
            }
            Err(error) => {
                let says = format!("That does not work {}.", on_what(&doc.project, &changes));
                self.notice_as(says, &error);
                false
            }
        }
    }

    /// Puts what is still being typed or dragged into the edit: a value in the inspector, words on
    /// the picture, an open caption and the project's name. Whatever saves, exports, reads or
    /// replaces the edit for somebody does this first.
    pub(super) fn finish_typing(&mut self) {
        if let Some(ctx) = &self.context {
            let held = inspector::take_draft(ctx);
            self.apply(held);
        }
        if let Some(doc) = &self.document
            && let Some(words) = self.picture.finish_typing(&doc.project)
        {
            self.apply(vec![words]);
        }
        self.finish_line();
        self.finish_rename();
    }

    pub(super) fn undo(&mut self, redo: bool) {
        let Some(doc) = &mut self.document else {
            return;
        };
        if doc.undo(redo) {
            let old = if redo { &doc.undo } else { &doc.redo };
            if let Some(old) = old.last() {
                let moments = self.timeline.landed(old, &doc.project, false);
                self.notes.edited(&moments);
            }
            self.ask.edited();
            self.selection.retain(|id| doc.project.find(id).is_some());
            self.playhead = self.playhead.min(doc.project.duration());
            self.autosave_failed = false;
            self.invalidate_preview();
            self.queue_waveforms();
            self.follow_request(redo);
        }
    }

    pub(super) fn save(&mut self) -> Result<()> {
        self.save_edit()?;
        self.autosave_failed = false;
        self.notices.saved();
        Ok(())
    }

    fn save_edit(&mut self) -> Result<()> {
        self.reload_external(false)?;
        let Some(doc) = &mut self.document else {
            return Ok(());
        };
        if doc.dirty.is_none() {
            return Ok(());
        }
        match self
            .workspace
            .save_project_if(doc.dir(), &doc.project, Some(&doc.base))
        {
            Ok(base) => {
                doc.base = base;
                doc.modified = mtime(&doc.path);
                doc.dirty = None;
                Ok(())
            }
            // Someone saved between the check above and this save. Take theirs and keep this
            // edit beside the project, as a reload does.
            Err(error) if error.downcast_ref::<Conflict>().is_some() => self.reload_external(true),
            Err(error) => Err(error),
        }
    }

    pub(super) fn reload_external(&mut self, force: bool) -> Result<()> {
        self.reload(force)?;
        // The file is there and can be read, and nothing waits to be saved: another program's version
        // took the edit's place, or the file is back.
        let settled = |doc: &Document| doc.dirty.is_none() && doc.modified.is_some();
        if self.autosave_failed && self.document.as_ref().is_some_and(settled) {
            self.autosave_failed = false;
            self.notices.saved();
        }
        Ok(())
    }

    fn reload(&mut self, force: bool) -> Result<()> {
        let Some(doc) = &mut self.document else {
            return Ok(());
        };
        let modified = mtime(&doc.path);
        if !force && modified == doc.modified {
            return Ok(());
        }
        let loaded = self.workspace.load_project(doc.dir())?;
        if loaded.revision == doc.base {
            // Nobody else wrote it, so an edit that is not saved yet stays and is saved later.
            doc.modified = modified;
            return Ok(());
        }
        loaded.project.validate()?;
        let next = loaded.project;
        let same = next == doc.project;
        // While this cannot be kept, the next save must still find that the file is another one.
        let kept = match doc.dirty {
            Some(_) if !same => Some(doc.keep_unsaved()?),
            _ => None,
        };
        doc.modified = modified;
        doc.base = loaded.revision;
        doc.locked = locked(loaded.access);
        if same {
            return Ok(());
        }
        let old = std::mem::replace(&mut doc.project, next);
        // An agent saves many times for one request. Undo takes the request back in one step.
        let running = self.services.agent_busy && self.notes.working().is_some();
        if !(running && self.notes.landed) {
            if doc.undo.len() == 100 {
                doc.undo.remove(0);
            }
            doc.undo.push(old.clone());
        }
        self.notes.landed = running;
        doc.redo.clear();
        doc.dirty = None;
        doc.revision += 1;
        self.show_landing(&old);
        if let Some(kept) = kept {
            let kept = kept.display();
            self.post_status(
                StatusKind::Warning,
                format!("Another program changed this project. Your unsaved edit is in {kept}"),
            );
        } else if !running {
            self.changed_outside(&old);
        }
        Ok(())
    }

    /// Someone else's edit has taken the place of `old`: the timeline shows what is new, and the
    /// playhead stays on the same moment of the footage, where playback goes on.
    pub(super) fn show_landing(&mut self, old: &Project) {
        let Some(doc) = &self.document else { return };
        let moments = self.timeline.landed(old, &doc.project, true);
        for note in self.notes.rows.iter_mut() {
            if note.state == notes::State::Queued {
                note.follow(&moments);
            }
        }
        self.selection.retain(|id| doc.project.find(id).is_some());
        let at = self.playback.position().unwrap_or(self.playhead);
        self.playhead = moments.follow(at).min(doc.project.duration());
        self.resume =
            self.playback.playing && self.playback.whole && self.playhead < doc.project.duration();
        self.invalidate_preview();
        self.queue_waveforms();
    }

    /// Saves 800 ms after the last edit. What could not be saved is said once and tried again every
    /// two seconds. A save waits for a program that has the file open, and would hold up the window,
    /// so this looks first and leaves it alone meanwhile.
    pub(super) fn autosave(&mut self, ctx: &egui::Context) {
        const SOON: Duration = Duration::from_millis(800);
        const AGAIN: Duration = Duration::from_secs(2);
        let Some(doc) = &self.document else { return };
        let failed = self.autosave_failed;
        let Some(edited) = doc.dirty else { return };
        let wait = match failed {
            true => AGAIN.saturating_sub(self.save_tried.elapsed()),
            false => SOON.saturating_sub(edited.elapsed()),
        };
        if !wait.is_zero() {
            ctx.request_repaint_after(wait);
            return;
        }
        let in_use = fsutil::in_use(&doc.path);
        // Most programs are done with it in a moment.
        if in_use && !failed && edited.elapsed() < SOON + AGAIN {
            ctx.request_repaint_after(Duration::from_millis(100));
            return;
        }
        let saved = match in_use {
            true => Err(anyhow::anyhow!(
                "another program has its file open. VeeCut saves your change when that is done"
            )),
            false => self.save(),
        };
        if let Err(error) = saved {
            self.autosave_failed = true;
            self.save_tried = Instant::now();
            ctx.request_repaint_after(AGAIN);
            if !failed {
                self.not_saved(&error);
            }
        }
    }
}

/// "on this text", when `changes` are about one item.
fn on_what(project: &Project, changes: &[Op]) -> String {
    let item = |change: &Op| match change {
        Op::Trim { item, .. }
        | Op::Move { item, .. }
        | Op::Delete { item }
        | Op::Duplicate { item }
        | Op::SetSpeed { item, .. }
        | Op::Patch { item, .. } => project.find(item),
        _ => None,
    };
    let mut places = changes.iter().map(item);
    match places.next().flatten() {
        Some((track, index)) if places.all(|place| place == Some((track, index))) => {
            let track = &project.tracks[track];
            let thing = crate::changes::thing(project, track, &track.items[index]);
            format!("on this {thing}")
        }
        _ => "here".into(),
    }
}

/// The key a newer VeeCut wrote into the project that this build would drop on save.
pub(super) fn locked(access: Access) -> Option<String> {
    match access {
        Access::ReadWrite => None,
        Access::ReadOnly { field } => Some(field),
    }
}

/// Why a project from a newer VeeCut cannot be changed here, and what still works.
pub(super) fn locked_message(field: &str) -> String {
    format!(
        "This project was saved by a newer VeeCut (it uses {field}). You can play and export it here. Update VeeCut to change it."
    )
}

pub(super) fn mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).ok()?.modified().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use veecut_engine::recipes::save_edit_receipt;

    #[test]
    fn later_edits_are_counted_back_to_the_edit_a_request_left() {
        let project = |name: &str| Project::new(name, VideoKind::default(), Canvas::square());
        let (before, after) = (project("Before"), project("After"));
        let mut doc = Document {
            project: before.clone(),
            path: PathBuf::new(),
            modified: None,
            base: [0; 32],
            locked: None,
            dirty: None,
            revision: 0,
            undo: Vec::new(),
            redo: Vec::new(),
        };
        assert!(doc.replace(&after).unwrap());
        assert_eq!(doc.edits_since(&after), Some(0));
        for (n, name) in ["One", "Two"].into_iter().enumerate() {
            doc.apply(&[Op::Set {
                path: "/name".into(),
                value: json!(name),
            }])
            .unwrap();
            assert_eq!(doc.edits_since(&after), Some(n + 1));
        }
        assert_eq!(doc.edits_since(&project("Another session")), None);
        // Undo and redo do not count as edits of their own.
        assert!(doc.undo(false));
        assert_eq!(doc.edits_since(&after), Some(1));
        // Going back is one step, which Undo takes back.
        doc.replace(&before).unwrap();
        assert_eq!(doc.project, before);
        assert!(doc.undo(false));
        assert_eq!(doc.project.name, "One");
    }

    #[test]
    fn a_change_that_could_not_be_saved_is_saved_later_without_another_edit() {
        let name = "a_change_that_could_not_be_saved_is_saved_later_without_another_edit";
        if !crate::services::isolated(module_path!(), name) {
            return;
        }
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        let ws = Workspace::init(&home.join("videos")).unwrap();
        let kind = VideoKind::TalkingHeadShort;
        let (dir, _) = ws
            .create_project("Before", kind, Canvas::vertical())
            .unwrap();
        let file = dir.join(PROJECT_FILE);
        let mut rig = super::super::tests::Rig::on(file.clone());
        let on_disk = || Project::load(&file).unwrap().name;
        let read_only = |on| {
            let mut permissions = std::fs::metadata(&file).unwrap().permissions();
            permissions.set_readonly(on);
            std::fs::set_permissions(&file, permissions).unwrap();
        };
        let until = |rig: &mut super::super::tests::Rig, failed: bool| {
            let start = Instant::now();
            while rig.studio.autosave_failed != failed {
                assert!(start.elapsed() < Duration::from_secs(10), "{failed}");
                rig.frame(vec![]);
            }
            rig.frame(vec![]);
        };
        read_only(true);
        let value = json!("After");
        let path = "/name".into();
        assert!(rig.studio.apply(vec![Op::Set { path, value }]));
        until(&mut rig, true);
        assert!(rig.sees("Not saved"));
        assert!(rig.studio.notices.first_error().is_some());
        assert_eq!(on_disk(), "Before");
        read_only(false);
        until(&mut rig, false);
        assert!(rig.sees("Saved") && !rig.sees("Not saved"));
        // What is no longer true is no longer said, and nothing is said instead.
        assert_eq!(rig.studio.notices.first_error(), None);
        assert_eq!(on_disk(), "After");
        assert!(rig.studio.document.as_ref().unwrap().dirty.is_none());

        // Another program changes the project before the next try: where the edit went stays on screen.
        read_only(true);
        let value = json!("Ours");
        let path = "/name".into();
        assert!(rig.studio.apply(vec![Op::Set { path, value }]));
        until(&mut rig, true);
        read_only(false);
        let mut theirs = Project::load(&file).unwrap();
        theirs.name = "Theirs".into();
        std::thread::sleep(Duration::from_millis(20));
        ws.save_project(&dir, &theirs).unwrap();
        until(&mut rig, false);
        assert_eq!(rig.studio.notices.first_error(), None);
        let says = |part: &crate::testing::Part| part.name.contains("Your unsaved edit is in");
        assert!(rig.parts.iter().any(says), "the warning is gone");
        assert_eq!(
            (on_disk(), rig.project().name.as_str()),
            ("Theirs".into(), "Theirs")
        );

        // The same with Save pressed: it was not saved, so it does not say so.
        let save = |rig: &mut super::super::tests::Rig| {
            let ctx = rig.ctx.clone();
            rig.studio
                .run_command(super::super::shortcuts::Command::Save, &ctx);
            rig.frame(vec![]);
        };
        let value = json!("Ours again");
        let path = "/name".into();
        assert!(rig.studio.apply(vec![Op::Set { path, value }]));
        theirs.name = "Theirs again".into();
        std::thread::sleep(Duration::from_millis(20));
        ws.save_project(&dir, &theirs).unwrap();
        save(&mut rig);
        assert!(rig.parts.iter().any(says), "Save hides where the edit went");

        // Without the file nothing is saved, also when there is no edit to save.
        let away = dir.join("away.json");
        std::fs::rename(&file, &away).unwrap();
        save(&mut rig);
        for _ in 0..5 {
            rig.frame(vec![]);
        }
        assert!(rig.sees("Not saved"));
        std::fs::rename(&away, &file).unwrap();
        until(&mut rig, false);
        assert!(!rig.sees("Not saved"));
    }

    #[test]
    fn a_project_from_a_newer_veecut_refuses_edits_and_stays_clean() {
        let project = Project::new("Newer", VideoKind::default(), Canvas::square());
        let mut doc = Document {
            project: project.clone(),
            path: PathBuf::new(),
            modified: None,
            base: [0; 32],
            locked: locked(Access::ReadOnly {
                field: "/future".into(),
            }),
            dirty: None,
            revision: 0,
            undo: Vec::new(),
            redo: Vec::new(),
        };
        let error = doc
            .apply(&[Op::Set {
                path: "/name".into(),
                value: json!("Changed"),
            }])
            .unwrap_err();
        assert!(error.to_string().contains("/future"));
        // Nothing to save and nothing to undo, so closing Studio never asks to keep editing.
        assert_eq!(doc.project, project);
        assert!(doc.dirty.is_none() && doc.undo.is_empty());
        assert_eq!(locked(Access::ReadWrite), None);
    }

    #[test]
    fn auto_edit_review_survives_cuts_reopen_and_undoable_dismissal() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace {
            root: tmp.path().into(),
        };
        let (dir, _) = ws
            .create_project("review", VideoKind::TalkingHeadShort, Canvas::vertical())
            .unwrap();
        let path = dir.join(PROJECT_FILE);
        let document = |project| Document {
            project,
            path: path.clone(),
            modified: mtime(&path),
            base: [0; 32],
            locked: None,
            dirty: None,
            revision: 0,
            undo: Vec::new(),
            redo: Vec::new(),
        };
        let review = vec![
            "Possible retake kept at 17.00-19.00s of the source.".into(),
            "Caption hidden at timeline 2.0 s.".into(),
        ];
        save_edit_receipt(&ws, &dir, &[], &review, &[]).unwrap();
        let mut doc = document(Project::load(&path).unwrap());
        assert!(
            doc.undo.is_empty(),
            "the receipt is part of the draft, not an edit"
        );
        doc.apply(&[Op::AddMarker {
            at: 1.0,
            note: "Pinned user note".into(),
        }])
        .unwrap();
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
    fn auto_edit_receipt_keeps_summary_and_review_lines_after_reload() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace {
            root: tmp.path().into(),
        };
        let (dir, _) = ws
            .create_project("receipt", VideoKind::TalkingHeadShort, Canvas::vertical())
            .unwrap();
        let summary = [
            "Cut 4 pauses and 1 mistake: 28.0s to 21.5s".to_string(),
            "receipt: Talking head, short at 1080x1920, 21.5 s, 6 clips".to_string(),
        ];
        let review = ["Automatic hook: \"Hi!\". Check that it works as the opener.".to_string()];
        save_edit_receipt(&ws, &dir, &summary, &review, &[]).unwrap();

        let project = Project::load(&dir.join(PROJECT_FILE)).unwrap();
        let stored: Vec<&str> = project
            .markers
            .iter()
            .map(|marker| marker.note.as_str())
            .collect();
        let expected: Vec<String> = summary
            .iter()
            .map(|line| format!("{AUTO_SUMMARY_PREFIX}{line}"))
            .chain(
                review
                    .iter()
                    .map(|line| format!("{AUTO_REVIEW_PREFIX}{line}")),
            )
            .collect();
        assert_eq!(stored, expected);
        assert!(
            project
                .markers
                .iter()
                .all(|marker| marker.at == AUTO_REVIEW_AT && !marker.done)
        );
        // Summary lines say what was done; only the review line is left to check.
        assert_eq!(inspector::pending_reviews(&project).count(), 1);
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
            base: [0; 32],
            locked: None,
            dirty: None,
            revision: 0,
            undo: Vec::new(),
            redo: Vec::new(),
        };
        let ops = look::ops_for(
            &ws,
            &doc.project,
            &dir,
            &skill,
            &look::load(&skill).unwrap(),
        )
        .unwrap();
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

    #[test]
    fn previewing_and_replacing_music_preserves_the_other_packs_captions() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(tmp.path()).unwrap();
        let (dir, mut project) = ws
            .create_project("mix", VideoKind::TalkingHeadShort, Canvas::vertical())
            .unwrap();
        project.assets.push(Asset {
            id: "pic".into(),
            path: "pic.png".into(),
            kind: AssetKind::Image,
            role: AssetRole::Image,
            duration: 5.0,
            width: 64,
            height: 64,
            fps: 0.0,
            has_audio: false,
        });
        project.main_mut().items.push(Item::new(
            "manual",
            0.0,
            5.0,
            ItemBody::Clip(Clip::new("pic", 0.0)),
        ));
        let skills = &ws.skill_dirs()[0];
        let captions = look::section_plan(
            &ws,
            &project,
            &dir,
            &skills.join("veecut-editorial"),
            "captions",
        )
        .unwrap();
        ops::apply_all(&mut project, &captions).unwrap();
        assert_eq!(project.captions.mode, CaptionMode::Reveal);
        assert_eq!(
            project.style_parts["captions"].id,
            "builtin/veecut-editorial"
        );
        ws.save_project(&dir, &project).unwrap();
        let mut doc = Document {
            project: project.clone(),
            path: dir.join(PROJECT_FILE),
            modified: None,
            base: [0; 32],
            locked: None,
            dirty: None,
            revision: 0,
            undo: Vec::new(),
            redo: Vec::new(),
        };
        let audition = |doc: &Document, name: &str| {
            StyleTrial::new(
                &ws,
                doc.style_shot(0, 0.0),
                name,
                &skills.join(name),
                std::sync::Arc::new(look::load(&skills.join(name)).unwrap()),
                Some("music"),
            )
            .unwrap()
        };
        let first = audition(&doc, "veecut-arcade");
        let bed = |p: &Project| {
            p.tracks
                .iter()
                .flat_map(|t| &t.items)
                .filter(|i| i.id.starts_with("look-music-"))
                .map(|i| i.clip().unwrap().asset.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(bed(doc.preview_project(Some(&first))).len(), 1);
        assert_eq!(Project::load(&doc.path).unwrap(), project);
        doc.apply(&first.changes).unwrap();
        assert_eq!(doc.project, first.project);
        assert_eq!(doc.project.captions, project.captions);
        assert_eq!(doc.project.style, project.style);
        assert_eq!(doc.project.style_parts["music"].id, "builtin/veecut-arcade");
        assert_eq!(
            doc.project.style_parts["captions"],
            project.style_parts["captions"]
        );

        let alternate = skills.join("alternate");
        std::fs::create_dir(&alternate).unwrap();
        std::fs::write(alternate.join("SKILL.md"), "Alternate bed").unwrap();
        std::fs::write(
            alternate.join("veecut.toml"),
            "schema = 1\n[sound]\nmusic = \"kit:forest_night\"\nmusic_db = -18\n",
        )
        .unwrap();
        let second = audition(&doc, "alternate");
        doc.apply(&second.changes).unwrap();
        assert_eq!(bed(&doc.project).len(), 1);
        assert_ne!(bed(&doc.project), bed(&first.project));
        assert_eq!(doc.project.captions, project.captions);
        assert_eq!(doc.project.style_parts["music"].id, "local/alternate");
        assert_eq!(
            doc.project.style_parts["captions"],
            project.style_parts["captions"]
        );
        assert_eq!(
            doc.preview_project(Some(&first)),
            &second.project,
            "stale preview must not win"
        );
        assert!(doc.undo(false));
        ws.save_project(&dir, &doc.project).unwrap();
        assert_eq!(Project::load(&doc.path).unwrap(), first.project);
        assert!(doc.undo(false));
        assert_eq!(doc.project, project);
    }

    #[test]
    fn trying_and_cancelling_a_style_leaves_project_json_untouched() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace {
            root: tmp.path().into(),
        };
        let (dir, project) = ws
            .create_project("trial", VideoKind::TalkingHeadShort, Canvas::vertical())
            .unwrap();
        let doc = Document {
            project,
            path: dir.join(PROJECT_FILE),
            modified: None,
            base: [0; 32],
            locked: None,
            dirty: None,
            revision: 0,
            undo: Vec::new(),
            redo: Vec::new(),
        };
        let bytes = std::fs::read(&doc.path).unwrap();
        let pack = look::LookPack {
            schema: 1,
            aspect: Some("16:9".into()),
            ..Default::default()
        };
        let skill = veecut_engine::skills::new_skill(&ws, "wide", "test look", Some(pack)).unwrap();
        let mut trial = Some(
            StyleTrial::new(
                &ws,
                doc.style_shot(0, 0.0),
                "Wide",
                &skill,
                std::sync::Arc::new(look::load(&skill).unwrap()),
                None,
            )
            .unwrap(),
        );
        assert_eq!(
            doc.preview_project(trial.as_ref()).canvas.aspect_name(),
            "16:9"
        );
        assert_eq!(std::fs::read(&doc.path).unwrap(), bytes);

        drop(trial.take());
        assert_eq!(
            doc.preview_project(trial.as_ref()).canvas.aspect_name(),
            "9:16"
        );
        assert_eq!(std::fs::read(&doc.path).unwrap(), bytes);
        assert!(doc.dirty.is_none() && doc.undo.is_empty());
    }
}
