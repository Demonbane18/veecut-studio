//! Captions: adding and removing them, their looks by name, their size, and misheard words.

use anyhow::{Result, bail};
use serde_json::json;

use super::timemap::caption_words;
use super::{Edit, Report, nothing, quote, text};
use crate::captions;
use crate::graphics::{self, FaceFit, Graphics};
use crate::ops::{self, Op};
use crate::project::{
    Caption, CaptionMode, CaptionStyle, Clip, Color, Item, ItemBody, Project, Rect, SCENERY, Track,
    TrackKind, VideoKind, Word,
};
use crate::recipes::{self, count};
use crate::render;
use crate::style::{Placement, Spot};
use crate::transcript::{Transcript, TranscriptWord};

/// The caption looks by the names people know them by, for whoever shows them to choose from.
pub fn named_looks() -> Vec<(&'static str, CaptionStyle)> {
    let action = super::find("caption_style").expect("an action of its own");
    let names = action.inputs.iter().find_map(|input| match &input.kind {
        super::InputKind::Choice { options, .. } => Some(*options),
        _ => None,
    });
    let name = |id| names?.iter().find(|(known, _)| *known == id).map(|n| n.1);
    looks()
        .into_iter()
        .map(|(id, look)| (name(id).unwrap_or(id), look))
        .collect()
}

