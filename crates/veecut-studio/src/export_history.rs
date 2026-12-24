//! Earlier exports: this project's videos in outbox, also those an agent made. Looking at them changes
//! neither the current export nor what was found about it.
use super::{
    Document, Duration, Job, Path, PathBuf, Result, SystemTime, Workspace, egui, export, filename,
    paint_texture, short_duration, theme, welcome,
};
use crate::{
    icons::Icon,
    kit::{self, Tone},
};
use veecut_engine::{media, workspace::ExportName};

/// The longest side of the picture of the chosen video.
const PICTURE: u32 = 640;

#[derive(Clone)]
struct Video {
    /// "Version 3, 4:5".
    title: String,
    path: PathBuf,
    bytes: u64,
    modified: Option<SystemTime>,
}

impl Video {
    fn checked_path(&self) -> Result<&Path> {
        if let Ok(metadata) = self.path.symlink_metadata()
            && metadata.is_file()
            && metadata.len() == self.bytes
            && metadata.modified().ok() == self.modified
        {
            return Ok(&self.path);
        }
        anyhow::bail!("This file changed or moved. Refresh the list first.")
    }

    fn when(&self) -> String {
        let since = self.modified.and_then(|at| at.elapsed().ok());
        since.map_or_else(String::new, welcome::ago)
    }
}

/// What a file is called in the list, from its name.
fn title(name: ExportName, path: &Path) -> String {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let stem = stem.strip_suffix("-section").unwrap_or(&stem);
    let title = match name {
        ExportName::Draft(n) => format!("Version {n}"),
        ExportName::Section(n) => format!("Part {n}"),
        ExportName::Final => "Final".into(),
        // It has a name of its own.
        ExportName::Named(_) => return stem.to_owned(),
    };
    match stem.rsplit_once('-') {
        Some((_, shape @ ("9x16" | "16x9" | "4x5" | "1x1"))) => {
            format!("{title}, {}", shape.replace('x', ":"))
        }
        _ => title,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
    Versions,
    Sections,
    Finals,
}

#[derive(Default)]
struct Files {
    numbered: Vec<Video>,
    sections: Vec<Video>,
    finals: Vec<Video>,
}

impl Files {
    fn rows(&self, group: Group) -> &[Video] {
        match group {
            Group::Versions => &self.numbered,
            Group::Sections => &self.sections,
            Group::Finals => &self.finals,
        }
    }

    /// The groups with something in them, with their words.
    fn groups(&self) -> Vec<(Group, String)> {
        let groups = [
            (Group::Versions, "Versions"),
            (Group::Sections, "Parts"),
            (Group::Finals, "Finals"),
        ];
        let some = groups
            .into_iter()
            .filter(|(group, _)| !self.rows(*group).is_empty());
        some.map(|(group, word)| (group, format!("{word} {}", self.rows(group).len())))
            .collect()
    }

    fn read(ws: &Workspace, slug: &str) -> Result<Self> {
        let mut files = Self::default();
        for (name, path) in ws.project_exports(slug)? {
            let metadata = match path.symlink_metadata() {
                Ok(metadata) if metadata.is_file() => metadata,
                Ok(_) => continue,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error.into()),
            };
            let video = Video {
                title: title(name, &path),
                path,
                bytes: metadata.len(),
                modified: metadata.modified().ok(),
            };
            match name {
                ExportName::Draft(_) | ExportName::Named(_) => files.numbered.push(video),
                ExportName::Section(_) => files.sections.push(video),
                ExportName::Final => files.finals.push(video),
            }
        }
        files.numbered.reverse();
        // Those an agent made and those with a name of their own, by when they were made.
        files
            .numbered
            .sort_by_key(|video| std::cmp::Reverse(video.modified));
        files.sections.reverse();
        Ok(files)
    }
}

/// What is in the chosen file: its facts and a picture a third into it.
type Inside = (media::MediaInfo, Option<egui::ColorImage>);

/// At most one probe at a time. A selection change retires its answer, not the
/// running worker: holding an arrow key must not start a process for each row.
#[derive(Default)]
struct Inspection {
    after: f64,
    job: Option<Job<Inside>>,
    stale: bool,
    picture: Option<egui::TextureHandle>,
}

impl Inspection {
    fn select(&mut self, now: f64) {
        self.after = now + 0.18;
        self.stale = true;
        self.picture = None;
    }

