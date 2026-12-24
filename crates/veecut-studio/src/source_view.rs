//! The footage of a clip as it was filmed, in place of the picture: to choose the part that
//! shows, or to click the colour of a green screen.
use std::sync::Arc;

use egui::{CursorIcon, Pos2, Stroke, StrokeKind, Vec2, vec2};
use veecut_engine::media;

use super::{
    super::{welcome::Job, *},
    on_screen,
};
use crate::{
    icons::Icon,
    inspector::{Scene, crop},
    kit,
};

/// The longer side of the picture that is read, in pixels.
const LARGE: u32 = 1280;
/// The least part of the file a crop leaves, as the engine asks.
const LEAST: f32 = 0.05;
const REACH: f32 = 14.0;

pub(in crate::app) struct SourceView {
    item: String,
    use_: Use,
    /// How the clip stood when the part and the picture were last worked out.
    stands: Stance,
    /// The file and the moment that `picture` is of or that is being read.
    moment: (PathBuf, i64),
    job: Option<Job<egui::ColorImage>>,
    picture: Option<(egui::TextureHandle, Arc<egui::ColorImage>)>,
    error: Option<String>,
}

enum Use {
    /// The part to show as the clip stands, turned and mirrored, and the shape it keeps.
    Crop {
        part: Rect,
        shape: Shape,
        held: Option<(Vec2, Pos2, Rect)>,
    },
    Color,
}

/// The shape a crop keeps.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Shape {
    Free,
    /// Fills the video, or the frame of a clip over it.
    Fill,
    Original,
    Aspect(u8, u8),
}

impl Shape {
    const ALL: [(Self, &'static str); 7] = [
        (Self::Free, "Free"),
        (Self::Fill, "Fill"),
        (Self::Original, "Original"),
        (Self::Aspect(9, 16), "9:16"),
        (Self::Aspect(16, 9), "16:9"),
        (Self::Aspect(4, 5), "4:5"),
        (Self::Aspect(1, 1), "1:1"),
    ];

    /// Its width over its height in fractions of the file.
    fn ratio(self, fill: f32, [width, height]: [f32; 2]) -> Option<f32> {
        match self {
            Self::Free => None,
            Self::Fill => Some(fill),
            Self::Original => Some(1.0),
            Self::Aspect(w, h) => Some(f32::from(w) / f32::from(h) * height / width),
        }
    }
}

/// How a clip stands: turned by quarters to the right, then mirrored.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Stance {
    turn: u8,
    flip_x: bool,
    flip_y: bool,
}

impl Stance {
    fn of(clip: &Clip) -> Self {
        Self {
            turn: clip.turn % 4,
            flip_x: clip.flip_x,
            flip_y: clip.flip_y,
        }
    }

    fn turned(part: Rect, times: u8) -> Rect {
        (0..times % 4).fold(part, |part, _| Rect {
            x: 1.0 - part.y - part.h,
            y: part.x,
            w: part.h,
            h: part.w,
        })
    }

    fn mirrored(self, part: Rect) -> Rect {
        Rect {
            x: if self.flip_x {
                1.0 - part.x - part.w
            } else {
                part.x
            },
            y: if self.flip_y {
                1.0 - part.y - part.h
            } else {
                part.y
            },
            ..part
        }
    }

    /// Where a part of the file stands on the picture.
    fn seen(self, part: Rect) -> Rect {
        self.mirrored(Self::turned(part, self.turn))
    }

    /// The part of the file that stands there.
    fn filmed(self, part: Rect) -> Rect {
        Self::turned(self.mirrored(part), 4 - self.turn)
    }

    /// [`crop::fill_ratio`] of the picture as it stands.
    fn fill(self, project: &Project, kind: TrackKind, clip: &Clip) -> f32 {
        let fill = crop::fill_ratio(project, kind, clip);
        if self.turn % 2 == 1 { 1.0 / fill } else { fill }
    }
}

