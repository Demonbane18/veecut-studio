//! Local transcription with whisper.cpp (through whisper-rs), behind the `whisper` cargo feature.
//! Models come from https://huggingface.co/ggerganov/whisper.cpp, pinned to one commit with a
//! fixed size and SHA-256, and live in `~/.veecut/models`.

use std::path::{Path, PathBuf};
#[cfg(feature = "whisper")]
use std::time::Duration;

#[cfg(feature = "whisper")]
use anyhow::{Context, ensure};
use anyhow::{Result, bail};

#[cfg(feature = "whisper")]
use super::isolated::{self, Heard, Job};
use crate::config;
use crate::generate::Stop;
use crate::transcript::Transcript;

/// A ggml model VeeCut knows how to fetch.
#[cfg_attr(not(feature = "whisper"), allow(dead_code))]
struct Model {
    name: &'static str,
    file: &'static str,
    /// Exact size of `file` at [`REVISION`].
    bytes: u64,
    /// Lowercase hex SHA-256 of `file` at [`REVISION`].
    sha256: &'static str,
}

/// How long a server may say nothing before a download counts as broken off.
#[cfg(feature = "whisper")]
const SILENCE: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 30 });

/// ggerganov/whisper.cpp commit (2024-10-29) the models are fetched from and checked against.
/// Update it together with every size and digest below.
#[cfg(feature = "whisper")]
const REVISION: &str = "5359861c739e955e79d9a303bcbc70fb988958b1";

const DEFAULT_MODEL: &str = "large-v3-turbo";
const MODELS: [Model; 4] = [
    Model {
        name: "large-v3-turbo",
        file: "ggml-large-v3-turbo-q5_0.bin",
        bytes: 574041195,
        sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
    },
    Model {
        name: "base",
        file: "ggml-base.bin",
        bytes: 147951465,
        sha256: "60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe",
    },
    Model {
        name: "small",
        file: "ggml-small.bin",
        bytes: 487601967,
        sha256: "1be3a9b2063867b937e64e2ec7483364a79917e157fa98c5d94b5c1fffea987b",
    },
    Model {
        name: "medium",
        file: "ggml-medium.bin",
        bytes: 1533763059,
        sha256: "6c14d5adee5f86394037b4e4e8b59f1673b6cee10e3cf0b11bbdbee79c156208",
    },
];

fn model(name: &str) -> Result<&'static Model> {
    match MODELS.iter().find(|m| m.name == name) {
        Some(m) => Ok(m),
        None => bail!(
            "unknown local whisper model \"{name}\"; choose one of {}",
            MODELS.iter().map(|m| m.name).collect::<Vec<_>>().join(", ")
        ),
    }
}

fn model_path(m: &Model) -> PathBuf {
    config::home().join("models").join(m.file)
}

pub(super) fn status() -> String {
    let m = &MODELS[0];
    let path = model_path(m);
    if !cfg!(feature = "whisper") {
        return "local: this VeeCut was built without whisper.cpp (cargo feature `whisper`); use Groq or rebuild with it".into();
    }
    if path.is_file() {
        format!("local: ready ({} at {})", m.name, path.display())
    } else {
        format!(
            "local: ready; the {} model (about {} MB) downloads to {} on first use",
            m.name,
            m.bytes / 1_000_000,
            path.display()
        )
    }
}

#[cfg(not(feature = "whisper"))]
pub(super) fn transcribe(
    _: &Path,
    model: Option<&str>,
    _: Option<&str>,
    _: bool,
    _: &mut dyn FnMut(&str),
    _: &Stop,
) -> Result<Transcript> {
    self::model(model.unwrap_or(DEFAULT_MODEL))?;
    bail!(
        "this VeeCut was built without whisper.cpp; set GROQ_API_KEY to use Groq, or rebuild with the `whisper` feature"
    )
}

