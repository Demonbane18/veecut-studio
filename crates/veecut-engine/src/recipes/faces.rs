//! Looks for faces in the files a video shows, each file once, so that captions, titles and pictures
//! stay off them, and keeps them whole where the screen cuts off the sides of a picture.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::Result;

use super::{face_between, faces_of, punched, sample, speakers};
use crate::analyze::{self, MIN_PIECE};
use crate::ops::{self, Op};
use crate::project::{
    AssetKind, Clip, Fit, Item, Point, Project, Rect, TrackKind, VideoKind, Zoom,
};
use crate::render::canvas_rect;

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

/// Air beside a face, as a share of its width: with the hair and some room, the least that does not
/// look cut off, and none where there is no room for it.
const AIR: [f32; 3] = [0.25, 0.12, 0.0];

/// A face along the side the screen cuts off: when, in seconds of the clip, and from where to where
/// in the source.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Seen {
    at: f64,
    from: f32,
    to: f32,
}

/// The part of the source a clip shows along that side.
#[derive(Clone, Copy, Debug)]
struct Window {
    long: f32,
    /// Where it can be.
    within: (f32, f32),
}

impl Window {
    /// Where the middle of the window can be to hold all of `seen` with `air` beside them.
    fn holds(self, seen: &[Seen], air: f32) -> Option<(f32, f32)> {
        let room = |face: &Seen| air * (face.to - face.from);
        let last = seen.iter().map(|f| (f.to + room(f)).min(self.within.1));
        let first = seen.iter().map(|f| (f.from - room(f)).max(self.within.0));
        let least = last.fold(f32::NEG_INFINITY, f32::max) - self.long / 2.0;
        let most = first.fold(f32::INFINITY, f32::min) + self.long / 2.0;
        (least <= most).then_some((least, most))
    }

    /// Whether a face is so close to the camera that it fills the window by itself. Then the hair and
    /// the ears are outside wherever it is aimed.
    fn filled(self, seen: &[Seen]) -> bool {
        let mut wide: Vec<f32> = seen.iter().map(|face| face.to - face.from).collect();
        wide.sort_by(f32::total_cmp);
        let usual = wide.get(wide.len() / 2);
        usual.is_some_and(|wide| wide * (1.0 + 2.0 * AIR[1]) > self.long)
    }

    /// The place nearest to `now` that holds all of `seen`. `now` itself while nothing is cut off.
    fn aim(self, seen: &[Seen], now: f32) -> Option<f32> {
        let (least, most) = AIR[1..].iter().find_map(|air| self.holds(seen, *air))?;
        if (least - 0.001..=most + 0.001).contains(&now) {
            return Some(now);
        }
        let (least, most) = AIR.iter().find_map(|air| self.holds(seen, *air))?;
        Some(now.clamp(least, most))
    }

    /// Where along `marks`, the zooms of a clip with its start and end, the aim has to change so
    /// that every part holds its faces. Nowhere when one aim does.
    fn changes(self, seen: &[Seen], marks: &[f64]) -> Vec<f64> {
        let fits = |seen: &[Seen], air: f32| self.holds(seen, air).is_some();
        let parts: Vec<Vec<Seen>> = (marks.windows(2))
            .map(|two| during(seen, two[0], two[1]))
            .collect();
        for air in [AIR[1], AIR[2]] {
            if fits(seen, air) {
                return Vec::new();
            }
            // Where no aim at all holds the face, it stays as it is.
            let hopeless = parts.iter().any(|part| !fits(part, air));
            if hopeless && air > 0.0 {
                continue;
            }
            let mut cuts = Vec::new();
            let mut held: Vec<Seen> = Vec::new();
            for (part, at) in parts.iter().zip(marks).filter(|(part, _)| fits(part, air)) {
                let more = [held.as_slice(), part].concat();
                held = match fits(&more, air) {
                    true => more,
                    false => {
                        cuts.push(*at);
                        part.clone()
                    }
                };
            }
            return cuts;
        }
        Vec::new()
    }
}

fn during(seen: &[Seen], from: f64, to: f64) -> Vec<Seen> {
    let inside = |face: &&Seen| from <= face.at && face.at < to;
    seen.iter().filter(inside).copied().collect()
}

