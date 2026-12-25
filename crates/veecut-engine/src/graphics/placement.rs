//! Prefer one caption slot across the edit, clear of detected faces and on-screen text.
//! Otherwise move the obstructed page to a free band, then fit its size if needed.
//! Missing detections are unchecked, not clear.

use std::collections::{BTreeMap, HashMap};

use serde::Serialize;

use super::contrast::Dress;
use super::raster::{self, Layout, Spec};
use super::timing::{active_caption, page_span, pop_peak};
use super::{
    Graphics, Preset, caption_position, fraction, item_transform, layer_box, layer_frame,
    normalized, requested_y, safe_area, text_place, transformed_region,
};
use crate::ops::Op;
use crate::project::{
    Anim, Asset, AssetKind, Canvas, CaptionMode, CaptionStyle, Clip, FaceSample, Item, ItemBody,
    LoopAnim, Point, Project, Rect, TextPreset, Track, TrackKind, Word, Zoom,
};
use crate::render::canvas_rect;
use crate::render::layer::affine;
use crate::render::math::pose_at;

/// A face detection speaks for this many source seconds on each side of it.
const HOLD: f64 = 1.0;
/// Clear space kept between a caption box and the zone, as a fraction of the canvas height.
const GAP: f32 = 0.006;
/// As much more to a title, where there is room, or the two read as one block of lines.
const TEXT_GAP: f32 = 0.02;
/// A title that is there with a page for a shorter time is on its way in or out, in seconds.
const BRIEF: f64 = 0.35;
/// The largest share of the picture's width and height of one that lies over it, like a sticker,
/// for captions to make room.
const SMALL_PICTURE: (f32, f32) = (0.6, 0.35);
/// A face in a picture that is narrower than this, as a fraction of the canvas width, moves no caption.
const SMALL_FACE: f32 = 0.08;
/// Face/text fitting stops at this font size (fraction of canvas height) to keep words readable.
const MIN_FIT_SIZE: f32 = 0.025;

/// Where a caption page ended up.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Slot {
    /// At `captions.position` (the safe area may still clamp it, see `clamped`).
    Requested,
    /// A lower free band (normally the bottom of the safe area).
    Lower,
    /// An upper free band (normally the top of the safe area).
    Upper,
}

/// What the face check concluded for a caption page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FaceFit {
    /// The page's clip has no face data, so nothing was checked.
    Off,
    /// Face data exists, but no detection is within a second of this page: not checked.
    Unchecked,
    /// The chosen slot clears the full detected face.
    Clear,
    /// A different slot or fitted size was needed to clear faces or text.
    Moved,
    /// No clear band fits at a readable size. Reframe the shot or move the text.
    Hidden,
    /// It lies on a face or other text, where the user put the captions (`captions.fixed`), or on
    /// somebody in a picture that leaves no room.
    Kept,
}

/// One caption page as laid out: the box `Graphics::draw` fills (fractions of the canvas) and
/// why it is there.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CaptionPlacement {
    /// The caption item's id.
    pub item: String,
    /// Timeline seconds the page can be drawn, excluding time taken by the next page.
    pub start: f64,
    pub end: f64,
    /// Where `captions.position` aims, as a fraction of the height.
    pub requested: f32,
    /// The largest box drawn (a word-pop entrance's overshoot included). For a `hidden` page,
    /// the box that collided in the chosen slot.
    pub bounds: Rect,
    /// This page's fitted font size, as a fraction of canvas height (before word-pop motion).
    pub size: f32,
    pub slot: Slot,
    /// The safe area stopped the box from sitting where `requested` points.
    pub clamped: bool,
    pub face: FaceFit,
    /// The face was not found at some moment of this page, so the check covers the rest only.
    pub face_gaps: bool,
}

/// Totals over every page, with the pages most worth a look first.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CaptionReport {
    pub requested: f32,
    /// The size the style asks for, as a fraction of the canvas height.
    pub size: f32,
    pub pages: usize,
    /// Pages drawn smaller than that: a word is too long for it, or a face leaves less room.
    pub smaller: usize,
    pub clamped: usize,
    pub moved: usize,
    pub hidden: usize,
    /// Pages whose face check did not run: no face data (`off`) or no detection nearby
    /// (`unchecked`).
    pub unchecked: usize,
    pub gaps: usize,
    /// Hidden, smaller, unchecked, moved and clamped pages, at most `limit` of them.
    pub examples: Vec<CaptionPlacement>,
}

#[derive(Default)]
pub(super) struct CaptionPlan {
    input: Option<Inputs>,
    pub(super) pages: HashMap<String, PlannedPage>,
}

/// Compare only layout inputs; look/color changes elsewhere in the project need no replan.
struct Inputs {
    canvas: Canvas,
    style: CaptionStyle,
    tracks: Vec<Track>,
    assets: Vec<Asset>,
    faces: BTreeMap<String, Vec<FaceSample>>,
}

fn tracked(project: &Project) -> impl Iterator<Item = &Track> {
    project.tracks.iter().filter(|t| {
        !t.hidden
            && match t.kind {
                TrackKind::Captions | TrackKind::Overlay | TrackKind::Text => true,
                TrackKind::Main => !project.faces.is_empty(),
                TrackKind::Audio => false,
            }
    })
}

impl Inputs {
    fn new(project: &Project) -> Self {
        Self {
            canvas: project.canvas.clone(),
            style: project.captions.clone(),
            tracks: tracked(project).cloned().collect(),
            assets: if project.faces.is_empty() {
                Vec::new()
            } else {
                project.assets.clone()
            },
            faces: project.faces.clone(),
        }
    }

    fn matches(&self, project: &Project) -> bool {
        self.canvas == project.canvas
            && self.style == project.captions
            && self.faces == project.faces
            && (self.faces.is_empty() || self.assets == project.assets)
            && self.tracks.iter().eq(tracked(project))
    }
}

pub(super) struct PlannedPage {
    pub(super) anchor: f32,
    /// Its letters at the height and in the size of the other pages, where a face keeps it from
    /// there.
    kept_off: Option<Rect>,
    pub(super) placement: CaptionPlacement,
    pub(super) units: Vec<CaptionUnit>,
}

pub(super) struct CaptionUnit {
    pub(super) spec: Spec,
    pub(super) layout: Layout,
}

#[derive(Default)]
struct Zone {
    /// Of the speaker.
    faces: Vec<Rect>,
    /// Of people in still pictures and in footage over the speaker.
    others: Vec<Rect>,
    seen: bool,
    gaps: bool,
    /// The largest share of a face that is off the picture, up and down or to a side.
    lost: f32,
}

