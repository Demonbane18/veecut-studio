//! The cuts between main clips. A cut with a transition carries a mark: click it to change it, drag
//! it to make the transition longer or shorter. Over any other cut a plus appears that adds one.

use std::collections::HashSet;

use eframe::egui::{self, Color32, CursorIcon, Rect, Sense, Stroke, StrokeKind, Vec2, pos2};
use veecut_engine::{
    ops::{self, Op},
    project::*,
};

use super::{
    Geometry, On, Timeline,
    draw::{self, ROW_GAP},
    format_clock,
    hand::{Gesture, Grab, Mouse},
    rows::row_height,
};
use crate::{
    icons::Icon,
    kit::{self, Unit},
    theme::{ACCENT, BG_FLOAT, TEXT},
};

/// The side of a mark, and the least width of the clips beside a cut that has room for one.
const MARK: f32 = 22.0;
const ROOM: f32 = 30.0;

/// A transition whose length is being dragged.
pub(super) struct Stretch {
    item: String,
    press: f32,
    /// 1 when its right side was taken, -1 for the left one.
    side: f64,
    from: f64,
    now: f64,
    longest: f64,
}

/// `kind` as long as it usually is, or as this cut allows.
fn usual(project: &Project, item: &str, kind: TransitionKind) -> Transition {
    let longest = ops::longest(project, item, kind);
    Transition {
        kind,
        duration: kind.usual_length(project.canvas.fps).min(longest),
    }
}

/// The transition a cut has.
fn transition(item: &Item) -> Option<&Transition> {
    let own = item.clip()?.transition.as_ref();
    own.filter(|own| own.duration > 0.0)
}

/// The ops that take the transition off the cut before main clip `item`.
pub(crate) fn remove(project: &Project, item: &str) -> Vec<Op> {
    ops::one_cut(project, item, None).ops
}

impl Timeline {
    /// Puts `kind` on the cut before `item` and selects it. False when the clips are too short.
    pub(super) fn put_on_cut(
        &mut self,
        project: &Project,
        item: &str,
        kind: TransitionKind,
        changes: &mut Vec<Op>,
    ) -> bool {
        let wanted = usual(project, item, kind);
        let change = ops::one_cut(project, item, Some(&wanted));
        let fits = change.cuts > 0;
        if fits {
            changes.extend(change.ops);
            self.cut = Some(item.to_owned());
        }
        fits
    }

