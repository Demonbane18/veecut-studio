//! The sample recording, for a first edit without footage of one's own, a speech model or a
//! network: a short talking head with a long pause, a line said twice and words for captions, so
//! the talking-head recipe has something to cut and caption. The voice and its word timings ship
//! with VeeCut (see CREDITS.md). The picture is drawn here on install: Rust draws every picture,
//! and drawing it keeps the bundle down to the voice and its words.

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use tiny_skia::{
    FillRule, GradientStop, LineCap, LinearGradient, Paint, PathBuilder, Pixmap, RadialGradient,
    Rect, SpreadMode, Stroke, Transform,
};

use crate::graphics::Graphics;
use crate::media;
use crate::ops::{self, Op};
use crate::project::{
    Anim, Canvas, Color, FaceSample, Point, Project, TextPreset, TextStyle, VideoKind,
};
use crate::transcript::Transcript;
use crate::workspace::Workspace;

/// File name of the sample recording in the inbox.
pub const SAMPLE_NAME: &str = "veecut-sample.mp4";

/// The voice: Kokoro-82M, voice `af_heart`, as AAC in M4A.
const VOICE: &[u8] = include_bytes!("../../assets/sample/voice.m4a");
/// Its words as a `Transcript`: whisper large-v3-turbo's timings, misheard words corrected by hand
/// against the script.
const WORDS: &str = include_str!("../../assets/sample/transcript.json");
/// Written into the MP4's comment tag. Unlike the file name it survives copies, renames and
/// imports. Change it whenever the voice changes, so an older sample is not given these words.
const TAG: &str = "VeeCut sample recording 1";

const WIDTH: u32 = 1280;
const HEIGHT: u32 = 720;
const FPS: u32 = 30;
/// The voice is read at this rate to move the mouth.
const RATE: u32 = 16_000;
/// The presenter's head, centre and radius. All of it stays inside the 405 px wide 9:16 crop
/// around the centre, and the mouth stays above the caption band of a vertical edit.
const HEAD_X: f32 = 640.0;
const HEAD_Y: f32 = 315.0;
const HEAD_R: f32 = 160.0;

/// Writes the sample recording into the workspace inbox, drawing its picture on this computer, and returns its
/// path. Returns at once when the file is already there. Needs ffmpeg. Needs no network and no speech model.
pub fn install(ws: &Workspace, progress: &mut dyn FnMut(&str)) -> Result<PathBuf> {
    let inbox = ws.inbox();
    let out = inbox.join(SAMPLE_NAME);
    if out.is_file() {
        return Ok(out);
    }
    progress("Drawing the sample recording");
    std::fs::create_dir_all(&inbox).with_context(|| format!("creating {}", inbox.display()))?;
    let mut voice = tempfile::Builder::new()
        .suffix(".m4a")
        .tempfile()
        .context("creating a temp file for the sample's voice")?;
    voice
        .write_all(VOICE)
        .context("writing the sample's voice")?;
    let mouth = openness(&media::pcm_mono(voice.path(), RATE, None)?);
    let base = backdrop()?;

    // A dot name keeps the unfinished file out of `newest_inbox_video`, and until it is renamed,
    // dropping it removes it, so a failed run leaves nothing behind.
    let mut builder = tempfile::Builder::new();
    builder.prefix(".veecut-sample-").suffix(".mp4");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // What a plain new file gets (0666 less the umask), not tempfile's 0600.
        builder.permissions(std::fs::Permissions::from_mode(0o666));
    }
    let tmp = builder
        .tempfile_in(&inbox)
        .with_context(|| format!("creating a temp file in {}", inbox.display()))?
        .into_temp_path();
    let mut log = tempfile::tempfile().context("creating a temp file for ffmpeg's messages")?;
    let mut cmd = media::ffmpeg_command()?;
    cmd.args(["-y", "-f", "rawvideo", "-pix_fmt", "rgba", "-s"])
        .arg(format!("{WIDTH}x{HEIGHT}"))
        .arg("-r")
        .arg(FPS.to_string())
        .args(["-i", "pipe:0", "-i"])
        .arg(voice.path())
        // The build's default MP4 video encoder (H.264 when it has one), the voice as it is.
        .args(["-map", "0:v:0", "-map", "1:a:0"])
        .args(media::BT709)
        .args(["-c:a", "copy"])
        .args(["-movflags", "+faststart", "-metadata"])
        .arg(format!("comment={TAG}"))
        .arg(&*tmp)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(log.try_clone().context("sharing ffmpeg's message file")?);
    let mut child = cmd
        .spawn()
        .context("starting ffmpeg to encode the sample recording")?;
    let stdin = child.stdin.take().context("ffmpeg's input was not piped")?;
    let sent = send_frames(&base, &mouth, stdin, progress);
    let status = child.wait().context("waiting for ffmpeg")?;
    if !status.success() {
        let mut detail = String::new();
        let _ = log
            .seek(SeekFrom::Start(0))
            .and_then(|_| log.read_to_string(&mut detail));
        bail!(
            "ffmpeg could not encode the sample recording: {}",
            detail.trim()
        );
    }
    sent?;
    std::fs::OpenOptions::new()
        .write(true)
        .open(&tmp)
        .and_then(|f| f.sync_all())
        .with_context(|| format!("flushing {}", tmp.display()))?;
    tmp.persist(&out)
        .map_err(|e| e.error)
        .with_context(|| format!("saving {}", out.display()))?;
    Ok(out)
}

