//! Tells the people in a video from what is behind them, on this computer: to blur or replace the
//! background (`background.rs`), to do so in one clip or picture ([`person`]), or to cut the speaker
//! out onto a layer of their own ([`cutout`], [`behind`]). `masks.rs` makes the mask videos and
//! `still.rs` the mask of a picture; ffmpeg only decodes and encodes.

mod background;
mod filter;
mod masks;
mod model;
mod motion;
mod still;
#[cfg(test)]
mod tests;

use crate::derive::{Job, Made, TimeMap, made};
use crate::generate::Stop;
use crate::ops::{self, Op};
use crate::project::{
    Anim, AssetKind, AssetRole, Clip, Item, ItemBody, Mask, Project, TextPreset, Track, TrackKind,
};
use crate::workspace::Workspace;
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use serde_json::json;
use std::cell::RefCell;
use std::path::Path;
use std::time::Instant;

pub use background::{
    Estimate, Part, blur_background, estimate, remove_background, restore_background,
};
use masks::{Plan, Stretch};
use model::Finder;

/// Width and height.
type Size = (usize, usize);

pub fn status() -> String {
    model::status()
}

/// True only for a locally installed model with the pinned size and SHA-256. No network.
pub fn ready() -> bool {
    model::ready()
}

/// Bytes [`get_ready`] has to download. None when the model is there.
pub fn download_size() -> Option<u64> {
    model::download_size()
}

/// Downloads the model unless it is there. Everything here does so by itself; this way the caller
/// hears how far it is.
pub fn get_ready(progress: &mut dyn FnMut(&str), stop: &Stop) -> Result<()> {
    model::fetch(progress, stop)
}

/// What finds the people.
#[cfg(not(test))]
fn finder() -> impl Finder {
    model::Modnet::default()
}

/// Tests know where the person is without a download; `modnet` tries the real one.
#[cfg(test)]
fn finder() -> impl Finder {
    tests::Bright
}

#[derive(Debug, Serialize)]
pub struct CutoutReport {
    pub mask_asset: String,
    pub overlay_item: String,
    pub frames: usize,
    pub seconds_taken: f64,
}

/// Masks the main-track range and places its silent overlay copy. Saves no project file.
pub fn cutout(
    ws: &Workspace,
    project: &mut Project,
    project_dir: &Path,
    from: f64,
    to: f64,
    outline: f32,
    progress: &mut dyn FnMut(&str),
) -> Result<CutoutReport> {
    let stop = Stop::default();
    // Both the download and the work say how far they are.
    let progress = RefCell::new(progress);
    let mut last = 0;
    let mut job = Job {
        ws,
        dir: project_dir,
        stop: &stop,
        progress: &mut |done| {
            let tens = (done * 10.0) as u32 * 10;
            if tens > last {
                last = tens;
                progress.borrow_mut()(&format!("Cutting out the speaker, {tens}%"));
            }
        },
    };
    let mut fetch = || get_ready(&mut |line| progress.borrow_mut()(line), &stop);
    lay_over(&mut job, project, from, to, outline, &mut fetch)
}

/// Puts huge `words` between the person of a main clip and what is behind them, from `at` on for
/// `seconds` or to the end of the clip. Like the clip tools it saves nothing.
pub fn behind(
    job: &mut Job,
    project: &Project,
    item: &str,
    at: f64,
    seconds: f64,
    words: &str,
) -> Result<Made> {
    let shot = project
        .item(item)
        .with_context(|| format!("There is no clip {item:?} in this project."))?;
    let from = if shot.contains(at) { at } else { shot.start };
    let to = (from + seconds).min(shot.end());
    let mut next = project.clone();
    let stop = job.stop;
    let mut fetch = || get_ready(&mut |_| {}, stop);
    lay_over(job, &mut next, from, to, 0.0, &mut fetch)?;
    let added = ops::apply(
        &mut next,
        &Op::AddText {
            text: words.to_owned(),
            start: from,
            duration: to - from,
            preset: TextPreset::Mega,
            position: None,
            style: None,
            anim_in: None,
            anim_out: None,
            track: None,
        },
    )?;
    Ok(Made {
        project: made::checked(project, &next)?,
        said: "Put words behind the person".into(),
        items: added.items,
        moved: TimeMap::default(),
    })
}

