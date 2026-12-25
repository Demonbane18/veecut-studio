//! Making an edit shorter: a talk by its weakest lines, a video that plays to music by its end.

use std::collections::{HashMap, HashSet};

use anyhow::{Result, bail};
use serde_json::json;

use super::cuts::{mistakes, settings, silences, with_gap};
use super::said::Said;
use super::timemap::{Change, Span, merged, moved, set_items};
use super::{Edit, Report, nothing, quote, seconds};
use crate::analyze::{self, CutSettings};
use crate::derive;
use crate::ops::{self, Op};
use crate::project::{
    AssetKind, AssetRole, CaptionMode, Item, ItemBody, Project, TextPreset, TrackKind, VideoKind,
};
use crate::recipes::{self, Breath, SLIVER};
use crate::transcript::Sentence;

/// Something that stays or goes whole when an edit gets shorter.
struct Unit {
    from: f64,
    to: f64,
    /// Seconds it takes once its pauses are cut.
    len: f64,
    /// How much a viewer gets out of a second of it, 0 to 1.
    worth: f64,
    /// Makes no sense without the one before it.
    follows: bool,
    /// Promises the one after it: a question its answer.
    leads: bool,
    /// How much something new begins with it, 0 to 1. A cut before it hurts that much less.
    begins: f64,
    /// It answers a question, so it cannot be the first thing a viewer hears.
    answers: bool,
    /// The video is not to be understood without it.
    stays: bool,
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
    // How far from what was asked, and the cuts. Anything too long is worse than anything short.
    let mut best: Option<(f64, Vec<Span>)> = None;
    // Whole sentences first. Only when none of them fit does a long one end at a comma.
    for clauses in [false, true] {
        for trims in [&natural, &tight] {
            let mut units = lines(said, kind, trims, clauses, title);
            let mut aim = most * 0.98;
            for _ in 0..6 {
                let Some(kept) = choose(&units, aim).or_else(|| {
                    // What has to stay is too long by itself.
                    units.iter_mut().for_each(|unit| unit.stays = false);
                    choose(&units, aim)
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

/// The line that says what the video is about: the one that announces it, else the first that
/// stands on its own. Without it a viewer is lost, however strong the others are. A conversation
/// opens with hellos, and its questions say what it is about.
fn opening(sentences: &[Sentence], kind: VideoKind) -> Option<usize> {
    /// Nobody announces a video later than this many lines into it.
    const EARLY: usize = 8;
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
    let early = || sentences.iter().take(EARLY).enumerate();
    let says = |sentence: &Sentence| {
        let text = sentence.text.to_lowercase().replace('\u{2019}', "'");
        ANNOUNCES.iter().any(|words| text.contains(words))
    };
    // "Welcome to today's session on bees" is no better than "Today I'm going to talk about bees".
    let announced = early().filter(|(_, sentence)| says(sentence));
    let greets = |sentence: &Sentence| {
        let first = sentence.text.split_whitespace().next().unwrap_or_default();
        ["welcome", "hello", "hi", "hey"].iter().any(|hi| {
            let first = first.trim_matches(|c: char| !c.is_alphanumeric());
            first.eq_ignore_ascii_case(hi)
        })
    };
    announced
        .min_by_key(|(at, sentence)| (greets(sentence), *at))
        .or_else(|| {
            let mut early = early().filter(|_| kind != VideoKind::Podcast);
            early.find(|(_, sentence)| {
                sentence.text.split_whitespace().count() >= 4 && recipes::can_open(&sentence.text)
            })
        })
        .map(|(at, _)| at)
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
    let opening = opening(&sentences, kind);
    let mut units = Vec::new();
    for (at, (sentence, line)) in sentences.iter().zip(lines).enumerate() {
        // "Yeah, absolutely." is not the whole answer yet.
        let asked = units.last().is_some_and(|unit: &Unit| unit.leads);
        let short = sentence.end_word - sentence.first < 5;
        let leads = line.leads || sentence.text.trim_end().ends_with(',') || (asked && short);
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
                worth: line.score,
                follows: line.follows || first > sentence.first,
                leads: last && leads,
                begins: if first > sentence.first {
                    0.0
                } else {
                    line.begins
                },
                answers: line.answers,
                stays: opening == Some(at)
                    || title.is_some_and(|(a, b)| from < b - 0.05 && to > a + 0.05),
            });
            first = i + 1;
        }
    }
    // A recording that stops in the middle of a sentence.
    if let Some(unit) = units.last_mut()
        && (sentences.last()).is_some_and(|last| last.text.trim_end().ends_with(','))
    {
        unit.worth = -1.0;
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
        if !units[i].stays && contents[i + 1..].iter().any(again) {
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
            unit.leads |= next.leads;
        }
        together
    });
    units
}

/// The units that together last closest to `target` within a twentieth of it, worth the most.
/// Without any such set, those closest to it. A line that leans on the one before it never comes
/// without that one, nor a question without what is said next. Every cut costs something, most in
/// the middle of a thought, so whole thoughts stay together. `None` without units, or when those
/// that stay do not fit.
fn choose(units: &[Unit], target: f64) -> Option<Vec<bool>> {
    /// What a cut in the middle of a thought costs, about four seconds of a middling line. Between
    /// two thoughts it is a third of that.
    const CUT: f64 = 2.0;
    /// Where the video begins nothing before it helps.
    const START: f64 = 4.0;
    if units.is_empty() {
        return None;
    }
    let step = (target / 1500.0).max(0.1);
    let bins = (target * 1.6 / step).ceil() as usize + 1;
    // best[taken the unit before?][bin] after each unit; `from` remembers how it got there.
    const NONE: f64 = f64::NEG_INFINITY;
    let mut best = vec![[NONE; 2]; bins];
    best[0][0] = 0.0;
    let mut from: Vec<Vec<[u8; 2]>> = Vec::with_capacity(units.len());
    for (i, unit) in units.iter().enumerate() {
        let size = ((unit.len / step).round() as usize).max(1);
        let answers = i > 0 && units[i - 1].leads;
        let cut = if i > 0 {
            CUT * (1.3 - unit.begins)
        } else {
            0.0
        };
        let mut next = vec![[NONE; 2]; bins];
        let mut back = vec![[0u8; 2]; bins];
        for (bin, ends) in best.iter().enumerate() {
            for (before, &value) in ends.iter().enumerate() {
                if value == NONE {
                    continue;
                }
                let owed = answers && before == 1;
                let ends = value - if before == 1 { cut } else { 0.0 };
                if !unit.stays && !owed && ends > next[bin][0] {
                    next[bin][0] = ends;
                    back[bin][0] = before as u8;
                }
                let at = bin + size;
                let alone = unit.follows && before == 0 && i > 0;
                if at < bins && !alone {
                    let begins = match (before, bin) {
                        (1, _) => 0.0,
                        (_, 0) if unit.answers => CUT * START,
                        (_, 0) => cut * START,
                        _ => cut,
                    };
                    let value = value + (0.3 + unit.worth) * unit.len - begins;
                    if value > next[at][1] {
                        next[at][1] = value;
                        back[at][1] = before as u8;
                    }
                }
            }
        }
        best = next;
        from.push(back);
    }
    let score = |bin: usize| {
        let (value, last) = if best[bin][1] > best[bin][0] {
            (best[bin][1], 1)
        } else {
            (best[bin][0], 0)
        };
        (value, last)
    };
    let off = |bin: usize| (bin as f64 * step - target).abs();
    let reached = || (1..bins).filter(|&bin| score(bin).0 != NONE);
    let end = reached()
        .filter(|&bin| off(bin) <= target * 0.045)
        .max_by(|&a, &b| score(a).0.total_cmp(&score(b).0))
        .or_else(|| reached().min_by(|&a, &b| off(a).total_cmp(&off(b))))?;
    let (mut bin, mut last) = (end, score(end).1);
    let mut kept = vec![false; units.len()];
    for (i, unit) in units.iter().enumerate().rev() {
        let before = from[i][bin][last];
        if last == 1 {
            kept[i] = true;
            bin -= ((unit.len / step).round() as usize).max(1);
        }
        last = before as usize;
    }
    Some(kept)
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
                follows: false,
                leads: false,
                begins: 1.0,
                answers: false,
                stays: false,
            }
        })
        .collect();
    let kept = choose(&units, target * 0.955).unwrap_or_default();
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

    fn sentences(text: &str) -> Vec<Sentence> {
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
        transcript.sentences()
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
            let found = opening(&sentences(text), VideoKind::TalkingHeadLong);
            assert_eq!(found, Some(line), "{text}");
        }
        let hello = "Station, this is your studio in town. How do you hear me?";
        assert_eq!(opening(&sentences(hello), VideoKind::Podcast), None);
    }

    #[test]
    fn a_line_goes_with_the_one_it_leans_on_and_the_topic_stays() {
        let unit = |len: f64, worth: f64, follows: bool, stays: bool| Unit {
            from: 0.0,
            to: len,
            len,
            worth,
            follows,
            leads: false,
            begins: 1.0,
            answers: false,
            stays,
        };
        let mut units = [
            unit(5.0, 0.0, false, true),
            unit(5.0, 0.1, false, false),
            unit(5.0, 1.0, true, false),
            unit(5.0, 0.5, false, false),
            unit(5.0, 0.3, false, false),
        ];
        // The strongest line leans on a weak one, and there is no room for both.
        let kept = choose(&units, 10.0).unwrap();
        assert_eq!(kept, [true, false, false, true, false]);
        let kept = choose(&units, 15.0).unwrap();
        assert_eq!(kept, [true, true, true, false, false]);
        // No room even for what has to stay.
        assert_eq!(choose(&units[..1], 2.0), None);
        // A strong question comes with its answer, or not at all.
        units[3].leads = true;
        let kept = choose(&units, 10.0).unwrap();
        assert_eq!(kept, [true, false, false, false, true]);
        let kept = choose(&units[2..], 10.0).unwrap();
        assert_eq!(kept, [true, false, true]);
    }
}
