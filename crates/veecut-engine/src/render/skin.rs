//! Smooth skin: evens out what lies between the pores and the form of a face, on skin only.
//!
//! The work is done on a picture about 300 pixels wide, and what changes there is added to the
//! full one, so its finest detail stays as it is. Sizes follow the face, or the picture where no
//! face is known, so a small preview and a large export look alike. Everything fades in and out:
//! a limit that switches on and off would flicker from frame to frame.
//!
//! The smoothing is a guided filter (He, Sun and Tang, "Guided Image Filtering", 2010) whose means
//! are taken over skin alone. Written from the paper.

use image::RgbaImage;

use crate::graphics::transformed_region;
use crate::project::{AssetKind, Clip, Fx, Item, Project, Rect, TrackKind};

use super::compose::frame_px;
use super::decode::canvas_rect;
use super::fx::{par_row_pairs, par_rows, smoothstep};
use super::layer::affine;
use super::math::pose_at;

type Quad = [f32; 4];
type Pair = [f32; 2];

/// Where faces are in a picture, in fractions of it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Faces {
    /// From the forehead to below the mouth, as the detector gives them, and how sure it is that
    /// the face is there now, 0 to 1.
    list: [(Rect, f32); 8],
    count: usize,
    /// Whether something else is in the picture that nobody has looked for faces in.
    strangers: bool,
}

impl Default for Faces {
    fn default() -> Self {
        Self {
            list: [(Rect::FULL, 0.0); 8],
            count: 0,
            strangers: false,
        }
    }
}

impl Faces {
    fn push(&mut self, face: Rect, sure: f32) {
        if sure > 0.0 && face.w > 0.0 && face.h > 0.0 && self.count < self.list.len() {
            self.list[self.count] = (face, sure);
            self.count += 1;
        }
    }

    fn iter(&self) -> impl Iterator<Item = &(Rect, f32)> {
        self.list[..self.count].iter()
    }

    /// How much the faces say where skin is. The rest goes by colour alone.
    fn sure(&self) -> f32 {
        if self.strangers {
            return 0.0;
        }
        self.iter().map(|(_, sure)| sure).sum::<f32>().min(1.0)
    }

    /// The faces on the `size` layer of a clip `t` seconds into the edit.
    pub fn on_clip(project: &Project, item: &Item, clip: &Clip, t: f64, size: (u32, u32)) -> Faces {
        let mut faces = Faces::default();
        if smooths(item) {
            seen(project, item, clip, t, size, |face, sure| {
                faces.push(face, sure)
            });
        }
        faces
    }

    /// The faces in the part `(x, y, w, h)` of the `size` canvas at `t`, for what `item` changes
    /// there.
    pub fn on_canvas(
        project: &Project,
        item: &Item,
        t: f64,
        size: (u32, u32),
        (x, y, w, h): (i32, i32, u32, u32),
    ) -> Faces {
        let mut faces = Faces::default();
        if !smooths(item) {
            return faces;
        }
        // The effect gets the part of its frame that is on the canvas.
        let (x0, y0) = (x.max(0) as f32, y.max(0) as f32);
        let x1 = (x as f32 + w as f32).min(size.0 as f32);
        let y1 = (y as f32 + h as f32).min(size.1 as f32);
        if x1 <= x0 || y1 <= y0 {
            return faces;
        }
        for track in project.tracks.iter().filter(|track| !track.hidden) {
            if !matches!(track.kind, TrackKind::Main | TrackKind::Overlay) {
                continue;
            }
            for item in track.items.iter().filter(|item| item.contains(t)) {
                let Some(clip) = item.clip() else { continue };
                let frame = clip.frame.filter(|_| track.kind == TrackKind::Overlay);
                let (left, top, w, h) = frame_px(frame, size.0, size.1);
                let place = (left as f32, top as f32, w as f32, h as f32);
                let at = affine(
                    place,
                    size,
                    item.motion.as_ref(),
                    pose_at(item, t - item.start),
                );
                let known = seen(project, item, clip, t, (w, h), |face, sure| {
                    let face = Rect {
                        x: face.x * w as f32,
                        y: face.y * h as f32,
                        w: face.w * w as f32,
                        h: face.h * h as f32,
                    };
                    if let Some(on) = transformed_region(face, at) {
                        let part = Rect {
                            x: (on.x - x0) / (x1 - x0),
                            y: (on.y - y0) / (y1 - y0),
                            w: on.w / (x1 - x0),
                            h: on.h / (y1 - y0),
                        };
                        faces.push(part, sure);
                    }
                });
                // A logo or a sticker in a corner does not count.
                faces.strangers |= !known && frame.is_none();
            }
        }
        faces
    }
}

fn smooths(item: &Item) -> bool {
    (item.effects.iter()).any(|effect| effect.fx == Fx::SmoothSkin && effect.amount > 0.0)
}

