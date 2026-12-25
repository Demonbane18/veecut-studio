//! Highlight moments for short clips: self-contained transcript windows that open strong.

use std::collections::HashMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::clean_token;
use super::lines::{Line, Talk, begins_unsure, ended, headline, stands_alone, untied};
use crate::transcript::{Sentence, Transcript, TranscriptWord};

/// A candidate clip, in source seconds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Highlight {
    pub start: f64,
    pub end: f64,
    /// 0 to 1; higher is better.
    pub score: f32,
    /// The opening sentence, shortened.
    pub title: String,
    /// What made it score, in plain words.
    pub reason: String,
}

const CLAIMS: &[&str] = &[
    "never", "always", "best", "worst", "secret", "mistake", "mistakes", "biggest", "nobody",
    "everyone", "stop", "truth", "why", "how", "here's", "most", "only", "every", "wrong", "need",
    "must",
];
const NUMBER_WORDS: &[&str] = &[
    "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "hundred",
    "thousand", "million", "billion", "half", "double",
];

/// Slivers shorter than one 30 fps frame are dropped by the clip laydown.
const FRAME: f64 = 1.0 / 30.0;

/// The best clips between `min_len` and `max_len` seconds, best first, not overlapping: `count`
/// of them, or fewer when no more make sense by themselves. Length is the source time inside
/// `keep` (a `plan_cuts` keep list), not the raw span.
///
/// A clip opens with a whole sentence that needs nothing before it: not the answer to a question
/// that is left out, no "Did it?", nothing that points back. A question may lead in. It ends with
/// a sentence, best where the thought ends: before a silence, a new question or somebody's "yeah".
/// Beside that a strong first sentence counts (a question, a number, a bold claim, talking to
/// "you"), the video's topic words, lively delivery, one topic and a length around 40 seconds. A
/// story told twice is in one clip, once.
///
/// `said` are the moments a clip has to have one of (see [`Transcript::about`]); without any, every
/// part may become a clip.
pub fn highlights(
    transcript: &Transcript,
    keep: &[(f64, f64)],
    min_len: f64,
    max_len: f64,
    count: usize,
    said: &[(f64, f64)],
) -> Vec<Highlight> {
    /// What each time the topic comes up adds to a score, for as many as [`OFTEN`].
    const TOPIC: f64 = 0.1;
    const OFTEN: usize = 4;
    let talk = Talk::new(transcript);
    let lines = &talk.lines;
    let words = &transcript.words;
    if lines.is_empty() || count == 0 {
        return Vec::new();
    }
    let span = (words[words.len() - 1].end - words[0].start).max(1e-6);
    let mean_rate = words.len() as f64 / span;
    let told = talk.told_twice();
    let breaks = talk.breaks();
    let holds = |clip: &Highlight, part: (f64, f64)| clip.start < part.1 && clip.end > part.0;

    let mut candidates = Vec::new();
    // Without a single line that stands alone, any whole one has to do.
    for strict in [true, false] {
        for (i, first) in lines.iter().enumerate() {
            let alone = stands_alone(&first.sentence.text);
            let whole = i == 0 || lines[i - 1].ends();
            if !whole
                || strict && (alone == 0.0 || talk.answers(i))
                || aborted_restart(
                    words,
                    lines.get(i + 1).map(|l| &l.sentence),
                    &first.sentence,
                )
            {
                continue;
            }
            let hook = hook(&first.sentence.text);
            let start = first.sentence.start;
            let mut apart: f64 = 0.0;
            for (k, last) in lines.iter().enumerate().skip(i) {
                // A second question right after the first asks the same.
                if k > i + 1 || k == i + 1 && !last.asks() {
                    apart = apart.max(breaks[k]);
                }
                let end = last.sentence.end;
                let kept = kept_len(keep, start, end);
                if kept > max_len {
                    break;
                }
                if kept + 1e-6 < min_len
                    || strict && (!last.ends() || last.begins_to_ask() || last.reacts())
                {
                    continue;
                }
                let heard = |&&(from, to): &&(f64, f64)| {
                    from >= start && to <= end && kept_len(keep, from, to) > (to - from) / 2.0
                };
                let topical = said.iter().filter(heard).count();
                if topical == 0 && !said.is_empty() {
                    continue;
                }
                let inside = &lines[i..=k];
                let topics = || inside.iter().flat_map(|line| &line.topics);
                let known = topics()
                    .filter(|topic| talk.lines_with[**topic] >= 2)
                    .count();
                let density = known as f64 / topics().count().max(1) as f64;
                let window = &words[first.sentence.first..last.sentence.end_word];
                let rate = window.len() as f64 / kept.max(1e-6);
                let shouts = window.iter().filter(|w| w.text.ends_with('!')).count() as f64;
                let energy = ((rate / mean_rate - 0.7) / 0.6 + 0.1 * shouts).clamp(0.0, 1.0);
                let mut score = 0.2 * hook.0
                    + 0.24 * alone
                    + 0.24 * talk.begins(k + 1)
                    + 0.22 * talk.begins(i)
                    + 0.12 * density
                    + TOPIC * topical.min(OFTEN) as f64
                    + 0.05 * energy
                    - 0.004 * (kept - 38.0).abs()
                    - 0.3 * apart;
                let mut clip = Highlight {
                    start,
                    end,
                    score: 0.0,
                    title: headline(&first.sentence.text, 60),
                    reason: String::new(),
                };
                if told
                    .iter()
                    .any(|t| holds(&clip, t.first) && holds(&clip, t.again))
                {
                    score -= 0.4;
                }
                if inside.iter().any(|line| line.says_goodbye()) {
                    score -= 0.3;
                }
                if last.turns() {
                    score -= 0.08;
                }
                // "The room is different." is only how the answer begins.
                if k > i + 1 && talk.answers(k) && end - last.sentence.start < 5.0 {
                    score -= 0.15;
                }
                let mut reason = hook.1.clone();
                if density >= 0.5 {
                    reason.push("about the topic");
                }
                if energy >= 0.6 {
                    reason.push("lively delivery");
                }
                clip.score = score.clamp(0.0, 1.0) as f32;
                clip.reason = if reason.is_empty() {
                    "makes sense alone".into()
                } else {
                    reason.join("; ")
                };
                candidates.push(clip);
            }
        }
        if !candidates.is_empty() {
            break;
        }
    }
    candidates.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then(a.start.total_cmp(&b.start))
    });
    let mut out: Vec<Highlight> = Vec::new();
    for c in candidates {
        if out.len() == count {
            break;
        }
        let same = |h: &Highlight| {
            holds(&c, (h.start, h.end))
                || told.iter().any(|t| {
                    holds(&c, t.first) && holds(h, t.again)
                        || holds(&c, t.again) && holds(h, t.first)
                })
        };
        if !out.iter().any(same) {
            out.push(c);
        }
    }
    out
}