fn union(a: Rect, b: Rect) -> Rect {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    Rect {
        x,
        y,
        w: (a.x + a.w).max(b.x + b.w) - x,
        h: (a.y + a.h).max(b.y + b.h) - y,
    }
}

/// Whether `b`, with `GAP` above and below, touches the zone.
fn touches(b: Rect, zone: Rect) -> bool {
    b.x < zone.x + zone.w
        && b.x + b.w > zone.x
        && b.y - GAP < zone.y + zone.h
        && b.y + b.h + GAP > zone.y
}

fn nearest(faces: &[FaceSample], t: f64) -> Option<&FaceSample> {
    let i = faces.partition_point(|s| s.t < t);
    faces[i.saturating_sub(1)..(i + 1).min(faces.len())]
        .iter()
        .min_by(|p, q| (p.t - t).abs().total_cmp(&(q.t - t).abs()))
        .filter(|s| (s.t - t).abs() <= HOLD)
}

/// Face samples on the canvas during this page, using the picture's crop, focus and zoom. A picture
/// or footage over the whole canvas, `except` for one item, hides what is under it.
fn face_zone(project: &Project, (a, b): (f64, f64), except: &str) -> Zone {
    let mut zone = Zone::default();
    let mut open = vec![(a, b)];
    let over = (project.tracks.iter().rev())
        .filter(|track| track.kind == TrackKind::Overlay && !track.hidden)
        .flat_map(|track| &track.items)
        .filter(|item| item.id != except && item.start < b && item.end() > a);
    for item in over {
        let Some(clip) = item.clip().filter(|clip| clip.frame.is_none()) else {
            continue;
        };
        let mut left = Vec::new();
        for (from, to) in open {
            let (start, end) = (item.start.max(from), item.end().min(to));
            if start >= end {
                left.push((from, to));
                continue;
            }
            let mut shown = Zone::default();
            sample_clip_faces(project, item, clip, (start, end), &mut shown);
            zone.others.append(&mut shown.faces);
            zone.seen |= shown.seen;
            if clip.cut_out() {
                left.push((from, to));
            } else {
                left.extend(
                    [(from, start), (end, to)]
                        .iter()
                        .filter(|p| p.1 - p.0 > 1e-6),
                );
            }
        }
        open = left;
    }
    if project.main().hidden {
        return zone;
    }
    for item in &project.main().items {
        let Some(clip) = item.clip() else { continue };
        let still = (project.asset(&clip.asset)).is_some_and(|a| a.kind == AssetKind::Image);
        for &part in &open {
            if still {
                let mut shown = Zone::default();
                sample_clip_faces(project, item, clip, part, &mut shown);
                zone.others.append(&mut shown.faces);
                zone.seen |= shown.seen;
            } else {
                sample_clip_faces(project, item, clip, part, &mut zone);
            }
        }
    }
    zone
}

/// Where detected faces are on the canvas between timeline seconds `a` and `b`. Empty when no face
/// data covers that stretch, which is not the same as no face.
pub(crate) fn faces_between(project: &Project, a: f64, b: f64) -> Vec<Rect> {
    faces_without(project, (a, b), "")
}

/// The same as if item `except` were not over the video.
pub(super) fn faces_without(project: &Project, span: (f64, f64), except: &str) -> Vec<Rect> {
    let mut zone = face_zone(project, span, except);
    zone.faces.append(&mut zone.others);
    zone.faces
}

fn sample_clip_faces(
    project: &Project,
    item: &Item,
    clip: &Clip,
    (a, b): (f64, f64),
    zone: &mut Zone,
) {
    let (from, to) = (a.max(item.start), b.min(item.end()));
    if to <= from {
        return;
    }
    let Some(faces) = project.faces.get(&clip.asset).filter(|f| !f.is_empty()) else {
        return;
    };
    let Some(asset) = project.asset(&clip.asset) else {
        return;
    };
    if asset.kind == AssetKind::Audio || asset.width == 0 || asset.height == 0 {
        return;
    }
    let canvas = (project.canvas.width, project.canvas.height);
    let source = |t: f64| clip.src_in + (t - item.start) * clip.speed;
    let mut probe = |t: f64, s: Option<&FaceSample>| {
        let Some(s) = s else {
            zone.gaps = true;
            return;
        };
        zone.seen = true;
        let mut local = canvas_rect(
            clip,
            (asset.width, asset.height),
            canvas,
            t - item.start,
            item.duration,
            Rect {
                x: s.x,
                y: s.y,
                w: s.w,
                h: s.h,
            },
        );
        if item.motion.is_some() {
            // Where the clip's own keys put the face.
            let (w, h) = (canvas.0 as f32, canvas.1 as f32);
            let at = affine(
                (0.0, 0.0, w, h),
                canvas,
                item.motion.as_ref(),
                pose_at(item, t - item.start),
            );
            let framed = Rect {
                x: local.x * w,
                y: local.y * h,
                w: local.w * w,
                h: local.h * h,
            };
            if let Some(moved) = transformed_region(framed, at) {
                local = normalized(moved, canvas);
            }
        }
        let off = |from: f32, len: f32| (-from).max(from + len - 1.0) / len.max(1e-3);
        zone.lost = (zone.lost)
            .max(off(local.x, local.w))
            .max(off(local.y, local.h));
        let x0 = local.x.clamp(0.0, 1.0);
        let y0 = local.y.clamp(0.0, 1.0);
        let x1 = (local.x + local.w).clamp(0.0, 1.0);
        let y1 = (local.y + local.h).clamp(0.0, 1.0);
        if x1 > x0 && y1 > y0 {
            zone.faces.push(Rect {
                x: x0,
                y: y0,
                w: x1 - x0,
                h: y1 - y0,
            });
        }
    };
    if asset.kind == AssetKind::Image {
        // Every face is there all the time. Zooms and slow moves go straight from one end to the other.
        let zooms = clip.zooms.iter().flat_map(|z| {
            let ease = z.ease.clamp(0.0, z.duration * 0.5);
            [0.0, ease, z.duration - ease, z.duration].map(|edge| item.start + z.at + edge)
        });
        let keys = item.motion.iter().flat_map(|m| &m.keys);
        let keys = keys.map(|key| item.start + key.time(item.duration));
        for t in zooms.chain(keys).filter(|t| *t > from && *t < to) {
            faces.iter().for_each(|face| probe(t, Some(face)));
        }
        for t in [from, to.next_down()] {
            faces.iter().for_each(|face| probe(t, Some(face)));
        }
        return;
    }
    probe(from, nearest(faces, source(from)));
    probe(to.next_down(), nearest(faces, source(to.next_down())));
    for key in item.motion.iter().flat_map(|m| &m.keys) {
        let t = item.start + key.time(item.duration);
        if t > from && t < to {
            probe(t, nearest(faces, source(t)));
        }
    }
    for z in &clip.zooms {
        let ease = z.ease.clamp(0.0, z.duration * 0.5);
        for edge in [0.0, ease, z.duration - ease, z.duration] {
            let t = item.start + z.at + edge;
            for t in [t - 1e-8, t] {
                if t > from && t < to {
                    probe(t, nearest(faces, source(t)));
                }
            }
        }
    }
    let first = faces.partition_point(|s| s.t < source(from) - HOLD);
    for (offset, s) in faces[first..]
        .iter()
        .enumerate()
        .take_while(|(_, s)| s.t <= source(to) + HOLD)
    {
        let at = |time: f64| item.start + (time - clip.src_in) / clip.speed;
        let t = at(s.t);
        if (from..to).contains(&t) {
            probe(t, Some(s));
        }
        if let Some(next) = faces.get(first + offset + 1) {
            let mid = (s.t + next.t) * 0.5;
            let t = at(mid);
            if (from..to).contains(&t) {
                if next.t - s.t <= 2.0 * HOLD {
                    probe(t, Some(s));
                    probe(t, Some(next));
                } else {
                    probe(t, None);
                }
            }
        }
    }
}

