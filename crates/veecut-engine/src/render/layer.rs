//! Overlay geometry and per-item compositing. Adjustment motion only uses opacity as effect mix.

use image::RgbaImage;
use tiny_skia::{
    BlendMode, Color, FillRule, FilterQuality, GradientStop, LinearGradient, Mask, Paint, Path,
    PathBuilder, PathSegment, Pattern, Pixmap, PixmapMut, PixmapRef, Point, RadialGradient, Rect,
    Shader, SpreadMode, Stroke, StrokeDash, Transform,
};

use crate::graphics::{Animated, Graphics, transformed_region};
use crate::project::{self, Blend, Fill, Fx, Item, MaskShape, Motion, Shape, ShapeKind, ShapeMask};

use super::fx;
use super::math::Pose;
use super::skin::Faces;

/// Mirrors an RGBA layer: `x` left and right, `y` top and bottom.
pub(super) fn flip(px: &mut [u8], w: usize, x: bool, y: bool) {
    let stride = w * 4;
    if x {
        fx::par_rows(px, stride, |_, band| {
            for row in band.chunks_exact_mut(stride) {
                row.as_chunks_mut::<4>().0.reverse();
            }
        });
    }
    if y {
        let h = px.len() / stride;
        let (top, bottom) = px.split_at_mut(h / 2 * stride);
        for (a, b) in top
            .chunks_exact_mut(stride)
            .zip(bottom.chunks_exact_mut(stride).rev())
        {
            a.swap_with_slice(b);
        }
    }
}

/// Turns the `w` x `h` RGBA layer `lying` a quarter to the right, or to the left, into `dest`.
pub(super) fn stand(lying: &[u8], (w, h): (usize, usize), right: bool, dest: &mut Vec<u8>) {
    dest.resize(w * h * 4, 0);
    let from = &lying.as_chunks::<4>().0[..w * h];
    fx::par_rows(dest, h * 4, |first, band| {
        let band = band.as_chunks_mut::<4>().0;
        // In tiles, since every step along a row here is a whole row there.
        for left in (0..h).step_by(32) {
            for (y, row) in band.chunks_exact_mut(h).enumerate() {
                let column = if right { first + y } else { w - 1 - first - y };
                for (x, px) in row.iter_mut().enumerate().skip(left).take(32) {
                    let line = if right { h - 1 - x } else { x };
                    *px = from[line * w + column];
                }
            }
        }
    });
}

/// Maps item-local pixels into the canvas, then applies the keyed pose around its pivot.
pub(crate) fn affine(
    (x, y, w, h): (f32, f32, f32, f32),
    (cw, ch): (u32, u32),
    motion: Option<&Motion>,
    pose: Pose,
) -> Transform {
    let origin = motion.map_or(project::Point::CENTER, |m| m.origin);
    let (ox, oy) = if motion.is_some_and(|m| m.canvas_origin) {
        (origin.x * cw as f32 - x, origin.y * ch as f32 - y)
    } else {
        (origin.x * w, origin.y * h)
    };
    let (sin, cos) = (pose.rotate % 360.0).to_radians().sin_cos();
    let sx = pose.scale * pose.scale_x;
    let sy = pose.scale;
    let (a, b, c, d) = (cos * sx, sin * sx, -sin * sy, cos * sy);
    Transform::from_row(
        a,
        b,
        c,
        d,
        x + pose.x * cw as f32 + (1.0 - a) * ox - c * oy,
        y + pose.y * ch as f32 + (1.0 - d) * oy - b * ox,
    )
}

fn blend_mode(blend: Blend) -> BlendMode {
    match blend {
        Blend::Normal => BlendMode::SourceOver,
        Blend::Multiply => BlendMode::Multiply,
        Blend::Screen => BlendMode::Screen,
        Blend::Add => BlendMode::Plus,
        Blend::Overlay => BlendMode::Overlay,
        Blend::Darken => BlendMode::Darken,
        Blend::Lighten => BlendMode::Lighten,
        Blend::ColorDodge => BlendMode::ColorDodge,
        Blend::ColorBurn => BlendMode::ColorBurn,
        Blend::HardLight => BlendMode::HardLight,
        Blend::SoftLight => BlendMode::SoftLight,
        Blend::Difference => BlendMode::Difference,
        Blend::Exclusion => BlendMode::Exclusion,
        Blend::Hue => BlendMode::Hue,
        Blend::Saturation => BlendMode::Saturation,
        Blend::Color => BlendMode::Color,
        Blend::Luminosity => BlendMode::Luminosity,
    }
}

