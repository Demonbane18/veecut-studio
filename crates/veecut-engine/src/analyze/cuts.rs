//! Cut decisions for talking footage: dead air, long pauses, fillers, stutters, retakes and false
//! starts.
//!
//! The rules and numbers are Herk Edit Kit's `cut-silences` and `cut-mistakes` skills (Nate Herk,
//! MIT) as used by free247editor (riecodes, MIT), reimplemented here. On top of them the audio
//! confirms every pause, so cuts land in real quiet even when transcript times are a little off.

use std::collections::HashSet;
use std::ops::Range;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::apart::hangs;
use super::lines::{Talk, Told};
use super::{
    clean_token, ends_sentence, levels, quiet_runs, speaking_time, threshold_from, window_len,
};
use crate::transcript::{Transcript, TranscriptWord};

/// Silence kept before the first word (Herk Edit Kit: 0.22 s).
const HEAD_PAD: f64 = 0.22;
/// Silence kept after the last word (Herk Edit Kit: 0.34 s).
const TAIL_PAD: f64 = 0.34;
/// Keep ranges shorter than this are dropped (Herk Edit Kit: 0.04 s).
const MIN_KEEP: f64 = 0.04;
/// Cuts shorter than this are not worth a splice.
const MIN_CUT: f64 = 0.02;
/// A piece shorter than this is a flicker nobody can follow.
pub const MIN_PIECE: f64 = 0.4;
/// Nobody says a word faster than this, so shorter times are wrong.
const MIN_WORD: f64 = 0.05;
/// Quiet shorter than this is a consonant, not a pause.
const MIN_QUIET: f64 = 0.04;
/// At this level an encoded source is effectively silent, well below ordinary room tone.
const DIGITAL_SILENCE_DB: f32 = -90.0;
const MIN_DIGITAL_SILENCE: f64 = 0.10;
/// A filler is only removed with at least this much quiet on each side.
const FILLER_QUIET: f64 = 0.1;
/// How far quiet in the audio may sit from a transcript word edge and still belong to that gap.
const TOLERANCE: f64 = 0.05;
/// How far a pause found in the audio may reach past the transcript's word edges.
const SLACK: f64 = 0.15;
/// Sound this long between two words is something to hear, though nobody talks: a street, a song, a
/// line the transcript missed.
const MIN_SOUND: f64 = 1.0;
/// Such a sound goes on through moments of quiet shorter than this.
const DIP: f64 = 0.15;
/// A high-confidence retake is cut on its own only when the later take starts within this many
/// seconds; further apart it may be a callback, so it goes to review.
const RETAKE_GAP: f64 = 12.0;
/// How far ahead a later take is still worth comparing. The marked span is never this gap.
const RETAKE_LOOK: f64 = 75.0;
/// A review or cut covers one repeated sentence or one near segment, not the speech between takes.
const RETAKE_SPAN: f64 = 16.0;
/// Shorter lines said twice in a row can be meant ("You can do this. You can do this.").
const AGAIN_WORDS: usize = 5;
/// Nobody starts a line over without a breath, or speaks faster than this per word. A speech model
/// stuck on one phrase writes it again and again with neither.
const AGAIN_PAUSE: f64 = 0.2;
const FASTEST_WORD: f64 = 0.12;

const FILLERS: &[&str] = &[
    "um", "umm", "uhm", "uh", "uhh", "erm", "er", "err", "ah", "ahh", "hmm", "hm", "mm", "mmm",
    "ano", "eh",
];
/// Doubled words that are usually deliberate ("very very", "no no"), so they go to review.
const DOUBLING: &[&str] = &[
    "very", "really", "no", "never", "bye", "ha", "haha", "more", "again", "yeah",
];
/// Nobody stresses these, so said twice in a row they are a stutter, also with a comma between: "the,
/// the, the milestones". "Is" is not here: "what it is, is a boat".
const SMALL: &[&str] = &[
    "a", "an", "the", "and", "or", "of", "to", "in", "on", "at", "for", "with", "from", "by",
    "was", "were", "are", "i", "i'm", "we", "we're", "he", "she", "it", "it's", "they", "they're",
    "you", "my", "our", "your", "their", "that", "that's", "there's", "if", "as", "ang", "ng",
    "sa", "na", "mga", "ay", "yung",
];
/// Herk Edit Kit's stop words for retake signatures.
const STOP: &[&str] = &[
    "a", "an", "and", "are", "as", "at", "be", "but", "by", "for", "from", "i", "if", "in", "is",
    "it", "of", "on", "or", "so", "that", "this", "to", "was", "we", "with", "you", "your", "they",
    "their", "there", "what", "when", "where", "why", "how", "like", "um", "uh",
];

/// How hard `plan_cuts` trims.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct CutSettings {
    /// Pauses shorter than this stay. 0.55 s keeps a natural rhythm; 0.2 s gives the tight reel style.
    pub min_silence: f64,
    /// Silence always kept after a word's end before a cut, so the last consonant decays
    /// (transcripts end words 40-80 ms early).
    pub pad: f64,
    /// Remove um, uh, erm, er, ah, hmm and Tagalog ano/eh when they stand alone between pauses.
    pub remove_fillers: bool,
    /// Remove stutters, retakes and false starts. Only high-confidence ones are cut; the others
    /// come back as removals flagged for review.
    pub remove_retakes: bool,
    /// A whole answer given again right after, in other words, is cut too and the second one stays.
    /// Without this it only comes back flagged for review: it can be a minute of the video.
    pub remove_told_twice: bool,
    /// Between words, sound that lasts a second or more stays, and only the quiet beside it goes. In
    /// a raw take that is a truck or a chair; in an edit it is there to be heard.
    pub keep_sounds: bool,
}

impl Default for CutSettings {
    fn default() -> Self {
        Self::natural()
    }
}

impl CutSettings {
    /// Herk Edit Kit's default: pauses under 0.55 s stay, which removes about 15-20% of a raw take.
    pub fn natural() -> Self {
        CutSettings {
            min_silence: 0.55,
            pad: 0.08,
            remove_fillers: true,
            remove_retakes: true,
            remove_told_twice: false,
            keep_sounds: false,
        }
    }

    /// The tight reel style: every pause over 0.2 s comes down to a breath.
    pub fn tight() -> Self {
        CutSettings {
            min_silence: 0.2,
            ..Self::natural()
        }
    }
}

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum CutReason {
    /// Dead air at the ends, or a pause trimmed down to a breath.
    Silence,
    /// A standalone um, uh or similar.
    Filler,
    /// The same word twice in a row ("the the").
    Stutter,
    /// A short opening abandoned and restarted.
    FalseStart,
    /// A line said again; the last take stays.
    Retake,
}

/// A stretch of source taken out, or proposed for review.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Removal {
    pub start: f64,
    pub end: f64,
    pub reason: CutReason,
    /// The words removed; empty for silence.
    pub text: String,
    /// Only a suggestion: `keep` still contains this range. Medium and low confidence stutters,
    /// retakes and false starts come back this way for an agent or the user to decide.
    #[serde(default)]
    pub review: bool,
    /// Why, in plain words.
    #[serde(default)]
    pub note: String,
    /// When the same is said again, for a line or a whole answer said twice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub again: Option<f64>,
}

/// What to keep of a source, in source seconds, and what was taken out.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CutPlan {
    pub keep: Vec<(f64, f64)>,
    /// Applied removals and review suggestions, in time order.
    pub removed: Vec<Removal>,
}

impl CutPlan {
    /// What `keep` plays of `from..to`, for a clip made from part of the source.
    pub fn keep_within(&self, from: f64, to: f64) -> Vec<(f64, f64)> {
        let mut cuts: Vec<Removal> = self
            .removed
            .iter()
            .filter(|r| !r.review && r.start < to && r.end > from)
            .cloned()
            .collect();
        for cut in &mut cuts {
            (cut.start, cut.end) = (cut.start.max(from), cut.end.min(to));
        }
        lengthen(&mut cuts, from, to);
        pieces(&cuts, from, to)
    }
}

