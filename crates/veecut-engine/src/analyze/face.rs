//! Where the faces are, so crops and zooms keep the speaker in frame and captions stay off the mouth.
//! Uses YuNet by Shiqi Yu and others (MIT), bundled in `assets/models`, which also sees faces from
//! the side and says where the mouth is. Callers must treat a gap in a track as "not checked".

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex};

use anyhow::{Context, Result, ensure};
use tract_onnx::prelude::*;

use super::people::watch;
use crate::generate::Stop;
use crate::media;
use crate::project::{AssetKind, FaceSample, Point, Rect};

static MODEL: &[u8] = include_bytes!("../../assets/models/face_detection_yunet_2023mar.onnx");

/// Pictures are scaled down to this long side before anybody looks for faces in them.
pub(super) const LONG_SIDE: u32 = 640;
/// The same for a picture, where somebody is often small and further away.
const STILL: u32 = 1280;

/// How sure the network has to be. Holes and lamps get up to 0.68, people from the side 0.85.
const SURE: f32 = 0.7;

/// Two boxes that share this much of their area are the same face.
const SAME: f32 = 0.3;

/// Most faces in a project's track of a recording; in long ones they are further apart.
const MAX_SAMPLES: f64 = 2400.0;

/// A face in a picture. Points are in pixels of it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Face {
    /// Brows to chin, in fractions of the picture.
    pub at: Rect,
    /// The height of the whole face, in pixels.
    pub tall: f32,
    /// Between the eyes, and halfway down to the tip of the nose.
    pub nose: Point,
    pub mouth: Point,
}

/// Finds the faces in gray pictures of one size, the largest first.
pub(super) type Looker = Box<dyn FnMut(&[u8]) -> Result<Vec<Face>>>;

/// The network, planned once for each size.
fn plan(w: usize, h: usize) -> Result<Arc<TypedRunnableModel>> {
    type Plans = HashMap<(usize, usize), Arc<TypedRunnableModel>>;
    static PLANS: LazyLock<Mutex<Plans>> = LazyLock::new(Mutex::default);
    let mut plans = PLANS.lock().unwrap_or_else(|broken| broken.into_inner());
    if let Some(plan) = plans.get(&(w, h)) {
        return Ok(plan.clone());
    }
    // The file names the shapes of one size of picture; it works with any.
    let plan = tract_onnx::onnx()
        .with_ignore_value_info(true)
        .with_ignore_output_shapes(true)
        .model_for_read(&mut &MODEL[..])
        .and_then(|model| model.with_input_fact(0, f32::fact([1, 3, h, w]).into()))
        .and_then(|model| model.into_optimized())
        .and_then(|model| model.into_runnable())
        .context("the bundled face model is damaged; reinstall VeeCut")?;
    plans.insert((w, h), plan.clone());
    Ok(plan)
}

/// What one worker uses, picture after picture of `width` by `height`.
pub(super) fn looker(width: u32, height: u32) -> Result<Looker> {
    const STRIDES: [usize; 3] = [8, 16, 32];
    let (w, h) = (width as usize, height as usize);
    // The network halves the picture five times.
    let (wide, high) = (w.next_multiple_of(32), h.next_multiple_of(32));
    let mut state = plan(wide, high)?.spawn()?;
    Ok(Box::new(move |gray| {
        ensure!(gray.len() == w * h, "a picture of another size");
        let mut input = Tensor::zero::<f32>(&[1, 3, high, wide])?;
        let mut view = input.to_plain_array_view_mut::<f32>()?;
        let values = view.as_slice_mut().context("the input is in pieces")?;
        for channel in values.chunks_mut(wide * high) {
            for (row, line) in channel.chunks_mut(wide).zip(gray.chunks(w)) {
                for (value, pixel) in row.iter_mut().zip(line) {
                    *value = f32::from(*pixel);
                }
            }
        }
        let output = state.run(tvec!(input.into_tvalue()))?;
        // For each stride: how sure it is of a face, of the place, the box, and five points in it.
        let of = |what: usize, stride: usize| -> Result<Vec<f32>> {
            let view = output[what * STRIDES.len() + stride].to_plain_array_view::<f32>()?;
            Ok(view.iter().copied().collect())
        };
        let mut found: Vec<(f32, Face, [f32; 4])> = Vec::new();
        for (s, &stride) in STRIDES.iter().enumerate() {
            let (class, object, boxes, points) = (of(0, s)?, of(1, s)?, of(2, s)?, of(3, s)?);
            let columns = wide / stride;
            let size = stride as f32;
            for (i, (class, object)) in class.iter().zip(&object).enumerate() {
                let sure = (class.clamp(0.0, 1.0) * object.clamp(0.0, 1.0)).sqrt();
                if sure.is_nan() || sure < SURE {
                    continue;
                }
                let (x, y) = ((i % columns) as f32, (i / columns) as f32);
                let b = &boxes[i * 4..i * 4 + 4];
                let (bw, bh) = (b[2].exp() * size, b[3].exp() * size);
                let (left, top) = ((x + b[0]) * size - bw / 2.0, (y + b[1]) * size - bh / 2.0);
                let point = |n: usize| {
                    let p = &points[i * 10 + n * 2..];
                    Point::new((x + p[0]) * size, (y + p[1]) * size)
                };
                let middle = |a: Point, b: Point| Point::new((a.x + b.x) / 2.0, (a.y + b.y) / 2.0);
                let eyes = middle(point(0), point(1));
                let (w, h) = (w as f32, h as f32);
                // The network's box starts at the hairline and is narrow. What reads these boxes
                // expects them from the brows on and square.
                let tight = [
                    (left - 0.06 * bw).max(0.0),
                    (top + 0.06 * bh).max(0.0),
                    (left + 1.06 * bw).min(w),
                    (top + 0.9 * bh).min(h),
                ];
                if tight[2] <= tight[0] || tight[3] <= tight[1] {
                    continue;
                }
                let face = Face {
                    at: Rect {
                        x: tight[0] / w,
                        y: tight[1] / h,
                        w: (tight[2] - tight[0]) / w,
                        h: (tight[3] - tight[1]) / h,
                    },
                    tall: bh,
                    nose: Point::new(eyes.x, (eyes.y + point(2).y) / 2.0),
                    mouth: middle(point(3), point(4)),
                };
                found.push((sure, face, [left, top, left + bw, top + bh]));
            }
        }
        found.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut kept: Vec<(f32, Face, [f32; 4])> = Vec::new();
        for face in found {
            if kept.iter().all(|other| shared(face.2, other.2) < SAME) {
                kept.push(face);
            }
        }
        let mut faces: Vec<Face> = kept.into_iter().map(|(_, face, _)| face).collect();
        faces.sort_by(|a, b| area(b.at).total_cmp(&area(a.at)));
        Ok(faces)
    }))
}

