//! Making an edit shorter: a talk by its weakest lines, a video that plays to music by its end.

use std::collections::{HashMap, HashSet};

use anyhow::{Result, bail};
use serde_json::json;

use super::cuts::{mistakes, settings, silences, with_gap};
use super::said::Said;
use super::timemap::{Change, Span, merged, moved, set_items};
use super::{Edit, Report, nothing, quote, seconds};
use crate::analyze::{self, CutSettings, Strength};
use crate::derive;
use crate::ops::{self, Op};
use crate::project::{
    AssetKind, AssetRole, CaptionMode, Item, ItemBody, Project, TextPreset, TrackKind, VideoKind,
};
use crate::recipes::{self, Breath, SLIVER};
use crate::transcript::Sentence;

/// Something that stays or goes whole when an edit gets shorter.
#[derive(Default)]
struct Unit {
    from: f64,
    to: f64,
    /// Seconds it takes once its pauses are cut.
    len: f64,
    /// How much a viewer gets out of a second of it, 0 to 1.
    worth: f64,
    /// Makes no sense without the one before it.
    follows: bool,
    /// Makes more sense with it.
    joins: bool,
    /// Promises the one after it: a question its answer.
    leads: bool,
    /// How much something new begins with it, 0 to 1. A cut before it hurts that much less.
    begins: f64,
    /// It says what the video is about, or asks it, so the video can begin with it.
    opens: bool,
    /// The video is not to be understood without it.
    stays: bool,
    /// When the question it belongs to begins, in a conversation.
    asked: Option<f64>,
    /// So far that question has no answer that says something.
    owes: bool,
    /// When it was last said what it points at.
    named: Option<f64>,
    /// One of a list that is counted out loud: "Second, …", "Pangalawa, …", "Tip 2".
    counted: bool,
}

/// Whether a line is one of a list that is counted out loud.
fn counts(text: &str) -> bool {
    const PLACES: &str = " first second third fourth fifth una pangalawa ikalawa pangatlo ikatlo \
        pang-apat ikaapat panlima ikalima ";
    const THINGS: &str = " tip step number rule reason mistake hakbang paraan ";
    const NUMBERS: &str = " one two three four five 1 2 3 4 5 isa dalawa tatlo apat lima ";
    let mut words = text.split_whitespace().map(|word| {
        let bare = word.trim_matches(|c: char| !c.is_alphanumeric());
        format!(" {} ", bare.to_lowercase())
    });
    let first = words.next().unwrap_or_default();
    PLACES.contains(&first)
        || THINGS.contains(&first) && words.next().is_some_and(|word| NUMBERS.contains(&word))
}

/// What it costs to leave something out, in the worth of seconds.
#[derive(Clone, Copy)]
struct Costs {
    /// A cut in the middle of a thought. Between two thoughts it is a quarter of that.
    cut: f64,
    /// Leaving out all of it in one go. Half of it costs a third as much.
    far: f64,
    /// Beginning with anything but the line that opens it.
    start: f64,
    /// Ending before the end.
    end: f64,
    /// A stretch of next to nothing between two cuts.
    short: f64,
}

impl Costs {
    /// Whole shots go one by one.
    const SHOTS: Costs = Costs {
        cut: 2.0,
        far: 0.0,
        start: 0.0,
        end: 0.0,
        short: 0.0,
    };

    /// A lesson in short still goes all the way from the first step to the result. A talk may dwell
    /// on its best part, and a conversation on its best answers.
    fn of(kind: VideoKind, target: f64) -> Self {
        let (cut, far, end, short) = match kind {
            VideoKind::Tutorial => (1.3, 1.6, 20.0, 2.5),
            VideoKind::Podcast => (2.0, 0.3, 5.0, 5.0),
            _ => (1.8, 0.6, 12.0, 5.0),
        };
        // In half a minute there is room for one thought.
        let room = (target / 120.0).clamp(0.2, 1.0);
        Costs {
            cut,
            far: far * target,
            start: 8.0 * room,
            end: end * room,
            short: short * room,
        }
    }
}

/// The lengths people ask for.
const LENGTHS: [f64; 5] = [90.0, 60.0, 45.0, 30.0, 15.0];
/// The file ends on a frame, and its sound a little later. An app that takes 60 seconds takes no
/// more, so the edit stays this much below what was asked.
const MARGIN: f64 = 0.05;

pub(super) fn next_length(now: f64) -> Option<f64> {
    LENGTHS.into_iter().find(|l| *l < now * 0.9)
}

pub(super) fn shorter(edit: &mut Edit) -> Result<Report> {
    let now = edit.length();
    let Some(target) = edit.values.seconds("length").or_else(|| next_length(now)) else {
        return nothing(format!("It is only {} long already.", seconds(now)));
    };
    if now <= target + 0.01 {
        return nothing(format!("It is already {} long.", seconds(now)));
    }
    // In a music video the song is the talk, whatever is sung.
    let song = recipes::music(&edit.p).is_some();
    let sung = song && edit.p.kind == VideoKind::MusicVideo;
    let said = if sung || recipes::speakers(&edit.p).is_empty() {
        None
    } else {
        match edit.said() {
            // Shots with only the wind in them are shots.
            Err(error) if error.is::<recipes::NobodySpeaks>() => None,
            said => Some(said?),
        }
    };
    let before = edit.p.clone();
    let spans = match &said {
        Some(said) if said.words.words.len() >= 8 => {
            let spans = shorter_talk(edit, said, target)?;
            clean(edit, said, spans)
        }
        _ if song => vec![Span::cut(musical_end(&edit.p, target), now)],
        _ => shorter_shots(edit, target)?,
    };
    edit.reshape(&spans, false)?;
    let after = edit.length();
    if song && said.is_none() {
        fade_away(edit)?;
    }
    if said.is_none() {
        retell(edit, &before)?;
    }
    if after > target || after < target * 0.92 {
        edit.warnings.push(format!(
            "{} is as close to {} as whole {} get.",
            seconds(after),
            seconds(target),
            if said.is_some() { "sentences" } else { "shots" }
        ));
    }
    // The titles have come in by then.
    edit.look_at = Some(0.5);
    Ok((format!("Made it {}", seconds(after)), None))
}

