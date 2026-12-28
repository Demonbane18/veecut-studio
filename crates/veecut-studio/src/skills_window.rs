//! The Styles window: add a style or a skill from a link, a folder or a file, see and use the styles
//! that are here, and find more. Skills that only an agent uses are in Connections, with their rows
//! from here. What it asks for runs as a [`SkillJob`]; its answer comes back to
//! [`Services::skill_job_done`].

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::Duration,
};

use eframe::egui::{Align, Key, Layout, RichText, Sense, Vec2, vec2};
use veecut_engine::skills::{Catalog, Entry, InstalledSkill, Origin};

use super::{
    Services, SkillJob, VideoKind, Workspace, egui, save_look, skills,
    styles_panel::{StyleShot, style_title},
};
use crate::{
    app::{ago, export, filename},
    icons::{self, Icon},
    kit::{self, Tone},
    theme,
};

/// The least room for the lists, so that a window with one skill does not look broken.
const LEAST: f32 = 320.0;
const SIDE: f32 = 250.0;

#[derive(Clone, Copy, Default, PartialEq)]
enum Tab {
    #[default]
    Yours,
    Find,
}

#[derive(Default)]
pub(super) struct SkillsWindow {
    pub(super) open: bool,
    /// The field had the keyboard first.
    focused: bool,
    tab: Tab,
    /// A link or a path to add.
    source: String,
    /// The style at the right, by its folder.
    chosen: Option<String>,
    /// The agent's skill whose facts show in Connections.
    opened: Option<String>,
    /// A skill for the agent that was just added.
    added: Option<String>,
    /// Scroll to it.
    reveal: bool,
    /// The person is asked whether this one goes.
    removing: Option<String>,
    doing: Option<Doing>,
    problem: Option<Problem>,
    /// What the last check or update of a skill found.
    checks: HashMap<String, Result<String, String>>,
    query: String,
    category: Option<String>,
    found: Option<Found>,
    /// The list was asked for by itself since the window opened.
    asked: bool,
    /// The last try to read the list failed.
    offline: bool,
    /// The most room a list needed. The window grows and never shrinks under the pointer.
    height: f32,
}

/// The job that runs.
struct Doing {
    at: Place,
    words: String,
}

/// Where a job was asked for, and where its answer goes.
#[derive(Clone, PartialEq)]
enum Place {
    /// The field for links and files, and a look that was saved.
    Field,
    /// A card in Find more or in Looks, by its repository or source.
    Offer(String),
    /// A skill that is here.
    Skill,
    /// The list to find more in.
    List,
}

/// Why something could not be added, and what to add if the person trusts it anyway.
struct Problem {
    words: String,
    trust: Option<String>,
}

/// What the search finds in the list, by index.
struct Found {
    query: String,
    category: Option<String>,
    kind: Option<VideoKind>,
    list: String,
    good: Vec<usize>,
    rest: Vec<usize>,
}

pub(super) enum Act {
    /// To the list of what others made.
    Find,
    /// To this skill in Connections.
    Show(String),
    Job(SkillJob),
    Choose(String),
    Apply(String, PathBuf),
    OpenFolder(PathBuf),
    AskRemove(String),
    SaveLook,
    EmptyLook,
}

impl SkillsWindow {
    /// `VEECUT_STUDIO_SKILLS=1` opens it for a picture.
    pub(super) fn from_env() -> Self {
        Self {
            open: std::env::var_os("VEECUT_STUDIO_SKILLS").is_some(),
            ..Self::default()
        }
    }

    pub(super) fn begin(&mut self, job: &SkillJob) {
        let named = |verb: &str, name: &str| format!("{verb} {}", style_title(name));
        let (at, words) = match job {
            SkillJob::Refresh => return,
            SkillJob::Sync => (Place::List, "Updating the list".into()),
            SkillJob::Add(source) => {
                let at = if source.starts_with("veecut:") {
                    Place::Offer(source.clone())
                } else {
                    Place::Field
                };
                (at, format!("Adding {}", short(source)))
            }
            SkillJob::Install { repo, trusted } => {
                let at = if *trusted {
                    Place::Field
                } else {
                    Place::Offer(repo.clone())
                };
                (at, format!("Adding {}", short(repo)))
            }
            SkillJob::Update(name) => (Place::Skill, named("Updating", name)),
            SkillJob::Remove(name) => (Place::Skill, named("Removing", name)),
            SkillJob::Check(name) => (Place::Skill, named("Checking", name)),
            SkillJob::New { name, .. } => (Place::Field, named("Saving", name)),
        };
        self.problem = None;
        self.added = None;
        self.doing = Some(Doing { at, words });
    }

    pub(super) fn checked(&mut self, name: String, found: Result<String, String>) {
        self.checks.insert(name, found);
    }

    pub(super) fn forget_checks(&mut self) {
        self.checks.clear();
    }

    /// Something is being added or changed, or was, and there is a word to say about it.
    fn adds(&self) -> bool {
        let doing = self.doing.as_ref();
        doing.is_some_and(|doing| doing.at != Place::List)
            || self.added.is_some()
            || self.problem.is_some()
    }

    fn doing_at(&self, place: &Place) -> bool {
        self.doing.as_ref().is_some_and(|doing| doing.at == *place)
    }
}

/// What a check of the skill `name` says: a first line for everybody, then what a person who
/// made it wants to know. An error is what is wrong.
pub(super) fn check(ws: &Workspace, name: &str) -> Result<String, String> {
    let report = skills::check(ws, name).map_err(|error| format!("{error:#}"))?;
    if let Some(error) = report.compatibility_error {
        return Err(error);
    }
    let mut lines = vec!["Its files are in order.".to_owned()];
    if !report.fonts.is_empty() {
        lines.push(format!("Fonts: {}", report.fonts.join(", ")));
    }
    // The licence and the scripts have lines of their own.
    let notes = report.notes.into_iter().filter(|note| {
        ["Licence", "No licence file", "Scripts", "No scripts"]
            .iter()
            .all(|known| !note.starts_with(known))
    });
    lines.extend(notes);
    Ok(lines.join("\n"))
}

/// What is being added, in a few letters.
fn short(source: &str) -> String {
    if let Some(name) = source.strip_prefix("veecut:") {
        return style_title(name);
    }
    if Path::new(source).is_absolute() {
        return filename(Path::new(source));
    }
    let link = source.trim_start_matches("https://");
    match link.strip_prefix("github.com/").unwrap_or(link) {
        repo if repo.split('/').count() == 2 && !repo.contains('.') => repo_title(repo),
        _ => format!(
            "a skill from {}",
            link.split('/').next().unwrap_or_default()
        ),
    }
}

/// "Motion Graphics" for `someone/motion-graphics`, and "Someone skills" for `someone/skills`.
fn repo_title(repo: &str) -> String {
    let (owner, name) = repo.split_once('/').unwrap_or(("", repo));
    match name {
        "skills" | "skill" => format!("{} skills", style_title(owner)),
        name => style_title(name),
    }
}

