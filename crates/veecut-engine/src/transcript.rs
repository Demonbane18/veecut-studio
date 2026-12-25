//! Word-level transcripts of a source file. Times are seconds in the source, not the timeline;
//! `Project::source_to_timeline` maps them through the cuts.

use std::{
    ops::Range,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::ops::{Applied, Op, apply};
use crate::project::Project;
use crate::voices::{self, Voice};

mod near;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Transcript {
    /// Asset id this transcript belongs to.
    pub asset: String,
    /// Which service or model produced it, for example `groq:whisper-large-v3` or `local:large-v3-turbo`.
    pub provider: String,
    /// ISO 639-1 code when known, for example `en` or `tl`.
    #[serde(default)]
    pub language: Option<String>,
    /// Length of the audio in seconds.
    pub duration: f64,
    pub words: Vec<TranscriptWord>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TranscriptWord {
    pub text: String,
    pub start: f64,
    pub end: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f32>,
}

/// A run of words ending in sentence punctuation or a long pause.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Sentence {
    /// Index of the first word.
    pub first: usize,
    /// Index one past the last word.
    pub end_word: usize,
    pub start: f64,
    pub end: f64,
    pub text: String,
}

/// A pause at least this long ends a sentence even without punctuation.
pub const SENTENCE_GAP: f64 = 0.7;

impl Transcript {
    /// Main recording first, then additional voices in stable filename order.
    pub fn paths(dir: &Path) -> Result<Vec<PathBuf>> {
        let mut paths = Vec::new();
        let main = dir.join("transcript.json");
        if main.is_file() {
            paths.push(main);
        }
        let first_extra = paths.len();
        for entry in std::fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
            let entry = entry?;
            if entry
                .file_name()
                .to_str()
                .is_some_and(|n| n.starts_with("transcript-") && n.ends_with(".json"))
            {
                paths.push(entry.path());
            }
        }
        paths[first_extra..].sort();
        Ok(paths)
    }

    pub fn load(path: &Path) -> Result<Self> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        serde_json::from_str(&text)
            .with_context(|| format!("{} is not a VeeCut transcript", path.display()))
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let json = serde_json::to_string_pretty(self)? + "\n";
        crate::fsutil::write_atomic(path, json.as_bytes())
    }

    pub fn text(&self) -> String {
        self.words
            .iter()
            .map(|w| w.text.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    }

    pub fn sentences(&self) -> Vec<Sentence> {
        const END: [char; 4] = ['.', '?', '!', '…'];
        // A script VeeCut spoke was written in sentences: a pause inside one ends nothing, and a
        // quote mark or an emoji can follow the end mark.
        let written = self.provider.starts_with(crate::speak::PROVIDER);
        let mut out = Vec::new();
        let mut first = 0;
        for (i, w) in self.words.iter().enumerate() {
            let text = if written {
                w.text
                    .trim_end_matches(|c: char| !c.is_alphanumeric() && !END.contains(&c))
            } else {
                &w.text
            };
            let ends_sentence = text.ends_with(END);
            let long_pause = !written
                && self
                    .words
                    .get(i + 1)
                    .is_some_and(|n| n.start - w.end >= SENTENCE_GAP);
            if ends_sentence || long_pause || i + 1 == self.words.len() {
                let words = &self.words[first..=i];
                out.push(Sentence {
                    first,
                    end_word: i + 1,
                    start: words[0].start,
                    end: w.end,
                    text: words
                        .iter()
                        .map(|w| w.text.as_str())
                        .collect::<Vec<_>>()
                        .join(" "),
                });
                first = i + 1;
            }
        }
        out
    }
}

const EPS: f64 = 1e-6;

fn ms(t: f64) -> f64 {
    (t * 1000.0).round() / 1000.0
}

/// Lowercase letters and digits only, so "Hello," and "hello" are the same spoken word.
fn norm(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// A sentence of a recording in an edit, in seconds.
#[derive(Clone, Debug, PartialEq)]
pub struct EditedSentence {
    /// Where it begins and ends in the edit. `None` when all of it was cut.
    pub timeline: Option<(f64, f64)>,
    pub source: (f64, f64),
    pub text: String,
}

/// A transcript word that plays on the timeline. Seconds, rounded to the millisecond.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PlacedWord {
    /// `w` plus the word's index in the transcript, for example `w12`.
    pub id: String,
    pub text: String,
    pub source_start: f64,
    pub source_end: f64,
    pub timeline_start: f64,
    pub timeline_end: f64,
}

/// One place a phrase is spoken in the edit as it plays now.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PhraseMatch {
    /// 1-based, in timeline order.
    pub occurrence: usize,
    pub asset: String,
    pub words: Vec<PlacedWord>,
    pub source_start: f64,
    pub source_end: f64,
    pub timeline_start: f64,
    pub timeline_end: f64,
    /// The transcript sentence around the phrase.
    pub sentence: String,
}

