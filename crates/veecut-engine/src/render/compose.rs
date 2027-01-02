//! One output frame: background, main track, mega text, overlays, cut effects, look, graphics.

use std::cell::Cell;
use std::ops::Range;
use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow, bail};
use image::RgbaImage;
use tiny_skia::{Color, Pixmap, Transform};

use crate::graphics::{self, Animated, Graphics, transformed_region};
use crate::project::{
    Animate, Asset, AssetRole, Backdrop, Blend, Clip, Effect, Filter, Fit, Fx, Item, ItemBody,
    Look, Mask, Point, Project, Rect, SCENERY, Text, TextPreset, TrackKind, TransitionKind,
};
use crate::stickers;

use super::backdrop::{Backdrops, Hole, Source};
use super::decode::{self, DecoderPool, FrameReq};
use super::fx::{self, par_rows};
use super::grade::{self, Treat};
use super::grade_key;
use super::grade_lut::{ColorLut, Luts};
use super::layer::{self, Placed};
use super::math::{self, channel_curves, color_unchanged, separable};
use super::skin::Faces;
use super::transitions::{self, Join};

pub(crate) struct Grade {
    skip: bool,
    curves: Option<[[u8; 256]; 3]>,
    look: Look,
    vignette: f32,
}

impl Grade {
    pub fn new(look: &Look) -> Self {
        let skip = color_unchanged(look) && look.vignette <= 0.0;
        let curves = if skip || !separable(look) {
            None
        } else {
            Some(channel_curves(look))
        };
        Grade {
            skip,
            curves,
            look: look.clone(),
            vignette: look.vignette.max(0.0),
        }
    }
}

/// What drawing one clip's layer keeps from frame to frame.
struct Tools {
    mask: Vec<u8>,
    work: fx::Work,
    luts: Luts,
    /// The untouched copy sharpening reads.
    spare: Vec<u8>,
    shapes: layer::Shapes,
    backdrops: Backdrops,
    /// A clip on its side before it is stood up.
    lying: Vec<u8>,
}

pub(crate) struct Scratch {
    pub a: Vec<u8>,
    pub b: Vec<u8>,
    tools: Tools,
    /// Whole frames for drawing two clips before mixing them.
    spare_frames: Vec<Pixmap>,
    rgba: RgbaImage,
    wipe: Option<tiny_skia::Mask>,
    /// The vignette's column terms, one per output column.
    vignette_cols: Vec<f32>,
}

impl Scratch {
    pub fn new() -> Self {
        Scratch {
            a: Vec::new(),
            b: Vec::new(),
            spare_frames: Vec::new(),
            tools: Tools {
                mask: Vec::new(),
                work: fx::Work::new(),
                luts: Luts::default(),
                spare: Vec::new(),
                shapes: layer::Shapes::default(),
                backdrops: Backdrops::default(),
                lying: Vec::new(),
            },
            rgba: RgbaImage::default(),
            wipe: None,
            vignette_cols: Vec::new(),
        }
    }

    /// A frame the size of `like` holding its background color. Give it back to `spare_frames`.
    fn frame(&mut self, like: &Pixmap) -> Result<Pixmap> {
        let (w, h) = (like.width(), like.height());
        let mut frame = match self.spare_frames.pop() {
            Some(frame) if frame.width() == w && frame.height() == h => frame,
            _ => Pixmap::new(w, h).ok_or_else(|| anyhow!("cannot allocate a {w}x{h} frame"))?,
        };
        // Nothing is drawn yet where the main track goes, so `like` is still the background.
        frame.data_mut().copy_from_slice(like.data());
        Ok(frame)
    }
}

/// What every drawing step of one frame needs.
pub(super) struct Frame<'a> {
    pub project: &'a Project,
    dir: &'a Path,
    pub t: f64,
    w: u32,
    pub h: u32,
    /// One frame, in seconds.
    pub step: f64,
    clip_bounds: Option<Cell<Option<Rect>>>,
}

impl<'a> Frame<'a> {
    /// The same frame at another time.
    fn at(&self, t: f64) -> Frame<'a> {
        Frame {
            t,
            clip_bounds: self.clip_bounds.clone(),
            ..*self
        }
    }

    /// The last frame that shows `item` when it ends at `end`: there it stands still.
    fn last_of(&self, item: &Item, end: f64) -> Frame<'a> {
        let last = ((end / self.step - 1e-3).ceil() - 1.0) * self.step;
        self.at(last.max(item.start) + fx::EPS)
    }

    /// The same frame drawn `scale` times larger.
    fn enlarged(&self, scale: f32) -> Frame<'a> {
        Frame {
            w: (self.w as f32 * scale).round() as u32,
            h: (self.h as f32 * scale).round() as u32,
            clip_bounds: self.clip_bounds.clone(),
            ..*self
        }
    }
}

pub(crate) fn render_at(
    project: &Project,
    project_dir: &Path,
    t: f64,
    width: u32,
    height: u32,
    pool: &mut DecoderPool,
    scratch: &mut Scratch,
    gfx: &mut Graphics,
    grade: &Grade,
) -> Result<Pixmap> {
    if width < 2 || height < 2 {
        bail!("render size {width}x{height} is too small; use at least 2x2");
    }
    let mut pixmap = Pixmap::new(width, height)
        .ok_or_else(|| anyhow!("cannot allocate a {width}x{height} frame"))?;
    let bg = project.canvas.background;
    pixmap.fill(Color::from_rgba8(bg.r, bg.g, bg.b, 255));
    let f = Frame {
        project,
        dir: project_dir,
        t: t + fx::EPS,
        w: width,
        h: height,
        step: 1.0 / project.canvas.fps.max(1.0),
        clip_bounds: gfx.targets.is_some().then(|| Cell::new(None)),
    };

    if let Some(main) = project
        .tracks
        .iter()
        .find(|tr| tr.kind == TrackKind::Main && !tr.hidden)
    {
        draw_main(&mut pixmap, &f, &main.items, pool, scratch, gfx)?;
    } else {
        draw_backdrop(&mut pixmap, &f, None, None, pool, &mut scratch.tools)?;
    }
    // Mega text goes right under the first overlay track with a cut-out, so the speaker stands
    // in front of it over the world below; with no cut-out it goes over every overlay.
    let overlays = || {
        project
            .tracks
            .iter()
            .enumerate()
            .filter(|(_, tr)| !tr.hidden && tr.kind == TrackKind::Overlay)
    };
    let behind = overlays()
        .find(|(_, tr)| tr.items.iter().any(|i| i.clip().is_some_and(Clip::cut_out)))
        .map(|(i, _)| i);
    // A filter colours the footage. The stickers and shapes that lie over all of it keep their
    // colours, as titles and captions do.
    let filtered = project.look.filter.is_some();
    let mut on_top: Vec<(&[Item], usize)> = Vec::new();
    if filtered {
        for (_, track) in overlays().filter(|(_, track)| track.id != SCENERY) {
            for (i, item) in track.items.iter().enumerate() {
                match item.contains(f.t) {
                    true if drawn(project, item) => on_top.push((&track.items, i)),
                    true => on_top.clear(),
                    false => {}
                }
            }
        }
    }
    let waits = |item: &Item| {
        on_top
            .iter()
            .any(|(items, i)| std::ptr::eq(&items[*i], item))
    };
    let filled = (project.tracks.iter())
        .filter(|track| track.kind == TrackKind::Main && !track.hidden)
        .any(|track| track.items.iter().any(|item| item.contains(f.t)));
    // Another background somebody chose takes the place of all of it.
    let own_backdrop = matches!(project.canvas.backdrop, Some(Backdrop::Gradient { .. }));
    for (ti, track) in overlays() {
        if behind == Some(ti) {
            gfx.draw_behind(project, f.t, &mut pixmap.as_mut());
        }
        let scenery = track.id == SCENERY;
        if scenery && (filled || !own_backdrop) {
            continue;
        }
        // A click goes through it.
        let targets = scenery.then(|| gfx.targets.take()).flatten();
        for (i, item) in track.items.iter().enumerate() {
            if !item.contains(f.t) || waits(item) {
                continue;
            }
            draw_over(&mut pixmap, &f, &track.items, i, pool, scratch, gfx)?;
        }
        if scenery {
            gfx.targets = targets;
        }
    }
    if behind.is_none() && !filtered {
        gfx.draw_behind(project, f.t, &mut pixmap.as_mut());
    }
    transitions::on_frame(&mut pixmap, &f);
    let filter = match &project.look.filter {
        Some(filter) => {
            let file = lut_file(&f, Some(filter))?;
            scratch
                .tools
                .luts
                .get(None, Some(filter), file.as_deref())?
        }
        None => None,
    };
    apply_grade(
        pixmap.data_mut(),
        width,
        height,
        grade,
        filter.as_deref(),
        &mut scratch.vignette_cols,
    );
    for &(items, i) in &on_top {
        draw_over(&mut pixmap, &f, items, i, pool, scratch, gfx)?;
    }
    if behind.is_none() && filtered {
        gfx.draw_behind(project, f.t, &mut pixmap.as_mut());
    }
    gfx.draw(project, f.t, &mut pixmap.as_mut());
    pool.end_frame();
    Ok(pixmap)
}

/// Whether an item over the video was drawn for it and is no footage: a sticker, a shape, text or
/// a logo.
fn drawn(project: &Project, item: &Item) -> bool {
    let logo = |clip: &Clip| {
        let asset = project.asset(&clip.asset);
        asset.is_some_and(|asset| asset.role == AssetRole::Logo)
    };
    match &item.body {
        ItemBody::Clip(clip) => stickers::is_sticker(project, item) || logo(clip),
        ItemBody::Adjust(_) => false,
        ItemBody::Shape(_) | ItemBody::Text(_) | ItemBody::Caption(_) => true,
    }
}

/// Draws item `i` of an overlay track.
fn draw_over(
    pixmap: &mut Pixmap,
    f: &Frame,
    items: &[Item],
    i: usize,
    pool: &mut DecoderPool,
    scratch: &mut Scratch,
    gfx: &mut Graphics,
) -> Result<()> {
    let item = &items[i];
    let fps = f.project.canvas.fps.max(1.0);
    match &item.body {
        ItemBody::Clip(_) => draw_overlay(pixmap, f, items, i, pool, scratch, gfx)?,
        ItemBody::Shape(shape) => {
            let mut pose = math::pose_at(item, f.t - item.start);
            if item.group.as_deref() == Some(SCENERY) {
                // It fills the canvas; this keeps it round in every shape of the video.
                pose.scale_x *= f.h as f32 / f.w as f32;
            }
            layer::draw_shape(
                pixmap,
                item,
                shape,
                pose,
                animation_at(item, shape.anim, f.t),
                &mut scratch.rgba,
                &mut scratch.wipe,
                f.t,
                fps,
                gfx,
            )
        }
        ItemBody::Adjust(adjust) => {
            let frame = frame_px(adjust.frame, f.w, f.h);
            layer::adjust(
                pixmap,
                item,
                frame,
                math::pose_at(item, f.t - item.start).opacity,
                &Faces::on_canvas(f.project, item, f.t, (f.w, f.h), frame),
                &mut scratch.rgba,
                f.t,
                fps,
                gfx,
            )
        }
        ItemBody::Text(text) if text.preset != TextPreset::Mega => {
            draw_overlay_text(pixmap, f, gfx, item, text, &mut scratch.rgba);
        }
        ItemBody::Text(_) | ItemBody::Caption(_) => {}
    }
    Ok(())
}

/// Capture geometry from the same decoded/masked layer that is being composited: a `w` x `h`
/// layer that `transform` puts on the canvas, showing its left `reveal`.
fn record_clip(
    f: &Frame,
    gfx: &mut Graphics,
    item: &Item,
    data: &[u8],
    alpha: bool,
    gain: f32,
    (w, h): (u32, u32),
    transform: Transform,
    reveal: f32,
) {
    let Some(bounds) = f.clip_bounds.as_ref().and_then(Cell::get) else {
        return;
    };
    if gain <= 0.001 {
        return;
    }
    let mut left = (bounds.x * w as f32).max(0.0);
    let mut top = (bounds.y * h as f32).max(0.0);
    let mut right = ((bounds.x + bounds.w) * w as f32).min(w as f32);
    let mut bottom = ((bounds.y + bounds.h) * h as f32).min(h as f32);
    right = right.min(reveal * w as f32);
    // ponytail: alpha's visible envelope supplies a box; exact mask coverage is not a target shape.
    if alpha {
        let (l, t, r, b) = (
            left.floor() as u32,
            top.floor() as u32,
            right.ceil() as u32,
            bottom.ceil() as u32,
        );
        let (mut x0, mut y0, mut x1, mut y1) = (r, b, l, t);
        for py in t..b {
            let row = py as usize * w as usize * 4;
            for px in l..r {
                if data[row + px as usize * 4 + 3] > 0 {
                    x0 = x0.min(px);
                    x1 = x1.max(px + 1);
                    y0 = y0.min(py);
                    y1 = y1.max(py + 1);
                }
            }
        }
        left = left.max(x0 as f32);
        right = right.min(x1 as f32);
        top = top.max(y0 as f32);
        bottom = bottom.min(y1 as f32);
    }
    if left >= right || top >= bottom {
        return;
    }
    let local = Rect {
        x: left,
        y: top,
        w: right - left,
        h: bottom - top,
    };
    if let Some(frame) = transformed_region(local, transform) {
        gfx.record_target(item, frame, (f.w, f.h));
    }
}

fn draw_overlay_text(
    target: &mut Pixmap,
    f: &Frame,
    gfx: &mut Graphics,
    item: &Item,
    text: &Text,
    rgba: &mut RgbaImage,
) {
    let pose = item
        .motion
        .as_ref()
        .map(|_| math::pose_at(item, f.t - item.start));
    if pose.is_some_and(|p| p.opacity == 0.0 || p.reveal == 0.0) {
        return;
    }
    if item.blend == Blend::Normal && !item.effects.iter().any(|effect| effect.amount > 0.0) {
        gfx.draw_text_item_in(&mut target.as_mut(), f.project, item, text, f.t, pose);
        return;
    }
    layer::prepare(rgba, f.w, f.h);
    rgba.fill(0);
    gfx.draw_text_item(rgba, f.project, item, text, f.t, pose);
    layer::effects_on_premultiplied(rgba, item, f.h, f.t, f.project.canvas.fps.max(1.0));
    let glows = |effect: &Effect| effect.fx == Fx::Glow && effect.amount > 0.0;
    if item.effects.iter().any(glows) {
        // Light letters and their light are lost on a white page.
        graphics::shade_behind(target, rgba);
    }
    layer::composite(
        target,
        rgba,
        tiny_skia::Transform::identity(),
        1.0,
        item.blend,
    );
}

/// Whether a main-track clip is drawn as a whole frame of its own, rather than as pixels laid
/// straight down: it moves, has effects or see-through parts, or has a backdrop behind it.
fn composed(f: &Frame, item: &Item, clip: &Clip) -> bool {
    f.project.canvas.backdrop.is_some()
        || moves(item)
        || animates(clip)
        || clip.key.is_some()
        || clip.shape.is_some()
        || clip.cut_out()
}

