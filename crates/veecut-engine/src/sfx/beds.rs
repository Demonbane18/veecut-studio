//! Music that VeeCut makes itself: soft pads, a plucked arpeggio and a light beat, played by code,
//! and two loops of the sound kit. Nobody holds rights in them, so an edit can always have music.
//!
//! A bed is made for a length. It begins softly, goes round its chords as often as they fit and
//! ends on a last chord that rings out, instead of being cut or faded away in the middle. The bars
//! get a little longer or shorter so that the last chord falls where it has to.
//!
//! Only the first round, one more and the ending are played; the rounds between them are copies.
//! That is without a seam because every note depends on its place in the round alone, and the
//! second round already has the end of the first one ringing in it.

use std::f32::consts::TAU;
use std::io::BufWriter;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::Sound;
use super::synth::{Biquad, Pass, RATE, Rng};
use crate::analyze::Beats;
use crate::fsutil;
use crate::project::{Project, VideoKind};
use crate::recipes;
use crate::workspace::Workspace;

const SR: f32 = RATE as f32;
/// Part of every file name: raise it when a bed sounds different.
const VERSION: u32 = 1;
/// How loud every bed is, in LUFS: like a quiet song, so the level a recipe gives music fits.
pub const BED_LUFS: f32 = -18.0;
/// The shortest bed, in seconds.
pub const SHORTEST: f64 = 3.0;

/// A music bed VeeCut plays itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Bed {
    /// Slow, warm chords that breathe. Nothing in them asks for attention.
    Pads,
    /// A plucked string that wanders up and down gentle chords.
    Plucks,
    /// Soft electric piano, bass and brushed drums at a walking pace.
    Beat,
    /// The kit's game music, [`Sound::Chiptune`].
    Arcade,
    /// The kit's wind and crickets, [`Sound::ForestNight`].
    Forest,
}

impl Bed {
    pub const ALL: [Bed; 5] = [Bed::Pads, Bed::Plucks, Bed::Beat, Bed::Arcade, Bed::Forest];

    pub fn slug(self) -> &'static str {
        match self {
            Bed::Pads => "pads",
            Bed::Plucks => "plucks",
            Bed::Beat => "beat",
            Bed::Arcade => "arcade",
            Bed::Forest => "forest",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Bed::Pads => "Calm",
            Bed::Plucks => "Gentle",
            Bed::Beat => "Upbeat",
            Bed::Arcade => "Arcade",
            Bed::Forest => "Night forest",
        }
    }

    /// What it is good for, in a few words.
    pub fn about(self) -> &'static str {
        match self {
            Bed::Pads => "under a voice, calm or serious",
            Bed::Plucks => "a tutorial, a story, something hopeful",
            Bed::Beat => "a vlog, a product, something moving",
            Bed::Arcade => "a game, a list, something playful",
            Bed::Forest => "wind and crickets for a dark story",
        }
    }

    /// The one that goes with a kind of video.
    pub fn suits(kind: VideoKind) -> Self {
        match kind {
            VideoKind::Tutorial | VideoKind::Explainer => Bed::Plucks,
            VideoKind::Vlog | VideoKind::Promo | VideoKind::MusicVideo => Bed::Beat,
            _ => Bed::Pads,
        }
    }

    /// Seconds a beat takes, about: each length has a pace of its own.
    pub(crate) fn beat(self) -> f64 {
        match self.score() {
            Some(score) => score.bar / 4.0,
            None if self == Bed::Arcade => 60.0 / super::synth::BPM,
            // Nobody keeps time in a forest, so cuts do.
            None => 0.5,
        }
    }

    /// The loop of the sound kit it is, and what brings that to [`BED_LUFS`]; measured.
    fn kit(self) -> Option<(Sound, f32)> {
        match self {
            Bed::Arcade => Some((Sound::Chiptune, 0.44)),
            Bed::Forest => Some((Sound::ForestNight, 0.63)),
            Bed::Pads | Bed::Plucks | Bed::Beat => None,
        }
    }
}

impl std::str::FromStr for Bed {
    type Err = anyhow::Error;

    /// By the short name or the one people see.
    fn from_str(name: &str) -> Result<Self> {
        let asked = name.trim().to_lowercase();
        let known = Bed::ALL
            .into_iter()
            .find(|bed| asked == bed.slug() || asked == bed.label().to_lowercase());
        known.with_context(|| {
            format!(
                "there is no music called {name:?}; use calm, gentle, upbeat, arcade or night forest"
            )
        })
    }
}

/// The music in a file that [`bed`] made. None for any other file.
pub fn made(file: &Path) -> Option<Bed> {
    let name = file.file_name()?.to_str()?.strip_prefix("music-")?;
    let (slug, _) = name.split_once('-')?;
    Bed::ALL.into_iter().find(|bed| bed.slug() == slug)
}

