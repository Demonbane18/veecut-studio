//! What the pointer does on the preview picture. A click pauses or selects. A drag moves what is
//! selected or under the pointer, its corners scale it, the handle below it turns it, and the
//! sides of a frame make it wider or taller. A double-click opens the words in the row under the
//! picture, and the picture follows the keys. Circling a
//! spot for the agent is `note_flow.rs`, while Point is on; the crop and the eyedropper look at
//! the footage itself, in `source_view.rs`.
use egui::{CursorIcon, Pos2, Stroke, Vec2, vec2};
use veecut_engine::{graphics, render::ItemBoxes};

use super::*;
use crate::{
    icons::Icon,
    inspector::{Change, Place, Scene},
    kit,
};

#[path = "source_view.rs"]
mod source_view;
pub(super) use source_view::SourceView;

/// A press that moves less than this many points is a click.
const CLICK: f32 = 4.0;
/// Within this many points of a line, a dragged middle or edge goes on it.
const SNAP: f32 = 6.0;
/// A handle, and how near the pointer has to come to take it.
const KNOB: f32 = 5.0;
const REACH: f32 = 13.0;
/// How far below the box the handle that turns it hangs.
const TURN: f32 = 24.0;
/// The field that words are typed in, under the picture: its width and the height of one line.
const FIELD: Vec2 = egui::vec2(440.0, 32.0);
/// How far the `VEECUT_STUDIO_PICTURE=drag` capture drags: off the centre line, but still held.
const DEMO: Vec2 = egui::vec2(5.0, -90.0);

#[derive(Default)]
pub(super) struct Picture {
    /// What is where on the picture on screen. It arrives with the picture and goes with it, so a
    /// click never lands on an older frame's boxes. A playing picture has none.
    pub(super) boxes: Option<ItemBoxes>,
    /// Point is on: the next drag circles a spot for the agent.
    pub(super) point: bool,
    press: Option<Press>,
    /// A capture holds the selected item mid-drag.
    pub(super) demo: bool,
    /// What a field of the inspector would change once it is let go.
    fields: Vec<Op>,
    /// The words of an item being typed over it.
    typing: Option<Typing>,
    /// The footage itself, to crop it or to pick a colour from it.
    pub(super) source: Option<SourceView>,
    /// The last nudge, so that a row of them is one step to undo.
    nudged: Option<Nudged>,
    /// The texts that VeeCut found a place for, as they were before it did.
    placed: HashMap<String, Text>,
}

/// The pointer went down on the picture and is still down.
struct Press {
    at: Pos2,
    /// What was there, unless the picture had no boxes yet.
    item: Option<String>,
    grip: Grip,
    moved: bool,
    /// Where that stood when the drag began.
    from: Option<Place>,
    held: Option<Held>,
}

/// The part of a box the pointer took.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Grip {
    Body,
    Corner,
    Turn,
    /// The side the direction points at, in the box's own directions.
    Side(Vec2),
}

/// Something on its way to another place, size or angle.
struct Held {
    /// What letting go now would do.
    change: Option<Op>,
    /// Its box as it will be.
    place: Place,
    /// Where it snapped to: the vertical and the horizontal line, in fractions of the picture.
    lines: [Option<f32>; 2],
    /// What the numbers say meanwhile.
    note: String,
}

struct Typing {
    item: String,
    /// The words as they were, and as they are now.
    before: String,
    words: String,
    /// The field has not had the keyboard yet.
    fresh: bool,
    field: egui::Rect,
}

struct Nudged {
    item: String,
    at: Instant,
    revision: u64,
}

/// What the picture is of, and what may be done to it.
pub(super) struct Desk<'a> {
    pub scene: Scene<'a>,
    pub selection: &'a HashSet<String>,
    /// The picture on screen is the edit at the playhead.
    pub current: bool,
    /// Nothing keeps the edit from being changed.
    pub free: bool,
    pub playing: bool,
}

/// What the pointer asked for in a frame.
#[derive(Default)]
pub(super) struct Asked {
    pub select: Option<String>,
    pub deselect: bool,
    pub pause: bool,
    /// The picture has to be drawn again to show what is being dragged or typed.
    pub redraw: bool,
    pub changes: Vec<Op>,
}

impl Desk<'_> {
    /// The one selected item, when it is on screen now. A sound never is.
    fn chosen(&self) -> Option<(TrackKind, &Item)> {
        let mut ids = self.selection.iter();
        let (id, None) = (ids.next()?, ids.next()) else {
            return None;
        };
        let (kind, item) = self.scene.find(id).filter(|(kind, _)| kind.is_visual())?;
        let now = self.scene.playhead;
        (now >= item.start - 1e-6 && now <= item.end() + 1e-6).then_some((kind, item))
    }

    fn may_change(&self, id: &str) -> bool {
        let locked = |(t, _): (usize, usize)| self.scene.project.tracks[t].locked;
        self.free && self.scene.project.find(id).is_some_and(|at| !locked(at))
    }

    /// A box with sides of its own; words and the main picture only scale as a whole.
    fn framed(&self, kind: TrackKind, item: &Item) -> bool {
        match &item.body {
            ItemBody::Clip(_) => kind == TrackKind::Overlay && !self.scene.keyed(item),
            ItemBody::Shape(_) => !self.scene.keyed(item),
            ItemBody::Adjust(_) => true,
            ItemBody::Text(_) | ItemBody::Caption(_) => false,
        }
    }
}

/// `area`, in canvas fractions, on the picture as drawn.
pub(super) fn on_screen(picture: egui::Rect, area: Rect) -> egui::Rect {
    egui::Rect::from_min_size(
        picture.min + picture.size() * egui::vec2(area.x, area.y),
        picture.size() * egui::vec2(area.w, area.h),
    )
}

/// The smallest item at `at`, and of equals the one drawn last. The main footage is behind
/// everything, so it is no answer, and neither is an adjustment of the whole picture.
fn item_at<'a>(
    project: &Project,
    boxes: &'a ItemBoxes,
    picture: egui::Rect,
    at: Pos2,
) -> Option<&'a str> {
    let answers = |id: &str| {
        project.find(id).is_some_and(|(ti, ii)| {
            let track = &project.tracks[ti];
            track.kind != TrackKind::Main
                && !matches!(&track.items[ii].body, ItemBody::Adjust(all) if all.frame.is_none())
        })
    };
    boxes
        .iter()
        .rev()
        .filter(|(id, area)| on_screen(picture, *area).contains(at) && answers(id))
        .min_by(|(_, a), (_, b)| (a.w * a.h).total_cmp(&(b.w * b.h)))
        .map(|(id, _)| id.as_str())
}

/// The longer way of `by` only, which is what Shift asks for.
fn one_axis(by: Vec2) -> Vec2 {
    if by.x.abs() >= by.y.abs() {
        egui::vec2(by.x, 0.0)
    } else {
        egui::vec2(0.0, by.y)
    }
}

/// An accent line that stays readable on any footage.
fn readable(width: f32) -> [Stroke; 2] {
    [
        Stroke::new(width + 2.0, theme::IMAGE_BADGE),
        Stroke::new(width, theme::ACCENT),
    ]
}

/// How far a box of `size` about `middle` goes along one axis when the pointer moves it `by`, all
/// in fractions of a picture `long` points long, and the line it then lies on. Its middle stays on
/// the picture. An axis the pointer did not move keeps its place.
fn slid(middle: f32, by: f32, size: Option<f32>, long: f32) -> (f32, Option<f32>) {
    if by == 0.0 {
        return (0.0, None);
    }
    let to = (middle + by).clamp(0.0, 1.0);
    let half = size.map(|size| size / 2.0);
    let edges = half.map(|half| [(to - half, 0.0), (to + half, 1.0)]);
    let nearest = std::iter::once((to, 0.5))
        .chain(edges.into_iter().flatten())
        .map(|(edge, line)| (line - edge, line))
        // The middle comes first and wins a tie.
        .min_by(|a, b| a.0.abs().total_cmp(&b.0.abs()));
    match nearest {
        Some((gap, line)) if gap.abs() * long <= SNAP => (to + gap - middle, Some(line)),
        _ => (to - middle, None),
    }
}

/// The angle nearest to `degrees` on a full circle, from -180 to 180, on an eighth turn when it is
/// near one. `steps` keeps it on every 15 degrees.
fn turned(degrees: f32, steps: bool) -> f32 {
    let around = (degrees + 180.0).rem_euclid(360.0) - 180.0;
    let onto = |step: f32| (around / step).round() * step;
    if steps {
        onto(15.0)
    } else if (around - onto(45.0)).abs() <= 3.0 {
        onto(45.0)
    } else {
        (around * 10.0).round() / 10.0
    }
}

