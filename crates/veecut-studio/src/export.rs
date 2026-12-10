//! The Export dialog. Rendering runs on a worker thread and `poll` collects the result.
use std::sync::{Arc, atomic::AtomicBool};

use veecut_engine::render::{Quality, RenderOptions};

use super::welcome::canvas_combo;
use super::*;

pub(super) struct Export {
    pub(super) open: bool,
    canvas: Canvas,
    final_quality: bool,
    path: String,
    pub(super) running: bool,
    progress: Arc<std::sync::Mutex<(String, f64)>>,
    pub(super) cancel: Arc<AtomicBool>,
    pub(super) rx: Option<mpsc::Receiver<Result<PathBuf, String>>>,
    pub(super) result: Option<Result<PathBuf, String>>,
}
impl Default for Export {
    fn default() -> Self {
        Self {
            open: false,
            canvas: Canvas::vertical(),
            final_quality: false,
            path: String::new(),
            running: false,
            progress: Arc::new(std::sync::Mutex::new((String::new(), 0.0))),
            cancel: Arc::new(AtomicBool::new(false)),
            rx: None,
            result: None,
        }
    }
}

impl Studio {
    pub(super) fn open_export(&mut self) {
        if self.export.running {
            self.export.open = true;
            return;
        }
        if let Some(doc) = &self.document {
            let slug = doc
                .dir()
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("edit");
            self.export = Export {
                open: true,
                canvas: doc.project.canvas.clone(),
                path: self.workspace.next_draft_path(slug).display().to_string(),
                ..Export::default()
            };
        }
    }

    pub(super) fn export_dialog(&mut self, ctx: &egui::Context) {
        if !self.export.open {
            return;
        }
        let mut open = true;
        let mut start = false;
        egui::Window::new(egui::RichText::new("Export video").text_style(theme::title()))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .fade_in(self.capture.is_none())
            .show(ctx, |ui| {
                ui.add_enabled_ui(!self.export.running, |ui| {
                    ui.label("Shape");
                    canvas_combo(ui, "export_canvas", &mut self.export.canvas);
                    ui.small("9:16 Reels/TikTok/Shorts · 16:9 YouTube · 4:5 Feed · 1:1 Square");
                    ui.horizontal(|ui| {
                        ui.radio_value(&mut self.export.final_quality, false, "Draft");
                        ui.radio_value(&mut self.export.final_quality, true, "Final");
                    });
                    ui.label("Save video as");
                    ui.text_edit_singleline(&mut self.export.path);
                    if ui.button("Choose where to save...").clicked() {
                        if let Some(path) = rfd::FileDialog::new()
                            .set_file_name("edit.mp4")
                            .add_filter("MP4 video", &["mp4"])
                            .save_file()
                        {
                            self.export.path = path.display().to_string();
                        }
                    }
                    let blockers = if self.export.final_quality {
                        self.document
                            .as_ref()
                            .map(|doc| veecut_engine::footage::blocking_sources(&doc.project))
                            .unwrap_or_default()
                    } else {
                        Vec::new()
                    };
                    for (asset, source) in &blockers {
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
                        if ui.button("Approve rights for this footage").clicked() {
                            self.apply(vec![documentary::source_set(
                                asset,
                                "approved",
                                json!(true),
                            )]);
                        }
                    }
                    if ui
                        .add_enabled(blockers.is_empty(), theme::primary("Export"))
                        .on_disabled_hover_text(
                            "Review flagged rights before exporting a final video.",
                        )
                        .clicked()
                    {
                        start = true;
                    }
                });
                if self.export.running {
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
                    if ui.button("Cancel export").clicked() {
                        self.export.cancel.store(true, Ordering::Relaxed);
                    }
                }
                if let Some(result) = self.export.result.clone() {
                    match result {
                        Ok(path) => {
                            ui.label(format!("Saved {}", path.display()));
                            if ui.button("Open video").clicked() {
                                if let Err(error) = open::that(&path) {
                                    self.notice(format!("{error:#}"));
                                }
                            }
                            if ui.button("Show in folder").clicked() {
                                if let Err(error) = reveal(&path) {
                                    self.notice(format!("{error:#}"));
                                }
                            }
                        }
                        Err(error) => {
                            if self.export.cancel.load(Ordering::Relaxed) {
                                ui.label("Export cancelled.");
                            } else {
                                ui.colored_label(theme::BAD, error);
                            }
                        }
                    }
                }
            });
        self.export.open = open;
        if start {
            self.start_export(ctx);
        }
    }

    fn start_export(&mut self, ctx: &egui::Context) {
        let Some(doc) = &self.document else {
            return;
        };
        if self.export.final_quality {
            if let Err(error) = veecut_engine::footage::check_final(&doc.project) {
                self.notice(format!("{error:#}"));
                return;
            }
        }
        let out = PathBuf::from(self.export.path.trim());
        if out.as_os_str().is_empty() {
            self.notice("Choose where to save the video.");
            return;
        }
        if out.exists() {
            self.notice(
                "Output already exists. Choose a new filename to keep the previous export.",
            );
            return;
        }
        let project = doc.project.clone();
        let dir = doc.dir().to_owned();
        let opts = RenderOptions::for_canvas(
            &self.export.canvas,
            if self.export.final_quality {
                Quality::Final
            } else {
                Quality::Draft
            },
        );
        let (tx, rx) = mpsc::channel();
        self.export.rx = Some(rx);
        self.export.cancel.store(false, Ordering::Relaxed);
        self.export.result = None;
        self.export.running = true;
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
            .map(|report| report.path)
            .map_err(|error| format!("{error:#}"));
            let _ = tx.send(result);
            ctx.request_repaint();
        });
    }

    /// Collects the export worker's result.
    pub(super) fn poll_export(&mut self) {
        if let Some(rx) = &self.export.rx {
            if let Ok(result) = rx.try_recv() {
                self.export.running = false;
                match &result {
                    Ok(_) => self.post_status(StatusKind::Success, "Video exported."),
                    Err(_) if self.export.cancel.load(Ordering::Relaxed) => {
                        self.post_status(StatusKind::Status, "Export cancelled.");
                    }
                    Err(error) => self.notice(format!("Export failed: {error}")),
                }
                self.export.result = Some(result);
                self.export.rx = None;
            }
        }
    }
}

fn reveal(path: &Path) -> Result<()> {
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
