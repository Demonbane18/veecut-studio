//! Small pictures along a video, so a clip on Studio's timeline shows what is in it.

use std::path::Path;

use anyhow::{Context, Result, ensure};

use crate::media;
use crate::project::AssetKind;
use crate::render::hdr;

/// Frames a second apart at least, so a short clip is not read more finely than anyone can see.
const CLOSEST: f64 = 0.5;
const COLUMNS: u32 = 16;
/// Pixels to decode, above which only keyframes are read: about three seconds of work.
const HEAVY: f64 = 4e9;

/// Pictures of one video at even steps, side by side in one sheet.
#[derive(Clone, Debug, PartialEq)]
pub struct Strip {
    /// Width and height of the sheet, and its RGBA pixels.
    pub size: [u32; 2],
    pub pixels: Vec<u8>,
    /// The size of one picture.
    pub width: u32,
    pub height: u32,
    pub frames: u32,
    /// Seconds of the source from one picture to the next.
    pub step: f64,
}

impl Strip {
    /// Where the picture for source time `t` is in the sheet: left, top, right and bottom, 0 to 1.
    pub fn at(&self, t: f64) -> [f32; 4] {
        self.place((t / self.step).round())
    }

    /// [`Strip::at`] for a clip that plays `from` to `to` of the source: a picture from inside it,
    /// never of what was cut away beside it. A clip between two pictures gets the nearer one.
    pub fn within(&self, t: f64, (from, to): (f64, f64)) -> [f32; 4] {
        /// Less than a frame, for times that were added up.
        const HAIR: f64 = 0.004;
        let first = ((from - HAIR) / self.step).ceil();
        let last = ((to - HAIR) / self.step).floor();
        self.place(if first <= last {
            (t / self.step).round().clamp(first, last)
        } else {
            ((from + to) / 2.0 / self.step).round()
        })
    }

    fn place(&self, frame: f64) -> [f32; 4] {
        let frame = (frame.max(0.0) as u32).min(self.frames - 1);
        let (x, y) = (frame % COLUMNS * self.width, frame / COLUMNS * self.height);
        let [w, h] = self.size.map(|side| side as f32);
        [
            x as f32 / w,
            y as f32 / h,
            (x + self.width) as f32 / w,
            (y + self.height) as f32 / h,
        ]
    }
}

