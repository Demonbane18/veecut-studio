//! Messages, each one sentence with what can be done about it. They stand in the free middle of
//! the tool row, where they cover nothing, the newest one alone. In a narrow window that is under
//! the tools, over the times. What went well leaves by itself; an error, missing files and an edit
//! that could not be saved stay until they are dealt with or closed.
use std::collections::VecDeque;

use veecut_engine::actions::NothingToDo;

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

/// The button beside a status.
#[derive(Clone, PartialEq)]
enum Offer {
    /// Opens Export on the finished file again.
    Show,
    /// Unlocks this track.
    Unlock(String),
}

struct Status {
    message: String,
    kind: StatusKind,
    at: Instant,
    offers: Option<Offer>,
}

impl Status {
    fn active(&self, now: Instant) -> bool {
        now.duration_since(self.at) < SHOWN
    }
}

/// Something that did not work, as a person reads it and as it was said.
struct Trouble {
    says: String,
    all: String,
    at: Instant,
}

#[derive(Default)]
pub(super) struct Notices {
    status: Option<Status>,
    errors: VecDeque<Trouble>,
    /// What the tools leave free of their row, in this frame.
    pub(super) gap: Option<egui::Rect>,
}

/// The least the middle of the tool row needs for a message.
const LEAST: f32 = 380.0;

/// Which message stands alone in the tool row.
#[derive(Clone, Copy, PartialEq)]
enum Line {
    Status,
    Error,
    Waiting,
}

/// `message` without what is for programmers: the engine says which op it was and where in the
/// file, and it calls things by their ids. What comes before that stays.
pub(super) fn plain(message: &str) -> String {
    const CODE: [&str; 17] = [
        "at /",
        "path \"/",
        "would leave the project invalid",
        "patch field",
        "overlay track",
        "main-track",
        "text-track",
        "src_in",
        "invalid type",
        "missing field",
        "unknown field",
        "unknown variant",
        " column ",
        "exit status",
        "ffmpeg failed",
        "ffprobe failed",
        "panicked",
    ];
    const IDS: [&str; 10] = [
        "clip", "text", "cap", "effect", "sticker", "shape", "asset", "overlay", "adjust", "look",
    ];
    let numbered = |word: &str, before: &str| {
        let rest = word.strip_prefix(before).and_then(|w| w.strip_prefix('-'));
        rest.is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    };
    let code = |part: &str| {
        // "op 1 (patch)", "add_item", "text-1"
        let op = part.strip_prefix("op ").unwrap_or_default();
        op.starts_with(|c: char| c.is_ascii_digit())
            || CODE.iter().any(|sign| part.contains(sign))
            || part.split_whitespace().any(|word| {
                let word = word.trim_matches(|c: char| c != '_' && !c.is_alphanumeric());
                let op = || {
                    ["add_", "set_", "cut_"]
                        .iter()
                        .any(|op| word.starts_with(op))
                };
                // With a dot it is a file.
                !word.contains('.') && (op() || IDS.iter().any(|id| numbered(word, id)))
            })
    };
    let parts: Vec<&str> = message.split(": ").collect();
    let read = parts.iter().take_while(|part| !code(part)).count();
    if read == parts.len() {
        return message.to_owned();
    }
    if read == 0 {
        return "That did not work. Nothing changed.".into();
    }
    format!("{}.", parts[..read].join(": ").trim_end_matches('.'))
}

impl Notices {
    pub(super) fn clear_status(&mut self) {
        self.status = None;
    }

    fn error(&mut self, says: String, all: String) {
        if !self.errors.iter().any(|error| error.all == all) {
            let at = Instant::now();
            self.errors.push_back(Trouble { says, all, at });
        }
    }

    /// The oldest error still showing, as it was said.
    pub(super) fn first_error(&self) -> Option<&str> {
        self.errors.front().map(|error| error.all.as_str())
    }

    /// The newest one. What only waits for an answer comes last.
    fn newest(&self) -> Line {
        match (&self.status, self.errors.back()) {
            (Some(status), Some(error)) if status.at < error.at => Line::Error,
            (Some(_), _) => Line::Status,
            (None, Some(_)) => Line::Error,
            (None, None) => Line::Waiting,
        }
    }
}

enum Act {
    ShowExport,
    Unlock(String),
    LookIn,
    Choose(String),
    BringBack,
    LeaveOut,
}

impl Studio {
    pub(super) fn notice(&mut self, message: impl Into<String>) {
        let message = message.into();
        self.notices.error(plain(&message), message);
    }

    /// Says `says` about something the engine refused. Copy has what it said itself.
    pub(super) fn notice_as(&mut self, says: impl Into<String>, error: &anyhow::Error) {
        self.notices.error(says.into(), format!("{error:#}"));
    }

    /// Says why something was not done. That it is like that already is no error.
    pub(super) fn refused(&mut self, error: &anyhow::Error) {
        if error.is::<NothingToDo>() {
            self.post_status(StatusKind::Status, error.to_string());
        } else {
            self.notice(format!("{error:#}"));
        }
    }