pub(super) fn composite(
    target: &mut Pixmap,
    img: &RgbaImage,
    transform: Transform,
    opacity: f32,
    blend: Blend,
) {
    draw_image(&mut target.as_mut(), img, transform, opacity, blend);
}

/// [`composite`] on up to eight threads, each drawing its own rows of the frame.
fn composite_banded(
    target: &mut Pixmap,
    img: &RgbaImage,
    transform: Transform,
    opacity: f32,
    blend: Blend,
) {
    let w = target.width();
    fx::par_rows(target.data_mut(), w as usize * 4, |first, band| {
        let rows = (band.len() / (w as usize * 4)) as u32;
        if let Some(mut part) = PixmapMut::from_bytes(band, w, rows) {
            let moved = transform.post_translate(0.0, -(first as f32));
            draw_image(&mut part, img, moved, opacity, blend);
        }
    });
}

fn draw_image(
    target: &mut PixmapMut<'_>,
    img: &RgbaImage,
    transform: Transform,
    opacity: f32,
    blend: Blend,
) {
    if opacity <= 0.0 || !transform.is_finite() {
        return;
    }
    let (w, h) = img.dimensions();
    let Some(source) = PixmapRef::from_bytes(img.as_raw(), w, h) else {
        return;
    };
    let Some(rect) = Rect::from_xywh(0.0, 0.0, w as f32, h as f32) else {
        return;
    };
    let quality = if !transform.has_scale()
        && !transform.has_skew()
        && transform.tx.fract() == 0.0
        && transform.ty.fract() == 0.0
    {
        FilterQuality::Nearest
    } else {
        FilterQuality::Bilinear
    };
    let paint = Paint {
        shader: Pattern::new(
            source,
            SpreadMode::Pad,
            quality,
            opacity,
            Transform::identity(),
        ),
        blend_mode: blend_mode(blend),
        ..Paint::default()
    };
    target.fill_rect(rect, &paint, transform, None);
}

/// Resize a scratch view without reallocating its backing storage when different layers share it.
pub(super) fn prepare(img: &mut RgbaImage, w: u32, h: u32) {
    if img.dimensions() != (w, h) {
        let mut pixels = std::mem::take(img).into_raw();
        pixels.resize(w as usize * h as usize * 4, 0);
        *img = RgbaImage::from_raw(w, h, pixels).expect("buffer size matches layer");
    }
}

fn effects(img: &mut RgbaImage, item: &Item, canvas_h: u32, t: f64, fps: f64, faces: &Faces) {
    for effect in &item.effects {
        if effect.fx == Fx::SmoothSkin {
            fx::smooth_skin(img, effect.amount, faces);
        } else if img.height() == canvas_h {
            fx::apply_effect(img, effect, t, fps, &item.id);
        } else {
            fx::apply_effect_at_height(img, canvas_h, effect, t, fps, &item.id);
        }
    }
}

pub(super) fn effects_on_premultiplied(
    img: &mut RgbaImage,
    item: &Item,
    canvas_h: u32,
    t: f64,
    fps: f64,
) {
    if item.effects.iter().any(|e| e.amount > 0.0) {
        let w = img.width() as usize;
        fx::unpremultiply(img, w);
        effects(img, item, canvas_h, t, fps, &Faces::default());
        fx::premultiply(img, w);
    }
}