/// `part` after its corner or side `pull`, in directions of -1, 0 and 1, went `by`, in fractions.
/// No direction moves all of it. With a `ratio` it keeps that shape.
fn pulled(part: Rect, pull: Vec2, by: Vec2, ratio: Option<f32>) -> Rect {
    if pull == Vec2::ZERO {
        return Rect {
            x: (part.x + by.x).clamp(0.0, 1.0 - part.w),
            y: (part.y + by.y).clamp(0.0, 1.0 - part.h),
            ..part
        };
    }
    // How long a side may get: up to the edge, or both ways alike when it grows about its middle.
    let room = |from: f32, long: f32, pull: f32| {
        if pull > 0.0 {
            1.0 - from
        } else if pull < 0.0 {
            from + long
        } else {
            let middle = from + long / 2.0;
            2.0 * middle.min(1.0 - middle)
        }
    };
    let (room_x, room_y) = (room(part.x, part.w, pull.x), room(part.y, part.h, pull.y));
    let (mut w, mut h) = (part.w + pull.x * by.x, part.h + pull.y * by.y);
    if let Some(ratio) = ratio {
        w = if pull.y == 0.0 {
            w
        } else if pull.x == 0.0 {
            h * ratio
        } else {
            w.max(h * ratio)
        };
        w = w
            .min(room_x.min(room_y * ratio))
            .max(LEAST.max(LEAST * ratio));
        h = w / ratio;
    } else {
        w = w.min(room_x).max(LEAST);
        h = h.min(room_y).max(LEAST);
    }
    let place = |from: f32, was: f32, now: f32, pull: f32| {
        if pull > 0.0 {
            from
        } else if pull < 0.0 {
            from + was - now
        } else {
            from + (was - now) / 2.0
        }
    };
    Rect {
        x: place(part.x, part.w, w, pull.x).clamp(0.0, (1.0 - w).max(0.0)),
        y: place(part.y, part.h, h, pull.y).clamp(0.0, (1.0 - h).max(0.0)),
        w,
        h,
    }
}

/// The largest part of a shape, about the middle of `part` as far as the file goes.
fn largest(part: Rect, ratio: f32) -> Rect {
    let (w, h) = (ratio.min(1.0), (1.0 / ratio).min(1.0));
    let middle = crop::center(part);
    Rect {
        x: (middle.x - w / 2.0).clamp(0.0, 1.0 - w),
        y: (middle.y - h / 2.0).clamp(0.0, 1.0 - h),
        w,
        h,
    }
}

/// The colour around a place, so that one noisy pixel does not decide.
fn color_at(image: &egui::ColorImage, x: f32, y: f32) -> egui::Color32 {
    let [w, h] = image.size;
    let at = |part: f32, long: usize| ((part * long as f32) as usize).min(long - 1);
    let (cx, cy) = (at(x, w), at(y, h));
    let near = |at: usize, long: usize| at.saturating_sub(2)..(at + 3).min(long);
    let (mut sum, mut count) = ([0_u32; 3], 0);
    for y in near(cy, h) {
        for x in near(cx, w) {
            let pixel = image.pixels[y * w + x];
            for (sum, value) in sum.iter_mut().zip([pixel.r(), pixel.g(), pixel.b()]) {
                *sum += u32::from(value);
            }
            count += 1;
        }
    }
    let [r, g, b] = sum.map(|sum| (sum / count) as u8);
    egui::Color32::from_rgb(r, g, b)
}

impl SourceView {
    pub(in crate::app) fn crop(scene: &Scene, id: &str) -> Option<Self> {
        let (kind, item) = scene.find(id)?;
        let clip = item.clip()?;
        let part = crop::window(scene.project, kind, clip);
        let shape = if clip.fit == Fit::Cover {
            Shape::Fill
        } else {
            Shape::Free
        };
        let stands = Stance::of(clip);
        let use_ = Use::Crop {
            part: stands.seen(part),
            shape,
            held: None,
        };
        let mut view = Self::new(id, use_);
        view.stands = stands;
        Some(view)
    }

