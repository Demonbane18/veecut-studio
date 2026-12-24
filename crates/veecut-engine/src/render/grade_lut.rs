//! 3-D colour tables: the built-in filters, `.cube` files and a clip's own colour (`Tune`), all
//! baked into one table so a frame pays one lookup per pixel. The looks are written here as
//! curves, split toning and saturation by hue; no table is copied from anywhere.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, anyhow};

use crate::project::{Filter, FilterLook, Tune};

use super::fx::par_rows;
use super::grade::{hsv, rgb_of, smoothstep};

/// Grid points per edge for built-in looks and clip colour; both are smooth.
const GRID: usize = 33;
/// Grid for a `.cube` file that cannot be copied point for point.
const FINE_GRID: usize = 65;
const MAX_CUBE_BYTES: u64 = 32 * 1024 * 1024;

/// Bits from one channel to the next in a table entry: room for a colour times 16, times the
/// 256 the four weights add up to.
const LANE: u32 = 21;

/// A colour table ready for lookups on 8-bit pixels.
pub(crate) struct ColorLut {
    /// `n³` colours, red changing fastest, the three channels times 16 side by side so one
    /// multiplication weighs all of them.
    table: Vec<u64>,
    /// Per input value: the cell it falls in and how far into it, 0 to 256.
    axis: [(u16, u16); 256],
    /// Table steps along green and blue.
    green: usize,
    blue: usize,
}

impl ColorLut {
    fn bake(n: usize, f: impl Fn([f32; 3]) -> [f32; 3] + Sync) -> Self {
        let mut table = vec![0u64; n * n * n];
        let step = 1.0 / (n - 1) as f32;
        par_rows(&mut table, n, |first, band| {
            for (k, row) in band.chunks_exact_mut(n).enumerate() {
                let line = first + k;
                let (g, b) = ((line % n) as f32 * step, (line / n) as f32 * step);
                for (r, out) in row.iter_mut().enumerate() {
                    let [r, g, b] = f([r as f32 * step, g, b])
                        .map(|c| (c.clamp(0.0, 1.0) * 4080.0).round() as u64);
                    *out = r | (g << LANE) | (b << (2 * LANE));
                }
            }
        });
        let mut axis = [(0u16, 0u16); 256];
        for (v, at) in axis.iter_mut().enumerate() {
            let pos = (v * (n - 1) * 256 + 127) / 255;
            let cell = (pos >> 8).min(n - 2);
            *at = (cell as u16, (pos - (cell << 8)) as u16);
        }
        ColorLut {
            table,
            axis,
            green: n,
            blue: n * n,
        }
    }

    /// Tetrahedral interpolation between the grid points around `rgb`.
    #[inline]
    pub fn map(&self, rgb: [u8; 3]) -> [u8; 3] {
        let (r, g, b) = (
            self.axis[rgb[0] as usize],
            self.axis[rgb[1] as usize],
            self.axis[rgb[2] as usize],
        );
        let (dg, db) = (self.green, self.blue);
        let base = r.0 as usize + g.0 as usize * dg + b.0 as usize * db;
        let (fr, fg, fb) = (r.1 as u64, g.1 as u64, b.1 as u64);
        let hi = fr.max(fg).max(fb);
        let lo = fr.min(fg).min(fb);
        let mid = fr + fg + fb - hi - lo;
        // The two corners between the near and the far one: first along the axis that is
        // furthest in, then along all but the one least in. Ties have no weight either way.
        let far = 1 + dg + db;
        let one = if fr == hi {
            1
        } else if fg == hi {
            dg
        } else {
            db
        };
        let two = far
            - if fb == lo {
                db
            } else if fg == lo {
                dg
            } else {
                1
            };
        let half = (1 << 11) | (1 << (11 + LANE)) | (1 << (11 + 2 * LANE));
        let sum = self.table[base] * (256 - hi)
            + self.table[base + one] * (hi - mid)
            + self.table[base + two] * (mid - lo)
            + self.table[base + far] * lo
            + half;
        [
            (sum >> 12) as u8,
            (sum >> (12 + LANE)) as u8,
            (sum >> (12 + 2 * LANE)) as u8,
        ]
    }

