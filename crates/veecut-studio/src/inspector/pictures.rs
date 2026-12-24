//! The small pictures on the inspector's cards. A thread of its own draws each one once, through
//! the same renderer as the edit, and they stay while Studio is open.
use super::*;
use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher as _},
    sync::mpsc,
    thread,
    time::Duration,
};

use image::RgbaImage;
use veecut_engine::{
    media,
    render::{Gallery, Sample},
};

/// More than all cards of a few clips; past it the pictures start over.
const MOST: usize = 400;

type Draw = Box<dyn FnOnce(&mut Tools) -> anyhow::Result<Vec<RgbaImage>> + Send>;

/// What the thread keeps between pictures: fonts and the last frame of the footage.
#[derive(Default)]
struct Tools {
    graphics: Option<Graphics>,
    gallery: Option<(Option<Footage>, Gallery)>,
    frame: Option<(Footage, RgbaImage)>,
}

/// A frame of a file, by its millisecond, and the part of it the cards show.
#[derive(Clone, Debug, PartialEq, Hash)]
pub(super) struct Footage {
    path: PathBuf,
    still: bool,
    at: i64,
    /// Left, top, width and height in thousandths of the file.
    part: [u16; 4],
}

impl Footage {
    /// What `clip` shows in the middle of its first two seconds, in the shape of a card around the
    /// person in it. One moment for the whole clip, so that the cards do not change under the
    /// pointer while the playhead moves.
    pub fn of(scene: &Scene, item: &Item, clip: &Clip) -> Option<Self> {
        let asset = scene.project.asset(&clip.asset)?;
        let still = match asset.kind {
            AssetKind::Image => true,
            AssetKind::Video => false,
            AssetKind::Audio | AssetKind::Lut => return None,
        };
        let at = clip.src_in + item.duration.min(2.0) * 0.5 * clip.speed;
        let kind = scene
            .find(&item.id)
            .map_or(TrackKind::Main, |found| found.0);
        let seen = crop::window(scene.project, kind, clip);
        // Nobody was looked for: the head of somebody who stands is over the middle.
        let head = Point::new(crop::center(seen).x, seen.y + seen.h * 0.38);
        let middle = crop::subject(scene.project, clip, at).unwrap_or(head);
        let part = card_part(seen, middle, asset);
        Some(Self {
            path: scene.project.asset_path(scene.dir, asset),
            still,
            at: if still { 0 } else { (at * 1000.0) as i64 },
            part: part.map(|side| (side * 1000.0).round() as u16),
        })
    }

    /// The same frame from edge to edge.
    pub fn whole(self) -> Self {
        Self {
            part: [0, 0, 1000, 1000],
            ..self
        }
    }

    fn read(&self) -> anyhow::Result<RgbaImage> {
        let whole = if self.still {
            let file = image::ImageReader::open(&self.path)?.with_guessed_format()?;
            file.decode()?.thumbnail(480, 480).to_rgba8()
        } else {
            media::frame_rgba(&self.path, self.at as f64 / 1000.0, 480)?
        };
        let (w, h) = whole.dimensions();
        let part = |of: u16, side: u32| u32::from(of) * side / 1000;
        let [x, y, wide, tall] = self.part;
        let (wide, tall) = (part(wide, w).max(2), part(tall, h).max(2));
        let cut = image::imageops::crop_imm(&whole, part(x, w), part(y, h), wide, tall);
        Ok(cut.to_image())
    }
}

/// The largest part of `room` in the shape of a card with `head` in it, and what is
/// under it: left, top, width and height.
fn card_part(room: Rect, head: Point, asset: &Asset) -> [f32; 4] {
    let shape = kit::TILE * asset.height.max(1) as f32 / asset.width.max(1) as f32;
    let w = (room.h * shape).min(room.w);
    let h = (w / shape).min(room.h);
    let within = |at: f32, from: f32, room: f32, side: f32| {
        (at - side / 2.0).clamp(from, from + (room - side).max(0.0))
    };
    let x = within(head.x, room.x, room.w, w);
    let y = within(head.y + h * 0.12, room.y, room.h, h);
    [x, y, w, h]
}

impl Tools {
    fn footage(&mut self, of: &Footage) -> anyhow::Result<&RgbaImage> {
        if self.frame.as_ref().is_none_or(|(known, _)| known != of) {
            self.frame = Some((of.clone(), of.read()?));
        }
        Ok(&self.frame.as_ref().expect("just read").1)
    }

