//! Recording a voice-over from the microphone.
//!
//! [`Recording`] writes what the microphone hears into a 48 kHz mono WAV and tells how loud it is
//! while it does. Nothing here plays a sound, draws a picture or leaves the computer.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail, ensure};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, DeviceType, ErrorKind, FromSample, SampleFormat, SizedSample, StreamConfig};
use serde_json::json;
use tempfile::TempPath;

use crate::fsutil;
use crate::media;
use crate::ops::{self, Op};
use crate::project::{AssetRole, Item, Project, TrackKind};
use crate::recipes;
use crate::workspace::Workspace;

/// Samples a second of a finished recording, as in every mix.
const RATE: u32 = 48_000;
/// How long the pieces are that a file is heard in.
const BLOCK: Duration = Duration::from_millis(10);
/// What the file of a recording is called until it is finished.
const PART: &str = ".recording-";

const NONE: &str = "There is no microphone. Plug one in and try again.";
const UNPLUGGED: &str = "The microphone is gone. What it heard until then is kept.";
const BUSY: &str = "Another app is using the microphone. Close it and try again.";
/// A system that does not let VeeCut listen may hand over silence instead of an error.
const NOT_ALLOWED: &str = if cfg!(target_os = "macos") {
    "No sound comes from the microphone. Allow it for VeeCut in System Settings, Privacy & Security, Microphone."
} else if cfg!(windows) {
    "No sound comes from the microphone. Allow it for desktop apps in Settings, Privacy & security, Microphone."
} else {
    "No sound comes from the microphone. Check that it is on in the sound settings."
};

/// The names of the microphones, the system's own choice first.
pub fn microphones() -> Vec<String> {
    all().into_iter().map(|(name, _)| name).collect()
}

fn all() -> Vec<(String, Device)> {
    let host = cpal::default_host();
    let mut found: Vec<(String, Device)> = Vec::new();
    let others = host.input_devices().into_iter().flatten();
    for device in host.default_input_device().into_iter().chain(others) {
        let Ok(about) = device.description() else {
            continue;
        };
        if !found.iter().any(|(name, _)| name == about.name()) {
            found.push((about.name().to_owned(), device));
        }
    }
    found
}

/// Which of the microphones `names` is meant: the first, or the one whose name has `wanted` in it.
fn choose(names: &[String], wanted: Option<&str>) -> Result<usize> {
    if names.is_empty() {
        bail!(NONE);
    }
    let Some(wanted) = wanted else { return Ok(0) };
    let lower = wanted.trim().to_lowercase();
    let same = |name: &String| name.to_lowercase() == lower;
    let like = |name: &String| name.to_lowercase().contains(&lower);
    (names.iter().position(same))
        .or_else(|| names.iter().position(like))
        .with_context(|| {
            format!(
                "There is no microphone called {wanted:?}. There is: {}.",
                names.join(", ")
            )
        })
}

/// Whether the computer plays through headphones, `None` when it does not say. A microphone next
/// to loudspeakers records the video a second time.
pub fn headphones() -> Option<bool> {
    let about = cpal::default_host()
        .default_output_device()?
        .description()
        .ok()?;
    match about.device_type() {
        DeviceType::Headphones | DeviceType::Headset | DeviceType::HearingAid => return Some(true),
        DeviceType::Speaker => return Some(false),
        _ => {}
    }
    let name = about.name().to_lowercase();
    let any = |words: &[&str]| words.iter().any(|word| name.contains(word));
    if any(&["headphone", "headset", "airpods", "buds", "earphone"]) {
        Some(true)
    } else if any(&["speaker"]) {
        Some(false)
    } else {
        None
    }
}

/// A finished recording: a 48 kHz mono 16-bit WAV.
#[derive(Clone, Debug, PartialEq)]
pub struct Take {
    pub path: PathBuf,
    pub seconds: f64,
}