/// What is left of `from..to` between `cuts`.
fn pieces(cuts: &[Removal], from: f64, to: f64) -> Vec<(f64, f64)> {
    let mut keep = Vec::new();
    let mut cursor = from;
    for cut in cuts {
        keep.push((cursor, cut.start));
        cursor = cursor.max(cut.end);
    }
    keep.push((cursor, to));
    keep.retain(|(a, b)| b - a >= MIN_KEEP);
    keep
}

/// Gives a piece under [`MIN_PIECE`] some of the pause after it, then of the one before it. A
/// pause that would have next to nothing left to cut stays whole, and joins the pieces around
/// it. Mistakes stay cut; between two of them a piece can stay short.
fn lengthen(cuts: &mut Vec<Removal>, from: f64, to: f64) {
    const WORTH_CUTTING: f64 = 0.1;
    let mut i = 0;
    while i <= cuts.len() {
        let start = if i == 0 { from } else { cuts[i - 1].end };
        let end = cuts.get(i).map_or(to, |cut| cut.start);
        let mut missing = MIN_PIECE - (end - start);
        if missing <= 1e-9 || end - start < MIN_KEEP {
            i += 1;
            continue;
        }
        let mut joined = false;
        for (side, after) in [(Some(i), true), (i.checked_sub(1), false)] {
            let Some(k) = side.filter(|&k| missing > 1e-9 && k < cuts.len()) else {
                continue;
            };
            let cut = &mut cuts[k];
            if cut.reason != CutReason::Silence && cut.reason != CutReason::Filler {
                continue;
            }
            let length = cut.end - cut.start;
            // A filler comes back whole or not at all.
            if length - missing < WORTH_CUTTING || cut.reason == CutReason::Filler {
                cuts.remove(k);
                joined = true;
                if !after {
                    i -= 1;
                }
                break;
            }
            if after {
                cut.start += missing;
            } else {
                cut.end -= missing;
            }
            missing = 0.0;
        }
        if !joined {
            i += 1;
        }
    }
}

/// Plans the cuts for one source. `pcm` is the source's mono audio from time 0 (16 kHz is
/// plenty); with no usable audio, transcript times are trusted as they are.
///
/// Pauses longer than `min_silence` come down to a breath: 0.24 s after a pause of 2 s or more,
/// 0.20 s after a sentence, else 0.14 s, split 55% after the previous word and 45% before the
/// next. Dead air before the first word keeps 0.22 s, after the last 0.34 s. Cuts only fall in
/// pauses, never inside a phrase.
/// Digital silence between words can be removed even when the pause is too short for the pace
/// setting. The post-word pad still protects consonant tails.
///
/// Word times nobody could say are not trusted: the sound around those words stays. No piece is
/// shorter than [`MIN_PIECE`], unless a mistake was cut on both sides of it.
pub fn plan_cuts(
    transcript: &Transcript,
    pcm: &[f32],
    sample_rate: u32,
    settings: &CutSettings,
) -> CutPlan {
    let mut words: Vec<&TranscriptWord> = transcript
        .words
        .iter()
        .filter(|w| !w.text.trim().is_empty() && w.start.is_finite() && w.end >= w.start)
        .collect();
    words.sort_by(|a, b| a.start.total_cmp(&b.start));
    let audio = if sample_rate > 0 {
        pcm.len() as f64 / sample_rate as f64
    } else {
        0.0
    };
    let duration = transcript
        .duration
        .max(audio)
        .max(words.last().map_or(0.0, |w| w.end));
    let (quiet, digital_silence) = if sample_rate == 0 || pcm.is_empty() || words.is_empty() {
        (None, Vec::new())
    } else {
        let n = window_len(sample_rate);
        let hop = n as f64 / sample_rate as f64;
        let db = levels(pcm, n);
        (
            audio_quiet(&words, &db, hop),
            quiet_runs(&db, hop, DIGITAL_SILENCE_DB, MIN_DIGITAL_SILENCE),
        )
    };
    let told = if settings.remove_retakes {
        Talk::new(transcript).told_twice()
    } else {
        Vec::new()
    };
    let spans = spans(&words);
    let mut until = f64::NEG_INFINITY;
    let ends = spans.iter().map(|&(_, end)| {
        until = until.max(end);
        until
    });
    Planner {
        ends: ends.collect(),
        spans,
        words,
        duration,
        settings,
        quiet,
        digital_silence,
        told,
    }
    .plan()
}

/// Quiet stretches of the audio, or None when there is no real pause anywhere in it (a music
/// bed or a loud room), in which case transcript gaps are trusted instead.
fn audio_quiet(words: &[&TranscriptWord], db: &[f32], hop: f64) -> Option<Vec<(f64, f64)>> {
    let speech: Vec<f32> = words
        .iter()
        .flat_map(|w| {
            let end = ((w.end / hop).ceil() as usize).min(db.len());
            ((w.start / hop) as usize).min(end)..end
        })
        .map(|i| db[i])
        .collect();
    let runs = quiet_runs(db, hop, threshold_from(speech), MIN_QUIET);
    runs.iter()
        .any(|(a, b)| b - a >= FILLER_QUIET)
        .then_some(runs)
}

/// The time each word keeps. A word of a few hundredths of a second has a wrong time, and often a
/// whole sentence of them follows each other. Their sound is near but nobody knows on which side,
/// so such a run keeps the time it takes to say on both, up to the words around it.
fn spans(words: &[&TranscriptWord]) -> Vec<(f64, f64)> {
    let wrong = |w: &TranscriptWord| {
        w.end - w.start < MIN_WORD - 1e-9 || w.end - w.start < speaking_time(&w.text) / 2.0
    };
    let mut spans: Vec<_> = words.iter().map(|w| (w.start, w.end)).collect();
    let mut first = 0;
    while first < words.len() {
        let mut end = first;
        while end < words.len()
            && wrong(words[end])
            && (end == first || words[end].start - words[end - 1].end < MIN_WORD)
        {
            end += 1;
        }
        if end == first {
            first += 1;
            continue;
        }
        let (from, to) = (words[first].start, words[end - 1].end);
        let need: f64 = words[first..end]
            .iter()
            .map(|w| speaking_time(&w.text))
            .sum();
        let missing = (need - (to - from)).max(0.0);
        let before = first.checked_sub(1).map_or(0.0, |i| spans[i].1);
        let after = words.get(end).map_or(f64::INFINITY, |w| w.start);
        spans[first].0 = (from - missing).max(before).min(from);
        spans[end - 1].1 = (to + missing).min(after).max(to);
        first = end;
    }
    spans
}

struct Mistake {
    words: Range<usize>,
    reason: CutReason,
    score: f64,
    sure: bool,
    note: String,
    again: Option<f64>,
}

struct Planner<'a> {
    words: Vec<&'a TranscriptWord>,
    /// The time each word keeps, see [`spans`].
    spans: Vec<(f64, f64)>,
    /// When each word and all before it have ended. Two people can talk at once.
    ends: Vec<f64>,
    duration: f64,
    settings: &'a CutSettings,
    quiet: Option<Vec<(f64, f64)>>,
    digital_silence: Vec<(f64, f64)>,
    told: Vec<Told>,
}

