//! Browse existing outbox files without changing the current export or claiming QA results.
use super::{Duration, Job, Path, PathBuf, Result, SystemTime, Workspace, egui, export, theme};
use veecut_engine::workspace::ExportName;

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

#[derive(Default)]
struct Files {
    numbered: Vec<Video>,
    finals: Vec<Video>,
}

impl Files {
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
                ExportName::Final => &mut files.finals,
            };
            rows.push(Video {
                path,
                bytes: metadata.len(),
                modified: metadata.modified().ok(),
            });
        }
        files.numbered.reverse();
        Ok(files)
    }
}

pub(super) struct History {
    job: Job<Files>,
    finals: bool,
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
            finals: false,
            selected: 0,
            copied: false,
            problem: None,
        }
    }

    pub(super) fn ready(&self) -> bool {
        self.job.result.is_some()
    }

    /// Return to the existing export form, never to a new copy of it.
    pub(super) fn show(&mut self, ctx: &egui::Context, ws: &Workspace, dir: &Path) -> bool {
        let mut reset = !self.ready();
        if reset {
            self.job.poll();
            if let Some(Ok(files)) = &self.job.result {
                self.finals = files.numbered.is_empty();
            }
        }
        let mut refresh = false;
        let modal = egui::Modal::new(egui::Id::unique("project_exports")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 56.0).clamp(280.0, 620.0));
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Previous exports").text_style(theme::title()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    refresh = ui
                        .add_enabled(self.ready(), egui::Button::new("Refresh"))
                        .on_hover_text("Check for files added by another editor or agent.")
                        .clicked();
                });
            });
            let mut selected = None;
            match &self.job.result {
                None => {
                    ui.spinner();
                    ctx.request_repaint_after(Duration::from_millis(30));
                }
                Some(Err(error)) => {
                    ui.colored_label(theme::BAD, error);
                }
                Some(Ok(files)) if files.numbered.is_empty() && files.finals.is_empty() => {
                    ui.label("No exports found for this project in outbox.");
                    ui.weak("If you chose another name or folder, look where you saved the video.");
                }
                Some(Ok(files)) => {
                    ui.horizontal_wrapped(|ui| {
                        for (finals, label, count) in [
                            (false, "Versions", files.numbered.len()),
                            (true, "Finals", files.finals.len()),
                        ] {
                            if ui
                                .add_enabled(
                                    count > 0,
                                    egui::Button::selectable(
                                        self.finals == finals,
                                        format!("{label} ({count})"),
                                    ),
                                )
                                .clicked()
                            {
                                self.finals = finals;
                                self.selected = 0;
                                reset = true;
                            }
                        }
                    });
                    let rows = if self.finals {
                        &files.finals
                    } else {
                        &files.numbered
                    };
                    ui.small(if self.finals {
                        "These files have “final” in the name. Check them before sharing."
                    } else {
                        "Highest version first. Use ↑ and ↓ to choose a file."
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
                        (((ctx.content_rect().height() - 228.0) / stride) as usize).clamp(2, 9);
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
                    }
                    selected = rows.get(self.selected);
                }
            }
            ui.separator();
            if let Some(video) = selected {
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
                    let action = if ui.add(theme::primary("Open video")).clicked() {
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
            *self = Self::new(ws, dir);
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
                    assert!(!h.show(&ctx, &ws, &dir));
                },
            );
            view.textures_delta.clear();
            view
        };
        let settle = |h: &mut History| {
            let start = std::time::Instant::now();
            while !h.ready() {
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
        click(&mut history, "Finals (1)");
        assert_eq!(copy(&mut history), Some(final_path.clone()));
        fs::write(&final_path, b"changed").unwrap();
        assert_eq!(copy(&mut history), None);
        assert!(history.problem.as_ref().unwrap().contains("Refresh"));
    }
}