/// True for the sample recording.
///
/// It reads the tag [`install`] writes into the file and checks that the length is still the
/// voice's, so a copy, a renamed file or a project asset still counts, while a file only named
/// like it, or a cut-down copy whose words no longer line up, does not. Runs ffprobe, so keep it
/// off the UI thread.
pub fn is_sample(path: &Path) -> bool {
    let Ok(ffprobe) = media::ffprobe() else {
        return false;
    };
    let Ok(out) = media::run(
        Command::new(ffprobe)
            .args(["-v", "error", "-show_entries"])
            .args(["format=duration:format_tags=comment", "-of", "json"])
            .arg(path),
    ) else {
        return false;
    };
    let json: serde_json::Value = serde_json::from_slice(&out).unwrap_or_default();
    let format = &json["format"];
    format["tags"]["comment"] == TAG
        && format["duration"]
            .as_str()
            .and_then(|d| d.parse::<f64>().ok())
            .zip(bundled())
            .is_some_and(|(length, words)| (length - words.duration).abs() < 0.1)
}

/// The sample's own words under `asset_id` when `path` is the sample recording, so a recipe needs
/// no transcriber, speech model or network for it.
pub(crate) fn transcript(path: &Path, asset_id: &str) -> Option<Transcript> {
    if !is_sample(path) {
        return None;
    }
    let mut words = bundled()?;
    words.asset = asset_id.to_string();
    Some(words)
}

/// The presenter's face every half second of `range` (source seconds) when `path` is the sample
/// recording. The presenter is drawn, which the face detector does not see, so framing and
/// caption placement get the face [`install`] drew: brows to chin, the box a detector returns
/// for a real head, not the whole head.
pub(crate) fn face_track(path: &Path, range: (f64, f64)) -> Option<Vec<FaceSample>> {
    if !is_sample(path) {
        return None;
    }
    let (w, h) = (WIDTH as f32, HEIGHT as f32);
    // Eyes sit 20 px above the head's centre and the mouth 58 px below it.
    let (y, half) = (HEAD_Y + 15.0, HEAD_R * 0.62);
    let steps = ((range.1 - range.0) / 0.5).max(0.0) as usize;
    Some(
        (0..=steps)
            .map(|i| FaceSample {
                t: range.0 + i as f64 * 0.5,
                x: (HEAD_X - half) / w,
                y: (y - half) / h,
                w: 2.0 * half / w,
                h: 2.0 * half / h,
            })
            .collect(),
    )
}

fn bundled() -> Option<Transcript> {
    serde_json::from_str(WORDS).ok()
}

