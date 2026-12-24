//! What the pointer does on the preview picture: a click pauses or selects, a drag moves a title or
//! a framed clip. Circling a spot for the agent is `note_flow.rs`, while Point is on.
use egui::{CursorIcon, Pos2, Stroke, StrokeKind, Vec2};
use veecut_engine::render::ItemBoxes;

use super::*;

/// A press that moves less than this many points is a click.
const CLICK: f32 = 4.0;
/// Within this many points of a centre line, a dragged centre goes on it.
const SNAP: f32 = 6.0;
/// How far the `VEECUT_STUDIO_PICTURE=drag` capture drags: off the centre line, but still held.
const DEMO: Vec2 = egui::vec2(5.0, -90.0);
const CAPTION_TIP: &str = "Captions move together. Change their position on the Captions tab.";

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
}

/// The pointer went down on the picture and is still down.
struct Press {
    at: Pos2,
    /// What was there, unless the picture had no boxes yet.
    item: Option<String>,
    moved: bool,
    drag: Option<Drag>,
}

/// An item on its way to another place. All in canvas fractions.
struct Drag {
    /// Its box when the drag began.
    area: Rect,
    /// The frame of a picture-in-picture. None is a title, which the engine keeps on the picture.
    frame: Option<Rect>,
    /// Its centre when the drag began, and where letting go puts it.
    from: Point,
    to: Point,
}

impl Drag {
    /// The one edit letting go makes. None back where it started.
    fn op(&self, item: &str) -> Option<Op> {
        let (dx, dy) = (self.to.x - self.from.x, self.to.y - self.from.y);
        let patch = match self.frame {
            _ if self.to == self.from => return None,
            Some(frame) => json!({ "frame": { "x": frame.x + dx, "y": frame.y + dy } }),
            None => json!({ "position": self.to }),
        };
        Some(Op::Patch {
            item: item.into(),
            patch,
        })
    }

    /// The box as it will be.
    fn moved_area(&self) -> Rect {
        let axis = |start: f32, size: f32, by: f32| {
            let start = start + by;
            if self.frame.is_none() {
                start.clamp(0.0, (1.0 - size).max(0.0))
            } else {
                start
            }
        };
        Rect {
            x: axis(self.area.x, self.area.w, self.to.x - self.from.x),
            y: axis(self.area.y, self.area.h, self.to.y - self.from.y),
            ..self.area
        }
    }
}

impl Picture {
    /// The drag as an edit, to draw the picture with while it goes on.
    pub(super) fn moving(&self) -> Option<Op> {
        let press = self.press.as_ref()?;
        press.drag.as_ref()?.op(press.item.as_ref()?)
    }