/// The handles of a box and where they are drawn: on it, but never out of `area`.
fn handles(
    place: &Place,
    picture: egui::Rect,
    area: egui::Rect,
    framed: bool,
) -> Vec<(Grip, Pos2)> {
    let near = area.shrink(KNOB + 2.0);
    let mut all: Vec<_> = place
        .corners(picture)
        .map(|at| (Grip::Corner, near.clamp(at)))
        .into();
    let (center, half) = place.on(picture);
    if framed {
        for side in [
            vec2(-1.0, 0.0),
            vec2(1.0, 0.0),
            vec2(0.0, -1.0),
            vec2(0.0, 1.0),
        ] {
            // A short side has no room for a third handle between its corners.
            let along = if side.x == 0.0 { half.x } else { half.y };
            if along >= 22.0 {
                let at = center + place.turned(side * half);
                all.push((Grip::Side(side), near.clamp(at)));
            }
        }
    }
    all
}

fn turn_handle(place: &Place, picture: egui::Rect, area: egui::Rect) -> Pos2 {
    let (center, half) = place.on(picture);
    let room = area.shrink(KNOB + 6.0);
    // Under the box, or over it where there is no room. A box that reaches both edges has it
    // inside, near its lower side.
    let outside = [half.y + TURN, -half.y - TURN];
    let at = |down: f32| center + place.turned(vec2(0.0, down));
    let free = outside.map(at).into_iter().find(|at| room.contains(*at));
    free.unwrap_or_else(|| room.clamp(at(half.y - TURN)))
}

impl Picture {
    /// What letting go would do to the edit, to draw the picture with meanwhile.
    pub(super) fn draft(&self, project: &Project) -> Vec<Op> {
        if let Some(typing) = &self.typing {
            return self.keep_clear(project, typing.change(project).into_iter().collect());
        }
        let held = self.press.as_ref().and_then(|press| press.held.as_ref());
        match held {
            Some(held) => held.change.iter().cloned().collect(),
            None => self.keep_clear(project, self.fields.clone()),
        }
    }

    /// Remembers that `id` came as `text` and that VeeCut found its place.
    pub(super) fn found_place(&mut self, id: &str, text: &Text) {
        self.placed.insert(id.to_owned(), text.clone());
    }

    /// New words take more room or less. A text that VeeCut found a place for gets one again, so
    /// that it keeps off the face and the captions, until somebody moves it or gives it a size.
    pub(super) fn keep_clear(&self, project: &Project, mut changes: Vec<Op>) -> Vec<Op> {
        for change in &mut changes {
            let Op::Patch { item: id, patch } = change else {
                continue;
            };
            let (Some(came), Some(words)) = (self.placed.get(id), patch.get("text")) else {
                continue;
            };
            let (Some(words), Some((track, index))) = (words.as_str(), project.find(id)) else {
                continue;
            };
            let mut rest = project.clone();
            let item = rest.tracks[track].items.remove(index);
            let ItemBody::Text(now) = &item.body else {
                continue;
            };
            let place = |words: &str| {
                let mut text = now.clone();
                text.text = words.to_owned();
                (text.position, text.style.size) = (came.position, came.style.size);
                graphics::clear_text(&rest, &mut text, (item.start, item.end()), true);
                (text.position, text.style.size)
            };
            if place(&now.text) != (now.position, now.style.size) || item.motion.is_some() {
                continue;
            }
            let (position, size) = place(words);
            patch["position"] = json!(position);
            patch["style"]["size"] = json!(size);
        }
        changes
    }

    /// Where the words are being typed.
    pub(super) fn typed_in(&self) -> Option<egui::Rect> {
        self.typing.as_ref().map(|typing| typing.field)
    }

    pub(super) fn dragging(&self) -> bool {
        self.press
            .as_ref()
            .is_some_and(|press| press.held.is_some())
            || !self.fields.is_empty()
    }

    /// Takes what a field of the inspector holds back. True when the picture has to follow.
    pub(super) fn follow_fields(&mut self, held: Vec<Op>) -> bool {
        let changed = self.fields != held;
        self.fields = held;
        changed
    }

    /// Forgets a press, so letting go does nothing.
    pub(super) fn forget_press(&mut self) {
        self.press = None;
    }

    fn area(&self, id: &str) -> Option<Rect> {
        let boxes = self.boxes.as_ref()?;
        boxes
            .iter()
            .rfind(|(item, _)| item == id)
            .map(|(_, area)| *area)
    }

    /// The item at `at`, the main footage aside.
    fn under(&self, desk: &Desk, picture: egui::Rect, at: Pos2) -> Option<String> {
        let boxes = self.boxes.as_ref()?;
        item_at(desk.scene.project, boxes, picture, at).map(str::to_owned)
    }

    /// The main clip under the playhead, once the picture on screen has its boxes.
    fn main_clip(&self, desk: &Desk) -> Option<String> {
        self.boxes.as_ref()?;
        let main = desk.scene.project.main_at(desk.scene.playhead);
        main.map(|(_, item)| item.id.clone())
    }

    /// The box of the selected item: where it stands, or for a caption where it was drawn.
    fn place(&self, desk: &Desk, kind: TrackKind, item: &Item) -> Option<Place> {
        if let ItemBody::Caption(_) = item.body {
            let area = self.area(&item.id)?;
            return Some(Place {
                center: Point::new(area.x + area.w / 2.0, area.y + area.h / 2.0),
                width: area.w,
                height: area.h,
                rotate: 0.0,
            });
        }
        desk.scene.place(kind, item)
    }

    /// The pointer on the paused or playing picture. `response` is of everything around the
    /// picture too, where the handles of a large item go, and `bar` the room under it, where words
    /// are typed.
    pub(super) fn work(
        &mut self,
        ui: &mut egui::Ui,
        response: &egui::Response,
        picture: egui::Rect,
        bar: egui::Rect,
        desk: &Desk,
    ) -> Asked {
        let mut asked = Asked::default();
        let (mut pointer, pressed, down, released, shift) = ui.input(|input| {
            let pointer = &input.pointer;
            (
                pointer.interact_pos(),
                pointer.primary_pressed(),
                pointer.primary_down(),
                pointer.primary_released(),
                input.modifiers.shift,
            )
        });
        if self.typing.is_some() {
            let inside = |field: egui::Rect| pointer.is_some_and(|at| field.contains(at));
            if desk.playing || pressed && !inside(self.typing.as_ref().unwrap().field) {
                asked.changes.extend(self.finish_typing(desk.scene.project));
            } else {
                self.type_words(ui, picture, bar, desk, &mut asked);
                return asked;
            }
        }

        let area = response.rect;
        let chosen = desk.chosen().filter(|_| !desk.playing);
        let place = chosen.and_then(|(kind, item)| self.place(desk, kind, item));
        let mut knobs = vec![];
        if let (Some((kind, item)), Some(place)) = (chosen, &place)
            && desk.may_change(&item.id)
        {
            knobs = handles(place, picture, area, desk.framed(kind, item));
            if !matches!(item.body, ItemBody::Caption(_) | ItemBody::Adjust(_)) {
                knobs.push((Grip::Turn, turn_handle(place, picture, area)));
            }
        }
        let touch = |at: Pos2| {
            let near = knobs.iter().map(|(grip, knob)| (*grip, knob.distance(at)));
            near.filter(|(_, far)| *far <= REACH)
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(grip, _)| grip)
        };
        let over = pointer.filter(|_| response.contains_pointer());
        let touched = over.filter(|_| response.hovered()).and_then(touch);
        let hovered = over
            .filter(|at| !desk.playing && response.hovered() && picture.contains(*at))
            .and_then(|at| self.under(desk, picture, at));
        if pressed && let Some(at) = over {
            let grip = touch(at);
            if grip.is_some() || picture.contains(at) {
                let item = match grip {
                    Some(_) => chosen.map(|(_, item)| item.id.clone()),
                    None => hovered.clone().or_else(|| self.main_clip(desk)),
                };
                self.press = Some(Press {
                    at,
                    item,
                    grip: grip.unwrap_or(Grip::Body),
                    moved: false,
                    from: None,
                    held: None,
                });
            } else {
                asked.deselect = !desk.playing;
            }
        }
        if self.demo {
            pointer = self.hold_demo(picture, desk);
        }
        if let Some(mut press) = self.press.take()
            && let Some(at) = pointer
        {
            press.moved |= (at - press.at).length() >= CLICK;
            // The drag begins once the picture has caught up with the edit, and then goes on
            // while the picture follows it.
            if press.from.is_none() && desk.current {
                let held = press.item.as_ref().and_then(|id| desk.scene.find(id));
                press.from = held.and_then(|(kind, item)| self.place(desk, kind, item));
            }
            if press.moved && !desk.playing {
                let before = press.held.take();
                press.held = self.hold(desk, picture, &press, at, shift);
                if let Some(held) = &press.held {
                    asked.redraw = before.is_none_or(|before| before.change != held.change);
                    asked.select.clone_from(&press.item);
                }
            }
            if released {
                // egui calls the second click a third after a quick one somewhere else.
                let twice = response.double_clicked() || response.triple_clicked();
                self.let_go(desk, press, twice, &mut asked);
            } else if down || self.demo {
                self.press = Some(press);
            }
        }
        if desk.playing {
            return asked;
        }

