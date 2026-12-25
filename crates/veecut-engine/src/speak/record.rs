//! Recording the lines of a script: say one, look at the sound, listen to the words, and say it
//! again when it went wrong.

use anyhow::{Context, Result, ensure};

use super::text::{self, Line, Word};
use super::times::{self, Span};
use super::voices::{self, Chosen, Engine};
use super::{Sound, Speak, cloud, higgsfield, phonon, write_wav, zonos};
use crate::analyze;
use crate::config;
use crate::fix::{Fix, Stuck};
use crate::generate::Stop;
use crate::transcribe;
use crate::transcript::TranscriptWord;

/// One line as it was said: without the silence around it, as loud as every other line, and with
/// the time of each of its words.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Take {
    pub sound: Sound,
    pub times: Vec<Span>,
    /// The share of its letters that was heard differently. `None` when nobody listened.
    pub off: Option<f64>,
}

impl Take {
    pub(super) fn is_wrong(&self) -> bool {
        /// A well read line has 3 letters in 100 off, one with a clause left out 30.
        const WRONG: f64 = 0.2;
        self.off.is_some_and(|off| off > WRONG)
    }
}

/// What a voice gives for a line: its sound, and the words with their times when it knows them.
pub(super) type Answer = (Sound, Option<Vec<TranscriptWord>>);

/// Someone who speaks and someone who listens.
pub(super) trait Booth {
    /// Another `seed` makes another reading.
    fn say(&mut self, line: &Line, seed: u32) -> Result<Answer>;
    /// The most readings of one line.
    fn readings(&self) -> u32 {
        READINGS
    }
    /// The words in a sound, or `None` when nobody can listen.
    fn hear(
        &mut self,
        sound: &Sound,
        progress: &mut dyn FnMut(&str),
    ) -> Result<Option<Vec<TranscriptWord>>>;
}

/// The most readings of one line: the first and three more.
const READINGS: u32 = 4;

/// Records every line. `strict` says a line with other words than the script's again, too, which
/// is worth it for a voice that costs nothing.
pub(super) fn record(
    booth: &mut dyn Booth,
    lines: &[&Line],
    strict: bool,
    progress: &mut dyn FnMut(&str),
) -> Result<Vec<Take>> {
    let mut best: Vec<Option<Take>> = vec![None; lines.len()];
    let mut readings = vec![0; lines.len()];
    loop {
        let mut fresh = Vec::new();
        for (i, line) in lines.iter().enumerate() {
            let good = |take: &Take| !(strict && take.is_wrong());
            if best[i].as_ref().is_some_and(good) || readings[i] == booth.readings() {
                continue;
            }
            progress(&format!("Speaking {} of {}", i + 1, lines.len()));
            if let Some(answer) = read(booth, line, &mut readings[i], &mut best[i])? {
                fresh.push((i, answer));
            }
        }
        if fresh.is_empty() {
            break;
        }
        let heard = listen(booth, &fresh, progress)?;
        for ((i, (sound, own)), heard) in fresh.into_iter().zip(heard) {
            let take = time(lines[i], sound, own, heard);
            let off = |take: &Take| take.off.unwrap_or(0.0);
            if best[i].as_ref().is_none_or(|old| off(&take) < off(old)) {
                best[i] = Some(take);
            }
        }
    }
    best.into_iter()
        .zip(lines)
        .map(|(take, line)| {
            take.with_context(|| {
                format!(
                    "the voice stayed silent at \"{}\"; write it in other words or choose another voice",
                    line.typed()
                )
            })
        })
        .collect()
}

