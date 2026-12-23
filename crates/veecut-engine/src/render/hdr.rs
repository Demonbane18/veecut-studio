//! HDR video (HLG and PQ, as phones record it) as the SDR picture everything else works with.
//! The conversion is here, not in ffmpeg, so it is the same with every build: `scale` only
//! learned it in ffmpeg 8, and `zscale` is missing from Homebrew's.

use std::sync::LazyLock;

use super::fx::par_rows;

/// How an HDR picture codes light (BT.2100).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Hdr {
    /// Hybrid log-gamma: iPhones and most cameras.
    Hlg,
    /// Perceptual quantizer: HDR10 and HDR10+.
    Pq,
}

/// Light of a white page in HDR video, in cd/m² (BT.2408). It becomes SDR white.
const WHITE: f64 = 203.0;

/// Light above this share of SDR white bends towards white instead of clipping hard.
const KNEE: f32 = 0.9;

struct Tables {
    /// Light for the top 12 bits of a code value, 1.0 being SDR white. For HLG that is the
    /// scene's light, which `gain` brings to the screen.
    light: Vec<f32>,
    /// HLG: what a 1,000 cd/m² screen makes of the scene's light, by the root of its luminance.
    gain: Option<Vec<f32>>,
}

/// Steps in a [`Tables`] table.
const STEPS: usize = 4096;

static HLG: LazyLock<Tables> = LazyLock::new(|| Tables {
    light: table(|e| {
        let (a, b, c) = (0.178_832_77, 0.284_668_92, 0.559_910_73);
        if e <= 0.5 {
            e * e / 3.0
        } else {
            (((e - c) / a).exp() + b) / 12.0
        }
    }),
    gain: Some(table(|root| (root * root).powf(0.2) * 1_000.0 / WHITE)),
});

static PQ: LazyLock<Tables> = LazyLock::new(|| Tables {
    light: table(|e| {
        let (m1, m2) = (0.159_301_757_812_5, 78.843_75);
        let (c1, c2, c3) = (0.835_937_5, 18.851_562_5, 18.687_5);
        let p = e.powf(1.0 / m2);
        ((p - c1).max(0.0) / (c2 - c3 * p)).powf(1.0 / m1) * 10_000.0 / WHITE
    }),
    gain: None,
});

/// The 8-bit sRGB value of light 0 to 1 in 65,536 steps.
static SRGB: LazyLock<Vec<u8>> = LazyLock::new(|| {
    (0..=u16::MAX)
        .map(|i| {
            let v = f64::from(i) / 65_535.0;
            let v = if v <= 0.003_130_8 {
                v * 12.92
            } else {
                1.055 * v.powf(1.0 / 2.4) - 0.055
            };
            (v * 255.0).round() as u8
        })
        .collect()
});

fn table(f: impl Fn(f64) -> f64) -> Vec<f32> {
    (0..STEPS)
        .map(|i| f(i as f64 / (STEPS - 1) as f64) as f32)
        .collect()
}