impl PhraseMatch {
    /// The words as the transcript has them, without the punctuation around them.
    pub fn said(&self) -> String {
        let words: Vec<_> = self.words.iter().map(|word| word.text.as_str()).collect();
        let edge = |c: char| !c.is_alphanumeric() && c != '%';
        words.join(" ").trim_matches(edge).to_owned()
    }
}

/// What `cut_phrase` removed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PhraseCut {
    pub phrase: String,
    /// The occurrence that was cut.
    pub cut: PhraseMatch,
    /// The `cut_range` op that was applied.
    pub op: Op,
    pub applied: Applied,
}

/// A kept word with unrounded times. `joined` means it follows the previous kept word with
/// nothing between them: the next transcript word, and no other footage.
struct Raw {
    index: usize,
    span: usize,
    t_start: f64,
    t_end: f64,
    joined: bool,
}

/// Compact kept-word lookup for one recording and one timeline revision.
pub struct SpeechIndex {
    tokens: Vec<Token>,
}

struct Token {
    word: Raw,
    normalized: String,
    /// Its letters when it is written out ("we've" is "we have"), for near matches.
    written: Option<String>,
    run: usize,
    ends_line: bool,
}

/// Indices into the original transcript and the exact, unrounded timeline interval.
/// Only `words` is selected. `context` includes a few kept neighbours for display.
#[derive(Clone, Debug, PartialEq)]
pub struct SpeechRange {
    pub words: Range<usize>,
    pub context: Range<usize>,
    pub from: f64,
    pub to: f64,
    /// Not the phrase itself, but the nearest words to it.
    pub near: bool,
}

impl SpeechIndex {
    fn matching(&self, phrase: &str) -> Result<impl Iterator<Item = (usize, &[Token])>> {
        let query: Vec<_> = phrase
            .split_whitespace()
            .map(norm)
            .filter(|t| !t.is_empty())
            .collect();
        if query.is_empty() {
            bail!("the phrase has no words; give the spoken words to find");
        }
        Ok(self
            .tokens
            .windows(query.len())
            .enumerate()
            .filter(move |(_, win)| {
                win[0].run == win[win.len() - 1].run
                    && win.iter().zip(&query).all(|(t, q)| &t.normalized == q)
            }))
    }

    /// An empty field browses the kept speech in short lines. Otherwise use the same
    /// whole-word, overlapping matches as `find_phrase`, without copying whole sentences, or the
    /// nearest words when there are none.
    pub fn search(&self, phrase: &str) -> Result<Vec<SpeechRange>> {
        let mut results = Vec::new();
        if phrase.trim().is_empty() {
            let mut line = 0;
            for (i, token) in self.tokens.iter().enumerate() {
                if token.ends_line
                    || i - line == 9
                    || self.tokens.get(i + 1).is_none_or(|next| {
                        next.run != token.run
                            || next.word.t_start - token.word.t_end >= SENTENCE_GAP
                    })
                {
                    results.push(self.range(line, i, 0));
                    line = i + 1;
                }
            }
        } else {
            for (i, win) in self.matching(phrase)? {
                results.push(self.range(i, i + win.len() - 1, 3));
            }
            if results.is_empty() {
                for (i, win) in self.near(phrase) {
                    let near = true;
                    let range = self.range(i, i + win.len() - 1, 3);
                    results.push(SpeechRange { near, ..range });
                }
            }
        }
        Ok(results)
    }

    fn range(&self, first: usize, last: usize, padding: usize) -> SpeechRange {
        let a = &self.tokens[first];
        let b = &self.tokens[last];
        let mut left = first;
        let mut right = last;
        while left > first.saturating_sub(padding) && self.tokens[left - 1].run == a.run {
            left -= 1;
        }
        while right < last + padding && self.tokens.get(right + 1).is_some_and(|t| t.run == b.run) {
            right += 1;
        }
        SpeechRange {
            words: a.word.index..b.word.index + 1,
            context: self.tokens[left].word.index..self.tokens[right].word.index + 1,
            from: a.word.t_start,
            to: b.word.t_end,
            near: false,
        }
    }
}

/// True when a main-track item of another asset plays between `from` and `to`.
fn foreign_between(p: &Project, asset: &str, from: f64, to: f64) -> bool {
    p.main().items.iter().any(|it| {
        it.clip().is_none_or(|c| c.asset != asset) && it.start < to - EPS && it.end() > from + EPS
    })
}

