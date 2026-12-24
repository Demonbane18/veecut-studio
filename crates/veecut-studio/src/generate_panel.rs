//! What Media > Generate knows: the account, the words and choices of its form, and the price for
//! exactly those. `Services` runs the Higgsfield program and draws frames off the UI thread.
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

use crate::{
    kit::{self, Tone},
    theme,
};

#[path = "generate_form.rs"]
mod form;
pub(crate) use form::Paint;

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
    /// Show the account in Connections.
    Connections,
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
    /// The job from Recent it looks for.
    pub job: Option<String>,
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
    pub prompt: String,
    pub start_image: Option<PathBuf>,
    /// The shape asked for, such as "1:1"; the project's without one.
    ratio: Option<String>,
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
    /// The limits are open.
    settings: bool,
    /// They were changed and are not in config.toml yet.
    pub limits_changed: bool,
    pub error: Option<String>,
    pub message: Option<String>,
    pub imports: Vec<(PathBuf, PathBuf)>,
    pub capture: Option<crate::app::capture::GenerateShot>,
    sign_out: bool,
    project: PathBuf,
    shape: [u32; 2],
    /// How high the part under the form was.
    footer: f32,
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
            prompt: String::new(),
            start_image: None,
            ratio: None,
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
            limits_changed: false,
            error: None,
            message: None,
            imports: Vec::new(),
            capture: None,
            sign_out: false,
            project: PathBuf::new(),
            shape: [0, 0],
            footer: 60.0,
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
            "Over your limit of {} credits each time.",
            credits(limits.per_job)
        ))
    } else if price + spent > limits.per_day {
        Some(format!(
            "Over your limit of {} credits a day. You used {}.",
            credits(limits.per_day),
            credits(spent)
        ))
    } else if price > balance {
        Some("You do not have enough credits at Higgsfield.".into())
    } else {
        None
    }
}

/// The step while a paid job runs.
pub(crate) const MAKING: &str = "Making it";

/// What the engine says it does, in fewer words and without the job's number.
fn plain(line: &str) -> &str {
    let words = [
        ("Checking the current price", "Checking the price again"),
        ("Creating a Higgsfield job", "Sending it to Higgsfield"),
        ("Waiting for Higgsfield", "Higgsfield is making it"),
        ("Downloading", "Bringing it here"),
    ];
    let known = words.iter().find(|(start, _)| line.starts_with(start));
    known.map_or(line, |(_, words)| words)
}

/// The tab before Higgsfield is connected. True when the person wants to connect it.
pub(crate) fn invitation(ui: &mut egui::Ui) -> bool {
    let words = "Pictures and video from your words";
    crate::kit::empty(ui, crate::icons::Icon::MAGIC_WAND, words, None);
    ui.vertical_centered(|ui| {
        ui.weak("Uses your Higgsfield credits.\nYou see the price first.");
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

    /// The form shows and can start from a picture.
    pub fn takes_picture(&self) -> bool {
        matches!(self.readiness, Some(Readiness::Ready { .. })) && !self.busy()
    }

    pub fn start_from(&mut self, picture: PathBuf) {
        self.start_image = Some(picture);
        self.quote.clear();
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
            job: None,
        });
        self.error = None;
        self.message = None;
        self.progress.clear();
        stop
    }

    pub fn input_params(&self) -> BTreeMap<String, String> {
        let mut params = BTreeMap::new();
        let mut given = self.params.iter();
        if let Some(ratio) = &self.ratio
            && given.any(|p| p.name == "aspect_ratio" && p.choices.iter().any(|c| c == ratio))
        {
            params.insert("aspect_ratio".into(), ratio.clone());
        }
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

    /// The step being worked on, how the last one ended, and the page a sign-in waits on.
    pub fn progress_ui(&mut self, ui: &mut egui::Ui) {
        if let Some(work) = &self.work {
            ui.horizontal(|ui| {
                theme::busy(ui);
                let words = if self.progress.is_empty() {
                    work.label
                } else {
                    plain(&self.progress)
                };
                let right = egui::Layout::right_to_left(egui::Align::Center);
                ui.with_layout(right, |ui| {
                    if work.cancellable && ui.button("Stop").clicked() {
                        work.stop.stop();
                    }
                    let seconds = work.started.elapsed().as_secs();
                    let words = format!("{words}, {seconds} s");
                    let left = egui::Layout::left_to_right(egui::Align::Center);
                    ui.with_layout(left, |ui| {
                        ui.add(egui::Label::new(words).truncate());
                    });
                });
            });
            if work.cancellable && work.label == MAKING {
                ui.weak("If you stop, Higgsfield goes on. It waits under Recent.");
            }
        }
        if let Some(error) = &self.error {
            kit::finding(ui, Tone::Bad, error, |_| {});
        }
        if let Some(message) = &self.message {
            kit::finding(ui, Tone::Good, message, |_| {});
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
                .contains("40 credits each time")
        );
        assert!(
            limit_reason(15.0, 190.0, &limits, 500.0)
                .unwrap()
                .contains("200 credits a day")
        );
        assert!(
            limit_reason(15.0, 0.0, &limits, 10.0)
                .unwrap()
                .contains("enough credits")
        );
        assert!(limit_reason(15.0, 185.0, &limits, 500.0).is_none());
        assert!(limit_reason(f64::NAN, 0.0, &limits, 500.0).is_some());
    }
}
