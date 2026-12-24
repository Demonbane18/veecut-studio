//! The small pictures on the cards of the galleries, which move under the pointer. A worker draws
//! them through the same renderer as the edit, only for cards in sight, and keeps what never
//! changes on disk for this build of VeeCut. The textures have a fixed budget.

use std::{
    collections::{HashMap, HashSet, hash_map::DefaultHasher},
    fs,
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, PoisonError, mpsc},
    thread,
    time::{Duration, Instant, SystemTime},
};

use anyhow::{Context, Result};
use eframe::egui;
use image::RgbaImage;
use veecut_engine::{
    config, fsutil, graphics, media,
    project::{
        AssetKind, Canvas, Color, Item, ItemBody, Point, Project, TextPreset, TrackKind,
        TransitionKind, VideoKind,
    },
    render::{Gallery, Sample},
    stickers::{self, Put, Sticker},
};

use crate::{inspector, kit, theme};

/// The width of a card's picture over its height.
pub(crate) const SHAPE: f32 = 1.05;
/// The canvas a card is drawn on, and the pixels it gets: two for each point of a usual card.
const CANVAS: (u32, u32) = (1050, 1000);
const SIZE: (u32, u32) = (200, 190);
/// Bytes of texture at most, apart from what is in sight: about 150 still cards, or 15 moving.
const MOST: usize = 24 << 20;
/// Seconds between two frames, and the frames of a round of text.
const STEP: f64 = Gallery::SECONDS / Gallery::FRAMES as f64;
const TEXT_FRAMES: usize = 18;
/// Frames in a row of a texture. One long strip is more than some graphics chips take.
const ACROSS: usize = 6;

/// What a card shows.
#[derive(Clone)]
pub(crate) enum Subject {
    /// An effect, a transition or a filter.
    Sample(Sample),
    /// A text with everything about it, as large as the card allows.
    Text(Box<Item>),
    Sticker(&'static Sticker),
    /// A picture of the person's own.
    Picture(PathBuf),
}

impl Subject {
    fn key(&self) -> String {
        match self {
            Self::Sample(sample) => format!("{sample:?}"),
            Self::Text(item) => format!("{:?} {:?}", item.body, item.effects),
            Self::Sticker(sticker) => format!("sticker {}", sticker.id()),
            Self::Picture(path) => format!("{} {:?}", path.display(), changed(path)),
        }
    }

    /// Whether its picture is worth a file: a still one is read as fast from where it is.
    fn is_kept(&self) -> bool {
        match self {
            Self::Sample(_) | Self::Text(_) => true,
            Self::Sticker(sticker) => sticker.picture().is_none(),
            Self::Picture(_) => false,
        }
    }
}

fn changed(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).ok()?.modified().ok()
}

/// A moment of a clip, to show an effect or a transition on instead of the drawn picture.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Footage {
    path: PathBuf,
    still: bool,
    /// Milliseconds.
    at: i64,
    /// The subject across and down the picture, in thousandths.
    focus: (u16, u16),
}

impl Footage {
    /// What the main track shows around `at`. One moment for each clip, so that cards do not
    /// change under the pointer while the edit plays.
    pub fn at(project: &Project, dir: &Path, at: f64) -> Option<Self> {
        let main = &project.main().items;
        let item = (project.main_at(at).map(|(_, item)| item)).or_else(|| main.last())?;
        let clip = item.clip()?;
        let asset = project.asset(&clip.asset)?;
        let still = asset.kind == AssetKind::Image;
        let moment = clip.src_in + item.duration.min(2.0) * 0.5 * clip.speed;
        Some(Self {
            path: project.asset_path(dir, asset),
            still,
            at: if still { 0 } else { (moment * 1000.0) as i64 },
            focus: inspector::subject(project, clip, moment).map_or((500, 500), |at| {
                ((at.x * 1000.0) as u16, (at.y * 1000.0) as u16)
            }),
        })
    }

