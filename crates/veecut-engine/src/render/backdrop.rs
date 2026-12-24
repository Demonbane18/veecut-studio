//! What shows behind a main-track picture where it does not reach (`Canvas.backdrop`): the
//! picture itself enlarged and blurred, a still image, or a gradient.

use std::ops::Range;

use anyhow::{Result, anyhow};
use fast_image_resize::images::{Image, ImageRef};
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use tiny_skia::{Paint, Pixmap, Transform};

use crate::project::{Color, Fill, Point, Rect};

use super::decode::{DecoderPool, FrameReq};
use super::fx::{self, par_rows};
use super::layer;

/// The part of a frame something opaque will cover, so nothing needs drawing there.
pub(super) type Hole = (Range<usize>, Range<usize>);

/// The picture a blurred backdrop is made from: the `content` of a straight-alpha layer.
pub(super) struct Source<'a> {
    pub px: &'a [u8],
    pub size: (u32, u32),
    pub content: Rect,
    pub alpha: bool,
}

/// The backdrop's buffers, kept from frame to frame.
#[derive(Default)]
pub(super) struct Backdrops {
    small: Vec<u8>,
    image: Vec<u8>,
    gradient: Option<((Color, Color, u32), Pixmap)>,
    resizer: Resizer,
}

impl Backdrops {
    /// Draws the picture's own blur into `target` outside `hole`, `amount` 0 to 1.
    pub fn blur(
        &mut self,
        target: &mut Pixmap,
        source: &Source,
        amount: f32,
        background: Color,
        hole: Option<Hole>,
        work: &mut fx::Work,
    ) -> Result<()> {
        let (w, h) = (target.width(), target.height());
        let amount = amount.clamp(0.0, 1.0);
        // Blurred on a smaller copy: half size is already barely soft, an eighth of it fast.
        let shrink = (2.0 + 6.0 * (2.0 * amount).min(1.0)).round() as u32;
        let (sw, sh) = ((w / shrink).max(2), (h / shrink).max(2));
        let (lw, lh) = (source.size.0 as f64, source.size.1 as f64);
        // The middle of the picture in the canvas's shape, and a little closer than that.
        let (cw, ch) = (
            (source.content.w as f64 * lw).clamp(1.0, lw),
            (source.content.h as f64 * lh).clamp(1.0, lh),
        );
        let aspect = w as f64 / h as f64;
        let (mut ww, mut wh) = if cw / ch > aspect {
            (ch * aspect, ch)
        } else {
            (cw, cw / aspect)
        };
        (ww, wh) = ((ww / 1.1).max(1.0), (wh / 1.1).max(1.0));
        let middle = |from: f32, len: f32, full: f64| (from as f64 + len as f64 * 0.5) * full;
        let x = (middle(source.content.x, source.content.w, lw) - ww * 0.5).clamp(0.0, lw - ww);
        let y = (middle(source.content.y, source.content.h, lh) - wh * 0.5).clamp(0.0, lh - wh);
        self.small.resize(sw as usize * sh as usize * 4, 0);
        let from = ImageRef::new(source.size.0, source.size.1, source.px, PixelType::U8x4)
            .map_err(|e| anyhow!("blurring the backdrop failed: {e}"))?;
        let mut into = Image::from_slice_u8(sw, sh, &mut self.small, PixelType::U8x4)
            .map_err(|e| anyhow!("blurring the backdrop failed: {e}"))?;
        let options = ResizeOptions::new()
            .resize_alg(ResizeAlg::Convolution(FilterType::Bilinear))
            .use_alpha(source.alpha)
            .crop(x, y, ww, wh);
        self.resizer
            .resize(&from, &mut into, &options)
            .map_err(|e| anyhow!("blurring the backdrop failed: {e}"))?;
        if source.alpha {
            over(&mut self.small, background);
        }
        let radius = (0.02 * amount + 0.12 * amount * amount) * sh as f32;
        work.blur(&mut self.small, sw, sh, radius, false);
        enlarge(&self.small, sw as usize, sh as usize, target, hole);
        Ok(())
    }

    /// Draws a still image, filling the canvas, into `target` outside `hole`.
    pub fn image(
        &mut self,
        target: &mut Pixmap,
        request: &FrameReq,
        background: Color,
        hole: Option<Hole>,
        pool: &mut DecoderPool,
    ) -> Result<()> {
        let alpha = pool.fill(
            request,
            1.0,
            Point::CENTER,
            target.width(),
            target.height(),
            &mut self.image,
        )?;
        if alpha {
            over(&mut self.image, background);
        }
        copy_around(&self.image, target, hole);
        Ok(())
    }