/// Where and how a clip's finished layer goes onto the frame.
pub(super) struct Placed {
    /// Layer pixels to canvas pixels.
    pub transform: Transform,
    pub opacity: f32,
    /// The part of the layer shown from the left, 0 to 1.
    pub reveal: f32,
    /// Corner radius in layer pixels.
    pub radius: f32,
    /// The canvas height the layer's effects are sized for, in layer pixels.
    pub canvas_h: u32,
    /// Composite in parallel row bands. Off for what older projects draw, whose pixels stay.
    pub banded: bool,
    /// The faces on the layer, for the effect that looks for them.
    pub faces: Faces,
}

/// Runs the item's effects on the layer, shapes its edge and composites it.
pub(super) fn draw_clip(
    target: &mut Pixmap,
    item: &Item,
    img: &mut RgbaImage,
    placed: Placed,
    alpha: bool,
    t: f64,
    fps: f64,
) {
    let (w, h) = img.dimensions();
    let Placed {
        transform,
        opacity,
        reveal,
        radius,
        canvas_h,
        banded,
        faces,
    } = placed;
    if !transform.is_finite() {
        return;
    }
    let has_effects = item.effects.iter().any(|e| e.amount > 0.0);
    effects(img, item, canvas_h, t, fps, &faces);
    let r = radius.clamp(0.0, w.min(h) as f32 * 0.5);
    let full = transform.is_identity() && (w, h) == (target.width(), target.height());
    if full && !alpha && r < 0.5 && reveal >= 1.0 && opacity >= 1.0 && item.blend == Blend::Normal {
        // An opaque picture stays opaque in every effect, so it only has to be copied.
        target.data_mut().copy_from_slice(img);
        return;
    }
    if r >= 0.5 || reveal < 1.0 {
        let stride = w as usize * 4;
        let edge = reveal * w as f32;
        fx::par_rows(img, stride, |first, band| {
            for (i, row) in band.chunks_exact_mut(stride).enumerate() {
                let y = (first + i) as u32;
                for (x, p) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    let wipe = (edge - x as f32).clamp(0.0, 1.0);
                    let corner = if r >= 0.5 {
                        super::compose::corner_coverage(x as u32, y, w, h, r)
                    } else {
                        1.0
                    };
                    p[3] = (p[3] as f32 * wipe * corner).round() as u8;
                    fx::premultiply_pixel(p);
                }
            }
        });
    } else if alpha || has_effects {
        fx::premultiply(img, w as usize);
    }
    if banded {
        composite_banded(target, img, transform, opacity, item.blend);
    } else {
        composite(target, img, transform, opacity, item.blend);
    }
}