/// Says a line until its sound is in order, or until there are no readings left. A reading of the
/// wrong length goes to `spare`: it is better than nothing.
fn read(
    booth: &mut dyn Booth,
    line: &Line,
    readings: &mut u32,
    spare: &mut Option<Take>,
) -> Result<Option<Answer>> {
    while *readings < booth.readings() {
        let (sound, words) = booth.say(line, *readings)?;
        *readings += 1;
        let (sound, cut) = tidy(sound);
        match fault(&sound, line) {
            Some(Fault::Silent) => {}
            Some(Fault::Length) => {
                spare.get_or_insert_with(|| Take {
                    times: times::spread(&line.words, &sound.samples, sound.rate),
                    sound,
                    off: Some(1.0),
                });
            }
            None => {
                let words = words.map(|words| moved(words, -cut));
                return Ok(Some((sound, words)));
            }
        }
    }
    Ok(None)
}

fn moved(words: Vec<TranscriptWord>, by: f64) -> Vec<TranscriptWord> {
    words
        .into_iter()
        .map(|word| TranscriptWord {
            start: word.start + by,
            end: word.end + by,
            ..word
        })
        .collect()
}

/// Gives every word of the line its time: from the voice itself, from a listener, or by its length.
fn time(
    line: &Line,
    sound: Sound,
    own: Option<Vec<TranscriptWord>>,
    heard: Option<Vec<TranscriptWord>>,
) -> Take {
    let seconds = sound.seconds();
    let (times, off) = match (own, heard) {
        (Some(own), _) => {
            // The voice was given the words as they are typed.
            let typed: Vec<Word> = line
                .words
                .iter()
                .map(|word| Word {
                    spoken: word.typed.clone(),
                    typed: word.typed.clone(),
                })
                .collect();
            (times::match_up(&typed, &own, seconds).times, None)
        }
        (None, Some(heard)) => {
            let heard: Vec<TranscriptWord> = heard
                .into_iter()
                .map(|word| TranscriptWord {
                    text: line.spell_out(&word.text),
                    ..word
                })
                .collect();
            let matched = times::match_up(&line.words, &heard, seconds);
            (matched.times, Some(matched.off))
        }
        (None, None) => (times::spread(&line.words, &sound.samples, sound.rate), None),
    };
    Take { sound, times, off }
}

/// Has every sound that does not know its words heard, all in one go: starting the listener takes
/// longer than listening. `None` for a sound nobody listened to.
fn listen(
    booth: &mut dyn Booth,
    fresh: &[(usize, Answer)],
    progress: &mut dyn FnMut(&str),
) -> Result<Vec<Option<Vec<TranscriptWord>>>> {
    /// Long enough for the listener to take the lines for separate sentences.
    const GAP: f64 = 0.8;
    let mut whole: Option<Sound> = None;
    let mut spans = Vec::new();
    for (_, (sound, own)) in fresh {
        if own.is_some() {
            spans.push(None);
            continue;
        }
        let whole = whole.get_or_insert_with(|| Sound {
            samples: Vec::new(),
            rate: sound.rate,
        });
        let from = whole.seconds();
        whole.samples.extend_from_slice(&sound.samples);
        spans.push(Some((from, whole.seconds())));
        let gap = (GAP * f64::from(sound.rate)) as usize;
        whole.samples.extend(std::iter::repeat_n(0.0, gap));
    }
    let heard = match &whole {
        Some(whole) => booth.hear(whole, progress)?,
        None => None,
    };
    let of = |(from, to): Span, words: &[TranscriptWord]| {
        let inside = |w: &&TranscriptWord| {
            (from - GAP / 2.0..to + GAP / 2.0).contains(&((w.start + w.end) / 2.0))
        };
        moved(words.iter().filter(inside).cloned().collect(), -from)
    };
    Ok(spans
        .into_iter()
        .map(|span| Some(of(span?, heard.as_ref()?)))
        .collect())
}

/// What the sound alone shows to be wrong.
#[derive(Debug, PartialEq)]
enum Fault {
    Silent,
    /// Far too long for its words, or far too short.
    Length,
}

