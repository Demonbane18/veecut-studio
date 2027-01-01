//! What part of the picture shows and what is beside it: the sides, mirrored, cropped, a picture
//! in a corner, two videos next to each other.

use anyhow::{Context, Result, bail};
use serde_json::json;

use super::clips::Chosen;
use super::colors::start;
use super::picture::{
    WHOLE, file_name, free_track, keep_clear, opening, raise_bars, reframe, when,
};
use super::place::{Busy, around, overlap};
use super::{Edit, Report, clock, list, nothing};
use crate::graphics::{self, safe_area};
use crate::ops::{self, Op, Side};
use crate::project::{
    AssetKind, AssetRole, Backdrop, Canvas, Clip, Color, Fit, Item, Point, Project, Rect,
};

pub(super) use crate::recipes::SOFT;

/// Width over height of what a clip shows of its file, in pixels.
fn shape(p: &Project, clip: &Clip) -> Option<f32> {
    let asset = p.asset(&clip.asset).filter(|asset| asset.height > 0)?;
    let part = clip.crop.unwrap_or(Rect::FULL);
    Some(asset.width as f32 * part.w / (asset.height as f32 * part.h))
}

/// The main clips of another shape than the screen, and how each fits it.
fn other_shapes(p: &Project) -> Vec<(&Item, Fit)> {
    let screen = p.canvas.width as f32 / p.canvas.height as f32;
    let items = p.main().items.iter();
    items
        .filter_map(|item| {
            let clip = item.clip()?;
            let shape = shape(p, clip)?;
            ((shape / screen - 1.0).abs() > 0.01).then_some((item, clip.fit))
        })
        .collect()
}

/// Whether plain bars show beside a clip.
pub(super) fn open_sides(p: &Project) -> bool {
    p.canvas.backdrop.is_none() && other_shapes(p).iter().any(|(_, fit)| *fit == Fit::Contain)
}

/// Undo the room a first cut made under the screen, without cropping off its edges.
pub(super) fn fill_frame(edit: &mut Edit) -> Result<Report> {
    use crate::recipes::writing;
    let p = &mut edit.p;
    if p.main().items.is_empty() {
        return nothing("There is no recording on the main track.");
    }
    if other_shapes(p).iter().any(|(_, fit)| *fit == Fit::Contain) {
        return nothing(
            "Filling the frame would cut off the edges. Choose the recording’s shape to show the whole screen.",
        );
    }
    let room = writing::has_room(p);
    let smaller = |item: &Item| {
        item.motion
            .iter()
            .flat_map(|m| &m.keys)
            .any(|k| k.scale < 1.0)
    };
    let small = p.main().items.iter().any(smaller);
    writing::fill_again(p)?;
    if p.main()
        .items
        .iter()
        .any(|item| smaller(item) || item.clip().is_some_and(|c| c.frame.is_some()))
    {
        return nothing("A clip has its own size. Select it and change its size first.");
    }
    if !small {
        return nothing("The video already fills the frame.");
    }
    if p.canvas.backdrop == Some(Backdrop::Blur { amount: SOFT }) {
        ops::apply(
            p,
            &Op::Set {
                path: "/canvas/backdrop".into(),
                value: json!(null),
            },
        )?;
    }
    if room {
        ops::apply(
            p,
            &Op::Set {
                path: "/captions/position".into(),
                value: json!(0.88),
            },
        )?;
        if super::captions::shown(p) {
            super::captions::settle(p)?;
        }
    }
    edit.look_at = Some(edit.scene.at);
    Ok(("Made the screen fill the frame".into(), None))
}

