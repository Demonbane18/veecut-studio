//! What is said in the edit as it plays now: every kept word at its timeline time, whichever
//! recording it comes from. Cut decisions are made on this, so they hold after hand edits.

use std::path::Path;

use anyhow::{Result, bail};

use super::{Edit, Scene, loudness};
use crate::analyze::{self, CutPlan, CutReason, CutSettings};
use crate::captions;
use crate::project::{ItemBody, Project};
use crate::recipes;
use crate::transcript::{Transcript, TranscriptWord};
use crate::voices::{self, Voice};

/// The words on the timeline and the clips that carry them.
pub(super) struct Said {
    /// Timeline times. The asset name means nothing.
    pub words: Transcript,
    /// For each word the track it is heard on. People on two tracks can talk at the same time.
    who: Vec<usize>,
    /// Stretches where the recording of somebody who talks is on: only here is quiet a pause.
    pub voice: Vec<(f64, f64)>,
    /// The same, with the muted clips of such a recording in which nobody says a word.
    quiet: Vec<(f64, f64)>,
    /// Everything that sounds there, also recordings nobody speaks in.
    clips: Vec<Voice>,
}

impl Said {
    /// What VeeCut knows without listening. Recordings it has not listened to are left alone.
    /// `None` when it has no words at all yet.
    pub fn saved(dir: &Path, project: &Project) -> Option<Said> {
        let (heard, unknown) = recipes::known(dir, project).ok()?;
        (!heard.is_empty()).then(|| Said::new(project, &heard, &unknown))
    }

    /// `heard` are the words, `unknown` the recordings whose words nobody knows.
    pub fn new(project: &Project, heard: &[Transcript], unknown: &[String]) -> Said {
        let mut words: Vec<(usize, TranscriptWord)> = Vec::new();
        let mut talks: Vec<(f64, f64)> = Vec::new();
        let mut clips = voices::all(project);
        clips.sort_by(|a, b| a.start.total_cmp(&b.start));
        for transcript in heard {
            let spans = voices::of(project, &transcript.asset);
            // A stretch in another speed was kept on purpose, to show what happens while nobody
            // talks, unless somebody does.
            let mut on: Vec<bool> = (spans.iter())
                .map(|span| (span.speed - 1.0).abs() < 0.01)
                .collect();
            transcript.visit_words(&spans, |span, i, start, end| {
                on[span] = true;
                let word = TranscriptWord {
                    start,
                    end,
                    ..transcript.words[i].clone()
                };
                words.push((spans[span].track, word));
            });
            if clips.iter().any(|clip| clip.asset == transcript.asset) {
                let on = spans.iter().zip(on).filter(|(_, on)| *on);
                talks.extend(on.map(|(span, _)| (span.start, span.end)));
            }
        }
        words.sort_by(|a, b| a.1.start.total_cmp(&b.1.start));
        let (who, mut words): (Vec<usize>, Vec<TranscriptWord>) = words.into_iter().unzip();
        correct(project, &mut words);
        // Somebody may speak where nobody has listened.
        let known = |stretches: Vec<(f64, f64)>| {
            let mut left = joined_up(stretches);
            for clip in clips.iter().filter(|clip| unknown.contains(&clip.asset)) {
                left = (left.into_iter())
                    .flat_map(|(a, b)| [(a, b.min(clip.start)), (a.max(clip.end), b)])
                    .filter(|(a, b)| b > a)
                    .collect();
            }
            left
        };
        let quiet = known([talks.clone(), wordless(project, heard)].concat());
        let voice = known(talks);
        Said {
            words: Transcript {
                asset: String::new(),
                provider: String::new(),
                language: heard.first().and_then(|t| t.language.clone()),
                duration: super::length(project),
                words,
            },
            who,
            voice,
            quiet,
            clips,
        }
    }

