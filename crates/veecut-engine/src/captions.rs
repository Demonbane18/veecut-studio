//! Builds caption pages on the captions track from a transcript mapped through the timeline, and exports SRT/VTT.

use std::collections::HashSet;

use anyhow::Result;

use crate::analyze;
use crate::graphics::{self, FaceFit, MAX_ROWS, Piece, Room, Rows};
use crate::ops::{self, Op};
use crate::project::{Caption, CaptionMode, Item, ItemBody, Project, TrackKind, VideoKind, Word};
use crate::transcript::Transcript;
use crate::voices;

/// Prefer a page break after a pause longer than this.
const PAUSE: f64 = 0.4;
pub(crate) const MIN_PAGE: f64 = 0.6;
/// How long a page stays on screen after its last word.
pub(crate) const TAIL: f64 = 0.3;
/// The lines most pages have at the most.
pub(crate) const ROWS: usize = MAX_ROWS - 1;

pub(crate) fn word_lead(fps: f64) -> f64 {
    2.0 / fps.max(1.0)
}

/// How much a word belongs to the one after it, so that a page or a line had better not end there:
/// most of all "of the" and "sa mga", then "and" or "is". 0 when it does not.
pub(crate) fn leans(text: &str) -> usize {
    const STRONGLY: &[&str] = &[
        "a", "an", "the", "of", "my", "your", "our", "their", "his", "its", "very", "every", "ang",
        "ng", "sa", "mga", "si", "ni", "kay", "yung", "'yung", "isang", "bawat", "kada",
    ];
    const WORDS: &[&str] = &[
        "to", "in", "on", "at", "by", "for", "from", "with", "into", "than", "and", "or", "but",
        "nor", "if", "as", "that", "which", "who", "is", "are", "was", "were", "be", "been", "am",
        "can", "could", "will", "would", "should", "must", "may", "might", "i", "we", "they", "he",
        "she", "it", "you", "i'm", "you're", "we're", "it's", "no", "not", "don't", "ay", "o",
        "kung", "para", "pero", "kasi", "dahil", "nang", "hindi", "huwag", "wag", "'wag", "kapag",
        "pag",
    ];
    let text = text.trim_start_matches(['"', '“', '(', '¿', '¡']);
    if text.chars().count() > 6 {
        return 0;
    }
    let text = text.to_lowercase().replace('’', "'");
    match text.as_str() {
        text if STRONGLY.contains(&text) => 3,
        text if WORDS.contains(&text) => 1,
        _ => 0,
    }
}

/// Whether a phrase ends with this word.
pub(crate) fn stops(text: &str) -> bool {
    breaks_after(text)
}

/// A transcript word placed on the timeline.
struct Placed<'a> {
    text: &'a str,
    start: f64,
    end: f64,
    span: usize,
    source_word: usize,
    sentence: usize,
    single_sentence_word: bool,
    emphasis: bool,
}

fn initial(text: &str) -> bool {
    let Some(stem) = text.strip_suffix('.') else {
        return false;
    };
    stem.chars().count() == 1 && stem.starts_with(char::is_uppercase)
}

fn ends_sentence(text: &str) -> bool {
    !initial(text)
        && text
            .trim_end_matches(['"', '”', ')'])
            .ends_with(['.', '!', '?', '…'])
}

fn breaks_after(text: &str) -> bool {
    ends_sentence(text)
        || text
            .trim_end_matches(['"', '”', ')'])
            .ends_with([',', ';', ':'])
}

pub(crate) fn caption_text(text: &str, uppercase: bool) -> String {
    if uppercase {
        let trimmed = text.trim_end_matches([',', '.']);
        // Retain punctuation-only tokens and an ellipsis rather than creating empty words.
        (if trimmed.is_empty() || text.ends_with("...") {
            text
        } else {
            trimmed
        })
        .to_uppercase()
    } else {
        text.to_owned()
    }
}

/// A safe break before `i`, excluding a title-case name or a quantity and its unit.
fn phrase_break(words: &[Placed<'_>], i: usize) -> bool {
    let (left, right) = (&words[i - 1], &words[i]);
    if left.sentence != right.sentence || breaks_after(left.text) || right.start - left.end > PAUSE
    {
        return true;
    }
    let name = |s: &str| {
        s.starts_with(char::is_uppercase)
            && !matches!(
                s,
                "A" | "An"
                    | "And"
                    | "But"
                    | "Each"
                    | "He"
                    | "I"
                    | "In"
                    | "It"
                    | "Its"
                    | "On"
                    | "She"
                    | "The"
                    | "They"
                    | "This"
                    | "Those"
                    | "We"
                    | "You"
            )
    };
    let connector = |s| matches!(s, "of" | "de" | "van" | "von");
    let name_join = name(left.text) && name(right.text)
        || name(left.text)
            && connector(right.text)
            && words.get(i + 1).is_some_and(|next| name(next.text))
        || name(right.text) && connector(left.text) && i > 1 && name(words[i - 2].text);
    let numeric = |s: &str| {
        let s = s.trim_start_matches(['+', '-', '−', '$', '£', '€']);
        s.starts_with(|c: char| c.is_ascii_digit())
            && s.chars()
                .all(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | '/'))
    };
    let unit = right.text.trim_end_matches(|c: char| !c.is_alphanumeric());
    let one_of =
        |s: &str, choices: &[&str]| choices.iter().any(|choice| s.eq_ignore_ascii_case(choice));
    let digits = numeric(left.text);
    let number_word = || {
        one_of(
            left.text,
            &[
                "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
                "eleven", "twelve", "twenty", "thirty", "forty", "fifty", "hundred", "thousand",
                "million", "billion",
            ],
        )
    };
    let measured = || {
        right.text == "%"
            || one_of(
                unit,
                &[
                    "mm",
                    "cm",
                    "m",
                    "km",
                    "mg",
                    "g",
                    "kg",
                    "lb",
                    "lbs",
                    "oz",
                    "mi",
                    "ms",
                    "s",
                    "min",
                    "h",
                    "hz",
                    "khz",
                    "mph",
                    "kph",
                    "percent",
                    "degrees",
                    "tons",
                    "ton",
                    "tonnes",
                    "miles",
                    "inches",
                    "feet",
                    "foot",
                    "meters",
                    "metres",
                    "kilometers",
                    "kilometres",
                    "pounds",
                    "seconds",
                    "minutes",
                    "hours",
                    "days",
                    "years",
                    "dollars",
                    "euros",
                ],
            )
    };
    // Digits also bind a counted noun ("10 segments") and a name's number ("Apollo 11").
    !(name_join
        || name(left.text) && numeric(right.text)
        || digits
            && (measured()
                || unit.starts_with(char::is_lowercase)
                    && !matches!(
                        unit,
                        "and"
                            | "at"
                            | "by"
                            | "for"
                            | "from"
                            | "in"
                            | "is"
                            | "or"
                            | "the"
                            | "to"
                            | "was"
                            | "with"
                    ))
        || number_word() && measured())
}