impl Transcript {
    /// Visit every playback of a source word, without rounding times or copying text.
    /// The callback receives the clip index, source word index and the clipped timeline interval.
    /// A word that goes on in another clip, in another speed or after a freeze, is one word.
    pub(crate) fn visit_words(
        &self,
        spans: &[Voice],
        mut visit: impl FnMut(usize, usize, f64, f64),
    ) {
        // Long edits have thousands of clips. Seek into ordered transcripts, but keep
        // the original order and midpoint rule for overlapping, out-of-order timings.
        let mid = |w: &TranscriptWord| (w.start + w.end) / 2.0;
        let sorted = spans.len() > 1 && self.words.is_sorted_by(|a, b| mid(a) <= mid(b));
        for (si, s) in spans.iter().enumerate() {
            let at = |t: f64| (s.start + (t - s.src_in) / s.speed).clamp(s.start, s.end);
            let first = if sorted {
                self.words.partition_point(|w| mid(w) < s.src_in)
            } else {
                0
            };
            for (index, w) in self.words.iter().enumerate().skip(first) {
                let mid = mid(w);
                if sorted && mid >= s.src_out {
                    break;
                }
                if !(mid >= s.src_in && mid < s.src_out) {
                    continue;
                }
                let part = |other: &Voice, t: f64| {
                    let t = other.start + (t - other.src_in) / other.speed;
                    t.clamp(other.start, other.end)
                };
                let start = Some(s)
                    .filter(|s| w.start < s.src_in - EPS)
                    .and_then(|s| {
                        let before = spans.iter().filter(|before| before.goes_on_in(s));
                        before.max_by(|a, b| a.end.total_cmp(&b.end))
                    })
                    .map_or(at(w.start), |before| part(before, w.start));
                let end = Some(s)
                    .filter(|s| w.end > s.src_out + EPS)
                    .and_then(|s| {
                        let after = spans.iter().filter(|after| s.goes_on_in(after));
                        after.min_by(|a, b| a.start.total_cmp(&b.start))
                    })
                    .map_or(at(w.end), |after| part(after, w.end));
                visit(si, index, start, end.max(start));
            }
        }
    }

    fn raw_placed(&self, project: &Project) -> Vec<Raw> {
        let mut spans = voices::of(project, &self.asset);
        spans.sort_by(|a, b| a.start.total_cmp(&b.start));
        let main = &project.main().items;
        let has_other_footage = main
            .iter()
            .any(|i| i.clip().is_some_and(|c| c.asset == self.asset))
            && main
                .iter()
                .any(|i| i.clip().is_none_or(|c| c.asset != self.asset));
        let mut out: Vec<Raw> = Vec::new();
        self.visit_words(&spans, |span, index, t_start, t_end| {
            // Joined: the very next transcript word, with no other footage between clips.
            let joined = out.last().is_some_and(|prev| {
                prev.index + 1 == index
                    && (prev.span == span
                        || !has_other_footage
                        || !foreign_between(
                            project,
                            &self.asset,
                            spans[prev.span].end,
                            spans[span].start,
                        ))
            });
            out.push(Raw {
                index,
                span,
                t_start,
                t_end,
                joined,
            });
        });
        out
    }

    fn placed_word(&self, r: &Raw) -> PlacedWord {
        let w = &self.words[r.index];
        PlacedWord {
            id: format!("w{}", r.index),
            text: w.text.clone(),
            source_start: ms(w.start),
            source_end: ms(w.end),
            timeline_start: ms(r.t_start),
            timeline_end: ms(r.t_end),
        }
    }

    /// The words of this transcript that play on the timeline, in timeline order.
    pub fn placed_words(&self, project: &Project) -> Vec<PlacedWord> {
        self.raw_placed(project)
            .iter()
            .map(|r| self.placed_word(r))
            .collect()
    }

    /// Every sentence of the recording the way the edit has it: without the words that were cut out
    /// of it, and with those that were corrected in the captions. One that is cut whole keeps its
    /// words and has no time on the timeline.
    pub fn as_edited(&self, project: &Project) -> Vec<EditedSentence> {
        let mut played = self.raw_placed(project);
        // The first time a word plays counts.
        played.sort_by(|a, b| a.index.cmp(&b.index).then(a.t_start.total_cmp(&b.t_start)));
        played.dedup_by_key(|word| word.index);
        played.sort_by(|a, b| a.t_start.total_cmp(&b.t_start));
        let words = played.iter().map(|word| TranscriptWord {
            start: word.t_start,
            end: word.t_end,
            ..self.words[word.index].clone()
        });
        let mut words: Vec<TranscriptWord> = words.collect();
        crate::actions::correct(project, &mut words);
        let mut heard: Vec<Option<TranscriptWord>> = vec![None; self.words.len()];
        for (word, raw) in words.into_iter().zip(&played) {
            heard[raw.index] = Some(word);
        }
        let sentences = self.sentences().into_iter();
        let edited = sentences.map(|sentence| {
            let kept = heard[sentence.first..sentence.end_word].iter().flatten();
            let kept: Vec<&TranscriptWord> = kept.collect();
            let says: Vec<&str> = kept.iter().map(|word| word.text.as_str()).collect();
            EditedSentence {
                timeline: (kept.first().zip(kept.last()))
                    .map(|(first, last)| (ms(first.start), ms(last.end))),
                source: (ms(sentence.start), ms(sentence.end)),
                text: if says.is_empty() {
                    sentence.text
                } else {
                    says.join(" ")
                },
            }
        });
        edited.collect()
    }

