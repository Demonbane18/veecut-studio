//! Transitions, item effects, masks and the helpers they share.
//!
//! Effect timings come from NextPhase Editor V1's published measurements (at 30 fps: flash 1
//! frame, negative 2 frames out and 2 in, datamosh 4, a 3x3 tile reveal 9, rack focus 9, a whip
//! over the last 4 frames at about x1.15, 1.30, 1.45, 1.83). The code is written fresh.
//! Timings and sizes follow published measurements in Jad M.H's (NextPhase AI) Arcade Motion
//! Graphics / Motion Graphics V3 skills; code written fresh.

use std::cell::RefCell;
use std::ops::Range;
use std::sync::LazyLock;

use image::RgbaImage;

use crate::project::{Color, Effect, Fx};

use super::effects;
use super::skin::{self, Faces};

/// Frame times drift by a few ulps; the compositor looks this far past them so a frame meant
/// to land on a cut is on it.
pub(crate) const EPS: f64 = 1e-6;

static THREADS: LazyLock<usize> = LazyLock::new(|| {
    std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .clamp(1, 8)
});

/// Runs `f(first_row, rows)` over bands of whole rows (`row_len` elements each) on up to 8
/// threads. Small buffers run on the calling thread.
pub(crate) fn par_rows<T: Send>(buf: &mut [T], row_len: usize, f: impl Fn(usize, &mut [T]) + Sync) {
    if row_len == 0 {
        return;
    }
    let rows = buf.len() / row_len;
    let buf = &mut buf[..rows * row_len];
    let threads = (*THREADS).min(rows / 32).max(1);
    if threads == 1 {
        f(0, buf);
        return;
    }
    let per = rows.div_ceil(threads);
    std::thread::scope(|s| {
        let mut bands = buf.chunks_mut(per * row_len).enumerate();
        let first = bands.next();
        for (i, band) in bands {
            let f = &f;
            s.spawn(move || f(i * per, band));
        }
        if let Some((_, band)) = first {
            f(0, band);
        }
    });
}

/// [`par_rows`] over two buffers of the same size at once.
pub(super) fn par_row_pairs<T: Send>(
    a: &mut [T],
    b: &mut [T],
    row_len: usize,
    f: impl Fn(usize, &mut [T], &mut [T]) + Sync,
) {
    let rows = a.len() / row_len;
    let per = rows.div_ceil((*THREADS).min(rows / 32).max(1));
    let f = &f;
    std::thread::scope(|s| {
        let size = per * row_len;
        let mut bands = a.chunks_mut(size).zip(b.chunks_mut(size)).enumerate();
        let first = bands.next();
        for (i, (a, b)) in bands {
            s.spawn(move || f(i * per, a, b));
        }
        if let Some((_, (a, b))) = first {
            f(0, a, b);
        }
    });
}

/// FNV-1a: a stable seed from an item id.
pub(crate) fn seed(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ b as u64).wrapping_mul(0x0100_0000_01b3)
    })
}

/// SplitMix64: small, deterministic, good enough for picking slices and pane orders.
pub(crate) struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed)
    }

    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// Uniform in `a..b`.
    pub fn range(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * ((self.next() >> 40) as f32 / (1u64 << 24) as f32)
    }

    /// Uniform in `0..n`.
    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

thread_local! {
    static ITEM_WORK: RefCell<Work> = RefCell::new(Work::new());
}

/// Effects work on straight RGBA. Use the canvas height for layer buffers smaller than the frame.
pub(crate) fn apply_effect(img: &mut RgbaImage, effect: &Effect, t: f64, fps: f64, item_id: &str) {
    apply_effect_at_height(img, img.height(), effect, t, fps, item_id);
}

pub(crate) fn apply_effect_at_height(
    img: &mut RgbaImage,
    canvas_h: u32,
    effect: &Effect,
    t: f64,
    fps: f64,
    item_id: &str,
) {
    let a = effect.amount.clamp(0.0, 1.0);
    if a == 0.0 || img.is_empty() {
        return;
    }
    let (w, h) = img.dimensions();
    let size = |default| {
        let fraction = if effect.size > 0.0 {
            effect.size
        } else {
            default
        };
        fraction.min(1.0) * canvas_h as f32
    };
    let random = || {
        let frame = (t * fps).round();
        let tick = if effect.speed > 0.0 {
            (frame * f64::from(effect.speed) / fps).floor()
        } else {
            frame
        } as u64;
        seed(item_id) ^ (u64::from(effect.seed) << 32) ^ tick.wrapping_mul(0x9e37_79b9_7f4a_7c15)
    };
    match effect.fx {
        Fx::Blur => ITEM_WORK.with_borrow_mut(|work| {
            effect_blur(img, work, size(0.01), a);
        }),
        Fx::Grain => grain(img, a, size(0.0015).round().max(1.0) as usize, random()),
        Fx::Tone => {
            let tint = effect.color.unwrap_or(Color::rgb(116, 90, 67));
            let a = a * f32::from(tint.a) / 255.0;
            map_rgb(img, |c, v| mix_byte(v, [tint.r, tint.g, tint.b][c], a));
        }
        Fx::Shake => ITEM_WORK.with_borrow_mut(|work| {
            let mut rng = Rng::new(random());
            let r = size(0.025);
            let (mut dx, dy) = (
                rng.range(-r, r).round() as i32,
                rng.range(-r, r).round() as i32,
            );
            if dx == 0 && dy == 0 && r >= 0.5 {
                dx = if rng.below(2) == 0 { -1 } else { 1 };
            }
            sample_effect(img, &mut work.edge, |src, x, y, dst| {
                let shifted = sample(src, w, h, x as i32 - dx, y as i32 - dy);
                mix_rgba(dst, shifted, a);
            });
        }),
        Fx::Flicker => {
            let gain = 1.0 + Rng::new(random()).range(-0.35, 0.35) * a;
            map_rgb(img, |_, v| (f32::from(v) * gain).round() as u8);
        }
        Fx::Glow => ITEM_WORK.with_borrow_mut(|work| {
            glow(img, work, size(0.02), a, effect.color);
        }),
        Fx::RgbSplit => ITEM_WORK.with_borrow_mut(|work| {
            let dx = size(0.008).round().max(1.0) as i32;
            sample_effect(img, &mut work.edge, |src, x, y, dst| {
                if dst[3] == 0 {
                    return;
                }
                let r = sample(src, w, h, x as i32 - dx, y as i32);
                let b = sample(src, w, h, x as i32 + dx, y as i32);
                dst[0] = mix_byte(dst[0], r[0], a * f32::from(r[3]) / 255.0);
                dst[2] = mix_byte(dst[2], b[2], a * f32::from(b[3]) / 255.0);
            });
        }),
        Fx::Scanlines => scanlines(img, a, size(0.006).round().max(2.0) as usize),
        Fx::Sketch => ITEM_WORK.with_borrow_mut(|work| {
            sketch(
                img,
                &mut work.edge,
                size(0.003).round().max(1.0) as i32,
                a,
                random(),
            );
        }),
        Fx::Posterize => {
            let steps = (8.0 - 7.0 * a).exp2().round() as u32 - 1;
            map_rgb(img, |_, v| {
                let level = (u32::from(v) * steps + 127) / 255;
                ((level * 255 + steps / 2) / steps) as u8
            });
        }
        Fx::Vhs
        | Fx::Fisheye
        | Fx::Mirror
        | Fx::ZoomBlur
        | Fx::LightLeak
        | Fx::Dust
        | Fx::Duotone
        | Fx::Halftone
        | Fx::Bars
        | Fx::Pulse
        | Fx::Neon
        | Fx::Mosaic
        | Fx::Vignette
        | Fx::Sharpen => ITEM_WORK.with_borrow_mut(|work| {
            effects::draw(img, canvas_h, effect, t, fps, seed(item_id), work);
        }),
        Fx::SmoothSkin => smooth_skin(img, a, &Faces::default()),
    }
}

