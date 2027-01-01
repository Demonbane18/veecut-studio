//! Every one-step edit a person can ask for in plain words. The Studio's prompt box and buttons,
//! `veecut do` and the MCP tools `actions` and `do` all read this list, so a request works the
//! same everywhere, without any AI. [`suggest`] picks the next steps for an edit, [`understand`]
//! turns typed words into actions and [`run`] does one. An action works on a copy of the project
//! through `ops`; the caller saves the result as one undo step.

mod added;
mod asks;
mod background;
mod cameras;
mod captions;
mod chosen;
mod clips;
mod colors;
mod cuts;
mod downloads;
mod frame;
mod inputs;
mod limits;
mod list;
mod loudness;
mod near;
mod paid;
mod parts;
mod picture;
mod pictures;
mod place;
mod reading;
mod said;
mod shorter;
mod sound;
mod spoken;
mod suggest;
#[cfg(test)]
mod tests;
mod text;
mod timemap;
mod understand;
mod voice;
mod words;

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

use anyhow::{Context, Result, bail};

use crate::generate::Stop;
use crate::project::{CaptionMode, Color, Project, Track, TrackKind, VideoKind};
use crate::recipes::CANCELLED;
use crate::transcript::Transcript;
use crate::workspace::Workspace;

pub use captions::named_looks as caption_looks;
pub use downloads::{Download, Model, agree, download_first};
pub use inputs::{check, parse_seconds};
pub use loudness::measure;
pub use near::{Closest, Open, closest, places};
pub use paid::{Paid, paid};
pub use picture::BARS as CINEMA_BARS;
pub use pictures::without_pictures;
pub(crate) use said::correct;
pub use spoken::{Spoken, cut, regroup_captions, restyle_captions, spoken};
pub use suggest::suggest;
pub(crate) use text::promo_size;
pub use text::title_line;
pub use understand::{understand, understand_with};

use inputs::Values;

/// One edit people can ask for.
#[derive(Debug)]
pub struct Action {
    pub id: &'static str,
    /// At most three words.
    pub name: &'static str,
    /// One short line on what a viewer notices.
    pub about: &'static str,
    /// Phosphor icon name.
    pub icon: &'static str,
    pub group: Group,
    /// How people ask for it, in English and Taglish. [`understand`] matches these.
    pub words: &'static [&'static str],
    pub inputs: &'static [Input],
    /// Where it makes sense; empty means everywhere.
    pub kinds: &'static [VideoKind],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Group {
    Cut,
    Captions,
    Text,
    Sound,
    Picture,
    Motion,
    Shape,
    Make,
    Check,
}

#[derive(Debug)]
pub struct Input {
    pub id: &'static str,
    pub label: &'static str,
    pub kind: InputKind,
    /// Without it the action refuses to run. Every other input has a default or is worked out.
    pub required: bool,
}

#[derive(Debug)]
pub enum InputKind {
    Choice {
        /// Id and label.
        options: &'static [(&'static str, &'static str)],
        default: &'static str,
    },
    /// Timeline seconds or a length. `None`: worked out from the project.
    Seconds {
        min: f64,
        max: f64,
        default: Option<f64>,
    },
    Number {
        min: f64,
        max: f64,
        default: f64,
    },
    /// `None`: worked out, for example the best hook line.
    Text {
        default: Option<&'static str>,
    },
    /// An asset id or file name of the project, or a path.
    File {
        what: FileKind,
    },
    /// `#RRGGBB`. `None`: left as it is.
    Color {
        default: Option<Color>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FileKind {
    Picture,
    Video,
    Audio,
    /// A picture or a video.
    Any,
}

/// Input ids and their values as text. Unknown ids and bad values are refused with the valid ones.
pub type Inputs = BTreeMap<String, String>;

/// What the person is looking at.
pub struct Scene<'a> {
    pub ws: &'a Workspace,
    pub project: &'a Project,
    /// The project's `project.json`.
    pub file: &'a Path,
    /// The playhead, in timeline seconds.
    pub at: f64,
    /// Ids of the selected items.
    pub selection: &'a [String],
}

impl Scene<'_> {
    fn dir(&self) -> &Path {
        self.file.parent().unwrap_or(Path::new("."))
    }
}

