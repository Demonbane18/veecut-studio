//! The voice that VeeCut made from a script, read again: by somebody else, or with other words in
//! it. Captions, pictures and titles stay with the words they were on.

use anyhow::{Context, Result, bail};
use serde_json::json;

use super::timemap::{self, Change, Span};
use super::{Edit, Report, Scene, captions, nothing, quote};
use crate::ops::{self, Op};
use crate::project::{AssetRole, Item, ItemBody, Project, TrackKind, Word};
use crate::recipes;
use crate::speak::{self, Speak, State, Voice};
use crate::transcript::Transcript;

/// A script that VeeCut read, as it plays.
pub(super) struct Reading {
    clips: Vec<Item>,
    /// With the place each word has in the script, which a word that takes its place keeps.
    words: Vec<(usize, Word)>,
    /// Who reads it.
    by: String,
}

impl Reading {
    pub(super) fn text(&self) -> String {
        let words = self.words.iter().map(|(_, word)| word.text.as_str());
        words.collect::<Vec<_>>().join(" ")
    }
}

/// What VeeCut read for this edit. Without a camera all of it is one script, however often it was
/// cut; beside a camera each voice-over stands for itself.
pub(super) fn readings(p: &Project, scene: &Scene) -> Vec<Reading> {
    let made = |item: &Item| {
        let asset = p.asset(&item.clip()?.asset)?;
        speak::voice_of(&p.asset_path(scene.dir(), asset))
    };
    let sounds = p.tracks.iter().filter(|t| t.kind == TrackKind::Audio);
    let mut clips: Vec<(Item, String)> = (sounds.flat_map(|track| &track.items))
        .filter_map(|item| Some((item.clone(), made(item)?)))
        .collect();
    clips.sort_by(|a, b| a.0.start.total_cmp(&b.0.start));
    let heard = recipes::heard(scene.dir(), p).unwrap_or_default();
    let said = |item: &Item| -> Vec<Word> {
        let of = |t: &&Transcript| item.clip().is_some_and(|clip| clip.asset == t.asset);
        let words = heard.iter().filter(of).flat_map(|t| t.placed_words(p));
        let here = words
            .filter(|w| w.timeline_start >= item.start - 0.01 && w.timeline_start < item.end());
        here.map(|word| Word {
            text: word.text,
            start: word.timeline_start,
            end: word.timeline_end,
            emphasis: false,
        })
        .collect()
    };
    let one = p.main().items.is_empty();
    let mut all: Vec<Reading> = Vec::new();
    for (item, by) in clips {
        let words = said(&item);
        match all.last_mut().filter(|_| one) {
            Some(last) => {
                let after = last.words.len();
                last.words
                    .extend(words.into_iter().enumerate().map(|(n, w)| (after + n, w)));
                last.clips.push(item);
            }
            None => all.push(Reading {
                clips: vec![item],
                words: words.into_iter().enumerate().collect(),
                by,
            }),
        }
    }
    all.retain(|reading| !reading.words.is_empty());
    all
}

/// The scripts as the captions have them now, for somebody who reads them again: a word may have been
/// corrected, or that taken back, and what was heard is written down only once.
pub(super) fn as_written(p: &Project, scene: &Scene) -> Vec<Reading> {
    let mut all = readings(p, scene);
    // Beside a camera the captions are also those of the person.
    if !p.main().items.is_empty() {
        return all;
    }
    let pages = crate::captions::current(p).iter();
    let shown = pages.flat_map(|page| {
        let words = match &page.body {
            ItemBody::Caption(caption) => &caption.words[..],
            _ => &[],
        };
        words.iter().map(|word| Word {
            start: page.start + word.start,
            end: page.start + word.end,
            emphasis: false,
            ..word.clone()
        })
    });
    let shown: Vec<Word> = shown.collect();
    let letters = |words: &mut dyn Iterator<Item = &Word>| -> usize {
        words.map(|word| word.text.chars().count()).sum()
    };
    for reading in &mut all {
        let (Some((_, first)), Some((_, last))) = (reading.words.first(), reading.words.last())
        else {
            continue;
        };
        let (from, to) = (first.start - 0.3, last.end + 0.3);
        let here = shown.iter().filter(|w| w.start >= from && w.start < to);
        // Captions that were taken away or written anew say less, or something else.
        let was = letters(&mut reading.words.iter().map(|(_, word)| word));
        let is = letters(&mut here.clone());
        if is * 10 >= was * 8 && is * 8 <= was * 10 {
            reading.words = here.cloned().enumerate().collect();
        }
    }
    all
}