/// The engine's reasons speak to people who use the command line.
fn plain(error: &str) -> String {
    let words = [
        (
            "is not in the skills catalog",
            "VeeCut does not know this one. Add it only if you trust who made it.",
        ),
        (
            "not SAFE",
            "This one is not marked safe. Add it only if you trust who made it.",
        ),
        (
            "limit on requests was reached",
            "GitHub wants a break. Try again in an hour.",
        ),
        (
            "could not reach",
            "VeeCut could not get there. Check your internet.",
        ),
        (
            "refused the request",
            "That link is private. Ask for one that anyone can open.",
        ),
        ("was not found", "There is nothing at that link."),
        (
            "is not an existing folder/archive",
            "That is not a link, a folder or a .zip.",
        ),
        (
            "source has no SKILL.md",
            "There is no skill in there. A skill has a file called SKILL.md.",
        ),
        (
            "not a zip or tar.gz",
            "That is not a .zip, or its link is private.",
        ),
        (
            "Drive folder lists no files",
            "That Drive folder is empty or private.",
        ),
        (
            "Drive folder has no .zip",
            "That Drive folder has no .zip in it.",
        ),
        (
            "archives (",
            "That Drive folder has several .zip files. Paste the link of one.",
        ),
        (
            "over 200 MB",
            "That is too big. A skill has 200 MB at most.",
        ),
        ("unsafe", "Something in there is not safe to unpack."),
        (
            "links and special files",
            "Something in there is not safe to unpack.",
        ),
    ];
    if let Some((_, words)) = words.iter().find(|(part, _)| error.contains(part)) {
        return (*words).to_owned();
    }
    // The parser draws the place of a mistake with bars and arrows, for a terminal.
    if let Some((_, place)) = error.split_once("TOML parse error at line ") {
        let line: String = place.chars().take_while(char::is_ascii_digit).collect();
        let reason = place.trim_end().lines().last().unwrap_or_default();
        return format!("Line {line} of veecut.toml: {reason}");
    }
    error.to_owned()
}

/// Where a skill is from.
fn origin(origin: &Origin) -> String {
    match origin {
        Origin::BuiltIn => "VeeCut".into(),
        Origin::Own => "You".into(),
        Origin::Catalog(repo) if repo.starts_with("veecut/") => "VeeCut".into(),
        Origin::Catalog(repo) => repo.clone(),
        Origin::Added(source) => {
            if let Some(path) = source.strip_prefix("path:") {
                filename(Path::new(path))
            } else {
                let link = source.strip_prefix("url:").unwrap_or(source);
                let link = link.split("://").last().unwrap_or(link);
                link.split('/').next().unwrap_or(link).to_owned()
            }
        }
    }
}

/// What the notes of a skill say about its licence and scripts.
struct Facts<'a> {
    licence: Option<String>,
    scripts: Option<&'a str>,
}

impl<'a> Facts<'a> {
    fn of(skill: &'a InstalledSkill) -> Self {
        let note = |start: &str| {
            let mut notes = skill.notes.iter();
            notes.find_map(|note| note.strip_prefix(start))
        };
        Self {
            licence: note("Licence: ")
                .map(str::to_owned)
                .or_else(|| note("Licence files: ").map(|names| format!("In {names}"))),
            scripts: note("Scripts found: ")
                .map(|names| names.trim_end_matches(". VeeCut never runs these")),
        }
    }
}

impl Services {
    pub(crate) fn open_skills(&mut self) {
        let window = &mut self.skills_window;
        window.open = true;
        window.focused = false;
        window.asked = false;
        window.tab = Tab::Yours;
        window.added = None;
        window.height = 0.0;
        // Somebody may have added one outside VeeCut.
        self.refresh_due = true;
    }

    /// Opens the window on the skills of others that match `query`.
    pub(crate) fn find_skills(&mut self, query: String) {
        self.open_skills();
        self.skills_window.tab = Tab::Find;
        self.skills_window.category = None;
        self.skills_window.query = query;
    }

    /// The style or skill that `words` pick, and what goes with it. Nothing is added or used by
    /// itself.
    pub(crate) fn goes_with(&self, words: &str) -> Option<(String, Vec<skills::Match>)> {
        let words = words.to_lowercase();
        let mut mine = self.my_skills.iter().filter(|skill| skill.name != "veecut");
        let picked = mine.find(|skill| veecut_engine::agent::names_it(&words, &skill.name))?;
        let title = self.skill_title(picked);
        let mut known = self.goes_with.borrow_mut();
        if known.as_ref().is_none_or(|(name, _)| *name != picked.name) {
            let catalog = self.catalog.as_ref()?;
            let found = skills::goes_with(&self.my_skills, catalog, &picked.name, 2);
            *known = Some((picked.name.clone(), found));
        }
        known.as_ref().map(|(_, found)| (title, found.clone()))
    }

    /// Whether a dropped folder or file is for the Skills window.
    pub(crate) fn skills_open(&self) -> bool {
        self.skills_window.open
    }

    pub(super) fn skill_title(&self, skill: &InstalledSkill) -> String {
        match self.style_cards.get(&skill.name) {
            Some(card) => card.title.clone(),
            None if skill.name == "veecut" => "VeeCut".into(),
            None => style_title(&skill.name),
        }
    }

    /// A job ended: shows the skill it made, or says in the window what went wrong. With the
    /// window closed, a message says it.
    pub(super) fn skill_job_done(&mut self, result: Result<(String, Vec<String>), String>) {
        let window = &mut self.skills_window;
        let place = window.doing.take().map(|doing| doing.at);
        match result {
            Ok((words, made)) => {
                if place == Some(Place::List) {
                    window.offline = false;
                    window.found = None;
                }
                if let Some(name) = made.into_iter().next() {
                    let mut mine = self.my_skills.iter();
                    let looks = mine.any(|skill| skill.name == name && skill.has_look);
                    if place == Some(Place::Field) {
                        window.source.clear();
                    }
                    if looks {
                        window.chosen = Some(name);
                        window.reveal = true;
                        if place == Some(Place::Field) {
                            window.tab = Tab::Yours;
                        }
                    } else {
                        window.added = Some(name);
                    }
                }
                if !window.open && !words.is_empty() {
                    self.notice = Some((words, false));
                }
            }
            Err(_) if window.open && place == Some(Place::List) => window.offline = true,
            Err(error) if window.open => {
                let asks = error.contains("with --force");
                let trust = asks.then(|| match place {
                    Some(Place::Offer(repo)) => repo,
                    _ => window.source.trim().to_owned(),
                });
                window.problem = Some(Problem {
                    words: plain(&error),
                    trust,
                });
            }
            Err(error) => self.notice = Some((plain(&error), true)),
        }
    }

    /// Draws the window while it is open. Gives the look to apply to the open project.
    pub fn skills_window(
        &mut self,
        ctx: &egui::Context,
        ws: &Workspace,
        shot: Option<StyleShot<'_>>,
    ) -> Option<(String, PathBuf)> {
        if !self.skills_window.open {
            return None;
        }
        let shot = shot.as_ref();
        let mut act = None;
        let dialog = kit::dialog(ctx, "Styles", 780.0, |ui| {
            self.tabs_row(ui, &mut act);
            ui.add_space(4.0);
            // One's own styles come first. A link or a file is for who looks for more, or whoever
            // dropped one here.
            if self.skills_window.tab == Tab::Find || self.skills_window.adds() {
                self.add_row(ui, &mut act);
                ui.add_space(4.0);
            }
            match self.skills_window.tab {
                Tab::Yours => self.yours(ui, ws, shot, &mut act),
                Tab::Find => self.find_more(ui, ws, shot, &mut act),
            }
        });
        self.removal(ctx, &mut act);
        if dialog.close {
            self.skills_window.open = false;
        }
        match act? {
            Act::SaveLook => {
                if let Some(shot) = shot {
                    self.open_save_look(ws, shot);
                }
            }
            Act::Apply(name, dir) => {
                self.skills_window.open = false;
                return Some((name, dir));
            }
            other => self.skill_act(ws, other),
        }
        None
    }

