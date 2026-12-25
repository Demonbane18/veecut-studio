//! What an edit did, in a few plain words: "14 pauses cut, 21 seconds shorter". It is read from the
//! project before and after, never from what an agent says it did.
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    path::Path,
};

use veecut_engine::{captions, look, project::*, recipes, stickers};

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
    /// As many lines as a title has room for, and what is left for the line under it.
    pub fn title(lines: &[String]) -> (String, String) {
        /// Letters beside Undo and Compare over the prompt box.
        const ROOM: usize = 44;
        let mut long = 0;
        let fits = lines.iter().take_while(|line| {
            long += line.chars().count() + 2;
            long <= ROOM + 2
        });
        let (title, rest) = lines.split_at(fits.count().max(1).min(lines.len()));
        (sentence(&title.join(", ")), sentence(&rest.join(", ")))
    }

    /// The first few as one sentence, without its full stop. Empty when nothing changed.
    pub fn sentence(lines: &[String]) -> String {
        const MOST: usize = 3;
        let mut words = lines[..lines.len().min(MOST)].join(", ");
        if lines.len() > MOST {
            words.push_str(&format!(" and {} more", lines.len() - MOST));
        }
        sentence(&words)
    }
}

fn sentence(words: &str) -> String {
    let mut letters = words.chars();
    match letters.next() {
        // A file keeps its name as it is.
        Some(first) if !words.split(' ').next().is_some_and(|w| w.contains('.')) => {
            first.to_uppercase().chain(letters).collect()
        }
        _ => words.into(),
    }
}

