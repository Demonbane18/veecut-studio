//! A second look at the letters a reader left out. Windows skips short words that stand alone, such
//! as "MJ V." under a profile picture, and now and then a link. Cut out, enlarged and written some
//! times in a row it does read them.

use anyhow::Result;

use super::find::before_time;
use super::read::{self, Word};
use crate::project::Rect;

/// Neighbouring pixels that differ by more than this are the edge of a letter, also of a faint one.
const EDGE: u8 = 20;
/// What differs less from its background than this is read again, whatever was read of it.
const FAINT: u8 = 90;
/// Pixels between two letters, or two words, of one piece, and within a letter or a picture.
const APART: usize = 12;
const WITHIN: usize = 2;
/// How high the letters are made and how many times they are written. Of 240 short names in all sizes
/// Windows read 221 in the last way alone and 239 in one of the three.
const WAYS: [(f32, usize); 3] = [(18.0, 5), (24.0, 5), (32.0, 3)];
/// The height of a row of the sheet, its width, and the most it can be high.
const ROW: usize = 64;
const SHEET: (usize, usize) = (1920, 2560);
/// White pixels between two copies.
const SPACE: usize = 16;

/// A part of the picture, in pixels: left, top, and the first ones right of and below it.
type Piece = (usize, usize, usize, usize);

/// The lines of text in a grey picture, also those that Windows skips at first. Vision skips none,
/// and a second look at every photo would take it as long as the first: it only reads short words
/// in capitals again, in which every letter counts.
pub(super) fn lines(grey: &[u8], size: (usize, usize)) -> Result<Vec<Vec<Word>>> {
    let mut lines = read::lines(grey, size)?;
    if cfg!(windows) || lines.iter().any(|line| short(line)) {
        skipped(grey, size, &mut lines)?;
    }
    if cfg!(windows) {
        lines = together(lines, size);
    }
    Ok(lines)
}

/// Windows reads "Ana M. Lopez" as two lines now and then. What goes on no further away than the
/// next word is one.
fn together(mut lines: Vec<Vec<Word>>, (w, h): (usize, usize)) -> Vec<Vec<Word>> {
    let place = |line: &Vec<Word>| {
        let place = super::around(line);
        let (x, y) = (place.x * w as f32, place.y * h as f32);
        (x, y, x + place.w * w as f32, place.h * h as f32)
    };
    lines.retain(|line| !line.is_empty());
    lines.sort_by(|a, b| a[0].1.x.total_cmp(&b[0].1.x));
    let mut whole: Vec<Vec<Word>> = Vec::with_capacity(lines.len());
    for line in lines {
        let (x, y, _, high) = place(&line);
        let before = whole.iter_mut().find(|before| {
            let (_, top, end, other) = place(before);
            let middle = (top + other / 2.0) - (y + high / 2.0);
            let (small, large) = (high.min(other), high.max(other));
            middle.abs() < small * 0.35
                && large < small * 1.8
                && (-0.2 * small..0.8 * large).contains(&(x - end))
        });
        match before {
            Some(before) => before.extend(line),
            None => whole.push(line),
        }
    }
    whole
}

/// "RJU." or "T L" on a line of its own.
fn short(line: &[Word]) -> bool {
    let letters = || line.iter().flat_map(|(word, _)| word.chars());
    (1..=4).contains(&letters().filter(|c| c.is_alphabetic()).count())
        && !letters().any(|c| c.is_lowercase() || c.is_numeric())
}

/// Which words of a line are a short name in capitals, also before a time or a badge: "RJ V. Admin".
fn short_names(line: &[Word]) -> Vec<bool> {
    let letters = |(word, _): &Word| {
        let word = before_time(word);
        let other = word.contains(|c: char| c.is_lowercase() || c.is_numeric());
        (!other).then(|| word.chars().filter(|c| c.is_alphabetic()).count())
    };
    let mut found = vec![false; line.len()];
    let mut from = 0;
    while from < line.len() {
        let run = line[from..].iter().map_while(letters);
        let (words, count) = run.fold((0, 0), |(words, all), n| (words + 1, all + n));
        // "I" and "A" are words.
        let least = if words == line.len() { 1 } else { 2 };
        found[from..from + words].fill((least..=4).contains(&count));
        from += words + 1;
    }
    found
}

