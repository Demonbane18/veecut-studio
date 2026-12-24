//! Earlier versions of the open project: the copy every save leaves in `.history`, each with its
//! picture, and a way back to one. Undo stops at this session's edits, because an Auto-edit's first
//! saves are an empty project and a half-built one, and nobody wants to press Undo into those.

use super::*;
use crate::{
    changes::{self, Changes},
    icons::Icon,
    kit,
};

/// The longest side of a picture, sharp on a card also on a dense screen.
const PICTURE: u32 = 320;

pub(super) struct Versions {
    /// The project file they belong to.
    of: PathBuf,
    rows: welcome::Job<Vec<Version>>,
    chosen: usize,
    pictures: Pictures,
}

struct Version {
    /// When the next save replaced it.
    until: Option<SystemTime>,
    project: Project,
    /// What was changed from then to now, when that can be put into words.
    since: String,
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
        format!(
            "{}, {}, {}",
            of(count(TrackKind::Main), "clip"),
            of(count(TrackKind::Captions), "caption"),
            short_duration(self.project.duration())
        )
    }
}

fn since(then: &Project, now: &Project, dir: &Path) -> String {
    let changes = changes::between(then, now, dir).lines;
    if changes.is_empty() {
        String::new()
    } else {
        format!("Since then: {}", Changes::sentence(&changes))
    }
}

/// The versions' pictures, each drawn once its card is in sight, on a worker that ends with the
/// window.
struct Pictures {
    ask: mpsc::Sender<(usize, Project)>,
    drawn: mpsc::Receiver<(usize, Option<egui::ColorImage>)>,
    /// By version: nothing until it was asked for, then nothing in it until it is drawn.
    ready: HashMap<usize, Option<egui::TextureHandle>>,
}

impl Pictures {
    /// Of the project in `dir`, all at `at` so that they show what changed there.
    fn start(dir: PathBuf, at: f64) -> Self {
        let (ask, jobs) = mpsc::channel::<(usize, Project)>();
        let (done, drawn) = mpsc::channel();
        thread::spawn(move || {
            for (index, project) in jobs {
                let [width, height] = playback::preview_size(&project.canvas, PICTURE);
                let at = playback::paused_frame_time(&project, at);
                let frame = render::render_frame(&project, &dir, at, width, height);
                if done
                    .send((index, frame.ok().as_ref().map(pixmap_image)))
                    .is_err()
                {
                    break;
                }
                crate::wake();
            }
        });
        Self {
            ask,
            drawn,
            ready: HashMap::new(),
        }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        while let Ok((index, image)) = self.drawn.try_recv() {
            let linear = egui::TextureOptions::LINEAR;
            let texture = image.map(|image| ctx.load_texture("version", image, linear));
            self.ready.insert(index, texture);
        }
    }

    fn of(&mut self, index: usize, version: &Version) -> Option<&egui::TextureHandle> {
        let ready = self.ready.entry(index).or_insert_with(|| {
            let _ = self.ask.send((index, version.project.clone()));
            None
        });
        ready.as_ref()
    }
}

/// What `snapshots`, oldest first, hold: newest first, without the ones that change nothing next
/// to the version after them and the ones that cannot be read.
fn read(snapshots: Vec<PathBuf>, current: &Project, dir: &Path) -> Vec<Version> {
    let mut found: Vec<Version> = Vec::new();
    for path in snapshots.into_iter().rev() {
        let Ok(project) = Project::load(&path) else {
            continue;
        };
        let after = found.last().map_or(current, |version| &version.project);
        if project != *after && project.validate().is_ok() {
            found.push(Version {
                until: mtime(&path),
                since: since(&project, current, dir),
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
        let dir = doc.dir().to_owned();
        self.versions = Some(Versions {
            of: doc.path.clone(),
            rows: welcome::Job::spawn(move |_| Ok(read(snapshots?, &current, &dir))),
            chosen: 0,
            pictures: Pictures::start(doc.dir().to_owned(), self.playhead),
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
        versions.pictures.poll(ctx);
        let mut back = false;
        let dialog = kit::dialog(ctx, "Earlier versions", 620.0, |ui| {
            let rows = match &versions.rows.result {
                None => {
                    ui.vertical_centered(theme::busy);
                    ctx.request_repaint_after(Duration::from_millis(100));
                    return;
                }
                Some(Err(error)) => {
                    kit::finding(ui, kit::Tone::Bad, error, |_| {});
                    return;
                }
                Some(Ok(rows)) => rows,
            };
            let Some(version) = rows.get(versions.chosen) else {
                kit::empty(
                    ui,
                    Icon::CLOCK_COUNTER_CLOCKWISE,
                    "No earlier version yet",
                    None,
                );
                return;
            };
            let height = (ctx.content_rect().height() - 220.0).clamp(150.0, 420.0);
            egui::ScrollArea::vertical()
                .max_height(height)
                .min_scrolled_height(height)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width() - 8.0);
                    kit::card_grid(ui, rows.len(), 1.0, None, |ui, index| {
                        let version = &rows[index];
                        let picture = versions.pictures.of(index, version);
                        let (when, length) =
                            (version.when(), short_duration(version.project.duration()));
                        let card = kit::Card::new(&when)
                            .note(&length)
                            .selected(index == versions.chosen)
                            .without_plus();
                        let card = card.show(ui, |ui, rect| {
                            if let Some(picture) = picture {
                                paint_texture(ui, rect.shrink(4.0), picture);
                            }
                        });
                        if card.card.clicked() {
                            versions.chosen = index;
                        }
                        back |= card.add;
                    });
                });
            ui.add_space(6.0);
            ui.label(version.contents());
            // Long after a big change the list has many parts; the tooltip has them all.
            let since = egui::RichText::new(&version.since).small();
            ui.add(egui::Label::new(since.color(theme::TEXT_MUTED)).truncate());
            kit::buttons(ui, |ui| {
                back |= ui.add(kit::filled("Go back to this")).clicked();
            });
        });
        if back
            && let Some(Ok(rows)) = &versions.rows.result
            && let Some(version) = rows.get(versions.chosen)
            && self.apply(vec![Op::Set {
                path: "/".into(),
                value: json!(version.project),
            }])
        {
            let title = format!("Back to {}", version.when());
            self.say_done(title, version.contents());
            return;
        }
        if !dialog.close {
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
        let found = read(ws.snapshots(&dir).unwrap(), &project, &dir);
        let names: Vec<&str> = found.iter().map(|v| v.project.name.as_str()).collect();
        assert_eq!(names, ["Three", "Two", "One"]);
        assert_eq!(found[0].contents(), "0 clips, 0 captions, 0:00");
        assert_eq!(found[0].when(), "just now");
    }
}
