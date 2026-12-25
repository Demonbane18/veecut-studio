//! Clip tools that make a new file: a freeze, a clip backwards, speed ramps, a steady shot, a
//! clip's sound on its own, a crop that follows the subject. Also the beats of a song.
//!
//! Each file is made once and kept in the project's `media/` folder, with a note of what it was
//! made from beside it. It becomes an asset and takes its place on the timeline, so preview,
//! export and other editors see an ordinary clip. Originals are never touched, and a tool never
//! saves: it returns the changed project, which the caller saves as one undo step. Every tool can
//! take minutes, so call it from a worker thread.

mod around;
mod beat;
mod follow;
pub(crate) mod frames;
mod freeze;
pub(crate) mod made;
mod ramp;
mod reverse;
mod shake;
mod sound;
mod steady;
#[cfg(test)]
mod tests;
mod warp;

use std::path::{Path, PathBuf};
use std::str::FromStr;

use anyhow::{Context, Result, anyhow, bail};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::fix::{Fix, Stuck};
use crate::generate::Stop;
use crate::media;
use crate::project::{Asset, AssetKind, Clip, Item, Project, TrackKind};
use crate::render;
use crate::workspace::Workspace;

pub use around::TimeMap;
pub use beat::{Snapped, beats, known_beats, mark_beats, on_timeline, snap};
pub use follow::{Seen, Subject, follow, let_go, subject};
pub(crate) use follow::{aims, on_screen, stills};
pub(crate) use freeze::CUTAWAY;
pub use freeze::freeze;
pub(crate) use made::same_recording;
pub use made::{MadeFrom, Tool, changes, made_from};
pub use ramp::{Curve, ramp};
pub use reverse::reverse;
pub use sound::sound;
pub use steady::steady;

/// Timeline moments closer than this are the same.
const EPS: f64 = 1e-6;
/// Timeline seconds a made file goes on past both ends of its clip, where the source does, so the
/// clip can still be made a little longer and its cuts moved to a beat.
const SPARE: f64 = 1.0;

/// What a tool needs besides the clip.
pub struct Job<'a> {
    pub ws: &'a Workspace,
    /// The folder of the project.
    pub dir: &'a Path,
    /// Ends the tool early. The project stays as it was and no half-made file is left.
    pub stop: &'a Stop,
    /// Hears how far the work is, from 0 to 1.
    pub progress: &'a mut dyn FnMut(f64),
}

/// The error of a tool that was stopped.
pub const STOPPED: &str = "Stopped. Nothing changed.";

impl Job<'_> {
    pub(crate) fn check(&self) -> Result<()> {
        if self.stop.is_stopped() {
            bail!(STOPPED);
        }
        Ok(())
    }

    pub(crate) fn step(&mut self, done: f64) -> Result<()> {
        self.check()?;
        (self.progress)(done.clamp(0.0, 1.0));
        Ok(())
    }

    /// Runs `work` as the part of the whole from `from` to `to`.
    fn part<T>(
        &mut self,
        (from, to): (f64, f64),
        work: impl FnOnce(&mut Job) -> Result<T>,
    ) -> Result<T> {
        let progress = &mut *self.progress;
        work(&mut Job {
            ws: self.ws,
            dir: self.dir,
            stop: self.stop,
            progress: &mut |done| progress(from + (to - from) * done),
        })
    }
}

/// What a tool did.
#[derive(Clone, Debug)]
pub struct Made {
    /// The changed project, for the caller to save as one undo step.
    pub project: Project,
    /// What happened, in one plain line without a full stop.
    pub said: String,
    /// The ids of the new and changed clips, the one to select first.
    pub items: Vec<String>,
    /// Where the moments of the timeline went. Everything in the project has moved already.
    pub moved: TimeMap,
}

/// How much of an effect.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Strength {
    Light,
    #[default]
    Medium,
    Strong,
}

impl Strength {
    pub const ALL: [Self; 3] = [Self::Light, Self::Medium, Self::Strong];

    pub fn label(self) -> &'static str {
        match self {
            Self::Light => "Light",
            Self::Medium => "Medium",
            Self::Strong => "Strong",
        }
    }
}

impl FromStr for Strength {
    type Err = anyhow::Error;

    fn from_str(name: &str) -> Result<Self> {
        Self::ALL
            .into_iter()
            .find(|s| s.label().eq_ignore_ascii_case(name.trim()))
            .ok_or_else(|| anyhow!("no strength {name:?}; choose light, medium or strong"))
    }
}

/// The id of the main-track clip on screen at timeline second `at`; at the very end, the last one.
pub fn clip_at(project: &Project, at: f64) -> Result<&str> {
    let last = project.main().items.last();
    project
        .main_at(at)
        .map(|(_, item)| item)
        .or_else(|| last.filter(|item| (at - item.end()).abs() < project.canvas.frame()))
        .map(|item| item.id.as_str())
        .with_context(|| format!("There is no clip at {at:.2} s."))
}

/// A clip on the timeline and the part of its file it plays.
#[derive(Clone)]
struct Shot {
    track: usize,
    index: usize,
    kind: TrackKind,
    item: Item,
    clip: Clip,
    asset: Asset,
    file: PathBuf,
    /// Seconds of the file.
    from: f64,
    to: f64,
}

