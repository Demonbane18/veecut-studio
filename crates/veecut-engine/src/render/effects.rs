//! The effects people pick from a gallery: tape, lenses, prints, light and beats.
//!
//! Strength 0 leaves the picture alone. What moves goes by the time of the frame, never by a
//! clock, so preview and export agree, and it repeats without a jump: one round takes
//! `1 / speed` seconds, or [`TICKS`] changes for what flickers.

use std::f32::consts::{PI, TAU};

use image::RgbaImage;

use crate::project::{Color, Effect, Fx, ParamField, ParamValue};

use super::fx::{
    self, Leak, Map, Rng, Work, lerp, load, luma, mix_byte, mul255, par_rows, smoothstep, store,
    tap,
};

/// Changes after which a flickering effect starts over.
const TICKS: u64 = 48;

/// Draws one of the effects above on a straight-alpha picture. `canvas_h` is the height sizes are
/// fractions of, `key` varies the pattern from item to item.
pub(super) fn draw(
    img: &mut RgbaImage,
    canvas_h: u32,
    effect: &Effect,
    t: f64,
    fps: f64,
    key: u64,
    work: &mut Work,
) {
    let a = effect.amount.clamp(0.0, 1.0);
    let (w, h) = (img.width() as usize, img.height() as usize);
    let size = or_default(effect, ParamField::Size, effect.size).min(1.0) * canvas_h as f32;
    let speed = f64::from(or_default(effect, ParamField::Speed, effect.speed));
    // Where in its round a moving effect is.
    let round = (t * speed).rem_euclid(1.0) as f32;
    let seed = key ^ (u64::from(effect.seed) << 32);
    // A pixel at 1080p, for line widths and shifts.
    let unit = canvas_h as f32 / 1080.0;
    match effect.fx {
        Fx::Vhs => {
            let frames = (fps / speed).round().max(1.0);
            let frame = (t * fps).round().rem_euclid(frames) as u64;
            vhs(img, a, unit, round, seed ^ scatter(frame), &mut work.edge);
        }
        Fx::Fisheye => whole_pixels(img, |px| fisheye(px, w, h, a, &mut work.edge)),
        Fx::Mirror => par_rows(img, w * 4, |_, band| {
            let k = (a * 256.0) as u64;
            for line in band.chunks_exact_mut(w * 4) {
                for x in w.div_ceil(2)..w {
                    let v = lerp(load(line, x * 4), load(line, (w - 1 - x) * 4), k);
                    store(line, x * 4, v);
                }
            }
        }),
        Fx::ZoomBlur => whole_pixels(img, |px| zoom_blur(px, w, h, size, a, work)),
        Fx::LightLeak => {
            let light = Leak {
                phase: round,
                strength: a * 1.5,
                tint: effect.color,
                seed,
                ..Leak::default()
            };
            fx::leak(img, (w, h), &light, &mut work.light);
        }
        Fx::Dust => {
            let tick = (t * speed + 1e-4).floor().rem_euclid(TICKS as f64) as u64;
            dust(img, a, size, unit, seed, tick);
        }
        Fx::Duotone => duotone(img, a, effect.color.unwrap_or(Color::rgb(255, 226, 186))),
        Fx::Halftone => halftone(img, a, size.max(2.0)),
        Fx::Bars => {
            let color = effect.color.unwrap_or(Color::BLACK);
            let k = a * f32::from(color.a) / 255.0;
            let bar = (size.round() as usize).min(h.div_ceil(2));
            let rgb = [color.r, color.g, color.b];
            for line in (0..bar).chain(h - bar.min(h)..h) {
                let line = &mut (**img)[line * w * 4..(line + 1) * w * 4];
                for p in line.as_chunks_mut::<4>().0 {
                    for c in 0..3 {
                        p[c] = mix_byte(p[c], rgb[c], k);
                    }
                    p[3] = mix_byte(p[3], 255, k);
                }
            }
        }
        Fx::Pulse => {
            // Up fast, down slowly, and back where it began when the next beat hits.
            let up = smoothstep(round / 0.12);
            let down = (1.0 - (round - 0.12).max(0.0) / 0.88).powi(3);
            let zoom = 1.0 + 0.1 * a * up * down;
            whole_pixels(img, |px| {
                let map = Map::zoom(w, h, 1.0 / f64::from(zoom));
                fx::keep(px, &mut work.edge);
                fx::warp(&work.edge, (w, h), px, w, map, true, |_, _, v| v);
            });
        }
        Fx::Neon => neon(img, a, unit, size, effect.color, work),
        Fx::Mosaic => mosaic(img, a, size.round().max(1.0) as usize, &mut work.small),
        Fx::Vignette => vignette(img, a),
        Fx::Sharpen => sharpen(img, a, unit, &mut work.tmp),
        _ => unreachable!("fx.rs draws the others"),
    }
}

