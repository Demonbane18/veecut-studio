//! How the camera moves from frame to frame. Measured on small grey pictures: points all over the
//! picture are followed from one frame to the next, and the move most of them agree on is the
//! camera's, so somebody who walks through the shot does not count.

use std::num::NonZero;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use super::Job;
use super::frames::Video;

/// Longer side of the pictures the motion is measured on.
const SIDE: f64 = 480.0;

/// One picture at one size.
pub(super) struct Plane {
    pub w: usize,
    pub h: usize,
    px: Vec<u8>,
}

impl Plane {
    /// The brightness between pixels.
    #[inline]
    pub fn at(&self, x: f32, y: f32) -> f32 {
        let x = x.clamp(0.0, (self.w - 1) as f32);
        let y = y.clamp(0.0, (self.h - 1) as f32);
        let (ix, iy) = ((x as usize).min(self.w - 2), (y as usize).min(self.h - 2));
        let (fx, fy) = (x - ix as f32, y - iy as f32);
        let i = iy * self.w + ix;
        let (top, low) = (&self.px[i..i + 2], &self.px[i + self.w..i + self.w + 2]);
        let row = |r: &[u8]| f32::from(r[0]) + (f32::from(r[1]) - f32::from(r[0])) * fx;
        let (top, low) = (row(top), row(low));
        top + (low - top) * fy
    }

    fn half(&self) -> Plane {
        let (w, h) = (self.w / 2, self.h / 2);
        let mut px = Vec::with_capacity(w * h);
        for y in 0..h {
            let rows = &self.px[2 * y * self.w..][..2 * self.w];
            let (top, low) = rows.split_at(self.w);
            for (a, b) in top.as_chunks::<2>().0.iter().zip(low.as_chunks::<2>().0) {
                let sum = [a[0], a[1], b[0], b[1]].map(u16::from).iter().sum::<u16>();
                px.push(((sum + 2) / 4) as u8);
            }
        }
        Plane { w, h, px }
    }
}

/// A picture and its halves, the largest first.
type Scales = Vec<Plane>;

fn scales(px: Vec<u8>, (w, h): (usize, usize)) -> Scales {
    let mut all = vec![Plane { w, h, px }];
    while all.len() < 4 {
        let last = &all[all.len() - 1];
        if last.w.min(last.h) < 48 {
            break;
        }
        all.push(last.half());
    }
    all
}

/// A move of the whole picture about its middle: a shift in pixels, a turn in radians, and growth
/// as the natural logarithm of its scale.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Move {
    pub x: f64,
    pub y: f64,
    pub turn: f64,
    pub grow: f64,
}

impl Move {
    pub(super) fn map(self, f: impl Fn(f64) -> f64) -> Move {
        Move {
            x: f(self.x),
            y: f(self.y),
            turn: f(self.turn),
            grow: f(self.grow),
        }
    }

    pub(super) fn with(self, other: Move, f: impl Fn(f64, f64) -> f64) -> Move {
        Move {
            x: f(self.x, other.x),
            y: f(self.y, other.y),
            turn: f(self.turn, other.turn),
            grow: f(self.grow, other.grow),
        }
    }

    /// Where a point given from the picture's middle goes.
    pub(super) fn apply(self, x: f64, y: f64) -> (f64, f64) {
        let scale = self.grow.exp();
        let (sin, cos) = self.turn.sin_cos();
        (
            scale * (cos * x - sin * y) + self.x,
            scale * (sin * x + cos * y) + self.y,
        )
    }
}

/// Size of the small pictures of a video.
pub(super) fn small(video: &Video) -> (usize, usize) {
    let (w, h) = (video.width as f64, video.height as f64);
    let scale = (SIDE / w.max(h)).min(1.0);
    let even = |side: f64| ((side * scale / 2.0).round() as usize * 2).max(16);
    (even(w), even(h))
}