    fn card(&mut self, sample: &Sample, own: Option<Footage>) -> anyhow::Result<Vec<RgbaImage>> {
        // The shape of the card, so that nothing of a move is cut off.
        const HEIGHT: u32 = 1000;
        let canvas = ((kit::TILE * HEIGHT as f32) as u32, HEIGHT);
        if !self.gallery.as_ref().is_some_and(|(of, _)| *of == own) {
            let frame = match &own {
                Some(of) => Some(self.footage(of)?.clone()),
                None => None,
            };
            let gallery = Gallery::new(canvas, frame.as_ref())?;
            self.gallery = Some((own, gallery));
        }
        self.gallery.as_mut().expect("just made").1.render(sample)
    }
}

/// The frames of a card, one below the other. One frame does not move.
#[derive(Clone)]
pub(super) struct Strip {
    texture: egui::TextureHandle,
    frames: usize,
    /// The frame that shows what the card is about while it does not move.
    rest: usize,
}

impl Strip {
    /// Fills `rect`, cut to its shape, with the corners of a card. It moves under the pointer.
    pub fn paint(&self, ui: &Ui, rect: egui::Rect, moving: bool) {
        let frame = if self.frames == 1 {
            0
        } else if moving && !theme::still(ui.ctx()) {
            let step = Gallery::SECONDS / Gallery::FRAMES as f64;
            ui.ctx()
                .request_repaint_after(Duration::from_secs_f64(step));
            (ui.input(|input| input.time) / step) as usize % self.frames
        } else {
            self.rest.min(self.frames - 1)
        };
        let size = self.texture.size_vec2();
        let size = egui::vec2(size.x, size.y / self.frames as f32);
        let scale = (rect.width() / size.x).max(rect.height() / size.y);
        let seen = rect.size() / (size * scale);
        self.part(
            ui,
            rect,
            frame,
            egui::Rect::from_center_size(egui::pos2(0.5, 0.5), seen),
        );
    }

    /// Fills `rect` with `part` of the picture, in fractions of it.
    pub fn view(&self, ui: &Ui, rect: egui::Rect, part: egui::Rect) {
        self.part(ui, rect, 0, part);
    }

    pub fn size(&self) -> egui::Vec2 {
        let size = self.texture.size_vec2();
        egui::vec2(size.x, size.y / self.frames as f32)
    }

    fn part(&self, ui: &Ui, rect: egui::Rect, frame: usize, part: egui::Rect) {
        let row = |y: f32| (frame as f32 + y) / self.frames as f32;
        let uv = egui::Rect {
            min: egui::pos2(part.min.x, row(part.min.y)),
            max: egui::pos2(part.max.x, row(part.max.y)),
        };
        let shape = egui::epaint::RectShape::filled(rect, 8, theme::IMAGE_TINT);
        ui.painter().add(shape.with_texture(self.texture.id(), uv));
    }
}

type Drawn = (u64, Option<Vec<RgbaImage>>);
/// Where to ask the thread for a picture, and where they come out.
type Thread = (mpsc::Sender<(u64, Draw)>, mpsc::Receiver<Drawn>);

#[derive(Default)]
pub(super) struct Pictures {
    thread: Option<Thread>,
    /// None while it is being drawn, and for one that cannot be.
    known: HashMap<u64, Option<Strip>>,
    waiting: usize,
}

impl Pictures {
    /// Takes in what was drawn since the last frame.
    pub fn poll(&mut self, ctx: &egui::Context) {
        let Some((_, drawn)) = &self.thread else {
            return;
        };
        while let Ok((key, frames)) = drawn.try_recv() {
            self.waiting -= 1;
            let Some(frames) = frames.filter(|frames| !frames.is_empty()) else {
                continue;
            };
            let (w, h) = frames[0].dimensions();
            let mut pixels = Vec::with_capacity((w * h) as usize * 4 * frames.len());
            for frame in &frames {
                pixels.extend_from_slice(frame);
            }
            let size = [w as usize, h as usize * frames.len()];
            let image = egui::ColorImage::from_rgba_unmultiplied(size, &pixels);
            let texture = ctx.load_texture("card", image, egui::TextureOptions::LINEAR);
            let strip = Strip {
                texture,
                frames: frames.len(),
                rest: Gallery::STILL,
            };
            self.known.insert(key, Some(strip));
        }
    }

    /// Nothing is still being drawn, for a picture of the window.
    pub fn idle(&self) -> bool {
        self.waiting == 0
    }