/// Id and the caption settings of each look. Everything else about captions stays. None of them but
/// the subtitle gets a box behind it, whatever the footage: their letters have an outline that is
/// wide enough to read on anything, or turn dark on a light picture.
pub(super) fn looks() -> [(&'static str, CaptionStyle); 13] {
    const LEMON: Color = Color::rgb(0xFF, 0xE1, 0x00);
    const LIME: Color = Color::rgb(0x4A, 0xF2, 0x6C);
    const PINK: Color = Color::rgb(0xFF, 0x6F, 0xB5);
    const SKY: Color = Color::rgb(0x8F, 0xD8, 0xFF);
    const CREAM: Color = Color::rgb(0xFF, 0xF6, 0xE3);
    const GOLD: Color = Color::rgb(0xFF, 0xC7, 0x4D);
    const CYAN: Color = Color::rgb(0x4D, 0xEB, 0xFF);
    /// The thinnest outline that keeps small letters readable without a box.
    const THIN: f32 = 0.08;
    // The word that is said is white and the others a shade darker. With both white, the renderer
    // gives the others the accent colour, so that the word can be told at all.
    const SOFT: Color = Color::rgb(0xCF, 0xD3, 0xDB);
    let base = CaptionStyle::default();
    [
        // What a first cut has.
        ("white_yellow", base.clone()),
        (
            "big_yellow",
            CaptionStyle {
                mode: CaptionMode::Highlight,
                font: "Anton".into(),
                size: 0.068,
                color: LEMON,
                highlight: Color::WHITE,
                stroke: 0.14,
                max_words: 3,
                max_chars: 14,
                ..base.clone()
            },
        ),
        (
            "clean",
            CaptionStyle {
                mode: CaptionMode::Highlight,
                font: "Poppins".into(),
                size: 0.04,
                color: SOFT,
                highlight: Color::WHITE,
                stroke: THIN,
                uppercase: false,
                max_words: 5,
                max_chars: 24,
                ..base.clone()
            },
        ),
        (
            "karaoke",
            CaptionStyle {
                mode: CaptionMode::Highlight,
                font: "Montserrat".into(),
                size: 0.046,
                highlight: LIME,
                uppercase: false,
                max_words: 6,
                max_chars: 22,
                ..base.clone()
            },
        ),
        (
            "bold_pop",
            CaptionStyle {
                mode: CaptionMode::WordPop,
                font: "Archivo Black".into(),
                size: 0.075,
                stroke: 0.14,
                max_words: 3,
                ..base.clone()
            },
        ),
        (
            "subtitle",
            CaptionStyle {
                mode: CaptionMode::Subtitle,
                font: "Inter".into(),
                size: 0.045,
                stroke: 0.08,
                uppercase: false,
                position: 0.88,
                max_words: 10,
                max_chars: 42,
                ..base.clone()
            },
        ),
        (
            "minimal",
            CaptionStyle {
                mode: CaptionMode::Highlight,
                font: "DM Sans".into(),
                size: 0.03,
                color: SOFT,
                highlight: Color::WHITE,
                stroke: THIN,
                uppercase: false,
                max_words: 5,
                max_chars: 28,
                ..base.clone()
            },
        ),
        (
            "hype",
            CaptionStyle {
                mode: CaptionMode::WordPop,
                font: "Bebas Neue".into(),
                size: 0.1,
                color: Color::rgb(0xC8, 0xFF, 0x3D),
                max_words: 3,
                ..base.clone()
            },
        ),
        (
            "candy",
            CaptionStyle {
                mode: CaptionMode::Highlight,
                font: "Poppins".into(),
                size: 0.052,
                highlight: PINK,
                uppercase: false,
                max_chars: 16,
                ..base.clone()
            },
        ),
        (
            "handwritten",
            CaptionStyle {
                mode: CaptionMode::Highlight,
                font: "Kaushan Script".into(),
                size: 0.064,
                highlight: SKY,
                uppercase: false,
                max_words: 4,
                max_chars: 18,
                ..base.clone()
            },
        ),
        (
            "elegant",
            CaptionStyle {
                mode: CaptionMode::Highlight,
                font: "Playfair Display".into(),
                size: 0.056,
                color: CREAM,
                highlight: GOLD,
                stroke: 0.1,
                uppercase: false,
                max_words: 4,
                max_chars: 18,
                ..base.clone()
            },
        ),
        (
            "storytime",
            CaptionStyle {
                mode: CaptionMode::Reveal,
                font: "Poppins".into(),
                size: 0.046,
                highlight: Color::WHITE,
                stroke: 0.0,
                ink_on_light: true,
                uppercase: false,
                max_words: 6,
                max_chars: 18,
                ..base.clone()
            },
        ),
        (
            "arcade",
            CaptionStyle {
                mode: CaptionMode::Highlight,
                font: "Press Start 2P".into(),
                size: 0.032,
                highlight: CYAN,
                stroke: 0.16,
                max_chars: 12,
                ..base
            },
        ),
    ]
}

pub(super) fn shown(p: &Project) -> bool {
    p.captions.mode != CaptionMode::Off && !captions::current(p).is_empty()
}

/// Captions for what is said where none are shown, as in a recording that came later.
fn add_missing(edit: &mut Edit) -> Result<Report> {
    const THERE: &str = "The captions are already there.";
    let dir = edit.scene.dir();
    let heard = if recipes::unheard(dir, &edit.p)? {
        match edit.listen() {
            Err(error) if error.is::<recipes::NobodySpeaks>() => return nothing(THERE),
            heard => heard?,
        }
    } else {
        recipes::heard(dir, &edit.p)?
    };
    let mut pages = captions::current(&edit.p).to_vec();
    let mut new = captions::build_all(&edit.p, &heard);
    new.retain(|page| {
        // Two voices that begin together leave the first a page of no length.
        let over = |old: &Item| {
            old.start < page.end() - 0.05 && old.end() > page.start + 0.05
                || (old.start - page.start).abs() < 0.05
        };
        !pages.iter().any(over)
    });
    let Some(first) = new.first().map(|page| page.start + page.duration / 2.0) else {
        return nothing(THERE);
    };
    let n = new.len();
    pages.extend(new);
    pages.sort_by(|a, b| a.start.total_cmp(&b.start));
    for (i, page) in pages.iter_mut().enumerate() {
        page.id = format!("cap-{}", i + 1);
    }
    let ops = captions::replacement_ops(&edit.p, pages)?;
    ops::apply_all(&mut edit.p, &ops)?;
    edit.look_at = Some(first);
    Ok(("Added the missing captions".into(), Some(count(n, "page"))))
}

pub(super) fn add(edit: &mut Edit) -> Result<Report> {
    if shown(&edit.p) {
        return add_missing(edit);
    }
    if edit.p.captions.mode == CaptionMode::Off {
        set(edit, "mode", json!(CaptionMode::Highlight))?;
    }
    if captions::current(&edit.p).is_empty() {
        let heard = edit.listen()?;
        edit.find_faces()?;
        let pages = captions::build_all(&edit.p, &heard);
        if pages.is_empty() {
            bail!("The words VeeCut heard are all in parts that were cut.");
        }
        let ops = captions::replacement_ops(&edit.p, pages)?;
        ops::apply_all(&mut edit.p, &ops)?;
    }
    let pages = captions::current(&edit.p);
    edit.look_at = pages.first().map(|page| page.start + page.duration / 2.0);
    let n = pages.len();
    edit.changed = pages.iter().map(|page| page.id.clone()).collect();
    Ok(("Added captions".into(), Some(count(n, "page"))))
}

pub(super) fn remove(edit: &mut Edit) -> Result<Report> {
    let mut ops = Vec::new();
    for (ti, track) in edit.p.tracks.iter().enumerate() {
        if track.kind == TrackKind::Captions && !track.items.is_empty() {
            ops.push(Op::Set {
                path: format!("/tracks/{ti}/items"),
                value: json!([]),
            });
        }
    }
    if ops.is_empty() {
        return nothing("There are no captions to remove.");
    }
    ops::apply_all(&mut edit.p, &ops)?;
    Ok(("Removed the captions".into(), None))
}

fn set(edit: &mut Edit, field: &str, value: serde_json::Value) -> Result<()> {
    ops::apply(
        &mut edit.p,
        &Op::Set {
            path: format!("/captions/{field}"),
            value,
        },
    )?;
    Ok(())
}

fn need_captions(edit: &mut Edit) -> Result<()> {
    if !shown(&edit.p) {
        add(edit)?;
    }
    Ok(())
}

/// Changes the captions to `look`, at the place where they are. Only subtitles belong at the
/// bottom, so going to them and back moves the captions.
fn in_place(p: &Project, now: &CaptionStyle, look: &CaptionStyle) -> CaptionStyle {
    let position = if look.mode == CaptionMode::Subtitle {
        look.position
    } else if now.mode == CaptionMode::Subtitle {
        CaptionStyle::default().position
    } else {
        now.position
    };
    // Where the words are the whole picture, a look does not make them small.
    let alone = p.track(SCENERY).is_some() && look.mode != CaptionMode::Subtitle;
    let (size, max_words) = match alone {
        true => (look.size.max(now.size), look.max_words.min(now.max_words)),
        false => (look.size, look.max_words),
    };
    CaptionStyle {
        position,
        size,
        max_words,
        fixed: now.fixed && position == now.position,
        ..look.clone()
    }
}

/// Puts `look` on the captions, and their words on new pages when it needs other ones. Letters
/// that would lie on a head there go to where they do not.
pub(super) fn wear(p: &mut Project, look: &CaptionStyle) -> Result<()> {
    let before = p.captions.clone();
    let next = in_place(p, &before, look);
    let lines = |s: &CaptionStyle| {
        let font = (s.font.clone(), s.uppercase, s.size.to_bits());
        (s.mode, s.max_words, s.max_chars, font)
    };
    let regroup = lines(&next) != lines(&before);
    set_all(p, &next)?;
    if regroup {
        settle(p)?;
    }
    off_the_heads(p)?;
    in_one_place(p)
}

/// Says that the camera gave way to the captions, if it did since `before`.
fn note_zooms(edit: &mut Edit, before: &Project) {
    let zooms = |item: &Item| item.clip().map(|clip| (clip.zooms.clone(), clip.focus));
    let pairs = edit.p.main().items.iter().zip(&before.main().items);
    match pairs.filter(|(new, old)| zooms(new) != zooms(old)).count() {
        0 => {}
        n => edit.warnings.push(format!(
            "The camera moves less in {}, so that the captions stay in one place.",
            count(n, "shot")
        )),
    }
}

/// Takes back the zooms that keep a caption from the height of the others, since a caption that
/// jumps over the face disturbs more than a camera that stays where it is.
pub(super) fn in_one_place(p: &mut Project) -> Result<()> {
    if p.captions.fixed || !shown(p) {
        return Ok(());
    }
    let ops = Graphics::new().caption_reframes(p, true);
    ops::apply_all(p, &ops)?;
    Ok(())
}

/// How far the hair goes over a detected face, as a part of the face's height.
const HAIR: f32 = 0.4;

/// What a viewer minds about the places of `pages`, with the faces that are on screen during each:
/// letters on a face most, then a jump to the other half of the picture, then letters on hair.
fn in_the_way(pages: &[graphics::CaptionPlacement], faces: &[Vec<Rect>]) -> f32 {
    let on_head = |(page, faces): (&graphics::CaptionPlacement, &Vec<Rect>)| {
        // The letters, without the room for their shadow.
        let room = page.size * 0.3;
        let (top, bottom) = (page.bounds.y + room, page.bounds.y + page.bounds.h - room);
        let covers = |hair: f32| {
            faces.iter().any(|face| {
                page.bounds.x < face.x + face.w
                    && page.bounds.x + page.bounds.w > face.x
                    && top < face.y + face.h
                    && bottom > face.y - face.h * hair
            })
        };
        match page.face == graphics::FaceFit::Hidden || covers(0.0) {
            true => 3.0,
            false if covers(HAIR) => 1.0,
            false => 0.0,
        }
    };
    let upper = |page: &graphics::CaptionPlacement| page.bounds.y + page.bounds.h / 2.0 < 0.5;
    let jumps = pages.windows(2).filter(|p| upper(&p[0]) != upper(&p[1]));
    pages.iter().zip(faces).map(on_head).sum::<f32>() + 2.0 * jumps.count() as f32
}

/// A copy of `p` with the caption pages of its first minutes, by which their place is judged, so
/// that a press on a look is as quick on an hour of talk.
fn judged(p: &Project) -> Project {
    const JUDGED: usize = 160;
    let mut judged = p.clone();
    for track in &mut judged.tracks {
        if track.kind == TrackKind::Captions {
            track.items.truncate(JUDGED);
        }
    }
    judged
}

/// Moves captions that are too large for the place where they are off the heads of people: to the
/// lower or the upper end of the picture, or a little smaller, whichever disturbs the least.
/// Captions that somebody gave a place stay there.
fn off_the_heads(p: &mut Project) -> Result<()> {
    if p.faces.is_empty() || p.captions.fixed || !shown(p) {
        return Ok(());
    }
    let mut other = judged(p);
    let mut graphics = Graphics::new();
    let pages = graphics.caption_placements(&other);
    let faces = pages.iter();
    let faces = faces.map(|page| graphics::faces_between(p, page.start, page.end));
    let faces: Vec<Vec<Rect>> = faces.collect();
    let now = p.captions.clone();
    let mut best = (in_the_way(&pages, &faces), now.clone());
    // Smaller letters are harder to read, on every page.
    for (size, harder) in [(1.0, 0.0), (0.88, 0.25), (0.76, 0.6)] {
        let harder = harder * pages.len() as f32;
        for position in [now.position, 0.78, 0.16] {
            if best.0 <= harder {
                break;
            }
            other.captions.size = now.size * size;
            other.captions.position = position;
            let cost = harder + in_the_way(&graphics.caption_placements(&other), &faces);
            if cost < best.0 {
                best = (cost, other.captions.clone());
            }
        }
    }
    if best.1 != now {
        set_all(p, &best.1)?;
    }
    Ok(())
}

/// Moves the captions, `way` in words: to where somebody wants them, or off the faces.
pub(super) fn shift(edit: &mut Edit, to: &str, way: &str) -> Result<Report> {
    need_captions(edit)?;
    let before = edit.p.clone();
    edit.find_faces()?;
    if to == "clear" {
        if edit.p.faces.values().all(Vec::is_empty) {
            return nothing("VeeCut sees no face in this video.");
        }
        set(edit, "fixed", json!(false))?;
        off_the_heads(&mut edit.p)?;
        let mut graphics = edit.graphics();
        let places = |pages: &[graphics::CaptionPlacement]| -> Vec<Rect> {
            pages.iter().map(|page| page.bounds).collect()
        };
        let old = places(&graphics.caption_placements(&before));
        let pages = graphics.caption_placements(&edit.p);
        if places(&pages) == old {
            return nothing("The captions keep off the face already.");
        }
        let hidden = pages.iter().filter(|p| p.face == FaceFit::Hidden).count();
        if hidden > 0 {
            edit.warnings.push(format!(
                "There is no room beside the face for {}.",
                count(hidden, "caption")
            ));
        }
    } else if !put(edit, to)? {
        return nothing(match to {
            "higher" => "The captions are as high as they go.",
            "lower" => "The captions are as low as they go.",
            _ => "The captions are there already.",
        });
    }
    look_at_page(edit);
    Ok((format!("Moved the captions {way}"), Some(String::new())))
}

/// Gives the caption page at `at`, or at the playhead, other words in its own time.
pub(super) fn rewrite(edit: &mut Edit, new: &str) -> Result<Report> {
    let at = edit.values.seconds("at").unwrap_or(edit.scene.at);
    let pages = captions::current(&edit.p);
    let far = |page: &Item| (page.start - at).max(at - page.end()).max(0.0);
    let near = pages.iter().min_by(|a, b| far(a).total_cmp(&far(b)));
    let Some(page) = near.filter(|page| far(page) < 1.0) else {
        bail!("No caption is on screen at {}.", super::clock(at));
    };
    let words: Vec<(usize, Word)> = page_words(page)
        .unwrap_or_default()
        .iter()
        .map(|w| (0, w.clone()))
        .collect();
    if words.is_empty() || new.trim().is_empty() {
        bail!("Say what the caption should be.");
    }
    let old: Vec<&str> = words.iter().map(|(_, w)| w.text.as_str()).collect();
    let old = old.join(" ");
    if old == new {
        return nothing("It says that already.");
    }
    let typed = new.split_whitespace().map(str::to_string);
    let words = respell(&words, new, false).into_iter().zip(typed);
    let words: Vec<Word> = words
        .map(|((_, word), text)| Word { text, ..word })
        .collect();
    let id = page.id.clone();
    edit.look_at = Some(page.start + page.duration / 2.0);
    ops::apply(
        &mut edit.p,
        &Op::Patch {
            item: id.clone(),
            patch: json!({ "words": words }),
        },
    )?;
    edit.changed.push(id);
    Ok((
        format!("Changed {} to {}", quote(&old, 30), quote(new, 30)),
        Some(String::new()),
    ))
}

/// How many pages lie on eyes or a mouth, and how many on another text.
fn covering(p: &Project, graphics: &mut Graphics) -> (usize, usize) {
    let mut on = (0, 0);
    let pages = graphics.caption_placements(p);
    for page in pages.iter().filter(|page| page.face == FaceFit::Kept) {
        let busy = super::place::busy(p, graphics, page.start, page.end, "");
        let lies = |r: &Rect| super::place::overlap(page.bounds, *r) > 1e-4;
        let mut looks = (busy.faces.iter()).map(|face| graphics::eyes_to_mouth(*face));
        if looks.any(|part| lies(&part)) {
            on.0 += 1;
        } else if busy.texts.iter().any(lies) {
            on.1 += 1;
        }
    }
    on
}

/// Puts the captions where somebody wants them, and there they stay. Higher and lower are the next
/// height that way where they cover no face. False when they are there already.
fn put(edit: &mut Edit, place: &str) -> Result<bool> {
    let mut graphics = edit.graphics();
    let mut other = judged(&edit.p);
    // Where most pages are now, which can be somewhere else than they were asked to be.
    let middle = |pages: &[graphics::CaptionPlacement]| {
        let mut heights: Vec<f32> = pages
            .iter()
            .map(|page| page.bounds.y + page.bounds.h / 2.0)
            .collect();
        heights.sort_by(f32::total_cmp);
        heights.get(heights.len() / 2).copied()
    };
    let Some(now) = middle(&graphics.caption_placements(&other)) else {
        return Ok(false);
    };
    let spot = |spot| Placement::Named(spot).fraction();
    let heights: Vec<f32> = match place {
        "top" => vec![spot(Spot::Upper), 0.18, 0.12],
        "middle" => vec![spot(Spot::Middle)],
        "bottom" => vec![spot(Spot::Lower), 0.82, 0.88],
        _ => {
            let step = if place == "higher" { -0.1 } else { 0.1 };
            let heights = (1..10).map(|n| now + step * n as f32);
            heights.filter(|at| (0.05..0.95).contains(at)).collect()
        }
    };
    // Somebody put them there before.
    let is = |at: &f32| (at - edit.p.captions.position).abs() < 0.001;
    if edit.p.captions.fixed
        && !["higher", "lower"].contains(&place)
        && heights.iter().any(is)
        && covering(&other, &mut graphics) == (0, 0)
    {
        return Ok(false);
    }
    // The part of the pages that covers something, how many those are, the height, and new pages.
    type Tried = (f32, (usize, usize), f32, Option<Vec<Item>>);
    let mut best: Option<Tried> = None;
    // Pages of one line reach further to an edge than those of two or three.
    let edge = ["top", "bottom"].contains(&place);
    for lower in [false, true] {
        let mut pages = None;
        if lower {
            if !edge || best.as_ref().is_some_and(|best| best.0 == 0.0) {
                break;
            }
            let one = regrouped(&edit.p, &edit.p, captions::ROWS - 1)?;
            replace(&mut other, one.clone())?;
            other = judged(&other);
            pages = Some(one);
        }
        for &height in &heights {
            (other.captions.position, other.captions.fixed) = (height, true);
            let drawn = graphics.caption_placements(&other);
            // The edge of the picture holds them back.
            if middle(&drawn).is_none_or(|new| (new - now).abs() < 0.02) {
                continue;
            }
            let on = covering(&other, &mut graphics);
            let part = (on.0 + on.1) as f32 / drawn.len().max(1) as f32;
            if best.as_ref().is_none_or(|best| part < best.0) {
                best = Some((part, on, height, pages.clone()));
            }
            if on == (0, 0) {
                break;
            }
        }
    }
    let Some((_, on, height, pages)) = best else {
        return Ok(false);
    };
    if let Some(pages) = pages {
        replace(&mut edit.p, pages)?;
    }
    set(edit, "position", json!((height * 1000.0).round() / 1000.0))?;
    set(edit, "fixed", json!(true))?;
    for (n, what) in [(on.0, "a face"), (on.1, "a text")] {
        match n {
            0 => {}
            1 => (edit.warnings).push(format!("1 caption covers {what} there.")),
            n => (edit.warnings).push(format!("{n} captions cover {what} there.")),
        }
    }
    Ok(true)
}

pub(super) fn style(edit: &mut Edit) -> Result<Report> {
    if edit.values.choice("of") == "titles" {
        return text::restyle(edit);
    }
    let color = edit.values.color("color");
    let highlight = edit.values.color("highlight");
    let named = edit.values.given("style");
    need_captions(edit)?;
    let before = edit.p.captions.clone();
    let mut next = before.clone();
    // A colour on its own keeps the look; anything else picks one.
    if named.is_some() || color.is_none() && highlight.is_none() {
        next = in_place(&edit.p, &before, &look(edit.values.choice("style")));
    }
    if let Some(color) = color {
        next.color = color;
        if next.highlight == color {
            next.highlight = Color::WHITE;
        }
        if next.color == Color::WHITE && next.highlight == Color::WHITE {
            next.highlight = Color::YELLOW;
        }
    }
    next.highlight = highlight.unwrap_or(next.highlight);
    if next == before {
        return nothing("The captions already look like that.");
    }
    let old = edit.p.clone();
    wear(&mut edit.p, &next)?;
    if edit.p.captions == before {
        // The same look, which had found its place already.
        return nothing("The captions already look like that.");
    }
    note_zooms(edit, &old);
    look_at_page(edit);
    let name = super::understand::color_name;
    let title = match (named, color, highlight) {
        (None, Some(color), _) => format!("Captions in {}", name(color)),
        (None, None, Some(color)) => format!("The spoken word in {}", name(color)),
        _ => format!("{} captions", look_name(edit.values.choice("style"))),
    };
    Ok((title, Some(String::new())))
}

/// The look with this id, one of the choices of `caption_style`.
pub(super) fn look(id: &str) -> CaptionStyle {
    let look = looks().into_iter().find(|(known, _)| *known == id);
    look.expect("a checked choice").1
}

pub(super) fn look_name(id: &str) -> &'static str {
    super::list::choice_label("caption_style", "style", id)
}

