//! The Export dialog. Rendering runs on a worker thread, which then checks the file it wrote;
//! `poll_export` collects both. The last result stays for the project until the next export.
use std::sync::{Arc, atomic::AtomicBool};

use veecut_engine::{
    qa::{self, QaReport},
    render::{Quality, RenderOptions},
};

use super::*;

#[path = "export_section.rs"]
mod section;

/// The quality choices, best first: the encode each picks, its label, and what it means.
const QUALITIES: [(Quality, &str, &str); 2] = [
    (
        Quality::Final,
        "Best quality",
        "Sharper picture for posting. Takes longer to export.",
    ),
    (
        Quality::Draft,
        "Quick draft",
        "Faster, softer picture for checking the edit.",
    ),
];

/// Render at about twice the displayed size so text stays readable on high-DPI screens.
const SHAPE_PREVIEW_EDGE: u32 = 512;

type Checked = Result<QaReport, String>;

/// The check of the exported file, which the export worker runs once the render succeeds.
enum Check {
    Running(mpsc::Receiver<Checked>),
    Done(Checked),
}

/// The output frame at the export dialog's own playhead.
struct ShapePreview {
    /// Full output dimensions, frame time and project revision (not the thumbnail size).
    key: ([u32; 2], u64, u64),
    rx: Option<mpsc::Receiver<Result<tiny_skia::Pixmap, String>>>,
    texture: Option<egui::TextureHandle>,
    error: Option<String>,
}

pub(super) struct Export {
    pub(super) open: bool,
    pub(super) history: Option<export_history::History>,
    section: Option<section::Section>,
    /// The range actually handed to the running or last export, not the open picker.
    pub(super) test_range: Option<(f64, f64)>,
    /// A trip to review keeps this project's form, unlike closing the dialog.
    pub(super) resume_tab: Option<RightTab>,
    /// The project the dialog and its last result belong to.
    project: PathBuf,
    /// None follows the project's exact size, including custom sizes and style changes.
    pub(super) preset: Option<[u32; 2]>,
    at: f64,
    quality: Quality,
    /// Where the video goes, its file name apart so the name shows in full.
    folder: PathBuf,
    name: String,
    custom_path: bool,
    pub(super) running: bool,
    progress: Arc<std::sync::Mutex<(String, f64)>>,
    pub(super) cancel: Arc<AtomicBool>,
    rx: Option<mpsc::Receiver<Result<PathBuf, String>>>,
    /// The last export: the file written, or why it failed.
    pub(super) result: Option<Result<PathBuf, String>>,
    check: Option<Check>,
    /// Why Export did not start, or why the finished video would not open.
    pub(super) problem: Option<String>,
    /// The files last saved for another editor, with what to say about them.
    pub(super) handed_off: Option<(PathBuf, String)>,
    shape: Option<ShapePreview>,
}

impl Default for Export {
    fn default() -> Self {
        Self {
            open: false,
            history: None,
            section: None,
            test_range: None,
            resume_tab: None,
            project: PathBuf::new(),
            preset: None,
            at: 0.0,
            quality: Quality::Final,
            folder: PathBuf::new(),
            name: String::new(),
            custom_path: false,
            running: false,
            progress: Arc::new(std::sync::Mutex::new((String::new(), 0.0))),
            cancel: Arc::new(AtomicBool::new(false)),
            rx: None,
            result: None,
            check: None,
            problem: None,
            handed_off: None,
            shape: None,
        }
    }
}

impl Export {
    /// The running export in a few words: its stage, and how far that is.
    pub(super) fn status(&self) -> String {
        if self.cancel.load(Ordering::Relaxed) {
            return "Cancelling export…".into();
        }
        match self.progress.lock() {
            Ok(progress) if !progress.0.is_empty() => {
                format!("{}: {:.0}%", progress.0, progress.1 * 100.0)
            }
            _ if self.test_range.is_some() => "Exporting section…".into(),
            _ => "Exporting video...".into(),
        }
    }

    pub(super) fn belongs_to(&self, doc: &Document) -> bool {
        self.project == doc.path
    }

    /// Opens the dialog on `project`. A running export shows as it is. Otherwise the form starts
    /// over at the project size and playhead; the last result stays for the same project.
    fn reopen(&mut self, project: &Path, at: f64, path: &Path) {
        self.open = true;
        self.history = None;
        self.section = None;
        if self.running {
            return;
        }
        self.handed_off = None;
        if self.project != project {
            self.project = project.to_owned();
            self.result = None;
            self.check = None;
            self.test_range = None;
        }
        self.shape = None;
        self.at = at;
        self.preset = None;
        self.quality = Quality::Final;
        self.set_path(path);
        self.problem = None;
    }

    fn output_canvas(&self, source: &Canvas) -> Canvas {
        let [width, height] = self.preset.unwrap_or([source.width, source.height]);
        Canvas {
            width,
            height,
            ..*source
        }
    }

    /// Text and captions use the logical canvas, not the raster size. Match `render --aspect`
    /// in both the small preview and the encoder, without editing the open project.
    fn snapshot(&self, source: &Project) -> Project {
        let mut output = source.clone();
        output.canvas = self.output_canvas(&source.canvas);
        output
    }

    pub(super) fn preview_ready(&self) -> bool {
        if let Some(history) = &self.history {
            return history.ready();
        }
        !self.open || self.shape.as_ref().is_some_and(|shape| shape.rx.is_none())
    }

    fn set_path(&mut self, path: &Path) {
        self.custom_path = false;
        self.folder = path.parent().map(Path::to_owned).unwrap_or_default();
        self.name = path
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    }