/// A good next step. `text` and `detail` hold real numbers of this edit.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct Suggestion {
    pub action: &'static str,
    /// "Cut 6 pauses"
    pub text: String,
    /// "saves 9 s"; may be empty.
    pub detail: String,
    pub inputs: Inputs,
}

/// One action that typed words ask for.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct Match {
    pub action: &'static str,
    pub inputs: Inputs,
    /// "Cut pauses, tight"
    pub text: String,
}

/// What an action did.
#[derive(Clone, Debug)]
pub struct Done {
    pub project: Project,
    /// "Cut 6 pauses"
    pub title: String,
    /// What each step did, the one a viewer notices most first.
    pub parts: Vec<String>,
    /// "1:09 → 1:00"; may be empty.
    pub detail: String,
    /// Ids of new and changed items.
    pub changed: Vec<String>,
    /// Where to put the playhead to see it.
    pub look_at: Option<f64>,
    /// Things to check, in plain words.
    pub warnings: Vec<String>,
    /// Why steps of several were left out: what they ask for is there already.
    pub skipped: Vec<String>,
    /// The words of a new draft by file name, for [`Done::keep_words`].
    pub transcripts: Vec<(String, Transcript)>,
}

impl Done {
    /// Puts the words of a new draft in the project's folder. Call it once the project is saved: a
    /// try changes no file. Words of the edit before stay beside them, for Undo.
    pub fn keep_words(&self, dir: &Path) -> Result<()> {
        for (name, words) in &self.transcripts {
            let file = dir.join(name);
            match Transcript::load(&file) {
                Ok(old) if old == *words => continue,
                Ok(old) if old.asset != words.asset => {
                    old.save(&dir.join(format!("transcript-{}.json", old.asset)))?;
                }
                _ => {}
            }
            words.save(&file)?;
        }
        Ok(())
    }
}

/// The edit already is what the action would make it, so nothing changed. Travels inside
/// `anyhow::Error`; find it with `error.downcast_ref::<NothingToDo>()`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NothingToDo(pub String);

impl fmt::Display for NothingToDo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NothingToDo {}

fn nothing<T>(why: impl Into<String>) -> Result<T> {
    Err(NothingToDo(why.into()).into())
}

/// Every action that runs today, by group.
pub fn all() -> &'static [Action] {
    list::ACTIONS
}

pub fn find(id: &str) -> Option<&'static Action> {
    all().iter().find(|action| action.id == id)
}

/// Whether an action asks a site on the web for something. Every other one stays on this computer.
pub fn goes_online(action: &str) -> bool {
    action == "find_pictures"
}

/// A run in progress: the working copy and what to report about it.
struct Edit<'a> {
    scene: &'a Scene<'a>,
    values: Values<'a>,
    p: Project,
    changed: Vec<String>,
    look_at: Option<f64>,
    warnings: Vec<String>,
    /// The words of a new draft, which the project's folder does not have yet.
    transcripts: Vec<(String, Transcript)>,
    progress: &'a mut dyn FnMut(&str),
    stop: &'a Stop,
}

impl Edit<'_> {
    fn gate(&self) -> Result<()> {
        if self.stop.is_stopped() {
            bail!(CANCELLED);
        }
        Ok(())
    }

    /// Where the picture ends. Music that runs past it does not count.
    fn length(&self) -> f64 {
        length(&self.p)
    }

    /// The start and length of something `seconds` long added at `at`. At the very end, where the
    /// playhead is after watching, it starts early enough to be seen.
    fn time_for(&self, at: f64, seconds: f64) -> Result<(f64, f64)> {
        let end = self.length();
        if at > end + 0.05 {
            bail!(
                "{} is past the end of the video, which is {} long.",
                clock(at),
                clock(end)
            );
        }
        Ok(crate::ops::time_for(&self.p, at, seconds))
    }
}

