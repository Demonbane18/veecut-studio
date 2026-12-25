//! What a cut looks like: how one clip hands the picture to the next.
//!
//! Three kinds of drawing, by what each needs to see. [`on_layer`] changes the entering clip's
//! own picture. [`on_frame`] changes the whole finished frame. A [`Join`] shows both clips at
//! once: they are drawn as two whole frames and mixed. A join has the cut in its middle, where
//! the move is fastest, so it lands with the sound; the clip that is not playing yet, or no
//! longer, is held still on its frame nearest to the cut.

use tiny_skia::Pixmap;

use crate::project::{Item, TrackKind, TransitionKind};

use super::compose::{Frame, apply_dip_flash};
use super::fx::{
    self, Leak, Map, Work, brighten, lerp, load, par_rows, scale_into, smoothstep, store,
};
use super::math;

impl TransitionKind {
    /// Seconds it lasts unless someone chooses a length. The first ones are counted in frames.
    pub fn usual_length(self, fps: f64) -> f64 {
        match self {
            Self::Crossfade | Self::Dip | Self::FadeWhite | Self::Blur => 0.5,
            Self::Flash => 1.0 / fps,
            Self::Negative | Self::Glitch | Self::Whip => 4.0 / fps,
            Self::Tiles | Self::Focus => 9.0 / fps,
            Self::SlideLeft | Self::SlideRight | Self::SlideUp | Self::SlideDown => 0.4,
            Self::Pixelate | Self::ZoomIn | Self::ZoomOut | Self::Shake => 0.4,
            Self::Wipe | Self::Circle | Self::Split | Self::Spin => 0.5,
            Self::LightLeak => 0.6,
        }
    }

    /// Whether it lights the whole picture up or turns it over, which must not happen more than
    /// three times a second for people with photosensitive epilepsy.
    pub(crate) fn flashes(self) -> bool {
        matches!(
            self,
            Self::Flash | Self::FadeWhite | Self::Negative | Self::Glitch | Self::LightLeak
        )
    }

    /// Whether both clips are in the picture while it runs.
    fn joins(self) -> bool {
        matches!(
            self,
            Self::Blur
                | Self::SlideLeft
                | Self::SlideRight
                | Self::SlideUp
                | Self::SlideDown
                | Self::Wipe
                | Self::Circle
                | Self::Split
                | Self::ZoomIn
                | Self::ZoomOut
                | Self::Spin
                | Self::Shake
                | Self::LightLeak
        )
    }
}

/// The kind and 0..1 progress of the transition `clip` is entering with at `t`, if any.
pub(super) fn entering(item: &Item, t: f64) -> Option<(TransitionKind, f64)> {
    let tr = item.clip()?.transition.as_ref()?;
    Some((tr.kind, fx::progress(t, item.start, tr.duration)?))
}

/// Progress and length of a whip out of `items[i]`: a clip on the same track starts where it
/// ends with a whip transition, and `t` is in its last `duration`.
pub(super) fn whip_out(items: &[Item], i: usize, t: f64) -> Option<(f64, f64)> {
    let end = items[i].end();
    let d = items
        .iter()
        .filter(|n| (n.start - end).abs() < 1e-3)
        .find_map(|n| {
            let tr = n.clip()?.transition.as_ref()?;
            (tr.kind == TransitionKind::Whip).then_some(tr.duration)
        })?;
    Some((fx::progress(t, end - d, d)?, d))
}

/// The overlay that ended where `items[i]` starts. While `items[i]` comes in over it with a move
/// of its own, that one stays on its last frame, so what lies under both does not flash through.
pub(super) fn held_under(items: &[Item], i: usize, t: f64) -> Option<usize> {
    let (kind, _) = entering(&items[i], t)?;
    let start = items[i].start;
    let ended = |other: &Item| other.clip().is_some() && (other.end() - start).abs() < 1e-3;
    kind.joins().then(|| items.iter().position(ended))?
}

