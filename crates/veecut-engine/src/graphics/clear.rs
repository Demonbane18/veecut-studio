//! Places clear of the faces a project knows about, of its captions and of what else is over the
//! video, for texts and pictures.

use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

use serde::Serialize;
use serde_json::json;
use tiny_skia::Pixmap;

use super::placement::{CaptionPlacement, FaceFit, faces_without};
use super::{Graphics, Piece, safe_area};
use crate::ops::Op;
use crate::project::{
    Canvas, CaptionMode, CaptionStyle, Item, ItemBody, Point, Project, Rect, Text, TextPreset,
    TrackKind, VideoKind,
};

/// Clear space around a face, as a fraction of the canvas.
const GAP: f32 = 0.012;
/// Share of a face, or of a small text on a big face, that may touch before it lies on the face.
const TOUCH: f32 = 0.1;
/// Clear space between a text and the captions, so that they do not read as one block of lines.
const APART: f32 = 0.03;
/// How much larger the letters of a title are than those of the captions, at the least.
const LARGER: f32 = 1.15;
/// The part of the picture's width that words behind the speaker fill.
pub(super) const BEHIND: f32 = 0.92;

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

/// The faces people see between the seconds of `span`, as if `item` were not there.
pub(crate) fn faces(project: &Project, item: &str, span: (f64, f64)) -> Vec<Rect> {
    faces_without(project, span, item)
}

/// The part of a detected face that people look at.
pub(crate) fn below_forehead(face: Rect) -> Rect {
    Rect {
        y: face.y + 0.2 * face.h,
        h: 0.8 * face.h,
        ..face
    }
}

/// The eyes and the mouth of a detected face, which nothing may cover.
pub(crate) fn eyes_to_mouth(face: Rect) -> Rect {
    Rect {
        y: face.y + 0.2 * face.h,
        h: 0.68 * face.h,
        ..face
    }
}

fn lies_on(place: Rect, faces: &[Rect]) -> bool {
    (faces.iter()).any(|&face| {
        let smaller = (face.w * face.h).min(place.w * place.h);
        overlap(place, face) > TOUCH * smaller
    })
}

/// The bands the captions run in between `start` and `end`, where they are drawn now, from the top
/// down. They step aside for a text, but nobody has to make them.
fn captions(project: &Project, (start, end): (f64, f64)) -> Vec<Rect> {
    let safe = safe_area(&project.canvas);
    let mut ruler = ruler();
    let pages = ruler.caption_placements_iter(project);
    let mut bands: Vec<Rect> = pages
        .filter(|page| page.start < end && page.end > start && page.face != FaceFit::Hidden)
        .map(|page| Rect {
            y: page.bounds.y,
            h: page.bounds.h,
            ..safe
        })
        .collect();
    bands.sort_by(|a, b| a.y.total_cmp(&b.y));
    bands.dedup_by(|next, band| {
        let meet = next.y <= band.y + band.h;
        if meet {
            *band = around(*band, *next);
        }
        meet
    });
    bands
}

/// What lies over the video between `start` and `end`: texts, stickers and pictures in picture.
fn layers(project: &Project, (start, end): (f64, f64)) -> Vec<Rect> {
    (project.tracks.iter())
        .filter(|track| matches!(track.kind, TrackKind::Overlay | TrackKind::Text) && !track.hidden)
        .flat_map(|track| &track.items)
        .filter(|item| item.start < end && item.end() > start)
        .flat_map(|item| match &item.body {
            ItemBody::Clip(clip) => clip.frame.into_iter().collect(),
            ItemBody::Shape(shape) => shape.frame.map_or(Vec::new(), |frame| match &shape.stroke {
                // Only its lines are there, as the black bars of a cinema screen.
                Some(line) if shape.fill.is_none() => sides(frame, line.width),
                _ => vec![frame],
            }),
            // Those fill the picture, whatever else is on it.
            ItemBody::Text(text) if text.preset == TextPreset::BlackCard => Vec::new(),
            ItemBody::Text(text) => text_frame(text, &project.canvas).into_iter().collect(),
            _ => Vec::new(),
        })
        .collect()
}

