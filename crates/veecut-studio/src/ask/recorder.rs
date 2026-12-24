//! The microphone for the prompt box, written into a WAV.
//!
//! ponytail: a stand-in with the names of `veecut_engine::sound::record::Recording`, which is
//! made at the same time as this box: no choice of microphone, no check for silence. When both
//! are here, delete this file and point `voice.rs` at that one.
use std::sync::{
    Arc,
    atomic::{AtomicU32, AtomicU64, Ordering::Relaxed},
    mpsc,
};

use rodio::cpal::{
    self, FromSample, SampleFormat, SizedSample,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};

use super::super::*;

pub(super) struct Take {
    pub path: PathBuf,
}

#[derive(Default)]
struct Heard {
    /// The bits of the loudest sample since somebody looked.
    level: AtomicU32,
    samples: AtomicU64,
}

/// A microphone that is open. Dropped without [`Recording::stop`], it leaves no file.
pub(super) struct Recording {
    /// The microphone, until it is stopped.
    stream: Option<cpal::Stream>,
    blocks: mpsc::Receiver<Vec<f32>>,
    heard: Arc<Heard>,
    rate: u32,
    path: PathBuf,
}

impl Recording {
    /// Opens a microphone. It takes a moment, so do it on a thread.
    pub fn start(wav: &Path, _microphone: Option<&str>) -> Result<Self> {
        let none = "There is no microphone. Plug one in and try again.";
        let device = cpal::default_host().default_input_device().context(none)?;
        let config = device.default_input_config().context(none)?;
        let (tx, blocks) = mpsc::channel();
        let heard = Arc::<Heard>::default();
        let ear = (Arc::clone(&heard), tx);
        let stream = match config.sample_format() {
            SampleFormat::F32 => listen::<f32>(&device, &config, ear),
            SampleFormat::I16 => listen::<i16>(&device, &config, ear),
            SampleFormat::I32 => listen::<i32>(&device, &config, ear),
            other => {
                anyhow::bail!("The microphone sends {other} samples, which VeeCut cannot read.")
            }
        }
        .context("The microphone did not open. Allow it for VeeCut in the system's settings.")?;
        stream.play().context("The microphone did not start.")?;
        Ok(Self {
            stream: Some(stream),
            blocks,
            heard,
            rate: config.sample_rate(),
            path: wav.into(),
        })
    }

    /// The loudest it was since the last call, from 0 to 1.
    pub fn level(&self) -> f32 {
        f32::from_bits(self.heard.level.swap(0, Relaxed))
    }

    pub fn seconds(&self) -> f64 {
        self.heard.samples.load(Relaxed) as f64 / f64::from(self.rate)
    }

    /// The real one says when it was unplugged or hears nothing at all.
    pub fn problem(&self) -> Option<String> {
        None
    }

    pub fn stop(mut self) -> Result<Take> {
        drop(self.stream.take());
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: self.rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut wav = hound::WavWriter::create(&self.path, spec)?;
        for sample in self.blocks.try_iter().flatten() {
            wav.write_sample((sample.clamp(-1.0, 1.0) * 32767.0) as i16)?;
        }
        wav.finalize()?;
        Ok(Take { path: self.path })
    }
}

fn listen<T>(
    device: &cpal::Device,
    config: &cpal::SupportedStreamConfig,
    (heard, tx): (Arc<Heard>, mpsc::Sender<Vec<f32>>),
) -> Result<cpal::Stream, cpal::Error>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = usize::from(config.channels()).max(1);
    device.build_input_stream(
        config.config(),
        move |samples: &[T], _: &cpal::InputCallbackInfo| {
            let mono = samples.chunks(channels).map(|frame| {
                let sum: f32 = frame.iter().map(|s| f32::from_sample_(*s)).sum();
                sum / channels as f32
            });
            let mono: Vec<f32> = mono.collect();
            let peak = mono.iter().fold(0f32, |peak, s| peak.max(s.abs())).min(1.0);
            heard.level.fetch_max(peak.to_bits(), Relaxed);
            heard.samples.fetch_add(mono.len() as u64, Relaxed);
            let _ = tx.send(mono);
        },
        |_| {},
        None,
    )
}
