//! ffmpeg `filter_complex` runs: trim, speed, fades, ducking, optional loudness. Edits with
//! hundreds of clips mix in batches first (see [`runs`]).

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, anyhow, bail};

use crate::media::{self, ffmpeg};
use crate::project::{AssetKind, AssetRole, AudioMix, Clip, Item, Project, TrackKind, VoiceFx};
use crate::qa::Loudness;
use crate::sound::{clean, voice};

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
    let mut clips = collect(project, project_dir, start, end)?;
    if clips.is_empty() {
        return write_silence(out_wav, dur);
    }
    clean::make(&find_cleaned(&mut clips, project_dir)?)?;
    if normalize {
        let tmp = tempfile::NamedTempFile::new().context("creating a temp wav for loudness")?;
        run_mix(clips, tmp.path(), dur, &project.audio)?;
        let measured = measure(tmp.path())?;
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
        run_mix(clips, out_wav, dur, &project.audio)?;
    }
    Ok(())
}

/// A peak-limited mix without the loudness passes. Only a full mix with dated inputs is
/// reusable. The folder it is made in is chosen after looking up the cache.
pub struct PreviewMix {
    pub key: Option<u64>,
    project_dir: PathBuf,
    clips: Vec<Aud>,
    seconds: f64,
    audio: AudioMix,
}

impl PreviewMix {
    /// The runs, in order, that leave the mix in `dir/mix.wav`: one of ffmpeg, before it the
    /// clean-up of voices that were not heard yet, and for hundreds of clips also their batches,
    /// whose files stay in `dir`.
    pub fn commands(mut self, dir: &Path) -> Result<Vec<Command>> {
        let out = dir.join("mix.wav");
        if self.clips.is_empty() {
            let mut cmd = media::ffmpeg_command()?;
            cmd.args(["-y", "-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo"])
                .args(["-t", &format!("{:.6}", self.seconds)])
                .args(WAV)
                .arg(out);
            return Ok(vec![cmd]);
        }
        let missing = find_cleaned(&mut self.clips, &self.project_dir)?;
        let mut first = Vec::new();
        if !missing.is_empty() {
            match clean::command(&missing)? {
                Some(command) => first.push(command),
                None => clean::make(&missing)?,
            }
        }
        let graph = |clips: &[Aud]| preview_graph(clips, self.seconds, &self.audio);
        let longest = longest_line(&media::ffmpeg()?);
        first.extend(runs(self.clips, (MOST_CLIPS, longest), dir, &out, graph)?);
        Ok(first)
    }
}

fn preview_graph(clips: &[Aud], seconds: f64, audio: &AudioMix) -> String {
    format!(
        "{};[mix]alimiter=limit=0.5:level=0:latency=1[out]",
        graph(clips, seconds, audio, "[mix]")
    )
}

pub fn preview_mix(
    project: &Project,
    project_dir: &Path,
    range: Option<(f64, f64)>,
) -> Result<PreviewMix> {
    let (start, end) = range_of(project, range)?;
    let clips = collect(project, project_dir, start, end)?;
    let (seconds, audio) = (end - start, project.audio.clone());
    // Hash the actual inputs and filter graph, not a second list of project fields
    // that could drift from the mixer. Path arguments retain non-UTF-8 bytes.
    let key = if range.is_none() {
        let mut hash = DefaultHasher::new();
        for arg in read(&clips)?.get_args() {
            arg.hash(&mut hash);
        }
        preview_graph(&clips, seconds, &audio).hash(&mut hash);
        clean::VERSION.hash(&mut hash);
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
    Ok(PreviewMix {
        key,
        project_dir: project_dir.to_owned(),
        clips,
        seconds,
        audio,
    })
}

/// Samples per second of every mix.
const RATE: f64 = 48_000.0;

/// How a finished mix is written.
const WAV: [&str; 8] = ["-f", "wav", "-ar", "48000", "-ac", "2", "-c:a", "pcm_s16le"];

struct Aud {
    path: PathBuf,
    // ponytail: same-size replacements that also preserve mtime need a cache clear.
    stamp: Option<(u64, std::time::SystemTime)>,
    src_in: f64,
    src_len: f64,
    speed: f64,
    volume: f32,
    /// The mix's sample it starts on and how many it plays for.
    at: i64,
    samples: i64,
    fade_in: f64,
    fade_out_st: f64,
    fade_out: f64,
    bus: Bus,
    fx: Option<VoiceFx>,
    wet: Option<Wet>,
}

/// The cleaned-up sound that is laid over a clip's own.
struct Wet {
    /// How much of it is heard, up to 1 for nothing else.
    amount: f32,
    /// Where it is. A mix knows that when it is about to run.
    file: Option<clean::Cleaned>,
}

/// Where a clip goes in the mix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Bus {
    /// Speech that is cleaned up when the project says so. Speech is never ducked.
    Voice,
    /// Speech whose clip says how much it is cleaned up.
    OwnVoice,
    /// Goes down while somebody speaks.
    Ducked,
    Dry,
}

fn range_of(project: &Project, range: Option<(f64, f64)>) -> Result<(f64, f64)> {
    let dur = project.duration();
    let (a, b) = range.unwrap_or((0.0, dur));
    if !a.is_finite() || !b.is_finite() || b <= a {
        bail!("audio range {a:.3}..{b:.3} is empty or not a number");
    }
    Ok((a.max(0.0), b))
}

/// Names the file with the cleaned-up sound of every clip that wants one, and returns those that
/// are not made yet.
fn find_cleaned(clips: &mut [Aud], project_dir: &Path) -> Result<Vec<clean::Missing>> {
    let wanted: Vec<clean::Stretch> = clips
        .iter()
        .filter(|c| c.wet.is_some())
        .map(|c| clean::Stretch {
            source: c.path.clone(),
            stamp: c.stamp,
            from: c.src_in,
            to: c.src_in + c.src_len,
        })
        .collect();
    let (files, missing) = clean::plan(&project_dir.join(".cache"), &wanted)?;
    let wet = clips.iter_mut().filter_map(|c| c.wet.as_mut());
    for (wet, file) in wet.zip(files) {
        wet.file = Some(file);
    }
    Ok(missing)
}

/// Seconds a mix goes on past its end before it is cut there. `afftdn` looks that far ahead, so a
/// mix of a part ends like the whole mix sounds there.
const AHEAD: f64 = 0.05;

