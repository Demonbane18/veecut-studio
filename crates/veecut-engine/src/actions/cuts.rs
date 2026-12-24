//! Cutting and timing: pauses, retakes, phrases, a target length, slow motion.

use anyhow::{Result, bail};

use super::said::{Said, clocks};
use super::timemap::{Change, Span, merged, moved};
use super::{Edit, Report, clock, length_change, nothing, quote, seconds};
use crate::analyze::{self, CutPlan, CutReason, CutSettings};
use crate::ops::{self, Op};
use crate::project::{
    Anim, AssetKind, AssetRole, Clip, Item, Point, Project, TextPreset, TrackKind, VideoKind,
};
use crate::recipes::{self, count, speed_label};
use crate::transcript::TranscriptWord;

/// A cut that saves less than this is a splice for nothing, and running the action again would
/// find the same one.
const WORTH: f64 = 0.1;
/// Silence worth fast-forwarding keeps this much at normal speed on each side.
const EDGE: f64 = 0.2;

pub(super) fn settings(kind: VideoKind, tight: bool) -> CutSettings {
    if tight {
        return CutSettings::tight();
    }
    CutSettings {
        min_silence: if kind == VideoKind::Podcast {
            0.8
        } else {
            0.55
        },
        ..CutSettings::natural()
    }
}

/// The silences of `plan` that may go: only while a recorded voice is on, and never the quiet
/// start or end that a title or an end card is using.
pub(super) fn silences(plan: &CutPlan, said: &Said, p: &Project) -> Vec<(f64, f64)> {
    let words = &said.words.words;
    let first = words.first().map_or(0.0, |w| w.start);
    let last = words.iter().map(|w| w.end).fold(0.0, f64::max);
    let texts: Vec<&Item> = p
        .tracks
        .iter()
        .filter(|t| t.kind == TrackKind::Text && !t.hidden)
        .flat_map(|t| &t.items)
        .collect();
    plan.removed
        .iter()
        .filter(|r| r.reason == CutReason::Silence && !r.review)
        .flat_map(|r| {
            let (mut from, mut to) = (r.start, r.end);
            for text in &texts {
                if r.end <= first + 0.01 && text.start < to && text.end() > from {
                    from = from.max(text.end());
                }
                if r.start >= last - 0.01 && text.start < to && text.end() > from {
                    to = to.min(text.start);
                }
            }
            said.voiced(from, to).collect::<Vec<_>>()
        })
        .filter(|(a, b)| b - a >= WORTH)
        .collect()
}

pub(super) fn pauses(edit: &mut Edit) -> Result<Report> {
    let said = edit.said()?;
    let kind = edit.p.kind;
    let asked = edit.values.given("pace");
    let mut cuts = Vec::new();
    // A first draft has lost its long pauses already, so "cut the pauses" then means the short ones.
    for pace in [edit.values.choice("pace"), "tight"] {
        let plan = edit.plan(
            &said,
            &CutSettings {
                remove_fillers: false,
                remove_retakes: false,
                ..settings(kind, pace == "tight")
            },
        );
        cuts = silences(&plan, &said, &edit.p);
        if !cuts.is_empty() || asked.is_some() {
            break;
        }
    }
    if cuts.is_empty() {
        return nothing("There are no pauses left to cut.");
    }
    let n = cuts.len();
    let spans = merged(cuts);
    edit.reshape(&spans, true)?;
    edit.look_at = spans.first().map(|s| moved(&spans, s.from) - 1.0);
    Ok((format!("Cut {}", count(n, "pause")), None))
}

/// Repeated takes, false starts, stutters and ums: the clear ones and the ones to ask about.
pub(super) fn mistakes(plan: &CutPlan) -> (Vec<&analyze::Removal>, Vec<&analyze::Removal>) {
    plan.removed
        .iter()
        .filter(|r| r.reason != CutReason::Silence)
        .partition(|r| !r.review)
}

pub(super) fn retake_settings() -> CutSettings {
    CutSettings {
        min_silence: f64::INFINITY,
        ..CutSettings::natural()
    }
}

