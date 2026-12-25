//! Where the lines of a caption page end and how large its letters can be, so that a video has one
//! caption size: words wrap between phrases, use the room there is, and only a word that is wider
//! than the picture makes its page smaller.

use super::{Graphics, raster, timing};
use crate::captions::{caption_text, leans, stops};
use crate::project::{Canvas, CaptionMode, CaptionStyle, Rect, Word};

/// Most lines a page of captions gets.
pub(crate) const MAX_ROWS: usize = 3;
/// The room around letters for their shadow, and in a box, as a share of their size.
pub(super) const MARGIN: f32 = 0.38;
/// Letters keep to the safe area up to the first size. From the second on they are large on purpose
/// and may use nearly the whole width.
const REACH: [f32; 2] = [0.045, 0.055];
/// What stays free at both sides then.
pub(super) const EDGE: f32 = 0.05;
/// A word joined by hyphens gets this much smaller before it breaks at one.
const JOINED: f32 = 0.75;

/// A word as a line sees it. Widths are in sizes of its letters.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Piece {
    pub width: f32,
    /// The widest part that never breaks. Chinese and Japanese break anywhere.
    whole: f32,
    /// The same when it may break at its hyphens.
    part: f32,
    letters: usize,
    stops: bool,
    leans: usize,
}

/// How wide a line may be.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Room {
    pub width: f32,
    pub space: f32,
    letters: usize,
}

/// How a page is set.
pub(super) struct Setting {
    /// The first word of every line but the first.
    pub starts: Vec<usize>,
    /// What is left of the asked size.
    pub scale: f32,
    /// The room its lines have, in canvas pixels, for a word that breaks by itself.
    pub width: f32,
}

fn plated(style: &CaptionStyle) -> bool {
    style.boxed || style.mode == CaptionMode::Subtitle
}

/// Room at both sides of the letters that counts as theirs: the outline, or the box.
fn sides(style: &CaptionStyle) -> f32 {
    let stroke = match style.mode {
        CaptionMode::Reveal => 0.0,
        _ => style.stroke.clamp(0.0, 0.5),
    };
    2.0 * if plated(style) {
        MARGIN + stroke
    } else {
        stroke
    }
}

fn pop(style: &CaptionStyle) -> f32 {
    if style.mode == CaptionMode::WordPop {
        timing::pop_peak()
    } else {
        1.0
    }
}

/// The width letters with their outline may fill at `size`, as a share of the canvas.
fn reach(style: &CaptionStyle, safe: Rect, size: f32) -> f32 {
    let whole = if plated(style) {
        safe.w / 1.08
    } else {
        let t = ((size - REACH[0]) / (REACH[1] - REACH[0])).clamp(0.0, 1.0);
        safe.w + (1.0 - 2.0 * EDGE - safe.w).max(0.0) * t
    };
    whole / pop(style)
}

/// The width of a line of letters of `size`, in sizes, with their sides, in captions like `style`.
fn line_width(style: &CaptionStyle, canvas: &Canvas, size: f32) -> f32 {
    let reach = reach(style, super::safe_area(canvas), super::asked_size(style));
    reach * canvas.width as f32 / (size * canvas.height as f32)
}

/// The largest size up to the one of `style` at which letters `width` wide have room, or nearly:
/// they would be drawn at `alike` of the size at the least.
pub(crate) fn largest(style: &CaptionStyle, canvas: &Canvas, width: f32, alike: f32) -> f32 {
    let mut look = style.clone();
    let needs = alike * (width + sides(style));
    while look.size > 0.01 && line_width(&look, canvas, super::asked_size(&look)) < needs {
        look.size -= 0.001;
    }
    look.size
}

/// The room a line has at the size `style` asks for.
pub(crate) fn room(style: &CaptionStyle, canvas: &Canvas, space: f32) -> Room {
    Room {
        width: line_width(style, canvas, super::asked_size(style)) - sides(style),
        space,
        letters: usize::from(style.max_chars).max(1),
    }
}

fn width(words: &[Piece], room: &Room) -> f32 {
    words.iter().map(|w| w.width).sum::<f32>() + room.space * words.len().saturating_sub(1) as f32
}

fn fits(words: &[Piece], room: &Room) -> bool {
    let letters: usize = words.iter().map(|w| w.letters + 1).sum();
    words.len() == 1
        || letters <= room.letters.saturating_add(1) && width(words, room) <= room.width
}

