//! Timeline gestures preview locally and emit editor operations only on release.

use std::collections::{HashMap, HashSet};

use eframe::egui::{self, Align2, FontId, Pos2, Rect, Stroke, StrokeKind, Vec2};
use veecut_engine::{ops::Op, project::*};

use crate::notes::{Notes, State};
use crate::theme::*;

const GUTTER: f32 = 176.0;
const RULER: f32 = 34.0;
const BASE_PPS: f32 = 50.0;
const EDGE: f32 = 7.0;
const FIT_PADDING: f32 = 32.0;
const MAX_ZOOM: f32 = 100.0;
const LOOK_LANE: f32 = 30.0;

pub(crate) struct Timeline {
    zoom: f32,
    zoom_factor: f32,
    fitted: bool,
    clicked_item: bool,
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
}

impl Default for Timeline {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            zoom_factor: 1.0,
            fitted: true,
            clicked_item: false,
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
}

impl Timeline {
    pub fn zoom_in(&mut self) {
        self.zoom_factor *= 1.7;
    }

    pub fn zoom_out(&mut self) {
        self.zoom_factor /= 1.7;
    }

    pub fn fit_zoom(&mut self) {
        self.fitted = true;
        self.zoom_factor = 1.0;
    }

    /// Leave the zoom alone. Pan only when a jump would land off screen.
    pub(crate) fn reveal(&mut self, at: f64) {
        if !self.fitted
            && let Some(g) = self.geometry
        {
            let x = time_to_x(at, g.origin, g.pps);
            if !(g.tracks.left()..g.tracks.right()).contains(&x) {
                self.scroll_x =
                    (self.scroll_x + x - g.tracks.left() - g.tracks.width() * 0.2).max(0.0);
            }
        }
    }

    pub fn panel_height(project: &Project) -> f32 {
        RULER + ordered_tracks(project).take(8).map(|(_, track)| {
            let (base, look) = collapsed_row(track);
            base + if look.is_some() { LOOK_LANE } else { 0.0 }
        }).sum::<f32>()
            + 26.0 // Toolbar
            + 2.0 * f32::from(PANEL_MARGIN)
            + 16.0 // Spacing and room for the horizontal scrollbar when zoomed in.
    }