/// The parts of an entering transition drawn on a layer: rack focus, tile reveal and, on
/// overlays, the fades, the white box and the moves that bring a clip in over the picture below.
/// Returns extra opacity.
pub(super) fn on_layer(
    f: &Frame,
    item: &Item,
    px: &mut [u8],
    w: u32,
    h: u32,
    alpha: &mut bool,
    enter: Option<(TransitionKind, f64)>,
    overlay: bool,
    work: &mut Work,
) -> f32 {
    let Some((kind, p)) = enter else {
        return 1.0;
    };
    match kind {
        TransitionKind::Focus => work.blur(px, w, h, fx::focus_radius(p, f.h), *alpha),
        TransitionKind::Pixelate => {
            fx::pixelate(px, w as usize, h as usize, fx::pixelate_size(p, f.h));
        }
        TransitionKind::Tiles => {
            let order = fx::tile_order(fx::seed(&item.id));
            fx::tiles(px, w as usize, h as usize, &order, fx::tile_step(p));
            *alpha = true;
        }
        TransitionKind::Crossfade if overlay => return p as f32,
        TransitionKind::Dip if overlay => {
            let k = (p * 256.0) as u32;
            par_rows(px, w as usize * 4, |_, band| {
                for c in band.as_chunks_mut::<4>().0 {
                    for v in &mut c[..3] {
                        *v = ((*v as u32 * k) >> 8) as u8;
                    }
                }
            });
        }
        TransitionKind::FadeWhite if overlay => {
            let k = ((1.0 - p) * 256.0) as u32;
            par_rows(px, w as usize * 4, |_, band| {
                for c in band.as_chunks_mut::<4>().0 {
                    for v in &mut c[..3] {
                        *v += (((255 - *v) as u32 * k) >> 8) as u8;
                    }
                }
            });
        }
        TransitionKind::Flash if overlay => {
            px.fill(255);
            *alpha = false;
        }
        _ if overlay && kind.joins() => {
            let length = item.clip().and_then(|c| c.transition.as_ref());
            let join = Join::alone(kind, p, f.step / length.map_or(1.0, |tr| tr.duration));
            if *alpha {
                fx::premultiply(px, w as usize);
            }
            let mut to = std::mem::take(&mut work.edge);
            fx::keep(px, &mut to);
            join.draw(None, &to, px, w as usize, h as usize, work);
            work.edge = to;
            fx::unpremultiply(px, w as usize);
            *alpha = true;
        }
        _ => {}
    }
    1.0
}

/// Whole-frame cut effects: dip, flash and white fade on main-track cuts, negatives and datamosh
/// on main and overlay cuts.
pub(super) fn on_frame(pixmap: &mut Pixmap, f: &Frame) {
    let (mut black, mut white, mut negative) = (0f32, 0f32, false);
    let mut glitch = None;
    for track in &f.project.tracks {
        let main = track.kind == TrackKind::Main;
        if track.hidden || !(main || track.kind == TrackKind::Overlay) {
            continue;
        }
        for item in &track.items {
            let Some(tr) = item.clip().and_then(|c| c.transition.as_ref()) else {
                continue;
            };
            let (cut, d) = (item.start, tr.duration);
            match tr.kind {
                TransitionKind::Dip if main => black = black.max(math::peak_at_cut(f.t, cut, d)),
                TransitionKind::Flash if main => {
                    white = white.max(fx::flash_amount(f.t, cut, d, f.step));
                }
                // Fully white for a moment around the cut, which hides it.
                TransitionKind::FadeWhite if main => {
                    white = white.max(smoothstep(math::peak_at_cut(f.t, cut, d) * 1.2));
                }
                TransitionKind::Negative => negative |= fx::negative_on(f.t, cut, d),
                TransitionKind::Glitch if glitch.is_none() => {
                    if let Some(p) = fx::progress(f.t, cut, d) {
                        // A new datamosh every frame, the same one on every render.
                        let frame = ((f.t - cut) / f.step).floor() as u64;
                        let seed = fx::seed(&item.id) ^ frame.wrapping_mul(0x9e37_79b9_7f4a_7c15);
                        glitch = Some((seed, p));
                    }
                }
                _ => {}
            }
        }
    }
    let (w, h) = (pixmap.width() as usize, pixmap.height() as usize);
    if let Some((seed, p)) = glitch {
        fx::glitch(pixmap.data_mut(), w, h, seed, 1.0 - 0.5 * p as f32);
    }
    if negative {
        fx::invert(pixmap.data_mut(), w);
    }
    if black > 0.001 || white > 0.001 {
        apply_dip_flash(pixmap.data_mut(), black, white);
    }
}

/// A moment of a transition that shows two clips.
pub(super) struct Join {
    kind: TransitionKind,
    /// 0 is all of the picture that leaves, 1 all of the one that comes.
    p: f64,
    /// How far `p` goes in one frame, for motion blur.
    step: f64,
    /// Positions on the track of the clip that leaves, if there is one, and the one that comes.
    pub from: Option<usize>,
    pub to: usize,
}

/// The join that `t` is in on the main track. A transition longer than the clips have room for is
/// shortened, so it never runs into the next cut's.
pub(super) fn join(items: &[Item], t: f64, frame: f64) -> Option<Join> {
    let overlap = |i: usize| {
        items
            .get(i)
            .and_then(Item::clip)
            .map_or(0.0, |c| c.overlap())
    };
    items.iter().enumerate().find_map(|(to, item)| {
        let tr = item.clip()?.transition.as_ref()?;
        if !tr.kind.joins() || (t - item.start).abs() > tr.duration {
            return None;
        }
        let room = item.duration - overlap(to + 1);
        let from = to.checked_sub(1);
        let (start, length) = match from {
            Some(from) => {
                let before = items[from].duration - overlap(from);
                let length = tr.duration.min(room).min(before);
                (item.start - length * 0.5, length)
            }
            // The first clip comes in from the empty picture.
            None => (item.start, tr.duration.min(room)),
        };
        let p = fx::progress(t, start, length)?;
        Some(Join {
            from,
            to,
            ..match from {
                Some(_) => Join::between(tr.kind, p, frame / length),
                None => Join::alone(tr.kind, p, frame / length),
            }
        })
    })
}

