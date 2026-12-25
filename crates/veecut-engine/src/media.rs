//! ffmpeg and ffprobe, the only programs VeeCut runs besides itself. They decode and encode;
//! everything else (cutting, zooms, color, text, captions) happens in Rust, so any stock ffmpeg
//! build from 5.1 on works, including ones without libass or drawtext.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::SystemTime;

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};

use crate::project::AssetKind;
use crate::render::hdr::{self, Hdr};

static FFMPEG: Mutex<Option<PathBuf>> = Mutex::new(None);
static FFPROBE: Mutex<Option<PathBuf>> = Mutex::new(None);

/// What `find` finds, kept for this run. As long as there is nothing it looks again, because VeeCut
/// can fetch the programs meanwhile.
fn known(
    place: &Mutex<Option<PathBuf>>,
    find: impl FnOnce() -> Result<PathBuf>,
) -> Result<PathBuf> {
    let mut place = place.lock().unwrap_or_else(|broken| broken.into_inner());
    if let Some(path) = &*place {
        return Ok(path.clone());
    }
    Ok(place.insert(find()?).clone())
}

/// `ffmpeg` from `VEECUT_FFMPEG`, the PATH, the usual install folders or VeeCut's own
/// ([`crate::ffmpeg`]). One that is too old for VeeCut is an error that says so.
pub fn ffmpeg() -> Result<PathBuf> {
    known(&FFMPEG, || {
        let own = crate::ffmpeg::fetched("ffmpeg");
        let Some(path) = find_tool("VEECUT_FFMPEG", "ffmpeg").or(own.clone()) else {
            bail!(
                "ffmpeg is not installed. Install it (macOS: brew install ffmpeg, Windows: winget install Gyan.FFmpeg, Linux: your package manager), let VeeCut fetch one for itself with `veecut doctor --ffmpeg`, or set VEECUT_FFMPEG to its path."
            );
        };
        let version = run(Command::new(&path).arg("-version")).unwrap_or_default();
        match too_old(&String::from_utf8_lossy(&version)) {
            None => Ok(path),
            Some(_) if own.as_ref().is_some_and(|own| *own != path) => Ok(own.expect("checked")),
            Some(version) => bail!(
                "{} is version {version}, and VeeCut needs ffmpeg 5.1 or newer. Update it (macOS: brew upgrade ffmpeg, Windows: winget upgrade Gyan.FFmpeg, Linux: your package manager or a build from ffmpeg.org), let VeeCut fetch one for itself with `veecut doctor --ffmpeg`, or set VEECUT_FFMPEG to a newer one.",
                path.display()
            ),
        }
    })
}

/// The version in `ffmpeg -version`'s answer when it is older than 5.1, which brought the
/// limiter's `latency`. The filter library tells, because a build from git names itself after a
/// date or a commit; one that does not say is taken for new enough.
fn too_old(answer: &str) -> Option<&str> {
    // "libavfilter     8. 44.100 /  8. 44.100"
    let filters = answer
        .lines()
        .find_map(|line| line.strip_prefix("libavfilter"))?;
    let mut numbers = filters.split('.').map(|n| n.trim().parse::<u32>().ok());
    let filters = (numbers.next()??, numbers.next()??);
    (filters < (8, 44)).then(|| answer.split_whitespace().nth(2).unwrap_or("unknown"))
}

/// `ffprobe` from `VEECUT_FFPROBE`, the PATH, the usual install folders, next to `VEECUT_FFMPEG` or
/// VeeCut's own.
pub fn ffprobe() -> Result<PathBuf> {
    known(&FFPROBE, || {
        let beside = || {
            let ffmpeg = std::env::var_os("VEECUT_FFMPEG").map(PathBuf::from)?;
            let probe = ffmpeg.with_file_name(format!("ffprobe{}", std::env::consts::EXE_SUFFIX));
            probe.is_file().then_some(probe)
        };
        find_tool("VEECUT_FFPROBE", "ffprobe")
            .or_else(beside)
            .or_else(|| crate::ffmpeg::fetched("ffprobe"))
            .context("ffprobe is not installed; it ships with ffmpeg")
    })
}