pub(super) fn retakes(edit: &mut Edit) -> Result<Report> {
    let said = edit.said()?;
    let plan = edit.plan(&said, &retake_settings());
    let (sure, maybe) = mistakes(&plan);
    let all = edit.values.choice("which") == "all";
    let chosen: Vec<_> = sure
        .iter()
        .copied()
        .chain(maybe.iter().copied().filter(|_| all))
        .collect();
    let left: Vec<_> = maybe.iter().filter(|_| !all).collect();
    if chosen.is_empty() {
        return nothing(match left.first() {
            Some(r) => format!(
                "Nothing is clearly said twice. {} at {} may be: say “cut all the retakes” to cut it.",
                quote(&r.text, 60),
                clock(r.start)
            ),
            None => "There are no ums in this edit, and nothing is said twice.".to_string(),
        });
    }
    let n = chosen.len();
    let fillers = chosen
        .iter()
        .filter(|r| r.reason == CutReason::Filler)
        .count();
    let spans = merged(
        chosen
            .iter()
            .flat_map(|r| said.voiced(r.start, r.end))
            .collect(),
    );
    edit.reshape(&spans, false)?;
    edit.look_at = spans.first().map(|s| moved(&spans, s.from) - 1.0);
    for r in left.iter().take(3) {
        edit.warnings.push(format!(
            "{} at {} may be said twice too.",
            quote(&r.text, 60),
            clock(moved(&spans, r.start))
        ));
    }
    let title = match (n - fillers, fillers) {
        (0, ums) => format!("Cut {}", count(ums, "um")),
        (takes, 0) => format!("Cut {}", count(takes, "retake")),
        (takes, ums) => format!("Cut {} and {}", count(takes, "retake"), count(ums, "um")),
    };
    Ok((title, None))
}

/// The stretch to cut for words said from `a` to `b`: with the pauses around them, less a breath.
pub(super) fn with_gap(words: &[TranscriptWord], a: f64, b: f64, end: f64) -> (f64, f64) {
    let before = words
        .iter()
        .filter(|w| w.start < a - 1e-6)
        .map(|w| w.end)
        .reduce(f64::max);
    let after = words.iter().map(|w| w.start).find(|s| *s >= b - 1e-6);
    let (left, right) = (before.unwrap_or(0.0).min(a), after.unwrap_or(end).max(b));
    // Keep one of the two pauses, at most a quarter second of it.
    let breath = (a - left).max(right - b).min(0.25);
    let from = if before.is_some() {
        left + breath * 0.5
    } else {
        0.0
    };
    let to = if after.is_some() {
        right - breath * 0.5
    } else {
        end
    };
    (from.min(a), to.max(b))
}

pub(super) fn phrase(edit: &mut Edit) -> Result<Report> {
    let words = edit.values.text("phrase").expect("required");
    let which = edit.values.choice("which");
    let said = edit.said()?;
    let times: Vec<(f64, f64)> = said.find(&words).iter().map(|r| said.time(r)).collect();
    let at = edit.scene.at;
    let chosen: Vec<(f64, f64)> = match (which, times.as_slice()) {
        (_, []) => bail!(said.not_said(&words)),
        ("all", all) => all.to_vec(),
        ("first", all) => all[..1].to_vec(),
        ("last", all) => all[all.len() - 1..].to_vec(),
        (_, [only]) => vec![*only],
        (_, several) => match several.iter().find(|(a, b)| (*a..=*b).contains(&at)) {
            Some(here) => vec![*here],
            None => bail!(
                "{} is said {} times, at {}. Say which one: first, last or all.",
                quote(&words, 40),
                several.len(),
                clocks(several)
            ),
        },
    };
    let end = edit.length();
    let spans = merged(
        chosen
            .iter()
            .map(|&(a, b)| with_gap(&said.words.words, a, b, end))
            .collect(),
    );
    edit.reshape(&spans, false)?;
    edit.look_at = spans.first().map(|s| moved(&spans, s.from) - 1.0);
    let times = match chosen.len() {
        1 => String::new(),
        n => format!(" {n} times"),
    };
    Ok((format!("Cut {}{times}", quote(&words, 40)), None))
}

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
}

/// The lengths people ask for.
const LENGTHS: [f64; 5] = [90.0, 60.0, 45.0, 30.0, 15.0];

pub(super) fn next_length(now: f64) -> Option<f64> {
    LENGTHS.into_iter().find(|l| *l < now * 0.9)
}

