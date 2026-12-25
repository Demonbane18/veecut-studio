//! Stickers: small pictures and labels on top of the video. Most are Microsoft's Fluent Emoji,
//! built in; arrows, marks and labels are VeeCut's own shapes and texts, so their words and
//! colours can be changed; and people keep pictures of their own in `~/.veecut/stickers`.
//!
//! In a project a sticker is an ordinary item on an overlay track. A picture is copied into the
//! project's `stickers/` folder, so the project needs nothing from this module once it is made.

mod drawn;
mod list;

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde_json::json;

use crate::config;
use crate::fsutil::write_atomic;
use crate::graphics::{self, Taken, safe_area};
use crate::ops::{self, Op};
use crate::project::{
    Anim, Animate, Asset, AssetKind, AssetRole, Canvas, Clip, Fit, Item, ItemBody, LoopAnim, Point,
    Project, Rect, TrackKind,
};

/// The kinds a gallery sorts stickers into, in its order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Labels,
    Reactions,
    Hands,
    Marks,
    Hearts,
    Food,
    Money,
    School,
    Travel,
    Seasons,
    Things,
}

impl Group {
    pub const ALL: &'static [Self] = &[
        Self::Reactions,
        Self::Labels,
        Self::Marks,
        Self::Hands,
        Self::Hearts,
        Self::Things,
        Self::Food,
        Self::Money,
        Self::School,
        Self::Travel,
        Self::Seasons,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Labels => "Labels",
            Self::Reactions => "Reactions",
            Self::Hands => "Hands",
            Self::Marks => "Marks",
            Self::Hearts => "Hearts",
            Self::Food => "Food",
            Self::Money => "Money",
            Self::School => "School",
            Self::Travel => "Travel",
            Self::Seasons => "Seasons",
            Self::Things => "Things",
        }
    }
}

/// A built-in sticker.
#[derive(Debug)]
pub struct Sticker {
    file: &'static str,
    /// At most three words.
    pub name: &'static str,
    pub group: Group,
    /// What else people call it, in English and Tagalog, the closest words first.
    pub words: &'static str,
    art: Art,
}

#[derive(Debug)]
enum Art {
    /// A 256 pixel WebP picture.
    Picture(&'static [u8]),
    Drawn(drawn::Draw),
}

impl Sticker {
    /// What it is called in requests: `fire`, `thumbs_up`.
    pub fn id(&self) -> &'static str {
        let stem = self.file.strip_suffix("_default").unwrap_or(self.file);
        stem.strip_suffix("_3d").unwrap_or(stem)
    }

    /// Its WebP file, or nothing when it is drawn from shapes and text.
    pub fn picture(&self) -> Option<&'static [u8]> {
        match self.art {
            Art::Picture(bytes) => Some(bytes),
            Art::Drawn(_) => None,
        }
    }

    /// How far `word` is from what this is mostly called. `whole`: only as a whole word.
    fn distance(&self, word: &str, whole: bool) -> Option<usize> {
        let near = |known: &str| {
            let known = known.to_lowercase();
            // One letter or two begin too many words to say what is meant.
            let begins = !whole && word.chars().count() > 1 && known.starts_with(word);
            (known == word)
                .then_some(0)
                .or_else(|| begins.then_some(20))
        };
        let best = |words: &mut dyn Iterator<Item = (usize, &str)>| {
            words.filter_map(|(i, w)| Some(i + near(w)?)).min()
        };
        let words = best(&mut self.words.split(' ').enumerate().map(|(i, w)| (i + 1, w)));
        let name = best(&mut self.name.split(' ').map(|w| (3, w)));
        let id = best(&mut self.id().split(['_', '-']).map(|w| (6, w)));
        let group = best(&mut [(40, self.group.label())].into_iter());
        [words, name, id, group].into_iter().flatten().min()
    }
}

