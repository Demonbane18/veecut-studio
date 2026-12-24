//! Where an item stands on the picture, and what moving, scaling and turning it changes. The
//! sliders of the inspector and the handles on the picture both go through here.
//!
//! What a person changes is one value, but the project keeps it in different places: a title has
//! a position and a size, a clip over the video a frame, and the main clip only its motion. While
//! an item has keyframes, every change goes into the one at the playhead.
use super::*;
use veecut_engine::render;

/// The project as it is on screen.
pub(crate) struct Scene<'a> {
    pub project: &'a Project,
    pub dir: &'a Path,
    pub playhead: f64,
    /// The size of the picture in pixels: words wrap by it.
    pub size: [u32; 2],
    /// The items that get a keyframe from every change.
    pub keyed: &'a HashSet<String>,
}

/// A box on the picture, turned about its middle. Width and height are of the box before it is
/// turned; all in fractions of the canvas.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Place {
    pub center: Point,
    pub width: f32,
    pub height: f32,
    /// Degrees, clockwise.
    pub rotate: f32,
}

impl Place {
    /// A direction in the box, in points of a picture of `size`, as it lies on the picture.
    pub fn turned(&self, v: egui::Vec2) -> egui::Vec2 {
        egui::emath::Rot2::from_angle(self.rotate.to_radians()) * v
    }

    /// The middle and half the size on a picture, in points.
    pub fn on(&self, picture: egui::Rect) -> (egui::Pos2, egui::Vec2) {
        let size = picture.size();
        (
            picture.min + size * egui::vec2(self.center.x, self.center.y),
            size * egui::vec2(self.width, self.height) / 2.0,
        )
    }

    /// The corners on a picture, clockwise from the top left one.
    pub fn corners(&self, picture: egui::Rect) -> [egui::Pos2; 4] {
        let (center, half) = self.on(picture);
        [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
            .map(|(x, y)| center + self.turned(egui::vec2(x * half.x, y * half.y)))
    }
}

/// One thing a person does to where something stands.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Change {
    /// By fractions of the canvas.
    Move(f32, f32),
    /// Times its size, about its middle.
    Scale(f32),
    /// To this many degrees.
    Turn(f32),
    /// To this box, where the item has a frame of its own.
    Frame(Place),
    /// To this much, 0 to 1.
    Opacity(f32),
}

/// The smallest side of a frame a handle leaves.
const LEAST: f32 = 0.02;

impl<'a> Scene<'a> {
    pub fn find(&self, id: &str) -> Option<(TrackKind, &'a Item)> {
        let (t, i) = self.project.find(id)?;
        let track = &self.project.tracks[t];
        Some((track.kind, &track.items[i]))
    }

    /// Every change of the item goes into a keyframe.
    pub fn keyed(&self, item: &Item) -> bool {
        self.keyed.contains(&item.id) || item.motion.as_ref().is_some_and(|m| m.keys.len() > 1)
    }

    /// The playhead in the item's own time.
    pub fn local(&self, item: &Item) -> f64 {
        (self.playhead - item.start).clamp(0.0, item.duration)
    }

    fn canvas(&self) -> (f32, f32) {
        let canvas = &self.project.canvas;
        (canvas.width as f32, canvas.height as f32)
    }

    /// The box of an item before its motion.
    fn base(&self, kind: TrackKind, item: &Item) -> Option<Rect> {
        let whole = |frame: Option<Rect>| frame.unwrap_or(Rect::FULL);
        match &item.body {
            ItemBody::Clip(clip) if kind == TrackKind::Main => Some(self.picture_of(item, clip)),
            ItemBody::Clip(clip) => Some(whole(clip.frame)),
            ItemBody::Shape(shape) => Some(whole(shape.frame)),
            ItemBody::Adjust(all) => all.frame,
            ItemBody::Text(_) => text::with_typography(self.project, self.dir, |fonts| {
                let size = (self.size[0], self.size[1]);
                fonts.graphics.text_box(&self.project.canvas, item, size)
            }),
            ItemBody::Caption(_) => None,
        }
    }

