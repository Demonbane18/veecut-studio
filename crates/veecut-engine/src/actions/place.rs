//! Where a title or a picture can go without covering a face, the captions or another text.

use std::collections::BTreeMap;

use anyhow::Result;
use serde_json::json;

use super::Edit;
use crate::graphics::{self, Covers, Graphics};
use crate::ops::{self, Op};
use crate::project::{AssetKind, Item, ItemBody, Point, Project, Rect, TrackKind, VideoKind};
use crate::recipes::{self, speaker};

/// Clear space around a face, as a fraction of the canvas.
const GAP: f32 = 0.012;

pub(super) fn overlap(a: Rect, b: Rect) -> f32 {
    let w = (a.x + a.w).min(b.x + b.w) - a.x.max(b.x);
    let h = (a.y + a.h).min(b.y + b.h) - a.y.max(b.y);
    w.max(0.0) * h.max(0.0)
}

pub(super) fn around(rects: &[Rect]) -> Option<Rect> {
    rects.iter().copied().reduce(|a, b| {
        let (x, y) = (a.x.min(b.x), a.y.min(b.y));
        Rect {
            x,
            y,
            w: (a.x + a.w).max(b.x + b.w) - x,
            h: (a.y + a.h).max(b.y + b.h) - y,
        }
    })
}

/// What has to stay visible between `from` and `to`.
pub(super) struct Busy {
    pub faces: Vec<Rect>,
    pub texts: Vec<Rect>,
    pub captions: Vec<Rect>,
    pub pictures: Vec<Rect>,
}

impl Edit<'_> {
    pub(super) fn graphics(&self) -> Graphics {
        let mut graphics = Graphics::new();
        graphics.load_project_fonts(&self.p, self.scene.dir());
        graphics
    }

    /// Everything on screen between `from` and `to`, without the item `except`.
    pub(super) fn busy(&self, graphics: &mut Graphics, from: f64, to: f64, except: &str) -> Busy {
        busy(&self.p, graphics, from, to, except)
    }

    /// Looks for faces in recordings and pictures nobody has looked at yet, so what gets added
    /// stays off them. Screen recordings have none.
    pub(super) fn find_faces(&mut self) -> Result<()> {
        let speakers = recipes::speakers(&self.p);
        let speaks = |item: &&Item| {
            let clip = item.clip();
            clip.is_some_and(|clip| speakers.iter().any(|asset| asset.id == clip.asset))
        };
        let clips = self.p.main().items.iter().filter(speaks);
        let mut clips: Vec<String> = clips.map(|item| item.id.clone()).collect();
        clips.extend(recipes::faces::pictures(&self.p));
        self.find_faces_on(&clips)
    }

    /// The same for the footage of these clips, whoever it shows. Of several people in a video the
    /// one who speaks counts.
    pub(super) fn find_faces_on(&mut self, clips: &[String]) -> Result<()> {
        if self.p.kind == VideoKind::Tutorial {
            return Ok(());
        }
        let mut unknown: BTreeMap<String, (f64, f64)> = BTreeMap::new();
        let main = self.p.main().items.iter();
        for item in main.filter(|item| clips.contains(&item.id)) {
            let Some(clip) = item.clip() else { continue };
            let video = (self.p.asset(&clip.asset)).is_some_and(|a| a.kind == AssetKind::Video);
            if video && !self.p.faces.contains_key(&clip.asset) {
                let part = unknown.entry(clip.asset.clone()).or_insert((f64::MAX, 0.0));
                part.0 = part.0.min(clip.src_in);
                part.1 = part.1.max(clip.src_out(item.duration));
            }
        }
        let words = recipes::heard(self.scene.dir(), &self.p).unwrap_or_default();
        for (id, range) in unknown {
            self.gate()?;
            (self.progress)("Looking for faces");
            let asset = self.p.asset(&id).expect("a clip uses it");
            let path = self.p.asset_path(self.scene.dir(), asset);
            // Without a face the edit still works; the new item goes to its usual place.
            let seen = speaker::look(&path, range, self.stop).unwrap_or_default();
            self.gate()?;
            let words = words.iter().find(|words| words.asset == id);
            let words = words.map_or(&[][..], |words| &words.words);
            recipes::note_people(&mut self.p, &id, &path, &seen, words, range)?;
        }
        // Pictures, and footage over the video.
        let mut p = self.p.clone();
        let dir = self.scene.dir().to_path_buf();
        recipes::faces::find(&mut p, &dir, clips, &mut || {
            self.gate()?;
            (self.progress)("Looking for faces");
            Ok(())
        })?;
        self.p = p;
        Ok(())
    }

    /// Moves text item `id` from `prefer` (canvas fractions) to the nearest place that covers no
    /// face and no other text and leaves the captions where they are; makes it smaller before
    /// giving up. `stays`: it was there already, and goes no further than it has to. False when it
    /// still covers a face.
    pub(super) fn place_text(&mut self, id: &str, prefer: Point, stays: bool) -> Result<bool> {
        let mut rest = self.p.clone();
        let (track, index) = rest.find(id).expect("just added");
        let item = rest.tracks[track].items.remove(index);
        let span = (item.start, item.end());
        let ItemBody::Text(mut text) = item.body else {
            return Ok(true);
        };
        text.position = Some(prefer);
        let writing = recipes::writing::between(&rest, self.scene.dir(), span);
        let covers = graphics::clear_of(&rest, &mut text, span, &writing, stays);
        ops::apply(
            &mut self.p,
            &Op::Patch {
                item: id.into(),
                patch: json!({ "position": text.position, "style": text.style }),
            },
        )?;
        match covers {
            Covers::Nothing => {}
            Covers::Face => self
                .warnings
                .push("The face fills the picture, so the text covers part of it.".into()),
            Covers::Writing => self
                .warnings
                .push("The screen is full of words there, so the text covers some of them.".into()),
        }
        Ok(covers != Covers::Face)
    }
}

