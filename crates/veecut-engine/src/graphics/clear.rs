//! Places clear of the faces a project knows about, for texts and pictures.

use std::sync::{LazyLock, Mutex, PoisonError};

use serde::Serialize;
use serde_json::json;
use tiny_skia::Pixmap;

use super::placement::faces_between;
use super::{Graphics, Preset, requested_y, safe_area};
use crate::ops::Op;
use crate::project::{
    Canvas, CaptionMode, Item, ItemBody, Point, Project, Rect, Text, TextPreset, TrackKind,
    VideoKind,
};

/// Clear space around a face, as a fraction of the canvas.
const GAP: f32 = 0.012;
/// Share of a face, or of a small text on a big face, that may touch before it lies on the face.
const TOUCH: f32 = 0.1;

/// A text or picture that lies on a face.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CoveredFace {
    pub item: String,
    pub start: f64,
    pub end: f64,
    /// The op that moves it off, when there is room elsewhere.
    pub fix: Option<Op>,
}

/// The area two boxes share.
pub(crate) fn overlap(a: Rect, b: Rect) -> f32 {
    let w = (a.x + a.w).min(b.x + b.w) - a.x.max(b.x);
    let h = (a.y + a.h).min(b.y + b.h) - a.y.max(b.y);
    w.max(0.0) * h.max(0.0)
}

/// The faces people see between `start` and `end`. None while footage other than `item` fills
/// the canvas.
pub(crate) fn faces(project: &Project, item: &str, (start, end): (f64, f64)) -> Vec<Rect> {
    let cutaway = (project.tracks.iter())
        .filter(|track| track.kind == TrackKind::Overlay && !track.hidden)
        .flat_map(|track| &track.items)
        .filter(|other| other.id != item && other.start <= start && other.end() >= end)
        .filter_map(Item::clip)
        .any(|clip| clip.frame.is_none() && clip.mask.is_none());
    if cutaway {
        Vec::new()
    } else {
        faces_between(project, start, end)
    }
}

fn lies_on(place: Rect, faces: &[Rect]) -> bool {
    (faces.iter()).any(|&face| {
        let smaller = (face.w * face.h).min(place.w * place.h);
        overlap(place, face) > TOUCH * smaller
    })
}

/// The band the captions run in between `start` and `end`. They step aside for a text, but
/// nobody has to make them.
pub(crate) fn captions(project: &Project, start: f64, end: f64) -> Option<Rect> {
    let style = &project.captions;
    let on = (project.tracks.iter())
        .filter(|track| track.kind == TrackKind::Captions && !track.hidden)
        .flat_map(|track| &track.items)
        .any(|page| page.start < end && page.end() > start);
    let safe = safe_area(&project.canvas);
    let h = style.size * 2.6;
    (on && style.mode != CaptionMode::Off).then(|| Rect {
        y: requested_y(style, safe) - h / 2.0,
        h,
        ..safe
    })
}

