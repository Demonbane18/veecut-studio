//! The spoken words closest to a phrase that nobody says in exactly those words.

use super::{SpeechIndex, Token, norm};
use crate::qa::spoken_words;

/// At most this many are offered.
const MOST: usize = 5;

/// The letters of one word written out: "we've" is `wehave`, "25" is `twentyfive`. `None` when
/// they are the letters of the word itself.
pub(super) fn written_out(word: &str) -> Option<String> {
    let plain = norm(word);
    let spoken = match plain.as_str() {
        "gonna" => "going to".into(),
        "wanna" => "want to".into(),
        "gotta" => "got to".into(),
        "ok" => "okay".into(),
        "cant" => "can not".into(),
        "wont" => "will not".into(),
        "lets" => "let us".into(),
        "its" | "thats" | "whats" | "hes" | "shes" | "theres" | "heres" | "whos" | "wheres" => {
            format!("{} is", &plain[..plain.len() - 1])
        }
        _ => {
            let word = word.to_lowercase().replace('\u{2019}', "'");
            let word = word.trim_end_matches(|c: char| !c.is_alphanumeric() && c != '%');
            [
                ("n't", " not"),
                ("'re", " are"),
                ("'ve", " have"),
                ("'ll", " will"),
                ("'m", " am"),
                ("'d", " would"),
            ]
            .into_iter()
            .find_map(|(short, long)| Some(word.strip_suffix(short)?.to_owned() + long))
            .or_else(|| {
                word.contains(|c: char| c.is_ascii_digit() || c == '%')
                    .then(|| word.into())
            })?
        }
    };
    let written = spoken_words(&spoken).concat();
    (written != plain).then_some(written)
}

/// How many letters to change, add or drop to turn `a` into `b`. `None` for more than `most`.
fn distance(a: &[char], b: &[char], most: usize) -> Option<usize> {
    let far = most + 1;
    let mut row: Vec<usize> = (0..=b.len()).map(|j| j.min(far)).collect();
    for (i, x) in a.iter().enumerate() {
        // Cells further than `most` from the diagonal cannot come back.
        let (from, to) = (
            i.saturating_sub(most).min(b.len()),
            (i + most + 1).min(b.len()),
        );
        let mut corner = row[from];
        row[from] = if from == 0 { (i + 1).min(far) } else { far };
        let mut best = row[from];
        for j in from..to {
            let change = corner + usize::from(*x != b[j]);
            corner = row[j + 1];
            row[j + 1] = change.min(row[j] + 1).min(corner + 1).min(far);
            best = best.min(row[j + 1]);
        }
        if best == far {
            return None;
        }
    }
    (row[b.len()] <= most).then_some(row[b.len()])
}

impl SpeechIndex {
    /// The runs of words that sound most like `phrase`, the closest first: written differently,
    /// joined or split, or a few letters off. Each comes with the place of its first word.
    pub(super) fn near(&self, phrase: &str) -> Vec<(usize, &[Token])> {
        let letters = |word: &str| written_out(word).unwrap_or_else(|| norm(word));
        let wanted: Vec<char> = phrase
            .split_whitespace()
            .flat_map(|word| letters(word).chars().collect::<Vec<_>>())
            .collect();
        // One letter in five may differ, so short words have to be the same.
        let most = wanted.len() / 5;
        let mut found = Vec::new();
        let mut said: Vec<char> = Vec::new();
        for (first, start) in self.tokens.iter().enumerate() {
            said.clear();
            let run = (self.tokens[first..].iter().enumerate())
                .take_while(|(_, token)| token.run == start.run);
            for (more, token) in run {
                said.extend(token.written.as_ref().unwrap_or(&token.normalized).chars());
                if said.len() > wanted.len() + most {
                    break;
                }
                if said.len() + most >= wanted.len()
                    && let Some(off) = distance(&wanted, &said, most)
                {
                    found.push((off, first, first + more));
                }
            }
        }
        found.sort_unstable();
        // Of several that overlap, only the nearest.
        let mut nearest: Vec<(usize, usize)> = Vec::new();
        for (_, first, last) in found {
            if nearest.len() == MOST {
                break;
            }
            if nearest.iter().all(|&(a, b)| last < a || first > b) {
                nearest.push((first, last));
            }
        }
        let place = |(first, last)| (first, &self.tokens[first..=last]);
        nearest.into_iter().map(place).collect()
    }
}
