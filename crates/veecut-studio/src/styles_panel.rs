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
    project::{AssetKind, CaptionMode, Color, LookPreset},
    render,
    workspace::Workspace,
};

use super::{LookPack, Project, Services, SkillJob, VideoKind, egui, look, skills};
use crate::{
    app::{InboxKind, filename, inbox_files, paint_texture, pixmap_image},
    theme::{ACCENT, BG_RAISED, CARD_RADIUS, LINE, OK, WARN, content_color, primary},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum StyleFilter {
    ForThisVideo,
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

    fn includes(self, kinds: &[VideoKind], current: VideoKind) -> bool {
        use VideoKind::*;
        match self {
            Self::ForThisVideo => kinds.contains(&current),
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

pub(crate) fn style_summary(project: &Project) -> Option<String> {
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
        let search = format!(
            "{} {title} {facts} {genre} {}",
            skill.name, skill.description
        )
        .to_lowercase();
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
            sections: pack.as_deref().map_or_else(Vec::new, LookPack::sections),
            pack,
            unavailable,
        })
    }

    pub(super) fn available(&self) -> bool {
        self.pack.is_some()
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

pub(crate) enum StyleAction {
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
}

impl StyleTrial {
    pub fn new(
        ws: &Workspace,
        project: &Project,
        dir: &Path,
        revision: u64,
        title: &str,
        skill: &Path,
        only: Option<&str>,
    ) -> anyhow::Result<Self> {
        let (title, changes) = match only {
            Some(part) => (
                format!("{title}: {}", section_label(part)),
                look::section_plan(ws, project, dir, skill, part)?,
            ),
            None => (
                title.to_owned(),
                look::ops_for(ws, project, dir, skill, &look::load(skill)?)?,
            ),
        };
        let mut scratch = project.clone();
        ops::apply_all(&mut scratch, &changes)?;
        Ok(Self {
            title,
            revision,
            project: scratch,
            changes,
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
    Style(&'a str, Option<RenderStamp>),
    File(u64, &'a Path),
}

enum PreviewSource {
    Live {
        project: Arc<Project>,
        dir: PathBuf,
        skill: PathBuf,
        pack: Arc<LookPack>,
        at: f64,
    },
    Catalog(&'static skills::StyleEntry),
    File {
        path: PathBuf,
        at: f64,
        width: u32,
    },
}

impl PreviewSource {
    fn image(self, ws: &Workspace) -> Option<egui::ColorImage> {
        match self {
            Self::Live {
                project,
                dir,
                skill,
                pack,
                at,
            } => {
                let scratch = look::thumbnail_project(ws, &project, &dir, &skill, &pack).ok()?;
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
    ) -> bool {
        if ui.is_sizing_pass() || !ui.is_rect_visible(area) {
            return false;
        }
        let key = egui::Id::unique(key);
        if let Some((_, image)) = self.cache.iter().find(|(cached, _)| *cached == key) {
            if let Some(image) = image {
                paint_texture(ui, area, image);
                return true;
            }
            return false;
        }
        if self.worker.as_ref().is_some_and(|worker| worker.busy) {
            return false;
        }
        let source = source(self);
        let worker = self
            .worker
            .get_or_insert_with(|| PreviewWorker::new(ws, ui.ctx()));
        worker.busy = worker.tx.send((key, source)).is_ok();
        false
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
        return format!("Mix · {}", labels.join(", "));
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
    /// Share the visible-only preview worker and its texture budget with the Styles tab.
    pub(crate) fn file_preview(
        &mut self,
        ui: &egui::Ui,
        area: egui::Rect,
        ws: &Workspace,
        epoch: u64,
        dir: &Path,
        asset: &veecut_engine::project::Asset,
    ) -> bool {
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

    fn part_sources_ui(&mut self, ui: &mut egui::Ui, ws: &Workspace, project: &Project) {
        let parts = &project.style_parts;
        if parts.is_empty() {
            return;
        }
        let fresh = self
            .part_check
            .as_ref()
            .is_some_and(|c| *c.sources == *parts);
        if !fresh && !self.skills_busy {
            self.check_parts(ws, project);
        }
        let states = self
            .part_check
            .as_ref()
            .filter(|c| *c.sources == *parts)
            .and_then(|c| c.result.as_ref());
        let attention =
            states.is_some_and(|s| s.values().any(|s| *s != skills::PartState::Current));
        let mut title = format!("Style sources ({})", parts.len());
        if attention {
            title.push_str(" · Check packs");
        }
        let mut refresh = false;
        let compact = ui.clip_rect().height() < 320.0;
        egui::CollapsingHeader::new(egui::RichText::new(title).color(if attention { WARN } else { crate::theme::TEXT }))
            .id_salt(("applied_parts", compact))
            .default_open(!compact && (parts.len() <= 2 || attention))
            .show(ui, |ui| {
                if let Some(base) = &project.style {
                    ui.small(format!("Base: {}", style_title(&base.name)));
                }
                for part in look::SECTION_NAMES {
                    let Some(source) = parts.get(part) else { continue };
                    ui.horizontal(|ui| {
                        let state = states.and_then(|s| s.get(part));
                        if let Some(state) = state && *state != skills::PartState::Current {
                            ui.colored_label(WARN, egui::RichText::new(state.label()).small());
                        }
                        let text = format!("{}: {}", section_label(part), style_title(source.name()));
                        ui.add(egui::Label::new(&text).truncate()).on_hover_ui(|ui| {
                            ui.strong(text);
                            ui.label(&source.id);
                            if let Some(digest) = &source.digest {
                                ui.label(egui::RichText::new(digest).monospace().small());
                            }
                        });
                    });
                }
                if states.is_some() {
                    refresh = ui.small_button("Check again").on_hover_text("Compare the last applied versions to the installed files. Your timeline stays as it is.").clicked();
                } else {
                    ui.weak("Checking installed packs…");
                }
            });
        if refresh {
            self.check_parts(ws, project);
        }
    }

    pub fn styles_tab(
        &mut self,
        ui: &mut egui::Ui,
        ws: &Workspace,
        shot: StyleShot<'_>,
    ) -> Option<StyleAction> {
        let project = shot.project;
        let has_footage = project.duration() > 0.0;
        let applied = project.style.as_ref().map(|style| style.name.as_str());
        // The top bar already identifies the mix. Keep the first card visible on a small screen.
        if ui.clip_rect().height() >= 320.0 {
            ui.label(style_summary(project).unwrap_or_else(|| "No style yet".into()));
        }
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(!self.skills_busy, egui::Button::new("Save mix…"))
                .on_hover_text("Save selected style parts to use on another edit.")
                .clicked()
            {
                self.open_mix(ws, &shot);
            }
            if ui.button("Manage skills").clicked() {
                self.open_manage_skills();
            }
        });
        self.part_sources_ui(ui, ws, project);
        if self.style_cards.is_empty() {
            if self.skills_busy {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Checking installed styles…");
                });
            } else {
                ui.label("No styles installed yet.");
            }
            if let Some(job) = self.style_catalog_ui(ui, ws) {
                self.skill_job(ws, job);
            }
            return None;
        }

        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.style_query)
                    .hint_text("Search styles")
                    .desired_width((ui.available_width() - 150.0).max(80.0)),
            );
            let label = StyleFilter::CHIPS
                .iter()
                .find(|(value, _)| *value == self.style_filter)
                .map_or("All", |(_, label)| *label);
            egui::ComboBox::from_id_salt("style_filter")
                .selected_text(label)
                .width(140.0)
                .show_ui(ui, |ui| {
                    for (value, label) in StyleFilter::CHIPS {
                        ui.selectable_value(&mut self.style_filter, value, label);
                    }
                });
        });
        let query = self.style_query.trim().to_lowercase();
        let mut matches = Vec::new();
        for skill in &self.my_skills {
            let Some(card) = self.style_cards.get(&skill.name) else {
                continue;
            };
            if ((card.available() || !card.kinds.is_empty())
                && !self.style_filter.includes(&card.kinds, project.kind))
                || !query
                    .split_whitespace()
                    .all(|word| card.search.contains(word))
            {
                continue;
            }
            let is_applied = applied == Some(skill.name.as_str());
            matches.push((skill, card, is_applied));
        }
        matches.sort_unstable_by(
            |(a_skill, a_card, a_applied), (b_skill, b_card, b_applied)| {
                let order = |card: &StyleCard, applied: bool| {
                    (
                        Reverse(applied),
                        Reverse(card.kinds.contains(&project.kind)),
                        Reverse(card.installed),
                    )
                };
                order(a_card, *a_applied)
                    .cmp(&order(b_card, *b_applied))
                    .then_with(|| a_skill.name.cmp(&b_skill.name))
            },
        );
        if matches.is_empty() {
            ui.label("No styles match this search and category.");
            if ui.button("Show all styles").clicked() {
                self.style_query.clear();
                self.style_filter = StyleFilter::All;
            }
        }
        let now = SystemTime::now();
        let mut action = None;
        let stamp = RenderStamp::new(shot.revision, shot.at);
        let ready = !self.skills_busy;
        let previews = &mut self.library_previews;
        for (skill, card, is_applied) in &matches {
            egui::Frame::new()
                .fill(BG_RAISED)
                .stroke(egui::Stroke::new(1.0, LINE))
                .corner_radius(CARD_RADIUS)
                .inner_margin(egui::Margin::same(6))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal_top(|ui| {
                        let can_apply = card.available() && ready;
                        let width = (ui.available_width() - 154.0).clamp(56.0, 112.0);
                        let (area, picture) = ui.allocate_exact_size(
                            egui::vec2(width, 108.0),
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
                                    title: card.title.clone(),
                                    dir: skill.dir.clone(),
                                    revision: shot.revision,
                                    section,
                                },
                            );
                        };
                        if can_apply {
                            if picture.drag_started() {
                                start_drag(ui, None);
                            }
                            picture
                                .on_hover_cursor(egui::CursorIcon::Grab)
                                .on_hover_text("Drag onto the picture to apply this style.");
                        }
                        let displayed = card.pack.as_ref().is_some_and(|pack| {
                            has_footage
                                && previews.image(
                                    ui,
                                    area,
                                    ws,
                                    PreviewKey::Style(&skill.name, Some(stamp)),
                                    |previews| PreviewSource::Live {
                                        project: previews.project(&shot),
                                        dir: shot.dir.to_path_buf(),
                                        skill: skill.dir.clone(),
                                        pack: Arc::clone(pack),
                                        at: shot.at,
                                    },
                                )
                        });
                        if !displayed {
                            paint_palette(ui, area, &card.colors);
                        }
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 4.0;
                            ui.horizontal(|ui| {
                                let badge = if *is_applied {
                                    Some(("Applied", OK))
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
                            ui.add(
                                egui::Label::new(egui::RichText::new(&card.facts).small().weak())
                                    .truncate(),
                            )
                            .on_hover_text(&card.facts);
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
                                            None,
                                        ));
                                    }
                                    let label = if *is_applied { "Reapply" } else { "Apply" };
                                    if ui
                                        .button(label)
                                        .on_hover_text(if card.pack.as_ref().is_some_and(|p| p.parts_only) {
                                            "Use just the saved parts. Undo takes them back together."
                                        } else {
                                            "Use the full style. Undo takes it back."
                                        })
                                        .clicked()
                                    {
                                        action = Some(StyleAction::Apply(
                                            skill.name.clone(),
                                            skill.dir.clone(),
                                        ));
                                    }
                                });
                                if !card.sections.is_empty()
                                    && let Some(pick) = section_menu(ui, &card.sections)
                                {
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
        if let Some(job) = self.style_catalog_ui(ui, ws) {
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
                    self.library_previews.image(
                        ui,
                        area,
                        ws,
                        PreviewKey::Style(&entry.name, None),
                        |_| PreviewSource::Catalog(entry),
                    );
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
        let response = egui::Modal::new(egui::Id::unique("save_style_mix")).show(ctx, |ui| {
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
                let save = ui.add_enabled(can_save, primary("Save mix")).clicked();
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
                    self.style_filter = StyleFilter::All;
                    self.style_query.clone_from(&name);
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
        let response = egui::Modal::new(egui::Id::new("apply_style")).show(ctx, |ui| {
            ui.heading(format!("Apply {}", dialog.title));
            egui::ScrollArea::vertical()
                .max_height(360.0)
                .show(ui, |ui| dialog.edit(ui));
            ui.horizontal(|ui| {
                (
                    ui.add(primary("Apply")).clicked(),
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
                ui.spinner();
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
            s.poll(&ctx);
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
            services.poll(&ctx);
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
        assert!(!StyleFilter::ForThisVideo.includes(&[], VideoKind::Explainer));
        assert!(StyleFilter::AnyVideo.includes(&[], VideoKind::Explainer));
        assert!(StyleFilter::ForThisVideo.includes(&[VideoKind::Explainer], VideoKind::Explainer));
        assert!(StyleFilter::TalkingHead.includes(&[VideoKind::Documentary], VideoKind::Explainer));
        assert_eq!(style_title("veecut-editorial"), "Editorial");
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
            ))
        };
        let base = key("archive", (1, 3), 2.30);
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
