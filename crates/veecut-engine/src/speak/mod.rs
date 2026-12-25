//! A voice-over from typed words: [`speak`] turns a script into a recording and the time of every
//! word in it, and [`add_voice_over`] puts it on the timeline with captions that fit.
//!
//! Phonon (English) and ZONOS3-Mini (Filipino and more) run on this computer, for free and offline
//! after one download. Gemini and ElevenLabs need the person's own key and get the script, and so
//! does Higgsfield, whose voices cost credits that somebody agrees to first.

mod cloud;
mod higgsfield;
mod phonon;
mod record;
mod text;
mod times;
mod voices;
mod zonos;

use std::path::{Path, PathBuf};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::agent;
use crate::analyze;
use crate::captions;
use crate::config;
use crate::fsutil::write_atomic;
use crate::generate::{self, Stop};
use crate::media;
use crate::ops::{self, Op};
use crate::project::{AssetRole, Item, Project, Source, TrackKind};
use crate::recipes;
use crate::transcript::{Transcript, TranscriptWord};
use crate::workspace::{Workspace, slugify};
pub(crate) use higgsfield::is_room as is_higgsfield_room;
pub use higgsfield::{NeedsCredits, price, refresh_voices, voices_are_old};
use record::{Booth, Studio, Take, record};
pub use text::LANGUAGES;
use text::{Cut, Line};
use voices::Chosen;
pub use voices::{Engine, NeedsDownload, Sample, State, Voice, size, voices};

/// How the transcript of a voice-over names its provider, before the voice's id.
pub(crate) const PROVIDER: &str = "voice:";

/// Words to say.
#[derive(Clone, Debug, PartialEq)]
pub struct Speak {
    pub text: String,
    /// The name or id of a voice. Without one, the saved voice or the best one for the language.
    pub voice: Option<String>,
    /// The code of the language it is read in, one of [`LANGUAGES`]. Without one, the language the
    /// words are in.
    pub language: Option<String>,
    /// 1 is the voice's own pace; 0.5 to 2.
    pub speed: f64,
    /// The person agreed to download what the voice needs. Without it a missing file is a
    /// [`NeedsDownload`] error.
    pub download: bool,
    /// The credits the person agreed to spend on a voice of Higgsfield, as [`price`] says them.
    /// Without it words that cost some are a [`NeedsCredits`] error.
    pub credits: Option<f64>,
}

impl Speak {
    pub fn new(text: impl Into<String>) -> Self {
        Speak {
            text: text.into(),
            voice: None,
            language: None,
            speed: 1.0,
            download: false,
            credits: None,
        }
    }

    /// Who reads it, in which language.
    fn chosen(&self) -> Result<(Chosen, &'static str)> {
        let language = self.language()?;
        let choose = || voices::choose(self.voice.as_deref(), language);
        let chosen = match choose() {
            // It may be a voice VeeCut has not heard of yet.
            Err(_) if self.voice.as_deref().is_some_and(higgsfield::is_meant) => {
                refresh_voices()?;
                choose()?
            }
            chosen => chosen?,
        };
        Ok((chosen, language))
    }

    fn language(&self) -> Result<&'static str> {
        let Some(code) = &self.language else {
            return Ok(language(&self.text));
        };
        let known = LANGUAGES.iter().find(|known| known.0 == code);
        Ok(known
            .with_context(|| format!("no voice reads the language {code:?}"))?
            .0)
    }
}

/// The code of the language a script is in, one of [`LANGUAGES`], as far as its words tell.
pub fn language(script: &str) -> &'static str {
    text::language(script)
}

/// A finished voice-over.
#[derive(Clone, Debug, PartialEq)]
pub struct Spoken {
    /// In VeeCut's cache, where it stays for a month after its last use; [`add_voice_over`] copies
    /// it.
    pub wav: PathBuf,
    /// The script's own words with their times.
    pub transcript: Transcript,
    pub seconds: f64,
    pub voice: Voice,
    /// Sentences a person should listen to: VeeCut heard other words in them than the script has.
    pub review: Vec<String>,
}

/// The voices that can read this text, first the one it gets when nobody chooses.
pub fn voices_for(text: &str) -> Vec<Voice> {
    voices_in(text::language(text))
}

