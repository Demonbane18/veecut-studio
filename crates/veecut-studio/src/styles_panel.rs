use std::{
    cmp::Reverse,
    collections::{HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    thread,
    time::{Duration, SystemTime},
};

use veecut_engine::{
    ops::{self, Op},
    project::{AssetKind, Canvas, CaptionMode, Color, LookPreset, Point, TextPreset},
    render,
    workspace::Workspace,
};

use super::{LookPack, Project, Services, SkillJob, VideoKind, egui, look, skills};
use crate::{
    app::{InboxKind, filename, inbox_files, pixmap_image},
    theme::{ACCENT, BG_RAISED, CARD_RADIUS, LINE, OK, WARN, content_color},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum StyleFilter {
    ForThisVideo,
    Mixes,
    All,
    TalkingHead,
    Faceless,
    ScreenRecording,
    Montage,
    AnyVideo,
}

impl StyleFilter {
    const CHIPS: [(Self, &'static str); 7] = [
        (Self::ForThisVideo, "For this video"),
        (Self::All, "All"),
        (Self::TalkingHead, "Talking head"),
        (Self::Faceless, "Faceless"),
        (Self::ScreenRecording, "Screen recording"),
        (Self::Montage, "Montage and music"),
        (Self::AnyVideo, "Any video"),
    ];

    fn includes(self, kinds: &[VideoKind], current: VideoKind, mix: bool) -> bool {
        use VideoKind::*;
        match self {
            Self::ForThisVideo => kinds.contains(&current) || (mix && kinds.is_empty()),
            Self::Mixes => mix,
            Self::All => true,
            Self::TalkingHead => kinds.iter().any(|kind| {
                matches!(
                    kind,
                    TalkingHeadShort | TalkingHeadLong | Podcast | Clips | Documentary
                )
            }),
            Self::Faceless => kinds.contains(&Explainer),
            Self::ScreenRecording => kinds.contains(&Tutorial),
            Self::Montage => kinds
                .iter()
                .any(|kind| matches!(kind, Vlog | Promo | MusicVideo)),
            Self::AnyVideo => kinds.is_empty(),
        }
    }
}

const NEW_FOR: Duration = Duration::from_secs(7 * 24 * 60 * 60);

pub(crate) fn style_title(name: &str) -> String {
    let slug = name.strip_prefix("veecut-").unwrap_or(name);
    let mut title = String::with_capacity(slug.len());
    for word in slug.split(['-', '_']).flat_map(str::split_whitespace) {
        if !title.is_empty() {
            title.push(' ');
        }
        let mut chars = word.chars();
        title.extend(chars.next().unwrap().to_uppercase());
        title.extend(chars);
    }
    if title.is_empty() { name.into() } else { title }
}

fn style_summary(project: &Project) -> Option<String> {
    let base = project.style.as_ref().map(|s| s.name.as_str());
    let mut parts = project.style_parts.values();
    if let Some(first) = parts.next() {
        if parts.any(|s| s != first) || base.is_some_and(|b| b != first.name()) {
            return Some("Mixed styles".into());
        }
        if base.is_none() {
            return Some(format!("Parts: {}", style_title(first.name())));
        }
    }
    base.map(|name| format!("Style: {}", style_title(name)))
}

#[derive(PartialEq)]
pub(super) struct StyleCard {
    title: String,
    search: String,
    kinds: Vec<VideoKind>,
    colors: Vec<Color>,
    facts: String,
    installed: Option<SystemTime>,
    pack: Option<Arc<LookPack>>,
    sections: Vec<&'static str>,
    unavailable: Option<String>,
}

impl StyleCard {
    pub(super) fn load(skill: &skills::InstalledSkill, lock: &skills::Lock) -> Option<Self> {
        let (pack, unavailable) = match look::load(&skill.dir) {
            Ok(pack) => (Some(Arc::new(pack)), None),
            Err(_) => (
                None,
                look::manifest(&skill.dir).ok()??.compatibility_error(),
            ),
        };
        if pack.is_none() && unavailable.is_none() {
            return None;
        }
        let manifest = pack.as_ref().and_then(|pack| pack.pack.as_ref());
        let title = manifest
            .and_then(|manifest| manifest.name.clone())
            .unwrap_or_else(|| style_title(&skill.name));
        let facts = pack.as_deref().map_or_else(String::new, facts);
        let genre = manifest
            .and_then(|manifest| manifest.genre.as_deref())
            .unwrap_or("");
        let sections = pack.as_deref().map_or_else(Vec::new, LookPack::sections);
        let mut search = format!(
            "{} {title} {facts} {genre} {}",
            skill.name, skill.description
        );
        for &part in &sections {
            search.push(' ');
            search.push_str(part);
            search.push(' ');
            search.push_str(section_label(part));
        }
        let search = search.to_lowercase();
        let colors = pack.as_deref().map_or_else(Vec::new, palette);
        let installed = lock
            .repos
            .iter()
            .find(|repo| repo.skills.contains(&skill.name))
            .and_then(|repo| u64::try_from(repo.installed_at.timestamp()).ok())
            .and_then(|seconds| SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(seconds)))
            // Skills created locally have no install receipt. Don't use modification time: editing isn't installing.
            .or_else(|| std::fs::metadata(&skill.dir).ok()?.created().ok());
        Some(Self {
            title,
            search,
            kinds: pack.as_ref().map_or_else(
                || {
                    skills::style_catalog()
                        .iter()
                        .find(|entry| entry.name == skill.name)
                        .map_or_else(Vec::new, |entry| entry.kinds.clone())
                },
                |pack| pack.kinds.clone(),
            ),
            colors,
            facts,
            installed,
            sections,
            pack,
            unavailable,
        })
    }

    pub(super) fn available(&self) -> bool {
        self.pack.is_some()
    }

    pub(super) fn is_mix(&self) -> bool {
        self.pack.as_ref().is_some_and(|pack| pack.parts_only)
    }

    /// When comparing one part, show its distinguishing setting, not facts about the full pack.
    fn part_detail(&self, part: &'static str) -> &str {
        let Some(pack) = self.pack.as_deref() else {
            return section_label(part);
        };
        match part {
            "canvas" => pack.aspect.as_deref().unwrap_or("Background"),
            "captions" => pack
                .captions
                .as_ref()
                .and_then(|c| c.mode.map(|mode| mode.label()).or(c.font.as_deref()))
                .unwrap_or("Caption styling"),
            "transitions" => pack
                .transitions
                .as_ref()
                .map_or("Transitions", |t| t.kind.label()),
            "clips" => pack
                .clips
                .as_ref()
                .and_then(|c| {
                    c.motion.map(|m| m.label()).or_else(|| {
                        c.grade.as_ref().map(|g| {
                            if g.pixelate > 0.0 {
                                "Pixelate"
                            } else {
                                g.look.label()
                            }
                        })
                    })
                })
                .unwrap_or("Clip framing"),
            "overlays" if !pack.triggers.is_empty() => "Event layers",
            "overlays" => "Fixed layers",
            "music" | "sfx" => "Try, then Play",
            _ => section_label(part),
        }
    }

    fn info(&self, ui: &mut egui::Ui, skill: &skills::InstalledSkill, only: Option<&str>) {
        ui.menu_button("Info", |ui| {
            ui.set_max_width(300.0);
            ui.strong(&self.title);
            if !skill.description.is_empty() {
                ui.label(&skill.description);
            }
            ui.separator();
            if let Some(part) = only {
                ui.strong(format!("{} only", section_label(part)));
                ui.label("Apply changes this part and keeps the rest of your edit.");
                if matches!(part, "music" | "sfx") {
                    ui.label("Choose Try, then Play to hear it in your edit.");
                } else if part == "transitions" {
                    ui.label("Play across a cut to see the transition.");
                }
            } else {
                if self.is_mix() {
                    ui.label("Only these parts change. The base style stays.");
                } else {
                    ui.label(
                        "A full style replaces the previous style’s generated layers and sound.",
                    );
                }
                for &part in &self.sections {
                    ui.label(section_label(part));
                }
            }
            ui.separator();
            ui.monospace(&skill.name);
            if ui.button("Copy name").clicked() {
                ui.ctx().copy_text(skill.name.clone());
                ui.close();
            }
        });
    }

    pub(super) fn show_unavailable(&self, ui: &mut egui::Ui) {
        if let Some(reason) = &self.unavailable {
            ui.colored_label(WARN, "Needs a newer VeeCut")
                .on_hover_text(reason);
        }
    }

    fn is_new(&self, now: SystemTime) -> bool {
        self.installed
            .and_then(|installed| now.duration_since(installed).ok())
            .is_some_and(|age| age < NEW_FOR)
    }
}

/// Snapshot indices are valid until the installed list, query, filter or sort inputs change.
pub(super) struct StyleRows {
    kind: VideoKind,
    applied: Option<String>,
    items: Vec<usize>,
    cursor: usize,
}

impl StyleRows {
    fn new(services: &Services, project: &Project, applied: Option<&str>) -> Self {
        let filter = services.style_filter;
        let query = services.style_query.trim().to_lowercase();
        let mut items = Vec::new();
        for (i, skill) in services.my_skills.iter().enumerate() {
            let Some(card) = services.style_cards.get(&skill.name) else {
                continue;
            };
            let included = match services.style_part {
                Some(part) => card.sections.contains(&part),
                None => {
                    (!card.available() && card.kinds.is_empty() && filter != StyleFilter::Mixes)
                        || filter.includes(&card.kinds, project.kind, card.is_mix())
                }
            };
            if included
                && query
                    .split_whitespace()
                    .all(|word| card.search.contains(word))
            {
                items.push(i);
            }
        }
        items.sort_unstable_by_key(|&i| {
            let skill = &services.my_skills[i];
            let card = &services.style_cards[&skill.name];
            (
                Reverse(applied == Some(skill.name.as_str())),
                Reverse(card.kinds.contains(&project.kind)),
                Reverse(card.installed),
                i,
            )
        });
        Self {
            kind: project.kind,
            applied: applied.map(str::to_owned),
            items,
            cursor: 0,
        }
    }
}

#[derive(Default)]
pub(crate) struct StyleNav {
    pub reset: bool,
    focused: bool,
    step: isize,
    audition: bool,
    close_part: bool,
}

pub(crate) enum StyleAction {
    Browse(Option<&'static str>),
    Apply(String, PathBuf),
    Try(String, PathBuf, Option<&'static str>),
    /// Take only one section declared by the style.
    Section(String, PathBuf, &'static str),
}

fn section_label(section: &str) -> &str {
    match section {
        "canvas" => "Canvas",
        "look" => "Colour look",
        "captions" => "Captions",
        "text" => "Text styles",
        "clips" => "Clip look",
        "transitions" => "Transitions",
        "overlays" => "Overlays",
        "music" => "Music",
        "sfx" => "Sound effects",
        _ => section,
    }
}

#[derive(Debug, PartialEq)]
enum PartPick {
    Apply(&'static str),
    Try(&'static str),
    Drag(&'static str),
}

fn section_menu(ui: &mut egui::Ui, sections: &[&'static str]) -> Option<PartPick> {
    let mut selected = None;
    ui.menu_button("Use only…", |ui| {
        ui.small("Click a name to apply. Drag it onto the picture to try.");
        ui.separator();
        egui::Grid::new("style_parts")
            .num_columns(2)
            .show(ui, |ui| {
                for &section in sections {
                    let label = section_label(section);
                    let part = ui
                        .add(egui::Button::new(label).sense(egui::Sense::click_and_drag()))
                        .on_hover_cursor(egui::CursorIcon::Grab);
                    if part.drag_started() {
                        selected = Some(PartPick::Drag(section));
                    } else if part.clicked() {
                        selected = Some(PartPick::Apply(section));
                    }
                    if ui
                        .button("Try")
                        .on_hover_text(format!("Preview {label} only"))
                        .clicked()
                    {
                        selected = Some(PartPick::Try(section));
                    }
                    ui.end_row();
                }
            });
        if selected.is_some() {
            ui.close();
        }
    });
    selected
}

/// The whole thumbnail applies; a dragged part opens a reversible preview.
pub(crate) struct StyleDrop {
    pub name: String,
    pub pack: Arc<LookPack>,
    pub title: String,
    pub dir: PathBuf,
    pub revision: ProjectRevision,
    pub section: Option<&'static str>,
}

impl StyleDrop {
    pub fn hint(&self) -> String {
        match self.section {
            Some(s) => format!("Drop to try {}: {}", self.title, section_label(s)),
            None => format!("Drop to apply {}", self.title),
        }
    }
}

pub(crate) type ProjectRevision = (u64, u64);

pub(crate) struct StyleShot<'a> {
    pub project: &'a Project,
    pub dir: &'a Path,
    pub revision: ProjectRevision,
    pub at: f64,
}

pub(crate) struct StyleTrial {
    pub title: String,
    pub revision: u64,
    pub project: Project,
    pub changes: Vec<Op>,
    pub skill: PathBuf,
    pub pack: Arc<LookPack>,
    source: Option<veecut_engine::project::StyleSource>,
}

impl StyleTrial {
    pub fn new(
        ws: &Workspace,
        shot: StyleShot<'_>,
        title: &str,
        skill: &Path,
        pack: Arc<LookPack>,
        only: Option<&str>,
    ) -> anyhow::Result<Self> {
        let StyleShot {
            project,
            dir,
            revision,
            ..
        } = shot;
        let (title, changes) = match only {
            Some(part) => (
                format!("{title}: {}", section_label(part)),
                look::section_ops_for(ws, project, dir, skill, &pack, part)?,
            ),
            None => (
                title.to_owned(),
                look::ops_for(ws, project, dir, skill, &pack)?,
            ),
        };
        let mut scratch = project.clone();
        ops::apply_all(&mut scratch, &changes)?;
        // Prefer a newly recorded part over a previous application of the same name.
        // The planner already hashed the pack, including any fonts, sounds and pictures.
        let source = scratch
            .style_parts
            .iter()
            .filter(|(part, source)| {
                only.is_none_or(|s| s == part.as_str())
                    && skill.file_name().is_some_and(|n| n == source.name())
                    && source.digest.is_some()
            })
            .max_by_key(|(part, source)| project.style_parts.get(*part) != Some(*source))
            .map(|(_, source)| source.clone());
        Ok(Self {
            title,
            revision: revision.1,
            project: scratch,
            changes,
            skill: skill.to_owned(),
            pack,
            source,
        })
    }

    /// Verify referenced files at commit, not during repaint or playback.
    pub fn files_match(&self, ws: &Workspace) -> bool {
        self.source.as_ref().is_none_or(|source| {
            skills::applied_source(ws, &self.skill)
                .is_ok_and(|current| current.as_ref() == Some(source))
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct RenderStamp {
    revision: ProjectRevision,
    half_second: i64,
}

impl RenderStamp {
    fn new(revision: ProjectRevision, at: f64) -> Self {
        Self {
            revision,
            half_second: (at * 2.0).round() as i64,
        }
    }
}

#[derive(Debug, PartialEq, Eq, Hash)]
enum PreviewKey<'a> {
    Style(&'a str, Option<RenderStamp>, Option<&'static str>),
    File(u64, &'a Path),
    Text(&'a str),
}

enum PreviewSource {
    Live {
        project: Arc<Project>,
        dir: PathBuf,
        skill: PathBuf,
        pack: Arc<LookPack>,
        only: Option<&'static str>,
        at: f64,
    },
    Catalog(&'static skills::StyleEntry),
    File {
        path: PathBuf,
        at: f64,
        width: u32,
    },
    Text(TextPreset),
}

impl PreviewSource {
    fn image(self, ws: &Workspace) -> Option<egui::ColorImage> {
        match self {
            Self::Live {
                project,
                dir,
                skill,
                pack,
                only,
                at,
            } => {
                let scratch =
                    look::thumbnail_project(ws, &project, &dir, &skill, &pack, only).ok()?;
                let canvas = &scratch.canvas;
                let scale = 320.0 / f64::from(canvas.width.max(canvas.height));
                let side = |n| (f64::from(n) * scale).round().max(1.0) as u32;
                let frame = render::render_frame(
                    &scratch,
                    &dir,
                    at.min(scratch.duration()),
                    side(canvas.width),
                    side(canvas.height),
                )
                .ok()?;
                Some(pixmap_image(&frame))
            }
            Self::Catalog(entry) => catalog_image(ws, entry),
            Self::Text(preset) => text_image(preset),
            Self::File { path, at, width } => {
                let image = veecut_engine::media::frame_rgba(&path, at, width).ok()?;
                // A replaced file may no longer match its recorded dimensions.
                let image = if image.height() > 160 {
                    let width = (image.width() * 160 / image.height()).max(1);
                    image::imageops::thumbnail(&image, width, 160)
                } else {
                    image
                };
                Some(egui::ColorImage::from_rgba_unmultiplied(
                    [image.width() as usize, image.height() as usize],
                    image.as_raw(),
                ))
            }
        }
    }
}

type PreviewJob = (egui::Id, PreviewSource);
type PreviewResult = (egui::Id, Option<egui::ColorImage>);

struct PreviewWorker {
    tx: mpsc::Sender<PreviewJob>,
    rx: mpsc::Receiver<PreviewResult>,
    busy: bool,
}

impl PreviewWorker {
    fn new(ws: &Workspace, ctx: &egui::Context) -> Self {
        let (tx, jobs) = mpsc::channel::<PreviewJob>();
        let (results, rx) = mpsc::channel();
        let ws = ws.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            while let Ok((key, source)) = jobs.recv() {
                if results.send((key, source.image(&ws))).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
        });
        Self {
            tx,
            rx,
            busy: false,
        }
    }
}

#[derive(Default)]
pub(super) struct LibraryPreviews {
    worker: Option<PreviewWorker>,
    cache: VecDeque<(egui::Id, Option<egui::TextureHandle>)>,
    project: Option<(ProjectRevision, Arc<Project>)>,
}

impl LibraryPreviews {
    pub(super) fn ready(&self) -> bool {
        // The grid starts the next visible uncached preview as soon as this worker is idle.
        !self.worker.as_ref().is_some_and(|worker| worker.busy)
    }

    pub(super) fn poll(&mut self, ctx: &egui::Context) {
        let Some(worker) = &mut self.worker else {
            return;
        };
        if let Ok((key, image)) = worker.rx.try_recv() {
            worker.busy = false;
            let image = image.map(|image| {
                ctx.load_texture("library preview", image, egui::TextureOptions::LINEAR)
            });
            // ponytail: recent thumbnails only; use an LRU if revisiting distant times is common.
            if self.cache.len() == 48 {
                self.cache.pop_front();
            }
            self.cache.push_back((key, image));
        }
    }

    fn image(
        &mut self,
        ui: &egui::Ui,
        area: egui::Rect,
        ws: &Workspace,
        key: PreviewKey<'_>,
        source: impl FnOnce(&mut Self) -> PreviewSource,
    ) -> Option<egui::TextureHandle> {
        if ui.is_sizing_pass() || !ui.is_rect_visible(area) {
            return None;
        }
        let key = egui::Id::unique(key);
        if let Some((_, image)) = self.cache.iter().find(|(cached, _)| *cached == key) {
            return image.clone();
        }
        if self.worker.as_ref().is_some_and(|worker| worker.busy) {
            return None;
        }
        let source = source(self);
        let worker = self
            .worker
            .get_or_insert_with(|| PreviewWorker::new(ws, ui.ctx()));
        worker.busy = worker.tx.send((key, source)).is_ok();
        None
    }

    fn project(&mut self, shot: &StyleShot<'_>) -> Arc<Project> {
        if let Some((revision, project)) = &self.project
            && *revision == shot.revision
        {
            return Arc::clone(project);
        }
        let project = Arc::new(shot.project.clone());
        self.project = Some((shot.revision, Arc::clone(&project)));
        project
    }
}

/// A preset with words of its own kind, alone on the colour of its card.
fn text_image(preset: TextPreset) -> Option<egui::ColorImage> {
    use TextPreset as Preset;
    let words = match preset {
        Preset::Hook => "Wait for this",
        Preset::Title => "Title",
        Preset::Card => "Good to know",
        Preset::LowerThird => "Ana Cruz\nReporter",
        Preset::Callout => "Look here",
        Preset::Counter => "1",
        Preset::Label => "Label",
        Preset::Quote => "So good.",
        Preset::List => "Record\nCut\nShare",
        Preset::Kinetic => "Go",
        Preset::Cta => "Follow",
        Preset::Keyword => "keyword",
        Preset::Chapter => "Chapter",
        Preset::Shock => "What",
        Preset::BlackCard => "Later",
        Preset::Mega => "Big",
        Preset::Marker => "marker",
        Preset::Meter => "Step 2",
        Preset::Plain => "Plain",
    };
    let mut canvas = Canvas::square();
    let [red, green, blue, _] = crate::theme::BG_RAISED.to_array();
    canvas.background = Color::rgb(red, green, blue);
    let mut project = Project::new("Preset", VideoKind::default(), canvas);
    let mut op = crate::timeline::preset_text(preset, 0.0);
    if let Op::AddText { text, position, .. } = &mut op {
        *text = words.into();
        *position = Some(Point { x: 0.5, y: 0.5 });
    }
    veecut_engine::ops::apply(&mut project, &op).ok()?;
    let side = 512;
    let frame = render::render_frame(&project, Path::new(""), 1.5, side, side).ok()?;
    Some(close_up(&pixmap_image(&frame)))
}

/// The part of a picture that is not its background, with some room around it, in the shape of a
/// card.
fn close_up(image: &egui::ColorImage) -> egui::ColorImage {
    let [width, height] = image.size;
    let (mut min, mut max) = ([width, height], [0, 0]);
    for (index, pixel) in image.pixels.iter().enumerate() {
        if *pixel != image.pixels[0] {
            let at = [index % width, index / width];
            for axis in [0, 1] {
                min[axis] = min[axis].min(at[axis]);
                max[axis] = max[axis].max(at[axis] + 1);
            }
        }
    }
    if min[0] >= max[0] {
        return image.clone();
    }
    let need = |axis: usize| (max[axis] - min[axis]) as f32 * 1.3;
    let tall = need(1).max(need(0) / 1.05).max(height as f32 * 0.16);
    let size = [tall * 1.05, tall].map(|side| (side as usize).min(width));
    let from = [0, 1].map(|axis| {
        let middle = (min[axis] + max[axis]) / 2;
        middle
            .saturating_sub(size[axis] / 2)
            .min(image.size[axis] - size[axis])
    });
    image.region_by_pixels(from, size)
}

fn catalog_image(ws: &Workspace, entry: &skills::StyleEntry) -> Option<egui::ColorImage> {
    let here = std::env::current_dir().ok();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let path = entry.path.join(&entry.preview);
    let image = ws
        .root
        .ancestors()
        .chain(here.as_deref().into_iter().flat_map(Path::ancestors))
        .chain(std::iter::once(source.as_path()))
        .filter(|root| root.join("looks/index.json").is_file())
        .find_map(|root| image::open(root.join(&path)).ok())
        // Keep the bundled catalog card available when Studio runs outside a checkout.
        .or_else(|| match path.to_str()? {
            "looks/archive-cutout/preview.jpg" => {
                image::load_from_memory(include_bytes!("../../../looks/archive-cutout/preview.jpg"))
                    .ok()
            }
            "looks/eyeshine/preview.jpg" => {
                image::load_from_memory(include_bytes!("../../../looks/eyeshine/preview.jpg")).ok()
            }
            "looks/gallery/preview.jpg" => {
                image::load_from_memory(include_bytes!("../../../looks/gallery/preview.jpg")).ok()
            }
            _ => None,
        })?;
    let image = image.thumbnail(320, 320).into_rgba8();
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [image.width() as usize, image.height() as usize],
        image.as_raw(),
    ))
}

fn palette(pack: &LookPack) -> Vec<Color> {
    let mut colors = Vec::new();
    colors.extend(pack.background);
    if let Some(captions) = &pack.captions {
        colors.extend(captions.color);
        colors.extend(captions.highlight);
    }
    for accent in pack
        .text
        .values()
        .chain(pack.overlays.iter().map(|overlay| &overlay.style))
        .filter_map(|style| style.accent)
    {
        if !colors.contains(&accent) {
            colors.push(accent);
        }
    }
    colors
}

fn facts(pack: &LookPack) -> String {
    if pack.parts_only {
        let labels = pack
            .sections()
            .into_iter()
            .map(section_label)
            .collect::<Vec<_>>();
        return labels.join(", ");
    }
    let mut facts = Vec::new();
    if let Some(grade) = pack.clips.as_ref().and_then(|clips| clips.grade.as_ref()) {
        facts.push(grade.look.label().to_string());
    } else if let Some(look) = &pack.look {
        facts.push(
            match look.preset {
                LookPreset::Natural => "Natural",
                LookPreset::Warm => "Warm",
                LookPreset::Cool => "Cool",
                LookPreset::BlackWhite => "Black and white",
                LookPreset::TealOrange => "Teal and orange",
                LookPreset::Vivid => "Vivid",
                LookPreset::Matte => "Matte",
            }
            .to_string(),
        );
    }
    if let Some(captions) = &pack.captions {
        facts.push(match captions.mode {
            Some(CaptionMode::Off) => "No captions".into(),
            Some(mode) => format!("{} captions", mode.label().to_lowercase()),
            None => "Caption styling".into(),
        });
    }
    if let Some(transition) = &pack.transitions {
        if transition.every > 1 {
            facts.push(format!(
                "{} every {} cuts",
                transition.kind.label(),
                transition.every
            ));
        } else {
            facts.push(format!("{} transitions", transition.kind.label()));
        }
    }
    if let Some(motion) = pack.clips.as_ref().and_then(|clips| clips.motion) {
        facts.push(motion.label().to_string());
    }
    if let Some(aspect) = &pack.aspect {
        facts.push(aspect.clone());
    }
    if facts.is_empty() {
        if !pack.text.is_empty() || !pack.overlays.is_empty() {
            facts.push("On-screen text".into());
        }
        if pack.background.is_some() {
            facts.push("Background colour".into());
        }
        if pack.sound.is_some() {
            facts.push("Sound".into());
        }
    }
    if facts.is_empty() {
        "No changes defined".into()
    } else {
        facts.join(", ")
    }
}

fn audio_tile(ui: &mut egui::Ui, area: egui::Rect, pack: &LookPack, part: &str) {
    let Some(sound) = &pack.sound else { return };
    let mut tile = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(area.shrink(4.0))
            .layout(egui::Layout::top_down(egui::Align::Center)),
    );
    let line = |tile: &mut egui::Ui, when: &str, reference: &str| {
        let name = reference.strip_prefix("kit:").unwrap_or(reference);
        tile.add(
            egui::Label::new(egui::RichText::new(when).small().color(ACCENT))
                .sense(egui::Sense::hover()),
        );
        tile.add(
            egui::Label::new(egui::RichText::new(name).small())
                .truncate()
                .sense(egui::Sense::hover()),
        )
        .on_hover_text(reference);
    };
    tile.spacing_mut().item_spacing.y = 1.0;
    if part == "music" {
        if let Some(music) = &sound.music {
            line(&mut tile, "Music", music);
            if let Some(db) = sound.music_db {
                tile.small(format!("{db} dB"));
            }
        }
    } else {
        if let Some(text) = &sound.text {
            line(&mut tile, "On text", text);
        }
        if let Some(cut) = &sound.cut {
            line(&mut tile, "At cuts", cut);
        }
    }
}

fn paint_palette(ui: &egui::Ui, area: egui::Rect, colors: &[Color]) {
    let strip = egui::Rect::from_center_size(area.center(), egui::vec2(area.width(), 12.0));
    if colors.is_empty() {
        ui.painter().rect_filled(strip, 0, LINE);
        return;
    }
    let segment = strip.width() / colors.len() as f32;
    for (index, color) in colors.iter().enumerate() {
        let left = strip.left() + segment * index as f32;
        let rect = egui::Rect::from_min_size(
            egui::pos2(left, strip.top()),
            egui::vec2(segment, strip.height()),
        );
        ui.painter().rect_filled(rect, 0, content_color(*color));
    }
}

impl Services {
    /// How a text preset looks. All previews share one worker, which draws only what is in sight,
    /// and one budget of textures.
    pub(crate) fn text_preview(
        &mut self,
        ui: &egui::Ui,
        area: egui::Rect,
        ws: &Workspace,
        preset: TextPreset,
    ) -> Option<egui::TextureHandle> {
        self.library_previews
            .image(ui, area, ws, PreviewKey::Text(preset.label()), |_| {
                PreviewSource::Text(preset)
            })
    }

    /// A frame of a file of the project.
    pub(crate) fn file_preview(
        &mut self,
        ui: &egui::Ui,
        area: egui::Rect,
        ws: &Workspace,
        epoch: u64,
        dir: &Path,
        asset: &veecut_engine::project::Asset,
    ) -> Option<egui::TextureHandle> {
        self.library_previews
            .image(ui, area, ws, PreviewKey::File(epoch, &asset.path), |_| {
                let ratio = f64::from(asset.width.max(1)) / f64::from(asset.height.max(1));
                PreviewSource::File {
                    path: dir.join(&asset.path),
                    at: (asset.duration / 3.0).min(2.0),
                    width: (144.0 * ratio.clamp(0.0, 1.0)).round() as u32,
                }
            })
    }

    /// A part opens alternatives across all installed packs, including saved mixes.
    /// The source is history, not a claim that the user never tweaked it afterwards.
    fn part_sources_ui(
        &mut self,
        ui: &mut egui::Ui,
        ws: &Workspace,
        project: &Project,
    ) -> Option<&'static str> {
        let parts = &project.style_parts;
        let fresh = self
            .part_check
            .as_ref()
            .is_some_and(|c| *c.sources == *parts);
        if !parts.is_empty() && !fresh && !self.skills_busy {
            self.check_parts(ws, project);
        }
        let states = self
            .part_check
            .as_ref()
            .filter(|c| *c.sources == *parts)
            .and_then(|c| c.result.as_ref());
        let attention =
            states.is_some_and(|s| s.values().any(|s| *s != skills::PartState::Current));
        let mut refresh = false;
        let mut picked = None;
        let label = if attention {
            egui::RichText::new("Parts (!)").color(WARN)
        } else {
            egui::RichText::new("Parts")
        };
        ui.menu_button(label, |ui| {
            ui.set_width(280.0);
            ui.strong("Choose a part to compare");
            if let Some(base) = &project.style {
                ui.small(format!("Base: {}", style_title(&base.name)));
            }
            ui.separator();
            for part in look::SECTION_NAMES {
                ui.push_id(part, |ui| {
                    ui.horizontal(|ui| {
                        if ui.selectable_label(self.style_part == Some(part), section_label(part)).clicked() {
                            picked = Some(part);
                            ui.close();
                        }
                        if let Some(source) = parts.get(part) {
                            if let Some(state) = states.and_then(|s| s.get(part))
                                && *state != skills::PartState::Current
                            {
                                ui.colored_label(WARN, egui::RichText::new(state.label()).small());
                            }
                            ui.add(egui::Label::new(style_title(source.name())).truncate())
                                .on_hover_ui(|ui| {
                                    ui.strong(format!("Last used: {}", style_title(source.name())));
                                    ui.label(&source.id);
                                    if let Some(digest) = &source.digest {
                                        ui.label(egui::RichText::new(digest).monospace().small());
                                    }
                                });
                        }
                    });
                });
            }
            if !parts.is_empty() {
                ui.separator();
                ui.small("Names show the last pack used for each part.");
                if states.is_some() {
                    refresh = ui.small_button("Check again").on_hover_text("Compare the last applied versions to the installed files. Your timeline stays as it is.").clicked();
                } else {
                    ui.weak("Checking installed packs…");
                }
            }
        }).response.on_hover_text(if attention {
            "Check your style sources. Some packs changed or are unavailable."
        } else {
            "Compare one part across styles and see which packs you used."
        });
        if refresh {
            self.check_parts(ws, project);
        }
        picked
    }

    pub(crate) fn browse_part(&mut self, part: Option<&'static str>, query: String) {
        self.style_part = part;
        self.style_query = query;
        self.style_rows = None;
    }

    pub(crate) fn set_style_search(&mut self, query: String, mixes: bool) {
        self.style_part = None;
        self.style_query = query;
        self.style_filter = if mixes {
            StyleFilter::Mixes
        } else {
            StyleFilter::All
        };
        self.style_rows = None;
    }

    /// The person's own mixes, or every style.
    pub(crate) fn show_mixes(&mut self, mixes: bool) {
        self.set_style_search(String::new(), mixes);
        if !mixes {
            self.style_filter = StyleFilter::ForThisVideo;
        }
    }

    pub(crate) fn clear_style_search(&mut self) {
        self.style_query.clear();
        self.style_rows = None;
    }

    /// Search stays reachable even when a long list is scrolled to the bottom.
    pub(crate) fn style_search(&mut self, ui: &mut egui::Ui) -> StyleNav {
        let id = egui::Id::unique(super::STYLE_SEARCH);
        let mut nav = StyleNav::default();
        if ui.memory(|m| m.has_focus(id)) {
            ui.input_mut(|i| {
                nav.step = isize::from(i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown))
                    - isize::from(i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp));
                nav.audition = i.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
            });
        }
        let old_filter = self.style_filter;
        ui.horizontal(|ui| {
            // Size the scope control first. A fixed allowance can widen the entire panel.
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some(part) = self.style_part {
                    let text = egui::RichText::new(format!("{} only ×", section_label(part)))
                        .color(ACCENT);
                    nav.close_part = ui
                        .button(text)
                        .on_hover_text("Close part comparison and return to styles.")
                        .clicked();
                } else if let Some((_, label)) = StyleFilter::CHIPS
                    .iter()
                    .find(|(value, _)| *value == self.style_filter)
                {
                    egui::ComboBox::from_id_salt("style_filter")
                        .icon(crate::kit::caret)
                        .selected_text(*label)
                        .width(130.0)
                        .show_ui(ui, |ui| {
                            for (value, label) in StyleFilter::CHIPS {
                                ui.selectable_value(&mut self.style_filter, value, label);
                            }
                        });
                }
                let search = crate::kit::search(ui, id, &mut self.style_query, "Search styles");
                nav.focused = search.has_focus();
                nav.reset = search.changed();
            });
        });
        nav.reset |= old_filter != self.style_filter
            || (self.style_rows.is_none() && !self.style_cards.is_empty());
        if nav.reset {
            self.style_rows = None;
        }
        nav
    }

    pub fn styles_tab(
        &mut self,
        ui: &mut egui::Ui,
        ws: &Workspace,
        shot: StyleShot<'_>,
        nav: StyleNav,
    ) -> Option<StyleAction> {
        let project = shot.project;
        let has_footage = project.duration() > 0.0;
        // Leave the first card's controls on screen at 960×640 with Large text.
        let compact = ui.clip_rect().height() < 200.0;
        if ui.clip_rect().height() >= 320.0 {
            ui.label(style_summary(project).unwrap_or_else(|| "No style yet".into()));
        }
        let picked = ui
            .horizontal_wrapped(|ui| {
                if compact {
                    ui.spacing_mut().button_padding.x = 7.0;
                }
                let part = self.part_sources_ui(ui, ws, project);
                if ui
                    .add_enabled(!self.skills_busy, egui::Button::new("Save mix…"))
                    .on_hover_text("Save selected style parts to use on another edit.")
                    .clicked()
                {
                    self.open_mix(ws, &shot);
                }
                if ui
                    .button(if compact { "Manage" } else { "Manage skills" })
                    .clicked()
                {
                    self.open_manage_skills();
                }
                part
            })
            .inner;
        if picked.is_some() || nav.close_part {
            return Some(StyleAction::Browse(picked));
        }
        let only = self.style_part;
        let applied = match only {
            Some(part) => project.style_parts.get(part).map(|source| source.name()),
            None => project.style.as_ref().map(|style| style.name.as_str()),
        };
        if self.style_cards.is_empty() && (only.is_none() || self.skills_busy) {
            if self.skills_busy {
                ui.horizontal(|ui| {
                    crate::theme::busy(ui);
                    ui.label("Checking installed styles…");
                });
            } else {
                ui.label("No styles installed yet.");
            }
            if only.is_none()
                && let Some(job) = self.style_catalog_ui(ui, ws)
            {
                self.skill_job(ws, job);
            }
            return None;
        }

        if self
            .style_rows
            .as_ref()
            .is_none_or(|rows| rows.kind != project.kind || rows.applied.as_deref() != applied)
        {
            self.style_rows = Some(StyleRows::new(self, project, applied));
        }
        let rows = self.style_rows.as_mut().unwrap();
        let count = rows.items.len();
        if count == 0 {
            if let Some(part) = only {
                if self.style_query.is_empty() {
                    ui.label(format!(
                        "No installed style offers {}. Use Manage to add one.",
                        section_label(part)
                    ));
                } else {
                    ui.label("No matches for this part.");
                    if ui.button("Clear search").clicked() {
                        self.clear_style_search();
                    }
                }
                return None;
            }
            let mixes = self.style_filter == StyleFilter::Mixes;
            if mixes && self.style_query.is_empty() {
                crate::kit::empty(ui, crate::icons::Icon::PALETTE, "No mixes yet", None);
                return None;
            }
            let icon = crate::icons::Icon::MAGNIFYING_GLASS;
            if crate::kit::empty(ui, icon, "Nothing by that name", Some("Show all")) {
                self.set_style_search(String::new(), mixes);
            }
            return None;
        }
        rows.cursor = rows.cursor.saturating_add_signed(nav.step).min(count - 1);
        let now = SystemTime::now();
        let mut action = None;
        let stamp = RenderStamp::new(shot.revision, shot.at);
        let ready = !self.skills_busy;
        if nav.audition && ready {
            let skill = &self.my_skills[rows.items[rows.cursor]];
            let card = &self.style_cards[&skill.name];
            if card.available() {
                action = Some(StyleAction::Try(
                    card.title.clone(),
                    skill.dir.clone(),
                    only,
                ));
            }
        }
        // One scroll area also contains sources, catalog and Adjust. Reserve the complete
        // card strip there, but only build controls for rows intersecting its viewport.
        let short_card = compact || only.is_some();
        let (thumb, padding) = if short_card { (78.0, 4) } else { (108.0, 6) };
        let height = thumb + 2.0 * (f32::from(padding) + 1.0);
        let gap = ui.spacing().item_spacing.y;
        let stride = height + gap;
        let (strip, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), count as f32 * stride - gap),
            egui::Sense::hover(),
        );
        let row_rect = |i: usize| {
            egui::Rect::from_min_size(
                strip.min + egui::vec2(0.0, i as f32 * stride),
                egui::vec2(strip.width(), height),
            )
        };
        if nav.step != 0 || nav.audition {
            ui.scroll_to_rect(row_rect(rows.cursor), None);
        }
        let clip = ui.clip_rect();
        let first = ((clip.top() - strip.top()) / stride).floor() as usize;
        let last = (((clip.bottom() - strip.top()) / stride).ceil() as usize).min(count);
        let previews = &mut self.library_previews;
        for row in first..last {
            let skill = &self.my_skills[rows.items[row]];
            let card = &self.style_cards[&skill.name];
            let is_applied = applied == Some(skill.name.as_str());
            let mut slot = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt(("style", &skill.name, only))
                    .max_rect(row_rect(row)),
            );
            egui::Frame::new()
                .fill(BG_RAISED)
                .stroke(egui::Stroke::new(1.0, if nav.focused && row == rows.cursor { ACCENT } else { LINE }))
                .corner_radius(CARD_RADIUS)
                .inner_margin(egui::Margin::same(padding))
                .show(&mut slot, |ui| {
                    if short_card {
                        ui.spacing_mut().interact_size.y = 22.0;
                        ui.spacing_mut().button_padding.y = 3.0;
                    }
                    ui.set_min_width(ui.available_width());
                    ui.horizontal_top(|ui| {
                        let can_apply = card.available() && ready;
                        let width = (ui.available_width() - 154.0).clamp(56.0, 112.0);
                        let (area, picture) = ui.allocate_exact_size(
                            egui::vec2(width, thumb),
                            if can_apply {
                                egui::Sense::drag()
                            } else {
                                egui::Sense::hover()
                            },
                        );
                        ui.painter().rect_filled(area, 4.0, crate::theme::BG_APP);
                        let start_drag = |ui: &egui::Ui, section| {
                            egui::DragAndDrop::set_payload(
                                ui.ctx(),
                                StyleDrop {
                                    name: skill.name.clone(),
                                    pack: Arc::clone(card.pack.as_ref().expect("only available styles drag")),
                                    title: card.title.clone(),
                                    dir: skill.dir.clone(),
                                    revision: shot.revision,
                                    section,
                                },
                            );
                        };
                        if can_apply {
                            if picture.drag_started() {
                                start_drag(ui, only);
                            }
                            picture
                                .on_hover_cursor(egui::CursorIcon::Grab)
                                .on_hover_text(if only.is_some() {
                                    "Drag onto the picture to try this part without saving."
                                } else {
                                    "Drag onto the picture to apply this style."
                                });
                        }
                        let displayed = card.pack.as_ref().is_some_and(|pack| {
                            if let Some(part @ ("music" | "sfx")) = only {
                                // Audio doesn't change the still. Show what to listen for
                                // instead of decoding the very same frame for every result.
                                audio_tile(ui, area, pack, part);
                                return true;
                            }
                            has_footage
                                && previews
                                    .image(
                                    ui,
                                    area,
                                    ws,
                                    PreviewKey::Style(&skill.name, Some(stamp), only),
                                    |previews| PreviewSource::Live {
                                        project: previews.project(&shot),
                                        dir: shot.dir.to_path_buf(),
                                        skill: skill.dir.clone(),
                                        pack: Arc::clone(pack),
                                        only,
                                        at: shot.at,
                                    },
                                )
                                .is_some_and(|picture| {
                                    crate::kit::cover(ui, area, &picture);
                                    true
                                })
                        });
                        if !displayed {
                            paint_palette(ui, area, &card.colors);
                        }
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 4.0;
                            ui.horizontal(|ui| {
                                let badge = if is_applied {
                                    Some((if only.is_some() { "Last used" } else { "Applied" }, OK))
                                } else if card.is_mix() {
                                    Some(("Mix", ACCENT))
                                } else if card.is_new(now) {
                                    Some(("New", ACCENT))
                                } else {
                                    None
                                };
                                if let Some((text, color)) = badge {
                                    ui.label(egui::RichText::new(text).small().color(color));
                                }
                                ui.add(
                                    egui::Label::new(egui::RichText::new(&card.title).strong())
                                        .truncate(),
                                )
                                .on_hover_text(&card.title);
                            });
                            if !short_card {
                                ui.add(egui::Label::new(egui::RichText::new(&card.facts).small().weak()).truncate())
                                    .on_hover_text(&card.facts);
                            }
                            if !card.available() {
                                card.show_unavailable(ui);
                                return;
                            }
                            ui.add_enabled_ui(ready, |ui| {
                                ui.horizontal(|ui| {
                                    if ui
                                        .button("Try")
                                        .on_hover_text("Preview without changing the edit.")
                                        .clicked()
                                    {
                                        action = Some(StyleAction::Try(
                                            card.title.clone(),
                                            skill.dir.clone(),
                                            only,
                                        ));
                                    }
                                    let label = if is_applied { "Reapply" } else { "Apply" };
                                    if ui
                                        .button(label)
                                        .on_hover_text(if only.is_some() {
                                            "Change only this part. Undo takes it back."
                                        } else if card.is_mix() {
                                            "Use just the saved parts. Undo takes them back together."
                                        } else {
                                            "Use the full style. Undo takes it back."
                                        })
                                        .clicked()
                                    {
                                        action = Some(match only {
                                            Some(part) => StyleAction::Section(skill.name.clone(), skill.dir.clone(), part),
                                            None => StyleAction::Apply(skill.name.clone(), skill.dir.clone()),
                                        });
                                    }
                                });
                                let picked = ui.horizontal(|ui| {
                                    let picked = if only.is_none() && !card.sections.is_empty() {
                                        section_menu(ui, &card.sections)
                                    } else { None };
                                    card.info(ui, skill, only);
                                    if let Some(part) = only {
                                        let detail = card.part_detail(part);
                                        ui.add(egui::Label::new(egui::RichText::new(detail).small().color(ACCENT)).truncate())
                                            .on_hover_text(detail);
                                    }
                                    picked
                                }).inner;
                                if let Some(pick) = picked {
                                    match pick {
                                        PartPick::Drag(part) => start_drag(ui, Some(part)),
                                        PartPick::Try(part) => {
                                            action = Some(StyleAction::Try(
                                                card.title.clone(),
                                                skill.dir.clone(),
                                                Some(part),
                                            ))
                                        }
                                        PartPick::Apply(part) => {
                                            action = Some(StyleAction::Section(
                                                skill.name.clone(),
                                                skill.dir.clone(),
                                                part,
                                            ))
                                        }
                                    }
                                }
                            });
                        });
                    });
                });
        }
        if only.is_none()
            && self.style_filter != StyleFilter::Mixes
            && self.style_query.is_empty()
            && let Some(job) = self.style_catalog_ui(ui, ws)
        {
            self.skill_job(ws, job);
        }
        action
    }

    pub(super) fn style_catalog_ui(
        &mut self,
        ui: &mut egui::Ui,
        ws: &Workspace,
    ) -> Option<SkillJob> {
        let mut any = false;
        let mut install = None;
        for entry in skills::style_catalog() {
            if self.my_skills.iter().any(|skill| {
                skill.has_look
                    && (skill.name == entry.name
                        || matches!(&skill.origin, skills::Origin::Catalog(repo)
                     if repo.strip_prefix("veecut/") == Some(entry.name.as_str())))
            }) {
                continue;
            }
            if !any {
                ui.separator();
                ui.heading("Styles from VeeCut");
                any = true;
            }
            ui.group(|ui| {
                ui.strong(&entry.title);
                if !entry.preview.is_empty() {
                    let (area, _) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 96.0),
                        egui::Sense::hover(),
                    );
                    let picture = self.library_previews.image(
                        ui,
                        area,
                        ws,
                        PreviewKey::Style(&entry.name, None, None),
                        |_| PreviewSource::Catalog(entry),
                    );
                    if let Some(picture) = picture {
                        crate::kit::cover(ui, area, &picture);
                    }
                }
                if !entry.genre.is_empty() {
                    ui.small(style_title(&entry.genre));
                }
                if entry.kinds.is_empty() {
                    ui.small("Any video");
                } else {
                    ui.small(
                        entry
                            .kinds
                            .iter()
                            .map(|kind| kind.label())
                            .collect::<Vec<_>>()
                            .join(", "),
                    );
                }
                if entry
                    .requires
                    .iter()
                    .any(|cap| !look::CAPS.contains(&cap.as_str()))
                {
                    ui.colored_label(WARN, "Needs a newer VeeCut");
                } else if ui
                    .add_enabled(!self.skills_busy, egui::Button::new("Install"))
                    .clicked()
                {
                    install = Some(SkillJob::Add(format!("veecut:{}", entry.name)));
                }
            });
        }
        install
    }

    /// Keep the same handle for an unchanged definition, even across an unrelated install.
    pub(super) fn replace_cards(
        &mut self,
        mut cards: std::collections::HashMap<String, StyleCard>,
    ) {
        for (name, card) in &mut cards {
            if let Some(previous) = self.style_cards.get(name)
                && previous.pack == card.pack
            {
                card.pack.clone_from(&previous.pack);
            }
        }
        if let Some(dialog) = &self.style_dialog {
            let name = &dialog.style.0;
            if cards.get(name).and_then(|c| c.pack.as_ref())
                != self.style_cards.get(name).and_then(|c| c.pack.as_ref())
            {
                self.style_dialog = None;
                self.notice = Some((
                    "The style changed. Open its inputs again before applying.".into(),
                    true,
                ));
            }
        }
        self.style_cards = cards;
    }

    pub(crate) fn same_card(&self, dir: &Path, shown: &Arc<LookPack>) -> bool {
        dir.file_name()
            .and_then(|n| n.to_str())
            .and_then(|name| self.style_cards.get(name))
            .and_then(|card| card.pack.as_ref())
            .is_some_and(|pack| Arc::ptr_eq(pack, shown))
    }

    pub(crate) fn stale_style(&mut self) {
        self.refresh_due = true;
        self.notice = Some(("The style changed or was removed. Nothing was applied. Try it again after the library refreshes.".into(), true));
    }

    /// A CLI edit can land between frames, even before the agent reports completion.
    /// Plan from the checked definition instead of reopening the path after this comparison.
    pub(crate) fn checked_style(&mut self, dir: &Path) -> Option<Arc<LookPack>> {
        if let Some(name) = dir.file_name().and_then(|n| n.to_str())
            && let Some(card) = self.style_cards.get(name)
            && let Some(pack) = &card.pack
            && dir.symlink_metadata().is_ok_and(|m| m.is_dir())
            && dir.join("SKILL.md").is_file()
            && look::load(dir).is_ok_and(|current| current == **pack)
        {
            return Some(Arc::clone(pack));
        }
        self.stale_style();
        None
    }

    pub(crate) fn configure_style(
        &mut self,
        ws: &Workspace,
        shot: StyleShot<'_>,
        name: String,
        dir: PathBuf,
    ) -> Option<(String, PathBuf)> {
        let card = self.style_cards.get(&name)?;
        let pack = card.pack.as_ref()?;
        let colors: Vec<_> = pack
            .vars
            .iter()
            .filter_map(|(key, value)| {
                let c = Color::parse(value).ok()?;
                Some((key.clone(), [c.r, c.g, c.b, c.a]))
            })
            .collect();
        if colors.is_empty() && pack.slots.is_empty() {
            return Some((name, dir));
        }
        self.style_dialog = Some(ApplyDialog::new(
            ws,
            shot,
            (name, dir),
            card.title.clone(),
            &pack.slots,
            colors,
        ));
        None
    }

    pub(crate) fn style_dialog_open(&self) -> bool {
        self.style_dialog.is_some() || self.save_mix.is_some()
    }

    pub(crate) fn close_style_dialog(&mut self) {
        self.style_dialog = None;
        self.save_mix = None;
    }

    pub(crate) fn open_mix(&mut self, ws: &Workspace, shot: &StyleShot<'_>) {
        let project = self.library_previews.project(shot);
        let (tx, rx) = mpsc::channel();
        let dir = shot.dir.to_owned();
        let ws = ws.clone();
        thread::spawn(move || {
            let capture = look::MixCapture::new(&ws, &project, &dir);
            let selected = capture
                .sections()
                .into_iter()
                .filter(|&part| part != "overlays" && project.style_parts.contains_key(part))
                .map(str::to_owned)
                .collect();
            let _ = tx.send((capture, selected));
            crate::wake();
        });
        self.save_mix = Some(MixDialog {
            revision: shot.revision,
            rx,
            capture: None,
            parts: Vec::new(),
            selected: Vec::new(),
            name: String::new(),
            description: String::new(),
        });
    }

    fn mix_window(
        &mut self,
        ctx: &egui::Context,
        ws: &Workspace,
        revision: Option<ProjectRevision>,
    ) {
        let Some(dialog) = &mut self.save_mix else {
            return;
        };
        if revision != Some(dialog.revision) {
            self.save_mix = None;
            self.notice = Some((
                "The edit changed. Open Save mix again to use the current settings.".into(),
                true,
            ));
            return;
        }
        if !dialog.ready() {
            match dialog.rx.try_recv() {
                Ok((capture, selected)) => {
                    dialog.parts = capture.sections();
                    dialog.selected = selected;
                    if dialog.selected.is_empty() {
                        dialog.selected.push("captions".into());
                    }
                    dialog.capture = Some(capture);
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.save_mix = None;
                    self.notice = Some((
                        "Could not read the style mix. Open Save mix to try again.".into(),
                        true,
                    ));
                    return;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        let response = crate::kit::modal(ctx, "save_style_mix").show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 64.0).clamp(260.0, 484.0));
            ui.label(egui::RichText::new("Save style mix").text_style(crate::theme::title()));
            ui.label("Choose what to reuse on other edits. Everything else stays as it is.");
            let name = ui.add(
                egui::TextEdit::singleline(&mut dialog.name)
                    .hint_text("Name, for example evening-news")
                    .desired_width(f32::INFINITY),
            );
            let title = dialog.name.trim();
            let duplicate = self
                .my_skills
                .iter()
                .any(|skill| skill.name.eq_ignore_ascii_case(title));
            let valid = !title.is_empty() && skills::validate_name(title).is_ok();
            if duplicate {
                ui.colored_label(WARN, "That name is already in use. Choose another.");
            } else if !title.is_empty() && !valid {
                ui.colored_label(
                    WARN,
                    "Use a new name like evening-news, without spaces or slashes.",
                );
            }
            ui.add(
                egui::TextEdit::singleline(&mut dialog.description)
                    .hint_text("When to use it (optional)")
                    .desired_width(f32::INFINITY),
            );
            ui.separator();
            egui::ScrollArea::vertical()
                .max_height((ctx.content_rect().height() - 218.0).max(140.0))
                .show(ui, |ui| dialog.choices(ui));
            ui.separator();
            let can_save = valid
                && !duplicate
                && dialog.ready()
                && !self.skills_busy
                && !dialog.selected.is_empty();
            ui.horizontal(|ui| {
                let save = ui
                    .add_enabled(can_save, crate::kit::filled("Save mix"))
                    .clicked();
                let cancel = ui.button("Cancel").clicked();
                ui.weak(format!("{} selected", dialog.selected.len()));
                (
                    save || can_save
                        && name.lost_focus()
                        && ui.input(|i| i.key_pressed(egui::Key::Enter)),
                    cancel,
                )
            })
            .inner
        });
        let (save, cancel) = response.inner;
        if cancel || response.should_close() {
            self.save_mix = None;
        } else if save
            && let Some(dialog) = self.save_mix.take()
            && let Some(capture) = dialog.capture
        {
            match capture.select(&dialog.selected) {
                Err(e) => self.notice = Some((format!("{e:#}"), true)),
                Ok(pack) => {
                    let name = dialog.name.trim().to_owned();
                    let description = if dialog.description.trim().is_empty() {
                        format!(
                            "Reuse {} without replacing other style parts.",
                            pack.sections().join(", ")
                        )
                    } else {
                        dialog.description.trim().to_owned()
                    };
                    self.set_style_search(name.clone(), true);
                    self.skill_job(
                        ws,
                        SkillJob::New {
                            name,
                            description,
                            look: Some(pack),
                        },
                    );
                }
            }
        }
    }

    pub(crate) fn style_dialog(
        &mut self,
        ctx: &egui::Context,
        ws: &Workspace,
        revision: Option<ProjectRevision>,
    ) -> Option<(String, PathBuf, look::ApplyInput)> {
        if self.save_mix.is_some() {
            self.mix_window(ctx, ws, revision);
            return None;
        }
        let dialog = self.style_dialog.as_mut()?;
        if revision != Some(dialog.revision) {
            self.style_dialog = None;
            return None;
        }
        let response = crate::kit::modal(ctx, "apply_style").show(ctx, |ui| {
            ui.heading(format!("Apply {}", dialog.title));
            egui::ScrollArea::vertical()
                .max_height(360.0)
                .show(ui, |ui| dialog.edit(ui));
            ui.horizontal(|ui| {
                (
                    ui.add(crate::kit::filled("Apply")).clicked(),
                    ui.button("Cancel").clicked(),
                )
            })
            .inner
        });
        let (apply, cancel) = response.inner;
        if apply {
            let dialog = self.style_dialog.take()?;
            let input = dialog.input();
            return Some((dialog.style.0, dialog.style.1, input));
        }
        if cancel || response.should_close() {
            self.style_dialog = None;
        }
        None
    }
}

