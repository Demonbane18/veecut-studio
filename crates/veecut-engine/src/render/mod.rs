//! Rust compositor: decodes clips through ffmpeg, applies fit, zooms, per-clip grades, masks,
//! transitions and the color look, draws graphics, mixes audio and encodes through ffmpeg.

mod audio;
mod backdrop;
mod compose;
mod decode;
mod effects;
pub(crate) mod fx;
mod gallery;
mod grade;
mod grade_key;
pub(crate) mod grade_lut;
pub(crate) mod hdr;
pub(crate) mod layer;
pub mod math;
mod skin;
mod transitions;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{LazyLock, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use tempfile::{PathPersistError, TempPath};

use crate::fsutil::{self, untouched};
use crate::graphics::Graphics;
use crate::media::{self, ffmpeg};
use crate::project::{Canvas, Filter, Project};

pub(crate) use compose::frame_px;
use compose::{Grade, Scratch};
use decode::DecoderPool;
pub use decode::canvas_rect;
pub(crate) use decode::{source_crop, source_window};
pub(crate) use gallery::person;
pub use gallery::{Gallery, Sample};

pub use audio::{PreviewMix, mix_audio, preview_mix};
pub(crate) use audio::{ducked_by, overlaps};

/// Encode speed. Draft is a fast preview file; Final is the delivered file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quality {
    Draft,
    Final,
}

/// Size, range and quality for [`export`].
#[derive(Clone, Debug)]
pub struct RenderOptions {
    pub width: u32,
    pub height: u32,
    pub range: Option<(f64, f64)>,
    pub quality: Quality,
    pub audio: bool,
    /// Allow replacing an existing destination after a successful encode. Automatic
    /// draft names and Studio exports opt out, including when another writer wins a race.
    pub replace_existing: bool,
}

impl RenderOptions {
    pub fn for_canvas(canvas: &Canvas, quality: Quality) -> Self {
        RenderOptions {
            width: canvas.width,
            height: canvas.height,
            range: None,
            quality,
            audio: true,
            replace_existing: true,
        }
    }
}

/// Passed to the export progress callback while rendering and once more at `publish`,
/// just before the finished file takes its destination name. Return false to cancel.
#[derive(Clone, Copy, Debug)]
pub struct Progress {
    pub stage: &'static str,
    pub done: f64,
    pub total: f64,
}

/// What [`export`] wrote.
#[derive(Clone, Debug)]
pub struct ExportReport {
    pub path: PathBuf,
    pub duration: f64,
    pub width: u32,
    pub height: u32,
    pub frames: u64,
    pub seconds_taken: f64,
    /// The finished file's loudness, measured on its audio alone (None without audio or when
    /// the measurement failed). Pass it to [`crate::qa::check_with`] to skip measuring again.
    pub loudness: Option<crate::qa::Loudness>,
}

/// Renders the project to an MP4 (H.264 + AAC). Refuses an `out` that is one of the project's
/// own asset files. Encodes in a hidden folder beside `out` and publishes the file only after
/// success, so a failed or cancelled export (return false from `progress`) removes just that
/// folder and leaves any earlier `out` untouched. With `VEECUT_TIMINGS=1` in the environment
/// it prints each stage's time to stderr (audio, video with its decode, compose and encoder
/// write totals, post).
pub fn export(
    project: &Project,
    project_dir: &Path,
    out: &Path,
    opts: &RenderOptions,
    progress: &mut dyn FnMut(&Progress) -> bool,
) -> Result<ExportReport> {
    export_shown(project, project_dir, out, opts, progress, &mut |_| {})
}

/// [`export`] that also gives `show` the frame it is on, twice a second.
pub fn export_shown(
    project: &Project,
    project_dir: &Path,
    out: &Path,
    opts: &RenderOptions,
    progress: &mut dyn FnMut(&Progress) -> bool,
    show: &mut dyn FnMut(&tiny_skia::Pixmap),
) -> Result<ExportReport> {
    let started = Instant::now();
    refuse_asset_overwrite(project, project_dir, out)?;
    let (start, frames, duration) = span(project, opts.range)?;
    let fps = project.canvas.fps;
    let width = math::round_even(opts.width);
    let height = math::round_even(opts.height);

    // The sound mixes on its own thread while the frames render, then joins the finished video
    // without re-encoding it, so its loudness passes no longer wait in front of the frames.
    let mut sound = opts
        .audio
        .then(|| Sound::mix(project, project_dir, start, duration));

    let unfinished = Unfinished::beside(out)?;
    let tmp = unfinished.file("video", out)?;
    // With sound, the frames are encoded to a file of their own first.
    let silent = sound.as_ref().map(|_| unfinished.file("silent", out));
    let silent = silent.transpose()?;
    let frames_out: &Path = silent.as_deref().unwrap_or(&tmp);
    let mut enc = spawn_encoder(
        frames_out,
        width,
        height,
        fps,
        opts.quality,
        silent.is_none(),
    )?;
    let mut stream = FrameStream::new(project, project_dir, start, width, height)?;
    let mut last_tick = Instant::now();
    let (mut composing, mut waiting) = (Duration::ZERO, Duration::ZERO);
    for i in 0..frames {
        let frame_start = Instant::now();
        let Some(item) = stream.next() else {
            enc.fail(frames_out)?;
            bail!("renderer ended at frame {i} of {frames}");
        };
        let (_t, pixmap) = match item {
            Ok(v) => v,
            Err(e) => {
                enc.fail(frames_out)?;
                return Err(e);
            }
        };
        let composed = Instant::now();
        composing += composed - frame_start;
        let tick = last_tick.elapsed() >= Duration::from_millis(500) || i + 1 == frames;
        if tick {
            show(&pixmap);
        }
        if let Err(e) = enc.write_frame(pixmap) {
            let detail = enc.fail(frames_out).unwrap_or_default();
            bail!("encoder stopped near frame {i}: {e}{detail}");
        }
        waiting += composed.elapsed();
        if tick {
            last_tick = Instant::now();
            // A sound mix that failed stops the export now, not after the last frame.
            if let Some(Err(e)) = sound.as_mut().map(Sound::poll) {
                enc.fail(frames_out)?;
                return Err(e);
            }
            if !progress(&Progress {
                stage: "video",
                done: (i + 1) as f64,
                total: frames as f64,
            }) {
                enc.fail(frames_out)?;
                bail!("export cancelled");
            }
        }
    }
    enc.finish()
        .with_context(|| format!("encoding {}", out.display()))?;
    let video_done = Instant::now();
    let (wav, audio_time) = match sound {
        Some(sound) => {
            let (wav, took) = sound.wait(progress)?;
            audio::add_sound(frames_out, wav.path(), &tmp)?;
            (Some(wav), took)
        }
        None => (None, Duration::ZERO),
    };
    let loudness = match &wav {
        Some(wav) => audio::fit_true_peak(&tmp, project.audio.true_peak_db, |limit, lift| {
            audio::remux_limited(&tmp, wav.path(), limit, lift)
        })
        .context("bringing the exported audio under its true-peak ceiling")?,
        None => None,
    };
    // Cancel can arrive while the encoder flushes, the sound is joined or AAC peaks are checked.
    if !progress(&Progress {
        stage: "publish",
        done: 1.0,
        total: 1.0,
    }) {
        bail!("export cancelled");
    }
    publish(tmp, out, opts.replace_existing)?;
    if std::env::var_os("VEECUT_TIMINGS").is_some_and(|v| v == "1") {
        let decode = stream.pool.decode_time;
        eprintln!(
            "timings audio: {:.2} s, alongside the video",
            audio_time.as_secs_f64()
        );
        eprintln!(
            "timings video: {:.2} s, {frames} frames; waiting for decoders {:.2} s, compose {:.2} s, waiting for the encoder {:.2} s",
            (video_done - started).as_secs_f64(),
            decode.as_secs_f64(),
            composing.saturating_sub(decode).as_secs_f64(),
            waiting.as_secs_f64()
        );
        eprintln!("timings post: {:.2} s", video_done.elapsed().as_secs_f64());
    }
    Ok(ExportReport {
        path: out.to_path_buf(),
        duration,
        width,
        height,
        frames,
        seconds_taken: started.elapsed().as_secs_f64(),
        loudness,
    })
}

