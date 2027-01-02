//! A second look at the letters a reader left out. Windows skips short words that stand alone, such
//! as "MJ V." under a profile picture, and now and then a link. Cut out, enlarged and written three
//! times in a row it does read them.

use anyhow::Result;

use super::read::{self, Word};
use crate::project::Rect;

/// Neighbouring pixels that differ by more than this are the edge of a letter.
const EDGE: u8 = 40;
/// Pixels between two letters, or two words, of one piece.
const APART: usize = 12;
/// The height letters get, the height of a row of the sheet, and the sheet.
const TALL: f32 = 32.0;
const ROW: usize = 64;
const SHEET: (usize, usize) = (1920, 1088);
const COPIES: usize = 3;
/// White pixels between two copies.
const SPACE: usize = 16;

/// A part of the picture, in pixels: left, top, and the first ones right of and below it.
type Piece = (usize, usize, usize, usize);

/// The lines of text in a grey picture, also those that Windows skips at first. Vision skips none,
/// and a second look at every photo would take it as long as the first.
pub(super) fn lines(grey: &[u8], size: (usize, usize)) -> Result<Vec<Vec<Word>>> {
    let mut lines = read::lines(grey, size)?;
    if cfg!(windows) {
        skipped(grey, size, &mut lines)?;
    }
    Ok(lines)
}

/// Adds what nobody read yet.
fn skipped(grey: &[u8], size: (usize, usize), lines: &mut Vec<Vec<Word>>) -> Result<()> {
    let pieces = missed(grey, size, lines);
    if pieces.is_empty() {
        return Ok(());
    }
    let (sheet, height, places) = sheet(grey, size, &pieces);
    let said = read::lines(&sheet[..SHEET.0 * height], (SHEET.0, height))?;
    lines.extend(
        places
            .iter()
            .filter_map(|place| place.words(&said, height, size)),
    );
    Ok(())
}

/// Where there are edges as of letters and nobody read anything, the most likely text first.
fn missed(grey: &[u8], (w, h): (usize, usize), lines: &[Vec<Word>]) -> Vec<Piece> {
    let mut edge = vec![false; w * h];
    for y in 1..h {
        for x in 1..w {
            let at = y * w + x;
            edge[at] =
                grey[at].abs_diff(grey[at - 1]) > EDGE || grey[at].abs_diff(grey[at - w]) > EDGE;
        }
    }
    for (_, place) in lines.iter().flatten() {
        let side = |from: f32, len: f32, full: usize| {
            let at = |v: f32| (v * full as f32).clamp(0.0, full as f32) as usize;
            at(from).saturating_sub(3)..(at(from + len) + 4).min(full)
        };
        for y in side(place.y, place.h, h) {
            edge[y * w..][side(place.x, place.w, w)].fill(false);
        }
    }
    // Runs of edges in a row, joined with those they touch in the three rows above.
    let mut pieces: Vec<(Piece, usize)> = Vec::new();
    let mut open: Vec<(Piece, usize)> = Vec::new();
    for y in 1..h {
        let (on, ended): (Vec<_>, Vec<_>) = open.into_iter().partition(|(p, _)| p.3 + 2 >= y);
        pieces.extend(ended);
        open = on;
        let mut x = 0;
        while let Some(from) = edge[y * w + x..(y + 1) * w].iter().position(|e| *e) {
            let from = x + from;
            let (mut to, mut count) = (from + 1, 1);
            while let Some(more) =
                (edge[y * w + to..(y + 1) * w].iter().take(APART)).position(|e| *e)
            {
                to += more + 1;
                count += 1;
            }
            let mut run = ((from, y, to, y + 1), count);
            open.retain(|(p, n)| {
                let touch = p.0 < run.0.2 + APART / 2 && run.0.0 < p.2 + APART / 2;
                if touch {
                    let r = run.0;
                    run = (
                        (r.0.min(p.0), r.1.min(p.1), r.2.max(p.2), r.3.max(p.3)),
                        run.1 + n,
                    );
                }
                !touch
            });
            open.push(run);
            x = to;
        }
    }
    pieces.extend(open);
    let text = |((left, top, right, bottom), count): &(Piece, usize)| {
        let (wide, high) = (right - left, bottom - top);
        *count >= 12 && (6..=60).contains(&high) && wide >= 8 && wide * 5 > high * 4
    };
    let mut pieces: Vec<Piece> = pieces.iter().filter(|p| text(p)).map(|p| p.0).collect();
    // A photo has more of them than the sheet has room for: as high as the other text comes first.
    let mut heights: Vec<f32> = lines
        .iter()
        .flatten()
        .map(|(_, p)| p.h * h as f32)
        .collect();
    heights.sort_by(f32::total_cmp);
    let usual = heights.get(heights.len() / 2).copied().unwrap_or(14.0);
    pieces.sort_by_key(|p| ((p.3 - p.1) as f32 - usual).abs() as usize);
    pieces
}