    pub(super) fn post_status(&mut self, kind: StatusKind, message: impl Into<String>) {
        self.notices.status = Some(Status {
            message: plain(&message.into()),
            kind,
            at: Instant::now(),
            offers: None,
        });
    }

    /// Takes back what was said last: it stands where somebody looks already.
    pub(super) fn hush(&mut self) {
        self.notices.status = None;
    }

    /// Says that the track `id` is locked, with the way to unlock it.
    pub(super) fn post_locked(&mut self, name: &str, id: String) {
        self.post_status(StatusKind::Warning, format!("{name} is locked."));
        if let Some(status) = &mut self.notices.status {
            status.offers = Some(Offer::Unlock(id));
        }
    }

    /// Show opens the receipt again, including the range of a section test.
    pub(super) fn post_exported(&mut self) {
        self.post_status(StatusKind::Success, self.export.said());
        if let Some(status) = &mut self.notices.status {
            status.offers = Some(Offer::Show);
        }
    }

    pub(super) fn toasts(&mut self, ctx: &egui::Context) {
        self.find_missing(ctx);
        let window = ctx.content_rect();
        // Under a window the tools are out of reach.
        let covered =
            self.in_dialog() || self.comparison.is_some() || self.caption_review.is_some();
        let gap = self.notices.gap.take();
        let gap = gap.filter(|_| !covered && self.document.is_some());
        let (pivot, place, width) = match gap {
            Some(gap) if gap.width() >= LEAST => {
                // As tall as the row with one line. More of them go on over the times.
                let top = egui::pos2(gap.center().x, gap.top());
                (egui::Align2::CENTER_TOP, top, gap.width())
            }
            Some(gap) => {
                let top = gap.right_bottom() + egui::vec2(0.0, 2.0);
                let width = (gap.right() - window.left() - 24.0).min(460.0);
                (egui::Align2::RIGHT_TOP, top, width)
            }
            None => {
                let corner = match self.drops.picture {
                    Some(player) if self.expanded_preview => {
                        player.left_bottom() + egui::vec2(8.0, -preview::CONTROLS - 8.0)
                    }
                    _ => window.left_bottom() + egui::vec2(12.0, -12.0),
                };
                (egui::Align2::LEFT_BOTTOM, corner, 460.0)
            }
        };
        self.notices
            .status
            .take_if(|status| !status.active(Instant::now()));
        let line = gap.map(|_| self.notices.newest());
        let shows = |wanted| line.is_none_or(|line| line == wanted);
        // The icon, the cross and what else stands beside the words.
        let room = (width - 110.0).max(150.0);
        let mut act = None;
        let area = egui::Area::new(egui::Id::unique("toasts"))
            .kind(egui::UiKind::Popup)
            .order(egui::Order::Tooltip)
            .pivot(pivot)
            .fixed_pos(place)
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                // What waits to be dealt with waits for the window over the editor too.
                if !self.in_dialog() && shows(Line::Waiting) {
                    act = self.edit_toast(ui, room - 70.0);
                    if act.is_none() && (line.is_none() || self.unsaved.is_none()) {
                        act = self.missing_toast(ui, width - 340.0);
                    }
                }
                if shows(Line::Error) {
                    self.error_toast(ui, room);
                }
                if let Some(work) = self.work_line().filter(|_| self.document.is_none()) {
                    kit::toast(ui, Tone::Plain, &work, room, |ui| {
                        theme::busy(ui);
                    });
                }
                if shows(Line::Status)
                    && let Some(status) = self.notices.status.take()
                {
                    let tone = match status.kind {
                        StatusKind::Status => Tone::Plain,
                        StatusKind::Success => Tone::Good,
                        StatusKind::Warning => Tone::Warn,
                    };
                    let offer = status.offers.as_ref();
                    let offer = offer.filter(|_| self.document.is_some());
                    let close = kit::toast(ui, tone, &status.message, room, |ui| match offer {
                        Some(Offer::Show) => {
                            if ui.add(kit::quiet((Icon::EYE, "Show"))).clicked() {
                                act = Some(Act::ShowExport);
                            }
                        }
                        Some(Offer::Unlock(id)) => {
                            let icon = Icon::LOCK_SIMPLE_OPEN;
                            if ui.add(kit::quiet((icon, "Unlock"))).clicked() {
                                act = Some(Act::Unlock(id.clone()));
                            }
                        }
                        None => {}
                    });
                    if !close {
                        self.notices.status = Some(status);
                    }
                }
            });
        // It is placed by the size it had, so another message is drawn again in this frame.
        let (key, size) = (egui::Id::unique("toasts size"), area.response.rect.size());
        if ctx.data(|data| data.get_temp::<egui::Vec2>(key)) != Some(size) {
            ctx.data_mut(|data| data.insert_temp(key, size));
            ctx.request_discard("another message has another size");
        }
        // Someone reading a message keeps it.
        if area.response.contains_pointer()
            && let Some(status) = &mut self.notices.status
        {
            status.at = Instant::now();
        }
        match act {
            Some(Act::ShowExport) => self.show_exported(),
            Some(Act::Unlock(id)) => {
                self.notices.status = None;
                self.unlock(&id);
            }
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
        let Some(error) = self.notices.errors.front() else {
            return;
        };
        let more = self.notices.errors.len() - 1;
        let close = kit::toast(ui, Tone::Bad, &error.says, room, |ui| {
            if ui.add(kit::icon_button(Icon::COPY, "Copy")).clicked() {
                ui.ctx().copy_text(error.all.clone());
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
        let room = room.max(150.0);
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

#[cfg(all(test, unix))]
mod on_screen {
    use super::super::tests::Rig;
    use super::*;
    use crate::{services::isolated, testing::find};

    #[test]
    fn messages_stand_clear_of_the_picture_and_the_newest_one_shows() {
        let name = "messages_stand_clear_of_the_picture_and_the_newest_one_shows";
        if !isolated(module_path!(), name) {
            return;
        }
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        let ws = Workspace::init(&home.join("videos")).unwrap();
        let (dir, _) = ws
            .create_project("Messages", VideoKind::default(), Canvas::landscape())
            .unwrap();
        let mut rig = Rig::on(dir.join(PROJECT_FILE));
        let long = "Could not add the song: this file has no sound in it, or it is one that VeeCut cannot read.";
        let steady = NothingToDo("This shot is steady already.".into());
        for size in [[1440.0, 900.0], [1280.0, 800.0], [960.0, 640.0]] {
            rig.size = size.into();
            rig.studio.notice(long);
            for _ in 0..3 {
                rig.frame(vec![]);
            }
            let window = egui::Rect::from_min_size(egui::Pos2::ZERO, rig.size);
            let clear = |rig: &Rig, words: &str| {
                let at = find(&rig.parts, words).unwrap_or_else(|| panic!("no {words:?}"));
                let player = rig.studio.drops.picture.unwrap();
                assert!(!player.intersects(at.rect), "{at:?} on {player:?}");
                assert!(window.contains_rect(at.rect), "{at:?} at {size:?}");
                for tool in ["Undo", "Split", "Record your voice", "Send"] {
                    let tool = find(&rig.parts, tool).unwrap();
                    assert!(!tool.rect.intersects(at.rect), "{at:?} on {tool:?}");
                }
            };
            clear(&rig, long);
            // Good news is no error, and stands in for the older one while it shows.
            rig.studio.refused(&steady.clone().into());
            for _ in 0..3 {
                rig.frame(vec![]);
            }
            clear(&rig, &steady.0);
            assert!(!rig.sees(long));
            assert_eq!(rig.studio.notices.errors.len(), 1);
            rig.studio.notices.status = None;
            rig.frame(vec![]);
            clear(&rig, long);
            rig.studio.notices.errors.clear();
        }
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
                offers: None,
            }),
            ..Default::default()
        };
        for words in ["Could not save.", "Could not save.", "Could not export."] {
            notices.error(words.into(), words.into());
        }
        let status = notices.status.as_ref().unwrap();
        assert!(status.active(now + Duration::from_secs(5)));
        assert!(!status.active(now + Duration::from_secs(61)));
        assert_eq!(notices.first_error(), Some("Could not save."));
        notices.errors.pop_front();
        assert_eq!(notices.first_error(), Some("Could not export."));
    }

    #[test]
    fn nobody_reads_what_the_engine_says_to_programmers() {
        let raw = "op 1 (patch): patch would leave the project invalid: at /tracks/2/items/0: item text-1: text-track items can use motion only; put effects and blend on an overlay track";
        for (message, says) in [
            (raw.to_owned(), "That did not work. Nothing changed."),
            (format!("Could not add Neon: {raw}"), "Could not add Neon."),
            (
                "at 2x clip-3 would last until 9.000s and run into clip-4".into(),
                "That did not work. Nothing changed.",
            ),
            (
                "Could not read the sound of my_clip-1.mp4: ffmpeg failed: moov atom not found"
                    .into(),
                "Could not read the sound of my_clip-1.mp4.",
            ),
        ] {
            assert_eq!(plain(&message), says);
        }
        // What was written for a person stays as it is, names of files and all.
        for message in [
            "clip-1.mp4 is missing. Its clips show nothing.",
            "Could not save the project: No space left on device (os error 28)",
            "VeeCut needs ffmpeg 5.1 or newer: this one is 4.4.",
            "Split at 0:04.25.",
            "Claude Code is not signed in. Run `claude` once, then try again.",
            "Your unsaved edit is in /Users/jp/Movies/text-1.json",
        ] {
            assert_eq!(plain(message), message);
        }
    }
}