fn look_at_page(edit: &mut Edit) {
    let at = edit.scene.at;
    let pages = captions::current(&edit.p);
    edit.look_at = pages
        .iter()
        .find(|page| page.contains(at))
        .or(pages.first())
        .map(|page| page.start + page.duration / 2.0);
}

/// Groups the words on the captions track into new pages for the caption settings.
pub(super) fn repage(p: &mut Project) -> Result<()> {
    let pages = regrouped(p, p, captions::ROWS)?;
    replace(p, pages)
}

/// The same for new letters, all in one size: the largest up to the one of the settings that nearly
/// every page has room for.
pub(super) fn settle(p: &mut Project) -> Result<()> {
    let before = p.clone();
    fit(p)?;
    if p.captions.size < 0.99 * before.captions.size && !p.faces.is_empty() {
        // The camera gives way before the letters do.
        let mut calm = before;
        repage(&mut calm)?;
        in_one_place(&mut calm)?;
        fit(&mut calm)?;
        if calm.captions.size > 1.02 * p.captions.size {
            *p = calm;
        }
    }
    in_one_place(p)
}

fn fit(p: &mut Project) -> Result<()> {
    let (size, pages) = captions::settle(p, |at, rows| regrouped(p, at, rows))?;
    if size != p.captions.size {
        let path = "/captions/size".into();
        let value = json!(size);
        ops::apply(p, &Op::Set { path, value })?;
    }
    replace(p, pages)
}

