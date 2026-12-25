//! Media: the project's files, free stock footage to find, pictures to generate, and the credits of
//! what was found.
use std::collections::{HashMap, HashSet};
use std::sync::mpsc;

use veecut_engine::strip::{self, Strip};

use super::*;
use crate::services::{Card, KeyService};

mod credits;
mod files;

pub(in crate::app) use files::{Done, Job, in_order};

/// The id of the search field over the files.
pub(in crate::app) const SEARCH: &str = "media_file_search";

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(in crate::app) enum Part {
    #[default]
    Files,
    Stock,
    Generate,
    Credits,
}

#[derive(Default)]
pub(in crate::app) struct Media {
    pub part: Part,
    pub filter: FileFilter,
    pub selected: Option<String>,
    /// A file to scroll to and select once it is listed.
    pub reveal: Option<PathBuf>,
    /// An open question about a file.
    pub ask: Option<files::Ask>,
    /// How often each file is in the edit, as of this revision.
    uses: (Option<u64>, HashMap<String, usize>),
    pub(in crate::app) scrub: Scrub,
    /// Where the last row of files ends on the screen, for what lies over the empty part.
    pub foot: f32,
}

/// A video's pictures side by side, read or ready to draw; none if it could not be read.
type Sheet<P> = Option<(Strip, P)>;

/// The pictures of the one video under the pointer, to run through it without opening it.
#[derive(Default)]
pub(in crate::app) struct Scrub {
    /// The last video read.
    shown: Option<(PathBuf, Sheet<egui::TextureHandle>)>,
    reading: Option<(PathBuf, mpsc::Receiver<Sheet<egui::ColorImage>>)>,
}

impl Scrub {
    /// The pictures of the video at `path`, which is under the pointer. One video is read at a
    /// time and only the last one is kept.
    fn over(&mut self, ctx: &egui::Context, path: &Path) -> Option<&(Strip, egui::TextureHandle)> {
        if let Some((of, rx)) = &self.reading {
            match rx.try_recv() {
                Ok(read) => {
                    let pictures = read.map(|(strip, image)| {
                        let options = egui::TextureOptions::LINEAR;
                        (strip, ctx.load_texture("media scrub", image, options))
                    });
                    self.shown = Some((of.clone(), pictures));
                    self.reading = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => self.reading = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        let shown = self.shown.as_ref().is_some_and(|(of, _)| of == path);
        if !shown && self.reading.is_none() {
            let (tx, rx) = mpsc::channel();
            let (file, ctx) = (path.to_owned(), ctx.clone());
            std::thread::spawn(move || {
                let read = strip::strip(&file, 144, 24).ok().map(|mut strip| {
                    let size = strip.size.map(|side| side as usize);
                    let pixels = std::mem::take(&mut strip.pixels);
                    let image = egui::ColorImage::from_rgba_unmultiplied(size, &pixels);
                    (strip, image)
                });
                let _ = tx.send(read);
                ctx.request_repaint();
            });
            self.reading = Some((path.to_owned(), rx));
        }
        let (_, pictures) = self.shown.as_ref().filter(|(of, _)| of == path)?;
        pictures.as_ref()
    }
}

/// Which files the list shows.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(in crate::app) enum Only {
    #[default]
    All,
    Videos,
    Pictures,
    Music,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(in crate::app) enum Sort {
    /// In the order they came in.
    #[default]
    Added,
    Newest,
    Name,
    Longest,
}

impl Media {
    /// For another project: the part stays, its files are new.
    pub fn reopen(&mut self) {
        *self = Self {
            part: self.part,
            ..Self::default()
        };
    }
}

#[derive(Default)]
pub(in crate::app) struct FileFilter {
    pub query: String,
    pub only: Only,
    pub sort: Sort,
    revision: Option<u64>,
    matches: Vec<usize>,
}

impl FileFilter {
    /// Works out the list when it was `changed` or the project did; it is not read otherwise.
    fn update(&mut self, project: &Project, revision: u64, changed: bool) {
        if !changed && self.revision == Some(revision) {
            return;
        }
        self.revision = Some(revision);
        self.matches.clear();
        let query = self.query.trim().to_lowercase();
        // The sound of a camera is an asset of its own, but it is one file.
        let mut listed = HashSet::new();
        for (index, asset) in project.assets.iter().enumerate() {
            let kind = match self.only {
                Only::All => true,
                Only::Videos => asset.kind == AssetKind::Video,
                Only::Pictures => asset.kind == AssetKind::Image,
                Only::Music => asset.kind == AssetKind::Audio,
            };
            let named = query.is_empty()
                || filename(&asset.path).to_lowercase().contains(&query)
                || generated_prompt(project, asset)
                    .is_some_and(|text| text.to_lowercase().contains(&query));
            if kind && named && !own_business(asset) && listed.insert(&asset.path) {
                self.matches.push(index);
            }
        }
        let assets = &project.assets;
        match self.sort {
            Sort::Added => {}
            Sort::Newest => self.matches.reverse(),
            Sort::Name => self
                .matches
                .sort_by_cached_key(|&i| filename(&assets[i].path).to_lowercase()),
            Sort::Longest => self
                .matches
                .sort_by(|&a, &b| assets[b].duration.total_cmp(&assets[a].duration)),
        }
    }
}

fn generated_prompt<'a>(project: &'a Project, asset: &Asset) -> Option<&'a str> {
    let source = project.sources.get(&asset.id)?;
    source.provider.eq_ignore_ascii_case("higgsfield").then(|| {
        source
            .credit
            .as_deref()
            .unwrap_or("AI-generated with Higgsfield")
    })
}

impl Studio {
    pub(super) fn media(&mut self, ui: &mut egui::Ui) {
        self.file_ask(ui.ctx());
        let mut all = vec![
            (Part::Files, "Files"),
            (Part::Stock, "Stock"),
            (Part::Generate, "Generate"),
        ];
        // Whom to name, and what to look at first, once something was found.
        let credits = self.document.as_ref().and_then(|doc| {
            let sources = &doc.project.sources;
            let flagged = sources.values().filter(|source| source.blocks_final());
            match (sources.len(), flagged.count()) {
                (0, _) => None,
                (_, 0) => Some("Credits".to_owned()),
                (_, count) => Some(format!("Credits ({count})")),
            }
        });
        match &credits {
            Some(credits) => all.push((Part::Credits, credits)),
            // An undo took the last of them away.
            None if self.browse.media.part == Part::Credits => {
                self.browse.media.part = Part::Files;
            }
            None => {}
        }
        let mut room = parts(ui, &mut self.browse.media.part, &all);
        match self.browse.media.part {
            Part::Files => self.files(&mut room),
            Part::Stock => scroll(&mut room, "stock", |ui| self.find_footage(ui)),
            Part::Generate => self.generate(&mut room),
            Part::Credits => scroll(&mut room, "credits", |ui| self.credits(ui)),
        }
    }

