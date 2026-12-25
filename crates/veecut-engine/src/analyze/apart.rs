//! Where one sentence ends and the next begins when the speech model wrote no marks. In a long
//! recording it can leave them out for minutes.

use super::clean_token;
use crate::transcript::{Sentence, TranscriptWord};

const MARKS: [char; 7] = ['.', ',', '?', '!', '…', ';', ':'];

/// `sentence` in the pieces somebody would write it in, each with its capital and its full stop.
/// Only a stretch of many words without any mark is looked at.
pub(super) fn apart(words: &[TranscriptWord], sentence: Sentence) -> Vec<Sentence> {
    /// Few people say this many words without a comma.
    const LONG: usize = 30;
    let all = sentence.first..sentence.end_word;
    let mut cuts = Vec::new();
    let mut from = all.start;
    for at in all.clone() {
        if words[at].text.ends_with(MARKS) || at + 1 == all.end {
            if at + 1 - from >= LONG {
                split(words, from, at + 1, &mut cuts);
            }
            from = at + 1;
        }
    }
    if cuts.is_empty() {
        return vec![sentence];
    }
    cuts.sort_unstable();
    cuts.push(all.end);
    let mut first = all.start;
    let pieces = cuts.into_iter().map(|end_word| {
        let said: Vec<&str> = (words[first..end_word].iter())
            .map(|word| word.text.as_str())
            .collect();
        let piece = Sentence {
            first,
            end_word,
            start: words[first].start,
            end: words[end_word - 1].end,
            text: written(&said.join(" "), first > all.start, end_word < all.end),
        };
        first = end_word;
        piece
    });
    pieces.collect()
}

/// `text` with the capital it `begins` with and the full stop it `ends` with.
pub(super) fn written(text: &str, begins: bool, ends: bool) -> String {
    let mut letters = text.chars();
    let first = letters.next().into_iter();
    let mut out: String = if begins {
        first.flat_map(char::to_uppercase).chain(letters).collect()
    } else {
        text.to_owned()
    };
    if ends && !out.ends_with(['.', '?', '!', '…']) {
        out.truncate(out.trim_end_matches(MARKS).len());
        out.push('.');
    }
    out
}

/// How much a sentence sounds like it begins with `word`, 0 to 1.
pub(super) fn opens(word: &str, next: &str) -> f64 {
    match word {
        "alright" => 0.7,
        "all" if next == "right" => 0.7,
        "so" | "now" | "okay" | "yes" | "yeah" => 0.6,
        "tapos" | "kaya" | "pero" | "ngayon" | "saka" => 0.5,
        "but" => 0.45,
        "and" => 0.4,
        "let's" => 0.35,
        "then" | "there's" | "kasi" => 0.3,
        _ => 0.0,
    }
}

/// Cuts `from..to` where a new sentence most likely begins, and what is left again, until no piece
/// is long or nothing sounds like a beginning.
fn split(words: &[TranscriptWord], from: usize, to: usize, cuts: &mut Vec<usize>) {
    const PIECE: usize = 26;
    const LEAST: usize = 5;
    /// A pause this long can end a sentence, whatever comes next.
    const PAUSE: f64 = 0.5;
    /// "Mis and disinformation" is one thing, "and we" goes on with another.
    const WHO: [&str; 22] = [
        "i", "we", "you", "it", "they", "he", "she", "there", "then", "so", "if", "when", "this",
        "that", "the", "what", "i'm", "we're", "it's", "you'll", "we'll", "i'll",
    ];
    /// No sentence ends with one of these.
    const OPEN: [&str; 60] = [
        "a", "an", "the", "of", "to", "in", "on", "at", "for", "with", "and", "or", "but", "so",
        "if", "that", "is", "are", "was", "were", "we", "i", "you", "they", "he", "she", "we're",
        "i'm", "going", "gonna", "can", "could", "will", "would", "has", "have", "had", "just",
        "my", "our", "your", "their", "by", "from", "when", "which", "who", "what", "because",
        "be", "not", "very", "um", "uh", "ang", "ng", "sa", "mga", "yung", "si",
    ];
    /// Nor begins with one of these as often as it goes on with it.
    const INSIDE: [&str; 15] = [
        "to", "of", "on", "in", "within", "that", "which", "who", "at", "by", "from", "with",
        "for", "as", "than",
    ];
    if to - from <= PIECE {
        return;
    }
    let word = |at: usize| clean_token(&words[at].text);
    let middle = (from + to) as f64 / 2.0;
    let mut best: Option<(f64, usize)> = None;
    for at in from + LEAST..=to - LEAST {
        let pause = (words[at].start - words[at - 1].end).max(0.0);
        let (first, next) = (word(at), word(at + 1));
        let goes_on = matches!(first.as_str(), "and" | "or" | "but");
        let begins = if goes_on && pause < 0.12 && !WHO.contains(&next.as_str()) {
            0.0
        } else {
            opens(&first, &next)
        };
        let hyphen = words[at - 1].text.ends_with(['-', '–']) || words[at].text.starts_with('-');
        if begins < 0.3 && pause < PAUSE || hyphen {
            continue;
        }
        let mut good = 0.9 * pause.min(1.2) + begins;
        if OPEN.contains(&word(at - 1).as_str()) {
            good -= 0.7;
        }
        if INSIDE.contains(&first.as_str()) {
            good -= 0.6;
        }
        good -= 0.25 * (at as f64 - middle).abs() / (to - from) as f64;
        if best.is_none_or(|(most, _)| good > most) {
            best = Some((good, at));
        }
    }
    if let Some((_, at)) = best.filter(|(good, _)| *good > 0.2) {
        cuts.push(at);
        split(words, from, at, cuts);
        split(words, at, to, cuts);
    }
}
