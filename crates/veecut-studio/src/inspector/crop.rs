//! Which part of its file a clip shows.
use super::*;
use veecut_engine::render::math::cover_crop;

/// Aspects closer than this are the same: footage is a pixel or two off its nominal shape.
const SAME: f32 = 0.01;

/// The size of the box a clip fills, in pixels of the video.
pub(super) fn frame(project: &Project, kind: TrackKind, clip: &Clip) -> (f32, f32) {
    let frame = clip.frame.filter(|_| kind == TrackKind::Overlay);
    let frame = frame.unwrap_or(Rect::FULL);
    let canvas = &project.canvas;
    let side = |part: f32, all: u32| (part * all as f32).max(1.0);
    (side(frame.w, canvas.width), side(frame.h, canvas.height))
}

/// The same box as the file sees it, before a quarter turn of the clip.
fn lying(project: &Project, kind: TrackKind, clip: &Clip) -> (f32, f32) {
    let (w, h) = frame(project, kind, clip);
    if clip.turn % 2 == 1 { (h, w) } else { (w, h) }
}

fn source(project: &Project, clip: &Clip) -> Option<(f32, f32)> {
    let asset = project.asset(&clip.asset)?;
    (asset.width > 0 && asset.height > 0).then_some((asset.width as f32, asset.height as f32))
}

/// The width over the height of the box a clip fills, as fractions of its file: a crop of this
/// shape fills it from edge to edge.
pub(crate) fn fill_ratio(project: &Project, kind: TrackKind, clip: &Clip) -> f32 {
    let (w, h) = lying(project, kind, clip);
    let (sw, sh) = source(project, clip).unwrap_or((1.0, 1.0));
    w / h * sh / sw
}

pub(crate) fn center(r: Rect) -> Point {
    Point::new(r.x + r.w / 2.0, r.y + r.h / 2.0)
}

/// Who a clip shows at second `at` of its file: a face found about there, else what the clip is
/// framed around.
pub(crate) fn subject(project: &Project, clip: &Clip, at: f64) -> Option<Point> {
    let faces = project.faces.get(&clip.asset).into_iter().flatten();
    let away = |face: &FaceSample| (face.t - at).abs();
    faces
        .filter(|face| away(face) < 5.0)
        .min_by(|a, b| away(a).total_cmp(&away(b)))
        .map(|face| Point::new(face.x + face.w / 2.0, face.y + face.h / 2.0))
        .or(clip.focus)
}

/// The part of the file that shows, in fractions of it, before any camera move or zoom.
pub(crate) fn window(project: &Project, kind: TrackKind, clip: &Clip) -> Rect {
    let part = clip.crop.unwrap_or(Rect::FULL);
    let Some((sw, sh)) = source(project, clip).filter(|_| clip.fit == Fit::Cover) else {
        return part;
    };
    let (w, h) = lying(project, kind, clip);
    let focus = clip.focus.unwrap_or(center(Rect::FULL));
    let within = |at: f32, from: f32, long: f32| f64::from((at - from) / long);
    let r = cover_crop(
        f64::from(part.w * sw),
        f64::from(part.h * sh),
        f64::from(w),
        f64::from(h),
        within(focus.x, part.x, part.w),
        within(focus.y, part.y, part.h),
    );
    Rect {
        x: part.x + r.x as f32 / sw,
        y: part.y + r.y as f32 / sh,
        w: r.w as f32 / sw,
        h: r.h as f32 / sh,
    }
}

/// The item showing exactly `part` of its file: from edge to edge when it has the shape of the
/// box, else whole, with what is behind the clip beside it. Over the video the box takes the
/// shape of the part instead.
pub(crate) fn crop_to(project: &Project, kind: TrackKind, item: &Item, part: Rect) -> Item {
    let mut next = item.clone();
    let Some(clip) = next.clip_mut() else {
        return next;
    };
    let old = center(window(project, kind, clip));
    let new = center(part);
    let whole = part.w > 0.995 && part.h > 0.995;
    let fills = part.w / part.h / fill_ratio(project, kind, clip);
    let same_shape = (fills - 1.0).abs() < SAME;
    // As large as the shape allows, only the place of the window was chosen: that is a focus,
    // which other shapes of the video can follow too.
    let largest = same_shape && (part.w > 0.995 || part.h > 0.995);
    clip.crop = (!whole && !largest).then_some(part);
    if whole && !same_shape {
        clip.fit = Fit::Contain;
    } else {
        clip.focus = Some(new);
    }
    if same_shape {
        clip.fit = Fit::Cover;
    } else if kind == TrackKind::Overlay {
        clip.fit = Fit::Cover;
        // As wide over as high as the part is, in fractions of the canvas.
        let now = clip.frame.unwrap_or(Rect::FULL);
        let wider = if clip.turn % 2 == 1 {
            1.0 / fills
        } else {
            fills
        };
        let ratio = now.w / now.h * wider;
        let (w, h) = if clip.frame.is_some() {
            let area = now.w * now.h;
            ((area * ratio).sqrt(), (area / ratio).sqrt())
        } else {
            (ratio.min(1.0), (1.0 / ratio).min(1.0))
        };
        clip.frame = Some(Rect {
            x: now.x + (now.w - w) / 2.0,
            y: now.y + (now.h - h) / 2.0,
            w,
            h,
        });
    } else {
        clip.fit = Fit::Contain;
    }
    // Recipe moves have explicit source coordinates. Move them along, or the camera would stick
    // against the old edge for the entire shot.
    if let Some(kb) = &mut clip.ken_burns {
        for p in [&mut kb.from_focus, &mut kb.to_focus].into_iter().flatten() {
            p.x = (p.x + new.x - old.x).clamp(0.0, 1.0);
            p.y = (p.y + new.y - old.y).clamp(0.0, 1.0);
        }
    }
    next
}

