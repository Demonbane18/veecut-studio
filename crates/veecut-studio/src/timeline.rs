//! Timeline gestures preview locally and emit editor operations only on release.

use std::{
    collections::{HashMap, HashSet},
    time::Instant,
};

use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Stroke, StrokeKind, Vec2, emath};
use veecut_engine::{
    ops::{self, Op},
    project::*,
};

use crate::icons::{self, Icon};
use crate::kit;
use crate::landing::{Diff, Landing, Moments, Seam};
use crate::notes::{Notes, State};
use crate::strips::Pictures;
use crate::theme::{self, *};

/// What each track is, and whether it is seen or heard.
const GUTTER: f32 = 68.0;
const RULER: f32 = 28.0;
/// Where notes stand on the ruler, from its top.
const PINS: f32 = RULER - 6.0;
const BASE_PPS: f32 = 50.0;
const EDGE: f32 = 7.0;
const FIT_PADDING: f32 = 32.0;
const MAX_ZOOM: f32 = 100.0;
const LOOK_LANE: f32 = 30.0;
/// Between two rows, half above and half below an item.
const ROW_GAP: f32 = 8.0;
const ITEM_RADIUS: u8 = 6;
/// The bars of a sound, on any track's colour.
const WAVE: Color32 = Color32::from_rgba_premultiplied(120, 120, 120, 120);
/// A clip narrower than this keeps a plain fill.
const PICTURE_FROM: f32 = 24.0;
const ZOOM_STEP: f32 = 1.7;
/// Zoom keys and buttons cover nine tenths of the way in this many seconds.
const ZOOM_EASE: f32 = 0.12;
/// A drag this close to a side edge scrolls the timeline, at most this many points a second.
const EDGE_ZONE: f32 = 32.0;
const EDGE_SPEED: f32 = 720.0;
/// Where a playhead that had left the view reappears, as a share of its width.
const REVEAL_AT: f32 = 0.1;

/// Something from the browser on its way to the timeline, which shows where it will land and what
/// letting go does. A transition's payload is its [`TransitionKind`]; it lands on a cut.
pub(crate) struct Dragged {
    /// What the hover says.
    pub name: String,
    /// The kind of track it goes on.
    pub onto: TrackKind,
    /// How long it will be, to find it a track with room.
    pub seconds: f64,
    /// The edit, from the second and the track it is let go at. Without a track the usual one.
    pub ops: Box<dyn Fn(f64, Option<&str>) -> Vec<Op> + Send + Sync>,
}

pub(crate) struct Timeline {
    /// The selected cut, by the main clip after it.
    pub(crate) cut: Option<String>,
    zoom: f32,
    /// The zoom that shows the whole edit.
    fit: f32,
    /// What the zoom keys and buttons asked for since the last frame.
    zoom_factor: f32,
    zooming: Option<ZoomEase>,
    panning: Option<Pan>,
    fitted: bool,
    pub snapping: bool,
    scroll_x: f32,
    gesture: Option<Gesture>,
    /// The trim that letting go of the dragged edge would make.
    pub(crate) trim: Option<Op>,
    scrubbing: bool,
    expanded_looks: HashSet<String>,
    rows: Vec<TrackRows>,
    clicked_note: Option<u64>,
    pub(crate) ask_selection: bool,
    pub(crate) highlight_range: Option<(f64, f64)>,
    geometry: Option<Geometry>,
    landing: Option<Landing>,
    /// Where a drag let its items go, which is where the edit it made should start from.
    dropped: Vec<(String, f64, f64)>,
    /// What agents changed since the last edit made here, and where they took time out.
    marks: HashSet<String>,
    seams: Vec<Seam>,
    /// What the project's files look like, by asset.
    pub(crate) pictures: HashMap<String, Pictures>,
}