/// Adds what nobody read yet, in every way it is read.
fn skipped(grey: &[u8], size: (usize, usize), lines: &mut Vec<Vec<Word>>) -> Result<()> {
    let pieces = missed(grey, size, lines, !cfg!(windows));
    if pieces.is_empty() {
        return Ok(());
    }
    let (sheet, places) = sheet(grey, size, &pieces);
    let height = sheet.len() / SHEET.0;
    let said = read::lines(&sheet, (SHEET.0, height))?;
    let mut last: Vec<(Piece, String)> = Vec::new();
    for place in &places {
        if let Some(words) = place.words(&said, height, size) {
            let new = (place.piece, joined(&words));
            if !last.contains(&new) {
                last.push(new);
                lines.push(words);
            }
        }
    }
    Ok(())
}

fn joined(words: &[Word]) -> String {
    words.iter().map(|(word, _)| word.as_str()).collect()
}

/// Where there are edges as of letters and nobody read anything, the most likely text first. With
/// `only_short` only where a [`short`] word was read.
fn missed(
    grey: &[u8],
    (w, h): (usize, usize),
    lines: &[Vec<Word>],
    only_short: bool,
) -> Vec<Piece> {
    let mut edge = vec![false; w * h];
    for y in 1..h {
        for x in 1..w {
            let at = y * w + x;
            edge[at] =
                grey[at].abs_diff(grey[at - 1]) > EDGE || grey[at].abs_diff(grey[at - w]) > EDGE;
        }
    }
    let side = |from: f32, len: f32, full: usize| {
        let at = |v: f32| (v * full as f32).clamp(0.0, full as f32) as usize;
        at(from).saturating_sub(3)..(at(from + len) + 4).min(full)
    };
    let mut done: Vec<&Word> = Vec::new();
    for line in lines {
        if only_short {
            done.extend(line.iter().filter(|_| !short(line)));
        } else {
            let words = line.iter().zip(short_names(line));
            done.extend(words.filter(|(_, short)| !short).map(|(word, _)| word));
        }
    }
    if only_short {
        let all = std::mem::replace(&mut edge, vec![false; w * h]);
        for line in lines.iter().filter(|line| short(line)) {
            let place = super::around(line);
            // Some pixels more: a letter at its end may be what was missed.
            let more = place.h * 0.7;
            let xs = side(
                place.x - more * h as f32 / w as f32,
                place.w + 2.0 * more,
                w,
            );
            for y in side(place.y, place.h, h) {
                let row = y * w + xs.start..y * w + xs.end;
                edge[row.clone()].copy_from_slice(&all[row]);
            }
        }
    }
    for (_, place) in done {
        let (xs, ys) = (side(place.x, place.w, w), side(place.y, place.h, h));
        let (mut dark, mut light) = (u8::MAX, 0);
        for y in ys.clone() {
            for v in &grey[y * w..][xs.clone()] {
                (dark, light) = (dark.min(*v), light.max(*v));
            }
        }
        if light.saturating_sub(dark) >= FAINT {
            ys.for_each(|y| edge[y * w..][xs.clone()].fill(false));
        }
    }
    let mut heights: Vec<f32> = lines
        .iter()
        .flatten()
        .map(|(_, p)| p.h * h as f32)
        .collect();
    heights.sort_by(f32::total_cmp);
    let usual = heights.get(heights.len() / 2).copied().unwrap_or(14.0);
    // A profile picture is often closer to a name than two words are to each other.
    for ((left, top, right, bottom), _) in pieces(&edge, (w, h), WITHIN) {
        let (wide, high) = (right - left, bottom - top);
        let square = wide * 10 > high * 6 && wide * 10 < high * 16;
        if square && (16..=160).contains(&high) && high as f32 > 1.6 * usual {
            (top..bottom).for_each(|y| edge[y * w..][left..right].fill(false));
        }
    }
    without_borders(&mut edge, (w, h));
    let text = |((left, top, right, bottom), count): &(Piece, usize)| {
        let (wide, high) = (right - left, bottom - top);
        *count >= 12 && (6..=60).contains(&high) && wide >= 8 && wide * 5 > high * 4
    };
    let pieces = pieces(&edge, (w, h), APART);
    let mut pieces: Vec<Piece> = pieces.iter().filter(|p| text(p)).map(|p| p.0).collect();
    // A photo has more of them than the sheet has room for: as high as the other text comes first.
    pieces.sort_by_key(|p| ((p.3 - p.1) as f32 - usual).abs() as usize);
    pieces
}