        let painter = ui.painter().with_clip_rect(area);
        let outline = |place: &Place, width: f32| outline(&painter, place, picture, width);
        if let Some(press) = &self.press
            && let Some(held) = &press.held
        {
            outline(&held.place, 1.5);
            for stroke in readable(1.0) {
                if let Some(x) = held.lines[0] {
                    let x = egui::lerp(picture.x_range(), x);
                    painter.vline(x, picture.y_range(), stroke);
                }
                if let Some(y) = held.lines[1] {
                    let y = egui::lerp(picture.y_range(), y);
                    painter.hline(picture.x_range(), y, stroke);
                }
            }
            if let (Some(at), false) = (pointer, held.note.is_empty()) {
                readout(&painter, at, area, &held.note);
            }
            ui.ctx().set_cursor_icon(cursor(press.grip, &held.place));
            return asked;
        }
        for id in desk.selection {
            if chosen.is_some_and(|(_, item)| item.id == *id) {
                continue;
            }
            if let Some(area) = self.area(id) {
                outline(&flat(area), 1.5);
            }
        }
        if let Some(place) = &place {
            outline(place, 1.5);
            for (grip, at) in &knobs {
                knob(&painter, *grip, *at, touched == Some(*grip), place);
            }
        }
        if let (Some(grip), Some(place)) = (touched, &place) {
            ui.ctx().set_cursor_icon(cursor(grip, place));
            return asked;
        }
        let Some(id) = hovered.or_else(|| {
            // The main picture moves once it is the selected thing.
            let main = over.filter(|at| picture.contains(*at) && response.hovered());
            main.and_then(|_| self.main_clip(desk))
                .filter(|id| desk.selection.contains(id))
        }) else {
            return asked;
        };
        if !desk.selection.contains(&id)
            && let Some(area) = self.area(&id)
        {
            outline(&flat(area), 1.0);
        }
        ui.ctx().set_cursor_icon(if desk.may_change(&id) {
            CursorIcon::Move
        } else {
            CursorIcon::PointingHand
        });
        asked
    }

    /// What the pointer at `at` makes of what it took. None before the drag begins, and for what
    /// stays where it is.
    fn hold(
        &self,
        desk: &Desk,
        picture: egui::Rect,
        press: &Press,
        at: Pos2,
        shift: bool,
    ) -> Option<Held> {
        let id = press.item.as_ref().filter(|id| desk.may_change(id))?;
        let was = press.from?;
        let (kind, item) = desk.scene.find(id)?;
        // Footage behind everything moves only when it was chosen first, or a press meant for
        // nothing would drag it away.
        if kind == TrackKind::Main && !desk.selection.contains(id) {
            return None;
        }
        let size = picture.size();
        let (center, half) = was.on(picture);
        let by = at - press.at;
        let mut lines = [None; 2];
        // How much larger, from how far the corner is from the middle now and was before.
        let grown = || {
            let from = press.at - center;
            let by = (at - center).dot(from) / from.length_sq().max(1.0);
            by.max(0.02)
        };
        if let ItemBody::Caption(_) = item.body {
            // Captions move together: one style places and sizes them all.
            let style = &desk.scene.project.captions;
            let mut next = style.clone();
            let (now, to) = if press.grip == Grip::Body {
                // From where they are drawn, which may not be where the style asks for.
                let now = inspector::caption_height(&desk.scene);
                let (dy, line) = slid(now, by.y / size.y, None, size.y);
                lines[1] = line;
                (next.position, next.fixed) = (now + dy, true);
                (now, now + dy)
            } else {
                next.size = (style.size * grown()).clamp(0.015, 0.2);
                (style.size, next.size)
            };
            let mut place = was;
            if press.grip == Grip::Body {
                place.center.y += to - now;
            } else {
                place.width *= to / now;
                place.height *= to / now;
            }
            let change = (to != now).then(|| Op::Set {
                path: "/captions".into(),
                value: json!(next),
            });
            return Some(Held {
                change,
                place,
                lines,
                note: String::new(),
            });
        }

        let mut note = String::new();
        let change = match press.grip {
            Grip::Body => {
                let by = if shift { one_axis(by) } else { by };
                let straight = was.rotate == 0.0;
                let (dx, x) = slid(
                    was.center.x,
                    by.x / size.x,
                    straight.then_some(was.width),
                    size.x,
                );
                let (dy, y) = slid(
                    was.center.y,
                    by.y / size.y,
                    straight.then_some(was.height),
                    size.y,
                );
                lines = [x, y];
                Change::Move(dx, dy)
            }
            Grip::Corner => {
                let mut by = grown();
                // Filling the picture from side to side, or as the main clip was, holds.
                for full in [1.0 / was.width, 1.0 / was.height] {
                    let gap = (by - full).abs() * half.max_elem();
                    if gap <= SNAP && !matches!(item.body, ItemBody::Text(_)) {
                        by = full;
                    }
                }
                Change::Scale(by)
            }
            Grip::Turn => {
                let angle = |to: Pos2| (to - center).angle().to_degrees();
                let to = turned(was.rotate + angle(at) - angle(press.at), shift);
                note = format!("{to:.0}°");
                Change::Turn(to)
            }
            Grip::Side(side) => {
                let out = was.turned(side);
                let long = (half * side).abs().max_elem() * 2.0;
                let grown = (long + by.dot(out)).max(8.0);
                let mut to = was;
                if side.x == 0.0 {
                    to.height *= grown / long;
                } else {
                    to.width *= grown / long;
                }
                let moved = out * (grown - long) / 2.0 / size;
                to.center = Point::new(to.center.x + moved.x, to.center.y + moved.y);
                Change::Frame(to)
            }
        };
        let next = desk.scene.changed(kind, item, change);
        if press.grip == Grip::Corner {
            let scale = desk.scene.scale(kind, &next);
            note = if let ItemBody::Text(_) = item.body {
                format!("{:.0} px", scale * desk.scene.project.canvas.height as f32)
            } else {
                format!("{:.0}%", scale * 100.0)
            };
        }
        Some(Held {
            change: inspector::patch_op(item, &next),
            place: desk.scene.place(kind, &next).unwrap_or(was),
            lines,
            note,
        })
    }

    fn let_go(&mut self, desk: &Desk, press: Press, twice: bool, asked: &mut Asked) {
        if let Some(held) = press.held {
            asked.changes.extend(held.change);
        } else if press.moved {
            // Neither a click nor something that can be moved.
        } else if desk.playing {
            asked.pause = true;
        } else if let Some(id) = press.item {
            if twice && desk.may_change(&id) {
                self.type_in(desk.scene.project, &id);
            }
            asked.select = Some(id);
        }
    }

    /// Presses on the selected item once it is drawn, and says where the pointer holds it.
    fn hold_demo(&mut self, picture: egui::Rect, desk: &Desk) -> Option<Pos2> {
        if self.press.is_none() {
            let (kind, item) = desk.chosen()?;
            let place = self.place(desk, kind, item).filter(|_| desk.current)?;
            self.press = Some(Press {
                at: place.on(picture).0,
                item: Some(item.id.clone()),
                grip: Grip::Body,
                moved: false,
                from: Some(place),
                held: None,
            });
        }
        self.press.as_ref().map(|press| press.at + DEMO)
    }

    /// Puts the cursor in the words of a title or a caption, under the picture.
    pub(super) fn type_in(&mut self, project: &Project, id: &str) {
        let words = project.item(id).and_then(inspector::words);
        self.typing = words.map(|words| Typing {
            item: id.to_owned(),
            before: words.clone(),
            words,
            fresh: true,
            field: egui::Rect::NOTHING,
        });
    }

    /// The words stay on the picture in their own look and follow the keys. The field is in the row
    /// under it, so that nothing lies on the person.
    fn type_words(
        &mut self,
        ui: &mut egui::Ui,
        picture: egui::Rect,
        bar: egui::Rect,
        desk: &Desk,
        asked: &mut Asked,
    ) {
        let place = self.typing.as_ref().and_then(|typing| {
            let (kind, item) = desk.scene.find(&typing.item)?;
            self.place(desk, kind, item)
        });
        let Some(typing) = &mut self.typing else {
            return;
        };
        if desk.scene.project.item(&typing.item).is_none() {
            self.typing = None;
            return;
        }
        if let Some(place) = place.filter(|_| typing.words == typing.before) {
            outline(ui.painter(), &place, picture, 1.5);
        }
        let id = egui::Id::unique("words on the picture");
        let before = typing.words.clone();
        let mut done = false;
        let width = FIELD.x.min(bar.width());
        let row = egui::Rect::from_center_size(
            egui::pos2(bar.center().x, bar.top() + super::preview::CONTROLS / 2.0),
            vec2(width, FIELD.y),
        );
        let layout = egui::Layout::right_to_left(egui::Align::Min);
        let place = egui::UiBuilder::new().max_rect(row).layout(layout);
        let ui = &mut ui.new_child(place);
        ui.spacing_mut().interact_size.y = FIELD.y;
        done |= ui.add(kit::filled("Done")).clicked();
        // A second line needs more height, and there is no more than the room under the picture.
        let most = bar.bottom() - row.top();
        let shown = ui.scope(|ui| {
            ui.set_max_height(most);
            egui::ScrollArea::vertical()
                .max_height(most)
                .show(ui, |ui| {
                    let edit = egui::TextEdit::multiline(&mut typing.words)
                        .id(id)
                        .margin(egui::Margin::symmetric(10, 7))
                        .desired_width(ui.available_width())
                        .desired_rows(1);
                    ui.add(edit).accessible_name("Words")
                })
                .inner
        });
        let words = shown.inner;
        if std::mem::take(&mut typing.fresh) {
            words.request_focus();
            let end = egui::text::CCursor::new(typing.words.chars().count());
            let mut state = egui::text_edit::TextEditState::load(ui.ctx(), id).unwrap_or_default();
            let all = egui::text::CCursorRange::two(egui::text::CCursor::new(0), end);
            state.cursor.set_char_range(Some(all));
            state.store(ui.ctx(), id);
        }
        typing.field = row.union(words.rect);
        asked.redraw |= typing.words != before;
        done |= ui.input(|input| input.modifiers.command && input.key_pressed(egui::Key::Enter));
        if done || words.lost_focus() {
            asked.changes.extend(self.finish_typing(desk.scene.project));
        }
    }

    /// Ends the typing and says what it changes.
    pub(super) fn finish_typing(&mut self, project: &Project) -> Option<Op> {
        self.typing.take()?.change(project)
    }

    /// Looks at the footage of a clip, to crop it or to pick a colour.
    pub(super) fn look_at(&mut self, view: SourceView) {
        self.press = None;
        self.point = false;
        self.source = Some(view);
    }
}

