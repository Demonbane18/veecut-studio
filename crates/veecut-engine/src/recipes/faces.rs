//! Looks for faces in the files a video shows, each file once, so that captions, titles and pictures
//! stay off them.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::Result;

use super::{sample, speakers};
use crate::analyze;
use crate::ops::{self, Op};
use crate::project::{AssetKind, Item, Project, TrackKind, VideoKind};

/// Parts of a file that are this close are looked at in one go.
const TOGETHER: f64 = 5.0;

/// The clips that show pictures or footage of anybody but the people who speak.
pub(crate) fn pictures(project: &Project) -> Vec<String> {
    let speakers = speakers(project);
    let shown = |item: &&Item| {
        let clip = item.clip();
        clip.is_some_and(|clip| speakers.iter().all(|asset| asset.id != clip.asset))
    };
    (project.tracks.iter())
        .filter(|t| matches!(t.kind, TrackKind::Main | TrackKind::Overlay) && !t.hidden)
        .flat_map(|track| track.items.iter().filter(shown))
        .map(|item| item.id.clone())
        .collect()
}

/// Looks for faces in the parts of files that `clips` show, unless somebody did before. `next` is
/// called before each file. Screen recordings have none.
pub(crate) fn find(
    project: &mut Project,
    dir: &Path,
    clips: &[String],
    next: &mut dyn FnMut() -> Result<()>,
) -> Result<()> {
    if project.kind == VideoKind::Tutorial {
        return Ok(());
    }
    let mut unknown: BTreeMap<String, Vec<(f64, f64)>> = BTreeMap::new();
    for item in clips.iter().filter_map(|id| project.item(id)) {
        let Some(clip) = item.clip() else { continue };
        let seen = (project.asset(&clip.asset)).is_some_and(|a| a.kind != AssetKind::Audio);
        if seen && !project.faces.contains_key(&clip.asset) {
            let parts = unknown.entry(clip.asset.clone()).or_default();
            parts.push((clip.src_in, clip.src_out(item.duration)));
        }
    }
    if unknown.is_empty() {
        return Ok(());
    }
    let mut faces = project.faces.clone();
    for (id, mut parts) in unknown {
        next()?;
        let asset = project.asset(&id).expect("a clip uses it");
        let path = project.asset_path(dir, asset);
        parts.sort_by(|a, b| a.0.total_cmp(&b.0));
        parts.dedup_by(|part, before| {
            let near = part.0 <= before.1 + TOGETHER;
            if near {
                before.1 = before.1.max(part.1);
            }
            near
        });
        // Without a face the edit still works: things go to their usual places.
        let found = parts.into_iter().flat_map(|part| {
            sample::face_track(&path, part)
                .unwrap_or_else(|| analyze::face_track(&path, part).unwrap_or_default())
        });
        faces.insert(id, found.collect());
    }
    let path = "/faces".into();
    let value = serde_json::json!(faces);
    ops::apply(project, &Op::Set { path, value })?;
    Ok(())
}

/// Keeps the faces in the pictures of `clips` in view where the screen cuts something off.
pub(crate) fn aim(project: &mut Project, clips: &[String]) -> Result<()> {
    let screen = project.canvas.width as f32 / project.canvas.height as f32;
    let aims = clips.iter().filter_map(|id| {
        let clip = project
            .item(id)?
            .clip()
            .filter(|clip| clip.focus.is_none())?;
        let asset = project.asset(&clip.asset)?;
        let shape = asset.width as f32 / asset.height.max(1) as f32;
        let cut = asset.kind == AssetKind::Image && (shape / screen - 1.0).abs() > 0.1;
        let focus = analyze::focus(project.faces.get(&clip.asset).filter(|_| cut)?)?;
        Some(Op::Patch {
            item: id.clone(),
            patch: serde_json::json!({ "focus": focus }),
        })
    });
    let aims: Vec<Op> = aims.collect();
    ops::apply_all(project, &aims)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{Asset, AssetRole, Canvas, Clip, ItemBody, Track};

    #[test]
    fn pictures_are_looked_at_once_and_speakers_are_not_pictures() {
        let mut p = Project::new("t", VideoKind::Explainer, Canvas::vertical());
        let dir = tempfile::tempdir().unwrap();
        for (id, kind, has_audio) in [
            ("talk", AssetKind::Video, true),
            ("photo", AssetKind::Image, false),
        ] {
            p.assets.push(Asset {
                id: id.into(),
                path: format!("{id}.png").into(),
                kind,
                role: AssetRole::Source,
                duration: 10.0,
                width: 100,
                height: 100,
                fps: 30.0,
                has_audio,
            });
        }
        let clip = |id: &str, asset: &str| {
            let clip = ItemBody::Clip(Clip::new(asset, 0.0));
            Item::new(id, 0.0, 4.0, clip)
        };
        p.main_mut().items.push(clip("speaker", "talk"));
        let over = p.track_of_kind(TrackKind::Overlay).unwrap();
        let items = vec![clip("picture", "photo")];
        p.tracks[over] = Track {
            items,
            ..p.tracks[over].clone()
        };
        assert_eq!(pictures(&p), ["picture"]);
        image::GrayImage::new(100, 100)
            .save(dir.path().join("photo.png"))
            .unwrap();
        let clips = pictures(&p);
        let mut looks = 0;
        for _ in 0..2 {
            find(&mut p, dir.path(), &clips, &mut || {
                looks += 1;
                Ok(())
            })
            .unwrap();
        }
        assert_eq!((looks, p.faces["photo"].len()), (1, 0));
    }
}