    /// Maps the colours of part of an RGBA buffer `w` pixels wide: `cols` of every row in
    /// `rows`. Alpha is left alone.
    pub fn apply(
        &self,
        px: &mut [u8],
        w: usize,
        (cols, rows): (std::ops::Range<usize>, std::ops::Range<usize>),
    ) {
        let stride = w * 4;
        if cols.is_empty() || rows.is_empty() {
            return;
        }
        par_rows(
            &mut px[rows.start * stride..rows.end * stride],
            stride,
            |_, band| {
                for row in band.chunks_exact_mut(stride) {
                    for p in row[cols.start * 4..cols.end * 4].as_chunks_mut::<4>().0 {
                        let [r, g, b] = self.map([p[0], p[1], p[2]]);
                        (p[0], p[1], p[2]) = (r, g, b);
                    }
                }
            },
        );
    }
}

/// The tables in use, kept from frame to frame.
#[derive(Default)]
pub(crate) struct Luts {
    /// Most recently used last.
    list: Vec<(Key, Arc<ColorLut>)>,
}

#[derive(PartialEq)]
struct Key {
    tune: Tune,
    filter: Option<(FilterLook, f32)>,
    file: Option<PathBuf>,
}

impl Luts {
    /// The table for a clip's colour and filter, or None when they change nothing. `file` is the
    /// `.cube` file of a LUT filter.
    pub fn get(
        &mut self,
        tune: Option<&Tune>,
        filter: Option<&Filter>,
        file: Option<&Path>,
    ) -> Result<Option<Arc<ColorLut>>> {
        // Sharpening is not a colour; it has its own pass.
        let tune = tune.map_or_else(Tune::default, |t| Tune { sharpen: 0.0, ..*t });
        let filter = filter.filter(|f| f.amount > 0.0);
        if tune == Tune::default() && filter.is_none() {
            return Ok(None);
        }
        let found = self.list.iter().position(|(key, _)| {
            key.tune == tune
                && key.file.as_deref() == file
                && match (&key.filter, filter) {
                    (Some((look, amount)), Some(f)) => *look == f.look && *amount == f.amount,
                    (None, None) => true,
                    _ => false,
                }
        });
        if let Some(i) = found {
            let entry = self.list.remove(i);
            let lut = entry.1.clone();
            self.list.push(entry);
            return Ok(Some(lut));
        }
        let lut = Arc::new(build(tune, filter, file)?);
        if self.list.len() >= 8 {
            self.list.remove(0);
        }
        self.list.push((
            Key {
                tune,
                filter: filter.map(|f| (f.look.clone(), f.amount)),
                file: file.map(Path::to_path_buf),
            },
            lut.clone(),
        ));
        Ok(Some(lut))
    }
}

fn build(tune: Tune, filter: Option<&Filter>, file: Option<&Path>) -> Result<ColorLut> {
    let tuned = tune != Tune::default();
    let tune_then = move |c: [f32; 3]| if tuned { tuned_color(&tune, c) } else { c };
    let Some(filter) = filter else {
        return Ok(ColorLut::bake(GRID, tune_then));
    };
    let amount = filter.amount.clamp(0.0, 1.0);
    let mix = move |c: [f32; 3], to: [f32; 3]| -> [f32; 3] {
        std::array::from_fn(|i| c[i] + (to[i] - c[i]) * amount)
    };
    if let FilterLook::Lut { .. } = filter.look {
        let path = file.context("this filter needs its .cube file")?;
        let cube = read_cube(path)?;
        // Point for point when the file can be copied, else resampled finely.
        let copies = !tuned && cube.three_d && cube.min == [0.0; 3] && cube.max == [1.0; 3];
        let grid = if copies { cube.size } else { FINE_GRID };
        return Ok(ColorLut::bake(grid, |c| {
            let c = tune_then(c);
            mix(c, cube.sample(c))
        }));
    }
    let spec = spec(&filter.look);
    Ok(ColorLut::bake(GRID, move |c| {
        let c = tune_then(c);
        mix(c, spec.color(c))
    }))
}