/// The voices that can read the language with this code, first the one it gets when nobody chooses.
pub fn voices_in(language: &str) -> Vec<Voice> {
    let name = voices::language_name(language);
    let mut able = voices();
    able.retain(|voice| voice.languages.contains(&name));
    let first = voices::choose(None, language).ok();
    let first = first.and_then(|first| able.iter().position(|voice| voice.id == first.voice.id));
    if let Some(at) = first {
        able[..=at].rotate_right(1);
    }
    able
}

/// The voice with this name or id.
pub fn find_voice(name: &str) -> Option<Voice> {
    voices::named(name)
}

/// What the voice that would say `request` still has to download. None when it is ready, or when
/// there is no such voice, which [`speak`] says.
pub fn needs_download(request: &Speak) -> Option<NeedsDownload> {
    let language = request.language().ok()?;
    let chosen = voices::choose(request.voice.as_deref(), language).ok()?;
    voices::needs_download(&chosen.voice)
}

/// Makes the voice-over, or finds it in the cache. Every sentence is checked and said again when
/// it came out silent, far too long or, as far as a speech model that is here already can tell,
/// with other words.
///
/// An agent gets a voice that costs money only with `[voices] agents_may_pay`, one of Higgsfield
/// only with `[higgsfield] agents_may_spend`, and one that VeeCut started cannot agree to a
/// download: it has nobody to ask.
pub fn speak(request: &Speak, progress: &mut dyn FnMut(&str), cancel: &Stop) -> Result<Spoken> {
    /// More than two hours of speech.
    const LONGEST: usize = 200_000;
    ensure!(
        (0.5..=2.0).contains(&request.speed),
        "the speed of a voice is 0.5 to 2, not {}",
        request.speed
    );
    ensure!(
        request.text.len() <= LONGEST,
        "this script is too long for one voice-over; split it"
    );
    let (chosen, language) = request.chosen()?;
    if agent::in_agent_run() {
        let config = config::Config::load()?;
        let may = match chosen.voice.engine {
            // The price is free to ask, and without an answer to it nothing is spent.
            Engine::Higgsfield => request.credits.is_none() || config.higgsfield.agents_may_spend,
            _ => config.voices.agents_may_pay,
        };
        if !may {
            voices::refuse_paid(&chosen.voice, language)?;
        }
    }
    let agreed = request.download && !agent::started_by_veecut();
    let cache = Cache::open(&config::home().join("speech"), &chosen)?;
    let mut booth =
        |lines: &[&Line], progress: &mut dyn FnMut(&str)| -> Result<Box<dyn Booth + '_>> {
            voices::install(&chosen.voice, agreed, progress, cancel)?;
            progress(&format!("Preparing the voice of {}", chosen.voice.name));
            let studio = Studio::open(&chosen, language, lines, request, cancel, progress)?;
            Ok(Box::new(studio))
        };
    make(
        request,
        language,
        &chosen.voice,
        &cache,
        &mut booth,
        progress,
    )
}

/// Gets an engine ready for some lines, which can take a while, and tells the person so.
type OpenBooth<'f, 'a> =
    dyn FnMut(&[&Line], &mut dyn FnMut(&str)) -> Result<Box<dyn Booth + 'a>> + 'f;

/// Says the lines that are not in the cache, in a `booth` that opens when there are any, and joins
/// all of them.
fn make<'a>(
    request: &Speak,
    language: &'static str,
    voice: &Voice,
    cache: &Cache,
    booth: &mut OpenBooth<'_, 'a>,
    progress: &mut dyn FnMut(&str),
) -> Result<Spoken> {
    let paid = !voice.engine.is_free();
    let cut = if paid {
        // Every request costs, and these voices sound best with the sentences around.
        Cut {
            longest: 2_000,
            whole: true,
        }
    } else {
        Cut {
            longest: 220,
            whole: false,
        }
    };
    let lines = text::lines(&request.text, language, cut);
    ensure!(
        !lines.is_empty(),
        "there are no words to say in this script"
    );
    let mut takes: Vec<Option<Take>> = lines.iter().map(|line| cache.find(line)).collect();
    let open: Vec<usize> = (0..lines.len()).filter(|&i| takes[i].is_none()).collect();
    if !open.is_empty() {
        let new: Vec<&Line> = open.iter().map(|&i| &lines[i]).collect();
        let said = record(&mut *booth(&new, progress)?, &new, !paid, progress)?;
        for (i, take) in open.into_iter().zip(said) {
            cache.keep(&lines[i], &take)?;
            takes[i] = Some(take);
        }
    }
    let takes: Vec<Take> = takes.into_iter().flatten().collect();
    finish(voice, language, &lines, &takes, request.speed, cache)
}

