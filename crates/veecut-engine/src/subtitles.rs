//! Caption pages from a subtitle file, SubRip or WebVTT. What [`captions::to_srt`] and
//! [`captions::to_vtt`] write comes back as it was, with the words somebody corrected in it.

use std::path::Path;

use anyhow::{Result, ensure};
use serde_json::json;

use crate::captions;
use crate::graphics::{CaptionPlacement, FaceFit, Graphics, Slot, safe_area};
use crate::ops::{self, Op};
use crate::project::{
    Caption, CaptionMode, CaptionStyle, Color, Item, ItemBody, Point, Project, Text, TextPreset,
    TextStyle, TrackKind, Word,
};

/// Subtitle files count in milliseconds, so a page this close to a cue is the same page.
const SAME: f64 = 0.001;
/// A line shorter than this has no time to be read. It goes with the one before.
const SHORTEST: f64 = 0.05;
/// A film of three hours has about 200 KB of subtitles.
const LARGEST: usize = 8 << 20;

/// Caption pages made from a subtitle file.
pub struct Imported {
    pub pages: Vec<Item>,
    /// Lines that start after the edit has ended. They are left out.
    pub late: usize,
}

struct Cue {
    start: f64,
    end: f64,
    words: Vec<String>,
}

/// The text of the subtitle file `path`.
pub fn open(path: &Path) -> Result<String> {
    decode(&crate::fsutil::read_up_to(path, LARGEST as u64)?)
}

/// The text of a subtitle file. Older programs write these as UTF-16 or Windows-1252.
pub fn decode(bytes: &[u8]) -> Result<String> {
    ensure!(
        bytes.len() <= LARGEST,
        "This file is too large for subtitles."
    );
    let wide = |of: fn([u8; 2]) -> u16| {
        let units = bytes[2..].as_chunks().0.iter();
        let units: Vec<_> = units.map(|unit| of(*unit)).collect();
        String::from_utf16_lossy(&units)
    };
    Ok(match bytes {
        [0xff, 0xfe, ..] => wide(u16::from_le_bytes),
        [0xfe, 0xff, ..] => wide(u16::from_be_bytes),
        _ => match std::str::from_utf8(bytes) {
            Ok(text) => text.trim_start_matches('\u{feff}').to_owned(),
            Err(_) => bytes.iter().map(|&b| windows(b)).collect(),
        },
    })
}

/// A byte of Windows-1252. Above 0x9f it is Latin-1; below, only punctuation matters here.
fn windows(byte: u8) -> char {
    match byte {
        0x85 => '…',
        0x91 => '‘',
        0x92 => '’',
        0x93 => '“',
        0x94 => '”',
        0x96 => '–',
        0x97 => '—',
        _ => byte as char,
    }
}

/// The lines of `text`, a SubRip or WebVTT file, that show while `project` plays, and how many
/// come after its end.
fn within(project: &Project, text: &str) -> Result<(Vec<Cue>, usize)> {
    let mut cues = read(text);
    ensure!(
        !cues.is_empty(),
        "There are no subtitles in this file. Choose an .srt or .vtt file."
    );
    let end = project
        .tracks
        .iter()
        .filter(|track| track.kind != TrackKind::Captions)
        .flat_map(|track| &track.items)
        .map(Item::end)
        .fold(0.0, f64::max);
    ensure!(end > 0.0, "Add a clip first, then the subtitles for it.");
    let all = cues.len();
    cues.retain(|cue| cue.start < end - SHORTEST);
    ensure!(
        !cues.is_empty(),
        "All of these subtitles are after the end of this edit."
    );
    for cue in &mut cues {
        // A caption ends in its file at most half a millisecond after the edit.
        if cue.end > end + SAME {
            cue.end = end;
        }
    }
    let late = all - cues.len();
    Ok((cues, late))
}