/// The value given, or for 0 the default the effect's list of settings names.
pub(super) fn or_default(effect: &Effect, field: ParamField, value: f32) -> f32 {
    if value > 0.0 {
        return value;
    }
    effect
        .fx
        .params()
        .iter()
        .find_map(|p| match p.default {
            ParamValue::Number(number) if p.field == field => Some(number as f32),
            _ => None,
        })
        .unwrap_or(0.0)
}

fn scatter(n: u64) -> u64 {
    (n + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15)
}

/// Runs `f` on premultiplied pixels, for effects that mix neighbours.
fn whole_pixels(img: &mut RgbaImage, f: impl FnOnce(&mut [u8])) {
    let w = img.width() as usize;
    let clear = img.as_chunks::<4>().0.iter().any(|p| p[3] != 255);
    if clear {
        fx::premultiply(img, w);
    }
    f(img);
    if clear {
        fx::unpremultiply(img, w);
    }
}

/// Tape: the colour lags behind the light and smears, lines wobble, a noisy band rolls up the
/// picture and the last lines tear where the heads switch.
fn vhs(img: &mut RgbaImage, a: f32, unit: f32, round: f32, seed: u64, original: &mut Vec<u8>) {
    let (w, h) = (img.width() as usize, img.height() as usize);
    fx::keep(img, original);
    let src = &*original;
    let turn = round * TAU;
    // From below the picture to above it, so the band is out of sight when a round ends.
    let band_h = h as f32 * 0.07;
    let band_y = h as f32 + band_h - round * (h as f32 + 2.0 * band_h);
    let lag = (10.0 * unit * a).round() as usize;
    let smear = (13.0 * unit * a).round() as usize;
    let group = (2.0 * unit).round().max(1.0) as usize;
    par_rows(img, w * 4, |y0, rows| {
        let mut chroma = vec![[0i32; 2]; w + 1];
        for (k, line) in rows.chunks_exact_mut(w * 4).enumerate() {
            let y = y0 + k;
            let mut rng = Rng::new(seed ^ scatter((y / group) as u64));
            let down = y as f32 / unit;
            let in_band = (1.0 - ((y as f32 - band_y) / band_h).abs()).max(0.0);
            let torn = smoothstep((y as f32 / h as f32 - 0.985) / 0.01);
            let shift = 2.2 * (down * 0.011 + turn * 2.0).sin()
                + 0.9 * (down * 0.047 - turn * 3.0).sin()
                + rng.range(-0.7, 0.7)
                + rng.range(6.0, 26.0) * in_band * in_band
                + rng.range(18.0, 60.0) * torn;
            let shift = (shift * unit * a).round() as isize;
            let row = &src[y * w * 4..(y + 1) * w * 4];
            let at = |x: isize| &row[x.clamp(0, w as isize - 1) as usize * 4..][..4];
            // Running sums of the colour, so its smear costs the same at any width.
            for x in 0..w {
                let p = at(x as isize - shift);
                let y = i32::from(luma(p));
                let [r, b] = chroma[x];
                chroma[x + 1] = [r + i32::from(p[0]) - y, b + i32::from(p[2]) - y];
            }
            let noisy = 9.0 * a + 70.0 * a * in_band * in_band;
            let dim = if (y / group).is_multiple_of(2) {
                1.0
            } else {
                1.0 - 0.07 * a
            };
            let mut noise = 0.0;
            for (x, o) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                if o[3] == 0 {
                    continue;
                }
                if x.is_multiple_of(2 * group) {
                    noise = rng.range(-1.0, 1.0);
                    noise = noise * noise * noise * noisy;
                    if in_band > 0.0 && rng.range(0.0, 1.0) < 0.05 * in_band * a {
                        noise = 150.0;
                    }
                }
                let (from, to) = (
                    x.saturating_sub(lag + smear),
                    (x + smear + 1).saturating_sub(lag).clamp(1, w),
                );
                let n = (to - from) as f32;
                let red = (chroma[to][0] - chroma[from][0]) as f32 / n;
                let blue = (chroma[to][1] - chroma[from][1]) as f32 / n;
                let x = x as isize - shift;
                let (here, near) = (luma(at(x)) as f32, luma(at(x - 1 - unit as isize)) as f32);
                // Softened, with a pale ghost of each edge and lifted blacks.
                let light = here + (near - here) * 0.35 * a;
                let light = (light + (14.0 - light * 0.05) * a + noise) * dim;
                let green = -(54.0 * red + 19.0 * blue) / 183.0;
                let gain = 1.0 + 0.15 * a;
                o[0] = (light + red * gain) as u8;
                o[1] = (light + green * gain) as u8;
                o[2] = (light + blue * gain) as u8;
            }
        }
    });
}

