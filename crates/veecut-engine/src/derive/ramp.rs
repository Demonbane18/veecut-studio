//! Speed ramps: a clip that speeds up and slows down along a named curve.

use std::collections::VecDeque;
use std::path::Path;
use std::str::FromStr;

use anyhow::{Context, Result, anyhow, bail};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::around::{self, TimeMap};
use super::frames::Video;
use super::made::{self, Tool};
use super::sound::{Pcm, RATE};
use super::{EPS, Job, Made, SPARE, Shot, Strength, seconds, unwound};
use crate::actions::NothingToDo;
use crate::ops::Crossfades;
use crate::project::Project;
use crate::render::fx::par_rows;
use crate::{captions, voices};

/// How a clip's speed changes from its start to its end. The slow and normal parts of a curve
/// play at the clip's own speed or below it, the fast parts above it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Curve {
    /// Rushes in and settles.
    FastIn,
    /// Starts at its own speed and rushes out.
    FastOut,
    /// Slow motion in the middle.
    SlowMiddle,
    /// Hurries through the middle.
    FastMiddle,
    /// Fast and normal in turn, about once a second.
    Pulse,
}

impl Curve {
    pub const ALL: [Self; 5] = [
        Self::FastIn,
        Self::FastOut,
        Self::SlowMiddle,
        Self::FastMiddle,
        Self::Pulse,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::FastIn => "Fast in",
            Self::FastOut => "Fast out",
            Self::SlowMiddle => "Slow middle",
            Self::FastMiddle => "Fast middle",
            Self::Pulse => "Pulse",
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Self::FastIn => "fast-in",
            Self::FastOut => "fast-out",
            Self::SlowMiddle => "slow-middle",
            Self::FastMiddle => "fast-middle",
            Self::Pulse => "pulse",
        }
    }

    /// How fast the clip plays at `u` of the finished ramp, 0 its start and 1 its end, where 1 is
    /// the clip's own speed. An icon can draw the curve from this too.
    pub fn speed(self, strength: Strength, u: f64) -> f64 {
        self.shape(strength, 3.0, u)
    }

    fn shape(self, strength: Strength, pulses: f64, u: f64) -> f64 {
        let smooth = crate::render::math::smoothstep;
        let middle = smooth((u - 0.15) / 0.25) * smooth((0.85 - u) / 0.25);
        // How far towards the curve's top speed, 0 to 1.
        let far = match self {
            Self::FastIn => smooth((0.55 - u) / 0.45),
            Self::FastOut => smooth((u - 0.45) / 0.45),
            Self::SlowMiddle | Self::FastMiddle => middle,
            Self::Pulse => 0.5 - 0.5 * (std::f64::consts::TAU * pulses * u).cos(),
        };
        let top: f64 = match (self, strength) {
            (Self::SlowMiddle, Strength::Light) => 0.6,
            (Self::SlowMiddle, Strength::Medium) => 0.4,
            (Self::SlowMiddle, Strength::Strong) => 0.25,
            (_, Strength::Light) => 2.0,
            (_, Strength::Medium) => 3.0,
            (_, Strength::Strong) => 5.0,
        };
        // From 1x to 4x passes 2x half way, the way speed is felt.
        top.powf(far)
    }
}

impl FromStr for Curve {
    type Err = anyhow::Error;

    fn from_str(name: &str) -> Result<Self> {
        let wanted = name.trim().to_ascii_lowercase().replace([' ', '_'], "-");
        Self::ALL
            .into_iter()
            .find(|curve| curve.slug() == wanted)
            .ok_or_else(|| {
                let names = Self::ALL.map(Self::slug).join(", ");
                anyhow!("no curve {name:?}; choose one of: {names}")
            })
    }
}

/// Steps the way through a ramp is worked out in.
const STEPS: usize = 512;

/// One ramp over one stretch of source.
struct Ramp {
    /// How much of the source has played at each step of the finished ramp, 0 to 1.
    played: Vec<f64>,
    /// Timeline seconds of the clip before and after.
    before: f64,
    after: f64,
}