pub(super) fn draw_shape(
    target: &mut Pixmap,
    item: &Item,
    shape: &Shape,
    mut pose: Pose,
    anim: Option<Animated>,
    img: &mut RgbaImage,
    wipe: &mut Option<Mask>,
    t: f64,
    fps: f64,
    gfx: &mut Graphics,
) {
    if let Some(m) = anim {
        pose.opacity *= m.alpha;
        pose.reveal = pose.reveal.min(m.reveal);
    }
    if pose.opacity == 0.0 || pose.reveal == 0.0 {
        return;
    }
    let (cw, ch) = (target.width(), target.height());
    let frame = shape.frame.unwrap_or(project::Rect::FULL);
    let (x, y, w, h) = (
        frame.x * cw as f32,
        frame.y * ch as f32,
        frame.w * cw as f32,
        frame.h * ch as f32,
    );
    let mut transform = affine((x, y, w, h), (cw, ch), item.motion.as_ref(), pose);
    if let Some(m) = anim {
        transform = super::compose::animate(transform, (w, h), (cw, ch), m);
    }
    if !transform.is_finite() {
        return;
    }
    let Some(rect) = Rect::from_xywh(0.0, 0.0, w, h) else {
        return;
    };
    if gfx.targets.is_some() {
        let stroke = shape
            .stroke
            .filter(|s| s.color.a > 0)
            .map_or(0.0, |s| s.width * ch as f32);
        let fill = shape.fill.is_some_and(|fill| match fill {
            Fill::Color(color) => color.a > 0,
            Fill::Gradient { from, to, .. } => from.a > 0 || to.a > 0,
        });
        let local = if shape.kind == ShapeKind::Line {
            project::Rect {
                x: 0.0,
                y: (h - stroke) * 0.5,
                w: w * pose.reveal,
                h: stroke,
            }
        } else {
            project::Rect {
                x: -stroke * 0.5,
                y: -stroke * 0.5,
                w: w * pose.reveal + stroke,
                h: h + stroke,
            }
        };
        if (stroke > 0.0 || (fill && shape.kind != ShapeKind::Line))
            && let Some(frame) = transformed_region(local, transform)
        {
            gfx.record_target(item, frame, (cw, ch));
        }
    }
    let both = shape.kind != ShapeKind::Line && shape.fill.is_some() && shape.stroke.is_some();
    let grouped = item.effects.iter().any(|e| e.amount > 0.0)
        || (both && (item.blend != Blend::Normal || pose.opacity < 1.0));
    if !grouped {
        raster_shape(
            &mut target.as_mut(),
            shape,
            rect,
            transform,
            ch,
            pose.reveal,
            pose.opacity,
            item.blend,
            wipe,
        );
        return;
    }
    // ponytail: stage groups in one canvas buffer so spatial effects can extend past geometry;
    // bound the scratch to the expanded layer if grouped effects dominate render time.
    prepare(img, cw, ch);
    img.fill(0);
    let Some(mut raster) = PixmapMut::from_bytes(img, cw, ch) else {
        return;
    };
    raster_shape(
        &mut raster,
        shape,
        rect,
        transform,
        ch,
        pose.reveal,
        1.0,
        Blend::Normal,
        wipe,
    );
    effects_on_premultiplied(img, item, ch, t, fps);
    composite(target, img, Transform::identity(), pose.opacity, item.blend);
}

fn raster_shape(
    target: &mut PixmapMut<'_>,
    shape: &Shape,
    rect: Rect,
    transform: Transform,
    canvas_h: u32,
    reveal: f32,
    opacity: f32,
    blend: Blend,
    wipe: &mut Option<Mask>,
) {
    let (w, h) = (rect.width(), rect.height());
    let fill = shape.fill.filter(|_| shape.kind != ShapeKind::Line);
    let stroke = shape.stroke.filter(|s| s.width > 0.0);
    if fill.is_none() && stroke.is_none() {
        return;
    }
    let radius = (shape.radius * canvas_h as f32).min(w.min(h) * 0.5);
    let path = match shape.kind {
        ShapeKind::Rect if radius > 0.0 => rounded_rect(w, h, radius),
        ShapeKind::Rect => Some(PathBuilder::from_rect(rect)),
        ShapeKind::Ellipse => PathBuilder::from_oval(rect),
        ShapeKind::Line => {
            let mut path = PathBuilder::new();
            path.move_to(0.0, h * 0.5);
            path.line_to(w * reveal, h * 0.5);
            path.finish()
        }
        ShapeKind::Arrow => polygon(&arrow(w, h), radius),
        ShapeKind::Star => polygon(&star(w, h), radius),
        ShapeKind::Triangle => polygon(&[(w * 0.5, 0.0), (w, h), (0.0, h)], radius),
        ShapeKind::Heart => heart(w, h),
        ShapeKind::Bubble => bubble(w, h, radius),
        ShapeKind::Tick => polygon(&tick(w, h), radius),
    };
    let Some(path) = path else { return };
    let rule = FillRule::Winding;
    let mode = blend_mode(blend);
    if let Some(fill) = fill
        && let Some(shader) = fill_shader(fill, w, h, opacity)
    {
        let paint = Paint {
            shader,
            blend_mode: mode,
            ..Paint::default()
        };
        if reveal >= 1.0 {
            target.fill_path(&path, &paint, rule, transform, None);
        } else if let Some(bounds) = Rect::from_xywh(0.0, 0.0, w * reveal, h) {
            let (tw, th) = (target.width(), target.height());
            if wipe
                .as_ref()
                .is_none_or(|m| m.width() != tw || m.height() != th)
            {
                *wipe = Mask::new(tw, th);
            }
            if let Some(mask) = wipe.as_mut() {
                mask.clear();
                mask.fill_path(&PathBuilder::from_rect(bounds), rule, true, transform);
                target.fill_path(&path, &paint, rule, transform, Some(mask));
            }
        }
    }
    if let Some(stroke) = stroke {
        let dash = match shape.kind {
            ShapeKind::Line => None, // Its endpoint was already shortened above.
            _ if reveal >= 1.0 => None,
            _ => {
                let length = match shape.kind {
                    ShapeKind::Rect => 2.0 * (w + h) + (std::f32::consts::TAU - 8.0) * radius,
                    // Ramanujan's ellipse perimeter approximation. The gap never repeats.
                    ShapeKind::Ellipse => {
                        let axes = ((3.0 * w + h) * (w + 3.0 * h)).sqrt();
                        std::f32::consts::PI * 0.5 * (3.0 * (w + h) - axes)
                    }
                    _ => length(&path),
                };
                StrokeDash::new(vec![length * reveal, length * 2.0], 0.0)
            }
        };
        let style = Stroke {
            width: stroke.width * canvas_h as f32,
            dash,
            ..Stroke::default()
        };
        let paint = Paint {
            shader: Shader::SolidColor(color(stroke.color, opacity)),
            blend_mode: mode,
            ..Paint::default()
        };
        target.stroke_path(&path, &paint, &style, transform, None);
    }
}