/// The beats of a file that [`bed`] made. They are known, and listening for them would only guess.
/// None for any other file.
pub(crate) fn beats(file: &Path) -> Option<Beats> {
    let bed = made(file)?;
    let samples = file
        .file_stem()?
        .to_str()?
        .rsplit_once(&format!("-{VERSION}-"));
    let samples: usize = samples?.1.parse().ok()?;
    if bed == Bed::Forest {
        return Some(Beats::default());
    }
    let beat = match bed.score() {
        Some(score) => score.plan(samples).1 as f64 / f64::from(RATE) / 4.0,
        None => bed.beat(),
    };
    let count = (samples as f64 / f64::from(RATE) / beat).ceil() as usize;
    let beats: Vec<f64> = (0..count).map(|n| n as f64 * beat).collect();
    Some(Beats {
        tempo: 60.0 / beat,
        downbeats: beats.iter().copied().step_by(4).collect(),
        onsets: beats.clone(),
        beats,
    })
}

/// The bed as a 48 kHz stereo WAV of exactly `seconds` in `folder`, made when it is not there. The
/// same length gives the same file, byte for byte.
pub fn bed(folder: &Path, bed: Bed, seconds: f64) -> Result<PathBuf> {
    ensure!(
        seconds.is_finite() && (SHORTEST..=4.0 * 3600.0).contains(&seconds),
        "music can be from {SHORTEST:.0} seconds to 4 hours long, not {seconds:.1} seconds"
    );
    let samples = (seconds * f64::from(RATE)).round() as usize;
    let name = format!("music-{}-{VERSION}-{samples}.wav", bed.slug());
    let path = folder.join(name);
    if path.is_file() {
        return Ok(path);
    }
    let part = fsutil::part_file(folder, ".music-", ".wav")?;
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: RATE,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut wav = hound::WavWriter::new(BufWriter::new(part.as_file()), spec)?;
    play(bed, samples, &mut |left, right| {
        for sample in [left, right] {
            wav.write_sample((sample.clamp(-1.0, 1.0) * 32767.0).round() as i16)?;
        }
        Ok(())
    })?;
    wav.finalize()?;
    fsutil::put_in_place(part.into_temp_path(), |part| part.persist(&path))
        .with_context(|| format!("saving {}", path.display()))?;
    Ok(path)
}

/// Puts a bed under the whole edit in place of its music, as long as the edit is now. It goes down
/// when somebody speaks. Does not save.
pub fn lay_bed(ws: &Workspace, project: &mut Project, dir: &Path, kind: Bed) -> Result<PathBuf> {
    let seconds = project.duration();
    ensure!(
        seconds > 0.0,
        "Add a clip first. Music follows the length of the edit."
    );
    let file = bed(&dir.join("media"), kind, seconds.max(SHORTEST))?;
    recipes::set_music(ws, project, dir, &file)?;
    Ok(file)
}