/// What one sentence is worth on its own.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Strength {
    /// 0 to 1; higher is better.
    pub score: f64,
    /// How much happens in it, 0 to 1: a step to do, or what comes of one.
    pub step: f64,
    /// It points at what was said before it ("That is why..."), so it needs the sentence before it.
    pub follows: bool,
    /// It makes sense without the sentence before it, and more with it: "And we click Save."
    pub joins: bool,
    /// "I am..." and then something else.
    pub breaks_off: bool,
    /// It asks something, also when the speech model missed that.
    pub asks: bool,
    /// It asks something, leads up to a question or announces what comes, so it needs the sentence
    /// after it.
    pub leads: bool,
    /// How much something new begins with it, 0 to 1. A cut hurts little there.
    pub begins: f64,
    /// It only tries the line: "How do you hear me?"
    pub calls: bool,
    /// It only reacts: "Yeah, absolutely."
    pub reacts: bool,
    /// The first word of the last sentence before it that names what it points at ("that map").
    pub names: Option<usize>,
}

/// How much each of `sentences`, the whole ones of `transcript`, gives a viewer, by the same signs
/// [`highlights`] looks for: a strong opening and the video's topic words.
pub fn strengths(transcript: &Transcript, sentences: &[Sentence]) -> Vec<Strength> {
    let talk = Talk::new(transcript);
    let mut named: HashMap<String, usize> = HashMap::new();
    let mut at = 0;
    sentences
        .iter()
        .map(|sentence| {
            while at + 1 < talk.lines.len() && talk.lines[at].sentence.end_word <= sentence.first {
                at += 1;
            }
            let line = &talk.lines[at];
            let known = |topic: &&usize| talk.lines_with[**topic] >= 2;
            let topical = line.topics.iter().filter(known).count();
            let density = topical as f64 / line.topics.len().max(1) as f64;
            let next = talk.lines.get(at + 1);
            let leads_up = || line.speaks_to_you() && next.is_some_and(Line::begins_to_ask);
            let names = line.points_at().filter_map(|word| named.get(&word)).max();
            let names = names.copied();
            named.extend(line.stems().map(|word| (word, sentence.first)));
            // Where VeeCut had to find the sentences itself, this may be the middle of one.
            let before = sentence.first.checked_sub(1);
            let unsure = before.is_some_and(|word| !ended(&transcript.words[word].text));
            Strength {
                score: (0.6 * hook(&sentence.text).0 + 0.4 * density) * (1.0 - line.wavers()),
                step: line.step().min(1.0),
                follows: stands_alone(&untied(&sentence.text)) == 0.0
                    || line.asks_about_that()
                    || line.asks_or()
                    || line.is_one_of_them(),
                joins: line.goes_on() || line.is_brief() || unsure && begins_unsure(&sentence.text),
                breaks_off: line.breaks_off(),
                asks: line.begins_to_ask(),
                leads: line.asks() || line.announces() || leads_up(),
                begins: talk.begins(at),
                calls: line.calls(),
                reacts: line.reacts(),
                names,
            }
        })
        .collect()
}

