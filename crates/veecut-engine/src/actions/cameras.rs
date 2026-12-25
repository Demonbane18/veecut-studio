//! Which of several cameras of the same talk is on, and whom the crop of one shows.

use std::collections::HashMap;

use anyhow::{Context, Result, bail};
use serde_json::json;

use super::picture::{keep_clear, reframe};
use super::{Edit, Report, clock, nothing};
use crate::analyze::{self, MIN_PIECE};
use crate::ops::{self, Op};
use crate::project::{Camera, Item, Turn};
use crate::recipes::{self, count, speaker};
use crate::transcript::TranscriptWord;

/// One camera of the talk: its recording, and what to add to a second of the talk's sound to get
/// the same moment of it.
struct Angle {
    asset: String,
    offset: f64,
}

/// A stretch of the main track that shows one of the cameras, and the second of the talk it
/// starts with.
struct Shown {
    start: f64,
    end: f64,
    camera: usize,
    talk: f64,
    speed: f64,
}

/// A change this near to one that is there already means that one.
const NEAR: f64 = 1.0;

pub(super) fn switch(edit: &mut Edit) -> Result<Report> {
    let wanted = edit.values.choice("camera");
    let cameras = cameras(edit)?;
    if cameras.len() < 2 {
        return match wanted {
            "speaker" => follow_speaker(edit),
            _ => bail!("This edit has one camera. Start a podcast with all of its cameras."),
        };
    }
    let shown = shown(edit, &cameras);
    if shown.is_empty() {
        bail!("None of the cameras is on the main track.");
    }
    let words = words(edit);
    let (from, to) = stretch(edit, &shown, &words, matches!(wanted, "speaker" | "turns"))?;
    let talk = |t: f64| {
        let near = |s: &&Shown| (s.start - t).max(t - s.end).max(0.0);
        let shot = shown.iter().min_by(|a, b| near(a).total_cmp(&near(b)));
        let shot = shot.expect("there are some");
        shot.talk + (t - shot.start) * shot.speed
    };
    let on = shown.iter().rfind(|shot| shot.start <= from + 1e-6);
    let on = on.unwrap_or(&shown[0]).camera;
    // Which camera from which second of the talk on.
    let plan: Vec<(f64, usize)> = match wanted {
        "speaker" => speakers(edit, &cameras, &words)?,
        "turns" => {
            let every = edit.values.seconds("every").unwrap_or(speaker::RHYTHM);
            speaker::in_turns(&words, (talk(from), talk(to)), every, cameras.len(), on)
        }
        "other" => vec![(f64::MIN, (on + 1) % cameras.len())],
        number => {
            let camera = number.parse::<usize>().context("a camera has a number")? - 1;
            if camera >= cameras.len() {
                bail!("This edit has {} cameras.", cameras.len());
            }
            vec![(f64::MIN, camera)]
        }
    };
    let missed = lay(edit, &cameras, &shown, &plan, (from, to))?;
    if edit.changed.is_empty() {
        return match missed {
            Some(at) => bail!("The other camera was not recording at {}.", clock(at)),
            None => nothing("That camera is on there already."),
        };
    }
    if let Some(at) = missed {
        let at = clock(at);
        (edit.warnings).push(format!("The other camera was not recording at {at}."));
    }
    keep_clear(edit)?;
    reframe(edit)?;
    edit.look_at = Some(from);
    let place = format!("{} to {}", clock(from), clock(to));
    let changes = |edit: &Edit| {
        let now = self::shown(edit, &cameras);
        let changes = now.windows(2).filter(|w| w[0].camera != w[1].camera);
        count(changes.count(), "change")
    };
    Ok(match wanted {
        "speaker" => ("Now shows whoever speaks".into(), Some(changes(edit))),
        "turns" => ("The cameras take turns".into(), Some(changes(edit))),
        _ => (format!("Switched to camera {}", plan[0].1 + 1), Some(place)),
    })
}

