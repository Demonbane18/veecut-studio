//! The tracks: what is on them, how close the view is, and what the pointer does with them.
//! Gestures are only drawn until they are let go; then they become ops, one step to undo.
//!
//! `rows.rs` says where each track lies, `draw.rs` paints, `hand.rs` has the gestures, `cuts.rs`
//! the marks between main clips, `cards.rs` what is dragged in from the browser, `heads.rs` the
//! switches at the left, `beats.rs` the beats of songs, and `edit.rs` what each tool does to the
//! project.

use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
    time::Instant,
};

use eframe::egui::{self, Pos2, Rect, Stroke, StrokeKind, Vec2, emath};
use veecut_engine::{ops::Op, project::*};

use crate::icons::Icon;
use crate::landing::{Diff, Landing, Moments, Seam};
use crate::notes::Notes;
use crate::strips::Pictures;
use crate::theme::{self, *};

pub(crate) mod beats;
mod cards;
pub(crate) mod cuts;
mod draw;
pub(crate) mod edit;
mod hand;
mod heads;
mod rows;
#[cfg(test)]
mod tests;

pub(crate) use edit::{Copied, Cut, cut_ops, cut_targets, landing, takes};
use heads::GUTTER;
use rows::{Aim, Rows, TOP};
#[allow(unused_imports)] // for the cards of the left panel, and what is dropped on the picture
pub(crate) use {cards::Dragged, edit::nearest_cut};

const RULER: f32 = 28.0;
const BASE_PPS: f32 = 50.0;
const FIT_PADDING: f32 = 32.0;
const MAX_ZOOM: f32 = 100.0;
const ZOOM_STEP: f32 = 1.7;
/// Zoom keys and buttons cover nine tenths of the way in this many seconds.
const ZOOM_EASE: f32 = 0.12;
/// A drag this close to an edge scrolls the timeline, at most this many points a second.
const EDGE_ZONE: f32 = 32.0;
const EDGE_SPEED: f32 = 720.0;
/// Where a playhead that had left the view reappears, as a share of its width.
const REVEAL_AT: f32 = 0.1;

pub(crate) struct Timeline {
    /// The selected cut, by the main clip after it.
    pub(crate) cut: Option<String>,
    /// It was clicked in this frame, so its transition is what the person wants to change.
    cut_clicked: bool,
    stretch: Option<cuts::Stretch>,
    /// What a new transition is.
    pub(crate) last_transition: TransitionKind,
    zoom: f32,
    /// The zoom that shows the whole edit.
    fit: f32,
    /// What the zoom keys and buttons asked for since the last frame.
    zoom_factor: f32,
    zooming: Option<ZoomEase>,
    panning: Option<Pan>,
    fitted: bool,
    /// Edges snap to each other, the playhead, markers and beats.
    pub snapping: bool,
    scroll_x: f32,
    /// Where to scroll the rows to, while something is dragged past them.
    scroll_y: Option<f32>,
    /// How far they are scrolled, and the way to a row that has to be seen.
    scrolled: f32,
    rising: Option<Pan>,
    /// What was selected when this was last drawn. Anything else was selected elsewhere.
    known: HashSet<String>,
    /// What a request or an agent just laid over the video.
    arrived: HashSet<String>,
    /// The height the tracks were last drawn in.
    tall: f32,
    gesture: Option<hand::Gesture>,
    boxing: Option<hand::Boxing>,
    /// What was selected before a box that Escape gave up.
    unboxed: Option<HashSet<String>>,
    /// The trim that letting go of the dragged edge would make.
    pub(crate) trim: Option<Op>,
    scrubbing: bool,
    expanded_looks: HashSet<String>,
    rows: Rows,
    /// How far the main row is moved to stay in sight, with other rows going on behind it.
    held: f32,
    clicked_note: Option<u64>,
    pub(crate) highlight_range: Option<(f64, f64)>,
    geometry: Option<Geometry>,
    landing: Option<Landing>,
    /// Where a drag let its items go, which is where the edit it made should start from.
    dropped: Vec<(String, f64, f64)>,
    /// What agents changed since the last edit made here, and where they took time out.
    marks: HashSet<String>,
    seams: Vec<Seam>,
    /// What the project's files look like and the beats of its songs, by asset.
    pub(crate) pictures: HashMap<String, Pictures>,
    /// The picture on the card of a file whose own are not read yet.
    pub(crate) cards: HashMap<String, egui::TextureHandle>,
    pub(crate) beats: HashMap<String, beats::Beats>,
    /// What a right click was on, and what can show a menu for it.
    pub(crate) menu_on: On,
    pub(crate) menus: Vec<egui::Response>,
    /// The locked track somebody tried to change, in this frame and when.
    pub(crate) refused: Option<usize>,
    refused_at: Option<(usize, Instant)>,
    /// A card was let go in this frame, and what it added should be selected.
    pub(crate) added: bool,
    /// The empty timeline was pressed: it wants a video.
    pub(crate) wants_media: bool,
    /// What went wrong or was done in this frame, in a sentence.
    pub(crate) trouble: Option<String>,
    pub(crate) said: Option<String>,
}

