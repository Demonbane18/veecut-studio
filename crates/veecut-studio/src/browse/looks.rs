//! Looks: filters shown on the person's own picture, whole styles to try, their own mixes, color
//! files and the color of the video.
use std::sync::mpsc;

use veecut_engine::{
    project::{Filter, FilterLook, Item, Look, Source},
    render,
};

use super::*;
use crate::{
    kit,
    services::{StyleAction, section_label, style_title},
};

/// The longer side of the picture each filter card is graded from.
const CARD_PIXELS: f64 = 240.0;

#[derive(Clone, Copy, Default, PartialEq)]
pub(in crate::app) enum Part {
    #[default]
    Filters,
    Styles,
    Mixes,
    Lut,
    Adjust,
}

#[derive(Default)]
pub(in crate::app) struct Looks {
    pub part: Part,
    /// A filter goes on one clip rather than on the whole video.
    this_clip: bool,
    previews: Previews,
}

impl Looks {
    /// Every filter picture asked for has arrived.
    pub fn ready(&self) -> bool {
        self.previews.job.is_none()
    }
}

/// What the filter cards were drawn from.
#[derive(Clone, PartialEq)]
struct Shot {
    epoch: u64,
    revision: u64,
    half_second: i64,
    clip: Option<String>,
}

/// One picture per look; `None` is the picture as it is.
type Graded<T> = Vec<(Option<FilterLook>, Option<T>)>;

#[derive(Default)]
struct Previews {
    shown: Option<Shot>,
    pictures: Graded<egui::TextureHandle>,
    job: Option<(Shot, mpsc::Receiver<Graded<egui::ColorImage>>)>,
}

impl Previews {
    fn picture(&self, look: Option<&FilterLook>) -> Option<&egui::TextureHandle> {
        let mut pictures = self.pictures.iter();
        let (_, picture) = pictures.find(|(of, _)| of.as_ref() == look)?;
        picture.as_ref()
    }

    /// Takes what arrived, and draws again when `shot` is not what the cards show. One frame is
    /// rendered and graded once for each look, away from the UI.
    fn update(
        &mut self,
        ctx: &egui::Context,
        shot: Shot,
        source: impl FnOnce() -> (Project, PathBuf, f64),
    ) {
        if let Some((of, rx)) = &self.job {
            match rx.try_recv() {
                Ok(pictures) => {
                    self.pictures = pictures
                        .into_iter()
                        .map(|(look, image)| {
                            let texture = image.map(|image| {
                                let options = egui::TextureOptions::LINEAR;
                                ctx.load_texture("filter card", image, options)
                            });
                            (look, texture)
                        })
                        .collect();
                    self.shown = Some(of.clone());
                    self.job = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.shown = Some(of.clone());
                    self.job = None;
                }
                Err(mpsc::TryRecvError::Empty) => return,
            }
        }
        if self.shown.as_ref() == Some(&shot) {
            return;
        }
        let (project, dir, at) = source();
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(grade(&project, &dir, at));
            ctx.request_repaint();
        });
        self.job = Some((shot, rx));
    }
}

/// The picture at `at`, as it is and through every built-in look and color file.
fn grade(project: &Project, dir: &Path, at: f64) -> Graded<egui::ColorImage> {
    let canvas = &project.canvas;
    let scale = CARD_PIXELS / f64::from(canvas.width.max(canvas.height).max(1));
    let side = |n: u32| (f64::from(n) * scale).round().max(2.0) as u32;
    let (width, height) = (side(canvas.width), side(canvas.height));
    let frame = render::render_frame(project, dir, at, width, height).ok();
    let cubes = project
        .assets
        .iter()
        .filter(|asset| asset.kind == AssetKind::Lut)
        .map(|asset| {
            let look = FilterLook::Lut {
                asset: asset.id.clone(),
            };
            (look, Some(project.asset_path(dir, asset)))
        });
    let looks = FilterLook::ALL.iter().cloned().map(|look| (look, None));
    let image = |pixels: &[u8]| {
        let size = [width as usize, height as usize];
        egui::ColorImage::from_rgba_unmultiplied(size, pixels)
    };
    let mut graded = vec![(None, frame.as_ref().map(|frame| image(frame.data())))];
    graded.extend(looks.chain(cubes).map(|(look, cube)| {
        let picture = frame.as_ref().and_then(|frame| {
            let mut pixels = frame.data().to_vec();
            let filter = Filter {
                look: look.clone(),
                amount: 1.0,
            };
            render::filter_rgba(&mut pixels, width, &filter, cube.as_deref()).ok()?;
            Some(image(&pixels))
        });
        (Some(look), picture)
    }));
    graded
}

