//! Captions: adding and removing them, their looks by name, their size, and misheard words.

use anyhow::{Result, bail};
use serde_json::json;

use super::timemap::caption_words;
use super::{Edit, Report, nothing, quote};
use crate::captions;
use crate::graphics::Graphics;
use crate::ops::{self, Op};
use crate::project::{
    Caption, CaptionMode, CaptionStyle, Clip, Color, Item, ItemBody, Project, Track, TrackKind,
    Word,
};
use crate::recipes::{self, count};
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

/// Id and the caption settings of each look. Everything else about captions stays.
pub(super) fn looks() -> [(&'static str, CaptionStyle); 6] {
    const LEMON: Color = Color::rgb(0xFF, 0xE1, 0x00);
    const LIME: Color = Color::rgb(0x4A, 0xF2, 0x6C);
    // The word that is said is white and the others a shade darker. With both white, the renderer
    // gives the others the accent colour, so that the word can be told at all.
    const SOFT: Color = Color::rgb(0xCF, 0xD3, 0xDB);
    let base = CaptionStyle::default();
    [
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
                stroke: 0.05,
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
                stroke: 0.0,
                uppercase: false,
                max_words: 5,
                max_chars: 28,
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
        let over = |old: &Item| old.start < page.end() - 0.05 && old.end() > page.start + 0.05;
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
/// bottom, so going to them and back is the one time a look moves the captions.
fn in_place(now: &CaptionStyle, look: &CaptionStyle) -> CaptionStyle {
    let position = if look.mode == CaptionMode::Subtitle {
        look.position
    } else if now.mode == CaptionMode::Subtitle {
        CaptionStyle::default().position
    } else {
        now.position
    };
    CaptionStyle {
        position,
        fixed: now.fixed && position == now.position,
        ..look.clone()
    }
}

/// Puts `look` on the captions, and their words on new pages when it needs other ones.
pub(super) fn wear(p: &mut Project, look: &CaptionStyle) -> Result<()> {
    let before = p.captions.clone();
    let next = in_place(&before, look);
    let regroup = next.mode != before.mode
        || (next.max_words, next.max_chars) != (before.max_words, before.max_chars);
    let path = "/captions".into();
    ops::apply(
        p,
        &Op::Set {
            path,
            value: json!(next),
        },
    )?;
    if regroup {
        repage(p)?;
    }
    Ok(())
}

pub(super) fn style(edit: &mut Edit) -> Result<Report> {
    let color = edit.values.color("color");
    let named = edit.values.given("style");
    need_captions(edit)?;
    let before = edit.p.captions.clone();
    let mut next = before.clone();
    // A colour on its own keeps the look; anything else picks one.
    if named.is_some() || color.is_none() {
        let id = edit.values.choice("style");
        let (_, look) = looks()
            .into_iter()
            .find(|(known, _)| *known == id)
            .expect("a checked choice");
        next = in_place(&before, &look);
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
    if next == before {
        return nothing("The captions already look like that.");
    }
    wear(&mut edit.p, &next)?;
    look_at_page(edit);
    let label = |id: &str| super::list::choice_label("caption_style", "style", id);
    Ok((
        match (named, color) {
            (None, Some(color)) => {
                format!("Captions in {}", super::understand::color_name(color))
            }
            _ => format!("{} captions", label(edit.values.choice("style"))),
        },
        Some(String::new()),
    ))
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

/// Groups the words on the captions track into new pages for the caption settings. The words stay
/// as they are, with every correction and time.
pub(super) fn repage(p: &mut Project) -> Result<()> {
    let mut words = caption_words(p);
    words.sort_by(|a, b| a.start.total_cmp(&b.start));
    let Some(end) = words.last().map(|w| w.end.max(super::length(p)) + 1.0) else {
        return Ok(());
    };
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
    let mut pages = captions::build(&timeline, &spoken);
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
    let ops = captions::replacement_ops(p, pages)?;
    ops::apply_all(p, &ops)?;
    Ok(())
}

fn page_words(page: &Item) -> Option<&[Word]> {
    match &page.body {
        ItemBody::Caption(caption) => Some(&caption.words),
        _ => None,
    }
}

const SIZES: std::ops::RangeInclusive<f32> = 0.02..=0.12;

pub(super) fn size(edit: &mut Edit) -> Result<Report> {
    need_captions(edit)?;
    let bigger = edit.values.choice("size") == "bigger";
    let now = edit.p.captions.size;
    let next = (now * if bigger { 1.25 } else { 0.8 }).clamp(*SIZES.start(), *SIZES.end());
    if (next - now).abs() < 0.001 {
        return nothing(if bigger {
            "The captions are as big as they get."
        } else {
            "The captions are as small as they get."
        });
    }
    let dir = edit.scene.dir();
    let mut graphics = Graphics::new();
    graphics.load_project_fonts(&edit.p, dir);
    let before = drawn(&mut graphics, &edit.p);
    set(edit, "size", json!((next * 1000.0).round() / 1000.0))?;
    // Bigger letters need room, so a page shows fewer words instead of more lines.
    let chars = f32::from(edit.p.captions.max_chars) * now / next;
    set(
        edit,
        "max_chars",
        json!(chars.clamp(8.0, 60.0).round() as u16),
    )?;
    repage(&mut edit.p)?;
    if bigger {
        while drawn(&mut graphics, &edit.p) < before * 1.15 && edit.p.captions.max_chars > 8 {
            let chars = (edit.p.captions.max_chars * 4 / 5).max(8);
            set(edit, "max_chars", json!(chars))?;
            repage(&mut edit.p)?;
        }
        if drawn(&mut graphics, &edit.p) < before * 1.05 {
            edit.warnings.push(
                "The longest word already fills the width, so it holds the captions back. “Big yellow” uses narrower letters."
                    .into(),
            );
        }
    }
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
    let mut fixed = 0;
    let mut touched = Vec::new();
    let mut i = 0;
    while i < words.len() {
        let Some(n) = said_at(&words[i..], &wanted) else {
            i += 1;
            continue;
        };
        let opens = i == 0 || words[i - 1].1.text.ends_with(['.', '?', '!']);
        let new = respell(&words[i..i + n], &right, opens);
        touched.push(words[i].0);
        let added = new.len();
        words.splice(i..i + n, new);
        fixed += 1;
        i += added;
    }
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
    let whole = regex::RegexBuilder::new(&format!(r"\b{}\b", regex::escape(&wrong)))
        .case_insensitive(true)
        .build()?;
    for item in edit.p.tracks.iter().flat_map(|track| &track.items) {
        if let ItemBody::Text(text) = &item.body
            && whole.is_match(&text.text)
        {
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
    Ok((
        format!("Changed {} to {}", quote(&wrong, 30), quote(&right, 30)),
        Some(count(fixed, "place")),
    ))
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
    texts[0] = format!("{before}{}", texts[0]);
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