/// Enlarges the middle and leaves the corners where they are, so nothing empty shows.
fn fisheye(px: &mut [u8], w: usize, h: usize, a: f32, original: &mut Vec<u8>) {
    fx::keep(px, original);
    let src = &*original;
    let (cx, cy) = (w as f32 * 0.5, h as f32 * 0.5);
    let corner = 1.0 / (cx * cx + cy * cy);
    par_rows(px, w * 4, |y0, band| {
        for (k, line) in band.chunks_exact_mut(w * 4).enumerate() {
            let dy = (y0 + k) as f32 + 0.5 - cy;
            for (x, p) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let dx = x as f32 + 0.5 - cx;
                let out = (dx * dx + dy * dy) * corner;
                let k = 1.0 - 0.62 * a * (1.0 - out);
                let (sx, sy) = (cx + dx * k - 0.5, cy + dy * k - 0.5);
                let v = tap(
                    src,
                    w,
                    h,
                    (sx * 65536.0) as i32,
                    (sy * 65536.0) as i32,
                    true,
                );
                // Glass darkens a little toward its rim.
                let v = lerp(v, v & (0xFF << 48), (out * out * 70.0 * a) as u64);
                store(p, 0, v);
            }
        }
    });
}

/// `streak` is how far the picture smears at the corners. Its middle stays sharp.
fn zoom_blur(px: &mut [u8], w: usize, h: usize, streak: f32, a: f32, work: &mut Work) {
    let half = (w.div_ceil(2), h.div_ceil(2));
    let (cx, cy) = (w as f32 * 0.5, h as f32 * 0.5);
    let corner = cx.hypot(cy);
    let zoom = f64::from(streak / corner);
    let mut small = std::mem::take(&mut work.small);
    small.resize(half.0 * half.1 * 4, 0);
    let map = Map::default().enlarged(w as f64 / half.0 as f64, h as f64 / half.1 as f64);
    fx::warp(px, (w, h), &mut small, half.0, map, true, |_, _, v| v);
    work.smear(&mut small, half, streak * 0.5, true, |k| {
        Map::zoom(half.0, half.1, (-zoom * f64::from(k)).exp())
    });
    fx::scale_over(&small, half.0, half.1, px, w, h, |x, y, sharp, blurred| {
        let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
        let smeared = (dx * dx + dy * dy).sqrt() / corner * streak;
        lerp(
            sharp,
            blurred,
            (smoothstep((smeared - 1.0) / 7.0) * a * 256.0) as u64,
        )
    });
    work.small = small;
}