pub(super) struct MixDialog {
    revision: ProjectRevision,
    rx: mpsc::Receiver<(look::MixCapture, Vec<String>)>,
    capture: Option<look::MixCapture>,
    parts: Vec<&'static str>,
    selected: Vec<String>,
    name: String,
    description: String,
}

impl MixDialog {
    pub(super) fn ready(&self) -> bool {
        self.capture.is_some()
    }

    fn choices(&mut self, ui: &mut egui::Ui) {
        let Some(capture) = &self.capture else {
            ui.horizontal(|ui| {
                crate::theme::busy(ui);
                ui.label("Checking reusable parts…");
            });
            return;
        };
        egui::Grid::new("save_mix_parts")
            .num_columns(2)
            .min_row_height(24.0)
            .spacing(egui::vec2(18.0, 2.0))
            .show(ui, |ui| {
                for &part in &self.parts {
                    let mut selected = self.selected.iter().any(|p| p == part);
                    if ui.checkbox(&mut selected, section_label(part)).changed() {
                        if selected {
                            self.selected.push(part.to_owned());
                        } else {
                            self.selected.retain(|p| p != part);
                        }
                    }
                    let detail = match part {
                        "canvas" => "Background colour, not frame size",
                        "look" => "Colour and tone",
                        "captions" => "Caption design, not the transcript",
                        "text" => "Text formatting, not the words",
                        "clips" => "First visual clip’s treatment, fit and motion",
                        "transitions" => "Cut pattern and timing",
                        "overlays" => "Includes the words on fixed style overlays",
                        "music" => "Original kit loop and level",
                        "sfx" => "Kit sounds at text entrances and cuts",
                        _ => unreachable!(),
                    };
                    if part == "overlays" {
                        ui.colored_label(WARN, detail);
                    } else {
                        ui.weak(detail);
                    }
                    ui.end_row();
                }
            });
        for (part, why) in &capture.unavailable {
            ui.colored_label(WARN, format!("{}: {why}", section_label(part)));
        }
        ui.small("Uses applied settings, not a temporary preview. No footage, audio or font files are copied.");
    }
}