/// [`Fx::SmoothSkin`] in a picture with `faces` where the project knows of some.
pub(crate) fn smooth_skin(img: &mut RgbaImage, amount: f32, faces: &Faces) {
    let amount = amount.clamp(0.0, 1.0);
    if amount > 0.0 {
        ITEM_WORK.with_borrow_mut(|work| skin::smooth(img, amount, faces, &mut work.skin));
    }
}

fn map_rgb(img: &mut RgbaImage, f: impl Fn(usize, u8) -> u8 + Sync) {
    let stride = img.width() as usize * 4;
    par_rows(&mut **img, stride, |_, band| {
        for p in band.as_chunks_mut::<4>().0 {
            if p[3] == 0 {
                continue;
            }
            for (c, v) in p[..3].iter_mut().enumerate() {
                *v = f(c, *v);
            }
        }
    });
}

#[inline]
pub(super) fn mix_byte(a: u8, b: u8, t: f32) -> u8 {
    (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round() as u8
}

/// Interpolate in premultiplied space, storing straight RGBA.
fn mix_rgba(dst: &mut [u8; 4], src: &[u8; 4], t: f32) {
    if t == 1.0 {
        *dst = *src;
        return;
    }
    if dst[3] == src[3] {
        for c in 0..3 {
            dst[c] = mix_byte(dst[c], src[c], t);
        }
        return;
    }
    let (wa, wb) = (f32::from(dst[3]) * (1.0 - t), f32::from(src[3]) * t);
    let alpha = wa + wb;
    if alpha == 0.0 {
        return;
    }
    for c in 0..3 {
        dst[c] = ((f32::from(dst[c]) * wa + f32::from(src[c]) * wb) / alpha).round() as u8;
    }
    dst[3] = alpha.round() as u8;
}

fn grain(img: &mut RgbaImage, a: f32, pitch: usize, key: u64) {
    let stride = img.width() as usize * 4;
    par_rows(&mut **img, stride, |first, band| {
        for (i, row) in band.chunks_exact_mut(stride).enumerate() {
            let y = ((first + i) / pitch) as u64;
            let mut rng = Rng::new(key ^ y.wrapping_mul(0xbf58_476d_1ce4_e5b9));
            let strength = a * 64.0;
            for block in row.as_chunks_mut::<4>().0.chunks_mut(pitch) {
                let noise = rng.range(-strength, strength).round() as i16;
                for p in block {
                    if p[3] == 0 {
                        continue;
                    }
                    for v in &mut p[..3] {
                        *v = (i16::from(*v) + noise).clamp(0, 255) as u8;
                    }
                }
            }
        }
    });
}

fn effect_blur(img: &mut RgbaImage, work: &mut Work, radius: f32, a: f32) {
    let (w, h) = img.dimensions();
    if radius < 0.3 || w < 2 || h < 2 {
        return;
    }
    let alpha = img.pixels().any(|p| p[3] != 255);
    if a == 1.0 {
        work.blur(img, w, h, radius, alpha);
        return;
    }
    let mut original = std::mem::take(&mut work.edge);
    original.clear();
    original.extend_from_slice(img.as_raw());
    work.blur(img, w, h, radius, alpha);
    for (p, sharp) in img
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(original.as_chunks::<4>().0)
    {
        mix_rgba(p, sharp, 1.0 - a);
    }
    work.edge = original;
}

fn glow(img: &mut RgbaImage, work: &mut Work, radius: f32, a: f32, color: Option<Color>) {
    let tint = color.unwrap_or(Color::WHITE);
    let a = a * f32::from(tint.a) / 255.0;
    if a == 0.0 {
        return;
    }
    let (w, h) = img.dimensions();
    let mut bright = std::mem::take(&mut work.edge);
    bright.resize(img.as_raw().len(), 0);
    for (p, mask) in img
        .as_raw()
        .as_chunks::<4>()
        .0
        .iter()
        .zip(bright.as_chunks_mut::<4>().0)
    {
        let seed = if color.is_some() {
            p[3]
        } else {
            let l = luma(p).saturating_sub(128).saturating_mul(2);
            mul255(u32::from(l), u32::from(p[3]))
        };
        *mask = [seed; 4];
    }
    work.blur(&mut bright, w, h, radius, false);
    let rgb = [tint.r, tint.g, tint.b];
    for (p, mask) in img
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(bright.as_chunks::<4>().0)
    {
        let mut light = f32::from(mask[0]) * a;
        if light == 0.0 {
            continue;
        }
        let alpha = f32::from(p[3]);
        let weighted_alpha = if color.is_some() {
            // Composite the original ink over the halo, keeping fully covered pixels intact.
            if p[3] == 255 {
                continue;
            }
            light *= 1.0 - alpha / 255.0;
            alpha + light
        } else {
            // Untinted glow remains additive luma bloom.
            alpha.max(light)
        };
        if weighted_alpha > 0.0 {
            for c in 0..3 {
                p[c] = ((f32::from(p[c]) * alpha + f32::from(rgb[c]) * light) / weighted_alpha)
                    .round() as u8;
            }
            p[3] = weighted_alpha.round() as u8;
        }
    }
    work.edge = bright;
}

fn sample_effect(
    img: &mut RgbaImage,
    original: &mut Vec<u8>,
    f: impl Fn(&[[u8; 4]], usize, usize, &mut [u8; 4]) + Sync,
) {
    let w = img.width() as usize;
    original.clear();
    original.extend_from_slice(img.as_raw());
    let src = original.as_chunks::<4>().0;
    par_rows(img.as_chunks_mut::<4>().0, w, |first, band| {
        for (i, row) in band.chunks_exact_mut(w).enumerate() {
            for (x, p) in row.iter_mut().enumerate() {
                f(src, x, first + i, p);
            }
        }
    });
}

fn sample(src: &[[u8; 4]], w: u32, h: u32, x: i32, y: i32) -> &[u8; 4] {
    &src[y.clamp(0, h as i32 - 1) as usize * w as usize + x.clamp(0, w as i32 - 1) as usize]
}

fn scanlines(img: &mut RgbaImage, a: f32, pitch: usize) {
    let stride = img.width() as usize * 4;
    let dark = ((1.0 - a * 0.75) * 255.0).round() as u32;
    par_rows(&mut **img, stride, |first, band| {
        for (i, row) in band.chunks_exact_mut(stride).enumerate() {
            if (first + i) % pitch >= pitch.div_ceil(2) {
                for p in row.as_chunks_mut::<4>().0 {
                    for v in &mut p[..3] {
                        *v = mul255(u32::from(*v), dark);
                    }
                }
            }
        }
    });
}

#[inline]
pub(super) fn luma(p: &[u8]) -> u8 {
    ((54 * u16::from(p[0]) + 183 * u16::from(p[1]) + 19 * u16::from(p[2]) + 128) >> 8) as u8
}

fn sketch(img: &mut RgbaImage, original: &mut Vec<u8>, r: i32, a: f32, key: u64) {
    let (w, h) = img.dimensions();
    let pitch = r as usize * 4;
    let phase = Rng::new(key).below(pitch);
    sample_effect(img, original, |src, x, y, p| {
        if p[3] == 0 {
            return;
        }
        let lum = |dx, dy| {
            let s = sample(src, w, h, x as i32 + dx, y as i32 + dy);
            i32::from(255 - mul255(u32::from(255 - luma(s)), u32::from(s[3])))
        };
        let edge = (lum(r, 0) - lum(-r, 0)).abs() + (lum(0, r) - lum(0, -r)).abs();
        let tone = luma(p);
        let hatch = if (x + y + phase) % pitch < r as usize {
            112u8.saturating_sub(tone)
        } else {
            0
        };
        let ink = (edge * 2 + i32::from(hatch)).min(255) as u8;
        for v in &mut p[..3] {
            *v = mix_byte(*v, 255 - ink, a);
        }
    });
}

/// 0..1 progress through an effect window `[start, start + duration)`; None outside it.
pub(crate) fn progress(t: f64, start: f64, duration: f64) -> Option<f64> {
    (duration > 0.0 && t >= start && t < start + duration).then(|| (t - start) / duration)
}

/// A negative covers half its duration before the cut and half after (2 out, 2 in at 4 frames).
pub(crate) fn negative_on(t: f64, cut: f64, duration: f64) -> bool {
    duration > 0.0 && t >= cut - duration * 0.5 && t < cut + duration * 0.5
}

/// White amount of a main-track flash on `cut`. Up to 3 frames long it is solid white frames
/// from the cut on. Longer flashes keep the fade into white and out centred on the cut, with
/// the frame on the cut solid white.
pub(crate) fn flash_amount(t: f64, cut: f64, duration: f64, frame: f64) -> f32 {
    if duration <= 0.0 {
        return 0.0;
    }
    if duration <= 3.0 * frame + EPS {
        return if progress(t, cut, duration.max(frame)).is_some() {
            1.0
        } else {
            0.0
        };
    }
    let solid = if progress(t, cut, frame).is_some() {
        1.0
    } else {
        0.0
    };
    super::math::peak_at_cut(t, cut, duration).max(solid)
}

/// Zoom of the outgoing picture at `p` (0..1) through a whip: about x1.15, 1.30, 1.45 and 1.83
/// on its last four frames, accelerating.
pub(crate) fn whip_scale(p: f64) -> f32 {
    const KEYS: [(f64, f64); 6] = [
        (-0.25, 1.0),
        (0.0, 1.15),
        (0.25, 1.30),
        (0.5, 1.45),
        (0.75, 1.83),
        (1.0, 2.4),
    ];
    let p = p.clamp(KEYS[0].0, KEYS[KEYS.len() - 1].0);
    let i = KEYS
        .windows(2)
        .position(|w| p <= w[1].0)
        .unwrap_or(KEYS.len() - 2);
    let ((p0, s0), (p1, s1)) = (KEYS[i], KEYS[i + 1]);
    (s0 + (s1 - s0) * (p - p0) / (p1 - p0)) as f32
}

/// Blur radius of a rack focus at `p`: about 2% of the frame height, easing out to sharp.
pub(crate) fn focus_radius(p: f64, canvas_h: u32) -> f32 {
    (0.02 * canvas_h as f64 * (1.0 - p.clamp(0.0, 1.0)).powi(3)) as f32
}

/// Six held sizes, beginning at 8% of canvas height; the last step is the sharp picture.
pub(crate) fn pixelate_size(p: f64, canvas_h: u32) -> usize {
    let step = (p.clamp(0.0, 1.0) * 6.0).floor().min(5.0);
    (0.08 * canvas_h as f64 * (5.0 - step) / 5.0)
        .round()
        .max(1.0) as usize
}

/// Nearest-colour blocks in place, including partial blocks at the right and bottom edges.
/// One source pixel per block, with no temporary image or palette allocation.
pub(crate) fn pixelate(px: &mut [u8], w: usize, h: usize, size: usize) {
    let size = size.max(1);
    if size == 1 || w == 0 || h == 0 {
        return;
    }
    for y in (0..h).step_by(size) {
        for x in (0..w).step_by(size) {
            let (right, bottom) = ((x + size).min(w), (y + size).min(h));
            let i = (((y + bottom - 1) / 2) * w + (x + right - 1) / 2) * 4;
            let color = [px[i], px[i + 1], px[i + 2], px[i + 3]];
            for row in y..bottom {
                for p in px[(row * w + x) * 4..(row * w + right) * 4]
                    .as_chunks_mut::<4>()
                    .0
                {
                    p.copy_from_slice(&color);
                }
            }
        }
    }
}

/// The order a tile reveal switches the 3x3 panes (row-major indices), shuffled by `seed`.
pub(crate) fn tile_order(seed: u64) -> [usize; 9] {
    let mut order = [0, 1, 2, 3, 4, 5, 6, 7, 8];
    let mut rng = Rng::new(seed);
    for i in (1..9).rev() {
        order.swap(i, rng.below(i + 1));
    }
    order
}

/// Step of a tile reveal at progress `p`: pane `order[step]` is white, the panes before it show
/// the new picture.
pub(crate) fn tile_step(p: f64) -> usize {
    ((p * 9.0).floor().max(0.0) as usize).min(8)
}

/// Rule-of-thirds pane `i` of a `w` x `h` picture, as pixel bounds `(x0, y0, x1, y1)`.
fn pane(i: usize, w: usize, h: usize) -> (usize, usize, usize, usize) {
    let (col, row) = (i % 3, i / 3);
    (
        w * col / 3,
        h * row / 3,
        w * (col + 1) / 3,
        h * (row + 1) / 3,
    )
}

/// One tile-reveal step on a layer: panes not yet switched turn transparent, the pane being
/// switched turns white.
pub(crate) fn tiles(layer: &mut [u8], w: usize, h: usize, order: &[usize; 9], step: usize) {
    for (n, &p) in order.iter().enumerate().skip(step) {
        let (x0, y0, x1, y1) = pane(p, w, h);
        for y in y0..y1 {
            let line = &mut layer[(y * w + x0) * 4..(y * w + x1) * 4];
            for px in line.as_chunks_mut::<4>().0 {
                if n == step {
                    px.copy_from_slice(&[255, 255, 255, 255]);
                } else {
                    px[3] = 0;
                }
            }
        }
    }
}

/// Inverts the colour channels.
pub(crate) fn invert(data: &mut [u8], w: usize) {
    par_rows(data, w * 4, |_, band| {
        for px in band.as_chunks_mut::<4>().0 {
            px[0] = 255 - px[0];
            px[1] = 255 - px[1];
            px[2] = 255 - px[2];
        }
    });
}

/// Datamosh on the composited frame: an RGB split, shifted horizontal slices and blocks smeared
/// down from their top row. The same seed gives the same frame; `strength` is 0..1.
pub(crate) fn glitch(data: &mut [u8], w: usize, h: usize, seed: u64, strength: f32) {
    if w < 2 || h < 2 {
        return;
    }
    let stride = w * 4;
    let split = ((w as f32 * 0.012 * strength).round() as usize).max(1);
    par_rows(data, stride, |_, band| {
        let mut row = vec![0u8; stride];
        for line in band.chunks_exact_mut(stride) {
            row.copy_from_slice(line);
            for x in 0..w {
                line[x * 4] = row[x.saturating_sub(split) * 4];
                line[x * 4 + 2] = row[(x + split).min(w - 1) * 4 + 2];
            }
        }
    });
    let mut rng = Rng::new(seed);
    for _ in 0..5 + rng.below(6) {
        let hh = ((h as f32 * rng.range(0.01, 0.07)) as usize).clamp(1, h);
        let y0 = rng.below(h - hh + 1);
        let dx = (w as f32 * rng.range(0.03, 0.16) * strength) as usize % w;
        let right = rng.next() & 1 == 0;
        for line in data[y0 * stride..(y0 + hh) * stride].chunks_exact_mut(stride) {
            if right {
                line.rotate_right(dx * 4);
            } else {
                line.rotate_left(dx * 4);
            }
        }
    }
    let mut row = vec![0u8; stride];
    for _ in 0..3 + rng.below(5) {
        let bw = ((w as f32 * rng.range(0.08, 0.3)) as usize).clamp(1, w);
        let bh = ((h as f32 * rng.range(0.03, 0.12) * strength.max(0.3)) as usize).clamp(1, h);
        let x0 = rng.below(w - bw + 1);
        let y0 = rng.below(h - bh + 1);
        let top = y0 * stride + x0 * 4;
        row[..bw * 4].copy_from_slice(&data[top..top + bw * 4]);
        for y in y0 + 1..y0 + bh {
            let at = y * stride + x0 * 4;
            data[at..at + bw * 4].copy_from_slice(&row[..bw * 4]);
        }
    }
}

/// Multiplies a layer's alpha by the mask's brightness (and the mask's own alpha).
pub(crate) fn apply_mask(layer: &mut [u8], mask: &[u8], w: usize) {
    let stride = w * 4;
    par_rows(layer, stride, |y0, band| {
        let mask = &mask[y0 * stride..];
        for (p, m) in band
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(mask.chunks_exact(4))
        {
            let luma = (54 * m[0] as u32 + 183 * m[1] as u32 + 19 * m[2] as u32 + 128) >> 8;
            p[3] = mul255(p[3] as u32, mul255(luma, m[3] as u32) as u32);
        }
    });
}

/// Blur radius of a background, as a fraction of the picture's height, for an amount from 0 to 1.
pub(super) fn softness(amount: f32) -> f32 {
    0.02 * amount + 0.12 * amount * amount
}

/// `a * b / 255`, rounded, for a and b in 0..=255.
#[inline]
pub(super) fn mul255(a: u32, b: u32) -> u8 {
    let v = a * b + 128;
    ((v + (v >> 8)) >> 8) as u8
}

/// Buffers the layer effects reuse from frame to frame.
pub(crate) struct Work {
    pub(super) small: Vec<u8>,
    pub(super) tmp: Vec<u8>,
    grid: Vec<f32>,
    grid_t: Vec<f32>,
    pub(super) edge: Vec<u8>,
    pub(super) glow: Vec<u8>,
    back: Vec<u8>,
    pub(super) light: Vec<[f32; 3]>,
    skin: skin::Planes,
}

impl Work {
    pub fn new() -> Self {
        Work {
            small: Vec::new(),
            tmp: Vec::new(),
            grid: Vec::new(),
            grid_t: Vec::new(),
            edge: Vec::new(),
            glow: Vec::new(),
            back: Vec::new(),
            light: Vec::new(),
            skin: skin::Planes::default(),
        }
    }

    /// Blurs a straight-alpha RGBA layer with a radius of about `radius` px: three box blurs
    /// (close to a Gaussian) on a picture shrunk by at least 3. Under `FLOOR` px the `FLOOR`
    /// blur is mixed with the sharp picture, so a rack focus eases into sharp without steps.
    /// Layers with `alpha` are premultiplied around the blur so their edges do not darken.
    pub fn blur(&mut self, px: &mut [u8], w: u32, h: u32, radius: f32, alpha: bool) {
        const FLOOR: f32 = 6.0;
        let (w, h) = (w as usize, h as usize);
        if radius < 0.3 || w < 2 || h < 2 {
            return;
        }
        let n = ((radius.max(FLOOR) / 2.0).round() as usize).clamp(1, w.min(h));
        let (sw, sh) = (w / n, h / n);
        if alpha {
            premultiply(px, w);
        }
        let mut small = std::mem::take(&mut self.small);
        small.resize(sw * sh * 4, 0);
        shrink(px, w, n, &mut small, sw, sh);
        self.tmp.resize(small.len(), 0);
        for _ in 0..3 {
            box_rows(&small, &mut self.tmp, sw, 2);
            box_cols(&self.tmp, &mut small, sw, sh, 2);
        }
        // Back up to full size, block centres on block centres, mixed over the sharp picture.
        let back = |i: usize| (i as f32 + 0.5) / n as f32 - 0.5;
        let (cols, rows) = (taps(w, sw, back), taps(h, sh, back));
        let k = ((radius / FLOOR).min(1.0) * 256.0) as u64;
        resample(&small, sw, px, &cols, &rows, |_, _, sharp, blurred| {
            lerp(sharp, blurred, k)
        });
        self.small = small;
        if alpha {
            unpremultiply(px, w);
        }
    }

    /// Blurs what `mask` leaves dark in the opaque picture `px`, inside `cols` and `rows`. The
    /// person's colours stay out of the blur, so no glow of them stands around their edge.
    pub fn blur_behind(
        &mut self,
        px: &mut [u8],
        mask: &[u8],
        (w, h): (u32, u32),
        radius: f32,
        (cols, rows): (Range<usize>, Range<usize>),
    ) {
        let stride = w as usize * 4;
        // How much of each pixel in one row is background.
        let behind = |y: usize| {
            let (inside, cols) = (rows.contains(&y), &cols);
            let mask = mask[y * stride..][..stride].as_chunks::<4>().0;
            mask.iter().enumerate().map(move |(x, m)| {
                if inside && cols.contains(&x) {
                    255 - mul255(luma(m).into(), m[3].into())
                } else {
                    0
                }
            })
        };
        let mut back = std::mem::take(&mut self.back);
        back.clear();
        back.extend_from_slice(px);
        par_rows(&mut back, stride, |first, band| {
            for (k, line) in band.chunks_exact_mut(stride).enumerate() {
                for (p, a) in line
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(behind(first + k))
                {
                    p[3] = a;
                }
            }
        });
        self.blur(&mut back, w, h, radius, true);
        par_rows(px, stride, |first, band| {
            for (k, line) in band.chunks_exact_mut(stride).enumerate() {
                let soft = back[(first + k) * stride..][..stride].as_chunks::<4>().0;
                let pixels = line.as_chunks_mut::<4>().0.iter_mut().zip(soft);
                for ((p, soft), a) in pixels.zip(behind(first + k)) {
                    // With no background near there is no colour to take.
                    if a > 0 && soft[3] > 0 {
                        for c in 0..3 {
                            p[c] = mix_byte(p[c], soft[c], f32::from(a) / 255.0);
                        }
                    }
                }
            }
        });
        self.back = back;
    }

    /// Radial zoom blur toward the centre of `small` (`sw` x `sh`), spread over `amount` of the
    /// distance to it (eight taps from three doubling passes), scaled up into `out` (`w` x `h`).
    pub fn zoom_blur(
        &mut self,
        small: &mut Vec<u8>,
        sw: u32,
        sh: u32,
        out: &mut [u8],
        w: u32,
        h: u32,
        amount: f32,
    ) {
        let (sw, sh) = (sw as usize, sh as usize);
        if amount > 0.002 && sw >= 2 && sh >= 2 {
            self.tmp.resize(small.len(), 0);
            for j in 1..=3 {
                zoom_pass(small, &mut self.tmp, sw, sh, 1.0 - amount / (1 << j) as f32);
                std::mem::swap(small, &mut self.tmp);
            }
        }
        scale_into(small, sw, sh, out, w as usize, h as usize);
    }

    /// Smears a picture along a move, like an open shutter: the mean of copies a pixel or two
    /// apart over `reach` px, made by averaging it with itself a half, a quarter, an eighth of
    /// the way along. `back(k)` leads to where each pixel was `k` of the way back.
    pub(super) fn smear(
        &mut self,
        px: &mut Vec<u8>,
        size: (usize, usize),
        reach: f32,
        mirror: bool,
        back: impl Fn(f32) -> Map,
    ) {
        let passes = (reach / 1.5).log2().ceil().clamp(1.0, 8.0) as i32;
        self.tmp.resize(px.len(), 0);
        for pass in 1..=passes {
            let src = &*px;
            let map = back(0.5f32.powi(pass));
            warp(src, size, &mut self.tmp, size.0, map, mirror, |i, _, v| {
                ((load(src, i) + v + 0x0001_0001_0001_0001) >> 1) & LANES
            });
            std::mem::swap(px, &mut self.tmp);
        }
    }

    /// A white sticker edge `radius` px wide outside the layer's alpha: the alpha is dilated
    /// with a round brush (an exact distance transform at half size for large layers) and the
    /// layer turns white where the dilated alpha exceeds its own.
    pub fn outline(&mut self, px: &mut [u8], w: u32, h: u32, radius: f32) {
        let (w, h) = (w as usize, h as usize);
        if radius < 0.5 || w < 2 || h < 2 {
            return;
        }
        let half = w * h > 600_000;
        let s = if half { 2 } else { 1 };
        let (gw, gh) = (w.div_ceil(s), h.div_ceil(s));
        let r = radius / s as f32;
        const FAR: f32 = 1e7;
        self.grid.clear();
        self.grid.resize(gw * gh, FAR);
        for gy in 0..gh {
            for gx in 0..gw {
                let (mut sum, mut n) = (0u32, 0u32);
                for y in gy * s..((gy + 1) * s).min(h) {
                    for x in gx * s..((gx + 1) * s).min(w) {
                        sum += px[(y * w + x) * 4 + 3] as u32;
                        n += 1;
                    }
                }
                if sum >= 128 * n {
                    self.grid[gy * gw + gx] = 0.0;
                }
            }
        }
        // Squared distances along rows, then along columns of the transposed grid.
        par_rows(&mut self.grid, gw, |_, band| edt_rows(band, gw));
        self.grid_t.resize(gw * gh, 0.0);
        for y in 0..gh {
            for x in 0..gw {
                self.grid_t[x * gh + y] = self.grid[y * gw + x];
            }
        }
        par_rows(&mut self.grid_t, gh, |_, band| edt_rows(band, gh));
        // Edge coverage on the (transposed) grid: 1 inside the brush, a 1 px ramp at its rim.
        self.edge.resize(gw * gh, 0);
        for (e, d2) in self.edge.iter_mut().zip(&self.grid_t) {
            *e = ((r + 0.5 - d2.sqrt()).clamp(0.0, 1.0) * 255.0).round() as u8;
        }
        let edge = &self.edge;
        let inv = 1.0 / s as f32;
        par_rows(px, w * 4, |y0, band| {
            for (k, line) in band.chunks_exact_mut(w * 4).enumerate() {
                let gy = (((y0 + k) as f32 + 0.5) * inv - 0.5).clamp(0.0, (gh - 1) as f32);
                let (y_lo, fy) = (gy as usize, gy.fract());
                let y_hi = (y_lo + 1).min(gh - 1);
                for (x, p) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    if p[3] == 255 {
                        continue;
                    }
                    let gx = ((x as f32 + 0.5) * inv - 0.5).clamp(0.0, (gw - 1) as f32);
                    let (x_lo, fx) = (gx as usize, gx.fract());
                    let x_hi = (x_lo + 1).min(gw - 1);
                    let at = |gx: usize, gy: usize| edge[gx * gh + gy] as f32;
                    let top = at(x_lo, y_lo) + (at(x_hi, y_lo) - at(x_lo, y_lo)) * fx;
                    let bot = at(x_lo, y_hi) + (at(x_hi, y_hi) - at(x_lo, y_hi)) * fx;
                    let d = top + (bot - top) * fy;
                    let a = p[3] as f32;
                    if d <= a + 0.5 {
                        continue;
                    }
                    // The clip over a white sticker of alpha `d`.
                    for c in &mut p[..3] {
                        *c = ((*c as f32 * a + 255.0 * (d - a)) / d).round() as u8;
                    }
                    p[3] = d.round() as u8;
                }
            }
        });
    }
}