/// Where a piece is on the sheet.
struct Place {
    piece: Piece,
    /// Its first copy, and how wide each one is.
    at: (usize, usize),
    wide: usize,
    copies: usize,
    scale: f32,
}

/// The pieces as large dark letters on white, how high the sheet got, and where each one is.
fn sheet(grey: &[u8], (w, h): (usize, usize), pieces: &[Piece]) -> (Vec<u8>, usize, Vec<Place>) {
    let mut sheet = vec![255; SHEET.0 * SHEET.1];
    let (mut x, mut y) = (0, 0);
    let mut places = Vec::new();
    for &piece in pieces {
        // A little around it, for the dot of an i.
        let (left, top) = (piece.0.saturating_sub(4), piece.1.saturating_sub(4));
        let (right, bottom) = ((piece.2 + 4).min(w), (piece.3 + 4).min(h));
        let (wide, high) = ((right - left) as f32, (bottom - top) as f32);
        let scale = (TALL / (piece.3 - piece.1) as f32).min((ROW - 8) as f32 / high);
        // What is long is no word alone, and is read once.
        let copies = match (wide * scale) as usize * COPIES + SPACE * COPIES < SHEET.0 {
            true => COPIES,
            false => 1,
        };
        let scale = scale.min((SHEET.0 - 2 * SPACE) as f32 / wide);
        let (out_w, out_h) = ((wide * scale) as usize, (high * scale) as usize);
        let need = (out_w + SPACE) * copies;
        if x + need > SHEET.0 {
            (x, y) = (0, y + ROW);
        }
        if y + ROW > SHEET.1 {
            // ponytail: the rest of a picture with more than some 70 pieces is not looked at again.
            break;
        }
        let pixel = |x: usize, y: usize| f32::from(grey[y * w + x]);
        let corner = [
            (left, top),
            (right - 1, top),
            (left, bottom - 1),
            (right - 1, bottom - 1),
        ];
        let mut ground = corner.map(|(x, y)| pixel(x, y));
        ground.sort_by(f32::total_cmp);
        let ground = (ground[1] + ground[2]) / 2.0;
        let most = (top..bottom)
            .flat_map(|y| (left..right).map(move |x| (x, y)))
            .map(|(x, y)| (pixel(x, y) - ground).abs())
            .fold(1.0, f32::max);
        for j in 0..out_h {
            let v = (j as f32 / scale).min(high - 1.0);
            let (y0, fy) = (top + v as usize, v.fract());
            let y1 = (y0 + 1).min(bottom - 1);
            for i in 0..out_w {
                let u = (i as f32 / scale).min(wide - 1.0);
                let (x0, fx) = (left + u as usize, u.fract());
                let x1 = (x0 + 1).min(right - 1);
                let row = |y| pixel(x0, y) * (1.0 - fx) + pixel(x1, y) * fx;
                let value = row(y0) * (1.0 - fy) + row(y1) * fy;
                let ink = 255 - ((value - ground).abs() / most * 255.0) as u8;
                for copy in 0..copies {
                    sheet[(y + 4 + j) * SHEET.0 + x + copy * (out_w + SPACE) + i] = ink;
                }
            }
        }
        places.push(Place {
            piece: (left, top, right, bottom),
            at: (x, y),
            wide: out_w + SPACE,
            copies,
            scale,
        });
        x += need + 2 * SPACE;
    }
    (sheet, y.min(SHEET.1 - ROW) + ROW, places)
}

