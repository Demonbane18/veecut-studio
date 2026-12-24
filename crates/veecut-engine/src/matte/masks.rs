//! Mask videos: as bright as a pixel is the person's, for every frame of the stretches of a video
//! that an edit uses.
//!
//! A video is worked on in pieces of half a second, several at once. The network looks at every
//! eighth frame, and again where the masks before and after do not explain a frame between them
//! (`motion.rs`). Pieces next to each
//! other give the same mask at their seam, because every frame's mask comes from the same frames
//! around it. The finished pieces are joined into one file in the project's `.cache/masks`, where
//! later edits of the same stretch find it. Pieces of a run that was stopped stay there and are
//! used the next time.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, UNIX_EPOCH};

use anyhow::{Context, Result, ensure};
use fast_image_resize::images::{Image, ImageRef};
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use sha2::{Digest, Sha256};

use super::Size;
use super::filter::{Finish, Frame};
use super::model::{Finder, Looker};
use super::motion::fill;
use crate::derive::frames::{Reader, Video, write_mask};
use crate::derive::{Job, STOPPED, made};
use crate::{fsutil, media};

/// Part of every file name: raise it when masks come out differently.
const VERSION: u32 = 4;
/// Most pixels on the short side of a mask. A larger video gets a smaller mask, which is enlarged
/// when it is drawn: nobody sees the difference, and it is written and read much faster.
const LARGEST: usize = 720;
/// Strides in a piece.
const PIECE: usize = 2;
/// Most pieces a worker takes at once.
const MOST: usize = 8;
/// Most answers of the network kept for other workers: some for each end of what each works on.
const KEPT: usize = 128;

/// A part of a video, in seconds of the file.
#[derive(Clone, Debug)]
pub(super) struct Stretch {
    pub file: PathBuf,
    pub from: f64,
    pub to: f64,
}

/// A mask video.
#[derive(Clone, Debug)]
pub(super) struct Masked {
    pub file: PathBuf,
    /// The second of the video its first frame belongs to.
    pub from: f64,
    fps: f64,
    /// How much of each frame is the person's, of 255.
    cover: Vec<u8>,
}

impl Masked {
    pub fn frames(&self) -> usize {
        self.cover.len()
    }

    /// How much of the picture is the person's between two seconds of the video, from 0 to 1.
    pub fn cover(&self, from: f64, to: f64) -> f64 {
        let at = |t: f64| (((t - self.from) * self.fps).max(0.0) as usize).min(self.cover.len());
        let frames = &self.cover[at(from)..at(to)];
        let sum: f64 = frames.iter().map(|v| f64::from(*v)).sum();
        sum / 255.0 / frames.len().max(1) as f64
    }
}

/// A video whose masks are needed.
struct Film {
    video: Video,
    /// Stands for the file and how its masks are made.
    key: String,
    frames: usize,
    /// Of the masks, and of the pictures the network sees.
    size: Size,
    small: Size,
    /// The network looks at least every this many frames, about four times a second.
    stride: usize,
}