/// Sentences to drop so the strongest ones fill `target` seconds and no more, in the order they
/// were said.
fn shorter_talk(edit: &mut Edit, said: &Said, target: f64) -> Result<Vec<Span>> {
    let kind = edit.p.kind;
    let end = edit.length();
    // "Under 60" also reads as less than 60 once it is rounded to whole seconds.
    let most = target - (target * 0.01).clamp(MARGIN, 0.6);
    // Nobody misses a line that breaks off.
    let sentences = analyze::whole_sentences(&said.words);
    let strengths = analyze::strengths(&said.words, &sentences);
    let broken = sentences
        .iter()
        .zip(strengths)
        .filter(|(_, line)| line.breaks_off);
    let broken: Vec<(f64, f64)> = broken
        .map(|(sentence, _)| {
            let (from, to) = said.time(&(sentence.first..sentence.end_word));
            with_gap(&said.words.words, from, to, end)
        })
        .collect();
    let cut_with = |tight: bool| {
        let plan = edit.plan(
            said,
            &CutSettings {
                remove_fillers: true,
                remove_retakes: true,
                remove_told_twice: true,
                ..settings(kind, tight)
            },
        );
        let wrong: Vec<(f64, f64)> = (mistakes(&plan).0.iter())
            .map(|r| (r.start, r.end))
            .chain(broken.iter().copied())
            .flat_map(|(from, to)| said.voiced(from, to))
            .collect();
        (silences(&plan, said, &edit.p), wrong)
    };
    let (pauses, wrong) = cut_with(false);
    let without = merged(wrong.clone());
    let natural = merged([pauses.clone(), wrong].concat());
    if moved(&natural, end) <= most && moved(&without, end) >= most {
        // Every line fits once some of the pauses are gone.
        let over = moved(&without, end) - most;
        return Ok(merged(
            without
                .iter()
                .map(|s| (s.from, s.to))
                .chain(longest(pauses, over))
                .collect(),
        ));
    }
    let (pauses, wrong) = cut_with(true);
    let tight = merged([pauses, wrong].concat());
    let title = opening_title(&edit.p, said);
    let costs = Costs::of(kind, target);
    // How far from what was asked, and the cuts. Anything too long is worse than anything short.
    let mut best: Option<(f64, Vec<Span>)> = None;
    // Whole sentences first. Only when none of them fit does a long one end at a comma.
    for clauses in [false, true] {
        for trims in [&natural, &tight] {
            let mut units = lines(said, kind, trims, clauses, title);
            let mut aim = most * 0.98;
            for _ in 0..6 {
                let Some(kept) = choose(&units, aim, &costs).or_else(|| {
                    // What has to stay is too long by itself.
                    units.iter_mut().for_each(|unit| unit.stays = false);
                    choose(&units, aim, &costs)
                }) else {
                    break;
                };
                let spans = without_the_rest(&units, &kept, trims, said, end);
                let length = moved(&spans, end);
                let miss = match most - length {
                    under if under >= -1e-6 => under.max(0.0),
                    over => target - over,
                };
                if best.as_ref().is_none_or(|b| miss < b.0 - 0.01) {
                    best = Some((miss, spans));
                }
                if miss <= target * 0.06 {
                    return Ok(best.expect("just set").1);
                }
                aim += most * 0.98 - length;
                if aim <= 1.0 {
                    break;
                }
            }
        }
        if best.as_ref().is_some_and(|b| b.0 <= target * 0.15) {
            break;
        }
    }
    match best {
        Some((_, spans)) if moved(&spans, end) < end - 0.1 => Ok(spans),
        _ => bail!(
            "No line in this edit fits {}. Try a longer time.",
            seconds(target)
        ),
    }
}

/// The words of the title the video opens with, which must still be said in it.
fn opening_title(p: &Project, said: &Said) -> Option<(f64, f64)> {
    super::text::written(p).find_map(|(item, text)| {
        let opens = matches!(text.preset, TextPreset::Hook | TextPreset::Title);
        let words = said.find(&text.text.replace('*', ""));
        let words = words.first().filter(|_| opens && item.start < 1.0);
        words.map(|words| said.time(words))
    })
}

/// The lines that say what the video is about: the one that announces it, else the first that
/// stands on its own. Without it a viewer is lost, however strong the others are. A conversation
/// opens with hellos and calls, so there it is who somebody is or the first real question, with
/// what leads up to it.
fn openings(sentences: &[Sentence], lines: &[Strength], kind: VideoKind) -> Vec<usize> {
    /// Nobody announces a video later than this many lines into it.
    const EARLY: usize = 8;
    /// A conversation comes to its point within this many seconds.
    const HELLOS: f64 = 60.0;
    const ANNOUNCES: [&str; 26] = [
        "today we",
        "today i",
        "today's",
        "in this video",
        "in this tutorial",
        "in this lesson",
        "in this episode",
        "in this session",
        "this video is about",
        "this tutorial",
        "going to talk about",
        "going to show you",
        "going to be covering",
        "going to cover",
        "going to teach",
        "going to learn",
        "i'll show you",
        "let's talk about",
        "let me show you",
        "sa video na ito",
        "sa video na 'to",
        "sa video na to",
        "ngayong araw",
        "pag-uusapan natin",
        "ituturo ko",
        "ipapakita ko",
    ];
    const WHO: [&str; 8] = [
        "welcome to ",
        "welcome back to ",
        "i'm ",
        "my name is ",
        "joined by ",
        "my guest ",
        "ako si ",
        "kasama natin ",
    ];
    let says = |sentence: &Sentence, any: &[&str]| {
        let text = sentence.text.to_lowercase().replace('\u{2019}', "'");
        any.iter().any(|words| text.contains(words))
    };
    let long = |sentence: &Sentence, least: usize| sentence.end_word - sentence.first >= least;
    if kind == VideoKind::Podcast {
        let begin = sentences.first().map_or(0.0, |first| first.start);
        let early = sentences.iter().zip(lines).enumerate();
        let early = early.take_while(|(_, (sentence, _))| sentence.start - begin <= HELLOS);
        let mut found = Vec::new();
        for (at, (sentence, line)) in early.filter(|(_, (_, line))| !line.calls) {
            if line.asks && long(sentence, 6) {
                let leads = |at: &usize| lines[*at].leads && !lines[*at].asks && !lines[*at].calls;
                let up_to_it = (0..at).rev().take_while(leads).last();
                found.push(up_to_it.unwrap_or(at));
                break;
            }
            if says(sentence, &ANNOUNCES) || long(sentence, 8) && says(sentence, &WHO) {
                found.push(at);
            }
        }
        return found;
    }
    let early = || sentences.iter().take(EARLY).enumerate();
    // "Welcome to today's session on bees" is no better than "Today I'm going to talk about bees".
    let announced = early().filter(|(_, sentence)| says(sentence, &ANNOUNCES));
    let greets = |sentence: &Sentence| {
        let first = sentence.text.split_whitespace().next().unwrap_or_default();
        ["welcome", "hello", "hi", "hey"].iter().any(|hi| {
            let first = first.trim_matches(|c: char| !c.is_alphanumeric());
            first.eq_ignore_ascii_case(hi)
        })
    };
    let found = announced
        .min_by_key(|(at, sentence)| (greets(sentence), *at))
        .or_else(|| early().find(|(_, line)| long(line, 4) && recipes::can_open(&line.text)));
    found.map(|(at, _)| at).into_iter().collect()
}