pub(super) fn fill_sides(edit: &mut Edit) -> Result<Report> {
    let fill = edit.values.choice("fill");
    let picture = match fill {
        "picture" => Some(
            edit.file("file", AssetRole::Image)?
                .context("Choose a picture for the sides.")?,
        ),
        _ => None,
    };
    let canvas = &edit.p.canvas;
    let other = other_shapes(&edit.p);
    let smaller = |item: &Item| {
        let keys = item.motion.iter().flat_map(|motion| &motion.keys);
        keys.into_iter().any(|key| key.scale < 0.99)
    };
    let open = other.iter().any(|(_, fit)| *fit == Fit::Contain)
        || edit.p.main().items.iter().any(smaller);
    let mut ops = Vec::new();
    if !open {
        if other.is_empty() {
            return nothing("The video fills the whole screen, so it has no sides.");
        }
        // The sides were cut off, so the whole picture has to show first.
        ops.extend(other.iter().map(|(item, _)| Op::Patch {
            item: item.id.clone(),
            patch: json!({ "fit": Fit::Contain }),
        }));
    }
    let color = edit.values.color("color").unwrap_or(Color::BLACK);
    let (backdrop, background) = match picture {
        Some(asset) => (Some(Backdrop::Image { asset }), canvas.background),
        None if fill == "blur" => (Some(Backdrop::Blur { amount: SOFT }), canvas.background),
        None => (None, color),
    };
    if ops.is_empty() && canvas.backdrop == backdrop && canvas.background == background {
        return nothing("The sides look like that already.");
    }
    ops.push(Op::Set {
        path: "/canvas".into(),
        value: json!(Canvas {
            backdrop,
            background,
            ..canvas.clone()
        }),
    });
    ops::apply_all(&mut edit.p, &ops)?;
    if !open {
        keep_clear(edit, WHOLE)?;
        reframe(edit, WHOLE)?;
    }
    edit.look_at = Some(edit.scene.at);
    Ok((
        match fill {
            "blur" => "Blurred the sides".into(),
            "color" => "Colored the sides".into(),
            _ => "Put a picture beside the video".into(),
        },
        Some(String::new()),
    ))
}

pub(super) fn mirror(edit: &mut Edit) -> Result<Report> {
    let over = edit.values.choice("way") == "upside_down";
    let chosen = edit.pictures();
    let turned = |id: &String| {
        let clip = edit.p.item(id).and_then(Item::clip);
        clip.is_some_and(|clip| if over { clip.flip_y } else { clip.flip_x })
    };
    // Asked again, it turns back.
    let to = !chosen.ids.iter().all(turned);
    let field = if over { "flip_y" } else { "flip_x" };
    let ops: Vec<Op> = chosen
        .ids
        .iter()
        .filter(|id| turned(id) != to)
        .map(|id| Op::Patch {
            item: id.clone(),
            patch: json!({ field: to }),
        })
        .collect();
    ops::apply_all(&mut edit.p, &ops)?;
    moved(edit, &chosen)?;
    let title = match (over, to) {
        (false, true) => "Mirrored the picture",
        (true, true) => "Turned the picture upside down",
        (_, false) => "Turned the picture back",
    };
    Ok((title.into(), Some(edit.place(&chosen))))
}

/// After the picture moved in its frame: text and captions stay off the face.
fn moved(edit: &mut Edit, chosen: &Chosen) -> Result<()> {
    let items = chosen.ids.iter().filter_map(|id| edit.p.item(id));
    let moments: Vec<(f64, f64)> = items.map(|item| (item.start, item.end())).collect();
    keep_clear(edit, &moments)?;
    reframe(edit, &moments)?;
    edit.look_at = Some(start(edit, chosen));
    if !chosen.whole {
        edit.changed.extend(chosen.ids.iter().cloned());
    }
    Ok(())
}

/// The part of its file a clip shows on this canvas, in fractions of the file.
fn visible(p: &Project, clip: &Clip) -> Option<Rect> {
    let part = clip.crop.unwrap_or(Rect::FULL);
    if clip.fit == Fit::Contain {
        return Some(part);
    }
    let wide = shape(p, clip)? / (p.canvas.width as f32 / p.canvas.height as f32);
    let (w, h) = if wide > 1.0 {
        (part.w / wide, part.h)
    } else {
        (part.w, part.h * wide)
    };
    let focus = clip
        .focus
        .unwrap_or(Point::new(part.x + part.w / 2.0, part.y + part.h / 2.0));
    let hold = |v: f32, from: f32, room: f32| v.min(from + room).max(from);
    Some(Rect {
        x: hold(focus.x - w / 2.0, part.x, part.w - w),
        y: hold(focus.y - h / 2.0, part.y, part.h - h),
        w,
        h,
    })
}

/// The middle of the speaker's face in a file and its height, between two of its seconds.
fn face(p: &Project, asset: &str, (from, to): (f64, f64)) -> Option<(Point, f32)> {
    let faces = p.faces.get(asset)?.iter();
    let faces: Vec<_> = faces
        .filter(|f| f.t >= from - 0.5 && f.t <= to + 0.5)
        .collect();
    let middle = |of: fn(&crate::project::FaceSample) -> f32| -> Option<f32> {
        let mut all: Vec<f32> = faces.iter().map(|face| of(face)).collect();
        all.sort_by(f32::total_cmp);
        all.get(all.len() / 2).copied()
    };
    let center = Point::new(middle(|f| f.x + f.w / 2.0)?, middle(|f| f.y + f.h / 2.0)?);
    Some((center, middle(|f| f.h)?))
}