impl Planner<'_> {
    fn plan(&self) -> CutPlan {
        let w = &self.words;
        if w.is_empty() {
            let keep = if self.duration > 0.0 {
                vec![(0.0, self.duration)]
            } else {
                Vec::new()
            };
            return CutPlan {
                keep,
                removed: Vec::new(),
            };
        }
        let tokens: Vec<String> = w.iter().map(|x| clean_token(&x.text)).collect();
        let mut reason: Vec<Option<CutReason>> = vec![None; w.len()];
        let mut applied = Vec::new();
        let mut suggested = Vec::new();
        if self.settings.remove_retakes {
            let mut found = mistakes(w, &tokens);
            found.extend(self.told_twice());
            found.sort_by(|a, b| b.score.total_cmp(&a.score));
            for m in found {
                if m.sure {
                    for r in &mut reason[m.words.clone()] {
                        r.get_or_insert(m.reason);
                    }
                    applied.push(m);
                } else {
                    suggested.push(m);
                }
            }
        }
        if self.settings.remove_fillers {
            for i in 0..w.len() {
                if reason[i].is_none()
                    && FILLERS.contains(&tokens[i].as_str())
                    && self.quiet_around(i)
                {
                    reason[i] = Some(CutReason::Filler);
                }
            }
        }

        // One cut between each pair of kept words (and at both ends).
        let kept: Vec<usize> = (0..w.len()).filter(|&i| reason[i].is_none()).collect();
        let prevs = std::iter::once(None).chain(kept.iter().copied().map(Some));
        let nexts = kept.iter().copied().map(Some).chain(std::iter::once(None));
        let mut removed = Vec::new();
        let mut speech_end = 0.0_f64;
        for (p, n) in prevs.zip(nexts) {
            let range = p.map_or(0, |i| i + 1)..n.unwrap_or(w.len());
            // An earlier word can extend beyond the previous one when timestamps overlap.
            for &(_, end) in &self.spans[p.unwrap_or(0)..range.end] {
                speech_end = speech_end.max(end);
            }
            if range.is_empty() && self.settings.keep_sounds {
                let sounds = self.sounds(p.map_or(0.0, |i| self.ends[i]), n);
                if !sounds.is_empty() {
                    removed.extend(self.beside(p, &sounds, n));
                    continue;
                }
            }
            let digital = if range.is_empty()
                && p.is_some()
                && let Some(i) = n
            {
                self.digital_cut(speech_end, self.spans[i].0)
            } else {
                None
            };
            let region = self.region(p, range.clone(), n);
            let Some((start, end, pause)) = digital
                .into_iter()
                .chain(region)
                .max_by(|a, b| (a.1 - a.0).total_cmp(&(b.1 - b.0)))
            else {
                continue;
            };
            let why = range
                .clone()
                .filter_map(|i| reason[i])
                .max()
                .unwrap_or(CutReason::Silence);
            let wrong = || applied.iter().filter(|m| range.contains(&m.words.start));
            let note = match why {
                CutReason::Silence if p.is_none() => "dead air before the first word".to_string(),
                CutReason::Silence if n.is_none() => "dead air after the last word".to_string(),
                CutReason::Silence => format!("pause of {pause:.2} s trimmed to a breath"),
                CutReason::Filler => "filler with silence on both sides".to_string(),
                _ => wrong()
                    .map(|m| m.note.as_str())
                    .collect::<Vec<_>>()
                    .join("; "),
            };
            removed.push(Removal {
                start,
                end,
                reason: why,
                again: wrong().find_map(|m| m.again),
                text: self.text(range),
                review: false,
                note,
            });
        }

        lengthen(&mut removed, 0.0, self.duration);
        let keep = pieces(&removed, 0.0, self.duration);

        // Suggestions, strongest first, skipping any already cut or overlapping a stronger one.
        let mut taken: Vec<Range<usize>> = Vec::new();
        for m in suggested {
            let r = m.words.clone();
            if r.clone().all(|i| reason[i].is_some())
                || taken.iter().any(|t| t.start < r.end && r.start < t.end)
            {
                continue;
            }
            let p = r.start.checked_sub(1);
            let n = (r.end < w.len()).then_some(r.end);
            if let Some((start, end, _)) = self.region(p, r.clone(), n) {
                removed.push(Removal {
                    start,
                    end,
                    reason: m.reason,
                    text: self.text(r.clone()),
                    review: true,
                    note: m.note,
                    again: m.again,
                });
                taken.push(r);
            }
        }
        removed.sort_by(|a, b| a.start.total_cmp(&b.start));
        CutPlan { keep, removed }
    }

    /// Whole answers given twice, the first one of each.
    fn told_twice(&self) -> impl Iterator<Item = Mistake> + '_ {
        let before = |t: f64| self.words.partition_point(|word| word.start < t - 1e-6);
        self.told.iter().map(move |told| Mistake {
            words: before(told.first.0)..before(told.first.1).max(before(told.first.0) + 1),
            reason: CutReason::Retake,
            // Ahead of the single lines inside it.
            score: 1.0 + told.score,
            sure: told.sure && self.settings.remove_told_twice,
            note: "told again in other words".into(),
            again: Some(told.again.0),
        })
    }

    /// What is heard for [`MIN_SOUND`] or longer from `lo` to word `n`, when the audio tells.
    fn sounds(&self, lo: f64, n: Option<usize>) -> Vec<(f64, f64)> {
        let hi = n.map_or(self.duration, |i| self.spans[i].0);
        let Some(quiet) = self.quiet.as_ref().filter(|_| hi - lo >= MIN_SOUND) else {
            return Vec::new();
        };
        let mut sounds: Vec<(f64, f64)> = Vec::new();
        let mut from = lo;
        let first = quiet.partition_point(|(_, end)| *end <= lo);
        let inside = quiet[first..].iter().take_while(|(start, _)| *start < hi);
        for &(start, end) in inside.chain([&(hi, hi)]) {
            match sounds.last_mut() {
                Some(last) if from - last.1 < DIP => last.1 = start,
                _ if start > from => sounds.push((from, start)),
                _ => {}
            }
            from = end;
        }
        sounds.retain(|(start, end)| end - start >= MIN_SOUND);
        sounds
    }

    /// The cuts between word `p`, the `sounds` after it and word `n`: each quiet stretch comes down
    /// to a breath, like any pause.
    fn beside(&self, p: Option<usize>, sounds: &[(f64, f64)], n: Option<usize>) -> Vec<Removal> {
        let starts =
            std::iter::once(p.map(|i| self.ends[i])).chain(sounds.iter().map(|s| Some(s.1)));
        let ends = (sounds.iter().map(|s| Some(s.0))).chain([n.map(|i| self.spans[i].0)]);
        (starts.zip(ends))
            .filter_map(|(after, before)| {
                let (lo, hi) = (after.unwrap_or(0.0), before.unwrap_or(self.duration));
                let pause = hi - lo;
                if after.is_some() && before.is_some() && pause < self.settings.min_silence {
                    return None;
                }
                let breath: f64 = if pause >= 2.0 { 0.24 } else { 0.20 };
                let start = after.map_or(0.0, |t| t + (0.55 * breath).max(self.settings.pad));
                let end = before.map_or(self.duration, |t| t - 0.45 * breath);
                (end - start >= MIN_CUT).then(|| Removal {
                    start,
                    end,
                    reason: CutReason::Silence,
                    text: String::new(),
                    review: false,
                    note: format!("{pause:.2} s of quiet beside a sound trimmed to a breath"),
                    again: None,
                })
            })
            .collect()
    }

    fn text(&self, range: Range<usize>) -> String {
        self.words[range]
            .iter()
            .map(|w| w.text.trim())
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Cut only one continuous stretch of digital silence, never any sound between runs.
    fn digital_cut(&self, lo: f64, hi: f64) -> Option<(f64, f64, f64)> {
        let from = lo + self.settings.pad;
        let runs = &self.digital_silence;
        runs[runs.partition_point(|&(_, end)| end <= from)..]
            .iter()
            .take_while(|&&(start, _)| start < hi)
            .map(|&(start, end)| (start.max(from), end.min(hi)))
            .filter(|&(start, end)| end - start >= MIN_CUT)
            .max_by(|a, b| (a.1 - a.0).total_cmp(&(b.1 - b.0)))
            .map(|(start, end)| (start, end, hi - lo))
    }

    /// Quiet stretches of at least `min_len` seconds that belong to the transcript gap
    /// `lo..hi`, trimmed to at most `SLACK` past its edges. Without audio, the gap itself.
    fn quiet_near(&self, lo: f64, hi: f64, min_len: f64) -> Vec<(f64, f64)> {
        let Some(runs) = &self.quiet else {
            return if hi - lo >= min_len {
                vec![(lo, hi)]
            } else {
                Vec::new()
            };
        };
        runs.iter()
            .filter(|(a, b)| *b > lo - TOLERANCE && *a < hi + TOLERANCE)
            .map(|(a, b)| (a.max(lo - SLACK), b.min(hi + SLACK)))
            .filter(|(a, b)| b - a >= min_len - 1e-9)
            .collect()
    }

    /// A filler counts as standalone with quiet before and after it (or a file edge).
    fn quiet_around(&self, i: usize) -> bool {
        let w = &self.spans;
        let before = i == 0 || !self.quiet_near(w[i - 1].1, w[i].0, FILLER_QUIET).is_empty();
        let after =
            i + 1 == w.len() || !self.quiet_near(w[i].1, w[i + 1].0, FILLER_QUIET).is_empty();
        before && after
    }

    /// The cut between kept word `p` and kept word `n` (None at the file's ends) that removes the
    /// words in `removed` and brings the pause down to a breath: (start, end, pause length).
    fn region(
        &self,
        p: Option<usize>,
        removed: Range<usize>,
        n: Option<usize>,
    ) -> Option<(f64, f64, f64)> {
        let w = &self.spans;
        let lo = p.map_or(0.0, |i| self.ends[i]);
        let hi = n.map_or(self.duration, |i| w[i].0);
        let (left_hi, right_lo) = if removed.is_empty() {
            (hi, lo)
        } else {
            (w[removed.start].0, w[removed.end - 1].1)
        };
        let left = p.and_then(|_| self.quiet_near(lo, left_hi, MIN_QUIET).first().copied());
        let right = n.and_then(|_| self.quiet_near(right_lo, hi, MIN_QUIET).last().copied());
        let pause = match (left, right) {
            (Some(l), Some(r)) => r.1 - l.0,
            _ => hi - lo,
        };
        if removed.is_empty()
            && p.is_some()
            && n.is_some()
            && (left.is_none() || right.is_none() || pause < self.settings.min_silence)
        {
            return None;
        }
        let breath = if pause >= 2.0 {
            0.24
        } else if p.is_some_and(|i| ends_sentence(&self.words[i].text)) {
            0.20
        } else {
            0.14
        };
        let start = match p {
            None => 0.0,
            Some(i) => {
                let keep = if n.is_some() { 0.55 * breath } else { TAIL_PAD };
                // Removed words must go entirely, so the cut starts no later than their sound.
                let (from, limit) = match left {
                    Some((a, b)) => (a, if removed.is_empty() { f64::INFINITY } else { b }),
                    None => (lo, left_hi),
                };
                (from + keep)
                    .max(self.ends[i] + self.settings.pad)
                    .min(limit)
            }
        };
        let end = match n {
            None => self.duration,
            Some(_) => {
                let keep = if p.is_some() { 0.45 * breath } else { HEAD_PAD };
                let (to, limit) = match right {
                    Some((a, b)) => (
                        b,
                        if removed.is_empty() {
                            f64::NEG_INFINITY
                        } else {
                            a
                        },
                    ),
                    None => (hi, right_lo),
                };
                (to - keep).max(limit)
            }
        };
        // Quiet may be associated up to SLACK past the next word. Never cut into that word.
        let end = end.min(hi);
        (end - start >= MIN_CUT).then_some((start, end, pause))
    }
}