/// Whether an item's keys or effects place it with a transform.
fn moves(item: &Item) -> bool {
    item.motion.is_some() || item.effects.iter().any(|e| e.amount > 0.0)
}

/// Whether [`Clip::anim`] has anything to do.
fn animates(clip: &Clip) -> bool {
    clip.anim.is_some_and(|anim| anim.moves())
}

fn animation_at(item: &Item, anim: Option<Animate>, t: f64) -> Option<Animated> {
    let anim = anim.filter(Animate::moves)?;
    Some(graphics::animation(&anim, t - item.start, item.duration))
}

/// How far a slide of a clip travels, as a fraction of the canvas.
const SLIDE: f32 = 0.25;

/// `at` (layer pixels to canvas pixels) with an animation's move about the middle of the
/// `w` x `h` layer.
pub(super) fn animate(
    at: Transform,
    (w, h): (f32, f32),
    canvas: (u32, u32),
    m: Animated,
) -> Transform {
    let (cx, cy) = (w * 0.5, h * 0.5);
    let about = Transform::from_translate(-cx, -cy)
        .post_scale(m.scale * m.scale_x, m.scale)
        .post_rotate(m.rotate % 360.0)
        .post_translate(cx, cy);
    at.pre_concat(about).post_translate(
        (m.x * SLIDE + m.dx) * canvas.0 as f32,
        (m.y * SLIDE + m.dy) * canvas.1 as f32,
    )
}

fn draw_main(
    pixmap: &mut Pixmap,
    f: &Frame,
    items: &[Item],
    pool: &mut DecoderPool,
    s: &mut Scratch,
    gfx: &mut Graphics,
) -> Result<()> {
    if let Some(join) = transitions::join(items, f.t, f.step) {
        return draw_join(pixmap, f, items, &join, pool, s, gfx);
    }
    let visible: Vec<usize> = (0..items.len())
        .filter(|&i| items[i].contains(f.t) && items[i].clip().is_some())
        .collect();
    let (first, last) = match visible.as_slice() {
        // Between clips an image or a gradient still shows.
        [] => return draw_backdrop(pixmap, f, None, None, pool, &mut s.tools),
        [i] => return draw_main_clip(pixmap, f, items, *i, pool, s, gfx),
        [first, .., last] => (&items[*first], &items[*last]),
    };
    // A crossfade: the clips overlap.
    let (out_clip, in_clip) = (first.clip().unwrap(), last.clip().unwrap());
    let overlap = (first.end() - last.start).max(1e-6);
    let in_w = math::crossfade_incoming(f.t, last.start, overlap);
    let out = &match in_clip.over_still {
        true => f.last_of(first, last.start),
        false => f.at(f.t),
    };
    if composed(f, first, out_clip) || composed(f, last, in_clip) {
        let [mut one, mut two] = [s.frame(pixmap)?, s.frame(pixmap)?];
        draw_composed(
            &mut one,
            out,
            first,
            out_clip,
            None,
            None,
            1.0 - in_w,
            pool,
            s,
            gfx,
        )?;
        draw_composed(&mut two, f, last, in_clip, None, None, in_w, pool, s, gfx)?;
        mix2(pixmap.data_mut(), one.data(), 1.0 - in_w, two.data(), in_w);
        s.spare_frames.extend([one, two]);
        return Ok(());
    }
    let out_gain = fade_gain(first, out_clip, out.t) * opacity(out_clip) * (1.0 - in_w);
    let in_gain = fade_gain(last, in_clip, f.t) * opacity(in_clip) * in_w;
    let Scratch { a, b, tools, .. } = s;
    let full = (f.w, f.h);
    let (out_alpha, _) = layer(out, first, out_clip, out.t, 1.0, full, full, pool, a, tools)?;
    record_clip(
        out,
        gfx,
        first,
        a,
        out_alpha,
        out_gain,
        (f.w, f.h),
        Transform::identity(),
        1.0,
    );
    let (in_alpha, _) = layer(f, last, in_clip, f.t, 1.0, full, full, pool, b, tools)?;
    record_clip(
        f,
        gfx,
        last,
        b,
        in_alpha,
        in_gain,
        (f.w, f.h),
        Transform::identity(),
        1.0,
    );
    mix2(pixmap.data_mut(), a, out_gain, b, in_gain);
    Ok(())
}

/// A cut that shows both clips: each is drawn whole, the one that is not playing held still.
fn draw_join(
    pixmap: &mut Pixmap,
    f: &Frame,
    items: &[Item],
    join: &Join,
    pool: &mut DecoderPool,
    s: &mut Scratch,
    gfx: &mut Graphics,
) -> Result<()> {
    let [mut from, mut to] = [s.frame(pixmap)?, s.frame(pixmap)?];
    if let Some(i) = join.from {
        let held = f.last_of(&items[i], items[i].end());
        let held = if f.t < held.t { f.at(f.t) } else { held };
        draw_main_clip(&mut from, &held, items, i, pool, s, gfx)?;
    } else {
        draw_backdrop(&mut from, f, None, None, pool, &mut s.tools)?;
    }
    let i = join.to;
    let held = f.t.max(items[i].start + fx::EPS);
    draw_main_clip(&mut to, &f.at(held), items, i, pool, s, gfx)?;
    let (w, h) = (f.w as usize, f.h as usize);
    let (one, two) = (Some(from.data()), to.data());
    join.draw(one, two, pixmap.data_mut(), w, h, &mut s.tools.work);
    s.spare_frames.extend([from, to]);
    Ok(())
}

fn draw_main_clip(
    pixmap: &mut Pixmap,
    f: &Frame,
    items: &[Item],
    i: usize,
    pool: &mut DecoderPool,
    s: &mut Scratch,
    gfx: &mut Graphics,
) -> Result<()> {
    let item = &items[i];
    let clip = item.clip().expect("visible main items are clips");
    let enter = transitions::entering(item, f.t);
    let whip = transitions::whip_out(items, i, f.t);
    let tiles = matches!(enter, Some((TransitionKind::Tiles, _))) && i > 0;
    if tiles {
        // The previous picture, held on its last frame, shows in the panes not yet switched.
        let prev = &items[i - 1];
        if let Some(pc) = prev.clip() {
            let held = f.last_of(prev, prev.end());
            if composed(f, prev, pc) {
                draw_composed(pixmap, &held, prev, pc, None, None, 1.0, pool, s, gfx)?;
            } else {
                let full = (f.w, f.h);
                let Scratch { b, tools, .. } = s;
                let (alpha, _) = layer(f, prev, pc, held.t, 1.0, full, full, pool, b, tools)?;
                let gain = fade_gain(prev, pc, held.t) * opacity(pc);
                put(pixmap, b, alpha, gain);
                let at = Transform::identity();
                record_clip(f, gfx, prev, b, alpha, gain, (f.w, f.h), at, 1.0);
            }
        }
    }
    if composed(f, item, clip) {
        if tiles {
            // Tiles switch whole frames, the backdrop with the picture.
            let mut next = s.frame(pixmap)?;
            draw_composed(&mut next, f, item, clip, whip, None, 1.0, pool, s, gfx)?;
            let (w, h) = (f.w as usize, f.h as usize);
            let order = fx::tile_order(fx::seed(&item.id));
            let step = fx::tile_step(enter.map_or(1.0, |(_, p)| p));
            fx::tiles(next.data_mut(), w, h, &order, step);
            put(pixmap, next.data(), true, 1.0);
            s.spare_frames.push(next);
            return Ok(());
        }
        return draw_composed(pixmap, f, item, clip, whip, enter, 1.0, pool, s, gfx);
    }
    let Scratch { a, b, tools, .. } = s;
    let (mut alpha, _) = clip_layer(f, item, clip, whip, f.w, f.h, pool, a, b, tools)?;
    let work = &mut tools.work;
    let gain = transitions::on_layer(f, item, a, f.w, f.h, &mut alpha, enter, false, work);
    let gain = gain * fade_gain(item, clip, f.t) * opacity(clip);
    put(pixmap, a, alpha, gain);
    let at = Transform::identity();
    record_clip(f, gfx, item, a, alpha, gain, (f.w, f.h), at, 1.0);
    Ok(())
}

/// Draws one main-track clip into `target`, which holds the background color: the backdrop where
/// its picture does not reach, then the picture with its moves, effects and opacity. A fade takes
/// the whole frame to black. `weight` is how much of this frame the viewer sees.
#[allow(clippy::too_many_arguments)]
fn draw_composed(
    target: &mut Pixmap,
    f: &Frame,
    item: &Item,
    clip: &Clip,
    whip: Option<(f64, f64)>,
    enter: Option<(TransitionKind, f64)>,
    weight: f32,
    pool: &mut DecoderPool,
    s: &mut Scratch,
    gfx: &mut Graphics,
) -> Result<()> {
    // A picture that a key scales up is decoded large enough to stay sharp.
    let big = f.enlarged(supersample(item, clip));
    let Scratch { a, b, tools, .. } = s;
    let (mut alpha, content) = clip_layer(&big, item, clip, whip, big.w, big.h, pool, a, b, tools)?;
    let extra = transitions::on_layer(
        &big,
        item,
        a,
        big.w,
        big.h,
        &mut alpha,
        enter,
        false,
        &mut tools.work,
    );
    let fade = fade_gain(item, clip, f.t);
    let solid = opacity(clip) * extra;
    let content = content.unwrap_or(Rect::FULL);
    let anim = animation_at(item, clip.anim, f.t);
    let pose = (moves(item) || anim.is_some()).then(|| math::pose_at(item, f.t - item.start));
    let backdrop = f.project.canvas.backdrop.is_some();
    let whole = whole(content, big.w, big.h);
    let plain = pose.is_none() && !alpha && solid >= 0.999;
    if plain && (whole || !backdrop) {
        put(target, a, false, fade * solid);
        let at = Transform::identity();
        record_clip(
            f,
            gfx,
            item,
            a,
            false,
            weight * fade * solid,
            (f.w, f.h),
            at,
            1.0,
        );
        return Ok(());
    }
    // Where the picture is straight and solid, the backdrop only fills the bars around it.
    let hole = plain.then(|| inner_area(content, f.w, f.h));
    let source = Source {
        px: a,
        size: (big.w, big.h),
        content,
        alpha,
    };
    draw_backdrop(target, f, Some(source), hole.clone(), pool, tools)?;
    let (mut at, mut shown, mut visible) = (Transform::identity(), 1.0, solid);
    if let Some(hole) = hole {
        copy_area(target, a, hole);
    } else {
        if backdrop && !whole {
            // The bars are not the picture: the backdrop shows through them.
            clear_outside(a, big.w, inner_area(content, big.w, big.h));
            alpha = true;
        }
        if let Some(pose) = pose {
            let canvas = (0.0, 0.0, f.w as f32, f.h as f32);
            at = layer::affine(canvas, (f.w, f.h), item.motion.as_ref(), pose)
                .pre_scale(f.w as f32 / big.w as f32, f.h as f32 / big.h as f32);
            (shown, visible) = (pose.reveal, solid * pose.opacity);
            if let Some(m) = anim {
                at = animate(at, (big.w as f32, big.h as f32), (f.w, f.h), m);
                (shown, visible) = (shown.min(m.reveal), visible * m.alpha);
                if m.blur > 0.0 {
                    let radius = m.blur * big.h as f32;
                    tools.work.blur(a, big.w, big.h, radius, alpha);
                }
            }
            let mut img = RgbaImage::from_raw(big.w, big.h, std::mem::take(a))
                .expect("decoded pixels match the layer");
            let placed = Placed {
                transform: at,
                opacity: visible,
                reveal: shown,
                radius: 0.0,
                canvas_h: big.h,
                banded: true,
                faces: Faces::on_clip(f.project, item, clip, f.t, (big.w, big.h)),
            };
            let fps = f.project.canvas.fps.max(1.0);
            layer::draw_clip(target, item, &mut img, placed, alpha, f.t, fps);
            *a = img.into_raw();
        } else {
            blit(target.data_mut(), f.w, f.h, a, f.w, f.h, 0, 0, solid, 0.0);
        }
    }
    record_clip(
        f,
        gfx,
        item,
        a,
        alpha,
        weight * fade * visible,
        (big.w, big.h),
        at,
        shown,
    );
    if fade < 0.999 {
        apply_dip_flash(target.data_mut(), 1.0 - fade, 0.0);
    }
    Ok(())
}

/// How much larger than the canvas a main clip is decoded so its motion keys do not soften it.
fn supersample(item: &Item, clip: &Clip) -> f32 {
    let Some(motion) = &item.motion else {
        return 1.0;
    };
    let largest = motion
        .keys
        .iter()
        .map(|k| k.scale * k.scale_x.max(1.0))
        .fold(1.0, f32::max);
    // In quarter steps, and never past the decoder's own limit of 4 with the clip's zooms.
    let room = (4.0 / math::max_decode_scale(clip)).max(1.0);
    ((largest.min(2.0) * 4.0).ceil() / 4.0).min(room)
}

fn draw_backdrop(
    target: &mut Pixmap,
    f: &Frame,
    source: Option<Source>,
    hole: Option<Hole>,
    pool: &mut DecoderPool,
    tools: &mut Tools,
) -> Result<()> {
    let background = f.project.canvas.background;
    match &f.project.canvas.backdrop {
        None => {}
        Some(Backdrop::Blur { amount }) => {
            // Without a picture there is nothing to blur.
            if let Some(source) = source {
                tools.backdrops.blur(
                    target,
                    &source,
                    *amount,
                    background,
                    hole,
                    &mut tools.work,
                )?;
            }
        }
        Some(Backdrop::Gradient { from, to, angle }) => {
            tools
                .backdrops
                .gradient(target, (*from, *to, *angle), background, hole);
        }
        Some(Backdrop::Image { asset }) => {
            let (asset, path) = asset_source(f.project, f.dir, asset, "backdrop")?;
            let (src_w, src_h) = asset_size(asset, &path, pool)?;
            let request = FrameReq {
                id: "backdrop".into(),
                path,
                image: true,
                src_w,
                src_h,
                crop: None,
                src_t: 0.0,
                src_out: 1.0,
                speed: 1.0,
                fps: f.project.canvas.fps.max(1.0),
                fit: Fit::Cover,
                focus: Point::CENTER,
                dec_w: f.w,
                dec_h: f.h,
                pad: [background.r, background.g, background.b],
                stretch: false,
                optional: false,
            };
            tools
                .backdrops
                .image(target, &request, background, hole, pool)?;
        }
    }
    Ok(())
}

/// Whether `part` of a `w` x `h` layer is all of it, to within a pixel.
fn whole(part: Rect, w: u32, h: u32) -> bool {
    let (dx, dy) = (1.0 / w as f32, 1.0 / h as f32);
    part.x < dx && part.y < dy && part.x + part.w > 1.0 - dx && part.y + part.h > 1.0 - dy
}

