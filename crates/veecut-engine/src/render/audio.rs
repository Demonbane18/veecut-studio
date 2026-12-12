//! One ffmpeg `filter_complex`: trim, speed, fades, ducking, optional loudness.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, anyhow, bail};

use crate::media::{self, ffmpeg};
use crate::project::{AssetKind, AssetRole, Clip, Item, Project, TrackKind};
use crate::qa::Loudness;

use super::math::atempo_chain;

pub fn mix_audio(
    project: &Project,
    project_dir: &Path,
    out_wav: &Path,
    range: Option<(f64, f64)>,
    normalize: bool,
) -> Result<()> {
    let (start, end) = range_of(project, range)?;
    let dur = end - start;
    if let Some(parent) = out_wav.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    let clips = collect(project, project_dir, start, end)?;
    if clips.is_empty() {
        return write_silence(out_wav, dur);
    }
    if normalize {
        let tmp = tempfile::NamedTempFile::new().context("creating a temp wav for loudness")?;
        run_mix(&clips, tmp.path(), dur, project)?;
        let measured = measure(
            tmp.path(),
            project.audio.target_lufs,
            project.audio.true_peak_db,
        )?;
        apply_loudnorm(
            tmp.path(),
            out_wav,
            &measured,
            project.audio.target_lufs,
            project.audio.true_peak_db,
        )?;
        makeup_shortfall(
            out_wav,
            project.audio.target_lufs,
            project.audio.true_peak_db,
        )?;
    } else {
        run_mix(&clips, out_wav, dur, project)?;
    }
    Ok(())
}

/// A single-pass, peak-limited mix. Only a full mix with dated inputs is reusable.
/// The temporary output name is chosen after looking up the cache.
pub struct PreviewMix {
    pub key: Option<u64>,
    command: Command,
}

impl PreviewMix {
    pub fn command(mut self, out_wav: &Path) -> Command {
        self.command.arg(out_wav);
        self.command
    }
}

pub fn preview_mix(
    project: &Project,
    project_dir: &Path,
    range: Option<(f64, f64)>,
) -> Result<PreviewMix> {
    let (start, end) = range_of(project, range)?;
    let clips = collect(project, project_dir, start, end)?;
    let mut cmd = media::ffmpeg_command()?;
    cmd.arg("-y");
    if clips.is_empty() {
        cmd.args(["-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo"])
            .args(["-t", &format!("{:.6}", end - start)]);
    } else {
        for clip in &clips {
            cmd.arg("-ss")
                .arg(format!("{:.6}", clip.src_in.max(0.0)))
                .arg("-t")
                .arg(format!("{:.6}", clip.src_len))
                .arg("-i")
                .arg(&clip.path);
        }
        let graph = format!(
            "{};[out]alimiter=limit=0.5:level=0:latency=1[preview]",
            graph(
                &clips,
                end - start,
                project.audio.voice_cleanup,
                project.audio.duck_db
            )
        );
        cmd.args(["-filter_complex", &graph, "-map", "[preview]"]);
    }
    cmd.args(["-f", "wav", "-ar", "48000", "-ac", "2", "-c:a", "pcm_s16le"]);
    // Hash the actual inputs and filter graph, not a second list of project fields
    // that could drift from the mixer. Path arguments retain non-UTF-8 bytes.
    let key = if range.is_none() {
        let mut hash = DefaultHasher::new();
        for arg in cmd.get_args() {
            arg.hash(&mut hash);
        }
        clips
            .iter()
            .try_for_each(|clip| {
                clip.stamp?.hash(&mut hash);
                Some(())
            })
            .map(|()| hash.finish())
    } else {
        None
    };
    Ok(PreviewMix { key, command: cmd })
}

struct Aud {
    path: std::path::PathBuf,
    // ponytail: same-size replacements that also preserve mtime need a cache clear.
    stamp: Option<(u64, std::time::SystemTime)>,
    src_in: f64,
    src_len: f64,
    speed: f64,
    volume: f32,
    delay: f64,
    fade_in: f64,
    fade_out_st: f64,
    fade_out: f64,
    duck: bool,
    voice: bool,
}

