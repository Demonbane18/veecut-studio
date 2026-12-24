//! Local portrait cut-outs. MODNet runs in pure Rust; ffmpeg only decodes and encodes.

mod filter;
mod model;

use crate::derive::{Job, Made, TimeMap};
use crate::ops::{self, Op};
use crate::project::{
    Anim, Asset, AssetKind, AssetRole, Clip, Item, ItemBody, Mask, Project, TextPreset, Track,
    TrackKind,
};
use crate::{media, workspace::Workspace};
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::time::Instant;

pub fn status() -> String {
    model::status()
}

/// True only for a locally installed model with the pinned size and SHA-256. No network.
pub fn ready() -> bool {
    model::ready()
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
    let mut hear = |step: Step| {
        match step {
            Step::Said(line) => progress(line),
            Step::Frame(done, all) if done == 1 || done % 10 == 0 => {
                progress(&format!("Cut-out mask: {done}/{all} frames"));
            }
            Step::Frame(..) => {}
        }
        Ok(())
    };
    lay_over(ws, project, project_dir, from, to, outline, &mut hear)
}

fn lay_over(
    ws: &Workspace,
    project: &mut Project,
    project_dir: &Path,
    from: f64,
    to: f64,
    outline: f32,
    hear: &mut dyn FnMut(Step) -> Result<()>,
) -> Result<CutoutReport> {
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
    let source = project.asset_path(project_dir, asset);
    let source_from = clip.src_in;
    let source_to = clip.src_out(to - from);
    let (mask_path, frames) = make_mask(&source, project_dir, source_from, source_to, hear)?;
    let mut next = project.clone();
    let mask_asset = if let Some(existing) = next
        .assets
        .iter()
        .find(|a| a.role == AssetRole::Mask && next.asset_path(project_dir, a) == mask_path)
    {
        existing.id.clone()
    } else {
        ws.add_asset(&mut next, project_dir, &mask_path, AssetRole::Mask)?
    };
    clip.mask = Some(Mask {
        asset: mask_asset.clone(),
        offset: source_from,
        outline,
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
        frames,
        seconds_taken: started.elapsed().as_secs_f64(),
    })
}

/// Cuts the person out of a whole clip or picture where it stands: around them the clip turns
/// see-through, and what is under it or the backdrop shows. A short piece past both ends is
/// done too, so the clip can still be made a little longer. Like the clip tools it saves nothing.
pub fn person(job: &mut Job, project: &Project, item: &str) -> Result<Made> {
    let (track, index) = project
        .find(item)
        .with_context(|| format!("There is no clip {item:?} in this project."))?;
    let shot = &project.tracks[track].items[index];
    let clip = shot.clip().context("This tool works on clips only.")?;
    let asset = project
        .asset(&clip.asset)
        .context("The clip has no file.")?;
    ensure!(
        matches!(asset.kind, AssetKind::Video | AssetKind::Image),
        "A sound has no picture to cut out."
    );
    let source = project.asset_path(job.dir, asset);
    let (mask, offset) = if asset.kind == AssetKind::Image {
        (still_mask(&source, job)?, 0.0)
    } else {
        let from = (clip.src_in - SPARE).max(0.0);
        let mut to = clip.src_out(shot.duration) + SPARE;
        if asset.duration > 0.0 {
            to = to.min(asset.duration);
        }
        let dir = job.dir;
        let mut hear = |step: Step| told(job, step);
        (make_mask(&source, dir, from, to, &mut hear)?.0, from)
    };
    let mut next = project.clone();
    let known = |a: &&Asset| a.role == AssetRole::Mask && next.asset_path(job.dir, a) == mask;
    let mask = match next.assets.iter().find(known) {
        Some(asset) => asset.id.clone(),
        None => job
            .ws
            .add_asset(&mut next, job.dir, &mask, AssetRole::Mask)?,
    };
    let shot = &mut next.tracks[track].items[index];
    let clip = shot.clip_mut().context("This tool works on clips only.")?;
    clip.mask = Some(Mask {
        asset: mask,
        offset,
        outline: 0.0,
    });
    next.validate()?;
    Ok(Made {
        project: next,
        said: "Cut out the person".into(),
        items: vec![item.into()],
        moved: TimeMap::default(),
    })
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
    let (ws, dir) = (job.ws, job.dir);
    let mut hear = |step: Step| told(job, step);
    lay_over(ws, &mut next, dir, from, to, 0.0, &mut hear)?;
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
        project: next,
        said: "Put words behind the person".into(),
        items: added.items,
        moved: TimeMap::default(),
    })
}