    fn find_footage(&mut self, ui: &mut egui::Ui) {
        let pexels = KeyService::Pexels.usable();
        let added = self.document.as_ref().map_or_else(Default::default, |doc| {
            let sources = doc.project.sources.values();
            sources.map(|source| source.url.as_str()).collect()
        });
        match self
            .footage
            .show(ui, pexels, self.doc_work.is_none(), &added)
        {
            Some(footage_panel::Ask::Fetch(id, at_playhead)) => {
                self.fetch_footage(id, at_playhead);
            }
            Some(footage_panel::Ask::ConnectPexels) => {
                let card = Card::Key(KeyService::Pexels);
                self.services.open_connections(Some(card));
            }
            None => {}
        }
    }

    /// The form of Generate is on screen and can start from a picture.
    pub(in crate::app) fn generating(&self, ctx: &egui::Context) -> bool {
        self.document.is_some()
            && self.browse.tab == Tab::Media
            && self.browse.media.part == Part::Generate
            && self.services.generate.takes_picture()
            && !self.in_dialog(ctx)
    }

    fn generate(&mut self, ui: &mut egui::Ui) {
        if !self.services.higgsfield_connected() {
            if crate::generate_panel::invitation(ui) {
                self.services.open_connections(Some(Card::Higgsfield));
            }
            return;
        }
        let Some(doc) = &self.document else { return };
        let action = self
            .services
            .generate_form(ui, &self.workspace, &doc.project, doc.dir(), &doc.path)
            .or_else(|| self.services.generate.automatic_action());
        match action {
            Some(crate::generate_panel::Action::Frame) => self.services.generate_frame(
                doc.preview_project(self.style_trial.as_ref()),
                doc.path.clone(),
                self.playhead,
                ui.ctx(),
            ),
            Some(action) => self.services.generate_action(
                action,
                &self.workspace,
                &doc.project,
                &doc.path,
                self.playhead,
                ui.ctx(),
            ),
            None => {}
        }
    }

