//! How items, cut marks and the ruler look.

use std::{collections::HashMap, sync::Arc};

use eframe::egui::{
    self, Align2, Color32, FontId, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2, pos2,
};
use veecut_engine::{project::*, stickers};

use super::{
    Geometry, RULER,
    beats::{self, Beats},
    edit, fine_clock, format_clock,
    hand::{Grab, fade_at, level_at},
    item_label, ruler_step,
};
use crate::{
    icons::Icon,
    kit,
    landing::Seam,
    notes::{Notes, State},
    strips::{Pictures, stand_in},
    theme::{self, *},
};

/// Between two rows, half above and half below an item.
pub(super) const ROW_GAP: f32 = 8.0;
pub(super) const ITEM_RADIUS: u8 = 6;
/// Where notes and markers stand on the ruler, from its top.
pub(super) const PINS: f32 = RULER - 6.0;
/// The bars of a sound, on any track's colour.
const WAVE: Color32 = Color32::from_rgba_premultiplied(120, 120, 120, 120);
/// A clip narrower than this keeps a plain fill, and one narrower than the second has no fades,
/// beats or volume to see.
const PICTURE_FROM: f32 = 6.0;
const DETAIL_FROM: f32 = 24.0;
/// The least width of a label, or it would be a letter or two.
const LABEL_FROM: f32 = 28.0;
/// Captions narrower than this share a block with their neighbours, at least this wide.
const CAPTION_FROM: f32 = 44.0;
const BLOCK: f32 = 96.0;

/// What items are drawn with.
pub(super) struct Ink<'a> {
    pub project: &'a Project,
    pub pps: f32,
    pub waveforms: &'a HashMap<String, Vec<f32>>,
    pub pictures: &'a HashMap<String, Pictures>,
    /// One picture of each file whose pictures are not read yet.
    pub cards: &'a HashMap<String, egui::TextureHandle>,
    pub beats: &'a HashMap<String, Beats>,
}