/// What the camera did from one frame to the next, in pixels of the small picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Step {
    Moved(Move),
    /// Another shot begins.
    Cut,
    /// Too little to hold on to, like an empty sky.
    Unclear,
}

/// The camera's move from each of `count` frames to the next, and what `look` makes of it and the
/// two pictures.
pub(super) fn watch<T: Send>(
    job: &mut Job,
    video: &Video,
    from: f64,
    count: usize,
    look: impl Fn(Step, &Scales, &Scales) -> T + Sync,
) -> Result<Vec<(Step, T)>> {
    let size = small(video);
    let mut reader = video.read_small(from, count, size)?;
    let threads = std::thread::available_parallelism()
        .map_or(1, NonZero::get)
        .clamp(1, 8);
    let mut out = Vec::with_capacity(count);
    let mut frames: Vec<Scales> = Vec::new();
    for i in 0..count {
        job.step(i as f64 / count as f64)?;
        let mut px = vec![0; size.0 * size.1];
        reader.next(&mut px)?;
        frames.push(scales(px, size));
        if frames.len() <= threads * 4 && i + 1 < count {
            continue;
        }
        // Every pair of neighbours can be measured on its own.
        let pairs: Vec<(&Scales, &Scales)> = frames.iter().zip(&frames[1..]).collect();
        let look = &look;
        std::thread::scope(|s| {
            let runs: Vec<_> = pairs
                .chunks(pairs.len().div_ceil(threads).max(1))
                .map(|pairs| {
                    s.spawn(move || {
                        let of = |&(a, b): &(&Scales, &Scales)| {
                            let step = between(a, b);
                            (step, look(step, a, b))
                        };
                        pairs.iter().map(of).collect::<Vec<_>>()
                    })
                })
                .collect();
            for run in runs {
                out.extend(run.join().expect("measuring motion does not panic"));
            }
        });
        frames.drain(..frames.len() - 1);
    }
    Ok(out)
}

/// A point of one picture and where it went, both from the picture's middle.
struct Went {
    from: (f64, f64),
    to: (f64, f64),
    weight: f64,
}

/// The shots in a row of steps, each as the camera's moves from frame to frame. Where a move is
/// unclear the camera goes on between the moves around it.
pub(super) fn shots(steps: impl Iterator<Item = Step>) -> Vec<Vec<Move>> {
    let mut shots = vec![Vec::new()];
    for step in steps {
        match step {
            Step::Cut => shots.push(Vec::new()),
            Step::Moved(m) => shots.last_mut().expect("there is one").push(Some(m)),
            Step::Unclear => shots.last_mut().expect("there is one").push(None),
        }
    }
    let fill = |moves: Vec<Option<Move>>| {
        let near = |i: usize| {
            let before = (0..i).rev().find_map(|j| moves[j].map(|m| (i - j, m)));
            let after = (i + 1..moves.len()).find_map(|j| moves[j].map(|m| (j - i, m)));
            match (before, after) {
                (Some((far, a)), Some((near, b))) => {
                    let share = far as f64 / (far + near) as f64;
                    a.with(b, |a, b| a + (b - a) * share)
                }
                (Some((_, m)), None) | (None, Some((_, m))) => m,
                (None, None) => Move::default(),
            }
        };
        (0..moves.len())
            .map(|i| moves[i].unwrap_or_else(|| near(i)))
            .collect()
    };
    shots.into_iter().map(fill).collect()
}

