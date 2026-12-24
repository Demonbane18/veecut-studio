//! A clip's sound: on its own, backwards, or following a changing speed at its own pitch.

use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

use anyhow::{Context, Result, bail};
use tempfile::{NamedTempFile, TempPath};

use super::{Job, Made, Shot, TimeMap, Tool, made};
use crate::media;
use crate::ops::{self, Op};
use crate::project::{AssetRole, Clip, Item, ItemBody, Project, TrackKind};

/// Samples a second of every mix.
pub(super) const RATE: u32 = 48_000;
/// Samples read and written at a time.
const CHUNK: usize = 1 << 15;

/// Stereo samples kept on disk, so an hour of sound takes no more memory than a second.
pub(super) struct Pcm {
    file: File,
    path: TempPath,
    /// Samples per channel.
    len: usize,
    bytes: Vec<u8>,
}

type Sample = [f32; 2];

impl Pcm {
    fn open(path: TempPath) -> Result<Pcm> {
        let file = File::open(&path)?;
        let len = file.metadata()?.len() as usize / 8;
        Ok(Pcm {
            file,
            path,
            len,
            bytes: Vec::new(),
        })
    }

    /// The sound of `source` from second `from` to `to`. It ends early where the file does.
    pub fn read(source: &Path, from: f64, to: f64) -> Result<Pcm> {
        let file = temp()?.into_temp_path();
        let mut cmd = media::ffmpeg_command()?;
        cmd.args(["-y", "-ss", &format!("{from:.6}"), "-i"])
            .arg(source)
            .args(["-t", &format!("{:.6}", (to - from).max(0.0))])
            .args(["-map", &format!("0:{}", media::SOUND), "-af"])
            .args([media::IN_TIME, "-ac", "2", "-ar", &RATE.to_string()])
            .args(["-f", "f32le"])
            .arg(&file);
        media::run(&mut cmd)
            .with_context(|| format!("reading the sound of {}", source.display()))?;
        Pcm::open(file)
    }

