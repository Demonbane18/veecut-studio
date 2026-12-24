//! The inspector card at the right, for what is selected, and the lists the bar's "to check" opens.
use super::*;
use crate::{icons::Icon, kit};

/// The width a card starts with and may be dragged to, its gaps included.
pub(super) struct PanelSize {
    pub default: f32,
    pub range: std::ops::RangeInclusive<f32>,
}

/// How a window of `width` is shared: the browser, then the inspector. The player gets the rest,
/// whatever the other two are dragged to at least enough for its controls.
pub(super) fn columns(width: f32) -> (PanelSize, PanelSize) {
    let gaps = 2.0 * f32::from(theme::GAP);
    // Large text on the smallest window leaves about 740 points.
    let (browser, inspector) = if width < 900.0 {
        (236.0, 200.0)
    } else {
        (320.0, 250.0)
    };
    let spare = (width - browser - inspector - 2.0 * gaps - 270.0).max(0.0);
    let size = |least: f32, usual: f32, most: f32| PanelSize {
        default: usual.max(least) + gaps,
        range: least + gaps..=(least + spare).min(most) + gaps,
    };
    (
        size(browser, (width * 0.285).min(410.0), 520.0),
        size(inspector, (width * 0.208).min(300.0), 380.0),
    )
}

impl Studio {
    pub(super) fn inspector(&mut self, ui: &mut egui::Ui, size: PanelSize) {
        egui::Panel::right("inspector")
            .default_size(size.default)
            .size_range(size.range)
            .resizable(true)
            .show_separator_line(false)
            .frame(theme::card(theme::PANEL_MARGIN).outer_margin(egui::Margin {
                left: theme::GAP,
                right: theme::GAP,
                top: 0,
                bottom: theme::GAP,
            }))
            .show(ui, |ui| {
                // A child, so that a row too wide for the card cannot push it over the player.
                let room = ui.available_rect_before_wrap();
                ui.advance_cursor_after_rect(room);
                let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(room));
                if self.selection.len() > 1 {
                    self.group_panel(ui);
                    return;
                }
                egui::ScrollArea::vertical()
                    .id_salt(("inspector", self.epoch))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let Some(doc) = &self.document else { return };
                        let selected = self.selection.iter().next().map(String::as_str);
                        let changes = inspector::show(
                            ui,
                            &doc.project,
                            selected,
                            doc.dir(),
                            self.playhead,
                            |ui, area, asset| {
                                let (ws, dir) = (&self.workspace, doc.dir());
                                let picture = self
                                    .services
                                    .file_preview(ui, area, ws, self.epoch, dir, asset);
                                picture.is_some_and(|picture| {
                                    paint_texture(ui, area, &picture);
                                    true
                                })
                            },
                        );
                        self.apply(changes);
                        self.cutout_ui(ui);
                    });
            });
    }

    /// What several selected items can do together. Their own settings show one at a time.
    fn group_panel(&mut self, ui: &mut egui::Ui) {
        ui.heading(format!("{} items", self.selection.len()));
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            use shortcuts::Command;
            for (icon, word, command) in [
                (Icon::COPY, "Duplicate", Command::Duplicate),
                (Icon::TRASH, "Delete", Command::Delete),
            ] {
                if ui.button((icon, word)).clicked() {
                    self.run_command(command, ui.ctx());
                }
            }
            if ui.button((Icon::CHAT_CIRCLE_DOTS, "Ask")).clicked() {
                self.ask_selection(ui.ctx());
            }
        });
    }

    /// How much waits for a look: notes of the first cut, what VeeCut found since, and requests
    /// that stopped halfway.
    pub(super) fn to_check(&self) -> usize {
        self.document.as_ref().map_or(0, |doc| {
            inspector::pending_reviews(&doc.project).count()
                + self.ask.findings.len()
                + self.notes.unfinished_edits().count()
        })
    }

    pub(super) fn review_ui(&mut self, ui: &mut egui::Ui) {
        if self.export.resume && ui.add(kit::filled("Back to export")).clicked() {
            self.open_export();
            return;
        }
        let Some(doc) = &self.document else { return };
        let mut changes = Vec::new();
        let mut act = None;
        let mut fine = None;
        kit::scroll(ui, "review", 400.0, |ui| {
            if self.to_check() == 0 {
                ui.weak("Nothing left to check.");
                return;
            }
            inspector::needs_review(ui, &doc.project, &mut changes);
            for (index, words) in self.ask.findings.iter().enumerate() {
                let at = inspector::time_in(words).filter(|at| *at < doc.project.duration());
                let row = ui.push_id(("finding", index), |ui| inspector::check_row(ui, words, at));
                match (row.inner, at) {
                    (Some(inspector::Checked::Fine), _) => fine = Some(index),
                    (Some(inspector::Checked::Look), Some(at)) => {
                        inspector::request_play(ui.ctx(), at);
                    }
                    _ => {}
                }
            }
            for note in self.notes.unfinished_edits().rev() {
                ui.push_id(note.id, |ui| {
                    let words = format!(
                        "{} stopped halfway: {}",
                        crate::changes::quote(&note.marker.note),
                        note.changes.join(", ")
                    );
                    match inspector::check_row(ui, &words, note.times.first().copied()) {
                        Some(inspector::Checked::Fine) => {
                            act = Some(notes::Action::Remove(note.id));
                        }
                        Some(inspector::Checked::Look) => {
                            let at = note.times.first().copied().unwrap_or_default();
                            inspector::request_play(ui.ctx(), at);
                        }
                        None => {}
                    }
                    ui.horizontal(|ui| {
                        ui.add_space(34.0);
                        if ui.add(kit::quiet("Compare")).clicked() {
                            act = Some(notes::Action::Compare(note.id));
                        }
                    });
                });
            }
        });
        if let Some(index) = fine {
            self.ask.findings.remove(index);
        }
        self.apply(changes);
        if let Some(act) = act {
            self.note_action(act);
        }
    }
}