#[cfg(feature = "whisper")]
pub(super) fn transcribe(
    media: &Path,
    model: Option<&str>,
    language: Option<&str>,
    cpu_only: bool,
    progress: &mut dyn FnMut(&str),
    cancel: &Stop,
) -> Result<Transcript> {
    let m = self::model(model.unwrap_or(DEFAULT_MODEL))?;
    let path = model_path(m);
    drop_old_parts(m, &path);
    if !cached_model_ok(&path, m.bytes, m.sha256)? {
        if path.exists() {
            progress(&format!(
                "{} does not match the pinned {} model (size or SHA-256); downloading it again",
                path.display(),
                m.name
            ));
        }
        let url = format!(
            "https://huggingface.co/ggerganov/whisper.cpp/resolve/{REVISION}/{}",
            m.file
        );
        download(m, &url, &path, progress, cancel)?;
    }
    let job = Job {
        media: media.into(),
        model: path,
        model_name: m.name.into(),
        language: language.map(str::to_string),
        cpu_only,
        align: true,
    };
    let heard = isolated::listen(job, cancel, progress)?;
    Ok(Transcript {
        asset: String::new(),
        provider: format!("local:{}", m.name),
        language: language.map(str::to_string).or(heard.language),
        duration: heard.duration,
        words: heard.words,
    })
}

/// True when `path` has exactly `bytes` bytes and SHA-256 `sha256`. The size is checked on
/// every call; the digest once, then remembered in `<file>.sha256` (digest, size, mtime) so a
/// large model is not re-hashed on every run. Editing or replacing the file invalidates it.
#[cfg(feature = "whisper")]
fn cached_model_ok(path: &Path, bytes: u64, sha256: &str) -> Result<bool> {
    let Ok(meta) = std::fs::metadata(path) else {
        return Ok(false);
    };
    if !meta.is_file() || meta.len() != bytes {
        return Ok(false);
    }
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    let marker = {
        let mut name = path.as_os_str().to_owned();
        name.push(".sha256");
        PathBuf::from(name)
    };
    let want = format!("{sha256} {bytes} {mtime}");
    if std::fs::read_to_string(&marker).is_ok_and(|m| m.trim() == want) {
        return Ok(true);
    }
    let _ = std::fs::remove_file(&marker);
    if sha256_hex(std::fs::File::open(path)?)? != sha256 {
        return Ok(false);
    }
    let _ = std::fs::write(&marker, want); // best effort: only speeds up the next run
    Ok(true)
}

#[cfg(feature = "whisper")]
fn sha256_hex(mut reader: impl std::io::Read) -> Result<String> {
    use sha2::{Digest, Sha256};

    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            return Ok(format!("{:x}", hash.finalize()));
        }
        hash.update(&buf[..n]);
    }
}

/// Where a download of `m` collects. The digest is in the name, so a new pinned revision never
/// goes on from an old one's bytes.
#[cfg(feature = "whisper")]
fn part_path(m: &Model, path: &Path) -> PathBuf {
    path.with_extension(format!("{}.part", &m.sha256[..8]))
}

/// Removes parts of downloads that were given up: 0.2.0 left one of a random name each time it
/// was stopped. `m`'s own part stays to be finished.
#[cfg(feature = "whisper")]
fn drop_old_parts(m: &Model, path: &Path) {
    let own = part_path(m, path);
    let dir = path.parent().unwrap_or(Path::new("."));
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let part = entry.path();
        if part.extension().is_some_and(|e| e == "part")
            && part != own
            && crate::fsutil::untouched(&part)
        {
            let _ = std::fs::remove_file(part);
        }
    }
}