/// The pixels surely covered by `part`, a fraction of a `w` x `h` layer: a side with a bar beside
/// it gives up one more pixel, where the scaler's own rounding may have left the bar's color.
fn inner_area(part: Rect, w: u32, h: u32) -> (Range<usize>, Range<usize>) {
    let side = |from: f32, len: f32, full: u32| {
        let full = full as f32;
        let start = from * full;
        let end = (from + len) * full;
        let start = if start > 0.5 { start.ceil() + 1.0 } else { 0.0 };
        let end = if end < full - 0.5 {
            end.floor() - 1.0
        } else {
            full
        };
        let start = start.min(full);
        start as usize..end.clamp(start, full) as usize
    };
    (side(part.x, part.w, w), side(part.y, part.h, h))
}

/// Makes everything outside `keep` of a layer `w` pixels wide fully see-through.
fn clear_outside(px: &mut [u8], w: u32, (cols, rows): (Range<usize>, Range<usize>)) {
    let stride = w as usize * 4;
    par_rows(px, stride, |first, band| {
        for (k, line) in band.chunks_exact_mut(stride).enumerate() {
            if rows.contains(&(first + k)) {
                line[..cols.start * 4].fill(0);
                line[cols.end * 4..].fill(0);
            } else {
                line.fill(0);
            }
        }
    });
}

/// Copies one area of an opaque full-frame layer onto the frame.
fn copy_area(target: &mut Pixmap, src: &[u8], (cols, rows): (Range<usize>, Range<usize>)) {
    let stride = target.width() as usize * 4;
    let data = target.data_mut();
    for y in rows {
        let span = y * stride + cols.start * 4..y * stride + cols.end * 4;
        data[span.clone()].copy_from_slice(&src[span.clone()]);
        data[span]
            .iter_mut()
            .skip(3)
            .step_by(4)
            .for_each(|a| *a = 255);
    }
}

fn draw_overlay(
    pixmap: &mut Pixmap,
    f: &Frame,
    items: &[Item],
    i: usize,
    pool: &mut DecoderPool,
    s: &mut Scratch,
    gfx: &mut Graphics,
) -> Result<()> {
    let item = &items[i];
    let clip = item.clip().expect("caller checked for a clip");
    let (x, y, w, h) = frame_px(clip.frame, f.w, f.h);
    if w < 1 || h < 1 {
        return Ok(());
    }
    let anim = animation_at(item, clip.anim, f.t);
    let custom = item.motion.is_some()
        || !item.effects.is_empty()
        || item.blend != Blend::Normal
        || anim.is_some();
    let pose = custom.then(|| math::pose_at(item, f.t - item.start));
    if pose.is_some_and(|p| p.opacity == 0.0 || p.reveal == 0.0) {
        return Ok(());
    }
    if let Some(under) = transitions::held_under(items, i, f.t) {
        let held = f.last_of(&items[under], items[under].end());
        draw_overlay(pixmap, &held, items, under, pool, s, gfx)?;
    }
    let whip = transitions::whip_out(items, i, f.t);
    let Scratch { a, b, tools, .. } = s;
    let (mut alpha, _) = clip_layer(f, item, clip, whip, w, h, pool, a, b, tools)?;
    let enter = transitions::entering(item, f.t);
    let work = &mut tools.work;
    let gain = transitions::on_layer(f, item, a, w, h, &mut alpha, enter, true, work)
        * fade_gain(item, clip, f.t)
        * opacity(clip);
    if gain > 0.001 {
        let mut at = match pose {
            Some(pose) => layer::affine(
                (x as f32, y as f32, w as f32, h as f32),
                (f.w, f.h),
                item.motion.as_ref(),
                pose,
            ),
            None => Transform::from_translate(x as f32, y as f32),
        };
        let mut shown = pose.map_or(1.0, |p| p.reveal);
        let mut visible = gain * pose.map_or(1.0, |p| p.opacity);
        if let Some(m) = anim {
            at = animate(at, (w as f32, h as f32), (f.w, f.h), m);
            (shown, visible) = (shown.min(m.reveal), visible * m.alpha);
            if m.blur > 0.0 {
                work.blur(a, w, h, m.blur * f.h as f32, alpha);
            }
        }
        record_clip(f, gfx, item, a, alpha, visible, (w, h), at, shown);
        let radius = clip.radius * f.w as f32;
        if pose.is_some() {
            let mut img = RgbaImage::from_raw(w, h, std::mem::take(a))
                .expect("decoded pixels match the overlay frame");
            let placed = Placed {
                transform: at,
                opacity: visible,
                reveal: shown,
                radius,
                canvas_h: f.h,
                banded: anim.is_some(),
                faces: Faces::on_clip(f.project, item, clip, f.t, (w, h)),
            };
            let fps = f.project.canvas.fps.max(1.0);
            layer::draw_clip(pixmap, item, &mut img, placed, alpha, f.t, fps);
            *a = img.into_raw();
        } else {
            blit(pixmap.data_mut(), f.w, f.h, a, w, h, x, y, gain, radius);
        }
    }
    Ok(())
}

/// The clip's layer at the frame time. During a whip out it is zoomed by the whip scale and
/// zoom-blurred at half size in `spare`, then scaled back up into `dest`.
fn clip_layer(
    f: &Frame,
    item: &Item,
    clip: &Clip,
    whip: Option<(f64, f64)>,
    w: u32,
    h: u32,
    pool: &mut DecoderPool,
    dest: &mut Vec<u8>,
    spare: &mut Vec<u8>,
    tools: &mut Tools,
) -> Result<(bool, Option<Rect>)> {
    let full = (w, h);
    let Some((p, d)) = whip else {
        return layer(f, item, clip, f.t, 1.0, full, full, pool, dest, tools);
    };
    let half = ((w / 2).max(1), (h / 2).max(1));
    let zoom = fx::whip_scale(p);
    let drawn = layer(f, item, clip, f.t, zoom, full, half, pool, spare, tools)?;
    // Blur along the zoom this frame adds over the previous one.
    let amount = 1.0 - fx::whip_scale(p - f.step / d) / zoom;
    dest.resize(w as usize * h as usize * 4, 0);
    tools
        .work
        .zoom_blur(spare, half.0, half.1, dest, w, h, amount);
    Ok(drawn)
}

/// Decodes `clip` at `t` with its colour, grade, mask and outline, zoomed by `zoom` on top of
/// its own moves. It is framed and decoded for a `size` layer and drawn into `dest` at `out` (the same
/// size, or smaller for effects worked at reduced size). Returns whether it has transparency, and
/// the part of the layer the picture covers (less than all between bars).
fn layer(
    f: &Frame,
    item: &Item,
    clip: &Clip,
    t: f64,
    zoom: f32,
    size: (u32, u32),
    out: (u32, u32),
    pool: &mut DecoderPool,
    dest: &mut Vec<u8>,
    tools: &mut Tools,
) -> Result<(bool, Option<Rect>)> {
    let mut lying = std::mem::take(&mut tools.lying);
    let on_side = clip.turn % 2 == 1;
    let drawn = if on_side { &mut lying } else { &mut *dest };
    let (size, (w, h)) = (math::lying(clip, size), math::lying(clip, out));
    // Canvas pixels to layer pixels, for the dot pitch and the outline width.
    let canvas_h = f.h as f32 * w as f32 / size.0.max(1) as f32;
    let (req, scale, focus) = clip_req(f, item, clip, t, size.0, size.1, pool)?;
    let scale = scale * zoom;
    let (mut alpha, content) = pool.fill_framed(&req, scale, focus, w, h, drawn)?;
    if let Some(hidden) = &f.project.hidden
        && let Some(asset) = f.project.asset(&clip.asset)
    {
        // Past the end of a recording its last frame stays.
        let at = req.src_t.clamp(0.0, asset.duration.max(0.0));
        let place = |r| decode::layer_rect(clip, (req.src_w, req.src_h), size, (scale, focus), r);
        // Sped up, the next picture is more than the one frame away that the covers allow for.
        let off = (req.speed - 1.0).max(0.0) / req.fps.max(1.0);
        crate::hide::cover(hidden, asset, (at, off), drawn, (w, h), place);
    }
    // Before any colour work: the key colour was picked from the picture as shot.
    if let (Some(key), Some(content)) = (&clip.key, content) {
        grade_key::apply(drawn, w as usize, pixel_area(content, w, h), key);
        alpha = true;
    }
    paint(f, clip, drawn, w, h, canvas_h, content, tools)?;
    if let Some(m) = &clip.mask {
        let there = mask_frame(f, m, &req, scale, focus, w, h, pool, &mut tools.mask)?;
        if m.blur > 0.0 {
            // Past the mask's end nobody knows where the person is, and all of it stays sharp.
            if there {
                let area = pixel_area(content.unwrap_or(Rect::FULL), w, h);
                let radius = fx::softness(m.blur) * canvas_h;
                (tools.work).blur_behind(drawn, &tools.mask, (w, h), radius, area);
            }
        } else if there {
            fx::apply_mask(drawn, &tools.mask, w as usize);
            if m.outline > 0.0 {
                tools.work.outline(drawn, w, h, m.outline * canvas_h);
            }
        } else {
            drawn.iter_mut().skip(3).step_by(4).for_each(|a| *a = 0);
        }
        alpha |= clip.cut_out();
    }
    if on_side {
        layer::stand(&lying, (w as usize, h as usize), clip.turn == 1, dest);
    }
    tools.lying = lying;
    let (w, h) = out;
    let around = clip.turn == 2;
    layer::flip(
        dest,
        w as usize,
        clip.flip_x != around,
        clip.flip_y != around,
    );
    // The shape belongs to the clip's box, so mirroring the picture does not mirror it.
    if let Some(shape) = &clip.shape {
        tools.shapes.cut(dest, w, h, shape);
        alpha = true;
    }
    let content = content.map(|c| math::mirrored(math::turned(c, clip.turn), clip));
    if let Some(bounds) = &f.clip_bounds {
        bounds.set(content);
    }
    Ok((alpha, content))
}

/// The colour of one clip's layer: its own tune and filter, its grade, then sharpening. Only
/// `content`, the part of the layer the picture covers, is touched without a grade.
#[allow(clippy::too_many_arguments)]
fn paint(
    f: &Frame,
    clip: &Clip,
    px: &mut [u8],
    w: u32,
    h: u32,
    canvas_h: f32,
    content: Option<Rect>,
    tools: &mut Tools,
) -> Result<()> {
    let file = lut_file(f, clip.filter.as_ref())?;
    let lut = tools
        .luts
        .get(clip.tune.as_ref(), clip.filter.as_ref(), file.as_deref())?;
    let area = pixel_area(content.unwrap_or(Rect::FULL), w, h);
    match &clip.grade {
        Some(g) => Treat::new(g).apply(px, w, h, canvas_h.round() as u32, lut.as_deref()),
        None => {
            if let Some(lut) = &lut {
                lut.apply(px, w as usize, area.clone());
            }
        }
    }
    if let Some(amount) = clip.tune.map(|t| t.sharpen).filter(|&a| a > 0.0) {
        grade::sharpen(px, w as usize, area, amount, &mut tools.spare);
    }
    Ok(())
}

/// The columns and rows of a `w` x `h` layer that `part`, in fractions of it, touches.
fn pixel_area(part: Rect, w: u32, h: u32) -> (Range<usize>, Range<usize>) {
    let side = |from: f32, len: f32, full: u32| {
        let full = full as f32;
        let start = (from * full + 0.01).floor().clamp(0.0, full);
        let end = ((from + len) * full - 0.01).ceil().clamp(start, full);
        start as usize..end as usize
    };
    (side(part.x, part.w, w), side(part.y, part.h, h))
}

/// The `.cube` file a LUT filter reads.
fn lut_file(f: &Frame, filter: Option<&Filter>) -> Result<Option<PathBuf>> {
    let Some(asset) = filter.and_then(Filter::lut) else {
        return Ok(None);
    };
    Ok(Some(asset_source(f.project, f.dir, asset, "filter")?.1))
}

/// The decode request, zoom and focus that put `clip` at `t` into a `w` x `h` layer.
fn clip_req(
    f: &Frame,
    item: &Item,
    clip: &Clip,
    t: f64,
    w: u32,
    h: u32,
    pool: &mut DecoderPool,
) -> Result<(FrameReq, f32, Point)> {
    let (asset, path) = asset_source(f.project, f.dir, &clip.asset, "clip")?;
    let (src_w, src_h) = asset_size(asset, &path, pool)?;
    let local = (t - item.start).clamp(0.0, item.duration);
    let (scale, focus) = math::view_at(clip, local, item.duration);
    let (dec_w, dec_h) = math::decode_size(clip, w, h);
    let bg = f.project.canvas.background;
    // What it lends a crossfade after its cut may be what was cut out: no picture of that, not
    // even the one nearest to its last moment.
    let main = f.project.main().items.windows(2);
    let cut = main
        .filter(|pair| std::ptr::eq(&pair[0], item))
        .find_map(|pair| pair[1].clip()?.over_still.then_some(pair[1].start));
    let shown = cut.map_or(item.duration, |cut| item.duration.min(cut - item.start));
    let req = FrameReq {
        id: item.id.clone(),
        path,
        image: decode::is_image(asset.kind),
        src_w,
        src_h,
        crop: clip.crop.map(|r| decode::source_crop(r, src_w, src_h)),
        src_t: clip.src_in + local * clip.speed,
        src_out: clip.src_out(shown),
        speed: clip.speed.max(0.01),
        fps: f.project.canvas.fps.max(1.0),
        fit: clip.fit,
        focus: clip.focus.unwrap_or(Point::CENTER),
        dec_w,
        dec_h,
        pad: [bg.r, bg.g, bg.b],
        stretch: false,
        optional: false,
    };
    Ok((req, scale, focus))
}

/// Decodes the mask framed exactly like its clip (same request, zoom and focus) into `dest`.
/// Mask time is the clip's source time minus `offset`. False before the mask starts or past its
/// end, where the clip is fully transparent.
fn mask_frame(
    f: &Frame,
    m: &Mask,
    clip: &FrameReq,
    scale: f32,
    focus: Point,
    w: u32,
    h: u32,
    pool: &mut DecoderPool,
    dest: &mut Vec<u8>,
) -> Result<bool> {
    let (asset, path) = asset_source(f.project, f.dir, &m.asset, "mask")?;
    let image = decode::is_image(asset.kind);
    let src_t = clip.src_t - m.offset;
    let before = src_t < -0.5 * clip.speed / clip.fps;
    if !image && (before || (asset.duration > 0.0 && src_t >= asset.duration)) {
        return Ok(false);
    }
    let size = asset_size(asset, &path, pool)?;
    let req = FrameReq {
        id: format!("{}#mask", clip.id),
        path,
        image,
        src_t: src_t.max(0.0),
        src_out: clip.src_out - m.offset,
        pad: [0, 0, 0],
        stretch: size != (clip.src_w, clip.src_h),
        optional: true,
        ..clip.clone()
    };
    pool.fill(&req, scale, focus, w, h, dest)?;
    Ok(true)
}