/// The longest of `pauses` that together last `over` seconds, the last of them only in part.
fn longest(mut pauses: Vec<(f64, f64)>, mut over: f64) -> Vec<(f64, f64)> {
    pauses.sort_by(|a, b| (b.1 - b.0).total_cmp(&(a.1 - a.0)));
    pauses
        .into_iter()
        .map_while(|(a, b)| {
            let rest = (b - a - over).max(0.0);
            let cut = (over > 0.01).then_some((a + rest / 2.0, b - rest / 2.0));
            over -= b - a;
            cut
        })
        .collect()
}

/// Everything but the kept units, and the pauses inside them.
fn without_the_rest(
    units: &[Unit],
    kept: &[bool],
    trims: &[Span],
    said: &Said,
    end: f64,
) -> Vec<Span> {
    let words = &said.words.words;
    let mut cuts: Vec<(f64, f64)> = trims.iter().map(|s| (s.from, s.to)).collect();
    let mut cursor = 0.0;
    for (i, unit) in units.iter().enumerate().filter(|(i, _)| kept[*i]) {
        let before = words
            .iter()
            .take_while(|w| w.start < unit.from - 1e-6)
            .map(|w| w.end)
            .fold(0.0, f64::max);
        let after = words
            .iter()
            .map(|w| w.start)
            .find(|s| *s > unit.to - 1e-6)
            .unwrap_or(end);
        // The pause between two kept neighbours stays as it is.
        let from = if i > 0 && kept[i - 1] {
            cursor
        } else {
            (unit.from - 0.12)
                .max((unit.from + before) / 2.0)
                .min(unit.from)
        };
        let to = if kept.get(i + 1) == Some(&true) {
            units[i + 1].from
        } else {
            (unit.to + 0.25).min((unit.to + after) / 2.0).max(unit.to)
        };
        cuts.push((cursor, from));
        cursor = to;
    }
    cuts.push((cursor, end));
    merged(cuts.into_iter().filter(|(a, b)| b > a).collect())
}

fn trimmed(trims: &[Span], from: f64, to: f64) -> f64 {
    trims
        .iter()
        .map(|s| (s.to.min(to) - s.from.max(from)).max(0.0))
        .sum()
}