/// The caption pages in `text`, a SubRip or WebVTT file, for `project`. A cue at the same time as
/// a page of the project with as many words keeps the times of its words and what is marked.
pub fn import(project: &Project, text: &str) -> Result<Imported> {
    let (cues, late) = within(project, text)?;
    let current = captions::current(project);
    let mut pages: Vec<Item> = Vec::with_capacity(cues.len());
    for cue in cues {
        let same = |page: &&Item| {
            (page.start - cue.start).abs() <= SAME && (page.end() - cue.end).abs() <= SAME
        };
        let mut page = match current.iter().find(same) {
            Some(page) => page.clone(),
            None => {
                let body = ItemBody::Caption(Caption { words: Vec::new() });
                Item::new("", cue.start, cue.end - cue.start, body)
            }
        };
        if let ItemBody::Caption(caption) = &mut page.body {
            caption.words = reworded(&caption.words, cue.words, page.duration);
        }
        page.id = format!("cap-{}", pages.len() + 1);
        pages.push(page);
    }
    Ok(Imported { pages, late })
}

/// The changes that put `pages` in place of the captions of `project`, and show them.
pub fn import_ops(project: &Project, pages: Vec<Item>) -> Result<Vec<Op>> {
    let mut changes = captions::replacement_ops(project, pages)?;
    if project.captions.mode == CaptionMode::Off {
        changes.push(Op::Set {
            path: "/captions/mode".into(),
            value: serde_json::to_value(CaptionMode::default())?,
        });
    }
    Ok(changes)
}

/// The track a second language is on.
const SECOND: &str = "Second language";
/// Its size against the captions', and the smallest one a phone still shows well.
const SMALLER: f32 = 0.62;
const SMALLEST: f32 = 0.022;
/// The room between the two, as a fraction of the height. Captions move away from text that is
/// closer than about half of this.
const APART: f32 = 0.012;
/// Nothing is written below this part of the picture.
const LOWEST: f32 = 0.985;

/// The changes that show the subtitles in `text` as a smaller second line under the captions of
/// `project`, for another language, in place of such a line from before; and how many lines those
/// are. Captions near the bottom go up to make room. `dir` is the folder of the project.
pub fn second_line(project: &Project, dir: &Path, text: &str) -> Result<(Vec<Op>, usize)> {
    ensure!(
        !captions::current(project).is_empty() && project.captions.mode != CaptionMode::Off,
        "Add captions first. A second language goes under them."
    );
    let (cues, _) = within(project, text)?;
    let old = (project.tracks.iter())
        .position(|track| track.kind == TrackKind::Text && track.name == SECOND);
    let mut bare = project.clone();
    if let Some(old) = old {
        bare.tracks[old].items.clear();
    }
    let mut graphics = Graphics::new();
    graphics.load_project_fonts(project, dir);
    let (canvas, style) = (&project.canvas, &project.captions);
    let safe = safe_area(canvas);
    let size = (style.size * SMALLER).max(SMALLEST);
    // A letter is about half as wide as it is tall.
    let letter = size * canvas.height as f32 / canvas.width as f32 * 0.5;
    let room = (safe.w / letter) as usize;
    let ids = (1..).map(|n| format!("second-{n}"));
    let ids = ids.filter(|id| bare.item(id).is_none());
    let lines: Vec<(Item, f32)> = cues
        .iter()
        .zip(ids)
        .map(|(cue, id)| {
            let text = Text {
                text: wrapped(&cue.words, room),
                preset: TextPreset::Plain,
                style: TextStyle {
                    font: Some(style.font.clone()),
                    size: Some(size),
                    color: Some(Color::WHITE),
                    stroke: Some(0.12),
                    uppercase: Some(false),
                    ..TextStyle::default()
                },
                position: Some(Point::CENTER),
                ..Text::default()
            };
            let item = Item::new(id, cue.start, cue.end - cue.start, ItemBody::Text(text));
            let place = graphics.text_box(canvas, &item, (canvas.width, canvas.height));
            (item, place.map_or(0.0, |place| place.h))
        })
        .collect();
    // The captions that show together with `line`.
    let with = |line: &Item, places: &[CaptionPlacement]| -> Vec<CaptionPlacement> {
        let shown = places.iter().filter(|page| {
            page.face != FaceFit::Hidden && page.start < line.end() && page.end > line.start
        });
        shown.cloned().collect()
    };
    let edges = |shown: &[CaptionPlacement], style: &CaptionStyle| {
        let edges = shown
            .iter()
            .map(|page| (page.bounds.y, page.bounds.y + page.bounds.h));
        edges
            .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
            // Between two captions, where the captions are meant to be.
            .unwrap_or((style.position - style.size, style.position + style.size))
    };
    let mut places = graphics.caption_placements(&bare);
    // Those that a face sent elsewhere do not follow the place in the style.
    let deepest = lines.iter().filter_map(|(line, tall)| {
        let shown = with(line, &places);
        let follow = shown.is_empty() || shown.iter().any(|page| page.slot == Slot::Requested);
        follow.then(|| edges(&shown, style).1 + APART + tall)
    });
    let over = deepest.fold(0.0, f32::max) - (safe.y + safe.h);
    if over > 0.0 {
        bare.captions.position = (style.position - over).max(safe.y);
        places = graphics.caption_placements(&bare);
    }
    let at = |line: &mut Item, y: f32| {
        if let ItemBody::Text(text) = &mut line.body {
            text.position = Some(Point::new(0.5, y));
        }
    };
    let changes = |items: &[Item], position: f32| {
        let mut changes = Vec::new();
        if position != style.position {
            changes.push(Op::Set {
                path: "/captions/position".into(),
                value: json!(position),
            });
        }
        if old.is_none() {
            changes.push(Op::AddTrack {
                kind: TrackKind::Text,
                name: Some(SECOND.into()),
            });
        }
        changes.push(Op::Set {
            path: format!("/tracks/{}/items", old.unwrap_or(project.tracks.len())),
            value: json!(items),
        });
        changes
    };
    let mut items = Vec::with_capacity(lines.len());
    let mut squeezed = Vec::new();
    for (index, (mut line, tall)) in lines.into_iter().enumerate() {
        let (top, bottom) = edges(&with(&line, &places), &bare.captions);
        let below = bottom + APART + tall / 2.0;
        let lowest = LOWEST - tall / 2.0;
        if below > lowest {
            squeezed.push((index, top - APART - tall / 2.0, lowest - tall / 2.0));
        }
        at(&mut line, below.min(lowest));
        items.push(line);
    }
    // Captions at the very bottom make room for a line under them, unless a face is in the way.
    if !squeezed.is_empty() {
        let mut full = project.clone();
        ops::apply_all(&mut full, &changes(&items, bare.captions.position))?;
        let made = graphics.caption_placements(&full);
        for (index, above, top) in squeezed {
            let line = &mut items[index];
            let shown = with(line, &made);
            let room = shown.len() == with(line, &places).len()
                && edges(&shown, &bare.captions).1 <= top + 0.001;
            if !room {
                at(line, above);
            }
        }
    }
    Ok((changes(&items, bare.captions.position), items.len()))
}

