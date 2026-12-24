//! The welcome screen, shown when no project is open: project cards, the new-edit form and the
//! inbox. The form is the guide's first two steps: add a recording, then let VeeCut make the
//! first cut.
use std::collections::VecDeque;

use anyhow::ensure;

use veecut_engine::{
    config::{self, Config},
    generate,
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
    has_style_parts: bool,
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
    cancel: generate::Stop,
    /// 0..1 from the latest `NN%` progress line.
    fraction: f32,
    /// Keeps a capture preview open so the wait stays on screen.
    _hold: Option<mpsc::Sender<Message<T>>>,
}

enum Message<T> {
    Line(String),
    Done(Result<T, String>),
}

impl<T: Send + 'static> Job<T> {
    pub(super) fn spawn(
        work: impl FnOnce(&mut dyn FnMut(&str)) -> Result<T> + Send + 'static,
    ) -> Self {
        Self::spawn_cancellable(move |progress, _| work(progress))
    }

    /// Runs `work` with the flag Cancel sets, so it can check it between progress lines.
    pub(super) fn spawn_cancellable(
        work: impl FnOnce(&mut dyn FnMut(&str), &generate::Stop) -> Result<T> + Send + 'static,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        let cancel = generate::Stop::default();
        let flag = cancel.clone();
        thread::spawn(move || {
            let lines = tx.clone();
            let result = work(
                &mut |line: &str| {
                    let _ = lines.send(Message::Line(line.to_owned()));
                    crate::wake();
                },
                &flag,
            )
            .map_err(|error| format!("{error:#}"));
            let _ = tx.send(Message::Done(result));
            crate::wake();
        });
        Job {
            rx,
            lines: VecDeque::new(),
            started: Instant::now(),
            result: None,
            cancel,
            fraction: 0.0,
            _hold: None,
        }
    }

    /// A still wait for the capture hook: bar at 40%, Cancel, no worker.
    fn shown_wait() -> Self {
        let (tx, rx) = mpsc::channel();
        let mut lines = VecDeque::new();
        lines.push_back("Transcribing recording.mp4".into());
        lines.push_back("Model download 40%".into());
        Job {
            rx,
            lines,
            started: Instant::now(),
            result: None,
            cancel: generate::Stop::default(),
            fraction: line_fraction("Model download 40%").unwrap_or(0.0),
            _hold: Some(tx),
        }
    }

    fn cancel(&self) {
        self.cancel.stop();
    }

    pub(super) fn cancelling(&self) -> bool {
        self.cancel.is_stopped()
    }

    /// How far the work is, from its own words, with Cancel.
    pub(super) fn show(&self, ui: &mut egui::Ui, doing: &str) {
        let cancelling = self.cancelling();
        ui.label(format!(
            "{}, {} so far",
            if cancelling { "Cancelling" } else { doing },
            short_duration(self.started.elapsed().as_secs_f64())
        ));
        let latest = self.lines.back().map_or("Starting", String::as_str);
        ui.add(
            egui::ProgressBar::new(self.fraction)
                .show_percentage()
                .text(latest),
        );
        if ui
            .add_enabled(!cancelling, egui::Button::new("Cancel"))
            .clicked()
        {
            self.cancel();
        }
    }

    /// Collects new progress lines and, once the work has ended, its result.
    pub(super) fn poll(&mut self) {
        loop {
            match self.rx.try_recv() {
                Ok(Message::Line(line)) => {
                    if let Some(fraction) = line_fraction(&line) {
                        self.fraction = fraction;
                    }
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
    pub(super) fn finished(&mut self) -> Option<Result<T, String>> {
        self.poll();
        self.result.take()
    }
}

/// Latest `NN%` in a progress line, as 0..1.
fn line_fraction(line: &str) -> Option<f32> {
    let (head, _) = line.rsplit_once('%')?;
    let digits: String = head
        .chars()
        .rev()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    if digits.is_empty() {
        return None;
    }
    let n: u32 = digits.chars().rev().collect::<String>().parse().ok()?;
    (n <= 100).then_some(n as f32 / 100.0)
}

/// What Auto-edit needs that this computer lacks, from the engine's own checks.
pub(super) struct Readiness {
    /// Missing programs, each as the engine's fix.
    tools: Vec<String>,
    /// Why speech to text cannot run, when it cannot.
    pub(super) speech: Option<String>,
    /// Said before starting when the first transcription downloads a speech model.
    pub(super) download: Option<String>,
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
                    "The first time, VeeCut downloads a speech model{size}, so it takes longer."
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

/// New-edit choices and free price checks. No Higgsfield work starts until this form is shown.
#[derive(Default)]
pub(super) struct PictureSetup {
    copy: String,
    selected: bool,
    inputs: Option<PictureInputs>,
    generation: u64,
    job: Option<(u64, Job<PictureCheck>)>,
    result: Option<Result<PictureCheck, String>>,
}

#[derive(Clone, Debug, PartialEq)]
struct PictureInputs {
    kind: VideoKind,
    source: Option<PathBuf>,
    recording: Option<(f64, bool)>,
    visuals: Vec<PathBuf>,
    canvas: Canvas,
    copy: String,
    find: bool,
    music: Option<PathBuf>,
    motion: Option<ExplainerMotion>,
    skill: Option<String>,
    name: String,
}

impl PictureInputs {
    fn matches(&self, studio: &Studio) -> bool {
        self.kind == studio.new_kind
            && self.source == studio.new_source
            && self.recording == studio.picture_recording()
            && self.visuals == studio.new_broll
            && self.canvas == studio.new_canvas
            && self.copy == studio.new_pictures.copy
            && self.find == studio.new_find
            && self.music == studio.new_music
            && self.motion == studio.new_motion
            && self.skill == studio.new_skill
            && self.name == studio.new_name
    }

    fn count(&self) -> Option<usize> {
        let (duration, has_video) = self.recording?;
        Some(picture_count(
            self.kind,
            &self.copy,
            duration,
            self.visuals.len(),
            has_video,
        ))
    }
}

struct PictureCheck {
    readiness: generate::Readiness,
    estimate: Option<Result<PictureEstimate, String>>,
}

impl PictureCheck {
    fn check(canvas: &Canvas, count: Option<usize>) -> Self {
        let hf = generate::Higgsfield::find();
        let readiness = hf
            .as_ref()
            .map_or(generate::Readiness::NotInstalled, |hf| hf.status());
        let estimate = match (&hf, &readiness, count) {
            (Some(hf), generate::Readiness::Ready { credits, .. }, Some(count)) => {
                let estimate = || -> Result<PictureEstimate> {
                    let limits = Config::load()?.higgsfield_limits();
                    let remaining =
                        (limits.per_day - generate::spent_today(&config::home())).max(0.0);
                    PictureEstimate::new(
                        count,
                        generate::picture_estimate(hf, canvas)?,
                        *credits,
                        remaining,
                        &limits,
                    )
                };
                Some(estimate().map_err(|error| format!("{error:#}")))
            }
            _ => None,
        };
        Self {
            readiness,
            estimate,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct PictureEstimate {
    count: usize,
    credits: f64,
    cap: f64,
}

impl PictureEstimate {
    fn new(
        count: usize,
        unit: f64,
        balance: f64,
        remaining: f64,
        limits: &generate::Limits,
    ) -> Result<Self> {
        ensure!(
            [unit, balance, remaining, limits.per_job, limits.per_day]
                .iter()
                .all(|value| value.is_finite() && *value >= 0.0),
            "Cannot estimate pictures with an invalid price, balance or credit limit."
        );
        ensure!(
            unit <= limits.per_job,
            "One picture costs {unit:.2} credits, above your {:.2} per-job limit. \
             Change Higgsfield limits in Generate settings or ~/.veecut/config.toml.",
            limits.per_job
        );
        let credits = count as f64 * unit;
        ensure!(credits.is_finite(), "The picture estimate is too large.");
        ensure!(
            credits <= remaining && credits <= balance,
            "About {count} pictures cost {credits:.2} credits; you have {balance:.2}, \
             with {remaining:.2} left today. Reduce the edit or change your limits."
        );
        Ok(Self {
            count,
            credits,
            cap: (credits * 1.5).min(remaining).min(balance),
        })
    }
}

impl PictureSetup {
    fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.selected = false;
        self.result = None;
    }

    fn set_inputs(&mut self, inputs: Option<PictureInputs>) {
        if self.inputs != inputs {
            self.invalidate();
            self.inputs = inputs;
        }
    }

    fn poll(&mut self) {
        let Some((generation, job)) = &mut self.job else {
            return;
        };
        if let Some(result) = job.finished() {
            if *generation == self.generation {
                self.result = Some(result);
            }
            self.job = None;
        }
    }

    fn estimate(&self) -> Option<&PictureEstimate> {
        self.result
            .as_ref()?
            .as_ref()
            .ok()?
            .estimate
            .as_ref()?
            .as_ref()
            .ok()
    }
}

fn supports_pictures(kind: VideoKind) -> bool {
    matches!(
        kind,
        VideoKind::Explainer | VideoKind::Promo | VideoKind::MusicVideo | VideoKind::Documentary
    )
}

fn picture_count(
    kind: VideoKind,
    copy: &str,
    duration: f64,
    visuals: usize,
    source_has_video: bool,
) -> usize {
    if !supports_pictures(kind) {
        return 0;
    }
    let beat = matches!(kind, VideoKind::Promo | VideoKind::MusicVideo);
    if beat && (source_has_video || visuals > 0) {
        return 0;
    }
    let lines = if beat {
        copy.lines().filter(|line| !line.trim().is_empty()).count()
    } else {
        0
    };
    // An estimate only: narration averages one sentence per four seconds. Actual lines are
    // quoted before any picture is created, and must fit the accepted hard cap.
    let count = if lines > 0 {
        lines
    } else if duration.is_finite() && duration > 0.0 {
        (duration / 4.0).ceil() as usize
    } else {
        0
    };
    count.saturating_sub(visuals)
}

fn approve_pictures(cap: Option<f64>, quote: &generate::PictureQuote) -> Result<f64> {
    let cap = cap.context("Picture generation was not approved for this edit.")?;
    ensure!(
        [cap, quote.credits, quote.balance, quote.remaining_today]
            .iter()
            .all(|value| value.is_finite() && *value >= 0.0),
        "Cannot approve pictures with an invalid quote or credit limit."
    );
    ensure!(
        quote.credits <= cap,
        "{} pictures cost {:.2} credits, above the {:.2}-credit maximum you accepted. \
         No pictures were made. Check the estimate again before starting.",
        quote.count,
        quote.credits,
        cap
    );
    ensure!(
        quote.credits <= quote.balance && quote.credits <= quote.remaining_today,
        "Pictures cost {:.2} credits; you now have {:.2}, with {:.2} left today. \
         No pictures were made.",
        quote.credits,
        quote.balance,
        quote.remaining_today
    );
    Ok(quote.credits)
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
                                    self.windows_ui(ui);
                                });
                            });
                        });
                    } else {
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new("Your editing workspace")
                                    .text_style(theme::title()),
                            );
                            self.windows_ui(ui);
                        });
                        ui.separator();
                        let gap = ui.spacing().item_spacing.x;
                        let width = ((ui.available_width() - gap) / 2.0).max(1.0);
                        let height = ui.available_height();
                        // Min, not columns(): justified columns stretch every button into a bar.
                        ui.horizontal_top(|ui| {
                            ui.allocate_ui_with_layout(
                                egui::vec2(width, height),
                                egui::Layout::top_down(egui::Align::Min),
                                |ui| {
                                    ui.set_min_width(width);
                                    ui.set_max_width(width);
                                    self.projects_ui(ui);
                                },
                            );
                            ui.allocate_ui_with_layout(
                                egui::vec2(width, height),
                                egui::Layout::top_down(egui::Align::Min),
                                |ui| {
                                    ui.set_min_width(width);
                                    ui.set_max_width(width);
                                    self.new_edit_ui(ui, false);
                                },
                            );
                        });
                    }
                });
            });
    }

    fn windows_ui(&mut self, ui: &mut egui::Ui) {
        if ui.button("Manage skills").clicked() {
            self.services.open_manage_skills();
        }
        if ui.button("Connections").clicked() {
            self.services.open_connections(None);
        }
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
        let mut copy = None;
        let mut reveal = None;
        let mut rename = None;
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
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text("Click to open. Right-click to copy it or show its folder.");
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
                    response.context_menu(|ui| {
                        if ui.button("Open").clicked() {
                            open = Some(card.path.clone());
                            ui.close();
                        }
                        if ui
                            .button("Make a copy")
                            .on_hover_text("A new project with the same edit, for another version or shape. Media is not duplicated.")
                            .clicked()
                        {
                            copy = Some((card.path.clone(), false));
                            ui.close();
                        }
                        if card.has_style_parts && ui
                            .button("Copy for older editors")
                            .on_hover_text("Keep the edit and media. Leave the history of individual style parts out of the copy so editors that read project format 3 can open it.")
                            .clicked()
                        {
                            copy = Some((card.path.clone(), true));
                            ui.close();
                        }
                        if ui.button("Show in folder").clicked() {
                            reveal = Some(card.path.join(PROJECT_FILE));
                            ui.close();
                        }
                        ui.separator();
                        // The draft name lives in egui memory while the menu is open.
                        let id = egui::Id::unique(("rename_project", &card.path));
                        let mut draft = ui
                            .data(|data| data.get_temp::<String>(id))
                            .unwrap_or_else(|| card.name.clone());
                        let field = ui.add(
                            egui::TextEdit::singleline(&mut draft)
                                .hint_text("New name")
                                .desired_width(180.0),
                        );
                        let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        let name = draft.trim().to_owned();
                        ui.data_mut(|data| data.insert_temp(id, draft));
                        if (ui
                            .add_enabled(!name.is_empty() && name != card.name, egui::Button::new("Rename"))
                            .clicked()
                            || enter)
                            && !name.is_empty()
                            && name != card.name
                        {
                            rename = Some((card.path.clone(), name));
                            ui.data_mut(|data| data.remove::<String>(id));
                            ui.close();
                        }
                    });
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
        if let Some((path, for_v3)) = copy {
            let result = if for_v3 {
                self.workspace.copy_project_for_v3(&path, "")
            } else {
                self.workspace.copy_project(&path, "")
            };
            match result {
                Ok(new) => {
                    self.refresh_projects();
                    self.new_projects.insert(new);
                    self.post_status(StatusKind::Success, if for_v3 {
                        "Made a copy. Check caption timing in the older editor before exporting."
                    } else {
                        "Made a copy. It is marked New."
                    });
                }
                Err(error) => self.notice(format!("Could not copy the project: {error:#}")),
            }
        }
        if let Some((path, name)) = rename {
            let renamed = self.workspace.edit_project(&path, |project| {
                veecut_engine::ops::apply_all(
                    project,
                    &[veecut_engine::ops::Op::Set {
                        path: "/name".into(),
                        value: serde_json::json!(name),
                    }],
                )
                .map(drop)
            });
            match renamed {
                Ok(_) => self.refresh_projects(),
                Err(error) => self.notice(format!("Could not rename the project: {error:#}")),
            }
        }
        if let Some(file) = reveal
            && let Err(error) = super::export::reveal(&file)
        {
            self.notice(format!("Could not show the folder: {error:#}"));
        }
    }

    /// The new-edit form. On first run it is the whole screen, so it carries the title.
    fn new_edit_ui(&mut self, ui: &mut egui::Ui, first_run: bool) {
        if first_run {
            ui.label(egui::RichText::new("Make your first video").text_style(theme::title()));
            ui.label(drop_in(self.new_kind));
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
        if matches!(self.new_kind, VideoKind::Promo | VideoKind::MusicVideo) {
            let promo = self.new_kind == VideoKind::Promo;
            ui.label(if promo {
                "Promo copy"
            } else {
                "Lyrics (optional)"
            });
            ui.add(
                egui::TextEdit::multiline(&mut self.new_pictures.copy)
                    .desired_rows(3)
                    .desired_width(f32::INFINITY)
                    .hint_text(if promo {
                        "One line per scene. End with your call to action."
                    } else {
                        "One lyric line per scene. Timed LRC lyrics also work."
                    }),
            );
        }
        ui.add_space(4.0);
        egui::CollapsingHeader::new("More options")
            .default_open(false)
            .show(ui, |ui| self.more_options(ui));
        self.inbox_ui(ui);
        self.picture_options(ui);
        self.start_ui(ui);
    }

    /// One row per missing thing, with the engine's own fix and a Copy button. Once a file is
    /// chosen, one green line when this computer has what the edit needs.
    fn readiness_ui(&self, ui: &mut egui::Ui) {
        let chosen = self.new_source.is_some();
        let Some(result) = &self.readiness.result else {
            if chosen {
                ui.horizontal(|ui| {
                    theme::busy(ui);
                    ui.weak("Checking what this computer has...");
                });
            }
            return;
        };
        // A check that crashed says nothing; the edit reports what is missing when it runs.
        let Ok(ready) = result else { return };
        let mut missing = ready.rows(self.needs_speech()).peekable();
        if missing.peek().is_none() {
            if chosen {
                ui.colored_label(theme::OK, "Ready to edit");
            }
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
    }

    /// Said under Auto-edit when it will first download a speech model.
    fn download_note(&self) -> Option<&str> {
        // A music video listens for lyrics too, but goes on without them.
        let listens = (cuts_on_speech(self.new_kind) || self.new_kind == VideoKind::MusicVideo)
            && !self.chose_sample();
        let ready = self.readiness.result.as_ref()?.as_ref().ok()?;
        ready.download.as_deref().filter(|_| listens)
    }

    /// The one place to add a recording: drop it anywhere on the window, or choose it. Once
    /// chosen it shows the file, its length and Change.
    fn drop_target(&mut self, ui: &mut egui::Ui) {
        let hovering = files_hovering(ui);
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
                        ui.strong(drop_title(self.new_kind));
                        choose = ui
                            .add(theme::primary(choose_label(self.new_kind)))
                            .clicked();
                        ui.weak("VeeCut never changes your original file.");
                    }
                    Some(path) => {
                        ui.strong(filename(path));
                        match self.chosen() {
                            None => ui.weak(checking_source(self.new_kind)),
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
                self.notice(wrong_file(self.new_kind));
            }
        }
    }

    /// A recording to learn on, for someone without one at hand.
    fn sample_ui(&mut self, ui: &mut egui::Ui) {
        if let Some(job) = &self.sample {
            ui.horizontal_wrapped(|ui| {
                theme::busy(ui);
                ui.label(
                    job.lines
                        .back()
                        .map_or("Making the sample clip...", String::as_str),
                );
            });
        } else if !self.chose_sample() {
            ui.horizontal_wrapped(|ui| {
                ui.label(handy_label(self.new_kind));
                if ui.button(SAMPLE_BUTTON).clicked() {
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
    /// progress, or its failure right under the primary button. Until there is a file, choosing
    /// one is the only thing to do.
    fn start_ui(&mut self, ui: &mut egui::Ui) {
        self.show_capture_wait();
        if self.new_source.is_none() && self.auto.is_none() {
            return;
        }
        let auto_blocked = self.blocked(true);
        // Disabled accent text on the accent fill is unreadable, so a blocked button is unfilled.
        let button = match auto_blocked {
            None => theme::primary("Auto-edit"),
            Some(_) => egui::Button::new("Auto-edit"),
        };
        let width = ui.available_width();
        let auto = ui.add_enabled(
            auto_blocked.is_none(),
            button.min_size(egui::vec2(width, 36.0)),
        );
        if auto.clicked() {
            self.start_auto_edit();
        }
        if self.auto.is_some() {
            let cancelling = self.auto.as_ref().is_some_and(Job::cancelling);
            let fraction = self.auto.as_ref().map(|job| job.fraction).unwrap_or(0.0);
            let latest = self
                .auto
                .as_ref()
                .and_then(|job| job.lines.back().cloned())
                .unwrap_or_else(|| "Starting".into());
            let lines: Vec<String> = self
                .auto
                .as_ref()
                .map(|job| job.lines.iter().cloned().collect())
                .unwrap_or_default();
            let elapsed = self
                .auto
                .as_ref()
                .map(|job| job.started.elapsed().as_secs_f64())
                .unwrap_or(0.0);
            ui.horizontal(|ui| {
                if !cancelling {
                    theme::busy(ui);
                }
                ui.label(format!(
                    "{}, {} so far",
                    if cancelling {
                        "Cancelling"
                    } else {
                        "Auto-editing"
                    },
                    short_duration(elapsed)
                ));
            });
            ui.add(
                egui::ProgressBar::new(fraction)
                    .show_percentage()
                    .text(&latest),
            );
            for line in &lines {
                ui.weak(line);
            }
            if ui
                .add_enabled(!cancelling, egui::Button::new("Cancel"))
                .clicked()
                && let Some(job) = &self.auto
            {
                job.cancel();
            }
        } else {
            if let Some(error) = &self.auto_error {
                error_box(ui, error);
            }
            match auto_blocked {
                Some(reason) => {
                    ui.label(reason);
                    if self.offer_narration() && ui.button("Use as narration").clicked() {
                        self.new_kind = VideoKind::Explainer;
                    }
                }
                None if self.auto_error.is_none() => {
                    ui.weak(format!(
                        "Auto-edit opens a draft in the editor. A longer {} takes more time.",
                        source_noun(self.new_kind)
                    ));
                }
                None => {}
            }
            if let Some(download) = self.download_note() {
                ui.weak(download);
            }
        }
        let by_hand = ui
            .add_enabled(
                self.blocked(false).is_none(),
                egui::Button::new("Edit by hand instead"),
            )
            .on_hover_text(format!(
                "Opens the whole {} without automatic cuts or captions.",
                source_noun(self.new_kind)
            ));
        if by_hand.clicked()
            && let Err(error) = self.create_project()
        {
            self.notice(format!("Could not start the edit: {error:#}"));
        }
        self.reveal_start(ui, auto.rect.union(by_hand.rect));
    }

    /// Scrolls Auto-edit, its hint and Edit by hand into view when a recording is chosen, by
    /// any route, so "Press Auto-edit" never points below the fold on a small window.
    fn reveal_start(&self, ui: &egui::Ui, block: egui::Rect) {
        let chosen = self.new_source.clone();
        let changed = ui.data_mut(|data| {
            let shown = data
                .get_temp_mut_or_default::<Option<PathBuf>>(egui::Id::unique("start_revealed_for"));
            std::mem::replace(shown, chosen.clone()) != chosen
        });
        if changed && chosen.is_some() {
            // No easing: the form just changed under the pointer, and a capture taken on the
            // next frame must show where it lands.
            ui.scroll_to_rect_animation(block, None, egui::style::ScrollAnimation::none());
        }
    }

    /// Capture hook only: paints the Auto-edit wait with a bar and Cancel.
    fn show_capture_wait(&mut self) {
        if self.auto.is_some()
            || std::env::var_os("VEECUT_STUDIO_AUTO_WAIT").is_none()
            || std::env::var_os("VEECUT_STUDIO_SHOTS").is_none()
        {
            return;
        }
        self.auto = Some(Job::shown_wait());
    }

    fn offer_narration(&self) -> bool {
        let Some(Ok(recording)) = self.chosen() else {
            return false;
        };
        narration_switch(
            self.new_kind,
            recording.info.has_audio,
            recording.info.has_video,
            self.blocked(true).is_some(),
        )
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
            return Some(missing_source(self.new_kind));
        };
        if inbox_kind(source).is_some_and(|kind| !accepts_recording(self.new_kind, kind)) {
            return Some(wrong_file(self.new_kind));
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
        if self.new_kind == VideoKind::Promo && self.new_pictures.copy.trim().is_empty() {
            return Some("Add the promo copy above, one line per scene.");
        }
        if self.new_pictures.selected && self.picture_cap().is_none() {
            return Some("Check the picture estimate and select the option again before starting.");
        }
        if self.needs_speech() && ready.is_some_and(|ready| ready.speech.is_some()) {
            return Some("Set up speech to text as shown above, or use Edit by hand instead.");
        }
        match self.chosen() {
            Some(Ok(recording)) => {
                if let Some(problem) = recording_problem(self.new_kind, &recording.info) {
                    return Some(problem);
                }
                picture_gap(
                    self.new_kind,
                    recording.info.has_video,
                    !self.new_broll.is_empty()
                        || self.new_kind == VideoKind::Documentary && self.new_find,
                    self.new_pictures.selected,
                )
            }
            _ => Some(checking_source(self.new_kind)),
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

    fn picture_recording(&self) -> Option<(f64, bool)> {
        self.chosen()
            .and_then(|result| result.as_ref().ok())
            .map(|recording| (recording.info.duration, recording.info.has_video))
    }

    fn picture_cap(&self) -> Option<f64> {
        if !supports_pictures(self.new_kind)
            || !self
                .new_pictures
                .inputs
                .as_ref()
                .is_some_and(|inputs| inputs.matches(self))
        {
            return None;
        }
        self.new_pictures
            .estimate()
            .filter(|estimate| estimate.count > 0)
            .map(|estimate| estimate.cap)
    }

    fn picture_options(&mut self, ui: &mut egui::Ui) {
        if !supports_pictures(self.new_kind) {
            self.new_pictures.set_inputs(None);
            return;
        }
        if !self
            .new_pictures
            .inputs
            .as_ref()
            .is_some_and(|inputs| inputs.matches(self))
        {
            self.new_pictures.set_inputs(Some(PictureInputs {
                kind: self.new_kind,
                source: self.new_source.clone(),
                recording: self.picture_recording(),
                visuals: self.new_broll.clone(),
                canvas: self.new_canvas.clone(),
                copy: self.new_pictures.copy.clone(),
                find: self.new_find,
                music: self.new_music.clone(),
                motion: self.new_motion,
                skill: self.new_skill.clone(),
                name: self.new_name.clone(),
            }));
        }
        // Closed, it still says when pictures will be paid for.
        let title = if self.new_pictures.selected {
            "Make missing pictures (paid, Higgsfield): on"
        } else {
            "Make missing pictures (paid, Higgsfield)"
        };
        egui::CollapsingHeader::new(title)
            .id_salt("missing_pictures")
            .show(ui, |ui| self.missing_pictures_ui(ui));
    }

    /// What making the missing pictures costs. Higgsfield is asked only while this is open.
    fn missing_pictures_ui(&mut self, ui: &mut egui::Ui) {
        if !self.services.higgsfield_connected() {
            ui.label("Higgsfield can make a picture for each part that has none.");
            ui.label("Every picture uses credits from your plan; you see the price first.");
            if ui.button("Connect Higgsfield").clicked() {
                self.services.open_connections(Some(Card::Higgsfield));
            }
            return;
        }
        if self.new_pictures.job.is_none() && self.new_pictures.result.is_none() {
            let inputs = self.new_pictures.inputs.as_ref().expect("supported kind");
            let canvas = inputs.canvas.clone();
            let count = inputs.count();
            self.new_pictures.job = Some((
                self.new_pictures.generation,
                Job::spawn(move |_| Ok(PictureCheck::check(&canvas, count))),
            ));
        }
        let Some(result) = &self.new_pictures.result else {
            ui.horizontal(|ui| {
                theme::busy(ui);
                ui.weak("Checking Higgsfield and the picture estimate...");
            });
            return;
        };
        let mut problem = None;
        match result {
            Ok(check) => match &check.readiness {
                generate::Readiness::Ready { .. } => {
                    let estimate = check
                        .estimate
                        .as_ref()
                        .and_then(|result| result.as_ref().ok());
                    ui.add_enabled(
                        estimate.is_some_and(|estimate| estimate.count > 0),
                        egui::Checkbox::new(
                            &mut self.new_pictures.selected,
                            "Make missing pictures with Higgsfield",
                        ),
                    );
                    match &check.estimate {
                        Some(Ok(estimate)) => {
                            ui.label(format!(
                                "about {} pictures, about {:.2} credits; never more than your limits",
                                estimate.count, estimate.credits
                            ));
                            ui.weak(format!(
                                "Hard maximum: {:.2} credits (1.5 times the estimate, capped by \
                                 your balance and daily allowance). Each picture must fit your \
                                 per-job limit.",
                                estimate.cap
                            ));
                            if estimate.count == 0 {
                                ui.weak("No missing pictures estimated for these inputs.");
                            } else if matches!(
                                self.new_kind,
                                VideoKind::Explainer | VideoKind::Documentary
                            ) || self.new_pictures.copy.trim().is_empty()
                            {
                                ui.weak("Estimate: one picture per four seconds, less supplied visuals.");
                            }
                        }
                        Some(Err(error)) => {
                            ui.colored_label(theme::WARN, error);
                        }
                        None => {
                            ui.weak("Choose a readable recording to estimate missing pictures.");
                        }
                    }
                }
                generate::Readiness::NotInstalled => {
                    problem = Some("Its command line tool is not on this computer.");
                }
                generate::Readiness::SignedOut => problem = Some("Higgsfield is signed out."),
                generate::Readiness::NoWorkspace => {
                    problem = Some("Higgsfield needs a billing workspace.");
                }
                generate::Readiness::CheckFailed(error) => {
                    ui.colored_label(theme::WARN, format!("Higgsfield is unavailable: {error}"));
                }
            },
            Err(error) => {
                ui.colored_label(theme::WARN, format!("Could not check Higgsfield: {error}"));
            }
        }
        if let Some(problem) = problem {
            ui.label(problem);
        }
        ui.horizontal_wrapped(|ui| {
            if problem.is_some() && ui.button("Open Connections").clicked() {
                self.services.open_connections(Some(Card::Higgsfield));
            }
            if ui.button("Check again").clicked() {
                self.new_pictures.invalidate();
            }
        });
    }

    fn more_options(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label("Shape");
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
        if cuts_on_speech(self.new_kind) || self.new_kind == VideoKind::MusicVideo {
            self.language_ui(ui);
        }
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
        if supports_pictures(self.new_kind) {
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
        let pictures = supports_pictures(self.new_kind);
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
                            } else {
                                use_as_label(self.new_kind)
                            };
                            if ui
                                .add_enabled(!selected, egui::Button::new(label))
                                .on_disabled_hover_text(already_chosen(self.new_kind))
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
            ui.weak(inbox_empty(self.new_kind));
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
        if self.new_kind == VideoKind::Documentary {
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
                    let message = self.new_source.as_ref().map_or_else(
                        || "Files are in the inbox.".to_string(),
                        |path| format!("{} chosen. Press Auto-edit.", filename(path)),
                    );
                    self.post_status(StatusKind::Success, message);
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
        let accepted = if self.new_pictures.selected {
            let Some(cap) = self.picture_cap() else {
                self.new_pictures.invalidate();
                self.auto_error = Some(
                    "The picture estimate changed. Check it and select the option again.".into(),
                );
                return;
            };
            Some(cap)
        } else {
            None
        };
        let mut request = EditRequest::new(self.new_kind);
        request.sources = vec![source];
        request.canvas = Some(self.new_canvas.clone());
        request.skill = self.new_skill.clone();
        request.name = Some(self.new_name.trim().to_string());
        if self.new_kind == VideoKind::Documentary {
            request.find = self.new_find;
        }
        if supports_pictures(self.new_kind) {
            request.broll = self.new_broll.clone();
        }
        if self.new_kind == VideoKind::Explainer {
            request.music = self.new_music.clone();
            request.motion = self.new_motion;
        }
        if matches!(self.new_kind, VideoKind::Promo | VideoKind::MusicVideo) {
            let copy = self.new_pictures.copy.trim();
            request.copy = (!copy.is_empty()).then(|| copy.to_owned());
        }
        if accepted.is_some() {
            request.picture_style = Some(generate::DEFAULT_PICTURE_STYLE.to_owned());
        }
        // The editor previews in place; render from Export when the edit looks right.
        request.render = false;
        let workspace = self.workspace.clone();
        self.auto_error = None;
        self.new_projects.clear();
        self.auto = Some(Job::spawn_cancellable(move |progress, cancel| {
            recipes::edit_until(
                &workspace,
                &request,
                progress,
                &mut |quote| approve_pictures(accepted, quote),
                cancel,
            )
        }));
    }

    /// Collects the welcome screen's background work: the readiness check, the chosen
    /// recording's probe, the sample clip and a running auto-edit.
    pub(super) fn poll_welcome(&mut self) {
        self.readiness.poll();
        self.new_pictures.poll();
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
                if error.contains(recipes::CANCELLED) {
                    self.post_status(
                        StatusKind::Status,
                        format!(
                            "Auto-edit cancelled. The {} is still chosen. Press Auto-edit to try again.",
                            source_noun(self.new_kind)
                        ),
                    );
                } else {
                    self.auto_error = Some(format!("Auto-edit failed: {error}"));
                }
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
                // The live guide already names the next step, including during playback.
                Ok(()) if self.guide.on => {}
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
                has_style_parts: project.as_ref().is_some_and(|p| !p.style_parts.is_empty()),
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
    elapsed.map_or_else(
        || "Last edit unknown".into(),
        |elapsed| format!("Edited {}", ago(elapsed)),
    )
}

/// Such as "5 min ago" or "yesterday".
pub(super) fn ago(elapsed: Duration) -> String {
    let minutes = elapsed.as_secs() / 60;
    let hours = minutes / 60;
    let days = hours / 24;
    match (minutes, hours, days) {
        (0, _, _) => "just now".into(),
        (_, 0, _) => format!("{minutes} min ago"),
        (_, _, 0) => format!("{hours} h ago"),
        (_, _, 1) => "yesterday".into(),
        (_, _, 2..=13) => format!("{days} days ago"),
        _ => format!("{} weeks ago", days / 7),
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
    if kind_needs_picture(kind) && !info.has_video {
        return Some(NO_PICTURE);
    }
    if cuts_on_speech(kind) && !info.has_audio {
        return Some(no_sound(kind));
    }
    None
}

const SAMPLE_BUTTON: &str = "Try the 28-second sample · no speech download";
const NO_PICTURE: &str = "This file has sound but no picture. This kind needs a picture.";

/// The one word for the file this kind starts from.
fn source_noun(kind: VideoKind) -> &'static str {
    match kind {
        VideoKind::Explainer => "narration",
        VideoKind::Promo | VideoKind::MusicVideo => "music",
        _ => "recording",
    }
}

fn drop_in(kind: VideoKind) -> &'static str {
    match source_noun(kind) {
        "narration" => {
            "Drop in narration. VeeCut cuts the pauses, adds captions and opens a draft you can change."
        }
        "music" => "Drop in music. VeeCut cuts to the beat and opens a draft you can change.",
        _ => {
            "Drop in a recording. VeeCut cuts the pauses, adds captions and opens a draft you can change."
        }
    }
}

fn drop_title(kind: VideoKind) -> &'static str {
    match source_noun(kind) {
        "narration" => "Drop your narration here",
        "music" => "Drop your music here",
        _ => "Drop your recording here",
    }
}

fn choose_label(kind: VideoKind) -> &'static str {
    match source_noun(kind) {
        "narration" => "Choose narration...",
        "music" => "Choose music...",
        _ => "Choose a recording...",
    }
}

fn missing_source(kind: VideoKind) -> &'static str {
    match source_noun(kind) {
        "narration" => "Choose your narration first.",
        "music" => "Choose your music first.",
        _ => "Choose a recording first.",
    }
}

fn checking_source(kind: VideoKind) -> &'static str {
    match source_noun(kind) {
        "narration" => "Checking the narration...",
        "music" => "Checking the music...",
        _ => "Checking the recording...",
    }
}

fn use_as_label(kind: VideoKind) -> &'static str {
    match source_noun(kind) {
        "narration" => "Use as narration",
        "music" => "Use as music",
        _ => "Use as recording",
    }
}

fn handy_label(kind: VideoKind) -> &'static str {
    match source_noun(kind) {
        "narration" => "No narration handy?",
        "music" => "No music handy?",
        _ => "No recording handy?",
    }
}

fn inbox_empty(kind: VideoKind) -> &'static str {
    match source_noun(kind) {
        "narration" => "No narration in the inbox for this kind.",
        "music" => "No music in the inbox for this kind.",
        _ => "No recordings in the inbox for this kind.",
    }
}

fn already_chosen(kind: VideoKind) -> &'static str {
    match source_noun(kind) {
        "narration" => "This is already your narration.",
        "music" => "This is already your music.",
        _ => "This is already your recording.",
    }
}