fn lines(
    said: &Said,
    kind: VideoKind,
    trims: &[Span],
    clauses: bool,
    title: Option<(f64, f64)>,
) -> Vec<Unit> {
    let words = &said.words.words;
    let mut sentences = analyze::whole_sentences(&said.words);
    let strong = analyze::strengths(&said.words, &sentences);
    // What is said again later is cut with the pauses.
    let mut strong = strong.into_iter();
    let mut lines = Vec::with_capacity(sentences.len());
    sentences.retain(|sentence| {
        let (from, to) = said.time(&(sentence.first..sentence.end_word));
        let line = strong.next().expect("one for each sentence");
        let stays = trimmed(trims, from, to) < 0.7 * (to - from);
        lines.extend(stays.then_some(line));
        stays
    });
    let openings = openings(&sentences, &lines, kind);
    let opens = |at: usize| openings.contains(&at);
    let lesson = kind == VideoKind::Tutorial;
    let mut asked = None;
    // Sentences and words since the last question. One of these says something: "It is hard to
    // describe." does not.
    const LINES: usize = 2;
    const WORDS: usize = 12;
    let mut answer = (0, 0);
    // One "First, …" alone counts nothing.
    let list = sentences.iter().filter(|s| counts(&s.text)).count() > 1;
    let mut units = Vec::new();
    for (at, (sentence, line)) in sentences.iter().zip(&lines).enumerate() {
        // "Yeah, absolutely." is not the whole answer yet.
        let owed = units.last().is_some_and(|unit: &Unit| unit.leads);
        let short = sentence.end_word - sentence.first < 5;
        let leads = line.leads || sentence.text.trim_end().ends_with(',') || (owed && short);
        let start = said.time(&(sentence.first..sentence.first + 1)).0;
        // "Was that hard? Or did you like it?" is one question.
        if kind == VideoKind::Podcast && line.asks && !(at > 0 && lines[at - 1].asks) {
            asked = Some(start);
        }
        if line.asks {
            answer = (0, 0);
        } else if !line.reacts {
            answer = (answer.0 + 1, answer.1 + sentence.end_word - sentence.first);
        }
        let owes = asked.is_some() && answer.0 < LINES && answer.1 < WORDS;
        let worth = match line {
            _ if line.calls => -5.0,
            _ if line.reacts && !owed => -0.3,
            _ if lesson => line.score + line.step - 0.15,
            _ => line.score,
        };
        let mut first = sentence.first;
        for i in sentence.first..sentence.end_word {
            let last = i + 1 == sentence.end_word;
            let pause = clauses
                && i + 1 - first >= 4
                && sentence.end_word - i > 4
                && (words[i].text.ends_with([',', ';', ':'])
                    || words
                        .get(i + 1)
                        .is_some_and(|w| w.start - words[i].end > 0.3));
            if !last && !pause {
                continue;
            }
            let (from, to) = said.time(&(first..i + 1));
            units.push(Unit {
                from,
                to,
                len: (to - from - trimmed(trims, from, to)).max(0.1) + 0.2,
                worth,
                follows: line.follows || first > sentence.first,
                joins: line.joins,
                leads: last && leads,
                begins: if first > sentence.first {
                    0.0
                } else {
                    line.begins
                },
                opens: opens(at) && first == sentence.first,
                stays: opens(at) && kind != VideoKind::Podcast
                    || title.is_some_and(|(a, b)| from < b - 0.05 && to > a + 0.05),
                asked,
                owes,
                named: line.names.map(|word| said.time(&(word..word + 1)).0),
                counted: list && first == sentence.first && counts(&sentence.text),
            });
            first = i + 1;
        }
    }
    // A recording that stops in the middle of a sentence ends with the one before.
    let open = |sentence: &Sentence| {
        let text = sentence.text.trim_end();
        let last = text.rsplit(' ').next().unwrap_or_default();
        let on = ["and", "but", "so", "or", "the", "a", "of", "to", "because"];
        // One or two words without an end mark, where the others have one, are no closing line.
        let ends = |at: usize| analyze::ended(&words[at].text);
        let brief = sentence.end_word - sentence.first <= 2 && !ends(sentence.end_word - 1);
        text.ends_with(',') || on.contains(&last) || brief && (0..sentence.first).any(ends)
    };
    if units.len() > 1 && sentences.last().is_some_and(open) {
        units.pop();
    }
    // A lesson ends the way it ended, when that is a short line.
    if let Some(last) = units.last_mut().filter(|_| lesson) {
        last.stays |= last.len < 6.0;
    }
    // Of what is said twice the later take is usually the better one.
    let content = |unit: &Unit| -> HashSet<String> {
        let said = words
            .iter()
            .filter(|w| w.start >= unit.from - 0.01 && w.end <= unit.to + 0.01);
        let plain = said.map(|word| {
            let letters = word.text.chars().filter(|c| c.is_alphanumeric());
            letters.flat_map(char::to_lowercase).collect::<String>()
        });
        plain.filter(|word| word.chars().count() > 3).collect()
    };
    let contents: Vec<HashSet<String>> = units.iter().map(content).collect();
    for i in 0..units.len() {
        let again = |later: &HashSet<String>| {
            let same = contents[i].intersection(later).count();
            contents[i].len() >= 5 && same * 10 >= contents[i].len() * 7
        };
        if !units[i].stays && !units[i].opens && contents[i + 1..].iter().any(again) {
            units[i].worth = -0.3;
        }
    }
    // Lines that two people say at the same time stay or go together.
    units.sort_by(|a, b| a.from.total_cmp(&b.from));
    units.dedup_by(|next, unit| {
        let together = next.from < unit.to - 0.05;
        if together {
            unit.to = unit.to.max(next.to);
            unit.len = (unit.to - unit.from - trimmed(trims, unit.from, unit.to)).max(0.1) + 0.2;
            unit.worth = unit.worth.max(next.worth);
            unit.stays |= next.stays;
            unit.opens |= next.opens;
            unit.leads |= next.leads;
        }
        together
    });
    units
}