/// The words in lines of at most `room` letters. A star would colour what is between two of them.
fn wrapped(words: &[String], room: usize) -> String {
    let mut out = String::new();
    let mut line = 0;
    for word in words {
        let word = word.replace('*', "");
        let letters = word.chars().count();
        if line > 0 && line + 1 + letters > room {
            out.push('\n');
            line = 0;
        } else if line > 0 {
            out.push(' ');
            line += 1;
        }
        out.push_str(&word);
        line += letters;
    }
    out
}

/// `texts` in place of the words of a caption `length` seconds long. As many as before keep the
/// times of those, and what is marked.
pub(crate) fn reworded(words: &[Word], texts: Vec<String>, length: f64) -> Vec<Word> {
    if words.len() != texts.len() {
        return spread(texts, length);
    }
    let both = words.iter().zip(texts);
    both.map(|(word, text)| Word {
        text,
        ..word.clone()
    })
    .collect()
}

/// Shares `length` seconds between words by how long each takes to say.
fn spread(words: Vec<String>, length: f64) -> Vec<Word> {
    let weigh = |word: &String| word.chars().count() as f64 + 2.0;
    let each = length / words.iter().map(weigh).sum::<f64>();
    let mut at = 0.0;
    words
        .into_iter()
        .map(|text| {
            let start = at;
            at += weigh(&text) * each;
            Word {
                text,
                start,
                end: at.min(length),
                emphasis: false,
            }
        })
        .collect()
}