/// "Whoever speaks" in a recording by itself: the crop goes to them.
fn follow_speaker(edit: &mut Edit) -> Result<Report> {
    let main = edit.p.main().items.iter();
    let clips = main.filter_map(|item| Some((item.id.clone(), item.clip()?.asset.clone())));
    let clips: Vec<(String, String)> = clips.collect();
    if !clips
        .iter()
        .any(|(_, asset)| speaker::cropped(&edit.p, asset))
    {
        bail!("The whole picture shows, so everybody is in it. Make it vertical first.");
    }
    // Faces from before VeeCut knew whose they are do not tell who speaks.
    let unknown = |(id, asset): &(String, String)| {
        (!edit.p.cameras.contains_key(asset)).then(|| (id.clone(), asset.clone()))
    };
    let (ids, assets): (Vec<String>, Vec<String>) = clips.iter().filter_map(unknown).unzip();
    let faces = edit.p.faces.clone();
    edit.p.faces.retain(|asset, _| !assets.contains(asset));
    edit.find_faces_on(&ids)?;
    if edit.p.cameras.is_empty() {
        edit.p.faces = faces;
        return nothing("VeeCut sees one person here.");
    }
    let before = edit.p.main().clone();
    let unsure = recipes::follow(&mut edit.p)?;
    if *edit.p.main() == before {
        return nothing("The picture shows whoever speaks already.");
    }
    let mut aimed = edit.p.clone();
    recipes::aim_clips_at_faces(&mut aimed);
    edit.p = aimed;
    edit.warnings.extend(recipes::unsure_note(&unsure));
    keep_clear(edit)?;
    reframe(edit)?;
    edit.look_at = Some(edit.scene.at);
    Ok(("Now shows whoever speaks".into(), Some(String::new())))
}

/// The cameras of the talk. In an edit from before VeeCut kept their offsets it lines them up
/// again, by their sound.
fn cameras(edit: &mut Edit) -> Result<Vec<Angle>> {
    let known = |edit: &Edit| -> Vec<Angle> {
        let cameras = edit.p.assets.iter().filter_map(|asset| {
            Some(Angle {
                asset: asset.id.clone(),
                offset: edit.p.cameras.get(&asset.id)?.offset?,
            })
        });
        cameras.collect()
    };
    let cameras = known(edit);
    if !cameras.is_empty() {
        return Ok(cameras);
    }
    (edit.progress)("Lining up the cameras");
    let offsets = recipes::line_up(&edit.p, edit.scene.dir())?;
    let mut all = edit.p.cameras.clone();
    for (asset, offset) in offsets {
        all.entry(asset).or_default().offset = Some(offset);
    }
    set_cameras(edit, all)?;
    Ok(known(edit))
}

fn set_cameras(edit: &mut Edit, cameras: std::collections::BTreeMap<String, Camera>) -> Result<()> {
    if cameras != edit.p.cameras {
        let set = Op::Set {
            path: "/cameras".into(),
            value: json!(cameras),
        };
        ops::apply(&mut edit.p, &set)?;
    }
    Ok(())
}

/// The words of the talk, in its own seconds. None when nobody has listened to it yet.
fn words(edit: &Edit) -> Vec<TranscriptWord> {
    let heard = recipes::heard(edit.scene.dir(), &edit.p).unwrap_or_default();
    heard.into_iter().next().map_or_else(Vec::new, |t| t.words)
}

fn shown(edit: &Edit, cameras: &[Angle]) -> Vec<Shown> {
    let number: HashMap<&str, usize> = (cameras.iter().enumerate())
        .map(|(k, camera)| (camera.asset.as_str(), k))
        .collect();
    let items = edit.p.main().items.iter();
    let shots = items.filter_map(|item| {
        let clip = item.clip()?;
        let camera = *number.get(clip.asset.as_str())?;
        Some(Shown {
            start: item.start,
            end: item.end(),
            camera,
            talk: clip.src_in - cameras[camera].offset,
            speed: clip.speed,
        })
    });
    shots.collect()
}