/// A desktop app starts with a minimal PATH (macOS: /usr/bin:/bin:/usr/sbin:/sbin), so this
/// searches the same folders as the coding agents, Homebrew's included.
fn find_tool(env: &str, name: &str) -> Option<PathBuf> {
    if let Some(p) = std::env::var_os(env).map(PathBuf::from) {
        return p.is_file().then_some(p);
    }
    crate::agent::find_program(name)
}

/// Lets this process, and the ffmpeg runs that inherit its limit, open more files at once. macOS
/// starts an app with 256. Each program calls this once, first; it changes nothing on Windows.
pub fn raise_open_file_limit() {
    #[cfg(unix)]
    // SAFETY: both calls only read or write `limit`, which outlives them.
    unsafe {
        let mut limit: libc::rlimit = std::mem::zeroed();
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) == 0 {
            // macOS refuses more than 10,240 (OPEN_MAX), whatever its hard limit says.
            let most = limit.rlim_max.min(10_240);
            if limit.rlim_cur < most {
                limit.rlim_cur = most;
                libc::setrlimit(libc::RLIMIT_NOFILE, &limit);
            }
        }
    }
}

/// A quiet ffmpeg command: no banner, errors only, never waits for keyboard input.
pub fn ffmpeg_command() -> Result<Command> {
    let mut cmd = Command::new(ffmpeg()?);
    cmd.args(["-hide_banner", "-nostdin", "-loglevel", "error"]);
    Ok(cmd)
}

/// Which stream of a file is its picture and which is its sound, as ffmpeg stream specifiers.
/// [`probe`] describes these two streams, and every ffmpeg or ffprobe run that reads a file names
/// them (`-map 0:V:0`, `[1:a:0]`, `-select_streams V:0`). The picture is the first video stream
/// that is not an attached picture (`V`): a phone's preview or depth track comes after the
/// camera's, and an audio file's cover art is not a video. The sound is the first audio stream,
/// a screen recorder's first track. Left to choose, ffmpeg takes the largest or default-flagged
/// picture and the sound with the most channels or the default flag, so a 1280x720 picture was
/// cropped as if it were the 640x360 one `probe` measured.
pub(crate) const PICTURE: &str = "V:0";
/// The sound stream; see [`PICTURE`].
// ponytail: one sound stream; a recording that keeps the microphone on a later track plays
// only its first track. Mix the tracks (amix) here and in `probe` if such files turn up.
pub(crate) const SOUND: &str = "a:0";

/// Audio filter that keeps a sound at its own time when it begins after the file does or has
/// gaps: silence fills those. Left alone, ffmpeg hands over the samples there are, and
/// everything after a gap comes early.
pub(crate) const IN_TIME: &str = "aresample=async=1:first_pts=0";

/// `flags` for a `scale` that turns video into RGB. ffmpeg's short cut for resized pictures is up
/// to 7 of 255 levels dark on Intel processors, and turns grey green; `full_chroma_int` is exact.
/// On Apple's the short cut is 2 levels off, which nobody sees, and exact would make exports 13%
/// slower.
pub(crate) const TO_RGB: &str = if cfg!(any(target_arch = "x86", target_arch = "x86_64")) {
    "bicubic+full_chroma_int"
} else {
    "bicubic"
};

/// Output options for video drawn in RGB: BT.709 pixels in TV range, tagged as that. Left to
/// choose, ffmpeg writes BT.601 pixels without a tag, and players, which take HD video for
/// BT.709, show other greens and skin tones than the preview did.
pub(crate) const BT709: [&str; 10] = [
    "-vf",
    "scale=flags=bicubic:out_color_matrix=bt709:out_range=tv,format=yuv420p,setparams=range=tv:color_primaries=bt709:color_trc=bt709:colorspace=bt709",
    "-color_range",
    "tv",
    "-color_primaries",
    "bt709",
    "-color_trc",
    "bt709",
    "-colorspace",
    "bt709",
];

