//! Audio: music under the edit with the sound of the whole, and the built-in sounds.
use super::*;

#[derive(Clone, Copy, Default, PartialEq)]
pub(in crate::app) enum Part {
    #[default]
    Music,
    Sounds,
}

#[derive(Default)]
pub(in crate::app) struct Audio {
    pub part: Part,
    pub sounds: sounds::Sounds,
}

impl Studio {
    pub(super) fn audio(&mut self, ui: &mut egui::Ui) {
        let all = [(Part::Music, "Music"), (Part::Sounds, "Sounds")];
        let part = &mut self.browse.audio.part;
        let mut room = parts(ui, part, &all);
        match *part {
            Part::Music => scroll(&mut room, "music", |ui| {
                self.music_ui(ui);
                if let Some(doc) = &self.document {
                    let changes = inspector::audio(ui, &doc.project);
                    self.apply(changes);
                }
            }),
            Part::Sounds => scroll(&mut room, "sounds", |ui| self.kit_ui(ui)),
        }
    }
}