fn asset_source<'a>(
    project: &'a Project,
    dir: &Path,
    id: &str,
    what: &str,
) -> Result<(&'a Asset, PathBuf)> {
    let asset = project
        .asset(id)
        .ok_or_else(|| anyhow!("{what} uses asset {id:?}, which the project does not have"))?;
    let path = project.asset_path(dir, asset);
    if !path.is_file() {
        bail!(
            "{} does not exist (asset {}). If it moved, `veecut relink` finds it.",
            path.display(),
            asset.id
        );
    }
    Ok((asset, path))
}

fn asset_size(asset: &Asset, path: &Path, pool: &mut DecoderPool) -> Result<(u32, u32)> {
    if asset.width > 0 && asset.height > 0 {
        Ok((asset.width, asset.height))
    } else {
        pool.probe_size(path)
    }
}

fn fade_gain(item: &Item, clip: &Clip, t: f64) -> f32 {
    math::fade_gain(t - item.start, item.duration, clip.fade_in, clip.fade_out)
}

fn opacity(clip: &Clip) -> f32 {
    clip.opacity.clamp(0.0, 1.0)
}

/// Where `frame` lies on a canvas: left, top, width and height in pixels.
pub(crate) fn frame_px(frame: Option<Rect>, canvas_w: u32, canvas_h: u32) -> (i32, i32, u32, u32) {
    let r = frame.unwrap_or(Rect::FULL);
    let x = (r.x * canvas_w as f32).round() as i32;
    let y = (r.y * canvas_h as f32).round() as i32;
    let w = (r.w * canvas_w as f32).round().max(1.0) as u32;
    let h = (r.h * canvas_h as f32).round().max(1.0) as u32;
    (x, y, w, h)
}

/// Draws a full-canvas main-track layer: replaced when opaque, composited over what is already
/// there when it has transparency.
fn put(pixmap: &mut Pixmap, layer: &[u8], alpha: bool, gain: f32) {
    let (w, h) = (pixmap.width(), pixmap.height());
    if alpha {
        blit(pixmap.data_mut(), w, h, layer, w, h, 0, 0, gain, 0.0);
    } else {
        replace_weighted(pixmap.data_mut(), layer, gain);
    }
}

fn replace_weighted(dst: &mut [u8], src: &[u8], gain: f32) {
    let gain = gain.clamp(0.0, 1.0);
    if gain >= 0.999 && src.len() >= dst.len() {
        let n = dst.len() / 4 * 4;
        dst[..n].copy_from_slice(&src[..n]);
        for px in dst[..n].as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
        return;
    }
    let w = (gain * 256.0).round() as u16;
    for (d, s) in dst
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(src.chunks_exact(4))
    {
        d[0] = ((s[0] as u16 * w) >> 8) as u8;
        d[1] = ((s[1] as u16 * w) >> 8) as u8;
        d[2] = ((s[2] as u16 * w) >> 8) as u8;
        d[3] = 255;
    }
}

fn mix2(dst: &mut [u8], a: &[u8], wa: f32, b: &[u8], wb: f32) {
    let wa = (wa.clamp(0.0, 1.0) * 256.0).round() as u16;
    let wb = (wb.clamp(0.0, 1.0) * 256.0).round() as u16;
    for ((d, pa), pb) in dst
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(a.chunks_exact(4))
        .zip(b.chunks_exact(4))
    {
        d[0] = ((pa[0] as u16 * wa + pb[0] as u16 * wb) >> 8).min(255) as u8;
        d[1] = ((pa[1] as u16 * wa + pb[1] as u16 * wb) >> 8).min(255) as u8;
        d[2] = ((pa[2] as u16 * wa + pb[2] as u16 * wb) >> 8).min(255) as u8;
        d[3] = 255;
    }
}

/// `v / 255`, rounded, for v up to 255 * 255.
fn div255(v: u32) -> u32 {
    let v = v + 128;
    (v + (v >> 8)) >> 8
}

/// Straight-alpha source over an opaque destination at (`x`, `y`), with rounded corners.
fn blit(
    dst: &mut [u8],
    dst_w: u32,
    dst_h: u32,
    src: &[u8],
    sw: u32,
    sh: u32,
    x: i32,
    y: i32,
    opacity: f32,
    radius: f32,
) {
    let op = (opacity.clamp(0.0, 1.0) * 255.0).round() as u32;
    if op == 0 || sw == 0 || sh == 0 || src.len() < sw as usize * sh as usize * 4 {
        return;
    }
    let r = radius.max(0.0).min(sw as f32 * 0.5).min(sh as f32 * 0.5);
    let rc = if r >= 0.5 { r.ceil() as i64 } else { 0 };
    let (x, y) = (x as i64, y as i64);
    let (x0, x1) = (x.max(0), (x + sw as i64).min(dst_w as i64));
    let (y0, y1) = (y.max(0), (y + sh as i64).min(dst_h as i64));
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let stride = dst_w as usize * 4;
    let rows = &mut dst[y0 as usize * stride..y1 as usize * stride];
    par_rows(rows, stride, |first, band| {
        for (k, line) in band.chunks_exact_mut(stride).enumerate() {
            let row = y0 + (first + k) as i64 - y;
            let corner_row = row < rc || row >= sh as i64 - rc;
            let src_row =
                &src[row as usize * sw as usize * 4..(row as usize + 1) * sw as usize * 4];
            for dx in x0..x1 {
                let col = dx - x;
                let s = &src_row[col as usize * 4..col as usize * 4 + 4];
                let mut a = s[3] as u32 * op;
                if corner_row && (col < rc || col >= sw as i64 - rc) {
                    a = (a as f32 * corner_coverage(col as u32, row as u32, sw, sh, r)) as u32;
                }
                if a == 0 {
                    continue;
                }
                let d = &mut line[dx as usize * 4..dx as usize * 4 + 4];
                if a >= 255 * 255 {
                    d[..3].copy_from_slice(&s[..3]);
                } else {
                    let wa = div255(a);
                    for c in 0..3 {
                        d[c] = div255(s[c] as u32 * wa + d[c] as u32 * (255 - wa)) as u8;
                    }
                }
                d[3] = 255;
            }
        }
    });
}

pub(super) fn corner_coverage(x: u32, y: u32, w: u32, h: u32, radius: f32) -> f32 {
    let px = x as f32 + 0.5;
    let py = y as f32 + 0.5;
    let cx = if px < radius {
        radius
    } else if px > w as f32 - radius {
        w as f32 - radius
    } else {
        return 1.0;
    };
    let cy = if py < radius {
        radius
    } else if py > h as f32 - radius {
        h as f32 - radius
    } else {
        return 1.0;
    };
    let dx = px - cx;
    let dy = py - cy;
    let dist = (dx * dx + dy * dy).sqrt();
    if dist <= radius - 0.5 {
        1.0
    } else if dist >= radius + 0.5 {
        0.0
    } else {
        (radius + 0.5 - dist).clamp(0.0, 1.0)
    }
}

pub(super) fn apply_dip_flash(data: &mut [u8], black: f32, white: f32) {
    let keep = (1.0 - black).clamp(0.0, 1.0) * (1.0 - white).clamp(0.0, 1.0);
    let add = (white.clamp(0.0, 1.0) * 255.0).round() as u16;
    let k = (keep * 256.0).round() as u16;
    for px in data.as_chunks_mut::<4>().0 {
        px[0] = (((px[0] as u16 * k) >> 8) + add).min(255) as u8;
        px[1] = (((px[1] as u16 * k) >> 8) + add).min(255) as u8;
        px[2] = (((px[2] as u16 * k) >> 8) + add).min(255) as u8;
        px[3] = 255;
    }
}