impl Default for Timeline {
    fn default() -> Self {
        Self {
            cut: None,
            cut_clicked: false,
            stretch: None,
            last_transition: TransitionKind::Crossfade,
            zoom: 1.0,
            fit: 1.0,
            zoom_factor: 1.0,
            zooming: None,
            panning: None,
            fitted: true,
            snapping: true,
            scroll_x: 0.0,
            scroll_y: None,
            scrolled: 0.0,
            rising: None,
            known: HashSet::new(),
            arrived: HashSet::new(),
            tall: 0.0,
            gesture: None,
            boxing: None,
            unboxed: None,
            trim: None,
            scrubbing: false,
            expanded_looks: HashSet::new(),
            rows: Rows::default(),
            held: 0.0,
            clicked_note: None,
            highlight_range: None,
            geometry: None,
            landing: None,
            dropped: Vec::new(),
            marks: HashSet::new(),
            seams: Vec::new(),
            pictures: HashMap::new(),
            cards: HashMap::new(),
            beats: HashMap::new(),
            menu_on: On::Nothing(0.0),
            menus: Vec::new(),
            refused: None,
            refused_at: None,
            added: false,
            wants_media: false,
            trouble: None,
            said: None,
        }
    }
}

/// What a right click was on.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum On {
    Item(String),
    /// The cut before this main clip.
    Cut(String),
    /// Something on the locked track with this index.
    Locked(usize),
    /// This time on the ruler, or on the rows where nothing is.
    Ruler(f64),
    Nothing(f64),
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

/// Where the last frame drew the timeline.
#[derive(Clone, Copy)]
struct Geometry {
    panel: Rect,
    /// The visible part of the rows, right of the track heads and under the ruler.
    tracks: Rect,
    ruler: Rect,
    /// The top of the first row, the x of time zero and pixels per second.
    first: f32,
    origin: f32,
    pps: f32,
    duration: f64,
}

impl Geometry {
    fn x(&self, time: f64) -> f32 {
        time_to_x(time, self.origin, self.pps)
    }

    fn time(&self, x: f32) -> f64 {
        x_to_time(x, self.origin, self.pps)
    }

    /// The ruler and the rows under it.
    fn board(&self) -> Rect {
        self.tracks.union(self.ruler)
    }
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

