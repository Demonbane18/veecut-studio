//! Small moving samples of effects, transitions, text moves and filters, for the cards people
//! pick them from. They go through the same renderer as the edit, so a card shows what the edit
//! will look like. The two pictures in them are drawn here, or one is a frame of the edit.

use anyhow::{Context, Result, ensure};
use image::RgbaImage;
use tiny_skia::{
    Color as Ink, FillRule, GradientStop, LineCap, LinearGradient, Paint, Path, PathBuilder,
    Pixmap, Point as Dot, RadialGradient, Rect as Box2, Shader, SpreadMode, Stroke, Transform,
};

use crate::graphics::Graphics;
use crate::project::{
    Adjust, Anim, Animate, Asset, AssetKind, AssetRole, Canvas, Clip, Color, Effect, FaceSample,
    Filter, FilterLook, Fx, Item, ItemBody, LoopAnim, ParamField, Point, Project, Rect, Text,
    TextPreset, TextStyle, TrackKind, Transition, TransitionKind, VideoKind,
};

use super::compose::{Grade, Scratch, render_at};
use super::decode::DecoderPool;

/// Something a gallery shows on a card.
#[derive(Clone, Debug, PartialEq)]
pub enum Sample {
    Effect(Fx),
    Transition(TransitionKind),
    /// How text comes in and leaves.
    Text(Anim),
    /// How text moves while it is there.
    TextLoop(LoopAnim),
    /// How a clip or a picture comes in and leaves.
    Clip(Anim),
    /// How it moves while it is there.
    ClipLoop(LoopAnim),
    /// One of the built-in filters.
    Filter(FilterLook),
}

/// The person, or the person's own frame; the place a transition goes to; a face with pimples.
const PICTURES: [&str; 3] = ["one", "two", "skin"];

/// Draws the cards. Fonts and buffers stay loaded between them, so keep one on a worker thread.
pub struct Gallery {
    size: (u32, u32),
    /// Holds the pictures, for the decoder to read.
    pictures: tempfile::TempDir,
    /// The sizes of [`PICTURES`].
    sizes: [(u32, u32); 3],
    /// Whether the first one is the person's own.
    own: bool,
    pool: DecoderPool,
    scratch: Scratch,
    gfx: Graphics,
}

impl Gallery {
    /// Frames of one round. The last one leads back to the first.
    pub const FRAMES: usize = 12;
    /// How long a round plays.
    pub const SECONDS: f64 = 1.2;
    /// The frame to show while a card does not move. It has all of what the card is about.
    pub const STILL: usize = 4;
    /// The longer side of a card, in pixels.
    const LONG: u32 = 160;

    /// `canvas` gives the cards their shape. `own`, a frame of the person's edit, takes the place
    /// of the first picture.
    pub fn new(canvas: (u32, u32), own: Option<&RgbaImage>) -> Result<Self> {
        ensure!(canvas.0 > 0 && canvas.1 > 0, "the canvas has no size");
        let long = canvas.0.max(canvas.1);
        let side = |n: u32| (n * Self::LONG / long).max(16) / 2 * 2;
        let size = (side(canvas.0), side(canvas.1));
        let pictures = tempfile::tempdir().context("making a folder for the gallery's pictures")?;
        let one = pictures.path().join("one.png");
        match own {
            Some(own) => own.save(one)?,
            None => person(size).save_png(one)?,
        }
        evening(size).save_png(pictures.path().join("two.png"))?;
        let close = (size.0 * 3, size.1 * 3);
        pimples(close).save_png(pictures.path().join("skin.png"))?;
        Ok(Gallery {
            size,
            pictures,
            sizes: [own.map_or(size, |own| own.dimensions()), size, close],
            own: own.is_some(),
            pool: DecoderPool::new(false),
            scratch: Scratch::new(),
            gfx: Graphics::new(),
        })
    }

