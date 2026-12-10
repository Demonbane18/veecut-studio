//! The open project and its undo history. Saves and reloads go through here because the CLI and
//! agents edit the same file.
use super::*;
use crate::services::StyleShot;

pub(super) struct Document {
    pub(super) project: Project,
    pub(super) path: PathBuf,
    pub(super) modified: Option<SystemTime>,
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
        self.revision += 1;
        Ok(true)
    }

    pub(super) fn add_reviews(&mut self, review: &[String]) -> Result<bool> {
        let changes: Vec<_> = review
            .iter()
            .map(|text| Op::AddMarker {
                at: AUTO_REVIEW_AT,
                note: format!("{AUTO_REVIEW_PREFIX}{text}"),
            })
            .collect();
        self.apply(&changes)
    }

    pub(super) fn restore_note(&mut self, before: &Project, after: &Project) -> Result<()> {
        if &self.project != after {
            anyhow::bail!("The project changed after this note. Undo the newer edits first.");
        }
        self.apply(&[Op::Set {
            path: "/".into(),
            value: json!(before),
        }])?;
        Ok(())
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
    pub(super) fn apply(&mut self, changes: Vec<Op>) {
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

    pub(super) fn undo(&mut self, redo: bool) {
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

    pub(super) fn save(&mut self) -> Result<()> {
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

    pub(super) fn reload_external(&mut self, force: bool) -> Result<()> {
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
        doc.revision += 1;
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

    /// Saves 800 ms after the last edit. After a failure it waits for the next edit instead of
    /// retrying every frame.
    pub(super) fn autosave(&mut self) {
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
    }
}

pub(super) fn mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).ok()?.modified().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn note_undo_restores_pre_run_edit_without_overwriting_later_edits() {
        let before = Project::new("Before", VideoKind::default(), Canvas::square());
        let after = Project::new("After", VideoKind::default(), Canvas::square());
        let mut doc = Document {
            project: after.clone(),
            path: PathBuf::new(),
            modified: None,
            dirty: None,
            revision: 0,
            undo: Vec::new(),
            redo: Vec::new(),
        };
        doc.apply(&[Op::Set {
            path: "/name".into(),
            value: json!("Newer"),
        }])
        .unwrap();
        assert!(doc.restore_note(&before, &after).is_err());
        assert_eq!(doc.project.name, "Newer");
        assert!(doc.undo(false));
        doc.restore_note(&before, &after).unwrap();
        assert_eq!(doc.project, before);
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
            revision: 0,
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
            revision: 0,
            undo: Vec::new(),
            redo: Vec::new(),
        };
        let ops = look_ops(
            &ws,
            &doc.project,
            &dir,
            &skill,
            &look::ApplyInput::default(),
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
        let mut trial = Some(StyleTrial::new(&ws, &doc.project, &dir, 0, "wide", &skill).unwrap());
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
