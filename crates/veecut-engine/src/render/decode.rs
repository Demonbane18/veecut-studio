//! One ffmpeg process per active video clip, plus images decoded once.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use fast_image_resize::images::{Image, ImageRef};
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};

use crate::media::{self, Frames, Picture};
use crate::project::{AssetKind, Clip, Fit, Point, Rect};

use super::hdr;
use super::math::{self, CropRect};

#[derive(Clone)]
pub(crate) struct FrameReq {
    pub id: String,
    pub path: PathBuf,
    pub image: bool,
    /// Picture size the framing is computed for (the clip asset's size).
    pub src_w: u32,
    pub src_h: u32,
    /// The part of the source picture to frame, in source pixels (x, y, width, height).
    pub crop: Option<(u32, u32, u32, u32)>,
    pub src_t: f64,
    pub src_out: f64,
    pub speed: f64,
    pub fps: f64,
    pub fit: Fit,
    pub focus: Point,
    pub dec_w: u32,
    pub dec_h: u32,
    pub pad: [u8; 3],
    /// The file is another size than `src_w` x `src_h` (a mask): stretch it to that size first
    /// so it frames exactly like the clip.
    pub stretch: bool,
    /// No frame (a mask past its end) is a transparent picture, not an error.
    pub optional: bool,
}

/// Letterbox bars are transparent in sources with an alpha plane, and in HDR ones, whose bars get
/// their colour when the picture is converted: SDR colours do not belong in an HDR picture.
fn framing_filter(req: &FrameReq, crop: Option<(u32, u32, u32, u32)>, info: Picture) -> String {
    let stretch = if req.stretch {
        format!(
            "scale={}:{}:flags=bilinear,",
            req.src_w.max(2),
            req.src_h.max(2)
        )
    } else {
        String::new()
    };
    match req.fit {
        Fit::Cover => {
            let (x, y, w, h) = crop.unwrap_or((0, 0, req.src_w.max(2), req.src_h.max(2)));
            format!(
                "{stretch}crop={w}:{h}:{x}:{y},scale={}:{}:flags={},setsar=1",
                req.dec_w,
                req.dec_h,
                media::TO_RGB
            )
        }
        Fit::Contain => format!(
            "{stretch}{}scale={}:{}:force_original_aspect_ratio=decrease:flags={},{}pad={}:{}:(ow-iw)/2:(oh-ih)/2:color=0x{:02X}{:02X}{:02X}{},setsar=1",
            crop.map(|(x, y, w, h)| format!("crop={w}:{h}:{x}:{y},"))
                .unwrap_or_default(),
            req.dec_w,
            req.dec_h,
            media::TO_RGB,
            // `pad` knows no 16-bit RGBA; left to choose, ffmpeg takes a format without alpha.
            if info.hdr.is_some() {
                "format=gbrap12le,"
            } else {
                ""
            },
            req.dec_w,
            req.dec_h,
            req.pad[0],
            req.pad[1],
            req.pad[2],
            if info.alpha || info.hdr.is_some() {
                "@0"
            } else {
                ""
            }
        ),
    }
}

/// How a source-normalized point lands in the decoded (already framed) picture.
#[derive(Clone, Copy)]
enum FocusMap {
    Cover {
        crop: CropRect,
        src_w: f64,
        src_h: f64,
    },
    Contain {
        ox: f64,
        oy: f64,
        scale: f64,
        src_w: f64,
        src_h: f64,
        /// The part of the source drawn at (`ox`, `oy`), in source pixels.
        crop: CropRect,
    },
}

impl FocusMap {
    fn pixel(self, focus: Point, dec_w: f64, dec_h: f64) -> (f64, f64) {
        match self {
            FocusMap::Cover { crop, src_w, src_h } => {
                let sx = focus.x as f64 * src_w;
                let sy = focus.y as f64 * src_h;
                (
                    (sx - crop.x) / crop.w.max(1.0) * dec_w,
                    (sy - crop.y) / crop.h.max(1.0) * dec_h,
                )
            }
            FocusMap::Contain {
                ox,
                oy,
                scale,
                src_w,
                src_h,
                crop,
            } => (
                ox + (focus.x as f64 * src_w - crop.x) * scale,
                oy + (focus.y as f64 * src_h - crop.y) * scale,
            ),
        }
    }
}

/// Frames a playing or exporting decoder reads ahead, so ffmpeg decodes while a frame is
/// composed and encoded instead of waiting for it.
const READ_AHEAD: usize = 2;

struct VideoDecoder {
    child: Child,
    /// Frames in order from the reader thread. An error (`UnexpectedEof` at the end) comes last.
    frames: Receiver<std::io::Result<Vec<u8>>>,
    /// Used buffers going back to the reader thread to be filled again.
    spare: SyncSender<Vec<u8>>,
    stderr_thread: Option<JoinHandle<String>>,
}