fn area(at: Rect) -> f32 {
    at.w * at.h
}

/// How much of what two boxes cover both cover; edges are left, top, right, bottom.
fn shared(a: [f32; 4], b: [f32; 4]) -> f32 {
    let area = |r: [f32; 4]| (r[2] - r[0]).max(0.0) * (r[3] - r[1]).max(0.0);
    let both = area([
        a[0].max(b[0]),
        a[1].max(b[1]),
        a[2].min(b[2]),
        a[3].min(b[3]),
    ]);
    both / (area(a) + area(b) - both).max(1.0)
}

/// The largest face about every half second of `range` (source seconds), as boxes normalized to
/// the source picture. Moments with no face add nothing. Of a still picture every face, all at
/// second 0.
pub fn face_track(path: &Path, range: (f64, f64)) -> Result<Vec<FaceSample>> {
    if media::probe(path)?.kind == AssetKind::Image {
        return still(path);
    }
    Ok(watch(path, range, &Stop::default())?.largest())
}

fn still(path: &Path) -> Result<Vec<FaceSample>> {
    let picture = image::ImageReader::open(path)?.with_guessed_format()?;
    let gray = (picture.decode()?).thumbnail(STILL, STILL).to_luma8();
    let faces = looker(gray.width(), gray.height())?(&gray)?;
    Ok(faces.iter().map(|face| face.sample(0.0)).collect())
}

impl Face {
    pub(super) fn sample(&self, t: f64) -> FaceSample {
        let round = |v: f32| (v * 1000.0).round() / 1000.0;
        FaceSample {
            t,
            x: round(self.at.x),
            y: round(self.at.y),
            w: round(self.at.w),
            h: round(self.at.h),
        }
    }
}

/// `faces` in order of time, far enough apart to be few in a long recording.
pub(super) fn thinned(mut faces: Vec<FaceSample>) -> Vec<FaceSample> {
    let (Some(first), Some(last)) = (faces.first(), faces.last()) else {
        return faces;
    };
    let apart = (last.t - first.t) / MAX_SAMPLES;
    let mut next = f64::MIN;
    faces.retain(|face| {
        let keep = face.t >= next;
        if keep {
            next = face.t + apart - 0.01;
        }
        keep
    });
    faces
}

/// Median face center of a track, where framing crops and punch-ins aim.
pub fn focus(track: &[FaceSample]) -> Option<Point> {
    let mut xs: Vec<f32> = track.iter().map(|s| s.x + s.w / 2.0).collect();
    let mut ys: Vec<f32> = track.iter().map(|s| s.y + s.h / 2.0).collect();
    median(&mut xs)
        .zip(median(&mut ys))
        .map(|(x, y)| Point::new(x, y))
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

    #[test]
    fn a_long_track_keeps_its_ends_and_no_more_faces_than_it_needs() {
        let every = |n: i32| -> Vec<FaceSample> {
            let faces = (0..n).map(|i| at(f64::from(i) * 0.5, 0.4, 0.2, 0.2));
            faces.collect()
        };
        let thin = thinned(every(14_400));
        assert!((2300..=2401).contains(&thin.len()), "{}", thin.len());
        assert!(thin[0].t == 0.0 && thin[thin.len() - 1].t > 7190.0);
        assert_eq!(thinned(every(40)), every(40));
    }
}