/// The time of a caption page, where its letters are to be, and whether it has no place at all.
struct Wanted {
    time: (f64, f64),
    bounds: Rect,
    hidden: bool,
}

/// Keep the existing camera move if a vertical pan is enough. Next try gentler punch-ins where the
/// captions meet the face; for a caption without any place the final option is a steady crop with
/// the lowest scale that makes room. The face stays as far inside the picture as it was: a caption
/// without a place is better than a mouth off the screen.
fn reframe(project: &Project, item: &Item, clip: &Clip, pages: &[&Wanted]) -> Option<Clip> {
    let mut zone = Zone::default();
    let mut blocked = |candidate: &Clip, page: &Wanted| {
        zone.faces.clear();
        zone.lost = 0.0;
        sample_clip_faces(project, item, candidate, page.time, &mut zone);
        (
            zone.faces.iter().any(|&face| touches(page.bounds, face)),
            zone.lost,
        )
    };
    let original: Vec<_> = pages.iter().map(|p| blocked(clip, p)).collect();
    let mut best_count = original.iter().filter(|(collision, _)| *collision).count();
    if best_count == 0 {
        return None;
    }
    let meets: Vec<bool> = (clip.zooms.iter())
        .map(|zoom| {
            let (from, to) = (item.start + zoom.at, item.start + zoom.at + zoom.duration);
            let during = |page: &Wanted| page.time.0 < to && page.time.1 > from;
            (pages.iter().zip(&original)).any(|(page, (collides, _))| *collides && during(page))
        })
        .collect();
    let toward_lower_slot = pages[0].bounds.y + pages[0].bounds.h / 2.0 >= 0.5;
    let direction = if toward_lower_slot { 1.0 } else { -1.0 };
    let mut best = None;
    let mut trial = clip.clone();
    // Up to a scale of 1.3; closer, nobody would frame a speaker.
    let variants = if pages.iter().any(|page| page.hidden) {
        10
    } else {
        4
    };
    // ponytail: bounded pan/scale grid for recipe shots, not a subject-tracking optimizer.
    'moves: for variant in 0..variants {
        for step in 0..=40 {
            if variant == 0 && step == 0 {
                continue;
            }
            let offset = (step + 1) / 2;
            let dy = direction
                * if step % 2 == 0 {
                    -(offset as f32)
                } else {
                    offset as f32
                }
                * 0.05;
            fn moved(mut p: Point, dy: f32) -> Point {
                p.y = (p.y + dy).clamp(0.0, 1.0);
                p
            }
            trial.clone_from(clip);
            trial.focus = Some(moved(clip.focus.unwrap_or(Point::CENTER), dy));
            if variant < 4 {
                let punch = [1.0, 0.5, 0.25, 0.0][variant];
                for (zoom, &meets) in trial.zooms.iter_mut().zip(&meets) {
                    zoom.focus = zoom.focus.map(|p| moved(p, dy));
                    if meets {
                        zoom.scale = 1.0 + (zoom.scale - 1.0) * punch;
                    }
                }
                if let Some(kb) = &mut trial.ken_burns {
                    kb.from_focus = kb.from_focus.map(|p| moved(p, dy));
                    kb.to_focus = kb.to_focus.map(|p| moved(p, dy));
                }
            } else {
                trial.ken_burns = None;
                trial.zooms.clear();
                trial.zooms.push(Zoom {
                    at: 0.0,
                    duration: item.duration,
                    scale: 1.0 + (variant - 3) as f32 * 0.05,
                    focus: None,
                    ease: 0.0,
                });
            }
            let mut count = 0;
            for (&page, &(was_blocked, was_lost)) in pages.iter().zip(&original) {
                let (collides, lost) = blocked(&trial, page);
                if (collides && !was_blocked) || lost > was_lost + 0.02 {
                    count = best_count;
                    break;
                }
                count += usize::from(collides);
            }
            if count < best_count {
                best_count = count;
                best = Some(trial.clone());
                if count == 0 {
                    break 'moves;
                }
            }
        }
    }
    best
}

struct DraftPage<'a> {
    id: &'a str,
    words: &'a [Word],
    start: f64,
    end: f64,
    units: Vec<CaptionUnit>,
    zone: Zone,
    /// Texts, those of them that stay for longer, and stickers and pictures in a corner.
    obstacles: Vec<Rect>,
    lasting: Vec<Rect>,
    pictures: Vec<Rect>,
    /// How far they stay apart from texts.
    apart: f32,
    /// Font size in canvas pixels.
    size: f32,
    /// What the room around the letters takes over and under them, in their sizes, once a page has
    /// so little room that only the letters count.
    trim: (f32, f32),
    /// It may lie on people in pictures, since there is no room beside them.
    lenient: bool,
}