    /// The project's files as pictures. Its plus puts one at the playhead; dragged, it goes on
    /// the track it is dropped on.
    fn files(&mut self, ui: &mut egui::Ui) {
        let (mut import, mut folder, mut changed) = (false, false, false);
        let none = self
            .document
            .as_ref()
            .is_none_or(|doc| doc.project.assets.iter().all(own_business));
        let nothing = |doc: &Document| doc.project.duration() <= 0.0;
        if none {
            // The first step is in the middle, where the picture will be.
            let begins = self.document.as_ref().is_some_and(nothing);
            let words = "Your files show up here";
            import = kit::empty(ui, Icon::FILM_STRIP, words, (!begins).then_some("Import"));
            ui.vertical_centered(|ui| {
                folder = ui.add(kit::quiet("Import a folder")).clicked();
            });
        } else {
            ui.horizontal(|ui| {
                // A narrow card keeps the room for the search: the plus says it alone.
                import = if ui.available_width() < 300.0 {
                    ui.add(kit::icon_button(Icon::PLUS, "Import")).clicked()
                } else {
                    ui.button((Icon::PLUS, "Import")).clicked()
                };
                let icon = kit::icon_button(Icon::FOLDER_PLUS, "Import a folder");
                folder = ui.add(icon).clicked();
                let right = egui::Layout::right_to_left(egui::Align::Center);
                ui.with_layout(right, |ui| {
                    let filter = &mut self.browse.media.filter;
                    let tool = kit::icon_button(Icon::FUNNEL_SIMPLE, "Sort and filter")
                        .on(filter.only != Only::All || filter.sort != Sort::Added);
                    let button = ui.add(tool);
                    changed |= sort_menu(&button, filter);
                    let id = egui::Id::unique(SEARCH);
                    changed |= kit::search(ui, id, &mut filter.query, "Search files").changed();
                });
            });
            ui.add_space(4.0);
        }
        if import
            && let Some(paths) = rfd::FileDialog::new()
                .add_filter("Media", MEDIA_EXTENSIONS)
                .pick_files()
        {
            self.import_files(&ui.ctx().clone(), paths);
        }
        if folder {
            self.import_folder(ui.ctx());
        }
        let Some(doc) = &self.document else { return };
        let project = &doc.project;
        if none {
            return;
        }
        let media = &mut self.browse.media;
        let reveal = media.reveal.as_ref().and_then(|path| {
            let path = path.canonicalize().ok()?;
            project.assets.iter().position(|asset| {
                let candidate = doc.dir().join(&asset.path);
                candidate == path || candidate.canonicalize().ok().as_ref() == Some(&path)
            })
        });
        if let Some(index) = reveal {
            media.selected = Some(project.assets[index].id.clone());
            media.filter.query.clear();
            media.filter.only = Only::All;
            changed = true;
        }
        media.filter.update(project, doc.revision, changed);
        if media.uses.0 != Some(doc.revision) {
            media.uses = (Some(doc.revision), files::uses(project));
        }
        let count = media.filter.matches.len();
        if count == 0 {
            kit::empty(ui, Icon::MAGNIFYING_GLASS, "Nothing like that here", None);
            return;
        }
        let shown = &media.filter.matches;
        let reveal_row = reveal.and_then(|index| shown.iter().position(|&i| i == index));
        let (mut add, mut act) = (None, None);
        let busy = self.browse.job.as_ref().and_then(|job| job.asset.clone());
        let (epoch, services, missing) = (self.epoch, &mut self.services, &self.missing);
        let audio = &mut self.browse.audio;
        let Media {
            filter,
            selected,
            reveal: wanted,
            uses,
            scrub,
            ..
        } = media;
        let mut foot = 0.0;
        scroll(ui, ("files", epoch), |ui| {
            kit::card_grid(ui, count, 1.05, reveal_row, |ui, row| {
                let asset = &project.assets[filter.matches[row]];
                let missing = missing
                    .as_ref()
                    .is_some_and(|(_, names)| names.iter().any(|(id, _)| *id == asset.id));
                let used = uses.1.contains_key(&asset.id);
                let prompt = generated_prompt(project, asset);
                let note = match asset.kind {
                    _ if missing => "Missing".into(),
                    _ if prompt.is_some() => "AI".into(),
                    AssetKind::Image | AssetKind::Lut => String::new(),
                    AssetKind::Video | AssetKind::Audio => media_length(asset.duration),
                };
                let name = asset_name(asset);
                let mut detail = asset_details(asset);
                if used {
                    detail.push_str("\nIn the video");
                }
                if let Some(prompt) = prompt {
                    detail.push_str("\nMade with Higgsfield\n");
                    detail.push_str(prompt);
                }
                let mut card = kit::Card::new(&name)
                    .note(&note)
                    .detail(&detail)
                    .busy(busy.as_deref() == Some(asset.id.as_str()))
                    .selected(selected.as_deref() == Some(asset.id.as_str()));
                if missing || asset.kind == AssetKind::Lut {
                    card = card.without_plus();
                }
                let picked = card.show(ui, |ui, area| {
                    let mut drawn = false;
                    if asset.kind == AssetKind::Video
                        && !missing
                        && ui.rect_contains_pointer(area)
                        && let Some(pointer) = ui.input(|input| input.pointer.hover_pos())
                    {
                        let part = ((pointer.x - area.left()) / area.width()).clamp(0.0, 1.0);
                        let path = project.asset_path(doc.dir(), asset);
                        if let Some((strip, texture)) = scrub.over(ui.ctx(), &path) {
                            let [u0, v0, u1, v1] = strip.at(f64::from(part) * asset.duration);
                            let from =
                                egui::Rect::from_min_max(egui::pos2(u0, v0), egui::pos2(u1, v1));
                            kit::cover_part(ui, area, texture, from);
                            let x = area.left() + part * area.width();
                            let line = egui::Stroke::new(1.5, egui::Color32::WHITE);
                            ui.painter().vline(x, area.y_range(), line);
                            drawn = true;
                        }
                    }
                    if !drawn {
                        let picture =
                            if missing || matches!(asset.kind, AssetKind::Audio | AssetKind::Lut) {
                                None
                            } else {
                                let ws = &self.workspace;
                                services.file_preview(ui, area, ws, epoch, doc.dir(), asset)
                            };
                        let wave = if asset.kind == AssetKind::Audio && !missing {
                            audio.levels(&project.asset_path(doc.dir(), asset))
                        } else {
                            &[]
                        };
                        match picture {
                            Some(picture) => match face(project, asset) {
                                Some(face) => kit::cover_around(ui, area, &picture, face),
                                None => kit::cover_face(ui, area, &picture),
                            },
                            None if !wave.is_empty() => {
                                ui.painter().rect_filled(area, 8, theme::TRACK_SOUND);
                                let room = area.shrink2(egui::vec2(8.0, area.height() * 0.22));
                                let ink = egui::Color32::from_white_alpha(190);
                                kit::wave_in(ui, room, wave, None, ink);
                            }
                            None => {
                                let (icon, color) = match asset.kind {
                                    _ if missing => (Icon::WARNING, theme::WARN),
                                    AssetKind::Audio => (Icon::MUSIC_NOTES, theme::TEXT_MUTED),
                                    AssetKind::Image => (Icon::IMAGE, theme::TEXT_FAINT),
                                    AssetKind::Video => (Icon::FILM_STRIP, theme::TEXT_FAINT),
                                    AssetKind::Lut => (Icon::PALETTE, theme::TEXT_MUTED),
                                };
                                let mut middle = area.center();
                                if missing {
                                    middle.y -= 14.0;
                                }
                                icon.size(24.0).paint(ui.painter(), middle, color);
                            }
                        }
                    }
                    if used {
                        let center = area.left_top() + egui::vec2(12.0, 12.0);
                        ui.painter().circle_filled(center, 8.0, theme::IMAGE_BADGE);
                        let check = Icon::CHECK.size(11.0);
                        check.paint(ui.painter(), center, theme::OK);
                    }
                    if missing {
                        let middle = area.center() + egui::vec2(0.0, 12.0);
                        let at = egui::Rect::from_center_size(middle, egui::vec2(56.0, 24.0));
                        if ui.put(at, egui::Button::new("Find")).clicked() {
                            act = Some(files::Act::Find(asset.id.clone()));
                        }
                    }
                });
                if reveal_row == Some(row) && picked.card.rect.intersects(ui.clip_rect()) {
                    *wanted = None;
                }
                if picked.card.clicked() {
                    *selected = Some(asset.id.clone());
                }
                if picked.add && !missing && asset.kind != AssetKind::Lut {
                    add = Some(asset.id.clone());
                }
                picked.card.dnd_set_drag_payload(asset.id.clone());
                kit::card_menu(ui, &picked.card, &name, |ui| {
                    let mut ask = |ui: &mut egui::Ui, icon, words, wanted: fn(String) -> _| {
                        if kit::menu_row(ui, icon, words, "").clicked() {
                            act = Some(wanted(asset.id.clone()));
                        }
                    };
                    if missing {
                        ask(ui, Icon::MAGNIFYING_GLASS, "Find", files::Act::Find);
                    } else {
                        ask(ui, Icon::PENCIL_SIMPLE, "Rename", files::Act::Rename);
                        ask(ui, Icon::FOLDER_OPEN, "Show in folder", files::Act::Reveal);
                        ask(ui, Icon::ARROWS_CLOCKWISE, "Replace", files::Act::Replace);
                    }
                    ask(ui, Icon::TRASH, "Delete", files::Act::Delete);
                });
            });
            foot = ui.min_rect().bottom();
        });
        media.foot = foot;
        if let Some(asset) = add {
            self.apply(vec![add_clip(asset, self.playhead)]);
        }
        if let Some(act) = act {
            self.file_act(ui.ctx(), act);
        }
    }
}

/// Where somebody's face is in the picture that stands for a video, if VeeCut looked for it.
fn face(project: &Project, asset: &Asset) -> Option<egui::Vec2> {
    let faces = project.faces.get(&asset.id)?;
    let far = |t: f64| (t - asset.duration / 3.0).abs();
    let face = faces.iter().min_by(|a, b| far(a.t).total_cmp(&far(b.t)))?;
    Some(egui::vec2(face.x + face.w / 2.0, face.y + face.h / 2.0))
}

/// The small menu that narrows and orders the list. True when the person changed it.
fn sort_menu(button: &egui::Response, filter: &mut FileFilter) -> bool {
    let mut changed = false;
    kit::menu(button, |ui| {
        for (only, icon, words) in [
            (Only::All, Icon::FILE, "All"),
            (Only::Videos, Icon::FILM_STRIP, "Videos"),
            (Only::Pictures, Icon::IMAGE, "Pictures"),
            (Only::Music, Icon::MUSIC_NOTES, "Music"),
        ] {
            let icon = if filter.only == only {
                Icon::CHECK
            } else {
                icon
            };
            if kit::menu_row(ui, icon, words, "").clicked() {
                filter.only = only;
                changed = true;
            }
        }
        ui.separator();
        for (sort, words) in [
            (Sort::Added, "Oldest first"),
            (Sort::Newest, "Newest first"),
            (Sort::Name, "By name"),
            (Sort::Longest, "Longest first"),
        ] {
            let icon = if filter.sort == sort {
                Icon::CHECK
            } else {
                Icon::SORT_ASCENDING
            };
            if kit::menu_row(ui, icon, words, "").clicked() {
                filter.sort = sort;
                changed = true;
            }
        }
    });
    changed
}

fn asset_details(asset: &Asset) -> String {
    match asset.kind {
        AssetKind::Image => format!("Picture, {}x{}", asset.width, asset.height),
        AssetKind::Video => format!(
            "Video, {}, {}x{}",
            media_length(asset.duration),
            asset.width,
            asset.height
        ),
        AssetKind::Audio => format!("Audio, {}", media_length(asset.duration)),
        AssetKind::Lut => "Color file".into(),
    }
}

/// Sub-second media used to round to `0:00` and look empty.
fn media_length(seconds: f64) -> String {
    if seconds.is_finite() && seconds > 0.0 && seconds < 1.0 {
        "under 1 s".into()
    } else {
        short_duration(seconds)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::Rig;
    use veecut_engine::project::PROJECT_FILE;

    #[test]
    fn file_search_follows_renames_and_newly_imported_pictures() {
        let mut project = Project::new("Library", VideoKind::Explainer, Canvas::vertical());
        let picture = |id: &str, path: &str| Asset {
            id: id.into(),
            path: path.into(),
            kind: AssetKind::Image,
            role: AssetRole::Source,
            width: 80,
            height: 80,
            fps: 0.0,
            duration: 0.0,
            has_audio: false,
        };
        project.assets.push(picture("1", "inbox/PINES.jpg"));
        project.assets.push(picture("2", "inbox/Tent.png"));
        let mut filter = FileFilter {
            query: "  Pines ".into(),
            ..Default::default()
        };
        filter.update(&project, 0, true);
        assert_eq!(filter.matches, [0]);
        project.assets[0].path = "inbox/Path.jpg".into();
        project.assets.push(picture("3", "footage/shot-4.jpg"));
        project.sources.insert(
            "3".into(),
            Source {
                provider: "Higgsfield".into(),
                credit: Some("Prompt: moonlit pines".into()),
                ..Default::default()
            },
        );
        filter.update(&project, 1, false);
        assert_eq!(filter.matches, [2]);
        filter.query = "tent".into();
        filter.update(&project, 1, true);
        assert_eq!(filter.matches, [1]);
        filter.query.clear();
        filter.only = Only::Pictures;
        filter.sort = Sort::Name;
        filter.update(&project, 1, true);
        assert_eq!(filter.matches, [0, 2, 1], "Path, shot-4, Tent by name");
        // One file is listed once, however often the edit uses it.
        project.assets.push(picture("4", "inbox/Tent.png"));
        filter.update(&project, 1, true);
        assert_eq!(filter.matches, [0, 2, 1]);
        project.assets.pop();
        // The mask of a blurred background is nobody's file.
        project.assets[2].role = AssetRole::Mask;
        (filter.only, filter.sort) = (Only::All, Sort::Added);
        filter.update(&project, 1, true);
        assert_eq!(filter.matches, [0, 1]);
        project.assets.clear();
        filter.update(&project, 2, false);
        assert!(filter.matches.is_empty());
    }

    #[test]
    fn credits_are_there_while_something_was_found() {
        let name = "credits_are_there_while_something_was_found";
        if !crate::services::isolated(module_path!(), name) {
            return;
        }
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        let ws = Workspace::init(&home.join("videos")).unwrap();
        let (dir, mut project) = ws
            .create_project("Found", VideoKind::default(), Canvas::vertical())
            .unwrap();
        image::RgbImage::new(9, 9)
            .save(dir.join("dawn.png"))
            .unwrap();
        project.assets.push(Asset {
            id: "asset-1".into(),
            path: "dawn.png".into(),
            kind: AssetKind::Image,
            role: AssetRole::Image,
            width: 9,
            height: 9,
            fps: 0.0,
            duration: 0.0,
            has_audio: false,
        });
        ws.save_project(&dir, &project).unwrap();
        let mut rig = Rig::on(dir.join(PROJECT_FILE));
        rig.frame(vec![]);
        assert!(rig.sees("Stock") && !rig.sees("Credits"));
        let source = Source {
            title: "Harbour at dawn".into(),
            provider: "NASA".into(),
            license: "Public domain".into(),
            ..Default::default()
        };
        rig.studio.apply(vec![Op::Set {
            path: "/sources".into(),
            value: json!({ "asset-1": source }),
        }]);
        rig.frame(vec![]);
        rig.click("Credits", false);
        rig.frame(vec![]);
        assert!(rig.sees("Harbour at dawn"));
        rig.studio.undo(false);
        rig.frame(vec![]);
        assert!(!rig.sees("Credits") && rig.sees("dawn.png"));
    }

    #[test]
    fn short_sounds_do_not_read_as_empty() {
        assert_eq!(media_length(0.025), "under 1 s");
        assert_eq!(media_length(0.9), "under 1 s");
        assert_eq!(media_length(0.0), "0:00");
        assert_eq!(media_length(1.0), "0:01");
        assert_eq!(media_length(65.0), "1:05");
    }
}

#[cfg(all(test, unix))]
mod generate_tests {
    use std::os::unix::fs::PermissionsExt as _;

    use veecut_engine::project::PROJECT_FILE;

    use super::*;
    use crate::app::tests::Rig;

    /// Answers like Higgsfield's program and makes nothing.
    const HIGGSFIELD: &str = r#"#!/bin/sh
echo "$*" >> "$HOME/started"
case "$1 $2" in
"account status") echo '{"credits":100,"subscription_plan_type":"plus"}' ;;
"model list") echo '[{"job_type":"gpt_image_2_6","display_name":"GPT Image"}]' ;;
"model get") echo '{"display_name":"GPT Image","type":"image","params":[{"name":"prompt","type":"string"},{"name":"image","type":"object"},{"name":"aspect_ratio","type":"string","enum":["9:16","1:1"]}]}' ;;
"generate cost") echo '{"credits":4}' ;;
*) echo 'Error: not now' >&2; exit 1 ;;
esac
"#;

    fn wait_for(rig: &mut Rig, name: &str) {
        let start = Instant::now();
        while !(rig.parts.iter()).any(|part| part.name == name && part.enabled) {
            rig.frame(vec![]);
            assert!(start.elapsed() < Duration::from_secs(20), "no {name}");
        }
    }

    #[test]
    fn generate_says_the_price_before_it_can_start() {
        if !crate::services::isolated(
            module_path!(),
            "generate_says_the_price_before_it_can_start",
        ) {
            return;
        }
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        let program = home.join("programs/higgsfield");
        std::fs::write(&program, HIGGSFIELD).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let config = "[skills]\nauto_sync_hours = 0\n[higgsfield]\nconnected = true\n";
        std::fs::write(home.join("config.toml"), config).unwrap();
        let ws = Workspace::init(&home.join("videos")).unwrap();
        let (dir, _) = ws
            .create_project("Boats", VideoKind::Vlog, Canvas::vertical())
            .unwrap();
        let mut rig = Rig::on(dir.join(PROJECT_FILE));
        rig.studio.browse.media.part = Part::Generate;
        let asked = |what: &str| {
            let log = std::fs::read_to_string(home.join("started")).unwrap_or_default();
            log.lines().filter(|line| line.starts_with(what)).count()
        };

        let start = Instant::now();
        let known = |rig: &Rig| {
            let form = &rig.studio.services.generate;
            !form.params.is_empty() && !form.busy()
        };
        while !known(&rig) {
            rig.frame(vec![]);
            assert!(start.elapsed() < Duration::from_secs(20), "no model");
        }
        rig.frame(vec![]);
        let price = crate::testing::find(&rig.parts, "See the price");
        assert!(!price.unwrap().enabled, "there is nothing to price yet");
        rig.click("What to make", false);
        rig.frame(vec![egui::Event::Text("A paper boat".into())]);
        wait_for(&mut rig, "See the price");
        assert_eq!(asked("generate"), 0, "words alone send nothing");
        rig.click("See the price", false);
        wait_for(&mut rig, "Make it, 4 credits");

        // Other words have another price.
        rig.click("What to make", false);
        rig.frame(vec![egui::Event::Text(" in the rain".into())]);
        rig.frame(vec![]);
        assert!(!rig.sees("Make it, 4 credits"));
        assert_eq!((asked("generate cost"), asked("generate create")), (1, 0));
        rig.click("See the price", false);
        wait_for(&mut rig, "Make it, 4 credits");

        // A picture held over the form is what to start from, and needs a new price.
        let picture = home.join("boat.png");
        image::RgbImage::new(8, 8).save(&picture).unwrap();
        rig.hold(vec![picture.clone()]);
        assert_eq!(rig.studio.services.generate.start_image, Some(picture));
        rig.frame(vec![]);
        assert!(rig.sees("Take it off") && !rig.sees("Make it, 4 credits"));
        rig.click("Take it off", false);
        wait_for(&mut rig, "See the price");
        rig.click("See the price", false);
        wait_for(&mut rig, "Make it, 4 credits");
        assert_eq!(asked("generate create"), 0);
        // The keyboard goes from the words to the button.
        rig.click("What to make", false);
        let mut passed = Vec::new();
        while passed
            .last()
            .is_none_or(|name| name != "Make it, 4 credits")
        {
            assert!(passed.len() < 30, "no Tab reaches it, only {passed:?}");
            rig.frame(vec![crate::testing::key(
                egui::Key::Tab,
                egui::Modifiers::NONE,
            )]);
            rig.frame(vec![]);
            let at = crate::testing::focused(&rig.ctx, &rig.parts);
            passed.push(at.unwrap_or_default());
        }
        assert!(passed.iter().any(|name| name == "Start picture"));
        rig.frame(vec![crate::testing::key(
            egui::Key::Enter,
            egui::Modifiers::NONE,
        )]);
        let start = Instant::now();
        while asked("generate create") == 0 {
            rig.frame(vec![]);
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "nothing was made"
            );
        }
    }
}