impl Ramp {
    /// `before` is the clip's length without the ramp.
    fn new(curve: Curve, strength: Strength, before: f64, same_length: bool, fps: f64) -> Ramp {
        // Pulse beats about once a second, and always ends a beat where the clip ends. Whole
        // pulses have the same average speed however many there are.
        let average = |pulses: f64| {
            let speed = |i: usize| curve.shape(strength, pulses, (i as f64 + 0.5) / STEPS as f64);
            (0..STEPS).map(speed).sum::<f64>() / STEPS as f64
        };
        let length = |pulses: f64| {
            if same_length {
                before
            } else {
                before / average(pulses)
            }
        };
        let pulses = length(2.0).round().clamp(2.0, 60.0);
        let after = length(pulses);
        let mut played = vec![0.0];
        let mut sum = 0.0;
        for i in 0..STEPS {
            sum += curve.shape(strength, pulses, (i as f64 + 0.5) / STEPS as f64);
            played.push(sum);
        }
        played.iter_mut().for_each(|p| *p /= sum);
        Ramp {
            played,
            before,
            after: if same_length {
                after
            } else {
                (after * fps).round().max(2.0) / fps
            },
        }
    }

    /// How much of the source has played at `u` of the ramp.
    fn at(&self, u: f64) -> f64 {
        let step = u.clamp(0.0, 1.0) * STEPS as f64;
        let i = (step as usize).min(STEPS - 1);
        self.played[i] + (self.played[i + 1] - self.played[i]) * (step - i as f64)
    }

    /// Pairs of times from the clip's start, before and after the ramp.
    fn pairs(&self) -> impl Iterator<Item = (f64, f64)> {
        (0..=STEPS).map(|i| {
            (
                self.played[i] * self.before,
                i as f64 / STEPS as f64 * self.after,
            )
        })
    }
}