/// How long people like a page of captions.
#[derive(Clone, Copy)]
struct Taste {
    words: usize,
    letters: usize,
    rows: usize,
    /// What it costs to read on over a comma or a pause.
    pause: usize,
    /// What another line costs.
    row: usize,
}

/// Pick phrase boundaries with lookahead: a greedy split strands the last word or forces
/// a fast page off screen. Length and cut preferences give way to complete readable phrases, and
/// those to [`MAX_ROWS`] lines of `pieces`. Without a `room`, a page shows one word at a time.
fn page_ends(
    words: &[Placed<'_>],
    (pieces, room): (&[Piece], Option<Room>),
    taste: Taste,
    end: f64,
    lead: f64,
) -> Vec<usize> {
    let on_screen = |start: f64| (start - lead).max(0.0);
    let n = words.len();
    // Never show the next take's words on the previous take's page. A normal
    // forward split can still carry a name or quantity across the cut.
    let restart = |i: usize| {
        let (a, b) = (&words[i - 1], &words[i]);
        a.span != b.span && b.source_word <= a.source_word && a.end <= b.start
    };
    let breakable: Vec<_> = (1..n)
        .map(|i| restart(i) || phrase_break(words, i))
        .chain([true])
        .collect();
    let preferred: Vec<_> = words
        .windows(2)
        .map(|pair| {
            let (a, b) = (&pair[0], &pair[1]);
            breaks_after(a.text) || a.span != b.span || b.start - a.end > PAUSE
        })
        .chain([true])
        .collect();
    // Lexicographic costs: too many lines, a phrase cut in two, short pages, orphans, missed
    // sentence boundaries, then style.
    let mut scores = vec![[0usize; 6]; n + 1];
    let mut next = vec![n; n];
    for i in (0..n).rev() {
        let mut best = [usize::MAX; 6];
        let (mut chars, mut sentences, mut missed) = (0, 0, 0);
        let mut rows = Rows::default();
        for j in i..n {
            if j > i {
                if restart(j) {
                    break;
                }
                sentences += usize::from(words[j - 1].sentence != words[j].sentence);
                missed += usize::from(preferred[j - 1]);
            }
            chars += words[j].text.chars().count() + usize::from(j > i);
            if let Some(room) = &room {
                rows.add(&pieces[j], room);
            }
            let over = rows.fewest.saturating_sub(MAX_ROWS);
            if over > 0 && j > i {
                break;
            }
            let count = j + 1 - i;
            let next_word = words.get(j + 1);
            let stored = next_word.map_or(end, |w| w.start) - words[i].start;
            let visible = next_word.map_or(end, |w| on_screen(w.start)) - on_screen(words[i].start);
            let alone = count == 1 && !words[i].single_sentence_word;
            // "First," may stand alone, but not the last word of a phrase.
            let opens = i == 0 || preferred[i - 1];
            // A long word fills a line by itself.
            let short = (room.as_ref()).is_none_or(|room| pieces[i].width < 0.6 * room.width);
            let cost = [
                over,
                usize::from(!breakable[j]),
                usize::from(stored.min(visible) + 1e-9 < MIN_PAGE),
                usize::from(alone && short && !(preferred[j] && opens)),
                sentences,
                1 + taste.pause * missed
                    + 3 * usize::from(alone)
                    + 3 * count.saturating_sub(taste.words)
                    + chars.saturating_sub(taste.letters)
                    + taste.row * rows.usual.saturating_sub(taste.rows)
                    + usize::from(!preferred[j]) * (2 + 3 * leans(words[j].text)),
            ];
            let score = std::array::from_fn(|k| cost[k] + scores[j + 1][k]);
            if score <= best {
                best = score;
                next[i] = j + 1;
            }
            if count >= taste.words.saturating_add(4) && cost[1..3] == [0, 0] {
                break;
            }
        }
        scores[i] = best;
    }
    next
}

/// Caption pages for every transcript word heard in the edit, grouped by the project's caption style.
///
/// A word is kept when its midpoint plays on the timeline. Prefer punctuation, pauses and
/// clip boundaries, without bisecting names or quantities or stranding words.
pub fn build(project: &Project, transcript: &Transcript) -> Vec<Item> {
    build_in(project, transcript, ROWS, project.picture_end())
}

/// The same with pages of mostly `rows` lines, for a video that is over at `end`.
pub(crate) fn build_in(
    project: &Project,
    transcript: &Transcript,
    rows: usize,
    end: f64,
) -> Vec<Item> {
    let spans = voices::of(project, &transcript.asset);
    if spans.is_empty() {
        return Vec::new();
    }
    let emphasis = analyze::emphasis(&transcript.words);
    // Compute punctuation boundaries once in source order, even when the edit
    // plays a sentence backwards in the clip list or uses part of it twice.
    let mut sentence = 0;
    let sentences: Vec<_> = transcript
        .words
        .iter()
        .map(|word| {
            let id = sentence;
            sentence += usize::from(ends_sentence(word.text.trim()));
            id
        })
        .collect();
    let mut placed = Vec::new();
    transcript.visit_words(&spans, |span, i, start, end| {
        let text = transcript.words[i].text.trim();
        if text.is_empty() {
            return;
        }
        let sentence = sentences[i];
        placed.push(Placed {
            text,
            start,
            end,
            span,
            source_word: i,
            sentence,
            single_sentence_word: (i == 0 || sentences[i - 1] != sentence)
                && sentences.get(i + 1) != Some(&sentence),
            emphasis: emphasis[i],
        });
    });
    placed.sort_by(|a, b| a.start.total_cmp(&b.start));
    if project.kind == VideoKind::MusicVideo {
        return lyrics(project, &sung(&placed), rows);
    }
    // Under a screen that was made smaller for them there is room for one line.
    let rows = match crate::recipes::writing::has_room(project) {
        true => 1,
        false => rows,
    };
    let taste = Taste {
        words: usize::from(project.captions.max_words).max(2),
        letters: usize::from(project.captions.max_chars).max(1) * 2,
        rows,
        pause: 4,
        // Fewer than usual only where there is no room for them.
        row: if rows < ROWS { 12 } else { 4 },
    };
    grouped(project, &placed, taste, end)
}

/// A sung line: its words with their times on the timeline, and until when it stands there.
pub(crate) struct Line {
    pub to: f64,
    pub words: Vec<Word>,
}

/// The lines of a song that was listened to. Whisper leaves no pauses between sung words, but a
/// singer holds the last word of a line and the next one mostly begins with a capital letter.
fn sung(placed: &[Placed<'_>]) -> Vec<Line> {
    /// Words a line has at the least when only a comma or a held word ends it.
    const LEAST: usize = 3;
    let letters = |text: &str| text.chars().filter(|c| c.is_alphanumeric()).count() as f64;
    let itself = |text: &str| matches!(text.split(['\'', '’']).next(), Some("I"));
    // Whether a line ends before word `i` for sure, or can.
    let ends: Vec<(bool, bool)> = (0..=placed.len())
        .map(|i| {
            let (Some(a), Some(b)) = (i.checked_sub(1).map(|a| &placed[a]), placed.get(i)) else {
                return (true, true);
            };
            let leaning = leans(a.text) > 0;
            let long = a.end - a.start;
            let held = !leaning && long > 0.5 && long > 1.6 * (0.16 + 0.055 * letters(a.text));
            let capital = |text: &str| text.starts_with(char::is_uppercase) && !itself(text);
            let opens = capital(b.text) && !leaning && (held || !capital(a.text));
            let stop = a.sentence != b.sentence || b.start - a.end > PAUSE;
            let soft = held || breaks_after(a.text) || itself(b.text) && !leaning;
            (stop || opens, soft)
        })
        .collect();
    let mut lines: Vec<Line> = Vec::new();
    let mut from = 0;
    for i in 1..=placed.len() {
        let more = ends[i..].iter().take_while(|end| !end.0).count();
        if !(ends[i].0 || ends[i].1 && i - from >= LEAST && more >= LEAST) {
            continue;
        }
        let mut words: Vec<Word> = (placed[from..i].iter())
            .map(|w| Word {
                text: w.text.to_owned(),
                start: w.start,
                end: w.end,
                emphasis: w.emphasis,
            })
            .collect();
        // Music before a line counts as its first word, which nobody sings yet.
        let first = &mut words[0];
        if first.end - first.start > 1.2 {
            first.start = first.end - (0.4 + 0.06 * letters(&first.text)).min(1.2);
        }
        let last = placed[i - 1].end.min(placed[i - 1].start + 3.0);
        lines.push(Line {
            to: last + 1.0,
            words,
        });
        from = i;
    }
    for i in 1..lines.len() {
        let next = lines[i].words[0].start;
        lines[i - 1].to = lines[i - 1].to.min(next);
    }
    lines
}

/// Pages for the lines of a song. A line stays on one page unless that would have more than
/// [`MAX_ROWS`] lines; then the pages follow each other inside its time.
pub(crate) fn lyrics(project: &Project, lines: &[Line], rows: usize) -> Vec<Item> {
    let end = match project.picture_end() {
        0.0 => f64::INFINITY,
        end => end,
    };
    let mut placed = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        for (k, word) in line.words.iter().enumerate() {
            let next = line.words.get(k + 1).map_or(line.to, |next| next.start);
            placed.push(Placed {
                text: &word.text,
                start: word.start,
                end: word.end.min(next),
                // Every line is a take of its own, and no page has words of two.
                span: i,
                source_word: k,
                sentence: i,
                single_sentence_word: line.words.len() == 1,
                emphasis: word.emphasis,
            });
        }
    }
    let taste = Taste {
        words: usize::MAX,
        letters: usize::MAX,
        rows: rows + 1,
        pause: 0,
        row: 12,
    };
    let mut pages = grouped(project, &placed, taste, end);
    let starts: Vec<f64> = pages.iter().skip(1).map(|page| page.start).collect();
    let from = |line: &Line| line.words.first().map_or(line.to, |word| word.start);
    for (i, page) in pages.iter_mut().enumerate() {
        // Each stays until the next, or until its line is over.
        let line = (lines.iter().rev()).find(|line| from(line) <= page.start + 1e-9);
        let to = line.map_or(page.end(), |line| line.to.min(end));
        let to = starts.get(i).map_or(to, |next| to.min(*next));
        page.duration = (to - page.start).max(f64::EPSILON);
    }
    pages
}

fn grouped(project: &Project, placed: &[Placed<'_>], taste: Taste, end: f64) -> Vec<Item> {
    let Some(last) = placed.last() else {
        return Vec::new();
    };
    // No page stands there once the picture is gone, however short its last word is.
    let timeline_end = if last.start < end { end } else { last.end };
    let style = &project.captions;
    let words = placed.iter().map(|w| (w.text, w.emphasis));
    let (pieces, space) = graphics::pieces(words, style);
    let room =
        (style.mode != CaptionMode::WordPop).then(|| graphics::room(style, &project.canvas, space));
    let lead = word_lead(project.canvas.fps);
    let next = page_ends(placed, (&pieces, room), taste, timeline_end, lead);
    let mut id = 0;
    let mut previous_end = 0.0_f64;
    let mut from = 0;
    std::iter::from_fn(|| {
        if from == placed.len() {
            return None;
        }
        let to = next[from];
        let page = &placed[from..to];
        from = to;
        let stop = placed.get(to).map_or(timeline_end, |w| w.start);
        let start = page[0].start.min(stop - MIN_PAGE).max(previous_end);
        let end = page
            .iter()
            .map(|w| w.end)
            .fold(start + MIN_PAGE, f64::max)
            .min(stop);
        previous_end = end;
        let words = page
            .iter()
            .map(|w| Word {
                text: w.text.to_string(),
                start: w.start - start,
                end: w.end - start,
                emphasis: w.emphasis,
            })
            .collect();
        id += 1;
        Some(Item::new(
            format!("cap-{id}"),
            start,
            (end - start).max(f64::EPSILON),
            ItemBody::Caption(Caption { words }),
        ))
    })
    .collect()
}

/// [`build`] for every recording in `transcripts`, as one caption track in timeline order.
pub fn build_all(project: &Project, transcripts: &[Transcript]) -> Vec<Item> {
    build_all_in(project, transcripts, ROWS)
}

fn build_all_in(project: &Project, transcripts: &[Transcript], rows: usize) -> Vec<Item> {
    if let [transcript] = transcripts {
        return build_in(project, transcript, rows, project.picture_end());
    }
    let mut pages: Vec<Item> = transcripts
        .iter()
        .flat_map(|transcript| build_in(project, transcript, rows, project.picture_end()))
        .collect();
    pages.sort_by(|a, b| a.start.total_cmp(&b.start));
    let starts: Vec<f64> = pages.iter().skip(1).map(|page| page.start).collect();
    for (i, page) in pages.iter_mut().enumerate() {
        page.id = format!("cap-{}", i + 1);
        // A short last word may run past its clip, into the next person's.
        if let Some(next) = starts.get(i) {
            page.duration = page.duration.min(next - page.start).max(f64::EPSILON);
        }
    }
    pages
}

/// Replaces the items on the first captions track with `build_all`, adding a captions track when
/// the project has none, and sets them all in one size (see [`settle`]). Returns the number of pages.
pub fn apply(project: &mut Project, transcripts: &[Transcript]) -> Result<usize> {
    let (size, items) = settle(project, |p, rows| Ok(build_all_in(p, transcripts, rows)))?;
    let count = items.len();
    let mut changes = replacement_ops(project, items)?;
    if size != project.captions.size {
        changes.push(Op::Set {
            path: "/captions/size".into(),
            value: serde_json::json!(size),
        });
    }
    ops::apply_all(project, &changes)?;
    Ok(count)
}

/// Nobody sees that a page is a little smaller than the one before it.
const ALIKE: f32 = 0.92;

/// How many of so many pages may be smaller than that: about one in twenty.
fn few(pages: usize) -> usize {
    (pages + 10) / 20
}

/// The largest size up to the one the captions ask for at which nearly every page is drawn in it,
/// and the pages for it. A long word would else make its own page smaller, and the captions jump
/// from size to size. So would a face that leaves little room, where pages of one line help first.
/// `pages` groups the words for the size of the project it is given, mostly in so many lines.
pub(crate) fn settle(
    project: &Project,
    pages: impl Fn(&Project, usize) -> Result<Vec<Item>>,
) -> Result<(f32, Vec<Item>)> {
    /// What is left at the least of the size that was asked for, for long words and beside a face.
    const LEAST: [f32; 2] = [0.6, 0.75];
    /// Judged by the first minutes, so that it is as quick on an hour of talk.
    const JUDGED: usize = 160;
    let asked = project.captions.size;
    let mut p = project.clone();
    let mut made = pages(&p, ROWS)?;
    if p.captions.mode == CaptionMode::Off {
        return Ok((asked, made));
    }
    loop {
        let (size, fits) = (p.captions.size, words_fit(&p, &made));
        if fits >= size || size <= asked * LEAST[0] {
            break;
        }
        p.captions.size = fits.max(asked * LEAST[0]);
        made = pages(&p, ROWS)?;
    }
    let texts = p.tracks.iter().flat_map(|track| &track.items);
    let texts = texts.filter(|item| matches!(item.body, ItemBody::Text(_)));
    let clear = p.captions.fixed || p.faces.is_empty() && texts.count() == 0;
    let Some(track) = p.track_of_kind(TrackKind::Captions).filter(|_| !clear) else {
        return Ok((p.captions.size, made));
    };
    // What people mind: pages in another size, small letters, and lines that come and go fast.
    let mut best: Option<(f32, f32, Vec<Item>)> = None;
    let least = p.captions.size.min(asked * LEAST[1]);
    while p.captions.size >= least {
        let size = p.captions.size;
        for rows in [ROWS, ROWS - 1] {
            let made = pages(&p, rows)?;
            let judged = made.len().clamp(1, JUDGED);
            p.tracks[track].items = made[..made.len().min(JUDGED)].to_vec();
            let drawn = graphics::placed_captions(&p);
            let small = drawn.iter().filter(|page| {
                page.face == FaceFit::Hidden
                    || page.size < ALIKE * graphics::asked_size(&p.captions)
            });
            let small = small.count();
            let fast = if rows < ROWS { 0.08 } else { 0.0 };
            let cost = small as f32 / judged as f32 + (1.0 - size / asked) + fast;
            if best.as_ref().is_none_or(|best| cost < best.0) {
                best = Some((cost, size, made));
            }
            if small <= few(judged) {
                let (_, size, made) = best.expect("one was just tried");
                return Ok((size, made));
            }
        }
        p.captions.size = (size * 0.93 * 1000.0).floor() / 1000.0;
    }
    let (_, size, made) = best.unwrap_or((0.0, p.captions.size, made));
    Ok((size, made))
}

/// The largest size up to the asked one at which the words of nearly every page have room.
fn words_fit(p: &Project, pages: &[Item]) -> f32 {
    let style = &p.captions;
    let mut widest: Vec<f32> = pages
        .iter()
        .filter_map(|page| match &page.body {
            ItemBody::Caption(caption) => Some(caption),
            _ => None,
        })
        .map(|caption| {
            let words = caption.words.iter().map(|w| (w.text.as_str(), w.emphasis));
            let (pieces, _) = graphics::pieces(words, style);
            pieces.iter().map(Piece::needs).fold(0.0, f32::max)
        })
        .collect();
    widest.sort_by(|a, b| b.total_cmp(a));
    let Some(&width) = widest.get(few(widest.len())) else {
        return style.size;
    };
    let size = graphics::largest(style, &p.canvas, width, ALIKE);
    if size < style.size {
        (size * 1000.0).floor() / 1000.0
    } else {
        size
    }
}

/// Install the pages returned by `build` as one batch, without touching other tracks.
/// Studio can show these pages for review before committing the replacement.
pub fn replacement_ops(project: &Project, mut items: Vec<Item>) -> Result<Vec<Op>> {
    let index = project
        .track_of_kind(TrackKind::Captions)
        .unwrap_or(project.tracks.len());
    let used: HashSet<_> = project
        .assets
        .iter()
        .map(|a| a.id.as_str())
        .chain(project.tracks.iter().enumerate().flat_map(|(i, t)| {
            std::iter::once(t.id.as_str()).chain(
                t.items
                    .iter()
                    .filter(move |_| i != index)
                    .map(|item| item.id.as_str()),
            )
        }))
        .collect();
    if items.iter().any(|item| used.contains(item.id.as_str())) {
        let mut number = 0;
        for item in &mut items {
            loop {
                number += 1;
                item.id = format!("cap-{number}");
                if !used.contains(item.id.as_str()) {
                    break;
                }
            }
        }
    }
    let replace = Op::Set {
        path: format!("/tracks/{index}/items"),
        value: serde_json::to_value(items)?,
    };
    Ok(if index == project.tracks.len() {
        vec![
            Op::AddTrack {
                kind: TrackKind::Captions,
                name: None,
            },
            replace,
        ]
    } else {
        vec![replace]
    })
}

/// Gives caption words other times, or takes them off. `change` gets the start and end of a word
/// on the timeline and returns `None` to leave it as it is, `Some(None)` to take it off, or its new
/// start and end. Words that move get a page of their own when others on their page stay.
pub(crate) fn rework(p: &mut Project, change: impl Fn(f64, f64) -> Option<Option<(f64, f64)>>) {
    let Some(track) = p.track_of_kind(TrackKind::Captions) else {
        return;
    };
    let mut pages = Vec::new();
    let mut changed = false;
    for page in std::mem::take(&mut p.tracks[track].items) {
        let words = match &page.body {
            ItemBody::Caption(caption) => caption.words.as_slice(),
            _ => &[],
        };
        let (mut stay, mut go) = (Vec::new(), Vec::new());
        let at = |word: &Word, start: f64, end: f64| Word {
            start,
            end,
            ..word.clone()
        };
        for word in words {
            let (start, end) = (page.start + word.start, page.start + word.end);
            match change(start, end) {
                None => stay.push(at(word, start, end)),
                Some(None) => {}
                Some(Some((start, end))) => go.push(at(word, start, end)),
            }
        }
        if stay.len() == words.len() {
            pages.push(page);
            continue;
        }
        changed = true;
        let id = page.id.clone();
        for (words, id) in [(stay, id.clone()), (go, id)] {
            let Some(start) = words.iter().map(|w| w.start).reduce(f64::min) else {
                continue;
            };
            let end = words.iter().map(|w| w.end).fold(start + 0.05, f64::max);
            let words = words.iter().map(|w| at(w, w.start - start, w.end - start));
            pages.push(Item {
                id,
                start,
                duration: end - start,
                body: ItemBody::Caption(Caption {
                    words: words.collect(),
                }),
                ..page.clone()
            });
        }
    }
    if changed {
        in_order(p, &mut pages);
    }
    p.tracks[track].items = pages;
}

/// Adds the captions of what is said in clip `item`, one of the recordings in `transcripts`. An
/// edit without captions stays without.
pub(crate) fn add_for(p: &mut Project, item: &str, transcripts: &[Transcript]) {
    let shown = p.track_of_kind(TrackKind::Captions);
    let Some(track) = shown.filter(|&track| !p.tracks[track].items.is_empty()) else {
        return;
    };
    let Some((of, item)) = p.find(item).map(|(ti, ii)| (ti, &p.tracks[ti].items[ii])) else {
        return;
    };
    let all = voices::all(p);
    let Some(voice) = (all.iter()).find(|v| v.track == of && v.start == item.start) else {
        return;
    };
    let Some(words) = transcripts.iter().find(|t| t.asset == voice.asset) else {
        return;
    };
    let mut alone = p.clone();
    let mut item = item.clone();
    item.duration = voice.end - voice.start;
    for track in &mut alone.tracks {
        track.items.clear();
    }
    alone.tracks[of].items.push(item);
    let mut pages = std::mem::take(&mut p.tracks[track].items);
    pages.extend(build(&alone, words));
    in_order(p, &mut pages);
    p.tracks[track].items = pages;
}

/// Sorts caption pages that are not on their track yet, ends each where the next one starts and
/// gives those with the id of another one their own.
fn in_order(p: &Project, pages: &mut [Item]) {
    pages.sort_by(|a, b| a.start.total_cmp(&b.start));
    let mut used = HashSet::new();
    let mut number = 0;
    for i in 0..pages.len() {
        if let Some(next) = pages.get(i + 1).map(|next| next.start) {
            let page = &mut pages[i];
            page.duration = page.duration.min(next - page.start).max(f64::EPSILON);
        }
        if used.insert(pages[i].id.clone()) {
            continue;
        }
        loop {
            number += 1;
            let id = format!("cap-{number}");
            if p.item(&id).is_none() && pages.iter().all(|page| page.id != id) {
                used.insert(id.clone());
                pages[i].id = id;
                break;
            }
        }
    }
}

// A ripple moves both edges of a page; subtracting the new start can change the last few
// bits of an otherwise identical relative word time.
const TIME_EPS: f64 = 1e-7;

/// The pages on the first captions track (none without one), in track order.
pub fn current(project: &Project) -> &[Item] {
    project
        .track_of_kind(TrackKind::Captions)
        .map_or(&[], |i| &project.tracks[i].items)
}

/// How a rebuilt page compares with the current page that starts at the same time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageChange {
    Same,
    Added,
    Removed,
    /// Starts with a current page and ends at another time.
    Retimed,
    /// Same start and end, other words: "Wording", "Word timing" or "Emphasis".
    Words(&'static str),
}

impl PageChange {
    pub fn label(self) -> &'static str {
        match self {
            Self::Same => "",
            Self::Added => "Added",
            Self::Removed => "Removed",
            Self::Retimed => "Retimed",
            Self::Words(reason) => reason,
        }
    }
}

/// A current page (an index into `current`) beside a rebuilt one (an index into the `build`
/// result). One side is missing for an added or removed page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageRow {
    pub current: Option<usize>,
    pub proposed: Option<usize>,
    pub change: PageChange,
}

