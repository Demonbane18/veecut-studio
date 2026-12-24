//! How loud each recording is over time, kept in the project's `.cache/`, so a suggestion can count
//! the real pauses without decoding anything.

use std::path::{Path, PathBuf};

use anyhow::Result;
use sha2::{Digest, Sha256};

use super::Scene;
use crate::generate::Stop;
use crate::media;
use crate::project::{Asset, Project, VideoKind};
use crate::recipes::speakers;

/// Loudness values per second. `plan_cuts` measures 20 ms windows, so one value per window is all
/// it would work out from the sound itself.
pub(super) const RATE: u32 = 50;
const PCM_RATE: u32 = 16_000;
/// Half-decibel steps from here up fit a byte.
const FLOOR_DB: f32 = -120.0;

/// Measures every recording heard in the edit that has no saved loudness yet, and finds the beats
/// of the music in a video that is cut to it: a second or two for each hour of sound, so not on a
/// window's own thread. Afterwards [`super::suggest`] can say real numbers.
pub fn measure(scene: &Scene, stop: &Stop) -> Result<()> {
    for asset in speakers(scene.project) {
        if stop.is_stopped() {
            break;
        }
        of(scene.dir(), scene.project, asset)?;
    }
    if matches!(
        scene.project.kind,
        VideoKind::Vlog | VideoKind::Promo | VideoKind::MusicVideo
    ) && !stop.is_stopped()
        && let Some((_, song)) = super::sound::song(scene)
    {
        crate::derive::beats(scene.ws, &song)?;
    }
    Ok(())
}

/// The loudness of `asset` as a signal at [`RATE`], measured and saved when it is not there yet.
pub(super) fn of(dir: &Path, project: &Project, asset: &Asset) -> Result<Vec<f32>> {
    if let Some(saved) = saved(dir, project, asset) {
        return Ok(saved);
    }
    let pcm = media::pcm_mono(&project.asset_path(dir, asset), PCM_RATE, None)?;
    let levels: Vec<u8> = pcm
        .chunks((PCM_RATE / RATE) as usize)
        .map(|window| {
            let power = window.iter().map(|s| s * s).sum::<f32>() / window.len() as f32;
            let db = 10.0 * (power + 1e-12).log10();
            ((db - FLOOR_DB) * 2.0).round().clamp(0.0, 255.0) as u8
        })
        .collect();
    if let Some(file) = file(dir, project, asset) {
        // Only a cache: a folder that cannot be written costs time, not the edit.
        let _ = std::fs::create_dir_all(dir.join(".cache"));
        let _ = crate::fsutil::write_atomic(&file, &levels);
    }
    Ok(signal(&levels))
}

/// [`of`] without any decoding: None until it was measured.
pub(super) fn saved(dir: &Path, project: &Project, asset: &Asset) -> Option<Vec<f32>> {
    let levels = std::fs::read(file(dir, project, asset)?).ok()?;
    (!levels.is_empty()).then(|| signal(&levels))
}

fn signal(levels: &[u8]) -> Vec<f32> {
    levels
        .iter()
        .map(|&level| match level {
            0 => 0.0,
            level => 10f32.powf((FLOOR_DB + f32::from(level) / 2.0) / 20.0),
        })
        .collect()
}

/// Named after the file's place, size and date, so a replaced recording is measured again.
fn file(dir: &Path, project: &Project, asset: &Asset) -> Option<PathBuf> {
    let path = project.asset_path(dir, asset);
    let meta = std::fs::metadata(&path).ok()?;
    let mut hash = Sha256::new();
    hash.update(path.to_string_lossy().as_bytes());
    hash.update(meta.len().to_le_bytes());
    if let Ok(date) = meta
        .modified()
        .map(|t| t.duration_since(std::time::UNIX_EPOCH).unwrap_or_default())
    {
        hash.update(date.as_nanos().to_le_bytes());
    }
    let key = format!("{:x}", hash.finalize());
    Some(
        dir.join(".cache")
            .join(format!("loudness-{}.bin", &key[..16])),
    )
}