pub(super) fn busy(p: &Project, graphics: &mut Graphics, from: f64, to: f64, except: &str) -> Busy {
    let size = (p.canvas.width, p.canvas.height);
    let on = |item: &Item| item.id != except && item.start < to && item.end() > from;
    let mut texts = Vec::new();
    let mut pictures = Vec::new();
    for track in p.tracks.iter().filter(|track| !track.hidden) {
        if !matches!(track.kind, TrackKind::Text | TrackKind::Overlay) {
            continue;
        }
        for item in track.items.iter().filter(|item| on(item)) {
            match &item.body {
                ItemBody::Text(_) => texts.extend(graphics.text_box(&p.canvas, item, size)),
                ItemBody::Clip(clip) => pictures.extend(clip.frame),
                _ => {}
            }
        }
    }
    Busy {
        faces: graphics::faces_between(p, from, to),
        texts,
        captions: graphics
            .caption_placements(p)
            .iter()
            .filter(|page| page.start < to && page.end > from)
            .map(|page| page.bounds)
            .collect(),
        pictures,
    }
}

fn grown(r: Rect) -> Rect {
    Rect {
        x: r.x - GAP,
        y: r.y - GAP,
        w: r.w + 2.0 * GAP,
        h: r.h + 2.0 * GAP,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Side {
    Clear,
    Left,
    Right,
    Top,
    Bottom,
}

/// The largest frame for a picture of `aspect` (width over height, in pixels) that covers nothing
/// in `busy`, on `side` of the canvas. `None` when only a stamp would fit.
pub(super) fn beside(busy: &Busy, canvas: (u32, u32), aspect: f32, side: Side) -> Option<Rect> {
    let shape = canvas.0 as f32 / canvas.1 as f32;
    let tall = shape < 1.0;
    // Room to breathe at the edges; phones cover more at the top and the bottom of a tall video.
    let (mx, my) = if tall { (0.05, 0.08) } else { (0.035, 0.06) };
    let (max_w, max_h) = if tall { (0.75, 0.4) } else { (0.46, 0.72) };
    let mut blocks: Vec<Rect> = Vec::new();
    blocks.extend(around(&busy.faces).map(grown));
    blocks.extend(around(&busy.captions).map(grown));
    blocks.extend(busy.texts.iter().chain(&busy.pictures).copied().map(grown));
    let mut xs = vec![mx, 1.0 - mx];
    let mut ys = vec![my, 1.0 - my];
    for b in &blocks {
        xs.extend([b.x, b.x + b.w].map(|x| x.clamp(mx, 1.0 - mx)));
        ys.extend([b.y, b.y + b.h].map(|y| y.clamp(my, 1.0 - my)));
    }
    let mut best: Option<(f32, Rect)> = None;
    for &x0 in &xs {
        for &x1 in xs.iter().filter(|x1| **x1 > x0) {
            for &y0 in &ys {
                for &y1 in ys.iter().filter(|y1| **y1 > y0) {
                    let room = Rect {
                        x: x0,
                        y: y0,
                        w: x1 - x0,
                        h: y1 - y0,
                    };
                    if blocks.iter().any(|&b| overlap(room, b) > 1e-5) {
                        continue;
                    }
                    let mut w = room.w.min(max_w);
                    let mut h = w * shape / aspect;
                    if h > room.h.min(max_h) {
                        h = room.h.min(max_h);
                        w = h * aspect / shape;
                    }
                    let center = |lo: f32, len: f32, size: f32| lo + (len - size) / 2.0;
                    let middle = |v: f32| (v - 0.5).abs();
                    // Toward the asked side of its room; by itself, toward the outer edge.
                    let x = match side {
                        Side::Left => room.x,
                        Side::Right => room.x + room.w - w,
                        _ if room.w - w < 0.02 => room.x,
                        Side::Clear if tall => center(room.x, room.w, w),
                        Side::Clear if room.x + room.w / 2.0 < 0.5 => room.x,
                        Side::Clear => room.x + room.w - w,
                        _ => center(room.x, room.w, w),
                    };
                    let y = match side {
                        Side::Top => room.y,
                        Side::Bottom => room.y + room.h - h,
                        _ => center(room.y, room.h, h),
                    };
                    let (cx, cy) = (x + w / 2.0, y + h / 2.0);
                    let fits = match side {
                        Side::Clear => true,
                        Side::Left => cx < 0.49,
                        Side::Right => cx > 0.51,
                        Side::Top => cy < 0.45,
                        Side::Bottom => cy > 0.55,
                    };
                    let area = w * h;
                    if !fits || w < 0.16 || h < 0.08 {
                        continue;
                    }
                    // Between equal rooms, the one nearer the middle of the picture.
                    let score = area - 0.02 * middle(cy);
                    if best.is_none_or(|b| score > b.0 + 1e-5) {
                        best = Some((score, Rect { x, y, w, h }));
                    }
                }
            }
        }
    }
    best.map(|b| b.1)
}