fn range_of(project: &Project, range: Option<(f64, f64)>) -> Result<(f64, f64)> {
    let dur = project.duration();
    let (a, b) = range.unwrap_or((0.0, dur));
    if !a.is_finite() || !b.is_finite() || b <= a {
        bail!("audio range {a:.3}..{b:.3} is empty or not a number");
    }
    Ok((a.max(0.0), b))
}

fn collect(project: &Project, dir: &Path, start: f64, end: f64) -> Result<Vec<Aud>> {
    let mut out = Vec::new();
    for track in &project.tracks {
        if track.hidden || track.muted {
            continue;
        }
        if !matches!(track.kind, TrackKind::Main | TrackKind::Audio) {
            continue;
        }
        let main = track.kind == TrackKind::Main;
        for (i, item) in track.items.iter().enumerate() {
            let Some(clip) = item.clip() else { continue };
            if clip.muted || clip.volume <= 0.0 {
                continue;
            }
            let Some(asset) = project.asset(&clip.asset) else {
                bail!(
                    "clip {} uses asset {:?}, which the project does not have",
                    item.id,
                    clip.asset
                );
            };
            if asset.kind == AssetKind::Image
                || (asset.kind == AssetKind::Video && !asset.has_audio)
            {
                continue;
            }
            let hear_start = item.start.max(start);
            let hear_end = item.end().min(end);
            if hear_end - hear_start < 1e-4 {
                continue;
            }
            let local = hear_start - item.start;
            let hear_dur = hear_end - hear_start;
            // Narration and podcast mics live on audio tracks with role Voice. They are speech:
            // side-chain key and voice cleanup, never ducked.
            let voice = main || asset.role == AssetRole::Voice;
            let (overlap_in, overlap_out) = if main {
                overlaps(&track.items, i)
            } else {
                (0.0, 0.0)
            };
            let (fade_in, fade_out_st, fade_out) =
                window_fades(item, clip, local, hear_dur, overlap_in, overlap_out);
            let path = project.asset_path(dir, asset);
            let Some(file) = path.metadata().ok().filter(|m| m.is_file()) else {
                bail!(
                    "{} does not exist (asset {}). If it moved, `veecut relink` finds it.",
                    path.display(),
                    asset.id
                );
            };
            out.push(Aud {
                path,
                stamp: file.modified().ok().map(|mtime| (file.len(), mtime)),
                src_in: clip.src_in + local * clip.speed,
                src_len: (hear_dur * clip.speed).max(0.01),
                speed: clip.speed.max(0.01),
                volume: clip.volume,
                delay: hear_start - start,
                fade_in,
                fade_out_st,
                fade_out,
                duck: clip.duck && !voice,
                voice,
            });
        }
    }
    Ok(out)
}

fn overlaps(items: &[Item], i: usize) -> (f64, f64) {
    let item = &items[i];
    let inn = if i > 0 {
        (items[i - 1].end() - item.start).max(0.0)
    } else {
        0.0
    };
    let out = items
        .get(i + 1)
        .map(|n| (item.end() - n.start).max(0.0))
        .unwrap_or(0.0);
    (inn, out)
}

fn window_fades(
    item: &Item,
    clip: &Clip,
    local: f64,
    hear_dur: f64,
    overlap_in: f64,
    overlap_out: f64,
) -> (f64, f64, f64) {
    let fade_in_len = clip.fade_in.max(overlap_in);
    let fade_out_len = clip.fade_out.max(overlap_out);
    let in_d = (fade_in_len - local).clamp(0.0, hear_dur);
    if fade_out_len <= 1e-6 {
        return (in_d, 0.0, 0.0);
    }
    let out_start = item.duration - fade_out_len - local;
    if out_start >= hear_dur {
        (in_d, 0.0, 0.0)
    } else if out_start <= 0.0 {
        (in_d, 0.0, hear_dur.min(fade_out_len))
    } else {
        (in_d, out_start, (hear_dur - out_start).min(fade_out_len))
    }
}

