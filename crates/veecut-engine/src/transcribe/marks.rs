//! In a long recording a speech model now and then stops writing capitals and full stops, for
//! minutes at a time. Those stretches are heard a second time and lend the words their marks.

use std::ops::Range;

use crate::transcript::TranscriptWord;

const MARKS: [char; 7] = ['.', ',', '?', '!', '…', ';', ':'];
const END: [char; 4] = ['.', '?', '!', '…'];

/// The stretches of `words` without any mark, in parts of at most `longest` seconds that end in a
/// pause.
pub(super) fn bare(words: &[TranscriptWord], longest: f64) -> Vec<Range<usize>> {
    /// Few people say this many words without a comma.
    const MANY: usize = 30;
    let mut parts = Vec::new();
    let mut from = 0;
    for at in 0..words.len() {
        if !words[at].text.ends_with(MARKS) && at + 1 < words.len() {
            continue;
        }
        let end = at + 1;
        if end - from >= MANY {
            while words[end - 1].end - words[from].start > longest {
                let latest = words[from].start + longest;
                let fits = (from + 1..end).take_while(|&next| words[next - 1].end <= latest);
                let half = words[from].start + longest / 2.0;
                let late = fits.filter(|&next| words[next].start > half);
                let pause = |next: usize| words[next].start - words[next - 1].end;
                let Some(cut) = late.max_by(|&a, &b| pause(a).total_cmp(&pause(b))) else {
                    break;
                };
                parts.push(from..cut);
                from = cut;
            }
            parts.push(from..end);
        }
        from = end;
    }
    parts
}

/// Gives the words of `part` the marks and the capitals of `again`, which is the same speech heard
/// a second time. Only words that were heard the same take them, so no word changes.
pub(super) fn lend(words: &mut [TranscriptWord], part: Range<usize>, again: &str) {
    /// Between two sentences most people breathe.
    const BREATH: f64 = 0.3;
    let plain = |word: &str| -> String {
        let letters = word.chars().filter(|c| c.is_alphanumeric());
        letters.flat_map(char::to_lowercase).collect()
    };
    let again: Vec<&str> = again.split_whitespace().collect();
    let heard: Vec<String> = again.iter().map(|word| plain(word)).collect();
    let had: Vec<String> = (words[part.clone()].iter())
        .map(|word| plain(&word.text))
        .collect();
    // The most words that are in both, in order.
    let mut same = vec![vec![0u32; heard.len() + 1]; had.len() + 1];
    for i in (0..had.len()).rev() {
        for j in (0..heard.len()).rev() {
            same[i][j] = if had[i] == heard[j] && !had[i].is_empty() {
                same[i + 1][j + 1] + 1
            } else {
                same[i + 1][j].max(same[i][j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < had.len() && j < heard.len() {
        if had[i] == heard[j] && !had[i].is_empty() {
            let at = part.start + i;
            let mut text = again[j].to_owned();
            // The model takes the part for the whole: it begins with a capital and ends with a full
            // stop, also in the middle of a sentence. Another capital goes with a full stop that
            // stood on a word heard differently.
            let begins = j == 0 || again[j - 1].ends_with(END);
            let goes_on = at > 0 && !words[at - 1].text.ends_with(END);
            if begins && goes_on && words[at].text.starts_with(char::is_lowercase) && had[i] != "i"
            {
                let rest = text.split_off(text.chars().next().map_or(0, char::len_utf8));
                text = text.to_lowercase() + &rest;
            }
            let breath = words.get(at + 1);
            let breath = breath.is_none_or(|next| next.start - words[at].end >= BREATH);
            if i + 1 == had.len() && !breath {
                text.truncate(text.trim_end_matches(MARKS).len());
            }
            words[at].text = text;
            (i, j) = (i + 1, j + 1);
        } else if same[i + 1][j] >= same[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(text: &str) -> Vec<TranscriptWord> {
        let words = text.split_whitespace().enumerate();
        let words = words.map(|(i, word)| TranscriptWord {
            text: word.into(),
            // Everybody breathes after ten words.
            start: i as f64 * 0.4 + (i / 10) as f64,
            end: i as f64 * 0.4 + (i / 10) as f64 + 0.3,
            confidence: None,
        });
        words.collect()
    }

    #[test]
    fn a_long_stretch_without_a_mark_is_heard_again_in_parts() {
        let words = said(&format!(
            "Hello there. {}and that is it. Bye now.",
            "we go on and on ".repeat(12)
        ));
        let parts = bare(&words, 15.0);
        assert_eq!(parts.first().map(|part| part.start), Some(2));
        assert_eq!(parts.last().map(|part| part.end), Some(words.len() - 2));
        for pair in parts.windows(2) {
            assert_eq!(pair[0].end, pair[1].start);
            assert_eq!(pair[0].end % 10, 0, "it ends in a pause: {pair:?}");
        }
        assert!(bare(&words[..20], 15.0).is_empty());
    }

    #[test]
    fn the_second_hearing_lends_its_marks_and_no_words() {
        let mut words = said("So and we click save now the info box is there i think it's done");
        words[0].text = "So,".into();
        lend(
            &mut words,
            1..15,
            "And we click Save. Now the infobox. Is there? I think it is done.",
        );
        let text: Vec<&str> = words.iter().map(|word| word.text.as_str()).collect();
        assert_eq!(
            text.join(" "),
            "So, and we click Save. Now the info box is there? I think it's done."
        );
    }
}