    fn result(&self) -> Option<Result<&media::MediaInfo, &String>> {
        if self.stale {
            return None;
        }
        let result = self.job.as_ref()?.result.as_ref()?;
        Some(result.as_ref().map(|(info, _)| info))
    }

    fn update(&mut self, video: &Video, now: f64) {
        if let Some(job) = &mut self.job
            && job.result.is_none()
        {
            job.poll();
            if job.result.is_none() {
                return;
            }
        }
        if self.stale && now >= self.after {
            let video = video.clone();
            self.stale = false;
            self.job = Some(Job::spawn(move |_| {
                let info = media::probe_export(video.checked_path()?)?;
                let frame = media::frame_rgba(&video.path, info.duration / 3.0, PICTURE).ok();
                video.checked_path()?;
                let picture = frame.map(|frame| {
                    let size = [frame.width() as usize, frame.height() as usize];
                    egui::ColorImage::from_rgba_unmultiplied(size, &frame)
                });
                Ok((info, picture))
            }));
        }
    }

    fn picture(&mut self, ctx: &egui::Context) -> Option<&egui::TextureHandle> {
        if !self.stale
            && let Some(Ok((_, picture))) = self.job.as_mut().and_then(|job| job.result.as_mut())
            && let Some(picture) = picture.take()
        {
            let linear = egui::TextureOptions::LINEAR;
            self.picture = Some(ctx.load_texture("earlier export", picture, linear));
        }
        self.picture.as_ref()
    }
}

/// Allow a frame of rounding or ordinary AAC padding. Matching length alone
/// doesn't mean the file is a render of the current edit.
fn length_difference(duration: f64, fps: f64, timeline: f64) -> Option<&'static str> {
    let tolerance = if fps > 0.0 {
        (1.0 / fps).max(0.05)
    } else {
        0.05
    };
    if timeline <= 0.0 || (duration - timeline).abs() <= tolerance {
        None
    } else if duration < timeline {
        Some("Shorter than the edit is now")
    } else {
        Some("Longer than the edit is now")
    }
}

pub(super) struct History {
    job: Job<Files>,
    inspection: Inspection,
    timeline: Option<(u64, f64)>,
    group: Group,
    selected: usize,
    /// The list was read again, or another part of it chosen: it goes back to the chosen row.
    moved: bool,
    copied: bool,
    problem: Option<String>,
}

impl History {
    pub(super) fn new(ws: &Workspace, dir: &Path) -> Self {
        let ws = ws.clone();
        let slug = dir.file_name().unwrap_or_default().to_owned();
        let job = Job::spawn(move |_| {
            let slug = slug
                .to_str()
                .ok_or_else(|| anyhow::anyhow!("The project folder name isn't valid text."))?;
            Files::read(&ws, slug)
        });
        Self {
            job,
            inspection: Inspection::default(),
            timeline: None,
            group: Group::Versions,
            selected: 0,
            moved: true,
            copied: false,
            problem: None,
        }
    }

    pub(super) fn ready(&self) -> bool {
        match &self.job.result {
            None => false,
            Some(Err(_)) => true,
            Some(Ok(files)) => files.groups().is_empty() || self.inspection.result().is_some(),
        }
    }

