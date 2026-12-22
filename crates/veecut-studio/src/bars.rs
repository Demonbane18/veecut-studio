//! The top bar, the status bar, and the error banner above it. Errors stay, wrapped in full,
//! until dismissed; other messages leave the status bar after 12 seconds.
use std::collections::VecDeque;

use super::shortcuts::{Command, shortcut_tip};
use super::welcome::canvas_combo;
use super::*;
use crate::services::style_summary;

#[derive(Clone, Copy)]
pub(super) enum StatusKind {
    Status,
    Success,
    Warning,
}

impl StatusKind {
    fn color(self) -> egui::Color32 {
        match self {
            Self::Status => theme::TEXT_MUTED,
            Self::Success => theme::OK,
            Self::Warning => theme::WARN,
        }
    }
}

struct Status {
    message: String,
    kind: StatusKind,
    at: Instant,
    about: About,
}

/// What a message offers beside it.
#[derive(Clone, Copy, PartialEq)]
enum About {
    Nothing,
    /// "Video exported." offers Show, which reopens Export on the finished file.
    Export,
    /// An edit made by an agent or another program: Show goes to the first change, and with a
    /// note, Undo takes it back. It stays as long as the marks on the timeline.
    Change(Option<u64>),
}

impl Status {
    fn active(&self, now: Instant) -> bool {
        matches!(self.about, About::Change(_))
            || now.duration_since(self.at) < Duration::from_secs(12)
    }
}

#[derive(Default)]
pub(super) struct Notices {
    status: Option<Status>,
    errors: VecDeque<String>,
}

impl Notices {
    pub(super) fn clear_status(&mut self) {
        self.status = None;
    }

    /// The next edit made here clears the marks of an agent's edit, and what named them.
    pub(super) fn clear_change(&mut self) {
        self.status
            .take_if(|status| matches!(status.about, About::Change(_)));
    }

    fn error(&mut self, message: String) {
        if !self.errors.contains(&message) {
            self.errors.push_back(message);
        }
    }

    /// The oldest error still showing.
    pub(super) fn first_error(&self) -> Option<&str> {
        self.errors.front().map(String::as_str)
    }
}

impl Studio {
    pub(super) fn notice(&mut self, message: impl Into<String>) {
        self.notices.error(message.into());
    }

    pub(super) fn post_status(&mut self, kind: StatusKind, message: impl Into<String>) {
        self.notices.status = Some(Status {
            message: message.into(),
            kind,
            at: Instant::now(),
            about: About::Nothing,
        });
    }

    /// Says what an agent or another program changed. `note` is the finished note that Undo
    /// would take back.
    pub(super) fn post_change(&mut self, message: String, note: Option<u64>) {
        self.notices.status = Some(Status {
            message,
            kind: if note.is_some() {
                StatusKind::Success
            } else {
                StatusKind::Status
            },
            at: Instant::now(),
            about: About::Change(note),
        });
    }

    /// Show reopens the receipt, including the range for a section test.
    pub(super) fn post_exported(&mut self) {
        self.notices.status = Some(Status {
            message: if self.export.test_range.is_some() {
                "Section saved."
            } else {
                "Video exported."
            }
            .into(),
            kind: StatusKind::Success,
            at: Instant::now(),
            about: About::Export,
        });
    }

    pub(super) fn inline_prompt(&self, ctx: &egui::Context) -> bool {
        self.right_tab != RightTab::Agent
            && self.note_draft.at.is_none()
            && ctx.content_rect().width() >= 840.0
    }

