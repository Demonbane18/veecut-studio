//! A freeze: the frame at the playhead held for a while.

use std::path::Path;

use anyhow::{Context, Result, bail, ensure};

use super::around::{self, TimeMap, piece};
use super::frames::Video;
use super::made::{self, Tool};
use super::{EPS, Job, Made, Shot, seconds};
use crate::ops::{self, Crossfades};
use crate::project::{
    Anim, AssetKind, AssetRole, Clip, Fit, Item, KenBurns, Mask, Motion, Point, Project, Rect,
    TrackKind,
};
use crate::render::{canvas_rect, math, source_crop, source_window};
use crate::voices;

/// Shorter leftovers of a cutaway only flash by.
pub(crate) const CUTAWAY: f64 = 0.4;

/// Holds the frame of clip `item` at timeline second `at` for `length` seconds. The video goes on
/// from there: on the main track everything after it moves along, footage and voices over the
/// clip pause with it, captions stay on their words, and titles and music last through it.
pub fn freeze(job: &mut Job, project: &Project, item: &str, at: f64, length: f64) -> Result<Made> {
    ensure!(
        (0.1..=600.0).contains(&length),
        "A freeze lasts from 0.1 to 600 seconds, not {length}."
    );
    let before = project;
    let mut project = before.clone();
    let mut fades = Crossfades::lift(&mut project);
    let project = &project;
    let shot = Shot::of(project, job.dir, item)?;
    if shot.asset.kind == AssetKind::Image {
        bail!("This is a still picture already. Drag its end to hold it longer.");
    }
    ensure!(shot.shows(), "A sound has no picture to freeze.");
    let (start, end) = (shot.item.start, shot.item.end());
    ensure!(
        at >= start - EPS && at <= before.item(item).map_or(end, Item::end) + EPS,
        "The playhead is not on this clip."
    );
    // Where it only fades out under the next clip, that one goes on from the still.
    let at = at.min(end);
    let fps = project.canvas.fps;
    let length = (length * fps).round().max(1.0) / fps;
    // The frame on screen, and the cut right after it, so the video stops on it and goes on with
    // the next one. On the first frame the freeze goes before the clip instead: a cut after it
    // would leave one frame on its own.
    let first = (start * fps - EPS).ceil();
    let last = ((end * fps - EPS).ceil() - 1.0).max(first);
    let shown = (at * fps + 1e-4).floor().clamp(first, last);
    let cut = if shown == first {
        start
    } else if shown == last {
        end
    } else {
        // A word that begins during this frame is said after the pause, all of it.
        ops::before_word(project, shown / fps, (shown + 1.0) / fps)
    };
    let moment = shown / fps;

    let mut next = project.clone();
    let mut still = hold(job, &mut next, &shot, moment, cut, length)?;
    let mut items = vec![still.id.clone()];
    let whole = &shot.item;
    let parts = if cut == start {
        // The still comes first now, so it comes in the way the clip did.
        let mut clip = whole.clone();
        clip.start = cut + length;
        if let (Some(still), Some(clip)) = (still.clip_mut(), clip.clip_mut()) {
            still.transition = clip.transition.take();
            still.fade_in = std::mem::take(&mut clip.fade_in);
            if let (Some(still), Some(clip)) = (&mut still.anim, &mut clip.anim) {
                still.enter = std::mem::replace(&mut clip.enter, Anim::None);
            }
        }
        fades.hand_on(&whole.id, &still.id);
        vec![still, clip]
    } else if cut == end {
        let mut clip = whole.clone();
        if let (Some(still), Some(clip)) = (still.clip_mut(), clip.clip_mut()) {
            still.fade_out = std::mem::take(&mut clip.fade_out);
            if let (Some(still), Some(clip)) = (&mut still.anim, &mut clip.anim) {
                still.exit = std::mem::replace(&mut clip.exit, Anim::None);
            }
        }
        vec![clip, still]
    } else {
        let left = piece(project, shot.track, whole, start, cut)?;
        let mut right = piece(project, shot.track, whole, cut, end)?;
        right.id = new_id(&next, &items);
        right.start = cut + length;
        items.push(right.id.clone());
        vec![left, still, right]
    };

    let moved = if shot.track == 0 {
        insert_main(job, &mut next, &shot, parts, (moment, cut, length))?
    } else {
        let until = parts.last().map_or(end, Item::end);
        let track = &mut next.tracks[shot.track];
        if let Some(after) = track.items[shot.index + 1..]
            .iter()
            .find(|i| i.start >= end - EPS && i.start < until - EPS)
        {
            bail!("The clip would run into {}. Move that first.", after.id);
        }
        track.items.splice(shot.index..=shot.index, parts);
        next.normalize();
        TimeMap::default()
    };
    fades.put_back(&mut next);
    Ok(Made {
        said: format!("Froze the picture for {}", seconds(length)),
        items,
        moved,
        project: made::checked(before, &next)?,
    })
}

