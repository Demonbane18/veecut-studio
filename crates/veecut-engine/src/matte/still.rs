//! The mask of a picture: one look of the network, with its edge along the picture's own.

use std::fs;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use anyhow::{Context, Result};
use image::imageops::{self, FilterType};
use sha2::{Digest, Sha256};

use super::filter::{Finish, Frame};
use super::masks::light;
use super::model::Finder;
use crate::derive::Job;
use crate::fsutil;

/// Part of every file name: raise it when masks come out differently.
const VERSION: u32 = 2;
/// Most pixels along the long side of a mask. The largest photos of a phone would need gigabytes,
/// and nobody sees the difference on the canvas.
const LARGEST: u32 = 2560;

/// Finds the person in the picture `file` and returns their mask, as a picture in `.cache/masks`.
pub(super) fn mask(job: &mut Job, file: &Path, finder: &dyn Finder) -> Result<PathBuf> {
    let file = file.canonicalize().context("finding the picture")?;
    let meta = fs::metadata(&file)?;
    let changed = meta.modified()?.duration_since(UNIX_EPOCH);
    let mut hash = Sha256::new();
    hash.update(file.as_os_str().as_encoded_bytes());
    hash.update(format!(
        "|{}|{}|still {VERSION}",
        meta.len(),
        changed.unwrap_or_default().as_nanos()
    ));
    let folder = job.dir.join(".cache/masks");
    fs::create_dir_all(&folder)?;
    let path = folder.join(format!("{:x}.png", hash.finalize()));
    if path.is_file() {
        return Ok(path);
    }
    job.step(0.0)?;
    finder.prepare(job.stop)?;
    job.step(0.3)?;
    let mut picture = image::ImageReader::open(&file)?
        .with_guessed_format()?
        .decode()
        .with_context(|| format!("reading {}", file.display()))?;
    if picture.width().max(picture.height()) > LARGEST {
        picture = picture.thumbnail(LARGEST, LARGEST);
    }
    let picture = picture.into_rgb8();
    let (width, height) = picture.dimensions();
    let small = finder.size((width as usize, height as usize))?;
    let seen = imageops::resize(
        &picture,
        small.0 as u32,
        small.1 as u32,
        FilterType::Triangle,
    );
    let frame = Frame {
        small: light(&seen),
        large: light(&picture),
        mask: finder.looker(small)?(&seen)?,
    };
    job.step(0.9)?;
    let mut mask = image::GrayImage::new(width, height);
    Finish::new(small).draw(&frame, std::iter::empty(), &mut mask, width as usize);
    let part = tempfile::Builder::new()
        .prefix("mask-")
        .suffix(".part")
        .tempfile_in(&folder)?;
    mask.write_to(&mut BufWriter::new(part.as_file()), image::ImageFormat::Png)?;
    fsutil::put_in_place(part.into_temp_path(), |part| part.persist(&path))
        .context("saving the mask")?;
    job.step(1.0)?;
    Ok(path)
}