/// Calls `face` with where the face of a clip is at `t` on its `size` layer, and how sure that is.
/// False when nobody has looked for faces in this footage.
fn seen(
    project: &Project,
    item: &Item,
    clip: &Clip,
    t: f64,
    size: (u32, u32),
    mut face: impl FnMut(Rect, f32),
) -> bool {
    /// Source seconds a sample speaks for on each side of it, and how long it takes to fade.
    const HOLD: f64 = 1.0;
    const FADE: f64 = 0.5;
    let samples = project.faces.get(&clip.asset).filter(|s| !s.is_empty());
    let (Some(samples), Some(asset)) = (samples, project.asset(&clip.asset)) else {
        return false;
    };
    if asset.width == 0 || asset.height == 0 {
        return false;
    }
    let local = t - item.start;
    let source = clip.src_in + local * clip.speed;
    let mut put = |x: f32, y: f32, w: f32, h: f32, sure: f64| {
        let (place, source) = (Rect { x, y, w, h }, (asset.width, asset.height));
        let on = canvas_rect(clip, source, size, local, item.duration, place);
        face(on, sure as f32);
    };
    if asset.kind == AssetKind::Image {
        let s = &samples[0];
        put(s.x, s.y, s.w, s.h, 1.0);
        return true;
    }
    // Long footage has samples further apart.
    let steps = samples.windows(2).map(|s| s[1].t - s[0].t);
    let step = steps.fold(8.0, f64::min) * 0.75;
    let hold = if samples.len() > 1 {
        step.max(HOLD)
    } else {
        HOLD
    };
    let next = samples.partition_point(|s| s.t < source);
    let (before, after) = (next.checked_sub(1).map(|i| &samples[i]), samples.get(next));
    if let (Some(a), Some(b)) = (before, after)
        && b.t - a.t <= 2.0 * hold
    {
        let way = (source - a.t) / (b.t - a.t);
        let far = |a: f32, b: f32, size: f32| (a - b).abs() > 0.8 * size;
        if far(a.x, b.x, a.w.max(b.w)) || far(a.y, b.y, a.h.max(b.h)) {
            // Somebody else.
            put(a.x, a.y, a.w, a.h, 1.0 - way);
            put(b.x, b.y, b.w, b.h, way);
        } else {
            let between = |a: f32, b: f32| a + (b - a) * way as f32;
            let (x, y) = (between(a.x, b.x), between(a.y, b.y));
            put(x, y, between(a.w, b.w), between(a.h, b.h), 1.0);
        }
    } else {
        for s in [before, after].into_iter().flatten() {
            let sure = (hold + FADE - (s.t - source).abs()) / FADE;
            put(s.x, s.y, s.w, s.h, sure.clamp(0.0, 1.0));
        }
    }
    true
}

/// What the effect keeps from frame to frame.
#[derive(Default)]
pub(super) struct Planes {
    /// The picture at working size, with how solid it is in the last lane.
    small: Vec<Quad>,
    /// The same over an area larger than a pimple; then means over skin.
    mean: Vec<Quad>,
    toward: Vec<Quad>,
    spare: Vec<Quad>,
    pair: Vec<Pair>,
    pair_spare: Vec<Pair>,
    /// How much of each pixel is skin.
    mask: Vec<f32>,
    contrast: Vec<f32>,
}

/// An ellipse that fades out over `soft` of its radii on both sides of its edge.
#[derive(Clone, Copy, Default)]
struct Oval {
    x: f32,
    y: f32,
    across: f32,
    down: f32,
    soft: f32,
}

impl Oval {
    /// In the middle of a face, `down` of its height from its top, with radii in face sizes.
    fn on(face: &Rect, down: f32, radii: (f32, f32), soft: f32) -> Oval {
        Oval {
            x: face.x + face.w * 0.5,
            y: face.y + face.h * down,
            across: 1.0 / (face.w * radii.0),
            down: 1.0 / (face.h * radii.1),
            soft,
        }
    }

    #[inline]
    fn at(&self, column: usize, row: usize) -> f32 {
        let dx = (column as f32 + 0.5 - self.x) * self.across;
        let dy = (row as f32 + 0.5 - self.y) * self.down;
        ramp((dx * dx + dy * dy).sqrt(), 1.0 + self.soft, 1.0 - self.soft)
    }
}

/// 0 at `from`, 1 at `to`, without a corner at either end.
#[inline]
fn ramp(v: f32, from: f32, to: f32) -> f32 {
    smoothstep((v - from) / (to - from))
}

#[inline]
fn light(p: &[f32]) -> f32 {
    p[0] * 0.299 + p[1] * 0.587 + p[2] * 0.114
}