    /// The [`FRAMES`](Self::FRAMES) frames of one card.
    pub fn render(&mut self, sample: &Sample) -> Result<Vec<RgbaImage>> {
        let step = Self::SECONDS / Self::FRAMES as f64;
        let mut project = self.project(sample);
        let (w, h) = self.size;
        (0..Self::FRAMES)
            .map(|i| {
                // What does not move by itself comes and goes, so people see what it changes.
                let much = [0.0, 0.3, 0.75][i.min(Self::FRAMES - i).min(2)];
                let much = if (3..=9).contains(&i) { 1.0 } else { much };
                match sample {
                    Sample::Effect(fx) if !moves(*fx) => {
                        let adjust = project.tracks.iter_mut().flat_map(|t| &mut t.items);
                        for effect in adjust.flat_map(|item| &mut item.effects) {
                            effect.amount = much * sampled(*fx, h).amount;
                        }
                    }
                    Sample::Filter(look) => {
                        let clip = project.main_mut().items[0].clip_mut();
                        clip.expect("the picture").filter = Some(Filter {
                            look: look.clone(),
                            amount: much,
                        });
                    }
                    _ => {}
                }
                let start = match sample {
                    // Between the cuts, half a clip in.
                    Sample::Transition(_) => Self::SECONDS * 0.25,
                    _ => 0.0,
                };
                let frame = render_at(
                    &project,
                    self.pictures.path(),
                    start + i as f64 * step,
                    w,
                    h,
                    &mut self.pool,
                    &mut self.scratch,
                    &mut self.gfx,
                    &Grade::new(&project.look),
                )?;
                Ok(RgbaImage::from_raw(w, h, frame.take()).expect("a frame of this size"))
            })
            .collect()
    }

    /// Frames of a small project of one's own, for cards that show more than one effect or move.
    pub fn frames(
        &mut self,
        project: &Project,
        dir: &std::path::Path,
        times: &[f64],
        (w, h): (u32, u32),
    ) -> Result<Vec<RgbaImage>> {
        let grade = Grade::new(&project.look);
        let mut frame = |&t: &f64| {
            let (pool, scratch) = (&mut self.pool, &mut self.scratch);
            let frame = render_at(project, dir, t, w, h, pool, scratch, &mut self.gfx, &grade)?;
            Ok(RgbaImage::from_raw(w, h, frame.take()).expect("a frame of this size"))
        };
        times.iter().map(&mut frame).collect()
    }

