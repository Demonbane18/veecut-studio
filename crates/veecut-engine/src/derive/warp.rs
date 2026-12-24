//! Draws every frame of a clip through a moving window: shifted, turned, closer or cropped.

use std::path::Path;
use std::sync::LazyLock;

use anyhow::Result;

use super::frames::{Video, bytes};
use super::sound::{Pcm, RATE};
use super::{Job, Shot};
use crate::render::fx::par_rows;

/// The part of a picture that fills the new one.
#[derive(Clone, Copy, Debug)]
pub(super) struct View {
    /// What is in the middle, in pixels from the picture's own middle.
    pub x: f64,
    pub y: f64,
    /// Radians.
    pub turn: f64,
    /// Pixels of the picture for each new pixel.
    pub scale: f64,
}

/// Writes the used part of a clip's file to `out`, `size` pixels large, with frame `i` drawn
/// through `view(i)`, and the sound as it is.
pub(super) fn redraw(
    job: &mut Job,
    shot: &Shot,
    video: &Video,
    out: &Path,
    size: (usize, usize),
    view: impl Fn(usize) -> View,
) -> Result<()> {
    let count = video.count(shot.to - shot.from);
    let sound = if shot.asset.has_audio {
        let len = (count as f64 / video.fps * f64::from(RATE)).round() as usize;
        Some(Pcm::read(&shot.file, shot.from, shot.to)?.part(0, len)?)
    } else {
        None
    };
    let mut reader = video.read(shot.from, count)?;
    let mut writer = video.write(out, video.fps, size, sound.as_ref())?;
    let source = (video.width, video.height);
    let mut frame = vec![0; video.bytes()];
    let mut drawn = vec![0; bytes(size.0, size.1, video.planar())];
    for i in 0..count {
        job.step(i as f64 / count as f64)?;
        reader.next(&mut frame)?;
        let view = view(i);
        if video.planar() {
            let (luma, chroma) = frame.split_at(source.0 * source.1);
            let (new_luma, new_chroma) = drawn.split_at_mut(size.0 * size.1);
            draw::<1>(luma, source, new_luma, size, view);
            let half = |(w, h): (usize, usize)| (w / 2, h / 2);
            let small = View {
                x: view.x / 2.0,
                y: view.y / 2.0,
                ..view
            };
            let planes = chroma.chunks_exact(source.0 * source.1 / 4);
            for (from, to) in planes.zip(new_chroma.chunks_exact_mut(size.0 * size.1 / 4)) {
                draw::<1>(from, half(source), to, half(size), small);
            }
        } else {
            draw::<4>(&frame, source, &mut drawn, size, view);
        }
        writer.add(&drawn)?;
    }
    drop(reader);
    writer.finish()
}

/// Weights of the four pixels around a point, for 256 places between two pixels (Catmull-Rom).
/// They add up to 1024.
static WEIGHTS: LazyLock<Vec<[i32; 4]>> = LazyLock::new(|| {
    (0..256)
        .map(|i| {
            let t = f64::from(i) / 256.0;
            let (t2, t3) = (t * t, t * t * t);
            let exact = [
                -0.5 * t + t2 - 0.5 * t3,
                1.0 - 2.5 * t2 + 1.5 * t3,
                0.5 * t + 2.0 * t2 - 1.5 * t3,
                -0.5 * t2 + 0.5 * t3,
            ];
            let mut w = exact.map(|w| (w * 1024.0).round() as i32);
            // What rounding took goes to the nearer middle pixel.
            w[if t < 0.5 { 1 } else { 2 }] += 1024 - w.iter().sum::<i32>();
            w
        })
        .collect()
});

/// Draws `src` into `dst` through `view`. Past the edges the picture's last pixels go on.
fn draw<const N: usize>(
    src: &[u8],
    (sw, sh): (usize, usize),
    dst: &mut [u8],
    (dw, dh): (usize, usize),
    view: View,
) {
    // Places are counted in 1/65536 of a pixel.
    const ONE: f64 = 65536.0;
    let weights = WEIGHTS.as_slice();
    let (sin, cos) = view.turn.sin_cos();
    let (along, across) = (cos * view.scale, sin * view.scale);
    let (step_x, step_y) = ((along * ONE).round() as i64, (across * ONE).round() as i64);
    let middle = |side: usize| (side as f64 - 1.0) / 2.0;
    let row_len = sw * N;
    let (last_x, last_y) = (sw as i64 - 1, sh as i64 - 1);
    par_rows(dst, dw * N, |first, band| {
        for (row, line) in band.chunks_exact_mut(dw * N).enumerate() {
            let (x, y) = (-middle(dw), (first + row) as f64 - middle(dh));
            let from_x = middle(sw) + view.x + along * x - across * y;
            let from_y = middle(sh) + view.y + across * x + along * y;
            // Half of 1/256 more, so cutting off the rest rounds.
            let mut fx = (from_x * ONE).round() as i64 + 128;
            let mut fy = (from_y * ONE).round() as i64 + 128;
            for out in line.as_chunks_mut::<N>().0 {
                // The first of four columns and rows.
                let (ix, iy) = ((fx >> 16) - 1, (fy >> 16) - 1);
                let wx = weights[(fx >> 8 & 255) as usize];
                let wy = weights[(fy >> 8 & 255) as usize];
                (fx, fy) = (fx + step_x, fy + step_y);
                if ix >= 0 && iy >= 0 && ix + 3 <= last_x && iy + 3 <= last_y {
                    let start = iy as usize * row_len + ix as usize * N;
                    let near = &src[start..start + 3 * row_len + 4 * N];
                    let (one, two, three) = (row_len, 2 * row_len, 3 * row_len);
                    for (c, out) in out.iter_mut().enumerate() {
                        let sum = four::<N>(&near[c..], wx) * wy[0]
                            + four::<N>(&near[one + c..], wx) * wy[1]
                            + four::<N>(&near[two + c..], wx) * wy[2]
                            + four::<N>(&near[three + c..], wx) * wy[3];
                        *out = level(sum);
                    }
                } else {
                    for (c, out) in out.iter_mut().enumerate() {
                        let mut sum = 0;
                        for (y, wy) in (iy..).zip(wy) {
                            let row = y.clamp(0, last_y) as usize * row_len + c;
                            for (x, wx) in (ix..).zip(wx) {
                                let at = row + x.clamp(0, last_x) as usize * N;
                                sum += i32::from(src[at]) * wx * wy;
                            }
                        }
                        *out = level(sum);
                    }
                }
            }
        }
    });
}

/// The weighted sum of four neighbours in a row. This and [`draw`] are written out where they could
/// be loops: they run for every pixel of every frame.
#[inline(always)]
fn four<const N: usize>(row: &[u8], w: [i32; 4]) -> i32 {
    let row = &row[..3 * N + 1];
    i32::from(row[0]) * w[0]
        + i32::from(row[N]) * w[1]
        + i32::from(row[2 * N]) * w[2]
        + i32::from(row[3 * N]) * w[3]
}

/// A weighted sum, 1024 x 1024 times too large, as a brightness.
#[inline(always)]
fn level(sum: i32) -> u8 {
    ((sum + (1 << 19)) >> 20).clamp(0, 255) as u8
}