/// `wanted`, or the nearest place inside the safe area that covers none of `faces`. `across` and
/// `down` say which way it may go. When the faces leave no room it covers as little of them as it
/// can.
fn clear_place(
    project: &Project,
    faces: &[Rect],
    (start, end): (f64, f64),
    wanted: Rect,
    (across, down): (bool, bool),
) -> Rect {
    let around = |a: Rect, b: Rect| {
        let (x, y) = (a.x.min(b.x), a.y.min(b.y));
        Rect {
            x,
            y,
            w: (a.x + a.w).max(b.x + b.w) - x,
            h: (a.y + a.h).max(b.y + b.h) - y,
        }
    };
    let Some(face) = faces.iter().copied().reduce(around) else {
        return wanted;
    };
    // With the hair and the ears, which a detected face leaves out.
    let head = Rect {
        x: face.x - 0.1 * face.w,
        y: face.y - 0.25 * face.h,
        w: 1.2 * face.w,
        h: 1.3 * face.h,
    };
    if overlap(wanted, head) == 0.0 {
        return wanted;
    }
    let safe = safe_area(&project.canvas);
    let (mut xs, mut ys) = (vec![wanted.x], vec![wanted.y]);
    for part in [head, face] {
        if across {
            xs.extend([part.x - GAP - wanted.w, part.x + part.w + GAP]);
        }
        if down {
            ys.extend([part.y - GAP - wanted.h, part.y + part.h + GAP]);
        }
    }
    let inside =
        |v: f32, len: f32, from: f32, room: f32| v.clamp(from, (from + room - len).max(from));
    let captions = captions(project, start, end);
    let cost = |place: &Rect| {
        // Rather on the hair than on the mouth.
        let covered = 10.0 * overlap(*place, face) + overlap(*place, head);
        let on_captions = captions.is_some_and(|band| overlap(*place, band) > 0.0);
        let away = (place.x - wanted.x).abs() + (place.y - wanted.y).abs();
        (covered * 1000.0).round() * 100.0 + if on_captions { 10.0 } else { 0.0 } + away
    };
    (xs.iter())
        .flat_map(|&x| ys.iter().map(move |&y| (x, y)))
        .map(|(x, y)| Rect {
            x: if across {
                inside(x, wanted.w, safe.x, safe.w)
            } else {
                x
            },
            y: if down {
                inside(y, wanted.h, safe.y, safe.h)
            } else {
                y
            },
            ..wanted
        })
        .min_by(|a, b| cost(a).total_cmp(&cost(b)))
        .unwrap_or(wanted)
}

/// Where a text is centered, and the box people see it in once it has come in. Fonts that are
/// not bundled are measured as the nearest one that is.
fn measure(text: &Text, canvas: &Canvas) -> Option<(Point, Rect)> {
    static RULER: LazyLock<Mutex<Graphics>> = LazyLock::new(|| Mutex::new(Graphics::bundled()));
    let mut p = Project::new("ruler", VideoKind::default(), canvas.clone());
    let track = p.track_of_kind(TrackKind::Text)?;
    let item = Item::new("text", 0.0, 4.0, ItemBody::Text(text.clone()));
    p.tracks[track].items.push(item.clone());
    // A quarter of the size measures the same, and draws in no time.
    let size = (canvas.width.div_ceil(4), canvas.height.div_ceil(4));
    let mut picture = Pixmap::new(size.0, size.1)?;
    let mut ruler = RULER.lock().unwrap_or_else(PoisonError::into_inner);
    ruler.targets = Some(Vec::new());
    ruler.draw(&p, 2.0, &mut picture.as_mut());
    let (_, seen) = ruler.targets.take()?.pop()?;
    Some((ruler.text_position(canvas, &item, size)?, seen))
}

/// The box people see a text in once it has come in, in fractions of the canvas.
pub fn text_frame(text: &Text, canvas: &Canvas) -> Option<Rect> {
    measure(text, canvas).map(|(_, seen)| seen)
}

/// Whether a text stands beside the speaker. The others stand behind them, fill the picture,
/// point at something or keep to a corner.
fn beside(text: &Text) -> bool {
    !text.text.trim().is_empty()
        && !matches!(
            text.preset,
            TextPreset::Mega
                | TextPreset::BlackCard
                | TextPreset::Callout
                | TextPreset::Meter
                | TextPreset::Plain
        )
}