impl Place {
    /// What was read of it, where it is in the picture. A word alone counts when two copies of it
    /// say the same: what is no text says something else each time.
    fn words(&self, said: &[Vec<Word>], height: usize, size: (usize, usize)) -> Option<Vec<Word>> {
        let (w, h) = (SHEET.0 as f32, height as f32);
        let copy = |n: usize| -> Vec<Word> {
            let from = (self.at.0 + n * self.wide) as f32;
            let mut words: Vec<Word> = (said.iter().flatten())
                .filter(|(_, p)| {
                    let (x, y) = ((p.x + p.w / 2.0) * w, (p.y + p.h / 2.0) * h);
                    (from..from + self.wide as f32).contains(&x)
                        && (self.at.1 as f32..(self.at.1 + ROW) as f32).contains(&y)
                })
                .map(|(word, p)| {
                    let x = self.piece.0 as f32 + (p.x * w - from) / self.scale;
                    let y = self.piece.1 as f32 + (p.y * h - self.at.1 as f32 - 4.0) / self.scale;
                    let place = Rect {
                        x: x / size.0 as f32,
                        y: y / size.1 as f32,
                        w: p.w * w / self.scale / size.0 as f32,
                        h: p.h * h / self.scale / size.1 as f32,
                    };
                    (word.clone(), place)
                })
                .collect();
            words.sort_by(|a, b| a.1.x.total_cmp(&b.1.x));
            words
        };
        let copies: Vec<Vec<Word>> = (0..self.copies).map(copy).collect();
        let text = |words: &[Word]| {
            words
                .iter()
                .map(|(word, _)| word.clone())
                .collect::<String>()
        };
        let agree = |words: &&Vec<Word>| {
            let same = copies
                .iter()
                .filter(|other| text(other) == text(words))
                .count();
            !words.is_empty() && same * 2 > self.copies
        };
        copies.iter().find(agree).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page with two words of stripes and a large block, as a profile picture is one.
    fn page() -> Vec<u8> {
        let mut page = vec![230; 800 * 400];
        for (x0, y0, w, h) in [(100, 100, 40, 14), (300, 200, 120, 14), (20, 90, 60, 90)] {
            for y in y0..y0 + h {
                for x in (x0..x0 + w).filter(|x| x % 5 < 2) {
                    page[y * 800 + x] = 40;
                }
            }
        }
        page
    }

    #[test]
    fn letters_nobody_read_are_enlarged_and_found_again_where_they_are() {
        let place = |x: f32, y: f32, w: f32, h: f32| Rect {
            x: x / 800.0,
            y: y / 400.0,
            w: w / 800.0,
            h: h / 400.0,
        };
        let read = vec![vec![("known".to_owned(), place(300.0, 200.0, 120.0, 14.0))]];
        let page = page();
        let pieces = missed(&page, (800, 400), &read);
        assert_eq!(pieces.len(), 1, "{pieces:?}");
        let (_, height, places) = sheet(&page, (800, 400), &pieces);
        let at = &places[0];
        assert!(at.copies == COPIES && at.scale > 2.0);
        // Read on the sheet in two of three copies
        let word = |n: usize, text: &str| {
            let (w, h) = (SHEET.0 as f32, height as f32);
            let place = Rect {
                x: (at.at.0 + n * at.wide) as f32 / w + 4.0 * at.scale / w,
                y: (4.0 + 4.0 * at.scale) / h,
                w: 40.0 * at.scale / w,
                h: 14.0 * at.scale / h,
            };
            vec![(text.to_owned(), place)]
        };
        let said = |third: &str| [word(0, "MJ"), word(1, third), word(2, "MJ")];
        let words = at.words(&said("Mj"), height, (800, 400)).unwrap();
        let found = words[0].1;
        assert!(
            words[0].0 == "MJ" && (found.x * 800.0 - 100.0).abs() < 2.0,
            "{found:?}"
        );
        assert!((found.y * 400.0 - 100.0).abs() < 2.0 && (found.h * 400.0 - 14.0).abs() < 1.0);
        // What says something else each time is a picture.
        let other = [word(0, "a"), word(1, "b"), word(2, "c")];
        assert!(at.words(&other, height, (800, 400)).is_none());
    }
}
