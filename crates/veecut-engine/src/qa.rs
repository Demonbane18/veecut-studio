//! Checks a rendered file: size, length, loudness, black frames; `check_words` checks its words.

mod words;

pub(crate) use words::norm as spoken_words;
pub use words::{WordIssue, WordsReport, check_words};

use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::media::{self, ffmpeg};

/// One stretch of near-black picture.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BlackSegment {
    pub start: f64,
    pub end: f64,
}

/// What `check` found. Problems are plain sentences; a readable file is still `Ok`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QaReport {
    pub duration: f64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub has_audio: bool,
    pub integrated_lufs: Option<f32>,
    pub true_peak_db: Option<f32>,
    pub black_segments: Vec<BlackSegment>,
    pub problems: Vec<String>,
}

/// A file's loudness as `ebur128=peak=true` measures it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Loudness {
    pub integrated_lufs: Option<f32>,
    pub true_peak_db: Option<f32>,
}

/// Probes `path`, then measures loudness (`ebur128=peak=true`) and black stretches (`blackdetect`).
pub fn check(path: &Path) -> Result<QaReport> {
    check_with(path, None)
}

/// [`check`] reusing `loudness` already measured on this same file (export reports it), so only
/// the picture is decoded again. The report is the one [`check`] gives.
pub fn check_with(path: &Path, loudness: Option<Loudness>) -> Result<QaReport> {
    if !path.is_file() {
        bail!("{} does not exist", path.display());
    }
    let info = media::probe(path).with_context(|| format!("checking {}", path.display()))?;
    let mut report = QaReport {
        duration: info.duration,
        width: info.width,
        height: info.height,
        fps: info.fps,
        has_audio: info.has_audio,
        integrated_lufs: None,
        true_peak_db: None,
        black_segments: Vec::new(),
        problems: Vec::new(),
    };
    if !info.has_video {
        report.problems.push("the file has no picture".into());
    }
    if !info.has_audio {
        report.problems.push("the file has no audio".into());
    }
    if info.duration <= 0.0 {
        report.problems.push("the file has no duration".into());
    }
    if info.width % 2 == 1 || info.height % 2 == 1 {
        report.problems.push(format!(
            "size is {}x{}, and H.264 needs an even width and height",
            info.width, info.height
        ));
    }
    let analyzed = match loudness {
        Some(loudness) => analyze(path, true, false).map(|read| Read { loudness, ..read }),
        None => analyze(path, true, info.has_audio),
    };
    let mut flashes = Vec::new();
    match analyzed {
        Ok(read) => {
            report.integrated_lufs = read.loudness.integrated_lufs;
            report.true_peak_db = read.loudness.true_peak_db;
            report.black_segments = read.black;
            flashes = read.flashes;
        }
        Err(e) => report
            .problems
            .push(format!("could not measure loudness or black frames: {e:#}")),
    }
    if let Some(tp) = report.true_peak_db
        && tp > -1.0
    {
        report
            .problems
            .push(format!("true peak is {tp:.1} dB, above -1 dBTP"));
    }
    if let Some(lufs) = report.integrated_lufs
        && (lufs - -14.0).abs() > 1.0
    {
        let sound = if lufs < -14.0 { TOO_QUIET } else { TOO_LOUD };
        report.problems.push(sound.into());
    }
    for at in flashes {
        let at = crate::actions::clock(at);
        report
            .problems
            .push(format!("the picture flashes black at {at}"));
    }
    for seg in &report.black_segments {
        let d = seg.end - seg.start;
        if d >= 0.4 {
            report.problems.push(format!(
                "black from {:.2}s to {:.2}s ({:.2}s)",
                seg.start, seg.end, d
            ));
        }
    }
    Ok(report)
}

/// More than 1 LU from -14 LUFS, which is what most apps play a video at.
pub const TOO_QUIET: &str = "the video is a little quiet";
pub const TOO_LOUD: &str = "the video is a little loud, so apps turn it down";

/// Measures only the sound, without decoding the picture.
pub fn loudness(path: &Path) -> Result<Loudness> {
    analyze(path, false, true).map(|read| read.loudness)
}

/// Black stretches, then black of any length also with words on it, then hard changes.
const LOOKS: &str =
    "blackdetect=d=0.1:pix_th=0.10,blackdetect=d=0.001:pic_th=0.90:pix_th=0.10,scdet=t=10";

/// The picture and the sound of a file as ffmpeg reads them.
struct Read {
    loudness: Loudness,
    black: Vec<BlackSegment>,
    /// Seconds at which the picture flashes black.
    flashes: Vec<f64>,
}

fn analyze(path: &Path, picture: bool, audio: bool) -> Result<Read> {
    let mut cmd = Command::new(ffmpeg()?);
    cmd.args(["-hide_banner", "-nostdin", "-i"]).arg(path);
    // The streams `media::probe` describes; `?` because a file may lack either.
    if picture {
        let map = format!("0:{}?", media::PICTURE);
        cmd.args(["-map", &map, "-vf", LOOKS]);
    }
    if audio {
        let map = format!("0:{}?", media::SOUND);
        cmd.args(["-map", &map, "-af", "ebur128=peak=true"]);
    }
    cmd.args(["-f", "null", "-"]);
    let out = cmd
        .output()
        .with_context(|| format!("analyzing {}", path.display()))?;
    let err = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() {
        bail!("{}", tail(&err));
    }
    let loudness = Loudness {
        integrated_lufs: section_value(&err, "Integrated loudness:", "I:"),
        true_peak_db: section_value(&err, "True peak:", "Peak:"),
    };
    let [black, with_words] = black_segments(&err);
    Ok(Read {
        loudness,
        black,
        flashes: flashes(&err, with_words),
    })
}

