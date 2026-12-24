//! Who can be heard speaking, and when. Captions, cuts, speed changes, suggestions and checks all
//! ask here, so a voice that counts for one of them counts for all.

use crate::project::{AssetRole, Clip, Item, Project, Track, TrackKind};

/// Whether people hear someone speak in this clip, as far as the project can tell: it is not
/// muted, and no music, bed or effect.
pub(crate) fn speaks(p: &Project, clip: &Clip) -> bool {
    !clip.muted
        && clip.volume > 0.0
        && !clip.duck
        && p.asset(&clip.asset).is_some_and(|asset| {
            asset.has_audio && !matches!(asset.role, AssetRole::Music | AssetRole::Sfx)
        })
}

/// [`speaks`], for a clip on this track. A clip laid over the video is silent unless it is `heard`.
pub(crate) fn heard_on(p: &Project, track: &Track, clip: &Clip) -> bool {
    let plays = match track.kind {
        TrackKind::Main | TrackKind::Audio => true,
        TrackKind::Overlay => clip.heard,
        TrackKind::Text | TrackKind::Captions => false,
    };
    plays && !track.muted && !track.hidden && speaks(p, clip)
}

/// A recording on the timeline: where it plays and what part of its file.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Voice {
    pub asset: String,
    /// The index of its track. Voices on different tracks can play at the same time.
    pub track: usize,
    pub start: f64,
    pub end: f64,
    pub src_in: f64,
    pub src_out: f64,
    pub speed: f64,
    pub volume: f32,
}

/// Closer than this is the same moment for a sound that was made from a clip.
const SAME: f64 = 0.01;
/// The longest pause, like a freeze, after which a broken word still goes on.
const PAUSE: f64 = 5.0;

impl Voice {
    /// Whether `next` plays the recording on from where this stretch leaves it.
    pub fn goes_on_in(&self, next: &Voice) -> bool {
        self.track == next.track
            && (next.src_in - self.src_out).abs() < SAME
            && (-SAME..PAUSE).contains(&(next.start - self.end))
    }
    fn of(p: &Project, track: usize, at: usize) -> Option<Voice> {
        let item = &p.tracks[track].items[at];
        let clip = item.clip()?;
        let end = end(p, track, at, item, clip);
        Some(Voice {
            asset: clip.asset.clone(),
            track,
            start: item.start,
            end,
            src_in: clip.src_in,
            src_out: clip.src_out(end - item.start),
            speed: clip.speed,
            volume: clip.volume,
        })
    }
}

/// Where a clip stops counting. In a crossfade the later clip counts: what the earlier one still
/// plays was borrowed from after the cut, and its words are heard in the later one or were cut out.
fn end(p: &Project, track: usize, at: usize, item: &Item, clip: &Clip) -> f64 {
    let main = &p.main().items;
    if track == 0 {
        return main
            .get(at + 1)
            .map_or(item.end(), |next| next.start.min(item.end()));
    }
    // The sound of such a clip on a track of its own fades out over the next clip in the same way.
    let first = main.partition_point(|other| other.start < item.start - SAME);
    if p.tracks[track].kind == TrackKind::Audio
        && clip.fade_out > 0.0
        && let [own, next, ..] = &main[first..]
        && (own.start - item.start).abs() < SAME
        && own.clip().is_some_and(|own| own.muted)
        && (item.end() - clip.fade_out - next.start).abs() < SAME
    {
        return next.start;
    }
    item.end()
}

/// Every stretch in which somebody may be heard speaking, track by track: the main track first,
/// then the others from the bottom up.
pub(crate) fn all(p: &Project) -> Vec<Voice> {
    on(p, |track, clip| heard_on(p, track, clip))
}

/// The stretches in which `asset` is heard. When nobody hears it, those in which it plays without
/// sound: on the main track or, when it is not there, on the audio tracks.
pub(crate) fn of(p: &Project, asset: &str) -> Vec<Voice> {
    let heard = on(p, |track, clip| {
        clip.asset == asset && heard_on(p, track, clip)
    });
    if !heard.is_empty() {
        return heard;
    }
    let silent = |kind: TrackKind| on(p, |track, clip| track.kind == kind && clip.asset == asset);
    let main = silent(TrackKind::Main);
    if main.is_empty() {
        silent(TrackKind::Audio)
    } else {
        main
    }
}

fn on(p: &Project, wanted: impl Fn(&Track, &Clip) -> bool) -> Vec<Voice> {
    let mut found = Vec::new();
    for (ti, track) in p.tracks.iter().enumerate() {
        for (ii, item) in track.items.iter().enumerate() {
            if item.clip().is_some_and(|clip| wanted(track, clip)) {
                found.extend(Voice::of(p, ti, ii));
            }
        }
    }
    found
}