pub(super) fn crop(edit: &mut Edit) -> Result<Report> {
    let part = edit.values.choice("part");
    if matches!(part, "face" | "closer") {
        edit.find_faces()?;
    }
    let chosen = edit.pictures();
    let half = |x: f32, y: f32, w: f32, h: f32| Some(Some(Rect { x, y, w, h }));
    let (mut ops, mut faceless, mut soft) = (Vec::new(), 0, false);
    for id in &chosen.ids {
        let item = edit.p.item(id).context("the clip is gone")?;
        let clip = item.clip().context("a clip")?;
        let source = (clip.src_in, clip.src_out(item.duration));
        let seen = visible(&edit.p, clip);
        let face = face(&edit.p, &clip.asset, source);
        // The visible part made smaller around a point.
        let around = |to: Point, by: f32| {
            let seen = seen?;
            let (w, h) = ((seen.w * by).max(0.05), (seen.h * by).max(0.05));
            Some(Some(Rect {
                x: (to.x - w / 2.0).clamp(0.0, 1.0 - w),
                y: (to.y - h / 2.0).clamp(0.0, 1.0 - h),
                w,
                h,
            }))
        };
        let wanted = match part {
            "left" => half(0.0, 0.0, 0.5, 1.0),
            "right" => half(0.5, 0.0, 0.5, 1.0),
            "top" => half(0.0, 0.0, 1.0, 0.5),
            "bottom" => half(0.0, 0.5, 1.0, 0.5),
            "whole" => Some(None),
            "closer" => {
                let middle = seen.map(|s| Point::new(s.x + s.w / 2.0, s.y + s.h / 2.0));
                face.map(|f| f.0).or(middle).and_then(|to| around(to, 0.8))
            }
            _ => match (face, seen) {
                (Some((at, tall)), Some(seen)) => {
                    // Head and shoulders, with a little room above the hair.
                    let by = tall * 2.6 / seen.h;
                    (by < 0.97)
                        .then(|| around(Point::new(at.x, at.y + 0.25 * tall), by))
                        .flatten()
                }
                _ => {
                    faceless += 1;
                    None
                }
            },
        };
        let Some(wanted) = wanted.filter(|wanted| *wanted != clip.crop) else {
            continue;
        };
        if let (Some(r), Some(asset)) = (wanted, edit.p.asset(&clip.asset)) {
            let pixels = (r.w * asset.width as f32, r.h * asset.height as f32);
            let screen = (edit.p.canvas.width as f32, edit.p.canvas.height as f32);
            soft |= (screen.0 / pixels.0).max(screen.1 / pixels.1) > 2.2;
        }
        ops.push(Op::Patch {
            item: id.clone(),
            patch: json!({ "crop": wanted }),
        });
    }
    if ops.is_empty() {
        if faceless > 0 && faceless == chosen.ids.len() {
            bail!("VeeCut sees no face here to crop to.");
        }
        return nothing(match part {
            "whole" => "Nothing is cropped off here.",
            "face" => "The face fills the picture already.",
            _ => "The picture is cropped like that already.",
        });
    }
    ops::apply_all(&mut edit.p, &ops)?;
    moved(edit, &chosen)?;
    if soft {
        edit.warnings
            .push("The picture gets a little soft that close.".into());
    }
    Ok((
        match part {
            "whole" => "Took the crop off".into(),
            "closer" => "Cropped closer".into(),
            "face" => "Cropped to the face".into(),
            part => format!(
                "Cropped to the {}",
                list::choice_label("crop_to", "part", part).to_lowercase()
            ),
        },
        Some(edit.place(&chosen)),
    ))
}

/// When something from `asset` shows, as long as it lasts or to the end of the edit, and the second
/// of it to begin with.
fn shown(edit: &mut Edit, asset: &str) -> Result<((f64, f64), f64)> {
    let begins = opening(edit, asset);
    let footage = edit.p.asset(asset).context("the file vanished")?;
    let long = if footage.kind == AssetKind::Image {
        f64::INFINITY
    } else {
        footage.duration - begins
    };
    let (from, to) = when(edit, edit.length().min(long))?;
    Ok(((from, to.min(from + long)), begins))
}