/// Two numbers that stay about the same when the light on a colour gets brighter or darker: red
/// against green and green against blue.
#[inline]
fn tint(p: &Quad) -> (f32, f32) {
    let against = |a: f32, b: f32| (a - b) / (a + b + 16.0);
    (against(p[0], p[1]), against(p[1], p[2]))
}

/// How much a colour is one that skin has in ordinary light, from the palest to the darkest.
fn usual_skin(red: f32, yellow: f32, y: f32) -> f32 {
    ramp(red, 0.015, 0.055)
        * ramp(red, 0.36, 0.27)
        * ramp(yellow, -0.09, -0.03)
        * ramp(yellow, 0.38, 0.27)
        // Sand, brass and leaves are yellow without being red.
        * ramp(yellow - 1.5 * red, 0.12, 0.04)
        * ramp(y, 14.0, 34.0)
}

/// The colour of one person's skin in the light they are in.
struct Own {
    red: f32,
    yellow: f32,
    y: f32,
    /// How dark it is in this picture, 0 to 1.
    dark: f32,
}

impl Own {
    /// From the middle of the faces, where skin outvotes hair, eyes and lips.
    fn of(soft: &[Quad], (w, h): (usize, usize), faces: &[(Rect, f32)]) -> Option<Own> {
        let mut own: Option<Own> = None;
        for _ in 0..4 {
            let mut sums = Quad::default();
            for (face, sure) in faces {
                let middle = Oval::on(face, 0.66, (0.36, 0.38), 0.3);
                let side = |from: f32, len: f32, n: usize| {
                    let end = (from + len).max(0.0) as usize;
                    from.max(0.0) as usize..end.min(n)
                };
                for row in side(face.y, face.h, h).step_by(3) {
                    for column in side(face.x, face.w, w).step_by(3) {
                        let p = &soft[row * w + column];
                        let ((red, yellow), y) = (tint(p), light(p));
                        let mut much = sure * middle.at(column, row) * ramp(y, 14.0, 40.0);
                        if let Some(own) = &own {
                            let (a, b) = ((red - own.red) / 0.06, (yellow - own.yellow) / 0.06);
                            much /= (1.0 + a * a + b * b).powi(2);
                        }
                        for (sum, v) in sums.iter_mut().zip([red, yellow, y, 1.0]) {
                            *sum += v * much;
                        }
                    }
                }
            }
            let [red, yellow, y, much] = sums;
            if much < 1.0 {
                return None;
            }
            own = Some(Own {
                // No skin is further out than this, in any light or filter.
                red: (red / much).clamp(-0.03, 0.36),
                yellow: (yellow / much).clamp(-0.14, 0.40),
                y: y / much,
                dark: ramp(y / much, 130.0, 60.0),
            });
        }
        own
    }

    /// How much a colour is this skin, in light or shadow. Lips are redder.
    fn like(&self, red: f32, yellow: f32, y: f32) -> f32 {
        // Shine has the colour of the light, and dark skin shows more of it.
        let bright = y / self.y;
        let shine = ramp(bright, 0.95, 1.25);
        let (mut room, mut yellow_room) = (0.075, 0.075);
        if red < self.red {
            room += (0.02 + 0.08 * self.dark) * shine;
        }
        if yellow < self.yellow {
            yellow_room = 0.10 + (0.02 + 0.10 * self.dark) * shine;
        }
        let (a, b) = (
            (red - self.red) / room,
            (yellow - self.yellow) / yellow_room,
        );
        ramp((a * a + b * b).sqrt(), 1.6, 0.75)
            * ramp(red - self.red, 0.10, 0.05)
            * ramp(bright, 0.30, 0.55)
            // Whiter than this skin gets: a shirt.
            * ramp(bright, 1.7 + 1.1 * self.dark, 1.45 + 0.65 * self.dark)
    }
}

