//! What the pointer does on the tracks. A press selects, a drag moves items, their edges, their
//! fades or their volume, and a drag that starts on nothing draws a box around what to select.
//! Until the pointer is let go the edit is only drawn; Escape forgets it.

use std::collections::HashSet;

use eframe::egui::{self, CursorIcon, Pos2, Rect, Vec2, pos2};
use serde_json::json;
use veecut_engine::{
    ops::{self, Op},
    project::*,
};

use super::{
    Geometry, On, Timeline, beats, box_of,
    draw::{self, Ink, Lit},
    edit::{self, Onto, is_look},
    fine_clock,
    rows::{Aim, TOP, row_height},
    snap_time,
};
use crate::theme::{self, ACCENT, TEXT};

/// How near to a side of an item a press takes that side.
const EDGE: f32 = 7.0;
/// A press that moves less than this many points is a click.
const START: f32 = 5.0;
/// Clips narrower than this have no room for the dots of their fades.
pub(super) const FADE_FROM: f32 = 44.0;
/// The part of a sound's height that 0 to 100% take. The rest makes it louder.
const LEVEL: f32 = 0.65;

/// The part of an item a press takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Grab {
    Move,
    Left,
    Right,
    FadeIn,
    FadeOut,
    Volume,
}

impl Grab {
    pub fn cursor(self, held: bool) -> CursorIcon {
        match self {
            Self::Move if held => CursorIcon::Grabbing,
            Self::Move => CursorIcon::Grab,
            Self::Volume => CursorIcon::ResizeVertical,
            _ => CursorIcon::ResizeHorizontal,
        }
    }
}

/// Where the dots of a clip's fades are, clear of its edges.
pub(super) fn fade_at(
    rect: Rect,
    item: &Item,
    fades: Option<(f64, f64)>,
    pps: f32,
) -> [(Grab, Pos2); 2] {
    let own = item
        .clip()
        .map_or((0.0, 0.0), |clip| (clip.fade_in, clip.fade_out));
    let (fade_in, fade_out) = fades.unwrap_or(own);
    let inset = |fade: f64| (fade as f32 * pps).min(rect.width() - 12.0).max(12.0);
    let y = rect.top() + 6.0;
    [
        (Grab::FadeIn, pos2(rect.left() + inset(fade_in), y)),
        (Grab::FadeOut, pos2(rect.right() - inset(fade_out), y)),
    ]
}

/// The height of the line that shows a volume, 1 being as recorded.
pub(super) fn level_at(rect: Rect, volume: f32) -> f32 {
    let room = rect.y_range().shrink(4.0);
    let part = if volume <= 1.0 {
        volume * LEVEL
    } else {
        LEVEL + (volume.min(2.0) - 1.0) * (1.0 - LEVEL)
    };
    egui::lerp(room.max..=room.min, part)
}

fn volume_at(rect: Rect, y: f32) -> f32 {
    let room = rect.y_range().shrink(4.0);
    let part = ((room.max - y) / room.span().max(1.0)).clamp(0.0, 1.0);
    let volume = if part <= LEVEL {
        part / LEVEL
    } else {
        1.0 + (part - LEVEL) / (1.0 - LEVEL)
    };
    // As recorded is easy to find again.
    if (volume - 1.0).abs() < 0.06 {
        1.0
    } else {
        (volume * 100.0).round() / 100.0
    }
}

/// What a press at `pos` takes of an item drawn in `rect`.
pub(super) fn grab_at(
    project: &Project,
    rect: Rect,
    pos: Pos2,
    item: &Item,
    kind: TrackKind,
    selected: bool,
    pps: f32,
) -> Grab {
    let body = draw::body(rect);
    if let Some(clip) = item.clip() {
        if draw::fades(project, item) && body.width() >= FADE_FROM && pos.y < body.top() + 13.0 {
            let mut dots = fade_at(body, item, None, pps).into_iter();
            if let Some((grab, _)) = dots.find(|(_, at)| at.distance(pos) <= 7.0) {
                return grab;
            }
        }
        // A line through the middle would be in the way of moving a sound, so it is there to
        // take once the sound is selected.
        let line = level_at(body, clip.volume);
        if selected
            && kind == TrackKind::Audio
            && body.width() >= FADE_FROM
            && (pos.y - line).abs() <= 4.0
            && body.shrink2(Vec2::new(EDGE, 0.0)).contains(pos)
        {
            return Grab::Volume;
        }
    }
    edge_mode(rect, pos.x)
}