/// What happened between picture `a` and picture `b`.
fn between(a: &Scales, b: &Scales) -> Step {
    const CELL: usize = 32;
    /// Fewer points than this are too easily all on something that moves by itself.
    const FEW: usize = 10;
    let (w, h) = (a[0].w, a[0].h);
    let middle = ((w - 1) as f64 / 2.0, (h - 1) as f64 / 2.0);
    let reach = middle.0.hypot(middle.1);
    let mut went = Vec::new();
    let mut points = 0;
    for top in (0..h).step_by(CELL) {
        for left in (0..w).step_by(CELL) {
            let Some((x, y)) = corner(&a[0], left, top, CELL) else {
                continue;
            };
            points += 1;
            let Some((u, v)) = follow_point(a, b, x, y) else {
                continue;
            };
            let from = (f64::from(x) - middle.0, f64::from(y) - middle.1);
            went.push(Went {
                from,
                to: (f64::from(u) - middle.0, f64::from(v) - middle.1),
                // The edges of a picture are more often the room than the person in it.
                weight: 0.5 + from.0.hypot(from.1) / reach,
            });
        }
    }
    match agreed(&went, reach) {
        _ if points < FEW => Step::Unclear,
        Some(moved) => Step::Moved(moved),
        None => Step::Cut,
    }
}

/// Half the side of the square of pixels that is followed.
const HALF: i32 = 5;

/// The point of a cell that is easiest to recognise: brightness changes in both directions there.
fn corner(p: &Plane, left: usize, top: usize, cell: usize) -> Option<(f32, f32)> {
    let mut best = None;
    let quarter = cell / 4;
    for (dx, dy) in [(1, 1), (3, 1), (2, 2), (1, 3), (3, 3)] {
        let (x, y) = (left + dx * quarter, top + dy * quarter);
        let margin = HALF as usize + 2;
        if x < margin || y < margin || x + margin >= p.w || y + margin >= p.h {
            continue;
        }
        let (mut xx, mut yy, mut xy) = (0i32, 0i32, 0i32);
        for v in y - HALF as usize..=y + HALF as usize {
            let i = v * p.w + x - HALF as usize;
            let side = 2 * HALF as usize + 1;
            let row = &p.px[i - 1..i + side + 1];
            let (up, down) = (&p.px[i - p.w..][..side], &p.px[i + p.w..][..side]);
            for k in 0..side {
                let gx = i32::from(row[k + 2]) - i32::from(row[k]);
                let gy = i32::from(down[k]) - i32::from(up[k]);
                xx += gx * gx;
                yy += gy * gy;
                xy += gx * gy;
            }
        }
        let (xx, yy, xy) = (f64::from(xx), f64::from(yy), f64::from(xy));
        let least = (xx + yy) / 2.0 - ((xx - yy) / 2.0).hypot(xy);
        if best.is_none_or(|(most, _)| least > most) {
            best = Some((least, (x as f32, y as f32)));
        }
    }
    // Flat walls and skies give nothing to hold on to.
    const ENOUGH: f64 = 121.0 * 12.0;
    best.filter(|(least, _)| *least > ENOUGH).map(|(_, at)| at)
}

