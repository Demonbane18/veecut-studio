//! Add captions, for an edit made by hand: VeeCut listens to the recordings in it and puts the
//! words on the caption track. Editing goes on meanwhile; the pages follow the edit as it is when
//! the words are in.

use super::*;
use veecut_engine::{captions, recipes, transcript::Transcript};

pub(super) struct Listening {
    /// The project file it listens for.
    of: PathBuf,
    job: Job<Vec<Transcript>>,
}

impl Studio {
    pub(super) fn has_captions(&self) -> bool {
        self.document
            .as_ref()
            .is_some_and(|doc| !captions::current(&doc.project).is_empty())
    }

    /// What the Captions tab shows for an edit without captions.
    pub(super) fn add_captions_ui(&mut self, ui: &mut egui::Ui) {
        let Some(doc) = &self.document else {
            return;
        };
        if let Some(listening) = &self.listening {
            if listening.of == doc.path {
                listening.job.show(ui, "Listening");
                ui.weak("You can go on editing.");
            } else {
                ui.label("VeeCut is listening to another project.");
            }
            return;
        }
        let ready = self
            .readiness
            .result
            .as_ref()
            .and_then(|result| result.as_ref().ok());
        let blocked = if doc.locked.is_some() {
            Some("This project is read-only.")
        } else if self.services.agent_busy {
            Some("Wait for the agent to finish.")
        } else if doc.project.tracks[0].items.is_empty() {
            Some("Add a clip with someone talking first.")
        } else {
            ready.and_then(|ready| ready.speech.as_deref())
        };
        let mut add = theme::primary("Add captions");
        if blocked.is_some() {
            // Disabled accent text on the accent fill is unreadable.
            add = egui::Button::new("Add captions");
        }
        let add = ui
            .add_enabled(blocked.is_none(), add)
            .on_hover_text("One step that Undo takes back.")
            .clicked();
        ui.label(
            blocked.unwrap_or(
                "VeeCut listens to this edit and writes what is said, timed to the words.",
            ),
        );
        if blocked.is_none()
            && let Some(download) = ready.and_then(|ready| ready.download.as_deref())
        {
            ui.weak(download);
        }
        if let Some(error) = &self.listening_error {
            ui.colored_label(theme::BAD, error);
        }
        ui.separator();
        if add {
            self.apply(inspector::take_draft(ui.ctx()));
            self.start_listening();
        }
    }

    fn start_listening(&mut self) {
        let Some(doc) = &self.document else {
            return;
        };
        self.listening_error = None;
        let (ws, dir, project) = (
            self.workspace.clone(),
            doc.dir().to_owned(),
            doc.project.clone(),
        );
        self.listening = Some(Listening {
            of: doc.path.clone(),
            job: Job::spawn_cancellable(move |progress, cancel| {
                recipes::listen(&ws, &dir, &project, cancel, progress)
            }),
        });
    }

    pub(super) fn poll_listening(&mut self) {
        let Some(listening) = &mut self.listening else {
            return;
        };
        let Some(result) = listening.job.finished() else {
            return;
        };
        let cancelled = listening.job.cancelling();
        let current = self
            .document
            .as_ref()
            .is_some_and(|doc| doc.path == listening.of);
        self.listening = None;
        if cancelled || !current {
            // The words of a closed project are saved with it, so adding them later is quick.
            return;
        }
        let added = result
            .map_err(anyhow::Error::msg)
            .and_then(|words| self.place_captions(&words));
        match added {
            Ok(count) => self.post_status(
                StatusKind::Success,
                format!("Added {count} captions. Undo removes them."),
            ),
            Err(error) => self.listening_error = Some(format!("{error:#}")),
        }
    }

    fn place_captions(&mut self, words: &[Transcript]) -> Result<usize> {
        self.reload_external(false)?;
        let doc = self.document.as_ref().context("The edit was closed.")?;
        let pages = captions::build_all(&doc.project, words);
        anyhow::ensure!(
            !pages.is_empty(),
            "None of the words VeeCut heard play in this edit."
        );
        let count = pages.len();
        let mut changes = captions::replacement_ops(&doc.project, pages)?;
        if doc.project.captions.mode == CaptionMode::Off {
            changes.push(Op::Set {
                path: "/captions/mode".into(),
                value: json!(CaptionMode::default()),
            });
        }
        anyhow::ensure!(self.apply(changes), "The captions could not be added.");
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The built-in sample recording on the main track, cut by hand. It brings its own words, so
    /// nothing is downloaded or transcribed.
    #[test]
    #[ignore = "starts Studio services; run with an isolated VEECUT_HOME"]
    fn a_hand_made_edit_gets_captions_as_one_undo_step() {
        if media::ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let ws = Workspace::init(dir.path()).unwrap();
        let sample = recipes::sample::install(&ws, &mut |_| {}).unwrap();
        let (edit, _) = ws
            .create_project("By hand", VideoKind::default(), Canvas::vertical())
            .unwrap();
        let mut studio = Studio::new(StudioOptions {
            workspace: dir.path().into(),
            project: Some(edit.clone()),
        })
        .unwrap();
        let mut project = studio.document.as_ref().unwrap().project.clone();
        let role = AssetRole::Source;
        let asset = ws.add_asset(&mut project, &edit, &sample, role).unwrap();
        assert!(studio.apply(vec![Op::Set {
            path: "/".into(),
            value: json!(project),
        }]));
        studio.apply(vec![
            serde_json::from_value(json!({
                "op": "add_clip", "asset": asset, "track": "main", "src_in": 0.0, "duration": 6.0,
            }))
            .unwrap(),
        ]);
        assert!(!studio.has_captions());

        studio.start_listening();
        // An edit made meanwhile stays, and the captions follow it.
        let clip = studio.document.as_ref().unwrap().project.tracks[0].items[0]
            .id
            .clone();
        studio.apply(vec![Op::Trim {
            item: clip,
            start: None,
            end: Some(4.0),
        }]);
        let began = Instant::now();
        while studio.listening.is_some() {
            assert!(began.elapsed() < Duration::from_secs(30));
            studio.poll_listening();
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(studio.listening_error, None);
        assert!(studio.has_captions());
        let doc = studio.document.as_ref().unwrap();
        doc.project.validate().unwrap();
        assert!((doc.project.duration() - 4.0).abs() < 0.05);
        assert!(edit.join("transcript.json").is_file());
        studio.undo(false);
        assert!(!studio.has_captions());
        assert!((studio.document.as_ref().unwrap().project.duration() - 4.0).abs() < 0.05);
    }
}