/// How far the mouth opens in each frame, 0 shut to 1 wide, from the loudness of `pcm` (mono at
/// `RATE`). It opens at once and closes over a few frames, so it reads as talking, not flicker.
fn openness(pcm: &[f32]) -> Vec<f32> {
    let (rate, fps) = (RATE as usize, FPS as usize);
    let frames = (pcm.len() * fps).div_ceil(rate);
    let mut open = 0.0_f32;
    (0..frames)
        .map(|i| {
            let window =
                &pcm[(i * rate / fps).min(pcm.len())..((i + 1) * rate / fps).min(pcm.len())];
            let power = window.iter().map(|s| s * s).sum::<f32>() / window.len().max(1) as f32;
            // Set for the bundled voice: -40 dBFS and quieter is shut, -16 dBFS is wide open.
            let target = ((10.0 * (power + 1e-12).log10() + 40.0) / 24.0).clamp(0.0, 1.0);
            open = target.max(open * 0.55);
            open
        })
        .collect()
}

/// How open the eyes are in frame `i`: a short blink every 110 frames (3.7 s).
fn eyes(i: usize) -> f32 {
    match i % 110 {
        104 | 107 => 0.5,
        105 | 106 => 0.1,
        _ => 1.0,
    }
}

/// Sends one frame per entry of `mouth` to `sink`: `base` with the eyes and mouth drawn on.
fn send_frames(
    base: &Pixmap,
    mouth: &[f32],
    mut sink: impl Write,
    progress: &mut dyn FnMut(&str),
) -> Result<()> {
    let mut frame = base.clone();
    let tenth = (mouth.len() / 10).max(1);
    for (i, &open) in mouth.iter().enumerate() {
        frame.data_mut().copy_from_slice(base.data());
        face(&mut frame, open, eyes(i));
        sink.write_all(frame.data())
            .context("sending a frame to ffmpeg")?;
        if (i + 1) % tenth == 0 {
            progress(&format!(
                "Drawing the sample recording: {}%",
                (i + 1) * 100 / mouth.len()
            ));
        }
    }
    Ok(())
}

/// Everything that stays still: the background, the presenter without eyes and mouth, and the
/// label.
fn backdrop() -> Result<Pixmap> {
    let mut p = Pixmap::new(WIDTH, HEIGHT).context("allocating the sample's picture")?;
    let sky = LinearGradient::new(
        tiny_skia::Point::from_xy(0.0, 0.0),
        tiny_skia::Point::from_xy(0.0, HEIGHT as f32),
        vec![
            stop(0.0, [224, 233, 255, 255]),
            stop(1.0, [255, 231, 220, 255]),
        ],
        SpreadMode::Pad,
        Transform::identity(),
    )
    .context("the background gradient")?;
    p.fill_rect(
        Rect::from_xywh(0.0, 0.0, WIDTH as f32, HEIGHT as f32).context("the background")?,
        &Paint {
            shader: sky,
            ..Paint::default()
        },
        Transform::identity(),
        None,
    );
    // Soft circles near the corners, where a 9:16 crop leaves them out.
    for (x, y, r, rgba) in [
        (190.0, 170.0, 150.0, [255, 255, 255, 76]),
        (1050.0, 130.0, 70.0, [255, 255, 255, 64]),
        (250.0, 610.0, 95.0, [205, 215, 255, 90]),
        (1110.0, 590.0, 190.0, [255, 205, 185, 90]),
    ] {
        oval(&mut p, x, y, r, r, &solid(rgba));
    }
    // A light behind the presenter.
    let centre = tiny_skia::Point::from_xy(HEAD_X, HEAD_Y + 20.0);
    let light = RadialGradient::new(
        centre,
        0.0,
        centre,
        380.0,
        vec![
            stop(0.0, [255, 255, 255, 150]),
            stop(1.0, [255, 255, 255, 0]),
        ],
        SpreadMode::Pad,
        Transform::identity(),
    )
    .context("the light")?;
    let light = Paint {
        shader: light,
        ..Paint::default()
    };
    oval(&mut p, centre.x, centre.y, 380.0, 380.0, &light);
    // Shoulders, the shadow under the chin (inside the shoulders), then the head, lit from the
    // upper left, and its cheeks.
    let shoulders = solid([92, 116, 220, 255]);
    oval(&mut p, HEAD_X, 720.0, 230.0, 270.0, &shoulders);
    let shadow = solid([78, 99, 204, 255]);
    oval(&mut p, HEAD_X, 492.0, 95.0, 22.0, &shadow);
    let lit = tiny_skia::Point::from_xy(HEAD_X - 45.0, HEAD_Y - 55.0);
    let skin = RadialGradient::new(
        lit,
        0.0,
        lit,
        HEAD_R * 1.6,
        vec![
            stop(0.0, [255, 221, 128, 255]),
            stop(1.0, [244, 178, 62, 255]),
        ],
        SpreadMode::Pad,
        Transform::identity(),
    )
    .context("the head")?;
    let skin = Paint {
        shader: skin,
        ..Paint::default()
    };
    oval(&mut p, HEAD_X, HEAD_Y, HEAD_R, HEAD_R, &skin);
    let cheek = solid([255, 140, 120, 110]);
    for side in [-1.0, 1.0] {
        let x = HEAD_X + side * 95.0;
        oval(&mut p, x, HEAD_Y + 50.0, 26.0, 26.0, &cheek);
    }
    label(&mut p)?;
    Ok(p)
}