fn replace(p: &mut Project, pages: Vec<Item>) -> Result<()> {
    if !pages.is_empty() {
        let ops = captions::replacement_ops(p, pages)?;
        ops::apply_all(p, &ops)?;
    }
    Ok(())
}

/// The words on the captions track of `from` in new pages for the caption settings of `p`, mostly of
/// `rows` lines. The words stay as they are, with every correction and time.
fn regrouped(from: &Project, p: &Project, rows: usize) -> Result<Vec<Item>> {
    // Under a screen that was made smaller for them there is room for one line.
    let rows = if recipes::writing::has_room(p) {
        1
    } else {
        rows
    };
    if p.kind == VideoKind::MusicVideo {
        // A page of a song is a sung line, or a part of one.
        let lines: Vec<captions::Line> = (captions::current(from).iter())
            .filter_map(|page| {
                let words = page_words(page).filter(|words| !words.is_empty())?;
                let words = words
                    .iter()
                    .map(|word| moved_by(word, page.start))
                    .collect();
                let to = page.end();
                Some(captions::Line { to, words })
            })
            .collect();
        return Ok(captions::lyrics(p, &lines, rows));
    }
    let mut words = caption_words(from);
    words.sort_by(|a, b| a.start.total_cmp(&b.start));
    let Some(last) = words.last() else {
        return Ok(Vec::new());
    };
    // So long that every word is in it. The pages still end with the video.
    let end = last.end.max(p.duration()) + 1.0;
    // The page builder reads a recording through the cuts. Here the recording is the timeline
    // itself, so a page still ends where a clip does.
    let mut timeline = p.clone();
    let mut starts: Vec<f64> = p.main().items.iter().map(|item| item.start).collect();
    if starts.is_empty() {
        // Only a voice so far.
        starts.push(0.0);
    }
    timeline.tracks = vec![Track {
        items: starts
            .iter()
            .enumerate()
            .map(|(i, &start)| {
                Item::new(
                    format!("clip-{i}"),
                    start,
                    starts.get(i + 1).copied().unwrap_or(end) - start,
                    ItemBody::Clip(Clip::new("timeline", start)),
                )
            })
            .collect(),
        ..p.main().clone()
    }];
    let spoken = Transcript {
        asset: "timeline".into(),
        provider: String::new(),
        language: None,
        duration: end,
        words: words
            .iter()
            .map(|w| TranscriptWord {
                text: w.text.clone(),
                start: w.start,
                end: w.end,
                confidence: None,
            })
            .collect(),
    };
    let mut pages = captions::build_in(&timeline, &spoken, rows, super::length(p));
    let placed: usize = pages
        .iter()
        .map(|page| page_words(page).map_or(0, <[Word]>::len))
        .sum();
    if placed != words.len() {
        bail!("The captions could not be laid out again; nothing changed.");
    }
    let mut marked = words.iter().map(|w| w.emphasis);
    for page in &mut pages {
        if let ItemBody::Caption(caption) = &mut page.body {
            for (word, emphasis) in caption.words.iter_mut().zip(&mut marked) {
                word.emphasis = emphasis;
            }
        }
    }
    Ok(pages)
}