    /// Does what was pressed about a skill, in this window or in Connections.
    fn skill_act(&mut self, ws: &Workspace, act: Act) {
        match act {
            Act::Find => {
                self.connections.open = false;
                self.open_skills();
                self.skills_window.tab = Tab::Find;
            }
            Act::Show(name) => {
                self.skills_window.open = false;
                self.open_connections(None);
                self.skills_window.opened = Some(name);
                self.skills_window.reveal = true;
            }
            Act::Job(job) => self.skill_job(ws, job),
            Act::Choose(name) => self.skills_window.chosen = Some(name),
            Act::AskRemove(name) => self.skills_window.removing = Some(name),
            Act::OpenFolder(dir) => {
                if let Err(error) = export::reveal(&dir) {
                    self.skills_window.problem = Some(Problem {
                        words: format!("Could not open that folder: {error}"),
                        trust: None,
                    });
                }
            }
            Act::EmptyLook => self.open_empty_look(),
            // Only for an open project, which the caller has.
            Act::SaveLook | Act::Apply(..) => {}
        }
    }

    /// The skills that only an agent uses, in Connections: what each is for, and with a press its
    /// facts.
    pub(super) fn agent_skill_rows(&mut self, ui: &mut egui::Ui) -> Option<Act> {
        let mut act = None;
        ui.horizontal(|ui| {
            ui.heading("Skills for your agent");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Find more").clicked() {
                    act = Some(Act::Find);
                }
            });
        });
        if let Some(problem) = &self.skills_window.problem {
            kit::finding(ui, Tone::Warn, &problem.words, |_| {});
        }
        let busy = self.skills_busy;
        for skill in self.my_skills.iter().filter(|skill| !skill.has_look) {
            let title = self.skill_title(skill);
            let open = self.skills_window.opened.as_deref() == Some(skill.name.as_str());
            let (row, ()) = kit::Entry::new(&title, &about(skill))
                .icon(Icon::ROBOT)
                .chosen(open)
                .show(ui, |ui| {
                    let more = format!("More for {title}");
                    let more = ui.add(kit::icon_button(Icon::DOTS_THREE, &more));
                    kit::menu(&more, |ui| menu(ui, skill, busy, &mut act));
                    if warning(skill, None).is_some() {
                        let (rect, _) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
                        let sign = Icon::WARNING.filled(true);
                        sign.paint(ui.painter(), rect.center(), theme::WARN);
                    }
                });
            if open {
                ui.indent(&skill.name, |ui| {
                    let check = self.skills_window.checks.get(&skill.name);
                    ui.weak(about(skill));
                    findings(ui, skill, None, check);
                    facts(ui, skill, None, check);
                });
            }
            if open && self.skills_window.reveal && !ui.is_sizing_pass() {
                self.skills_window.reveal = false;
                ui.scroll_to_rect(row.rect, Some(Align::Center));
            }
            if row.clicked() {
                self.skills_window.opened = (!open).then(|| skill.name.clone());
            }
        }
        act
    }

    /// Asks what has to be asked about a skill, over Connections, and does what was pressed there.
    pub(super) fn agent_skill_act(
        &mut self,
        ctx: &egui::Context,
        ws: &Workspace,
        mut act: Option<Act>,
    ) {
        self.removal(ctx, &mut act);
        if let Some(act) = act {
            self.skill_act(ws, act);
        }
    }

    /// The field for a link or a path, always at the top. While something runs it says what, and
    /// what went wrong stands under it.
    fn add_row(&mut self, ui: &mut egui::Ui, act: &mut Option<Act>) {
        let busy = self.skills_busy;
        let window = &mut self.skills_window;
        let right = Layout::right_to_left(Align::Center);
        let mut chosen = None;
        ui.allocate_ui_with_layout(vec2(ui.available_width(), 32.0), right, |ui| {
            ui.add_enabled_ui(!busy, |ui| {
                let folder = ui.add(kit::icon_button(Icon::FOLDER_OPEN, "Choose a file"));
                kit::menu(&folder, |ui| {
                    if kit::menu_row(ui, Icon::FOLDER, "Folder", "").clicked() {
                        chosen = rfd::FileDialog::new().pick_folder();
                    }
                    if kit::menu_row(ui, Icon::FILE, ".zip file", "").clicked() {
                        chosen = rfd::FileDialog::new()
                            .add_filter("Skill", &["zip", "tgz", "gz"])
                            .pick_file();
                    }
                });
            });
            let ready = !busy && !window.source.trim().is_empty();
            let mut add = ui.add_enabled(ready, kit::filled("Add")).clicked();
            let doing = window.doing.as_ref();
            if let Some(doing) = doing.filter(|doing| doing.at != Place::List) {
                let room = vec2(ui.available_width(), 30.0);
                let (mut rect, row) = ui.allocate_exact_size(room, Sense::hover());
                let words = &doing.words;
                row.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, words));
                ui.painter()
                    .rect_filled(rect, theme::RADIUS, theme::BG_PANEL);
                let arc = rect.with_max_x(rect.left() + 32.0);
                ui.place(arc, |ui: &mut egui::Ui| theme::busy(ui));
                rect.min.x = arc.right() + 2.0;
                kit::line(ui, rect, words, theme::TEXT, Align::Min);
            } else {
                let field = egui::TextEdit::singleline(&mut window.source)
                    .prefix(Icon::LINK)
                    .hint_text("Paste a link, or drop a folder or .zip")
                    .margin(egui::Margin::symmetric(8, 6))
                    .desired_width(f32::INFINITY);
                let field = ui.add(field).accessible_name("Link or file to add");
                if field.changed() {
                    window.problem = None;
                }
                let entered = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                add |= ready && entered;
            }
            if add {
                *act = Some(Act::Job(SkillJob::Add(window.source.trim().to_owned())));
            }
        });
        if let Some(path) = chosen {
            *act = Some(Act::Job(SkillJob::Add(path.display().to_string())));
        }
        if let Some(name) = &window.added {
            let words = format!("{} is there for your agent.", style_title(name));
            kit::finding(ui, Tone::Good, &words, |ui| {
                if ui.button("Show it").clicked() {
                    *act = Some(Act::Show(name.clone()));
                }
            });
        }
        if let Some(problem) = &window.problem {
            kit::finding(ui, Tone::Warn, &problem.words, |ui| {
                if let Some(repo) = &problem.trust
                    && ui.button("Add anyway").clicked()
                {
                    *act = Some(Act::Job(SkillJob::Install {
                        repo: repo.clone(),
                        trusted: true,
                    }));
                }
            });
        }
    }

    fn tabs_row(&mut self, ui: &mut egui::Ui, act: &mut Option<Act>) {
        ui.horizontal(|ui| {
            let tabs = [(Tab::Yours, "Yours"), (Tab::Find, "Find more")];
            kit::segments(ui, &mut self.skills_window.tab, &tabs);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let find = self.skills_window.tab == Tab::Find;
                if self.skills_busy && self.skills_window.doing.is_none()
                    || self.skills_window.doing_at(&Place::List)
                {
                    theme::busy(ui);
                    return;
                }
                let updated = self.catalog.as_ref().filter(|_| find).map(|catalog| {
                    let age = chrono::Utc::now() - catalog.fetched_at;
                    ago(age.to_std().unwrap_or(Duration::ZERO))
                });
                let (name, job) = if find {
                    ("Update the list", SkillJob::Sync)
                } else {
                    ("Look again", SkillJob::Refresh)
                };
                let icon = kit::icon_button(Icon::ARROWS_CLOCKWISE, name);
                let icon = icon.keys(updated.unwrap_or_default());
                if ui.add_enabled(!self.skills_busy, icon).clicked() {
                    *act = Some(Act::Job(job));
                }
            });
        });
    }

    /// How high the lists are: what the longest needed so far, up to the window.
    fn list_height(&self, ui: &egui::Ui) -> f32 {
        let most = ui.available_height().max(100.0);
        self.skills_window.height.max(LEAST).min(most)
    }

    fn yours(
        &mut self,
        ui: &mut egui::Ui,
        ws: &Workspace,
        shot: Option<&StyleShot<'_>>,
        act: &mut Option<Act>,
    ) {
        let looks = (0..self.my_skills.len()).filter(|&index| self.my_skills[index].has_look);
        let looks: Vec<usize> = looks.collect();
        if looks.is_empty() {
            if self.skills_busy {
                ui.vertical_centered(theme::busy);
            } else {
                let words = "No styles yet";
                if kit::empty(ui, Icon::PALETTE, words, Some("Find more")) {
                    self.skills_window.tab = Tab::Find;
                }
            }
            return;
        }
        let applied = shot.and_then(|shot| Some(shot.project.style.as_ref()?.name.as_str()));
        let named = |name: &str| {
            let mut all = looks.iter().copied();
            all.find(|&index| self.my_skills[index].name == name)
        };
        let chosen = self.skills_window.chosen.as_deref().and_then(named);
        let chosen = chosen.or_else(|| applied.and_then(named));
        let chosen = chosen.unwrap_or(looks[0]);

        let height = self.list_height(ui);
        let side = if ui.available_width() < 700.0 {
            SIDE - 40.0
        } else {
            SIDE
        };
        let left = ui.available_width() - side - 14.0;
        let down = Layout::top_down(Align::Min);
        let mut needed: f32 = 0.0;
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.allocate_ui_with_layout(vec2(left, height), down, |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let list = scroll("skills list", height).show(ui, |ui| {
                    ui.set_width(ui.available_width() - 10.0);
                    self.look_cards(ui, ws, shot, &looks, chosen, applied, act);
                });
                needed = needed.max(list.content_size.y);
            });
            ui.add_space(14.0);
            ui.allocate_ui_with_layout(vec2(side, height), down, |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let side = scroll("skill side", height).show(ui, |ui| {
                    ui.set_width(ui.available_width() - 8.0);
                    self.side(ui, ws, shot, chosen, applied, height, act);
                    kit::follow_focus(ui);
                });
                needed = needed.max(side.content_size.y);
            });
        });
        self.skills_window.reveal = false;
        self.grow(ui, needed);
    }

    /// The first pass only measures, in less room than there is, so what it needs says nothing.
    fn grow(&mut self, ui: &egui::Ui, needed: f32) {
        if !ui.is_sizing_pass() {
            let window = &mut self.skills_window;
            window.height = window.height.max(needed.ceil());
        }
    }

    #[expect(clippy::too_many_arguments, reason = "each is one part of the cards")]
    fn look_cards(
        &mut self,
        ui: &mut egui::Ui,
        ws: &Workspace,
        shot: Option<&StyleShot<'_>>,
        looks: &[usize],
        chosen: usize,
        applied: Option<&str>,
        act: &mut Option<Act>,
    ) {
        let shape = shot.map_or(0.8, |shot| {
            let canvas = &shot.project.canvas;
            (canvas.width as f32 / canvas.height.max(1) as f32).clamp(0.8, 1.5)
        });
        let place = looks.iter().position(|&index| index == chosen);
        let reveal = place.filter(|_| self.skills_window.reveal);
        // Nothing takes the keyboard in the first pass, which only measures.
        let focus = !self.skills_window.focused && !ui.is_sizing_pass();
        self.skills_window.focused |= focus;
        let busy = self.skills_busy;
        let titles: Vec<String> = looks
            .iter()
            .map(|&index| self.skill_title(&self.my_skills[index]))
            .collect();
        let (previews, cards) = (&mut self.library_previews, &self.style_cards);
        let all = &self.my_skills;
        kit::card_grid_from(ui, 136.0, looks.len() + 1, shape, reveal, |ui, index| {
            let Some(&at) = looks.get(index) else {
                let name = match shot {
                    Some(_) => save_look::TITLE,
                    None => "New style",
                };
                ui.add_enabled_ui(!busy, |ui| {
                    let card = kit::Card::new(name).without_plus();
                    let shown = card.show(ui, |ui, area| {
                        let ink = theme::TEXT_MUTED;
                        Icon::PLUS
                            .size(26.0)
                            .paint(ui.painter(), area.center(), ink);
                    });
                    if shown.card.clicked() {
                        *act = Some(match shot {
                            Some(_) => Act::SaveLook,
                            None => Act::EmptyLook,
                        });
                    }
                    if shot.is_some() {
                        kit::card_menu(ui, &shown.card, name, |ui| {
                            if kit::menu_row(ui, Icon::PLUS, "Start empty", "").clicked() {
                                *act = Some(Act::EmptyLook);
                            }
                        });
                    }
                });
                return;
            };
            let skill = &all[at];
            let card = cards.get(&skill.name);
            let title = &titles[index];
            let note = if applied == Some(skill.name.as_str()) {
                "Applied"
            } else {
                ""
            };
            let shown = kit::Card::new(title)
                .note(note)
                .selected(at == chosen)
                .without_plus()
                .show(ui, |ui, area| {
                    match card {
                        Some(card) => previews.style(ui, area, ws, shot, skill, card, None),
                        None => {
                            let icon = Icon::PALETTE.size(26.0);
                            icon.paint(ui.painter(), area.center(), theme::TEXT_FAINT);
                        }
                    }
                    if warning(skill, card).is_some() {
                        let center = area.left_top() + vec2(15.0, 15.0);
                        ui.painter().circle_filled(center, 11.0, theme::IMAGE_BADGE);
                        let sign = Icon::WARNING.size(14.0).filled(true);
                        sign.paint(ui.painter(), center, theme::WARN);
                    }
                });
            if focus && at == chosen {
                shown.card.request_focus();
            }
            if shown.card.clicked() {
                *act = Some(Act::Choose(skill.name.clone()));
            }
            if shown.add && shot.is_some() && card.is_some_and(super::StyleCard::available) {
                *act = Some(Act::Apply(skill.name.clone(), skill.dir.clone()));
            }
            kit::card_menu(ui, &shown.card, title, |ui| menu(ui, skill, busy, act));
        });
    }

    /// The chosen style: how it looks, what it is for, and what can be done with it.
    #[expect(clippy::too_many_arguments, reason = "each is one part of the side")]
    fn side(
        &mut self,
        ui: &mut egui::Ui,
        ws: &Workspace,
        shot: Option<&StyleShot<'_>>,
        chosen: usize,
        applied: Option<&str>,
        height: f32,
        act: &mut Option<Act>,
    ) {
        let skill = &self.my_skills[chosen];
        let card = self.style_cards.get(&skill.name);
        let title = self.skill_title(skill);
        let busy = self.skills_busy;
        if let Some(card) = card {
            let room = vec2(
                ui.available_width(),
                (ui.available_width() / 0.8).min(height * 0.5),
            );
            let (area, _) = ui.allocate_exact_size(room, Sense::hover());
            self.library_previews
                .style(ui, area, ws, shot, skill, card, None);
        }
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let more = format!("More for {title}");
                let more = ui.add(kit::icon_button(Icon::DOTS_THREE, &more));
                kit::menu(&more, |ui| menu(ui, skill, busy, act));
                let rest = ui.available_size_before_wrap();
                let (rect, name) = ui.allocate_exact_size(rest, Sense::hover());
                name.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &title));
                let words = RichText::new(&title).text_style(egui::TextStyle::Heading);
                if kit::line(ui, rect, words, theme::TEXT, Align::Min) {
                    name.on_hover_text(&title);
                }
            });
        });
        if !skill.description.is_empty() {
            let font = egui::TextStyle::Body.resolve(ui.style());
            let mut words =
                egui::text::LayoutJob::simple(about(skill), font, theme::TEXT_MUTED, 0.0);
            words.wrap.max_rows = 6;
            ui.label(words);
        }
        let check = self.skills_window.checks.get(&skill.name);
        findings(ui, skill, card, check);
        if shot.is_some() && card.is_some_and(super::StyleCard::available) {
            ui.add_space(2.0);
            let again = applied == Some(skill.name.as_str());
            let words = if again { "Apply again" } else { "Apply" };
            let wide = vec2(ui.available_width(), 32.0);
            ui.add_enabled_ui(!busy, |ui| {
                if ui.add_sized(wide, kit::filled(words)).clicked() {
                    *act = Some(Act::Apply(skill.name.clone(), skill.dir.clone()));
                }
            });
        }
        kit::section(
            ui,
            "Details",
            false,
            |_| {},
            |ui| facts(ui, skill, card, check),
        );
    }

    /// Asks once before a skill goes.
    fn removal(&mut self, ctx: &egui::Context, act: &mut Option<Act>) {
        let Some(name) = self.skills_window.removing.take() else {
            return;
        };
        let Some(skill) = self.my_skills.iter().find(|skill| skill.name == name) else {
            return;
        };
        let title = format!("Remove {}?", self.skill_title(skill));
        let mut words = match skill.origin {
            Origin::Own => "Its folder is deleted.".to_owned(),
            _ => "You can add it again later.".to_owned(),
        };
        if skill.has_look {
            words += " Edits that use its fonts, pictures or sounds lose them.";
        }
        let dialog = kit::dialog(ctx, &title, 380.0, |ui| {
            ui.label(words);
            kit::buttons(ui, |ui| {
                let remove = ui.add_enabled(!self.skills_busy, kit::filled("Remove"));
                (remove.clicked(), ui.add(kit::quiet("Keep")).clicked())
            })
        });
        let (remove, keep) = dialog.inner;
        if remove {
            *act = Some(Act::Job(SkillJob::Remove(name)));
        } else if !keep && !dialog.close {
            self.skills_window.removing = Some(name);
        }
    }

    fn find_more(
        &mut self,
        ui: &mut egui::Ui,
        ws: &Workspace,
        shot: Option<&StyleShot<'_>>,
        act: &mut Option<Act>,
    ) {
        let height = self.list_height(ui);
        let top = ui.cursor().top();
        let Some(catalog) = self.catalog.take() else {
            ui.allocate_ui(vec2(ui.available_width(), height), |ui| {
                ui.set_min_height(height);
                self.no_list(ui, act);
            });
            return;
        };
        self.search_row(ui, &catalog);
        if self.skills_window.offline {
            let words = "The list could not be updated. Check your internet.";
            kit::finding(ui, Tone::Warn, words, |_| {});
        }
        let kind = shot.map(|shot| shot.project.kind);
        self.look_up(&catalog, kind);
        let found = self.skills_window.found.take().expect("just looked up");
        let query = found.query.trim().to_lowercase();
        let narrowed = !query.is_empty() || found.category.is_some();
        let fits = |entry: &&skills::StyleEntry| {
            let fits = |kind| entry.kinds.is_empty() || entry.kinds.contains(&kind);
            kind.is_none_or(fits)
        };
        let looks = skills::style_catalog().iter().filter(|entry| {
            let text = format!("{} {}", entry.title, entry.genre).to_lowercase();
            found.category.is_none() && query.split_whitespace().all(|word| text.contains(word))
        });
        let (good, more): (Vec<_>, Vec<_>) = looks.partition(|entry| !narrowed && fits(entry));
        ui.add_space(4.0);
        let used = ui.cursor().top() - top;
        let list = scroll("skills to find", (height - used).max(100.0)).show(ui, |ui| {
            ui.set_width(ui.available_width() - 10.0);
            let title = match kind {
                Some(_) => "Good for this video",
                None => "Good to start with",
            };
            let rest = if narrowed { "Styles" } else { "More styles" };
            for (title, styles) in [(title, &good), (rest, &more)] {
                if styles.is_empty() {
                    continue;
                }
                ui.heading(title);
                ui.push_id(title, |ui| {
                    // As large as the cards in Yours, however few they are.
                    let wide = 160.0 * styles.len().max(3) as f32;
                    ui.set_max_width(ui.available_width().min(wide));
                    if let Some(job) = self.offered_looks(ui, ws, 0.8, styles) {
                        *act = Some(Act::Job(job));
                    }
                });
                ui.add_space(8.0);
            }
            let rows: Vec<usize> = found.good.iter().chain(&found.rest).copied().collect();
            if !rows.is_empty() {
                ui.heading("Skills for your agent");
                let trust = "VeeCut never runs a skill's scripts. Your agent may, so add only what \
                             you trust.";
                let trust = RichText::new(trust).small().color(theme::TEXT_MUTED);
                ui.add(egui::Label::new(trust).wrap());
                self.offers(ui, &catalog, &rows, act);
            } else if good.is_empty() && more.is_empty() && narrowed {
                let icon = Icon::MAGNIFYING_GLASS;
                if kit::empty(ui, icon, "Nothing by that name", Some("Show all")) {
                    self.skills_window.query.clear();
                    self.skills_window.category = None;
                }
            }
        });
        self.grow(ui, used + list.content_size.y);
        self.skills_window.found = Some(found);
        self.catalog = Some(catalog);
    }

    /// There is no list yet: it is on its way, or there is no internet.
    fn no_list(&mut self, ui: &mut egui::Ui, act: &mut Option<Act>) {
        let window = &mut self.skills_window;
        if window.doing_at(&Place::List) {
            ui.vertical_centered(|ui| {
                ui.add_space(40.0);
                theme::busy(ui);
                ui.weak("Getting the list");
            });
            return;
        }
        // It updates itself unless config.toml says otherwise.
        let by_itself = self.config.skills.auto_sync_hours != 0 && !window.asked;
        let pressed = if window.offline {
            kit::empty(ui, Icon::WIFI_SLASH, "No internet", Some("Try again"))
        } else {
            let words = "The list is on the internet";
            kit::empty(ui, Icon::GLOBE, words, Some("Get the list"))
        };
        if (pressed || by_itself) && !self.skills_busy {
            window.asked = true;
            *act = Some(Act::Job(SkillJob::Sync));
        }
    }

    fn search_row(&mut self, ui: &mut egui::Ui, catalog: &Catalog) {
        let window = &mut self.skills_window;
        let row = vec2(ui.available_width(), 32.0);
        let right = Layout::right_to_left(Align::Center);
        ui.allocate_ui_with_layout(row, right, |ui| {
            let name = |id: &Option<String>| {
                let mut all = catalog.categories.iter();
                let category = all.find(|category| Some(&category.id) == id.as_ref());
                category.map_or("Every kind", |category| words_of(&category.title))
            };
            let kinds = egui::ComboBox::from_id_salt("skill_category")
                .icon(kit::caret)
                .width(180.0)
                .truncate()
                .selected_text(name(&window.category))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut window.category, None, "Every kind");
                    for category in &catalog.categories {
                        let id = Some(category.id.clone());
                        let words = words_of(&category.title);
                        ui.selectable_value(&mut window.category, id, words);
                    }
                });
            kinds.response.accessible_name("Kind of skill");
            let id = egui::Id::unique("skill_search");
            kit::search(ui, id, &mut window.query, "Search");
        });
    }

    /// Works out what the search finds when it, the video or the list changed.
    fn look_up(&mut self, catalog: &Catalog, kind: Option<VideoKind>) {
        let window = &mut self.skills_window;
        if window.found.as_ref().is_some_and(|found| {
            found.query == window.query
                && found.category == window.category
                && found.kind == kind
                && found.list == catalog.source_commit
        }) {
            return;
        }
        let at = |entry: &Entry| {
            let mut all = catalog.entries.iter();
            all.position(|other| std::ptr::eq(other, entry))
                .expect("an entry of this list")
        };
        let narrowed = !window.query.trim().is_empty() || window.category.is_some();
        let good: Vec<usize> = if narrowed {
            Vec::new()
        } else {
            let good = skills::recommended(catalog, kind.unwrap_or_default(), 4);
            good.into_iter().map(at).collect()
        };
        let rest = skills::search(catalog, &window.query, window.category.as_deref());
        let rest = rest.into_iter().map(at);
        window.found = Some(Found {
            query: window.query.clone(),
            category: window.category.clone(),
            kind,
            list: catalog.source_commit.clone(),
            rest: rest.filter(|index| !good.contains(index)).collect(),
            good,
        });
    }

    /// Skills of others, as cards in two columns.
    fn offers(&self, ui: &mut egui::Ui, catalog: &Catalog, rows: &[usize], act: &mut Option<Act>) {
        let columns = if ui.available_width() < 520.0 { 1 } else { 2 };
        let gap = Vec2::splat(8.0);
        kit::cells(ui, rows.len(), columns, kit::ENTRY, gap, None, |ui, at| {
            self.offer(ui, &catalog.entries[rows[at]], act);
        });
    }

    /// Add, or a tick for one that is here. `source` is what the job is about.
    fn add_or_tick(
        &self,
        ui: &mut egui::Ui,
        title: &str,
        have: bool,
        source: &str,
        job: impl FnOnce() -> SkillJob,
        act: &mut Option<Act>,
    ) {
        if have {
            let (rect, tick) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::hover());
            let words = format!("{title} is added");
            tick.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &words));
            let icon = Icon::CHECK.size(icons::TOOLBAR);
            icon.paint(ui.painter(), rect.center(), theme::OK);
        } else if matches!(&self.skills_window.doing, Some(Doing { at: Place::Offer(of), .. }) if of == source)
        {
            theme::busy(ui);
        } else {
            let add = ui.add_enabled(!self.skills_busy, egui::Button::new("Add"));
            let words = format!("Add {title}");
            let on = add.enabled();
            add.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, on, &words));
            if add.clicked() {
                *act = Some(Act::Job(job()));
            }
        }
    }

    /// A skill of somebody else: its name, a line about it, its page, and Add.
    fn offer(&self, ui: &mut egui::Ui, entry: &Entry, act: &mut Option<Act>) {
        let title = repo_title(&entry.repo);
        let owner = entry.repo.split('/').next().unwrap_or_default();
        let by = format!("By {owner}");
        let line = match entry.description.as_str() {
            "" => &by,
            about => about,
        };
        let (row, ()) = kit::Entry::new(&title, line).show(ui, |ui| {
            let have = self.installed.contains(&entry.repo);
            let job = || SkillJob::Install {
                repo: entry.repo.clone(),
                trusted: false,
            };
            self.add_or_tick(ui, &title, have, &entry.repo, job, act);
            let page = format!("Page of {title}");
            if ui
                .add(kit::icon_button(Icon::ARROW_SQUARE_OUT, &page))
                .clicked()
            {
                ui.ctx().open_url(egui::OpenUrl::new_tab(&entry.url));
            }
            if !entry.is_safe() {
                let (rect, sign) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
                let icon = Icon::WARNING.filled(true);
                icon.paint(ui.painter(), rect.center(), theme::WARN);
                sign.on_hover_text("Not marked safe");
            }
        });
        row.on_hover_ui(|ui| {
            ui.label(line);
            let safe = if entry.is_safe() {
                "marked safe"
            } else {
                "not marked safe"
            };
            let tested = if entry.tested { ", tried out" } else { "" };
            ui.weak(format!("{by}, {} stars, {safe}{tested}", entry.stars));
        });
    }
}

