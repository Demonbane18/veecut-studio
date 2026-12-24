//! What an edit did, in a few plain words: "14 pauses cut, 21 seconds shorter". It is read from the
//! project before and after, never from what an agent says it did.
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

use veecut_engine::{captions, project::*, recipes};

use crate::{
    landing::{Diff, Moments},
    timeline::strip_emphasis,
};

/// Differences below this many seconds are rounding.
const SAME: f64 = 0.05;

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Changes {
    /// What a viewer notices first comes first. Each can follow a comma.
    pub lines: Vec<String>,
    /// Where to look, in the edit as it is now.
    pub times: Vec<f64>,
}

impl Changes {
    /// The first few as one sentence, without its full stop. Empty when nothing changed.
    pub fn sentence(lines: &[String]) -> String {
        const MOST: usize = 3;
        let mut words = lines[..lines.len().min(MOST)].join(", ");
        if lines.len() > MOST {
            words.push_str(&format!(" and {} more", lines.len() - MOST));
        }
        let mut letters = words.chars();
        match letters.next() {
            // A file keeps its name as it is.
            Some(first) if !words.split(' ').next().is_some_and(|w| w.contains('.')) => {
                first.to_uppercase().chain(letters).collect()
            }
            _ => words,
        }
    }
}

/// A word someone says in the edit, and when.
struct Said {
    start: f64,
    end: f64,
    text: String,
}

/// What `before` says, from the saved words of its recordings or else its captions.
fn said(dir: &Path, before: &Project) -> Vec<Said> {
    let heard = recipes::heard(dir, before).unwrap_or_default();
    let pages = captions::build_all(before, &heard);
    let pages = if pages.is_empty() {
        captions::current(before)
    } else {
        &pages
    };
    let words = |page: &Item| match &page.body {
        ItemBody::Caption(caption) => caption
            .words
            .iter()
            .map(|word| Said {
                start: page.start + word.start,
                end: page.start + word.end,
                text: strip_emphasis(word.text.trim()),
            })
            .collect(),
        _ => Vec::new(),
    };
    pages.iter().flat_map(words).collect()
}

/// What turned `before` into `after`. `dir` is the project's folder, where the words are that tell
/// a pause from a sentence.
pub(crate) fn between(before: &Project, after: &Project, dir: &Path) -> Changes {
    let diff = Diff::new(before, after, 0.0, |item| (item.start, item.duration));
    let old: HashMap<&str, (&Track, &Item)> = items(before).collect();
    let new: HashSet<&str> = items(after).map(|(id, _)| id).collect();
    let mut lines = Vec::new();
    let mut times: Vec<f64> = Vec::new();

    let (gaps, closed) = gaps(before, after, &diff);
    if !gaps.is_empty() {
        lines.extend(cut_lines(&gaps, &said(dir, before)));
        times.extend(closed);
    }
    let longer = length(after) - length(before);
    if longer.abs() >= SAME {
        let word = if longer < 0.0 { "shorter" } else { "longer" };
        lines.push(format!("{} {word}", seconds(longer.abs())));
    }

    let mut seen: Vec<f64> = Vec::new();
    caption_lines(before, after, &old, &mut lines, &mut seen);
    let mut news = News::default();
    for track in &after.tracks {
        for item in &track.items {
            if !diff.changed.contains(&item.id) || track.kind == TrackKind::Captions {
                continue;
            }
            let was = old.get(item.id.as_str()).map(|(_, was)| *was);
            if was.is_some() && reshaped(before, after) {
                continue;
            }
            if news.note(after, track, item, was) {
                seen.push(item.start);
            }
        }
    }
    for track in &before.tracks {
        for item in &track.items {
            let cut = |gap: &(f64, f64)| gap.0 - SAME <= item.start && item.end() <= gap.1 + SAME;
            let main = matches!(track.kind, TrackKind::Main | TrackKind::Captions);
            if !main && !new.contains(item.id.as_str()) && !gaps.iter().any(cut) {
                let name = thing(before, track, item);
                news.gone.push((name, title(before, item)));
            }
        }
    }
    news.lines(&mut lines);
    whole_lines(before, after, &mut lines);
    if times.is_empty() {
        times = seen;
    }
    times.sort_by(f64::total_cmp);
    times.dedup_by(|next, at| *next - *at < 0.5);
    let marked = |p: &Project| p.markers.iter().filter(|m| m.done).count();
    if lines.is_empty() {
        if before.name != after.name {
            lines.push(format!("renamed to “{}”", after.name));
        } else if marked(after) != marked(before) {
            lines.push("notes ticked".into());
        } else if (Project {
            markers: before.markers.clone(),
            ..after.clone()
        }) != *before
        {
            lines.push("small changes".into());
        }
    }
    Changes { lines, times }
}