    /// Draws the marks and takes what is done with them. True when the pointer is on one.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn marks(
        &mut self,
        ui: &mut egui::Ui,
        painter: &egui::Painter,
        project: &Project,
        g: &Geometry,
        selection: &mut HashSet<String>,
        mouse: Mouse,
        busy: bool,
        changes: &mut Vec<Op>,
    ) -> bool {
        let main = project.main();
        if (self.cut.as_ref()).is_some_and(|id| {
            let at = main.items.iter().position(|item| item.id == *id);
            at.is_none_or(|at| at == 0)
        }) {
            self.cut = None;
        }
        let Some(row) = self.rows.get(0) else {
            return false;
        };
        let top = g.first + row.top;
        let area = Rect::from_x_y_ranges(
            g.tracks.x_range(),
            top + ROW_GAP / 2.0..=top + row_height(TrackKind::Main) - ROW_GAP / 2.0,
        );
        if !area.intersects(g.tracks) {
            return false;
        }
        let mut on_mark = false;
        let mut chosen = None;
        for pair in main.items.windows(2) {
            let (before, item) = (&pair[0], &pair[1]);
            let own = transition(item);
            // Two clips that crossfade change over in the middle of it.
            let x = g.x((before.end().max(item.start) + item.start) / 2.0);
            if !g.tracks.x_range().expand(80.0).contains(x) {
                continue;
            }
            let room = before.duration.min(item.duration) as f32 * g.pps;
            let selected = self.cut.as_deref() == Some(item.id.as_str());
            let mark = Rect::from_center_size(pos2(x, area.center().y), Vec2::splat(MARK));
            let near = mouse.inside && mouse.pos.is_some_and(|pos| mark.contains(pos));
            let id = ui.make_persistent_id(("cut", &item.id));
            let Some(own) = own else {
                let offer = near && !busy && !main.locked && room >= ROOM;
                if !offer && !ui.ctx().is_being_dragged(id) {
                    continue;
                }
                let plus = ui.interact(mark, id, Sense::click_and_drag());
                plus.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::Button, true, "Add transition")
                });
                // A press in the frame it appears is not on it yet, and trims as elsewhere.
                on_mark |= !mouse.pressed || plus.is_pointer_button_down_on();
                chip(painter, mark, Icon::PLUS, false, plus.hovered());
                if plus.drag_started()
                    && let Some(pos) = mouse.pos
                {
                    // The edges of the two clips are under it, and a drag means one of them.
                    let press = ui.input(|i| i.pointer.press_origin()).unwrap_or(pos);
                    let (clip, grab) = if press.x < x {
                        (before, Grab::Right)
                    } else {
                        (item, Grab::Left)
                    };
                    self.gesture = Some(Gesture::new(clip, grab, press, g));
                } else if plus.clicked() {
                    selection.clear();
                    let usual = self.last_transition;
                    let kinds = [usual, TransitionKind::Crossfade, TransitionKind::Dip];
                    let fits = kinds
                        .into_iter()
                        .any(|kind| self.put_on_cut(project, &item.id, kind, changes));
                    if fits {
                        self.cut_open = true;
                    } else {
                        self.trouble = Some("These clips are too short for a transition.".into());
                    }
                }
                plus.on_hover_text("Add transition");
                continue;
            };
            let stretched = self.stretch.as_ref().filter(|s| s.item == item.id);
            let length = match stretched {
                Some(stretch) => stretch.now,
                None => self.length.filter(|_| selected).unwrap_or(own.duration),
            };
            let half = (length as f32 * g.pps / 2.0).max(1.0);
            let band = Rect::from_x_y_ranges(x - half..=x + half, area.y_range());
            painter.rect_filled(
                band,
                3,
                Color32::from_white_alpha(if selected { 90 } else { 55 }),
            );
            if selected {
                let edge = Stroke::new(1.5, ACCENT);
                painter.rect_stroke(band, 3, edge, StrokeKind::Inside);
            }
            if room < ROOM {
                painter.circle_filled(pos2(x, area.bottom() - 7.0), 3.0, Color32::WHITE);
                continue;
            }
            if main.locked {
                chip(painter, mark, Icon::INTERSECT, false, false);
                continue;
            }
            let response = ui
                .interact(mark, id, Sense::click_and_drag())
                .on_hover_cursor(CursorIcon::PointingHand);
            let name = format!("{} at {}", own.kind.label(), format_clock(item.start));
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::Role::Button, true, selected, &name)
            });
            on_mark |= near;
            chip(painter, mark, Icon::INTERSECT, selected, response.hovered());
            let mut pulls = vec![(response.clone(), 0.0)];
            if selected && half >= MARK * 0.8 {
                for (side, x) in [(-1.0, band.left()), (1.0, band.right())] {
                    let handle = Rect::from_center_size(
                        pos2(x, area.center().y),
                        Vec2::new(10.0, area.height()),
                    );
                    let pull = ui
                        .interact(handle, id.with(side as i32), Sense::drag())
                        .on_hover_cursor(CursorIcon::ResizeHorizontal);
                    on_mark |= mouse.inside && mouse.pos.is_some_and(|pos| handle.contains(pos));
                    let middle = area.center().y;
                    let line = Stroke::new(3.0, Color32::WHITE);
                    painter.vline(x, middle - 8.0..=middle + 8.0, line);
                    pulls.push((pull, side));
                }
            }
            for (pull, side) in pulls {
                if pull.drag_started()
                    && let Some(press) = ui.input(|i| i.pointer.press_origin())
                {
                    self.cut = Some(item.id.clone());
                    selection.clear();
                    let side = if side != 0.0 {
                        side
                    } else if press.x < x - 3.0 {
                        -1.0
                    } else {
                        1.0
                    };
                    self.stretch = Some(Stretch {
                        item: item.id.clone(),
                        press: press.x,
                        side,
                        from: own.duration,
                        now: own.duration,
                        longest: ops::longest(project, &item.id, own.kind),
                    });
                }
                if (pull.dragged() || pull.drag_stopped())
                    && let (Some(stretch), Some(pos)) = (&mut self.stretch, mouse.pos)
                {
                    let fps = project.canvas.fps.max(1.0);
                    let by = f64::from((pos.x - stretch.press) / g.pps) * stretch.side * 2.0;
                    let now = ((stretch.from + by) * fps).round() / fps;
                    stretch.now = now.clamp(1.0 / fps, stretch.longest.max(1.0 / fps));
                    ui.set_cursor_icon(CursorIcon::ResizeHorizontal);
                    let text = format!("{} {:.2} s", own.kind.label(), stretch.now);
                    draw::label(painter, g.tracks, band, text);
                }
                if pull.drag_stopped()
                    && let Some(stretch) = self.stretch.take()
                    && (stretch.now - stretch.from).abs() > 1e-6
                {
                    let wanted = Transition {
                        kind: own.kind,
                        duration: stretch.now,
                    };
                    changes.extend(ops::one_cut(project, &item.id, Some(&wanted)).ops);
                }
            }
            if response.clicked() {
                self.cut_open = !(self.cut_open && selected);
                self.cut = Some(item.id.clone());
                self.length = None;
                selection.clear();
            }
            if response.secondary_clicked() {
                self.cut = Some(item.id.clone());
                self.cut_open = false;
                selection.clear();
                self.menu_on = On::Cut(item.id.clone());
            }
            self.menus.push(response.clone());
            if self.cut.as_deref() == Some(item.id.as_str()) {
                chosen = Some((response, item, own));
            }
        }
        if self.cut.is_none() {
            (self.cut_open, self.length) = (false, None);
        }
        if let Some((mark, item, own)) = chosen {
            let mut open = self.cut_open;
            kit::popover(&mark, &mut open, 250.0, |ui| {
                self.settings(ui, project, item, own, changes);
            });
            self.cut_open &= open;
        }
        on_mark
    }

    /// What can be set about a transition, under its mark.
    fn settings(
        &mut self,
        ui: &mut egui::Ui,
        project: &Project,
        item: &Item,
        own: &Transition,
        changes: &mut Vec<Op>,
    ) {
        let all: Vec<_> = (TransitionKind::ALL.iter())
            .map(|kind| (*kind, kind.label()))
            .collect();
        let mut kind = own.kind;
        if kit::choice_row(ui, "Kind", &mut kind, &all).changed() {
            self.last_transition = kind;
            self.length = None;
            if !self.put_on_cut(project, &item.id, kind, changes) {
                self.trouble = Some(format!("{} does not fit on this cut.", kind.label()));
            }
            return;
        }
        let frame = project.canvas.frame();
        let longest = ops::longest(project, &item.id, own.kind).max(frame);
        let mut length = self.length.unwrap_or(own.duration);
        let row = kit::slider_row(
            ui,
            "Length",
            &mut length,
            frame..=longest,
            Unit::new(1.0, 2, " s"),
            own.kind.usual_length(project.canvas.fps).min(longest),
        );
        if row.changed() {
            self.length = Some(length);
        }
        // Dragging or typing it is one edit, made at the end.
        if !row.dragged()
            && !row.has_focus()
            && let Some(duration) = self.length.take()
            && (duration - own.duration).abs() > 1e-6
        {
            let wanted = Transition {
                kind: own.kind,
                duration,
            };
            changes.extend(ops::one_cut(project, &item.id, Some(&wanted)).ops);
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.button("On every cut").clicked() {
                self.on_every_cut(project, own, changes);
            }
            if ui.button((Icon::TRASH, "Remove")).clicked() {
                changes.extend(remove(project, &item.id));
                self.cut = None;
            }
        });
    }

    /// The same transition on all cuts, and how many of them had no room.
    pub(crate) fn on_every_cut(
        &mut self,
        project: &Project,
        wanted: &Transition,
        changes: &mut Vec<Op>,
    ) {
        let every = ops::every_cut(project, Some(wanted));
        let all = every.cuts + every.skipped;
        self.said = Some(if every.skipped == 0 {
            format!("{} on all {all} cuts.", wanted.kind.label())
        } else {
            let skipped = every.skipped;
            format!(
                "{} on {} of {all} cuts. {skipped} had no room.",
                wanted.kind.label(),
                every.cuts
            )
        });
        changes.extend(every.ops);
    }
}

fn chip(painter: &egui::Painter, rect: Rect, icon: Icon, selected: bool, hovered: bool) {
    let fill = if hovered { ACCENT } else { BG_FLOAT };
    painter.rect_filled(rect, 6, fill);
    let edge = if selected {
        Stroke::new(2.0, ACCENT)
    } else {
        Stroke::new(1.0, Color32::from_white_alpha(120))
    };
    painter.rect_stroke(rect, 6, edge, StrokeKind::Inside);
    let ink = if hovered { BG_FLOAT } else { TEXT };
    icon.size(14.0).paint(painter, rect.center(), ink);
}
