//! Raw pictures out of ffmpeg and back into it, one frame at a time, so a long clip takes no more
//! memory than a short one.

use std::fs::File;
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use anyhow::{Context, Result, bail, ensure};

use super::sound::{Pcm, RATE};
use crate::media::{self, Frames, Picture};
use crate::render::hdr;

/// An ffmpeg run that ends with its owner, and what it said.
struct Run {
    child: Child,
    /// A file rather than a pipe: a pipe nobody reads fills up and stops ffmpeg.
    log: File,
}

impl Run {
    fn start(cmd: &mut Command) -> Result<Run> {
        let log = tempfile::tempfile().context("creating a temp file for ffmpeg's messages")?;
        let child = cmd
            .stderr(log.try_clone()?)
            .spawn()
            .context("starting ffmpeg")?;
        Ok(Run { child, log })
    }

    /// Waits for the run and fails with its last words when it failed.
    fn end(&mut self) -> Result<()> {
        if self.child.wait()?.success() {
            return Ok(());
        }
        let mut said = String::new();
        self.log.seek(SeekFrom::Start(0))?;
        let _ = self.log.read_to_string(&mut said);
        bail!("ffmpeg failed: {}", crate::qa::tail(&said))
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The picture of a video file, as the tools read and write it: planar 4:2:0 in BT.709, or RGBA
/// when the source is see-through or HDR (which becomes SDR on the way in, as in every render).
#[derive(Clone, Debug)]
pub(crate) struct Video {
    pub path: PathBuf,
    /// Even, as codecs want it: an odd last column or row is left out.
    pub width: usize,
    pub height: usize,
    /// Frames a second: the source's own, so slowing the result down later still finds them all.
    pub fps: f64,
    look: Picture,
}

impl Video {
    pub fn open(path: &Path, canvas_fps: f64) -> Result<Video> {
        let info = media::probe(path)?;
        ensure!(
            info.width >= 2 && info.height >= 2,
            "{} has no picture",
            path.display()
        );
        Ok(Video {
            path: path.to_path_buf(),
            width: info.width as usize & !1,
            height: info.height as usize & !1,
            // A screen recorder stores a frame when something changes; its average says little.
            fps: if info.fps >= 20.0 {
                info.fps
            } else {
                canvas_fps
            },
            look: media::picture(path),
        })
    }

    pub fn planar(&self) -> bool {
        !self.look.alpha && self.look.hdr.is_none()
    }

    /// Bytes of one frame.
    pub fn bytes(&self) -> usize {
        bytes(self.width, self.height, self.planar())
    }

    /// How many of its frames `seconds` are.
    pub fn count(&self, seconds: f64) -> usize {
        count(seconds, self.fps)
    }

    /// `count` frames from source second `from` on.
    pub fn read(&self, from: f64, count: usize) -> Result<Reader> {
        let (w, h) = (self.width, self.height);
        let crop = format!("crop={w}:{h}:0:0");
        let (filter, pixels) = if self.planar() {
            let to_yuv = "scale=flags=bicubic:out_color_matrix=bt709:out_range=tv,format=yuv420p";
            (format!("{crop},{to_yuv}"), "yuv420p")
        } else {
            (crop, self.rgba())
        };
        self.reader(
            from,
            (1.0, self.fps, count),
            filter,
            pixels,
            (w, self.bytes()),
        )
    }

    /// The same frames in grey, `w` x `h` pixels: enough to see what moves.
    pub fn read_small(&self, from: f64, count: usize, (w, h): (usize, usize)) -> Result<Reader> {
        let filter = format!("scale={w}:{h}:flags=area,format=gray");
        self.reader(from, (1.0, self.fps, count), filter, "gray", (w, w * h))
    }

    /// The same frames in colour, `w` x `h` pixels of red, green and blue.
    pub fn read_rgb(&self, from: f64, count: usize, (w, h): (usize, usize)) -> Result<Reader> {
        let filter = format!("scale={w}:{h}:flags=bicubic,format=rgb24");
        let room = (w * 3, w * h * 3);
        self.reader(from, (1.0, self.fps, count), filter, "rgb24", room)
    }

    /// `count` frames, `fps` a second, squeezed into squares of `side` x `side` cells: first how
    /// bright each cell is, then how blue, then how red.
    pub fn read_colours(&self, from: f64, fps: f64, count: usize, side: usize) -> Result<Reader> {
        let filter = format!("scale={side}:{side}:flags=area,format=yuv444p");
        let room = (side, side * side * 3);
        self.reader(from, (1.0, fps, count), filter, "yuv444p", room)
    }

    /// The frame on screen when a clip that plays at `speed` on a `fps` timeline reaches source
    /// second `at`: its pixels in `crop` (left, top, width, height) drawn `w` x `h` large. Picked,
    /// cut and scaled exactly as the renderer does.
    pub fn still(
        &self,
        at: f64,
        (speed, fps): (f64, f64),
        [left, top, wide, high]: [u32; 4],
        (w, h): (u32, u32),
    ) -> Result<image::RgbaImage> {
        let flags = media::TO_RGB;
        let filter = format!("crop={wide}:{high}:{left}:{top},scale={w}:{h}:flags={flags}");
        let mut frame = vec![0; w as usize * h as usize * 4];
        let room = (w as usize, frame.len());
        self.reader(at, (speed, fps, 1), filter, self.rgba(), room)?
            .next(&mut frame)?;
        image::RgbaImage::from_raw(w, h, frame).context("the frame has the wrong size")
    }

    fn rgba(&self) -> &'static str {
        if self.look.hdr.is_some() {
            "rgba64le"
        } else {
            "rgba"
        }
    }

    fn reader(
        &self,
        from: f64,
        (speed, fps, count): (f64, f64, usize),
        filter: String,
        pixels: &'static str,
        room: (usize, usize),
    ) -> Result<Reader> {
        let frames = Frames::From {
            speed,
            fps,
            len: (count as f64 * speed / fps).max(0.04),
        };
        let wanted = [String::from("-frames:v"), count.to_string()];
        Ok(Reader {
            raw: self.raw(from, frames, &filter, pixels, room, &wanted)?,
            video: self.clone(),
            from,
            step: speed / fps,
            done: 0,
            filter,
            pixels,
            room,
            held: None,
        })
    }

    fn raw(
        &self,
        from: f64,
        frames: Frames,
        filter: &str,
        pixels: &str,
        (row, size): (usize, usize),
        wanted: &[String],
    ) -> Result<Raw> {
        let mut cmd = media::ffmpeg_command()?;
        cmd.args(["-fflags", "+genpts"]);
        if self.look.libvpx {
            // As the renderer does: only libvpx keeps the alpha plane.
            cmd.args(["-c:v", "libvpx-vp9"]);
        }
        media::picture_args(&mut cmd, &self.path, from, frames, filter);
        cmd.args(wanted)
            .args(["-f", "rawvideo", "-pix_fmt", pixels, "-"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped());
        let mut run = Run::start(&mut cmd)?;
        let out = run.child.stdout.take().context("ffmpeg has no output")?;
        let wide = (self.look.hdr).filter(|_| pixels == "rgba64le");
        Ok(Raw {
            run,
            out,
            wide: wide.map(|hdr| (hdr, vec![0; size * 2])),
            row,
        })
    }

    /// Writes `fps` frames of `w` x `h` a second to `out`, in this picture's layout, with `sound`.
    pub(in crate::derive) fn write(
        &self,
        out: &Path,
        fps: f64,
        (w, h): (usize, usize),
        sound: Option<&Pcm>,
    ) -> Result<Writer> {
        let mut cmd = media::ffmpeg_command()?;
        cmd.args(["-y", "-f", "rawvideo", "-pix_fmt"])
            .arg(if self.planar() { "yuv420p" } else { "rgba" })
            .args(["-s", &format!("{w}x{h}"), "-r", &format!("{fps:.6}")])
            .args(["-i", "pipe:0"]);
        if let Some(sound) = sound {
            sound.input(&mut cmd);
        }
        cmd.args(["-map", "0:v:0"]);
        if sound.is_some() {
            cmd.args(["-map", "1:a:0", "-c:a", "pcm_s16le"]);
        }
        const TAGS: &str =
            "setparams=range=tv:color_primaries=bt709:color_trc=bt709:colorspace=bt709";
        let [vf, from_rgb, tags @ ..] = media::BT709;
        if self.look.alpha {
            let filter = format!(
                "scale=flags=bicubic:out_color_matrix=bt709:out_range=tv,format=yuva444p10le,{TAGS}"
            );
            cmd.args([vf, &filter])
                .args(["-c:v", "prores_ks", "-profile:v", "4444"]);
        } else {
            cmd.args([vf, if self.planar() { TAGS } else { from_rgb }]);
            // Good enough to be edited and encoded once more, with keyframes close together so the
            // editor can jump around in it.
            let gop = ((fps / 2.0).round().max(1.0) as u32).to_string();
            let rate = (w as f64 * h as f64 * fps * 0.3) as u64;
            match crate::render::encoder()? {
                "libx264" => cmd.args(["-c:v", "libx264", "-preset", "superfast", "-crf", "15"]),
                "h264_videotoolbox" => {
                    cmd.args(["-c:v", "h264_videotoolbox", "-b:v", &rate.to_string()])
                }
                other => cmd.args(["-c:v", other, "-q:v", "2"]),
            };
            cmd.args(["-g", &gop]);
        }
        cmd.args(tags).args(["-f", "mov"]).arg(out);
        cmd.stdin(Stdio::piped()).stdout(Stdio::null());
        Writer::start(cmd)
    }
}

/// Writes a mask of `w` x `h` grey pixels to `out`, `fps` frames a second: nothing is lost, and
/// every frame can be read without the ones before it. In QuickTime, because Matroska rounds times
/// to milliseconds, and a clip that starts halfway between two frames then got the wrong one.
pub(crate) fn write_mask(out: &Path, fps: f64, (w, h): (usize, usize)) -> Result<Writer> {
    let mut cmd = media::ffmpeg_command()?;
    cmd.args(["-y", "-f", "rawvideo", "-pix_fmt", "gray"])
        .args(["-s", &format!("{w}x{h}"), "-r", &format!("{fps:.6}")])
        .args(["-i", "pipe:0", "-c:v", "ffv1", "-level", "3"])
        .args(["-pix_fmt", "gray", "-f", "mov"])
        .arg(out)
        .stdin(Stdio::piped())
        .stdout(Stdio::null());
    Writer::start(cmd)
}

/// How many frames `seconds` are at `fps` a second, the last one perhaps cut short.
pub(super) fn count(seconds: f64, fps: f64) -> usize {
    (seconds * fps - 1e-3).ceil().max(1.0) as usize
}

pub(super) fn bytes(w: usize, h: usize, planar: bool) -> usize {
    if planar { w * h * 3 / 2 } else { w * h * 4 }
}

/// What one ffmpeg run decodes.
struct Raw {
    run: Run,
    out: ChildStdout,
    /// How an HDR source codes light, and room for one of its frames.
    wide: Option<(hdr::Hdr, Vec<u8>)>,
    /// Pixels in a row.
    row: usize,
}

impl Raw {
    /// Reads the next frame. False at the end.
    fn next(&mut self, frame: &mut [u8]) -> Result<bool> {
        let read = match &mut self.wide {
            Some((_, wide)) => self.out.read_exact(wide),
            None => self.out.read_exact(frame),
        };
        match read {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::UnexpectedEof => {
                self.run.end()?;
                return Ok(false);
            }
            Err(e) => return Err(e).context("reading frames from ffmpeg"),
        }
        if let Some((hdr, wide)) = &self.wide {
            hdr::to_sdr(*hdr, wide, frame, self.row, None);
        }
        Ok(true)
    }
}

/// The frames of a stretch of a video in order. Where the picture ends before the file does, as
/// when a recording's sound goes on, it is the last frame from there, as in every render.
pub(crate) struct Reader {
    raw: Raw,
    video: Video,
    from: f64,
    /// Source seconds from one frame to the next.
    step: f64,
    done: usize,
    filter: String,
    pixels: &'static str,
    room: (usize, usize),
    held: Option<Vec<u8>>,
}

impl Reader {
    pub fn next(&mut self, frame: &mut [u8]) -> Result<()> {
        if self.held.is_none() {
            if self.raw.next(frame)? {
                self.done += 1;
                return Ok(());
            }
            self.held = Some(self.last()?);
        }
        frame.copy_from_slice(self.held.as_deref().expect("just read"));
        Ok(())
    }

    /// The last frame there is when this stretch has none left.
    fn last(&self) -> Result<Vec<u8>> {
        let at = self.from + self.done as f64 * self.step;
        let mut all =
            self.video
                .raw(at, Frames::UpTo, &self.filter, self.pixels, self.room, &[])?;
        let (mut frame, mut spare) = (vec![0; self.room.1], vec![0; self.room.1]);
        let mut found = false;
        while all.next(&mut spare)? {
            std::mem::swap(&mut frame, &mut spare);
            found = true;
        }
        ensure!(
            found,
            "{} shows no picture at {at:.2} s",
            self.video.path.display()
        );
        Ok(frame)
    }
}

/// A new video file, frame by frame.
pub(crate) struct Writer {
    run: Run,
    input: Option<ChildStdin>,
}

impl Writer {
    fn start(mut cmd: Command) -> Result<Writer> {
        let mut run = Run::start(&mut cmd)?;
        let input = run.child.stdin.take().context("ffmpeg has no input")?;
        Ok(Writer {
            run,
            input: Some(input),
        })
    }

    pub fn add(&mut self, frame: &[u8]) -> Result<()> {
        let input = self.input.as_mut().context("the file is already closed")?;
        if let Err(e) = input.write_all(frame) {
            self.input = None;
            self.run.end()?;
            return Err(e).context("writing frames to ffmpeg");
        }
        Ok(())
    }

    /// Closes the file once ffmpeg has written everything.
    pub fn finish(mut self) -> Result<()> {
        self.input = None;
        self.run.end()
    }
}

impl Pcm {
    /// Adds these samples to a command as its next input.
    pub fn input(&self, cmd: &mut Command) {
        cmd.args(["-f", "f32le", "-ar", &RATE.to_string(), "-ac", "2", "-i"])
            .arg(self.path());
    }
}