/// What decoding a file's picture depends on.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Picture {
    /// The picture has an alpha plane.
    pub alpha: bool,
    /// It is VP9, whose alpha plane only the libvpx decoder keeps.
    pub libvpx: bool,
    /// How it codes light, for a picture that is not SDR. Read it as 16-bit pixels and
    /// convert them with [`hdr::to_sdr`].
    pub hdr: Option<Hdr>,
    /// The colour matrix to read it with when it does not name one and it is not the BT.601
    /// ffmpeg assumes: players take HD for BT.709, and HDR is BT.2020.
    pub matrix: Option<&'static str>,
}

/// Pictures this process knows, each with its file's size and modification time then.
type Seen = HashMap<PathBuf, (Option<(u64, SystemTime)>, Picture)>;

fn seen() -> MutexGuard<'static, Seen> {
    static SEEN: LazyLock<Mutex<Seen>> = LazyLock::new(Mutex::default);
    SEEN.lock().unwrap_or_else(|e| e.into_inner())
}

fn stamp(path: &Path) -> Option<(u64, SystemTime)> {
    let meta = path.metadata().ok()?;
    Some((meta.len(), meta.modified().ok()?))
}

/// The [`Picture`] of `path`, asked of ffprobe once per process while the file stays the same.
/// A file ffprobe cannot read gets the defaults; decoding it then says what is wrong.
pub(crate) fn picture(path: &Path) -> Picture {
    let now = stamp(path);
    if let Some((then, picture)) = seen().get(path)
        && *then == now
    {
        return *picture;
    }
    let picture = probe_json(path, &["-select_streams", PICTURE])
        .ok()
        .and_then(|json| Some(picture_of(json.streams.first()?)))
        .unwrap_or_default();
    seen().insert(path.to_owned(), (now, picture));
    picture
}

fn picture_of(stream: &ProbeStream) -> Picture {
    let format = stream.pix_fmt.as_deref().unwrap_or_default();
    let has = |names: &[&str]| names.iter().any(|name| format.contains(name));
    let libvpx = stream.codec_name.as_deref() == Some("vp9")
        && stream.tags.get("alpha_mode").and_then(|v| v.as_str()) == Some("1");
    let alpha = has(&["yuva", "gbrap", "rgba", "bgra", "argb", "abgr"])
        || ["ya", "pal8"].iter().any(|name| format.starts_with(name));
    let hdr = match stream.color_transfer.as_deref() {
        Some("arib-std-b67") => Some(Hdr::Hlg),
        Some("smpte2084") => Some(Hdr::Pq),
        _ => None,
    };
    let tagged = !matches!(stream.color_space.as_deref(), None | Some("unknown"));
    let matrix = if tagged || has(&["rgb", "bgr", "gbr", "gray"]) {
        None
    } else if hdr.is_some() {
        Some("bt2020nc")
    } else {
        let hd = stream.width >= Some(1280) || stream.height > Some(576);
        hd.then_some("bt709")
    };
    Picture {
        alpha: libvpx || alpha,
        libvpx,
        hdr,
        matrix,
    }
}

/// Which frames [`picture_args`] decodes for a time `t`.
pub(crate) enum Frames {
    /// `fps` a second from `t` on, of the source played at `speed`, each the one on screen then.
    /// A frame `len` source seconds after `t` or later belongs to what was cut off and never
    /// shows in that stretch. The stream goes on past it: stop reading, or give an output `-t`.
    From { speed: f64, fps: f64, len: f64 },
    /// All from the keyframe before `t` up to `t`; the last one is on screen at `t`.
    UpTo,
    /// `fps` a second from the keyframe before `t` on, without decoding up to `t` first: a picture
    /// near the time, at once.
    Near { speed: f64, fps: f64 },
}

