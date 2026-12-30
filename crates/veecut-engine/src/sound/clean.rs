//! Voice clean-up for one clip. A small neural network (RNNoise, inside the `nnnoiseless` crate)
//! takes the noise away, then rumble goes, sharp s sounds get softer and loud and quiet words come
//! closer together. The speech keeps its loudness, so a cleaned clip fits beside one that is not.
//!
//! The network needs about a quarter of a second for a minute, more than a mix may wait each time
//! Play is pressed, so its work is kept in the project's `.cache`: raw 16-bit stereo files that
//! each hold one stretch of one recording, cleaned as much as it goes. The mix lays them over the
//! recording by the clip's amount, which can then change without cleaning anything again.

use std::fs::{self, File};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, anyhow, ensure};
use nnnoiseless::DenoiseState;
use serde::{Deserialize, Serialize};

use crate::agent::in_agent_run;
use crate::fsutil;
use crate::media;
use crate::sfx::{Biquad, Pass};

const RATE: usize = 48_000;
/// Seconds of a recording that are cleaned together. Stretches begin and end on multiples of it,
/// so trimming a clip or cutting it up finds its sound ready.
const PIECE: f64 = 30.0;
/// Seconds before and after a piece that are cleaned with it and thrown away: neighbours fit
/// together because the network and the levels have settled where they meet.
const AROUND: f64 = 3.0;
/// Pieces worked on at once, 50 MB each.
const WORKERS: usize = 4;
/// Part of every file name: raise it when the sound of a cleaned file changes.
pub(crate) const VERSION: u32 = 1;
/// Stretches nobody played for this long are deleted.
const KEEP: Duration = Duration::from_secs(14 * 24 * 3600);

/// A stretch of a recording to clean, in seconds of that file.
#[derive(Clone, Debug)]
pub(crate) struct Stretch {
    pub source: PathBuf,
    /// Size and date of the source, when the system tells them.
    pub stamp: Option<(u64, SystemTime)>,
    pub from: f64,
    pub to: f64,
}

/// A cleaned file, 48 kHz stereo `s16le` without a header.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Cleaned {
    pub path: PathBuf,
    /// The second of the recording it begins at.
    pub from: f64,
}

/// A cleaned file somebody has to make.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Missing {
    source: PathBuf,
    /// Its first piece and the one after its last.
    from: usize,
    to: usize,
    path: PathBuf,
}

impl Missing {
    /// Anybody can start [`serve`]'s child by hand, so it writes only what [`plan`] asks for: files
    /// with these names, right in the `.cache` of a project.
    fn check(&self) -> Result<()> {
        let named = named(self.path.clone()).map(|known| (known.from, known.to));
        let folder = self.path.parent().and_then(Path::file_name);
        ensure!(
            named == Some((self.from, self.to)) && folder.is_some_and(|name| name == ".cache"),
            "{} is no file for a cleaned-up voice",
            self.path.display()
        );
        Ok(())
    }
}

/// The file in `cache` that covers each stretch, in order, and which of them are not there yet.
pub(crate) fn plan(cache: &Path, wanted: &[Stretch]) -> Result<(Vec<Cleaned>, Vec<Missing>)> {
    if wanted.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    fs::create_dir_all(cache).with_context(|| format!("creating {}", cache.display()))?;
    let mut have = known(cache)?;
    let mut need: Vec<_> = wanted
        .iter()
        .map(|s| (key(s), pieces(s), &s.source))
        .filter(|(key, (from, to), _)| covering(&have, *key, *from, *to).is_none())
        .collect();
    need.sort();
    // Neighbouring stretches of one recording are cleaned in one go.
    let mut runs: Vec<(u64, (usize, usize), &PathBuf)> = Vec::new();
    for next in need {
        match runs.last_mut() {
            Some(run) if run.0 == next.0 && next.1.0 <= run.1.1 + 1 => {
                run.1.1 = run.1.1.max(next.1.1);
            }
            _ => runs.push(next),
        }
    }
    if !runs.is_empty() {
        have.retain(|known| !forget(&known.path));
    }
    let mut missing = Vec::new();
    for (key, (from, to), source) in runs {
        let path = cache.join(format!("clean-{key:016x}-{from}-{to}.pcm"));
        missing.push(Missing {
            source: source.clone(),
            from,
            to,
            path: path.clone(),
        });
        have.push(Known {
            key,
            from,
            to,
            path,
        });
    }
    let files = wanted.iter().map(|s| {
        let (from, to) = pieces(s);
        let known = covering(&have, key(s), from, to).expect("there or on its way");
        Cleaned {
            path: known.path.clone(),
            from: known.from as f64 * PIECE,
        }
    });
    Ok((files.collect(), missing))
}

