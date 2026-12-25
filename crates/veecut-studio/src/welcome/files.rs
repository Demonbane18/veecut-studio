//! The files somebody gives to the start screen, read away from the UI: what a folder holds, what
//! each file is, and a picture of it.

use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
    sync::mpsc,
    thread,
};

use anyhow::Result;
use eframe::egui;
use veecut_engine::{
    media,
    recipes::{self, sample},
    workspace::read_words,
};

use super::super::{InboxKind, inbox_kind};

/// The longest side of a file's picture, in pixels.
const PICTURE: u32 = 360;

/// A file somebody gave.
pub(super) struct File {
    pub path: PathBuf,
    pub what: InboxKind,
    /// The part somebody chose for it. Otherwise VeeCut does.
    pub part: Option<Part>,
    /// `None` while it is being read, an error when it cannot be used.
    pub seen: Option<Result<Seen, String>>,
    pub picture: Option<egui::TextureHandle>,
}

impl File {
    pub fn new(path: PathBuf, what: InboxKind) -> Self {
        Self {
            path,
            what,
            part: None,
            seen: None,
            picture: None,
        }
    }

    pub fn seen(&self) -> Option<&Seen> {
        self.seen.as_ref()?.as_ref().ok()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Part {
    Song,
    Voice,
    Cutaway,
}

pub(super) struct Seen {
    pub info: media::MediaInfo,
    /// The sample recording, which brings its own words, so it needs no speech model.
    pub sample: bool,
}

enum Found {
    Files {
        files: Vec<(PathBuf, InboxKind)>,
        /// What a lone folder is called.
        name: Option<String>,
    },
    /// What a text file says.
    Words(String),
    Seen(PathBuf, Result<Seen, String>, Option<egui::ColorImage>),
    Problem(String),
    /// Everything given at once was read.
    Done,
}

/// The files on the start screen and the worker that reads them.
pub(super) struct Files {
    pub list: Vec<File>,
    /// What a lone folder is called. The project gets that name unless somebody types one.
    pub name: Option<String>,
    asked: usize,
    jobs: mpsc::Sender<Vec<PathBuf>>,
    found: mpsc::Receiver<Found>,
}

impl Files {
    pub fn new() -> Self {
        let (jobs, work) = mpsc::channel::<Vec<PathBuf>>();
        let (send, found) = mpsc::channel();
        thread::spawn(move || {
            while let Ok(paths) = work.recv() {
                if read(paths, &send).is_err() {
                    break;
                }
            }
        });
        Self {
            list: Vec::new(),
            name: None,
            asked: 0,
            jobs,
            found,
        }
    }

    /// Adds files, and what is in folders.
    pub fn give(&mut self, paths: Vec<PathBuf>) {
        if !paths.is_empty() && self.jobs.send(paths).is_ok() {
            self.asked += 1;
        }
    }

    /// Reads the files again that could not be opened: what opens them is here now.
    pub fn look_again(&mut self) {
        let closed = |file: &File| matches!(file.seen, Some(Err(_)));
        let again = self.list.extract_if(.., |file| closed(file));
        let again = again.map(|file| file.path).collect();
        self.give(again);
    }

    /// Something given is still being read.
    pub fn reading(&self) -> bool {
        self.asked > 0
    }

    pub fn paths(&self) -> impl Iterator<Item = &PathBuf> {
        self.list.iter().map(|file| &file.path)
    }

    pub fn clear(&mut self) {
        *self = Self::new();
    }

    /// The pictures of the files, for the project that is made of them.
    pub fn pictures(&self) -> Vec<(PathBuf, egui::TextureHandle)> {
        let files = self.list.iter();
        files
            .filter_map(|file| Some((file.path.clone(), file.picture.clone()?)))
            .collect()
    }

    /// Takes in what the worker found. Returns the words of text files, and problems to tell.
    pub fn poll(&mut self, ctx: &egui::Context) -> (Option<String>, Vec<String>) {
        let (mut words, mut problems) = (None, Vec::new());
        while let Ok(found) = self.found.try_recv() {
            match found {
                Found::Files { files, name } => {
                    // One's own files take the place of the sample.
                    self.list
                        .retain(|file| !file.seen().is_some_and(|seen| seen.sample));
                    if self.list.is_empty() {
                        self.name = name;
                    }
                    for (path, what) in files {
                        if self.paths().all(|known| *known != path) {
                            self.list.push(File::new(path, what));
                        }
                    }
                }
                Found::Words(text) => words = Some(text),
                Found::Problem(problem) => problems.push(problem),
                Found::Seen(path, seen, picture) => {
                    if let Some(file) = self.list.iter_mut().find(|file| file.path == path) {
                        file.seen = Some(seen);
                        file.picture = picture.map(|picture| {
                            let options = egui::TextureOptions::LINEAR;
                            ctx.load_texture("given file", picture, options)
                        });
                    }
                }
                Found::Done => self.asked = self.asked.saturating_sub(1),
            }
        }
        (words, problems)
    }
}

fn is_text(path: &Path) -> bool {
    path.extension().is_some_and(|extension| {
        ["txt", "md", "lrc"]
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known))
    })
}