#[cfg(test)]
mod tests {
    use super::*;
    use veecut_engine::ops;

    /// A wide picture on a tall video, and over it.
    fn cropped(id: &str, part: Rect) -> (Project, Item) {
        let mut project = place::tests::project();
        let (t, i) = project.find(id).unwrap();
        let kind = project.tracks[t].kind;
        let item = &project.tracks[t].items[i];
        let next = crop_to(&project, kind, item, part);
        if let Some(op) = patch_op(item, &next) {
            ops::apply(&mut project, &op).unwrap();
        }
        let item = project.item(id).unwrap().clone();
        (project, item)
    }

    fn close(a: Rect, b: Rect) -> bool {
        [a.x - b.x, a.y - b.y, a.w - b.w, a.h - b.h]
            .iter()
            .all(|d| d.abs() < 2e-3)
    }

    #[test]
    fn what_was_cropped_is_what_shows() {
        let k = {
            let p = place::tests::project();
            fill_ratio(&p, TrackKind::Main, p.item("base").unwrap().clip().unwrap())
        };
        let part = |x, y, w, h| Rect { x, y, w, h };
        for (id, wanted, fit, crop) in [
            // The window of a tall video, moved to the left: only the focus changes.
            ("base", part(0.1, 0.0, k, 1.0), Fit::Cover, false),
            // Closer, in the same shape.
            ("base", part(0.4, 0.2, k * 0.6, 0.6), Fit::Cover, true),
            // Another shape stands whole on the video, with something behind it.
            ("base", part(0.2, 0.1, 0.5, 0.8), Fit::Contain, true),
            ("base", Rect::FULL, Fit::Contain, false),
            // Over the video the frame takes that shape.
            ("pip", part(0.2, 0.1, 0.5, 0.8), Fit::Cover, true),
        ] {
            let (project, item) = cropped(id, wanted);
            let clip = item.clip().unwrap();
            let kind = project.tracks[project.find(id).unwrap().0].kind;
            let now = window(&project, kind, clip);
            assert!(close(now, wanted), "{id} {wanted:?}: {now:?}");
            assert_eq!(
                (clip.fit, clip.crop.is_some()),
                (fit, crop),
                "{id} {wanted:?}"
            );
        }
        // It keeps its middle and its size.
        let (project, item) = cropped("pip", part(0.2, 0.1, 0.5, 0.8));
        let frame = item.clip().unwrap().frame.unwrap();
        assert!((frame.x + frame.w / 2.0 - 0.7).abs() < 1e-3);
        assert!((frame.w * frame.h - 0.08).abs() < 1e-3);
        let shape =
            frame.w * project.canvas.width as f32 / (frame.h * project.canvas.height as f32);
        assert!(
            (shape - (0.5 * 1600.0) / (0.8 * 900.0)).abs() < 0.01,
            "{shape}"
        );
    }

    #[test]
    fn a_clip_turned_upright_is_cropped_as_it_stands() {
        let mut project = place::tests::project();
        for id in ["base", "pip"] {
            project.item_mut(id).unwrap().clip_mut().unwrap().turn = 1;
        }
        let find = |id: &str| {
            let (t, i) = project.find(id).unwrap();
            (project.tracks[t].kind, &project.tracks[t].items[i])
        };
        // 16:9 footage on its side fills a 9:16 video whole.
        let (kind, item) = find("base");
        let whole = window(&project, kind, item.clip().unwrap());
        assert!(close(whole, Rect::FULL), "{whole:?}");
        // The frame over the video takes the shape the part has once it stands.
        let part = Rect {
            x: 0.2,
            y: 0.1,
            w: 0.5,
            h: 0.8,
        };
        let (kind, item) = find("pip");
        let next = crop_to(&project, kind, item, part);
        let clip = next.clip().unwrap();
        assert!(close(window(&project, kind, clip), part));
        let (w, h) = frame(&project, kind, clip);
        assert!((w / h - (0.8 * 900.0) / (0.5 * 1600.0)).abs() < 0.01);
    }

    #[test]
    fn a_camera_move_comes_along_with_the_window() {
        let mut project = place::tests::project();
        let clip = project.item_mut("base").unwrap().clip_mut().unwrap();
        clip.ken_burns = Some(KenBurns {
            from_scale: 1.0,
            to_scale: 1.3,
            from_focus: Some(Point::new(0.5, 0.5)),
            to_focus: None,
            smooth: true,
            phase: [0.0, 1.0],
        });
        let item = project.item("base").unwrap();
        let k = window(&project, TrackKind::Main, item.clip().unwrap()).w;
        let left = Rect {
            x: 0.0,
            y: 0.0,
            w: k,
            h: 1.0,
        };
        let next = crop_to(&project, TrackKind::Main, item, left);
        let from = next.clip().unwrap().ken_burns.as_ref().unwrap().from_focus;
        assert!((from.unwrap().x - k / 2.0).abs() < 1e-3);
    }
}