    /// The part of the canvas the main clip's picture covers: all of it, or less between bars.
    fn picture_of(&self, item: &Item, clip: &Clip) -> Rect {
        let asset = self.project.asset(&clip.asset);
        let Some(asset) = asset.filter(|asset| asset.width > 0 && asset.height > 0) else {
            return Rect::FULL;
        };
        if clip.fit == Fit::Cover {
            return Rect::FULL;
        }
        let canvas = &self.project.canvas;
        let shown = render::canvas_rect(
            clip,
            (asset.width, asset.height),
            (canvas.width, canvas.height),
            self.local(item),
            item.duration,
            clip.crop.unwrap_or(Rect::FULL),
        );
        let side = |from: f32, len: f32| {
            let (a, b) = (from.clamp(0.0, 1.0), (from + len).clamp(0.0, 1.0));
            (a, b - a)
        };
        let ((x, w), (y, h)) = (side(shown.x, shown.w), side(shown.y, shown.h));
        if w <= 0.0 || h <= 0.0 {
            return Rect::FULL;
        }
        Rect { x, y, w, h }
    }

    /// Where the item stands at the playhead, its way in and out aside.
    pub fn place(&self, kind: TrackKind, item: &Item) -> Option<Place> {
        let base = self.base(kind, item)?;
        let (cw, ch) = self.canvas();
        let (x, y, w, h) = (base.x * cw, base.y * ch, base.w * cw, base.h * ch);
        let (motion, pose) = match (&item.motion, &item.body) {
            // An adjustment uses only the opacity of its keys.
            (Some(motion), body) if !matches!(body, ItemBody::Adjust(_)) => {
                (motion.clone(), pose_at(item, self.local(item)))
            }
            _ => (Motion::default(), Key::default().into()),
        };
        let pivot = if motion.canvas_origin {
            egui::vec2(motion.origin.x * cw - x, motion.origin.y * ch - y)
        } else {
            egui::vec2(motion.origin.x * w, motion.origin.y * h)
        };
        let scale = egui::vec2(pose.scale * pose.scale_x, pose.scale);
        let turn = egui::emath::Rot2::from_angle(pose.rotate.to_radians());
        let from_pivot = turn * ((egui::vec2(w, h) / 2.0 - pivot) * scale);
        let center = egui::vec2(x + pose.x * cw, y + pose.y * ch) + pivot + from_pivot;
        Some(Place {
            center: Point::new(center.x / cw, center.y / ch),
            width: base.w * scale.x,
            height: base.h * scale.y,
            rotate: pose.rotate,
        })
    }

    /// How large the item is, for a slider: 1 fills the canvas, and for a title its letters'
    /// height in fractions of the canvas.
    pub fn scale(&self, kind: TrackKind, item: &Item) -> f32 {
        let pose = pose_at(item, self.local(item));
        let base = match &item.body {
            ItemBody::Text(text) => self.letters(kind, item, text),
            _ if kind == TrackKind::Main => 1.0,
            _ => self.base(kind, item).map_or(1.0, |base| base.w.max(base.h)),
        };
        base * pose.scale
    }

    /// How high the letters of a title are. Words that VeeCut fits into the picture by itself are
    /// smaller than they are allowed to be.
    pub fn letters(&self, kind: TrackKind, item: &Item, text: &Text) -> f32 {
        const SMALL: f32 = 0.03;
        let size = Graphics::text_size(text, &self.project.canvas);
        if !fits_itself(text) {
            return size;
        }
        // Their one line gets as much wider as it gets higher.
        let mut small = item.clone();
        if let ItemBody::Text(text) = &mut small.body {
            text.style.size = Some(SMALL);
        }
        let width = |item: &Item| self.base(kind, item).map(|base| base.w);
        match (width(item), width(&small)) {
            (Some(width), Some(small)) if small > 0.0 => (SMALL * width / small).min(size),
            _ => size,
        }
    }

    pub fn opacity(&self, item: &Item) -> f32 {
        let pose = pose_at(item, self.local(item));
        item.clip().map_or(1.0, |clip| clip.opacity) * pose.opacity
    }