/// How the camera sees a picture: turned and enlarged about the middle of the frame, then moved.
#[derive(Clone, Copy, Default)]
struct Camera {
    /// Natural logarithm of the zoom, so equal steps look equally fast.
    zoom: f32,
    /// Radians.
    turn: f32,
    x: f32,
    y: f32,
}

impl Camera {
    /// Where a pixel of the frame looks in the picture.
    fn look(self, w: usize, h: usize) -> Map {
        let (sin, cos) = f64::from(self.turn).sin_cos();
        let k = f64::from(-self.zoom).exp();
        let (a, b) = (cos * k, sin * k);
        let (w, h) = (w as f64, h as f64);
        let (cx, cy) = (w * 0.5, h * 0.5);
        let (x, y) = (cx + f64::from(self.x) * w, cy + f64::from(self.y) * w);
        Map {
            xx: a,
            xy: b,
            x0: cx - a * x - b * y,
            yx: -b,
            yy: a,
            y0: cy + b * x - a * y,
        }
    }

    fn minus(self, o: Camera) -> Camera {
        Camera {
            zoom: self.zoom - o.zoom,
            turn: self.turn - o.turn,
            x: self.x - o.x,
            y: self.y - o.y,
        }
    }

    fn times(self, k: f32) -> Camera {
        Camera {
            zoom: self.zoom * k,
            turn: self.turn * k,
            x: self.x * k,
            y: self.y * k,
        }
    }
}

/// From 0 to 1 with a slow start, its fastest moment at `peak` and a slow landing.
fn ease(p: f64, peak: f64, power: i32) -> f32 {
    let p = p.clamp(0.0, 1.0);
    let eased = if p < peak {
        peak * (p / peak).powi(power)
    } else {
        1.0 - (1.0 - peak) * ((1.0 - p) / (1.0 - peak)).powi(power)
    };
    eased as f32
}

/// The share of a frame's move that smears, like a film camera's open shutter.
const SHUTTER: f32 = 0.7;

impl Join {
    fn between(kind: TransitionKind, p: f64, step: f64) -> Join {
        Join {
            kind,
            p,
            step,
            from: None,
            to: 0,
        }
    }

    /// Only the clip that comes. Moves that swap the pictures half-way start there.
    fn alone(kind: TransitionKind, p: f64, step: f64) -> Join {
        use TransitionKind::*;
        match kind {
            Blur | ZoomIn | ZoomOut | Spin | Shake | LightLeak => {
                Join::between(kind, 0.5 + p * 0.5, step * 0.5)
            }
            _ => Join::between(kind, p, step),
        }
    }

    /// Mixes the two pictures into `out`. All are `w` x `h` with premultiplied alpha; without
    /// `from` the clip comes in over nothing.
    pub fn draw(
        &self,
        from: Option<&[u8]>,
        to: &[u8],
        out: &mut [u8],
        w: usize,
        h: usize,
        work: &mut Work,
    ) {
        use TransitionKind::*;
        match self.kind {
            Blur => self.blur(from, to, out, w, h, work),
            SlideLeft | SlideRight | SlideUp | SlideDown => self.slide(from, to, out, w, h),
            Wipe => self.wipe(from, to, out, w),
            Circle => self.circle(from, to, out, w, h),
            Split => self.split(from, to, out, w, h),
            LightLeak => self.light(from, to, out, w, h, work),
            _ => self.camera(from, to, out, w, h, work),
        }
    }

    /// How much of the coming picture shows when the two swap within `width` of the move.
    fn swap(&self, width: f64) -> u64 {
        (smoothstep(((self.p - 0.5) / width + 0.5) as f32) * 256.0) as u64
    }

    fn blur(
        &self,
        from: Option<&[u8]>,
        to: &[u8],
        out: &mut [u8],
        w: usize,
        h: usize,
        work: &mut Work,
    ) {
        mix(from, to, out, w, self.swap(0.6));
        let near = 1.0 - (2.0 * self.p as f32 - 1.0).abs();
        let radius = 0.045 * h.max(w) as f32 * smoothstep(near);
        // Out of focus lights swell a little.
        let glow = (smoothstep(near) * 80.0) as u64;
        work.blur(out, w as u32, h as u32, radius, false);
        if glow > 0 {
            par_rows(out, w * 4, |_, band| {
                for i in (0..band.len()).step_by(4) {
                    let v = load(band, i);
                    store(band, i, brighten(v, (glow * luma(v)) >> 8));
                }
            });
        }
    }