/// What it is for. The words that come with VeeCut's own are for agents.
pub(super) fn about(skill: &InstalledSkill) -> String {
    let ours = (origin(&skill.origin) == "VeeCut").then_some(skill.name.as_str());
    match ours {
        Some("veecut") => "How to edit with VeeCut.",
        Some("veecut-arcade") => {
            "Pixel letters, a game bar at the top and game sounds. Good for short videos."
        }
        Some("veecut-editorial") => {
            "Black and white pictures and words that appear one by one. Good for stories and long \
             talks."
        }
        Some("veecut-graphite") => {
            "White captions with one word in red handwriting. Good for talking to the camera."
        }
        Some("veecut-skylight") => {
            "Small soft captions and slow camera moves. Good for podcast clips."
        }
        Some("eyeshine") => {
            "Night woods, mist, two glowing eyes and yellow captions. Good for scary stories."
        }
        Some("gallery") => {
            "Paper cards, a graph that climbs and a blue quote card. Good for talking videos."
        }
        Some("archive-cutout") => {
            "Old photos and paper cards that land with your words. Good for short talks."
        }
        _ => return skill.description.replace('`', ""),
    }
    .into()
}

/// What a person has to know before using this skill, in one sentence.
fn warning(skill: &InstalledSkill, card: Option<&super::StyleCard>) -> Option<&'static str> {
    if skill.has_look && card.is_none() {
        return Some("VeeCut cannot read this style. Check says why.");
    }
    if card.is_some_and(|card| !card.available()) {
        return Some("It needs a newer VeeCut.");
    }
    let theirs = match &skill.origin {
        Origin::Added(_) => true,
        Origin::Catalog(repo) => !repo.starts_with("veecut/"),
        Origin::BuiltIn | Origin::Own => false,
    };
    (theirs && Facts::of(skill).licence.is_none())
        .then_some("It has no licence. Use it yourself, but do not pass it on.")
}

