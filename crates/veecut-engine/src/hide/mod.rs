//! Covers text on the screen of a recording that people should not see: names, links, or words
//! somebody typed. The recording is read from one end to the other, on every frame on which
//! something moved, because a name that shows for a single frame can be read by pausing there. The
//! project keeps the places by recording ([`Hidden`]), so they stay right through cuts, zooms and
//! "cut less", and the renderer covers them before it does anything else with the picture.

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
pub(crate) use find::first_name;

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
    /// It could not be followed, and stays where it was until the next read.
    #[serde(skip)]
    lost: bool,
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
        pages.push((asset.id.clone(), page));
    }
    let lines = || {
        pages
            .iter()
            .flat_map(|(_, page)| page.lines.iter().map(|seen| &*seen.words))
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
    all.spots.clear();
    for (asset, page) in &pages {
        all.spots.insert(asset.clone(), spots(page, &wanted));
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
    let mut maybe = often(maybe);
    maybe.retain(|name| wanted.in_line(&[(name.clone(), Rect::FULL)]).is_empty());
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
        maybe,
        missing,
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
            lost: false,
        };
        Page {
            fps: 1.0,
            size,
            lines: read::lines(&picture, size)?.into_iter().map(seen).collect(),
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
    let id = format!("4 {} {} {:?}", path.display(), meta.len(), meta.modified()?);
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
                continue;
            }
            // Once it is calm again, one look at what came.
            if !calm {
                let (lost, scrolled) = follow(&mut there, at, (last, &frame), size);
                let new = other > MUCH && scrolled * 2 < there.len();
                read = new || lost * 2 > there.len() || at - moved[0].0 >= often;
            }
        }
        moved.push((at, frame.clone()));
        if read {
            let lines = read::lines(&frame, size)?;
            look(lines, at, to, &moved, size, &mut there, &mut ended);
            moved = vec![moved.pop().expect("just pushed")];
        }
    }
    ended.extend(there);
    Ok(ended)
}

/// Takes what was read on the last frame of `moved`: lines that are there already go on, others end
/// here, and new ones are followed back to where they came into the picture.
fn look(
    mut lines: Vec<Vec<Word>>,
    at: usize,
    to: usize,
    moved: &[(usize, Vec<u8>)],
    size: (usize, usize),
    there: &mut Vec<Seen>,
    ended: &mut Vec<Seen>,
) {
    for mut seen in std::mem::take(there) {
        let place = seen.place_at(seen.path.len() - 1, size);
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
            seen.lost = false;
            there.push(seen);
        } else if !seen.lost && moved.len() > 1 {
            // The reader missed it or read it in another way: its pixels were there until now.
            there.push(seen);
        } else {
            seen.to = at;
            ended.push(seen);
        }
    }
    for words in lines {
        let mut seen = Seen {
            to,
            words,
            path: vec![(at, 0, 0)],
            lost: false,
        };
        let (mut x, mut y) = (0, 0);
        for pair in moved.windows(2).rev() {
            let step = seen.path[0];
            let way = (step.1 - x, step.2 - y);
            (x, y) = (step.1, step.2);
            let found = shift(
                seen.place_at(0, size),
                (&pair[1].1, &pair[0].1),
                size,
                &[(0, 0), way],
                size.1 / 3,
            );
            let Some((dx, dy)) = found else {
                // It faded in, or came with a new page, some time after the last read.
                seen.path[0].0 = moved[0].0 + 1;
                break;
            };
            seen.path.insert(0, (pair[0].0, x + dx, y + dy));
        }
        there.push(seen);
    }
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
    let mut ways = vec![(0, 0)];
    // Most lines of a page move together: after a few have looked everywhere the others try that.
    let (mut lost, mut scrolled, mut searches) = (0, 0, 6);
    for seen in there {
        if seen.lost {
            lost += 1;
            continue;
        }
        let &(_, x, y) = seen.path.last().expect("it was seen");
        let place = seen.place_at(seen.path.len() - 1, size);
        let wide = if searches > 0 { size.1 / 3 } else { 3 };
        match shift(place, frames, size, &ways, wide) {
            Some((0, 0)) => {}
            Some((dx, dy)) => {
                scrolled += 1;
                seen.path.push((at, x + dx, y + dy));
                if !ways.contains(&(dx, dy)) {
                    searches -= i32::from(searches > 0);
                    ways.push((dx, dy));
                }
            }
            None => {
                searches -= i32::from(searches > 0);
                seen.lost = true;
                lost += 1;
            }
        }
    }
    (lost, scrolled)
}