    fn project(&self, sample: &Sample) -> Project {
        let (w, h) = self.size;
        let mut p = Project::new("gallery", VideoKind::default(), Canvas::new(w, h));
        p.canvas.fps = Self::FRAMES as f64 / Self::SECONDS;
        p.canvas.background = Color::BLACK;
        for (name, (width, height)) in PICTURES.into_iter().zip(self.sizes) {
            p.assets.push(Asset {
                id: name.into(),
                path: self.pictures.path().join(name).with_extension("png"),
                kind: AssetKind::Image,
                role: AssetRole::Broll,
                duration: 0.0,
                width,
                height,
                fps: 0.0,
                has_audio: false,
            });
        }
        let clip = |asset: &str| Clip::new(asset, 0.0);
        let whole = Self::SECONDS;
        let fps = p.canvas.fps;
        let mut add = |kind: TrackKind, item: Item| {
            let track = p.tracks.iter_mut().find(|t| t.kind == kind);
            track.expect("a standard track").items.push(item);
        };
        match sample {
            Sample::Transition(kind) => {
                // There and back again, so the round closes. Each swap is over before the middle
                // of the next clip.
                let half = whole * 0.5;
                let longest = match kind {
                    // These start on the cut instead of having it in their middle.
                    TransitionKind::Tiles | TransitionKind::Focus | TransitionKind::Pixelate => 0.3,
                    // And this one ends there.
                    TransitionKind::Whip => 0.25,
                    TransitionKind::Crossfade => 0.4,
                    _ => 0.5,
                };
                let duration = kind.usual_length(fps).min(longest);
                // Two clips that blend overlap, half of it on each side of where the cut would be.
                let blend = match kind {
                    TransitionKind::Crossfade => duration,
                    _ => 0.0,
                };
                for (i, asset) in ["one", "two", "one"].into_iter().enumerate() {
                    let mut clip = clip(asset);
                    let mut length = half + blend;
                    if i == 0 {
                        length -= blend * 0.5;
                    } else {
                        clip.transition = Some(Transition {
                            kind: *kind,
                            duration,
                        });
                    }
                    let item = Item::new(format!("c{i}"), 0.0, length, ItemBody::Clip(clip));
                    add(TrackKind::Main, item);
                }
            }
            Sample::Effect(fx) => {
                // The drawn face is the same on both sides, so mirroring it shows nothing.
                let even = *fx == Fx::Mirror && !self.own;
                let mut picture = clip(if even { "two" } else { "one" });
                let mut part = Adjust::default();
                if *fx == Fx::SmoothSkin {
                    // Too fine to see on a small picture of a whole person, so this is a face, and
                    // half of it stays as it was.
                    picture = clip("skin");
                    // From the forehead to below the mouth of the person who is drawn there.
                    let head = |side: u32| 0.21 * w.min(h) as f32 / side as f32;
                    let face = FaceSample {
                        t: 0.0,
                        x: 0.5 - 0.65 * head(w),
                        y: 0.42 - 0.45 * head(h),
                        w: 1.3 * head(w),
                        h: 1.3 * head(h),
                    };
                    p.faces.insert("skin".into(), vec![face]);
                    picture.crop = Some(Rect {
                        x: 0.28,
                        y: 0.21,
                        w: 0.44,
                        h: 0.44,
                    });
                    part.frame = Some(Rect {
                        x: 0.5,
                        w: 0.5,
                        ..Rect::FULL
                    });
                }
                add(
                    TrackKind::Main,
                    Item::new("c", 0.0, whole, ItemBody::Clip(picture)),
                );
                let mut item = Item::new("fx", 0.0, whole, ItemBody::Adjust(part));
                item.effects.push(sampled(*fx, h));
                add(TrackKind::Overlay, item);
            }
            Sample::Filter(_) => add(
                TrackKind::Main,
                Item::new("c", 0.0, whole, ItemBody::Clip(clip("one"))),
            ),
            Sample::Clip(_) | Sample::ClipLoop(_) => {
                let mut dim = clip("two");
                dim.opacity = 0.35;
                add(
                    TrackKind::Main,
                    Item::new("c", 0.0, whole, ItemBody::Clip(dim)),
                );
                let mut moving = clip("one");
                moving.frame = Some(Rect {
                    x: 0.2,
                    y: 0.2,
                    w: 0.6,
                    h: 0.6,
                });
                let mut anim = Animate {
                    seconds: whole * 0.4,
                    loop_seconds: whole,
                    ..Animate::default()
                };
                match sample {
                    Sample::Clip(how) => (anim.enter, anim.exit) = (*how, *how),
                    Sample::ClipLoop(how) => anim.repeat = *how,
                    _ => unreachable!("only clips get here"),
                }
                moving.anim = Some(anim);
                add(
                    TrackKind::Overlay,
                    Item::new("m", 0.0, whole, ItemBody::Clip(moving)),
                );
            }
            Sample::Text(_) | Sample::TextLoop(_) => {
                let mut dim = clip("two");
                dim.opacity = 0.45;
                add(
                    TrackKind::Main,
                    Item::new("c", 0.0, whole, ItemBody::Clip(dim)),
                );
                let (anim, repeat) = match sample {
                    Sample::Text(anim) => (*anim, LoopAnim::None),
                    Sample::TextLoop(repeat) => (Anim::None, *repeat),
                    _ => unreachable!("only text gets here"),
                };
                let text = Text {
                    text: "Text".into(),
                    preset: TextPreset::Title,
                    style: TextStyle {
                        size: Some(0.34 * w.min(h) as f32 / h as f32),
                        ..TextStyle::default()
                    },
                    position: Some(Point::CENTER),
                    anim_in: anim,
                    anim_out: anim,
                    anim_loop: repeat,
                    ..Text::default()
                };
                add(
                    TrackKind::Text,
                    Item::new("t", 0.0, whole, ItemBody::Text(text)),
                );
            }
        }
        p.normalize();
        p
    }
}

fn moves(fx: Fx) -> bool {
    fx.params().iter().any(|p| p.field == ParamField::Speed)
}

/// An effect as a card shows it: details large enough to see on a small picture, and a pace that
/// comes round with the card.
fn sampled(fx: Fx, h: u32) -> Effect {
    let pixels = match fx {
        Fx::ZoomBlur => 20.0,
        Fx::Mosaic => 9.0,
        Fx::Halftone | Fx::Glow => 6.0,
        Fx::Shake => 5.0,
        Fx::Scanlines | Fx::Blur => 4.0,
        Fx::RgbSplit | Fx::Neon => 3.0,
        Fx::Dust => 2.4,
        _ => 0.0,
    };
    let rounds = 1.0 / Gallery::SECONDS as f32;
    let speed = match fx {
        Fx::Vhs | Fx::LightLeak => rounds,
        Fx::Pulse => 2.0 * rounds,
        // Slow enough that its changes of light are safe to look at.
        Fx::Flicker => 2.0 * rounds,
        _ if moves(fx) => Gallery::FRAMES as f32 * rounds,
        _ => 0.0,
    };
    let amount = match fx {
        // At full strength little is left of the picture.
        Fx::Tone | Fx::Grain => 0.45,
        Fx::Posterize => 0.7,
        _ => 1.0,
    };
    Effect {
        fx,
        amount,
        size: pixels / h as f32,
        speed,
        color: None,
        seed: 1,
    }
}