    /// The picture around its subject, in the shape of a card.
    fn read(&self) -> Result<RgbaImage> {
        let whole = if self.still {
            open(&self.path)?
        } else {
            media::frame_rgba(&self.path, self.at as f64 / 1000.0, 360)?
        };
        let (width, height) = whole.dimensions();
        let wide = ((height as f32 * SHAPE) as u32).clamp(1, width);
        let tall = ((width as f32 / SHAPE) as u32).clamp(1, height);
        let from = |at: u16, side: u32, part: u32| {
            (u32::from(at) * side / 1000).clamp(part / 2, side - part.div_ceil(2)) - part / 2
        };
        let x = from(self.focus.0, width, wide);
        let y = from(self.focus.1, height, tall);
        Ok(image::imageops::crop_imm(&whole, x, y, wide, tall).to_image())
    }
}

fn open(path: &Path) -> Result<RgbaImage> {
    let file = image::ImageReader::open(path)?.with_guessed_format()?;
    Ok(file.decode()?.thumbnail(256, 256).into_rgba8())
}

/// The frames of a card in one texture, `ACROSS` in a row.
struct Strip {
    texture: egui::TextureHandle,
    frames: usize,
    /// The frame that says most by itself.
    rest: usize,
    /// The last pass that drew it.
    used: u64,
}

impl Strip {
    fn bytes(&self) -> usize {
        let [width, height] = self.texture.size();
        width * height * 4
    }
}

struct Job {
    key: u64,
    subject: Subject,
    /// All its frames, on the person's own footage if there is any. A still card shows one.
    moving: Option<Option<Footage>>,
}

/// What the worker still has to do, newest wish of the window. Cards that left the sight are not
/// on it any more.
#[derive(Default)]
struct Todo {
    jobs: Vec<Job>,
    /// The one being drawn.
    busy: Option<u64>,
    over: bool,
}

type Shared = Arc<(Mutex<Todo>, Condvar)>;
type Drawn = (u64, Option<(egui::ColorImage, usize, usize)>);

#[derive(Default)]
pub(crate) struct Previews {
    worker: Option<(Shared, mpsc::Receiver<Drawn>)>,
    ready: HashMap<u64, Strip>,
    /// Cannot be drawn: a picture that is gone, footage nobody can read.
    failed: HashSet<u64>,
    wanted: Vec<Job>,
    /// The moving card under the pointer, since when.
    hovered: Option<(u64, Instant)>,
    pass: u64,
}

impl Drop for Previews {
    fn drop(&mut self) {
        if let Some((shared, _)) = &self.worker {
            lock(shared).over = true;
            shared.1.notify_all();
        }
    }
}