    fn slide(&self, from: Option<&[u8]>, to: &[u8], out: &mut [u8], w: usize, h: usize) {
        use TransitionKind::*;
        let at = |p: f64| ease(p, 0.45, 3);
        let done = at(self.p);
        let speed = done - at(self.p - self.step);
        let (across, first) = match self.kind {
            SlideLeft => (true, false),
            SlideRight => (true, true),
            SlideUp => (false, false),
            _ => (false, true),
        };
        let size = if across { w } else { h };
        // Both pictures lie side by side on one long strip, and the frame is a window on it.
        let along = if first { 1.0 - done } else { done };
        let offset = (along * size as f32).round() as usize;
        let reach = (speed * SHUTTER * size as f32 * 0.5).round() as usize;
        let (head, tail) = if first {
            (Some(to), from)
        } else {
            (from, Some(to))
        };
        if across {
            smear_rows(head, tail, out, w, offset, reach);
        } else {
            smear_cols(head, tail, out, w, h, offset, reach);
        }
    }

    fn wipe(&self, from: Option<&[u8]>, to: &[u8], out: &mut [u8], w: usize) {
        let soft = w as f32 * 0.12;
        let edge = ease(self.p, 0.45, 2) * (w as f32 + 2.0 * soft) - soft;
        let cols: Vec<(u64, u64)> = (0..w)
            .map(|x| {
                let d = (edge - x as f32) / soft;
                // Light runs along the edge.
                let light = (1.0 - d.abs()).max(0.0).powi(3) * 90.0;
                ((smoothstep(d * 0.5 + 0.5) * 256.0) as u64, light as u64)
            })
            .collect();
        par_rows(out, w * 4, |y0, band| {
            for (k, line) in band.chunks_exact_mut(w * 4).enumerate() {
                let (from, to) = (row(from, w, y0 + k), row(Some(to), w, y0 + k));
                for (x, &(share, light)) in cols.iter().enumerate() {
                    let v = lerp(pixel(from, x), pixel(to, x), share);
                    store(line, x * 4, brighten(v, light));
                }
            }
        });
    }

    fn circle(&self, from: Option<&[u8]>, to: &[u8], out: &mut [u8], w: usize, h: usize) {
        let (cx, cy) = (w as f32 * 0.5, h as f32 * 0.5);
        let corner = cx.hypot(cy);
        let soft = corner * 0.012;
        let rim = corner * 0.025;
        // From nothing at all to past the corners.
        let radius = ease(self.p, 0.5, 2) * (corner + soft + rim) - soft;
        self.settle(to, out, w, h, 0.2, from.is_some());
        par_rows(out, w * 4, |y0, band| {
            for (k, line) in band.chunks_exact_mut(w * 4).enumerate() {
                let y = y0 + k;
                let from = row(from, w, y);
                let dy = y as f32 + 0.5 - cy;
                for x in 0..w {
                    let dx = x as f32 + 0.5 - cx;
                    let inside = radius - (dx * dx + dy * dy).sqrt();
                    let share = ((inside / soft * 0.5 + 0.5).clamp(0.0, 1.0) * 256.0) as u64;
                    let v = lerp(pixel(from, x), load(line, x * 4), share);
                    // A bright rim just inside the edge.
                    let light = (1.0 - (inside / rim).abs()).max(0.0).powi(2) * 130.0;
                    store(line, x * 4, brighten(v, (light as u64 * share) >> 8));
                }
            }
        });
    }

    /// The coming picture, which starts a little larger or smaller and settles.
    fn settle(&self, to: &[u8], out: &mut [u8], w: usize, h: usize, zoom: f32, mirror: bool) {
        let camera = Camera {
            zoom: zoom * (1.0 - ease(self.p, 0.3, 2)),
            ..Camera::default()
        };
        fx::warp(to, (w, h), out, w, camera.look(w, h), mirror, |_, _, v| v);
    }