/// The edit without the filter the cards are about to choose, and without what lies over the
/// picture, which filters do not color.
fn bare(project: &Project, clip: Option<&str>) -> Project {
    let mut bare = project.clone();
    bare.tracks
        .retain(|track| matches!(track.kind, TrackKind::Main | TrackKind::Overlay));
    match clip.and_then(|id| bare.find(id)) {
        Some((track, item)) => {
            if let Some(clip) = bare.tracks[track].items[item].clip_mut() {
                clip.filter = None;
            }
        }
        None => bare.look.filter = None,
    }
    bare
}

/// Puts `filter` on `clip`, or on the whole video.
fn set_filter(project: &Project, clip: Option<&str>, filter: Option<Filter>) -> Op {
    match clip {
        Some(clip) => Op::Patch {
            item: clip.to_owned(),
            patch: json!({ "filter": filter }),
        },
        None => Op::Set {
            path: "/look".into(),
            value: json!(Look {
                filter,
                ..project.look.clone()
            }),
        },
    }
}

impl Studio {
    pub(super) fn looks(&mut self, ui: &mut egui::Ui) {
        let all = [
            (Part::Filters, "Filters"),
            (Part::Styles, "Styles"),
            (Part::Mixes, "Mine"),
            (Part::Lut, "LUT"),
            (Part::Adjust, "Adjust"),
        ];
        let before = self.browse.looks.part;
        let mut room = parts(ui, &mut self.browse.looks.part, &all);
        match self.browse.looks.part {
            Part::Filters => self.filters(&mut room, false),
            Part::Lut => self.filters(&mut room, true),
            Part::Adjust => scroll(&mut room, "adjust", |ui| {
                if let Some(doc) = &self.document {
                    let changes = inspector::adjust(ui, &doc.project);
                    self.apply(changes);
                }
            }),
            part @ (Part::Styles | Part::Mixes) => {
                if part != before {
                    self.services.show_mixes(part == Part::Mixes);
                }
                let nav = self.services.style_search(&mut room);
                let mut area = egui::ScrollArea::vertical()
                    .id_salt(("styles", part == Part::Mixes))
                    .auto_shrink([false, false]);
                if nav.reset {
                    area = area.vertical_scroll_offset(0.0);
                }
                area.show(&mut room, |ui| self.styles(ui, nav));
            }
        }
    }

    /// The clip "This clip" means: the selected one with a picture, or else the one of the main
    /// track under the playhead.
    fn filtered_clip(&self) -> Option<&Item> {
        let project = &self.document.as_ref()?.project;
        let pictured = |item: &Item| {
            item.clip()
                .and_then(|clip| project.asset(&clip.asset))
                .is_some_and(|asset| matches!(asset.kind, AssetKind::Video | AssetKind::Image))
        };
        let mut selected = self.selection.iter();
        if let (Some(id), None) = (selected.next(), selected.next())
            && let Some(item) = project.item(id)
            && pictured(item)
        {
            return Some(item);
        }
        let main = &project.main().items;
        let under = main.iter().find(|item| item.contains(self.playhead));
        under.or(main.last()).filter(|item| pictured(item))
    }

