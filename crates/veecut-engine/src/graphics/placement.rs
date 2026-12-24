//! Prefer one caption slot across the edit, clear of detected faces and on-screen text.
//! Otherwise move the obstructed page to a free band, then fit its size if needed.
//! Missing detections are unchecked, not clear.

use std::collections::{BTreeMap, HashMap};

use serde::Serialize;

use super::raster::{self, Layout, Spec};
use super::timing::{active_caption, page_span, pop_peak};
use super::{
    Graphics, Preset, caption_position, fraction, item_transform, layer_box, layer_frame,
    normalized, requested_y, safe_area, text_place, transformed_region,
};
use crate::ops::Op;
use crate::project::{
    Anim, Asset, AssetKind, Canvas, CaptionMode, CaptionStyle, Clip, FaceSample, Item, ItemBody,
    LoopAnim, Point, Project, Rect, TextPreset, Track, TrackKind, Zoom,
};
use crate::render::canvas_rect;
use crate::render::layer::affine;
use crate::render::math::pose_at;

/// A face detection speaks for this many source seconds on each side of it.
const HOLD: f64 = 1.0;
/// Clear space kept between a caption box and the zone, as a fraction of the canvas height.
const GAP: f32 = 0.006;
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
    /// It lies on a face or other text, where the user put the captions (`captions.fixed`).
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
    pub(super) placement: CaptionPlacement,
    pub(super) units: Vec<CaptionUnit>,
}

pub(super) struct CaptionUnit {
    pub(super) spec: Spec,
    pub(super) layout: Layout,
}

#[derive(Default)]
struct Zone {
    faces: Vec<Rect>,
    seen: bool,
    gaps: bool,
    center_outside: bool,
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

/// Face samples on the canvas during this page, using the picture's crop, focus and zoom.
fn face_zone(project: &Project, a: f64, b: f64) -> Zone {
    let mut zone = Zone::default();
    if project.main().hidden {
        return zone;
    }
    for item in &project.main().items {
        if let Some(clip) = item.clip() {
            sample_clip_faces(project, item, clip, (a, b), &mut zone);
        }
    }
    zone
}

/// Where detected faces are on the canvas between timeline seconds `a` and `b`. Empty when no face
/// data covers that stretch, which is not the same as no face.
pub(crate) fn faces_between(project: &Project, a: f64, b: f64) -> Vec<Rect> {
    face_zone(project, a, b).faces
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
    if asset.kind != AssetKind::Video || asset.width == 0 || asset.height == 0 {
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
        zone.center_outside |= !(0.0..=1.0).contains(&(local.y + local.h / 2.0));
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

/// Keep the existing camera move if a vertical pan is enough. Next try gentler punch-ins;
/// the final option is a steady crop with the lowest scale that makes room.
fn reframe(
    project: &Project,
    item: &Item,
    clip: &Clip,
    pages: &[&CaptionPlacement],
) -> Option<Clip> {
    let mut zone = Zone::default();
    let mut blocked = |candidate: &Clip, page: &CaptionPlacement| {
        zone.faces.clear();
        zone.center_outside = false;
        sample_clip_faces(project, item, candidate, (page.start, page.end), &mut zone);
        (
            zone.faces.iter().any(|&face| touches(page.bounds, face)),
            zone.center_outside,
        )
    };
    let original: Vec<_> = pages.iter().map(|p| blocked(clip, p)).collect();
    let mut best_count = original.iter().filter(|(collision, _)| *collision).count();
    if best_count == 0 {
        return None;
    }
    let toward_lower_slot = pages[0].bounds.y + pages[0].bounds.h / 2.0 >= 0.5;
    let direction = if toward_lower_slot { 1.0 } else { -1.0 };
    let mut best = None;
    let mut trial = clip.clone();
    // ponytail: bounded pan/scale grid for recipe shots, not a subject-tracking optimizer.
    // Keep the speaker in frame; an extreme crop that loses them is not a fix.
    'moves: for variant in 0..=63 {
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
                for zoom in &mut trial.zooms {
                    zoom.focus = zoom.focus.map(|p| moved(p, dy));
                    zoom.scale = 1.0 + (zoom.scale - 1.0) * punch;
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
                    scale: (1.0 + (variant - 3) as f32 * 0.05).min(4.0),
                    focus: None,
                    ease: 0.0,
                });
            }
            let mut count = 0;
            for (&page, &(was_blocked, was_outside)) in pages.iter().zip(&original) {
                let (collides, outside) = blocked(&trial, page);
                if (collides && !was_blocked) || (outside && !was_outside) {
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
    start: f64,
    end: f64,
    units: Vec<CaptionUnit>,
    zone: Zone,
    obstacles: Vec<Rect>,
    /// Font size in canvas pixels.
    size: f32,
}

impl DraftPage<'_> {
    fn bounds(&self, mode: CaptionMode, anchor: f32, safe: Rect, w: u32, h: u32, pop: f32) -> Rect {
        self.units
            .iter()
            .map(|unit| {
                let g = unit.layout.geometry;
                layer_box(
                    g.width,
                    g.height,
                    w,
                    h,
                    caption_position(mode, anchor, g, safe, h),
                    Some(safe),
                    pop,
                )
            })
            .reduce(union)
            .expect("each caption page has at least one layout")
    }

    fn blocked(&self, bounds: Rect) -> bool {
        self.zone
            .faces
            .iter()
            .chain(&self.obstacles)
            .any(|r| touches(bounds, *r))
    }

    fn resize(&mut self, fonts: &mut cosmic_text::FontSystem, size: f32) {
        self.size = size;
        for unit in &mut self.units {
            if unit.layout.geometry.size != size {
                unit.spec.size = size;
                unit.layout = raster::layout(fonts, &unit.spec);
            }
        }
    }

    fn clear_anchor(
        &self,
        mode: CaptionMode,
        anchor: f32,
        safe: Rect,
        w: u32,
        h: u32,
        pop: f32,
    ) -> Option<f32> {
        let bounds = self.bounds(mode, anchor, safe, w, h, pop);
        if !self.blocked(bounds) {
            return Some(anchor);
        }
        let above = anchor - bounds.y;
        let below = bounds.y + bounds.h - anchor;
        let upper = safe.y + above;
        let lower = (safe.y + safe.h - below).max(upper);
        // A nearest clear position touches a safe-area or obstacle edge. Leave one pixel
        // beyond GAP so rounding cannot turn that edge into a collision.
        let gap = GAP + 1.0 / h as f32;
        // ponytail: quadratic in this page's obstacles; merge intervals if dense tracks need it.
        [upper, lower]
            .into_iter()
            .chain(
                self.zone
                    .faces
                    .iter()
                    .chain(&self.obstacles)
                    .flat_map(|r| [r.y - gap - below, r.y + r.h + gap + above]),
            )
            .map(|y| y.clamp(upper, lower))
            .filter(|&y| !self.blocked(self.bounds(mode, y, safe, w, h, pop)))
            .min_by(|a, b| (a - anchor).abs().total_cmp(&(b - anchor).abs()))
    }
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
                let Some(layer) = self.text_layer(item, text, &defaults, safe, w, h, false) else {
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
        let size = (asked_size(style) * h as f32).max(1.0);
        let pop = if mode == CaptionMode::WordPop {
            pop_peak()
        } else {
            1.0
        };
        let mut drafts = Vec::new();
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
                let mut obstacles = Vec::new();
                self.text_boxes(project, start, end, safe, w, h, &mut |r| obstacles.push(r));
                let units = if mode == CaptionMode::WordPop {
                    words.chunks(1)
                } else {
                    words.chunks(words.len())
                };
                let units = units
                    .map(|words| {
                        let spec = self.caption_spec(words, style, size, safe, canvas);
                        let layout = raster::layout(&mut self.fonts, &spec);
                        CaptionUnit { spec, layout }
                    })
                    .collect();
                drafts.push(DraftPage {
                    id,
                    start,
                    end,
                    units,
                    obstacles,
                    size,
                    zone: if project.faces.is_empty() {
                        Zone::default()
                    } else {
                        face_zone(project, start, end)
                    },
                });
            }
        }

        // Pages wrap. One with a word that is wider than the canvas, or with more lines than it
        // has room for, gets smaller, by itself and as a whole.
        for page in &mut drafts {
            page.size = (page.units.iter())
                .map(|unit| unit.layout.geometry.size)
                .fold(size, f32::min);
            let fitted = page.size;
            page.resize(&mut self.fonts, fitted);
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
                    .filter(|p| p.blocked(p.bounds(mode, y, safe, w, h, pop)))
                    .count()
            })
            .unwrap();