/// Takes away the border of labels and badges: it is closer to the letters than two words are to
/// each other, and with it they would be drawn small and light on dark.
fn without_borders(edge: &mut [bool], (w, h): (usize, usize)) {
    let all = pieces(edge, (w, h), WITHIN);
    for ((left, top, right, bottom), _) in &all {
        let (left, top, right, bottom) = (*left, *top, *right, *bottom);
        let (wide, high) = (right - left, bottom - top);
        if !(12..=120).contains(&high) || wide * 2 < high * 3 {
            continue;
        }
        let inside =
            |p: &Piece| p.0 > left && p.1 > top && p.2 < right && p.3 < bottom && p.3 - p.1 > 4;
        if !all.iter().any(|(piece, _)| inside(piece)) {
            continue;
        }
        // All that hangs together with its left end
        let mut own = vec![false; wide * high];
        let first = (top..bottom).find(|y| edge[y * w + left]);
        let mut next: Vec<(usize, usize)> = first.map(|y| (left, y)).into_iter().collect();
        while let Some((x, y)) = next.pop() {
            for y in y.saturating_sub(WITHIN).max(top)..(y + WITHIN + 1).min(bottom) {
                for x in x.saturating_sub(WITHIN).max(left)..(x + WITHIN + 1).min(right) {
                    let seen = &mut own[(y - top) * wide + x - left];
                    if edge[y * w + x] && !*seen {
                        *seen = true;
                        next.push((x, y));
                    }
                }
            }
        }
        // Letters that touch each other have strokes in the middle, and a border has none.
        let middle = (high / 4..high - high / 4)
            .any(|y| own[y * wide..][high / 2..wide - high / 2].contains(&true));
        if !middle {
            for (at, _) in own.iter().enumerate().filter(|(_, own)| **own) {
                edge[(top + at / wide) * w + left + at % wide] = false;
            }
        }
    }
}

/// The edges that are up to `apart` pixels from each other in a row and touch in the rows above, as
/// one piece each, and how many edges that is.
fn pieces(edge: &[bool], (w, h): (usize, usize), apart: usize) -> Vec<(Piece, usize)> {
    /// One that can go on: its latest runs, as row, first and last column. What lies inside the
    /// border of a card does not touch the border.
    struct Open {
        piece: Piece,
        count: usize,
        runs: Vec<(usize, usize, usize)>,
    }
    let mut pieces = Vec::new();
    let mut open: Vec<Open> = Vec::new();
    for y in 1..h {
        open.retain_mut(|one| {
            one.runs.retain(|run| run.0 + 3 >= y);
            if one.runs.is_empty() {
                pieces.push((one.piece, one.count));
            }
            !one.runs.is_empty()
        });
        let mut x = 0;
        while let Some(from) = edge[y * w + x..(y + 1) * w].iter().position(|e| *e) {
            let from = x + from;
            let (mut to, mut count) = (from + 1, 1);
            while let Some(more) =
                (edge[y * w + to..(y + 1) * w].iter().take(apart)).position(|e| *e)
            {
                to += more + 1;
                count += 1;
            }
            let mut new = Open {
                piece: (from, y, to, y + 1),
                count,
                runs: vec![(y, from, to)],
            };
            let near = |run: &(usize, usize, usize)| {
                run.0 < y && run.1 < to + apart / 2 && from < run.2 + apart / 2
            };
            open.retain_mut(|one| {
                let touch = one.runs.iter().any(near);
                if touch {
                    let (a, b) = (new.piece, one.piece);
                    new.piece = (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3));
                    new.count += one.count;
                    new.runs.append(&mut one.runs);
                }
                !touch
            });
            open.push(new);
            x = to;
        }
    }
    pieces.extend(open.into_iter().map(|one| (one.piece, one.count)));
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

