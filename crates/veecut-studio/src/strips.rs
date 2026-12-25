//! The pictures inside clips on the timeline, read on a worker of their own so that they never
//! hold up the waveforms.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;

use eframe::egui;
use veecut_engine::strip::{self, Strip};

/// Pixels tall and pictures for one file: at most 9 MB of texture.
const HEIGHT: u32 = 72;
const MOST: u32 = 240;

/// One file's pictures, ready to draw.
pub(crate) struct Pictures {
    strip: Strip,
    texture: egui::TextureHandle,
}

impl Pictures {
    /// Fills `rect` with the pictures of a clip that starts at `src_in` in its file and plays
    /// `per_point` seconds of it for each point of width, the last `lent` seconds only under the
    /// next clip. They start at the clip's left edge, so they hold still while the view pans. Only
    /// what `painter` shows is drawn.
    pub(crate) fn paint(
        &self,
        painter: &egui::Painter,
        rect: egui::Rect,
        src_in: f64,
        per_point: f64,
        lent: f64,
    ) {
        let width = rect.height() * self.strip.width as f32 / self.strip.height as f32;
        let shown = rect.intersect(painter.clip_rect());
        if width < 1.0 || !shown.is_positive() {
            return;
        }
        let painter = painter.with_clip_rect(shown);
        let src_out = src_in + (f64::from(rect.width()) * per_point - lent).max(0.0);
        let mut n = ((shown.left() - rect.left()) / width).floor().max(0.0);
        loop {
            let left = rect.left() + n * width;
            if left >= shown.right() {
                return;
            }
            // The middle of the picture stands for it.
            let t = src_in + f64::from((n + 0.5) * width) * per_point;
            let [u0, v0, u1, v1] = self.strip.within(t, (src_in, src_out));
            painter.image(
                self.texture.id(),
                egui::Rect::from_min_size(
                    egui::pos2(left, rect.top()),
                    egui::vec2(width, rect.height()),
                ),
                egui::Rect::from_min_max(egui::pos2(u0, v0), egui::pos2(u1, v1)),
                egui::Color32::WHITE,
            );
            n += 1.0;
        }
    }
}

/// Fills `rect` with the one picture a file has on its card, until its [`Pictures`] are read.
pub(crate) fn stand_in(painter: &egui::Painter, rect: egui::Rect, card: &egui::TextureHandle) {
    let width = rect.height() * card.aspect_ratio();
    let shown = rect.intersect(painter.clip_rect());
    if width < 1.0 || !shown.is_positive() {
        return;
    }
    let painter = painter.with_clip_rect(shown);
    let first = ((shown.left() - rect.left()) / width).floor().max(0.0);
    let mut left = rect.left() + first * width;
    while left < shown.right() {
        let tile = egui::Rect::from_min_size(
            egui::pos2(left, rect.top()),
            egui::vec2(width, rect.height()),
        );
        let whole = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
        painter.image(card.id(), tile, whole, egui::Color32::WHITE);
        left += width;
    }
}

/// A project's number since the start of the app and an asset in it.
type Key = (u64, String);
type Job = (Key, PathBuf);
/// Without pictures for a file that could not be read.
type Done = (Key, PathBuf, Option<(Strip, egui::ColorImage)>);

pub(crate) struct Reader {
    jobs: mpsc::Sender<Job>,
    done: mpsc::Receiver<Done>,
    /// The file each asset was read from. After an undo or a swap its id can be of another one.
    asked: HashMap<Key, PathBuf>,
    /// What was asked for and is not read yet.
    waiting: HashSet<Key>,
}