impl Film {
    fn open(file: &Path, canvas_fps: f64, finder: &dyn Finder) -> Result<Film> {
        let meta = fs::metadata(file).with_context(|| format!("reading {}", file.display()))?;
        let video = Video::open(file, canvas_fps)?;
        let frames = video.count(media::probe(file)?.duration);
        let (w, h) = (video.width, video.height);
        let scale = (LARGEST as f64 / w.min(h) as f64).min(1.0);
        let side = |v: usize| (v as f64 * scale / 2.0).round().max(1.0) as usize * 2;
        let size = (side(w), side(h));
        let changed = (meta.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .unwrap_or_default();
        // Its name, size and date rather than its place: a moved workspace finds its masks again.
        let key = Sha256::digest(format!(
            "{VERSION}|{}|{}|{}|{:.6}",
            file.file_name().unwrap_or_default().to_string_lossy(),
            meta.len(),
            changed.as_nanos(),
            video.fps,
        ));
        Ok(Film {
            key: key.iter().take(8).map(|b| format!("{b:02x}")).collect(),
            frames,
            size,
            small: finder.size((w, h))?,
            stride: 8 * (video.fps / 30.0).round().max(1.0) as usize,
            video,
        })
    }

    /// The pieces that hold every frame shown between two seconds.
    fn pieces(&self, from: f64, to: f64) -> Range<usize> {
        let piece = PIECE * self.stride;
        let first = ((from.max(0.0) * self.video.fps + 1e-3) as usize).min(self.frames - 1);
        // One frame more: the last one shown may be rounded up to.
        let end = ((to * self.video.fps).ceil() as usize + 1).clamp(first + 1, self.frames);
        first / piece..(end - 1) / piece + 1
    }

    fn frames_of(&self, piece: usize) -> Range<usize> {
        let long = PIECE * self.stride;
        piece * long..((piece + 1) * long).min(self.frames)
    }

    fn piece_file(&self, folder: &Path, piece: usize) -> PathBuf {
        folder.join(format!("{}-p{piece}.mov", self.key))
    }

    /// A finished mask in `folder` that has all of `pieces`.
    fn found(&self, folder: &Path, pieces: &Range<usize>) -> Option<Masked> {
        fs::read_dir(folder).ok()?.flatten().find_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let of = name.strip_prefix(&self.key)?.strip_prefix('-')?;
            let (first, end) = of.strip_suffix(".mov")?.split_once('-')?;
            let has = first.parse().ok()?..end.parse().ok()?;
            let all = has.start <= pieces.start && has.end >= pieces.end;
            all.then(|| self.masked(entry.path(), &has)).flatten()
        })
    }

    fn masked(&self, file: PathBuf, pieces: &Range<usize>) -> Option<Masked> {
        let cover = read_cover(&file)?;
        let fps = self.video.fps;
        let from = self.frames_of(pieces.start).start as f64 / fps;
        Some(Masked {
            file,
            from,
            fps,
            cover,
        })
    }
}

/// How much of each frame is the person's is kept beside a mask. A mask without it is not whole.
fn cover_file(mask: &Path) -> PathBuf {
    mask.with_extension("json")
}

fn read_cover(mask: &Path) -> Option<Vec<u8>> {
    let read = || serde_json::from_slice(&fs::read(cover_file(mask)).ok()?).ok();
    mask.is_file().then(read).flatten()
}

fn save(part: tempfile::TempPath, file: &Path, cover: &[u8]) -> Result<()> {
    fsutil::write_atomic(&cover_file(file), &serde_json::to_vec(cover)?)?;
    made::keep(part, file)
}

fn part_in(folder: &Path) -> Result<tempfile::TempPath> {
    Ok(tempfile::Builder::new()
        .prefix(made::PART)
        .suffix(".mov")
        .tempfile_in(folder)
        .with_context(|| format!("creating a file in {}", folder.display()))?
        .into_temp_path())
}

/// Pieces that follow each other and become one file.
struct Run {
    film: usize,
    pieces: Range<usize>,
}

enum Source {
    Found(Masked),
    /// Index of a run.
    Made(usize),
}

/// What there is and what has to be made for some stretches.
pub(super) struct Plan {
    folder: PathBuf,
    films: Vec<Film>,
    runs: Vec<Run>,
    /// For each stretch.
    sources: Vec<Source>,
}

impl Plan {
    pub fn new(
        project_dir: &Path,
        canvas_fps: f64,
        finder: &dyn Finder,
        stretches: &[Stretch],
    ) -> Result<Plan> {
        let folder = project_dir.join(".cache/masks");
        let mut films: Vec<Film> = Vec::new();
        let mut known: BTreeMap<&Path, usize> = BTreeMap::new();
        let mut needed: Vec<BTreeSet<usize>> = Vec::new();
        let mut spots = Vec::new();
        for stretch in stretches {
            let film = match known.get(stretch.file.as_path()) {
                Some(film) => *film,
                None => {
                    films.push(Film::open(&stretch.file, canvas_fps, finder)?);
                    needed.push(BTreeSet::new());
                    known.insert(&stretch.file, films.len() - 1);
                    films.len() - 1
                }
            };
            let pieces = films[film].pieces(stretch.from, stretch.to);
            let found = films[film].found(&folder, &pieces);
            if found.is_none() {
                needed[film].extend(pieces.clone());
            }
            spots.push((film, pieces.start, found));
        }
        let mut runs: Vec<Run> = Vec::new();
        for (film, pieces) in needed.into_iter().enumerate() {
            for piece in pieces {
                match runs.last_mut() {
                    Some(run) if run.film == film && run.pieces.end == piece => {
                        run.pieces.end += 1;
                    }
                    _ => runs.push(Run {
                        film,
                        pieces: piece..piece + 1,
                    }),
                }
            }
        }
        let made = |film: usize, piece: usize| {
            let holds = |run: &Run| run.film == film && run.pieces.contains(&piece);
            runs.iter().position(holds).expect("every piece has a run")
        };
        let sources = (spots.into_iter())
            .map(|(film, piece, found)| match found {
                Some(masked) => Source::Found(masked),
                None => Source::Made(made(film, piece)),
            })
            .collect();
        Ok(Plan {
            folder,
            films,
            runs,
            sources,
        })
    }

