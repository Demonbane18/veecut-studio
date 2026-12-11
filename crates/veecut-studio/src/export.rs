//! The Export dialog. Rendering runs on a worker thread, which then checks the file it wrote;
//! `poll_export` collects both. The last result stays for the project until the next export.
use std::sync::{Arc, atomic::AtomicBool};

use veecut_engine::{
    qa::{self, QaReport},
    render::{Quality, RenderOptions},
};

use super::welcome::canvas_combo;
use super::*;

/// The quality choices, best first: the encode each picks, its label, and what it means.
const QUALITIES: [(Quality, &str, &str); 2] = [
    (
        Quality::Final,
        "Best quality",
        "The sharpest picture, for posting. Takes longer to export.",
    ),
    (
        Quality::Draft,
        "Quick draft",
        "Exports fast with a softer picture, to check your edit.",
    ),
];

/// Long side, in pixels, of the frame that shows a reframed export.
const SHAPE_PREVIEW_EDGE: u32 = 160;

type Checked = Result<QaReport, String>;

/// The check of the exported file, which the export worker runs once the render succeeds.
enum Check {
    Running(mpsc::Receiver<Checked>),
    Done(Checked),
}

/// A frame in the export shape, shown while that shape differs from the project's.
struct ShapePreview {
    /// The frame size, frame time and project revision it shows.
    key: ([u32; 2], u64, u64),
    rx: Option<mpsc::Receiver<Result<tiny_skia::Pixmap, String>>>,
    texture: Option<egui::TextureHandle>,
    error: Option<String>,
}

pub(super) struct Export {
    pub(super) open: bool,
    /// The project the dialog and its last result belong to.
    project: PathBuf,
    canvas: Canvas,
    quality: Quality,
    /// Where the video goes, its file name apart so the name shows in full.
    folder: PathBuf,
    name: String,
    pub(super) running: bool,
    progress: Arc<std::sync::Mutex<(String, f64)>>,
    pub(super) cancel: Arc<AtomicBool>,
    rx: Option<mpsc::Receiver<Result<PathBuf, String>>>,
    /// The last export: the file written, or why it failed.
    pub(super) result: Option<Result<PathBuf, String>>,
    check: Option<Check>,
    /// Why Export did not start, or why the finished video would not open.
    problem: Option<String>,
    shape: Option<ShapePreview>,
}

impl Default for Export {
    fn default() -> Self {
        Self {
            open: false,
            project: PathBuf::new(),
            canvas: Canvas::vertical(),
            quality: Quality::Final,
            folder: PathBuf::new(),
            name: String::new(),
            running: false,
            progress: Arc::new(std::sync::Mutex::new((String::new(), 0.0))),
            cancel: Arc::new(AtomicBool::new(false)),
            rx: None,
            result: None,
            check: None,
            problem: None,
            shape: None,
        }
    }
}

impl Export {
    /// Opens the dialog on `project`. A running export shows as it is. Otherwise the form starts
    /// over at `canvas` and `path`, and the last result stays while the project is the same.
    fn reopen(&mut self, project: &Path, canvas: &Canvas, path: &Path) {
        self.open = true;
        if self.running {
            return;
        }
        if self.project != project {
            self.project = project.to_owned();
            self.result = None;
            self.check = None;
            self.shape = None;
        }
        self.canvas = canvas.clone();
        self.quality = Quality::Final;
        self.set_path(path);
        self.problem = None;
    }

    fn set_path(&mut self, path: &Path) {
        self.folder = path.parent().map(Path::to_owned).unwrap_or_default();
        self.name = path
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    }

    fn path(&self) -> PathBuf {
        self.folder.join(self.name.trim())
    }

    /// A render started: it replaces the last result and its check.
    fn started(
        &mut self,
        rx: mpsc::Receiver<Result<PathBuf, String>>,
        check: mpsc::Receiver<Checked>,
    ) {
        self.running = true;
        self.cancel.store(false, Ordering::Relaxed);
        if let Ok(mut progress) = self.progress.lock() {
            *progress = (String::new(), 0.0);
        }
        self.rx = Some(rx);
        self.result = None;
        self.check = Some(Check::Running(check));
        self.problem = None;
    }

    fn finished(&mut self, result: Result<PathBuf, String>) {
        self.running = false;
        self.rx = None;
        self.result = Some(result);
    }