    fn get(&mut self, key: u64, draw: impl FnOnce() -> Draw) -> Option<Strip> {
        if let Some(known) = self.known.get(&key) {
            return known.clone();
        }
        if self.known.len() >= MOST {
            self.known.clear();
        }
        let (jobs, _) = self.thread.get_or_insert_with(|| {
            let (jobs, todo) = mpsc::channel::<(u64, Draw)>();
            let (done, drawn) = mpsc::channel();
            thread::spawn(move || {
                let mut tools = Tools::default();
                while let Ok((key, draw)) = todo.recv() {
                    // A card without its picture still has its name.
                    if done.send((key, draw(&mut tools).ok())).is_err() {
                        break;
                    }
                    crate::wake();
                }
            });
            (jobs, drawn)
        });
        if jobs.send((key, draw())).is_ok() {
            self.waiting += 1;
        }
        self.known.insert(key, None);
        None
    }

    /// The moving card of the engine's gallery for `sample`, on the person's own footage if any.
    pub fn sample(&mut self, sample: Sample, own: Option<Footage>) -> Option<Strip> {
        // Something on its way in, or in the middle of its loop, tells one move from another.
        let rest = match sample {
            Sample::Clip(_) | Sample::Text(_) => 1,
            Sample::ClipLoop(_) | Sample::TextLoop(_) => 3,
            _ => Gallery::STILL,
        };
        let key = key(("sample", format!("{sample:?}"), &own));
        let strip = self.get(key, || Box::new(move |tools| tools.card(&sample, own)))?;
        Some(Strip { rest, ..strip })
    }

    /// A frame of the footage as it is.
    pub fn footage(&mut self, of: Footage) -> Option<Strip> {
        self.get(key(("footage", &of)), || {
            Box::new(move |tools| Ok(vec![tools.footage(&of)?.clone()]))
        })
    }

    /// The footage with only its colours left, as the blurred backdrop has it.
    pub fn blurred(&mut self, of: Footage) -> Option<Strip> {
        self.get(key(("blurred", &of)), || {
            Box::new(move |tools| {
                let frame = tools.footage(&of)?;
                let small = image::imageops::thumbnail(frame, 12, 8);
                let filter = image::imageops::FilterType::CatmullRom;
                Ok(vec![image::imageops::resize(&small, 120, 80, filter)])
            })
        })
    }

    /// Something of the project's own drawn by the text renderer on a clear picture of `size`.
    /// `about` tells it from every other one.
    pub fn letters(
        &mut self,
        project: &Project,
        dir: &Path,
        about: impl std::hash::Hash,
        size: (u32, u32),
        draw: impl FnOnce(&mut Graphics, &mut RgbaImage) + Send + 'static,
    ) -> Option<Strip> {
        let key = key(("letters", about, size, &project.fonts));
        self.get(key, || {
            let mut fonts = Project::new("", project.kind, project.canvas.clone());
            fonts.fonts.clone_from(&project.fonts);
            let dir = dir.to_owned();
            Box::new(move |tools| {
                let graphics = tools.graphics.get_or_insert_with(Graphics::new);
                graphics.load_project_fonts(&fonts, &dir);
                let mut picture = RgbaImage::new(size.0, size.1);
                draw(graphics, &mut picture);
                // The renderer draws with its colours multiplied by their opacity.
                for pixel in picture.pixels_mut() {
                    let a = u32::from(pixel[3]);
                    if a > 0 && a < 255 {
                        for value in &mut pixel.0[..3] {
                            *value = (u32::from(*value) * 255 / a).min(255) as u8;
                        }
                    }
                }
                Ok(vec![picture])
            })
        })
    }
}

fn key(of: impl std::hash::Hash) -> u64 {
    let mut hash = DefaultHasher::new();
    of.hash(&mut hash);
    hash.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_shows_the_person_and_stays_inside_the_crop() {
        let project = place::tests::project();
        let photo = &project.assets[0];
        let inside = |[x, y, w, h]: [f32; 4], at: Point| {
            (x..=x + w).contains(&at.x) && (y..=y + h).contains(&at.y)
        };
        let left = Rect {
            w: 0.5,
            ..Rect::FULL
        };
        let tall = Rect {
            x: 0.56,
            w: 0.316,
            ..Rect::FULL
        };
        for (room, face) in [
            (Rect::FULL, Point::new(0.85, 0.3)),
            (Rect::FULL, Point::new(0.5, 0.5)),
            (left, Point::new(0.1, 0.9)),
            // What a tall video shows of a wide one: her, close, and not the wall beside her.
            (tall, Point::new(0.72, 0.3)),
        ] {
            let part = card_part(room, face, photo);
            assert!(inside(part, face), "{part:?}");
            let [x, y, w, h] = part;
            assert!(x >= room.x && x + w <= room.x + room.w + 1e-6, "{part:?}");
            assert!(y >= room.y && y + h <= room.y + room.h + 1e-6, "{part:?}");
            let shape = w * photo.width as f32 / (h * photo.height as f32);
            assert!((shape - kit::TILE).abs() < 0.01, "{shape}");
        }
    }
}