/// One place two edits differ, by its time in the first one.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Stop {
    pub at: f64,
    /// "1 pause cut, 1.2 seconds"
    pub what: String,
}

/// Two edits side by side, on the footage of the first.
pub(crate) struct Side {
    pub stops: Vec<Stop>,
    /// The stretches of the first edit that are not in the second.
    pub gone: Vec<(f64, f64)>,
    /// From the first to the second, and the other way.
    pub there: Moments,
    pub back: Moments,
}

/// Every difference on its own, soonest first, to step through.
pub(crate) fn side_by_side(before: &Project, after: &Project, dir: &Path) -> Side {
    let place = |item: &Item| (item.start, item.duration);
    let diff = Diff::new(before, after, 0.0, place);
    let back = diff.moments.back();
    let (gone, _) = gaps(before, after, &diff);
    let said = if gone.is_empty() {
        Vec::new()
    } else {
        said(dir, before)
    };
    let cuts = gone.iter().map(|gap| Stop {
        // Inside it, so that the first picture shows what went.
        at: (gap.0 + gap.1) / 2.0,
        what: format!(
            "{}, {}",
            cut_lines(&[*gap], &said).join(", "),
            seconds(gap.1 - gap.0)
        ),
    });
    let mut stops: Vec<Stop> = cuts.collect();
    let old: HashMap<&str, (&Track, &Item)> = items(before).collect();
    let mut all = News::default();
    for (id, (track, item)) in items(after) {
        if !diff.changed.contains(id) || track.kind == TrackKind::Captions {
            continue;
        }
        let mut news = News::default();
        let was = old.get(id).map(|(_, was)| *was);
        if was.is_some() && reshaped(before, after) {
            continue;
        }
        if !all.note(after, track, item, was) {
            continue;
        }
        news.note(after, track, item, was);
        let mut lines = Vec::new();
        news.lines(&mut lines);
        // A little into it: what comes in slowly is not there yet at its start.
        let shown = item.start + (item.duration / 2.0).min(0.7);
        stops.push(Stop {
            at: back.follow(shown),
            what: lines.join(", "),
        });
    }
    let (mut lines, mut seen) = (Vec::new(), Vec::new());
    caption_lines(before, after, &old, &mut lines, &mut seen);
    if let Some(line) = lines.first() {
        // One look at the captions stands for all of them.
        let first = seen.first().copied();
        let page = captions::current(after).first().map(|page| page.start);
        stops.push(Stop {
            at: back.follow(first.or(page).unwrap_or(0.0) + 0.3),
            what: line.clone(),
        });
    }
    stops.sort_by(|a, b| a.at.total_cmp(&b.at));
    Side {
        stops,
        gone,
        there: diff.moments,
        back,
    }
}

fn items(project: &Project) -> impl Iterator<Item = (&str, (&Track, &Item))> {
    let tracks = project.tracks.iter();
    tracks.flat_map(|track| track.items.iter().map(move |i| (i.id.as_str(), (track, i))))
}

fn reshaped(before: &Project, after: &Project) -> bool {
    before.canvas.aspect_name() != after.canvas.aspect_name()
}

/// How long the picture lasts; music may run past it.
fn length(project: &Project) -> f64 {
    let picture = project.main().items.last().map_or(0.0, Item::end);
    if picture > 0.0 {
        picture
    } else {
        project.duration()
    }
}

/// A cut of some frames beside longer ones is trimming that nobody asks about.
const TRIM: f64 = 0.15;