/// Evens out the skin in a straight-alpha picture.
pub(super) fn smooth(img: &mut RgbaImage, amount: f32, faces: &Faces, work: &mut Planes) {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let across = ((w * h) as f32).sqrt();
    let n = (across / 288.0).round().max(1.0) as usize;
    if w / n < 8 || h / n < 8 {
        return;
    }
    let Planes {
        small,
        mean,
        toward,
        spare,
        pair,
        pair_spare,
        mask,
        contrast,
    } = work;

    // From here on in pixels of the small picture.
    let scale = |face: &Rect| Rect {
        x: face.x * w as f32 / n as f32,
        y: face.y * h as f32 / n as f32,
        w: face.w * w as f32 / n as f32,
        h: face.h * h as f32 / n as f32,
    };
    let mut list = faces.list;
    let list = &mut list[..faces.count];
    let (mut size, mut much) = (0.0, 0.0f32);
    for (face, sure) in &mut *list {
        *face = scale(face);
        size += face.h * *sure;
        much += *sure;
    }
    // The height of a face box, or what it often is in a video of somebody.
    let usual = across * 0.29 / n as f32;
    let size = if much > 0.0 {
        usual + (size / much - usual) * much.min(1.0)
    } else {
        usual
    };
    let size = size.max(8.0);
    let elsewhere = 1.0 - faces.sure();

    // Only the part around the faces when nothing else can be skin.
    let (mut left, mut top, mut right, mut bottom) = (0, 0, w / n, h / n);
    if elsewhere == 0.0 {
        let around = |side: fn(&Rect) -> f32| list.iter().map(move |(face, _)| side(face));
        let edge = size * 0.1;
        let first = |v: f32| (v - edge).max(0.0) as usize;
        let last = |v: f32| (v + edge).max(0.0) as usize;
        left = first(around(|f| f.x - f.w * 0.15).fold(f32::MAX, f32::min));
        top = first(around(|f| f.y - f.h * 0.31).fold(f32::MAX, f32::min));
        right = right.min(last(around(|f| f.x + f.w * 1.15).fold(0.0, f32::max)));
        bottom = bottom.min(last(around(|f| f.y + f.h * 2.08).fold(0.0, f32::max)));
        if right < left + 8 || bottom < top + 8 {
            return;
        }
        for (face, _) in &mut *list {
            (face.x, face.y) = (face.x - left as f32, face.y - top as f32);
        }
    }
    let (pw, ph) = (right - left, bottom - top);
    let area = pw * ph;
    for plane in [&mut *small, &mut *mean, &mut *toward, &mut *spare] {
        plane.resize(area, Quad::default());
    }
    pair.resize(area, Pair::default());
    pair_spare.resize(area, Pair::default());
    mask.resize(area, 0.0);
    contrast.resize(area, 0.0);

    shrink(img, w, n, (left, top), small, pw);
    // Pores are finer than this and stay, whatever the size of the face. Making the picture small
    // and large again has softened it by some of that already.
    let fine = 0.005 * size;
    let softened = (1.0 - 1.0 / (n * n) as f32) / 12.0 + 1.0 / 6.0;
    let more = (fine * fine - softened).max(0.0).sqrt();
    soften(small, spare, pw, more, |_, _| {});

    // Which colours are skin, judged over an area larger than a pimple.
    soften(mean, spare, pw, 0.015 * size, |i, out| *out = small[i]);
    let own = Own::of(mean, (pw, ph), list);
    soften(pair, pair_spare, pw, 0.043 * size, |i, out| {
        let [r, g, ..] = small[i];
        *out = [r - g, r + g];
    });
    let mut places = [(Oval::default(), Oval::default(), 0.0f32); 8];
    for (place, (face, sure)) in places.iter_mut().zip(&*list) {
        *place = (
            Oval::on(face, 0.62, (0.52, 0.74), 0.25),
            Oval::on(face, 1.40, (0.40, 0.52), 0.3),
            *sure,
        );
    }
    let places = &places[..list.len()];
    each(mask, pw, |i, out| {
        let p = &mean[i];
        let ((red, yellow), y) = (tint(p), light(p));
        let mut skin = 0.0f32;
        if elsewhere > 0.0 {
            skin = elsewhere * usual_skin(red, yellow, y);
        }
        let (column, row) = (i % pw, i / pw);
        let near = places.iter().fold(0.0f32, |near, (head, neck, sure)| {
            near + sure * head.at(column, row).max(neck.at(column, row))
        });
        if near > 0.0 {
            let like = match &own {
                // A small red spot is a pimple. Lips are red all around.
                Some(own) => {
                    let around = pair[i][0] / (pair[i][1] + 16.0);
                    own.like(red.min(around.max(own.red)), yellow, y)
                }
                None => usual_skin(red, yellow, y),
            };
            skin = skin.max(near.min(1.0) * like);
        }
        *out = skin * p[3];
    });

    // Eyes, brows, lips, hair and glasses have more contrast in a small space than skin does, and
    // most of them are darker than the skin around them.
    blur(pair, pair_spare, pw, 0.014 * size, 1, |i, out| {
        let y = light(&small[i]);
        *out = [y, y * y];
    });
    each(contrast, pw, |i, out| {
        let [y, square] = pair[i];
        *out = (square - y * y).max(0.0).sqrt() / (y + 40.0);
    });
    blur(pair, pair_spare, pw, 0.10 * size, 2, |i, out| {
        *out = [light(&small[i]) * mask[i], mask[i]];
    });
    each(mask, pw, |i, out| {
        let around = pair[i][0] / (pair[i][1] + 0.001);
        // Going by colour alone, wood and leather keep more of their relief.
        let room = (1.0 + 0.3 * ramp(around, 130.0, 60.0)) * (1.0 - 0.35 * elsewhere);
        *out *= ramp(contrast[i] / room, 0.115, 0.05)
            * ramp(light(&small[i]) / (around + 1.0), 0.62, 0.85);
    });
    soften(pair, pair_spare, pw, 0.009 * size, |i, out| {
        *out = [mask[i], 0.0]
    });
    each(mask, pw, |i, out| *out = pair[i][0]);

    // Blotches and pimples: toward the mean of the skin around, less where the light changes.
    let weight = |i: usize| mask[i] * mask[i] + 0.001;
    let around = 0.034 * size;
    blur(mean, spare, pw, around, 1, |i, out| {
        let ([r, g, b, _], k) = (small[i], weight(i));
        *out = [r * k, g * k, b * k, k];
    });
    blur(pair, pair_spare, pw, around, 1, |i, out| {
        let y = light(&small[i]);
        *out = [y * y * weight(i), 0.0];
    });
    blur(toward, spare, pw, around, 1, |i, out| {
        let [r, g, b, all] = mean[i];
        let y = light(&mean[i]) / all;
        let uneven = (pair[i][0] / all - y * y).max(0.0);
        let keep = uneven / (uneven + 13.0 * 13.0);
        let (k, other) = (weight(i), (1.0 - keep) / all);
        *out = [r * other * k, g * other * k, b * other * k, keep * k];
    });
    each(toward, pw, |i, out| {
        let (p, all, keep) = (&small[i], mean[i][3], out[3]);
        let even: Quad = std::array::from_fn(|c| (p[c] * keep + out[c]) / all);
        *out = [even[0] - p[0], even[1] - p[1], even[2] - p[2], light(&even)];
    });

    // Shine and small shadows: the same once more over a larger area, brightness only.
    let around = 0.07 * size;
    blur(mean, spare, pw, around, 1, |i, out| {
        let (y, k) = (toward[i][3], weight(i));
        *out = [y * k, y * y * k, k, 0.0];
    });
    blur(pair, pair_spare, pw, around, 1, |i, out| {
        let [y, square, all, _] = mean[i];
        let y = y / all;
        let uneven = (square / all - y * y).max(0.0);
        let keep = uneven / (uneven + 12.0 * 12.0);
        *out = [keep * weight(i), y * (1.0 - keep) * weight(i)];
    });

    let much = 1.0 - (1.0 - amount).powf(1.5);
    each(toward, pw, |i, out| {
        let [r, g, b, y] = *out;
        let change = light(out);
        let even = (pair[i][0] * y + pair[i][1]) / mean[i][2];
        let lift = much * gentle(change) + 0.45 * amount * gentle(even - y);
        *out = [r, g, b, change].map(|v| (much * gentle(v - change) + lift) * mask[i]);
    });
    add(img, w, n, (left, top), toward, (pw, ph));
}