/// Makes the files a plan is missing.
pub(crate) fn make(missing: &[Missing]) -> Result<()> {
    for file in missing {
        make_one(file)
            .with_context(|| format!("cleaning up the voice in {}", file.source.display()))?;
    }
    Ok(())
}

/// The first argument of a child started to clean up voices.
const ARGUMENT: &str = "__clean-voice";

/// This program, once it has called [`serve`].
static PROGRAM: OnceLock<PathBuf> = OnceLock::new();

/// Every VeeCut program calls this first in `main`. In a child started to clean up voices it does
/// that and exits. Anywhere else it lets a preview clean up voices beside the picture, where it
/// can be stopped; a program that never calls it cleans them up before the preview mix starts.
pub fn serve() {
    let mut args = std::env::args_os().skip(1);
    if args.next().is_some_and(|arg| arg == ARGUMENT) {
        let job = args.next().unwrap_or_default();
        let done = serde_json::from_str::<Vec<Missing>>(&job.to_string_lossy())
            .map_err(anyhow::Error::from)
            .and_then(|missing| {
                ensure!(!in_agent_run(), "agents cannot run this");
                missing.iter().try_for_each(Missing::check)?;
                make(&missing)
            });
        if let Err(error) = &done {
            eprintln!("{error:#}");
        }
        std::process::exit(i32::from(done.is_err()));
    }
    if let Ok(program) = std::env::current_exe() {
        let _ = PROGRAM.set(program);
    }
}

/// A command that makes the missing files. `None` when this program cannot start one.
pub(crate) fn command(missing: &[Missing]) -> Result<Option<Command>> {
    let Some(program) = PROGRAM.get() else {
        return Ok(None);
    };
    let mut command = Command::new(program);
    command.arg(ARGUMENT).arg(serde_json::to_string(missing)?);
    // macOS keeps freed memory for later otherwise: 800 MB for an hour of sound instead of 120.
    command.env("MallocLargeCache", "0");
    Ok(Some(command))
}

/// The pieces a stretch lies in, from the first to the one after the last.
fn pieces(s: &Stretch) -> (usize, usize) {
    let from = (s.from.max(0.0) / PIECE) as usize;
    (from, ((s.to / PIECE).ceil() as usize).max(from + 1))
}

fn key(s: &Stretch) -> u64 {
    let mut hash = DefaultHasher::new();
    (VERSION, &s.source, s.stamp).hash(&mut hash);
    hash.finish()
}

/// A cleaned file and what its name says about it.
struct Known {
    key: u64,
    from: usize,
    to: usize,
    path: PathBuf,
}

/// The cleaned files in `cache`, the shortest first.
fn known(cache: &Path) -> Result<Vec<Known>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(cache).with_context(|| format!("reading {}", cache.display()))? {
        files.extend(named(entry?.path()));
    }
    files.sort_by_key(|known| (known.to - known.from, known.from));
    Ok(files)
}

fn named(path: PathBuf) -> Option<Known> {
    let name = path.file_name()?.to_str()?;
    let mut parts = name
        .strip_prefix("clean-")?
        .strip_suffix(".pcm")?
        .split('-');
    let key = u64::from_str_radix(parts.next()?, 16).ok()?;
    let (from, to) = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
    (from < to).then_some(Known {
        key,
        from,
        to,
        path,
    })
}

fn covering(files: &[Known], key: u64, from: usize, to: usize) -> Option<&Known> {
    let covers = |known: &&Known| known.key == key && known.from <= from && known.to >= to;
    let found = files.iter().find(covers)?;
    // Its date says when it was last played.
    let _ = File::options()
        .write(true)
        .open(&found.path)
        .and_then(|file| file.set_modified(SystemTime::now()));
    Some(found)
}

/// Deletes a file nobody played for a long time.
fn forget(path: &Path) -> bool {
    let age = fs::metadata(path)
        .and_then(|meta| meta.modified())
        .map(|at| at.elapsed().unwrap_or_default());
    age.is_ok_and(|age| age > KEEP) && fs::remove_file(path).is_ok()
}

/// What a file is called while it is made.
const PART: &str = ".cleaning-";

