//! Captions from and into subtitle files, in another language, made again, and gone.
use super::{super::audio::Made, *};

#[derive(Clone, Copy)]
pub(super) enum Act {
    Translate,
    Import,
    /// With this ending.
    Save(&'static str),
    /// Makes them again from what is said.
    Listen,
    Remove,
}

/// Subtitles from a file, until the person has said what they are for.
pub(in crate::app) struct Import {
    name: String,
    text: String,
    count: usize,
}

/// What a translation should be, before the agent is asked for it.
pub(in crate::app) struct Translate {
    into: usize,
    /// Under the words that are said, or in place of them.
    under: bool,
}

const LANGUAGES: [&str; 12] = [
    "English",
    "Filipino",
    "Taglish",
    "Cebuano",
    "Ilocano",
    "Spanish",
    "Japanese",
    "Korean",
    "Chinese",
    "Indonesian",
    "Arabic",
    "French",
];

fn request(into: &str, under: bool) -> String {
    if under {
        format!(
            "Translate the captions into {into}. Keep them as they are and show the {into} as a second line under each one."
        )
    } else {
        format!(
            "Translate the captions into {into} and show that instead, line by line at the same times."
        )
    }
}

impl Studio {
    pub(super) fn captions_act(&mut self, act: Act, ctx: &egui::Context) {
        self.apply(inspector::take_draft(ctx));
        match act {
            Act::Translate => {
                self.browse.captions.translate = Some(Translate {
                    into: 0,
                    under: true,
                });
            }
            Act::Import => {
                let file = rfd::FileDialog::new()
                    .set_title("Choose subtitles")
                    .add_filter("Subtitles", &["srt", "vtt"])
                    .pick_file();
                if let Some(file) = file {
                    self.import_subtitles(&file);
                }
            }
            Act::Save(ending) => {
                let Some(doc) = &self.document else { return };
                let words = match ending {
                    "vtt" => pages::to_vtt(&doc.project),
                    _ => pages::to_srt(&doc.project),
                };
                let file = rfd::FileDialog::new()
                    .set_title("Save the captions")
                    .set_file_name(format!("{}.{ending}", doc.project.name))
                    .add_filter("Subtitles", &[ending])
                    .save_file();
                let Some(file) = file else { return };
                match std::fs::write(&file, words) {
                    Ok(()) => {
                        let said = format!("Captions saved as {}.", filename(&file));
                        self.post_status(StatusKind::Success, said);
                    }
                    Err(error) => self.notice(format!("Could not save the captions: {error}")),
                }
            }
            Act::Listen => self.listen_again(),
            Act::Remove => {
                let Some(doc) = &self.document else { return };
                let mut next = doc.project.clone();
                for track in &mut next.tracks {
                    if track.kind == TrackKind::Captions {
                        track.items.clear();
                    }
                }
                if self.replace_edit(Ok(next)) {
                    let said = "Captions removed. Undo brings them back.";
                    self.post_status(StatusKind::Success, said);
                }
            }
        }
    }

    /// Takes the subtitles in `file` for the captions. When there are captions already, asks what
    /// becomes of them.
    pub(in crate::app) fn import_subtitles(&mut self, file: &Path) {
        let Some(doc) = &self.document else { return };
        let name = filename(file);
        let read = || -> Result<Import> {
            let bytes = std::fs::read(file).with_context(|| format!("reading {name}"))?;
            let text = subtitles::decode(&bytes)?;
            let count = subtitles::import(&doc.project, &text)?.pages.len();
            Ok(Import {
                name: name.clone(),
                text,
                count,
            })
        };
        match read() {
            Ok(import) if self.has_captions() => self.browse.captions.import = Some(import),
            Ok(import) => self.replace_captions(&import.text),
            Err(error) => self.notice(format!("{error:#}")),
        }
    }