/// The face the clip is aimed at, over time. Somebody moves less than their own width between two
/// looks, so a wrong detection and another person are left out.
fn followed(all: &[Seen], aim: f32) -> Vec<Seen> {
    let middle = |face: &Seen| (face.from + face.to) / 2.0;
    let away = |face: &Seen| (middle(face) - aim).abs();
    let near = |&a: &usize, &b: &usize| away(&all[a]).total_cmp(&away(&all[b]));
    let Some(start) = (0..all.len()).min_by(near) else {
        return Vec::new();
    };
    let mut kept = vec![all[start]];
    let mut walk = |others: &mut dyn Iterator<Item = &Seen>| {
        let mut last = all[start];
        for face in others {
            let looks = ((face.at - last.at).abs() / 0.5).clamp(1.0, 3.0) as f32;
            if (middle(face) - middle(&last)).abs() <= looks * (last.to - last.from) {
                last = *face;
                kept.push(last);
            }
        }
    };
    walk(&mut all[..start].iter().rev());
    walk(&mut all[start + 1..].iter());
    kept.sort_by(|a, b| a.at.total_cmp(&b.at));
    kept
}

/// What the screen cuts off of a main clip, and the face it shows.
struct Cropped {
    sideways: bool,
    window: Window,
    seen: Vec<Seen>,
    /// Where the zooms begin and end, with the clip's own start and end.
    marks: Vec<f64>,
}

impl Cropped {
    fn of(project: &Project, item: &Item) -> Option<Cropped> {
        let plain =
            |clip: &&Clip| clip.fit == Fit::Cover && clip.turn == 0 && clip.ken_burns.is_none();
        let clip = item
            .clip()
            .filter(plain)
            .filter(|_| item.motion.is_none())?;
        let focus = clip.focus?;
        let asset = project
            .asset(&clip.asset)
            .filter(|a| a.width * a.height > 0)?;
        let canvas = (project.canvas.width, project.canvas.height);
        let unzoomed = Clip {
            zooms: Vec::new(),
            ..clip.clone()
        };
        let size = (asset.width, asset.height);
        let whole = canvas_rect(&unzoomed, size, canvas, 0.0, item.duration, Rect::FULL);
        let part = clip.crop.unwrap_or(Rect::FULL);
        let (wide, tall) = (1.0 / whole.w.max(1e-3), 1.0 / whole.h.max(1e-3));
        let sideways = wide / part.w <= tall / part.h;
        let (long, from, all) = match sideways {
            true => (wide, part.x, part.w),
            false => (tall, part.y, part.h),
        };
        if long > 0.98 * all {
            return None;
        }
        let track = faces_of(&project.faces, &project.cameras, clip, item.duration)?;
        let shown = track.iter().filter_map(|face| {
            let at = (face.t - clip.src_in) / clip.speed;
            let (from, long) = match sideways {
                true => (face.x, face.w),
                false => (face.y, face.h),
            };
            (0.0..=item.duration).contains(&at).then_some(Seen {
                at,
                from,
                to: from + long,
            })
        });
        let shown: Vec<Seen> = shown.collect();
        let mut seen = followed(&shown, if sideways { focus.x } else { focus.y });
        let ends = clip.zooms.iter().flat_map(|z| [z.at, z.at + z.duration]);
        let ends: Vec<f64> = ends.collect();
        // Where the picture changes between two looks the face is between them, for both parts.
        let between: Vec<Seen> = (ends.iter())
            .flat_map(|&at| [at - 1e-4, at])
            .filter_map(|at| {
                let next = seen.iter().position(|face| face.at > at)?;
                let (a, b) = (seen.get(next.checked_sub(1)?)?, seen[next]);
                let moved = ((a.from + a.to) - (b.from + b.to)).abs() / 2.0;
                if moved > a.to - a.from {
                    return None;
                }
                let share = ((at - a.at) / (b.at - a.at)) as f32;
                Some(Seen {
                    at,
                    from: a.from + (b.from - a.from) * share,
                    to: a.to + (b.to - a.to) * share,
                })
            })
            .collect();
        seen.extend(between);
        seen.sort_by(|a, b| a.at.total_cmp(&b.at));
        let mut marks = vec![0.0];
        let mut inner: Vec<f64> = ends;
        inner.sort_by(f64::total_cmp);
        for at in inner {
            if at - marks[marks.len() - 1] >= MIN_PIECE && item.duration - at >= MIN_PIECE {
                marks.push(at);
            }
        }
        marks.push(item.duration);
        let window = Window {
            long,
            within: (from, from + all),
        };
        (!window.filled(&seen)).then_some(Cropped {
            sideways,
            window,
            seen,
            marks,
        })
    }
}