/// Specks, hairs and scratches of a worn film print, new ones on every tick.
fn dust(img: &mut RgbaImage, a: f32, size: f32, unit: f32, seed: u64, tick: u64) {
    let (w, h) = (img.width() as f32, img.height() as f32);
    let mut rng = Rng::new(seed ^ scatter(tick));
    let ink = |rng: &mut Rng| {
        if rng.below(5) < 3 {
            [22, 18, 14]
        } else {
            [244, 238, 226]
        }
    };
    for _ in 0..12 + rng.below(16) {
        let ink = ink(&mut rng);
        let (x, y) = (rng.range(0.0, w), rng.range(0.0, h));
        // Mostly small ones.
        let r = (size * rng.range(0.35, 1.0).powi(2)).max(0.7 * unit);
        let (long, turn) = (rng.range(0.5, 1.0), rng.range(0.0, PI));
        let (sin, cos) = turn.sin_cos();
        stamp(img, (x - r, y - r, x + r, y + r), ink, a * 0.8, |px, py| {
            let (dx, dy) = (px - x, py - y);
            let (u, v) = (dx * cos + dy * sin, (dy * cos - dx * sin) / long);
            (r - (u * u + v * v).sqrt()) * long + 0.5
        });
    }
    for _ in 0..rng.below(3) {
        let ink = ink(&mut rng);
        let (x, y) = (rng.range(0.0, w), rng.range(0.0, h));
        let (reach, bend) = (size * rng.range(5.0, 14.0), rng.range(-0.9, 0.9));
        let (sin, cos) = rng.range(0.0, TAU).sin_cos();
        let thick = (size * 0.16).max(0.7 * unit);
        let r = reach + thick;
        stamp(img, (x - r, y - r, x + r, y + r), ink, a * 0.7, |px, py| {
            // A shallow curve along the hair's own axis.
            let (dx, dy) = (px - x, py - y);
            let (u, v) = (dx * cos + dy * sin, dy * cos - dx * sin);
            let off = v - bend * (u * u / reach - reach * 0.5);
            let ends = (reach - u.abs()).min(1.0);
            let slope = 1.0 + (2.0 * bend * u / reach).powi(2);
            (thick - off.abs() / slope.sqrt() + 0.5).min(ends)
        });
    }
    // A scratch runs through several frames in nearly the same place.
    let mut held = Rng::new(seed ^ scatter(1000 + tick / 6));
    if held.below(3) == 0 {
        let x = held.range(0.1, 0.9) * w + rng.range(-1.5, 1.5) * unit;
        let r = 0.9 * unit;
        stamp(
            img,
            (x - r, 0.0, x + r, h),
            [240, 236, 226],
            a * 0.35,
            |px, _| r - (px - x).abs() + 0.5,
        );
    }
}

/// Paints `ink` where `cover` is above 0, inside `(left, top, right, bottom)`.
fn stamp(
    img: &mut RgbaImage,
    (left, top, right, bottom): (f32, f32, f32, f32),
    ink: [u8; 3],
    a: f32,
    cover: impl Fn(f32, f32) -> f32,
) {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let clip = |v: f32, n: usize| (v.max(0.0) as usize).min(n);
    for y in clip(top - 1.0, h)..clip(bottom + 2.0, h) {
        for x in clip(left - 1.0, w)..clip(right + 2.0, w) {
            let k = cover(x as f32 + 0.5, y as f32 + 0.5).clamp(0.0, 1.0) * a;
            if k > 0.0 {
                let p = &mut (**img)[(y * w + x) * 4..][..4];
                for c in 0..3 {
                    p[c] = mix_byte(p[c], ink[c], k);
                }
            }
        }
    }
}

fn duotone(img: &mut RgbaImage, a: f32, light: Color) {
    let (dark, light) = (
        [20.0, 22.0, 86.0],
        [light.r, light.g, light.b].map(f32::from),
    );
    let k = (a * 256.0) as u64;
    let table: [u64; 256] = std::array::from_fn(|l| {
        // A little extra contrast keeps faces readable in two colours.
        let l = l as f32 / 255.0;
        let l = (l + 0.9 * (smoothstep(l) - l)).powf(0.9);
        (0..3).fold(0, |v, c| {
            v | ((dark[c] + (light[c] - dark[c]) * l).round() as u64) << (c * 16)
        })
    });
    let stride = img.width() as usize * 4;
    par_rows(img, stride, |_, band| {
        for p in band.as_chunks_mut::<4>().0 {
            let v = load(p, 0);
            let two = table[luma(p) as usize] | (v & (0xFF << 48));
            store(p, 0, lerp(v, two, k));
        }
    });
}

