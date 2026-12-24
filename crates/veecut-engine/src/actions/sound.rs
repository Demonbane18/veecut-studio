//! Music that dips under the voice, and small sounds on text and pictures.

use anyhow::{Result, bail};

use super::{Edit, Report, Scene, nothing};
use crate::derive;
use crate::ops::{self, Op};
use crate::project::{AssetRole, Item, ItemBody, Project, TrackKind};
use crate::recipes::{self, count};
use crate::sfx::{self, Bed, Sound};

pub(super) fn add_music(edit: &mut Edit) -> Result<Report> {
    let dir = edit.scene.dir();
    let own = edit.file("file", AssetRole::Music)?;
    if let (None, Some(bed)) = (&own, edit.values.given("bed").filter(|bed| *bed != "auto")) {
        return play_bed(edit, bed.parse()?);
    }
    let file = match own.as_deref().and_then(|id| edit.p.asset(id)) {
        Some(asset) => edit.p.asset_path(dir, asset),
        None => match recipes::first_audio(&edit.scene.ws.root.join("my-sounds/music")) {
            Some(own) => own,
            None => {
                sfx::kit(edit.scene.ws)?
                    .into_iter()
                    .find(|sound| sound.sound == Sound::Calm)
                    .expect("the kit has every sound")
                    .path
            }
        },
    };
    let before: Vec<String> = edit.p.assets.iter().map(|asset| asset.id.clone()).collect();
    recipes::set_music(edit.scene.ws, &mut edit.p, dir, &file)?;
    if let Some(own) = own.filter(|own| {
        edit.p
            .asset(own)
            .is_some_and(|a| a.role == AssetRole::Music)
    }) {
        play_asset(&mut edit.p, &before, &own)?;
    }
    // Every bed is an asset of its own; one nobody plays any more would only clutter Files.
    let spare: Vec<usize> = edit
        .p
        .assets
        .iter()
        .enumerate()
        .filter(|(_, asset)| {
            edit.scene.project.asset(&asset.id).is_none() && !plays(&edit.p, &asset.id)
        })
        .map(|(i, _)| i)
        .collect();
    if !spare.is_empty() {
        let kept: Vec<_> = edit
            .p
            .assets
            .iter()
            .enumerate()
            .filter(|(i, _)| !spare.contains(i))
            .map(|(_, asset)| asset)
            .collect();
        let value = serde_json::to_value(kept)?;
        ops::apply(
            &mut edit.p,
            &Op::Set {
                path: "/assets".into(),
                value,
            },
        )?;
    }
    let beds: Vec<&Item> = beds(&edit.p).collect();
    let ducks = beds
        .iter()
        .any(|item| item.clip().is_some_and(|clip| clip.duck));
    edit.changed = beds.iter().map(|item| item.id.clone()).collect();
    edit.look_at = Some(0.0);
    let name = file
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .replace(['_', '-'], " ");
    Ok((
        format!("Added music: {name}"),
        Some(
            if ducks {
                "quieter while you talk"
            } else {
                "under the whole video"
            }
            .into(),
        ),
    ))
}

/// Music VeeCut plays itself, as long as the video.
fn play_bed(edit: &mut Edit, bed: Bed) -> Result<Report> {
    sfx::lay_bed(edit.scene.ws, &mut edit.p, edit.scene.dir(), bed)?;
    if edit.p.tracks == edit.scene.project.tracks {
        return nothing("That music plays already.");
    }
    edit.changed = beds(&edit.p).map(|item| item.id.clone()).collect();
    edit.look_at = Some(0.0);
    Ok((
        format!("Added music: {}", bed.label().to_lowercase()),
        Some("under the whole video".into()),
    ))
}

/// Points clips of assets that are not in `before` at `own`, the same file under its first id.
fn play_asset(p: &mut Project, before: &[String], own: &str) -> Result<()> {
    let mut ops = Vec::new();
    for (t, track) in p.tracks.iter().enumerate() {
        for (i, item) in track.items.iter().enumerate() {
            if item
                .clip()
                .is_some_and(|clip| !before.contains(&clip.asset))
            {
                ops.push(Op::Set {
                    path: format!("/tracks/{t}/items/{i}/asset"),
                    value: serde_json::json!(own),
                });
            }
        }
    }
    ops::apply_all(p, &ops)?;
    Ok(())
}