/// What can be done with a skill besides using it.
fn menu(ui: &mut egui::Ui, skill: &InstalledSkill, busy: bool, act: &mut Option<Act>) {
    if kit::menu_row(ui, Icon::FOLDER_OPEN, "Open folder", "").clicked() {
        *act = Some(Act::OpenFolder(skill.dir.clone()));
    }
    ui.add_enabled_ui(!busy, |ui| {
        let name = || skill.name.clone();
        if kit::menu_row(ui, Icon::SEAL_CHECK, "Check", "").clicked() {
            *act = Some(Act::Job(SkillJob::Check(name())));
        }
        if matches!(skill.origin, Origin::Added(_) | Origin::Catalog(_))
            && kit::menu_row(ui, Icon::DOWNLOAD_SIMPLE, "Update", "").clicked()
        {
            *act = Some(Act::Job(SkillJob::Update(name())));
        }
        if skill.origin != Origin::BuiltIn && kit::menu_row(ui, Icon::TRASH, "Remove", "").clicked()
        {
            *act = Some(Act::AskRemove(name()));
        }
    });
}

/// What is wrong with a skill, or that a check found it in order.
fn findings(
    ui: &mut egui::Ui,
    skill: &InstalledSkill,
    card: Option<&super::StyleCard>,
    check: Option<&Result<String, String>>,
) {
    // What a check found wrong says it better.
    if let Some(words) = warning(skill, card).filter(|_| !matches!(check, Some(Err(_)))) {
        kit::finding(ui, Tone::Warn, words, |_| {});
    }
    match check {
        Some(Ok(words)) => {
            let first = words.lines().next().unwrap_or_default();
            kit::finding(ui, Tone::Good, first, |_| {});
        }
        Some(Err(error)) => kit::finding(ui, Tone::Bad, &plain(error), |_| {}),
        None => {}
    }
}

