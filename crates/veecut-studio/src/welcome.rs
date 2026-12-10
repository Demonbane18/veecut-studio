//! The welcome screen, shown when no project is open: project cards, the new-edit form and the
//! inbox. The form is the guide's first two steps: add a recording, then let VeeCut make the
//! first cut.
use std::collections::VecDeque;

use veecut_engine::{
    config::Config,
    recipes::{self, EditRequest, sample},
    transcribe,
};

use super::document::store_report;
use super::drops::files_hovering;
use super::*;
use crate::services::style_title;

pub(super) struct ProjectCard {
    pub(super) path: PathBuf,
    name: String,
    kind: Option<VideoKind>,
    duration: f64,
    pub(super) modified: Option<SystemTime>,
    pub(super) thumbnail: Thumbnail,
}

pub(super) enum Thumbnail {
    Pending,
    Loading,
    Ready(egui::TextureHandle),
    Unavailable,
}

/// Work on a worker thread that may report progress lines and ends with a result.
pub(super) struct Job<T> {
    rx: mpsc::Receiver<Message<T>>,
    /// The last six progress lines, oldest first.
    lines: VecDeque<String>,
    started: Instant,
    /// Set once the work has ended.
    pub(super) result: Option<Result<T, String>>,
}

enum Message<T> {
    Line(String),
    Done(Result<T, String>),
}

impl<T: Send + 'static> Job<T> {
    pub(super) fn spawn(
        work: impl FnOnce(&mut dyn FnMut(&str)) -> Result<T> + Send + 'static,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let lines = tx.clone();
            let result = work(&mut |line: &str| {
                let _ = lines.send(Message::Line(line.to_owned()));
            })
            .map_err(|error| format!("{error:#}"));
            let _ = tx.send(Message::Done(result));
        });
        Job {
            rx,
            lines: VecDeque::new(),
            started: Instant::now(),
            result: None,
        }
    }

    /// Collects new progress lines and, once the work has ended, its result.
    fn poll(&mut self) {
        loop {
            match self.rx.try_recv() {
                Ok(Message::Line(line)) => {
                    if self.lines.len() == 6 {
                        self.lines.pop_front();
                    }
                    self.lines.push_back(line);
                }
                Ok(Message::Done(result)) => self.result = Some(result),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    if self.result.is_none() {
                        self.result = Some(Err("It stopped unexpectedly.".into()));
                    }
                    break;
                }
            }
        }
    }

    /// [`Job::poll`], then hands over the result once there is one. Drop the job after.
    fn finished(&mut self) -> Option<Result<T, String>> {
        self.poll();
        self.result.take()
    }
}

/// What Auto-edit needs that this computer lacks, from the engine's own checks.
pub(super) struct Readiness {
    /// Missing programs, each as the engine's fix.
    tools: Vec<String>,
    /// Why speech to text cannot run, when it cannot.
    speech: Option<String>,
    /// Said before starting when the first transcription downloads a speech model.
    download: Option<String>,
}

/// How `transcribe::status()` marks the provider used when config.toml names none.
const DEFAULT_PROVIDER: &str = " (used by default)";

impl Readiness {
    /// Runs the engine's checks. They search the disk for programs, so call this off the UI
    /// thread. ffmpeg is looked for once per run, so a fix shows after a restart.
    pub(super) fn check() -> Self {
        let provider = Config::load()
            .map(|config| config.transcribe.provider)
            .unwrap_or_default();
        Self::new(
            media::ffmpeg(),
            media::ffprobe(),
            &transcribe::status(),
            &provider,
        )
    }

    /// `speech` holds `transcribe::status()` lines, "<provider>: <state>"; `provider` is
    /// `[transcribe] provider` from config.toml.
    fn new(
        ffmpeg: Result<PathBuf>,
        ffprobe: Result<PathBuf>,
        speech: &[String],
        provider: &str,
    ) -> Self {
        let mut ready = Readiness {
            tools: [ffmpeg, ffprobe]
                .into_iter()
                .filter_map(Result::err)
                .map(|error| format!("{error:#}"))
                .collect(),
            speech: None,
            download: None,
        };
        let named = format!("{provider}:");
        let line = speech.iter().find(|line| match provider {
            "groq" | "local" => line.starts_with(&named),
            _ => line.ends_with(DEFAULT_PROVIDER),
        });
        if let Some(line) = line {
            let state = line
                .split_once(": ")
                .map_or(line.as_str(), |(_, state)| state)
                .trim_end_matches(DEFAULT_PROVIDER);
            if !state.starts_with("ready") {
                ready.speech = Some(format!("Speech to text cannot run: {state}"));
            } else if state.contains(" downloads ") {
                let size = state
                    .split_once("(about ")
                    .and_then(|(_, rest)| rest.split_once(')'))
                    .map_or(String::new(), |(size, _)| format!(" (about {size})"));
                ready.download = Some(format!(
                    "The first auto-edit downloads a speech model{size}, so it takes longer."
                ));
            }
        }
        ready
    }

    /// One row per missing thing; `speech` when the edit turns the recording's speech into words.
    fn rows(&self, speech: bool) -> impl Iterator<Item = &str> {
        self.tools
            .iter()
            .map(String::as_str)
            .chain(self.speech.as_deref().filter(|_| speech))
    }
}

/// What probing the chosen recording found.
pub(super) struct Recording {
    info: media::MediaInfo,
    /// The sample recording, which brings its own words, so it needs no speech model.
    sample: bool,
}