/// A change that gets smaller again when it is large: a mole or a lash is no blotch.
#[inline]
fn gentle(change: f32) -> f32 {
    change / (1.0 + (change / 20.0).powi(4))
}

/// Sets every element, a row of `w` at a time on several threads. `f` gets its index.
fn each<T: Send>(plane: &mut [T], w: usize, f: impl Fn(usize, &mut T) + Sync) {
    par_rows(plane, w, |first, band| {
        for (i, out) in band.iter_mut().enumerate() {
            f(first * w + i, out);
        }
    });
}

/// The mean colour of `n` x `n` blocks, with how solid they are in the last lane. See-through
/// pixels do not lend their colour. `out` starts at block `(left, top)` and is `pw` wide.
fn shrink(px: &[u8], w: usize, n: usize, (left, top): (usize, usize), out: &mut [Quad], pw: usize) {
    let full = (255 * n * n) as f32;
    par_rows(out, pw, |first, band| {
        for (k, row) in band.chunks_exact_mut(pw).enumerate() {
            let y = (top + first + k) * n;
            for (x, out) in row.iter_mut().enumerate() {
                let mut sums = [0u32; 4];
                for line in y..y + n {
                    let from = (line * w + (left + x) * n) * 4;
                    for p in px[from..from + n * 4].as_chunks::<4>().0 {
                        let a = u32::from(p[3]);
                        for c in 0..3 {
                            sums[c] += u32::from(p[c]) * a;
                        }
                        sums[3] += a;
                    }
                }
                let a = sums[3].max(1) as f32;
                let [r, g, b, all] = sums.map(|v| v as f32);
                *out = [r / a, g / a, b / a, all / full];
            }
        }
    });
}

