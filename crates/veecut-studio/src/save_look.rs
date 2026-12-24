//! "Save this style": the parts of an edit's look a person keeps under a name, to use on other
//! edits. What can be kept is read on a worker, from the edit as it was when the window opened.

use std::{sync::mpsc, thread};

use veecut_engine::{project::Fit, recipes::ExplainerMotion, workspace::slugify};

use super::{
    LookPack, Project, Services, SkillJob, Workspace, egui, look, skills,
    styles_panel::{ProjectRevision, StyleShot, section_label},
};
use crate::{icons::Icon, kit, kit::Tone};

pub(super) const TITLE: &str = "Save this style";

pub(super) struct SaveLook {
    name: String,
    /// When agents should use it.
    about: String,
    /// What to keep of the edit. Without an edit the look starts empty.
    edit: Option<Edit>,
    /// The name had the keyboard first.
    focused: bool,
}

/// The parts of one revision of the edit.
struct Edit {
    revision: ProjectRevision,
    rx: mpsc::Receiver<Read>,
    read: Option<Read>,
}

struct Read {
    capture: look::MixCapture,
    /// Each part that can be kept, and whether it is.
    parts: Vec<(&'static str, bool)>,
}

impl SaveLook {
    fn new(edit: Option<Edit>) -> Self {
        Self {
            name: String::new(),
            about: String::new(),
            edit,
            focused: false,
        }
    }