/// The cues in order of time, none on top of another.
fn read(text: &str) -> Vec<Cue> {
    let web = text.trim_start().starts_with("WEBVTT");
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = text.lines().collect();
    let mut found: Vec<Cue> = Vec::new();
    let mut at = 0;
    while let Some(line) = lines.get(at) {
        at += 1;
        let Some((start, end)) = times(line) else {
            continue;
        };
        let mut said = String::new();
        while let Some(line) = lines.get(at).filter(|line| !line.trim().is_empty()) {
            // Some files leave out the empty line. The next cue begins with its number, or at once.
            let numbered = line.trim().bytes().all(|b| b.is_ascii_digit())
                && lines.get(at + 1).is_some_and(|next| times(next).is_some());
            if numbered || times(line).is_some() {
                break;
            }
            said.push_str(line);
            said.push(' ');
            at += 1;
        }
        let words: Vec<_> = plain(&said, web)
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        if end > start && !words.is_empty() {
            found.push(Cue { start, end, words });
        }
    }
    found.sort_by(|a, b| a.start.total_cmp(&b.start));
    let mut cues: Vec<Cue> = Vec::with_capacity(found.len());
    for cue in found {
        match cues.last_mut() {
            // Two people at once, or one line in two styles.
            Some(last) if cue.start - last.start < SHORTEST => {
                last.end = last.end.max(cue.end);
                last.words.extend(cue.words);
            }
            Some(last) => {
                last.end = last.end.min(cue.start);
                cues.push(cue);
            }
            None => cues.push(cue),
        }
    }
    cues
}

/// The start and end in a line like `00:01:02,500 --> 00:01:04,000`.
fn times(line: &str) -> Option<(f64, f64)> {
    let (start, rest) = line.split_once("-->")?;
    Some((
        seconds(start.trim())?,
        seconds(rest.split_whitespace().next()?)?,
    ))
}

/// `01:02:03,456`, `02:03.456` or `3.4`, in seconds.
fn seconds(stamp: &str) -> Option<f64> {
    let stamp = stamp.replace(',', ".");
    let mut total = 0.0;
    let mut parts = 0;
    for part in stamp.split(':') {
        if !part.starts_with(|c: char| c.is_ascii_digit()) {
            return None;
        }
        total = total * 60.0 + part.parse::<f64>().ok()?;
        parts += 1;
    }
    (parts <= 3 && total.is_finite()).then_some(total)
}