fn lock(shared: &Shared) -> std::sync::MutexGuard<'_, Todo> {
    shared.0.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Previews {
    /// Takes in what was drawn and asks for what the last frame missed. Call it before drawing.
    pub fn poll(&mut self, ctx: &egui::Context) {
        self.pass += 1;
        if let Some((_, drawn)) = &self.worker {
            while let Ok((key, picture)) = drawn.try_recv() {
                let Some((image, frames, rest)) = picture else {
                    self.failed.insert(key);
                    continue;
                };
                let strip = Strip {
                    texture: ctx.load_texture("card", image, egui::TextureOptions::LINEAR),
                    frames,
                    rest,
                    used: self.pass,
                };
                self.ready.insert(key, strip);
            }
        }
        self.trim();
        let mut wanted = std::mem::take(&mut self.wanted);
        wanted.retain(|job| !self.ready.contains_key(&job.key) && !self.failed.contains(&job.key));
        if wanted.is_empty() && self.worker.is_none() {
            return;
        }
        let (shared, _) = self.worker.get_or_insert_with(start);
        let mut todo = lock(shared);
        wanted.retain(|job| todo.busy != Some(job.key));
        todo.jobs = wanted;
        shared.1.notify_one();
    }

    /// Lets go of the pictures nobody has seen for longest while there are too many.
    fn trim(&mut self) {
        let mut bytes: usize = self.ready.values().map(Strip::bytes).sum();
        while bytes > MOST {
            let unseen = self.ready.iter().filter(|(_, s)| s.used + 2 < self.pass);
            let Some((&key, strip)) = unseen.min_by_key(|(_, strip)| strip.used) else {
                return;
            };
            bytes -= strip.bytes();
            self.ready.remove(&key);
        }
    }

    /// Everything the last frame showed had its picture.
    pub fn idle(&self) -> bool {
        self.wanted.is_empty()
    }

    fn strip(&mut self, subject: &Subject, moving: Option<Option<&Footage>>) -> Option<u64> {
        let mut hash = DefaultHasher::new();
        (subject.key(), moving).hash(&mut hash);
        let key = hash.finish();
        if let Some(strip) = self.ready.get_mut(&key) {
            strip.used = self.pass;
            return Some(key);
        }
        if !self.failed.contains(&key) && !self.wanted.iter().any(|job| job.key == key) {
            self.wanted.push(Job {
                key,
                subject: subject.clone(),
                moving: moving.map(|own| own.cloned()),
            });
        }
        None
    }

    /// Fills the picture of a card. Under the pointer it moves, on `own` footage where that shows
    /// more than the drawn picture does. With Reduce motion it only changes to that footage.
    pub fn paint(
        &mut self,
        ui: &egui::Ui,
        rect: egui::Rect,
        subject: &Subject,
        own: Option<&Footage>,
    ) {
        let still = self.strip(subject, None);
        let reduced = theme::still(ui.ctx());
        let hovered = ui.rect_contains_pointer(rect);
        match subject {
            Subject::Sample(_) | Subject::Text(_) if hovered => {
                let own = own.filter(|_| matches!(subject, Subject::Sample(_)));
                // Its own small loop stands in until the footage is read, and where it cannot be.
                let moving = (own.and_then(|own| self.strip(subject, Some(Some(own)))))
                    .or_else(|| self.strip(subject, Some(None)));
                if let Some(key) = moving {
                    let since = match self.hovered {
                        Some((before, since)) if before == key => since,
                        _ => Instant::now(),
                    };
                    self.hovered = Some((key, since));
                    let strip = &self.ready[&key];
                    if reduced {
                        paint(ui, rect, strip, strip.rest);
                        return;
                    }
                    let frame = (since.elapsed().as_secs_f64() / STEP) as usize % strip.frames;
                    ui.ctx()
                        .request_repaint_after(Duration::from_secs_f64(STEP));
                    paint(ui, rect, strip, frame);
                    return;
                }
            }
            Subject::Sticker(_) | Subject::Picture(_) => {
                let room = rect.shrink(rect.height() * 0.12);
                if let Some(strip) = still.and_then(|key| self.ready.get(&key)) {
                    let size = strip.texture.size_vec2();
                    let fit = (room.width() / size.x).min(room.height() / size.y);
                    let swell = if hovered && !reduced {
                        ui.ctx().request_repaint();
                        1.0 + 0.07 * (ui.input(|input| input.time) * 5.0).sin() as f32
                    } else {
                        1.0
                    };
                    let place = egui::Rect::from_center_size(room.center(), size * fit * swell);
                    let whole = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
                    let texture = strip.texture.id();
                    ui.painter().image(texture, place, whole, theme::IMAGE_TINT);
                }
                return;
            }
            _ => {}
        }
        if let Some(strip) = still.and_then(|key| self.ready.get(&key)) {
            paint(ui, rect, strip, 0);
        }
    }

    /// Draws a dragged card over everything, at `rect`.
    pub fn carried(&mut self, ui: &mut egui::Ui, rect: egui::Rect, subject: &Subject) {
        let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("carried card"));
        let above = egui::UiBuilder::new().layer_id(layer).max_rect(rect);
        ui.scope_builder(above, |ui| {
            ui.set_clip_rect(ui.ctx().content_rect());
            ui.set_opacity(0.9);
            if !matches!(subject, Subject::Sticker(_) | Subject::Picture(_)) {
                let painter = ui.painter();
                painter.rect_filled(rect, theme::CARD_RADIUS, theme::BG_RAISED);
            }
            self.paint(ui, rect, subject, None);
        });
    }
}

/// Fills `rect` with one frame, cut to its shape, with the corners of a card.
fn paint(ui: &egui::Ui, rect: egui::Rect, strip: &Strip, frame: usize) {
    let across = strip.frames.min(ACROSS);
    let grid = egui::vec2(across as f32, strip.frames.div_ceil(across) as f32);
    let size = strip.texture.size_vec2() / grid;
    let scale = (rect.width() / size.x).max(rect.height() / size.y);
    let seen = rect.size() / (size * scale);
    // Half a pixel in from the edge nothing of the frame beside it mixes in.
    let part = egui::Rect::from_center_size(egui::pos2(0.5, 0.5), seen).intersect(
        egui::Rect::from_min_max(
            (egui::vec2(0.5, 0.5) / size).to_pos2(),
            (egui::Vec2::splat(1.0) - egui::vec2(0.5, 0.5) / size).to_pos2(),
        ),
    );
    let corner = egui::vec2((frame % across) as f32, (frame / across) as f32);
    let place = |at: egui::Pos2| ((corner + at.to_vec2()) / grid).to_pos2();
    let part = egui::Rect::from_min_max(place(part.min), place(part.max));
    let shape = egui::epaint::RectShape::filled(rect, theme::CARD_RADIUS, theme::IMAGE_TINT);
    ui.painter()
        .add(shape.with_texture(strip.texture.id(), part));
}