fn collect(project: &Project, dir: &Path, start: f64, end: f64) -> Result<Vec<Aud>> {
    let end = end + AHEAD;
    let sample = |t: f64| ((t - start) * RATE).round() as i64;
    let mut out = Vec::new();
    for track in &project.tracks {
        if track.hidden || track.muted {
            continue;
        }
        let main = track.kind == TrackKind::Main;
        for (i, item) in track.items.iter().enumerate() {
            let Some(clip) = item.clip() else { continue };
            let plays = match track.kind {
                TrackKind::Main | TrackKind::Audio => true,
                _ => clip.heard,
            };
            if !plays || clip.muted || clip.volume <= 0.0 {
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
            let (overlap_in, overlap_out, echo) = if main {
                overlaps(&track.items, i)
            } else {
                (0.0, 0.0, 0.0)
            };
            let hear_start = item.start.max(start);
            let hear_end = (item.end() - echo).min(end);
            if hear_end - hear_start < 1e-4 {
                continue;
            }
            let local = hear_start - item.start;
            let hear_dur = hear_end - hear_start;
            // Narration and podcast mics live on audio tracks with role Voice. They are speech:
            // side-chain key and voice cleanup, never ducked. So is a recording laid over the
            // picture, as in a reaction video.
            let voice = main
                || asset.role == AssetRole::Voice
                || (track.kind == TrackKind::Overlay && asset.role == AssetRole::Source);
            let (fade_in, fade_out_st, fade_out) = window_fades(
                item.duration - echo,
                clip,
                local,
                hear_dur,
                overlap_in,
                overlap_out,
            );
            let path = project.asset_path(dir, asset);
            let Some(file) = path.metadata().ok().filter(|m| m.is_file()) else {
                bail!(
                    "{} does not exist (asset {}). If it moved, `veecut relink` finds it.",
                    path.display(),
                    asset.id
                );
            };
            let speed = clip.speed.max(0.01);
            // `atempo`, and with it a voice effect, keeps the last moment of what it gets to
            // itself, so it gets more than the clip plays.
            let shifted = clip.voice.is_some() || (speed - 1.0).abs() > 1e-6;
            let spare = if shifted { 0.25 } else { 0.0 };
            out.push(Aud {
                path,
                stamp: file.modified().ok().map(|mtime| (file.len(), mtime)),
                src_in: clip.src_in + local * clip.speed,
                src_len: ((hear_dur + spare) * speed).max(0.01),
                speed,
                volume: clip.volume,
                at: sample(hear_start),
                samples: sample(hear_end) - sample(hear_start),
                fade_in,
                fade_out_st,
                fade_out,
                bus: match (voice, clip.duck) {
                    (true, _) if clip.clean.is_some() => Bus::OwnVoice,
                    (true, _) => Bus::Voice,
                    (false, true) => Bus::Ducked,
                    (false, false) => Bus::Dry,
                },
                fx: clip.voice,
                wet: clip.clean.filter(|&amount| amount > 0.0).map(|amount| Wet {
                    amount: amount.min(1.0),
                    file: None,
                }),
            });
        }
    }
    Ok(out)
}

/// How long the sound of a main-track clip blends with the clip before it and the one after it,
/// and how many of its last seconds are not heard. Where the next clip begins with what this one
/// still plays, the sound blends only until there: its first word would be heard twice. What was cut
/// out is not heard at all.
pub(crate) fn overlaps(items: &[Item], i: usize) -> (f64, f64, f64) {
    let shared = |before: &Item, after: &Item| {
        let picture = (before.end() - after.start).max(0.0);
        if after.clip().is_some_and(|clip| clip.over_still) {
            return (picture, 0.0);
        }
        let sound = (before.clip().zip(after.clip()))
            .filter(|(a, b)| a.asset == b.asset)
            .map(|(a, b)| (b.src_in - a.src_out(after.start - before.start)) / a.speed)
            // Nothing was left out where a clip was only split.
            .filter(|left_out| *left_out > 0.001 && *left_out < picture)
            .map_or(picture, |left_out| left_out.max(0.01));
        (picture, sound)
    };
    let before = i
        .checked_sub(1)
        .map_or(0.0, |b| shared(&items[b], &items[i]).1);
    let (picture, sound) = items
        .get(i + 1)
        .map_or((0.0, 0.0), |n| shared(&items[i], n));
    (before, sound, picture - sound)
}

fn window_fades(
    duration: f64,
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
    let out_start = duration - fade_out_len - local;
    if out_start >= hear_dur {
        (in_d, 0.0, 0.0)
    } else if out_start <= 0.0 {
        (in_d, 0.0, hear_dur.min(fade_out_len))
    } else {
        (in_d, out_start, (hear_dur - out_start).min(fade_out_len))
    }
}

fn run_mix(clips: Vec<Aud>, out: &Path, dur: f64, audio: &AudioMix) -> Result<()> {
    let batches = tempfile::tempdir().context("creating a temp folder for the mix")?;
    let whole = |clips: &[Aud]| graph(clips, dur, audio, "[out]");
    let most = (MOST_CLIPS, longest_line(&media::ffmpeg()?));
    for mut cmd in runs(clips, most, batches.path(), out, whole)? {
        media::run(&mut cmd).with_context(|| format!("mixing audio to {}", out.display()))?;
    }
    Ok(())
}

/// The most files one ffmpeg run opens, and the most characters its clips take of the command:
/// macOS gives an app 256 open files, and Windows ends a command at 32,767 characters.
const MOST_CLIPS: usize = 100;
const MOST_CHARS: usize = 28_000;

/// The longest [`line`] `ffmpeg` takes. A batch file, such as the launcher some package managers put
/// on the PATH, goes through cmd.exe, which ends a command at 8,191 characters: the one that starts
/// the file, and the one in it, which names the real program. Both have room for that in the rest.
/// Any other program has the limit of [`MOST_CHARS`].
fn longest_line(ffmpeg: &Path) -> usize {
    let batch = ffmpeg
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"));
    if batch { 7_600 } else { usize::MAX }
}

/// How many characters a command has for cmd.exe: a space and quotes around everything, and a `%`
/// or a quote in it takes more than one.
fn line(cmd: &Command) -> usize {
    std::iter::once(cmd.get_program())
        .chain(cmd.get_args())
        .map(|part| {
            let part = part.to_string_lossy();
            let longer = |c| match c {
                '%' => 7,
                '"' | '\\' => 1,
                _ => 0,
            };
            3 + part.encode_utf16().count() + part.chars().map(longer).sum::<usize>()
        })
        .sum()
}

/// The ffmpeg runs, in order, that mix `clips` into the WAV `out`. As long as there are more than
/// one run takes, `most` files and a [`line`] as long as `longest`, the most crowded [`Bus`] is first
/// summed in batches, each into a file in `dir`, which is one more clip to the last run and its whole
/// `graph`. The files hold floats, and every clip starts and ends on its own sample, so batches do
/// not change the sound.
fn runs(
    mut clips: Vec<Aud>,
    (most, longest): (usize, usize),
    dir: &Path,
    out: &Path,
    graph: impl Fn(&[Aud]) -> String,
) -> Result<Vec<Command>> {
    let mut runs = Vec::new();
    let files = |c: &Aud| 1 + usize::from(c.wet.is_some());
    loop {
        let (crowded, many) = [Bus::Voice, Bus::OwnVoice, Bus::Ducked, Bus::Dry]
            .into_iter()
            .map(|b| (b, clips.iter().filter(|c| c.bus == b).count()))
            .max_by_key(|(_, many)| *many)
            .expect("there are four");
        if clips.iter().map(files).sum::<usize>() <= most
            && clips.iter().map(chars).sum::<usize>() <= MOST_CHARS
        {
            let mut last = read(&clips)?;
            last.args(["-filter_complex", &graph(&clips), "-map", "[out]"])
                .args(WAV)
                .arg(out);
            // With one clip in each there is nothing left to sum.
            if many < 2 || line(&last) <= longest {
                runs.push(last);
                return Ok(runs);
            }
        }
        let (mut crowd, rest): (Vec<_>, Vec<_>) = clips.into_iter().partition(|c| c.bus == crowded);
        crowd.sort_by_key(|c| c.at);
        clips = rest;
        while !crowd.is_empty() {
            let (mut size, mut open) = (0, 0);
            let fit = crowd.iter().take_while(|c| {
                size += chars(c);
                open += files(c);
                size <= MOST_CHARS && open <= most
            });
            let mut fit = fit.count().max(1);
            let file = dir.join(format!("batch-{}.w64", runs.len()));
            let from = crowd[0].at;
            let (until, cmd) = loop {
                let batch = &crowd[..fit];
                let until = batch.iter().fold(0, |t, c| t.max(c.at + c.samples));
                let mut parts = Vec::new();
                let all = (0..batch.len()).collect();
                let lanes = lane_streams(&mut parts, batch, all, "l", (from, until));
                let sum = mix_into(&mut parts, &lanes, "sum").expect("a batch has a clip");
                let mut cmd = read(batch)?;
                cmd.args(["-filter_complex", &parts.join(";"), "-map", &sum])
                    .args(["-f", "w64", "-c:a", "pcm_f32le"])
                    .arg(&file);
                let long = line(&cmd);
                if fit == 1 || long <= longest {
                    break (until, cmd);
                }
                // About as many as fit, and always fewer.
                fit = (fit * longest / long).clamp(1, fit - 1);
            };
            crowd.drain(..fit);
            runs.push(cmd);
            clips.push(Aud {
                path: file,
                stamp: None,
                src_in: 0.0,
                // A little past its end: `-t` counts in microseconds, not samples.
                src_len: (until - from) as f64 / RATE + 1.0,
                speed: 1.0,
                volume: 1.0,
                at: from,
                samples: until - from,
                fade_in: 0.0,
                fade_out_st: 0.0,
                fade_out: 0.0,
                bus: crowded,
                fx: None,
                wet: None,
            });
        }
    }
}

/// What a clip takes of a command: its filters, its path and the options around them.
fn chars(c: &Aud) -> usize {
    let filters = clip_chain((999, 999), c, "[c999]", c.at, c.at + c.samples);
    let wet = c.wet.as_ref().and_then(|wet| wet.file.as_ref());
    let wet = wet.map_or(0, |file| file.path.as_os_str().len() + 100);
    filters.len() + c.path.as_os_str().len() + wet + 60
}

/// An ffmpeg command that reads each clip's stretch of its file, and after all of those the same
/// stretches cleaned up, for the clips that have them.
fn read(clips: &[Aud]) -> Result<Command> {
    let mut cmd = media::ffmpeg_command()?;
    cmd.arg("-y");
    let open = |cmd: &mut Command, path: &Path, from: f64, seconds: f64| {
        cmd.arg("-ss").arg(format!("{:.6}", from.max(0.0)));
        cmd.arg("-t").arg(format!("{seconds:.6}"));
        cmd.arg("-i").arg(path);
    };
    for c in clips {
        open(&mut cmd, &c.path, c.src_in, c.src_len);
    }
    for c in clips {
        if let Some(file) = c.wet.as_ref().and_then(|wet| wet.file.as_ref()) {
            cmd.args(["-f", "s16le", "-ar", "48000", "-ac", "2"]);
            open(&mut cmd, &file.path, c.src_in - file.from, c.src_len);
        }
    }
    Ok(cmd)
}

/// Speech louder than this takes the music down.
const DUCK_FROM: f32 = 0.02;

fn duck_ratio(duck_db: f32) -> f32 {
    (duck_db / 2.0).clamp(1.5, 20.0)
}

/// By how many dB speech of `voice` LUFS takes the music down: little when it is quiet.
pub(crate) fn ducked_by(voice: f32, duck_db: f32) -> f32 {
    if duck_db <= 0.1 {
        return 0.0;
    }
    (voice - 20.0 * DUCK_FROM.log10()).max(0.0) * (1.0 - 1.0 / duck_ratio(duck_db))
}

fn graph(clips: &[Aud], dur: f64, audio: &AudioMix, out: &str) -> String {
    let mut parts = Vec::new();
    let on = |bus| -> Vec<usize> { (0..clips.len()).filter(|&i| clips[i].bus == bus).collect() };
    let length = ((dur + AHEAD) * RATE).round() as i64;
    let whole = (0, length);
    let voice = lane_streams(&mut parts, clips, on(Bus::Voice), "v", whole);
    let ducked = lane_streams(&mut parts, clips, on(Bus::Ducked), "d", whole);
    let dry = lane_streams(&mut parts, clips, on(Bus::Dry), "y", whole);
    let voice_l = mix_into(&mut parts, &voice, "voice");
    let voice_l = match voice_l {
        Some(v) if audio.voice_cleanup => {
            // `afftdn` gives everything back 1,200 samples later, and speech came 25 ms after the
            // picture before those were cut off.
            parts.push(format!(
                "{v}highpass=f=80,afftdn=nr=8:nf=-45,atrim=start_sample=1200,asetpts=N/SR/TB,apad=whole_len={length}[vclean]"
            ));
            Some("[vclean]".into())
        }
        other => other,
    };
    let own = lane_streams(&mut parts, clips, on(Bus::OwnVoice), "o", whole);
    let speech: Vec<String> = voice_l.into_iter().chain(own).collect();
    let voice_l = mix_into(&mut parts, &speech, "speech");
    let duck_l = mix_into(&mut parts, &ducked, "duckbed");
    let dry_l = mix_into(&mut parts, &dry, "dry");
    let mut tails = Vec::new();
    if let (Some(d), Some(v)) = (&duck_l, &voice_l) {
        if audio.duck_db > 0.1 {
            // Fixed 1,024-sample frames into the side-chain compressor: fed whatever frames
            // the threads delivered, it differed by up to 0.07 from one run to the next.
            parts.push(format!("{v}asetnsamples=n=1024:p=0,asplit=2[vout][sc]"));
            let ratio = duck_ratio(audio.duck_db);
            parts.push(format!(
                "{d}asetnsamples=n=1024:p=0[dbed];[dbed][sc]sidechaincompress=threshold={DUCK_FROM}:ratio={ratio:.2}:attack=15:release=280:makeup=1[dout]"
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
    // A bounded pad: in ffmpeg 9 an endless `apad` after amix over a concat stream can spin
    // at full CPU and never finish.
    parts.push(format!(
        "{mixed}apad=whole_dur={dur:.6},atrim=start=0:end={dur:.6},asetpts=PTS-STARTPTS{out}"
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

/// Clips in start order, split into lanes whose clips never overlap in time.
fn lanes(clips: &[Aud], mut members: Vec<usize>) -> Vec<Vec<usize>> {
    members.sort_by_key(|&i| clips[i].at);
    let mut lanes: Vec<Vec<usize>> = Vec::new();
    for i in members {
        let free = lanes.iter_mut().find(|lane| {
            let last = &clips[lane[lane.len() - 1]];
            // Clips that meet can round to one shared sample.
            last.at + last.samples <= clips[i].at + 1
        });
        match free {
            Some(lane) => lane.push(i),
            None => lanes.push(vec![i]),
        }
    }
    lanes
}

/// One stream per lane, from the mix's sample `from` to `until`: its clips joined end to end, each
/// cut or padded with silence to the sample where the next one starts. A long edit then mixes a
/// few streams instead of one silence-padded stream per clip, which made mixing time grow with
/// clips × length.
///
/// All lanes last to the end. ffmpeg 9 ended some mixes of a crossfade and music with the first
/// lane that did, which left the rest of the video silent.
fn lane_streams(
    parts: &mut Vec<String>,
    clips: &[Aud],
    members: Vec<usize>,
    name: &str,
    (from, until): (i64, i64),
) -> Vec<String> {
    lanes(clips, members)
        .into_iter()
        .enumerate()
        .map(|(l, lane)| {
            let mut segments = String::new();
            // The first segment also holds the silence before its clip.
            let mut start = from;
            for (k, &i) in lane.iter().enumerate() {
                let c = &clips[i];
                let end = lane
                    .get(k + 1)
                    .map_or(until.max(c.at + c.samples), |&next| clips[next].at);
                let label = format!("[c{i}]");
                let wet_before = clips[..i].iter().filter(|c| c.wet.is_some()).count();
                let inputs = (i, clips.len() + wet_before);
                parts.push(clip_chain(inputs, c, &label, start, end));
                segments.push_str(&label);
                start = end;
            }
            if lane.len() == 1 {
                return segments;
            }
            let out = format!("[{name}{l}]");
            parts.push(format!("{segments}concat=n={}:v=0:a=1{out}", lane.len()));
            out
        })
        .collect()
}

/// The mix from sample `start` to `end` with one clip's sound in it and silence around that.
/// `inputs` are the clip's file and its cleaned-up sound, if it has one.
fn clip_chain((dry, wet): (usize, usize), c: &Aud, label: &str, start: i64, end: i64) -> String {
    let stereo = "aformat=sample_rates=48000:channel_layouts=stereo";
    let mut chain = vec![format!(
        "[{dry}:{}]{},{stereo}",
        media::SOUND,
        media::IN_TIME
    )];
    if let Some(Wet { amount, .. }) = c.wet {
        // Equally long: an `amix` that feeds another one must not lose an input early.
        let samples = (c.src_len * RATE).ceil() as i64;
        let long = format!("apad=whole_len={samples},atrim=end_sample={samples}");
        chain.push(format!(
            "{long},volume={:.4}[dry{dry}];[{wet}:a]{stereo},{long},volume={amount:.4}[wet{dry}];[dry{dry}][wet{dry}]amix=inputs=2:normalize=0",
            1.0 - amount
        ));
    }
    chain.extend(voice::filters(c.fx, c.speed));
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
    if c.at > start {
        chain.push(format!("adelay=delays={}S:all=1", c.at - start));
    }
    // Timed by counting samples: where the source has no sound at all, `apad` makes the whole
    // segment without a timestamp, and the mix ended there.
    chain.push(format!(
        "atrim=end_sample={},apad=whole_len={},asetpts=N/SR/TB{label}",
        (c.at + c.samples).min(end) - start,
        end - start
    ));
    chain.join(",")
}

struct Measured {
    i: f64,
    tp: f64,
    lra: f64,
    thresh: f64,
}

impl Measured {
    /// False when there was too little sound to measure: nothing above the -70 LUFS gate, or
    /// under 0.4 s (one gating block). loudnorm refuses such numbers as input.
    fn measured(&self) -> bool {
        [self.i, self.tp, self.lra, self.thresh]
            .iter()
            .all(|v| v.is_finite())
    }
}

/// A WAV's loudness as ffmpeg's `ebur128` measures it: the readings of a loudnorm analysis
/// pass to 0.1, about six times faster, since that pass also runs its whole limiter.
fn measure(path: &Path) -> Result<Measured> {
    let mut cmd = Command::new(ffmpeg()?);
    cmd.args(["-hide_banner", "-nostdin", "-f", "wav", "-i"])
        .arg(path);
    // `verbose` keeps the running readings out of the log, only the summary is wanted; `quiet`
    // would too, but ffmpeg 5.1 does not know it.
    cmd.args([
        "-af",
        "ebur128=peak=true:framelog=verbose",
        "-f",
        "null",
        "-",
    ]);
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
    Ok(parse_measured(&err))
}

/// `ebur128`'s summary. With nothing above its gate it reads -70 LUFS, and silence peaks at
/// -inf; both count as unmeasured.
fn parse_measured(err: &str) -> Measured {
    let value = |section, prefix| {
        crate::qa::section_value(err, section, prefix).map_or(f64::NEG_INFINITY, f64::from)
    };
    let i = value("Integrated loudness:", "I:");
    Measured {
        i: if i > -70.0 { i } else { f64::NEG_INFINITY },
        tp: value("True peak:", "Peak:"),
        lra: value("Loudness range:", "LRA:"),
        thresh: value("Integrated loudness:", "Threshold:"),
    }
}

fn apply_loudnorm(src: &Path, dst: &Path, m: &Measured, target: f32, tp: f32) -> Result<()> {
    // AAC reconstructs transients above the PCM peak. Leave 1 dB under the ceiling, and
    // compress when a straight gain cannot hit both loudness and that safer peak.
    let safe_tp = tp - 1.0;
    // Unmeasured: leave the level as it is and keep the true-peak limit.
    let filter = if !m.measured() {
        limiter_chain(safe_tp)
    } else if linear_fits(m.i, m.tp, target, safe_tp) {
        // loudnorm's linear mode is exactly this gain (checked sample for sample), without
        // the work loudnorm does around it.
        format!(
            "volume={:.4}dB,{}",
            target as f64 - m.i,
            limiter_chain(safe_tp)
        )
    } else {
        format!(
            "loudnorm=I={target}:TP={}:LRA=11:measured_I={}:measured_TP={}:measured_LRA={}:measured_thresh={}:linear=false,{}",
            safe_tp.clamp(-9.0, -0.1),
            m.i,
            m.tp,
            m.lra,
            m.thresh,
            limiter_chain(safe_tp)
        )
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

/// Gain that moves loudness to `target_i`, and whether peaks have to be held under `ceiling` then.
/// Zero when the file is already within 0.4 LU.
fn makeup_db(measured_i: f64, measured_tp: f64, target_i: f32, ceiling: f32) -> (f64, bool) {
    /// A few hard consonants can be held back by this much and nobody hears it. More would.
    const HELD: f64 = 4.0;
    let gap = target_i as f64 - measured_i;
    if gap <= 0.4 {
        return (0.0, false);
    }
    // 0.4 dB under the ceiling so the encode is not sitting on the limit.
    let room = ((ceiling as f64 - 0.4) - measured_tp).max(0.0);
    (gap.min(room + HELD), gap > room)
}

fn makeup_shortfall(wav: &Path, target: f32, ceiling: f32) -> Result<()> {
    let m = measure(wav)?;
    if !m.measured() {
        // Too little sound to measure (see `Measured::measured`): the level stays as it is.
        return Ok(());
    }
    let (gain, held) = makeup_db(m.i, m.tp, target, ceiling);
    if gain < 0.15 {
        return Ok(());
    }
    let mut filter = format!("volume={gain:.3}dB");
    if held {
        filter = format!("{filter},{}", limiter_chain(ceiling - 1.0));
    }
    let tmp = tempfile::NamedTempFile::new().context("creating a temp wav for makeup gain")?;
    let mut cmd = media::ffmpeg_command()?;
    cmd.args(["-y", "-f", "wav", "-i"]).arg(wav);
    cmd.args(["-af", &filter, "-f", "wav", "-ar", "48000", "-ac", "2"]);
    cmd.arg(tmp.path());
    media::run(&mut cmd).with_context(|| format!("raising {} by {gain:.1} dB", wav.display()))?;
    std::fs::copy(tmp.path(), wav).with_context(|| format!("replacing {}", wav.display()))?;
    Ok(())
}

fn linear_fits(measured_i: f64, measured_tp: f64, target_i: f32, safe_tp: f32) -> bool {
    let predicted = measured_tp + (target_i as f64 - measured_i);
    predicted <= safe_tp as f64 + 0.05
}

fn lifted_limiter(limit_db: f32, lift_db: f32) -> String {
    format!("volume={lift_db:.2}dB,{}", limiter_chain(limit_db))
}

fn limiter_chain(limit_db: f32) -> String {
    let limit = 10f64.powf(limit_db as f64 / 20.0).clamp(0.0625, 1.0);
    // Stereo by name: after `loudnorm`, ffmpeg 5.1 cannot tell what layout the limiter gets.
    format!(
        "aformat=channel_layouts=stereo,aresample=192000,alimiter=limit={limit:.6}:attack=1:release=50:level=disabled:latency=true,aresample=48000"
    )
}

/// If AAC or MP3 pushed `file` over `ceiling_db`, have `redo` write it again with its mix lifted by
/// a little and limited to a lower level, until it fits. Returns the finished file's loudness, or None when it could
/// not be measured.
pub(crate) fn fit_true_peak(
    file: &Path,
    ceiling_db: f32,
    redo: impl Fn(f32, f32) -> Result<()>,
) -> Result<Option<Loudness>> {
    let mut limit_db = ceiling_db - 1.0;
    let mut lift_db = 0.0;
    for round in 0..4 {
        let measured = file_loudness(file);
        let Some(tp) = measured.and_then(|l| l.true_peak_db) else {
            return Ok(measured);
        };
        if tp <= ceiling_db + 0.05 {
            return Ok(measured);
        }
        let over = tp - ceiling_db + 0.5;
        // An encoder can overshoot by a lot at one moment and by nothing a little lower. All that
        // is too much at once would make the whole sound quieter for it.
        let down = if round < 2 { over.min(1.0) } else { over };
        limit_db -= down;
        // About what the lower limit takes off the loudness of a full mix.
        lift_db += 0.6 * down.min(1.0);
        redo(limit_db, lift_db)?;
    }
    let measured = file_loudness(file);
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

/// Puts the mixed sound under a finished silent video without re-encoding the picture.
pub(crate) fn add_sound(video: &Path, wav: &Path, out: &Path) -> Result<()> {
    let mut cmd = media::ffmpeg_command()?;
    cmd.args(["-y", "-i"])
        .arg(video)
        .args(["-f", "wav", "-i"])
        .arg(wav);
    cmd.args([
        "-map",
        "0:v:0",
        "-map",
        "1:a:0",
        "-c:v",
        "copy",
        "-c:a",
        "aac",
        "-b:a",
        "192k",
        "-shortest",
        "-movflags",
        "+faststart",
    ]);
    cmd.arg(out);
    media::run(&mut cmd).with_context(|| format!("adding the sound to {}", out.display()))?;
    Ok(())
}

/// Writes the finished mix `wav` as an `extension` file, no louder than `ceiling_db` when it is
/// played. An M4A holds the same samples as the sound of a video.
pub(crate) fn write_sound(
    wav: &Path,
    out: &Path,
    extension: &str,
    ceiling_db: f32,
) -> Result<Option<Loudness>> {
    let codec: &[&str] = match extension {
        "m4a" => &["-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart"],
        "mp3" => &["-c:a", "libmp3lame", "-b:a", "192k"],
        _ => &["-c:a", "pcm_s16le"],
    };
    let write = |limit: Option<(f32, f32)>| -> Result<()> {
        let mut cmd = media::ffmpeg_command()?;
        cmd.args(["-y", "-f", "wav", "-i"]).arg(wav);
        if let Some((limit_db, lift_db)) = limit {
            cmd.args(["-af", &lifted_limiter(limit_db, lift_db)]);
        }
        cmd.args(codec).arg(out);
        media::run(&mut cmd).map_err(|error| match extension {
            "mp3" if format!("{error:#}").contains("libmp3lame") => {
                anyhow!("this ffmpeg cannot write MP3; choose a name ending in .m4a or .wav")
            }
            _ => error.context("saving the sound"),
        })?;
        Ok(())
    };
    write(None)?;
    fit_true_peak(out, ceiling_db, |limit, lift| write(Some((limit, lift))))
}

pub(crate) fn remux_limited(mp4: &Path, wav: &Path, limit_db: f32, lift_db: f32) -> Result<()> {
    let tmp = tempfile::Builder::new()
        .suffix(".mp4")
        .tempfile()
        .context("creating a temp file to remux limited audio")?;
    let filter = format!("[1:a]{}[a]", lifted_limiter(limit_db, lift_db));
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
    use super::{linear_fits, makeup_db, parse_measured};

    #[test]
    fn ebur128_readings_feed_loudnorm_and_silence_stays_unmeasured() {
        let summary = |i: &str, thresh: &str, lra: &str, peak: &str| {
            format!(
                "[Parsed_ebur128_0 @ 0x7a9b018900] Summary:\n\n  Integrated loudness:\n    I:         {i} LUFS\n    Threshold: {thresh} LUFS\n\n  Loudness range:\n    LRA:         {lra} LU\n    Threshold: -35.6 LUFS\n    LRA low:   -17.5 LUFS\n    LRA high:  -13.9 LUFS\n\n  True peak:\n    Peak:       {peak} dBFS\n[out#0/null @ 0x7a9b018180] video:0KiB audio:16875KiB\n"
            )
        };
        let speech = parse_measured(&summary("-14.2", "-24.6", "3.6", "-1.9"));
        assert!(speech.measured());
        assert_eq!(
            (speech.i, speech.thresh, speech.lra),
            (-14.2f32 as f64, -24.6f32 as f64, 3.6f32 as f64)
        );
        assert_eq!(speech.tp, -1.9f32 as f64);
        // What ffmpeg prints for three seconds of digital silence.
        let silence = parse_measured(&summary("-70.0", "  0.0", "0.0", "-inf"));
        assert!(!silence.measured());
    }

    #[test]
    fn linear_gain_fits_only_when_the_peak_stays_under_the_ceiling() {
        // -10 LUFS at -1 dBTP, pulled down to -14, lands at -5. Under a -2 ceiling.
        assert!(linear_fits(-10.0, -1.0, -14.0, -2.0));
        // -20 LUFS at -1 dBTP, pushed up to -14, lands at +5. Linear cannot do both.
        assert!(!linear_fits(-20.0, -1.0, -14.0, -2.0));
    }

    #[test]
    fn makeup_reaches_the_target_and_holds_peaks_that_are_in_the_way() {
        // Vlog: -15.8 LUFS, -3.9 dBTP, ceiling -1. 1.8 dB of gain still fits.
        let (gain, held) = makeup_db(-15.8, -3.9, -14.0, -1.0);
        assert!((gain - 1.8).abs() < 0.05 && !held, "{gain}");
        // Speech already on target. Do not touch it.
        assert_eq!(makeup_db(-14.1, -3.2, -14.0, -1.0), (0.0, false));
        // One loud consonant no longer keeps the whole video quiet, within reason.
        let (gain, held) = makeup_db(-15.8, -1.4, -14.0, -1.0);
        assert!((gain - 1.8).abs() < 0.05 && held, "{gain}");
        assert_eq!(makeup_db(-30.0, -1.4, -14.0, -1.0), (4.0, true));
    }

    #[test]
    fn fit_true_peak_lowers_a_hot_aac_file() {
        if crate::media::ffmpeg().is_err() {
            return;
        }
        // A folder of its own: another run of this test may write the same names.
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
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
        let redo = |limit, lift| super::remux_limited(&mp4, &wav, limit, lift);
        let measured = super::fit_true_peak(&mp4, ceiling, redo).unwrap();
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

    /// A test sound made by ffmpeg's `aevalsrc`, as a 48 kHz WAV asset.
    fn sound(
        project: &mut Project,
        dir: &Path,
        id: &str,
        expr: &str,
        seconds: f64,
        role: AssetRole,
    ) {
        let path = dir.join(format!("{id}.wav"));
        let mut cmd = media::ffmpeg_command().unwrap();
        cmd.args(["-y", "-f", "lavfi", "-i"])
            .arg(format!("aevalsrc={expr}:s=48000:d={seconds}"))
            .arg(&path);
        media::run(&mut cmd).unwrap();
        project.assets.push(Asset {
            id: id.into(),
            path,
            kind: AssetKind::Audio,
            role,
            duration: seconds,
            width: 0,
            height: 0,
            fps: 0.0,
            has_audio: true,
        });
    }

    fn place(
        project: &mut Project,
        track: &str,
        id: &str,
        asset: &str,
        at: f64,
        src_in: f64,
        len: f64,
    ) {
        let track = project.tracks.iter_mut().find(|t| t.id == track).unwrap();
        track.items.push(Item::new(
            id,
            at,
            len,
            ItemBody::Clip(Clip::new(asset, src_in)),
        ));
    }

    /// Runs `runs` with no more open files than macOS gives an app.
    fn run_all(runs: Vec<Command>) {
        for mut cmd in runs {
            #[cfg(unix)]
            // SAFETY: setrlimit is safe between fork and exec, and only reads `limit`.
            unsafe {
                use std::os::unix::process::CommandExt;
                cmd.pre_exec(|| {
                    let limit = libc::rlimit {
                        rlim_cur: 256,
                        rlim_max: 256,
                    };
                    match libc::setrlimit(libc::RLIMIT_NOFILE, &limit) {
                        0 => Ok(()),
                        _ => Err(std::io::Error::last_os_error()),
                    }
                });
            }
            media::run(&mut cmd).unwrap();
        }
    }

    fn samples(wav: &Path) -> Vec<i16> {
        let mut wav = hound::WavReader::open(wav).unwrap();
        wav.samples::<i16>().map(Result::unwrap).collect()
    }

    /// Left-channel samples of the preview mix for `range`.
    fn left(project: &Project, dir: &Path, range: Option<(f64, f64)>) -> Vec<f32> {
        let mix = preview_mix(project, dir, range).unwrap();
        run_all(mix.commands(dir).unwrap());
        samples(&dir.join("mix.wav"))
            .chunks(2)
            .map(|frame| f32::from(frame[0]) / 32768.0)
            .collect()
    }

    #[test]
    fn a_long_edit_keeps_every_clip_on_its_sample() {
        if media::ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let deep = dir
            .path()
            .join("a folder name of forty-two characters here");
        std::fs::create_dir(&deep).unwrap();
        let mut project = Project::new("lanes", VideoKind::Vlog, Canvas::vertical());
        // One click 0.25 s into the sound.
        let click = "if(eq(n\\,12000)\\,0.3\\,0)";
        sound(&mut project, &deep, "click", click, 1.0, AssetRole::Music);
        // Uneven, non-millisecond times; every tenth clip overlaps the one before it.
        let starts: Vec<f64> = (0..300)
            .map(|k| k as f64 * 0.7311 + if k % 10 == 9 { -0.4 } else { 0.0 })
            .collect();
        for (k, &at) in starts.iter().enumerate() {
            place(
                &mut project,
                "music",
                &format!("c{k}"),
                "click",
                at,
                0.0,
                0.6,
            );
        }
        let mix = preview_mix(&project, dir.path(), None).unwrap();
        for run in mix.commands(dir.path()).unwrap() {
            let files = run.get_args().filter(|arg| *arg == "-i").count();
            let chars: usize = run.get_args().map(|arg| arg.len() + 3).sum();
            assert!(files <= 100, "one run opens {files} files");
            assert!(chars < 32_000, "one command has {chars} characters");
        }
        let mix = left(&project, dir.path(), None);
        let heard: Vec<i64> = (0..mix.len())
            .filter(|&i| mix[i].abs() > 0.1)
            .map(|i| i as i64)
            .collect();
        let mut wanted: Vec<i64> = starts
            .iter()
            .map(|at| (at * 48_000.0).round() as i64 + 12_000)
            .collect();
        wanted.sort_unstable();
        assert_eq!(heard.len(), wanted.len(), "{heard:?}");
        for (heard, wanted) in heard.iter().zip(&wanted) {
            assert!(
                (heard - wanted).abs() <= 1,
                "click at {heard}, wanted {wanted}"
            );
        }
    }

    /// Two clips that crossfade, with music under them, are heard to the last sample.
    #[test]
    fn a_crossfade_under_music_is_heard_to_the_end() {
        if media::ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let mut project = Project::new("fade", VideoKind::Vlog, Canvas::vertical());
        // With the voice as it is and a clip sped up, it went wrong in one mix of three.
        project.audio.voice_cleanup = false;
        let tone = "0.2*sin(2*PI*300*t)";
        for (id, role) in [("voice", AssetRole::Source), ("song", AssetRole::Music)] {
            sound(&mut project, dir.path(), id, tone, 6.0, role);
        }
        place(&mut project, "main", "a", "voice", 0.0, 0.0, 2.0);
        place(&mut project, "main", "b", "voice", 1.5, 1.0, 3.0);
        project.item_mut("b").unwrap().clip_mut().unwrap().speed = 1.5;
        place(&mut project, "music", "c", "song", 0.0, 0.0, 4.0);
        for _ in 0..12 {
            let mix = left(&project, dir.path(), None);
            assert_eq!(mix.len(), 216_000);
            // The sped-up clip is alone here: it must not run dry before its end.
            assert!(peak(&mix[215_000..]) > 0.1, "{}", peak(&mix[215_000..]));
        }
    }

    /// The words that were cut out between two clips are not heard while the picture blends.
    #[test]
    fn a_crossfade_is_silent_about_what_was_cut_out() {
        if media::ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let mut project = Project::new("slip", VideoKind::Vlog, Canvas::vertical());
        project.audio.voice_cleanup = false;
        // Something is said from 2 s to 3 s only.
        let slip = "0.4*sin(2*PI*300*t)*between(t\\,2\\,3)";
        sound(
            &mut project,
            dir.path(),
            "talk",
            slip,
            6.0,
            AssetRole::Source,
        );
        place(&mut project, "main", "a", "talk", 0.0, 0.0, 2.0);
        place(&mut project, "main", "b", "talk", 2.0, 3.0, 3.0);
        let fade = crate::project::Transition {
            kind: crate::project::TransitionKind::Crossfade,
            duration: 0.5,
        };
        let cut = crate::ops::every_cut(&project, Some(&fade));
        crate::ops::apply_all(&mut project, &cut.ops).unwrap();
        assert!(project.item("a").unwrap().end() > 2.4, "the picture blends");
        assert!(peak(&left(&project, dir.path(), None)) < 0.01);
    }

    fn peak(samples: &[f32]) -> f32 {
        samples.iter().fold(0.0, |peak, s| peak.max(s.abs()))
    }

    /// Picture in picture: silent as it always was, and with `heard` in the mix with its own
    /// level, fades and speed. A recording laid over the picture turns the music down, B-roll
    /// does not.
    #[test]
    fn an_overlay_is_heard_only_when_asked() {
        if media::ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let mut project = Project::new("overlay", VideoKind::Vlog, Canvas::vertical());
        project.audio.voice_cleanup = false;
        // Loud for half a second, from 1 s on.
        let talk = "0.4*sin(2*PI*300*t)*between(t\\,1\\,1.5)";
        sound(
            &mut project,
            dir.path(),
            "react",
            talk,
            4.0,
            AssetRole::Source,
        );
        sound(
            &mut project,
            dir.path(),
            "bed",
            "0.1*sin(2*PI*900*t)",
            4.0,
            AssetRole::Music,
        );
        place(&mut project, "main", "base", "react", 0.0, 2.0, 2.0);
        place(&mut project, "broll", "pip", "react", 0.5, 0.0, 1.5);
        let silent = left(&project, dir.path(), None);
        assert_eq!(peak(&silent), 0.0);

        let pip = project.item_mut("pip").unwrap().clip_mut().unwrap();
        (pip.heard, pip.speed, pip.volume) = (true, 2.0, 0.5);
        let level = |mix: &[f32], from: f64, to: f64| {
            peak(&mix[(from * 48_000.0) as usize..(to * 48_000.0) as usize])
        };
        let heard = left(&project, dir.path(), None);
        // At twice the speed it plays from 0.5 + 0.5 to 0.5 + 0.75 s.
        assert!(level(&heard, 0.0, 0.95) < 0.01);
        // A mono sound is 3 dB quieter on each of two channels.
        assert!((level(&heard, 1.05, 1.2) - 0.5 * 0.4 * 0.707).abs() < 0.01);
        assert!(level(&heard, 1.3, 2.0) < 0.01);

        project
            .item_mut("pip")
            .unwrap()
            .clip_mut()
            .unwrap()
            .fade_out = 1.5;
        let faded = left(&project, dir.path(), None);
        let half = level(&faded, 1.05, 1.2);
        assert!((0.06..0.11).contains(&half), "{half}");

        place(&mut project, "music", "song", "bed", 0.0, 0.0, 2.0);
        project.item_mut("song").unwrap().clip_mut().unwrap().duck = true;
        let song = |project: &Project| {
            let mix = left(project, dir.path(), None);
            // The music alone, 5 ms after the talk.
            level(&mix, 1.27, 1.29) / level(&mix, 0.5, 0.9)
        };
        let ducked = song(&project);
        project.assets[0].role = AssetRole::Broll;
        project
            .tracks
            .iter_mut()
            .find(|t| t.id == "main")
            .unwrap()
            .items
            .clear();
        place(&mut project, "main", "base", "bed", 0.0, 0.0, 2.0);
        project.item_mut("base").unwrap().clip_mut().unwrap().muted = true;
        let level_beside = song(&project);
        assert!(
            ducked < 0.7,
            "a voice over the picture ducks the music: {ducked}"
        );
        assert!(level_beside > 0.95, "B-roll does not: {level_beside}");
        project
            .tracks
            .iter_mut()
            .find(|t| t.id == "broll")
            .unwrap()
            .hidden = true;
        project.item_mut("song").unwrap().clip_mut().unwrap().muted = true;
        assert_eq!(peak(&left(&project, dir.path(), None)), 0.0);
    }

    /// Cleaning speech up must not move it: lips and words belong together.
    #[test]
    fn cleaned_speech_stays_on_the_picture() {
        if media::ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let mut project = Project::new("lips", VideoKind::Vlog, Canvas::vertical());
        // A word from 1 s to the very end.
        let word = "0.4*sin(2*PI*300*t)*gte(t\\,1)";
        sound(
            &mut project,
            dir.path(),
            "voice",
            word,
            2.0,
            AssetRole::Source,
        );
        place(&mut project, "main", "a", "voice", 0.0, 0.0, 2.0);
        assert!(project.audio.voice_cleanup);
        let mix = left(&project, dir.path(), None);
        let begins = mix.iter().position(|s| s.abs() > 0.15).unwrap() as f64 / 48_000.0;
        assert!((begins - 1.0).abs() < 0.004, "{begins}");
        assert!(peak(&mix[95_000..]) > 0.25, "the end is missing");
    }

    /// The sample recording with a hiss on the main track.
    fn hissing(dir: &Path) -> Project {
        let mut project = Project::new("hiss", VideoKind::Vlog, Canvas::vertical());
        let path = crate::sound::clean::tests::speech(dir, "hiss.wav", 0.03);
        let duration = media::probe(&path).unwrap().duration;
        project.assets.push(Asset {
            id: "mic".into(),
            path,
            kind: AssetKind::Audio,
            role: AssetRole::Source,
            duration,
            width: 0,
            height: 0,
            fps: 0.0,
            has_audio: true,
        });
        project.audio.voice_cleanup = false;
        place(&mut project, "main", "talk", "mic", 0.0, 1.0, 8.0);
        project
    }

    /// The level of the hiss between the words, in dB.
    fn hiss(mix: &[f32]) -> f32 {
        let levels = crate::sound::clean::tests::levels(mix);
        levels[levels.len() / 20]
    }

    #[test]
    fn a_clip_is_cleaned_up_as_much_as_it_says() {
        if media::ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let mut project = hissing(dir.path());
        let mut cleaned = |amount: Option<f32>, whole_project: bool| {
            project.item_mut("talk").unwrap().clip_mut().unwrap().clean = amount;
            project.audio.voice_cleanup = whole_project;
            left(&project, dir.path(), None)
        };
        let input = cleaned(None, false);
        // The clip's own word counts: 0 is the recording as it is, whatever the project does.
        assert!(cleaned(Some(0.0), true) == input);
        assert!(cleaned(None, true) != input);
        let (half, whole) = (cleaned(Some(0.5), true), cleaned(Some(1.0), true));
        let (input, half, whole) = (hiss(&input), hiss(&half), hiss(&whole));
        assert!((input - half - 6.0).abs() < 1.0, "{input} to {half} dB");
        assert!(input - whole > 20.0, "{input} to {whole} dB");
        // Another amount needs no other cleaning.
        let files = std::fs::read_dir(dir.path().join(".cache"))
            .unwrap()
            .count();
        assert_eq!(files, 1);
    }

    /// A voice effect changes how words sound, not when they are said, how long the clip is or
    /// how loud it is.
    #[test]
    fn every_voice_keeps_its_words_in_place() {
        if media::ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let mut project = hissing(dir.path());
        project.assets[0].path = crate::sound::clean::tests::speech(dir.path(), "voice.wav", 0.0);
        let mut said = |voice: Option<VoiceFx>, speed: f64| {
            let clip = project.item_mut("talk").unwrap().clip_mut().unwrap();
            (clip.voice, clip.speed) = (voice, speed);
            left(&project, dir.path(), None)
        };
        // How loud each 5 ms are.
        let shape = |mix: &[f32]| -> Vec<f32> {
            let power = |w: &[f32]| (w.iter().map(|s| s * s).sum::<f32>() / 240.0).sqrt();
            mix.as_chunks::<240>().0.iter().map(|w| power(w)).collect()
        };
        for speed in [1.0, 1.5] {
            let plain = said(None, speed);
            let words = shape(&plain);
            for voice in VoiceFx::ALL {
                let mix = said(Some(*voice), speed);
                assert_eq!(mix.len(), 8 * 48_000, "{voice:?}");
                assert!(mix != plain, "{voice:?} changes nothing");
                let shape = shape(&mix);
                let fits = |by: i64| -> f32 {
                    (40..words.len() - 40)
                        .map(|i| words[i] * shape[(i as i64 + by) as usize])
                        .sum()
                };
                let late = (-20..=20)
                    .max_by(|a, b| fits(*a).total_cmp(&fits(*b)))
                    .unwrap();
                assert!(
                    late.abs() <= 5,
                    "{voice:?} is {} ms late at {speed}x",
                    late * 5
                );
                let loud = |mix: &[f32]| 10.0 * mix.iter().map(|s| s * s).sum::<f32>().log10();
                let change = loud(&mix) - loud(&plain);
                assert!(change.abs() < 3.0, "{voice:?} is {change} dB louder");
            }
        }
    }

    #[test]
    fn a_sound_file_is_the_sound_of_the_video() {
        if media::ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let mut project = hissing(dir.path());
        // The recording has no picture for the main track.
        project.assets[0].role = AssetRole::Voice;
        let talk = project.tracks[0].items.remove(0);
        project
            .tracks
            .iter_mut()
            .find(|t| t.id == "sfx")
            .unwrap()
            .items
            .push(talk);
        (project.canvas.width, project.canvas.height) = (64, 64);
        project.canvas.fps = 10.0;
        project.item_mut("talk").unwrap().clip_mut().unwrap().clean = Some(0.7);
        let song = "0.3*sin(2*PI*330*t)";
        sound(
            &mut project,
            dir.path(),
            "song",
            song,
            9.0,
            AssetRole::Music,
        );
        place(&mut project, "music", "bed", "song", 0.0, 0.0, 8.0);
        // Not a whole number of frames: a video ends with its last one.
        let range = Some((1.0, 6.04));
        let video = dir.path().join("video.mp4");
        let options = crate::render::RenderOptions {
            range,
            ..crate::render::RenderOptions::for_canvas(
                &project.canvas,
                crate::render::Quality::Draft,
            )
        };
        let made = crate::render::export(&project, dir.path(), &video, &options, &mut |_| true);
        let made = made.unwrap();
        let heard = |path: &Path| media::pcm(path, 48_000, 2, None).unwrap();
        for extension in crate::render::SOUND_FILES {
            let out = dir.path().join(format!("sound.{extension}"));
            let save = |replace| {
                let mut on = |_: &crate::render::Progress| true;
                crate::render::export_sound(&project, dir.path(), &out, range, replace, &mut on)
            };
            let report = save(false).unwrap();
            assert_eq!(report.duration, made.duration);
            let (file, of_video) = (report.loudness.unwrap(), made.loudness.unwrap());
            let off = file.integrated_lufs.unwrap() - of_video.integrated_lufs.unwrap();
            assert!(off.abs() <= 0.4, "{extension} is {off} LU louder");
            assert!(file.true_peak_db.unwrap() <= -0.9, "{extension}: {file:?}");
            let (sound, video) = (heard(&out), heard(&video));
            assert!(sound.len().abs_diff(video.len()) < 2 * 2_400, "{extension}");
            if extension == "m4a" {
                let same = sound.iter().zip(&video).all(|(a, b)| a == b);
                assert!(same, "the same encoder got another mix");
            }
            // A file that is there stays, unless it may be replaced.
            assert!(
                save(false)
                    .unwrap_err()
                    .to_string()
                    .contains("already exists")
            );
            save(true).unwrap();
        }
        let wrong = crate::render::export_sound(
            &project,
            dir.path(),
            &dir.path().join("sound.flac"),
            None,
            false,
            &mut |_| true,
        );
        assert!(
            wrong
                .unwrap_err()
                .to_string()
                .contains(".mp3, .m4a or .wav")
        );
    }

    /// A recorder that opens its microphone late: the click 1 s into the recording is there in
    /// the mix and in what transcribers and waveforms read, and a cut before the sound begins
    /// is silent without moving what follows.
    #[test]
    fn a_sound_that_starts_late_stays_in_time() {
        if media::ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let mut project = Project::new("late", VideoKind::Vlog, Canvas::vertical());
        // 0.7 s after a sound that starts 0.3 s late.
        let click = "if(eq(n\\,33600)\\,0.9\\,0)";
        sound(
            &mut project,
            dir.path(),
            "click",
            click,
            2.0,
            AssetRole::Voice,
        );
        let late = dir.path().join("late.mkv");
        let mut cmd = media::ffmpeg_command().unwrap();
        cmd.args(["-f", "lavfi", "-i", "color=s=32x32:r=10:d=2.3"])
            .args(["-itsoffset", "0.3", "-i"])
            .arg(dir.path().join("click.wav"))
            .args(["-map", "0:v", "-map", "1:a", "-c:a", "copy"]);
        media::run(cmd.arg(&late)).unwrap();
        project.assets[0].path = late.clone();
        project.audio.voice_cleanup = false;
        for (id, at, src_in, len) in [
            ("a", 0.0, 0.0, 0.2),
            ("b", 0.2, 0.0, 1.5),
            ("c", 2.0, 0.6, 1.0),
        ] {
            place(&mut project, "sfx", id, "click", at, src_in, len);
        }
        let loud = |samples: &[f32]| -> Vec<usize> {
            (0..samples.len())
                .filter(|&i| samples[i].abs() > 0.3)
                .collect()
        };
        let heard = loud(&left(&project, dir.path(), None));
        let near = |i: usize, t: f64| (i as f64 - t * 48_000.0).abs() <= 48.0;
        assert_eq!(heard.len(), 2, "{heard:?}");
        assert!(near(heard[0], 1.2) && near(heard[1], 2.4), "{heard:?}");
        let pcm = media::pcm_mono(&late, 48_000, None).unwrap();
        assert!(loud(&pcm).iter().all(|&i| near(i, 1.0)), "{:?}", loud(&pcm));
        assert!((pcm.len() as f64 / 48_000.0 - 2.3).abs() < 0.01);
    }

    /// Speech cut with crossfades, cleaned up and ducking the music, with sounds on top: mixed
    /// four clips at a time, or in short commands, it is, to the rounding of the last bit, what one
    /// run makes of it.
    #[test]
    fn a_mix_in_batches_is_the_mix_of_one_run() {
        if media::ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let mut project = Project::new("batches", VideoKind::Vlog, Canvas::vertical());
        let voice = "0.3*sin(2*PI*(200+40*t)*t)*(0.6+0.4*sin(2*PI*3*t))+0.02*(random(0)-0.5)";
        let sources = [
            ("voice", voice, AssetRole::Source),
            ("bed", "0.3*sin(2*PI*330*t)", AssetRole::Music),
            ("hit", "0.8*sin(2*PI*900*t)*exp(-9*t)", AssetRole::Music),
        ];
        for (id, expr, role) in sources {
            sound(&mut project, dir.path(), id, expr, 12.0, role);
        }
        // Lossy speech at another rate, as a camera records it.
        let aac = dir.path().join("voice.m4a");
        let mut cmd = media::ffmpeg_command().unwrap();
        cmd.arg("-i").arg(dir.path().join("voice.wav"));
        media::run(cmd.args(["-ar", "44100", "-ac", "1"]).arg(&aac)).unwrap();
        project.assets[0].path = aac;
        for k in 0..11 {
            let (id, at) = (format!("v{k}"), f64::from(k) * 0.9137);
            place(&mut project, "main", &id, "voice", at, at * 1.07, 1.0);
        }
        for k in 0..3 {
            let (id, at) = (format!("m{k}"), f64::from(k) * 3.31);
            place(&mut project, "music", &id, "bed", at, 0.5, 3.5);
        }
        for k in 0..9 {
            let (id, at) = (format!("h{k}"), 0.2 + f64::from(k) * 0.53);
            place(&mut project, "sfx", &id, "hit", at, 0.0, 1.4);
        }
        for track in &mut project.tracks {
            for (k, item) in track.items.iter_mut().enumerate() {
                let clip = item.clip_mut().unwrap();
                clip.duck = clip.asset == "bed";
                clip.volume = 0.6 + 0.1 * (k % 4) as f32;
                clip.speed = [1.0, 1.25, 0.8][k % 3];
                clip.fade_in = 0.05 * (k % 2) as f64;
                clip.fade_out = 0.07;
            }
        }
        let mixed = |most: (usize, usize)| {
            let (out, seconds) = (dir.path().join("mix.wav"), project.duration());
            let clips = collect(&project, dir.path(), 0.0, seconds).unwrap();
            let whole = |clips: &[Aud]| graph(clips, seconds, &project.audio, "[out]");
            let runs = runs(clips, most, dir.path(), &out, whole).unwrap();
            let (count, long) = (runs.len(), runs.iter().map(line).max());
            assert!(long <= Some(most.1), "a command has {long:?} characters");
            run_all(runs);
            (samples(&out), count)
        };
        let (one, single) = mixed((100, usize::MAX));
        assert_eq!(single, 1);
        assert!(one.iter().any(|s| s.unsigned_abs() > 3_000), "a silent mix");
        for most in [(4, usize::MAX), (100, 3_000)] {
            let (batched, many) = mixed(most);
            assert!(many > 3, "{many} runs");
            assert_eq!(one.len(), batched.len());
            let worst = one.iter().zip(&batched).map(|(a, b)| a.abs_diff(*b)).max();
            assert!(worst <= Some(1), "off by {worst:?}");
        }
    }

    #[test]
    fn only_a_batch_file_has_the_short_limit_of_cmd() {
        for name in ["C:/tools/ffmpeg.cmd", "ffmpeg.CMD", "ffmpeg.bat"] {
            assert!(longest_line(Path::new(name)) < 8_191, "{name}");
        }
        for name in ["C:/tools/ffmpeg.exe", "/opt/homebrew/bin/ffmpeg"] {
            assert_eq!(longest_line(Path::new(name)), usize::MAX, "{name}");
        }
        let long = |path: &str| line(Command::new("ffmpeg.cmd").args(["-i", path]));
        assert_eq!(long("100% mine.mp4"), long("100 mine.mp4") + 8);
    }

    #[test]
    fn a_range_mixed_from_two_seconds_earlier_matches_the_whole_mix() {
        if media::ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let mut project = Project::new("bridge", VideoKind::Vlog, Canvas::vertical());
        let voice = "0.25*sin(2*PI*220*t)*(0.5+0.5*sin(2*PI*3*t))+0.02*(random(0)-0.5)";
        sound(
            &mut project,
            dir.path(),
            "voice",
            voice,
            10.0,
            AssetRole::Voice,
        );
        sound(
            &mut project,
            dir.path(),
            "bed",
            "0.2*sin(2*PI*440*t)",
            20.0,
            AssetRole::Music,
        );
        // Speech with pauses, music ducked under all of it. Without fixed frames into the
        // side-chain compressor this differed from run to run under load, worst without cleanup.
        place(&mut project, "sfx", "v1", "voice", 0.0, 0.0, 4.0);
        place(&mut project, "sfx", "v2", "voice", 5.0, 2.0, 4.0);
        place(&mut project, "sfx", "v3", "voice", 9.5, 4.0, 4.0);
        place(&mut project, "music", "bed", "bed", 0.0, 0.0, 15.0);
        let music = project.tracks.iter_mut().find(|t| t.id == "music").unwrap();
        let ItemBody::Clip(bed) = &mut music.items[0].body else {
            unreachable!()
        };
        bed.duck = true;
        for cleanup in [true, false] {
            project.audio.voice_cleanup = cleanup;
            let whole = left(&project, dir.path(), None);
            for (start, plays, end) in [(1.0, 3.0, 10.0), (6.5, 8.5, 15.0)] {
                let part = left(&project, dir.path(), Some((start, end)));
                let at = |t: f64| (t * 48_000.0).round() as usize;
                let worst = (at(plays)..at(end))
                    .map(|i| (part[i - at(start)] - whole[i]).abs())
                    .fold(0f32, f32::max);
                assert!(
                    worst <= 2.0 / 32768.0,
                    "cleanup {cleanup}, {start}-{end}: off by {worst}"
                );
            }
        }
    }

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
        let mix = |range| {
            let mix = preview_mix(&project, dir.path(), range).unwrap();
            let key = mix.key;
            run_all(mix.commands(dir.path()).unwrap());
            let samples: Vec<f32> = samples(&dir.path().join("mix.wav"))
                .iter()
                .map(|&sample| f32::from(sample) / 32768.0)
                .collect();
            (samples, key)
        };
        let (samples, _) = mix(None);
        assert_eq!(samples.len(), 96_000);
        let peak = |s: &[f32]| s.iter().copied().map(f32::abs).fold(0.0, f32::max);
        assert!(peak(&samples) <= 0.501, "preview must stay below -6 dBFS");
        assert!((peak(&samples[86_400..]) - 0.1).abs() < 0.001);

        // An audition late in the clip must start on the quiet half and stop at its out point.
        let (window, key) = mix(Some((0.6, 0.85)));
        assert!(key.is_none());
        assert_eq!(window.len(), 24_000);
        assert!((peak(&window) - 0.1).abs() < 0.001);
    }
}
