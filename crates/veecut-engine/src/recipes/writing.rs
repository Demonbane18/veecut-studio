//! Where a recorded screen is full of writing: slides, web pages, captions that are part of it.
//! Captions and titles over it keep to where nothing is written, or the screen makes room for them.

use std::path::Path;

use anyhow::Result;
use image::GrayImage;
use serde_json::json;

use super::{SOFT, edges};
use crate::graphics;
use crate::media;
use crate::ops::{self, Op};
use crate::project::{
    Asset, AssetKind, Backdrop, Canvas, CaptionMode, FaceSample, Item, Key, Motion, Project, Rect,
    VideoKind,
};
use crate::transcript::TranscriptWord;

/// How wide a picture is looked at. Letters change from dark to light all the time there, and most
/// other things do not.
const WIDE: u32 = 480;
/// The size of the parts it is looked at in, in its pixels.
const PART: (u32, u32) = (16, 6);
/// How large a screen is that leaves room for the captions under it.
const ROOM: f32 = 0.84;

/// A frame of a recording, in parts with writing and without.
struct Page {
    across: usize,
    down: usize,
    written: Vec<bool>,
    /// The share of it that has one color, as paper and windows have.
    plain: f32,
}

/// Which parts of a frame have at least `least` steps in brightness of more than `step`, row by row.
fn parts(frame: &GrayImage, step: i32, least: usize) -> Vec<bool> {
    let (across, down) = (frame.width() / PART.0, frame.height() / PART.1);
    let light = |x: u32, y: u32| i32::from(frame.get_pixel(x, y)[0]);
    let last = frame.width() - 1;
    let written = (0..down * across).map(|i| {
        let (x0, y0) = (i % across * PART.0, i / across * PART.1);
        let edge = |&(x, y): &(u32, u32)| x < last && (light(x + 1, y) - light(x, y)).abs() > step;
        let pixels = (y0..y0 + PART.1).flat_map(|y| (x0..x0 + PART.0).map(move |x| (x, y)));
        pixels.filter(edge).count() >= least
    });
    written.collect()
}

/// Whether the recording `source`, in which `words` are said, has captions in its picture already, as
/// recorders and other editors put there.
pub(super) fn has_captions(source: &Path, words: &[TranscriptWord]) -> Result<bool> {
    const LOOKS: usize = 24;
    /// Captions are others after this many seconds, or another word of them is bright.
    const LATER: f64 = 1.2;
    if words.len() < LOOKS {
        return Ok(false);
    }
    let info = media::probe(source)?;
    let times: Vec<f64> = (0..LOOKS)
        .map(|i| words[(2 * i + 1) * words.len() / (2 * LOOKS)].start)
        .collect();
    let looks = edges::by_fours(&times, |&t| {
        let look = |t| {
            Some(image::imageops::grayscale(
                &media::frame_of(source, &info, t, WIDE).ok()?,
            ))
        };
        Some((look(t)?, look(t + LATER)?))
    });
    let looks: Vec<_> = looks.into_iter().flatten().collect();
    Ok(looks.len() > LOOKS / 2 && captioned(&looks))
}

/// Whether pairs of frames, each a moment apart, have captions: in the lower half, at one height,
/// letters around the middle that change all the time. Those of a page stay, or are at its side.
/// Measured on 12 videos with captions, where the letters change in 0.46 of the pairs or more, and on
/// 22 without, where they do in 0.21 at most. Captions that move about the picture are not found.
fn captioned(looks: &[(GrayImage, GrayImage)]) -> bool {
    /// Letters of captions are bright on dark or the other way round. Clothes and hair are not.
    const SHARP: (i32, usize) = (90, 5);
    const THERE: f32 = 0.5;
    const CHANGING: f32 = 0.35;
    let Some((first, _)) = looks.first() else {
        return false;
    };
    let (wide, down) = (first.width(), (first.height() / PART.1) as usize);
    let across = (wide / PART.0) as usize;
    let (mut there, mut changing) = (vec![0.0; down], vec![0.0; down]);
    for (a, b) in looks {
        let (now, later) = (parts(a, SHARP.0, SHARP.1), parts(b, SHARP.0, SHARP.1));
        for y in down * 45 / 100..down {
            let row = y * across..(y + 1) * across;
            let (now, later) = (in_the_middle(&now[row.clone()]), in_the_middle(&later[row]));
            there[y] += (f32::from(now) + f32::from(later)) / 2.0;
            let pixels = || {
                (y as u32 * PART.1..(y as u32 + 1) * PART.1)
                    .flat_map(|y| (0..wide).map(move |x| (x, y)))
            };
            let other =
                |&(x, y): &(u32, u32)| a.get_pixel(x, y)[0].abs_diff(b.get_pixel(x, y)[0]) > 40;
            if now && later && pixels().filter(other).count() * 100 > pixels().count() {
                changing[y] += 1.0;
            }
        }
    }
    let all = looks.len() as f32;
    (there.iter().zip(&changing))
        .any(|(there, changing)| there / all >= THERE && changing / all >= CHANGING)
}