/// The files [`export_sound`] writes, by their extension.
pub const SOUND_FILES: [&str; 3] = ["mp3", "m4a", "wav"];

/// Writes the project's sound alone: the very mix a video of the same `range` gets, at the same
/// loudness, as `.mp3` or `.m4a` (192 kbit/s) or as `.wav`. Refuses, replaces and publishes files
/// like [`export`]. The report has no picture size and no frames.
pub fn export_sound(
    project: &Project,
    project_dir: &Path,
    out: &Path,
    range: Option<(f64, f64)>,
    replace_existing: bool,
    progress: &mut dyn FnMut(&Progress) -> bool,
) -> Result<ExportReport> {
    let started = Instant::now();
    let extension = out.extension().and_then(|e| e.to_str()).unwrap_or("");
    let extension = extension.to_ascii_lowercase();
    if !SOUND_FILES.contains(&extension.as_str()) {
        bail!(
            "cannot save sound as {}; choose a file name ending in .mp3, .m4a or .wav",
            out.display()
        );
    }
    refuse_asset_overwrite(project, project_dir, out)?;
    let (start, _, duration) = span(project, range)?;
    let unfinished = Unfinished::beside(out)?;
    let tmp = unfinished.file("sound", out)?;
    let (wav, _) = Sound::mix(project, project_dir, start, duration).wait(progress)?;
    let ceiling = project.audio.true_peak_db;
    let loudness = audio::write_sound(wav.path(), &tmp, &extension, ceiling)?;
    if !progress(&Progress {
        stage: "publish",
        done: 1.0,
        total: 1.0,
    }) {
        bail!("export cancelled");
    }
    publish(tmp, out, replace_existing)?;
    Ok(ExportReport {
        path: out.to_path_buf(),
        duration,
        width: 0,
        height: 0,
        frames: 0,
        seconds_taken: started.elapsed().as_secs_f64(),
        loudness,
    })
}

/// Where a render of `range` starts, how many frames it has and how long those are.
fn span(project: &Project, range: Option<(f64, f64)>) -> Result<(f64, u64, f64)> {
    let (start, end) = timeline_range(project, range)?;
    let fps = project.canvas.fps;
    if !(1.0..=120.0).contains(&fps) {
        bail!("canvas fps {fps} must be between 1 and 120");
    }
    let frames = ((end - start) * fps).round().max(1.0) as u64;
    Ok((start, frames, frames as f64 / fps))
}

/// One fully composited frame at timeline time `t`. The last decoder is kept so a nearby
/// scrub does not start ffmpeg again.
pub fn render_frame(
    project: &Project,
    project_dir: &Path,
    t: f64,
    width: u32,
    height: u32,
) -> Result<tiny_skia::Pixmap> {
    scrub_frame(project, project_dir, t, width, height, false, false).map(|(frame, _)| frame)
}

/// Colours an RGBA picture `width` pixels wide as `filter` colours the video, for small previews
/// of the filters. `cube` is the `.cube` file of a LUT filter. Alpha is left alone.
pub fn filter_rgba(
    rgba: &mut [u8],
    width: u32,
    filter: &Filter,
    cube: Option<&Path>,
) -> Result<()> {
    let width = width as usize;
    if width == 0 || !rgba.len().is_multiple_of(width * 4) {
        bail!(
            "a picture {width} pixels wide cannot be {} bytes",
            rgba.len()
        );
    }
    if let Some(lut) = grade_lut::Luts::default().get(None, Some(filter), cube)? {
        lut.apply(rgba, width, (0..width, 0..rgba.len() / (width * 4)));
    }
    Ok(())
}

/// Where each item is on a frame, in canvas fractions, back to front.
pub type ItemBoxes = Vec<(String, crate::project::Rect)>;

/// [`render_frame`] and where each item is on it.
pub fn render_review_frame(
    project: &Project,
    project_dir: &Path,
    t: f64,
    width: u32,
    height: u32,
) -> Result<(tiny_skia::Pixmap, ItemBoxes)> {
    scrub_frame(project, project_dir, t, width, height, false, true)
}

/// Like [`render_review_frame`], but each clip shows a frame from the keyframe before its time
/// on, not the exact one. On 4K phone footage that is about seven times faster: for a picture
/// while the playhead is being dragged, before the exact frame where it stops.
pub fn render_draft_frame(
    project: &Project,
    project_dir: &Path,
    t: f64,
    width: u32,
    height: u32,
) -> Result<(tiny_skia::Pixmap, ItemBoxes)> {
    scrub_frame(project, project_dir, t, width, height, true, true)
}

fn scrub_frame(
    project: &Project,
    project_dir: &Path,
    t: f64,
    width: u32,
    height: u32,
    draft: bool,
    boxes: bool,
) -> Result<(tiny_skia::Pixmap, ItemBoxes)> {
    let mut guard = scrub().lock().unwrap_or_else(|e| e.into_inner());
    let grade = Grade::new(&project.look);
    let ScrubState { pool, scratch, gfx } = &mut *guard;
    gfx.load_project_fonts(project, project_dir);
    gfx.targets = boxes.then(Vec::new);
    pool.draft = draft;
    let frame = compose::render_at(
        project,
        project_dir,
        t,
        width,
        height,
        pool,
        scratch,
        gfx,
        &grade,
    );
    pool.draft = false;
    let boxes = gfx.targets.take().unwrap_or_default();
    Ok((frame?, boxes))
}

struct ScrubState {
    pool: DecoderPool,
    scratch: Scratch,
    gfx: Graphics,
}

fn scrub() -> &'static Mutex<ScrubState> {
    static SCRUB: LazyLock<Mutex<ScrubState>> = LazyLock::new(|| {
        Mutex::new(ScrubState {
            pool: DecoderPool::new(false),
            scratch: Scratch::new(),
            gfx: Graphics::new(),
        })
    });
    &SCRUB
}

/// Composited frames from `from` onward at the canvas frame rate, for playback.
/// Decoders stay open between frames.
pub struct FrameStream {
    project: Project,
    project_dir: PathBuf,
    t: f64,
    end: f64,
    dt: f64,
    width: u32,
    height: u32,
    pool: DecoderPool,
    scratch: Scratch,
    gfx: Graphics,
    grade: Grade,
}

impl FrameStream {
    pub fn new(
        project: &Project,
        project_dir: &Path,
        from: f64,
        width: u32,
        height: u32,
    ) -> Result<Self> {
        if width < 2 || height < 2 {
            bail!("render size {width}x{height} is too small; use at least 2x2");
        }
        let fps = project.canvas.fps;
        if !(1.0..=120.0).contains(&fps) {
            bail!("canvas fps {fps} must be between 1 and 120");
        }
        let mut gfx = Graphics::new();
        gfx.load_project_fonts(project, project_dir);
        Ok(FrameStream {
            project: project.clone(),
            project_dir: project_dir.to_path_buf(),
            t: from.max(0.0),
            end: project.duration().max(0.0),
            dt: 1.0 / fps,
            width,
            height,
            pool: DecoderPool::new(true),
            scratch: Scratch::new(),
            gfx,
            grade: Grade::new(&project.look),
        })
    }
}