fn plays(p: &Project, asset: &str) -> bool {
    p.tracks
        .iter()
        .flat_map(|track| &track.items)
        .filter_map(Item::clip)
        .any(|clip| clip.asset == asset)
}

pub(super) fn beds(p: &Project) -> impl Iterator<Item = &Item> {
    p.tracks
        .iter()
        .filter(|track| track.kind == TrackKind::Audio)
        .flat_map(|track| &track.items)
        .filter(|item| {
            item.clip()
                .and_then(|clip| p.asset(&clip.asset))
                .is_some_and(|asset| asset.role == AssetRole::Music)
        })
}

/// The song under the edit, and its file.
pub(super) fn song(scene: &Scene) -> Option<(String, std::path::PathBuf)> {
    let p = scene.project;
    let asset = p.asset(&beds(p).next()?.clip()?.asset)?;
    Some((asset.id.clone(), p.asset_path(scene.dir(), asset)))
}

/// Where the beats of the music are in this edit, once it was measured.
pub(super) fn known_beats(scene: &Scene) -> Option<Vec<f64>> {
    let (song, file) = song(scene)?;
    let beats = derive::known_beats(scene.ws, &file)?;
    Some(derive::on_timeline(scene.project, &song, &beats))
}

pub(super) fn remove_music(edit: &mut Edit) -> Result<Report> {
    if beds(&edit.p).next().is_none() {
        return nothing("There is no music to remove.");
    }
    recipes::remove_music(&mut edit.p)?;
    Ok(("Removed the music".into(), Some(String::new())))
}

/// Moments something lands on screen without a sound yet: text, and pictures laid over the video.
pub(super) fn silent_moments(p: &Project) -> Vec<f64> {
    let heard: Vec<f64> = p
        .tracks
        .iter()
        .filter(|track| track.kind == TrackKind::Audio && !track.muted)
        .flat_map(|track| &track.items)
        .filter(|item| {
            item.clip()
                .and_then(|clip| p.asset(&clip.asset))
                .is_some_and(|asset| asset.role == AssetRole::Sfx)
        })
        .map(|item| item.start)
        .collect();
    let mut moments: Vec<f64> = p
        .tracks
        .iter()
        .filter(|track| !track.hidden)
        .flat_map(|track| track.items.iter().map(move |item| (track.kind, item)))
        .filter(|(kind, item)| match (&item.body, kind) {
            (ItemBody::Text(_), TrackKind::Text | TrackKind::Overlay) => true,
            (ItemBody::Clip(clip), TrackKind::Overlay) => clip.mask.is_none(),
            _ => false,
        })
        .map(|(_, item)| item.start)
        .filter(|at| !heard.iter().any(|h| (h - at).abs() < 0.2))
        .collect();
    moments.sort_by(f64::total_cmp);
    moments.dedup_by(|a, b| *a - *b < 0.2);
    moments
}

pub(super) fn add_sounds(edit: &mut Edit) -> Result<Report> {
    let moments = silent_moments(&edit.p);
    if moments.is_empty() {
        let any = edit
            .p
            .tracks
            .iter()
            .filter(|track| matches!(track.kind, TrackKind::Text | TrackKind::Overlay))
            .any(|track| !track.items.is_empty());
        if any {
            return nothing("Every text and picture has its sound already.");
        }
        bail!("Sounds go with text and pictures, and this edit has none yet. Add a title first.");
    }
    let louder = match edit.values.choice("level") {
        "loud" => 5.0,
        _ => 0.0,
    };
    let before: Vec<String> = ids(&edit.p);
    recipes::sounds_at(
        edit.scene.ws,
        &mut edit.p,
        edit.scene.dir(),
        &moments,
        louder,
    )?;
    edit.changed = ids(&edit.p)
        .into_iter()
        .filter(|id| !before.contains(id))
        .collect();
    edit.look_at = moments.first().map(|at| at - 0.5);
    Ok((
        format!("Added {}", count(moments.len(), "sound")),
        Some(String::new()),
    ))
}

fn ids(p: &Project) -> Vec<String> {
    p.tracks
        .iter()
        .flat_map(|track| &track.items)
        .map(|item| item.id.clone())
        .collect()
}
