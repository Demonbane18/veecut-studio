//! Cutting and timing: pauses, retakes, phrases, a target length, slow motion.

use anyhow::{Result, bail};

use super::said::{Said, clocks};
use super::timemap::{Change, Span, merged, moved};
use super::{Edit, Report, clock, length_change, nothing, quote, seconds};
use crate::analyze::{self, CutPlan, CutReason, CutSettings};
use crate::ops::{self, Op};
use crate::project::{
    Anim, AssetKind, AssetRole, Clip, Item, Project, TextPreset, TrackKind, VideoKind,
};
use crate::recipes::{count, speed_label, speed_place};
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
        remove_told_twice: true,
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
                "Nothing is clearly said twice. {} at {}{} may be: say “cut all the retakes” to cut it.",
                quote(&r.text, 60),
                clock(r.start),
                again(r, |t| t)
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
            "{} at {}{} may be said twice too.",
            quote(&r.text, 60),
            clock(moved(&spans, r.start)),
            again(r, |t| moved(&spans, t))
        ));
    }
    let title = match (n - fillers, fillers) {
        (0, ums) => format!("Cut {}", count(ums, "um")),
        (takes, 0) => format!("Cut {}", count(takes, "retake")),
        (takes, ums) => format!("Cut {} and {}", count(takes, "retake"), count(ums, "um")),
    };
    Ok((title, None))
}

/// " and 2:18", when the same is said again by then. `now` is where a time is after the cuts.
fn again(r: &analyze::Removal, now: impl Fn(f64) -> f64) -> String {
    let at = clock(now(r.start));
    let times = r.again.map(|again| clock(now(again)));
    let times = times.filter(|again| *again != at);
    times.map_or_else(String::new, |again| format!(" and {again}"))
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
    let place = speed_place(&edit.p.canvas);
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
                position: Some(place),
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