    /// Pick the colour of a green screen.
    pub(in crate::app) fn color(id: &str) -> Self {
        Self::new(id, Use::Color)
    }

    fn new(id: &str, use_: Use) -> Self {
        Self {
            item: id.to_owned(),
            use_,
            stands: Stance::default(),
            moment: (PathBuf::new(), -1),
            job: None,
            picture: None,
            error: None,
        }
    }

    pub(in crate::app) fn is_of(&self, selection: &HashSet<String>) -> bool {
        selection.len() == 1 && selection.contains(&self.item)
    }

    /// The picture on screen is the one at the playhead.
    pub(in crate::app) fn ready(&self) -> bool {
        self.job.is_none() && (self.picture.is_some() || self.error.is_some())
    }

    /// Goes along when the clip is turned or mirrored while its footage is looked at.
    fn follow(&mut self, clip: &Clip) {
        let stands = Stance::of(clip);
        if stands == self.stands {
            return;
        }
        if let Use::Crop { part, held, .. } = &mut self.use_ {
            *part = stands.seen(self.stands.filmed(*part));
            *held = None;
        }
        if stands.turn != self.stands.turn {
            self.moment = (PathBuf::new(), -1);
        }
        self.stands = stands;
    }

    /// Reads the frame at the playhead on a worker, one at a time.
    fn read(&mut self, ctx: &egui::Context, scene: &Scene, item: &Item, clip: &Clip) {
        if let Some(done) = self.job.as_mut().and_then(Job::finished) {
            self.job = None;
            match done {
                Ok(image) => {
                    let image = Arc::new(image);
                    let options = egui::TextureOptions::LINEAR;
                    let texture = ctx.load_texture("footage", image.clone(), options);
                    self.picture = Some((texture, image));
                    self.error = None;
                }
                Err(error) => self.error = Some(error),
            }
        }
        let Some(asset) = scene.project.asset(&clip.asset) else {
            return;
        };
        let path = scene.project.asset_path(scene.dir, asset);
        let still = asset.kind == AssetKind::Image;
        let at = clip.src_in + scene.local(item).min(item.duration - 1e-3) * clip.speed;
        let moment = (path, if still { 0 } else { (at * 1000.0) as i64 });
        if self.moment == moment || self.job.is_some() {
            return;
        }
        self.moment.clone_from(&moment);
        let turn = self.stands.turn;
        self.job = Some(Job::spawn(move |_| {
            let path = moment.0;
            let picture = if still {
                // As the renderer reads pictures.
                let picture = image::ImageReader::open(&path)?.with_guessed_format()?;
                let picture = picture.decode()?;
                if picture.width().max(picture.height()) > LARGE {
                    picture.thumbnail(LARGE, LARGE).to_rgba8()
                } else {
                    picture.to_rgba8()
                }
            } else {
                media::frame_rgba(&path, at, LARGE)?
            };
            let picture = match turn {
                1 => image::imageops::rotate90(&picture),
                2 => image::imageops::rotate180(&picture),
                3 => image::imageops::rotate270(&picture),
                _ => picture,
            };
            let size = [picture.width() as usize, picture.height() as usize];
            Ok(egui::ColorImage::from_rgba_unmultiplied(size, &picture))
        }));
    }