fn luma([r, g, b]: [f32; 3]) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// A clip's own colour: white balance, exposure, contrast, the ends of the range, saturation,
/// then fade. Every step keeps grays in order.
fn tuned_color(t: &Tune, c: [f32; 3]) -> [f32; 3] {
    let warm = 0.15 * t.temperature;
    let gain = [
        (1.0 + warm) * (1.0 + 0.05 * t.tint),
        1.0 - 0.12 * t.tint,
        (1.0 - warm) * (1.0 + 0.05 * t.tint),
    ];
    let mut c: [f32; 3] = std::array::from_fn(|i| {
        let v = c[i] * gain[i] + 0.25 * t.brightness;
        ((v - 0.5) * (1.0 + t.contrast) + 0.5).clamp(0.0, 1.0)
    });
    let y = luma(c);
    // Shadows move the lower third and leave black black; highlights reach up to white, so a
    // washed-out sky comes back.
    let delta =
        t.shadows * y * (1.0 - y) * (1.0 - y) + 0.25 * t.highlights * smoothstep((y - 0.35) / 0.65);
    c = c.map(|v| (v + delta).clamp(0.0, 1.0));
    let y = luma(c);
    let sat = (1.0 + t.saturation).max(0.0);
    let lift = 0.2 * t.fade.clamp(0.0, 1.0);
    c.map(|v| lift + (y + (v - y) * sat).clamp(0.0, 1.0) * (1.0 - 1.2 * lift))
}

/// One built-in look.
struct Spec {
    exposure: f32,
    /// Above 1 darkens the middle, below 1 lifts it.
    gamma: f32,
    /// Above 0 an S-curve, below 0 flatter.
    contrast: f32,
    /// Where black and white land.
    black: f32,
    white: f32,
    temp: f32,
    /// Above 0 magenta, below 0 green.
    tint: f32,
    sat: f32,
    mono: bool,
    /// Colour added to the dark and to the bright parts.
    shadows: [f32; 3],
    highlights: [f32; 3],
    /// Per hue: centre in degrees, saturation factor, hue turn in degrees.
    hues: &'static [(f32, f32, f32)],
}

const PLAIN: Spec = Spec {
    exposure: 1.0,
    gamma: 1.0,
    contrast: 0.0,
    black: 0.0,
    white: 1.0,
    temp: 0.0,
    tint: 0.0,
    sat: 1.0,
    mono: false,
    shadows: [0.0; 3],
    highlights: [0.0; 3],
    hues: &[],
};

/// How far from its centre a hue adjustment reaches, in degrees.
const HUE_REACH: f32 = 50.0;
const ORANGE: f32 = 28.0;
const YELLOW: f32 = 55.0;
const GREEN: f32 = 115.0;
const CYAN: f32 = 185.0;
const BLUE: f32 = 220.0;