    /// The last export once its check is in: the file with what the check found, or why the
    /// export or the check failed.
    pub(super) fn outcome(&self) -> Option<Result<(&Path, &QaReport), &str>> {
        match (self.result.as_ref()?, self.check.as_ref()) {
            (Err(error), _) => Some(Err(error)),
            (Ok(path), Some(Check::Done(Ok(report)))) => Some(Ok((path, report))),
            (Ok(_), Some(Check::Done(Err(error)))) => Some(Err(error)),
            (Ok(_), _) => None,
        }
    }
}

impl Studio {
    pub(super) fn open_export(&mut self) {
        let (Some(doc), Some(path)) = (&self.document, self.next_export_path()) else {
            return;
        };
        self.export.reopen(&doc.path, &doc.project.canvas, &path);
    }

    /// `outbox/<project>-v<n>.mp4`, the next draft name not yet taken.
    fn next_export_path(&self) -> Option<PathBuf> {
        let slug = self
            .document
            .as_ref()?
            .dir()
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("edit");
        Some(self.workspace.next_draft_path(slug))
    }

    pub(super) fn export_dialog(&mut self, ctx: &egui::Context) {
        if !self.export.open {
            return;
        }
        let Some(doc) = &self.document else {
            self.export.open = false;
            return;
        };
        let project_canvas = doc.project.canvas.clone();
        // A style being tried is settled first, so the video has the version on screen.
        let trying = self
            .style_trial
            .as_ref()
            .filter(|trial| trial.revision == doc.revision && !self.export.running)
            .map(|trial| trial.title.clone());
        let blockers = if self.export.quality == Quality::Final {
            veecut_engine::footage::blocking_sources(&doc.project)
        } else {
            Vec::new()
        };
        let generated = doc
            .project
            .tracks
            .iter()
            .flat_map(|track| &track.items)
            .filter(|item| {
                matches!(&item.body, ItemBody::Clip(clip) if doc.project.sources.get(&clip.asset)
                .is_some_and(|source| source.provider.eq_ignore_ascii_case("higgsfield")))
            })
            .count();
        let canvas = &self.export.canvas;
        let reframed = !playback::matches_canvas(
            &project_canvas,
            [canvas.width as usize, canvas.height as usize],
        );
        if reframed && trying.is_none() {
            self.shape_preview(ctx);
        }
        let (mut close, mut start, mut settle) = (false, false, None);
        let modal = egui::Modal::new(egui::Id::new("export_dialog")).show(ctx, |ui| {
            ui.set_width(400.0);
            ui.label(egui::RichText::new("Export video").text_style(theme::title()));
            if let Some(title) = &trying {
                ui.label(format!(
                    "You are trying the {title} style. Should the video have it?"
                ));
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add(theme::primary("Apply this style and export"))
                        .clicked()
                    {
                        settle = Some(true);
                    }
                    if ui.button("Export without this style").clicked() {
                        settle = Some(false);
                    }
                    close = ui.button("Cancel").clicked();
                });
                return;
            }
            // After a successful export the dialog leads with the result; the form for another
            // export waits under a fold.
            let saved = !self.export.running && matches!(self.export.result, Some(Ok(_)));
            egui::ScrollArea::vertical()
                .max_height((ctx.content_rect().height() - 200.0).max(160.0))
                .show(ui, |ui| {
                    self.export_result_ui(ui);
                    self.export_progress_ui(ui);
                    if generated > 0 {
                        ui.label(format!("{generated} clips made with Higgsfield (AI-generated). YouTube and TikTok ask you to label realistic AI content."));
                        ui.separator();
                    }
                    if saved {
                        egui::CollapsingHeader::new("Export another version")
                            .default_open(false)
                            .show(ui, |ui| {
                                self.export_form_ui(ui, &project_canvas, reframed, &blockers);
                                start = ui
                                    .add_enabled(blockers.is_empty(), theme::primary("Export"))
                                    .clicked();
                            });
                    } else {
                        ui.add_enabled_ui(!self.export.running, |ui| {
                            self.export_form_ui(ui, &project_canvas, reframed, &blockers);
                        });
                    }
                });
            ui.separator();
            ui.horizontal(|ui| {
                if saved {
                    close = ui.add(theme::primary("Done")).clicked();
                } else {
                    start = ui
                        .add_enabled(
                            !self.export.running && blockers.is_empty(),
                            theme::primary("Export"),
                        )
                        .clicked();
                    close = ui.button("Close").clicked();
                }
            });
        });
        if close || modal.should_close() {
            self.export.open = false;
        }
        if let Some(apply) = settle {
            if apply {
                self.apply(inspector::take_draft(ctx));
            }
            self.finish_style_trial(apply);
        }
        if start && let Err(problem) = self.start_export(ctx) {
            self.export.problem = Some(problem);
        }
    }

    /// The last export: the file with its check, Open video and Show in folder; or the error.
    fn export_result_ui(&mut self, ui: &mut egui::Ui) {
        let Some(result) = self.export.result.clone() else {
            return;
        };
        match result {
            Ok(path) => {
                ui.strong(format!("Saved {}", filename(&path)));
                if let Some(folder) = path.parent() {
                    ui.small(format!("In {}", folder.display()));
                }
                match &self.export.check {
                    Some(Check::Running(_)) => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Checking the file...");
                        });
                    }
                    Some(Check::Done(Ok(report))) => {
                        let (facts, problems) = check_sentences(report);
                        ui.label(facts);
                        for problem in problems {
                            ui.colored_label(theme::WARN, problem);
                        }
                        // The file check is about the file; open review notes are about the edit.
                        let reviews = self
                            .document
                            .as_ref()
                            .map_or(0, |doc| inspector::pending_reviews(&doc.project).count());
                        if reviews > 0 {
                            let notes = if reviews == 1 {
                                "note remains"
                            } else {
                                "notes remain"
                            };
                            ui.colored_label(
                                theme::WARN,
                                format!("{reviews} edit review {notes}."),
                            );
                        }
                    }
                    Some(Check::Done(Err(error))) => {
                        ui.colored_label(theme::WARN, format!("Could not check the file: {error}"));
                    }
                    None => {}
                }
                ui.horizontal(|ui| {
                    if ui.button("Open video").clicked()
                        && let Err(error) = open::that(&path)
                    {
                        self.export.problem = Some(format!("Could not open the video: {error:#}"));
                    }
                    if ui.button("Show in folder").clicked()
                        && let Err(error) = reveal(&path)
                    {
                        self.export.problem = Some(format!("Could not show the video: {error:#}"));
                    }
                });
            }
            Err(_) if self.export.cancel.load(Ordering::Relaxed) => {
                ui.label("Export cancelled.");
            }
            Err(error) => error_ui(ui, &format!("Export failed: {error}")),
        }
        ui.separator();
    }

    fn export_progress_ui(&mut self, ui: &mut egui::Ui) {
        if !self.export.running {
            return;
        }
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Exporting video...");
        });
        if let Ok(progress) = self.export.progress.lock() {
            ui.add(
                egui::ProgressBar::new(progress.1 as f32)
                    .show_percentage()
                    .text(&progress.0),
            );
        }
        ui.small("You can close this window. The export keeps going.");
        if ui.button("Cancel export").clicked() {
            self.export.cancel.store(true, Ordering::Relaxed);
        }
        ui.separator();
    }

    /// Shape, quality and file name, the rights Best quality needs, and why Export did not
    /// start.
    fn export_form_ui(
        &mut self,
        ui: &mut egui::Ui,
        project: &Canvas,
        reframed: bool,
        blockers: &[(String, Source)],
    ) {
        ui.label("Shape");
        canvas_combo(ui, "export_canvas", &mut self.export.canvas);
        ui.small("9:16 Reels/TikTok/Shorts · 16:9 YouTube · 4:5 Feed · 1:1 Square");
        if reframed {
            ui.label(format!(
                "Your project is {}. The picture will be reframed to {}, like this:",
                project.aspect_name(),
                self.export.canvas.aspect_name()
            ));
            self.shape_preview_ui(ui);
        }
        ui.add_space(6.0);
        ui.label("Quality");
        for (quality, label, meaning) in QUALITIES {
            ui.radio_value(&mut self.export.quality, quality, label);
            ui.indent(label, |ui| ui.small(meaning));
        }
        ui.add_space(6.0);
        ui.label("File name");
        ui.add(egui::TextEdit::singleline(&mut self.export.name).desired_width(f32::INFINITY));
        ui.small(format!("In {}", self.export.folder.display()));
        if ui.button("Choose where to save...").clicked()
            && let Some(path) = rfd::FileDialog::new()
                .set_directory(&self.export.folder)
                .set_file_name(self.export.name.as_str())
                .add_filter("MP4 video", &["mp4"])
                .save_file()
        {
            self.export.set_path(&path);
        }
        if let Some(doc) = &self.document {
            let failed = self
                .notes
                .rows
                .iter()
                .filter(|note| note.state == crate::notes::State::Failed)
                .count();
            let lines = export_checks(
                doc.project.duration(),
                inspector::pending_reviews(&doc.project).count(),
                failed,
            );
            ui.add_space(6.0);
            let mut review = false;
            for (line, warn) in lines {
                if warn {
                    ui.horizontal_wrapped(|ui| {
                        ui.colored_label(theme::WARN, &line);
                        if line.contains("review") {
                            review = ui.small_button("Review notes").clicked();
                        }
                    });
                } else {
                    ui.label(line);
                }
            }
            if review {
                // Close the dialog and open the Needs review list; the export settings stay.
                self.export.open = false;
                self.right_tab = RightTab::Inspector;
            }
        }
        for (asset, source) in blockers {
            ui.colored_label(
                theme::WARN,
                format!(
                    "{}: {}",
                    source.title,
                    source
                        .flag_reason
                        .as_deref()
                        .unwrap_or("Rights need review")
                ),
            );
            // The evidence for the decision sits next to the button that makes it.
            ui.horizontal_wrapped(|ui| {
                if !source.url.is_empty() {
                    ui.hyperlink_to("Open the source page", &source.url);
                }
                if !source.license.is_empty() {
                    ui.small(format!("Licence: {}", source.license));
                }
            });
            if ui.button("Approve rights for this footage").clicked() {
                self.apply(vec![documentary::source_set(
                    asset,
                    "approved",
                    json!(true),
                )]);
            }
        }
        if !blockers.is_empty() {
            ui.label(
                "Best quality needs this footage approved first. Approve it, or choose Quick draft.",
            );
        }
        if let Some(problem) = self.export.problem.clone() {
            error_ui(ui, &problem);
        }
    }

    /// Renders the playhead frame in the export shape on a worker thread, unless that frame is
    /// ready or on its way, and collects it once the worker is done.
    fn shape_preview(&mut self, ctx: &egui::Context) {
        let Some(doc) = &self.document else {
            return;
        };
        let at = playback::paused_frame_time(&doc.project, self.playhead);
        let size = playback::preview_size(&self.export.canvas, SHAPE_PREVIEW_EDGE);
        let key = (size, at.to_bits(), doc.revision);
        match &mut self.export.shape {
            Some(shape) if shape.key == key => {
                let frame = shape.rx.as_ref().and_then(|rx| rx.try_recv().ok());
                if let Some(frame) = frame {
                    shape.rx = None;
                    match frame {
                        Ok(pixels) => {
                            shape.texture = Some(ctx.load_texture(
                                "export shape",
                                pixmap_image(&pixels),
                                egui::TextureOptions::LINEAR,
                            ));
                        }
                        Err(error) => shape.error = Some(error),
                    }
                }
            }
            shape => {
                let (tx, rx) = mpsc::channel();
                let (project, dir, ctx) = (doc.project.clone(), doc.dir().to_owned(), ctx.clone());
                thread::spawn(move || {
                    let [width, height] = size;
                    let frame = render::render_frame(&project, &dir, at, width, height)
                        .map_err(|error| format!("{error:#}"));
                    let _ = tx.send(frame);
                    ctx.request_repaint();
                });
                *shape = Some(ShapePreview {
                    key,
                    rx: Some(rx),
                    texture: None,
                    error: None,
                });
            }
        }
    }

    fn shape_preview_ui(&self, ui: &mut egui::Ui) {
        let Some(shape) = &self.export.shape else {
            return;
        };
        if let Some(error) = &shape.error {
            ui.colored_label(theme::WARN, format!("Could not draw the preview: {error}"));
            return;
        }
        let [width, height] = shape.key.0;
        let (rect, _) = ui.allocate_exact_size(
            egui::vec2(width as f32, height as f32),
            egui::Sense::hover(),
        );
        match &shape.texture {
            Some(texture) => {
                paint_texture(ui, rect, texture);
            }
            None => {
                ui.put(rect, egui::Spinner::new());
            }
        }
    }

    /// Starts rendering on a worker thread, which then checks the file it wrote. Errs with the
    /// reason, for the dialog, when the form cannot export.
    pub(super) fn start_export(&mut self, ctx: &egui::Context) -> Result<(), String> {
        let Some(doc) = &self.document else {
            return Ok(());
        };
        if self.export.quality == Quality::Final {
            veecut_engine::footage::check_final(&doc.project)
                .map_err(|error| format!("{error:#}"))?;
        }
        if self.export.name.trim().is_empty() {
            return Err("Type a name for the video file.".into());
        }
        let out = self.export.path();
        if out.exists() {
            return Err(format!(
                "{} already exists. Choose a new name to keep the earlier video.",
                filename(&out)
            ));
        }
        let project = doc.project.clone();
        let dir = doc.dir().to_owned();
        let opts = RenderOptions::for_canvas(&self.export.canvas, self.export.quality);
        let (tx, rx) = mpsc::channel();
        let (check_tx, check_rx) = mpsc::channel();
        self.export.started(rx, check_rx);
        let cancel = Arc::clone(&self.export.cancel);
        let progress = Arc::clone(&self.export.progress);
        let ctx = ctx.clone();
        thread::spawn(move || {
            let result = render::export(&project, &dir, &out, &opts, &mut |update| {
                if let Ok(mut state) = progress.lock() {
                    *state = (
                        update.stage.into(),
                        if update.total > 0.0 {
                            (update.done / update.total).clamp(0.0, 1.0)
                        } else {
                            0.0
                        },
                    );
                }
                ctx.request_repaint();
                !cancel.load(Ordering::Relaxed)
            })
            .map_err(|error| format!("{error:#}"));
            let _ = tx.send(
                result
                    .as_ref()
                    .map(|report| report.path.clone())
                    .map_err(String::clone),
            );
            ctx.request_repaint();
            if let Ok(report) = result {
                // Export measured the sound already; the check decodes only the picture.
                let checked = qa::check_with(&report.path, report.loudness);
                let _ = check_tx.send(checked.map_err(|error| format!("{error:#}")));
                ctx.request_repaint();
            }
        });
        Ok(())
    }

    /// Collects the export worker's result, then its check of the file.
    pub(super) fn poll_export(&mut self) {
        if let Some(rx) = &self.export.rx
            && let Ok(result) = rx.try_recv()
        {
            match &result {
                Ok(path) => {
                    self.post_exported();
                    // The form is ready for another export under a name not yet taken.
                    if self.export.path() == *path
                        && let Some(next) = self.next_export_path()
                    {
                        self.export.set_path(&next);
                    }
                }
                Err(_) if self.export.cancel.load(Ordering::Relaxed) => {
                    self.post_status(StatusKind::Status, "Export cancelled.");
                }
                // An open dialog shows the error itself.
                Err(error) if !self.export.open => self.notice(format!("Export failed: {error}")),
                Err(_) => {}
            }
            self.export.finished(result);
        }
        if let Some(Check::Running(rx)) = &self.export.check {
            match rx.try_recv() {
                Ok(checked) => self.export.check = Some(Check::Done(checked)),
                // The render failed, so no check comes.
                Err(mpsc::TryRecvError::Disconnected) => self.export.check = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
    }
}

/// "Checked the file: 1080x1920, 14.2 s, sound level -14.1 LUFS. File checks passed.", and each
/// problem the check found as a sentence of its own.
fn check_sentences(report: &QaReport) -> (String, Vec<String>) {
    let mut facts = format!(
        "Checked the file: {}x{}, {:.1} s",
        report.width, report.height, report.duration
    );
    if let Some(lufs) = report.integrated_lufs {
        use std::fmt::Write as _;
        let _ = write!(facts, ", sound level {lufs:.1} LUFS");
    }
    facts.push('.');
    if report.problems.is_empty() {
        facts.push_str(" File checks passed.");
    }
    let problems = report
        .problems
        .iter()
        .map(|problem| sentence(problem))
        .collect();
    (facts, problems)
}

/// `text` with a capital first letter and a full stop.
fn sentence(text: &str) -> String {
    let mut chars = text.trim().chars();
    let mut out: String = chars
        .next()
        .map(char::to_uppercase)
        .into_iter()
        .flatten()
        .collect();
    out.extend(chars);
    if !out.ends_with('.') {
        out.push('.');
    }
    out
}

/// An export error in full, wrapped and selectable, with Copy.
fn error_ui(ui: &mut egui::Ui, error: &str) {
    ui.add(
        egui::Label::new(egui::RichText::new(error).color(theme::BAD))
            .wrap()
            .selectable(true),
    );
    if ui.small_button("Copy").clicked() {
        ui.ctx().copy_text(error.to_owned());
    }
}

pub(super) fn reveal(path: &Path) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        let status = std::process::Command::new("open")
            .arg("-R")
            .arg(path)
            .status()?;
        anyhow::ensure!(status.success(), "Finder could not reveal the video");
    }
    #[cfg(not(target_os = "macos"))]
    {
        open::that(path.parent().unwrap_or(Path::new(".")))?;
    }
    Ok(())
}