impl Drop for VideoDecoder {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl VideoDecoder {
    /// Decodes `req`'s picture from its source time on, framed by `filter`; with `hold`, the
    /// frames up to that time instead (see `media::Frames`). `draft` starts at the keyframe before
    /// that time, which skips decoding up to it. A thread reads up to `ahead` frames (and the one
    /// it is reading) before they are asked for.
    fn spawn(
        req: &FrameReq,
        filter: &str,
        info: Picture,
        hold: bool,
        draft: bool,
        ahead: usize,
    ) -> Result<Self> {
        let mut cmd = media::ffmpeg_command()?;
        // No -noautorotate: phone rotation metadata is applied. +genpts keeps VFR timestamps usable.
        cmd.args(["-fflags", "+genpts"]);
        if info.libvpx {
            // ffmpeg's own VP9 decoder drops the alpha plane of transparent WebM; libvpx keeps it.
            cmd.args(["-c:v", "libvpx-vp9"]);
        }
        let frames = if hold {
            Frames::UpTo
        } else if draft {
            Frames::Near {
                speed: req.speed,
                fps: req.fps,
            }
        } else {
            Frames::From {
                speed: req.speed,
                fps: req.fps,
                len: req.src_out - req.src_t,
            }
        };
        media::picture_args(&mut cmd, &req.path, req.src_t, frames, filter);
        let pixels = if info.hdr.is_some() {
            "rgba64le"
        } else {
            "rgba"
        };
        cmd.args(["-f", "rawvideo", "-pix_fmt", pixels, "-"]);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd
            .spawn()
            .with_context(|| format!("starting ffmpeg to decode {}", req.path.display()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow!("ffmpeg stdout was not piped"))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| anyhow!("ffmpeg stderr was not piped"))?;
        let stderr_thread = std::thread::spawn(move || {
            let mut buf = Vec::new();
            let mut tmp = [0u8; 1024];
            let mut stderr = stderr;
            loop {
                match stderr.read(&mut tmp) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        buf.extend_from_slice(&tmp[..n]);
                        if buf.len() > 4096 {
                            buf.drain(0..buf.len() - 2048);
                        }
                    }
                }
            }
            String::from_utf8_lossy(&buf).trim().to_string()
        });
        let row = req.dec_w as usize;
        let frame_bytes = row * req.dec_h as usize * 4;
        let bars = (!info.alpha).then_some(req.pad);
        let (sender, frames) = sync_channel(ahead);
        let (spare, used) = sync_channel::<Vec<u8>>(ahead + 2);
        // Ends after the last frame, or when the decoder is dropped and nothing receives.
        std::thread::spawn(move || {
            let mut stdout = stdout;
            let mut wide = vec![
                0;
                if info.hdr.is_some() {
                    frame_bytes * 2
                } else {
                    0
                }
            ];
            loop {
                let mut buf = used.try_recv().unwrap_or_default();
                buf.resize(frame_bytes, 0);
                let read = match info.hdr {
                    Some(hdr) => stdout
                        .read_exact(&mut wide)
                        .map(|()| hdr::to_sdr(hdr, &wide, &mut buf, row, bars)),
                    None => stdout.read_exact(&mut buf),
                };
                let frame = read.map(|()| buf);
                let last = frame.is_err();
                if sender.send(frame).is_err() || last {
                    break;
                }
            }
        });
        Ok(VideoDecoder {
            child,
            frames,
            spare,
            stderr_thread: Some(stderr_thread),
        })
    }

    /// Takes the next frame into `buf`. False at the end of the stream.
    fn read_into(&mut self, buf: &mut Vec<u8>) -> Result<bool> {
        match self.frames.recv() {
            Ok(Ok(frame)) => {
                let _ = self.spare.try_send(std::mem::replace(buf, frame));
                Ok(true)
            }
            // The reader stops after the end, so asking again also finds the end.
            Ok(Err(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => Ok(false),
            Err(_) => Ok(false),
            Ok(Err(e)) => {
                let detail = self.stderr_tail();
                bail!(
                    "reading a frame from ffmpeg failed: {e}{}",
                    fmt_detail(&detail)
                )
            }
        }
    }

    fn stderr_tail(&mut self) -> String {
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.stderr_thread
            .take()
            .and_then(|h| h.join().ok())
            .unwrap_or_default()
    }
}

fn fmt_detail(detail: &str) -> String {
    if detail.is_empty() {
        String::new()
    } else {
        format!("\n{detail}")
    }
}

struct Slot {
    key: String,
    image: bool,
    dec: Option<VideoDecoder>,
    pixels: Vec<u8>,
    spare: Vec<u8>,
    w: u32,
    h: u32,
    map: FocusMap,
    origin: f64,
    /// Source second its decoder reads up to.
    until: f64,
    step: f64,
    next_i: u64,
    has_frame: bool,
    /// Some pixel of the source is not opaque (checked on the first frame).
    alpha: bool,
    alpha_checked: bool,
    generation: u64,
    /// The decoder started at a keyframe before the time asked for.
    draft: bool,
}

/// Keeps decoders alive across frames. Scrub keeps the last few; playback drops clips that ended.
pub(crate) struct DecoderPool {
    slots: Vec<Slot>,
    drop_unused: bool,
    /// Any picture near the time will do, as fast as possible (see `render_draft_frame`).
    pub draft: bool,
    generation: u64,
    resizer: Resizer,
    probes: HashMap<PathBuf, (u32, u32)>,
    resize_opts: ResizeOptions,
    /// Time spent starting decoders and reading frames from them (images: decoding them).
    pub decode_time: Duration,
}

impl DecoderPool {
    pub fn new(drop_unused: bool) -> Self {
        DecoderPool {
            slots: Vec::new(),
            drop_unused,
            draft: false,
            generation: 0,
            resizer: Resizer::new(),
            probes: HashMap::new(),
            resize_opts: ResizeOptions::new()
                .resize_alg(ResizeAlg::Convolution(FilterType::Bilinear))
                .use_alpha(false),
            decode_time: Duration::ZERO,
        }
    }

    pub fn probe_size(&mut self, path: &Path) -> Result<(u32, u32)> {
        if let Some(size) = self.probes.get(path) {
            return Ok(*size);
        }
        let info = media::probe(path)?;
        if info.width == 0 || info.height == 0 {
            bail!("{} has no picture size", path.display());
        }
        self.probes
            .insert(path.to_path_buf(), (info.width, info.height));
        Ok((info.width, info.height))
    }

    /// Writes the zoomed picture into `dest` (RGBA, `dest_w` x `dest_h`). Returns whether the
    /// picture may be transparent somewhere (decoded alpha, or no frame for an optional one).
    pub fn fill(
        &mut self,
        req: &FrameReq,
        scale: f32,
        focus: Point,
        dest_w: u32,
        dest_h: u32,
        dest: &mut Vec<u8>,
    ) -> Result<bool> {
        let (alpha, _) = self.fill_framed(req, scale, focus, dest_w, dest_h, dest)?;
        Ok(alpha)
    }

    /// [`Self::fill`], also saying where in `dest` the source picture landed, in fractions of
    /// it: less than the whole of it between letterbox bars, None without a frame.
    pub(super) fn fill_framed(
        &mut self,
        req: &FrameReq,
        scale: f32,
        focus: Point,
        dest_w: u32,
        dest_h: u32,
        dest: &mut Vec<u8>,
    ) -> Result<(bool, Option<Rect>)> {
        let started = Instant::now();
        let key = slot_key(req);
        let idx = if let Some(i) = self.slots.iter().position(|s| s.key == key) {
            self.ensure_frame(i, req)?;
            i
        } else {
            self.open_slot(req)?;
            self.slots.len() - 1
        };
        self.decode_time += started.elapsed();
        self.slots[idx].generation = self.generation;
        let (fx, fy) = self.slots[idx]
            .map
            .pixel(focus, req.dec_w as f64, req.dec_h as f64);
        let (x, y, w, h) =
            math::zoom_window(req.dec_w as f64, req.dec_h as f64, scale as f64, fx, fy);
        let slot = &self.slots[idx];
        let alpha = slot.alpha || !slot.has_frame;
        let content = slot.has_frame.then(|| match slot.map {
            FocusMap::Cover { .. } => Rect::FULL,
            FocusMap::Contain {
                ox,
                oy,
                scale,
                crop,
                ..
            } => Rect {
                x: ((ox - x) / w) as f32,
                y: ((oy - y) / h) as f32,
                w: (crop.w * scale / w) as f32,
                h: (crop.h * scale / h) as f32,
            },
        });
        self.blit_zoom(idx, x, y, w, h, dest_w, dest_h, dest)?;
        Ok((alpha, content))
    }

    /// Playback and export read on; a scrub may jump anywhere next, so it reads only one ahead.
    fn ahead(&self) -> usize {
        if self.drop_unused { READ_AHEAD } else { 0 }
    }

    pub fn end_frame(&mut self) {
        let g = self.generation;
        if self.drop_unused {
            self.slots.retain(|s| s.generation == g);
        } else if self.slots.len() > 6 {
            self.slots.sort_by_key(|s| std::cmp::Reverse(s.generation));
            self.slots.truncate(6);
        }
        self.generation = self.generation.wrapping_add(1);
    }

    fn open_slot(&mut self, req: &FrameReq) -> Result<()> {
        let info = if req.image {
            Picture::default()
        } else {
            media::picture(&req.path)
        };
        let (pixels, map, dec) = if req.image {
            let (pixels, map) = frame_image(req)?;
            (pixels, map, None)
        } else {
            let (map, dec) = decoder(req, info, false, self.draft, self.ahead())?;
            (Vec::new(), map, Some(dec))
        };
        let step = req.speed / req.fps.max(1.0);
        let mut slot = Slot {
            key: slot_key(req),
            image: req.image,
            dec,
            pixels,
            spare: Vec::new(),
            w: req.dec_w,
            h: req.dec_h,
            map,
            origin: req.src_t,
            until: req.src_out,
            step,
            next_i: 0,
            has_frame: req.image,
            alpha: false,
            alpha_checked: false,
            generation: self.generation,
            draft: self.draft,
        };
        if req.image {
            check_alpha(&mut slot);
        } else {
            first_frame(&mut slot, req, info)?;
        }
        self.slots.push(slot);
        Ok(())
    }

    fn ensure_frame(&mut self, idx: usize, req: &FrameReq) -> Result<()> {
        if self.slots[idx].image {
            return Ok(());
        }
        let step = self.slots[idx].step.max(1e-9);
        let want = ((req.src_t - self.slots[idx].origin) / step).round() as i64;
        let next = self.slots[idx].next_i as i64;
        let frame_bytes = self.slots[idx].w as usize * self.slots[idx].h as usize * 4;
        let max_skip: i64 = if frame_bytes > 4_000_000 { 3 } else { 12 };
        // A draft's pictures are early by up to a keyframe gap; an exact frame starts over. So does
        // a clip that was made longer since, whose decoder stops at the old end, and one that was
        // made shorter, whose decoder goes on past the new one.
        let (until, end) = (self.slots[idx].until, req.src_out);
        let usable = (self.draft || !self.slots[idx].draft)
            && req.src_t <= until + 1e-6
            && (until <= end + 1e-6 || req.src_t + step <= end);
        if usable && self.slots[idx].has_frame && want == next - 1 {
            return Ok(());
        }
        if usable && want >= next && want - next <= max_skip {
            while (self.slots[idx].next_i as i64) <= want {
                if !pull(&mut self.slots[idx])? {
                    break;
                }
            }
            return Ok(());
        }
        // Jump. Restart at the requested source time.
        let info = media::picture(&req.path);
        let (map, dec) = decoder(req, info, false, self.draft, self.ahead())?;
        let draft = self.draft;
        let slot = &mut self.slots[idx];
        slot.draft = draft;
        slot.dec = Some(dec);
        slot.map = map;
        slot.origin = req.src_t;
        slot.until = req.src_out;
        slot.step = req.speed / req.fps.max(1.0);
        slot.next_i = 0;
        slot.has_frame = false;
        first_frame(slot, req, info)
    }

    fn blit_zoom(
        &mut self,
        idx: usize,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        dest_w: u32,
        dest_h: u32,
        dest: &mut Vec<u8>,
    ) -> Result<()> {
        let need = dest_w as usize * dest_h as usize * 4;
        dest.resize(need, 0);
        let DecoderPool {
            slots,
            resizer,
            resize_opts,
            ..
        } = self;
        let slot = &slots[idx];
        if !slot.has_frame || slot.pixels.len() < slot.w as usize * slot.h as usize * 4 {
            dest.fill(0);
            return Ok(());
        }
        let full = (x - 0.0).abs() < 0.5
            && (y - 0.0).abs() < 0.5
            && (w - slot.w as f64).abs() < 0.5
            && (h - slot.h as f64).abs() < 0.5
            && dest_w == slot.w
            && dest_h == slot.h;
        if full {
            dest.copy_from_slice(&slot.pixels[..need]);
            return Ok(());
        }
        let src = ImageRef::new(slot.w, slot.h, &slot.pixels, PixelType::U8x4)
            .map_err(|e| anyhow!("decoded frame is the wrong size: {e}"))?;
        let mut dst = Image::from_slice_u8(dest_w, dest_h, dest, PixelType::U8x4)
            .map_err(|e| anyhow!("clip buffer is the wrong size: {e}"))?;
        let opts = resize_opts.use_alpha(slot.alpha).crop(x, y, w, h);
        resizer
            .resize(&src, &mut dst, &opts)
            .map_err(|e| anyhow!("scaling a clip frame failed: {e}"))?;
        Ok(())
    }
}

fn check_alpha(slot: &mut Slot) {
    if !slot.alpha_checked && slot.has_frame {
        slot.alpha = slot.pixels.iter().skip(3).step_by(4).any(|&a| a != 255);
        slot.alpha_checked = true;
    }
}

/// A decoder for `req` (see [`VideoDecoder::spawn`]) and the map from source points to its
/// framed picture.
fn decoder(
    req: &FrameReq,
    info: Picture,
    hold: bool,
    draft: bool,
    ahead: usize,
) -> Result<(FocusMap, VideoDecoder)> {
    let (map, filter) = video_framing(req, info);
    let dec = VideoDecoder::spawn(req, &filter, info, hold, draft, ahead)?;
    Ok((map, dec))
}

/// Reads the frame at `req.src_t` from `slot`'s new decoder. Past the picture's last frame
/// nothing comes, and the slot shows that frame, as `media::picture_args` describes; an optional
/// picture (a mask past its end) stays transparent instead.
fn first_frame(slot: &mut Slot, req: &FrameReq, info: Picture) -> Result<()> {
    if pull(slot)? || req.optional {
        return Ok(());
    }
    // ponytail: frames every frame since the keyframe before src_t (one GOP) on each start;
    // keep the held frame per file if long-GOP screen recordings scrub slowly past their end.
    // Every frame up to the time is read, so reading ahead only helps.
    let (_, mut last) = decoder(req, info, true, false, READ_AHEAD)?;
    while last.read_into(&mut slot.spare)? {
        std::mem::swap(&mut slot.pixels, &mut slot.spare);
        slot.has_frame = true;
    }
    if !slot.has_frame {
        bail!(
            "ffmpeg decoded no frame from {} at or before {:.3}s; check that the file plays, or replace it{}",
            req.path.display(),
            req.src_t,
            fmt_detail(&last.stderr_tail())
        );
    }
    check_alpha(slot);
    Ok(())
}

/// Reads the next frame. False at the end of the stream, where the slot keeps showing its last
/// frame: the clip ran out a frame early (VFR or a short file), or the picture ended before the
/// sound.
fn pull(slot: &mut Slot) -> Result<bool> {
    let Some(dec) = slot.dec.as_mut() else {
        return Ok(slot.has_frame);
    };
    if dec.read_into(&mut slot.spare)? {
        std::mem::swap(&mut slot.pixels, &mut slot.spare);
        slot.has_frame = true;
        slot.next_i += 1;
        check_alpha(slot);
        return Ok(true);
    }
    slot.next_i += 1;
    Ok(false)
}

/// A [`Clip::crop`] in pixels of a `src_w` x `src_h` source.
pub(crate) fn source_crop(r: Rect, src_w: u32, src_h: u32) -> (u32, u32, u32, u32) {
    let side = |from: f32, len: f32, full: u32| {
        let full = full.max(2);
        let len = ((len * full as f32).round() as u32).clamp(2, full);
        (((from * full as f32).round() as u32).min(full - len), len)
    };
    let (x, w) = side(r.x, r.w, src_w);
    let (y, h) = side(r.y, r.h, src_h);
    (x, y, w, h)
}

/// The cropped part of the source in pixels, and `focus` as fractions of that part.
fn within_crop(
    crop: Option<(u32, u32, u32, u32)>,
    src_w: u32,
    src_h: u32,
    focus: Point,
) -> (CropRect, f64, f64) {
    let (fx, fy) = (focus.x as f64, focus.y as f64);
    let Some((x, y, w, h)) = crop else {
        let all = CropRect {
            x: 0.0,
            y: 0.0,
            w: src_w as f64,
            h: src_h as f64,
        };
        return (all, fx, fy);
    };
    let part = CropRect {
        x: x as f64,
        y: y as f64,
        w: w as f64,
        h: h as f64,
    };
    let inside = |at: f64, from: f64, len: f64| ((at - from) / len).clamp(0.0, 1.0);
    (
        part,
        inside(fx * src_w as f64, part.x, part.w),
        inside(fy * src_h as f64, part.y, part.h),
    )
}

/// The map from source points to the decoded picture, and the source window ffmpeg crops first
/// (None for an uncropped `Fit::Contain`). Shared by decoding and by caption placement, so the
/// face a caption avoids is where the picture really draws it.
fn video_map(
    fit: Fit,
    src_w: u32,
    src_h: u32,
    dec_w: u32,
    dec_h: u32,
    focus: Point,
    crop: Option<(u32, u32, u32, u32)>,
) -> (FocusMap, Option<(u32, u32, u32, u32)>) {
    let (part, fx, fy) = within_crop(crop, src_w, src_h, focus);
    match fit {
        Fit::Cover => {
            let window = math::cover_crop(part.w, part.h, dec_w as f64, dec_h as f64, fx, fy);
            let (x, y, w, h) = math::crop_px(window, part.w as u32, part.h as u32);
            let px = (x + part.x as u32, y + part.y as u32, w, h);
            let map = FocusMap::Cover {
                crop: CropRect {
                    x: px.0 as f64,
                    y: px.1 as f64,
                    w: px.2 as f64,
                    h: px.3 as f64,
                },
                src_w: src_w as f64,
                src_h: src_h as f64,
            };
            (map, Some(px))
        }
        Fit::Contain => {
            let scale = (dec_w as f64 / part.w.max(1.0)).min(dec_h as f64 / part.h.max(1.0));
            let map = FocusMap::Contain {
                ox: (dec_w as f64 - part.w * scale) * 0.5,
                oy: (dec_h as f64 - part.h * scale) * 0.5,
                scale,
                src_w: src_w as f64,
                src_h: src_h as f64,
                crop: part,
            };
            (map, crop)
        }
    }
}

fn video_framing(req: &FrameReq, info: Picture) -> (FocusMap, String) {
    let (map, crop) = video_map(
        req.fit, req.src_w, req.src_h, req.dec_w, req.dec_h, req.focus, req.crop,
    );
    (map, framing_filter(req, crop, info))
}

/// Left, top, width and height of the source pixels that fill a `size` picture of `clip` before any
/// zoom: inside its crop, around its focus.
pub(crate) fn source_window(clip: &Clip, src: (u32, u32), size: (u32, u32)) -> [u32; 4] {
    let (_, window) = video_map(
        clip.fit,
        src.0,
        src.1,
        size.0,
        size.1,
        clip.focus.unwrap_or(Point::CENTER),
        clip.crop.map(|r| source_crop(r, src.0, src.1)),
    );
    let (x, y, w, h) = window.unwrap_or((0, 0, src.0, src.1));
    [x, y, w, h]
}

/// Where `r`, a rectangle of the source picture (fractions of the source), lands on the canvas
/// (fractions of the canvas) when `clip` is `local` seconds into its item: the same crop, focus
/// and zoom window `DecoderPool::fill` draws with, turned and mirrored like it. The result may reach
/// past the canvas edges.
pub fn canvas_rect(
    clip: &Clip,
    src: (u32, u32),
    canvas: (u32, u32),
    local: f64,
    duration: f64,
    r: Rect,
) -> Rect {
    let view = math::view_at(clip, local, duration);
    let seen = layer_rect(clip, src, math::lying(clip, canvas), view, r);
    math::mirrored(math::turned(seen, clip.turn), clip)
}

/// [`canvas_rect`] before the picture is turned and mirrored, zoomed by `scale` at `view`.
pub(super) fn layer_rect(
    clip: &Clip,
    src: (u32, u32),
    canvas: (u32, u32),
    (scale, view): (f32, Point),
    r: Rect,
) -> Rect {
    let (dec_w, dec_h) = math::decode_size(clip, canvas.0, canvas.1);
    let (map, _) = video_map(
        clip.fit,
        src.0,
        src.1,
        dec_w,
        dec_h,
        clip.focus.unwrap_or(Point::CENTER),
        clip.crop.map(|r| source_crop(r, src.0, src.1)),
    );
    let (dw, dh) = (dec_w as f64, dec_h as f64);
    let (fx, fy) = map.pixel(view, dw, dh);
    let (x, y, w, h) = math::zoom_window(dw, dh, scale as f64, fx, fy);
    let corner = |px: f32, py: f32| {
        let (cx, cy) = map.pixel(Point::new(px, py), dw, dh);
        (((cx - x) / w) as f32, ((cy - y) / h) as f32)
    };
    let (x0, y0) = corner(r.x, r.y);
    let (x1, y1) = corner(r.x + r.w, r.y + r.h);
    Rect {
        x: x0,
        y: y0,
        w: x1 - x0,
        h: y1 - y0,
    }
}

fn frame_image(req: &FrameReq) -> Result<(Vec<u8>, FocusMap)> {
    let img = image::ImageReader::open(&req.path)
        .with_context(|| format!("opening image {}", req.path.display()))?
        .with_guessed_format()
        .with_context(|| format!("{} is not a readable image", req.path.display()))?
        .decode()
        .with_context(|| format!("decoding image {}", req.path.display()))?
        .to_rgba8();
    let (sw, sh) = (img.width().max(1), img.height().max(1));
    // Framing geometry: a stretched mask frames as if it were the clip's size.
    let (gw, gh) = if req.stretch {
        (req.src_w.max(1), req.src_h.max(1))
    } else {
        (sw, sh)
    };
    let (kx, ky) = (sw as f64 / gw as f64, sh as f64 / gh as f64);
    let raw = img.into_raw();
    let src = ImageRef::new(sw, sh, &raw, PixelType::U8x4).map_err(|e| {
        anyhow!(
            "image {} could not be read as RGBA: {e}",
            req.path.display()
        )
    })?;
    let mut resizer = Resizer::new();
    let opts = ResizeOptions::new()
        .resize_alg(ResizeAlg::Convolution(FilterType::Bilinear))
        .use_alpha(true);
    let (part, fx, fy) = within_crop(req.crop, gw, gh, req.focus);
    match req.fit {
        Fit::Cover => {
            let mut crop =
                math::cover_crop(part.w, part.h, req.dec_w as f64, req.dec_h as f64, fx, fy);
            crop.x += part.x;
            crop.y += part.y;
            let mut dst = Image::new(req.dec_w, req.dec_h, PixelType::U8x4);
            let px_crop = opts.crop(crop.x * kx, crop.y * ky, crop.w * kx, crop.h * ky);
            resizer
                .resize(&src, &mut dst, &px_crop)
                .map_err(|e| anyhow!("scaling image {} failed: {e}", req.path.display()))?;
            let map = FocusMap::Cover {
                crop,
                src_w: gw as f64,
                src_h: gh as f64,
            };
            Ok((dst.into_vec(), map))
        }
        Fit::Contain => {
            let scale = (req.dec_w as f64 / part.w).min(req.dec_h as f64 / part.h);
            let iw = ((part.w * scale).round() as u32).clamp(1, req.dec_w);
            let ih = ((part.h * scale).round() as u32).clamp(1, req.dec_h);
            let mut fitted = Image::new(iw, ih, PixelType::U8x4);
            let fitted_opts = if req.crop.is_some() {
                opts.crop(part.x * kx, part.y * ky, part.w * kx, part.h * ky)
            } else {
                opts
            };
            resizer
                .resize(&src, &mut fitted, &fitted_opts)
                .map_err(|e| anyhow!("scaling image {} failed: {e}", req.path.display()))?;
            // Pictures with transparency get clear bars, like videos with an alpha plane.
            let clear = raw.iter().skip(3).step_by(4).any(|&a| a != 255);
            let mut framed = vec![0u8; req.dec_w as usize * req.dec_h as usize * 4];
            fill_rgba(&mut framed, req.pad, if clear { 0 } else { 255 });
            let ox = (req.dec_w - iw) / 2;
            let oy = (req.dec_h - ih) / 2;
            blit_opaque(&mut framed, req.dec_w, fitted.buffer(), iw, ih, ox, oy);
            let map = FocusMap::Contain {
                ox: ox as f64,
                oy: oy as f64,
                scale,
                src_w: gw as f64,
                src_h: gh as f64,
                crop: part,
            };
            Ok((framed, map))
        }
    }
}

fn fill_rgba(buf: &mut [u8], rgb: [u8; 3], alpha: u8) {
    for px in buf.as_chunks_mut::<4>().0 {
        px.copy_from_slice(&[rgb[0], rgb[1], rgb[2], alpha]);
    }
}

fn blit_opaque(dst: &mut [u8], dst_w: u32, src: &[u8], sw: u32, sh: u32, x: u32, y: u32) {
    let row = sw as usize * 4;
    for row_i in 0..sh {
        let dy = y + row_i;
        let src_off = row_i as usize * row;
        let dst_off = (dy as usize * dst_w as usize + x as usize) * 4;
        let n = row
            .min(src.len().saturating_sub(src_off))
            .min(dst.len().saturating_sub(dst_off));
        dst[dst_off..dst_off + n].copy_from_slice(&src[src_off..src_off + n]);
    }
}

fn slot_key(req: &FrameReq) -> String {
    // Video clips of the same file still need their own decoder (crossfade). Images share one.
    let id = if req.image { "" } else { req.id.as_str() };
    format!(
        "{id}|{}|{}|{}x{}|{:?}|{:.5}|{:.5}|{}x{}|{}|{:.4},{:.4}|{:02X}{:02X}{:02X}",
        req.path.display(),
        req.image as u8,
        req.src_w,
        req.src_h,
        req.crop,
        req.speed,
        req.fps,
        req.dec_w,
        req.dec_h,
        match req.fit {
            Fit::Cover => 0,
            Fit::Contain => 1,
        },
        req.focus.x,
        req.focus.y,
        req.pad[0],
        req.pad[1],
        req.pad[2]
    )
}

pub(crate) fn is_image(kind: AssetKind) -> bool {
    kind == AssetKind::Image
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compare_serial_and_parallel_resize(scale: f32) {
        let serial = rayon::ThreadPoolBuilder::new()
            .num_threads(1)
            .build()
            .unwrap();
        let parallel = rayon::ThreadPoolBuilder::new()
            .num_threads(4)
            .build()
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pattern.png");
        for alpha in [false, true] {
            let image = image::RgbaImage::from_fn(1280, 720, |x, y| {
                image::Rgba([
                    (x.wrapping_mul(37) ^ y.wrapping_mul(13)) as u8,
                    (x + y * 3) as u8,
                    (x * 7 + y * 17) as u8,
                    if alpha { (x * 11 + y * 5) as u8 } else { 255 },
                ])
            });
            image.save(&path).unwrap();
            let req = FrameReq {
                id: "clip".into(),
                path: path.clone(),
                image: true,
                src_w: 1280,
                src_h: 720,
                crop: None,
                src_t: 0.0,
                src_out: 1.0,
                speed: 1.0,
                fps: 30.0,
                fit: Fit::Cover,
                focus: Point::CENTER,
                dec_w: 432,
                dec_h: 768,
                pad: [0; 3],
                stretch: false,
                optional: false,
            };
            let render = || {
                let mut pool = DecoderPool::new(true);
                let mut pixels = Vec::new();
                pool.fill(&req, scale, Point::new(0.61, 0.37), 360, 640, &mut pixels)
                    .unwrap();
                pixels
            };
            // One worker runs the original convolution; four split the same coefficients
            // across row bands. Include transparent edges and a fractional zoom window.
            let old = serial.install(render);
            let fast = parallel.install(render);
            let worst = old
                .iter()
                .zip(&fast)
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap();
            assert_eq!(old.len(), fast.len());
            assert!(
                worst <= 1,
                "scale={scale}, alpha={alpha}, max error={worst}"
            );
        }
    }

    #[test]
    fn parallel_crop_resize_matches_serial_without_zoom() {
        compare_serial_and_parallel_resize(1.0);
    }

    #[test]
    fn parallel_crop_resize_matches_serial_with_zoom() {
        compare_serial_and_parallel_resize(1.13);
    }

    #[test]
    fn playing_through_stills_keeps_only_the_current_decode() {
        let dir = tempfile::tempdir().unwrap();
        let still = image::RgbaImage::from_pixel(2, 2, image::Rgba([60, 70, 80, 255]));
        let mut pool = DecoderPool::new(true);
        let mut out = Vec::new();
        for i in 0..300 {
            let path = dir.path().join(format!("{i}.png"));
            still.save(&path).unwrap();
            let req = FrameReq {
                id: i.to_string(),
                path,
                image: true,
                src_w: 2,
                src_h: 2,
                crop: None,
                src_t: 0.0,
                src_out: 1.0,
                speed: 1.0,
                fps: 30.0,
                fit: Fit::Cover,
                focus: Point::CENTER,
                dec_w: 2,
                dec_h: 2,
                pad: [0; 3],
                stretch: false,
                optional: false,
            };
            pool.fill(&req, 1.0, Point::CENTER, 2, 2, &mut out).unwrap();
            pool.end_frame();
            assert_eq!(pool.slots.len(), 1, "decoded still {i}");
        }
        pool.end_frame();
        assert!(pool.slots.is_empty());
    }

    #[test]
    fn canvas_rect_follows_the_crop_and_the_punch_in() {
        // A 16:9 source in a 9:16 canvas keeps the full height and 608 of 1920 px of width.
        let mut clip = Clip::new("a", 0.0);
        clip.focus = Some(Point::new(0.5, 0.45));
        let (src, canvas) = ((1920, 1080), (1080, 1920));
        let face = Rect {
            x: 0.45,
            y: 0.3,
            w: 0.1,
            h: 0.2,
        };
        let plain = canvas_rect(&clip, src, canvas, 1.0, 4.0, face);
        assert!((plain.y - 0.3).abs() < 1e-3 && (plain.h - 0.2).abs() < 1e-3);
        assert!((plain.w - 0.1 * 1920.0 / 608.0).abs() < 2e-3);
        assert!((plain.x + plain.w / 2.0 - 0.5).abs() < 2e-3);

        // A 1.15x punch-in aimed at y 0.45 maps source y to 1.15 * y - 0.0175 and grows the box.
        clip.zooms.push(crate::project::Zoom {
            at: 0.0,
            duration: 4.0,
            scale: 1.15,
            focus: None,
            ease: 0.0,
        });
        let zoomed = canvas_rect(&clip, src, canvas, 1.0, 4.0, face);
        assert!(
            (zoomed.y - (1.15 * 0.3 - 0.0175)).abs() < 2e-3,
            "{zoomed:?}"
        );
        assert!((zoomed.h - 0.2 * 1.15).abs() < 2e-3, "{zoomed:?}");
        // Outside the zoom the picture is back at 1x.
        clip.zooms[0].at = 3.0;
        let before = canvas_rect(&clip, src, canvas, 1.0, 4.0, face);
        assert!((before.y - 0.3).abs() < 1e-3);
        // Filmed on its side and turned upright, all of the picture is there, and what was near
        // the top is at the right.
        let mut clip = Clip::new("a", 0.0);
        clip.turn = 1;
        let near = |a: Rect, b: [f32; 4]| {
            let a = [a.x, a.y, a.w, a.h];
            let off = a
                .iter()
                .zip(b)
                .map(|(a, b)| (a - b).abs())
                .fold(0.0, f32::max);
            assert!(off < 2e-3, "{a:?} is not {b:?}");
        };
        near(
            canvas_rect(&clip, src, canvas, 1.0, 4.0, face),
            [0.5, 0.45, 0.2, 0.1],
        );
        clip.flip_x = true;
        near(
            canvas_rect(&clip, src, canvas, 1.0, 4.0, face),
            [0.3, 0.45, 0.2, 0.1],
        );
        (clip.turn, clip.flip_x) = (3, false);
        near(
            canvas_rect(&clip, src, canvas, 1.0, 4.0, face),
            [0.3, 0.45, 0.2, 0.1],
        );
    }

    /// Makes `out` with ffmpeg from `args`, split at spaces.
    fn make(out: &Path, args: &str) {
        let mut cmd = media::ffmpeg_command().unwrap();
        media::run(cmd.arg("-y").args(args.split_whitespace()).arg(out)).unwrap();
    }

    /// `path`'s 64x36 picture at source time `t`, at that size.
    fn whole(path: &Path, t: f64) -> FrameReq {
        FrameReq {
            id: "clip".into(),
            path: path.to_path_buf(),
            image: false,
            src_w: 64,
            src_h: 36,
            crop: None,
            src_t: t,
            src_out: t + 1.0,
            speed: 1.0,
            fps: 10.0,
            fit: Fit::Cover,
            focus: Point::CENTER,
            dec_w: 64,
            dec_h: 36,
            pad: [0; 3],
            stretch: false,
            optional: false,
        }
    }

    /// The centre pixel of `path`'s 64x36 picture at source time `t`, decoded by `pool`.
    fn centre(pool: &mut DecoderPool, path: &Path, t: f64) -> Result<[u8; 4]> {
        let req = whole(path, t);
        let mut out = Vec::new();
        pool.fill(&req, 1.0, Point::CENTER, 64, 36, &mut out)?;
        let i = (18 * 64 + 32) * 4;
        Ok([out[i], out[i + 1], out[i + 2], out[i + 3]])
    }

    /// Left to choose, ffmpeg decodes the larger, default-flagged blue picture, and the crop
    /// sized for the probed 64x36 red one turns it into a zoom on the wrong picture.
    #[test]
    fn the_decoder_reads_the_picture_the_asset_was_probed_as() {
        if media::ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let two = dir.path().join("two.mp4");
        make(
            &two,
            "-f lavfi -i color=c=red:s=64x36:r=10:d=1 \
             -f lavfi -i color=c=blue:s=128x72:r=10:d=1 -map 0:v -map 1:v \
             -disposition:v:0 0 -disposition:v:1 default -pix_fmt yuv420p",
        );
        assert_eq!(media::probe(&two).unwrap().width, 64);
        let px = centre(&mut DecoderPool::new(true), &two, 0.5).unwrap();
        assert!(px[0] > 200 && px[2] < 60, "{px:?} is not red");
    }

    /// A draft shows the keyframe before the time, and the exact frame is decoded afterwards
    /// instead of being taken for it.
    #[test]
    fn a_draft_starts_at_the_keyframe_and_never_stands_in_for_the_exact_frame() {
        if media::ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let video = dir.path().join("one-keyframe.mp4");
        make(
            &video,
            "-f lavfi -i color=c=red:s=64x36:r=10:d=2 -f lavfi -i color=c=lime:s=64x36:r=10:d=2 \
             -filter_complex [0:v][1:v]concat=n=2:v=1[v] -map [v] -pix_fmt yuv420p \
             -c:v libx264 -g 100 -sc_threshold 0",
        );
        let mut pool = DecoderPool::new(false);
        pool.draft = true;
        let px = centre(&mut pool, &video, 3.0).unwrap();
        assert!(px[0] > 200 && px[1] < 60, "{px:?} is not the keyframe");
        pool.draft = false;
        let px = centre(&mut pool, &video, 3.0).unwrap();
        assert!(px[1] > 200 && px[0] < 60, "{px:?} is not the exact frame");
    }

    /// A skin tone as HLG and PQ cameras code it comes out as the SDR colour it is, the same in
    /// a thumbnail, and the bars beside the picture keep the background's own colour.
    #[test]
    fn hdr_video_is_drawn_in_sdr_colours() {
        if media::ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        for (transfer, skin) in [("arib-std-b67", "0xAD9A7E"), ("smpte2084", "0x887E72")] {
            let video = dir.path().join(format!("{transfer}.mkv"));
            make(
                &video,
                &format!(
                    "-f lavfi -i color=c={skin}:s=64x36:r=10:d=0.5,format=gbrp -vf \
                     scale=out_color_matrix=bt2020:out_range=tv,format=yuv444p10le,setparams=color_primaries=bt2020:color_trc={transfer}:colorspace=bt2020nc \
                     -c:v ffv1"
                ),
            );
            let req = FrameReq {
                fit: Fit::Contain,
                dec_h: 64,
                pad: [200, 40, 90],
                ..whole(&video, 0.2)
            };
            let mut out = Vec::new();
            let mut pool = DecoderPool::new(true);
            let clear = pool.fill(&req, 1.0, Point::CENTER, 64, 64, &mut out);
            assert!(!clear.unwrap(), "the bars let the track below through");
            assert_eq!(out[..4], [200, 40, 90, 255]);
            let thumb = media::frame_rgba(&video, 0.2, 64).unwrap();
            let at = (32 * 64 + 32) * 4;
            for px in [&out[at..at + 4], &thumb.get_pixel(32, 18).0] {
                let off = [224u8, 172, 136, 255]
                    .iter()
                    .zip(px)
                    .map(|(want, got)| want.abs_diff(*got));
                assert!(off.max() <= Some(6), "{transfer}: {px:?}");
            }
        }
    }

    /// A screen recorder stores no frame while nothing moves, and a picture can begin after the
    /// sound. A cut in either stretch shows what is on screen there and changes when it does.
    #[test]
    fn a_cut_where_no_frame_is_stored_keeps_the_pictures_time() {
        if media::ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        // Red until 4 s with nothing stored after 1 s, then green for a second.
        let still = dir.path().join("still.mp4");
        make(
            &still,
            "-f lavfi -i color=c=red:s=64x36:r=10:d=4 -f lavfi -i color=c=lime:s=64x36:r=10:d=1 \
             -filter_complex [0:v][1:v]concat=n=2:v=1,select=not(between(t\\,1.05\\,3.95))[v] \
             -map [v] -fps_mode vfr -pix_fmt yuv420p",
        );
        // The same half a second late under a sound: red until 4.5 s.
        let late = dir.path().join("late.mkv");
        let args = format!(
            "-itsoffset 0.5 -i {} -f lavfi -i sine=d=6 -map 0:v -map 1:a -c:v copy",
            still.display()
        );
        make(&late, &args);
        for (video, start, change, speed) in [
            (&still, 2.0, 4.0, 1.0),
            (&still, 2.0, 4.0, 2.0),
            (&still, 3.23, 4.0, 0.5),
            (&late, 0.0, 4.5, 1.0),
        ] {
            let mut pool = DecoderPool::new(true);
            let mut out = Vec::new();
            for k in 0..((change - start + 0.8) * 10.0 / speed) as u32 {
                let t = start + f64::from(k) * speed / 10.0;
                let req = FrameReq {
                    src_t: t,
                    src_out: change + 1.0,
                    speed,
                    ..whole(video, start)
                };
                pool.fill(&req, 1.0, Point::CENTER, 64, 36, &mut out)
                    .unwrap();
                // Frames are timed to the nearest one shown, so within half a frame either will do.
                if (t - change).abs() > speed / 20.0 + 1e-6 {
                    let green = out[1] > 200 && out[0] < 60;
                    assert_eq!(
                        green,
                        t > change,
                        "{speed}x from {start}: {:?} at {t}",
                        &out[..3]
                    );
                }
            }
        }
        let thumb = media::frame_rgba(&still, 3.0, 64).unwrap();
        assert!(thumb.get_pixel(32, 18)[0] > 200, "the thumbnail is early");
        // A picture has no time: whatever is asked for gives the same one, in every format.
        for name in ["photo.jpg", "photo.png"] {
            let photo = dir.path().join(name);
            let red = image::Rgb([230, 20, 20]);
            image::RgbImage::from_pixel(64, 36, red)
                .save(&photo)
                .unwrap();
            for t in [0.0, 2.0] {
                let px = *media::frame_rgba(&photo, t, 64).unwrap().get_pixel(32, 18);
                assert!(px[0] > 200 && px[2] < 60, "{name} at {t}: {px:?}");
            }
        }
    }

    /// A cut between two source frames ends on the frame before its out point, not on the first
    /// one of what was cut off.
    #[test]
    fn a_clip_never_shows_the_frame_after_its_end() {
        if media::ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let video = dir.path().join("cut.mp4");
        make(
            &video,
            "-f lavfi -i color=c=red:s=64x36:r=10:d=1 -f lavfi -i color=c=lime:s=64x36:r=10:d=1 \
             -filter_complex [0:v][1:v]concat=n=2:v=1[v] -map [v] -pix_fmt yuv420p",
        );
        for src_t in [0.0, 0.17, 0.44, 0.78] {
            let mut pool = DecoderPool::new(true);
            let mut out = Vec::new();
            for k in 0..((1.0 - src_t) * 10.0_f64).ceil() as u32 {
                let req = FrameReq {
                    src_t: src_t + f64::from(k) / 10.0,
                    src_out: 1.0,
                    ..whole(&video, src_t)
                };
                pool.fill(&req, 1.0, Point::CENTER, 64, 36, &mut out)
                    .unwrap();
                assert!(
                    out[0] > 200 && out[1] < 60,
                    "from {src_t}, frame {k}: {:?}",
                    &out[..3]
                );
            }
        }
    }

    /// Past its last frame (the sound runs 2 s longer) a video holds that frame, in a fresh
    /// decode and after jumps back and forth; a file without a picture is an error naming it.
    #[test]
    fn past_its_last_frame_a_video_holds_it() {
        if media::ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let longer = dir.path().join("longer.mp4");
        make(
            &longer,
            "-f lavfi -i color=c=red:s=64x36:r=10:d=0.5 \
             -f lavfi -i color=c=lime:s=64x36:r=10:d=0.5 -f lavfi -i sine=d=3 \
             -filter_complex [0:v][1:v]concat=n=2:v=1[v] -map [v] -map 2:a \
             -pix_fmt yuv420p -c:a aac",
        );
        let mut pool = DecoderPool::new(false);
        for t in [2.0, 2.1, 0.2, 2.5] {
            let px = centre(&mut pool, &longer, t).unwrap();
            assert_eq!(px[1] > 200 && px[0] < 60, t > 1.0, "{px:?} at {t} s");
        }
        // Past the end, a draft still shows the same last frame.
        pool.draft = true;
        let px = centre(&mut pool, &longer, 2.8).unwrap();
        assert!(px[1] > 200 && px[0] < 60, "{px:?}");
        pool.draft = false;
        let sound = dir.path().join("sound.wav");
        make(&sound, "-f lavfi -i sine=d=1");
        let err = centre(&mut pool, &sound, 0.0).unwrap_err();
        assert!(format!("{err:#}").contains("sound.wav"), "{err:#}");
    }
}