impl DraftPage<'_> {
    fn bounds(&self, frame: Frame, anchor: f32) -> Rect {
        let Frame { mode, canvas, pop } = frame;
        let bounds = self
            .units
            .iter()
            .map(|unit| {
                let g = unit.layout.geometry;
                let at = caption_position(mode, anchor, g, canvas);
                layer_box(
                    g.width,
                    g.height,
                    canvas.width,
                    canvas.height,
                    at,
                    None,
                    pop,
                )
            })
            .reduce(union)
            .expect("each caption page has at least one layout");
        let (left, right) = (bounds.x.max(0.0), (bounds.x + bounds.w).min(1.0));
        let (over, under) = self.trim;
        let em = self.size * pop / canvas.height as f32;
        Rect {
            x: left,
            y: bounds.y + over * em,
            w: right - left,
            h: bounds.h - (over + under) * em,
        }
    }

    fn blocked(&self, bounds: Rect) -> bool {
        let others = if self.lenient {
            &[][..]
        } else {
            &self.zone.others
        };
        self.zone
            .faces
            .iter()
            .chain(&self.pictures)
            .chain(others)
            .any(|r| touches(bounds, *r))
            || self.texts().any(|r| touches(bounds, r))
    }

    /// The texts on screen, with the room around them.
    fn texts(&self) -> impl Iterator<Item = Rect> {
        self.obstacles.iter().map(|r| Rect {
            y: r.y - self.apart,
            h: r.h + 2.0 * self.apart,
            ..*r
        })
    }

    /// How much of the people in pictures the page covers there.
    fn covers(&self, bounds: Rect) -> f32 {
        let others = self.zone.others.iter();
        others
            .map(|&face| super::clear::overlap(bounds, face))
            .sum()
    }

    fn clear_anchor(&self, frame: Frame, anchor: f32) -> Option<f32> {
        self.clear_where(frame, anchor, |_| true)
    }

    /// The nearest clear height to `anchor` of those that `good` allows.
    fn clear_where(&self, frame: Frame, anchor: f32, good: impl Fn(f32) -> bool) -> Option<f32> {
        let safe = safe_area(frame.canvas);
        let bounds = self.bounds(frame, anchor);
        if !self.blocked(bounds) && self.covers(bounds) == 0.0 {
            return Some(anchor);
        }
        let above = anchor - bounds.y;
        let below = bounds.y + bounds.h - anchor;
        let upper = safe.y + above;
        let lower = (safe.y + safe.h - below).max(upper);
        // A nearest clear position touches a safe-area or obstacle edge. Leave one pixel
        // beyond GAP so rounding cannot turn that edge into a collision.
        let gap = GAP + 1.0 / frame.canvas.height as f32;
        // ponytail: quadratic in this page's obstacles; merge intervals if dense tracks need it.
        [upper, lower]
            .into_iter()
            .chain(
                (self.zone.faces.iter())
                    .chain(&self.pictures)
                    .chain(&self.zone.others)
                    .copied()
                    .chain(self.texts())
                    .flat_map(|r| [r.y - gap - below, r.y + r.h + gap + above]),
            )
            .map(|y| y.clamp(upper, lower))
            .filter(|&y| good(y) && !self.blocked(self.bounds(frame, y)))
            .min_by(|&a, &b| {
                let bad = |y: f32| self.covers(self.bounds(frame, y)) * 100.0 + (y - anchor).abs();
                bad(a).total_cmp(&bad(b))
            })
    }
}

fn side(y: f32) -> Slot {
    if y < 0.5 { Slot::Upper } else { Slot::Lower }
}

/// Where a sticker or a picture in a corner is.
fn small_picture(item: &Item) -> Option<Rect> {
    let small = |frame: &Rect| frame.w <= SMALL_PICTURE.0 && frame.h <= SMALL_PICTURE.1;
    item.clip()?.frame.filter(small)
}

/// The same for all of them between two seconds.
fn small_pictures(project: &Project, (a, b): (f64, f64)) -> Vec<Rect> {
    (project.tracks.iter())
        .filter(|track| track.kind == TrackKind::Overlay && !track.hidden)
        .flat_map(|track| &track.items)
        .filter(|item| item.start < b - BRIEF && item.end() > a + BRIEF)
        .filter_map(small_picture)
        .collect()
}

/// The one height for all pages that are there together with a title or a small picture, by their
/// number, where one of them has to leave `anchor` for it. Else they would jump under, over and
/// beside it.
fn beside_titles(
    project: &Project,
    drafts: &mut [DraftPage],
    frame: Frame,
    anchor: f32,
) -> HashMap<usize, f32> {
    let mut shared = HashMap::new();
    let titles = (project.tracks.iter())
        .filter(|t| matches!(t.kind, TrackKind::Text | TrackKind::Overlay) && !t.hidden)
        .flat_map(|track| &track.items)
        .filter(|item| match &item.body {
            ItemBody::Text(text) => !text.text.trim().is_empty(),
            _ => small_picture(item).is_some(),
        });
    for title in titles {
        let with =
            |page: &DraftPage| page.start < title.end() - BRIEF && page.end > title.start + BRIEF;
        let pages: Vec<usize> = (0..drafts.len())
            .filter(|&i| with(&drafts[i]) && !shared.contains_key(&i))
            .collect();
        // Not a face, which goes on after the title.
        let on_it = |&i: &usize| {
            let bounds = drafts[i].bounds(frame, anchor);
            let pictures = drafts[i].pictures.iter().copied();
            drafts[i]
                .texts()
                .chain(pictures)
                .any(|r| touches(bounds, r))
        };
        if pages.len() < 2 || !pages.iter().any(on_it) {
            continue;
        }
        for &i in &pages {
            drafts[i].apart = TEXT_GAP;
        }
        let blocked = |y: f32| {
            let on = |&&i: &&usize| drafts[i].blocked(drafts[i].bounds(frame, y));
            pages.iter().filter(on).count()
        };
        let free = (pages.iter()).filter_map(|&i| drafts[i].clear_anchor(frame, anchor));
        let best = free
            .map(|y| (blocked(y), (y - anchor).abs(), y))
            .min_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
        if let Some((_, _, y)) = best.filter(|best| best.0 < pages.len()) {
            shared.extend(pages.iter().map(|&i| (i, y)));
        }
        for &i in &pages {
            drafts[i].apart = 0.0;
        }
    }
    shared
}

/// What the box of a page depends on besides its words.
#[derive(Clone, Copy)]
struct Frame<'a> {
    mode: CaptionMode,
    canvas: &'a Canvas,
    pop: f32,
}

fn keyed_text_boxes(
    item: &Item,
    frame: Rect,
    canvas: (u32, u32),
    (a, b): (f64, f64),
    fps: f64,
    f: &mut dyn FnMut(Rect),
) {
    let Some(motion) = &item.motion else {
        return;
    };
    let a = a.max(item.start);
    let b = b.min(item.end()).max(a);
    let absolute = |key: &crate::project::Key| item.start + key.time(item.duration);
    // A held pose needs only one box before the first key or after the last key.
    let start = motion
        .keys
        .first()
        .map_or(a, |key| absolute(key).clamp(a, b));
    let end = motion
        .keys
        .last()
        .map_or(a, |key| absolute(key).clamp(start, b));
    let mut previous = None;
    let mut visit = |t| {
        let pose = pose_at(item, t - item.start);
        if pose.opacity > 0.0
            && pose.reveal > 0.0
            && let Some(region) =
                transformed_region(frame, item_transform(frame, canvas, item, pose.into()))
        {
            let rect = normalized(region, canvas);
            if previous != Some(rect) {
                f(rect);
                previous = Some(rect);
            }
        }
    };
    visit(start);
    if end > start {
        for frame_index in (start * fps).ceil() as u64..(end * fps).ceil() as u64 {
            visit(frame_index as f64 / fps);
        }
        visit(end);
    }
}