/// The look, the project's filter, then the vignette, in parallel row bands. The vignette's squared distance is a
/// column term (computed once into `cols`) plus a row term; the arithmetic is otherwise the same
/// per pixel, so the bytes are too.
fn apply_grade(
    data: &mut [u8],
    width: u32,
    height: u32,
    grade: &Grade,
    filter: Option<&ColorLut>,
    cols: &mut Vec<f32>,
) {
    if grade.skip {
        if let Some(filter) = filter {
            let all = (0..width as usize, 0..height as usize);
            filter.apply(data, width as usize, all);
        }
        return;
    }
    let curves = grade.curves.as_ref();
    let map = |px: &[u8; 4]| {
        let rgb = match curves {
            Some(c) => [
                c[0][px[0] as usize],
                c[1][px[1] as usize],
                c[2][px[2] as usize],
            ],
            None => math::map_color(&grade.look, [px[0], px[1], px[2]]),
        };
        filter.map_or(rgb, |filter| filter.map(rgb))
    };
    let stride = width as usize * 4;
    let vig = grade.vignette;
    if vig <= 0.001 {
        par_rows(data, stride, |_, band| {
            for px in band.as_chunks_mut::<4>().0 {
                let [r, g, b] = map(px);
                px[0] = r;
                px[1] = g;
                px[2] = b;
            }
        });
        return;
    }
    let cx = width as f32 * 0.5;
    let cy = height as f32 * 0.5;
    cols.clear();
    cols.extend((0..width).map(|x| {
        let dx = (x as f32 - cx) / cx.max(1.0);
        dx * dx
    }));
    let cols = &*cols;
    par_rows(data, stride, |y0, band| {
        for (k, row) in band.chunks_exact_mut(stride).enumerate() {
            let dy = ((y0 + k) as f32 - cy) / cy.max(1.0);
            let dy2 = dy * dy;
            for (px, dx2) in row.as_chunks_mut::<4>().0.iter_mut().zip(cols) {
                let rgb = map(px);
                let d = (dx2 + dy2).sqrt();
                let v = ((d - 0.45) / 0.9).clamp(0.0, 1.0);
                let m = 1.0 - vig * v * v;
                px[0] = (rgb[0] as f32 * m) as u8;
                px[1] = (rgb[1] as f32 * m) as u8;
                px[2] = (rgb[2] as f32 * m) as u8;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media;
    use crate::project::{
        Anim, Animate, AssetKind, AssetRole, Canvas, ColorKey, Ease, Effect, FilterLook, Fit, Fx,
        KenBurns, Key, LookPreset, LoopAnim, MaskShape, Motion, ShapeMask, Text, Transition, Tune,
        VideoKind, Zoom,
    };

    fn layers(src: &str) -> Project {
        let mut canvas = Canvas::new(96, 96);
        canvas.background = crate::project::Color::BLACK;
        let mut p = Project::new("layers", VideoKind::Explainer, canvas);
        let ops = crate::ops::parse_ops(src).unwrap();
        crate::ops::apply_all(&mut p, &ops).unwrap();
        p
    }

    fn rgb(frame: &Pixmap, x: u32, y: u32) -> [u8; 3] {
        let p = frame.pixel(x, y).unwrap();
        [p.red(), p.green(), p.blue()]
    }

    /// `apply_grade` as it was before row bands: one thread, the vignette's divisions per pixel.
    fn apply_grade_reference(data: &mut [u8], width: u32, height: u32, grade: &Grade) {
        if grade.skip {
            return;
        }
        if let Some(curves) = grade.curves
            && grade.vignette <= 0.001
        {
            for px in data.as_chunks_mut::<4>().0 {
                px[0] = curves[0][px[0] as usize];
                px[1] = curves[1][px[1] as usize];
                px[2] = curves[2][px[2] as usize];
            }
            return;
        }
        let cx = width as f32 * 0.5;
        let cy = height as f32 * 0.5;
        let vig = grade.vignette;
        for y in 0..height {
            for x in 0..width {
                let i = (y as usize * width as usize + x as usize) * 4;
                if i + 2 >= data.len() {
                    return;
                }
                let rgb = if let Some(curves) = grade.curves {
                    [
                        curves[0][data[i] as usize],
                        curves[1][data[i + 1] as usize],
                        curves[2][data[i + 2] as usize],
                    ]
                } else {
                    math::map_color(&grade.look, [data[i], data[i + 1], data[i + 2]])
                };
                let m = if vig <= 0.001 {
                    1.0
                } else {
                    let dx = (x as f32 - cx) / cx.max(1.0);
                    let dy = (y as f32 - cy) / cy.max(1.0);
                    let d = (dx * dx + dy * dy).sqrt();
                    let v = ((d - 0.45) / 0.9).clamp(0.0, 1.0);
                    1.0 - vig * v * v
                };
                data[i] = (rgb[0] as f32 * m) as u8;
                data[i + 1] = (rgb[1] as f32 * m) as u8;
                data[i + 2] = (rgb[2] as f32 * m) as u8;
            }
        }
    }

    #[test]
    fn grade_in_row_bands_matches_the_per_pixel_reference_byte_for_byte() {
        let look = |preset, contrast, vignette| Look {
            preset,
            contrast,
            vignette,
            ..Look::default()
        };
        let looks = [
            look(LookPreset::Warm, 0.1, 0.25),      // curves and vignette
            look(LookPreset::Natural, 0.0, 0.4),    // vignette only
            look(LookPreset::Natural, 0.0, 0.0),    // neither
            look(LookPreset::Warm, 0.1, 0.0),       // curves only
            look(LookPreset::TealOrange, 0.0, 0.3), // mixing look and vignette
            look(LookPreset::TealOrange, 0.0, 0.0), // mixing look only
        ];
        let mut rng = fx::Rng::new(11);
        let mut cols = Vec::new();
        for (w, h) in [(131u32, 77u32), (1920, 1080)] {
            let frame: Vec<u8> = (0..w * h * 4).map(|_| rng.next() as u8).collect();
            for look in &looks {
                let grade = Grade::new(look);
                let mut want = frame.clone();
                apply_grade_reference(&mut want, w, h, &grade);
                let mut got = frame.clone();
                apply_grade(&mut got, w, h, &grade, None, &mut cols);
                let first_diff = want.iter().zip(&got).position(|(a, b)| a != b);
                assert_eq!(first_diff, None, "{w}x{h} {look:?}");
            }
        }
    }

    #[test]
    fn rotated_rect_exposes_its_old_corner_and_step_key_holds() {
        let p = layers(
            r##"[
            {"op":"add_item","track":"broll","item":{"id":"r","start":0,"duration":2,
                "type":"shape","kind":"rect","fill":{"color":"#FFFFFF"},
                "frame":{"x":0.25,"y":0.25,"w":0.5,"h":0.5},
                "motion":{"keys":[{"t":0},{"t":1,"rotate":45,"ease":"step"}]}}}
        ]"##,
        );
        let dir = tempfile::tempdir().unwrap();
        let render = |t| super::super::render_frame(&p, dir.path(), t, 96, 96).unwrap();
        let held = render(0.75);
        assert_eq!(render(0.0).data(), held.data());
        assert_eq!(rgb(&held, 27, 27), [255; 3]);
        let turned = render(1.0);
        assert_eq!(rgb(&turned, 27, 27), [0; 3]);
        assert_eq!(rgb(&turned, 47, 47), [255; 3]);
    }

    #[test]
    fn rounded_rect_wipes_its_gradient_and_ellipse_traces_its_stroke() {
        let p = layers(
            r##"[
            {"op":"add_item","track":"broll","item":{"id":"card","start":0,"duration":1,
                "type":"shape","kind":"rect","radius":0.12,
                "frame":{"x":0.125,"y":0.125,"w":0.75,"h":0.35},
                "fill":{"gradient":{"from":"#FF0000","to":"#0000FF"}},
                "motion":{"keys":[{"t":0,"reveal":0.8}]}}},
            {"op":"add_item","track":"broll","item":{"id":"ring","start":0,"duration":1,
                "type":"shape","kind":"ellipse","frame":{"x":0.25,"y":0.5,"w":0.5,"h":0.4},
                "stroke":{"color":"#FFFFFF","width":0.04},"motion":{"keys":[{"t":0,"reveal":0.5}]}}}
        ]"##,
        );
        let dir = tempfile::tempdir().unwrap();
        let f = super::super::render_frame(&p, dir.path(), 0.0, 96, 96).unwrap();
        assert_eq!(rgb(&f, 12, 12), [0; 3]);
        let [left_r, _, left_b] = rgb(&f, 22, 31);
        let [right_r, _, right_b] = rgb(&f, 64, 31);
        assert!(left_r > left_b && right_b > right_r);
        assert_eq!(rgb(&f, 76, 31), [0; 3]);
        assert_eq!(rgb(&f, 47, 86), [255; 3]);
        assert_eq!(rgb(&f, 47, 48), [0; 3]);
    }

    #[test]
    fn half_reveal_draws_only_the_first_half_of_the_line() {
        let p = layers(
            r##"[
            {"op":"add_item","track":"broll","item":{"id":"l","start":0,"duration":1,
                "type":"shape","kind":"line","frame":{"x":0.125,"y":0.25,"w":0.75,"h":0.5},
                "stroke":{"color":"#FFFFFF","width":0.04},"motion":{"keys":[{"t":0,"reveal":0.5}]}}}
        ]"##,
        );
        let dir = tempfile::tempdir().unwrap();
        let f = super::super::render_frame(&p, dir.path(), 0.0, 96, 96).unwrap();
        assert_eq!(rgb(&f, 14, 48), [255; 3]);
        assert_eq!(rgb(&f, 46, 48), [255; 3]);
        assert_eq!(rgb(&f, 50, 48), [0; 3]);
        assert_eq!(rgb(&f, 82, 48), [0; 3]);
    }

    #[test]
    fn multiply_and_adjust_mix_in_order_inside_their_frames() {
        let p = layers(
            r##"[
            {"op":"add_item","track":"broll","item":{"id":"base","start":0,"duration":1,
                "type":"shape","kind":"rect","fill":{"color":"#FF0000"}}},
            {"op":"add_item","track":"broll","item":{"id":"grey","start":0,"duration":1,
                "type":"shape","kind":"rect","fill":{"color":"#808080"},"blend":"multiply"}},
            {"op":"add_item","track":"broll","item":{"id":"adjust","start":0,"duration":1,
                "type":"adjust","frame":{"x":0.5,"y":0,"w":0.5,"h":1},
                "motion":{"keys":[{"t":0,"opacity":0.5}]},
                "effects":[{"fx":"tone","color":"#0000FF"}]}}
        ]"##,
        );
        let dir = tempfile::tempdir().unwrap();
        let f = super::super::render_frame(&p, dir.path(), 0.0, 96, 96).unwrap();
        assert_eq!(rgb(&f, 20, 40), [128, 0, 0]);
        let [r, g, b] = rgb(&f, 75, 40);
        assert!((63..=65).contains(&r) && g == 0 && (127..=129).contains(&b));
    }

    /// Black and white is for the footage: a red shape on top of it stays red. One with an effect
    /// or a picture over it is a part of what that shows.
    #[test]
    fn a_filter_over_the_edit_leaves_what_is_drawn_on_top_in_colour() {
        let mut p = layers(
            r##"[
            {"op":"add_item","track":"broll","item":{"id":"under","start":0,"duration":1,
                "type":"shape","kind":"rect","frame":{"x":0,"y":0,"w":0.5,"h":0.5},
                "fill":{"color":"#FF0000"}}},
            {"op":"add_item","track":"broll","item":{"id":"effect","start":0,"duration":1,
                "type":"adjust","frame":{"x":0,"y":0,"w":0.5,"h":0.5},
                "effects":[{"fx":"tone","color":"#FF0000"}]}},
            {"op":"add_item","track":"broll","item":{"id":"over","start":0,"duration":1,
                "type":"shape","kind":"rect","frame":{"x":0.5,"y":0.5,"w":0.5,"h":0.5},
                "fill":{"color":"#FF0000"}}}
        ]"##,
        );
        p.canvas.background = crate::project::Color::rgb(40, 90, 200);
        p.look.filter = Some(Filter {
            look: FilterLook::Silver,
            amount: 1.0,
        });
        let dir = tempfile::tempdir().unwrap();
        let f = super::super::render_frame(&p, dir.path(), 0.0, 96, 96).unwrap();
        let grey = |[r, g, b]: [u8; 3]| r.abs_diff(g) < 8 && g.abs_diff(b) < 8;
        assert!(grey(rgb(&f, 72, 24)), "the footage: {:?}", rgb(&f, 72, 24));
        assert!(grey(rgb(&f, 24, 24)), "below: {:?}", rgb(&f, 24, 24));
        assert_eq!(rgb(&f, 72, 72), [255, 0, 0]);
    }

    #[test]
    fn preview_matches_stream_for_keyframed_shape_with_blend_and_effect() {
        let p = layers(
            r##"[
            {"op":"add_item","track":"broll","item":{"id":"paper","start":0,"duration":2,
                "type":"shape","kind":"rect","fill":{"color":"#E2CD73"}}},
            {"op":"add_item","track":"broll","item":{"id":"ink","start":0,"duration":2,
                "type":"shape","kind":"ellipse","frame":{"x":0.2,"y":0.3,"w":0.5,"h":0.4},
                "fill":{"gradient":{"from":"#DF617B","to":"#4B46CF","radial":true}},
                "stroke":{"color":"#EFF9F1","width":0.03},"blend":"multiply",
                "motion":{"keys":[{"t":0,"rotate":-20},{"t":1,"x":0.15,"scale_x":0.7,"rotate":60}]},
                "effects":[{"fx":"grain","amount":0.8,"seed":83}]}}
        ]"##,
        );
        let dir = tempfile::tempdir().unwrap();
        let (t, stream) = super::super::FrameStream::new(&p, dir.path(), 0.0, 96, 96)
            .unwrap()
            .nth(15)
            .unwrap()
            .unwrap();
        let preview = super::super::render_frame(&p, dir.path(), t, 96, 96).unwrap();
        assert_ne!(rgb(&preview, 62, 47), [226, 205, 115]);
        assert_eq!(rgb(&preview, 0, 0), [226, 205, 115]);
        assert_eq!(preview.data(), stream.data());
    }

    #[test]
    fn upper_clip_covers_overlay_text_and_wipes_in_its_local_space() {
        use crate::ops::{self, Op};
        let mut p = layers(
            r##"[
            {"op":"add_item","track":"broll","item":{"id":"word","start":0,"duration":1,
                "type":"text","text":"INK","preset":"plain","style":{"size":0.25,"color":"#FFFFFF"},
                "position":{"x":0.5,"y":0.5}}}
        ]"##,
        );
        let dir = tempfile::tempdir().unwrap();
        let draw = |p: &Project| super::super::render_frame(p, dir.path(), 0.5, 96, 96).unwrap();
        let before = draw(&p);
        assert!((30..65).any(|y| (30..54).any(|x| rgb(&before, x, y)[0] > 0)));
        let path = dir.path().join("ink.png");
        image::RgbaImage::from_pixel(48, 48, image::Rgba([255, 0, 0, 255]))
            .save(&path)
            .unwrap();
        p.assets.push(Asset {
            id: "ink".into(),
            path,
            kind: AssetKind::Image,
            role: AssetRole::Broll,
            duration: 0.0,
            width: 48,
            height: 48,
            fps: 0.0,
            has_audio: false,
        });
        let track = ops::apply(
            &mut p,
            &Op::AddTrack {
                kind: TrackKind::Overlay,
                name: None,
            },
        )
        .unwrap()
        .items
        .pop()
        .unwrap();
        let item = serde_json::from_str(
            r##"{"id":"ink-clip","start":0,"duration":1,
            "type":"clip","asset":"ink","frame":{"x":0.25,"y":0.25,"w":0.5,"h":0.5},
            "effects":[{"fx":"tone","color":"#00FF00"}],
            "motion":{"keys":[{"t":0,"x":0.125,"scale_x":1.5,"reveal":0.5}]}}"##,
        )
        .unwrap();
        ops::apply(&mut p, &Op::AddItem { track, item }).unwrap();
        let after = draw(&p);
        assert!((30..65).all(|y| (30..54).all(|x| rgb(&after, x, y) == [0, 255, 0])));
        assert_eq!(rgb(&after, 65, 32), rgb(&before, 65, 32));
        assert_eq!(rgb(&after, 20, 32), rgb(&before, 20, 32));
    }

    #[test]
    fn pixelate_transition_holds_steps_and_finishes_on_original_clip() {
        let dir = tempfile::tempdir().unwrap();
        let (w, h) = (120u32, 180u32);
        let path = dir.path().join("gradient.png");
        image::RgbaImage::from_fn(w, h, |x, y| image::Rgba([(x * 2) as u8, y as u8, 90, 255]))
            .save(&path)
            .unwrap();
        let mut project = Project::new("pixels", VideoKind::default(), Canvas::new(w, h));
        project.assets.push(Asset {
            id: "gradient".into(),
            path,
            kind: AssetKind::Image,
            role: AssetRole::Broll,
            duration: 0.0,
            width: w,
            height: h,
            fps: 0.0,
            has_audio: false,
        });
        let mut clip = Clip::new("gradient", 0.0);
        clip.transition = Some(crate::project::Transition {
            kind: TransitionKind::Pixelate,
            duration: 0.4,
        });
        project
            .main_mut()
            .items
            .push(Item::new("pixels", 0.0, 1.0, ItemBody::Clip(clip)));
        let render = |p: &Project, t| super::super::render_frame(p, dir.path(), t, w, h).unwrap();
        let early = render(&project, 0.1);
        let held = render(&project, 0.11);
        let late = render(&project, 0.3);
        assert_eq!(
            early.data(),
            held.data(),
            "size must hold between step boundaries"
        );
        let run = |frame: &Pixmap| {
            let first = &frame.data()[..4];
            frame.data()[..w as usize * 4]
                .chunks_exact(4)
                .take_while(|p| *p == first)
                .count()
        };
        assert_eq!(run(&early), fx::pixelate_size(0.25, h));
        assert_eq!(run(&late), fx::pixelate_size(0.75, h));
        assert!(run(&early) > run(&late));
        let end = render(&project, 0.4);
        project.main_mut().items[0].clip_mut().unwrap().transition = None;
        assert_eq!(end.data(), render(&project, 0.4).data());
    }
    /// A white box moving right, drawn by ffmpeg at `w` x `h` (geometry scales with the size).
    fn box_video(path: &Path, w: u32, h: u32, gray: bool) -> Asset {
        let k = w as f64 / 160.0;
        let filter = format!(
            "color=black:s={w}x{h}:r=30:d=1[bg];color=white:s={bw}x{bh}:r=30[b];[bg][b]overlay=x={x}+t*{v}:y={y}:shortest=1",
            x = 20.0 * k,
            v = 60.0 * k,
            y = 25.0 * k,
            bw = 40.0 * k,
            bh = 30.0 * k
        );
        let mut cmd = media::ffmpeg_command().unwrap();
        cmd.args([
            "-y", "-f", "lavfi", "-i", &filter, "-c:v", "ffv1", "-pix_fmt",
        ])
        .arg(if gray { "gray" } else { "yuv444p" })
        .arg(path);
        media::run(&mut cmd).unwrap();
        let id = path.file_stem().unwrap().to_string_lossy().into_owned();
        Asset {
            id,
            path: path.to_path_buf(),
            kind: AssetKind::Video,
            role: if gray {
                AssetRole::Mask
            } else {
                AssetRole::Broll
            },
            duration: 1.0,
            width: w,
            height: h,
            fps: 30.0,
            has_audio: false,
        }
    }

    fn white_mask(frame: &Pixmap) -> Vec<bool> {
        frame.data().chunks_exact(4).map(|p| p[1] >= 128).collect()
    }

    /// A white clip cut out by a half-size mask of a moving box must land exactly where the
    /// full-size box video lands with the same framing, zoom and Ken Burns, including the
    /// mask offset. Past the mask's end the clip is transparent.
    #[test]
    fn mask_frames_exactly_like_its_clip() {
        if media::ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let boxes = box_video(&dir.path().join("box.mkv"), 320, 180, false);
        let mask = box_video(&dir.path().join("mask.mkv"), 160, 90, true);
        let white_path = dir.path().join("white.png");
        image::RgbaImage::from_pixel(320, 180, image::Rgba([255, 255, 255, 255]))
            .save(&white_path)
            .unwrap();
        let white = Asset {
            id: "white".into(),
            path: white_path,
            kind: AssetKind::Image,
            role: AssetRole::Broll,
            duration: 0.0,
            width: 320,
            height: 180,
            fps: 0.0,
            has_audio: false,
        };
        let framed = |asset: &str, src_in: f64| {
            let mut c = Clip::new(asset, src_in);
            c.frame = Some(Rect {
                x: 0.05,
                y: 0.2,
                w: 0.9,
                h: 0.5,
            });
            c.focus = Some(Point::new(0.4, 0.45));
            c.zooms.push(Zoom {
                at: 0.1,
                duration: 2.0,
                scale: 1.3,
                focus: None,
                ease: 0.2,
            });
            c.ken_burns = Some(KenBurns {
                from_scale: 1.0,
                to_scale: 1.15,
                from_focus: None,
                to_focus: Some(Point::new(0.55, 0.5)),
                smooth: false,
                phase: [0.0, 1.0],
            });
            c
        };
        let project_with = |clip: Clip| {
            let mut p = Project::new("mask", VideoKind::Documentary, Canvas::new(180, 320));
            p.canvas.fps = 30.0;
            p.assets = vec![boxes.clone(), mask.clone(), white.clone()];
            p.tracks
                .iter_mut()
                .find(|t| t.id == "broll")
                .unwrap()
                .items
                .push(Item::new("o", 0.0, 1.6, ItemBody::Clip(clip)));
            p
        };
        // The box video plays from 0; the masked clip starts 0.5 s into its (static) source
        // and its mask starts there too.
        let reference = project_with(framed("box", 0.0));
        let mut cut = framed("white", 0.5);
        cut.mask = Some(Mask {
            asset: "mask".into(),
            offset: 0.5,
            outline: 0.0,
            blur: 0.0,
        });
        let masked = project_with(cut);
        for t in [0.0, 0.2, 0.5, 0.8] {
            let a = white_mask(
                &super::super::render_frame(&reference, dir.path(), t, 180, 320).unwrap(),
            );
            let b =
                white_mask(&super::super::render_frame(&masked, dir.path(), t, 180, 320).unwrap());
            let lit = a.iter().filter(|&&v| v).count();
            let differ = a.iter().zip(&b).filter(|(x, y)| x != y).count();
            assert!(lit > 200, "t={t}: the box should be visible ({lit} px)");
            // Only edge pixels may round differently (the mask is scaled up from half size).
            assert!(
                differ * 12 < lit,
                "t={t}: {differ} of {lit} pixels disagree"
            );
        }
        // The mask is one second long: from source 1.5 s on the clip is fully transparent.
        let late = render_frame_ok(&masked, dir.path(), 1.2);
        assert!(
            white_mask(&late).iter().all(|&v| !v),
            "past the mask end must be transparent"
        );
    }

    fn render_frame_ok(p: &Project, dir: &Path, t: f64) -> Pixmap {
        super::super::render_frame(p, dir, t, 180, 320).unwrap()
    }

    /// A picture asset made from `img`, saved in `dir`.
    fn picture(dir: &Path, id: &str, img: &RgbaImage) -> Asset {
        let path = dir.join(format!("{id}.png"));
        img.save(&path).unwrap();
        Asset {
            id: id.into(),
            path,
            kind: AssetKind::Image,
            role: AssetRole::Broll,
            duration: 0.0,
            width: img.width(),
            height: img.height(),
            fps: 0.0,
            has_audio: false,
        }
    }

    /// Two patches of skin with the same spots; the project knows a face on the left one only.
    #[test]
    fn smooth_skin_follows_the_face_through_what_is_done_to_the_clip() {
        use crate::project::{Adjust, Effect, FaceSample, Fx, Zoom};
        let dir = tempfile::tempdir().unwrap();
        let shot = RgbaImage::from_fn(480, 360, |x, y| {
            if (170..310).contains(&x) {
                return image::Rgba([20, 40, 80, 255]);
            }
            // Soft spots, ten pixels from one to the next.
            let wave = |v: u32| (v as f32 * 0.2 * std::f32::consts::PI).sin();
            let spot = 1.0 + 0.08 * wave(x) * wave(y);
            let [r, g, b] = [174.0, 121.0, 89.0].map(|c: f32| (c * spot) as u8);
            image::Rgba([r, g, b, 255])
        });
        let skin = |amount: f32| Effect {
            fx: Fx::SmoothSkin,
            amount,
            size: 0.0,
            speed: 0.0,
            color: None,
            seed: 0,
        };
        let mut p = still(dir.path(), (480, 360), &shot);
        let face = FaceSample {
            t: 0.0,
            x: 0.06,
            y: 0.3,
            w: 0.225,
            h: 0.3,
        };
        p.faces.insert("still".into(), vec![face]);
        // How uneven the picture is around `x`, half way down.
        let uneven = |frame: &Pixmap, x: u32| {
            let side = (x - 30..x + 30).map(|x| f32::from(rgb(frame, x, 183)[1]));
            let mean = side.clone().sum::<f32>() / 60.0;
            side.map(|v| (v - mean).abs()).sum::<f32>() / 60.0
        };
        type Change = fn(&mut Clip);
        let cases: [(&str, Change, u32, u32); 3] = [
            ("as it is", |_| {}, 80, 400),
            ("mirrored", |c| c.flip_x = true, 400, 80),
            (
                "zoomed",
                |c| {
                    c.zooms.push(Zoom {
                        at: 0.0,
                        duration: 2.0,
                        scale: 1.2,
                        focus: None,
                        ease: 0.0,
                    })
                },
                48,
                432,
            ),
        ];
        for (name, change, near, far) in cases {
            let mut p = p.clone();
            edit(&mut p, change);
            let plain = frame(&p, dir.path(), 0.5);
            let mut own = p.clone();
            own.main_mut().items[0].effects.push(skin(1.0));
            let mut whole = p.clone();
            let mut over = Item::new("fx", 0.0, 2.0, ItemBody::Adjust(Adjust::default()));
            over.effects.push(skin(1.0));
            let top = (whole.tracks.iter()).position(|t| t.kind == TrackKind::Overlay);
            whole.tracks[top.unwrap()].items.push(over);
            for (way, p) in [("on the clip", own), ("over the picture", whole)] {
                p.validate().unwrap();
                let seen = frame(&p, dir.path(), 0.5);
                let (before, after) = (uneven(&plain, near), uneven(&seen, near));
                assert!(
                    after < 0.6 * before,
                    "{name}, {way}: {before} became {after}"
                );
                assert_eq!(
                    uneven(&plain, far),
                    uneven(&seen, far),
                    "{name}, {way}: the other patch"
                );
                let (_, stream) = super::super::FrameStream::new(&p, dir.path(), 0.0, 480, 360)
                    .unwrap()
                    .nth(15)
                    .unwrap()
                    .unwrap();
                assert_eq!(seen.data(), stream.data(), "{name}, {way}: the export");
            }
        }
    }

    /// Behind a red person the stripes melt into one grey. No red glows around them, they stay as
    /// they were, and so do the bars beside the picture.
    #[test]
    fn a_blurred_background_takes_nothing_from_the_person_or_the_bars() {
        let dir = tempfile::tempdir().unwrap();
        let inside = |x: u32, y: u32| (60..100).contains(&x) && y >= 40;
        let shot = RgbaImage::from_fn(160, 160, |x, y| {
            image::Rgba(match (inside(x, y), x / 2 % 2) {
                (true, _) => [220, 30, 30, 255],
                (_, 0) => [40, 40, 40, 255],
                _ => [200, 200, 200, 255],
            })
        });
        let mask = RgbaImage::from_fn(160, 160, |x, y| {
            let v = if inside(x, y) { 255 } else { 0 };
            image::Rgba([v, v, v, 255])
        });
        let mut p = still(dir.path(), (240, 160), &shot);
        p.canvas.background = crate::project::Color::rgb(0, 0, 200);
        p.assets.push(picture(dir.path(), "mask", &mask));
        let clip = p.main_mut().items[0].clip_mut().unwrap();
        clip.fit = Fit::Contain;
        clip.mask = Some(Mask {
            asset: "mask".into(),
            offset: 0.0,
            outline: 0.0,
            blur: 0.5,
        });
        p.validate().unwrap();
        let seen = super::super::render_frame(&p, dir.path(), 0.5, 240, 160).unwrap();
        // The picture stands between two bars of 40 pixels.
        for (x, y) in [(2, 80), (38, 80), (202, 10), (237, 150)] {
            assert_eq!(rgb(&seen, x, y), [0, 0, 200], "{x}, {y}");
        }
        for x in 103..137 {
            let [r, g, b] = rgb(&seen, x, 100);
            assert!(
                r > 200 && g < 50 && b < 50,
                "the person at {x}: {r} {g} {b}"
            );
        }
        for x in (44..96).chain(144..196) {
            let [r, g, b] = rgb(&seen, x, 100).map(i32::from);
            assert!((r - 120).abs() < 20, "still striped at {x}: {r} {g} {b}");
            assert!((r - g).abs() < 6 && (r - b).abs() < 6, "{x}: {r} {g} {b}");
        }
    }

    /// A project of `canvas` pixels on black whose main track shows `img` for two seconds as
    /// item "c".
    fn still(dir: &Path, canvas: (u32, u32), img: &RgbaImage) -> Project {
        let mut p = layers("[]");
        p.canvas = Canvas::new(canvas.0, canvas.1);
        p.assets.push(picture(dir, "still", img));
        p.main_mut().items.push(Item::new(
            "c",
            0.0,
            2.0,
            ItemBody::Clip(Clip::new("still", 0.0)),
        ));
        p
    }

    fn edit(p: &mut Project, f: impl FnOnce(&mut Clip)) {
        f(p.main_mut().items[0].clip_mut().unwrap());
    }

    fn frame(p: &Project, dir: &Path, t: f64) -> Pixmap {
        super::super::render_frame(p, dir, t, p.canvas.width, p.canvas.height).unwrap()
    }

    fn near(got: [u8; 3], want: [u8; 3]) -> bool {
        got.iter().zip(want).all(|(&a, b)| a.abs_diff(b) <= 4)
    }

    const RED: [u8; 3] = [220, 30, 30];
    const GREEN: [u8; 3] = [30, 200, 60];
    const BLUE: [u8; 3] = [30, 60, 220];
    const WHITE: [u8; 3] = [240, 240, 240];

    /// Red top left, green top right, blue bottom left, white bottom right.
    fn quarters(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| {
            let [r, g, b] = match (x < w / 2, y < h / 2) {
                (true, true) => RED,
                (false, true) => GREEN,
                (true, false) => BLUE,
                (false, false) => WHITE,
            };
            image::Rgba([r, g, b, 255])
        })
    }

    #[test]
    fn a_clip_mirrors_both_ways() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = still(dir.path(), (64, 64), &quarters(64, 64));
        let corners = |p: &Project| {
            let f = frame(p, dir.path(), 0.5);
            [
                rgb(&f, 8, 8),
                rgb(&f, 56, 8),
                rgb(&f, 8, 56),
                rgb(&f, 56, 56),
            ]
        };
        assert_eq!(corners(&p), [RED, GREEN, BLUE, WHITE]);
        edit(&mut p, |c| c.flip_x = true);
        assert_eq!(corners(&p), [GREEN, RED, WHITE, BLUE]);
        edit(&mut p, |c| c.flip_y = true);
        assert_eq!(corners(&p), [WHITE, BLUE, GREEN, RED]);
    }

    #[test]
    fn a_clip_filmed_on_its_side_is_turned_upright_and_fills_the_picture() {
        let dir = tempfile::tempdir().unwrap();
        // Twice as wide as high, in a picture twice as high as wide.
        let mut p = still(dir.path(), (64, 128), &quarters(128, 64));
        let corners = |p: &Project| {
            let f = frame(p, dir.path(), 0.5);
            [
                rgb(&f, 2, 2),
                rgb(&f, 61, 2),
                rgb(&f, 2, 125),
                rgb(&f, 61, 125),
            ]
        };
        edit(&mut p, |c| c.turn = 1);
        assert_eq!(corners(&p), [BLUE, RED, WHITE, GREEN]);
        // Mirrored as it stands, not as it was filmed.
        edit(&mut p, |c| c.flip_x = true);
        assert_eq!(corners(&p), [RED, BLUE, GREEN, WHITE]);
        edit(&mut p, |c| (c.turn, c.flip_x) = (3, false));
        assert_eq!(corners(&p), [GREEN, WHITE, RED, BLUE]);
        // On its head it is cropped as before: the middle half of its width.
        edit(&mut p, |c| c.turn = 2);
        assert_eq!(corners(&p), [WHITE, BLUE, GREEN, RED]);
        edit(&mut p, |c| c.turn = 4);
        assert!(p.validate().is_err());
    }

    #[test]
    fn crop_cuts_before_the_fit_and_focus_stays_on_its_spot() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = still(dir.path(), (64, 64), &quarters(128, 128));
        edit(&mut p, |c| {
            c.crop = Some(Rect {
                x: 0.5,
                y: 0.0,
                w: 0.5,
                h: 0.5,
            })
        });
        let f = frame(&p, dir.path(), 0.5);
        for (x, y) in [(2, 2), (61, 2), (2, 61), (61, 61), (32, 32)] {
            assert_eq!(rgb(&f, x, y), GREEN);
        }

        // A wide picture with a dot at 0.7 across, in a square: the focus keeps the dot in the
        // middle, with and without a crop around it.
        let dot = RgbaImage::from_fn(256, 64, |x, y| {
            let on = x.abs_diff(179) < 6 && y.abs_diff(32) < 6;
            image::Rgba(if on { [255; 4] } else { [0, 0, 0, 255] })
        });
        let mut p = still(dir.path(), (64, 64), &dot);
        edit(&mut p, |c| c.focus = Some(Point::new(0.7, 0.5)));
        assert_eq!(rgb(&frame(&p, dir.path(), 0.5), 32, 32), [255; 3]);
        edit(&mut p, |c| {
            c.crop = Some(Rect {
                x: 0.25,
                y: 0.0,
                w: 0.6,
                h: 1.0,
            })
        });
        assert_eq!(rgb(&frame(&p, dir.path(), 0.5), 32, 32), [255; 3]);
        // Fitted inside, the same crop shows its own left edge and bars above and below.
        edit(&mut p, |c| c.fit = Fit::Contain);
        let f = frame(&p, dir.path(), 0.5);
        assert_eq!(rgb(&f, 32, 2), [0; 3]);
        // The dot is (179 - 64) / 153.6 of the way across the cropped part.
        assert_eq!(rgb(&f, 48, 32), [255; 3]);
    }

    #[test]
    fn a_filter_colours_the_clip_by_its_amount_and_leaves_the_bars() {
        let dir = tempfile::tempdir().unwrap();
        let flat = RgbaImage::from_pixel(64, 32, image::Rgba([90, 140, 200, 255]));
        let mut p = still(dir.path(), (64, 64), &flat);
        p.canvas.background = crate::project::Color::rgb(40, 40, 40);
        edit(&mut p, |c| c.fit = Fit::Contain);
        let mut at = |amount: f32| {
            edit(&mut p, |c| {
                c.filter = Some(Filter {
                    look: FilterLook::Cinema,
                    amount,
                })
            });
            let f = frame(&p, dir.path(), 0.5);
            assert_eq!(rgb(&f, 32, 4), [40; 3], "the bars are not the clip");
            rgb(&f, 32, 32)
        };
        let (none, half, full) = (at(0.0), at(0.5), at(1.0));
        assert_eq!(none, [90, 140, 200]);
        assert_ne!(full, none);
        for c in 0..3 {
            let want = (none[c] as i32 + full[c] as i32) / 2;
            assert!(
                (half[c] as i32 - want).abs() <= 1,
                "{none:?} {half:?} {full:?}"
            );
        }
        // The same look over the whole edit colours the bars too.
        edit(&mut p, |c| c.filter = None);
        p.look.filter = Some(Filter {
            look: FilterLook::Cinema,
            amount: 1.0,
        });
        let f = frame(&p, dir.path(), 0.5);
        assert_eq!(rgb(&f, 32, 32), full);
        assert_ne!(rgb(&f, 32, 4), [40; 3]);
    }

    #[test]
    fn a_cube_file_and_tune_work_on_a_clip_and_sharpen_raises_edges() {
        let dir = tempfile::tempdir().unwrap();
        let split = RgbaImage::from_fn(64, 64, |x, _| {
            image::Rgba(if x < 32 {
                [90, 90, 90, 255]
            } else {
                [170, 170, 170, 255]
            })
        });
        let mut p = still(dir.path(), (64, 64), &split);
        // Every color to its negative.
        let cube = dir.path().join("negative.cube");
        let mut text = "LUT_3D_SIZE 2\n".to_string();
        for i in 0..8 {
            let v = |bit: i32| 1 - ((i >> bit) & 1);
            text += &format!("{} {} {}\n", v(0), v(1), v(2));
        }
        std::fs::write(&cube, text).unwrap();
        let info = media::probe(&cube).unwrap();
        assert_eq!(info.kind, AssetKind::Lut);
        p.assets.push(Asset {
            id: "lut".into(),
            path: cube,
            kind: AssetKind::Lut,
            role: AssetRole::Image,
            duration: 0.0,
            width: 0,
            height: 0,
            fps: 0.0,
            has_audio: false,
        });
        edit(&mut p, |c| {
            c.filter = Some(Filter {
                look: FilterLook::Lut {
                    asset: "lut".into(),
                },
                amount: 1.0,
            })
        });
        let f = frame(&p, dir.path(), 0.5);
        assert!(near(rgb(&f, 8, 8), [165; 3]) && near(rgb(&f, 56, 8), [85; 3]));

        edit(&mut p, |c| {
            c.filter = None;
            c.tune = Some(Tune {
                sharpen: 1.0,
                ..Tune::default()
            });
        });
        let f = frame(&p, dir.path(), 0.5);
        assert_eq!((rgb(&f, 8, 8), rgb(&f, 56, 8)), ([90; 3], [170; 3]));
        assert!(rgb(&f, 31, 8)[0] < 70 && rgb(&f, 32, 8)[0] > 190);
    }

    #[test]
    fn a_keyed_screen_shows_what_is_below_without_a_green_rim() {
        let dir = tempfile::tempdir().unwrap();
        // A screen lit unevenly, a soft edge, then skin.
        let skin = [224.0, 172.0, 136.0];
        let shot = RgbaImage::from_fn(96, 96, |x, y| {
            let light = 0.5 + y as f32 / 96.0;
            let screen = [0.0, 177.0, 64.0].map(|c| (c * light).min(255.0));
            let mix = ((x as f32 - 44.0) / 8.0).clamp(0.0, 1.0);
            let [r, g, b] =
                std::array::from_fn(|c| (screen[c] + (skin[c] - screen[c]) * mix) as u8);
            image::Rgba([r, g, b, 255])
        });
        let mut p = still(dir.path(), (96, 96), &shot);
        p.canvas.background = crate::project::Color::rgb(20, 20, 90);
        edit(&mut p, |c| c.key = Some(ColorKey::default()));
        let f = frame(&p, dir.path(), 0.5);
        for y in [2, 30, 60, 93] {
            assert_eq!(rgb(&f, 8, y), [20, 20, 90], "screen at row {y}");
            assert_eq!(rgb(&f, 80, y), [224, 172, 136], "skin at row {y}");
            for x in 40..56 {
                let [r, g, b] = rgb(&f, x, y);
                assert!(g <= r.max(b) + 6, "green rim at {x},{y}: {r} {g} {b}");
            }
        }
    }

    #[test]
    fn a_shape_cuts_the_clip_and_what_is_below_shows() {
        let dir = tempfile::tempdir().unwrap();
        let flat = RgbaImage::from_pixel(96, 96, image::Rgba([220, 30, 30, 255]));
        let mut p = still(dir.path(), (96, 96), &flat);
        let half = |kind| ShapeMask {
            kind,
            width: 0.5,
            height: 0.5,
            ..ShapeMask::default()
        };
        let mut at = |shape: ShapeMask, x, y| {
            edit(&mut p, |c| c.shape = Some(shape));
            rgb(&frame(&p, dir.path(), 0.5), x, y)[0]
        };
        // The middle, a corner of the shape's box, and the frame's corner.
        for (kind, box_corner) in [
            (MaskShape::Circle, 0),
            (MaskShape::Rect, 220),
            (MaskShape::Heart, 0),
            (MaskShape::Star, 0),
        ] {
            assert_eq!(at(half(kind), 48, 48), 220, "{kind:?}");
            assert_eq!(at(half(kind), 26, 70), box_corner, "{kind:?}");
            assert_eq!(at(half(kind), 2, 2), 0, "{kind:?}");
            let inverted = ShapeMask {
                invert: true,
                ..half(kind)
            };
            assert_eq!(at(inverted, 48, 48), 0, "{kind:?}");
            assert_eq!(at(inverted, 2, 2), 220, "{kind:?}");
        }
        // A band reaches the sides; a half is all that is above its line.
        let band = half(MaskShape::Band);
        assert_eq!(
            (at(band, 2, 48), at(band, 93, 48), at(band, 48, 8)),
            (220, 220, 0)
        );
        let top = half(MaskShape::Half);
        assert_eq!((at(top, 48, 4), at(top, 48, 90)), (220, 0));
        // Turned a quarter, above becomes right.
        let turned = ShapeMask {
            rotate: 90.0,
            ..top
        };
        assert_eq!((at(turned, 4, 48), at(turned, 90, 48)), (0, 220));
        // A soft edge is half way on the line and still solid well inside.
        let soft = ShapeMask {
            feather: 1.0,
            ..half(MaskShape::Rect)
        };
        let edge = at(soft, 24, 48);
        assert!((90..130).contains(&edge), "{edge}");
        assert_eq!(at(soft, 48, 48), 220);
        assert!(at(soft, 21, 48) > 0, "the fade reaches outside");
    }

    #[test]
    fn blends_match_the_w3c_formulas() {
        let dir = tempfile::tempdir().unwrap();
        let below = RgbaImage::from_pixel(32, 32, image::Rgba([100, 60, 200, 255]));
        let above = RgbaImage::from_pixel(32, 32, image::Rgba([60, 180, 128, 255]));
        let mut p = still(dir.path(), (32, 32), &below);
        p.assets.push(picture(dir.path(), "above", &above));
        let broll = p.tracks.iter().position(|t| t.id == "broll").unwrap();
        p.tracks[broll].items.push(Item::new(
            "o",
            0.0,
            2.0,
            ItemBody::Clip(Clip::new("above", 0.0)),
        ));
        // Worked by hand from the W3C compositing formulas.
        for (blend, want) in [
            (Blend::Darken, [60, 60, 128]),
            (Blend::Lighten, [100, 180, 200]),
            (Blend::ColorDodge, [131, 204, 255]),
            (Blend::ColorBurn, [0, 0, 145]),
            (Blend::HardLight, [47, 140, 200]),
            (Blend::SoftLight, [68, 86, 200]),
            (Blend::Difference, [40, 120, 72]),
            (Blend::Exclusion, [113, 155, 127]),
            (Blend::Hue, [0, 134, 76]),
            (Blend::Saturation, [98, 64, 184]),
            (Blend::Color, [9, 129, 77]),
            (Blend::Luminosity, [151, 111, 251]),
        ] {
            p.tracks[broll].items[0].blend = blend;
            let got = rgb(&frame(&p, dir.path(), 0.5), 16, 16);
            let off = got.iter().zip(want).map(|(&a, b)| a.abs_diff(b)).max();
            assert!(off <= Some(3), "{blend:?}: {got:?}, not {want:?}");
        }
    }

    #[test]
    fn the_new_shapes_fill_their_box() {
        let dir = tempfile::tempdir().unwrap();
        // Points inside and outside each, in a box from 16 to 112 of 128.
        for (kind, inside, outside) in [
            ("arrow", [(30, 64), (100, 64)], [(30, 24), (110, 24)]),
            ("triangle", [(64, 40), (30, 104)], [(24, 30), (104, 30)]),
            ("star", [(64, 30), (64, 64)], [(24, 24), (64, 108)]),
            ("heart", [(40, 40), (64, 96)], [(64, 18), (22, 104)]),
            ("bubble", [(64, 40), (35, 104)], [(100, 104), (18, 18)]),
        ] {
            let mut p = layers(&format!(
                r##"[{{"op":"add_item","track":"broll","item":{{"id":"s","start":0,"duration":1,
                    "type":"shape","kind":"{kind}","fill":{{"color":"#FFFFFF"}},
                    "frame":{{"x":0.125,"y":0.125,"w":0.75,"h":0.75}}}}}}]"##
            ));
            p.canvas = Canvas::new(128, 128);
            let f = super::super::render_frame(&p, dir.path(), 0.0, 128, 128).unwrap();
            for (x, y) in inside {
                assert_eq!(rgb(&f, x, y), [255; 3], "{kind} at {x},{y}");
            }
            for (x, y) in outside {
                assert_eq!(rgb(&f, x, y), [0; 3], "{kind} at {x},{y}");
            }
        }
    }

    fn keys(scale: f32, rotate: f32, x: f32) -> Option<Motion> {
        Some(Motion {
            keys: vec![Key {
                t: 0.0,
                x,
                y: 0.0,
                scale,
                scale_x: 1.0,
                rotate,
                opacity: 1.0,
                reveal: 1.0,
                ease: Ease::default(),
            }],
            ..Motion::default()
        })
    }

    #[test]
    fn the_main_clip_moves_and_takes_effects() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = still(dir.path(), (64, 64), &quarters(64, 64));
        p.canvas.background = crate::project::Color::rgb(9, 9, 9);
        p.main_mut().items[0].motion = keys(0.5, 0.0, 0.0);
        let f = frame(&p, dir.path(), 0.5);
        assert_eq!(rgb(&f, 4, 4), [9; 3]);
        assert_eq!((rgb(&f, 20, 20), rgb(&f, 44, 44)), (RED, WHITE));
        p.main_mut().items[0].motion = keys(1.0, 90.0, 0.25);
        let f = frame(&p, dir.path(), 0.5);
        // Turned a quarter clockwise, bottom left comes to the top left, then 16 px right.
        assert_eq!(rgb(&f, 8, 8), [9; 3]);
        assert_eq!((rgb(&f, 24, 8), rgb(&f, 56, 8)), (BLUE, RED));
        p.main_mut().items[0].motion = None;
        p.main_mut().items[0].effects = vec![Effect {
            fx: Fx::Tone,
            amount: 1.0,
            size: 0.0,
            speed: 0.0,
            seed: 0,
            color: Some(crate::project::Color::rgb(0, 0, 0)),
        }];
        let f = frame(&p, dir.path(), 0.5);
        assert_eq!(rgb(&f, 8, 8), [0; 3]);
    }

    #[test]
    fn a_backdrop_fills_bars_and_gaps_and_fades_with_the_clip() {
        let dir = tempfile::tempdir().unwrap();
        // A wide picture, red left and blue right, fitted into a square.
        let wide = RgbaImage::from_fn(128, 64, |x, _| {
            let [r, g, b] = if x < 64 { RED } else { BLUE };
            image::Rgba([r, g, b, 255])
        });
        let mut p = still(dir.path(), (128, 128), &wide);
        p.canvas.background = crate::project::Color::rgb(9, 9, 9);
        edit(&mut p, |c| c.fit = Fit::Contain);
        assert_eq!(rgb(&frame(&p, dir.path(), 0.5), 64, 8), [9; 3]);

        p.canvas.backdrop = Some(Backdrop::Blur { amount: 1.0 });
        let f = frame(&p, dir.path(), 0.5);
        // The picture is untouched; the bars are a soft mix of both colors.
        assert_eq!((rgb(&f, 8, 64), rgb(&f, 120, 64)), (RED, BLUE));
        assert_eq!((rgb(&f, 8, 40), rgb(&f, 8, 87)), (RED, RED));
        let [r, _, b] = rgb(&f, 64, 8);
        assert!((60..200).contains(&r) && (60..200).contains(&b), "{r} {b}");
        assert!(rgb(&f, 2, 8)[0] > rgb(&f, 125, 8)[0] + 60);

        p.canvas.backdrop = Some(Backdrop::Gradient {
            from: crate::project::Color::rgb(0, 0, 0),
            to: crate::project::Color::rgb(0, 200, 0),
            angle: 90.0,
        });
        let f = frame(&p, dir.path(), 0.5);
        assert!(rgb(&f, 64, 2)[1] < 10 && rgb(&f, 64, 125)[1] > 190);
        assert_eq!(rgb(&f, 8, 64), RED);

        let green = RgbaImage::from_pixel(32, 32, image::Rgba([0, 250, 0, 255]));
        p.assets.push(picture(dir.path(), "wall", &green));
        p.canvas.backdrop = Some(Backdrop::Image {
            asset: "wall".into(),
        });
        let f = frame(&p, dir.path(), 0.5);
        assert_eq!((rgb(&f, 64, 8), rgb(&f, 8, 64)), ([0, 250, 0], RED));
        // Half way into a fade, bars and picture are both half way from black.
        edit(&mut p, |c| c.fade_in = 1.0);
        let f = frame(&p, dir.path(), 0.5);
        assert!(near(rgb(&f, 64, 8), [0, 125, 0]), "{:?}", rgb(&f, 64, 8));
        assert!(near(rgb(&f, 8, 64), [110, 15, 15]), "{:?}", rgb(&f, 8, 64));
        // After the clip ends the picture backdrop is all there is.
        p.main_mut().items.push(Item::new(
            "late",
            3.0,
            1.0,
            ItemBody::Clip(Clip::new("still", 0.0)),
        ));
        assert_eq!(rgb(&frame(&p, dir.path(), 2.5), 64, 64), [0, 250, 0]);
    }

    #[test]
    fn the_moving_background_stands_behind_a_picture_somebody_adds() {
        let dir = tempfile::tempdir().unwrap();
        let flat = RgbaImage::from_pixel(64, 64, image::Rgba([0, 250, 0, 255]));
        let mut p = still(dir.path(), (64, 64), &flat);
        let ends = p.main().items[0].end();
        crate::recipes::lay_scenery(&mut p, &["money"], &[0.0], ends + 2.0).unwrap();
        assert_eq!(rgb(&frame(&p, dir.path(), 0.5), 32, 32), [0, 250, 0]);
        let after = |p: &Project| frame(p, dir.path(), ends + 1.0);
        assert_ne!(rgb(&after(&p), 32, 32), [0, 250, 0]);
        assert_eq!(p.duration(), ends);
        // The bright disc is as wide as it is high, also once the video has another shape.
        p.canvas.width = 128;
        let wide = after(&p);
        let bright = |x: u32, y: u32| rgb(&wide, x, y)[0] > 150;
        let across = (0..64)
            .map(|y| (0..128).filter(|&x| bright(x, y)).count())
            .max();
        let down = (0..128)
            .map(|x| (0..64).filter(|&y| bright(x, y)).count())
            .max();
        assert!(
            down.unwrap().abs_diff(across.unwrap()) <= 1,
            "{across:?} {down:?}"
        );
        // A plain background somebody chooses is plain.
        p.canvas.backdrop = None;
        p.canvas.background = crate::project::Color::WHITE;
        assert!(after(&p).data().iter().all(|value| *value == 255));
    }

    #[test]
    fn a_crossfade_mixes_moved_and_keyed_clips_as_whole_frames() {
        let dir = tempfile::tempdir().unwrap();
        let flat = |c: [u8; 3]| RgbaImage::from_pixel(64, 64, image::Rgba([c[0], c[1], c[2], 255]));
        let mut p = still(dir.path(), (64, 64), &flat(RED));
        p.assets.push(picture(dir.path(), "next", &flat(BLUE)));
        let mut next = Clip::new("next", 0.0);
        next.transition = Some(Transition {
            kind: TransitionKind::Crossfade,
            duration: 1.0,
        });
        p.main_mut()
            .items
            .push(Item::new("n", 1.0, 2.0, ItemBody::Clip(next)));
        p.main_mut().items[0].motion = keys(0.5, 0.0, 0.0);
        let f = frame(&p, dir.path(), 1.5);
        // Where the first clip is shrunk away, black mixes with the second.
        assert!(near(rgb(&f, 4, 4), [15, 30, 110]), "{:?}", rgb(&f, 4, 4));
        assert!(
            near(rgb(&f, 32, 32), [125, 45, 125]),
            "{:?}",
            rgb(&f, 32, 32)
        );
    }

    /// Two seconds of a grey person, one of a red slip that was cut out, two of a blue person.
    fn slip(dir: &Path, rate: &str, more: &str) -> Project {
        let file = dir.join(format!("talk-{rate}{}.mp4", more.len()));
        let mut cmd = media::ffmpeg_command().unwrap();
        for (color, seconds) in [("gray", 2), ("red", 1), ("blue", 2)] {
            let picture = format!("color=c={color}:s=64x64:r={rate}:d={seconds}");
            cmd.args(["-f", "lavfi", "-i", &picture]);
        }
        cmd.args(["-filter_complex", &format!("concat=n=3{more}")]);
        cmd.args(["-y", "-fps_mode", "vfr", "-pix_fmt", "yuv420p"]);
        media::run(cmd.arg(&file)).unwrap();
        let mut p = still(dir, (64, 64), &RgbaImage::new(64, 64));
        (p.assets[0].path, p.assets[0].kind) = (file, AssetKind::Video);
        (p.assets[0].duration, p.assets[0].fps) = (5.0, rate.parse().unwrap());
        p
    }

    /// Puts `kind` on the cut of `p` and looks for red in the pictures around it.
    fn shows_no_red(p: &Project, dir: &Path, kind: TransitionKind, what: &str) {
        let mut p = p.clone();
        let (cut, end) = (p.main().items[1].start, p.duration());
        let duration = kind.usual_length(30.0);
        let every = crate::ops::every_cut(&p, Some(&Transition { kind, duration }));
        crate::ops::apply_all(&mut p, &every.ops).unwrap();
        assert_eq!((every.cuts, p.duration()), (1, end), "{what}: {kind:?}");
        let frames = crate::render::FrameStream::new(&p, dir, cut - 0.5, 64, 64).unwrap();
        for frame in frames.take(36) {
            let (t, frame) = frame.unwrap();
            for px in frame.pixels() {
                let (red, blue) = (px.red(), px.blue());
                assert!(
                    red <= blue.saturating_add(8),
                    "{what}: {kind:?} at {t}: {px:?}"
                );
            }
        }
    }

    #[test]
    fn no_transition_shows_what_was_cut_out() {
        if media::ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        // White, light and turned colours have red in them.
        let kinds = || TransitionKind::ALL.iter().filter(|kind| !kind.flashes());
        let clip = |p: &Project, id: &str, from: f64, speed: f64, length: f64| {
            let mut clip = Clip::new(p.assets[0].id.clone(), from);
            clip.speed = speed;
            Item::new(id, 0.0, length, ItemBody::Clip(clip))
        };
        let mut p = slip(dir.path(), "30", "");
        p.main_mut().items = vec![clip(&p, "a", 0.0, 1.0, 2.0), clip(&p, "b", 3.0, 1.0, 2.0)];
        p.normalize();
        for &kind in kinds() {
            shows_no_red(&p, dir.path(), kind, "a cut on a frame");
        }
        // Cuts a few milliseconds before the first red picture, in every rate footage has. The last
        // picture of the video there is nearer to the red one than to the one it shows.
        let some = [
            TransitionKind::Crossfade,
            TransitionKind::SlideLeft,
            TransitionKind::Tiles,
            TransitionKind::Whip,
        ];
        let sources = [
            ("24", ""),
            ("25", ""),
            ("30", ""),
            ("60", ""),
            // Every third picture is not there.
            ("25", ",select=not(eq(mod(n\\,3)\\,1))"),
        ];
        for (rate, more) in sources {
            let mut p = slip(dir.path(), rate, more);
            for (speed, steps, before) in
                [(1.0, 45.0, 0.004), (1.5, 30.0, 0.001), (0.5, 60.0, 0.012)]
            {
                let length = steps / 30.0 + 0.002;
                let from = 2.0 - before - length * speed;
                p.main_mut().items = vec![
                    clip(&p, "a", from, speed, length),
                    clip(&p, "b", 3.0, 1.0, 1.5),
                ];
                p.normalize();
                for kind in some {
                    let what = format!("{rate} a second{more}, {speed}x");
                    shows_no_red(&p, dir.path(), kind, &what);
                }
            }
        }
    }

    #[test]
    fn a_picture_comes_loops_and_leaves() {
        let dir = tempfile::tempdir().unwrap();
        let black = RgbaImage::from_pixel(96, 96, image::Rgba([0, 0, 0, 255]));
        let dot = RgbaImage::from_pixel(32, 32, image::Rgba([255; 4]));
        let mut p = still(dir.path(), (96, 96), &black);
        p.assets.push(picture(dir.path(), "dot", &dot));
        let mut sticker = Clip::new("dot", 0.0);
        sticker.frame = Some(Rect {
            x: 1.0 / 3.0,
            y: 1.0 / 3.0,
            w: 1.0 / 3.0,
            h: 1.0 / 3.0,
        });
        sticker.anim = Some(Animate {
            enter: Anim::SlideRight,
            exit: Anim::ZoomIn,
            repeat: LoopAnim::Blink,
            seconds: 0.5,
            loop_seconds: 1.0,
        });
        let broll = p.tracks.iter().position(|t| t.id == "broll").unwrap();
        p.tracks[broll]
            .items
            .push(Item::new("o", 0.0, 2.0, ItemBody::Clip(sticker)));
        let at = |t, x, y| rgb(&frame(&p, dir.path(), t), x, y)[0];
        // Coming from the left, part of the way there.
        let early = frame(&p, dir.path(), 0.1);
        assert!(rgb(&early, 23, 48)[0] > 100 && rgb(&early, 60, 48)[0] == 0);
        assert_eq!(at(0.0, 48, 48), 0);
        // At rest, then off for the middle half of the loop's one round.
        assert_eq!((at(0.5, 48, 48), at(0.5, 26, 48)), (255, 0));
        assert_eq!(at(1.0, 48, 48), 0);
        // Shrinking away from 1.5 s on.
        assert_eq!(at(1.9, 34, 34), 0);
        assert!(at(1.9, 48, 48) > 100);

        // On the main track too: a clip sliding in shows what is behind it.
        p.tracks[broll].items.clear();
        edit(&mut p, |c| {
            c.asset = "dot".into();
            c.anim = Some(Animate {
                enter: Anim::SlideLeft,
                ..Animate::default()
            });
        });
        let early = frame(&p, dir.path(), 0.2);
        assert_eq!(rgb(&early, 2, 48)[0], 0);
        assert!(rgb(&early, 90, 48)[0] > 100);
        assert_eq!(rgb(&frame(&p, dir.path(), 1.0), 2, 48), [255; 3]);
    }

    #[test]
    fn text_loops_and_takes_the_new_moves() {
        let dir = tempfile::tempdir().unwrap();
        let mut p =
            layers(r#"[{"op":"add_text","preset":"plain","text":"OOOO","start":0,"duration":4}]"#);
        p.canvas = Canvas::new(160, 160);
        let lit = |p: &Project, t: f64| {
            let f = super::super::render_frame(p, dir.path(), t, 160, 160).unwrap();
            let px: Vec<usize> = (0..160 * 160).filter(|i| f.data()[i * 4] > 128).collect();
            let columns = px.iter().map(|i| i % 160);
            let wide = columns.clone().max().unwrap_or(0) - columns.min().unwrap_or(0);
            (px.len(), wide)
        };
        let rest = lit(&p, 0.0);
        assert!(rest.0 > 20);
        let set = |p: &mut Project, f: &dyn Fn(&mut Text)| {
            for track in &mut p.tracks {
                for item in &mut track.items {
                    if let ItemBody::Text(text) = &mut item.body {
                        f(text);
                    }
                }
            }
        };
        // Four rounds of 1.2 s are fitted to the 4 s: off half way through a round, on at the ends.
        set(&mut p, &|t| t.anim_loop = LoopAnim::Blink);
        assert_eq!(lit(&p, 0.0), rest);
        assert_eq!(lit(&p, 0.5).0, 0);
        assert_eq!(lit(&p, 1.0), rest);
        // A card flip starts edge-on and ends flat; `anim_secs` sets how long it takes.
        set(&mut p, &|t| {
            t.anim_loop = LoopAnim::None;
            t.anim_in = Anim::Flip;
            t.anim_secs = Some(2.0);
        });
        assert_eq!(lit(&p, 0.0).0, 0);
        let half = lit(&p, 0.4);
        assert!(half.1 > 0 && half.1 < rest.1, "{half:?} {rest:?}");
        assert_eq!(lit(&p, 2.0), rest);
    }

    /// Milliseconds per 1080 x 1920 frame of real footage, one clip tool at a time, decoding
    /// included: `VEECUT_BENCH_VIDEO=clip.mp4 cargo test -p veecut-engine tool_bench -- --ignored
    /// --nocapture`. A still picture in place of the clip times composing alone.
    #[test]
    #[ignore = "benchmark"]
    fn tool_bench() {
        use crate::project::*;
        const FRAMES: usize = 90;
        let Ok(video) = std::env::var("VEECUT_BENCH_VIDEO") else {
            return println!("tool_bench needs VEECUT_BENCH_VIDEO");
        };
        let video = PathBuf::from(video);
        let info = media::probe(&video).unwrap();
        let cinema = || {
            Some(Filter {
                look: FilterLook::Cinema,
                amount: 1.0,
            })
        };
        let tune = || {
            Some(Tune {
                brightness: 0.1,
                contrast: 0.2,
                saturation: 0.2,
                temperature: 0.2,
                highlights: -0.3,
                shadows: 0.3,
                ..Tune::default()
            })
        };
        type Set = Box<dyn Fn(&mut Project)>;
        let clip = |f: fn(&mut Clip)| -> Set {
            Box::new(move |p| f(p.main_mut().items[0].clip_mut().unwrap()))
        };
        let cases: Vec<(&str, Set)> = vec![
            ("plain", Box::new(|_| {})),
            ("flip", clip(|c| c.flip_x = true)),
            ("turn", clip(|c| c.turn = 1)),
            (
                "crop",
                clip(|c| {
                    c.crop = Some(Rect {
                        x: 0.1,
                        y: 0.1,
                        w: 0.6,
                        h: 0.8,
                    })
                }),
            ),
            ("tune", {
                let t = tune();
                Box::new(move |p| p.main_mut().items[0].clip_mut().unwrap().tune = t)
            }),
            (
                "sharpen",
                clip(|c| {
                    c.tune = Some(Tune {
                        sharpen: 0.8,
                        ..Tune::default()
                    })
                }),
            ),
            ("filter", {
                let f = cinema();
                Box::new(move |p| p.main_mut().items[0].clip_mut().unwrap().filter = f.clone())
            }),
            ("project filter", {
                let f = cinema();
                Box::new(move |p| p.look.filter = f.clone())
            }),
            (
                "shape",
                clip(|c| {
                    c.shape = Some(ShapeMask {
                        kind: MaskShape::Heart,
                        feather: 0.4,
                        ..ShapeMask::default()
                    })
                }),
            ),
            ("key", clip(|c| c.key = Some(ColorKey::default()))),
            (
                "motion",
                Box::new(|p| {
                    p.main_mut().items[0].motion = Some(Motion {
                        keys: vec![
                            Key {
                                t: 0.0,
                                x: 0.0,
                                y: 0.0,
                                scale: 0.8,
                                scale_x: 1.0,
                                rotate: 0.0,
                                opacity: 1.0,
                                reveal: 1.0,
                                ease: Ease::default(),
                            },
                            Key {
                                t: 3.0,
                                x: 0.1,
                                y: 0.0,
                                scale: 0.9,
                                scale_x: 1.0,
                                rotate: 8.0,
                                opacity: 1.0,
                                reveal: 1.0,
                                ease: Ease::default(),
                            },
                        ],
                        ..Motion::default()
                    })
                }),
            ),
            (
                "anim",
                clip(|c| {
                    c.anim = Some(Animate {
                        repeat: LoopAnim::Float,
                        ..Animate::default()
                    })
                }),
            ),
            ("contain", clip(|c| c.fit = Fit::Contain)),
            (
                "contain blur",
                Box::new(|p| {
                    p.main_mut().items[0].clip_mut().unwrap().fit = Fit::Contain;
                    p.canvas.backdrop = Some(Backdrop::Blur { amount: 0.5 });
                }),
            ),
            ("tune+filter+blur", {
                let (t, f) = (tune(), cinema());
                Box::new(move |p| {
                    let c = p.main_mut().items[0].clip_mut().unwrap();
                    c.fit = Fit::Contain;
                    c.tune = t;
                    c.filter = f.clone();
                    p.canvas.backdrop = Some(Backdrop::Blur { amount: 0.5 });
                })
            }),
            ("cover tune+filter", {
                let (t, f) = (tune(), cinema());
                Box::new(move |p| {
                    let c = p.main_mut().items[0].clip_mut().unwrap();
                    c.tune = t;
                    c.filter = f.clone();
                })
            }),
        ];
        for (name, set) in &cases {
            let mut p = Project::new("bench", VideoKind::default(), Canvas::vertical());
            p.assets.push(Asset {
                id: "v".into(),
                path: video.clone(),
                kind: info.kind,
                role: AssetRole::Source,
                duration: info.duration,
                width: info.width,
                height: info.height,
                fps: info.fps,
                has_audio: false,
            });
            p.main_mut().items.push(Item::new(
                "c",
                0.0,
                (FRAMES + 2) as f64 / 30.0,
                ItemBody::Clip(Clip::new("v", 2.0)),
            ));
            set(&mut p);
            let mut best = f64::MAX;
            for _ in 0..3 {
                let mut stream =
                    super::super::FrameStream::new(&p, Path::new("."), 0.0, 1080, 1920).unwrap();
                stream.next().unwrap().unwrap();
                let t0 = std::time::Instant::now();
                for _ in 0..FRAMES {
                    stream.next().unwrap().unwrap();
                }
                best = best.min(t0.elapsed().as_secs_f64() * 1000.0 / FRAMES as f64);
            }
            println!("tool_bench {name:<18} {best:7.2} ms/frame");
        }
    }
}