fn rounded_rect(w: f32, h: f32, r: f32) -> Option<Path> {
    let k = r * (1.0 - 0.552_284_8); // Cubic approximation of a quarter circle.
    let mut p = PathBuilder::new();
    p.move_to(r, 0.0);
    p.line_to(w - r, 0.0);
    p.cubic_to(w - k, 0.0, w, k, w, r);
    p.line_to(w, h - r);
    p.cubic_to(w, h - k, w - k, h, w - r, h);
    p.line_to(r, h);
    p.cubic_to(k, h, 0.0, h - k, 0.0, h - r);
    p.line_to(0.0, r);
    p.cubic_to(0.0, k, k, 0.0, r, 0.0);
    p.close();
    p.finish()
}

/// A block arrow pointing right.
fn arrow(w: f32, h: f32) -> [(f32, f32); 7] {
    let neck = w - (w * 0.5).min(h * 0.75);
    let (top, bottom) = (h * 0.29, h * 0.71);
    [
        (0.0, top),
        (neck, top),
        (neck, 0.0),
        (w, h * 0.5),
        (neck, h),
        (neck, bottom),
        (0.0, bottom),
    ]
}

/// A five-pointed star that fills the box, one point up.
fn star(w: f32, h: f32) -> [(f32, f32); 10] {
    // The points of a unit star span -0.951..0.951 across and -1..0.809 down.
    std::array::from_fn(|i| {
        let angle = (i as f32 * 36.0 - 90.0).to_radians();
        let r = if i % 2 == 0 { 1.0 } else { 0.44 };
        (
            (angle.cos() * r / 0.951 + 1.0) * 0.5 * w,
            (angle.sin() * r + 1.0) / 1.809 * h,
        )
    })
}

/// A check mark as thick as a fifth of its box.
fn tick(w: f32, h: f32) -> [(f32, f32); 6] {
    [
        (0.0, 0.56),
        (0.14, 0.41),
        (0.37, 0.67),
        (0.86, 0.06),
        (1.0, 0.2),
        (0.38, 0.97),
    ]
    .map(|(x, y)| (x * w, y * h))
}