        let pages = drafts
            .into_iter()
            .map(|mut page| {
                let (mut slot, mut anchor) = (slot, anchor);
                let mut bounds = page.bounds(mode, anchor, safe, w, h, pop);
                if page.blocked(bounds) && !style.fixed {
                    let mut fit = page.clear_anchor(mode, anchor, safe, w, h, pop);
                    let own = page.size;
                    let minimum = own.min(MIN_FIT_SIZE * h as f32);
                    if fit.is_none() && minimum < own {
                        page.resize(&mut self.fonts, minimum);
                        fit = page.clear_anchor(mode, anchor, safe, w, h, pop);
                        let (mut low, mut high) = (minimum, own);
                        // Keep the largest clear size, within one canvas pixel.
                        while fit.is_some() && high - low > 1.0 {
                            let trial = (low + high) / 2.0;
                            page.resize(&mut self.fonts, trial);
                            if let Some(y) = page.clear_anchor(mode, anchor, safe, w, h, pop) {
                                low = trial;
                                fit = Some(y);
                            } else {
                                high = trial;
                            }
                        }
                        page.resize(&mut self.fonts, if fit.is_some() { low } else { own });
                    }
                    if let Some(y) = fit {
                        anchor = y;
                        slot = if y < 0.5 { Slot::Upper } else { Slot::Lower };
                    }
                    bounds = page.bounds(mode, anchor, safe, w, h, pop);
                }
                let face = if page.blocked(bounds) {
                    if style.fixed {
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

    /// Recipe-only edits to the speaker's crop. No change to the caption position or timings.
    pub(crate) fn caption_reframes(&mut self, project: &Project) -> Vec<Op> {
        if project.faces.is_empty() || project.main().hidden {
            return Vec::new();
        }
        let pages = self.caption_placements(project);
        if !pages.iter().any(|p| p.face == FaceFit::Hidden) {
            return Vec::new();
        }
        project.main().items.iter().filter_map(|item| {
            let clip = item.clip()?;
            if !project.faces.contains_key(&clip.asset) {
                return None;
            }
            let during: Vec<_> = pages.iter().filter(|p| p.start < item.end() && item.start < p.end).collect();
            if !during.iter().any(|p| p.face == FaceFit::Hidden) {
                return None;
            }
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

/// The size captions are set in when their words fit, as a fraction of the canvas height.
fn asked_size(style: &CaptionStyle) -> f32 {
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