/// Joins the lines, with their pauses, into one recording and one transcript.
fn finish(
    voice: &Voice,
    language: &str,
    lines: &[Line],
    takes: &[Take],
    speed: f64,
    cache: &Cache,
) -> Result<Spoken> {
    let mut whole = Sound {
        samples: Vec::new(),
        rate: takes[0].sound.rate,
    };
    let silence = |seconds: f64| {
        std::iter::repeat_n(0.0, (seconds * f64::from(takes[0].sound.rate)) as usize)
    };
    let mut words = Vec::new();
    let mut review = Vec::new();
    for (line, take) in lines.iter().zip(takes) {
        let from = whole.seconds();
        words.extend(
            line.words
                .iter()
                .zip(&take.times)
                .map(|(word, (start, end))| TranscriptWord {
                    text: word.typed.clone(),
                    start: (from + start) / speed,
                    end: (from + end) / speed,
                    confidence: None,
                }),
        );
        if take.is_wrong() {
            review.push(line.typed());
        }
        whole.samples.extend_from_slice(&take.sound.samples);
        whole.samples.extend(silence(line.pause));
    }
    // The last word gets a moment to fade.
    whole.samples.extend(silence(0.2));

    let text: Vec<String> = lines.iter().map(|line| cache.key(line)).collect();
    let wav = cache.path(&format!("{speed} {}", text.join(" ")));
    if wav.is_file() {
        touch(&wav);
    } else if speed == 1.0 {
        write_wav(&wav, &whole)?;
    } else {
        let plain = tempfile::Builder::new().suffix(".wav").tempfile()?;
        write_wav(plain.path(), &whole)?;
        let paced = tempfile::Builder::new().suffix(".wav").tempfile()?;
        let filter: Vec<String> = crate::render::math::atempo_chain(speed)
            .iter()
            .map(|by| format!("atempo={by}"))
            .collect();
        media::run(
            media::ffmpeg_command()?
                .arg("-y")
                .arg("-i")
                .arg(plain.path())
                .args(["-af", &filter.join(","), "-c:a", "pcm_s16le"])
                .arg(paced.path()),
        )
        .context("changing the pace of the voice")?;
        write_atomic(&wav, &std::fs::read(paced.path())?)?;
    }
    let seconds = whole.seconds() / speed;
    Ok(Spoken {
        wav,
        transcript: Transcript {
            asset: String::new(),
            provider: format!("{PROVIDER}{}", voice.id),
            language: Some(language.into()),
            duration: seconds,
            words,
        },
        seconds,
        voice: voice.clone(),
        review,
    })
}

/// Lines said before, so that a script with one new sentence has only that one said again.
struct Cache {
    dir: PathBuf,
    /// The voice, for names people can tell apart.
    voice: String,
    /// The voice and its model.
    version: String,
}

#[derive(Serialize, Deserialize)]
struct Kept {
    times: Vec<times::Span>,
    off: Option<f64>,
}

impl Cache {
    fn open(dir: &Path, chosen: &Chosen) -> Result<Self> {
        const MONTH: Duration = Duration::from_secs(30 * 24 * 3600);
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        for entry in std::fs::read_dir(dir)?.flatten() {
            let unused = entry
                .metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|at| at.elapsed().is_ok_and(|age| age > MONTH));
            if unused {
                let _ = std::fs::remove_file(entry.path());
            }
        }
        Ok(Cache {
            dir: dir.into(),
            voice: slug(&chosen.voice.name),
            // The number goes up when lines are recorded in another way.
            version: format!("1 {} {}", chosen.voice.id, voices::version(chosen)?),
        })
    }

    fn path(&self, key: &str) -> PathBuf {
        let digest = crate::download::sha256_hex(format!("{} {key}", self.version).as_bytes())
            .expect("reading from memory cannot fail");
        self.dir
            .join(format!("{}-{}.wav", self.voice, &digest[..24]))
    }

    /// The words as they are said and as they are shown: the times belong to the shown ones.
    fn key(&self, line: &Line) -> String {
        format!("{}\n{}", line.spoken(), line.typed())
    }

    fn find(&self, line: &Line) -> Option<Take> {
        let wav = self.path(&self.key(line));
        let kept = wav.with_extension("json");
        let sound = read_wav(&std::fs::read(&wav).ok()?).ok()?;
        let Kept { times, off } = serde_json::from_slice(&std::fs::read(&kept).ok()?).ok()?;
        touch(&wav);
        touch(&kept);
        (times.len() == line.words.len()).then_some(Take { sound, times, off })
    }

    fn keep(&self, line: &Line, take: &Take) -> Result<()> {
        let wav = self.path(&self.key(line));
        write_wav(&wav, &take.sound)?;
        let kept = Kept {
            times: take.times.clone(),
            off: take.off,
        };
        write_atomic(&wav.with_extension("json"), &serde_json::to_vec(&kept)?)
    }
}

