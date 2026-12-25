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
        "then" | "kasi" => 0.3,
        _ => 0.0,
    }
}

/// Whether nobody ends a sentence with `word`: "the", "because", "that's".
pub(super) fn hangs(word: &str) -> bool {
    const NEVER: [&str; 34] = [
        "a", "an", "the", "of", "with", "and", "or", "but", "if", "because", "my", "our", "your",
        "their", "um", "uh", "it's", "that's", "there's", "here's", "what's", "who's", "he's",
        "she's", "where's", "how's", "let's", "ang", "ng", "mga", "si", "ni", "kay", "yung",
    ];
    let word = word.replace('\u{2019}', "'");
    NEVER.contains(&word.as_str())
        || ["'re", "'m", "'ll", "'ve", "'d"]
            .iter()
            .any(|end| word.ends_with(end))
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
    /// A sentence goes on after one of these more often than it ends.
    const OPEN: [&str; 38] = [
        "to", "in", "on", "at", "for", "so", "that", "is", "are", "was", "were", "we", "i", "you",
        "they", "he", "she", "going", "gonna", "can", "could", "will", "would", "has", "have",
        "had", "just", "by", "from", "when", "which", "who", "what", "be", "been", "not", "very",
        "sa",
    ];
    /// Nor begins with one of these as often as it goes on with it.
    const INSIDE: [&str; 27] = [
        "to", "of", "on", "in", "within", "that", "which", "who", "at", "by", "from", "with",
        "for", "as", "than", "going", "gonna", "be", "been", "being", "is", "are", "was", "were",
        "has", "had", "not",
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
        if begins < 0.3 && pause < PAUSE || hyphen || hangs(&word(at - 1)) {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stretch_is_not_taken_apart_after_a_word_nobody_ends_with() {
        let text = "so we're building and we're still doing it right now we're building the timeline \
            that's going to include just operating the systems and learning how the crew will use \
            them on the way there";
        let mut at = 0.0;
        let words = text.split_whitespace().map(|word| {
            // He looks for words after "that's".
            at += if word == "going" { 1.4 } else { 0.3 };
            TranscriptWord {
                text: word.into(),
                start: at,
                end: at + 0.25,
                confidence: None,
            }
        });
        let words: Vec<TranscriptWord> = words.collect();
        let whole = Sentence {
            first: 0,
            end_word: words.len(),
            start: words[0].start,
            end: words[words.len() - 1].end,
            text: text.into(),
        };
        let pieces = apart(&words, whole);
        let ends: Vec<&str> = (pieces.iter())
            .filter_map(|piece| piece.text.split(' ').next_back())
            .collect();
        assert!(ends.iter().all(|end| !hangs(&clean_token(end))), "{ends:?}");
        assert!(pieces.len() > 1, "{ends:?}");
    }
}