    /// The loudness of all voices along the timeline, silent where nobody was recorded. `None` when
    /// a recording has not been measured and `measure` is off.
    fn loudness(&self, dir: &Path, project: &Project, measure: bool) -> Option<Vec<f32>> {
        let rate = f64::from(loudness::RATE);
        let mut out = vec![0f32; (self.words.duration * rate).ceil() as usize];
        let mut known = std::collections::BTreeMap::new();
        for clip in &self.clips {
            let levels = match known.entry(clip.asset.as_str()) {
                std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::btree_map::Entry::Vacant(entry) => {
                    let asset = project.asset(&clip.asset)?;
                    entry.insert(if measure {
                        loudness::of(dir, project, asset).ok()?
                    } else {
                        loudness::saved(dir, project, asset)?
                    })
                }
            };
            let first = (clip.start * rate).round() as usize;
            let last = ((clip.end * rate).round() as usize).min(out.len());
            for (k, value) in out.iter_mut().enumerate().take(last).skip(first) {
                let t = (k as f64 + 0.5) / rate;
                let source = clip.src_in + (t - clip.start) * clip.speed;
                let level = levels.get((source * rate) as usize).copied();
                *value = value.max(level.unwrap_or_default() * clip.volume);
            }
        }
        Some(out)
    }

    /// The cuts a careful editor would make in the edit as it is now, in timeline seconds. Without
    /// the loudness of the recordings the words' own times are trusted.
    pub fn plan(
        &self,
        dir: &Path,
        project: &Project,
        settings: &CutSettings,
        measure: bool,
    ) -> CutPlan {
        let levels = self.loudness(dir, project, measure).unwrap_or_default();
        let settings = CutSettings {
            keep_sounds: true,
            ..settings.clone()
        };
        let mut plan = analyze::plan_cuts(&self.words, &levels, loudness::RATE, &settings);
        // A slip of one person stays while another one talks.
        plan.removed.retain(|cut| {
            let words = self.words.words.iter().zip(&self.who);
            let mut speakers = words
                .filter(|(w, _)| w.start < cut.end && w.end > cut.start)
                .map(|(_, who)| who);
            let first = speakers.next();
            cut.reason == CutReason::Silence || speakers.all(|who| Some(who) == first)
        });
        plan
    }