fn run_mix(clips: &[Aud], out: &Path, dur: f64, project: &Project) -> Result<()> {
    let graph = graph(
        clips,
        dur,
        project.audio.voice_cleanup,
        project.audio.duck_db,
    );
    let mut cmd = media::ffmpeg_command()?;
    cmd.arg("-y");
    for c in clips {
        cmd.arg("-ss").arg(format!("{:.6}", c.src_in.max(0.0)));
        cmd.arg("-t").arg(format!("{:.6}", c.src_len));
        cmd.arg("-i").arg(&c.path);
    }
    cmd.args(["-filter_complex", &graph, "-map", "[out]"]);
    cmd.args(["-f", "wav", "-ar", "48000", "-ac", "2", "-c:a", "pcm_s16le"]);
    cmd.arg(out);
    media::run(&mut cmd).with_context(|| format!("mixing audio to {}", out.display()))?;
    Ok(())
}

fn graph(clips: &[Aud], dur: f64, cleanup: bool, duck_db: f32) -> String {
    let mut parts = Vec::new();
    let mut voice = Vec::new();
    let mut ducked = Vec::new();
    let mut dry = Vec::new();
    for (i, c) in clips.iter().enumerate() {
        let label = format!("[c{i}]");
        parts.push(clip_chain(i, c, &label));
        if c.voice {
            voice.push(label);
        } else if c.duck {
            ducked.push(label);
        } else {
            dry.push(label);
        }
    }
    let voice_l = mix_into(&mut parts, &voice, "voice");
    let voice_l = match voice_l {
        Some(v) if cleanup => {
            parts.push(format!("{v}highpass=f=80,afftdn=nr=8:nf=-45[vclean]"));
            Some("[vclean]".into())
        }
        other => other,
    };
    let duck_l = mix_into(&mut parts, &ducked, "duckbed");
    let dry_l = mix_into(&mut parts, &dry, "dry");
    let mut tails = Vec::new();
    if let (Some(d), Some(v)) = (&duck_l, &voice_l) {
        if duck_db > 0.1 {
            parts.push(format!("{v}asplit=2[vout][sc]"));
            let ratio = (duck_db as f64 / 2.0).clamp(1.5, 20.0);
            parts.push(format!(
                "{d}[sc]sidechaincompress=threshold=0.02:ratio={ratio:.2}:attack=15:release=280:makeup=1[dout]"
            ));
            tails.push("[vout]".into());
            tails.push("[dout]".into());
        } else {
            tails.push(v.clone());
            tails.push(d.clone());
        }
    } else {
        if let Some(v) = &voice_l {
            tails.push(v.clone());
        }
        if let Some(d) = &duck_l {
            tails.push(d.clone());
        }
    }
    if let Some(y) = dry_l {
        tails.push(y);
    }
    let mixed = mix_into(&mut parts, &tails, "mix").unwrap_or_else(|| "[c0]".into());
    parts.push(format!(
        "{mixed}apad,atrim=start=0:end={dur:.6},asetpts=PTS-STARTPTS[out]"
    ));
    parts.join(";")
}

fn mix_into(parts: &mut Vec<String>, labels: &[String], name: &str) -> Option<String> {
    match labels.len() {
        0 => None,
        1 => Some(labels[0].clone()),
        n => {
            let out = format!("[{name}]");
            parts.push(format!(
                "{}amix=inputs={n}:normalize=0:duration=longest:dropout_transition=0{out}",
                labels.join("")
            ));
            Some(out)
        }
    }
}

fn clip_chain(i: usize, c: &Aud, label: &str) -> String {
    let mut chain = vec![format!(
        "[{i}:{}]aformat=sample_rates=48000:channel_layouts=stereo",
        media::SOUND
    )];
    for t in atempo_chain(c.speed) {
        chain.push(format!("atempo={t:.6}"));
    }
    chain.push(format!("volume={:.6}", c.volume.max(0.0)));
    if c.fade_in > 1e-4 {
        chain.push(format!("afade=t=in:st=0:d={:.6}", c.fade_in));
    }
    if c.fade_out > 1e-4 {
        chain.push(format!(
            "afade=t=out:st={:.6}:d={:.6}",
            c.fade_out_st.max(0.0),
            c.fade_out
        ));
    }
    let ms = (c.delay * 1000.0).round().max(0.0) as i64;
    if ms > 0 {
        chain.push(format!("adelay=delays={ms}:all=1"));
    }
    chain.push("asetpts=PTS-STARTPTS".into());
    format!("{}{label}", chain.join(","))
}

struct Measured {
    i: f64,
    tp: f64,
    lra: f64,
    thresh: f64,
    offset: f64,
}