impl Iterator for FrameStream {
    type Item = Result<(f64, tiny_skia::Pixmap)>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.t >= self.end - 1e-9 {
            return None;
        }
        let t = self.t;
        let frame = compose::render_at(
            &self.project,
            &self.project_dir,
            t,
            self.width,
            self.height,
            &mut self.pool,
            &mut self.scratch,
            &mut self.gfx,
            &self.grade,
        );
        self.t += self.dt;
        Some(frame.map(|pixmap| (t, pixmap)))
    }
}

fn timeline_range(project: &Project, range: Option<(f64, f64)>) -> Result<(f64, f64)> {
    let dur = project.duration();
    if dur <= 1e-6 {
        bail!("the project has nothing to render");
    }
    let (a, b) = range.unwrap_or((0.0, dur));
    if !a.is_finite() || !b.is_finite() || b <= a {
        bail!("render range {a:.3}..{b:.3} is empty or not a number");
    }
    if a < -1e-3 || b > dur + 1e-2 {
        bail!("render range {a:.3}..{b:.3} is outside the project (0..{dur:.3}s)");
    }
    Ok((a.max(0.0), b.min(dur)))
}

/// Errors when `out` is, by path or by file identity (hard link, symlink), one of the
/// project's asset files.
fn refuse_asset_overwrite(project: &Project, project_dir: &Path, out: &Path) -> Result<()> {
    let Ok(out_canon) = out.canonicalize() else {
        return Ok(()); // does not exist yet, so it cannot be an existing asset
    };
    let out_id = file_id(&out_canon);
    for asset in &project.assets {
        let path = project.asset_path(project_dir, asset);
        let Ok(canon) = path.canonicalize() else {
            continue;
        };
        let same_inode = out_id.is_some() && out_id == file_id(&canon);
        if canon == out_canon || same_inode {
            bail!(
                "refusing to render over {}: it is the project's asset {:?}. Choose another output path.",
                out.display(),
                asset.id
            );
        }
    }
    Ok(())
}

/// What every name of one file (hard links included) shares: device and inode, or on Windows
/// the volume serial number and file index.
fn file_id(path: &Path) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(path).ok().map(|m| (m.dev(), m.ino()))
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
        };
        let file = std::fs::File::open(path).ok()?;
        // SAFETY: the handle belongs to `file`, which outlives the call; `info` is plain data.
        unsafe {
            let mut info: BY_HANDLE_FILE_INFORMATION = std::mem::zeroed();
            (GetFileInformationByHandle(file.as_raw_handle(), &mut info) != 0).then(|| {
                let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
                (u64::from(info.dwVolumeSerialNumber), index)
            })
        }
    }
}

const UNFINISHED: &str = ".veecut-export-";
/// In such a folder: the export is finished, and its file could not get a name outside. Nothing
/// removes the folder then, because the person was told that the file is there.
const KEPT: &str = "kept";

/// The hidden folder an export works in, removed on drop. It is beside `out`, so the finished
/// file only has to be renamed, and locked, so other exports see that this one still runs.
struct Unfinished {
    // Before `dir`: Windows keeps a folder while a file in it is open.
    _lock: Option<std::fs::File>,
    dir: tempfile::TempDir,
}

impl Drop for Unfinished {
    fn drop(&mut self) {
        if self.dir.path().join(KEPT).exists() {
            self.dir.disable_cleanup(true);
        }
    }
}

impl Unfinished {
    fn beside(out: &Path) -> Result<Self> {
        let parent = match out.parent() {
            Some(p) if !p.as_os_str().is_empty() => p,
            _ => Path::new("."),
        };
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
        sweep(parent);
        loop {
            let dir = tempfile::Builder::new()
                .prefix(UNFINISHED)
                .tempdir_in(parent)
                .with_context(|| format!("creating a temp folder beside {}", out.display()))?;
            let path = dir.path().join("lock");
            let lock = fsutil::lock(&path)?;
            // Another export can take a folder for a killed one's between these two lines.
            if path.exists() {
                return Ok(Self { _lock: lock, dir });
            }
        }
    }

    /// Where to write a file with `out`'s extension; it goes on drop unless [`publish`]ed.
    fn file(&self, name: &str, out: &Path) -> Result<TempPath> {
        let extension = out.extension().unwrap_or("mp4".as_ref());
        let path = self.dir.path().join(name).with_extension(extension);
        TempPath::try_from_path(&path).with_context(|| format!("naming {}", path.display()))
    }
}

/// Removes what killed exports left in `dir`; a running one holds its lock. Where there is no
/// lock to ask (files 0.2.0 left, drives without locks), only what nobody wrote to for a day
/// goes.
fn sweep(dir: &Path) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if !entry.file_name().to_string_lossy().starts_with(UNFINISHED) {
            continue;
        }
        let path = entry.path();
        if path.join(KEPT).exists() {
            continue;
        }
        let lock = std::fs::OpenOptions::new()
            .write(true)
            .open(path.join("lock"));
        let mut files = std::fs::read_dir(&path).into_iter().flatten().flatten();
        let killed = match lock.as_ref().map(std::fs::File::try_lock) {
            Ok(Ok(())) => true,
            Ok(Err(std::fs::TryLockError::WouldBlock)) => false,
            _ => untouched(&path) && files.all(|file| untouched(&file.path())),
        };
        if killed {
            let _ = std::fs::remove_dir_all(&path).or_else(|_| std::fs::remove_file(&path));
        }
    }
}

/// The publication itself, not just the path check before encoding, must respect
/// the overwrite policy. Two callers may have picked the same free draft name.
/// An export can take an hour, so one that cannot get its name, as on Windows while a player has
/// the earlier one open, is kept beside it, and the error says where.
fn publish(tmp: TempPath, out: &Path, replace_existing: bool) -> Result<()> {
    // Windows flushes only through a handle with write access, which a program that has just opened
    // the new file can refuse. The export is finished all the same, so it still gets its name.
    let flush = || {
        let file = std::fs::OpenOptions::new().write(true).open(&tmp)?;
        file.sync_all()
    };
    match fsutil::once_free(flush) {
        Err(error) if fsutil::held(&error) => {}
        flushed => flushed.with_context(|| format!("flushing {}", tmp.display()))?,
    }
    if replace_existing && let Ok(metadata) = std::fs::metadata(out) {
        std::fs::set_permissions(&tmp, metadata.permissions())?;
    } else {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o644))?;
        }
    }
    let saved = if replace_existing {
        fsutil::replace_with(tmp, out)
    } else {
        new_file(tmp, out)
    };
    let Err(PathPersistError { error, path: tmp }) = saved else {
        return Ok(());
    };
    if !replace_existing && error.kind() == std::io::ErrorKind::AlreadyExists {
        bail!(
            "{} already exists. The earlier file is unchanged. Choose a new name or render again.",
            out.display()
        );
    }
    let stem = out.file_stem().unwrap_or_default().to_string_lossy();
    let extension = out.extension().unwrap_or_default().to_string_lossy();
    let beside = (2..)
        .map(|n| out.with_file_name(format!("{stem}-{n}.{extension}")))
        .find(|path| !path.exists())
        .expect("one of the numbers is free");
    match new_file(tmp, &beside) {
        Ok(()) => bail!(
            "writing {}: {error}. The export is finished and saved as {}",
            out.display(),
            beside.display()
        ),
        Err(mut refused) => {
            let _ = std::fs::write(refused.path.with_file_name(KEPT), "");
            refused.path.disable_cleanup(true);
            bail!(
                "writing {}: {error}. The export is finished and kept as {}",
                out.display(),
                refused.path.display()
            )
        }
    }
}