fn wrong_file(kind: VideoKind) -> &'static str {
    match source_noun(kind) {
        "narration" => "This kind cannot use that narration.",
        "music" => "This kind cannot use that music.",
        _ => "This kind cannot use that recording.",
    }
}

fn no_sound(kind: VideoKind) -> &'static str {
    match source_noun(kind) {
        "narration" => {
            "This narration has no sound. Choose another narration, or use Edit by hand instead."
        }
        _ => "This recording has no sound. Choose another recording, or use Edit by hand instead.",
    }
}

fn kind_needs_picture(kind: VideoKind) -> bool {
    !matches!(
        kind,
        VideoKind::Explainer | VideoKind::Promo | VideoKind::Vlog | VideoKind::MusicVideo
    )
}

fn picture_gap(
    kind: VideoKind,
    has_video: bool,
    extra_visuals: bool,
    making_pictures: bool,
) -> Option<&'static str> {
    if extra_visuals || making_pictures {
        return None;
    }
    match kind {
        VideoKind::Documentary => {
            Some("Choose videos or pictures, or turn on Find free footage online.")
        }
        VideoKind::Vlog | VideoKind::MusicVideo if !has_video => {
            Some("This file has no picture. Add footage, or use it as narration.")
        }
        _ => None,
    }
}