    /// Draws the footage in `area` and takes the pointer. The change once a colour was clicked;
    /// without any, the person is done here.
    pub(in crate::app) fn show(
        &mut self,
        ui: &mut egui::Ui,
        area: egui::Rect,
        scene: &Scene,
    ) -> Option<Vec<Op>> {
        let (kind, item) = scene.find(&self.item)?;
        let Some(clip) = item.clip() else {
            return Some(Vec::new());
        };
        self.follow(clip);
        let stands = self.stands;
        self.read(ui.ctx(), scene, item, clip);
        let Some((texture, image)) = &self.picture else {
            let words = self.error.as_deref().unwrap_or("Opening the footage");
            let place = egui::Rect::from_center_size(area.center(), vec2(area.width(), 60.0));
            ui.place(place, |ui: &mut egui::Ui| {
                ui.vertical_centered(|ui| {
                    if self.error.is_none() {
                        theme::busy(ui);
                    }
                    ui.weak(words);
                })
                .response
            });
            return None;
        };
        let size = texture.size_vec2();
        let room = area.shrink(12.0);
        let scale = (room.width() / size.x).min(room.height() / size.y);
        let picture = egui::Rect::from_center_size(room.center(), size * scale);
        let side = |flip: bool| if flip { (1.0, 0.0) } else { (0.0, 1.0) };
        let ((x0, x1), (y0, y1)) = (side(clip.flip_x), side(clip.flip_y));
        let uv = egui::Rect {
            min: egui::pos2(x0, y0),
            max: egui::pos2(x1, y1),
        };
        ui.painter()
            .image(texture.id(), picture, uv, theme::IMAGE_TINT);
        let sense = egui::Sense::CLICK | egui::Sense::DRAG;
        let response = ui.interact(area, ui.scope_id().with("footage"), sense);
        let name = match self.use_ {
            Use::Crop { .. } => "Crop the footage",
            Use::Color => "Pick a color",
        };
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, name));
        let pointer = response.interact_pointer_pos().or(response.hover_pos());
        match &mut self.use_ {
            Use::Color => {
                let at = pointer.filter(|at| picture.contains(*at))?;
                let within = (at - picture.min) / picture.size();
                let seen = |part: f32, flip: bool| if flip { 1.0 - part } else { part };
                let (x, y) = (seen(within.x, clip.flip_x), seen(within.y, clip.flip_y));
                let color = color_at(image, x, y);
                ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
                let glass = at + vec2(30.0, -30.0);
                let glass = area.shrink(24.0).clamp(glass);
                ui.painter()
                    .circle(glass, 20.0, color, Stroke::new(3.0, egui::Color32::WHITE));
                ui.painter()
                    .circle_stroke(glass, 22.0, Stroke::new(1.0, theme::IMAGE_BADGE));
                if !response.clicked() {
                    return None;
                }
                let mut next = item.clone();
                let key = next.clip_mut()?.key.get_or_insert_default();
                key.color = Color::rgb(color.r(), color.g(), color.b());
                Some(inspector::patch_op(item, &next).into_iter().collect())
            }
            Use::Crop { part, shape, held } => {
                let fill = stands.fill(scene.project, kind, clip);
                let ratio = shape.ratio(fill, [size.x, size.y]);
                let on = |part: Rect| on_screen(picture, part);
                let knobs = |part: Rect| {
                    let rect = on(part);
                    let ways = [-1.0, 0.0, 1.0];
                    let all = ways.into_iter().flat_map(move |x| ways.map(|y| vec2(x, y)));
                    all.filter(|way| *way != Vec2::ZERO)
                        .map(move |way| (way, rect.center() + way * rect.size() / 2.0))
                };
                let take = |at: Pos2| {
                    let near = knobs(*part).map(|(way, knob)| (way, knob.distance(at)));
                    let near = near
                        .filter(|(_, far)| *far <= REACH)
                        .min_by(|a, b| a.1.total_cmp(&b.1));
                    near.map(|(way, _)| way)
                        .or(on(*part).contains(at).then_some(Vec2::ZERO))
                };
                let over = held.map(|(way, ..)| way).or(pointer.and_then(take));
                let (pressed, down) = ui.input(|input| {
                    (
                        input.pointer.primary_pressed(),
                        input.pointer.primary_down(),
                    )
                });
                if pressed
                    && response.contains_pointer()
                    && let (Some(at), Some(way)) = (pointer, over)
                {
                    *held = Some((way, at, *part));
                }
                if let (Some((way, from, was)), Some(at)) = (*held, pointer) {
                    *part = pulled(was, way, (at - from) / picture.size(), ratio);
                }
                if !down {
                    *held = None;
                }
                if let Some(way) = over {
                    ui.ctx()
                        .set_cursor_icon(match (way.x != 0.0, way.y != 0.0) {
                            (false, false) => CursorIcon::Move,
                            (true, false) => CursorIcon::ResizeHorizontal,
                            (false, true) => CursorIcon::ResizeVertical,
                            _ if way.x == way.y => CursorIcon::ResizeNwSe,
                            _ => CursorIcon::ResizeNeSw,
                        });
                }
                draw(ui, picture, on(*part), held.is_some(), knobs(*part));
                None
            }
        }
    }

    /// The row under the footage.
    pub(in crate::app) fn bar(
        &mut self,
        ui: &mut egui::Ui,
        row: egui::Rect,
        scene: &Scene,
    ) -> Option<Vec<Op>> {
        let layout = egui::Layout::right_to_left(egui::Align::Center);
        let mut right = ui.new_child(egui::UiBuilder::new().max_rect(row).layout(layout));
        let (kind, item) = scene.find(&self.item)?;
        let clip = item.clip()?;
        let stands = self.stands;
        let Use::Crop { part, shape, .. } = &mut self.use_ else {
            let leave = right.add(kit::quiet("Cancel")).clicked();
            let mut words = row;
            words.max.x = right.min_rect().left() - 8.0;
            let hint = "Click the color to remove";
            kit::line(ui, words, hint, theme::TEXT, egui::Align::Center);
            return leave.then(Vec::new);
        };
        let done = right.add(kit::filled("Done")).clicked();
        let leave = right.add(kit::quiet("Cancel")).clicked();
        let layout = egui::Layout::left_to_right(egui::Align::Center);
        let mut left = ui.new_child(egui::UiBuilder::new().max_rect(row).layout(layout));
        let word = Shape::ALL.iter().find(|(known, _)| known == shape);
        let word = word.map_or("Free", |(_, word)| word);
        let button = left.add(egui::Button::new((word, Icon::CARET_DOWN.size(12.0))));
        button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Crop ratio"));
        let size = self
            .picture
            .as_ref()
            .map(|(texture, _)| texture.size_vec2());
        let size = size.map_or([1.0, 1.0], |size| [size.x, size.y]);
        let fill = stands.fill(scene.project, kind, clip);
        kit::menu(&button, |ui| {
            for (other, word) in Shape::ALL {
                if ui.selectable_label(other == *shape, word).clicked() {
                    *shape = other;
                    if let Some(ratio) = other.ratio(fill, size) {
                        *part = largest(*part, ratio);
                    }
                }
            }
        });
        let reset = kit::icon_button(Icon::ARROW_COUNTER_CLOCKWISE, "Reset");
        if left.add(reset).clicked() {
            *shape = Shape::Fill;
            *part = largest(Rect::FULL, fill);
        }
        if done {
            let next = crop::crop_to(scene.project, kind, item, stands.filmed(*part));
            return Some(inspector::patch_op(item, &next).into_iter().collect());
        }
        leave.then(Vec::new)
    }
}