fn spec(look: &FilterLook) -> Spec {
    match look {
        FilterLook::Clean => Spec {
            gamma: 0.93,
            contrast: 0.18,
            sat: 1.12,
            ..PLAIN
        },
        FilterLook::Bright => Spec {
            exposure: 1.04,
            gamma: 0.8,
            black: 0.035,
            sat: 1.08,
            ..PLAIN
        },
        FilterLook::Golden => Spec {
            temp: 0.3,
            contrast: 0.15,
            sat: 1.05,
            highlights: [0.06, 0.035, -0.06],
            shadows: [0.035, 0.01, -0.025],
            hues: &[(ORANGE, 1.15, 0.0), (GREEN, 0.85, -18.0), (BLUE, 0.75, 0.0)],
            ..PLAIN
        },
        FilterLook::Sunset => Spec {
            contrast: 0.22,
            sat: 1.12,
            highlights: [0.11, 0.01, -0.1],
            shadows: [0.045, -0.035, 0.09],
            ..PLAIN
        },
        FilterLook::Rosy => Spec {
            gamma: 0.9,
            black: 0.045,
            highlights: [0.055, -0.015, 0.025],
            shadows: [0.045, -0.01, 0.035],
            hues: &[(GREEN, 0.75, 0.0)],
            ..PLAIN
        },
        FilterLook::Peach => Spec {
            temp: 0.12,
            gamma: 0.9,
            contrast: -0.1,
            black: 0.06,
            highlights: [0.06, 0.02, -0.025],
            hues: &[
                (ORANGE, 1.12, 0.0),
                (BLUE, 0.7, -10.0),
                (GREEN, 0.75, -10.0),
            ],
            ..PLAIN
        },
        FilterLook::Mint => Spec {
            gamma: 0.9,
            black: 0.05,
            sat: 0.94,
            shadows: [-0.04, 0.05, 0.025],
            highlights: [-0.02, 0.02, 0.01],
            hues: &[(GREEN, 1.0, 20.0)],
            ..PLAIN
        },
        FilterLook::Ocean => Spec {
            temp: -0.2,
            contrast: 0.22,
            shadows: [-0.07, 0.025, 0.09],
            highlights: [-0.03, 0.015, 0.03],
            hues: &[(BLUE, 1.3, -8.0), (CYAN, 1.25, 0.0), (GREEN, 0.9, 25.0)],
            ..PLAIN
        },
        FilterLook::Arctic => Spec {
            temp: -0.32,
            gamma: 0.88,
            black: 0.05,
            sat: 0.68,
            highlights: [-0.025, 0.0, 0.05],
            shadows: [-0.015, 0.0, 0.045],
            ..PLAIN
        },
        FilterLook::Forest => Spec {
            gamma: 1.08,
            contrast: 0.25,
            sat: 0.96,
            shadows: [0.01, 0.012, -0.035],
            hues: &[(GREEN, 1.1, 18.0), (YELLOW, 0.95, 16.0), (BLUE, 0.7, -12.0)],
            ..PLAIN
        },
        FilterLook::Film => Spec {
            contrast: 0.25,
            black: 0.045,
            white: 0.955,
            sat: 0.9,
            shadows: [-0.022, 0.025, 0.002],
            highlights: [0.035, 0.012, -0.025],
            hues: &[(GREEN, 0.82, 8.0)],
            ..PLAIN
        },
        FilterLook::Faded => Spec {
            contrast: -0.22,
            black: 0.14,
            white: 0.93,
            sat: 0.72,
            ..PLAIN
        },
        FilterLook::Vintage => Spec {
            temp: 0.18,
            black: 0.09,
            white: 0.92,
            sat: 0.62,
            contrast: 0.08,
            highlights: [0.065, 0.028, -0.085],
            shadows: [0.035, 0.0, -0.015],
            ..PLAIN
        },
        FilterLook::Nineties => Spec {
            contrast: 0.28,
            black: 0.035,
            tint: 0.18,
            sat: 1.22,
            shadows: [0.02, -0.015, 0.055],
            highlights: [0.025, 0.0, -0.02],
            ..PLAIN
        },
        FilterLook::Noir => Spec {
            gamma: 1.12,
            contrast: 0.65,
            mono: true,
            ..PLAIN
        },
        FilterLook::Silver => Spec {
            gamma: 0.82,
            contrast: 0.12,
            black: 0.07,
            white: 0.97,
            mono: true,
            ..PLAIN
        },
        FilterLook::Drama => Spec {
            gamma: 1.1,
            contrast: 0.6,
            sat: 0.6,
            shadows: [-0.008, 0.0, 0.018],
            ..PLAIN
        },
        FilterLook::Cinema => Spec {
            contrast: 0.25,
            shadows: [-0.075, 0.018, 0.07],
            highlights: [0.07, 0.018, -0.065],
            hues: &[(ORANGE, 1.14, 0.0), (GREEN, 0.65, 20.0)],
            ..PLAIN
        },
        FilterLook::Night => Spec {
            exposure: 0.66,
            gamma: 1.08,
            contrast: 0.15,
            temp: -0.45,
            sat: 0.55,
            shadows: [-0.015, 0.0, 0.06],
            ..PLAIN
        },
        FilterLook::Pastel => Spec {
            gamma: 0.76,
            contrast: -0.18,
            black: 0.12,
            sat: 0.82,
            highlights: [0.02, -0.005, 0.03],
            hues: &[(CYAN, 1.2, 0.0), (ORANGE, 1.05, -6.0)],
            ..PLAIN
        },
        FilterLook::Lut { .. } => PLAIN,
    }
}

