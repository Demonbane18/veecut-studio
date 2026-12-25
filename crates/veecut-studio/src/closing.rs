//! Closing the editor without losing work: a last save however the app ends, a question before a
//! running export, Auto-edit or agent is thrown away, and an unsaved edit kept beside the project
//! to bring back when it is opened again.

use super::*;
use crate::kit;

/// Why the window stayed open when it was asked to close.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Closing {
    /// The save failed with this error.
    Unsaved(String),
    /// So did the copy that was to be kept instead.
    Lost(String),
    /// Work that ends with the app is still running.
    Working(Work),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Work {
    Export,
    AutoEdit,
    Listening,
    Recording,
    /// A song, a sound or a voice is on its way into the edit.
    Sound,
    Agent,
    /// A request that VeeCut does itself.
    Request,
    /// A clip is being stabilized, reversed, cut out.
    Clip,
    /// Stock footage is on its way into the edit.
    Download,
    /// Files are being looked at and added.
    Files,
}

impl Work {
    /// The question, and what is lost or kept by saying yes when the question does not say it.
    fn question(self) -> [&'static str; 2] {
        match self {
            Self::Export => ["Stop the export and quit?", ""],
            Self::AutoEdit => ["Stop the first cut and quit?", ""],
            Self::Listening => ["Stop adding captions and quit?", ""],
            Self::Recording => [
                "Stop recording and quit?",
                "What you said so far is a take when you open the project again.",
            ],
            Self::Sound => ["Stop adding the sound and quit?", ""],
            Self::Agent => ["Stop the agent and quit?", "What it changed so far stays."],
            Self::Request => ["Stop the request and quit?", "Your edit stays as it is."],
            Self::Clip => ["Stop the work on this clip and quit?", ""],
            Self::Download => ["Stop the download and quit?", ""],
            Self::Files => ["Stop adding the files and quit?", ""],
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
        } else if self.start.working() {
            Some(Work::AutoEdit)
        } else if self.browse.captions.listening.is_some() {
            Some(Work::Listening)
        } else if self.browse.audio.record.running() {
            Some(Work::Recording)
        } else if self.browse.audio.making() {
            Some(Work::Sound)
        } else if self.services.agent_busy {
            Some(Work::Agent)
        } else if self.ask.run.is_some() {
            Some(Work::Request)
        } else if self.clip_tools.busy() {
            Some(Work::Clip)
        } else if self.doc_work.is_some() {
            Some(Work::Download)
        } else if self.drops.importing() || self.browse.job.is_some() {
            Some(Work::Files)
        } else {
            None
        }
    }