/// Where the sound comes from.
enum Source {
    Microphone(cpal::Stream),
    /// A sound file, until this is set.
    File(Arc<AtomicBool>),
}

/// A microphone that is open. Dropped without [`Recording::stop`], it leaves no file.
pub struct Recording {
    source: Source,
    tape: Tape,
}

impl Recording {
    /// Opens the microphone whose name has `microphone` in it, or the system's own, and records
    /// into the new file `wav`. Opening takes up to half a second, so do it on a worker thread.
    /// Every error is a sentence for the person.
    pub fn start(wav: &Path, microphone: Option<&str>) -> Result<Recording> {
        let mut found = all();
        let names: Vec<String> = found.iter().map(|(name, _)| name.clone()).collect();
        let device = found.swap_remove(choose(&names, microphone)?).1;
        let supported = device.default_input_config().map_err(refused)?;
        // Most microphones can do 48 kHz, which saves a conversion.
        let supported = device
            .supported_input_configs()
            .into_iter()
            .flatten()
            .filter(|c| {
                c.channels() == supported.channels()
                    && c.sample_format() == supported.sample_format()
            })
            .find_map(|c| c.try_with_sample_rate(RATE))
            .unwrap_or(supported);
        let (tape, tx) = Tape::new(wav, supported.sample_rate())?;
        let ear = Ear {
            heard: Arc::clone(&tape.heard),
            channels: usize::from(supported.channels()).max(1),
            tx,
        };
        let config = supported.config();
        let stream = match supported.sample_format() {
            SampleFormat::F32 => listen::<f32>(&device, config, ear),
            SampleFormat::I16 => listen::<i16>(&device, config, ear),
            SampleFormat::I24 => listen::<cpal::I24>(&device, config, ear),
            SampleFormat::I32 => listen::<i32>(&device, config, ear),
            SampleFormat::U16 => listen::<u16>(&device, config, ear),
            SampleFormat::U8 => listen::<u8>(&device, config, ear),
            other => bail!("The microphone sends {other} samples, which VeeCut cannot read."),
        }
        .map_err(refused)?;
        stream.play().map_err(refused)?;
        Ok(Recording {
            source: Source::Microphone(stream),
            tape,
        })
    }

    /// Hears the WAV file `sound` as it plays instead of a microphone, then silence: for tests and
    /// screenshots, where nobody speaks and nothing may ask for permission.
    pub fn of_file(wav: &Path, sound: &Path) -> Result<Recording> {
        let mut file = hound::WavReader::open(sound)
            .with_context(|| format!("opening {}", sound.display()))?;
        let spec = file.spec();
        ensure!(
            (spec.sample_format, spec.bits_per_sample) == (hound::SampleFormat::Int, 16),
            "{} is not a 16-bit WAV file",
            sound.display()
        );
        let samples: Vec<i16> = file.samples().collect::<Result<_, _>>()?;
        let (tape, tx) = Tape::new(wav, spec.sample_rate)?;
        let ear = Ear {
            heard: Arc::clone(&tape.heard),
            channels: usize::from(spec.channels).max(1),
            tx,
        };
        let over = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&over);
        // As many blocks a second as a microphone sends.
        let block = (spec.sample_rate / 100) as usize * ear.channels;
        std::thread::spawn(move || {
            let began = Instant::now();
            for n in 0u32.. {
                std::thread::sleep((began + BLOCK * n).saturating_duration_since(Instant::now()));
                if stopped.load(Relaxed) {
                    return;
                }
                let from = (n as usize * block).min(samples.len());
                let heard = &samples[from..(from + block).min(samples.len())];
                let quiet = std::iter::repeat_n(1e-4, block - heard.len());
                ear.hear(heard.iter().map(|&s| f32::from(s) / 32768.0).chain(quiet));
            }
        });
        Ok(Recording {
            source: Source::File(over),
            tape,
        })
    }

    /// The loudest it was since the last call, from 0 to 1, also while paused.
    pub fn level(&self) -> f32 {
        f32::from_bits(self.tape.heard.level.swap(0, Relaxed))
    }

    /// The length of the recording so far.
    pub fn seconds(&self) -> f64 {
        self.tape.seconds()
    }

    /// While it is paused the microphone stays open and nothing is written: for a break, or for a
    /// count-in after which the first word is not lost to a microphone that wakes up slowly.
    pub fn pause(&self, paused: bool) {
        self.tape.heard.paused.store(paused, Relaxed);
    }

    /// What is wrong with the microphone, in one sentence: it was unplugged, or for a second it
    /// gave perfect silence, which is what a system does that does not let VeeCut listen.
    pub fn problem(&self) -> Option<String> {
        self.tape.problem()
    }

    /// Ends the recording and saves it. When nothing at all was heard there is no file, and the
    /// error is [`Recording::problem`]'s sentence.
    pub fn stop(self) -> Result<Take> {
        self.source.end();
        self.tape.finish()
    }
}