fn facts(
    ui: &mut egui::Ui,
    skill: &InstalledSkill,
    card: Option<&super::StyleCard>,
    check: Option<&Result<String, String>>,
) {
    let facts = Facts::of(skill);
    fact(ui, "Licence", facts.licence.as_deref().unwrap_or("None"));
    fact(ui, "From", &origin(&skill.origin));
    match facts.scripts {
        Some(names) => fact(ui, "Scripts, never run by VeeCut", names),
        None => fact(ui, "Scripts", "None"),
    }
    if let Some(card) = card.filter(|card| !card.kinds.is_empty()) {
        let kinds: Vec<_> = card.kinds.iter().map(|kind| kind.label()).collect();
        fact(ui, "Good for", &kinds.join(", "));
    }
    fact(ui, "Folder", &skill.name);
    if let Some(Ok(words)) = check {
        for line in words.lines().skip(1) {
            ui.small(line);
        }
    }
}

fn fact(ui: &mut egui::Ui, name: &str, value: &str) {
    let mut line = egui::text::LayoutJob::default();
    let words = format!("{name}  ");
    for (words, color) in [(words.as_str(), theme::TEXT_MUTED), (value, theme::TEXT)] {
        let words = RichText::new(words).small().color(color);
        words.append_to(
            &mut line,
            ui.style(),
            egui::FontSelection::Default,
            Align::Center,
        );
    }
    ui.label(line);
}