/// The words without the markup of either format: `<i>`, `<v Ana>`, `<00:01.200>`, `{\an8}`.
fn plain(said: &str, web: bool) -> String {
    let mut out = String::with_capacity(said.len());
    let mut rest = said;
    while let Some(from) = rest.find(['<', '{']) {
        out.push_str(&rest[..from]);
        let tail = &rest[from..];
        let (close, next) = if tail.starts_with('<') {
            ('>', 1)
        } else {
            ('}', 1)
        };
        let inside = tail[next..].trim_start_matches('/');
        let markup = match close {
            '>' => inside.starts_with(|c: char| c.is_ascii_alphanumeric()),
            _ => inside.starts_with('\\'),
        };
        match tail.find(close).filter(|_| markup) {
            Some(to) => rest = &tail[to + 1..],
            None => {
                out.push_str(&tail[..next]);
                rest = &tail[next..];
            }
        }
    }
    out.push_str(rest);
    if web {
        for (code, sign) in [
            ("&lt;", "<"),
            ("&gt;", ">"),
            ("&nbsp;", " "),
            ("&lrm;", ""),
            ("&rlm;", ""),
            ("&amp;", "&"),
        ] {
            out = out.replace(code, sign);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{Asset, AssetKind, AssetRole, Canvas, Clip, FaceSample, VideoKind};

    /// Ten seconds of a clip, with two pages whose words have times of their own.
    fn captioned() -> Project {
        let mut p = Project::new("t", VideoKind::TalkingHeadShort, Canvas::vertical());
        p.assets.push(Asset {
            id: "a".into(),
            path: "a.mp4".into(),
            kind: AssetKind::Video,
            role: AssetRole::Source,
            duration: 10.0,
            width: 1080,
            height: 1920,
            fps: 30.0,
            has_audio: true,
        });
        let clip = ItemBody::Clip(Clip::new("a", 0.0));
        p.tracks[0].items.push(Item::new("clip-1", 0.0, 10.0, clip));
        let words = |all: &[(&str, f64, f64)]| {
            let word = |&(text, start, end): &(&str, f64, f64)| Word {
                text: text.into(),
                start,
                end,
                emphasis: text == "R&D",
            };
            ItemBody::Caption(Caption {
                words: all.iter().map(word).collect(),
            })
        };
        let pages = vec![
            Item::new(
                "cap-1",
                0.123_456,
                1.2,
                words(&[("Kumusta", 0.0, 0.7), ("po", 0.71, 0.9)]),
            ),
            Item::new(
                "cap-2",
                2.0,
                1.5,
                words(&[("ang", 0.1, 0.3), ("R&D", 0.3, 0.9), ("<3", 1.0, 1.4)]),
            ),
        ];
        let changes = captions::replacement_ops(&p, pages).unwrap();
        ops::apply_all(&mut p, &changes).unwrap();
        p
    }

    fn texts(pages: &[Item]) -> Vec<String> {
        let text = |page: &Item| match &page.body {
            ItemBody::Caption(c) => {
                let words: Vec<_> = c.words.iter().map(|w| w.text.as_str()).collect();
                words.join(" ")
            }
            _ => unreachable!(),
        };
        pages.iter().map(text).collect()
    }

    #[test]
    fn what_is_saved_comes_back_the_same_and_keeps_a_correction() {
        let project = captioned();
        for file in [captions::to_srt(&project), captions::to_vtt(&project)] {
            let back = import(&project, &file).unwrap();
            assert_eq!(back.pages, captions::current(&project));
            assert_eq!(back.late, 0);
            // A word corrected in the file keeps its place in the sound, and what is marked.
            let fixed = import(&project, &file.replace("ang", "mga")).unwrap();
            assert_eq!(texts(&fixed.pages)[1], "mga R&D <3");
            let ItemBody::Caption(page) = &fixed.pages[1].body else {
                unreachable!()
            };
            assert_eq!((page.words[0].start, page.words[0].end), (0.1, 0.3));
            assert!(page.words[1].emphasis);
        }
        // In a project without captions the same lines arrive at the same times.
        let mut bare = project.clone();
        for track in &mut bare.tracks {
            if track.kind == TrackKind::Captions {
                track.items.clear();
            }
        }
        bare.captions.mode = CaptionMode::Off;
        let srt = captions::to_srt(&project);
        let pages = import(&bare, &srt).unwrap().pages;
        let changes = import_ops(&bare, pages).unwrap();
        ops::apply_all(&mut bare, &changes).unwrap();
        bare.validate().unwrap();
        assert_eq!(captions::to_srt(&bare), srt);
        assert_ne!(bare.captions.mode, CaptionMode::Off);
    }

    #[test]
    fn a_second_language_goes_under_the_captions() {
        let mut project = captioned();
        let dir = Path::new(".");
        let english = "00:00.123 --> 00:01.323\nHello *you* and everybody who is watching this from home\n\n00:02.000 --> 00:03.500\nR&D";
        let words = captions::to_srt(&project);
        for times in 1..=2 {
            let (changes, count) = second_line(&project, dir, english).unwrap();
            assert_eq!(count, 2);
            ops::apply_all(&mut project, &changes).unwrap();
            project.validate().unwrap();
            // Done again, it takes the place of the line from before.
            let named = |track: &&crate::project::Track| track.name == SECOND;
            assert_eq!(project.tracks.iter().filter(named).count(), 1, "{times}");
        }
        assert_eq!(captions::to_srt(&project), words);
        let mut graphics = Graphics::new();
        let pages = graphics.caption_placements(&project);
        let safe = safe_area(&project.canvas);
        let track = project.tracks.iter().find(|track| track.name == SECOND);
        for (item, page) in track.unwrap().items.iter().zip(&pages) {
            let size = (project.canvas.width, project.canvas.height);
            let place = graphics.text_box(&project.canvas, item, size).unwrap();
            let under = place.y - (page.bounds.y + page.bounds.h);
            assert!((0.006..0.03).contains(&under), "{under}");
            assert!(place.y + place.h <= safe.y + safe.h + 0.001, "{place:?}");
            assert!(place.x > 0.02 && place.x + place.w < 0.98, "{place:?}");
        }
        let mut bare = project.clone();
        bare.captions.mode = CaptionMode::Off;
        assert!(second_line(&bare, dir, english).is_err());
    }

    #[test]
    fn captions_under_a_large_face_make_room_for_a_second_language() {
        let mut project = captioned();
        project.canvas = Canvas::landscape();
        (project.assets[0].width, project.assets[0].height) = (1920, 1080);
        project.captions.position = 0.25;
        // From the forehead to the chin, nearly as tall as the picture.
        let (x, y, w, h) = (0.35, 0.05, 0.3, 0.75);
        let sample = |half| FaceSample {
            t: f64::from(half) / 2.0,
            x,
            y,
            w,
            h,
        };
        project
            .faces
            .insert("a".into(), (0..20).map(sample).collect());
        let mut graphics = Graphics::new();
        let before = graphics.caption_placements(&project);
        assert!(
            before.iter().all(|page| page.slot == Slot::Lower),
            "{before:?}"
        );
        let english = "00:00.123 --> 00:01.323\nHello everybody\n\n00:02.000 --> 00:03.500\nR&D";
        let (changes, _) = second_line(&project, Path::new("."), english).unwrap();
        ops::apply_all(&mut project, &changes).unwrap();
        assert_eq!(
            project.captions.position, 0.25,
            "a face decides, not the style"
        );
        let pages = graphics.caption_placements(&project);
        let track = project.tracks.iter().find(|track| track.name == SECOND);
        for (item, page) in track.unwrap().items.iter().zip(&pages) {
            let size = (project.canvas.width, project.canvas.height);
            let line = graphics.text_box(&project.canvas, item, size).unwrap();
            assert_ne!(page.face, FaceFit::Hidden);
            assert!(
                page.bounds.y + page.bounds.h <= line.y + 0.001,
                "{page:?} {line:?}"
            );
            assert!(line.y > y + h && line.y + line.h < 0.99, "{line:?}");
        }
    }

    #[test]
    fn files_of_other_programs_are_read() {
        let project = captioned();
        let of = |text: &str| texts(&import(&project, text).unwrap().pages);
        // Windows line ends, a byte order mark, markup, a line without an empty one after it.
        let srt = "\u{feff}1\r\n00:00:00,000 --> 00:00:01,000\r\n<i>Hello</i>\r\n<font color=\"#fff\">there</font>\r\n2\r\n00:00:01,000 --> 00:00:02,000 X1:10\r\n{\\an8}I <3 you\r\n\r\n3\r\n00:00:20,000 --> 00:00:21,000\r\nToo late\r\n";
        assert_eq!(of(srt), ["Hello there", "I <3 you"]);
        assert_eq!(import(&project, srt).unwrap().late, 1);
        // Notes, styles, a name for each cue, a speaker, word times and settings.
        let vtt = "WEBVTT - made by hand\n\nSTYLE\n::cue { color: red }\n\nNOTE from Ana\n\nintro\n00:01.000 --> 00:02.500 align:start position:10%\n<v Ana>Tara <00:01.500><c>na</c> &amp; sama\n\n1:00:00.000 --> 1:00:01.000\nlate";
        assert_eq!(of(vtt), ["Tara na & sama"]);
        // Lines on top of each other never share the picture.
        let pages = import(
            &project,
            "1\n00:00:01,000 --> 00:00:04,000\none\n\n2\n00:00:03,000 --> 00:00:05,000\ntwo\n\n3\n00:00:03,000 --> 00:00:05,000\nthree\n",
        )
        .unwrap()
        .pages;
        assert_eq!(texts(&pages), ["one", "two three"]);
        assert_eq!((pages[0].end(), pages[1].start), (3.0, 3.0));
        // The last line stops with the edit.
        let long = import(&project, "00:09.000 --> 00:15.000\nend").unwrap();
        assert_eq!(long.pages[0].end(), 10.0);
        for nothing in ["", "Hello", "1\n00:00:01,000 --> 00:00:02,000\n\n"] {
            assert!(import(&project, nothing).is_err());
        }
        assert!(import(&project, "00:20.000 --> 00:21.000\nlate").is_err());
    }

    #[test]
    fn old_encodings_keep_their_letters() {
        let line = "Niño’s";
        let utf16: Vec<u8> = [0xff, 0xfe]
            .into_iter()
            .chain(line.encode_utf16().flat_map(u16::to_le_bytes))
            .collect();
        for bytes in [line.as_bytes(), &utf16, b"Ni\xf1o\x92s"] {
            assert_eq!(decode(bytes).unwrap(), line);
        }
        assert!(decode(&vec![b'a'; LARGEST + 1]).is_err());
    }
}