/// The four sides of an outline as wide as `line`, a share of the canvas height, on the picture.
fn sides(r: Rect, line: f32) -> Vec<Rect> {
    let part = |x0: f32, y0: f32, x1: f32, y1: f32| {
        let hold = |v: f32| v.clamp(0.0, 1.0);
        let (x, y) = (hold(x0), hold(y0));
        let (w, h) = (hold(x1) - x, hold(y1) - y);
        (w > 0.0 && h > 0.0).then_some(Rect { x, y, w, h })
    };
    let (half, right, bottom) = (line / 2.0, r.x + r.w, r.y + r.h);
    let (from, to) = (r.x - half, right + half);
    [
        part(from, r.y - half, to, r.y + half),
        part(from, bottom - half, to, bottom + half),
        part(from, r.y, r.x + half, bottom),
        part(right - half, r.y, to, bottom),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn around(a: Rect, b: Rect) -> Rect {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    Rect {
        x,
        y,
        w: (a.x + a.w).max(b.x + b.w) - x,
        h: (a.y + a.h).max(b.y + b.h) - y,
    }
}

/// What something new stays clear of.
pub(crate) struct Taken {
    /// The face, and with it the hair, the ears and the neck, which a detected face leaves out.
    face: Option<(Rect, Rect)>,
    captions: Vec<Rect>,
    /// What it costs to lie on the captions.
    weight: f32,
    /// How far it stays apart from them.
    apart: f32,
    /// How far up or down it may go from where it was wanted.
    reach: f32,
    layers: Vec<Rect>,
    safe: Rect,
}

impl Taken {
    /// All there is between the seconds of `span`. Lying on the captions costs `weight`.
    pub fn of(project: &Project, faces: &[Rect], span: (f64, f64), weight: f32) -> Self {
        Self {
            captions: captions(project, span),
            weight,
            layers: layers(project, span),
            ..Self::faces(project, faces)
        }
    }

    /// Nothing but faces.
    fn faces(project: &Project, faces: &[Rect]) -> Self {
        let face = faces.iter().copied().reduce(around);
        Self {
            face: face.map(|face| {
                let head = Rect {
                    x: face.x - 0.1 * face.w,
                    y: face.y - 0.25 * face.h,
                    w: 1.2 * face.w,
                    h: 1.65 * face.h,
                };
                (face, head)
            }),
            captions: Vec::new(),
            weight: 0.0,
            apart: GAP,
            reach: 1.0,
            layers: Vec::new(),
            safe: safe_area(&project.canvas),
        }
    }

    /// How bad a place is. 0 covers nothing.
    pub fn cost(&self, place: Rect, (up, down): (f32, f32)) -> f32 {
        let part = |other: Rect| match overlap(place, other) {
            // Side by side.
            ..1e-5 => 0.0,
            area => (area * 1000.0).ceil(),
        };
        // Rather on the hair than on the forehead, and there rather than on the eyes and the mouth.
        // The edge of a face is no face.
        let on_face = (self.face).map_or(0.0, |(face, head)| {
            let edge = 0.5 * TOUCH * (place.w * place.h).min(face.w * face.h);
            let inside = |face: Rect| ((overlap(place, face) - edge).max(0.0) * 1000.0).ceil();
            inside(below_forehead(face)) * 1000.0 + inside(face) * 15.0 + part(head)
        });
        let reach = Rect {
            y: place.y - up - self.apart * 0.9,
            h: place.h + up + down + self.apart * 1.8,
            ..place
        };
        let on_captions = (self.captions.iter()).any(|&band| overlap(reach, band) > 0.0);
        // Two texts on each other are worse than captions that make room.
        let on_layers: f32 = self.layers.iter().map(|&layer| part(layer) * 10.0).sum();
        on_face + if on_captions { self.weight } else { 0.0 } + on_layers
    }

    /// `wanted`, or the best place inside the safe area, the nearest of equals, with its cost.
    /// `across` and `along` say whether it may go sideways and up or down. `moves` is how far it
    /// goes over and under itself while it comes in, where the captions would make room.
    pub fn place(
        &self,
        wanted: Rect,
        moves: (f32, f32),
        (across, along): (bool, bool),
    ) -> (f32, Rect) {
        if self.cost(wanted, moves) == 0.0 {
            return (0.0, wanted);
        }
        let safe = self.safe;
        let (mut xs, mut ys) = (vec![wanted.x], vec![wanted.y]);
        let heads = self.face.iter().flat_map(|&(face, head)| [head, face]);
        for part in heads.chain(self.layers.iter().copied()) {
            xs.extend([part.x - GAP - wanted.w, part.x + part.w + GAP]);
            ys.extend([part.y - GAP - wanted.h, part.y + part.h + GAP]);
        }
        for band in &self.captions {
            ys.extend([
                band.y - self.apart - moves.1 - wanted.h,
                band.y + band.h + self.apart + moves.0,
            ]);
        }
        xs.truncate(if across { xs.len() } else { 1 });
        ys.truncate(if along { ys.len() } else { 1 });
        let inside =
            |v: f32, len: f32, from: f32, room: f32| v.clamp(from, (from + room - len).max(from));
        (xs.iter())
            .flat_map(|&x| ys.iter().map(move |&y| (x, y)))
            .map(|(x, y)| Rect {
                x: if across {
                    inside(x, wanted.w, safe.x, safe.w)
                } else {
                    x
                },
                y: if along {
                    inside(y, wanted.h, safe.y, safe.h)
                } else {
                    y
                },
                ..wanted
            })
            .filter(|place| (place.y - wanted.y).abs() <= self.reach)
            .map(|place| {
                let away = (place.x - wanted.x).abs() + (place.y - wanted.y).abs();
                (self.cost(place, moves) + away, place)
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .unwrap_or((0.0, wanted))
    }
}

/// Measures texts and captions. It has only the fonts VeeCut brings, so it is there in a moment;
/// others are measured as the nearest of these. It remembers the captions of the last project.
fn ruler() -> MutexGuard<'static, Graphics> {
    static RULER: LazyLock<Mutex<Graphics>> = LazyLock::new(|| Mutex::new(Graphics::bundled()));
    RULER.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The words of captions as lines see them, and the width of a space, both in sizes of the letters.
pub(crate) fn pieces<'a>(
    words: impl Iterator<Item = (&'a str, bool)>,
    style: &CaptionStyle,
) -> (Vec<Piece>, f32) {
    ruler().pieces(words, style)
}

/// Where and how large the caption pages are drawn.
pub(crate) fn placed_captions(project: &Project) -> Vec<CaptionPlacement> {
    ruler().caption_placements(project)
}

/// A text as people see it once it has come in.
struct Seen {
    /// The position that leaves it there.
    at: Point,
    frame: Rect,
    /// How far it goes over and under that on its way.
    moves: (f32, f32),
}

fn measure(text: &Text, canvas: &Canvas) -> Option<Seen> {
    let mut p = Project::new("ruler", VideoKind::default(), canvas.clone());
    let track = p.track_of_kind(TrackKind::Text)?;
    let item = Item::new("text", 0.0, 4.0, ItemBody::Text(text.clone()));
    p.tracks[track].items.push(item.clone());
    // A quarter of the size measures the same, and draws in no time.
    let (w, h) = (canvas.width.div_ceil(4), canvas.height.div_ceil(4));
    let mut picture = Pixmap::new(w, h)?;
    let mut ruler = ruler();
    ruler.targets = Some(Vec::new());
    ruler.draw(&p, 2.0, &mut picture.as_mut());
    let (_, frame) = ruler.targets.take()?.pop()?;
    let mut reach = frame;
    let safe = safe_area(canvas);
    ruler.text_boxes(&p, 0.0, 4.0, safe, w, h, &mut |own| {
        reach = around(reach, own);
    });
    Some(Seen {
        at: ruler.text_position(canvas, &item, (w, h))?,
        frame,
        moves: (frame.y - reach.y, reach.y + reach.h - frame.y - frame.h),
    })
}

/// The box people see a text in once it has come in, in fractions of the canvas.
pub fn text_frame(text: &Text, canvas: &Canvas) -> Option<Rect> {
    measure(text, canvas).map(|seen| seen.frame)
}

/// The largest size up to `most` in which every one of `texts` is drawn, so that lines that follow
/// each other look like one writing.
pub(crate) fn one_size(texts: &[Text], canvas: &Canvas, most: f32) -> f32 {
    let safe = safe_area(canvas);
    let mut ruler = ruler();
    let mut size = most;
    while size > SMALLEST {
        let fits = texts.iter().all(|text| {
            let mut text = text.clone();
            text.style.size = Some(size);
            let defaults = super::Preset::for_kind(text.preset, safe);
            let item = Item::new("line", 0.0, 1.0, ItemBody::Text(text.clone()));
            let (w, h) = (canvas.width, canvas.height);
            let built = ruler.text_layer(&item, &text, &defaults, safe, w, h, super::Dress::Own);
            let drawn =
                built.and_then(|built| ruler.layers.get(&built.key).map(|layer| layer.size));
            drawn.is_none_or(|drawn| drawn >= 0.99 * size * h as f32)
        });
        if fits {
            break;
        }
        size = ((size - 0.002) * 1000.0).round() / 1000.0;
    }
    size
}

/// Whether a text looks for a place. The others stand behind the speaker, fill the picture, point
/// at something or keep to a corner.
fn looks_for_place(text: &Text) -> bool {
    use TextPreset::{BlackCard, Callout, Mega, Meter};
    !text.text.trim().is_empty() && !matches!(text.preset, Mega | BlackCard | Callout | Meter)
}

/// What is left of the size of a text that looks for room, in steps.
const SIZES: [f32; 5] = [1.0, 0.88, 0.77, 0.68, 0.6];
/// Smaller letters nobody reads on a phone, as a share of the canvas's height.
const SMALLEST: f32 = 0.025;

/// Finds a new text its place between `start` and `end`: its own or, without one, the usual one of
/// its preset, when nothing is in the way there. Else the nearest one that covers no face, leaves
/// the captions where they are and keeps off what else is over the video. `resize`: it may get
/// smaller for that. A text that lies well stays as it is. `project` does not have it yet. False
/// when it covers a face all the same.
pub fn clear_text(project: &Project, text: &mut Text, span: (f64, f64), resize: bool) -> bool {
    clear_within(project, text, span, (resize, 1.0), &[]) == Covers::Nothing
}

/// What a text lies on in the best place there is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Covers {
    Nothing,
    Face,
    /// What is written in the picture itself.
    Writing,
}

/// The same for a text that may get smaller and keeps off `writing` in the picture, too. `stays`:
/// it is there already, and goes no further than a little.
pub(crate) fn clear_of(
    project: &Project,
    text: &mut Text,
    span: (f64, f64),
    writing: &[Rect],
    stays: bool,
) -> Covers {
    clear_within(
        project,
        text,
        span,
        (true, if stays { 0.08 } else { 1.0 }),
        writing,
    )
}

/// A font with narrow letters, for a title that would have to be small or in many lines, and how
/// large they are set for capitals as tall as those of the others.
const NARROW: (&str, f32) = ("Anton", 0.82);

/// The smallest letters of a title over the captions of `project`, which are never the larger ones.
fn over_captions(project: &Project, text: &Text) -> f32 {
    use TextPreset::{Cta, Hook, Title};
    let shown = project.captions.mode != CaptionMode::Off
        && (project.tracks.iter())
            .any(|t| t.kind == TrackKind::Captions && !t.hidden && !t.items.is_empty());
    let narrow = match &text.style.font {
        Some(font) => font == NARROW.0,
        None => text.preset == Hook,
    };
    let tall = if narrow { NARROW.1 } else { 1.0 };
    match text.preset {
        Title | Hook | Cta if shown => tall * LARGER * super::asked_size(&project.captions),
        // Whoever looks at a phone has to read what somebody does, too.
        TextPreset::LowerThird => {
            let (w, h) = (project.canvas.width, project.canvas.height);
            0.034 * w.min(h) as f32 / h as f32
        }
        _ => 0.0,
    }
}

fn clear_within(
    project: &Project,
    text: &mut Text,
    span: (f64, f64),
    (resize, reach): (bool, f32),
    writing: &[Rect],
) -> Covers {
    let faces = faces(project, "", span);
    if text.preset == TextPreset::Mega
        && text.position.is_none()
        && let Some(face) = faces.iter().copied().reduce(around)
    {
        // The head hides the lower half of the letters, and the upper one says what they are.
        let top = face.y - 0.25 * face.h;
        let tall = text_frame(text, &project.canvas).map_or(0.0, |frame| frame.h);
        text.position = Some(Point::new(0.5, top.max(0.02 + 0.4 * tall)));
    }
    if !looks_for_place(text) {
        return Covers::Nothing;
    }
    let mut taken = Taken {
        apart: APART,
        reach,
        // Captions keep off the writing as well, so nobody moves them onto it.
        ..Taken::of(
            project,
            &faces,
            span,
            if writing.is_empty() { 100.0 } else { 1000.0 },
        )
    };
    taken.layers.extend(writing);
    let canvas = &project.canvas;
    let least = over_captions(project, text);
    if resize && Graphics::text_size(text, canvas) < least {
        text.style.size = Some((least * 1000.0).ceil() / 1000.0);
    }
    // Beside the speaker there is room on a wide picture.
    let ways = (canvas.width > canvas.height, true);
    let Some(seen) = measure(text, canvas) else {
        return Covers::Nothing;
    };
    if taken.cost(seen.frame, seen.moves) == 0.0 {
        return Covers::Nothing;
    }
    // In the middle only because nobody said where.
    let safe = taken.safe;
    let middle = seen.at.y > safe.y + 0.35 * safe.h && seen.at.y < safe.y + 0.65 * safe.h;
    let anywhere = text.position.is_none() && middle && !faces.is_empty();
    // Plain letters have the whole width once they have a place.
    text.position.get_or_insert(seen.at);
    let mut find = |text: &Text| {
        let least = resize.then(|| over_captions(project, text).max(SMALLEST));
        best_place(&mut taken, text, canvas, least, anywhere, ways)
    };
    let mut best = find(text);
    let on_face = |best: &Option<(f32, Text, Rect)>| {
        best.as_ref()
            .is_some_and(|(.., place)| lies_on(*place, &faces))
    };
    let title = matches!(text.preset, TextPreset::Title | TextPreset::Cta);
    if on_face(&best) && resize && title && text.style.font.is_none() {
        // A close face: narrow letters take fewer lines.
        let mut narrow = text.clone();
        narrow.style.font = Some(NARROW.0.into());
        narrow.style.uppercase.get_or_insert(true);
        let other = find(&narrow);
        if other.as_ref().map(|found| found.0) < best.as_ref().map(|found| found.0) {
            best = other;
        }
    }
    let Some((_, trial, place)) = best else {
        return Covers::Nothing;
    };
    *text = trial;
    if lies_on(place, &faces) {
        Covers::Face
    } else if lies_on(place, writing) {
        Covers::Writing
    } else {
        Covers::Nothing
    }
}

/// The best place for `text`, in letters down to `least` where they may get smaller, with what it
/// costs. `anywhere`: nobody said where, so that a title goes over a head.
fn best_place(
    taken: &mut Taken,
    text: &Text,
    canvas: &Canvas,
    least: Option<f32>,
    anywhere: bool,
    ways: (bool, bool),
) -> Option<(f32, Text, Rect)> {
    let safe = taken.safe;
    let own = Graphics::text_size(text, canvas);
    let smaller = (SIZES.iter())
        .map(|part| own * part)
        .filter(|size| least.is_some_and(|least| *size >= least));
    let mut sizes = vec![own];
    sizes.extend(smaller.filter(|size| *size < own));
    // And the one that is just larger than the captions, but never tiny.
    let last = sizes[sizes.len() - 1];
    sizes.extend(least.filter(|least| (SIZES[4] * own..0.99 * last).contains(least)));
    let mut best: Option<(f32, Text, Rect)> = None;
    // With less room to the captions rather than on them.
    for apart in [APART, GAP, 0.007] {
        if apart < APART && best.as_ref().is_some_and(|best| best.0 < taken.weight) {
            break;
        }
        taken.apart = apart;
        for &size in &sizes {
            let mut trial = text.clone();
            if size < own {
                trial.style.size = Some((size * 1000.0).ceil() / 1000.0);
            }
            let seen = measure(&trial, canvas)?;
            let mut wanted = seen.frame;
            if anywhere {
                // Over the head, where a title belongs, rather than under the chin.
                wanted.y = safe.y + 0.25 * safe.h - wanted.h / 2.0;
            }
            let (cost, place) = taken.place(wanted, seen.moves, ways);
            // Somewhat smaller where it belongs is better than large at the other end.
            let cost = cost + 0.6 * (1.0 - size / own);
            if best.as_ref().is_none_or(|best| cost < best.0) {
                let (dx, dy) = (place.x - seen.frame.x, place.y - seen.frame.y);
                trial.position = Some(Point::new(seen.at.x + dx, seen.at.y + dy));
                best = Some((cost, trial, place));
            }
        }
    }
    best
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
    let taken = Taken::of(project, &faces(project, "", span), span, 100.0);
    taken.place(wanted, (0.0, 0.0), (across, down)).1
}

/// `frame`, or the nearest place of its size where `item` covers no face.
pub fn clear_frame(project: &Project, item: &Item, frame: Rect) -> Rect {
    let faces = faces(project, &item.id, (item.start, item.end()));
    let taken = Taken::faces(project, &faces);
    taken.place(frame, (0.0, 0.0), (true, true)).1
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
            // Plain letters are what a look is drawn with, and it puts them where it wants them.
            ItemBody::Text(text) if looks_for_place(text) && text.preset != TextPreset::Plain => {
                let seen = |text: &Text| text_frame(text, &project.canvas);
                let Some(place) = seen(text).filter(|place| lies_on(*place, &faces)) else {
                    continue;
                };
                // It is in nobody's way but its own.
                let mut rest = project.clone();
                rest.tracks[ti].items.remove(ii);
                let mut moved = text.clone();
                clear_text(&rest, &mut moved, span, text.style.size.is_none());
                let (Some(clear), Some(to)) = (seen(&moved), moved.position) else {
                    continue;
                };
                let mut patch = json!({"position": {"x": round(to.x), "y": round(to.y)}});
                if moved.style != text.style {
                    patch["style"] = json!({
                        "size": moved.style.size.map(round),
                        "font": moved.style.font,
                        "uppercase": moved.style.uppercase,
                    });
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
    use crate::project::{Asset, AssetKind, AssetRole, Caption, FaceSample, Word};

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
    fn a_title_goes_on_the_wall_over_the_head_and_not_on_the_neck() {
        // Somebody who stands there, as in most interviews.
        let face = rect(0.40, 0.33, 0.22, 0.12);
        let mut graphics = Graphics::new();
        for preset in ["title", "keyword", "quote", "card"] {
            let mut p = talk(Canvas::vertical(), face);
            say(&mut p, 0.72);
            let id = run(
                &mut p,
                json!({"op": "add_text", "text": "Your title", "preset": preset, "start": 3.0, "duration": 3.0}),
            );
            let place = painted(&mut graphics, &p, &id, 4.5);
            assert!(place.y + place.h < face.y, "{preset}: {place:?}");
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

    /// Pages of captions over all ten seconds, as large as people like them.
    fn say(p: &mut Project, position: f32) {
        p.captions.position = position;
        p.captions.size = 0.045;
        let track = p.track_of_kind(TrackKind::Captions).unwrap();
        for page in 0..8 {
            let words = ["this", "is", "what", "people", "say"].iter().enumerate();
            let words = words.map(|(i, text)| Word {
                text: (*text).into(),
                start: i as f64 * 0.2,
                end: i as f64 * 0.2 + 0.2,
                emphasis: false,
            });
            let words = words.collect();
            let body = ItemBody::Caption(Caption { words });
            let start = f64::from(page) * 1.25;
            let item = Item::new(format!("page-{page}"), start, 1.2, body);
            p.tracks[track].items.push(item);
        }
    }

    #[test]
    fn captions_stay_where_they_are_when_a_text_comes() {
        let mut graphics = Graphics::new();
        for (canvas, face, position) in [
            // With the captions under the chin, over the head, and where they went by themselves
            // because the face is where they should be.
            (Canvas::vertical(), rect(0.35, 0.28, 0.30, 0.18), 0.72),
            (Canvas::vertical(), rect(0.35, 0.40, 0.30, 0.18), 0.20),
            (Canvas::vertical(), rect(0.35, 0.28, 0.30, 0.18), 0.35),
            (Canvas::landscape(), rect(0.42, 0.30, 0.14, 0.26), 0.85),
            (Canvas::square(), rect(0.36, 0.30, 0.26, 0.26), 0.85),
        ] {
            for preset in [
                "hook",
                "title",
                "lower_third",
                "card",
                "label",
                "cta",
                "plain",
            ] {
                let mut p = talk(canvas.clone(), face);
                say(&mut p, position);
                let before = graphics.caption_placements(&p);
                assert_eq!(before.len(), 8);
                let case = format!("{preset} on {}x{}, {position}", canvas.width, canvas.height);
                let id = run(
                    &mut p,
                    json!({"op": "add_text", "text": "Wait for this", "preset": preset,
                        "start": 3.0, "duration": 3.0, "anim_in": "slide_up"}),
                );
                assert_eq!(graphics.caption_placements(&p), before, "{case}");
                let place = painted(&mut graphics, &p, &id, 4.5);
                assert!(!lies_on(place, &[face]), "{case}: {place:?}");
                // A second one takes a place of its own.
                let label = run(
                    &mut p,
                    json!({"op": "add_text", "text": "Day 1", "preset": "label",
                        "start": 3.0, "duration": 3.0}),
                );
                let other = painted(&mut graphics, &p, &label, 4.5);
                assert_eq!(overlap(place, other), 0.0, "{case}: {place:?} {other:?}");
            }
        }
    }

    #[test]
    fn black_bars_are_not_the_place_for_a_title() {
        let mut p = talk(Canvas::landscape(), rect(0.45, 0.5, 0.02, 0.02));
        let bars = json!({"op": "add_item", "track": "overlay", "item": {
            "id": "bars", "start": 0.0, "duration": 10.0, "type": "shape", "kind": "rect",
            "frame": {"x": -0.5, "y": 0.065, "w": 2.0, "h": 0.87},
            "stroke": {"color": "#000000", "width": 0.13}}});
        let over = p.track_of_kind(TrackKind::Overlay).unwrap();
        p.tracks[over].id = "overlay".into();
        run(&mut p, bars);
        let id = run(
            &mut p,
            json!({"op": "add_text", "text": "Salamat sa panonood", "preset": "cta", "start": 3.0, "duration": 3.0}),
        );
        let place = painted(&mut Graphics::new(), &p, &id, 4.5);
        assert!(place.y > 0.13 && place.y + place.h < 0.87, "{place:?}");
    }

    #[test]
    fn captions_make_room_for_a_text_that_somebody_put_there() {
        let mut graphics = Graphics::new();
        let mut p = talk(Canvas::vertical(), rect(0.35, 0.28, 0.30, 0.18));
        say(&mut p, 0.72);
        let before = graphics.caption_placements(&p);
        run(
            &mut p,
            json!({"op": "add_text", "text": "Wait for this", "preset": "title", "start": 3.0,
                "duration": 3.0, "position": {"x": 0.5, "y": before[2].bounds.y}}),
        );
        assert_ne!(graphics.caption_placements(&p), before);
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
    fn a_title_on_a_close_face_covers_no_eyes_and_no_mouth() {
        let face = rect(0.08, 0.18, 0.7, 0.47);
        let mut p = talk(Canvas::vertical(), face);
        say(&mut p, 0.74);
        for size in [0.045, 0.056] {
            p.captions.size = size;
            let mut text = Text {
                text: "4 rocket boosters, 1 train".into(),
                preset: TextPreset::Title,
                ..Text::default()
            };
            clear_text(&p, &mut text, (0.0, 3.0), true);
            let place = text_frame(&text, &p.canvas).unwrap();
            assert!(!lies_on(place, &[eyes_to_mouth(face)]), "{size}: {text:?}");
        }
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