/// Captions in a new shape of the video. They keep their share of the height, as in any video of
/// that shape, get new pages, and go under a picture that leaves room there.
pub(super) fn in_new_shape(edit: &mut Edit) -> Result<()> {
    recipes::writing::fill_again(&mut edit.p)?;
    if !shown(&edit.p) {
        return Ok(());
    }
    if !edit.p.captions.fixed
        && recipes::writing::make_room(&mut edit.p, edit.scene.dir())?.is_some()
    {
        return settle(&mut edit.p);
    }
    let p = &edit.p;
    let mut next = p.captions.clone();
    let safe = graphics::safe_area(&p.canvas);
    let floor = safe.y + safe.h;
    let size = (p.canvas.width, p.canvas.height);
    let bottom = |item: &Item| {
        let clip = item.clip()?;
        let asset = p
            .asset(&clip.asset)
            .filter(|a| a.width > 0 && a.height > 0)?;
        let whole = (asset.width, asset.height);
        let place = render::canvas_rect(clip, whole, size, 0.0, item.duration, Rect::FULL);
        Some(place.y + place.h)
    };
    let bottom = p.main().items.iter().filter_map(bottom);
    let bottom = bottom.fold(0.0, f32::max);
    let free = !next.fixed && next.mode != CaptionMode::Subtitle;
    let under = free && bottom > 0.5 && floor - bottom > 2.5 * next.size;
    if under {
        next.position = (bottom + floor) / 2.0;
    } else if free && p.kind == VideoKind::Tutorial {
        next.position = 0.88;
    }
    set_all(&mut edit.p, &next)?;
    settle(&mut edit.p)?;
    // One page of three lines lifts all of them onto the picture, so the letters give way first.
    let on_it = |p: &Project| {
        let pages = graphics::placed_captions(p);
        pages.iter().any(|page| page.bounds.y < bottom - 0.002)
    };
    for _ in 0..5 {
        if !under || !on_it(&edit.p) {
            break;
        }
        next.size = edit.p.captions.size * 0.92;
        next.position = edit.p.captions.position;
        set_all(&mut edit.p, &next)?;
        settle(&mut edit.p)?;
    }
    Ok(())
}