/// The first word of every line but the first, when each line takes as many as it holds.
fn fill(words: &[Piece], room: &Room) -> Vec<usize> {
    let mut starts = Vec::new();
    let mut from = 0;
    for i in 1..words.len() {
        if !fits(&words[from..=i], room) {
            starts.push(i);
            from = i;
        }
    }
    starts
}

fn lines<'a>(words: &'a [Piece], starts: &'a [usize]) -> impl Iterator<Item = &'a [Piece]> {
    let from = std::iter::once(0).chain(starts.iter().copied());
    let to = starts.iter().copied().chain([words.len()]);
    from.zip(to).map(|(a, b)| &words[a..b])
}

/// Words that stand alone though two fit side by side, or a short one left over at the end.
fn ragged(words: &[Piece], starts: &[usize], room: &Room) -> bool {
    let room = Room {
        letters: usize::MAX,
        ..*room
    };
    let all: Vec<&[Piece]> = lines(words, starts).collect();
    let mut from = 0;
    all.windows(2).enumerate().any(|(i, pair)| {
        let (a, b) = (pair[0], pair[1]);
        let joined = &words[from..from + a.len() + b.len()];
        from += a.len();
        let alone = a.len() == 1 && b.len() == 1 && fits(joined, &room);
        let left_over = i + 2 == all.len()
            && a.len() > 1
            && b.len() == 1
            && width(b, &room) < 0.5 * width(a, &room)
            && fits(&joined[a.len() - 1..], &room);
        alone || left_over
    })
}

/// `rows` lines about as wide as each other that end between phrases.
fn even(words: &[Piece], room: &Room, rows: usize) -> Vec<usize> {
    let n = words.len();
    let ideal = width(words, room) / rows as f32;
    // The cost of setting the first words on so many lines, and where the last of them begins.
    let mut best = vec![vec![(f32::INFINITY, 0); n + 1]; rows + 1];
    best[0][0].0 = 0.0;
    for row in 1..=rows {
        for to in row..=n {
            for from in row - 1..to {
                let line = &words[from..to];
                if best[row - 1][from].0.is_infinite() || !fits(line, room) {
                    continue;
                }
                let off = (width(line, room) - ideal) / room.width;
                let last = line[line.len() - 1];
                let phrase = match to < n {
                    true if last.stops => -0.03,
                    true => 0.03 * last.leans as f32,
                    false => 0.0,
                };
                let cost = best[row - 1][from].0 + off * off + phrase;
                if cost < best[row][to].0 {
                    best[row][to] = (cost, from);
                }
            }
        }
    }
    let mut starts = Vec::new();
    let mut to = n;
    for row in (1..=rows).rev() {
        to = best[row][to].1;
        starts.push(to);
    }
    starts.pop();
    starts.reverse();
    starts
}

/// Sets a page of captions in letters of `size`, a fraction of the canvas height, or smaller ones
/// where a word needs that. `tight`: on as few lines as it can.
pub(super) fn set(
    (words, space): (&[Piece], f32),
    style: &CaptionStyle,
    canvas: &Canvas,
    (size, tight): (f32, bool),
) -> Setting {
    let full = line_width(style, canvas, size);
    let sides = sides(style);
    let widest = words
        .iter()
        .map(|w| match JOINED * (w.whole + sides) <= full {
            true => w.whole,
            false => w.part,
        })
        .fold(0.0, f32::max);
    let scale = (full / (widest + sides)).min(1.0);
    let room = Room {
        width: full / scale - sides,
        space,
        letters: match tight {
            true => usize::MAX,
            false => usize::from(style.max_chars).max(1),
        },
    };
    // The lines captions always had, as long as nothing is wrong with them.
    let old = {
        let line = super::safe_area(canvas).w * canvas.width as f32 / 1.08 / pop(style);
        let sides = if plated(style) {
            sides
        } else {
            sides + 2.0 * MARGIN
        };
        Room {
            width: line / (size * canvas.height as f32) - sides,
            ..room
        }
    };
    let by_letters = Room {
        width: f32::INFINITY,
        ..room
    };
    let by_width = Room {
        letters: usize::MAX,
        ..old
    };
    let mut starts = Vec::new();
    let mut from = 0;
    for line in lines(words, &fill(words, &by_letters)) {
        starts.extend(fill(line, &by_width).iter().map(|i| from + i));
        from += line.len();
        starts.push(from);
    }
    starts.pop();
    let well =
        |starts: &[usize], room: &Room| starts.len() < MAX_ROWS && !ragged(words, starts, room);
    let rows = fill(words, &room).len() + 1;
    let taller = starts.len() + 1 == MAX_ROWS && rows < MAX_ROWS;
    if tight || taller || words.iter().any(|w| w.width > old.width) || !well(&starts, &old) {
        starts = even(words, &room, rows);
        if !well(&starts, &room) {
            let room = Room {
                letters: usize::MAX,
                ..room
            };
            let rows = fill(words, &room).len() + 1;
            starts = even(words, &room, rows);
        }
    }
    Setting {
        starts,
        scale,
        width: room.width * scale * size * canvas.height as f32,
    }
}

