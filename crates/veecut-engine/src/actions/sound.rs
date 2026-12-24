//! Music that dips under the voice, and small sounds on text and pictures.

use anyhow::{Result, bail};

use super::{Edit, Report, Scene, nothing};
use crate::derive;
use crate::ops::{self, Op};
use crate::project::{Asset, AssetRole, Item, ItemBody, Project, TrackKind, VideoKind};
use crate::recipes::{self, count};
use crate::sfx::{self, Bed};

/// Puts a song under the whole edit: the one asked for, the person's own, or music VeeCut plays
/// itself. It takes the place of the music there, and the title says so.
pub(super) fn add_music(edit: &mut Edit) -> Result<Report> {
    let dir = edit.scene.dir();
    let was = edit.scene.project;
    let own = edit.file("file", AssetRole::Music)?;
    let bed = edit.values.given("bed").filter(|bed| *bed != "auto");
    let song = match own.as_deref().and_then(|id| edit.p.asset(id)) {
        Some(asset) => Some(edit.p.asset_path(dir, asset)),
        None if bed.is_none() => recipes::first_audio(&edit.scene.ws.root.join("my-sounds/music")),
        None => None,
    };
    let before: Vec<String> = edit.p.assets.iter().map(|asset| asset.id.clone()).collect();
    match song {
        Some(song) => recipes::set_music(edit.scene.ws, &mut edit.p, dir, &song)?,
        None => {
            let bed = bed.map_or_else(|| Ok(suits(edit.p.kind)), str::parse)?;
            sfx::lay_bed(edit.scene.ws, &mut edit.p, dir, bed)?;
        }
    }
    // Laying music brings its file in again. One that was in the project already keeps its asset.
    let laid = recipes::music(&edit.p).map(|asset| asset.path.clone());
    let known = edit.p.assets.iter().find(|asset| {
        asset.role == AssetRole::Music
            && before.contains(&asset.id)
            && Some(&asset.path) == laid.as_ref()
    });
    if let Some(known) = known.map(|asset| asset.id.clone()) {
        play_asset(&mut edit.p, &before, &known)?;
    }
    drop_spare(edit)?;
    let same = |p: &Project| -> Vec<Item> {
        let bare = |item: &Item| Item {
            id: String::new(),
            ..item.clone()
        };
        beds(p).map(bare).collect()
    };
    if same(&edit.p) == same(was) {
        return nothing("That music plays already.");
    }
    let ducks = beds(&edit.p).any(|item| item.clip().is_some_and(|clip| clip.duck));
    edit.changed = beds(&edit.p).map(|item| item.id.clone()).collect();
    edit.look_at = Some(0.0);
    let now = song_name(&edit.p).unwrap_or_default();
    let title = match song_name(was) {
        Some(old) if old != now => format!("Changed the music from {old} to {now}"),
        _ => format!("Added music: {now}"),
    };
    let detail = match ducks {
        true => "quieter while you talk",
        false => "under the whole video",
    };
    Ok((title, Some(detail.into())))
}

/// The music VeeCut plays that goes with a kind of video, see [`Bed::about`].
fn suits(kind: VideoKind) -> Bed {
    match kind {
        VideoKind::Tutorial | VideoKind::Explainer => Bed::Plucks,
        VideoKind::Vlog | VideoKind::Promo | VideoKind::MusicVideo => Bed::Beat,
        _ => Bed::Pads,
    }
}

/// What people call the music of an edit: the title of a song from the web, the name of music
/// VeeCut plays, or the file.
fn song_name(p: &Project) -> Option<String> {
    let asset = recipes::music(p)?;
    let title = p.sources.get(&asset.id).map(|source| source.title.trim());
    if let Some(title) = title.filter(|title| !title.is_empty()) {
        return Some(title.to_string());
    }
    let file = asset.path.file_stem()?.to_string_lossy();
    let of = |bed: &Bed| file.starts_with(&format!("music-{}-", bed.slug()));
    Some(match Bed::ALL.into_iter().find(of) {
        Some(bed) => bed.label().to_lowercase(),
        None => file.replace(['_', '-'], " "),
    })
}

/// Takes the files out of the project that came in this run and that nothing plays.
fn drop_spare(edit: &mut Edit) -> Result<()> {
    let spare = |asset: &&Asset| {
        edit.scene.project.asset(&asset.id).is_none() && !plays(&edit.p, &asset.id)
    };
    let kept: Vec<&Asset> = edit.p.assets.iter().filter(|asset| !spare(asset)).collect();
    if kept.len() == edit.p.assets.len() {
        return Ok(());
    }
    let value = serde_json::to_value(kept)?;
    ops::apply(
        &mut edit.p,
        &Op::Set {
            path: "/assets".into(),
            value,
        },
    )?;
    Ok(())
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