    /// The item after `change`.
    pub fn changed(&self, kind: TrackKind, item: &Item, change: Change) -> Item {
        let mut next = item.clone();
        let keyed = self.keyed(item);
        let framed = matches!(
            (&item.body, kind),
            (ItemBody::Clip(_), TrackKind::Overlay) | (ItemBody::Shape(_) | ItemBody::Adjust(_), _)
        );
        match change {
            Change::Move(dx, dy) => self.shift(kind, &mut next, dx, dy),
            Change::Scale(by) => {
                if framed && !keyed {
                    if let Some(base) = self.base(kind, item) {
                        let by = by.max(LEAST / base.w.min(base.h).max(1e-6));
                        set_frame(&mut next, scaled(base, by, by));
                    }
                } else if let (ItemBody::Text(text), false) = (&mut next.body, keyed)
                    && text.preset != TextPreset::Meter
                {
                    let size = self.letters(kind, item, text);
                    text.style.size = Some((size * by).clamp(0.008, 0.6));
                } else {
                    self.pose(&mut next, |key| {
                        key.scale = (key.scale * by).clamp(0.02, 16.0);
                    });
                }
                self.keep_middle(kind, item, &mut next);
            }
            Change::Turn(degrees) => {
                self.pose(&mut next, |key| key.rotate = degrees);
                self.keep_middle(kind, item, &mut next);
            }
            Change::Frame(to) => {
                if let (Some(base), Some(now)) = (self.base(kind, item), self.place(kind, item)) {
                    let (w, h) = (to.width / now.width, to.height / now.height);
                    set_frame(&mut next, scaled(base, w.max(1e-3), h.max(1e-3)));
                    if let Some(now) = self.place(kind, &next) {
                        let (dx, dy) = (to.center.x - now.center.x, to.center.y - now.center.y);
                        self.shift(kind, &mut next, dx, dy);
                    }
                }
            }
            Change::Opacity(to) => {
                if let (Some(clip), false) = (next.clip_mut(), keyed) {
                    clip.opacity = to;
                } else {
                    self.pose(&mut next, |key| key.opacity = to);
                }
            }
        }
        next
    }

    fn shift(&self, kind: TrackKind, item: &mut Item, dx: f32, dy: f32) {
        // The pivot of a pose moves along with the item only when it is the item's own middle.
        let odd = item
            .motion
            .as_ref()
            .is_some_and(|m| m.canvas_origin || m.origin != Point::CENTER);
        let main = kind == TrackKind::Main;
        if (self.keyed(item) || odd || main) && !matches!(item.body, ItemBody::Adjust(_)) {
            self.pose(item, |key| {
                key.x += dx;
                key.y += dy;
            });
        } else if matches!(item.body, ItemBody::Text(_)) {
            if let Some(at) = text_position(self.project, self.dir, item, self.size)
                && let ItemBody::Text(text) = &mut item.body
            {
                text.position = Some(Point::new(at.x + dx, at.y + dy));
            }
        } else if let Some(base) = self.base(kind, item) {
            set_frame(
                item,
                Rect {
                    x: base.x + dx,
                    y: base.y + dy,
                    ..base
                },
            );
        }
    }

    /// Scaling and turning go about the middle, whatever the pivot of the item's motion is.
    fn keep_middle(&self, kind: TrackKind, was: &Item, item: &mut Item) {
        let pivoted = item
            .motion
            .as_ref()
            .is_some_and(|m| m.canvas_origin || m.origin != Point::CENTER);
        if pivoted && let (Some(was), Some(now)) = (self.place(kind, was), self.place(kind, item)) {
            let (dx, dy) = (was.center.x - now.center.x, was.center.y - now.center.y);
            self.shift(kind, item, dx, dy);
        }
    }

    /// Changes the pose of an item: its keyframe at the playhead, or the one pose it has without
    /// keyframes. A pose that does nothing goes.
    pub fn pose(&self, item: &mut Item, change: impl FnOnce(&mut Key)) {
        if self.keyed(item) {
            let fps = self.project.canvas.fps;
            let here = keys::at_playhead(item.motion.as_ref(), item, self.playhead, fps);
            let mut motion = item.motion.take().unwrap_or_default();
            let index = here.unwrap_or_else(|| {
                item.motion = Some(motion.clone());
                keys::insert(item, &mut motion, self.local(item))
            });
            change(&mut motion.keys[index]);
            item.motion = Some(motion);
        } else {
            let mut motion = item.motion.take().unwrap_or_default();
            if motion.keys.is_empty() {
                motion.keys.push(Key::default());
            }
            change(&mut motion.keys[0]);
            let same = Key {
                t: motion.keys[0].t,
                ease: motion.keys[0].ease,
                ..Key::default()
            };
            item.motion = (motion.keys[0] != same).then_some(motion);
        }
        keep_animation(item);
    }
}