fn start() -> (Shared, mpsc::Receiver<Drawn>) {
    let shared = Shared::default();
    let (done, drawn) = mpsc::channel();
    let todo = Arc::clone(&shared);
    thread::spawn(move || {
        let mut artist = Artist::new(cache());
        loop {
            let job = {
                let mut todo_now = lock(&todo);
                todo_now.busy = None;
                while todo_now.jobs.is_empty() && !todo_now.over {
                    let waited = todo.1.wait(todo_now);
                    todo_now = waited.unwrap_or_else(PoisonError::into_inner);
                }
                if todo_now.over {
                    return;
                }
                let job = todo_now.jobs.remove(0);
                todo_now.busy = Some(job.key);
                job
            };
            // A card without its picture still has its name.
            let picture = artist.draw(&job).ok().filter(|frames| !frames.is_empty());
            let picture = picture.map(|frames| {
                let rest = rest(&job.subject, &frames);
                let all = sheet(&frames, ACROSS);
                let size = [all.width() as usize, all.height() as usize];
                let image = egui::ColorImage::from_rgba_unmultiplied(size, all.as_raw());
                (image, frames.len(), rest)
            });
            if done.send((job.key, picture)).is_err() {
                return;
            }
            crate::wake();
        }
    });
    (shared, drawn)
}

/// The folder of this build's cards. Another build may draw them differently, so what it left is
/// removed.
fn cache() -> PathBuf {
    let built = std::env::current_exe().ok().and_then(|exe| changed(&exe));
    let built = built.and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok());
    let mine = format!(
        "{}-{}",
        env!("CARGO_PKG_VERSION"),
        built.map_or(0, |time| time.as_secs())
    );
    let all = config::home().join("cache/cards");
    for old in fs::read_dir(&all).into_iter().flatten().flatten() {
        if old.file_name() != mine.as_str() {
            let _ = fs::remove_dir_all(old.path());
        }
    }
    all.join(mine)
}

/// All frames in one picture, `across` in a row.
fn sheet(frames: &[RgbaImage], across: usize) -> RgbaImage {
    let (width, height) = frames[0].dimensions();
    let across = across.min(frames.len());
    let rows = frames.len().div_ceil(across) as u32;
    let mut all = RgbaImage::new(width * across as u32, height * rows);
    for (i, frame) in frames.iter().enumerate() {
        let x = i64::from(width) * (i % across) as i64;
        let y = i64::from(height) * (i / across) as i64;
        image::imageops::replace(&mut all, frame, x, y);
    }
    all
}

/// Draws cards on the worker. Fonts and the last footage stay loaded between them.
struct Artist {
    cache: PathBuf,
    plain: Option<Gallery>,
    own: Option<(Footage, Gallery)>,
}

impl Artist {
    fn new(cache: PathBuf) -> Self {
        Self {
            cache,
            plain: None,
            own: None,
        }
    }

    fn draw(&mut self, job: &Job) -> Result<Vec<RgbaImage>> {
        if let (Some(Some(own)), Subject::Sample(sample)) = (&job.moving, &job.subject) {
            if self.own.as_ref().is_none_or(|(of, _)| of != own) {
                let gallery = Gallery::new(CANVAS, Some(&own.read()?))?;
                self.own = Some((own.clone(), gallery));
            }
            return self.own.as_mut().expect("just made").1.render(sample);
        }
        let mut frames = if job.subject.is_kept() {
            self.kept(&job.subject)?
        } else {
            match &job.subject {
                Subject::Sticker(sticker) => {
                    let picture = sticker.picture().context("a drawn sticker is kept")?;
                    let picture = image::load_from_memory(picture)?;
                    vec![picture.thumbnail(160, 160).into_rgba8()]
                }
                Subject::Picture(path) => vec![open(path)?],
                Subject::Sample(_) | Subject::Text(_) => unreachable!("these are kept"),
            }
        };
        if job.moving.is_none() && frames.len() > 1 {
            let rest = rest(&job.subject, &frames);
            frames = vec![frames.swap_remove(rest)];
            if let Subject::Sample(Sample::Transition(
                TransitionKind::FadeWhite | TransitionKind::Flash,
            )) = job.subject
            {
                // Its frames are all picture or all white, and neither says what it does.
                for byte in frames[0].iter_mut() {
                    *byte = byte.midpoint(255);
                }
            }
        }
        Ok(frames)
    }