    /// Return to the existing export form, never to a new copy of it.
    pub(super) fn show(&mut self, ctx: &egui::Context, ws: &Workspace, doc: &Document) -> bool {
        if self
            .timeline
            .is_none_or(|(revision, _)| revision != doc.revision)
        {
            self.timeline = Some((doc.revision, doc.project.duration()));
        }
        if self.job.result.is_none() {
            self.job.poll();
            if let Some(Ok(files)) = &self.job.result
                && files.rows(self.group).is_empty()
                && let Some((group, _)) = files.groups().first()
            {
                self.group = *group;
            }
        }
        let height = (ctx.content_rect().height() - 180.0).clamp(180.0, 400.0);
        let (mut refresh, mut back) = (false, false);
        let dialog = kit::dialog(ctx, "Earlier exports", 700.0, |ui| {
            match &self.job.result {
                None => {
                    ui.vertical_centered(theme::busy);
                    ctx.request_repaint_after(Duration::from_millis(30));
                }
                Some(Err(error)) => kit::finding(ui, Tone::Bad, error, |_| {}),
                Some(Ok(files)) if files.groups().is_empty() => {
                    let words = "Nothing exported from this project yet";
                    kit::empty(ui, Icon::FILM_STRIP, words, None);
                }
                Some(Ok(_)) => {
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 18.0;
                        let left = (ui.available_width() * 0.44).min(300.0);
                        let down = egui::Layout::top_down(egui::Align::Min);
                        ui.allocate_ui_with_layout(egui::vec2(left, height), down, |ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            self.list(ui, height);
                        });
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            self.chosen(ui, height);
                        });
                    });
                }
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let again = kit::icon_button(Icon::ARROWS_CLOCKWISE, "Refresh");
                refresh = ui.add_enabled(self.job.result.is_some(), again).clicked();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    back = ui.button("Back").clicked();
                });
            });
        });
        if refresh {
            let mut next = Self::new(ws, doc.dir());
            next.group = self.group;
            // A scan can finish before the old probe. Never display its result or
            // start another one until it is done.
            if self
                .inspection
                .job
                .as_ref()
                .is_some_and(|job| job.result.is_none())
            {
                next.inspection.job = self.inspection.job.take();
                next.inspection.stale = true;
            }
            *self = next;
        }
        back || dialog.close
    }

    /// The files, newest version first. Only the rows in sight are laid out.
    fn list(&mut self, ui: &mut egui::Ui, height: f32) {
        let Some(Ok(files)) = &self.job.result else {
            return;
        };
        let groups = files.groups();
        let mut room = height;
        if groups.len() > 1 {
            let words: Vec<_> = groups
                .iter()
                .map(|(group, word)| (*group, word.as_str()))
                .collect();
            if kit::segments(ui, &mut self.group, &words) {
                self.selected = 0;
                self.moved = true;
            }
            room -= 40.0;
        }
        let rows = files.rows(self.group);
        let before = self.selected;
        let last = rows.len().saturating_sub(1);
        ui.input_mut(|input| {
            for (key, to) in [
                (egui::Key::Home, 0),
                (egui::Key::End, last),
                (egui::Key::ArrowUp, before.saturating_sub(1)),
                (egui::Key::ArrowDown, (before + 1).min(last)),
            ] {
                if input.consume_key(egui::Modifiers::NONE, key) {
                    self.selected = to;
                }
            }
        });
        const ROW: f32 = 32.0;
        let stride = ROW + ui.spacing().item_spacing.y;
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("versions")
            .auto_shrink([false, true])
            .max_height(room)
            .min_scrolled_height(room);
        if self.moved || before != self.selected {
            let middle = self.selected as f32 * stride - (room - ROW) / 2.0;
            scroll = scroll.vertical_scroll_offset(middle.max(0.0));
        }
        scroll.show_rows(ui, ROW, rows.len(), |ui, range| {
            for index in range {
                let video = &rows[index];
                let when = egui::RichText::new(video.when())
                    .small()
                    .color(theme::TEXT_MUTED);
                let row = egui::Button::selectable(index == self.selected, video.title.as_str())
                    .right_text(when)
                    .truncate()
                    .min_size(egui::vec2(ui.available_width(), ROW));
                let row = ui.add(row);
                row.widget_info(|| {
                    let on = index == self.selected;
                    egui::WidgetInfo::selected(egui::Role::Button, true, on, &video.title)
                });
                if row.clicked() {
                    self.selected = index;
                }
            }
        });
        if self.moved || before != self.selected {
            self.moved = false;
            self.problem = None;
            self.copied = false;
            self.inspection.select(ui.input(|input| input.time));
        }
    }

    /// The chosen video: a picture, its facts and what to do with it.
    fn chosen(&mut self, ui: &mut egui::Ui, height: f32) {
        let Some(Ok(files)) = &self.job.result else {
            return;
        };
        let Some(video) = files.rows(self.group).get(self.selected) else {
            return;
        };
        self.inspection.update(video, ui.input(|input| input.time));
        let size = egui::vec2(ui.available_width(), (height - 110.0).max(90.0));
        let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        ui.painter()
            .rect_filled(rect, theme::CARD_RADIUS, theme::BG_APP);
        if let Some(picture) = self.inspection.picture(ui.ctx()) {
            paint_texture(ui, rect, picture);
        }
        let mut facts = export::size_text(video.bytes);
        let mut change = None;
        match self.inspection.result() {
            Some(Ok(info)) => {
                let length = short_duration(info.duration);
                facts = format!("{length}, {} x {}, {facts}", info.width, info.height);
                if !info.has_audio {
                    facts += ", no sound";
                }
                if self.group != Group::Sections
                    && let Some((_, timeline)) = self.timeline
                {
                    change = length_difference(info.duration, info.fps, timeline);
                }
            }
            Some(Err(error)) => {
                ui.put(rect.shrink(12.0), egui::Label::new(error).wrap());
            }
            None => {
                ui.put(rect, theme::busy);
                ui.ctx().request_repaint_after(Duration::from_millis(40));
            }
        }
        kit::two_lines(ui, &filename(&video.path), &facts, theme::TEXT_MUTED);
        ui.horizontal_wrapped(|ui| {
            let action = if ui
                .add(kit::filled((Icon::PLAY.filled(true), "Play")))
                .clicked()
            {
                Some(video.checked_path().and_then(|path| Ok(open::that(path)?)))
            } else if ui.button((Icon::FOLDER_OPEN, "Show in folder")).clicked() {
                Some(video.checked_path().and_then(export::reveal))
            } else {
                let copy = if self.copied {
                    kit::icon_button(Icon::CHECK.tint(theme::OK), "Copied")
                } else {
                    kit::icon_button(Icon::COPY, "Copy")
                };
                let copy = ui.add(copy).clicked();
                let done = copy.then(|| video.checked_path().and_then(export::copy_file));
                self.copied |= matches!(done, Some(Ok(())));
                done
            };
            if let Some(result) = action {
                self.problem = result.err().map(|e| format!("{e:#}"));
            }
        });
        if let Some(problem) = &self.problem {
            kit::finding(ui, Tone::Warn, problem, |_| {});
        } else if let Some(change) = change {
            kit::finding(ui, Tone::Plain, change, |_| {});
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Stage, key};
    use egui::{Key, Modifiers};
    use std::fs;

    #[test]
    fn length_warnings_allow_frame_rounding_and_audio_padding() {
        let short = Some("Shorter than the edit is now");
        let long = Some("Longer than the edit is now");
        assert_eq!(length_difference(17.632, 30.0, 17.6), None);
        assert_eq!(length_difference(2.09, 10.0, 2.0), None);
        assert_eq!(length_difference(1.0, 30.0, 17.6), short);
        assert_eq!(length_difference(18.0, 30.0, 17.6), long);
        assert_eq!(length_difference(2.0, 0.0, 1.0), long);
        assert_eq!(length_difference(2.0, 0.0, 0.0), None);
    }

    #[test]
    fn navigation_retires_late_answers_and_waits_for_a_stable_selection() {
        let tmp = tempfile::tempdir().unwrap();
        let video = Video {
            title: "Version 1".into(),
            path: tmp.path().join("gone.mp4"),
            bytes: 0,
            modified: None,
        };
        let mut details = Inspection::default();
        for i in 0..30 {
            let now = i as f64 * 0.04;
            details.select(now);
            details.update(&video, now + 0.03);
            assert!(details.job.is_none());
        }
        let (tx, rx) = std::sync::mpsc::channel();
        details.job = Some(Job::spawn(move |_| {
            rx.recv().unwrap();
            anyhow::bail!("earlier file")
        }));
        details.select(3.0);
        details.update(&video, 4.0);
        assert!(details.result().is_none());
        tx.send(()).unwrap();
        let started = std::time::Instant::now();
        while details.result().is_none() {
            details.update(&video, 4.1);
            assert!(started.elapsed() < Duration::from_secs(5));
            std::thread::yield_now();
        }
        assert!(
            details
                .result()
                .unwrap()
                .unwrap_err()
                .contains("changed or moved")
        );
    }

    #[test]
    fn versions_belong_to_one_project_and_must_still_match_before_opening() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(tmp.path()).unwrap();
        let out = ws.outbox();
        for name in [
            "demo-v2.mp4",
            "demo-v11-4x5.mp4",
            "demo-v12-1x1-section.mp4",
            "demo-final.mp4",
            "demo-2-v5.mp4",
            "demo-notes.txt",
        ] {
            fs::write(out.join(name), b"test").unwrap();
        }
        let files = Files::read(&ws, "demo").unwrap();
        let titles = |rows: &[Video]| -> Vec<String> {
            rows.iter().map(|video| video.title.clone()).collect()
        };
        assert_eq!(titles(&files.numbered), ["Version 11, 4:5", "Version 2"]);
        assert_eq!(titles(&files.sections), ["Part 12, 1:1"]);
        assert_eq!(titles(&files.finals), ["Final"]);
        let latest = &files.numbered[0];
        assert_eq!(latest.checked_path().unwrap(), out.join("demo-v11-4x5.mp4"));
        fs::rename(&latest.path, out.join("moved.mp4")).unwrap();
        assert!(latest.checked_path().is_err());
        fs::write(&latest.path, b"replacement").unwrap();
        assert!(latest.checked_path().is_err());
        #[cfg(unix)]
        {
            fs::rename(&latest.path, out.join("replacement.mp4")).unwrap();
            std::os::unix::fs::symlink(out.join("moved.mp4"), &latest.path).unwrap();
            assert!(latest.checked_path().is_err());
            assert_eq!(Files::read(&ws, "demo").unwrap().numbered.len(), 1);
        }
    }

    #[test]
    fn refresh_finds_agent_exports_and_the_keyboard_walks_a_long_list() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(tmp.path()).unwrap();
        let dir = ws.projects().join("episode");
        let doc = Document {
            project: veecut_engine::project::Project::new(
                "Episode",
                Default::default(),
                veecut_engine::project::Canvas::vertical(),
            ),
            path: dir.join(veecut_engine::project::PROJECT_FILE),
            modified: None,
            base: [0; 32],
            locked: None,
            dirty: None,
            revision: 0,
            undo: Vec::new(),
            redo: Vec::new(),
        };
        // The smallest window at Large text.
        let mut stage = Stage::new([738.0, 492.0]);
        let mut history = History::new(&ws, &dir);
        let settle = |stage: &mut Stage, h: &mut History| {
            let start = std::time::Instant::now();
            let mut left = 4;
            while left > 0 {
                stage.frame(vec![], |ui| assert!(!h.show(ui.ctx(), &ws, &doc)));
                left -= usize::from(h.job.result.is_some());
                assert!(start.elapsed() < Duration::from_secs(10));
            }
        };
        settle(&mut stage, &mut history);
        stage.part("Nothing exported from this project yet");
        let video = |n: usize| ws.outbox().join(format!("episode-v{n}.mp4"));
        for n in 1..=256 {
            fs::write(video(n), b"x").unwrap();
        }
        let section = ws.outbox().join("episode-v258-1x1-section.mp4");
        fs::write(&section, b"test").unwrap();
        fs::write(ws.outbox().join("episode-v257-section.mp4"), b"test").unwrap();
        fs::write(ws.outbox().join("episode-final.mp4"), b"final").unwrap();
        let click = |stage: &mut Stage, h: &mut History, name: &str| {
            stage.click(name, |ui| {
                h.show(ui.ctx(), &ws, &doc);
            });
        };
        click(&mut stage, &mut history, "Refresh");
        settle(&mut stage, &mut history);
        let rows = stage
            .parts
            .iter()
            .filter(|part| part.name.starts_with("Version "));
        let rows = rows.count();
        assert!(
            (1..20).contains(&rows),
            "only the rows in sight, not {rows}"
        );
        let chosen = |h: &History| {
            let Some(Ok(files)) = &h.job.result else {
                panic!("no list")
            };
            files.rows(h.group)[h.selected].path.clone()
        };
        assert_eq!(chosen(&history), video(256));
        for (press, expected) in [
            (Key::ArrowDown, 255),
            (Key::End, 1),
            (Key::ArrowUp, 2),
            (Key::Home, 256),
        ] {
            stage.frame(vec![key(press, Modifiers::NONE)], |ui| {
                history.show(ui.ctx(), &ws, &doc);
            });
            settle(&mut stage, &mut history);
            assert_eq!(chosen(&history), video(expected));
            stage.part(&format!("Version {expected}"));
        }
        click(&mut stage, &mut history, "Parts 2");
        assert_eq!(chosen(&history), section);
        click(&mut stage, &mut history, "Refresh");
        settle(&mut stage, &mut history);
        assert_eq!(chosen(&history), section, "a refresh stays in the group");
        click(&mut stage, &mut history, "Finals 1");
        assert!(chosen(&history).ends_with("episode-final.mp4"));
    }
}