/// Runs one action on a copy of the project. The caller saves [`Done::project`] as one undo step;
/// nothing here writes `project.json`. An edit without words may be listened to first, which can
/// take minutes and saves the transcript beside the project.
pub fn run(
    id: &str,
    inputs: &Inputs,
    scene: &Scene,
    progress: &mut dyn FnMut(&str),
    stop: &Stop,
) -> Result<Done> {
    run_after(Vec::new(), id, inputs, scene, progress, stop)
}

/// [`run`] on what an earlier step made, with the transcripts that came with it.
fn run_after(
    transcripts: Vec<(String, Transcript)>,
    id: &str,
    inputs: &Inputs,
    scene: &Scene,
    progress: &mut dyn FnMut(&str),
    stop: &Stop,
) -> Result<Done> {
    // "remove what=music" is what `remove_music` does.
    if let Some((id, inputs)) = added::own_action(id, inputs) {
        return run_after(transcripts, id, &inputs, scene, progress, stop);
    }
    let action = find(id).with_context(|| unknown(id))?;
    let mut edit = Edit {
        scene,
        values: Values::new(action, inputs)?,
        p: scene.project.clone(),
        changed: Vec::new(),
        look_at: None,
        warnings: Vec::new(),
        transcripts,
        progress,
        stop,
    };
    // A voice with captions is an edit too, also before there are pictures to it.
    if edit.p.duration() <= 0.0 {
        bail!("Add a video first; this edit is still empty.");
    }
    edit.gate()?;
    let title = match action.id {
        "cut_pauses" => cuts::pauses(&mut edit),
        "bring_back_pauses" => cuts::bring_back_pauses(&mut edit),
        "cut_retakes" => cuts::retakes(&mut edit),
        "cut_phrase" => cuts::phrase(&mut edit),
        "cut_part" => parts::cut(&mut edit),
        "make_shorter" => shorter::shorter(&mut edit),
        "slow_motion" => cuts::slow_motion(&mut edit),
        "speed_up" => cuts::speed_up(&mut edit),
        "speed_silence" => cuts::speed_silence(&mut edit),
        "cut_to_beat" => clips::cut_to_beat(&mut edit),
        "cut_faster" => clips::cut_faster(&mut edit),
        "beat_marks" => clips::beat_marks(&mut edit),
        "add_captions" => captions::add(&mut edit),
        "caption_style" => captions::style(&mut edit),
        "caption_size" => captions::size(&mut edit),
        "fix_word" => captions::fix_word(&mut edit),
        "remove_captions" => captions::remove(&mut edit),
        "add_hook" => text::hook(&mut edit),
        "add_title" => text::title(&mut edit),
        "change_text" => added::change(&mut edit),
        "add_sticker" => picture::sticker(&mut edit),
        "name_tag" => text::name_tag(&mut edit),
        "end_card" => text::end_card(&mut edit),
        "add_music" => sound::add_music(&mut edit),
        "remove_music" => sound::remove_music(&mut edit),
        "add_sounds" => sound::add_sounds(&mut edit),
        "voice_over" => voice::voice_over(&mut edit),
        "change_voice" => reading::change_voice(&mut edit),
        "say_instead" => reading::say_instead(&mut edit),
        "clean_voice" => voice::clean(&mut edit),
        "voice_effect" => voice::effect(&mut edit),
        "volume" => voice::volume(&mut edit),
        "mute" => voice::mute(&mut edit),
        "clip_sound" => clips::own_sound(&mut edit),
        "save_sound" => voice::save(&mut edit),
        "picture_here" => picture::here(&mut edit),
        "add_broll" => picture::broll(&mut edit),
        "find_pictures" => pictures::find(&mut edit),
        "hide_text" => picture::hide_text(&mut edit),
        "hide_this" => picture::hide(&mut edit),
        "blur_background" => background::blur(&mut edit),
        "remove_background" => background::remove(&mut edit),
        "background" => background::own(&mut edit),
        "cinematic" => picture::cinematic(&mut edit),
        "apply_style" => picture::apply_style(&mut edit),
        "filter" => colors::filter(&mut edit),
        "colors" => colors::change(&mut edit),
        "smooth_skin" => colors::smooth_skin(&mut edit),
        "effect" => colors::effect(&mut edit),
        "resize" => chosen::resize(&mut edit),
        "effect_strength" => chosen::effect_strength(&mut edit),
        "keep_moving" => chosen::keep_moving(&mut edit),
        "mirror" => frame::mirror(&mut edit),
        "crop_to" => frame::crop(&mut edit),
        "corner_picture" => frame::corner(&mut edit),
        "side_by_side" => frame::side_by_side(&mut edit),
        "punch_ins" => picture::punch_ins(&mut edit),
        "transition" => clips::transition(&mut edit),
        "freeze" => clips::freeze(&mut edit),
        "reverse" => clips::reverse(&mut edit),
        "speed_ramp" => clips::ramp(&mut edit),
        "steady" => clips::steady(&mut edit),
        "follow_me" => clips::follow(&mut edit),
        "switch_camera" => cameras::switch(&mut edit),
        "change_shape" => picture::change_shape(&mut edit),
        "fill_frame" => frame::fill_frame(&mut edit),
        "fill_sides" => frame::fill_sides(&mut edit),
        "remove" => added::remove(&mut edit),
        "move" => added::shift(&mut edit),
        "start_over" => list::start_over(&mut edit),
        "check_video" => list::check_video(&mut edit),
        other => unreachable!("action {other} has no code"),
    }?;
    edit.gate()?;
    // Whatever was asked for, nobody finds out from the video that a caption no longer shows.
    fn shown(p: &Project) -> impl Iterator<Item = &Track> {
        p.tracks
            .iter()
            .filter(|track| track.kind != TrackKind::Audio)
    }
    let was = scene.project;
    let changed = edit.p.canvas != was.canvas
        || edit.p.captions != was.captions
        || !shown(&edit.p).eq(shown(was));
    if changed && edit.p.captions.mode != CaptionMode::Off {
        let mut graphics = edit.graphics();
        let hidden = list::hidden_captions(&mut graphics, &edit.p);
        if hidden.len() > list::hidden_captions(&mut graphics, was).len() {
            edit.warnings.extend(list::no_room(&hidden));
        }
    }
    let Edit {
        mut p,
        mut changed,
        look_at,
        warnings,
        transcripts,
        ..
    } = edit;
    p.normalize();
    crate::recipes::retime(&mut p);
    p.validate()
        .with_context(|| format!("{} would leave the project invalid", action.name))?;
    changed.retain(|id| p.item(id).is_some());
    changed.dedup();
    let end = length(&p);
    let detail = match title.1 {
        Some(detail) => detail,
        None => length_change(length(scene.project), end),
    };
    Ok(Done {
        parts: vec![title.0.clone()],
        title: title.0,
        detail,
        changed,
        look_at: look_at.map(|t| t.clamp(0.0, (end - 0.05).max(0.0))),
        warnings,
        skipped: Vec::new(),
        transcripts,
        project: p,
    })
}