impl Source {
    fn end(&self) {
        match self {
            Source::Microphone(stream) => {
                let _ = stream.pause();
            }
            Source::File(over) => over.store(true, Relaxed),
        }
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        self.end();
    }
}

/// The sentence for a microphone that does not open.
fn refused(error: cpal::Error) -> anyhow::Error {
    match error.kind() {
        ErrorKind::PermissionDenied => anyhow!(NOT_ALLOWED),
        ErrorKind::DeviceBusy => anyhow!(BUSY),
        ErrorKind::DeviceNotAvailable => anyhow!(NONE),
        _ => anyhow!("The microphone did not open: {error}"),
    }
}

fn listen<T>(device: &Device, config: StreamConfig, ear: Ear) -> Result<cpal::Stream, cpal::Error>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let heard = Arc::clone(&ear.heard);
    device.build_input_stream(
        config,
        move |samples: &[T], _: &cpal::InputCallbackInfo| {
            ear.hear(samples.iter().map(|s| f32::from_sample_(*s)));
        },
        move |error: cpal::Error| {
            let lost = match error.kind() {
                ErrorKind::DeviceNotAvailable | ErrorKind::StreamInvalidated => UNPLUGGED,
                ErrorKind::PermissionDenied => NOT_ALLOWED,
                // A gap of some milliseconds, or the system moved to another microphone.
                _ => return,
            };
            if let Ok(mut slot) = heard.lost.lock() {
                slot.get_or_insert(lost);
            }
        },
        None,
    )
}

/// What the microphone's thread tells the others.
#[derive(Default)]
struct Heard {
    /// The bits of the loudest sample since somebody looked. Positive floats sort like their bits.
    level: AtomicU32,
    /// Samples that arrived, and those of them that were recorded.
    all: AtomicU64,
    kept: AtomicU64,
    /// One of them was not perfect silence.
    sound: AtomicBool,
    paused: AtomicBool,
    lost: Mutex<Option<&'static str>>,
}

/// The end of the microphone's thread.
struct Ear {
    heard: Arc<Heard>,
    channels: usize,
    tx: mpsc::Sender<Vec<f32>>,
}

impl Ear {
    // ponytail: takes memory on the audio thread, about a hundred small blocks a second; a ring
    // buffer if a slow computer ever drops samples.
    fn hear(&self, samples: impl Iterator<Item = f32>) {
        let mut mono = Vec::with_capacity(samples.size_hint().0 / self.channels);
        let (mut sum, mut n) = (0.0, 0);
        for sample in samples {
            sum += sample;
            n += 1;
            if n == self.channels {
                mono.push(sum / n as f32);
                (sum, n) = (0.0, 0);
            }
        }
        let peak = mono.iter().fold(0f32, |peak, s| peak.max(s.abs())).min(1.0);
        self.heard.level.fetch_max(peak.to_bits(), Relaxed);
        self.heard.all.fetch_add(mono.len() as u64, Relaxed);
        if peak > 0.0 {
            self.heard.sound.store(true, Relaxed);
        }
        if !self.heard.paused.load(Relaxed) {
            self.heard.kept.fetch_add(mono.len() as u64, Relaxed);
            let _ = self.tx.send(mono);
        }
    }
}