    pub(super) fn top_bar(&mut self, ui: &mut egui::Ui) {
        if self.document.is_none() {
            return;
        }
        egui::Panel::top("top")
            .frame(panel_frame(ui))
            .show(ui, |ui| {
                let mut back = false;
                let (mut send, mut set_up) = (false, false);
                let mut export = false;
                // The Agent tab has its own prompt and activity card.
                let agent_tab = self.right_tab == RightTab::Agent;
                ui.horizontal(|ui| {
                    back = ui
                        .add_enabled(!self.services.agent_busy, egui::Button::new("Projects"))
                        .on_disabled_hover_text("Stop the agent or wait for this note to finish.")
                        .clicked();
                    let Some(doc) = &self.document else { return };
                    let name = egui::RichText::new(&doc.project.name).strong();
                    let style = style_summary(&doc.project);
                    let pinned = self.note_draft.at;
                    let inline_prompt = self.inline_prompt(ui.ctx());
                    let others = if agent_tab {
                        300.0
                    } else if inline_prompt {
                        730.0
                    } else {
                        485.0
                    };
                    let natural = style
                        .as_deref()
                        .map_or(0.0, |style| {
                            text_width(ui, egui::RichText::new(style).small()) + 54.0
                        })
                        .max(text_width(ui, name.clone()));
                    let width = natural.clamp(100.0, (ui.available_width() - others).max(100.0));
                    ui.allocate_ui_with_layout(
                        egui::vec2(width, 0.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.add(egui::Label::new(name).truncate())
                                .on_hover_text(&doc.project.name);
                            let (save, color) = if self.autosave_failed {
                                ("Not saved", theme::BAD)
                            } else if doc.dirty.is_some() {
                                ("Saving...", theme::TEXT_MUTED)
                            } else {
                                ("Saved", theme::OK)
                            };
                            ui.horizontal(|ui| {
                                ui.spacing_mut().interact_size.y = 14.0;
                                ui.colored_label(color, egui::RichText::new(save).small())
                                    .on_hover_ui(|ui| {
                                        ui.label(shortcut_tip(ui.ctx(), Command::Save));
                                    });
                                if let Some(label) = &style {
                                    ui.add(
                                        egui::Label::new(egui::RichText::new(label).small().weak())
                                            .truncate(),
                                    )
                                    .on_hover_text(label);
                                }
                            });
                        },
                    );
                    let mut canvas = doc.project.canvas.clone();
                    let can_undo = !doc.undo.is_empty();
                    let can_redo = !doc.redo.is_empty();
                    ui.label("Shape");
                    if canvas_combo(ui, "top_canvas", &mut canvas) {
                        self.apply(vec![Op::Set {
                            path: "/canvas".into(),
                            value: json!(canvas),
                        }]);
                    }
                    if ui
                        .add_enabled(can_undo, egui::Button::new("Undo"))
                        .on_hover_ui(|ui| {
                            ui.label(shortcut_tip(ui.ctx(), Command::Undo));
                        })
                        .on_disabled_hover_text("No changes to undo.")
                        .clicked()
                    {
                        self.apply(inspector::take_draft(ui.ctx()));
                        self.undo(false);
                        // A draft belongs to the edit that preceded this Undo gesture.
                    }
                    if ui
                        .add_enabled(can_redo, egui::Button::new("Redo"))
                        .on_hover_ui(|ui| {
                            ui.label(shortcut_tip(ui.ctx(), Command::Redo));
                        })
                        .on_disabled_hover_text("No changes to redo.")
                        .clicked()
                    {
                        self.apply(inspector::take_draft(ui.ctx()));
                        self.undo(true);
                    }
                    if inline_prompt {
                        let doc = self.document.as_ref().expect("project is open");
                        (send, set_up) = self.services.agent_composer(
                            ui,
                            (ui.available_width() - 235.0).max(148.0),
                            &doc.project,
                            self.playhead,
                            &self.selection,
                        );
                    }
                    if !agent_tab {
                        let width = (ui.available_width() - 85.0).clamp(64.0, 154.0);
                        ui.allocate_ui_with_layout(
                            egui::vec2(width, 26.0),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                if let Some(at) = pinned {
                                    if ui
                                        .button(format!(
                                            "Pinned · {}",
                                            crate::timeline::fine_clock(at)
                                        ))
                                        .on_hover_text(
                                            "Review your pinned note and targets before sending.",
                                        )
                                        .clicked()
                                    {
                                        self.focus_note = true;
                                        set_up = true;
                                    }
                                } else {
                                    set_up |= self.services.agent_pill(ui, self.export.running);
                                }
                            },
                        );
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        export = ui
                            .add(theme::primary("Export"))
                            .on_hover_ui(|ui| {
                                ui.label(shortcut_tip(ui.ctx(), Command::Export));
                            })
                            .clicked();
                    });
                });
                if send {
                    self.run_agent(ui.ctx());
                }
                if set_up {
                    self.right_tab = RightTab::Agent;
                }
                if export {
                    self.open_export();
                }
                if back {
                    self.apply(inspector::take_draft(ui.ctx()));
                    match self.save() {
                        Ok(()) => {
                            self.playback.stop();
                            self.document = None;
                            self.style_trial = None;
                            self.preview_due = None;
                            self.texture = None;
                            self.services.prompt.clear();
                            self.notes = Notes::default();
                            self.note_draft = Draft::default();
                            self.refresh_projects();
                            self.inbox = inbox_files(&self.workspace);
                        }
                        Err(error) => self.notice(format!("Could not save the project: {error:#}")),
                    }
                }
            });
    }

    pub(super) fn status_bar(&mut self, ui: &mut egui::Ui) {
        let mut show_export = false;
        let mut show_change = None;
        let mut undo_note = None;
        egui::Panel::bottom("status")
            .exact_size(38.0)
            .frame(panel_frame(ui).inner_margin(egui::Margin::symmetric(theme::PANEL_MARGIN, 5)))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let open = ui.button("Shortcuts").on_hover_ui(|ui| {
                        ui.label(shortcut_tip(ui.ctx(), Command::Shortcuts));
                    });
                    if open.clicked() {
                        self.shortcuts_open = true;
                    }
                    if self.document.is_some()
                        && ui
                            .button(if self.expanded_preview {
                                "Back to edit"
                            } else {
                                "Expand preview"
                            })
                            .on_hover_ui(|ui| {
                                ui.label(shortcut_tip(ui.ctx(), Command::ExpandPreview));
                            })
                            .clicked()
                    {
                        self.expanded_preview = !self.expanded_preview;
                    }
                    if self.document.is_some() {
                        super::preview::safe_area_toggle(ui, &mut self.safe_guide);
                    }
                    ui.separator();
                    if let Some(work) = &self.doc_work {
                        theme::busy(ui);
                        status_label(ui, &work.progress, theme::TEXT_MUTED, 0.0);
                    } else if self.inbox_copy.is_some() || self.export.running {
                        theme::busy(ui);
                        if self.inbox_copy.is_some() {
                            ui.label("Copying files to the inbox...");
                        } else {
                            ui.label(self.export.status());
                        }
                    } else if let Some(status) = self
                        .notices
                        .status
                        .as_ref()
                        .filter(|status| status.active(Instant::now()))
                    {
                        let doc = self.document.as_ref();
                        let first = match status.about {
                            About::Change(_) => {
                                doc.and_then(|doc| self.timeline.first_change(&doc.project))
                            }
                            _ => None,
                        };
                        let note = match status.about {
                            About::Change(note) => note.filter(|_| !self.services.agent_busy),
                            _ => None,
                        };
                        // Undo gets its room before a long message takes it.
                        status_label(
                            ui,
                            &status.message,
                            status.kind.color(),
                            if note.is_some() { 60.0 } else { 0.0 },
                        );
                        if status.about == About::Export {
                            show_export = doc.is_some() && ui.button("Show").clicked();
                        } else if let Some(at) = first {
                            let show = ui.button("Show").on_hover_text(
                                "Go to the first change. Changes are green on the timeline.",
                            );
                            show_change = show.clicked().then_some(at);
                        }
                        if let Some(note) = note {
                            let undo = ui
                                .button("Undo")
                                .on_hover_text("Restore the project before this note.");
                            undo_note = undo.clicked().then_some(note);
                        }
                    } else if self.document.is_some()
                        && self.export.resume_tab.is_some()
                        && (self.expanded_preview || !matches!(self.right_tab, RightTab::Review(_)))
                    {
                        show_export = ui.link("Back to export").clicked();
                    } else if let Some(line) = self.guide_line() {
                        // Idle, the status bar names the current step, or "Show guide" once hidden.
                        let label = if text_width(ui, &line) + 162.0 > ui.available_width() {
                            "Show guide"
                        } else {
                            &line
                        };
                        if ui.link(label).on_hover_text(&line).clicked() {
                            self.expanded_preview = false;
                            self.show_guide();
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        self.text_size_choice(ui);
                    });
                });
            });
        if show_export {
            self.open_export();
        }
        if let Some(at) = show_change {
            self.seek(at);
        }
        if let Some(note) = undo_note {
            self.note_action(notes::Action::Undo(note));
        }
        self.error_banner(ui);
        self.missing_banner(ui);
    }

    /// Names the media files the open project cannot find, with Look in a folder.
    fn missing_banner(&mut self, ui: &mut egui::Ui) {
        use veecut_engine::workspace::relink;
        let Some(doc) = &self.document else {
            return;
        };
        // ponytail: stats every asset each two seconds; fine for hundreds of assets.
        let tick = (ui.input(|i| i.time) / 2.0) as u64;
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs(2));
        let key = (doc.dir().to_path_buf(), doc.revision, tick);
        if self.missing.as_ref().map(|(k, _)| k) != Some(&key) {
            let names = relink::missing(&doc.project, doc.dir())
                .into_iter()
                .map(|asset| {
                    let name = asset
                        .path
                        .file_name()
                        .unwrap_or(asset.path.as_os_str())
                        .to_string_lossy()
                        .into_owned();
                    (asset.id.clone(), name)
                })
                .collect::<Vec<_>>();
            let restored = self
                .missing
                .as_ref()
                .is_some_and(|(_, before)| before.iter().any(|old| !names.contains(old)));
            self.missing = Some((key, names));
            // A file that came back: draw it and read its waveform again.
            if restored {
                self.invalidate_preview();
                self.queue_waveforms();
            }
        }
        let missing = &self.missing.as_ref().expect("filled above").1;
        if missing.is_empty() {
            return;
        }
        let one = match missing.as_slice() {
            [(id, _)] => Some(id.clone()),
            _ => None,
        };
        let message = match missing.as_slice() {
            [(_, name)] => format!(
                "{name} is not where this project expects it. Clips that use it show nothing until it is found."
            ),
            many => format!(
                "{} media files are not where this project expects them: {}. Clips that use them show nothing until they are found.",
                many.len(),
                many.iter()
                    .map(|(_, name)| name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        };
        let (mut look, mut choose) = (false, false);
        egui::Panel::bottom("missing_media")
            .frame(
                panel_frame(ui)
                    .fill(theme::BG_RAISED)
                    .inner_margin(egui::Margin::symmetric(theme::PANEL_MARGIN, 8)),
            )
            .show(ui, |ui| {
                ui.add(egui::Label::new(egui::RichText::new(message).color(theme::WARN)).wrap());
                ui.horizontal(|ui| {
                    look = ui
                        .button("Look in a folder...")
                        .on_hover_text("VeeCut looks for files with the same name in that folder and the folders inside it.")
                        .clicked();
                    if one.is_some() {
                        choose = ui
                            .button("Choose the file...")
                            .on_hover_text("Pick the file yourself, for example after renaming it.")
                            .clicked();
                    }
                });
            });
        if look && let Some(folder) = rfd::FileDialog::new().pick_folder() {
            self.relink_from(folder);
        }
        if choose
            && let Some(id) = one
            && let Some(file) = rfd::FileDialog::new().pick_file()
        {
            self.relink_file(&id, &file);
        }
    }

    /// Points asset `id` at `file`, as one undo step, or says why the file does not fit.
    fn relink_file(&mut self, id: &str, file: &std::path::Path) {
        let Some(doc) = &self.document else {
            return;
        };
        match self.workspace.relink_op(&doc.project, doc.dir(), id, file) {
            Ok(op) => {
                self.apply(vec![op]);
                self.wave_pending.remove(id);
                self.waveforms.remove(id);
                self.queue_waveforms();
                self.post_status(StatusKind::Success, "Found the file. Undo takes it back.");
            }
            Err(error) => self.notice(format!("{error:#}")),
        }
        self.missing = None;
    }

    /// Points every missing asset with exactly one usable match under `folder` at it, as one
    /// undo step, and names what is still missing.
    pub(super) fn relink_from(&mut self, folder: std::path::PathBuf) {
        let Some(doc) = &self.document else {
            return;
        };
        // ponytail: walks and probes on the UI thread after the click; a worker if big folders stall it.
        let found = self
            .workspace
            .find_missing(&doc.project, doc.dir(), &[folder]);
        let mut ops = Vec::new();
        let mut problems = Vec::new();
        let mut ids = Vec::new();
        for entry in found {
            match entry.found {
                Some(file) => {
                    match self
                        .workspace
                        .relink_op(&doc.project, doc.dir(), &entry.id, &file)
                    {
                        Ok(op) => {
                            ops.push(op);
                            ids.push(entry.id);
                        }
                        Err(error) => problems.push(format!("{error:#}")),
                    }
                }
                None => problems.extend(entry.problem),
            }
        }
        let relinked = ops.len();
        if relinked > 0 {
            self.apply(ops);
            // Their waveforms failed while the files were missing; read them again.
            for id in &ids {
                self.wave_pending.remove(id);
                self.waveforms.remove(id);
            }
            self.queue_waveforms();
            let noun = if relinked == 1 { "file" } else { "files" };
            self.post_status(
                StatusKind::Success,
                format!("Found {relinked} {noun}. Undo takes it back."),
            );
        }
        for problem in problems {
            self.notice(problem);
        }
        self.missing = None;
    }

    /// Small, Medium or Large text, applied at once and saved in `[studio] text_size`.
    fn text_size_choice(&mut self, ui: &mut egui::Ui) {
        use veecut_engine::config::{Config, TextSize};
        let current = TextSize::ALL
            .into_iter()
            .min_by(|a, b| {
                (a.zoom() - ui.ctx().zoom_factor())
                    .abs()
                    .total_cmp(&(b.zoom() - ui.ctx().zoom_factor()).abs())
            })
            .unwrap_or_default();
        let mut chosen = current;
        egui::ComboBox::from_id_salt("text_size")
            .selected_text(format!("Text size: {}", current.label()))
            .show_ui(ui, |ui| {
                for size in TextSize::ALL {
                    ui.selectable_value(&mut chosen, size, size.label());
                }
            });
        if chosen != current {
            ui.ctx().set_zoom_factor(chosen.zoom());
            let saved = Config::load().and_then(|mut config| {
                config.studio.text_size = chosen;
                config.save()
            });
            if let Err(error) = saved {
                self.notice(format!("Could not save the text size: {error:#}"));
            }
        }
    }

    /// The oldest error, wrapped in full above the status bar, with Copy and Dismiss.
    fn error_banner(&mut self, ui: &mut egui::Ui) {
        let Some(message) = self.notices.errors.front() else {
            return;
        };
        let more = self.notices.errors.len() - 1;
        let mut dismiss = false;
        egui::Panel::bottom("errors")
            .frame(
                panel_frame(ui)
                    .fill(theme::BG_RAISED)
                    .inner_margin(egui::Margin::symmetric(theme::PANEL_MARGIN, 8)),
            )
            .show(ui, |ui| {
                // ponytail: about five lines show at once and longer errors scroll; Copy takes
                // the whole text either way.
                egui::ScrollArea::vertical()
                    .id_salt("error_banner")
                    .max_height(84.0)
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(egui::RichText::new(message).color(theme::BAD))
                                .wrap()
                                .selectable(true),
                        );
                    });
                ui.horizontal(|ui| {
                    if ui.button("Copy").clicked() {
                        ui.ctx().copy_text(message.clone());
                    }
                    dismiss = ui.button("Dismiss").clicked();
                    if more > 0 {
                        ui.weak(format!("{more} more after this one"));
                    }
                });
            });
        if dismiss {
            self.notices.errors.pop_front();
        }
    }
}