/// Gives `tmp` the name `out` unless something has it.
fn new_file(tmp: TempPath, out: &Path) -> Result<(), PathPersistError> {
    fsutil::put_in_place(tmp, |tmp| tmp.persist_noclobber(out)).or_else(|refused| {
        if fsutil::held(&refused.error) {
            return Err(refused);
        }
        claim(refused, out)
    })
}

/// Takes the name `out` where the file system cannot rename without replacing: macOS refuses
/// that on exFAT and FAT drives. Only one writer can create the empty file that holds the name,
/// and only that file is then replaced, so an earlier one is never overwritten.
fn claim(refused: PathPersistError, out: &Path) -> Result<(), PathPersistError> {
    let taken = std::io::ErrorKind::AlreadyExists;
    if refused.error.kind() == taken {
        return Err(refused);
    }
    let tmp = refused.path;
    if let Err(error) = std::fs::File::create_new(out) {
        return Err(PathPersistError { error, path: tmp });
    }
    let empty = || std::fs::metadata(out).is_ok_and(|m| m.len() == 0);
    if !empty() {
        let error = taken.into();
        return Err(PathPersistError { error, path: tmp });
    }
    tmp.persist(out).inspect_err(|_| {
        if empty() {
            let _ = std::fs::remove_file(out);
        }
    })
}

/// Frames waiting for ffmpeg while the next one is composed.
const ENCODE_AHEAD: usize = 2;

struct Encoder {
    child: Child,
    /// Frames for the writer thread, which feeds them to ffmpeg in order. Dropping it lets the
    /// writer finish the queue and close ffmpeg's input.
    frames: Option<std::sync::mpsc::SyncSender<tiny_skia::Pixmap>>,
    writer: Option<JoinHandle<std::io::Result<()>>>,
    stderr: Option<JoinHandle<String>>,
}

impl Encoder {
    /// Queues a frame; waits only while [`ENCODE_AHEAD`] frames are already queued.
    fn write_frame(&mut self, frame: tiny_skia::Pixmap) -> std::io::Result<()> {
        let sent = (self.frames.as_ref()).is_some_and(|frames| frames.send(frame).is_ok());
        if sent {
            return Ok(());
        }
        // The writer stopped: its error says why.
        Err((self.written().err())
            .unwrap_or_else(|| std::io::Error::other("encoder input is closed")))
    }

    /// Closes the queue and waits for the writer to hand ffmpeg everything in it.
    fn written(&mut self) -> std::io::Result<()> {
        self.frames.take();
        match self.writer.take().map(JoinHandle::join) {
            Some(Ok(result)) => result,
            Some(Err(_)) => Err(std::io::Error::other(
                "the encoder writer stopped unexpectedly",
            )),
            None => Ok(()),
        }
    }

    fn finish(&mut self) -> Result<()> {
        let written = self.written();
        let status = self.child.wait().context("waiting for the encoder")?;
        let detail = self.stderr_tail();
        if !status.success() {
            bail!("ffmpeg encoder failed{}", detail_suffix(&detail));
        }
        written.context("writing frames to the encoder")
    }

    fn fail(&mut self, out: &Path) -> Result<String> {
        self.frames.take();
        let _ = self.child.kill();
        // With ffmpeg gone, a write in progress fails at once.
        let _ = self.writer.take().map(JoinHandle::join);
        let _ = self.child.wait();
        let detail = self.stderr_tail();
        let _ = std::fs::remove_file(out);
        Ok(detail_suffix(&detail))
    }