/// Stutters, retakes and false starts, by Herk Edit Kit's `cut-mistakes` rules.
fn mistakes(w: &[&TranscriptWord], tokens: &[String]) -> Vec<Mistake> {
    let mut out = Vec::new();
    for i in 1..w.len() {
        let (a, b) = (w[i - 1], w[i]);
        if !tokens[i].is_empty() && tokens[i - 1] == tokens[i] && b.start - a.end < 0.5 {
            let emphatic = (a.text.trim_end().ends_with([',', ';', '!', '.', '?', '…'])
                && !(a.text.trim_end().ends_with(',') && SMALL.contains(&tokens[i].as_str())))
                || DOUBLING.contains(&tokens[i].as_str());
            let note = if emphatic {
                format!(
                    "\"{} {}\" may be deliberate emphasis",
                    a.text.trim(),
                    b.text.trim()
                )
            } else {
                format!("stutter: repeated \"{}\"", tokens[i])
            };
            out.push(Mistake {
                words: i - 1..i,
                reason: CutReason::Stutter,
                score: 1.0,
                sure: !emphatic,
                note,
                again: None,
            });
        }
        // "with the with the launch team"
        for size in 2..=3 {
            let Some(first) = (i + 1).checked_sub(2 * size) else {
                break;
            };
            let second = first + size;
            let small = tokens[first..second]
                .iter()
                .all(|word| SMALL.contains(&word.as_str()));
            let doubled = tokens[first..second] == tokens[second..=i]
                && tokens[first..second]
                    .iter()
                    .any(|word| *word != tokens[first]);
            if small && doubled && w[second].start - w[second - 1].end < 0.5 {
                out.push(Mistake {
                    words: first..second,
                    reason: CutReason::Stutter,
                    score: 1.0,
                    sure: !ends_sentence(&w[second - 1].text),
                    note: format!("stutter: repeated \"{}\"", tokens[first..second].join(" ")),
                    again: None,
                });
            }
        }
    }
    for take in sentence_ranges(w, &(0..w.len())) {
        if let Some(again) = said_again(w, tokens, &take) {
            let gap = w[again].start - w[take.end - 1].end;
            push_retake(&mut out, w, take, (again, gap), 1.0, true, false);
        }
    }
    let segments = segments(w);
    let sigs: Vec<Vec<String>> = segments.iter().map(|s| signature(&w[s.clone()])).collect();
    for i in 0..segments.len() {
        for j in i + 1..segments.len() {
            let (si, sj) = (&segments[i], &segments[j]);
            let gap = w[sj.start].start - w[si.end - 1].end;
            if gap > RETAKE_LOOK {
                break;
            }
            let score = jaccard(&sigs[i], &sigs[j]);
            // A shared tail ("web browser") is not an opening. Only a prefix of the
            // content words counts, and the abandoned take must not be the longer one.
            let prefix = opening_prefix(&sigs[i], &sigs[j]);
            let prefix_restart = prefix >= 2 && sigs[i].len() <= sigs[j].len();
            let repeated = repeated_sentences(w, si, sj);
            if !repeated.is_empty() {
                for (range, again) in repeated {
                    // A line that comes back a third time, with other things in between, is meant.
                    let retake = prefix_restart && score >= 0.45 && gap <= RETAKE_GAP;
                    let line = &tokens[range.clone()];
                    let times = tokens.windows(line.len()).filter(|said| *said == line);
                    if !retake && times.count() > 2 {
                        continue;
                    }
                    push_retake(
                        &mut out,
                        w,
                        range,
                        (again, gap),
                        score,
                        prefix_restart,
                        false,
                    );
                }
                continue;
            }
            // Far overlap with no repeated sentence is shared vocabulary, not a retake.
            // A trailing phrase in common is not a retake even when the takes are close.
            if gap > RETAKE_GAP || !prefix_restart {
                continue;
            }
            // A prefix restart is a strong hint, so the looser same-opening threshold applies.
            if score < 0.24 {
                continue;
            }
            let span = w[si.end - 1].end - w[si.start].start;
            if span <= RETAKE_SPAN {
                push_retake(&mut out, w, si.clone(), (sj.start, gap), score, true, true);
            }
        }
    }
    out.extend(stops_open(w, tokens));
    out
}

/// "Let's" at the end of a recording that stops in the middle of a sentence, with the applause
/// after it.
fn stops_open(w: &[&TranscriptWord], tokens: &[String]) -> Option<Mistake> {
    const FEW: usize = 2;
    let first = w.iter().rposition(|word| ends_sentence(&word.text))? + 1;
    let open = first < w.len() && w.len() - first <= FEW && hangs(tokens.last()?);
    open.then(|| Mistake {
        words: first..w.len(),
        reason: CutReason::FalseStart,
        score: 1.0,
        sure: true,
        note: "the recording stops in the middle of a sentence".into(),
        again: None,
    })
}