/// The file being recorded, at the microphone's own rate until it is finished.
struct Tape {
    heard: Arc<Heard>,
    writer: JoinHandle<Result<()>>,
    rate: u32,
    part: TempPath,
    path: PathBuf,
}

impl Tape {
    /// The tape and the end that samples go in at. It is over when that end is dropped.
    fn new(wav: &Path, rate: u32) -> Result<(Tape, mpsc::Sender<Vec<f32>>)> {
        let folder = match wav.parent() {
            Some(folder) if !folder.as_os_str().is_empty() => folder,
            _ => Path::new("."),
        };
        let part = fsutil::part_file(folder, PART, ".wav")?;
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let (file, part) = part.into_parts();
        let mut out = hound::WavWriter::new(std::io::BufWriter::new(file), spec)?;
        let (tx, rx) = mpsc::channel::<Vec<f32>>();
        let writer = std::thread::spawn(move || {
            let mut unsaved = 0;
            for block in rx {
                unsaved += block.len();
                for sample in block {
                    out.write_sample((sample.clamp(-1.0, 1.0) * 32767.0) as i16)
                        .context("saving the recording")?;
                }
                // Once a second, so that a computer that goes off takes no more than that along.
                if unsaved >= rate as usize {
                    out.flush().context("saving the recording")?;
                    unsaved = 0;
                }
            }
            out.finalize().context("saving the recording")
        });
        let tape = Tape {
            heard: Arc::default(),
            writer,
            rate,
            part,
            path: wav.to_owned(),
        };
        Ok((tape, tx))
    }

    fn seconds(&self) -> f64 {
        self.heard.kept.load(Relaxed) as f64 / f64::from(self.rate)
    }

    fn problem(&self) -> Option<String> {
        if let Some(lost) = self.heard.lost.lock().ok().and_then(|lost| *lost) {
            return Some(lost.into());
        }
        let silent = !self.heard.sound.load(Relaxed);
        (silent && self.heard.all.load(Relaxed) >= u64::from(self.rate)).then(|| NOT_ALLOWED.into())
    }

    fn finish(self) -> Result<Take> {
        let problem = self.problem();
        let seconds = self.seconds();
        let Tape {
            heard,
            writer,
            rate,
            part,
            path,
        } = self;
        let written = writer
            .join()
            .unwrap_or_else(|_| Err(anyhow!("The recording crashed.")));
        if !heard.sound.load(Relaxed) || seconds == 0.0 {
            bail!(problem.unwrap_or_else(|| "The recording ended before it began.".into()));
        }
        let failed = match written {
            Err(error) => Some((error, part)),
            Ok(()) if rate != RATE => convert(&part, &path).err().map(|error| (error, part)),
            Ok(()) => fsutil::put_in_place(part, |part| part.persist(&path))
                .err()
                .map(|refused| {
                    let saving = format!("saving {}", path.display());
                    (anyhow!(refused.error).context(saving), refused.path)
                }),
        };
        if let Some((error, mut part)) = failed {
            // Nobody can say it again the same way. `recover` finishes it another time.
            part.disable_cleanup(true);
            return Err(error.context(format!(
                "Could not finish the recording. What was heard is kept in {}",
                part.display()
            )));
        }
        Ok(Take { path, seconds })
    }
}