impl Typing {
    /// The words as an edit. Nothing typed leaves the old ones.
    fn change(&self, project: &Project) -> Option<Op> {
        let item = project.item(&self.item)?;
        let next = inspector::with_words(item, &self.words)?;
        inspector::patch_op(item, &next)
    }
}

/// A box as the renderer reports it, which is never turned.
fn flat(area: Rect) -> Place {
    Place {
        center: Point::new(area.x + area.w / 2.0, area.y + area.h / 2.0),
        width: area.w,
        height: area.h,
        rotate: 0.0,
    }
}

/// The edge of what is chosen, on any footage.
fn outline(painter: &egui::Painter, place: &Place, picture: egui::Rect, width: f32) {
    for stroke in readable(width) {
        let corners = place.corners(picture).to_vec();
        painter.add(egui::Shape::closed_line(corners, stroke));
    }
}

fn cursor(grip: Grip, place: &Place) -> CursorIcon {
    match grip {
        Grip::Body => CursorIcon::Move,
        Grip::Corner => CursorIcon::ResizeNwSe,
        Grip::Turn => CursorIcon::Grab,
        Grip::Side(side) => {
            let out = place.turned(side);
            if out.x.abs() >= out.y.abs() {
                CursorIcon::ResizeHorizontal
            } else {
                CursorIcon::ResizeVertical
            }
        }
    }
}

fn knob(painter: &egui::Painter, grip: Grip, at: Pos2, touched: bool, place: &Place) {
    let grown = if touched { 1.5 } else { 0.0 };
    let edge = Stroke::new(1.5, theme::FILL);
    match grip {
        Grip::Turn => {
            let radius = 11.0 + grown;
            painter.circle(at, radius, egui::Color32::WHITE, edge);
            let icon = Icon::ARROW_CLOCKWISE.size(14.0);
            icon.paint(painter, at, theme::FILL);
        }
        Grip::Side(side) => {
            // A short bar along the side.
            let along = place.turned(egui::vec2(side.y, side.x)) * (7.0 + grown);
            for (width, color) in [(8.0, theme::FILL), (5.0, egui::Color32::WHITE)] {
                painter.line_segment([at - along, at + along], Stroke::new(width, color));
            }
        }
        Grip::Corner | Grip::Body => {
            painter.circle(at, KNOB + grown, egui::Color32::WHITE, edge);
        }
    }
}

/// What a drag measures, beside the pointer.
fn readout(painter: &egui::Painter, at: Pos2, area: egui::Rect, words: &str) {
    let font = theme::medium(12.0);
    let galley = painter.layout_no_wrap(words.into(), font, egui::Color32::WHITE);
    let size = galley.size() + vec2(12.0, 6.0);
    let corner = at + vec2(14.0, -size.y - 10.0);
    let max = area.max - size;
    let min = egui::pos2(
        corner.x.min(max.x).max(area.left()),
        corner.y.min(max.y).max(area.top()),
    );
    painter.rect_filled(egui::Rect::from_min_size(min, size), 5, theme::IMAGE_BADGE);
    painter.galley(min + vec2(6.0, 3.0), galley, egui::Color32::WHITE);
}

impl Studio {
    /// The paused or playing picture takes the pointer. Never opens the prompt box or takes the
    /// typing focus.
    pub(super) fn pick(
        &mut self,
        ui: &mut egui::Ui,
        response: &egui::Response,
        picture: egui::Rect,
        bar: egui::Rect,
    ) {
        let current = self.preview_current();
        let Some(doc) = &self.document else { return };
        let desk = Desk {
            scene: Scene {
                project: &doc.project,
                dir: doc.dir(),
                playhead: self.playhead,
                size: self.still_size,
                keyed: &self.inspector.keyed,
            },
            selection: &self.selection,
            current,
            // A style being tried and a project from a newer VeeCut can be looked at, not changed.
            free: self.style_trial.is_none() && doc.locked.is_none(),
            playing: self.playback.playing,
        };
        let asked = self.picture.work(ui, response, picture, bar, &desk);
        if asked.deselect {
            self.selection.clear();
        }
        if let Some(id) = asked.select {
            self.selection = HashSet::from([id]);
        }
        if asked.redraw {
            self.preview_due.get_or_insert_with(Instant::now);
        }
        if asked.pause {
            self.toggle_play(ui.ctx());
        }
        if self.apply(asked.changes) {
            // The last picture of the drag is close; the exact one need not wait.
            self.preview_due = Some(Instant::now());
        }
    }

    /// Escape: puts a dragged item or the words back, or leaves the footage. False when there was
    /// nothing to take back.
    pub(super) fn cancel_move(&mut self) -> bool {
        let picture = &mut self.picture;
        let held = picture
            .press
            .as_ref()
            .is_some_and(|press| press.held.is_some());
        if held {
            picture.forget_press();
        }
        let left = held | picture.typing.take().is_some() | picture.source.take().is_some();
        if left {
            self.move_preview();
        }
        left
    }

