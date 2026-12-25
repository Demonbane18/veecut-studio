//! The network that finds people in a picture, MODNet, run in pure Rust.
//!
//! MODNet weights are Apache-2.0, including models explicitly covered by the upstream README:
//! https://github.com/ZHKKKe/MODNet#license
//! ONNX export card: https://huggingface.co/Xenova/modnet (Apache-2.0).
//! Weights stay outside the application and are downloaded only on first use.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, ensure};
use tract_onnx::prelude::*;

use super::Size;
use crate::download::{self, Pinned};
use crate::generate::Stop;

const MODEL: Pinned = Pinned {
    label: "cut-out model",
    file: "modnet-fp32-07c308cf.onnx",
    bytes: 25_888_640,
    sha256: "07c308cf0fc7e6e8b2065a12ed7fc07e1de8febb7dc7839d7b7f15dd66584df9",
};
const URL: &str = "https://huggingface.co/Xenova/modnet/resolve/fa2fa546052fba4c08921230a26cc69a333fca12/onnx/model.onnx";

/// Short side of the pictures it looks at. The 512 pixels it was trained on take almost twice as
/// long, and see more people in the furniture. Under 384, people who stand far away get lost.
const SHORT: f64 = 384.0;

fn path() -> PathBuf {
    crate::config::home().join("models").join(MODEL.file)
}

pub(super) fn ready() -> bool {
    download::verified(&path(), MODEL.bytes, MODEL.sha256).unwrap_or(false)
}

pub(super) fn download_size() -> Option<u64> {
    (!ready()).then_some(MODEL.bytes)
}

pub(super) fn status() -> String {
    let bytes = MODEL.bytes;
    match std::fs::metadata(path()) {
        Ok(m) if m.len() == bytes => format!("MODNet: downloaded ({bytes} bytes, Apache-2.0)"),
        Ok(m) => format!(
            "MODNet: incomplete ({} of {bytes} bytes); run cutout to download",
            m.len()
        ),
        Err(_) => format!("MODNet: not downloaded ({bytes} bytes, downloaded on first cutout)"),
    }
}

pub(super) fn fetch(progress: &mut dyn FnMut(&str), stop: &Stop) -> Result<()> {
    download::ensure_file(&MODEL, URL, &path(), progress, stop)
}

/// Finds the person in small pictures. The app has one, [`Modnet`]; tests use a simple rule.
pub(super) trait Finder: Sync {
    /// Gets what it needs, once.
    fn prepare(&self, stop: &Stop) -> Result<()>;
    /// The size it wants to see the pictures of a video of size `video` in.
    fn size(&self, video: Size) -> Result<Size>;
    /// What one worker uses, picture after picture of `size`.
    fn looker(&self, size: Size) -> Result<Looker>;
}

/// Takes the red, green and blue of a picture and returns how much of each pixel is the person's.
pub(super) type Looker = Box<dyn FnMut(&[u8]) -> Result<Vec<u8>>>;

/// The network, planned once for each size and shared by the workers.
#[derive(Default)]
pub(super) struct Modnet(Mutex<HashMap<Size, Arc<TypedRunnableModel>>>);

impl Modnet {
    fn plan(&self, (w, h): Size) -> Result<Arc<TypedRunnableModel>> {
        // The first worker plans while the others wait for it here.
        let mut plans = self.0.lock().expect("no worker panics here");
        if let Some(plan) = plans.get(&(w, h)) {
            return Ok(plan.clone());
        }
        let plan = tract_onnx::onnx()
            .model_for_path(path())?
            .with_input_fact(0, f32::fact([1, 3, h, w]).into())?
            .into_optimized()?
            .into_runnable()?;
        plans.insert((w, h), plan.clone());
        Ok(plan)
    }
}

impl Finder for Modnet {
    fn prepare(&self, stop: &Stop) -> Result<()> {
        fetch(&mut |_| {}, stop)
    }

    fn size(&self, (w, h): Size) -> Result<Size> {
        // In the video's shape, and in the multiples of 32 MODNet expects.
        let scale = SHORT / w.min(h) as f64;
        let side = |v: usize| ((v as f64 * scale / 32.0).round() as usize).max(1) * 32;
        let size = (side(w), side(h));
        ensure!(
            size.0.max(size.1) <= 2048,
            "This video is too long and thin to find a person in."
        );
        Ok(size)
    }

    fn looker(&self, (w, h): Size) -> Result<Looker> {
        let mut state = self.plan((w, h))?.spawn()?;
        let pixels = w * h;
        Ok(Box::new(move |rgb| {
            let mut input = Tensor::zero::<f32>(&[1, 3, h, w])?;
            let mut view = input.to_plain_array_view_mut::<f32>()?;
            let values = view
                .as_slice_mut()
                .context("the network's input is not in one piece")?;
            for (i, pixel) in rgb.as_chunks::<3>().0.iter().enumerate() {
                for c in 0..3 {
                    values[c * pixels + i] = f32::from(pixel[c]) / 127.5 - 1.0;
                }
            }
            let output = state.run(tvec!(input.into_tvalue()))?;
            let view = output[0].to_plain_array_view::<f32>()?;
            let values = view
                .as_slice()
                .context("the network's mask is not in one piece")?;
            ensure!(
                values.len() == pixels && values.iter().all(|v| v.is_finite()),
                "the network returned an invalid mask"
            );
            let byte = |v: &f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            Ok(values.iter().map(byte).collect())
        }))
    }
}