    /// The film and number of each piece that is not there yet.
    fn missing(&self) -> Vec<(usize, usize)> {
        let mut missing: Vec<(usize, usize)> = (self.runs.iter())
            .flat_map(|run| run.pieces.clone().map(|piece| (run.film, piece)))
            .collect();
        missing.retain(|&(film, piece)| {
            read_cover(&self.films[film].piece_file(&self.folder, piece)).is_none()
        });
        missing
    }

    /// How many frames have to be made, and the largest pictures the network will see.
    pub fn work(&self) -> Option<(usize, Size)> {
        let missing = self.missing();
        let frames = |&(film, piece): &(usize, usize)| self.films[film].frames_of(piece).len();
        let small = missing.iter().map(|&(film, _)| self.films[film].small);
        let largest = small.max_by_key(|(w, h)| w * h)?;
        Some((missing.iter().map(frames).sum(), largest))
    }

    /// Makes what is missing and returns the mask of each stretch.
    pub fn make(self, job: &mut Job, finder: &dyn Finder) -> Result<Vec<Masked>> {
        fs::create_dir_all(&self.folder)
            .with_context(|| format!("creating {}", self.folder.display()))?;
        let missing = self.missing();
        if !missing.is_empty() {
            made::sweep(&self.folder);
            self.make_pieces(job, finder, &missing)?;
        }
        job.check()?;
        let made: Vec<Masked> = (self.runs.iter())
            .map(|run| self.join(run))
            .collect::<Result<_>>()?;
        Ok((self.sources.into_iter())
            .map(|source| match source {
                Source::Found(masked) => masked,
                Source::Made(run) => made[run].clone(),
            })
            .collect())
    }

    fn make_pieces(
        &self,
        job: &mut Job,
        finder: &dyn Finder,
        tasks: &[(usize, usize)],
    ) -> Result<()> {
        let all: usize = (tasks.iter())
            .map(|&(film, piece)| self.films[film].frames_of(piece).len())
            .sum();
        let shop = Shop {
            plan: self,
            tasks,
            next: Mutex::default(),
            done: AtomicUsize::new(0),
            quit: AtomicBool::new(false),
            looks: Mutex::default(),
            answered: Condvar::new(),
        };
        let failed = Mutex::new(None);
        let mut stopped = Ok(());
        std::thread::scope(|s| {
            let workers: Vec<_> = (0..workers().min(tasks.len()))
                .map(|_| {
                    s.spawn(|| {
                        if let Err(error) = shop.work(finder) {
                            // Before the others stop for it, with an error of their own.
                            let mut first = failed.lock().expect("nobody panics holding it");
                            first.get_or_insert(error);
                            shop.quit.store(true, Relaxed);
                        }
                    })
                })
                .collect();
            while workers.iter().any(|worker| !worker.is_finished()) {
                stopped = job.step(shop.done.load(Relaxed) as f64 / all as f64);
                if stopped.is_err() {
                    shop.quit.store(true, Relaxed);
                    break;
                }
                std::thread::sleep(Duration::from_millis(30));
            }
        });
        stopped?;
        match failed.into_inner().expect("nobody panics holding it") {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// One file of a run's pieces, which are not needed any more then.
    fn join(&self, run: &Run) -> Result<Masked> {
        let film = &self.films[run.film];
        let fps = film.video.fps;
        let mut list = String::from("ffconcat version 1.0\n");
        let mut cover = Vec::new();
        for piece in run.pieces.clone() {
            let file = film.piece_file(&self.folder, piece);
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            // Said here, not read from the file: a rounded length would add up over many pieces.
            let seconds = film.frames_of(piece).len() as f64 / fps;
            list.push_str(&format!("file {name}\nduration {seconds:.6}\n"));
            cover.extend(read_cover(&file).context("a piece of the mask is gone")?);
        }
        let listed = tempfile::Builder::new()
            .prefix(made::PART)
            .tempfile_in(&self.folder)?
            .into_temp_path();
        fs::write(&listed, list)?;
        let part = part_in(&self.folder)?;
        media::run(
            media::ffmpeg_command()?
                .args(["-y", "-f", "concat", "-i"])
                .arg(&listed)
                .args(["-c", "copy", "-f", "mov"])
                .arg(&part),
        )?;
        let Range { start, end } = run.pieces;
        let file = self.folder.join(format!("{}-{start}-{end}.mov", film.key));
        save(part, &file, &cover)?;
        for piece in run.pieces.clone() {
            let file = film.piece_file(&self.folder, piece);
            let _ = fs::remove_file(cover_file(&file));
            let _ = fs::remove_file(file);
        }
        film.masked(file, &run.pieces)
            .context("the finished mask is gone")
    }
}

/// How many pieces are worked on at once. Each takes one core and about 150 MB; two cores stay
/// free for the editor.
pub(super) fn workers() -> usize {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    cores.saturating_sub(2).clamp(1, 8)
}

/// What the network said about frames that several workers need, by film and frame. None while one
/// of them is asking.
type Looks = BTreeMap<(usize, usize), Option<Vec<u8>>>;

/// Where the workers share their tasks.
struct Shop<'a> {
    plan: &'a Plan,
    /// The film and number of each piece, in order.
    tasks: &'a [(usize, usize)],
    /// The first task nobody has taken.
    next: Mutex<usize>,
    /// Frames.
    done: AtomicUsize,
    quit: AtomicBool,
    looks: Mutex<Looks>,
    answered: Condvar,
}

impl Shop<'_> {
    /// The next pieces for one worker, which follow each other in a film. Many while there are
    /// many, because the frames around their ends are read twice; one by one at the end, so that
    /// all workers finish together.
    fn take(&self) -> Option<(usize, Range<usize>)> {
        let mut next = self.next.lock().expect("nobody panics holding it");
        let left = &self.tasks[*next..];
        let &(film, first) = left.first()?;
        let most = (left.len() / (2 * workers())).clamp(1, MOST);
        let follows = |(i, task): &(usize, &(usize, usize))| **task == (film, first + i);
        let row = left.iter().enumerate().take(most).take_while(follows);
        let count = row.count();
        *next += count;
        Some((film, first..first + count))
    }