impl Default for Timeline {
    fn default() -> Self {
        Self {
            cut: None,
            zoom: 1.0,
            fit: 1.0,
            zoom_factor: 1.0,
            zooming: None,
            panning: None,
            fitted: true,
            snapping: true,
            scroll_x: 0.0,
            gesture: None,
            trim: None,
            scrubbing: false,
            expanded_looks: HashSet::new(),
            rows: Vec::new(),
            clicked_note: None,
            ask_selection: false,
            highlight_range: None,
            geometry: None,
            landing: None,
            dropped: Vec::new(),
            marks: HashSet::new(),
            seams: Vec::new(),
            pictures: HashMap::new(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EditMode {
    Move,
    Left,
    Right,
}

struct Gesture {
    item: String,
    mode: EditMode,
    press: Pos2,
    press_time: f64,
    active: bool,
    row_offset: f32,
    /// Letting go leaves only this item selected; until then the press keeps the group.
    alone: bool,
    /// The time an edge snapped to, and since when.
    snapped: Option<(f64, Instant)>,
}

/// A zoom step or Fit on its way.
struct ZoomEase {
    /// None is Fit, which follows the window.
    to: Option<f32>,
    /// A time and how far from the left of the tracks it is drawn. It stays there.
    hold: Option<(f64, f32)>,
}

struct Pan {
    from: f32,
    to: f32,
    since: Instant,
}

/// Where the last frame drew the timeline: what a file dropped from outside lands on.
#[derive(Clone, Copy)]
struct Geometry {
    panel: Rect,
    /// The visible part of the track rows, right of the track names.
    tracks: Rect,
    /// The top of the scrolled canvas, the x of time zero and pixels per second.
    top: f32,
    origin: f32,
    pps: f32,
    duration: f64,
}

impl Timeline {
    pub fn zoom_in(&mut self) {
        self.zoom_factor *= ZOOM_STEP;
    }

    pub fn zoom_out(&mut self) {
        self.zoom_factor /= ZOOM_STEP;
    }

    pub fn fit_zoom(&mut self) {
        self.zoom_factor = 1.0;
        if !self.fitted {
            self.zooming = Some(ZoomEase {
                to: None,
                hold: None,
            });
        }
    }

    /// How close it is, from 0, the whole edit, to 1, single frames.
    pub(crate) fn zoom_level(&self) -> f32 {
        let going = self.zooming.as_ref().map(|ease| ease.to);
        let zoom = going.map_or(self.zoom, |to| to.unwrap_or(self.fit));
        let whole = (MAX_ZOOM / self.fit).ln();
        if whole > 0.0 {
            ((zoom / self.fit).ln() / whole).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    pub(crate) fn set_zoom_level(&mut self, level: f32) {
        if level <= 0.0 {
            self.fit_zoom();
            return;
        }
        let hold = self.zooming.take().and_then(|ease| ease.hold);
        self.zooming = Some(ZoomEase {
            to: Some(self.fit * (MAX_ZOOM / self.fit).powf(level)),
            hold,
        });
    }

    /// Whether `at` is, or is about to be, inside the visible width of the tracks.
    fn shows(&self, at: f64) -> bool {
        self.geometry.is_none_or(|g| {
            let left = self.panning.as_ref().map_or(self.scroll_x, |pan| pan.to);
            let x = time_to_x(at, -left, g.pps);
            (0.0..=g.tracks.width()).contains(&x)
        })
    }

    /// The scroll that puts `at` near the left, without empty space past the end of the edit.
    fn scroll_for(&self, at: f64) -> f32 {
        self.geometry.map_or(0.0, |g| {
            let width = g.tracks.width();
            let last = time_to_x(g.duration, 0.0, g.pps) + FIT_PADDING - width;
            (time_to_x(at, 0.0, g.pps) - width * REVEAL_AT)
                .min(last)
                .max(0.0)
        })
    }

    /// Leave the zoom alone. Pan only when a jump would land off screen.
    pub(crate) fn reveal(&mut self, at: f64) {
        if !self.fitted && !self.shows(at) {
            self.panning = Some(Pan {
                from: self.scroll_x,
                to: self.scroll_for(at),
                since: Instant::now(),
            });
        }
    }

    /// Playback moved the playhead. When it runs out of the view the view turns the page; a
    /// playhead someone scrolled away from stays where it is until the next Play or seek.
    pub(crate) fn follow(&mut self, before: f64, now: f64) {
        if !self.fitted && self.gesture.is_none() && self.shows(before) && !self.shows(now) {
            self.panning = None;
            self.scroll_x = self.scroll_for(now);
        }
    }

    /// Settles zoom and scroll for this frame: Fit, then the wheel and pinch at the pointer, then
    /// what keys and buttons asked for around the playhead, then a pan.
    fn move_view(&mut self, ui: &egui::Ui, area: Rect, duration: f64, playhead: f64) {
        let ctx = ui.ctx();
        let view = (area.width() - GUTTER).max(1.0);
        let fit = fit_zoom(area.width(), duration);
        self.fit = fit;
        if self.fitted {
            self.zoom = fit;
            self.scroll_x = 0.0;
        }
        let by = std::mem::replace(&mut self.zoom_factor, 1.0);
        if by != 1.0 {
            let ease = self.zooming.take();
            let from = ease.as_ref().and_then(|ease| ease.to).unwrap_or(self.zoom);
            self.zooming = Some(ZoomEase {
                to: Some((from * by).clamp(f32::MIN_POSITIVE, MAX_ZOOM)),
                hold: ease.and_then(|ease| ease.hold),
            });
        }
        let (pinch, scrolled, pointer) = ui.input(|i| {
            (
                i.zoom_delta(),
                i.smooth_scroll_delta().x != 0.0,
                i.pointer.hover_pos().filter(|pos| area.contains(*pos)),
            )
        });
        if let Some(pos) = pointer
            && pinch != 1.0
            && self.gesture.is_none()
            && !self.scrubbing
            && ui.rect_contains_pointer(area)
        {
            let x = (pos.x - area.left() - GUTTER).max(0.0);
            let zoom = (self.zoom * pinch).clamp(f32::MIN_POSITIVE, MAX_ZOOM);
            self.scroll_x = ((self.scroll_x + x) * zoom / self.zoom - x).max(0.0);
            self.zoom = zoom;
            self.fitted = false;
            (self.zooming, self.panning) = (None, None);
        } else if let Some(ease) = self.zooming.take() {
            self.panning = None;
            let pps = BASE_PPS * self.zoom;
            let (at, x) = ease.hold.unwrap_or_else(|| {
                let x = time_to_x(playhead, -self.scroll_x, pps);
                if (0.0..=view).contains(&x) {
                    (playhead, x)
                } else {
                    (x_to_time(view * 0.5, -self.scroll_x, pps), view * 0.5)
                }
            });
            let to = ease.to.unwrap_or(fit);
            let left = (to / self.zoom).ln();
            let share = if theme::still(ctx) || left.abs() < 5e-4 {
                1.0
            } else {
                let dt = ui.input(|i| i.stable_dt).min(1.0 / 30.0);
                emath::exponential_smooth_factor(0.9, ZOOM_EASE, dt)
            };
            // Fit also moves the held time to where Fit draws it.
            let x = ease.to.map_or(
                emath::lerp(x..=time_to_x(at, 0.0, BASE_PPS * fit), share),
                |_| x,
            );
            self.zoom = if share < 1.0 {
                self.zoom * (left * share).exp()
            } else {
                to
            };
            self.scroll_x = (time_to_x(at, 0.0, BASE_PPS * self.zoom) - x).max(0.0);
            self.fitted = share == 1.0 && ease.to.is_none();
            if share < 1.0 {
                self.zooming = Some(ZoomEase {
                    hold: Some((at, x)),
                    ..ease
                });
                ctx.request_repaint();
            }
        }
        if scrolled && pointer.is_some() {
            self.panning = None;
        }
        if let Some(pan) = &self.panning {
            let t = theme::glide(ctx, pan.since, theme::STANDARD);
            self.scroll_x = emath::lerp(pan.from..=pan.to, t);
            if t == 1.0 {
                self.panning = None;
            }
        }
    }

    /// Scrolls while something is dragged near a side edge, faster further out.
    fn edge_scroll(&mut self, ui: &egui::Ui) {
        let dragging = self.scrubbing
            || self.gesture.as_ref().is_some_and(|gesture| gesture.active)
            || egui::DragAndDrop::has_any_payload(ui.ctx());
        let (Some(tracks), true, false) = (self.tracks(), dragging, self.fitted) else {
            return;
        };
        let (pointer, dt) = ui.input(|i| (i.pointer.interact_pos(), i.stable_dt));
        let Some(pos) = pointer.filter(|pos| {
            // A file card on its way to the timeline must be over it.
            self.scrubbing || self.gesture.is_some() || tracks.contains(*pos)
        }) else {
            return;
        };
        let speed = edge_speed(pos.x, tracks.x_range());
        if speed != 0.0 {
            self.scroll_x = (self.scroll_x + speed * dt.min(1.0 / 30.0)).max(0.0);
            self.panning = None;
            ui.ctx().request_repaint();
        }
    }

    /// The height that shows every track.
    pub fn height(project: &Project) -> f32 {
        let rows = ordered_tracks(project).map(|(_, track)| {
            let (base, look) = collapsed_row(track, false);
            base + if look.is_some() { LOOK_LANE } else { 0.0 }
        });
        // With room for the horizontal scrollbar when zoomed in.
        RULER + rows.sum::<f32>() + 14.0
    }

    /// The edit changed from `old` to `new`: items glide from where they were drawn to where they
    /// are now. What an agent changed also stays marked until the next edit made here. Returns
    /// where each moment of the old edit went.
    pub(crate) fn landed(&mut self, old: &Project, new: &Project, by_agent: bool) -> Moments {
        let seconds = if by_agent {
            theme::LARGE
        } else {
            theme::STANDARD
        };
        let current = self.landing.take().map(|landing| {
            let t = theme::ease(landing.since.elapsed().as_secs_f32(), landing.seconds);
            (landing, t)
        });
        let mut diff = Diff::new(old, new, seconds, |item| match &current {
            Some((landing, t)) => landing.place(item, *t),
            None => (item.start, item.duration),
        });
        self.landing = diff.landing.take();
        if let Some(landing) = &mut self.landing {
            for (id, start, duration) in self.dropped.drain(..) {
                landing.begin_at(id, start, duration);
            }
        }
        if by_agent {
            self.marks.retain(|id| new.find(id).is_some());
            self.marks.extend(diff.changed);
            for seam in &mut self.seams {
                seam.at = diff.moments.follow(seam.at);
            }
            self.seams.extend(diff.seams);
            self.seams.sort_by(|a, b| a.at.total_cmp(&b.at));
            // Two cuts that meet are one place.
            self.seams.dedup_by(|next, seam| {
                let same = next.at - seam.at < 1e-3;
                if same {
                    seam.removed += next.removed;
                }
                same
            });
        } else {
            self.clear_marks();
        }
        diff.moments
    }

    pub(crate) fn clear_marks(&mut self) {
        self.marks.clear();
        self.seams.clear();
    }

    /// The time of the first thing an agent changed.
    pub(crate) fn first_change(&self, project: &Project) -> Option<f64> {
        let marks = self.marks.iter().filter_map(|id| project.item(id));
        marks
            .map(|item| item.start)
            .chain(self.seams.iter().map(|seam| seam.at))
            .min_by(f64::total_cmp)
    }

    /// Ends the drag of an item or its edge without changing it. False when there was none.
    pub(crate) fn cancel_drag(&mut self) -> bool {
        self.gesture.take().is_some()
    }

    /// The playhead is being dragged.
    pub(crate) fn scrubbing(&self) -> bool {
        self.scrubbing
    }

    pub fn take_clicked_note(&mut self) -> Option<u64> {
        self.clicked_note.take()
    }

    /// The panel the timeline was last drawn in.
    pub(crate) fn panel(&self) -> Option<Rect> {
        self.geometry.map(|geometry| geometry.panel)
    }

    /// The visible track rows.
    pub(crate) fn tracks(&self) -> Option<Rect> {
        self.geometry.map(|geometry| geometry.tracks)
    }

    /// The x of `time` on the timeline as last drawn.
    pub(crate) fn x_at(&self, time: f64) -> Option<f32> {
        self.geometry
            .map(|geometry| time_to_x(time, geometry.origin, geometry.pps))
    }

    /// The track (index) under `pos` and the time a file dropped there will start at.
    pub(crate) fn spot(&self, project: &Project, pos: Pos2) -> Option<(usize, f64)> {
        let geometry = self
            .geometry
            .filter(|geometry| geometry.tracks.contains(pos))?;
        let (index, time) = track_at(
            project,
            &self.rows,
            geometry.top,
            geometry.origin,
            geometry.pps,
            pos,
        )?;
        Some((index, landing(&project.tracks[index], time)))
    }

    /// The visible vertical span of track `index`'s row, as last drawn.
    pub(crate) fn row_span(&self, project: &Project, index: usize) -> Option<egui::Rangef> {
        let geometry = self.geometry?;
        let mut row_top = geometry.top + RULER;
        for (i, _) in ordered_tracks(project) {
            let row_bottom = row_top + self.rows.get(i)?.height();
            if i == index {
                let visible = geometry.tracks.y_range();
                let span = egui::Rangef::new(row_top.max(visible.min), row_bottom.min(visible.max));
                return (span.min < span.max).then_some(span);
            }
            row_top = row_bottom;
        }
        None
    }

    pub(crate) fn show(
        &mut self,
        ui: &mut egui::Ui,
        project: &Project,
        selection: &mut HashSet<String>,
        playhead: &mut f64,
        waveforms: &HashMap<String, Vec<f32>>,
        notes: &Notes,
    ) -> Vec<Op> {
        let mut changes = Vec::new();
        self.clicked_note = None;
        self.ask_selection = false;
        self.trim = None;
        self.dropped.clear();
        let panel = ui.max_rect();
        let area = ui.available_rect_before_wrap();
        let duration = project.duration();
        let settle = self.landing.take().and_then(|landing| {
            let t = theme::glide(ui.ctx(), landing.since, landing.seconds);
            (t < 1.0).then_some((landing, t))
        });
        let shown = settle
            .as_ref()
            .map_or(duration, |(landing, t)| landing.duration(duration, *t));
        self.move_view(ui, area, shown, *playhead);
        let pps = BASE_PPS * self.zoom;
        let end = GUTTER + time_to_x(shown.max(*playhead), 0.0, pps);
        // Leave room to extend the last clip when zoomed in, but no scrollbar at Fit.
        let width = if end + 12.0 <= area.width() {
            area.width()
        } else {
            end + (10.0 * pps).max(12.0)
        };
        self.rows
            .resize_with(project.tracks.len(), TrackRows::default);
        // An empty track shows only while there is something in the air that could land on it.
        let dropping = egui::DragAndDrop::has_any_payload(ui.ctx())
            || ui.input(|input| !input.raw.hovered_files.is_empty());
        for (track, rows) in project.tracks.iter().zip(&mut self.rows) {
            rows.update(track, self.expanded_looks.contains(&track.id), dropping);
        }
        let height = RULER + self.rows.iter().map(TrackRows::height).sum::<f32>();
        let scroll = egui::ScrollArea::both()
            .id_salt("timeline-scroll")
            .auto_shrink([false, false])
            .horizontal_scroll_offset(self.scroll_x)
            .scroll_source(egui::scroll_area::ScrollSource {
                mouse_wheel: true,
                ..egui::scroll_area::ScrollSource::SCROLL_BAR
            })
            .show_viewport(ui, |ui, viewport| {
                // Whole points: a hair too tall would bring up a scrollbar.
                let (canvas, response) = ui.allocate_exact_size(
                    Vec2::new(width, height.max(viewport.height().floor())),
                    egui::Sense::click_and_drag(),
                );
                let origin = canvas.left() + GUTTER;
                let gutter_left = canvas.left() + viewport.left();
                let visible = canvas.intersect(ui.clip_rect());
                let time_clip = Rect::from_min_max(
                    Pos2::new((gutter_left + GUTTER).max(visible.left()), visible.top()),
                    visible.max,
                );
                self.geometry = Some(Geometry {
                    panel,
                    tracks: Rect::from_min_max(
                        Pos2::new(time_clip.left(), time_clip.top().max(canvas.top() + RULER)),
                        time_clip.max,
                    ),
                    top: canvas.top(),
                    origin,
                    pps,
                    duration,
                });
                let painter = ui.painter().with_clip_rect(time_clip);
                let pointer = ui.input(|i| i.pointer.interact_pos());
                let inside =
                    pointer.is_some_and(|p| time_clip.contains(p)) && response.contains_pointer();
                let pressed = ui.input(|i| i.pointer.primary_pressed());
                let released = ui.input(|i| i.pointer.primary_released());
                let down = ui.input(|i| i.pointer.primary_down());
                let shift = ui.input(|i| i.modifiers.shift);
                let additive = ui.input(|i| i.modifiers.shift || i.modifiers.command);
                let payload = egui::DragAndDrop::payload::<String>(ui.ctx());
                let mut hovered_item = None;
                let mut hovered_track = None;
                let mut over_group = false;
                // What a dragged item takes along: the rest of the selection, except main clips,
                // which sit back to back.
                let mut group = Vec::new();
                let dragging = self.scrubbing || self.gesture.is_some() || payload.is_some();

                let mut top = canvas.top() + RULER;
                for (index, track) in ordered_tracks(project) {
                    let rows = &self.rows[index];
                    let height = rows.height();
                    let row_rect = Rect::from_min_max(
                        Pos2::new(origin, top),
                        Pos2::new(canvas.right(), top + height),
                    );
                    if !row_rect.intersects(time_clip) {
                        top += height;
                        continue;
                    }
                    if height > 0.0 && track.items.is_empty() {
                        let place = row_rect.shrink2(Vec2::new(0.0, ROW_GAP / 2.0));
                        painter.rect_filled(place, ITEM_RADIUS, BG_RAISED);
                    }
                    let mut painter = painter.clone();
                    if track.hidden || track.muted {
                        painter.multiply_opacity(0.4);
                    }
                    if inside && pointer.is_some_and(|p| row_rect.contains(p)) {
                        hovered_track = Some(track);
                    }
                    let item_height = rows.item_height;
                    if let Some(group) = rows.look {
                        let group_top = top + rows.base_height;
                        let group_rect =
                            item_rect(group.start, group.end, group_top, LOOK_LANE, origin, pps);
                        let hit_rect = Rect::from_min_max(
                            group_rect.min,
                            Pos2::new(
                                group_rect.right().max(group_rect.left() + 48.0),
                                group_rect.bottom(),
                            ),
                        )
                        .intersect(time_clip);
                        if hit_rect.is_positive() {
                            over_group |= pointer.is_some_and(|p| hit_rect.contains(p));
                            let expanded = self.expanded_looks.contains(&track.id);
                            if paint_look_group(
                                ui,
                                &painter,
                                hit_rect,
                                track,
                                group.count,
                                expanded,
                            ) {
                                if expanded {
                                    self.expanded_looks.remove(&track.id);
                                    for item in track.items.iter().filter(|item| is_look(item)) {
                                        selection.remove(&item.id);
                                    }
                                } else {
                                    self.expanded_looks.insert(track.id.clone());
                                }
                                self.gesture = None;
                                ui.ctx().request_repaint();
                            }
                        }
                    }
                    if let Some((landing, t)) = &settle {
                        // What was removed fades in the first half of the way.
                        let left = 1.0 - t / theme::ease(0.5, 1.0);
                        for gone in landing.gone.iter().filter(|gone| gone.track == track.id) {
                            let end = gone.start + gone.duration;
                            let rect = item_rect(gone.start, end, top, item_height, origin, pps);
                            painter.rect_stroke(
                                rect,
                                ITEM_RADIUS,
                                Stroke::new(1.0, TEXT_MUTED.gamma_multiply(left.max(0.0))),
                                StrokeKind::Inside,
                            );
                        }
                    }
                    let regular = track
                        .items
                        .iter()
                        .filter(|item| !is_look(item))
                        .map(|item| (item, 0.0));
                    let generated = rows.look_items.iter().map(|&(index, lane)| {
                        (
                            &track.items[index],
                            rows.base_height + LOOK_LANE + lane as f32 * item_height,
                        )
                    });
                    for (item, row_offset) in regular.chain(generated) {
                        let rect = item_rect(
                            item.start,
                            item.end(),
                            top + row_offset,
                            item_height,
                            origin,
                            pps,
                        );
                        let hovered = pointer.filter(|p| inside && rect.contains(*p));
                        if hovered.is_some() {
                            hovered_item = Some((track, item, rect, row_offset));
                        }
                        if self.gesture.is_some()
                            && track.kind != TrackKind::Main
                            && selection.contains(&item.id)
                        {
                            group.push((item, rect));
                        }
                        // Clicks go by where the item is, not by where it is drawn on the way.
                        let drawn = settle.as_ref().map_or(rect, |(landing, t)| {
                            let (start, duration) = landing.place(item, *t);
                            item_rect(
                                start,
                                start + duration,
                                top + row_offset,
                                item_height,
                                origin,
                                pps,
                            )
                        });
                        if drawn.intersects(time_clip) {
                            let handle = hovered
                                .filter(|_| !dragging)
                                .map(|pos| edge_mode(rect, pos.x));
                            let fresh = settle
                                .as_ref()
                                .filter(|(landing, _)| landing.is_fresh(item))
                                .map(|(_, t)| {
                                    let mut painter = painter.clone();
                                    painter.set_opacity(*t);
                                    painter
                                });
                            let painter = fresh.as_ref().unwrap_or(&painter);
                            paint_item(
                                painter,
                                drawn,
                                item,
                                project,
                                track.kind,
                                selection.contains(&item.id),
                                handle,
                                pps,
                                waveforms,
                                &self.pictures,
                            );
                            if self.marks.contains(&item.id) {
                                let bar = drawn.shrink2(Vec2::new(2.0, 0.0));
                                painter.rect_filled(
                                    bar.with_max_y(bar.top() + 3.0)
                                        .translate(Vec2::new(0.0, 1.0)),
                                    1.5,
                                    OK,
                                );
                            }
                            if let Some((landing, t)) = &settle
                                && landing.is_half(item)
                            {
                                painter.rect_stroke(
                                    drawn,
                                    ITEM_RADIUS,
                                    Stroke::new(2.0, TEXT.gamma_multiply(1.0 - t)),
                                    StrokeKind::Inside,
                                );
                            }
                        }
                    }
                    if track.kind == TrackKind::Main {
                        paint_seams(&painter, &self.seams, top..=top + height, origin, pps);
                    }
                    top += height;
                }

                paint_ruler(&painter, canvas, origin, pps, project, notes);
                let near = pointer.filter(|p| inside && (p.y - canvas.top() - PINS).abs() <= 7.0);
                let pin = near.and_then(|pos| {
                    notes
                        .rows
                        .iter()
                        .rev()
                        .map(|note| (note, (pos.x - time_to_x(note.marker.at, origin, pps)).abs()))
                        .filter(|(_, distance)| *distance <= 6.0)
                        .min_by(|a, b| a.1.total_cmp(&b.1))
                        .map(|(note, _)| note)
                });
                let marker = pin.map(|note| &note.marker).or_else(|| {
                    let x = near?.x;
                    let mut markers = project.markers.iter().filter(|marker| marker.at >= 0.0);
                    markers.find(|marker| (x - time_to_x(marker.at, origin, pps)).abs() <= 6.0)
                });
                if let Some(marker) = marker {
                    response.clone().on_hover_text(&marker.note);
                }
                if pressed && inside && !over_group && payload.is_none() {
                    if pointer.is_some_and(|p| p.y < canvas.top() + RULER) {
                        self.gesture = None;
                        if let Some(note) = pin {
                            self.clicked_note = Some(note.id);
                            self.scrubbing = false;
                        } else {
                            self.scrubbing = true;
                        }
                    } else if !self.scrubbing {
                        if let (Some((_, item, rect, row_offset)), Some(pos)) =
                            (hovered_item, pointer)
                        {
                            if additive {
                                if !selection.insert(item.id.clone()) {
                                    selection.remove(&item.id);
                                }
                            } else if !selection.contains(&item.id) {
                                selection.clear();
                                selection.insert(item.id.clone());
                            }
                            self.gesture = Some(Gesture {
                                item: item.id.clone(),
                                mode: edge_mode(rect, pos.x),
                                press: pos,
                                press_time: x_to_time(pos.x, origin, pps),
                                active: false,
                                row_offset,
                                alone: !additive,
                                snapped: None,
                            });
                        } else if !additive {
                            selection.clear();
                        }
                    }
                }

                if self.scrubbing {
                    if (down || released)
                        && let Some(pos) = pointer
                    {
                        *playhead = x_to_time(pos.x, origin, pps).min(duration);
                    }
                    if !down {
                        self.scrubbing = false;
                    }
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                } else if let Some(gesture) = &mut self.gesture {
                    if let Some(pos) = pointer {
                        gesture.active |= pos.distance(gesture.press) >= 5.0;
                        if gesture.active
                            && let Some((ti, ii)) = project.find(&gesture.item)
                        {
                            let track = &project.tracks[ti];
                            let item = &track.items[ii];
                            let delta = x_to_time(pos.x, origin, pps) - gesture.press_time;
                            let reorder =
                                gesture.mode == EditMode::Move && track.kind == TrackKind::Main;
                            let together = gesture.mode == EditMode::Move
                                && group.len() > 1
                                && group.iter().any(|(other, _)| other.id == item.id);
                            // A main clip lands on a cut wherever it is let go.
                            let snap = self.snapping && !shift && !reorder;
                            let still = |other: &Item| !(together && selection.contains(&other.id));
                            let (mut start, mut end, mut target) = edit_bounds(
                                project,
                                item,
                                gesture.mode,
                                delta,
                                *playhead,
                                pps,
                                snap.then_some(&still),
                            );
                            if together {
                                // Letting go keeps the group selected.
                                gesture.alone = false;
                                let first = group
                                    .iter()
                                    .map(|(other, _)| other.start)
                                    .fold(item.start, f64::min);
                                // The first one stops at the start of the edit, and all with it.
                                if start < item.start - first {
                                    start = item.start - first;
                                    end = start + item.duration;
                                    target = None;
                                }
                            }
                            let shift = start - item.start;
                            gesture.snapped = target.map(|at| match gesture.snapped {
                                Some(held) if held.0 == at => held,
                                _ => (at, Instant::now()),
                            });
                            if let Some((at, since)) = gesture.snapped {
                                let t = theme::glide(ui.ctx(), since, theme::MICRO);
                                painter.vline(
                                    time_to_x(at, origin, pps),
                                    canvas.top() + RULER..=canvas.bottom(),
                                    Stroke::new(emath::lerp(3.0..=1.0, t), TEXT),
                                );
                            }
                            let top = canvas.top()
                                + RULER
                                + ordered_tracks(project)
                                    .take_while(|(index, _)| *index != ti)
                                    .map(|(index, _)| self.rows[index].height())
                                    .sum::<f32>()
                                + gesture.row_offset;
                            let height = row_height(track);
                            let ghost = item_rect(start, end, top, height, origin, pps);
                            let others = group
                                .iter()
                                .filter(|(other, _)| together && other.id != item.id)
                                .map(|(_, rect)| {
                                    rect.translate(Vec2::new(shift as f32 * pps, 0.0))
                                });
                            for ghost in others.chain([ghost]) {
                                painter.rect(
                                    ghost,
                                    ITEM_RADIUS,
                                    ACCENT.gamma_multiply(0.25),
                                    Stroke::new(2.0, ACCENT),
                                    StrokeKind::Inside,
                                );
                            }
                            let mut index = None;
                            if reorder {
                                let midpoint = x_to_time(pos.x, origin, pps);
                                let at = track
                                    .items
                                    .iter()
                                    .filter(|i| i.id != item.id)
                                    .take_while(|i| i.start + i.duration * 0.5 < midpoint)
                                    .count();
                                index = Some(at);
                                let insertion = track
                                    .items
                                    .iter()
                                    .filter(|i| i.id != item.id)
                                    .nth(at)
                                    .map_or_else(
                                        || {
                                            track
                                                .items
                                                .iter()
                                                .filter(|i| i.id != item.id)
                                                .last()
                                                .map_or(0.0, Item::end)
                                        },
                                        |i| i.start,
                                    );
                                painter.vline(
                                    time_to_x(insertion, origin, pps),
                                    top..=top + height,
                                    Stroke::new(3.0, ACCENT),
                                );
                            }
                            let label = match index {
                                Some(at) => format!("Clip {} of {}", at + 1, track.items.len()),
                                None if together => {
                                    format!("{} items ({shift:+.2} s)", group.len())
                                }
                                None if gesture.mode == EditMode::Move => {
                                    format!("Starts at {}", fine_clock(start))
                                }
                                None => trim_label(end - start, item.duration),
                            };
                            drag_label(&painter, time_clip, ghost, label);
                            ui.ctx().set_cursor_icon(if gesture.mode == EditMode::Move {
                                egui::CursorIcon::Grabbing
                            } else {
                                egui::CursorIcon::ResizeHorizontal
                            });
                            let trim = |start, end| {
                                Some(Op::Trim {
                                    item: item.id.clone(),
                                    start,
                                    end,
                                })
                            };
                            self.trim = match gesture.mode {
                                EditMode::Left if (start - item.start).abs() > 1e-6 => {
                                    trim(Some(start), None)
                                }
                                EditMode::Right if (end - item.end()).abs() > 1e-6 => {
                                    trim(None, Some(end))
                                }
                                _ => None,
                            };
                            if released {
                                self.dropped = vec![(item.id.clone(), start, end - start)];
                                changes.extend(self.trim.take());
                                match gesture.mode {
                                    EditMode::Move if together => {
                                        if shift.abs() > 1e-6 {
                                            self.dropped.clear();
                                            for (other, _) in &group {
                                                let start = other.start + shift;
                                                let drop =
                                                    (other.id.clone(), start, other.duration);
                                                self.dropped.push(drop);
                                                changes.push(Op::Move {
                                                    item: other.id.clone(),
                                                    start: Some(start),
                                                    track: None,
                                                    index: None,
                                                });
                                            }
                                        }
                                    }
                                    EditMode::Move if index.is_some_and(|at| at != ii) => changes
                                        .push(Op::Move {
                                            item: item.id.clone(),
                                            start: None,
                                            track: None,
                                            index,
                                        }),
                                    EditMode::Move
                                        if index.is_none() && (start - item.start).abs() > 1e-6 =>
                                    {
                                        changes.push(Op::Move {
                                            item: item.id.clone(),
                                            start: Some(start),
                                            track: None,
                                            index: None,
                                        })
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                    if !down {
                        if gesture.alone && selection.len() > 1 {
                            selection.retain(|id| *id == gesture.item);
                        }
                        // A click (no drag) on a caption shows its frame, so the words in the
                        // inspector can be checked against the picture.
                        if !gesture.active
                            && let Some((ti, ii)) = project.find(&gesture.item)
                        {
                            let item = &project.tracks[ti].items[ii];
                            if matches!(item.body, ItemBody::Caption(_))
                                && !(item.start..item.end()).contains(playhead)
                            {
                                *playhead = item.start + (item.duration / 2.0).min(0.05);
                            }
                        }
                        self.gesture = None;
                    }
                } else if let Some((track, item, rect, _)) = hovered_item {
                    if let Some(pos) = pointer {
                        ui.ctx()
                            .set_cursor_icon(if edge_mode(rect, pos.x) == EditMode::Move {
                                egui::CursorIcon::Grab
                            } else {
                                egui::CursorIcon::ResizeHorizontal
                            });
                    }
                    response.clone().on_hover_text(format!(
                        "{}\n{} to {}",
                        item_tip(item, project, track.kind),
                        format_clock(item.start),
                        format_clock(item.end())
                    ));
                }

                let menu_id = ui.make_persistent_id("clip-menu");
                if response.secondary_clicked() {
                    if let Some((_, item, _, _)) = hovered_item {
                        selection.clear();
                        selection.insert(item.id.clone());
                        ui.data_mut(|data| data.insert_temp(menu_id, item.id.clone()));
                    } else {
                        ui.data_mut(|data| data.remove_temp::<String>(menu_id));
                    }
                }
                response.context_menu(|ui| {
                    let Some(id) = ui.data(|data| data.get_temp::<String>(menu_id)) else {
                        ui.close();
                        return;
                    };
                    let Some((ti, ii)) = project.find(&id) else {
                        ui.close();
                        return;
                    };
                    let track = &project.tracks[ti];
                    let item = &track.items[ii];
                    ui.set_width(190.0);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let mut row = |fits: bool, icon: Icon, words: &str| {
                        ui.add_enabled_ui(fits, |ui| kit::menu_row(ui, icon, words, "").clicked())
                            .inner
                    };
                    let ask = row(!track.hidden, Icon::CHAT_CIRCLE_DOTS, "Ask about this");
                    let split = row(can_split_at(item, *playhead), Icon::SCISSORS, "Split");
                    let copy = row(true, Icon::COPY, "Duplicate");
                    let delete = row(true, Icon::TRASH, "Delete");
                    if ask {
                        selection.clear();
                        selection.insert(id);
                        self.ask_selection = true;
                    } else if split {
                        changes.push(Op::Split {
                            at: *playhead,
                            track: Some(track.id.clone()),
                        });
                    } else if copy {
                        changes.push(Op::Duplicate { item: id });
                    } else if delete {
                        selection.remove(&id);
                        changes.push(Op::Delete { item: id });
                    }
                });

                if let (Some(asset_id), Some(track), Some(pos)) = (payload, hovered_track, pointer)
                {
                    if let Some(asset) = project.asset(asset_id.as_str()) {
                        if takes(track.kind, asset.kind) {
                            // The line and the time show where the clip will start, which on
                            // the main track is the next cut, not the pointer.
                            let at = landing(track, x_to_time(pos.x, origin, pps));
                            painter.vline(
                                time_to_x(at, origin, pps),
                                canvas.top() + RULER..=canvas.bottom(),
                                Stroke::new(2.0, ACCENT),
                            );
                            drop_label(&painter, time_clip, pos, format_clock(at));
                            if ui.input(|i| i.pointer.any_released()) {
                                egui::DragAndDrop::take_payload::<String>(ui.ctx());
                                changes.push(Op::AddClip {
                                    asset: asset_id.as_ref().clone(),
                                    track: Some(track.id.clone()),
                                    start: Some(at),
                                    index: None,
                                    src_in: 0.0,
                                    duration: None,
                                    frame: None,
                                    volume: None,
                                    duck: None,
                                });
                            }
                        } else {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::NotAllowed);
                            let words = "Use a video or audio track".into();
                            drop_label(&painter, time_clip, pos, words);
                        }
                    }
                }

                // A text preset dragged from the Text tab lands at the pointer's time, on the
                // hovered text track or else the default one.
                if let (Some(preset), Some(pos)) =
                    (egui::DragAndDrop::payload::<TextPreset>(ui.ctx()), pointer)
                    && inside
                {
                    let at = x_to_time(pos.x, origin, pps).clamp(0.0, project.duration());
                    let track = hovered_track.filter(|track| track.kind == TrackKind::Text);
                    painter.vline(
                        time_to_x(at, origin, pps),
                        canvas.top() + RULER..=canvas.bottom(),
                        Stroke::new(2.0, ACCENT),
                    );
                    let words = format!("{} at {}", preset.label(), format_clock(at));
                    drop_label(&painter, time_clip, pos, words);
                    if ui.input(|i| i.pointer.any_released()) {
                        egui::DragAndDrop::take_payload::<TextPreset>(ui.ctx());
                        let mut op = preset_text(*preset, at);
                        if let (Op::AddText { track: target, .. }, Some(track)) = (&mut op, track) {
                            *target = Some(track.id.clone());
                        }
                        changes.push(op);
                    }
                }

                // Any other card, the same way.
                if let (Some(card), Some(pos)) =
                    (egui::DragAndDrop::payload::<Dragged>(ui.ctx()), pointer)
                    && inside
                {
                    let at = x_to_time(pos.x, origin, pps).clamp(0.0, project.duration());
                    let track = hovered_track.filter(|track| track.kind == card.onto);
                    painter.vline(
                        time_to_x(at, origin, pps),
                        canvas.top() + RULER..=canvas.bottom(),
                        Stroke::new(2.0, ACCENT),
                    );
                    let words = format!("{} at {}", card.name, format_clock(at));
                    drop_label(&painter, time_clip, pos, words);
                    if ui.input(|i| i.pointer.any_released()) {
                        egui::DragAndDrop::take_payload::<Dragged>(ui.ctx());
                        changes.extend((card.ops)(at, track.map(|track| track.id.as_str())));
                    }
                }

                // A transition lands on the cut nearest to the pointer.
                if let (Some(kind), Some(pos)) = (
                    egui::DragAndDrop::payload::<TransitionKind>(ui.ctx()),
                    pointer,
                ) && inside
                    && let Some(item) = nearest_cut(project, x_to_time(pos.x, origin, pps))
                {
                    let fps = project.canvas.fps;
                    let duration = kind
                        .usual_length(fps)
                        .min(ops::longest(project, &item.id, *kind));
                    let transition = Transition {
                        kind: *kind,
                        duration,
                    };
                    let change = ops::one_cut(project, &item.id, Some(&transition));
                    let x = time_to_x(item.start, origin, pps);
                    let fits = change.cuts > 0;
                    let color = if fits { ACCENT } else { BAD };
                    painter.vline(
                        x,
                        canvas.top() + RULER..=canvas.bottom(),
                        Stroke::new(3.0, color),
                    );
                    let words = if fits {
                        format!("{} at {}", kind.label(), format_clock(item.start))
                    } else {
                        "Does not fit on this cut".into()
                    };
                    drop_label(&painter, time_clip, pos, words);
                    if ui.input(|i| i.pointer.any_released()) {
                        egui::DragAndDrop::take_payload::<TransitionKind>(ui.ctx());
                        if fits {
                            changes.extend(change.ops);
                            self.cut = Some(item.id.clone());
                        }
                    }
                }

                if let Some((from, to)) = self.highlight_range {
                    let left = time_to_x(from, origin, pps);
                    let right = time_to_x(to, origin, pps).max(left + 2.0);
                    let band = Rect::from_min_max(
                        Pos2::new(left, canvas.top()),
                        Pos2::new(right, canvas.bottom()),
                    );
                    painter.rect_filled(band, 0.0, ACCENT.linear_multiply(0.16));
                    painter.hline(band.x_range(), canvas.top() + 2.0, Stroke::new(4.0, ACCENT));
                    for edge in [left, right] {
                        painter.vline(edge, canvas.y_range(), Stroke::new(1.0, ACCENT));
                    }
                }
                let x = time_to_x(*playhead, origin, pps);
                // Its head is whole at time zero too.
                let over = time_clip.with_min_x(time_clip.left() - 8.0);
                let painter = ui.painter().with_clip_rect(if x < time_clip.left() - 1.0 {
                    Rect::NOTHING
                } else {
                    over
                });
                let line = canvas.top() + 8.0..=canvas.bottom();
                painter.vline(x, line, Stroke::new(2.0, PLAYHEAD));
                let head = Rect::from_center_size(
                    Pos2::new(x, canvas.top() + 13.0),
                    Vec2::new(12.0, 15.0),
                );
                painter.rect_filled(head, 4, PLAYHEAD);
                show_gutter(ui, canvas, gutter_left, project, &self.rows, &mut changes);
            });
        self.scroll_x = scroll.state.clamped_offset().x;
        self.landing = settle.map(|(landing, _)| landing);
        self.edge_scroll(ui);
        changes
    }
}

/// The rows from top to bottom: what lies over the main video with the topmost layer first, the
/// main video, then the sound.
fn ordered_tracks(project: &Project) -> impl Iterator<Item = (usize, &Track)> {
    let tracks = project.tracks.iter().enumerate();
    let of =
        |wanted: fn(TrackKind) -> bool| tracks.clone().filter(move |(_, track)| wanted(track.kind));
    of(|kind| !matches!(kind, TrackKind::Main | TrackKind::Audio))
        .rev()
        .chain(of(|kind| kind == TrackKind::Main))
        .chain(of(|kind| kind == TrackKind::Audio))
}

/// The main clip that starts at the cut nearest to `at`.
pub(crate) fn nearest_cut(project: &Project, at: f64) -> Option<&Item> {
    let cuts = project.main().items.iter().skip(1);
    cuts.min_by(|a, b| (a.start - at).abs().total_cmp(&(b.start - at).abs()))
}

/// Whether a file of `kind` may go on a `track` track. A Files card dragged onto a track and a
/// file dropped from outside follow the same rule.
pub(crate) fn takes(track: TrackKind, kind: AssetKind) -> bool {
    matches!(
        track,
        TrackKind::Main | TrackKind::Overlay | TrackKind::Audio
    ) && !(track == TrackKind::Audio && kind == AssetKind::Image)
        && kind != AssetKind::Lut
}

/// Where a clip dropped on `track` at `time` will start. The main track plays its clips back to
/// back, so the engine puts a new one at the next cut at or after `time`, or at the end; every
/// other track takes the time as it is.
pub(crate) fn landing(track: &Track, time: f64) -> f64 {
    if track.kind != TrackKind::Main {
        return time;
    }
    track
        .items
        .iter()
        .map(|item| item.start)
        // The same tolerance `add_clip` uses to find the cut.
        .find(|start| *start >= time - 1e-6)
        .unwrap_or_else(|| track.items.last().map_or(0.0, Item::end))
}

/// The track (index) under `pos` and the time under it. Rows stack under the ruler from the
/// canvas `top` in drawing order; time grows from `origin` at `pps` pixels per second.
fn track_at(
    project: &Project,
    rows: &[TrackRows],
    top: f32,
    origin: f32,
    pps: f32,
    pos: Pos2,
) -> Option<(usize, f64)> {
    let mut row_top = top + RULER;
    for (index, _) in ordered_tracks(project) {
        let row_bottom = row_top + rows.get(index)?.height();
        if (row_top..row_bottom).contains(&pos.y) {
            return Some((index, x_to_time(pos.x, origin, pps)));
        }
        row_top = row_bottom;
    }
    None
}

fn row_height(track: &Track) -> f32 {
    match track.kind {
        TrackKind::Main => 80.0,
        TrackKind::Overlay => 52.0,
        TrackKind::Audio => 38.0,
        TrackKind::Text | TrackKind::Captions => 30.0,
    }
}

fn is_look(item: &Item) -> bool {
    item.id.starts_with("look-")
}

#[derive(Clone, Copy)]
struct LookSpan {
    start: f64,
    end: f64,
    count: usize,
}

/// `landing` keeps room for an empty track.
fn collapsed_row(track: &Track, landing: bool) -> (f32, Option<LookSpan>) {
    let mut start = f64::INFINITY;
    let mut end = f64::NEG_INFINITY;
    let mut count = 0;
    for item in track.items.iter().filter(|item| is_look(item)) {
        start = start.min(item.start);
        end = end.max(item.end());
        count += 1;
    }
    let base = if count < track.items.len() || track.kind == TrackKind::Main {
        row_height(track)
    } else if landing && count == 0 {
        30.0
    } else {
        0.0
    };
    (base, (count > 0).then_some(LookSpan { start, end, count }))
}

#[derive(Default)]
struct TrackRows {
    base_height: f32,
    look: Option<LookSpan>,
    item_height: f32,
    lane_ends: Vec<f64>,
    look_items: Vec<(usize, usize)>,
}

impl TrackRows {
    fn update(&mut self, track: &Track, expanded: bool, landing: bool) {
        (self.base_height, self.look) = collapsed_row(track, landing);
        self.item_height = row_height(track);
        self.look_items.clear();
        self.lane_ends.clear();
        if expanded {
            // Items arrive in timeline order. Stack overlaps so every item can be selected.
            for (index, item) in track
                .items
                .iter()
                .enumerate()
                .filter(|(_, item)| is_look(item))
            {
                let lane = self
                    .lane_ends
                    .iter()
                    .position(|end| *end <= item.start)
                    .unwrap_or(self.lane_ends.len());
                if lane == self.lane_ends.len() {
                    self.lane_ends.push(item.end());
                } else {
                    self.lane_ends[lane] = item.end();
                }
                self.look_items.push((index, lane));
            }
        }
    }

    fn height(&self) -> f32 {
        self.base_height
            + if self.look.is_some() { LOOK_LANE } else { 0.0 }
            + self.lane_ends.len() as f32 * self.item_height
    }
}

fn fit_zoom(width: f32, duration: f64) -> f32 {
    ((width - GUTTER - FIT_PADDING).max(1.0) / (duration.max(1.0) as f32 * BASE_PPS)).min(MAX_ZOOM)
}

/// Points a second to scroll for a drag at `x`, over the visible tracks `view`.
fn edge_speed(x: f32, view: egui::Rangef) -> f32 {
    let depth = |past: f32| (past / EDGE_ZONE).clamp(0.0, 1.0);
    EDGE_SPEED * (depth(x - view.max + EDGE_ZONE) - depth(view.min + EDGE_ZONE - x))
}

fn time_to_x(time: f64, origin: f32, pps: f32) -> f32 {
    origin + (time * f64::from(pps)) as f32
}

fn x_to_time(x: f32, origin: f32, pps: f32) -> f64 {
    (f64::from(x - origin) / f64::from(pps)).max(0.0)
}

/// The target nearest to `time`, at most ten points away.
fn snap_time(time: f64, targets: impl Iterator<Item = f64>, pps: f32) -> Option<f64> {
    let mut best = None;
    let mut distance = 10.0 / f64::from(pps);
    for target in targets {
        let d = (time - target).abs();
        if target >= 0.0 && d <= distance + 1e-9 {
            best = Some(target);
            distance = d;
        }
    }
    best
}

/// Where a drag of `delta` seconds puts the item's start and end, and the time one of them
/// snapped to.
fn edit_bounds(
    project: &Project,
    item: &Item,
    mode: EditMode,
    delta: f64,
    playhead: f64,
    pps: f32,
    snap_to: Option<&dyn Fn(&Item) -> bool>,
) -> (f64, f64, Option<f64>) {
    let snap = |time| {
        let still = snap_to?;
        let targets = project
            .tracks
            .iter()
            .flat_map(|t| &t.items)
            .filter(|i| i.id != item.id && still(i))
            .flat_map(|i| [i.start, i.end()])
            .chain([0.0, playhead]);
        snap_time(time, targets, pps)
    };
    // Clamping can move an edge off what it snapped to.
    let edge = |raw: f64, min: f64, max: f64| {
        let target = snap(raw);
        let at = target.unwrap_or(raw).clamp(min, max.max(min));
        (at, target.filter(|target| *target == at))
    };
    match mode {
        EditMode::Move => {
            let raw = (item.start + delta).max(0.0);
            // Whichever of its two ends is nearer to something takes the item there.
            let start = snap(raw).map(|target| (target, target));
            let end = snap(raw + item.duration)
                .map(|target| (target - item.duration, target))
                .filter(|(start, _)| *start >= 0.0);
            let far = |(at, _): &(f64, f64)| (at - raw).abs();
            let best = start
                .into_iter()
                .chain(end)
                .min_by(|a, b| far(a).total_cmp(&far(b)));
            let start = best.map_or(raw, |(start, _)| start);
            (start, start + item.duration, best.map(|(_, target)| target))
        }
        EditMode::Left => {
            let min_duration = (1.0 / project.canvas.fps.max(1.0)).min(item.duration);
            let min = item
                .clip()
                .map_or(0.0, |c| (item.start - c.src_in / c.speed).max(0.0));
            let mut max = item.end() - min_duration;
            if let ItemBody::Caption(cap) = &item.body {
                if let Some(last) = cap.words.last() {
                    max = max.min(item.start + (last.start + last.end) * 0.5 - 1e-6);
                }
            }
            let (start, target) = edge(item.start + delta, min, max);
            (start, item.end(), target)
        }
        EditMode::Right => {
            let min_duration = (1.0 / project.canvas.fps.max(1.0)).min(item.duration);
            let mut min = item.start + min_duration;
            if let ItemBody::Caption(cap) = &item.body {
                if let Some(first) = cap.words.first() {
                    min = min.max(item.start + (first.start + first.end) * 0.5 + 1e-6);
                }
            }
            let max = item
                .clip()
                .and_then(|c| project.asset(&c.asset).map(|a| (a, c)))
                .filter(|(a, _)| a.kind != AssetKind::Image && a.duration > 0.0)
                .map_or(f64::INFINITY, |(a, c)| {
                    item.start + (a.duration - c.src_in) / c.speed
                });
            let (end, target) = edge(item.end() + delta, min, max);
            (item.start, end, target)
        }
    }
}

/// The new length and the change, to a hundredth of a second: "0:02.84 (-0.52 s)".
fn trim_label(duration: f64, before: f64) -> String {
    format!("{} ({:+.2} s)", fine_clock(duration), duration - before)
}

/// Names what letting go would do, above the dragged item and never cut off by its size.
fn drag_label(painter: &egui::Painter, view: Rect, item: Rect, text: String) {
    let galley = painter.layout_no_wrap(text, FontId::monospace(12.0), TEXT);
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
fn drop_label(painter: &egui::Painter, view: Rect, pointer: Pos2, text: String) {
    let below = Rect::from_min_size(pointer + Vec2::new(12.0, 34.0), Vec2::ZERO);
    drag_label(painter, view, below, text);
}

fn item_rect(start: f64, end: f64, top: f32, height: f32, origin: f32, pps: f32) -> Rect {
    let left = time_to_x(start, origin, pps);
    Rect::from_min_max(
        Pos2::new(left, top + ROW_GAP / 2.0),
        Pos2::new(
            time_to_x(end, origin, pps).max(left + 3.0),
            top + height - ROW_GAP / 2.0,
        ),
    )
}

fn edge_mode(rect: Rect, x: f32) -> EditMode {
    let edge = EDGE.min(rect.width() / 3.0);
    if x <= rect.left() + edge {
        EditMode::Left
    } else if x >= rect.right() - edge {
        EditMode::Right
    } else {
        EditMode::Move
    }
}

/// A chord as keyboards write it: signs in a row on a Mac, names with plus signs elsewhere.
/// `mac` is a parameter so tests do not depend on the host.
pub(crate) fn shortcut_name(modifiers: egui::Modifiers, key: egui::Key, mac: bool) -> String {
    use egui::Key;
    let sign = match key {
        Key::ArrowLeft => "←",
        Key::ArrowRight => "→",
        Key::ArrowUp => "↑",
        Key::ArrowDown => "↓",
        Key::Equals => "+",
        Key::Minus => "-",
        Key::Slash => "/",
        Key::Questionmark => "?",
        Key::Backspace if mac => "⌫",
        Key::Delete if mac => "⌦",
        Key::Enter if mac => "↩",
        Key::Escape => "Esc",
        _ => key.name(),
    };
    let mut text = String::new();
    // In the order the platforms list them.
    for (held, on_mac, elsewhere) in [
        (modifiers.ctrl || modifiers.command && !mac, "⌃", "Ctrl+"),
        (modifiers.alt, "⌥", "Alt+"),
        (modifiers.shift, "⇧", "Shift+"),
        (modifiers.command && mac, "⌘", ""),
    ] {
        if held {
            text.push_str(if mac { on_mac } else { elsewhere });
        }
    }
    text.push_str(sign);
    text
}

/// One clock, `m:ss`. Minutes grow past 59 so an hour stays one field.
pub(crate) fn format_clock(seconds: f64) -> String {
    let seconds = seconds.max(0.0).round() as u64;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

fn can_split_at(item: &Item, at: f64) -> bool {
    item.start + 1e-6 < at && item.end() - 1e-6 > at
}

/// What a cutting command does with the clips the playhead is over.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cut {
    Split,
    /// Take off everything before the playhead.
    Before,
    /// Take off everything after it.
    After,
}

/// What S, Q, W and their tools cut: the selected items under `at`, or with none of those, the
/// main clip there. Titles, captions and music over the clip stay whole.
pub(crate) fn cut_targets<'a>(
    project: &'a Project,
    selection: &'a HashSet<String>,
    at: f64,
) -> impl Iterator<Item = (&'a Track, &'a Item)> {
    let under = move |selected: bool| {
        project
            .tracks
            .iter()
            .flat_map(|track| track.items.iter().map(move |item| (track, item)))
            .filter(move |(track, item)| {
                can_split_at(item, at)
                    && if selected {
                        selection.contains(&item.id)
                    } else {
                        track.kind == TrackKind::Main
                    }
            })
    };
    under(under(true).next().is_some())
}

/// The ops for `cut` at `at`; none when there is nothing to cut. Trimming the main clip closes
/// the gap on every track, so when it is one of the targets nothing else is trimmed.
pub(crate) fn cut_ops(
    project: &Project,
    selection: &HashSet<String>,
    at: f64,
    cut: Cut,
) -> Vec<Op> {
    let targets: Vec<_> = cut_targets(project, selection, at).collect();
    if cut == Cut::Split {
        let mut tracks: Vec<&str> = targets.iter().map(|(track, _)| track.id.as_str()).collect();
        tracks.dedup();
        return tracks
            .into_iter()
            .map(|track| Op::Split {
                at,
                track: Some(track.into()),
            })
            .collect();
    }
    let main = targets
        .iter()
        .position(|(track, _)| track.kind == TrackKind::Main);
    let targets = main.map_or(&targets[..], |main| &targets[main..=main]);
    targets
        .iter()
        .map(|(_, item)| {
            // A caption keeps the words whose middle is on the kept side. With none left it goes.
            if let ItemBody::Caption(caption) = &item.body
                && !caption.words.iter().any(|word| {
                    let after = item.start + (word.start + word.end) / 2.0 >= at;
                    after == (cut == Cut::Before)
                })
            {
                return Op::Delete {
                    item: item.id.clone(),
                };
            }
            Op::Trim {
                item: item.id.clone(),
                start: (cut == Cut::Before).then_some(at),
                end: (cut == Cut::After).then_some(at),
            }
        })
        .collect()
}

/// The selected items, main track last: deleting a main clip takes its time out of every other
/// track, and with it items that are themselves to be deleted.
fn selected<'a>(
    project: &'a Project,
    selection: &'a HashSet<String>,
) -> impl Iterator<Item = &'a String> {
    [false, true]
        .into_iter()
        .flat_map(|main| {
            project
                .tracks
                .iter()
                .filter(move |track| (track.kind == TrackKind::Main) == main)
        })
        .flat_map(|track| &track.items)
        .map(|item| &item.id)
        .filter(|id| selection.contains(*id))
}

pub(crate) fn delete_ops(project: &Project, selection: &HashSet<String>) -> Vec<Op> {
    selected(project, selection)
        .map(|item| Op::Delete { item: item.clone() })
        .collect()
}

pub(crate) fn duplicate_ops(project: &Project, selection: &HashSet<String>) -> Vec<Op> {
    selected(project, selection)
        .map(|item| Op::Duplicate { item: item.clone() })
        .collect()
}

/// Paired asterisks are accent marks. An unmatched asterisk stays literal.
pub(crate) fn strip_emphasis(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(open) = rest.find('*') {
        let Some(close) = rest[open + 1..].find('*').map(|i| i + open + 1) else {
            break;
        };
        out.push_str(&rest[..open]);
        out.push_str(&rest[open + 1..close]);
        rest = &rest[close + 1..];
    }
    out.push_str(rest);
    out
}

fn file_name(project: &Project, clip: &Clip) -> String {
    project
        .asset(&clip.asset)
        .and_then(|asset| asset.path.file_name())
        .and_then(|name| name.to_str())
        .unwrap_or(&clip.asset)
        .to_string()
}

fn caption_words_under(project: &Project, start: f64, end: f64) -> Option<String> {
    let page = project
        .tracks
        .iter()
        .filter(|track| track.kind == TrackKind::Captions)
        .flat_map(|track| &track.items)
        .filter(|item| {
            matches!(item.body, ItemBody::Caption(_))
                && item.start < end - 1e-6
                && item.end() > start + 1e-6
        })
        .min_by(|a, b| a.start.total_cmp(&b.start))?;
    let ItemBody::Caption(caption) = &page.body else {
        return None;
    };
    let mut words = Vec::new();
    let mut len = 0;
    for word in &caption.words {
        let text = strip_emphasis(&word.text);
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        let add = text.len() + usize::from(!words.is_empty());
        if !words.is_empty() && (words.len() >= 6 || len + add > 32) {
            break;
        }
        len += add;
        words.push(text.to_string());
    }
    (!words.is_empty()).then(|| words.join(" "))
}

pub(crate) fn item_label(item: &Item, project: &Project, kind: TrackKind) -> String {
    match &item.body {
        ItemBody::Text(text) => strip_emphasis(&text.text),
        ItemBody::Caption(caption) => {
            let words: Vec<&str> = caption.words.iter().map(|word| word.text.trim()).collect();
            let label = strip_emphasis(&words.join(" "));
            if label.is_empty() {
                "Caption".into()
            } else {
                label
            }
        }
        ItemBody::Shape(_) => "Shape".into(),
        ItemBody::Adjust(_) => "Adjustment".into(),
        ItemBody::Clip(clip) => {
            if kind == TrackKind::Main {
                if let Some(words) = caption_words_under(project, item.start, item.end()) {
                    return words;
                }
            }
            file_name(project, clip)
        }
    }
}

fn item_tip(item: &Item, project: &Project, kind: TrackKind) -> String {
    let label = item_label(item, project, kind);
    match item.clip().map(|clip| file_name(project, clip)) {
        Some(file) if file != label => format!("{label}\n{file}"),
        _ => label,
    }
}

fn paint_look_group(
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
    let rect = rect.with_max_x(rect.right() - 2.0);
    painter.rect_filled(rect, ITEM_RADIUS, TRACK_EFFECT);
    if response.hovered() || response.has_focus() {
        let edge = Stroke::new(1.5, if response.has_focus() { ACCENT } else { TEXT });
        painter.rect_stroke(rect, ITEM_RADIUS, edge, StrokeKind::Inside);
    }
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

fn paint_item(
    painter: &egui::Painter,
    rect: Rect,
    item: &Item,
    project: &Project,
    kind: TrackKind,
    selected: bool,
    // Where the pointer is on it: near an edge, which a drag would trim, or between them.
    hovered: Option<EditMode>,
    pps: f32,
    waveforms: &HashMap<String, Vec<f32>>,
    pictures: &HashMap<String, Pictures>,
) {
    let asset = item.clip().and_then(|c| project.asset(&c.asset));
    let color = match (&item.body, kind) {
        (ItemBody::Shape(_), _) => TRACK_SHAPE,
        (ItemBody::Adjust(_), _) => TRACK_EFFECT,
        (_, TrackKind::Text) => TRACK_TEXT,
        (_, TrackKind::Captions) => TRACK_CAPTION,
        (_, TrackKind::Audio) => TRACK_SOUND,
        (_, TrackKind::Main | TrackKind::Overlay) => TRACK_CLIP,
    };
    // A sliver of the card between two clips.
    let rect = if rect.width() > 8.0 {
        rect.with_max_x(rect.right() - 2.0)
    } else {
        rect
    };
    painter.rect_filled(rect, ITEM_RADIUS, color);
    let heard = asset.is_some_and(|asset| {
        asset.kind == AssetKind::Audio || (asset.kind == AssetKind::Video && asset.has_audio)
    });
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
        .and_then(|clip| Some((clip, pictures.get(&clip.asset)?)));
    if let Some((clip, pictures)) = shown {
        let bottom = if heard {
            sound.top() - 1.0
        } else {
            rect.bottom()
        };
        let body = rect.with_max_y(bottom);
        pictures.paint(painter, body, clip.src_in, clip.speed / f64::from(pps));
        // The pictures have corners of their own. This covers them.
        let inside = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
        let edge = Stroke::new(3.0, BG_PANEL);
        inside.rect_stroke(rect, ITEM_RADIUS, edge, StrokeKind::Outside);
    }
    let clipped = painter.with_clip_rect(rect.shrink(3.0).intersect(painter.clip_rect()));
    if let Some(clip) = item.clip().filter(|_| heard)
        && let Some(peaks) = waveforms.get(&clip.asset)
    {
        paint_sound(&clipped, sound, rect.left(), clip, peaks, pps);
    }
    // Keep the label in view while panning a long clip. At Fit, most cuts in a long
    // recording are too narrow for even one letter; don't look up or lay out their text.
    if shown.is_none() && clipped.clip_rect().width() >= 12.0 {
        let words = item_label(item, project, kind);
        let galley = clipped.layout_no_wrap(words, FontId::proportional(11.5), Color32::WHITE);
        let left = clipped.clip_rect().left() + 5.0;
        let at = Pos2::new(left, rect.center().y - galley.size().y / 2.0);
        if heard {
            let back = Rect::from_min_size(at, galley.size()).expand2(Vec2::new(4.0, 1.0));
            clipped.rect_filled(back, 4, color.gamma_multiply(0.85));
        }
        clipped.galley(at, galley, Color32::WHITE);
    }
    if selected {
        let edge = Stroke::new(2.0, Color32::WHITE);
        painter.rect_stroke(rect, ITEM_RADIUS, edge, StrokeKind::Inside);
    }
    if (!selected && hovered.is_none()) || rect.width() < 16.0 {
        return;
    }
    for (x, edge) in [
        (rect.left() + 5.0, EditMode::Left),
        (rect.right() - 5.0, EditMode::Right),
    ] {
        // The handle a press would take is the largest.
        let reach = if hovered == Some(edge) {
            rect.height() * 0.5 - 4.0
        } else {
            (rect.height() * 0.16).max(4.0)
        };
        let middle = rect.center().y;
        let handle = Stroke::new(3.0, Color32::WHITE);
        painter.vline(x, middle - reach..=middle + reach, handle);
    }
}

/// The sound of a clip whose left edge is at `left`, as bars over `area`.
fn paint_sound(
    painter: &egui::Painter,
    area: Rect,
    left: f32,
    clip: &Clip,
    peaks: &[f32],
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
            .fold(0.0, f32::max)
            .clamp(0.0, 1.0);
        let half = (peak * area.height().max(0.0) * 0.5).max(0.5);
        let middle = area.center().y;
        painter.vline(x, middle - half..=middle + half, Stroke::new(1.5, WAVE));
        x += 3.0;
    }
}

/// A tick where time was taken out, with how much when there is room for it.
fn paint_seams(
    painter: &egui::Painter,
    seams: &[Seam],
    row: std::ops::RangeInclusive<f32>,
    origin: f32,
    pps: f32,
) {
    let mut free = f32::NEG_INFINITY;
    let view = painter.clip_rect().x_range();
    for seam in seams {
        let x = time_to_x(seam.at, origin, pps);
        if !view.contains(x) {
            continue;
        }
        painter.vline(x, row.clone(), Stroke::new(3.0, OK));
        let label = painter.layout_no_wrap(
            format!("-{:.1} s", seam.removed),
            FontId::monospace(11.0),
            OK,
        );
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

fn paint_ruler(
    painter: &egui::Painter,
    canvas: Rect,
    origin: f32,
    pps: f32,
    project: &Project,
    notes: &Notes,
) {
    let desired = 90.0 / f64::from(pps);
    let fps = project.canvas.fps;
    let step = ruler_step(desired, fps);
    let frames = step < 1.0;
    let first = (x_to_time(painter.clip_rect().left(), origin, pps) / step).floor() as u64;
    let last = (x_to_time(painter.clip_rect().right(), origin, pps) / step).ceil() as u64;
    for tick in first..=last {
        let time = tick as f64 * step;
        let x = time_to_x(time, origin, pps);
        painter.vline(
            x,
            canvas.top() + 7.0..=canvas.top() + 16.0,
            Stroke::new(1.0, LINE_STRONG),
        );
        if x > painter.clip_rect().right() {
            continue;
        }
        let label = painter.layout_no_wrap(
            // Zoomed in past one-second ticks the labels stay in the m:ss form used everywhere
            // else, with hundredths, instead of switching to frame timecode.
            if frames {
                fine_clock(time)
            } else {
                ruler_minutes(time)
            },
            FontId::monospace(11.0),
            TEXT_MUTED,
        );
        // A label at the right edge moves left of its tick instead of being cut off.
        let left = (x + 4.0).min(painter.clip_rect().right() - label.size().x - 4.0);
        painter.galley(Pos2::new(left, canvas.top() + 5.0), label, TEXT_MUTED);
    }
    for marker in &project.markers {
        if marker.at < 0.0
            || notes.rows.iter().any(|note| {
                let original = &note.marker;
                marker.note == original.note
                    && marker.region == original.region
                    && marker.items == original.items
            })
        {
            continue;
        }
        let x = time_to_x(marker.at, origin, pps);
        if x < painter.clip_rect().left() || x > painter.clip_rect().right() {
            continue;
        }
        let color = if marker.done { TEXT_MUTED } else { WARN };
        painter.circle_filled(Pos2::new(x, canvas.top() + PINS), 4.0, color);
    }
    for note in &notes.rows {
        let x = time_to_x(note.marker.at, origin, pps);
        if x < painter.clip_rect().left() || x > painter.clip_rect().right() {
            continue;
        }
        let color = match note.state {
            State::Working => ACCENT,
            State::Done => OK,
            State::Failed => BAD,
            State::Undone => TEXT_MUTED,
            State::Queued | State::Unknown => WARN,
        };
        painter.circle_filled(Pos2::new(x, canvas.top() + PINS), 4.5, color);
    }
}

/// A picture for the track, and what it is in a word or two.
fn track_kind(track: &Track) -> (Icon, &'static str) {
    match track.kind {
        TrackKind::Main => (Icon::FILM_STRIP, "Main video"),
        TrackKind::Overlay => (Icon::STACK, "Over the video"),
        TrackKind::Text => (Icon::TEXT_T, "Text"),
        TrackKind::Captions => (Icon::CLOSED_CAPTIONING, "Captions"),
        TrackKind::Audio if track.id.contains("voice") => (Icon::MICROPHONE, "Voice"),
        TrackKind::Audio if track.id.contains("sfx") => (Icon::WAVEFORM, "Sounds"),
        TrackKind::Audio => (Icon::MUSIC_NOTES, "Music"),
    }
}

fn show_gutter(
    ui: &mut egui::Ui,
    canvas: Rect,
    left: f32,
    project: &Project,
    rows: &[TrackRows],
    ops: &mut Vec<Op>,
) {
    let gutter = Rect::from_min_max(
        Pos2::new(left, canvas.top()),
        Pos2::new(left + GUTTER, canvas.bottom()),
    );
    let painter = ui
        .painter()
        .with_clip_rect(gutter.intersect(ui.clip_rect()));
    let mut top = canvas.top() + RULER;
    for (index, track) in ordered_tracks(project) {
        let layout = &rows[index];
        let height = if layout.base_height > 0.0 {
            layout.base_height
        } else {
            LOOK_LANE
        };
        let row = Rect::from_min_size(Pos2::new(left, top), Vec2::new(GUTTER, height));
        top += layout.height();
        if layout.height() == 0.0 || !row.intersects(painter.clip_rect()) {
            continue;
        }
        let (icon, kind) = track_kind(track);
        let center = Pos2::new(row.left() + 14.0, row.center().y);
        icon.size(icons::TOOLBAR)
            .paint(&painter, center, TEXT_MUTED);
        ui.interact(
            Rect::from_center_size(center, Vec2::splat(26.0)),
            ui.make_persistent_id(("track", &track.id)),
            egui::Sense::hover(),
        )
        .on_hover_ui(|ui| {
            ui.label(&track.name);
            if !track.name.eq_ignore_ascii_case(kind) {
                ui.weak(kind);
            }
        });
        let audio = track.kind == TrackKind::Audio;
        let (field, off, icon, action) = match (audio, track.muted, track.hidden) {
            (true, true, _) => ("muted", true, Icon::SPEAKER_SLASH, "Unmute"),
            (true, false, _) => ("muted", false, Icon::SPEAKER_HIGH, "Mute"),
            (false, _, true) => ("hidden", true, Icon::EYE_SLASH, "Show"),
            (false, _, false) => ("hidden", false, Icon::EYE, "Hide"),
        };
        let name = format!("{action} {}", track.name);
        let icon = icon.tint(if off { WARN } else { TEXT_MUTED });
        let place =
            Rect::from_center_size(Pos2::new(row.left() + 46.0, center.y), Vec2::splat(26.0));
        let cell = egui::UiBuilder::new().id_salt(&track.id).max_rect(place);
        let mut cell = ui.new_child(cell);
        cell.shrink_clip_rect(gutter);
        if cell.put(place, kit::icon_button(icon, &name)).clicked() {
            ops.push(Op::Set {
                path: format!("/tracks/{index}/{field}"),
                value: serde_json::Value::Bool(!off),
            });
        }
    }
}

/// The smallest step of at least `desired` seconds that lands on whole seconds and minutes: a
/// number of frames that divides the frame rate, else a step a clock face has.
fn ruler_step(desired: f64, fps: f64) -> f64 {
    const SECONDS: [f64; 13] = [
        1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0, 900.0, 1800.0, 3600.0,
    ];
    let rate = fps.round().max(1.0) as u32;
    (1..=rate / 2)
        .filter(|frames| rate.is_multiple_of(*frames))
        .map(|frames| f64::from(frames) / fps)
        .chain(SECONDS)
        .find(|step| *step >= desired)
        .unwrap_or_else(|| (desired / 3600.0).ceil() * 3600.0)
}

fn ruler_minutes(time: f64) -> String {
    format_clock(time)
}

/// `m:ss.hh` for the transport, snapshot comparisons and fine ruler ticks.
pub(crate) fn fine_clock(time: f64) -> String {
    let hundredths = (time.max(0.0) * 100.0).round() as u64;
    format!(
        "{}:{:02}.{:02}",
        hundredths / 6_000,
        hundredths / 100 % 60,
        hundredths % 100
    )
}

/// A placeholder text item of `preset` for 3 seconds from `start`, on the default text track.
pub(crate) fn preset_text(preset: TextPreset, start: f64) -> Op {
    Op::AddText {
        text: format!("Your {} here", preset.label().to_lowercase()),
        start,
        duration: 3.0,
        preset,
        position: None,
        style: None,
        anim_in: None,
        anim_out: None,
        track: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn style_group_keeps_manual_items_and_stacks_overlaps_when_expanded() {
        let make_item = |id, start, duration| {
            Item::new(id, start, duration, ItemBody::Adjust(Adjust::default()))
        };
        let track = Track {
            id: "overlay".into(),
            name: "Overlay".into(),
            kind: TrackKind::Overlay,
            hidden: false,
            muted: false,
            locked: false,
            items: vec![
                make_item("manual", 0.0, 4.0),
                make_item("look-card", 0.5, 1.0),
                make_item("look-ink", 0.5, 0.75),
                make_item("look-later", 2.0, 1.0),
            ],
        };
        let mut rows = TrackRows::default();
        rows.update(&track, false, false);
        let span = rows.look.unwrap();
        assert_eq!((span.start, span.end, span.count), (0.5, 3.0, 3));
        assert_eq!(rows.height(), row_height(&track) + LOOK_LANE);
        assert!(rows.look_items.is_empty());

        rows.update(&track, true, false);
        assert_eq!(rows.look_items, [(1, 0), (2, 1), (3, 0)]);
        assert_eq!(rows.height(), 3.0 * row_height(&track) + LOOK_LANE);

        let mut track = track;
        track.items.remove(0);
        rows.update(&track, false, false);
        assert_eq!(rows.height(), LOOK_LANE);
        assert!(rows.look_items.is_empty());
        // An empty track takes room only while something could land on it.
        track.items.clear();
        rows.update(&track, false, false);
        assert_eq!(rows.height(), 0.0);
        rows.update(&track, false, true);
        assert!(rows.height() > 0.0);
    }

    #[test]
    fn fit_keeps_the_end_visible_even_for_long_edits() {
        for duration in [54.0, 7_200.0] {
            let viewport = 1_400.0;
            let pps = fit_zoom(viewport, duration) * BASE_PPS;
            let end = time_to_x(duration, GUTTER, pps);
            assert!((viewport - 32.0 - end).abs() < 0.01);
        }
    }

    #[test]
    fn fit_tracks_window_resizes_but_preserves_a_manual_zoom() {
        let ctx = egui::Context::default();
        ctx.set_theme(egui::Theme::Dark);
        theme::set_motion(&ctx, true);
        let mut project = Project::new("Resize", VideoKind::Podcast, Canvas::landscape());
        project.main_mut().items.push(Item::new(
            "clip",
            0.0,
            90.0,
            ItemBody::Clip(Clip::new("source", 0.0)),
        ));
        let frame = |timeline: &mut Timeline, width| {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(width, 340.0))),
                    ..Default::default()
                },
                |ui| {
                    timeline.show(
                        ui,
                        &project,
                        &mut HashSet::new(),
                        &mut 0.0,
                        &HashMap::new(),
                        &Notes::default(),
                    );
                },
            );
            output.drop_without_applying_deltas();
            timeline.x_at(project.duration()).unwrap()
        };
        let mut timeline = Timeline::default();
        assert!(frame(&mut timeline, 1440.0) > 1300.0);
        assert!((650.0..738.0).contains(&frame(&mut timeline, 738.0)));
        timeline.zoom_in();
        assert!(frame(&mut timeline, 738.0) > 738.0);
        let zoom = timeline.zoom;
        frame(&mut timeline, 960.0);
        assert_eq!(zoom, timeline.zoom);
        timeline.fit_zoom();
        assert!((870.0..960.0).contains(&frame(&mut timeline, 960.0)));
    }

    /// A timeline drawn frame by frame, without the rest of the editor.
    struct Rig {
        ctx: egui::Context,
        project: Project,
        timeline: Timeline,
        playhead: f64,
        selection: HashSet<String>,
        time: f64,
        /// What can be found by its name, once `ctx.enable_accesskit()` was called.
        parts: Vec<crate::testing::Part>,
    }

    impl Rig {
        fn new(project: Project) -> Self {
            let ctx = egui::Context::default();
            theme::apply(&ctx);
            let mut rig = Self {
                ctx,
                project,
                timeline: Timeline::default(),
                playhead: 0.0,
                selection: HashSet::new(),
                time: 0.0,
                parts: Vec::new(),
            };
            rig.frame(vec![]);
            rig
        }

        /// One frame at 60 Hz.
        fn frame(&mut self, events: Vec<egui::Event>) -> Vec<Op> {
            self.frame_after(1.0 / 60.0, events)
        }

        fn frame_after(&mut self, dt: f64, events: Vec<egui::Event>) -> Vec<Op> {
            self.time += dt;
            let mut ops = Vec::new();
            let output = self.ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200.0, 400.0))),
                    time: Some(self.time),
                    predicted_dt: dt as f32,
                    events,
                    ..Default::default()
                },
                |ui| {
                    ops = self.timeline.show(
                        ui,
                        &self.project,
                        &mut self.selection,
                        &mut self.playhead,
                        &HashMap::new(),
                        &Notes::default(),
                    );
                },
            );
            self.parts = crate::testing::parts(&output);
            output.drop_without_applying_deltas();
            ops
        }

        /// The x of `at`, from the left of the visible tracks.
        fn x(&self, at: f64) -> f32 {
            self.timeline.x_at(at).unwrap() - self.timeline.tracks().unwrap().left()
        }

        fn width(&self) -> f32 {
            self.timeline.tracks().unwrap().width()
        }

        /// Frames at 60 Hz until nothing moves.
        fn settle(&mut self) {
            for _ in 0..120 {
                self.frame(vec![]);
                if self.timeline.panning.is_some() {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
            }
            assert!(self.timeline.zooming.is_none() && self.timeline.panning.is_none());
        }
    }

    /// Two minutes in four main clips.
    fn long_project() -> Project {
        let mut project = Project::new("Long", VideoKind::Podcast, Canvas::landscape());
        for n in 0..4 {
            project.main_mut().items.push(Item::new(
                format!("clip-{n}"),
                f64::from(n) * 30.0,
                30.0,
                ItemBody::Clip(Clip::new("asset-1", f64::from(n) * 30.0)),
            ));
        }
        project
    }

    #[test]
    fn pinch_and_both_kinds_of_wheel_zoom_around_the_pointer() {
        use egui::{Event, Modifiers, MouseWheelUnit, TouchPhase};
        let wheel = |unit, y| Event::MouseWheel {
            unit,
            delta: Vec2::new(0.0, y),
            phase: TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: Modifiers::COMMAND,
        };
        // One notch of a mouse that counts lines, the same distance in points, and a pinch.
        for (event, want) in [
            (wheel(MouseWheelUnit::Line, 1.0), 1.2214),
            (wheel(MouseWheelUnit::Point, 40.0), 1.2214),
            (Event::Zoom(1.5), 1.5),
        ] {
            let mut rig = Rig::new(long_project());
            let pointer = Pos2::new(700.0, 200.0);
            rig.frame(vec![Event::PointerMoved(pointer)]);
            let g = rig.timeline.geometry.unwrap();
            let at = x_to_time(pointer.x, g.origin, g.pps);
            rig.frame(vec![event]);
            for _ in 0..30 {
                rig.frame(vec![]);
            }
            let zoomed = rig.timeline.geometry.unwrap().pps / g.pps;
            assert!((zoomed - want).abs() < 0.01, "{zoomed} is not {want}");
            let moved = rig.timeline.x_at(at).unwrap() - pointer.x;
            assert!(
                moved.abs() < 1.0,
                "the time under the pointer moved {moved}"
            );
        }
    }

    #[test]
    fn zoom_keys_ease_around_the_playhead_the_same_at_every_frame_rate() {
        // The zoom and the playhead's place 0.1 s after the second of two presses.
        let run = |hz: f64| {
            let mut rig = Rig::new(long_project());
            rig.playhead = 40.0;
            rig.frame(vec![]);
            let (x, zoom) = (rig.x(40.0), rig.timeline.zoom);
            rig.timeline.zoom_in();
            rig.timeline.zoom_in();
            for _ in 0..(hz * 0.1).round() as usize {
                rig.frame_after(1.0 / hz, vec![]);
                assert!((rig.x(40.0) - x).abs() < 0.5, "the playhead moved");
            }
            let part = rig.timeline.zoom / zoom;
            assert!(part > 1.5 && part < 2.8, "{part}");
            rig.settle();
            let whole = rig.timeline.zoom / zoom;
            assert!((whole - ZOOM_STEP * ZOOM_STEP).abs() < 1e-3, "{whole}");
            assert!((rig.x(40.0) - x).abs() < 0.5);
            // Fit eases back and then follows the window again.
            rig.timeline.fit_zoom();
            rig.frame(vec![]);
            assert!(!rig.timeline.fitted);
            rig.settle();
            assert!(rig.timeline.fitted && (rig.timeline.zoom - zoom).abs() < 1e-6);
            part
        };
        let (slow, middle, fast) = (run(30.0), run(60.0), run(120.0));
        assert!((slow - fast).abs() < 1e-3, "{slow} {middle} {fast}");
        assert!((middle - fast).abs() < 1e-3, "{slow} {middle} {fast}");
    }

    #[test]
    fn a_zoom_with_the_playhead_out_of_view_holds_the_middle() {
        let mut rig = Rig::new(long_project());
        theme::set_motion(&rig.ctx, true);
        rig.timeline.zoom_in();
        rig.timeline.zoom_in();
        rig.frame(vec![]);
        rig.timeline.scroll_x = 1500.0;
        rig.frame(vec![]);
        assert!(rig.x(0.0) < 0.0);
        let g = rig.timeline.geometry.unwrap();
        let middle = x_to_time(g.tracks.center().x, g.origin, g.pps);
        rig.timeline.zoom_out();
        rig.frame(vec![]);
        assert!((rig.x(middle) - rig.width() * 0.5).abs() < 1.0);
        assert!(rig.timeline.zooming.is_none(), "with less motion it jumps");
    }

    #[test]
    fn the_view_follows_seeks_and_playback_until_someone_scrolls_away() {
        let mut rig = Rig::new(long_project());
        for _ in 0..3 {
            rig.timeline.zoom_in();
        }
        rig.settle();
        // A seek out of the view pans; one inside it does not.
        rig.timeline.reveal(90.0);
        rig.settle();
        assert!((rig.x(90.0) - rig.width() * REVEAL_AT).abs() < 1.0);
        let scroll = rig.timeline.scroll_x;
        rig.timeline.reveal(91.0);
        rig.settle();
        assert_eq!(rig.timeline.scroll_x, scroll);
        // The end shows at the right, with no empty timeline behind it.
        rig.timeline.reveal(120.0);
        rig.settle();
        assert!((rig.width() - rig.x(120.0) - FIT_PADDING).abs() < 1.0);
        // Playback turns the page as the playhead leaves the view.
        rig.timeline.reveal(30.0);
        rig.settle();
        let g = rig.timeline.geometry.unwrap();
        let edge = x_to_time(g.tracks.right(), g.origin, g.pps);
        rig.timeline.follow(edge - 0.01, edge + 0.01);
        rig.frame(vec![]);
        assert!((rig.x(edge) - rig.width() * REVEAL_AT).abs() < 2.0);
        // Scrolled away from, it leaves the view alone.
        rig.timeline.scroll_x = 0.0;
        rig.frame(vec![]);
        rig.timeline.follow(edge, edge + 0.02);
        assert_eq!(rig.timeline.scroll_x, 0.0);
    }

    #[test]
    fn a_drag_at_the_edge_scrolls_as_far_at_every_frame_rate() {
        assert_eq!(edge_speed(500.0, egui::Rangef::new(100.0, 900.0)), 0.0);
        assert_eq!(
            edge_speed(884.0, egui::Rangef::new(100.0, 900.0)),
            EDGE_SPEED * 0.5
        );
        assert_eq!(
            edge_speed(990.0, egui::Rangef::new(100.0, 900.0)),
            EDGE_SPEED
        );
        assert_eq!(
            edge_speed(20.0, egui::Rangef::new(100.0, 900.0)),
            -EDGE_SPEED
        );
        let run = |hz: f64| {
            let mut rig = Rig::new(long_project());
            rig.timeline.zoom_in();
            rig.timeline.zoom_in();
            rig.settle();
            let tracks = rig.timeline.tracks().unwrap();
            let ruler = Pos2::new(tracks.right() + 5.0, tracks.top() - 8.0);
            let press = |pos| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            };
            let start = Pos2::new(tracks.center().x, ruler.y);
            rig.frame(vec![egui::Event::PointerMoved(start), press(start)]);
            let before = rig.timeline.scroll_x;
            rig.frame_after(1.0 / hz, vec![egui::Event::PointerMoved(ruler)]);
            for _ in 1..(hz * 0.5) as usize {
                rig.frame_after(1.0 / hz, vec![]);
            }
            assert!(rig.timeline.scrubbing());
            // The playhead stays under the pointer.
            assert!((rig.timeline.x_at(rig.playhead).unwrap() - ruler.x).abs() < 1.0);
            rig.timeline.scroll_x - before
        };
        let (slow, fast) = (run(30.0), run(120.0));
        assert!((slow - EDGE_SPEED * 0.5).abs() < 30.0, "{slow}");
        assert!((slow - fast).abs() < 30.0, "{slow} {fast}");
    }

    #[test]
    fn ruler_stays_on_whole_seconds_until_it_can_use_frames() {
        assert_eq!(ruler_minutes(126.0), "2:06");
        assert_eq!(fine_clock(61.5), "1:01.50");
        assert_eq!(fine_clock(10.0 / 30.0), "0:00.33");
        for (desired, step) in [
            (0.6, 1.0),
            (2.2, 5.0),
            (12.0, 15.0),
            (61.0, 120.0),
            (4e3, 7200.0),
        ] {
            assert_eq!(ruler_step(desired, 30.0), step);
        }
        // Below a second the marks still meet every whole second.
        for fps in [24.0, 25.0, 30.0, 60.0] {
            for desired in [0.01, 0.1, 0.3] {
                let marks = 1.0 / ruler_step(desired, fps);
                assert!((marks - marks.round()).abs() < 1e-9, "{desired} at {fps}");
            }
        }
    }

    #[test]
    fn time_pixel_mapping_round_trips_zoom_and_scroll() {
        for zoom in [0.1, 1.0, 100.0] {
            for origin in [-143.0, 124.0] {
                for time in [0.0, 0.125, 12.5, 3600.0] {
                    let pps = 50.0 * zoom;
                    let actual = x_to_time(time_to_x(time, origin, pps), origin, pps);
                    assert!((actual - time).abs() < 0.001);
                }
                assert_eq!(x_to_time(origin - 20.0, origin, 50.0 * zoom), 0.0);
            }
        }
    }

    #[test]
    fn snapping_uses_nearest_edge_within_ten_pixels_at_every_zoom() {
        assert_eq!(snap_time(4.12, [4.0, 4.15].into_iter(), 50.0), Some(4.15));
        assert_eq!(snap_time(4.0, [4.2].into_iter(), 50.0), Some(4.2));
        assert_eq!(snap_time(4.0, [4.21].into_iter(), 50.0), None);
        assert_eq!(snap_time(4.12, [4.0].into_iter(), 5000.0), None);
        assert_eq!(snap_time(4.12, [4.0].into_iter(), 5.0), Some(4.0));
        assert_eq!(snap_time(0.05, [-0.05].into_iter(), 50.0), None);
        assert_eq!(snap_time(3.0, [].into_iter(), 50.0), None);
    }

    #[test]
    fn a_dropped_file_lands_on_the_row_and_time_under_the_pointer() {
        let mut project = Project::new("drop", VideoKind::default(), Canvas::vertical());
        project.tracks[0].items.push(Item::new(
            "clip-1",
            0.0,
            4.0,
            ItemBody::Clip(Clip::new("asset-1", 0.0)),
        ));
        let rows: Vec<_> = project
            .tracks
            .iter()
            .map(|track| {
                let mut rows = TrackRows::default();
                rows.update(track, false, true);
                rows
            })
            .collect();
        let (top, origin, pps) = (100.0, 300.0, 50.0);
        let under = |x, y| track_at(&project, &rows, top, origin, pps, Pos2::new(x, y));
        // Captions over text over B-roll over the main clip, then music and effects.
        let mut y = top + RULER;
        for index in [3, 2, 1, 0, 4, 5] {
            let height = rows[index].height();
            assert_eq!(under(400.0, y + 1.0), Some((index, 2.0)));
            assert_eq!(under(425.0, y + height - 1.0), Some((index, 2.5)));
            y += height;
        }
        // Left of time zero is time zero; the ruler and the space under the rows take nothing.
        assert_eq!(under(250.0, y - 1.0), Some((5, 0.0)));
        assert_eq!(under(400.0, top + 10.0), None);
        assert_eq!(under(400.0, y + 1.0), None);
    }

    #[test]
    fn a_clip_dropped_on_the_main_track_starts_at_the_next_cut() {
        let mut project = Project::new("drop", VideoKind::default(), Canvas::vertical());
        for (id, start) in [("clip-1", 0.0), ("clip-2", 4.0)] {
            project.tracks[0].items.push(Item::new(
                id,
                start,
                4.0,
                ItemBody::Clip(Clip::new("asset-1", 0.0)),
            ));
        }
        let main = &project.tracks[0];
        // Inside the first clip: after it. On a cut: there. Past the last clip: at the end.
        assert_eq!(landing(main, 2.0), 4.0);
        assert_eq!(landing(main, 4.0), 4.0);
        assert_eq!(landing(main, 0.0), 0.0);
        assert_eq!(landing(main, 5.0), 8.0);
        assert_eq!(landing(main, 30.0), 8.0);
        // Any other track takes the time under the pointer.
        assert_eq!(landing(&project.tracks[1], 2.0), 2.0);
        // What the editor shows is what the engine does.
        project.assets.push(veecut_engine::project::Asset {
            id: "asset-1".into(),
            path: "a.mp4".into(),
            kind: veecut_engine::project::AssetKind::Video,
            role: veecut_engine::project::AssetRole::Source,
            duration: 10.0,
            width: 1920,
            height: 1080,
            fps: 30.0,
            has_audio: true,
        });
        let mut edited = project.clone();
        let applied = veecut_engine::ops::apply(
            &mut edited,
            &Op::AddClip {
                asset: "asset-1".into(),
                track: None,
                start: Some(2.0),
                index: None,
                src_in: 0.0,
                duration: Some(1.0),
                frame: None,
                volume: None,
                duck: None,
            },
        )
        .unwrap();
        let added = edited.tracks[0]
            .items
            .iter()
            .find(|item| item.id == applied.items[0])
            .unwrap();
        assert_eq!(added.start, landing(&project.tracks[0], 2.0));
    }

    #[test]
    fn a_text_preset_dropped_on_the_text_row_adds_it_there_at_that_time() {
        let mut project = Project::new("drop", VideoKind::default(), Canvas::vertical());
        project.tracks[0].items.push(Item::new(
            "clip-1",
            0.0,
            10.0,
            ItemBody::Clip(Clip::new("asset-1", 0.0)),
        ));
        let text = project
            .tracks
            .iter()
            .position(|track| track.kind == TrackKind::Text)
            .unwrap();
        let ctx = egui::Context::default();
        let mut timeline = Timeline::default();
        let notes = Notes::default();
        let frame = |timeline: &mut Timeline, events: Vec<egui::Event>| {
            let mut ops = Vec::new();
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200.0, 400.0))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    ops = timeline.show(
                        ui,
                        &project,
                        &mut HashSet::new(),
                        &mut 0.0,
                        &HashMap::new(),
                        &notes,
                    );
                },
            );
            output.drop_without_applying_deltas();
            ops
        };
        assert!(frame(&mut timeline, Vec::new()).is_empty());
        assert!(timeline.row_span(&project, text).is_none(), "nothing in it");
        egui::DragAndDrop::set_payload(&ctx, TextPreset::Hook);
        assert!(frame(&mut timeline, Vec::new()).is_empty());
        let geometry = timeline.geometry.unwrap();
        let row = timeline.row_span(&project, text).unwrap();
        let at = Pos2::new(geometry.origin + 2.0 * geometry.pps, row.center());
        assert!(frame(&mut timeline, vec![egui::Event::PointerMoved(at)]).is_empty());
        let ops = frame(
            &mut timeline,
            vec![egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        let [
            Op::AddText {
                start,
                preset,
                track,
                ..
            },
        ] = ops.as_slice()
        else {
            panic!("expected one add_text, got {ops:?}");
        };
        assert_eq!(*preset, TextPreset::Hook);
        assert!((start - 2.0).abs() < 0.05, "{start}");
        assert_eq!(track.as_deref(), Some(project.tracks[text].id.as_str()));
    }

    #[test]
    fn asking_about_a_clip_from_its_menu_selects_it_and_edits_nothing() {
        let mut rig = Rig::new(long_project());
        rig.selection = ["clip-3".to_owned()].into();
        rig.ctx.enable_accesskit();
        let row = rig.timeline.row_span(&rig.project, 0).unwrap();
        let clip = Pos2::new(rig.timeline.x_at(40.0).unwrap(), row.center());
        let press = |pressed| egui::Event::PointerButton {
            pos: clip,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        rig.frame(vec![egui::Event::PointerMoved(clip)]);
        rig.frame(vec![press(true)]);
        rig.frame(vec![press(false)]);
        for _ in 0..3 {
            rig.frame(vec![]);
        }
        let ask = crate::testing::find(&rig.parts, "Ask about this").unwrap();
        let ask = ask.rect.center();
        for event in crate::testing::click_at(ask) {
            assert!(rig.frame(vec![event]).is_empty());
        }
        assert!(rig.timeline.ask_selection);
        assert_eq!(rig.selection, ["clip-1".to_owned()].into());
    }

    #[test]
    fn clicking_a_caption_moves_the_playhead_into_it() {
        let mut project = Project::new("cap", VideoKind::default(), Canvas::vertical());
        project.tracks[0].items.push(Item::new(
            "clip-1",
            0.0,
            10.0,
            ItemBody::Clip(Clip::new("asset-1", 0.0)),
        ));
        let captions = project
            .tracks
            .iter()
            .position(|track| track.kind == TrackKind::Captions)
            .unwrap();
        project.tracks[captions].items.push(Item::new(
            "cap-1",
            4.0,
            2.0,
            ItemBody::Caption(Caption {
                words: vec![Word {
                    text: "Hello".into(),
                    start: 0.0,
                    end: 2.0,
                    emphasis: false,
                }],
            }),
        ));
        let ctx = egui::Context::default();
        let mut timeline = Timeline::default();
        let notes = Notes::default();
        let mut playhead = 0.0;
        let mut selection = HashSet::new();
        let mut frame = |timeline: &mut Timeline, playhead: &mut f64, events: Vec<egui::Event>| {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200.0, 400.0))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    timeline.show(
                        ui,
                        &project,
                        &mut selection,
                        playhead,
                        &HashMap::new(),
                        &notes,
                    );
                },
            );
            output.drop_without_applying_deltas();
        };
        frame(&mut timeline, &mut playhead, Vec::new());
        let geometry = timeline.geometry.unwrap();
        let row = timeline.row_span(&project, captions).unwrap();
        let at = Pos2::new(geometry.origin + 5.0 * geometry.pps, row.center());
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(
            &mut timeline,
            &mut playhead,
            vec![egui::Event::PointerMoved(at), button(true)],
        );
        frame(&mut timeline, &mut playhead, vec![button(false)]);
        frame(&mut timeline, &mut playhead, Vec::new());
        assert!((4.0..6.0).contains(&playhead), "{playhead}");
    }

    #[test]
    fn main_clip_label_uses_caption_words_and_keeps_the_file_in_the_tip() {
        let mut project = Project::new("t", VideoKind::default(), Canvas::vertical());
        project.assets.push(veecut_engine::project::Asset {
            id: "asset-1".into(),
            path: "inbox/veecut-sample.mp4".into(),
            kind: veecut_engine::project::AssetKind::Video,
            role: veecut_engine::project::AssetRole::Source,
            duration: 28.0,
            width: 1080,
            height: 1920,
            fps: 30.0,
            has_audio: true,
        });
        let clip = Item::new(
            "clip-1",
            0.0,
            4.0,
            ItemBody::Clip(Clip::new("asset-1", 0.0)),
        );
        project.tracks[0].items.push(clip.clone());
        project.tracks[3].items.push(Item::new(
            "cap-1",
            0.2,
            1.5,
            ItemBody::Caption(Caption {
                words: vec![
                    Word {
                        text: "Hi".into(),
                        start: 0.0,
                        end: 0.3,
                        emphasis: false,
                    },
                    Word {
                        text: "this".into(),
                        start: 0.3,
                        end: 0.6,
                        emphasis: false,
                    },
                    Word {
                        text: "is".into(),
                        start: 0.6,
                        end: 0.8,
                        emphasis: false,
                    },
                    Word {
                        text: "*VeeCut*".into(),
                        start: 0.8,
                        end: 1.2,
                        emphasis: true,
                    },
                ],
            }),
        ));
        assert_eq!(
            item_label(&clip, &project, TrackKind::Main),
            "Hi this is VeeCut"
        );
        assert_eq!(
            item_tip(&clip, &project, TrackKind::Main),
            "Hi this is VeeCut\nveecut-sample.mp4"
        );
        // A clip with no caption under it keeps the file name.
        let later = Item::new(
            "clip-2",
            10.0,
            2.0,
            ItemBody::Clip(Clip::new("asset-1", 0.0)),
        );
        assert_eq!(
            item_label(&later, &project, TrackKind::Main),
            "veecut-sample.mp4"
        );
    }

    #[test]
    fn labels_strip_paired_emphasis_marks_and_keep_a_loose_asterisk() {
        let project = Project::new("t", VideoKind::default(), Canvas::vertical());
        let text = Item::new(
            "text-1",
            0.0,
            2.0,
            ItemBody::Text(Text {
                text: "recording for *VeeCut* and a 2* price".into(),
                preset: TextPreset::Card,
                style: TextStyle::default(),
                position: None,
                anim_in: Anim::None,
                anim_out: Anim::None,
                ..Default::default()
            }),
        );
        assert_eq!(
            item_label(&text, &project, TrackKind::Text),
            "recording for VeeCut and a 2* price"
        );
    }

    #[test]
    fn shortcut_names_follow_the_platform() {
        use egui::{Key, Modifiers};
        let redo = Modifiers::COMMAND | Modifiers::SHIFT;
        for (modifiers, key, mac, elsewhere) in [
            (Modifiers::COMMAND, Key::Minus, "⌘-", "Ctrl+-"),
            (Modifiers::SHIFT, Key::Z, "⇧Z", "Shift+Z"),
            (redo, Key::Z, "⇧⌘Z", "Ctrl+Shift+Z"),
            (Modifiers::NONE, Key::Backspace, "⌫", "Backspace"),
            (Modifiers::NONE, Key::ArrowUp, "↑", "↑"),
        ] {
            assert_eq!(shortcut_name(modifiers, key, true), mac);
            assert_eq!(shortcut_name(modifiers, key, false), elsewhere);
        }
    }

    #[test]
    fn the_zoom_slider_goes_from_the_whole_edit_to_single_frames_and_back() {
        let mut rig = Rig::new(long_project());
        theme::set_motion(&rig.ctx, true);
        assert_eq!(rig.timeline.zoom_level(), 0.0);
        rig.timeline.set_zoom_level(0.5);
        rig.frame(vec![]);
        assert!((rig.timeline.zoom_level() - 0.5).abs() < 1e-3);
        assert!(!rig.timeline.fitted);
        rig.timeline.set_zoom_level(1.0);
        rig.frame(vec![]);
        assert!((rig.timeline.zoom - MAX_ZOOM).abs() < 0.01);
        rig.timeline.set_zoom_level(0.0);
        rig.frame(vec![]);
        assert!(rig.timeline.fitted);
    }

    /// Two main clips with a title over both and two captions over the first.
    fn cut_project() -> Project {
        let mut project = Project::new("Cut", VideoKind::default(), Canvas::vertical());
        project.assets.push(veecut_engine::project::Asset {
            id: "asset-1".into(),
            path: "a.mp4".into(),
            kind: veecut_engine::project::AssetKind::Video,
            role: veecut_engine::project::AssetRole::Source,
            duration: 20.0,
            width: 1080,
            height: 1920,
            fps: 30.0,
            has_audio: true,
        });
        for (id, start) in [("clip-1", 0.0), ("clip-2", 4.0)] {
            project.main_mut().items.push(Item::new(
                id,
                start,
                4.0,
                ItemBody::Clip(Clip::new("asset-1", start)),
            ));
        }
        let track = |project: &Project, kind| {
            let mut tracks = project.tracks.iter();
            tracks.position(|track| track.kind == kind).unwrap()
        };
        let text = track(&project, TrackKind::Text);
        let title = Text {
            text: "Title".into(),
            preset: TextPreset::Card,
            style: TextStyle::default(),
            position: None,
            anim_in: Anim::None,
            anim_out: Anim::None,
            ..Default::default()
        };
        let title = Item::new("title", 1.0, 6.0, ItemBody::Text(title));
        project.tracks[text].items.push(title);
        let captions = track(&project, TrackKind::Captions);
        for (id, start) in [("cap-1", 0.5), ("cap-2", 2.0)] {
            let word = |text: &str, start| Word {
                text: text.into(),
                start,
                end: start + 0.6,
                emphasis: false,
            };
            project.tracks[captions].items.push(Item::new(
                id,
                start,
                1.4,
                ItemBody::Caption(Caption {
                    words: vec![word("one", 0.0), word("two", 0.7)],
                }),
            ));
        }
        project
    }

    /// Item ids by track, and the project after `ops`.
    fn cut_result(project: &Project, ops: &[Op]) -> (Vec<Vec<String>>, Project) {
        let mut edited = project.clone();
        veecut_engine::ops::apply_all(&mut edited, ops).unwrap();
        let ids = edited
            .tracks
            .iter()
            .filter(|track| !track.items.is_empty())
            .map(|track| track.items.iter().map(|item| item.id.clone()).collect())
            .collect();
        (ids, edited)
    }

    fn button(pos: Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    impl Rig {
        /// Presses `id` at `at` seconds and drags it by `by` points, without letting go.
        fn drag(&mut self, id: &str, at: f64, by: f32) -> Pos2 {
            let (track, _) = self.project.find(id).unwrap();
            let row = self.timeline.row_span(&self.project, track).unwrap();
            let from = Pos2::new(self.timeline.x_at(at).unwrap(), row.center());
            let to = from + Vec2::new(by, 0.0);
            self.frame(vec![egui::Event::PointerMoved(from), button(from, true)]);
            assert!(self.frame(vec![egui::Event::PointerMoved(to)]).is_empty());
            to
        }
    }

    impl Rig {
        /// Applies `ops` the way `Studio::apply` does, or as an edit from outside.
        fn edit(&mut self, ops: &[Op], by_agent: bool) {
            let old = self.project.clone();
            veecut_engine::ops::apply_all(&mut self.project, ops).unwrap();
            self.timeline.landed(&old, &self.project, by_agent);
        }

        fn placed(&self, id: &str) -> (f64, f64) {
            let landing = self.timeline.landing.as_ref().unwrap();
            landing.place(self.project.item(id).unwrap(), 0.0)
        }
    }

    #[test]
    fn a_dropped_card_lands_where_it_was_let_go_and_a_transition_on_a_cut() {
        let mut rig = Rig::new(cut_project());
        let row = rig.timeline.row_span(&rig.project, 0).unwrap();
        // Nearer to the cut at 4 s than to the end.
        let at = Pos2::new(rig.timeline.x_at(4.6).unwrap(), row.center());
        egui::DragAndDrop::set_payload(&rig.ctx, TransitionKind::SlideLeft);
        assert!(rig.frame(vec![egui::Event::PointerMoved(at)]).is_empty());
        let ops = rig.frame(vec![button(at, false)]);
        rig.edit(&ops, false);
        assert_eq!(rig.timeline.cut.as_deref(), Some("clip-2"));
        let clip = rig.project.item("clip-2").unwrap().clip().unwrap();
        let transition = clip.transition.as_ref().unwrap();
        assert_eq!(transition.kind, TransitionKind::SlideLeft);
        assert!((transition.duration - 0.4).abs() < 1e-9);
        // A sticker says itself what it becomes.
        let card = Dragged {
            name: "Heart".into(),
            onto: TrackKind::Text,
            seconds: 3.0,
            ops: Box::new(|at, track| {
                let mut op = preset_text(TextPreset::Hook, at);
                if let Op::AddText { track: to, .. } = &mut op {
                    *to = track.map(str::to_owned);
                }
                vec![op]
            }),
        };
        egui::DragAndDrop::set_payload(&rig.ctx, card);
        let (text, _) = rig.project.find("title").unwrap();
        let row = rig.timeline.row_span(&rig.project, text).unwrap();
        let at = Pos2::new(at.x, row.center());
        assert!(rig.frame(vec![egui::Event::PointerMoved(at)]).is_empty());
        let ops = rig.frame(vec![button(at, false)]);
        let [Op::AddText { start, track, .. }] = ops.as_slice() else {
            panic!("{ops:?}");
        };
        assert!((start - 4.6).abs() < 0.05, "{start}");
        assert_eq!(track.as_ref(), Some(&rig.project.tracks[text].id));
        assert!(!egui::DragAndDrop::has_any_payload(&rig.ctx));
    }

    #[test]
    fn an_agents_changes_stay_marked_until_an_edit_made_here() {
        let mut rig = Rig::new(cut_project());
        let cut = Op::CutRange { from: 4.5, to: 5.5 };
        rig.edit(&[cut], true);
        assert!(rig.timeline.landing.is_some());
        let seam = Seam {
            at: 4.5,
            removed: 1.0,
        };
        assert_eq!(rig.timeline.seams, [seam]);
        // The next edit of the same run moves the first seam along with the footage.
        let text = Op::Set {
            path: format!(
                "/tracks/{}/items/0/text",
                rig.project.find("title").unwrap().0
            ),
            value: "New".into(),
        };
        rig.edit(&[Op::CutRange { from: 0.0, to: 0.5 }, text], true);
        let at: Vec<_> = rig.timeline.seams.iter().map(|seam| seam.at).collect();
        assert_eq!(at, [0.0, 4.0]);
        assert_eq!(rig.timeline.marks, ["title".to_string()].into());
        assert_eq!(rig.timeline.first_change(&rig.project), Some(0.0));
        rig.frame(vec![]);
        std::thread::sleep(std::time::Duration::from_secs_f32(theme::LARGE + 0.02));
        rig.frame(vec![]);
        assert!(rig.timeline.landing.is_none(), "it ends");
        assert_eq!(rig.timeline.marks.len(), 1, "the marks do not");
        let trim = Op::Trim {
            item: rig.project.main().items[0].id.clone(),
            start: None,
            end: Some(2.0),
        };
        rig.edit(&[trim], false);
        assert!(rig.timeline.marks.is_empty() && rig.timeline.seams.is_empty());
    }

    #[test]
    fn with_reduced_motion_an_edit_is_drawn_where_it_ends_at_once() {
        let mut rig = Rig::new(cut_project());
        theme::set_motion(&rig.ctx, true);
        rig.edit(
            &[Op::Delete {
                item: "clip-1".into(),
            }],
            true,
        );
        rig.frame(vec![]);
        assert!(rig.timeline.landing.is_none());
        let g = rig.timeline.geometry.unwrap();
        // Fitted to the new length, not to one on its way there.
        assert_eq!(g.duration, 4.0);
        assert!((rig.width() - rig.x(4.0) - FIT_PADDING).abs() < 0.1);
        assert_eq!(rig.timeline.seams.len(), 1, "and still says what was cut");
    }

    #[test]
    fn a_dragged_item_lands_from_where_it_was_let_go() {
        let mut rig = Rig::new(cut_project());
        rig.timeline.snapping = false;
        let pps = f64::from(rig.timeline.geometry.unwrap().pps);
        // The first clip goes behind the second, from under the pointer.
        let pos = rig.drag("clip-1", 1.0, (6.0 * pps) as f32);
        let ops = rig.frame(vec![button(pos, false)]);
        rig.edit(&ops, false);
        assert_eq!(rig.project.main().items[0].id, "clip-2");
        assert!(
            (rig.placed("clip-1").0 - 6.0).abs() < 0.01,
            "{:?}",
            rig.placed("clip-1")
        );
        assert_eq!(rig.placed("clip-2").0, 4.0);
        // A trimmed start: the clip closes up from the edge that was dragged.
        let mut rig = Rig::new(cut_project());
        rig.timeline.snapping = false;
        let pos = rig.drag("clip-2", 4.01, pps as f32);
        let ops = rig.frame(vec![button(pos, false)]);
        rig.edit(&ops, false);
        let (start, duration) = rig.placed("clip-2");
        assert!(
            (start - 5.0).abs() < 0.01 && (duration - 3.0).abs() < 0.01,
            "{start}"
        );
        assert_eq!(rig.project.item("clip-2").unwrap().start, 4.0);
    }

    #[test]
    fn pressing_a_selected_item_keeps_the_group_until_it_is_let_go() {
        let mut rig = Rig::new(cut_project());
        let group: HashSet<_> = ["clip-1", "title"].map(String::from).into();
        rig.selection = group.clone();
        // A drag cancelled half way leaves the group; one let go keeps the item it moved.
        let pos = rig.drag("title", 3.0, 30.0);
        assert_eq!(rig.selection, group);
        rig.timeline.cancel_drag();
        rig.frame(vec![button(pos, false)]);
        assert_eq!(rig.selection, group);
        let pos = rig.drag("title", 3.0, 30.0);
        rig.frame(vec![button(pos, false)]);
        assert_eq!(rig.selection, ["title".to_string()].into());
        // A plain click on one of them selects that one; Shift takes it out of the group.
        rig.selection = group.clone();
        let pos = rig.drag("title", 3.0, 0.0);
        rig.frame(vec![button(pos, false)]);
        assert_eq!(rig.selection, ["title".to_string()].into());
        rig.selection = group;
        let shift = egui::Modifiers::SHIFT;
        rig.frame(vec![egui::Event::ModifiersChanged(shift)]);
        let pos = rig.drag("title", 3.0, 0.0);
        rig.frame(vec![button(pos, false)]);
        assert_eq!(rig.selection, ["clip-1".to_string()].into());
    }

    #[test]
    fn a_dragged_selection_moves_together_and_leaves_main_clips_in_place() {
        let mut rig = Rig::new(cut_project());
        let group: HashSet<_> = ["clip-2", "title", "cap-1", "cap-2"]
            .map(String::from)
            .into();
        rig.selection = group.clone();
        let starts = |rig: &Rig| {
            ["clip-2", "title", "cap-1", "cap-2"]
                .map(|id| (rig.project.item(id).unwrap().start * 100.0).round() / 100.0)
        };
        assert_eq!(starts(&rig), [4.0, 1.0, 0.5, 2.0]);
        rig.timeline.snapping = false;
        let pps = rig.timeline.geometry.unwrap().pps;
        let pos = rig.drag("title", 3.0, pps);
        let ops = rig.frame(vec![button(pos, false)]);
        assert_eq!((ops.len(), &rig.selection), (3, &group));
        rig.edit(&ops, false);
        assert_eq!(starts(&rig), [4.0, 2.0, 1.5, 3.0]);
        // Each lands from where it was let go, so nothing jumps back first.
        assert!((rig.placed("cap-1").0 - 1.5).abs() < 0.01);
        // The earliest one stops at the start of the edit and keeps its distance to the others.
        let pos = rig.drag("title", 3.0, -9.0 * pps);
        let ops = rig.frame(vec![button(pos, false)]);
        rig.edit(&ops, false);
        assert_eq!(starts(&rig), [4.0, 0.5, 0.0, 1.5]);
        // With snapping on, the group does not stick to its own edges: this puts the end of the
        // first caption near the old start of the second.
        rig.timeline.snapping = true;
        rig.playhead = 7.0;
        rig.drag("cap-1", 0.7, 0.1 * pps + 6.0);
        assert!(rig.timeline.gesture.as_ref().unwrap().snapped.is_none());
    }

    #[test]
    fn escape_ends_a_drag_without_an_edit() {
        let mut rig = Rig::new(cut_project());
        rig.timeline.snapping = false;
        let pps = f64::from(rig.timeline.geometry.unwrap().pps);
        // An edge, and the whole item.
        for (id, at) in [("clip-1", 3.99), ("title", 3.0)] {
            let pos = rig.drag(id, at, -40.0);
            assert_eq!(rig.timeline.trim.is_some(), id == "clip-1");
            assert!(rig.timeline.cancel_drag(), "{id}");
            assert!(rig.frame(vec![]).is_empty() && rig.timeline.trim.is_none());
            assert!(rig.frame(vec![button(pos, false)]).is_empty(), "{id}");
            assert!(!rig.timeline.cancel_drag(), "nothing left to cancel");
            // Without Escape the same drag edits.
            let pos = rig.drag(id, at, -40.0);
            let ops = rig.frame(vec![button(pos, false)]);
            let moved = 40.0 / pps;
            match ops.as_slice() {
                [Op::Trim { end: Some(end), .. }] => assert!((4.0 - moved - end).abs() < 1e-3),
                [
                    Op::Move {
                        start: Some(start), ..
                    },
                ] => {
                    assert!((1.0 - moved - start).abs() < 1e-3);
                }
                other => panic!("{id}: {other:?}"),
            }
        }
    }

    #[test]
    fn a_drag_says_what_it_does_and_draws_what_it_snapped_to() {
        assert_eq!(trim_label(2.84, 3.36), "0:02.84 (-0.52 s)");
        assert_eq!(trim_label(1.0 / 3.0 + 1.0, 1.0), "0:01.33 (+0.33 s)");
        let mut project = cut_project();
        let captions = project.find("cap-1").unwrap().0;
        project.tracks[captions].items.clear();
        let title = project.item("title").unwrap();
        let any = |_: &Item| true;
        let bounds = |mode, delta| edit_bounds(&project, title, mode, delta, 5.5, 50.0, Some(&any));
        // Ten points are 0.2 s here. The end of the title reaches 8 s, the end of the edit.
        assert_eq!(bounds(EditMode::Move, 0.9), (2.0, 8.0, Some(8.0)));
        assert_eq!(bounds(EditMode::Move, -0.9), (0.0, 6.0, Some(0.0)));
        assert_eq!(bounds(EditMode::Right, -1.6), (1.0, 5.5, Some(5.5)));
        let (start, _, target) = bounds(EditMode::Left, 1.35);
        assert!((start - 2.35).abs() < 1e-9 && target.is_none());
        // Stopping at the first frame of the recording is a limit, not a snap.
        let clip = project.item("clip-1").unwrap();
        let (start, _, target) =
            edit_bounds(&project, clip, EditMode::Left, -1.0, 0.0, 50.0, Some(&any));
        assert_eq!((start, target), (0.0, None));
        // The line appears with the snap, and stays put while the edge does.
        let mut rig = Rig::new(project);
        let pps = rig.timeline.geometry.unwrap().pps;
        let pos = rig.drag("title", 3.0, pps * 0.97);
        let held = rig.timeline.gesture.as_ref().unwrap().snapped.unwrap();
        assert_eq!(held.0, 8.0);
        rig.frame(vec![egui::Event::PointerMoved(pos + Vec2::new(1.0, 0.0))]);
        let gesture = rig.timeline.gesture.as_ref().unwrap();
        assert_eq!(gesture.snapped.unwrap().1, held.1);
    }

    #[test]
    fn cutting_under_a_title_and_a_caption_leaves_them_whole() {
        let project = cut_project();
        let none = HashSet::new();
        // S at 1.3 s lies inside clip-1, the title and cap-1. Only the clip is cut.
        let split = cut_ops(&project, &none, 1.3, Cut::Split);
        let (ids, _) = cut_result(&project, &split);
        assert_eq!(ids[0].len(), 3);
        assert_eq!(ids[1], ["title"]);
        assert_eq!(ids[2], ["cap-1", "cap-2"]);
        // Q takes the time before the playhead off the clip and every track, W the time after it.
        // What a cut crosses goes on under a new id, in one piece.
        let (ids, before) = cut_result(&project, &cut_ops(&project, &none, 1.3, Cut::Before));
        assert_eq!(ids[0], ["clip-1", "clip-2"]);
        assert_eq!((ids[1].len(), ids[2].len()), (1, 2));
        assert!((before.duration() - 6.7).abs() < 1e-6);
        assert_eq!(before.item("clip-1").unwrap().clip().unwrap().src_in, 1.3);
        let (_, after) = cut_result(&project, &cut_ops(&project, &none, 1.3, Cut::After));
        assert!((after.duration() - 5.3).abs() < 1e-6);
        assert!(
            after.item("cap-2").is_none(),
            "its words were cut with the clip"
        );
    }

    #[test]
    fn cutting_keys_take_the_selected_items_under_the_playhead_or_else_the_main_clip() {
        let project = cut_project();
        let ops = |ids: &[&str], at, cut| {
            let selection = ids.iter().map(|id| id.to_string()).collect();
            cut_ops(&project, &selection, at, cut)
        };
        let trim = |item: &str, start, end| Op::Trim {
            item: item.into(),
            start,
            end,
        };
        assert_eq!(
            ops(&["title"], 2.5, Cut::Before),
            [trim("title", Some(2.5), None)]
        );
        assert_eq!(
            ops(&["title"], 2.5, Cut::After),
            [trim("title", None, Some(2.5))]
        );
        // With the main clip among them, its trim already moves the rest.
        assert_eq!(
            ops(&["title", "clip-1"], 2.5, Cut::After),
            [trim("clip-1", None, Some(2.5))]
        );
        // Selected but elsewhere: the clip under the playhead.
        assert_eq!(
            ops(&["cap-1"], 5.0, Cut::After),
            [trim("clip-2", None, Some(5.0))]
        );
        // A caption with no word left on the kept side goes instead of failing the edit.
        let gone = Op::Delete {
            item: "cap-2".into(),
        };
        assert_eq!(
            ops(&["cap-2"], 2.2, Cut::After),
            std::slice::from_ref(&gone)
        );
        assert_eq!(ops(&["cap-2"], 3.3, Cut::Before), [gone]);
        for cut in [Cut::Before, Cut::After] {
            for at in [2.2, 2.6, 3.3] {
                cut_result(&project, &ops(&["cap-2"], at, cut));
            }
        }
        // On a cut or past the end there is nothing to cut.
        assert!(ops(&[], 4.0, Cut::Split).is_empty());
        assert!(ops(&[], 9.0, Cut::Before).is_empty());
    }

    #[test]
    fn deleting_a_clip_with_its_caption_takes_the_main_track_last() {
        let project = cut_project();
        let selection = ["clip-1", "cap-1", "cap-2"].map(String::from).into();
        let ops = delete_ops(&project, &selection);
        assert_eq!(
            ops.last(),
            Some(&Op::Delete {
                item: "clip-1".into()
            })
        );
        let (ids, edited) = cut_result(&project, &ops);
        assert_eq!((&ids[0][..], ids.len()), (&["clip-2".to_string()][..], 2));
        assert_eq!(edited.duration(), 4.0);
        // The project lists the main track first, which is what failed.
        let mut wrong = ops.clone();
        wrong.rotate_right(1);
        assert!(veecut_engine::ops::apply_all(&mut project.clone(), &wrong).is_err());
    }

    #[test]
    fn split_is_only_possible_inside_a_clip() {
        let item = Item::new(
            "clip-1",
            2.0,
            4.0,
            ItemBody::Clip(Clip::new("asset-1", 0.0)),
        );
        assert!(!can_split_at(&item, 0.0));
        assert!(!can_split_at(&item, 2.0));
        assert!(can_split_at(&item, 3.0));
        assert!(!can_split_at(&item, 6.0));
    }
}
