//! Where each track lies. A track with nothing on it takes no room; what is dropped above the top
//! row or below the last one gets a new track.

use std::collections::HashSet;

use veecut_engine::project::*;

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

#[derive(Clone, Copy)]
pub(super) struct LookSpan {
    pub start: f64,
    pub end: f64,
    pub count: usize,
}

/// The height of a track's own items and the span of its style items.
pub(super) fn collapsed_row(track: &Track) -> (f32, Option<LookSpan>) {
    let mut start = f64::INFINITY;
    let mut end = f64::NEG_INFINITY;
    let mut count = 0;
    for item in track.items.iter().filter(|item| is_look(item)) {
        start = start.min(item.start);
        end = end.max(item.end());
        count += 1;
    }
    let base = if count < track.items.len() || track.kind == TrackKind::Main {
        row_height(track.kind)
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
    pub fn update(&mut self, track: &Track, expanded: bool, top: f32) {
        self.top = top;
        (self.base_height, self.look) = collapsed_row(track);
        self.item_height = row_height(track.kind);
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

/// The rows of a project, by the index of the track.
#[derive(Default)]
pub(super) struct Rows(Vec<Row>);

impl Rows {
    pub fn update(&mut self, project: &Project, expanded: &HashSet<String>) {
        self.0.resize_with(project.tracks.len(), Row::default);
        let mut top = 0.0;
        for (index, track) in ordered_tracks(project) {
            self.0[index].update(track, expanded.contains(&track.id), top);
            top += self.0[index].height();
        }
    }

    pub fn get(&self, index: usize) -> Option<&Row> {
        self.0.get(index)
    }

    pub fn height(&self) -> f32 {
        self.0.iter().map(Row::height).sum()
    }

    /// The track at `y` points under the top of the first row.
    pub fn at(&self, y: f32) -> Aim {
        if y < 0.0 {
            return Aim::Above;
        }
        let here = |row: &Row| y >= row.top && y < row.top + row.height();
        self.0.iter().position(here).map_or(Aim::Below, Aim::Row)
    }
}