pub(super) fn edge_mode(rect: Rect, x: f32) -> Grab {
    let edge = EDGE.min(rect.width() / 3.0);
    if x <= rect.left() + edge {
        Grab::Left
    } else if x >= rect.right() - edge {
        Grab::Right
    } else {
        Grab::Move
    }
}

pub(super) struct Gesture {
    pub item: String,
    pub grab: Grab,
    press: Pos2,
    press_time: f64,
    pub active: bool,
    /// What a click selects. None after Shift or Command, which already did it.
    click: Option<HashSet<String>>,
    /// The time an edge snapped to, and since when.
    pub snapped: Option<(f64, std::time::Instant)>,
    /// Everything that is on its way.
    moving: HashSet<String>,
}

impl Gesture {
    pub fn new(item: &Item, grab: Grab, press: Pos2, g: &Geometry) -> Self {
        Self {
            item: item.id.clone(),
            grab,
            press,
            press_time: g.time(press.x),
            active: false,
            click: None,
            snapped: None,
            moving: HashSet::new(),
        }
    }

    /// Whether this item leaves its place, and is drawn faintly there.
    pub fn moves(&self, id: &str) -> bool {
        self.active && self.grab == Grab::Move && self.moving.contains(id)
    }
}

/// A box drawn to select what is in it.
pub(super) struct Boxing {
    /// The time and the height under the first row's top where it began.
    from: (f64, f32),
    press: Pos2,
    active: bool,
    /// What stays selected whatever is in the box, and what was before it.
    base: HashSet<String>,
    pub before: HashSet<String>,
}

impl Boxing {
    pub fn active(&self) -> bool {
        self.active
    }
}

/// An item under the pointer.
#[derive(Clone, Copy)]
pub(super) struct Hit<'a> {
    pub track: usize,
    pub item: &'a Item,
    pub grab: Grab,
}

/// The mouse in this frame.
#[derive(Clone, Copy)]
pub(super) struct Mouse {
    pub pos: Option<Pos2>,
    /// Over the timeline, with no menu or window between.
    pub inside: bool,
    pub pressed: bool,
    pub released: bool,
    pub down: bool,
    pub shift: bool,
    /// Shift or Command add to the selection.
    pub more: bool,
}

/// An item on its way, to be drawn over the rows.
struct Ghost<'a> {
    item: &'a Item,
    kind: TrackKind,
    rect: Rect,
}