    pub fn speech_index(&self, project: &Project) -> SpeechIndex {
        self.index(self.raw_placed(project))
    }

    /// Every word at its own time in the recording, whatever an edit keeps of it.
    fn recorded(&self) -> SpeechIndex {
        let words = self.words.iter().enumerate();
        let words = words.map(|(index, word)| Raw {
            index,
            span: 0,
            t_start: word.start,
            t_end: word.end,
            joined: index > 0,
        });
        self.index(words.collect())
    }

    fn index(&self, words: Vec<Raw>) -> SpeechIndex {
        let mut run = 0;
        let tokens = words
            .into_iter()
            .filter_map(|word| {
                // A cut through even a punctuation-only token breaks adjacency.
                if !word.joined {
                    run += 1;
                }
                let text = &self.words[word.index].text;
                let normalized = norm(text);
                (!normalized.is_empty()).then(|| Token {
                    word,
                    normalized,
                    written: near::written_out(text),
                    run,
                    ends_line: text.ends_with(['.', '?', '!', '…']),
                })
            })
            .collect();
        SpeechIndex { tokens }
    }

    /// Each match with its exact (unrounded) timeline range.
    fn matches(&self, project: &Project, phrase: &str) -> Result<Vec<(PhraseMatch, f64, f64)>> {
        let index = self.speech_index(project);
        let found = index.matching(phrase)?;
        Ok(self.describe(found.map(|(_, win)| win)))
    }

    /// The words nearest to `phrase`, the nearest first, for when nobody says it in exactly these
    /// words: "we've" for "we have", "railcars" for "rail cars", or a few letters off. Search and
    /// cut them by their own words; `occurrence` counts those.
    pub fn near_phrase(&self, project: &Project, phrase: &str) -> Vec<PhraseMatch> {
        let index = self.speech_index(project);
        let near = index.near(phrase).into_iter().map(|(_, win)| win);
        let mut found: Vec<PhraseMatch> = self.describe(near).into_iter().map(|m| m.0).collect();
        for near in &mut found {
            let same = self.find_phrase(project, &near.said()).unwrap_or_default();
            let place = same
                .iter()
                .find(|m| m.timeline_start == near.timeline_start);
            near.occurrence = place.map_or(1, |m| m.occurrence);
        }
        found
    }

    /// Every place `phrase` is said in the recording itself, whatever an edit keeps of it. All
    /// times are those of the recording.
    pub fn find_in_recording(&self, phrase: &str) -> Result<Vec<PhraseMatch>> {
        let index = self.recorded();
        let found = self.describe(index.matching(phrase)?.map(|(_, win)| win));
        Ok(found.into_iter().map(|m| m.0).collect())
    }

    /// The words of the recording nearest to `phrase`, as [`Transcript::near_phrase`] has them for
    /// an edit.
    pub fn near_in_recording(&self, phrase: &str) -> Vec<PhraseMatch> {
        let index = self.recorded();
        let found = self.describe(index.near(phrase).into_iter().map(|(_, win)| win));
        found.into_iter().map(|m| m.0).collect()
    }

    /// The moments of the recording at which somebody says what clips should be about: words or
    /// phrases with commas between them, "navigation, descent". An error when nobody says any of
    /// them.
    pub fn about(&self, topic: &str) -> Result<Vec<(f64, f64)>> {
        let listed = topic.replace([';', '\n', '&'], ",");
        let listed = listed.replace(" and ", ",").replace(" or ", ",");
        let phrases = listed.split(',').map(str::trim);
        let phrases: Vec<&str> = phrases
            .filter(|phrase| phrase.contains(char::is_alphanumeric))
            .collect();
        if phrases.is_empty() {
            bail!("Say what the clips should be about, for example \"navigation, descent\".");
        }
        let mut said = Vec::new();
        for phrase in phrases {
            let mut found = self.find_in_recording(phrase)?;
            if found.is_empty() {
                found = self.near_in_recording(phrase);
            }
            said.extend(found.iter().map(|m| (m.source_start, m.source_end)));
        }
        if said.is_empty() {
            bail!("Nobody says {topic:?} or anything like it in this recording.");
        }
        said.sort_by(|a, b| a.0.total_cmp(&b.0));
        Ok(said)
    }