/// What a file looks like: its pictures, or until they are read the one on its card.
#[derive(Clone, Copy)]
enum Face<'a> {
    Pictures(&'a Pictures),
    Card(&'a egui::TextureHandle),
}

impl<'a> Face<'a> {
    fn of(clip: &Clip, ink: &Ink<'a>) -> Option<Self> {
        let pictures = ink.pictures.get(&clip.asset).map(Self::Pictures);
        pictures.or_else(|| ink.cards.get(&clip.asset).map(Self::Card))
    }

    fn paint(self, painter: &egui::Painter, rect: Rect, clip: &Clip, per_point: f64, lent: f64) {
        match self {
            Self::Pictures(pictures) => pictures.paint(painter, rect, clip.src_in, per_point, lent),
            Self::Card(card) => stand_in(painter, rect, card),
        }
    }
}

/// How one item stands out.
#[derive(Clone, Copy, Default)]
pub(super) struct Lit {
    pub selected: bool,
    /// Where the pointer is on it, which is what a press would take.
    pub hovered: Option<Grab>,
    /// Its fades and its volume while they are dragged.
    pub fades: Option<(f64, f64)>,
    pub volume: Option<f32>,
    /// Seconds at its end that a crossfade shows under the next clip. They are from after the cut.
    pub lent: f64,
}

pub(super) fn color(item: &Item, kind: TrackKind, project: &Project) -> Color32 {
    let role = || {
        let asset = item.clip().and_then(|clip| project.asset(&clip.asset));
        asset.map(|asset| asset.role)
    };
    match (&item.body, kind) {
        (ItemBody::Shape(_), _) => TRACK_SHAPE,
        (ItemBody::Adjust(_), _) => TRACK_EFFECT,
        (ItemBody::Text(_), _) => TRACK_TEXT,
        (_, TrackKind::Captions | TrackKind::Text) => TRACK_CAPTION,
        (_, TrackKind::Audio) if role() == Some(AssetRole::Voice) => TRACK_VOICE,
        (_, TrackKind::Audio) => TRACK_SOUND,
        _ if stickers::is_sticker(project, item) => TRACK_STICKER,
        (_, TrackKind::Main | TrackKind::Overlay) => TRACK_CLIP,
    }
}

/// Whether a clip has sound that can be heard, faded and drawn.
pub(super) fn sounds(project: &Project, item: &Item) -> bool {
    let asset = item.clip().and_then(|clip| project.asset(&clip.asset));
    asset.is_some_and(|asset| {
        asset.kind == AssetKind::Audio || (asset.kind == AssetKind::Video && asset.has_audio)
    })
}

/// Whether an item has the dots that fade it in and out. A sticker comes and goes in ways of its
/// own.
pub(super) fn fades(project: &Project, item: &Item) -> bool {
    item.clip().is_some() && !stickers::is_sticker(project, item)
}

/// The body of an item in its box: a sliver of the card shows between two of them.
pub(super) fn body(rect: Rect) -> Rect {
    if rect.width() > 8.0 {
        rect.with_max_x(rect.right() - 2.0)
    } else {
        rect
    }
}

pub(super) fn item(
    painter: &egui::Painter,
    rect: Rect,
    item: &Item,
    kind: TrackKind,
    lit: Lit,
    ink: &Ink,
) {
    let (project, pps) = (ink.project, ink.pps);
    let color = color(item, kind, project);
    let rect = body(rect);
    painter.rect_filled(rect, ITEM_RADIUS, color);
    let heard = sounds(project, item);
    let sticker = stickers::is_sticker(project, item);
    let sound = if kind == TrackKind::Audio {
        rect.shrink2(Vec2::new(4.0, 3.0))
    } else {
        rect.with_min_y(rect.bottom() - (rect.height() * 0.3).round())
            .shrink2(Vec2::new(4.0, 1.0))
    };
    // What the clip shows, once it is read and the clip is wide enough to see any of it, over a
    // strip with its sound.
    let shown = item
        .clip()
        .filter(|_| matches!(kind, TrackKind::Main | TrackKind::Overlay))
        .filter(|_| rect.width() >= PICTURE_FROM)
        .and_then(|clip| Some((clip, Face::of(clip, ink)?)));
    // A sticker shows once, before its name.
    let mut name_from = rect.left();
    if let Some((clip, pictures)) = shown.filter(|_| sticker) {
        let side = rect.height() - 6.0;
        let asset = project.asset(&clip.asset);
        let shape = asset.map_or(1.0, |asset| {
            asset.width.max(1) as f32 / asset.height.max(1) as f32
        });
        let at = rect.min + Vec2::splat(3.0);
        let once = Rect::from_min_size(at, Vec2::new((side * shape).floor() - 0.5, side));
        let inside = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
        pictures.paint(&inside, once, clip, 0.0, 0.0);
        name_from = once.right();
    } else if let Some((clip, pictures)) = shown {
        let bottom = if heard {
            sound.top() - 1.0
        } else {
            rect.bottom()
        };
        let body = rect.with_max_y(bottom);
        let per_point = clip.speed / f64::from(pps);
        pictures.paint(painter, body, clip, per_point, lit.lent * clip.speed);
        // The pictures have corners of their own. This covers them.
        let inside = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
        let edge = Stroke::new(3.0, BG_PANEL);
        inside.rect_stroke(rect, ITEM_RADIUS, edge, StrokeKind::Outside);
    }
    let clipped = painter.with_clip_rect(rect.shrink(3.0).intersect(painter.clip_rect()));
    if let Some(clip) = item.clip().filter(|_| heard)
        && let Some(peaks) = ink.waveforms.get(&clip.asset)
    {
        // A quiet bed still shows its shape: ears hear a tenth as about half.
        let loud = lit.volume.unwrap_or(clip.volume).max(0.0).powf(0.35);
        let loud = if clip.muted { 0.0 } else { loud };
        paint_sound(&clipped, sound, rect.left(), clip, peaks, loud, pps);
    }
    if let Some(clip) = item.clip()
        && rect.width() >= DETAIL_FROM
        && !sticker
    {
        paint_fades(painter, rect, item, clip, lit, pps);
        if kind == TrackKind::Audio
            && let Some(beats) = ink.beats.get(&clip.asset)
        {
            paint_beats(&clipped, rect, clip, beats, pps);
        }
    }
    // Keep the label in view while panning a long clip. At Fit, most cuts in a long
    // recording are too narrow for a word; don't look up or lay out their text.
    let view = clipped.clip_rect();
    let left = view.left().max(name_from);
    if (shown.is_none() || sticker) && view.right() - left >= LABEL_FROM {
        let words = item_label(item, project, kind);
        let galley = clipped.layout_no_wrap(words, FontId::proportional(11.5), Color32::WHITE);
        let at = Pos2::new(left + 5.0, rect.center().y - galley.size().y / 2.0);
        if heard {
            let back = Rect::from_min_size(at, galley.size()).expand2(Vec2::new(4.0, 1.0));
            clipped.rect_filled(back, 4, color.gamma_multiply(0.85));
        }
        clipped.galley(at, galley, Color32::WHITE);
    }
    if let Some(clip) = item.clip()
        && view.width() >= 34.0
    {
        badges(&clipped, view, clip, kind);
    }
    if let Some(clip) = item.clip()
        && kind == TrackKind::Audio
        && (lit.selected || lit.volume.is_some())
        && rect.width() >= DETAIL_FROM
    {
        let y = level_at(rect, lit.volume.unwrap_or(clip.volume));
        let held = lit.volume.is_some() || lit.hovered == Some(Grab::Volume);
        let line = Stroke::new(if held { 2.5 } else { 1.5 }, Color32::WHITE);
        clipped.hline(rect.x_range(), y, line);
    }
    if lit.selected {
        let edge = Stroke::new(2.0, Color32::WHITE);
        painter.rect_stroke(rect, ITEM_RADIUS, edge, StrokeKind::Inside);
    }
    if (!lit.selected && lit.hovered.is_none()) || rect.width() < 16.0 {
        return;
    }
    for (x, edge) in [
        (rect.left() + 5.0, Grab::Left),
        (rect.right() - 5.0, Grab::Right),
    ] {
        // The handle a press would take is the largest.
        let reach = if lit.hovered == Some(edge) {
            rect.height() * 0.5 - 4.0
        } else {
            (rect.height() * 0.16).max(4.0)
        };
        let middle = rect.center().y;
        let handle = Stroke::new(3.0, Color32::WHITE);
        painter.vline(x, middle - reach..=middle + reach, handle);
    }
    if fades(project, item) && rect.width() >= super::hand::FADE_FROM {
        for (grab, at) in fade_at(rect, item, lit.fades, pps) {
            let radius = if lit.hovered == Some(grab) { 5.5 } else { 4.0 };
            painter.circle(at, radius, Color32::WHITE, Stroke::new(1.5, BG_PANEL));
        }
    }
}

/// What cannot be seen on the pictures of a clip: its speed, that it was held, turned round or
/// steadied, and that it is silent.
fn badges(painter: &egui::Painter, view: Rect, clip: &Clip, kind: TrackKind) {
    // The clip tools name what they make after themselves.
    let tool = clip.asset.rsplit_once('-').map_or("", |(name, _)| name);
    let made = match tool {
        "freeze" => Some(Icon::SNOWFLAKE),
        "reverse" => Some(Icon::REWIND),
        "fast-in" | "fast-out" | "slow-middle" | "fast-middle" | "pulse" => Some(Icon::GAUGE),
        _ => None,
    };
    let speed = (clip.speed != 1.0).then(|| {
        let speed = format!("{:.2}", clip.speed);
        format!("{}x", speed.trim_end_matches('0').trim_end_matches('.'))
    });
    // Layers are silent unless they are told to be heard.
    let silent = kind != TrackKind::Overlay && (clip.muted || clip.volume <= 0.0);
    let silent = (silent && tool != "freeze").then_some(Icon::SPEAKER_SLASH);
    let mut right = view.right();
    let mut pill = |width: f32| {
        let size = Vec2::new(width, 16.0);
        let rect = Rect::from_min_size(pos2(right - width, view.top()), size);
        if rect.left() < view.left() {
            return None;
        }
        right = rect.left() - 3.0;
        painter.rect_filled(rect, 4, IMAGE_BADGE);
        Some(rect.center())
    };
    for icon in [silent, made].into_iter().flatten() {
        if let Some(center) = pill(18.0) {
            icon.size(12.0).paint(painter, center, Color32::WHITE);
        }
    }
    if let Some(speed) = speed {
        let galley = painter.layout_no_wrap(speed, theme::medium(10.5), Color32::WHITE);
        if let Some(center) = pill(galley.size().x + 8.0) {
            painter.galley(center - galley.size() / 2.0, galley, Color32::WHITE);
        }
    }
}

/// Darkens the corners a fade takes away.
fn paint_fades(painter: &egui::Painter, rect: Rect, item: &Item, clip: &Clip, lit: Lit, pps: f32) {
    let (fade_in, fade_out) = lit.fades.unwrap_or((clip.fade_in, clip.fade_out));
    let painter = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
    let shade = Color32::from_black_alpha(120);
    for (fade, corner, way) in [(fade_in, rect.left(), 1.0), (fade_out, rect.right(), -1.0)] {
        let width = (fade.min(item.duration) as f32 * pps).min(rect.width());
        if width < 1.0 {
            continue;
        }
        let (foot, head) = (
            pos2(corner, rect.bottom()),
            pos2(corner + way * width, rect.top()),
        );
        let gone = vec![pos2(corner, rect.top()), head, foot];
        painter.add(Shape::convex_polygon(gone, shade, Stroke::NONE));
        painter.line_segment([foot, head], Stroke::new(1.5, Color32::WHITE));
    }
}

/// The sound of a clip whose left edge is at `left`, as bars over `area`, as loud as it plays.
fn paint_sound(
    painter: &egui::Painter,
    area: Rect,
    left: f32,
    clip: &Clip,
    peaks: &[f32],
    loud: f32,
    pps: f32,
) {
    let visible = area.intersect(painter.clip_rect());
    // Peaks cover 10 ms of source, not timeline time. Aggregate each bar.
    let source = |x: f32| clip.src_in + f64::from((x - left).max(0.0) / pps) * clip.speed;
    let mut x = visible.left();
    while x < visible.right() {
        let a = ((source(x) * 100.0).floor() as usize).min(peaks.len());
        let b = ((source(x + 3.0) * 100.0).ceil() as usize)
            .max(a.saturating_add(1))
            .min(peaks.len());
        let peak = peaks[a..b]
            .iter()
            .copied()
            .filter(|v| v.is_finite())
            .map(f32::abs)
            .fold(0.0, f32::max);
        let peak = (peak * loud).clamp(0.0, 1.0);
        let half = (peak * area.height().max(0.0) * 0.5).max(0.5);
        let middle = area.center().y;
        painter.vline(x, middle - half..=middle + half, Stroke::new(1.5, WAVE));
        x += 3.0;
    }
}

/// The beats of a song as dots along its foot, the first of each bar larger. Too close together
/// to tell apart, only those show, or none.
fn paint_beats(painter: &egui::Painter, rect: Rect, clip: &Clip, beats: &Beats, pps: f32) {
    let view = painter.clip_rect();
    let x = |beat: f64| rect.left() + ((beat - clip.src_in) / clip.speed) as f32 * pps;
    for (list, radius, light) in [(&beats.beats, 1.2, 110), (&beats.bars, 1.8, 220)] {
        if beats::spacing(list, clip.speed, pps) < 7.0 {
            continue;
        }
        let first = list.partition_point(|beat| x(*beat) < view.left() - 3.0);
        for beat in &list[first..] {
            let x = x(*beat);
            if x > view.right() + 3.0 {
                break;
            }
            let ink = Color32::from_white_alpha(light);
            painter.circle_filled(pos2(x, rect.bottom() - 4.5), radius, ink);
        }
    }
}

/// The captions of a track. Where they are too narrow to read, neighbours share a block that says
/// what is said there.
pub(super) fn captions<'a>(
    painter: &egui::Painter,
    items: impl Iterator<Item = (&'a Item, Rect)>,
    lit: impl Fn(&Item) -> Lit,
) {
    let view = painter.clip_rect();
    let mut block: Option<(Rect, Vec<&Item>)> = None;
    let finish = |block: &mut Option<(Rect, Vec<&Item>)>| {
        let Some((rect, items)) = block.take() else {
            return;
        };
        if rect.intersects(view) {
            caption_block(painter, rect, &items);
        }
    };
    // Selected ones that touch have one edge around them, or it would cover the words.
    let mut on_top: Vec<(Rect, Lit, bool)> = Vec::new();
    for (item, rect) in items {
        let lit = lit(item);
        let narrow = rect.width() < CAPTION_FROM;
        if (lit.selected || lit.hovered.is_some()) && rect.intersects(view) {
            match on_top.last_mut() {
                Some((all, last, several))
                    if narrow
                        && lit.selected
                        && last.selected
                        && rect.left() - all.right() < 4.0 =>
                {
                    *all = all.union(rect);
                    *several = true;
                }
                _ => on_top.push((rect, lit, false)),
            }
        }
        let joins = block.as_ref().is_some_and(|(all, _)| {
            // A pause that can be seen ends a block.
            narrow && all.width() < BLOCK && rect.left() - all.right() < 10.0
        });
        if joins && let Some((all, items)) = &mut block {
            *all = all.union(rect);
            items.push(item);
            continue;
        }
        finish(&mut block);
        block = Some((rect, vec![item]));
        if !narrow {
            finish(&mut block);
        }
    }
    finish(&mut block);
    for (rect, lit, several) in on_top {
        let rect = body(rect);
        let width = if lit.selected { 2.0 } else { 1.0 };
        let edge = Stroke::new(width, Color32::WHITE);
        if lit.selected {
            painter.rect_filled(rect, ITEM_RADIUS, Color32::from_white_alpha(50));
        }
        painter.rect_stroke(rect, ITEM_RADIUS, edge, StrokeKind::Inside);
        if rect.width() >= 16.0 && !several {
            for (x, grab) in [
                (rect.left() + 5.0, Grab::Left),
                (rect.right() - 5.0, Grab::Right),
            ] {
                let reach = if lit.hovered == Some(grab) { 7.0 } else { 4.0 };
                let middle = rect.center().y;
                let handle = Stroke::new(3.0, Color32::WHITE);
                painter.vline(x, middle - reach..=middle + reach, handle);
            }
        }
    }
}

fn caption_block(painter: &egui::Painter, rect: Rect, items: &[&Item]) {
    let rect = body(rect);
    painter.rect_filled(rect, ITEM_RADIUS, TRACK_CAPTION);
    let clipped = painter.with_clip_rect(
        rect.shrink2(Vec2::new(5.0, 0.0))
            .intersect(painter.clip_rect()),
    );
    let room = clipped.clip_rect();
    if room.width() < 12.0 {
        return;
    }
    // About five points a letter: enough words to fill the block, not all of them.
    let most = (rect.width() / 4.0) as usize;
    let mut words = String::new();
    'all: for item in items {
        let ItemBody::Caption(caption) = &item.body else {
            continue;
        };
        for word in &caption.words {
            if !words.is_empty() {
                words.push(' ');
            }
            words.push_str(&super::strip_emphasis(word.text.trim()));
            if words.len() > most {
                break 'all;
            }
        }
    }
    let galley = clipped.layout_no_wrap(words, FontId::proportional(11.5), Color32::WHITE);
    let at = Pos2::new(room.left(), rect.center().y - galley.size().y / 2.0);
    clipped.galley(at, galley, Color32::WHITE);
}

