//! The bar over the cards: which project this is and that it is saved at the left; what to check,
//! help, settings, the agent and Export at the right. The start screen has the right half of it.
use veecut_engine::config::{Config, TextSize};

use super::shortcuts::{Command, keys};
use super::*;
use crate::{icons::Icon, kit};

const HEIGHT: f32 = 46.0;

/// What is open in the bar.
#[derive(Default)]
pub(super) struct Menus {
    /// The project's new name, while it is typed. Escape drops it.
    pub(super) rename: Option<String>,
    /// The first edit in six steps, in a card of its own.
    pub(super) steps: bool,
    /// What the first cut and the agents left to check.
    pub(super) review: bool,
    settings: bool,
}

impl Menus {
    pub(super) fn open(&self) -> bool {
        self.review || self.settings
    }
}

impl Studio {
    pub(super) fn top_bar(&mut self, ui: &mut egui::Ui) {
        let margin = egui::Margin {
            left: 10,
            right: 10,
            top: 0,
            bottom: 0,
        };
        egui::Panel::top("top")
            .exact_size(HEIGHT)
            .show_separator_line(false)
            .frame(egui::Frame::new().inner_margin(margin))
            .show(ui, |ui| {
                // From the right, so that a long name gives way and not Export.
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if self.document.is_some() {
                        let export = ui.add(kit::primary((Icon::EXPORT, "Export")));
                        let keys = keys(ui.ctx(), Command::Export);
                        if kit::tip(export, "Export", &keys).clicked() {
                            self.open_export();
                        }
                    }
                    self.agent_chip(ui);
                    ui.spacing_mut().item_spacing.x = 4.0;
                    self.settings_menu(ui);
                    self.help_menu(ui);
                    self.review_chip(ui);
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        if self.document.is_some() {
                            self.project_name(ui);
                        } else {
                            ui.add_space(4.0);
                            crate::brand::name(ui, 21.0);
                        }
                    });
                });
            });
    }

    /// Home, the project's name with its menu, and whether it is saved.
    fn project_name(&mut self, ui: &mut egui::Ui) {
        let mark = crate::brand::mark(ui, 20.0);
        let home = kit::tool(Icon::HOUSE, "Projects").picture(mark);
        let home = ui
            .add_enabled(!self.services.agent_busy, home)
            .on_disabled_hover_text("Stop the agent first.");
        if home.clicked() {
            self.close_project();
            return;
        }
        let Some(doc) = &self.document else { return };
        // The saved sign and, when saving failed, its words.
        let after = if self.autosave_failed { 120.0 } else { 44.0 };
        let room = (ui.available_width() - after).max(40.0);
        if let Some(name) = &mut self.menus.rename {
            let field = egui::TextEdit::singleline(name).desired_width(room.min(260.0));
            let field = ui.add(field).accessible_name("Project name");
            if field.lost_focus() {
                self.finish_rename();
            } else {
                field.request_focus();
            }
            return;
        }
        let name = egui::RichText::new(&doc.project.name).font(theme::semibold(13.5));
        let caret = Icon::CARET_DOWN.size(14.0);
        ui.scope(|ui| {
            ui.set_max_width(room);
            let button = egui::Button::new((name, caret)).frame_when_inactive(false);
            let button = ui.add(button.truncate());
            kit::menu(&button, |ui| self.project_menu(ui));
        });
        self.saved_sign(ui);
    }

    /// Gives the project the name that was typed.
    pub(super) fn finish_rename(&mut self) {
        let (Some(name), Some(doc)) = (self.menus.rename.take(), &self.document) else {
            return;
        };
        let name = name.trim();
        if !name.is_empty() && name != doc.project.name {
            self.apply(vec![Op::Set {
                path: "/name".into(),
                value: json!(name),
            }]);
        }
    }

    fn project_menu(&mut self, ui: &mut egui::Ui) {
        let Some(doc) = &self.document else { return };
        if kit::menu_row(ui, Icon::PENCIL_SIMPLE, "Rename", "").clicked() {
            self.menus.rename = Some(doc.project.name.clone());
        }
        let versions = Icon::CLOCK_COUNTER_CLOCKWISE;
        if kit::menu_row(ui, versions, "Earlier versions", "").clicked() {
            self.finish_typing();
            self.open_versions();
        }
        let folder = doc_dir(&self.document);
        if kit::menu_row(ui, Icon::FOLDER_OPEN, "Open folder", "").clicked()
            && let Some(folder) = folder
            && let Err(error) = export::reveal(&folder)
        {
            self.notice(format!("Could not show the folder: {error}"));
        }
    }

    /// A small sign while all is well; words only when saving failed. A click saves now.
    fn saved_sign(&mut self, ui: &mut egui::Ui) {
        let Some(doc) = &self.document else { return };
        let save = if self.autosave_failed {
            let icon = Icon::CLOUD_WARNING.tint(theme::BAD);
            let words = egui::RichText::new("Not saved").color(theme::BAD);
            ui.add(kit::quiet((icon, words)))
        } else {
            let (icon, name) = if doc.dirty.is_some() {
                (Icon::ARROWS_CLOCKWISE, "Saving")
            } else {
                (Icon::CLOUD_CHECK, "Saved")
            };
            let keys = keys(ui.ctx(), Command::Save);
            ui.add(kit::icon_button(icon.tint(theme::TEXT_MUTED), name).keys(keys))
        };
        if save.clicked() {
            self.run_command(Command::Save, ui.ctx());
        }
    }

    /// Back to the start screen, once the edit is saved.
    fn close_project(&mut self) {
        self.finish_typing();
        match self.save_to_leave() {
            Ok(()) => {
                // What still runs for the project belongs to nobody now.
                self.epoch += 1;
                self.playback.stop();
                self.browse.audio.reopen();
                self.document = None;
                self.style_trial = None;
                self.preview_due = None;
                self.texture = None;
                self.services.prompt.clear();
                self.notes = Notes::default();
                self.note_draft = Draft::default();
                self.ask = ask::Ask::default();
                self.menus = Menus::default();
                self.refresh_projects();
                self.start.refresh(&self.workspace);
            }
            Err(error) => self.not_saved(&error),
        }
    }

    /// "3 to check": what the first cut was unsure about, and edits an agent did not finish.
    fn review_chip(&mut self, ui: &mut egui::Ui) {
        let count = self.to_check();
        if count == 0 && !self.menus.review {
            return;
        }
        let icon = Icon::LIST_CHECKS.tint(theme::WARN);
        let chip = ui.add(kit::chip((icon, format!("{count} to check"))));
        if chip.clicked() {
            self.menus.review = !self.menus.review;
        }
        let mut open = std::mem::take(&mut self.menus.review);
        let left = kit::popover(&chip, &mut open, 320.0, |ui| self.review_ui(ui));
        // Back to export and the way out of a note close it from inside.
        self.menus.review = open && left != Some(true) && !self.export.open;
    }

    fn help_menu(&mut self, ui: &mut egui::Ui) {
        let help = ui.add(kit::tool(Icon::QUESTION, "Help"));
        kit::menu(&help, |ui| {
            if self.document.is_some()
                && kit::menu_row(ui, Icon::FLAG_BANNER, "First steps", "").clicked()
            {
                self.menus.steps = true;
            }
            let sheet = keys(ui.ctx(), Command::Shortcuts);
            if kit::menu_row(ui, Icon::KEYBOARD, "Shortcuts", &sheet).clicked() {
                self.shortcuts_open = true;
            }
            if kit::menu_row(ui, Icon::BUG_BEETLE, "Report a problem", "").clicked() {
                self.report_problem(ui.ctx());
            }
            ui.separator();
            ui.horizontal(|ui| {
                // In line with the rows.
                ui.add_space(10.0);
                let version = format!("VeeCut Studio {}", crate::diagnostics::VERSION);
                ui.small(egui::RichText::new(version).color(theme::TEXT_MUTED));
            });
        });
    }

    /// Copies what a bug report needs and opens the page to put it in.
    fn report_problem(&mut self, ctx: &egui::Context) {
        ctx.copy_text(crate::diagnostics::details(self.notices.first_error()));
        match open::that(crate::diagnostics::ISSUES) {
            Ok(()) => self.post_status(
                StatusKind::Status,
                "The details are copied. Paste them into the report.",
            ),
            Err(error) => self.notice(format!("Could not open the report page: {error}")),
        }
    }

    fn settings_menu(&mut self, ui: &mut egui::Ui) {
        let button = ui.add(kit::tool(Icon::GEAR_SIX, "Settings"));
        if button.clicked() {
            self.menus.settings = !self.menus.settings;
        }
        let mut open = std::mem::take(&mut self.menus.settings);
        kit::popover(&button, &mut open, 270.0, |ui| {
            let zoom = ui.ctx().zoom_factor();
            let near = |size: &TextSize| (size.zoom() - zoom).abs();
            let mut size = TextSize::ALL
                .into_iter()
                .min_by(|a, b| near(a).total_cmp(&near(b)))
                .unwrap_or_default();
            let sizes = TextSize::ALL.map(|size| (size, size.label()));
            kit::row(ui, "Text", |ui| {
                if kit::segments(ui, &mut size, &sizes) {
                    ui.ctx().set_zoom_factor(size.zoom());
                    self.save_setting(|config| config.studio.text_size = size);
                }
            });
            let mut still = theme::still(ui.ctx());
            if kit::toggle_row(ui, "Reduce motion", &mut still).changed() {
                theme::set_motion(ui.ctx(), still);
                self.save_setting(|config| config.studio.reduce_motion = Some(still));
            }
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button((Icon::PLUGS_CONNECTED, "Connections")).clicked() {
                    self.services.open_connections(None);
                    ui.close();
                }
                if ui.button((Icon::PALETTE, "Styles")).clicked() {
                    self.services.open_skills();
                    ui.close();
                }
            });
        });
        self.menus.settings = open;
    }

    /// Reads config.toml fresh, changes it and writes it back.
    pub(super) fn save_setting(&mut self, change: impl FnOnce(&mut Config)) {
        let saved = Config::load().and_then(|mut config| {
            change(&mut config);
            config.save()
        });
        if let Err(error) = saved {
            self.notice(format!("Could not save the setting: {error:#}"));
        }
    }

    /// The agent that takes the requests, once one is connected, and whether it can.
    fn agent_chip(&mut self, ui: &mut egui::Ui) {
        let Some(kind) = self.services.taker() else {
            return;
        };
        let (color, state) = self.services.agent_state(kind);
        let dot = egui::Atom::paint(egui::Vec2::splat(8.0), move |ui: &egui::Ui, args| {
            ui.painter().circle_filled(args.rect.center(), 3.5, color);
        });
        let chip = ui.button((dot, kind.label())).on_hover_text(state);
        if chip.clicked() {
            self.services.open_connections(Some(Card::Agent(kind)));
        }
    }
}

