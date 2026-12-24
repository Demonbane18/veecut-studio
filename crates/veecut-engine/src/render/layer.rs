//! Overlay geometry and per-item compositing. Adjustment motion only uses opacity as effect mix.

use image::RgbaImage;
use tiny_skia::{
    BlendMode, Color, FillRule, FilterQuality, GradientStop, LinearGradient, Mask, Paint, Path,
    PathBuilder, Pattern, Pixmap, PixmapMut, PixmapRef, Point, RadialGradient, Rect, Shader,
    SpreadMode, Stroke, StrokeDash, Transform,
};

use crate::graphics::{Graphics, transformed_region};
use crate::project::{self, Blend, Fill, Item, Motion, Shape, ShapeKind};

use super::fx;
use super::math::Pose;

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
        Blend::Normal
        // Not drawn yet: the layer simply covers what is below.
        | Blend::Darken
        | Blend::Lighten
        | Blend::ColorDodge
        | Blend::ColorBurn
        | Blend::HardLight
        | Blend::SoftLight
        | Blend::Difference
        | Blend::Exclusion
        | Blend::Hue
        | Blend::Saturation
        | Blend::Color
        | Blend::Luminosity => BlendMode::SourceOver,
        Blend::Multiply => BlendMode::Multiply,
        Blend::Screen => BlendMode::Screen,
        Blend::Add => BlendMode::Plus,
        Blend::Overlay => BlendMode::Overlay,
    }
}

pub(super) fn composite(
    target: &mut Pixmap,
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

pub(super) fn effects(img: &mut RgbaImage, item: &Item, canvas_h: u32, t: f64, fps: f64) {
    for effect in &item.effects {
        if img.height() == canvas_h {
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
        effects(img, item, canvas_h, t, fps);
        fx::premultiply(img, w);
    }
}

pub(super) fn draw_clip(
    target: &mut Pixmap,
    item: &Item,
    img: &mut RgbaImage,
    (x, y): (i32, i32),
    gain: f32,
    radius: f32,
    alpha: bool,
    t: f64,
    fps: f64,
    pose: Pose,
) {
    let (w, h) = img.dimensions();
    let (cw, ch) = (target.width(), target.height());
    let transform = affine(
        (x as f32, y as f32, w as f32, h as f32),
        (cw, ch),
        item.motion.as_ref(),
        pose,
    );
    if !transform.is_finite() {
        return;
    }
    let has_effects = item.effects.iter().any(|e| e.amount > 0.0);
    effects(img, item, ch, t, fps);
    let r = radius.clamp(0.0, w.min(h) as f32 * 0.5);
    if r >= 0.5 || pose.reveal < 1.0 {
        let stride = w as usize * 4;
        let edge = pose.reveal * w as f32;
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
    composite(target, img, transform, gain * pose.opacity, item.blend);
}

pub(super) fn draw_shape(
    target: &mut Pixmap,
    item: &Item,
    shape: &Shape,
    pose: Pose,
    img: &mut RgbaImage,
    wipe: &mut Option<Mask>,
    t: f64,
    fps: f64,
    gfx: &mut Graphics,
) {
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
    let transform = affine((x, y, w, h), (cw, ch), item.motion.as_ref(), pose);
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
        // Not drawn yet: the picture below stays as it is.
        ShapeKind::Arrow
        | ShapeKind::Star
        | ShapeKind::Triangle
        | ShapeKind::Heart
        | ShapeKind::Bubble => None,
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
                    _ => {
                        let axes = ((3.0 * w + h) * (w + 3.0 * h)).sqrt();
                        std::f32::consts::PI * 0.5 * (3.0 * (w + h) - axes)
                    }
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

fn color(c: project::Color, opacity: f32) -> Color {
    Color::from_rgba8(c.r, c.g, c.b, (c.a as f32 * opacity).round() as u8)
}

fn fill_shader(fill: Fill, w: f32, h: f32, opacity: f32) -> Option<Shader<'static>> {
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
    effects(img, item, ch, t, fps);
    composite(
        target,
        img,
        Transform::from_translate(x0 as f32, y0 as f32),
        mix,
        Blend::Normal,
    );
}
