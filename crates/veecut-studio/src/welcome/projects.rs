//! The projects under the box: large pictures, their names, when they were last touched, and a
//! menu for everything else.

use chrono::{DateTime, Datelike, Local};

use super::*;
use crate::icons::Icon;

/// Fewer than this are seen at a glance.
const SEARCH_FROM: usize = 9;

pub(in crate::app) struct ProjectCard {
    pub(in crate::app) path: PathBuf,
    name: String,
    has_style_parts: bool,
    /// `None` when the project cannot be read.
    kind: Option<VideoKind>,
    duration: f64,
    pub(in crate::app) modified: Option<SystemTime>,
    pub(in crate::app) thumbnail: Thumbnail,
}

pub(in crate::app) enum Thumbnail {
    Pending,
    Loading,
    Ready(egui::TextureHandle),
    Unavailable,
}

/// What somebody is doing with the projects.
#[derive(Default)]
pub(super) struct View {
    query: String,
    rename: Option<(PathBuf, String)>,
    delete: Option<(PathBuf, String)>,
    /// How many clips the last run made, which stand at the front.
    pub(super) made: usize,
    /// They are to come into view.
    pub(super) reveal: bool,
}

impl Start {
    /// Leaves a project its name. False when none was being typed.
    pub(in crate::app) fn stop_renaming(&mut self) -> bool {
        self.projects.rename.take().is_some()
    }
}

/// The width of a card's picture over its height.
const SHAPE: f32 = 1.52;

/// The picture `frame` for a card: a tall or a square one stands whole in the middle, over itself
/// blurred, so that nobody is cut to a forehead and a mouth.
pub(in crate::app) fn on_card(frame: tiny_skia::Pixmap) -> egui::ColorImage {
    use image::imageops::{self, FilterType};
    let (w, h) = (frame.width(), frame.height());
    if w as f32 / h as f32 >= SHAPE * 0.85 {
        return pixmap_image(&frame);
    }
    // It has no transparent parts, so its pixels are plain ones.
    let Some(whole) = image::RgbaImage::from_raw(w, h, frame.take()) else {
        return egui::ColorImage::default();
    };
    let wide = (h as f32 * SHAPE).round() as u32;
    // The middle of it across the card. Small, a blur costs nothing and is as soft.
    let part = (w as f32 / SHAPE).round().clamp(1.0, h as f32) as u32;
    let part = imageops::crop_imm(&whole, 0, (h - part) / 2, w, part).to_image();
    let small = imageops::resize(&part, 48, 32, FilterType::Triangle);
    let mut soft = imageops::blur(&small, 2.5);
    for pixel in soft.pixels_mut() {
        for value in &mut pixel.0[..3] {
            *value = (u16::from(*value) * 11 / 20) as u8;
        }
    }
    let mut card = imageops::resize(&soft, wide, h, FilterType::CatmullRom);
    imageops::replace(&mut card, &whole, i64::from((wide - w) / 2), 0);
    egui::ColorImage::from_rgba_unmultiplied([wide as usize, h as usize], card.as_raw())
}

enum Act {
    Open,
    Rename,
    Duplicate,
    ForOlder,
    Reveal,
    Delete,
}

/// The projects, the `new` ones first and in the order of their names: the clips of one recording
/// are finished in any order. Later they still stand like that, among the others by their time.
pub(in crate::app) fn project_cards(
    workspace: &Workspace,
    new: &HashSet<PathBuf>,
) -> Result<Vec<ProjectCard>> {
    let cards = workspace.list_projects()?.into_iter().map(|(slug, path)| {
        let file = path.join(PROJECT_FILE);
        let project = Project::load(&file).ok();
        let duration = project.as_ref().map_or(0.0, Project::duration);
        ProjectCard {
            path,
            has_style_parts: project.as_ref().is_some_and(|p| !p.style_parts.is_empty()),
            kind: project.as_ref().map(|project| project.kind),
            name: project.map_or(slug, |project| project.name),
            duration,
            modified: mtime(&file),
            thumbnail: if duration > 0.0 {
                Thumbnail::Pending
            } else {
                Thumbnail::Unavailable
            },
        }
    });
    let mut cards: Vec<_> = cards.collect();
    let by_name = |card: &ProjectCard| (card.name.len(), card.name.clone());
    for run in cards.chunk_by_mut(saved_together) {
        run.sort_by_cached_key(by_name);
    }
    cards.sort_by_cached_key(|card| {
        let new = new.contains(&card.path);
        (!new, new.then(|| by_name(card)))
    });
    Ok(cards)
}

