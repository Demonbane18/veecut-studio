//! The inspector card at the right, for what is selected, and the lists the bar's "to check" opens.
use super::*;
use crate::{icons::Icon, kit};

/// Pictures that can stand behind a video.
const PICTURES: &[&str] = &["jpg", "jpeg", "png", "webp"];

/// The width a card starts with and may be dragged to, its gaps included.
pub(super) struct PanelSize {
    pub default: f32,
    pub range: std::ops::RangeInclusive<f32>,
}

impl PanelSize {
    /// No wider than what is left of `room` beside the player.
    pub fn beside_player(self, room: f32) -> Self {
        let (least, most) = self.range.into_inner();
        let most = most.min(room - PLAYER).max(least);
        Self {
            default: self.default.min(most),
            range: least..=most,
        }
    }
}

/// The least width of the player.
const PLAYER: f32 = 270.0;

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
    let spare = (width - browser - inspector - 2.0 * gaps - PLAYER).max(0.0);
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
                }
                let Some(doc) = &self.document else { return };
                self.inspector.dressing = self.clip_tools.busy().then(|| self.clip_tools.blurs());
                self.inspector.looks_open = self.browse.tab == browse::Tab::Captions
                    && self.browse.captions.part == browse::captions::Part::Styles;
                let keyed = self.inspector.keyed.clone();
                let scene = inspector::Scene {
                    project: &doc.project,
                    dir: doc.dir(),
                    playhead: self.playhead,
                    size: self.still_size,
                    keyed: &keyed,
                };
                let changes = inspector::show(ui, &mut self.inspector, &scene, &self.selection);
                self.apply(changes);
                let held = inspector::draft(ui.ctx());
                if self.picture.follow_fields(held) {
                    self.preview_due.get_or_insert_with(Instant::now);
                }
                if let Some(wish) = self.inspector.wish.take() {
                    self.grant(wish, ui.ctx());
                }
            });
    }

    /// Does what a form of the inspector cannot do itself.
    fn grant(&mut self, wish: inspector::Wish, ctx: &egui::Context) {
        use clip_tools::ClipTool;
        use inspector::Wish;
        let one = self.selection.iter().next().cloned();
        let tool = match wish {
            Wish::Crop => {
                self.start_crop(ctx);
                return;
            }
            Wish::Dropper => {
                self.start_dropper(ctx);
                return;
            }
            Wish::Play(from, to) => {
                self.play_part(from, to, ctx);
                return;
            }
            Wish::Backdrop => {
                let dialog = rfd::FileDialog::new().add_filter("Picture", PICTURES);
                if let Some(file) = dialog.pick_file() {
                    self.use_backdrop(file, one);
                }
                return;
            }
            Wish::Beat => {
                self.cut_to_the_beat();
                return;
            }
            Wish::Captions(look) => {
                self.wear_look(&look);
                return;
            }
            Wish::Lut => {
                let dialog = rfd::FileDialog::new().add_filter("Color filter", &["cube"]);
                if let Some(file) = dialog.pick_file() {
                    self.use_lut(file, one);
                }
                return;
            }
            Wish::Person { blur, whole } => ClipTool::Person { blur, whole },
            Wish::Behind => ClipTool::Behind,
            Wish::Reverse => ClipTool::Reverse,
            Wish::Ramp(curve, strength) => ClipTool::Ramp(curve, strength),
        };
        if let Some(id) = one {
            self.use_tool(tool, id);
        }
    }

    /// Plays from one moment to another and goes back to where the playhead was.
    fn play_part(&mut self, from: f64, to: f64, ctx: &egui::Context) {
        if self.playback.playing {
            self.toggle_play(ctx);
        }
        let Some(doc) = &self.document else { return };
        let back = std::mem::replace(&mut self.playhead, doc.project.canvas.snap(from));
        self.preview_due = None;
        self.playback.request(
            &doc.project,
            doc.dir(),
            self.playhead,
            self.preview_size,
            playback::Mode::Audition { until: to },
            ctx,
        );
        self.playback.back = Some(back);
    }

    /// What several selected items can do together. What they have in common is set below it.
    fn group_panel(&mut self, ui: &mut egui::Ui) {
        use shortcuts::Command;
        let project = self.document.as_ref().map(|doc| &doc.project);
        let apart = project
            .is_some_and(|project| crate::timeline::edit::can_group(project, &self.selection));
        let (icon, word, command) = if apart {
            (Icon::LINK, "Group", Command::Group)
        } else {
            (Icon::LINK_BREAK, "Ungroup", Command::Ungroup)
        };
        let title = format!("{} items", self.selection.len());
        // The button first: its width is not up to the title.
        let right = egui::Layout::right_to_left(egui::Align::Center);
        ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 30.0), right, |ui| {
            if ui.button((icon, word)).clicked() {
                self.run_command(command, ui.ctx());
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.heading(title);
            });
        });
        ui.add_space(4.0);
    }

    /// How much waits for a look: notes of the first cut, what VeeCut found since, and requests
    /// that stopped halfway.
    pub(super) fn to_check(&self) -> usize {
        self.document.as_ref().map_or(0, |doc| {
            inspector::pending_reviews(&doc.project).count()
                + self.open_findings().count()
                + self.notes.unfinished_edits().count()
        })
    }

    /// What the requests of this session left to check, each with its place among the findings:
    /// not of one that was taken back, and not what the edit has settled since.
    pub(super) fn open_findings(&self) -> impl Iterator<Item = (usize, &str)> {
        let project = self.document.as_ref().map(|doc| &doc.project);
        let all = self.ask.findings.iter().enumerate();
        all.filter(move |(_, found)| {
            let request = self.notes.get(found.note);
            request.is_none_or(|note| note.state != notes::State::Undone)
                && project.is_some_and(|p| !veecut_engine::fix::settled(&found.words, p))
        })
        .map(|(index, found)| (index, found.words.as_str()))
    }

    /// True once a press here led somewhere else.
    pub(super) fn review_ui(&mut self, ui: &mut egui::Ui) -> bool {
        if self.export.resume && ui.add(kit::filled("Back to export")).clicked() {
            self.open_export();
            return true;
        }
        let Some(doc) = &self.document else {
            return false;
        };
        let mut changes = Vec::new();
        let mut act = None;
        let mut fine = None;
        let mut way_out = None;
        kit::scroll(ui, "review", 400.0, |ui| {
            if self.to_check() == 0 {
                ui.weak("Nothing left to check.");
                return;
            }
            way_out = inspector::needs_review(ui, &doc.project, &mut changes);
            for (index, words) in self.open_findings() {
                let at = inspector::time_in(words).filter(|at| *at < doc.project.duration());
                let row = ui.push_id(("finding", index), |ui| {
                    inspector::finding_row(ui, words, at)
                });
                let (checked, fix) = row.inner;
                way_out = fix.or(way_out.take());
                match (checked, at) {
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
        if let Some(fix) = &way_out {
            self.take_way_out(fix);
        }
        way_out.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_player_keeps_its_room_whatever_the_cards_are_dragged_to() {
        for width in [738.0, 835.0, 960.0, 1280.0, 1440.0] {
            let (browser, inspector) = columns(width);
            let left = width - browser.range.end();
            let inspector = inspector.beside_player(left);
            assert!(left - inspector.range.end() > PLAYER - 0.1, "{width}");
            assert!(inspector.range.contains(&inspector.default), "{width}");
        }
    }
}