impl Measured {
    /// False when there was too little sound to measure: under 0.4 s (one gating block)
    /// loudnorm reports -inf and then refuses that number as input.
    fn measured(&self) -> bool {
        [self.i, self.tp, self.lra, self.thresh, self.offset]
            .iter()
            .all(|v| v.is_finite())
    }
}

fn measure(path: &Path, target: f32, tp: f32) -> Result<Measured> {
    let mut cmd = Command::new(ffmpeg()?);
    cmd.args(["-hide_banner", "-nostdin", "-i"]).arg(path);
    cmd.arg("-af").arg(format!(
        "loudnorm=I={target}:TP={tp}:LRA=11:print_format=json"
    ));
    cmd.args(["-f", "null", "-"]);
    let out = cmd
        .output()
        .with_context(|| format!("measuring loudness of {}", path.display()))?;
    let err = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() {
        bail!(
            "measuring loudness of {} failed: {}",
            path.display(),
            tail(&err)
        );
    }
    parse_measured(&err)
}

fn parse_measured(err: &str) -> Result<Measured> {
    let start = err
        .find('{')
        .ok_or_else(|| anyhow!("loudnorm did not print measurements"))?;
    let end = err
        .rfind('}')
        .ok_or_else(|| anyhow!("loudnorm measurements were cut off"))?;
    let json: serde_json::Value = serde_json::from_str(&err[start..=end])
        .context("loudnorm measurements were not valid JSON")?;
    let num = |k: &str| -> Result<f64> {
        json.get(k)
            .and_then(|v| {
                v.as_str()
                    .and_then(|s| s.parse().ok())
                    .or_else(|| v.as_f64())
            })
            .ok_or_else(|| anyhow!("loudnorm did not report {k}"))
    };
    Ok(Measured {
        i: num("input_i")?,
        tp: num("input_tp")?,
        lra: num("input_lra")?,
        thresh: num("input_thresh")?,
        offset: num("target_offset").unwrap_or(0.0),
    })
}

fn apply_loudnorm(src: &Path, dst: &Path, m: &Measured, target: f32, tp: f32) -> Result<()> {
    // AAC reconstructs transients above the PCM peak. Leave 1 dB under the ceiling, and
    // compress when a straight gain cannot hit both loudness and that safer peak.
    let safe_tp = tp - 1.0;
    let linear = linear_fits(m.i, m.tp, target, safe_tp);
    let loud_tp = if linear { tp } else { safe_tp }.clamp(-9.0, -0.1);
    // Unmeasured: leave the level as it is and keep the true-peak limit.
    let filter = if m.measured() {
        format!(
            "loudnorm=I={target}:TP={loud_tp}:LRA=11:measured_I={}:measured_TP={}:measured_LRA={}:measured_thresh={}:offset={}:linear={},{}",
            m.i,
            m.tp,
            m.lra,
            m.thresh,
            m.offset,
            if linear { "true" } else { "false" },
            limiter_chain(safe_tp)
        )
    } else {
        limiter_chain(safe_tp)
    };
    let mut cmd = media::ffmpeg_command()?;
    cmd.args(["-y", "-i"]).arg(src);
    cmd.args([
        "-af",
        &filter,
        "-f",
        "wav",
        "-ar",
        "48000",
        "-ac",
        "2",
        "-c:a",
        "pcm_s16le",
    ]);
    cmd.arg(dst);
    media::run(&mut cmd).with_context(|| format!("normalizing loudness to {}", dst.display()))?;
    Ok(())
}

/// Gain that moves loudness toward `target_i` without crossing `ceiling`.
/// Zero when the file is already within 0.4 LU, or when the peak has no room.
fn makeup_db(measured_i: f64, measured_tp: f64, target_i: f32, ceiling: f32) -> f64 {
    let gap = target_i as f64 - measured_i;
    if gap <= 0.4 {
        return 0.0;
    }
    // 0.4 dB under the ceiling so the encode is not sitting on the limit.
    let room = (ceiling as f64 - 0.4) - measured_tp;
    if room < 0.15 {
        return 0.0;
    }
    gap.min(room)
}

