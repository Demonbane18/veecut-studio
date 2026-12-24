//! What a file shows and sounds like, judged from a few frames and a stretch of its sound.

use std::path::Path;

use anyhow::Result;
use rustface::Detector;

use super::face;
use super::{WINDOW, levels, loud_level, window_len};
use crate::media;

/// What a recording mostly shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shows {
    /// Someone in front of the camera.
    Person,
    /// A computer or phone screen, or slides.
    Screen,
    Other,
}

/// Frames looked at, spread evenly over the recording, and how wide.
const FRAMES: usize = 6;
const WIDTH: u32 = 480;

/// Looks at a few frames of the recording at `path`.
pub fn shows(path: &Path, duration: f64) -> Result<Shows> {
    let mut detector = face::detector()?;
    let mut seen = Vec::with_capacity(FRAMES);
    for k in 0..FRAMES {
        let t = duration * (k as f64 + 0.5) / FRAMES as f64;
        // A damaged stretch is no reason to stop.
        if let Ok(frame) = media::frame_rgba(path, t, WIDTH) {
            let gray = image::DynamicImage::ImageRgba8(frame).into_luma8();
            seen.push(Frame::look(&gray, detector.as_mut()));
        }
    }
    Ok(judge(&seen))
}

/// One frame, as shares of its pixels, and the height of its largest face.
#[derive(Clone, Copy, Debug)]
struct Frame {
    /// The same as their neighbours to the right and below.
    flat: f32,
    /// A hard step to one of them.
    hard: f32,
    face: Option<f32>,
}

impl Frame {
    fn look(gray: &image::GrayImage, detector: &mut dyn Detector) -> Self {
        let (w, h) = (gray.width() as usize, gray.height() as usize);
        let px = gray.as_raw();
        let (mut flat, mut hard) = (0usize, 0usize);
        for y in 0..h - 1 {
            for x in 0..w - 1 {
                let here = px[y * w + x];
                let step = here
                    .abs_diff(px[y * w + x + 1])
                    .max(here.abs_diff(px[(y + 1) * w + x]));
                flat += usize::from(step == 0);
                hard += usize::from(step > 60);
            }
        }
        let all = ((w - 1) * (h - 1)) as f32;
        Frame {
            flat: flat as f32 / all,
            hard: hard as f32 / all,
            face: face::largest(detector, px, gray.width(), gray.height()).map(|face| face.h),
        }
    }
}

fn judge(frames: &[Frame]) -> Shows {
    let middle = |of: fn(&Frame) -> f32| {
        let mut all: Vec<f32> = frames.iter().map(of).collect();
        all.sort_by(f32::total_cmp);
        all.get(all.len() / 2).copied().unwrap_or(0.0)
    };
    // Areas of one color with hard edges between them. A camera adds noise to every surface and
    // softens every edge. Slides can be nearly empty.
    let (flat, hard) = (middle(|f| f.flat), middle(|f| f.hard));
    let screen = flat * hard >= 0.022 || flat >= 0.85;
    let faces: Vec<f32> = frames.iter().filter_map(|f| f.face).collect();
    // The small face in a corner of a screen recording does not make it a talking head.
    let big = faces
        .iter()
        .filter(|face| !screen || **face >= 0.25)
        .count();
    if big * 3 >= frames.len() && big > 0 {
        Shows::Person
    } else if screen {
        Shows::Screen
    } else {
        Shows::Other
    }
}

/// Whether `pcm` sounds like someone talking: speech pauses again and again, music hardly does.
/// Silence and a steady hum are neither.
pub fn sounds_like_speech(pcm: &[f32], sample_rate: u32) -> bool {
    let mut db = levels(pcm, window_len(sample_rate));
    if (db.len() as f64) * WINDOW < 1.0 {
        return false;
    }
    let quiet = loud_level(&mut db) - 25.0;
    let share = db.iter().filter(|level| **level < quiet).count() as f32 / db.len() as f32;
    quiet > -85.0 && share >= 0.17
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A frame of 400 by 240 whose pixels `draw` chooses.
    fn frame(draw: impl Fn(u32, u32) -> u8, face: Option<f32>) -> Frame {
        let gray = image::GrayImage::from_fn(400, 240, |x, y| image::Luma([draw(x, y)]));
        let mut detector = face::detector().unwrap();
        let mut frame = Frame::look(&gray, detector.as_mut());
        assert_eq!(frame.face, None, "a drawing without a face");
        frame.face = face;
        frame
    }

    /// Noise as a camera adds it to every surface.
    fn noise(x: u32, y: u32) -> u8 {
        (x.wrapping_mul(2654435761)
            .wrapping_add(y.wrapping_mul(40503))
            >> 13) as u8
            % 9
    }

    #[test]
    fn screens_and_people_are_told_apart() {
        // Lines of text beside a side bar, dark on light.
        let editor = |x: u32, y: u32| match (x, y % 16) {
            (0..90, _) => 60,
            (100..330, 5..10) if (x / 3 + y / 16).is_multiple_of(3) => 40,
            _ => 250,
        };
        let slide = |x: u32, y: u32| {
            if (100..160).contains(&x) && y == 80 {
                240
            } else {
                20
            }
        };
        // A soft face-sized light over a noisy wall.
        let room = |x: u32, y: u32| 90 + noise(x, y) + (x.abs_diff(200).min(60) / 2) as u8;
        let of = |frame: Frame| judge(&[frame; 6]);
        assert_eq!(of(frame(editor, None)), Shows::Screen);
        assert_eq!(of(frame(slide, None)), Shows::Screen);
        assert_eq!(
            of(frame(editor, Some(0.15))),
            Shows::Screen,
            "a webcam in a corner"
        );
        assert_eq!(of(frame(room, Some(0.12))), Shows::Person);
        assert_eq!(of(frame(room, None)), Shows::Other);
        // One face in six frames is a passer-by, or a mistake.
        let mut frames = [frame(room, None); 6];
        frames[2].face = Some(0.4);
        assert_eq!(judge(&frames), Shows::Other);
        frames[4].face = Some(0.4);
        assert_eq!(judge(&frames), Shows::Person);
        assert_eq!(judge(&[]), Shows::Other);
    }

    #[test]
    fn speech_pauses_and_music_does_not() {
        let rate = 16_000;
        // Words of 0.3 s with a pause of 0.15 s, against the same tone with a beat in it.
        let sound = |between: f32, loud: f32| -> Vec<f32> {
            let level = |i: u32| {
                if i % (rate * 45 / 100) < rate * 3 / 10 {
                    1.0
                } else {
                    between
                }
            };
            (0..rate * 8)
                .map(|i| loud * level(i) * (i as f32 * 0.3).sin())
                .collect()
        };
        assert!(sounds_like_speech(&sound(0.01, 0.5), rate));
        assert!(
            sounds_like_speech(&sound(0.01, 0.01), rate),
            "a quiet voice"
        );
        assert!(!sounds_like_speech(&sound(0.3, 0.5), rate));
        assert!(!sounds_like_speech(&vec![0.0; rate as usize * 8], rate));
        assert!(!sounds_like_speech(&[], rate));
    }
}