/// How well a first sentence works as a hook, 0 to 1, with the reasons.
fn hook(sentence: &str) -> (f64, Vec<&'static str>) {
    let tokens: Vec<String> = sentence.split_whitespace().map(clean_token).collect();
    let has = |list: &[&str]| tokens.iter().any(|t| list.contains(&t.as_str()));
    let mut score = 0.0;
    let mut why = Vec::new();
    if sentence.trim_end().ends_with('?') {
        score += 0.35;
        why.push("opens with a question");
    }
    if tokens.iter().any(|t| t.chars().any(|c| c.is_ascii_digit())) || has(NUMBER_WORDS) {
        score += 0.25;
        why.push("opens with a number");
    }
    if has(&["you", "your", "you're", "you'll", "ikaw", "kayo", "mo"]) {
        score += 0.2;
        why.push("talks to the viewer");
    }
    if has(CLAIMS) {
        score += 0.25;
        why.push("bold claim");
    }
    (f64::min(score, 1.0), why)
}

fn kept_len(keep: &[(f64, f64)], start: f64, end: f64) -> f64 {
    keep[keep.partition_point(|(_, b)| *b <= start)..]
        .iter()
        .take_while(|(a, _)| *a < end)
        .map(|(a, b)| b.min(end) - a.max(start))
        .filter(|kept| *kept > FRAME)
        .sum()
}