/// Opens `path`'s picture at source time `t` and filters its `frames` with `filter`. Input
/// options go on `cmd` before this call, output options after it.
///
/// Decoding starts at the keyframe before `t`, because the frame on screen at `t` can be older
/// than `t`: a screen recorder stores none while nothing moves, for seconds or minutes. Past its
/// last frame a video shows that one, as players do. The sound can outlast the picture (by 20 ms
/// in ordinary files, by seconds in some recordings), and `probe` keeps the container's longer
/// duration, which callers rely on. [`Frames::From`] returns nothing there; a reader that gets no
/// frame decodes again with [`Frames::UpTo`]. A file with none there either is an error that
/// names it.
pub(crate) fn picture_args(cmd: &mut Command, path: &Path, t: f64, frames: Frames, filter: &str) {
    // Every file opens at its start. From a JPEG asked for that, ffmpeg 9 reads no picture.
    if t >= 1e-6 {
        cmd.args(["-noaccurate_seek", "-ss", &format!("{t:.6}")]);
    }
    cmd.arg("-i")
        .arg(path)
        .args(["-map", &format!("0:{PICTURE}"), "-vf"]);
    let colour = match picture(path).matrix {
        Some(matrix) => format!("setparams=colorspace={matrix},"),
        None => String::new(),
    };
    // Times count from `t` here, and frames before it are negative.
    let timing = match frames {
        // `fps` starts with the last frame that is not after 0. Frames from `len` on, to the
        // millisecond files time them by, are put off by two output frames: dropped instead,
        // they would end the stream a frame early.
        Frames::From { speed, fps, len } => format!(
            "setpts=(PTS+gte(T\\,{:.6})*{:.6}/TB)/{speed:.6},fps={fps:.6}:round=near:start_time=0",
            len - 0.001,
            2.0 * speed / fps
        ),
        // From 0 on, or raw output would drop them.
        Frames::UpTo => "trim=end=0,setpts=PTS-STARTPTS".into(),
        Frames::Near { speed, fps } => {
            format!("setpts=(PTS-STARTPTS)/{speed:.6},fps={fps:.6}:round=near:start_time=0")
        }
    };
    cmd.arg(format!("{colour}{timing},{filter}"));
}

/// Runs a command to completion and returns stdout. Failures carry the last lines of stderr.
pub fn run(cmd: &mut Command) -> Result<Vec<u8>> {
    let out = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .with_context(|| format!("could not start {:?}", cmd.get_program()))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let tail: Vec<&str> = err.lines().rev().take(6).collect();
        bail!(
            "{} failed: {}",
            Path::new(cmd.get_program())
                .file_name()
                .unwrap_or_default()
                .to_string_lossy(),
            tail.into_iter().rev().collect::<Vec<_>>().join("\n")
        );
    }
    Ok(out.stdout)
}

/// What ffprobe knows about a file. Width and height are as displayed (rotation applied).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MediaInfo {
    pub kind: AssetKind,
    pub duration: f64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub has_video: bool,
    pub has_audio: bool,
    pub audio_channels: u32,
    pub audio_rate: u32,
    /// How many sound tracks could hold speech. VeeCut plays and hears the first.
    #[serde(default)]
    pub audio_tracks: u32,
}

#[derive(Deserialize)]
struct ProbeJson {
    #[serde(default)]
    streams: Vec<ProbeStream>,
    format: Option<ProbeFormat>,
}

#[derive(Deserialize)]
struct ProbeStream {
    codec_type: Option<String>,
    codec_name: Option<String>,
    pix_fmt: Option<String>,
    color_space: Option<String>,
    color_transfer: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    avg_frame_rate: Option<String>,
    r_frame_rate: Option<String>,
    duration: Option<String>,
    channels: Option<u32>,
    sample_rate: Option<String>,
    #[serde(default)]
    side_data_list: Vec<serde_json::Value>,
    #[serde(default)]
    tags: serde_json::Map<String, serde_json::Value>,
    #[serde(default)]
    disposition: serde_json::Map<String, serde_json::Value>,
}

#[derive(Deserialize)]
struct ProbeFormat {
    duration: Option<String>,
    format_name: Option<String>,
}