impl Studio {
    pub(super) fn welcome(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default()
            .frame(panel_frame(ui))
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    if self.projects.is_empty() {
                        // First run: one centred column that leads to a draft.
                        let width = ui.available_width().min(560.0);
                        ui.horizontal(|ui| {
                            ui.add_space(((ui.available_width() - width) / 2.0).max(0.0));
                            ui.vertical(|ui| {
                                ui.set_width(width);
                                self.new_edit_ui(ui, true);
                                ui.separator();
                                ui.horizontal_wrapped(|ui| {
                                    self.open_other_project(ui);
                                    if ui.button("Styles and skills").clicked() {
                                        self.services.open_manage_skills();
                                    }
                                });
                            });
                        });
                    } else {
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new("Your editing workspace")
                                    .text_style(theme::title()),
                            );
                            if ui.button("Manage skills").clicked() {
                                self.services.open_manage_skills();
                            }
                        });
                        ui.separator();
                        ui.columns(2, |columns| {
                            self.projects_ui(&mut columns[0]);
                            self.new_edit_ui(&mut columns[1], false);
                        });
                    }
                });
            });
    }

    fn open_other_project(&mut self, ui: &mut egui::Ui) {
        if ui.button("Open a project folder...").clicked() {
            if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                if let Err(error) = self.open_project(folder) {
                    self.notice(format!("Could not open the project: {error:#}"));
                }
            }
        }
    }

    fn projects_ui(&mut self, ui: &mut egui::Ui) {
        ui.label(egui::RichText::new("Projects").text_style(theme::title()));
        self.open_other_project(ui);
        let mut open = None;
        let width = ui.available_width().min(340.0);
        let gap = ui.spacing().item_spacing.x;
        let columns = ((ui.available_width() + gap) / (width + gap))
            .floor()
            .max(1.0) as usize;
        let body_width = width - 2.0 * (f32::from(theme::PANEL_MARGIN) + 1.0);
        // Cards that share a name also show their folder, so they can be told apart.
        let repeated: HashSet<String> = {
            let mut names = HashSet::new();
            self.projects
                .iter()
                .filter(|card| !names.insert(card.name.as_str()))
                .map(|card| card.name.clone())
                .collect()
        };
        for row in self.projects.chunks_mut(columns) {
            ui.horizontal_top(|ui| {
                for card in row {
                    let fresh = self.new_projects.contains(&card.path);
                    let shown = egui::Frame::new()
                        .fill(theme::BG_RAISED)
                        .stroke(egui::Stroke::new(1.0, theme::LINE_STRONG))
                        .corner_radius(theme::CARD_RADIUS)
                        .inner_margin(egui::Margin::same(theme::PANEL_MARGIN))
                        .show(ui, |ui| {
                            ui.set_width(body_width);
                            ui.horizontal(|ui| {
                                let (rect, _) = ui.allocate_exact_size(
                                    egui::vec2(112.0, 72.0),
                                    egui::Sense::hover(),
                                );
                                ui.painter()
                                    .rect_filled(rect, theme::CARD_RADIUS, theme::BG_APP);
                                match &card.thumbnail {
                                    Thumbnail::Ready(texture) => {
                                        paint_texture(ui, rect, texture);
                                    }
                                    state => {
                                        let text = match state {
                                            Thumbnail::Unavailable => "No preview",
                                            _ => "Loading preview...",
                                        };
                                        ui.painter().text(
                                            rect.center(),
                                            egui::Align2::CENTER_CENTER,
                                            text,
                                            egui::TextStyle::Small.resolve(ui.style()),
                                            theme::TEXT_MUTED,
                                        );
                                    }
                                }
                                ui.vertical(|ui| {
                                    if fresh {
                                        ui.colored_label(theme::ACCENT, "New");
                                    }
                                    ui.add(
                                        egui::Label::new(egui::RichText::new(&card.name).strong())
                                            .wrap(),
                                    );
                                    if repeated.contains(&card.name) {
                                        ui.add(egui::Label::new(filename(&card.path)).wrap());
                                    }
                                    if let Some(kind) = card.kind {
                                        ui.add(egui::Label::new(kind.label()).wrap());
                                        ui.label(short_duration(card.duration));
                                    } else {
                                        ui.colored_label(
                                            theme::WARN,
                                            "Project details unavailable.",
                                        );
                                    }
                                    ui.weak(edited_label(
                                        card.modified.and_then(|time| time.elapsed().ok()),
                                    ));
                                });
                            });
                        });
                    // The whole card opens the project.
                    let rect = shown.response.rect;
                    let response = ui
                        .interact(
                            rect,
                            ui.id().with(("project_card", &card.path)),
                            egui::Sense::click(),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    response.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::Role::Button, true, &card.name)
                    });
                    if response.hovered() || response.has_focus() {
                        ui.painter().rect_stroke(
                            rect,
                            theme::CARD_RADIUS,
                            egui::Stroke::new(1.5, theme::ACCENT),
                            egui::StrokeKind::Inside,
                        );
                    }
                    if response.clicked() {
                        open = Some(card.path.clone());
                    }
                    if matches!(card.thumbnail, Thumbnail::Pending) && ui.is_rect_visible(rect) {
                        card.thumbnail = if self
                            .card_tx
                            .send((card.path.clone(), card.modified))
                            .is_ok()
                        {
                            Thumbnail::Loading
                        } else {
                            Thumbnail::Unavailable
                        };
                    }
                }
            });
        }
        if let Some(path) = open {
            if let Err(error) = self.open_project(path) {
                self.notice(format!("Could not open the project: {error:#}"));
            }
        }
    }

    /// The new-edit form. On first run it is the whole screen, so it carries the title.
    fn new_edit_ui(&mut self, ui: &mut egui::Ui, first_run: bool) {
        if first_run {
            ui.label(egui::RichText::new("Make your first video").text_style(theme::title()));
            ui.label(
                "Drop in a recording. VeeCut cuts the pauses, adds captions and opens a draft \
                 you can change.",
            );
        } else {
            ui.label(egui::RichText::new("New edit").text_style(theme::title()));
        }
        self.readiness_ui(ui);
        self.drop_target(ui);
        self.sample_ui(ui);
        ui.add_space(4.0);
        ui.strong("What kind of video is it?");
        egui::ComboBox::from_id_salt("new_kind")
            .width(ui.available_width().min(360.0))
            .selected_text(self.new_kind.label())
            .show_ui(ui, |ui| {
                for &kind in VideoKind::ALL.iter() {
                    ui.selectable_value(&mut self.new_kind, kind, kind.label());
                }
            });
        ui.label(recipe_summary(self.new_kind));
        ui.add_space(4.0);
        self.start_ui(ui);
        egui::CollapsingHeader::new("More options")
            .default_open(false)
            .show(ui, |ui| self.more_options(ui));
        self.inbox_ui(ui);
    }

    /// One green line when this computer has what the chosen edit needs; otherwise one row per
    /// missing thing, with the engine's own fix and a Copy button.
    fn readiness_ui(&self, ui: &mut egui::Ui) {
        let Some(result) = &self.readiness.result else {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.weak("Checking what this computer has...");
            });
            return;
        };
        // A check that crashed says nothing; the edit reports what is missing when it runs.
        let Ok(ready) = result else { return };
        let mut missing = ready.rows(self.needs_speech()).peekable();
        if missing.peek().is_none() {
            ui.colored_label(theme::OK, "Ready to edit");
        } else {
            for row in missing {
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.colored_label(theme::WARN, row);
                    if ui.small_button("Copy").clicked() {
                        ui.ctx().copy_text(row.to_owned());
                    }
                });
            }
            ui.weak("Restart VeeCut after you fix this.");
        }
        // A music video listens for lyrics too, but goes on without them.
        let listens = (cuts_on_speech(self.new_kind) || self.new_kind == VideoKind::MusicVideo)
            && !self.chose_sample();
        if listens && let Some(download) = &ready.download {
            ui.weak(download);
        }
    }

    /// The one place to add a recording: drop it anywhere on the window, or choose it. Once
    /// chosen it shows the file, its length and Change.
    fn drop_target(&mut self, ui: &mut egui::Ui) {
        let hovering = files_hovering(ui);
        let narration = self.new_kind == VideoKind::Explainer;
        let mut choose = false;
        egui::Frame::new()
            .fill(if hovering {
                theme::BG_HOVER
            } else {
                theme::BG_RAISED
            })
            .stroke(if hovering {
                egui::Stroke::new(2.0, theme::ACCENT)
            } else {
                egui::Stroke::new(1.0, theme::LINE_STRONG)
            })
            .corner_radius(theme::CARD_RADIUS)
            .inner_margin(egui::Margin::same(16))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.vertical_centered(|ui| match &self.new_source {
                    None => {
                        ui.strong(if narration {
                            "Drop your narration here"
                        } else {
                            "Drop a video here"
                        });
                        choose = ui
                            .button(if narration {
                                "Choose narration..."
                            } else {
                                "Choose a video..."
                            })
                            .clicked();
                        ui.weak("VeeCut never changes your original file.");
                    }
                    Some(path) => {
                        ui.strong(filename(path));
                        match self.chosen() {
                            None => ui.weak("Checking the video..."),
                            Some(Ok(recording)) => ui.label(format!(
                                "Length {}",
                                short_duration(recording.info.duration)
                            )),
                            Some(Err(error)) => ui.colored_label(theme::WARN, error.as_str()),
                        };
                        choose = ui.button("Change").clicked();
                    }
                });
            });
        if choose {
            self.choose_recording();
        }
    }

    fn choose_recording(&mut self) {
        let mut dialog = rfd::FileDialog::new().add_filter("Video", &MEDIA_EXTENSIONS[..5]);
        if accepts_recording(self.new_kind, InboxKind::Audio) {
            dialog = dialog.add_filter("Audio or video", &MEDIA_EXTENSIONS[..12]);
        }
        if let Some(path) = dialog.pick_file() {
            if inbox_kind(&path).is_some_and(|kind| accepts_recording(self.new_kind, kind)) {
                self.new_source = Some(path);
            } else {
                self.notice("This kind of video cannot use that recording.");
            }
        }
    }

    /// A recording to learn on, for someone without one at hand.
    fn sample_ui(&mut self, ui: &mut egui::Ui) {
        if let Some(job) = &self.sample {
            ui.horizontal_wrapped(|ui| {
                ui.spinner();
                ui.label(
                    job.lines
                        .back()
                        .map_or("Making the sample clip...", String::as_str),
                );
            });
        } else if !self.chose_sample() {
            ui.horizontal_wrapped(|ui| {
                ui.label("No video handy?");
                if ui.button("Use the sample clip").clicked() {
                    self.use_sample();
                }
            });
        }
    }

    /// Makes the sample clip on a worker thread; `poll_welcome` then chooses it.
    pub(super) fn use_sample(&mut self) {
        let workspace = self.workspace.clone();
        self.sample = Some(Job::spawn(move |progress| {
            sample::install(&workspace, progress)
        }));
    }

    /// Auto-edit and Edit by hand, with what keeps them from starting, the running edit's
    /// progress, or its failure right under the primary button.
    fn start_ui(&mut self, ui: &mut egui::Ui) {
        let auto_blocked = self.blocked(true);
        // Disabled accent text on the accent fill is unreadable, so a blocked button is unfilled.
        let button = match auto_blocked {
            None => theme::primary("Auto-edit"),
            Some(_) => egui::Button::new("Auto-edit"),
        };
        let width = ui.available_width();
        if ui
            .add_enabled(
                auto_blocked.is_none(),
                button.min_size(egui::vec2(width, 36.0)),
            )
            .clicked()
        {
            self.start_auto_edit();
        }
        if let Some(job) = &self.auto {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(format!(
                    "Auto-editing, {} so far",
                    short_duration(job.started.elapsed().as_secs_f64())
                ));
            });
            for line in &job.lines {
                ui.weak(line);
            }
        } else {
            if let Some(error) = &self.auto_error {
                error_box(ui, error);
            }
            match auto_blocked {
                Some(reason) => {
                    ui.label(reason);
                }
                None if self.auto_error.is_none() => {
                    ui.weak(
                        "Auto-edit opens a draft in the editor. Longer recordings take more time.",
                    );
                }
                None => {}
            }
        }
        if ui
            .add_enabled(
                self.blocked(false).is_none(),
                egui::Button::new("Edit by hand instead"),
            )
            .on_hover_text("Opens the whole recording without automatic cuts or captions.")
            .clicked()
        {
            if let Err(error) = self.create_project() {
                self.notice(format!("Could not start the edit: {error:#}"));
            }
        }
    }

    /// What keeps an edit from starting, as the next thing to do. `auto` adds what only
    /// Auto-edit needs: speech to text and a recording with sound.
    pub(super) fn blocked(&self, auto: bool) -> Option<&'static str> {
        if self.auto.is_some() {
            return Some("Auto-edit is running.");
        }
        if self.inbox_copy.is_some() {
            return Some("Wait for the files to finish copying.");
        }
        if self.sample.is_some() {
            return Some("Wait for the sample clip.");
        }
        let Some(ready) = &self.readiness.result else {
            return Some("Checking what this computer has...");
        };
        let ready = ready.as_ref().ok();
        if ready.is_some_and(|ready| !ready.tools.is_empty()) {
            return Some("Install what is missing above, then restart VeeCut.");
        }
        let Some(source) = &self.new_source else {
            return Some(if self.new_kind == VideoKind::Explainer {
                "Choose your narration first."
            } else {
                "Choose a video first."
            });
        };
        if inbox_kind(source).is_some_and(|kind| !accepts_recording(self.new_kind, kind)) {
            return Some("This kind of video cannot use this file. Choose another file or kind.");
        }
        if let Some(Err(_)) = self.chosen() {
            return Some("VeeCut cannot read this file. Choose another one.");
        }
        if self.new_name.trim().is_empty() {
            return Some("Name your project under More options first.");
        }
        if !auto {
            return None;
        }
        if self.needs_speech() && ready.is_some_and(|ready| ready.speech.is_some()) {
            return Some("Set up speech to text as shown above, or use Edit by hand instead.");
        }
        match self.chosen() {
            Some(Ok(recording)) => recording_problem(self.new_kind, &recording.info),
            _ => Some("Checking the video..."),
        }
    }

    /// What probing the chosen recording found, once it has finished.
    fn chosen(&self) -> Option<&Result<Recording, String>> {
        self.probe
            .as_ref()
            .filter(|(path, _)| self.new_source.as_ref() == Some(path))
            .and_then(|(_, job)| job.result.as_ref())
    }

    pub(super) fn chose_sample(&self) -> bool {
        matches!(self.chosen(), Some(Ok(recording)) if recording.sample)
    }

    /// Whether Auto-edit will turn the chosen recording's speech into words. The sample brings
    /// its own.
    fn needs_speech(&self) -> bool {
        cuts_on_speech(self.new_kind) && !self.chose_sample()
    }

    fn more_options(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label("Size");
            canvas_combo(ui, "new_canvas", &mut self.new_canvas);
            ui.label("Style");
            let chosen = self.new_skill.clone();
            egui::ComboBox::from_id_salt("new_skill")
                .selected_text(
                    self.new_skill
                        .as_deref()
                        .map_or_else(|| "No style".into(), style_title),
                )
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.new_skill, None, "No style");
                    for skill in self.services.look_skills() {
                        ui.selectable_value(
                            &mut self.new_skill,
                            Some(skill.name.clone()),
                            style_title(&skill.name),
                        );
                    }
                });
            if self.new_skill != chosen {
                self.new_style_kinds = self.style_kinds();
            }
        });
        // A style never changes the kind by itself; it offers the kind it was made for.
        if let Some(kind) = style_offer(self.new_kind, &self.new_style_kinds) {
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("This style is made for {}.", kind.label()));
                if ui.button("Switch to that kind").clicked() {
                    self.new_kind = kind;
                }
            });
        }
        ui.horizontal(|ui| {
            ui.label("Project name");
            if ui.text_edit_singleline(&mut self.new_name).changed() {
                self.name_auto = false;
            }
        });
        if matches!(self.new_kind, VideoKind::Documentary | VideoKind::Explainer) {
            ui.separator();
            self.recipe_options(ui);
        }
    }

    /// The kinds the chosen style says it suits, best first.
    fn style_kinds(&self) -> Vec<VideoKind> {
        self.new_skill
            .as_deref()
            .and_then(|name| self.services.look_skills().find(|skill| skill.name == name))
            .and_then(|skill| look::load(&skill.dir).ok())
            .map(|pack| pack.kinds)
            .unwrap_or_default()
    }

    fn inbox_ui(&mut self, ui: &mut egui::Ui) {
        // A lone chosen recording is already on the drop target.
        if self
            .inbox
            .iter()
            .all(|(path, _)| self.new_source.as_ref() == Some(path))
        {
            return;
        }
        let explainer = self.new_kind == VideoKind::Explainer;
        let pictures = explainer || self.new_kind == VideoKind::Documentary;
        let mut hidden_pictures = 0;
        ui.horizontal(|ui| {
            ui.strong("Your files");
            if ui.button("Refresh").clicked() {
                self.inbox = inbox_files(&self.workspace);
            }
        });
        let mut shown = false;
        egui::ScrollArea::vertical()
            .id_salt("welcome_inbox")
            .max_height(126.0)
            .show(ui, |ui| {
                for (path, kind) in &self.inbox {
                    let kind = *kind;
                    let recording = accepts_recording(self.new_kind, kind);
                    if !recording && !(pictures && kind == InboxKind::Image) {
                        hidden_pictures += usize::from(kind == InboxKind::Image);
                        continue;
                    }
                    shown = true;
                    ui.horizontal_wrapped(|ui| {
                        ui.label(filename(path));
                        if recording {
                            let selected = self.new_source.as_ref() == Some(path);
                            let label = if selected {
                                "Selected"
                            } else if explainer {
                                "Use as narration"
                            } else {
                                "Use as recording"
                            };
                            if ui
                                .add_enabled(!selected, egui::Button::new(label))
                                .on_disabled_hover_text("This is already your recording.")
                                .clicked()
                            {
                                self.new_source = Some(path.clone());
                            }
                        }
                        if pictures && kind != InboxKind::Audio {
                            let already_added = self.new_broll.contains(path);
                            if ui
                                .add_enabled(
                                    !already_added,
                                    egui::Button::new(if kind == InboxKind::Image {
                                        "Add as picture"
                                    } else {
                                        "Add as footage"
                                    }),
                                )
                                .on_disabled_hover_text("Already in the edit's visuals.")
                                .clicked()
                            {
                                self.new_broll.push(path.clone());
                            }
                        }
                        if explainer && kind == InboxKind::Audio {
                            let selected = self.new_music.as_ref() == Some(path);
                            if ui
                                .add_enabled(!selected, egui::Button::new("Use as music"))
                                .on_disabled_hover_text("This is already your music.")
                                .clicked()
                            {
                                self.new_music = Some(path.clone());
                            }
                        }
                    });
                }
            });
        if !shown {
            ui.weak("No recordings in the inbox for this kind of video.");
        }
        if hidden_pictures > 0 {
            let noun = if hidden_pictures == 1 {
                "picture"
            } else {
                "pictures"
            };
            ui.weak(format!("{hidden_pictures} {noun} not used by this kind"));
        }
    }

    fn recipe_options(&mut self, ui: &mut egui::Ui) {
        let ordered = self.new_kind == VideoKind::Explainer;
        if !ordered {
            ui.checkbox(&mut self.new_find, "Find free footage online");
        }
        ui.label(if ordered {
            "Pictures and footage in playback order"
        } else {
            "Extra footage"
        });
        if ui.button("Choose videos or pictures...").clicked() {
            if let Some(paths) = rfd::FileDialog::new()
                .add_filter(
                    "Videos and pictures",
                    &[
                        "mp4", "mov", "mkv", "webm", "m4v", "png", "jpg", "jpeg", "webp",
                    ],
                )
                .pick_files()
            {
                self.new_broll.extend(paths);
            }
        }
        let mut remove = None;
        let mut reorder = None;
        for (index, path) in self.new_broll.iter().enumerate() {
            ui.horizontal_wrapped(|ui| {
                ui.label(if ordered {
                    format!("{}. {}", index + 1, filename(path))
                } else {
                    filename(path)
                });
                if ordered {
                    if ui
                        .add_enabled(index > 0, egui::Button::new("Up").small())
                        .on_disabled_hover_text("Already first.")
                        .clicked()
                    {
                        reorder = Some((index, index - 1));
                    }
                    if ui
                        .add_enabled(
                            index + 1 < self.new_broll.len(),
                            egui::Button::new("Down").small(),
                        )
                        .on_disabled_hover_text("Already last.")
                        .clicked()
                    {
                        reorder = Some((index, index + 1));
                    }
                }
                if ui.small_button("Remove").clicked() {
                    remove = Some(index);
                }
            });
        }
        if let Some(index) = remove {
            self.new_broll.remove(index);
        } else if let Some((from, to)) = reorder {
            self.new_broll.swap(from, to);
        }
        if ordered {
            ui.label("Music (optional)");
            if ui.button("Choose music...").clicked() {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("Audio", &MEDIA_EXTENSIONS[5..12])
                    .pick_file()
                {
                    self.new_music = Some(path);
                }
            }
            if let Some(path) = &self.new_music {
                if ui
                    .horizontal_wrapped(|ui| {
                        ui.label(filename(path));
                        ui.small_button("Remove music").clicked()
                    })
                    .inner
                {
                    self.new_music = None;
                }
            }
            ui.label("Picture movement");
            egui::ComboBox::from_id_salt("new_motion")
                .selected_text(self.new_motion.map_or("Automatic", |motion| motion.label()))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.new_motion, None, "Automatic");
                    for motion in ExplainerMotion::ALL {
                        ui.selectable_value(&mut self.new_motion, Some(motion), motion.label());
                    }
                });
        }
    }

    pub(super) fn poll_inbox_copy(&mut self) {
        let Some(rx) = &self.inbox_copy else { return };
        let result = match rx.try_recv() {
            Ok(copies) => Ok(copies),
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err("Copying stopped before the files reached the inbox.")
            }
        };
        self.inbox_copy = None;
        self.inbox = inbox_files(&self.workspace);
        match result {
            Ok(copies) => {
                let mut copied = false;
                for copy in copies {
                    match copy {
                        Ok((destination, kind)) => {
                            copied = true;
                            // A dropped recording of one's own also replaces the sample.
                            if (self.new_source.is_none() || self.chose_sample())
                                && accepts_recording(self.new_kind, kind)
                            {
                                self.new_source = Some(destination);
                            }
                        }
                        Err(error) => self.notice(error),
                    }
                }
                if copied {
                    self.post_status(StatusKind::Success, "Files are in the inbox.");
                }
            }
            Err(message) => self.notice(message),
        }
    }

    fn create_project(&mut self) -> Result<()> {
        let source = self.new_source.as_ref().context("choose a recording")?;
        let (dir, mut project) = self.workspace.create_project(
            self.new_name.trim(),
            self.new_kind,
            self.new_canvas.clone(),
        )?;
        let asset = self
            .workspace
            .add_asset(&mut project, &dir, source, AssetRole::Source)?;
        ops::apply(&mut project, &add_clip(asset, 0.0))?;
        if let Some(name) = &self.new_skill {
            let skill = self
                .services
                .look_skills()
                .find(|skill| &skill.name == name)
                .with_context(|| {
                    format!("the {} style is no longer installed", style_title(name))
                })?;
            look::apply(
                &self.workspace,
                &mut project,
                &dir,
                &skill.dir,
                &look::ApplyInput::default(),
            )?;
        }
        self.workspace.save_project(&dir, &project)?;
        self.open_project(dir)
    }

    /// Runs the recipe for the chosen kind on a worker thread; `poll_welcome` opens the result.
    pub(super) fn start_auto_edit(&mut self) {
        let Some(source) = self.new_source.clone() else {
            return;
        };
        let mut request = EditRequest::new(self.new_kind);
        request.sources = vec![source];
        request.canvas = Some(self.new_canvas.clone());
        request.skill = self.new_skill.clone();
        request.name = Some(self.new_name.trim().to_string());
        if self.new_kind == VideoKind::Documentary {
            request.find = self.new_find;
        }
        if matches!(self.new_kind, VideoKind::Documentary | VideoKind::Explainer) {
            request.broll = self.new_broll.clone();
        }
        if self.new_kind == VideoKind::Explainer {
            request.music = self.new_music.clone();
            request.motion = self.new_motion;
        }
        // The editor previews in place; render from Export when the edit looks right.
        request.render = false;
        let workspace = self.workspace.clone();
        self.auto_error = None;
        self.new_projects.clear();
        self.auto = Some(Job::spawn(move |progress| {
            recipes::edit(&workspace, &request, progress)
        }));
    }

    /// Collects the welcome screen's background work: the readiness check, the chosen
    /// recording's probe, the sample clip and a running auto-edit.
    pub(super) fn poll_welcome(&mut self) {
        self.readiness.poll();
        self.follow_source();
        if let Some((_, job)) = &mut self.probe {
            job.poll();
        }
        if let Some(result) = self.sample.as_mut().and_then(Job::finished) {
            self.sample = None;
            match result {
                Ok(path) => {
                    self.inbox = inbox_files(&self.workspace);
                    self.new_source = Some(path);
                }
                Err(error) => self.notice(format!("Could not make the sample clip: {error}")),
            }
        }
        if let Some(result) = self.auto.as_mut().and_then(Job::finished) {
            self.auto = None;
            self.finish_auto_edit(result);
        }
    }

    /// Probes a newly chosen recording off the UI thread, and names the project after it unless
    /// the person typed a name. The last failure was about the old choice, so it goes.
    fn follow_source(&mut self) {
        if self.probe.as_ref().map(|(path, _)| path) == self.new_source.as_ref() {
            return;
        }
        self.auto_error = None;
        self.probe = None;
        if let Some(path) = self.new_source.clone() {
            if self.name_auto {
                self.new_name = project_name(&path);
            }
            let file = path.clone();
            self.probe = Some((
                path,
                Job::spawn(move |_| {
                    let info = media::probe(&file)?;
                    Ok(Recording {
                        sample: sample::is_sample(&file),
                        info,
                    })
                }),
            ));
        }
    }

    /// Saves the receipt with the draft and opens it, or lists every clip the run made.
    fn finish_auto_edit(&mut self, result: Result<EditReport, String>) {
        let report = match result {
            Ok(report) => report,
            Err(error) => {
                self.auto_error = Some(format!("Auto-edit failed: {error}"));
                return;
            }
        };
        // The receipt goes with the first project, where review lines have always gone.
        if let Some(dir) = report.projects.first()
            && let Err(error) = store_report(&self.workspace, dir, &report.summary, &report.review)
        {
            self.notice(format!(
                "Could not save what VeeCut did with the draft: {error:#}"
            ));
        }
        self.refresh_projects();
        match report.projects.as_slice() {
            [] => {}
            [dir] => match self.open_project(dir.clone()) {
                // The guide leads with watching; its next step brings up what to review.
                Ok(()) if self.guide.on => {
                    self.post_status(StatusKind::Success, "Draft ready. Press Play to watch it.");
                }
                Ok(()) if report.review.is_empty() => {
                    self.post_status(StatusKind::Success, "Draft ready.");
                }
                Ok(()) => self.post_status(
                    StatusKind::Warning,
                    "Draft ready. Check Needs review in the Inspector.",
                ),
                Err(error) => self.notice(format!("Could not open the draft: {error:#}")),
            },
            several => {
                self.new_projects = several.iter().cloned().collect();
                self.post_status(StatusKind::Success, format!("Made {} clips", several.len()));
            }
        }
    }
}