fn makeup_shortfall(wav: &Path, target: f32, ceiling: f32) -> Result<()> {
    let m = measure_wav(wav, target, ceiling)?;
    if !m.measured() {
        // Too little sound to measure (see `Measured::measured`): the level stays as it is.
        return Ok(());
    }
    let gain = makeup_db(m.i, m.tp, target, ceiling);
    if gain < 0.15 {
        return Ok(());
    }
    let tmp = tempfile::NamedTempFile::new().context("creating a temp wav for makeup gain")?;
    let mut cmd = media::ffmpeg_command()?;
    cmd.args(["-y", "-f", "wav", "-i"]).arg(wav);
    cmd.args([
        "-af",
        &format!("volume={gain:.3}dB"),
        "-f",
        "wav",
        "-ar",
        "48000",
        "-ac",
        "2",
    ]);
    cmd.arg(tmp.path());
    media::run(&mut cmd).with_context(|| format!("raising {} by {gain:.1} dB", wav.display()))?;
    std::fs::copy(tmp.path(), wav).with_context(|| format!("replacing {}", wav.display()))?;
    Ok(())
}

fn measure_wav(path: &Path, target: f32, tp: f32) -> Result<Measured> {
    let mut cmd = Command::new(ffmpeg()?);
    cmd.args(["-hide_banner", "-nostdin", "-f", "wav", "-i"])
        .arg(path);
    cmd.arg("-af").arg(format!(
        "loudnorm=I={target}:TP={tp}:LRA=11:print_format=json"
    ));
    cmd.args(["-f", "null", "-"]);
    let out = cmd
        .output()
        .with_context(|| format!("measuring loudness of {}", path.display()))?;
    let err = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() {
        bail!(
            "measuring loudness of {} failed: {}",
            path.display(),
            tail(&err)
        );
    }
    parse_measured(&err)
}
fn linear_fits(measured_i: f64, measured_tp: f64, target_i: f32, safe_tp: f32) -> bool {
    let predicted = measured_tp + (target_i as f64 - measured_i);
    predicted <= safe_tp as f64 + 0.05
}

fn limiter_chain(limit_db: f32) -> String {
    let limit = 10f64.powf(limit_db as f64 / 20.0).clamp(0.0625, 1.0);
    format!(
        "aresample=192000,alimiter=limit={limit:.6}:attack=1:release=50:level=disabled:latency=true,aresample=48000"
    )
}

/// If AAC pushed the file over `ceiling_db`, limit the mix lower and remux until it fits.
/// Returns the finished file's loudness, or None when it could not be measured.
pub(crate) fn fit_true_peak(mp4: &Path, wav: &Path, ceiling_db: f32) -> Result<Option<Loudness>> {
    let mut limit_db = ceiling_db - 1.0;
    for _ in 0..3 {
        let measured = file_loudness(mp4);
        let Some(tp) = measured.and_then(|l| l.true_peak_db) else {
            return Ok(measured);
        };
        if tp <= ceiling_db + 0.05 {
            return Ok(measured);
        }
        limit_db -= (tp - ceiling_db) + 0.5;
        remux_limited(mp4, wav, limit_db)?;
    }
    let measured = file_loudness(mp4);
    if let Some(tp) = measured.and_then(|l| l.true_peak_db)
        && tp > ceiling_db + 0.1
    {
        bail!("exported audio true peak is {tp:.1} dBTP, above the {ceiling_db:.1} dBTP ceiling");
    }
    Ok(measured)
}

/// Audio only. A failed measurement leaves the peak unknown, as it did inside `qa::check`.
fn file_loudness(path: &Path) -> Option<Loudness> {
    crate::qa::loudness(path).ok()
}

fn remux_limited(mp4: &Path, wav: &Path, limit_db: f32) -> Result<()> {
    let tmp = tempfile::Builder::new()
        .suffix(".mp4")
        .tempfile()
        .context("creating a temp file to remux limited audio")?;
    let filter = format!("[1:a]{}[a]", limiter_chain(limit_db));
    let mut cmd = media::ffmpeg_command()?;
    cmd.args(["-y", "-i"])
        .arg(mp4)
        .args(["-f", "wav", "-i"])
        .arg(wav);
    cmd.args([
        "-filter_complex",
        &filter,
        "-map",
        "0:v:0",
        "-map",
        "[a]",
        "-c:v",
        "copy",
        "-c:a",
        "aac",
        "-b:a",
        "192k",
        "-movflags",
        "+faststart",
    ]);
    cmd.arg(tmp.path());
    media::run(&mut cmd)
        .with_context(|| format!("remuxing {} under {limit_db:.1} dBTP", mp4.display()))?;
    std::fs::copy(tmp.path(), mp4).with_context(|| format!("replacing {}", mp4.display()))?;
    Ok(())
}