    pub(super) fn ready(&self) -> bool {
        self.edit.as_ref().is_none_or(|edit| edit.read.is_some())
    }
}

/// The edit is not in this part as a new project is, so the person or a style made it so.
fn changed(pack: &LookPack, fresh: &LookPack, part: &str) -> bool {
    match part {
        "canvas" => pack.background != fresh.background,
        "look" => pack.look != fresh.look,
        "captions" => pack.captions != fresh.captions,
        "clips" => pack.clips.as_ref().is_some_and(|clips| {
            clips.grade.is_some()
                || clips.motion != Some(ExplainerMotion::Hold)
                || clips.fit != Some(Fit::default())
        }),
        // Their words come along, so the person decides.
        "overlays" => false,
        // They are there only where something was set.
        _ => true,
    }
}

fn icon(part: &str) -> Icon {
    match part {
        "canvas" => Icon::PAINT_BUCKET,
        "look" => Icon::CIRCLE_HALF,
        "captions" => Icon::CLOSED_CAPTIONING,
        "text" => Icon::TEXT_T,
        "clips" => Icon::FILM_STRIP,
        "transitions" => Icon::INTERSECT,
        "overlays" => Icon::STACK,
        "music" => Icon::MUSIC_NOTES,
        _ => Icon::SPEAKER_HIGH,
    }
}

/// "captions and color", for the line that says what the look has.
fn spoken(parts: &[&'static str]) -> String {
    let words: Vec<_> = parts
        .iter()
        .map(|part| section_label(part).to_lowercase())
        .collect();
    match words.split_last() {
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        None => String::new(),
    }
}

impl Services {
    pub(crate) fn open_save_look(&mut self, ws: &Workspace, shot: &StyleShot<'_>) {
        let project = self.library_previews.project(shot);
        let (tx, rx) = mpsc::channel();
        let (ws, dir) = (ws.clone(), shot.dir.to_owned());
        thread::spawn(move || {
            let capture = look::MixCapture::new(&ws, &project, &dir);
            let mut canvas = project.canvas.clone();
            canvas.background = veecut_engine::project::Canvas::vertical().background;
            let fresh = look::capture(&Project::new("", project.kind, canvas));
            let parts = capture.sections().into_iter();
            let parts = parts
                .map(|part| (part, changed(capture.pack(), &fresh, part)))
                .collect();
            let _ = tx.send(Read { capture, parts });
            crate::wake();
        });
        self.save_look = Some(SaveLook::new(Some(Edit {
            revision: shot.revision,
            rx,
            read: None,
        })));
    }

    /// A look without anything in it, for people who write their own.
    pub(super) fn open_empty_look(&mut self) {
        self.save_look = Some(SaveLook::new(None));
    }

    /// The folder for a look called `name`, or why it cannot have that name.
    fn look_folder(&self, name: &str) -> Result<String, &'static str> {
        let taken = |skill: &skills::InstalledSkill| {
            let title = self.skill_title(skill);
            title.eq_ignore_ascii_case(name) || skill.name.eq_ignore_ascii_case(name)
        };
        if self.my_skills.iter().any(taken) {
            return Err("You have one with that name.");
        }
        let folder = slugify(name);
        let mut tries = (1..).map(|n| match n {
            1 => folder.clone(),
            n => format!("{folder}-{n}"),
        });
        let free = |folder: &String| {
            skills::validate_name(folder).is_ok()
                && !self
                    .my_skills
                    .iter()
                    .any(|skill| skill.name.eq_ignore_ascii_case(folder))
        };
        Ok(tries.find(free).expect("one of them is free"))
    }

    pub(super) fn save_look_window(
        &mut self,
        ctx: &egui::Context,
        ws: &Workspace,
        revision: Option<ProjectRevision>,
    ) {
        let Some(mut window) = self.save_look.take() else {
            return;
        };
        if let Some(edit) = &mut window.edit {
            if revision != Some(edit.revision) {
                let words = "The edit changed. Save its style again.";
                self.notice = Some((words.into(), true));
                return;
            }
            if edit.read.is_none() {
                match edit.rx.try_recv() {
                    Ok(read) => edit.read = Some(read),
                    Err(mpsc::TryRecvError::Disconnected) => {
                        let words = "Could not read the style of this edit. Try again.";
                        self.notice = Some((words.into(), true));
                        return;
                    }
                    Err(mpsc::TryRecvError::Empty) => {}
                }
            }
        }
        let name = window.name.trim().to_owned();
        let folder = (!name.is_empty()).then(|| self.look_folder(&name));
        let title = if window.edit.is_some() {
            TITLE
        } else {
            "New style"
        };
        let dialog = kit::dialog(ctx, title, 440.0, |ui| {
            let field = egui::TextEdit::singleline(&mut window.name)
                .hint_text("Name, such as Evening news")
                .desired_width(f32::INFINITY);
            let field = ui.add(field).accessible_name("Name");
            // Nothing takes the keyboard in the first pass, which only measures.
            if !window.focused && !ui.is_sizing_pass() {
                window.focused = true;
                field.request_focus();
            }
            if let Some(Err(why)) = folder {
                kit::finding(ui, Tone::Warn, why, |_| {});
            }
            ui.add_space(4.0);
            let mut some = true;
            if let Some(edit) = &mut window.edit {
                some = edit.choices(ui);
                ui.add_space(4.0);
            }
            kit::section(
                ui,
                "More",
                false,
                |_| {},
                |ui| {
                    let about = egui::TextEdit::singleline(&mut window.about)
                        .hint_text("When to use it")
                        .desired_width(f32::INFINITY);
                    ui.add(about).accessible_name("When to use it");
                },
            );
            let can = matches!(folder, Some(Ok(_))) && some && !self.skills_busy;
            let entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            kit::buttons(ui, |ui| {
                let save = ui.add_enabled(can, kit::filled("Save"));
                let save = save.on_disabled_hover_text(if some {
                    "Give it a name"
                } else {
                    "Tick what to keep"
                });
                let cancel = ui.add(kit::quiet("Cancel")).clicked();
                (save.clicked() || can && entered, cancel)
            })
        });
        let (save, cancel) = dialog.inner;
        if cancel || dialog.close {
            return;
        }
        let Some(Ok(folder)) = folder.filter(|_| save) else {
            self.save_look = Some(window);
            return;
        };
        let (look, kept) = match window.edit.and_then(|edit| edit.read) {
            Some(read) => match read.into_look(&name) {
                Ok(look) => {
                    let kept = spoken(&look.sections());
                    (Some(look), format!("Your own {kept}."))
                }
                Err(error) => {
                    self.notice = Some((format!("{error:#}"), true));
                    return;
                }
            },
            None => (None, "Your own style.".to_owned()),
        };
        let about = window.about.trim();
        let description = if about.is_empty() { &kept } else { about };
        if !self.skills_window.open {
            // It stands first, under Mine.
            self.set_style_search(String::new());
        }
        let job = SkillJob::New {
            name: folder,
            description: description.to_owned(),
            look: look.map(Box::new),
        };
        self.skill_job(ws, job);
    }
}

impl Edit {
    /// The parts to keep, as cards to tick. False while none is.
    fn choices(&mut self, ui: &mut egui::Ui) -> bool {
        let Some(read) = &mut self.read else {
            ui.vertical_centered(crate::theme::busy);
            return false;
        };
        let missing: Vec<_> = read.capture.unavailable.iter().collect();
        let count = read.parts.len() + missing.len();
        let columns = if ui.available_width() < 380.0 { 2 } else { 3 };
        let gap = egui::vec2(8.0, 8.0);
        kit::cells(ui, count, columns, 40.0, gap, None, |ui, index| {
            if let Some((part, keep)) = read.parts.get_mut(index) {
                kit::tick(ui, icon(part), section_label(part), keep);
            } else {
                let (part, why) = missing[index - read.parts.len()];
                ui.add_enabled_ui(false, |ui| {
                    kit::tick(ui, icon(part), section_label(part), &mut false)
                        .on_disabled_hover_text(why);
                });
            }
        });
        if read.parts.contains(&("overlays", true)) {
            ui.weak("Layers keep their words.");
        }
        read.parts.iter().any(|(_, keep)| *keep)
    }
}

impl Read {
    fn into_look(self, title: &str) -> anyhow::Result<LookPack> {
        let kept = self.parts.iter().filter(|(_, keep)| *keep);
        let kept: Vec<String> = kept.map(|(part, _)| (*part).to_owned()).collect();
        let mut look = self.capture.select(&kept)?;
        look.pack.get_or_insert_default().name = Some(title.to_owned());
        Ok(look)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::{path::PathBuf, time::Duration, time::Instant};

    use eframe::egui::{Event, Key, Modifiers};
    use veecut_engine::project::{Canvas, Filter, FilterLook, VideoKind};

    use super::*;
    use crate::testing::{Stage, click_at, find, key};

    #[test]
    fn a_look_is_saved_under_a_name_with_spaces_with_what_the_edit_changed() {
        if !super::super::isolated(
            module_path!(),
            "a_look_is_saved_under_a_name_with_spaces_with_what_the_edit_changed",
        ) {
            return;
        }
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        let ws = Workspace::init(&home.join("videos")).unwrap();
        let mut services = Services::new(&ws.root);
        let mut project = Project::new("Draft", VideoKind::Vlog, Canvas::square());
        project.captions.size = 0.09;
        project.look.filter = Some(Filter {
            look: FilterLook::Golden,
            amount: 1.0,
        });
        let shot = StyleShot {
            project: &project,
            dir: &home,
            revision: (1, 3),
            at: 0.0,
        };
        // The smallest window, at Large text.
        let mut stage = Stage::new([738.0, 492.0]);
        let frame = |stage: &mut Stage, services: &mut Services, events: Vec<Event>, revision| {
            stage.frame(events, |ui| {
                services.poll(ui.ctx(), &ws);
                services.style_dialog(ui.ctx(), &ws, Some(revision));
            });
        };
        let wait = |stage: &mut Stage, services: &mut Services| {
            let start = Instant::now();
            while !services.library_previews_ready() || !services.styles_ready() {
                assert!(start.elapsed() < Duration::from_secs(20));
                frame(stage, services, vec![], (1, 3));
                thread::sleep(Duration::from_millis(5));
            }
            for _ in 0..3 {
                frame(stage, services, vec![], (1, 3));
            }
        };

        // Another edit came in between: what would be saved is not what is on screen.
        services.open_save_look(&ws, &shot);
        frame(&mut stage, &mut services, vec![], (1, 4));
        assert!(!services.style_dialog_open());
        assert!(services.notice.take().unwrap().0.contains("edit changed"));

        for again in [false, true] {
            services.open_save_look(&ws, &shot);
            wait(&mut stage, &mut services);
            // The name has the keyboard at once.
            let name = Event::Text("Gabi ng Lagim 2".into());
            frame(&mut stage, &mut services, vec![name], (1, 3));
            frame(&mut stage, &mut services, vec![], (1, 3));
            assert_eq!(stage.part("Save").enabled, !again);
            if again {
                assert!(find(&stage.parts, "You have one with that name.").is_some());
                break;
            }
            let enter = key(Key::Enter, Modifiers::NONE);
            frame(&mut stage, &mut services, vec![enter], (1, 3));
            assert!(!services.style_dialog_open());
            wait(&mut stage, &mut services);
        }
        for root in ws.skill_dirs() {
            let saved = look::load(&root.join("gabi-ng-lagim-2")).unwrap();
            assert!(saved.parts_only);
            assert_eq!(saved.sections(), ["look", "captions"]);
        }
        let mine = |skill: &&skills::InstalledSkill| skill.name == "gabi-ng-lagim-2";
        let mine = services.look_skills().find(mine).unwrap();
        assert_eq!(services.skill_title(mine), "Gabi ng Lagim 2");

        // Nothing ticked is nothing to save.
        for part in ["Color", "Captions"] {
            let at = stage.part(part).rect.center();
            for event in click_at(at) {
                frame(&mut stage, &mut services, vec![event], (1, 3));
            }
        }
        frame(
            &mut stage,
            &mut services,
            vec![Event::Text("x".into())],
            (1, 3),
        );
        frame(&mut stage, &mut services, vec![], (1, 3));
        assert!(!stage.part("Save").enabled);
    }
}