/// The stretches of the old edit that were taken out of the main track, and where the new one
/// closed each of them.
fn gaps(before: &Project, after: &Project, diff: &Diff) -> (Vec<(f64, f64)>, Vec<f64>) {
    let end = |p: &Project| p.main().items.last().map_or(0.0, Item::end);
    let long = diff.seams.iter().any(|seam| seam.removed >= TRIM);
    let seams = diff.seams.iter().filter(|s| !long || s.removed >= TRIM);
    seams
        .map(|seam| {
            let to = if seam.at >= end(after) - 1e-6 {
                end(before)
            } else {
                last_before(&diff.moments, seam.at, end(before))
            };
            ((to - seam.removed, to), seam.at)
        })
        .unzip()
}

/// The last moment of the old edit that is at `at` in the new one: where the footage goes on after
/// a cut there.
fn last_before(moments: &Moments, at: f64, end: f64) -> f64 {
    let (mut low, mut high) = (0.0, end);
    for _ in 0..40 {
        let middle = (low + high) / 2.0;
        if moments.follow(middle) <= at + 1e-9 {
            low = middle;
        } else {
            high = middle;
        }
    }
    low
}

fn cut_lines(gaps: &[(f64, f64)], said: &[Said]) -> Vec<String> {
    let mut pauses = 0;
    let mut parts: Vec<String> = Vec::new();
    for &(from, to) in gaps {
        // A word counts where more than half of it went.
        let words: Vec<&str> = said
            .iter()
            .filter(|w| (w.start + w.end) / 2.0 > from && (w.start + w.end) / 2.0 < to)
            .map(|w| w.text.as_str())
            .collect();
        if words.is_empty() && !said.is_empty() {
            pauses += 1;
        } else {
            parts.push(words.join(" "));
        }
    }
    let mut lines = Vec::new();
    if pauses > 0 {
        lines.push(format!("{} cut", count(pauses, "pause")));
    }
    match parts.as_slice() {
        [] => {}
        [one] if !one.is_empty() => lines.push(format!("{} cut", quote(one))),
        several => lines.push(format!("{} cut", count(several.len(), "part"))),
    }
    lines
}

fn caption_lines(
    before: &Project,
    after: &Project,
    old: &HashMap<&str, (&Track, &Item)>,
    lines: &mut Vec<String>,
    seen: &mut Vec<f64>,
) {
    let shown =
        |p: &Project| p.captions.mode != CaptionMode::Off && !captions::current(p).is_empty();
    match (shown(before), shown(after)) {
        (false, true) => {
            lines.push("captions added".into());
            seen.extend(captions::current(after).first().map(|page| page.start));
            return;
        }
        (true, false) => {
            lines.push("captions removed".into());
            return;
        }
        (false, false) => return,
        (true, true) => {}
    }
    let (a, b) = (&before.captions, &after.captions);
    // In another shape they are laid out again; that is not what was asked for.
    if a != b && !reshaped(before, after) {
        let mut how = Vec::new();
        if a.size != b.size {
            how.push(if b.size > a.size { "bigger" } else { "smaller" });
        }
        if a.position != b.position {
            let up = b.position < a.position;
            how.push(if up { "moved up" } else { "moved down" });
        } else if a.fixed != b.fixed {
            how.push("moved");
        }
        let same = CaptionStyle {
            size: a.size,
            position: a.position,
            fixed: a.fixed,
            max_words: a.max_words,
            max_chars: a.max_chars,
            ..b.clone()
        };
        if same != *a {
            how.push("in another style");
        }
        if how.is_empty() {
            let more = (b.max_words, b.max_chars) > (a.max_words, a.max_chars);
            how.push(if more {
                "with longer lines"
            } else {
                "with shorter lines"
            });
        }
        lines.push(format!("captions {}", how.join(" and ")));
    }
    let words = |item: &Item| match &item.body {
        ItemBody::Caption(page) => page.words.iter().map(|w| w.text.clone()).collect(),
        _ => Vec::new(),
    };
    let reworded: Vec<f64> = captions::current(after)
        .iter()
        .filter(|page| {
            let was = old.get(page.id.as_str());
            was.is_some_and(|(_, was)| words(was) != words(page) && was.duration == page.duration)
        })
        .map(|page| page.start)
        .collect();
    if !reworded.is_empty() {
        lines.push(format!("{} corrected", count(reworded.len(), "caption")));
        seen.extend(reworded);
    }
}

