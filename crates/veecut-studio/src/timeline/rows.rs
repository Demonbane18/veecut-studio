//! Where each track lies. A track with nothing on it takes no room; what is dropped above the top
//! row or below the last one gets a new track.

use std::collections::HashSet;

use eframe::egui::Rangef;
use veecut_engine::{project::*, stickers};

use super::edit::is_look;

/// Between the ruler and the first row.
pub(super) const TOP: f32 = 8.0;
/// Style items share one row until it is opened.
pub(super) const LOOK_LANE: f32 = 30.0;

/// The tracks from top to bottom: what lies over the main video with the topmost layer first, the
/// main video, then the sound.
pub(super) fn ordered_tracks(project: &Project) -> impl Iterator<Item = (usize, &Track)> {
    let tracks = project.tracks.iter().enumerate();
    let of =
        |wanted: fn(TrackKind) -> bool| tracks.clone().filter(move |(_, track)| wanted(track.kind));
    of(|kind| !matches!(kind, TrackKind::Main | TrackKind::Audio))
        .rev()
        .chain(of(|kind| kind == TrackKind::Main))
        .chain(of(|kind| kind == TrackKind::Audio))
}

pub(super) fn row_height(kind: TrackKind) -> f32 {
    match kind {
        TrackKind::Main => 80.0,
        TrackKind::Overlay => 52.0,
        TrackKind::Audio => 38.0,
        TrackKind::Text | TrackKind::Captions => 30.0,
    }
}

/// The least of the main row where there is no room for all of it and a row over it.
const MAIN_LEAST: f32 = 50.0;

/// Effects, stickers, shapes and labels have nothing to look at that needs more.
pub(super) const LOW: f32 = 34.0;

/// How tall the items of `track` are.
fn item_height(project: &Project, track: &Track) -> f32 {
    let mut own = track.items.iter().filter(|item| !is_look(item));
    let footage = |item: &Item| item.clip().is_some() && !stickers::is_sticker(project, item);
    if track.kind == TrackKind::Overlay && !own.any(footage) {
        LOW
    } else {
        row_height(track.kind)
    }
}

#[derive(Clone, Copy)]
pub(super) struct LookSpan {
    pub start: f64,
    pub end: f64,
    pub count: usize,
}

/// The height of a track's own items and the span of its style items.
pub(super) fn collapsed_row(project: &Project, track: &Track) -> (f32, Option<LookSpan>) {
    let mut start = f64::INFINITY;
    let mut end = f64::NEG_INFINITY;
    let mut count = 0;
    for item in track.items.iter().filter(|item| is_look(item)) {
        start = start.min(item.start);
        end = end.max(item.end());
        count += 1;
    }
    let base = if count < track.items.len() || track.kind == TrackKind::Main {
        item_height(project, track)
    } else {
        0.0
    };
    (base, (count > 0).then_some(LookSpan { start, end, count }))
}

#[derive(Default)]
pub(super) struct Row {
    /// From the first row's top.
    pub top: f32,
    pub base_height: f32,
    pub look: Option<LookSpan>,
    pub item_height: f32,
    lane_ends: Vec<f64>,
    /// The style items that show, by their place on the track, and the lane of each.
    pub look_items: Vec<(usize, usize)>,
}

impl Row {
    pub fn update(&mut self, project: &Project, track: &Track, expanded: bool, top: f32) {
        self.top = top;
        (self.base_height, self.look) = collapsed_row(project, track);
        self.item_height = item_height(project, track);
        self.look_items.clear();
        self.lane_ends.clear();
        if expanded {
            // Items arrive in timeline order. Stack overlaps so every item can be selected.
            for (index, item) in track
                .items
                .iter()
                .enumerate()
                .filter(|(_, item)| is_look(item))
            {
                let lane = self
                    .lane_ends
                    .iter()
                    .position(|end| *end <= item.start)
                    .unwrap_or(self.lane_ends.len());
                if lane == self.lane_ends.len() {
                    self.lane_ends.push(item.end());
                } else {
                    self.lane_ends[lane] = item.end();
                }
                self.look_items.push((index, lane));
            }
        }
    }

    pub fn height(&self) -> f32 {
        self.base_height
            + if self.look.is_some() { LOOK_LANE } else { 0.0 }
            + self.lane_ends.len() as f32 * self.item_height
    }