    pub(super) fn dragging(&self) -> bool {
        self.press
            .as_ref()
            .is_some_and(|press| press.drag.is_some())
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

/// A title, or an overlay clip in a frame. Captions share one position, and footage that fills
/// the picture has nowhere to go.
fn movable(project: &Project, id: &str) -> bool {
    project.find(id).is_some_and(|(ti, ii)| {
        let track = &project.tracks[ti];
        match &track.items[ii].body {
            ItemBody::Text(_) => true,
            ItemBody::Clip(clip) => track.kind == TrackKind::Overlay && clip.frame.is_some(),
            _ => false,
        }
    })
}

/// Where a centre at `from` goes when the pointer moves `by` points on a picture of `size` points,
/// and whether that is on the vertical and the horizontal centre line. It stays on the picture,
/// and an axis that did not move keeps its place.
fn dragged(from: Point, by: Vec2, size: Vec2) -> (Point, [bool; 2]) {
    let axis = |from: f32, by: f32, size: f32| {
        if by == 0.0 {
            return from;
        }
        let to = (from + by / size).clamp(0.0, 1.0);
        if ((to - 0.5) * size).abs() <= SNAP {
            0.5
        } else {
            to
        }
    };
    let to = Point::new(axis(from.x, by.x, size.x), axis(from.y, by.y, size.y));
    (to, [to.x == 0.5, to.y == 0.5])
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

impl Studio {
    /// The paused or playing picture takes the pointer. Never opens the Agent tab or takes the
    /// typing focus.
    pub(super) fn pick(&mut self, ui: &egui::Ui, response: egui::Response, picture: egui::Rect) {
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
        let playing = self.playback.playing;
        let hovered = pointer
            .filter(|_| !playing && response.hovered())
            .and_then(|at| self.under(picture, at));
        if pressed
            && response.contains_pointer()
            && let Some(at) = pointer
        {
            self.picture.press = Some(Press {
                at,
                item: hovered.clone().or_else(|| self.main_clip()),
                moved: false,
                drag: None,
            });
        }
        if self.picture.demo {
            pointer = self.hold_demo(picture);
        }
        let mut lines = [false; 2];
        if let Some(mut press) = self.picture.press.take()
            && let Some(at) = pointer
        {
            let by = at - press.at;
            press.moved |= by.length() >= CLICK;
            if press.moved && press.drag.is_none() && !playing {
                press.drag = self.start_drag(press.item.as_deref());
            }
            if let Some(drag) = &mut press.drag {
                let by = if shift { one_axis(by) } else { by };
                let before = drag.to;
                (drag.to, lines) = dragged(drag.from, by, picture.size());
                if drag.to != before {
                    self.preview_due.get_or_insert_with(Instant::now);
                }
            }
            if released {
                // egui calls the second click a third after a quick one somewhere else.
                let twice = response.double_clicked() || response.triple_clicked();
                self.let_go(ui.ctx(), press, twice);
            } else if down || self.picture.demo {
                self.picture.press = Some(press);
            }
        }
        if self.playback.playing {
            return;
        }

        let painter = ui.painter().with_clip_rect(picture);
        let outline = |area: Rect, width: f32| {
            // Off the letters, but never off the picture.
            let area = on_screen(picture, area).expand(3.0).intersect(picture);
            for stroke in readable(width) {
                painter.rect_stroke(area, 2.0, stroke, StrokeKind::Inside);
            }
        };
        if let Some(drag) = self.picture.press.as_ref().and_then(|p| p.drag.as_ref()) {
            outline(drag.moved_area(), 2.5);
            let [vertical, horizontal] = lines;
            for stroke in readable(1.0) {
                if vertical {
                    painter.vline(picture.center().x, picture.y_range(), stroke);
                }
                if horizontal {
                    painter.hline(picture.x_range(), picture.center().y, stroke);
                }
            }
            ui.ctx().set_cursor_icon(CursorIcon::Move);
            return;
        }
        for id in &self.selection {
            if let Some(area) = self.picture.area(id) {
                outline(area, 2.5);
            }
        }
        let Some(id) = hovered else { return };
        if !self.selection.contains(&id)
            && let Some(area) = self.picture.area(&id)
        {
            outline(area, 1.5);
        }
        ui.ctx().set_cursor_icon(if self.can_move(&id) {
            CursorIcon::Move
        } else {
            CursorIcon::PointingHand
        });
        let item = self.document.as_ref().and_then(|doc| doc.project.item(&id));
        if item.is_some_and(|item| matches!(item.body, ItemBody::Caption(_))) {
            response.on_hover_text_at_pointer(CAPTION_TIP);
        }
    }

    /// The item at `at` on the picture on screen, the main footage aside.
    fn under(&self, picture: egui::Rect, at: Pos2) -> Option<String> {
        let (doc, boxes) = (self.document.as_ref()?, self.picture.boxes.as_ref()?);
        item_at(&doc.project, boxes, picture, at).map(str::to_owned)
    }

    /// The main clip under the playhead, once the picture on screen has its boxes.
    fn main_clip(&self) -> Option<String> {
        self.picture.boxes.as_ref()?;
        let project = &self.document.as_ref()?.project;
        project
            .main_at(self.playhead)
            .map(|(_, item)| item.id.clone())
    }

    /// A style being tried and a project from a newer VeeCut can be looked at, not changed.
    fn can_move(&self, id: &str) -> bool {
        self.style_trial.is_none()
            && self
                .document
                .as_ref()
                .is_some_and(|doc| doc.locked.is_none() && movable(&doc.project, id))
    }

    /// Selects the item and picks it up. None while the picture is behind the edit; the drag then
    /// begins when it has caught up.
    fn start_drag(&mut self, id: Option<&str>) -> Option<Drag> {
        let id = id.filter(|id| self.preview_current() && self.can_move(id))?;
        let area = self.picture.area(id)?;
        let doc = self.document.as_ref()?;
        let item = doc.project.item(id)?;
        let frame = item.clip().and_then(|clip| clip.frame);
        let from = match frame {
            Some(frame) => Point::new(frame.x + frame.w / 2.0, frame.y + frame.h / 2.0),
            None => inspector::text_position(&doc.project, doc.dir(), item, self.still_size)?,
        };
        // ponytail: an item that zooms about a point of the canvas also moves by its zoom, so it runs
        // ahead of the pointer; divide by the pose's scale here if people drag those.
        self.select_from_picture(id.to_owned());
        Some(Drag {
            area,
            frame,
            from,
            to: from,
        })
    }

    fn let_go(&mut self, ctx: &egui::Context, press: Press, twice: bool) {
        let Press {
            item, moved, drag, ..
        } = press;
        if let Some(drag) = drag {
            let change = item
                .filter(|id| self.can_move(id))
                .and_then(|id| drag.op(&id));
            if self.apply(change.into_iter().collect()) {
                // The last picture of the drag is close; the exact one need not wait.
                self.preview_due = Some(Instant::now());
            }
        } else if moved {
            // Neither a click nor something that can be moved.
        } else if self.playback.playing {
            self.toggle_play(ctx);
        } else if let Some(id) = item {
            let title = self
                .document
                .as_ref()
                .and_then(|doc| doc.project.item(&id))
                .is_some_and(|item| matches!(item.body, ItemBody::Text(_)));
            if twice && title {
                self.expanded_preview = false;
                inspector::edit_words(ctx, &id);
            }
            self.select_from_picture(id);
        }
    }

    fn select_from_picture(&mut self, id: String) {
        self.selection = HashSet::from([id]);
        self.right_tab = RightTab::Inspector;
    }

    /// Escape: puts a dragged item back. False when nothing was being dragged.
    pub(super) fn cancel_move(&mut self) -> bool {
        let dragging = self.picture.dragging();
        if dragging {
            self.picture.forget_press();
            self.move_preview();
        }
        dragging
    }

    /// Presses on the selected item once it is drawn, and says where the pointer holds it.
    fn hold_demo(&mut self, picture: egui::Rect) -> Option<Pos2> {
        if self.picture.press.is_none() {
            let id = self.selection.iter().next()?.clone();
            let area = self.picture.area(&id)?;
            self.picture.press = Some(Press {
                at: on_screen(picture, area).center(),
                item: Some(id),
                moved: false,
                drag: None,
            });
        }
        self.picture.press.as_ref().map(|press| press.at + DEMO)
    }
}

#[cfg(test)]
mod tests {
    use egui::{Key, vec2};

    use super::{super::tests::Rig, *};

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
    fn a_dragged_centre_follows_the_pointer_and_stays_on_the_picture() {
        let size = vec2(200.0, 400.0);
        let from = Point::new(0.3, 0.2);
        let drag = |x, y| dragged(from, vec2(x, y), size);
        let (to, lines) = drag(-20.0, 40.0);
        assert!((to.x - 0.2).abs() < 1e-6 && (to.y - 0.3).abs() < 1e-6);
        assert_eq!(lines, [false; 2]);
        assert_eq!(drag(-500.0, 900.0).0, Point::new(0.0, 1.0));
        // 6 points from a centre line hold, 7 do not.
        assert_eq!(drag(34.0, 126.0), (Point::CENTER, [true; 2]));
        assert_eq!(drag(33.0, 127.0).1, [false; 2]);
        // Shift leaves the other axis alone, even beside its centre line.
        let near = Point::new(0.49, 0.2);
        let (to, lines) = dragged(near, one_axis(vec2(3.0, 50.0)), size);
        assert_eq!((to.x, lines), (0.49, [false; 2]));
        assert_eq!(one_axis(vec2(-9.0, 3.0)), vec2(-9.0, 0.0));
    }

    /// The whole editor on `project`, without a window.
    struct Desk {
        rig: Rig,
        _dir: tempfile::TempDir,
    }

    impl Desk {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let ws = Workspace::init(dir.path()).unwrap();
            let (folder, _) = ws
                .create_project("Picture", VideoKind::default(), Canvas::square())
                .unwrap();
            let path = folder.join(PROJECT_FILE);
            project(&folder).save(&path).unwrap();
            let mut rig = Rig::on(path);
            rig.studio.right_tab = RightTab::Agent;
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
    #[ignore = "starts Studio services; run with an isolated VEECUT_HOME"]
    fn a_click_selects_without_moving_typing_or_asking_the_agent() {
        let mut desk = Desk::new();
        let original = desk.rig.project().clone();
        for (id, nudge) in [
            ("title", vec2(2.0, 2.0)),
            ("pip", vec2(-3.0, 2.0)),
            ("caption", vec2(0.0, 3.0)),
        ] {
            let at = desk.spot(id);
            desk.drag(at, nudge);
            assert_eq!(desk.selected(), [id]);
            assert!(desk.rig.studio.right_tab == RightTab::Inspector);
            assert!(!desk.typing(), "{id}");
        }
        // Nothing smaller there: the main clip.
        let corner = desk.picture().left_bottom() + vec2(8.0, -8.0);
        desk.drag(corner, Vec2::ZERO);
        assert_eq!(desk.selected(), ["base"]);
        // Resting on a caption says why it will not move.
        let caption = desk.spot("caption");
        // egui shows no tip where the pointer rests within 0.1 s of a click.
        std::thread::sleep(Duration::from_millis(150));
        desk.rig.pointer(caption, None);
        let start = Instant::now();
        while !desk.rig.frame(vec![]).iter().any(
            |shape| matches!(&shape.shape, egui::Shape::Text(t) if t.galley.text() == CAPTION_TIP),
        ) {
            assert!(start.elapsed() < Duration::from_secs(5), "no tip");
        }
        // Dragging what cannot move is no click either.
        desk.drag(caption, vec2(30.0, -40.0));
        assert_eq!(desk.selected(), ["base"]);
        assert_eq!((desk.rig.project(), desk.steps()), (&original, 0));

        // Twice on a title puts the cursor in its words; the next click ends the typing and
        // still selects what it landed on.
        let at = desk.spot("title");
        desk.drag(at, Vec2::ZERO);
        desk.drag(at, Vec2::ZERO);
        desk.rig.frame(vec![]);
        desk.rig.frame(vec![]);
        assert!(desk.typing());
        desk.rig.frame(vec![egui::Event::Text(" there".into())]);
        let pip = desk.spot("pip");
        desk.drag(pip, Vec2::ZERO);
        assert_eq!(desk.title().text, "Hello there");
        assert_eq!((desk.selected(), desk.steps()), (vec!["pip"], 1));
        assert!(!desk.typing());
    }

    #[test]
    #[ignore = "starts Studio services; run with an isolated VEECUT_HOME"]
    fn a_drag_is_one_undo_step_and_lands_where_the_pointer_went() {
        let mut desk = Desk::new();
        let original = desk.rig.project().clone();
        let (at, size) = (desk.spot("title"), desk.picture().size());
        let before = desk.rig.studio.picture.area("title").unwrap();
        desk.drag(at, vec2(-20.0, -90.0));
        assert_eq!((desk.steps(), desk.selected()), (1, vec!["title"]));
        let (dx, dy) = (-20.0 / size.x, -90.0 / size.y);
        let place = desk.title().position.unwrap();
        assert!((place.x - 0.3 - dx).abs() < 1e-3 && (place.y - 0.6 - dy).abs() < 1e-3);
        desk.rig.settle();
        let after = desk.rig.studio.picture.area("title").unwrap();
        assert!((after.x - before.x - dx).abs() < 0.005 && (after.y - before.y - dy).abs() < 0.005);

        // Beside both centre lines it goes on them.
        let at = desk.spot("title");
        let centre = vec2((0.5 - place.x) * size.x, (0.5 - place.y) * size.y);
        desk.drag(at, centre + vec2(5.0, -5.0));
        assert_eq!(
            (desk.title().position, desk.steps()),
            (Some(Point::CENTER), 2)
        );
        desk.rig.settle();

        // A framed clip keeps its size, and its centre stays on the picture.
        let at = desk.spot("pip");
        desk.drag(at, vec2(size.x, 30.0));
        let frame = desk.frame();
        assert_eq!((frame.w, frame.h, desk.steps()), (PIP.w, PIP.h, 3));
        assert!((frame.x + PIP.w / 2.0 - 1.0).abs() < 1e-6);
        assert!((frame.y - PIP.y - 30.0 / size.y).abs() < 1e-3);
        for _ in 0..3 {
            desk.rig.studio.undo(false);
        }
        assert_eq!(*desk.rig.project(), original);
        desk.rig.settle();

        // Escape puts it back, and letting go afterwards does nothing.
        let at = desk.spot("title");
        desk.rig.pointer(at, Some(true));
        desk.rig.pointer(at + vec2(40.0, 0.0), None);
        assert!(desk.rig.studio.picture.dragging());
        desk.rig.key(Key::Escape);
        desk.rig.pointer(at + vec2(50.0, 0.0), Some(false));
        assert_eq!((desk.rig.project(), desk.steps()), (&original, 0));
        // Out and back again is no edit either.
        desk.rig.settle();
        desk.rig.pointer(at, Some(true));
        desk.rig.pointer(at + vec2(40.0, 0.0), None);
        desk.rig.pointer(at, None);
        desk.rig.pointer(at, Some(false));
        assert_eq!((desk.rig.project(), desk.steps()), (&original, 0));

        // A project from a newer VeeCut can be looked at.
        desk.rig.settle();
        desk.rig.studio.selection.clear();
        desk.rig.studio.document.as_mut().unwrap().locked = Some("/future".into());
        desk.drag(at, vec2(-40.0, 0.0));
        assert_eq!((desk.selected().len(), desk.steps()), (0, 0));
        desk.drag(at, Vec2::ZERO);
        assert_eq!(desk.selected(), ["title"]);
        assert_eq!(desk.rig.studio.notices.first_error(), None);

        // So can an edit with a style being tried on it.
        let studio = &mut desk.rig.studio;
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
        while !desk.rig.studio.services.styles_ready() {
            assert!(start.elapsed() < Duration::from_secs(20), "no styles");
            desk.rig.frame(vec![]);
        }
        desk.rig.studio.try_style("Big", &style, None);
        assert!(desk.rig.studio.style_trial.is_some());
        desk.rig.settle();
        let at = desk.spot("title");
        desk.drag(at, vec2(-40.0, 0.0));
        let pip = desk.spot("pip");
        desk.drag(pip, Vec2::ZERO);
        assert_eq!(desk.selected(), ["pip"]);
        assert_eq!((desk.rig.project(), desk.steps()), (&original, 0));
        assert!(desk.rig.studio.style_trial.is_some());
    }

    #[test]
    #[ignore = "starts Studio services and playback; run with an isolated VEECUT_HOME"]
    fn a_click_while_playing_pauses_and_stale_boxes_are_ignored() {
        let mut desk = Desk::new();
        let at = desk.spot("title");
        assert!(desk.rig.studio.picture.boxes.is_some());
        let picture = desk.picture();
        desk.rig.key(Key::Space);
        // What it waits for shows over the picture, and is no obstacle to the click below.
        let shapes = desk.rig.frame(vec![]);
        let wait = shapes.iter().find(|shape| {
            matches!(&shape.shape, egui::Shape::Text(t) if t.galley.text() == "Starting playback…")
        });
        assert!(picture.contains_rect(wait.unwrap().shape.visual_bounding_rect()));
        let start = Instant::now();
        while desk.rig.studio.picture.boxes.is_some() {
            assert!(start.elapsed() < Duration::from_secs(20), "no playback");
            desk.rig.frame(vec![]);
        }
        assert!(desk.rig.studio.playback.playing);
        desk.drag(at, Vec2::ZERO);
        assert!(!desk.rig.studio.playback.playing);
        // The picture is still a moving one, so nobody knows yet what is where on it.
        assert!(!desk.rig.studio.preview_current());
        desk.drag(at, Vec2::ZERO);
        assert!(desk.selected().is_empty());
        assert!(desk.rig.studio.right_tab == RightTab::Agent);
        desk.rig.settle();
        desk.drag(at, Vec2::ZERO);
        assert_eq!(desk.selected(), ["title"]);
        assert_eq!(desk.steps(), 0);
    }

    #[test]
    #[ignore = "starts Studio services; run with an isolated VEECUT_HOME"]
    fn point_makes_one_circle_and_switches_off() {
        let mut desk = Desk::new();
        desk.rig.studio.right_tab = RightTab::Inspector;
        let at = desk.spot("title");
        desk.rig.click("Point", false);
        assert!(desk.rig.studio.picture.point);
        desk.drag(at, vec2(60.0, 40.0));
        let region = desk.rig.studio.note_draft.region;
        assert!(region.is_some() && !desk.rig.studio.picture.point);
        assert!(desk.rig.studio.right_tab == RightTab::Agent);
        assert_eq!(desk.steps(), 0);
        // The same drag now moves the title, and the pinned note keeps its circle.
        desk.rig.settle();
        desk.drag(at, vec2(60.0, 40.0));
        assert_eq!((desk.steps(), desk.selected()), (1, vec!["title"]));
        assert_eq!(desk.rig.studio.note_draft.region, region);

        desk.rig.settle();
        desk.rig.click("Point", false);
        desk.rig.pointer(at, Some(true));
        desk.rig.pointer(at + vec2(30.0, 30.0), None);
        desk.rig.key(Key::Escape);
        assert!(!desk.rig.studio.picture.point);
        desk.rig.pointer(at + vec2(30.0, 30.0), Some(false));
        assert_eq!(
            desk.rig.studio.note_draft.region, region,
            "no second circle"
        );

        // M still starts a note about the moment, without a circle.
        desk.rig.key(Key::M);
        assert!(desk.rig.studio.right_tab == RightTab::Agent);
        let draft = &desk.rig.studio.note_draft;
        assert!(draft.at.is_some() && draft.region.is_none());
    }
}
