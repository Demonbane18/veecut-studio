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
                let mut act = None;
                egui::ScrollArea::vertical()
                    .id_salt("inspection_scroll")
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
}