    pub fn clicked_item(&self) -> bool {
        self.clicked_item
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
        let mut ops = Vec::new();
        self.clicked_item = false;
        self.clicked_note = None;
        self.ask_selection = false;
        self.trim = None;
        let old_zoom = self.zoom;
        let panel = ui.max_rect();
        ui.horizontal_wrapped(|ui| {
            ui.strong("Timeline");
            let can_split = cut_targets(project, selection, *playhead).next().is_some();
            if ui
                .add_enabled(can_split, egui::Button::new("Split"))
                .on_hover_text(format!(
                    "Split at the playhead ({})",
                    chord(ui, egui::Modifiers::NONE, egui::Key::S)
                ))
                .on_disabled_hover_text("Move the playhead onto a clip to split it.")
                .clicked()
            {
                ops.extend(cut_ops(project, selection, *playhead, Cut::Split));
                self.gesture = None;
            }
            if ui
                .add_enabled(!selection.is_empty(), egui::Button::new("Delete"))
                .on_hover_text("Delete selection (Delete)")
                .on_disabled_hover_text("Select something to delete first.")
                .clicked()
            {
                ops.extend(delete_ops(project, selection));
                selection.clear();
                self.gesture = None;
            }
            ui.separator();
            ui.checkbox(&mut self.snapping, "Snap")
                .on_hover_text("Toggle snapping (N). Hold Shift to turn it off while dragging.");
            if ui
                .button("Zoom out")
                .on_hover_text(format!(
                    "Zoom out ({})",
                    chord(ui, egui::Modifiers::COMMAND, egui::Key::Minus)
                ))
                .clicked()
            {
                self.zoom_out();
            }
            if ui
                .button("Zoom in")
                .on_hover_text(format!(
                    "Zoom in ({})",
                    chord(ui, egui::Modifiers::COMMAND, egui::Key::Equals)
                ))
                .clicked()
            {
                self.zoom_in();
            }
            if ui
                .button("Fit")
                .on_hover_text(format!(
                    "Fit the whole edit ({})",
                    chord(ui, egui::Modifiers::SHIFT, egui::Key::Z)
                ))
                .clicked()
            {
                self.fit_zoom();
            }
            ui.separator();
            self.ask_selection = ui
                .add_enabled(!selection.is_empty(), egui::Button::new("Ask agent"))
                .on_hover_text("Pin the selected items to a new note. Review it before sending.")
                .on_disabled_hover_text("Select a clip, caption or other timeline item first.")
                .clicked();
        });

        let area = ui.available_rect_before_wrap();
        let zooming = ui.input(|i| i.modifiers.ctrl || i.modifiers.command);
        if zooming && ui.rect_contains_pointer(area) && self.gesture.is_none() && !self.scrubbing {
            let wheel = ui.input(|i| {
                i.events
                    .iter()
                    .filter_map(|event| match event {
                        egui::Event::MouseWheel {
                            delta, modifiers, ..
                        } if modifiers.ctrl || modifiers.command => Some(delta.y),
                        _ => None,
                    })
                    .sum::<f32>()
            });
            self.zoom_factor *= (wheel * 0.005).exp();
        }
        let duration = project.duration();
        if self.fitted {
            self.zoom = fit_zoom(area.width(), duration);
            self.scroll_x = 0.0;
        }
        // Stay fitted across resizes and text zooms until an explicit timeline zoom.
        self.fitted &= self.zoom_factor == 1.0;
        self.zoom = (self.zoom * std::mem::replace(&mut self.zoom_factor, 1.0))
            .clamp(f32::MIN_POSITIVE, MAX_ZOOM);
        if !self.fitted && self.zoom != old_zoom {
            let anchor = ui
                .input(|i| i.pointer.hover_pos())
                .filter(|p| area.contains(*p))
                .map_or((area.width() - GUTTER).max(0.0) * 0.5, |p| {
                    (p.x - area.left() - GUTTER).max(0.0)
                });
            self.scroll_x = ((self.scroll_x + anchor) * self.zoom / old_zoom - anchor).max(0.0);
        }
        let pps = BASE_PPS * self.zoom;
        let end = GUTTER + time_to_x(duration.max(*playhead), 0.0, pps);
        // Leave room to extend the last clip when zoomed in, but no scrollbar at Fit.
        let width = if end + 12.0 <= area.width() {
            area.width()
        } else {
            end + (10.0 * pps).max(12.0)
        };
        self.rows
            .resize_with(project.tracks.len(), TrackRows::default);
        for (track, rows) in project.tracks.iter().zip(&mut self.rows) {
            rows.update(track, self.expanded_looks.contains(&track.id));
        }
        let height = RULER + self.rows.iter().map(TrackRows::height).sum::<f32>();
        let scroll = egui::ScrollArea::both()
            .id_salt("timeline-scroll")
            .auto_shrink([false, false])
            .horizontal_scroll_offset(self.scroll_x)
            .scroll_source(egui::scroll_area::ScrollSource {
                mouse_wheel: !zooming,
                ..egui::scroll_area::ScrollSource::SCROLL_BAR
            })
            .show_viewport(ui, |ui, viewport| {
                let (canvas, response) = ui.allocate_exact_size(
                    Vec2::new(width, height.max(viewport.height())),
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
                });
                let painter = ui.painter().with_clip_rect(time_clip);
                painter.rect_filled(canvas, 0.0, BG_PANEL);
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

                let mut top = canvas.top() + RULER;
                for (row, (index, track)) in ordered_tracks(project).enumerate() {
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
                    painter.rect_filled(
                        row_rect,
                        0.0,
                        if row % 2 == 0 { BG_RAISED } else { BG_PANEL },
                    );
                    painter.hline(
                        row_rect.x_range(),
                        row_rect.bottom(),
                        Stroke::new(1.0, LINE),
                    );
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
                        if rect.intersects(time_clip) {
                            paint_item(
                                &painter,
                                rect,
                                item,
                                project,
                                track.kind,
                                selection.contains(&item.id),
                                pps,
                                waveforms,
                            );
                        }
                        if inside && pointer.is_some_and(|p| rect.contains(p)) {
                            hovered_item = Some((track, item, rect, row_offset));
                        }
                    }
                    top += height;
                }

                paint_ruler(&painter, canvas, origin, pps, project, notes);
                let pin = pointer
                    .filter(|p| inside && (p.y - canvas.top() - 26.0).abs() <= 7.0)
                    .and_then(|pos| {
                        notes
                            .rows
                            .iter()
                            .rev()
                            .map(|note| {
                                (note, (pos.x - time_to_x(note.marker.at, origin, pps)).abs())
                            })
                            .filter(|(_, distance)| *distance <= 6.0)
                            .min_by(|a, b| a.1.total_cmp(&b.1))
                            .map(|(note, _)| note)
                    });
                if let Some(note) = pin {
                    response.clone().on_hover_text(&note.marker.note);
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
                            self.clicked_item = true;
                            if additive {
                                if !selection.insert(item.id.clone()) {
                                    selection.remove(&item.id);
                                }
                            } else if !selection.contains(&item.id) || selection.len() != 1 {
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
                        *playhead = x_to_time(pos.x, origin, pps);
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
                            let snap = self.snapping && !shift;
                            let (start, end) = edit_bounds(
                                project,
                                item,
                                gesture.mode,
                                delta,
                                *playhead,
                                pps,
                                snap,
                            );
                            let top = canvas.top()
                                + RULER
                                + ordered_tracks(project)
                                    .take_while(|(index, _)| *index != ti)
                                    .map(|(index, _)| self.rows[index].height())
                                    .sum::<f32>()
                                + gesture.row_offset;
                            let height = row_height(track);
                            let ghost = item_rect(start, end, top, height, origin, pps);
                            painter.rect(
                                ghost,
                                4.0,
                                ACCENT.gamma_multiply(0.25),
                                Stroke::new(2.0, ACCENT),
                                StrokeKind::Inside,
                            );
                            painter.with_clip_rect(ghost.intersect(time_clip)).text(
                                ghost.left_top() + Vec2::new(8.0, 7.0),
                                Align2::LEFT_TOP,
                                format!("{} to {}", format_clock(start), format_clock(end)),
                                FontId::monospace(11.0),
                                TEXT,
                            );
                            let mut index = None;
                            if gesture.mode == EditMode::Move && track.kind == TrackKind::Main {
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
                                ops.extend(self.trim.take());
                                match gesture.mode {
                                    EditMode::Move if index.is_some_and(|at| at != ii) => {
                                        ops.push(Op::Move {
                                            item: item.id.clone(),
                                            start: None,
                                            track: None,
                                            index,
                                        })
                                    }
                                    EditMode::Move
                                        if index.is_none() && (start - item.start).abs() > 1e-6 =>
                                    {
                                        ops.push(Op::Move {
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
                        "{}\n{} to {}\nDrag to move. Drag an edge to trim.",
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
                    if ui
                        .add_enabled(!track.hidden, egui::Button::new("Ask agent about this"))
                        .on_disabled_hover_text("Show this track to target its items.")
                        .clicked()
                    {
                        selection.clear();
                        selection.insert(id.clone());
                        self.ask_selection = true;
                        ui.close();
                    }
                    if ui
                        .add_enabled(can_split_at(item, *playhead), egui::Button::new("Split"))
                        .on_disabled_hover_text("Move the playhead onto this clip to split it.")
                        .clicked()
                    {
                        ops.push(Op::Split {
                            at: *playhead,
                            track: Some(track.id.clone()),
                        });
                        ui.close();
                    }
                    if ui.button("Duplicate").clicked() {
                        ops.push(Op::Duplicate { item: id.clone() });
                        ui.close();
                    }
                    if ui.button("Delete").clicked() {
                        selection.remove(&id);
                        ops.push(Op::Delete { item: id });
                        ui.close();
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
                            painter.text(
                                pos + Vec2::new(8.0, 8.0),
                                Align2::LEFT_TOP,
                                format_clock(at),
                                FontId::monospace(12.0),
                                ACCENT,
                            );
                            if ui.input(|i| i.pointer.any_released()) {
                                egui::DragAndDrop::take_payload::<String>(ui.ctx());
                                ops.push(Op::AddClip {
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
                            painter.text(
                                pos + Vec2::new(8.0, 8.0),
                                Align2::LEFT_TOP,
                                "Use a video or audio track",
                                FontId::proportional(12.0),
                                TEXT,
                            );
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
                    painter.text(
                        pos + Vec2::new(8.0, 8.0),
                        Align2::LEFT_TOP,
                        format!(
                            "Add {} on {} at {}",
                            preset.label(),
                            track.map_or("Text", |track| track.name.as_str()),
                            format_clock(at)
                        ),
                        FontId::proportional(12.0),
                        ACCENT,
                    );
                    if ui.input(|i| i.pointer.any_released()) {
                        egui::DragAndDrop::take_payload::<TextPreset>(ui.ctx());
                        let mut op = preset_text(*preset, at);
                        if let (Op::AddText { track: target, .. }, Some(track)) = (&mut op, track) {
                            *target = Some(track.id.clone());
                        }
                        ops.push(op);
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
                painter.vline(x, canvas.y_range(), Stroke::new(1.5, PLAYHEAD));
                painter.add(egui::Shape::convex_polygon(
                    vec![
                        Pos2::new(x - 6.0, canvas.top()),
                        Pos2::new(x + 6.0, canvas.top()),
                        Pos2::new(x + 6.0, canvas.top() + 8.0),
                        Pos2::new(x, canvas.top() + 14.0),
                        Pos2::new(x - 6.0, canvas.top() + 8.0),
                    ],
                    PLAYHEAD,
                    Stroke::NONE,
                ));
                show_gutter(ui, canvas, gutter_left, project, &self.rows, &mut ops);
            });
        self.scroll_x = scroll.state.clamped_offset().x;
        ops
    }
}

fn ordered_tracks(project: &Project) -> impl Iterator<Item = (usize, &Track)> {
    let tracks = project.tracks.iter().enumerate();
    tracks
        .clone()
        .filter(|(_, t)| t.kind == TrackKind::Main)
        .chain(tracks.filter(|(_, t)| t.kind != TrackKind::Main))
}

/// Whether a file of `kind` may go on a `track` track. A Files card dragged onto a track and a
/// file dropped from outside follow the same rule.
pub(crate) fn takes(track: TrackKind, kind: AssetKind) -> bool {
    matches!(
        track,
        TrackKind::Main | TrackKind::Overlay | TrackKind::Audio
    ) && !(track == TrackKind::Audio && kind == AssetKind::Image)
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
    if track.items.is_empty() {
        return 24.0;
    }
    match track.kind {
        TrackKind::Main => 56.0,
        TrackKind::Overlay | TrackKind::Audio => 40.0,
        TrackKind::Text | TrackKind::Captions => 32.0,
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

fn collapsed_row(track: &Track) -> (f32, Option<LookSpan>) {
    let mut start = f64::INFINITY;
    let mut end = f64::NEG_INFINITY;
    let mut count = 0;
    for item in track.items.iter().filter(|item| is_look(item)) {
        start = start.min(item.start);
        end = end.max(item.end());
        count += 1;
    }
    let base = if count > 0 && count == track.items.len() {
        0.0
    } else {
        row_height(track)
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
    fn update(&mut self, track: &Track, expanded: bool) {
        (self.base_height, self.look) = collapsed_row(track);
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

fn time_to_x(time: f64, origin: f32, pps: f32) -> f32 {
    origin + (time * f64::from(pps)) as f32
}

fn x_to_time(x: f32, origin: f32, pps: f32) -> f64 {
    (f64::from(x - origin) / f64::from(pps)).max(0.0)
}

fn snap_time(time: f64, targets: impl Iterator<Item = f64>, pps: f32) -> f64 {
    let mut best = time;
    let mut distance = 10.0 / f64::from(pps);
    for target in targets {
        let d = (time - target).abs();
        if target >= 0.0 && d <= distance + 1e-9 {
            best = target;
            distance = d;
        }
    }
    best
}

fn edit_bounds(
    project: &Project,
    item: &Item,
    mode: EditMode,
    delta: f64,
    playhead: f64,
    pps: f32,
    snapping: bool,
) -> (f64, f64) {
    let targets = || {
        project
            .tracks
            .iter()
            .flat_map(|t| &t.items)
            .filter(|i| i.id != item.id)
            .flat_map(|i| [i.start, i.end()])
            .chain([0.0, playhead])
    };
    let snap = |t| {
        if snapping {
            snap_time(t, targets(), pps)
        } else {
            t
        }
    };
    match mode {
        EditMode::Move => {
            let raw = (item.start + delta).max(0.0);
            let start = if snapping {
                snap_time(raw, targets().flat_map(|t| [t, t - item.duration]), pps)
            } else {
                raw
            };
            (start, start + item.duration)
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
            (
                snap(item.start + delta).clamp(min, max.max(min)),
                item.end(),
            )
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
            (
                item.start,
                snap(item.end() + delta).clamp(min, max.max(min)),
            )
        }
    }
}

fn item_rect(start: f64, end: f64, top: f32, height: f32, origin: f32, pps: f32) -> Rect {
    let left = time_to_x(start, origin, pps);
    Rect::from_min_max(
        Pos2::new(left, top + 5.0),
        Pos2::new(
            time_to_x(end, origin, pps).max(left + 3.0),
            top + height - 5.0,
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

fn chord(ui: &egui::Ui, modifiers: egui::Modifiers, key: egui::Key) -> String {
    shortcut_name(modifiers, key, ui.ctx().os().is_mac())
}

/// Platform name for a chord. `mac` is injected so tests do not depend on the host.
pub(crate) fn shortcut_name(modifiers: egui::Modifiers, key: egui::Key, mac: bool) -> String {
    let mut text = egui::ModifierNames::NAMES.format(&modifiers, mac);
    let key = key.name();
    if text.is_empty() {
        key.to_string()
    } else {
        text.push('+');
        text.push_str(key);
        text
    }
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

/// What S, Q, W and the Split button cut: the selected items under `at`, or with none of those,
/// the main clip there. Titles, captions and music over the clip stay whole.
fn cut_targets<'a>(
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
        ItemBody::Caption(caption) => caption
            .words
            .first()
            .map(|word| strip_emphasis(&word.text))
            .filter(|text| !text.is_empty())
            .unwrap_or_else(|| "Caption".into()),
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
    painter.rect(
        rect,
        4.0,
        TRACK_LOOK,
        Stroke::new(
            1.0,
            if response.hovered() || response.has_focus() {
                ACCENT
            } else {
                LINE_STRONG
            },
        ),
        StrokeKind::Inside,
    );
    let count = count.to_string();
    let badge_width = (7.0 * count.len() as f32 + 7.0).max(20.0);
    let badge = Rect::from_min_size(
        rect.left_center() + Vec2::new(16.0, -7.0),
        Vec2::new(badge_width, 14.0),
    );
    let painter = painter.with_clip_rect(rect);
    painter.rect_filled(badge, 7.0, BG_APP);
    painter.text(
        badge.center(),
        Align2::CENTER_CENTER,
        count,
        FontId::monospace(11.0),
        TEXT,
    );
    painter.text(
        rect.left_center() + Vec2::new(9.0, 0.0),
        Align2::CENTER_CENTER,
        if expanded { "▾" } else { "▸" },
        FontId::proportional(12.0),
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
    pps: f32,
    waveforms: &HashMap<String, Vec<f32>>,
) {
    let asset = item.clip().and_then(|c| project.asset(&c.asset));
    let color = match (&item.body, kind) {
        (ItemBody::Shape(_), _) => TRACK_SHAPE,
        (ItemBody::Adjust(_), _) => TRACK_ADJUST,
        (_, TrackKind::Text) => TRACK_TEXT,
        (_, TrackKind::Captions) => TRACK_CAPTION,
        (_, TrackKind::Audio) => TRACK_AUDIO,
        (_, TrackKind::Main | TrackKind::Overlay) => TRACK_CLIP,
    };
    painter.rect(
        rect,
        4.0,
        color,
        Stroke::new(
            if selected { 2.0 } else { 1.0 },
            if selected {
                ACCENT
            } else {
                color.gamma_multiply(1.5)
            },
        ),
        StrokeKind::Inside,
    );
    let clipped = painter.with_clip_rect(rect.shrink(3.0).intersect(painter.clip_rect()));
    // Keep the label in view while panning a long clip. At Fit, most cuts in a long
    // recording are too narrow for even one letter; don't look up or lay out their text.
    if clipped.clip_rect().width() >= 12.0 {
        clipped.text(
            Pos2::new(clipped.clip_rect().left() + 5.0, rect.top() + 9.0),
            Align2::LEFT_CENTER,
            item_label(item, project, kind),
            FontId::proportional(12.0),
            TEXT,
        );
    }
    for x in [rect.left() + 3.0, rect.right() - 3.0] {
        painter.vline(
            x,
            rect.center().y - 6.0..=rect.center().y + 6.0,
            Stroke::new(1.0, if selected { ACCENT } else { TEXT_MUTED }),
        );
    }
    if let (Some(clip), Some(asset)) = (item.clip(), asset) {
        if asset.kind == AssetKind::Audio || (asset.kind == AssetKind::Video && asset.has_audio) {
            if let Some(peaks) = waveforms.get(&clip.asset) {
                let wave = Rect::from_min_max(
                    Pos2::new(rect.left() + 4.0, rect.top() + 18.0),
                    Pos2::new(rect.right() - 4.0, rect.bottom() - 4.0),
                );
                let visible = wave.intersect(clipped.clip_rect());
                let mut x = visible.left();
                while x < visible.right() {
                    // Peaks cover 10 ms of source, not timeline time. Aggregate each screen column.
                    let from =
                        clip.src_in + f64::from((x - rect.left()).max(0.0) / pps) * clip.speed;
                    let to = clip.src_in
                        + f64::from((x + 2.0 - rect.left()).max(0.0) / pps) * clip.speed;
                    let a = ((from * 100.0).floor() as usize).min(peaks.len());
                    let b = ((to * 100.0).ceil() as usize)
                        .max(a.saturating_add(1))
                        .min(peaks.len());
                    let peak = peaks[a..b]
                        .iter()
                        .copied()
                        .filter(|v| v.is_finite())
                        .map(f32::abs)
                        .fold(0.0, f32::max)
                        .clamp(0.0, 1.0);
                    let half = peak * wave.height().max(0.0) * 0.5;
                    clipped.vline(
                        x,
                        wave.center().y - half..=wave.center().y + half,
                        Stroke::new(1.0, TEXT_MUTED),
                    );
                    x += 2.0;
                }
            }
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
    let ruler = Rect::from_min_max(canvas.min, Pos2::new(canvas.right(), canvas.top() + RULER));
    painter.rect_filled(ruler, 0.0, BG_HOVER);
    let desired = 90.0 / f64::from(pps);
    let fps = project.canvas.fps;
    let frames = desired < 1.0;
    let step = if frames {
        ruler_step(desired * fps) / fps
    } else {
        ruler_step(desired)
    };
    let first = (x_to_time(painter.clip_rect().left(), origin, pps) / step).floor() as u64;
    let last = (x_to_time(painter.clip_rect().right(), origin, pps) / step).ceil() as u64;
    for tick in first..=last {
        let time = tick as f64 * step;
        let x = time_to_x(time, origin, pps);
        painter.vline(
            x,
            canvas.top() + 22.0..=canvas.top() + RULER,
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
        painter.galley(Pos2::new(left, canvas.top() + 3.0), label, TEXT_MUTED);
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
        painter.vline(
            x,
            canvas.top() + 22.0..=canvas.bottom(),
            Stroke::new(0.5, color.gamma_multiply(0.6)),
        );
        painter.circle_filled(Pos2::new(x, canvas.top() + 26.0), 4.0, color);
        painter
            .with_clip_rect(
                Rect::from_min_max(
                    Pos2::new(x + 5.0, canvas.top() + 19.0),
                    Pos2::new((x + 150.0).min(canvas.right()), canvas.top() + RULER),
                )
                .intersect(painter.clip_rect()),
            )
            .text(
                Pos2::new(x + 7.0, canvas.top() + 21.0),
                Align2::LEFT_TOP,
                &marker.note,
                FontId::proportional(11.0),
                color,
            );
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
        painter.circle_filled(Pos2::new(x, canvas.top() + 26.0), 4.5, color);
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
    painter.rect_filled(gutter, 0.0, BG_RAISED);
    painter.text(
        Pos2::new(left + 10.0, canvas.top() + 10.0),
        Align2::LEFT_TOP,
        "Tracks",
        FontId::proportional(12.0),
        TEXT_MUTED,
    );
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
        if !row.intersects(painter.clip_rect()) {
            continue;
        }
        painter.hline(row.x_range(), row.top(), Stroke::new(1.0, LINE));
        let kind = match track.kind {
            TrackKind::Main => "Main video",
            TrackKind::Overlay => "Video overlay",
            TrackKind::Text => "Text",
            TrackKind::Captions => "Captions",
            TrackKind::Audio => "Audio",
        };
        let show_kind = !track.items.is_empty() && !track.name.eq_ignore_ascii_case(kind);
        let toggle_rect = Rect::from_center_size(
            Pos2::new(row.right() - 16.0, row.center().y),
            Vec2::new(28.0, 24.0),
        );
        let label_clip = Rect::from_min_max(
            Pos2::new(row.left() + 8.0, row.top()),
            Pos2::new(toggle_rect.left() - 4.0, row.bottom()),
        );
        let label = painter.with_clip_rect(label_clip.intersect(painter.clip_rect()));
        let y = row.center().y;
        label.text(
            Pos2::new(label_clip.left(), y - if show_kind { 6.0 } else { 0.0 }),
            Align2::LEFT_CENTER,
            &track.name,
            FontId::proportional(12.0),
            TEXT,
        );
        if show_kind {
            label.text(
                Pos2::new(label_clip.left(), y + 6.0),
                Align2::LEFT_CENTER,
                kind,
                FontId::proportional(11.0),
                TEXT_MUTED,
            );
        }
        ui.interact(
            label_clip,
            ui.make_persistent_id(("track-label", &track.id)),
            egui::Sense::hover(),
        )
        .on_hover_ui(|ui| {
            ui.label(&track.name);
            if !track.name.eq_ignore_ascii_case(kind) {
                ui.weak(kind);
            }
        });
        let audio = track.kind == TrackKind::Audio;
        let (field, off, action) = match (audio, track.muted, track.hidden) {
            (true, true, _) => ("muted", true, "Unmute"),
            (true, false, _) => ("muted", false, "Mute"),
            (false, _, true) => ("hidden", true, "Show"),
            (false, _, false) => ("hidden", false, "Hide"),
        };
        if track_toggle(ui, &painter, toggle_rect, track, audio, off, action) {
            ops.push(Op::Set {
                path: format!("/tracks/{index}/{field}"),
                value: serde_json::Value::Bool(!off),
            });
        }
    }
    painter.vline(
        left + GUTTER - 1.0,
        canvas.y_range(),
        Stroke::new(1.0, LINE_STRONG),
    );
}

fn track_toggle(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    rect: Rect,
    track: &Track,
    audio: bool,
    off: bool,
    action: &str,
) -> bool {
    let response = ui
        .push_id(&track.id, |ui| {
            ui.place(rect, egui::Button::new("").small().min_size(rect.size()))
        })
        .inner
        .on_hover_ui(|ui| {
            ui.label(format!("{action} {}", track.name));
        });
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{action} {}", track.name))
    });
    let center = response.rect.center();
    let stroke = Stroke::new(1.2, if off { TEXT_MUTED } else { TEXT });
    let line = |points: &[(f32, f32)]| {
        for pair in points.windows(2) {
            let p = |(x, y)| center + Vec2::new(x, y);
            painter.line_segment([p(pair[0]), p(pair[1])], stroke);
        }
    };
    if audio {
        line(&[
            (-7.0, -2.0),
            (-4.0, -2.0),
            (0.0, -5.0),
            (0.0, 5.0),
            (-4.0, 2.0),
            (-7.0, 2.0),
            (-7.0, -2.0),
        ]);
        if !off {
            line(&[(3.0, -3.0), (5.0, 0.0), (3.0, 3.0)]);
            line(&[(6.0, -5.0), (8.0, 0.0), (6.0, 5.0)]);
        }
    } else {
        line(&[
            (-7.0, 0.0),
            (-4.0, -3.0),
            (0.0, -4.0),
            (4.0, -3.0),
            (7.0, 0.0),
            (4.0, 3.0),
            (0.0, 4.0),
            (-4.0, 3.0),
            (-7.0, 0.0),
        ]);
        if !off {
            painter.circle_filled(center, 1.6, TEXT);
        }
    }
    if off {
        line(&[(-7.0, 6.0), (7.0, -6.0)]);
    }
    response.clicked()
}

fn ruler_step(desired: f64) -> f64 {
    let desired = desired.max(1.0);
    let power = 10.0_f64.powf(desired.log10().floor());
    [1.0, 2.0, 5.0, 10.0]
        .into_iter()
        .map(|step| step * power)
        .find(|step| *step >= desired)
        .unwrap_or(power * 10.0)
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
            items: vec![
                make_item("manual", 0.0, 4.0),
                make_item("look-card", 0.5, 1.0),
                make_item("look-ink", 0.5, 0.75),
                make_item("look-later", 2.0, 1.0),
            ],
        };
        let mut rows = TrackRows::default();
        rows.update(&track, false);
        let span = rows.look.unwrap();
        assert_eq!((span.start, span.end, span.count), (0.5, 3.0, 3));
        assert_eq!(rows.height(), 40.0 + LOOK_LANE);
        assert!(rows.look_items.is_empty());

        rows.update(&track, true);
        assert_eq!(rows.look_items, [(1, 0), (2, 1), (3, 0)]);
        assert_eq!(rows.height(), 120.0 + LOOK_LANE);

        let mut track = track;
        track.items.remove(0);
        rows.update(&track, false);
        assert_eq!(rows.height(), LOOK_LANE);
        assert!(rows.look_items.is_empty());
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

    #[test]
    fn ruler_stays_on_whole_seconds_until_it_can_use_frames() {
        assert_eq!(ruler_minutes(126.0), "2:06");
        assert_eq!(fine_clock(61.5), "1:01.50");
        assert_eq!(fine_clock(10.0 / 30.0), "0:00.33");
        assert_eq!(ruler_step(2.2), 5.0);
        assert_eq!(ruler_step(0.4), 1.0);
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
        assert_eq!(snap_time(4.12, [4.0, 4.15].into_iter(), 50.0), 4.15);
        assert_eq!(snap_time(4.0, [4.2].into_iter(), 50.0), 4.2);
        assert_eq!(snap_time(4.0, [4.21].into_iter(), 50.0), 4.0);
        assert_eq!(snap_time(4.12, [4.0].into_iter(), 5000.0), 4.12);
        assert_eq!(snap_time(4.12, [4.0].into_iter(), 5.0), 4.0);
        assert_eq!(snap_time(0.05, [-0.05].into_iter(), 50.0), 0.05);
        assert_eq!(snap_time(3.0, [].into_iter(), 50.0), 3.0);
    }

    #[test]
    fn a_dropped_file_lands_on_the_row_and_time_under_the_pointer() {
        let mut project = Project::new("drop", VideoKind::default(), Canvas::vertical());
        // The main track draws first wherever it sits in the list; with a clip its row is 56 px,
        // an empty row 24 px.
        project.tracks.swap(0, 1);
        project.tracks[1].items.push(Item::new(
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
                rows.update(track, false);
                rows
            })
            .collect();
        let (top, origin, pps) = (100.0, 300.0, 50.0);
        let under = |x, y| track_at(&project, &rows, top, origin, pps, Pos2::new(x, y));
        let first = top + RULER;
        assert_eq!(under(400.0, first + 1.0), Some((1, 2.0)));
        assert_eq!(under(400.0, first + 55.0), Some((1, 2.0)));
        assert_eq!(under(425.0, first + 57.0), Some((0, 2.5)));
        assert_eq!(under(400.0, first + 56.0 + 24.0 + 1.0), Some((2, 2.0)));
        // Left of time zero is time zero; the ruler and the space under the rows take nothing.
        assert_eq!(under(250.0, first + 1.0), Some((1, 0.0)));
        assert_eq!(under(400.0, top + 10.0), None);
        assert_eq!(under(400.0, first + 56.0 + 5.0 * 24.0 + 1.0), None);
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
        let geometry = timeline.geometry.unwrap();
        let row = timeline.row_span(&project, text).unwrap();
        let at = Pos2::new(geometry.origin + 2.0 * geometry.pps, row.center());
        egui::DragAndDrop::set_payload(&ctx, TextPreset::Hook);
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
    fn clicking_ask_agent_keeps_the_selected_clip_and_does_not_edit_it() {
        let mut project = Project::new("Ask", VideoKind::Podcast, Canvas::landscape());
        project.main_mut().items.push(Item::new(
            "intro",
            0.0,
            5.0,
            ItemBody::Clip(Clip::new("source", 0.0)),
        ));
        let mut timeline = Timeline::default();
        let mut selected = HashSet::from(["intro".to_owned()]);
        let ctx = egui::Context::default();
        let mut frame = |events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(960.0, 320.0))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    assert!(
                        timeline
                            .show(
                                ui,
                                &project,
                                &mut selected,
                                &mut 0.0,
                                &HashMap::new(),
                                &Notes::default()
                            )
                            .is_empty()
                    );
                },
            );
            output.textures_delta.clear();
            output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == "Ask agent" => {
                        Some(Rect::from_min_size(text.pos, text.galley.size()).center())
                    }
                    _ => None,
                })
                .unwrap()
        };
        let pos = frame(vec![]);
        let click = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(vec![egui::Event::PointerMoved(pos), click(true)]);
        frame(vec![click(false)]);
        assert!(timeline.ask_selection);
        assert_eq!(selected, HashSet::from(["intro".to_owned()]));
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
            }),
        );
        assert_eq!(
            item_label(&text, &project, TrackKind::Text),
            "recording for VeeCut and a 2* price"
        );
    }

    #[test]
    fn shortcut_names_follow_the_platform() {
        assert_eq!(
            shortcut_name(egui::Modifiers::COMMAND, egui::Key::Minus, false),
            "Ctrl+Minus"
        );
        assert_eq!(
            shortcut_name(egui::Modifiers::COMMAND, egui::Key::Equals, true),
            "Cmd+Equals"
        );
        assert_eq!(
            shortcut_name(egui::Modifiers::SHIFT, egui::Key::Z, false),
            "Shift+Z"
        );
        assert!(!shortcut_name(egui::Modifiers::COMMAND, egui::Key::S, false).contains("Cmd"));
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
        assert_eq!(ops(&["cap-2"], 2.2, Cut::After), [gone.clone()]);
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
