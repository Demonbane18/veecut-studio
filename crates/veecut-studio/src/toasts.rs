//! Messages over the lower left of the picture, each one sentence with what can be done about
//! it. What went well leaves by itself; an error, missing files and an edit that could not be
//! saved stay until they are dealt with or closed.
use std::collections::VecDeque;

use super::*;
use crate::{icons::Icon, kit, kit::Tone};

/// How long a message that needs nothing stays.
const SHOWN: Duration = Duration::from_secs(6);

#[derive(Clone, Copy)]
pub(super) enum StatusKind {
    Status,
    Success,
    Warning,
}

struct Status {
    message: String,
    kind: StatusKind,
    at: Instant,
    /// "Video exported." offers Show, which opens Export on the finished file again.
    exported: bool,
}

impl Status {
    fn active(&self, now: Instant) -> bool {
        now.duration_since(self.at) < SHOWN
    }
}

#[derive(Default)]
pub(super) struct Notices {
    status: Option<Status>,
    errors: VecDeque<String>,
}

impl Notices {
    pub(super) fn clear_status(&mut self) {
        self.status = None;
    }

    fn error(&mut self, message: String) {
        if !self.errors.contains(&message) {
            self.errors.push_back(message);
        }
    }

    /// The oldest error still showing.
    pub(super) fn first_error(&self) -> Option<&str> {
        self.errors.front().map(String::as_str)
    }
}

enum Act {
    ShowExport,
    LookIn,
    Choose(String),
    BringBack,
    LeaveOut,
}

impl Studio {
    pub(super) fn notice(&mut self, message: impl Into<String>) {
        self.notices.error(message.into());
    }

    pub(super) fn post_status(&mut self, kind: StatusKind, message: impl Into<String>) {
        self.notices.status = Some(Status {
            message: message.into(),
            kind,
            at: Instant::now(),
            exported: false,
        });
    }

    /// Show opens the receipt again, including the range of a section test.
    pub(super) fn post_exported(&mut self) {
        self.post_status(StatusKind::Success, self.export.said());
        if let Some(status) = &mut self.notices.status {
            status.exported = true;
        }
    }