impl Spec {
    fn color(&self, c: [f32; 3]) -> [f32; 3] {
        let warm = 0.15 * self.temp;
        let gain = [
            (1.0 + warm) * (1.0 + 0.05 * self.tint),
            1.0 - 0.1 * self.tint,
            (1.0 - warm) * (1.0 + 0.05 * self.tint),
        ];
        let mut c: [f32; 3] = std::array::from_fn(|i| {
            (c[i] * gain[i] * self.exposure)
                .clamp(0.0, 1.0)
                .powf(self.gamma)
        });
        if !self.hues.is_empty()
            && let Some((h, s, v)) = hsv_f(c)
        {
            let (mut sat, mut turn) = (s, 0.0);
            for &(centre, factor, shift) in self.hues {
                let away = ((h - centre + 540.0).rem_euclid(360.0) - 180.0).abs();
                let w = smoothstep(1.0 - away / HUE_REACH);
                sat *= 1.0 + (factor - 1.0) * w;
                turn += shift * w;
            }
            c = rgb_of(h + turn, sat.clamp(0.0, 1.0), v);
        }
        // Black and white as through an orange glass, which keeps faces and red clothes light.
        let (y, sat) = if self.mono {
            (0.36 * c[0] + 0.54 * c[1] + 0.1 * c[2], 0.0)
        } else {
            (luma(c), self.sat)
        };
        c = c.map(|v| (y + (v - y) * sat).clamp(0.0, 1.0));
        c = c.map(|v| v + self.contrast * (smoothstep(v) - v));
        let y = luma(c);
        let (dark, light) = ((1.0 - y) * (1.0 - y), y * y);
        std::array::from_fn(|i| {
            let tinted = c[i] + self.shadows[i] * dark + self.highlights[i] * light;
            self.black + tinted.clamp(0.0, 1.0) * (self.white - self.black)
        })
    }
}

fn hsv_f([r, g, b]: [f32; 3]) -> Option<(f32, f32, f32)> {
    hsv([r, g, b].map(|c| (c * 255.0).round() as u8))
}

/// The table of a `.cube` file: 1-D curves or a 3-D grid, red changing fastest.
pub(crate) struct Cube {
    size: usize,
    three_d: bool,
    min: [f32; 3],
    max: [f32; 3],
    data: Vec<[f32; 3]>,
}

impl Cube {
    fn sample(&self, c: [f32; 3]) -> [f32; 3] {
        let n = self.size;
        let at: [(usize, f32); 3] = std::array::from_fn(|i| {
            let p = ((c[i] - self.min[i]) / (self.max[i] - self.min[i])).clamp(0.0, 1.0)
                * (n - 1) as f32;
            let cell = (p as usize).min(n - 2);
            (cell, p - cell as f32)
        });
        if !self.three_d {
            return std::array::from_fn(|i| {
                let (cell, f) = at[i];
                self.data[cell][i] * (1.0 - f) + self.data[cell + 1][i] * f
            });
        }
        let [(r, fr), (g, fg), (b, fb)] = at;
        let (dg, db) = (n, n * n);
        let base = r + g * dg + b * db;
        let (one, two, hi, mid, lo) = if fr >= fg {
            if fg >= fb {
                (1, 1 + dg, fr, fg, fb)
            } else if fr >= fb {
                (1, 1 + db, fr, fb, fg)
            } else {
                (db, 1 + db, fb, fr, fg)
            }
        } else if fb >= fg {
            (db, dg + db, fb, fg, fr)
        } else if fb >= fr {
            (dg, dg + db, fg, fb, fr)
        } else {
            (dg, 1 + dg, fg, fr, fb)
        };
        std::array::from_fn(|i| {
            self.data[base][i] * (1.0 - hi)
                + self.data[base + one][i] * (hi - mid)
                + self.data[base + two][i] * (mid - lo)
                + self.data[base + 1 + dg + db][i] * lo
        })
    }
}

