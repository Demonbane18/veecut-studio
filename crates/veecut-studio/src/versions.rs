//! Earlier versions of the open project: the copy every save leaves in `.history`, with a way back
//! to one. Undo stops at this session's edits, because an Auto-edit's first saves are an empty
//! project and a half-built one, and nobody wants to press Undo into those.

use super::*;

pub(super) struct Versions {
    /// The project file they belong to.
    of: PathBuf,
    rows: welcome::Job<Vec<Version>>,
}

struct Version {
    /// When the next save replaced it.
    until: Option<SystemTime>,
    project: Project,
}

impl Version {
    fn when(&self) -> String {
        self.until
            .and_then(|until| until.elapsed().ok())
            .map_or_else(|| "before the last save".into(), welcome::ago)
    }

    /// Such as "5 clips, 16 captions, 0:20".
    fn contents(&self) -> String {
        let count = |kind| {
            self.project
                .tracks
                .iter()
                .filter(|track| track.kind == kind)
                .map(|track| track.items.len())
                .sum::<usize>()
        };
        let of = |n: usize, thing: &str| format!("{n} {thing}{}", if n == 1 { "" } else { "s" });
        let seconds = self.project.duration().round() as u64;
        format!(
            "{}, {}, {}:{:02}",
            of(count(TrackKind::Main), "clip"),
            of(count(TrackKind::Captions), "caption"),
            seconds / 60,
            seconds % 60
        )
    }
}

/// What `snapshots`, oldest first, hold: newest first, without the ones that change nothing next
/// to the version after them and the ones that cannot be read.
fn read(snapshots: Vec<PathBuf>, current: &Project) -> Vec<Version> {
    let mut found: Vec<Version> = Vec::new();
    for path in snapshots.into_iter().rev() {
        let Ok(project) = Project::load(&path) else {
            continue;
        };
        let after = found.last().map_or(current, |version| &version.project);
        if project != *after && project.validate().is_ok() {
            found.push(Version {
                until: mtime(&path),
                project,
            });
        }
    }
    found
}

impl Studio {
    pub(super) fn open_versions(&mut self) {
        let Some(doc) = &self.document else {
            return;
        };
        let current = doc.project.clone();
        let snapshots = self.workspace.snapshots(doc.dir());
        self.versions = Some(Versions {
            of: doc.path.clone(),
            rows: welcome::Job::spawn(move |_| Ok(read(snapshots?, &current))),
        });
    }

    pub(super) fn versions_window(&mut self, ctx: &egui::Context) {
        let Some(mut versions) = self.versions.take() else {
            return;
        };
        if self
            .document
            .as_ref()
            .is_none_or(|doc| doc.path != versions.of)
        {
            return;
        }
        versions.rows.poll();
        let (mut open, mut chosen) = (true, None);
        egui::Window::new(egui::RichText::new("Earlier versions").text_style(theme::title()))
            .open(&mut open)
            .collapsible(false)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .default_width(460.0)
            .show(ctx, |ui| {
                ui.label("VeeCut keeps this project's last 50 saves, yours and your agent's.");
                ui.add_space(4.0);
                let rows = match &versions.rows.result {
                    None => {
                        theme::busy(ui);
                        ctx.request_repaint_after(Duration::from_millis(100));
                        return;
                    }
                    Some(Err(error)) => {
                        ui.label(error);
                        return;
                    }
                    Some(Ok(rows)) => rows,
                };
                if rows.is_empty() {
                    ui.weak("There is no earlier version yet.");
                }
                egui::ScrollArea::vertical()
                    .max_height(320.0)
                    .show(ui, |ui| {
                        for version in rows {
                            ui.horizontal(|ui| {
                                ui.label(format!("As it was {}", version.when()));
                                ui.weak(version.contents());
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui
                                            .button("Go back to this")
                                            .on_hover_text("Undo brings today's version back.")
                                            .clicked()
                                        {
                                            chosen = Some(version);
                                        }
                                    },
                                );
                            });
                        }
                    });
            });
        if let Some(version) = chosen {
            let when = version.when();
            if self.apply(vec![Op::Set {
                path: "/".into(),
                value: json!(version.project),
            }]) {
                self.post_status(
                    StatusKind::Status,
                    format!("The project is as it was {when}. Undo brings the newer version back."),
                );
                return;
            }
        }
        if open {
            self.versions = Some(versions);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_newest_first_and_only_real_changes() {
        let dir = tempfile::tempdir().unwrap();
        let ws = Workspace::init(dir.path()).unwrap();
        let (dir, mut project) = ws
            .create_project("One", VideoKind::default(), Canvas::square())
            .unwrap();
        for name in ["Two", "Three", "Three", "Four"] {
            project.name = name.into();
            ws.save_project(&dir, &project).unwrap();
        }
        std::fs::write(dir.join(".history/999999.json"), "{").unwrap();
        let found = read(ws.snapshots(&dir).unwrap(), &project);
        let names: Vec<&str> = found.iter().map(|v| v.project.name.as_str()).collect();
        assert_eq!(names, ["Three", "Two", "One"]);
        assert_eq!(found[0].contents(), "0 clips, 0 captions, 0:00");
        assert_eq!(found[0].when(), "just now");
    }
}