    pub(super) fn toasts(&mut self, ctx: &egui::Context) {
        self.find_missing(ctx);
        let window = ctx.content_rect();
        let corner = match self.drops.picture {
            Some(player) if self.document.is_some() => {
                let below = if self.expanded_preview {
                    preview::CONTROLS
                } else {
                    preview::CONTROLS + self.ask_height() + 8.0
                };
                player.left_bottom() + egui::vec2(8.0, -below - 8.0)
            }
            _ => window.left_bottom() + egui::vec2(12.0, -12.0),
        };
        // Room for the icon, the buttons and the cross beside the words.
        let room = (window.right() - corner.x - 230.0).clamp(150.0, 320.0);
        let mut act = None;
        let area = egui::Area::new(egui::Id::unique("toasts"))
            .kind(egui::UiKind::Popup)
            .order(egui::Order::Tooltip)
            .pivot(egui::Align2::LEFT_BOTTOM)
            .fixed_pos(corner)
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                // What waits to be dealt with waits for the window over the editor too.
                if !self.in_dialog() {
                    act = self.edit_toast(ui, room).or(self.missing_toast(ui, room));
                }
                self.error_toast(ui, room);
                if let Some(work) = self.work_line().filter(|_| self.document.is_none()) {
                    kit::toast(ui, Tone::Plain, &work, room, |ui| {
                        theme::busy(ui);
                    });
                }
                self.notices
                    .status
                    .take_if(|status| !status.active(Instant::now()));
                if let Some(status) = self.notices.status.take() {
                    let tone = match status.kind {
                        StatusKind::Status => Tone::Plain,
                        StatusKind::Success => Tone::Good,
                        StatusKind::Warning => Tone::Warn,
                    };
                    let show = status.exported && self.document.is_some();
                    let close = kit::toast(ui, tone, &status.message, room, |ui| {
                        if show && ui.add(kit::quiet((Icon::EYE, "Show"))).clicked() {
                            act = Some(Act::ShowExport);
                        }
                    });
                    if !close {
                        self.notices.status = Some(status);
                    }
                }
            });
        // Someone reading a message keeps it.
        if area.response.contains_pointer()
            && let Some(status) = &mut self.notices.status
        {
            status.at = Instant::now();
        }
        match act {
            Some(Act::ShowExport) => self.show_exported(),
            Some(Act::LookIn) => {
                if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                    self.relink_from(folder);
                }
            }
            Some(Act::Choose(id)) => {
                if let Some(file) = rfd::FileDialog::new().pick_file() {
                    self.relink_file(&id, &file);
                }
            }
            Some(Act::BringBack) => self.settle_unsaved(true),
            Some(Act::LeaveOut) => self.settle_unsaved(false),
            None => {}
        }
    }

    /// The oldest error, in full, with a way to copy it.
    fn error_toast(&mut self, ui: &mut egui::Ui, room: f32) {
        let Some(message) = self.notices.errors.front() else {
            return;
        };
        let more = self.notices.errors.len() - 1;
        let close = kit::toast(ui, Tone::Bad, message, room, |ui| {
            if ui.add(kit::icon_button(Icon::COPY, "Copy")).clicked() {
                ui.ctx().copy_text(message.clone());
            }
            if more > 0 {
                kit::badge(ui, &format!("+{more}"));
            }
        });
        if close {
            self.notices.errors.pop_front();
        }
    }

    fn edit_toast(&self, ui: &mut egui::Ui, room: f32) -> Option<Act> {
        self.unsaved.as_ref()?;
        let words = "An edit from last time could not be saved. VeeCut kept it.";
        let mut act = None;
        let close = kit::toast(ui, Tone::Warn, words, room, |ui| {
            if ui.add(kit::quiet("Bring it back")).clicked() {
                act = Some(Act::BringBack);
            }
        });
        act.or(close.then_some(Act::LeaveOut))
    }

    /// Names the media the open project cannot find.
    fn missing_toast(&self, ui: &mut egui::Ui, room: f32) -> Option<Act> {
        let missing = &self.missing.as_ref()?.1;
        let one = match missing.as_slice() {
            [] => return None,
            [(id, _)] => Some(id.clone()),
            _ => None,
        };
        let words = match missing.as_slice() {
            [(_, name)] => format!("{name} is missing. Its clips show nothing."),
            [(_, name), rest @ ..] => {
                let more = rest.len();
                format!("{name} and {more} more files are missing. Their clips show nothing.")
            }
            [] => String::new(),
        };
        let mut act = None;
        kit::lasting(ui, Tone::Warn, &words, room, |ui| {
            if ui
                .add(kit::quiet((Icon::FOLDER_OPEN, "Find in a folder")))
                .clicked()
            {
                act = Some(Act::LookIn);
            }
            if let Some(id) = one
                && ui
                    .add(kit::quiet((Icon::FILE, "Choose the file")))
                    .clicked()
            {
                act = Some(Act::Choose(id));
            }
        });
        act
    }

    /// Looks every two seconds which media is not where the project expects it.
    fn find_missing(&mut self, ctx: &egui::Context) {
        use veecut_engine::workspace::relink;
        let Some(doc) = &self.document else {
            return;
        };
        // ponytail: stats every asset each two seconds; fine for hundreds of assets.
        let tick = (ctx.input(|i| i.time) / 2.0) as u64;
        ctx.request_repaint_after(Duration::from_secs(2));
        let key = (doc.dir().to_path_buf(), doc.revision, tick);
        if self.missing.as_ref().map(|(k, _)| k) == Some(&key) {
            return;
        }
        let names = relink::missing(&doc.project, doc.dir())
            .into_iter()
            .map(|asset| (asset.id.clone(), filename(&asset.path)))
            .collect::<Vec<_>>();
        let restored = self
            .missing
            .as_ref()
            .is_some_and(|(_, before)| before.iter().any(|old| !names.contains(old)));
        self.missing = Some((key, names));
        // A file that came back: draw it and read its waveform again.
        if restored {
            self.invalidate_preview();
            self.queue_waveforms();
        }
    }

    /// Points asset `id` at `file`, as one undo step, or says why the file does not fit.
    fn relink_file(&mut self, id: &str, file: &std::path::Path) {
        let Some(doc) = &self.document else {
            return;
        };
        match self.workspace.relink_op(&doc.project, doc.dir(), id, file) {
            Ok(op) => {
                self.apply(vec![op]);
                self.wave_pending.remove(id);
                self.waveforms.remove(id);
                self.queue_waveforms();
                self.post_status(StatusKind::Success, "Found the file. Undo takes it back.");
            }
            Err(error) => self.notice(format!("{error:#}")),
        }
        self.missing = None;
    }

    /// Points every missing asset with exactly one usable match under `folder` at it, as one
    /// undo step, and names what is still missing.
    pub(super) fn relink_from(&mut self, folder: std::path::PathBuf) {
        let Some(doc) = &self.document else {
            return;
        };
        // ponytail: walks and probes on the UI thread after the click; a worker if big folders stall it.
        let found = self
            .workspace
            .find_missing(&doc.project, doc.dir(), &[folder]);
        let mut ops = Vec::new();
        let mut problems = Vec::new();
        let mut ids = Vec::new();
        for entry in found {
            match entry.found {
                Some(file) => {
                    match self
                        .workspace
                        .relink_op(&doc.project, doc.dir(), &entry.id, &file)
                    {
                        Ok(op) => {
                            ops.push(op);
                            ids.push(entry.id);
                        }
                        Err(error) => problems.push(format!("{error:#}")),
                    }
                }
                None => problems.extend(entry.problem),
            }
        }
        let relinked = ops.len();
        if relinked > 0 {
            self.apply(ops);
            // Their waveforms failed while the files were missing; read them again.
            for id in &ids {
                self.wave_pending.remove(id);
                self.waveforms.remove(id);
            }
            self.queue_waveforms();
            let noun = if relinked == 1 { "file" } else { "files" };
            self.post_status(
                StatusKind::Success,
                format!("Found {relinked} {noun}. Undo takes it back."),
            );
        }
        for problem in problems {
            self.notice(problem);
        }
        self.missing = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_wait_to_be_closed_even_after_other_messages_leave() {
        let now = Instant::now();
        let mut notices = Notices {
            status: Some(Status {
                message: "Saved".into(),
                kind: StatusKind::Success,
                at: now,
                exported: false,
            }),
            ..Default::default()
        };
        notices.error("Could not save.".into());
        notices.error("Could not save.".into());
        notices.error("Could not export.".into());
        let status = notices.status.as_ref().unwrap();
        assert!(status.active(now + Duration::from_secs(5)));
        assert!(!status.active(now + Duration::from_secs(61)));
        assert_eq!(
            notices.errors.pop_front().as_deref(),
            Some("Could not save.")
        );
        assert_eq!(notices.first_error(), Some("Could not export."));
    }
}