/// Reads and checks a `.cube` file.
pub(crate) fn read_cube(path: &Path) -> Result<Cube> {
    let bytes = crate::fsutil::read_up_to(path, MAX_CUBE_BYTES)?;
    parse_cube(&String::from_utf8_lossy(&bytes))
        .map_err(|why| anyhow!("{} is not a .cube color file: {why}", path.display()))
}

/// The reason is the second half of one sentence.
fn parse_cube(text: &str) -> Result<Cube, String> {
    let mut size: Option<(usize, bool)> = None;
    let (mut min, mut max) = ([0.0f32; 3], [1.0f32; 3]);
    let mut data: Vec<[f32; 3]> = Vec::new();
    for (number, line) in text.trim_start_matches('\u{feff}').lines().enumerate() {
        let line = line.split('#').next().unwrap_or("").trim();
        let mut words = line.split_whitespace();
        let Some(first) = words.next() else { continue };
        let at = number + 1;
        let numbers = |words: std::str::SplitWhitespace, want: usize| {
            let mut out = [0.0f32; 3];
            let mut n = 0;
            for word in words {
                let v = word.parse::<f32>().ok().filter(|v| v.is_finite());
                match (v, n < want) {
                    (Some(v), true) => out[n] = v,
                    _ => return Err(format!("line {at} needs {want} numbers")),
                }
                n += 1;
            }
            if n != want {
                return Err(format!("line {at} needs {want} numbers"));
            }
            Ok(out)
        };
        if first.parse::<f32>().is_ok() {
            let Some((n, three_d)) = size else {
                return Err("it has numbers before its size".into());
            };
            let expected = if three_d { n * n * n } else { n };
            if data.len() == expected {
                return Err(format!("it has more than its {expected} rows of colors"));
            }
            data.push(numbers(line.split_whitespace(), 3)?);
            continue;
        }
        if !data.is_empty() {
            return Err(format!("line {at} is not a row of three numbers"));
        }
        match first {
            "LUT_1D_SIZE" | "LUT_3D_SIZE" => {
                if size.is_some() {
                    return Err("it gives its size twice".into());
                }
                let n = words
                    .next()
                    .and_then(|w| w.parse::<usize>().ok())
                    .filter(|n| (2..=65).contains(n))
                    .ok_or("its size must be a whole number from 2 to 65")?;
                size = Some((n, first == "LUT_3D_SIZE"));
                data.reserve(if first == "LUT_3D_SIZE" { n * n * n } else { n });
            }
            "DOMAIN_MIN" => min = numbers(words, 3)?,
            "DOMAIN_MAX" => max = numbers(words, 3)?,
            "LUT_1D_INPUT_RANGE" | "LUT_3D_INPUT_RANGE" => {
                let [lo, hi, _] = numbers(words, 2)?;
                (min, max) = ([lo; 3], [hi; 3]);
            }
            // TITLE and the notes some programs add.
            _ => {}
        }
    }
    let Some((n, three_d)) = size else {
        return Err("it has no LUT_1D_SIZE or LUT_3D_SIZE line".into());
    };
    let expected = if three_d { n * n * n } else { n };
    if data.len() != expected {
        return Err(format!(
            "it has {} of its {expected} rows of colors",
            data.len()
        ));
    }
    if (0..3).any(|i| max[i] <= min[i]) {
        return Err("DOMAIN_MAX must be above DOMAIN_MIN".into());
    }
    Ok(Cube {
        size: n,
        three_d,
        min,
        max,
        data,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_small_picture_gets_the_colors_the_video_gets() {
        let noir = Filter {
            look: FilterLook::Noir,
            amount: 1.0,
        };
        let mut px = [200u8, 40, 40, 128, 10, 220, 90, 255];
        super::super::filter_rgba(&mut px, 2, &noir, None).unwrap();
        let want = lut_of(FilterLook::Noir, 1.0);
        assert_eq!(px[..3], want.map([200, 40, 40]));
        assert_eq!(px[4..7], want.map([10, 220, 90]));
        assert_eq!([px[3], px[7]], [128, 255], "alpha is left alone");
        let off = Filter {
            amount: 0.0,
            ..noir.clone()
        };
        let mut same = [200u8, 40, 40, 128];
        super::super::filter_rgba(&mut same, 1, &off, None).unwrap();
        assert_eq!(same, [200, 40, 40, 128]);
        assert!(super::super::filter_rgba(&mut same, 3, &noir, None).is_err());
    }

    fn lut_of(look: FilterLook, amount: f32) -> Arc<ColorLut> {
        Luts::default()
            .get(None, Some(&Filter { look, amount }), None)
            .unwrap()
            .unwrap()
    }

    fn samples() -> impl Iterator<Item = [u8; 3]> {
        (0..=255u16).step_by(17).flat_map(|r| {
            (0..=255u16).step_by(17).flat_map(move |g| {
                (0..=255u16)
                    .step_by(17)
                    .map(move |b| [r as u8, g as u8, b as u8])
            })
        })
    }

    #[test]
    fn a_filter_at_half_is_halfway_and_at_zero_is_no_table() {
        let mut luts = Luts::default();
        let none = Filter {
            look: FilterLook::Cinema,
            amount: 0.0,
        };
        assert!(luts.get(None, Some(&none), None).unwrap().is_none());
        assert!(
            luts.get(Some(&Tune::default()), None, None)
                .unwrap()
                .is_none()
        );
        for look in FilterLook::ALL {
            let (half, full) = (lut_of(look.clone(), 0.5), lut_of(look.clone(), 1.0));
            for rgb in samples() {
                let (h, f) = (half.map(rgb), full.map(rgb));
                for c in 0..3 {
                    let want = (rgb[c] as i32 + f[c] as i32) / 2;
                    assert!(
                        (h[c] as i32 - want).abs() <= 2,
                        "{look:?} {rgb:?}: {h:?} between {rgb:?} and {f:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn every_look_changes_the_picture_and_keeps_grays_in_order() {
        for look in FilterLook::ALL {
            let lut = lut_of(look.clone(), 1.0);
            let moved = samples().filter(|&rgb| {
                let out = lut.map(rgb);
                (0..3).any(|c| out[c].abs_diff(rgb[c]) > 10)
            });
            assert!(moved.count() > 200, "{look:?} barely does anything");
            let mut last = 0;
            for v in 0..=255u8 {
                let [r, g, b] = lut.map([v; 3]).map(|c| c as i32);
                let y = (54 * r + 183 * g + 19 * b) >> 8;
                assert!(y >= last - 1, "{look:?} folds the grays at {v}");
                last = y;
            }
        }
    }

    #[test]
    fn tune_moves_what_it_says() {
        let lut = |t: Tune| Luts::default().get(Some(&t), None, None).unwrap().unwrap();
        let d = Tune::default;
        let gray = lut(Tune {
            saturation: -1.0,
            ..d()
        })
        .map([200, 40, 60]);
        assert!(gray[0].abs_diff(gray[1]) <= 1 && gray[1].abs_diff(gray[2]) <= 1);
        let warm = lut(Tune {
            temperature: 1.0,
            ..d()
        })
        .map([128; 3]);
        assert!(warm[0] > 140 && warm[2] < 116, "{warm:?}");
        let magenta = lut(Tune { tint: 1.0, ..d() }).map([128; 3]);
        assert!(magenta[1] + 15 < magenta[0], "{magenta:?}");
        let open = lut(Tune {
            shadows: 1.0,
            ..d()
        });
        assert!(open.map([60; 3])[0] > 90 && open.map([0; 3])[0] == 0);
        assert!(open.map([230; 3])[0].abs_diff(230) < 8);
        let sky = lut(Tune {
            highlights: -1.0,
            ..d()
        });
        assert!(sky.map([250; 3])[0] < 205 && sky.map([40; 3])[0] == 40);
        let fade = lut(Tune { fade: 1.0, ..d() });
        assert!(fade.map([0; 3])[0].abs_diff(51) <= 1 && fade.map([255; 3])[0] < 255);
        let bright = lut(Tune {
            brightness: 0.4,
            ..d()
        });
        assert!(bright.map([100; 3])[0].abs_diff(126) <= 1);
        let contrast = lut(Tune {
            contrast: 0.5,
            ..d()
        });
        assert!(contrast.map([64; 3])[0] < 40 && contrast.map([192; 3])[0] > 216);
    }

    /// A cube of `size` points whose colour is `f` of the point.
    fn cube_text(size: usize, f: impl Fn([f32; 3]) -> [f32; 3]) -> String {
        let step = 1.0 / (size - 1) as f32;
        let mut text = format!("# test\nTITLE \"t\"\nLUT_3D_SIZE {size}\n");
        for b in 0..size {
            for g in 0..size {
                for r in 0..size {
                    let [r, g, b] = f([r, g, b].map(|i| i as f32 * step));
                    text.push_str(&format!("{r:.6} {g:.6} {b:.6}\n"));
                }
            }
        }
        text
    }

    #[test]
    fn a_cube_file_is_looked_up_red_fastest() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("swap.cube");
        // Red and blue change places.
        std::fs::write(&path, cube_text(2, |[r, g, b]| [b, g, r])).unwrap();
        let filter = Filter {
            look: FilterLook::Lut {
                asset: "lut".into(),
            },
            amount: 1.0,
        };
        let lut = Luts::default()
            .get(None, Some(&filter), Some(&path))
            .unwrap()
            .unwrap();
        for rgb in samples() {
            let out = lut.map(rgb);
            for c in 0..3 {
                assert!(out[c].abs_diff(rgb[2 - c]) <= 1, "{rgb:?} -> {out:?}");
            }
        }
    }

    #[test]
    fn one_dimensional_cubes_and_domains_are_read() {
        // Each channel through its own curve, over a domain of 0 to 2.
        let cube = parse_cube(
            "LUT_1D_SIZE 3\nDOMAIN_MIN 0 0 0\nDOMAIN_MAX 2 2 2\n0 1 0 # black\n0.5 0.5 0\n1 0 0\n",
        )
        .unwrap();
        assert_eq!(cube.sample([1.0, 1.0, 1.0]), [0.5, 0.5, 0.0]);
        assert_eq!(cube.sample([0.5, 0.0, 2.0]), [0.25, 1.0, 0.0]);
    }

    #[test]
    fn bad_cube_files_are_refused_in_one_sentence() {
        for (text, why) in [
            ("hello", "no LUT_1D_SIZE"),
            ("LUT_3D_SIZE 1\n", "from 2 to 65"),
            ("LUT_3D_SIZE 66\n", "from 2 to 65"),
            ("LUT_3D_SIZE 2\n0 0 0\n", "1 of its 8 rows"),
            ("LUT_1D_SIZE 2\n0 0 0\n1 1\n", "needs 3 numbers"),
            ("LUT_1D_SIZE 2\n0 0 0\n1 1 nan\n", "needs 3 numbers"),
            ("LUT_1D_SIZE 2\n0 0 0\n1 1 1\n1 1 1\n", "more than its 2"),
            ("0 0 0\nLUT_1D_SIZE 2\n", "before its size"),
            (
                "LUT_1D_SIZE 2\nDOMAIN_MAX 0 1 1\n0 0 0\n1 1 1\n",
                "above DOMAIN_MIN",
            ),
        ] {
            let got = parse_cube(text).err().unwrap_or_default();
            assert!(got.contains(why), "{text:?}: {got:?}");
            assert!(!got.contains('\n'));
        }
    }

    #[test]
    fn a_color_file_is_read_only_when_it_ends() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("huge.cube");
        let huge = std::fs::File::create(&file).unwrap();
        huge.set_len(MAX_CUBE_BYTES + 1).unwrap();
        let error = |path: &Path| read_cube(path).err().unwrap().to_string();
        assert!(error(&file).contains("too large"));
        // A pipe or a device in a project from somebody else may never end.
        #[cfg(unix)]
        {
            let pipe = dir.path().join("pipe.cube");
            let made = std::process::Command::new("mkfifo").arg(&pipe).status();
            assert!(made.unwrap().success());
            let to = pipe.clone();
            std::thread::spawn(move || std::fs::write(to, "LUT_1D_SIZE 2\n0 0 0\n1 1 1\n"));
            assert!(error(&pipe).contains("not a file"));
        }
    }
}