/// Every built-in sticker, by group.
pub fn all() -> impl Iterator<Item = &'static Sticker> {
    let every = || drawn::DRAWN.iter().chain(list::PICTURES);
    let groups = Group::ALL.iter();
    groups.flat_map(move |&group| every().filter(move |sticker| sticker.group == group))
}

/// The words of a request that say which sticker.
fn asked(text: &str) -> Vec<String> {
    const FILLING: &[&str] = &[
        "a", "an", "the", "of", "sticker", "stickers", "emoji", "emojis", "ng", "na", "ang", "sa",
    ];
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty() && !FILLING.contains(word))
        .map(str::to_owned)
        .collect()
}

/// Built-in stickers for these words, in English or Tagalog, the closest first. A word may still
/// be half typed.
pub fn search(words: &str) -> Vec<&'static Sticker> {
    ranked(words, false)
}

/// The one sticker these words name: its id, its name, or whole words for it.
pub fn find(words: &str) -> Option<&'static Sticker> {
    let wanted = words.trim();
    let exact = |s: &&Sticker| s.id() == wanted || s.name.eq_ignore_ascii_case(wanted);
    all()
        .find(exact)
        .or_else(|| ranked(words, true).first().copied())
}

fn ranked(words: &str, whole: bool) -> Vec<&'static Sticker> {
    let asked = asked(words);
    if asked.is_empty() {
        return Vec::new();
    }
    let mut found: Vec<(usize, &'static Sticker)> = all()
        .filter_map(|sticker| {
            let distance = |word: &String| {
                let one = word.strip_suffix('s').filter(|w| w.len() >= 3);
                let near = sticker.distance(word, whole);
                near.or_else(|| sticker.distance(one?, whole))
            };
            let mut far = 0;
            for word in &asked {
                far += distance(word)?;
            }
            // "ok" finds the one called OK before those that only mean it.
            let called = asked.join(" ") == sticker.name.to_lowercase();
            Some((if called { 0 } else { far }, sticker))
        })
        .collect();
    found.sort_by_key(|(far, _)| *far);
    found.into_iter().map(|(_, sticker)| sticker).collect()
}

/// When, where and how a sticker goes in.
#[derive(Clone, Copy, Debug)]
pub struct Put<'a> {
    /// Timeline seconds.
    pub at: f64,
    pub seconds: f64,
    /// Its middle. `None`: clear of the faces, the words and other stickers.
    pub center: Option<Point>,
    /// What it keeps doing once it is there.
    pub repeat: LoopAnim,
    /// An overlay track. `None`: the lowest one with room above everything else.
    pub track: Option<&'a str>,
}

impl Put<'_> {
    pub fn at(at: f64) -> Self {
        Put {
            at,
            seconds: 3.0,
            center: None,
            repeat: LoopAnim::None,
            track: None,
        }
    }
}

/// How large a picture lands: its longer side as a share of the canvas's shorter one.
const SIZE: f32 = 0.27;
/// How long the small pop takes that every sticker lands with.
const POP: f64 = 0.35;

/// Puts a built-in sticker on a free overlay track and returns the id of its item. `dir` is the
/// project's folder, which gets the picture.
pub fn add(project: &mut Project, dir: &Path, sticker: &Sticker, put: &Put) -> Result<String> {
    match sticker.art {
        Art::Picture(bytes) => {
            let name = format!("{}.webp", sticker.name);
            add_picture(project, dir, &name, bytes, put)
        }
        Art::Drawn(draw) => {
            let (size, mut body, motion) = draw(&project.canvas);
            place(project, put, size, |frame| {
                let middle = Point::new(frame.x + frame.w / 2.0, frame.y + frame.h / 2.0);
                match &mut body {
                    ItemBody::Text(text) => {
                        if let Some(letters) = &mut text.style.size {
                            *letters *= frame.w / size.0;
                        }
                        text.position = Some(middle);
                        text.anim_loop = put.repeat;
                    }
                    ItemBody::Shape(shape) => {
                        shape.frame = Some(frame);
                        if let Some(anim) = &mut shape.anim {
                            anim.repeat = put.repeat;
                        }
                    }
                    _ => unreachable!("drawn from shapes and text"),
                }
                (body, motion)
            })
        }
    }
}