/// A picture being drawn, in units of its own size.
struct Sketch(Pixmap);

impl Sketch {
    fn new((w, h): (u32, u32)) -> Self {
        Sketch(Pixmap::new(w, h).expect("a card has a size"))
    }

    fn fill(&mut self, path: Option<Path>, shader: Shader) {
        let paint = Paint {
            shader,
            anti_alias: true,
            ..Paint::default()
        };
        if let Some(path) = path {
            let whole = Transform::identity();
            self.0
                .fill_path(&path, &paint, FillRule::Winding, whole, None);
        }
    }

    fn oval(&mut self, x: f32, y: f32, rx: f32, ry: f32, color: u32) {
        let area = Box2::from_xywh(x - rx, y - ry, rx * 2.0, ry * 2.0);
        self.fill(
            area.and_then(PathBuilder::from_oval),
            Shader::SolidColor(ink(color)),
        );
    }

    fn block(&mut self, x: f32, y: f32, w: f32, h: f32, color: u32) {
        let area = Box2::from_xywh(x, y, w, h);
        self.fill(
            area.map(PathBuilder::from_rect),
            Shader::SolidColor(ink(color)),
        );
    }

    fn line(&mut self, from: (f32, f32), over: (f32, f32), to: (f32, f32), wide: f32, color: u32) {
        let mut path = PathBuilder::new();
        path.move_to(from.0, from.1);
        path.quad_to(over.0, over.1, to.0, to.1);
        let paint = Paint {
            shader: Shader::SolidColor(ink(color)),
            anti_alias: true,
            ..Paint::default()
        };
        let stroke = Stroke {
            width: wide,
            line_cap: LineCap::Round,
            ..Stroke::default()
        };
        if let Some(path) = path.finish() {
            let whole = Transform::identity();
            self.0.stroke_path(&path, &paint, &stroke, whole, None);
        }
    }

    /// From top to bottom, `stops` as (place, color).
    fn sky(&mut self, top: f32, bottom: f32, stops: &[(f32, u32)]) {
        let stops = stops.iter().map(|&(at, c)| GradientStop::new(at, ink(c)));
        let shader = LinearGradient::new(
            Dot::from_xy(0.0, top),
            Dot::from_xy(0.0, bottom),
            stops.collect(),
            SpreadMode::Pad,
            Transform::identity(),
        );
        let area = Box2::from_xywh(0.0, top, self.0.width() as f32, bottom - top);
        if let Some(shader) = shader {
            self.fill(area.map(PathBuilder::from_rect), shader);
        }
    }

    fn glow(&mut self, x: f32, y: f32, r: f32, color: u32) {
        let middle = Dot::from_xy(x, y);
        let stops = vec![
            GradientStop::new(0.0, ink(color)),
            GradientStop::new(1.0, ink(color & 0xFFFF_FF00)),
        ];
        let (pad, whole) = (SpreadMode::Pad, Transform::identity());
        if let Some(shader) = RadialGradient::new(middle, 0.0, middle, r, stops, pad, whole) {
            self.fill(PathBuilder::from_circle(x, y, r), shader);
        }
    }
}

/// `0xRRGGBBAA`.
fn ink(color: u32) -> Ink {
    let [r, g, b, a] = color.to_be_bytes();
    Ink::from_rgba8(r, g, b, a)
}

