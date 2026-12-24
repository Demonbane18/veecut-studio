//! Where the face is, so crops and zooms keep the speaker in frame and captions stay off the mouth.
//! Uses rustface (BSD-2) with the SeetaFace frontal model bundled in `assets/models` (BSD-2,
//! VIPL group, ICT, CAS). The model finds frontal faces only: a turned head or a small face in a
//! wide shot leaves a gap in the track, and callers must treat a gap as "not checked".

use std::io::Read;
use std::path::Path;
use std::process::Stdio;

use anyhow::{Context, Result, bail};
use rustface::{Detector, FaceInfo, ImageData};

use crate::media;
use crate::project::{AssetKind, FaceSample, Point, Rect};

static MODEL: &[u8] = include_bytes!("../../assets/models/seeta_fd_frontal_v1.0.bin");

/// Frames are scaled down to this width before detection.
const DETECT_WIDTH: u32 = 480;

/// Seconds between detection frames.
const STEP: f64 = 0.5;

/// Most detection frames per recording; longer ones are sampled further apart.
const MAX_FRAMES: f64 = 1200.0;

/// The face detector, set up for pictures about [`DETECT_WIDTH`] wide.
pub(super) fn detector() -> Result<Box<dyn Detector>> {
    let model = rustface::read_model(MODEL)
        .context("the bundled face model is damaged; reinstall VeeCut")?;
    let mut detector = rustface::create_detector_with_model(model);
    detector.set_min_face_size(24);
    detector.set_score_thresh(2.0);
    detector.set_pyramid_scale_factor(0.8);
    detector.set_slide_window_step(4, 4);
    Ok(detector)
}

/// The largest face in a gray picture, as fractions of it.
pub(super) fn largest(
    detector: &mut dyn Detector,
    gray: &[u8],
    width: u32,
    height: u32,
) -> Option<Rect> {
    let faces = detector.detect(&ImageData::new(gray, width, height));
    let area = |face: &&FaceInfo| face.bbox().width() * face.bbox().height();
    place(faces.iter().max_by_key(area)?, (width, height))
}

fn place(face: &FaceInfo, (width, height): (u32, u32)) -> Option<Rect> {
    let b = face.bbox();
    let (w, h) = (width as f32, height as f32);
    let (x0, y0) = ((b.x() as f32).max(0.0), (b.y() as f32).max(0.0));
    let x1 = (b.x() as f32 + b.width() as f32).min(w);
    let y1 = (b.y() as f32 + b.height() as f32).min(h);
    (x1 > x0 && y1 > y0).then(|| Rect {
        x: x0 / w,
        y: y0 / h,
        w: (x1 - x0) / w,
        h: (y1 - y0) / h,
    })
}

/// The faces of a still picture, all at second 0.
fn still(path: &Path) -> Result<Vec<FaceSample>> {
    // Smaller faces count too: a large word would cover the whole head.
    const WIDTH: u32 = 640;
    let picture = image::ImageReader::open(path)?.with_guessed_format()?;
    // The width counts; a tall picture keeps its height.
    let gray = (picture.decode()?).thumbnail(WIDTH, u32::MAX).to_luma8();
    let size = gray.dimensions();
    let faces = detector()?.detect(&ImageData::new(&gray, size.0, size.1));
    let found = faces.iter().filter_map(|face| place(face, size));
    Ok(found.map(|face| sample(0.0, face)).collect())
}

fn sample(t: f64, face: Rect) -> FaceSample {
    FaceSample {
        t: (t * 100.0).round() / 100.0,
        x: round3(face.x),
        y: round3(face.y),
        w: round3(face.w),
        h: round3(face.h),
    }
}

/// The largest face about every half second of `range` (source seconds), as boxes normalized to
/// the source picture. One ffmpeg pass decodes the range; frames with no face add nothing. Of a
/// still picture every face.
pub fn face_track(path: &Path, range: (f64, f64)) -> Result<Vec<FaceSample>> {
    let info = media::probe(path)?;
    if info.kind == AssetKind::Image {
        return still(path);
    }
    if info.kind != AssetKind::Video || info.width == 0 || info.height == 0 {
        return Ok(Vec::new());
    }
    let start = range.0.max(0.0);
    let end = range.1.min(info.duration);
    if end - start < 0.1 {
        return Ok(Vec::new());
    }
    let step = STEP.max((end - start) / MAX_FRAMES);
    let width = info.width.min(DETECT_WIDTH) & !1;
    let height =
        ((info.height as f64 * width as f64 / info.width as f64).round() as u32).max(2) & !1;

    let mut detector = detector()?;
    let mut cmd = media::ffmpeg_command()?;
    let len = end - start;
    let frames = media::Frames::From {
        speed: 1.0,
        fps: 1.0 / step,
        len,
    };
    let scale = format!("scale={width}:{height}:flags=bicubic");
    media::picture_args(&mut cmd, path, start, frames, &scale);
    cmd.args(["-t", &format!("{len:.6}")])
        .args(["-f", "rawvideo", "-pix_fmt", "gray", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd
        .spawn()
        .with_context(|| format!("starting ffmpeg to find faces in {}", path.display()))?;
    let mut frames = child.stdout.take().context("ffmpeg gave no output pipe")?;

    let mut buf = vec![0u8; width as usize * height as usize];
    let mut track = Vec::new();
    let mut k = 0u32;
    while frames.read_exact(&mut buf).is_ok() {
        let t = start + f64::from(k) * step;
        k += 1;
        if let Some(face) = largest(detector.as_mut(), &buf, width, height) {
            track.push(sample(t, face));
        }
    }
    drop(frames);
    let _ = child.kill();
    let _ = child.wait();
    if k == 0 {
        bail!("ffmpeg returned no frames from {}", path.display());
    }
    Ok(track)
}

/// Median face center of a track, where framing crops and punch-ins aim.
pub fn focus(track: &[FaceSample]) -> Option<Point> {
    let mut xs: Vec<f32> = track.iter().map(|s| s.x + s.w / 2.0).collect();
    let mut ys: Vec<f32> = track.iter().map(|s| s.y + s.h / 2.0).collect();
    median(&mut xs)
        .zip(median(&mut ys))
        .map(|(x, y)| Point::new(x, y))
}

fn round3(v: f32) -> f32 {
    (v * 1000.0).round() / 1000.0
}

fn median(v: &mut [f32]) -> Option<f32> {
    if v.is_empty() {
        return None;
    }
    v.sort_by(f32::total_cmp);
    Some(v[v.len() / 2])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(t: f64, x: f32, y: f32, size: f32) -> FaceSample {
        FaceSample {
            t,
            x,
            y,
            w: size,
            h: size,
        }
    }

    #[test]
    fn focus_is_the_median_box_center_and_empty_without_faces() {
        assert_eq!(focus(&[]), None);
        let track = [
            at(0.0, 0.4, 0.2, 0.2),
            at(0.5, 0.4, 0.3, 0.2),
            at(1.0, 0.9, 0.9, 0.1),
        ];
        let f = focus(&track).unwrap();
        assert!((f.x - 0.5).abs() < 1e-6 && (f.y - 0.4).abs() < 1e-6);
    }
}
