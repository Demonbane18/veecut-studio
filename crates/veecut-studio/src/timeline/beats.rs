//! The beats of the songs on the timeline, to see them and to snap to them. They are worked out
//! once for each file, off the UI thread, and kept in the workspace.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
};

use veecut_engine::{derive, project::*, workspace::Workspace};

/// One song's beats, in seconds of its file.
#[derive(Default)]
pub(crate) struct Beats {
    pub beats: Vec<f64>,
    /// The first beat of each bar.
    pub bars: Vec<f64>,
}

/// The points between two beats of a list, on average, for a clip at `speed`.
pub(super) fn spacing(list: &[f64], speed: f64, pps: f32) -> f32 {
    let (Some(first), Some(last)) = (list.first(), list.last()) else {
        return 0.0;
    };
    ((last - first) / (list.len() - 1).max(1) as f64 / speed) as f32 * pps
}

/// The beats of `item` that something can snap to, in timeline seconds: none while they are so
/// close together that everything would stick.
pub(super) fn heard<'a>(
    item: &'a Item,
    songs: &'a HashMap<String, Beats>,
    pps: f32,
) -> impl Iterator<Item = f64> + 'a {
    let clip = item.clip();
    let song = clip.and_then(|clip| Some((clip, songs.get(&clip.asset)?)));
    song.into_iter().flat_map(move |(clip, song)| {
        let list = [&song.beats, &song.bars]
            .into_iter()
            .find(|list| spacing(list, clip.speed, pps) >= 24.0)
            .map_or(&[][..], Vec::as_slice);
        let at = move |beat: &f64| item.start + (beat - clip.src_in) / clip.speed;
        let inside = move |at: &f64| (item.start..item.end()).contains(at);
        list.iter().map(at).filter(inside)
    })
}

/// A project's number since the start of the app and a song in it.
type Job = (u64, String, PathBuf);

/// Reads the beats of songs, one after another.
pub(crate) struct Reader {
    jobs: mpsc::Sender<Job>,
    done: mpsc::Receiver<(u64, String, Beats)>,
    asked: HashSet<(u64, String)>,
    waiting: usize,
}

impl Reader {
    pub fn start(ws: Workspace) -> Self {
        let (jobs, work) = mpsc::channel::<Job>();
        let (send, done) = mpsc::channel();
        thread::spawn(move || {
            while let Ok((epoch, id, path)) = work.recv() {
                // A song without a steady beat has none to show; the preview says when a file
                // cannot be read.
                let found = derive::beats(&ws, &path).map_or_else(
                    |_| Beats::default(),
                    |found| Beats {
                        beats: found.beats,
                        bars: found.downbeats,
                    },
                );
                if send.send((epoch, id, found)).is_err() {
                    break;
                }
                crate::wake();
            }
        });
        Self {
            jobs,
            done,
            asked: HashSet::new(),
            waiting: 0,
        }
    }

    /// Asks once for the beats of every song that plays in the project.
    pub fn read(&mut self, epoch: u64, project: &Project, dir: &Path) {
        let sounds = (project.tracks.iter()).filter(|track| track.kind == TrackKind::Audio);
        for clip in sounds.flat_map(|track| &track.items).filter_map(Item::clip) {
            let Some(asset) = project.asset(&clip.asset) else {
                continue;
            };
            if asset.role != AssetRole::Music || self.asked.contains(&(epoch, asset.id.clone())) {
                continue;
            }
            let path = project.asset_path(dir, asset);
            if path.is_file() && self.jobs.send((epoch, asset.id.clone(), path)).is_ok() {
                self.asked.insert((epoch, asset.id.clone()));
                self.waiting += 1;
            }
        }
    }

    /// Every song asked for was read.
    pub fn idle(&self) -> bool {
        self.waiting == 0
    }

    /// The next song that is done, of project `epoch`.
    pub fn next(&mut self, epoch: u64) -> Option<(String, Beats)> {
        loop {
            let (of, id, beats) = self.done.try_recv().ok()?;
            self.waiting -= 1;
            if of == epoch {
                return Some((id, beats));
            }
        }
    }
}
