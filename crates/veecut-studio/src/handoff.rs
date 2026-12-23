//! "For Resolve or Final Cut", in the Export dialog.

use super::*;
use veecut_engine::handoff;

impl Studio {
    /// Asks where to put the files another editor imports, and writes them there.
    pub(super) fn hand_off(&mut self) {
        let Some(doc) = &self.document else {
            return;
        };
        let name = doc.dir().file_name().unwrap_or_default().to_string_lossy();
        let Some(out) = rfd::FileDialog::new()
            .set_title("Save for another editor")
            .set_directory(self.workspace.outbox())
            .set_file_name(format!("{name}.fcpxml"))
            .add_filter("Final Cut Pro XML", &["fcpxml"])
            .save_file()
        else {
            return;
        };
        self.save_hand_off(&out);
    }

    pub(super) fn save_hand_off(&mut self, out: &Path) {
        let Some(doc) = &self.document else {
            return;
        };
        self.export.problem = None;
        match handoff::save(&doc.project, doc.dir(), out) {
            Ok(saved) => {
                let name = |path: &Path| {
                    let name = path.file_name().unwrap_or(path.as_os_str());
                    name.to_string_lossy().into_owned()
                };
                let mut text = format!(
                    "Saved {}. Import it in DaVinci Resolve or Final Cut Pro.",
                    name(&saved.fcpxml)
                );
                if let Some(srt) = &saved.srt {
                    text += &format!(" Your captions are in {}.", name(srt));
                }
                if !saved.left_out.is_empty() {
                    text += &format!(" These stay in VeeCut: {}.", saved.left_out.join(", "));
                }
                self.export.handed_off = Some((saved.fcpxml, text));
            }
            Err(error) => {
                self.export.handed_off = None;
                self.export.problem = Some(format!("Could not save it: {error:#}"));
            }
        }
    }

    pub(super) fn handed_off_ui(&mut self, ui: &mut egui::Ui) {
        let Some((path, text)) = &self.export.handed_off else {
            return;
        };
        ui.separator();
        ui.label(text);
        if ui.button("Show the files").clicked()
            && let Err(error) = export::reveal(path)
        {
            self.export.problem = Some(format!("Could not show the files: {error:#}"));
        }
    }
}