fn told(job: &mut Job, step: Step) -> Result<()> {
    match step {
        Step::Said(line) => job.step(DOWNLOAD * fraction(line).unwrap_or(0.0)),
        Step::Frame(done, all) => {
            job.step(DOWNLOAD + (1.0 - DOWNLOAD) * done as f64 / all.max(1) as f64)
        }
    }
}

/// Seconds of the file cut out past both ends of a clip.
const SPARE: f64 = 1.0;
/// The share of the work that getting the model ready is.
const DOWNLOAD: f64 = 0.1;

/// What `make_mask` tells while it works. An error ends it.
enum Step<'a> {
    Said(&'a str),
    Frame(usize, usize),
}

/// How far a line such as "MODNet download: 3/25 bytes" says something is.
fn fraction(line: &str) -> Option<f64> {
    let (done, all) = line.split_once('/')?;
    let done: f64 = done.rsplit(' ').next()?.parse().ok()?;
    let all: f64 = all.split(' ').next()?.parse().ok()?;
    (all > 0.0).then(|| (done / all).clamp(0.0, 1.0))
}

/// The mask of a picture, as a picture.
fn still_mask(source: &Path, job: &mut Job) -> Result<PathBuf> {
    let source = source.canonicalize().context("finding the picture")?;
    let meta = fs::metadata(&source)?;
    let mut hash = Sha256::new();
    hash.update(source.as_os_str().as_encoded_bytes());
    let state = format!(
        "|{}|{:?}|{}|still-v1",
        meta.len(),
        meta.modified()?,
        model::SHA
    );
    hash.update(state);
    let cache = job.dir.join(".cache/masks");
    fs::create_dir_all(&cache)?;
    let path = cache.join(format!("{:x}.png", hash.finalize()));
    if path.is_file() {
        return Ok(path);
    }
    let picture = image::ImageReader::open(&source)?
        .with_guessed_format()?
        .decode()
        .with_context(|| format!("reading {}", source.display()))?;
    let rgb = picture.to_rgb8();
    let (w, h) = rgb.dimensions();
    let mut downloaded = 0.0;
    let mut model = model::Model::load(w, h, &mut |line| {
        downloaded = fraction(line).unwrap_or(downloaded);
        let _ = job.step(0.5 * downloaded);
    })?;
    job.step(0.5)?;
    let mut mask = Vec::new();
    model.infer(&rgb, &mut mask)?;
    let mut full = FullSize::new(w, h);
    full.mask(&rgb, &model, &mask);
    let gray =
        image::GrayImage::from_raw(w, h, full.gray).context("the mask has the wrong size")?;
    let part = tempfile::Builder::new()
        .prefix("mask-")
        .suffix(".part")
        .tempfile_in(&cache)?;
    gray.write_to(
        &mut std::io::BufWriter::new(part.as_file()),
        image::ImageFormat::Png,
    )?;
    part.persist(&path).context("saving the mask")?;
    job.step(1.0)?;
    Ok(path)
}

/// Brings the model's small masks to the size of the picture, their edge along the picture's own.
struct FullSize {
    guided: filter::Guided,
    luma: Vec<f32>,
    full: Vec<f32>,
    gray: Vec<u8>,
}

impl FullSize {
    fn new(width: u32, height: u32) -> Self {
        let (width, height) = (width as usize, height as usize);
        Self {
            guided: filter::Guided::new(width, height),
            luma: vec![0.0; width * height],
            full: vec![0.0; width * height],
            gray: vec![0; width * height],
        }
    }