impl Graphics {
    /// Calls `f` with the text boxes to avoid between timeline seconds `a` and `b`.
    /// Legacy animations use a padded box; keyed items use their transformed screen bounds.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn text_boxes(
        &mut self,
        project: &Project,
        a: f64,
        b: f64,
        safe: Rect,
        w: u32,
        h: u32,
        f: &mut dyn FnMut(Rect),
    ) {
        for track in &project.tracks {
            if track.hidden || !matches!(track.kind, TrackKind::Text | TrackKind::Overlay) {
                continue;
            }
            for item in &track.items {
                let ItemBody::Text(text) = &item.body else {
                    continue;
                };
                if item.start >= b || item.end() <= a {
                    continue;
                }
                if text.preset == TextPreset::Meter {
                    let bounds = super::meter_box(text, safe);
                    if item.motion.is_some() {
                        let frame = Rect {
                            x: bounds.x * w as f32,
                            y: bounds.y * h as f32,
                            w: bounds.w * w as f32,
                            h: bounds.h * h as f32,
                        };
                        keyed_text_boxes(item, frame, (w, h), (a, b), project.canvas.fps, f);
                    } else {
                        f(bounds);
                    }
                    continue;
                }
                if text.text.trim().is_empty() {
                    continue;
                }
                let defaults = Preset::for_kind(text.preset, safe);
                let Some(layer) = self.text_layer(item, text, &defaults, safe, w, h, Dress::Own)
                else {
                    continue;
                };
                let (position, bounds) = text_place(text, &defaults, safe);
                if item.motion.is_some() {
                    let (frame, _) =
                        layer_frame((layer.width, layer.height), (w, h), position, bounds, 1.0);
                    keyed_text_boxes(item, frame, (w, h), (a, b), project.canvas.fps, f);
                    continue;
                }
                let anims = if text.preset == TextPreset::Plain {
                    [Anim::None; 2]
                } else {
                    [text.anim_in, text.anim_out]
                };
                let mut peak = 1.0f32;
                if anims.contains(&Anim::Pop) {
                    peak = pop_peak();
                }
                if anims.contains(&Anim::ZoomOut) {
                    peak = peak.max(1.4);
                }
                if text.anim_loop == LoopAnim::Pulse {
                    peak = peak.max(1.12);
                }
                if text.preset == TextPreset::Kinetic {
                    peak = peak.max(1.28);
                }
                let mut r = layer_box(layer.width, layer.height, w, h, position, bounds, peak);
                // Slides travel up to 0.08 of the width and 0.055 of the height; lower thirds
                // enter from the left, up to 0.24 of the width.
                let slide = anims.iter().any(|a| {
                    matches!(
                        a,
                        Anim::SlideUp | Anim::SlideDown | Anim::SlideLeft | Anim::SlideRight
                    )
                });
                let dx = if text.preset == TextPreset::LowerThird {
                    0.24
                } else if slide {
                    0.08
                } else {
                    0.0
                };
                let dy = if slide { 0.055 } else { 0.0 };
                r = Rect {
                    x: r.x - dx,
                    y: r.y - dy,
                    w: r.w + 2.0 * dx,
                    h: r.h + 2.0 * dy,
                };
                f(r);
            }
        }
    }

    pub(super) fn ensure_caption_plan(&mut self, project: &Project) {
        if self
            .caption_plan
            .input
            .as_ref()
            .is_some_and(|input| input.matches(project))
        {
            return;
        }
        self.caption_generation = self.caption_generation.wrapping_add(1);
        let style = &project.captions;
        let mode = style.mode;
        let canvas = (project.canvas.width, project.canvas.height);
        let (w, h) = canvas;
        let safe = safe_area(&project.canvas);
        let fps = project.canvas.fps;
        let requested = requested_y(style, safe);
        let pop = if mode == CaptionMode::WordPop {
            pop_peak()
        } else {
            1.0
        };
        let mut drafts: Vec<DraftPage> = Vec::new();
        for track in project
            .tracks
            .iter()
            .filter(|t| t.kind == TrackKind::Captions && !t.hidden)
        {
            let mut pages: Vec<_> = track
                .items
                .iter()
                .filter_map(|item| {
                    let ItemBody::Caption(c) = &item.body else {
                        return None;
                    };
                    let (start, end) = page_span(item, &c.words, fps, mode)?;
                    Some((item.id.as_str(), &c.words, start, end))
                })
                .collect();
            pages.sort_by(|a, b| a.2.total_cmp(&b.2));
            for (i, &(id, words, start, end)) in pages.iter().enumerate() {
                let end = pages.get(i + 1).map_or(end, |next| end.min(next.2));
                let mut texts = |a: f64, b: f64| {
                    let mut texts = Vec::new();
                    self.text_boxes(project, a, b, safe, w, h, &mut |r| texts.push(r));
                    texts
                };
                let obstacles = texts(start, end);
                let lasting = match obstacles.is_empty() || end - start <= 3.0 * BRIEF {
                    true => obstacles.clone(),
                    false => texts(start + BRIEF, end - BRIEF),
                };
                let fit = (asked_size(style), false);
                let (own, units) = self.set_page(words, style, &project.canvas, fit);
                drafts.push(DraftPage {
                    id,
                    words,
                    start,
                    end,
                    units,
                    obstacles,
                    lasting,
                    pictures: small_pictures(project, (start, end)),
                    apart: 0.0,
                    size: own,
                    trim: (0.0, 0.0),
                    lenient: false,
                    zone: if project.faces.is_empty() {
                        Zone::default()
                    } else {
                        let mut zone = face_zone(project, (start, end), "");
                        // Nobody minds a line of words on a small face in a crowd.
                        zone.others.retain(|face| face.w >= SMALL_FACE);
                        zone
                    },
                });
            }
        }

        let (above, below) =
            drafts
                .iter()
                .flat_map(|p| &p.units)
                .fold((0.0_f32, 0.0_f32), |(above, below), u| {
                    let g = u.layout.geometry;
                    let height = g.height as f32 * pop;
                    let top = if mode == CaptionMode::Reveal {
                        g.baseline
                    } else {
                        height / 2.0
                    };
                    (
                        above.max(top / h as f32),
                        below.max((height - top) / h as f32),
                    )
                });
        let frame = Frame {
            mode,
            canvas: &project.canvas,
            pop,
        };
        let upper = safe.y + above;
        let lower = (safe.y + safe.h - below).max(upper);
        let home = requested.clamp(upper, lower);
        let places = [
            (Slot::Requested, home),
            (Slot::Lower, lower),
            (Slot::Upper, upper),
        ];
        // Where the user put them is the only place there is.
        let places = &places[..if style.fixed { 1 } else { 3 }];
        let (slot, anchor) = places
            .iter()
            .copied()
            .min_by_key(|&(_, y)| {
                drafts
                    .iter()
                    .filter(|p| p.blocked(p.bounds(frame, y)))
                    .count()
            })
            .unwrap();
        let blocked = |page: &DraftPage| page.blocked(page.bounds(frame, anchor));
        let (slot, anchor) = match !style.fixed && drafts.iter().any(blocked) {
            true => match self.one_height(&mut drafts, frame, anchor) {
                y if (y - home).abs() < 0.002 => (Slot::Requested, y),
                y => (side(y), y),
            },
            false => (slot, anchor),
        };

        let shared = match style.fixed {
            true => HashMap::new(),
            false => beside_titles(project, &mut drafts, frame, anchor),
        };

        let pages = drafts
            .into_iter()
            .enumerate()
            .map(|(i, mut page)| {
                let (mut slot, mut anchor) = (slot, anchor);
                if let Some(&y) = shared.get(&i) {
                    (slot, anchor) = (side(y), y);
                }
                if style.fixed {
                    // As near to the place as this page fits, however tall the others are.
                    let bounds = page.bounds(frame, requested);
                    let over = (safe.y - bounds.y).max(0.0);
                    let under = (bounds.y + bounds.h - safe.y - safe.h).max(0.0);
                    anchor = requested + if over > 0.0 { over } else { -under };
                    // The room for the shadow covers nothing, and a sticker had its choice.
                    page.trim = self.trim(&page);
                    page.pictures.clear();
                }
                let mut bounds = page.bounds(frame, anchor);
                let mut kept_off = None;
                if page.blocked(bounds) && !style.fixed {
                    let own = page.size;
                    let by_text = page.texts().any(|text| touches(bounds, text));
                    let (with_title, usual) = (shared.contains_key(&i), anchor);
                    // Beside a title it is as near to the others as this, and else on their side.
                    let near = |y: f32| match with_title {
                        true => (y - usual).abs() < 0.05,
                        false => side(y) == side(usual),
                    };
                    page.apart = TEXT_GAP;
                    let mut fit = page.clear_where(frame, anchor, near);
                    page.apart = 0.0;
                    fit = fit.or_else(|| page.clear_where(frame, anchor, near));
                    if fit.is_none() && page.lasting.len() < page.obstacles.len() {
                        // Rather under a title that is just coming or going than somewhere else.
                        let all = std::mem::replace(&mut page.obstacles, page.lasting.clone());
                        fit = page.clear_where(frame, anchor, near);
                        if fit.is_none() {
                            page.obstacles = all;
                        }
                    }
                    if fit.is_none() {
                        // With the others, on fewer lines, rather than alone at the other side.
                        for part in [1.0, 0.88, 0.77] {
                            self.resize(&mut page, own * part, style, &project.canvas);
                            fit = page.clear_where(frame, anchor, near);
                            if fit.is_some() {
                                break;
                            }
                        }
                        if fit.is_none() || page.size < 0.99 * own {
                            kept_off = Some(bounds).filter(|_| !by_text);
                        }
                    }
                    if fit.is_none() {
                        let usual = (own / h as f32, false);
                        (page.size, page.units) =
                            self.set_page(page.words, style, &project.canvas, usual);
                        page.trim = (0.0, 0.0);
                        page.apart = TEXT_GAP;
                        fit = page.clear_anchor(frame, anchor);
                        page.apart = 0.0;
                        fit = fit.or_else(|| page.clear_anchor(frame, anchor));
                    }
                    if fit.is_none() {
                        // The room for the shadow may lie on a chin, the letters may not.
                        page.trim = self.trim(&page);
                        fit = page.clear_anchor(frame, anchor);
                    }
                    if fit.is_none() && page.lasting.len() < page.obstacles.len() {
                        // Better on a title that is just going than smaller, or not there at all.
                        page.obstacles = std::mem::take(&mut page.lasting);
                        fit = page.clear_anchor(frame, anchor);
                    }
                    if fit.is_none() {
                        self.resize(&mut page, own, style, &project.canvas);
                        fit = page.clear_anchor(frame, anchor);
                    }
                    if fit.is_none() && !page.pictures.is_empty() {
                        // Somewhat smaller beside a sticker, but not a line that nobody can read.
                        for part in [0.85, 0.7, 0.6] {
                            self.resize(&mut page, own * part, style, &project.canvas);
                            fit = fit.or_else(|| page.clear_anchor(frame, anchor));
                            if fit.is_some() {
                                break;
                            }
                        }
                        if fit.is_none() {
                            page.pictures.clear();
                            self.resize(&mut page, own, style, &project.canvas);
                            fit = page.clear_anchor(frame, anchor);
                        }
                    }
                    if fit.is_none() && !page.zone.others.is_empty() {
                        // Nobody has to miss a line for a face in a picture.
                        page.lenient = true;
                        fit = page.clear_anchor(frame, anchor);
                    }
                    let minimum = own.min(MIN_FIT_SIZE * h as f32);
                    if fit.is_none() && minimum < own {
                        self.resize(&mut page, minimum, style, &project.canvas);
                        fit = page.clear_anchor(frame, anchor);
                        let (mut low, mut high) = (minimum, own);
                        // Keep the largest clear size, within one canvas pixel.
                        while fit.is_some() && high - low > 1.0 {
                            let trial = (low + high) / 2.0;
                            self.resize(&mut page, trial, style, &project.canvas);
                            if let Some(y) = page.clear_anchor(frame, anchor) {
                                low = trial;
                                fit = Some(y);
                            } else {
                                high = trial;
                            }
                        }
                        let size = if fit.is_some() { low } else { own };
                        self.resize(&mut page, size, style, &project.canvas);
                    }
                    if let Some(y) = fit {
                        (slot, anchor) = (side(y), y);
                    } else {
                        page.trim = (0.0, 0.0);
                    }
                    bounds = page.bounds(frame, anchor);
                }
                let covers = page.lenient && page.covers(bounds) > 0.0;
                let face = if covers || page.blocked(bounds) {
                    if covers || style.fixed {
                        FaceFit::Kept
                    } else {
                        FaceFit::Hidden
                    }
                } else if page.zone.seen {
                    if slot == Slot::Requested {
                        FaceFit::Clear
                    } else {
                        FaceFit::Moved
                    }
                } else if page.zone.gaps {
                    FaceFit::Unchecked
                } else {
                    FaceFit::Off
                };
                let placement = CaptionPlacement {
                    item: page.id.to_owned(),
                    start: page.start,
                    end: page.end,
                    requested,
                    bounds,
                    size: page.size / h as f32,
                    slot,
                    clamped: (home - requested).abs() > 0.002,
                    face,
                    face_gaps: page.zone.gaps,
                };
                (
                    page.id.to_owned(),
                    PlannedPage {
                        anchor,
                        kept_off,
                        placement,
                        units: page.units,
                    },
                )
            })
            .collect();
        self.caption_plan = CaptionPlan {
            input: Some(Inputs::new(project)),
            pages,
        };
    }

    /// Sets the words of a page, all in one size, also when they come one by one: the one of `fit`
    /// unless a word is too wide for the picture, or there are more lines than it has room for.
    /// Returns it in canvas pixels. See [`super::wrap::set`].
    fn set_page(
        &mut self,
        words: &[Word],
        style: &CaptionStyle,
        canvas: &Canvas,
        fit: (f32, bool),
    ) -> (f32, Vec<CaptionUnit>) {
        let set = self.set_words(words, style, canvas, fit);
        let mut size = (fit.0 * canvas.height as f32 * set.scale).max(1.0);
        let single = style.mode == CaptionMode::WordPop;
        loop {
            let units: Vec<CaptionUnit> = words
                .chunks(if single { 1 } else { words.len() })
                .map(|words| {
                    let starts = if single { &[][..] } else { &set.starts };
                    let spec = self.caption_spec(words, starts, style, (size, set.width), canvas);
                    let layout = raster::layout(&mut self.fonts, &spec);
                    CaptionUnit { spec, layout }
                })
                .collect();
            let sizes = units.iter().map(|unit| unit.layout.geometry.size);
            let fitted = sizes.fold(size, f32::min);
            if fitted == size {
                return (size, units);
            }
            size = fitted;
        }
    }

    /// The one height at which the letters of the most pages are clear: near to `usual`, or as far as
    /// it goes on the other side, where that is clearly better. Captions that jump over a face with
    /// every zoom disturb more than captions that are a little lower all the time.
    fn one_height(&mut self, drafts: &mut [DraftPage], frame: Frame, usual: f32) -> f32 {
        const STEP: f32 = 0.005;
        // The room for the shadow may lie on a chin, the letters may not.
        for page in drafts.iter_mut() {
            page.trim = self.trim(page);
        }
        let safe = safe_area(frame.canvas);
        let letters: Vec<Rect> = (drafts.iter())
            .map(|page| page.bounds(frame, usual))
            .collect();
        let least = |room: fn(&Rect, Rect) -> f32| {
            let rooms = letters.iter().map(|r| room(r, safe));
            rooms.fold(1.0, f32::min).max(0.0)
        };
        let top = usual - least(|r, safe| r.y - safe.y);
        let bottom = usual + least(|r, safe| safe.y + safe.h - r.y - r.h);
        let hardly = drafts.len() as f32 * 0.05;
        let cost = |y: f32| {
            let on = |(page, r): (&DraftPage, &Rect)| {
                page.blocked(Rect {
                    y: r.y + y - usual,
                    ..*r
                })
            };
            let blocked = drafts.iter().zip(&letters).filter(|&p| on(p)).count() as f32;
            match (side(y) == side(usual), side(y)) {
                (true, _) => blocked + (y - usual).abs(),
                (false, Slot::Upper) => blocked + hardly + (y - top).abs(),
                (false, _) => blocked + hardly + (y - bottom).abs(),
            }
        };
        let steps = ((bottom - top) / STEP) as usize;
        (0..=steps)
            .map(|i| top + i as f32 * STEP)
            .chain([usual, bottom])
            .map(|y| (cost(y), y))
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map_or(usual, |(_, y)| y)
    }

    /// Sets a page anew in letters of `size` canvas pixels, on as few lines as it can.
    fn resize(&mut self, page: &mut DraftPage, size: f32, style: &CaptionStyle, canvas: &Canvas) {
        let fit = (size / canvas.height as f32, true);
        (page.size, page.units) = self.set_page(page.words, style, canvas, fit);
        if page.trim != (0.0, 0.0) {
            page.trim = self.trim(page);
        }
    }

    /// The empty rows over and under the letters of a page, in their sizes.
    fn trim(&mut self, page: &DraftPage) -> (f32, f32) {
        if page.units.iter().any(|unit| unit.spec.background.is_some()) {
            return (0.0, 0.0);
        }
        let insets = page.units.iter().map(|unit| {
            let (spec, layout) = (&unit.spec, &unit.layout);
            let (over, under) = raster::inset(&mut self.fonts, &mut self.swash, spec, layout);
            let size = layout.geometry.size;
            (over / size, under / size)
        });
        insets
            .reduce(|a, b| (a.0.min(b.0), a.1.min(b.1)))
            .unwrap_or_default()
    }

    /// Every caption page as drawn, in time order. Pages are not drawn at all while captions
    /// are off.
    pub fn caption_placements(&mut self, project: &Project) -> Vec<CaptionPlacement> {
        let mut pages: Vec<_> = self.caption_placements_iter(project).cloned().collect();
        pages.sort_by(|a, b| {
            a.start
                .total_cmp(&b.start)
                .then_with(|| a.item.cmp(&b.item))
        });
        pages
    }

    /// Placements from the cached plan, in no particular order.
    pub fn caption_placements_iter<'a>(
        &'a mut self,
        project: &Project,
    ) -> impl Iterator<Item = &'a CaptionPlacement> + 'a {
        let enabled = project.captions.mode != CaptionMode::Off;
        if enabled {
            self.ensure_caption_plan(project);
        }
        self.caption_plan
            .pages
            .values()
            .filter(move |_| enabled)
            .map(|p| &p.placement)
    }

    /// Edits to the speaker's crop for captions without a place, and when they are to be `steady`,
    /// for those that a zoom keeps from the height of the others. No change to the caption position
    /// or timings.
    pub(crate) fn caption_reframes(&mut self, project: &Project, steady: bool) -> Vec<Op> {
        if project.faces.is_empty()
            || project.main().hidden
            || project.captions.mode == CaptionMode::Off
        {
            return Vec::new();
        }
        self.ensure_caption_plan(project);
        let crowded = |page: &PlannedPage| {
            page.placement.face == FaceFit::Hidden || steady && page.kept_off.is_some()
        };
        let planned = self.caption_plan.pages.values();
        let mut pages: Vec<(Wanted, bool)> = planned
            .map(|page| {
                let placed = &page.placement;
                let wanted = Wanted {
                    time: (placed.start, placed.end),
                    bounds: page.kept_off.filter(|_| steady).unwrap_or(placed.bounds),
                    hidden: placed.face == FaceFit::Hidden,
                };
                (wanted, crowded(page))
            })
            .collect();
        if !pages.iter().any(|(_, crowded)| *crowded) {
            return Vec::new();
        }
        pages.sort_by(|a, b| a.0.time.0.total_cmp(&b.0.time.0));
        project.main().items.iter().filter_map(|item| {
            let clip = item.clip()?;
            if !project.faces.contains_key(&clip.asset) {
                return None;
            }
            let during = pages.iter().filter(|(p, _)| p.time.0 < item.end() && item.start < p.time.1);
            if !during.clone().any(|(_, crowded)| *crowded) {
                return None;
            }
            let during: Vec<&Wanted> = during.map(|(page, _)| page).collect();
            let candidate = reframe(project, item, clip, &during)?;
            Some(Op::Patch {
                item: item.id.clone(),
                patch: serde_json::json!({
                    "focus": candidate.focus, "ken_burns": candidate.ken_burns, "zooms": candidate.zooms,
                }),
            })
        }).collect()
    }

    /// The caption page on screen at timeline second `t`, laid out as `draw` lays it out.
    pub fn caption_placement_at(&mut self, project: &Project, t: f64) -> Option<CaptionPlacement> {
        if project.captions.mode == CaptionMode::Off {
            return None;
        }
        self.ensure_caption_plan(project);
        for track in &project.tracks {
            if track.kind != TrackKind::Captions || track.hidden {
                continue;
            }
            if let Some((item, _)) =
                active_caption(&track.items, t, project.canvas.fps, project.captions.mode)
            {
                return self
                    .caption_plan
                    .pages
                    .get(&item.id)
                    .map(|p| p.placement.clone());
            }
        }
        None
    }
}

