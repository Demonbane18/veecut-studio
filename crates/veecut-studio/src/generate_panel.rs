//! Higgsfield form and connection state. Services runs all CLI and rendering work off the UI thread.
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::Instant,
};

use eframe::egui;
use veecut_engine::{
    generate::{Job, JobRecord, Limits, Media, Model, Param, Readiness, Stop},
    project::{AssetKind, Project},
};

use crate::theme;

/// What the account needs, with or without an open project.
pub(crate) enum Account {
    Check,
    Login,
    Logout,
    Workspace(String),
}

pub(crate) enum Action {
    Account(Account),
    Models,
    Quote,
    Generate,
    Resume(String),
    Frame,
    Import(PathBuf),
    SaveLimits,
}

pub(crate) enum Event {
    Checked {
        readiness: Readiness,
        workspaces: Result<Vec<(String, String)>, String>,
        jobs: Result<Vec<JobRecord>, String>,
        spent: f64,
        limits: Result<Limits, String>,
    },
    Models(Media, String, Result<(Vec<Model>, Vec<Param>), String>),
    Quoted(u64, Result<(Job, f64), String>),
    Progress(String),
    SignInPage(PathBuf),
    Connected(Result<(), String>),
    Finished(
        PathBuf,
        Result<veecut_engine::generate::Outcome, String>,
        Vec<JobRecord>,
        f64,
    ),
    Frame(PathBuf, u64, Result<PathBuf, String>),
    Limits(Result<Limits, String>),
}

/// A reply belongs to one input revision, even when the person changes A to B and back to A.
#[derive(Default)]
pub(crate) struct Quote {
    pub revision: u64,
    pub value: Option<(Job, f64)>,
}
impl Quote {
    pub fn clear(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.value = None;
    }
    pub fn receive(&mut self, revision: u64, job: Job, credits: f64) {
        if revision == self.revision {
            self.value = Some((job, credits));
        }
    }
}

pub(crate) struct Work {
    pub label: &'static str,
    pub started: Instant,
    pub stop: Stop,
    pub cancellable: bool,
}

pub(crate) struct GeneratePanel {
    pub readiness: Option<Readiness>,
    pub active: bool,
    pub checking: bool,
    pub check_due: bool,
    pub models_due: bool,
    pub media: Media,
    pub model: String,
    pub models: Vec<Model>,
    pub params: Vec<Param>,
    pub more_models: bool,
    pub prompt: String,
    pub start_image: Option<PathBuf>,
    pub duration: u32,
    pub draft: bool,
    pub quote: Quote,
    pub work: Option<Work>,
    pub progress: String,
    pub sign_in_page: Option<PathBuf>,
    pub workspaces: Vec<(String, String)>,
    pub jobs: Vec<JobRecord>,
    pub spent: f64,
    pub limits: Limits,
    pub settings: bool,
    pub error: Option<String>,
    pub message: Option<String>,
    pub imports: Vec<(PathBuf, PathBuf)>,
    pub capture: Option<crate::app::capture::GenerateShot>,
    sign_out: bool,
    project: PathBuf,
    shape: [u32; 2],
}

impl Default for GeneratePanel {
    fn default() -> Self {
        Self {
            readiness: None,
            active: false,
            checking: false,
            check_due: false,
            models_due: false,
            media: Media::Image,
            model: default_model(Media::Image).into(),
            models: Vec::new(),
            params: Vec::new(),
            more_models: false,
            prompt: String::new(),
            start_image: None,
            duration: 5,
            draft: true,
            quote: Quote::default(),
            work: None,
            progress: String::new(),
            sign_in_page: None,
            workspaces: Vec::new(),
            jobs: Vec::new(),
            spent: 0.0,
            limits: Limits {
                per_job: 40.0,
                per_day: 200.0,
            },
            settings: false,
            error: None,
            message: None,
            imports: Vec::new(),
            capture: None,
            sign_out: false,
            project: PathBuf::new(),
            shape: [0, 0],
        }
    }
}