    fn mask(&mut self, rgb: &image::RgbImage, model: &model::Model, mask: &[f32]) -> &[u8] {
        for (luma, p) in self.luma.iter_mut().zip(rgb.pixels()) {
            *luma = (0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32) / 255.0;
        }
        let (mw, mh) = (model.width as usize, model.height as usize);
        let (w, h) = (rgb.width() as usize, rgb.height() as usize);
        upsample(mask, mw, mh, &mut self.full, w, h);
        let radius = (w / mw).max(1) * 4;
        self.guided.refine(&self.luma, &mut self.full, radius);
        for (gray, value) in self.gray.iter_mut().zip(&self.full) {
            *gray = (value * 255.0).round() as u8;
        }
        &self.gray
    }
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

// Reap both ffmpeg children on inference, read, write and early-exit errors.
struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn make_mask(
    source: &Path,
    dir: &Path,
    from: f64,
    to: f64,
    hear: &mut dyn FnMut(Step) -> Result<()>,
) -> Result<(PathBuf, usize)> {
    let source = source.canonicalize().context("finding cutout source")?;
    let meta = fs::metadata(&source)?;
    let info = media::probe(&source)?;
    ensure!(
        info.width > 0 && info.height > 0 && info.fps.is_finite() && info.fps > 0.0,
        "cutout source has no usable video dimensions or frame rate"
    );
    ensure!(
        to <= info.duration + 1.0 / info.fps,
        "cutout source range runs past the video"
    );
    let mut hash = Sha256::new();
    hash.update(source.as_os_str().as_encoded_bytes());
    hash.update(format!(
        "|{}|{:?}|{from:.9}|{to:.9}|{}|guided-v3",
        meta.len(),
        meta.modified()?,
        model::SHA
    ));
    let cache = dir.join(".cache/masks");
    fs::create_dir_all(&cache)?;
    let path = cache.join(format!("{:x}.mkv", hash.finalize()));
    if path.is_file() {
        let cached = media::probe(&path)?;
        ensure!(
            cached.width == info.width
                && cached.height == info.height
                && (cached.fps - info.fps).abs() < 0.001,
            "cached mask metadata is invalid: {}",
            path.display()
        );
        hear(Step::Said("Reusing cached cut-out mask"))?;
        return Ok((path, (cached.duration * cached.fps).round() as usize));
    }
    let mut heard = Ok(());
    let mut model = model::Model::load(info.width, info.height, &mut |line| {
        if heard.is_ok() {
            heard = hear(Step::Said(line));
        }
    })?;
    heard?;
    let part = tempfile::Builder::new()
        .prefix("mask-")
        .suffix(".part")
        .tempfile_in(&cache)?;
    let duration = to - from;
    let mut cmd = media::ffmpeg_command()?;
    // The same frame for the same source time as the clip the mask will cover.
    let frames = media::Frames::From {
        speed: 1.0,
        fps: info.fps,
        len: duration,
    };
    media::picture_args(&mut cmd, &source, from, frames, "null");
    let mut decoder = Process(
        cmd.args(["-t", &duration.to_string(), "-f", "rawvideo"])
            .args(["-pix_fmt", "rgb24", "pipe:1"])
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()?,
    );
    let mut encoder = Process(
        media::ffmpeg_command()?
            .args([
                "-y",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "gray",
                "-s",
                &format!("{}x{}", info.width, info.height),
                "-r",
                &info.fps.to_string(),
                "-i",
                "pipe:0",
                "-an",
                "-c:v",
                "ffv1",
                "-level",
                "3",
                "-pix_fmt",
                "gray",
                "-f",
                "matroska",
            ])
            .arg(part.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()?,
    );
    let mut input = decoder
        .0
        .stdout
        .take()
        .context("ffmpeg decoder has no output")?;
    let mut output = encoder
        .0
        .stdin
        .take()
        .context("ffmpeg encoder has no input")?;
    let mut rgb = image::RgbImage::new(info.width, info.height);
    let all = (duration * info.fps).ceil() as usize;
    let mut previous = Vec::new();
    let mut mask = Vec::with_capacity((model.width * model.height) as usize);
    let mut full = FullSize::new(info.width, info.height);
    let mut frames = 0;
    loop {
        let bytes: &mut [u8] = rgb.as_mut();
        let first = input.read(&mut bytes[..1])?;
        if first == 0 {
            break;
        }
        input
            .read_exact(&mut bytes[1..])
            .context("ffmpeg returned a partial source frame")?;
        model.infer(&rgb, &mut mask)?;
        filter::smooth(&mut mask, &mut previous);
        output.write_all(full.mask(&rgb, &model, &mask))?;
        frames += 1;
        hear(Step::Frame(frames, all))?;
    }
    drop(output);
    ensure!(
        decoder.0.wait()?.success(),
        "ffmpeg could not decode the cutout range"
    );
    ensure!(
        encoder.0.wait()?.success(),
        "ffmpeg could not encode the cutout mask"
    );
    if frames == 0 {
        bail!("cutout range contains no video frames");
    }
    ensure!(
        (frames as f64 / info.fps - duration).abs() <= 1.1 / info.fps,
        "decoded cutout range is shorter than requested"
    );
    part.persist(&path)
        .context("saving completed cutout mask")?;
    Ok((path, frames))
}

fn upsample(src: &[f32], sw: usize, sh: usize, dst: &mut [f32], dw: usize, dh: usize) {
    for y in 0..dh {
        let sy = ((y as f32 + 0.5) * sh as f32 / dh as f32 - 0.5).clamp(0.0, (sh - 1) as f32);
        let y0 = sy as usize;
        let y1 = (y0 + 1).min(sh - 1);
        let fy = sy - y0 as f32;
        for x in 0..dw {
            let sx = ((x as f32 + 0.5) * sw as f32 / dw as f32 - 0.5).clamp(0.0, (sw - 1) as f32);
            let x0 = sx as usize;
            let x1 = (x0 + 1).min(sw - 1);
            let fx = sx - x0 as f32;
            let a = src[y0 * sw + x0] * (1.0 - fx) + src[y0 * sw + x1] * fx;
            let b = src[y1 * sw + x0] * (1.0 - fx) + src[y1 * sw + x1] * fx;
            dst[y * dw + x] = a * (1.0 - fy) + b * fy;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{Canvas, Ease, Fit, KenBurns, Key, Motion, Point, VideoKind, Zoom};
    use crate::render::math::pose_at;
    #[test]
    fn the_cutout_moves_with_the_main_clip() {
        let key = |t, x, scale| Key {
            t,
            x,
            y: 0.0,
            scale,
            scale_x: 1.0,
            rotate: 0.0,
            opacity: 1.0,
            reveal: 1.0,
            ease: Ease::Linear,
        };
        let mut main = Item::new("one", 1.0, 8.0, ItemBody::Clip(Clip::new("camera", 0.0)));
        main.motion = Some(Motion {
            keys: vec![key(0.0, 0.0, 1.0), key(4.0, 0.2, 2.0), key(-1.0, 0.0, 1.0)],
            ..Motion::default()
        });
        for (from, to) in [(1.0, 9.0), (3.0, 7.0), (6.0, 9.0)] {
            let cut = over_main(&main, "cut".into(), from, to, Clip::new("camera", 0.0));
            let mut t = from;
            while t < to {
                let (a, b) = (pose_at(&cut, t - from), pose_at(&main, t - main.start));
                assert!(
                    (a.x - b.x).abs() < 1e-4 && (a.scale - b.scale).abs() < 1e-4,
                    "{from}..{to} at {t}: {a:?} and {b:?}"
                );
                t += 0.25;
            }
        }
    }

    #[test]
    fn rejects_cut_crossings_and_preserves_subrange_framing() {
        let mut p = Project::new("test", VideoKind::Documentary, Canvas::landscape());
        let mut clip = Clip::new("camera", 10.0);
        clip.speed = 2.0;
        clip.fit = Fit::Contain;
        clip.focus = Some(Point { x: 0.3, y: 0.6 });
        clip.zooms.push(Zoom {
            at: 1.0,
            duration: 4.0,
            scale: 1.5,
            focus: None,
            ease: 1.0,
        });
        clip.ken_burns = Some(KenBurns {
            from_scale: 1.0,
            to_scale: 2.0,
            from_focus: None,
            to_focus: Some(Point::CENTER),
            smooth: false,
            phase: [0.0, 1.0],
        });
        p.main_mut()
            .items
            .push(Item::new("one", 0.0, 8.0, ItemBody::Clip(clip.clone())));
        p.main_mut()
            .items
            .push(Item::new("two", 8.0, 2.0, ItemBody::Clip(clip)));
        assert!(
            covering(&p, 7.0, 9.0)
                .unwrap_err()
                .to_string()
                .contains("crosses a cut")
        );
        assert!(covering(&p, 0.0, 8.0).is_ok());
        assert!(covering(&p, f64::NAN, 2.0).is_err());
        for smooth in [false, true] {
            p.main_mut().items[0]
                .clip_mut()
                .unwrap()
                .ken_burns
                .as_mut()
                .unwrap()
                .smooth = smooth;
            let main = covering(&p, 2.0, 4.0).unwrap();
            let cut = subclip(main, 2.0, 4.0).unwrap();
            assert_eq!(cut.asset, "camera");
            assert_eq!(cut.src_in, 14.0);
            assert_eq!(cut.speed, 2.0);
            assert_eq!(cut.fit, Fit::Contain);
            assert_eq!(cut.focus, main.clip().unwrap().focus);
            assert_eq!(cut.zooms[0].at, -1.0);
            assert_eq!(cut.zooms[0].duration, 4.0);
            assert_eq!(cut.ken_burns.as_ref().unwrap().from_scale, 1.0);
            assert_eq!(cut.ken_burns.as_ref().unwrap().to_scale, 2.0);
            assert_eq!(cut.ken_burns.as_ref().unwrap().phase, [0.25, 0.5]);
            for t in [0.0, 0.2, 0.8, 1.9] {
                let rect = crate::project::Rect {
                    x: 0.2,
                    y: 0.2,
                    w: 0.3,
                    h: 0.3,
                };
                let a = crate::render::canvas_rect(&cut, (1280, 720), (1280, 720), t, 2.0, rect);
                let b = crate::render::canvas_rect(
                    main.clip().unwrap(),
                    (1280, 720),
                    (1280, 720),
                    t + 2.0,
                    8.0,
                    rect,
                );
                assert!(
                    [a.x - b.x, a.y - b.y, a.w - b.w, a.h - b.h]
                        .iter()
                        .all(|d| d.abs() < 1e-6)
                );
            }
        }
    }
}