/// Moves a text up or down until it covers no face between `start` and `end`, from its own place
/// or, without one, from the usual place of its preset. When it is too big to fit beside the face
/// it gets smaller, unless somebody chose its size. A text that lies well stays as it is.
pub(crate) fn clear_text(project: &Project, text: &mut Text, span: (f64, f64)) {
    let faces = faces(project, "", span);
    if faces.is_empty() || !beside(text) {
        return;
    }
    let usual = Preset::for_kind(text.preset, safe_area(&project.canvas)).size;
    let mut moved = None;
    for size in [1.0, 0.88, 0.77, 0.68, 0.6] {
        let mut trial = text.clone();
        if size < 1.0 {
            trial.style.size = Some(usual * size);
        }
        let Some((at, wanted)) = measure(&trial, &project.canvas) else {
            return;
        };
        let place = clear_place(project, &faces, span, wanted, (false, true));
        if place != wanted {
            trial.position = Some(Point::new(at.x, at.y + place.y - wanted.y));
        }
        if !lies_on(place, &faces) {
            *text = trial;
            return;
        }
        moved.get_or_insert(trial);
        if text.style.size.is_some() {
            break;
        }
    }
    // No size clears it, so at its own size it covers as little as it can.
    *text = moved.unwrap_or_else(|| text.clone());
}

/// Where a picture goes that came with a size and no place: `x`, `y` or both are not a number
/// (see [`Op::AddClip`]). By itself it goes to the upper right.
pub(crate) fn place_picture(project: &Project, frame: Rect, span: (f64, f64)) -> Rect {
    let (across, down) = (frame.x.is_nan(), frame.y.is_nan());
    if !across && !down {
        return frame;
    }
    let safe = safe_area(&project.canvas);
    let wanted = Rect {
        x: if across {
            (safe.x + safe.w - frame.w).max(0.0)
        } else {
            frame.x
        },
        y: if down { safe.y } else { frame.y },
        ..frame
    };
    let faces = faces(project, "", span);
    clear_place(project, &faces, span, wanted, (across, down))
}

/// `frame`, or the nearest place of its size where `item` covers no face.
pub fn clear_frame(project: &Project, item: &Item, frame: Rect) -> Rect {
    let span = (item.start, item.end());
    let faces = faces(project, &item.id, span);
    clear_place(project, &faces, span, frame, (true, true))
}