/// The file appears when it is complete. It ends where the recording does, however far the
/// project says that one goes: the mix fills up what is missing with silence.
fn make_one(file: &Missing) -> Result<()> {
    let Missing { source, path, .. } = file;
    let folder = path.parent().unwrap_or(path);
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        // What a killed run left behind.
        let ours = entry.file_name().to_string_lossy().starts_with(PART);
        if ours && fsutil::untouched(&entry.path()) {
            let _ = fs::remove_file(entry.path());
        }
    }
    let part = fsutil::part_file(folder, PART, ".pcm")?;
    let mut out = BufWriter::new(part.as_file());
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get().min(WORKERS));
    // The network does not end one piece quite like it begins the next: they fade into each other.
    let mut tail: Vec<f32> = Vec::new();
    'pieces: for first in (file.from..file.to).step_by(workers) {
        let done: Vec<Result<Vec<f32>>> = std::thread::scope(|s| {
            let jobs: Vec<_> = (first..file.to.min(first + workers))
                .map(|piece| s.spawn(move || clean_piece(source, piece)))
                .collect();
            let join = |job: std::thread::ScopedJoinHandle<_>| {
                job.join().unwrap_or_else(|_| Err(anyhow!("it crashed")))
            };
            jobs.into_iter().map(join).collect()
        });
        for piece in done {
            let mut piece = piece?;
            if piece.is_empty() {
                break 'pieces;
            }
            for (i, (to, from)) in piece.iter_mut().zip(&tail).enumerate() {
                *to = from + (*to - from) * (i / 2) as f32 / FADE as f32;
            }
            tail = piece.split_off(piece.len() - FADE * 2);
            for sample in piece {
                out.write_all(&((sample * 32768.0).round() as i16).to_le_bytes())?;
            }
        }
    }
    out.flush()?;
    drop(out);
    match fsutil::put_in_place(part.into_temp_path(), |part| part.persist(path)) {
        // Windows keeps the same file when another mix is reading it.
        Err(_) if path.is_file() => Ok(()),
        done => done.with_context(|| format!("saving {}", path.display())),
    }
}

/// Samples over which one piece fades into the next, 10 ms.
const FADE: usize = 480;

/// One piece and [`FADE`] more samples in stereo, silent after the end of the recording. Empty when
/// the recording is over before the piece begins.
fn clean_piece(source: &Path, piece: usize) -> Result<Vec<f32>> {
    let start = piece as f64 * PIECE;
    let begin = (start - AROUND).max(0.0);
    let samples = media::pcm(
        source,
        RATE as u32,
        2,
        Some((begin, start + PIECE + AROUND)),
    )?;
    let skip = ((start - begin) * RATE as f64).round() as usize;
    if samples.len() / 2 <= skip {
        return Ok(Vec::new());
    }
    let pairs = samples.as_chunks::<2>().0.iter();
    let (mut left, mut right): (Vec<f32>, Vec<f32>) = pairs.map(|s| (s[0], s[1])).unzip();
    drop(samples);
    let same = left == right;
    denoise(&mut left);
    if same {
        right.clone_from(&left);
    } else {
        denoise(&mut right);
    }
    even_out(&mut left, &mut right);
    let length = (PIECE * RATE as f64) as usize + FADE;
    let at = |channel: &[f32], i: usize| channel.get(i).copied().unwrap_or(0.0);
    Ok((skip..skip + length)
        .flat_map(|i| [at(&left, i), at(&right, i)])
        .collect())
}

/// Takes the noise out of one channel.
fn denoise(x: &mut Vec<f32>) {
    const FRAME: usize = DenoiseState::FRAME_SIZE;
    let length = x.len();
    // What comes out is one frame late, so one more goes in.
    x.resize(length.next_multiple_of(FRAME) + FRAME, 0.0);
    x.iter_mut().for_each(|s| *s *= 32768.0);
    let mut state = DenoiseState::new();
    let mut frame = [0f32; FRAME];
    let frames = x.len() / FRAME;
    for i in 0..frames {
        state.process_frame(&mut frame, &x[i * FRAME..(i + 1) * FRAME]);
        if i > 0 {
            let to = &mut x[(i - 1) * FRAME..i * FRAME];
            to.iter_mut()
                .zip(&frame)
                .for_each(|(to, s)| *to = s / 32768.0);
        }
    }
    x.truncate(length);
}

/// Samples that share one gain, 5 ms.
const BLOCK: usize = RATE / 200;