/// Plays a clip along `curve`. Its first and last frame stay. Without a curve a ramp that is
/// there is taken off again. With `mute` the ramp has no sound.
///
/// On the main track everything after the clip moves along, and captions, titles and sounds over
/// it stay on their moment. Under another voice the ramp keeps the clip's length instead, so nothing
/// moves away from what is said. Only the captions of the clip's own words go along with it.
pub fn ramp(
    job: &mut Job,
    project: &Project,
    item: &str,
    curve: Option<Curve>,
    strength: Strength,
    mute: bool,
) -> Result<Made> {
    let is_ramp = |tool: &Tool| matches!(tool, Tool::Ramp { .. });
    let mut flat = project.clone();
    let mut fades = Crossfades::lift(&mut flat);
    let old = unwound(job, &flat, item, is_ramp)?;
    let (mut next, first) = match old {
        Some((next, moved)) => (next, moved),
        None if curve.is_none() => bail!(NothingToDo("This clip has no ramp.".into())),
        None => (flat, TimeMap::default()),
    };
    fades.same_end(&next, item);
    let shot = Shot::of(&next, job.dir, item)?;
    let Some(curve) = curve else {
        fades.put_back(&mut next);
        return Ok(Made {
            said: "Took the ramp off".into(),
            items: vec![item.into()],
            moved: first,
            project: made::checked(project, &next)?,
        });
    };
    shot.plays()?;
    shot.no_cut_out(&next)?;
    let fps = next.canvas.fps;
    let (track, start) = (shot.track, shot.item.start);
    let to = next.tracks[track]
        .items
        .get(shot.index + 1)
        .map_or(shot.item.end(), |next| next.start.min(shot.item.end()));
    let same_length = track == 0
        && (voices::all(&next).iter())
            .any(|voice| voice.track > 0 && voice.start < to - EPS && voice.end > start + EPS);
    let ramp = Ramp::new(curve, strength, shot.item.duration, same_length, fps);
    let sound = shot.asset.has_audio && !mute;
    // Whole frames of the timeline, so the ramp itself starts on a frame of the file.
    let speed = shot.clip.speed;
    let more = |room: f64| ((room / speed).clamp(0.0, SPARE) * fps + EPS).floor() / fps;
    let spare = (more(shot.from), more(shot.asset.duration - shot.to));
    let wide = Shot {
        from: shot.from - spare.0 * speed,
        to: shot.to + spare.1 * speed,
        ..shot.clone()
    };
    let tool = Tool::Ramp {
        curve,
        strength,
        speed,
        before: ramp.before,
        lead: spare.0,
        same_length,
        sound,
        fps,
    };
    let role = shot.asset.role;
    let asset = made::make(job, &mut next, &wide, tool, role, |job, out, tool| {
        render(job, &shot, &ramp, spare, sound, fps, out)?;
        Ok(tool)
    })?;
    let mut time = vec![(wide.from, 0.0)];
    time.extend(
        ramp.pairs()
            .map(|(a, b)| (shot.from + a * speed, spare.0 + b)),
    );
    time.push((wide.to, spare.0 + ramp.after + spare.1));
    let time = TimeMap(time);
    let when = |t: f64| time.start(t);
    made::keep_known(job, &mut next, &wide, &asset, sound, when, |face| face)?;

    let own = around::own_words(&next, job.dir, &shot);
    let pairs = ramp.pairs().collect();
    let moved = replace(&mut next, &shot, &asset, (spare.0, 1.0), pairs)?;
    if same_length {
        let inside = TimeMap(ramp.pairs().map(|(a, b)| (start + a, start + b)).collect());
        captions::rework(&mut next, |from, to| {
            own(from, to).then(|| Some((inside.start(from), inside.end(to))))
        });
    }
    fades.same_end(&next, item);
    fades.put_back(&mut next);
    let (label, before, after) = (curve.label(), seconds(ramp.before), seconds(ramp.after));
    let said = if same_length {
        format!("{label}. The clip still lasts {after}, so the voice stays in time")
    } else {
        format!("{label}. The clip lasts {after}, it was {before}")
    };
    Ok(Made {
        said,
        items: vec![item.into()],
        moved: first.then(&moved),
        project: made::checked(project, &next)?,
    })
}

/// Puts `asset`, a file with its own timing, in place of a clip, from second `src_in` of it on.
/// `pairs` are times from the clip's start before and after. Moves the rest of the timeline along
/// when it is on the main track, unless the clip's length stays the same.
fn replace(
    p: &mut Project,
    shot: &Shot,
    asset: &str,
    (src_in, speed): (f64, f64),
    pairs: Vec<(f64, f64)>,
) -> Result<TimeMap> {
    let length = pairs.last().context("an empty ramp")?.1;
    let inside = TimeMap(pairs.clone());
    let items = &p.tracks[shot.track].items;
    let old_next = items.get(shot.index + 1).map(|item| item.start);
    if shot.track != 0
        && let Some(after) = items.iter().find(|i| i.start >= shot.item.end() - EPS)
        && shot.item.start + length > after.start + EPS
    {
        bail!("The clip would run into {}. Move that first.", after.id);
    }
    let item = &mut p.tracks[shot.track].items[shot.index];
    item.duration = length;
    for key in item.motion.iter_mut().flat_map(|m| &mut m.keys) {
        let t = inside.start(key.time(shot.item.duration));
        key.t = if key.t < 0.0 {
            (t - length).min(-EPS)
        } else {
            t
        };
    }
    let clip = item.clip_mut().context("a clip")?;
    clip.asset = asset.into();
    clip.src_in = src_in;
    clip.speed = speed;
    clip.fade_in = clip.fade_in.min(length / 2.0);
    clip.fade_out = clip.fade_out.min(length / 2.0);
    for zoom in &mut clip.zooms {
        let end = inside.end(zoom.at + zoom.duration);
        let at = inside.start(zoom.at);
        zoom.ease *= (end - at) / zoom.duration;
        (zoom.at, zoom.duration) = (at, end - at);
    }
    p.normalize();
    if shot.track != 0 || (length - shot.item.duration).abs() < EPS {
        return Ok(TimeMap::default());
    }
    let items = &p.main().items;
    let (was, now) = (shot.item.start, items[shot.index].start);
    let map = around::main_map(
        pairs.iter().map(|(a, b)| (was + a, now + b)).collect(),
        old_next.map(|old| (old, items[shot.index + 1].start)),
    );
    around::carry(p, &map);
    Ok(map)
}