/// Adds a small picture of changes to the full one, without steps between its pixels.
fn add(
    px: &mut [u8],
    w: usize,
    n: usize,
    (left, top): (usize, usize),
    change: &[Quad],
    (pw, ph): (usize, usize),
) {
    let step = 1.0 / n as f32;
    let place = |i: usize, from: usize, len: usize| {
        let at = ((i as f32 + 0.5) * step - 0.5 - from as f32).clamp(0.0, (len - 1) as f32);
        (at as usize, at.fract())
    };
    // The few pixels past the last whole block belong to it.
    let end = |from: usize, len: usize, full: usize| match (from + len) * n {
        end if end + n > full => full,
        end => end,
    };
    let (rows, columns) = (px.len() / (w * 4), left * n..end(left, pw, w));
    let first_row = top * n;
    let px = &mut px[first_row * w * 4..end(top, ph, rows) * w * 4];
    par_rows(px, w * 4, |first, band| {
        for (k, line) in band.chunks_exact_mut(w * 4).enumerate() {
            let (y, down) = place(first_row + first + k, top, ph);
            let upper = &change[y * pw..][..pw];
            let lower = &change[(y + 1).min(ph - 1) * pw..][..pw];
            let at = |x: usize| -> Quad {
                let x = x.min(pw - 1);
                std::array::from_fn(|c| upper[x][c] + (lower[x][c] - upper[x][c]) * down)
            };
            let (mut here, mut from, mut slope) = (usize::MAX, Quad::default(), Quad::default());
            let line = &mut line.as_chunks_mut::<4>().0[columns.clone()];
            for (x, p) in line.iter_mut().enumerate() {
                let (x, along) = place(columns.start + x, left, pw);
                if x != here {
                    (here, from) = (x, at(x));
                    let next = at(x + 1);
                    slope = std::array::from_fn(|c| next[c] - from[c]);
                }
                for c in 0..3 {
                    p[c] = (f32::from(p[c]) + from[c] + slope[c] * along + 0.5) as u8;
                }
            }
        }
    });
}

/// Sets every element and blurs the plane by `spread` pixels, close to a Gaussian.
fn soften<const N: usize>(
    plane: &mut [[f32; N]],
    spare: &mut [[f32; N]],
    w: usize,
    spread: f32,
    fill: impl Fn(usize, &mut [f32; N]) + Sync,
) {
    let r = ((6.0 * spread * spread + 1.0).sqrt() - 1.0) * 0.5;
    blur(plane, spare, w, r, 2, fill);
}

/// Sets every element, then once or `times` 2 takes the mean over `2 r + 1` pixels each way, where
/// `r` need not be whole. Pixels at the edge repeat.
fn blur<const N: usize>(
    plane: &mut [[f32; N]],
    spare: &mut [[f32; N]],
    w: usize,
    r: f32,
    times: usize,
    fill: impl Fn(usize, &mut [f32; N]) + Sync,
) {
    if r < 0.02 {
        return each(plane, w, fill);
    }
    par_row_pairs(plane, spare, w, |first, plane, spare| {
        let rows = plane.chunks_exact_mut(w).zip(spare.chunks_exact_mut(w));
        for (k, (row, other)) in rows.enumerate() {
            for (x, p) in row.iter_mut().enumerate() {
                fill((first + k) * w + x, p);
            }
            across(row, other, r);
            if times == 2 {
                across(other, row, r);
            }
        }
    });
    if times == 2 {
        down(plane, spare, w, r);
    }
    down(spare, plane, w, r);
}

#[inline]
fn inside(i: isize, n: usize) -> usize {
    i.clamp(0, n as isize - 1) as usize
}

fn across<const N: usize>(row: &[[f32; N]], out: &mut [[f32; N]], r: f32) {
    let (reach, part, all) = (r as isize, r.fract(), 1.0 / (2.0 * r + 1.0));
    let at = |x: isize| &row[inside(x, row.len())];
    let mut sum = [0.0f32; N];
    for x in -reach..=reach {
        let p = at(x);
        for c in 0..N {
            sum[c] += p[c];
        }
    }
    for (x, out) in out.iter_mut().enumerate() {
        let x = x as isize;
        let (before, after, oldest) = (at(x - reach - 1), at(x + reach + 1), at(x - reach));
        for c in 0..N {
            out[c] = (sum[c] + (before[c] + after[c]) * part) * all;
            sum[c] += after[c] - oldest[c];
        }
    }
}