/// Where the point (`x`, `y`) of `a` is in `b` (Lucas and Kanade, from the smallest picture up).
fn follow_point(a: &Scales, b: &Scales, x: f32, y: f32) -> Option<(f32, f32)> {
    const SIDE: usize = 2 * HALF as usize + 1;
    let (mut dx, mut dy) = (0f32, 0f32);
    for level in (0..a.len()).rev() {
        let scale = 1.0 / (1 << level) as f32;
        let (cx, cy) = ((x + 0.5) * scale - 0.5, (y + 0.5) * scale - 0.5);
        if level + 1 < a.len() {
            (dx, dy) = (dx * 2.0, dy * 2.0);
        }
        let (from, to) = (&a[level], &b[level]);
        let mut patch = [[0f32; SIDE + 2]; SIDE + 2];
        for (v, row) in patch.iter_mut().enumerate() {
            for (u, value) in row.iter_mut().enumerate() {
                let (u, v) = (u as i32 - HALF - 1, v as i32 - HALF - 1);
                *value = from.at(cx + u as f32, cy + v as f32);
            }
        }
        let (mut xx, mut yy, mut xy, mut mean) = (0f32, 0f32, 0f32, 0f32);
        let mut slope = [[(0f32, 0f32); SIDE]; SIDE];
        for v in 0..SIDE {
            for u in 0..SIDE {
                let gx = (patch[v + 1][u + 2] - patch[v + 1][u]) / 2.0;
                let gy = (patch[v + 2][u + 1] - patch[v][u + 1]) / 2.0;
                slope[v][u] = (gx, gy);
                xx += gx * gx;
                yy += gy * gy;
                xy += gx * gy;
                mean += patch[v + 1][u + 1];
            }
        }
        const COUNT: f32 = (SIDE * SIDE) as f32;
        mean /= COUNT;
        let det = xx * yy - xy * xy;
        if det < 1.0 {
            continue;
        }
        for _ in 0..8 {
            let (tx, ty) = (cx + dx, cy + dy);
            let margin = HALF as f32;
            if tx < margin
                || ty < margin
                || tx > to.w as f32 - 1.0 - margin
                || ty > to.h as f32 - 1.0 - margin
            {
                if level == 0 {
                    return None;
                }
                break;
            }
            let mut seen = [[0f32; SIDE]; SIDE];
            let mut now = 0f32;
            for (v, row) in seen.iter_mut().enumerate() {
                for (u, value) in row.iter_mut().enumerate() {
                    *value = to.at(tx + (u as i32 - HALF) as f32, ty + (v as i32 - HALF) as f32);
                    now += *value;
                }
            }
            // The light may change from one frame to the next.
            let light = now / COUNT - mean;
            let (mut ex, mut ey) = (0f32, 0f32);
            for v in 0..SIDE {
                for u in 0..SIDE {
                    let off = seen[v][u] - patch[v + 1][u + 1] - light;
                    ex += off * slope[v][u].0;
                    ey += off * slope[v][u].1;
                }
            }
            let (sx, sy) = ((yy * ex - xy * ey) / det, (xx * ey - xy * ex) / det);
            dx -= sx;
            dy -= sy;
            if sx.abs().max(sy.abs()) < 0.01 {
                break;
            }
        }
    }
    let (u, v) = (x + dx, y + dy);
    (u.is_finite() && v.is_finite()).then_some((u, v))
}

/// Points this far (in pixels) from where a move puts them do not agree with it.
const APART: f64 = 1.2;

/// The move most points agree on: tried on many pairs of points, then fitted to all that agree.
/// None when no move explains enough of them, as at a cut.
fn agreed(went: &[Went], reach: f64) -> Option<Move> {
    if went.len() < 6 {
        return None;
    }
    let agree = |m: Move, p: &Went| {
        let (x, y) = m.apply(p.from.0, p.from.1);
        let off = (x - p.to.0).powi(2) + (y - p.to.1).powi(2);
        (1.0 - off / (APART * APART)).max(0.0)
    };
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut pick = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % went.len() as u64) as usize
    };
    let mut best = (0.0, Move::default());
    for _ in 0..200 {
        let (a, b) = (&went[pick()], &went[pick()]);
        if (a.from.0 - b.from.0).hypot(a.from.1 - b.from.1) < reach * 0.3 {
            continue;
        }
        let Some(guess) = fit([(a, 1.0), (b, 1.0)].into_iter()) else {
            continue;
        };
        if guess.grow.abs() > 0.2 || guess.turn.abs() > 0.3 {
            continue;
        }
        let score: f64 = went.iter().map(|p| p.weight * agree(guess, p)).sum();
        if score > best.0 {
            best = (score, guess);
        }
    }
    let mut found = best.1;
    for _ in 0..5 {
        found = fit(went.iter().map(|p| (p, p.weight * agree(found, p).powi(2))))?;
    }
    let sure: f64 = went
        .iter()
        .filter(|p| agree(found, p) > 0.0)
        .map(|p| p.weight)
        .sum();
    let all: f64 = went.iter().map(|p| p.weight).sum();
    (sure > all * 0.25).then_some(found)
}