/// Someone in a yellow shirt in front of soft lights: skin, hair and strong colors.
pub(crate) fn person(size: (u32, u32)) -> Pixmap {
    let mut s = Sketch::new(size);
    let (w, h) = (size.0 as f32, size.1 as f32);
    s.sky(0.0, h, &[(0.0, 0x2F8F9DFF), (1.0, 0x12395BFF)]);
    let u = w.min(h);
    for (x, y, r, color) in [
        (0.10, 0.16, 0.16, 0xFFD27A66),
        (0.84, 0.12, 0.20, 0xFF8F6B55),
        (0.95, 0.44, 0.13, 0xBFF3E055),
        (0.06, 0.52, 0.11, 0xFFB3C755),
        (0.40, 0.05, 0.09, 0xE8FFF455),
    ] {
        s.oval(x * w, y * h, r * u, r * u, color);
    }
    // Everything of the person is measured in head sizes.
    let (x, r) = (w * 0.5, u * 0.21);
    let y = h * 0.42;
    let (hair, skin, shade, shirt) = (0x24160FFF, 0xD08F62FF, 0xB37448FF, 0xF7B72BFF);
    s.oval(x, y + r * 0.25, r * 1.16, r * 1.5, hair);
    s.oval(x, y + r * 3.0, r * 2.0, r * 1.35, shirt);
    s.block(x - r * 2.0, y + r * 3.0, r * 4.0, h, shirt);
    s.block(x - r * 0.34, y + r * 0.7, r * 0.68, r * 1.05, shade);
    s.oval(x, y + r * 1.75, r * 0.52, r * 0.28, shade);
    s.oval(x, y, r * 0.82, r, skin);
    // The fringe, parted at one side.
    s.oval(x - r * 0.34, y - r * 0.80, r * 0.66, r * 0.40, hair);
    s.oval(x + r * 0.46, y - r * 0.74, r * 0.46, r * 0.40, hair);
    for side in [-1.0, 1.0] {
        s.oval(
            x + side * r * 0.45,
            y + r * 0.30,
            r * 0.18,
            r * 0.13,
            0xE36F5A66,
        );
        s.oval(
            x + side * r * 0.32,
            y + r * 0.02,
            r * 0.10,
            r * 0.12,
            0x2A1A12FF,
        );
        let brow = (x + side * r * 0.32, y - r * 0.30);
        s.line(
            (brow.0 - r * 0.15, brow.1 + r * 0.06),
            (brow.0, brow.1 - r * 0.05),
            (brow.0 + r * 0.15, brow.1 + r * 0.06),
            r * 0.07,
            hair,
        );
    }
    s.line(
        (x - r * 0.28, y + r * 0.46),
        (x, y + r * 0.78),
        (x + r * 0.28, y + r * 0.46),
        r * 0.10,
        0xFFF4ECFF,
    );
    s.0
}

/// The same person with pimples, in the same places on both sides of the face.
fn pimples(size: (u32, u32)) -> Pixmap {
    let mut s = Sketch(person(size));
    let (w, h) = (size.0 as f32, size.1 as f32);
    let (x, y, r) = (w * 0.5, h * 0.42, w.min(h) * 0.21);
    for (across, down) in [
        (0.15, -0.14),
        (0.64, -0.10),
        (0.53, 0.20),
        (0.70, 0.18),
        (0.16, 0.26),
        (0.40, 0.31),
        (0.61, 0.38),
        (0.48, 0.55),
        (0.34, 0.76),
        (0.14, 0.82),
    ] {
        for side in [-1.0, 1.0] {
            let place = (x + side * across * r, y + down * r);
            s.oval(place.0, place.1, 0.075 * r, 0.075 * r, 0xC8503C28);
            s.oval(place.0, place.1, 0.045 * r, 0.045 * r, 0xB4402E40);
        }
    }
    s.0
}