fn word_change(a: &ItemBody, b: &ItemBody) -> PageChange {
    let (ItemBody::Caption(a), ItemBody::Caption(b)) = (a, b) else {
        return if a == b {
            PageChange::Same
        } else {
            PageChange::Words("Wording")
        };
    };
    if a.words.len() != b.words.len() {
        return PageChange::Words("Wording");
    }
    let mut change = PageChange::Same;
    for (left, right) in a.words.iter().zip(&b.words) {
        if left.text != right.text {
            return PageChange::Words("Wording");
        }
        if (left.start - right.start).abs() > TIME_EPS || (left.end - right.end).abs() > TIME_EPS {
            change = PageChange::Words("Word timing");
        } else if change == PageChange::Same && left.emphasis != right.emphasis {
            change = PageChange::Words("Emphasis");
        }
    }
    change
}

/// Lines up rebuilt `pages` (in timeline order) with the `current` ones by start time, not
/// position, so a replay inserted early does not make every later page look replaced. The
/// current pages may be in any order after manual moves.
pub fn compare(current: &[Item], pages: &[Item]) -> Vec<PageRow> {
    let mut order: Vec<_> = (0..current.len()).collect();
    order.sort_by(|&a, &b| current[a].start.total_cmp(&current[b].start));
    let mut left = order.into_iter().peekable();
    let mut rows = Vec::with_capacity(current.len().max(pages.len()));
    let removed = |i| PageRow {
        current: Some(i),
        proposed: None,
        change: PageChange::Removed,
    };
    for (i, page) in pages.iter().enumerate() {
        while let Some(j) = left.next_if(|&j| current[j].start < page.start - TIME_EPS) {
            rows.push(removed(j));
        }
        let old = left.next_if(|&j| current[j].start <= page.start + TIME_EPS);
        let change = match old {
            None => PageChange::Added,
            Some(j) if (current[j].end() - page.end()).abs() > TIME_EPS => PageChange::Retimed,
            Some(j) => word_change(&current[j].body, &page.body),
        };
        rows.push(PageRow {
            current: old,
            proposed: Some(i),
            change,
        });
    }
    rows.extend(left.map(removed));
    rows
}

