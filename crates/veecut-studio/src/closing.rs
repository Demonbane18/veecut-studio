//! Closing the editor without losing work: a last save however the app ends, a question before a
//! running export, Auto-edit or agent is thrown away, and an unsaved edit kept beside the project
//! to bring back when it is opened again.

use super::*;

/// Why the window stayed open when it was asked to close.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Closing {
    /// The save failed with this error.
    Unsaved(String),
    /// Work that ends with the app is still running.
    Working(Work),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Work {
    Export,
    AutoEdit,
    Listening,
    Agent,
}

impl Work {
    fn question(self) -> [&'static str; 2] {
        match self {
            Self::Export => [
                "An export is still running",
                "If you quit now it stops and no video is saved.",
            ],
            Self::AutoEdit => [
                "An Auto-edit is still running",
                "If you quit now it stops and you start it again next time.",
            ],
            Self::Listening => [
                "VeeCut is still listening for captions",
                "If you quit now it stops and you add the captions again next time.",
            ],
            Self::Agent => [
                "An agent is still working",
                "If you quit now it stops. What it changed so far stays, and Undo takes it back.",
            ],
        }
    }
}

/// An edit [`Document::keep_unsaved`] put aside, found when its project was opened.
pub(super) struct Unsaved {
    path: PathBuf,
    project: Project,
}

/// The start of the names [`Document::keep_unsaved`] gives.
const UNSAVED: &str = "studio-unsaved-";

impl Document {
    /// Writes the project as it stands into its `.history` folder, for [`Unsaved::find`].
    pub(super) fn keep_unsaved(&self) -> Result<PathBuf> {
        let stamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)?
            .as_nanos();
        let path = self
            .dir()
            .join(".history")
            .join(format!("{UNSAVED}{stamp}.json"));
        self.project.save(&path)?;
        Ok(path)
    }
}

impl Unsaved {
    /// The newest edit put aside beside the project file `file`, which holds `project`. One that
    /// changes nothing, that a later save replaced, or that cannot be read stays where it is and
    /// is not offered.
    pub(super) fn find(file: &Path, project: &Project) -> Option<Self> {
        let mut kept: Vec<PathBuf> = std::fs::read_dir(file.parent()?.join(".history"))
            .ok()?
            .filter_map(|entry| Some(entry.ok()?.path()))
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with(UNSAVED) && name.ends_with(".json"))
            })
            .collect();
        // The stamps have the same number of digits, so the names sort by time.
        kept.sort();
        let path = kept.pop()?;
        if mtime(&path) < mtime(file) {
            return None;
        }
        let kept = Project::load(&path).ok()?;
        (kept.validate().is_ok() && kept != *project).then_some(Self {
            path,
            project: kept,
        })
    }

    /// Takes the file out of the way under another name, so it is offered once and never deleted.
    fn settle(&self) {
        let name = self.path.file_name().and_then(|name| name.to_str());
        if let Some(name) = name {
            let settled = name.replacen(UNSAVED, "studio-seen-", 1);
            let _ = std::fs::rename(&self.path, self.path.with_file_name(settled));
        }
    }
}

impl Studio {
    /// The work that would be lost with the app.
    fn unfinished(&self) -> Option<Work> {
        if self.export.running {
            Some(Work::Export)
        } else if self.auto.is_some() {
            Some(Work::AutoEdit)
        } else if self.listening.is_some() {
            Some(Work::Listening)
        } else if self.services.agent_busy {
            Some(Work::Agent)
        } else {
            None
        }
    }