/// "Sample recording" at the top centre, drawn by the engine's text renderer. Low enough that the
/// talking-head recipe's 1.15x punch-ins keep all of it, high enough to stay above the captions.
fn label(p: &mut Pixmap) -> Result<()> {
    let mut scratch = Project::new(
        "Sample recording",
        VideoKind::TalkingHeadLong,
        Canvas::new(WIDTH, HEIGHT),
    );
    ops::apply(
        &mut scratch,
        &Op::AddText {
            text: "Sample recording".into(),
            start: 0.0,
            duration: 1.0,
            preset: TextPreset::Label,
            position: Some(Point::new(0.5, 0.1)),
            style: Some(TextStyle {
                size: Some(0.03),
                color: Some(Color::rgb(46, 52, 74)),
                background: Some(Color::rgba(255, 255, 255, 230)),
                uppercase: Some(false),
                ..TextStyle::default()
            }),
            anim_in: Some(Anim::None),
            anim_out: Some(Anim::None),
            track: None,
        },
    )?;
    Graphics::new().draw(&scratch, 0.5, &mut p.as_mut());
    Ok(())
}

/// Draws what moves: the eyes, open by `eyes`, and the mouth, open by `open` (both 0 to 1).
fn face(p: &mut Pixmap, open: f32, eyes: f32) {
    let ink = solid([52, 40, 58, 255]);
    for side in [-1.0, 1.0] {
        let (x, y) = (HEAD_X + side * 56.0, HEAD_Y - 20.0);
        oval(p, x, y, 17.0, (24.0 * eyes).max(3.0), &ink);
        if eyes > 0.9 {
            oval(p, x + 6.0, y - 9.0, 6.0, 6.0, &solid([255, 255, 255, 255]));
        }
    }
    // The mouth runs from corner to corner `half` either side of (x, y). A quadratic from corner
    // to corner with its control `c` below them is the parabola y + c/2 * (1 - u^2), u from -1
    // to 1. The smile has control `smile`; the opening's lower edge has control `low`, which
    // drops it `open * gape` further at the middle.
    let (x, y, half, smile, gape) = (HEAD_X, HEAD_Y + 58.0, 46.0, 22.0, 46.0);
    let low = smile + 2.0 * open * gape;
    let lip = solid([110, 36, 52, 255]);
    if open > 0.02 {
        let mut opening = PathBuilder::new();
        opening.move_to(x - half, y);
        opening.quad_to(x, y + smile, x + half, y);
        opening.quad_to(x, y + low, x - half, y);
        opening.close();
        fill(p, opening, &lip);
    }
    if open > 0.15 {
        // The tongue: the lower edge between u = -k and k, closed by a flatter curve above it.
        let k = 0.62;
        let edge = y + low / 2.0 * (1.0 - k * k);
        let bottom = y + low / 2.0;
        let top = bottom - 0.45 * open * gape;
        let mut tongue = PathBuilder::new();
        tongue.move_to(x - k * half, edge);
        tongue.quad_to(x, 2.0 * bottom - edge, x + k * half, edge);
        tongue.quad_to(x, 2.0 * top - edge, x - k * half, edge);
        tongue.close();
        fill(p, tongue, &solid([242, 120, 128, 255]));
    }
    let mut line = PathBuilder::new();
    line.move_to(x - half, y);
    line.quad_to(x, y + smile, x + half, y);
    if let Some(line) = line.finish() {
        let stroke = Stroke {
            width: 7.0,
            line_cap: LineCap::Round,
            ..Stroke::default()
        };
        p.stroke_path(&line, &lip, &stroke, Transform::identity(), None);
    }
}

