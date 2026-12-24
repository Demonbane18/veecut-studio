//! Text: the presets as pictures. One goes in at the playhead, or wherever it is dragged to.
use super::*;

impl Studio {
    pub(super) fn text(&mut self, ui: &mut egui::Ui) {
        let mut add = None;
        scroll(ui, "text", |ui| {
            let presets = TextPreset::ALL;
            kit::card_grid(ui, presets.len(), 1.05, None, |ui, index| {
                let preset = presets[index];
                let picked = kit::Card::new(preset.label()).show(ui, |ui, area| {
                    let picture = self
                        .services
                        .text_preview(ui, area, &self.workspace, preset);
                    if let Some(picture) = picture {
                        kit::cover(ui, area, &picture);
                    }
                });
                picked.card.dnd_set_drag_payload(preset);
                if picked.once() {
                    add = Some(preset);
                }
            });
        });
        if let Some(preset) = add {
            self.apply(vec![crate::timeline::preset_text(preset, self.playhead)]);
        }
    }
}