/// A closed polygon, its corners rounded by about `radius`.
fn polygon(points: &[(f32, f32)], radius: f32) -> Option<Path> {
    let mut path = PathBuilder::new();
    let n = points.len();
    for i in 0..n {
        let (at, before, after) = (points[i], points[(i + n - 1) % n], points[(i + 1) % n]);
        if radius <= 0.0 {
            match i {
                0 => path.move_to(at.0, at.1),
                _ => path.line_to(at.0, at.1),
            }
            continue;
        }
        // Start and end the corner this far down each side, never past its middle.
        let toward = |to: (f32, f32)| {
            let (dx, dy) = (to.0 - at.0, to.1 - at.1);
            let k = (radius / dx.hypot(dy).max(1e-3)).min(0.5);
            (at.0 + dx * k, at.1 + dy * k)
        };
        let (a, b) = (toward(before), toward(after));
        match i {
            0 => path.move_to(a.0, a.1),
            _ => path.line_to(a.0, a.1),
        }
        path.quad_to(at.0, at.1, b.0, b.1);
    }
    path.close();
    path.finish()
}

fn heart(w: f32, h: f32) -> Option<Path> {
    let mut p = PathBuilder::new();
    p.move_to(0.5 * w, h);
    let mut to = |a: (f32, f32), b: (f32, f32), c: (f32, f32)| {
        p.cubic_to(a.0 * w, a.1 * h, b.0 * w, b.1 * h, c.0 * w, c.1 * h);
    };
    to((0.22, 0.8), (0.0, 0.58), (0.0, 0.31));
    to((0.0, -0.06), (0.4, -0.1), (0.5, 0.2));
    to((0.6, -0.1), (1.0, -0.06), (1.0, 0.31));
    to((1.0, 0.58), (0.78, 0.8), (0.5, 1.0));
    p.close();
    p.finish()
}

/// A rounded speech bubble with its tail at the lower left.
fn bubble(w: f32, h: f32, radius: f32) -> Option<Path> {
    let body = h * 0.8;
    let r = if radius > 0.0 {
        radius
    } else {
        w.min(body) * 0.28
    }
    .min(w.min(body) * 0.5);
    let k = r * (1.0 - 0.552_284_8);
    let (left, right) = ((w * 0.2).max(r), (w * 0.4).max(r + w * 0.12));
    let mut p = PathBuilder::new();
    p.move_to(r, 0.0);
    p.line_to(w - r, 0.0);
    p.cubic_to(w - k, 0.0, w, k, w, r);
    p.line_to(w, body - r);
    p.cubic_to(w, body - k, w - k, body, w - r, body);
    p.line_to(right.min(w - r), body);
    p.line_to(w * 0.14, h);
    p.line_to(left.min(w - r), body);
    p.line_to(r, body);
    p.cubic_to(k, body, 0.0, body - k, 0.0, body - r);
    p.line_to(0.0, r);
    p.cubic_to(0.0, k, k, 0.0, r, 0.0);
    p.close();
    p.finish()
}

/// The length of a path, curves measured along eight straight pieces.
fn length(path: &Path) -> f32 {
    let (mut sum, mut at, mut start) = (0.0, Point::zero(), Point::zero());
    let mut run = |from: Point, points: &dyn Fn(f32) -> Point| {
        let mut last = from;
        for i in 1..=8 {
            let next = points(i as f32 / 8.0);
            sum += (next.x - last.x).hypot(next.y - last.y);
            last = next;
        }
        last
    };
    let mix =
        |a: Point, b: Point, t: f32| Point::from_xy(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t);
    for segment in path.segments() {
        at = match segment {
            PathSegment::MoveTo(p) => {
                start = p;
                p
            }
            PathSegment::LineTo(p) => run(at, &|t| mix(at, p, t)),
            PathSegment::QuadTo(c, p) => run(at, &|t| mix(mix(at, c, t), mix(c, p, t), t)),
            PathSegment::CubicTo(a, b, p) => run(at, &|t| {
                let (x, y, z) = (mix(at, a, t), mix(a, b, t), mix(b, p, t));
                mix(mix(x, y, t), mix(y, z, t), t)
            }),
            PathSegment::Close => run(at, &|t| mix(at, start, t)),
        };
    }
    sum
}

/// The masks of the clip shapes in use, one byte per layer pixel, kept from frame to frame.
#[derive(Default)]
pub(super) struct Shapes {
    /// Most recently used last.
    list: Vec<(ShapeMask, (u32, u32), Vec<u8>)>,
}