/// What to change, in timeline seconds: what was asked for, else the selected clips, else the
/// whole edit or, as when somebody switches live, from the playhead to the next change.
fn stretch(
    edit: &mut Edit,
    shown: &[Shown],
    words: &[TranscriptWord],
    whole: bool,
) -> Result<(f64, f64)> {
    let main = |id: &String| {
        let item = edit.p.main().items.iter().find(|item| item.id == *id)?;
        Some((item.start, item.end()))
    };
    let picked: Vec<(f64, f64)> = edit.scene.selection.iter().filter_map(main).collect();
    let given = |id| edit.values.seconds(id);
    let (from, to) = (given("from"), given("to"));
    let end = edit.length();
    if from.is_none() && to.is_none() {
        if !picked.is_empty() {
            let from = picked.iter().map(|p| p.0).fold(f64::MAX, f64::min);
            return Ok((from, picked.iter().map(|p| p.1).fold(0.0, f64::max)));
        }
        if whole {
            return Ok((0.0, end));
        }
    }
    let at = from.unwrap_or(match to {
        Some(_) => 0.0,
        None => edit.scene.at,
    });
    let here = shown.iter().rposition(|shot| shot.start <= at);
    let here = here.unwrap_or(0);
    let mut first = here;
    while first > 0 && shown[first - 1].camera == shown[here].camera {
        first -= 1;
    }
    let next = shown[here..]
        .iter()
        .find(|shot| shot.camera != shown[here].camera);
    let until = to.unwrap_or(next.map_or(end, |shot| shot.start)).min(end);
    // Not in the middle of a word: where one ends nearby, or with the camera that is on.
    let shot = &shown[here];
    let gaps = words.windows(2).filter_map(|w| {
        let gap = w[1].start.max(w[0].end);
        (gap >= shot.talk).then(|| shot.start + (gap - shot.talk) / shot.speed)
    });
    let starts = [shown[first].start, shot.start, shot.end];
    let away = |t: &f64| (t - at).abs();
    let near = |all: &mut dyn Iterator<Item = f64>| {
        all.filter(|t| away(t) < NEAR && *t < until - MIN_PIECE)
            .min_by(|a, b| away(a).total_cmp(&away(b)))
    };
    let exact = from.is_some();
    let start = match exact {
        true => at,
        false => near(&mut starts.into_iter())
            .or_else(|| near(&mut gaps.into_iter()))
            .unwrap_or(at),
    };
    if until - start < 0.1 {
        bail!(
            "Choose a part inside the video, which is {} long.",
            clock(end)
        );
    }
    Ok((start, until))
}

/// Which camera shows the one who speaks, from which second of the talk on. The mouths tell when
/// nothing is known yet.
fn speakers(
    edit: &mut Edit,
    cameras: &[Angle],
    words: &[TranscriptWord],
) -> Result<Vec<(f64, usize)>> {
    let dir = edit.scene.dir();
    let length = |edit: &Edit| {
        let lengths = cameras
            .iter()
            .filter_map(|camera| Some(edit.p.asset(&camera.asset)?.duration - camera.offset));
        lengths.fold(0.0, f64::max)
    };
    let length = length(edit);
    let known = |edit: &Edit| {
        let turns = |camera: &Angle| (edit.p.cameras.get(&camera.asset)).map(|c| c.turns.clone());
        let mut all: Vec<(f64, f64, usize)> = (cameras.iter().enumerate())
            .flat_map(|(k, camera)| {
                let own = turns(camera).unwrap_or_default().into_iter();
                own.map(move |t| (t.from - camera.offset, t.to - camera.offset, k))
            })
            .collect();
        all.sort_by(|a, b| a.0.total_cmp(&b.0));
        all
    };
    let mut wide = None;
    if known(edit).is_empty() {
        let mut seen = Vec::new();
        for camera in cameras {
            edit.gate()?;
            (edit.progress)("Looking for who speaks");
            let asset = edit.p.asset(&camera.asset).context("the camera is gone")?;
            let file = edit.p.asset_path(dir, asset);
            seen.push(speaker::look(&file, (0.0, f64::INFINITY), edit.stop)?);
        }
        let angles: Vec<speaker::Angle> = (seen.iter().zip(cameras))
            .map(|(seen, camera)| speaker::Angle {
                seen,
                offset: camera.offset,
            })
            .collect();
        let Some(found) = speaker::speakers(&angles, words, length) else {
            bail!("VeeCut cannot tell who speaks here. Say “switch cameras every 10 seconds”.");
        };
        wide = found.wide;
        let mut all = edit.p.cameras.clone();
        for (k, camera) in cameras.iter().enumerate() {
            let own = found.turns.iter().filter(|turn| turn.2 == Some(k));
            let turns = own.map(|&(from, to, _)| Turn {
                from: from + camera.offset,
                to: to + camera.offset,
                ..Turn::default()
            });
            all.entry(camera.asset.clone()).or_default().turns = turns.collect();
        }
        set_cameras(edit, all)?;
    }
    // Between them nobody in the pictures speaks.
    let mut turns: Vec<(f64, f64, Option<usize>)> = Vec::new();
    let mut at = 0.0;
    for (from, to, who) in known(edit) {
        if from - at > 0.01 {
            turns.push((at, from, None));
        }
        turns.push((from, to, Some(who)));
        at = to;
    }
    if length - at > 0.01 {
        turns.push((at, length, None));
    }
    Ok(speaker::Speakers { turns, wide }.shots(words, cameras.len()))
}