/// A boat on the sea at sunset: warm light, a dark foreground and a clean horizon.
fn evening(size: (u32, u32)) -> Pixmap {
    let mut s = Sketch::new(size);
    let (w, h) = (size.0 as f32, size.1 as f32);
    let (u, sea) = (w.min(h), h * 0.62);
    s.sky(
        0.0,
        sea,
        &[
            (0.0, 0x35327BFF),
            (0.45, 0xB44A7DFF),
            (0.8, 0xFF8357FF),
            (1.0, 0xFFC97AFF),
        ],
    );
    let sun = (w * 0.62, sea - u * 0.16);
    s.glow(sun.0, sun.1, u * 0.5, 0xFFE2A0AA);
    s.oval(sun.0, sun.1, u * 0.13, u * 0.13, 0xFFF3CFFF);
    s.oval(w * 0.12, sea + u * 0.05, u * 0.42, u * 0.20, 0x6B3D78FF);
    s.oval(w * 0.98, sea + u * 0.06, u * 0.34, u * 0.15, 0x7E4580FF);
    s.sky(
        sea,
        h,
        &[(0.0, 0xE8736BFF), (0.35, 0x7A3E80FF), (1.0, 0x1F1B4DFF)],
    );
    for (i, wide) in [0.20, 0.13, 0.17, 0.09, 0.12].into_iter().enumerate() {
        let y = sea + u * (0.04 + 0.065 * i as f32);
        let shift = u * 0.02 * if i % 2 == 0 { 1.0 } else { -1.5 };
        s.line(
            (sun.0 - wide * u + shift, y),
            (sun.0, y),
            (sun.0 + wide * u + shift, y),
            u * 0.018,
            0xFFDFA8BB,
        );
    }
    // A bangka with its sail and outrigger.
    let (x, y, dark) = (w * 0.34, sea + u * 0.17, 0x1D143BFF);
    s.line(
        (x, y - u * 0.02),
        (x, y - u * 0.2),
        (x, y - u * 0.40),
        u * 0.014,
        dark,
    );
    let mut sail = PathBuilder::new();
    sail.move_to(x + u * 0.015, y - u * 0.40);
    sail.quad_to(x + u * 0.22, y - u * 0.24, x + u * 0.20, y - u * 0.07);
    sail.line_to(x + u * 0.015, y - u * 0.07);
    sail.close();
    s.fill(sail.finish(), Shader::SolidColor(ink(0xF9F1E4FF)));
    s.line(
        (x - u * 0.22, y - u * 0.03),
        (x, y + u * 0.05),
        (x + u * 0.24, y - u * 0.04),
        u * 0.045,
        dark,
    );
    s.line(
        (x - u * 0.17, y + u * 0.055),
        (x, y + u * 0.065),
        (x + u * 0.19, y + u * 0.05),
        u * 0.012,
        dark,
    );
    s.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn far(a: &RgbaImage, b: &RgbaImage) -> f64 {
        let sum: u64 = a
            .iter()
            .zip(b.iter())
            .map(|(a, b)| a.abs_diff(*b) as u64)
            .sum();
        sum as f64 / a.len() as f64
    }

    #[test]
    fn every_card_shows_its_subject_and_comes_round_without_a_jump() {
        let mut gallery = Gallery::new((1080, 1920), None).unwrap();
        let plain = gallery.render(&Sample::Effect(Fx::Tone)).unwrap()[0].clone();
        assert_eq!(plain.dimensions(), (90, 160));
        for &fx in Fx::ALL {
            let card = gallery.render(&Sample::Effect(fx)).unwrap();
            assert_eq!(card.len(), Gallery::FRAMES);
            let own_picture = matches!(fx, Fx::Mirror | Fx::SmoothSkin);
            let bare = if own_picture { &card[0] } else { &plain };
            let changed = far(&card[Gallery::STILL], bare);
            // Pimples are small, and only half of them go.
            let least = if fx == Fx::SmoothSkin { 0.05 } else { 0.3 };
            assert!(changed > least, "{fx:?} shows nothing: {changed}");
        }
        for &kind in TransitionKind::ALL {
            let card = gallery.render(&Sample::Transition(kind)).unwrap();
            assert!(
                far(&card[0], &plain) < 1.0,
                "{kind:?} starts on the first picture"
            );
            assert!(
                far(&card[6], &plain) > 20.0,
                "{kind:?} gets to the second one"
            );
            let steps: Vec<f64> = (0..12)
                .map(|i| far(&card[i], &card[(i + 1) % 12]))
                .collect();
            assert!(steps[11] <= 1.0 + steps[..11].iter().fold(0.0, |a: f64, b| a.max(*b)));
        }
        let clips = Anim::ALL.iter().filter(|anim| **anim != Anim::None);
        let loops = LoopAnim::ALL.iter().filter(|kind| **kind != LoopAnim::None);
        for sample in [Sample::Text(Anim::Pop), Sample::Text(Anim::SlideUp)]
            .into_iter()
            .chain(clips.map(|anim| Sample::Clip(*anim)))
            .chain(loops.map(|kind| Sample::ClipLoop(*kind)))
        {
            let card = gallery.render(&sample).unwrap();
            let most = card.iter().map(|frame| far(&card[0], frame));
            assert!(most.fold(0.0, f64::max) > 1.0, "{sample:?} moves");
        }
    }

    #[test]
    fn a_card_uses_the_persons_own_frame_in_the_shape_of_the_edit() {
        let own = RgbaImage::from_pixel(64, 36, image::Rgba([10, 200, 30, 255]));
        let mut gallery = Gallery::new((1920, 1080), Some(&own)).unwrap();
        let card = gallery
            .render(&Sample::Transition(TransitionKind::SlideLeft))
            .unwrap();
        assert_eq!(card[0].dimensions(), (160, 90));
        assert_eq!(card[0].get_pixel(80, 45).0, [10, 200, 30, 255]);
    }
}