fn draw(
    ui: &egui::Ui,
    picture: egui::Rect,
    part: egui::Rect,
    held: bool,
    knobs: impl Iterator<Item = (Vec2, Pos2)>,
) {
    let painter = ui.painter();
    let veil = egui::Color32::from_black_alpha(150);
    for outside in [
        egui::Rect::from_min_max(picture.min, egui::pos2(picture.right(), part.top())),
        egui::Rect::from_min_max(egui::pos2(picture.left(), part.bottom()), picture.max),
        egui::Rect::from_min_max(egui::pos2(picture.left(), part.top()), part.left_bottom()),
        egui::Rect::from_min_max(part.right_top(), egui::pos2(picture.right(), part.bottom())),
    ] {
        if outside.is_positive() {
            painter.rect_filled(outside, 0.0, veil);
        }
    }
    if held {
        // Thirds, to place what matters on.
        let line = Stroke::new(1.0, egui::Color32::from_white_alpha(110));
        for third in [1.0 / 3.0, 2.0 / 3.0] {
            painter.vline(egui::lerp(part.x_range(), third), part.y_range(), line);
            painter.hline(part.x_range(), egui::lerp(part.y_range(), third), line);
        }
    }
    painter.rect_stroke(
        part,
        0.0,
        Stroke::new(2.0, egui::Color32::WHITE),
        StrokeKind::Middle,
    );
    for (way, at) in knobs {
        // An angle at a corner, a bar on a side.
        let ink = Stroke::new(4.0, egui::Color32::WHITE);
        let along = 14.0_f32.min(part.width() / 4.0).min(part.height() / 4.0);
        if way.x != 0.0 && way.y != 0.0 {
            painter.line_segment([at, at - vec2(way.x * along, 0.0)], ink);
            painter.line_segment([at, at - vec2(0.0, way.y * along)], ink);
        } else {
            let along = vec2(way.y.abs(), way.x.abs()) * along * 0.7;
            painter.line_segment([at - along, at + along], ink);
        }
    }
}