/// Fetches a model into `path`. The bytes collect in a `.part` file beside it, which is checked
/// against the pinned size and SHA-256 before it is renamed into place, so an interrupted or
/// tampered download never looks complete. An interrupted one goes on where it stopped the next
/// time. `cancel` ends it within a moment, whatever the network does.
#[cfg(feature = "whisper")]
fn download(
    m: &Model,
    url: &str,
    path: &Path,
    progress: &mut dyn FnMut(&str),
    cancel: &Stop,
) -> Result<()> {
    use std::io::{Seek, SeekFrom, Write};
    use std::sync::mpsc::{RecvTimeoutError, sync_channel};

    const MOMENT: Duration = Duration::from_millis(100);
    let cancelled = || -> Result<()> {
        ensure!(!cancel.is_stopped(), "the model download was cancelled");
        Ok(())
    };
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    // One VeeCut at a time writes the part. A drive without locks does without.
    let lock = std::fs::File::create(dir.join("download.lock"))?;
    let mut waited = false;
    while let Err(std::fs::TryLockError::WouldBlock) = lock.try_lock() {
        cancelled()?;
        if !waited {
            progress("Waiting for another VeeCut that is downloading a whisper model");
            waited = true;
        }
        std::thread::sleep(MOMENT);
    }
    if waited && cached_model_ok(path, m.bytes, m.sha256)? {
        return Ok(());
    }
    progress(&format!(
        "Downloading the {} whisper model (about {} MB, first use only) to {}",
        m.name,
        m.bytes / 1_000_000,
        dir.display()
    ));
    let part = part_path(m, path);
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&part)
        .with_context(|| format!("creating {}", part.display()))?;
    let mut done = file.metadata()?.len();
    let mut tenth = 0;
    let (send, chunks) = sync_channel(16);
    if done < m.bytes {
        // Reads block, so they have a thread of their own: Cancel does not wait for them.
        let (url, from) = (url.to_string(), done);
        std::thread::spawn(move || {
            let sent = fetch(&url, from, &mut |chunk| send.send(Ok(chunk)).is_ok());
            if let Err(e) = sent {
                let _ = send.send(Err(e));
            }
        });
    }
    while done < m.bytes {
        cancelled()?;
        let percent = done * 100 / m.bytes;
        let stopped = || {
            format!(
                "the {} model download stopped at {percent}%; check your internet connection and run again to go on from there",
                m.name
            )
        };
        let (at, bytes): (u64, Vec<u8>) = match chunks.recv_timeout(MOMENT) {
            Ok(chunk) => chunk.with_context(stopped)?,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => bail!(stopped()),
        };
        file.seek(SeekFrom::Start(at))?;
        file.write_all(&bytes)?;
        done = at + bytes.len() as u64;
        if done * 10 / m.bytes > tenth {
            tenth = done * 10 / m.bytes;
            progress(&format!("Model download {}%", tenth * 10));
        }
    }
    file.sync_all()?;
    drop(file);
    if done != m.bytes || sha256_hex(std::fs::File::open(&part)?)? != m.sha256 {
        let _ = std::fs::remove_file(&part);
        bail!(
            "the {} model download failed size/SHA-256 verification ({done} of {} bytes); run again to retry",
            m.name,
            m.bytes
        );
    }
    std::fs::rename(&part, path).with_context(|| format!("saving {}", path.display()))
}

/// Reads `url` from byte `from` on and hands over each chunk with its place in the file, until
/// `take` returns false. A server that cannot start there sends the file from its beginning.
#[cfg(feature = "whisper")]
fn fetch(url: &str, from: u64, take: &mut dyn FnMut((u64, Vec<u8>)) -> bool) -> Result<()> {
    use std::io::Read;

    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_resolve(Some(SILENCE))
        .timeout_connect(Some(SILENCE))
        .timeout_per_read(Some(SILENCE))
        .build()
        .into();
    let mut request = agent.get(url);
    if from > 0 {
        request = request.header("Range", format!("bytes={from}-"));
    }
    let reply = request.call()?;
    let mut at = if reply.status() == 206 { from } else { 0 };
    let mut body = reply.into_body().into_reader();
    loop {
        let mut bytes = vec![0; 1 << 16];
        let n = body.read(&mut bytes)?;
        bytes.truncate(n);
        if n == 0 || !take((at, bytes)) {
            return Ok(());
        }
        at += n as u64;
    }
}

/// Runs the speech model over one recording, in this process.
#[cfg(feature = "whisper")]
pub(super) fn hear(job: &Job, progress: &mut dyn FnMut(&str)) -> Result<Heard> {
    let pcm = crate::media::pcm_mono(&job.media, whisper::SAMPLE_RATE, None)?;
    let (words, language) = whisper::run(job, &pcm, progress)?;
    Ok(Heard {
        words,
        language,
        duration: pcm.len() as f64 / f64::from(whisper::SAMPLE_RATE),
    })
}

#[cfg(feature = "whisper")]
mod whisper {
    use std::sync::mpsc;
    use std::time::Duration;

    use anyhow::{Result, anyhow};
    use whisper_rs::{
        DtwMode, DtwModelPreset, DtwParameters, FullParams, SamplingStrategy, WhisperContext,
        WhisperContextParameters, WhisperState, get_lang_id, get_lang_str,
    };

    use super::Job;
    use crate::analyze;
    use crate::transcript::TranscriptWord;

    pub(super) const SAMPLE_RATE: u32 = 16_000;
    /// How far into a word its DTW time usually lies.
    const LAG: f64 = 0.1;

    /// A word as whisper.cpp hands it over: UTF-8 bytes and the DTW time of its first token.
    struct Piece {
        bytes: Vec<u8>,
        at: f64,
        probability: f32,
        tokens: u32,
    }