/// Puts a picture of the person's own on top of the video as a sticker.
pub fn add_file(project: &mut Project, dir: &Path, file: &Path, put: &Put) -> Result<String> {
    let bytes = fs::read(file).with_context(|| format!("reading {}", file.display()))?;
    let name = file.file_name().context("the picture has no name")?;
    add_picture(project, dir, &name.to_string_lossy(), &bytes, put)
}

fn add_picture(
    project: &mut Project,
    dir: &Path,
    name: &str,
    bytes: &[u8],
    put: &Put,
) -> Result<String> {
    let (width, height) = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()?
        .into_dimensions()
        .with_context(|| format!("{name} is not a picture VeeCut can read"))?;
    let mut next = project.clone();
    let path = stored(dir, name, bytes)?;
    let known = next.assets.iter().find(|asset| asset.path == path);
    let asset = match known {
        Some(asset) => asset.id.clone(),
        None => {
            let id = next.new_id("asset");
            next.assets.push(Asset {
                id: id.clone(),
                path,
                kind: AssetKind::Image,
                role: AssetRole::Image,
                duration: 0.0,
                width,
                height,
                fps: 0.0,
                has_audio: false,
            });
            id
        }
    };
    let size = landing_size(&next.canvas, width, height);
    let id = place(&mut next, put, size, |frame| {
        let mut clip = Clip::new(asset, 0.0);
        clip.frame = Some(frame);
        clip.fit = Fit::Contain;
        clip.anim = Some(Animate {
            enter: Anim::Pop,
            repeat: put.repeat,
            seconds: POP,
            ..Animate::default()
        });
        (ItemBody::Clip(clip), None)
    })?;
    *project = next;
    Ok(id)
}

/// How much of the canvas a picture of `width` x `height` pixels takes when it lands.
fn landing_size(canvas: &Canvas, width: u32, height: u32) -> (f32, f32) {
    let short = canvas.width.min(canvas.height) as f32;
    let long = width.max(height).max(1) as f32;
    let share = |side: u32, whole: u32| SIZE * short * side as f32 / long / whole as f32;
    (share(width, canvas.width), share(height, canvas.height))
}

/// The frame of a sticker that is a picture as large as it landed, about where its middle is.
pub fn usual_frame(project: &Project, clip: &Clip) -> Option<Rect> {
    let asset = project.asset(&clip.asset)?;
    let (w, h) = landing_size(&project.canvas, asset.width, asset.height);
    let middle = (clip.frame).map_or(Point::CENTER, |now| {
        Point::new(now.x + now.w / 2.0, now.y + now.h / 2.0)
    });
    Some(Rect {
        x: middle.x - w / 2.0,
        y: middle.y - h / 2.0,
        w,
        h,
    })
}

/// Writes the picture into the project's `stickers/` folder once and returns its path there. A
/// different picture of that name keeps it.
fn stored(dir: &Path, name: &str, bytes: &[u8]) -> Result<PathBuf> {
    let name = Path::new(name);
    let stem = name.file_stem().unwrap_or_default().to_string_lossy();
    let ending = name.extension().unwrap_or_default().to_string_lossy();
    for n in 1.. {
        let numbered = if n == 1 {
            format!("{stem}.{ending}")
        } else {
            format!("{stem}-{n}.{ending}")
        };
        let path = Path::new(FOLDER).join(numbered);
        let file = dir.join(&path);
        match fs::read(&file) {
            Ok(there) if there == bytes => return Ok(path),
            Ok(_) => {}
            Err(_) => {
                fs::create_dir_all(dir.join(FOLDER))
                    .with_context(|| format!("making {FOLDER} in {}", dir.display()))?;
                write_atomic(&file, bytes)?;
                return Ok(path);
            }
        }
    }
    unreachable!("some number is free")
}