impl Studio {
    fn scene(&self) -> Option<Scene<'_>> {
        let doc = self.document.as_ref()?;
        Some(Scene {
            project: &doc.project,
            dir: doc.dir(),
            playhead: self.playhead,
            size: self.still_size,
            keyed: &self.inspector.keyed,
        })
    }

    /// Shows the footage of the selected clip to crop it. False without one.
    pub(in crate::app) fn start_crop(&mut self, ctx: &egui::Context) -> bool {
        let view = self.selected_picture().and_then(|id| {
            let scene = self.scene()?;
            SourceView::crop(&scene, &id)
        });
        self.look_at_footage(ctx, view)
    }

    /// Shows the footage of the selected clip to click the colour of its green screen.
    pub(in crate::app) fn start_dropper(&mut self, ctx: &egui::Context) -> bool {
        let view = self.selected_picture().map(|id| SourceView::color(&id));
        self.look_at_footage(ctx, view)
    }

    fn look_at_footage(&mut self, ctx: &egui::Context, view: Option<SourceView>) -> bool {
        let Some(view) = view else { return false };
        self.apply(inspector::take_draft(ctx));
        if self.playback.playing {
            self.toggle_play(ctx);
        }
        self.ask.leave(ctx);
        // The frame under a playhead elsewhere is of another clip.
        let at = self.scene().and_then(|scene| {
            let (_, item) = scene.find(&view.item)?;
            let outside = !item.contains(self.playhead);
            outside.then_some(item.start)
        });
        if let Some(at) = at {
            self.seek(at);
        }
        self.picture.look_at(view);
        true
    }

    /// The one selected clip that has a picture and may be changed.
    pub(in crate::app) fn selected_picture(&self) -> Option<String> {
        let doc = self.document.as_ref()?;
        let mut ids = self.selection.iter();
        let (id, None) = (ids.next()?, ids.next()) else {
            return None;
        };
        let (t, i) = doc.project.find(id)?;
        let track = &doc.project.tracks[t];
        let asset = doc.project.asset(&track.items[i].clip()?.asset)?;
        let seen = track.kind.is_visual() && asset.kind != AssetKind::Audio;
        (seen && !track.locked && doc.locked.is_none()).then(|| id.clone())
    }

    /// The footage in place of the picture, while it is looked at.
    pub(in crate::app) fn footage(&mut self, ui: &mut egui::Ui, area: egui::Rect, row: egui::Rect) {
        let Some(mut view) = self.picture.source.take() else {
            return;
        };
        let stays = view.is_of(&self.selection) && !self.playback.playing;
        let decision = self.scene().filter(|_| stays).map(|scene| {
            let shown = view.show(ui, area, &scene);
            shown.or(view.bar(ui, row, &scene))
        });
        if let Some(None) = decision {
            self.picture.source = Some(view);
            return;
        }
        self.apply(decision.flatten().unwrap_or_default());
        self.invalidate_preview();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }

    fn close(a: Rect, b: Rect) -> bool {
        [a.x - b.x, a.y - b.y, a.w - b.w, a.h - b.h]
            .iter()
            .all(|d| d.abs() < 1e-4)
    }

    #[test]
    fn a_crop_stays_on_the_footage_and_keeps_its_shape() {
        let was = part(0.2, 0.2, 0.4, 0.4);
        let go = |pull, by, ratio| pulled(was, pull, by, ratio);
        // Moved past the edge it stops there and keeps its size.
        assert!(close(
            go(Vec2::ZERO, vec2(0.9, -0.9), None),
            part(0.6, 0.0, 0.4, 0.4)
        ));
        // One side alone.
        assert!(close(
            go(vec2(1.0, 0.0), vec2(0.1, 0.3), None),
            part(0.2, 0.2, 0.5, 0.4)
        ));
        assert!(close(
            go(vec2(-1.0, 0.0), vec2(-0.1, 0.0), None),
            part(0.1, 0.2, 0.5, 0.4)
        ));
        // A corner past the opposite one leaves the least there may be.
        let least = go(vec2(1.0, 1.0), vec2(-2.0, -2.0), None);
        assert!(close(least, part(0.2, 0.2, LEAST, LEAST)));
        // In a shape, the opposite corner holds and the edge of the footage stops it.
        for ratio in [0.5, 1.0, 3.0] {
            let start = largest(part(0.4, 0.4, 0.2, 0.2), ratio);
            for pull in [
                vec2(1.0, 1.0),
                vec2(-1.0, 1.0),
                vec2(1.0, -1.0),
                vec2(0.0, 1.0),
                vec2(-1.0, 0.0),
            ] {
                for by in [vec2(0.7, 0.4), vec2(-0.3, -0.2), vec2(-3.0, 3.0)] {
                    let now = pulled(start, pull, by, Some(ratio));
                    let what = format!("{ratio} {pull:?} {by:?}: {now:?}");
                    assert!((now.w / now.h - ratio).abs() < 1e-3, "{what}");
                    assert!(now.x >= 0.0 && now.y >= 0.0, "{what}");
                    assert!(now.x + now.w < 1.0001 && now.y + now.h < 1.0001, "{what}");
                    assert!(now.w >= LEAST - 1e-6 && now.h >= LEAST - 1e-6, "{what}");
                }
            }
        }
    }

    #[test]
    fn a_part_stands_where_the_turned_and_mirrored_picture_has_it() {
        // The top left corner of the file is at the top right after a quarter turn to the right.
        let corner = part(0.0, 0.0, 0.2, 0.1);
        let right = Stance {
            turn: 1,
            ..Stance::default()
        };
        assert!(close(right.seen(corner), part(0.9, 0.0, 0.1, 0.2)));
        let some = part(0.1, 0.25, 0.3, 0.6);
        for turn in 0..4 {
            for (flip_x, flip_y) in [(false, false), (true, false), (false, true), (true, true)] {
                let stands = Stance {
                    turn,
                    flip_x,
                    flip_y,
                };
                let back = stands.filmed(stands.seen(some));
                assert!(close(back, some), "{stands:?}: {back:?}");
            }
        }
    }

    #[test]
    fn the_picked_color_is_that_of_the_place_not_of_one_pixel() {
        let green = egui::Color32::from_rgb(20, 200, 40);
        let mut image = egui::ColorImage::filled([40, 20], green);
        image.pixels[10 * 40 + 20] = egui::Color32::WHITE;
        for pixel in image.pixels.iter_mut().step_by(40) {
            *pixel = egui::Color32::BLACK;
        }
        let near = color_at(&image, 0.5, 0.5);
        assert!(near.g() > 190 && near.r() < 40, "{near:?}");
        // At the very edge there are only pixels on one side.
        assert_eq!(color_at(&image, 1.0, 1.0), green);
    }
}
