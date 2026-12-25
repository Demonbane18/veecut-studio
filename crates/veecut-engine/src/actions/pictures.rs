//! Free pictures from the web for what is said. The words that name a thing go to the picture
//! sites, so this only runs when somebody asks for it.

use anyhow::{Result, bail};

use super::{Edit, Report, cuts, nothing, picture};
use crate::project::{AssetKind, Clip, Item, Project, TrackKind, VideoKind};
use crate::recipes::finding::{self, Share};
use crate::recipes::{below_pictures, count};
use crate::stickers;

/// Every picture and video people see, but no stickers.
fn shown(p: &Project) -> impl Iterator<Item = (&Item, &Clip)> {
    let tracks = p.tracks.iter().filter(|track| {
        matches!(track.kind, TrackKind::Main | TrackKind::Overlay) && !track.hidden
    });
    let items = tracks.flat_map(|track| &track.items);
    items.filter_map(|item| {
        let clip = item.clip()?;
        let file = p.asset(&clip.asset)?;
        let seen = file.kind != AssetKind::Audio && !stickers::is_picture(file);
        (seen && !clip.cut_out()).then_some((item, clip))
    })
}

/// When one of them fills the canvas.
fn covered(p: &Project) -> Vec<(f64, f64)> {
    let whole = shown(p).filter(|(_, clip)| clip.frame.is_none());
    whole.map(|(item, _)| (item.start, item.end())).collect()
}

/// Whether this is a voice with nothing to look at but its words.
pub fn without_pictures(p: &Project) -> bool {
    p.kind == VideoKind::Explainer && shown(p).next().is_none()
}

pub(super) fn find(edit: &mut Edit) -> Result<Report> {
    let on_camera = cuts::on_camera(&edit.p);
    let bare = without_pictures(&edit.p);
    let total = edit.length();
    let said = edit.said()?;
    let share = if on_camera {
        Share::SPEAKER
    } else {
        Share::WORDS
    };
    let mut places = finding::places(&said.words, total, share);
    if places.is_empty() {
        return nothing("Nothing is named here that a picture could show.");
    }
    let taken: Vec<(f64, f64)> = if on_camera {
        // The speaker is on the main track, and is what the pictures go over.
        let main = |a: f64, b: f64| {
            let mut items = edit.p.main().items.iter();
            items.any(|item| (item.start, item.end()) == (a, b))
        };
        let all = covered(&edit.p).into_iter();
        all.filter(|&(a, b)| !main(a, b)).collect()
    } else {
        covered(&edit.p)
    };
    places.retain(|place| {
        taken
            .iter()
            .all(|&(from, to)| to <= place.from + 0.05 || from >= place.to - 0.05)
    });
    if places.is_empty() {
        return nothing("Every part that names a thing has a picture already.");
    }
    (edit.progress)("Asking free picture sites for words you say");
    let stop = edit.stop;
    let gate = || {
        if stop.is_stopped() {
            bail!(crate::recipes::CANCELLED);
        }
        Ok(())
    };
    let made = finding::illustrate(
        edit.scene.ws,
        edit.scene.dir(),
        &mut edit.p,
        places,
        None,
        edit.progress,
        &gate,
    )?;
    if made.items.is_empty() {
        if made.unanswered {
            bail!("The free picture sites did not answer. Try again in a few minutes.");
        }
        return nothing("There are no free pictures that fit. Add your own from Files.");
    }
    // The words go out of the way of what there is to see now, unless somebody moved them.
    let captions = &mut edit.p.captions;
    if bare && captions.position == 0.5 && !captions.fixed {
        below_pictures(captions);
    }
    // And off the faces in the new pictures.
    edit.find_faces()?;
    picture::raise_bars(&mut edit.p)?;
    edit.look_at = made
        .items
        .first()
        .and_then(|id| edit.p.item(id))
        .map(|i| i.start + 0.3);
    let pictures = count(made.items.len(), "free picture");
    edit.changed.extend(made.items);
    edit.warnings
        .push("Check that each picture fits what is said.".into());
    if !made.warnings.is_empty() {
        let line = "Some pictures could not be reached. Ask again in a few minutes for the rest.";
        edit.warnings.push(line.into());
    }
    Ok((
        format!("Added {pictures}"),
        Some(finding::named(&made.found)),
    ))
}