/// Marks a cached file as used now.
fn touch(path: &Path) {
    let _ = std::fs::File::options()
        .write(true)
        .open(path)
        .and_then(|file| file.set_modified(SystemTime::now()));
}

/// "Old Mortlake" as "old-mortlake".
fn slug(name: &str) -> String {
    name.to_lowercase().replace(' ', "-")
}

/// Mono sound.
#[derive(Clone, Debug, PartialEq)]
struct Sound {
    samples: Vec<f32>,
    rate: u32,
}

impl Sound {
    fn seconds(&self) -> f64 {
        self.samples.len() as f64 / f64::from(self.rate)
    }
}

fn write_wav(path: &Path, sound: &Sound) -> Result<()> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: sound.rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut bytes = std::io::Cursor::new(Vec::with_capacity(44 + 2 * sound.samples.len()));
    let mut writer = hound::WavWriter::new(&mut bytes, spec)?;
    for sample in &sound.samples {
        writer.write_sample((sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16)?;
    }
    writer.finalize()?;
    write_atomic(path, &bytes.into_inner())
}

/// The sound of a WAV file with one channel of 16 bits, which is what every engine sends.
fn read_wav(bytes: &[u8]) -> Result<Sound> {
    let mut reader = hound::WavReader::new(bytes).context("the voice sent no recording")?;
    let spec = reader.spec();
    ensure!(
        spec.channels == 1 && spec.bits_per_sample == 16 && spec.sample_rate > 0,
        "the voice sent a recording VeeCut cannot read: {spec:?}"
    );
    let samples = reader
        .samples::<i16>()
        .map(|s| Ok(f32::from(s?) / f32::from(i16::MAX)))
        .collect::<Result<_>>()?;
    Ok(Sound {
        samples,
        rate: spec.sample_rate,
    })
}

/// Asks the voice at `url`. A redirect is an answer like any other: the key and the words go to
/// that address and no further. The server on this computer is asked directly: a proxy would not
/// find it, and must not hear the person's own voice.
fn client(url: &str, patience: Duration) -> ureq::Agent {
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(patience))
        .max_redirects(0)
        .http_status_as_error(false);
    let config = match url.starts_with("http://127.0.0.1:") {
        true => config.proxy(None),
        false => config,
    };
    config.build().into()
}