/// Blurs what is behind the person in one clip or picture, or takes it away with a `blur` of 0:
/// then what is under it or the canvas shows there. Like the clip tools it saves nothing.
pub fn person(job: &mut Job, project: &Project, item: &str, blur: f32) -> Result<Made> {
    let clip = project
        .item(item)
        .with_context(|| format!("There is no clip {item:?} in this project."))?
        .clip()
        .context("This tool works on clips only.")?;
    let asset = project
        .asset(&clip.asset)
        .context("The clip has no file.")?;
    if asset.kind != AssetKind::Image {
        let own = [item.to_owned()];
        return if blur > 0.0 {
            blur_background(job, project, Part::Clips(&own), blur)
        } else {
            remove_background(job, project, Part::Clips(&own), None)
        };
    }
    let file = still::mask(job, &project.asset_path(job.dir, asset), &finder())?;
    let mut next = project.clone();
    let asset = adopt(job.ws, &mut next, job.dir, &file)?;
    let clip = next.item_mut(item).and_then(Item::clip_mut);
    clip.context("the clip is gone")?.mask = Some(Mask {
        asset,
        offset: 0.0,
        outline: 0.0,
        blur,
    });
    Ok(Made {
        project: made::checked(project, &next)?,
        said: if blur > 0.0 {
            "Blurred the background".into()
        } else {
            "Took the background away".into()
        },
        items: vec![item.into()],
        moved: TimeMap::default(),
    })
}

/// Lays whoever is in the main clip between two seconds over it, on a layer of their own. `fetch`
/// gets the network when it is needed.
fn lay_over(
    job: &mut Job,
    project: &mut Project,
    from: f64,
    to: f64,
    outline: f32,
    fetch: &mut dyn FnMut() -> Result<()>,
) -> Result<CutoutReport> {
    let (ws, project_dir) = (job.ws, job.dir);
    let started = Instant::now();
    ensure!(
        (0.0..=0.05).contains(&outline),
        "outline must be between 0 and 0.05 of canvas height"
    );
    let main = covering(project, from, to)?;
    let mut clip = subclip(main, from, to)?;
    let asset = project
        .asset(&clip.asset)
        .context("main clip's asset is missing")?;
    ensure!(
        asset.kind == AssetKind::Video,
        "cutout needs a video on the main track"
    );
    let stretch = Stretch {
        file: project.asset_path(project_dir, asset),
        from: clip.src_in,
        to: clip.src_out(to - from),
    };
    let finder = finder();
    let plan = Plan::new(project_dir, project.canvas.fps, &finder, &[stretch])?;
    if plan.work().is_some() {
        fetch()?;
    }
    let mask = plan.make(job, &finder)?.remove(0);
    let mut next = project.clone();
    let mask_asset = adopt(ws, &mut next, project_dir, &mask.file)?;
    clip.mask = Some(Mask {
        asset: mask_asset.clone(),
        offset: mask.from,
        outline,
        blur: 0.0,
    });
    let overlay_item = next.new_id("cutout");
    let item = over_main(main, overlay_item.clone(), from, to, clip);
    let mut track = if let Some(index) = next
        .tracks
        .iter()
        .position(|t| t.kind == TrackKind::Overlay && t.name == "Cut-out")
    {
        next.tracks.remove(index)
    } else {
        Track {
            id: next.new_id("track"),
            kind: TrackKind::Overlay,
            name: "Cut-out".into(),
            muted: false,
            hidden: false,
            locked: false,
            items: Vec::new(),
        }
    };
    track.hidden = false;
    track.items.push(item);
    next.tracks.push(track); // Later tracks draw above B-roll, including after a reused track moved.
    ops::apply_all(
        project,
        &[
            Op::Set {
                path: "/assets".into(),
                value: json!(next.assets),
            },
            Op::Set {
                path: "/tracks".into(),
                value: json!(next.tracks),
            },
        ],
    )?;
    Ok(CutoutReport {
        mask_asset,
        overlay_item,
        frames: mask.frames(),
        seconds_taken: started.elapsed().as_secs_f64(),
    })
}