fn push_retake(
    out: &mut Vec<Mistake>,
    w: &[&TranscriptWord],
    range: Range<usize>,
    // The word it starts again with, and the seconds in between.
    (again, gap): (usize, f64),
    score: f64,
    same_opening: bool,
    allow_false_start: bool,
) {
    if range.is_empty() {
        return;
    }
    let span = w[range.end - 1].end - w[range.start].start;
    if span > RETAKE_SPAN {
        return;
    }
    let false_start = allow_false_start && same_opening && span < 6.0 && gap <= RETAKE_GAP;
    let level = if score >= 0.45 {
        "high"
    } else if score >= 0.34 {
        "medium"
    } else {
        "low"
    };
    let phrase: Vec<&str> = w[range.clone()]
        .iter()
        .take(8)
        .map(|x| x.text.trim())
        .collect();
    out.push(Mistake {
        words: range,
        reason: if false_start {
            CutReason::FalseStart
        } else {
            CutReason::Retake
        },
        score,
        sure: same_opening && score >= 0.45 && gap <= RETAKE_GAP,
        note: format!(
            "{} ({level} confidence, similarity {score:.2}{}); repeated phrase \"{}\"",
            if false_start { "false start" } else { "retake" },
            if same_opening { ", same opening" } else { "" },
            phrase.join(" "),
        ),
        again: Some(w[again].start),
    });
}

/// Where the words of `take` start again, when they are said again straight after it with nothing
/// but fillers in between. The segments below can hide that: they compare everything said between
/// two long pauses, and a retake is often only part of it.
fn said_again(w: &[&TranscriptWord], tokens: &[String], take: &Range<usize>) -> Option<usize> {
    let spoken = |range: Range<usize>| {
        range.filter(|&i| !tokens[i].is_empty() && !FILLERS.contains(&tokens[i].as_str()))
    };
    let first: Vec<usize> = spoken(take.clone()).collect();
    let again: Vec<usize> = spoken(take.end..w.len()).take(first.len()).collect();
    let same = first.len() >= AGAIN_WORDS
        && again.len() == first.len()
        && first
            .iter()
            .zip(&again)
            .all(|(&a, &b)| tokens[a] == tokens[b]);
    let spoken_at_speaking_pace = |words: &[usize]| {
        let (from, to) = (w[words[0]].start, w[words[words.len() - 1]].end);
        to - from >= FASTEST_WORD * words.len() as f64
    };
    (same
        && w[again[0]].start - w[take.end - 1].end >= AGAIN_PAUSE
        && spoken_at_speaking_pace(&first)
        && spoken_at_speaking_pace(&again))
    .then(|| again[0])
}

/// Sentences inside `earlier` whose words occur, in order, inside `later`, and the word they start
/// again with.
fn repeated_sentences(
    w: &[&TranscriptWord],
    earlier: &Range<usize>,
    later: &Range<usize>,
) -> Vec<(Range<usize>, usize)> {
    let hay = word_tokens(w, later.clone());
    sentence_ranges(w, earlier)
        .into_iter()
        .filter_map(|sentence| {
            let needle = word_tokens(w, sentence.clone());
            if needle.len() < 4 {
                return None;
            }
            let mut places = hay.windows(needle.len());
            let at = places.position(|words| words.iter().zip(&needle).all(|(a, b)| a.1 == b.1))?;
            Some((sentence, hay[at].0))
        })
        .collect()
}

fn sentence_ranges(w: &[&TranscriptWord], seg: &Range<usize>) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut start = seg.start;
    for i in seg.start..seg.end {
        let pause = i + 1 < seg.end && w[i + 1].start - w[i].end > 0.85;
        if ends_sentence(&w[i].text) || pause || i + 1 == seg.end {
            out.push(start..i + 1);
            start = i + 1;
        }
    }
    out
}

fn word_tokens(w: &[&TranscriptWord], range: Range<usize>) -> Vec<(usize, String)> {
    let words = range.map(|i| (i, clean_token(&w[i].text)));
    words.filter(|(_, word)| !word.is_empty()).collect()
}

/// Herk Edit Kit's segments: break on a pause over 0.85 s, at a sentence end once the segment is
/// 7.5 s long, or at 16 s.
fn segments(w: &[&TranscriptWord]) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut start = 0;
    for i in 1..w.len() {
        let gap = w[i].start - w[i - 1].end;
        let elapsed = w[i].end - w[start].start;
        if gap > 0.85 || (ends_sentence(&w[i - 1].text) && elapsed >= 7.5) || elapsed >= 16.0 {
            out.push(start..i);
            start = i;
        }
    }
    if !w.is_empty() {
        out.push(start..w.len());
    }
    out
}

/// Lowercase content words longer than two letters, first 18.
fn signature(words: &[&TranscriptWord]) -> Vec<String> {
    words
        .iter()
        .flat_map(|w| {
            w.text
                .to_lowercase()
                .split(|c: char| !(c.is_alphanumeric() || c == '$' || c == '%'))
                .filter(|t| t.chars().count() > 2 && !STOP.contains(t))
                .map(String::from)
                .collect::<Vec<_>>()
        })
        .take(18)
        .collect()
}

fn jaccard(a: &[String], b: &[String]) -> f64 {
    let a: HashSet<&str> = a.iter().map(String::as_str).collect();
    let b: HashSet<&str> = b.iter().map(String::as_str).collect();
    a.intersection(&b).count() as f64 / a.union(&b).count().max(1) as f64
}