/// Whether the voice still says `words` that the captions do not say any more.
pub(super) fn still_says(edit: &Edit, words: &str) -> bool {
    let all = readings(&edit.p, edit.scene);
    all.iter()
        .any(|reading| captions::says(&reading.words, words))
}

/// The voice that somebody means by `wish`: a name, "man", "woman", or just another than `now`.
fn wanted(wish: Option<&str>, now: &str, text: &str) -> Result<Voice> {
    let able = speak::voices_for(text);
    let wish = wish.map_or_else(|| "other".to_owned(), |wish| wish.trim().to_lowercase());
    if let Some(voice) = able
        .iter()
        .find(|v| v.name.to_lowercase() == wish || v.id == wish)
    {
        return Ok(voice.clone());
    }
    let who = match wish.as_str() {
        "other" => None,
        "man" | "woman" => Some(wish.as_str()),
        _ => {
            let names: Vec<&str> = able.iter().map(|voice| voice.name.as_str()).collect();
            bail!(
                "No voice called {} can read this. There is {}.",
                quote(&wish, 30),
                names.join(", ")
            );
        }
    };
    let is = |voice: &Voice| {
        who.is_none_or(|who| {
            let mut words = voice.about.split(|c: char| !c.is_alphabetic());
            words.any(|word| word.eq_ignore_ascii_case(who))
        })
    };
    // Nobody pays for a voice that they did not name.
    let others = able
        .into_iter()
        .filter(|v| v.engine.key().is_none() && v.name != now && is(v));
    others
        .min_by_key(|voice| voice.state != State::Ready)
        .context("No other voice on this computer can read this.")
}

/// What a step will read, to know which voice it needs.
pub(super) fn request(scene: &Scene, action: &str, voice: Option<&str>) -> Option<Speak> {
    let reading = readings(scene.project, scene).into_iter().next()?;
    let text = reading.text();
    let by = match action {
        "change_voice" => wanted(voice, &reading.by, &text).ok()?.name,
        _ => reading.by,
    };
    Some(Speak {
        voice: Some(by),
        ..Speak::new(text)
    })
}

const NONE: &str = "VeeCut did not make the voice in this video, so it cannot read it again.";

pub(super) fn change_voice(edit: &mut Edit) -> Result<Report> {
    let all = as_written(&edit.p, edit.scene);
    let Some(first) = all.first() else {
        return nothing(NONE);
    };
    let text: Vec<String> = all.iter().map(Reading::text).collect();
    let voice = wanted(
        edit.values.text("voice").as_deref(),
        &first.by,
        &text.join(" "),
    )?;
    if all.iter().all(|reading| reading.by == voice.name) {
        return nothing(format!("{} reads it already.", voice.name));
    }
    for reading in all {
        again(edit, &reading, &voice.name)?;
    }
    edit.look_at = Some(0.0);
    Ok((format!("{} reads it now", voice.name), None))
}

pub(super) fn say_instead(edit: &mut Edit) -> Result<Report> {
    let wrong = edit.values.text("wrong").expect("required");
    let right = edit.values.text("right").expect("required");
    let all = as_written(&edit.p, edit.scene);
    if all.is_empty() {
        return nothing(NONE);
    }
    let mut said = 0;
    for mut reading in all {
        let mut changed = captions::swap(&mut reading.words, &wrong, &right).len();
        // Somebody corrected the captions first. What was heard has the new words then, and the
        // voice has not.
        if changed == 0 && captions::says(&reading.words, &right) {
            changed = 1;
        }
        if changed == 0 {
            continue;
        }
        if said == 0 {
            // The captions and titles first: then each word knows where it is going. What the old
            // voice said stays written down as it was, for whoever takes this back.
            let known = edit.warnings.len();
            let heard = std::mem::take(&mut edit.transcripts);
            let shown = captions::fix_word(edit);
            edit.transcripts = heard;
            edit.warnings.truncate(known);
            edit.gate()?;
            drop(shown);
        }
        said += changed;
        let by = reading.by.clone();
        again(edit, &reading, &by)?;
    }
    if said == 0 {
        bail!("The voice does not say {}.", quote(&wrong, 40));
    }
    Ok((
        format!(
            "The voice says {} instead of {}",
            quote(&right, 30),
            quote(&wrong, 30)
        ),
        None,
    ))
}

/// Says the words of `reading` again, in place of the clips that said them.
fn again(edit: &mut Edit, reading: &Reading, by: &str) -> Result<()> {
    let text = reading.text();
    (edit.progress)("Reading the script again");
    let request = Speak {
        voice: Some(by.to_owned()),
        download: edit.values.choice("download") == "yes",
        ..Speak::new(text)
    };
    let spoken = speak::speak(&request, edit.progress, edit.stop)?;
    edit.gate()?;
    lay(edit, reading, &spoken)
}