/// A tick where time was taken out, with how much when there is room for it.
pub(super) fn seams(
    painter: &egui::Painter,
    seams: &[Seam],
    row: std::ops::RangeInclusive<f32>,
    g: &Geometry,
) {
    let mut free = f32::NEG_INFINITY;
    let view = painter.clip_rect().x_range();
    // Where most of the video went, "-93.7 s" at one place says little.
    let short = seams.iter().map(|seam| seam.removed).sum::<f64>() < g.duration;
    for seam in seams {
        let x = g.x(seam.at);
        if !view.contains(x) {
            continue;
        }
        painter.vline(x, row.clone(), Stroke::new(3.0, OK));
        if !short {
            continue;
        }
        let label = numbers(painter, &format!("-{:.1} s", seam.removed), 11.0, OK);
        let size = label.size() + Vec2::new(8.0, 2.0);
        let left = (x - size.x * 0.5).clamp(view.min, (view.max - size.x).max(view.min));
        if left >= free {
            let pill = Rect::from_min_size(Pos2::new(left, *row.end() - size.y), size);
            painter.rect_filled(pill, 3.0, BG_APP);
            painter.galley(pill.min + Vec2::new(4.0, 1.0), label, OK);
            free = pill.right() + 4.0;
        }
    }
}

/// The time over the tracks, with the notes and markers. It stays while the tracks scroll.
pub(super) fn ruler(
    painter: &egui::Painter,
    area: Rect,
    g: &Geometry,
    project: &Project,
    notes: &Notes,
) {
    painter.rect_filled(area, 0.0, BG_PANEL);
    let step = ruler_step(90.0 / f64::from(g.pps), project.canvas.fps);
    let frames = step < 1.0;
    let first = (g.time(area.left()) / step).floor() as u64;
    let last = (g.time(area.right()) / step).ceil() as u64;
    for tick in first..=last {
        let time = tick as f64 * step;
        let x = g.x(time);
        painter.vline(
            x,
            area.top() + 7.0..=area.top() + 16.0,
            Stroke::new(1.0, LINE_STRONG),
        );
        if x > area.right() {
            continue;
        }
        // Zoomed in past one-second ticks the labels stay in the m:ss form used everywhere else,
        // with hundredths, instead of switching to frame timecode.
        let clock = if frames {
            fine_clock(time)
        } else {
            format_clock(time)
        };
        let label = numbers(painter, &clock, 11.0, TEXT_MUTED);
        // A label at the right edge moves left of its tick instead of being cut off.
        let left = (x + 4.0).min(area.right() - label.size().x - 4.0);
        painter.galley(Pos2::new(left, area.top() + 5.0), label, TEXT_MUTED);
    }
    let shows = |x: f32| (area.left()..=area.right()).contains(&x);
    for marker in &project.markers {
        let x = g.x(marker.at);
        if marker.at < 0.0
            || !shows(x)
            || notes.rows.iter().any(|note| {
                let original = &note.marker;
                marker.note == original.note
                    && marker.region == original.region
                    && marker.items == original.items
            })
        {
            continue;
        }
        if edit::plain(marker) {
            // A little flag pole, pointing at its moment.
            let foot = area.top() + PINS + 5.0;
            let flag = vec![
                pos2(x - 4.5, foot - 11.0),
                pos2(x + 4.5, foot - 11.0),
                pos2(x + 4.5, foot - 5.0),
                pos2(x, foot),
                pos2(x - 4.5, foot - 5.0),
            ];
            painter.add(Shape::convex_polygon(flag, ACCENT, Stroke::NONE));
            continue;
        }
        let color = if marker.done { TEXT_MUTED } else { WARN };
        painter.circle_filled(Pos2::new(x, area.top() + PINS), 4.0, color);
    }
    for note in &notes.rows {
        let x = g.x(note.marker.at);
        if !shows(x) {
            continue;
        }
        let color = match note.state {
            State::Working => ACCENT,
            State::Done => OK,
            State::Failed => BAD,
            State::Undone => TEXT_MUTED,
            State::Queued | State::Unknown => WARN,
        };
        painter.circle_filled(Pos2::new(x, area.top() + PINS), 4.5, color);
    }
}