/// Lines counted while words come in one after the other: as few as the width allows, and as many as
/// they are with the letters people want on a line.
#[derive(Clone, Copy, Default)]
pub(crate) struct Rows {
    pub fewest: usize,
    pub usual: usize,
    /// The width of the last line of each, and the letters on it.
    widths: [f32; 2],
    letters: usize,
}

impl Rows {
    pub fn add(&mut self, word: &Piece, room: &Room) {
        // Chinese or Japanese goes on over several lines.
        let own = if word.whole < word.width {
            (word.width / room.width.max(1.0)).ceil().max(1.0) as usize
        } else {
            1
        };
        let wider = self.widths.map(|width| width + room.space + word.width);
        if self.fewest > 0 && wider[0] <= room.width {
            self.widths[0] = wider[0];
        } else {
            self.fewest += own;
            self.widths[0] = word.width;
        }
        let letters = self.letters + 1 + word.letters;
        if self.usual > 0 && wider[1] <= room.width && letters <= room.letters {
            (self.widths[1], self.letters) = (wider[1], letters);
        } else {
            self.usual += own;
            (self.widths[1], self.letters) = (word.width, word.letters);
        }
    }
}

impl Piece {
    /// The widest part of it that has to fit on a line.
    pub fn needs(&self) -> f32 {
        self.whole
    }
}

impl Graphics {
    /// The words of captions as lines see them, and the width of a space.
    pub(crate) fn pieces<'a>(
        &mut self,
        words: impl Iterator<Item = (&'a str, bool)>,
        style: &CaptionStyle,
    ) -> (Vec<Piece>, f32) {
        let reveal = style.mode == CaptionMode::Reveal;
        let (font, weight) = self.caption_font(style);
        let (said, words): (Vec<&str>, Vec<(String, bool)>) = words
            .map(|(text, accent)| {
                (
                    text,
                    (caption_text(text, style.uppercase), reveal && accent),
                )
            })
            .unzip();
        let probes = ["n n", "nn"].map(|probe| (probe.to_owned(), false));
        let key = |(text, italic): &(String, bool)| {
            use std::hash::{DefaultHasher, Hash, Hasher};
            let mut hash = DefaultHasher::new();
            (&font, weight, italic, text).hash(&mut hash);
            hash.finish()
        };
        let mut new: Vec<&(String, bool)> = (words.iter().chain(&probes))
            .filter(|word| !self.widths.contains_key(&key(word)))
            .collect();
        new.sort_unstable();
        new.dedup();
        for some in new.chunks(400) {
            let widths = raster::widths(&mut self.fonts, &font, weight, some);
            let some = some.iter().map(|word| key(word));
            self.widths.extend(some.zip(widths));
        }
        let of = |word: &(String, bool)| self.widths[&key(word)];
        let pieces = words
            .iter()
            .zip(said)
            .map(|(word, said)| {
                let (text, letters) = (&word.0, word.0.chars().count());
                let wide = |c: char| ('\u{2E80}'..='\u{D7FF}').contains(&c);
                // Every sign of theirs is a square, also in a font that does not have it.
                let anywhere = text.chars().any(wide);
                let width = if anywhere { letters as f32 } else { of(word) };
                let longest = (text.split_inclusive('-').map(|part| part.chars().count())).max();
                let part = width * longest.unwrap_or(letters) as f32 / letters.max(1) as f32;
                Piece {
                    width,
                    whole: if anywhere { 1.0 } else { width },
                    part: if anywhere { 1.0 } else { part },
                    letters,
                    stops: stops(said),
                    leans: leans(said),
                }
            })
            .collect();
        (pieces, of(&probes[0]) - of(&probes[1]))
    }

    /// Sets the words of a page: where its lines begin and how large they are.
    pub(super) fn set_words(
        &mut self,
        words: &[Word],
        style: &CaptionStyle,
        canvas: &Canvas,
        fit: (f32, bool),
    ) -> Setting {
        let texts = words.iter().map(|w| (w.text.as_str(), super::accented(w)));
        let (pieces, space) = self.pieces(texts, style);
        set((&pieces, space), style, canvas, fit)
    }