/// Whether one run saved both. Nobody saves two projects by hand within a second.
fn saved_together(a: &ProjectCard, b: &ProjectCard) -> bool {
    let (Some(a), Some(b)) = (a.modified, b.modified) else {
        return false;
    };
    let apart = a.duration_since(b).unwrap_or_else(|error| error.duration());
    apart < Duration::from_secs(1)
}

/// "Today", "Yesterday", "Monday", "Dec 19", "Dec 19, 2025".
fn when(at: DateTime<Local>, now: DateTime<Local>) -> String {
    let days = (now.date_naive() - at.date_naive()).num_days();
    match days {
        ..=0 => "Today".into(),
        1 => "Yesterday".into(),
        2..=6 => at.format("%A").to_string(),
        _ if at.year() == now.year() => at.format("%b %-d").to_string(),
        _ => at.format("%b %-d, %Y").to_string(),
    }
}

impl Studio {
    pub(super) fn projects_ui(&mut self, ui: &mut egui::Ui) {
        const GAP: egui::Vec2 = egui::vec2(16.0, 14.0);
        const LEAST: f32 = 176.0;
        if self.projects.is_empty() {
            ui.vertical_centered(|ui| {
                let open = kit::quiet((Icon::FOLDER_OPEN, "Open a project folder"));
                if ui.add(open).clicked() {
                    self.pick_project();
                }
            });
            return;
        }
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), 32.0),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                let open = kit::tool(Icon::FOLDER_OPEN, "Open a project folder");
                if ui.add(open).clicked() {
                    self.pick_project();
                }
                if self.projects.len() >= SEARCH_FROM {
                    ui.allocate_ui(egui::vec2(200.0, 30.0), |ui| {
                        let id = egui::Id::unique("start_search");
                        kit::search(ui, id, &mut self.start.projects.query, "Search");
                    });
                } else {
                    self.start.projects.query.clear();
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    let title = egui::RichText::new("Projects").text_style(theme::title());
                    let title = ui.label(title);
                    if self.start.projects.made > 1 {
                        ui.add_space(4.0);
                        let mark = egui::vec2(16.0, 16.0);
                        let (mark, _) = ui.allocate_exact_size(mark, egui::Sense::hover());
                        Icon::CHECK_CIRCLE.paint(ui.painter(), mark.center(), theme::OK);
                        ui.label(format!("{} clips are ready", self.start.projects.made));
                    }
                    if std::mem::take(&mut self.start.projects.reveal) {
                        title.scroll_to_me(Some(egui::Align::Min));
                    }
                });
            },
        );
        ui.add_space(2.0);
        let query = self.start.projects.query.trim().to_lowercase();
        let shown: Vec<usize> = (self.projects.iter().enumerate())
            .filter(|(_, card)| card.name.to_lowercase().contains(&query))
            .map(|(index, _)| index)
            .collect();
        if shown.is_empty() && !query.is_empty() {
            ui.weak("No project is called that.");
        }
        let room = ui.available_width();
        let columns = (((room + GAP.x) / (LEAST + GAP.x)) as usize).clamp(2, 5);
        let width = (room - GAP.x * (columns as f32 - 1.0)) / columns as f32;
        let height = (width / SHAPE).round() + kit::LABELS;
        let now = Local::now();
        let mut act = None;
        kit::cells(ui, shown.len(), columns, height, GAP, None, |ui, index| {
            let card = &mut self.projects[shown[index]];
            let new = self.new_projects.contains(&card.path);
            let rename = &mut self.start.projects.rename;
            if let Some(done) = card.show(ui, new, rename, now) {
                act = Some((shown[index], done));
            }
            if matches!(card.thumbnail, Thumbnail::Pending) {
                let asked = self.card_tx.send((card.path.clone(), card.modified));
                card.thumbnail = if asked.is_ok() {
                    Thumbnail::Loading
                } else {
                    Thumbnail::Unavailable
                };
            }
        });
        // A name that was typed is taken as soon as the field is left.
        if let Some((path, name)) = self
            .start
            .projects
            .rename
            .take_if(|_| ui.ctx().memory(|memory| memory.focused()).is_none())
        {
            self.rename_project(&path, name.trim());
        }
        if let Some((index, act)) = act {
            self.project_act(index, act);
        }
    }

    fn pick_project(&mut self) {
        if let Some(folder) = rfd::FileDialog::new().pick_folder() {
            self.open_from_start(folder);
        }
    }

    fn open_from_start(&mut self, path: PathBuf) {
        if let Err(error) = self.open_project(path) {
            self.notice(format!("Could not open the project: {error:#}"));
        }
    }

    fn project_act(&mut self, index: usize, act: Act) {
        let card = &self.projects[index];
        let (path, name) = (card.path.clone(), card.name.clone());
        match act {
            Act::Open => self.open_from_start(path),
            Act::Rename => self.start.projects.rename = Some((path, name)),
            Act::Delete => self.start.projects.delete = Some((path, name)),
            Act::Reveal => {
                if let Err(error) = super::super::export::reveal(&path.join(PROJECT_FILE)) {
                    self.notice(format!("Could not show the folder: {error:#}"));
                }
            }
            Act::Duplicate | Act::ForOlder => {
                let older = matches!(act, Act::ForOlder);
                let copy = if older {
                    self.workspace.copy_project_for_v3(&path, "")
                } else {
                    self.workspace.copy_project(&path, "")
                };
                match copy {
                    Ok(copy) => {
                        self.refresh_projects();
                        self.new_projects.insert(copy);
                        if older {
                            self.post_status(
                                StatusKind::Success,
                                "Copied. Check the caption times in the older editor.",
                            );
                        }
                    }
                    Err(error) => self.notice(format!("Could not copy the project: {error:#}")),
                }
            }
        }
    }

    fn rename_project(&mut self, path: &Path, name: &str) {
        let same = |card: &ProjectCard| card.path == path && card.name == name;
        if name.is_empty() || self.projects.iter().any(same) {
            return;
        }
        let set = Op::Set {
            path: "/name".into(),
            value: json!(name),
        };
        let renamed = self
            .workspace
            .edit_project(path, |project| ops::apply(project, &set).map(drop));
        match renamed {
            Ok(_) => self.refresh_projects(),
            Err(error) => self.notice(format!("Could not rename the project: {error:#}")),
        }
    }

    /// Asks before a project goes to the system's bin, where it can be brought back from.
    pub(super) fn delete_dialog(&mut self, ctx: &egui::Context) {
        let Some((path, name)) = &self.start.projects.delete else {
            return;
        };
        let title = format!("Delete \"{name}\"?");
        let answer = kit::dialog(ctx, &title, 380.0, |ui| {
            ui.label(format!(
                "The edit goes to the {BIN}. Your videos and exports stay."
            ));
            kit::buttons(ui, |ui| {
                let yes = ui.add(kit::filled((Icon::TRASH, "Delete"))).clicked();
                let no = ui.add(kit::quiet("Keep it")).clicked();
                if yes { Some(true) } else { no.then_some(false) }
            })
        });
        let Some(yes) = answer.inner.or(answer.close.then_some(false)) else {
            return;
        };
        let path = path.clone();
        self.start.projects.delete = None;
        if yes {
            match to_bin(&path) {
                Ok(()) => self.refresh_projects(),
                Err(error) => self.notice(format!("Could not delete the project: {error}")),
            }
        }
    }
}