/// Whether each of `units` is kept, so that together they last about `target` seconds, are worth
/// the most, and still tell the whole of it. A line that leans on the one before it never comes
/// without that one, nor a question or an announcement without what is said next. Every cut costs
/// something, most in the middle of a thought, and more the further it jumps. `None` without
/// units, or when those that stay do not fit.
fn choose(units: &[Unit], target: f64, costs: &Costs) -> Option<Vec<bool>> {
    const NONE: f64 = f64::NEG_INFINITY;
    /// What a line loses with the one it goes on with.
    const JOINS: f64 = 2.5;
    /// "That map", and nobody has heard of a map.
    const UNNAMED: f64 = 5.0;
    /// An answer whose question was cut, and one that is cut off before it says something.
    const UNASKED: f64 = 14.0;
    const UNANSWERED: f64 = 6.0;
    /// A line without the one that leads up to it.
    const LED: f64 = 4.0;
    /// The last thing people hear is the middle of an answer.
    const HANGS: f64 = 9.0;
    /// "Third, …" right after "First, …".
    const SKIPS: f64 = 12.0;
    /// Seconds from a question into its answer.
    const ANSWER: f64 = 15.0;
    /// Seconds that make a stretch between two cuts worth looking at.
    const STRETCH: f64 = 9.0;
    let count = units.len();
    let (begin, end) = (units.first()?.from, units.last()?.to);
    let step = (target / if count < 1500 { 400.0 } else { 150.0 }).max(0.05);
    let bins = (target * 1.25 / step).ceil() as usize + 1;
    let size = |unit: &Unit| ((unit.len / step).round() as usize).max(1);

    let far =
        |from: f64, to: f64| costs.far * ((to - from).max(0.0) / (end - begin).max(1e-9)).powf(1.6);
    // Going over from what comes before unit `at` to it, and from what comes after it away.
    let enter = |at: usize| {
        let joins = if units[at].joins { JOINS } else { 0.0 };
        // "Okay, Ana, this is a question for you." Two questions in a row lead to one another.
        let led = at > 0 && units[at - 1].leads && units[at - 1].asked != Some(units[at - 1].from);
        costs.cut * (1.3 - units[at].begins) + joins + if led { LED } else { 0.0 }
    };
    // Nobody is left with a question or an announcement and nothing after it.
    let owes = |at: usize| {
        let unit = &units[at];
        let next = units.get(at + 1);
        next.is_some_and(|next| unit.leads || unit.owes && next.asked == unit.asked)
    };
    let leave = |at: usize| {
        let Some(next) = units.get(at + 1) else {
            return 0.0;
        };
        let unit = &units[at];
        let answers = unit.asked.filter(|asked| next.asked == Some(*asked));
        let short = answers.is_some_and(|asked| unit.to - asked < ANSWER);
        costs.cut * (1.3 - next.begins)
            + if next.joins { JOINS / 2.0 } else { 0.0 }
            + if short { UNANSWERED } else { 0.0 }
    };
    // What the lines from `at` on miss that was said after the time `since` and before them.
    let misses = |since: f64, at: usize| {
        let gone = |time: &f64| (since - 0.01..units[at].from - 0.01).contains(time);
        let near = units[at..].iter().take(8);
        let named = near.filter(|unit| unit.named.as_ref().is_some_and(gone));
        let unasked = units[at].asked.as_ref().is_some_and(gone);
        let counted = |unit: &Unit| unit.counted;
        let skips = units[..at].iter().any(|u| counted(u) && gone(&u.from))
            && units[at..].iter().any(counted);
        UNNAMED * named.count() as f64
            + if unasked { UNASKED } else { 0.0 }
            + if skips { SKIPS } else { 0.0 }
    };

    // The most a choice of `bin` seconds is worth that is about to go on with a unit, and one that
    // ends with it, and where that came from.
    let mut ahead = vec![NONE; count * bins];
    let mut until = vec![NONE; count * bins];
    let mut ahead_from = vec![u32::MAX; count * bins];
    let mut until_from = vec![u32::MAX; count * bins];
    let mut opened = 0;
    // A hello before the line that stays costs nothing but its own time.
    let free = units.iter().any(|unit| unit.stays);
    for at in 0..count {
        let row = at * bins;
        // Nothing that has to stay is jumped over.
        let kept = units[..at].iter().rposition(|unit| unit.stays);
        if kept.is_none() && !(units[at].follows && at > 0) {
            let start = if units[at].opens {
                opened += 1;
                1.5 * (opened - 1) as f64
            } else if at == 0 && (free || units.iter().all(|unit| !unit.opens)) {
                0.0
            } else {
                enter(at) + 1.3 * costs.start + misses(begin, at)
            };
            ahead[row] = -start - far(begin, units[at].from);
        }
        if !units[at].follows {
            for last in kept.unwrap_or(0)..at.saturating_sub(1) {
                if owes(last) {
                    continue;
                }
                let cost = enter(at)
                    + leave(last)
                    + misses(units[last].to, at)
                    + far(units[last].to, units[at].from);
                let ends = &until[last * bins..][..bins];
                let ahead = &mut ahead[row..][..bins];
                let ahead_from = &mut ahead_from[row..][..bins];
                for ((value, from), ends) in ahead.iter_mut().zip(ahead_from).zip(ends) {
                    if ends - cost > *value {
                        (*value, *from) = (ends - cost, last as u32);
                    }
                }
            }
        }
        let (mut taken, mut len, mut worth) = (0, 0.0, 0.0);
        for (to, unit) in units.iter().enumerate().skip(at) {
            taken += size(unit);
            len += unit.len;
            worth += (0.3 + unit.worth) * unit.len;
            if taken >= bins {
                break;
            }
            // One that has to stay is worth looking at however short it is.
            let short = if unit.stays {
                0.0
            } else {
                costs.short * (1.0 - len / STRETCH).max(0.0)
            };
            let begins = &ahead[row..][..bins - taken];
            let ends = &mut until[to * bins + taken..][..bins - taken];
            let ends_from = &mut until_from[to * bins + taken..][..bins - taken];
            for ((value, from), begins) in ends.iter_mut().zip(ends_from).zip(begins) {
                if begins + worth - short > *value {
                    (*value, *from) = (begins + worth - short, at as u32);
                }
            }
        }
    }

    let last_stays = units.iter().rposition(|unit| unit.stays).unwrap_or(0);
    let mut best: Option<((bool, f64), usize, usize)> = None;
    for at in last_stays..count {
        let to_the_end = at + 1 == count;
        if owes(at) {
            continue;
        }
        let cost = if to_the_end {
            0.0
        } else {
            let hangs = units[at].asked.is_some() && units[at + 1].asked == units[at].asked;
            let hangs = if hangs { HANGS } else { 0.0 };
            leave(at) + costs.end + hangs + far(units[at].to, end)
        };
        for bin in 1..bins {
            let value = until[at * bins + bin];
            if value == NONE {
                continue;
            }
            // Those that fit by what they are worth, and the others by how close they come.
            let off = (bin as f64 * step - target).abs();
            let fits = off <= target * 0.045;
            let score = (fits, if fits { value - cost } else { -off });
            if best.is_none_or(|(most, ..)| score > most) {
                best = Some((score, at, bin));
            }
        }
    }
    let (_, mut at, mut bin) = best?;
    let mut kept = vec![false; count];
    loop {
        let from = until_from[at * bins + bin] as usize;
        for unit in from..=at {
            kept[unit] = true;
            bin -= size(&units[unit]);
        }
        match ahead_from[from * bins + bin] {
            u32::MAX => return Some(kept),
            last => at = last as usize,
        }
    }
}

/// An edit without talk or music: whole shots go. The first and the last one and the first time a
/// clip is seen are worth more.
fn shorter_shots(edit: &mut Edit, target: f64) -> Result<Vec<Span>> {
    let items = &edit.p.main().items;
    // Without any clip its pictures and texts lie over an empty track.
    let last = items.len().saturating_sub(1);
    let mut seen = HashSet::new();
    let units: Vec<Unit> = items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let new = item
                .clip()
                .is_some_and(|clip| seen.insert(clip.asset.clone()));
            Unit {
                from: item.start,
                to: item.end(),
                len: item.duration,
                worth: if i == 0 || i == last {
                    1.0
                } else if new {
                    0.6
                } else {
                    0.2
                },
                begins: 1.0,
                ..Unit::default()
            }
        })
        .collect();
    let kept = choose(&units, target * 0.955, &Costs::SHOTS).unwrap_or_default();
    let spans = merged(
        units
            .iter()
            .zip(&kept)
            .filter(|(_, kept)| !**kept)
            .map(|(unit, _)| (unit.from, unit.to))
            .collect(),
    );
    let end = edit.length();
    let length = moved(&spans, end);
    if spans.is_empty() || length > target || length < target * 0.75 {
        // One long shot, or shots too long to drop: it ends where the time is up.
        return Ok(vec![Span::cut(target - MARGIN, end)]);
    }
    Ok(spans)
}