/// Puts the clip back as it was before a ramp, or what is left of it after trimming, and says
/// where the moments of the timeline went.
pub(super) fn unramp(
    p: &mut Project,
    shot: &Shot,
    made: &made::MadeFrom,
    asset: &str,
) -> Result<TimeMap> {
    let &Tool::Ramp {
        curve,
        strength,
        speed,
        before,
        lead,
        same_length,
        fps,
        ..
    } = &made.tool
    else {
        bail!("this clip has no ramp");
    };
    let whole = Ramp::new(curve, strength, before, same_length, fps);
    // The clip may have been trimmed or sped up since; only what it still shows comes back.
    let clip_speed = shot.clip.speed;
    let source = |t: f64| {
        let t = shot.from + t * clip_speed - lead;
        whole.at(t / whole.after) * whole.before + t.min(0.0) + (t - whole.after).max(0.0)
    };
    let first = source(0.0);
    let steps = |i: usize| i as f64 / STEPS as f64 * shot.item.duration;
    let pairs: Vec<(f64, f64)> = (0..=STEPS)
        .map(|i| (steps(i), (source(steps(i)) - first) / clip_speed))
        .collect();
    let src_in = made.from + (lead + first) * speed;
    replace(p, shot, asset, (src_in, speed * clip_speed), pairs)
}

/// Writes the ramped picture and sound to `out`, with `before` and `after` timeline seconds at the
/// clip's own speed around the ramp.
fn render(
    job: &mut Job,
    shot: &Shot,
    ramp: &Ramp,
    (before, after): (f64, f64),
    sound: bool,
    fps: f64,
    out: &Path,
) -> Result<()> {
    let speed = shot.clip.speed;
    let covers = shot.to - shot.from;
    let sound = if sound {
        let source = Pcm::read(
            &shot.file,
            shot.from - before * speed,
            shot.to + after * speed,
        )?;
        let rate = f64::from(RATE);
        let samples = (before + ramp.after + after) * rate;
        Some(source.follow(samples.round() as usize, |n| {
            let t = n / rate - before;
            let past = t.min(0.0) + (t - ramp.after).max(0.0);
            (ramp.at(t / ramp.after) * covers + (before + past) * speed) * rate
        })?)
    } else {
        None
    };
    if !shot.shows() {
        return super::sound::save(&sound.context("the clip has no sound")?, out);
    }

    let video = Video::open(&shot.file, fps)?;
    // Source frames before the clip's own, of the clip, and altogether.
    let more = |spare: f64| (spare * speed * video.fps + EPS).floor() as usize;
    let (lead, own) = (more(before), video.count(covers));
    let count = lead + own + more(after);
    // Frames of the file before the ramp, of the ramp, and altogether.
    let first = (before * fps).round() as usize;
    let ramped = (ramp.after * fps - EPS).ceil().max(2.0) as usize;
    let frames = first + ramped + (after * fps).round() as usize;
    let mut reader = video.read(shot.from - lead as f64 / video.fps, count)?;
    let mut writer = video.write(out, fps, (video.width, video.height), sound.as_ref())?;
    let mut held: VecDeque<Vec<u8>> = VecDeque::new();
    let mut oldest = 0;
    let mut mixed = vec![0; video.bytes()];
    // The first and the last frame of the ramp are those the clip showed. Sped up, or with more
    // frames a second than the timeline, it does not show every frame of its own: at each moment of
    // the timeline it is the last one before half way to the next.
    let step = speed * video.fps / fps;
    let shown = |n: f64| lead as f64 + (((n + 0.5) * step - EPS).ceil() - 1.0).max(0.0);
    let last = (ramp.before * fps - EPS).ceil().max(1.0) - 1.0;
    let ends = (shown(0.0), shown(last).min((lead + own - 1) as f64));
    let place = |n: usize| {
        let (n, last) = (n as f64 - first as f64, (ramped - 1) as f64);
        let past = n.min(0.0) + (n - last).max(0.0);
        let at = ends.0 + ramp.at(n / last) * (ends.1 - ends.0) + past * step;
        at.clamp(0.0, (count - 1) as f64)
    };
    for n in 0..frames {
        job.step(n as f64 / frames as f64)?;
        let here = place(n);
        let pace = if n + 1 < frames {
            place(n + 1) - here
        } else {
            here - place(n - 1)
        };
        let weights = blend(here, pace, ends, count);
        let (from, to) = (weights[0].0, weights[weights.len() - 1].0);
        while oldest + held.len() <= to {
            let mut frame = if held.len() > 1 && oldest < from {
                oldest += 1;
                held.pop_front().expect("two are held")
            } else {
                vec![0; video.bytes()]
            };
            reader.next(&mut frame)?;
            held.push_back(frame);
        }
        if let [(only, _)] = weights[..] {
            writer.add(&held[only - oldest])?;
            continue;
        }
        let parts: Vec<(&[u8], u32)> = weights
            .iter()
            .map(|&(i, w)| (held[i - oldest].as_slice(), w))
            .collect();
        par_rows(&mut mixed, video.width, |row, band| {
            let at = row * video.width;
            for (i, out) in band.iter_mut().enumerate() {
                let sum: u32 = parts
                    .iter()
                    .map(|(frame, w)| u32::from(frame[at + i]) * w)
                    .sum();
                *out = ((sum + (WHOLE >> 1)) / WHOLE) as u8;
            }
        });
        writer.add(&mixed)?;
    }
    drop(reader);
    writer.finish()
}