    /// The parts of `from..to` where a voice was recorded.
    pub fn voiced(&self, from: f64, to: f64) -> impl Iterator<Item = (f64, f64)> + '_ {
        within(&self.voice, from, to)
    }

    /// [`Said::voiced`] with the parts where the sound was turned off because nobody talks.
    pub fn quiet(&self, from: f64, to: f64) -> impl Iterator<Item = (f64, f64)> + '_ {
        within(&self.quiet, from, to)
    }

    /// Every place `phrase` is said, as word index ranges. Case, punctuation, contractions ("we
    /// have" is "we've") and spaces inside a word ("rail cars" is "railcars") do not matter.
    pub fn find(&self, phrase: &str) -> Vec<std::ops::Range<usize>> {
        self.places(phrase, false)
    }

    /// [`Said::find`] for a phrase whose last word may be unfinished: "trans" is in "transcript".
    pub fn starting(&self, phrase: &str) -> Vec<std::ops::Range<usize>> {
        self.places(phrase, true)
    }

    fn places(&self, phrase: &str, unfinished: bool) -> Vec<std::ops::Range<usize>> {
        let wanted = joined(phrase.split_whitespace());
        if wanted.is_empty() {
            return Vec::new();
        }
        let spoken: Vec<String> = self.words.words.iter().map(|w| plain(&w.text)).collect();
        let mut found: Vec<std::ops::Range<usize>> = Vec::new();
        for first in 0..spoken.len() {
            if spoken[first].is_empty() || found.last().is_some_and(|f| first < f.end) {
                continue;
            }
            let mut rest = wanted.as_str();
            for (i, word) in spoken.iter().enumerate().skip(first) {
                match rest.strip_prefix(word.as_str()) {
                    Some("") => {
                        found.push(first..i + 1);
                        break;
                    }
                    Some(left) => rest = left,
                    None => {
                        if unfinished && word.starts_with(rest) {
                            found.push(first..i + 1);
                        }
                        break;
                    }
                }
            }
        }
        found
    }

    /// The words said that look most like `phrase`, when something does, and when they are said.
    pub fn nearest(&self, phrase: &str) -> Option<(String, f64)> {
        let near = &self.words.words[self.nearest_words(phrase)?];
        let text: Vec<&str> = near.iter().map(|w| w.text.trim()).collect();
        Some((
            text.join(" ")
                .trim_matches(|c: char| ",.;:!?".contains(c))
                .to_string(),
            near[0].start,
        ))
    }

    pub fn nearest_words(&self, phrase: &str) -> Option<std::ops::Range<usize>> {
        let wanted = joined(phrase.split_whitespace());
        let len = phrase.split_whitespace().count().max(1);
        let words = &self.words.words;
        let mut best: Option<(f64, usize, usize)> = None;
        for size in len.saturating_sub(1).max(1)..=len + 1 {
            for first in 0..(words.len() + 1).saturating_sub(size) {
                let said = joined(words[first..first + size].iter().map(|w| w.text.as_str()));
                let long = wanted.chars().count().max(said.chars().count()).max(1);
                let far = super::understand::distance(&wanted, &said) as f64 / long as f64;
                if best.is_none_or(|b| far < b.0) {
                    best = Some((far, first, size));
                }
            }
        }
        best.filter(|b| b.0 <= 0.4)
            .map(|(_, first, size)| first..first + size)
    }

    /// Timeline start and end of the words `range`.
    pub fn time(&self, range: &std::ops::Range<usize>) -> (f64, f64) {
        let words = &self.words.words[range.clone()];
        (
            words[0].start,
            words.iter().map(|w| w.end).fold(0.0, f64::max),
        )
    }

    /// The one time `phrase` is said, or the one the playhead is on when it is said more often.
    pub fn once(&self, phrase: &str, at: f64) -> Result<(f64, f64)> {
        let found = self.find(phrase);
        let times: Vec<_> = found.iter().map(|range| self.time(range)).collect();
        match times.as_slice() {
            [] => bail!(self.not_said(phrase)),
            [only] => Ok(*only),
            several => several
                .iter()
                .find(|(a, b)| (*a..=*b).contains(&at))
                .copied()
                .map_or_else(
                    || {
                        bail!(
                            "{} is said {} times, at {}. Give a few more words around the one you mean.",
                            super::quote(phrase, 40),
                            several.len(),
                            clocks(several)
                        )
                    },
                    Ok,
                ),
        }
    }

    pub fn not_said(&self, phrase: &str) -> String {
        let near = self
            .nearest(phrase)
            .map(|(text, at)| {
                format!(
                    " The closest is {} at {}.",
                    super::quote(&text, 60),
                    super::clock(at)
                )
            })
            .unwrap_or_default();
        format!(
            "Nobody says {} in this edit.{near}",
            super::quote(phrase, 60)
        )
    }
}

fn within(all: &[(f64, f64)], from: f64, to: f64) -> impl Iterator<Item = (f64, f64)> + '_ {
    all.iter()
        .map(move |&(a, b)| (a.max(from), b.min(to)))
        .filter(|(a, b)| b > a)
}

/// `stretches` in order, those that touch as one.
fn joined_up(mut stretches: Vec<(f64, f64)>) -> Vec<(f64, f64)> {
    stretches.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out: Vec<(f64, f64)> = Vec::new();
    for (start, end) in stretches {
        match out.last_mut() {
            Some(last) if start <= last.1 + 0.001 => last.1 = last.1.max(end),
            _ => out.push((start, end)),
        }
    }
    out
}

/// When the main track plays a part of one of these recordings without its sound and at its usual
/// speed, and nobody says a word in it.
fn wordless(project: &Project, heard: &[Transcript]) -> Vec<(f64, f64)> {
    let clips = project.main().items.iter().filter_map(|item| {
        let clip = item
            .clip()
            .filter(|clip| clip.muted && (clip.speed - 1.0).abs() < 0.01)?;
        let words = &heard.iter().find(|words| words.asset == clip.asset)?.words;
        let (from, to) = (clip.src_in + 0.1, clip.src_out(item.duration) - 0.1);
        let talks = words.iter().any(|w| w.start < to && w.end > from);
        (!talks).then(|| (item.start, item.end()))
    });
    clips.collect()
}