/// Felzenszwalb's 1-D squared distance transform over each row of `band`, in place.
fn edt_rows(band: &mut [f32], n: usize) {
    let mut f = vec![0f32; n];
    let mut v = vec![0usize; n];
    let mut z = vec![0f32; n + 1];
    for row in band.chunks_exact_mut(n) {
        f.copy_from_slice(row);
        let mut k = 0usize;
        v[0] = 0;
        z[0] = f32::NEG_INFINITY;
        z[1] = f32::INFINITY;
        let cross = |f: &[f32], q: usize, p: usize| {
            ((f[q] + (q * q) as f32) - (f[p] + (p * p) as f32)) / (2 * (q - p)) as f32
        };
        for q in 1..n {
            let mut s = cross(&f, q, v[k]);
            while s <= z[k] {
                k -= 1;
                s = cross(&f, q, v[k]);
            }
            k += 1;
            v[k] = q;
            z[k] = s;
            z[k + 1] = f32::INFINITY;
        }
        k = 0;
        for (q, out) in row.iter_mut().enumerate() {
            while z[k + 1] < q as f32 {
                k += 1;
            }
            let d = q as f32 - v[k] as f32;
            *out = d * d + f[v[k]];
        }
    }
}

pub(super) fn premultiply(px: &mut [u8], w: usize) {
    par_rows(px, w * 4, |_, band| {
        for p in band.as_chunks_mut::<4>().0 {
            premultiply_pixel(p);
        }
    });
}