/// The list's own titles start with a small picture.
fn words_of(title: &str) -> &str {
    title.trim_start_matches(|c: char| !c.is_alphanumeric())
}

fn scroll(id: &str, height: f32) -> egui::ScrollArea {
    egui::ScrollArea::vertical()
        .id_salt(id)
        .auto_shrink([false, false])
        .max_height(height)
        .min_scrolled_height(height)
}

#[cfg(all(test, unix))]
mod tests {
    use std::{fs, io::Write as _, time::Instant};

    use eframe::egui::{Event, Modifiers};
    use veecut_engine::{
        look,
        project::{Canvas, Project},
    };

    use super::*;
    use crate::testing::{Stage, find, focused, key};

    /// The window over an empty editor, in a workspace of its own.
    struct Skills {
        stage: Stage,
        ws: Workspace,
        services: Services,
    }

    impl Skills {
        fn open() -> Self {
            let home = PathBuf::from(std::env::var_os("HOME").unwrap());
            let ws = Workspace::init(&home.join("videos")).unwrap();
            let services = Services::new(&ws.root);
            let mut skills = Self {
                stage: Stage::new([960.0, 640.0]),
                ws,
                services,
            };
            skills.services.open_skills();
            skills.settle();
            skills
        }

        fn frame(&mut self, events: Vec<Event>) {
            let (services, ws) = (&mut self.services, &self.ws);
            self.stage.frame(events, |ui| {
                services.poll(ui.ctx(), ws);
                services.skills_window(ui.ctx(), ws, None);
                services.connections_window(ui.ctx(), ws);
            });
        }

        /// Until no job runs and what it brought is laid out.
        fn settle(&mut self) {
            let start = Instant::now();
            loop {
                self.frame(vec![]);
                if self.services.styles_ready() {
                    break;
                }
                assert!(start.elapsed() < Duration::from_secs(20), "still busy");
                std::thread::sleep(Duration::from_millis(5));
            }
            // The window takes up to five frames to find its size when the job ends in its first.
            for _ in 0..6 {
                self.frame(vec![]);
            }
        }

        fn press(&mut self, key_: Key) {
            self.frame(vec![key(key_, Modifiers::NONE)]);
        }

        fn click(&mut self, name: &str) {
            let at = self.stage.part(name).rect.center();
            for event in crate::testing::click_at(at) {
                self.frame(vec![event]);
            }
            // A menu or a question that opens is measured before it is drawn.
            for _ in 0..3 {
                self.frame(vec![]);
            }
        }

        /// Types in the field that has the keyboard, and presses Enter.
        fn add(&mut self, source: &str) {
            self.frame(vec![Event::Paste(source.to_owned())]);
            self.press(Key::Enter);
            self.settle();
        }

        fn sees(&self, name: &str) -> bool {
            find(&self.stage.parts, name).is_some()
        }

        /// Goes to the control called `name` with Tab, and presses Enter there.
        fn enter(&mut self, name: &str) {
            let mut passed = Vec::new();
            loop {
                let at = focused(&self.stage.ctx, &self.stage.parts);
                if at.as_deref() == Some(name) {
                    break;
                }
                passed.push(at);
                assert!(passed.len() < 60, "no Tab reaches {name}, only {passed:?}");
                self.press(Key::Tab);
                self.frame(vec![]);
            }
            self.press(Key::Enter);
            for _ in 0..3 {
                self.frame(vec![]);
            }
        }
    }

    /// The files of a look called `name`.
    fn look_files(name: &str) -> [(String, String); 2] {
        let about = format!("---\nname: {name}\ndescription: Big words for {name}.\n---\nSteps\n");
        let style = "schema = 2\n[captions]\nsize = 0.09\n".to_owned();
        [
            (format!("{name}/SKILL.md"), about),
            (format!("{name}/veecut.toml"), style),
        ]
    }