impl Shot {
    fn of(p: &Project, dir: &Path, item: &str) -> Result<Shot> {
        let (track, index) = p
            .find(item)
            .with_context(|| format!("There is no clip {item:?} in this project."))?;
        let item = &p.tracks[track].items[index];
        let clip = item.clip().context("This tool works on clips only.")?;
        let mut asset = p
            .asset(&clip.asset)
            .context("The clip has no file.")?
            .clone();
        let file = p.asset_path(dir, &asset);
        if !file.is_file() {
            let name = file
                .file_name()
                .unwrap_or(file.as_os_str())
                .to_string_lossy();
            bail!(Stuck::new(
                format!("{name} is missing. If it moved, show VeeCut where it is."),
                Fix::Relink
            ));
        }
        if asset.kind != AssetKind::Audio && (asset.width == 0 || asset.height == 0) {
            // A project written by hand may leave them out.
            let info = media::probe(&file)?;
            (asset.width, asset.height) = (info.width, info.height);
        }
        let mut to = clip.src_out(item.duration);
        if asset.duration > 0.0 {
            // A clip may run a frame past its file.
            to = to.min(asset.duration);
        }
        Ok(Shot {
            track,
            index,
            kind: p.tracks[track].kind,
            item: item.clone(),
            clip: clip.clone(),
            asset,
            file,
            from: clip.src_in,
            to,
        })
    }

    /// Whether people see it: a video on a sound track is only heard.
    fn shows(&self) -> bool {
        self.asset.kind != AssetKind::Audio && self.kind != TrackKind::Audio
    }

    /// The pixels it is drawn into, before it is turned: the canvas, or its own frame on a layer
    /// above.
    fn room(&self, p: &Project) -> (u32, u32) {
        let (w, h) = (p.canvas.width, p.canvas.height);
        if self.track == 0 {
            return render::math::lying(&self.clip, (w, h));
        }
        let (_, _, w, h) = render::frame_px(self.clip.frame, w, h);
        render::math::lying(&self.clip, (w, h))
    }

    fn plays(&self) -> Result<()> {
        if self.asset.kind == AssetKind::Image {
            bail!("This works on videos, not on still pictures.");
        }
        Ok(())
    }

    /// Refuses a clip whose cut-out speaker, on a layer above it, would no longer fit.
    fn no_cut_out(&self, p: &Project) -> Result<()> {
        let covers = p.tracks.iter().skip(1).flat_map(|t| &t.items).any(|over| {
            over.start < self.item.end() - EPS
                && over.end() > self.item.start + EPS
                && over
                    .clip()
                    .is_some_and(|c| c.mask.is_some() && c.asset == self.clip.asset)
        });
        if self.clip.mask.is_some() {
            bail!(
                "What was done to this clip's background would no longer fit. Take it off first and do it again afterwards."
            );
        }
        if self.track == 0 && covers {
            bail!("The cut-out speaker would no longer fit this clip. Cut them out afterwards.");
        }
        Ok(())
    }

    /// Frames a second of its file, as [`frames::Video`] reads them.
    fn fps(&self, p: &Project) -> f64 {
        if self.asset.fps >= 20.0 {
            self.asset.fps
        } else {
            p.canvas.fps
        }
    }

    /// The shot with the spare footage of a made file, in whole frames, so the clip finds its own
    /// frames in it again.
    fn wider(&self, p: &Project) -> Shot {
        let fps = self.fps(p);
        let more = |room: f64| ((SPARE * self.clip.speed).min(room).max(0.0) * fps + EPS).floor();
        let own = frames::count(self.to - self.from, fps) as f64;
        let after = more(self.asset.duration - self.from - own / fps);
        Shot {
            from: self.from - more(self.from) / fps,
            to: self.from + (own + after) / fps,
            ..self.clone()
        }
    }

    /// The same clip in `p`, to change it.
    fn clip_in<'p>(&self, p: &'p mut Project) -> Result<&'p mut Clip> {
        p.item_mut(&self.item.id)
            .and_then(Item::clip_mut)
            .context("the clip is gone")
    }
}

/// The project with clip `item` as it was before the last tool `is` matches, and where the
/// moments of the timeline went. None when no such tool made what the clip plays. This way a tool
/// used twice starts from the recording again and not from its own result.
fn unwound(
    job: &Job,
    project: &Project,
    item: &str,
    is: fn(&Tool) -> bool,
) -> Result<Option<(Project, TimeMap)>> {
    let shot = Shot::of(project, job.dir, item)?;
    let Some(made) = made_from(project, job.dir, &shot.clip.asset).filter(|m| is(&m.tool)) else {
        return Ok(None);
    };
    shot.no_cut_out(project)?;
    let mut p = project.clone();
    let asset = made::source_of(job, &mut p, &made)?.id;
    let moved = match &made.tool {
        Tool::Ramp { .. } => ramp::unramp(&mut p, &shot, &made, &asset)?,
        Tool::Reverse { .. } => reverse::forwards(&mut p, &shot, &made, &asset)?,
        Tool::Follow { .. } => follow::unfollow(&mut p, &shot, &made, &asset)?,
        Tool::Steady { .. } | Tool::Freeze { .. } | Tool::Sound => {
            let clip = shot.clip_in(&mut p)?;
            clip.asset = asset;
            clip.src_in += made.from;
            TimeMap::default()
        }
    };
    Ok(Some((p, moved)))
}

/// "2 s", "2.5 s"
fn seconds(s: f64) -> String {
    format!("{} s", (s * 10.0).round() / 10.0)
}