/// Gives the rebuilt page of each `Words` row the current page's words, word timing and
/// emphasis, and returns how many pages kept their words. The rebuilt ID stays: a replay may
/// own the old one now.
pub fn keep_words(
    current: &[Item],
    pages: &mut [Item],
    rows: impl IntoIterator<Item = PageRow>,
) -> usize {
    let mut kept = 0;
    for row in rows {
        if let (Some(i), Some(j), PageChange::Words(_)) = (row.current, row.proposed, row.change) {
            pages[j].body.clone_from(&current[i].body);
            kept += 1;
        }
    }
    kept
}

/// Caption pages of the first captions track: (start, end, text).
fn cues(project: &Project) -> Vec<(f64, f64, String)> {
    let Some(ti) = project.track_of_kind(TrackKind::Captions) else {
        return Vec::new();
    };
    let mut cues: Vec<(f64, f64, String)> = project.tracks[ti]
        .items
        .iter()
        .filter_map(|item| match &item.body {
            ItemBody::Caption(c) if !c.words.is_empty() => Some((
                item.start,
                item.end(),
                c.words
                    .iter()
                    .map(|w| w.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" "),
            )),
            _ => None,
        })
        .collect();
    cues.sort_by(|a, b| a.0.total_cmp(&b.0));
    cues
}