pub(super) fn premultiply_pixel(p: &mut [u8; 4]) {
    let a = u32::from(p[3]);
    if a != 255 {
        for c in &mut p[..3] {
            *c = mul255(u32::from(*c), a);
        }
    }
}

pub(super) fn unpremultiply(px: &mut [u8], w: usize) {
    par_rows(px, w * 4, |_, band| {
        for p in band.as_chunks_mut::<4>().0 {
            let a = p[3] as u32;
            if a == 0 || a == 255 {
                continue;
            }
            for c in &mut p[..3] {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    });
}

/// Fixed-point reciprocal of a box width: `(sum * inv + 2^15) >> 16` divides by it, rounded.
fn box_inv(r: usize) -> u32 {
    let div = (2 * r + 1) as u32;
    ((1 << 16) + div / 2) / div
}

/// Horizontal box blur of radius `r` from `src` into `dst` (edge pixels repeat).
fn box_rows(src: &[u8], dst: &mut [u8], w: usize, r: usize) {
    let inv = box_inv(r);
    par_rows(dst, w * 4, |y0, band| {
        for (k, out) in band.chunks_exact_mut(w * 4).enumerate() {
            let row = &src[(y0 + k) * w * 4..(y0 + k + 1) * w * 4];
            let px = |x: usize| {
                let i = x.min(w - 1) * 4;
                [
                    row[i] as u32,
                    row[i + 1] as u32,
                    row[i + 2] as u32,
                    row[i + 3] as u32,
                ]
            };
            let first = px(0);
            let mut sum = first.map(|v| v * (r as u32 + 1));
            for x in 1..=r {
                let p = px(x);
                for c in 0..4 {
                    sum[c] += p[c];
                }
            }
            for (x, o) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let (add, sub) = (px(x + r + 1), px(x.saturating_sub(r)));
                for c in 0..4 {
                    o[c] = ((sum[c] * inv + (1 << 15)) >> 16) as u8;
                    sum[c] = sum[c] + add[c] - sub[c];
                }
            }
        }
    });
}

/// Vertical box blur of radius `r` from `src` into `dst`, sliding a row of sums down each band.
fn box_cols(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize) {
    let inv = box_inv(r);
    let stride = w * 4;
    let row = |y: isize| {
        let y = y.clamp(0, h as isize - 1) as usize;
        &src[y * stride..(y + 1) * stride]
    };
    par_rows(dst, stride, |y0, band| {
        let (y0, r) = (y0 as isize, r as isize);
        let mut sum = vec![0u32; stride];
        for y in y0 - r..=y0 + r {
            for (s, &v) in sum.iter_mut().zip(row(y)) {
                *s += v as u32;
            }
        }
        for (k, out) in band.chunks_exact_mut(stride).enumerate() {
            let y = y0 + k as isize;
            for (o, s) in out.iter_mut().zip(&sum) {
                *o = ((s * inv + (1 << 15)) >> 16) as u8;
            }
            for ((s, &a), &b) in sum.iter_mut().zip(row(y + r + 1)).zip(row(y - r)) {
                *s = *s + a as u32 - b as u32;
            }
        }
    });
}

// Resampling works on whole pixels: the four bytes spread into the four 16-bit lanes of a u64,
// so one multiply blends all channels at once.
const LANES: u64 = 0x00FF_00FF_00FF_00FF;

#[inline]
pub(super) fn load(buf: &[u8], i: usize) -> u64 {
    let p = u32::from_le_bytes([buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]) as u64;
    (p & 0xFF) | ((p & 0xFF00) << 8) | ((p & 0xFF_0000) << 16) | ((p & 0xFF00_0000) << 24)
}

#[inline]
pub(super) fn store(buf: &mut [u8], i: usize, v: u64) {
    let p = (v & 0xFF) | ((v >> 8) & 0xFF00) | ((v >> 16) & 0xFF_0000) | ((v >> 24) & 0xFF00_0000);
    buf[i..i + 4].copy_from_slice(&(p as u32).to_le_bytes());
}

/// `a + (b - a) * f / 256` per channel, rounded, `f` in 0..=256.
#[inline]
pub(super) fn lerp(a: u64, b: u64, f: u64) -> u64 {
    ((a * (256 - f) + b * f + 0x0080_0080_0080_0080) >> 8) & LANES
}

/// `k` of 256 of the way to white, for premultiplied pixels.
#[inline]
pub(super) fn brighten(v: u64, k: u64) -> u64 {
    lerp(v, (v >> 48) * 0x0001_0001_0001_0001, k)
}

pub(super) fn smoothstep(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// A copy of `px` in a buffer that stays from frame to frame.
pub(super) fn keep(px: &[u8], copy: &mut Vec<u8>) {
    copy.clear();
    copy.extend_from_slice(px);
}

/// Where a pixel of one picture lies in another, in pixels from the top left corner.
#[derive(Clone, Copy)]
pub(super) struct Map {
    pub xx: f64,
    pub xy: f64,
    pub x0: f64,
    pub yx: f64,
    pub yy: f64,
    pub y0: f64,
}

impl Default for Map {
    fn default() -> Self {
        Map {
            xx: 1.0,
            xy: 0.0,
            x0: 0.0,
            yx: 0.0,
            yy: 1.0,
            y0: 0.0,
        }
    }
}

impl Map {
    /// `k` times as far from the middle of a `w` x `h` picture.
    pub fn zoom(w: usize, h: usize, k: f64) -> Map {
        Map {
            xx: k,
            yy: k,
            x0: w as f64 * 0.5 * (1.0 - k),
            y0: h as f64 * 0.5 * (1.0 - k),
            ..Map::default()
        }
    }

    /// The same for a picture `kx` and `ky` times smaller than the one this map starts from.
    pub fn enlarged(self, kx: f64, ky: f64) -> Map {
        Map {
            xx: self.xx * kx,
            xy: self.xy * ky,
            yx: self.yx * kx,
            yy: self.yy * ky,
            ..self
        }
    }

    /// This map, then `next`.
    pub fn then(self, next: Map) -> Map {
        Map {
            xx: next.xx * self.xx + next.xy * self.yx,
            xy: next.xx * self.xy + next.xy * self.yy,
            x0: next.xx * self.x0 + next.xy * self.y0 + next.x0,
            yx: next.yx * self.xx + next.yy * self.yx,
            yy: next.yx * self.xy + next.yy * self.yy,
            y0: next.yx * self.x0 + next.yy * self.y0 + next.y0,
        }
    }

    /// The way back.
    pub fn undone(self) -> Map {
        let k = 1.0 / (self.xx * self.yy - self.xy * self.yx);
        let (xx, xy, yx, yy) = (self.yy * k, -self.xy * k, -self.yx * k, self.xx * k);
        Map {
            xx,
            xy,
            yx,
            yy,
            x0: -(xx * self.x0 + xy * self.y0),
            y0: -(yx * self.x0 + yy * self.y0),
        }
    }
}

/// The premultiplied picture at a point in 1/65536 px from the middle of its first pixel. Past
/// the edge it goes on mirrored, or there is nothing.
#[inline]
pub(super) fn tap(src: &[u8], w: usize, h: usize, x: i32, y: i32, mirror: bool) -> u64 {
    // To the nearest 1/256, so a point a hair before a pixel is that pixel.
    let (x, y) = (x + 0x80, y + 0x80);
    let (ix, iy) = (x >> 16, y >> 16);
    let (fx, fy) = ((x >> 8 & 0xFF) as u64, (y >> 8 & 0xFF) as u64);
    let (a, b, c, d) =
        if (ix as u32) < (w as u32).wrapping_sub(1) && (iy as u32) < (h as u32).wrapping_sub(1) {
            let i = (iy as usize * w + ix as usize) * 4;
            let below = i + w * 4;
            (
                load(src, i),
                load(src, i + 4),
                load(src, below),
                load(src, below + 4),
            )
        } else {
            let at = |x: i32, y: i32| {
                let (x, y) = if mirror {
                    (folded(x, w), folded(y, h))
                } else if (x as u32) < w as u32 && (y as u32) < h as u32 {
                    (x as usize, y as usize)
                } else {
                    return 0;
                };
                load(src, (y * w + x) * 4)
            };
            (
                at(ix, iy),
                at(ix + 1, iy),
                at(ix, iy + 1),
                at(ix + 1, iy + 1),
            )
        };
    lerp(lerp(a, b, fx), lerp(c, d, fx), fy)
}

/// `i` on a picture `n` px long that repeats back and forth.
fn folded(i: i32, n: usize) -> usize {
    let n = n as i32;
    let i = i.rem_euclid(2 * n);
    (if i < n { i } else { 2 * n - 1 - i }) as usize
}

/// Draws `src` into `out` (`w` wide), where `map` leads from `out` to `src`. The stored value is
/// `finish(byte offset, old, sample)`.
pub(super) fn warp(
    src: &[u8],
    (sw, sh): (usize, usize),
    out: &mut [u8],
    w: usize,
    map: Map,
    mirror: bool,
    finish: impl Fn(usize, u64, u64) -> u64 + Sync,
) {
    const ONE: f64 = 65536.0;
    let (dx, dy) = ((map.xx * ONE).round() as i32, (map.yx * ONE).round() as i32);
    par_rows(out, w * 4, |y0, band| {
        for (k, line) in band.chunks_exact_mut(w * 4).enumerate() {
            let y = (y0 + k) as f64 + 0.5;
            let x = map.xx * 0.5 + map.xy * y + map.x0 - 0.5;
            let y = map.yx * 0.5 + map.yy * y + map.y0 - 0.5;
            let (mut x, mut y) = ((x * ONE).round() as i32, (y * ONE).round() as i32);
            let at = (y0 + k) * w * 4;
            for i in (0..w * 4).step_by(4) {
                let v = tap(src, sw, sh, x, y, mirror);
                store(line, i, finish(at + i, load(line, i), v));
                x += dx;
                y += dy;
            }
        }
    });
}

/// Warm light that wanders over the picture, as if the camera's back had come open.
#[derive(Default)]
pub(super) struct Leak {
    /// One round of 0..1 ends where it began.
    pub phase: f32,
    pub strength: f32,
    /// Light that lies evenly over everything on top.
    pub flood: f32,
    /// Without it the light runs from red over orange to pale yellow.
    pub tint: Option<Color>,
    pub seed: u64,
    /// Whether the picture is.
    pub premultiplied: bool,
}

/// Lets `light` into a `w` x `h` picture. `field` is kept from frame to frame.
pub(super) fn leak(px: &mut [u8], (w, h): (usize, usize), light: &Leak, field: &mut Vec<[f32; 3]>) {
    const SPOTS: [[f32; 3]; 5] = [
        [1.0, 0.36, 0.05],
        [1.0, 0.16, 0.10],
        [1.0, 0.66, 0.24],
        [0.95, 0.20, 0.34],
        [1.0, 0.50, 0.12],
    ];
    let &Leak {
        phase,
        strength,
        flood,
        tint,
        seed,
        premultiplied,
    } = light;
    if strength <= 0.0 && flood <= 0.0 {
        return;
    }
    // The light is soft, so a few points are enough; what is between them is mixed.
    let (nx, ny) = (24, (24 * h / w.max(1)).clamp(8, 64));
    let mut rng = Rng::new(seed);
    let long = w.max(h) as f32;
    let spots: [_; 5] = std::array::from_fn(|i| {
        let round = (phase + i as f32 * 0.37 + rng.range(0.0, 0.2)).rem_euclid(1.0);
        let (across, height) = (rng.range(0.8, 1.2), rng.range(0.05, 0.95));
        let sway = 0.14 * (phase * std::f32::consts::TAU + i as f32 * 2.1).sin();
        let radius = rng.range(0.22, 0.42) * long;
        let x = (-0.35 + 1.7 * round) * across * w as f32;
        let glow = (round * std::f32::consts::PI).sin().powi(2);
        let color = match tint {
            // One light is whiter than the others, which gives the color some depth.
            Some(c) => {
                [c.r, c.g, c.b].map(|c| c as f32 / 255.0 * 0.85 + if i == 2 { 0.15 } else { 0.0 })
            }
            None => SPOTS[i],
        };
        (
            x,
            (height + sway) * h as f32,
            radius,
            color.map(|c| c * glow),
        )
    });
    let base = tint.map_or([1.0, 0.44, 0.16], |c| {
        [c.r, c.g, c.b].map(|c| c as f32 / 255.0)
    });
    field.clear();
    for gy in 0..=ny {
        for gx in 0..=nx {
            let (x, y) = (
                gx as f32 / nx as f32 * w as f32,
                gy as f32 / ny as f32 * h as f32,
            );
            let mut sum = base.map(|c| c * flood);
            for (sx, sy, r, color) in &spots {
                // Taller than wide, like light through a slit.
                let d = ((x - sx) / r).powi(2) + ((y - sy) / (r * 1.7)).powi(2);
                let k = (-d * 2.6).exp() * strength;
                for c in 0..3 {
                    sum[c] += color[c] * k;
                }
            }
            field.push(sum.map(|v| 1.0 - (-v).exp()));
        }
    }
    let field = &*field;
    let step = nx as f32 / w as f32;
    par_rows(px, w * 4, |y0, band| {
        let mut row = [[0f32; 3]; 25];
        for (k, line) in band.chunks_exact_mut(w * 4).enumerate() {
            let y = (y0 + k) as f32 * ny as f32 / h as f32;
            let (iy, fy) = (y as usize, y.fract());
            for (gx, out) in row.iter_mut().enumerate() {
                let (a, b) = (
                    field[iy * (nx + 1) + gx],
                    field[(iy + 1).min(ny) * (nx + 1) + gx],
                );
                *out = std::array::from_fn(|c| a[c] + (b[c] - a[c]) * fy);
            }
            for (x, p) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                if p[3] == 0 {
                    continue;
                }
                let x = x as f32 * step;
                let (ix, fx) = (x as usize, x.fract());
                let (a, b) = (&row[ix], &row[(ix + 1).min(nx)]);
                let top = if premultiplied { p[3] as f32 } else { 255.0 };
                for c in 0..3 {
                    let v = p[c] as f32;
                    p[c] = (v + (top - v) * (a[c] + (b[c] - a[c]) * fx)) as u8;
                }
            }
        }
    });
}

/// Bilinear taps (byte offset low, byte offset high, weight of high in 0..256) for each of
/// `n_out` positions, where `at(i)` is the source coordinate of output pixel `i`.
fn taps(n_out: usize, n_src: usize, at: impl Fn(usize) -> f32) -> Vec<(usize, usize, u64)> {
    (0..n_out)
        .map(|i| {
            let s = at(i).clamp(0.0, (n_src - 1) as f32);
            let lo = s as usize;
            (
                lo * 4,
                (lo + 1).min(n_src - 1) * 4,
                ((s - lo as f32) * 256.0) as u64,
            )
        })
        .collect()
}

/// Samples `src` (`sw` wide) at the given column and row taps into each output pixel; the
/// stored value is `finish(x, y, old, sample)` with the pixel's old value.
fn resample(
    src: &[u8],
    sw: usize,
    dst: &mut [u8],
    cols: &[(usize, usize, u64)],
    rows: &[(usize, usize, u64)],
    finish: impl Fn(usize, usize, u64, u64) -> u64 + Sync,
) {
    let (src_stride, stride) = (sw * 4, cols.len() * 4);
    par_rows(dst, stride, |y0, band| {
        for (k, out) in band.chunks_exact_mut(stride).enumerate() {
            let (yl, yh, fy) = rows[y0 + k];
            let top = &src[yl / 4 * src_stride..][..src_stride];
            let bot = &src[yh / 4 * src_stride..][..src_stride];
            for (x, &(xl, xh, fx)) in cols.iter().enumerate() {
                let t = lerp(load(top, xl), load(top, xh), fx);
                let b = lerp(load(bot, xl), load(bot, xh), fx);
                let v = finish(x, y0 + k, load(out, x * 4), lerp(t, b, fy));
                store(out, x * 4, v);
            }
        }
    });
}

/// Bilinear resize of `src` (`sw` x `sh`) into `dst` (`dw` x `dh`), pixel centres aligned.
pub(super) fn scale_into(src: &[u8], sw: usize, sh: usize, dst: &mut [u8], dw: usize, dh: usize) {
    scale_over(src, sw, sh, dst, dw, dh, |_, _, _, v| v);
}

/// [`scale_into`], where the stored value is `finish(x, y, old, sample)`.
pub(super) fn scale_over(
    src: &[u8],
    sw: usize,
    sh: usize,
    dst: &mut [u8],
    dw: usize,
    dh: usize,
    finish: impl Fn(usize, usize, u64, u64) -> u64 + Sync,
) {
    let (kx, ky) = (sw as f32 / dw as f32, sh as f32 / dh as f32);
    let cols = taps(dw, sw, |i| (i as f32 + 0.5) * kx - 0.5);
    let rows = taps(dh, sh, |i| (i as f32 + 0.5) * ky - 0.5);
    resample(src, sw, dst, &cols, &rows, finish);
}

/// Averages `n` x `n` blocks of `src` (`w` wide) into `dst` (`sw` x `sh`, at most `w / n` by
/// `h / n`). A leftover strip at the right and bottom edges is left out.
pub(super) fn shrink(src: &[u8], w: usize, n: usize, dst: &mut [u8], sw: usize, sh: usize) {
    let stride = w * 4;
    let area = (n * n) as u32;
    par_rows(&mut dst[..sw * sh * 4], sw * 4, |y0, band| {
        let mut acc = vec![0u32; sw * 4];
        for (k, out) in band.chunks_exact_mut(sw * 4).enumerate() {
            acc.fill(0);
            for row in src[(y0 + k) * n * stride..][..n * stride].chunks_exact(stride) {
                for (a, block) in acc
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(row.chunks_exact(n * 4))
                {
                    for p in block.as_chunks::<4>().0 {
                        for c in 0..4 {
                            a[c] += p[c] as u32;
                        }
                    }
                }
            }
            for (o, a) in out.iter_mut().zip(&acc) {
                *o = ((a + area / 2) / area) as u8;
            }
        }
    });
}

/// `dst` = average of `src` and `src` scaled by `m` about its centre.
fn zoom_pass(src: &[u8], dst: &mut [u8], w: usize, h: usize, m: f32) {
    let about = |n: usize| {
        let c = n as f32 * 0.5;
        move |i: usize| c + (i as f32 + 0.5 - c) * m - 0.5
    };
    let cols = taps(w, w, about(w));
    let rows = taps(h, h, about(h));
    let stride = w * 4;
    resample(src, w, dst, &cols, &rows, |x, y, _, s| {
        ((load(src, y * stride + x * 4) + s + 0x0001_0001_0001_0001) >> 1) & LANES
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_item_effect_changes_pixels_repeatably() {
        let source = image::RgbaImage::from_fn(72, 64, |x, y| {
            let k = if (x / 9 + y / 7) % 2 == 0 { 176 } else { 0 };
            image::Rgba([k + (x % 70) as u8, k + (y % 56) as u8, k + 38, 255])
        });
        for &kind in Fx::ALL {
            let mut effect = Effect {
                fx: kind,
                amount: 0.82,
                size: 0.055,
                speed: 0.0,
                color: (kind != Fx::Glow).then_some(Color::rgb(214, 109, 67)),
                seed: 37,
            };
            let render = |effect: &Effect, frame| {
                let mut image = source.clone();
                apply_effect(&mut image, effect, frame as f64 / 30.0, 30.0, "layer-7");
                image
            };
            let image = render(&effect, 11);
            assert_ne!(image, source, "{kind:?} left pixels unchanged");
            assert_eq!(image, render(&effect, 11), "{kind:?} changed on repeat");
            if kind == Fx::Grain {
                assert_ne!(image, render(&effect, 12));
                effect.seed += 1;
                assert_ne!(image, render(&effect, 11));
                effect.speed = 3.0;
                assert_eq!(render(&effect, 10), render(&effect, 11));
            }
        }
    }

    #[test]
    fn tinted_glow_wraps_dark_red_ink_without_recoloring_it() {
        let ink = image::Rgba([255, 42, 36, 255]);
        let tint = Color::rgb(255, 12, 8);
        let source = RgbaImage::from_fn(64, 64, |x, y| {
            if (24..40).contains(&x) && (28..36).contains(&y) {
                ink
            } else {
                image::Rgba([0; 4])
            }
        });
        let mut effect = Effect {
            fx: Fx::Glow,
            amount: 1.0,
            size: 0.125,
            speed: 0.0,
            color: None,
            seed: 0,
        };
        let mut image = source.clone();
        apply_effect(&mut image, &effect, 0.0, 30.0, "ink");
        assert_eq!(image, source, "untinted bloom still needs bright pixels");

        effect.color = Some(tint);
        apply_effect(&mut image, &effect, 0.0, 30.0, "ink");
        let halo = image.get_pixel(32, 25);
        assert_eq!(halo.0[..3], [tint.r, tint.g, tint.b]);
        assert!(halo[3] > 0);
        assert_eq!(*image.get_pixel(32, 32), ink);
    }

    const FPS: f64 = 30.0;

    fn frame_t(i: i64, cut: f64) -> f64 {
        cut + i as f64 / FPS + EPS
    }

    #[test]
    fn tiles_reveal_every_pane_once_in_nine_frames() {
        let order = tile_order(seed("item-7"));
        assert_eq!(order, tile_order(seed("item-7")), "same id, same order");
        assert_ne!(
            order,
            tile_order(seed("item-8")),
            "another id shuffles differently"
        );
        let cut = 2.0;
        let duration = 9.0 / FPS;
        let mut white = Vec::new();
        let mut revealed_before = 0;
        for i in 0..9 {
            let p = progress(frame_t(i, cut), cut, duration).expect("inside the reveal");
            let step = tile_step(p);
            assert_eq!(step, i as usize, "one pane per frame");
            assert!(step >= revealed_before);
            revealed_before = step;
            white.push(order[step]);
        }
        white.sort();
        assert_eq!(
            white,
            (0..9).collect::<Vec<_>>(),
            "each pane white exactly once"
        );
        assert!(
            progress(frame_t(9, cut), cut, duration).is_none(),
            "done after 9 frames"
        );

        // A 6x6 layer after step 4: the first four panes show the picture, the fifth is white,
        // the rest are transparent.
        let mut layer = vec![10u8; 6 * 6 * 4];
        tiles(&mut layer, 6, 6, &order, 4);
        for (n, &p) in order.iter().enumerate() {
            let (x0, y0, _, _) = pane(p, 6, 6);
            let px = &layer[(y0 * 6 + x0) * 4..(y0 * 6 + x0) * 4 + 4];
            match n {
                0..4 => assert_eq!(px, [10, 10, 10, 10]),
                4 => assert_eq!(px, [255, 255, 255, 255]),
                _ => assert_eq!(px[3], 0),
            }
        }
    }

    #[test]
    fn negative_covers_two_frames_each_side_of_the_cut() {
        let duration = 4.0 / FPS;
        for cut in [1.0, 1.0 + 0.4 / FPS] {
            let on: Vec<i64> = (-5..5)
                .filter(|&i| {
                    // Frames on the 30 fps grid nearest the cut.
                    let t = (cut * FPS).ceil() / FPS + i as f64 / FPS + EPS;
                    negative_on(t, cut, duration)
                })
                .collect();
            assert_eq!(on.len(), 4, "cut {cut}: {on:?}");
            if cut == 1.0 {
                assert_eq!(on, vec![-2, -1, 0, 1]);
            }
        }
    }

    #[test]
    fn short_flash_is_solid_white_frames_from_the_cut() {
        let frame = 1.0 / FPS;
        let one: Vec<f32> = (-2..3)
            .map(|i| flash_amount(frame_t(i, 1.0), 1.0, frame, frame))
            .collect();
        assert_eq!(one, vec![0.0, 0.0, 1.0, 0.0, 0.0]);
        let long = flash_amount(frame_t(0, 1.0), 1.0, 0.3, frame);
        assert_eq!(long, 1.0);
        assert!(flash_amount(frame_t(-3, 1.0), 1.0, 0.3, frame) > 0.0);
    }

    #[test]
    fn whip_scales_follow_the_measured_steps() {
        let d = 4.0 / FPS;
        let got: Vec<f32> = (0..4)
            .map(|i| whip_scale(progress(1.0 - d + i as f64 / FPS + EPS, 1.0 - d, d).unwrap()))
            .collect();
        for (g, want) in got.iter().zip([1.15, 1.30, 1.45, 1.83]) {
            assert!((g - want).abs() < 0.01, "{got:?}");
        }
    }

    #[test]
    fn outline_only_outside_the_mask() {
        let (w, h) = (64usize, 64usize);
        let mut layer = vec![0u8; w * h * 4];
        for y in 22..42 {
            for x in 22..42 {
                layer[(y * w + x) * 4..(y * w + x) * 4 + 4].copy_from_slice(&[200, 30, 30, 255]);
            }
        }
        let before = layer.clone();
        Work::new().outline(&mut layer, w as u32, h as u32, 4.0);
        let px = |l: &[u8], x: usize, y: usize| {
            <[u8; 4]>::try_from(&l[(y * w + x) * 4..(y * w + x) * 4 + 4]).unwrap()
        };
        for y in 0..h {
            for x in 0..w {
                let inside = (22..42).contains(&x) && (22..42).contains(&y);
                let dx = (22i32 - x as i32).max(x as i32 - 41).max(0);
                let dy = (22i32 - y as i32).max(y as i32 - 41).max(0);
                let dist = ((dx * dx + dy * dy) as f32).sqrt();
                let p = px(&layer, x, y);
                if inside {
                    assert_eq!(p, px(&before, x, y), "inside changed at {x},{y}");
                } else if dist <= 3.0 {
                    assert_eq!(p, [255, 255, 255, 255], "edge missing at {x},{y}");
                } else if dist >= 5.5 {
                    assert_eq!(p[3], 0, "edge too wide at {x},{y}");
                }
            }
        }
    }

    #[test]
    fn glitch_is_deterministic() {
        let base: Vec<u8> = (0..64 * 48 * 4).map(|i| (i * 7 % 251) as u8).collect();
        let mut a = base.clone();
        let mut b = base.clone();
        glitch(&mut a, 64, 48, 42, 1.0);
        glitch(&mut b, 64, 48, 42, 1.0);
        assert_eq!(a, b);
        assert_ne!(a, base);
    }
}