    /// Something was selected on the picture or in a panel, or an edit just added it: goes to the
    /// nearest row that shows some of it, and to its time when `along`.
    fn reveal_items(&mut self, project: &Project, ids: &HashSet<String>, along: bool) {
        let Some(g) = self.geometry else { return };
        let mut chosen = edit::chosen(project, ids).peekable();
        if chosen.peek().is_none() {
            return;
        }
        let (view, now) = (self.tall - RULER, self.scrolled);
        let main = self.rows.get(0).map_or((0.0, 0.0), |r| (r.top, r.height()));
        let (mut nearest, mut first, mut seen) = (f32::INFINITY, f64::INFINITY, false);
        for (track, item) in chosen {
            let index = project.track_index(&track.id);
            if let Some(row) = index.and_then(|index| self.rows.get(index)) {
                let (top, foot) = row.span(track, &item.id);
                // The main row takes its place at the foot of what shows, or at its top.
                let (over, under) = match top.total_cmp(&main.0) {
                    Ordering::Less => (0.0, main.1),
                    Ordering::Equal => (0.0, 0.0),
                    Ordering::Greater => (main.1, 0.0),
                };
                let most = (rows::comes_first(top) - over).max(0.0);
                // The scrollbar may lie over the last points.
                let least = (TOP + foot + 6.0 - (view - under)).min(most);
                let by = if index == Some(0) {
                    0.0
                } else {
                    now.clamp(least, most) - now
                };
                if by.abs() < nearest.abs() {
                    nearest = by;
                }
            }
            let left = self.panning.as_ref().map_or(self.scroll_x, |pan| pan.to);
            let from = time_to_x(item.start, -left, g.pps);
            let to = time_to_x(item.end(), -left, g.pps);
            seen |= to > 0.0 && from < g.tracks.width();
            first = first.min(item.start);
        }
        if nearest.is_finite() && nearest.abs() > 0.5 {
            self.rising = Some(Pan {
                from: now,
                to: now + nearest,
                since: Instant::now(),
            });
        }
        if along && !seen {
            self.reveal(first);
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

    /// Scrolls while something is dragged near an edge, faster further out.
    fn edge_scroll(&mut self, ui: &egui::Ui, rows: f32, offset: f32) {
        let held = self.gesture.as_ref().is_some_and(|gesture| gesture.active)
            || self.boxing.as_ref().is_some_and(hand::Boxing::active);
        let card = egui::DragAndDrop::has_any_payload(ui.ctx());
        let Some(g) = self.geometry.filter(|_| self.scrubbing || held || card) else {
            return;
        };
        let (pointer, dt) = ui.input(|i| (i.pointer.interact_pos(), i.stable_dt));
        // A file card on its way to the timeline must be over it.
        let Some(pos) = pointer.filter(|pos| self.scrubbing || held || g.tracks.contains(*pos))
        else {
            return;
        };
        let dt = dt.min(1.0 / 30.0);
        let across = edge_speed(pos.x, g.tracks.x_range());
        if across != 0.0 && !self.fitted {
            self.scroll_x = (self.scroll_x + across * dt).max(0.0);
            self.panning = None;
            ui.request_repaint();
        }
        let most = (rows - g.tracks.height()).max(0.0);
        let down = edge_speed(pos.y, g.tracks.y_range()) * 0.5;
        let to = (offset + down * dt).clamp(0.0, most);
        if held && !self.scrubbing && (to - offset).abs() > 0.1 {
            (self.scroll_y, self.rising) = (Some(to), None);
            ui.request_repaint();
        }
    }

    /// The height that shows every track, and the first title somebody adds.
    pub fn height(project: &Project) -> f32 {
        let rows = rows::ordered_tracks(project).map(|(_, track)| {
            let (base, look) = rows::collapsed_row(project, track);
            base + if look.is_some() { rows::LOOK_LANE } else { 0.0 }
        });
        // With room for the horizontal scrollbar when zoomed in.
        RULER + TOP + rows.sum::<f32>() + rows::row_height(TrackKind::Text) + 14.0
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
            let landed = self.landing.iter();
            let over = new
                .tracks
                .iter()
                .filter(|track| !matches!(track.kind, TrackKind::Main | TrackKind::Captions));
            let over = over.flat_map(|track| &track.items);
            self.arrived = (over.filter(|item| landed.clone().any(|l| l.is_fresh(item))))
                .map(|item| item.id.clone())
                .collect();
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
    #[cfg(test)]
    pub(crate) fn first_change(&self, project: &Project) -> Option<f64> {
        let marks = self.marks.iter().filter_map(|id| project.item(id));
        marks
            .map(|item| item.start)
            .chain(self.seams.iter().map(|seam| seam.at))
            .min_by(f64::total_cmp)
    }

    /// Ends the drag of an item, an edge, a mark or a box without changing anything. False when
    /// there was none.
    pub(crate) fn cancel_drag(&mut self) -> bool {
        if let Some(boxing) = self.boxing.take() {
            self.unboxed = Some(boxing.before);
            return true;
        }
        self.gesture.take().is_some() | self.stretch.take().is_some()
    }

    /// The playhead is being dragged.
    pub(crate) fn scrubbing(&self) -> bool {
        self.scrubbing
    }

    /// Whether the mark of a cut was just clicked.
    pub(crate) fn take_clicked_cut(&mut self) -> bool {
        std::mem::take(&mut self.cut_clicked)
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
        self.geometry.map(|geometry| geometry.x(time))
    }

    /// The track (index) under `pos` and the time a file dropped there will start at.
    pub(crate) fn spot(&self, project: &Project, pos: Pos2) -> Option<(usize, f64)> {
        let g = self.geometry.filter(|g| g.tracks.contains(pos))?;
        let Aim::Row(index) = self.rows.at(pos.y - g.first) else {
            return None;
        };
        Some((index, landing(&project.tracks[index], g.time(pos.x))))
    }

    /// The visible vertical span of track `index`'s row, as last drawn.
    pub(crate) fn row_span(&self, index: usize) -> Option<egui::Rangef> {
        let (g, row) = (self.geometry?, self.rows.get(index)?);
        let (top, visible) = (g.first + row.top, self.view(&g, index).y_range());
        let span = egui::Rangef::new(top.max(visible.min), (top + row.height()).min(visible.max));
        (span.min < span.max).then_some(span)
    }

    /// What shows of the tracks where row `index` is: the main row lies over the others.
    fn view(&self, g: &Geometry, index: usize) -> Rect {
        let open = self.rows.open(index);
        g.tracks
            .with_min_y(g.tracks.top().max(g.first + open.min))
            .with_max_y(g.tracks.bottom().min(g.first + open.max))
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
        self.trim = None;
        self.dropped.clear();
        self.menus.clear();
        self.refused = None;
        if let Some(before) = self.unboxed.take() {
            *selection = before;
        }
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
        let room = area.height() - RULER - TOP;
        self.rows.update(project, &self.expanded_looks, room);
        let height = RULER + TOP + self.rows.height();
        if (area.height() - self.tall).abs() > 1.0 {
            // With less room than there are rows, the main video is what shows.
            self.tall = area.height();
            let main = self.rows.get(0).map_or(0.0, |row| row.top + row.height());
            let over = RULER + TOP + main - area.height();
            // Beginning with a whole row, where there is something under it to scroll to.
            self.scroll_y = (over > 0.0).then(|| self.rows.whole_after(over));
            // From there on to what is selected.
            self.scrolled = self.scroll_y.unwrap_or(self.scrolled);
            self.known.clear();
        }
        let drawn = self.geometry.is_some();
        let arrived = std::mem::take(&mut self.arrived);
        if self.gesture.is_none() && !arrived.is_empty() {
            // Its time is for the request to go to: somebody may be at work elsewhere.
            self.reveal_items(project, &arrived, false);
        }
        if *selection != self.known {
            self.reveal_items(project, selection, true);
        }
        let turned = ui.input(|i| i.smooth_scroll_delta().y != 0.0);
        self.rising = self.rising.take().filter(|_| !turned);
        if let Some(rise) = &self.rising {
            let t = theme::glide(ui.ctx(), rise.since, theme::STANDARD);
            self.scroll_y = Some(emath::lerp(rise.from..=rise.to, t));
            if t == 1.0 {
                self.rising = None;
            }
        }
        let mut scroll = egui::ScrollArea::both()
            .id_salt("timeline-scroll")
            .auto_shrink([false, false])
            .horizontal_scroll_offset(self.scroll_x)
            .scroll_source(egui::scroll_area::ScrollSource {
                mouse_wheel: true,
                ..egui::scroll_area::ScrollSource::SCROLL_BAR
            });
        if let Some(y) = self.scroll_y.take() {
            scroll = scroll.vertical_scroll_offset(y);
        }
        let scroll = scroll.show_viewport(ui, |ui, viewport| {
            // Whole points: a hair too tall would bring up a scrollbar.
            let (canvas, response) = ui.allocate_exact_size(
                Vec2::new(width, height.max(viewport.height().floor())),
                egui::Sense::click_and_drag(),
            );
            let visible = canvas.intersect(ui.clip_rect());
            // The ruler and the heads stay while the tracks scroll under them.
            let left = area.left() + GUTTER;
            let ruler = visible.with_min_x(left).with_max_y(visible.top() + RULER);
            let g = Geometry {
                panel,
                tracks: visible.with_min_x(left).with_min_y(ruler.bottom()),
                ruler,
                first: canvas.top() + RULER + TOP,
                origin: canvas.left() + GUTTER,
                pps,
                duration,
            };
            self.geometry = Some(g);
            let seen = g.tracks.y_range();
            self.held = self
                .rows
                .hold_main(egui::Rangef::new(seen.min - g.first, seen.max - g.first));
            self.frame(
                ui,
                response,
                project,
                &g,
                selection,
                playhead,
                waveforms,
                notes,
                settle.as_ref().map(|(landing, t)| (landing, *t)),
                &mut changes,
            );
        });
        let offset = scroll.state.clamped_offset();
        (self.scroll_x, self.scrolled) = (offset.x, offset.y);
        if drawn && *selection != self.known {
            self.known.clone_from(selection);
        }
        self.landing = settle.map(|(landing, _)| landing);
        self.edge_scroll(ui, height - RULER, offset.y);
        changes
    }

    /// Draws one frame of the tracks and does what the pointer asks for.
    #[allow(clippy::too_many_arguments)]
    fn frame(
        &mut self,
        ui: &mut egui::Ui,
        response: egui::Response,
        project: &Project,
        g: &Geometry,
        selection: &mut HashSet<String>,
        playhead: &mut f64,
        waveforms: &HashMap<String, Vec<f32>>,
        notes: &Notes,
        settle: Option<(&Landing, f32)>,
        changes: &mut Vec<Op>,
    ) {
        let mouse = ui.input(|i| {
            let pos = i.pointer.interact_pos();
            hand::Mouse {
                pos,
                inside: pos.is_some_and(|pos| g.board().contains(pos))
                    && response.contains_pointer(),
                pressed: i.pointer.primary_pressed(),
                released: i.pointer.primary_released(),
                down: i.pointer.primary_down(),
                shift: i.modifiers.shift,
                more: i.modifiers.shift || i.modifiers.command,
            }
        });
        let card = egui::DragAndDrop::has_any_payload(ui.ctx());
        let busy = self.scrubbing
            || self.gesture.is_some()
            || self.boxing.is_some()
            || self.stretch.is_some()
            || card;
        let over = mouse
            .pos
            .filter(|pos| mouse.inside && g.tracks.contains(*pos));
        let hit = over.and_then(|pos| self.hit(project, g, selection, pos));
        let rows = ui.painter().with_clip_rect(g.tracks);
        // What is dragged may stand out over the ruler.
        let above = ui.painter().with_clip_rect(g.board());
        // The maps are borrowed while `self` changes; they only move out and back.
        let (pictures, cards, beats) = (
            std::mem::take(&mut self.pictures),
            std::mem::take(&mut self.cards),
            std::mem::take(&mut self.beats),
        );
        let ink = draw::Ink {
            project,
            pps: g.pps,
            waveforms,
            pictures: &pictures,
            cards: &cards,
            beats: &beats,
        };
        let hovered = hit.filter(|_| !busy);
        let folded = self.paint(ui, &rows, g, selection, hovered, over, &ink, settle);
        draw::ruler(&above, g.ruler, g, project, notes);
        let on_mark = self.marks(ui, &rows, project, g, selection, mouse, busy, changes);
        self.point_at_ruler(ui, &response, project, g, notes, mouse, playhead);
        if mouse.pressed
            && !folded
            && !on_mark
            && !card
            && !self.scrubbing
            && let Some(pos) = mouse.pos.filter(|_| mouse.inside)
            && g.tracks.contains(pos)
        {
            self.press(project, g, selection, hit, mouse);
        }
        if let Some(track) = self.refused {
            self.refused_at = Some((track, Instant::now()));
        }
        self.draw_box(&rows, project, g, selection, playhead, mouse);
        self.drag(
            ui, &above, project, g, selection, playhead, &ink, mouse, changes,
        );
        (self.pictures, self.cards, self.beats) = (pictures, cards, beats);
        if let Some(hit) = hovered.filter(|_| !on_mark && !folded) {
            if project.tracks[hit.track].locked {
                ui.set_cursor_icon(egui::CursorIcon::NotAllowed);
            } else {
                ui.set_cursor_icon(hit.grab.cursor(false));
            }
            response.clone().on_hover_text(format!(
                "{}\n{} to {}",
                item_tip(hit.item, project, project.tracks[hit.track].kind),
                format_clock(hit.item.start),
                format_clock(hit.item.end())
            ));
        }
        if response.secondary_clicked()
            && let Some(pos) = mouse.pos
        {
            self.menu_on = self.right_click(project, g, selection, hit, pos);
        }
        self.menus.push(response);
        let falling = over.or(mouse
            .pos
            .filter(|pos| mouse.inside && g.ruler.contains(*pos)));
        self.cards(ui, &rows, project, g, falling, *playhead, changes);

        if let Some((from, to)) = self.highlight_range {
            let left = g.x(from);
            let right = g.x(to).max(left + 2.0);
            let height = g.ruler.top()..=g.tracks.bottom();
            let band = Rect::from_x_y_ranges(left..=right, height.clone());
            above.rect_filled(band, 0.0, ACCENT.linear_multiply(0.16));
            above.hline(
                band.x_range(),
                g.ruler.top() + 2.0,
                Stroke::new(4.0, ACCENT),
            );
            for edge in [left, right] {
                above.vline(edge, height.clone(), Stroke::new(1.0, ACCENT));
            }
        }
        let x = g.x(*playhead);
        if x >= g.tracks.left() - 1.0 {
            // Its head is whole at time zero too.
            let place = g.board();
            let painter = ui
                .painter()
                .with_clip_rect(place.with_min_x(place.left() - 8.0));
            let line = g.ruler.top() + 8.0..=g.tracks.bottom();
            painter.vline(x, line, Stroke::new(2.0, PLAYHEAD));
            let head =
                Rect::from_center_size(Pos2::new(x, g.ruler.top() + 13.0), Vec2::new(12.0, 15.0));
            painter.rect_filled(head, 4, PLAYHEAD);
        }
        self.heads(ui, project, g, changes);
    }

    /// Draws the items of every row that shows. True when the pointer is on a block of style
    /// items, which folds and unfolds.
    #[allow(clippy::too_many_arguments)]
    fn paint(
        &mut self,
        ui: &mut egui::Ui,
        painter: &egui::Painter,
        g: &Geometry,
        selection: &mut HashSet<String>,
        hovered: Option<hand::Hit>,
        pointer: Option<Pos2>,
        ink: &draw::Ink,
        settle: Option<(&Landing, f32)>,
    ) -> bool {
        let project = ink.project;
        let mut on_fold = false;
        let mut toggled = None;
        for (index, track) in project.tracks.iter().enumerate() {
            let Some(row) = self.rows.get(index).filter(|row| row.height() > 0.0) else {
                continue;
            };
            let top = g.first + row.top;
            let view = self.view(g, index);
            if top > view.bottom() || top + row.height() < view.top() || !view.is_positive() {
                continue;
            }
            let mut painter = painter.with_clip_rect(view.intersect(painter.clip_rect()));
            let off = track.hidden || (track.muted && track.kind == TrackKind::Audio);
            if off || track.locked {
                painter.multiply_opacity(if off { 0.4 } else { 0.6 });
            }
            if let Some(group) = row.look {
                let start = top + row.base_height;
                let rect = box_of(group.start, group.end, start, rows::LOOK_LANE, g);
                let rect = rect
                    .with_max_x(rect.right().max(rect.left() + 48.0))
                    .intersect(view);
                if rect.is_positive() {
                    on_fold |= pointer.is_some_and(|pos| rect.contains(pos));
                    let open = self.expanded_looks.contains(&track.id);
                    if draw::looks(ui, &painter, rect, track, group.count, open) {
                        toggled = Some((track, open));
                    }
                }
            }
            if let Some((landing, t)) = settle {
                // What was removed fades in the first half of the way.
                let left = 1.0 - t / theme::ease(0.5, 1.0);
                for gone in landing.gone.iter().filter(|gone| gone.track == track.id) {
                    let end = gone.start + gone.duration;
                    let rect = box_of(gone.start, end, top, row.item_height, g);
                    painter.rect_stroke(
                        rect,
                        draw::ITEM_RADIUS,
                        Stroke::new(1.0, TEXT_MUTED.gamma_multiply(left.max(0.0))),
                        StrokeKind::Inside,
                    );
                }
            }
            // Clicks go by where an item is, not by where it is drawn on the way.
            let place = |item: &Item, below: f32| {
                let (start, duration) = settle
                    .map_or((item.start, item.duration), |(landing, t)| {
                        landing.place(item, t)
                    });
                box_of(start, start + duration, top + below, row.item_height, g)
            };
            let mut lent: HashMap<&str, f64> = HashMap::new();
            if track.kind == TrackKind::Main {
                for pair in track.items.windows(2) {
                    let over = pair[0].end() - pair[1].start;
                    if over > 1e-3 {
                        lent.insert(&pair[0].id, over);
                    }
                }
            }
            let lit = |item: &Item| draw::Lit {
                lent: lent.get(item.id.as_str()).copied().unwrap_or(0.0),
                selected: selection.contains(&item.id),
                hovered: hovered
                    .filter(|hit| hit.item.id == item.id && !track.locked)
                    .map(|hit| hit.grab),
                ..Default::default()
            };
            let leaves = |item: &Item| self.gesture.as_ref().is_some_and(|g| g.moves(&item.id));
            if track.kind == TrackKind::Captions {
                let items = row
                    .items(track)
                    .map(|(item, below)| (item, place(item, below)));
                let (gone, here): (Vec<_>, Vec<_>) = items.partition(|(item, _)| leaves(item));
                draw::captions(&painter, here.into_iter(), lit);
                let mut faint = painter.clone();
                faint.multiply_opacity(0.3);
                draw::captions(&faint, gone.into_iter(), |_| draw::Lit::default());
            }
            // Where a transition lays two clips over each other, the selected one is whole.
            let (front, back): (Vec<_>, Vec<_>) = row
                .items(track)
                .partition(|(item, _)| selection.contains(&item.id));
            for (item, below) in back.into_iter().chain(front) {
                let rect = place(item, below);
                if !rect.intersects(view) {
                    continue;
                }
                if track.kind != TrackKind::Captions {
                    let faint = (settle.filter(|(landing, _)| landing.is_fresh(item)))
                        .map(|(_, t)| t)
                        .or(leaves(item).then_some(0.3));
                    let mut painter = painter.clone();
                    if let Some(faint) = faint {
                        painter.multiply_opacity(faint);
                    }
                    draw::item(&painter, rect, item, track.kind, lit(item), ink);
                }
                if self.marks.contains(&item.id) {
                    let bar = rect.shrink2(Vec2::new(2.0, 0.0));
                    let bar = bar.with_max_y(bar.top() + 3.0);
                    painter.rect_filled(bar.translate(Vec2::new(0.0, 1.0)), 1.5, OK);
                }
                if let Some((landing, t)) = settle
                    && landing.is_half(item)
                {
                    let edge = Stroke::new(2.0, TEXT.gamma_multiply(1.0 - t));
                    painter.rect_stroke(rect, draw::ITEM_RADIUS, edge, StrokeKind::Inside);
                }
            }
            if track.kind == TrackKind::Main {
                if self.held != 0.0 {
                    // Rows go on behind it.
                    let whole = painter.with_clip_rect(g.panel);
                    let edge = if self.held < 0.0 {
                        top
                    } else {
                        top + row.height()
                    };
                    let left = g.tracks.left() - GUTTER;
                    whole.hline(left..=g.tracks.right(), edge, Stroke::new(1.0, LINE_STRONG));
                }
                draw::seams(&painter, &self.seams, top..=top + row.height(), g);
                if track.items.is_empty() {
                    on_fold |= self.invite(ui, &painter, g, top);
                }
            }
        }
        if let Some((track, open)) = toggled {
            if open {
                self.expanded_looks.remove(&track.id);
                for item in track.items.iter().filter(|item| edit::is_look(item)) {
                    selection.remove(&item.id);
                }
            } else {
                self.expanded_looks.insert(track.id.clone());
            }
            ui.request_repaint();
        }
        on_fold
    }

    /// The main row of an edit without a clip: the one way to begin.
    fn invite(
        &mut self,
        ui: &mut egui::Ui,
        painter: &egui::Painter,
        g: &Geometry,
        top: f32,
    ) -> bool {
        let height = self.rows.main_height() - draw::ROW_GAP;
        let place = Rect::from_min_size(
            Pos2::new(g.tracks.left(), top + draw::ROW_GAP / 2.0),
            Vec2::new(g.tracks.width() - 8.0, height),
        );
        let response = ui.interact(
            place,
            ui.make_persistent_id("add video"),
            egui::Sense::click(),
        );
        let words = "Add a video";
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, words));
        let lit = response.hovered() || response.has_focus();
        painter.rect_filled(
            place,
            draw::ITEM_RADIUS,
            if lit { BG_HOVER } else { BG_RAISED },
        );
        let ink = if lit { TEXT } else { TEXT_MUTED };
        let galley = painter.layout_no_wrap(words.into(), theme::medium(13.0), ink);
        let left = place.center().x - (galley.size().x + 24.0) / 2.0;
        let middle = place.center().y;
        Icon::PLUS.paint(painter, Pos2::new(left + 8.0, middle), ink);
        painter.galley(
            Pos2::new(left + 24.0, middle - galley.size().y / 2.0),
            galley,
            ink,
        );
        self.wants_media |= response.clicked();
        response.contains_pointer()
    }

    /// The ruler: a press goes to a time, and a note or a marker says what it is.
    #[allow(clippy::too_many_arguments)]
    fn point_at_ruler(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        project: &Project,
        g: &Geometry,
        notes: &Notes,
        mouse: hand::Mouse,
        playhead: &mut f64,
    ) {
        let on_ruler = mouse
            .pos
            .filter(|pos| mouse.inside && g.ruler.contains(*pos));
        let near = on_ruler.filter(|pos| (pos.y - g.ruler.top() - draw::PINS).abs() <= 8.0);
        let away = |at: f64| near.map_or(f32::INFINITY, |pos| (pos.x - g.x(at)).abs());
        let pin = notes
            .rows
            .iter()
            .rev()
            .filter(|note| away(note.marker.at) <= 6.0)
            .min_by(|a, b| away(a.marker.at).total_cmp(&away(b.marker.at)));
        let marker = pin.map(|note| &note.marker).or_else(|| {
            let mut markers = project.markers.iter().filter(|marker| marker.at >= 0.0);
            markers.find(|marker| away(marker.at) <= 6.0)
        });
        if let Some(marker) = marker.filter(|marker| !marker.note.is_empty()) {
            response.clone().on_hover_text(&marker.note);
        }
        if mouse.pressed && on_ruler.is_some() && !egui::DragAndDrop::has_any_payload(ui.ctx()) {
            self.gesture = None;
            match pin {
                Some(note) => self.clicked_note = Some(note.id),
                None => self.scrubbing = true,
            }
        }
        if self.scrubbing {
            if (mouse.down || mouse.released)
                && let Some(pos) = mouse.pos
            {
                *playhead = g.time(pos.x).min(g.duration);
            }
            self.scrubbing = mouse.down;
            ui.set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
    }
}

fn fit_zoom(width: f32, duration: f64) -> f32 {
    // An empty edit has a ruler of half a minute.
    let duration = if duration > 0.0 { duration } else { 30.0 };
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

/// The box of something on a row whose top is at `top`, at least wide enough to see.
fn box_of(start: f64, end: f64, top: f32, height: f32, g: &Geometry) -> Rect {
    let left = g.x(start);
    Rect::from_min_max(
        Pos2::new(left, top + draw::ROW_GAP / 2.0),
        Pos2::new(g.x(end).max(left + 3.0), top + height - draw::ROW_GAP / 2.0),
    )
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
        Key::Period => ".",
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
    let asset = project.asset(&clip.asset);
    // A song is called what it is called in Audio.
    asset.map_or_else(
        || clip.asset.clone(),
        |asset| match asset.kind {
            AssetKind::Audio => crate::app::sound_name(project, asset),
            _ => crate::app::asset_name(asset),
        },
    )
}

/// Words on one line, as they are read.
fn on_one_line(words: &str) -> String {
    words.split_whitespace().collect::<Vec<_>>().join(" ")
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
    if item.group.as_deref() == Some(SCENERY) {
        return "Background".into();
    }
    if item.id == veecut_engine::actions::CINEMA_BARS {
        return "Black bars".into();
    }
    match &item.body {
        ItemBody::Text(text) => on_one_line(&strip_emphasis(&text.text)),
        ItemBody::Caption(caption) => {
            let words: Vec<&str> = caption.words.iter().map(|word| word.text.trim()).collect();
            let label = on_one_line(&strip_emphasis(&words.join(" ")));
            if label.is_empty() {
                "Caption".into()
            } else {
                label
            }
        }
        ItemBody::Shape(shape) => shape.kind.label().into(),
        ItemBody::Adjust(_) => {
            let first = item.effects.first();
            first
                .map_or("Adjustment", |effect| effect.fx.label())
                .into()
        }
        ItemBody::Clip(clip) => {
            if kind == TrackKind::Main
                && let Some(words) = caption_words_under(project, item.start, item.end())
            {
                return words;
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