/// Lays `asset` from its second `src_in` on over the video in `frame`, without its sound.
fn lay(
    edit: &mut Edit,
    (asset, src_in): (&str, f64),
    frame: Rect,
    (from, to): (f64, f64),
    look: serde_json::Value,
) -> Result<()> {
    let track = free_track(&mut edit.p, "Pictures", from, to)?;
    let done = ops::apply(
        &mut edit.p,
        &Op::AddClip {
            asset: asset.into(),
            track: Some(track),
            start: Some(from),
            index: None,
            src_in,
            duration: Some(to - from),
            frame: Some(frame),
            volume: None,
            duck: None,
        },
    )?;
    ops::apply(
        &mut edit.p,
        &Op::Patch {
            item: done.items[0].clone(),
            patch: look,
        },
    )?;
    edit.changed.extend(done.items);
    raise_bars(&mut edit.p)?;
    edit.look_at = Some(from + ((to - from) / 2.0).min(1.0));
    if edit.p.asset(asset).is_some_and(|asset| asset.has_audio) {
        edit.warnings.push(format!(
            "{} plays without its sound.",
            file_name(&edit.p, asset)
        ));
    }
    Ok(())
}

pub(super) fn corner(edit: &mut Edit) -> Result<Report> {
    let asset = edit.file("file", AssetRole::Broll)?.expect("required");
    let ((from, to), begins) = shown(edit, &asset)?;
    edit.find_faces()?;
    let footage = edit.p.asset(&asset).context("the file vanished")?;
    let aspect = if footage.height == 0 {
        1.0
    } else {
        footage.width as f32 / footage.height as f32
    };
    let screen = edit.p.canvas.width as f32 / edit.p.canvas.height as f32;
    let size = match edit.values.choice("size") {
        "small" => 0,
        "big" => 2,
        _ => 1,
    };
    let mut w = match screen {
        s if s < 0.7 => [0.27, 0.38, 0.52],
        s if s < 1.2 => [0.22, 0.31, 0.43],
        _ => [0.17, 0.25, 0.36],
    }[size];
    let mut h = w * screen / aspect;
    let most = [0.2, 0.3, 0.42][size];
    if h > most {
        (w, h) = (w * most / h, most);
    }
    let safe = safe_area(&edit.p.canvas);
    let place = |corner: &str| Rect {
        x: if corner.ends_with("left") {
            safe.x
        } else {
            safe.x + safe.w - w
        },
        y: if corner.starts_with("top") {
            safe.y
        } else {
            safe.y + safe.h - h
        },
        w,
        h,
    };
    let mut graphics = edit.graphics();
    let busy = edit.busy(&mut graphics, from, to, "");
    let covers = |r: Rect, of: &[Rect]| of.iter().map(|&o| overlap(r, o)).fold(0.0, f32::max);
    // The hair and the forehead are better covered than what is said, and that than the eyes.
    let looks: Vec<Rect> = (busy.faces.iter())
        .map(|face| graphics::below_forehead(*face))
        .collect();
    let on_face = |r: Rect| (covers(r, &looks) - 0.05 * r.w * r.h).max(0.0);
    let cost = |r: Rect, busy: &Busy| {
        on_face(r) * 20.0
            + covers(r, &busy.faces) * 3.0
            + covers(r, &busy.pictures) * 5.0
            + covers(r, &busy.texts) * 5.0
            + covers(r, &busy.captions) * 5.0
    };
    let asked = edit.values.choice("corner");
    let corner = if asked == "clear" {
        // Where a small picture is usual, unless something is there.
        let usual = if screen < 1.0 {
            ["top_right", "top_left", "bottom_right", "bottom_left"]
        } else {
            ["bottom_right", "top_right", "bottom_left", "top_left"]
        };
        usual
            .into_iter()
            .min_by(|a, b| cost(place(a), &busy).total_cmp(&cost(place(b), &busy)))
            .expect("four corners")
    } else {
        asked
    };
    let frame = place(corner);
    let hidden = on_face(frame) > 0.002;
    let fade = 0.2f64.min((to - from) / 4.0);
    let look = json!({ "radius": 0.02, "fade_in": fade, "fade_out": fade, "muted": true });
    lay(edit, (&asset, begins), frame, (from, to), look)?;
    if hidden {
        edit.warnings.push(
            "It covers part of the face. Another corner or a smaller size may be clear.".into(),
        );
    }
    let name = file_name(&edit.p, &asset);
    let label = match (corner, frame.y + frame.h < 0.88) {
        // Over the buttons of a phone, which is no corner.
        ("bottom_left", true) => "at the lower left".into(),
        ("bottom_right", true) => "at the lower right".into(),
        _ => {
            let label = list::choice_label("corner_picture", "corner", corner).to_lowercase();
            format!("in the {label} corner")
        }
    };
    Ok((
        format!("Put {name} {label}"),
        Some(format!("{} to {}", clock(from), clock(to))),
    ))
}

/// Which half of the screen `frame` is, when it is one.
pub(super) fn side_of(frame: Rect) -> Option<Side> {
    Side::ALL.into_iter().find(|side| side.half() == frame)
}

