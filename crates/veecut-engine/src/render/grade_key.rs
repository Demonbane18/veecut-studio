//! Green screen: one colour of a clip turns see-through. Colours are compared as chroma divided
//! by brightness, so a screen lit unevenly still keys as one colour, and the screen's glow is
//! taken off what is left.

use std::ops::Range;

use crate::project::{Color, ColorKey};

use super::fx::par_rows;
use super::grade::smoothstep;

/// Chroma over brightness. The offset keeps the noise of near-black pixels from looking vivid.
#[inline]
fn chroma([r, g, b]: [f32; 3]) -> (f32, f32) {
    let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    let dim = 1.0 / (y + 16.0);
    ((b - y) * 0.5389 * dim, (r - y) * 0.635 * dim)
}

struct Keyer {
    rgb: [f32; 3],
    /// The key's chroma over its squared length, or None for a gray key.
    hue: Option<(f32, f32)>,
    /// Distances under `near` vanish; from `far` on they stay.
    near: f32,
    far: f32,
    /// The key's own channel, and how hard its excess over the others is pulled down: to the
    /// higher of the two by `spill`, on towards their mean by `extra`.
    channel: usize,
    spill: f32,
    extra: f32,
}

impl Keyer {
    fn new(key: &ColorKey) -> Self {
        let Color { r, g, b, .. } = key.color;
        let rgb = [r as f32, g as f32, b as f32];
        let (u, v) = chroma(rgb);
        let length = u * u + v * v;
        let near = key.similarity.clamp(0.0, 1.0);
        let channel = (0..3)
            .max_by(|&a, &b| rgb[a].total_cmp(&rgb[b]))
            .unwrap_or(1);
        let spill = key.spill.clamp(0.0, 1.0);
        let hue = (length > 1e-3).then(|| (u / length, v / length));
        Keyer {
            rgb,
            hue,
            near,
            far: near + 0.04 + 0.5 * key.smooth.clamp(0.0, 1.0),
            channel,
            // A gray key has no glow of its own.
            spill: if hue.is_some() {
                (2.0 * spill).min(1.0)
            } else {
                0.0
            },
            extra: (2.0 * spill - 1.0).max(0.0),
        }
    }

    #[inline]
    fn pixel(&self, p: &mut [u8; 4]) {
        let rgb = [p[0] as f32, p[1] as f32, p[2] as f32];
        let far2 = self.far * self.far;
        let distance2 = match self.hue {
            Some((ku, kv)) => {
                let (u, v) = chroma(rgb);
                // How much of the key's saturation the pixel has, and how far its hue is off.
                let along = u * ku + v * kv;
                let across = 1.2 * (u * kv - v * ku);
                let short = (1.0 - along).max(0.0);
                across * across + short * short
            }
            None => {
                let d: f32 = (0..3).map(|c| (rgb[c] - self.rgb[c]).powi(2)).sum();
                d / (255.0 * 255.0)
            }
        };
        if distance2 < far2 {
            let keep = smoothstep((distance2.sqrt() - self.near) / (self.far - self.near));
            p[3] = (p[3] as f32 * keep).round() as u8;
        }
        if self.spill > 0.0 {
            let (a, b) = ((self.channel + 1) % 3, (self.channel + 2) % 3);
            let high = rgb[a].max(rgb[b]);
            let limit = high - self.extra * (high - (rgb[a] + rgb[b]) * 0.5);
            let v = rgb[self.channel];
            if v > limit {
                p[self.channel] = (v - (v - limit) * self.spill).round() as u8;
            }
        }
    }
}

/// Keys the `cols` of every row in `rows` of a straight-alpha RGBA buffer `w` pixels wide.
pub(super) fn apply(
    px: &mut [u8],
    w: usize,
    (cols, rows): (Range<usize>, Range<usize>),
    key: &ColorKey,
) {
    let stride = w * 4;
    if cols.is_empty() || rows.is_empty() {
        return;
    }
    let keyer = Keyer::new(key);
    par_rows(
        &mut px[rows.start * stride..rows.end * stride],
        stride,
        |_, band| {
            for row in band.chunks_exact_mut(stride) {
                for p in row[cols.start * 4..cols.end * 4].as_chunks_mut::<4>().0 {
                    keyer.pixel(p);
                }
            }
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keyed(key: &ColorKey, rgb: [u8; 3]) -> [u8; 4] {
        let mut p = [rgb[0], rgb[1], rgb[2], 255];
        Keyer::new(key).pixel(&mut p);
        p
    }

    #[test]
    fn a_colour_picked_from_the_screen_keys_it_under_uneven_light() {
        // Picked from the middle of a screen that runs from 40% to 140% of that brightness.
        let picked = [60u8, 170, 80];
        let key = ColorKey {
            color: Color::rgb(picked[0], picked[1], picked[2]),
            ..ColorKey::default()
        };
        let lit = |k: f32| picked.map(|c| (c as f32 * k).min(255.0) as u8);
        for k in [0.4, 0.55, 0.8, 1.0, 1.2, 1.4] {
            assert_eq!(keyed(&key, lit(k))[3], 0, "screen at {k}");
        }
        // Skin, hair, white, black, a blue shirt and a yellow one stay, unchanged.
        for keep in [
            [224, 172, 136],
            [60, 40, 30],
            [240, 240, 240],
            [8, 8, 8],
            [40, 70, 190],
            [240, 220, 40],
        ] {
            assert_eq!(keyed(&key, keep), [keep[0], keep[1], keep[2], 255]);
        }
        // Half screen, half white: the edge keeps no green rim.
        let edge = keyed(&key, [150, 205, 160]);
        assert!(edge[1] <= edge[0].max(edge[2]) + 1, "{edge:?}");
    }

    #[test]
    fn spill_at_zero_leaves_colours_and_a_gray_key_compares_colours() {
        let off = ColorKey {
            spill: 0.0,
            ..ColorKey::default()
        };
        assert_eq!(keyed(&off, [150, 205, 160])[..3], [150, 205, 160]);
        let white = ColorKey {
            color: Color::rgb(255, 255, 255),
            similarity: 0.2,
            ..ColorKey::default()
        };
        assert_eq!(keyed(&white, [250, 250, 250])[3], 0);
        assert_eq!(keyed(&white, [40, 40, 40]), [40, 40, 40, 255]);
    }
}