    /// Where an item lies in it: its top and its foot. A folded style item is in the block.
    pub fn span(&self, track: &Track, id: &str) -> (f32, f32) {
        let shown = self.items(track).find(|(item, _)| item.id == id);
        let (below, height) = shown.map_or((self.base_height, LOOK_LANE), |(_, below)| {
            (below, self.item_height)
        });
        (self.top + below, self.top + below + height)
    }

    /// The items of its track that show, and how far below the row's top each lies.
    pub fn items<'a>(&self, track: &'a Track) -> impl Iterator<Item = (&'a Item, f32)> {
        let own = track.items.iter().filter(|item| !is_look(item));
        let looks = self.look_items.iter().map(|&(index, lane)| {
            let below = self.base_height + LOOK_LANE + lane as f32 * self.item_height;
            (&track.items[index], below)
        });
        own.map(|item| (item, 0.0)).chain(looks)
    }
}

/// What a height on the timeline points at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Aim {
    Row(usize),
    /// Over the top row.
    Above,
    /// Under the last one.
    Below,
}

/// How far to scroll for the row at `top` to be the first, with nothing of the one before it.
pub(super) fn comes_first(top: f32) -> f32 {
    if top > 0.0 { top + TOP } else { 0.0 }
}

/// The rows of a project, by the index of the track. The main video, which is the first of them,
/// always shows: at the foot of what is seen while the rows over it scroll, and at its top while
/// the sounds under it do. The others go on behind it.
#[derive(Default)]
pub(super) struct Rows {
    all: Vec<Row>,
    /// Where the main row lies among the others.
    main: f32,
}

impl Rows {
    /// `room` is how much of them shows at once.
    pub fn update(&mut self, project: &Project, expanded: &HashSet<String>, room: f32) {
        self.all.resize_with(project.tracks.len(), Row::default);
        let mut top = 0.0;
        for (index, track) in ordered_tracks(project) {
            let row = &mut self.all[index];
            row.update(project, track, expanded.contains(&track.id), top);
            if index == 0 {
                // It always shows, so what lies over it needs room beside it.
                let over = if top > 0.0 {
                    row_height(TrackKind::Text)
                } else {
                    0.0
                };
                let less = (row.height() + over - room).clamp(0.0, row.item_height - MAIN_LEAST);
                row.item_height -= less;
                row.base_height -= less;
            }
            top += row.height();
        }
        self.main = self.all.first().map_or(0.0, |main| main.top);
    }

    /// Keeps the main row in `seen`, the heights that show. How far that is from where it lies:
    /// less than nothing at the foot.
    pub fn hold_main(&mut self, seen: Rangef) -> f32 {
        let Some(main) = self.all.first_mut() else {
            return 0.0;
        };
        main.top = self.main.min(seen.max - main.height()).max(seen.min);
        main.top - self.main
    }

    /// The heights at which a row is not behind the main one.
    pub fn open(&self, index: usize) -> Rangef {
        match (self.all.first(), self.all.get(index)) {
            (Some(main), Some(row)) if index > 0 => {
                if row.top < self.main {
                    Rangef::new(f32::NEG_INFINITY, main.top)
                } else {
                    Rangef::new(main.top + main.height(), f32::INFINITY)
                }
            }
            _ => Rangef::EVERYTHING,
        }
    }

    /// How tall the clips of the main row are.
    pub fn main_height(&self) -> f32 {
        let main = self.all.first();
        main.map_or(row_height(TrackKind::Main), |row| row.item_height)
    }

    pub fn get(&self, index: usize) -> Option<&Row> {
        self.all.get(index)
    }

    pub fn height(&self) -> f32 {
        self.all.iter().map(Row::height).sum()
    }

    /// How far to scroll, by at least `least`, for a whole row to come first.
    pub fn whole_after(&self, least: f32) -> f32 {
        let tops = self.all.iter().filter(|row| row.height() > 0.0);
        let tops = tops.map(|row| comes_first(row.top));
        let tops = tops.filter(|scroll| *scroll >= least);
        tops.min_by(f32::total_cmp).unwrap_or(least)
    }

    /// The track at `y` points under the top of the first row.
    pub fn at(&self, y: f32) -> Aim {
        if y < 0.0 {
            return Aim::Above;
        }
        // The main row is the first, and lies over the others.
        let here = |row: &Row| y >= row.top && y < row.top + row.height();
        self.all.iter().position(here).map_or(Aim::Below, Aim::Row)
    }
}
