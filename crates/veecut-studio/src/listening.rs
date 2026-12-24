//! Add captions, for an edit made by hand: VeeCut listens to the recordings in it and puts the
//! words on the caption track. Editing goes on meanwhile; the pages follow the edit as it is when
//! the words are in.

use super::*;
use veecut_engine::{captions, recipes, style::Style, transcript::Transcript};

/// Languages to choose from, by code. The speech model knows about 75 more; `my-style.toml` takes
/// any of their codes.
const LANGUAGES: [(&str, &str); 25] = [
    ("auto", "Detect it"),
    ("en", "English"),
    ("tl", "Tagalog or Taglish"),
    ("ar", "Arabic"),
    ("bn", "Bengali"),
    ("zh", "Chinese"),
    ("nl", "Dutch"),
    ("fr", "French"),
    ("de", "German"),
    ("hi", "Hindi"),
    ("id", "Indonesian"),
    ("it", "Italian"),
    ("ja", "Japanese"),
    ("ko", "Korean"),
    ("ms", "Malay"),
    ("fa", "Persian"),
    ("pl", "Polish"),
    ("pt", "Portuguese"),
    ("ru", "Russian"),
    ("es", "Spanish"),
    ("th", "Thai"),
    ("tr", "Turkish"),
    ("uk", "Ukrainian"),
    ("ur", "Urdu"),
    ("vi", "Vietnamese"),
];

fn language_name(code: &str) -> &str {
    let code = if code.is_empty() { "auto" } else { code };
    LANGUAGES
        .iter()
        .find(|(known, _)| *known == code)
        .map_or(code, |(_, name)| name)
}

fn save_language(style: &Path, code: &str) -> Result<()> {
    let mut saved = Style::load(style)?;
    saved.language = code.into();
    saved.save(style)
}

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

    /// The language VeeCut listens for. It is part of the workspace's style, so every later edit
    /// there uses it.
    pub(super) fn language_ui(&mut self, ui: &mut egui::Ui) {
        let style = self.workspace.style_path();
        let mut language = match self.browse.captions.language.take() {
            Some((of, language)) if of == style => language,
            _ => Style::load(&style).map_or_else(|_| "auto".into(), |style| style.language),
        };
        let before = language.clone();
        ui.horizontal(|ui| {
            let label = ui.label("Spoken language");
            egui::ComboBox::from_id_salt("spoken_language")
                .icon(crate::kit::caret)
                .selected_text(language_name(&language))
                .show_ui(ui, |ui| {
                    for (code, name) in LANGUAGES {
                        ui.selectable_value(&mut language, code.into(), name);
                    }
                })
                .response
                .labelled_by(label.id)
                .on_hover_text("VeeCut remembers it for this workspace.");
        });
        if language != before
            && let Err(error) = save_language(&style, &language)
        {
            self.post_status(
                StatusKind::Warning,
                format!("Could not save the language: {error:#}"),
            );
            language = before;
        }
        self.browse.captions.language = Some((style, language));
    }

    /// What the Captions tab shows for an edit without captions.
    pub(super) fn add_captions_ui(&mut self, ui: &mut egui::Ui) {
        let Some(doc) = &self.document else {
            return;
        };
        if let Some(listening) = &self.browse.captions.listening {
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
        let mut add = crate::kit::filled("Add captions");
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
        self.language_ui(ui);
        if let Some(error) = &self.browse.captions.listening_error {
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
        self.browse.captions.listening_error = None;
        let (ws, dir, project) = (
            self.workspace.clone(),
            doc.dir().to_owned(),
            doc.project.clone(),
        );
        self.browse.captions.listening = Some(Listening {
            of: doc.path.clone(),
            job: Job::spawn_cancellable(move |progress, cancel| {
                recipes::listen(&ws, &dir, &project, cancel, progress)
            }),
        });
    }

    pub(super) fn poll_listening(&mut self) {
        let Some(listening) = &mut self.browse.captions.listening else {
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
        self.browse.captions.listening = None;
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
            Err(error) => self.browse.captions.listening_error = Some(format!("{error:#}")),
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

    #[test]
    fn the_spoken_language_is_saved_in_the_style_and_nothing_else_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("my-style.toml");
        let mut style = Style::default();
        assert_eq!(language_name(&style.language), "Detect it");
        style.pace = veecut_engine::style::Pace::Tight;
        style.save(&path).unwrap();
        save_language(&path, "tl").unwrap();
        let saved = Style::load(&path).unwrap();
        assert_eq!(language_name(&saved.language), "Tagalog or Taglish");
        style.language = "tl".into();
        assert_eq!(saved, style);
        // A code from my-style.toml that is not in the list still shows.
        assert_eq!(
            (language_name("sw"), language_name("")),
            ("sw", "Detect it")
        );
        // A style file VeeCut cannot read is left alone.
        std::fs::write(&path, "captions = 3").unwrap();
        assert!(save_language(&path, "en").is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "captions = 3");
    }

    /// The built-in sample recording on the main track, cut by hand. It brings its own words, so
    /// nothing is downloaded or transcribed.
    #[test]
    #[ignore = "starts Studio services; run with an isolated VEECUT_HOME"]
    fn a_hand_made_edit_gets_captions_as_one_undo_step() {
        if veecut_engine::media::ffmpeg().is_err() {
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
        while studio.browse.captions.listening.is_some() {
            assert!(began.elapsed() < Duration::from_secs(30));
            studio.poll_listening();
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(studio.browse.captions.listening_error, None);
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