/// High-pass, de-esser and compressor. Both channels get the same gains, so nobody moves from left
/// to right. Everything is judged against the loudness of the speech around it, so quiet and loud
/// recordings are treated alike.
fn even_out(left: &mut [f32], right: &mut [f32]) {
    /// Below this there are no letters, only rumble and handling.
    const RUMBLE: f64 = 80.0;
    /// Where the sharpness of an s begins.
    const SHARP: f64 = 5_500.0;
    let mut dull = [Vec::new(), Vec::new()];
    for (x, dull) in [&mut *left, &mut *right].into_iter().zip(&mut dull) {
        let mut high_pass = Biquad::new(Pass::High, RUMBLE, 0.707);
        let mut low_pass = Biquad::new(Pass::Low, SHARP, 0.707);
        for s in x.iter_mut() {
            let clear = high_pass.run(f64::from(*s));
            *s = clear as f32;
            dull.push(low_pass.run(clear) as f32);
        }
    }
    let power = |value: &dyn Fn(usize) -> f32| -> Vec<f64> {
        let blocks: Vec<usize> = (0..left.len()).step_by(BLOCK).collect();
        let sum = |&from: &usize| {
            let block = from..(from + BLOCK).min(left.len());
            let n = block.len();
            block.map(|i| f64::from(value(i)).powi(2)).sum::<f64>() / n as f64
        };
        blocks.iter().map(sum).collect()
    };
    let full = power(&|i| (left[i] + right[i]) * 0.5);
    let sharp = power(&|i| (left[i] - dull[0][i] + right[i] - dull[1][i]) * 0.5);
    let speech = speech_level(&full);

    // An s is as loud as a vowel only when the microphone is close or cheap: at most -8 dB.
    let soften: Vec<f64> = (sharp.iter().zip(&speech))
        .map(|(sharp, speech)| (0.16 * speech / sharp.max(1e-12)).sqrt().clamp(0.5, 1.0))
        .collect();
    let gains = compress(&full, &speech);
    let (mut soften, mut gains) = (Glide::new(&soften), Glide::new(&gains));
    for i in 0..left.len() {
        let (soften, gain) = (soften.next(), gains.next());
        for (x, dull) in [(&mut left[i], dull[0][i]), (&mut right[i], dull[1][i])] {
            *x = (dull + (*x - dull) * soften) * gain;
        }
    }
}

/// The mean of `values` over the [`AROUND`] seconds before and after each block.
fn around(values: impl Iterator<Item = f64>) -> Vec<f64> {
    let mut sums = vec![0.0];
    for value in values {
        sums.push(sums[sums.len() - 1] + value);
    }
    let reach = (AROUND * RATE as f64) as usize / BLOCK;
    let blocks = sums.len() - 1;
    (0..blocks)
        .map(|b| {
            let (from, to) = (b.saturating_sub(reach), (b + reach + 1).min(blocks));
            (sums[to] - sums[from]) / (to - from) as f64
        })
        .collect()
}

/// The power of the speech around each block: pauses do not count.
fn speech_level(power: &[f64]) -> Vec<f64> {
    let mean = around(power.iter().copied());
    let talks = || power.iter().zip(&mean).map(|(p, mean)| *p > 0.1 * mean);
    let loud = around(
        talks()
            .zip(power)
            .map(|(talks, p)| if talks { *p } else { 0.0 }),
    );
    let share = around(talks().map(|talks| f64::from(u8::from(talks))));
    loud.iter()
        .zip(share)
        .map(|(loud, share)| loud / share.max(1e-9))
        .collect()
}

/// A gain for each block that brings loud and quiet words closer together: 2.5 to 1 near the level
/// of the speech, nothing for what is far below it, which is breath and room.
fn compress(power: &[f64], speech: &[f64]) -> Vec<f64> {
    let step = |seconds: f64| 1.0 - (-(BLOCK as f64) / RATE as f64 / seconds).exp();
    let (rise, fall) = (step(0.01), step(0.15));
    let db = |power: f64| 10.0 * power.max(1e-10).log10();
    let mut level = db(0.0);
    let gains: Vec<f64> = (power.iter().zip(speech))
        .map(|(power, speech)| {
            let now = db(*power);
            level += (now - level) * if now > level { rise } else { fall };
            let over = level - db(*speech);
            let gain = match over {
                over if over > -12.0 => -0.6 * over,
                // From +7 dB back to nothing at 24 dB under the speech.
                over => 7.2 * ((over + 24.0) / 12.0).clamp(0.0, 1.0),
            };
            10f64.powf(gain.clamp(-9.0, 4.0) / 20.0)
        })
        .collect();
    // As loud as before.
    let before = around(power.iter().copied());
    let after = around(power.iter().zip(&gains).map(|(p, g)| p * g * g));
    (gains.iter().zip(before.iter().zip(&after)))
        .map(|(gain, (before, after))| match *after > 1e-12 {
            true => gain * (before / after).sqrt(),
            false => 1.0,
        })
        .collect()
}