    fn split(&self, from: Option<&[u8]>, to: &[u8], out: &mut [u8], w: usize, h: usize) {
        let at = |p: f64| ease(p, 0.4, 3);
        let half = w.div_ceil(2);
        let open = at(self.p) * half as f32;
        let reach = ((at(self.p) - at(self.p - self.step)) * SHUTTER * half as f32 * 0.5) as usize;
        self.settle(to, out, w, h, -0.12, from.is_some());
        let offset = open.round() as usize;
        let shade = w as f32 * 0.09;
        // The shadow leaves with the doors.
        let dark = (1.0 - open / half as f32) * 130.0;
        let mean = Mean::of(2 * reach + 1);
        par_rows(out, w * 4, |y0, band| {
            // One door from its outer end to its edge, with the edge repeated for the smear.
            let pad = reach + 1;
            let mut strip = vec![0u8; (half + 3 * pad) * 4];
            for (k, line) in band.chunks_exact_mut(w * 4).enumerate() {
                let door = row(from, w, y0 + k);
                for left in [true, false] {
                    let place = |i: usize| 4 * if left { i } else { w - 1 - i };
                    if !door.is_empty() {
                        for (i, p) in strip.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                            let i = place(i.saturating_sub(pad).min(half - 1));
                            p.copy_from_slice(&door[i..i + 4]);
                        }
                    }
                    // How much of the doorway next to this door lies in its shadow.
                    let edge = half - offset;
                    for i in edge..half {
                        let near = 1.0 - (i - edge) as f32 / shade;
                        if near <= 0.0 || door.is_empty() {
                            break;
                        }
                        let v = load(line, place(i));
                        store(line, place(i), darken(v, (near * near * dark) as u64));
                    }
                    // The edge is smeared by the move too.
                    let drawn = (edge + reach).min(half);
                    running_mean(&strip[offset * 4..], drawn, reach, mean, |i, v| {
                        let inside = (edge + reach - i) as u64 * 256 / (2 * reach as u64 + 1);
                        let at = place(i);
                        store(line, at, lerp(load(line, at), v, inside.min(256)));
                    });
                }
            }
        });
    }

    fn light(
        &self,
        from: Option<&[u8]>,
        to: &[u8],
        out: &mut [u8],
        w: usize,
        h: usize,
        work: &mut Work,
    ) {
        mix(from, to, out, w, self.swap(0.3));
        let near = 1.0 - (2.0 * self.p as f32 - 1.0).abs();
        let light = Leak {
            phase: self.p as f32 * 0.5 + 0.25,
            strength: smoothstep(near) * 2.4,
            flood: smoothstep(near).powi(2) * 0.9,
            seed: 11,
            premultiplied: true,
            ..Leak::default()
        };
        fx::leak(out, (w, h), &light, &mut work.light);
    }

    /// Zooms, the spin and the shake: a camera move through both pictures, which swap while it is
    /// fastest.
    fn camera(
        &self,
        from: Option<&[u8]>,
        to: &[u8],
        out: &mut [u8],
        w: usize,
        h: usize,
        work: &mut Work,
    ) {
        use TransitionKind::*;
        // The camera at `p` for the leaving picture and for the coming one.
        let see = |p: f64| -> [Camera; 2] {
            let p = p.clamp(0.0, 1.0);
            let turned = |k: f32| Camera {
                turn: k * std::f32::consts::TAU,
                zoom: 0.35 * (k.abs() * 2.0).min(1.0),
                ..Camera::default()
            };
            let zoomed = |k: f32| Camera {
                zoom: k,
                ..Camera::default()
            };
            let done = ease(p, 0.5, 3);
            match self.kind {
                // The smaller picture of the two would show its edges, so it moves less.
                ZoomIn => [zoomed(done * 1.6), zoomed((done - 1.0) * 0.7)],
                ZoomOut => [zoomed(-done * 0.7), zoomed((1.0 - done) * 1.6)],
                Spin => [turned(done), turned(done - 1.0)],
                _ => [shaken(p); 2],
            }
        };
        let share = self.swap(match self.kind {
            Shake => 1e-6,
            _ => 0.14,
        });
        // A longer smear hides the mirrored edges of a picture seen from afar.
        let shutter = match self.kind {
            ZoomIn | ZoomOut => 1.8,
            _ => f64::from(SHUTTER),
        };
        let (now, before) = (see(self.p), see(self.p - self.step * shutter));
        let i = usize::from(self.p >= 0.5);
        let blurred = now[i].minus(before[i]);
        let (fw, fh) = (w as f32, h as f32);
        // How long the streaks are where they are longest.
        let corner = fw.hypot(fh) * 0.5;
        let reach =
            (blurred.zoom.abs() + blurred.turn.abs()) * corner + blurred.x.hypot(blurred.y) * fw;
        let mirror = from.is_some();
        let pictures = [from.filter(|_| share < 256), (share > 0).then_some(to)];
        // Draws what is seen now, `over` of 256 of it on top of what `out` holds.
        let look = |size: (usize, usize), out: &mut [u8], over: u64| {
            let (kx, ky) = (w as f64 / size.0 as f64, h as f64 / size.1 as f64);
            let mut over = over;
            for (i, picture) in pictures.into_iter().enumerate() {
                let Some(picture) = picture else {
                    continue;
                };
                let map = now[i].look(w, h).enlarged(kx, ky);
                // Over nothing, the coming picture fades in by its share.
                let gain = if mirror { 256 } else { share };
                fx::warp(picture, (w, h), out, size.0, map, mirror, |_, old, v| {
                    lerp(old, lerp(0, v, gain), over)
                });
                // The second one goes on the first by its share.
                over = over * share / 256;
            }
        };
        const SHARP: f32 = 3.0;
        const SOFT: f32 = 12.0;
        if reach <= SHARP {
            look((w, h), out, 256);
            return;
        }
        // Streaks are drawn at half size.
        let half = (w.div_ceil(2), h.div_ceil(2));
        let mut small = std::mem::take(&mut work.small);
        small.resize(half.0 * half.1 * 4, 0);
        look(half, &mut small, 256);
        work.smear(&mut small, half, reach * 0.5, mirror, |k| {
            // The same picture `k` of the way back.
            let (then, at) = (now[0].minus(blurred.times(k)), now[0]);
            then.look(half.0, half.1)
                .then(at.look(half.0, half.1).undone())
        });
        scale_into(&small, half.0, half.1, out, w, h);
        work.small = small;
        if reach < SOFT {
            // Ease into the sharp picture, so the last frames do not step.
            let sharp = ((SOFT - reach) / (SOFT - SHARP) * 256.0) as u64;
            look((w, h), out, sharp);
        }
    }
}

