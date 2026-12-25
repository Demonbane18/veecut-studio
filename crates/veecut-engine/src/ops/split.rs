//! A split screen: a picture over one half of the video, with the video moved into the other half.

use crate::project::{Item, Key, Project, Rect};

/// Which half of the screen the other picture is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

impl Side {
    pub(crate) const ALL: [Side; 4] = [Side::Left, Side::Right, Side::Top, Side::Bottom];

    pub(crate) fn half(self) -> Rect {
        let (x, y, w, h) = match self {
            Side::Left => (0.0, 0.0, 0.5, 1.0),
            Side::Right => (0.5, 0.0, 0.5, 1.0),
            Side::Top => (0.0, 0.0, 1.0, 0.5),
            Side::Bottom => (0.0, 0.5, 1.0, 0.5),
        };
        Rect { x, y, w, h }
    }

    /// The same half when wide becomes tall, or tall wide.
    pub(crate) fn turned(self) -> Side {
        match self {
            Side::Left => Side::Bottom,
            Side::Right => Side::Top,
            Side::Top => Side::Right,
            Side::Bottom => Side::Left,
        }
    }

    /// Whether a picture moved by this much makes room for one on this side.
    fn leaves_room(self, x: f32, y: f32) -> bool {
        match self {
            Side::Left => x > 0.0 && y == 0.0,
            Side::Right => x < 0.0 && y == 0.0,
            Side::Top => x == 0.0 && y > 0.0,
            Side::Bottom => x == 0.0 && y < 0.0,
        }
    }
}

/// After `gone` went from the project: where it was half of a split screen, the video fills the
/// screen again.
pub(super) fn fill_again(p: &mut Project, gone: &Item) {
    let side = |item: &Item| {
        let frame = item.clip()?.frame?;
        Side::ALL.into_iter().find(|side| side.half() == frame)
    };
    let Some(was) = side(gone) else {
        return;
    };
    let layers = p.tracks.iter().skip(1).filter(|track| !track.hidden);
    let halves = layers.flat_map(|track| &track.items);
    let left: Vec<(f64, f64)> = (halves.filter(|item| side(item).is_some()))
        .map(|item| (item.start, item.end()))
        .collect();
    for item in &mut p.main_mut().items {
        let middle = item.start + item.duration / 2.0;
        let on = |&(from, to): &(f64, f64)| from < middle && middle < to;
        if !on(&(gone.start, gone.end())) || left.iter().any(on) {
            continue;
        }
        let Some(motion) = &mut item.motion else {
            continue;
        };
        if !motion.keys.iter().all(|key| was.leaves_room(key.x, key.y)) {
            continue;
        }
        for key in &mut motion.keys {
            (key.x, key.y) = (0.0, 0.0);
        }
        if motion.keys.iter().all(|key| *key == Key::default()) {
            item.motion = None;
        }
    }
}