/// Words with numbers that change while people look at them.
fn numbers(painter: &egui::Painter, words: &str, size: f32, color: Color32) -> Arc<egui::Galley> {
    let font = FontId::proportional(size);
    painter.layout_job(kit::digits(painter.ctx(), words, font, color))
}

/// The time that `x` is held at while something is dragged.
pub(super) fn guide(painter: &egui::Painter, x: f32, width: f32, color: Color32) {
    let view = painter.clip_rect();
    painter.vline(x, view.y_range(), Stroke::new(width, color));
}

/// Names what letting go would do, above the dragged item and never cut off by its size.
pub(super) fn label(painter: &egui::Painter, view: Rect, item: Rect, text: String) {
    let galley = numbers(painter, &text, 12.0, TEXT);
    let size = galley.size() + Vec2::new(12.0, 6.0);
    let min = Pos2::new(
        item.left().min(view.right() - size.x).max(view.left()),
        (item.top() - size.y - 4.0).max(view.top()),
    );
    let pill = Rect::from_min_size(min, size);
    painter.rect_filled(pill, 5, BG_APP);
    painter.galley(pill.min + Vec2::new(6.0, 3.0), galley, TEXT);
}

/// Says beside the pointer what letting go would do.
pub(super) fn hint(painter: &egui::Painter, view: Rect, pointer: Pos2, text: String) {
    let below = Rect::from_min_size(pointer + Vec2::new(12.0, 34.0), Vec2::ZERO);
    label(painter, view, below, text);
}