    fn stderr_tail(&mut self) -> String {
        self.stderr
            .take()
            .and_then(|h| h.join().ok())
            .unwrap_or_default()
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        self.frames.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The export's sound: still mixing on its own thread, mixed (with how long it took), or
/// failed, which the caller has already been told.
enum Sound {
    Mixing(JoinHandle<Result<(tempfile::NamedTempFile, Duration)>>),
    Mixed(tempfile::NamedTempFile, Duration),
    Failed,
}

impl Sound {
    fn mix(project: &Project, project_dir: &Path, start: f64, duration: f64) -> Self {
        let (project, dir) = (project.clone(), project_dir.to_path_buf());
        Sound::Mixing(std::thread::spawn(move || {
            let began = Instant::now();
            let wav =
                tempfile::NamedTempFile::new().context("creating a temp wav for the export")?;
            let range = Some((start, start + duration));
            mix_audio(&project, &dir, wav.path(), range, true)
                .context("mixing audio for the export")?;
            Ok((wav, began.elapsed()))
        }))
    }

    /// Takes a finished mix; its error, if it failed.
    fn poll(&mut self) -> Result<()> {
        if matches!(self, Sound::Mixing(handle) if handle.is_finished()) {
            let Sound::Mixing(handle) = std::mem::replace(self, Sound::Failed) else {
                unreachable!()
            };
            let (wav, took) = handle
                .join()
                .map_err(|_| anyhow!("the audio mixer stopped unexpectedly"))??;
            *self = Sound::Mixed(wav, took);
        }
        Ok(())
    }

    /// Waits for the mix, reporting progress so Cancel still works.
    fn wait(
        mut self,
        progress: &mut dyn FnMut(&Progress) -> bool,
    ) -> Result<(tempfile::NamedTempFile, Duration)> {
        loop {
            self.poll()?;
            let mixed = matches!(self, Sound::Mixed(..));
            // The mixer thread ends on its own after a cancel; its temp files go with it.
            if !progress(&Progress {
                stage: "audio",
                done: if mixed { 1.0 } else { 0.0 },
                total: 1.0,
            }) {
                bail!("export cancelled");
            }
            if let Sound::Mixed(wav, took) = self {
                return Ok((wav, took));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// `finished` moves the index to the front for streaming; a file that still gets its sound
/// skips that, since the sound pass rewrites it anyway.
fn spawn_encoder(
    out: &Path,
    width: u32,
    height: u32,
    fps: f64,
    quality: Quality,
    finished: bool,
) -> Result<Encoder> {
    let enc = encoder_args(quality)?;
    let mut cmd = Command::new(ffmpeg()?);
    cmd.args(["-y", "-hide_banner", "-nostdin", "-loglevel", "error"]);
    cmd.args([
        "-f",
        "rawvideo",
        "-pix_fmt",
        "rgba",
        "-s",
        &format!("{width}x{height}"),
    ]);
    cmd.arg("-r").arg(fps_arg(fps));
    cmd.args(["-i", "pipe:0", "-map", "0:v:0"]);
    cmd.args(media::BT709).args(enc);
    if finished {
        cmd.args(["-movflags", "+faststart"]);
    }
    cmd.arg(out);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .with_context(|| format!("starting ffmpeg to encode {}", out.display()))?;
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| anyhow!("encoder stdin was not piped"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| anyhow!("encoder stderr was not piped"))?;
    let stderr = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let mut tmp = [0u8; 1024];
        let mut stderr = stderr;
        use std::io::Read;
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
    let (frames, queued) = std::sync::mpsc::sync_channel::<tiny_skia::Pixmap>(ENCODE_AHEAD);
    let writer = std::thread::spawn(move || {
        let mut stdin = stdin;
        for frame in queued {
            stdin.write_all(frame.data())?;
        }
        Ok(())
    });
    Ok(Encoder {
        child,
        frames: Some(frames),
        writer: Some(writer),
        stderr: Some(stderr),
    })
}

fn encoder_args(quality: Quality) -> Result<&'static [&'static str]> {
    Ok(match (encoder()?, quality) {
        ("libx264", Quality::Draft) => &["-c:v", "libx264", "-preset", "veryfast", "-crf", "23"],
        ("libx264", Quality::Final) => &["-c:v", "libx264", "-preset", "slow", "-crf", "18"],
        ("h264_videotoolbox", Quality::Draft) => &["-c:v", "h264_videotoolbox", "-b:v", "4M"],
        ("h264_videotoolbox", Quality::Final) => &["-c:v", "h264_videotoolbox", "-b:v", "12M"],
        (_, Quality::Draft) => &["-c:v", "mpeg4", "-q:v", "7"],
        (_, Quality::Final) => &["-c:v", "mpeg4", "-q:v", "3"],
    })
}

/// About how many bytes an export of ordinary footage takes with `encoder`, its sound included. x264 keeps
/// the quality and not the size: a drawn picture takes a fifth of this, a busy one twice as much. `None`
/// for an encoder nobody measured.
pub fn estimated_bytes(
    encoder: &str,
    [width, height]: [u32; 2],
    fps: f64,
    seconds: f64,
    quality: Quality,
) -> Option<u64> {
    // Bits a second. Measured on talking heads at 1080p and in 4K, 30 fps.
    let more = f64::from(width) * f64::from(height) * fps / (1920.0 * 1080.0 * 30.0);
    let picture = match (encoder, quality) {
        ("libx264", Quality::Draft) => 1.8e6 * more.powf(0.9),
        ("libx264", Quality::Final) => 4.2e6 * more.powf(0.9),
        ("h264_videotoolbox", Quality::Draft) => 4e6,
        ("h264_videotoolbox", Quality::Final) => 12e6,
        _ => return None,
    };
    const SOUND: f64 = 192e3;
    Some(((picture + SOUND) * seconds / 8.0) as u64)
}

/// The encoder exports use: the first of these three that ffmpeg has.
pub fn encoder() -> Result<&'static str> {
    let has = media::run(Command::new(ffmpeg()?).args(["-hide_banner", "-encoders"]))
        .context("asking ffmpeg which encoders it has")?;
    let has = String::from_utf8_lossy(&has);
    ["libx264", "h264_videotoolbox", "mpeg4"]
        .into_iter()
        .find(|name| has.split_whitespace().any(|word| word == *name))
        .context("ffmpeg has no libx264, h264_videotoolbox, or mpeg4 encoder")
}

fn fps_arg(fps: f64) -> String {
    if (fps - fps.round()).abs() < 1e-6 {
        format!("{}", fps.round() as i64)
    } else {
        format!("{fps:.6}")
    }
}

fn detail_suffix(detail: &str) -> String {
    if detail.is_empty() {
        String::new()
    } else {
        format!("\n{detail}")
    }
}

#[cfg(test)]
mod smoke {
    use super::*;
    use crate::media;
    use crate::project::{
        Asset, AssetKind, AssetRole, Caption, Clip, Item, ItemBody, Look, LookPreset, Rect,
        TrackKind, Transition, TransitionKind, VideoKind, Word, Zoom,
    };
    use std::path::PathBuf;

    /// Vertical 1080x1920 export: three cuts, a punch-in, a crossfade, a rounded B-roll
    /// overlay, ducked music, warm look. Checks size, duration, audio and loudness.
    /// Run with `cargo test -p veecut-engine --lib export_smoke -- --ignored --nocapture`.
    #[test]
    #[ignore = "renders a short project with ffmpeg"]
    fn export_smoke() {
        if media::ffmpeg().is_err() {
            return;
        }
        let dir = PathBuf::from("/tmp/veecut-fixtures");
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("src.mp4");
        let music = dir.join("music.wav");
        generate(&src, &music).unwrap();
        let src_info = media::probe(&src).unwrap();
        let music_info = media::probe(&music).unwrap();
        let mut project = Project::new("smoke", VideoKind::Clips, Canvas::vertical());
        project.look.preset = LookPreset::Warm;
        project.assets.push(Asset {
            id: "src".into(),
            path: src.clone(),
            kind: AssetKind::Video,
            role: AssetRole::Source,
            duration: src_info.duration,
            width: src_info.width,
            height: src_info.height,
            fps: src_info.fps,
            has_audio: src_info.has_audio,
        });
        project.assets.push(Asset {
            id: "music".into(),
            path: music,
            kind: AssetKind::Audio,
            role: AssetRole::Music,
            duration: music_info.duration,
            width: 0,
            height: 0,
            fps: 0.0,
            has_audio: true,
        });
        let clip = |id: &str, dur: f64, body: Clip| Item::new(id, 0.0, dur, ItemBody::Clip(body));
        let mut b = Clip::new("src", 1.2);
        b.transition = Some(Transition {
            kind: TransitionKind::Crossfade,
            duration: 0.2,
        });
        b.zooms.push(Zoom {
            at: 0.15,
            duration: 0.5,
            scale: 1.3,
            focus: None,
            ease: 0.08,
        });
        project.main_mut().items = vec![
            clip("a", 1.0, Clip::new("src", 0.0)),
            clip("b", 1.0, b),
            clip("c", 1.0, Clip::new("src", 2.4)),
        ];
        let mut overlay = Clip::new("src", 0.3);
        overlay.frame = Some(Rect {
            x: 0.08,
            y: 0.62,
            w: 0.84,
            h: 0.28,
        });
        overlay.radius = 0.03;
        project
            .tracks
            .iter_mut()
            .find(|t| t.id == "broll")
            .unwrap()
            .items
            .push(Item::new("overlay", 0.4, 1.2, ItemBody::Clip(overlay)));
        let mut bed = Clip::new("music", 0.0);
        bed.duck = true;
        bed.volume = 0.45;
        project
            .tracks
            .iter_mut()
            .find(|t| t.id == "music")
            .unwrap()
            .items
            .push(Item::new("bed", 0.0, 2.8, ItemBody::Clip(bed)));
        project.normalize();
        let expected = project.duration();

        let draft_path = dir.join("draft.mp4");
        let final_path = dir.join("final.mp4");
        let mut keep_going = |_: &Progress| true;
        let draft = export(
            &project,
            &dir,
            &draft_path,
            &RenderOptions {
                quality: Quality::Draft,
                ..RenderOptions::for_canvas(&project.canvas, Quality::Draft)
            },
            &mut keep_going,
        )
        .unwrap();
        let final_report = export(
            &project,
            &dir,
            &final_path,
            &RenderOptions::for_canvas(&project.canvas, Quality::Final),
            &mut keep_going,
        )
        .unwrap();
        for report in [&draft, &final_report] {
            let info = media::probe(&report.path).unwrap();
            assert_eq!(info.width, 1080, "{}", report.path.display());
            assert_eq!(info.height, 1920);
            assert!(info.has_audio, "{}", report.path.display());
            assert!(
                (info.duration - expected).abs() < 0.15,
                "duration {} vs {expected}",
                info.duration
            );
            let qa = crate::qa::check(&report.path).unwrap();
            let lufs = qa.integrated_lufs.expect("lufs");
            assert!(
                (lufs - -14.0).abs() <= 1.0,
                "{lufs} LUFS, problems: {:?}",
                qa.problems
            );
            let speed = report.duration / report.seconds_taken.max(1e-6);
            println!(
                "{}: {:.2}s video in {:.2}s = {:.2}x, {}x{}, lufs {lufs:.2}",
                report.path.display(),
                report.duration,
                report.seconds_taken,
                speed,
                report.width,
                report.height
            );
        }
        let t0 = Instant::now();
        let cold = render_frame(&project, &dir, 0.5, 540, 960).unwrap();
        let cold_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let t1 = Instant::now();
        let warm = render_frame(&project, &dir, 0.55, 540, 960).unwrap();
        let warm_ms = t1.elapsed().as_secs_f64() * 1000.0;
        assert_eq!((cold.width(), cold.height()), (540, 960));
        assert_eq!((warm.width(), warm.height()), (540, 960));
        println!("render_frame 540px cold {cold_ms:.0} ms, warm {warm_ms:.0} ms");
    }

    /// Compose cost per frame on a generated still, one feature at a time; no ffmpeg. Prints
    /// milliseconds per frame and a hash of every composed frame, so a speed change that moves
    /// a pixel shows up. `cargo test -p veecut-engine --no-default-features --release -j 4 --
    /// --ignored compose_bench --nocapture`
    #[test]
    #[ignore = "benchmark"]
    fn compose_bench() {
        use std::hash::{DefaultHasher, Hasher};
        const FRAMES: usize = 60;
        let dir = tempfile::tempdir().unwrap();
        let still = dir.path().join("still.png");
        // A gradient with noise, so curves and resizing see varied pixels.
        image::RgbaImage::from_fn(3840, 2160, |x, y| {
            let n = (x.wrapping_mul(73_856_093) ^ y.wrapping_mul(19_349_663)) % 48;
            image::Rgba([(x / 16 + n) as u8, (y / 9 + n) as u8, (n * 4) as u8, 255])
        })
        .save(&still)
        .unwrap();
        fn look(preset: LookPreset, contrast: f32, vignette: f32) -> Look {
            Look {
                preset,
                contrast,
                vignette,
                ..Look::default()
            }
        }
        type Add = fn(&mut Project);
        let features: [(&str, Add); 6] = [
            ("bare", |_| {}),
            ("vignette look", |p| {
                p.look = look(LookPreset::Warm, 0.1, 0.25);
            }),
            ("per-channel look", |p| {
                p.look = look(LookPreset::Warm, 0.1, 0.0);
            }),
            ("mixing look", |p| {
                p.look = look(LookPreset::TealOrange, 0.0, 0.0)
            }),
            ("captions", |p| {
                let track = p
                    .tracks
                    .iter_mut()
                    .find(|t| t.kind == TrackKind::Captions)
                    .unwrap();
                for page in 0..(FRAMES / 15 + 1) {
                    let words = ["Every", "word", "counts"]
                        .iter()
                        .enumerate()
                        .map(|(i, s)| Word {
                            text: (*s).into(),
                            start: i as f64 * 0.15,
                            end: (i + 1) as f64 * 0.15,
                            emphasis: i == 2,
                        })
                        .collect();
                    track.items.push(Item::new(
                        format!("cap-{page}"),
                        page as f64 * 0.5,
                        0.5,
                        ItemBody::Caption(Caption { words }),
                    ));
                }
            }),
            ("zoom", |p| {
                p.main_mut().items[0].clip_mut().unwrap().zooms.push(Zoom {
                    at: 0.5,
                    duration: 1.0,
                    scale: 1.1,
                    focus: None,
                    ease: 0.2,
                });
            }),
        ];
        for (w, h) in [(1920, 1080), (3840, 2160)] {
            for (name, add) in &features {
                let mut p = Project::new("bench", VideoKind::default(), Canvas::new(w, h));
                p.canvas.fps = 30.0;
                p.assets.push(Asset {
                    id: "still".into(),
                    path: still.clone(),
                    kind: AssetKind::Image,
                    role: AssetRole::Broll,
                    duration: 0.0,
                    width: 3840,
                    height: 2160,
                    fps: 0.0,
                    has_audio: false,
                });
                let len = (FRAMES + 2) as f64 / 30.0;
                p.main_mut().items.push(Item::new(
                    "still",
                    0.0,
                    len,
                    ItemBody::Clip(Clip::new("still", 0.0)),
                ));
                add(&mut p);
                let mut stream = FrameStream::new(&p, dir.path(), 0.0, w, h).unwrap();
                stream.next().unwrap().unwrap(); // decodes the still
                let mut hash = DefaultHasher::new();
                let mut spent = Duration::ZERO;
                for _ in 0..FRAMES {
                    let t0 = Instant::now();
                    let (_, frame) = stream.next().unwrap().unwrap();
                    spent += t0.elapsed();
                    hash.write(frame.data());
                }
                println!(
                    "compose_bench {w}x{h} {name:<16} {:8.2} ms/frame  hash {:016x}",
                    spent.as_secs_f64() * 1000.0 / FRAMES as f64,
                    hash.finish()
                );
            }
        }
    }

    fn generate(src: &Path, music: &Path) -> Result<()> {
        let mut cmd = media::ffmpeg_command()?;
        cmd.args([
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=1920x1080:rate=30",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000",
            "-t",
            "5",
            "-c:v",
            "libx264",
            "-preset",
            "veryfast",
            "-crf",
            "23",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-shortest",
        ]);
        cmd.arg(src);
        media::run(&mut cmd).context("generating the source fixture")?;
        let mut cmd = media::ffmpeg_command()?;
        cmd.args([
            "-y",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=220:sample_rate=48000",
            "-t",
            "5",
            "-c:a",
            "pcm_s16le",
        ]);
        cmd.arg(music);
        media::run(&mut cmd).context("generating the music fixture")?;
        Ok(())
    }

    /// Loud kicks and speech, printed so a true-peak regression is visible.
    /// `cargo test -p veecut-engine --lib peak_ceiling -- --ignored --nocapture`
    #[test]
    #[ignore = "exports a kick track and speech to check true peak"]
    fn peak_ceiling() {
        if media::ffmpeg().is_err() {
            return;
        }
        let dir = PathBuf::from("/tmp/veecut-fixtures");
        std::fs::create_dir_all(&dir).unwrap();
        let kicks = dir.join("kicks.wav");
        let speech = dir.join("speech.wav");
        let picture = dir.join("blank.mp4");
        let expr = "0.9*sin(2*PI*(45+90*exp(-35*mod(t\\,0.5)))*t)*exp(-9*mod(t\\,0.5))";
        let mut cmd = media::ffmpeg_command().unwrap();
        cmd.args([
            "-y",
            "-f",
            "lavfi",
            "-i",
            &format!("aevalsrc={expr}:s=48000:d=37"),
            "-c:a",
            "pcm_s16le",
        ]);
        cmd.arg(&kicks);
        media::run(&mut cmd).unwrap();
        let aiff = dir.join("speech.aiff");
        std::process::Command::new("say")
            .args(["-o"])
            .arg(&aiff)
            .arg("This is a spoken sentence for the loudness check. The voice should stay near minus fourteen and under the true peak ceiling.")
            .status()
            .unwrap();
        let mut cmd = media::ffmpeg_command().unwrap();
        cmd.args(["-y", "-i"])
            .arg(&aiff)
            .args(["-ar", "48000", "-ac", "2", "-c:a", "pcm_s16le"]);
        cmd.arg(&speech);
        media::run(&mut cmd).unwrap();
        let mut cmd = media::ffmpeg_command().unwrap();
        cmd.args([
            "-y",
            "-f",
            "lavfi",
            "-i",
            "color=c=black:s=320x180:r=30",
            "-t",
            "37",
            "-c:v",
            "libx264",
            "-preset",
            "veryfast",
            "-pix_fmt",
            "yuv420p",
        ]);
        cmd.arg(&picture);
        media::run(&mut cmd).unwrap();
        export_bed(&dir, &picture, &kicks, &dir.join("kicks.mp4"), 37.0);
        let speech_len = media::probe(&speech).unwrap().duration.min(30.0);
        export_bed(&dir, &picture, &speech, &dir.join("speech.mp4"), speech_len);
    }

    fn asset_project(dir: &Path, file: &Path) -> Project {
        let mut project = Project::new("t", VideoKind::Clips, Canvas::new(64, 64));
        project.canvas.fps = 10.0;
        project.assets.push(Asset {
            id: "src".into(),
            path: file.strip_prefix(dir).unwrap_or(file).to_path_buf(),
            kind: AssetKind::Video,
            role: AssetRole::Source,
            duration: 1.0,
            width: 64,
            height: 64,
            fps: 10.0,
            has_audio: false,
        });
        project.main_mut().items.push(Item::new(
            "a",
            0.0,
            1.0,
            ItemBody::Clip(Clip::new("src", 0.0)),
        ));
        project
    }

    #[test]
    fn export_refuses_to_overwrite_an_asset() {
        let dir = tempfile::tempdir().unwrap();
        let asset = dir.path().join("src.mp4");
        std::fs::write(&asset, b"original footage").unwrap();
        let project = asset_project(dir.path(), &asset);
        let opts = RenderOptions::for_canvas(&project.canvas, Quality::Draft);
        let mut go = |_: &Progress| true;
        // Same path, a `..` spelling of it, and a hard link all name the asset.
        let dotted = dir.path().join("sub/../src.mp4");
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        let link = dir.path().join("link.mp4");
        std::fs::hard_link(&asset, &link).unwrap();
        let outs = [asset.clone(), dotted, link];
        for out in outs {
            let err = export(&project, dir.path(), &out, &opts, &mut go).unwrap_err();
            assert!(err.to_string().contains("refusing to render over"), "{err}");
            assert_eq!(std::fs::read(&asset).unwrap(), b"original footage");
        }
    }

    /// The file holds the colours the preview shows, coded as BT.709 and tagged as that.
    #[test]
    fn exported_colours_are_the_previews_and_say_how_they_are_coded() {
        if media::ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let still = dir.path().join("green.png");
        let green = image::Rgba([50, 200, 50, 255]);
        image::RgbaImage::from_pixel(64, 64, green)
            .save(&still)
            .unwrap();
        let mut project = asset_project(dir.path(), &still);
        project.assets[0].kind = AssetKind::Image;
        let out = dir.path().join("out.mp4");
        let opts = RenderOptions::for_canvas(&project.canvas, Quality::Draft);
        export(&project, dir.path(), &out, &opts, &mut |_| true).unwrap();
        let mut probe = Command::new(media::ffprobe().unwrap());
        let entries = "stream=color_range,color_space,color_transfer,color_primaries";
        probe.args([
            "-v",
            "error",
            "-select_streams",
            "v",
            "-show_entries",
            entries,
        ]);
        let tags = media::run(probe.args(["-of", "csv=p=0"]).arg(&out)).unwrap();
        assert_eq!(
            String::from_utf8_lossy(&tags).trim(),
            "tv,bt709,bt709,bt709"
        );
        let shown = render_frame(&project, dir.path(), 0.5, 64, 64).unwrap();
        let saved = media::frame_rgba(&out, 0.5, 64).unwrap();
        for (shown, saved) in shown.data().iter().zip(saved.as_raw()) {
            assert!(shown.abs_diff(*saved) <= 5, "{shown} saved as {saved}");
        }
    }

    /// A finished export in `dir`, not published yet.
    fn encoded_in(dir: &Path, data: &[u8]) -> TempPath {
        let tmp = tempfile::NamedTempFile::new_in(dir)
            .unwrap()
            .into_temp_path();
        std::fs::write(&tmp, data).unwrap();
        tmp
    }

    #[test]
    fn a_claimed_name_goes_to_one_draft_and_never_replaces_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("edit-v1.mp4");
        // What macOS answers on an exFAT drive.
        let draft = |data| PathPersistError {
            error: std::io::ErrorKind::Unsupported.into(),
            path: encoded_in(dir.path(), data),
        };
        claim(draft(b"first edit"), &out).unwrap();
        for earlier in [b"first edit".as_slice(), b""] {
            std::fs::write(&out, earlier).unwrap();
            let refused = claim(draft(b"second edit"), &out).unwrap_err();
            assert_eq!(refused.error.kind(), std::io::ErrorKind::AlreadyExists);
            assert_eq!(std::fs::read(&out).unwrap(), earlier);
        }
        // A finished file that cannot take the name does not leave the empty one behind.
        let lost = draft(b"third edit");
        std::fs::remove_file(&lost.path).unwrap();
        let other = dir.path().join("edit-v2.mp4");
        assert!(claim(lost, &other).is_err() && !other.exists());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "mounts a small exFAT disk image"]
    fn a_draft_lands_on_an_exfat_drive() {
        let dir = tempfile::tempdir().unwrap();
        let (image, drive) = (dir.path().join("exfat.dmg"), dir.path().join("drive"));
        let hdiutil = |args: &[&str], path: &Path| {
            media::run(Command::new("hdiutil").args(args).arg(path)).unwrap();
        };
        hdiutil(
            &["create", "-size", "4m", "-fs", "ExFAT", "-volname", "v"],
            &image,
        );
        let at = drive.to_str().unwrap();
        hdiutil(&["attach", "-nobrowse", "-mountpoint", at], &image);
        let out = drive.join("edit-v1.mp4");
        let first = publish(encoded_in(&drive, b"first edit"), &out, false);
        let second = publish(encoded_in(&drive, b"second edit"), &out, false);
        let kept = std::fs::read(&out);
        hdiutil(&["detach", "-force"], &drive);
        first.unwrap();
        assert!(second.unwrap_err().to_string().contains("already exists"));
        assert_eq!(kept.unwrap(), b"first edit");
    }

    #[test]
    fn an_export_removes_what_killed_ones_left_and_nothing_in_use() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        let out = at("edit-v1.mp4");
        std::fs::write(&out, b"finished").unwrap();
        let running = Unfinished::beside(&out).unwrap();
        let frames = running.file("silent", &out).unwrap();
        std::fs::write(&frames, b"frames").unwrap();
        // Killed a moment ago: its lock is free.
        let killed = at(".veecut-export-killed");
        std::fs::create_dir(&killed).unwrap();
        for file in ["lock", "silent.mp4"] {
            std::fs::write(killed.join(file), b"").unwrap();
        }
        // 0.2.0 locked nothing: one file from last week, one that may still be written.
        let (old, young) = (
            at(".veecut-export-Qw3rTy.mp4"),
            at(".veecut-export-As9dFg.mp4"),
        );
        for (file, age) in [(&old, 7), (&young, 0)] {
            let day = Duration::from_secs(24 * 3600);
            let file = std::fs::File::create(file).unwrap();
            file.set_modified(std::time::SystemTime::now() - day * age)
                .unwrap();
        }
        let next = Unfinished::beside(&out).unwrap();
        assert!(!killed.exists() && !old.exists());
        assert!(frames.exists() && young.exists() && out.exists());
        drop((next, frames, running));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    /// On Windows a program can hold the finished file itself, so that it gets no name at all.
    #[test]
    fn an_export_that_gets_no_name_is_kept_where_the_error_says() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("edit-final.mp4");
        let unfinished = Unfinished::beside(&out).unwrap();
        let tmp = unfinished.file("video", &out).unwrap();
        std::fs::write(&tmp, b"an hour of work").unwrap();
        let file = tmp.to_path_buf();
        // No file can have a name in a folder that is not there.
        let gone = dir.path().join("gone/edit-final.mp4");
        let error = publish(tmp, &gone, true).unwrap_err().to_string();
        assert!(error.contains(file.to_str().unwrap()), "{error}");
        drop(unfinished);
        // The next export removes what killed ones left, and not this.
        drop(Unfinished::beside(&out).unwrap());
        assert_eq!(std::fs::read(&file).unwrap(), b"an hour of work");
    }

    #[test]
    fn competing_draft_publications_cannot_overwrite_the_winner() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("edit-v1.mp4");
        let encoded = |data: &[u8]| encoded_in(dir.path(), data);
        let first = encoded(b"first edit");
        let second = encoded(b"second edit");
        publish(first, &out, false).unwrap();
        assert!(publish(second, &out, false).is_err());
        assert_eq!(std::fs::read(&out).unwrap(), b"first edit");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        publish(encoded(b"explicit replacement"), &out, true).unwrap();
        assert_eq!(std::fs::read(out).unwrap(), b"explicit replacement");
    }

    /// A virus scanner that opens the new file lets nobody write to it, and the flush needs that. The
    /// earlier export is open in a player that lets nobody replace it.
    #[cfg(windows)]
    #[test]
    fn an_export_waits_for_programs_that_hold_it_or_the_earlier_one() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("edit-final.mp4");
        std::fs::write(&out, b"earlier").unwrap();
        let held = |path: &Path, share: u32| {
            let mut options = std::fs::OpenOptions::new();
            let file = options.read(true).share_mode(share).open(path).unwrap();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(300));
                drop(file);
            })
        };
        let new = encoded_in(dir.path(), b"new");
        let programs = [held(&new, 1), held(&out, 3)];
        publish(new, &out, true).unwrap();
        for program in programs {
            program.join().unwrap();
        }
        assert_eq!(std::fs::read(&out).unwrap(), b"new");
        // One that reads the new file all the time and lets others rename it keeps only the flush away.
        let new = encoded_in(dir.path(), b"newer");
        let mut options = std::fs::OpenOptions::new();
        let reader = options.read(true).share_mode(5).open(&new).unwrap();
        publish(new, &out, true).unwrap();
        drop(reader);
        assert_eq!(std::fs::read(&out).unwrap(), b"newer");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_finished_export_that_cannot_get_its_name_is_saved_beside_it() {
        let dir = tempfile::tempdir().unwrap();
        // Nothing can take the name of a folder with something in it.
        let out = dir.path().join("edit-final.mp4");
        std::fs::create_dir_all(out.join("full")).unwrap();
        std::fs::write(dir.path().join("edit-final-2.mp4"), b"earlier").unwrap();
        let error = publish(encoded_in(dir.path(), b"an hour of work"), &out, true).unwrap_err();
        let saved = dir.path().join("edit-final-3.mp4");
        assert!(error.to_string().contains(saved.to_str().unwrap()));
        assert_eq!(std::fs::read(&saved).unwrap(), b"an hour of work");
        let earlier = std::fs::read(dir.path().join("edit-final-2.mp4")).unwrap();
        assert_eq!(earlier, b"earlier");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 3);
    }

    #[test]
    fn cancelled_export_keeps_an_existing_output() {
        if media::ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src.mp4");
        let mut cmd = media::ffmpeg_command().unwrap();
        cmd.args(["-y", "-f", "lavfi", "-i", "color=c=red:s=64x64:r=10:d=1"]);
        cmd.args(["-c:v", "libx264", "-pix_fmt", "yuv420p"])
            .arg(&src);
        media::run(&mut cmd).unwrap();
        let project = asset_project(dir.path(), &src);
        let mut opts = RenderOptions::for_canvas(&project.canvas, Quality::Draft);
        opts.audio = false;
        let out = dir.path().join("out.mp4");
        std::fs::write(&out, b"earlier render").unwrap();
        for stage in ["video", "publish"] {
            let mut cancel = |p: &Progress| p.stage != stage;
            let err = export(&project, dir.path(), &out, &opts, &mut cancel).unwrap_err();
            assert!(err.to_string().contains("cancelled"), "{err}");
            assert_eq!(std::fs::read(&out).unwrap(), b"earlier render");
        }
        // Studio always includes the sound pass and writes to a new name. Cancel after the
        // last audio update must still prevent that file from appearing.
        opts.audio = true;
        opts.replace_existing = false;
        let draft = dir.path().join("draft.mp4");
        let mut stopped = false;
        let err = export(&project, dir.path(), &draft, &opts, &mut |p| {
            let keep_going = !stopped;
            stopped |= p.stage == "audio" && p.done == p.total;
            keep_going
        })
        .unwrap_err();
        assert!(err.to_string().contains("cancelled"), "{err}");
        assert!(!draft.exists());
        let stray: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with(".veecut-export-")
            })
            .collect();
        assert!(stray.is_empty(), "temp file left behind: {stray:?}");
        // A successful export replaces it and reports the requested path. Its last frame is shown
        // however short it was.
        opts.replace_existing = true;
        let mut go = |_: &Progress| true;
        let mut last = None;
        let mut show = |frame: &tiny_skia::Pixmap| last = Some(frame.clone());
        let report = export_shown(&project, dir.path(), &out, &opts, &mut go, &mut show).unwrap();
        assert_eq!(report.path, out);
        assert!(media::probe(&out).is_ok());
        let last = last.expect("no frame was shown");
        assert_eq!((last.width(), last.height()), (opts.width, opts.height));
    }

    fn export_bed(dir: &Path, picture: &Path, audio: &Path, out: &Path, seconds: f64) {
        let pic = media::probe(picture).unwrap();
        let aud = media::probe(audio).unwrap();
        let mut project = Project::new("peak", VideoKind::Vlog, Canvas::new(pic.width, pic.height));
        project.canvas.fps = 30.0;
        project.assets.push(Asset {
            id: "pic".into(),
            path: picture.to_path_buf(),
            kind: AssetKind::Video,
            role: AssetRole::Source,
            duration: pic.duration,
            width: pic.width,
            height: pic.height,
            fps: pic.fps,
            has_audio: false,
        });
        project.assets.push(Asset {
            id: "bed".into(),
            path: audio.to_path_buf(),
            kind: AssetKind::Audio,
            role: AssetRole::Music,
            duration: aud.duration,
            width: 0,
            height: 0,
            fps: 0.0,
            has_audio: true,
        });
        project.main_mut().items.push(Item::new(
            "v",
            0.0,
            seconds,
            ItemBody::Clip(Clip::new("pic", 0.0)),
        ));
        let mut bed = Clip::new("bed", 0.0);
        bed.volume = 1.0;
        project
            .tracks
            .iter_mut()
            .find(|t| t.id == "music")
            .unwrap()
            .items
            .push(Item::new("m", 0.0, seconds, ItemBody::Clip(bed)));
        project.normalize();
        let wav = dir
            .join(out.file_stem().unwrap())
            .with_extension("mixed.wav");
        mix_audio(&project, dir, &wav, None, true).unwrap();
        let wav_qa = crate::qa::check(&wav).unwrap();
        let mut go = |_: &Progress| true;
        export(
            &project,
            dir,
            out,
            &RenderOptions::for_canvas(&project.canvas, Quality::Draft),
            &mut go,
        )
        .unwrap();
        let mp4 = crate::qa::check(out).unwrap();
        println!(
            "{} wav lufs {:?} tp {:?} | mp4 lufs {:?} tp {:?}",
            out.display(),
            wav_qa.integrated_lufs,
            wav_qa.true_peak_db,
            mp4.integrated_lufs,
            mp4.true_peak_db
        );
        let lufs = mp4.integrated_lufs.expect("lufs");
        let tp = mp4.true_peak_db.expect("true peak");
        assert!(tp <= -1.0 + 0.05, "{tp} dBTP");
        assert!((lufs - -14.0).abs() <= 1.0, "{lufs} LUFS");
    }
}