    /// The frames from the file they were kept in, or drawn and kept.
    fn kept(&mut self, subject: &Subject) -> Result<Vec<RgbaImage>> {
        let mut hash = DefaultHasher::new();
        subject.key().hash(&mut hash);
        let file = self.cache.join(format!("{:016x}.png", hash.finish()));
        let count = match subject {
            Subject::Sample(_) => Gallery::FRAMES,
            Subject::Text(_) => TEXT_FRAMES,
            _ => 1,
        };
        if let Ok(all) = image::open(&file)
            && all.height() as usize >= count
        {
            let all = all.into_rgba8();
            let height = all.height() / count as u32;
            let frame = |i| {
                let from = i as u32 * height;
                image::imageops::crop_imm(&all, 0, from, all.width(), height).to_image()
            };
            return Ok((0..count).map(frame).collect());
        }
        let gallery = match &mut self.plain {
            Some(gallery) => gallery,
            none => none.insert(Gallery::new(CANVAS, None)?),
        };
        let frames = match subject {
            Subject::Sample(sample) => gallery.render(sample)?,
            Subject::Text(item) => text(gallery, item)?,
            Subject::Sticker(sticker) => vec![drawn(gallery, sticker)?],
            Subject::Picture(_) => unreachable!("not kept"),
        };
        // Without room on the disk the cards are only slower the next time.
        let _ = keep(&file, &frames);
        Ok(frames)
    }
}

fn keep(file: &Path, frames: &[RgbaImage]) -> Result<()> {
    let mut bytes = std::io::Cursor::new(Vec::new());
    sheet(frames, 1).write_to(&mut bytes, image::ImageFormat::Png)?;
    fs::create_dir_all(file.parent().context("the cache has a folder")?)?;
    fsutil::write_atomic(file, bytes.get_ref())
}

/// The frame to show while a card does not move.
fn rest(subject: &Subject, frames: &[RgbaImage]) -> usize {
    match subject {
        _ if frames.len() == 1 => 0,
        Subject::Sample(Sample::Transition(_)) => between(frames),
        Subject::Sample(_) => Gallery::STILL,
        _ => fullest(frames),
    }
}

/// How much two frames differ, large differences counting most.
fn apart(a: &RgbaImage, b: &RgbaImage) -> u64 {
    let bytes = a.as_raw().iter().zip(b.as_raw());
    bytes.map(|(a, b)| u64::from(a.abs_diff(*b)).pow(2)).sum()
}

/// The frame of a transition that is least like either of its two pictures, which are whole at the
/// start and in the middle of the round, and still shows something: not the white of a flash.
fn between(frames: &[RgbaImage]) -> usize {
    let half = frames.len() / 2;
    let plain = |frame: &RgbaImage| {
        let middle = *frame.get_pixel(frame.width() / 2, frame.height() / 2);
        RgbaImage::from_pixel(frame.width(), frame.height(), middle)
    };
    let own = |i: &usize| {
        let frame = &frames[*i];
        let other = apart(frame, &frames[0]).min(apart(frame, &frames[half]));
        other.min(apart(frame, &plain(frame)))
    };
    (0..half).max_by_key(own).unwrap_or(0)
}

/// The frame with the most on it: the one after the entrance, and not in the dark half of a blink.
fn fullest(frames: &[RgbaImage]) -> usize {
    let ink = |frame: &RgbaImage| {
        let ground = *frame.get_pixel(0, 0);
        apart(
            frame,
            &RgbaImage::from_pixel(frame.width(), frame.height(), ground),
        )
    };
    let ink: Vec<u64> = frames.iter().map(ink).collect();
    let most = ink.iter().copied().max().unwrap_or(0);
    // Of those that have nearly all of it the middle one, which is far from both ends.
    let full = |i: &usize| ink[*i] * 100 >= most * 97;
    let full: Vec<usize> = (0..frames.len()).filter(full).collect();
    full[full.len() / 2]
}