/// What the export form says before Export: the length, review notes still open and agent notes
/// that failed (a failed run may still have saved some of its changes). `true` marks a warning.
fn export_checks(duration: f64, reviews: usize, failed_notes: usize) -> Vec<(String, bool)> {
    let mut lines = vec![(format!("Length: {}", short_duration(duration)), false)];
    if reviews > 0 {
        let notes = if reviews == 1 { "note is" } else { "notes are" };
        lines.push((
            format!("{reviews} review {notes} still open. Check them before you export."),
            true,
        ));
    }
    if failed_notes > 0 {
        let notes = if failed_notes == 1 { "note" } else { "notes" };
        lines.push((
            format!("{failed_notes} agent {notes} failed; some of their changes may still be in this video, so check it."),
            true,
        ));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_names_the_length_and_what_is_still_open() {
        assert_eq!(
            export_checks(17.6, 0, 0),
            vec![("Length: 0:18".to_string(), false)]
        );
        let lines = export_checks(65.0, 1, 2);
        assert_eq!(lines.len(), 3);
        assert!(lines[1].1 && lines[1].0.starts_with("1 review note is still open"));
        assert!(lines[2].1 && lines[2].0.starts_with("2 agent notes failed"));
    }

    #[test]
    fn a_finished_export_stays_until_the_next_export_or_another_project() {
        let canvas = Canvas::vertical();
        let project = Path::new("/w/projects/a/project.json");
        let first = PathBuf::from("/w/outbox/a-v1.mp4");
        let mut export = Export::default();
        export.reopen(project, &canvas, &first);
        export.started(mpsc::channel().1, mpsc::channel().1);
        export.finished(Ok(first.clone()));
        export.open = false;

        export.reopen(project, &canvas, Path::new("/w/outbox/a-v2.mp4"));
        assert!(export.open);
        assert_eq!(export.result, Some(Ok(first)));
        assert_eq!(export.path(), Path::new("/w/outbox/a-v2.mp4"));

        export.started(mpsc::channel().1, mpsc::channel().1);
        assert_eq!(export.result, None);
        // Reopened while it runs, the dialog shows that export as it is.
        export.reopen(
            project,
            &Canvas::landscape(),
            Path::new("/w/outbox/a-v3.mp4"),
        );
        assert!(export.running);
        assert_eq!(export.path(), Path::new("/w/outbox/a-v2.mp4"));

        export.finished(Ok(PathBuf::from("/w/outbox/a-v2.mp4")));
        export.reopen(
            Path::new("/w/projects/b/project.json"),
            &canvas,
            Path::new("/w/outbox/b-v1.mp4"),
        );
        assert_eq!(export.result, None);
    }

    #[test]
    fn best_quality_is_the_final_encode_and_every_form_starts_on_it() {
        let label = |quality| {
            QUALITIES
                .iter()
                .find(|choice| choice.0 == quality)
                .map(|choice| choice.1)
        };
        assert_eq!(label(Quality::Final), Some("Best quality"));
        assert_eq!(label(Quality::Draft), Some("Quick draft"));
        let mut export = Export::default();
        assert_eq!(export.quality, Quality::Final);
        export.quality = Quality::Draft;
        export.reopen(
            Path::new("/w/projects/a/project.json"),
            &Canvas::vertical(),
            Path::new("/w/outbox/a-v1.mp4"),
        );
        assert_eq!(export.quality, Quality::Final);
    }

    #[test]
    fn the_check_reads_as_the_file_facts_then_one_sentence_per_problem() {
        let mut report = QaReport {
            duration: 14.24,
            width: 1080,
            height: 1920,
            fps: 30.0,
            has_audio: true,
            integrated_lufs: Some(-14.08),
            true_peak_db: Some(-1.5),
            black_segments: Vec::new(),
            problems: Vec::new(),
        };
        let (facts, problems) = check_sentences(&report);
        assert_eq!(
            facts,
            "Checked the file: 1080x1920, 14.2 s, sound level -14.1 LUFS. File checks passed."
        );
        assert!(problems.is_empty());

        report.integrated_lufs = None;
        report.problems = vec![
            "the file has no audio".into(),
            "black from 0.00s to 1.00s (1.00s)".into(),
        ];
        let (facts, problems) = check_sentences(&report);
        assert_eq!(facts, "Checked the file: 1080x1920, 14.2 s.");
        assert_eq!(
            problems,
            [
                "The file has no audio.",
                "Black from 0.00s to 1.00s (1.00s)."
            ]
        );
    }
}