/// Ink dots on cream paper, on a screen turned like a newspaper's. The dots grow with the darkness
/// until only specks of paper are left between them.
fn halftone(img: &mut RgbaImage, a: f32, pitch: f32) {
    const PAPER: u64 = 252 | 245 << 16 | 228 << 32;
    let (sin, cos) = 0.52f32.sin_cos();
    let (across, down) = (cos / pitch * 256.0, sin / pitch * 256.0);
    // One round of the screen, high in the middle of a dot.
    let wave: [f32; 256] = std::array::from_fn(|i| (i as f32 / 256.0 * TAU).cos() * 0.25 + 0.25);
    let k = (a * 256.0) as u64;
    let stride = img.width() as usize * 4;
    par_rows(img, stride, |y0, band| {
        for (row, line) in band.chunks_exact_mut(stride).enumerate() {
            let y = (y0 + row) as f32 + 0.5;
            for (x, p) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let x = x as f32 + 0.5;
                let (u, v) = (x * across + y * down, y * across - x * down);
                let screen =
                    wave[(u as i32 & 255) as usize] + wave[(v.floor() as i32 & 255) as usize];
                let light = luma(p) as f32 / 255.0;
                let cover = (screen - light * 1.06 + 0.06) * pitch * 0.5 + 0.5;
                // Ink is deeper than the light it stands for.
                let deep = |c: u8| {
                    let gray = light * 255.0;
                    (gray * 0.8 + (c as f32 - gray) * 1.4).clamp(0.0, 255.0) as u64
                };
                let ink = deep(p[0]) | deep(p[1]) << 16 | deep(p[2]) << 32;
                let print = lerp(PAPER, ink, (cover.clamp(0.0, 1.0) * 256.0) as u64);
                let v = load(p, 0);
                store(p, 0, lerp(v, print | (v & (0xFF << 48)), k));
            }
        }
    });
}

fn neon(img: &mut RgbaImage, a: f32, unit: f32, spread: f32, tint: Option<Color>, work: &mut Work) {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let mut light = std::mem::take(&mut work.edge);
    light.resize(w * h * 4, 0);
    // The brightness alone, softened a little by taking each edge over a few pixels.
    let gray = plane(img, &mut work.tmp);
    let r = (1.4 * unit).round().max(1.0) as isize;
    let src = &**img;
    par_rows(&mut light, w * 4, |y0, band| {
        for (k, line) in band.chunks_exact_mut(w * 4).enumerate() {
            let y = (y0 + k) as isize;
            let row = |dy: isize| &gray[(y + dy).clamp(0, h as isize - 1) as usize * w..][..w];
            let (up, mid, down) = (row(-r), row(0), row(r));
            for (x, o) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let (l, m) = (
                    (x as isize - r).max(0) as usize,
                    (x + r as usize).min(w - 1),
                );
                let v = |row: &[u8], x: usize| row[x] as i32;
                let gx =
                    v(up, m) + 2 * v(mid, m) + v(down, m) - v(up, l) - 2 * v(mid, l) - v(down, l);
                let gy =
                    v(down, l) + 2 * v(down, x) + v(down, m) - v(up, l) - 2 * v(up, x) - v(up, m);
                let edge = smoothstep((gx.abs() + gy.abs() - 50) as f32 / 330.0);
                let p = &src[(y as usize * w + x) * 4..][..4];
                let edge = edge * p[3] as f32;
                let rgb = match tint {
                    Some(c) => [c.r, c.g, c.b].map(|c| c as f32 / 255.0),
                    None => {
                        // The picture's own colour at full brightness, and further from gray.
                        let l = gray[y as usize * w + x] as f32;
                        let vivid = [p[0], p[1], p[2]].map(|c| (l + (c as f32 - l) * 2.4).max(0.0));
                        let top = vivid[0].max(vivid[1]).max(vivid[2]).max(1.0);
                        vivid.map(|c| c / top)
                    }
                };
                let [r, g, b] = rgb.map(|c| (c * edge) as u8);
                *o = [r, g, b, 255];
            }
        }
    });
    work.edge = light;
    let mut glow = std::mem::take(&mut work.glow);
    fx::keep(&work.edge, &mut glow);
    work.blur(&mut glow, w as u32, h as u32, spread, false);
    let (line, soft) = (&work.edge, &glow);
    par_rows(img, w * 4, |y0, band| {
        let at = y0 * w * 4;
        for (i, p) in band.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let i = at + i * 4;
            for c in 0..3 {
                let lit = p[c] as u32 * 34 / 256 + line[i + c] as u32 + soft[i + c] as u32 * 9 / 4;
                p[c] = mix_byte(p[c], lit.min(255) as u8, a);
            }
        }
    });
    work.glow = glow;
}