impl Reader {
    pub(crate) fn start() -> Self {
        let (jobs, work) = mpsc::channel::<Job>();
        let (send, done) = mpsc::channel();
        thread::spawn(move || {
            while let Ok((key, path)) = work.recv() {
                // A file that cannot be read keeps a plain block; the preview says why.
                let read = strip::strip(&path, HEIGHT, MOST).ok().map(|mut strip| {
                    let size = strip.size.map(|side| side as usize);
                    let pixels = std::mem::take(&mut strip.pixels);
                    let image = egui::ColorImage::from_rgba_unmultiplied(size, &pixels);
                    (strip, image)
                });
                if send.send((key, path, read)).is_err() {
                    break;
                }
                crate::wake();
            }
        });
        Self {
            jobs,
            done,
            asked: HashMap::new(),
            waiting: HashSet::new(),
        }
    }

    /// Every file asked for was read, or could not be.
    pub(crate) fn idle(&self) -> bool {
        self.waiting.is_empty()
    }

    /// The assets of project `epoch` whose pictures are still to come.
    pub(crate) fn waiting(&self, epoch: u64) -> impl Iterator<Item = &str> {
        let own = self.waiting.iter().filter(move |(of, _)| *of == epoch);
        own.map(|(_, id)| id.as_str())
    }

    /// Reads the pictures of `path` for this asset of project `epoch`, unless that was done. True
    /// when the asset had none or those of another file.
    pub(crate) fn read(&mut self, epoch: u64, id: &str, path: &Path) -> bool {
        let key = (epoch, id.to_owned());
        if self.asked.get(&key).is_some_and(|read| read == path) {
            return false;
        }
        if self.jobs.send((key.clone(), path.to_owned())).is_ok() {
            self.waiting.insert(key.clone());
        }
        self.asked.insert(key, path.to_owned());
        true
    }

    /// The next finished pictures of project `epoch`. Those of a closed one are dropped.
    pub(crate) fn next(&mut self, epoch: u64, ctx: &egui::Context) -> Option<(String, Pictures)> {
        loop {
            let (key, path, read) = self.done.try_recv().ok()?;
            if self.asked.get(&key) != Some(&path) {
                // The asset is another file by now, which is still to come.
                continue;
            }
            self.waiting.remove(&key);
            let (of, id) = key;
            if of == epoch
                && let Some((strip, image)) = read
            {
                let name = format!("strip-{epoch}-{id}");
                let texture = ctx.load_texture(name, image, egui::TextureOptions::LINEAR);
                return Some((id, Pictures { strip, texture }));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_clip_draws_only_what_shows_and_holds_still_while_panning() {
        let ctx = egui::Context::default();
        let strip = Strip {
            size: [4, 1],
            pixels: Vec::new(),
            width: 2,
            height: 1,
            frames: 2,
            step: 10.0,
        };
        let image = egui::ColorImage::filled([4, 1], egui::Color32::RED);
        let texture = ctx.load_texture("strip", image, egui::TextureOptions::LINEAR);
        let pictures = Pictures { strip, texture };
        let view = egui::Rect::from_min_size(egui::pos2(100.0, 0.0), egui::vec2(300.0, 50.0));
        // The left edge and the picture of each tile, for a clip that starts at `left`.
        let tiles = |left: f32| -> Vec<(f32, f32)> {
            let output = ctx.run_ui(Default::default(), |ui| {
                let clip = egui::Rect::from_min_size(egui::pos2(left, 0.0), egui::vec2(1e6, 50.0));
                pictures.paint(&ui.painter().with_clip_rect(view), clip, 5.0, 0.1, 0.0);
            });
            let tiles = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Mesh(tile) => {
                        Some((tile.vertices[0].pos.x, tile.vertices[0].uv.x))
                    }
                    _ => None,
                })
                .collect();
            output.drop_without_applying_deltas();
            tiles
        };
        // 100 points is 10 s of source. The first tile's middle is second 10, the next one's 20.
        assert_eq!(tiles(100.0), [(100.0, 0.5), (200.0, 0.5), (300.0, 0.5)]);
        // Panned by 30 points the same tiles move along, and a million-point clip stays cheap.
        let panned = tiles(-500_030.0);
        assert_eq!(panned.len(), 4);
        assert_eq!(panned[0].0, 70.0);
    }
}