    fn describe<'a>(
        &self,
        matches: impl Iterator<Item = &'a [Token]>,
    ) -> Vec<(PhraseMatch, f64, f64)> {
        let sentences = self.sentences();
        let sentence_of = |i: usize| sentences.get(sentences.partition_point(|s| s.end_word <= i));
        let mut out = Vec::new();
        for win in matches {
            let (first, last) = (&win[0].word, &win[win.len() - 1].word);
            let sentence = match (sentence_of(first.index), sentence_of(last.index)) {
                (Some(a), Some(b)) if a.first <= b.end_word => self.words[a.first..b.end_word]
                    .iter()
                    .map(|w| w.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" "),
                (Some(a), Some(b)) => format!("{} … {}", a.text, b.text),
                _ => String::new(),
            };
            let words: Vec<PlacedWord> = win
                .iter()
                .map(|token| self.placed_word(&token.word))
                .collect();
            out.push((
                PhraseMatch {
                    occurrence: out.len() + 1,
                    asset: self.asset.clone(),
                    source_start: words[0].source_start,
                    source_end: words[words.len() - 1].source_end,
                    timeline_start: ms(first.t_start),
                    timeline_end: ms(last.t_end),
                    words,
                    sentence,
                },
                first.t_start,
                last.t_end,
            ));
        }
        out
    }

    /// Every place `phrase` is spoken in the edit as it plays now, numbered from 1 in timeline
    /// order. Matching is on whole spoken words: case and punctuation are ignored, nothing else.
    /// The words must be neighbours in the transcript and follow each other on the timeline,
    /// across cuts and clip joins, with no other footage between. Overlapping matches ("go go"
    /// in "go go go") are all listed.
    pub fn find_phrase(&self, project: &Project, phrase: &str) -> Result<Vec<PhraseMatch>> {
        Ok(self
            .matches(project, phrase)?
            .into_iter()
            .map(|m| m.0)
            .collect())
    }

    /// Cuts one occurrence of `phrase` from every track and closes the gap, atomically through
    /// `ops::apply`. With more than one match `occurrence` (1-based) is required; otherwise
    /// nothing changes.
    pub fn cut_phrase(
        &self,
        project: &mut Project,
        phrase: &str,
        occurrence: Option<usize>,
    ) -> Result<PhraseCut> {
        let found = self.matches(project, phrase)?;
        let pick = match (occurrence, found.len()) {
            (_, 0) => {
                let near: Vec<String> = (self.near_phrase(project, phrase).iter())
                    .map(|m| format!("{:?} at {:.3}s", m.said(), m.timeline_start))
                    .collect();
                if near.is_empty() {
                    bail!(
                        "{phrase:?} is not spoken in the part of {} that plays",
                        self.asset
                    );
                }
                bail!(
                    "{phrase:?} is not spoken in exactly these words. Nearest: {}. Use the words as they are spoken",
                    near.join(", ")
                )
            }
            (Some(n), len) if n == 0 || n > len => bail!(
                "{phrase:?} is spoken {len} time(s); occurrence {n} does not exist (use 1..{len})"
            ),
            (Some(n), _) => n - 1,
            (None, 1) => 0,
            (None, len) => {
                let at: Vec<String> = found
                    .iter()
                    .map(|m| format!("{} at {:.3}s", m.0.occurrence, m.0.timeline_start))
                    .collect();
                bail!(
                    "{phrase:?} is spoken {len} times ({}); pass an occurrence (1..{len})",
                    at.join(", ")
                )
            }
        };
        let (cut, from, to) = found.into_iter().nth(pick).expect("pick is in range");
        let op = Op::CutRange { from, to };
        let applied = apply(project, &op).with_context(|| format!("cutting {phrase:?}"))?;
        Ok(PhraseCut {
            phrase: phrase.to_string(),
            cut,
            op,
            applied,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sentences_split_on_punctuation_and_pauses() {
        let w = |text: &str, start: f64, end: f64| TranscriptWord {
            text: text.into(),
            start,
            end,
            confidence: None,
        };
        let t = Transcript {
            asset: "a".into(),
            provider: "test".into(),
            language: Some("en".into()),
            duration: 10.0,
            words: vec![
                w("Hello", 0.0, 0.4),
                w("there.", 0.5, 0.9),
                w("So", 1.0, 1.2),
                w("um", 2.5, 2.7),
                w("yes", 2.8, 3.0),
            ],
        };
        let s = t.sentences();
        assert_eq!(
            s.iter().map(|s| s.text.as_str()).collect::<Vec<_>>(),
            ["Hello there.", "So", "um yes"]
        );
        assert_eq!((s[2].first, s[2].end_word), (3, 5));
        // In a script VeeCut spoke, a pause is part of the sentence it is in.
        let mut t = Transcript {
            provider: format!("{}zonos/ximena", crate::speak::PROVIDER),
            ..t
        };
        t.words[1].text = "there.”".into();
        let s = t.sentences();
        assert_eq!(
            s.iter().map(|s| s.text.as_str()).collect::<Vec<_>>(),
            ["Hello there.”", "So um yes"]
        );
    }

    use crate::project::{Asset, AssetKind, AssetRole, Canvas, VideoKind};

    fn tr(words: &[(&str, f64, f64)]) -> Transcript {
        Transcript {
            asset: "a".into(),
            provider: "test".into(),
            language: None,
            duration: 60.0,
            words: words
                .iter()
                .map(|&(text, start, end)| TranscriptWord {
                    text: text.into(),
                    start,
                    end,
                    confidence: None,
                })
                .collect(),
        }
    }

    fn asset(id: &str) -> Asset {
        Asset {
            id: id.into(),
            path: format!("{id}.mp4").into(),
            kind: AssetKind::Video,
            role: AssetRole::Source,
            duration: 60.0,
            width: 1920,
            height: 1080,
            fps: 30.0,
            has_audio: true,
        }
    }

    fn add(asset: &str, src_in: f64, duration: f64) -> Op {
        Op::AddClip {
            asset: asset.into(),
            track: None,
            start: None,
            index: None,
            src_in,
            duration: Some(duration),
            frame: None,
            volume: None,
            duck: None,
        }
    }

    /// Project with assets `a` and `b` and the given main-track clips (asset, src_in, duration).
    fn project(clips: &[(&str, f64, f64)]) -> Project {
        let mut p = Project::new("t", VideoKind::TalkingHeadShort, Canvas::vertical());
        p.assets.extend([asset("a"), asset("b")]);
        for &(a, src_in, dur) in clips {
            crate::ops::apply(&mut p, &add(a, src_in, dur)).unwrap();
        }
        p
    }

    fn near(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-9, "{a} != {b}");
    }

    fn so_yes() -> Transcript {
        tr(&[
            ("So", 1.0, 1.3),
            ("yes.", 1.4, 1.8),
            ("No", 2.0, 2.3),
            ("so,", 3.0, 3.3),
            ("YES", 3.4, 3.8),
        ])
    }

    #[test]
    fn search_matches_whole_spoken_words_only() {
        let p = project(&[("a", 0.0, 20.0)]);
        let t = tr(&[
            ("Hello,", 0.0, 0.4),
            ("there.", 0.5, 0.9),
            ("Hello", 5.0, 5.4),
            ("there", 5.5, 5.9),
            ("friend", 6.0, 6.4),
            ("Hellothere", 8.0, 8.5),
        ]);
        assert_eq!(t.find_phrase(&p, "hello THERE!").unwrap().len(), 2);
        assert_eq!(t.find_phrase(&p, "hello there friend").unwrap().len(), 1);
        assert!(t.find_phrase(&p, "hell").unwrap().is_empty());
        assert!(t.find_phrase(&p, "ello there").unwrap().is_empty());
        // "there." then "Hello" are neighbours in the transcript (across a sentence end), so it is
        // spoken once; reversed order and a word that was never next to another are not.
        assert_eq!(t.find_phrase(&p, "there hello").unwrap().len(), 1);
        assert!(t.find_phrase(&p, "friend there").unwrap().is_empty());
        assert!(t.find_phrase(&p, "friend hello").unwrap().is_empty());
        assert!(t.find_phrase(&p, " ... ").is_err());
        let m = &t.find_phrase(&p, "hello there").unwrap()[1];
        assert_eq!(m.occurrence, 2);
        assert_eq!(
            m.words.iter().map(|w| w.id.as_str()).collect::<Vec<_>>(),
            ["w2", "w3"]
        );
        assert_eq!(m.sentence, "Hello there friend");
        near(m.source_start, 5.0);
        near(m.timeline_end, 5.9);
    }

    #[test]
    fn a_phrase_nobody_says_like_that_offers_the_nearest_words() {
        let text = "Something we've never done. It is transported in special railcars. We've \
            got 25 of them, and we don't stop. The outcomes were good.";
        let words: Vec<(&str, f64, f64)> = text
            .split_whitespace()
            .enumerate()
            .map(|(i, word)| (word, i as f64, i as f64 + 0.8))
            .collect();
        let t = tr(&words);
        let p = project(&[("a", 0.0, 60.0)]);
        let near = |phrase: &str| -> Vec<(String, usize)> {
            assert!(t.find_phrase(&p, phrase).unwrap().is_empty(), "{phrase:?}");
            let found = t.near_phrase(&p, phrase);
            found.iter().map(|m| (m.said(), m.occurrence)).collect()
        };
        for (wanted, said) in [
            ("we have never done", "we've never done"),
            ("special rail cars", "special railcars"),
            (
                "We\u{2019}ve got twenty five of them",
                "We've got 25 of them",
            ),
            ("we do not stop", "we don't stop"),
            ("it's transported", "It is transported"),
            ("the outcome were good", "The outcomes were good"),
            ("transportet in special", "transported in special"),
        ] {
            assert_eq!(near(wanted).first(), Some(&(said.into(), 1)), "{wanted:?}");
        }
        // Both places, each with the number that cuts it.
        let both: Vec<(String, usize)> = vec![("we've".into(), 1), ("We've".into(), 2)];
        assert_eq!(near("we have"), both);
        assert!(near("a recipe for apple pie").is_empty());
        assert!(near("so").is_empty(), "too short to guess");

        // Studio's search falls back to them; cutting asks for the spoken words.
        let rows = t.speech_index(&p).search("rail cars").unwrap();
        assert!(rows.len() == 1 && rows[0].near);
        let mut cut = p.clone();
        let error = t
            .cut_phrase(&mut cut, "special rail cars", None)
            .unwrap_err();
        assert!(
            error.to_string().contains("\"special railcars\" at 8.000s"),
            "{error}"
        );
        assert_eq!(cut, p);
        t.cut_phrase(&mut cut, "special railcars", Some(1)).unwrap();
        assert!(cut.duration() < p.duration());
    }

    #[test]
    fn ambiguous_phrase_changes_nothing_and_occurrence_picks_one() {
        let mut p = project(&[("a", 0.0, 20.0)]);
        let t = so_yes();
        let before = p.clone();
        let err = t
            .cut_phrase(&mut p, "so yes", None)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("2 times") && err.contains("occurrence"),
            "{err}"
        );
        assert_eq!(p, before);
        assert!(t.cut_phrase(&mut p, "so yes", Some(3)).is_err());
        assert!(t.cut_phrase(&mut p, "so yes", Some(0)).is_err());
        assert!(t.cut_phrase(&mut p, "nothing here", None).is_err());
        assert_eq!(p, before);

        let cut = t.cut_phrase(&mut p, "so yes", Some(2)).unwrap();
        near(cut.cut.timeline_start, 3.0);
        near(p.duration(), 20.0 - 0.8);
        let left = t.find_phrase(&p, "so yes").unwrap();
        assert_eq!(left.len(), 1);
        near(left[0].timeline_start, 1.0);
        assert_eq!(left[0].words[0].id, "w0");
        // A single match needs no occurrence.
        t.cut_phrase(&mut p, "so yes", None).unwrap();
        near(p.duration(), 20.0 - 1.6);
        p.validate().unwrap();
    }

    #[test]
    fn overlapping_matches_are_all_listed_and_need_an_occurrence() {
        let mut p = project(&[("a", 0.0, 20.0)]);
        let t = tr(&[("go", 1.0, 1.2), ("go", 1.3, 1.5), ("go", 1.6, 1.8)]);
        assert_eq!(t.find_phrase(&p, "go go").unwrap().len(), 2);
        assert!(t.cut_phrase(&mut p, "go go", None).is_err());
        let cut = t.cut_phrase(&mut p, "go go", Some(2)).unwrap();
        near(cut.cut.timeline_start, 1.3);
        near(p.duration(), 20.0 - 0.5);
        // The recorded op replays on a fresh project to the same result.
        let mut q = project(&[("a", 0.0, 20.0)]);
        crate::ops::apply(&mut q, &cut.op).unwrap();
        assert_eq!(p, q);
    }

    #[test]
    fn speed_and_source_offset_map_to_the_timeline() {
        let mut p = project(&[("a", 4.0, 5.0)]);
        crate::ops::apply(
            &mut p,
            &Op::Patch {
                item: "clip-1".into(),
                patch: serde_json::json!({"speed": 2.0}),
            },
        )
        .unwrap();
        let t = tr(&[
            ("before", 1.0, 1.4),
            ("alpha", 6.0, 6.4),
            ("beta", 6.5, 7.0),
            ("after", 20.0, 20.4),
        ]);
        assert_eq!(t.placed_words(&p).len(), 2);
        let m = &t.find_phrase(&p, "alpha beta").unwrap()[0];
        near(m.source_start, 6.0);
        near(m.source_end, 7.0);
        near(m.timeline_start, 1.0);
        near(m.timeline_end, 1.5);
        t.cut_phrase(&mut p, "alpha beta", None).unwrap();
        near(p.duration(), 4.5);
    }

    #[test]
    fn repeated_source_clips_are_separate_occurrences() {
        let mut p = project(&[("a", 0.0, 4.0), ("a", 0.0, 4.0)]);
        let t = tr(&[("so", 1.0, 1.3), ("yes", 1.4, 1.8)]);
        let found = t.find_phrase(&p, "so yes").unwrap();
        assert_eq!(found.len(), 2);
        near(found[0].timeline_start, 1.0);
        near(found[1].timeline_start, 5.0);
        near(found[1].source_start, 1.0);
        t.cut_phrase(&mut p, "so yes", Some(2)).unwrap();
        near(p.main().items[0].duration, 4.0);
        assert_eq!(t.find_phrase(&p, "so yes").unwrap().len(), 1);
        near(p.duration(), 8.0 - 0.8);
    }

    #[test]
    fn browsing_and_search_agree_on_precise_replayed_ranges_and_unordered_words() {
        let p = project(&[("a", 2.0, 2.0), ("a", 2.0, 2.0)]);
        let t = tr(&[
            ("discard", 0.0, 0.3),
            ("Wait,", 2.12345, 2.3),
            ("—", 2.35, 2.4),
            ("what?", 2.45, 2.98765),
            ("Later.", 3.7, 4.0),
        ]);
        let index = t.speech_index(&p);
        let lines = index.search("").unwrap();
        assert_eq!(
            lines.iter().map(|r| r.words.clone()).collect::<Vec<_>>(),
            [1..4, 4..5, 1..4, 4..5]
        );
        let hits = index.search("WAIT WHAT").unwrap();
        assert_eq!(hits[1].words, lines[2].words);
        assert_eq!(hits[1].context, 1..5);
        near(hits[1].from, 2.12345);
        near(hits[1].to, 2.98765);
        let mut edit = p.clone();
        let cut = t.cut_phrase(&mut edit, "wait what", Some(2)).unwrap();
        assert_eq!(
            cut.op,
            Op::CutRange {
                from: hits[1].from,
                to: hits[1].to
            }
        );
        assert_eq!(t.speech_index(&edit).search("wait what").unwrap().len(), 1);

        let unordered = tr(&[("late", 7.0, 7.3), ("early", 2.0, 2.2)]);
        let hits = unordered.speech_index(&p).search("early").unwrap();
        assert_eq!(hits.len(), 2);
        near(hits[1].from, 2.0);
    }

    #[test]
    fn phrases_cross_cuts_but_not_removed_words_or_other_footage() {
        // A cut between two neighbouring words keeps the phrase intact.
        let mut p = project(&[("a", 0.0, 20.0)]);
        crate::ops::apply(&mut p, &Op::CutRange { from: 2.0, to: 3.0 }).unwrap();
        let t = tr(&[("so", 1.5, 1.9), ("yes", 3.2, 3.6)]);
        let m = &t.find_phrase(&p, "so yes").unwrap()[0];
        near(m.timeline_start, 1.5);
        near(m.timeline_end, 2.6);
        t.cut_phrase(&mut p, "so yes", None).unwrap();
        near(p.duration(), 19.0 - 1.1);

        // A word removed between them means the viewer never hears the phrase.
        let mut p = project(&[("a", 0.0, 20.0)]);
        crate::ops::apply(&mut p, &Op::CutRange { from: 2.0, to: 3.0 }).unwrap();
        let t = tr(&[("so", 1.5, 1.9), ("um", 2.4, 2.7), ("yes", 3.2, 3.6)]);
        let before = p.clone();
        assert!(t.find_phrase(&p, "so yes").unwrap().is_empty());
        assert!(t.cut_phrase(&mut p, "so yes", None).is_err());
        assert_eq!(p, before);

        // Footage from another asset between the two words breaks the phrase.
        let q = project(&[("a", 0.0, 4.0), ("b", 0.0, 2.0), ("a", 4.0, 4.0)]);
        let t = tr(&[("so", 3.5, 3.9), ("yes", 4.1, 4.5)]);
        assert!(t.find_phrase(&q, "so yes").unwrap().is_empty());
        // Two touching clips of the same footage do not.
        let q = project(&[("a", 0.0, 4.0), ("a", 4.0, 4.0)]);
        assert_eq!(t.find_phrase(&q, "so yes").unwrap().len(), 1);
        // Replayed footage is not one phrase: "yes" at the end of a clip then "so" at its start.
        let q = project(&[("a", 0.0, 4.0), ("a", 0.0, 4.0)]);
        let t = tr(&[("so", 0.5, 0.9), ("yes", 3.0, 3.5)]);
        assert!(t.find_phrase(&q, "yes so").unwrap().is_empty());
    }
}