/// Blocks of the mean colour under them.
fn mosaic(img: &mut RgbaImage, a: f32, n: usize, small: &mut Vec<u8>) {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let n = n.min(w.min(h));
    if n < 2 {
        return;
    }
    let (sw, sh) = (w / n, h / n);
    small.resize(sw * sh * 4, 0);
    whole_pixels(img, |px| {
        fx::shrink(px, w, n, small, sw, sh);
        let small = &*small;
        let k = (a * 256.0) as u64;
        par_rows(px, w * 4, |y0, band| {
            for (row, line) in band.chunks_exact_mut(w * 4).enumerate() {
                let blocks = &small[((y0 + row) / n).min(sh - 1) * sw * 4..][..sw * 4];
                for (x, part) in line.chunks_mut(n * 4).enumerate() {
                    let block = load(blocks, x.min(sw - 1) * 4);
                    for p in part.as_chunks_mut::<4>().0 {
                        let v = load(p, 0);
                        store(p, 0, lerp(v, block, k));
                    }
                }
            }
        });
    });
}

fn vignette(img: &mut RgbaImage, a: f32) {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let away = |i: usize, n: usize| ((i as f32 + 0.5) / n as f32 * 2.0 - 1.0).powi(2);
    // By the squared distance from the middle, which is 2 in the corners.
    let table: [u32; 257] = std::array::from_fn(|i| {
        let d = (i as f32 / 128.0).sqrt();
        ((1.0 - 0.78 * a * smoothstep((d - 0.35) / 1.15)) * 255.0).round() as u32
    });
    let cols: Vec<f32> = (0..w).map(|x| away(x, w)).collect();
    par_rows(img, w * 4, |y0, band| {
        for (k, line) in band.chunks_exact_mut(w * 4).enumerate() {
            let down = away(y0 + k, h);
            for (p, across) in line.as_chunks_mut::<4>().0.iter_mut().zip(&cols) {
                let gain = table[((across + down) * 128.0) as usize];
                for v in &mut p[..3] {
                    *v = mul255(u32::from(*v), gain);
                }
            }
        }
    });
}

/// Lifts what differs from its surroundings, in brightness only so edges get no coloured rims.
fn sharpen(img: &mut RgbaImage, a: f32, unit: f32, gray: &mut Vec<u8>) {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let gray = plane(img, gray);
    let r = unit.round().max(1.0) as usize;
    par_rows(img, w * 4, |y0, band| {
        for (k, line) in band.chunks_exact_mut(w * 4).enumerate() {
            let y = y0 + k;
            let row = |y: usize| &gray[y.min(h - 1) * w..][..w];
            let (up, mid, down) = (row(y.saturating_sub(r)), row(y), row(y + r));
            for (x, p) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let (l, m) = (x.saturating_sub(r), (x + r).min(w - 1));
                let side = |row: &[u8]| row[l] as i32 + 2 * row[x] as i32 + row[m] as i32;
                let detail = 16 * mid[x] as i32 - side(up) - 2 * side(mid) - side(down);
                let lift = (detail as f32 / 16.0 * 2.2 * a).clamp(-48.0, 48.0) as i32;
                for v in &mut p[..3] {
                    *v = (*v as i32 + lift).clamp(0, 255) as u8;
                }
            }
        }
    });
}