pub(crate) fn default_model(media: Media) -> &'static str {
    match media {
        Media::Image => "gpt_image_2_6",
        Media::Video => "seedance_2_5",
    }
}

pub(crate) fn credits(value: f64) -> String {
    let value = if value == 0.0 { 0.0 } else { value };
    let number = format!("{value:.2}");
    let number = number.trim_end_matches('0').trim_end_matches('.');
    let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
    let mut text = String::new();
    for (i, ch) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i).is_multiple_of(3) {
            text.push(',');
        }
        text.push(ch);
    }
    if !fraction.is_empty() {
        text.push('.');
        text.push_str(fraction);
    }
    text
}

pub(crate) fn limit_reason(
    price: f64,
    spent: f64,
    limits: &Limits,
    balance: f64,
) -> Option<String> {
    if !price.is_finite() || price < 0.0 {
        return Some("The price is not valid. Check again.".into());
    }
    if price > limits.per_job {
        Some(format!(
            "{} credits exceeds your {} per-job limit.",
            credits(price),
            credits(limits.per_job)
        ))
    } else if price + spent > limits.per_day {
        Some(format!(
            "{} credits would exceed your {} daily limit ({} used).",
            credits(price),
            credits(limits.per_day),
            credits(spent)
        ))
    } else if price > balance {
        Some("Not enough Higgsfield credits for this job.".into())
    } else {
        None
    }
}

/// The tab before Higgsfield is connected. True when the person wants to connect it.
pub(crate) fn invitation(ui: &mut egui::Ui) -> bool {
    let words = "Pictures and video from your words";
    crate::kit::empty(ui, crate::icons::Icon::MAGIC_WAND, words, None);
    ui.vertical_centered(|ui| {
        ui.weak("Uses your Higgsfield credits. You see the price first.");
        ui.add(crate::kit::filled("Connect Higgsfield")).clicked()
    })
    .inner
}

impl GeneratePanel {
    pub fn busy(&self) -> bool {
        self.work.is_some()
    }

    pub fn project_is(&self, path: &Path) -> bool {
        self.project == path
    }

    pub fn capture_ready(&self) -> bool {
        if self.capture.is_none() {
            return true;
        }
        if self.checking || self.busy() || self.readiness.is_none() || !self.imports.is_empty() {
            return false;
        }
        match self.capture {
            Some(crate::app::capture::GenerateShot::Quote) => {
                self.quote.value.is_some() || self.error.is_some()
            }
            Some(crate::app::capture::GenerateShot::Finished { done, .. }) => done,
            _ => true,
        }
    }

    pub fn automatic_action(&mut self) -> Option<Action> {
        if self.busy() || self.checking || !matches!(self.readiness, Some(Readiness::Ready { .. }))
        {
            return None;
        }
        if self.models_due {
            self.models_due = false;
            return Some(Action::Models);
        }
        match &mut self.capture {
            Some(crate::app::capture::GenerateShot::Quote)
                if self.quote.value.is_none() && self.error.is_none() =>
            {
                Some(Action::Quote)
            }
            Some(crate::app::capture::GenerateShot::Finished { requested, .. }) if !*requested => {
                *requested = true;
                match self.jobs.first() {
                    Some(job) => Some(Action::Resume(job.job_id.clone())),
                    None => {
                        self.error =
                            Some("Finished capture needs an existing Higgsfield job.".into());
                        None
                    }
                }
            }
            _ => None,
        }
    }

    pub fn begin(&mut self, label: &'static str, cancellable: bool) -> Stop {
        let stop = Stop::default();
        self.work = Some(Work {
            label,
            started: Instant::now(),
            stop: stop.clone(),
            cancellable,
        });
        self.error = None;
        self.message = None;
        self.progress.clear();
        stop
    }