    /// The network's mask of a frame, asked for by the first worker who needs it.
    fn look_once(
        &self,
        frame: (usize, usize),
        look: impl FnOnce() -> Result<Vec<u8>>,
    ) -> Result<Vec<u8>> {
        let lock = || self.looks.lock().expect("nobody panics holding it");
        let mut looks = lock();
        while let Some(known) = looks.get(&frame) {
            if let Some(mask) = known {
                return Ok(mask.clone());
            }
            looks = (self.answered.wait(looks)).expect("nobody panics holding it");
        }
        looks.insert(frame, None);
        drop(looks);
        let mask = look();
        let mut looks = lock();
        match &mask {
            Ok(mask) => looks.insert(frame, Some(mask.clone())),
            Err(_) => looks.remove(&frame),
        };
        if looks.len() > KEPT {
            // The workers are past the first frames.
            looks.pop_first();
        }
        self.answered.notify_all();
        mask
    }

    fn work(&self, finder: &dyn Finder) -> Result<()> {
        let mut tools: Option<(Size, Looker, Finish)> = None;
        while let Some((film, pieces)) = self.take() {
            let small = self.plan.films[film].small;
            let (_, looker, finish) = match tools.take().filter(|(size, ..)| *size == small) {
                Some(same) => tools.insert(same),
                None => tools.insert((small, finder.looker(small)?, Finish::new(small))),
            };
            self.pieces(film, pieces, looker, finish)?;
        }
        Ok(())
    }