    /// The built-in looks, or the project's color files, each on the person's own picture.
    fn filters(&mut self, ui: &mut egui::Ui, luts: bool) {
        let clip = self.filtered_clip();
        let clip_at = clip.map(|item| (item.id.clone(), item.start, item.end()));
        let clip_filter = clip.and_then(|item| item.clip()?.filter.clone());
        let Some(doc) = &self.document else { return };
        let project = &doc.project;
        if project.duration() <= 0.0 {
            let words = "Add a video to see filters";
            kit::empty(ui, Icon::PALETTE, words, None);
            return;
        }
        if clip_at.is_some() {
            let parts = [(false, "Whole video"), (true, "This clip")];
            kit::segments(ui, &mut self.browse.looks.this_clip, &parts);
            ui.add_space(4.0);
        } else {
            self.browse.looks.this_clip = false;
        }
        let this_clip = self.browse.looks.this_clip;
        let target = clip_at.as_ref().filter(|_| this_clip);
        let id = target.map(|(id, ..)| id.clone());
        let current = match &id {
            Some(_) => clip_filter,
            None => project.look.filter.clone(),
        };

        // The pictures are of the frame on screen, or of the middle of the clip when the
        // playhead is elsewhere. They stay while the video plays.
        let at = match target {
            Some(&(_, start, end)) if !(start..end).contains(&self.playhead) => (start + end) / 2.0,
            _ => self.playhead,
        }
        .min(project.duration());
        let previews = &mut self.browse.looks.previews;
        let shot = Shot {
            epoch: self.epoch,
            revision: doc.revision,
            half_second: (at * 2.0).round() as i64,
            clip: id.clone(),
        };
        let playing = self.playback.playing;
        if !playing || previews.shown.is_none() {
            previews.update(ui.ctx(), shot, || {
                (bare(project, id.as_deref()), doc.dir().to_owned(), at)
            });
        }

        let mut changes = Vec::new();
        if let Some(filter) = current.clone()
            && filter.lut().is_some() == luts
        {
            let look = filter.look.clone();
            changes = inspector::strength(ui, filter.amount, |amount| {
                set_filter(project, id.as_deref(), Some(Filter { look, amount }))
            });
        }

        let mut import = false;
        let cubes: Vec<(Option<FilterLook>, String)> = if luts {
            let assets = project.assets.iter();
            assets
                .filter(|asset| asset.kind == AssetKind::Lut)
                .map(|asset| {
                    let look = FilterLook::Lut {
                        asset: asset.id.clone(),
                    };
                    let file = filename(&asset.path);
                    let name = file.rsplit_once('.').map_or(&*file, |(stem, _)| stem);
                    (Some(look), name.to_owned())
                })
                .collect()
        } else {
            FilterLook::ALL
                .iter()
                .map(|look| (Some(look.clone()), look.label().to_owned()))
                .collect()
        };
        if luts {
            if cubes.is_empty() {
                let words = "No color files yet";
                import = kit::empty(ui, Icon::PALETTE, words, Some("Import .cube"));
            } else {
                import = ui.button((Icon::PLUS, "Import .cube")).clicked();
                ui.add_space(4.0);
            }
        }
        let cards: Vec<(Option<FilterLook>, String)> = if luts && cubes.is_empty() {
            Vec::new()
        } else {
            std::iter::once((None, "None".to_owned()))
                .chain(cubes)
                .collect()
        };
        let chosen = current.as_ref().map(|filter| &filter.look);
        let mut picked = None;
        let drawing = previews.job.is_some();
        scroll(ui, ("filters", luts), |ui| {
            kit::card_grid(ui, cards.len(), 1.0, None, |ui, i| {
                let (look, name) = &cards[i];
                let card = kit::Card::new(name)
                    .selected(chosen == look.as_ref())
                    .without_plus();
                let shown = card.show(ui, |ui, area| match previews.picture(look.as_ref()) {
                    Some(picture) => kit::cover(ui, area, picture),
                    None if drawing => {
                        ui.place(area, |ui: &mut egui::Ui| theme::busy(ui));
                    }
                    None => {
                        let icon = Icon::WARNING.size(20.0);
                        icon.paint(ui.painter(), area.center(), theme::WARN);
                    }
                });
                if shown.card.clicked() && chosen != look.as_ref() {
                    picked = Some(look.clone());
                }
            });
        });

        if let Some(look) = picked {
            // A new look keeps the strength that was set.
            let amount = current.map_or(1.0, |filter| filter.amount);
            let filter = look.map(|look| Filter { look, amount });
            changes = vec![set_filter(project, id.as_deref(), filter)];
        }
        if !changes.is_empty() {
            self.finish_style_trial(false);
            self.apply(changes);
        }
        if import
            && let Some(file) = rfd::FileDialog::new()
                .add_filter("Color file", &["cube"])
                .pick_file()
        {
            self.import_lut(ui.ctx(), file, id);
        }
    }