/// Puts a finished reading where the old one was. Everything over it moves with its words.
pub(super) fn lay(edit: &mut Edit, reading: &Reading, spoken: &speak::Spoken) -> Result<()> {
    let (ws, dir) = (edit.scene.ws, edit.scene.dir());
    let (Some(first), Some(last)) = (reading.clips.first(), reading.clips.last()) else {
        return Ok(());
    };
    let (at, end) = (first.start, last.end());
    let old = first.clip().context("a voice is a clip")?;
    // It sounds as it did.
    let same = json!({
        "volume": old.volume, "muted": old.muted, "voice": old.voice, "clean": old.clean,
    });
    let gone: Vec<Op> = (reading.clips.iter())
        .map(|clip| Op::Delete {
            item: clip.id.clone(),
        })
        .collect();
    ops::apply_all(&mut edit.p, &gone)?;
    if !edit.p.main().items.is_empty() {
        // People on camera stay where they are, and so does all that lies over them.
        let pages: Vec<Item> = crate::captions::current(&edit.p).to_vec();
        let own = |page: &Item| page.start < end - 0.05 && page.end() > at + 0.05;
        let shown = pages.iter().any(own);
        let kept: Vec<Item> = pages.into_iter().filter(|page| !own(page)).collect();
        let changes = crate::captions::replacement_ops(&edit.p, kept)?;
        ops::apply_all(&mut edit.p, &changes)?;
        let id = speak::add_voice_over(ws, &mut edit.p, dir, spoken, Some(at), shown)?;
        ops::apply(
            &mut edit.p,
            &Op::Patch {
                item: id.clone(),
                patch: same,
            },
        )?;
        edit.changed.push(id);
        return Ok(());
    }
    let spans = spans(reading, spoken, (at, end));
    let was = ops::end_without_music(&edit.p);
    if was > 0.5 {
        timemap::reshape(&mut edit.p, &spans, false)?;
    }
    let file = speak::save_footage(ws, spoken)?;
    let asset = ws.asset_for(&mut edit.p, dir, &file, AssetRole::Voice)?;
    let track = recipes::audio_track(&mut edit.p, "voice", "Voice")?;
    let long = edit.p.asset(&asset).map_or(0.0, |asset| asset.duration);
    let long = long.min(spoken.seconds);
    let clip = recipes::place_audio(&mut edit.p, &track, &asset, at, 0.0, long, 1.0, false)?;
    ops::apply(
        &mut edit.p,
        &Op::Patch {
            item: clip.clone(),
            patch: same,
        },
    )?;
    edit.changed.push(clip);
    let words = Transcript {
        asset: asset.clone(),
        ..spoken.transcript.clone()
    };
    let was = timemap::moved(&spans, was.max(end));
    recipes::go_on(ws, &mut edit.p, dir, was, std::slice::from_ref(&words))?;
    edit.transcripts
        .push((format!("transcript-{asset}.json"), words));
    Ok(())
}

/// How the time of the old reading, from `at` to `end`, becomes that of the new one: from the
/// beginning of each word to the next.
fn spans(reading: &Reading, spoken: &speak::Spoken, (at, end): (f64, f64)) -> Vec<Span> {
    /// Shorter stretches than this are not worth one of their own.
    const LEAST: f64 = 0.03;
    let new = &spoken.transcript.words;
    let mut marks = vec![(at, at)];
    let mut mark = |was: f64, is: f64| {
        let last = marks[marks.len() - 1];
        if was > last.0 + LEAST && is > last.1 + LEAST {
            marks.push((was, is));
        }
    };
    if new.len() == reading.words.len() {
        let mut before = None;
        for ((place, word), is) in reading.words.iter().zip(new) {
            // The words that took the place of others have only the beginning of those.
            if before != Some(place) {
                mark(word.start, at + is.start);
            }
            before = Some(place);
        }
    }
    let to = at + spoken.seconds;
    while marks.len() > 1
        && (marks[marks.len() - 1].0 > end - LEAST || marks[marks.len() - 1].1 > to - LEAST)
    {
        marks.pop();
    }
    marks.push((end, to));
    let pair = |pair: &[(f64, f64)]| Span {
        from: pair[0].0,
        to: pair[1].0,
        change: Change::Speed {
            by: (pair[1].0 - pair[0].0) / (pair[1].1 - pair[0].1),
            mute: false,
        },
    };
    marks.windows(2).map(pair).collect()
}
