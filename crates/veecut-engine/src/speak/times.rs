//! When each word of a line is said, and whether what was heard is what the script says. Captions
//! need the script's own spelling, so the words a listener heard only lend their times.

use std::ops::Range;

use super::text::Word;
use crate::analyze;
use crate::transcript::TranscriptWord;

/// Start and end in seconds.
pub(super) type Span = (f64, f64);

/// A line held against what was heard.
#[derive(Debug, PartialEq)]
pub(super) struct Matched {
    /// One for each word of the line.
    pub times: Vec<Span>,
    /// The share of letters that differ, 0 when it was read word for word. A listener is unsure of
    /// a few words on their own, so a line counts as [`LEAST`] letters or more.
    pub off: f64,
}

const LEAST: usize = 25;

/// Holds the words of a line of `seconds` against the words heard in it. Letters are compared, not
/// words: a listener writes "ang dan-daan niya" for "ang dahan-dahan niya" and "1,500" for its
/// words, which `heard` has as words already.
pub(super) fn match_up(words: &[Word], heard: &[TranscriptWord], seconds: f64) -> Matched {
    let mut said: Vec<char> = Vec::new();
    let ranges: Vec<Range<usize>> = words
        .iter()
        .map(|word| {
            let from = said.len();
            said.extend(letters(&word.spoken));
            from..said.len()
        })
        .collect();
    // Every heard letter with its share of its word's time.
    let mut ear: Vec<(char, Span)> = Vec::new();
    for word in heard {
        let of = letters(&word.text);
        let each = (word.end - word.start) / of.len().max(1) as f64;
        ear.extend(of.iter().enumerate().map(|(i, c)| {
            let start = word.start + i as f64 * each;
            (*c, (start, start + each))
        }));
    }
    let (pairs, wrong) = align(&said, &ear.iter().map(|e| e.0).collect::<Vec<_>>());
    let known = ranges
        .iter()
        .map(|range| {
            let mut at = pairs[range.clone()].iter().flatten().map(|&i| ear[i].1);
            let first = at.next()?;
            let last = at.next_back().unwrap_or(first);
            Some((first.0, last.1))
        })
        .collect();
    Matched {
        times: fill(known, words, seconds),
        off: wrong as f64 / said.len().max(LEAST) as f64,
    }
}

/// The letters of a word that count when two spellings are compared.
fn letters(word: &str) -> Vec<char> {
    word.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// For every letter of `a` the letter of `b` it was heard as, by the fewest changes, and how many
/// changes there are.
fn align(a: &[char], b: &[char]) -> (Vec<Option<usize>>, usize) {
    let width = b.len() + 1;
    // `cost[i * width + j]`: the changes between a[i..] and b[j..].
    let mut cost = vec![0u32; (a.len() + 1) * width];
    for i in (0..=a.len()).rev() {
        for j in (0..=b.len()).rev() {
            cost[i * width + j] = match (a.get(i), b.get(j)) {
                (Some(x), Some(y)) => {
                    let change = cost[(i + 1) * width + j + 1] + u32::from(x != y);
                    let skip = cost[(i + 1) * width + j].min(cost[i * width + j + 1]) + 1;
                    change.min(skip)
                }
                (Some(_), None) => cost[(i + 1) * width + j] + 1,
                (None, Some(_)) => cost[i * width + j + 1] + 1,
                (None, None) => 0,
            };
        }
    }
    let mut pairs = vec![None; a.len()];
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        let here = cost[i * width + j];
        if here == cost[(i + 1) * width + j + 1] + u32::from(a[i] != b[j]) {
            pairs[i] = Some(j);
            (i, j) = (i + 1, j + 1);
        } else if here == cost[(i + 1) * width + j] + 1 {
            i += 1;
        } else {
            j += 1;
        }
    }
    (pairs, cost[0] as usize)
}

/// Gives the words nobody heard the time between their neighbours, by their letters, and keeps
/// every word after the one before it.
fn fill(known: Vec<Option<Span>>, words: &[Word], seconds: f64) -> Vec<Span> {
    let mut out: Vec<Span> = Vec::with_capacity(known.len());
    let mut i = 0;
    while i < known.len() {
        let from = out.last().map_or(0.0, |s| s.1);
        if let Some((start, end)) = known[i] {
            let start = start.clamp(from, seconds);
            out.push((start, end.clamp(start, seconds)));
            i += 1;
            continue;
        }
        let next = (i..known.len()).find(|&k| known[k].is_some());
        let until = next
            .and_then(|k| known[k])
            .map_or(seconds, |s| s.0)
            .clamp(from, seconds);
        let last = next.unwrap_or(known.len());
        let sizes: Vec<f64> = words[i..last].iter().map(weight).collect();
        let each = (until - from) / sizes.iter().sum::<f64>();
        let mut at = from;
        for size in sizes {
            out.push((at, at + size * each));
            at += size * each;
        }
        i = last;
    }
    out
}

/// How long a word is in letters. A Chinese, Japanese or Korean character takes as long to say as
/// two or three letters.
pub(super) fn length(word: &Word) -> f64 {
    let letter = |c: &char| if *c > '\u{1100}' { 2.5 } else { 1.0 };
    letters(&word.spoken).iter().map(letter).sum()
}