    /// Moves the selected item by pixels of the video. A row of nudges is one step to undo.
    pub(super) fn nudge(&mut self, x: f32, y: f32) {
        let Some(doc) = &self.document else { return };
        let mut ids = self.selection.iter();
        let (Some(id), None) = (ids.next().cloned(), ids.next()) else {
            return;
        };
        let canvas = &doc.project.canvas;
        let (dx, dy) = (x / canvas.width as f32, y / canvas.height as f32);
        let scene = Scene {
            project: &doc.project,
            dir: doc.dir(),
            playhead: self.playhead,
            size: self.still_size,
            keyed: &self.inspector.keyed,
        };
        let Some((kind, item)) = scene.find(&id).filter(|(kind, _)| kind.is_visual()) else {
            return;
        };
        let locked = scene.project.find(&id).map(|(t, _)| t);
        if locked.is_some_and(|t| scene.project.tracks[t].locked) {
            return;
        }
        let change = if let ItemBody::Caption(_) = item.body {
            let mut style = scene.project.captions.clone();
            style.position = (inspector::caption_height(&scene) + dy).clamp(0.0, 1.0);
            style.fixed = true;
            Some(Op::Set {
                path: "/captions".into(),
                value: json!(style),
            })
        } else if scene.place(kind, item).is_some() {
            let next = scene.changed(kind, item, Change::Move(dx, dy));
            inspector::patch_op(item, &next)
        } else {
            None
        };
        let revision = doc.revision;
        let goes_on = self.picture.nudged.as_ref().is_some_and(|last| {
            last.item == id && last.revision == revision && last.at.elapsed().as_secs_f32() < 1.0
        });
        if self.apply(change.into_iter().collect())
            && let Some(doc) = &mut self.document
        {
            if goes_on {
                doc.undo.pop();
            }
            self.picture.nudged = Some(Nudged {
                item: id,
                at: Instant::now(),
                revision: doc.revision,
            });
            self.preview_due = Some(Instant::now());
        }
    }
}

#[cfg(test)]
mod tests {
    use egui::Key;

    use super::{super::tests::Rig, *};
    use crate::testing::Stage;

    const PIP: Rect = Rect {
        x: 0.55,
        y: 0.1,
        w: 0.3,
        h: 0.3,
    };

    /// A photo with a framed copy of itself, a title and a caption over it: no ffmpeg needed.
    fn project(dir: &Path) -> Project {
        let photo = dir.join("photo.png");
        image::RgbaImage::from_pixel(96, 96, image::Rgba([40, 90, 70, 255]))
            .save(&photo)
            .unwrap();
        let mut project = Project::new("Picture", VideoKind::default(), Canvas::square());
        project.assets.push(Asset {
            id: "photo".into(),
            path: photo,
            kind: AssetKind::Image,
            role: AssetRole::Source,
            duration: 0.0,
            width: 96,
            height: 96,
            fps: 0.0,
            has_audio: false,
        });
        let still = |id: &str, frame| {
            let mut clip = Clip::new("photo", 0.0);
            clip.frame = frame;
            Item::new(id, 0.0, 6.0, ItemBody::Clip(clip))
        };
        let title = Text {
            text: "Hello".into(),
            preset: TextPreset::Title,
            style: TextStyle::default(),
            position: Some(Point::new(0.3, 0.6)),
            anim_in: Anim::None,
            anim_out: Anim::None,
            ..Default::default()
        };
        let caption = Caption {
            words: vec![Word {
                text: "Words".into(),
                start: 0.0,
                end: 6.0,
                emphasis: false,
            }],
        };
        for (kind, item) in [
            (TrackKind::Main, still("base", None)),
            (TrackKind::Overlay, still("pip", Some(PIP))),
            (
                TrackKind::Text,
                Item::new("title", 0.0, 6.0, ItemBody::Text(title)),
            ),
            (
                TrackKind::Captions,
                Item::new("caption", 0.0, 6.0, ItemBody::Caption(caption)),
            ),
        ] {
            let track = project.tracks.iter_mut().find(|track| track.kind == kind);
            track.unwrap().items.push(item);
        }
        project.validate().unwrap();
        project
    }