/// The shift, turn and scale that take the points nearest to where they went. Few points close
/// together say little about a turn or a scale, so those are kept small unless the points insist.
fn fit<'a>(points: impl Iterator<Item = (&'a Went, f64)> + Clone) -> Option<Move> {
    let (mut sum, mut fx, mut fy, mut tx, mut ty) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for (p, w) in points.clone() {
        sum += w;
        fx += w * p.from.0;
        fy += w * p.from.1;
        tx += w * p.to.0;
        ty += w * p.to.1;
    }
    if sum < 1e-6 {
        return None;
    }
    let (fx, fy, tx, ty) = (fx / sum, fy / sum, tx / sum, ty / sum);
    let (mut along, mut across, mut size) = (0.0, 0.0, 0.0);
    for (p, w) in points {
        let (x, y) = (p.from.0 - fx, p.from.1 - fy);
        let (u, v) = (p.to.0 - tx, p.to.1 - ty);
        along += w * (x * u + y * v);
        across += w * (x * v - y * u);
        size += w * (x * x + y * y);
    }
    // A point is off by a sixth of a pixel or so, and a camera turns by a few thousandths a frame.
    const DOUBT: f64 = 1500.0;
    let along = (along + DOUBT).max(1e-9);
    let still = Move {
        x: 0.0,
        y: 0.0,
        turn: across.atan2(along),
        grow: (along.hypot(across) / (size + DOUBT)).ln(),
    };
    let (x, y) = still.apply(fx, fy);
    Some(Move {
        x: tx - x,
        y: ty - y,
        ..still
    })
}

/// A path smoothed over about `width` steps on each side. It keeps going past its ends the way it
/// came, so a pan stays a pan there.
pub(super) fn smooth(path: &[Move], width: f64) -> Vec<Move> {
    let reach = (width * 3.0).ceil().max(1.0) as usize;
    let weights: Vec<f64> = (0..=reach)
        .map(|i| (-0.5 * (i as f64 / width).powi(2)).exp())
        .collect();
    let sum = weights[0] + 2.0 * weights[1..].iter().sum::<f64>();
    let last = path.len() - 1;
    let before = |i: usize, k: usize| match i.checked_sub(k) {
        Some(j) => path[j],
        None => path[0].with(path[(k - i).min(last)], |edge, inside| 2.0 * edge - inside),
    };
    let after = |i: usize, k: usize| match i + k {
        j if j <= last => path[j],
        j => path[last].with(path[(2 * last).saturating_sub(j)], |edge, inside| {
            2.0 * edge - inside
        }),
    };
    (0..path.len())
        .map(|i| {
            let mut total = path[i].map(|v| v * weights[0]);
            for (k, w) in weights.iter().enumerate().skip(1) {
                let both = before(i, k).with(after(i, k), |a, b| a + b);
                total = total.with(both, |sum, v| sum + v * w);
            }
            total.map(|v| v / sum)
        })
        .collect()
}

/// How shaky shots are: how far the picture jumps from frame to frame beyond the camera's slower
/// moves, in thousandths of its width.
pub(super) fn shake(shots: &[Vec<Move>], fps: f64, (w, h): (usize, usize)) -> f64 {
    // A turn or a zoom moves the average pixel this much.
    let arm = ((w * w + h * h) as f64 / 12.0).sqrt();
    let (mut sum, mut count) = (0.0, 0);
    for moves in shots.iter().filter(|moves| !moves.is_empty()) {
        for (m, slow) in moves.iter().zip(smooth(moves, fps * 0.4)) {
            let off = m.with(slow, |a, b| a - b);
            sum +=
                off.x.powi(2) + off.y.powi(2) + (off.turn.powi(2) + off.grow.powi(2)) * arm * arm;
        }
        count += moves.len();
    }
    (sum / count.max(1) as f64).sqrt() / w as f64 * 1000.0
}