    /// Adds the color file that was read and filters `clip`, or the whole video, with it.
    pub(in crate::app) fn add_lut(
        &mut self,
        mut asset: Asset,
        source: Option<Source>,
        clip: Option<String>,
    ) {
        let Some(doc) = &self.document else { return };
        let project = &doc.project;
        let mut ops = Vec::new();
        let file = project.asset_path(doc.dir(), &asset).canonicalize().ok();
        let known = project.assets.iter().find(|old| {
            old.kind == AssetKind::Lut
                && project.asset_path(doc.dir(), old).canonicalize().ok() == file
        });
        let id = match known {
            Some(old) => old.id.clone(),
            None => {
                asset.id = project.new_id("asset");
                let id = asset.id.clone();
                let mut assets = project.assets.clone();
                assets.push(asset);
                ops.push(Op::Set {
                    path: "/assets".into(),
                    value: json!(assets),
                });
                if let Some(source) = source {
                    let mut sources = project.sources.clone();
                    sources.insert(id.clone(), source);
                    ops.push(Op::Set {
                        path: "/sources".into(),
                        value: json!(sources),
                    });
                }
                id
            }
        };
        let clip = clip.filter(|id| project.item(id).is_some());
        let filter = Filter {
            look: FilterLook::Lut { asset: id },
            amount: 1.0,
        };
        ops.push(set_filter(project, clip.as_deref(), Some(filter)));
        self.finish_style_trial(false);
        if self.apply(ops) {
            self.post_status(
                StatusKind::Success,
                "Added the color file. Undo takes it back.",
            );
        }
    }

    fn styles(&mut self, ui: &mut egui::Ui, nav: crate::services::StyleNav) {
        let Some(doc) = &self.document else { return };
        let shot = doc.style_shot(self.epoch, self.playhead);
        let tried = self.style_trial.as_ref().map(|trial| trial.skill.as_path());
        match self
            .services
            .styles_tab(ui, &self.workspace, shot, tried, nav)
        {
            Some(StyleAction::Browse(only)) => {
                // A whole-style Apply must never sit beside a part-only browser.
                self.finish_style_trial(false);
                self.browse.looks.part = Part::Styles;
                self.services.show_mixes(false);
                self.services.browse_part(only, String::new());
                ui.ctx().request_repaint();
            }
            Some(StyleAction::Apply(name, dir)) => {
                self.apply(inspector::take_draft(ui.ctx()));
                self.configure_style(name, dir);
            }
            Some(StyleAction::Try(title, dir, only)) => {
                self.apply(inspector::take_draft(ui.ctx()));
                self.try_style(&title, &dir, only);
            }
            Some(StyleAction::Section(name, dir, section)) => {
                self.use_section(&name, &dir, section)
            }
            None => {}
        }
    }