/// How far, in pixels, what is at `place` in the first frame is from there in the second one: one of
/// `ways`, or up to `wide` pixels up or down.
fn shift(
    place: Rect,
    (a, b): (&[u8], &[u8]),
    (w, h): (usize, usize),
    ways: &[(i32, i32)],
    wide: usize,
) -> Option<(i32, i32)> {
    /// The mean difference of a pixel up to which it is the same picture, encoded twice.
    const SAME: u32 = 9;
    let side = |from: f32, len: f32, full: usize| {
        let at = |v: f32| (v * full as f32).clamp(0.0, full as f32 - 1.0) as i32;
        (at(from), at(from + len))
    };
    let ((x0, x1), (y0, y1)) = (side(place.x, place.w, w), side(place.y, place.h, h));
    if x1 - x0 < 4 || y1 - y0 < 3 {
        return None;
    }
    // Enough points to tell one line of small letters from another.
    let (across, down) = ((x1 - x0).min(96), (y1 - y0).min(8));
    let points: Vec<(i32, i32, u8)> = (0..down)
        .flat_map(|j| (0..across).map(move |i| (i, j)))
        .map(|(i, j)| (x0 + i * (x1 - x0) / across, y0 + j * (y1 - y0) / down))
        .map(|(x, y)| (x, y, a[y as usize * w + x as usize]))
        .collect();
    let other = |(dx, dy): (i32, i32), limit: u32| {
        let (mut sum, mut count) = (0, 0);
        for &(x, y, was) in &points {
            let (x, y) = (x + dx, y + dy);
            if (0..w as i32).contains(&x) && (0..h as i32).contains(&y) {
                sum += u32::from(was.abs_diff(b[y as usize * w + x as usize]));
                count += 1;
                if sum > limit * points.len() as u32 {
                    return u32::MAX;
                }
            }
        }
        // Out of the picture but for an edge
        if count * 4 < points.len() as u32 {
            u32::MAX
        } else {
            sum / count
        }
    };
    let fits = |way: &&(i32, i32)| other(**way, SAME) <= SAME;
    if let Some(way) = ways.iter().find(fits) {
        return Some(*way);
    }
    let base = ways.last().copied().unwrap_or_default();
    let wide = wide as i32;
    let near = (-wide..=wide).map(|dy| {
        (
            base.0 * i32::from(wide <= 3),
            base.1 * i32::from(wide <= 3) + dy,
        )
    });
    let best = near
        .map(|way| (other(way, SAME), way))
        .min_by_key(|(other, _)| *other)?;
    (best.0 <= SAME).then_some(best.1)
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

/// Where and when to cover what is `wanted` of a page.
fn spots(page: &Page, wanted: &Wanted) -> Vec<Spot> {
    // By what they say, to follow each one where it moves.
    let mut texts: BTreeMap<String, Vec<(usize, usize, Rect)>> = BTreeMap::new();
    let fade = (FADE * page.fps) as usize;
    let mut rooms = Vec::new();
    for seen in &page.lines {
        for range in wanted.in_line(&seen.words) {
            let words = &seen.words[range];
            let says: Vec<&str> = words.iter().map(|(word, _)| word.as_str()).collect();
            let place = around(words);
            // Readers measure close to the letters.
            let (x, y) = (place.h * 0.35, place.h * 0.2);
            let place = Rect {
                x: place.x - x,
                y: place.y - y,
                w: place.w + 2.0 * x,
                h: place.h + 2.0 * y,
            };
            let key = says.join(" ").to_lowercase();
            let all = texts.entry(key).or_default();
            let (w, h) = (page.size.0 as f32, page.size.1 as f32);
            if let [(from, ..), ..] = seen.path[..] {
                // It can slide into its place by a line while it fades in.
                let room = Rect {
                    y: place.y - place.h,
                    h: place.h * 3.0,
                    ..place
                };
                rooms.push((from.saturating_sub(fade), from, room));
            }
            // Three steps of a moving line together, for a third of the spots.
            for steps in seen.path.chunks(3) {
                let places = steps
                    .iter()
                    .map(|(_, x, y)| moved(place, (*x as f32 / w, *y as f32 / h)));
                let after = seen
                    .path
                    .partition_point(|step| step.0 <= steps[steps.len() - 1].0);
                let to = seen.path.get(after).map_or(seen.to, |step| step.0);
                // The last place of them can be a long one.
                let last = steps[steps.len() - 1].0;
                let hull = places.clone().reduce(hull).expect("a chunk has steps");
                if steps.len() > 1 {
                    all.push((steps[0].0, last, hull));
                }
                all.push((last, to, places.last().expect("a chunk has steps")));
            }
        }
    }
    let gap = (GAP * page.fps) as usize;
    let mut all: Vec<(usize, usize, Rect)> = Vec::new();
    for mut places in texts.into_values() {
        places.sort_by_key(|(from, ..)| *from);
        // Where it was not read for a moment it was on its way from one place to the next.
        for i in 0..places.len() {
            let (from, to, place) = places[i];
            // Farther than that it is the same words elsewhere.
            let near = |(.., b): &&(usize, usize, Rect)| {
                let far = 4.0 * place.h;
                (b.x - place.x).abs() < far && (b.y - place.y).abs() < far
            };
            let later = places[i + 1..]
                .iter()
                .take_while(|(from, ..)| *from <= to + gap);
            // The nearest: a page can have the same name on every line.
            let way =
                |(.., b): &&(usize, usize, Rect)| (b.x - place.x).abs() + (b.y - place.y).abs();
            let next = later
                .filter(|(next, ..)| *next >= to)
                .filter(near)
                .min_by(|a, b| way(a).total_cmp(&way(b)));
            all.push((from, to, place));
            // Blurred by its speed it is a little early in the new place, or late in the old one.
            if let Some(&(next, _, there)) = next {
                all.push((to.saturating_sub(1), next + 1, hull(place, there)));
            }
        }
    }
    let all = fewer(all, rooms);
    let second = |frame: usize| frame as f64 / page.fps;
    // A frame more on both sides: the edit can have another frame rate than the recording.
    let spot = |(from, to, place): (usize, usize, Rect)| Spot {
        from: second(from.saturating_sub(1)),
        to: second(to + 1),
        place,
    };
    all.into_iter().map(spot).collect()
}

/// The same places in fewer spots: what moves is taken three frames at a time, and places that lie
/// on each other become one. Of `rooms`, before a text could be read, only those count where nothing was
/// covered until then: elsewhere it is one that was read in another way.
fn fewer(
    all: Vec<(usize, usize, Rect)>,
    rooms: Vec<(usize, usize, Rect)>,
) -> Vec<(usize, usize, Rect)> {
    const STEP: usize = 3;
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
        for slice in from / STEP..to.div_ceil(STEP) {
            covered.entry(slice).or_default().push(*place);
        }
    }
    let new = |(_, from, room): &(usize, usize, Rect)| {
        let (x, y) = (room.x + room.w / 2.0, room.y + room.h / 2.0);
        let before = covered
            .get(&(from / STEP).saturating_sub(1))
            .into_iter()
            .flatten();
        let over = |r: &Rect| (r.x..r.x + r.w).contains(&x) && (r.y..r.y + r.h).contains(&y);
        !before.into_iter().any(over)
    };
    let all: Vec<_> = rooms.into_iter().filter(new).chain(all).collect();
    let (mut long, short): (Vec<_>, Vec<_>) =
        all.into_iter().partition(|(from, to, _)| to - from > 30);
    long.sort_by_key(|(from, ..)| *from);
    let mut slices: BTreeMap<usize, Vec<Rect>> = BTreeMap::new();
    for (from, to, mut place) in short {
        for slice in from / STEP..to.max(from + 1).div_ceil(STEP) {
            let places = slices.entry(slice).or_default();
            while let Some(i) = places.iter().position(|other| over(*other, place)) {
                place = hull(place, places.swap_remove(i));
            }
            places.push(place);
        }
    }
    let mut done = long.clone();
    let mut open: Vec<(usize, usize, Rect)> = Vec::new();
    for (slice, places) in slices {
        let (from, to) = (slice * STEP, (slice + 1) * STEP);
        let (on, ended): (Vec<_>, Vec<_>) = open.into_iter().partition(|(_, end, _)| *end >= from);
        done.extend(ended);
        open = on;
        for place in places {
            let held = |(start, end, other): &(usize, usize, Rect)| {
                *start <= from && *end >= to && inside(place, *other)
            };
            if long
                .iter()
                .take_while(|(start, ..)| *start <= from)
                .any(held)
            {
                continue;
            }
            match open
                .iter_mut()
                .find(|(_, end, other)| *end == from && near(*other, place))
            {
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
/// so nothing of the letters is left, as there can be under a blur.
pub(crate) fn cover(
    hidden: &Hidden,
    asset: &Asset,
    t: f64,
    px: &mut [u8],
    (w, h): (u32, u32),
    place: impl Fn(Rect) -> Rect,
) {
    let Some(spots) = hidden.spots.get(&asset.id) else {
        return;
    };
    let now = |spot: &&Spot| asset.kind == AssetKind::Image || spot.from <= t && t < spot.to;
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