#[cfg(all(test, unix))]
mod scroll_tests {
    use veecut_engine::project::PROJECT_FILE;

    use super::*;
    use crate::app::tests::Rig;

    const FILES: usize = 300;

    /// The editor on 100 videos and 200 pictures, one of each on the timeline.
    fn three_hundred(root: &Path) -> Rig {
        let ws = Workspace::init(root).unwrap();
        let (dir, mut project) = ws
            .create_project("Big", VideoKind::Vlog, Canvas::vertical())
            .unwrap();
        let inbox = ws.inbox();
        let clip = inbox.join("clip.mp4");
        let made = std::process::Command::new(veecut_engine::media::ffmpeg().unwrap())
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=640x360:rate=30",
            ])
            .args(["-t", "4", "-pix_fmt", "yuv420p"])
            .arg(&clip)
            .status()
            .unwrap();
        assert!(made.success());
        let picture = inbox.join("photo.jpg");
        image::RgbImage::from_fn(640, 960, |x, y| image::Rgb([x as u8, y as u8, 90]))
            .save(&picture)
            .unwrap();
        let asset = |id: String, path: PathBuf, kind, duration| Asset {
            id,
            path,
            kind,
            role: AssetRole::Source,
            width: 640,
            height: if kind == AssetKind::Video { 360 } else { 960 },
            fps: if kind == AssetKind::Video { 30.0 } else { 0.0 },
            duration,
            has_audio: false,
        };
        for i in 0..FILES {
            let video = i % 3 == 0;
            let (from, extension) = if video {
                (&clip, "mp4")
            } else {
                (&picture, "jpg")
            };
            let file = inbox.join(format!("file {i:03}.{extension}"));
            std::fs::hard_link(from, &file).unwrap();
            let kind = if video {
                AssetKind::Video
            } else {
                AssetKind::Image
            };
            let seconds = if video { 4.0 } else { 0.0 };
            project
                .assets
                .push(asset(format!("asset-{i}"), file, kind, seconds));
        }
        for (i, at) in [(0, 0.0), (3, 4.0)] {
            let op = add_clip(format!("asset-{i}"), at);
            veecut_engine::ops::apply(&mut project, &op).unwrap();
        }
        ws.save_project(&dir, &project).unwrap();
        Rig::on(dir.join(PROJECT_FILE))
    }

    fn resident_megabytes() -> f64 {
        let out = std::process::Command::new("ps")
            .args(["-o", "rss=", "-p", &std::process::id().to_string()])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout)
            .trim()
            .parse::<f64>()
            .unwrap()
            / 1024.0
    }

    /// `VEECUT_HOME=<an empty folder> cargo test -p veecut-studio --lib scrolling_three_hundred
    /// -- --ignored --nocapture`
    #[test]
    #[ignore = "measures scrolling through 300 files; takes a minute"]
    fn scrolling_three_hundred_files_stays_smooth_and_flat() {
        assert!(
            std::env::var_os("VEECUT_HOME").is_some(),
            "set VEECUT_HOME to an empty folder, so that your own settings are left alone"
        );
        let tmp = tempfile::tempdir().unwrap();
        let mut rig = three_hundred(tmp.path());
        let over_files = egui::pos2(250.0, 400.0);
        let wheel = |down: bool| egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, if down { -120.0 } else { 120.0 }),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
            source: egui::MouseWheelSource::Unknown,
        };
        let textures = |rig: &Rig| {
            let manager = rig.ctx.tex_manager();
            let manager = manager.read();
            let bytes: usize = manager.allocated().map(|(_, t)| t.bytes_used()).sum();
            (manager.num_allocated(), bytes as f64 / 1e6)
        };
        rig.pointer(over_files, None);
        let mut measured = Vec::new();
        for pass in 1..=4 {
            let mut frames = Vec::new();
            for step in 0..240 {
                let events = vec![egui::Event::PointerMoved(over_files), wheel(step < 120)];
                let start = Instant::now();
                rig.frame(events);
                // The rig sleeps 14 ms after each frame, to run like a 60 Hz display.
                frames.push(start.elapsed().as_secs_f64() * 1e3 - 14.0);
                if step == 119 {
                    let last = |part: &crate::testing::Part| part.name.starts_with("file 29");
                    assert!(
                        rig.parts.iter().any(last),
                        "the sweep reaches the last files"
                    );
                }
            }
            let start = Instant::now();
            while !rig.studio.services.library_previews_ready() {
                rig.frame(vec![]);
                assert!(start.elapsed() < Duration::from_secs(30));
            }
            frames.sort_by(f64::total_cmp);
            let (count, megabytes) = textures(&rig);
            let resident = resident_megabytes();
            println!(
                "pass {pass}: frame median {:.1} ms, p95 {:.1} ms, worst {:.1} ms; \
                 {count} textures, {megabytes:.1} MB; process {resident:.0} MB",
                frames[120], frames[228], frames[239]
            );
            measured.push((frames[228], megabytes, resident));
        }
        let (first, last) = (measured[0], measured[3]);
        assert!(last.0 < 16.0, "95 of 100 frames fit a 60 Hz display");
        assert!(last.1 <= first.1 + 1.0, "textures grew: {measured:?}");
        assert!(last.2 <= first.2 + 40.0, "memory grew: {measured:?}");
    }
}