/// The brightness of each pixel, one byte each.
fn plane<'a>(img: &RgbaImage, out: &'a mut Vec<u8>) -> &'a [u8] {
    let w = img.width() as usize;
    out.resize(w * img.height() as usize, 0);
    par_rows(out, w, |y0, band| {
        let from = &(**img)[y0 * w * 4..][..band.len() * 4];
        for (o, p) in band.iter_mut().zip(from.as_chunks::<4>().0) {
            *o = luma(p);
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::fx::apply_effect;

    fn picture() -> RgbaImage {
        RgbaImage::from_fn(96, 160, |x, y| {
            let k = if (x / 9 + y / 7) % 2 == 0 { 150 } else { 10 };
            let a = if x > 80 { 0 } else { 255 };
            image::Rgba([k + (x % 90) as u8, k + (y % 100) as u8, 180 - k, a])
        })
    }

    fn drawn(fx: Fx, amount: f32, speed: f32, t: f64) -> RgbaImage {
        let mut img = picture();
        let effect = Effect {
            fx,
            amount,
            size: 0.0,
            speed,
            color: None,
            seed: 5,
        };
        apply_effect(&mut img, &effect, t, 30.0, "item");
        img
    }

    #[test]
    fn no_strength_leaves_the_picture_and_little_strength_nearly_does() {
        for &fx in &Fx::ALL[10..] {
            assert_eq!(drawn(fx, 0.0, 0.0, 0.4), picture(), "{fx:?}");
            // How far the pixels that can be seen are from what they were.
            let far = |a: &RgbaImage| -> f64 {
                let before = picture();
                let seen = a.pixels().zip(before.pixels()).filter(|(a, _)| a[3] > 0);
                let sum: u32 = seen
                    .map(|(a, b)| (0..4).map(|c| u32::from(a[c].abs_diff(b[c]))).sum::<u32>())
                    .sum();
                sum as f64 / a.len() as f64
            };
            let (little, much) = (
                far(&drawn(fx, 0.03, 0.0, 0.4)),
                far(&drawn(fx, 1.0, 0.0, 0.4)),
            );
            assert!(little <= much * 0.3, "{fx:?}: {little} against {much}");
        }
    }

    #[test]
    fn pictures_of_any_size_get_through() {
        for (w, h) in [(1, 1), (2, 3), (3, 64), (65, 33)] {
            for &fx in &Fx::ALL[10..] {
                for size in [0.0, 1.0] {
                    let mut img = RgbaImage::from_pixel(w, h, image::Rgba([90, 120, 60, 255]));
                    let effect = Effect {
                        fx,
                        amount: 1.0,
                        size,
                        speed: 0.0,
                        color: None,
                        seed: 0,
                    };
                    // As on a small layer of a large canvas.
                    fx::apply_effect_at_height(&mut img, 1920, &effect, 0.3, 30.0, "item");
                    assert_eq!(img.get_pixel(0, 0)[3], 255, "{fx:?} {w}x{h}");
                }
            }
        }
    }

    #[test]
    fn moving_effects_come_round_to_the_same_picture() {
        for (fx, speed, round) in [
            (Fx::Vhs, 0.5, 2.0),
            (Fx::LightLeak, 0.5, 2.0),
            (Fx::Pulse, 2.0, 0.5),
            (Fx::Dust, 24.0, 2.0),
        ] {
            let at = |t: f64| drawn(fx, 1.0, speed, t);
            let largest = |a: &RgbaImage, b: &RgbaImage| {
                a.iter()
                    .zip(b.iter())
                    .map(|(a, b)| a.abs_diff(*b))
                    .max()
                    .unwrap()
            };
            for t in [0.0, 0.2, 7.0 / 30.0] {
                let off = largest(&at(t), &at(t + round));
                // The phase of a wave may differ in its last digit.
                assert!(off <= 1, "{fx:?} at {t}: {off}");
            }
            assert!(largest(&at(0.1), &at(0.3)) > 1, "{fx:?} does not move");
        }
    }
}