/// Which of these texts and pictures in picture lie on a face, and how to move them off.
pub fn covered_faces(project: &Project, items: &[String]) -> Vec<CoveredFace> {
    let round = |v: f32| (v as f64 * 1000.0).round() / 1000.0;
    let mut found = Vec::new();
    for (ti, ii) in items.iter().filter_map(|id| project.find(id)) {
        let (track, item) = (&project.tracks[ti], &project.tracks[ti].items[ii]);
        let picture = matches!(track.kind, TrackKind::Overlay | TrackKind::Text);
        let span = (item.start, item.end());
        let faces = faces(project, &item.id, span);
        if track.hidden || !picture || item.motion.is_some() || faces.is_empty() {
            continue;
        }
        let (place, moved, patch) = match &item.body {
            ItemBody::Text(text) if beside(text) => {
                let mut moved = text.clone();
                clear_text(project, &mut moved, span);
                let seen = |text| measure(text, &project.canvas);
                let (Some((_, place)), Some((to, clear))) = (seen(text), seen(&moved)) else {
                    continue;
                };
                let mut patch = json!({"position": {"x": round(to.x), "y": round(to.y)}});
                if moved.style != text.style {
                    patch["style"] = json!({"size": moved.style.size.map(round)});
                }
                (place, clear, patch)
            }
            ItemBody::Clip(clip) if clip.mask.is_none() => {
                let Some(place) = clip.frame else { continue };
                let to = clear_frame(project, item, place);
                let patch = json!({"frame": {
                    "x": round(to.x), "y": round(to.y), "w": round(to.w), "h": round(to.h)
                }});
                (place, to, patch)
            }
            _ => continue,
        };
        if lies_on(place, &faces) {
            found.push(CoveredFace {
                item: item.id.clone(),
                start: span.0,
                end: span.1,
                fix: (!lies_on(moved, &faces)).then(|| Op::Patch {
                    item: item.id.clone(),
                    patch,
                }),
            });
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;
    use crate::ops::apply;
    use crate::project::{Asset, AssetKind, AssetRole, FaceSample};

    /// Ten seconds of someone whose face is at `face` in a frame of the shape of the canvas.
    fn talk(canvas: Canvas, face: Rect) -> Project {
        let mut p = Project::new("t", VideoKind::default(), canvas);
        for (id, kind, role) in [
            ("talk", AssetKind::Video, AssetRole::Source),
            ("photo", AssetKind::Image, AssetRole::Image),
        ] {
            p.assets.push(Asset {
                id: id.into(),
                path: id.into(),
                kind,
                role,
                duration: 10.0,
                width: p.canvas.width,
                height: p.canvas.height,
                fps: 30.0,
                has_audio: true,
            });
        }
        let samples = (0..40).map(|i| FaceSample {
            t: i as f64 * 0.25,
            x: face.x,
            y: face.y,
            w: face.w,
            h: face.h,
        });
        p.faces.insert("talk".into(), samples.collect());
        run(&mut p, json!({"op": "add_clip", "asset": "talk"}));
        p
    }

    fn run(p: &mut Project, op: Value) -> String {
        let op: Op = serde_json::from_value(op).unwrap();
        apply(p, &op).unwrap().items.remove(0)
    }

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }

    /// The box a text is really painted in at `t`.
    fn painted(graphics: &mut Graphics, p: &Project, id: &str, t: f64) -> Rect {
        let mut frame = Pixmap::new(p.canvas.width / 4, p.canvas.height / 4).unwrap();
        graphics.targets = Some(Vec::new());
        graphics.draw_behind(p, t, &mut frame.as_mut());
        graphics.draw(p, t, &mut frame.as_mut());
        let boxes = graphics.targets.take().unwrap();
        boxes.into_iter().find(|(item, _)| item == id).unwrap().1
    }

    #[test]
    fn a_text_without_a_place_stays_off_the_face() {
        let mut graphics = Graphics::new();
        // A close talking head on a phone, a sitting speaker, and two shapes of wide shot.
        for (canvas, face) in [
            (Canvas::vertical(), rect(0.28, 0.30, 0.44, 0.26)),
            (Canvas::vertical(), rect(0.35, 0.45, 0.30, 0.17)),
            (Canvas::landscape(), rect(0.40, 0.18, 0.18, 0.40)),
            (Canvas::landscape(), rect(0.42, 0.42, 0.14, 0.30)),
            (Canvas::square(), rect(0.33, 0.25, 0.30, 0.34)),
        ] {
            for preset in [
                "hook",
                "title",
                "lower_third",
                "card",
                "label",
                "cta",
                "keyword",
            ] {
                for words in ["Listen", "Why nobody tells you this"] {
                    let mut p = talk(canvas.clone(), face);
                    let id = run(
                        &mut p,
                        json!({"op": "add_text", "text": words, "preset": preset, "start": 3.0, "duration": 3.0}),
                    );
                    let place = painted(&mut graphics, &p, &id, 4.5);
                    let covered = overlap(place, face) / (face.w * face.h);
                    assert!(
                        covered < 0.02,
                        "{preset} {words:?} at {place:?} covers {covered:.2} of {face:?}"
                    );
                    let found = covered_faces(&p, &[id]);
                    assert!(
                        found.is_empty(),
                        "{preset} {words:?} at {place:?}, face {face:?}: {found:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_place_somebody_chose_is_kept_and_named_when_it_covers_the_face() {
        let face = rect(0.28, 0.30, 0.44, 0.26);
        let mut p = talk(Canvas::vertical(), face);
        let text = run(
            &mut p,
            json!({"op": "add_text", "text": "Listen", "preset": "title", "start": 3.0, "duration": 3.0,
                "position": {"x": 0.5, "y": 0.42}}),
        );
        let picture = run(
            &mut p,
            json!({"op": "add_clip", "asset": "photo", "track": "broll", "start": 2.0, "duration": 2.0,
                "frame": {"x": 0.1, "y": 0.3, "w": 0.5, "h": 0.2}}),
        );
        let ItemBody::Text(kept) = &p.item(&text).unwrap().body else {
            unreachable!()
        };
        assert_eq!(kept.position, Some(Point::new(0.5, 0.42)));
        let ids = [text, picture];
        let covered = covered_faces(&p, &ids);
        assert_eq!(covered.len(), 2, "{covered:?}");
        for found in covered {
            apply(&mut p, &found.fix.unwrap()).unwrap();
        }
        assert!(covered_faces(&p, &ids).is_empty());
        // Nothing to say where the project knows no face.
        p.faces.clear();
        assert!(covered_faces(&p, &ids).is_empty());
    }

    #[test]
    fn a_picture_with_a_size_only_goes_beside_the_face() {
        for (canvas, face) in [
            (Canvas::landscape(), rect(0.66, 0.15, 0.20, 0.42)),
            (Canvas::landscape(), rect(0.10, 0.15, 0.20, 0.42)),
            (Canvas::vertical(), rect(0.28, 0.12, 0.44, 0.26)),
        ] {
            let mut p = talk(canvas, face);
            let mut place = |frame: Value| {
                let id = run(
                    &mut p,
                    json!({"op": "add_clip", "asset": "photo", "track": "broll", "start": 2.0,
                        "duration": 2.0, "frame": frame}),
                );
                p.item(&id).unwrap().clip().unwrap().frame.unwrap()
            };
            let frame = place(json!({"w": 0.4, "h": 0.3}));
            assert_eq!(overlap(frame, face), 0.0, "{frame:?} on {face:?}");
            assert!(frame.x >= 0.0 && frame.x + frame.w <= 1.0);
            assert!(frame.y >= 0.0 && frame.y + frame.h <= 1.0);
            // Half a place is kept.
            assert_eq!(place(json!({"x": 0.05, "w": 0.3, "h": 0.2})).x, 0.05);
        }
        let mut p = talk(Canvas::landscape(), rect(0.4, 0.2, 0.2, 0.4));
        let typo: Result<Op, _> = serde_json::from_value(
            json!({"op": "add_clip", "asset": "photo", "frame": {"left": 0.1, "w": 0.4, "h": 0.3}}),
        );
        assert!(typo.is_err());
        // A cutaway hides the speaker, so nothing has to make room. Made small, it does.
        let full = run(
            &mut p,
            json!({"op": "add_clip", "asset": "photo", "track": "broll", "start": 2.0, "duration": 4.0}),
        );
        let small = clear_frame(&p, p.item(&full).unwrap(), rect(0.35, 0.3, 0.4, 0.4));
        assert!(!lies_on(small, &[rect(0.4, 0.2, 0.2, 0.4)]), "{small:?}");
        let id = run(
            &mut p,
            json!({"op": "add_text", "text": "Rome", "preset": "title", "start": 3.0, "duration": 2.0}),
        );
        let ItemBody::Text(text) = &p.item(&id).unwrap().body else {
            unreachable!()
        };
        assert_eq!(text.position, None);
    }

    #[test]
    fn a_face_that_fills_the_picture_is_covered_as_little_as_possible() {
        let face = rect(0.05, 0.12, 0.9, 0.62);
        let mut p = talk(Canvas::vertical(), face);
        let id = run(
            &mut p,
            json!({"op": "add_text", "text": "Wait for it", "preset": "title", "start": 1.0, "duration": 3.0}),
        );
        let place = painted(&mut Graphics::new(), &p, &id, 2.5);
        assert!(
            place.y > 0.7,
            "below the mouth, not over the eyes: {place:?}"
        );
        let ids = [id];
        run(
            &mut p,
            json!({"op": "patch", "item": ids[0], "patch": {"position": {"x": 0.5, "y": 0.4}}}),
        );
        assert_eq!(covered_faces(&p, &ids).len(), 1);
    }
}