/// Sends a JSON request and returns the status and body of the answer. The request has a thread of
/// its own, so `check` ends the wait at once: it runs ten times a second.
fn post(
    url: &str,
    headers: &[(&'static str, String)],
    body: &Value,
    check: &mut dyn FnMut() -> Result<()>,
) -> Result<(u16, Vec<u8>)> {
    /// The longest line on a slow computer takes a few minutes.
    const PATIENCE: Duration = Duration::from_secs(600);
    let mut request = client(url, PATIENCE).post(url);
    for (name, value) in headers {
        request = request.header(*name, value);
    }
    let body = body.clone();
    let (send, answer) = channel();
    std::thread::spawn(move || {
        let ask = || -> Result<(u16, Vec<u8>)> {
            let mut reply = request.send_json(&body)?;
            let bytes = reply
                .body_mut()
                .with_config()
                .limit(200 << 20)
                .read_to_vec()?;
            Ok((reply.status().as_u16(), bytes))
        };
        let _ = send.send(ask());
    });
    loop {
        match answer.recv_timeout(Duration::from_millis(100)) {
            Ok(answer) => {
                check()?;
                return answer;
            }
            Err(RecvTimeoutError::Timeout) => check()?,
            Err(RecvTimeoutError::Disconnected) => anyhow::bail!("the request broke off"),
        }
    }
}

// The person's own voice.

fn my_voice_files(home: &Path) -> (PathBuf, PathBuf) {
    let dir = home.join("voices");
    (dir.join("my-voice.wav"), dir.join("my-voice.json"))
}

/// The recording of the person's own voice, once they saved one and said that it is theirs.
pub fn my_voice() -> Option<PathBuf> {
    my_voice_in(&config::home())
}

fn my_voice_in(home: &Path) -> Option<PathBuf> {
    let (wav, record) = my_voice_files(home);
    let record: Value = serde_json::from_slice(&std::fs::read(record).ok()?).ok()?;
    (record["consent"] == true && wav.is_file()).then_some(wav)
}

/// Keeps ten seconds to a minute of the person's own voice, as "My voice" for [`speak`]. It stays
/// on this computer: only the engine that runs here uses it. `consent` is the person's word that
/// the voice in the recording is their own.
pub fn save_my_voice(recording: &Path, consent: bool) -> Result<()> {
    save_my_voice_in(&config::home(), recording, consent)
}

fn save_my_voice_in(home: &Path, recording: &Path, consent: bool) -> Result<()> {
    const RATE: u32 = 24_000;
    const LEAST: f64 = 10.0;
    const MOST: f64 = 60.0;
    ensure!(
        consent,
        "VeeCut copies a voice only when the person says that it is their own"
    );
    let samples = media::pcm_mono(recording, RATE, Some((0.0, MOST)))?;
    let quiet = analyze::quiet_threshold(&samples, RATE);
    let silent: f64 = analyze::silences(&samples, RATE, quiet, 0.5)
        .iter()
        .map(|(from, to)| to - from)
        .sum();
    let sound = Sound {
        samples,
        rate: RATE,
    };
    let spoken = sound.seconds() - silent;
    ensure!(
        spoken >= LEAST,
        "there are {spoken:.0} seconds of speech in this recording; read something aloud for {LEAST} seconds to a minute"
    );
    let (wav, record) = my_voice_files(home);
    let dir = wav.parent().expect("it is in a folder");
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    write_wav(&wav, &record::tidy(sound).0)?;
    let said = json!({"consent": true, "saved": chrono::Local::now().to_rfc3339()});
    write_atomic(&record, said.to_string().as_bytes())
}

/// Deletes the recording of the person's voice and every line said with it.
pub fn remove_my_voice() -> Result<()> {
    let home = config::home();
    let (wav, record) = my_voice_files(&home);
    for entry in std::fs::read_dir(home.join("speech"))
        .into_iter()
        .flatten()
        .flatten()
    {
        if entry.file_name().to_string_lossy().starts_with("my-voice-") {
            std::fs::remove_file(entry.path())?;
        }
    }
    for file in [record, wav] {
        match std::fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(e).with_context(|| format!("deleting {}", file.display()));
            }
            _ => {}
        }
    }
    Ok(())
}

// The timeline.

/// The words of a voice-over next to its recording, for every project that uses the file.
fn words_file(recording: &Path) -> PathBuf {
    let mut name = recording.as_os_str().to_owned();
    name.push(".words.json");
    name.into()
}

/// The words of a recording that VeeCut spoke itself, as those of the asset `id`.
pub(crate) fn words_of(recording: &Path, id: &str) -> Option<Transcript> {
    let words = Transcript::load(&words_file(recording)).ok()?;
    Some(Transcript {
        asset: id.into(),
        ..words
    })
}

/// How [`save_footage`] calls a file by who speaks in it.
const BY: &str = "Voice-over by ";

/// The name of the voice that VeeCut made this recording with.
pub(crate) fn voice_of(recording: &Path) -> Option<String> {
    let source = crate::footage::source_for(recording).ok()??;
    Some(source.title.strip_prefix(BY)?.to_owned())
}

/// Copies a voice-over into the workspace's footage, with its words and where it came from.
pub(crate) fn save_footage(ws: &Workspace, spoken: &Spoken) -> Result<PathBuf> {
    let of = spoken.wav.file_stem().and_then(|name| name.to_str());
    let of = of.context("the voice-over has no name")?;
    // Who says what, for the timeline and the folder, and enough of the digest to tell two apart.
    let said = spoken.transcript.words.iter().take(4);
    let said: Vec<_> = said.map(|word| word.text.as_str()).collect();
    let name = slugify(&format!("{} {}", spoken.voice.name, said.join(" ")));
    let digest = of.rsplit('-').next().unwrap_or(of);
    let digest: String = digest.chars().take(8).collect();
    let file = ws.footage().join(format!("{name}-{digest}.wav"));
    std::fs::create_dir_all(ws.footage())?;
    if !file.is_file() {
        std::fs::copy(&spoken.wav, &file).with_context(|| format!("saving {}", file.display()))?;
    }
    spoken.transcript.save(&words_file(&file))?;
    let (provider, license, credit) = match spoken.voice.engine {
        Engine::ElevenLabs => ("voice", "made with VeeCut", Some("Voice: elevenlabs.io")),
        Engine::Higgsfield => {
            let credit = "AI-generated voice, made with Higgsfield (Text to Speech V2, ElevenLabs)";
            ("higgsfield", generate::LICENSE, Some(credit))
        }
        _ => ("voice", "made with VeeCut", None),
    };
    let source = Source {
        title: format!("{BY}{}", spoken.voice.name),
        license: license.into(),
        credit: credit.map(str::to_string),
        provider: provider.into(),
        retrieved: chrono::Local::now().format("%Y-%m-%d").to_string(),
        ..Source::default()
    };
    write_atomic(
        &crate::footage::sidecar_path(&file),
        &serde_json::to_vec_pretty(&source)?,
    )?;
    Ok(file)
}