    /// Answers the window's close request: saves and lets it close, or keeps it open and says why.
    pub(super) fn close_requested(&mut self, ctx: &egui::Context) {
        self.apply(inspector::take_draft(ctx));
        // A capture or a scripted first edit has nobody to ask.
        let ask = !self.quit_anyway && self.capture.is_none() && self.flow.is_none();
        self.closing = match self.save() {
            Err(error) => Some(Closing::Unsaved(format!("{error:#}"))),
            Ok(()) if ask => self.unfinished().map(Closing::Working),
            Ok(()) => None,
        };
        if self.closing.is_some() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        } else {
            self.playback.stop();
            self.export.cancel.store(true, Ordering::Relaxed);
        }
    }

    pub(super) fn closing_dialog(&mut self, ctx: &egui::Context) {
        let Some(closing) = self.closing.clone() else {
            return;
        };
        let [title, text] = match &closing {
            Closing::Unsaved(error) => ["The project was not saved", error],
            Closing::Working(work) => work.question(),
        };
        // The work can end while the question is up.
        if matches!(closing, Closing::Working(_)) && self.unfinished().is_none() {
            self.closing = None;
            return;
        }
        let (mut stay, mut quit) = (false, false);
        egui::Modal::new(egui::Id::unique("closing")).show(ctx, |ui| {
            ui.set_max_width(420.0);
            ui.label(egui::RichText::new(title).text_style(theme::title()));
            ui.label(text);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let (keep, go) = match closing {
                    Closing::Unsaved(_) => ("Keep editing", "Keep a copy and quit"),
                    Closing::Working(_) => ("Keep it running", "Stop it and quit"),
                };
                stay = ui.add(crate::kit::filled(keep)).clicked();
                quit = ui.button(go).clicked();
            });
            stay |= ui.input(|input| input.key_pressed(egui::Key::Escape));
        });
        if stay {
            self.closing = None;
        } else if quit {
            self.quit_anyway = true;
            if matches!(closing, Closing::Unsaved(_))
                && let Some(doc) = &mut self.document
            {
                if let Err(error) = doc.keep_unsaved() {
                    self.quit_anyway = false;
                    self.closing = Some(Closing::Unsaved(format!(
                        "A copy could not be saved either: {error:#}"
                    )));
                    return;
                }
                // The copy holds the edit, so the next close finds nothing left to save.
                doc.dirty = None;
            }
            self.closing = None;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    /// The last save. Quit in the menu or the Dock ends the app without a close request.
    pub(super) fn save_at_exit(&mut self) {
        if let Some(ctx) = self.context.take() {
            self.apply(inspector::take_draft(&ctx));
        }
        if self.save().is_err()
            && let Some(doc) = &self.document
            && doc.dirty.is_some()
        {
            // Nobody is left to tell; the edit is offered when the project is opened again.
            let _ = doc.keep_unsaved();
        }
    }

    /// Offers an edit that was put aside the last time this project was open.
    pub(super) fn unsaved_banner(&mut self, ui: &mut egui::Ui) {
        if self.unsaved.is_none() {
            return;
        }
        let (mut bring_back, mut dismiss) = (false, false);
        egui::Panel::bottom("unsaved_edit")
            .frame(
                panel_frame(ui)
                    .fill(theme::BG_RAISED)
                    .inner_margin(egui::Margin::symmetric(theme::PANEL_MARGIN, 8)),
            )
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        "An edit to this project could not be saved last time. VeeCut kept it.",
                    );
                    bring_back = ui.button("Bring it back").clicked();
                    dismiss = ui.button("Leave it out").clicked();
                });
            });
        if (bring_back || dismiss)
            && let Some(unsaved) = self.unsaved.take()
        {
            if bring_back
                && !self.apply(vec![Op::Set {
                    path: "/".into(),
                    value: json!(unsaved.project),
                }])
            {
                // The reason is in the error banner; the edit stays on offer.
                self.unsaved = Some(unsaved);
                return;
            }
            unsaved.settle();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(name: &str) -> Project {
        Project::new(name, VideoKind::default(), Canvas::square())
    }

    fn document(dir: &Path, project: Project) -> Document {
        let path = dir.join(PROJECT_FILE);
        project.save(&path).unwrap();
        Document {
            project,
            modified: mtime(&path),
            path,
            base: [0; 32],
            locked: None,
            dirty: None,
            revision: 0,
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }

    #[test]
    fn an_edit_put_aside_is_offered_once_and_never_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let mut doc = document(dir.path(), project("Saved"));
        assert!(Unsaved::find(&doc.path, &doc.project).is_none());
        doc.project.name = "First".into();
        doc.keep_unsaved().unwrap();
        doc.project.name = "Latest".into();
        let path = doc.keep_unsaved().unwrap();

        let found = Unsaved::find(&doc.path, &project("Saved")).unwrap();
        assert_eq!(
            (found.project.name.as_str(), &found.path),
            ("Latest", &path)
        );
        // What is already in the project is no news, nor is what a later save replaced.
        assert!(Unsaved::find(&doc.path, &found.project).is_none());
        let saved_at = |time: SystemTime| {
            let file = std::fs::File::options().write(true).open(&doc.path);
            file.unwrap().set_modified(time).unwrap();
        };
        let half_a_minute = Duration::from_secs(30);
        saved_at(SystemTime::now() + half_a_minute);
        assert!(Unsaved::find(&doc.path, &project("Saved")).is_none());
        saved_at(SystemTime::now() - half_a_minute);
        assert!(Unsaved::find(&doc.path, &project("Saved")).is_some());

        found.settle();
        assert!(!path.exists());
        let names: Vec<String> = std::fs::read_dir(dir.path().join(".history"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(
            names
                .iter()
                .filter(|n| n.starts_with("studio-seen-"))
                .count(),
            1
        );
        assert_eq!(names.len(), 2);

        // A damaged copy is not offered and does not hide the app behind an error.
        std::fs::write(dir.path().join(".history/studio-unsaved-9999.json"), "{").unwrap();
        assert!(Unsaved::find(&doc.path, &project("Saved")).is_none());
    }

    /// Studio with a saved project open, and the viewport commands one frame sends.
    struct Rig {
        studio: Studio,
        ctx: egui::Context,
        _dir: tempfile::TempDir,
    }

    impl Rig {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let ws = Workspace::init(dir.path()).unwrap();
            let (project, _) = ws
                .create_project("Saved", VideoKind::default(), Canvas::square())
                .unwrap();
            let studio = Studio::new(StudioOptions {
                workspace: dir.path().into(),
                project: Some(project),
            })
            .unwrap();
            let ctx = egui::Context::default();
            theme::apply(&ctx);
            Self {
                studio,
                ctx,
                _dir: dir,
            }
        }

        fn frame(&mut self, events: Vec<egui::ViewportEvent>) -> Vec<egui::ViewportCommand> {
            let mut raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1440.0, 900.0),
                )),
                ..Default::default()
            };
            raw.viewports
                .entry(egui::ViewportId::ROOT)
                .or_default()
                .events = events;
            let mut native = eframe::Frame::_new_kittest();
            let mut output = self
                .ctx
                .run_ui(raw, |ui| eframe::App::ui(&mut self.studio, ui, &mut native));
            let commands = output
                .viewport_output
                .remove(&egui::ViewportId::ROOT)
                .unwrap()
                .commands;
            output.drop_without_applying_deltas();
            commands
        }

        fn rename(&mut self, name: &str) {
            assert!(self.studio.apply(vec![Op::Set {
                path: "/name".into(),
                value: json!(name),
            }]));
        }

        fn saved_name(&self) -> String {
            let doc = self.studio.document.as_ref().unwrap();
            Project::load(&doc.path).unwrap().name
        }
    }

    #[test]
    #[ignore = "starts Studio services; run with an isolated VEECUT_HOME"]
    fn quitting_from_the_menu_still_saves_the_last_edit() {
        let mut rig = Rig::new();
        rig.frame(vec![]);
        rig.rename("Edited");
        assert_eq!(rig.saved_name(), "Saved");
        eframe::App::on_exit(&mut rig.studio);
        assert_eq!(rig.saved_name(), "Edited");
    }

    #[test]
    #[ignore = "starts Studio services; run with an isolated VEECUT_HOME"]
    fn a_failed_last_save_leaves_the_edit_beside_the_project() {
        let mut rig = Rig::new();
        rig.frame(vec![]);
        rig.rename("Edited");
        let file = rig.studio.document.as_ref().unwrap().path.clone();
        std::fs::write(&file, "{").unwrap();
        eframe::App::on_exit(&mut rig.studio);
        let found = Unsaved::find(&file, &project("Saved")).unwrap();
        assert_eq!(found.project.name, "Edited");
    }

    #[test]
    #[ignore = "starts Studio services; run with an isolated VEECUT_HOME"]
    fn closing_asks_before_it_throws_running_work_away() {
        let mut rig = Rig::new();
        rig.studio.export.running = true;
        rig.rename("Edited");
        let close = || vec![egui::ViewportEvent::Close];
        let commands = rig.frame(close());
        assert!(commands.contains(&egui::ViewportCommand::CancelClose));
        assert_eq!(rig.studio.closing, Some(Closing::Working(Work::Export)));
        assert_eq!(rig.saved_name(), "Edited", "the edit is safe meanwhile");
        // The question goes once the export is done.
        rig.studio.export.running = false;
        rig.frame(vec![]);
        assert_eq!(rig.studio.closing, None);
        // "Stop it and quit" is not asked twice.
        rig.studio.export.running = true;
        rig.studio.quit_anyway = true;
        assert!(
            !rig.frame(close())
                .contains(&egui::ViewportCommand::CancelClose)
        );
        assert!(rig.studio.export.cancel.load(Ordering::Relaxed));
    }

    #[test]
    #[ignore = "starts Studio services; run with an isolated VEECUT_HOME"]
    fn an_export_whose_worker_dies_ends_with_an_error() {
        let mut rig = Rig::new();
        let ((tx, rx), (_, check)) = (mpsc::channel(), mpsc::channel());
        rig.studio.export.started(rx, check, None);
        rig.studio.poll_export();
        assert!(rig.studio.export.running);
        drop(tx);
        rig.studio.poll_export();
        assert!(!rig.studio.export.running);
        assert!(
            matches!(&rig.studio.export.result, Some(Err(e)) if e.contains("stopped unexpectedly"))
        );
    }
}