fn doc_dir(document: &Option<Document>) -> Option<PathBuf> {
    document.as_ref().map(|doc| doc.dir().to_owned())
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::tests::Rig;
    use super::*;
    use crate::testing::assert_row;

    /// A window as small as it gets, at Large text.
    const SMALLEST: egui::Vec2 = egui::vec2(738.0, 492.0);

    /// The editor on an empty project with a long name.
    fn small() -> Rig {
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        let ws = Workspace::init(&home.join("videos")).unwrap();
        let name = "A project name that is much longer than the room for it";
        let kind = VideoKind::TalkingHeadShort;
        let (dir, _) = ws.create_project(name, kind, Canvas::vertical()).unwrap();
        let mut rig = Rig::on(dir.join(PROJECT_FILE));
        rig.size = SMALLEST;
        rig
    }

    #[test]
    fn every_row_of_the_editor_fits_in_the_smallest_window() {
        if !crate::services::isolated(
            module_path!(),
            "every_row_of_the_editor_fits_in_the_smallest_window",
        ) {
            return;
        }
        let mut rig = small();
        rig.studio.autosave_failed = true;
        rig.studio.save_tried = Instant::now() + Duration::from_secs(60);
        rig.studio.document.as_mut().unwrap().dirty = Some(Instant::now());
        let name = rig.project().name.clone();
        for size in [
            SMALLEST,
            egui::vec2(960.0, 640.0),
            egui::vec2(1440.0, 900.0),
        ] {
            rig.size = size;
            for _ in 0..3 {
                rig.frame(vec![]);
            }
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
            for row in [
                &["Projects", &name, "Not saved", "Help", "Settings", "Export"][..],
                &["Time", "Previous cut", "Play", "Next cut", "Full screen"],
                &[
                    "Undo",
                    "Redo",
                    "Split",
                    "Delete left",
                    "Delete right",
                    "Delete",
                ],
                &["More", "Magnet", "Zoom out", "Zoom in", "Fit"],
                &["Media", "Audio", "Text", "Captions", "Looks"],
            ] {
                assert_row(&rig.parts, row, screen);
            }
        }
    }

    /// `Modal` closes on Escape only when no shortcut has taken the key first.
    #[test]
    fn keys_reach_connections_and_not_the_edit_behind_it() {
        if !crate::services::isolated(
            module_path!(),
            "keys_reach_connections_and_not_the_edit_behind_it",
        ) {
            return;
        }
        let mut rig = small();
        rig.studio.apply(vec![Op::Set {
            path: "/canvas/background".into(),
            value: json!("#112233"),
        }]);
        let steps = |rig: &Rig| rig.studio.document.as_ref().unwrap().undo.len();
        let undo = crate::testing::key(egui::Key::Z, egui::Modifiers::COMMAND);
        assert_eq!(steps(&rig), 1);
        rig.studio.services.open_connections(None);
        rig.frame(vec![]);
        rig.frame(vec![undo.clone()]);
        assert_eq!(steps(&rig), 1);
        rig.key(egui::Key::Escape);
        assert!(!rig.studio.services.window_open());
        // A frame without the dialog.
        rig.frame(vec![]);
        rig.frame(vec![undo]);
        assert_eq!(steps(&rig), 0);
    }

    #[test]
    fn a_new_name_is_one_undo_step_and_escape_keeps_the_old_one() {
        if !crate::services::isolated(
            module_path!(),
            "a_new_name_is_one_undo_step_and_escape_keeps_the_old_one",
        ) {
            return;
        }
        let mut rig = small();
        let old = rig.project().name.clone();
        for (last, steps) in [(egui::Key::Escape, 0), (egui::Key::Enter, 1)] {
            rig.click(&old, false);
            rig.frame(vec![]);
            rig.click("Rename", false);
            rig.frame(vec![]);
            rig.studio.menus.rename = Some("Short".into());
            rig.key(last);
            rig.frame(vec![]);
            assert_eq!(rig.studio.document.as_ref().unwrap().undo.len(), steps);
        }
        assert_eq!(rig.project().name, "Short");
        rig.studio.undo(false);
        assert_eq!(rig.project().name, old);
    }
}
