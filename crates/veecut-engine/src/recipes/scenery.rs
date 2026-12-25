//! What stands behind the words of a video without a camera: three large discs over two colors,
//! near ones brighter and faster than far ones, so that it has depth. They drift all the time and
//! go on to another arrangement with each new sentence. The colors suit what is talked about.

use anyhow::Result;
use serde_json::json;

use super::subjects::{self, Topic};
use crate::ops::{self, Op};
use crate::project::{
    Backdrop, Color, Ease, Fill, Item, ItemBody, Key, Motion, Project, SCENERY, Shape, ShapeKind,
    Track, TrackKind,
};

/// The two colors behind everything, and of the far, the middle and the near disc.
type Palette = [(Color, Color); 4];

const fn rgb(hex: u32) -> Color {
    Color::rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// Dark enough behind and in the middle for white and yellow letters.
#[rustfmt::skip]
const PALETTES: [(Topic, [(u32, u32); 4]); 9] = [
    (Topic::Home,   [(0x4A1426, 0x2A0B1C), (0x8A2A33, 0x5E1A2B), (0xD2553A, 0x9C3430), (0xF2A65A, 0xD9703F)]),
    (Topic::Money,  [(0x0A3A2E, 0x06231F), (0x13604A, 0x0C4238), (0x2E9A63, 0x1A6B4C), (0xE9C46A, 0xC79A3B)]),
    (Topic::Tech,   [(0x0B2447, 0x07162E), (0x15427A, 0x0E2C57), (0x2C7DC4, 0x1B558F), (0x5FD0D6, 0x2F9FB0)]),
    (Topic::Sky,    [(0x0D1330, 0x070A1C), (0x1F2C66, 0x141C45), (0x3F56B0, 0x2A3A80), (0xF4D58D, 0xD6A960)]),
    (Topic::Nature, [(0x123524, 0x0A2018), (0x1F5C3A, 0x15422C), (0x4E9A47, 0x2F6F3C), (0xB8D66B, 0x83AE45)]),
    (Topic::Food,   [(0x4A2410, 0x2B1409), (0x8A4517, 0x5F2E12), (0xD07A24, 0xA15417), (0xF3C04E, 0xDB952F)]),
    (Topic::Body,   [(0x0A3540, 0x062028), (0x0F5A66, 0x0B404B), (0x1E9C99, 0x146F73), (0xF29C86, 0xDB6E63)]),
    (Topic::People, [(0x4A1238, 0x2B0A22), (0x861F52, 0x5D153F), (0xCF3F6B, 0x9A2B55), (0xF7B2A0, 0xEA8380)]),
    (Topic::Work,   [(0x2C2F3A, 0x191B23), (0x4A5164, 0x333848), (0xC25B3F, 0x8F402F), (0xE8D9B8, 0xC9B286)]),
];

/// Where the far, the middle and the near disc stand: how far their middle is from the middle of
/// the picture, in its widths and heights, and how large they are, in its heights. The near one is
/// as bright as the words, so it stays above them, also on its way.
const PLACES: [[(f32, f32, f32); 3]; 5] = [
    [
        (-0.35, -0.28, 1.00),
        (0.42, 0.32, 0.62),
        (0.30, -0.35, 0.20),
    ],
    [
        (0.32, -0.32, 1.06),
        (-0.44, 0.27, 0.58),
        (-0.32, -0.37, 0.24),
    ],
    [
        (0.10, 0.44, 1.00),
        (-0.48, -0.30, 0.60),
        (0.34, -0.31, 0.21),
    ],
    [
        (-0.42, 0.22, 1.08),
        (0.36, -0.42, 0.60),
        (-0.26, -0.38, 0.25),
    ],
    [
        (0.40, 0.12, 1.00),
        (-0.34, 0.46, 0.66),
        (-0.36, -0.33, 0.21),
    ],
];

/// Seconds a move takes and how much later it begins, for each disc.
const MOVES: [(f64, f64); 3] = [(1.1, 0.0), (0.95, 0.05), (0.8, 0.1)];
/// How far on its way to the next place a disc drifts while a sentence is said.
const DRIFT: f32 = 0.1;
/// The discs stay at least this long, also when sentences are short.
const STAYS: f64 = 2.2;

/// A number of the words' own, so that two videos about the same thing look different.
fn own(words: &[&str]) -> usize {
    let letters = words.iter().flat_map(|word| word.bytes());
    letters.fold(7, |sum: usize, byte| {
        sum.wrapping_mul(31).wrapping_add(usize::from(byte))
    })
}

/// Where the disc of `layer` is from the first to the last second. `first` is the arrangement it
/// begins with.
fn keys(starts: &[f64], total: f64, layer: usize, first: usize, aspect: f32) -> Vec<Key> {
    let mirrored = if (first / PLACES.len()).is_multiple_of(2) {
        1.0
    } else {
        -1.0
    };
    // `drift`: how much of the way to the next place.
    let pose = |place: usize, drift: f32| {
        let at = |place: usize| PLACES[(first + place) % PLACES.len()][layer];
        let (from, to) = (at(place), at(place + 1));
        let mix = |a: f32, b: f32| a + (b - a) * drift;
        let (x, y, size) = (mix(from.0, to.0), mix(from.1, to.1), mix(from.2, to.2));
        // Larger where the sides are far apart.
        let scale = size * if aspect > 1.0 { 1.4 } else { 1.0 };
        Key {
            x: x * mirrored,
            y,
            scale,
            ease: Ease::Linear,
            ..Key::default()
        }
    };
    let mut cuts = vec![0.0];
    for &start in starts {
        if start - cuts[cuts.len() - 1] >= STAYS && total - start >= STAYS / 2.0 {
            cuts.push(start);
        }
    }
    let (takes, lag) = MOVES[layer];
    // It has begun to move when the sentence begins.
    let begins = |cut: f64| cut - 0.2 + lag;
    let mut keys = Vec::with_capacity(cuts.len() * 2);
    for (i, &cut) in cuts.iter().enumerate() {
        keys.push(Key {
            t: if i == 0 { 0.0 } else { begins(cut) + takes },
            ease: if i == 0 { Ease::Linear } else { Ease::InOut },
            ..pose(i, 0.0)
        });
        keys.push(Key {
            t: cuts.get(i + 1).map_or(total, |next| begins(*next)),
            ..pose(i, DRIFT)
        });
    }
    keys
}

/// Puts the moving background behind everything, for a video whose words are `words` and whose
/// sentences begin at `starts`.
pub(crate) fn lay(p: &mut Project, words: &[&str], starts: &[f64], total: f64) -> Result<()> {
    let own = own(words);
    let palette = match subjects::topic(words) {
        Some(topic) => PALETTES.iter().find(|(of, _)| *of == topic),
        None => None,
    };
    let palette = palette.unwrap_or(&PALETTES[own / 16 % PALETTES.len()]).1;
    let palette: Palette = palette.map(|(from, to)| (rgb(from), rgb(to)));
    let aspect = p.canvas.width as f32 / p.canvas.height as f32;
    let first = own % (PLACES.len() * 2);
    let items = palette[1..].iter().enumerate().map(|(layer, &(from, to))| {
        let shape = Shape {
            kind: ShapeKind::Ellipse,
            // The whole canvas, so that nothing else makes room for it. Drawing makes it round.
            frame: None,
            fill: Some(Fill::Gradient {
                from,
                to,
                angle: 90.0,
                radial: false,
            }),
            stroke: None,
            radius: 0.0,
            anim: None,
        };
        let id = format!("{SCENERY}-{}", layer + 1);
        let mut item = Item::new(id, 0.0, total, ItemBody::Shape(shape));
        item.motion = Some(Motion {
            keys: keys(starts, total, layer, first, aspect),
            ..Motion::default()
        });
        item.group = Some(SCENERY.into());
        item
    });
    let track = Track {
        id: SCENERY.into(),
        kind: TrackKind::Overlay,
        name: "Background".into(),
        muted: false,
        hidden: false,
        locked: true,
        items: items.collect(),
    };
    let mut tracks = p.tracks.clone();
    tracks.retain(|track| track.id != SCENERY);
    tracks.insert(1, track);
    let (from, to) = palette[0];
    let set = |path: &str, value| Op::Set {
        path: path.into(),
        value,
    };
    let backdrop = Backdrop::Gradient {
        from,
        to,
        angle: 90.0,
    };
    ops::apply_all(
        p,
        &[
            set("/canvas/background", json!(from)),
            set("/canvas/backdrop", json!(backdrop)),
            set("/tracks", json!(tracks)),
        ],
    )?;
    Ok(())
}

/// Gives the background shades of `color`, and lets its circles stand `still` or takes them away
/// with `none`.
pub(crate) fn change(p: &mut Project, color: Option<Color>, circles: &str) -> Result<()> {
    let mut tracks = p.tracks.clone();
    let Some(track) = tracks.iter_mut().find(|track| track.id == SCENERY) else {
        return Ok(());
    };
    track.hidden |= circles == "none";
    if circles == "still" {
        for motion in track
            .items
            .iter_mut()
            .filter_map(|item| item.motion.as_mut())
        {
            motion.keys.truncate(1);
        }
    }
    let set = |path: &str, value| Op::Set {
        path: path.into(),
        value,
    };
    let mut ops = Vec::new();
    if let Some(color) = color {
        // As far to white as the circles of the other colors are brighter than what is behind them.
        const BRIGHTER: [f32; 3] = [0.1, 0.24, 0.45];
        for (item, by) in track.items.iter_mut().zip(BRIGHTER) {
            if let ItemBody::Shape(Shape {
                fill: Some(Fill::Gradient { from, to, .. }),
                ..
            }) = &mut item.body
            {
                (*from, *to) = (toward(color, 255, by), toward(color, 255, by * 0.5));
            }
        }
        let backdrop = Backdrop::Gradient {
            from: color,
            to: toward(color, 0, 0.35),
            angle: 90.0,
        };
        ops.push(set("/canvas/background", json!(color)));
        ops.push(set("/canvas/backdrop", json!(backdrop)));
    }
    ops.push(set("/tracks", json!(tracks)));
    ops::apply_all(p, &ops)?;
    Ok(())
}

/// `color` that part of the way to black, 0, or white, 255.
fn toward(color: Color, end: u8, by: f32) -> Color {
    let mix = |c: u8| (f32::from(c) + (f32::from(end) - f32::from(c)) * by).round() as u8;
    Color::rgb(mix(color.r), mix(color.g), mix(color.b))
}

/// Lets the background go on until `total`, moving with the sentences that begin at `starts`, in
/// the colors it has. One that stands still goes on standing still.
pub(crate) fn follow(p: &mut Project, starts: &[f64], total: f64) -> Result<()> {
    let aspect = p.canvas.width as f32 / p.canvas.height as f32;
    let mut tracks = p.tracks.clone();
    let Some(track) = tracks.iter_mut().find(|track| track.id == SCENERY) else {
        return Ok(());
    };
    let at = |item: &Item| item.motion.as_ref()?.keys.first().cloned();
    let begins: Vec<Option<Key>> = track.items.iter().map(at).collect();
    // The arrangement it begins with is the one that is nearest to where the discs are.
    let off = |first: &usize| {
        let layers = begins.iter().enumerate().take(MOVES.len());
        let far = layers.filter_map(|(layer, is)| {
            let is = is.as_ref()?;
            let would = keys(&[], total, layer, *first, aspect).swap_remove(0);
            Some((is.x - would.x).abs() + (is.y - would.y).abs())
        });
        far.sum::<f32>()
    };
    let first = (0..PLACES.len() * 2)
        .min_by(|a, b| off(a).total_cmp(&off(b)))
        .unwrap_or(0);
    for (layer, item) in track.items.iter_mut().enumerate().take(MOVES.len()) {
        item.duration = total - item.start;
        let moves = |motion: &&mut Motion| motion.keys.len() > 1;
        if let Some(motion) = item.motion.as_mut().filter(moves) {
            motion.keys = keys(starts, total, layer, first, aspect);
        }
    }
    let path = "/tracks".into();
    let value = json!(tracks);
    ops::apply(p, &Op::Set { path, value })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{Canvas, VideoKind};

    fn made(text: &str, canvas: Canvas) -> Project {
        let mut p = Project::new("Script", VideoKind::Explainer, canvas);
        let words: Vec<&str> = text.split_whitespace().collect();
        lay(&mut p, &words, &[0.0, 3.0, 4.0, 9.0, 19.5], 20.0).unwrap();
        p.validate().unwrap();
        p
    }

    fn luma(c: Color) -> f32 {
        let part = |v: u8| (f32::from(v) / 255.0).powf(2.2);
        0.2126 * part(c.r) + 0.7152 * part(c.g) + 0.0722 * part(c.b)
    }

    #[test]
    fn the_background_moves_from_the_first_to_the_last_second_and_makes_nothing_longer() {
        for canvas in [Canvas::vertical(), Canvas::landscape()] {
            let p = made("Keys, wallet, phone.", canvas);
            assert_eq!(p.duration(), 0.0, "only what is said has a length");
            for item in &p.track(SCENERY).unwrap().items {
                let keys = &item.motion.as_ref().unwrap().keys;
                assert_eq!((keys[0].t, keys[keys.len() - 1].t), (0.0, 20.0));
                for pair in keys.windows(2) {
                    assert!(pair[1].t > pair[0].t, "{keys:?}");
                    let far = (pair[1].x - pair[0].x).abs() + (pair[1].y - pair[0].y).abs();
                    assert!(far > 0.001, "it stands still from {}", pair[0].t);
                }
                let near = item.id.ends_with('3');
                let low = keys.iter().map(|key| key.y + key.scale / 2.0);
                assert!(
                    !near || low.fold(-1.0, f32::max) < -0.09,
                    "behind the words"
                );
            }
        }
    }

    #[test]
    fn colors_suit_the_subject_and_white_words_can_be_read_on_them() {
        let back = |text| made(text, Canvas::vertical()).canvas.backdrop;
        assert_ne!(back("Save money in the bank."), back("Coffee and bread."));
        assert_ne!(
            made("Money in the bank.", Canvas::vertical()).tracks,
            made("Cash for the market.", Canvas::vertical()).tracks,
            "the same colors, another arrangement"
        );
        for (topic, colors) in PALETTES {
            // The near disc stays away from the words.
            for color in colors[..3].iter().flat_map(|(a, b)| [*a, *b]) {
                let contrast = 1.05 / (luma(rgb(color)) + 0.05);
                assert!(contrast >= 3.0, "{topic:?} {color:06X}: {contrast:.1}");
            }
            // The far disc is most of the picture. Darker than this, a check takes it for a hole.
            for color in [colors[1].0, colors[1].1].map(rgb) {
                let light = 0.2126 * f32::from(color.r)
                    + 0.7152 * f32::from(color.g)
                    + 0.0722 * f32::from(color.b);
                assert!(light > 25.5, "{topic:?}: {light}");
            }
        }
    }
}