/// Whether a line in this row of parts has its middle where the picture has it. Gaps of two parts are
/// between its words.
fn in_the_middle(row: &[bool]) -> bool {
    let mut lines: Vec<(usize, usize)> = Vec::new();
    for x in (0..row.len()).filter(|&x| row[x]) {
        match lines.last_mut() {
            Some(line) if x - line.1 <= 3 => line.1 = x,
            _ => lines.push((x, x)),
        }
    }
    let line = |&(from, to): &(usize, usize)| {
        let long = to - from + 1;
        (from + to + 1).abs_diff(row.len()) <= 2 && long >= 3 && long * 10 <= row.len() * 9
    };
    lines.iter().any(line)
}

impl Page {
    fn read(frame: &GrayImage) -> Self {
        let (across, down) = (frame.width() / PART.0, frame.height() / PART.1);
        let written = parts(frame, 28, (PART.0 * PART.1) as usize / 10 + 1);
        let mut shades = [0usize; 256];
        for pixel in frame.pixels() {
            shades[usize::from(pixel[0])] += 1;
        }
        let most = shades
            .windows(5)
            .map(|near| near.iter().sum::<usize>())
            .max();
        let pixels = (frame.width() * frame.height()).max(1);
        Self {
            across: across as usize,
            down: down as usize,
            written,
            plain: most.unwrap_or(0) as f32 / pixels as f32,
        }
    }

    /// How much of a part of the picture has writing on it.
    fn share(&self, part: Rect) -> f32 {
        let of = |from: f32, len: f32, n: usize| {
            let at = |v: f32| ((v * n as f32).round() as usize).min(n);
            at(from)..at(from + len)
        };
        let (xs, ys) = (
            of(part.x, part.w, self.across),
            of(part.y, part.h, self.down),
        );
        let all = (xs.len() * ys.len()).max(1);
        let cells = ys.flat_map(|y| xs.clone().map(move |x| (x, y)));
        let written = cells.filter(|(x, y)| self.written[y * self.across + x]);
        written.count() as f32 / all as f32
    }

    /// The blocks of lines on it, from the top down, in fractions of the picture.
    fn blocks(&self) -> Vec<Rect> {
        let mut blocks: Vec<(usize, usize, usize, usize)> = Vec::new();
        for (y, row) in self.written.chunks(self.across.max(1)).enumerate() {
            let written = || (0..row.len()).filter(|&x| row[x]);
            let (Some(from), Some(to)) = (written().next(), written().next_back()) else {
                continue;
            };
            if written().count() < 2 {
                continue;
            }
            match blocks.last_mut() {
                // The next line, or the lower half of this one.
                Some(block) if y <= block.3 + 1 => {
                    *block = (block.0.min(from), block.1, block.2.max(to + 1), y + 1);
                }
                _ => blocks.push((from, y, to + 1, y + 1)),
            }
        }
        let (w, h) = (self.across as f32, self.down as f32);
        let blocks = blocks.into_iter().map(|(x0, y0, x1, y1)| Rect {
            x: x0 as f32 / w,
            y: y0 as f32 / h,
            w: (x1 - x0) as f32 / w,
            h: (y1 - y0) as f32 / h,
        });
        blocks.collect()
    }
}