fn write_silence(path: &Path, seconds: f64) -> Result<()> {
    let samples_f = seconds.max(0.0) * 48_000.0;
    if samples_f > u32::MAX as f64 / 4.0 {
        bail!("silence longer than about 6 hours does not fit in a standard WAV");
    }
    let samples = samples_f.round() as u32;
    let data_len = samples.saturating_mul(4);
    let mut hdr = Vec::with_capacity(44);
    hdr.extend_from_slice(b"RIFF");
    hdr.extend_from_slice(&(36 + data_len).to_le_bytes());
    hdr.extend_from_slice(b"WAVEfmt ");
    hdr.extend_from_slice(&16u32.to_le_bytes());
    hdr.extend_from_slice(&1u16.to_le_bytes());
    hdr.extend_from_slice(&2u16.to_le_bytes());
    hdr.extend_from_slice(&48_000u32.to_le_bytes());
    hdr.extend_from_slice(&(48_000u32 * 4).to_le_bytes());
    hdr.extend_from_slice(&4u16.to_le_bytes());
    hdr.extend_from_slice(&16u16.to_le_bytes());
    hdr.extend_from_slice(b"data");
    hdr.extend_from_slice(&data_len.to_le_bytes());
    let mut f =
        std::fs::File::create(path).with_context(|| format!("creating {}", path.display()))?;
    use std::io::Write;
    f.write_all(&hdr)?;
    let zeros = [0u8; 8192];
    let mut left = data_len as usize;
    while left > 0 {
        let n = left.min(zeros.len());
        f.write_all(&zeros[..n])?;
        left -= n;
    }
    Ok(())
}