    #[test]
    fn a_click_picks_the_smallest_item_and_never_the_footage_behind_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut project = project(dir.path());
        let mut tracks = project.tracks.iter_mut();
        let overlay = tracks.find(|t| t.kind == TrackKind::Overlay).unwrap();
        for (id, frame) in [("cutaway", None), ("all", None), ("part", Some(PIP))] {
            let body = if id == "cutaway" {
                ItemBody::Clip(Clip::new("photo", 0.0))
            } else {
                ItemBody::Adjust(Adjust { frame })
            };
            overlay.items.push(Item::new(id, 0.0, 6.0, body));
        }
        let picture = egui::Rect::from_min_size(egui::pos2(100.0, 20.0), vec2(200.0, 200.0));
        let small = Rect {
            x: 0.6,
            y: 0.2,
            w: 0.1,
            h: 0.1,
        };
        let boxes = |ids: &[(&str, Rect)]| -> ItemBoxes {
            let boxes = ids.iter().map(|(id, area)| ((*id).to_owned(), *area));
            boxes.collect()
        };
        let at = |x: f32, y: f32| picture.min + vec2(200.0 * x, 200.0 * y);
        let drawn = boxes(&[("base", Rect::FULL), ("title", small), ("pip", PIP)]);
        let pick = |boxes: &ItemBoxes, at| item_at(&project, boxes, picture, at).map(str::to_owned);
        // The framed clip is drawn over the title, and still the smaller one is meant.
        assert_eq!(pick(&drawn, at(0.65, 0.25)).as_deref(), Some("title"));
        assert_eq!(pick(&drawn, at(0.8, 0.35)).as_deref(), Some("pip"));
        assert_eq!(pick(&drawn, at(0.1, 0.9)), None);
        // Footage over the main clip is picked; an adjustment only where it covers a part.
        let covered = boxes(&[
            ("base", Rect::FULL),
            ("cutaway", Rect::FULL),
            ("all", Rect::FULL),
            ("pip", PIP),
            ("part", PIP),
        ]);
        assert_eq!(pick(&covered, at(0.1, 0.9)).as_deref(), Some("cutaway"));
        assert_eq!(pick(&covered, at(0.8, 0.35)).as_deref(), Some("part"));
        // Gone from the edit since the picture was drawn.
        assert_eq!(pick(&boxes(&[("gone", small)]), at(0.65, 0.25)), None);
    }

    #[test]
    fn a_dragged_box_goes_on_the_lines_near_it_and_stays_on_the_picture() {
        let near = |(by, line): (f32, Option<f32>), to: f32, on: Option<f32>| {
            assert!((by - to).abs() < 1e-5 && line == on, "{by} {line:?}");
        };
        near(slid(0.3, -0.1, None, 200.0), -0.1, None);
        near(slid(0.3, -2.5, None, 200.0), -0.3, None);
        // 6 points from the middle hold, 7 do not.
        near(slid(0.3, 34.0 / 200.0, None, 200.0), 0.2, Some(0.5));
        near(slid(0.3, 33.0 / 200.0, None, 200.0), 0.165, None);
        // So does an edge at the side of the picture.
        near(slid(0.5, -0.29, Some(0.4), 200.0), -0.3, Some(0.0));
        near(slid(0.5, 0.31, Some(0.4), 200.0), 0.3, Some(1.0));
        // Shift leaves the other axis alone, even beside a line.
        assert_eq!(slid(0.49, 0.0, None, 200.0), (0.0, None));
        assert_eq!(one_axis(vec2(-9.0, 3.0)), vec2(-9.0, 0.0));
        // Turning holds on every eighth, and with Shift steps by 15 degrees.
        assert_eq!([turned(43.0, false), turned(52.0, false)], [45.0, 52.0]);
        assert_eq!([turned(52.0, true), turned(350.0, false)], [45.0, -10.0]);
    }

    /// The picture alone, 400 points wide in a room of 600, over the edit `project` makes.
    struct Table {
        stage: Stage,
        picture: Picture,
        project: Project,
        selection: HashSet<String>,
        steps: usize,
        dir: tempfile::TempDir,
    }

    const ROOM: egui::Rect = egui::Rect {
        min: Pos2::ZERO,
        max: egui::pos2(600.0, 600.0),
    };

    impl Table {
        fn new(selected: &str) -> Self {
            let dir = tempfile::tempdir().unwrap();
            Self {
                stage: Stage::new(ROOM.size()),
                picture: Picture::default(),
                project: project(dir.path()),
                selection: HashSet::from([selected.to_owned()]),
                steps: 0,
                dir,
            }
        }

        fn drawn() -> egui::Rect {
            egui::Rect::from_center_size(ROOM.center(), Vec2::splat(400.0))
        }

        fn place(&self, id: &str) -> Place {
            let keyed = HashSet::new();
            let scene = Scene {
                project: &self.project,
                dir: self.dir.path(),
                playhead: 1.0,
                size: [400, 400],
                keyed: &keyed,
            };
            let (kind, item) = scene.find(id).unwrap();
            scene.place(kind, item).unwrap()
        }

        fn frame(&mut self, events: Vec<egui::Event>) {
            let boxes = ["base", "pip", "title"].map(|id| {
                let place = self.place(id);
                let (w, h) = (place.width, place.height);
                let (x, y) = (place.center.x - w / 2.0, place.center.y - h / 2.0);
                (id.to_owned(), Rect { x, y, w, h })
            });
            self.picture.boxes = Some(boxes.into_iter().collect());
            let keyed = HashSet::new();
            let mut asked = Asked::default();
            let Self {
                stage,
                picture,
                project,
                selection,
                dir,
                ..
            } = self;
            stage.frame(events, |ui| {
                let sense = egui::Sense::CLICK | egui::Sense::DRAG;
                let response = ui.interact(ROOM, egui::Id::unique("room"), sense);
                let desk = Desk {
                    scene: Scene {
                        project,
                        dir: dir.path(),
                        playhead: 1.0,
                        size: [400, 400],
                        keyed: &keyed,
                    },
                    selection,
                    current: true,
                    free: true,
                    playing: false,
                };
                asked = picture.work(ui, &response, Self::drawn(), ROOM, &desk);
            });
            if let Some(id) = asked.select {
                self.selection = HashSet::from([id]);
            }
            if !asked.changes.is_empty() {
                ops::apply_all(&mut self.project, &asked.changes).unwrap();
                self.steps += 1;
            }
        }

        fn drag(&mut self, from: Pos2, by: Vec2) {
            let button = |pos, pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            self.frame(vec![egui::Event::PointerMoved(from)]);
            self.frame(vec![button(from, true)]);
            self.frame(vec![egui::Event::PointerMoved(from + by * 0.5)]);
            self.frame(vec![egui::Event::PointerMoved(from + by)]);
            self.frame(vec![button(from + by, false)]);
            self.frame(vec![]);
        }
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 5e-3
    }

    #[test]
    fn handles_size_turn_and_widen_what_is_selected() {
        let picture = Table::drawn();
        for id in ["pip", "title", "base"] {
            let mut table = Table::new(id);
            table.frame(vec![]);
            let was = table.place(id);
            let corner = was.corners(picture)[0];
            let (center, half) = was.on(picture);
            // A corner pulled halfway to the middle leaves half the size, and the same middle.
            table.drag(corner, half / 2.0);
            let now = table.place(id);
            let slack = if id == "title" { 0.06 } else { 0.01 };
            assert!((now.width / was.width - 0.5).abs() < slack, "{id}: {now:?}");
            assert!(close(now.center.x, was.center.x) && close(now.center.y, was.center.y));
            assert_eq!(table.steps, 1, "{id}");

            // The handle under it turns it: a quarter of the way round is 90 degrees.
            let below = now.on(picture).1.y + TURN;
            let handle = center + vec2(0.0, below);
            table.drag(handle, vec2(-below, -below));
            let now = table.place(id);
            assert_eq!((now.rotate, table.steps), (90.0, 2), "{id}");
            assert!(close(now.center.x, was.center.x) && close(now.center.y, was.center.y));
        }

        // The right side of a frame goes with the pointer, the others stay.
        let mut table = Table::new("pip");
        table.frame(vec![]);
        let was = table.place("pip");
        let (center, half) = was.on(picture);
        table.drag(center + vec2(half.x, 0.0), vec2(-40.0, 25.0));
        let now = table.place("pip");
        assert!(close(now.width, was.width - 0.1) && close(now.height, was.height));
        let left = |place: &Place| place.center.x - place.width / 2.0;
        assert!(close(left(&now), left(&was)) && close(now.center.y, was.center.y));
    }

    #[test]
    fn a_song_has_nothing_to_take_on_the_picture() {
        let mut table = Table::new("song");
        let song = ItemBody::Clip(Clip::new("photo", 0.0));
        let track = table.project.track_of_kind(TrackKind::Audio).unwrap();
        let song = Item::new("song", 0.0, 6.0, song);
        table.project.tracks[track].items.push(song);
        let was = table.project.clone();
        // Where the corners and the turn handle of the whole picture would be.
        let picture = Table::drawn();
        table.drag(picture.left_top(), vec2(80.0, 80.0));
        table.selection = HashSet::from(["song".to_owned()]);
        table.drag(picture.center_bottom() + vec2(0.0, TURN), vec2(90.0, -90.0));
        assert_eq!((table.steps, table.project), (0, was));
    }

    #[test]
    fn footage_moves_only_when_it_was_chosen_and_a_locked_track_never() {
        let bare = Table::drawn().left_bottom() + vec2(20.0, -20.0);
        let mut table = Table::new("pip");
        table.drag(bare, vec2(60.0, -30.0));
        assert_eq!(table.steps, 0, "nobody chose the footage");
        table.selection = HashSet::from(["base".to_owned()]);
        table.drag(bare, vec2(60.0, -30.0));
        let now = table.place("base");
        assert!(close(now.center.x, 0.65) && close(now.center.y, 0.425));
        assert_eq!(table.steps, 1);

        let mut table = Table::new("pip");
        for track in &mut table.project.tracks {
            track.locked = true;
        }
        let at = table.place("pip").on(Table::drawn()).0;
        table.drag(at, vec2(-60.0, 60.0));
        assert_eq!(table.steps, 0, "the track is locked");
    }

    /// The whole editor on `project`, without a window.
    struct Editor {
        rig: Rig,
        _dir: tempfile::TempDir,
    }

    impl Editor {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let ws = Workspace::init(dir.path()).unwrap();
            let (folder, _) = ws
                .create_project("Picture", VideoKind::default(), Canvas::square())
                .unwrap();
            let path = folder.join(PROJECT_FILE);
            project(&folder).save(&path).unwrap();
            let rig = Rig::on(path);
            Self { rig, _dir: dir }
        }

        /// The picture as last drawn.
        fn picture(&mut self) -> egui::Rect {
            let shapes = self.rig.frame(vec![]);
            let texture = self.rig.studio.texture.as_ref().unwrap().id();
            let picture = shapes
                .iter()
                .find(|shape| shape.shape.texture_id() == texture);
            picture.unwrap().shape.visual_bounding_rect()
        }

        fn spot(&mut self, id: &str) -> Pos2 {
            let area = self.rig.studio.picture.area(id).unwrap();
            on_screen(self.picture(), area).center()
        }

        /// Two clicks at `at`, however long a slow computer takes for them.
        fn double_click(&mut self, at: Pos2) {
            let delay = |ctx: &egui::Context, seconds| {
                ctx.options_mut(|options| {
                    let input = &mut options.input_options;
                    std::mem::replace(&mut input.max_double_click_delay, seconds)
                })
            };
            let usual = delay(&self.rig.ctx, 60.0);
            self.drag(at, Vec2::ZERO);
            self.drag(at, Vec2::ZERO);
            delay(&self.rig.ctx, usual);
        }

        /// Presses at `from`, moves by `by` and lets go.
        fn drag(&mut self, from: Pos2, by: Vec2) {
            self.rig.pointer(from, Some(true));
            self.rig.pointer(from + by * 0.5, None);
            self.rig.pointer(from + by, None);
            self.rig.pointer(from + by, Some(false));
        }

        fn selected(&self) -> Vec<&str> {
            let selection = self.rig.studio.selection.iter();
            selection.map(String::as_str).collect()
        }

        fn steps(&self) -> usize {
            self.rig.studio.document.as_ref().unwrap().undo.len()
        }

        fn title(&self) -> &Text {
            match &self.rig.project().item("title").unwrap().body {
                ItemBody::Text(text) => text,
                _ => unreachable!(),
            }
        }

        fn frame(&self) -> Rect {
            let pip = self.rig.project().item("pip").unwrap();
            pip.clip().unwrap().frame.unwrap()
        }

        fn typing(&self) -> bool {
            let focused = self.rig.ctx.memory(|memory| memory.focused());
            focused
                .is_some_and(|id| egui::text_edit::TextEditState::load(&self.rig.ctx, id).is_some())
        }
    }

    #[test]
    fn a_click_selects_without_moving_typing_or_asking_the_agent() {
        if !crate::services::isolated(
            module_path!(),
            "a_click_selects_without_moving_typing_or_asking_the_agent",
        ) {
            return;
        }
        let mut editor = Editor::new();
        let original = editor.rig.project().clone();
        for (id, nudge) in [
            ("title", vec2(2.0, 2.0)),
            ("pip", vec2(-3.0, 2.0)),
            ("caption", vec2(0.0, 3.0)),
        ] {
            let at = editor.spot(id);
            editor.drag(at, nudge);
            assert_eq!(editor.selected(), [id]);
            assert!(!editor.rig.studio.ask.is_open());
            assert!(!editor.typing(), "{id}");
        }
        // Nothing smaller there: the main clip.
        let corner = editor.picture().left_bottom() + vec2(8.0, -8.0);
        editor.drag(corner, Vec2::ZERO);
        assert_eq!(editor.selected(), ["base"]);
        assert_eq!((editor.rig.project(), editor.steps()), (&original, 0));

        // Twice on a title puts the cursor in its words; the next click ends the typing and
        // still selects what it landed on.
        let at = editor.spot("title");
        let before = editor.picture();
        editor.double_click(at);
        editor.rig.frame(vec![]);
        editor.rig.frame(vec![]);
        assert!(editor.typing());
        // The field is under the picture, where the controls were, and moves nothing.
        assert_eq!(editor.picture(), before);
        let field = editor.rig.studio.picture.typed_in().unwrap();
        assert!(field.top() >= before.bottom(), "{field:?} on {before:?}");
        assert!(!editor.rig.sees("Play") && editor.rig.sees("Done"));
        editor.rig.frame(vec![egui::Event::Text("Kumusta".into())]);
        let pip = editor.spot("pip");
        editor.drag(pip, Vec2::ZERO);
        assert_eq!(
            editor.title().text,
            "Kumusta",
            "typing replaces the chosen words"
        );
        assert_eq!((editor.selected(), editor.steps()), (vec!["pip"], 1));
        assert!(!editor.typing());

        // Done ends it too, also with several lines.
        editor.rig.settle();
        let at = editor.spot("title");
        editor.double_click(at);
        editor.rig.frame(vec![]);
        editor.rig.frame(vec![]);
        for words in ["Isa", "Dalawa", "Tatlo"] {
            editor.rig.frame(vec![egui::Event::Text(words.into())]);
            editor.rig.key(Key::Enter);
        }
        editor.rig.frame(vec![]);
        let field = editor.rig.studio.picture.typed_in().unwrap();
        let screen = egui::Rect::from_min_size(Pos2::ZERO, editor.rig.size);
        assert!(field.top() >= editor.picture().bottom() && screen.contains_rect(field));
        editor.rig.click("Done", false);
        editor.rig.frame(vec![]);
        assert_eq!(editor.title().text, "Isa\nDalawa\nTatlo\n");
        assert!(!editor.typing() && editor.rig.sees("Play"));
    }

    #[test]
    fn a_drag_is_one_undo_step_and_lands_where_the_pointer_went() {
        if !crate::services::isolated(
            module_path!(),
            "a_drag_is_one_undo_step_and_lands_where_the_pointer_went",
        ) {
            return;
        }
        let mut editor = Editor::new();
        let original = editor.rig.project().clone();
        let (at, size) = (editor.spot("title"), editor.picture().size());
        let before = editor.rig.studio.picture.area("title").unwrap();
        editor.drag(at, vec2(-20.0, -90.0));
        assert_eq!((editor.steps(), editor.selected()), (1, vec!["title"]));
        let (dx, dy) = (-20.0 / size.x, -90.0 / size.y);
        let place = editor.title().position.unwrap();
        assert!((place.x - 0.3 - dx).abs() < 1e-3 && (place.y - 0.6 - dy).abs() < 1e-3);
        editor.rig.settle();
        let after = editor.rig.studio.picture.area("title").unwrap();
        assert!((after.x - before.x - dx).abs() < 0.005 && (after.y - before.y - dy).abs() < 0.005);

        // Beside both centre lines it goes on them.
        let at = editor.spot("title");
        let centre = vec2((0.5 - place.x) * size.x, (0.5 - place.y) * size.y);
        editor.drag(at, centre + vec2(5.0, -5.0));
        assert_eq!(
            (editor.title().position, editor.steps()),
            (Some(Point::CENTER), 2)
        );
        editor.rig.settle();

        // A framed clip keeps its size, and its centre stays on the picture.
        let at = editor.spot("pip");
        editor.drag(at, vec2(size.x, 30.0));
        let frame = editor.frame();
        assert_eq!((frame.w, frame.h, editor.steps()), (PIP.w, PIP.h, 3));
        assert!((frame.x + PIP.w / 2.0 - 1.0).abs() < 1e-6);
        assert!((frame.y - PIP.y - 30.0 / size.y).abs() < 1e-3);
        for _ in 0..3 {
            editor.rig.studio.undo(false);
        }
        assert_eq!(*editor.rig.project(), original);
        editor.rig.settle();

        // Escape puts it back, and letting go afterwards does nothing.
        let at = editor.spot("title");
        editor.rig.pointer(at, Some(true));
        editor.rig.pointer(at + vec2(40.0, 0.0), None);
        assert!(editor.rig.studio.picture.dragging());
        editor.rig.key(Key::Escape);
        editor.rig.pointer(at + vec2(50.0, 0.0), Some(false));
        assert_eq!((editor.rig.project(), editor.steps()), (&original, 0));
        // Out and back again is no edit either.
        editor.rig.settle();
        editor.rig.pointer(at, Some(true));
        editor.rig.pointer(at + vec2(40.0, 0.0), None);
        editor.rig.pointer(at, None);
        editor.rig.pointer(at, Some(false));
        assert_eq!((editor.rig.project(), editor.steps()), (&original, 0));

        // A project from a newer VeeCut can be looked at.
        editor.rig.settle();
        editor.rig.studio.selection.clear();
        editor.rig.studio.document.as_mut().unwrap().locked = Some("/future".into());
        editor.drag(at, vec2(-40.0, 0.0));
        assert_eq!((editor.selected().len(), editor.steps()), (0, 0));
        editor.drag(at, Vec2::ZERO);
        assert_eq!(editor.selected(), ["title"]);
        assert_eq!(editor.rig.studio.notices.first_error(), None);

        // So can an edit with a style being tried on it.
        let studio = &mut editor.rig.studio;
        studio.document.as_mut().unwrap().locked = None;
        let mut styled = original.clone();
        styled.captions.size = 0.08;
        let look = Some(look::capture(&styled));
        let style = veecut_engine::skills::new_skill(&studio.workspace, "big", "Big", look);
        let style = style.unwrap();
        studio
            .services
            .skill_job(&studio.workspace, crate::services::SkillJob::Refresh);
        let start = Instant::now();
        while !editor.rig.studio.services.styles_ready() {
            assert!(start.elapsed() < Duration::from_secs(20), "no styles");
            editor.rig.frame(vec![]);
        }
        editor.rig.studio.try_style("Big", &style, None);
        assert!(editor.rig.studio.style_trial.is_some());
        editor.rig.settle();
        let at = editor.spot("title");
        editor.drag(at, vec2(-40.0, 0.0));
        let pip = editor.spot("pip");
        editor.drag(pip, Vec2::ZERO);
        assert_eq!(editor.selected(), ["pip"]);
        assert_eq!((editor.rig.project(), editor.steps()), (&original, 0));
        assert!(editor.rig.studio.style_trial.is_some());
    }

    // GitHub's Linux has no sound card, and playback waits for one.
    #[cfg_attr(target_os = "linux", ignore = "needs a sound card")]
    #[test]
    fn a_click_while_playing_pauses_and_stale_boxes_are_ignored() {
        if !crate::services::isolated(
            module_path!(),
            "a_click_while_playing_pauses_and_stale_boxes_are_ignored",
        ) {
            return;
        }
        let mut editor = Editor::new();
        // A finished draft greets in its middle, and is watched from its start.
        editor.rig.studio.seek(3.0);
        editor.rig.studio.greets = Some(3.0);
        editor.rig.settle();
        let at = editor.spot("title");
        assert!(editor.rig.studio.picture.boxes.is_some());
        let picture = editor.picture();
        let shapes = editor.rig.key(Key::Space);
        assert!(editor.rig.studio.playhead < 1.0);
        // What it waits for shows over the picture, and is no obstacle to the click below. On a
        // slow computer it can be over in the next frame.
        let wait = shapes.iter().find(|shape| {
            matches!(&shape.shape, egui::Shape::Text(t) if t.galley.text() == "Starting playback…")
        });
        assert!(picture.contains_rect(wait.unwrap().shape.visual_bounding_rect()));
        let start = Instant::now();
        while editor.rig.studio.picture.boxes.is_some() {
            assert!(start.elapsed() < Duration::from_secs(20), "no playback");
            editor.rig.frame(vec![]);
        }
        assert!(editor.rig.studio.playback.playing);
        editor.drag(at, Vec2::ZERO);
        assert!(!editor.rig.studio.playback.playing);
        // The picture is still a moving one, so nobody knows yet what is where on it.
        assert!(!editor.rig.studio.preview_current());
        editor.drag(at, Vec2::ZERO);
        assert!(editor.selected().is_empty());
        editor.rig.settle();
        editor.drag(at, Vec2::ZERO);
        assert_eq!(editor.selected(), ["title"]);
        assert_eq!(editor.steps(), 0);
    }

    #[test]
    fn point_makes_one_circle_and_switches_off() {
        if !crate::services::isolated(module_path!(), "point_makes_one_circle_and_switches_off") {
            return;
        }
        let mut editor = Editor::new();
        let at = editor.spot("title");
        editor.rig.click("Point at a spot", false);
        assert!(editor.rig.studio.picture.point);
        editor.drag(at, vec2(60.0, 40.0));
        let region = editor.rig.studio.note_draft.region;
        assert!(region.is_some() && !editor.rig.studio.picture.point);
        assert!(editor.rig.studio.ask.is_open());
        assert_eq!(editor.steps(), 0);
        // The same drag now moves the title, and the pinned note keeps its circle.
        editor.rig.settle();
        editor.drag(at, vec2(60.0, 40.0));
        assert_eq!((editor.steps(), editor.selected()), (1, vec!["title"]));
        assert_eq!(editor.rig.studio.note_draft.region, region);

        editor.rig.settle();
        editor.rig.click("Point at a spot", false);
        editor.rig.pointer(at, Some(true));
        editor.rig.pointer(at + vec2(30.0, 30.0), None);
        editor.rig.key(Key::Escape);
        assert!(!editor.rig.studio.picture.point);
        editor.rig.pointer(at + vec2(30.0, 30.0), Some(false));
        assert_eq!(
            editor.rig.studio.note_draft.region, region,
            "no second circle"
        );

        // M points at the moment too, beside the circle.
        editor.rig.key(Key::M);
        assert!(editor.rig.studio.ask.is_open());
        let draft = &editor.rig.studio.note_draft;
        assert!(draft.region == region && draft.things.len() == 2);
    }

    #[test]
    fn captions_move_together_and_nudges_are_one_step() {
        if !crate::services::isolated(
            module_path!(),
            "captions_move_together_and_nudges_are_one_step",
        ) {
            return;
        }
        let mut editor = Editor::new();
        let size = editor.picture().size();
        // From where they are drawn, which is clear of the title, to where they are let go.
        let drawn = |editor: &Editor| {
            let at = editor.rig.studio.playhead;
            let mut graphics = veecut_engine::graphics::Graphics::new();
            let page = graphics.caption_placement_at(editor.rig.project(), at);
            let page = page.unwrap().bounds;
            page.y + page.h / 2.0
        };
        let was = drawn(&editor);
        let at = editor.spot("caption");
        editor.drag(at, vec2(0.0, -60.0));
        let now = drawn(&editor);
        assert!((now - was + 60.0 / size.y).abs() < 2e-3, "{was} {now}");
        assert_eq!((editor.steps(), editor.selected()), (1, vec!["caption"]));

        // The keyboard moves the title by pixels of the video, a row of presses as one step.
        editor.rig.settle();
        editor.rig.studio.selection = HashSet::from(["title".into()]);
        let was = editor.title().position.unwrap();
        let press = |editor: &mut Editor, modifiers| {
            let held = egui::Event::ModifiersChanged(modifiers);
            let key = crate::testing::key(Key::ArrowRight, modifiers);
            editor.rig.frame(vec![held, key]);
            let let_go = egui::Event::ModifiersChanged(egui::Modifiers::NONE);
            editor.rig.frame(vec![let_go]);
        };
        press(&mut editor, egui::Modifiers::ALT);
        press(&mut editor, egui::Modifiers::ALT);
        press(&mut editor, egui::Modifiers::ALT | egui::Modifiers::SHIFT);
        let now = editor.title().position.unwrap();
        let width = editor.rig.project().canvas.width as f32;
        assert!(((now.x - was.x) * width - 12.0).abs() < 0.05 && now.y == was.y);
        assert_eq!(editor.steps(), 2);
    }

    #[test]
    fn a_crop_is_dragged_on_the_footage_and_kept_with_done() {
        if !crate::services::isolated(
            module_path!(),
            "a_crop_is_dragged_on_the_footage_and_kept_with_done",
        ) {
            return;
        }
        let mut editor = Editor::new();
        // Tall enough to show the whole form.
        editor.rig.size = vec2(1440.0, 1800.0);
        editor.rig.settle();
        let original = editor.rig.project().clone();
        let open = |editor: &mut Editor| {
            editor.rig.studio.selection = HashSet::from(["base".into()]);
            editor.rig.frame(vec![]);
            editor.rig.click("Crop", false);
            let start = Instant::now();
            let ready = |editor: &Editor| {
                let source = editor.rig.studio.picture.source.as_ref();
                source.is_some_and(SourceView::ready)
            };
            while !ready(editor) {
                assert!(start.elapsed() < Duration::from_secs(20), "no footage");
                editor.rig.frame(vec![]);
            }
            editor.rig.frame(vec![]);
            let view = crate::testing::find(&editor.rig.parts, "Crop the footage");
            view.unwrap().rect
        };
        let room = open(&mut editor).shrink(12.0);
        // The footage is square, in the middle of its room.
        let side = room.width().min(room.height());
        let footage = egui::Rect::from_center_size(room.center(), Vec2::splat(side));
        // A clip that fills the picture keeps the picture's shape, here a square.
        editor.drag(footage.left_top(), Vec2::splat(side / 2.0));
        editor.rig.click("Done", false);
        assert!(editor.rig.studio.picture.source.is_none());
        let clip = editor.rig.project().item("base").unwrap().clip().unwrap();
        let crop = clip.crop.expect("cropped");
        assert!(
            (crop.x - 0.5).abs() < 0.02 && (crop.w - 0.5).abs() < 0.02,
            "{crop:?}"
        );
        assert!(
            (crop.y - 0.5).abs() < 0.02 && (crop.h - 0.5).abs() < 0.02,
            "{crop:?}"
        );
        assert_eq!(editor.steps(), 1);
        editor.rig.studio.undo(false);
        assert_eq!(*editor.rig.project(), original);

        // The eyedropper opens with the green screen, and a click takes the colour under it.
        editor.rig.settle();
        editor.rig.click("Background", false);
        // Until it has slid open.
        for _ in 0..30 {
            editor.rig.frame(vec![]);
        }
        editor.rig.click("Green screen", false);
        let start = Instant::now();
        while !editor
            .rig
            .studio
            .picture
            .source
            .as_ref()
            .is_some_and(SourceView::ready)
        {
            assert!(start.elapsed() < Duration::from_secs(20), "no footage");
            editor.rig.frame(vec![]);
        }
        editor.rig.frame(vec![]);
        editor.drag(footage.center(), Vec2::ZERO);
        let clip = editor.rig.project().item("base").unwrap().clip().unwrap();
        assert_eq!(clip.key.as_ref().unwrap().color, Color::rgb(40, 90, 70));
        assert!(editor.rig.studio.picture.source.is_none());
        while editor.steps() > 0 {
            editor.rig.studio.undo(false);
        }
        assert_eq!(*editor.rig.project(), original);

        // Escape leaves the footage as it was.
        editor.rig.settle();
        open(&mut editor);
        editor.drag(footage.left_top(), Vec2::splat(side / 2.0));
        editor.rig.key(Key::Escape);
        assert!(editor.rig.studio.picture.source.is_none());
        assert_eq!(*editor.rig.project(), original);
    }
}
