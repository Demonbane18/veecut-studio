//! Herk Edit Kit's contrast rule without its box: sample the footage behind text, and give letters
//! that would be hard to read there an outline or dark ink.

use std::sync::LazyLock;

use image::RgbaImage;
use tiny_skia::{Pixmap, PixmapMut, Transform};

use super::raster::{CLEAR_OUTLINE, LIGHT_OUTLINE, OUTLINE, blurred};
use crate::project::{Color, Rect};

/// What unboxed letters wear on the picture that is behind them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) enum Dress {
    /// What their style says.
    #[default]
    Own,
    /// Dark ink with a light halo in place of white.
    Ink,
    /// An outline that separates them from anything.
    Outlined,
    /// Their own outline with a soft dark glow under it, on a white page.
    Glowing,
}

/// Contrast below which letters are hard to read.
const READABLE: f32 = 3.0;
/// The light of a page or a screen with small dark letters on it, on which white ones are hard to
/// find.
const PAPER: f32 = 0.72;
/// Of the 64 samples behind a text, as many may be too close to its letters.
const SPOTS: usize = 6;

/// The dress of letters in `fills` with an outline of `stroke` in front of `region`. `ink`: they are
/// white and may turn dark.
pub(super) fn dress(
    target: &PixmapMut<'_>,
    region: Rect,
    fills: &[Color],
    stroke: f32,
    ink: bool,
) -> Dress {
    let clear = |fill: &Color| fill.a == 0 || stands_out(*fill, OUTLINE);
    let behind = samples(target, region);
    if !ink && stroke >= CLEAR_OUTLINE && fills.iter().all(clear) {
        return match page(&behind) {
            true => Dress::Glowing,
            false => Dress::Own,
        };
    }
    let light = behind.iter().sum::<f32>() / behind.len() as f32;
    let lost = |fill: f32| {
        let hard = behind.iter().filter(|&&b| ratio(fill, b) < READABLE);
        hard.count()
    };
    // Dark letters on a light picture with something dark in it would be lost in part.
    if ink && ratio(1.0, light) < READABLE && lost(INK) <= SPOTS {
        return Dress::Ink;
    }
    let mut fills = fills.iter().filter(|fill| fill.a > 0).map(|&c| of(c));
    if fills.any(|fill| lost(fill) > SPOTS) {
        Dress::Outlined
    } else {
        Dress::Own
    }
}

/// Whether nearly all of it is as light as paper.
fn page(behind: &[f32]) -> bool {
    let white = behind.iter().filter(|&&light| light > PAPER).count();
    white * 4 >= behind.len() * 3
}

/// Darkens a bright picture softly behind `letters`, a layer over the whole picture with light ones that
/// glow.
pub(crate) fn shade_behind(target: &mut Pixmap, letters: &RgbaImage) {
    let (w, h) = letters.dimensions();
    let seen = |x: u32, y: u32| letters.get_pixel(x, y)[3] > 8;
    let rows = || (0..h).filter(|&y| (0..w).any(|x| seen(x, y)));
    let (Some(top), Some(bottom)) = (rows().next(), rows().next_back()) else {
        return;
    };
    let columns = || (0..w).filter(|&x| (top..=bottom).any(|y| seen(x, y)));
    let (Some(left), Some(right)) = (columns().next(), columns().next_back()) else {
        return;
    };
    let region = Rect {
        x: left as f32,
        y: top as f32,
        w: (right - left + 1) as f32,
        h: (bottom - top + 1) as f32,
    };
    let soft = (h as f32 * 0.006).max(1.0);
    let edge = (3.0 * soft).ceil() as u32;
    let size = (right - left + 1 + 2 * edge, bottom - top + 1 + 2 * edge);
    let behind = samples(&target.as_mut(), region);
    if behind.iter().filter(|&&light| light > 0.5).count() * 2 < behind.len() {
        return;
    }
    let Some(mut shade) = Pixmap::new(size.0, size.1) else {
        return;
    };
    let row = size.0 as usize;
    for y in top..=bottom {
        for x in left..=right {
            let alpha = u16::from(letters.get_pixel(x, y)[3]);
            let at = ((y - top + edge) as usize * row + (x - left + edge) as usize) * 4;
            shade.data_mut()[at + 3] = (alpha * 5 / 2).min(215) as u8;
        }
    }
    if let Some(shade) = blurred(&shade, soft) {
        let (x, y) = (left as i32 - edge as i32, top as i32 - edge as i32);
        let plain = tiny_skia::PixmapPaint::default();
        target.draw_pixmap(x, y, shade.as_ref(), &plain, Transform::identity(), None);
    }
}

/// The luminance of the dark ink.
const INK: f32 = 0.0056;