/// An empty project the shape of a card, on the colour of one.
fn card() -> Project {
    let mut project = Project::new(
        "Card",
        VideoKind::default(),
        Canvas::new(CANVAS.0, CANVAS.1),
    );
    let [red, green, blue, _] = theme::BG_RAISED.to_array();
    project.canvas.background = Color::rgb(red, green, blue);
    project
}

fn text(gallery: &mut Gallery, item: &Item) -> Result<Vec<RgbaImage>> {
    let mut project = card();
    let mut item = item.clone();
    (item.start, item.duration) = (0.0, TEXT_FRAMES as f64 * STEP);
    let ItemBody::Text(text) = &mut item.body else {
        anyhow::bail!("only text is drawn as text");
    };
    // What has a place or a size of its own is shown close up instead.
    let own = matches!(
        text.preset,
        TextPreset::Meter | TextPreset::Callout | TextPreset::BlackCard
    );
    if !own {
        text.position = Some(Point::CENTER);
        let word = text
            .text
            .split_whitespace()
            .map(|word| word.chars().count());
        let widest = 1.5 / word.max().unwrap_or(1).max(1) as f32;
        let fits = |size: f32| {
            let mut trial = text.clone();
            trial.style.size = Some(size);
            let frame = graphics::text_frame(&trial, &project.canvas);
            frame.is_none_or(|frame| frame.w <= 0.86 && frame.h <= 0.74)
        };
        let size = |step| widest.min(0.34) * 0.88_f32.powi(step);
        let fitting = (0..13).map(size).find(|size| fits(*size));
        text.style.size = Some(fitting.unwrap_or(size(13)));
    }
    let track = project
        .track_of_kind(TrackKind::Text)
        .context("no text track")?;
    project.tracks[track].items.push(item);
    let times: Vec<f64> = (0..TEXT_FRAMES).map(|i| i as f64 * STEP).collect();
    if !own {
        return gallery.frames(&project, Path::new(""), &times, SIZE);
    }
    let large = (CANVAS.0 / 2, CANVAS.1 / 2);
    let frames = gallery.frames(&project, Path::new(""), &times, large)?;
    let full = &frames[fullest(&frames)];
    let near = |frame: &RgbaImage| {
        let part = close_up(frame, full);
        let smooth = image::imageops::FilterType::Triangle;
        image::imageops::resize(&part, SIZE.0, SIZE.1, smooth)
    };
    Ok(frames.iter().map(near).collect())
}

/// A sticker made of shapes and text, close up.
fn drawn(gallery: &mut Gallery, sticker: &'static Sticker) -> Result<RgbaImage> {
    let mut project = card();
    let put = Put {
        center: Some(Point::CENTER),
        ..Put::at(0.0)
    };
    // It has no files, so no folder is needed.
    stickers::add(&mut project, Path::new(""), sticker, &put)?;
    let (w, h) = (CANVAS.0 / 2, CANVAS.1 / 2);
    let mut frames = gallery.frames(&project, Path::new(""), &[1.5], (w, h))?;
    let frame = frames.remove(0);
    let part = close_up(&frame, &frame);
    let smooth = image::imageops::FilterType::Triangle;
    let mut part = image::imageops::resize(&part, SIZE.0, SIZE.1, smooth);
    // The card's own colour shows where nothing is drawn, also when the pointer lights it.
    let ground = *frame.get_pixel(0, 0);
    for pixel in part.pixels_mut().filter(|pixel| **pixel == ground) {
        pixel.0[3] = 0;
    }
    Ok(part)
}

