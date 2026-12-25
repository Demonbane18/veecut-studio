//! What has to be downloaded before a request can run, so that somebody can say yes to it first.

use std::fmt;

use super::{Inputs, Match, Scene, captions, find, list, parse_seconds};
use crate::matte::{self, Part};
use crate::speak::{self, Speak};
use crate::{recipes, transcribe};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Model {
    /// Hears the words.
    Speech,
    /// Tells people from what is behind them.
    Cutout,
    /// Reads words out loud, by this name.
    Voice(String),
}

/// "the speech model"
impl fmt::Display for Model {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Model::Speech => f.write_str("the speech model"),
            Model::Cutout => f.write_str("the cut-out model"),
            Model::Voice(name) => write!(f, "the voice {name}"),
        }
    }
}

/// A model that is not on this computer yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Download {
    pub model: Model,
    pub bytes: u64,
}

/// What running `steps` downloads before anything else. A window asks before it starts that.
pub fn download_first(steps: &[Match], scene: &Scene) -> Vec<Download> {
    let speech = speech(steps, scene).map(|bytes| Download {
        model: Model::Speech,
        bytes,
    });
    let cutout = matte::download_size().filter(|_| steps.iter().any(|step| cuts_out(step, scene)));
    let cutout = cutout.map(|bytes| Download {
        model: Model::Cutout,
        bytes,
    });
    let reads = ["voice_over", "change_voice", "say_instead"];
    let voices = steps.iter().filter(|step| reads.contains(&step.action));
    let voices = voices.filter_map(|step| {
        let given = |id: &str| step.inputs.get(id).filter(|value| !value.trim().is_empty());
        let request = if step.action == "voice_over" {
            let text = given("text")?.as_str();
            Speak {
                voice: super::voice::reader(scene, given("voice").cloned(), text),
                ..Speak::new(text)
            }
        } else {
            super::reading::request(scene, step.action, given("voice").map(String::as_str))?
        };
        let needs = speak::needs_download(&request)?;
        Some(Download {
            model: Model::Voice(needs.voice),
            bytes: needs.bytes,
        })
    });
    let mut all: Vec<Download> = speech.into_iter().chain(cutout).chain(voices).collect();
    all.dedup();
    all
}

/// Somebody said yes to the downloads of `steps`: each step that asks for that by itself knows.
pub fn agree(steps: &mut [Match]) {
    for step in steps {
        let inputs = find(step.action).map_or(&[][..], |action| action.inputs);
        if inputs.iter().any(|input| input.id == "download") {
            step.inputs.insert("download".into(), "yes".into());
        }
    }
}

/// Bytes of the speech model, when nobody has listened to all of this edit yet, or a recipe has to
/// listen again, and it is not here.
fn speech(steps: &[Match], scene: &Scene) -> Option<u64> {
    if steps.iter().any(|step| step.action == "start_over")
        && let Some(bytes) = list::start_over_downloads(scene)
    {
        return Some(bytes);
    }
    let says = |inputs: &Inputs, id: &str, what: &str| inputs.get(id).is_some_and(|v| v == what);
    // It listens to a finished copy, whatever VeeCut knows of the recordings.
    if steps
        .iter()
        .any(|step| step.action == "check_video" && says(&step.inputs, "listen", "yes"))
    {
        return transcribe::download_size(&recipes::transcribe_options(None).ok()?);
    }
    // These put captions there first when there are none.
    let captions = !captions::shown(scene.project);
    let needs_words = |step: &Match| match step.action {
        "cut_pauses" | "cut_retakes" | "cut_phrase" | "make_shorter" | "speed_silence"
        | "add_captions" | "add_broll" | "find_pictures" => true,
        "punch_ins" => !step.inputs.contains_key("at"),
        "add_hook" => !step.inputs.contains_key("text"),
        "caption_style" | "caption_size" => captions && !says(&step.inputs, "of", "titles"),
        "move" => {
            captions
                && step
                    .inputs
                    .get("what")
                    .is_none_or(|what| what == "captions")
        }
        _ => step.inputs.contains_key("phrase"),
    };
    let known = || matches!(recipes::unheard(scene.dir(), scene.project), Ok(false));
    if !steps.iter().any(needs_words) || known() {
        return None;
    }
    recipes::listen_downloads(scene.dir(), scene.project)
}

/// Whether a step has to look for people in pictures it has not looked at yet.
fn cuts_out(step: &Match, scene: &Scene) -> bool {
    let off = step
        .inputs
        .get("strength")
        .is_some_and(|value| value == "off");
    if !["blur_background", "remove_background"].contains(&step.action) || off {
        return false;
    }
    let time = |id: &str| step.inputs.get(id).and_then(|value| parse_seconds(value));
    let part = match (time("from"), time("to")) {
        (None, None) => Part::Whole,
        (from, to) => Part::Range(
            from.unwrap_or(0.0),
            to.unwrap_or_else(|| super::length(scene.project)),
        ),
    };
    // Where nothing can be cut out, the action says so by itself.
    matte::estimate(scene.project, scene.dir(), part).is_ok_and(|estimate| estimate.download)
}