/// The jolt: nothing until just before the cut, then a hit that swings and dies away.
fn shaken(p: f64) -> Camera {
    let p = p as f32;
    let force = if p < 0.5 {
        smoothstep((p - 0.3) / 0.2) * 0.7
    } else {
        (1.0 - (p - 0.5) * 2.0).powi(2)
    };
    let swing = |speed: f32, start: f32| (p * speed + start).sin() * force;
    Camera {
        zoom: 0.12 * force,
        turn: 0.035 * swing(29.0, 0.6),
        x: 0.07 * swing(37.0, 2.1),
        y: 0.06 * swing(43.0, 0.2),
    }
}

/// Row `y` of a picture, or nothing where there is no picture.
fn row(px: Option<&[u8]>, w: usize, y: usize) -> &[u8] {
    px.map_or(&[], |px| &px[y * w * 4..(y + 1) * w * 4])
}

/// Pixel `x` of a [`row`]; clear where there is none.
#[inline]
fn pixel(row: &[u8], x: usize) -> u64 {
    if row.is_empty() { 0 } else { load(row, x * 4) }
}

fn luma(v: u64) -> u64 {
    (54 * (v & 0xFF) + 183 * ((v >> 16) & 0xFF) + 19 * ((v >> 32) & 0xFF)) >> 8
}

/// Takes `k` of 256 of the light away.
#[inline]
fn darken(v: u64, k: u64) -> u64 {
    lerp(v, v & (0xFF << 48), k)
}

/// `share` of 256 of `to` over `from`.
fn mix(from: Option<&[u8]>, to: &[u8], out: &mut [u8], w: usize, share: u64) {
    match (from, share) {
        (_, 256) => out.copy_from_slice(to),
        (Some(from), 0) => out.copy_from_slice(from),
        _ => par_rows(out, w * 4, |y0, band| {
            for (k, line) in band.chunks_exact_mut(w * 4).enumerate() {
                let (from, to) = (row(from, w, y0 + k), row(Some(to), w, y0 + k));
                for x in 0..w {
                    store(line, x * 4, lerp(pixel(from, x), pixel(to, x), share));
                }
            }
        }),
    }
}

/// A window at `offset` on two pictures lying side by side, smeared `reach` px to both sides.
fn smear_rows(
    head: Option<&[u8]>,
    tail: Option<&[u8]>,
    out: &mut [u8],
    w: usize,
    offset: usize,
    reach: usize,
) {
    let stride = w * 4;
    let mean = Mean::of(2 * reach + 1);
    par_rows(out, stride, |y0, band| {
        // The strip, with its end pixels repeated for the smear to run into.
        let pad = reach + 1;
        let mut strip = vec![0u8; (2 * w + 2 * pad) * 4];
        for (k, line) in band.chunks_exact_mut(stride).enumerate() {
            for (i, side) in [head, tail].into_iter().enumerate() {
                if let Some(side) = side {
                    strip[(pad + i * w) * 4..][..stride].copy_from_slice(row(
                        Some(side),
                        w,
                        y0 + k,
                    ));
                }
            }
            if reach == 0 {
                line.copy_from_slice(&strip[(pad + offset) * 4..][..stride]);
                continue;
            }
            let ends = (pad * 4, (pad + 2 * w - 1) * 4);
            let first: [u8; 4] = std::array::from_fn(|c| strip[ends.0 + c]);
            let last: [u8; 4] = std::array::from_fn(|c| strip[ends.1 + c]);
            strip[..pad * 4].as_chunks_mut::<4>().0.fill(first);
            strip[(pad + 2 * w) * 4..].as_chunks_mut::<4>().0.fill(last);
            running_mean(&strip[offset * 4..], w, reach, mean, |i, v| {
                store(line, i * 4, v);
            });
        }
    });
}

/// Hands `each` the mean of `2 * reach + 1` pixels around each of `n` pixels of `strip`, which
/// starts `reach + 1` pixels before the first one and goes on as far after the last.
fn running_mean(
    strip: &[u8],
    n: usize,
    reach: usize,
    mean: Mean,
    mut each: impl FnMut(usize, u64),
) {
    let strip = strip.as_chunks::<4>().0;
    let mut sum = [0u32; 4];
    for p in &strip[1..2 * reach + 2] {
        for c in 0..4 {
            sum[c] += p[c] as u32;
        }
    }
    for i in 0..n {
        each(
            i,
            (0..4).fold(0, |v, c| v | mean.of_sum(sum[c]) << (c * 16)),
        );
        let (leave, enter) = (strip[i + 1], strip[i + 2 * reach + 2]);
        for c in 0..4 {
            sum[c] = sum[c] + enter[c] as u32 - leave[c] as u32;
        }
    }
}

