//! Browse existing outbox files without changing the current export or claiming QA results.
use super::{
    Document, Duration, Job, Path, PathBuf, Result, SystemTime, Workspace, egui, export, theme,
};
use crate::timeline::fine_clock;
use veecut_engine::{media, workspace::ExportName};

#[derive(Clone)]
struct Video {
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
        anyhow::bail!("This file changed or moved. Refresh the list before using it.")
    }

    fn size(&self) -> String {
        if self.bytes >= 1_000_000 {
            format!("{:.1} MB", self.bytes as f64 / 1_000_000.0)
        } else {
            format!("{} KB", self.bytes.div_ceil(1000))
        }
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

    fn first_group(&self) -> Option<Group> {
        [Group::Versions, Group::Sections, Group::Finals]
            .into_iter()
            .find(|&group| !self.rows(group).is_empty())
    }

    fn read(ws: &Workspace, slug: &str) -> Result<Self> {
        let mut files = Self::default();
        for (version, path) in ws.project_exports(slug)? {
            let metadata = match path.symlink_metadata() {
                Ok(metadata) if metadata.is_file() => metadata,
                Ok(_) => continue,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error.into()),
            };
            let rows = match version {
                ExportName::Draft(_) => &mut files.numbered,
                ExportName::Section(_) => &mut files.sections,
                ExportName::Final => &mut files.finals,
            };
            rows.push(Video {
                path,
                bytes: metadata.len(),
                modified: metadata.modified().ok(),
            });
        }
        files.numbered.reverse();
        files.sections.reverse();
        Ok(files)
    }
}

/// At most one probe at a time. A selection change retires its answer, not the
/// running worker: holding an arrow key must not start a process for each row.
#[derive(Default)]
struct Inspection {
    after: f64,
    job: Option<Job<media::MediaInfo>>,
    stale: bool,
}

impl Inspection {
    fn select(&mut self, now: f64) {
        self.after = now + 0.18;
        self.stale = true;
    }

    fn result(&self) -> Option<&Result<media::MediaInfo, String>> {
        if self.stale {
            return None;
        }
        self.job.as_ref()?.result.as_ref()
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
                video.checked_path()?;
                Ok(info)
            }));
        }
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
        Some("Shorter")
    } else {
        Some("Longer")
    }
}