    pub fn input_params(&self) -> BTreeMap<String, String> {
        let mut params = BTreeMap::new();
        if self.media == Media::Video {
            if self.params.iter().any(|p| p.name == "duration") {
                params.insert("duration".into(), self.duration.to_string());
            }
            if self.params.iter().any(|p| p.name == "draft") {
                params.insert("draft".into(), self.draft.to_string());
            }
        }
        params
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        project: &Project,
        dir: &Path,
        file: &Path,
    ) -> Option<Action> {
        if self.project != file || self.shape != [project.canvas.width, project.canvas.height] {
            self.quote.clear();
            if self.project != file {
                self.start_image = None;
            }
            self.project = file.to_owned();
            self.shape = [project.canvas.width, project.canvas.height];
        }
        let mut action = None;
        if let Some(Readiness::Ready {
            credits: balance, ..
        }) = self.readiness
        {
            let blocked = self.quote.value.as_ref().is_some_and(|(_, price)| {
                limit_reason(*price, self.spent, &self.limits, balance).is_some()
            });
            let height: f32 = if blocked {
                150.0
            } else if self.quote.value.is_some() {
                80.0
            } else {
                42.0
            };
            egui::Panel::bottom("generate_price")
                .exact_size(height.min((ui.available_height() - 60.0).max(40.0)))
                .frame(egui::Frame::new())
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("generate_price_scroll")
                        .min_scrolled_height(0.0)
                        .auto_shrink([false, false])
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            action = self.price_ui(ui);
                        })
                });
        }
        egui::ScrollArea::vertical()
            .id_salt("generate_form")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                action = self
                    .connection(ui, |_| {})
                    .map(Action::Account)
                    .or(action.take());
                ui.separator();
                self.progress_ui(ui);
                if matches!(self.readiness, Some(Readiness::Ready { .. })) {
                    ui.add_space(4.0);
                    let mut changed = false;
                    let kinds = [(Media::Image, "Picture"), (Media::Video, "Video")];
                    if crate::kit::segments(ui, &mut self.media, &kinds) {
                        changed = true;
                        self.model = default_model(self.media).into();
                        self.models.clear();
                        self.params.clear();
                        self.more_models = false;
                        self.models_due = true;
                    }
                    changed |= ui
                        .add(
                            egui::TextEdit::multiline(&mut self.prompt)
                                .desired_rows(3)
                                .desired_width(f32::INFINITY)
                                .hint_text("Describe what to make"),
                        )
                        .changed();
                    let selected = self
                        .models
                        .iter()
                        .find(|m| m.id == self.model)
                        .map(|m| m.name.as_str())
                        .unwrap_or(&self.model);
                    let old_model = self.model.clone();
                    egui::ComboBox::from_id_salt("higgsfield_model")
                        .icon(crate::kit::caret)
                        .selected_text(selected)
                        .width(ui.available_width() - 8.0)
                        .show_ui(ui, |ui| {
                            let default = default_model(self.media);
                            if let Some(model) = self.models.iter().find(|m| m.id == default) {
                                ui.selectable_value(&mut self.model, model.id.clone(), &model.name);
                            } else {
                                ui.selectable_value(&mut self.model, default.into(), default);
                            }
                            if self.more_models {
                                for model in &self.models {
                                    if model.id != default {
                                        ui.selectable_value(
                                            &mut self.model,
                                            model.id.clone(),
                                            &model.name,
                                        );
                                    }
                                }
                            }
                        });
                    if old_model != self.model {
                        changed = true;
                        self.params.clear();
                        self.models_due = true;
                    }
                    if !self.more_models && ui.small_button("More models").clicked() {
                        self.more_models = true;
                        if self.models.is_empty() {
                            action = Some(Action::Models);
                        }
                    }
                    if self.media == Media::Video {
                        crate::kit::row(ui, "Length", |ui| {
                            let lengths = [(5, "5 s"), (10, "10 s")];
                            changed |= crate::kit::segments(ui, &mut self.duration, &lengths);
                        });
                        if self.params.iter().any(|p| p.name == "draft") {
                            changed |= ui
                                .checkbox(&mut self.draft, "Draft (cheaper preview)")
                                .changed();
                        }
                    }
                    ui.weak(format!(
                        "Shape: {} (from project)",
                        project.canvas.aspect_name()
                    ));
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Start from");
                        let name = self
                            .start_image
                            .as_ref()
                            .and_then(|p| p.file_name())
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| "Nothing".into());
                        egui::ComboBox::from_id_salt("higgsfield_start")
                            .icon(crate::kit::caret)
                            .selected_text(name)
                            .width(132.0)
                            .show_ui(ui, |ui| {
                                changed |= ui
                                    .selectable_value(&mut self.start_image, None, "Nothing")
                                    .changed();
                                for asset in
                                    project.assets.iter().filter(|a| a.kind == AssetKind::Image)
                                {
                                    let label = Path::new(&asset.path)
                                        .file_name()
                                        .unwrap_or_default()
                                        .to_string_lossy();
                                    if ui
                                        .selectable_label(
                                            self.start_image
                                                .as_ref()
                                                .is_some_and(|p| *p == dir.join(&asset.path)),
                                            label,
                                        )
                                        .clicked()
                                    {
                                        self.start_image = Some(dir.join(&asset.path));
                                        changed = true;
                                    }
                                }
                            });
                        if ui
                            .add_enabled(
                                !self.busy() && !self.checking,
                                egui::Button::new("This frame"),
                            )
                            .clicked()
                        {
                            action = Some(Action::Frame);
                        }
                    });
                    if self.start_image.is_some() {
                        ui.small("Checking the price already sends this picture to Higgsfield.");
                    }
                    if changed {
                        self.quote.clear();
                        if matches!(action, Some(Action::Generate)) {
                            action = None;
                        }
                    }
                }
                egui::CollapsingHeader::new("Generate settings")
                    .open(self.settings.then_some(true))
                    .show(ui, |ui| {
                        ui.add_enabled_ui(!self.busy() && !self.checking, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.label("Credits per job");
                                if ui
                                    .add(
                                        egui::DragValue::new(&mut self.limits.per_job)
                                            .range(0.0..=1_000_000.0)
                                            .speed(1.0),
                                    )
                                    .changed()
                                {
                                    self.quote.clear();
                                }
                            });
                            ui.horizontal_wrapped(|ui| {
                                ui.label("Credits per 24 hours");
                                if ui
                                    .add(
                                        egui::DragValue::new(&mut self.limits.per_day)
                                            .range(0.0..=1_000_000.0)
                                            .speed(1.0),
                                    )
                                    .changed()
                                {
                                    self.quote.clear();
                                }
                            });
                            if ui
                                .add_enabled(!self.busy(), egui::Button::new("Save limits"))
                                .clicked()
                            {
                                action = Some(Action::SaveLimits);
                                self.settings = false;
                            }
                            ui.small("The daily limit counts for all your workspaces.");
                        });
                    });
                ui.small("Costs credits, also on Unlimited plans.");
                if !self.jobs.is_empty() {
                    ui.separator();
                    ui.strong("Recent jobs");
                    for job in &self.jobs {
                        ui.push_id(&job.job_id, |ui| {
                            ui.group(|ui| {
                                ui.label(format!("{} · {}", job.model, job.status))
                                    .on_hover_text(&job.prompt);
                                ui.small(&job.job_id);
                                if let Some(path) = &job.path {
                                    if ui
                                        .add_enabled(
                                            !self.busy() && !self.checking,
                                            egui::Button::new("Show in Files"),
                                        )
                                        .clicked()
                                    {
                                        action = Some(Action::Import(path.clone()));
                                    }
                                } else if ui
                                    .add_enabled(
                                        !self.busy() && !self.checking,
                                        egui::Button::new("Check again"),
                                    )
                                    .clicked()
                                {
                                    action = Some(Action::Resume(job.job_id.clone()));
                                }
                            });
                        });
                    }
                }
            });
        if matches!(action, Some(Action::Generate)) && self.quote.value.is_none() {
            action = None;
        }
        action
    }

    fn price_ui(&mut self, ui: &mut egui::Ui) -> Option<Action> {
        let mut action = None;
        ui.separator();
        let available = !self.busy()
            && !self.checking
            && !self.models_due
            && !self.params.is_empty()
            && !self.prompt.trim().is_empty();
        if self.quote.value.is_none()
            && ui
                .add_enabled(available, egui::Button::new("Check price"))
                .clicked()
        {
            action = Some(Action::Quote);
        }
        if let (
            Some(Readiness::Ready {
                credits: balance, ..
            }),
            Some((_, price)),
        ) = (&self.readiness, &self.quote.value)
        {
            let price = *price;
            ui.label(format!(
                "{} credits · you have {} · {} left today",
                credits(price),
                credits(*balance),
                credits((self.limits.per_day - self.spent).max(0.0))
            ));
            let reason = limit_reason(price, self.spent, &self.limits, *balance);
            if ui
                .add_enabled(
                    !self.busy() && !self.checking && reason.is_none(),
                    crate::kit::filled(format!("Generate for {} credits", credits(price))),
                )
                .clicked()
            {
                action = Some(Action::Generate);
            }
            if let Some(reason) = reason {
                ui.colored_label(theme::WARN, reason);
                if ui.small_button("Change limits").clicked() {
                    self.settings = true;
                }
            }
        }
        action
    }

    /// The step being worked on, how the last one ended, and the page a sign-in waits on.
    pub fn progress_ui(&mut self, ui: &mut egui::Ui) {
        if let Some(work) = &self.work {
            ui.horizontal_wrapped(|ui| {
                theme::busy(ui);
                ui.label(format!(
                    "{} · {}s",
                    work.label,
                    work.started.elapsed().as_secs()
                ));
                if work.cancellable && ui.button("Cancel").clicked() {
                    work.stop.stop();
                }
            });
            if !self.progress.is_empty() {
                ui.small(&self.progress);
            }
            if work.cancellable && work.label == "Generating" {
                ui.small(
                    "Cancel only stops waiting. Higgsfield goes on, and you can pick it up below.",
                );
            }
        }
        if let Some(error) = &self.error {
            ui.colored_label(theme::WARN, error);
        }
        if let Some(message) = &self.message {
            ui.label(message);
        }
        if let Some(path) = &self.sign_in_page
            && ui.button("Open sign-in page").clicked()
            && let Err(error) = open::that(path)
        {
            self.error = Some(format!("Could not open the sign-in page: {error}"));
        }
    }

    /// Where the account stands and the next step, for a person who connected Higgsfield. `beside`
    /// draws after the last buttons.
    pub fn connection(
        &mut self,
        ui: &mut egui::Ui,
        beside: impl FnOnce(&mut egui::Ui),
    ) -> Option<Account> {
        let mut action = None;
        if self.checking {
            ui.horizontal(|ui| {
                theme::busy(ui);
                ui.small("Checking Higgsfield…");
            });
        }
        match &self.readiness {
            // The line above says it is being checked.
            None => {}
            Some(Readiness::NotInstalled) => {
                ui.label(
                    "Higgsfield's own tool is missing. Run this in a terminal, then check again.",
                );
                let command = if cfg!(target_os = "macos") {
                    "brew install higgsfield-ai/tap/higgsfield"
                } else {
                    "npm install -g @higgsfield/cli"
                };
                ui.add(egui::Label::new(egui::RichText::new(command).monospace()).wrap());
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Copy command").clicked() {
                        ui.ctx().copy_text(command.into());
                    }
                    ui.hyperlink_to("Instructions", "https://higgsfield.ai/cli");
                });
            }
            Some(Readiness::SignedOut) => {
                ui.label("Higgsfield is signed out.");
                if ui
                    .add_enabled(!self.busy(), crate::kit::filled("Sign in to Higgsfield"))
                    .clicked()
                {
                    action = Some(Account::Login);
                }
                ui.small("VeeCut never sees your Higgsfield password.");
            }
            Some(Readiness::NoWorkspace) => {
                ui.label("Choose a Higgsfield billing workspace.");
                for (id, name) in &self.workspaces {
                    if ui
                        .add_enabled(!self.busy(), egui::Button::new(name))
                        .clicked()
                    {
                        action = Some(Account::Workspace(id.clone()));
                    }
                }
                if self.workspaces.is_empty() {
                    ui.small("No workspaces found. Check your account at higgsfield.ai.");
                }
            }
            // Drawn below, folded, so the prompt keeps its room in a small window.
            Some(Readiness::Ready { .. }) => {}
            Some(Readiness::CheckFailed(error)) => {
                ui.colored_label(theme::WARN, error);
            }
        }
        let ready = match &self.readiness {
            Some(Readiness::Ready { plan, credits }) => Some((plan.clone(), *credits)),
            _ => None,
        };
        let Some((mut plan, balance)) = ready else {
            ui.horizontal_wrapped(|ui| {
                if self.check_again(ui) {
                    action = Some(Account::Check);
                }
                beside(ui);
            });
            return action;
        };
        if let Some(first) = plan.get_mut(..1) {
            first.make_ascii_uppercase();
        }
        ui.label(format!("Higgsfield · {} credits", credits(balance)));
        egui::CollapsingHeader::new("Account")
            .id_salt("higgsfield_account")
            .default_open(self.sign_out)
            .show(ui, |ui| {
                ui.small(format!(
                    "{plan} plan · today {} of {} credits",
                    credits(self.spent),
                    credits(self.limits.per_day)
                ));
                if self.sign_out {
                    ui.label("Sign out of Higgsfield on this computer?");
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(!self.busy(), egui::Button::new("Sign out now"))
                            .clicked()
                        {
                            self.sign_out = false;
                            action = Some(Account::Logout);
                        }
                        if ui.button("Keep signed in").clicked() {
                            self.sign_out = false;
                        }
                    });
                }
                ui.horizontal_wrapped(|ui| {
                    if !self.sign_out
                        && ui
                            .add_enabled(
                                !self.busy() && !self.checking,
                                egui::Button::new("Sign out"),
                            )
                            .clicked()
                    {
                        self.sign_out = true;
                    }
                    if self.check_again(ui) {
                        action = Some(Account::Check);
                    }
                });
            });
        beside(ui);
        action
    }

    fn check_again(&self, ui: &mut egui::Ui) -> bool {
        let ready = !self.busy() && !self.checking;
        ui.add_enabled(ready, egui::Button::new("Check again"))
            .clicked()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edited_inputs_clear_price_and_ignore_in_flight_old_quotes() {
        let mut quote = Quote::default();
        quote.receive(0, Job::default(), 0.75);
        assert_eq!(quote.value.as_ref().unwrap().1, 0.75);
        quote.clear();
        assert!(quote.value.is_none());
        quote.clear(); // Even back to the old input needs a fresh quote.
        quote.receive(0, Job::default(), 15.0);
        assert!(quote.value.is_none());
        quote.receive(quote.revision, Job::default(), 1.5);
        assert_eq!(quote.value.unwrap().1, 1.5);
    }

    #[test]
    fn prices_preserve_fractions_and_limits_include_daily_spend() {
        assert_eq!(credits(4061.35), "4,061.35");
        assert_eq!(credits(15.0), "15");
        assert_eq!(credits(0.75), "0.75");
        assert_eq!(credits(-0.0), "0");
        let limits = Limits {
            per_job: 40.0,
            per_day: 200.0,
        };
        assert!(
            limit_reason(41.0, 0.0, &limits, 500.0)
                .unwrap()
                .contains("per-job")
        );
        assert!(
            limit_reason(15.0, 190.0, &limits, 500.0)
                .unwrap()
                .contains("daily")
        );
        assert!(
            limit_reason(15.0, 0.0, &limits, 10.0)
                .unwrap()
                .contains("Not enough")
        );
        assert!(limit_reason(15.0, 185.0, &limits, 500.0).is_none());
        assert!(limit_reason(f64::NAN, 0.0, &limits, 500.0).is_some());
    }
}