    /// Uses one part of a style, such as its captions, as one undo step.
    fn use_section(&mut self, name: &str, dir: &Path, section: &'static str) {
        let Some(pack) = self.services.checked_style(dir) else {
            return;
        };
        let Some(doc) = &self.document else { return };
        let planned = look::section_ops_for(
            &self.workspace,
            &doc.project,
            doc.dir(),
            dir,
            &pack,
            section,
        );
        match planned {
            Ok(ops) => {
                let revision = doc.revision;
                self.apply(ops);
                if self
                    .document
                    .as_ref()
                    .is_some_and(|doc| doc.revision != revision)
                {
                    let title = style_title(name);
                    self.post_status(
                        StatusKind::Success,
                        format!(
                            "Used the {} of {title}.",
                            section_label(section).to_lowercase()
                        ),
                    );
                }
            }
            Err(error) => {
                let part = section_label(section).to_lowercase();
                self.notice(format!("Could not use the {part} of that style: {error:#}"));
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use veecut_engine::project::PROJECT_FILE;

    use super::*;
    use crate::app::tests::Rig;

    /// The editor on two pictures after one another.
    fn two_pictures() -> Rig {
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        let ws = Workspace::init(&home.join("videos")).unwrap();
        let (dir, mut project) = ws
            .create_project("Looks", VideoKind::Vlog, Canvas::vertical())
            .unwrap();
        for (name, color) in [("a.png", [200, 90, 60]), ("b.png", [60, 90, 200])] {
            let file = ws.inbox().join(name);
            image::RgbImage::from_pixel(64, 96, image::Rgb(color))
                .save(&file)
                .unwrap();
            let asset = ws
                .add_asset(&mut project, &dir, &file, AssetRole::Source)
                .unwrap();
            let end = project.duration();
            veecut_engine::ops::apply(&mut project, &add_clip(asset, end)).unwrap();
        }
        ws.save_project(&dir, &project).unwrap();
        let mut rig = Rig::on(dir.join(PROJECT_FILE));
        rig.studio.browse.tab = Tab::Looks;
        rig.settle();
        rig
    }

    fn filtered(rig: &Rig) -> (Option<FilterLook>, Vec<Option<FilterLook>>) {
        let look = |filter: &Option<Filter>| filter.as_ref().map(|f| f.look.clone());
        let clips = rig.project().main().items.iter();
        let clips = clips.map(|item| look(&item.clip().unwrap().filter));
        (look(&rig.project().look.filter), clips.collect())
    }

    #[test]
    fn a_filter_card_colors_the_video_or_one_clip_and_undo_takes_it_back() {
        if !crate::services::isolated(
            module_path!(),
            "a_filter_card_colors_the_video_or_one_clip_and_undo_takes_it_back",
        ) {
            return;
        }
        let mut rig = two_pictures();
        rig.click("Golden", false);
        rig.frame(vec![]);
        assert_eq!(filtered(&rig), (Some(FilterLook::Golden), vec![None, None]));
        assert!(rig.sees("Strength"));
        rig.studio.undo(false);
        assert_eq!(filtered(&rig), (None, vec![None, None]));

        rig.click("This clip", false);
        rig.click("Bright", false);
        rig.frame(vec![]);
        let bright = Some(FilterLook::Bright);
        assert_eq!(filtered(&rig), (None, vec![bright, None]));
        // The settings of the clip, on the right, have a "None" of their own.
        let cards = rig.parts.iter().filter(|part| part.name == "None");
        let none = cards.min_by(|a, b| a.rect.left().total_cmp(&b.rect.left()));
        let none = none.unwrap().rect.center();
        rig.pointer(none, Some(true));
        rig.pointer(none, Some(false));
        rig.frame(vec![]);
        assert_eq!(filtered(&rig), (None, vec![None, None]));
        assert_eq!(rig.studio.document.as_ref().unwrap().undo.len(), 2);
    }

    #[test]
    fn a_cube_file_is_added_and_applied_in_one_step() {
        if !crate::services::isolated(
            module_path!(),
            "a_cube_file_is_added_and_applied_in_one_step",
        ) {
            return;
        }
        let mut rig = two_pictures();
        let cube = rig.studio.workspace.inbox().join("Warm day.cube");
        let corners = "1 0 0\n".repeat(8);
        std::fs::write(&cube, format!("LUT_3D_SIZE 2\n{corners}")).unwrap();
        let before = rig.project().clone();
        rig.studio.browse.looks.part = Part::Lut;
        let ctx = rig.ctx.clone();
        rig.studio.import_lut(&ctx, cube, None);
        let start = Instant::now();
        while rig.studio.browse.job.is_some() {
            rig.frame(vec![]);
            assert!(start.elapsed() < Duration::from_secs(20), "no color file");
        }
        rig.frame(vec![]);
        assert!(matches!(filtered(&rig).0, Some(FilterLook::Lut { .. })));
        assert!(rig.sees("Warm day"));
        rig.studio.undo(false);
        assert_eq!(*rig.project(), before);
    }
}