/// What the system calls its bin.
pub(in crate::app) const BIN: &str = if cfg!(windows) {
    "Recycle Bin"
} else {
    "Trash"
};

/// Moves a file or a folder to the system's bin.
pub(in crate::app) fn to_bin(path: &Path) -> Result<(), trash::Error> {
    #[allow(unused_mut)]
    let mut bin = trash::TrashContext::new();
    #[cfg(target_os = "macos")]
    {
        use trash::macos::{DeleteMethod, TrashContextExtMacos as _};
        // The other way asks for permission to control Finder.
        bin.set_delete_method(DeleteMethod::NsFileManager);
    }
    bin.delete(path)
}

impl ProjectCard {
    #[cfg(test)]
    pub(super) fn name(&self) -> &str {
        &self.name
    }

    /// The card, with its name to type in while it is renamed.
    fn show(
        &self,
        ui: &mut egui::Ui,
        new: bool,
        rename: &mut Option<(PathBuf, String)>,
        now: DateTime<Local>,
    ) -> Option<Act> {
        let whole = ui.max_rect();
        let time = self.modified.map(|at| when(at.into(), now));
        let under = match (self.kind, time) {
            (None, _) => "Cannot be read".into(),
            (Some(_), Some(time)) if new => format!("New · {time}"),
            (Some(_), time) => time.unwrap_or_default(),
        };
        let note = if self.duration > 0.0 {
            short_duration(self.duration)
        } else {
            String::new()
        };
        let renaming = rename.as_ref().is_some_and(|(path, _)| *path == self.path);
        let card = kit::Card::new(if renaming { " " } else { &self.name });
        let under = if renaming { " " } else { &under };
        let card = card.under(under).note(&note).without_plus();
        let picked = card.show(ui, |ui, rect| match &self.thumbnail {
            Thumbnail::Ready(picture) => kit::cover(ui, rect, picture),
            Thumbnail::Loading | Thumbnail::Pending => {}
            Thumbnail::Unavailable => {
                let icon = Icon::FILM_SLATE.size(28.0);
                icon.paint(ui.painter(), rect.center(), theme::TEXT_FAINT);
            }
        });
        let card = picked.card.on_hover_cursor(egui::CursorIcon::PointingHand);
        let mut act = None;
        // The menu's button shows for the pointer and for the keyboard, and while it is open.
        let corner = egui::Rect::from_min_size(
            egui::pos2(whole.right() - 32.0, whole.top() + 6.0),
            egui::Vec2::splat(26.0),
        );
        let more = ui.interact(corner, card.id.with("more"), egui::Sense::click());
        let name = format!("More for {}", self.name);
        more.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
        let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&more));
        if ui.rect_contains_pointer(whole) || card.has_focus() || more.has_focus() || open {
            ui.painter().rect_filled(corner, 7, theme::IMAGE_BADGE);
            Icon::DOTS_THREE
                .size(18.0)
                .paint(ui.painter(), corner.center(), egui::Color32::WHITE);
            kit::ring(ui, &more, corner, 7);
        }
        act = kit::menu(&more, |ui| self.menu(ui)).flatten().or(act);
        card.context_menu(|ui| {
            ui.set_width(220.0);
            ui.spacing_mut().item_spacing.y = 2.0;
            act = self.menu(ui).or(act.take());
        });
        if let Some((_, name)) = rename.as_mut().filter(|_| renaming) {
            let rect = whole.with_min_y(whole.bottom() - kit::LABELS + 2.0);
            let field = egui::TextEdit::singleline(name).desired_width(f32::INFINITY);
            let field = ui.place(rect.with_max_y(rect.top() + 24.0), field);
            let field = field.accessible_name("Project name");
            if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
                *rename = None;
            } else if !field.lost_focus() {
                field.request_focus();
            }
        } else if card.clicked() {
            act = Some(Act::Open);
        }
        act
    }

    fn menu(&self, ui: &mut egui::Ui) -> Option<Act> {
        let mut act = None;
        let mut row = |ui: &mut egui::Ui, icon, words, chosen| {
            if kit::menu_row(ui, icon, words, "").clicked() {
                act = Some(chosen);
                ui.close();
            }
        };
        if self.kind.is_some() {
            row(ui, Icon::ARROW_SQUARE_OUT, "Open", Act::Open);
            row(ui, Icon::PENCIL_SIMPLE, "Rename", Act::Rename);
            row(ui, Icon::COPY, "Duplicate", Act::Duplicate);
        }
        row(ui, Icon::FOLDER_OPEN, "Show in folder", Act::Reveal);
        if self.has_style_parts {
            row(
                ui,
                Icon::CLOCK_COUNTER_CLOCKWISE,
                "Copy for older editors",
                Act::ForOlder,
            );
        }
        ui.separator();
        row(ui, Icon::TRASH, "Delete", Act::Delete);
        act
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone as _;

    #[test]
    fn a_tall_video_is_whole_on_its_card() {
        let mut frame = tiny_skia::Pixmap::new(90, 160).unwrap();
        frame.fill(tiny_skia::Color::WHITE);
        let red = tiny_skia::Color::from_rgba8(255, 0, 0, 255);
        let mut paint = tiny_skia::Paint::default();
        paint.set_color(red);
        // A head at the very top and feet at the very bottom.
        for y in [0.0, 150.0] {
            let part = tiny_skia::Rect::from_xywh(0.0, y, 90.0, 10.0).unwrap();
            frame.fill_rect(part, &paint, tiny_skia::Transform::identity(), None);
        }
        let card = on_card(frame);
        let [wide, tall] = card.size;
        assert!((wide as f32 / tall as f32 - SHAPE).abs() < 0.02);
        let middle = |y: usize| card.pixels[y * wide + wide / 2];
        assert_eq!(middle(2), egui::Color32::RED);
        assert_eq!(middle(tall / 2), egui::Color32::WHITE);
        assert_eq!(middle(tall - 3), egui::Color32::RED);
    }

    #[test]
    fn clips_of_one_run_stand_as_they_are_numbered() {
        let temp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(temp.path()).unwrap();
        let start = SystemTime::now() - Duration::from_secs(600);
        // The clips are saved within a moment, the last one last.
        let saved = [
            ("Vlog", 0),
            ("Talk clip 1", 60_000),
            ("Talk clip 2", 60_008),
            ("Talk clip 10", 60_013),
            ("Later", 90_000),
        ];
        let mut made = HashSet::new();
        for (name, after) in saved {
            let kind = VideoKind::default();
            let (dir, _) = ws.create_project(name, kind, Canvas::square()).unwrap();
            let file = std::fs::File::options()
                .write(true)
                .open(dir.join(PROJECT_FILE));
            let at = start + Duration::from_millis(after);
            file.unwrap().set_modified(at).unwrap();
            if name.contains("clip") {
                made.insert(dir);
            }
        }
        let names = |new: &HashSet<PathBuf>| -> Vec<String> {
            let cards = project_cards(&ws, new).unwrap();
            cards.into_iter().map(|card| card.name).collect()
        };
        let clips = ["Talk clip 1", "Talk clip 2", "Talk clip 10"];
        let front = [&clips[..], &["Later", "Vlog"]].concat();
        assert_eq!(names(&made), front);
        // The same after VeeCut was closed and opened.
        let later = [&["Later"], &clips[..], &["Vlog"]].concat();
        assert_eq!(names(&HashSet::new()), later);
    }

    #[test]
    fn days_are_named_as_people_name_them() {
        let day = |y, m, d, h| Local.with_ymd_and_hms(y, m, d, h, 30, 0).unwrap();
        let now = day(2026, 12, 24, 1);
        for (at, words) in [
            (day(2026, 12, 24, 0), "Today"),
            // Two hours ago, and yesterday all the same.
            (day(2026, 12, 23, 23), "Yesterday"),
            (day(2026, 12, 21, 9), "Monday"),
            (day(2026, 12, 17, 9), "Dec 17"),
            (day(2025, 12, 24, 9), "Dec 24, 2025"),
            // A clock that was wrong once.
            (day(2026, 12, 25, 9), "Today"),
        ] {
            assert_eq!(when(at, now), words);
        }
    }
}