/// What is new, changed or gone besides cuts and captions, by what a person calls it.
#[derive(Default)]
struct News {
    /// (what it is, its own words or name)
    came: Vec<(&'static str, String)>,
    other: Vec<(&'static str, String)>,
    gone: Vec<(&'static str, String)>,
    /// What happened to clips, once for each.
    done: Vec<&'static str>,
}

impl News {
    /// False for a song that goes on: played again until the video ends, it is still one.
    fn note(&mut self, project: &Project, track: &Track, item: &Item, was: Option<&Item>) -> bool {
        let name = thing(project, track, item);
        let Some(was) = was else {
            let new = (name, title(project, item));
            if name == "music" && self.came.contains(&new) {
                return false;
            }
            self.came.push(new);
            return true;
        };
        let (Some(old), Some(new)) = (was.clip(), item.clip()) else {
            self.other.push((name, title(project, item)));
            return true;
        };
        let before = self.done.len();
        if new.speed != old.speed {
            let slower = new.speed < old.speed;
            self.done
                .push(if slower { "slowed down" } else { "sped up" });
        }
        if new.zooms.len() > old.zooms.len() || new.ken_burns.is_some() && old.ken_burns.is_none() {
            self.done.push("zoomed");
        }
        if (new.volume, new.muted) != (old.volume, old.muted) {
            let quieter = new.muted || !old.muted && new.volume < old.volume;
            self.done.push(if quieter { "quieter" } else { "louder" });
        }
        if new.transition != old.transition {
            self.done.push("with a transition");
        }
        if (&new.grade, &new.tune, &new.filter) != (&old.grade, &old.tune, &old.filter) {
            self.done.push("recolored");
        }
        if self.done.len() == before {
            self.other.push((name, title(project, item)));
        }
        true
    }

    fn lines(self, lines: &mut Vec<String>) {
        for (list, verb) in [
            (self.came, "added"),
            (self.other, "changed"),
            (self.gone, "removed"),
        ] {
            let mut left = list;
            while let Some((name, title)) = left.first().cloned() {
                let before = left.len();
                left.retain(|(other, _)| *other != name);
                lines.push(match before - left.len() {
                    1 if matches!(name, "text" | "picture") && !title.is_empty() => {
                        format!("{title} {verb}")
                    }
                    1 => format!("{name} {verb}"),
                    n => format!("{} {verb}", count(n, name)),
                });
            }
        }
        let mut done = self.done;
        while let Some(what) = done.first().copied() {
            let before = done.len();
            done.retain(|other| *other != what);
            lines.push(format!("{} {what}", count(before - done.len(), "clip")));
        }
    }
}

/// What a person calls an item.
fn thing(project: &Project, track: &Track, item: &Item) -> &'static str {
    match &item.body {
        ItemBody::Text(_) => "text",
        ItemBody::Caption(_) => "caption",
        ItemBody::Shape(_) => "shape",
        ItemBody::Adjust(_) => "effect",
        ItemBody::Clip(clip) => {
            let role = project.asset(&clip.asset).map(|asset| asset.role);
            match (track.kind, role) {
                (TrackKind::Audio, Some(AssetRole::Music)) => "music",
                (TrackKind::Audio, Some(AssetRole::Voice)) => "voice-over",
                (TrackKind::Audio, _) => "sound",
                (TrackKind::Main, _) => "clip",
                _ => "picture",
            }
        }
    }
}

/// Its own words in quotes, or the name of its file.
fn title(project: &Project, item: &Item) -> String {
    match &item.body {
        ItemBody::Text(text) => quote(&strip_emphasis(&text.text)),
        ItemBody::Clip(clip) => project
            .asset(&clip.asset)
            .map_or_else(String::new, crate::app::asset_name),
        _ => String::new(),
    }
}

/// What concerns the whole video: its shape, colors and sound.
fn whole_lines(before: &Project, after: &Project, lines: &mut Vec<String>) {
    if reshaped(before, after) {
        lines.push(match after.canvas.aspect_name().as_str() {
            "9:16" => "now vertical".into(),
            "16:9" => "now wide".into(),
            "1:1" => "now square".into(),
            other => format!("now {other}"),
        });
    }
    if before.canvas.background != after.canvas.background {
        lines.push("another background".into());
    }
    if before.style != after.style || before.style_parts != after.style_parts {
        lines.push("another style".into());
    } else if before.look != after.look {
        lines.push("other colors".into());
    }
    let (a, b) = (&before.audio, &after.audio);
    if a.duck_db != b.duck_db {
        let quieter = b.duck_db > a.duck_db;
        let how = if quieter { "quieter" } else { "louder" };
        lines.push(format!("music {how} under the voice"));
    }
    if a.voice_cleanup != b.voice_cleanup {
        let how = if b.voice_cleanup {
            "cleaned up"
        } else {
            "as recorded"
        };
        lines.push(format!("voice {how}"));
    }
    if a.target_lufs != b.target_lufs {
        let louder = b.target_lufs > a.target_lufs;
        lines.push(if louder { "louder" } else { "quieter" }.into());
    }
    for track in &after.tracks {
        let Some(old) = before.tracks.iter().find(|old| old.id == track.id) else {
            continue;
        };
        for (was, is, yes, no) in [
            (old.hidden, track.hidden, "hidden", "shown"),
            (old.muted, track.muted, "muted", "with sound"),
        ] {
            if was != is {
                lines.push(format!("{} {}", track.name, if is { yes } else { no }));
            }
        }
    }
}

/// "1 pause", "6 pauses"
pub(crate) fn count(n: usize, what: &str) -> String {
    match (n, what) {
        (1, _) => format!("1 {what}"),
        (_, "music") => format!("{n} songs"),
        _ => format!("{n} {what}s"),
    }
}

fn seconds(time: f64) -> String {
    if time >= 60.0 {
        return crate::timeline::format_clock(time);
    }
    let whole = time.round();
    if whole == 1.0 && (time - whole).abs() < 0.05 {
        "1 second".into()
    } else if time < 3.0 && (time - whole).abs() >= 0.05 {
        format!("{time:.1} seconds")
    } else {
        format!("{whole:.0} seconds")
    }
}

/// The first words, in quotes.
pub(crate) fn quote(words: &str) -> String {
    const LONGEST: usize = 28;
    let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
    if words.chars().count() <= LONGEST {
        return format!("“{words}”");
    }
    let mut short = String::new();
    for word in words.split(' ') {
        if !short.is_empty() && short.chars().count() + word.chars().count() >= LONGEST {
            break;
        }
        if !short.is_empty() {
            short.push(' ');
        }
        short.extend(word.chars().take(LONGEST));
    }
    format!("“{short}…”")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use veecut_engine::ops::{self, Op};

    /// Three clips of one recording with a word every second, a pause from 4 to 6, a song and a
    /// title.
    fn edit() -> Project {
        let mut project = Project::new("Edit", VideoKind::default(), Canvas::vertical());
        for (id, role) in [("talk", AssetRole::Source), ("song", AssetRole::Music)] {
            project.assets.push(Asset {
                id: id.into(),
                path: format!("{id}.mp4").into(),
                kind: AssetKind::Video,
                role,
                duration: 30.0,
                width: 1080,
                height: 1920,
                fps: 30.0,
                has_audio: true,
            });
        }
        for n in 0..3 {
            let start = f64::from(n) * 4.0;
            let clip = ItemBody::Clip(Clip::new("talk", start));
            let item = Item::new(format!("clip-{n}"), start, 4.0, clip);
            project.main_mut().items.push(item);
        }
        let captions = project.track_of_kind(TrackKind::Captions).unwrap();
        for n in (0..12).filter(|n| !(4..6).contains(n)) {
            let word = Word {
                text: format!("word{n}"),
                start: 0.1,
                end: 0.6,
                emphasis: false,
            };
            let page = ItemBody::Caption(Caption { words: vec![word] });
            let item = Item::new(format!("cap-{n}"), f64::from(n), 0.9, page);
            project.tracks[captions].items.push(item);
        }
        project
    }

    fn line(before: &Project, ops: &[Op]) -> (String, Vec<f64>) {
        let mut after = before.clone();
        ops::apply_all(&mut after, ops).unwrap();
        let changes = between(before, &after, Path::new("/nowhere"));
        (Changes::sentence(&changes.lines), changes.times)
    }

    fn set(path: &str, value: serde_json::Value) -> Op {
        Op::Set {
            path: path.into(),
            value,
        }
    }

    #[test]
    fn a_cut_says_whether_silence_or_words_went() {
        let edit = edit();
        let cut = |from, to| Op::CutRange { from, to };
        assert_eq!(
            line(&edit, &[cut(4.2, 5.8)]),
            ("1 pause cut, 1.6 seconds shorter".into(), vec![4.2])
        );
        let (words, times) = line(&edit, &[cut(8.0, 10.0), cut(4.2, 5.7)]);
        assert_eq!(words, "1 pause cut, “word8 word9” cut, 4 seconds shorter");
        assert_eq!(times.len(), 2);
        // The end of the video, where nothing follows the cut.
        assert_eq!(
            line(&edit, &[cut(11.0, 12.0)]).0,
            "“word11” cut, 1 second shorter"
        );
    }

    #[test]
    fn everyday_changes_read_the_way_a_person_would_say_them() {
        let edit = edit();
        let says = |ops: &[Op]| line(&edit, ops).0;
        assert_eq!(
            says(&[set("/captions/size", json!(0.06))]),
            "Captions bigger"
        );
        assert_eq!(
            says(&[
                set("/captions/position", json!(0.5)),
                set("/captions/color", json!("#FFE100"))
            ]),
            "Captions moved up and in another style"
        );
        assert_eq!(
            says(&[set("/captions/mode", json!("off"))]),
            "Captions removed"
        );
        assert_eq!(
            says(&[crate::timeline::preset_text(TextPreset::Hook, 1.0)]),
            "“Your hook goes here” added".replace("Your hook goes here", &hook(&edit))
        );
        let canvas = json!(Canvas::square());
        assert_eq!(says(&[set("/canvas", canvas)]), "Now square");
        assert_eq!(says(&[]), "");
        // A song that is played again until the video ends.
        let track = edit.track_of_kind(TrackKind::Audio).unwrap();
        let play = |n: u32| Op::AddItem {
            track: edit.tracks[track].id.clone(),
            item: Item::new(
                format!("song-{n}"),
                f64::from(n) * 6.0,
                6.0,
                ItemBody::Clip(Clip::new("song", 0.0)),
            ),
        };
        let song = line(&edit, &[play(0), play(1)]);
        assert_eq!(song, ("Music added".into(), vec![0.0]));
        let marker = Op::AddMarker {
            at: 1.0,
            note: "look".into(),
        };
        assert_eq!(says(&[marker]), "", "a note is no change to the video");
    }

    fn hook(edit: &Project) -> String {
        let mut with = edit.clone();
        ops::apply(
            &mut with,
            &crate::timeline::preset_text(TextPreset::Hook, 1.0),
        )
        .unwrap();
        let text = with.track_of_kind(TrackKind::Text).unwrap();
        let ItemBody::Text(text) = &with.tracks[text].items[0].body else {
            panic!("a text");
        };
        let quoted = quote(&strip_emphasis(&text.text));
        quoted.trim_matches(['“', '”']).to_owned()
    }

    #[test]
    fn a_title_that_goes_with_a_cut_is_not_named_apart() {
        let mut edit = edit();
        ops::apply(
            &mut edit,
            &crate::timeline::preset_text(TextPreset::Hook, 4.0),
        )
        .unwrap();
        let text = edit.track_of_kind(TrackKind::Text).unwrap();
        edit.tracks[text].items[0].duration = 1.5;
        let id = edit.tracks[text].items[0].id.clone();
        let cut = Op::CutRange { from: 4.0, to: 5.9 };
        assert_eq!(line(&edit, &[cut]).0, "1 pause cut, 1.9 seconds shorter");
        let (words, _) = line(&edit, &[Op::Delete { item: id }]);
        assert!(words.ends_with("removed"), "{words}");
    }

    #[test]
    fn a_long_list_ends_with_how_much_more_there_is() {
        let lines: Vec<String> = ["one", "two", "three", "four", "five"]
            .map(String::from)
            .into();
        assert_eq!(Changes::sentence(&lines), "One, two, three and 2 more");
        let file = ["greer.mp4 added".to_string()];
        assert_eq!(Changes::sentence(&file), "greer.mp4 added");
    }
}
