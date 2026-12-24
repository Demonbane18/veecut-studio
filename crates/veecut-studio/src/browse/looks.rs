//! Looks: whole styles to try, the person's own mixes of them, and the colour of the video.
use super::*;
use crate::services::{StyleAction, style_title};

#[derive(Clone, Copy, Default, PartialEq)]
pub(in crate::app) enum Part {
    #[default]
    Styles,
    Mixes,
    Look,
}

#[derive(Default)]
pub(in crate::app) struct Looks {
    pub part: Part,
}

impl Studio {
    pub(super) fn looks(&mut self, ui: &mut egui::Ui) {
        let all = [
            (Part::Styles, "Styles"),
            (Part::Mixes, "Mixes"),
            (Part::Look, "Look"),
        ];
        let before = self.browse.looks.part;
        let mut room = parts(ui, &mut self.browse.looks.part, &all);
        let part = self.browse.looks.part;
        if part == Part::Look {
            scroll(&mut room, "look", |ui| {
                if let Some(doc) = &self.document {
                    let changes = inspector::adjust(ui, &doc.project);
                    self.apply(changes);
                }
            });
            return;
        }
        if part != before {
            self.services.show_mixes(part == Part::Mixes);
        }
        let nav = self.services.style_search(&mut room);
        let mut area = egui::ScrollArea::vertical()
            .id_salt(("styles", part == Part::Mixes))
            .auto_shrink([false, false]);
        if nav.reset {
            area = area.vertical_scroll_offset(0.0);
        }
        area.show(&mut room, |ui| self.styles(ui, nav));
    }

    fn styles(&mut self, ui: &mut egui::Ui, nav: crate::services::StyleNav) {
        let Some(doc) = &self.document else { return };
        let shot = doc.style_shot(self.epoch, self.playhead);
        match self.services.styles_tab(ui, &self.workspace, shot, nav) {
            Some(StyleAction::Browse(only)) => {
                // A whole-style Apply must never sit beside a part-only browser.
                self.finish_style_trial(false);
                self.browse.looks.part = Part::Styles;
                self.services.show_mixes(false);
                self.services.browse_part(only, String::new());
                ui.ctx().request_repaint();
            }
            Some(StyleAction::Apply(name, dir)) => {
                self.apply(inspector::take_draft(ui.ctx()));
                self.configure_style(name, dir);
            }
            Some(StyleAction::Try(title, dir, only)) => {
                self.apply(inspector::take_draft(ui.ctx()));
                self.try_style(&title, &dir, only);
            }
            Some(StyleAction::Section(name, dir, section)) => {
                self.use_section(&name, &dir, section)
            }
            None => {}
        }
    }

    /// Uses one part of a style, such as its captions, as one undo step.
    fn use_section(&mut self, name: &str, dir: &Path, section: &'static str) {
        let Some(pack) = self.services.checked_style(dir) else {
            return;
        };
        let Some(doc) = &self.document else { return };
        let planned = look::section_ops_for(
            &self.workspace,
            &doc.project,
            doc.dir(),
            dir,
            &pack,
            section,
        );
        match planned {
            Ok(ops) => {
                let revision = doc.revision;
                self.apply(ops);
                if self
                    .document
                    .as_ref()
                    .is_some_and(|doc| doc.revision != revision)
                {
                    let title = style_title(name);
                    self.post_status(
                        StatusKind::Success,
                        format!("Used the {section} of {title}."),
                    );
                }
            }
            Err(error) => {
                self.notice(format!("Could not use that {section} section: {error:#}"));
            }
        }
    }
}