fn set_all(p: &mut Project, captions: &CaptionStyle) -> Result<()> {
    let path = "/captions".into();
    let value = json!(captions);
    ops::apply(p, &Op::Set { path, value })?;
    Ok(())
}

fn page_words(page: &Item) -> Option<&[Word]> {
    match &page.body {
        ItemBody::Caption(caption) => Some(&caption.words),
        _ => None,
    }
}

const SIZES: std::ops::RangeInclusive<f32> = 0.02..=0.2;

pub(super) fn size(edit: &mut Edit) -> Result<Report> {
    let bigger = edit.values.choice("size") == "bigger";
    if edit.values.choice("of") == "titles" {
        return text::resize(edit, bigger);
    }
    need_captions(edit)?;
    let now = edit.p.captions.size;
    let exact = edit.values.given("height").is_some();
    let next = match exact {
        true => edit.values.number("height") as f32,
        false => (now * if bigger { 1.25 } else { 0.8 }).clamp(*SIZES.start(), *SIZES.end()),
    };
    if (next - now).abs() < 0.001 {
        return nothing(match bigger {
            _ if exact => "The captions have that size already.",
            true => "The captions are as big as they get.",
            false => "The captions are as small as they get.",
        });
    }
    let bigger = next > now;
    let dir = edit.scene.dir();
    let mut graphics = Graphics::new();
    graphics.load_project_fonts(&edit.p, dir);
    let before = drawn(&mut graphics, &edit.p);
    let old = edit.p.clone();
    let steps = if exact { 100_000.0 } else { 1000.0 };
    set(edit, "size", json!((next * steps).round() / steps))?;
    if recipes::writing::has_room(&edit.p) {
        // One line has room under the screen, so the larger the letters, the fewer of them.
        let chars = edit.p.captions.max_chars as f32 * now / next;
        set(edit, "max_chars", json!(chars.round().max(12.0) as usize))?;
    }
    match exact {
        true => repage(&mut edit.p).and_then(|()| in_one_place(&mut edit.p))?,
        false => settle(&mut edit.p)?,
    }
    // Letters that have no room to grow stay as they are drawn.
    let least = 1.0 + (next / now - 1.0) * 0.3;
    if bigger && drawn(&mut graphics, &edit.p) < before * least {
        return nothing(if edit.p.captions.font == "Anton" {
            "The captions have no room to get bigger."
        } else {
            "The captions have no room to get bigger. “Big yellow” has narrower letters."
        });
    }
    note_zooms(edit, &old);
    look_at_page(edit);
    Ok((
        if bigger {
            "Made the captions bigger"
        } else {
            "Made the captions smaller"
        }
        .into(),
        Some(String::new()),
    ))
}