/// The place something would take.
pub(super) fn place(painter: &egui::Painter, rect: Rect) {
    painter.rect(
        body(rect),
        ITEM_RADIUS,
        ACCENT.gamma_multiply(0.25),
        Stroke::new(2.0, ACCENT),
        StrokeKind::Inside,
    );
}

/// The style items of a track, folded into one block that opens. True when it was pressed.
pub(super) fn looks(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    rect: Rect,
    track: &Track,
    count: usize,
    expanded: bool,
) -> bool {
    let id = ui.make_persistent_id(("look-group", &track.id));
    let action = if expanded {
        "Collapse style items"
    } else {
        "Expand style items"
    };
    let response = ui
        .interact(rect, id, egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(action);
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::Role::Button,
            true,
            expanded,
            format!("{action}, {count} on {}", track.name),
        )
    });
    let rect = body(rect);
    painter.rect_filled(rect, ITEM_RADIUS, TRACK_EFFECT);
    if response.hovered() {
        let edge = Stroke::new(1.5, TEXT);
        painter.rect_stroke(rect, ITEM_RADIUS, edge, StrokeKind::Inside);
    }
    kit::ring(ui, &response, rect, ITEM_RADIUS);
    let caret = if expanded {
        Icon::CARET_DOWN
    } else {
        Icon::CARET_RIGHT
    };
    let painter = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
    let at = rect.left_center();
    caret
        .size(12.0)
        .paint(&painter, at + Vec2::new(11.0, 0.0), TEXT);
    painter.text(
        at + Vec2::new(21.0, 0.0),
        Align2::LEFT_CENTER,
        count.to_string(),
        theme::medium(11.5),
        TEXT,
    );
    response.clicked()
}