/// The pieces as large dark letters on white, each in all [`WAYS`], and where they are.
fn sheet(grey: &[u8], (w, h): (usize, usize), pieces: &[Piece]) -> (Vec<u8>, Vec<Place>) {
    let mut sheet = vec![255; SHEET.0 * ROW];
    let (mut x, mut y) = (0, 0);
    let mut places = Vec::new();
    for (&piece, way) in pieces
        .iter()
        .flat_map(|piece| (0..WAYS.len()).map(move |i| (piece, i)))
    {
        // A little around it, for the dot of an i.
        let (left, top) = (piece.0.saturating_sub(4), piece.1.saturating_sub(4));
        let (right, bottom) = ((piece.2 + 4).min(w), (piece.3 + 4).min(h));
        let (wide, high) = ((right - left) as f32, (bottom - top) as f32);
        let (tall, copies) = WAYS[way];
        let scale = (tall / (piece.3 - piece.1) as f32).min((ROW - 8) as f32 / high);
        let room = (SHEET.0 - SPACE) as f32;
        // What is long is no word alone, and is read without a second one beside it.
        let copies = if wide > 6.0 * high {
            1
        } else {
            copies.min((room / (wide * scale + SPACE as f32)) as usize)
        };
        let scale = scale.min((room - SPACE as f32) / wide);
        let (out_w, out_h) = ((wide * scale) as usize, (high * scale) as usize);
        let need = (out_w + SPACE) * copies;
        if x + need > SHEET.0 {
            (x, y) = (0, y + ROW);
            if y + ROW > SHEET.1 {
                // ponytail: in a picture with more than some 70 pieces the least likely are left out.
                break;
            }
            sheet.resize(SHEET.0 * (y + ROW), 255);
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
    (sheet, places)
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
                    // Vision draws its boxes larger than the letters, but none is out of the piece.
                    let (left, top, right, bottom) = self.piece;
                    let on = |at: f32, from: f32, low: usize, high: usize| {
                        (low as f32 + (at - from) / self.scale).clamp(low as f32, high as f32)
                    };
                    let up = self.at.1 as f32 + 4.0;
                    let (x0, x1) = (
                        on(p.x * w, from, left, right),
                        on((p.x + p.w) * w, from, left, right),
                    );
                    let (y0, y1) = (
                        on(p.y * h, up, top, bottom),
                        on((p.y + p.h) * h, up, top, bottom),
                    );
                    let place = Rect {
                        x: x0 / size.0 as f32,
                        y: y0 / size.1 as f32,
                        w: (x1 - x0) / size.0 as f32,
                        h: (y1 - y0) / size.1 as f32,
                    };
                    (word.clone(), place)
                })
                .collect();
            words.sort_by(|a, b| a.1.x.total_cmp(&b.1.x));
            words
        };
        let copies: Vec<Vec<Word>> = (0..self.copies).map(copy).collect();
        let agree = |words: &&Vec<Word>| {
            let same = copies
                .iter()
                .filter(|other| joined(other) == joined(words))
                .count();
            !words.is_empty() && (same > 1 || self.copies == 1)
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
        let pieces = missed(&page, (800, 400), &read, false);
        assert_eq!(pieces.len(), 1, "{pieces:?}");
        let (drawn, places) = sheet(&page, (800, 400), &pieces);
        let height = drawn.len() / SHEET.0;
        assert_eq!(places.len(), WAYS.len());
        let at = &places[2];
        assert!(at.copies == 3 && at.scale > 2.0);
        // Read on the sheet in two of three copies
        let word = |n: usize, text: &str| {
            let (w, h) = (SHEET.0 as f32, height as f32);
            let place = Rect {
                x: (at.at.0 + n * at.wide) as f32 / w + 4.0 * at.scale / w,
                y: (at.at.1 as f32 + 4.0 + 4.0 * at.scale) / h,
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
    #[test]
    fn a_name_on_a_label_is_cut_out_without_the_label() {
        // White letters on a blue label with round ends, six pixels from its border
        let mut page = vec![250u8; 800 * 400];
        for y in 0..24i32 {
            for x in 0..70i32 {
                let off = (12 - x).max(x - 57).max(0);
                if off * off + (y - 12).pow(2) < 150 {
                    page[((100 + y) * 800 + 200 + x) as usize] = 110;
                }
            }
        }
        for y in 106..118 {
            for x in (212..256).filter(|x| x % 6 < 2) {
                page[y * 800 + x] = 255;
            }
        }
        let pieces = missed(&page, (800, 400), &[], false);
        assert_eq!(pieces.len(), 1, "{pieces:?}");
        let (left, top, right, bottom) = pieces[0];
        assert!(left.abs_diff(216) < 4 && top.abs_diff(106) < 3);
        assert!(right.abs_diff(256) < 5 && bottom.abs_diff(118) < 3);
    }

    #[test]
    fn a_short_name_is_read_again_beside_other_words() {
        let line = |text: &str| -> Vec<Word> {
            let words = text.split(' ');
            words.map(|word| (word.to_owned(), Rect::FULL)).collect()
        };
        for (text, again) in [
            ("OB. Admin", vec![true, false]),
            ("DJ P..3h", vec![true, true]),
            (
                "Thanks to RJ V. for it",
                vec![false, false, true, true, false, false],
            ),
            ("I claim it", vec![false, false, false]),
            ("ALL CAPITALS HERE", vec![false, false, false]),
            ("V", vec![true]),
        ] {
            assert_eq!(short_names(&line(text)), again, "{text}");
        }
    }

    #[test]
    fn a_name_read_as_two_lines_is_one() {
        let word = |text: &str, x: f32, y: f32, w: f32| {
            let place = Rect {
                x: x / 1000.0,
                y: y / 1000.0,
                w: w / 1000.0,
                h: 0.012,
            };
            (text.to_owned(), place)
        };
        let lines = vec![
            vec![word("Lopez", 158.0, 101.0, 40.0)],
            vec![
                word("Ana", 100.0, 100.0, 30.0),
                word("M.", 136.0, 100.0, 16.0),
            ],
            // Behind a gap, and on the next row
            vec![word("Admin", 216.0, 100.0, 40.0)],
            vec![word("posted", 100.0, 118.0, 40.0)],
        ];
        let mut said: Vec<String> = (together(lines, (1000, 1000)).iter())
            .map(|line| joined(line))
            .collect();
        said.sort();
        assert_eq!(said, ["Admin", "AnaM.Lopez", "posted"]);
    }

    #[test]
    fn a_name_is_cut_out_without_the_picture_beside_it() {
        // Eight pixels from a round picture, as most sites have it, and a faint one.
        let mut page = vec![250u8; 800 * 400];
        for y in 0..36usize {
            for x in 0..36usize {
                if (x as i32 - 18).pow(2) + (y as i32 - 18).pow(2) < 320 {
                    page[(94 + y) * 800 + 56 + x] = 120 + (x + y) as u8;
                }
            }
        }
        for (top, ink) in [(100, 30), (300, 215)] {
            for y in top..top + 11 {
                for x in (100..130).filter(|x| x % 6 < 2) {
                    page[y * 800 + x] = ink;
                }
            }
        }
        // All of it on a card with a thin border
        for x in 20..700 {
            (page[80 * 800 + x], page[380 * 800 + x]) = (215, 215);
        }
        for y in 80..380 {
            (page[y * 800 + 20], page[y * 800 + 699]) = (215, 215);
        }
        let pieces = missed(&page, (800, 400), &[], false);
        let near = |top: usize| {
            pieces
                .iter()
                .any(|p| p.0.abs_diff(100) < 4 && p.1.abs_diff(top) < 4 && p.2.abs_diff(128) < 6)
        };
        assert!(near(100) && near(300), "{pieces:?}");
        // On a Mac only what was read as a short word in capitals
        let word = |text: &str| {
            let place = Rect {
                x: 0.125,
                y: 0.25,
                w: 0.035,
                h: 0.0275,
            };
            vec![vec![(text.to_owned(), place)]]
        };
        assert_eq!(missed(&page, (800, 400), &word("TL"), true).len(), 1);
        assert!(missed(&page, (800, 400), &word("Tell"), true).is_empty());
    }
}