/// Where a video that plays to a song ends when it may last `target` seconds: after a sung line, on
/// a cut, which is on the beat, or else when the time is up. The song fades out there.
fn musical_end(p: &Project, target: f64) -> f64 {
    /// What a last word needs to ring out.
    const RING: f64 = 0.5;
    let most = target - MARGIN;
    let latest = |ends: &mut dyn Iterator<Item = f64>, least: f64| {
        let fits = ends.filter(|end| (target * least..=most).contains(end));
        fits.reduce(f64::max)
    };
    let sung = p.tracks.iter().filter(|track| {
        track.kind == TrackKind::Captions && !track.hidden && p.captions.mode != CaptionMode::Off
    });
    let sung: Vec<&Item> = sung.flat_map(|track| &track.items).collect();
    let mut lines = sung.iter().enumerate().map(|(i, line)| {
        let next = sung.get(i + 1).map_or(f64::INFINITY, |next| next.start);
        (line.end() + RING).min(next - 0.02)
    });
    // A line that is sung to its end is worth more seconds than a whole shot.
    latest(&mut lines, 0.85)
        .or_else(|| latest(&mut p.main().items.iter().map(|item| item.start), 0.95))
        .unwrap_or(most)
}

/// Lets the song and the picture go at the end, which a cut has just made.
fn fade_away(edit: &mut Edit) -> Result<()> {
    let end = edit.length();
    let last = |item: &&Item| (item.end() - end).abs() < 0.1;
    let sounds = (edit.p.tracks.iter()).filter(|track| track.kind == TrackKind::Audio);
    let songs = sounds.flat_map(|track| &track.items).filter(|item| {
        let asset = item.clip().and_then(|clip| edit.p.asset(&clip.asset));
        asset.is_some_and(|asset| asset.role == AssetRole::Music)
    });
    let songs = songs.filter(last).map(|item| (item, 1.0));
    let shots = edit
        .p
        .main()
        .items
        .iter()
        .filter(last)
        .map(|item| (item, 0.6));
    let ops: Vec<Op> = songs
        .chain(shots)
        .map(|(item, fade)| Op::Patch {
            item: item.id.clone(),
            patch: json!({ "fade_out": f64::min(fade, item.duration / 2.0) }),
        })
        .collect();
    ops::apply_all(&mut edit.p, &ops)?;
    Ok(())
}

/// The beats of the music under the edit, when somebody listened for them before.
fn known_beats(edit: &Edit) -> Vec<f64> {
    let bed = super::sound::beds(&edit.p).next().and_then(Item::clip);
    let Some(song) = bed.and_then(|clip| edit.p.asset(&clip.asset)) else {
        return Vec::new();
    };
    let file = edit.p.asset_path(edit.scene.dir(), song);
    let beats = derive::known_beats(edit.scene.ws, &file);
    beats.map_or(Vec::new(), |beats| {
        derive::on_timeline(&edit.p, &song.id, &beats)
    })
}

/// Lines of text that tell a video, one after the other, all have their time in it again after it
/// got shorter: in order, one at a time, with the last one at the end. A title over one shot stays
/// with that shot.
fn retell(edit: &mut Edit, before: &Project) -> Result<()> {
    /// Between one line and the next.
    const GAP: f64 = 0.05;
    let (was, end) = (super::length(before), edit.length());
    let beats = known_beats(edit);
    let mut cues: HashMap<String, Option<f64>> = HashMap::new();
    let on = |kind: TrackKind| {
        let tracks = before.tracks.iter();
        tracks.filter(move |track| track.kind == kind && !track.hidden)
    };
    let line = |item: &&Item| {
        matches!(&item.body, ItemBody::Text(text)
            if !matches!(text.preset, TextPreset::LowerThird | TextPreset::Mega))
    };
    let apart = |pair: &[&Item]| pair[0].end() <= pair[1].start + 0.02;
    for track in on(TrackKind::Text) {
        let mut lines: Vec<&Item> = track.items.iter().filter(line).collect();
        // A line with an effect stands on a track over the video.
        let over = on(TrackKind::Overlay).flat_map(|track| &track.items);
        let mut every: Vec<&Item> = lines.iter().copied().chain(over.filter(line)).collect();
        every.sort_by(|a, b| a.start.total_cmp(&b.start));
        if every.windows(2).all(apart) {
            lines = every;
        }
        let told: f64 = lines.iter().map(|line| line.duration).sum();
        if lines.len() < 2 || told < was * 0.6 || !lines.windows(2).all(apart) {
            continue;
        }
        let all = lines.clone();
        let read = |line: &Item| match &line.body {
            ItemBody::Text(text) => 0.7 + 0.25 * text.text.split_whitespace().count() as f64,
            _ => 0.0,
        };
        let needed = |lines: &[&Item]| lines.iter().map(|line| read(line)).sum::<f64>();
        while lines.len() > 2 && needed(&lines) > end {
            // The first line opens the story and the last one is what it leads to.
            let ItemBody::Text(gone) = &lines.remove(lines.len() / 2).body else {
                continue;
            };
            edit.warnings.push(format!(
                "There is no time left to read {}, so it is off the video.",
                quote(&gone.text, 60)
            ));
        }
        let spare = end - needed(&lines);
        let told: f64 = lines.iter().map(|line| line.duration).sum();
        let mut starts = Vec::with_capacity(lines.len() + 1);
        let mut at = 0.0;
        for line in &lines {
            // On a cut, when there is one near, or else on a beat.
            let cuts = edit.p.main().items.iter().map(|item| item.start);
            let cuts: Vec<f64> = cuts.collect();
            let after = starts.last().map_or(0.0, |last| last + 0.8);
            let near = |marks: &[f64]| {
                let marks = marks.iter().copied().filter(|mark| *mark >= after);
                let near = marks.min_by(|a, b| (a - at).abs().total_cmp(&(b - at).abs()));
                near.filter(|mark| (mark - at).abs() < 0.5)
            };
            starts.push(near(&cuts).or_else(|| near(&beats)).unwrap_or(at));
            at += (read(line) + spare * line.duration / told).max(0.8);
        }
        starts.push(end + GAP);
        if edit.p.track(&track.id).is_none() {
            continue;
        }
        let mut placed: Vec<Item> = Vec::with_capacity(lines.len());
        for (line, times) in lines.iter().zip(starts.windows(2)) {
            let mut line = (*line).clone();
            let length = (times[1] - GAP - times[0]).max(0.1);
            for key in line.motion.iter_mut().flat_map(|motion| &mut motion.keys) {
                key.t *= length / line.duration;
            }
            (line.start, line.duration) = (times[0], length);
            placed.push(line);
        }
        // A sound that came with a line still does.
        let sounds = before
            .tracks
            .iter()
            .filter(|track| track.kind == TrackKind::Audio);
        for sound in sounds.flat_map(|track| &track.items) {
            let asset = sound.clip().and_then(|clip| before.asset(&clip.asset));
            if asset.is_none_or(|asset| asset.role != AssetRole::Sfx) {
                continue;
            }
            let with = all
                .iter()
                .find(|line| (line.start - sound.start).abs() < 0.12);
            if let Some(line) = with {
                let now = placed.iter().find(|item| item.id == line.id);
                let start = now.map(|now| (now.start + sound.start - line.start).max(0.0));
                cues.insert(sound.id.clone(), start);
            }
        }
        for home in on(TrackKind::Text).chain(on(TrackKind::Overlay)) {
            let of = |line: &Item| home.items.iter().any(|item| item.id == line.id);
            let index = edit.p.track_index(&home.id);
            let Some(index) = index.filter(|_| all.iter().any(|line| of(line))) else {
                continue;
            };
            let mut items: Vec<Item> = (edit.p.tracks[index].items.iter())
                .filter(|item| all.iter().all(|line| line.id != item.id))
                .chain(placed.iter().filter(|line| of(line)))
                .cloned()
                .collect();
            items.sort_by(|a, b| a.start.total_cmp(&b.start));
            ops::apply(&mut edit.p, &set_items(index, &items)?)?;
        }
    }
    if cues.is_empty() {
        return Ok(());
    }
    for track in before
        .tracks
        .iter()
        .filter(|track| track.kind == TrackKind::Audio)
    {
        let Some(index) = edit.p.track_index(&track.id) else {
            continue;
        };
        let now = &edit.p.tracks[index].items;
        let stay = now
            .iter()
            .filter(|item| !cues.contains_key(&item.id))
            .cloned();
        let moved = track.items.iter().filter_map(|sound| {
            let start = (*cues.get(&sound.id)?)?;
            let duration = sound.duration.min(end - start);
            (duration > 0.02).then(|| Item {
                start,
                duration,
                ..sound.clone()
            })
        });
        let mut items: Vec<Item> = stay.chain(moved).collect();
        items.sort_by(|a, b| a.start.total_cmp(&b.start));
        if items != *now {
            ops::apply(&mut edit.p, &set_items(index, &items)?)?;
        }
    }
    Ok(())
}