/// The pages of the recording on the main track at these seconds, with the clip they are in.
fn pages<'p>(project: &'p Project, dir: &Path, times: &[f64]) -> Vec<(&'p Item, Page)> {
    let shown: Vec<(&Item, &Asset, f64)> = (times.iter())
        .filter_map(|&t| {
            let item = project.main().items.iter().find(|item| item.contains(t))?;
            let clip = item.clip()?;
            let asset = project.asset(&clip.asset)?;
            Some((item, asset, clip.src_in + (t - item.start) * clip.speed))
        })
        .collect();
    let read = |&(_, asset, at): &(&Item, &Asset, f64)| {
        let frame = media::frame_rgba(&project.asset_path(dir, asset), at, WIDE).ok()?;
        Some(Page::read(&image::imageops::grayscale(&frame)))
    };
    let read = edges::by_fours(&shown, read);
    (shown.into_iter().zip(read))
        .filter_map(|((item, _, _), page)| Some((item, page?)))
        .collect()
}

/// What is written on the screen of a tutorial between two seconds, as people see it.
pub(crate) fn between(project: &Project, dir: &Path, (from, to): (f64, f64)) -> Vec<Rect> {
    if project.kind != VideoKind::Tutorial {
        return Vec::new();
    }
    let times = [0.15, 0.85].map(|part| from + part * (to - from));
    let mut found = Vec::new();
    for (item, page) in pages(project, dir, &times) {
        let Some(clip) = item.clip() else { continue };
        // Where faces of a still picture would be: the same crop, zoom and size.
        let mut seen = project.clone();
        for asset in seen.assets.iter_mut().filter(|a| a.id == clip.asset) {
            asset.kind = AssetKind::Image;
        }
        let blocks = page.blocks().into_iter().map(|r| FaceSample {
            t: 0.0,
            x: r.x,
            y: r.y,
            w: r.w,
            h: r.h,
        });
        seen.faces = [(clip.asset.clone(), blocks.collect())].into();
        let part = (from.max(item.start), to.min(item.end()));
        found.extend(graphics::faces_between(&seen, part.0, part.1));
    }
    found
}

/// Finds the captions of a wide tutorial a place where nothing is written: at the bottom, at the
/// top, or under the screen, which gets a little smaller for them. Returns what it did.
pub(crate) fn make_room(project: &mut Project, dir: &Path) -> Result<Option<&'static str>> {
    /// Looks at the whole video.
    const LOOKS: usize = 16;
    /// The share of a line from which on somebody reads it, and of the looks that may have one.
    const LINE: f32 = 0.08;
    const FEW: f32 = 0.2;
    let captions = &project.captions;
    let wide = project.canvas.width > project.canvas.height;
    let plain =
        |item: &Item| item.clip().is_some_and(|clip| clip.frame.is_none()) && item.motion.is_none();
    if project.kind != VideoKind::Tutorial
        || !wide
        || captions.fixed
        || matches!(captions.mode, CaptionMode::Off | CaptionMode::Subtitle)
        || !project.main().items.iter().all(plain)
    {
        return Ok(None);
    }
    let end = project.picture_end();
    let times: Vec<f64> = (0..LOOKS)
        .map(|i| (i as f64 + 0.5) * end / LOOKS as f64)
        .collect();
    let pages = pages(project, dir, &times);
    let mut plain: Vec<f32> = pages.iter().map(|(_, page)| page.plain).collect();
    plain.sort_by(f32::total_cmp);
    // Somebody in front of a camera, and not a screen.
    if plain.get(plain.len() / 2).is_none_or(|plain| *plain < 0.33) {
        return Ok(None);
    }
    let crowded = |y: f32, h: f32| {
        let band = Rect {
            x: 0.12,
            y,
            w: 0.76,
            h,
        };
        let written = pages.iter().filter(|(_, page)| page.share(band) > LINE);
        written.count() as f32 > FEW * pages.len() as f32
    };
    if !crowded(0.81, 0.14) {
        return Ok(None);
    }
    if !crowded(0.05, 0.13) {
        project.captions.position = 0.11;
        return Ok(Some(
            "Put the captions at the top, where nothing is written",
        ));
    }
    let key = Key {
        scale: ROOM,
        y: -(1.0 - ROOM) / 2.0,
        ..Key::default()
    };
    let motion = Motion {
        keys: vec![key],
        ..Motion::default()
    };
    let mut changes: Vec<Op> = (project.main().items.iter())
        .map(|item| Op::Patch {
            item: item.id.clone(),
            patch: json!({ "motion": motion }),
        })
        .collect();
    if project.canvas.backdrop.is_none() {
        let canvas = Canvas {
            backdrop: Some(Backdrop::Blur { amount: SOFT }),
            ..project.canvas.clone()
        };
        changes.push(Op::Set {
            path: "/canvas".into(),
            value: json!(canvas),
        });
    }
    ops::apply_all(project, &changes)?;
    // One line at a time has room there.
    project.captions.position = 0.92;
    project.captions.max_words = 8;
    project.captions.max_chars = 60;
    Ok(Some(
        "Made the screen a little smaller, so that the captions are under it and not on its words",
    ))
}