/// The folder of a project, and of `~/.veecut`, that holds sticker pictures.
const FOLDER: &str = "stickers";

fn place(
    project: &mut Project,
    put: &Put,
    size: (f32, f32),
    body: impl FnOnce(Rect) -> (ItemBody, Option<crate::project::Motion>),
) -> Result<String> {
    let end = project.duration();
    if put.at > end && end > 0.0 {
        bail!(
            "{:.1} s is past the end of the video, which is {end:.1} s long",
            put.at
        );
    }
    let (start, duration) = ops::time_for(project, put.at, put.seconds);
    let frame = spot(project, (start, start + duration), size, put.center);
    let mut next = project.clone();
    let track = match put.track {
        Some(track) => track.to_owned(),
        None => {
            let end = start + duration;
            ops::free_track(&mut next, TrackKind::Overlay, "Stickers", start, end)?
        }
    };
    let id = next.new_id("sticker");
    let (body, motion) = body(frame);
    let mut item = Item::new(id.clone(), start, duration, body);
    item.motion = motion;
    ops::apply(&mut next, &Op::AddItem { track, item })?;
    *project = next;
    Ok(id)
}

/// Where one tries to put something, across and down the room there is, the best places first.
const PLACES: [(f32, f32); 14] = [
    (1.0, 0.1),
    (0.0, 0.1),
    (1.0, 0.5),
    (0.0, 0.5),
    (1.0, 0.85),
    (0.0, 0.85),
    (0.5, 0.0),
    (0.5, 1.0),
    (1.0, 0.3),
    (0.0, 0.3),
    (1.0, 0.7),
    (0.0, 0.7),
    (1.0, 1.0),
    (0.0, 1.0),
];

/// Between a sticker and the captions, as a share of the canvas's height. They step aside for a
/// label, and that pops in.
const AWAY: f32 = 0.02;

/// Where something of `size` goes: around `center`, or a place clear of the faces, of what already
/// lies over the video then and of the captions. Titles and captions are drawn over stickers, so
/// one under them would not be seen. Without room it gets smaller, and in the end covers as little
/// as it can.
fn spot(project: &Project, span: (f64, f64), (w, h): (f32, f32), center: Option<Point>) -> Rect {
    if let Some(at) = center {
        return Rect {
            x: at.x - w / 2.0,
            y: at.y - h / 2.0,
            w,
            h,
        };
    }
    let safe = safe_area(&project.canvas);
    let faces = graphics::faces(project, "", span);
    let taken = Taken::of(project, &faces, span, 100.0);
    let around = (AWAY, AWAY);
    let mut best = (f32::INFINITY, Rect::FULL);
    for size in [1.0, 0.8, 0.6, 0.45] {
        let (w, h) = (w * size, h * size);
        for (across, down) in PLACES {
            let wanted = Rect {
                x: safe.x + (safe.w - w).max(0.0) * across,
                y: safe.y + (safe.h - h).max(0.0) * down,
                w,
                h,
            };
            let (_, frame) = taken.place(wanted, around, (true, true));
            let covered = taken.cost(frame, around);
            if covered == 0.0 {
                return frame;
            }
            if covered < best.0 {
                best = (covered, frame);
            }
        }
    }
    best.1
}

/// Whether an item of `project` is a sticker.
pub fn is_sticker(project: &Project, item: &Item) -> bool {
    item.id.starts_with("sticker")
        || (item.clip())
            .and_then(|clip| project.asset(&clip.asset))
            .is_some_and(is_picture)
}

/// Whether a file of a project is there as the picture of a sticker.
pub fn is_picture(asset: &Asset) -> bool {
    asset.path.starts_with(FOLDER)
}

