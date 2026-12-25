//! The beats of the songs on the timeline, to see them and to snap to them. They are worked out
//! once for each file, off the UI thread, and kept in the workspace.

use std::{
    collections::HashMap,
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
type Key = (u64, String);
type Job = (Key, PathBuf);

/// Reads the beats of songs, one after another.
pub(crate) struct Reader {
    jobs: mpsc::Sender<Job>,
    done: mpsc::Receiver<(Key, PathBuf, Beats)>,
    /// The file each song was read from. After an undo its id can be of another one.
    asked: HashMap<Key, PathBuf>,
    waiting: usize,
}

impl Reader {
    pub fn start(ws: Workspace) -> Self {
        let (jobs, work) = mpsc::channel::<Job>();
        let (send, done) = mpsc::channel();
        thread::spawn(move || {
            while let Ok((key, path)) = work.recv() {
                // A song without a steady beat has none to show; the preview says when a file
                // cannot be read.
                let found = derive::beats(&ws, &path).map_or_else(
                    |_| Beats::default(),
                    |found| Beats {
                        beats: found.beats,
                        bars: found.downbeats,
                    },
                );
                if send.send((key, path, found)).is_err() {
                    break;
                }
                crate::wake();
            }
        });
        Self {
            jobs,
            done,
            asked: HashMap::new(),
            waiting: 0,
        }
    }

    /// Asks once for the beats of every song that plays in the project. Those in `known` of a song
    /// that is another file now go.
    pub fn read(
        &mut self,
        epoch: u64,
        project: &Project,
        dir: &Path,
        known: &mut HashMap<String, Beats>,
    ) {
        let sounds = (project.tracks.iter()).filter(|track| track.kind == TrackKind::Audio);
        for clip in sounds.flat_map(|track| &track.items).filter_map(Item::clip) {
            let Some(asset) = project.asset(&clip.asset) else {
                continue;
            };
            if asset.role != AssetRole::Music {
                continue;
            }
            let (key, path) = ((epoch, asset.id.clone()), project.asset_path(dir, asset));
            if self.asked.get(&key) == Some(&path) || !path.is_file() {
                continue;
            }
            if self.jobs.send((key.clone(), path.clone())).is_ok() {
                known.remove(&asset.id);
                self.asked.insert(key, path);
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
            let (key, path, beats) = self.done.try_recv().ok()?;
            self.waiting -= 1;
            if key.0 == epoch && self.asked.get(&key) == Some(&path) {
                return Some((key.1, beats));
            }
        }
    }
}