/// The cuts with their edges looked at: none in a dip to black, on a card or a few frames before
/// another shot, as far as the words allow. Slivers they would leave without a word go too.
fn clean(edit: &Edit, said: &Said, spans: Vec<Span>) -> Vec<Span> {
    let p = &edit.p;
    let words = &said.words.words;
    let end = edit.length();
    let mut cuts: Vec<(f64, f64)> = (spans.iter())
        .filter(|span| span.change == Change::Cut)
        .map(|span| (span.from, span.to))
        .collect();
    // Each edge of a kept stretch: the cut it belongs to, the clip there, its file and the breath.
    let mut edges = Vec::new();
    for (i, &(from, to)) in cuts.iter().enumerate() {
        for (before, edge) in [(false, from), (true, to)] {
            if edge < 0.05 || edge > end - 0.05 {
                continue;
            }
            let inside = if before { edge + 1e-3 } else { edge - 1e-3 };
            let Some((_, item)) = p.main_at(inside) else {
                continue;
            };
            let Some(clip) = item.clip() else { continue };
            let Some(asset) = p.asset(&clip.asset).filter(|a| a.kind == AssetKind::Video) else {
                continue;
            };
            let word = if before {
                let next = words.iter().filter(|word| word.end > edge + 0.01);
                next.map(|word| word.start)
                    .fold(item.end(), f64::min)
                    .max(edge)
            } else {
                let last = words.iter().filter(|word| word.start < edge - 0.01);
                last.map(|word| word.end)
                    .fold(item.start, f64::max)
                    .min(edge)
            };
            let source = |t: f64| clip.src_in + (t - item.start) * clip.speed;
            let breath = Breath {
                before,
                word: source(word),
                edge: source(edge),
            };
            let file = p.asset_path(edit.scene.dir(), asset);
            edges.push((i, (item.start, clip.src_in, clip.speed), file, breath));
        }
    }
    let settled = recipes::by_fours(&edges, |(_, _, file, breath)| breath.settled(file));
    for ((i, (start, src_in, speed), _, breath), at) in edges.iter().zip(settled) {
        let Some(at) = at else { continue };
        let timeline = |t: f64| start + (t - src_in) / speed;
        match breath.before {
            true => cuts[*i].1 = cuts[*i].1.max(timeline(at)),
            // The words are cut to already, so here none of them loses its end.
            false => cuts[*i].0 = cuts[*i].0.min(timeline(at.max(breath.word))),
        }
    }
    let kept = merged(cuts.clone());
    for item in &p.main().items {
        let mut at = item.start;
        let inside = kept
            .iter()
            .filter(|cut| cut.to > item.start && cut.from < item.end());
        let after = Span::cut(item.end(), item.end());
        for cut in inside.chain([&after]) {
            let piece = (at, cut.from.min(item.end()));
            let spoken =
                (words.iter()).any(|word| word.start < piece.1 - 0.01 && word.end > piece.0 + 0.01);
            if piece.1 > piece.0 && piece.1 - piece.0 < SLIVER && !spoken {
                cuts.push(piece);
            }
            at = cut.to.max(at);
        }
    }
    merged(cuts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::{Transcript, TranscriptWord};

    fn opens(text: &str, kind: VideoKind) -> Vec<usize> {
        let words = text.split_whitespace().enumerate();
        let words = words.map(|(i, word)| TranscriptWord {
            text: word.into(),
            start: i as f64 * 0.4,
            end: i as f64 * 0.4 + 0.3,
            confidence: None,
        });
        let transcript = Transcript {
            asset: "a".into(),
            provider: "test".into(),
            language: None,
            duration: 100.0,
            words: words.collect(),
        };
        let sentences = analyze::whole_sentences(&transcript);
        let lines = analyze::strengths(&transcript, &sentences);
        openings(&sentences, &lines, kind)
    }

    #[test]
    fn the_line_that_says_what_it_is_about_is_found() {
        for (text, line) in [
            (
                "Hello and welcome back to the channel. Today we're going to be covering boxes. \
                 And they are great.",
                1,
            ),
            (
                "Welcome to today's session on bees. My name is Ana Cruz. Today I'm going to talk \
                 about how bees live.",
                2,
            ),
            (
                "Kumusta? Ang Tagalog ay may apat na dialekto. Ako si Karl.",
                1,
            ),
            ("The best outcome is a full picture. This is it.", 0),
        ] {
            assert_eq!(opens(text, VideoKind::TalkingHeadLong), [line], "{text}");
        }
        // A conversation comes to its point after the calls and the hellos.
        let call = "Station, this is your studio in town. How do you hear me? Loud and clear. \
                    Hi, thank you so much. So, Ana, I know you two are friends. What is it like to \
                    be up there together? It is lovely.";
        assert_eq!(opens(call, VideoKind::Podcast), [4]);
        let meet = "Good to see you. I'm Joan Cruz, and I was the controller in this room for \
                    years. Does it feel the same when you walk in today?";
        assert_eq!(opens(meet, VideoKind::Podcast), [1, 2]);
    }

    /// Units that last 5 seconds each and follow one another.
    fn row(units: &[(f64, bool, bool)]) -> Vec<Unit> {
        let units = units.iter().enumerate();
        let units = units.map(|(i, &(worth, follows, stays))| Unit {
            from: i as f64 * 5.0,
            to: i as f64 * 5.0 + 5.0,
            len: 5.0,
            worth,
            follows,
            stays,
            begins: 1.0,
            ..Unit::default()
        });
        units.collect()
    }

    #[test]
    fn a_line_goes_with_the_one_it_leans_on_and_the_topic_stays() {
        let mut units = row(&[
            (0.0, false, true),
            (0.1, false, false),
            (1.0, true, false),
            (0.5, false, false),
            (0.3, false, false),
        ]);
        let choose = |units: &[Unit], target: f64| choose(units, target, &Costs::SHOTS);
        // The strongest line leans on a weak one, and there is no room for both.
        let kept = choose(&units, 10.0).unwrap();
        assert_eq!(kept, [true, false, false, true, false]);
        let kept = choose(&units, 15.0).unwrap();
        assert_eq!(kept, [true, true, true, false, false]);
        // No room even for what has to stay.
        assert_eq!(choose(&units[..1], 2.0), None);
        // A strong question comes with its answer or not at all, and the answer with the question.
        units[3].leads = true;
        let kept = choose(&units, 10.0).unwrap();
        assert_eq!(kept, [true, true, false, false, false]);
        let kept = choose(&units[2..], 10.0).unwrap();
        assert_eq!(kept, [false, true, true]);
    }

    #[test]
    fn a_lesson_in_short_goes_from_the_first_step_to_the_result() {
        // The beginning is a little stronger than the rest, line for line.
        let lines: Vec<(f64, bool, bool)> = (0..90)
            .map(|i| (if i < 35 { 0.4 } else { 0.3 }, false, i == 0))
            .collect();
        let units = row(&lines);
        let kept = choose(&units, 150.0, &Costs::of(VideoKind::Tutorial, 150.0)).unwrap();
        let took: Vec<usize> = (0..units.len()).filter(|&i| kept[i]).collect();
        assert_eq!((took[0], *took.last().unwrap()), (0, 89));
        let widest = took.windows(2).map(|pair| pair[1] - pair[0]).max();
        assert!(widest.unwrap() < 30, "{took:?}");
    }

    #[test]
    fn a_list_loses_its_end_and_not_its_middle() {
        assert!(counts(
            "Pangalawa, ilagay mo ang alarm clock malayo sa kama."
        ));
        assert!(counts("Tip 2: put it by the door.") && !counts("One day I was late."));
        // A hook, three tips of two lines, and what to do now.
        let mut units = row(&[(0.4, false, false); 8]);
        for (at, unit) in units.iter_mut().enumerate() {
            unit.counted = [1, 3, 5].contains(&at);
        }
        // The last tip is the best.
        (units[5].worth, units[6].worth) = (0.9, 0.9);
        let whole = units.last().unwrap().to;
        let costs = Costs::of(VideoKind::Explainer, 0.6 * whole);
        let kept = choose(&units, 0.6 * whole, &costs).unwrap();
        assert!(!kept[5] || kept[1] && kept[3], "{kept:?}");
    }

    #[test]
    fn a_conversation_never_jumps_into_an_answer() {
        let mut units = row(&[(0.2, false, false); 12]);
        let question = |units: &mut Vec<Unit>, at: usize| {
            (units[at].leads, units[at].begins) = (true, 1.0);
            let from = units[at].from;
            units[at..]
                .iter_mut()
                .for_each(|unit| unit.asked = Some(from));
        };
        question(&mut units, 0);
        question(&mut units, 6);
        units[0].opens = true;
        // The best of the second answer, right after its question.
        for unit in &mut units[7..11] {
            unit.worth = 1.0;
        }
        let costs = Costs::of(VideoKind::Podcast, 25.0);
        let kept = choose(&units, 25.0, &costs).unwrap();
        assert!(kept[7] && kept[6], "{kept:?}");
        // "It is hard to describe." is no answer yet.
        (units[1].owes, units[2].worth) = (true, -0.5);
        let kept = choose(&units, 30.0, &costs).unwrap();
        assert!(!kept[1] || kept[2], "{kept:?}");
        // The last thing people hear is the end of an answer, though its first half is the better.
        let mut units = row(&[(0.4, false, false); 12]);
        question(&mut units, 0);
        question(&mut units, 6);
        units[0].opens = true;
        (units[7].worth, units[8].worth) = (0.6, 0.6);
        let whole = units.last().unwrap().to;
        let costs = Costs::of(VideoKind::Podcast, 0.75 * whole);
        let kept = choose(&units, 0.75 * whole, &costs).unwrap();
        let last = kept.iter().rposition(|kept| *kept);
        assert!(matches!(last, Some(5 | 11)), "{kept:?}");
    }
}
