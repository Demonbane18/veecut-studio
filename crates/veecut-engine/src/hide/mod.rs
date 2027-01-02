//! Covers text on the screen of a recording that people should not see: names, links, or words
//! somebody typed. The recording is read from one end to the other, on every frame on which
//! something moved, because a name that shows for a single frame can be read by pausing there. The
//! project keeps the places by recording ([`Hidden`]), so they stay right through cuts, zooms and
//! "cut less", and the renderer covers them before it does anything else with the picture.

mod again;
mod find;
mod read;

use std::collections::BTreeMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::derive::frames::Video;
use crate::derive::{Job, STOPPED};
use crate::generate::Stop;
use crate::project::{Asset, AssetKind, Hidden, Project, Rect, Spot, TrackKind};
use find::Wanted;
use read::Word;

pub use find::GROUPS;
pub(crate) use find::{first_name, initials, inside_name};

/// Readers at work at the same time. Each has an ffmpeg of its own.
const READERS: usize = 4;
/// The largest width a picture is read at.
const WIDE: usize = 1920;
/// A picture is compared with the last one that was read in squares of this many pixels.
const SQUARE: usize = 48;
/// A square is another one when a pixel of it changed by more than this, and the picture is when
/// more than two squares are: a mouse pointer alone is smaller.
const STEP: u8 = 24;
const FEW: usize = 2;
/// The share of the squares from which on a page that does not scroll is fading, zooming or new.
const MUCH: f32 = 0.12;
/// Seconds for which a text that fades in was there before it could be read, and after it was.
const FADE: f64 = 0.4;
/// Seconds between two reads while something moves. A text that is too faint in one is read in the
/// next, before the page goes on.
const READ_EVERY: f64 = 0.3;
/// Seconds for which a text that comes and goes again was there all the time.
const GAP: f64 = 0.5;

/// A line of text and where it was, in frames from the start of the recording.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Seen {
    /// The first frame without it.
    to: usize,
    words: Vec<Word>,
    /// From which frame on it was how many pixels right of and below where its words are.
    path: Vec<(usize, i32, i32)>,
    /// The frame from which on it could not be followed. It is near there until the next read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lost: Option<usize>,
    /// The page took it somewhere where it does not show, as under a bar that stays on top.
    #[serde(skip)]
    under: bool,
}

impl Seen {
    /// Where it was after step `i` of its path, in a picture of this many pixels.
    fn place_at(&self, i: usize, (w, h): (usize, usize)) -> Rect {
        let (_, x, y) = self.path[i];
        moved(
            around(&self.words),
            (x as f32 / w as f32, y as f32 / h as f32),
        )
    }
}

/// How lines went from one frame to another, in pixels, and how many did: most of them first.
type Ways = Vec<((i32, i32), usize)>;

fn went(ways: &mut Ways, way: (i32, i32)) {
    match ways.iter_mut().find(|(other, _)| *other == way) {
        Some((_, lines)) => *lines += 1,
        None => ways.push((way, 1)),
    }
    ways.sort_by_key(|(_, lines)| std::cmp::Reverse(*lines));
}

/// Whether no more than an edge of it is in the picture.
fn gone(place: Rect) -> bool {
    const EDGE: f32 = 0.003;
    place.x >= 1.0 - EDGE
        || place.y >= 1.0 - EDGE
        || place.x + place.w <= EDGE
        || place.y + place.h <= EDGE
}

/// First those that tell best how a page moved: long ones, and no edge of the picture cuts them off.
fn telling(seen: &Seen, size: (usize, usize), i: usize) -> (bool, u32) {
    let place = seen.place_at(i, size);
    let inside = (0.15..0.85).contains(&place.y);
    (!inside, ((1.0 - place.w) * 1000.0) as u32)
}

fn moved(place: Rect, (x, y): (f32, f32)) -> Rect {
    Rect {
        x: place.x + x,
        y: place.y + y,
        ..place
    }
}

/// All text of a recording.
#[derive(Serialize, Deserialize)]
struct Page {
    fps: f64,
    /// The size it was read at.
    size: (usize, usize),
    lines: Vec<Seen>,
}

/// What [`hide`] did.
pub struct Covered {
    /// The names and texts that were covered, the most frequent first. A link is not repeated here.
    pub names: Vec<String>,
    /// Lines that may be names too, and are not covered.
    pub maybe: Vec<String>,
    /// What was asked for and is nowhere on the screen.
    pub missing: Vec<String>,
    /// In how many places it was at the same time, at most. Who sees more of them on the screen
    /// knows that one was missed.
    pub places: usize,
}

/// Whether this computer can read text in pictures.
pub fn ready() -> bool {
    read::ready()
}

/// The videos and pictures the edit shows.
fn shown(project: &Project) -> Vec<&Asset> {
    let tracks = project.tracks.iter().filter(|track| !track.hidden);
    let items = tracks
        .filter(|track| matches!(track.kind, TrackKind::Main | TrackKind::Overlay))
        .flat_map(|track| &track.items);
    let used: Vec<&str> = items
        .filter_map(|item| Some(&*item.clip()?.asset))
        .collect();
    let seen = |asset: &&Asset| {
        matches!(asset.kind, AssetKind::Video | AssetKind::Image) && used.contains(&&*asset.id)
    };
    project.assets.iter().filter(seen).collect()
}