/// The outline that separates letters in `fills` from a picture: dark, or light for dark ones.
pub(super) fn outline(fills: impl Iterator<Item = Color> + Clone) -> Color {
    let weakest = |outline: Color| {
        let fills = fills.clone().filter(|fill| fill.a > 0);
        fills
            .map(|fill| ratio(of(fill), of(outline)))
            .fold(f32::INFINITY, f32::min)
    };
    if weakest(LIGHT_OUTLINE) > weakest(OUTLINE) {
        LIGHT_OUTLINE
    } else {
        OUTLINE
    }
}

fn of(color: Color) -> f32 {
    luminance(color.r, color.g, color.b)
}

fn luminance(r: u8, g: u8, b: u8) -> f32 {
    static LINEAR: LazyLock<[f32; 256]> = LazyLock::new(|| {
        std::array::from_fn(|index| {
            let c = index as f32 / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        })
    });
    0.2126 * LINEAR[usize::from(r)]
        + 0.7152 * LINEAR[usize::from(g)]
        + 0.0722 * LINEAR[usize::from(b)]
}

fn ratio(a: f32, b: f32) -> f32 {
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// Whether letters of `fill` are clear against an outline of `outline`.
fn stands_out(fill: Color, outline: Color) -> bool {
    ratio(of(fill), of(outline)) >= 4.5
}

fn samples(target: &PixmapMut<'_>, region: Rect) -> [f32; 64] {
    let (width, height) = (target.width() as usize, target.height() as usize);
    let pixels = target.as_ref();
    std::array::from_fn(|i| {
        let (col, row) = (i % 8, i / 8);
        let x = (region.x + (col as f32 + 0.5) * region.w / 8.0).clamp(0.0, (width - 1) as f32)
            as usize;
        let y = (region.y + (row as f32 + 0.5) * region.h / 8.0).clamp(0.0, (height - 1) as f32)
            as usize;
        let pixel = &pixels.data()[(y * width + x) * 4..][..4];
        luminance(pixel[0], pixel[1], pixel[2])
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graphics::raster::paint;

    /// A picture of 64 x 64 that is `right` from column `edge` on.
    fn picture(left: Color, right: Color, edge: f32) -> Pixmap {
        let mut picture = Pixmap::new(64, 64).unwrap();
        for (color, x, w) in [(left, 0.0, edge), (right, edge, 64.0 - edge)] {
            if let Some(rect) = tiny_skia::Rect::from_xywh(x, 0.0, w, 64.0) {
                picture.fill_rect(rect, &paint(color), Transform::identity(), None);
            }
        }
        picture
    }

    #[test]
    fn letters_dress_for_the_picture_behind_them() {
        let whole = Rect {
            x: 0.0,
            y: 0.0,
            w: 64.0,
            h: 64.0,
        };
        let (white, black) = (Color::WHITE, Color::BLACK);
        let worn = |mut picture: Pixmap, fill, stroke, ink| {
            dress(&picture.as_mut(), whole, &[fill], stroke, ink)
        };
        for (left, right, edge, fill, stroke, ink, wanted) in [
            // White on black and black on white need nothing.
            (black, black, 32.0, white, 0.0, true, Dress::Own),
            (white, white, 32.0, black, 0.0, false, Dress::Own),
            (white, white, 32.0, white, 0.0, true, Dress::Ink),
            (white, white, 32.0, white, 0.0, false, Dress::Outlined),
            (black, black, 32.0, black, 0.0, false, Dress::Outlined),
            // Dark trousers in a white room, where dark ink would be lost.
            (white, black, 48.0, white, 0.0, true, Dress::Outlined),
            (black, white, 48.0, white, 0.0, true, Dress::Outlined),
            // An outline of its own is enough, unless it is as dark as the letters.
            (white, black, 32.0, white, 0.09, false, Dress::Own),
            (white, white, 32.0, white, 0.09, false, Dress::Glowing),
            (black, black, 32.0, black, 0.09, false, Dress::Outlined),
        ] {
            let name = format!("{fill} on {left} and {right}, outline {stroke}, ink {ink}");
            let picture = picture(left, right, edge);
            assert_eq!(worn(picture, fill, stroke, ink), wanted, "{name}");
        }
        // Neon letters: the page gets darker behind them, and a dark room stays as it is.
        let mut letters = RgbaImage::new(64, 64);
        for (x, y) in (20..44).flat_map(|x| (28..36).map(move |y| (x, y))) {
            letters.put_pixel(x, y, image::Rgba([250, 180, 240, 255]));
        }
        for (color, darker) in [(white, true), (black, false)] {
            let mut room = picture(color, color, 32.0);
            let before = room.clone();
            shade_behind(&mut room, &letters);
            assert_eq!(room != before, darker);
            assert_eq!(room.pixel(2, 2), before.pixel(2, 2));
        }
        assert_eq!(outline([white, Color::YELLOW].into_iter()), OUTLINE);
        assert_eq!(outline([black].into_iter()), LIGHT_OUTLINE);
    }
}