/// Puts the parts of a main-track clip in its place and makes the same pause everywhere else.
fn insert_main(
    job: &mut Job,
    next: &mut Project,
    shot: &Shot,
    parts: Vec<Item>,
    (moment, cut, length): (f64, f64, f64),
) -> Result<TimeMap> {
    let old_next = next.main().items.get(shot.index + 1).map(|i| i.start);
    let (index, added) = (shot.index, parts.len() - 1);
    next.main_mut().items.splice(index..=index, parts);
    next.normalize();

    // Footage over the clip freezes with it and voices wait, so nothing falls out of step. They
    // finish their word first.
    let waits = ops::after_word(next, cut);
    let mut finishes = false;
    let (mut stays, mut taken) = (Vec::new(), Vec::new());
    for ti in 1..next.tracks.len() {
        let crossing: Vec<Item> = next.tracks[ti]
            .items
            .iter()
            .filter(|i| i.start < cut - EPS && i.end() > cut + EPS)
            .cloned()
            .collect();
        for item in crossing {
            let footage = next.tracks[ti].kind == TrackKind::Overlay
                && item
                    .clip()
                    .and_then(|c| next.asset(&c.asset))
                    .is_some_and(|a| a.kind == AssetKind::Video);
            let voice = |clip: &Clip| voices::heard_on(next, &next.tracks[ti], clip);
            let heard = item.clip().is_some_and(voice);
            if !footage && !heard {
                continue;
            }
            if footage {
                let over = Shot::of(next, job.dir, &item.id)?;
                let mut still = hold(job, next, &over, moment, cut, length)?;
                still.id = new_id(next, &taken);
                taken.push(still.id.clone());
                stays.push((ti, still));
            }
            finishes |= !footage;
            let stop = if footage { cut } else { waits }.min(item.end());
            stays.push((ti, piece(next, ti, &item, item.start, stop)?));
            // What would only flash by after the pause goes; the still ends the cutaway.
            let flash = footage && !heard && item.end() - stop < CUTAWAY;
            let right = if stop < item.end() - EPS && !flash {
                let mut right = piece(next, ti, &item, stop, item.end())?;
                right.id = new_id(next, &taken);
                Some(right)
            } else {
                None
            };
            let items = &mut next.tracks[ti].items;
            let at = items
                .iter()
                .position(|i| i.id == item.id)
                .context("the item was just there")?;
            items.splice(at..=at, right);
        }
    }
    ops::settle_word(next, cut, finishes);
    let after = next.main().items.get(index + added + 1).map(|i| i.start);
    let map = around::main_map(
        vec![(cut, cut), (cut, cut + length)],
        old_next.filter(|old| *old > cut + EPS).zip(after),
    );
    around::carry(next, &map);
    for (ti, item) in stays {
        next.tracks[ti].items.push(item);
    }
    next.normalize();
    Ok(map)
}

/// A clip id that neither the project nor `taken` has.
fn new_id(p: &Project, taken: &[String]) -> String {
    let mut id = p.new_id("clip");
    while taken.contains(&id) {
        let n = id.trim_start_matches("clip-").parse().unwrap_or(0u64);
        id = format!("clip-{}", n + 1);
    }
    id
}