impl Shapes {
    /// Multiplies the alpha of a `w` x `h` layer by the shape.
    pub(super) fn cut(&mut self, px: &mut [u8], w: u32, h: u32, shape: &ShapeMask) {
        let at = self
            .list
            .iter()
            .position(|(s, size, _)| s == shape && *size == (w, h));
        let entry = match at {
            Some(i) => self.list.remove(i),
            None => {
                if self.list.len() >= 4 {
                    self.list.remove(0);
                }
                (*shape, (w, h), shape_mask(shape, w, h))
            }
        };
        let stride = w as usize * 4;
        let mask = &entry.2;
        fx::par_rows(px, stride, |y0, band| {
            for (p, &m) in band
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(&mask[y0 * w as usize..])
            {
                let v = p[3] as u32 * m as u32 + 128;
                p[3] = ((v + (v >> 8)) >> 8) as u8;
            }
        });
        self.list.push(entry);
    }
}

fn shape_mask(shape: &ShapeMask, w: u32, h: u32) -> Vec<u8> {
    let (bw, bh) = (w as f32, h as f32);
    let (sw, sh) = (shape.width * bw, shape.height * bh);
    // Past every corner of the box, for the sides a band or a half does not have.
    let far = 4.0 * (bw + bh) + 4.0 * sw.max(sh);
    let rect =
        |x: f32, y: f32, w: f32, h: f32| Rect::from_xywh(x, y, w, h).map(PathBuilder::from_rect);
    // Each path and where its middle is.
    let (path, middle) = match shape.kind {
        MaskShape::Circle => (
            Rect::from_xywh(0.0, 0.0, sw, sh).and_then(PathBuilder::from_oval),
            (sw * 0.5, sh * 0.5),
        ),
        MaskShape::Rect => (rect(0.0, 0.0, sw, sh), (sw * 0.5, sh * 0.5)),
        MaskShape::Band => (rect(-far, 0.0, 2.0 * far, sh), (0.0, sh * 0.5)),
        MaskShape::Half => (rect(-far, -far, 2.0 * far, far), (0.0, 0.0)),
        MaskShape::Heart => (heart(sw, sh), (sw * 0.5, sh * 0.5)),
        MaskShape::Star => (polygon(&star(sw, sh), 0.0), (sw * 0.5, sh * 0.5)),
    };
    let mut alpha = match (Mask::new(w, h), path) {
        (Some(mut mask), Some(path)) => {
            let transform = Transform::from_rotate(shape.rotate % 360.0)
                .post_translate(shape.center.x * bw, shape.center.y * bh)
                .pre_translate(-middle.0, -middle.1);
            mask.fill_path(&path, FillRule::Winding, true, transform);
            mask.take()
        }
        _ => vec![0; w as usize * h as usize],
    };
    let size = match shape.kind {
        MaskShape::Band => sh,
        MaskShape::Half => bw.min(bh),
        _ => sw.min(sh),
    };
    let radius = (shape.feather.clamp(0.0, 1.0) * 0.1 * size).round() as usize;
    soften(&mut alpha, w as usize, radius);
    if shape.invert {
        alpha.iter_mut().for_each(|a| *a = 255 - *a);
    }
    alpha
}

