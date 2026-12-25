//! Which of several cameras of the same talk is on, and whom the crop of one shows.

use anyhow::{Context, Result, anyhow, bail};
use serde_json::json;

use super::picture::{WHOLE, keep_clear, reframe};
use super::{Edit, Report, clock, nothing, text};
use crate::analyze::{self, MIN_PIECE};
use crate::derive;
use crate::ops::{self, Op};
use crate::project::{Camera, Clip, Item, KenBurns, Point, TrackKind, Turn, Zoom};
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
    let plan = match wanted {
        "speaker" | "turns" => while_recorded(edit, &cameras, &shown, &words, plan),
        _ => plan,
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
    keep_clear(edit, &[(from, to)])?;
    reframe(edit, &[(from, to)])?;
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
    let unsure = recipes::follow(&mut edit.p, &[])?;
    if *edit.p.main() == before {
        return nothing("The picture shows whoever speaks already.");
    }
    let mut aimed = edit.p.clone();
    recipes::aim_clips_at_faces(&mut aimed);
    recipes::faces::keep_whole(&mut aimed, &[])?;
    edit.p = aimed;
    edit.warnings.extend(recipes::unsure_note(&unsure));
    keep_clear(edit, WHOLE)?;
    reframe(edit, WHOLE)?;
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

/// The recording a clip shows and where in it the clip starts, of those `wanted` picks. A clip that
/// was stabilized or follows somebody plays a file made from the recording.
fn filmed(edit: &Edit, clip: &Clip, wanted: impl Fn(&str) -> bool) -> Option<(String, f64)> {
    let (mut asset, mut at) = (clip.asset.clone(), clip.src_in);
    while !wanted(&asset) {
        let made = derive::made_from(&edit.p, edit.scene.dir(), &asset)?;
        if !made.tool.keeps_time() || made.asset == asset {
            return None;
        }
        (asset, at) = (made.asset, at + made.from);
    }
    Some((asset, at))
}

/// A clip on the main track of an edit with several cameras.
struct Shot {
    camera: usize,
    /// The second of the talk its picture starts with.
    shows: f64,
    /// The one people hear then, on the voice's own track. A clip that slipped shows another.
    hears: f64,
}

impl Shot {
    fn of(edit: &Edit, cameras: &[Angle], item: &Item) -> Option<Shot> {
        let clip = item.clip()?;
        let number = |asset: &str| cameras.iter().position(|camera| camera.asset == asset);
        let (asset, at) = filmed(edit, clip, |asset| number(asset).is_some())?;
        let camera = number(&asset)?;
        let shows = at - cameras[camera].offset;
        let voice = recipes::speakers(&edit.p).first().map(|asset| &asset.id);
        let middle = item.duration / 2.0;
        let tracks = edit.p.tracks.iter().skip(1);
        let mut sounds = tracks
            .filter(|track| track.kind == TrackKind::Audio && !track.hidden)
            .flat_map(|track| &track.items);
        let hears = sounds.find_map(|sound| {
            let heard = sound.clip().filter(|clip| Some(&clip.asset) == voice)?;
            let into = item.start + middle - sound.start;
            let within = (0.0..sound.duration).contains(&into) && !heard.muted;
            within.then_some(heard.src_in + into * heard.speed - middle * clip.speed)
        });
        Some(Shot {
            camera,
            shows,
            hears: hears.unwrap_or(shows),
        })
    }

    /// Whether the picture is so far from the sound that people notice.
    fn slipped(&self) -> bool {
        (self.shows - self.hears).abs() > 0.08
    }
}

fn shown(edit: &Edit, cameras: &[Angle]) -> Vec<Shown> {
    let items = edit.p.main().items.iter();
    let shots = items.filter_map(|item| {
        let shot = Shot::of(edit, cameras, item)?;
        Some(Shown {
            start: item.start,
            end: item.end(),
            camera: shot.camera,
            talk: shot.hears,
            speed: item.clip()?.speed,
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

/// `plan` with another camera where the one it wants was not recording.
fn while_recorded(
    edit: &Edit,
    cameras: &[Angle],
    shown: &[Shown],
    words: &[TranscriptWord],
    plan: Vec<(f64, usize)>,
) -> Vec<(f64, usize)> {
    let on: Vec<(f64, f64)> = (cameras.iter())
        .map(|camera| {
            let long = edit.p.asset(&camera.asset).map_or(0.0, |a| a.duration);
            (-camera.offset, long - camera.offset)
        })
        .collect();
    // The rest of the talk is cut out, so no camera has to be on for it.
    let last = |shot: &Shown| shot.talk + (shot.end - shot.start) * shot.speed;
    let end = shown.iter().map(last).fold(0.0, f64::max);
    let ends = plan.iter().skip(1).map(|shot| shot.0).chain([end]);
    let shots = plan.iter().zip(ends).map(|(shot, to)| (shot.0, to, shot.1));
    let shown = speaker::recorded(shots.collect(), &on, words);
    match shown.is_empty() {
        true => plan,
        false => shown.into_iter().map(|(from, _, k)| (from, k)).collect(),
    }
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
    let (mut gone, mut cut_out, mut slipped) = (Vec::new(), Vec::new(), 0);
    for item in &edit.p.main().items {
        let middle = (item.start + item.end()) / 2.0;
        let Some(clip) = item.clip().filter(|_| from <= middle && middle <= to) else {
            continue;
        };
        let Some(shot) = Shot::of(edit, cameras, item) else {
            continue;
        };
        let talk = shot.hears;
        // Next to a cut the camera changes with the cut.
        let long = item.duration * clip.speed;
        let camera = planned(talk + MIN_PIECE.min(long / 2.0));
        if camera == shot.camera && !shot.slipped() {
            continue;
        }
        let Angle { asset, offset } = &cameras[camera];
        let src_in = talk + offset;
        let recorded = lengths[camera];
        if src_in < -0.05 || src_in + long > recorded + 0.05 {
            missed.get_or_insert(item.start);
            continue;
        }
        slipped += usize::from(shot.slipped());
        if camera == shot.camera {
            let back = clip.src_in + shot.hears - shot.shows;
            let long = edit.p.asset(&clip.asset).map_or(0.0, |a| a.duration) - long;
            ops.push(Op::Patch {
                item: item.id.clone(),
                patch: json!({ "src_in": back.clamp(0.0, long.max(0.0)) }),
            });
            edit.changed.push(item.id.clone());
            continue;
        }
        // How the one before was framed says nothing about this one. It looks as in the other
        // clips that show it.
        let main = edit.p.main().items.iter().filter_map(Item::clip);
        let like = main.into_iter().find(|clip| clip.asset == *asset);
        let face = edit.p.faces.get(asset).and_then(|t| analyze::focus(t));
        let zooms = clip.zooms.iter().map(|zoom| Zoom {
            focus: face,
            ..zoom.clone()
        });
        let moves = clip.ken_burns.as_ref().map(|moves| KenBurns {
            from_focus: None,
            to_focus: None,
            ..moves.clone()
        });
        ops.push(Op::Patch {
            item: item.id.clone(),
            patch: json!({
                "asset": asset,
                "src_in": src_in.clamp(0.0, (recorded - long).max(0.0)),
                "focus": face.filter(|_| speaker::cropped(&edit.p, asset)),
                "crop": like.and_then(|clip| clip.crop),
                "turn": like.map_or(0, |clip| clip.turn),
                "flip_x": like.is_some_and(|clip| clip.flip_x),
                "flip_y": like.is_some_and(|clip| clip.flip_y),
                "zooms": zooms.collect::<Vec<_>>(),
                "ken_burns": moves,
                "mask": null,
            }),
        });
        cut_out.extend(clip.mask.as_ref().map(|_| item.start));
        // Whoever was cut out of it to stand before something goes with it.
        let layers = edit.p.tracks.iter().skip(1).flat_map(|track| &track.items);
        let fronts = layers.filter(|front| {
            let shows = |front: &Clip| front.cut_out() && front.asset == clip.asset;
            front.start < item.end() - 0.01
                && front.end() > item.start + 0.01
                && front.clip().is_some_and(shows)
        });
        for front in fronts {
            if !gone.contains(&front.id) {
                gone.push(front.id.clone());
            }
        }
        edit.changed.push(item.id.clone());
    }
    ops.extend(gone.into_iter().map(|item| Op::Delete { item }));
    ops::apply_all(&mut edit.p, &ops)?;
    if slipped > 0 {
        let clips = count(slipped, "clip");
        (edit.warnings).push(format!(
            "{clips} had slipped. The picture fits the voice again."
        ));
    }
    if let Some(at) = cut_out.first() {
        edit.warnings.push(format!(
            "The other camera shows its own background from {} on. Blur it or take it away there again.",
            clock(*at)
        ));
    }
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

/// Somebody who speaks while they are in the picture, in timeline seconds.
struct Speaks {
    who: usize,
    from: f64,
    to: f64,
    /// Where they are from left to right, when others are in the picture too.
    x: Option<f32>,
}

/// The people VeeCut can tell apart, by number.
struct People {
    /// In the order they speak.
    speak: Vec<Speaks>,
    /// Who is in the picture when.
    seen: Vec<(f64, f64, usize)>,
    /// Those that are known to be two people. Somebody can look like another person in another shot.
    differ: Vec<(usize, usize)>,
    /// The files of cameras that show one person each.
    files: Vec<(usize, String)>,
}

impl People {
    fn of(edit: &Edit) -> Option<People> {
        let several = edit.p.cameras.values().filter(|c| c.offset.is_some());
        let mut people = match several.count() {
            0 | 1 => Self::of_one_recording(edit),
            _ => Self::of_cameras(edit),
        }?;
        // A pause that was cut out does not end what somebody says.
        people.speak.retain(|one| one.to > one.from);
        people.speak.sort_by(|a, b| a.from.total_cmp(&b.from));
        people.speak.dedup_by(|next, last| {
            let goes_on = next.who == last.who && next.from - last.to < 0.3;
            if goes_on {
                last.to = last.to.max(next.to);
            }
            goes_on
        });
        people.seen.dedup_by(|next, last| {
            let goes_on = next.2 == last.2 && next.0 - last.1 < 0.05;
            if goes_on {
                last.1 = next.1;
            }
            goes_on
        });
        Some(people)
    }

    fn of_cameras(edit: &Edit) -> Option<People> {
        let assets = edit.p.assets.iter();
        let known = assets.filter_map(|asset| {
            let camera = edit.p.cameras.get(&asset.id)?;
            let angle = Angle {
                asset: asset.id.clone(),
                offset: camera.offset?,
            };
            Some((angle, asset, &camera.turns))
        });
        let (mut angles, mut files, mut turns) = (Vec::new(), Vec::new(), Vec::new());
        for (k, (angle, asset, own)) in known.enumerate() {
            let name = asset.path.file_stem().unwrap_or_default();
            files.push((k, name.to_string_lossy().into_owned()));
            angles.push(angle);
            turns.push(own);
        }
        let shots = shown(edit, &angles);
        let mut speak = Vec::new();
        for shot in &shots {
            let k = shot.camera;
            let on = |t: f64| shot.start + (t - angles[k].offset - shot.talk) / shot.speed;
            speak.extend(turns[k].iter().map(|turn| Speaks {
                who: k,
                from: on(turn.from).max(shot.start),
                to: on(turn.to).min(shot.end),
                x: None,
            }));
        }
        let seen = shots.iter().map(|shot| (shot.start, shot.end, shot.camera));
        let all = 0..angles.len();
        let differ = all.clone().flat_map(|a| all.clone().map(move |b| (a, b)));
        Some(People {
            speak,
            seen: seen.collect(),
            differ: differ.collect(),
            files,
        })
    }

    /// Several people in one recording. The mouths told who speaks when, and somebody is the same
    /// person as long as they are in the same place.
    fn of_one_recording(edit: &Edit) -> Option<People> {
        let mut places: Vec<(String, Point)> = Vec::new();
        let mut differ = Vec::new();
        let mut speak = Vec::new();
        for item in &edit.p.main().items {
            let Some(clip) = item.clip() else { continue };
            let several = |asset: &str| edit.p.cameras.contains_key(asset);
            let Some((asset, at)) = filmed(edit, clip, several) else {
                continue;
            };
            let whole = !speaker::cropped(&edit.p, &asset);
            let mut before: Option<(f64, usize)> = None;
            for turn in &edit.p.cameras[&asset].turns {
                let Some(face) = turn.face else {
                    before = None;
                    continue;
                };
                let same = |(other, place): &(String, Point)| {
                    *other == asset && (place.x - face.x).hypot(place.y - face.y) < 0.08
                };
                let who = places.iter().position(same).unwrap_or_else(|| {
                    places.push((asset.clone(), face));
                    places.len() - 1
                });
                // One speaks after the other in one shot, so they are two.
                if let Some((until, last)) = before
                    && !turn.cut
                    && (turn.from - until).abs() < 0.01
                    && last != who
                {
                    differ.extend([(last, who), (who, last)]);
                }
                before = Some((turn.to, who));
                let on = |t: f64| item.start + (t - at) / clip.speed;
                speak.push(Speaks {
                    who,
                    from: on(turn.from).max(item.start),
                    to: on(turn.to).min(item.end()),
                    x: whole.then_some(face.x),
                });
            }
        }
        // One person whom the camera shows from several sides is no reason to ask who it is.
        (!differ.is_empty()).then(|| People {
            seen: (speak.iter().filter(|s| s.to > s.from))
                .map(|s| (s.from, s.to, s.who))
                .collect(),
            speak,
            differ,
            files: Vec::new(),
        })
    }

    /// The camera that has part of `name` in its file's name, as no other has.
    fn by_file(&self, name: &str) -> Option<usize> {
        let words = |text: &str| -> Vec<String> {
            let words = text.split(|c: char| !c.is_alphanumeric());
            let words = words.filter(|word| word.chars().count() > 2);
            words.map(str::to_lowercase).collect()
        };
        let name = words(name);
        let named = |(_, file): &&(usize, String)| words(file).iter().any(|w| name.contains(w));
        let mut fits = self.files.iter().filter(named);
        let found = fits.next()?.0;
        fits.next().is_none().then_some(found)
    }
}

/// When to show somebody's name: what [`introduce`] found.
pub(super) struct Introduced {
    pub at: f64,
    pub lasts: f64,
    pub x: Option<f32>,
    /// Whether it may be somebody else.
    pub unsure: bool,
}

/// The first moment after `from` at which the person called `name` is in the picture, for a name
/// tag: when they speak, if they do soon. `tags` are the times of the tags that are there already, which are for others. `None`
/// when there is only one person as far as VeeCut knows, and an error when it cannot tell who it is.
pub(super) fn introduce(
    edit: &Edit,
    name: &str,
    from: f64,
    tags: &[f64],
) -> Result<Option<Introduced>> {
    /// Long enough to read a name, and for as long as it stays.
    const READ: f64 = 1.5;
    const LONG: f64 = 3.0;
    const STAYS: f64 = 4.0;
    const SOON: f64 = 20.0;
    let ask = |why: &str| {
        let at = clock((edit.length() * 0.4).min(40.0));
        anyhow!("{why} Say when they are in the picture, like “name tag {name} at {at}”.")
    };
    let Some(people) = People::of(edit) else {
        return match tags {
            [] => Ok(None),
            _ => Err(ask(&format!("VeeCut cannot tell when {name} is on."))),
        };
    };
    let named = people.by_file(name);
    let tagged: Vec<Option<usize>> = (tags.iter())
        .map(|at| people.seen.iter().find(|s| s.0 <= *at && *at < s.1))
        .map(|seen| seen.map(|seen| seen.2))
        .collect();
    let another = |who: usize| {
        let differs = |tagged: &Option<usize>| {
            tagged.is_some_and(|tagged| tagged != who && people.differ.contains(&(tagged, who)))
        };
        tagged.iter().all(differs)
    };
    // From when on somebody is in the picture long enough, best while they speak.
    let first = |times: &mut dyn Iterator<Item = (f64, f64)>| {
        let mut best: Option<(f64, f64)> = None;
        for (start, end) in times {
            let (at, lasts) = text::seen(&edit.p, start.max(from), STAYS);
            let on = people.seen.iter().find(|s| s.0 <= start && start < s.1);
            let lasts = lasts.min(on.map_or(end, |on| on.1) - at);
            if end - at >= READ && best.is_none_or(|best| best.1 < lasts) {
                best = Some((at, lasts));
                if lasts >= LONG {
                    break;
                }
            }
        }
        best
    };
    let mut fits = people.speak.iter().map(|one| one.who);
    let who = named.or_else(|| fits.find(|&who| another(who)));
    let found = who.and_then(|who| {
        let theirs = people.speak.iter().filter(|one| one.who == who);
        let speaks = first(&mut theirs.map(|one| (one.from, one.to)));
        let seen = people.seen.iter().filter(|seen| seen.2 == who);
        let seen = first(&mut seen.map(|seen| (seen.0, seen.1)));
        // Nobody waits a minute for the name of somebody they have been looking at.
        let soon = |speaks: &(f64, f64)| seen.is_none_or(|seen| speaks.0 - seen.0 < SOON);
        let (at, lasts) = speaks.filter(soon).or(seen)?;
        let mut own = people.speak.iter();
        let there = own.find(|one| one.who == who && one.from <= at && at < one.to);
        Some(Introduced {
            at,
            lasts,
            x: there.and_then(|one| one.x),
            unsure: named.is_none(),
        })
    });
    match found {
        Some(found) => Ok(Some(found)),
        None if named.is_none() && tags.is_empty() => Ok(None),
        None => Err(ask(&format!("VeeCut cannot tell when {name} is on."))),
    }
}