/// Width of `text` laid out on one line.
fn text_width(ui: &egui::Ui, text: impl Into<egui::WidgetText>) -> f32 {
    text.into()
        .into_galley(
            ui,
            Some(egui::TextWrapMode::Extend),
            f32::INFINITY,
            egui::TextStyle::Body,
        )
        .size()
        .x
}

fn status_label(ui: &mut egui::Ui, message: &str, color: egui::Color32, extra: f32) {
    // Leave room for Show and Text size even with Large text and a long status.
    ui.scope(|ui| {
        ui.set_max_width((ui.available_width() - 220.0 - extra).max(32.0));
        ui.add(egui::Label::new(egui::RichText::new(message).color(color)).truncate())
            .on_hover_text(message);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_wait_for_dismissal_even_after_status_expires() {
        let now = Instant::now();
        let status = Status {
            message: "Saved".into(),
            kind: StatusKind::Success,
            at: now,
            about: About::Nothing,
        };
        let mut notices = Notices {
            status: Some(status),
            ..Default::default()
        };
        notices.error("Could not save.".into());
        notices.error("Could not save.".into());
        notices.error("Could not export.".into());
        assert!(
            !notices
                .status
                .as_ref()
                .unwrap()
                .active(now + Duration::from_secs(61))
        );
        assert_eq!(
            notices.errors.pop_front().as_deref(),
            Some("Could not save.")
        );
        assert_eq!(
            notices.errors.pop_front().as_deref(),
            Some("Could not export.")
        );
    }
}