fn oval(p: &mut Pixmap, x: f32, y: f32, rx: f32, ry: f32, paint: &Paint) {
    if let Some(path) =
        Rect::from_xywh(x - rx, y - ry, 2.0 * rx, 2.0 * ry).and_then(PathBuilder::from_oval)
    {
        p.fill_path(&path, paint, FillRule::Winding, Transform::identity(), None);
    }
}

fn fill(p: &mut Pixmap, path: PathBuilder, paint: &Paint) {
    if let Some(path) = path.finish() {
        p.fill_path(&path, paint, FillRule::Winding, Transform::identity(), None);
    }
}

fn solid([r, g, b, a]: [u8; 4]) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color_rgba8(r, g, b, a);
    paint
}

fn stop(position: f32, [r, g, b, a]: [u8; 4]) -> GradientStop {
    GradientStop::new(position, tiny_skia::Color::from_rgba8(r, g, b, a))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::ItemBody;
    use crate::recipes::{EditRequest, edit};

    /// The script the voice reads.
    const SCRIPT: &str = "Hi! This is the sample recording for VeeCut Studio. \
        When you record yourself, you leave long pauses, like that one. \
        And sometimes you say a line twice. \
        And sometimes, you say a line twice. \
        VeeCut finds the pauses and the repeated takes, cuts them out, and adds captions that you can change. \
        Press Auto-edit, and watch what it does.";

    fn words() -> Transcript {
        bundled().expect("the bundled sample transcript parses")
    }

    /// A word without case or punctuation, which the transcriber chose and the check ignores.
    fn plain(word: &str) -> String {
        word.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    }

    #[test]
    fn bundled_words_are_the_script_in_time_with_the_pause_to_cut() {
        let t = words();
        let said: Vec<String> = t.words.iter().map(|w| plain(&w.text)).collect();
        let script: Vec<String> = SCRIPT.split_whitespace().map(plain).collect();
        assert_eq!(said, script);
        let mut last = 0.0;
        for w in &t.words {
            assert!(
                last <= w.start && w.start < w.end && w.end <= t.duration,
                "{w:?} after {last}"
            );
            last = w.end;
        }
        let second = t.words.iter().position(|w| w.text == "When").unwrap();
        let pause = t.words[second].start - t.words[second - 1].end;
        assert!(pause >= 2.0, "the first pause is only {pause} s");
    }

    /// A small video for `is_sample` to look at.
    fn clip(ffmpeg: &Path, out: &Path, seconds: f64, comment: Option<&str>) {
        let mut cmd = Command::new(ffmpeg);
        cmd.args(["-v", "error", "-f", "lavfi", "-i"])
            .arg(format!("color=size=64x36:duration={seconds}"))
            .args(["-f", "lavfi", "-i", "anullsrc=r=24000:cl=mono"])
            .args(["-shortest", "-pix_fmt", "yuv420p"]);
        if let Some(comment) = comment {
            cmd.arg("-metadata").arg(format!("comment={comment}"));
        }
        assert!(cmd.arg(out).status().unwrap().success());
    }

    #[test]
    fn a_file_named_like_the_sample_or_tagged_but_cut_is_not_the_sample() {
        let Ok(ffmpeg) = media::ffmpeg() else { return };
        let tmp = tempfile::tempdir().unwrap();
        let named = tmp.path().join(SAMPLE_NAME);
        clip(&ffmpeg, &named, words().duration, None);
        assert!(!is_sample(&named));
        let cut = tmp.path().join("cut.mp4");
        clip(&ffmpeg, &cut, 3.0, Some(TAG));
        assert!(!is_sample(&cut));
        assert!(!is_sample(&tmp.path().join("missing.mp4")));
    }

    /// The first-run path end to end: install, recognise a renamed copy, edit it. Run it with an
    /// empty `VEECUT_HOME` and no network to prove the edit needs neither.
    #[test]
    fn the_sample_installs_and_edits_with_its_own_words() {
        if media::ffmpeg().is_err() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(&tmp.path().join("ws")).unwrap();
        let sample = install(&ws, &mut |_| {}).unwrap();
        assert_eq!(sample, ws.inbox().join(SAMPLE_NAME));
        let info = media::probe(&sample).unwrap();
        assert_eq!((info.width, info.height, info.fps), (WIDTH, HEIGHT, 30.0));
        assert!(info.has_audio && (info.duration - words().duration).abs() < 0.1);
        let mut drew = false;
        assert_eq!(install(&ws, &mut |_| drew = true).unwrap(), sample);
        assert!(!drew, "a second install must not draw again");

        let copy = tmp.path().join("my take.mp4");
        std::fs::copy(&sample, &copy).unwrap();
        assert!(is_sample(&copy));
        let req = EditRequest {
            sources: vec![copy],
            render: false,
            ..EditRequest::new(VideoKind::TalkingHeadShort)
        };
        let report = edit(&ws, &req, &mut |_| {}, &mut |q| Ok(q.credits)).unwrap();
        let dir = &report.projects[0];
        let project = Project::load(&dir.join("project.json")).unwrap();
        let used = Transcript::load(&dir.join("transcript.json")).unwrap();
        assert_eq!(
            used,
            Transcript {
                asset: project.assets[0].id.clone(),
                ..words()
            }
        );

        let kept: Vec<(f64, f64)> = project
            .main()
            .items
            .iter()
            .filter_map(|item| match &item.body {
                ItemBody::Clip(c) => Some((c.src_in, c.src_in + item.duration * c.speed)),
                _ => None,
            })
            .collect();
        let plays = |t: f64| kept.iter().any(|&(a, b)| a <= t && t < b);
        let said = &used.words;
        let second = said.iter().position(|w| w.text == "When").unwrap();
        let pause = (said[second - 1].end + said[second].start) / 2.0;
        assert!(!plays(pause), "the pause stays: {kept:?}");
        let takes: Vec<f64> = said
            .iter()
            .filter(|w| w.text == "line")
            .map(|w| (w.start + w.end) / 2.0)
            .collect();
        assert!(!plays(takes[0]), "the first take stays: {kept:?}");
        assert!(plays(takes[1]), "the retake is cut: {kept:?}");

        // The detector does not see a drawn presenter. The sample's own box holds the eyes and
        // the mouth, so captions are placed clear of them and no review line says otherwise.
        let face = project.faces[&project.assets[0].id][0];
        let inside = |x: f32, y: f32| {
            (face.x..face.x + face.w).contains(&(x / WIDTH as f32))
                && (face.y..face.y + face.h).contains(&(y / HEIGHT as f32))
        };
        assert!(inside(HEAD_X - 56.0, HEAD_Y - 20.0) && inside(HEAD_X + 56.0, HEAD_Y - 20.0));
        assert!(inside(HEAD_X, HEAD_Y + 58.0));
        assert!(
            !report.review.iter().any(|line| line.contains("face")),
            "{:?}",
            report.review
        );
    }
}