/// Converts `wide`, rows of `width` 16-bit little-endian RGBA pixels, to 8-bit RGBA in `out`.
/// With `bars`, fully transparent pixels become that opaque colour: the letterbox around a
/// picture that has no transparency of its own.
pub(crate) fn to_sdr(hdr: Hdr, wide: &[u8], out: &mut [u8], width: usize, bars: Option<[u8; 3]>) {
    let tables = match hdr {
        Hdr::Hlg => &*HLG,
        Hdr::Pq => &*PQ,
    };
    let srgb = &**SRGB;
    par_rows(out, width * 4, |first, rows| {
        let wide = wide[first * width * 8..].as_chunks::<8>().0;
        for (out, px) in rows.as_chunks_mut::<4>().0.iter_mut().zip(wide) {
            if let (Some([r, g, b]), [0, 0]) = (bars, [px[6], px[7]]) {
                *out = [r, g, b, 255];
                continue;
            }
            let light = |i: usize| {
                let code = u16::from_le_bytes([px[i], px[i + 1]]);
                tables.light[usize::from(code >> 4)]
            };
            let (mut r, mut g, mut b) = (light(0), light(2), light(4));
            if let Some(gain) = &tables.gain {
                let y = 0.2627 * r + 0.6780 * g + 0.0593 * b;
                let gain = gain[(y.sqrt() * (STEPS - 1) as f32) as usize];
                (r, g, b) = (r * gain, g * gain, b * gain);
            }
            // BT.2020 to BT.709 primaries.
            let rgb = [
                1.660_491 * r - 0.587_641 * g - 0.072_850 * b,
                -0.124_550 * r + 1.132_900 * g - 0.008_349 * b,
                -0.018_151 * r - 0.100_579 * g + 1.118_730 * b,
            ];
            // One factor for all three keeps the hue of bright colours.
            let peak = rgb[0].max(rgb[1]).max(rgb[2]);
            let scale = if peak > KNEE {
                let over = (peak - KNEE) / (1.0 - KNEE);
                (1.0 - (1.0 - KNEE) * (-over).exp()) / peak
            } else {
                1.0
            };
            for (out, light) in out.iter_mut().zip(rgb) {
                *out = srgb[(light * scale * 65_535.0 + 0.5) as usize];
            }
            out[3] = px[7];
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Codes SDR colours as an HDR camera would and expects them back, and light above white
    /// to stay in order without a jump.
    #[test]
    fn sdr_colours_survive_the_trip_through_hdr() {
        let linear = |v: u8| {
            let v = f64::from(v) / 255.0;
            if v <= 0.040_45 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        let hlg = |light: [f64; 3]| {
            let screen = light.map(|v| v * WHITE / 1_000.0);
            let y = 0.2627 * screen[0] + 0.6780 * screen[1] + 0.0593 * screen[2];
            let scene = screen.map(|v| v / y.max(1e-9).powf(1.0 - 1.0 / 1.2));
            scene.map(|v| {
                if v <= 1.0 / 12.0 {
                    (3.0 * v).sqrt()
                } else {
                    0.178_832_77 * (12.0 * v - 0.284_668_92).ln() + 0.559_910_73
                }
            })
        };
        let pq = |light: [f64; 3]| {
            light.map(|v| {
                let y = (v * WHITE / 10_000.0).powf(0.159_301_757_812_5);
                ((0.835_937_5 + 18.851_562_5 * y) / (1.0 + 18.687_5 * y)).powf(78.843_75)
            })
        };
        let convert = |hdr: Hdr, signal: [f64; 3]| {
            let mut wide = Vec::new();
            for v in [signal[0], signal[1], signal[2], 1.0] {
                wide.extend_from_slice(
                    &((v.clamp(0.0, 1.0) * 65_535.0).round() as u16).to_le_bytes(),
                );
            }
            let mut out = [0; 4];
            to_sdr(hdr, &wide, &mut out, 1, None);
            out
        };
        let colours = [
            [200, 50, 50],
            [50, 200, 50],
            [50, 50, 200],
            [224, 172, 136],
            [128, 128, 128],
            [16, 16, 16],
            [255, 255, 255],
        ];
        for colour in colours {
            let [r, g, b] = colour.map(linear);
            // BT.709 to BT.2020 primaries.
            let light = [
                0.6274 * r + 0.3293 * g + 0.0433 * b,
                0.0691 * r + 0.9195 * g + 0.0114 * b,
                0.0164 * r + 0.0880 * g + 0.8956 * b,
            ];
            for (hdr, signal) in [(Hdr::Hlg, hlg(light)), (Hdr::Pq, pq(light))] {
                let got = convert(hdr, signal);
                let off = colour.iter().zip(got).map(|(want, got)| want.abs_diff(got));
                assert!(off.max() <= Some(5), "{hdr:?} {colour:?} became {got:?}");
                assert_eq!(got[3], 255);
            }
        }
        // Greys from black to four times white.
        for (hdr, code) in [(Hdr::Hlg, &hlg as &dyn Fn(_) -> _), (Hdr::Pq, &pq)] {
            let mut last = 0;
            for step in 0..400 {
                let grey = convert(hdr, code([f64::from(step) / 100.0; 3]))[0];
                assert!(grey >= last && grey - last < 26, "{hdr:?} {last} to {grey}");
                last = grey;
            }
            assert_eq!(last, 255);
        }
    }
}