pub(super) fn project_cards(workspace: &Workspace) -> Result<Vec<ProjectCard>> {
    Ok(workspace
        .list_projects()?
        .into_iter()
        .map(|(slug, path)| {
            let file = path.join(PROJECT_FILE);
            let project = Project::load(&file).ok();
            let duration = project.as_ref().map_or(0.0, Project::duration);
            let kind = project.as_ref().map(|project| project.kind);
            ProjectCard {
                path,
                name: project.map_or(slug, |project| project.name),
                kind,
                duration,
                modified: mtime(&file),
                thumbnail: if duration > 0.0 {
                    Thumbnail::Pending
                } else {
                    Thumbnail::Unavailable
                },
            }
        })
        .collect())
}

fn edited_label(elapsed: Option<Duration>) -> String {
    let Some(minutes) = elapsed.map(|elapsed| elapsed.as_secs() / 60) else {
        return "Last edit unknown".into();
    };
    let hours = minutes / 60;
    let days = hours / 24;
    match (minutes, hours, days) {
        (0, _, _) => "Edited just now".into(),
        (_, 0, _) => format!("Edited {minutes} min ago"),
        (_, _, 0) => format!("Edited {hours} h ago"),
        (_, _, 1) => "Edited yesterday".into(),
        (_, _, 2..=13) => format!("Edited {days} days ago"),
        _ => format!("Edited {} weeks ago", days / 7),
    }
}