    /// Draws a gradient over the background color into `target` outside `hole`.
    pub fn gradient(
        &mut self,
        target: &mut Pixmap,
        (from, to, angle): (Color, Color, f32),
        background: Color,
        hole: Option<Hole>,
    ) {
        let (w, h) = (target.width(), target.height());
        let key = (from, to, angle.to_bits());
        let made = self
            .gradient
            .as_ref()
            .is_some_and(|(k, p)| *k == key && p.width() == w && p.height() == h);
        if !made {
            let Some(mut pixmap) = Pixmap::new(w, h) else {
                return;
            };
            let Color { r, g, b, .. } = background;
            pixmap.fill(tiny_skia::Color::from_rgba8(r, g, b, 255));
            let fill = Fill::Gradient {
                from,
                to,
                angle,
                radial: false,
            };
            let area = tiny_skia::Rect::from_xywh(0.0, 0.0, w as f32, h as f32);
            if let (Some(shader), Some(area)) =
                (layer::fill_shader(fill, w as f32, h as f32, 1.0), area)
            {
                let paint = Paint {
                    shader,
                    ..Paint::default()
                };
                pixmap.fill_rect(area, &paint, Transform::identity(), None);
            }
            self.gradient = Some((key, pixmap));
        }
        if let Some((_, pixmap)) = &self.gradient {
            copy_around(pixmap.data(), target, hole);
        }
    }
}

/// Puts a straight-alpha buffer over `color`, in place.
fn over(px: &mut [u8], color: Color) {
    let below = [color.r as u32, color.g as u32, color.b as u32];
    for p in px.as_chunks_mut::<4>().0 {
        let a = p[3] as u32;
        if a < 255 {
            for c in 0..3 {
                p[c] = ((p[c] as u32 * a + below[c] * (255 - a) + 127) / 255) as u8;
            }
            p[3] = 255;
        }
    }
}

/// Runs `draw(row, columns, pixels)` on every stretch of `target` outside `hole`.
fn around(
    target: &mut Pixmap,
    hole: Option<Hole>,
    draw: impl Fn(usize, Range<usize>, &mut [u8]) + Sync,
) {
    let w = target.width() as usize;
    let (cols, rows) = hole.unwrap_or((0..0, 0..0));
    par_rows(target.data_mut(), w * 4, |first, band| {
        for (k, line) in band.chunks_exact_mut(w * 4).enumerate() {
            let y = first + k;
            if rows.contains(&y) {
                draw(y, 0..cols.start, &mut line[..cols.start * 4]);
                draw(y, cols.end..w, &mut line[cols.end * 4..]);
            } else {
                draw(y, 0..w, line);
            }
        }
    });
}

fn copy_around(src: &[u8], target: &mut Pixmap, hole: Option<Hole>) {
    let stride = target.width() as usize * 4;
    around(target, hole, |y, cols, out| {
        let start = y * stride + cols.start * 4;
        out.copy_from_slice(&src[start..start + out.len()]);
    });
}

/// Scales the opaque `small` up into `target` with bilinear taps, outside `hole`.
fn enlarge(small: &[u8], sw: usize, sh: usize, target: &mut Pixmap, hole: Option<Hole>) {
    let (w, h) = (target.width() as usize, target.height() as usize);
    // The two source lines around output pixel `i` and how far between them it is, 0 to 255.
    // In 16.16 steps, so no pixel pays for a division.
    let tap = |i: usize, step: usize, from: usize| {
        let at = (i * step + step / 2).saturating_sub(1 << 15);
        let near = (at >> 16).min(from - 1);
        (near, (near + 1).min(from - 1), (at >> 8) as u32 & 255)
    };
    let (across, down) = ((sw << 16) / w, (sh << 16) / h);
    // Red and blue, and green and alpha, are weighed two at a time.
    let lerp = |a: u32, b: u32, f: u32| {
        const PAIR: u32 = 0x00ff_00ff;
        let rb = (a & PAIR) * (256 - f) + (b & PAIR) * f + 0x0080_0080;
        let ga = ((a >> 8) & PAIR) * (256 - f) + ((b >> 8) & PAIR) * f + 0x0080_0080;
        ((rb >> 8) & PAIR) | (ga & !PAIR)
    };
    let small = small.as_chunks::<4>().0;
    around(target, hole, |y, cols, out| {
        let (y0, y1, fy) = tap(y, down, sh);
        let (top, bottom) = (&small[y0 * sw..], &small[y1 * sw..]);
        for (x, p) in cols.zip(out.as_chunks_mut::<4>().0) {
            let (x0, x1, fx) = tap(x, across, sw);
            let at = |row: &[[u8; 4]], x: usize| u32::from_le_bytes(row[x]);
            let a = lerp(at(top, x0), at(top, x1), fx);
            let b = lerp(at(bottom, x0), at(bottom, x1), fx);
            *p = lerp(a, b, fy).to_le_bytes();
        }
    });
}