/// Shows the cameras of `plan` between `from` and `to`. Returns the first moment one of them was
/// not recording, where the camera stays that is on.
fn lay(
    edit: &mut Edit,
    cameras: &[Angle],
    shown: &[Shown],
    plan: &[(f64, usize)],
    (from, to): (f64, f64),
) -> Result<Option<f64>> {
    let planned = |talk: f64| {
        plan.iter()
            .rev()
            .find(|(start, _)| *start <= talk)
            .unwrap_or(&plan[0])
            .1
    };
    // Where a camera that is wanted then starts or stops recording, the change waits for it.
    let lengths: Vec<f64> = (cameras.iter())
        .map(|camera| (edit.p.asset(&camera.asset)).map_or(0.0, |asset| asset.duration))
        .collect();
    let limits = cameras.iter().enumerate().flat_map(|(k, camera)| {
        let limits = [-camera.offset, lengths[k] - camera.offset];
        limits.into_iter().filter(move |&talk| planned(talk) == k)
    });
    let limits: Vec<f64> = limits.collect();
    let mut cuts = vec![from, to];
    for shot in shown {
        let on = |talk: f64| shot.start + (talk - shot.talk) / shot.speed;
        cuts.extend(
            limits
                .iter()
                .map(|&talk| on(talk))
                .filter(|&t| t > from && t < to),
        );
        cuts.extend(plan.iter().map(|&(talk, _)| on(talk)).filter(|&t| {
            t > from + MIN_PIECE
                && t < to - MIN_PIECE
                && t - shot.start >= MIN_PIECE
                && shot.end - t >= MIN_PIECE
        }));
    }
    cuts.sort_by(f64::total_cmp);
    cuts.dedup_by(|a, b| *a - *b < 1e-6);
    let inside = |t: &f64| {
        let shot = shown.iter().find(|shot| shot.start < *t && *t < shot.end);
        shot.is_some_and(|shot| *t - shot.start > 0.02 && shot.end - *t > 0.02)
    };
    let splits: Vec<Op> = (cuts.into_iter().filter(inside))
        .map(|at| Op::Split {
            at,
            track: Some("main".into()),
        })
        .collect();
    ops::apply_all(&mut edit.p, &splits)?;
    let (mut ops, mut missed) = (Vec::new(), None);
    for item in &edit.p.main().items {
        let middle = (item.start + item.end()) / 2.0;
        let Some(clip) = item.clip().filter(|_| from <= middle && middle <= to) else {
            continue;
        };
        let Some(now) = cameras.iter().position(|camera| camera.asset == clip.asset) else {
            continue;
        };
        let talk = clip.src_in - cameras[now].offset;
        // Next to a cut the camera changes with the cut.
        let long = item.duration * clip.speed;
        let camera = planned(talk + MIN_PIECE.min(long / 2.0));
        if camera == now {
            continue;
        }
        let Angle { asset, offset } = &cameras[camera];
        let src_in = talk + offset;
        let recorded = lengths[camera];
        if src_in < -0.05 || src_in + long > recorded + 0.05 {
            missed.get_or_insert(item.start);
            continue;
        }
        let faces = edit
            .p
            .faces
            .get(asset)
            .filter(|_| speaker::cropped(&edit.p, asset));
        ops.push(Op::Patch {
            item: item.id.clone(),
            patch: json!({
                "asset": asset,
                "src_in": src_in.clamp(0.0, (recorded - long).max(0.0)),
                "focus": faces.and_then(|track| analyze::focus(track)),
            }),
        });
        edit.changed.push(item.id.clone());
    }
    ops::apply_all(&mut edit.p, &ops)?;
    rejoin(edit, (from, to))?;
    Ok(missed)
}

/// Makes one clip again of pieces between `from` and `to` that go on where the one before stops,
/// so that changing the cameras a few times leaves no cuts behind.
fn rejoin(edit: &mut Edit, (from, to): (f64, f64)) -> Result<()> {
    let mut items: Vec<Item> = Vec::new();
    for item in &edit.p.main().items {
        let within = from - 0.01 <= item.start && item.start <= to + 0.01;
        if let Some(last) = items.last_mut().filter(|_| within)
            && let (Some(before), Some(clip)) = (last.clip(), item.clip())
            && (before.src_out(last.duration) - clip.src_in).abs() < 0.001
            && before.zooms.is_empty()
            && before.ken_burns.is_none()
            && last.motion.is_none()
        {
            let mut same = item.clone();
            same.id.clone_from(&last.id);
            (same.start, same.duration) = (last.start, last.duration);
            if let Some(clip) = same.clip_mut() {
                clip.src_in = before.src_in;
            }
            if same == *last {
                last.duration += item.duration;
                continue;
            }
        }
        items.push(item.clone());
    }
    if items.len() < edit.p.main().items.len() {
        let set = Op::Set {
            path: "/tracks/0/items".into(),
            value: json!(items),
        };
        ops::apply(&mut edit.p, &set)?;
    }
    Ok(())
}