/// The clip as it is on screen at timeline second `moment`, as a still that starts at `cut`: the
/// same picture with the same crop, zoom, place, look and cut-out, and nothing in it moving.
fn hold(
    job: &mut Job,
    p: &mut Project,
    shot: &Shot,
    moment: f64,
    cut: f64,
    length: f64,
) -> Result<Item> {
    let (item, frame) = (&shot.item, p.canvas.frame());
    // Cut out the one frame first: what belongs to the clip's start or end stays with that.
    let from = moment.max(item.start);
    let until = (moment + frame).min(item.end());
    let mut still = piece(p, shot.track, item, from, until)?;
    let local = (moment - item.start).clamp(0.0, item.duration);
    let source = shot.clip.src_in + local * shot.clip.speed;
    let (scale, _) = math::view_at(&shot.clip, local, item.duration);
    let source_size = (shot.asset.width, shot.asset.height);
    let room = shot.room(p);
    let (crop, size) = drawn(&shot.clip, source_size, room);
    let (asset, part, kept) = picture(job, p, shot, source, crop, size)?;
    // Points of the part on screen, in fractions of the still.
    let of_part = |x: f32, y: f32| Point::new(part.x + part.w * x, part.y + part.h * y);
    let cut_out = Rect {
        x: crop[0] as f32 / source_size.0 as f32,
        y: crop[1] as f32 / source_size.1 as f32,
        w: crop[2] as f32 / source_size.0 as f32,
        h: crop[3] as f32 / source_size.1 as f32,
    };
    // The still is turned and mirrored after it is framed, as the clip is.
    let plain = Clip {
        turn: 0,
        flip_x: false,
        flip_y: false,
        ..shot.clip.clone()
    };
    let seen = canvas_rect(&plain, source_size, room, local, item.duration, cut_out);
    let focus = of_part((0.5 - seen.x) / seen.w, (0.5 - seen.y) / seen.h);
    // The renderer works at the size of the closest zoom; the same size keeps the same pixels.
    let closest = math::max_decode_scale(&shot.clip);

    let motion = item.motion.as_ref().map(|motion| Motion {
        keys: vec![math::pose_at(item, local).key(0.0)],
        ..motion.clone()
    });
    let mask = match &shot.clip.mask {
        Some(mask) => Some(mask_still(job, p, shot, mask, source)?),
        None => None,
    };
    still.id = p.new_id("clip");
    still.start = cut;
    still.duration = length;
    still.motion = motion;
    let clip = still.clip_mut().context("a clip")?;
    clip.asset = asset;
    clip.src_in = 0.0;
    clip.speed = 1.0;
    clip.muted = true;
    clip.focus = Some(of_part(0.5, 0.5));
    clip.crop = kept;
    clip.fade_in = 0.0;
    clip.fade_out = 0.0;
    clip.zooms.clear();
    clip.ken_burns = (closest > 1.0).then_some(KenBurns {
        from_scale: scale,
        to_scale: closest,
        from_focus: Some(focus),
        to_focus: Some(focus),
        smooth: false,
        // It never leaves the start.
        phase: [0.0, 0.0],
    });
    clip.mask = mask;
    Ok(still)
}

/// Left, top, width and height of the source pixels the renderer draws for a clip, before any zoom,
/// and the size it draws them at in a `room` of so many pixels.
fn drawn(clip: &Clip, source: (u32, u32), room: (u32, u32)) -> ([u32; 4], (u32, u32)) {
    let size = math::decode_size(clip, room.0, room.1);
    let window = source_window(clip, source, size);
    if clip.fit == Fit::Cover {
        return (window, size);
    }
    let [_, _, w, h] = window.map(f64::from);
    let scale = (f64::from(size.0) / w).min(f64::from(size.1) / h);
    let fitted = |side: f64| ((side * scale).round() as u32).max(2);
    (window, (fitted(w), fitted(h)))
}

/// The largest still, in pixels: an 8K picture.
const MOST: f64 = 7680.0 * 4320.0;