impl Timeline {
    /// The item at `pos` and the part of it a press would take.
    pub(super) fn hit<'a>(
        &self,
        project: &'a Project,
        g: &Geometry,
        selection: &HashSet<String>,
        pos: Pos2,
    ) -> Option<Hit<'a>> {
        let Aim::Row(track) = self.rows.at(pos.y - g.first) else {
            return None;
        };
        let (on, row) = (&project.tracks[track], self.rows.get(track)?);
        let top = g.first + row.top;
        row.items(on)
            .map(|(item, below)| {
                (
                    item,
                    box_of(item.start, item.end(), top + below, row.item_height, g),
                )
            })
            .filter(|(_, rect)| rect.contains(pos))
            .max_by_key(|(item, _)| selection.contains(&item.id))
            .map(|(item, rect)| {
                let selected = selection.contains(&item.id);
                Hit {
                    track,
                    item,
                    grab: grab_at(project, rect, pos, item, on.kind, selected, g.pps),
                }
            })
    }

    /// The box of an item where it is.
    fn place_of(&self, project: &Project, g: &Geometry, id: &str) -> Option<(usize, Rect)> {
        let (track, index) = project.find(id)?;
        let row = self.rows.get(track)?;
        let own = &project.tracks[track].items[index];
        let (item, below) = row
            .items(&project.tracks[track])
            .find(|(item, _)| item.id == own.id)?;
        let top = g.first + row.top + below;
        let rect = box_of(item.start, item.end(), top, row.item_height, g);
        Some((track, rect))
    }

    /// A press on the rows: an item, or nothing, which starts a box.
    pub(super) fn press(
        &mut self,
        project: &Project,
        g: &Geometry,
        selection: &mut HashSet<String>,
        hit: Option<Hit>,
        mouse: Mouse,
    ) {
        let Some(pos) = mouse.pos else { return };
        self.cut = None;
        let Some(hit) = hit else {
            let before = selection.clone();
            if !mouse.more {
                selection.clear();
            }
            self.boxing = Some(Boxing {
                from: (g.time(pos.x), pos.y - g.first),
                press: pos,
                active: false,
                base: selection.clone(),
                before,
            });
            return;
        };
        if project.tracks[hit.track].locked {
            self.refused = Some(hit.track);
            return;
        }
        let all = edit::together(project, hit.item);
        let mut gesture = Gesture::new(hit.item, hit.grab, pos, g);
        if mouse.more {
            if selection.contains(&hit.item.id) {
                selection.retain(|id| !all.contains(id));
            } else {
                selection.extend(all);
            }
        } else {
            let all: HashSet<String> = all.into_iter().collect();
            if !selection.contains(&hit.item.id) {
                *selection = all.clone();
            }
            gesture.click = Some(all);
        }
        self.gesture = Some(gesture);
    }

    /// Goes on with the box, or ends it.
    pub(super) fn draw_box(
        &mut self,
        painter: &egui::Painter,
        project: &Project,
        g: &Geometry,
        selection: &mut HashSet<String>,
        playhead: &mut f64,
        mouse: Mouse,
    ) {
        let Some(mut boxing) = self.boxing.take() else {
            return;
        };
        let Some(pos) = mouse.pos else { return };
        boxing.active |= pos.distance(boxing.press) >= START;
        if boxing.active {
            let from = pos2(g.x(boxing.from.0), g.first + boxing.from.1);
            let area = Rect::from_two_pos(from, pos);
            *selection = boxing.base.clone();
            for (index, track) in project.tracks.iter().enumerate() {
                let Some(row) = self.rows.get(index).filter(|_| !track.locked) else {
                    continue;
                };
                let top = g.first + row.top;
                // What goes on behind the main row is not touched.
                let open = self.rows.open(index);
                let area = area
                    .with_min_y(area.top().max(g.first + open.min))
                    .with_max_y(area.bottom().min(g.first + open.max));
                if area.bottom() < top || area.top() > top + row.height() || area.is_negative() {
                    continue;
                }
                for (item, below) in row.items(track) {
                    let rect = box_of(item.start, item.end(), top + below, row.item_height, g);
                    if rect.intersects(area) && !selection.contains(&item.id) {
                        selection.extend(edit::together(project, item));
                    }
                }
            }
            painter.rect(
                area.intersect(g.tracks),
                3,
                ACCENT.gamma_multiply(0.15),
                egui::Stroke::new(1.0, ACCENT),
                egui::StrokeKind::Inside,
            );
        } else if mouse.released && !mouse.more {
            // A click on nothing goes there.
            *playhead = project.canvas.snap(g.time(pos.x)).min(g.duration);
        }
        if mouse.down {
            self.boxing = Some(boxing);
        }
    }

    /// Goes on with the drag of an item, or ends it.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn drag(
        &mut self,
        ui: &egui::Ui,
        painter: &egui::Painter,
        project: &Project,
        g: &Geometry,
        selection: &mut HashSet<String>,
        playhead: &mut f64,
        ink: &Ink,
        mouse: Mouse,
        changes: &mut Vec<Op>,
    ) {
        let Some(mut gesture) = self.gesture.take() else {
            return;
        };
        let (Some(pos), Some((ti, ii))) = (mouse.pos, project.find(&gesture.item)) else {
            return;
        };
        let (track, item) = (&project.tracks[ti], &project.tracks[ti].items[ii]);
        if !gesture.active && pos.distance(gesture.press) >= START {
            gesture.active = true;
            let by = pos - gesture.press;
            if gesture.grab == Grab::Volume && by.x.abs() > by.y.abs() {
                gesture.grab = Grab::Move;
            }
            if gesture.grab == Grab::Move {
                gesture.moving = company(project, track, item, selection);
            }
        }
        if gesture.active {
            ui.set_cursor_icon(gesture.grab.cursor(true));
            match gesture.grab {
                Grab::Left | Grab::Right => {
                    self.trim_edge(ui, painter, project, g, *playhead, ink, mouse, &mut gesture);
                    if mouse.released {
                        changes.extend(self.trim.take());
                    }
                }
                Grab::FadeIn | Grab::FadeOut | Grab::Volume => {
                    self.turn_knob(painter, project, g, pos, ink, &gesture, mouse, changes);
                }
                Grab::Move if track.kind == TrackKind::Main => {
                    self.move_main(painter, project, g, ink, mouse, &gesture, changes);
                }
                Grab::Move => {
                    self.move_items(
                        ui,
                        painter,
                        project,
                        g,
                        *playhead,
                        ink,
                        mouse,
                        &mut gesture,
                        changes,
                    );
                }
            }
        }
        if mouse.down {
            self.gesture = Some(gesture);
            return;
        }
        let group = (gesture.moving.iter())
            .filter(|id| selection.contains(*id))
            .count();
        if let Some(click) = gesture.click
            && !(gesture.active && group > 1)
        {
            *selection = click;
        }
        // A click (no drag) on a caption shows its frame, so the words in the inspector can be
        // checked against the picture.
        if !gesture.active
            && matches!(item.body, ItemBody::Caption(_))
            && !(item.start..item.end()).contains(playhead)
        {
            *playhead = item.start + (item.duration / 2.0).min(0.05);
        }
    }

    /// The times an edge can snap to. `still` says which items stay where they are.
    fn targets(&self, ink: &Ink, playhead: f64, still: impl Fn(&Item) -> bool) -> Vec<f64> {
        let (project, pps) = (ink.project, ink.pps);
        let mut all = vec![0.0, playhead];
        all.extend((project.markers.iter()).filter_map(|m| (m.at >= 0.0).then_some(m.at)));
        for track in &project.tracks {
            for item in track.items.iter().filter(|item| still(item)) {
                // Edges closer together than the pull of one would leave no place free.
                if track.kind == TrackKind::Captions && (item.duration as f32) * pps < 20.0 {
                    continue;
                }
                all.extend([item.start, item.end()]);
                if track.kind == TrackKind::Audio {
                    all.extend(beats::heard(item, ink.beats, pps));
                }
            }
        }
        all
    }

    #[allow(clippy::too_many_arguments)]
    fn trim_edge(
        &mut self,
        ui: &egui::Ui,
        painter: &egui::Painter,
        project: &Project,
        g: &Geometry,
        playhead: f64,
        ink: &Ink,
        mouse: Mouse,
        gesture: &mut Gesture,
    ) {
        let (Some(pos), Some((track, was))) = (mouse.pos, self.place_of(project, g, &gesture.item))
        else {
            return;
        };
        let track = &project.tracks[track];
        let Some(item) = project.item(&gesture.item) else {
            return;
        };
        let targets = (self.snapping && !mouse.shift)
            .then(|| self.targets(ink, playhead, |other| other.id != item.id));
        let delta = g.time(pos.x) - gesture.press_time;
        let (start, end, target) = edit_bounds(
            project,
            track,
            item,
            gesture.grab,
            delta,
            targets.as_deref(),
            g.pps,
        );
        self.guide(ui, painter, g, gesture, target);
        let rect = box_of(start, end, was.top() - 4.0, was.height() + 8.0, g);
        draw::place(painter, rect);
        let text = trim_label(end - start, item.duration);
        draw::label(painter, g.tracks, rect, text);
        let trim = |start, end| {
            Some(Op::Trim {
                item: item.id.clone(),
                start,
                end,
            })
        };
        self.trim = match gesture.grab {
            Grab::Left if (start - item.start).abs() > 1e-6 => trim(Some(start), None),
            Grab::Right if (end - item.end()).abs() > 1e-6 => trim(None, Some(end)),
            _ => None,
        };
        if mouse.released {
            self.dropped = vec![(item.id.clone(), start, end - start)];
        }
    }

    /// Fades and volume: a value that follows the pointer.
    #[allow(clippy::too_many_arguments)]
    fn turn_knob(
        &self,
        painter: &egui::Painter,
        project: &Project,
        g: &Geometry,
        pos: Pos2,
        ink: &Ink,
        gesture: &Gesture,
        mouse: Mouse,
        changes: &mut Vec<Op>,
    ) {
        let Some((track, rect)) = self.place_of(project, g, &gesture.item) else {
            return;
        };
        let Some(item) = project.item(&gesture.item) else {
            return;
        };
        let Some(clip) = item.clip() else { return };
        let body = draw::body(rect);
        let mut lit = Lit {
            selected: true,
            hovered: Some(gesture.grab),
            ..Lit::default()
        };
        let fade = |x: f32, other: f64| {
            // The first points near the edge are no fade.
            let long = if x < 4.0 { 0.0 } else { f64::from(x / g.pps) };
            let long = long.clamp(0.0, (item.duration - other).max(0.0));
            (long * 100.0).round() / 100.0
        };
        let (text, patch) = match gesture.grab {
            Grab::FadeIn => {
                let long = fade(pos.x - body.left(), clip.fade_out);
                lit.fades = Some((long, clip.fade_out));
                (format!("Fade in {long:.2} s"), json!({ "fade_in": long }))
            }
            Grab::FadeOut => {
                let long = fade(body.right() - pos.x, clip.fade_in);
                lit.fades = Some((clip.fade_in, long));
                (format!("Fade out {long:.2} s"), json!({ "fade_out": long }))
            }
            _ => {
                let volume = volume_at(body, pos.y);
                lit.volume = Some(volume);
                (
                    format!("Volume {:.0}%", volume * 100.0),
                    json!({ "volume": volume }),
                )
            }
        };
        draw::item(painter, rect, item, project.tracks[track].kind, lit, ink);
        draw::label(painter, g.tracks, rect, text);
        if mouse.released {
            changes.push(Op::Patch {
                item: item.id.clone(),
                patch,
            });
        }
    }

    /// Draws the line at what an edge snapped to.
    fn guide(
        &self,
        ui: &egui::Ui,
        painter: &egui::Painter,
        g: &Geometry,
        gesture: &mut Gesture,
        target: Option<f64>,
    ) {
        gesture.snapped = target.map(|at| match gesture.snapped {
            Some(held) if held.0 == at => held,
            _ => (at, std::time::Instant::now()),
        });
        if let Some((at, since)) = gesture.snapped {
            let t = theme::glide(ui.ctx(), since, theme::MICRO);
            draw::guide(painter, g.x(at), egui::lerp(3.0..=1.0, t), TEXT);
        }
    }

    fn ghosts(&self, painter: &egui::Painter, ghosts: &[Ghost], ink: &Ink) {
        let lit = Lit {
            selected: true,
            ..Lit::default()
        };
        let words = |ghost: &&Ghost| ghost.kind == TrackKind::Captions;
        let mut captions: Vec<&Ghost> = ghosts.iter().filter(words).collect();
        captions.sort_by(|a, b| a.rect.left().total_cmp(&b.rect.left()));
        let captions = captions.iter().map(|ghost| (ghost.item, ghost.rect));
        draw::captions(painter, captions, |_| lit);
        let mut painter = painter.clone();
        painter.multiply_opacity(0.85);
        for ghost in ghosts.iter().filter(|ghost| !words(ghost)) {
            draw::item(&painter, ghost.rect, ghost.item, ghost.kind, lit, ink);
        }
    }

    /// Main clips change places, with everything that belongs to them. One alone can also leave
    /// for a track of its own above.
    #[allow(clippy::too_many_arguments)]
    fn move_main(
        &mut self,
        painter: &egui::Painter,
        project: &Project,
        g: &Geometry,
        ink: &Ink,
        mouse: Mouse,
        gesture: &Gesture,
        changes: &mut Vec<Op>,
    ) {
        let (Some(pos), Some(item)) = (mouse.pos, project.item(&gesture.item)) else {
            return;
        };
        let main = project.main();
        let clips: HashSet<String> = (main.items.iter())
            .filter(|item| gesture.moving.contains(&item.id))
            .map(|item| item.id.clone())
            .collect();
        let by = g.time(pos.x) - gesture.press_time;
        let onto = match self.rows.at(pos.y - g.first) {
            _ if clips.len() > 1 => None,
            Aim::Above => Some(Onto::New),
            Aim::Row(index) => match project.tracks[index].kind {
                TrackKind::Overlay if !project.tracks[index].locked => Some(Onto::Track(index)),
                TrackKind::Text | TrackKind::Captions => Some(Onto::New),
                _ => None,
            },
            Aim::Below => None,
        };
        let height = row_height(TrackKind::Main);
        if let Some(onto) = onto {
            let start = (item.start + by).max(0.0);
            let rect = self.lifted(g, onto, pos, (start, start + item.duration), height);
            self.edge_of_rows(painter, g, onto, TrackKind::Overlay);
            let ghost = Ghost {
                item,
                kind: TrackKind::Overlay,
                rect,
            };
            self.ghosts(painter, &[ghost], ink);
            draw::label(
                painter,
                g.board(),
                rect,
                format!("Layer at {}", fine_clock(start)),
            );
            if mouse.released {
                self.dropped = vec![(item.id.clone(), start, item.duration)];
                self.finish(
                    edit::drop_items(project, &[(item.id.clone(), start)], Some(onto)),
                    changes,
                );
            }
            return;
        }
        let shift = Vec2::new(pos.x - g.x(gesture.press_time), 0.0);
        let ghosts: Vec<Ghost> = gesture
            .moving
            .iter()
            .filter_map(|id| {
                let (track, rect) = self.place_of(project, g, id)?;
                Some(Ghost {
                    item: project.item(id)?,
                    kind: project.tracks[track].kind,
                    rect: rect.translate(shift),
                })
            })
            .filter(|ghost| ghost.rect.intersects(g.tracks))
            .collect();
        self.ghosts(painter, &ghosts, ink);
        let others: Vec<&Item> = (main.items.iter())
            .filter(|item| !clips.contains(&item.id))
            .collect();
        let (before, cut) = insertion(&others, g.time(pos.x));
        let row = self.rows.get(0).map_or(0.0, |row| row.top) + g.first;
        painter.vline(g.x(cut), row..=row + height, egui::Stroke::new(3.0, ACCENT));
        let text = if clips.len() > 1 {
            format!("{} clips", clips.len())
        } else {
            format!("Clip {} of {}", before + 1, main.items.len())
        };
        let (_, own) = self
            .place_of(project, g, &item.id)
            .unwrap_or((0, Rect::NOTHING));
        draw::label(painter, g.tracks, own.translate(shift), text);
        if mouse.released {
            let moves = edit::reorder_ops(project, &clips, before);
            if !moves.is_empty() {
                let of = |id: &String| {
                    let item = project.item(id)?;
                    Some((id.clone(), (item.start + by).max(0.0), item.duration))
                };
                self.dropped = gesture.moving.iter().filter_map(of).collect();
            }
            changes.extend(moves);
        }
    }

    /// Titles, captions, layers and sounds move in time, and between tracks of their kind.
    #[allow(clippy::too_many_arguments)]
    fn move_items(
        &mut self,
        ui: &egui::Ui,
        painter: &egui::Painter,
        project: &Project,
        g: &Geometry,
        playhead: f64,
        ink: &Ink,
        mouse: Mouse,
        gesture: &mut Gesture,
        changes: &mut Vec<Op>,
    ) {
        let (Some(pos), Some((from, ii))) = (mouse.pos, project.find(&gesture.item)) else {
            return;
        };
        let (track, item) = (&project.tracks[from], &project.tracks[from].items[ii]);
        let moving: Vec<(usize, &Item)> = (project.tracks.iter().enumerate())
            .flat_map(|(index, track)| track.items.iter().map(move |item| (index, item)))
            .filter(|(_, item)| gesture.moving.contains(&item.id))
            .collect();
        let alone = moving.len() == 1;
        let aim = self.rows.at(pos.y - g.first);
        let footage = item.clip().and_then(|clip| project.asset(&clip.asset));
        let shows = footage.is_some_and(|asset| asset.kind != AssetKind::Audio);
        if alone
            && aim == Aim::Row(0)
            && shows
            && edit::moves_to(item, track.kind, TrackKind::Main)
            && !project.main().locked
        {
            // Among the main clips: it goes between two of them.
            let others: Vec<&Item> = project.main().items.iter().collect();
            let (index, cut) = insertion(&others, g.time(pos.x));
            let row = self.rows.get(0).map_or(0.0, |row| row.top) + g.first;
            let height = row_height(TrackKind::Main);
            let start = (item.start + g.time(pos.x) - gesture.press_time).max(0.0);
            let rect = box_of(start, start + item.duration, row, height, g);
            let ghost = Ghost {
                item,
                kind: TrackKind::Main,
                rect,
            };
            self.ghosts(painter, &[ghost], ink);
            let line = egui::Stroke::new(3.0, ACCENT);
            painter.vline(g.x(cut), row..=row + height, line);
            let text = format!("Clip {} of {}", index + 1, others.len() + 1);
            draw::label(painter, g.tracks, rect, text);
            if mouse.released {
                self.dropped = vec![(item.id.clone(), start, item.duration)];
                self.finish(edit::join_main(project, &item.id, index), changes);
            }
            return;
        }
        let targets = (self.snapping && !mouse.shift)
            .then(|| self.targets(ink, playhead, |other| !gesture.moving.contains(&other.id)));
        let delta = g.time(pos.x) - gesture.press_time;
        let (mut start, _, mut target) = edit_bounds(
            project,
            track,
            item,
            Grab::Move,
            delta,
            targets.as_deref(),
            g.pps,
        );
        // The first one stops at the start of the edit, and all with it.
        let first = (moving.iter())
            .map(|(_, other)| other.start)
            .fold(item.start, f64::min);
        if start < item.start - first {
            start = item.start - first;
            target = None;
        }
        self.guide(ui, painter, g, gesture, target);
        let by = start - item.start;
        let one_row = moving.iter().all(|(index, _)| *index == from);
        let onto = if one_row && !is_look(item) {
            self.onto(project, from, aim, moving.len())
        } else {
            None
        };
        let tall = (self.rows.get(from)).map_or(0.0, |row| row.item_height);
        let ghosts: Vec<Ghost> = moving
            .iter()
            .filter_map(|(index, item)| {
                let span = (item.start + by, item.end() + by);
                let rect = match onto {
                    Some(onto) => self.lifted(g, onto, pos, span, tall),
                    None => {
                        let (_, own) = self.place_of(project, g, &item.id)?;
                        own.translate(Vec2::new((by * f64::from(g.pps)) as f32, 0.0))
                    }
                };
                Some(Ghost {
                    item,
                    kind: project.tracks[*index].kind,
                    rect,
                })
            })
            .collect();
        if let Some(onto) = onto {
            self.edge_of_rows(painter, g, onto, track.kind);
        }
        self.ghosts(painter, &ghosts, ink);
        let own = ghosts.iter().find(|ghost| ghost.item.id == item.id);
        let own = own.map_or(Rect::NOTHING, |ghost| ghost.rect);
        let text = match onto {
            Some(Onto::New) => format!("New track at {}", fine_clock(start)),
            _ if !alone => format!("{} items ({by:+.2} s)", moving.len()),
            _ => format!("Starts at {}", fine_clock(start)),
        };
        draw::label(painter, g.board(), own, text);
        if mouse.released && (by.abs() > 1e-6 || onto.is_some()) {
            let items: Vec<(String, f64)> = (moving.iter())
                .map(|(_, item)| (item.id.clone(), item.start + by))
                .collect();
            self.dropped = (moving.iter())
                .map(|(_, item)| (item.id.clone(), item.start + by, item.duration))
                .collect();
            self.finish(edit::drop_items(project, &items, onto), changes);
        }
    }

    /// The other track that items from `from` are held over, or a new one.
    fn onto(&self, project: &Project, from: usize, aim: Aim, count: usize) -> Option<Onto> {
        let track = &project.tracks[from];
        let sound = track.kind == TrackKind::Audio;
        match aim {
            Aim::Row(index) => {
                let other = &project.tracks[index];
                let fits = index != from && other.kind == track.kind && !other.locked;
                fits.then_some(Onto::Track(index))
            }
            Aim::Above if sound => None,
            Aim::Below if !sound => None,
            Aim::Above | Aim::Below if track.kind == TrackKind::Captions => None,
            Aim::Above | Aim::Below => {
                // Alone on the outermost track of its kind it is there already.
                let mut others = (project.tracks[from + 1..].iter())
                    .filter(|other| other.kind == track.kind && !other.items.is_empty());
                let there = track.items.len() == count && others.next().is_none();
                (!there).then_some(Onto::New)
            }
        }
    }

    /// Where an item is drawn that is held over another track: in its row, or under the pointer
    /// where a new one will be.
    fn lifted(
        &self,
        g: &Geometry,
        onto: Onto,
        pos: Pos2,
        (start, end): (f64, f64),
        height: f32,
    ) -> Rect {
        match onto {
            Onto::Track(index) => {
                let row = self.rows.get(index);
                let (top, height) = row.map_or((0.0, height), |row| (row.top, row.item_height));
                box_of(start, end, g.first + top, height, g)
            }
            Onto::New => box_of(start, end, pos.y - height * 0.5, height, g),
        }
    }

    /// The line where a new track will be.
    fn edge_of_rows(&self, painter: &egui::Painter, g: &Geometry, onto: Onto, kind: TrackKind) {
        if onto == Onto::New {
            let y = if kind == TrackKind::Audio {
                g.first + self.rows.height()
            } else {
                g.first - TOP / 2.0
            };
            painter.hline(g.tracks.x_range(), y, egui::Stroke::new(3.0, ACCENT));
        }
    }

    fn finish(&mut self, edit: anyhow::Result<edit::Edit>, changes: &mut Vec<Op>) {
        match edit {
            Ok(edit) => changes.extend(edit.ops),
            Err(error) => {
                self.dropped.clear();
                self.trouble = Some(format!("{error:#}"));
            }
        }
    }

    /// What a right click is on. It selects the item unless that is part of the selection.
    pub(super) fn right_click(
        &self,
        project: &Project,
        g: &Geometry,
        selection: &mut HashSet<String>,
        hit: Option<Hit>,
        pos: Pos2,
    ) -> On {
        let at = project.canvas.snap(g.time(pos.x)).min(g.duration);
        if g.ruler.contains(pos) {
            return On::Ruler(at);
        }
        let Some(hit) = hit else {
            return On::Nothing(at);
        };
        if project.tracks[hit.track].locked {
            return On::Locked(hit.track);
        }
        if !selection.contains(&hit.item.id) {
            *selection = edit::together(project, hit.item).into_iter().collect();
        }
        On::Item(hit.item.id.clone())
    }
}

