//! A clip played backwards.

use std::path::Path;

use anyhow::{Context, Result};

use super::frames::Video;
use super::made::{self, MadeFrom, Tool};
use super::sound::{Pcm, RATE};
use super::{Job, Made, Shot, TimeMap, around, unwound};
use crate::project::{Clip, Project};
use crate::{captions, recipes};

/// Plays a clip backwards, with its sound backwards too or without sound. Nobody can read along
/// with that, so the captions of its words go. A clip that is backwards already plays forwards
/// again, with its captions. Nothing around it moves.
pub fn reverse(job: &mut Job, project: &Project, item: &str, sound: bool) -> Result<Made> {
    let is_reverse = |tool: &Tool| matches!(tool, Tool::Reverse { .. });
    if let Some((mut next, _)) = unwound(job, project, item, is_reverse)? {
        let words = recipes::heard(job.dir, &next).unwrap_or_default();
        captions::add_for(&mut next, item, &words);
        return Ok(Made {
            said: "The clip plays forwards again".into(),
            items: vec![item.into()],
            moved: TimeMap::default(),
            project: made::checked(project, &next)?,
        });
    }
    let shot = Shot::of(project, job.dir, item)?;
    shot.plays()?;
    shot.no_cut_out(project)?;
    // On a sound track the sound is all there is.
    let sound = shot.asset.has_audio && (sound || !shot.shows());
    let mut next = project.clone();
    let wide = shot.wider(project);
    let role = shot.asset.role;
    let tool = Tool::Reverse { sound };
    let asset = made::make(job, &mut next, &wide, tool, role, |job, out, tool| {
        render(job, &wide, sound, project.canvas.fps, out)?;
        Ok(tool)
    })?;
    let own = around::own_words(project, job.dir, &shot);
    captions::rework(&mut next, |from, to| own(from, to).then_some(None));
    // What is said backwards are no words, so the words stay with the source.
    let time = |t| wide.to - t;
    made::keep_known(job, &mut next, &wide, &asset, false, time, |face| face)?;
    if sound && let Some(made) = next.asset(&asset) {
        recipes::no_words(job.dir, made)?;
    }
    let clip = shot.clip_in(&mut next)?;
    clip.asset = asset;
    clip.src_in = time(shot.to) + NUDGE;
    turn_round(clip, shot.item.duration);
    Ok(Made {
        said: if sound {
            "The clip plays backwards, with its sound".into()
        } else if shot.asset.has_audio && !shot.clip.muted {
            "The clip plays backwards, without its sound".into()
        } else {
            "The clip plays backwards".into()
        },
        items: vec![item.into()],
        moved: TimeMap::default(),
        project: made::checked(project, &next)?,
    })
}

/// A frame half way between two moments of the timeline shows at the later one. Backwards the later
/// one is the other, so a reversed clip starts this many seconds late, and the same frames show.
const NUDGE: f64 = 2e-4;

/// Turns the zooms and the camera move of a clip round with its picture, so they still show what
/// they were aimed at. Fades and the transition belong to the cut and stay.
fn turn_round(clip: &mut Clip, length: f64) {
    for zoom in &mut clip.zooms {
        zoom.at = length - (zoom.at + zoom.duration);
    }
    if let Some(camera) = &mut clip.ken_burns {
        std::mem::swap(&mut camera.from_scale, &mut camera.to_scale);
        std::mem::swap(&mut camera.from_focus, &mut camera.to_focus);
        let [start, end] = camera.phase;
        camera.phase = [1.0 - end, 1.0 - start];
    }
}

/// Plays a reversed clip forwards again, or what is left of it after trimming.
pub(super) fn forwards(
    p: &mut Project,
    shot: &Shot,
    made: &MadeFrom,
    asset: &str,
) -> Result<TimeMap> {
    let clip = shot.clip_in(p)?;
    clip.asset = asset.into();
    clip.src_in = (made.to - clip.src_out(shot.item.duration) + NUDGE).max(made.from);
    turn_round(clip, shot.item.duration);
    Ok(TimeMap::default())
}

/// The most memory the frames of one piece take. Tests join pieces of their small clips too.
const ROOM: usize = if cfg!(test) { 4 << 20 } else { 384 << 20 };

/// Writes the clip backwards to `out`, a piece at a time from its end.
fn render(job: &mut Job, shot: &Shot, sound: bool, fps: f64, out: &Path) -> Result<()> {
    let sound = if sound {
        let len = ((shot.to - shot.from) * f64::from(RATE)).round() as usize;
        Some(Pcm::read(&shot.file, shot.from, shot.to)?.backwards(len)?)
    } else {
        None
    };
    if !shot.shows() {
        return super::sound::save(&sound.context("the clip has no sound")?, out);
    }
    let video = Video::open(&shot.file, fps)?;
    let count = video.count(shot.to - shot.from);
    let size = video.bytes();
    let most = (ROOM / size).clamp(1, count);
    let mut piece = vec![0; most * size];
    let mut writer = video.write(out, video.fps, (video.width, video.height), sound.as_ref())?;
    let mut end = count;
    while end > 0 {
        let start = end.saturating_sub(most);
        let n = end - start;
        let mut reader = video.read(shot.from + start as f64 / video.fps, n)?;
        let frames = &mut piece[..n * size];
        for frame in frames.chunks_exact_mut(size) {
            job.check()?;
            reader.next(frame)?;
        }
        for (i, frame) in frames.chunks_exact(size).rev().enumerate() {
            job.step((count - end + i) as f64 / count as f64)?;
            writer.add(frame)?;
        }
        end = start;
    }
    writer.finish()
}