/// `words` as a part of a sentence: "Bigger captions" goes on as "bigger captions", "VHS effect"
/// and "B-roll" stay.
pub(crate) fn go_on(words: &str) -> String {
    let mut letters = words.chars();
    let first = letters.next();
    match first {
        Some(first)
            if letters
                .clone()
                .next()
                .is_some_and(|c| c.is_lowercase() || c == ' ') =>
        {
            first.to_lowercase().chain(letters).collect()
        }
        _ => words.into(),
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

/// When a change of `item` shows. A new zoom has a time of its own on the clip.
fn shows_at(item: &Item, was: Option<&Item>) -> f64 {
    let zooms = |item: &'_ Item| item.clip().map_or(Vec::new(), |clip| clip.zooms.clone());
    let old = was.map(zooms).unwrap_or_default();
    let fresh = zooms(item).into_iter().find(|zoom| !old.contains(zoom));
    fresh.map_or(item.start, |zoom| {
        (item.start + zoom.at).clamp(item.start, item.end())
    })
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

    whole_lines(before, after, &mut lines);
    let mut seen: Vec<f64> = Vec::new();
    caption_lines(before, after, &old, &mut lines, &mut seen);
    if before.captions != after.captions {
        // Another look of all captions can move words to other pages, which is nowhere to look.
        seen.clear();
    }
    let mut clips: Vec<f64> = Vec::new();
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
            // Black bars and backgrounds are there from the start to the end.
            let whole = track.kind != TrackKind::Audio
                && item.start < SAME
                && item.end() + SAME > length(after);
            if news.note(after, track, item, was) && !whole {
                let main = track.kind == TrackKind::Main;
                let to = if main { &mut clips } else { &mut seen };
                to.push(shows_at(item, was));
            }
        }
    }
    // A change of every clip is one of the whole video, and has no places of its own.
    if clips.len() == 1 || clips.len() < after.main().items.len() {
        seen.extend(clips);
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
    if before.canvas.backdrop != after.canvas.backdrop {
        // What is behind all of them was said above.
        news.done.retain(|how| how != "with a new background");
    }
    news.lines(&mut lines);
    sound_lines(before, after, &mut lines);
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
            what: sentence(&lines.join(", ")),
        });
    }
    let (mut lines, mut seen) = (Vec::new(), Vec::new());
    whole_lines(before, after, &mut lines);
    caption_lines(before, after, &old, &mut lines, &mut seen);
    sound_lines(before, after, &mut lines);
    if !lines.is_empty() {
        // One look at the whole video and its captions stands for all of them.
        let first = seen.first().copied();
        let page = captions::current(after).first().map(|page| page.start);
        stops.push(Stop {
            at: back.follow(first.or(page).unwrap_or(0.0) + 0.3),
            what: sentence(&lines.join(", ")),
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
        if a.size != b.size {
            how.push(if b.size > a.size { "bigger" } else { "smaller" });
        }
        if a.position != b.position {
            let up = b.position < a.position;
            how.push(if up { "moved up" } else { "moved down" });
        } else if a.fixed != b.fixed {
            how.push("moved");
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
    done: Vec<Cow<'static, str>>,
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
                .push(if slower { "slowed down" } else { "sped up" }.into());
        }
        if new.zooms.len() > old.zooms.len() || new.ken_burns.is_some() && old.ken_burns.is_none() {
            self.done.push("zoomed".into());
        }
        if (new.volume, new.muted) != (old.volume, old.muted) {
            let quieter = new.muted || !old.muted && new.volume < old.volume;
            self.done
                .push(if quieter { "quieter" } else { "louder" }.into());
        }
        if new.transition != old.transition {
            self.done.push("with a transition".into());
        }
        if (&new.grade, &new.tune, &new.filter) != (&old.grade, &old.tune, &old.filter) {
            self.done.push("recolored".into());
        }
        if new.mask != old.mask {
            let behind = new.mask.as_ref().map(|mask| mask.blur > 0.0);
            let how = match behind {
                Some(true) => "with a blurred background",
                Some(false) => "with a new background",
                None => "with its own background",
            };
            self.done.push(how.into());
        }
        let skin = |item: &Item| look::skin(item).unwrap_or(0.0);
        if skin(item) != skin(was) {
            let smoother = skin(item) > skin(was);
            let how = if smoother { "smoother" } else { "less smooth" };
            self.done.push(format!("with {how} skin").into());
        }
        let has = |item: &Item, fx: Fx| item.effects.iter().any(|effect| effect.fx == fx);
        for (one, other, with) in [(item, was, "with"), (was, item, "without")] {
            for fx in one.effects.iter().map(|effect| effect.fx) {
                if fx != Fx::SmoothSkin && !has(other, fx) {
                    let how = format!("{with} the effect {}", fx.label());
                    self.done.push(how.into());
                }
            }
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
        while let Some(what) = done.first().cloned() {
            let before = done.len();
            done.retain(|other| *other != what);
            lines.push(format!("{} {what}", count(before - done.len(), "clip")));
        }
    }
}

/// What a person calls an item.
pub(crate) fn thing(project: &Project, track: &Track, item: &Item) -> &'static str {
    match &item.body {
        _ if stickers::is_sticker(project, item) => "sticker",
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

/// What concerns the whole picture: its shape, colors and background.
fn whole_lines(before: &Project, after: &Project, lines: &mut Vec<String>) {
    if reshaped(before, after) {
        lines.push(match after.canvas.aspect_name().as_str() {
            "9:16" => "now vertical".into(),
            "16:9" => "now wide".into(),
            "1:1" => "now square".into(),
            other => format!("now {other}"),
        });
    }
    if before.style != after.style || before.style_parts != after.style_parts {
        lines.push("another style".into());
    } else if before.look != after.look {
        let filter = &after.look.filter;
        lines.push(match filter {
            Some(filter) if before.look.filter.as_ref() != Some(filter) => {
                go_on(&filter.look.words())
            }
            None if before.look.filter.is_some() => "filter off".into(),
            _ => "other colors".into(),
        });
    }
    let behind = |p: &Project| (p.canvas.background, p.canvas.backdrop.clone());
    if behind(before) != behind(after) {
        lines.push("another background".into());
    }
}

/// How the whole video sounds, and which tracks are seen and heard.
fn sound_lines(before: &Project, after: &Project, lines: &mut Vec<String>) {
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
            "Captions in another style and moved up"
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

    #[test]
    fn a_place_to_look_at_is_where_the_change_shows() {
        let edit = edit();
        let patch = |item: &str, patch: serde_json::Value| Op::Patch {
            item: item.into(),
            patch,
        };
        let zoom = json!({ "zooms": [{ "at": 2.0, "duration": 1.0, "scale": 1.2 }] });
        assert_eq!(line(&edit, &[patch("clip-0", zoom)]).1, [2.0]);
        // All of the video changed, so there is no place to go to.
        let every = edit.main().items.iter();
        let every: Vec<Op> = every
            .map(|item| patch(&item.id, json!({ "volume": 0.5 })))
            .collect();
        assert!(every.len() > 1);
        assert!(line(&edit, &every).1.is_empty());
        let bars = Op::AddItem {
            track: edit.tracks[edit.track_of_kind(TrackKind::Overlay).unwrap()]
                .id
                .clone(),
            item: Item::new("bars", 0.0, 12.0, ItemBody::Adjust(Default::default())),
        };
        assert!(line(&edit, &[bars]).1.is_empty());
        let bigger = [set("/captions/size", json!(0.06))];
        assert!(line(&edit, &bigger).1.is_empty());
    }

    #[test]
    fn a_clip_says_what_it_got() {
        let edit = edit();
        let patch = |patch: serde_json::Value| Op::Patch {
            item: "clip-0".into(),
            patch,
        };
        let effect = |fx: &str| json!({ "effects": [{ "fx": fx, "amount": 0.5 }] });
        let mask = |blur: f32| json!({ "mask": { "asset": "talk", "blur": blur } });
        for (change, says) in [
            (mask(0.45), "1 clip with a blurred background"),
            (mask(0.0), "1 clip with a new background"),
            (effect("glow"), "1 clip with the effect Glow"),
            (effect("smooth_skin"), "1 clip with smoother skin"),
        ] {
            assert_eq!(line(&edit, &[patch(change)]).0, says);
        }
        let mut glowing = edit.clone();
        ops::apply(&mut glowing, &patch(effect("glow"))).unwrap();
        let off = line(&glowing, &[patch(json!({ "effects": [] }))]).0;
        assert_eq!(off, "1 clip without the effect Glow");
    }

    #[test]
    fn a_change_to_the_whole_video_is_named_before_the_captions_also_side_by_side() {
        let edit = edit();
        let look = json!({ "filter": { "look": "noir", "amount": 0.8 } });
        let ops = [
            set("/captions/color", json!("#FFE100")),
            set("/captions/size", json!(0.04)),
            set("/look", look),
        ];
        let both = "black and white, captions in another style and smaller";
        assert_eq!(line(&edit, &ops).0.to_lowercase(), both);
        let mut after = edit.clone();
        ops::apply_all(&mut after, &ops).unwrap();
        let side = side_by_side(&edit, &after, Path::new("/nowhere"));
        let stops: Vec<&str> = side.stops.iter().map(|stop| stop.what.as_str()).collect();
        assert_eq!(
            stops,
            ["Black and white, captions in another style and smaller"]
        );
    }

    #[test]
    fn what_a_title_has_no_room_for_goes_on_under_it() {
        let lines = |words: &[&str]| -> Vec<String> {
            words.iter().map(|word| (*word).to_owned()).collect()
        };
        let few = lines(&["black and white", "big yellow captions"]);
        let title = "Black and white, big yellow captions".to_owned();
        assert_eq!(Changes::title(&few), (title.clone(), String::new()));
        let more = lines(&[
            "black and white",
            "big yellow captions",
            "added an end card",
        ]);
        assert_eq!(Changes::title(&more), (title, "Added an end card".into()));
        let long = lines(&["put a-very-long-file-name-of-a-picture.png in the top left corner"]);
        assert!(Changes::title(&long).0.ends_with("corner"));
        assert_eq!(Changes::title(&[]), Default::default());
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