/// Whether a drop of `path` on the start screen can be used, from its name.
pub(in crate::app) fn usable(path: &Path) -> bool {
    path.is_dir() || inbox_kind(path).is_some() || is_text(path)
}

fn read(paths: Vec<PathBuf>, send: &mpsc::Sender<Found>) -> Result<(), mpsc::SendError<Found>> {
    let tell = |found| {
        let sent = send.send(found);
        crate::wake();
        sent
    };
    let name = match paths.as_slice() {
        [dir] if dir.is_dir() => recipes::chosen_name(dir),
        _ => None,
    };
    let mut files = Vec::new();
    let mut texts = Vec::new();
    for path in paths {
        let inside = if path.is_dir() {
            match recipes::folder(&path, true) {
                Ok(inside) => inside,
                Err(error) => {
                    tell(Found::Problem(format!("{error:#}")))?;
                    continue;
                }
            }
        } else {
            vec![path]
        };
        for path in inside {
            match inbox_kind(&path) {
                Some(what) => files.push((path, what)),
                None if is_text(&path) => texts.push(path),
                None => {}
            }
        }
    }
    let all: Vec<_> = files.iter().map(|(path, _)| path.clone()).collect();
    if !files.is_empty() {
        tell(Found::Files { files, name })?;
    }
    // One text is a script; there is one field for it.
    if let Some(text) = texts.first() {
        tell(match read_words(text) {
            Ok(words) => Found::Words(words),
            Err(error) => Found::Problem(error.to_string()),
        })?;
    }
    // Mostly waiting for ffmpeg to start, so on a busy computer one after the other takes minutes.
    let next = AtomicUsize::new(0);
    let work = || {
        while let Some(path) = all.get(next.fetch_add(1, Ordering::Relaxed)) {
            let (seen, picture) = match look(path) {
                Ok((seen, picture)) => (Ok(seen), picture),
                Err(error) => (Err(format!("{error:#}")), None),
            };
            tell(Found::Seen(path.clone(), seen, picture))?;
        }
        Ok(())
    };
    thread::scope(|scope| {
        let hands: Vec<_> = (0..all.len().min(4)).map(|_| scope.spawn(work)).collect();
        let done = hands.into_iter().map(|hand| match hand.join() {
            Ok(done) => done,
            Err(panic) => std::panic::resume_unwind(panic),
        });
        done.collect::<Result<(), _>>()
    })?;
    tell(Found::Done)
}

fn look(path: &Path) -> Result<(Seen, Option<egui::ColorImage>)> {
    let info = media::probe(path)?;
    let picture = if info.has_video || info.width > 0 {
        // Past titles and slates.
        media::frame_of(path, &info, info.duration / 3.0, PICTURE)
            .ok()
            .map(|frame| {
                let size = [frame.width() as usize, frame.height() as usize];
                egui::ColorImage::from_rgba_unmultiplied(size, frame.as_raw())
            })
    } else {
        None
    };
    let sample = info.has_video && sample::is_sample(path);
    Ok((Seen { info, sample }, picture))
}

#[cfg(test)]
mod tests {
    use super::{super::super::filename, *};

    #[test]
    fn a_folder_gives_what_is_in_it_and_its_name() {
        let temp = tempfile::tempdir().unwrap();
        let trip = temp.path().join("beach_trip-2026");
        std::fs::create_dir(&trip).unwrap();
        for name in ["b.png", "a.png", ".hidden.png", "song.mp3", "notes.pdf"] {
            std::fs::write(trip.join(name), "x").unwrap();
        }
        std::fs::write(trip.join("lines.txt"), "Sun\nSea\n").unwrap();
        // Pictures are often in a folder of their own, and what is inside that one is no part of it.
        std::fs::create_dir_all(trip.join("pictures/old")).unwrap();
        std::fs::write(trip.join("pictures/c.jpg"), "x").unwrap();
        std::fs::write(trip.join("pictures/old/d.jpg"), "x").unwrap();
        let empty = temp.path().join("empty");
        std::fs::create_dir(&empty).unwrap();

        let mut files = Files::new();
        files.give(vec![trip.clone()]);
        files.give(vec![empty, trip.join("a.png")]);
        let ctx = egui::Context::default();
        let (mut words, mut problems) = (None, Vec::new());
        while files.reading() {
            let (text, more) = files.poll(&ctx);
            words = words.or(text);
            problems.extend(more);
            thread::sleep(std::time::Duration::from_millis(5));
        }
        let names: Vec<_> = files.paths().map(|path| filename(path)).collect();
        let all = ["a.png", "b.png", "song.mp3", "c.jpg"];
        assert_eq!(names, all, "nothing twice");
        assert_eq!(files.name.as_deref(), Some("beach trip 2026"));
        assert_eq!(words.as_deref(), Some("Sun\nSea\n"));
        assert_eq!(problems, ["empty has no videos, pictures or sounds in it."]);
        assert!(files.list.iter().all(|file| file.seen.is_some()));
    }
}