pub(super) fn shorter(edit: &mut Edit) -> Result<Report> {
    let now = edit.length();
    let Some(target) = edit.values.seconds("length").or_else(|| next_length(now)) else {
        return nothing(format!("It is only {} long already.", seconds(now)));
    };
    if now <= target * 1.05 {
        return nothing(format!("It is already {} long.", seconds(now)));
    }
    let said = if recipes::speakers(&edit.p).is_empty() {
        None
    } else {
        match edit.said() {
            // Shots with only the wind in them are shots.
            Err(error) if error.is::<recipes::NobodySpeaks>() => None,
            said => Some(said?),
        }
    };
    let spans = match &said {
        Some(said) if said.words.words.len() >= 8 => shorter_talk(edit, said, target)?,
        _ => shorter_shots(edit, target)?,
    };
    edit.reshape(&spans, false)?;
    let after = edit.length();
    if (after - target).abs() > target * 0.05 {
        edit.warnings.push(format!(
            "{} is as close to {} as whole sentences get.",
            seconds(after),
            seconds(target)
        ));
    }
    edit.look_at = Some(0.0);
    Ok((format!("Made it {}", seconds(after)), None))
}

/// Sentences to drop so the strongest ones fill `target` seconds, in the order they were said.
fn shorter_talk(edit: &mut Edit, said: &Said, target: f64) -> Result<Vec<Span>> {
    let kind = edit.p.kind;
    let end = edit.length();
    let cut_with = |tight: bool| {
        let plan = edit.plan(
            said,
            &CutSettings {
                remove_fillers: true,
                remove_retakes: true,
                ..settings(kind, tight)
            },
        );
        let wrong: Vec<(f64, f64)> = (mistakes(&plan).0.iter())
            .flat_map(|r| said.voiced(r.start, r.end))
            .collect();
        (silences(&plan, said, &edit.p), wrong)
    };
    let (pauses, wrong) = cut_with(false);
    let without = merged(wrong.clone());
    let natural = merged([pauses.clone(), wrong].concat());
    if moved(&natural, end) <= target && moved(&without, end) >= target {
        // Every line fits once some of the pauses are gone.
        let over = moved(&without, end) - target;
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
    let mut best: Option<(f64, Vec<Span>)> = None;
    // Whole sentences first. Only when none of them fit does a long one end at a comma.
    for clauses in [false, true] {
        for trims in [&natural, &tight] {
            let units = lines(said, trims, clauses);
            let mut aim = target;
            for _ in 0..4 {
                let Some(kept) = choose(&units, aim) else {
                    break;
                };
                let spans = without_the_rest(&units, &kept, trims, said, end);
                let length = moved(&spans, end);
                let miss = (length - target).abs();
                if best.as_ref().is_none_or(|b| miss < b.0 - 0.01) {
                    best = Some((miss, spans));
                }
                if miss <= target * 0.05 {
                    return Ok(best.expect("just set").1);
                }
                aim += target - length;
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
        Some((miss, spans)) if miss < end - target => Ok(spans),
        _ => bail!(
            "No line in this edit fits {}. Try a longer time.",
            seconds(target)
        ),
    }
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

fn lines(said: &Said, trims: &[Span], clauses: bool) -> Vec<Unit> {
    let sentences = said.words.sentences();
    let strong = analyze::strengths(&said.words, &sentences);
    let words = &said.words.words;
    let mut units = Vec::new();
    for (sentence, line) in sentences.iter().zip(strong) {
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
            });
            first = i + 1;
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
        }
        together
    });
    units
}