/// A short sentence the speaker immediately restarts with the same opening words, in a longer
/// take. A clause that merely starts with "And", a pause split, or a repeated line is not one.
fn aborted_restart(words: &[TranscriptWord], next: Option<&Sentence>, s: &Sentence) -> bool {
    let Some(next) = next else {
        return false;
    };
    if s.end_word - s.first > 6 || s.end - s.start > 6.0 || next.start - s.end > 3.0 {
        return false;
    }
    let opening = |s: &Sentence| -> Vec<String> {
        let words = words[s.first..s.end_word].iter();
        let words = words.map(|w| clean_token(&w.text));
        words.filter(|t| !t.is_empty()).take(2).collect()
    };
    let a = opening(s);
    // The aborted take is shorter than the restart; equal lines are repetition, not a false start.
    a.len() == 2 && a == opening(next) && next.end_word - next.first > s.end_word - s.first
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::TranscriptWord;

    #[test]
    fn strong_openings_win_and_windows_do_not_overlap() {
        let text = "And then we went home. It was late. Why do 90% of creators quit in year one? \
                    Creators quit because growth feels slow. Growth comes from posting every week. \
                    So that was the day. We ate dinner.";
        let words: Vec<TranscriptWord> = text
            .split_whitespace()
            .enumerate()
            .map(|(i, w)| TranscriptWord {
                text: w.into(),
                start: i as f64 * 0.4,
                end: i as f64 * 0.4 + 0.3,
                confidence: None,
            })
            .collect();
        let t = Transcript {
            asset: "a".into(),
            provider: "test".into(),
            language: None,
            duration: 20.0,
            words,
        };
        let found = highlights(&t, &[(0.0, 20.0)], 3.0, 8.0, 2, &[]);
        assert_eq!(found.len(), 2);
        assert!(found[0].title.starts_with("Why do 90%"), "{found:?}");
        assert!(found[0].end <= found[1].start || found[1].end <= found[0].start);
    }

    fn words_of(text: &str) -> Transcript {
        let words: Vec<TranscriptWord> = text
            .split_whitespace()
            .enumerate()
            .map(|(i, w)| TranscriptWord {
                text: w.into(),
                start: i as f64 * 0.4,
                end: i as f64 * 0.4 + 0.15,
                confidence: None,
            })
            .collect();
        let duration = words.last().map_or(0.0, |w| w.end);
        Transcript {
            asset: "a".into(),
            provider: "test".into(),
            language: None,
            duration,
            words,
        }
    }

    /// Two people in a control room, as a speech model wrote it down.
    const FIRESIDE: &str = "The feeling of being in a launch control center is the same for me \
        every single time. I wonder if they are going to vibrate when you do Artemis. Did it? \
        They did. Yeah, absolutely. Well, that was one of the exciting things for me, because I \
        wanted to feel that floor shake. You know, one of the things here in the firing room that \
        some folks don't know is that when the vehicle lifts off the windows will rattle. And \
        during Artemis I was standing here and I was watching the ascent profile and the \
        milestones. And you hear the windows start to shake and then the floor began to vibrate \
        beneath my feet. It was something incredible, something incredible. Yeah, it's a great \
        experience to have. How did you decide to become an engineer and to be in this firing \
        room? No, I was definitely an oddity. I saw a rocket launch because I went to school here \
        and my dad worked for the Army. After reading about that my interest was there for good.";

    #[test]
    fn a_clip_makes_sense_to_somebody_who_saw_nothing_else() {
        let t = words_of(FIRESIDE);
        let found = highlights(&t, &[(0.0, t.duration)], 8.0, 32.0, 9, &[]);
        assert!(found.len() >= 2, "{found:?}");
        let said = |clip: &Highlight| -> String {
            let words = t.words.iter();
            let words = words.filter(|w| w.start >= clip.start && w.end <= clip.end);
            words.map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ")
        };
        for clip in &found {
            let said = said(clip);
            for lost in [
                "Did it?",
                "They did.",
                "Yeah",
                "Well, that",
                "And",
                "It was",
                "No,",
                "I saw",
            ] {
                assert!(!said.starts_with(lost), "opens on {lost}: {said}");
            }
            for open in ["?", "They did.", "absolutely.", "milestones."] {
                assert!(!said.ends_with(open), "stops before the point: {said}");
            }
        }
        // The story of the floor goes on to what it was like, and a question comes with its answer.
        let said: Vec<String> = found.iter().map(said).collect();
        let ends = |start: &str, end: &str| {
            said.iter()
                .any(|s| s.starts_with(start) && s.ends_with(end))
        };
        assert!(
            ends("You know, one of the things", "something incredible."),
            "{said:#?}"
        );
        assert!(ends("How did you decide", "for good."), "{said:#?}");
    }

    #[test]
    fn window_starts_at_the_sentence_not_inside_a_false_start() {
        let t = words_of(
            "We have done, we just, we do two positions of the spacecraft. \
             We spin the spacecraft and learn its inertia. \
             We repeat that measurement before we go down.",
        );
        let keep = vec![(0.0, t.duration)];
        let found = highlights(&t, &keep, 1.0, 30.0, 1, &[]);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(
            found[0].title.starts_with("We have done"),
            "window left the sentence start: {found:?}"
        );
        assert!(found[0].start < 0.05, "{found:?}");
    }

    #[test]
    fn clips_about_a_topic_are_those_in_which_it_is_said() {
        let talk = "Why do 90% of you never stop here? Creators always win big. \
                    We looked at the map. Navigation takes us down slowly. \
                    The food was good. We ate dinner late. \
                    Then came the descents. They were long and dark.";
        let t = words_of(talk);
        let keep = [(0.0, t.duration)];
        let titles = |topic: Option<&str>| -> Vec<String> {
            let said = topic.map_or(Vec::new(), |topic| t.about(topic).unwrap());
            let found = highlights(&t, &keep, 2.0, 5.0, 3, &said);
            found.into_iter().map(|clip| clip.title).collect()
        };
        assert!(titles(None)[0].starts_with("Why do 90%"));
        let clips = titles(Some("navigation and descent"));
        assert_eq!(clips.len(), 2, "{clips:?}");
        assert!(
            clips.iter().all(|clip| !clip.starts_with("Why")),
            "{clips:?}"
        );
        // A word that was cut out is in no clip.
        let map = t.about("Navigation").unwrap();
        let without = [(0.0, map[0].0), (map[0].1, t.duration)];
        assert!(highlights(&t, &without, 2.0, 5.0, 3, &map).is_empty());
        assert!(t.about("rockets").is_err() && t.about(" , ").is_err());
    }

    #[test]
    fn window_extends_until_kept_time_meets_the_floor() {
        let t = words_of(&"Creators can learn. ".repeat(50));
        let keep: Vec<_> = t.words.iter().map(|w| (w.start, w.end)).collect();
        let found = highlights(&t, &keep, 20.0, 60.0, 1, &[]);
        assert_eq!(found.len(), 1, "{found:?}");
        let kept: f64 = keep
            .iter()
            .map(|(a, b)| (b.min(found[0].end) - a.max(found[0].start)).max(0.0))
            .sum();
        assert!(
            (20.0..=60.0).contains(&kept),
            "kept {kept} from {:.2}-{:.2}",
            found[0].start,
            found[0].end
        );
    }

    #[test]
    fn pause_split_does_not_drop_the_sentence_head() {
        // Dale clip 2: whisper paused 0.82 s after "was", so "around 100 grams" looks
        // like its own sentence. The window must still start at "And".
        let raw = [
            ("And", 371.92, 372.52),
            ("the", 372.62, 373.06),
            ("estimate", 373.06, 373.36),
            ("that", 373.46, 373.60),
            ("came", 373.72, 373.92),
            ("in", 373.92, 374.16),
            ("after", 374.26, 374.37),
            ("match", 374.37, 374.48),
            ("point", 374.62, 374.86),
            ("rehearsal", 375.00, 375.46),
            ("from", 375.58, 375.79),
            ("the", 375.79, 375.94),
            ("science", 376.06, 376.34),
            ("team", 376.52, 376.78),
            ("was", 377.28, 378.02),
            ("around", 378.84, 379.54),
            ("100", 379.54, 380.06),
            ("grams.", 380.06, 380.38),
        ];
        let words: Vec<TranscriptWord> = raw
            .iter()
            .map(|&(text, start, end)| TranscriptWord {
                text: text.into(),
                start,
                end,
                confidence: None,
            })
            .collect();
        let t = Transcript {
            asset: "a".into(),
            provider: "test".into(),
            language: None,
            duration: 380.38,
            words,
        };
        let found = highlights(&t, &[(371.92, 380.38)], 1.0, 30.0, 1, &[]);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(
            found[0].title.starts_with("And"),
            "started mid-sentence: {found:?}"
        );
        assert!(found[0].start <= 371.92 + 0.01, "{found:?}");
        assert!(found[0].end >= 380.0, "dropped the rest: {found:?}");
    }
}