/// What the edit shows that nobody has read since text was covered in it: a recording that was added
/// later, or a file a tool made.
pub fn unread(project: &Project) -> Vec<&Asset> {
    let Some(hidden) = &project.hidden else {
        return Vec::new();
    };
    let new = |asset: &&Asset| !hidden.spots.contains_key(&asset.id);
    shown(project).into_iter().filter(new).collect()
}

/// What to say of a finished video in which something was not read.
pub fn warning(project: &Project) -> Option<String> {
    let names: Vec<_> = unread(project)
        .iter()
        .filter_map(|a| a.path.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .collect();
    (!names.is_empty()).then(|| {
        format!(
            "text is covered in this video, and nobody has looked for it in {} yet; hide it again, then export once more",
            names.join(", ")
        )
    })
}

/// Covers `what` in all the edit shows, besides what is covered already. Without `what` it only
/// looks at what is new.
pub fn hide(job: &mut Job, project: &mut Project, what: &[String]) -> Result<Covered> {
    let mut all = project.hidden.take().unwrap_or_default();
    for what in what {
        if !all.what.contains(what) {
            all.what.push(what.clone());
        }
    }
    let assets: Vec<Asset> = shown(project).into_iter().cloned().collect();
    let long = |asset: &Asset| asset.duration.max(1.0);
    let total: f64 = assets.iter().map(long).sum();
    let mut pages = Vec::new();
    let mut before = 0.0;
    for asset in &assets {
        let path = project.asset_path(job.dir, asset);
        let progress = &mut *job.progress;
        let mut told = |done: f64| progress((before + done * long(asset)) / total);
        let page = page(
            &path,
            job.dir,
            asset,
            project.canvas.fps,
            job.stop,
            &mut told,
        )
        .with_context(|| format!("reading the text in {}", path.display()))?;
        before += long(asset);
        // One that stores a frame when something changes is read at the rate of the edit.
        let between = asset.kind == AssetKind::Video && (asset.fps - page.fps).abs() > 0.5;
        pages.push((asset.id.clone(), page, between));
    }
    let lines = || {
        pages
            .iter()
            .flat_map(|(_, page, _)| page.lines.iter().map(|seen| &*seen.words))
    };
    let named = all.what.iter().any(|what| what == "names");
    let names = if named {
        find::all_names(lines())
    } else {
        BTreeMap::new()
    };
    let handles = match all.what.iter().any(|what| what == "handles") {
        true => find::all_handles(lines()),
        false => Default::default(),
    };
    let wanted = Wanted::new(&all.what, names.keys().cloned().chain(handles));
    let nowhere = |what: &&String| {
        let names = (*what == "names").then(|| names.keys().cloned());
        let wanted = Wanted::new(std::slice::from_ref(*what), names.into_iter().flatten());
        lines().all(|line| wanted.in_line(line).is_empty())
    };
    let missing: Vec<String> = what.iter().filter(nowhere).cloned().collect();
    // Nobody is told later that it is covered already.
    all.what.retain(|what| !missing.contains(what));
    let asked_names = what.iter().any(|what| what == "names");
    let asked_for = Wanted::new(what, names.keys().filter(|_| asked_names).cloned());
    let places = pages.iter().map(|(_, page, _)| at_once(page, &asked_for));
    let places = places.max().unwrap_or(0);
    all.spots.clear();
    for (asset, page, between) in &pages {
        all.spots
            .insert(asset.clone(), spots(page, &wanted, *between));
    }
    let often = |found: BTreeMap<String, usize>| {
        let mut found: Vec<(String, usize)> = found.into_iter().collect();
        found.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
        found.into_iter().map(|(name, _)| name).collect::<Vec<_>>()
    };
    let maybe = if named {
        find::maybe_names(lines())
    } else {
        BTreeMap::new()
    };
    let mut asked: Vec<String> = Vec::new();
    for name in often(maybe) {
        let line = [(name.clone(), Rect::FULL)];
        // One that was misread or cut off goes with the other.
        let same = |other: &String| {
            other.len() + 1 >= name.len()
                && !Wanted::new(std::slice::from_ref(other), [])
                    .in_line(&line)
                    .is_empty()
        };
        if wanted.in_line(&line).is_empty() && !asked.iter().any(same) {
            asked.push(name);
        }
    }
    let mut texts: Vec<String> = all
        .what
        .iter()
        .filter(|w| !GROUPS.contains(&&***w))
        .cloned()
        .collect();
    texts.extend(often(names));
    project.hidden = Some(all);
    Ok(Covered {
        names: texts,
        maybe: asked,
        missing,
        places,
    })
}

/// The text of a video or picture. It is read once: what a page said is kept beside the project, in
/// its `.cache`.
fn page(
    path: &Path,
    dir: &Path,
    asset: &Asset,
    fps: f64,
    stop: &Stop,
    progress: &mut dyn FnMut(f64),
) -> Result<Page> {
    let kept = kept(path, dir)?;
    if let Ok(file) = File::open(&kept)
        && let Ok(page) = serde_json::from_reader(flate2::read::GzDecoder::new(file))
    {
        return Ok(page);
    }
    let page = if asset.kind == AssetKind::Image {
        let picture = image::ImageReader::open(path)?.with_guessed_format()?;
        let picture = picture.decode()?.to_luma8();
        let size = (picture.width() as usize, picture.height() as usize);
        let seen = |words| Seen {
            to: 1,
            words,
            path: vec![(0, 0, 0)],
            lost: None,
            under: false,
        };
        Page {
            fps: 1.0,
            size,
            lines: again::lines(&picture, size)?
                .into_iter()
                .map(seen)
                .collect(),
        }
    } else {
        video(path, asset.duration, fps, stop, progress)?
    };
    let folder = kept.parent().expect("it is in a folder");
    std::fs::create_dir_all(folder)?;
    let mut file = tempfile::NamedTempFile::new_in(folder)?;
    let mut packed = flate2::write::GzEncoder::new(&mut file, flate2::Compression::fast());
    serde_json::to_writer(&mut packed, &page)?;
    packed.finish()?;
    file.persist(&kept)?;
    Ok(page)
}

/// Where the text of a file is kept: under another name once the file is another one.
fn kept(path: &Path, dir: &Path) -> Result<PathBuf> {
    use sha2::{Digest, Sha256};
    let meta = std::fs::metadata(path).with_context(|| format!("opening {}", path.display()))?;
    let id = format!(
        "11 {} {} {:?}",
        path.display(),
        meta.len(),
        meta.modified()?
    );
    let id: String = Sha256::digest(id)
        .iter()
        .take(10)
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok(dir.join(".cache/text").join(format!("{id}.json.gz")))
}

fn video(
    path: &Path,
    seconds: f64,
    fps: f64,
    stop: &Stop,
    progress: &mut dyn FnMut(f64),
) -> Result<Page> {
    let video = Video::open(path, fps)?;
    let frames = video.count(seconds).max(1);
    let scale = (WIDE as f64 / video.width as f64).min(1.0);
    let even = |side: usize| ((side as f64 * scale) as usize & !1).max(2);
    let size = (even(video.width), even(video.height));
    let done = AtomicUsize::new(0);
    let part = frames.div_ceil(READERS);
    let parts = std::thread::scope(|scope| {
        let (video, done) = (&video, &done);
        let works: Vec<_> = (0..frames)
            .step_by(part)
            .map(|from| {
                let to = (from + part).min(frames);
                scope.spawn(move || stretch(video, (from, to), size, stop, done))
            })
            .collect();
        while !works.iter().all(|work| work.is_finished()) {
            progress(done.load(Ordering::Relaxed) as f64 / frames as f64);
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        let ended = works.into_iter().map(|work| match work.join() {
            Ok(lines) => lines,
            Err(panic) => std::panic::resume_unwind(panic),
        });
        ended.collect::<Result<Vec<_>>>()
    })?;
    Ok(Page {
        fps: video.fps,
        size,
        lines: parts.into_iter().flatten().collect(),
    })
}

/// Reads the frames from `from` to `to` about three times a second where something moves, and follows each
/// line by its pixels from frame to frame in between. A frame on which most lines are lost, as on
/// another page, is read at once.
fn stretch(
    video: &Video,
    (from, to): (usize, usize),
    size: (usize, usize),
    stop: &Stop,
    done: &AtomicUsize,
) -> Result<Vec<Seen>> {
    let often = ((video.fps * READ_EVERY) as usize).max(1);
    let mut reader = video.read_small(from as f64 / video.fps, to - from, size)?;
    let mut frame = vec![0; size.0 * size.1];
    let (mut ended, mut there): (Vec<Seen>, Vec<Seen>) = (Vec::new(), Vec::new());
    // The frames since the last read on which something moved, and that one first.
    let mut moved: Vec<(usize, Vec<u8>)> = Vec::new();
    // The latest frame since then on which nothing had moved yet.
    let mut still: Option<(usize, Vec<u8>)> = None;
    let mut waited = false;
    for at in from..to {
        if stop.is_stopped() {
            bail!(STOPPED);
        }
        reader.next(&mut frame)?;
        done.fetch_add(1, Ordering::Relaxed);
        let mut read = true;
        if let Some((_, last)) = moved.last() {
            let other = changed(&frame, last, size);
            let calm = other == 0.0;
            if calm && moved.len() == 1 {
                let (now, picture) = still.get_or_insert_with(|| (at, vec![0; frame.len()]));
                *now = at;
                picture.copy_from_slice(&frame);
                continue;
            }
            waited |= still.is_some();
            moved.extend(still.take());
            let (_, last) = moved.last().expect("there was one");
            // Once it is calm again, one look at what came.
            if !calm {
                let before = (moved.len() > 1).then(|| there.clone());
                let (lost, scrolled) = follow(&mut there, at, (last, &frame), size);
                let new = other > MUCH && scrolled * 2 < there.len();
                let gone = new || lost * 2 > there.len();
                if gone && let Some(before) = before {
                    // What came since the last read and is replaced now would never be read.
                    there = before;
                    let lines = again::lines(last, size)?;
                    look(lines, to, (&moved, waited), size, &mut there, &mut ended);
                    moved = vec![moved.pop().expect("there was one")];
                    waited = false;
                    follow(&mut there, at, (&moved[0].1, &frame), size);
                }
                read = gone || at - moved[0].0 >= often;
            }
        }
        moved.push((at, frame.clone()));
        if read {
            let lines = again::lines(&frame, size)?;
            look(lines, to, (&moved, waited), size, &mut there, &mut ended);
            moved = vec![moved.pop().expect("just pushed")];
            waited = false;
        }
    }
    ended.extend(there);
    Ok(ended)
}

/// Takes what was read on the last frame of `moved`: lines that are there already go on, others end
/// here, and new ones are followed back to where they came into the picture. With `waited` nothing
/// moved up to the second frame of `moved`.
fn look(
    mut lines: Vec<Vec<Word>>,
    to: usize,
    (moved, waited): (&[(usize, Vec<u8>)], bool),
    size: (usize, usize),
    there: &mut Vec<Seen>,
    ended: &mut Vec<Seen>,
) {
    let at = moved.last().expect("it was read").0;
    for mut seen in std::mem::take(there) {
        let place = seen.place_at(seen.path.len() - 1, size);
        if gone(place) {
            seen.to = at;
            ended.push(seen);
            continue;
        }
        let same = |words: &Vec<Word>| {
            let now = around(words);
            let near = |a: f32, b: f32| (a - b).abs() < place.h * 0.4;
            near(now.x, place.x)
                && near(now.y, place.y)
                && words
                    .iter()
                    .map(|(word, _)| word)
                    .eq(seen.words.iter().map(|(word, _)| word))
        };
        if let Some(i) = lines.iter().position(same) {
            lines.swap_remove(i);
            seen.lost = None;
            seen.under = false;
            there.push(seen);
        } else if seen.lost.is_none() && !seen.under && moved.len() > 1 {
            // The reader missed it or read it in another way: its pixels were there until now.
            there.push(seen);
        } else {
            seen.to = at;
            ended.push(seen);
        }
    }
    // New ones go back together, frame by frame: what most of them do is what the page did.
    let new = lines.into_iter().map(|words| Seen {
        to,
        words,
        path: vec![(at, 0, 0)],
        lost: None,
        under: false,
    });
    let mut back: Vec<Seen> = new.collect();
    let mut way = (0, 0);
    for (i, pair) in moved.windows(2).enumerate().rev() {
        let (before, now) = (&pair[0], &pair[1]);
        let mut ways: Ways = vec![((0, 0), 0), (way, 0)];
        for seen in there.iter() {
            let mut steps = seen.path.iter().rev();
            let Some(step) = steps.find(|step| step.0 <= now.0) else {
                continue;
            };
            if let Some(last) = steps.next().filter(|_| step.0 == now.0) {
                went(&mut ways, (last.1 - step.1, last.2 - step.2));
            }
        }
        back.sort_by_key(|seen| telling(seen, size, 0));
        // Who is asked before the page's way is known is asked again after the others.
        let mut queue = std::collections::VecDeque::from(std::mem::take(&mut back));
        let mut left = 2 * queue.len();
        while let Some(mut seen) = queue.pop_front() {
            let (_, x, y) = seen.path[0];
            let place = seen.place_at(0, size);
            if gone(place) {
                there.push(seen);
                continue;
            }
            let step = shift(place, (&now.1, &before.1), size, &ways, size.1 / 3, true);
            left -= 1;
            if !matches!(step, Step::To(_)) && left > queue.len() && !queue.is_empty() {
                queue.push_back(seen);
                continue;
            }
            match step {
                Step::To((dx, dy)) => {
                    went(&mut ways, (dx, dy));
                    if (dx, dy) != (0, 0) {
                        way = (dx, dy);
                    }
                    seen.path.insert(0, (before.0, x + dx, y + dy));
                    back.push(seen);
                }
                // Before it was read nobody knows whether it was under something.
                Step::Under(_) | Step::Lost => {
                    // It faded in, or came with a new page, some time after the last read. While
                    // nothing moved it was not there, or it would be in the picture of that.
                    let since = moved[usize::from(waited && i > 0)].0 + 1;
                    // The page can have moved just as it came.
                    let page = ways.iter().find(|(way, n)| *way != (0, 0) && *n > 0);
                    match page {
                        Some(((dx, dy), _)) if since < now.0 => {
                            seen.path.insert(0, (since, x + dx, y + dy));
                        }
                        _ => seen.path[0].0 = since,
                    }
                    there.push(seen);
                }
            }
        }
    }
    there.append(&mut back);
}

/// Moves each line to where it is in the second frame. Returns how many are not there, and how many
/// are in another place. The lost ones stay where they were until the next read, so nothing is
/// uncovered too early.
fn follow(
    there: &mut [Seen],
    at: usize,
    frames: (&[u8], &[u8]),
    size: (usize, usize),
) -> (usize, usize) {
    let mut ways: Ways = vec![((0, 0), 0)];
    // Most lines of a page move together: after a few have looked everywhere the others try that.
    let (mut lost, mut scrolled, mut searches) = (0, 0, 6);
    there.sort_by_key(|seen| telling(seen, size, seen.path.len() - 1));
    for seen in there.iter_mut().filter(|seen| !seen.under) {
        if seen.lost.is_some() {
            lost += 1;
            continue;
        }
        let &(_, x, y) = seen.path.last().expect("it was seen");
        let place = seen.place_at(seen.path.len() - 1, size);
        if gone(place) {
            continue;
        }
        let wide = if searches > 0 { size.1 / 3 } else { 3 };
        match shift(place, frames, size, &ways, wide, false) {
            Step::To((0, 0)) => went(&mut ways, (0, 0)),
            Step::Under((dx, dy)) => {
                scrolled += 1;
                seen.under = true;
                seen.path.push((at, x + dx, y + dy));
            }
            Step::To((dx, dy)) => {
                scrolled += 1;
                seen.path.push((at, x + dx, y + dy));
                if !ways.iter().any(|(way, _)| *way == (dx, dy)) {
                    searches -= i32::from(searches > 0);
                }
                went(&mut ways, (dx, dy));
            }
            Step::Lost => {
                searches -= i32::from(searches > 0);
                seen.lost = Some(at);
                lost += 1;
            }
        }
    }
    if let Some((dx, dy)) = page_way(&ways) {
        // Some were asked before it was known where the page went.
        for seen in there.iter_mut().filter(|seen| seen.lost == Some(at)) {
            let place = seen.place_at(seen.path.len() - 1, size);
            let &(_, x, y) = seen.path.last().expect("it was seen");
            match shift(place, frames, size, &ways, 0, false) {
                Step::Lost => continue,
                Step::To((dx, dy)) => seen.path.push((at, x + dx, y + dy)),
                Step::Under((dx, dy)) => {
                    seen.under = true;
                    seen.path.push((at, x + dx, y + dy));
                }
            }
            seen.lost = None;
            lost -= 1;
            scrolled += 1;
        }
        // What does not show goes on with the page until the next read.
        for seen in there.iter_mut().filter(|seen| seen.under) {
            let &(last, x, y) = seen.path.last().expect("it was seen");
            if last < at {
                seen.path.push((at, x + dx, y + dy));
            }
        }
    }
    (lost, scrolled)
}

/// Where three lines went the same way, that is what the page did.
fn page_way(ways: &Ways) -> Option<(i32, i32)> {
    let page = ways
        .iter()
        .find(|(way, lines)| *way != (0, 0) && *lines > 2);
    page.map(|(way, _)| *way)
}

/// Where a line is in the next picture, in pixels from where it was.
enum Step {
    To((i32, i32)),
    /// The page took it there, and it cannot be seen there.
    Under((i32, i32)),
    Lost,
}

/// How far, in pixels, what is at `place` in the first frame is from there in the second one: one of
/// `ways`, or up to `wide` pixels up or down. With `fades` it may be fainter there: a text that fades
/// in is covered from its first trace on.
fn shift(
    place: Rect,
    (a, b): (&[u8], &[u8]),
    (w, h): (usize, usize),
    ways: &Ways,
    wide: usize,
    fades: bool,
) -> Step {
    /// The mean difference of a pixel up to which it is the same picture, encoded twice.
    const MOST: u32 = 9;
    /// The least difference between ink and paper. An empty strip looks the same everywhere.
    const INK: u8 = 16;
    let side = |from: f32, len: f32, full: usize| {
        let at = |v: f32| (v * full as f32).clamp(0.0, full as f32 - 1.0) as i32;
        (at(from), at(from + len))
    };
    let ((x0, x1), (y0, y1)) = (side(place.x, place.w, w), side(place.y, place.h, h));
    if x1 - x0 < 4 || y1 - y0 < 3 {
        return Step::Lost;
    }
    // Enough points to tell one line of small letters from another.
    let (across, down) = ((x1 - x0).min(96), (y1 - y0).min(8));
    let points: Vec<(i32, i32, u8)> = (0..down)
        .flat_map(|j| (0..across).map(move |i| (i, j)))
        .map(|(i, j)| (x0 + i * (x1 - x0) / across, y0 + j * (y1 - y0) / down))
        .map(|(x, y)| (x, y, a[y as usize * w + x as usize]))
        .collect();
    // Faint letters are hardly another picture than none.
    let darkest = points.iter().map(|p| p.2).min().unwrap_or(0);
    let lightest = points.iter().map(|p| p.2).max().unwrap_or(0);
    let same = match fades {
        true => MOST,
        false => (u32::from(lightest - darkest) / 8).clamp(3, MOST),
    };
    let other = |(dx, dy): (i32, i32), limit: u32| {
        let (mut sum, mut count) = (0, 0);
        let (mut dark, mut light) = (u8::MAX, 0);
        for &(x, y, was) in &points {
            let (x, y) = (x + dx, y + dy);
            if (0..w as i32).contains(&x) && (0..h as i32).contains(&y) {
                sum += u32::from(was.abs_diff(b[y as usize * w + x as usize]));
                count += 1;
                (dark, light) = (dark.min(was), light.max(was));
                if sum > limit * points.len() as u32 {
                    return u32::MAX;
                }
            }
        }
        // Out of the picture but for an edge
        if count * 4 < points.len() as u32 || light.saturating_sub(dark) < INK {
            u32::MAX
        } else {
            sum / count
        }
    };
    let fits = |way: &&(i32, i32)| other(**way, same) <= same;
    if let Some(way) = ways.iter().map(|(way, _)| way).find(fits) {
        return Step::To(*way);
    }
    if let Some((dx, dy)) = page_way(ways) {
        // A little blurred by its speed
        if other((dx, dy), 2 * same) <= 2 * same {
            return Step::To((dx, dy));
        }
        // It took its letters out of the picture. What looks like it in there is another one.
        let there = points.iter().filter(|(x, y, _)| {
            (0..w as i32).contains(&(x + dx)) && (0..h as i32).contains(&(y + dy))
        });
        let (mut count, mut dark, mut light) = (0, u8::MAX, 0);
        for &(.., was) in there {
            (count, dark, light) = (count + 1, dark.min(was), light.max(was));
        }
        if count * 4 < points.len() || light.saturating_sub(dark) < INK {
            return Step::To((dx, dy));
        }
    }
    let base = ways[0].0;
    let (wide, across) = (wide as i32, w as i32 / 5);
    // A strip at the edge of the picture looks like many lines.
    let whole = |dy: &i32| wide <= 3 || y0 + dy >= 0 && y1 + dy < h as i32;
    let near = (-wide..=wide).filter(whole).map(|dy| {
        (
            base.0 * i32::from(wide <= 3),
            base.1 * i32::from(wide <= 3) + dy,
        )
    });
    let best = |ways: &mut dyn Iterator<Item = (i32, i32)>| {
        ways.map(|way| (other(way, same), way))
            .min_by_key(|(other, way)| (*other, way.0.abs() + way.1.abs()))
            .filter(|(other, _)| *other <= same)
    };
    // A message slides in from the side. Half of it is enough to know it by.
    let half = |dx: &i32| {
        let seen = (x1 + dx).min(w as i32) - (x0 + dx).max(0);
        wide > 3 && *dx != 0 && seen * 2 >= x1 - x0
    };
    let found = best(&mut { near });
    let found = found.or_else(|| best(&mut (-across..=across).filter(half).map(|dx| (dx, 0))));
    match (found, page_way(ways)) {
        (Some((_, way)), _) => Step::To(way),
        (None, Some(way)) => Step::Under(way),
        (None, None) => Step::Lost,
    }
}

/// With so many times its height around it.
fn wider(place: Rect, by: f32) -> Rect {
    let more = place.h * by;
    Rect {
        x: place.x - more,
        y: place.y - more,
        w: place.w + 2.0 * more,
        h: place.h + 2.0 * more,
    }
}

/// The share of the picture that is another one in `a` than in `b`. A mouse pointer alone is none.
fn changed(a: &[u8], b: &[u8], (w, h): (usize, usize)) -> f32 {
    let (mut others, mut all) = (0, 0);
    for top in (0..h).step_by(SQUARE) {
        for left in (0..w).step_by(SQUARE) {
            let right = (left + SQUARE).min(w);
            let other = (top..(top + SQUARE).min(h)).step_by(2).any(|y| {
                let row = y * w;
                let pair = a[row + left..row + right]
                    .iter()
                    .zip(&b[row + left..row + right]);
                pair.step_by(2).any(|(a, b)| a.abs_diff(*b) > STEP)
            });
            others += usize::from(other);
            all += 1;
        }
    }
    if others <= FEW {
        0.0
    } else {
        others as f32 / all as f32
    }
}

fn hull(a: Rect, b: Rect) -> Rect {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    Rect {
        x,
        y,
        w: (a.x + a.w).max(b.x + b.w) - x,
        h: (a.y + a.h).max(b.y + b.h) - y,
    }
}

fn around(words: &[Word]) -> Rect {
    let places = words.iter().map(|(_, place)| *place);
    places.reduce(hull).unwrap_or(Rect {
        x: 0.0,
        y: 0.0,
        w: 0.0,
        h: 0.0,
    })
}

/// From which frame to which, and where.
type Stay = (usize, usize, Rect);
/// The frame on which it came, and where.
type Start = (usize, Rect);

/// In how many places something `wanted` is at the same time, at most.
fn at_once(page: &Page, wanted: &Wanted) -> usize {
    let found: Vec<(&Seen, Rect)> = (page.lines.iter())
        .flat_map(|seen| {
            let words = wanted.in_line(&seen.words).into_iter();
            words.map(move |range| (seen, around(&seen.words[range])))
        })
        .collect();
    let (w, h) = (page.size.0 as f32, page.size.1 as f32);
    let on = |frame: usize| {
        let mut places: Vec<Rect> = Vec::new();
        for (seen, place) in &found {
            let step = seen.path.iter().rev().find(|step| step.0 <= frame);
            let Some((_, x, y)) = step.filter(|_| frame < seen.to) else {
                continue;
            };
            let place = moved(*place, (*x as f32 / w, *y as f32 / h));
            let (x, y) = (place.x + place.w / 2.0, place.y + place.h / 2.0);
            // The same one can be there twice, read in two ways.
            let same = |r: &Rect| (r.x..r.x + r.w).contains(&x) && (r.y..r.y + r.h).contains(&y);
            if !gone(place) && !places.iter().any(same) {
                places.push(place);
            }
        }
        places.len()
    };
    // Where each one is read, and no more than some hundred times.
    let mut frames: Vec<usize> = (found.iter())
        .filter_map(|(seen, _)| seen.path.last().map(|step| step.0))
        .collect();
    frames.sort_unstable();
    frames.dedup();
    let every = frames.len().div_ceil(400).max(1);
    frames.into_iter().step_by(every).map(on).max().unwrap_or(0)
}

/// How far the page went to get to each frame on which it moved: what most of its lines did, and at
/// least three. In a zoom each goes its own way.
fn ways(page: &Page) -> BTreeMap<usize, (i32, i32)> {
    let mut all: BTreeMap<usize, BTreeMap<(i32, i32), usize>> = BTreeMap::new();
    for step in page.lines.iter().flat_map(|seen| seen.path.windows(2)) {
        let way = (step[1].1 - step[0].1, step[1].2 - step[0].2);
        *all.entry(step[1].0).or_default().entry(way).or_default() += 1;
    }
    let most = |ways: BTreeMap<(i32, i32), usize>| ways.into_iter().max_by_key(|(_, n)| *n);
    all.into_iter()
        .filter_map(|(frame, ways)| Some((frame, most(ways).filter(|(_, n)| *n > 2)?.0)))
        .collect()
}

/// Where and when to cover what is `wanted` of a page. With `between` the recording has frames that
/// nobody looked at, on which a text is on its way from one place to the next.
fn spots(page: &Page, wanted: &Wanted, between: bool) -> Vec<Spot> {
    // By what they say, to follow each one where it moves.
    let mut texts: BTreeMap<String, (Vec<Stay>, Vec<Start>)> = BTreeMap::new();
    let mut followed: Vec<Stay> = Vec::new();
    let fade = (FADE * page.fps) as usize;
    let mut rooms = Vec::new();
    let ways = ways(page);
    for seen in &page.lines {
        for range in wanted.in_line(&seen.words) {
            let words = &seen.words[range];
            let says: Vec<&str> = words.iter().map(|(word, _)| word.as_str()).collect();
            let place = around(words);
            // Readers measure close to the letters.
            let (x, y) = (place.h * 0.25, place.h * 0.2);
            let place = Rect {
                x: place.x - x,
                y: place.y - y,
                w: place.w + 2.0 * x,
                h: place.h + 2.0 * y,
            };
            let key = says.join(" ").to_lowercase();
            let (ends, starts) = texts.entry(key).or_default();
            let (w, h) = (page.size.0 as f32, page.size.1 as f32);
            let at = |(_, x, y): (usize, i32, i32)| moved(place, (x as f32 / w, y as f32 / h));
            // Before it could be read it was already there: where it stands, or on its way to there.
            let mut then = seen.path[0];
            let before = then.0.saturating_sub(fade)..then.0;
            // In the last two frames it can have come from a line above or below.
            rooms.push((then.0.saturating_sub(2), then.0, wider(at(then), 2.0)));
            if before.clone().any(|frame| ways.contains_key(&(frame + 1))) {
                for frame in before.rev() {
                    let (x, y) = ways.get(&(frame + 1)).copied().unwrap_or_default();
                    then = (frame, then.1 - x, then.2 - y);
                    rooms.push((frame, frame + 1, at(then)));
                }
            } else {
                // It can slide into its place by a line while it fades in.
                let room = Rect {
                    x: at(then).x,
                    w: place.w,
                    ..wider(at(then), 1.0)
                };
                rooms.push((before.start, before.end, room));
            }
            for (i, step) in seen.path.iter().enumerate() {
                let next = seen.path.get(i + 1);
                let to = next.map_or(seen.to, |next| next.0);
                let place = at(*step);
                if let Some(next) = next {
                    followed.push((step.0, to, place));
                    // Each cover is there a frame early and a frame late, which is enough for a
                    // picture that is blurred by its speed.
                    if between {
                        let way = hull(place, at(*next));
                        followed.push((to.saturating_sub(1), to + 1, way));
                    }
                } else {
                    // In a zoom it goes on by up to its height a frame, nobody knows where to. Read
                    // on every frame, it is somewhere around each place.
                    if seen.lost == Some(to) {
                        let brief = to - seen.path[0].0 <= 3;
                        let from = if brief {
                            seen.path[0].0.saturating_sub(1)
                        } else {
                            to
                        };
                        followed.push((from, to + 1, wider(place, 2.0)));
                    }
                    if let Some(lost) = seen.lost.filter(|lost| *lost < to) {
                        for frame in lost..to + 3 {
                            let by = (frame + 1 - lost).min(4) as f32;
                            followed.push((frame, frame + 1, wider(place, by)));
                        }
                    }
                    ends.push((step.0, to, place));
                }
                if i == 0 {
                    starts.push((step.0, place));
                }
            }
        }
    }
    let gap = (GAP * page.fps) as usize;
    let mut all = followed;
    for (ends, starts) in texts.into_values() {
        // Where it was not read for a moment it was on its way from one place to the next.
        for (from, to, place) in ends {
            // Farther than that it is the same words elsewhere.
            let near = |(_, b): &&(usize, Rect)| {
                let far = 4.0 * place.h;
                (b.x - place.x).abs() < far && (b.y - place.y).abs() < far
            };
            // The nearest: a page can have the same name on every line.
            let way = |(_, b): &&(usize, Rect)| (b.x - place.x).abs() + (b.y - place.y).abs();
            let next = starts
                .iter()
                .filter(|(next, _)| (to..=to + gap).contains(next))
                .filter(near)
                .min_by(|a, b| way(a).total_cmp(&way(b)));
            all.push((from, to, place));
            if let Some(&(next, there)) = next {
                all.push((to.saturating_sub(1), next + 1, hull(place, there)));
            }
        }
    }
    let all = fewer(all, rooms);
    let second = |frame: usize| frame as f64 / page.fps;
    // A frame more on both sides: the edit can have another frame rate than the recording.
    let spot = |(from, to, place): Stay| Spot {
        from: second(from.saturating_sub(1)),
        to: second(to + 1),
        place,
    };
    all.into_iter().map(spot).collect()
}

/// The same places in fewer spots: what moves slowly is taken some frames at a time, and places that
/// lie on each other become one. Of `rooms`, before a text could be read, only those count where nothing was
/// covered until then: elsewhere it is one that was read in another way.
fn fewer(all: Vec<Stay>, rooms: Vec<Stay>) -> Vec<Stay> {
    const TOGETHER: usize = 6;
    let near = |a: Rect, b: Rect| {
        let same = |a: f32, b: f32| (a - b).abs() < 0.003;
        same(a.x, b.x) && same(a.y, b.y) && same(a.w, b.w) && same(a.h, b.h)
    };
    let inside = |a: Rect, b: Rect| {
        let (x, y) = (a.x - b.x, a.y - b.y);
        x > -0.002 && y > -0.002 && x + a.w < b.w + 0.002 && y + a.h < b.h + 0.002
    };
    let over = |a: Rect, b: Rect| {
        let w = (a.x + a.w).min(b.x + b.w) - a.x.max(b.x);
        let h = (a.y + a.h).min(b.y + b.h) - a.y.max(b.y);
        let both = hull(a, b);
        // One bar over two lines would hide what is between them.
        w > 0.0 && h > 0.0 && both.w * both.h < 1.3 * (a.w * a.h + b.w * b.h - w * h)
    };
    let mut covered: BTreeMap<usize, Vec<Rect>> = BTreeMap::new();
    for (from, to, place) in &all {
        for frame in *from..*to {
            covered.entry(frame).or_default().push(*place);
        }
    }
    let new = |(_, from, room): &Stay| {
        let (x, y) = (room.x + room.w / 2.0, room.y + room.h / 2.0);
        let before = covered.get(&from.saturating_sub(1)).into_iter().flatten();
        let over = |r: &Rect| (r.x..r.x + r.w).contains(&x) && (r.y..r.y + r.h).contains(&y);
        !before.into_iter().any(over)
    };
    let all: Vec<_> = rooms.into_iter().filter(new).chain(all).collect();
    let (mut long, short): (Vec<_>, Vec<_>) =
        all.into_iter().partition(|(from, to, _)| to - from > 30);
    long.sort_by_key(|(from, ..)| *from);
    let mut frames: BTreeMap<usize, Vec<Rect>> = BTreeMap::new();
    for (from, to, place) in short {
        for frame in from..to.max(from + 1) {
            // Each time from its own place: what it was joined with has gone on since.
            let mut place = place;
            let places = frames.entry(frame).or_default();
            while let Some(i) = places.iter().position(|other| over(*other, place)) {
                place = hull(place, places.swap_remove(i));
            }
            places.push(place);
        }
    }
    let mut done = long.clone();
    let mut open: Vec<Stay> = Vec::new();
    let size = |r: Rect| r.w * r.h;
    for (from, places) in frames {
        let to = from + 1;
        let (on, ended): (Vec<_>, Vec<_>) = open.into_iter().partition(|(_, end, _)| *end >= from);
        done.extend(ended);
        open = on;
        for place in places {
            let held =
                |(start, end, other): &Stay| *start <= from && *end >= to && inside(place, *other);
            if long
                .iter()
                .take_while(|(start, ..)| *start <= from)
                .any(held)
            {
                continue;
            }
            match open.iter_mut().find(|(start, end, other)| {
                let slow = to - start <= TOGETHER
                    && over(*other, place)
                    && size(hull(*other, place)) < 1.6 * size(place);
                *end == from && (near(*other, place) || slow)
            }) {
                Some(same) => (same.1, same.2) = (to, hull(same.2, place)),
                None => open.push((from, to, place)),
            }
        }
    }
    done.extend(open);
    done.sort_by_key(|(from, ..)| *from);
    done
}

/// Covers what is hidden of `asset` at source second `t` in `px`, RGBA pixels of a `w` x `h` picture
/// into which `place` maps fractions of the recording: with one colour, the mean of what is there,
/// so nothing of the letters is left, as there can be under a blur. The picture can be from up to
/// `off` seconds before or after `t`.
pub(crate) fn cover(
    hidden: &Hidden,
    asset: &Asset,
    (t, off): (f64, f64),
    px: &mut [u8],
    (w, h): (u32, u32),
    place: impl Fn(Rect) -> Rect,
) {
    let Some(spots) = hidden.spots.get(&asset.id) else {
        return;
    };
    let now =
        |spot: &&Spot| asset.kind == AssetKind::Image || spot.from <= t + off && t - off < spot.to;
    for spot in spots.iter().filter(now) {
        let on = place(spot.place);
        let side = |from: f32, len: f32, full: u32| {
            let at = |v: f32| (v * full as f32).clamp(0.0, full as f32) as usize;
            at(from)..(at(from + len) + 1).min(full as usize)
        };
        let (xs, ys) = (side(on.x, on.w, w), side(on.y, on.h, h));
        let rows = ys.map(|y| (y * w as usize + xs.start) * 4..(y * w as usize + xs.end) * 4);
        let (mut sum, mut count) = ([0u64; 4], 0u64);
        for row in rows.clone() {
            for p in px[row].as_chunks::<4>().0 {
                sum.iter_mut()
                    .zip(p)
                    .for_each(|(sum, p)| *sum += u64::from(*p));
                count += 1;
            }
        }
        if count == 0 {
            continue;
        }
        let mean = sum.map(|sum| (sum / count) as u8);
        for row in rows {
            px[row].as_chunks_mut::<4>().0.fill(mean);
        }
    }
}

#[cfg(test)]
mod tests;