    /// Runs whisper.cpp over 16 kHz mono audio. Returns words and the detected language.
    pub(super) fn run(
        job: &Job,
        pcm: &[f32],
        progress: &mut dyn FnMut(&str),
    ) -> Result<(Vec<TranscriptWord>, Option<String>)> {
        if pcm.is_empty() {
            return Ok((Vec::new(), None));
        }
        let (model, name) = (&job.model, job.model_name.as_str());
        whisper_rs::install_logging_hooks();
        progress(&format!("Loading the {name} whisper model"));
        let preset = match name {
            "base" => DtwModelPreset::Base,
            "small" => DtwModelPreset::Small,
            "medium" => DtwModelPreset::Medium,
            _ => DtwModelPreset::LargeV3Turbo,
        };
        let mut params = WhisperContextParameters::default();
        params.use_gpu(!job.cpu_only);
        if job.align {
            params.dtw_parameters(DtwParameters {
                mode: DtwMode::ModelPreset {
                    model_preset: preset,
                },
                ..Default::default()
            });
        }
        let ctx = WhisperContext::new_with_params(model, params).map_err(|e| {
            anyhow!(
                "could not load {} ({e}); delete it to download it again",
                model.display()
            )
        })?;
        let mut state = ctx
            .create_state()
            .map_err(|e| anyhow!("whisper.cpp could not start: {e}"))?;

        let threads = std::thread::available_parallelism().map_or(4, |n| n.get().min(8));
        let language = match &job.language {
            Some(language) => language.clone(),
            None => {
                progress("Finding the spoken language");
                spoken_language(&mut state, pcm, threads)?.into()
            }
        };

        let mut full = FullParams::new(SamplingStrategy::BeamSearch {
            beam_size: 5,
            patience: -1.0,
        });
        full.set_language(Some(&language));
        // Each half minute is heard on its own. Given its earlier text, the model can get stuck
        // repeating one phrase until the end of the recording.
        full.set_n_max_text_ctx(0);
        full.set_token_timestamps(true);
        full.set_print_progress(false);
        full.set_print_realtime(false);
        full.set_print_special(false);
        full.set_print_timestamps(false);
        full.set_suppress_nst(true);
        full.set_n_threads(threads as i32);
        let (tx, rx) = mpsc::channel::<i32>();
        full.set_progress_callback_safe(move |p: i32| {
            let _ = tx.send(p);
        });
        progress(&format!(
            "Transcribing {:.0} s of audio with whisper.cpp ({name})",
            pcm.len() as f64 / SAMPLE_RATE as f64
        ));
        let result = std::thread::scope(|s| {
            let job = s.spawn(|| state.full(full, pcm));
            let mut last = -1;
            while !job.is_finished() {
                if let Ok(p) = rx.recv_timeout(Duration::from_millis(200))
                    && p >= last + 10
                {
                    last = p;
                    progress(&format!("Transcribing: {p}%"));
                }
            }
            job.join().map_err(|_| anyhow!("whisper.cpp crashed"))
        })?;
        result.map_err(|e| anyhow!("whisper.cpp failed: {e}"))?;

        let eot = ctx.token_eot();
        let mut pieces: Vec<Piece> = Vec::new();
        for segment in state.as_iter() {
            let mut first = true;
            for k in 0..segment.n_tokens() {
                let Some(token) = segment.get_token(k) else {
                    continue;
                };
                if token.token_id() >= eot {
                    continue; // timestamps and other special tokens
                }
                let Ok(bytes) = token.to_bytes() else {
                    continue;
                };
                let data = token.token_data();
                let at = if data.t_dtw >= 0 {
                    data.t_dtw as f64 / 100.0
                } else {
                    data.t0 as f64 / 100.0 + LAG
                };
                match pieces.last_mut() {
                    Some(p) if !first && !bytes.starts_with(b" ") => {
                        p.bytes.extend_from_slice(bytes);
                        p.probability += token.token_probability();
                        p.tokens += 1;
                    }
                    _ => pieces.push(Piece {
                        bytes: bytes.to_vec(),
                        at,
                        probability: token.token_probability(),
                        tokens: 1,
                    }),
                }
                first = false;
            }
        }
        Ok((settle(pieces, pcm), Some(language)))
    }