fn narration_switch(kind: VideoKind, has_audio: bool, has_video: bool, blocked: bool) -> bool {
    blocked && kind != VideoKind::Explainer && has_audio && !has_video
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
    let shape = canvas.aspect_name();
    let response = egui::ComboBox::from_id_salt(id)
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
        })
        .response
        .on_hover_text("Shape of the video");
    response.widget_info(|| {
        let mut info = egui::WidgetInfo::labeled(egui::Role::ComboBox, true, "Shape");
        info.current_text_value = Some(shape.to_string());
        info
    });
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_are_offered_only_for_the_four_supported_kinds() {
        for &kind in VideoKind::ALL {
            assert_eq!(
                supports_pictures(kind),
                [
                    VideoKind::Explainer,
                    VideoKind::Promo,
                    VideoKind::MusicVideo,
                    VideoKind::Documentary,
                ]
                .contains(&kind),
                "{kind}"
            );
        }
        assert!(accepts_recording(VideoKind::Promo, InboxKind::Audio));
        assert!(accepts_recording(VideoKind::MusicVideo, InboxKind::Audio));
    }

    #[test]
    fn picture_counts_follow_copy_narration_and_supplied_visuals() {
        assert_eq!(
            picture_count(VideoKind::Promo, "First\n \nSecond\nThird", 60.0, 0, false),
            3
        );
        assert_eq!(
            picture_count(VideoKind::MusicVideo, "Verse\nChorus", 60.0, 0, false),
            2
        );
        for kind in [VideoKind::Promo, VideoKind::MusicVideo] {
            assert_eq!(picture_count(kind, "One\nTwo", 22.0, 0, true), 0);
            assert_eq!(picture_count(kind, "One\nTwo", 22.0, 1, false), 0);
        }
        assert_eq!(picture_count(VideoKind::MusicVideo, "", 40.0, 0, false), 10);
        // The narration video's own picture does not fill an enabled explainer.
        for has_video in [true, false] {
            assert_eq!(
                picture_count(VideoKind::Explainer, "", 22.0, 0, has_video),
                6
            );
            assert_eq!(
                picture_count(VideoKind::Explainer, "", 22.0, 2, has_video),
                4
            );
        }
        assert_eq!(picture_count(VideoKind::Documentary, "", 40.0, 3, true), 7);
        assert_eq!(picture_count(VideoKind::Explainer, "", 4.0, 10, false), 0);
        assert_eq!(picture_count(VideoKind::Vlog, "One", 22.0, 0, false), 0);
        for duration in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(
                picture_count(VideoKind::Explainer, "", duration, 0, false),
                0
            );
        }
    }

    #[test]
    fn picture_estimates_cap_total_without_reducing_the_count() {
        let limits = generate::Limits {
            per_job: 2.0,
            per_day: 20.0,
        };
        let estimate = PictureEstimate::new(6, 0.75, 100.0, 20.0, &limits).unwrap();
        assert_eq!(estimate.count, 6);
        assert_eq!(estimate.credits, 4.5);
        assert_eq!(estimate.cap, 6.75);
        assert!(
            estimate.cap > limits.per_job,
            "per-job applies to each picture"
        );
        assert_eq!(
            PictureEstimate::new(6, 0.75, 100.0, 6.0, &limits)
                .unwrap()
                .cap,
            6.0
        );
        assert_eq!(
            PictureEstimate::new(6, 0.75, 5.0, 20.0, &limits)
                .unwrap()
                .cap,
            5.0
        );
        assert!(PictureEstimate::new(6, 2.01, 100.0, 20.0, &limits).is_err());
        assert!(PictureEstimate::new(6, 0.75, 4.0, 20.0, &limits).is_err());
        assert!(PictureEstimate::new(6, 0.75, 100.0, 4.0, &limits).is_err());
        for price in [-1.0, f64::NAN, f64::INFINITY] {
            assert!(PictureEstimate::new(6, price, 100.0, 20.0, &limits).is_err());
        }
    }

    fn picture_inputs() -> PictureInputs {
        PictureInputs {
            kind: VideoKind::Explainer,
            source: Some(PathBuf::from("narration.m4a")),
            recording: Some((22.0, false)),
            visuals: Vec::new(),
            canvas: Canvas::vertical(),
            copy: String::new(),
            find: false,
            music: None,
            motion: None,
            skill: None,
            name: "Edit".into(),
        }
    }

    fn picture_check() -> PictureCheck {
        PictureCheck {
            readiness: generate::Readiness::Ready {
                plan: "test".into(),
                credits: 100.0,
            },
            estimate: Some(Ok(PictureEstimate {
                count: 6,
                credits: 4.5,
                cap: 6.75,
            })),
        }
    }

    #[test]
    fn changed_picture_inputs_clear_estimates_and_approval() {
        let changes: [fn(&mut PictureInputs); 12] = [
            |i| i.kind = VideoKind::Documentary,
            |i| i.source = Some(PathBuf::from("other.m4a")),
            |i| i.recording = Some((30.0, false)),
            |i| i.recording = Some((22.0, true)),
            |i| i.visuals.push(PathBuf::from("picture.png")),
            |i| i.canvas = Canvas::landscape(),
            |i| i.copy = "New line".into(),
            |i| i.find = true,
            |i| i.music = Some(PathBuf::from("music.m4a")),
            |i| i.motion = Some(ExplainerMotion::Hold),
            |i| i.skill = Some("other-look".into()),
            |i| i.name = "Other edit".into(),
        ];
        for change in changes {
            let inputs = picture_inputs();
            let mut setup = PictureSetup::default();
            setup.set_inputs(Some(inputs.clone()));
            setup.result = Some(Ok(picture_check()));
            setup.selected = true;
            setup.set_inputs(Some(inputs.clone()));
            assert!(setup.selected);
            assert!(setup.estimate().is_some());
            let mut changed = inputs;
            change(&mut changed);
            setup.set_inputs(Some(changed));
            assert!(!setup.selected);
            assert!(setup.estimate().is_none());
        }
    }

    #[test]
    fn a_late_picture_check_cannot_restore_an_invalidated_choice() {
        let inputs = picture_inputs();
        let mut setup = PictureSetup::default();
        setup.set_inputs(Some(inputs.clone()));
        let (tx, rx) = mpsc::channel();
        setup.job = Some((
            setup.generation,
            Job {
                rx,
                lines: VecDeque::new(),
                started: Instant::now(),
                result: None,
                cancel: generate::Stop::default(),
                fraction: 0.0,
                _hold: None,
            },
        ));
        setup.selected = true;
        setup.set_inputs(None);
        setup.set_inputs(Some(inputs));
        assert!(tx.send(Message::Done(Ok(picture_check()))).is_ok());
        setup.poll();
        assert!(setup.job.is_none());
        assert!(setup.result.is_none());
        assert!(!setup.selected);
    }

    #[test]
    fn actual_picture_quote_must_fit_accepted_cap_and_fresh_allowances() {
        let mut quote = generate::PictureQuote {
            count: 9,
            credits: 6.75,
            balance: 100.0,
            remaining_today: 20.0,
        };
        assert_eq!(approve_pictures(Some(6.75), &quote).unwrap(), 6.75);
        quote.credits = 6.750_001;
        assert!(approve_pictures(Some(6.75), &quote).is_err());
        quote.credits = 6.0;
        quote.balance = 5.0;
        assert!(approve_pictures(Some(6.75), &quote).is_err());
        quote.balance = 100.0;
        quote.remaining_today = 5.0;
        assert!(approve_pictures(Some(6.75), &quote).is_err());
        quote.remaining_today = 20.0;
        assert!(approve_pictures(None, &quote).is_err());
        assert!(approve_pictures(Some(f64::NAN), &quote).is_err());
        quote.credits = f64::NAN;
        assert!(approve_pictures(Some(6.75), &quote).is_err());
    }

    /// A real context menu click on a disposable project. No agent or media is needed.
    #[test]
    #[ignore = "starts Studio services; run with an isolated VEECUT_HOME offline"]
    fn older_editor_copy_from_a_project_card_keeps_the_original() {
        let root = tempfile::tempdir().unwrap();
        let ws = Workspace::init(root.path()).unwrap();
        let (dir, mut p) = ws
            .create_project("Card test", VideoKind::Vlog, Canvas::square())
            .unwrap();
        let part = look::section_plan(
            &ws,
            &p,
            &dir,
            &ws.skill_dirs()[0].join("veecut-editorial"),
            "captions",
        )
        .unwrap();
        ops::apply_all(&mut p, &part).unwrap();
        ws.save_project(&dir, &p).unwrap();
        let original = std::fs::read(dir.join(PROJECT_FILE)).unwrap();
        let mut studio = Studio::new(StudioOptions {
            workspace: root.path().into(),
            project: None,
        })
        .unwrap();
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let mut frame = |events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(960.0, 640.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| studio.projects_ui(ui),
            );
            output.textures_delta.clear();
            output
                .shapes
                .into_iter()
                .filter_map(|shape| match shape.shape {
                    egui::Shape::Text(t) => Some((
                        t.galley.text().to_owned(),
                        egui::Rect::from_min_size(t.pos, t.galley.size()).center(),
                    )),
                    _ => None,
                })
                .collect::<HashMap<_, _>>()
        };
        let button = |pos, button, pressed| egui::Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let card = frame(vec![])["Card test"];
        frame(vec![
            egui::Event::PointerMoved(card),
            button(card, egui::PointerButton::Secondary, true),
        ]);
        frame(vec![button(card, egui::PointerButton::Secondary, false)]);
        let menu = frame(vec![]);
        let copy = menu["Copy for older editors"];
        frame(vec![
            egui::Event::PointerMoved(copy),
            button(copy, egui::PointerButton::Primary, true),
        ]);
        frame(vec![button(copy, egui::PointerButton::Primary, false)]);
        assert_eq!(studio.new_projects.len(), 1);
        let saved = Project::load(
            &studio
                .new_projects
                .iter()
                .next()
                .unwrap()
                .join(PROJECT_FILE),
        )
        .unwrap();
        assert_eq!(saved.captions, p.captions);
        assert!(saved.style_parts.is_empty() && saved.version <= 3);
        assert_eq!(std::fs::read(dir.join(PROJECT_FILE)).unwrap(), original);
    }

    #[test]
    #[ignore = "starts Studio services; run with an isolated VEECUT_HOME offline"]
    fn choosing_a_recording_brings_auto_edit_into_view() {
        let root = tempfile::tempdir().unwrap();
        let ws = Workspace::init(root.path()).unwrap();
        ws.create_project("Earlier", VideoKind::Vlog, Canvas::square())
            .unwrap();
        let mut studio = Studio::new(StudioOptions {
            workspace: root.path().into(),
            project: None,
        })
        .unwrap();
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let size = egui::vec2(960.0, 320.0);
        // The bottom of the Edit by hand label, which ends the start block, this frame.
        // egui skips painting offscreen widgets.
        let frame = |studio: &mut Studio, events: Vec<egui::Event>| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    events,
                    ..Default::default()
                },
                |ui| studio.welcome(ui),
            );
            output.textures_delta.clear();
            output
                .shapes
                .into_iter()
                .find_map(|shape| match shape.shape {
                    egui::Shape::Text(t) if t.galley.text() == "Edit by hand instead" => {
                        Some(t.pos.y + t.galley.size().y)
                    }
                    _ => None,
                })
        };
        let hidden = |y: Option<f32>| y.is_none_or(|y| y > size.y);
        let settle = |studio: &mut Studio, done: &dyn Fn(Option<f32>) -> bool, what: &str| {
            let start = std::time::Instant::now();
            while !done(frame(studio, Vec::new())) {
                assert!(start.elapsed() < Duration::from_secs(5), "{what}");
                std::thread::sleep(Duration::from_millis(16));
            }
        };
        let below = frame(&mut studio, Vec::new());
        assert!(hidden(below), "the window must start too short: {below:?}");
        studio.new_source = Some(root.path().join("inbox/take.mp4"));
        settle(
            &mut studio,
            &|y| y.is_some_and(|y| y < size.y),
            "Auto-edit and Edit by hand stayed hidden",
        );

        // The reveal runs once per chosen recording, so scrolling back up sticks.
        let wheel = egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, 400.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        };
        frame(
            &mut studio,
            vec![egui::Event::PointerMoved(egui::pos2(700.0, 160.0)), wheel],
        );
        settle(&mut studio, &hidden, "the wheel did not scroll up");
        for _ in 0..20 {
            assert!(hidden(frame(&mut studio, Vec::new())));
        }
    }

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
            audio_tracks: 0,
        };
        let voiced = media::MediaInfo {
            has_audio: true,
            audio_channels: 1,
            audio_rate: 48_000,
            audio_tracks: 1,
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
    fn a_sound_only_file_is_refused_before_auto_edit_when_a_picture_is_required() {
        let sound_only = media::MediaInfo {
            kind: AssetKind::Audio,
            duration: 12.0,
            width: 0,
            height: 0,
            fps: 0.0,
            has_video: false,
            has_audio: true,
            audio_channels: 1,
            audio_rate: 48_000,
            audio_tracks: 1,
        };
        for kind in [
            VideoKind::TalkingHeadShort,
            VideoKind::TalkingHeadLong,
            VideoKind::Tutorial,
            VideoKind::Podcast,
            VideoKind::Clips,
            VideoKind::Documentary,
        ] {
            assert!(recording_problem(kind, &sound_only).is_some(), "{kind}");
            assert!(narration_switch(kind, true, false, true), "{kind}");
        }
        assert_eq!(recording_problem(VideoKind::Explainer, &sound_only), None);
        assert!(!narration_switch(VideoKind::Explainer, true, false, false));
        assert_eq!(recording_problem(VideoKind::Promo, &sound_only), None);
        assert!(picture_gap(VideoKind::MusicVideo, false, false, false).is_some());
        assert!(picture_gap(VideoKind::Vlog, false, false, false).is_some());
        assert!(picture_gap(VideoKind::MusicVideo, false, true, false).is_none());
        assert!(picture_gap(VideoKind::Promo, false, false, false).is_none());
        assert!(picture_gap(VideoKind::Documentary, true, false, false).is_some());
        assert!(picture_gap(VideoKind::Documentary, true, true, false).is_none());
    }

    #[test]
    fn each_kind_uses_one_noun_for_its_source() {
        for &kind in VideoKind::ALL {
            let noun = source_noun(kind);
            let lines = [
                drop_in(kind),
                drop_title(kind),
                choose_label(kind),
                missing_source(kind),
                checking_source(kind),
                use_as_label(kind),
                handy_label(kind),
                inbox_empty(kind),
                already_chosen(kind),
                wrong_file(kind),
            ];
            for line in lines {
                let lower = line.to_ascii_lowercase();
                assert!(lower.contains(noun), "{kind} missing {noun} in {line}");
                for other in ["narration", "music", "recording", "video"] {
                    if other != noun {
                        assert!(!lower.contains(other), "{kind} mixes {other} into {line}");
                    }
                }
            }
        }
        assert_eq!(
            SAMPLE_BUTTON,
            "Try the 28-second sample · no speech download"
        );
    }

    #[test]
    fn progress_percent_comes_from_the_latest_line() {
        assert_eq!(line_fraction("Model download 40%"), Some(0.4));
        assert_eq!(line_fraction("Transcribing: 100%"), Some(1.0));
        assert_eq!(line_fraction("video 0%"), Some(0.0));
        assert_eq!(line_fraction("Transcribing clip.mp4"), None);
        assert_eq!(line_fraction("Model download 140%"), None);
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