/// Text with a pose comes and goes by its animation only when it says how long that takes.
pub(super) fn keep_animation(item: &mut Item) {
    if item.motion.is_some()
        && let ItemBody::Text(text) = &mut item.body
        && [text.anim_in, text.anim_out] != [Anim::None; 2]
    {
        text.anim_secs.get_or_insert(moves::TEXT_SECONDS);
    }
}

fn set_frame(item: &mut Item, frame: Rect) {
    match &mut item.body {
        ItemBody::Clip(clip) => clip.frame = Some(frame),
        ItemBody::Shape(shape) => shape.frame = Some(frame),
        ItemBody::Adjust(all) => all.frame = Some(frame),
        ItemBody::Text(_) | ItemBody::Caption(_) => {}
    }
}

/// Words behind a person fill the width of the picture until somebody gives them a size.
pub(super) fn fits_itself(text: &Text) -> bool {
    text.preset == TextPreset::Mega && text.style.size.is_none()
}

/// `rect` times `w` and `h`, about its middle.
fn scaled(rect: Rect, w: f32, h: f32) -> Rect {
    let (new_w, new_h) = (rect.w * w, rect.h * h);
    Rect {
        x: rect.x + (rect.w - new_w) / 2.0,
        y: rect.y + (rect.h - new_h) / 2.0,
        w: new_w,
        h: new_h,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use veecut_engine::ops;

    /// A picture of 1600 x 900 on every kind of track, with a title and a shape.
    pub(crate) fn project() -> Project {
        let mut p = Project::new("Place", VideoKind::default(), Canvas::vertical());
        p.assets.push(Asset {
            id: "photo".into(),
            path: "photo.png".into(),
            kind: AssetKind::Image,
            role: AssetRole::Source,
            duration: 0.0,
            width: 1600,
            height: 900,
            fps: 0.0,
            has_audio: false,
        });
        let mut pip = Clip::new("photo", 0.0);
        pip.frame = Some(Rect {
            x: 0.5,
            y: 0.1,
            w: 0.4,
            h: 0.2,
        });
        let title = Text {
            text: "Hello".into(),
            preset: TextPreset::Title,
            anim_in: Anim::Fade,
            ..Default::default()
        };
        let shape = Shape {
            kind: ShapeKind::Rect,
            frame: None,
            fill: Some(Fill::Color(Color::WHITE)),
            stroke: None,
            radius: 0.0,
            anim: None,
        };
        for (kind, id, body) in [
            (
                TrackKind::Main,
                "base",
                ItemBody::Clip(Clip::new("photo", 0.0)),
            ),
            (TrackKind::Overlay, "pip", ItemBody::Clip(pip)),
            (TrackKind::Overlay, "shape", ItemBody::Shape(shape)),
            (TrackKind::Text, "title", ItemBody::Text(title)),
        ] {
            let track = p.tracks.iter_mut().find(|track| track.kind == kind);
            track.unwrap().items.push(Item::new(id, 0.0, 6.0, body));
        }
        p.validate().unwrap();
        p
    }

    pub(crate) fn scene<'a>(
        project: &'a Project,
        keyed: &'a HashSet<String>,
        at: f64,
    ) -> Scene<'a> {
        Scene {
            project,
            dir: Path::new("."),
            playhead: at,
            size: [270, 480],
            keyed,
        }
    }

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 2e-3
    }

    /// Makes `changes` one after another, each a valid op, and says where the item then stands.
    fn after(id: &str, keyed: bool, at: f64, changes: &[Change]) -> (Item, Place, Place) {
        let mut project = project();
        let keyed = keyed.then(|| id.to_owned()).into_iter().collect();
        let start = {
            let scene = scene(&project, &keyed, at);
            let (kind, item) = scene.find(id).unwrap();
            scene.place(kind, item).unwrap()
        };
        for change in changes {
            let op = {
                let scene = scene(&project, &keyed, at);
                let (kind, item) = scene.find(id).unwrap();
                patch_op(item, &scene.changed(kind, item, *change)).unwrap()
            };
            ops::apply(&mut project, &op).unwrap();
        }
        let scene = scene(&project, &keyed, at);
        let (kind, item) = scene.find(id).unwrap();
        (item.clone(), start, scene.place(kind, item).unwrap())
    }

    #[test]
    fn everything_moves_scales_and_turns_as_the_hand_does() {
        for id in ["base", "pip", "shape", "title"] {
            for keyed in [false, true] {
                let what = format!("{id}, keyed {keyed}");
                let moves = [
                    Change::Move(0.05, -0.1),
                    Change::Scale(0.5),
                    Change::Turn(30.0),
                    Change::Move(-0.02, 0.0),
                ];
                let (item, was, now) = after(id, keyed, 1.0, &moves);
                assert!(near(now.center.x, was.center.x + 0.03), "{what}: {now:?}");
                assert!(near(now.center.y, was.center.y - 0.1), "{what}: {now:?}");
                assert_eq!(now.rotate, 30.0, "{what}");
                // Letters are drawn to whole pixels, so their box is only about half as wide.
                let ratio = now.width / was.width;
                let slack = if id == "title" { 0.06 } else { 1e-3 };
                assert!((ratio - 0.5).abs() < slack, "{what}: {ratio}");
                let keys = item.motion.unwrap().keys;
                assert_eq!(keys.len(), 1, "{what}");
                assert_eq!(keys[0].t, if keyed { 1.0 } else { 0.0 }, "{what}");
            }
        }
    }

    #[test]
    fn a_pivot_elsewhere_does_not_throw_the_item_away() {
        let mut project = project();
        let clip = project.item_mut("pip").unwrap();
        clip.motion = Some(Motion {
            keys: vec![Key::default()],
            origin: Point::new(0.0, 1.0),
            canvas_origin: true,
        });
        let keyed = HashSet::new();
        let scene = scene(&project, &keyed, 0.0);
        let (kind, item) = scene.find("pip").unwrap();
        let was = scene.place(kind, item).unwrap();
        let mut next = scene.changed(kind, item, Change::Turn(45.0));
        next = scene.changed(kind, &next, Change::Scale(2.0));
        let now = scene.place(kind, &next).unwrap();
        assert!(near(now.center.x, was.center.x) && near(now.center.y, was.center.y));
        assert!(near(now.width, was.width * 2.0) && now.rotate == 45.0);
    }

    #[test]
    fn a_side_moves_alone_also_on_a_turned_frame() {
        let mut project = project();
        let keyed = HashSet::new();
        let turned = {
            let scene = scene(&project, &keyed, 0.0);
            let (kind, item) = scene.find("pip").unwrap();
            scene.changed(kind, item, Change::Turn(90.0))
        };
        *project.item_mut("pip").unwrap() = turned;
        let scene = scene(&project, &keyed, 0.0);
        let (kind, item) = scene.find("pip").unwrap();
        let was = scene.place(kind, item).unwrap();
        let to = Place {
            center: Point::new(was.center.x, was.center.y + 0.05),
            width: was.width * 1.5,
            ..was
        };
        let next = scene.changed(kind, item, Change::Frame(to));
        let now = scene.place(kind, &next).unwrap();
        assert!(near(now.center.x, to.center.x) && near(now.center.y, to.center.y));
        assert!(
            near(now.width, to.width) && near(now.height, was.height),
            "{now:?}"
        );
    }

    #[test]
    fn a_change_that_is_taken_back_leaves_nothing_behind() {
        let (item, _, _) = after("base", false, 0.0, &[Change::Turn(20.0), Change::Turn(0.0)]);
        assert_eq!(item.motion, None);
        // A title that is turned keeps coming in, now with its usual time written down.
        let (item, _, _) = after("title", false, 0.0, &[Change::Turn(20.0)]);
        let ItemBody::Text(text) = &item.body else {
            unreachable!()
        };
        assert_eq!(text.anim_secs, Some(moves::TEXT_SECONDS));
    }

    #[test]
    fn bars_beside_the_main_clip_are_not_part_of_it() {
        let mut project = project();
        let clip = project.item_mut("base").unwrap().clip_mut().unwrap();
        clip.fit = Fit::Contain;
        let keyed = HashSet::new();
        let scene = scene(&project, &keyed, 0.0);
        let (kind, item) = scene.find("base").unwrap();
        let place = scene.place(kind, item).unwrap();
        // 16:9 across a 9:16 canvas is 81/256 of its height.
        assert!(
            near(place.width, 1.0) && near(place.height, 81.0 / 256.0),
            "{place:?}"
        );
        assert!(near(place.center.y, 0.5));
    }
}