/// The part of `frame` that `on` has something on, with some room around it, in the shape of a card.
fn close_up(frame: &RgbaImage, on: &RgbaImage) -> RgbaImage {
    let ground = *on.get_pixel(0, 0);
    let (mut min, mut max) = (on.dimensions(), (0, 0));
    for (x, y, _) in on.enumerate_pixels().filter(|(.., p)| **p != ground) {
        min = (min.0.min(x), min.1.min(y));
        max = (max.0.max(x + 1), max.1.max(y + 1));
    }
    if min.0 >= max.0 {
        return frame.clone();
    }
    let wide = (max.0 - min.0) as f32 * 1.12;
    let tall = ((max.1 - min.1) as f32 * 1.12).max(wide / SHAPE).max(8.0);
    let mut part = RgbaImage::from_pixel((tall * SHAPE) as u32, tall as u32, ground);
    let corner = |min: u32, max: u32, side: u32| i64::from(side / 2) - i64::from((min + max) / 2);
    let x = corner(min.0, max.0, part.width());
    let y = corner(min.1, max.1, part.height());
    image::imageops::replace(&mut part, frame, x, y);
    part
}

/// Shows the cards of `count` things, three across in a usual panel.
pub(crate) fn grid(ui: &mut egui::Ui, count: usize, card: impl FnMut(&mut egui::Ui, usize)) {
    kit::card_grid(ui, count, SHAPE, None, card);
}

#[cfg(test)]
mod tests {
    use super::*;
    use veecut_engine::project::Fx;

    fn job(subject: Subject, moving: Option<Option<Footage>>) -> Job {
        Job {
            key: 0,
            subject,
            moving,
        }
    }

    #[test]
    fn a_card_is_drawn_once_and_then_read_from_the_disk() {
        let home = tempfile::tempdir().unwrap();
        let cache = home.path().join("cards");
        let arrow = stickers::find("arrow_up").unwrap();
        for (subject, count) in [
            (Subject::Sample(Sample::Effect(Fx::Vhs)), Gallery::FRAMES),
            (Subject::Sticker(arrow), 1),
        ] {
            let moving = job(subject.clone(), Some(None));
            let first = Artist::new(cache.clone()).draw(&moving).unwrap();
            assert_eq!(first.len(), count);
            let mut again = Artist::new(cache.clone());
            assert!(again.draw(&moving).unwrap() == first);
            assert!(again.plain.is_none(), "drew it again");
            assert_eq!(again.draw(&job(subject, None)).unwrap().len(), 1);
        }
        // A file that was cut off is drawn anew instead of shown.
        for file in fs::read_dir(&cache).unwrap() {
            fs::write(file.unwrap().path(), b"half").unwrap();
        }
        let moving = job(Subject::Sample(Sample::Effect(Fx::Vhs)), Some(None));
        let frames = Artist::new(cache).draw(&moving).unwrap();
        assert_eq!(frames.len(), Gallery::FRAMES);
    }

    #[test]
    fn own_footage_is_read_once_for_all_cards_and_never_kept() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("me.png");
        RgbaImage::from_pixel(64, 64, image::Rgba([10, 200, 30, 255]))
            .save(&path)
            .unwrap();
        let own = Footage {
            path: path.clone(),
            still: true,
            at: 0,
            focus: (500, 500),
        };
        let cache = home.path().join("cards");
        let mut artist = Artist::new(cache.clone());
        let slide = Subject::Sample(Sample::Transition(TransitionKind::SlideLeft));
        let frames = artist.draw(&job(slide, Some(Some(own.clone())))).unwrap();
        assert_eq!(frames[0].get_pixel(80, 70).0, [10, 200, 30, 255]);
        fs::remove_file(path).unwrap();
        let blur = Subject::Sample(Sample::Effect(Fx::Blur));
        artist.draw(&job(blur, Some(Some(own)))).unwrap();
        assert!(!cache.exists());
    }

    #[test]
    fn scrolling_through_everything_keeps_the_memory_flat() {
        let ctx = egui::Context::default();
        let mut previews = Previews::default();
        let output = ctx.run_ui(Default::default(), |ui| {
            for key in 0..400_u64 {
                previews.pass += 1;
                let image = egui::ColorImage::filled([200, 190 * 6], egui::Color32::RED);
                let strip = Strip {
                    texture: ui.ctx().load_texture("card", image, Default::default()),
                    frames: 6,
                    rest: 0,
                    used: previews.pass,
                };
                previews.ready.insert(key, strip);
                previews.trim();
                let bytes: usize = previews.ready.values().map(Strip::bytes).sum();
                assert!(bytes <= MOST + 3 * 200 * 190 * 6 * 4, "{bytes} after {key}");
                assert!(previews.ready.contains_key(&key), "in sight");
            }
        });
        output.drop_without_applying_deltas();
        assert!(!previews.ready.contains_key(&0));
    }
}
