//! The right panel: the Guide, the Inspector and the Agent tab.
use super::*;

impl Studio {
    pub(super) fn right_panel(&mut self, ui: &mut egui::Ui, visible_tab: RightTab) {
        egui::Panel::right("inspection")
            .default_size(270.0)
            .size_range(220.0..=(ui.available_width() - 202.0).clamp(220.0, 420.0))
            .resizable(true)
            .frame(panel_frame(ui))
            .show(ui, |ui| {
                if self.guide.on {
                    compact_tabs(
                        ui,
                        &mut self.right_tab,
                        [
                            (RightTab::Guide, "Guide"),
                            (RightTab::Inspector, "Inspector"),
                            (RightTab::Agent, "Agent"),
                        ],
                    );
                } else {
                    compact_tabs(
                        ui,
                        &mut self.right_tab,
                        [
                            (RightTab::Inspector, "Inspector"),
                            (RightTab::Agent, "Agent"),
                        ],
                    );
                }
                ui.separator();
                if let RightTab::Review(kind) = visible_tab {
                    self.review_panel(ui, kind);
                    return;
                }
                if visible_tab == RightTab::Agent {
                    // The agent panel pins its own composer and scrolls the rest itself.
                    if let Some(doc) = &self.document {
                        if std::mem::take(&mut self.focus_note) {
                            ui.memory_mut(|memory| {
                                memory.request_focus(RightTab::Agent.prompt_id())
                            });
                        }
                        let (send, action) = self.services.agent_panel(
                            ui,
                            &doc.project,
                            doc.revision,
                            self.playhead,
                            &self.selection,
                            self.export.running,
                            &mut self.notes,
                            &mut self.note_draft,
                        );
                        if let Some(action) = action {
                            self.note_action(action);
                        }
                        if send {
                            self.run_agent(ui.ctx());
                        }
                    }
                    return;
                }
                if visible_tab == RightTab::Inspector && self.selection.len() > 1 {
                    self.group_panel(ui);
                    return;
                }
                let mut act = None;
                egui::ScrollArea::vertical()
                    .id_salt((
                        "inspection_scroll",
                        self.epoch,
                        visible_tab == RightTab::Guide,
                    ))
                    .show(ui, |ui| {
                        let Some(doc) = &self.document else { return };
                        if visible_tab == RightTab::Guide {
                            // The steps first: at the smallest window the next one stays in view.
                            act =
                                guide::ui(ui, &self.guide_facts(), self.guide.exported.as_deref());
                            ui.separator();
                            inspector::receipt(ui, &doc.project, true);
                        } else {
                            let selected = self.selection.iter().next().map(String::as_str);
                            let changes = inspector::show(
                                ui,
                                &doc.project,
                                selected,
                                doc.dir(),
                                self.playhead,
                                |ui, area, asset| {
                                    self.services.file_preview(
                                        ui,
                                        area,
                                        &self.workspace,
                                        self.epoch,
                                        doc.dir(),
                                        asset,
                                    )
                                },
                            );
                            self.apply(changes);
                            self.cutout_ui(ui);
                        }
                    });
                if let Some(act) = act {
                    self.guide_act(act, ui.ctx());
                }
            });
    }

    /// What several selected items can do together. Their own settings show one at a time.
    fn group_panel(&mut self, ui: &mut egui::Ui) {
        use crate::timeline::{delete_ops, duplicate_ops};
        ui.heading(format!("{} items selected", self.selection.len()));
        let (delete, duplicate, ask) = ui
            .horizontal_wrapped(|ui| {
                (
                    ui.button("Delete").clicked(),
                    ui.button("Duplicate").clicked(),
                    ui.button("Ask agent")
                        .on_hover_text("Pin these items to a new note. Review it before sending.")
                        .clicked(),
                )
            })
            .inner;
        ui.weak("Select one item to change its settings.");
        let Some(doc) = &self.document else { return };
        if delete {
            self.apply(delete_ops(&doc.project, &self.selection));
        } else if duplicate {
            self.apply(duplicate_ops(&doc.project, &self.selection));
        } else if ask {
            self.ask_selection(ui.ctx());
        }
    }

    /// Keep the return action above the scroll area, even with a long note or a tiny window.
    fn review_panel(&mut self, ui: &mut egui::Ui, kind: Review) {
        let back = if self.export.resume_tab.is_some() {
            "Back to export"
        } else {
            "Back to guide"
        };
        if ui.add(theme::primary(back)).clicked() {
            self.leave_review();
            return;
        }
        let Some(doc) = &self.document else { return };
        let mut changes = Vec::new();
        let mut compare = None;
        egui::ScrollArea::vertical()
            .id_salt(("review", self.epoch, kind == Review::Agent))
            .show(ui, |ui| match kind {
                Review::Draft => {
                    if inspector::pending_reviews(&doc.project).next().is_none() {
                        ui.label("No review notes left.");
                    } else {
                        inspector::needs_review(ui, &doc.project, &mut changes);
                    }
                }
                Review::Agent => {
                    ui.heading("Agent edits to check");
                    let duration = doc.project.duration();
                    for note in self.notes.unfinished_edits().rev() {
                        ui.push_id(note.id, |ui| {
                            let state = if note.state == notes::State::Failed {
                                "Failed"
                            } else {
                                "Interrupted"
                            };
                            ui.colored_label(
                                theme::WARN,
                                format!("{} · {state}", note.agent.label()),
                            );
                            ui.strong(&note.marker.note);
                            ui.horizontal_wrapped(|ui| {
                                if note.can_compare() && ui.button("Compare").clicked() {
                                    compare = Some(note.id);
                                }
                                let at = note.marker.at;
                                if note.anchored
                                    && at >= 0.0
                                    && at < duration
                                    && !note.target_missing(&doc.project)
                                    && ui
                                        .button(format!(
                                            "Play at {}",
                                            crate::timeline::fine_clock(at)
                                        ))
                                        .clicked()
                                {
                                    inspector::request_play(ui.ctx(), at);
                                }
                            });
                            if let Some(message) = &note.message {
                                ui.label(message);
                            }
                            ui.separator();
                        });
                    }
                    ui.weak("Check for partial changes before retrying in Agent.");
                }
            });
        self.apply(changes);
        if let Some(id) = compare {
            self.note_action(notes::Action::Compare(id));
        }
    }

    pub(super) fn leave_review(&mut self) {
        if self.export.resume_tab.is_some() {
            self.open_export();
        } else {
            self.right_tab = RightTab::Guide;
        }
    }
}