fn rate(s: Option<&str>) -> Option<f64> {
    let s = s?;
    let (n, d) = s.split_once('/').unwrap_or((s, "1"));
    let (n, d): (f64, f64) = (n.parse().ok()?, d.parse().ok()?);
    (d > 0.0 && n > 0.0).then(|| n / d)
}

const IMAGE_EXTENSIONS: [&str; 6] = ["png", "jpg", "jpeg", "webp", "bmp", "tiff"];
const VIDEO_EXTENSIONS: [&str; 8] = ["mp4", "mov", "m4v", "mkv", "webm", "avi", "mts", "mpg"];
const AUDIO_EXTENSIONS: [&str; 7] = ["mp3", "wav", "m4a", "aac", "flac", "ogg", "aiff"];

/// What a file is by its name, without opening it.
pub fn kind_by_name(path: &Path) -> Option<AssetKind> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    let is = |list: &[&str]| list.contains(&extension.as_str());
    if is(&VIDEO_EXTENSIONS) {
        Some(AssetKind::Video)
    } else if is(&IMAGE_EXTENSIONS) {
        Some(AssetKind::Image)
    } else if is(&AUDIO_EXTENSIONS) {
        Some(AssetKind::Audio)
    } else {
        None
    }
}

pub fn probe(path: &Path) -> Result<MediaInfo> {
    probe_with(path, &[])
}

/// Export history discovers files by name, not through a user-chosen media import.
/// Read only a local MP4 container, never a playlist or remote stream.
pub fn probe_export(path: &Path) -> Result<MediaInfo> {
    let info = probe_with(path, &["-protocol_whitelist", "file", "-f", "mov"])?;
    if info.kind != AssetKind::Video
        || info.width == 0
        || info.height == 0
        || !info.duration.is_finite()
        || info.duration <= 0.0
    {
        bail!("No measurable video track in this export");
    }
    Ok(info)
}

fn probe_json(path: &Path, input_options: &[&str]) -> Result<ProbeJson> {
    let out = run(Command::new(ffprobe()?)
        .args(["-v", "error", "-of", "json", "-show_format"])
        .arg("-show_streams")
        .args(input_options)
        .arg(path))?;
    serde_json::from_slice(&out).context("unexpected ffprobe output")
}