/// Moves the main clips `ids` into the half beside the other picture, which is on `side`: the
/// speaker comes to the middle of it, and the picture still reaches its edges.
fn beside(edit: &mut Edit, ids: Vec<String>, side: Side) -> Result<()> {
    for id in ids {
        let item = edit.p.item(&id).context("the clip is gone")?.clone();
        let mut motion = item.motion.clone().unwrap_or_default();
        if motion.keys.is_empty() {
            motion.keys.push(Default::default());
        }
        for key in &mut motion.keys {
            (key.x, key.y) = (0.0, 0.0);
        }
        let mut plain = edit.p.clone();
        if let Some(item) = plain.item_mut(&id) {
            item.motion = Some(motion.clone());
        }
        let face = around(&graphics::faces_between(&plain, item.start, item.end()));
        let face = face.map_or(Point::CENTER, |f| {
            Point::new(f.x + f.w / 2.0, f.y + f.h / 2.0)
        });
        let (x, y) = match side {
            Side::Right => ((0.25 - face.x).clamp(-0.5, 0.0), 0.0),
            Side::Left => ((0.75 - face.x).clamp(0.0, 0.5), 0.0),
            Side::Bottom => (0.0, (0.25 - face.y).clamp(-0.5, 0.0)),
            Side::Top => (0.0, (0.75 - face.y).clamp(0.0, 0.5)),
        };
        for key in &mut motion.keys {
            (key.x, key.y) = (x, y);
        }
        let patch = json!({ "motion": motion });
        ops::apply(&mut edit.p, &Op::Patch { item: id, patch })?;
    }
    Ok(())
}

/// Split screens after the video went from one shape to another, given as width over height: two
/// pictures side by side stand above each other in a tall video.
pub(super) fn turn_halves(edit: &mut Edit, before: f32, after: f32) -> Result<()> {
    let (was_tall, tall) = (before < 1.0, after < 1.0);
    let layers = edit.p.tracks.iter().skip(1).flat_map(|track| &track.items);
    let halves = layers.filter_map(|item| {
        let side = side_of(item.clip()?.frame?)?;
        Some((item.id.clone(), item.start, item.end(), side))
    });
    let halves: Vec<(String, f64, f64, Side)> = halves.collect();
    for (id, from, to, side) in halves {
        let stacked = matches!(side, Side::Top | Side::Bottom);
        let side = match was_tall != tall && stacked == was_tall {
            true => side.turned(),
            false => side,
        };
        let patch = json!({ "frame": side.half() });
        ops::apply(&mut edit.p, &Op::Patch { item: id, patch })?;
        let under = |item: &&Item| {
            let middle = item.start + item.duration / 2.0;
            item.clip().is_some() && from < middle && middle < to
        };
        let ids = edit.p.main().items.iter().filter(under);
        let ids = ids.map(|item| item.id.clone()).collect();
        beside(edit, ids, side)?;
    }
    Ok(())
}

pub(super) fn side_by_side(edit: &mut Edit) -> Result<Report> {
    let asset = edit.file("file", AssetRole::Broll)?.expect("required");
    let ((from, to), begins) = shown(edit, &asset)?;
    edit.find_faces()?;
    let side = match edit.values.choice("side") {
        "auto" if edit.p.canvas.height > edit.p.canvas.width => Side::Top,
        "left" => Side::Left,
        "top" => Side::Top,
        "bottom" => Side::Bottom,
        _ => Side::Right,
    };
    // A second one in the same place stands in for the first.
    let old: Vec<Op> = edit
        .p
        .tracks
        .iter()
        .skip(1)
        .flat_map(|track| &track.items)
        .filter(|item| item.start < to - 0.01 && item.end() > from + 0.01)
        .filter(|item| {
            let frame = item.clip().and_then(|clip| clip.frame);
            frame.and_then(side_of).is_some()
        })
        .map(|item| Op::Delete {
            item: item.id.clone(),
        })
        .collect();
    ops::apply_all(&mut edit.p, &old)?;
    let main = edit.p.main().id.clone();
    let ids = edit.isolate(&main, from, to)?;
    beside(edit, ids, side)?;
    lay(
        edit,
        (&asset, begins),
        side.half(),
        (from, to),
        json!({ "muted": true }),
    )?;
    keep_clear(edit, &[(from, to)])?;
    let name = file_name(&edit.p, &asset);
    Ok((
        match side {
            Side::Top => format!("Put {name} above you"),
            Side::Bottom => format!("Put {name} below you"),
            Side::Left => format!("Put {name} on the left"),
            Side::Right => format!("Put {name} on the right"),
        },
        Some(format!("{} to {}", clock(from), clock(to))),
    ))
}
