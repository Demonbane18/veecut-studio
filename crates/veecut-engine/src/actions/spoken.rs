//! The words of an edit as it plays now, for whoever edits by them: to read, to search, to cut a
//! few of them or the pauses in between, and to group the captions they are shown in.

use std::ops::Range;

use anyhow::{Context, Result};
use serde_json::json;

use super::said::Said;
use super::timemap::{merged, reshape};
use super::{Scene, captions, cuts, nothing};
use crate::analyze::CutSettings;
use crate::ops::{self, Op};
use crate::project::{CaptionMode, CaptionStyle, Project};
use crate::transcript::TranscriptWord;

/// What is said in an edit.
pub struct Spoken {
    said: Said,
    /// The quiet parts that "Cut pauses" takes out, in order.
    pub pauses: Vec<(f64, f64)>,
}

/// What is said in the edit, or `None` when VeeCut has not listened to it yet. The pauses are the
/// ones in the sound once [`super::measure`] ran, and the ones between the words before that. It
/// reads files, so not on a window's own thread.
pub fn spoken(scene: &Scene) -> Option<Spoken> {
    let said = scene.said()?;
    let p = scene.project;
    // The short pauses count once the long ones are gone, as when somebody asks to cut them.
    let pauses = [false, true].into_iter().map(|tight| {
        let settings = CutSettings {
            remove_fillers: false,
            remove_retakes: false,
            ..cuts::settings(p.kind, tight)
        };
        cuts::silences(&said.plan(scene.dir(), p, &settings, false), &said, p)
    });
    let pauses = pauses.into_iter().find(|found| !found.is_empty());
    let pauses = pauses.unwrap_or_default();
    Some(Spoken { said, pauses })
}

impl Spoken {
    /// In timeline seconds, in order. A word corrected in the captions reads as corrected.
    pub fn words(&self) -> &[TranscriptWord] {
        &self.said.words.words
    }

    /// The stretch to cut so that the words `range` go: with the quiet around them, less a breath.
    pub fn stretch(&self, range: &Range<usize>) -> (f64, f64) {
        let (from, to) = self.said.time(range);
        cuts::with_gap(self.words(), from, to, self.said.words.duration)
    }

    /// Where `typed` is said, as ranges of [`Spoken::words`]: also while the last word is still
    /// being typed. When nobody says that, the words that come closest, and then the second value
    /// is true.
    pub fn search(&self, typed: &str) -> (Vec<Range<usize>>, bool) {
        let found = self.said.starting(typed);
        if !found.is_empty() {
            return (found, false);
        }
        let near = self.said.nearest_words(typed);
        (near.into_iter().collect(), true)
    }
}

/// Takes `parts`, stretches of timeline seconds, out of the edit. What is over them goes with
/// them, captions and titles stay on their words, and the music plays on.
pub fn cut(project: &Project, parts: Vec<(f64, f64)>) -> Result<Project> {
    let spans = merged(parts);
    if spans.is_empty() {
        return nothing("There is nothing to cut.");
    }
    let mut next = project.clone();
    reshape(&mut next, &spans, false)?;
    settle(next)
}

/// Gives the captions the look `look`, in new pages when it shows more or fewer words at once. The
/// words keep their times and corrections, and the captions their place on the picture.
pub fn restyle_captions(project: &Project, look: &CaptionStyle) -> Result<Project> {
    let mut next = project.clone();
    captions::wear(&mut next, look)?;
    settle(next)
}

/// Groups the words of the captions into new pages, for changed words a page or letters a line.
pub fn regroup_captions(project: &Project) -> Result<Project> {
    let mut next = project.clone();
    if next.captions.mode == CaptionMode::Off {
        let mode = json!(CaptionMode::default());
        let path = "/captions/mode".into();
        ops::apply(&mut next, &Op::Set { path, value: mode })?;
    }
    captions::repage(&mut next)?;
    settle(next)
}

fn settle(mut project: Project) -> Result<Project> {
    project.normalize();
    project
        .validate()
        .context("That would leave the project invalid.")?;
    Ok(project)
}