/// What a sticker keeps doing while it is there.
pub fn repeat(item: &Item) -> LoopAnim {
    match &item.body {
        ItemBody::Clip(clip) => clip.anim.unwrap_or_default().repeat,
        ItemBody::Shape(shape) => shape.anim.unwrap_or_default().repeat,
        ItemBody::Text(text) => text.anim_loop,
        _ => LoopAnim::None,
    }
}

/// The name of the sticker that `item` shows.
pub fn name(project: &Project, item: &Item) -> Option<&'static str> {
    if let Some(clip) = item.clip() {
        let asset = project
            .asset(&clip.asset)
            .filter(|asset| is_picture(asset))?;
        let file = asset.path.file_stem()?.to_str()?;
        // A second file of that name ends in "-2".
        let numbered = |rest: &str| rest.is_empty() || rest[1..].parse::<u32>().is_ok();
        let own = |s: &&Sticker| {
            let rest = file.strip_prefix(s.name);
            rest.is_some_and(|rest| numbered(rest) && !rest.starts_with(char::is_alphanumeric))
        };
        return all().find(own).map(|sticker| sticker.name);
    }
    let turn = |motion: Option<&crate::project::Motion>| {
        let first = motion.and_then(|motion| motion.keys.first());
        first.map_or(0.0, |key| key.rotate)
    };
    let drawn = |s: &&Sticker| match &s.art {
        Art::Drawn(draw) => {
            let (_, body, motion) = draw(&project.canvas);
            match (&body, &item.body) {
                (ItemBody::Text(own), ItemBody::Text(there)) => own.text == there.text,
                (ItemBody::Shape(own), ItemBody::Shape(there)) => {
                    own.kind == there.kind && turn(motion.as_ref()) == turn(item.motion.as_ref())
                }
                _ => false,
            }
        }
        Art::Picture(_) => false,
    };
    let found = is_sticker(project, item).then(|| all().find(drawn));
    found.flatten().map(|sticker| sticker.name)
}

/// The op that makes a sticker keep doing `repeat`.
pub fn set_repeat(item: &Item, repeat: LoopAnim) -> Op {
    let patch = match &item.body {
        ItemBody::Text(_) => json!({ "anim_loop": repeat }),
        _ => json!({ "anim": { "repeat": repeat } }),
    };
    Op::Patch {
        item: item.id.clone(),
        patch,
    }
}

/// Pictures the person keeps as stickers, newest first.
pub fn mine() -> Vec<PathBuf> {
    let mut found: Vec<_> = fs::read_dir(config::home().join(FOLDER))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| is_readable(&entry.path()))
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .collect();
    found.sort_by(|a, b| b.cmp(a));
    found.into_iter().map(|(_, path)| path).collect()
}

/// Whether a file's name says it is a picture that can be a sticker.
pub fn is_readable(path: &Path) -> bool {
    let ending = path.extension().unwrap_or_default().to_ascii_lowercase();
    ["png", "webp", "jpg", "jpeg"].iter().any(|e| ending == *e)
}

/// Keeps a copy of a picture among the person's own stickers, no larger than one needs to be.
pub fn keep(file: &Path) -> Result<PathBuf> {
    const MOST: u32 = 1024;
    let mut picture = image::ImageReader::open(file)
        .and_then(|reader| reader.with_guessed_format())
        .with_context(|| format!("reading {}", file.display()))?
        .decode()
        .with_context(|| format!("{} is not a picture VeeCut can read", file.display()))?;
    if picture.width().max(picture.height()) > MOST {
        picture = picture.thumbnail(MOST, MOST);
    }
    let mut bytes = std::io::Cursor::new(Vec::new());
    picture
        .to_rgba8()
        .write_to(&mut bytes, image::ImageFormat::Png)?;
    let name = file.with_extension("png");
    let name = name.file_name().context("the picture has no name")?;
    let home = config::home();
    let path = stored(&home, &name.to_string_lossy(), bytes.get_ref())?;
    Ok(home.join(path))
}

#[cfg(test)]
mod tests;