/// A bass note and the notes over it, as MIDI numbers.
struct Chord(i32, &'static [i32]);

/// What a bed is made of.
struct Score {
    /// Seconds a bar takes when the length lets it.
    bar: f64,
    /// One round, a chord for each bar.
    round: &'static [Chord],
    /// The two chords that lead to the last one.
    home: [Chord; 2],
    last: Chord,
    /// How long the last chord rings, in seconds.
    ring: f64,
    /// Brings the bed to [`BED_LUFS`]; measured.
    gain: f32,
    /// How much of the room is heard, and how long it rings.
    room: (f32, f32),
}

const D9: Chord = Chord(38, &[57, 61, 64, 66]);
const BM9: Chord = Chord(35, &[57, 61, 62, 66]);
const G9: Chord = Chord(43, &[57, 59, 62, 66]);
const A_SUS: Chord = Chord(45, &[57, 59, 62, 64]);
const EB9: Chord = Chord(39, &[55, 58, 62, 65]);
const CM9: Chord = Chord(36, &[55, 58, 62, 63]);
const AB9: Chord = Chord(44, &[55, 58, 60, 63]);
const FM9: Chord = Chord(41, &[56, 60, 63, 67]);
const BB_SUS: Chord = Chord(46, &[56, 60, 63, 67]);

impl Score {
    /// How many bars there are before the last chord, and the samples each takes, in music of
    /// `total` samples.
    fn plan(&self, total: usize) -> (usize, usize) {
        let seconds = total as f64 / f64::from(RATE);
        let playing = seconds - self.ring.min(seconds * 0.5);
        let bars = ((playing / self.bar).round() as usize).max(1);
        (bars, (playing * f64::from(RATE) / bars as f64) as usize)
    }
}

impl Bed {
    /// None for the loops of the sound kit.
    fn score(self) -> Option<Score> {
        Some(match self {
            Bed::Arcade | Bed::Forest => return None,
            Bed::Pads => Score {
                bar: 3.4,
                round: &[D9, D9, BM9, BM9, G9, G9, A_SUS, A_SUS],
                home: [G9, A_SUS],
                last: Chord(38, &[57, 62, 64, 66, 69]),
                ring: 5.0,
                gain: 1.0,
                room: (0.5, 3.2),
            },
            Bed::Plucks => Score {
                bar: 2.6,
                round: &[
                    Chord(48, &[60, 64, 67, 74, 76]),
                    Chord(47, &[59, 62, 67, 71, 74]),
                    Chord(45, &[60, 64, 67, 69, 72]),
                    Chord(41, &[57, 60, 64, 69, 72]),
                    Chord(40, &[60, 64, 67, 72, 76]),
                    Chord(41, &[57, 60, 64, 67, 72]),
                    Chord(38, &[57, 60, 62, 65, 69]),
                    Chord(43, &[55, 60, 62, 67, 72]),
                ],
                home: [
                    Chord(41, &[57, 60, 64, 67, 72]),
                    Chord(43, &[55, 60, 62, 67, 71]),
                ],
                last: Chord(36, &[60, 64, 67, 72, 79]),
                ring: 4.2,
                gain: 0.82,
                room: (0.35, 2.4),
            },
            Bed::Beat => Score {
                bar: 3.0,
                round: &[EB9, CM9, AB9, BB_SUS, EB9, CM9, FM9, BB_SUS],
                home: [AB9, BB_SUS],
                last: EB9,
                ring: 4.5,
                gain: 0.68,
                room: (0.22, 1.6),
            },
        })
    }
}

/// Plays a bed of `total` samples into `out`, left and right.
fn play(bed: Bed, total: usize, out: &mut dyn FnMut(f32, f32) -> Result<()>) -> Result<()> {
    let Some(score) = bed.score() else {
        return repeat(bed, total, out);
    };
    let (bars, bar) = score.plan(total);
    let round = score.round.len();
    // At least the two chords that lead home are played after the last whole round.
    let rounds = bars.saturating_sub(2) / round;
    let rest = bars - rounds * round;

    let played = rounds.min(2) * round + rest;
    let length = total - (bars - played) * bar;
    let mut band = Band::new(length, bar);
    for i in 0..played {
        let last_bars = played - i;
        let chord = match last_bars {
            1 | 2 if played >= 2 => &score.home[2 - last_bars],
            _ => &score.round[i % round],
        };
        // The same in every round, but the ending is a little different.
        let place = if last_bars <= rest {
            100 + i % round
        } else {
            i % round
        };
        let opening = i < 2 && bars > 4;
        bed.bar(&mut band, i, place, chord, opening);
    }
    bed.end(&mut band, played, &score.last, length - played * bar);
    let (left, right) = band.finish(score.room, score.gain);

    let first = rounds.min(2) * round * bar;
    let copies = rounds.saturating_sub(2);
    // The second round is where the copies come from.
    let second = first.saturating_sub(round * bar)..first;
    let mut write =
        |range: std::ops::Range<usize>| range.into_iter().try_for_each(|i| out(left[i], right[i]));
    write(0..first)?;
    for _ in 0..copies {
        write(second.clone())?;
    }
    write(first..length)
}

/// Plays a loop of the sound kit again and again. It has no last chord, so it fades at the end.
fn repeat(bed: Bed, total: usize, out: &mut dyn FnMut(f32, f32) -> Result<()>) -> Result<()> {
    let (sound, gain) = bed.kit().expect("a bed without a score is a loop");
    let kit = super::SYNTHESIZED
        .iter()
        .find(|(made, _)| made.sound == sound);
    let samples = &kit.expect("the kit has every sound").0.samples;
    let fade = (total / 4).min(2 * RATE as usize) as f32;
    for i in 0..total {
        let left = ((total - 1 - i) as f32 / fade).min(1.0);
        let sample = samples[i % samples.len()] * gain * left;
        out(sample, sample)?;
    }
    Ok(())
}

impl Bed {
    /// One bar. `place` seeds what is played by hand: how hard and how exactly in time.
    fn bar(self, band: &mut Band, i: usize, place: usize, chord: &Chord, opening: bool) {
        let bar = band.bar as f32 / SR;
        let start = i as f32 * bar;
        let mut hand = Hand(Rng(0xBED0 + 97 * place as u64));
        match self {
            Bed::Pads => {
                // Each chord goes over into the next one.
                band.pad(chord.1, start, bar + 1.8, 0.16);
                band.bass(chord.0, start, bar + 0.5, 0.10);
                band.air(place as u64, start, bar + 1.0, 0.010);
            }
            Bed::Plucks => {
                const WAYS: [[Option<usize>; 8]; 4] = [
                    [
                        Some(0),
                        Some(2),
                        Some(1),
                        Some(3),
                        Some(2),
                        Some(4),
                        Some(3),
                        Some(1),
                    ],
                    [
                        Some(0),
                        Some(2),
                        Some(4),
                        Some(3),
                        None,
                        Some(3),
                        Some(2),
                        Some(4),
                    ],
                    [
                        Some(0),
                        Some(1),
                        Some(2),
                        Some(3),
                        Some(4),
                        Some(3),
                        None,
                        Some(2),
                    ],
                    [
                        Some(0),
                        Some(3),
                        Some(2),
                        Some(4),
                        Some(1),
                        Some(3),
                        Some(2),
                        None,
                    ],
                ];
                band.pad(&chord.1[..3], start, bar + 1.8, 0.045);
                band.pluck(chord.0, start + hand.late(), 0.5, 0.0);
                if !opening {
                    band.pluck(chord.0 + 7, start + bar / 2.0 + hand.late(), 0.22, 0.1);
                }
                for (k, tone) in WAYS[place % 4].iter().enumerate() {
                    let Some(tone) = tone else { continue };
                    let hard = if k % 4 == 0 { 0.42 } else { 0.31 };
                    let at = start + bar * k as f32 / 8.0 + hand.late();
                    let side = [-0.45, 0.35, -0.15, 0.5][k % 4];
                    band.pluck(chord.1[*tone], at, hard * hand.force(), side);
                }
            }
            Bed::Beat => {
                let beat = bar / 4.0;
                // The off-beats come late: that is the swing.
                let at = |eighth: usize| {
                    start + beat * ((eighth / 2) as f32 + if eighth % 2 == 1 { 0.58 } else { 0.0 })
                };
                for (k, note) in chord.1.iter().enumerate() {
                    let roll = 0.012 * k as f32;
                    band.piano(
                        *note,
                        at(0) + roll + hand.late(),
                        beat * 2.4,
                        0.19 * hand.force(),
                    );
                    if place % 2 == 1 || k > 0 {
                        band.piano(*note, at(5) + hand.late(), beat * 1.2, 0.11 * hand.force());
                    }
                }
                band.bass(chord.0, at(0), beat * 1.4, 0.18);
                if opening {
                    return;
                }
                band.bass(chord.0, at(3), beat * 0.5, 0.12);
                band.bass(
                    chord.0 + if place.is_multiple_of(2) { 7 } else { 12 },
                    at(5),
                    beat * 1.1,
                    0.11,
                );
                band.kick(at(0), 0.32);
                band.kick(at(5), 0.19 * hand.force());
                for eighth in [2, 6] {
                    band.brush(
                        place as u64 * 8 + eighth as u64,
                        at(eighth),
                        0.17 * hand.force(),
                    );
                }
                for eighth in 0..8 {
                    let hard = if eighth % 2 == 0 { 0.032 } else { 0.05 };
                    let seed = place as u64 * 8 + eighth as u64;
                    band.shaker(seed, at(eighth) + hand.late(), hard * hand.force());
                }
            }
            // See `repeat`.
            Bed::Arcade | Bed::Forest => {}
        }
    }

    /// The last chord, `left` samples before the end.
    fn end(self, band: &mut Band, bars: usize, chord: &Chord, left: usize) {
        let start = (bars * band.bar) as f32 / SR;
        let rings = left as f32 / SR;
        match self {
            Bed::Pads => {
                band.pad(chord.1, start, rings * 0.8, 0.15);
                band.bass(chord.0, start, rings * 0.7, 0.10);
            }
            Bed::Plucks => {
                band.pad(&chord.1[..3], start, rings * 0.7, 0.045);
                band.pluck(chord.0, start, 0.5, 0.0);
                // Slowly from the bottom to the top.
                for (k, note) in chord.1.iter().enumerate() {
                    let at = start + 0.09 * (k + 1) as f32 * (1.0 + 0.15 * k as f32);
                    band.pluck(*note, at, 0.36, [-0.4, 0.3, -0.1, 0.4, 0.0][k % 5]);
                }
            }
            Bed::Beat => {
                for (k, note) in chord.1.iter().chain(&[70]).enumerate() {
                    band.piano(*note, start + 0.03 * k as f32, rings * 0.9, 0.17);
                }
                band.bass(chord.0, start, rings * 0.5, 0.17);
                band.kick(start, 0.24);
            }
            Bed::Arcade | Bed::Forest => {}
        }
    }
}

/// A player is never quite on the beat and never hits twice the same.
struct Hand(Rng);

impl Hand {
    /// Up to 9 ms late.
    fn late(&mut self) -> f32 {
        0.0045 * (1.0 + self.0.next() as f32)
    }

    fn force(&mut self) -> f32 {
        1.0 + 0.14 * self.0.next() as f32
    }
}

fn hz(note: i32) -> f32 {
    440.0 * 2f32.powf((note - 69) as f32 / 12.0)
}

/// Rises smoothly from 0 to 1.
fn ease(x: f32) -> f32 {
    0.5 - 0.5 * (std::f32::consts::PI * x.clamp(0.0, 1.0)).cos()
}

/// The instruments and what they have played.
struct Band {
    /// Samples a bar takes.
    bar: usize,
    left: Vec<f32>,
    right: Vec<f32>,
    /// One turn of the pad's wave for each note, dark and bright.
    waves: Vec<(i32, [Vec<f32>; 2])>,
    strings: Vec<(i32, Vec<f32>)>,
}

impl Band {
    fn new(length: usize, bar: usize) -> Self {
        Band {
            bar,
            left: vec![0.0; length],
            right: vec![0.0; length],
            waves: Vec::new(),
            strings: Vec::new(),
        }
    }

    /// Adds `sound(i)` for `seconds` from `start`; it gives left and right.
    fn add(&mut self, start: f32, seconds: f32, mut sound: impl FnMut(usize) -> (f32, f32)) {
        let from = (start * SR).round() as usize;
        let until = (from + (seconds * SR) as usize).min(self.left.len());
        for i in from.min(until)..until {
            let (left, right) = sound(i - from);
            self.left[i] += left;
            self.right[i] += right;
        }
    }

    /// A chord of slightly mistuned strings that swell and get brighter and darker.
    fn pad(&mut self, notes: &[i32], start: f32, seconds: f32, level: f32) {
        /// Out of tune by this much, and where it stands from left to right.
        const PLAYERS: [(f32, f32, f32); 4] = [
            (-0.0042, -0.8, 0.1),
            (-0.0011, 0.3, 0.6),
            (0.0014, -0.3, 0.35),
            (0.0039, 0.8, 0.85),
        ];
        let level = level / (notes.len() as f32).sqrt();
        for (k, note) in notes.iter().enumerate() {
            let [dark, bright] = self.wave(*note);
            let swell = 6.1 + 1.7 * k as f32;
            for (off, side, phase) in PLAYERS {
                let step = hz(*note) * (1.0 + off) * WAVE as f32 / SR;
                let (left, right) = ((1.0 - side).sqrt() * 0.7, (1.0 + side).sqrt() * 0.7);
                let mut at = (phase + 0.17 * k as f32) * WAVE as f32;
                self.add(start, seconds, |i| {
                    let t = i as f32 / SR;
                    at = (at + step) % WAVE as f32;
                    let (n, part) = (at as usize, at.fract());
                    let read = |w: &[f32]| w[n] + (w[n + 1] - w[n]) * part;
                    let open = 0.45 + 0.3 * (TAU * (t / swell + phase)).sin();
                    let wave = read(&dark) * (1.0 - open) + read(&bright) * open;
                    let shape = ease(t / 1.3) * ease((seconds - t) / 1.8);
                    let sound = level * 0.5 * shape * wave;
                    (left * sound, right * sound)
                });
            }
        }
    }

    fn wave(&mut self, note: i32) -> [Vec<f32>; 2] {
        if let Some((_, wave)) = self.waves.iter().find(|(n, _)| *n == note) {
            return wave.clone();
        }
        let base = hz(note);
        let wave = [600.0f32, 2_300.0].map(|cut| {
            let mut wave = vec![0.0; WAVE + 1];
            let mut overtone = 1;
            while overtone as f32 * base < 6_000.0 {
                let n = overtone as f32;
                // A saw through a soft low-pass.
                let level = 0.6 / n / (1.0 + (n * base / cut).powi(4)).sqrt();
                for (i, w) in wave.iter_mut().enumerate() {
                    *w += level * (TAU * n * i as f32 / WAVE as f32 + 1.3 * n * n).sin();
                }
                overtone += 1;
            }
            wave
        });
        self.waves.push((note, wave.clone()));
        wave
    }

    /// A round bass.
    fn bass(&mut self, note: i32, start: f32, seconds: f32, level: f32) {
        let f = hz(note);
        self.add(start, seconds, |i| {
            let t = i as f32 / SR;
            let turn = TAU * f * t;
            let wave = turn.sin() + 0.32 * (2.0 * turn).sin() + 0.09 * (3.0 * turn).sin();
            let shape =
                ease(t / 0.03) * ease((seconds - t) / 0.35) * (0.55 + 0.45 * (-t / 0.8).exp());
            let sound = level * shape * wave;
            (sound, sound)
        });
    }

    /// A breath of air behind the pads.
    fn air(&mut self, seed: u64, start: f32, seconds: f32, level: f32) {
        let mut noise = [Rng(0xA14 + seed), Rng(0xB27 + seed)];
        let mut soft = [
            Biquad::new(Pass::Band, 900.0, 0.6),
            Biquad::new(Pass::Band, 1_100.0, 0.6),
        ];
        self.add(start, seconds, |i| {
            let t = i as f32 / SR;
            let shape = ease(t / (seconds * 0.5)) * ease((seconds - t) / (seconds * 0.5));
            let mut side = |k: usize| level * shape * soft[k].run(noise[k].next()) as f32 * 3.0;
            (side(0), side(1))
        });
    }

    /// A plucked string, from left (-1) to right (1).
    fn pluck(&mut self, note: i32, start: f32, level: f32, side: f32) {
        if !self.strings.iter().any(|(n, _)| *n == note) {
            self.strings.push((note, string(note)));
        }
        let at = self
            .strings
            .iter()
            .position(|(n, _)| *n == note)
            .expect("just made");
        let sound = std::mem::take(&mut self.strings[at].1);
        let (left, right) = ((1.0 - side).sqrt() * 0.7, (1.0 + side).sqrt() * 0.7);
        self.add(start, sound.len() as f32 / SR, |i| {
            (left * level * sound[i], right * level * sound[i])
        });
        self.strings[at].1 = sound;
    }

    /// An electric piano: a bell that turns into a hum.
    fn piano(&mut self, note: i32, start: f32, seconds: f32, level: f32) {
        let f = hz(note);
        // It moves from side to side once a bar.
        let turn = TAU * SR / self.bar as f32;
        self.add(start, seconds + 0.2, |i| {
            let t = i as f32 / SR;
            let hum = TAU * f * t;
            let hammer = 1.9 * (-t / 0.28).exp() + 0.35 * (-t / 1.5).exp();
            let tine = 0.10 * (-t / 0.07).exp() * (7.0 * hum).sin();
            let wave = (hum + hammer * hum.sin()).sin() + tine;
            let shape = ease(t / 0.006) * (-t / 1.3).exp() * ease((seconds + 0.2 - t) / 0.2);
            let side = 0.35 * (turn * (start + t)).sin();
            let sound = level * shape * wave;
            ((1.0 - side) * sound, (1.0 + side) * sound)
        });
    }

    fn kick(&mut self, start: f32, level: f32) {
        let mut turn = 0.0;
        self.add(start, 0.5, |i| {
            let t = i as f32 / SR;
            turn += TAU * (47.0 + 65.0 * (-t / 0.028).exp()) / SR;
            let sound = level * ease(t / 0.004) * (-t / 0.13).exp() * ease((0.5 - t) / 0.1);
            let sound = sound * turn.sin();
            (sound, sound)
        });
    }

    /// Brushes on a snare drum.
    fn brush(&mut self, seed: u64, start: f32, level: f32) {
        let mut noise = Rng(0x5AA5 + seed);
        let mut skin = Biquad::new(Pass::Band, 2_300.0, 0.7);
        self.add(start, 0.4, |i| {
            let t = i as f32 / SR;
            let hiss = 2.2 * skin.run(noise.next()) as f32 * ease(t / 0.009) * (-t / 0.075).exp();
            let drum = 0.5 * (TAU * 185.0 * t).sin() * (-t / 0.05).exp();
            let sound = level * (hiss + drum) * ease((0.4 - t) / 0.1);
            (0.9 * sound, 1.1 * sound)
        });
    }

    fn shaker(&mut self, seed: u64, start: f32, level: f32) {
        let mut noise = Rng(0x0DD5 + seed);
        let mut bright = Biquad::new(Pass::Band, 7_500.0, 0.8);
        self.add(start, 0.14, |i| {
            let t = i as f32 / SR;
            let shape = ease(t / 0.014) * (-t / 0.028).exp() * ease((0.14 - t) / 0.05);
            let sound = level * 3.0 * shape * bright.run(noise.next()) as f32;
            (1.25 * sound, 0.75 * sound)
        });
    }

    /// Puts the band in a room and lets the last chord end in silence.
    fn finish(mut self, (wet, rings): (f32, f32), gain: f32) -> (Vec<f32>, Vec<f32>) {
        let mut room = Room::new(rings);
        let mut clear = [
            Biquad::new(Pass::High, 28.0, 0.7),
            Biquad::new(Pass::High, 28.0, 0.7),
        ];
        let length = self.left.len();
        let hush = (1.6 * SR) as usize;
        for (i, (left, right)) in self.left.iter_mut().zip(&mut self.right).enumerate() {
            let (l, r) = room.hear((*left + *right) * 0.5);
            let out = gain * ease((length - 1 - i) as f32 / hush as f32);
            *left = out * clear[0].run(f64::from(*left + wet * l)) as f32;
            *right = out * clear[1].run(f64::from(*right + wet * r)) as f32;
        }
        (self.left, self.right)
    }
}

/// Samples in one turn of a pad's wave.
const WAVE: usize = 2048;

/// A plucked string after Karplus and Strong: a burst of noise that goes round and round in a loop
/// as long as one turn of the note, and gets softer and duller each time.
fn string(note: i32) -> Vec<f32> {
    let f = hz(note);
    // How long it rings: low strings longer.
    let rings = (4.8 * (130.0 / f).powf(0.35)).clamp(2.0, 5.5);
    let turn = SR / f - 0.5;
    let size = turn as usize;
    // The part of a sample that does not fit is made up by an all-pass.
    let part = turn - size as f32;
    let tune = (1.0 - part) / (1.0 + part);
    let keep = 10f32.powf(-3.0 / (f * rings));
    let mut noise = Rng(0x57A1 + note as u64);
    let mut soft = Biquad::new(Pass::Low, f64::from((f * 7.0).min(5_000.0)), 0.6);
    let mut line: Vec<f32> = (0..size).map(|_| soft.run(noise.next()) as f32).collect();
    // Plucked a fifth of the way along, which thins out every fifth overtone.
    let thumb = size / 5;
    let burst = line.clone();
    for i in 0..size {
        line[i] -= 0.8 * burst[(i + size - thumb) % size];
    }
    let mean = line.iter().sum::<f32>() / size as f32;
    line.iter_mut().for_each(|s| *s -= mean);
    let (mut before, mut last_in, mut last_out) = (0.0, 0.0, 0.0);
    let length = (rings * 1.1 * SR) as usize;
    let mut out: Vec<f32> = (0..length)
        .map(|i| {
            let now = line[i % size];
            let dull = keep * 0.5 * (now + before);
            before = now;
            let tuned = tune * (dull - last_out) + last_in;
            (last_in, last_out) = (dull, tuned);
            line[i % size] = tuned;
            let t = i as f32 / SR;
            now * ease(t / 0.002) * ease((length - i) as f32 / SR / 0.3)
        })
        .collect();
    let peak = out.iter().fold(1e-9f32, |peak, s| peak.max(s.abs()));
    out.iter_mut().for_each(|s| *s /= peak);
    out
}

/// The echo of a room: eight delays that feed each other.
struct Room {
    lines: [Vec<f32>; 8],
    keep: [f32; 8],
    dull: [f32; 8],
    at: usize,
}

impl Room {
    fn new(rings: f32) -> Self {
        const LONG: [usize; 8] = [1433, 1601, 1867, 2053, 2251, 2399, 2617, 2797];
        Room {
            lines: LONG.map(|n| vec![0.0; n]),
            keep: LONG.map(|n| 10f32.powf(-3.0 * n as f32 / SR / rings)),
            dull: [0.0; 8],
            at: 0,
        }
    }

    fn hear(&mut self, x: f32) -> (f32, f32) {
        let at = self.at;
        self.at += 1;
        let heard: [f32; 8] = std::array::from_fn(|k| self.lines[k][at % self.lines[k].len()]);
        let shared = heard.iter().sum::<f32>() * 0.25;
        for (k, heard) in heard.iter().enumerate() {
            // Walls swallow the high notes first.
            self.dull[k] += 0.55 * (heard - shared - self.dull[k]);
            let size = self.lines[k].len();
            self.lines[k][at % size] = x + self.keep[k] * self.dull[k];
        }
        let side = |from: usize| (from..8).step_by(2).map(|k| heard[k]).sum::<f32>() * 0.35;
        (side(0), side(1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{AssetRole, Canvas, Clip, Item, ItemBody, VideoKind};

    fn listen(bed: Bed, seconds: f64) -> Vec<[f32; 2]> {
        let mut heard = Vec::new();
        let total = (seconds * f64::from(RATE)).round() as usize;
        play(bed, total, &mut |left, right| {
            heard.push([left, right]);
            Ok(())
        })
        .unwrap();
        assert_eq!(heard.len(), total, "{bed:?} of {seconds} s");
        heard
    }

    /// The level in dB of each tenth of a second.
    fn levels(sound: &[[f32; 2]]) -> Vec<f32> {
        let power = |w: &[[f32; 2]]| w.iter().flatten().map(|s| s * s).sum::<f32>() / 9_600.0;
        sound
            .as_chunks::<4_800>()
            .0
            .iter()
            .map(|w| 10.0 * power(w).max(1e-12).log10())
            .collect()
    }

    #[test]
    fn a_loop_of_the_kit_goes_on_for_any_length_and_fades_at_the_end() {
        for bed in [Bed::Arcade, Bed::Forest] {
            for seconds in [3.0, 27.0, 62.5] {
                let sound = listen(bed, seconds);
                let levels = levels(&sound);
                let n = levels.len();
                let hole = levels[..n - 21].iter().any(|level| *level < -48.0);
                assert!(!hole, "{bed:?} of {seconds} s: {levels:?}");
                assert_eq!(sound.last(), Some(&[0.0, 0.0]));
            }
        }
    }

    /// A cut on a beat is a cut on a chord: the beats are where the bars really are.
    #[test]
    fn the_beats_of_a_bed_are_the_ones_it_is_played_on() {
        let dir = tempfile::tempdir().unwrap();
        let file = bed(dir.path(), Bed::Beat, 45.0).unwrap();
        let known = beats(&file).unwrap();
        let sound = listen(Bed::Beat, 45.0);
        // Each chord from the third bar on begins with a kick: much louder just after than before.
        for at in &known.downbeats[2..known.downbeats.len() - 2] {
            let at = (at * f64::from(RATE)) as usize;
            let power = |part: &[[f32; 2]]| part.iter().flatten().map(|s| s * s).sum::<f32>();
            let (before, after) = (power(&sound[at - 1_200..at]), power(&sound[at..at + 4_800]));
            assert!(
                after > before * 6.0,
                "nothing begins at {at}: {before} {after}"
            );
        }
        assert!((known.beats[4] - known.downbeats[1]).abs() < 1e-9);
        assert!(
            beats(Path::new("beat.wav")).is_none(),
            "somebody's own file"
        );
        assert_eq!(
            beats(Path::new("music-forest-1-480000.wav")).unwrap().tempo,
            0.0
        );
    }

    #[test]
    fn a_bed_of_any_length_rings_out_and_is_never_cut() {
        for bed in [Bed::Pads, Bed::Plucks, Bed::Beat] {
            for seconds in [3.0, 5.5, 14.2, 47.0, 95.37] {
                let sound = listen(bed, seconds);
                let peak = sound
                    .iter()
                    .flatten()
                    .fold(0f32, |peak, s| peak.max(s.abs()));
                assert!(
                    (0.1..0.95).contains(&peak),
                    "{bed:?} of {seconds} s peaks at {peak}"
                );
                assert!(sound.last().unwrap().iter().all(|s| s.abs() < 1e-4));
                let levels = levels(&sound);
                let n = levels.len();
                // Quieter and quieter to the end, and still there a second before it.
                let (late, end) = (levels[n - 12], levels[n - 1]);
                let falls = levels[n - 9..].windows(2).all(|w| w[1] < w[0]);
                assert!(
                    falls && late > end + 10.0,
                    "{bed:?} of {seconds} s: {levels:?}"
                );
                assert!(
                    late > -60.0,
                    "{bed:?} of {seconds} s goes silent early: {late} dB"
                );
                // No hole anywhere before it rings out.
                let quiet = levels[3..n * 6 / 10].iter().fold(0f32, |a, b| a.min(*b));
                assert!(
                    quiet > -48.0,
                    "{bed:?} of {seconds} s has a hole: {quiet} dB"
                );
            }
        }
    }

    /// A long bed is copies of one round. Where one ends and the next begins nothing may jump, and
    /// the copy must be what playing on would have given.
    #[test]
    fn a_round_goes_over_into_the_next_one() {
        for bed in Bed::ALL {
            let Some(score) = bed.score() else { continue };
            let round = score.bar * score.round.len() as f64;
            let sound = listen(bed, round * 5.0 + score.ring + score.bar * 3.0);
            let bar = ((sound.len() as f64 / f64::from(RATE) - score.ring) * f64::from(RATE)
                / (score.round.len() * 5 + 3) as f64) as usize;
            let steps: Vec<f32> = sound
                .windows(2)
                .map(|w| (w[1][0] - w[0][0]).abs())
                .collect();
            for turn in 1..=5 {
                let seam = turn * bar * score.round.len();
                let around = &steps[seam - 2_400..seam + 2_400];
                let most = around.iter().fold(0f32, |most, step| most.max(*step));
                assert!(
                    steps[seam - 1] <= most * 0.9 + 1e-4,
                    "{bed:?} clicks at round {turn}"
                );
            }
            // The third round is a copy of the second; the first bar after the copies, which was
            // played on from the second, sounds like the one after the first.
            let at = |turn: usize, i: usize| sound[turn * bar * score.round.len() + i][0];
            let off = (0..bar / 2)
                .map(|i| (at(1, i) - at(2, i)).abs())
                .fold(0f32, f32::max);
            assert!(off < 0.01, "{bed:?}: the copy is {off} off");
        }
    }

    #[test]
    fn beds_are_equally_loud() {
        if crate::media::ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        for kind in Bed::ALL {
            for seconds in [12.0, 75.0] {
                let file = bed(dir.path(), kind, seconds).unwrap();
                let lufs = super::super::loudness(&file, None).unwrap();
                println!("{kind:?} of {seconds} s: {lufs} LUFS");
                assert!(
                    (lufs - BED_LUFS).abs() < 1.5,
                    "{kind:?} of {seconds} s: {lufs} LUFS"
                );
            }
        }
    }

    #[test]
    fn a_bed_is_laid_under_the_whole_edit() {
        if crate::media::ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let ws = Workspace::init(dir.path()).unwrap();
        let folder = ws.root.join("projects/talk");
        let mut project = Project::new("talk", VideoKind::Vlog, Canvas::vertical());
        assert!(lay_bed(&ws, &mut project, &folder, Bed::Pads).is_err());
        let talk = bed(&folder, Bed::Beat, 9.0).unwrap();
        let talk = ws
            .add_asset(&mut project, &folder, &talk, AssetRole::Voice)
            .unwrap();
        let clip = Item::new("a", 0.0, 9.0, ItemBody::Clip(Clip::new(talk, 0.0)));
        project
            .tracks
            .iter_mut()
            .find(|t| t.id == "sfx")
            .unwrap()
            .items
            .push(clip);
        for kind in [Bed::Pads, Bed::Plucks] {
            lay_bed(&ws, &mut project, &folder, kind).unwrap();
        }
        let music = &project.track("music").unwrap().items;
        assert_eq!(
            (music.len(), music[0].start, music[0].duration),
            (1, 0.0, 9.0)
        );
        assert!(music[0].clip().unwrap().duck);
        let asset = project.asset(&music[0].clip().unwrap().asset).unwrap();
        assert!(asset.path.to_string_lossy().contains("plucks"));
    }

    /// Somebody who talks quietly into a phone is not drowned by the music.
    #[test]
    fn music_stays_under_a_quiet_voice() {
        if crate::media::ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let ws = Workspace::init(dir.path()).unwrap();
        for voice_db in [-16, -30, -44] {
            let folder = ws.root.join(format!("projects/talk{voice_db}"));
            std::fs::create_dir_all(&folder).unwrap();
            let talk = folder.join("talk.wav");
            crate::media::run(crate::media::ffmpeg_command().unwrap().args([
                "-f",
                "lavfi",
                "-i",
                "anoisesrc=a=1:c=pink:r=48000:d=8",
                "-af",
                &format!("loudnorm=I=-16:TP=-1,volume={}dB", voice_db + 16),
                "-ar",
                "48000",
                talk.to_str().unwrap(),
            ]))
            .unwrap();
            let mut project = Project::new("talk", VideoKind::Vlog, Canvas::vertical());
            let voice = ws
                .add_asset(&mut project, &folder, &talk, AssetRole::Voice)
                .unwrap();
            let clip = Item::new("a", 0.0, 8.0, ItemBody::Clip(Clip::new(voice, 0.0)));
            let sounds = project.tracks.iter_mut().find(|t| t.id == "sfx").unwrap();
            sounds.items.push(clip);
            let mix = |project: &Project| {
                let wav = folder.join("mix.wav");
                crate::render::mix_audio(project, &folder, &wav, Some((2.0, 6.0)), false).unwrap();
                crate::media::pcm(&wav, 48_000, 2, None).unwrap()
            };
            let alone = mix(&project);
            lay_bed(&ws, &mut project, &folder, Bed::Beat).unwrap();
            let both = mix(&project);
            let level =
                |x: &mut dyn Iterator<Item = f32>| 10.0 * x.map(|s| s * s).sum::<f32>().log10();
            let music = level(&mut both.iter().zip(&alone).map(|(both, voice)| both - voice));
            let under = level(&mut alone.iter().copied()) - music;
            assert!(
                (5.0..28.0).contains(&under),
                "{voice_db} dB: {under} dB under"
            );
        }
    }
}