pub(super) struct History {
    job: Job<Files>,
    inspection: Inspection,
    timeline: Option<(u64, f64)>,
    group: Group,
    selected: usize,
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
            copied: false,
            problem: None,
        }
    }

    pub(super) fn ready(&self) -> bool {
        match &self.job.result {
            None => false,
            Some(Err(_)) => true,
            Some(Ok(files)) => files.first_group().is_none() || self.inspection.result().is_some(),
        }
    }

    /// Return to the existing export form, never to a new copy of it.
    pub(super) fn show(&mut self, ctx: &egui::Context, ws: &Workspace, doc: &Document) -> bool {
        let now = ctx.input(|i| i.time);
        if self
            .timeline
            .is_none_or(|(revision, _)| revision != doc.revision)
        {
            self.timeline = Some((doc.revision, doc.project.duration()));
        }
        let mut reset = self.job.result.is_none();
        if reset {
            self.job.poll();
            if let Some(Ok(files)) = &self.job.result
                && files.rows(self.group).is_empty()
                && let Some(group) = files.first_group()
            {
                self.group = group;
            }
        }
        let mut refresh = false;
        let modal = egui::Modal::new(egui::Id::unique("project_exports")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 56.0).clamp(280.0, 620.0));
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Previous exports").text_style(theme::title()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    refresh = ui
                        .add_enabled(self.job.result.is_some(), egui::Button::new("Refresh"))
                        .on_hover_text("Check for files added by another editor or agent.")
                        .clicked();
                });
            });
            let mut selected = None;
            match &self.job.result {
                None => {
                    theme::busy(ui);
                    ctx.request_repaint_after(Duration::from_millis(30));
                }
                Some(Err(error)) => {
                    ui.colored_label(theme::BAD, error);
                }
                Some(Ok(files)) if files.first_group().is_none() => {
                    ui.label("No exports found for this project in outbox.");
                    ui.weak("If you chose another name or folder, look where you saved the video.");
                }
                Some(Ok(files)) => {
                    ui.horizontal_wrapped(|ui| {
                        for (group, label) in [
                            (Group::Versions, "Versions"),
                            (Group::Sections, "Sections"),
                            (Group::Finals, "Finals"),
                        ] {
                            let count = files.rows(group).len();
                            if ui
                                .add_enabled(
                                    count > 0,
                                    egui::Button::selectable(
                                        self.group == group,
                                        format!("{label} ({count})"),
                                    ),
                                )
                                .clicked()
                            {
                                self.group = group;
                                self.selected = 0;
                                reset = true;
                            }
                        }
                    });
                    let rows = files.rows(self.group);
                    ui.small(match self.group {
                        Group::Versions => "Highest version first. Use ↑ and ↓ to choose a file.",
                        Group::Sections => {
                            "These are section tests, not full videos. Highest version first."
                        }
                        Group::Finals => {
                            "These files have “final” in the name. Check them before sharing."
                        }
                    });
                    let previous = self.selected;
                    ui.input_mut(|input| {
                        if input.consume_key(egui::Modifiers::NONE, egui::Key::Home) {
                            self.selected = 0;
                        }
                        if input.consume_key(egui::Modifiers::NONE, egui::Key::End) {
                            self.selected = rows.len() - 1;
                        }
                        if input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) {
                            self.selected = self.selected.saturating_sub(1);
                        }
                        if input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) {
                            self.selected = (self.selected + 1).min(rows.len() - 1);
                        }
                    });
                    let height = ui.spacing().interact_size.y.max(30.0);
                    let gap = ui.spacing().item_spacing.y;
                    let stride = height + gap;
                    let visible =
                        (((ctx.content_rect().height() - 254.0) / stride) as usize).clamp(2, 9);
                    let mut scroll = egui::ScrollArea::vertical()
                        .id_salt("versions")
                        .max_height(visible as f32 * stride - gap);
                    if reset || previous != self.selected {
                        let top = self
                            .selected
                            .saturating_sub(visible / 2)
                            .min(rows.len().saturating_sub(visible));
                        scroll = scroll.vertical_scroll_offset(top as f32 * stride);
                    }
                    scroll.show_rows(ui, height, rows.len(), |ui, range| {
                        for i in range {
                            let video = &rows[i];
                            let name = video.path.file_name().unwrap_or_default().to_string_lossy();
                            let row = egui::Button::selectable(i == self.selected, name.as_ref())
                                .right_text(egui::RichText::new(video.size()).small())
                                .truncate()
                                .min_size(egui::vec2(ui.available_width(), height));
                            if ui
                                .add(row)
                                .on_hover_ui(|ui| {
                                    ui.label(video.path.display().to_string());
                                })
                                .clicked()
                            {
                                self.selected = i;
                            }
                        }
                    });
                    if reset || previous != self.selected {
                        self.problem = None;
                        self.copied = false;
                        self.inspection.select(now);
                    }
                    selected = rows.get(self.selected);
                }
            }
            ui.separator();
            if let Some(video) = selected {
                self.inspection.update(video, now);
                ui.horizontal_wrapped(|ui| match self.inspection.result() {
                    Some(Ok(info)) => {
                        let audio = if info.has_audio {
                            "Audio track"
                        } else {
                            "No audio track"
                        };
                        ui.strong(fine_clock(info.duration));
                        ui.label(format!("{} × {}  ·  {audio}", info.width, info.height));
                        if self.group != Group::Sections
                            && let Some((_, timeline)) = self.timeline
                            && let Some(change) =
                                length_difference(info.duration, info.fps, timeline)
                        {
                            ui.colored_label(
                                theme::WARN,
                                format!(
                                    "{change} than the current edit ({})",
                                    fine_clock(timeline)
                                ),
                            );
                        }
                    }
                    Some(Err(error)) => {
                        ui.colored_label(
                            theme::WARN,
                            "Video details unavailable. Refresh to check again.",
                        )
                        .on_hover_text(error);
                    }
                    None => {
                        ui.weak("Reading video details…");
                        ctx.request_repaint_after(Duration::from_millis(40));
                    }
                });
                ui.horizontal(|ui| {
                    if self.copied {
                        ui.colored_label(theme::OK, "Path copied");
                    }
                    ui.add(
                        egui::Label::new(egui::RichText::new(video.path.to_string_lossy()).small())
                            .truncate(),
                    );
                });
            }
            if let Some(problem) = &self.problem {
                ui.colored_label(theme::WARN, problem);
            }
            ui.horizontal_wrapped(|ui| {
                if let Some(video) = selected {
                    let mut copy = false;
                    let action = if ui.add(crate::kit::filled("Open video")).clicked() {
                        Some(video.checked_path().and_then(|path| Ok(open::that(path)?)))
                    } else if ui.button("Show in folder").clicked() {
                        Some(video.checked_path().and_then(export::reveal))
                    } else if ui.button("Copy path").clicked() {
                        copy = true;
                        Some(
                            video
                                .checked_path()
                                .map(|path| ctx.copy_text(path.display().to_string())),
                        )
                    } else {
                        None
                    };
                    if let Some(result) = action {
                        self.copied = copy && result.is_ok();
                        self.problem = result.err().map(|e| format!("{e:#}"));
                    }
                }
                ui.button("Back to export").clicked()
            })
            .inner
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
        modal.inner || modal.should_close()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Key, Modifiers, OutputCommand};
    use std::fs;

    #[test]
    fn length_warnings_allow_frame_rounding_and_audio_padding() {
        assert_eq!(length_difference(17.632, 30.0, 17.6), None);
        assert_eq!(length_difference(2.09, 10.0, 2.0), None);
        assert_eq!(length_difference(1.0, 30.0, 17.6), Some("Shorter"));
        assert_eq!(length_difference(18.0, 30.0, 17.6), Some("Longer"));
        assert_eq!(length_difference(2.0, 0.0, 1.0), Some("Longer"));
        assert_eq!(length_difference(2.0, 0.0, 0.0), None);
    }

    #[test]
    fn navigation_retires_late_answers_and_waits_for_a_stable_selection() {
        let tmp = tempfile::tempdir().unwrap();
        let video = Video {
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
                .as_ref()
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
            "demo-final.mp4",
            "demo-2-v5.mp4",
            "demo-notes.txt",
        ] {
            fs::write(out.join(name), b"test").unwrap();
        }
        let files = Files::read(&ws, "demo").unwrap();
        assert_eq!(files.numbered.len(), 2);
        let latest = &files.numbered[0];
        assert_eq!(latest.checked_path().unwrap(), out.join("demo-v11-4x5.mp4"));
        assert_eq!(
            files.finals[0].checked_path().unwrap(),
            out.join("demo-final.mp4")
        );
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
    fn refresh_finds_agent_exports_and_keyboard_selection_copies_the_right_file() {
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
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let mut history = History::new(&ws, &dir);
        let frame = |h: &mut History, events| {
            let mut view = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(738.0, 492.0),
                    )),
                    events,
                    ..Default::default()
                },
                |_| {
                    assert!(!h.show(&ctx, &ws, &doc));
                },
            );
            view.textures_delta.clear();
            view
        };
        let settle = |h: &mut History| {
            let start = std::time::Instant::now();
            while h.job.result.is_none() {
                frame(h, vec![]);
                assert!(start.elapsed() < Duration::from_secs(10));
                std::thread::yield_now();
            }
            frame(h, vec![]);
            frame(h, vec![])
        };
        let click = |h: &mut History, label: &str| {
            let pos = frame(h, vec![])
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(t) if t.galley.text() == label => {
                        Some(egui::Rect::from_min_size(t.pos, t.galley.size()).center())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing {label}"));
            let mouse = |pressed| Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            frame(h, vec![Event::PointerMoved(pos), mouse(true)]);
            frame(h, vec![mouse(false)])
        };
        let empty = settle(&mut history);
        assert!(empty.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text().starts_with("No exports found"))));
        let video = |n: usize| ws.outbox().join(format!("episode-v{n}.mp4"));
        for n in 1..=256 {
            fs::write(video(n), b"x").unwrap();
        }
        let section = ws.outbox().join("episode-v258-1x1-section.mp4");
        fs::write(&section, b"test").unwrap();
        fs::write(ws.outbox().join("episode-v257-section.mp4"), b"test").unwrap();
        let final_path = ws.outbox().join("episode-final.mp4");
        fs::write(&final_path, b"final").unwrap();
        click(&mut history, "Refresh");
        let loaded = settle(&mut history);
        let titles = loaded.shapes.iter().filter(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text().starts_with("episode-v"))).count();
        assert!(
            (1..20).contains(&titles),
            "only lay out visible rows; got {titles}"
        );
        let copy = |h: &mut History| {
            click(h, "Copy path")
                .platform_output
                .commands
                .into_iter()
                .find_map(|command| match command {
                    OutputCommand::CopyText(text) => Some(PathBuf::from(text)),
                    _ => None,
                })
        };
        assert_eq!(copy(&mut history), Some(video(256)));
        for (key, expected) in [
            (Key::ArrowDown, 255),
            (Key::End, 1),
            (Key::ArrowUp, 2),
            (Key::Home, 256),
        ] {
            let event = |pressed| Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Modifiers::NONE,
            };
            frame(&mut history, vec![event(true), event(false)]);
            assert_eq!(copy(&mut history), Some(video(expected)));
        }
        click(&mut history, "Sections (2)");
        assert_eq!(copy(&mut history), Some(section.clone()));
        click(&mut history, "Refresh");
        settle(&mut history);
        assert_eq!(copy(&mut history), Some(section));
        click(&mut history, "Finals (1)");
        assert_eq!(copy(&mut history), Some(final_path.clone()));
        fs::write(&final_path, b"changed").unwrap();
        assert_eq!(copy(&mut history), None);
        assert!(history.problem.as_ref().unwrap().contains("Refresh"));
    }
}