    fn path(&self) -> PathBuf {
        self.folder.join(self.name.trim())
    }

    /// A render started: it replaces the last result and its check.
    pub(super) fn started(
        &mut self,
        rx: mpsc::Receiver<Result<PathBuf, String>>,
        check: mpsc::Receiver<Checked>,
        range: Option<(f64, f64)>,
    ) {
        self.close_section();
        self.test_range = range;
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
    pub(super) fn review_export(&mut self, kind: Review) {
        self.export.resume_tab = Some(self.right_tab);
        self.export.open = false;
        self.expanded_preview = false;
        self.right_tab = RightTab::Review(kind);
    }

    pub(super) fn open_export(&mut self) {
        let Some(doc) = &self.document else { return };
        if let Some(previous) = self.export.resume_tab.take()
            && self.export.belongs_to(doc)
        {
            self.export.open = true;
            if matches!(self.right_tab, RightTab::Review(_)) {
                self.right_tab = previous;
            }
        } else if self.export.running {
            self.export.open = true;
        } else {
            let next = self.next_export_path(doc);
            let folder = self.workspace.outbox();
            self.export
                .reopen(&doc.path, self.playhead, next.as_deref().unwrap_or(&folder));
            if let Err(error) = next {
                // Keep the folder picker usable even if the outbox cannot be read.
                self.export.folder = folder;
                self.export.name.clear();
                self.export.problem = Some(error);
            }
        }
        if self.playback.playing {
            self.invalidate_preview();
        }
    }

    pub(super) fn open_export_history(&mut self) {
        if !self.export.open {
            self.open_export();
        }
        if let Some(doc) = &self.document
            && self.export.belongs_to(doc)
            && !self.export.running
        {
            self.export.history = Some(export_history::History::new(&self.workspace, doc.dir()));
        }
    }

    /// While the form was open another renderer may have taken the suggested name.
    fn suggest_next_export(&mut self) {
        let Some(doc) = &self.document else { return };
        match self.next_export_path(doc) {
            Ok(next) => self.export.set_path(&next),
            Err(error) => {
                self.export.name.clear();
                self.export.problem = Some(error);
            }
        }
    }

    /// `outbox/<project>-v<n>.mp4`, the next draft name not yet taken.
    fn next_export_path(&self, doc: &Document) -> Result<PathBuf, String> {
        let slug = doc
            .dir()
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("edit");
        self.workspace
            .next_draft_path(slug)
            .map_err(|error| format!("{error:#}"))
    }

    pub(super) fn export_dialog(&mut self, ctx: &egui::Context) {
        if !self.export.open {
            return;
        }
        let Some(doc) = &self.document else {
            self.export.open = false;
            return;
        };
        if !self.export.belongs_to(doc) {
            // A render started in another project can still be cancelled here. Its form,
            // result and rights checks don't belong to the current edit.
            let modal = egui::Modal::new(egui::Id::unique("previous_export")).show(ctx, |ui| {
                ui.heading("Previous project");
                self.export_progress_ui(ui);
                ui.button("Close").clicked()
            });
            if modal.inner || modal.should_close() {
                self.export.open = false;
            }
            return;
        }
        if let Some(history) = &mut self.export.history {
            if history.show(ctx, &self.workspace, doc) {
                self.export.history = None;
                if !self.export.custom_path {
                    self.suggest_next_export();
                }
            }
            return;
        }
        if let Some(section) = self.export.section {
            self.section_dialog(ctx, section);
            return;
        }
        let project_canvas = doc.project.canvas.clone();
        let can_test = (doc.project.duration() * project_canvas.fps).round() >= 2.0;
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
        let (mut close, mut start, mut settle) = (false, false, None);
        let mut browse = false;
        let mut test = false;
        let mut hand_off = false;
        let modal = egui::Modal::new(egui::Id::new("export_dialog")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 56.0).clamp(280.0, 680.0));
            ui.label(egui::RichText::new("Export video").text_style(theme::title()));
            if let Some(title) = &trying {
                ui.label(format!("You’re previewing {title}. Include it in the export?"));
                ui.horizontal_wrapped(|ui| {
                    if ui.add(crate::kit::filled("Apply and continue")).clicked() {
                        settle = Some(true);
                    }
                    if ui.button("Continue without it").clicked() {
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
                .max_height((ctx.content_rect().height() - 138.0).max(160.0))
                .show(ui, |ui| {
                    self.export_result_ui(ui);
                    self.export_progress_ui(ui);
                    if generated > 0 {
                        ui.label(format!("{generated} clips made with Higgsfield (AI-generated). YouTube and TikTok ask you to label realistic AI content."));
                        ui.separator();
                    }
                    if saved {
                        egui::CollapsingHeader::new(if self.export.test_range.is_some() {
                            "Export the full video"
                        } else {
                            "Export another version"
                        })
                            .default_open(false)
                            .show(ui, |ui| {
                                self.export_form_ui(ui, &project_canvas, &blockers);
                                start = ui
                                    .add_enabled(blockers.is_empty(), crate::kit::filled("Export"))
                                    .clicked();
                            });
                    } else {
                        ui.add_enabled_ui(!self.export.running, |ui| {
                            self.export_form_ui(ui, &project_canvas, &blockers);
                        });
                    }
                });
            self.handed_off_ui(ui);
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                if saved {
                    close = ui.add(crate::kit::filled("Done")).clicked();
                } else {
                    start = ui
                        .add_enabled(
                            !self.export.running && blockers.is_empty(),
                            crate::kit::filled("Export"),
                        )
                        .clicked();
                    close = ui.button("Close").clicked();
                }
                if !self.export.running {
                    test = ui.add_enabled(can_test && blockers.is_empty(), egui::Button::new("Test a section…"))
                        .on_hover_text("Export a short section around this preview using the same shape and quality.")
                        .on_disabled_hover_text(if can_test { "Resolve the rights check or choose Quick draft." } else { "The edit needs at least two frames." })
                        .clicked();
                    browse = ui.button("Previous exports")
                        .on_hover_text("Find this project's videos in outbox, including drafts made by an agent.")
                        .clicked();
                    hand_off = ui.button("For Resolve or Final Cut…")
                        .on_hover_text("Go on in another editor. Saves the cuts, layers and sound as FCPXML and the captions as SRT.")
                        .clicked();
                }
            });
        });
        if close || modal.should_close() {
            self.export.open = false;
        } else if hand_off {
            self.apply(inspector::take_draft(ctx));
            self.hand_off();
        } else if browse {
            self.open_export_history();
        } else if test {
            self.open_section();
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
                if let Some((from, until)) = self.export.test_range {
                    ui.colored_label(
                        theme::WARN,
                        format!(
                            "Section only: {} to {}. This is not the full video.",
                            crate::timeline::fine_clock(from),
                            crate::timeline::fine_clock(until)
                        ),
                    );
                }
                ui.strong(format!("Saved {}", filename(&path)));
                if let Some(folder) = path.parent() {
                    ui.small(format!("In {}", folder.display()));
                }
                match &self.export.check {
                    Some(Check::Running(_)) => {
                        ui.horizontal(|ui| {
                            theme::busy(ui);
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
            theme::busy(ui);
            ui.label(if self.export.test_range.is_some() {
                "Exporting section…"
            } else {
                "Exporting video..."
            });
        });
        if let Ok(progress) = self.export.progress.lock() {
            ui.add(
                egui::ProgressBar::new(progress.1 as f32)
                    .show_percentage()
                    .text(&progress.0),
            );
        }
        ui.small("You can close this window. The export keeps going.");
        if self.export.cancel.load(Ordering::Relaxed) {
            ui.label("Cancelling export…");
        } else if ui.button("Cancel export").clicked() {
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
        blockers: &[(String, Source)],
    ) {
        ui.horizontal_top(|ui| {
            let width = ui.available_width();
            ui.vertical(|ui| {
                ui.set_width(width * 0.56);
                ui.horizontal(|ui| {
                    ui.strong("Output shape");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_enabled(
                                self.export.preset.is_some(),
                                egui::Button::new("Match project"),
                            )
                            .on_hover_text(format!(
                                "Restore {} × {}",
                                project.width, project.height
                            ))
                            .clicked()
                        {
                            self.export.preset = None;
                        }
                    });
                });
                ui.horizontal(|ui| {
                    let w = (ui.available_width() - 3.0 * ui.spacing().item_spacing.x) / 4.0;
                    let current = self.export.output_canvas(project);
                    for (preset, label, destination) in [
                        (
                            Canvas::vertical(),
                            "9:16\nShorts",
                            "Reels, TikTok and Shorts",
                        ),
                        (Canvas::landscape(), "16:9\nYouTube", "Widescreen video"),
                        (
                            Canvas::portrait(),
                            "4:5\nFeed",
                            "Instagram and Facebook feed",
                        ),
                        (Canvas::square(), "1:1\nSquare", "Square posts"),
                    ] {
                        let size = [preset.width, preset.height];
                        let selected = size == [current.width, current.height];
                        let button = egui::Button::new(label).selected(selected);
                        if ui
                            .add_sized([w, 48.0], button)
                            .on_hover_text(format!(
                                "{destination} · {} × {}",
                                preset.width, preset.height
                            ))
                            .clicked()
                        {
                            self.export.preset =
                                (size != [project.width, project.height]).then_some(size);
                        }
                    }
                });
                let output = self.export.output_canvas(project);
                ui.label(format!(
                    "{} × {}  ·  {} fps  ·  {}",
                    output.width,
                    output.height,
                    output.fps,
                    if output == *project {
                        "Project size"
                    } else {
                        "Export only"
                    }
                ));
                ui.separator();
                ui.horizontal(|ui| {
                    ui.strong("Quality");
                    for (quality, label, _) in QUALITIES {
                        ui.radio_value(&mut self.export.quality, quality, label);
                    }
                });
                for (quality, _, meaning) in QUALITIES {
                    if quality == self.export.quality {
                        ui.small(meaning);
                    }
                }
                ui.separator();
                ui.horizontal(|ui| {
                    ui.strong("File name");
                    if ui.small_button("Choose where to save…").clicked()
                        && let Some(path) = rfd::FileDialog::new()
                            .set_directory(&self.export.folder)
                            .set_file_name(self.export.name.as_str())
                            .add_filter("MP4 video", &["mp4"])
                            .save_file()
                    {
                        self.export.set_path(&path);
                        self.export.custom_path = true;
                    }
                });
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut self.export.name)
                            .desired_width(f32::INFINITY),
                    )
                    .changed()
                {
                    self.export.custom_path = true;
                }
                let folder = format!("In {}", self.export.folder.display());
                ui.add(egui::Label::new(egui::RichText::new(&folder).small()).truncate())
                    .on_hover_text(folder);
            });
            ui.add_space(6.0);
            ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                self.shape_preview_ui(ui, &self.export.output_canvas(project));
            });
        });
        if let Some(doc) = &self.document {
            let lines = export_checks(
                doc.project.duration(),
                inspector::pending_reviews(&doc.project).count(),
                self.notes.unfinished_edits().count(),
            );
            ui.add_space(6.0);
            for (line, target) in lines {
                if let Some(kind) = target {
                    ui.horizontal_wrapped(|ui| {
                        ui.colored_label(theme::WARN, line);
                        let label = match kind {
                            Review::Draft => "Review notes",
                            Review::Agent => "Check agent edits",
                        };
                        if ui.small_button(label).clicked() {
                            self.review_export(kind);
                        }
                    });
                } else {
                    ui.label(line);
                }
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

    /// One render in flight. When the user scrubs or changes size, discard a superseded
    /// result and start just the newest request. Never label an old shot with a new time.
    fn shape_preview(
        &mut self,
        ctx: &egui::Context,
        canvas: &Canvas,
        at: f64,
    ) -> Option<&ShapePreview> {
        let doc = self.document.as_ref()?;
        let key = ([canvas.width, canvas.height], at.to_bits(), doc.revision);
        if let Some(shape) = &mut self.export.shape
            && let Some(rx) = &shape.rx
        {
            let frame = match rx.try_recv() {
                Ok(frame) => frame,
                Err(mpsc::TryRecvError::Empty) => return None,
                Err(mpsc::TryRecvError::Disconnected) => Err("Preview worker stopped.".into()),
            };
            shape.rx = None;
            if shape.key == key {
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
        if self
            .export
            .shape
            .as_ref()
            .is_none_or(|shape| shape.key != key)
        {
            let mut shape = ShapePreview {
                key,
                rx: None,
                texture: None,
                error: None,
            };
            if *canvas == doc.project.canvas
                && at == playback::paused_frame_time(&doc.project, self.playhead)
                && self.preview_due.is_none()
                && self.texture_generation == Some(self.playback.generation())
                && let Some(texture) = &self.texture
                && texture.size().into_iter().max().unwrap() >= SHAPE_PREVIEW_EDGE as usize
            {
                shape.texture = Some(texture.clone());
            } else {
                let (tx, rx) = mpsc::channel();
                let [width, height] = playback::preview_size(canvas, SHAPE_PREVIEW_EDGE);
                let project = self.export.snapshot(&doc.project);
                let dir = doc.dir().to_owned();
                let ctx = ctx.clone();
                thread::spawn(move || {
                    let frame = render::render_frame(&project, &dir, at, width, height)
                        .map_err(|error| format!("{error:#}"));
                    let _ = tx.send(frame);
                    ctx.request_repaint();
                });
                shape.rx = Some(rx);
            }
            self.export.shape = Some(shape);
        }
        self.export.shape.as_ref()
    }

    fn shape_preview_ui(&mut self, ui: &mut egui::Ui, canvas: &Canvas) {
        let Some(doc) = &self.document else { return };
        let duration = doc.project.duration();
        let (rect, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), 200.0),
            egui::Sense::hover(),
        );
        ui.painter()
            .rect_filled(rect, theme::CARD_RADIUS, theme::BG_APP);
        ui.horizontal(|ui| {
            ui.spacing_mut().slider_width = (ui.available_width() - 82.0).max(48.0);
            ui.add(
                egui::Slider::new(&mut self.export.at, 0.0..=duration)
                    .show_value(false)
                    .smart_aim(false),
            )
            .on_hover_text("Scrub this export without moving the timeline");
            self.export.at = playback::paused_frame_time(&doc.project, self.export.at);
            ui.monospace(crate::timeline::fine_clock(self.export.at));
        });
        ui.horizontal(|ui| {
            preview::safe_area_toggle(ui, &mut self.safe_guide);
            if ui.small_button("At playhead").clicked() {
                self.export.at = playback::paused_frame_time(&doc.project, self.playhead);
            }
        });
        let guide = self.safe_guide;
        let shape = self.shape_preview(ui.ctx(), canvas, self.export.at);
        if let Some(error) = shape.and_then(|s| s.error.as_ref()) {
            ui.put(
                rect,
                egui::Label::new(
                    egui::RichText::new(format!("Could not draw the preview: {error}"))
                        .color(theme::WARN),
                )
                .wrap(),
            );
        } else if let Some(texture) = shape.and_then(|s| s.texture.as_ref()) {
            let picture = paint_texture(ui, rect, texture);
            if guide {
                preview::draw_safe_area(ui, picture, canvas);
            }
        } else {
            ui.put(rect, theme::busy);
        }
    }

    /// Starts rendering on a worker thread, which then checks the file it wrote. Errs with the
    /// reason, for the dialog, when the form cannot export.
    pub(super) fn start_export(&mut self, ctx: &egui::Context) -> Result<(), String> {
        if self.export.section.is_some() {
            self.reload_external(false)
                .map_err(|e| format!("Could not check the edit: {e:#}"))?;
        }
        let Some(doc) = &self.document else {
            return Ok(());
        };
        let range = self
            .export
            .section
            .map(|section| section.range(doc.revision))
            .transpose()
            .map_err(str::to_owned)?;
        if self.export.quality == Quality::Final {
            veecut_engine::footage::check_final(&doc.project)
                .map_err(|error| format!("{error:#}"))?;
        }
        let out = if range.is_some() {
            let next = self.next_export_path(doc)?;
            let mut stem = next.file_stem().expect("numbered draft").to_owned();
            stem.push("-section.mp4");
            let path = next.with_file_name(stem);
            if path == self.export.path() {
                return Err(
                    "Choose a different name for the full video before testing this section."
                        .into(),
                );
            }
            path
        } else {
            if self.export.name.trim().is_empty() {
                return Err("Type a name for the video file.".into());
            }
            self.export.path()
        };
        if out.exists() {
            return Err(format!(
                "{} already exists. Choose a new name to keep the earlier video.",
                filename(&out)
            ));
        }
        let project = self.export.snapshot(&doc.project);
        let dir = doc.dir().to_owned();
        let mut opts = RenderOptions::for_canvas(&project.canvas, self.export.quality);
        opts.replace_existing = false;
        opts.range = range;
        let (tx, rx) = mpsc::channel();
        let (check_tx, check_rx) = mpsc::channel();
        self.export.started(rx, check_rx, range);
        let cancel = Arc::clone(&self.export.cancel);
        let progress = Arc::clone(&self.export.progress);
        let ctx = ctx.clone();
        thread::spawn(move || {
            let result = render::export(&project, &dir, &out, &opts, &mut |update| {
                if let Ok(mut state) = progress.lock() {
                    *state = (
                        match update.stage {
                            "video" => "Making the picture",
                            "audio" => "Finishing the sound",
                            "publish" => "Saving video",
                            other => other,
                        }
                        .into(),
                        if update.total > 0.0 {
                            (update.done / update.total).clamp(0.0, 1.0)
                        } else {
                            0.0
                        },
                    );
                }
                // The window reads this ten times a second; a redraw for every encoded frame
                // would take that time from the export.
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
        let result = self.export.rx.as_ref().and_then(|rx| match rx.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Empty) => None,
            // The worker died without an answer, so it never comes.
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(
                "The export stopped unexpectedly. Your project is safe. Try again, and if it happens again, Shortcuts has the details for a bug report.".into(),
            )),
        });
        if let Some(result) = result {
            let current = self
                .document
                .as_ref()
                .is_some_and(|doc| self.export.belongs_to(doc));
            if !current {
                self.export.open = false;
            }
            match &result {
                Ok(path) if !current => {
                    self.post_status(
                        StatusKind::Success,
                        format!("Previous project exported to {}", path.display()),
                    );
                }
                Ok(path) => {
                    self.post_exported();
                    // The form is ready for another export under a name not yet taken.
                    if self.export.path() == *path
                        || (self.export.test_range.is_some() && !self.export.custom_path)
                    {
                        self.suggest_next_export();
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

/// The action is independent of the warning's wording.
fn export_checks(
    duration: f64,
    reviews: usize,
    unfinished: usize,
) -> Vec<(String, Option<Review>)> {
    let mut lines = vec![(
        format!("Length: {}", crate::timeline::fine_clock(duration)),
        None,
    )];
    if reviews > 0 {
        let notes = if reviews == 1 { "note is" } else { "notes are" };
        lines.push((
            format!("{reviews} review {notes} still open."),
            Some(Review::Draft),
        ));
    }
    if unfinished > 0 {
        let runs = if unfinished == 1 { "run" } else { "runs" };
        lines.push((
            format!("{unfinished} unfinished agent {runs} may have changed this edit."),
            Some(Review::Agent),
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
            vec![("Length: 0:17.60".to_string(), None)]
        );
        let lines = export_checks(65.0, 1, 2);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[1].1, Some(Review::Draft));
        assert_eq!(lines[2].1, Some(Review::Agent));
        assert_eq!(export_checks(1.0, 0, 1)[1].1, Some(Review::Agent));
    }

    #[test]
    fn output_shape_reflows_graphics_but_keeps_timing_background_and_the_original() {
        let mut custom = Canvas::new(2160, 3840);
        custom.fps = 23.976;
        custom.background = Color::rgb(20, 30, 40);
        let source = Project::new("Custom", VideoKind::default(), custom.clone());
        let mut export = Export::default();
        for dest in [
            Canvas::landscape(),
            Canvas::portrait(),
            Canvas::square(),
            Canvas::vertical(),
        ] {
            export.preset = Some([dest.width, dest.height]);
            let output = export.snapshot(&source);
            assert_eq!(
                (output.canvas.width, output.canvas.height),
                (dest.width, dest.height)
            );
            assert_eq!(output.canvas.background, custom.background);
            assert_eq!(output.canvas.fps, custom.fps);
            assert_eq!(source.canvas, custom);
        }
        export.reopen(
            Path::new("/w/projects/a/project.json"),
            2.4,
            Path::new("/w/outbox/a.mp4"),
        );
        assert_eq!(export.snapshot(&source), source);
    }

    /// Exercise actual egui input and the async renderer, without touching the open project.
    #[test]
    #[ignore = "needs VEECUT_PLAY_PROJECT pointing at the edited sample and ffmpeg"]
    fn scrub_and_reframe_without_moving_the_timeline_or_burning_in_guides() {
        use egui::{Event, Key, Modifiers};
        let path = PathBuf::from(std::env::var_os("VEECUT_PLAY_PROJECT").unwrap());
        let original = std::fs::read(&path).unwrap();
        let mut studio = Studio::new(StudioOptions {
            workspace: path.ancestors().nth(3).unwrap().to_owned(),
            project: Some(path.clone()),
        })
        .unwrap();
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let frame = |studio: &mut Studio, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(738.0, 492.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    studio.shortcuts(&ctx);
                    studio.status_bar(ui);
                    if matches!(studio.right_tab, RightTab::Review(_)) {
                        studio.right_panel(ui, studio.right_tab);
                    }
                    studio.export_dialog(&ctx);
                },
            );
            output.textures_delta.clear();
            output
        };
        let key = |key, pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let click = |studio: &mut Studio, label: &str, offset: egui::Vec2| {
            let output = frame(studio, vec![]);
            let pos = output
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text() == label => {
                        Some(egui::Rect::from_min_size(t.pos, t.galley.size()).center() + offset)
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing {label}"));
            let button = |pressed| Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            frame(studio, vec![Event::PointerMoved(pos), button(true)]);
            frame(studio, vec![button(false)]);
        };
        studio.seek(1.0);
        frame(
            &mut studio,
            vec![
                key(Key::F, true),
                key(Key::F, false),
                key(Key::G, true),
                key(Key::G, true),
                key(Key::G, false),
            ],
        );
        assert!(studio.expanded_preview && studio.safe_guide);
        studio.open_export();
        frame(&mut studio, vec![]);
        frame(&mut studio, vec![]);
        let name = studio.export.name.clone();
        click(&mut studio, &name, egui::Vec2::ZERO);
        frame(
            &mut studio,
            vec![
                key(Key::G, true),
                Event::Text("g".into()),
                key(Key::G, false),
            ],
        );
        assert!(studio.safe_guide);
        assert_ne!(studio.export.name, name);
        click(&mut studio, "16:9\nYouTube", egui::Vec2::ZERO);
        assert_eq!(studio.export.preset, Some([1920, 1080]));
        click(&mut studio, "0:01.00", egui::vec2(-100.0, 0.0));
        assert!(studio.export.at > 1.0);
        assert_eq!(studio.playhead, 1.0);
        // A trip through review must not lose a custom name, time, quality or shape.
        click(&mut studio, "Quick draft", egui::Vec2::ZERO);
        assert_eq!(studio.export.quality, Quality::Draft);
        let edited_path = studio.export.path();
        let scrubbed = studio.export.at;
        click(&mut studio, "Test a section…", egui::Vec2::ZERO);
        frame(&mut studio, vec![]);
        frame(&mut studio, vec![]);
        click(&mut studio, "At playhead", egui::Vec2::ZERO);
        click(&mut studio, "Start here", egui::Vec2::ZERO);
        click(&mut studio, "End here", egui::Vec2::ZERO);
        studio.export.at = 2.0;
        frame(&mut studio, vec![key(Key::I, true), key(Key::I, false)]);
        assert!(
            studio
                .export
                .section
                .unwrap()
                .range(studio.document.as_ref().unwrap().revision)
                .is_err()
        );
        frame(&mut studio, vec![key(Key::O, true), key(Key::O, false)]);
        let marked = studio
            .export
            .section
            .unwrap()
            .range(studio.document.as_ref().unwrap().revision)
            .unwrap();
        assert_eq!(marked.0, 2.0);
        assert_eq!(((marked.1 - marked.0) * 30.0).round(), 1.0);
        click(&mut studio, "At playhead", egui::Vec2::ZERO);
        click(&mut studio, "Start here", egui::Vec2::ZERO);
        click(&mut studio, "End here", egui::Vec2::ZERO);
        let (from, to) = studio
            .export
            .section
            .unwrap()
            .range(studio.document.as_ref().unwrap().revision)
            .unwrap();
        assert_eq!(from, 1.0);
        assert_eq!(((to - from) * 30.0).round(), 1.0, "one marked frame");
        frame(
            &mut studio,
            vec![key(Key::Escape, true), key(Key::Escape, false)],
        );
        assert!(studio.export.open && studio.export.section.is_none());
        assert_eq!(studio.export.at, scrubbed);
        assert_eq!(studio.export.path(), edited_path);
        assert_eq!(studio.playhead, 1.0);
        click(&mut studio, "Previous exports", egui::Vec2::ZERO);
        assert!(studio.export.history.is_some());
        frame(&mut studio, vec![]);
        frame(&mut studio, vec![key(Key::G, true), key(Key::G, false)]);
        assert!(studio.safe_guide);
        frame(
            &mut studio,
            vec![key(Key::Escape, true), key(Key::Escape, false)],
        );
        assert!(studio.export.open && studio.export.history.is_none());
        assert_eq!(studio.export.path(), edited_path);
        assert_eq!(studio.export.at, scrubbed);
        assert_eq!(studio.export.quality, Quality::Draft);
        assert_eq!(studio.export.preset, Some([1920, 1080]));
        let selected = studio.document.as_ref().unwrap().project.main().items[0]
            .id
            .clone();
        studio.selection.insert(selected.clone());
        click(&mut studio, "Test a section…", egui::Vec2::ZERO);
        frame(&mut studio, vec![]);
        frame(&mut studio, vec![]);
        studio.services.prompt = "An unfinished request".into();
        click(&mut studio, "Ask agent…", egui::Vec2::ZERO);
        assert_eq!(studio.services.prompt, "An unfinished request");
        assert!(studio.export.open && studio.note_draft.at.is_none());
        studio.services.prompt.clear();
        studio.export.at = 3.0;
        frame(&mut studio, vec![key(Key::I, true), key(Key::I, false)]);
        studio.export.at = 3.5;
        frame(&mut studio, vec![key(Key::O, true), key(Key::O, false)]);
        let count = studio.notes.rows.len();
        click(&mut studio, "Ask agent…", egui::Vec2::ZERO);
        assert!(!studio.export.open && !studio.expanded_preview);
        assert!(studio.right_tab == RightTab::Agent && studio.focus_note);
        assert_eq!(studio.note_draft.at, Some(3.0));
        let range = studio.note_draft.section.unwrap();
        assert_eq!(range.until, 106.0 / 30.0);
        assert_eq!(range.preview, [1920, 1080]);
        assert!(studio.note_draft.items().is_empty() && studio.selection.contains(&selected));
        assert!(studio.note_draft.picture().unwrap().is_none() && !studio.note_draft.share);
        assert_eq!(studio.notes.rows.len(), count);
        assert!(!studio.services.agent_busy && !studio.export.running);
        studio.seek(1.0);
        studio.begin_note(None, &ctx);
        assert_eq!(
            studio.note_draft.at,
            Some(3.0),
            "M must not replace the section"
        );
        studio.open_export();
        assert_eq!(studio.export.at, scrubbed);
        assert_eq!(studio.export.path(), edited_path);
        assert!(studio.open_section());
        assert!(studio.ask_section().is_err(), "keep the existing pin");
        studio.export.close_section();
        studio.note_draft = Draft::default();
        studio.focus_note = false;
        frame(&mut studio, vec![]);
        frame(&mut studio, vec![]);
        click(&mut studio, "Review notes", egui::Vec2::ZERO);
        assert!(!studio.export.open && !studio.expanded_preview);
        assert!(studio.right_tab == RightTab::Review(Review::Draft));
        click(&mut studio, "Play from start", egui::Vec2::ZERO);
        assert_eq!(inspector::take_play(&ctx), Some(0.0));
        click(&mut studio, "Dismiss", egui::Vec2::ZERO);
        assert_eq!(
            inspector::pending_reviews(&studio.document.as_ref().unwrap().project).count(),
            0
        );
        studio.undo(false);
        assert_eq!(
            inspector::pending_reviews(&studio.document.as_ref().unwrap().project).count(),
            1
        );
        click(&mut studio, "Back to export", egui::Vec2::ZERO);
        assert!(studio.export.open && studio.selection.contains(&selected));
        assert_eq!(studio.export.path(), edited_path);
        assert_eq!(studio.export.at, scrubbed);
        assert_eq!(studio.export.quality, Quality::Draft);
        assert_eq!(studio.export.preset, Some([1920, 1080]));
        click(&mut studio, "Review notes", egui::Vec2::ZERO);
        frame(
            &mut studio,
            vec![key(Key::Escape, true), key(Key::Escape, false)],
        );
        assert!(studio.export.open);
        assert_eq!(studio.export.path(), edited_path);
        // Failed and interrupted runs offer inspection, not another send.
        let dir = tempfile::tempdir().unwrap();
        let original_notes = std::mem::take(&mut studio.notes);
        for state in [
            notes::State::Failed,
            notes::State::Unknown,
            notes::State::Done,
        ] {
            let id = studio
                .notes
                .enqueue(
                    dir.path(),
                    &studio.document.as_ref().unwrap().project,
                    Marker {
                        at: 1.0,
                        note: format!("{state:?} sample"),
                        items: Vec::new(),
                        region: None,
                        done: false,
                    },
                    None,
                    true,
                    veecut_engine::agent::AgentKind::Codex,
                    Default::default(),
                    &Draft::default(),
                )
                .unwrap();
            studio
                .notes
                .transition(dir.path(), id, notes::State::Working, None, None)
                .unwrap();
            studio
                .notes
                .transition(dir.path(), id, state, None, None)
                .unwrap();
        }
        assert_eq!(studio.notes.unfinished_edits().count(), 2);
        frame(&mut studio, vec![]);
        click(&mut studio, "Check agent edits", egui::Vec2::ZERO);
        assert!(studio.right_tab == RightTab::Review(Review::Agent));
        let review = frame(&mut studio, vec![]);
        let has = |label: &str| {
            review
                .shapes
                .iter()
                .any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == label))
        };
        assert!(has("Failed sample") && has("Unknown sample") && !has("Done sample"));
        let mut export = key(Key::E, true);
        if let Event::Key { modifiers, .. } = &mut export {
            *modifiers = Modifiers::COMMAND;
        }
        frame(&mut studio, vec![export, key(Key::E, false)]);
        assert!(studio.export.open && !studio.services.agent_busy);
        assert_eq!(studio.export.path(), edited_path);
        assert_eq!(studio.export.at, scrubbed);
        studio.notes = original_notes;
        frame(&mut studio, vec![]);
        click(&mut studio, "Best quality", egui::Vec2::ZERO);
        assert_eq!(studio.export.quality, Quality::Final);
        let doc = studio.document.as_mut().unwrap();
        let asset = &doc.project.main().items[0].clip().unwrap().asset;
        let flag = veecut_engine::footage::source_op(
            &doc.project,
            asset,
            &Source {
                url: "https://example.org/sample".into(),
                title: "Check this source".into(),
                license: "unknown".into(),
                flag: true,
                ..Source::default()
            },
        )
        .unwrap();
        assert!(doc.apply(&[flag]).unwrap());
        assert!(studio.start_export(&ctx).unwrap_err().contains("rights"));
        assert!(studio.open_section());
        assert!(studio.start_export(&ctx).unwrap_err().contains("rights"));
        assert!(!studio.export.running);
        studio.undo(false);
        assert!(
            studio
                .start_export(&ctx)
                .unwrap_err()
                .contains("edit changed")
        );
        assert!(!studio.export.running);
        assert!(studio.ask_section().unwrap_err().contains("edit changed"));
        assert!(studio.note_draft.at.is_none());
        studio.export.close_section();
        frame(&mut studio, vec![]);
        click(&mut studio, "At playhead", egui::Vec2::ZERO);
        assert_eq!(studio.export.at, 1.0);
        click(&mut studio, "Match project", egui::Vec2::ZERO);
        assert!(studio.export.preset.is_none());
        click(&mut studio, "4:5\nFeed", egui::Vec2::ZERO);
        click(&mut studio, "1:1\nSquare", egui::Vec2::ZERO);
        let start = Instant::now();
        while !studio.export.preview_ready() {
            assert!(start.elapsed() < Duration::from_secs(10));
            frame(&mut studio, vec![]);
            thread::yield_now();
        }
        let shape = studio.export.shape.as_ref().unwrap();
        assert_eq!(shape.texture.as_ref().unwrap().size(), [512, 512]);
        // Cancel a real export, then retry below without reopening the dialog.
        let cancelled = dir.path().join("cancelled.mp4");
        studio.export.set_path(&cancelled);
        studio.start_export(&ctx).unwrap();
        frame(&mut studio, vec![]);
        frame(&mut studio, vec![]);
        click(&mut studio, "Cancel export", egui::Vec2::ZERO);
        let output = frame(&mut studio, vec![]);
        assert!(output.shapes.iter().any(|s| {
            matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == "Cancelling export…")
        }));
        let start = Instant::now();
        while studio.export.running {
            assert!(start.elapsed() < Duration::from_secs(30));
            studio.poll_export();
            thread::sleep(Duration::from_millis(20));
        }
        assert!(matches!(studio.export.outcome(), Some(Err(e)) if e.contains("cancelled")));
        assert!(!cancelled.exists());

        let mut videos = Vec::new();
        for guide in [true, false] {
            if !guide {
                frame(&mut studio, vec![key(Key::G, true), key(Key::G, false)]);
            }
            assert_eq!(studio.safe_guide, guide);
            let file = dir.path().join(format!("guide-{guide}.mp4"));
            studio.export.set_path(&file);
            studio.start_export(&ctx).unwrap();
            let start = Instant::now();
            while studio.export.outcome().is_none() {
                assert!(start.elapsed() < Duration::from_secs(90));
                studio.poll_export();
                thread::sleep(Duration::from_millis(20));
            }
            let (_, report) = studio.export.outcome().unwrap().unwrap();
            assert_eq!((report.width, report.height), (1080, 1080));
            let hashes = std::process::Command::new("ffmpeg")
                .args(["-v", "error", "-i"])
                .arg(file)
                .args(["-map", "0:v:0", "-f", "framemd5", "-"])
                .output()
                .unwrap();
            assert!(hashes.status.success() && hashes.stdout.len() > 300);
            videos.push(hashes.stdout);
        }
        assert_eq!(videos[0], videos[1]);
        assert!(studio.document.as_ref().unwrap().undo.is_empty());
        studio.save().unwrap();
        assert_eq!(std::fs::read(path).unwrap(), original);

        // A different edit must not inherit the previous draft's progress or saved video.
        let other = Workspace::init(dir.path()).unwrap();
        let (next, _) = other
            .create_project("New cut", VideoKind::Vlog, Canvas::square())
            .unwrap();
        studio.guide.watched = true;
        studio.guide.ask_skipped = true;
        studio.guide.exported = Some(dir.path().join("guide-false.mp4"));
        let saved = studio.export.result.clone();
        studio.guide_act(guide::Act::PreviousExports, &ctx);
        frame(&mut studio, vec![]);
        frame(&mut studio, vec![]);
        click(&mut studio, "Back to export", egui::Vec2::ZERO);
        assert_eq!(saved, studio.export.result);
        assert!(studio.export.open && studio.export.history.is_none());
        studio.review_export(Review::Draft);
        studio.open_export_history();
        assert!(studio.export.history.is_some());
        studio.workspace = other;
        studio.open_project(next).unwrap();
        studio.poll(&ctx);
        assert!(!studio.guide.watched && !studio.guide.ask_skipped);
        assert!(studio.guide.exported.is_none() && studio.export.resume_tab.is_none());
        assert!(!studio.export.open && studio.export.history.is_none());
        studio.open_export();
        assert_eq!(studio.export.preset, None);
        assert!(studio.export.result.is_none());
        // An external render can finish after we suggested v1. Returning from history
        // must advance that untouched suggestion without completing the Guide.
        let taken = studio.export.path();
        std::fs::write(&taken, b"another writer").unwrap();
        studio.open_export_history();
        frame(&mut studio, vec![]);
        frame(&mut studio, vec![]);
        frame(
            &mut studio,
            vec![key(Key::Escape, true), key(Key::Escape, false)],
        );
        assert!(studio.export.open && studio.export.history.is_none());
        assert!(studio.export.name.ends_with("-v2.mp4"));
        assert!(studio.guide.exported.is_none() && studio.export.result.is_none());
        assert_eq!(std::fs::read(taken).unwrap(), b"another writer");
    }

    #[test]
    fn a_finished_export_stays_until_the_next_export_or_another_project() {
        let project = Path::new("/w/projects/a/project.json");
        let first = PathBuf::from("/w/outbox/a-v1.mp4");
        let mut export = Export::default();
        export.reopen(project, 0.0, &first);
        export.started(mpsc::channel().1, mpsc::channel().1, None);
        export.finished(Ok(first.clone()));
        export.open = false;

        export.reopen(project, 1.0, Path::new("/w/outbox/a-v2.mp4"));
        assert!(export.open);
        assert_eq!(export.result, Some(Ok(first)));
        assert_eq!(export.path(), Path::new("/w/outbox/a-v2.mp4"));

        export.started(mpsc::channel().1, mpsc::channel().1, None);
        assert_eq!(export.result, None);
        // Reopened while it runs, the dialog shows that export as it is.
        export.reopen(project, 2.0, Path::new("/w/outbox/a-v3.mp4"));
        assert!(export.running);
        assert_eq!(export.path(), Path::new("/w/outbox/a-v2.mp4"));

        export.finished(Ok(PathBuf::from("/w/outbox/a-v2.mp4")));
        export.reopen(
            Path::new("/w/projects/b/project.json"),
            0.0,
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
            0.0,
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
