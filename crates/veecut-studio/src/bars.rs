//! The top bar and the status bar with its notices. Errors stay until dismissed; other messages
//! disappear after 12 seconds.
use std::collections::VecDeque;

use super::shortcuts::{Command, shortcut_tip};
use super::welcome::canvas_combo;
use super::*;
use crate::services::style_title;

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
}

impl Status {
    fn active(&self, now: Instant) -> bool {
        now.duration_since(self.at) < Duration::from_secs(12)
    }
}

#[derive(Default)]
pub(super) struct Notices {
    status: Option<Status>,
    errors: VecDeque<String>,
}

impl Notices {
    fn error(&mut self, message: String) {
        if !self.errors.contains(&message) {
            self.errors.push_back(message);
        }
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
        });
    }

    pub(super) fn top_bar(&mut self, ui: &mut egui::Ui) {
        if self.document.is_none() {
            return;
        }
        egui::Panel::top("top")
            .frame(panel_frame(ui))
            .show(ui, |ui| {
                let mut back = false;
                let mut send = false;
                let mut export = false;
                ui.horizontal(|ui| {
                    back = ui
                        .add_enabled(!self.services.agent_busy, egui::Button::new("Projects"))
                        .on_disabled_hover_text("Stop the agent or wait for this note to finish.")
                        .clicked();
                    let Some(doc) = &self.document else { return };
                    ui.allocate_ui_with_layout(
                        egui::vec2(134.0, 0.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.add(
                                egui::Label::new(egui::RichText::new(&doc.project.name).strong())
                                    .truncate(),
                            )
                            .on_hover_text(&doc.project.name);
                            let (save, color) = if self.autosave_failed {
                                ("Not saved", theme::BAD)
                            } else if doc.dirty.is_some() {
                                ("Saving...", theme::TEXT_MUTED)
                            } else {
                                ("Saved", theme::OK)
                            };
                            ui.colored_label(color, egui::RichText::new(save).small())
                                .on_hover_ui(|ui| {
                                    ui.label(shortcut_tip(ui.ctx(), Command::Save));
                                });
                            if let Some(style) = &doc.project.style {
                                let label = format!("Style: {}", style_title(&style.name));
                                ui.add(
                                    egui::Label::new(egui::RichText::new(&label).small())
                                        .truncate(),
                                )
                                .on_hover_text(&label);
                            }
                        },
                    );
                    let mut canvas = doc.project.canvas.clone();
                    let can_undo = !doc.undo.is_empty();
                    let can_redo = !doc.redo.is_empty();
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
                    if self.right_tab != RightTab::Agent {
                        let doc = self.document.as_ref().expect("project is open");
                        // Reserve room for the pill and Export before sizing the prompt.
                        send = self.services.agent_composer(
                            ui,
                            (ui.available_width() - 275.0).max(168.0),
                            &doc.project,
                            self.playhead,
                            &self.selection,
                        );
                    }
                    ui.allocate_ui_with_layout(
                        egui::vec2(180.0, 24.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                            self.services.agent_pill(ui, self.export.running);
                        },
                    );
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
                    ui.separator();
                    if !self.notices.errors.is_empty() {
                        if ui.button("Dismiss error").clicked() {
                            self.notices.errors.pop_front();
                        }
                        if let Some(message) = self.notices.errors.front() {
                            status_label(ui, message, theme::BAD);
                        }
                    } else if let Some(work) = &self.doc_work {
                        ui.spinner();
                        status_label(ui, &work.progress, theme::TEXT_MUTED);
                    } else if self.inbox_copy.is_some() || self.export.running {
                        ui.spinner();
                        ui.label(if self.inbox_copy.is_some() {
                            "Copying files to the inbox..."
                        } else {
                            "Exporting video..."
                        });
                    } else if let Some(status) = self
                        .notices
                        .status
                        .as_ref()
                        .filter(|status| status.active(Instant::now()))
                    {
                        status_label(ui, &status.message, status.kind.color());
                    }
                });
            });
    }
}

fn status_label(ui: &mut egui::Ui, message: &str, color: egui::Color32) {
    ui.add(egui::Label::new(egui::RichText::new(message).color(color)).truncate())
        .on_hover_text(message);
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