    /// Keeps web addresses, dates and words with a hyphen on one line of a text that is `room` wide,
    /// in sizes of its letters, unless they are much too long for one.
    pub(super) fn keep_whole(
        &mut self,
        spans: &mut [raster::Span],
        (font, weight, tracking): (&str, u16, f32),
        room: f32,
    ) {
        const MARKS: [char; 5] = ['-', '/', '?', '&', '|'];
        for span in spans {
            let long = |word: &&str| word.trim_end_matches(MARKS).contains(MARKS);
            let words: Vec<(String, bool)> = (span.text.split_whitespace().filter(long))
                .map(|word| (word.to_owned(), false))
                .collect();
            if words.is_empty() {
                continue;
            }
            let all: Vec<&(String, bool)> = words.iter().collect();
            let widths = raster::widths(&mut self.fonts, font, weight, &all);
            for ((word, _), width) in words.iter().zip(widths) {
                let width = (width + tracking * word.chars().count() as f32) * span.scale;
                let address = word.contains(['/', '&', '|']);
                if width * if address { 0.5 } else { JOINED } <= room {
                    // A word joiner takes no room and no line ends beside it.
                    let whole = MARKS.iter().fold(word.clone(), |word, mark| {
                        word.replace(*mark, &format!("{mark}\u{2060}"))
                    });
                    span.text = span.text.replace(word.as_str(), &whole);
                }
            }
        }
    }

    /// The family and weight captions are drawn with.
    pub(super) fn caption_font(&self, style: &CaptionStyle) -> (String, u16) {
        let reveal = style.mode == CaptionMode::Reveal;
        let font = match reveal && style.font == "Montserrat" {
            true => "Inter",
            false => &style.font,
        };
        (self.family(font).to_owned(), if reveal { 600 } else { 800 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The lines of a page in the usual look on a phone at `size`, and what is left of the size.
    fn page(text: &str, size: f32) -> (Vec<String>, f32) {
        let style = CaptionStyle {
            size,
            ..CaptionStyle::default()
        };
        let words: Vec<&str> = text.split(' ').collect();
        let mut graphics = Graphics::bundled();
        let (pieces, space) = graphics.pieces(words.iter().map(|w| (*w, false)), &style);
        let set = set((&pieces, space), &style, &Canvas::vertical(), (size, false));
        let from = std::iter::once(0).chain(set.starts.iter().copied());
        let to = set.starts.iter().copied().chain([words.len()]);
        let lines = from.zip(to).map(|(a, b)| words[a..b].join(" "));
        (lines.collect(), set.scale)
    }

    #[test]
    fn lines_use_the_room_and_no_word_is_left_over() {
        for (text, size, lines) in [
            // What a page has always looked like stays as it is.
            ("plasma bubbles and", 0.045, &["plasma", "bubbles and"][..]),
            ("the best outcome for", 0.045, &["the best", "outcome for"]),
            // These were five, three and three lines with one word on most of them.
            (
                "first put one bowl by",
                0.08,
                &["first", "put one", "bowl by"],
            ),
            ("hope to get out", 0.05, &["hope to", "get out"]),
            (
                "comprehensive understanding of",
                0.045,
                &["comprehensive", "understanding", "of"],
            ),
            // Tagalog joins words with hyphens.
            (
                "huwag i-check araw-araw",
                0.06,
                &["huwag", "i-check", "araw-araw"],
            ),
        ] {
            assert_eq!(page(text, size).0, lines, "{text} at {size}");
        }
    }

    #[test]
    fn only_a_word_wider_than_the_picture_makes_a_page_smaller() {
        assert_eq!(page("the thermosphere and", 0.045).1, 1.0);
        assert!(page("unprecedented mag-ipon", 0.05).1 > 0.95);
        let (lines, scale) = page("nakakapagpabagabag na", 0.06);
        assert_eq!(lines, ["nakakapagpabagabag", "na"]);
        assert!((0.5..0.95).contains(&scale), "{scale}");
        // A long name of several words may break at a hyphen, and a sentence in Japanese anywhere.
        assert_eq!(page("今日は新しい動画の作り方を紹介します", 0.08).1, 1.0);
    }

    #[test]
    fn letters_asked_for_larger_are_larger_also_in_a_long_word() {
        let drawn = |size: f32| size * page("comprehensive understanding of", size).1;
        for (small, large) in [(0.045, 0.056), (0.048, 0.06)] {
            let (a, b) = (drawn(small), drawn(large));
            assert!(b > 1.1 * a, "{small} is drawn at {a}, {large} at {b}");
        }
    }
}