/// The units that together last closest to `target` within a twentieth of it, worth the most.
/// Without any such set, those closest to it. `None` without units.
fn choose(units: &[Unit], target: f64) -> Option<Vec<bool>> {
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
    for unit in units {
        let size = ((unit.len / step).round() as usize).max(1);
        let mut next = vec![[NONE; 2]; bins];
        let mut back = vec![[0u8; 2]; bins];
        for (bin, ends) in best.iter().enumerate() {
            for (before, &value) in ends.iter().enumerate() {
                if value == NONE {
                    continue;
                }
                if value > next[bin][0] {
                    next[bin][0] = value;
                    back[bin][0] = before as u8;
                }
                let at = bin + size;
                if at < bins {
                    let worth = 0.3 + unit.worth
                        - if unit.follows && before == 0 {
                            0.6
                        } else {
                            0.0
                        }
                        + if before == 1 { 0.05 } else { 0.0 };
                    let value = value + worth * unit.len;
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

/// An edit nobody talks in: whole shots go, so the cuts stay where the music put them. The first
/// and the last shot and the first time a clip is seen are worth more.
fn shorter_shots(edit: &mut Edit, target: f64) -> Result<Vec<Span>> {
    let items = &edit.p.main().items;
    let last = items.len() - 1;
    let mut seen = std::collections::HashSet::new();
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
            }
        })
        .collect();
    let kept = choose(&units, target).unwrap_or_default();
    let spans = merged(
        units
            .iter()
            .zip(&kept)
            .filter(|(_, kept)| !**kept)
            .map(|(unit, _)| (unit.from, unit.to))
            .collect(),
    );
    let end = edit.length();
    if spans.is_empty() || (moved(&spans, end) - target).abs() > target * 0.25 {
        // One long shot, or shots too long to drop: it ends where the time is up.
        return Ok(vec![Span::cut(target, end)]);
    }
    Ok(spans)
}

/// The stretch an action works on: the words of `phrase`, `from` and `to`, the selected clip, or
/// two seconds from the playhead inside its clip.
fn stretch(edit: &mut Edit) -> Result<(f64, f64)> {
    let end = edit.length();
    if let Some(phrase) = edit.values.text("phrase") {
        let at = edit.scene.at;
        let (a, b) = edit.said()?.once(&phrase, at)?;
        return Ok((a, b));
    }
    let (from, to) = (edit.values.seconds("from"), edit.values.seconds("to"));
    let selected = edit
        .scene
        .selection
        .iter()
        .find_map(|id| edit.p.main().items.iter().find(|item| item.id == *id));
    let (a, b) = match (from, to, selected) {
        (Some(a), Some(b), _) => (a, b),
        (Some(a), None, _) => (a, a + 2.0),
        (None, Some(b), _) => (b - 2.0, b),
        (None, None, Some(item)) => (item.start, item.end()),
        (None, None, None) => {
            let at = edit.scene.at.min(end - 0.1);
            let clip = edit.p.main_at(at).map(|(_, item)| (item.start, item.end()));
            let (start, stop) = clip.unwrap_or((0.0, end));
            let from = at.min(stop - 2.0).max(start);
            (from, (from + 2.0).min(stop))
        }
    };
    let (a, b) = (a.max(0.0), b.min(end));
    if b - a < 0.1 {
        bail!(
            "Choose a part inside the video, which is {} long.",
            super::clock(end)
        );
    }
    Ok((a, b))
}

pub(super) fn slow_motion(edit: &mut Edit) -> Result<Report> {
    let speed = edit.values.number("speed");
    change_speed(edit, speed, "Slowed down")
}

pub(super) fn speed_up(edit: &mut Edit) -> Result<Report> {
    let speed = edit.values.number("speed");
    change_speed(edit, speed, "Sped up")
}

fn change_speed(edit: &mut Edit, by: f64, verb: &str) -> Result<Report> {
    let (from, to) = stretch(edit)?;
    let before = edit.length();
    let inside = |item: &&Item| item.start < to - 0.01 && item.end() > from + 0.01;
    let speeds: Vec<f64> = edit
        .p
        .main()
        .items
        .iter()
        .filter(inside)
        .filter_map(|item| Some(item.clip()?.speed * by))
        .collect();
    if speeds.iter().any(|s| !(0.1..=16.0).contains(s)) {
        bail!("That part would play faster or slower than VeeCut can.");
    }
    let change = Change::Speed { by, mute: false };
    edit.reshape(&[Span { from, to, change }], false)?;
    let new_to = from + (to - from) / by;
    edit.changed = edit
        .p
        .main()
        .items
        .iter()
        .filter(|item| item.start >= from - 0.01 && item.end() <= new_to + 0.01)
        .map(|item| item.id.clone())
        .collect();
    edit.look_at = Some(from);
    let choppy = by < 1.0
        && edit.changed.iter().any(|id| {
            let item = edit.p.item(id).and_then(Item::clip);
            item.is_some_and(|clip| {
                edit.p.asset(&clip.asset).is_some_and(|asset| {
                    asset.kind == AssetKind::Video && asset.fps * clip.speed < 14.0
                })
            })
        });
    if choppy {
        edit.warnings
            .push("The clip has few frames, so slow motion may look choppy.".into());
    }
    if from < 0.05 && to > before - 0.05 {
        let change = length_change(before, edit.length());
        return Ok((
            format!("{verb} the video"),
            Some(format!("{by}×, {change}")),
        ));
    }
    Ok((
        format!("{verb} {}", seconds(to - from)),
        Some(format!("{by}× from {}", clock(from))),
    ))
}

/// Stretches at least `least` long where nobody talks, in a recording of somebody who does or in a
/// clip that was muted for that.
pub(super) fn waiting(plan: &CutPlan, said: &Said, least: f64) -> Vec<(f64, f64)> {
    plan.removed
        .iter()
        .filter(|r| r.reason == CutReason::Silence && !r.review)
        .flat_map(|r| said.quiet(r.start, r.end).collect::<Vec<_>>())
        .map(|(a, b)| (a + EDGE, b - EDGE))
        .filter(|(a, b)| b - a >= least)
        .collect()
}

/// Where a clip at least `least` long plays without sound and nobody talks over it, although VeeCut
/// cannot count it as quiet: words are in it, or nobody has listened to it.
fn silent_clip(p: &Project, said: &Said, least: f64) -> Option<f64> {
    let still = |from: f64, to: f64| {
        let talks = |w: &TranscriptWord| w.start < to - 0.1 && w.end > from + 0.1;
        !said.words.words.iter().any(talks) && said.quiet(from, to).next().is_none()
    };
    let main = &p.main().items;
    let found = main.iter().find(|item| {
        let clip = item.clip().filter(|clip| (clip.speed - 1.0).abs() < 0.01);
        let video = |clip: &Clip| p.asset(&clip.asset).filter(|a| a.kind == AssetKind::Video);
        let silent = |clip| video(clip).is_some_and(|asset| clip.muted || !asset.has_audio);
        clip.is_some_and(silent) && item.duration >= least && still(item.start, item.end())
    });
    found.map(|item| item.start)
}

pub(super) fn speed_silence(edit: &mut Edit) -> Result<Report> {
    let least = edit.values.seconds("from").unwrap_or(2.0);
    let most = edit.values.number("speed");
    let said = edit.said()?;
    let plan = edit.plan(
        &said,
        &CutSettings {
            remove_fillers: false,
            remove_retakes: false,
            ..CutSettings::natural()
        },
    );
    let quiet = waiting(&plan, &said, least);
    let silent = silent_clip(&edit.p, &said, least).map(|at| {
        format!(
            "The clip at {} has no sound, so it plays on as it is. Select it and say “speed this up”.",
            clock(at)
        )
    });
    if quiet.is_empty() {
        let nobody = format!(
            "Nobody stays quiet for more than {} in this edit.",
            seconds(least)
        );
        return nothing(silent.map_or(nobody.clone(), |silent| format!("{nobody} {silent}")));
    }
    edit.warnings.extend(silent);
    let spans: Vec<Span> = quiet
        .iter()
        .map(|&(from, to)| Span {
            from,
            to,
            change: Change::Speed {
                by: ((to - from) / 1.5).clamp(2.0, most.max(2.0)).round(),
                mute: true,
            },
        })
        .collect();
    edit.reshape(&spans, false)?;
    for span in &spans {
        let Change::Speed { by, .. } = span.change else {
            continue;
        };
        let start = moved(&spans, span.from);
        let done = ops::apply(
            &mut edit.p,
            &Op::AddText {
                text: format!("{by}× SPEED"),
                start,
                duration: (span.to - span.from) / by,
                preset: TextPreset::Label,
                position: Some(Point::new(0.5, 0.92)),
                style: Some(speed_label()),
                anim_in: Some(Anim::Fade),
                anim_out: Some(Anim::Fade),
                track: None,
            },
        )?;
        edit.changed.extend(done.items);
    }
    edit.look_at = spans.first().map(|s| moved(&spans, s.from));
    Ok((
        format!("Sped up {}", count(spans.len(), "quiet part")),
        None,
    ))
}

/// Whether the voice is the picture's own sound. A narration over pictures is not.
pub(super) fn on_camera(p: &Project) -> bool {
    p.main().items.iter().filter_map(Item::clip).any(|clip| {
        !clip.muted
            && p.asset(&clip.asset)
                .is_some_and(|a| a.role == AssetRole::Source && a.has_audio)
    })
}