/// The size most caption pages are drawn at.
pub(super) fn drawn(graphics: &mut Graphics, p: &Project) -> f32 {
    let mut sizes: Vec<f32> = graphics
        .caption_placements(p)
        .iter()
        .map(|page| page.size)
        .collect();
    sizes.sort_by(f32::total_cmp);
    sizes.get(sizes.len() / 2).copied().unwrap_or_default()
}

fn letters(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn punctuation(text: &str) -> (&str, &str) {
    let word = |c: char| c.is_alphanumeric();
    let from = text.find(word).unwrap_or(0);
    let to = text.rfind(word).map_or(text.len(), |i| {
        i + text[i..].chars().next().map_or(0, char::len_utf8)
    });
    (&text[..from], &text[to.max(from)..])
}

pub(super) fn fix_word(edit: &mut Edit) -> Result<Report> {
    let wrong = edit.values.text("wrong").expect("required");
    let right = edit.values.text("right").expect("required");
    if wrong == right {
        return nothing("Both words are the same.");
    }
    let wanted = letters(&wrong);
    if wanted.is_empty() || letters(&right).is_empty() {
        bail!("Give the wrong word and the right one.");
    }
    // Every caption word with its page, at its timeline time.
    let mut words: Vec<(usize, Word)> = Vec::new();
    let track = edit.p.track_of_kind(TrackKind::Captions);
    let pages = captions::current(&edit.p).to_vec();
    for (page, item) in pages.iter().enumerate() {
        words.extend(
            page_words(item)
                .unwrap_or_default()
                .iter()
                .map(|w| (page, moved_by(w, item.start))),
        );
    }
    let touched = respell_all(&mut words, &wanted, &right);
    let mut fixed = touched.len();
    let mut ops = Vec::new();
    if let Some(track) = track.filter(|_| fixed > 0) {
        let mut items = Vec::new();
        for (page, mut item) in pages.into_iter().enumerate() {
            let own: Vec<Word> = words
                .iter()
                .filter(|(p, _)| *p == page)
                .map(|(_, w)| moved_by(w, -item.start))
                .collect();
            if !own.is_empty() {
                if touched.contains(&page) {
                    edit.changed.push(item.id.clone());
                    edit.look_at.get_or_insert(item.start + item.duration / 2.0);
                }
                item.body = ItemBody::Caption(Caption { words: own });
                items.push(item);
            }
        }
        ops.push(Op::Set {
            path: format!("/tracks/{track}/items"),
            value: json!(items),
        });
    }
    // A word ends where its letters do. "Next stop: the Moon." ends with a full stop by itself.
    let edge = |letter: Option<char>| match letter.is_some_and(char::is_alphanumeric) {
        true => r"\b",
        false => "",
    };
    let (first, last) = (wrong.chars().next(), wrong.chars().last());
    let pattern = format!("{}{}{}", edge(first), regex::escape(&wrong), edge(last));
    let part = regex::RegexBuilder::new(&pattern)
        .case_insensitive(true)
        .build()?;
    // All that a title says, whatever sign it ends with: "What's next?" for "What's next".
    let all = regex::Regex::new(r"(?s)^.*$")?;
    for item in edit.p.tracks.iter().flat_map(|track| &track.items) {
        if let ItemBody::Text(text) = &item.body
            && let is_all = letters(&text.text) == wanted
            && (is_all || part.is_match(&text.text))
        {
            let whole = if is_all { &all } else { &part };
            let new = whole.replace_all(&text.text, regex::NoExpand(&right));
            if new != text.text {
                fixed += whole.find_iter(&text.text).count();
                ops.push(Op::Patch {
                    item: item.id.clone(),
                    patch: json!({ "text": new }),
                });
                edit.changed.push(item.id.clone());
                edit.look_at.get_or_insert(item.start + 0.5);
            }
        }
    }
    if fixed == 0 {
        bail!(
            "{} is not in the captions or titles.{}",
            quote(&wrong, 40),
            nearest_word(&words, &wrong)
                .map(|w| format!(" The closest is {}.", quote(w, 40)))
                .unwrap_or_default()
        );
    }
    let before = edit.p.clone();
    ops::apply_all(&mut edit.p, &ops)?;
    if edit.p == before {
        return nothing(format!("It already says {}.", quote(&right, 40)));
    }
    if super::reading::still_says(edit, &wrong) {
        edit.warnings.push(format!(
            "The voice still says {}. “Say it differently” has it read again.",
            quote(&wrong, 40)
        ));
    }
    keep_right(edit, &wanted, &right);
    Ok((
        format!("Changed {} to {}", quote(&wrong, 30), quote(&right, 30)),
        Some(count(fixed, "place")),
    ))
}

/// Whether `text` is among the `words`.
pub(super) fn says(words: &[(usize, Word)], text: &str) -> bool {
    let wanted = letters(text);
    !wanted.is_empty() && (0..words.len()).any(|i| said_at(&words[i..], &wanted).is_some())
}

/// How many words from the first on spell `wanted`, ignoring case, punctuation, spaces and an
/// "'s" at the end.
fn said_at(words: &[(usize, Word)], wanted: &str) -> Option<usize> {
    let mut rest = wanted;
    for (i, (_, word)) in words.iter().enumerate() {
        let said = letters(&word.text);
        if said.is_empty() && i == 0 {
            return None;
        }
        match rest.strip_prefix(said.as_str()) {
            Some("") => return Some(i + 1),
            Some(left) => rest = left,
            None => {
                let whole = said.strip_suffix('s')?;
                return (possessive(&word.text) && whole == rest).then_some(i + 1);
            }
        }
    }
    None
}

/// Puts `right` in place of `wrong` wherever the `words` say it. What stands beside each word stays
/// with it; that of every place where something changed comes back.
pub(super) fn swap(words: &mut Vec<(usize, Word)>, wrong: &str, right: &str) -> Vec<usize> {
    respell_all(words, &letters(wrong), right)
}

/// Writes `right` wherever `words` say `wanted`. Returns the page of each place.
fn respell_all(words: &mut Vec<(usize, Word)>, wanted: &str, right: &str) -> Vec<usize> {
    let mut touched = Vec::new();
    let mut i = 0;
    while i < words.len() {
        let Some(n) = said_at(&words[i..], wanted) else {
            // "Littra" in "Taurus-Littra"
            if let Some(text) = respell_part(&words[i].1.text, wanted, right) {
                touched.push(words[i].0);
                words[i].1.text = text;
            }
            i += 1;
            continue;
        };
        let opens = i == 0 || words[i - 1].1.text.ends_with(['.', '?', '!']);
        let new = respell(&words[i..i + n], right, opens);
        touched.push(words[i].0);
        let added = new.len();
        words.splice(i..i + n, new);
        i += added;
    }
    touched
}

/// Corrects the word in what VeeCut heard too, or captions that are made again would bring the
/// wrong one back.
fn keep_right(edit: &mut Edit, wanted: &str, right: &str) {
    let dir = edit.scene.dir();
    for heard in recipes::heard(dir, &edit.p).unwrap_or_default() {
        if !edit
            .transcripts
            .iter()
            .any(|(_, known)| known.asset == heard.asset)
        {
            let file = recipes::transcript_path(dir, &heard.asset);
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            edit.transcripts.push((name.into_owned(), heard));
        }
    }
    edit.transcripts.retain_mut(|(_, heard)| {
        let mut words: Vec<(usize, Word)> = (heard.words.iter())
            .map(|word| {
                let (text, start, end) = (word.text.clone(), word.start, word.end);
                let emphasis = false;
                (
                    0,
                    Word {
                        text,
                        start,
                        end,
                        emphasis,
                    },
                )
            })
            .collect();
        let touched = respell_all(&mut words, wanted, right);
        let new = words.into_iter().map(|(_, word)| {
            let at = heard.words.partition_point(|old| old.start < word.start);
            let same = heard.words.get(at).filter(|old| old.text == word.text);
            TranscriptWord {
                confidence: same.and_then(|old| old.confidence),
                text: word.text,
                start: word.start,
                end: word.end,
            }
        });
        heard.words = new.collect();
        !touched.is_empty()
    });
}

/// `text` with `right` for the part of it between hyphens that spells `wanted`. None when it has no
/// such part, or already says so.
fn respell_part(text: &str, wanted: &str, right: &str) -> Option<String> {
    let parts = text.split_inclusive(['-', '–', '/']);
    let mut parts: Vec<String> = parts.map(str::to_string).collect();
    if parts.len() < 2 {
        return None;
    }
    let part = parts.iter_mut().find(|part| letters(part) == wanted)?;
    let (before, after) = punctuation(part);
    let right = right.strip_prefix(before).unwrap_or(right);
    *part = format!("{before}{right}{after}");
    Some(parts.concat()).filter(|new| new != text)
}

fn possessive(text: &str) -> bool {
    let text = text.trim_end_matches(|c: char| !c.is_alphanumeric());
    text.ends_with("'s") || text.ends_with("’s")
}

/// `right` in the time and with the punctuation of the words it replaces.
fn respell(old: &[(usize, Word)], right: &str, opens: bool) -> Vec<(usize, Word)> {
    let (first, last) = (&old[0].1, &old[old.len() - 1].1);
    let mut texts: Vec<String> = right.split_whitespace().map(str::to_string).collect();
    let (before, _) = punctuation(&first.text);
    let (_, after) = punctuation(&last.text);
    if opens
        && first.text.contains(|c: char| c.is_alphabetic())
        && first
            .text
            .trim_start_matches(|c: char| !c.is_alphabetic())
            .starts_with(char::is_uppercase)
    {
        let mut chars = texts[0].chars();
        if let Some(c) = chars.next() {
            texts[0] = c.to_uppercase().chain(chars).collect();
        }
    }
    // "₱45" becomes "₱60" for "60" and for "₱60".
    if !texts[0].starts_with(before) {
        texts[0].insert_str(0, before);
    }
    let end = texts.len() - 1;
    if possessive(&last.text) && !possessive(&texts[end]) {
        texts[end].push_str("'s");
    }
    if texts[end].ends_with(char::is_alphanumeric) {
        texts[end].push_str(after);
    }
    let total: usize = texts.iter().map(|t| t.chars().count()).sum();
    let same = texts.len() == old.len();
    let (from, to) = (first.start, last.end);
    let mut done = 0;
    texts
        .into_iter()
        .enumerate()
        .map(|(i, text)| {
            let (start, end) = if same {
                (old[i].1.start, old[i].1.end)
            } else {
                let share = |n: usize| from + (to - from) * n as f64 / total.max(1) as f64;
                let start = share(done);
                done += text.chars().count();
                (start, share(done))
            };
            (
                old[if same { i } else { 0 }].0,
                Word {
                    text,
                    start,
                    end,
                    emphasis: old[i.min(old.len() - 1)].1.emphasis,
                },
            )
        })
        .collect()
}

fn moved_by(word: &Word, by: f64) -> Word {
    Word {
        start: word.start + by,
        end: word.end + by,
        ..word.clone()
    }
}

fn nearest_word<'w>(words: &'w [(usize, Word)], wrong: &str) -> Option<&'w str> {
    let wanted = letters(wrong);
    words
        .iter()
        .map(|(_, w)| {
            let said = letters(&w.text);
            let long = said.chars().count().max(wanted.chars().count()).max(1);
            let far = super::understand::distance(&wanted, &said) as f64 / long as f64;
            (far, w.text.trim_matches(|c: char| !c.is_alphanumeric()))
        })
        .filter(|(far, _)| *far <= 0.5)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, text)| text)
}