    /// Answers the window's close request: saves and lets it close, or keeps it open and says why.
    pub(super) fn close_requested(&mut self, ctx: &egui::Context) {
        self.finish_typing();
        // A capture or a scripted first edit has nobody to ask.
        let ask = !self.quit_anyway && self.capture.is_none() && self.flow.is_none();
        self.closing = match self.save_to_leave() {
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

    /// Saves before the project is left. Without an unsaved edit nobody is kept in a project
    /// whose folder is in the Trash or on a disk that was unplugged.
    pub(super) fn save_to_leave(&mut self) -> Result<()> {
        let saved = self.save();
        let unsaved = |doc: &Document| doc.dirty.is_some();
        if self.document.as_ref().is_some_and(unsaved) {
            saved
        } else {
            Ok(())
        }
    }

    pub(super) fn closing_dialog(&mut self, ctx: &egui::Context) {
        let Some(closing) = self.closing.clone() else {
            return;
        };
        // The work can end while the question is up.
        if matches!(closing, Closing::Working(_)) && self.unfinished().is_none() {
            self.closing = None;
            return;
        }
        let ([title, text], keep, go) = match &closing {
            Closing::Unsaved(error) => {
                let title = "Keep a copy and quit?";
                ([title, error.as_str()], "Keep editing", "Quit")
            }
            Closing::Lost(error) => {
                let title = "Quit without your last changes?";
                ([title, error.as_str()], "Keep editing", "Quit anyway")
            }
            Closing::Working(work) => (work.question(), "Keep going", "Quit"),
        };
        let (mut stay, mut quit) = (false, false);
        let dialog = kit::dialog(ctx, title, 380.0, |ui| {
            match closing {
                Closing::Unsaved(_) => drop(ui.label("The project could not be saved.")),
                Closing::Lost(_) => drop(ui.label("A copy could not be saved either.")),
                Closing::Working(_) => {}
            }
            if !text.is_empty() {
                ui.add(egui::Label::new(egui::RichText::new(text).color(theme::TEXT_MUTED)).wrap());
            }
            kit::buttons(ui, |ui| {
                stay = ui.add(kit::filled(keep)).clicked();
                quit = ui.button(go).clicked();
            });
        });
        stay |= dialog.close;
        if stay {
            self.closing = None;
        } else if quit {
            if !matches!(closing, Closing::Working(_))
                && let Some(doc) = &mut self.document
            {
                if matches!(closing, Closing::Unsaved(_))
                    && let Err(error) = doc.keep_unsaved()
                {
                    self.closing = Some(Closing::Lost(format!("{error:#}")));
                    return;
                }
                // The copy holds the edit, or it was given up. The next close finds nothing to save.
                doc.dirty = None;
            }
            self.quit_anyway = true;
            self.closing = None;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    /// The last save. Quit in the menu or the Dock ends the app without a close request.
    pub(super) fn save_at_exit(&mut self) {
        self.finish_typing();
        if self.save().is_err()
            && let Some(doc) = &self.document
            && doc.dirty.is_some()
        {
            // Nobody is left to tell; the edit is offered when the project is opened again.
            let _ = doc.keep_unsaved();
        }
    }

    /// Brings back the edit that was put aside the last time this project was open, or leaves it
    /// in its file.
    pub(super) fn settle_unsaved(&mut self, bring_back: bool) {
        let Some(unsaved) = self.unsaved.take() else {
            return;
        };
        if bring_back
            && !self.apply(vec![Op::Set {
                path: "/".into(),
                value: json!(unsaved.project),
            }])
        {
            // The error says why; the edit stays on offer.
            self.unsaved = Some(unsaved);
            return;
        }
        unsaved.settle();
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
        parts: Vec<crate::testing::Part>,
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
                parts: Vec::new(),
                _dir: dir,
            }
        }

        fn frame(&mut self, events: Vec<egui::ViewportEvent>) -> Vec<egui::ViewportCommand> {
            self.frame_with(events, vec![])
        }

        /// Clicks the button called `name`.
        fn press(&mut self, name: &str) -> Vec<egui::ViewportCommand> {
            self.ctx.enable_accesskit();
            self.frame(vec![]);
            self.frame(vec![]);
            let at = crate::testing::find(&self.parts, name).unwrap().rect;
            let mut sent = Vec::new();
            for event in crate::testing::click_at(at.center()) {
                sent.extend(self.frame_with(vec![], vec![event]));
            }
            sent
        }

        fn frame_with(
            &mut self,
            events: Vec<egui::ViewportEvent>,
            input: Vec<egui::Event>,
        ) -> Vec<egui::ViewportCommand> {
            let mut raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1440.0, 900.0),
                )),
                events: input,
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
            self.parts = crate::testing::parts(&output);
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
    fn a_reload_that_finds_nothing_new_keeps_the_edit_made_meanwhile() {
        let name = "a_reload_that_finds_nothing_new_keeps_the_edit_made_meanwhile";
        if !crate::services::isolated(module_path!(), name) {
            return;
        }
        let mut rig = Rig::new();
        let now = |rig: &Rig| rig.studio.document.as_ref().unwrap().project.name.clone();
        rig.rename("Edited");
        // As when an agent's run ends without a change.
        rig.studio.reload_external(true).unwrap();
        assert_eq!(now(&rig), "Edited");
        rig.studio.save().unwrap();
        assert_eq!(rig.saved_name(), "Edited");

        // Somebody else's edit is taken, and the one that was not saved is kept beside it. While
        // that fails nothing is written over theirs.
        let file = rig.studio.document.as_ref().unwrap().path.clone();
        let history = file.with_file_name(".history");
        let away = file.with_file_name("history-away");
        std::fs::rename(&history, &away).unwrap();
        std::fs::write(&history, "").unwrap();
        rig.rename("Mine");
        let mut theirs = rig.studio.document.as_ref().unwrap().project.clone();
        theirs.name = "Theirs".into();
        theirs.save(&file).unwrap();
        for _ in 0..2 {
            assert!(rig.studio.save().is_err());
            assert_eq!(
                (now(&rig), rig.saved_name()),
                ("Mine".into(), "Theirs".into())
            );
        }
        std::fs::rename(&history, file.with_file_name("no-folder")).unwrap();
        std::fs::rename(&away, &history).unwrap();
        rig.studio.save().unwrap();
        assert_eq!(now(&rig), "Theirs");
        let kept = Unsaved::find(&file, &theirs).unwrap();
        assert_eq!(kept.project.name, "Mine");
    }

    #[test]
    fn a_project_whose_folder_is_gone_can_be_left() {
        let name = "a_project_whose_folder_is_gone_can_be_left";
        if !crate::services::isolated(module_path!(), name) {
            return;
        }
        let gone = |rig: &Rig| {
            let doc = rig.studio.document.as_ref().unwrap();
            let folder = doc.dir().to_owned();
            std::fs::rename(&folder, folder.with_file_name("away")).unwrap();
            folder
        };
        let close = || vec![egui::ViewportEvent::Close];
        let stays = |commands: &[egui::ViewportCommand]| {
            commands.contains(&egui::ViewportCommand::CancelClose)
        };
        let mut rig = Rig::new();
        gone(&rig);
        assert!(!stays(&rig.frame(close())), "there is nothing to save");

        // An edit that cannot even be kept beside it is asked about once more, and then given up.
        let mut rig = Rig::new();
        rig.rename("Edited");
        let folder = gone(&rig);
        std::fs::write(folder, "").unwrap();
        assert!(stays(&rig.frame(close())));
        assert!(matches!(rig.studio.closing, Some(Closing::Unsaved(_))));
        rig.press("Quit");
        assert!(matches!(rig.studio.closing, Some(Closing::Lost(_))));
        let commands = rig.press("Quit anyway");
        assert!(commands.contains(&egui::ViewportCommand::Close));
        assert!(!stays(&rig.frame(close())));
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