/// What an action reports: its title, and its detail when that is not the change in length.
type Report = (String, Option<String>);

/// Runs `steps` in order as one change. A step with nothing left to do is skipped and named in
/// [`Done::skipped`]; any other error, or nothing at all to do, changes nothing.
pub fn run_all(
    steps: &[Match],
    scene: &Scene,
    progress: &mut dyn FnMut(&str),
    stop: &Stop,
) -> Result<Done> {
    let mut merged: Option<Done> = None;
    let mut skipped = Vec::new();
    let mut parts = Vec::new();
    for step in steps {
        let before = merged.as_ref().map_or(scene.project, |done| &done.project);
        let now = Scene {
            project: before,
            at: scene.at.min(before.duration()),
            ..*scene
        };
        let words = (merged.as_ref()).map_or_else(Vec::new, |done| done.transcripts.clone());
        let done = match run_after(words, step.action, &step.inputs, &now, progress, stop) {
            Ok(done) => done,
            Err(error) if error.is::<NothingToDo>() && steps.len() > 1 => {
                skipped.push(error.to_string());
                continue;
            }
            Err(error) => return Err(error),
        };
        parts.push((notice(step.action), done.title.clone()));
        merged = Some(match merged {
            None => done,
            Some(first) => Done {
                title: format!("{}. {}", first.title, done.title),
                parts: Vec::new(),
                detail: String::new(),
                changed: first
                    .changed
                    .into_iter()
                    .chain(done.changed)
                    .filter(|id| done.project.item(id).is_some())
                    .collect(),
                look_at: done.look_at.or(first.look_at),
                warnings: first.warnings.into_iter().chain(done.warnings).collect(),
                skipped: Vec::new(),
                transcripts: done.transcripts,
                project: done.project,
            },
        });
    }
    let Some(mut done) = merged else {
        return nothing(match skipped.as_slice() {
            [] => "There is nothing to do.".to_string(),
            all => all.join(" "),
        });
    };
    if steps.len() > 1 {
        done.detail = length_change(length(scene.project), length(&done.project));
    }
    done.skipped = skipped;
    parts.sort_by_key(|(notice, _)| *notice);
    done.parts = parts.into_iter().map(|(_, title)| title).collect();
    Ok(done)
}