/// The asset of a mask video, added when the project does not have it yet.
fn adopt(ws: &Workspace, project: &mut Project, project_dir: &Path, file: &Path) -> Result<String> {
    let known = |asset: &&crate::project::Asset| {
        asset.role == AssetRole::Mask && project.asset_path(project_dir, asset) == file
    };
    if let Some(asset) = project.assets.iter().find(known) {
        return Ok(asset.id.clone());
    }
    ws.add_asset(project, project_dir, file, AssetRole::Mask)
}

fn covering(project: &Project, from: f64, to: f64) -> Result<&Item> {
    ensure!(
        from.is_finite() && to.is_finite() && from >= 0.0 && to > from,
        "cutout needs a non-negative start and a positive duration"
    );
    let (_, item) = project
        .main_at(from)
        .context("cutout starts outside the main track")?;
    ensure!(
        to <= item.end() + 1e-7
            && !project
                .main()
                .items
                .iter()
                .any(|other| other.id != item.id && other.start > from && other.start < to - 1e-7),
        "cutout range crosses a cut; choose a range within one main-track clip"
    );
    Ok(item)
}

/// The cut-out's item: `clip` over [from, to) of `main`, moving as the main clip moves there.
fn over_main(main: &Item, id: String, from: f64, to: f64, clip: Clip) -> Item {
    let mut item = Item::new(id, from, to - from, ItemBody::Clip(clip));
    item.motion = ops::slice(main, from, to).motion;
    item
}

/// Frames every cut-out as the clip behind it is framed now. Beside it, its edge would show.
pub(crate) fn realign(project: &Project) -> Vec<Op> {
    let layers = project.tracks.iter().skip(1).flat_map(|track| &track.items);
    layers
        .filter_map(|item| {
            let clip = item
                .clip()
                .filter(|clip| clip.mask.is_some() && clip.frame.is_none())?;
            let (_, main) = project.main_at(item.start + 1e-6)?;
            let now = subclip(main, item.start, item.end().min(main.end())).ok()?;
            let same = now.asset == clip.asset
                && (now.src_in - clip.src_in).abs() < project.canvas.frame();
            let framed = |clip: &Clip| {
                json!({ "fit": clip.fit, "focus": clip.focus, "zooms": clip.zooms,
                    "ken_burns": clip.ken_burns, "crop": clip.crop })
            };
            (same && framed(&now) != framed(clip)).then(|| Op::Patch {
                item: item.id.clone(),
                patch: framed(&now),
            })
        })
        .collect()
}

fn subclip(main: &Item, from: f64, to: f64) -> Result<Clip> {
    let mut clip = main
        .clip()
        .context("cutout needs a video clip on the main track")?
        .clone();
    let offset = from - main.start;
    clip.src_in += offset * clip.speed;
    clip.muted = true;
    clip.transition = None;
    clip.fade_in = 0.0;
    clip.fade_out = 0.0;
    // It comes in and leaves with the main clip only where the range reaches the clip's ends.
    if let Some(anim) = &mut clip.anim {
        if offset > 1e-7 {
            anim.enter = Anim::None;
        }
        if to < main.end() - 1e-7 {
            anim.exit = Anim::None;
        }
    }
    clip.zooms
        .retain(|z| z.at < to - main.start && z.at + z.duration > offset);
    for zoom in &mut clip.zooms {
        zoom.at -= offset;
    }
    if let Some(kb) = &mut clip.ken_burns {
        kb.retain_phase(offset / main.duration, (to - main.start) / main.duration);
    }
    Ok(clip)
}