fn probe_with(path: &Path, input_options: &[&str]) -> Result<MediaInfo> {
    if !path.is_file() {
        bail!("{} does not exist", path.display());
    }
    // A color file has no streams for ffprobe to read; reading its table is the check.
    if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("cube"))
    {
        crate::render::grade_lut::read_cube(path)?;
        return Ok(MediaInfo {
            kind: AssetKind::Lut,
            duration: 0.0,
            width: 0,
            height: 0,
            fps: 0.0,
            has_video: false,
            has_audio: false,
            audio_channels: 0,
            audio_rate: 0,
            audio_tracks: 0,
        });
    }
    let json = probe_json(path, input_options)
        .with_context(|| format!("{} is not a media file ffmpeg can read", path.display()))?;
    let is_cover =
        |s: &ProbeStream| s.disposition.get("attached_pic").and_then(|v| v.as_i64()) == Some(1);
    // The streams `PICTURE` and `SOUND` name.
    let video = json
        .streams
        .iter()
        .find(|s| s.codec_type.as_deref() == Some("video") && !is_cover(s));
    if let Some(video) = video {
        // Known before anyone decodes it.
        seen().insert(path.to_owned(), (stamp(path), picture_of(video)));
    }
    let audio = json
        .streams
        .iter()
        .find(|s| s.codec_type.as_deref() == Some("audio"));
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let format = json.format.as_ref();
    let is_image = IMAGE_EXTENSIONS.contains(&ext.as_str())
        || format
            .and_then(|f| f.format_name.as_deref())
            .is_some_and(|f| f.ends_with("_pipe") || f == "image2");
    let duration = format
        .and_then(|f| f.duration.as_deref())
        .or_else(|| video.and_then(|v| v.duration.as_deref()))
        .or_else(|| audio.and_then(|a| a.duration.as_deref()))
        .and_then(|d| d.parse::<f64>().ok())
        .unwrap_or(0.0);
    let (mut width, mut height) = video
        .map(|v| (v.width.unwrap_or(0), v.height.unwrap_or(0)))
        .unwrap_or((0, 0));
    if let Some(v) = video {
        let side_rotation = v
            .side_data_list
            .iter()
            .find_map(|d| d.get("rotation")?.as_f64());
        let tag_rotation = v
            .tags
            .get("rotate")
            .and_then(|r| r.as_str()?.parse::<f64>().ok());
        if let Some(r) = side_rotation.or(tag_rotation)
            && (r.abs() as i64) % 180 == 90
        {
            std::mem::swap(&mut width, &mut height);
        }
    }
    let kind = if is_image && video.is_some() {
        AssetKind::Image
    } else if video.is_some() {
        AssetKind::Video
    } else if audio.is_some() {
        AssetKind::Audio
    } else {
        bail!("{} has no video or audio", path.display());
    };
    let fps = video
        .and_then(|v| rate(v.avg_frame_rate.as_deref()).or_else(|| rate(v.r_frame_rate.as_deref())))
        .filter(|f| *f <= 240.0)
        .unwrap_or(0.0);
    Ok(MediaInfo {
        kind,
        duration: if kind == AssetKind::Image {
            0.0
        } else {
            duration
        },
        width,
        height,
        fps: if kind == AssetKind::Image { 0.0 } else { fps },
        has_video: video.is_some(),
        has_audio: audio.is_some(),
        audio_channels: audio.and_then(|a| a.channels).unwrap_or(0),
        audio_rate: audio
            .and_then(|a| a.sample_rate.as_deref()?.parse().ok())
            .unwrap_or(0),
        // An iPhone's spatial sound (APAC) is the first track again, for headphones.
        audio_tracks: json
            .streams
            .iter()
            .filter(|s| s.codec_type.as_deref() == Some("audio"))
            .filter(|s| !matches!(s.codec_name.as_deref(), None | Some("unknown" | "apac")))
            .count() as u32,
    })
}

/// Decodes audio to mono f32 samples at `sample_rate`. `range` is (start, end) in source seconds.
pub fn pcm_mono(path: &Path, sample_rate: u32, range: Option<(f64, f64)>) -> Result<Vec<f32>> {
    pcm(path, sample_rate, 1, range)
}

/// [`pcm_mono`] with any number of channels, their samples in turn.
pub(crate) fn pcm(
    path: &Path,
    sample_rate: u32,
    channels: u32,
    range: Option<(f64, f64)>,
) -> Result<Vec<f32>> {
    let mut cmd = ffmpeg_command()?;
    if let Some((start, _)) = range {
        cmd.arg("-ss").arg(format!("{start:.6}"));
    }
    cmd.arg("-i").arg(path);
    if let Some((start, end)) = range {
        cmd.arg("-t").arg(format!("{:.6}", (end - start).max(0.0)));
    }
    cmd.args([
        "-map",
        &format!("0:{SOUND}"),
        "-af",
        IN_TIME,
        "-ac",
        &channels.to_string(),
        "-ar",
        &sample_rate.to_string(),
        "-f",
        "f32le",
        "-",
    ]);
    let bytes = run(&mut cmd).with_context(|| format!("decoding audio from {}", path.display()))?;
    Ok(bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .collect())
}

/// One frame of a video or image at source time `t`, scaled down to at most `max_width` pixels
/// wide (aspect kept, even height). Past the picture's last frame it is that last frame.
pub fn frame_rgba(path: &Path, t: f64, max_width: u32) -> Result<image::RgbaImage> {
    frame_of(path, &probe(path)?, t, max_width)
}