/// The weights of a frame add up to this.
const WHOLE: u32 = 1 << 12;

/// Which source frames show at position `at` (in frames) when the source runs at `pace` frames a
/// frame, and how much of each. At the clip's own pace that is one sharp frame. Faster, the frames
/// in between blur together as they would in a camera; slower, each frame fades into the next.
/// The two frames at the `ends` of the ramp stay whole.
fn blend(at: f64, pace: f64, ends: (f64, f64), count: usize) -> Vec<(usize, u32)> {
    let wide = if pace < 1.0 {
        1.0 - pace
    } else {
        0.7 * (pace - 1.0)
    };
    let wide = wide.min(1.0 + 2.0 * (at - ends.0).abs().min((at - ends.1).abs()));
    let nearest = (at.round() as usize).min(count - 1);
    if wide < 0.02 {
        return vec![(nearest, WHOLE)];
    }
    // Frame `i` lasts from `i - 0.5` to `i + 0.5`.
    let (from, to) = (at - wide / 2.0, at + wide / 2.0);
    let first = (from.round().max(0.0) as usize).min(count - 1);
    let end = (to.round().max(0.0) as usize).min(count - 1);
    let shares: Vec<(usize, f64)> = (first..=end)
        .map(|i| {
            let i_from = if i == 0 { from } else { i as f64 - 0.5 };
            let i_to = if i + 1 == count { to } else { i as f64 + 0.5 };
            (i, (to.min(i_to) - from.max(i_from)).max(0.0) / wide)
        })
        .filter(|(_, share)| *share > 0.01)
        .collect();
    let sum: f64 = shares.iter().map(|(_, share)| share).sum();
    // Rounding the running total keeps the sum exact.
    let (mut total, mut given) = (0.0, 0);
    shares
        .into_iter()
        .map(|(i, share)| {
            total += share / sum;
            let until = (total * f64::from(WHOLE)).round() as u32;
            (i, until - std::mem::replace(&mut given, until))
        })
        .collect()
}