    /// Makes samples with `next`, which fills the buffer it gets, until there are `len`.
    fn make(len: usize, mut next: impl FnMut(usize, &mut [Sample]) -> Result<()>) -> Result<Pcm> {
        let file = temp()?;
        let mut out = BufWriter::new(file.as_file());
        let mut samples = vec![[0f32; 2]; CHUNK];
        let mut at = 0;
        while at < len {
            let n = CHUNK.min(len - at);
            next(at, &mut samples[..n])?;
            for value in samples[..n].as_flattened() {
                out.write_all(&value.to_le_bytes())?;
            }
            at += n;
        }
        out.flush()?;
        drop(out);
        Pcm::open(file.into_temp_path())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The samples from `at` on; silence before the first and after the last.
    fn get(&mut self, at: i64, out: &mut [Sample]) -> Result<()> {
        out.fill([0.0; 2]);
        let first = at.max(0) as usize;
        let end = (at + out.len() as i64).clamp(0, self.len as i64) as usize;
        if first >= end {
            return Ok(());
        }
        self.bytes.resize((end - first) * 8, 0);
        self.file.seek(SeekFrom::Start(first as u64 * 8))?;
        self.file.read_exact(&mut self.bytes)?;
        let skip = (first as i64 - at) as usize;
        let values = self.bytes.as_chunks::<4>().0.iter();
        for (to, from) in out[skip..].as_flattened_mut().iter_mut().zip(values) {
            *to = f32::from_le_bytes(*from);
        }
        Ok(())
    }

    /// `len` samples from `at` on, silence where there are none.
    pub fn part(mut self, at: i64, len: usize) -> Result<Pcm> {
        Pcm::make(len, |done, out| self.get(at + done as i64, out))
    }

    /// The last `len` samples first.
    pub fn backwards(mut self, len: usize) -> Result<Pcm> {
        Pcm::make(len, |done, out| {
            self.get((len - done - out.len()) as i64, out)?;
            out.reverse();
            Ok(())
        })
    }

    /// `len` samples of this sound played along `place`, which says what sample to hear at a
    /// sample of the result. The pitch stays: short overlapping pieces are laid where each one
    /// goes on from the last (WSOLA), which also leaves no clicks where the speed changes.
    pub fn follow(mut self, len: usize, place: impl Fn(f64) -> f64) -> Result<Pcm> {
        const HALF: usize = 1024; // 21 ms, half of a piece
        const REACH: usize = 512; // how far a piece may move to fit
        let rise: Vec<f32> = (0..HALF)
            .map(|i| 0.5 - 0.5 * (std::f32::consts::PI * i as f32 / HALF as f32).cos())
            .collect();
        let mut piece = [[0f32; 2]; HALF * 2];
        let mut tail = [[0f32; 2]; HALF];
        let mut goes_on: Option<i64> = None;
        let mut near = [[0f32; 2]; HALF + REACH * 2];
        let mut ready: Vec<Sample> = Vec::new();
        // Piece `k` is centred on sample `k * HALF`; the first one only fills `tail`.
        let mut k = 0;
        Pcm::make(len, |_, out| {
            while ready.len() < out.len() {
                let want = place((k * HALF) as f64).round() as i64 - HALF as i64;
                let at = match goes_on {
                    None => want,
                    Some(next) => {
                        self.get(next, &mut piece[..HALF])?;
                        self.get(want - REACH as i64, &mut near)?;
                        want - REACH as i64 + best_fit(&piece[..HALF], &near) as i64
                    }
                };
                self.get(at, &mut piece)?;
                if k > 0 {
                    ready.extend((0..HALF).map(|i| {
                        [0, 1].map(|c| tail[i][c] * (1.0 - rise[i]) + piece[i][c] * rise[i])
                    }));
                }
                tail.copy_from_slice(&piece[HALF..]);
                goes_on = Some(at + HALF as i64);
                k += 1;
            }
            out.copy_from_slice(&ready[..out.len()]);
            ready.drain(..out.len());
            Ok(())
        })
    }
}

fn temp() -> Result<NamedTempFile> {
    NamedTempFile::new().context("creating a temp file for the sound")
}

/// Where in `near` the sound is most like `next`; the middle when nothing is.
fn best_fit(next: &[Sample], near: &[Sample]) -> usize {
    let mono = |s: &[Sample]| -> Vec<f32> { s.iter().map(|s| s[0] + s[1]).collect() };
    let (next, near) = (mono(next), mono(near));
    let alike = |at: usize, step: usize| {
        let (mut both, mut own) = (0f32, 1e-9f32);
        for (a, b) in next.iter().zip(&near[at..]).step_by(step) {
            both += a * b;
            own += b * b;
        }
        both / own.sqrt()
    };
    let last = near.len() - next.len();
    let off = |at: usize| at.abs_diff(last / 2);
    let best = |from: usize, to: usize, by: usize, step: usize| {
        (from..=to)
            .step_by(by)
            .map(|at| (alike(at, step), at))
            .max_by(|a, b| a.0.total_cmp(&b.0).then(off(b.1).cmp(&off(a.1))))
            .map_or(last / 2, |(_, at)| at)
    };
    let rough = best(0, last, 4, 4);
    best(rough.saturating_sub(3), (rough + 3).min(last), 1, 1)
}

/// Writes `sound` as a WAV file.
pub(super) fn save(sound: &Pcm, out: &Path) -> Result<()> {
    let mut cmd = media::ffmpeg_command()?;
    cmd.arg("-y");
    sound.input(&mut cmd);
    cmd.args(["-c:a", "pcm_s16le", "-f", "wav"]).arg(out);
    media::run(&mut cmd).context("saving the sound")?;
    Ok(())
}

/// How much more of the recording a detached sound holds on each side, so it can start before
/// the picture or go on after it.
const AROUND: f64 = 10.0;

/// Puts a clip's sound on an audio track as its own item, and mutes the clip.
pub fn sound(job: &mut Job, project: &Project, item: &str) -> Result<Made> {
    let shot = Shot::of(project, job.dir, item)?;
    let kind = project.tracks[shot.track].kind;
    if kind == TrackKind::Audio {
        bail!("This is a sound already.");
    }
    if !shot.asset.has_audio {
        bail!("This clip has no sound.");
    }
    if shot.clip.muted && kind == TrackKind::Main {
        bail!("This clip is muted. Turn its sound on first.");
    }
    let mut next = project.clone();
    let wide = Shot {
        from: (shot.from - AROUND).max(0.0),
        to: (shot.to + AROUND).min(shot.asset.duration.max(shot.to)),
        ..shot.clone()
    };
    // On the main track it counted as the voice: cleaned up, and music dips under it.
    let role = match (kind, shot.asset.role) {
        (TrackKind::Main, _) | (_, AssetRole::Source) => AssetRole::Voice,
        (_, role) => role,
    };
    let asset = made::make(job, &mut next, &wide, Tool::Sound, role, |_, out, tool| {
        save(&Pcm::read(&wide.file, wide.from, wide.to)?, out)?;
        Ok(tool)
    })?;

    // Heard exactly as before: at the same moment, speed and level, with the same fades.
    let mut clip = Clip::new(asset, shot.from - wide.from);
    clip.speed = shot.clip.speed;
    clip.volume = shot.clip.volume;
    clip.clean = shot.clip.clean;
    clip.voice = shot.clip.voice;
    let (before, after) = overlaps(project, &shot);
    clip.fade_in = shot.clip.fade_in.max(before);
    clip.fade_out = shot.clip.fade_out.max(after);
    let id = next.new_id("clip");
    let (start, duration) = (shot.item.start, shot.item.duration);
    let track = free_track(&mut next, start, start + duration)?;
    let mut patches = vec![Op::AddItem {
        track,
        item: Item::new(id.clone(), start, duration, ItemBody::Clip(clip)),
    }];
    if !shot.clip.muted {
        patches.push(Op::Patch {
            item: item.into(),
            patch: serde_json::json!({ "muted": true }),
        });
    }
    ops::apply_all(&mut next, &patches)?;
    Ok(Made {
        said: "The sound is on its own track now".into(),
        items: vec![id, item.into()],
        moved: TimeMap::default(),
        project: next,
    })
}

/// How long a main-track clip crossfades with the one before it and the one after it.
fn overlaps(p: &Project, shot: &Shot) -> (f64, f64) {
    if shot.track != 0 {
        return (0.0, 0.0);
    }
    let items = &p.main().items;
    let shared = |a: Option<&Item>, b: Option<&Item>| match (a, b) {
        (Some(a), Some(b)) => (a.end() - b.start).max(0.0),
        _ => 0.0,
    };
    let i = shot.index;
    let before = i.checked_sub(1).and_then(|i| items.get(i));
    (
        shared(before, items.get(i)),
        shared(items.get(i), items.get(i + 1)),
    )
}

/// The track detached sounds go on: one named for them with room there, else a new one.
fn free_track(p: &mut Project, from: f64, to: f64) -> Result<String> {
    const NAME: &str = "Clip sound";
    let free = p.tracks.iter().find(|track| {
        track.kind == TrackKind::Audio
            && track.name == NAME
            && track
                .items
                .iter()
                .all(|item| item.end() <= from + 1e-6 || item.start >= to - 1e-6)
    });
    if let Some(track) = free {
        return Ok(track.id.clone());
    }
    let add = Op::AddTrack {
        kind: TrackKind::Audio,
        name: Some(NAME.into()),
    };
    Ok(ops::apply(p, &add)?.items.remove(0))
}