fn tail(s: &str) -> String {
    s.lines()
        .rev()
        .take(8)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::{linear_fits, makeup_db};

    #[test]
    fn linear_gain_fits_only_when_the_peak_stays_under_the_ceiling() {
        // -10 LUFS at -1 dBTP, pulled down to -14, lands at -5. Under a -2 ceiling.
        assert!(linear_fits(-10.0, -1.0, -14.0, -2.0));
        // -20 LUFS at -1 dBTP, pushed up to -14, lands at +5. Linear cannot do both.
        assert!(!linear_fits(-20.0, -1.0, -14.0, -2.0));
    }

    #[test]
    fn makeup_uses_unused_peak_room_and_leaves_speech() {
        // Vlog: -15.8 LUFS, -3.9 dBTP, ceiling -1. 1.8 dB of gain still fits.
        let gain = makeup_db(-15.8, -3.9, -14.0, -1.0);
        assert!((gain - 1.8).abs() < 0.05, "{gain}");
        // Speech already on target. Do not touch it.
        assert_eq!(makeup_db(-14.1, -3.2, -14.0, -1.0), 0.0);
        // Peak already against the ceiling. Stay quieter.
        assert_eq!(makeup_db(-18.0, -1.2, -14.0, -1.0), 0.0);
    }

    #[test]
    fn fit_true_peak_lowers_a_hot_aac_file() {
        if crate::media::ffmpeg().is_err() {
            return;
        }
        let dir = std::path::Path::new("/tmp/veecut-fixtures");
        let _ = std::fs::create_dir_all(dir);
        let wav = dir.join("hot-fit.wav");
        let mp4 = dir.join("hot-fit.mp4");
        let mut cmd = crate::media::ffmpeg_command().unwrap();
        cmd.args([
            "-y",
            "-f",
            "lavfi",
            "-i",
            "aevalsrc=0.99*sin(2*PI*1000*t):s=48000:d=3",
            "-f",
            "wav",
            "-ar",
            "48000",
            "-ac",
            "2",
        ]);
        cmd.arg(&wav);
        crate::media::run(&mut cmd).unwrap();
        let mut cmd = crate::media::ffmpeg_command().unwrap();
        cmd.args([
            "-y",
            "-f",
            "lavfi",
            "-i",
            "color=c=black:s=320x180:r=30:d=4",
            "-f",
            "wav",
            "-i",
        ]);
        cmd.arg(&wav);
        cmd.args([
            "-c:v",
            "libx264",
            "-preset",
            "veryfast",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-b:a",
            "192k",
            "-shortest",
        ]);
        cmd.arg(&mp4);
        crate::media::run(&mut cmd).unwrap();
        let before = crate::qa::check(&mp4).unwrap().true_peak_db.unwrap();
        let ceiling = before - 1.5;
        let measured = super::fit_true_peak(&mp4, &wav, ceiling).unwrap();
        let after = crate::qa::check(&mp4).unwrap();
        // The audio-only measurement is the full check's, so a caller can reuse it.
        assert!(measured.is_some());
        assert_eq!(crate::qa::check_with(&mp4, measured).unwrap(), after);
        println!(
            "hot file before {before:.1} dBTP, ceiling {ceiling:.1}, after {:?} lufs {:?}",
            after.true_peak_db, after.integrated_lufs
        );
        assert!(
            after.true_peak_db.unwrap() <= ceiling + 0.05,
            "{:?}",
            after.true_peak_db
        );
    }

    /// Under 0.4 s of sound (a short clip, or `render --range 0.5-0.8`) loudness cannot be
    /// measured: the mix keeps its level and only the true-peak limit applies.
    #[test]
    fn a_mix_too_short_to_measure_keeps_its_level_under_the_peak_limit() {
        use crate::project::{
            Asset, AssetKind, AssetRole, Canvas, Clip, Item, ItemBody, Project, VideoKind,
        };
        if crate::media::ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        // 0.15 s near full scale, then 0.15 s at -20 dBFS.
        let tone = dir.path().join("tone.wav");
        let wave = "if(lt(t\\,0.15)\\,0.99\\,0.1)*sin(2*PI*440*t)";
        let mut cmd = crate::media::ffmpeg_command().unwrap();
        cmd.args(["-y", "-f", "lavfi", "-i"])
            .arg(format!("aevalsrc={wave}|{wave}:s=48000:d=0.3"))
            .arg(&tone);
        crate::media::run(&mut cmd).unwrap();
        let mut p = Project::new("short", VideoKind::Vlog, Canvas::vertical());
        p.assets.push(Asset {
            id: "tone".into(),
            path: tone,
            kind: AssetKind::Audio,
            role: AssetRole::Music,
            duration: 0.3,
            width: 0,
            height: 0,
            fps: 0.0,
            has_audio: true,
        });
        let music = p.tracks.iter_mut().find(|t| t.id == "music").unwrap();
        let clip = Item::new("m", 0.0, 0.3, ItemBody::Clip(Clip::new("tone", 0.0)));
        music.items.push(clip);
        let out = dir.path().join("mix.wav");
        super::mix_audio(&p, dir.path(), &out, None, true).unwrap();
        let wav: Vec<f32> = hound::WavReader::open(&out)
            .unwrap()
            .samples::<i16>()
            .map(|s| f32::from(s.unwrap()) / 32768.0)
            .collect();
        let seconds = wav.len() as f64 / 96_000.0;
        assert!((seconds - 0.3).abs() < 0.005, "{seconds} s");
        let db = |s: &[f32]| 20.0 * s.iter().fold(0f32, |m, v| m.max(v.abs())).log10();
        // The last 0.1 s of stereo keeps its -20 dBFS; the loud start is limited.
        let (peak, quiet) = (db(&wav), db(&wav[wav.len() - 9_600..]));
        assert!(peak <= -1.9, "peak {peak:.2} dBFS");
        assert!((quiet + 20.0).abs() < 0.5, "quiet end {quiet:.2} dBFS");
    }
}

#[cfg(test)]
mod preview_tests {
    use super::*;
    use crate::project::{Asset, Canvas, ItemBody, VideoKind};