/// Whether nobody sees `pages` jump: all that are drawn have one height, and only a page with a
/// title makes room for it.
pub(crate) fn in_one_place(pages: &[CaptionPlacement]) -> bool {
    let middles = || {
        let drawn = pages.iter().filter(|page| page.face != FaceFit::Hidden);
        drawn.map(|page| page.bounds.y + page.bounds.h / 2.0)
    };
    let (top, bottom) = (middles().fold(1.0, f32::min), middles().fold(0.0, f32::max));
    bottom - top < 0.05
}

/// The size captions are set in when their words fit, as a fraction of the canvas height.
pub(crate) fn asked_size(style: &CaptionStyle) -> f32 {
    let size = fraction(style.size, 0.033);
    if style.mode == CaptionMode::Subtitle {
        size * 0.72
    } else {
        size
    }
}

impl CaptionPlacement {
    /// Whether the page is drawn smaller than `style` asks for.
    pub fn smaller(&self, style: &CaptionStyle) -> bool {
        self.size < asked_size(style) * 0.995
    }
}

impl CaptionReport {
    /// In plain words, where more pages than in `before` came out other than the style asks for.
    fn notes(&self, before: &CaptionReport) -> Vec<String> {
        let of = |n: usize| {
            let verb = if n == 1 { "is" } else { "are" };
            format!("{n} of {} caption pages {verb}", self.pages)
        };
        let mut notes = Vec::new();
        if self.smaller > before.smaller {
            notes.push(format!(
                "{} smaller than size {:.3}, because a word is too long for it or a face leaves less room.",
                of(self.smaller),
                self.size
            ));
        }
        if self.moved > before.moved {
            notes.push(format!(
                "{} moved to stay off a face or other text.",
                of(self.moved)
            ));
        }
        if self.hidden > before.hidden {
            let first = (self.examples.iter())
                .find(|page| page.face == FaceFit::Hidden)
                .map_or(String::new(), |page| {
                    format!(" ({} at {:.1} s)", page.item, page.start)
                });
            notes.push(format!(
                "{} hidden{first}: every place would cover a face or other text. Make the captions smaller, reframe the shot, or move the text.",
                of(self.hidden)
            ));
        }
        notes
    }
}