fn recipe_summary(kind: VideoKind) -> &'static str {
    match kind {
        VideoKind::TalkingHeadShort => {
            "Cuts pauses and retakes, adds punch-ins, a hook and captions."
        }
        VideoKind::TalkingHeadLong => "Cuts naturally, adds occasional punch-ins and captions.",
        VideoKind::Tutorial => "Speeds up long silences and keeps captions low on the screen.",
        VideoKind::Podcast => {
            "Adds gentle punch-ins or syncs several cameras and cuts to the speaker."
        }
        VideoKind::Clips => "Finds strong moments and turns each into a short vertical video.",
        VideoKind::Vlog => "Cuts footage to the beat and adds movement to pictures.",
        VideoKind::Explainer => {
            "Pairs pictures and footage with narration, or uses large captions on their own."
        }
        VideoKind::Promo => "Times your copy to the beat and ends with a call to action.",
        VideoKind::MusicVideo => "Cuts footage to the beat and can add lyrics.",
        VideoKind::Documentary => {
            "Cuts between the speaker and found footage, with captions and sound effects."
        }
    }
}

pub(super) fn accepts_recording(kind: VideoKind, file: InboxKind) -> bool {
    match file {
        InboxKind::Video => true,
        InboxKind::Image => false,
        InboxKind::Audio => matches!(
            kind,
            VideoKind::Explainer | VideoKind::Vlog | VideoKind::Promo | VideoKind::MusicVideo
        ),
    }
}