/// When the picture is `black` for a moment between two pictures. A dip to black goes there and comes
/// back gently; a mistake has a hard edge, which `text` says.
fn flashes(text: &str, black: Vec<BlackSegment>) -> Vec<f64> {
    /// With more seconds of black than this, it is what the video looks like: words on black.
    const MOSTLY: f64 = 4.0;
    let hard: Vec<f64> = (text.lines())
        .filter_map(|line| field(line, "lavfi.scd.time:"))
        .collect();
    let sudden = |at: f64| hard.iter().any(|change| (change - at).abs() < 0.02);
    let dark: f64 = black.iter().map(|dark| dark.end - dark.start).sum();
    if dark > MOSTLY {
        return Vec::new();
    }
    let short = |dark: &BlackSegment| dark.end - dark.start < 0.4;
    (black.into_iter().filter(short))
        .filter(|dark| sudden(dark.start) || sudden(dark.end))
        .map(|dark| dark.start)
        .collect()
}

pub(crate) fn section_value(text: &str, section: &str, prefix: &str) -> Option<f32> {
    let rest = text.split(section).nth(1)?;
    let end = rest.find("\n\n").unwrap_or(rest.len().min(400));
    for line in rest[..end].lines() {
        let t = line.trim();
        let Some(v) = t.strip_prefix(prefix) else {
            continue;
        };
        return first_f32(v);
    }
    None
}

/// What the two `blackdetect`s of [`LOOKS`] found: only black, and black that may have words on it.
/// Some versions of ffmpeg log both under one name. But whatever the first one finds the second one
/// finds too, so the one with less black is the first.
fn black_segments(text: &str) -> [Vec<BlackSegment>; 2] {
    let mut found: Vec<(&str, Vec<BlackSegment>)> = Vec::new();
    for line in text.lines() {
        let Some((who, _)) = line.split_once(']').filter(|(who, _)| who.starts_with('[')) else {
            continue;
        };
        let (Some(start), Some(end)) = (field(line, "black_start:"), field(line, "black_end:"))
        else {
            continue;
        };
        let segment = BlackSegment { start, end };
        match found.iter_mut().find(|(known, _)| *known == who) {
            Some((_, segments)) => segments.push(segment),
            None => found.push((who, vec![segment])),
        }
    }
    let dark =
        |segments: &[BlackSegment]| -> f64 { segments.iter().map(|s| s.end - s.start).sum() };
    found.sort_by(|a, b| dark(&b.1).total_cmp(&dark(&a.1)));
    let mut found = found.into_iter().map(|(_, segments)| segments);
    let with_words = found.next().unwrap_or_default();
    [found.next().unwrap_or_default(), with_words]
}

fn field(line: &str, key: &str) -> Option<f64> {
    let v = line.split(key).nth(1)?;
    first_f32(v).map(|n| n as f64)
}

fn first_f32(s: &str) -> Option<f32> {
    let num: String = s
        .trim()
        .chars()
        .skip_while(|c| c.is_whitespace())
        .take_while(|c| c.is_ascii_digit() || *c == '-' || *c == '+' || *c == '.')
        .collect();
    num.parse().ok()
}

pub(crate) fn tail(s: &str) -> String {
    let lines: Vec<&str> = s.lines().rev().take(6).collect();
    lines.into_iter().rev().collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn black_is_read_whatever_ffmpeg_calls_its_filters() {
        // 9.0 numbers them, and 8.0 has one name for both.
        for [strict, loose] in [
            ["Parsed_blackdetect_0 @ 0x1", "Parsed_blackdetect_1 @ 0x2"],
            ["blackdetect @ 0x55d0c1", "blackdetect @ 0x55d0f2"],
        ] {
            let line = |who: &str, from: f64, to: f64| {
                let long = to - from;
                format!("[{who}] black_start:{from} black_end:{to} black_duration:{long}\n")
            };
            let flash = line(loose, 1.0, 1.033);
            let [black, with_words] = black_segments(&flash);
            assert!(black.is_empty() && with_words.len() == 1);
            let text = flash + &line(strict, 2.0, 3.0) + &line(loose, 2.0, 3.0);
            let [black, with_words] = black_segments(&text);
            assert_eq!((black.len(), with_words.len()), (1, 2));
            assert_eq!(black[0].start, 2.0);
        }
    }

    #[test]
    fn a_black_frame_between_two_pictures_is_found_and_a_dip_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let film = |name: &str, black: &str| {
            let file = dir.path().join(name);
            let mut cmd = media::ffmpeg_command().unwrap();
            cmd.args(["-f", "lavfi", "-i", "color=c=gray:s=160x90:r=30:d=2"]);
            cmd.args(["-vf", black, "-pix_fmt", "yuv420p"]);
            media::run(cmd.arg(&file)).unwrap();
            check(&file).unwrap().problems.join("\n")
        };
        let flash = film("flash.mp4", "drawbox=c=black:t=fill:enable='eq(n,30)'");
        assert!(flash.contains("flashes black at 0:01"), "{flash}");
        let dip = film(
            "dip.mp4",
            "fade=out:st=0.7:d=0.3:enable='lt(t,1)',fade=in:st=1:d=0.3:enable='gte(t,1)'",
        );
        assert!(!dip.contains("black"), "{dip}");
    }
}