/// How soon a viewer notices what an action does: 0 for a cut.
fn notice(action: &str) -> u8 {
    match find(action).map_or(Group::Check, |action| action.group) {
        Group::Cut => 0,
        Group::Shape | Group::Make => 1,
        Group::Picture => 2,
        Group::Motion => 3,
        Group::Captions => 4,
        Group::Text => 5,
        Group::Sound => 6,
        Group::Check => 7,
    }
}

fn unknown(id: &str) -> String {
    format!(
        "There is no action {id:?}. Use one of: {}.",
        all()
            .iter()
            .map(|action| action.id)
            .collect::<Vec<_>>()
            .join(", ")
    )
}

/// Where the picture ends.
fn length(p: &Project) -> f64 {
    p.picture_end()
}

/// "1:09"
pub(crate) fn clock(t: f64) -> String {
    let t = t.max(0.0).round() as u64;
    format!("{}:{:02}", t / 60, t % 60)
}

/// "9 s", "0.6 s"
fn seconds(t: f64) -> String {
    if t < 9.95 && (t - t.round()).abs() >= 0.05 {
        format!("{t:.1} s")
    } else {
        format!("{:.0} s", t.max(0.0))
    }
}

fn length_change(before: f64, after: f64) -> String {
    let (a, b) = (clock(before), clock(after));
    if (before - after).abs() < 0.05 {
        String::new()
    } else if a != b {
        format!("{a} → {b}")
    } else if after < before {
        format!("{} shorter", seconds(before - after))
    } else {
        format!("{} longer", seconds(after - before))
    }
}

/// "“some words…”", at most `max` characters of them.
fn quote(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= max {
        return format!("“{text}”");
    }
    let mut short = String::new();
    for word in text.split_whitespace() {
        if short.chars().count() + word.chars().count() + 1 > max {
            break;
        }
        if !short.is_empty() {
            short.push(' ');
        }
        short.push_str(word);
    }
    format!("“{}…”", short.trim_end_matches(['.', ',']))
}