/// Gains of blocks turned into gains of samples, without steps.
struct Glide<'a> {
    gains: &'a [f64],
    at: usize,
}

impl<'a> Glide<'a> {
    fn new(gains: &'a [f64]) -> Self {
        Glide { gains, at: 0 }
    }

    fn next(&mut self) -> f32 {
        let (block, within) = (self.at / BLOCK, self.at % BLOCK);
        self.at += 1;
        let gain = self.gains[block];
        let next = self.gains.get(block + 1).copied().unwrap_or(gain);
        (gain + (next - gain) * within as f64 / BLOCK as f64) as f32
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The voice of the sample recording as `dir/voice.wav`, with noise as loud as `noise`.
    pub(crate) fn speech(dir: &Path, name: &str, noise: f64) -> PathBuf {
        let voice = dir.join("voice.m4a");
        fs::write(&voice, include_bytes!("../../assets/sample/voice.m4a")).unwrap();
        let path = dir.join(name);
        let mut cmd = media::ffmpeg_command().unwrap();
        cmd.arg("-y")
            .arg("-i")
            .arg(&voice)
            .args(["-f", "lavfi", "-i"]);
        cmd.arg(format!("anoisesrc=c=pink:r=48000:a={noise}:s=7"));
        cmd.args(["-filter_complex", "[0:a]aresample=48000,aformat=channel_layouts=mono[v];[v][1:a]amix=inputs=2:normalize=0:duration=first"]);
        media::run(cmd.arg(&path)).unwrap();
        path
    }

    /// The level in dB of each 50 ms, from quiet to loud.
    pub(crate) fn levels(samples: &[f32]) -> Vec<f32> {
        let mut levels: Vec<f32> = samples
            .as_chunks::<2_400>()
            .0
            .iter()
            .map(|w| {
                10.0 * (w.iter().map(|s| s * s).sum::<f32>() / 2_400.0)
                    .max(1e-12)
                    .log10()
            })
            .collect();
        levels.sort_by(f32::total_cmp);
        levels
    }

    fn stretch(source: &Path, from: f64, to: f64) -> Stretch {
        let meta = fs::metadata(source).unwrap();
        Stretch {
            source: source.into(),
            stamp: Some((meta.len(), meta.modified().unwrap())),
            from,
            to,
        }
    }

    /// The left channel of a cleaned file.
    fn left(file: &Cleaned) -> Vec<f32> {
        let bytes = fs::read(&file.path).unwrap();
        let frames = bytes.as_chunks::<4>().0.iter();
        frames
            .map(|f| f32::from(i16::from_le_bytes([f[0], f[1]])) / 32768.0)
            .collect()
    }

    #[test]
    fn the_noise_goes_and_the_speech_stays_where_and_as_loud_as_it_was() {
        if media::ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let quiet = speech(dir.path(), "quiet.wav", 0.0);
        let noisy = speech(dir.path(), "noisy.wav", 0.03);
        let read = |path: &Path| -> Vec<f32> {
            let both = media::pcm(path, 48_000, 2, None).unwrap();
            both.as_chunks::<2>().0.iter().map(|s| s[0]).collect()
        };
        let (quiet, before) = (read(&quiet), read(&noisy));
        let wanted = [stretch(&noisy, 0.0, before.len() as f64 / 48_000.0)];
        let (files, missing) = plan(&dir.path().join("cache"), &wanted).unwrap();
        make(&missing).unwrap();
        let mut after = left(&files[0]);
        after.truncate(before.len());

        let (was, now) = (levels(&before), levels(&after));
        let at = |levels: &[f32], part: f64| levels[(levels.len() as f64 * part) as usize];
        assert!(
            at(&now, 0.1) < at(&was, 0.1) - 20.0,
            "floor {} to {}",
            at(&was, 0.1),
            at(&now, 0.1)
        );
        let loudness = |x: &[f32]| 10.0 * (x.iter().map(|s| s * s).sum::<f32>()).log10();
        let change = loudness(&after) - loudness(&quiet);
        assert!(change.abs() < 1.5, "{change} dB louder");
        // Compared a millisecond at a time from 5 ms early to 5 ms late.
        let fits = |by: i64| -> f32 {
            let from = 48_000 * 2;
            (from..from + 48_000 * 5)
                .map(|i| after[i] * quiet[(i as i64 + by) as usize])
                .sum()
        };
        let best = (-5..=5)
            .max_by(|a, b| fits(a * 48).total_cmp(&fits(b * 48)))
            .unwrap();
        assert_eq!(best, 0, "milliseconds early");
    }

    /// Trimming, splitting and moving a clip must not clean it again; another recording under the
    /// same name must be cleaned.
    #[test]
    fn a_stretch_is_cleaned_once() {
        if media::ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache");
        let voice = speech(dir.path(), "voice.wav", 0.01);
        let (files, missing) = plan(&cache, &[stretch(&voice, 2.0, 9.0)]).unwrap();
        assert_eq!(missing.len(), 1);
        make(&missing).unwrap();
        let halves = [stretch(&voice, 3.0, 4.5), stretch(&voice, 5.0, 11.0)];
        let (again, missing) = plan(&cache, &halves).unwrap();
        assert!(missing.is_empty());
        assert_eq!(again, [files[0].clone(), files[0].clone()]);

        // Two clips of one recording that lie close together are one job.
        let later = [stretch(&voice, 20.0, 40.0), stretch(&voice, 70.0, 80.0)];
        let (files, missing) = plan(&cache, &later).unwrap();
        assert_eq!((missing.len(), missing[0].from, missing[0].to), (1, 0, 3));
        assert_eq!(files[0], files[1]);

        let changed = Stretch {
            stamp: Some((1, SystemTime::UNIX_EPOCH)),
            ..stretch(&voice, 2.0, 9.0)
        };
        assert_eq!(plan(&cache, &[changed]).unwrap().1.len(), 1);
    }

    /// A project can say that a clip goes on for days.
    #[test]
    fn cleaning_stops_where_the_recording_does() {
        if media::ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let voice = speech(dir.path(), "voice.wav", 0.01);
        for (name, from) in [("whole", 0.0), ("after the end", 3_600.0)] {
            let long = stretch(&voice, from, from + 600.0);
            let (files, missing) = plan(&dir.path().join(name), &[long]).unwrap();
            make(&missing).unwrap();
            let size = fs::metadata(&files[0].path).unwrap().len();
            // One piece is 5.8 MB.
            assert!(size < 6_000_000, "{name}: {size} bytes");
        }
    }

    #[test]
    fn a_child_writes_only_cleaned_voices_in_a_cache() {
        let ok = |path: &str, from, to| {
            let source = "voice.wav".into();
            let path = path.into();
            let file = Missing {
                source,
                from,
                to,
                path,
            };
            file.check().is_ok()
        };
        let name = "clean-00000000000000ff-0-2.pcm";
        assert!(ok(&format!("/ws/projects/talk/.cache/{name}"), 0, 2));
        for (path, from, to) in [
            ("/home/me/thesis.docx", 0, 2),
            ("/ws/projects/talk/.cache/thesis.docx", 0, 2),
            (&format!("/home/me/{name}"), 0, 2),
            (&format!("/ws/projects/talk/.cache/more/{name}"), 0, 2),
            (&format!("/ws/projects/talk/.cache/{name}"), 0, 9_000),
        ] {
            assert!(!ok(path, from, to), "{path}");
        }
    }

    /// `VEECUT_CLEAN=a.mp4,b.wav cargo test -p veecut-engine --lib sound::clean::tests::table -- --ignored --nocapture`
    /// writes each recording's first minutes cleaned up beside the temp files and how long it took.
    #[test]
    #[ignore = "a measurement on recordings named in VEECUT_CLEAN"]
    fn table() {
        let out = PathBuf::from(std::env::var_os("VEECUT_CLEAN_OUT").expect("VEECUT_CLEAN_OUT"));
        for source in std::env::var("VEECUT_CLEAN")
            .expect("VEECUT_CLEAN")
            .split(',')
        {
            let source = Path::new(source);
            let seconds = media::probe(source).unwrap().duration;
            let (files, missing) = plan(&out, &[stretch(source, 0.0, seconds)]).unwrap();
            let began = std::time::Instant::now();
            make(&missing).unwrap();
            let took = began.elapsed().as_secs_f64();
            println!(
                "{}\t{}\t{seconds:.1} s\t{took:.2} s, {:.2} s a minute",
                source.display(),
                files[0].path.display(),
                took * 60.0 / seconds
            );
        }
    }
}