/// The report on `after`, and what it means in plain words, when an edit gave the captions a new
/// look or made more of their pages smaller, moved or hidden. `None` when they only went along.
pub fn caption_news(
    graphics: &mut Graphics,
    before: &Project,
    after: &Project,
    limit: usize,
) -> Option<(CaptionReport, Vec<String>)> {
    if Inputs::new(before).matches(after) {
        return None;
    }
    let mut old = caption_report(graphics, before, 0);
    let new = caption_report(graphics, after, limit);
    let look = before.captions != after.captions && new.pages > 0;
    if look && new.size != old.size {
        old.smaller = 0;
    }
    let mut notes = new.notes(&old);
    if look && notes.is_empty() {
        notes.push(format!(
            "All {} caption pages are drawn at size {:.3}.",
            new.pages, new.size
        ));
    }
    (!notes.is_empty()).then_some((new, notes))
}

/// Counts over every caption page and the `limit` pages that most need a look.
pub fn caption_report(graphics: &mut Graphics, project: &Project, limit: usize) -> CaptionReport {
    let placements = graphics.caption_placements(project);
    let count = |f: &dyn Fn(&CaptionPlacement) -> bool| placements.iter().filter(|p| f(p)).count();
    let rank = |p: &CaptionPlacement| match p.face {
        FaceFit::Hidden => 5,
        _ if p.smaller(&project.captions) => 4,
        FaceFit::Unchecked | FaceFit::Off => 3,
        _ if p.slot != Slot::Requested => 2,
        _ => u8::from(p.clamped),
    };
    let mut examples: Vec<CaptionPlacement> =
        placements.iter().filter(|p| rank(p) > 0).cloned().collect();
    examples.sort_by_key(|p| std::cmp::Reverse(rank(p)));
    examples.truncate(limit);
    CaptionReport {
        requested: requested_y(&project.captions, safe_area(&project.canvas)),
        size: asked_size(&project.captions),
        pages: placements.len(),
        smaller: count(&|p| p.smaller(&project.captions)),
        clamped: count(&|p| p.clamped),
        moved: count(&|p| p.slot != Slot::Requested),
        hidden: count(&|p| p.face == FaceFit::Hidden),
        unchecked: count(&|p| matches!(p.face, FaceFit::Unchecked | FaceFit::Off)),
        gaps: count(&|p| p.face_gaps),
        examples,
    }
}