    /// The language to listen for. Left to itself whisper.cpp goes by the first half minute alone;
    /// this asks in up to five places along the recording.
    fn spoken_language(
        state: &mut WhisperState,
        pcm: &[f32],
        threads: usize,
    ) -> Result<&'static str> {
        const WINDOW: usize = 30 * SAMPLE_RATE as usize;
        let places = pcm.len().div_ceil(WINDOW).clamp(1, 5);
        let last = pcm.len().saturating_sub(WINDOW);
        let mut sums = Vec::new();
        for place in 0..places {
            let from = last * place / (places - 1).max(1);
            let part = &pcm[from..(from + WINDOW).min(pcm.len())];
            let (_, likely) = state
                .pcm_to_mel(part, threads)
                .and_then(|()| state.lang_detect(0, threads))
                .map_err(|e| anyhow!("whisper.cpp could not tell the language: {e}"))?;
            sums.resize(likely.len(), 0.0);
            for (sum, p) in sums.iter_mut().zip(likely) {
                *sum += p / places as f32;
            }
        }
        Ok(most_likely(&sums))
    }

    /// The language with the highest mean probability; `mean` is indexed by whisper.cpp's ids.
    ///
    /// Taglish usually counts as English, and then the model translates its Tagalog. Told Tagalog
    /// it writes both languages as spoken. So a trace of Tagalog decides: it was 0.05 or more on
    /// Taglish videos and 0.00 on an American interview, which came out 97% the same either way.
    fn most_likely(mean: &[f32]) -> &'static str {
        const TRACE: f32 = 0.03;
        let of = |code| {
            let id = get_lang_id(code).and_then(|id| usize::try_from(id).ok());
            id.and_then(|id| mean.get(id)).copied().unwrap_or(0.0)
        };
        let top = (0..mean.len())
            .max_by(|&a, &b| mean[a].total_cmp(&mean[b]))
            .and_then(|id| get_lang_str(id as i32))
            .unwrap_or("en");
        if top == "en" && of("tl") >= TRACE {
            "tl"
        } else {
            top
        }
    }

    /// Gives each word times that match the audio. whisper.cpp's DTW time marks a point inside a
    /// token, usually 0.1-0.2 s after it starts, so it says which stretch of sound a word belongs
    /// to but not where the word begins. The audio does: the first word of a stretch starts
    /// where the sound starts, the last ends where it stops, and words in between split at their
    /// DTW times moved back by the usual lag, while every word keeps room for its letters (the
    /// last word's DTW time often lands near its end). A DTW time in a pause belongs to the sound
    /// just before it (DTW runs late); a word far from any sound is a hallucination and goes.
    /// Words with too little sound for their letters go on in the next bit of sound when nobody
    /// speaks there, and else take time from the pause around them: part of them was said too
    /// softly to stand out from the room.
    fn settle(pieces: Vec<Piece>, pcm: &[f32]) -> Vec<TranscriptWord> {
        const REACH: f64 = 0.5;
        // A closed consonant is silent for up to this long inside a word.
        const HUSH: f64 = 0.15;
        let audio_end = pcm.len() as f64 / SAMPLE_RATE as f64;
        let pauses = analyze::silences(
            pcm,
            SAMPLE_RATE,
            analyze::quiet_threshold(pcm, SAMPLE_RATE),
            0.1,
        );
        let mut sound = Vec::new();
        let mut at = 0.0;
        for &(a, b) in &pauses {
            if a > at {
                sound.push((at, a));
            }
            at = b;
        }
        if at < audio_end {
            sound.push((at, audio_end));
        }

        let mut groups: Vec<(usize, Vec<Piece>)> = Vec::new();
        for p in pieces {
            if String::from_utf8_lossy(&p.bytes).trim().is_empty() {
                continue;
            }
            // Distance to each stretch of sound; time after a stretch counts half, since DTW runs late.
            let distance = |&(a, b): &(f64, f64)| {
                if p.at < a {
                    a - p.at
                } else {
                    (p.at - b).max(0.0) * 0.5
                }
            };
            let nearest = sound
                .iter()
                .enumerate()
                .min_by(|x, y| distance(x.1).total_cmp(&distance(y.1)));
            let Some((k, s)) = nearest else { continue };
            if distance(s) > REACH {
                continue;
            }
            let k = groups.last().map_or(k, |g| k.max(g.0));
            match groups.last_mut() {
                Some(g) if g.0 == k => g.1.push(p),
                _ => groups.push((k, vec![p])),
            }
        }

        let claimed: Vec<usize> = groups.iter().map(|g| g.0).collect();
        let mut words: Vec<TranscriptWord> = Vec::new();
        for (n, (k, group)) in groups.into_iter().enumerate() {
            let need: Vec<f64> = group
                .iter()
                .map(|p| analyze::speaking_time(&String::from_utf8_lossy(&p.bytes)))
                .collect();
            let total: f64 = need.iter().sum();
            let (mut a, mut b) = sound[k];
            let mut next = k + 1;
            let theirs = claimed.get(n + 1).copied().unwrap_or(sound.len());
            while b - a < total && next < theirs && sound[next].0 - b <= HUSH {
                b = sound[next].1;
                next += 1;
            }
            if b - a < total / 2.0 {
                let before = words.last().map_or(0.0, |w| w.end);
                let after = sound.get(next).map_or(audio_end, |s| s.0);
                b = (b + (total - (b - a)) / 2.0).min(after);
                a = (b - total).clamp(before.min(a), a);
                b = (a + total).clamp(b, after.max(b));
            }
            let scale = ((b - a) / total).min(1.0);
            let mut starts = vec![a];
            for (j, p) in group.iter().enumerate().skip(1) {
                let lo = starts[j - 1] + need[j - 1] * scale;
                let hi = b - need[j..].iter().sum::<f64>() * scale;
                starts.push((p.at - LAG).clamp(lo, hi.max(lo)));
            }
            for (j, p) in group.iter().enumerate() {
                words.push(TranscriptWord {
                    text: String::from_utf8_lossy(&p.bytes).trim().to_string(),
                    start: starts[j],
                    end: starts.get(j + 1).copied().unwrap_or(b),
                    confidence: Some(p.probability / p.tokens as f32),
                });
            }
        }
        words
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_trace_of_tagalog_in_english_means_taglish() {
            let mean = |likely: &[(&str, f32)]| {
                let mut mean = vec![0.0; 100];
                for &(code, p) in likely {
                    mean[get_lang_id(code).unwrap() as usize] = p;
                }
                most_likely(&mean)
            };
            assert_eq!(mean(&[("en", 0.93), ("tl", 0.05)]), "tl");
            assert_eq!(mean(&[("en", 0.99), ("tl", 0.004)]), "en");
            assert_eq!(mean(&[("tl", 0.6), ("en", 0.4)]), "tl");
            // Only English hides Tagalog.
            assert_eq!(mean(&[("es", 0.8), ("tl", 0.1)]), "es");
            assert_eq!(most_likely(&[]), "en");
        }

        fn piece(text: &str, at: f64) -> Piece {
            Piece {
                bytes: format!(" {text}").into_bytes(),
                at,
                probability: 0.9,
                tokens: 1,
            }
        }

        /// Whether `words` run from `a` to `b`.
        fn spans(words: &[TranscriptWord], a: f64, b: f64) -> bool {
            (words[0].start - a).abs() < 1e-6 && (words[words.len() - 1].end - b).abs() < 1e-6
        }

        /// `sounds` are (start, end, level) over the noise of a quiet room.
        fn sound(seconds: f64, sounds: &[(f64, f64, f32)]) -> Vec<f32> {
            let rate = f64::from(SAMPLE_RATE);
            let mut pcm: Vec<f32> = (0..(seconds * rate) as usize)
                .map(|i| if i % 2 == 0 { 0.0007 } else { -0.0007 })
                .collect();
            for &(a, b, level) in sounds {
                pcm[(a * rate) as usize..(b * rate) as usize].fill(level);
            }
            pcm
        }

        #[test]
        fn a_quiet_recording_keeps_every_word_at_its_length() {
            // Loud vowels at -40 dBFS between consonants at -48: a tutorial recorded far from the
            // microphone. 66 of its 118 words were cut for having no length.
            let pcm = sound(
                6.0,
                &[
                    (1.0, 2.6, 0.004),
                    (1.1, 1.2, 0.011),
                    (1.5, 1.6, 0.011),
                    (2.1, 2.2, 0.011),
                    (4.0, 4.9, 0.004),
                    (4.3, 4.4, 0.011),
                ],
            );
            let said = [
                ("create", 1.15),
                ("an", 1.65),
                ("account", 1.95),
                ("first.", 2.4),
                ("Then", 4.15),
                ("click.", 4.6),
            ];
            let words = settle(said.map(|(text, at)| piece(text, at)).into(), &pcm);
            assert_eq!(words.len(), said.len());
            assert!(
                words.iter().all(|w| w.end - w.start >= 0.1 - 1e-9),
                "{words:?}"
            );
            assert!(spans(&words[..4], 1.0, 2.6) && spans(&words[4..], 4.0, 4.9));
        }

        #[test]
        fn a_word_with_too_little_sound_takes_time_from_the_pause_around_it() {
            // "active": the t is silent for a tenth of a second, and no word is in what follows.
            let pcm = sound(5.0, &[(1.0, 1.12, 0.1), (1.24, 1.4, 0.1), (3.0, 3.4, 0.1)]);
            let words = settle(vec![piece("active", 1.1), piece("contributor", 3.2)], &pcm);
            assert!(spans(&words[..1], 1.0, 1.4) && spans(&words[1..], 3.0, 3.4));

            // Six words in one loud click of a sentence said under the noise.
            let pcm = sound(5.0, &[(1.0, 1.4, 0.1), (2.5, 2.54, 0.1), (4.0, 4.4, 0.1)]);
            let mut said = vec![piece("Hello", 1.2)];
            for word in ["create", "an", "account", "on", "this", "site."] {
                said.push(piece(word, 2.52));
            }
            said.push(piece("Next", 4.2));
            let words = settle(said, &pcm);
            assert!(
                words.iter().all(|w| w.end - w.start >= 0.1 - 1e-9),
                "{words:?}"
            );
            for pair in words.windows(2) {
                assert!(pair[0].end <= pair[1].start + 1e-9, "{words:?}");
            }
            assert!(spans(&words[..1], 1.0, 1.4) && spans(&words[7..], 4.0, 4.4));
        }

        #[test]
        fn words_snap_to_the_sound_they_belong_to() {
            let mut pcm = vec![0f32; SAMPLE_RATE as usize * 4];
            for (a, b) in [(0.0, 0.5), (1.0, 1.6)] {
                for s in &mut pcm[(a * 16_000.0) as usize..(b * 16_000.0) as usize] {
                    *s = 0.3;
                }
            }
            let pieces = vec![
                piece("Hello", 0.2),
                piece("there.", 0.55),
                piece("big", 1.15),
                piece("world.", 1.45),
                piece("Thanks.", 3.0),
            ];
            let transcript = crate::transcript::Transcript {
                asset: "asset-1".into(),
                provider: "local:large-v3-turbo".into(),
                language: Some("en".into()),
                duration: pcm.len() as f64 / SAMPLE_RATE as f64,
                words: settle(pieces, &pcm),
            };
            assert_eq!(transcript.text(), "Hello there. big world.");
            // The pause is below SENTENCE_GAP, so these boundaries must come from punctuation.
            let sentences = transcript.sentences();
            assert_eq!(sentences.len(), 2);
            assert_eq!(sentences[0].text, "Hello there.");
            assert_eq!(sentences[1].text, "big world.");
            assert!(transcript.words.iter().all(|w| w.confidence == Some(0.9)));
            let got: Vec<(String, f64, f64)> = transcript
                .words
                .into_iter()
                .map(|w| (w.text, w.start, w.end))
                .collect();
            let want = [
                ("Hello", 0.0, 0.25),
                ("there.", 0.25, 0.5),
                ("big", 1.0, 1.35),
                ("world.", 1.35, 1.6),
            ];
            assert_eq!(got.len(), want.len(), "{got:?}");
            for (g, w) in got.iter().zip(want) {
                assert!(
                    g.0 == w.0 && (g.1 - w.1).abs() < 1e-6 && (g.2 - w.2).abs() < 1e-6,
                    "{got:?}"
                );
            }
        }
    }
}