/// The frame at `source` seconds as a picture, where the pixels `crop` of it are in that picture,
/// drawn `size` large by ffmpeg as in a render, and the clip's own crop in it. The rest of the
/// frame is around them, for whoever reframes the still later.
fn picture(
    job: &mut Job,
    p: &mut Project,
    shot: &Shot,
    source: f64,
    crop: [u32; 4],
    size: (u32, u32),
) -> Result<(String, Rect, Option<Rect>)> {
    let [left, top, w, h] = crop.map(f64::from);
    let (by_x, by_y) = (f64::from(size.0) / w, f64::from(size.1) / h);
    let (sw, sh) = (shot.asset.width, shot.asset.height);
    let mut whole = (
        (f64::from(sw) * by_x).round() as u32,
        (f64::from(sh) * by_y).round() as u32,
    );
    if f64::from(whole.0) * f64::from(whole.1) > MOST {
        whole = size;
    }
    let place =
        |at: f64, whole: u32, part: u32| (at.round() as u32).min(whole.saturating_sub(part));
    let at = (
        place(left * by_x, whole.0, size.0),
        place(top * by_y, whole.1, size.1),
    );
    let within = |x: u32, y: u32, w: u32, h: u32| Rect {
        x: x as f32 / whole.0 as f32,
        y: y as f32 / whole.1 as f32,
        w: w as f32 / whole.0 as f32,
        h: h as f32 / whole.1 as f32,
    };
    let part = within(at.0, at.1, size.0, size.1);
    // Its edges lie on the drawn pixels where the two share a side, so those keep their size.
    let kept = shot
        .clip
        .crop
        .filter(|_| whole != size)
        .map(|r| source_crop(r, sw, sh))
        .map(|(x, y, cw, ch)| {
            let side = |from: u32, len: u32, used: (u32, u32), by: f64, drawn: (u32, u32)| {
                if len == used.1 {
                    return drawn;
                }
                let start = ((f64::from(from) * by).round() as u32).min(drawn.0);
                let end = (f64::from(from + len) * by).round() as u32;
                (start, end.max(drawn.0 + drawn.1) - start)
            };
            let (x, cw) = side(x, cw, (crop[0], crop[2]), by_x, (at.0, size.0));
            let (y, ch) = side(y, ch, (crop[1], crop[3]), by_y, (at.1, size.1));
            within(x, y, cw.min(whole.0 - x), ch.min(whole.1 - y))
        });
    let pace = (shot.clip.speed, p.canvas.fps);
    let tool = Tool::Freeze { crop, size, pace };
    let role = shot.asset.role;
    let mut one = shot.clone();
    (one.from, one.to) = (source, source);
    let asset = made::make(job, p, &one, tool, role, |job, out, tool| {
        let video = Video::open(&shot.file, pace.1)?;
        let mut still = video.still(source, pace, crop, size)?;
        if whole != size {
            job.check()?;
            let mut around = video.still(source, pace, [0, 0, sw, sh], whole)?;
            image::imageops::replace(&mut around, &still, at.0.into(), at.1.into());
            still = around;
        }
        save(still, out)?;
        Ok(tool)
    })?;
    Ok((asset, part, kept))
}

/// The cut-out's mask at the same moment, as a picture.
fn mask_still(
    job: &mut Job,
    p: &mut Project,
    shot: &Shot,
    mask: &Mask,
    source: f64,
) -> Result<Mask> {
    let asset = p.asset(&mask.asset).context("the cut-out has no mask")?;
    if asset.kind == AssetKind::Image {
        return Ok(mask.clone());
    }
    let at = (source - mask.offset).max(0.0);
    let of = Shot {
        file: p.asset_path(job.dir, asset),
        asset: asset.clone(),
        from: at,
        to: at,
        ..shot.clone()
    };
    let size = (asset.width, asset.height);
    let crop = [0, 0, size.0, size.1];
    let pace = (shot.clip.speed, p.canvas.fps);
    let tool = Tool::Freeze { crop, size, pace };
    let role = AssetRole::Mask;
    let asset = made::make(job, p, &of, tool, role, |_, out, tool| {
        save(
            Video::open(&of.file, pace.1)?.still(at, pace, crop, size)?,
            out,
        )?;
        Ok(tool)
    })?;
    Ok(Mask {
        asset,
        offset: 0.0,
        ..mask.clone()
    })
}

fn save(still: image::RgbaImage, out: &Path) -> Result<()> {
    let opaque = still.pixels().all(|p| p[3] == 255);
    let mut picture = image::DynamicImage::ImageRgba8(still);
    if opaque {
        picture = image::DynamicImage::ImageRgb8(picture.into_rgb8());
    }
    picture
        .save_with_format(out, image::ImageFormat::Png)
        .context("saving the still")
}