/// Puts a voice-over on the audio track named "Voice" at `at`, or after what is on that track
/// already, and returns the new clip's id. Music under it dips as it does under any voice.
/// `captions` adds pages in the project's caption style and leaves pages at other times alone. The
/// project changes in one step or not at all.
pub fn add_voice_over(
    ws: &Workspace,
    project: &mut Project,
    dir: &Path,
    spoken: &Spoken,
    at: Option<f64>,
    captions: bool,
) -> Result<String> {
    ensure!(
        at.is_none_or(|at| at.is_finite() && at >= 0.0),
        "a voice-over starts at 0 seconds or later"
    );
    let file = save_footage(ws, spoken)?;
    let mut staged = project.clone();
    // People on camera keep the project's main transcript.
    let alone = recipes::speakers(project).is_empty();
    let asset = ws.asset_for(&mut staged, dir, &file, AssetRole::Voice)?;
    let track = recipes::audio_track(&mut staged, "voice", "Voice")?;
    let index = staged.track_index(&track).context("the track is gone")?;
    let start = at.unwrap_or_else(|| {
        staged.tracks[index]
            .items
            .iter()
            .map(Item::end)
            .fold(0.0, f64::max)
    });
    let clip = recipes::place_audio(
        &mut staged,
        &track,
        &asset,
        start,
        0.0,
        spoken.seconds,
        1.0,
        false,
    )?;
    let end = start + spoken.seconds;
    let over = |item: &Item| item.start < end && item.end() > start;
    let loud: Vec<Op> = staged
        .tracks
        .iter()
        .filter(|track| track.kind == TrackKind::Audio)
        .flat_map(|track| &track.items)
        .filter(|item| {
            over(item)
                && item.clip().is_some_and(|clip| {
                    !clip.duck
                        && staged
                            .asset(&clip.asset)
                            .is_some_and(|asset| asset.role == AssetRole::Music)
                })
        })
        .map(|item| Op::Patch {
            item: item.id.clone(),
            patch: json!({"duck": true}),
        })
        .collect();
    ops::apply_all(&mut staged, &loud)?;
    let words = Transcript {
        asset: asset.clone(),
        ..spoken.transcript.clone()
    };
    if captions {
        let mut pages = captions::current(&staged).to_vec();
        pages.retain(|page| !over(page));
        for mut page in captions::build(&staged, &words) {
            if over(&page) {
                page.id = free_id(&pages);
                pages.push(page);
            }
        }
        pages.sort_by(|a, b| a.start.total_cmp(&b.start));
        let changes = captions::replacement_ops(&staged, pages)?;
        ops::apply_all(&mut staged, &changes)?;
    }
    // Without a camera the voice is the video, and one more sentence makes it longer.
    let was = ops::end_without_music(project);
    if staged.main().items.is_empty() && was > 0.0 && end > was {
        let mut said = recipes::heard(dir, project)?;
        said.push(words.clone());
        recipes::go_on(ws, &mut staged, dir, was, &said)?;
    }
    words.save(&if alone {
        recipes::transcript_path(dir, &asset)
    } else {
        dir.join(format!("transcript-{asset}.json"))
    })?;
    *project = staged;
    Ok(clip)
}

/// A caption page id that is not taken.
fn free_id(pages: &[Item]) -> String {
    let taken = pages
        .iter()
        .filter_map(|page| page.id.strip_prefix("cap-")?.parse::<u64>().ok())
        .max();
    format!("cap-{}", taken.unwrap_or(0) + 1)
}

#[cfg(test)]
pub(crate) mod tests;