/// How long a word takes next to others.
fn weight(word: &Word) -> f64 {
    length(word) + 1.5
}

/// The words of a line nobody listened to: spread over its sound by their letters, around the
/// pauses in it.
pub(super) fn spread(words: &[Word], samples: &[f32], rate: u32) -> Vec<Span> {
    const PAUSE: f64 = 0.15;
    let seconds = samples.len() as f64 / f64::from(rate);
    let quiet = analyze::quiet_threshold(samples, rate);
    let mut sound: Vec<Span> = Vec::new();
    let mut from = 0.0;
    for (start, end) in analyze::silences(samples, rate, quiet, PAUSE) {
        if start > from {
            sound.push((from, start));
        }
        from = end;
    }
    if from < seconds {
        sound.push((from, seconds));
    }
    let total: f64 = sound.iter().map(|s| s.1 - s.0).sum();
    // The place in the line where `voiced` seconds of sound have gone by. A word that ends exactly
    // at a pause ends before it, and the next one starts after it.
    let place = |mut voiced: f64, start: bool| {
        for (from, to) in &sound {
            let length = to - from;
            if voiced < length - 1e-6 || (!start && voiced <= length + 1e-6) {
                return (from + voiced).min(*to);
            }
            voiced -= length;
        }
        seconds
    };
    let all: f64 = words.iter().map(weight).sum();
    let mut done = 0.0;
    words
        .iter()
        .map(|word| {
            let from = place(done / all * total, true);
            done += weight(word);
            (from, place(done / all * total, false).max(from))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &str) -> Vec<Word> {
        line.split_whitespace()
            .map(|w| Word {
                typed: w.into(),
                spoken: w.into(),
            })
            .collect()
    }

    /// Words of a third of a second, one after the other.
    fn heard(line: &str) -> Vec<TranscriptWord> {
        line.split_whitespace()
            .enumerate()
            .map(|(i, text)| TranscriptWord {
                text: text.into(),
                start: i as f64 / 3.0,
                end: (i + 1) as f64 / 3.0,
                ..serde_json::from_str(r#"{"text":"","start":0,"end":0}"#).unwrap()
            })
            .collect()
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-6
    }

    #[test]
    fn a_line_read_word_for_word_takes_the_heard_times() {
        let line = "Don't worry, kaya mo 'yan!";
        let got = match_up(&words(line), &heard("Don’t worry kaya mo yan."), 2.0);
        assert_eq!(got.off, 0.0);
        for (i, time) in got.times.iter().enumerate() {
            assert!(close(time.0, i as f64 / 3.0), "{i}: {time:?}");
        }
    }

    #[test]
    fn joined_split_and_misspelled_words_still_get_their_time() {
        // The listener joined "ang ganda", split "naka-mute" and misspelled "niya".
        let script = words("Sobrang ang ganda niya kahit naka-mute lang");
        let got = match_up(
            &script,
            &heard("Sobrang angganda nya kahit naka mute lang"),
            2.4,
        );
        assert!(got.off > 0.0 && got.off < 0.05, "{}", got.off);
        let (ang, ganda) = (got.times[1], got.times[2]);
        assert!(close(ang.0, 1.0 / 3.0) && close(ganda.1, 2.0 / 3.0));
        assert!(ang.1 <= ganda.0 + 1e-9, "{ang:?} {ganda:?}");
        let mute = got.times[5];
        assert!(close(mute.0, 4.0 / 3.0) && close(mute.1, 2.0), "{mute:?}");
        assert!(got.times.windows(2).all(|w| w[0].1 <= w[1].0 + 1e-9));
    }

    #[test]
    fn a_left_out_word_is_noticed_and_fits_between_its_neighbours() {
        let got = match_up(
            &words("isa dalawa tatlo apat lima anim"),
            &heard("isa dalawa lima anim"),
            1.4,
        );
        assert!(got.off > 0.3, "{}", got.off);
        assert_eq!(got.times.len(), 6);
        let (dalawa, lima) = (got.times[1], got.times[4]);
        for missing in [got.times[2], got.times[3]] {
            assert!(missing.0 >= dalawa.1 - 1e-9 && missing.1 <= lima.0 + 1e-9);
        }
        // Nothing heard at all: the words share the line.
        let none = match_up(&words("isa dalawa"), &[], 1.0);
        assert!(none.off > 0.3, "{}", none.off);
        assert!(none.times[0].0 == 0.0 && close(none.times[1].1, 1.0));
    }

    #[test]
    fn without_a_listener_words_keep_out_of_the_pauses() {
        // Half a second of tone, half a second of nothing, one second of tone.
        let rate = 16_000;
        let tone = |n: usize| (0..n).map(|i| (i as f32 * 0.2).sin() * 0.4);
        let mut samples: Vec<f32> = tone(8_000).collect();
        samples.extend(std::iter::repeat_n(0.0, 8_000));
        samples.extend(tone(16_000));
        let times = spread(&words("isang dalaw tatlo"), &samples, rate);
        assert!(
            times[0].0 < 0.01 && (times[0].1 - 0.5).abs() < 0.03,
            "{times:?}"
        );
        assert!((times[1].0 - 1.0).abs() < 0.03, "{times:?}");
        assert!((times[2].1 - 2.0).abs() < 0.03, "{times:?}");
    }
}