pub(super) fn clocks(times: &[(f64, f64)]) -> String {
    times
        .iter()
        .map(|t| super::clock(t.0))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Words corrected in the captions replace the misheard ones, so a search, a hook and a cut see
/// what the person sees.
pub(crate) fn correct(project: &Project, words: &mut [TranscriptWord]) {
    let mut shown = captions::current(project)
        .iter()
        .filter_map(|item| match &item.body {
            ItemBody::Caption(page) => Some((item.start, page)),
            _ => None,
        })
        .flat_map(|(start, page)| {
            page.words
                .iter()
                .map(move |w| (start + w.start, start + w.end, w.text.as_str()))
        })
        .peekable();
    for word in words {
        while shown.next_if(|s| s.1 <= word.start + 0.001).is_some() {}
        if let Some(s) = shown.peek()
            && (s.0 - word.start).abs() < 0.05
            && (s.1 - word.end).abs() < 0.05
            && s.2 != word.text
        {
            word.text = s.2.to_string();
        }
    }
}

const CONTRACTIONS: [(&str, &str); 9] = [
    ("n't", "not"),
    ("'ve", "have"),
    ("'re", "are"),
    ("'ll", "will"),
    ("'m", "am"),
    ("'d", "would"),
    ("'s", "is"),
    ("gonna", "goingto"),
    ("wanna", "wantto"),
];

/// Lowercase letters and digits of a word with its contraction written out.
fn plain(word: &str) -> String {
    let word = word.to_lowercase().replace(['’', '‘'], "'");
    let word = word.trim_matches(|c: char| !c.is_alphanumeric());
    let long = match word {
        "can't" => "cannot".to_string(),
        "won't" => "willnot".to_string(),
        "let's" => "letus".to_string(),
        _ => CONTRACTIONS
            .iter()
            .find_map(|(short, long)| Some(format!("{}{long}", word.strip_suffix(short)?)))
            .unwrap_or_else(|| word.to_string()),
    };
    long.chars().filter(|c| c.is_alphanumeric()).collect()
}

fn joined<'w>(words: impl Iterator<Item = &'w str>) -> String {
    words.map(plain).collect()
}

impl Scene<'_> {
    pub(super) fn said(&self) -> Option<Said> {
        Said::saved(self.dir(), self.project)
    }
}

impl Edit<'_> {
    /// The words of the working copy. Listens first to every recording nobody has listened to.
    pub(super) fn said(&mut self) -> Result<Said> {
        if self.transcripts.is_empty() {
            let dir = self.scene.dir();
            if !recipes::unheard(dir, &self.p).unwrap_or(true)
                && let Some(said) = Said::saved(dir, &self.p)
            {
                return Ok(said);
            }
            (self.progress)("Listening to the words first");
        }
        let heard = self.listen()?;
        Ok(Said::new(&self.p, &heard, &[]))
    }

    /// The transcripts of the working copy: those of a new draft and of what was added to it, else
    /// the saved ones and what VeeCut hears now in the recordings without any.
    pub(super) fn listen(&mut self) -> Result<Vec<Transcript>> {
        let (ws, dir) = (self.scene.ws, self.scene.dir());
        if self.transcripts.is_empty() {
            return recipes::listen(ws, dir, &self.p, self.stop, self.progress);
        }
        let mut words: Vec<Transcript> = self.transcripts.iter().map(|(_, t)| t.clone()).collect();
        for more in recipes::heard(dir, &self.p).unwrap_or_default() {
            if !words.iter().any(|known| known.asset == more.asset) {
                words.push(more);
            }
        }
        Ok(words)
    }

    /// [`Said::plan`] on the working copy, with the sound measured.
    pub(super) fn plan(&self, said: &Said, settings: &CutSettings) -> CutPlan {
        said.plan(self.scene.dir(), &self.p, settings, true)
    }
}