struct Picture {
    label: String,
    value: String,
}

enum SlotEdit {
    Pictures { one: bool, selected: Vec<bool> },
    Text(String),
    Words(String),
}

pub(super) struct ApplyDialog {
    style: (String, PathBuf),
    revision: ProjectRevision,
    title: String,
    colors: Vec<(String, [u8; 4])>,
    slots: Vec<(String, String, SlotEdit)>,
    pictures: Vec<Picture>,
}

impl ApplyDialog {
    fn new(
        ws: &Workspace,
        shot: StyleShot<'_>,
        style: (String, PathBuf),
        title: String,
        slots: &std::collections::BTreeMap<String, look::Slot>,
        colors: Vec<(String, [u8; 4])>,
    ) -> Self {
        let mut pictures = Vec::new();
        let mut project_count = 0;
        if slots
            .values()
            .any(|slot| matches!(slot.kind, look::SlotKind::Image | look::SlotKind::Images))
        {
            let mut project_paths = HashSet::new();
            for asset in &shot.project.assets {
                if asset.kind == AssetKind::Image && !asset.id.starts_with("look-asset-") {
                    if let Ok(path) = shot.dir.join(&asset.path).canonicalize() {
                        project_paths.insert(path);
                    }
                    pictures.push(Picture {
                        label: filename(&asset.path),
                        value: asset.id.clone(),
                    });
                }
            }
            project_count = pictures.len();
            for (path, kind) in inbox_files(ws) {
                if kind == InboxKind::Image
                    && let Ok(path) = path.canonicalize()
                    && !project_paths.contains(&path)
                    && let Some(value) = path.to_str()
                {
                    pictures.push(Picture {
                        label: format!("{} (inbox)", filename(&path)),
                        value: value.into(),
                    });
                }
            }
        }
        let slots = slots
            .iter()
            .map(|(name, slot)| {
                let edit = match slot.kind {
                    look::SlotKind::Images | look::SlotKind::Image => {
                        let one = slot.kind == look::SlotKind::Image;
                        let count = if one {
                            project_count.min(1)
                        } else {
                            project_count
                        };
                        SlotEdit::Pictures {
                            one,
                            selected: (0..pictures.len()).map(|index| index < count).collect(),
                        }
                    }
                    look::SlotKind::Text => SlotEdit::Text(String::new()),
                    look::SlotKind::Words => SlotEdit::Words(String::new()),
                };
                (name.clone(), slot.hint.clone(), edit)
            })
            .collect();
        Self {
            style,
            revision: shot.revision,
            title,
            colors,
            slots,
            pictures,
        }
    }