/// Three box blurs of `radius` over a one-byte picture `w` wide, close to a Gaussian.
fn soften(alpha: &mut [u8], w: usize, radius: usize) {
    if radius == 0 || w == 0 {
        return;
    }
    let h = alpha.len() / w;
    let (r, div) = (radius as isize, 2 * radius as u32 + 1);
    let mut copy = vec![0u8; alpha.len()];
    let mut sums = vec![0u32; w];
    for _ in 0..3 {
        copy.copy_from_slice(alpha);
        let from = &copy;
        fx::par_rows(alpha, w, |y0, band| {
            for (k, row) in band.chunks_exact_mut(w).enumerate() {
                let src = &from[(y0 + k) * w..(y0 + k + 1) * w];
                let at = |x: isize| src[x.clamp(0, w as isize - 1) as usize] as u32;
                let mut sum: u32 = (-r..=r).map(at).sum();
                for (x, out) in row.iter_mut().enumerate() {
                    *out = ((sum + div / 2) / div) as u8;
                    let x = x as isize;
                    sum = sum + at(x + r + 1) - at(x - r);
                }
            }
        });
        copy.copy_from_slice(alpha);
        let line = |y: isize| {
            let y = y.clamp(0, h as isize - 1) as usize;
            &copy[y * w..(y + 1) * w]
        };
        sums.fill(0);
        for y in -r..=r {
            sums.iter_mut()
                .zip(line(y))
                .for_each(|(s, &v)| *s += v as u32);
        }
        for (y, row) in alpha.chunks_exact_mut(w).enumerate() {
            let y = y as isize;
            for ((out, s), (&new, &old)) in row
                .iter_mut()
                .zip(&mut sums)
                .zip(line(y + r + 1).iter().zip(line(y - r)))
            {
                *out = ((*s + div / 2) / div) as u8;
                *s = *s + new as u32 - old as u32;
            }
        }
    }
}

fn color(c: project::Color, opacity: f32) -> Color {
    Color::from_rgba8(c.r, c.g, c.b, (c.a as f32 * opacity).round() as u8)
}

pub(super) fn fill_shader(fill: Fill, w: f32, h: f32, opacity: f32) -> Option<Shader<'static>> {
    let (from, to, angle, radial) = match fill {
        Fill::Color(c) => return Some(Shader::SolidColor(color(c, opacity))),
        Fill::Gradient {
            from,
            to,
            angle,
            radial,
        } => (from, to, angle, radial),
    };
    let stops = vec![
        GradientStop::new(0.0, color(from, opacity)),
        GradientStop::new(1.0, color(to, opacity)),
    ];
    let center = Point::from_xy(w * 0.5, h * 0.5);
    let transform = Transform::identity();
    if radial {
        return RadialGradient::new(
            center,
            0.0,
            center,
            w.max(h) * 0.5,
            stops,
            SpreadMode::Pad,
            transform,
        );
    }
    let (dy, dx) = (angle % 360.0).to_radians().sin_cos();
    let span = center.x * dx.abs() + center.y * dy.abs();
    let a = Point::from_xy(center.x - span * dx, center.y - span * dy);
    let b = Point::from_xy(center.x + span * dx, center.y + span * dy);
    LinearGradient::new(a, b, stops, SpreadMode::Pad, transform)
}

pub(super) fn adjust(
    target: &mut Pixmap,
    item: &Item,
    (x, y, w, h): (i32, i32, u32, u32),
    mix: f32,
    faces: &Faces,
    img: &mut RgbaImage,
    t: f64,
    fps: f64,
    gfx: &mut Graphics,
) {
    if mix == 0.0 || !item.effects.iter().any(|e| e.amount > 0.0) {
        return;
    }
    let (cw, ch) = (target.width(), target.height());
    let (x0, y0) = (i64::from(x).max(0), i64::from(y).max(0));
    let x1 = (i64::from(x) + i64::from(w)).min(i64::from(cw));
    let y1 = (i64::from(y) + i64::from(h)).min(i64::from(ch));
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let (w, h) = ((x1 - x0) as u32, (y1 - y0) as u32);
    gfx.record_target(
        item,
        project::Rect {
            x: x0 as f32,
            y: y0 as f32,
            w: w as f32,
            h: h as f32,
        },
        (cw, ch),
    );
    prepare(img, w, h);
    let stride = cw as usize * 4;
    let cols = x0 as usize * 4..x1 as usize * 4;
    for (row, cropped) in target
        .data()
        .chunks_exact(stride)
        .skip(y0 as usize)
        .zip(img.chunks_exact_mut(w as usize * 4))
    {
        cropped.copy_from_slice(&row[cols.clone()]);
    }
    // The running picture is opaque, so its straight and premultiplied pixels are identical.
    effects(img, item, ch, t, fps, faces);
    composite(
        target,
        img,
        Transform::from_translate(x0 as f32, y0 as f32),
        mix,
        Blend::Normal,
    );
}