/// [`smear_rows`] for one picture on top of the other.
fn smear_cols(
    head: Option<&[u8]>,
    tail: Option<&[u8]>,
    out: &mut [u8],
    w: usize,
    h: usize,
    offset: usize,
    reach: usize,
) {
    let stride = w * 4;
    let mean = Mean::of(2 * reach + 1);
    let strip = |y: isize| {
        let y = y.clamp(0, 2 * h as isize - 1) as usize;
        if y < h {
            row(head, w, y)
        } else {
            row(tail, w, y - h)
        }
    };
    par_rows(out, stride, |y0, band| {
        let top = (y0 + offset) as isize;
        let reach = reach as isize;
        let mut sum = vec![0u32; stride];
        if reach > 0 {
            for y in top - reach..=top + reach {
                for (s, &v) in sum.iter_mut().zip(strip(y)) {
                    *s += v as u32;
                }
            }
        }
        for (k, line) in band.chunks_exact_mut(stride).enumerate() {
            let y = top + k as isize;
            if reach == 0 {
                match strip(y) {
                    [] => line.fill(0),
                    row => line.copy_from_slice(row),
                }
                continue;
            }
            for (o, s) in line.iter_mut().zip(&sum) {
                *o = mean.of_sum(*s) as u8;
            }
            for (s, &v) in sum.iter_mut().zip(strip(y + reach + 1)) {
                *s += v as u32;
            }
            for (s, &v) in sum.iter_mut().zip(strip(y - reach)) {
                *s -= v as u32;
            }
        }
    });
}

/// Divides sums of `n` bytes by `n`, rounded, without a division for each.
#[derive(Clone, Copy)]
struct Mean(u64);

impl Mean {
    fn of(n: usize) -> Self {
        Mean((1 << 32) / n as u64 + 1)
    }