    /// Puts subtitles in place of the captions, as one step to undo.
    fn replace_captions(&mut self, text: &str) {
        let Some(doc) = &self.document else { return };
        let found = subtitles::import(&doc.project, text).and_then(|found| {
            let (count, late) = (found.pages.len(), found.late);
            Ok((
                count,
                late,
                subtitles::import_ops(&doc.project, found.pages)?,
            ))
        });
        let (count, late, changes) = match found {
            Ok(found) => found,
            Err(error) => {
                self.notice(format!("{error:#}"));
                return;
            }
        };
        let locked = doc.locked.is_some();
        if !self.apply(changes) {
            if !locked {
                let said = "These captions are already in the edit.";
                self.post_status(StatusKind::Status, said);
            }
            return;
        }
        let lines = if count == 1 { "caption" } else { "captions" };
        let mut said = format!("Added {count} {lines}.");
        if late > 0 {
            said += &format!(" {late} after the end of the edit left out.");
        }
        self.post_status(StatusKind::Success, said);
    }

    /// Asks what subtitles are for in an edit that has captions.
    pub(super) fn import_dialog(&mut self, ctx: &egui::Context) {
        let Some(import) = &self.browse.captions.import else {
            return;
        };
        let (mut replace, mut second) = (false, false);
        let dialog = kit::dialog(ctx, "Import subtitles", 400.0, |ui| {
            let words = format!(
                "“{}” has {} lines, and this edit has captions already.",
                import.name, import.count
            );
            ui.add(egui::Label::new(egui::RichText::new(words).color(theme::TEXT_MUTED)).wrap());
            kit::buttons(ui, |ui| {
                replace = ui.add(kit::filled("Replace captions")).clicked();
                second = ui
                    .button("Add as second line")
                    .on_hover_text("Smaller, under the captions: for another language")
                    .clicked();
                ui.add(kit::quiet("Cancel")).clicked()
            })
        });
        if !replace && !second && !dialog.inner && !dialog.close {
            return;
        }
        let Some(import) = self.browse.captions.import.take() else {
            return;
        };
        if replace {
            self.replace_captions(&import.text);
        } else if second {
            self.make("second line", "Adding the second line", move |bench| {
                let (changes, count) =
                    subtitles::second_line(&bench.project, bench.dir, &import.text)?;
                ops::apply_all(&mut bench.project, &changes)?;
                Ok(Made::new(format!(
                    "Added {count} lines under the captions."
                )))
            });
        }
    }

    /// Writes the request for a translation into the prompt box. The agent does the rest, once
    /// the person has read and sent it.
    pub(super) fn translate_dialog(&mut self, ctx: &egui::Context) {
        let Some(translate) = &mut self.browse.captions.translate else {
            return;
        };
        let mut ask = false;
        let dialog = kit::dialog(ctx, "Translate captions", 360.0, |ui| {
            let all: Vec<_> = LANGUAGES.into_iter().enumerate().collect();
            kit::choice_row(ui, "Into", &mut translate.into, &all);
            kit::row(ui, "Show", |ui| {
                let all = [(true, "Second line"), (false, "Instead")];
                kit::segments(ui, &mut translate.under, &all);
            });
            ui.add_space(4.0);
            let words = "Your AI agent translates. You can read the request first.";
            ui.add(egui::Label::new(egui::RichText::new(words).color(theme::TEXT_MUTED)).wrap());
            kit::buttons(ui, |ui| {
                ask = ui.add(kit::filled("Write request")).clicked();
                ui.button("Cancel").clicked()
            })
        });
        let words = request(LANGUAGES[translate.into], translate.under);
        if !ask && !dialog.inner && !dialog.close {
            return;
        }
        self.browse.captions.translate = None;
        if !ask {
            return;
        }
        if self.services.prompt.trim().is_empty() {
            self.services.prompt = words;
        } else {
            let said = "Send or clear what is in the prompt box first.";
            self.post_status(StatusKind::Warning, said);
        }
        self.open_ask(ctx);
    }
}