/// Recipes that cut on the words in the recording, so they need speech to text and a recording
/// with sound. The beat recipes cut to music instead.
fn cuts_on_speech(kind: VideoKind) -> bool {
    !matches!(
        kind,
        VideoKind::Vlog | VideoKind::Promo | VideoKind::MusicVideo
    )
}

/// Why the recipe for `kind` cannot use this recording, when it cannot.
fn recording_problem(kind: VideoKind, info: &media::MediaInfo) -> Option<&'static str> {
    (cuts_on_speech(kind) && !info.has_audio)
        .then_some("This video has no sound. Choose another video, or use Edit by hand instead.")
}

/// The kind a style offers to switch to: its first suited kind, unless it suits the chosen one.
fn style_offer(kind: VideoKind, suited: &[VideoKind]) -> Option<VideoKind> {
    suited.first().copied().filter(|_| !suited.contains(&kind))
}

/// A project name from a file name: "first_take-2.mp4" becomes "first take 2".
fn project_name(path: &Path) -> String {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let words: Vec<_> = stem
        .split(['_', '-', '.', ' '])
        .filter(|word| !word.is_empty())
        .collect();
    if words.is_empty() {
        "My edit".into()
    } else {
        words.join(" ")
    }
}

/// A failure in full, wrapped, with a button that copies it.
fn error_box(ui: &mut egui::Ui, error: &str) {
    ui.colored_label(theme::BAD, error);
    if ui.small_button("Copy").clicked() {
        ui.ctx().copy_text(error.to_owned());
    }
}