#[cfg(all(test, feature = "whisper"))]
mod verify_tests {
    use super::*;

    const HELLO_SHA: &str = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";

    #[test]
    fn cached_model_must_match_the_pinned_size_and_digest() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ggml-test.bin");
        std::fs::write(&path, b"hello").unwrap();
        assert!(cached_model_ok(&path, 5, HELLO_SHA).unwrap());
        assert!(dir.path().join("ggml-test.bin.sha256").is_file());
        // Same size, wrong digest (also after the marker exists), and wrong size.
        let wrong = "0".repeat(64);
        assert!(!cached_model_ok(&path, 5, &wrong).unwrap());
        assert!(!cached_model_ok(&path, 6, HELLO_SHA).unwrap());
        // Tampering with same-size content invalidates the remembered digest.
        std::fs::write(&path, b"jello").unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(later)
            .unwrap();
        assert!(!cached_model_ok(&path, 5, HELLO_SHA).unwrap());
        assert!(!cached_model_ok(&dir.path().join("missing.bin"), 5, HELLO_SHA).unwrap());
    }

    const HELLO: Model = Model {
        name: "test",
        file: "ggml-test.bin",
        bytes: 5,
        sha256: HELLO_SHA,
    };

    /// Answers one request with each of `answers` in turn, and says nothing to one with an empty
    /// answer. Returns its address and the requests it gets.
    fn server(answers: Vec<&'static str>) -> (String, std::sync::mpsc::Receiver<String>) {
        use std::io::{Read, Write};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/model", listener.local_addr().unwrap());
        let (tell, requests) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut silent = Vec::new();
            for answer in answers {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = [0; 2048];
                let n = stream.read(&mut request).unwrap();
                let _ = tell.send(String::from_utf8_lossy(&request[..n]).to_lowercase());
                stream.write_all(answer.as_bytes()).unwrap();
                if answer.is_empty() {
                    silent.push(stream);
                }
            }
            // Its connection stays open until nobody asks any more.
            let _ = listener.accept();
        });
        (url, requests)
    }

    #[test]
    fn an_interrupted_model_download_goes_on_where_it_stopped() {
        const CUT_OFF: &str = "HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhe";
        const REST: &str = "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 2-4/5\r\nContent-Length: 3\r\n\r\nllo";
        const WHOLE: &str = "HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello";
        const WRONG: &str = "HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\njello";
        let go = Stop::default();
        // The last server cannot start in the middle and sends everything again.
        for rest in [REST, WHOLE] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join(HELLO.file);
            let (url, requests) = server(vec![CUT_OFF, rest]);
            let mut lines = Vec::new();
            let mut get = || download(&HELLO, &url, &path, &mut |l| lines.push(l.to_string()), &go);
            let error = get().unwrap_err().to_string();
            assert!(
                error.contains("stopped at 40%") && !path.exists(),
                "{error}"
            );
            get().unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), b"hello");
            assert!(!requests.recv().unwrap().contains("range:"));
            assert!(requests.recv().unwrap().contains("range: bytes=2-"));
            assert!(!part_path(&HELLO, &path).exists());
            assert_eq!(lines.last().unwrap(), "Model download 100%");
        }
        // A file that is not the pinned one is thrown away, so the next try starts over.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(HELLO.file);
        let (url, _requests) = server(vec![WRONG]);
        let error = download(&HELLO, &url, &path, &mut |_| {}, &go).unwrap_err();
        assert!(error.to_string().contains("SHA-256"), "{error}");
        assert!(!path.exists() && !part_path(&HELLO, &path).exists());
    }

    #[test]
    fn a_silent_server_fails_the_model_download_and_cancel_does_not_wait_for_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(HELLO.file);
        let (url, requests) = server(vec!["", ""]);
        let mut get = |cancel: &Stop| download(&HELLO, &url, &path, &mut |_| {}, cancel);
        let error = format!("{:#}", get(&Stop::default()).unwrap_err());
        assert!(
            error.contains("stopped at 0%") && error.contains("timeout"),
            "{error}"
        );
        requests.recv().unwrap();
        let cancel = Stop::default();
        let button = cancel.clone();
        let click = std::thread::spawn(move || {
            requests.recv().unwrap();
            button.stop();
            std::time::Instant::now()
        });
        let error = get(&cancel).unwrap_err().to_string();
        let waited = click.join().unwrap().elapsed();
        assert!(error.contains("cancelled"), "{error}");
        assert!(waited < SILENCE / 2, "Cancel took {waited:?}");
    }

    #[test]
    fn parts_nobody_goes_on_with_are_removed_after_a_day() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(HELLO.file);
        let day = Duration::from_secs(24 * 3600);
        let part = |name: &str, age: u32| {
            let part = dir.path().join(name);
            let file = std::fs::File::create(&part).unwrap();
            let at = std::time::SystemTime::now() - day * age;
            file.set_modified(at).unwrap();
            part
        };
        let (old, young) = (part("whisper-Ab12.part", 9), part("whisper-Cd34.part", 0));
        let own = part("ggml-test.2cf24dba.part", 9);
        let model = part("ggml-base.bin", 9);
        drop_old_parts(&HELLO, &path);
        assert!(!old.exists());
        assert!(young.exists() && own.exists() && model.exists());
    }

    #[test]
    fn pinned_digests_are_well_formed() {
        for m in &MODELS {
            assert_eq!(m.sha256.len(), 64, "{}", m.name);
            assert!(
                m.sha256
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            );
        }
    }
}