fn stamp(t: f64, separator: char) -> String {
    let ms = (t.max(0.0) * 1000.0).round() as u64;
    format!(
        "{:02}:{:02}:{:02}{separator}{:03}",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

/// The caption pages as SubRip subtitles.
pub fn to_srt(project: &Project) -> String {
    cues(project)
        .into_iter()
        .enumerate()
        .map(|(i, (a, b, text))| {
            format!(
                "{}\n{} --> {}\n{text}\n\n",
                i + 1,
                stamp(a, ','),
                stamp(b, ',')
            )
        })
        .collect()
}

/// The caption pages as WebVTT subtitles.
pub fn to_vtt(project: &Project) -> String {
    let mut out = String::from("WEBVTT\n\n");
    for (a, b, text) in cues(project) {
        // WebVTT reads these as markup.
        let text = text.replace('&', "&amp;").replace('<', "&lt;");
        out += &format!("{} --> {}\n{text}\n\n", stamp(a, '.'), stamp(b, '.'));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::{Op, apply as apply_op};
    use crate::project::{Asset, AssetKind, AssetRole, Canvas, Clip, VideoKind};
    use crate::transcript::TranscriptWord;

    fn project_with(asset: &str) -> Project {
        let mut p = Project::new("t", VideoKind::TalkingHeadShort, Canvas::vertical());
        p.assets.push(Asset {
            id: asset.into(),
            path: "a.mp4".into(),
            kind: AssetKind::Video,
            role: AssetRole::Source,
            duration: 60.0,
            width: 1920,
            height: 1080,
            fps: 30.0,
            has_audio: true,
        });
        p
    }

    #[test]
    fn compare_lines_pages_up_by_time_and_names_what_changed() {
        let words = |text: &str, start: f64, emphasis: bool| {
            ItemBody::Caption(Caption {
                words: vec![Word {
                    text: text.into(),
                    start,
                    end: 0.4,
                    emphasis,
                }],
            })
        };
        let page = |at: f64, body: ItemBody| Item::new("cue", at, 1.0, body);
        let hello = || words("hello", 0.1, false);
        // Manual moves leave the current pages out of order; a replay adds pages in between.
        let current = [page(6.0, hello()), page(0.0, hello()), page(3.0, hello())];
        let rebuilt = [0.0, 2.0, 4.0, 6.0 + 1e-12].map(|at| page(at, hello()));
        let rows = compare(&current, &rebuilt);
        assert_eq!(
            rows.iter().map(|r| r.change).collect::<Vec<_>>(),
            [
                PageChange::Same,
                PageChange::Added,
                PageChange::Removed,
                PageChange::Added,
                PageChange::Same
            ]
        );
        assert_eq!((rows[4].current, rows[4].proposed), (Some(0), Some(3)));

        let first = &current[1..2];
        let change = |body: ItemBody| compare(first, &[page(0.0, body)])[0].change;
        // Ripple rounding is not an edit; a millisecond is.
        assert_eq!(
            change(words("hello", 0.1 + 3.6e-15, false)),
            PageChange::Same
        );
        assert_eq!(change(words("hello", 0.101, false)).label(), "Word timing");
        assert_eq!(change(words("hello", 0.1, true)).label(), "Emphasis");
        assert_eq!(change(words("Hello", 0.1, false)).label(), "Wording");
        let mut longer = first[0].clone();
        longer.duration += 0.1;
        assert_eq!(compare(first, &[longer])[0].change, PageChange::Retimed);

        let mut pages = [page(0.0, words("Hello", 0.1, false)), page(2.0, hello())];
        pages[0].id = "cap-9".into();
        let rows = compare(first, &pages);
        assert_eq!(keep_words(first, &mut pages, rows), 1);
        assert_eq!((pages[0].id.as_str(), &pages[0].body), ("cap-9", &hello()));
        let rows = compare(first, &pages);
        assert_eq!(keep_words(first, &mut pages, rows), 0);
    }

    fn transcript(words: &[(&str, f64, f64)]) -> Transcript {
        let words = words
            .iter()
            .map(|&(t, s, e)| TranscriptWord {
                text: t.into(),
                start: s,
                end: e,
                confidence: None,
            })
            .collect();
        Transcript {
            asset: "a".into(),
            provider: "test".into(),
            language: None,
            duration: 60.0,
            words,
        }
    }

    fn pages(items: &[Item]) -> Vec<String> {
        items
            .iter()
            .map(|i| match &i.body {
                ItemBody::Caption(c) => c
                    .words
                    .iter()
                    .map(|w| w.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" "),
                _ => String::new(),
            })
            .collect()
    }

    #[test]
    fn caption_pages_preserve_phrases_and_hold_for_at_least_six_tenths() {
        let mut p = project_with("a");
        apply_op(
            &mut p,
            &Op::AddClip {
                asset: "a".into(),
                track: None,
                start: None,
                index: None,
                src_in: 0.0,
                duration: Some(8.0),
                frame: None,
                volume: None,
                duck: None,
            },
        )
        .unwrap();
        let t = transcript(&[
            ("Head", 0.0, 0.3),
            ("to", 0.3, 0.55),
            ("Kennedy", 0.7, 0.85),
            ("Space", 0.85, 1.0),
            ("Center,", 1.0, 1.2),
            ("carrying", 1.4, 1.6),
            ("180", 1.6, 1.9),
            ("tons.", 1.9, 2.05),
            ("Go!", 2.3, 2.5),
            ("Not", 3.0, 3.1),
            ("today.", 3.1, 3.2),
        ]);
        let items = build(&p, &t);
        assert_eq!(
            pages(&items),
            [
                "Head to",
                "Kennedy Space Center,",
                "carrying 180 tons.",
                "Go!",
                "Not today.",
            ]
        );
        assert!(items.iter().all(|page| page.duration + 1e-9 >= 0.6));
        assert_eq!(caption_text("Center,", true), "CENTER");
        assert_eq!(caption_text("tons.", true), "TONS");
        assert_eq!(caption_text("Go!", true), "GO!");
        let tight = transcript(&[
            ("Stay", 0.0, 0.3),
            ("here.", 0.3, 0.58),
            ("Then", 0.6, 0.9),
            ("go.", 0.9, 1.19),
        ]);
        apply(&mut p, &[tight]).unwrap();
        let mut graphics = crate::graphics::Graphics::new();
        assert!(
            graphics
                .caption_placements(&p)
                .iter()
                .all(|page| page.end - page.start + 1e-9 >= MIN_PAGE)
        );
        assert_eq!(caption_text("Center,", false), "Center,");
        assert!(
            items
                .windows(2)
                .all(|pair| pair[0].end() <= pair[1].start + 1e-9)
        );
    }

    /// Words said one after the other, `each` seconds long.
    fn said(text: &str, each: f64) -> Transcript {
        let words: Vec<(&str, f64, f64)> = text
            .split_whitespace()
            .enumerate()
            .map(|(i, word)| (word, i as f64 * each, (i as f64 + 0.95) * each))
            .collect();
        transcript(&words)
    }

    fn talk(seconds: f64) -> Project {
        let mut p = project_with("a");
        let clip = crate::project::Clip::new("a", 0.0);
        let item = Item::new("clip-1", 0.0, seconds, ItemBody::Clip(clip));
        p.main_mut().items.push(item);
        p
    }

    /// The most lines on a page, which are 1.25 of their letters high.
    fn most_rows(p: &Project) -> f32 {
        let pages = crate::graphics::placed_captions(p);
        let rows = pages.iter().map(|page| {
            let around = 2.0 * (0.38 + p.captions.stroke);
            (page.bounds.h / page.size - around) / 1.25
        });
        rows.fold(0.0, f32::max)
    }

    #[test]
    fn captions_have_one_size_and_end_with_a_phrase() {
        let english = "The best outcome for the mission will be a comprehensive understanding of \
            the thermosphere and how it responds to geomagnetic storms, and this is an \
            unprecedented opportunity to look at the composition of the atmosphere, first of all \
            put one bowl by the door and spend two minutes putting things back.";
        let tagalog = "Alam mo ba na mag-ipon ang kailangan para makapagsimula ka, huwag mong \
            i-check araw-araw ang pinakamahalagang bagay sa buhay mo kasi hindi ito nakakatulong, \
            ilagay mo sa hiwalay na bank account para hindi mo magalaw ang pera.";
        for (text, size) in [
            (english, 0.045),
            (tagalog, 0.045),
            (english, 0.08),
            (tagalog, 0.08),
        ] {
            let mut p = talk(20.0);
            p.captions.size = size;
            apply(&mut p, &[said(text, 0.33)]).unwrap();
            let sizes: Vec<f32> = (crate::graphics::placed_captions(&p).iter())
                .map(|page| page.size)
                .collect();
            let largest = sizes.iter().copied().fold(0.0, f32::max);
            let small = sizes.iter().filter(|&&size| size < 0.9 * largest).count();
            assert!(
                small <= 1,
                "{small} of {} pages at {size}: {sizes:?}",
                sizes.len()
            );
            assert!(sizes.iter().all(|&s| s > 0.6 * largest), "{sizes:?}");
            assert!(most_rows(&p) < 3.1, "{} rows at {size}", most_rows(&p));
            let pages = pages(current(&p));
            let cut = |page: &&String| {
                let last = page.rsplit(' ').next().unwrap();
                ["of", "the", "sa", "ng", "ang", "a", "an"].contains(&last)
            };
            assert_eq!(pages.iter().find(cut), None, "{pages:?}");
        }
    }

    #[test]
    fn a_long_line_of_a_song_goes_on_on_another_page_in_its_time() {
        let mut p = talk(20.0);
        p.captions.size = 0.05;
        let long = "And if you care to hear the Swanee River played in ragtime";
        let line = |from: f64, to: f64, text: &str| {
            let step = (to - from) / text.split(' ').count() as f64;
            let words = text.split(' ').enumerate().map(|(i, text)| Word {
                text: text.into(),
                start: from + i as f64 * step,
                end: from + (i as f64 + 0.9) * step,
                emphasis: false,
            });
            let words = words.collect();
            Line { to, words }
        };
        let lines = [
            line(1.0, 3.0, "Come on along"),
            line(3.0, 8.0, long),
            line(9.0, 11.0, "Honey"),
        ];
        let (size, items) = settle(&p, |p, rows| Ok(lyrics(p, &lines, rows))).unwrap();
        p.captions.size = size;
        let shown = pages(&items);
        assert_eq!(
            (shown[0].as_str(), shown[items.len() - 1].as_str()),
            ("Come on along", "Honey")
        );
        assert!(shown.len() > 3, "{shown:?}");
        assert_eq!(shown[1..shown.len() - 1].join(" "), long);
        let (first, last) = (&items[1], &items[items.len() - 2]);
        assert!((first.start - 3.0).abs() < 1e-6 && (last.end() - 8.0).abs() < 1e-6);
        let track = p.track_of_kind(TrackKind::Captions).unwrap();
        p.tracks[track].items = items;
        assert!(most_rows(&p) < 3.1);
    }

    #[test]
    fn a_heard_song_breaks_where_the_singer_does() {
        // As whisper gives it: no pauses, and the music at the start counts as the first word.
        let mut at = 0.0;
        let words: Vec<(&str, f64, f64)> = [
            ("I", 3.1),
            ("do", 0.3),
            ("not", 0.3),
            ("have", 0.2),
            ("a", 0.4),
            ("mention", 0.5),
            ("on", 0.2),
            ("Wikipedia", 1.8),
            ("Therefore", 0.6),
            ("sometimes", 0.3),
            ("I", 0.3),
            ("ask", 0.4),
            ("myself", 0.4),
            ("and", 0.3),
            ("suffer", 0.4),
            ("so", 0.3),
            ("much", 0.3),
            ("more", 0.7),
            ("I", 0.2),
            ("don't", 0.3),
            ("even", 0.3),
            ("have", 0.3),
            ("one", 0.3),
            ("There", 0.3),
            ("are", 0.2),
            ("billions", 0.6),
        ]
        .into_iter()
        .map(|(text, lasts)| {
            at += lasts;
            (text, at - lasts, at)
        })
        .collect();
        let mut p = talk(20.0);
        p.kind = VideoKind::MusicVideo;
        p.captions.size = 0.03;
        apply(&mut p, &[transcript(&words)]).unwrap();
        let mut said = String::new();
        for page in pages(current(&p)) {
            said += &format!("{page} / ");
        }
        for line in [
            "on Wikipedia / Therefore",
            "so much more / I don't even have",
            "one / There are billions / ",
        ] {
            assert!(said.contains(line), "{line:?} in {said}");
        }
        let first = &current(&p)[0];
        assert!((2.5..3.0).contains(&first.start), "{}", first.start);
    }

    #[test]
    fn captions_follow_the_cuts() {
        let mut p = project_with("a");
        let add = Op::AddClip {
            asset: "a".into(),
            track: None,
            start: None,
            index: None,
            src_in: 0.0,
            duration: Some(20.0),
            frame: None,
            volume: None,
            duck: None,
        };
        apply_op(&mut p, &add).unwrap();
        apply_op(&mut p, &Op::CutRange { from: 2.9, to: 4.0 }).unwrap();
        let t = transcript(&[
            ("Hello", 1.0, 1.3),
            ("world.", 1.4, 1.8),
            ("This", 2.0, 2.2),
            ("is", 2.3, 2.4),
            ("cut", 3.0, 3.3),
            ("away", 3.4, 3.7),
            ("and", 5.0, 5.2),
            ("this", 5.3, 5.5),
            ("stays", 5.6, 6.0),
            ("here", 6.05, 6.3),
            ("too", 6.35, 6.6),
            ("later", 7.2, 7.5),
        ]);
        let items = build(&p, &t);
        assert_eq!(
            pages(&items),
            [
                "Hello world.",
                "This is",
                "and this stays",
                "here too later"
            ]
        );
        let third = &items[2];
        assert!(
            (third.start - 3.9).abs() < 1e-9,
            "source 5.0 lands at 3.9 after the 1.1 s cut"
        );
        let ItemBody::Caption(c) = &third.body else {
            panic!()
        };
        assert!((c.words[1].start - 0.3).abs() < 1e-9 && (third.duration - 1.0).abs() < 1e-9);

        apply_op(
            &mut p,
            &Op::AddText {
                text: "x".into(),
                start: 0.0,
                duration: 1.0,
                preset: Default::default(),
                position: None,
                style: None,
                anim_in: None,
                anim_out: None,
                track: None,
            },
        )
        .unwrap();
        assert_eq!(apply(&mut p, std::slice::from_ref(&t)).unwrap(), 4);
        assert_eq!(
            apply(&mut p, std::slice::from_ref(&t)).unwrap(),
            4,
            "applying again replaces the pages"
        );
        let caps = &p.tracks[p.track_of_kind(TrackKind::Captions).unwrap()].items;
        assert_eq!(caps.len(), 4);
        assert!(caps.iter().all(|i| i.id.starts_with("cap-")));
        p.validate().unwrap();
    }

    #[test]
    fn replayed_caption_words_match_search_even_at_different_speeds() {
        let mut p = project_with("a");
        for (id, start, src, speed, duration) in [
            ("late", 0.0, 8.0, 1.0, 2.0),
            ("first", 2.0, 2.0, 1.0, 2.0),
            ("fast", 4.0, 2.0, 2.0, 1.0),
            ("slow", 5.0, 2.0, 0.5, 4.0),
        ] {
            let mut clip = Clip::new("a", src);
            clip.speed = speed;
            p.main_mut()
                .items
                .push(Item::new(id, start, duration, ItemBody::Clip(clip)));
        }
        let t = transcript(&[
            ("cut", 0.0, 0.4),
            ("Go", 2.12545, 2.4),
            ("now.", 2.5, 3.38765),
            ("Later.", 8.1, 8.7),
        ]);
        let found = t.find_phrase(&p, "go now").unwrap();
        assert_eq!(found.len(), 3);
        assert_eq!(apply(&mut p, std::slice::from_ref(&t)).unwrap(), 4);
        let caps = &p.tracks[p.track_of_kind(TrackKind::Captions).unwrap()].items;
        assert_eq!(pages(caps), ["Later.", "Go now.", "Go now.", "Go now."]);
        for (item, hit) in caps[1..].iter().zip(&found) {
            let ItemBody::Caption(c) = &item.body else {
                unreachable!()
            };
            let ms = |v: f64| (v * 1000.0).round() / 1000.0;
            assert_eq!(ms(item.start + c.words[0].start), hit.timeline_start);
            assert_eq!(ms(item.start + c.words[1].end), hit.timeline_end);
        }
        assert!(
            (caps[2].start - 4.062725).abs() < 1e-9,
            "do not round to ms before layout"
        );
        assert_eq!(to_srt(&p).matches("Go now.").count(), 3);
        assert_eq!(to_vtt(&p).matches("Go now.").count(), 3);
        p.validate().unwrap();
    }

    #[test]
    fn one_word_replays_get_separate_pages_and_a_split_owns_the_midpoint_once() {
        let mut p = project_with("a");
        for (i, src) in [0.0, 1.0, 0.0, 1.0].into_iter().enumerate() {
            p.main_mut().items.push(Item::new(
                format!("clip-{i}"),
                i as f64,
                1.0,
                ItemBody::Clip(Clip::new("a", src)),
            ));
        }
        // Deliberately unordered. The midpoint of "Echo" is exactly at the split.
        let t = transcript(&[("discard", 3.0, 3.2), ("Echo", 0.75, 1.25)]);
        let items = build(&p, &t);
        assert_eq!(pages(&items), ["Echo", "Echo"]);
        // Each from where it is first heard, before the split.
        assert_eq!((items[0].start, items[1].start), (0.75, 2.75));
    }

    #[test]
    fn a_word_under_a_crossfade_is_captioned_once() {
        let mut p = project_with("a");
        // The pause that was cut is shorter than the blend, so the first clip plays "Next" too.
        for (id, src_in, duration) in [("c1", 0.0, 2.5), ("c2", 2.1, 2.0)] {
            let mut clip = Clip::new("a", src_in);
            clip.transition = (id == "c2").then_some(crate::project::Transition {
                kind: crate::project::TransitionKind::Crossfade,
                duration: 0.5,
            });
            let item = Item::new(id, 0.0, duration, ItemBody::Clip(clip));
            p.main_mut().items.push(item);
        }
        p.normalize();
        let t = transcript(&[("Done.", 1.5, 1.9), ("Next", 2.15, 2.4), ("one.", 2.6, 3.0)]);
        let items = build(&p, &t);
        assert_eq!(pages(&items), ["Done. Next one."]);
        let ItemBody::Caption(page) = &items[0].body else {
            panic!("captions")
        };
        let next = items[0].start + page.words[1].start;
        assert!((next - 2.05).abs() < 1e-9, "{next}");
    }

    #[test]
    fn narration_on_an_audio_track_is_captioned() {
        let mut p = project_with("a");
        let music = p.track_of_kind(TrackKind::Audio).unwrap();
        for (id, start, src_in) in [("n1", 0.0, 0.0), ("n2", 2.0, 3.0)] {
            p.tracks[music].items.push(Item::new(
                id,
                start,
                2.0,
                ItemBody::Clip(Clip::new("a", src_in)),
            ));
        }
        let t = transcript(&[
            ("One", 0.2, 0.5),
            ("two", 0.6, 0.9),
            ("gone", 2.2, 2.6),
            ("three", 3.2, 3.5),
            ("four", 3.6, 3.9),
        ]);
        let items = build(&p, &t);
        assert_eq!(pages(&items), ["One two", "three four"]);
        assert!((items[1].start - 2.2).abs() < 1e-9);
        p.tracks[music].items.push(Item::new(
            "replay",
            4.0,
            2.0,
            ItemBody::Clip(Clip::new("a", 0.0)),
        ));
        let items = build(&p, &t);
        assert_eq!(pages(&items), ["One two", "three four", "One two"]);
        assert!((items[2].start - 4.2).abs() < 1e-9);
    }

    #[test]
    fn srt_and_vtt_format() {
        let mut p = project_with("a");
        let words = |list: &[&str]| {
            list.iter()
                .map(|w| Word {
                    text: w.to_string(),
                    start: 0.0,
                    end: 0.1,
                    emphasis: false,
                })
                .collect()
        };
        let caps = p.track_of_kind(TrackKind::Captions).unwrap();
        p.tracks[caps].items = vec![
            Item::new(
                "cap-1",
                0.5,
                1.25,
                ItemBody::Caption(Caption {
                    words: words(&["Hello", "world."]),
                }),
            ),
            Item::new(
                "cap-2",
                3661.0,
                0.5,
                ItemBody::Caption(Caption {
                    words: words(&["Q&A", "<3"]),
                }),
            ),
        ];
        assert_eq!(
            to_srt(&p),
            "1\n00:00:00,500 --> 00:00:01,750\nHello world.\n\n2\n01:01:01,000 --> 01:01:01,500\nQ&A <3\n\n"
        );
        assert_eq!(
            to_vtt(&p),
            "WEBVTT\n\n00:00:00.500 --> 00:00:01.750\nHello world.\n\n01:01:01.000 --> 01:01:01.500\nQ&amp;A &lt;3\n\n"
        );
    }
}
