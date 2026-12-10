//! The right panel: the Inspector and the Agent tab.
use super::*;

impl Studio {
    pub(super) fn right_panel(&mut self, ui: &mut egui::Ui, visible_tab: RightTab) {
        egui::Panel::right("inspection")
            .default_size(270.0)
            .size_range(220.0..=420.0)
            .resizable(true)
            .frame(panel_frame(ui))
            .show(ui, |ui| {
                compact_tabs(
                    ui,
                    &mut self.right_tab,
                    [
                        (RightTab::Inspector, "Inspector"),
                        (RightTab::Agent, "Agent"),
                    ],
                );
                ui.separator();
                egui::ScrollArea::vertical()
                    .id_salt("inspection_scroll")
                    .show(ui, |ui| {
                        if let Some(doc) = &self.document {
                            match visible_tab {
                                RightTab::Inspector => {
                                    let selected = self.selection.iter().next().map(String::as_str);
                                    let changes = inspector::show(
                                        ui,
                                        &doc.project,
                                        selected,
                                        doc.dir(),
                                        self.playhead,
                                    );
                                    self.apply(changes);
                                    self.cutout_ui(ui);
                                }
                                RightTab::Agent => {
                                    if std::mem::take(&mut self.focus_note) {
                                        ui.memory_mut(|memory| {
                                            memory.request_focus(RightTab::Agent.prompt_id())
                                        });
                                    }
                                    let (send, action) = self.services.agent_panel(
                                        ui,
                                        &doc.project,
                                        self.playhead,
                                        &self.selection,
                                        self.export.running,
                                        &self.notes,
                                        &mut self.note_draft,
                                    );
                                    if let Some(action) = action {
                                        self.note_action(action);
                                    }
                                    if send {
                                        self.run_agent(ui.ctx());
                                    }
                                }
                            }
                        }
                    });
            });
    }
}