    fn pieces(
        &self,
        film_at: usize,
        pieces: Range<usize>,
        looker: &mut Looker,
        finish: &mut Finish,
    ) -> Result<()> {
        let film = &self.plan.films[film_at];
        let (stride, reach) = (film.stride, film.stride / 2);
        let own = film.frames_of(pieces.start).start..film.frames_of(pieces.end - 1).end;
        // The looks right before and after them decide about the frames around their ends.
        let first = own.start.saturating_sub(stride);
        let last = (own.end + stride).min(film.frames - 1);

        let made_too = |piece: Option<usize>| {
            piece.is_some_and(|piece| self.tasks.contains(&(film_at, piece)))
        };
        let before = made_too(pieces.start.checked_sub(1));
        let after = made_too(Some(pieces.end));
        let mut look = |at: usize, rgb: &[u8]| -> Result<Vec<u8>> {
            ensure!(!self.quit.load(Relaxed), STOPPED);
            if before && at <= own.start + stride || after && at + stride >= own.end {
                self.look_once((film_at, at), || looker(rgb))
            } else {
                looker(rgb)
            }
        };

        let mut input = Input::open(film, first, last - first + 1)?;
        let (rgb, mut frame) = input.next()?;
        frame.mask = look(first, &rgb)?;
        // The frames from `oldest` to `newest`, which have their masks from the network.
        let mut seen = VecDeque::from([frame]);
        let (mut oldest, mut newest) = (first, first);
        let mut out = vec![0; film.size.0 * film.size.1];
        for piece in pieces {
            let part = part_in(&self.plan.folder)?;
            let mut writer = write_mask(&part, film.video.fps, film.size)?;
            let mut cover = Vec::new();
            for at in film.frames_of(piece) {
                while newest < (at + reach).min(last) {
                    let to = (newest + stride).min(last);
                    let (pixels, frames): (Vec<_>, Vec<_>) = (newest..to)
                        .map(|_| input.next())
                        .collect::<Result<Vec<_>>>()?
                        .into_iter()
                        .unzip();
                    let latest = seen.back().expect("the newest frame stays");
                    let mut masks = vec![None; to - newest + 1];
                    masks[0] = Some(latest.mask.clone());
                    masks[to - newest] = Some(look(to, &pixels[to - newest - 1])?);
                    let light: Vec<&[u8]> = std::iter::once(latest)
                        .chain(&frames)
                        .map(|frame| frame.small.as_slice())
                        .collect();
                    fill(&mut masks, &light, film.small.0, &mut |i| {
                        look(newest + i, &pixels[i - 1])
                    })?;
                    for (frame, mask) in frames.into_iter().zip(masks.into_iter().skip(1)) {
                        let mask = mask.context("a frame has no mask")?;
                        seen.push_back(Frame { mask, ..frame });
                    }
                    newest = to;
                }
                while oldest + reach < at {
                    seen.pop_front();
                    oldest += 1;
                }
                let near = (oldest..=(at + reach).min(newest))
                    // As many frames at 60 a second as at 30.
                    .filter(|other| *other != at && other.abs_diff(at) % (stride / 8) == 0)
                    .map(|other| &seen[other - oldest]);
                finish.draw(&seen[at - oldest], near, &mut out, film.size.0);
                writer.add(&out)?;
                let sum: u64 = out.iter().map(|v| u64::from(*v)).sum();
                cover.push((sum / out.len() as u64) as u8);
                self.done.fetch_add(1, Relaxed);
            }
            writer.finish()?;
            save(part, &film.piece_file(&self.plan.folder, piece), &cover)?;
        }
        Ok(())
    }
}

/// The frames of a film, one after the other, in the two sizes a mask is made of.
struct Input {
    reader: Reader,
    size: Size,
    small: Size,
    rgb: Vec<u8>,
    resizer: Resizer,
}

impl Input {
    fn open(film: &Film, first: usize, count: usize) -> Result<Input> {
        let from = first as f64 / film.video.fps;
        Ok(Input {
            reader: film.video.read_rgb(from, count, film.size)?,
            size: film.size,
            small: film.small,
            rgb: vec![0; film.size.0 * film.size.1 * 3],
            resizer: Resizer::new(),
        })
    }

    /// The next frame as the network sees it, and its light. Its mask is still empty.
    fn next(&mut self) -> Result<(Vec<u8>, Frame)> {
        self.reader.next(&mut self.rgb)?;
        let from = ImageRef::new(
            self.size.0 as u32,
            self.size.1 as u32,
            &self.rgb,
            PixelType::U8x3,
        )?;
        let mut small = Image::new(self.small.0 as u32, self.small.1 as u32, PixelType::U8x3);
        let options = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::Bilinear));
        self.resizer.resize(&from, &mut small, &options)?;
        let small = small.into_vec();
        let frame = Frame {
            small: light(&small),
            large: light(&self.rgb),
            mask: Vec::new(),
        };
        Ok((small, frame))
    }
}

pub(super) fn light(rgb: &[u8]) -> Vec<u8> {
    let of = |p: &[u8; 3]| {
        ((54 * u16::from(p[0]) + 183 * u16::from(p[1]) + 19 * u16::from(p[2]) + 128) >> 8) as u8
    };
    rgb.as_chunks::<3>().0.iter().map(of).collect()
}