/// What moves when `item` is dragged: the selection it is part of. With a main clip go the other
/// selected main clips and what belongs to each of them; without one the main clips stay.
fn company(
    project: &Project,
    track: &Track,
    item: &Item,
    selection: &HashSet<String>,
) -> HashSet<String> {
    let main = track.kind == TrackKind::Main;
    let mut all: HashSet<String> = edit::chosen(project, selection)
        .filter(|(track, _)| (track.kind == TrackKind::Main) == main)
        .map(|(_, item)| item.id.clone())
        .collect();
    if !all.contains(&item.id) {
        all.clear();
    }
    all.insert(item.id.clone());
    if main {
        let along: Vec<String> = all.iter().flat_map(|id| ops::along(project, id)).collect();
        all.extend(along);
    }
    all
}

/// Where a clip held at `at` goes among `others`: how many of them stay before it, and the time
/// of the cut.
fn insertion(others: &[&Item], at: f64) -> (usize, f64) {
    let before = others
        .iter()
        .take_while(|item| item.start + item.duration * 0.5 < at)
        .count();
    let cut = others.get(before).map_or_else(
        || others.last().map_or(0.0, |item| item.end()),
        |item| item.start,
    );
    (before, cut)
}

/// Where a drag of `delta` seconds puts the item's start and end, and the time one of them
/// snapped to. `targets` are the times that pull, None without snapping.
pub(super) fn edit_bounds(
    project: &Project,
    track: &Track,
    item: &Item,
    grab: Grab,
    delta: f64,
    targets: Option<&[f64]>,
    pps: f32,
) -> (f64, f64, Option<f64>) {
    let snap = |time| snap_time(time, targets?.iter().copied(), pps);
    // Clamping can move an edge off what it snapped to.
    let edge = |raw: f64, min: f64, max: f64| {
        let target = snap(raw);
        let at = target.unwrap_or(raw).clamp(min, max.max(min));
        (at, target.filter(|target| *target == at))
    };
    // An edge stops at the neighbour. The main track makes room instead.
    let beside = |after: bool| {
        let others = (track.items.iter())
            .filter(|other| track.kind != TrackKind::Main && other.id != item.id)
            .filter(|other| is_look(other) == is_look(item));
        let edges = others.filter_map(|other| {
            if after {
                (other.start >= item.end() - 1e-3).then_some(other.start)
            } else {
                (other.end() <= item.start + 1e-3).then_some(other.end())
            }
        });
        if after {
            edges.fold(f64::INFINITY, f64::min)
        } else {
            edges.fold(0.0, f64::max)
        }
    };
    match grab {
        Grab::Left => {
            let min_duration = (1.0 / project.canvas.fps.max(1.0)).min(item.duration);
            let min = item
                .clip()
                .map_or(0.0, |c| (item.start - c.src_in / c.speed).max(0.0))
                .max(beside(false).min(item.start));
            let mut max = item.end() - min_duration;
            if let ItemBody::Caption(cap) = &item.body
                && let Some(last) = cap.words.last()
            {
                max = max.min(item.start + (last.start + last.end) * 0.5 - 1e-6);
            }
            let (start, target) = edge(item.start + delta, min, max);
            (start, item.end(), target)
        }
        Grab::Right => {
            let min_duration = (1.0 / project.canvas.fps.max(1.0)).min(item.duration);
            let mut min = item.start + min_duration;
            if let ItemBody::Caption(cap) = &item.body
                && let Some(first) = cap.words.first()
            {
                min = min.max(item.start + (first.start + first.end) * 0.5 + 1e-6);
            }
            let max = item
                .clip()
                .and_then(|c| project.asset(&c.asset).map(|a| (a, c)))
                .filter(|(a, _)| a.kind != AssetKind::Image && a.duration > 0.0)
                .map_or(f64::INFINITY, |(a, c)| {
                    item.start + (a.duration - c.src_in) / c.speed
                })
                .min(beside(true).max(item.end()));
            let (end, target) = edge(item.end() + delta, min, max);
            (item.start, end, target)
        }
        _ => {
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
    }
}

/// The new length and the change, to a hundredth of a second: "0:02.84 (-0.52 s)".
pub(super) fn trim_label(duration: f64, before: f64) -> String {
    format!("{} ({:+.2} s)", fine_clock(duration), duration - before)
}