fn fault(sound: &Sound, line: &Line) -> Option<Fault> {
    /// Letters a second. The slowest voice reads 8, the fastest 20.
    const SLOWEST: f64 = 5.0;
    const FASTEST: f64 = 32.0;
    if peak(&sound.samples) < NOISE {
        return Some(Fault::Silent);
    }
    let quiet = analyze::quiet_threshold(&sound.samples, sound.rate);
    let pauses: f64 = analyze::silences(&sound.samples, sound.rate, quiet, 0.25)
        .iter()
        .map(|(from, to)| to - from)
        .sum();
    let speech = sound.seconds() - pauses;
    let letters: f64 = line.words.iter().map(times::length).sum();
    if speech < 0.08 {
        Some(Fault::Silent)
    } else if sound.seconds() > 3.0 + letters / SLOWEST || speech < letters / FASTEST {
        Some(Fault::Length)
    } else {
        None
    }
}

/// A voice whose highest peak is under this said nothing; there is only noise.
const NOISE: f32 = 0.01;

fn peak(samples: &[f32]) -> f32 {
    samples.iter().fold(0.0, |peak, s| peak.max(s.abs()))
}

/// Cuts the silence around a line and brings it to the loudness of speech, because the lines of
/// one voice come out up to 15 dB apart. Returns how many seconds it cut from the start, too.
pub(super) fn tidy(sound: Sound) -> (Sound, f64) {
    /// The level of speech, about -20 dBFS, and the highest peak.
    const LEVEL: f32 = 0.1;
    const PEAK: f32 = 0.89;
    let Sound { mut samples, rate } = sound;
    for sample in &mut samples {
        if !sample.is_finite() {
            *sample = 0.0;
        }
    }
    let highest = peak(&samples);
    if highest < NOISE {
        return (Sound { samples, rate }, 0.0);
    }
    // A whisper has to reach the level where quiet and speech are told apart.
    samples.iter_mut().for_each(|s| *s *= 0.5 / highest);

    let at = |seconds: f64| (seconds * f64::from(rate)) as usize;
    let quiet = 10f32.powf(analyze::quiet_threshold(&samples, rate) / 20.0);
    let size = at(0.02).max(1);
    let level =
        |window: &[f32]| (window.iter().map(|s| s * s).sum::<f32>() / window.len() as f32).sqrt();
    let levels: Vec<f32> = samples.chunks(size).map(level).collect();
    let loud: Vec<usize> = (0..levels.len()).filter(|&i| levels[i] > quiet).collect();
    let (Some(first), Some(last)) = (loud.first(), loud.last()) else {
        return (Sound { samples, rate }, 0.0);
    };
    let speech = loud.iter().map(|&i| levels[i].powi(2)).sum::<f32>() / loud.len() as f32;
    // A little of the silence stays, so that no soft letter is cut off.
    let start = (first * size).saturating_sub(at(0.05));
    let end = ((last + 1) * size + at(0.12)).min(samples.len());
    let mut samples = samples[start..end].to_vec();
    let gain = (LEVEL / speech.sqrt()).min(PEAK / peak(&samples));
    samples.iter_mut().for_each(|s| *s *= gain);
    // No click at either end.
    let edge = at(0.005).min(samples.len() / 2);
    let length = samples.len();
    for i in 0..edge {
        let by = i as f32 / edge as f32;
        samples[i] *= by;
        samples[length - 1 - i] *= by;
    }
    (Sound { samples, rate }, start as f64 / f64::from(rate))
}

/// The real booth: an engine, and the speech model that makes transcripts.
pub(super) struct Studio<'a> {
    chosen: &'a Chosen,
    language: &'static str,
    cancel: &'a Stop,
    mouth: Mouth,
}

/// An engine that is ready to speak.
enum Mouth {
    Phonon(phonon::Phonon),
    Zonos(zonos::Zonos, zonos::Speaker),
    /// The person's key for a service.
    Cloud(String),
    Higgsfield(higgsfield::Reader),
}