pub(super) fn canvas_combo(ui: &mut egui::Ui, id: &str, canvas: &mut Canvas) -> bool {
    let mut changed = false;
    egui::ComboBox::from_id_salt(id)
        .width(52.0)
        .selected_text(canvas.aspect_name())
        .show_ui(ui, |ui| {
            for aspect in ["9:16", "16:9", "4:5", "1:1"] {
                if ui
                    .selectable_label(canvas.aspect_name() == aspect, aspect)
                    .clicked()
                {
                    let fps = canvas.fps;
                    let background = canvas.background;
                    *canvas = Canvas::from_aspect(aspect).expect("listed aspect");
                    canvas.fps = fps;
                    canvas.background = background;
                    changed = true;
                }
            }
        });
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_card_age_is_readable() {
        let label = |seconds| edited_label(Some(Duration::from_secs(seconds)));
        assert_eq!(label(59), "Edited just now");
        assert_eq!(label(60), "Edited 1 min ago");
        assert_eq!(label(86_400), "Edited yesterday");
        assert_eq!(label(1_209_600), "Edited 2 weeks ago");
    }

    #[test]
    fn readiness_lists_only_what_is_missing_with_the_engines_fix() {
        let found = || Ok(PathBuf::from("/opt/homebrew/bin/ffmpeg"));
        let groq = "groq: GROQ_API_KEY is not set".to_string();
        let local = |state: &str| format!("local: {state} (used by default)");
        let installed = local("ready (large-v3-turbo at /models/ggml.bin)");

        let ready = Readiness::new(found(), found(), &[groq.clone(), installed.clone()], "auto");
        assert_eq!(ready.rows(true).count(), 0);
        assert_eq!(ready.download, None);

        let fix = "ffmpeg is not installed. Install it (macOS: brew install ffmpeg, Windows: \
                   winget install Gyan.FFmpeg, Linux: your package manager), or set VEECUT_FFMPEG \
                   to its path.";
        let ready = Readiness::new(
            Err(anyhow::anyhow!(fix)),
            found(),
            &[groq.clone(), installed.clone()],
            "auto",
        );
        assert_eq!(ready.rows(false).collect::<Vec<_>>(), [fix]);

        // Speech to text is a row only for edits that use it.
        let whisperless = local("this VeeCut was built without whisper.cpp; use Groq instead");
        let ready = Readiness::new(found(), found(), &[groq.clone(), whisperless], "auto");
        assert_eq!(ready.rows(false).count(), 0);
        assert_eq!(ready.rows(true).count(), 1);

        // A model still to download is no row, but is said before starting.
        let pending =
            local("ready; the large-v3-turbo model (about 574 MB) downloads to /m on first use");
        let ready = Readiness::new(found(), found(), &[groq.clone(), pending], "auto");
        assert_eq!(ready.rows(true).count(), 0);
        assert!(
            ready
                .download
                .is_some_and(|line| line.contains("(about 574 MB)"))
        );

        // A provider named in config.toml is the one that has to work.
        let ready = Readiness::new(found(), found(), &[groq, installed], "groq");
        assert_eq!(ready.rows(true).count(), 1);
    }

    #[test]
    fn a_silent_video_is_refused_only_by_kinds_that_cut_on_speech() {
        let silent = media::MediaInfo {
            kind: AssetKind::Video,
            duration: 12.0,
            width: 1080,
            height: 1920,
            fps: 30.0,
            has_video: true,
            has_audio: false,
            audio_channels: 0,
            audio_rate: 0,
        };
        let voiced = media::MediaInfo {
            has_audio: true,
            audio_channels: 1,
            audio_rate: 48_000,
            ..silent.clone()
        };
        let refused = [
            (VideoKind::TalkingHeadShort, true),
            (VideoKind::TalkingHeadLong, true),
            (VideoKind::Tutorial, true),
            (VideoKind::Podcast, true),
            (VideoKind::Clips, true),
            (VideoKind::Explainer, true),
            (VideoKind::Documentary, true),
            (VideoKind::Vlog, false),
            (VideoKind::Promo, false),
            (VideoKind::MusicVideo, false),
        ];
        assert_eq!(refused.len(), VideoKind::ALL.len());
        for (kind, refuses) in refused {
            assert_eq!(
                recording_problem(kind, &silent).is_some(),
                refuses,
                "{kind}"
            );
            assert_eq!(recording_problem(kind, &voiced), None, "{kind}");
        }
    }

    #[test]
    fn a_style_keeps_the_chosen_kind_and_offers_its_own() {
        let suited = [VideoKind::Vlog, VideoKind::Promo];
        assert_eq!(
            style_offer(VideoKind::Tutorial, &suited),
            Some(VideoKind::Vlog)
        );
        assert_eq!(style_offer(VideoKind::Promo, &suited), None);
        assert_eq!(style_offer(VideoKind::Tutorial, &[]), None);
    }
}