/// [`frame_rgba`] of a file that was probed already.
pub fn frame_of(path: &Path, info: &MediaInfo, t: f64, max_width: u32) -> Result<image::RgbaImage> {
    if info.width == 0 || info.height == 0 {
        bail!("{} has no picture", path.display());
    }
    let width = info.width.min(max_width.max(2)) & !1;
    let height =
        ((info.height as f64 * width as f64 / info.width as f64).round() as u32).max(2) & !1;
    let scale = format!("scale={width}:{height}:flags={TO_RGB}");
    let t = if info.kind == AssetKind::Video {
        t
    } else {
        0.0
    };
    let hdr = picture(path).hdr;
    let (pixels, depth) = if hdr.is_some() {
        ("rgba64le", 8)
    } else {
        ("rgba", 4)
    };
    let decode = |frames: Frames| -> Result<Vec<u8>> {
        let mut cmd = ffmpeg_command()?;
        let one = matches!(frames, Frames::From { .. });
        picture_args(&mut cmd, path, t, frames, &scale);
        if one {
            cmd.args(["-frames:v", "1"]);
        }
        run(cmd.args(["-f", "rawvideo", "-pix_fmt", pixels, "-"]))
    };
    let frame = width as usize * height as usize * depth;
    // Fast enough that rounding to a frame moves `t` by 5 ms at most.
    let mut bytes = decode(Frames::From {
        speed: 1.0,
        fps: 100.0,
        len: 1.0,
    })?;
    if bytes.len() < frame {
        // ponytail: keeps every frame since the keyframe before `t` in memory, small at
        // thumbnail sizes; read them one at a time if a caller wants full-size frames.
        bytes = decode(Frames::UpTo)?;
        bytes.drain(..(bytes.len() / frame).saturating_sub(1) * frame);
    }
    bytes.truncate(frame);
    if let Some(hdr) = hdr
        && bytes.len() == frame
    {
        let mut sdr = vec![0; frame / 2];
        hdr::to_sdr(hdr, &bytes, &mut sdr, width as usize, None);
        bytes = sdr;
    }
    image::RgbaImage::from_raw(width, height, bytes).ok_or_else(|| {
        anyhow!(
            "ffmpeg decoded no frame from {} at or before {t:.3}s; check that the file plays, or replace it",
            path.display()
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_parse() {
        assert_eq!(
            rate(Some("30000/1001")).map(|r| (r * 1000.0).round()),
            Some(29970.0)
        );
        assert_eq!(rate(Some("0/0")), None);
        assert_eq!(rate(Some("25")), Some(25.0));
    }

    /// Makes `out` with ffmpeg from `args`, split at spaces.
    fn make(out: &Path, args: &str) {
        let mut cmd = ffmpeg_command().unwrap();
        run(cmd.arg("-y").args(args.split_whitespace()).arg(out)).unwrap();
    }

    /// Left to choose, ffmpeg would take the larger, default-flagged blue picture and the
    /// default-flagged tone; every reader takes the first picture and sound, which `probe` sized.
    #[test]
    fn readers_take_the_picture_and_sound_probe_describes() {
        if ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let two = dir.path().join("two.mp4");
        make(
            &two,
            "-f lavfi -i color=c=red:s=64x36:r=10:d=1 \
             -f lavfi -i color=c=blue:s=128x72:r=10:d=1 \
             -f lavfi -i anullsrc=r=48000:cl=mono:d=1 -f lavfi -i sine=d=1 \
             -map 0:v -map 1:v -map 2:a -map 3:a -disposition:v:0 0 -disposition:v:1 default \
             -disposition:a:0 0 -disposition:a:1 default -ac:a:1 2 -pix_fmt yuv420p -c:a aac",
        );
        let info = probe(&two).unwrap();
        assert_eq!((info.width, info.height, info.audio_channels), (64, 36, 1));
        assert_eq!(probe_export(&two).unwrap(), info);
        let px = *frame_rgba(&two, 0.5, 64).unwrap().get_pixel(32, 18);
        assert!(px[0] > 200 && px[2] < 60, "{px:?} is not red");
        let pcm = pcm_mono(&two, 16_000, None).unwrap();
        assert!(pcm.iter().all(|s| s.abs() < 0.01), "heard the loud sound");

        // Cover art is no picture: the file is sound.
        let song = dir.path().join("song.m4a");
        make(
            &song,
            "-f lavfi -i sine=d=1 -f lavfi -i color=c=red:s=32x32:d=1 -map 0:a -map 1:v \
             -frames:v 1 -c:a aac -c:v png -disposition:v:0 attached_pic",
        );
        let info = probe(&song).unwrap();
        assert_eq!((info.kind, info.has_video), (AssetKind::Audio, false));
        assert!(probe_export(&song).is_err());
        assert!(frame_rgba(&song, 0.0, 32).is_err());
        let pcm = pcm_mono(&song, 16_000, None).unwrap();
        assert!(pcm.iter().any(|s| s.abs() > 0.05), "the sound is missing");
    }

    #[test]
    fn an_ffmpeg_from_before_5_1_is_too_old() {
        let answer = |version: &str, filters: &str| {
            format!("ffmpeg version {version} Copyright (c) 2000\nlibavutil 9.  1.100\n{filters}\n")
        };
        for (version, filters, old) in [
            ("4.4.6", "libavfilter     7.110.100 /  7.110.100", true),
            ("5.0.3", "libavfilter     8. 24.100 /  8. 24.100", true),
            (
                "5.1.7-0+deb12u1",
                "libavfilter     8. 44.100 /  8. 44.100",
                false,
            ),
            ("9.0.2", "libavfilter    12.  1.102 / 12.  1.102", false),
            (
                "N-118193-g5f38c82536",
                "libavfilter    11.  0.100 / 11.  0.100",
                false,
            ),
            ("custom", "", false),
        ] {
            let answer = answer(version, filters);
            assert_eq!(too_old(&answer), old.then_some(version));
        }
    }

    #[test]
    fn export_inspection_reads_silent_mp4_but_never_follows_a_playlist() {
        if ffmpeg().is_err() || ffprobe().is_err() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("silent.mp4");
        make(
            &file,
            "-f lavfi -i color=c=red:s=80x48:r=24:d=1 -an -pix_fmt yuv420p",
        );
        let info = probe_export(&file).unwrap();
        assert!(!info.has_audio);
        assert_eq!((info.width, info.height, info.fps), (80, 48, 24.0));
        let list = tmp.path().join("playlist.mp4");
        std::fs::write(
            &list,
            "ffconcat version 1.0\nfile silent.mp4\nduration 1.0\n",
        )
        .unwrap();
        assert!(probe_export(&list).is_err());
    }

    /// Players take an untagged HD picture for BT.709 and an untagged small one for BT.601; this
    /// green would come out 25 levels brighter, or 24 darker, the other way round.
    #[test]
    fn a_picture_without_a_colour_tag_is_read_as_players_read_it() {
        if ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        for (size, matrix) in [("1280x720", "bt709"), ("640x360", "bt601")] {
            let green = dir.path().join(format!("{matrix}.mp4"));
            make(
                &green,
                &format!(
                    "-f lavfi -i color=c=0x32C832:s={size}:r=10:d=0.5,format=gbrp -vf \
                     scale=out_color_matrix={matrix}:out_range=tv,format=yuv420p,setparams=colorspace=unknown"
                ),
            );
            let px = frame_rgba(&green, 0.0, 64).unwrap().get_pixel(32, 18).0;
            let off = [50, 200, 50]
                .iter()
                .zip(px)
                .map(|(want, got)| got.abs_diff(*want));
            assert!(off.max() <= Some(5), "{size}: {px:?}");
        }
    }

    /// The sound runs 2 s past the picture's last frame (green after red), and the probed
    /// duration stays the container's.
    #[test]
    fn a_frame_past_the_picture_is_its_last_frame() {
        if ffmpeg().is_err() {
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
        assert!((probe(&longer).unwrap().duration - 3.0).abs() < 0.1);
        let green = |t: f64| {
            let px = *frame_rgba(&longer, t, 64).unwrap().get_pixel(32, 18);
            px[1] > 200 && px[0] < 60
        };
        assert!(!green(0.2));
        // Inside the last frame's 0.1 s, past it, and past the container's end.
        for t in [0.97, 2.0, 5.0] {
            assert!(green(t), "no last frame at {t} s");
        }
    }
}