    #[inline]
    fn of_sum(self, sum: u32) -> u64 {
        (sum as u64 * self.0 + (1 << 31)) >> 32
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::project::{
        Asset, AssetKind, AssetRole, Canvas, Clip, Color, ItemBody, Project, Transition, VideoKind,
    };
    use crate::render::{FrameStream, render_frame};

    const NEW: &[TransitionKind] = TransitionKind::ALL.split_at(9).1;

    /// Two pictures full of detail, `length` seconds each, with `kind` on the cut between them.
    fn cut(dir: &Path, (w, h): (u32, u32), length: f64, kind: TransitionKind, d: f64) -> Project {
        let mut p = Project::new("cut", VideoKind::default(), Canvas::new(w, h));
        for (i, id) in ["one", "two"].into_iter().enumerate() {
            let path = dir.join(format!("{id}-{w}.png"));
            image::RgbaImage::from_fn(w, h, |x, y| {
                let box_ = ((x / 11 + y / 7) % 2 * 90) as u8;
                let c = [
                    40 + box_ + (x % 60) as u8,
                    200 - (y % 90) as u8,
                    box_ + 20,
                    255,
                ];
                image::Rgba(if i == 0 {
                    c
                } else {
                    [c[2], c[0], 230 - c[1], 255]
                })
            })
            .save(&path)
            .unwrap();
            p.assets.push(Asset {
                id: id.into(),
                path,
                kind: AssetKind::Image,
                role: AssetRole::Broll,
                duration: 0.0,
                width: w,
                height: h,
                fps: 0.0,
                has_audio: false,
            });
            let mut clip = Clip::new(id, 0.0);
            if i == 1 {
                clip.transition = Some(Transition { kind, duration: d });
            }
            p.main_mut()
                .items
                .push(Item::new(id, 0.0, length, ItemBody::Clip(clip)));
        }
        p.normalize();
        p
    }

    fn draw(p: &Project, t: f64) -> Pixmap {
        let size = &p.canvas;
        render_frame(p, Path::new("/"), t, size.width, size.height).unwrap()
    }

    /// Mean difference of two frames, out of 255.
    fn far(a: &Pixmap, b: &Pixmap) -> f64 {
        let sum: u64 = (a.data().iter().zip(b.data()))
            .map(|(a, b)| u64::from(a.abs_diff(*b)))
            .sum();
        sum as f64 / a.data().len() as f64
    }

    #[test]
    fn a_transition_starts_and_ends_on_the_clips_own_frames_in_every_shape() {
        let dir = tempfile::tempdir().unwrap();
        for size in [(90, 160), (160, 90)] {
            for &kind in NEW {
                let p = cut(dir.path(), size, 1.0, kind, 0.5);
                let mut bare = p.clone();
                bare.main_mut().items[1].clip_mut().unwrap().transition = None;
                for t in [0.5, 0.75, 1.25, 1.6] {
                    let same = draw(&p, t).data() == draw(&bare, t).data();
                    assert!(same, "{kind:?} {size:?} at {t}");
                }
                // It moves in between, and lands without a jump.
                let (one, two) = (draw(&bare, 0.5), draw(&bare, 1.5));
                let middle = draw(&p, 1.0);
                assert!(
                    far(&middle, &one) > 4.0 && far(&middle, &two) > 4.0,
                    "{kind:?}"
                );
                let last = far(&draw(&p, 1.25 - 1.0 / 30.0), &two);
                assert!(
                    last < far(&one, &two) * 0.35,
                    "{kind:?} ends with a jump: {last}"
                );
            }
        }
    }

    #[test]
    fn pictures_of_any_size_get_through() {
        let mut work = Work::new();
        for (w, h) in [(1, 1), (2, 3), (3, 64), (65, 33)] {
            let (one, two) = (vec![90; w * h * 4], vec![200; w * h * 4]);
            for &kind in NEW.iter().filter(|kind| kind.joins()) {
                for i in 0..=20 {
                    let mut out = vec![0; w * h * 4];
                    let p = f64::from(i) / 20.0;
                    Join::between(kind, p, 0.3).draw(Some(&one), &two, &mut out, w, h, &mut work);
                    Join::alone(kind, p, 0.3).draw(None, &two, &mut out, w, h, &mut work);
                }
                let mut out = vec![0; w * h * 4];
                Join::alone(kind, 1.0, 0.0).draw(None, &two, &mut out, w, h, &mut work);
                assert_eq!(out, two, "{kind:?} {w}x{h}");
            }
        }
    }

    #[test]
    fn a_transition_longer_than_its_clips_leaves_their_middle_alone() {
        let dir = tempfile::tempdir().unwrap();
        let p = cut(dir.path(), (90, 160), 0.4, TransitionKind::SlideLeft, 3.0);
        let mut bare = p.clone();
        bare.main_mut().items[1].clip_mut().unwrap().transition = None;
        for t in [0.2, 0.6] {
            assert_eq!(draw(&p, t).data(), draw(&bare, t).data(), "at {t}");
        }
        assert_ne!(draw(&p, 0.35).data(), draw(&bare, 0.35).data());
    }

    #[test]
    fn preview_and_playback_draw_the_same_transition() {
        let dir = tempfile::tempdir().unwrap();
        for kind in [
            TransitionKind::Spin,
            TransitionKind::Split,
            TransitionKind::LightLeak,
        ] {
            let p = cut(dir.path(), (90, 160), 1.0, kind, 0.5);
            for frame in FrameStream::new(&p, dir.path(), 0.7, 90, 160)
                .unwrap()
                .take(20)
            {
                let (t, played) = frame.unwrap();
                assert_eq!(played.data(), draw(&p, t).data(), "{kind:?} at {t}");
            }
        }
    }

    #[test]
    fn an_overlay_comes_in_inside_its_frame_and_over_the_overlay_before_it() {
        let dir = tempfile::tempdir().unwrap();
        let plain = |rgb: [u8; 3], id: &str| {
            let path = dir.path().join(format!("{id}.png"));
            let [r, g, b] = rgb;
            image::RgbaImage::from_pixel(32, 32, image::Rgba([r, g, b, 255]))
                .save(&path)
                .unwrap();
            let mut asset =
                cut(dir.path(), (90, 160), 1.0, TransitionKind::Dip, 0.1).assets[0].clone();
            (asset.id, asset.path, asset.width, asset.height) = (id.into(), path, 32, 32);
            asset
        };
        for &kind in NEW {
            let mut p = Project::new("over", VideoKind::default(), Canvas::new(90, 160));
            p.canvas.background = Color::BLACK;
            p.assets = vec![
                plain([0, 0, 255], "below"),
                plain([250, 0, 0], "a"),
                plain([0, 250, 0], "b"),
            ];
            let below = ItemBody::Clip(Clip::new("below", 0.0));
            p.main_mut().items.push(Item::new("below", 0.0, 2.0, below));
            let half = crate::project::Rect {
                x: 0.0,
                y: 0.0,
                w: 1.0,
                h: 0.5,
            };
            let mut a = Clip::new("a", 0.0);
            let mut b = Clip::new("b", 0.0);
            (a.frame, b.frame) = (Some(half), Some(half));
            b.transition = Some(Transition {
                kind,
                duration: 0.5,
            });
            let track = p.tracks.iter_mut().find(|t| t.id == "broll").unwrap();
            track
                .items
                .push(Item::new("a", 0.0, 1.0, ItemBody::Clip(a)));
            track
                .items
                .push(Item::new("b", 1.0, 1.0, ItemBody::Clip(b)));
            for i in 0..=15 {
                let frame = draw(&p, 1.0 + i as f64 / 30.0);
                for (n, px) in frame.pixels().iter().enumerate() {
                    if n < 90 * 80 {
                        let flash =
                            matches!(kind, TransitionKind::FadeWhite | TransitionKind::LightLeak);
                        assert!(
                            flash || px.blue() < 140,
                            "{kind:?} frame {i}: what is below shows"
                        );
                    } else {
                        assert_eq!((px.red(), px.green(), px.blue()), (0, 0, 255), "{kind:?}");
                    }
                }
            }
            let end = draw(&p, 1.5);
            assert_eq!(end.pixel(45, 40).unwrap().green(), 250, "{kind:?}");
        }
    }
}