/// At most `most` pictures of the video or image at `path`, `height` pixels tall.
///
/// A long or large video is read at its keyframes only, so a picture can then be up to a few
/// seconds older than its place.
pub fn strip(path: &Path, height: u32, most: u32) -> Result<Strip> {
    let info = media::probe(path)?;
    ensure!(
        info.width > 0 && info.height > 0 && info.kind != AssetKind::Audio,
        "{} has no picture",
        path.display()
    );
    let height = height.max(2) & !1;
    let width = f64::from(height) * f64::from(info.width) / f64::from(info.height);
    let width = (width.round() as u32).clamp(2, height * 4) & !1;
    let still = info.kind == AssetKind::Image || info.duration <= 0.0;
    let step = (info.duration / f64::from(most.max(1))).max(CLOSEST);
    let frames = if still {
        1
    } else {
        ((info.duration / step).ceil() as u32).clamp(1, most.max(1))
    };
    let (columns, rows) = (frames.min(COLUMNS), frames.div_ceil(COLUMNS));

    let picture = media::picture(path);
    // `tile` knows no 16-bit RGBA.
    let (tiled, read) = match picture.hdr {
        Some(_) => ("gbrap12le", "rgba64le"),
        None => ("rgba", "rgba"),
    };
    let matrix = match picture.matrix {
        Some(matrix) => format!("setparams=colorspace={matrix},"),
        None => String::new(),
    };
    let mut cmd = media::ffmpeg_command()?;
    let work = f64::from(info.width) * f64::from(info.height) * info.fps * info.duration;
    if work > HEAVY {
        cmd.args(["-skip_frame", "nokey"]);
    }
    let even = if still {
        String::new()
    } else {
        // `up` takes the frame that shows at each step. `near` would take one from up to half a
        // step later, which a clip that ends in between has cut away. Past the last frame the
        // filter repeats it, so the sheet is always full.
        format!("fps=1/{step:.6}:start_time=0:round=up,tpad=stop=-1:stop_mode=clone,")
    };
    cmd.args(["-an", "-sn", "-i"]).arg(path).args([
        "-vf",
        &format!(
            "{matrix}{even}scale={width}:{height}:flags=fast_bilinear,format={tiled},tile={columns}x{rows}:nb_frames={frames}"
        ),
        "-frames:v",
        "1",
        "-f",
        "rawvideo",
        "-pix_fmt",
        read,
        "-",
    ]);
    let mut pixels = media::run(&mut cmd)
        .with_context(|| format!("reading pictures from {}", path.display()))?;
    let size = [columns * width, rows * height];
    let bytes = size[0] as usize * size[1] as usize * 4;
    if let Some(hdr) = picture.hdr
        && pixels.len() == bytes * 2
    {
        let mut sdr = vec![0; bytes];
        hdr::to_sdr(hdr, &pixels, &mut sdr, size[0] as usize, None);
        pixels = sdr;
    }
    ensure!(
        pixels.len() == bytes,
        "{} gave no complete picture",
        path.display()
    );
    Ok(Strip {
        size,
        pixels,
        width,
        height,
        frames,
        step,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The colour in the middle of the picture for `t`.
    fn colour(strip: &Strip, t: f64) -> [u8; 3] {
        let [left, top, right, bottom] = strip.at(t);
        let at = |a: f32, b: f32, size: u32| ((a + b) / 2.0 * size as f32) as usize;
        let (x, y) = (
            at(left, right, strip.size[0]),
            at(top, bottom, strip.size[1]),
        );
        let pixel = (y * strip.size[0] as usize + x) * 4;
        strip.pixels[pixel..pixel + 3].try_into().unwrap()
    }

    #[test]
    fn each_moment_shows_its_own_picture() {
        if media::ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("colours.mp4");
        // 12 s: red, then green from 5 s, then blue from 10 s.
        let mut cmd = media::ffmpeg_command().unwrap();
        for (colour, length) in [("red", 5), ("lime", 5), ("blue", 2)] {
            cmd.args(["-f", "lavfi", "-i"])
                .arg(format!("color={colour}:s=320x180:r=30:d={length}"));
        }
        cmd.args([
            "-filter_complex",
            "[0][1][2]concat=n=3",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(&file);
        media::run(&mut cmd).unwrap();

        let made = strip(&file, 36, 240).unwrap();
        assert_eq!((made.width, made.height, made.frames), (64, 36, 24));
        assert_eq!(made.step, 0.5);
        let main = |t| {
            let c = colour(&made, t);
            (0..3).max_by_key(|&i| c[i]).unwrap()
        };
        assert_eq!(
            [main(0.0), main(4.6), main(5.6), main(9.6), main(10.6)],
            [0, 0, 1, 1, 2]
        );
        // Past the end it is the last picture, not black.
        assert_eq!((main(11.99), main(500.0)), (2, 2));

        // Fewer pictures than half seconds: wider steps over the same length.
        let few = strip(&file, 36, 6).unwrap();
        assert_eq!((few.frames, few.step), (6, 2.0));
        assert_eq!(few.size, [6 * 64, 36]);

        // The picture of second 9, with three seconds to the next, is not of the blue after 10 s.
        let wide = strip(&file, 36, 4).unwrap();
        let green = colour(&wide, 9.0);
        assert!(
            wide.step == 3.0 && green[1] > 150 && green[2] < 90,
            "{green:?}"
        );

        let sound = dir.path().join("sound.wav");
        let mut cmd = media::ffmpeg_command().unwrap();
        cmd.args(["-f", "lavfi", "-i", "sine=d=1"]).arg(&sound);
        media::run(&mut cmd).unwrap();
        assert!(strip(&sound, 36, 10).is_err());
    }

    /// Eight pictures, one every two seconds; the first number `at` gives is the column.
    #[test]
    fn a_clip_shows_no_picture_from_beside_it() {
        let made = Strip {
            size: [8, 1],
            pixels: Vec::new(),
            width: 1,
            height: 1,
            frames: 8,
            step: 2.0,
        };
        let picture = |t, clip| (made.within(t, clip)[0] * 8.0) as u32;
        // 3 s to 9 s: the pictures of seconds 4, 6 and 8, also under a tile that reaches past it.
        let clip = (3.0, 9.0);
        let shown = [3.1, 4.4, 6.5, 8.9, 10.5, 12.0].map(|t| picture(t, clip));
        assert_eq!(shown, [2, 2, 3, 4, 4, 4]);
        // Ending where the next picture was taken, it does not show it.
        assert_eq!(picture(9.0, (4.0, 8.0)), 3);
        // Between two pictures there is only the nearer one.
        assert_eq!(picture(4.6, (4.4, 4.8)), 2);
        assert_eq!(picture(5.6, (5.4, 5.8)), 3);
    }

    /// The same skin tone as an HLG and a PQ camera code it (see `render::decode`'s test).
    #[test]
    fn hdr_footage_shows_its_real_colours() {
        if media::ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        for (transfer, skin) in [("arib-std-b67", "0xAD9A7E"), ("smpte2084", "0x887E72")] {
            let file = dir.path().join(format!("{transfer}.mkv"));
            let mut cmd = media::ffmpeg_command().unwrap();
            cmd.args(["-f", "lavfi", "-i"])
                .arg(format!("color=c={skin}:s=128x72:r=10:d=1,format=gbrp"))
                .arg("-vf")
                .arg(format!(
                    "scale=out_color_matrix=bt2020:out_range=tv,format=yuv444p10le,setparams=color_primaries=bt2020:color_trc={transfer}:colorspace=bt2020nc"
                ))
                .args(["-c:v", "ffv1"])
                .arg(&file);
            media::run(&mut cmd).unwrap();
            let made = strip(&file, 36, 10).unwrap();
            let off = colour(&made, 0.6)
                .into_iter()
                .zip([224u8, 172, 136])
                .map(|(got, want)| got.abs_diff(want));
            assert!(off.max() <= Some(8), "{transfer}: {:?}", colour(&made, 0.6));
        }
    }
}