fn down<const N: usize>(src: &[[f32; N]], out: &mut [[f32; N]], w: usize, r: f32) {
    let h = src.len() / w;
    let (reach, part, all) = (r as isize, r.fract(), 1.0 / (2.0 * r + 1.0));
    par_rows(out, w, |first, band| {
        // A few columns at a time, so that their sums stay in reach.
        const WIDE: usize = 16;
        let first = first as isize;
        let rows = band.len() / w;
        for left in (0..w).step_by(WIDE) {
            let wide = WIDE.min(w - left);
            let row = |y: isize| &src[inside(y, h) * w + left..][..wide];
            let mut sums = [[0.0f32; N]; WIDE];
            for y in first - reach..=first + reach {
                for (sum, p) in sums.iter_mut().zip(row(y)) {
                    for c in 0..N {
                        sum[c] += p[c];
                    }
                }
            }
            for k in 0..rows {
                let y = first + k as isize;
                let (before, after, oldest) =
                    (row(y - reach - 1), row(y + reach + 1), row(y - reach));
                let out = &mut band[k * w + left..][..wide];
                for i in 0..wide {
                    for c in 0..N {
                        out[i][c] = (sums[i][c] + (before[i][c] + after[i][c]) * part) * all;
                        sums[i][c] += after[i][c] - oldest[i][c];
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{
        Asset, AssetKind, AssetRole, Canvas, Effect, FaceSample, ItemBody, VideoKind,
    };
    use image::Rgba;

    /// Where the face of [`portrait`] is.
    const FACE: Rect = Rect {
        x: 0.35,
        y: 0.25,
        w: 0.30,
        h: 0.30,
    };

    /// A face with spots and two eyes under dark hair, in a checkered shirt, beside a wall that has
    /// the colour and the spots of the skin.
    fn portrait(h: u32, skin: [u8; 3], pores: bool) -> RgbaImage {
        RgbaImage::from_fn(h, h, |x, y| {
            let (u, v) = ((x as f32 + 0.5) / h as f32, (y as f32 + 0.5) / h as f32);
            let oval = |cx: f32, cy: f32, rx: f32, ry: f32| {
                ((u - cx) / rx).powi(2) + ((v - cy) / ry).powi(2) < 1.0
            };
            let check = ((u * 50.0) as u32 + (v * 50.0) as u32).is_multiple_of(2);
            let eye = oval(0.44, 0.31, 0.02, 0.01) || oval(0.56, 0.31, 0.02, 0.01);
            let mut p = match () {
                () if eye => [28.0, 22.0, 20.0],
                () if v > 0.62 && check => [205.0, 96.0, 60.0],
                () if v > 0.62 => [70.0, 88.0, 130.0],
                () if u < 0.2 || oval(0.5, 0.4, 0.15, 0.2) => {
                    let wave = |v: f32| (v * 40.0 * std::f32::consts::TAU).sin();
                    let spot = 1.0 + 0.08 * wave(u) * wave(v);
                    let pore = if pores && (x + y) % 2 == 0 { 3.0 } else { 0.0 };
                    skin.map(|c| f32::from(c) * spot + pore)
                }
                () => [30.0, 24.0, 22.0],
            };
            if pores && !eye {
                p[2] += ((x * 7 + y * 3) % 3) as f32;
            }
            let [r, g, b] = p.map(|c| c.clamp(0.0, 255.0) as u8);
            Rgba([r, g, b, 255])
        })
    }

    fn known() -> Faces {
        let mut faces = Faces::default();
        faces.push(FACE, 1.0);
        faces
    }

    fn smoothed(img: &RgbaImage, amount: f32, faces: &Faces) -> RgbaImage {
        let mut img = img.clone();
        smooth(&mut img, amount, faces, &mut Planes::default());
        img
    }

    /// The part `x`, `y` (each from, to, in fractions) of a picture.
    fn part(img: &RgbaImage, x: (f32, f32), y: (f32, f32)) -> RgbaImage {
        let at = |v: f32| (v * img.height() as f32) as u32;
        let (w, h) = (at(x.1) - at(x.0), at(y.1) - at(y.0));
        image::imageops::crop_imm(img, at(x.0), at(y.0), w, h).to_image()
    }

    fn cheeks(img: &RgbaImage) -> RgbaImage {
        part(img, (0.425, 0.575), (0.375, 0.525))
    }

    /// How uneven a part is over areas larger than a pore, how much the pores in it stand out, and
    /// its mean colour.
    fn measure(img: &RgbaImage) -> (f32, f32, [f32; 3]) {
        let (w, h) = (img.width() / 4, img.height() / 4);
        let soft = image::imageops::thumbnail(img, w, h);
        let n = (w * h) as f32;
        let mean = |img: &RgbaImage, c: usize| {
            let sum: f32 = img.pixels().map(|p| f32::from(p[c])).sum();
            sum / (img.width() * img.height()) as f32
        };
        let level = mean(&soft, 1);
        let uneven: f32 = (soft.pixels())
            .map(|p| (f32::from(p[1]) - level).powi(2))
            .sum();
        let pores: f32 = (0..img.width() - 1)
            .flat_map(|x| (0..img.height()).map(move |y| (x, y)))
            .map(|(x, y)| {
                let (a, b) = (img.get_pixel(x, y)[1], img.get_pixel(x + 1, y)[1]);
                f32::from(a.abs_diff(b))
            })
            .sum();
        (
            (uneven / n).sqrt(),
            pores / (img.width() * img.height()) as f32,
            [mean(img, 0), mean(img, 1), mean(img, 2)],
        )
    }

    fn largest(a: &RgbaImage, b: &RgbaImage) -> u8 {
        let pairs = a.as_raw().iter().zip(b.as_raw());
        pairs.map(|(a, b)| a.abs_diff(*b)).max().unwrap()
    }

    #[test]
    fn every_skin_evens_out_and_what_is_not_skin_stays() {
        for skin in [
            [240, 208, 190],
            [172, 120, 88],
            [92, 62, 48],
            // Dark skin in the light of a window.
            [70, 60, 62],
        ] {
            let before = portrait(900, skin, true);
            for faces in [known(), Faces::default()] {
                let what = format!("{skin:?}, {} faces", faces.count);
                let after = smoothed(&before, 1.0, &faces);
                let (rough, pores, color) = measure(&cheeks(&before));
                let (even, left, now) = measure(&cheeks(&after));
                assert!(even < 0.6 * rough, "{what}: {rough} became {even}");
                assert!(left > 0.9 * pores, "{what}: pores {pores} became {left}");
                for c in 0..3 {
                    assert!((color[c] - now[c]).abs() < 1.0, "{what}: {color:?} {now:?}");
                }
                let half = measure(&cheeks(&smoothed(&before, 0.5, &faces))).0;
                assert!(even < half && half < rough, "{what}: {even} {half} {rough}");
                for (name, x, y) in [
                    ("the shirt", (0.0, 1.0), (0.65, 1.0)),
                    ("the hair", (0.24, 0.33), (0.0, 0.6)),
                    ("an eye", (0.43, 0.45), (0.305, 0.315)),
                ] {
                    let off = largest(&part(&before, x, y), &part(&after, x, y));
                    assert!(off <= 3, "{what}: {name} changed by {off}");
                }
                if faces.count > 0 {
                    let wall = |img| part(img, (0.0, 0.2), (0.0, 0.6));
                    assert_eq!(wall(&before), wall(&after), "{what}: the wall");
                }
            }
        }
    }

    #[test]
    fn a_small_preview_shows_what_a_large_export_does() {
        let change = |h: u32, faces: &Faces| {
            let before = portrait(h, [172, 120, 88], false);
            let after = smoothed(&before, 1.0, faces);
            let small = |img: &RgbaImage| {
                let img = cheeks(img);
                image::imageops::thumbnail(&img, 36, 36)
            };
            let (before, after) = (small(&before), small(&after));
            let pairs = before.as_raw().iter().zip(after.as_raw().iter());
            let change: Vec<f32> = pairs.map(|(a, b)| f32::from(*b) - f32::from(*a)).collect();
            change
        };
        for faces in [known(), Faces::default()] {
            let (small, large) = (change(480, &faces), change(1920, &faces));
            let n = small.len() as f32;
            let much = large.iter().map(|v| v.abs()).sum::<f32>() / n;
            let off = small.iter().zip(&large).map(|(a, b)| (a - b).abs());
            let off = off.sum::<f32>() / n;
            assert!(much > 0.8 && off < 0.25 * much, "{off} of {much}");
        }
    }

    #[test]
    fn nothing_jumps_when_a_face_is_lost_or_somebody_else_is_seen() {
        let img = portrait(300, [172, 120, 88], false);
        let mut p = Project::new("face", VideoKind::default(), Canvas::new(300, 300));
        p.assets.push(Asset {
            id: "a".into(),
            path: "a.mp4".into(),
            kind: AssetKind::Video,
            role: AssetRole::Source,
            duration: 9.0,
            width: 300,
            height: 300,
            fps: 30.0,
            has_audio: false,
        });
        let sample = |t: f64, x: f32, h: f32| FaceSample {
            t,
            x,
            y: FACE.y,
            w: h,
            h,
        };
        let seen = [0.0, 0.5, 1.0, 4.0, 4.5, 5.0];
        let mut samples: Vec<FaceSample> = seen.map(|t| sample(t, FACE.x, FACE.h)).into();
        samples.extend([5.5, 6.0].map(|t| sample(t, 0.02, 0.2)));
        p.faces.insert("a".into(), samples);
        let mut item = Item::new("c", 0.0, 9.0, ItemBody::Clip(Clip::new("a", 0.0)));
        item.effects.push(Effect {
            fx: Fx::SmoothSkin,
            amount: 1.0,
            size: 0.0,
            speed: 0.0,
            color: None,
            seed: 0,
        });
        let mut before: Option<RgbaImage> = None;
        let mut most = 0;
        for frame in 0..270 {
            let t = f64::from(frame) / 30.0;
            let faces = Faces::on_clip(&p, &item, item.clip().unwrap(), t, (300, 300));
            let now = smoothed(&img, 1.0, &faces);
            if let Some(before) = &before {
                let off = largest(before, &now);
                assert!(off <= 3, "{off} from one frame to the next at {t}");
            }
            most = most.max(largest(&img, &now));
            before = Some(now);
        }
        assert!(most > 5, "it did something: {most}");
    }
}