    fn edit(&mut self, ui: &mut egui::Ui) {
        for (name, color) in &mut self.colors {
            ui.push_id(name.as_str(), |ui| {
                ui.horizontal(|ui| {
                    ui.label(style_title(name));
                    ui.color_edit_button_srgba_unmultiplied(color);
                });
            });
        }
        for (name, hint, edit) in &mut self.slots {
            ui.push_id(name.as_str(), |ui| {
                ui.strong(style_title(name));
                if !hint.is_empty() {
                    ui.label(hint.as_str());
                }
                match edit {
                    SlotEdit::Pictures { one, selected } => {
                        if self.pictures.is_empty() {
                            ui.weak("No pictures in this project or the inbox.");
                        }
                        for (index, picture) in self.pictures.iter().enumerate() {
                            if ui.checkbox(&mut selected[index], &picture.label).changed()
                                && *one
                                && selected[index]
                            {
                                selected.fill(false);
                                selected[index] = true;
                            }
                        }
                    }
                    SlotEdit::Text(value) => {
                        ui.text_edit_singleline(value);
                    }
                    SlotEdit::Words(value) => {
                        ui.add(egui::TextEdit::multiline(value).hint_text("One word per line"));
                    }
                }
            });
        }
    }

    fn input(&self) -> look::ApplyInput {
        look::ApplyInput {
            vars: self
                .colors
                .iter()
                .map(|(name, rgba)| {
                    let [r, g, b, a] = *rgba;
                    (name.clone(), Color::rgba(r, g, b, a).into())
                })
                .collect(),
            slots: self
                .slots
                .iter()
                .map(|(name, _, edit)| {
                    let values = match edit {
                        SlotEdit::Pictures { selected, .. } => self
                            .pictures
                            .iter()
                            .zip(selected)
                            .filter(|(_, chosen)| **chosen)
                            .map(|(picture, _)| picture.value.clone())
                            .collect(),
                        SlotEdit::Text(value) => (!value.trim().is_empty())
                            .then(|| value.clone())
                            .into_iter()
                            .collect(),
                        SlotEdit::Words(value) => value
                            .lines()
                            .map(str::trim)
                            .filter(|word| !word.is_empty())
                            .map(str::to_owned)
                            .collect(),
                    };
                    (name.clone(), values)
                })
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "starts Studio services; run with an isolated VEECUT_HOME"]
    fn save_mix_checks_revision_and_writes_the_selected_parts_from_the_dialog() {
        use egui::{Event, Pos2};
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(tmp.path()).unwrap();
        let mut services = Services::new(&ws.root);
        let project = Project::new(
            "Draft",
            VideoKind::Vlog,
            veecut_engine::project::Canvas::square(),
        );
        let shot = StyleShot {
            project: &project,
            dir: tmp.path(),
            revision: (1, 3),
            at: 0.0,
        };
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let frame = |s: &mut Services, events| {
            s.poll(&ctx, &ws);
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        Pos2::ZERO,
                        egui::vec2(738.0, 492.0),
                    )),
                    events,
                    ..Default::default()
                },
                |_| {
                    s.style_dialog(&ctx, &ws, Some(shot.revision));
                },
            );
            output.textures_delta.clear();
            output.shapes
        };
        let click = |s: &mut Services, label: &str| {
            let shapes = frame(s, vec![]);
            let pos = shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(t) if t.galley.text() == label => {
                        Some(egui::Rect::from_min_size(t.pos, t.galley.size()).center())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing {label}"));
            let press = |pressed| Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            frame(s, vec![Event::PointerMoved(pos), press(true)]);
            frame(s, vec![press(false)]);
        };
        services.open_mix(&ws, &shot);
        services.style_dialog(&ctx, &ws, Some((1, 4)));
        assert!(!services.style_dialog_open());
        assert!(services.notice.as_ref().unwrap().0.contains("edit changed"));
        services.open_mix(&ws, &shot);
        let start = std::time::Instant::now();
        while !services.library_previews_ready() || !services.styles_ready() {
            assert!(start.elapsed() < Duration::from_secs(15));
            frame(&mut services, vec![]);
            thread::yield_now();
        }
        frame(&mut services, vec![]);
        click(&mut services, "Name, for example evening-news");
        frame(&mut services, vec![Event::Text("portable".into())]);
        click(&mut services, "Colour look");
        click(&mut services, "Save mix");
        assert!(!services.style_dialog_open());
        while !services.styles_ready() {
            assert!(start.elapsed() < Duration::from_secs(20));
            services.poll(&ctx, &ws);
            thread::yield_now();
        }
        for root in ws.skill_dirs() {
            let saved = look::load(&root.join("portable")).unwrap();
            assert!(saved.parts_only);
            assert_eq!(saved.sections(), ["look", "captions"]);
        }
        assert!(services.look_skills().any(|s| s.name == "portable"));
    }

    #[test]
    fn section_menu_shows_declared_labels_and_returns_selected_section() {
        let pack = LookPack {
            aspect: Some("1:1".into()),
            captions: Some(Default::default()),
            ..LookPack::default()
        };
        let sections = pack.sections();
        assert_eq!(sections, ["canvas", "captions"]);
        let ctx = egui::Context::default();
        let frame = |sections: &[&'static str], events| {
            let mut selected = None;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| selected = section_menu(ui, sections),
            );
            output.textures_delta.clear();
            let labels: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) => Some((
                        text.galley.text().to_owned(),
                        egui::Rect::from_min_size(text.pos, text.galley.size()).center(),
                    )),
                    _ => None,
                })
                .collect();
            (selected, labels)
        };
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let (_, labels) = frame(&sections, Vec::new());
        let menu = labels
            .iter()
            .find(|(label, _)| label == "Use only…")
            .unwrap()
            .1;
        frame(
            &sections,
            vec![egui::Event::PointerMoved(menu), button(menu, true)],
        );
        frame(&sections, vec![button(menu, false)]);
        let (_, labels) = frame(&sections, Vec::new());
        let options: Vec<_> = labels
            .iter()
            .filter(|(label, _)| {
                label != "Use only…" && label != "Try" && !label.starts_with("Click a name")
            })
            .map(|(label, _)| label.as_str())
            .collect();
        assert_eq!(options, ["Canvas", "Captions"]);
        let caption = labels
            .iter()
            .find(|(label, _)| label == "Captions")
            .unwrap()
            .1;
        frame(
            &sections,
            vec![egui::Event::PointerMoved(caption), button(caption, true)],
        );
        assert_eq!(
            frame(&sections, vec![button(caption, false)]).0,
            Some(PartPick::Apply("captions"))
        );

        // The neighbouring preview action must not commit a style. Dragging the
        // name must not also activate its single-click shortcut on release.
        for drag in [false, true] {
            frame(
                &sections,
                vec![egui::Event::PointerMoved(menu), button(menu, true)],
            );
            frame(&sections, vec![button(menu, false)]);
            let (_, labels) = frame(&sections, Vec::new());
            let (_, pos) = labels
                .iter()
                .rev()
                .find(|(label, _)| label == if drag { "Captions" } else { "Try" })
                .unwrap();
            let pos = *pos;
            frame(
                &sections,
                vec![egui::Event::PointerMoved(pos), button(pos, true)],
            );
            if drag {
                let end = pos + egui::vec2(80.0, 0.0);
                assert_eq!(
                    frame(&sections, vec![egui::Event::PointerMoved(end)]).0,
                    Some(PartPick::Drag("captions"))
                );
                assert_eq!(frame(&sections, vec![button(end, false)]).0, None);
            } else {
                assert_eq!(
                    frame(&sections, vec![button(pos, false)]).0,
                    Some(PartPick::Try("captions"))
                );
            }
        }

        frame(
            &look::SECTION_NAMES,
            vec![egui::Event::PointerMoved(menu), button(menu, true)],
        );
        frame(&look::SECTION_NAMES, vec![button(menu, false)]);
        let (_, labels) = frame(&look::SECTION_NAMES, Vec::new());
        let options: Vec<_> = labels
            .iter()
            .filter(|(label, _)| {
                label != "Use only…" && label != "Try" && !label.starts_with("Click a name")
            })
            .map(|(label, _)| label.as_str())
            .collect();
        assert_eq!(
            options,
            [
                "Canvas",
                "Colour look",
                "Captions",
                "Text styles",
                "Clip look",
                "Transitions",
                "Overlays",
                "Music",
                "Sound effects",
            ]
        );
    }

    #[test]
    fn packs_without_kinds_are_any_video_not_suited_to_current_kind() {
        assert!(!StyleFilter::ForThisVideo.includes(&[], VideoKind::Explainer, false));
        assert!(StyleFilter::AnyVideo.includes(&[], VideoKind::Explainer, false));
        assert!(StyleFilter::ForThisVideo.includes(
            &[VideoKind::Explainer],
            VideoKind::Explainer,
            false
        ));
        assert!(StyleFilter::TalkingHead.includes(
            &[VideoKind::Documentary],
            VideoKind::Explainer,
            false
        ));
        assert!(StyleFilter::ForThisVideo.includes(&[], VideoKind::Explainer, true));
        assert!(StyleFilter::Mixes.includes(&[], VideoKind::Explainer, true));
        assert!(!StyleFilter::Mixes.includes(&[], VideoKind::Explainer, false));
        assert_eq!(style_title("veecut-editorial"), "Editorial");
    }

    /// Time only steady-state UI work, not disk scans or thumbnail renders.
    #[test]
    #[ignore = "opt-in style browser microbenchmark with an isolated VEECUT_HOME"]
    fn style_browser_repaint() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(tmp.path()).unwrap();
        let mut services = Services::new(&ws.root);
        services.skills_busy = false;
        services.style_filter = StyleFilter::All;
        let project = Project::new(
            "Library",
            VideoKind::Vlog,
            veecut_engine::project::Canvas::vertical(),
        );
        let shared = Arc::new(
            look::MixCapture::new(&ws, &project, tmp.path())
                .select(&["captions".into()])
                .unwrap(),
        );
        for i in 0..256 {
            let name = format!("preset-{i:03}");
            services.my_skills.push(skills::InstalledSkill {
                name: name.clone(),
                description: "Synthetic caption mix".into(),
                dir: ws.root.join(&name),
                origin: skills::Origin::Own,
                has_look: true,
                notes: Vec::new(),
            });
            services.style_cards.insert(
                name.clone(),
                StyleCard {
                    title: style_title(&name),
                    search: format!("{name} captions"),
                    facts: facts(&shared),
                    kinds: Vec::new(),
                    colors: Vec::new(),
                    installed: None,
                    pack: Some(Arc::clone(&shared)),
                    sections: shared.sections(),
                    unavailable: None,
                },
            );
        }
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        for part in look::SECTION_NAMES {
            services.browse_part(Some(part), String::new());
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(256.0, 410.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    let right = ui.max_rect().right();
                    services.style_search(ui);
                    assert!(
                        ui.min_rect().right() <= right + 0.5,
                        "{part} covers the viewer"
                    );
                },
            );
            output.textures_delta.clear();
        }
        for only in [None, Some("captions")] {
            services.browse_part(only, String::new());
            let mut samples = Vec::new();
            let mut bottom = 0.0;
            for i in 0..34 {
                let start = std::time::Instant::now();
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(256.0, 410.0),
                        )),
                        ..Default::default()
                    },
                    |ui| {
                        let nav = services.style_search(ui);
                        let mut scroll = egui::ScrollArea::vertical().id_salt(only);
                        if i >= 32 {
                            scroll = scroll.vertical_scroll_offset(bottom);
                        }
                        scroll.show(ui, |ui| {
                            services.styles_tab(
                                ui,
                                &ws,
                                StyleShot {
                                    project: &project,
                                    dir: tmp.path(),
                                    revision: (1, 0),
                                    at: 0.0,
                                },
                                nav,
                            );
                        });
                    },
                );
                let elapsed = start.elapsed();
                output.textures_delta.clear();
                if i >= 2 {
                    let row_y = |title: &str| {
                        output
                            .shapes
                            .iter()
                            .find_map(|s| match &s.shape {
                                egui::Shape::Text(t) if t.galley.text() == title => Some(t.pos.y),
                                _ => None,
                            })
                            .unwrap_or_else(|| panic!("cannot reach {title} in {only:?}"))
                    };
                    let y = row_y(if i < 32 { "Preset 000" } else { "Preset 255" });
                    if i == 31 {
                        // Scroll by actual rows: compact cards are shorter, and the catalog
                        // below the last installed style can fill more than a whole screen.
                        bottom = (row_y("Preset 001") - y) * 254.0;
                    }
                    if i < 32 {
                        samples.push(elapsed);
                    }
                }
            }
            samples.sort_unstable();
            eprintln!(
                "Styles (256 mixes, 256×410, {}): median {:?}, p95 {:?}",
                only.unwrap_or("whole"),
                samples[15],
                samples[28]
            );
        }
    }

    #[test]
    fn new_badge_expires_at_seven_days() {
        let installed = SystemTime::now();
        let card = StyleCard {
            title: String::new(),
            search: String::new(),
            facts: String::new(),
            kinds: Vec::new(),
            colors: Vec::new(),
            installed: Some(installed),
            pack: None,
            sections: Vec::new(),
            unavailable: None,
        };
        assert!(card.is_new(installed));
        assert!(card.is_new(installed + Duration::from_secs(604_799)));
        assert!(!card.is_new(installed + Duration::from_secs(604_800)));
    }

    #[test]
    fn live_cache_separates_styles_revisions_and_half_seconds() {
        let key = |style: &str, revision, at| {
            egui::Id::unique(PreviewKey::Style(
                style,
                Some(RenderStamp::new(revision, at)),
                None,
            ))
        };
        let base = key("archive", (1, 3), 2.30);
        let part = |section| {
            egui::Id::unique(PreviewKey::Style(
                "archive",
                Some(RenderStamp::new((1, 3), 2.30)),
                Some(section),
            ))
        };
        assert_ne!(base, part("captions"));
        assert_ne!(part("captions"), part("overlays"));
        assert_eq!(base, key("archive", (1, 3), 2.74));
        assert_ne!(base, key("archive", (1, 3), 2.75));
        assert_ne!(base, key("archive", (1, 4), 2.30));
        assert_ne!(base, key("archive", (2, 3), 2.30));
        assert_ne!(base, key("arcade", (1, 3), 2.30));
    }

    #[test]
    fn dialog_defaults_to_project_pictures_and_preserves_picker_order() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace {
            root: tmp.path().into(),
        };
        std::fs::create_dir(ws.inbox()).unwrap();
        std::fs::write(ws.inbox().join("fresh.jpg"), []).unwrap();
        let (dir, mut project) = ws
            .create_project(
                "picker",
                VideoKind::Clips,
                veecut_engine::project::Canvas::vertical(),
            )
            .unwrap();
        for (id, path) in [("asset-z", "z.jpg"), ("asset-a", "a.jpg")] {
            project.assets.push(
                serde_json::from_value(serde_json::json!({
                    "id": id,
                    "path": path,
                    "kind": "image",
                }))
                .unwrap(),
            );
        }
        let slots = [(
            "pictures".into(),
            look::Slot {
                kind: look::SlotKind::Images,
                hint: String::new(),
                on_empty: look::OnEmpty::Skip,
            },
        )]
        .into();
        let mut dialog = ApplyDialog::new(
            &ws,
            StyleShot {
                project: &project,
                dir: &dir,
                revision: (1, 0),
                at: 0.0,
            },
            ("style".into(), PathBuf::new()),
            "Style".into(),
            &slots,
            vec![("ink".into(), [0x12, 0x34, 0x56, 0x78])],
        );
        assert_eq!(dialog.input().slots["pictures"], ["asset-z", "asset-a"]);

        let SlotEdit::Pictures { selected, .. } = &mut dialog.slots[0].2 else {
            panic!("expected a picture slot");
        };
        selected[0] = false;
        selected[2] = true;
        let input = dialog.input();
        assert_eq!(input.vars["ink"], "#12345678");
        let inbox = ws.inbox().join("fresh.jpg").canonicalize().unwrap();
        assert_eq!(
            input.slots["pictures"],
            ["asset-a", inbox.to_str().unwrap()]
        );
    }
}