/// Convert beside the take. A failed ffmpeg run must never truncate or remove the destination.
fn convert(from: &Path, to: &Path) -> Result<()> {
    let folder = from.parent().context("finding the recording folder")?;
    let converted = fsutil::part_file(folder, ".converting-", ".wav")?.into_temp_path();
    let mut cmd = media::ffmpeg_command()?;
    cmd.args(["-y", "-i"]).arg(from);
    cmd.args(["-ar", &RATE.to_string(), "-c:a", "pcm_s16le"]);
    media::run(cmd.arg(&converted)).context("converting the recording")?;
    ensure!(!to.is_symlink(), "cannot save a recording through a link");
    fsutil::ensure_writable(to)?;
    fsutil::put_in_place(converted, |tmp| tmp.persist(to))
        .with_context(|| format!("saving {}", to.display()))
}

/// Finishes the recordings of a project that were cut off, by a computer that went off or a VeeCut
/// that crashed, or could not be saved, and returns them as takes. One that somebody still makes is
/// left alone, and so is one that cannot be saved this time either.
pub fn recover(project_dir: &Path) -> Vec<Take> {
    let cut_off = |path: &Path| {
        let name = path.file_name()?.to_str()?;
        let idle = std::fs::metadata(path)
            .ok()?
            .modified()
            .ok()?
            .elapsed()
            .ok()?;
        (name.starts_with(PART) && idle > Duration::from_secs(10)).then_some(())
    };
    let mut found: Vec<PathBuf> = std::fs::read_dir(project_dir.join("media"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| cut_off(path).is_some())
        .collect();
    found.sort();
    let save = |part: PathBuf| {
        // A failed read or an unfinished WAV header does not mean the file is empty.
        let meta = std::fs::symlink_metadata(&part).ok()?;
        if !meta.is_file() {
            return None;
        }
        if meta.len() == 0 {
            let _ = std::fs::remove_file(&part);
            return None;
        }
        let wav = hound::WavReader::open(&part).ok()?;
        let (rate, samples) = (wav.spec().sample_rate, wav.duration());
        drop(wav);
        if samples == 0 || rate == 0 {
            return None;
        }
        let path = next_file(project_dir);
        if rate == RATE {
            std::fs::rename(&part, &path).ok()?;
        } else {
            convert(&part, &path).ok()?;
            let _ = std::fs::remove_file(&part);
        }
        Some(Take {
            path,
            seconds: f64::from(samples) / f64::from(rate),
        })
    };
    found.into_iter().filter_map(save).collect()
}

/// The file the next voice-over of a project is recorded into.
pub fn next_file(project_dir: &Path) -> PathBuf {
    let media = project_dir.join("media");
    (1..)
        .map(|n| media.join(format!("voice-over-{n}.wav")))
        .find(|path| !path.exists())
        .expect("one of the numbers is free")
}

/// Puts a recording on the project's voice track at second `at`, or after what is there, and lets
/// the music under it go down. Returns the id of its clip. Does not save.
pub fn place(
    ws: &Workspace,
    project: &mut Project,
    project_dir: &Path,
    take: &Take,
    at: Option<f64>,
) -> Result<String> {
    let mut next = project.clone();
    // Registered on a copy: only ops change a project.
    let mut staged = project.clone();
    let asset = ws.add_asset(&mut staged, project_dir, &take.path, AssetRole::Voice)?;
    ops::apply(
        &mut next,
        &Op::Set {
            path: "/assets".into(),
            value: json!(staged.assets),
        },
    )?;
    let track = recipes::audio_track(&mut next, "voice", "Voice")?;
    let items = &next.track(&track).context("the track is gone")?.items;
    let start = at.unwrap_or_else(|| items.iter().map(Item::end).fold(0.0, f64::max));
    let clip = recipes::place_audio(
        &mut next,
        &track,
        &asset,
        start,
        0.0,
        take.seconds,
        1.0,
        false,
    )?;
    let end = start + take.seconds;
    let is_music = |item: &&Item| {
        let role = |clip: &crate::project::Clip| next.asset(&clip.asset).map(|asset| asset.role);
        let loud = item.clip().filter(|clip| !clip.duck);
        item.start < end && item.end() > start && loud.and_then(role) == Some(AssetRole::Music)
    };
    let duck: Vec<Op> = (next.tracks.iter())
        .filter(|track| track.kind == TrackKind::Audio)
        .flat_map(|track| track.items.iter().filter(is_music))
        .map(|item| Op::Patch {
            item: item.id.clone(),
            patch: json!({ "duck": true }),
        })
        .collect();
    ops::apply_all(&mut next, &duck)?;
    *project = next;
    Ok(clip)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::project::{Canvas, VideoKind};

    /// A tape in `dir` that hears stereo at `rate`.
    fn tape(dir: &Path, rate: u32) -> (Tape, Ear) {
        let (tape, tx) = Tape::new(&dir.join("media/take.wav"), rate).unwrap();
        let ear = Ear {
            heard: Arc::clone(&tape.heard),
            channels: 2,
            tx,
        };
        (tape, ear)
    }

    fn files(dir: &Path) -> Vec<String> {
        let entries = fs::read_dir(dir.join("media")).unwrap();
        entries
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn without_a_microphone_it_says_so_and_a_wrong_name_lists_the_right_ones() {
        assert_eq!(choose(&[], None).unwrap_err().to_string(), NONE);
        assert_eq!(choose(&[], Some("Yeti")).unwrap_err().to_string(), NONE);
        let names = [
            "MacBook Air Microphone".to_string(),
            "Blue Yeti".into(),
            "Yeti".into(),
        ];
        assert_eq!(choose(&names, None).unwrap(), 0);
        assert_eq!(choose(&names, Some("blue")).unwrap(), 1);
        assert_eq!(choose(&names, Some("yeti")).unwrap(), 2);
        let error = choose(&names, Some("Rode")).unwrap_err().to_string();
        assert!(
            error.contains("Rode") && error.contains("Blue Yeti"),
            "{error}"
        );
    }

    #[test]
    fn a_take_leaves_the_pause_out_and_is_48_khz() {
        if media::ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        // A headset that only does 16 kHz, a tenth of a second at a time.
        let (tape, ear) = tape(dir.path(), 16_000);
        let say = |level: f32| ear.hear([level, level / 2.0].into_iter().cycle().take(3_200));
        ear.heard.paused.store(true, Relaxed);
        say(0.8);
        assert_eq!(tape.seconds(), 0.0);
        assert!((f32::from_bits(ear.heard.level.swap(0, Relaxed)) - 0.6).abs() < 0.001);
        ear.heard.paused.store(false, Relaxed);
        for _ in 0..5 {
            say(0.2);
        }
        assert_eq!(tape.seconds(), 0.5);
        drop(ear);
        let take = tape.finish().unwrap();
        let wav = hound::WavReader::open(&take.path).unwrap();
        let spec = wav.spec();
        assert_eq!(
            (spec.channels, spec.sample_rate, spec.bits_per_sample),
            (1, 48_000, 16)
        );
        assert!((wav.duration() as f64 / 48_000.0 - 0.5).abs() < 0.002);
        assert_eq!(files(dir.path()), ["take.wav"]);
    }

    /// macOS gives an app without permission zeros and no error.
    #[test]
    fn a_microphone_that_may_not_listen_is_found_out_and_leaves_no_file() {
        let dir = tempfile::tempdir().unwrap();
        let (tape, ear) = tape(dir.path(), 48_000);
        ear.hear(std::iter::repeat_n(0.0, 48_000));
        assert_eq!(tape.problem(), None, "half a second may be a slow start");
        ear.hear(std::iter::repeat_n(0.0, 48_000));
        assert_eq!(tape.problem().as_deref(), Some(NOT_ALLOWED));
        drop(ear);
        assert_eq!(tape.finish().unwrap_err().to_string(), NOT_ALLOWED);
        assert!(files(dir.path()).is_empty());
    }

    #[test]
    fn an_unplugged_microphone_keeps_what_it_heard() {
        let dir = tempfile::tempdir().unwrap();
        let (tape, ear) = tape(dir.path(), 48_000);
        ear.hear(std::iter::repeat_n(0.3, 9_600));
        *ear.heard.lost.lock().unwrap() = Some(UNPLUGGED);
        assert_eq!(tape.problem().as_deref(), Some(UNPLUGGED));
        drop(ear);
        assert_eq!(tape.finish().unwrap().seconds, 0.1);
    }

    #[test]
    fn a_recording_that_was_cut_off_is_a_take_the_next_time() {
        let dir = tempfile::tempdir().unwrap();
        let (tape, ear) = tape(dir.path(), 48_000);
        ear.hear(std::iter::repeat_n(0.3, 2 * 60_000));
        // The computer goes off: nobody ends the recording or tidies up.
        let part = tape.part.to_path_buf();
        for _ in 0..200 {
            if fs::metadata(&part).unwrap().len() > 100_000 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        std::mem::forget((tape, ear));
        assert!(recover(dir.path()).is_empty(), "it may still be going on");
        let earlier = std::time::SystemTime::now() - Duration::from_secs(60);
        let file = fs::File::options().write(true).open(&part).unwrap();
        file.set_modified(earlier).unwrap();
        // One that never heard anything is only in the way.
        let empty = dir.path().join("media/.recording-x.wav");
        fs::write(&empty, "").unwrap();
        let file = fs::File::options().write(true).open(&empty).unwrap();
        file.set_modified(earlier).unwrap();
        let takes = recover(dir.path());
        assert_eq!(takes.len(), 1);
        assert_eq!(takes[0].seconds, 1.25);
        assert_eq!(files(dir.path()), ["voice-over-1.wav"]);
    }

    /// Makes the unfinished recordings of a project as old as after a restart.
    fn a_minute_later(dir: &Path) {
        for name in files(dir).iter().filter(|name| name.starts_with(PART)) {
            let file = fs::File::options()
                .write(true)
                .open(dir.join("media").join(name))
                .unwrap();
            let earlier = std::time::SystemTime::now() - Duration::from_secs(60);
            file.set_modified(earlier).unwrap();
        }
    }

    #[test]
    fn a_recording_that_cannot_get_its_name_is_kept_for_the_next_time() {
        let dir = tempfile::tempdir().unwrap();
        let (tape, ear) = tape(dir.path(), 48_000);
        ear.hear(std::iter::repeat_n(0.3, 2 * 48_000));
        drop(ear);
        // Nothing can take the name of a folder with something in it.
        let taken = dir.path().join("media/take.wav");
        fs::create_dir_all(taken.join("full")).unwrap();
        let error = format!("{:#}", tape.finish().unwrap_err());
        assert!(error.contains("is kept in"), "{error}");
        fs::remove_dir_all(&taken).unwrap();
        a_minute_later(dir.path());
        let takes = recover(dir.path());
        assert_eq!((takes.len(), takes[0].seconds), (1, 1.0));
        assert_eq!(files(dir.path()), ["voice-over-1.wav"]);
    }

    #[test]
    fn failed_conversion_leaves_an_earlier_take_and_the_unreadable_recording_alone() {
        if media::ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let earlier = next_file(dir.path());
        fs::create_dir_all(earlier.parent().unwrap()).unwrap();
        fs::write(&earlier, b"earlier take").unwrap();
        let source = earlier.with_file_name(".recording-damaged.wav");
        fs::write(&source, b"incomplete header").unwrap();
        assert!(convert(&source, &earlier).is_err());
        a_minute_later(dir.path());
        assert!(recover(dir.path()).is_empty());
        assert_eq!(fs::read(&earlier).unwrap(), b"earlier take");
        assert_eq!(fs::read(&source).unwrap(), b"incomplete header");
        assert_eq!(files(dir.path()).len(), 2);
    }
    #[cfg(unix)]
    #[test]
    fn a_recording_that_cannot_be_converted_is_kept_for_the_next_time() {
        if media::ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (tape, ear) = tape(dir.path(), 16_000);
        ear.hear(std::iter::repeat_n(0.3, 2 * 16_000));
        drop(ear);
        let blocked = |name: &str| {
            let link = dir.path().join("media").join(name);
            std::os::unix::fs::symlink(dir.path().join("gone/x.wav"), link).unwrap();
        };
        blocked("take.wav");
        let error = format!("{:#}", tape.finish().unwrap_err());
        assert!(error.contains("is kept in"), "{error}");
        a_minute_later(dir.path());
        blocked("voice-over-1.wav");
        assert!(recover(dir.path()).is_empty());
        for name in ["take.wav", "voice-over-1.wav"] {
            let link = dir.path().join("media").join(name);
            assert_eq!(fs::read_link(&link).unwrap(), dir.path().join("gone/x.wav"));
            fs::remove_file(link).unwrap();
        }
        let takes = recover(dir.path());
        assert_eq!((takes.len(), takes[0].seconds), (1, 1.0));
        assert_eq!(files(dir.path()), ["voice-over-1.wav"]);
    }

    #[test]
    fn a_sound_file_stands_in_for_the_microphone() {
        let dir = tempfile::tempdir().unwrap();
        let (tape, ear) = tape(dir.path(), 48_000);
        ear.hear(std::iter::repeat_n(0.5, 2 * 9_600));
        drop(ear);
        let sound = tape.finish().unwrap().path;
        let recording = Recording::of_file(&dir.path().join("media/copy.wav"), &sound).unwrap();
        while recording.seconds() < 0.1 {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!((recording.level() - 0.5).abs() < 0.01);
        while recording.seconds() < 0.25 {
            std::thread::sleep(Duration::from_millis(5));
        }
        let take = recording.stop().unwrap();
        assert!((0.25..0.6).contains(&take.seconds), "{}", take.seconds);
        let wav = hound::WavReader::open(&take.path).unwrap();
        let loud = wav
            .into_samples::<i16>()
            .filter(|s| s.as_ref().unwrap().abs() > 1000);
        assert_eq!(loud.count(), 9_600);
    }

    #[test]
    fn a_take_goes_behind_the_last_one_and_the_music_goes_down() {
        if media::ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let ws = Workspace::init(dir.path()).unwrap();
        let folder = ws.root.join("projects/talk");
        let mut project = Project::new("talk", VideoKind::Vlog, Canvas::vertical());
        let record = |samples: usize| {
            let (tape, tx) = Tape::new(&next_file(&folder), 48_000).unwrap();
            let heard = Arc::clone(&tape.heard);
            Ear {
                heard,
                channels: 1,
                tx,
            }
            .hear(std::iter::repeat_n(0.1, samples));
            tape.finish().unwrap()
        };
        let song = record(48_000 * 4);
        let song = ws
            .add_asset(&mut project, &folder, &song.path, AssetRole::Music)
            .unwrap();
        recipes::place_audio(&mut project, "music", &song, 0.0, 0.0, 4.0, 1.0, false).unwrap();

        let first = place(&ws, &mut project, &folder, &record(48_000), Some(0.5)).unwrap();
        let second = place(&ws, &mut project, &folder, &record(24_000), None).unwrap();
        let item = |id: &str| project.item(id).unwrap();
        assert_eq!((item(&first).start, item(&first).duration), (0.5, 1.0));
        assert_eq!((item(&second).start, item(&second).duration), (1.5, 0.5));
        let music = &project.track("music").unwrap().items[0];
        assert!(music.clip().unwrap().duck);
        let voice = project.asset(&item(&first).clip().unwrap().asset).unwrap();
        assert_eq!(voice.role, AssetRole::Voice);
        assert_eq!(voice.path, Path::new("media/voice-over-2.wav"));
        project.validate().unwrap();
    }
}