/// How many content words the two signatures share from the start.
fn opening_prefix(a: &[String], b: &[String]) -> usize {
    a.iter().zip(b).take_while(|(x, y)| x == y).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: u32 = 16_000;

    /// A transcript plus audio: a tone inside every word, near-silence elsewhere.
    fn take(words: &[(&str, f64, f64)], duration: f64) -> (Transcript, Vec<f32>) {
        let mut pcm: Vec<f32> = (0..(duration * SR as f64) as usize)
            .map(|i| if i % 2 == 0 { 1e-4 } else { -1e-4 })
            .collect();
        for &(_, start, end) in words {
            for i in (start * SR as f64).round() as usize..(end * SR as f64).round() as usize {
                pcm[i] = 0.3 * (i as f32 * 220.0 * std::f32::consts::TAU / SR as f32).sin();
            }
        }
        let words = words
            .iter()
            .map(|&(text, start, end)| TranscriptWord {
                text: text.into(),
                start,
                end,
                confidence: None,
            })
            .collect();
        (
            Transcript {
                asset: "a".into(),
                provider: "test".into(),
                language: Some("en".into()),
                duration,
                words,
            },
            pcm,
        )
    }

    fn close(a: (f64, f64), b: (f64, f64)) -> bool {
        (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6
    }

    fn kept(plan: &CutPlan, from: f64, to: f64) -> bool {
        plan.keep.iter().any(|(a, b)| *a <= from && to <= *b)
    }

    fn cut(plan: &CutPlan, from: f64, to: f64) -> bool {
        plan.keep.iter().all(|(a, b)| *b <= from || to <= *a)
    }

    #[test]
    fn pauses_come_down_to_the_right_breath() {
        let (t, pcm) = take(
            &[
                ("Hello", 0.30, 0.70),
                ("there.", 0.75, 1.20),
                ("Next", 3.70, 4.10),
                ("one.", 4.15, 4.50),
                ("two", 5.50, 5.90),
                ("three", 6.30, 6.70),
                ("four.", 7.70, 8.10),
            ],
            9.0,
        );
        let plan = plan_cuts(&t, &pcm, SR, &CutSettings::natural());
        let got: Vec<(f64, f64)> = plan.removed.iter().map(|r| (r.start, r.end)).collect();
        let want = [
            (0.0, 0.08),                  // head pad 0.22
            (1.20 + 0.132, 3.70 - 0.108), // 2.5 s pause keeps 0.24
            (4.50 + 0.11, 5.50 - 0.09),   // after a sentence keeps 0.20
            (6.70 + 0.08, 7.70 - 0.063),  // 0.14 breath, but never closer than pad to a word end
            (8.10 + 0.34, 9.0),           // tail pad 0.34
        ];
        assert_eq!(got.len(), want.len(), "{got:?}");
        for (g, w) in got.iter().zip(want) {
            assert!(close(*g, w), "got {g:?}, want {w:?}");
        }
        assert!(
            plan.removed
                .iter()
                .all(|r| r.reason == CutReason::Silence && !r.review)
        );
        assert!(kept(&plan, 5.90, 6.30), "a 0.4 s pause stays");

        let tight = plan_cuts(&t, &pcm, SR, &CutSettings::tight());
        assert!(
            cut(&tight, 6.0, 6.2),
            "tight style trims the 0.4 s pause too"
        );
    }

    #[test]
    fn sound_without_talk_stays_in_a_finished_edit() {
        let words = [
            ("Look", 0.3, 0.7),
            ("here.", 0.75, 1.2),
            ("Nice.", 9.5, 9.9),
        ];
        let (t, mut pcm) = take(&words, 10.2);
        // A street from 3 to 8 seconds, much quieter than the voice.
        let street = &mut pcm[3 * SR as usize..8 * SR as usize];
        for (i, sample) in street.iter_mut().enumerate() {
            *sample = 0.05 * (i as f32 * 0.3).sin();
        }
        let raw = plan_cuts(&t, &pcm, SR, &CutSettings::natural());
        assert!(cut(&raw, 3.0, 8.0), "of a raw take only the talk is used");
        let settings = CutSettings {
            keep_sounds: true,
            ..CutSettings::natural()
        };
        let plan = plan_cuts(&t, &pcm, SR, &settings);
        assert!(kept(&plan, 3.05, 7.95), "{:?}", plan.removed);
        assert!(
            cut(&plan, 1.6, 2.6) && cut(&plan, 8.4, 9.2),
            "{:?}",
            plan.removed
        );
    }

    #[test]
    fn natural_pacing_removes_digital_holes_but_keeps_room_tone() {
        let (t, mut pcm) = take(
            &[
                ("Florida", 0.20, 0.60),
                ("by", 1.02, 1.32),
                ("train.", 1.72, 2.05),
                ("Today", 2.46, 2.83),
            ],
            3.0,
        );
        let holes = [(0.60, 1.02), (2.05, 2.46)];
        for (a, b) in holes.into_iter().chain([(2.54, 2.70)]) {
            pcm[(a * f64::from(SR)).round() as usize..(b * f64::from(SR)).round() as usize]
                .fill(0.0);
        }

        let plan = plan_cuts(&t, &pcm, SR, &CutSettings::natural());
        for (a, b) in holes {
            let remaining: f64 = plan
                .keep
                .iter()
                .map(|&(start, end)| (b.min(end) - a.max(start)).max(0.0))
                .sum();
            assert!(remaining < 0.10, "{remaining:.3}s of digital silence left");
            assert!(kept(&plan, a, a + 0.08), "word-end guard stays");
        }
        assert!(
            kept(&plan, 1.32, 1.72),
            "natural pause with room tone stays"
        );
        for word in &t.words {
            assert!(kept(&plan, word.start, word.end), "lost {}", word.text);
        }
    }

    #[test]
    fn fillers_go_only_with_silence_on_both_sides() {
        let (t, pcm) = take(
            &[
                ("So", 0.20, 0.50),
                ("um", 0.90, 1.20),
                ("we", 1.60, 1.90),
                ("go.", 1.95, 2.30),
                ("Then", 3.00, 3.30),
                ("uh", 3.60, 3.90),
                ("this", 3.90, 4.20),
                ("works.", 4.25, 4.60),
            ],
            5.0,
        );
        let plan = plan_cuts(&t, &pcm, SR, &CutSettings::natural());
        let filler = plan
            .removed
            .iter()
            .find(|r| r.reason == CutReason::Filler)
            .expect("um removed");
        assert_eq!(filler.text, "um");
        assert!(
            close((filler.start, filler.end), (0.58, 1.6 - 0.063)),
            "{filler:?}"
        );
        assert!(cut(&plan, 0.9, 1.2));
        assert!(
            kept(&plan, 3.0, 4.6),
            "uh runs straight into the next word, so it stays"
        );
    }

    #[test]
    fn a_recording_that_stops_in_the_middle_of_a_sentence_ends_before_it() {
        let end = |last: &str| {
            let words = [
                ("We", 0.3, 0.5),
                ("landed", 0.5, 1.0),
                ("there.", 1.0, 1.5),
                (last, 2.1, 2.6),
            ];
            let (t, mut pcm) = take(&words, 8.0);
            // Applause to the end.
            for (i, sample) in pcm[41_600..].iter_mut().enumerate() {
                *sample = if i % 3 == 0 { 0.2 } else { -0.1 };
            }
            plan_cuts(&t, &pcm, SR, &CutSettings::natural())
                .keep
                .last()
                .unwrap()
                .1
        };
        assert!((1.5..2.1).contains(&end("Let's")));
        assert!(end("Subscribe") > 2.6);
    }

    #[test]
    fn stutters_are_cut_and_emphasis_is_flagged() {
        let (t, pcm) = take(
            &[
                ("I", 0.20, 0.30),
                ("think", 0.30, 0.60),
                ("the", 0.65, 0.75),
                ("the", 0.85, 0.95),
                ("plan", 0.95, 1.30),
                ("works.", 1.35, 1.80),
                ("Never,", 2.00, 2.30),
                ("never", 2.40, 2.70),
                ("quit.", 2.75, 3.10),
            ],
            3.5,
        );
        let plan = plan_cuts(&t, &pcm, SR, &CutSettings::natural());
        let stutter = plan
            .removed
            .iter()
            .find(|r| r.reason == CutReason::Stutter && !r.review)
            .expect("stutter cut");
        assert!(
            stutter.start <= 0.65 && stutter.end >= 0.75 && stutter.end <= 0.85,
            "{stutter:?}"
        );
        assert!(cut(&plan, 0.65, 0.75) && kept(&plan, 0.85, 1.80));
        let flagged = plan
            .removed
            .iter()
            .find(|r| r.review)
            .expect("emphatic doubling flagged");
        assert_eq!(flagged.text, "Never,");
        assert!(kept(&plan, 2.0, 3.1));
    }

    fn sentence(words: &str, from: f64) -> Vec<(&str, f64, f64)> {
        words
            .split(' ')
            .enumerate()
            .map(|(i, w)| (w, from + i as f64 * 0.7, from + i as f64 * 0.7 + 0.5))
            .collect()
    }

    #[test]
    fn retakes_keep_the_last_take() {
        let line = "The new pricing starts next month for every team.";
        let mut words = sentence(line, 0.5);
        words.extend(sentence(line, 8.1));
        words.push(("Thanks.", 14.8, 15.2));
        let (t, pcm) = take(&words, 16.0);
        for audio in [&pcm[..], &[]] {
            let plan = plan_cuts(&t, audio, SR, &CutSettings::natural());
            let retake = plan
                .removed
                .iter()
                .find(|r| r.reason == CutReason::Retake)
                .expect("retake cut");
            assert!(
                !retake.review && retake.text.starts_with("The new pricing"),
                "{retake:?}"
            );
            assert!(cut(&plan, 0.5, 6.1), "first take gone: {:?}", plan.keep);
            assert!(
                kept(&plan, 8.1, 14.2) && kept(&plan, 14.8, 15.2),
                "last take stays: {:?}",
                plan.keep
            );
        }
    }

    #[test]
    fn a_line_said_again_straight_away_is_cut_whatever_is_around_it() {
        // No pause here reaches 0.85 s, so both takes sit in blocks with other speech.
        let mut words = sentence("Hi everyone welcome back.", 0.5);
        words.extend(sentence("First I record myself talking.", 3.6));
        words.push(("Um.", 7.3, 7.5));
        words.extend(sentence("First, I record myself talking.", 7.9));
        words.extend(sentence("Then I drop the file in.", 11.7));
        let (t, pcm) = take(&words, 17.0);
        let plan = plan_cuts(&t, &pcm, SR, &CutSettings::natural());
        assert!(cut(&plan, 3.6, 7.5), "first take and um: {:?}", plan.keep);
        assert!(kept(&plan, 0.5, 3.1) && kept(&plan, 7.9, 11.2) && kept(&plan, 11.7, 15.7));
        assert!(plan.removed.iter().all(|r| !r.review), "{:?}", plan.removed);

        // A short line said twice may be meant.
        let mut words = sentence("You can do this.", 0.5);
        words.extend(sentence("You can do this.", 3.6));
        let (t, pcm) = take(&words, 7.0);
        let plan = plan_cuts(&t, &pcm, SR, &CutSettings::natural());
        assert!(kept(&plan, 0.5, 3.1), "{:?}", plan.removed);
    }

    #[test]
    fn a_speech_model_stuck_on_one_phrase_does_not_cut_what_was_really_said() {
        // whisper.cpp wrote "Pwede mo siya i-close." 58 times over a minute of other speech.
        let phrase = ["Pwede", "mo", "naman", "siya", "i-close."];
        for (word, gap) in [(0.05, 0.3), (0.2, 0.0)] {
            let mut words = Vec::new();
            let mut at = 0.5;
            for _ in 0..12 {
                for text in phrase {
                    words.push((text, at, at + word));
                    at += word;
                }
                at += gap;
            }
            let (t, pcm) = take(&words, at + 1.0);
            let plan = plan_cuts(&t, &pcm, SR, &CutSettings::natural());
            let cuts: Vec<_> = plan
                .removed
                .iter()
                .filter(|r| !r.review && r.reason == CutReason::Retake)
                .collect();
            assert!(cuts.is_empty(), "{word} {gap}: {cuts:?}");
        }
    }

    #[test]
    fn medium_confidence_retakes_go_to_review() {
        let mut words = sentence("Alpha bravo charlie delta echo.", 0.5);
        words.extend(sentence("Alpha bravo charlie foxtrot golf hotel.", 5.0));
        let (t, pcm) = take(&words, 10.0);
        let plan = plan_cuts(&t, &pcm, SR, &CutSettings::natural());
        let flagged: Vec<&Removal> = plan.removed.iter().filter(|r| r.review).collect();
        assert_eq!(flagged.len(), 1, "{:?}", plan.removed);
        assert!(matches!(
            flagged[0].reason,
            CutReason::Retake | CutReason::FalseStart
        ));
        assert!(
            flagged[0].start <= 0.5 && flagged[0].end >= 3.3 && flagged[0].note.contains("medium")
        );
        assert!(
            kept(&plan, 0.5, 3.3),
            "not cut without review: {:?}",
            plan.keep
        );
    }

    #[test]
    fn retake_review_covers_only_the_repeated_sentence() {
        let repeated = "So the surface of Bennu was really unexpected.";
        let mut words = sentence("We can maintain our orbit.", 70.0);
        words.extend(sentence(repeated, 75.0));
        words.extend(sentence(
            "We had expected to find large areas of sand essentially a beach.",
            82.0,
        ));
        words.extend(sentence(
            "Finding a sample site was very difficult on that rocky surface.",
            95.0,
        ));
        words.extend(sentence(repeated, 140.0));
        words.extend(sentence(
            "We had expected sand but designed the head for a beach of pebbles.",
            148.0,
        ));
        let (t, pcm) = take(&words, 160.0);
        let plan = plan_cuts(&t, &pcm, SR, &CutSettings::natural());
        let retakes: Vec<_> = plan
            .removed
            .iter()
            .filter(|r| matches!(r.reason, CutReason::Retake | CutReason::FalseStart))
            .collect();
        assert!(!retakes.is_empty(), "repeated sentence should be flagged");
        for r in &retakes {
            assert!(
                r.end - r.start < 15.0,
                "span {:.1}s swallows unique speech: {r:?}",
                r.end - r.start
            );
            assert!(
                r.text.contains("surface of Bennu") && !r.text.contains("sample site"),
                "only the repeated sentence, got {}",
                r.text
            );
        }
        assert!(
            kept(&plan, 95.0, 102.0),
            "unique middle stays: {:?}",
            plan.keep
        );
    }

    #[test]
    fn shared_vocabulary_across_a_long_gap_is_not_a_retake() {
        let mut words = sentence(
            "NASA OSIRIS mission will help better answer this question about the asteroid surface.",
            29.0,
        );
        words.extend(sentence(
            "Radiation and heat on a small asteroid change its orbit over time.",
            40.0,
        ));
        words.extend(sentence(
            "Scientists hope the spacecraft data predicts how an asteroid drifts.",
            85.0,
        ));
        let (t, pcm) = take(&words, 100.0);
        let plan = plan_cuts(&t, &pcm, SR, &CutSettings::natural());
        let bad: Vec<_> = plan
            .removed
            .iter()
            .filter(|r| matches!(r.reason, CutReason::Retake | CutReason::FalseStart))
            .collect();
        assert!(
            bad.is_empty(),
            "shared topic words are not a retake: {bad:?}"
        );
    }

    #[test]
    fn a_quiet_recording_is_cut_like_a_loud_one() {
        let (t, pcm) = take(
            &[
                ("Hello", 0.50, 0.90),
                ("there.", 0.95, 1.50),
                ("Open", 4.00, 4.40),
                ("the", 4.45, 4.60),
                ("settings.", 4.65, 5.30),
            ],
            7.0,
        );
        let loud = plan_cuts(&t, &pcm, SR, &CutSettings::natural());
        // Speech at -47 dBFS in the same room.
        let room = |i: usize| if i.is_multiple_of(2) { 1e-4 } else { -1e-4 };
        let quiet: Vec<f32> = (pcm.iter().enumerate())
            .map(|(i, s)| s * 0.02 + room(i))
            .collect();
        let quiet = plan_cuts(&t, &quiet, SR, &CutSettings::natural());
        assert_eq!(quiet.keep, loud.keep);
        assert_eq!(quiet.keep.len(), 2);
    }

    /// Word times can be wrong: a speech model that lost its place puts a whole sentence into a
    /// few hundredths of a second.
    #[test]
    fn words_too_short_to_say_keep_the_sound_around_them() {
        let mut words = vec![("Welcome", 0.5, 0.9), ("back.", 0.95, 1.4)];
        let squeezed = ["create", "an", "account", "on", "Wikimedia", "Commons."];
        for (i, word) in squeezed.into_iter().enumerate() {
            let at = 5.0 + i as f64 * 0.01;
            words.push((word, at, at + 0.01));
        }
        words.push(("Then", 10.0, 10.3));
        let (t, _) = take(&words, 12.0);
        // They take about a second and a half to say, and nobody knows on which side of 5.0.
        let plan = plan_cuts(&t, &[], SR, &CutSettings::natural());
        assert!(kept(&plan, 4.0, 6.0), "{:?}", plan.keep);
        assert!(
            cut(&plan, 2.0, 3.0) && cut(&plan, 7.5, 9.5),
            "{:?}",
            plan.keep
        );
    }

    #[test]
    fn no_piece_is_too_short_to_follow() {
        let words = [
            ("Now", 1.00, 1.15),
            ("open", 2.20, 2.35),
            ("your", 2.95, 3.10),
            ("browser.", 6.00, 6.60),
            ("Go.", 12.00, 12.12),
        ];
        let (t, pcm) = take(&words, 20.0);
        for audio in [&pcm[..], &[]] {
            for settings in [CutSettings::natural(), CutSettings::tight()] {
                let plan = plan_cuts(&t, audio, SR, &settings);
                for (a, b) in &plan.keep {
                    assert!(b - a >= 0.4 - 1e-9, "{a:.3}..{b:.3} in {:?}", plan.keep);
                }
                for (word, a, b) in words {
                    assert!(kept(&plan, a, b), "{word}: {:?}", plan.keep);
                }
                // The pauses still go, and what goes is what the plan says goes.
                let gone: f64 = plan.removed.iter().map(|r| r.end - r.start).sum();
                let stays: f64 = plan.keep.iter().map(|(a, b)| b - a).sum();
                assert!((gone + stays - 20.0).abs() < 1e-6, "{:?}", plan.removed);
                assert!(cut(&plan, 4.0, 5.0) && cut(&plan, 8.0, 11.0) && stays < 4.5);
            }
        }
    }

    #[test]
    fn silence_cuts_stop_at_the_next_word() {
        let words = [
            ("Here", 1.00, 1.20),
            ("I", 2.00, 2.03),
            ("am", 2.03, 2.06),
            ("using", 2.06, 2.12),
        ];
        let (t, mut pcm) = take(&words, 3.0);
        // Transcript times sit early of the tone, so the quiet run runs through those words.
        let from = (1.20 * SR as f64) as usize;
        let late = (2.12 * SR as f64) as usize;
        for (i, s) in pcm[from..late].iter_mut().enumerate() {
            *s = if i % 2 == 0 { 1e-4 } else { -1e-4 };
        }
        for i in late..(2.40 * SR as f64) as usize {
            pcm[i] = 0.3 * (i as f32 * 220.0 * std::f32::consts::TAU / SR as f32).sin();
        }
        let plan = plan_cuts(&t, &pcm, SR, &CutSettings::natural());
        for r in plan.removed.iter().filter(|r| !r.review) {
            for w in &t.words {
                let overlaps = r.start < w.end - 1e-3 && r.end > w.start + 1e-3;
                assert!(!overlaps, "cut {r:?} overlaps {}", w.text);
            }
        }
        assert!(kept(&plan, 2.00, 2.12), "{:?}", plan.removed);
    }

    #[test]
    fn shared_trailing_phrase_is_not_a_false_start() {
        // Tutorial: "open your web browser." then "Here I am using Chrome web browser."
        // The shared tail must not auto-cut the first sentence.
        let words = [
            ("First,", 29.38, 29.50),
            ("open", 30.60, 30.66),
            ("your", 30.78, 30.80),
            ("web", 30.94, 30.98),
            ("browser.", 31.18, 31.24),
            ("Here", 33.64, 33.78),
            ("I", 33.96, 33.9625),
            ("am", 33.9625, 33.9675),
            ("using", 33.9675, 33.98),
            ("Chrome", 34.84, 34.872),
            ("web", 34.872, 34.888),
            ("browser.", 34.888, 34.92),
        ];
        let (t, pcm) = take(&words, 36.0);
        let plan = plan_cuts(&t, &pcm, SR, &CutSettings::natural());
        assert!(
            kept(&plan, 30.60, 31.24),
            "first sentence cut: {:?}",
            plan.removed
        );
        assert!(
            plan.removed
                .iter()
                .filter(|r| !r.review)
                .all(|r| { !(r.start < 31.24 && r.end > 30.60) }),
            "auto-cut overlaps the sentence: {:?}",
            plan.removed
        );
    }

    /// The words of `text` at a talking pace, with a breath after every sentence.
    fn talk(text: &str) -> Transcript {
        let mut t = 0.5;
        let words = text.split_whitespace().map(|word| {
            let start = t;
            t += 0.36;
            if word.ends_with(['.', '?']) {
                t += 0.4;
            }
            TranscriptWord {
                text: word.into(),
                start,
                end: start + 0.3,
                confidence: None,
            }
        });
        let words = words.collect();
        Transcript {
            asset: "a".into(),
            provider: "test".into(),
            language: Some("en".into()),
            duration: t + 1.0,
            words,
        }
    }

    const BEFORE: &str = "Firing a thruster makes a big difference to our orbit.";
    const TAKE_1: &str = "So the service of Bennu was really unexpected. We had expected to find \
        large large areas of sand, essentially a beach. As we got to Bennu we realized that we \
        were dealing with a rocky surface that was boulders everywhere. We have selected \
        Nightingale as our primary site for a number of reasons. There are some large boulders \
        around it, but we have an onboard hazard map capability. If the spacecraft looks to be \
        coming down onto a hazard, it will wave off at five meters and back safely away. So \
        although there are risks we're confident.";
    const TAKE_2: &str = "The surface of Bennu was really unexpected. We had expected to find \
        large areas of sand. In fact, we had designed to go to a beach. So the project did select \
        the Nightingale site. However, we have an onboard hazard map capability on the spacecraft. \
        So as we are descending, if the spacecraft discovers that it is coming down on a hazard, \
        it will do a wave off at the five meter point and safely back away.";
    const AFTER: &str = "OSIRIS-REx really needs to be autonomous out in deep space.";

    fn told_twice(text: &str, cut: bool) -> Vec<Removal> {
        let settings = CutSettings {
            remove_told_twice: cut,
            ..CutSettings::natural()
        };
        let plan = plan_cuts(&talk(text), &[], 0, &settings);
        let removed = plan.removed.into_iter();
        removed.filter(|r| r.reason == CutReason::Retake).collect()
    }

    #[test]
    fn an_answer_given_twice_in_other_words_is_found_and_the_second_one_stays() {
        let text = [BEFORE, TAKE_1, TAKE_2, AFTER].join(" ");
        let asked = told_twice(&text, true);
        let [cut] = &asked[..] else {
            panic!("{asked:?}");
        };
        assert!(!cut.review);
        assert!(cut.text.starts_with("So the service") && cut.text.ends_with("we're confident."));
        // The first cut only says so, with the time of both.
        let first = told_twice(&text, false);
        assert!(first[0].review && first[0].text == cut.text, "{first:?}");
        let t = talk(&text);
        let second = t.words.iter().rfind(|w| w.text == "The").unwrap().start;
        assert_eq!(first[0].again, Some(second));
    }

    #[test]
    fn what_is_said_again_on_purpose_stays() {
        let refrain = "This is a year of action. We land a rover on the far side. This is a year \
            of action. We test the biggest engine ever built. This is a year of action. We send \
            people around the moon. This is a year of action. Thank you.";
        assert_eq!(told_twice(refrain, true), []);
        // Steps of a tutorial that are alike, and people who come back to a word they like.
        let steps = "Now scroll down and click the save button. Type the name of your school in \
            the box. Then click show preview at the bottom. Add brackets around the name of the \
            town. Now scroll down and look at the page. Type the job of the person in the box. \
            Then click show preview and see the difference. Put the link behind the word doctor.";
        assert!(told_twice(steps, true).iter().all(|r| r.review));
        // Said again at the end of a talk, long after: maybe a retake, maybe the summary.
        let filler: String = (0..30)
            .map(|n| format!("Number{n} looks at topic{n} with instrument{n} near crater{n}. "))
            .collect();
        let far = [TAKE_1, &filler, TAKE_2].join(" ");
        let far = told_twice(&far, true);
        assert!(far.iter().all(|r| r.review), "{far:?}");
    }

    #[test]
    fn a_stutter_goes_also_with_commas_in_it() {
        let cut = |text: &str| -> Vec<(String, bool)> {
            let plan = plan_cuts(&talk(text), &[], 0, &CutSettings::natural());
            let removed = plan.removed.into_iter();
            let stutters = removed.filter(|r| r.reason == CutReason::Stutter);
            stutters.map(|r| (r.text, r.review)).collect()
        };
        assert_eq!(
            cut("I watched the, the, the ascent."),
            [("the, the,".into(), false)]
        );
        assert_eq!(
            cut("They interact with the with the launch team."),
            [("with the".into(), false)]
        );
        assert_eq!(cut("What it is, is a boat."), [("is,".into(), true)]);
    }
}