    #[test]
    fn a_folder_and_a_zip_are_added_chosen_and_in_view() {
        if !super::super::isolated(
            module_path!(),
            "a_folder_and_a_zip_are_added_chosen_and_in_view",
        ) {
            return;
        }
        let mut skills = Skills::open();
        // More looks than the window shows at once.
        for index in 0..12 {
            let pack = look::capture(&Project::new("", VideoKind::Vlog, Canvas::vertical()));
            let name = format!("mine-{index:02}");
            skills::new_skill(&skills.ws, &name, "Mine", Some(pack)).unwrap();
        }
        skills.click("Look again");
        skills.settle();
        assert!(skills.sees("Mine 00") && !skills.sees("Skylight"));

        let home = skills.ws.root.join("../downloads");
        for (path, text) in look_files("news-look") {
            fs::create_dir_all(home.join(&path).parent().unwrap()).unwrap();
            fs::write(home.join(path), text).unwrap();
        }
        assert!(!skills.sees("Link or file to add"), "one's own come first");
        skills.click("Find more");
        skills.click("Link or file to add");
        skills.add(home.join("news-look").to_str().unwrap());
        assert!(skills.sees("News Look") && skills.sees("Big words for news-look."));

        let file = home.join("zebra.zip");
        let mut zip = zip::ZipWriter::new(fs::File::create(&file).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        for (path, text) in look_files("zebra-look") {
            zip.start_file(path, options).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        skills.click("Find more");
        skills.click("Link or file to add");
        skills.add(file.to_str().unwrap());
        // Its card is the last of them all, and it is on screen.
        let cards = skills.stage.parts.iter();
        let cards = cards.filter(|part| part.name == "Zebra Look" && part.focusable);
        assert_eq!(cards.count(), 1);
        assert!(skills.sees("Big words for zebra-look."));
        assert_eq!(skills.services.skills_window.source, "");
        for root in skills.ws.skill_dirs() {
            assert!(root.join("zebra-look/veecut.toml").is_file());
        }
    }

    #[test]
    fn a_skill_without_a_look_is_with_the_agents() {
        if !super::super::isolated(module_path!(), "a_skill_without_a_look_is_with_the_agents") {
            return;
        }
        let mut skills = Skills::open();
        assert!(!skills.sees("VeeCut"), "nothing to see on a video");
        let dir = skills.ws.root.join("../downloads/reel-writer");
        fs::create_dir_all(&dir).unwrap();
        let about = "---\nname: reel-writer\ndescription: Writes hooks.\n---\nSteps\n";
        fs::write(dir.join("SKILL.md"), about).unwrap();
        skills.click("Find more");
        skills.click("Link or file to add");
        skills.add(dir.to_str().unwrap());
        assert!(!skills.sees("Reel Writer"));
        skills.click("Show it");
        assert!(!skills.services.skills_open());
        assert!(skills.sees("Reel Writer") && skills.sees("Folder  reel-writer"));
        skills.click("More for Reel Writer");
        skills.click("Remove");
        assert!(skills.sees("Remove Reel Writer?"));
        skills.click("Remove");
        skills.settle();
        assert!(!skills.sees("Reel Writer") && skills.sees("More for VeeCut"));
        skills.click("Find more");
        assert!(skills.services.skills_open() && !skills.services.connections.open);
    }

    #[test]
    fn a_mistake_is_said_and_a_stranger_is_added_only_after_another_yes() {
        if !super::super::isolated(
            module_path!(),
            "a_mistake_is_said_and_a_stranger_is_added_only_after_another_yes",
        ) {
            return;
        }
        let mut skills = Skills::open();
        skills.click("Find more");
        skills.click("Link or file to add");
        skills.add("not a link");
        assert!(skills.sees("That is not a link, a folder or a .zip."));
        assert_eq!(skills.services.skills_window.source, "not a link");
        assert!(!skills.sees("Add anyway"));

        // A repository that no list knows is asked about before anything is fetched.
        skills.services.skills_window.source.clear();
        skills.click("Link or file to add");
        skills.add("https://github.com/someone/new-skill");
        assert!(skills.sees("Add anyway"));
        assert_eq!(skills.services.my_skills.len(), 5);
    }

    #[test]
    fn removing_asks_once() {
        if !super::super::isolated(module_path!(), "removing_asks_once") {
            return;
        }
        let mut skills = Skills::open();
        let pack = look::capture(&Project::new("", VideoKind::Vlog, Canvas::vertical()));
        let dir = skills::new_skill(&skills.ws, "mine", "Mine", Some(pack)).unwrap();
        skills.click("Look again");
        skills.settle();
        skills.click("Mine");
        for answer in ["Keep", "Remove"] {
            skills.click("More for Mine");
            skills.click("Remove");
            assert!(skills.sees("Remove Mine?"));
            assert!(dir.is_dir(), "nothing goes before the answer");
            skills.click(answer);
            skills.settle();
            assert_eq!(dir.is_dir(), answer == "Keep");
        }
        assert!(!skills.sees("Mine"));
        // VeeCut's own cannot go.
        skills.click("Arcade");
        skills.click("More for Arcade");
        assert!(skills.sees("Check") && !skills.sees("Remove"));
    }

    #[test]
    fn the_keyboard_alone_is_enough() {
        if !super::super::isolated(module_path!(), "the_keyboard_alone_is_enough") {
            return;
        }
        let mut skills = Skills::open();
        let first = focused(&skills.stage.ctx, &skills.stage.parts);
        assert_eq!(first.as_deref(), Some("Arcade"), "a style has the keyboard");
        let pack = look::capture(&Project::new("", VideoKind::Vlog, Canvas::vertical()));
        let dir = skills::new_skill(&skills.ws, "mine", "Mine", Some(pack)).unwrap();
        skills.enter("Look again");
        skills.settle();
        assert!(skills.sees("Mine"));
        skills.enter("Arcade");
        skills.enter("Details");
        assert!(skills.sees("Folder  veecut-arcade"));
        skills.enter("Mine");
        skills.enter("More for Mine");
        skills.enter("Remove");
        assert!(skills.sees("Remove Mine?"));
        // Escape answers the question on top and leaves the window.
        skills.press(Key::Escape);
        skills.frame(vec![]);
        assert!(!skills.sees("Remove Mine?") && dir.is_dir());
        assert!(skills.services.skills_open());
        skills.enter("Find more");
        assert!(skills.sees("Get the list"));
        skills.press(Key::Escape);
        assert!(!skills.services.skills_open());
    }

    #[test]
    fn reasons_and_places_are_said_in_words() {
        let error = "TOML parse error at line 2, column 10\n  |\n2 | [captions\n  |          ^\n\
                     unclosed table, expected `]`\n";
        assert_eq!(
            plain(error),
            "Line 2 of veecut.toml: unclosed table, expected `]`"
        );
        for (source, words) in [
            ("path:/Users/ana/Downloads/news-look.zip", "news-look.zip"),
            ("url:https://example.com/a/news.zip?key=1", "example.com"),
        ] {
            assert_eq!(origin(&Origin::Added(source.into())), words);
        }
    }

    #[test]
    fn the_list_shows_what_is_here_and_finds_by_name() {
        if !super::super::isolated(
            module_path!(),
            "the_list_shows_what_is_here_and_finds_by_name",
        ) {
            return;
        }
        let mut skills = Skills::open();
        skills.click("Find more");
        assert!(skills.sees("Get the list"), "no list without internet");
        let entry = |repo: &str, security: &str| Entry {
            repo: repo.into(),
            url: format!("https://github.com/{repo}"),
            stars: 10,
            description: "Makes titles".into(),
            security: security.into(),
            categories: vec!["editing".into()],
            tested: false,
        };
        skills.services.catalog = Some(Catalog {
            source_commit: "1".into(),
            fetched_at: chrono::Utc::now(),
            categories: Vec::new(),
            entries: vec![
                entry("ana/big-titles", "SAFE"),
                entry("ben/skills", "CAUTION"),
            ],
        });
        skills.services.installed.insert("ana/big-titles".into());
        skills.settle();
        assert!(skills.sees("Big Titles is added") && !skills.sees("Add Big Titles"));
        skills.click("Search");
        skills.frame(vec![Event::Text("ben".into())]);
        skills.settle();
        assert!(!skills.sees("Big Titles"));
        // One that is not marked safe asks again.
        skills.click("Add Ben skills");
        skills.settle();
        assert!(skills.sees("Add anyway"));
    }
}