impl<'a> Studio<'a> {
    pub(super) fn open(
        chosen: &'a Chosen,
        language: &'static str,
        lines: &[&Line],
        request: &Speak,
        cancel: &'a Stop,
        progress: &mut dyn FnMut(&str),
    ) -> Result<Self> {
        let mouth = match chosen.voice.engine {
            Engine::Phonon => {
                let (dir, voice) = voices::phonon_files(chosen.inner);
                Mouth::Phonon(phonon::Phonon::load(&dir, &voice)?)
            }
            Engine::Zonos => Mouth::Zonos(
                zonos::Zonos::new(voices::zonos_files(), progress, cancel)?,
                match &chosen.sample {
                    Some(recording) => zonos::Speaker::Like(recording.clone()),
                    None => zonos::Speaker::Own(chosen.inner),
                },
            ),
            Engine::Gemini | Engine::ElevenLabs => {
                let name = chosen.voice.engine.key().context("it has a key")?;
                Mouth::Cloud(config::given_key(name).with_context(|| {
                    let voice = &chosen.voice.name;
                    Stuck::new(
                        format!("{voice} needs a key of your own."),
                        Fix::Key { name },
                    )
                })?)
            }
            Engine::Higgsfield => {
                Mouth::Higgsfield(higgsfield::Reader::open(chosen, lines, request)?)
            }
        };
        Ok(Studio {
            chosen,
            language,
            cancel,
            mouth,
        })
    }
}

impl Booth for Studio<'_> {
    fn say(&mut self, line: &Line, seed: u32) -> Result<Answer> {
        ensure!(!self.cancel.is_stopped(), "cancelled");
        let voice = self.chosen.inner;
        Ok(match &mut self.mouth {
            Mouth::Phonon(model) => (model.say(&line.spoken(), seed, self.cancel)?, None),
            Mouth::Zonos(model, speaker) => {
                let text = text::respell(&line.spoken(), self.language);
                (model.say(&text, speaker, seed, self.cancel)?, None)
            }
            // Both services read numbers by themselves.
            Mouth::Cloud(key) if self.chosen.voice.engine == Engine::Gemini => {
                (cloud::gemini(&line.typed(), voice, key, self.cancel)?, None)
            }
            Mouth::Higgsfield(reader) => (reader.say(self.chosen, line, self.cancel)?, None),
            Mouth::Cloud(key) => {
                let text = line.typed();
                let (sound, words) =
                    cloud::elevenlabs(&text, voice, self.language, seed, key, self.cancel)?;
                (sound, Some(words))
            }
        })
    }

    fn readings(&self) -> u32 {
        match self.mouth {
            // Somebody agreed to the price of one.
            Mouth::Higgsfield(_) => 1,
            _ => READINGS,
        }
    }

    fn hear(
        &mut self,
        sound: &Sound,
        progress: &mut dyn FnMut(&str),
    ) -> Result<Option<Vec<TranscriptWord>>> {
        // A listener writes these with other characters than the script.
        if matches!(self.language, "ja" | "zh") {
            return Ok(None);
        }
        // Two models in memory at once are too much for a small computer.
        if let Mouth::Zonos(model, _) = &mut self.mouth {
            model.rest();
        }
        let file = tempfile::Builder::new().suffix(".wav").tempfile()?;
        write_wav(file.path(), sound)?;
        progress("Checking the words");
        let heard =
            transcribe::transcribe_if_ready(file.path(), self.language, &mut |_| {}, self.cancel);
        ensure!(!self.cancel.is_stopped(), "cancelled");
        match heard {
            Ok(heard) => Ok(heard.map(|heard| heard.words)),
            Err(error) if error.is::<transcribe::NoSpeech>() => Ok(Some(Vec::new())),
            // The voice-over is good without a check, only its word times are rougher.
            Err(error) => {
                progress(&format!("The words could not be checked: {error:#}"));
                Ok(None)
            }
        }
    }
}