/// Keeps the whole face of whoever moves in the picture where the screen cuts off its sides: the aim
/// that does it for all of the shot, as near as it gets to the one the clip has. If none does, it
/// changes where a zoom begins or ends, and a zoom that is too close goes. The clips in `by_hand` and
/// zooms somebody made stay as they are.
pub(crate) fn keep_whole(project: &mut Project, by_hand: &[String]) -> Result<()> {
    let ours = |item: &&Item| !by_hand.contains(&item.id);
    let mut cuts = Vec::new();
    // Clips cut in two, on the timeline: each part gets an aim of its own.
    let mut parted: Vec<(f64, f64)> = Vec::new();
    for item in project.main().items.iter().filter(ours) {
        let Some(crop) = Cropped::of(project, item) else {
            continue;
        };
        let changes = crop.window.changes(&crop.seen, &crop.marks);
        if !changes.is_empty() {
            parted.push((item.start, item.end()));
        }
        cuts.extend(changes.into_iter().map(|at| Op::Split {
            at: item.start + at,
            track: Some(project.main().id.clone()),
        }));
    }
    ops::apply_all(project, &cuts)?;
    let mut ops = Vec::new();
    for item in project.main().items.iter().filter(ours) {
        let Some(crop) = Cropped::of(project, item) else {
            continue;
        };
        let clip = item.clip().expect("it is cropped");
        let Window { long, within } = crop.window;
        let along = |point: Point| if crop.sideways { point.x } else { point.y };
        let to = |point: Point, at: f32| match crop.sideways {
            true => Point::new(at, point.y),
            false => Point::new(point.x, at),
        };
        let mut focus = clip.focus.expect("it is aimed");
        let middle = item.start + item.duration / 2.0;
        if parted
            .iter()
            .any(|(from, to)| *from < middle && middle < *to)
        {
            let track = faces_of(&project.faces, &project.cameras, clip, item.duration);
            let (from, to) = (clip.src_in, clip.src_out(item.duration));
            focus = track
                .and_then(|track| face_between(track, from, to))
                .unwrap_or(focus);
        }
        let hold = |at: f32, window: f32, (from, to): (f32, f32)| {
            at.min(to - window / 2.0).max(from + window / 2.0)
        };
        // Where no aim holds the face, that part has no say.
        let parts = crop
            .marks
            .windows(2)
            .map(|m| during(&crop.seen, m[0], m[1]));
        let mut seen: Vec<Seen> = parts
            .filter(|part| crop.window.holds(part, 0.0).is_some())
            .flatten()
            .collect();
        seen.dedup();
        let now = hold(along(focus), long, within);
        let at = crop.window.aim(&seen, now).unwrap_or(now);
        if at != now {
            focus = to(focus, at);
        }
        let shown = (at - long / 2.0, at + long / 2.0);
        let zooms = clip.zooms.iter().filter_map(|zoom| {
            let aimed = zoom.focus.filter(|_| punched(project, clip, zoom));
            let Some(aim) = aimed.filter(|_| zoom.scale > 1.0) else {
                return Some(zoom.clone());
            };
            let window = Window {
                long: long / zoom.scale,
                within,
            };
            let seen = during(&crop.seen, zoom.at, zoom.at + zoom.duration);
            if window.filled(&seen) {
                return Some(zoom.clone());
            }
            let now = hold(along(aim), window.long, shown);
            let at = window.aim(&seen, now)?;
            let focus = if at == now { aim } else { to(aim, at) };
            Some(Zoom {
                focus: Some(focus),
                ..zoom.clone()
            })
        });
        let zooms: Vec<Zoom> = zooms.collect();
        if Some(focus) != clip.focus || zooms != clip.zooms {
            ops.push(Op::Patch {
                item: item.id.clone(),
                patch: serde_json::json!({ "focus": focus, "zooms": zooms }),
            });
        }
    }
    ops::apply_all(project, &ops)?;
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

    /// A talk of 12 s in a tall video, with a zoom from 4 to 6 s. The face is a tenth of the wide
    /// picture, and `x` says where its middle is.
    fn talk(x: impl Fn(f64) -> f32) -> Project {
        let mut p = Project::new("t", VideoKind::TalkingHeadShort, Canvas::vertical());
        p.assets.push(Asset {
            id: "talk".into(),
            path: "talk.mp4".into(),
            kind: AssetKind::Video,
            role: AssetRole::Source,
            duration: 12.0,
            width: 1920,
            height: 1080,
            fps: 30.0,
            has_audio: true,
        });
        let faces = (0..=24).map(|i| crate::project::FaceSample {
            t: f64::from(i) / 2.0,
            x: x(f64::from(i) / 2.0) - 0.05,
            y: 0.2,
            w: 0.1,
            h: 0.2,
        });
        p.faces.insert("talk".into(), faces.collect());
        let mut clip = Clip::new("talk", 0.0);
        clip.focus = Some(Point::CENTER);
        clip.zooms.push(Zoom {
            at: 4.0,
            duration: 2.0,
            scale: 1.15,
            focus: None,
            ease: 0.0,
        });
        (p.main_mut().items).push(Item::new("clip-1", 0.0, 12.0, ItemBody::Clip(clip)));
        super::super::aim_clips_at_faces(&mut p);
        p
    }

    /// The seconds at which some of the face is outside the picture.
    fn cut_off(p: &Project) -> Vec<f64> {
        let mut out = Vec::new();
        for item in &p.main().items {
            let clip = item.clip().unwrap();
            for face in &p.faces["talk"] {
                let at = (face.t - clip.src_in) / clip.speed;
                if (0.0..item.duration).contains(&at) {
                    let face = Rect {
                        x: face.x,
                        y: face.y,
                        w: face.w,
                        h: face.h,
                    };
                    let size = (1920, 1080);
                    let seen = canvas_rect(clip, size, (1080, 1920), at, item.duration, face);
                    if seen.x < 0.0 || seen.x + seen.w > 1.0 {
                        out.push(item.start + at);
                    }
                }
            }
        }
        out
    }

    #[test]
    fn somebody_who_sways_stays_whole_and_somebody_who_does_not_stays_where_they_are() {
        // Still, with one wrong detection.
        let mut p = talk(|t| {
            if t == 3.0 {
                0.2
            } else {
                0.6 + 0.004 * (t as f32).sin()
            }
        });
        let before = p.clone();
        keep_whole(&mut p, &[]).unwrap();
        assert_eq!(p, before);
        // So close that the zoom cuts off the ears already.
        let mut p = talk(|t| 0.5 + 0.02 * (t as f32).sin());
        for face in p.faces.get_mut("talk").unwrap() {
            (face.x, face.w) = (face.x - 0.085, 0.27);
        }
        let before = p.clone();
        keep_whole(&mut p, &[]).unwrap();
        assert_eq!(p, before);
        // For a moment on the left: one aim holds all of it, as near to the usual as it can.
        let sways = |t: f64| 0.66 - 0.14 * (1.0 - ((t - 2.5) / 2.0).abs()).max(0.0) as f32;
        let mut p = talk(sways);
        assert!(!cut_off(&p).is_empty());
        keep_whole(&mut p, &[]).unwrap();
        assert_eq!(p.main().items.len(), 1);
        assert_eq!(cut_off(&p), [0.0; 0]);
        let aim = p.main().items[0].clip().unwrap().focus.unwrap();
        assert!((0.6..0.66).contains(&aim.x), "{aim:?}");
        // Asked again, nothing moves.
        let once = p.clone();
        super::super::aim_clips_at_faces(&mut p);
        keep_whole(&mut p, &[]).unwrap();
        assert_eq!(p, once);
        assert!(super::super::aimed_by_hand(&p).is_empty());
        // What somebody aimed stays.
        let mut p = talk(sways);
        let before = p.clone();
        keep_whole(&mut p, &["clip-1".into()]).unwrap();
        assert_eq!(p, before);
    }

    #[test]
    fn somebody_who_walks_gets_another_aim_at_a_zoom_and_too_close_a_zoom_goes() {
        // From one side to the other while the zoom is on.
        let walks = |t: f64| (0.3 + 0.17 * (t - 4.0).clamp(0.0, 2.0)) as f32;
        let mut p = talk(walks);
        keep_whole(&mut p, &[]).unwrap();
        assert!(p.main().items.len() > 1);
        let zooms = p.main().items.iter().filter_map(Item::clip);
        assert_eq!(zooms.map(|clip| clip.zooms.len()).sum::<usize>(), 0);
        let aims: Vec<f32> = (p.main().items.iter())
            .map(|item| item.clip().unwrap().focus.unwrap().x)
            .collect();
        assert!(aims[0] < 0.35 && aims[aims.len() - 1] > 0.6, "{aims:?}");
        // Only on the way across is there no aim that holds the face.
        assert!(cut_off(&p).iter().all(|at| (4.0..=6.0).contains(at)));
        // Before and after it: the aim changes where the zoom begins, and the zoom stays.
        let mut p = talk(|t| {
            if t < 4.0 {
                0.42 + 0.02 * t as f32
            } else {
                0.68
            }
        });
        keep_whole(&mut p, &[]).unwrap();
        assert_eq!(cut_off(&p), [0.0; 0], "{:?}", p.main().items);
        let zooms = p.main().items.iter().filter_map(Item::clip);
        assert_eq!(zooms.map(|clip| clip.zooms.len()).sum::<usize>(), 1);
        p.validate().unwrap();
    }
}