/// Whether a clip was made smaller for the captions under it.
fn leaves_room(item: &Item) -> bool {
    let keys = item.motion.as_ref().map(|motion| motion.keys.as_slice());
    matches!(keys, Some([key]) if key.scale == ROOM && key.x == 0.0 && key.y < 0.0)
}

/// Whether the captions are in the room under a screen, where one line fits.
pub(crate) fn has_room(project: &Project) -> bool {
    let captions = &project.captions;
    captions.position > 0.9 && !captions.fixed && project.main().items.iter().any(leaves_room)
}

/// Takes that room away again, for a shape in which the captions go somewhere else.
pub(crate) fn fill_again(project: &mut Project) -> Result<()> {
    if has_room(project) {
        // As long as in a first cut without it.
        project.captions.max_words = 10;
        project.captions.max_chars = 42;
    }
    let items = project.main().items.iter().filter(|item| leaves_room(item));
    let changes: Vec<Op> = items
        .map(|item| Op::Patch {
            item: item.id.clone(),
            patch: json!({ "motion": null }),
        })
        .collect();
    ops::apply_all(project, &changes)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A white page with lines of small letters in these stretches of its height.
    fn page(lines: &[(f32, f32)]) -> Page {
        let frame = GrayImage::from_fn(480, 270, |x, y| {
            let at = y as f32 / 270.0;
            let line = lines.iter().any(|&(from, to)| (from..to).contains(&at));
            // Words, with a gap after every seven letters.
            let letter = x > 60 && x < 420 && x % 48 < 42 && x % 6 < 3;
            image::Luma([if line && y % 9 < 6 && letter { 20 } else { 250 }])
        });
        Page::read(&frame)
    }

    /// A dark window with a page on it, and a line of white letters as wide as `line` says, in the
    /// middle or at the side.
    fn window(line: u32, middle: bool) -> GrayImage {
        GrayImage::from_fn(480, 312, |x, y| {
            let from = if middle { 240 - line / 2 } else { 40 };
            let caption = (270..284).contains(&y) && (from..from + line).contains(&x);
            let page = (60..220).contains(&y) && y % 12 < 6 && (40..300).contains(&x);
            image::Luma([if (caption || page) && x % 6 < 3 {
                240
            } else {
                20
            }])
        })
    }

    #[test]
    fn captions_in_the_picture_are_told_from_a_page() {
        let pairs = |middle: bool, later: u32| -> Vec<_> {
            let wide = |i: u32| 120 + i % 5 * 40;
            (0..24)
                .map(|i| (window(wide(i), middle), window(wide(i + later), middle)))
                .collect()
        };
        assert!(captioned(&pairs(true, 1)));
        // A title that stays, and a list at the side that changes.
        assert!(!captioned(&pairs(true, 0)));
        assert!(!captioned(&pairs(false, 1)));
        // Somebody who is quiet half of the time still has captions; one title card does not.
        let mut some = pairs(true, 1);
        for pair in some.iter_mut().take(10) {
            *pair = (window(0, true), window(0, true));
        }
        assert!(captioned(&some));
        for pair in some.iter_mut().take(20) {
            *pair = (window(0, true), window(0, true));
        }
        assert!(!captioned(&some));
        assert!(!captioned(&[]));
    }

    #[test]
    fn writing_is_found_where_it_is() {
        let slide = page(&[(0.05, 0.15), (0.3, 0.7)]);
        assert!(slide.plain > 0.5);
        let band = |y: f32, h: f32| {
            slide.share(Rect {
                x: 0.12,
                y,
                w: 0.76,
                h,
            })
        };
        assert!(band(0.05, 0.1) > 0.3 && band(0.4, 0.2) > 0.3);
        assert_eq!((band(0.18, 0.1), band(0.8, 0.15)), (0.0, 0.0));
        let blocks = slide.blocks();
        assert_eq!(blocks.len(), 2, "{blocks:?}");
        assert!((blocks[1].y - 0.3).abs() < 0.03 && (blocks[1].h - 0.4).abs() < 0.05);
    }
}