    #[test]
    fn preview_reuses_only_the_same_sound_and_source_revision() {
        if media::ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sound.wav");
        write_silence(&path, 1.0).unwrap();
        let mut project = Project::new("preview", VideoKind::Vlog, Canvas::vertical());
        project.assets.push(Asset {
            id: "mic".into(),
            path: path.clone(),
            kind: AssetKind::Audio,
            role: AssetRole::Voice,
            duration: 1.0,
            width: 0,
            height: 0,
            fps: 0.0,
            has_audio: true,
        });
        let track = project.tracks.iter().position(|t| t.id == "music").unwrap();
        project.tracks[track].items.push(Item::new(
            "line",
            0.0,
            1.0,
            ItemBody::Clip(Clip::new("mic", 0.0)),
        ));
        let key = |p: &Project| preview_mix(p, dir.path(), None).unwrap().key.unwrap();
        let original = key(&project);
        project.look.brightness = 0.25;
        project.canvas = Canvas::square();
        project.name.push_str(" revised");
        assert_eq!(key(&project), original);
        project.audio.voice_cleanup = !project.audio.voice_cleanup;
        assert_ne!(key(&project), original);
        project.audio.voice_cleanup = !project.audio.voice_cleanup;
        project.tracks[track].muted = true;
        assert_ne!(key(&project), original);
        project.tracks[track].muted = false;
        let ItemBody::Clip(clip) = &mut project.tracks[track].items[0].body else {
            unreachable!()
        };
        clip.volume = 0.25;
        let quieter = key(&project);
        assert_ne!(quieter, original);
        let file = std::fs::File::options().write(true).open(&path).unwrap();
        let modified = file.metadata().unwrap().modified().unwrap();
        file.set_modified(modified - std::time::Duration::from_secs(10))
            .unwrap();
        assert_ne!(key(&project), quieter);
        file.set_modified(modified).unwrap();
        assert_eq!(key(&project), quieter);
        file.set_len(512).unwrap();
        file.set_modified(modified).unwrap();
        assert_ne!(key(&project), quieter);
    }

    #[test]
    fn preview_mix_limits_hot_audio_without_boosting_quiet_audio() {
        if media::ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let tone = dir.path().join("tone.wav");
        let wave = "if(lt(t\\,0.5)\\,0.99\\,0.025)*sin(2*PI*440*t)";
        let mut cmd = media::ffmpeg_command().unwrap();
        cmd.args(["-y", "-f", "lavfi", "-i"])
            .arg(format!("aevalsrc={wave}|{wave}:s=48000:d=1"))
            .arg(&tone);
        media::run(&mut cmd).unwrap();
        let mut project = Project::new("preview", VideoKind::Vlog, Canvas::vertical());
        project.assets.push(Asset {
            id: "tone".into(),
            path: tone,
            kind: AssetKind::Audio,
            role: AssetRole::Music,
            duration: 1.0,
            width: 0,
            height: 0,
            fps: 0.0,
            has_audio: true,
        });
        let mut clip = Clip::new("tone", 0.0);
        clip.volume = 4.0;
        project
            .tracks
            .iter_mut()
            .find(|t| t.id == "music")
            .unwrap()
            .items
            .push(Item::new("music", 0.0, 1.0, ItemBody::Clip(clip)));
        let output = dir.path().join("preview.wav");
        media::run(
            &mut preview_mix(&project, dir.path(), None)
                .unwrap()
                .command(&output),
        )
        .unwrap();
        let samples: Vec<f32> = hound::WavReader::open(&output)
            .unwrap()
            .samples::<i16>()
            .map(|sample| f32::from(sample.unwrap()) / 32768.0)
            .collect();
        assert_eq!(samples.len(), 96_000);
        let peak = |s: &[f32]| s.iter().copied().map(f32::abs).fold(0.0, f32::max);
        assert!(peak(&samples) <= 0.501, "preview must stay below -6 dBFS");
        assert!((peak(&samples[86_400..]) - 0.1).abs() < 0.001);

        // An audition late in the clip must start on the quiet half and stop at its out point.
        let line = preview_mix(&project, dir.path(), Some((0.6, 0.85))).unwrap();
        assert!(line.key.is_none());
        media::run(&mut line.command(&output)).unwrap();
        let window: Vec<_> = hound::WavReader::open(&output)
            .unwrap()
            .samples::<i16>()
            .map(|s| f32::from(s.unwrap()) / 32768.0)
            .collect();
        assert_eq!(window.len(), 24_000);
        assert!((peak(&window) - 0.1).abs() < 0.001);
    }
}
