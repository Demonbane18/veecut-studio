//! Clip tools that make a new file (freeze, reverse, ramp, steady, sound, follow), and beats.

use std::io::{IsTerminal, Write as _};
use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use clap::{Args, Subcommand};
use serde_json::{Value, json};
use veecut_engine::derive::{self, Curve, Job, Made, Strength};
use veecut_engine::generate::Stop;
use veecut_engine::project::{AssetKind, AssetRole, Project, TrackKind};

use crate::commands::{Ctx, Out, ProjectArg, apply_computed_ops, project_error};

#[derive(Args)]
pub struct Which {
    /// The clip's id. Default: the main-track clip at --at.
    pub item: Option<String>,
    /// Timeline second.
    #[arg(long, value_name = "SECONDS")]
    pub at: Option<f64>,
}

#[derive(Args)]
pub struct ClipArgs {
    #[command(subcommand)]
    pub command: ClipCommand,
    #[command(flatten)]
    pub project: ProjectArg,
}

#[derive(Subcommand)]
pub enum ClipCommand {
    /// Hold the frame at --at for a while.
    Freeze {
        #[command(flatten)]
        which: Which,
        /// How long to hold it.
        #[arg(long, default_value_t = 2.0)]
        seconds: f64,
    },
    /// Play a clip backwards, or forwards again.
    Reverse {
        #[command(flatten)]
        which: Which,
        /// Play its sound backwards too. Without this it is silent.
        #[arg(long)]
        sound: bool,
    },
    /// Speed a clip up and down along a curve.
    Ramp {
        #[command(flatten)]
        which: Which,
        /// fast-in, fast-out, slow-middle, fast-middle or pulse; none takes a ramp off.
        #[arg(long)]
        curve: String,
        /// light, medium or strong.
        #[arg(long, default_value = "medium")]
        strength: Strength,
        /// Leave the clip's sound out.
        #[arg(long)]
        mute: bool,
    },
    /// Take the shake out of a clip.
    Steady {
        #[command(flatten)]
        which: Which,
        /// light, medium or strong; none goes back to how it was filmed.
        #[arg(long, default_value = "medium")]
        strength: String,
    },
    /// Put a clip's sound on its own track.
    Sound {
        #[command(flatten)]
        which: Which,
    },
    /// Aim the crop at the person or the action, for example wide footage in a vertical video.
    Follow {
        #[command(flatten)]
        which: Which,
    },
}

#[derive(Args)]
pub struct BeatsArgs {
    /// A song or video: a file, or an asset id of the project. Default: the project's music.
    pub file: Option<String>,
    /// Move the cuts between two timeline seconds, for example 0-20, to the nearest beat.
    #[arg(long, value_name = "FROM-TO", num_args = 0..=1, default_missing_value = "all")]
    pub snap: Option<String>,
    /// Mark the beats on the timeline.
    #[arg(long, value_name = "FROM-TO", num_args = 0..=1, default_missing_value = "all")]
    pub mark: Option<String>,
    #[command(flatten)]
    pub project: ProjectArg,
}

/// Lets Ctrl-C end the work without leaving half a file.
fn stoppable() -> Stop {
    let stop = Stop::default();
    let signal = stop.clone();
    // Without a handler Ctrl-C still ends the command.
    let _ = ctrlc::set_handler(move || signal.stop());
    stop
}

fn none(name: &str) -> bool {
    matches!(name, "none" | "off")
}

impl Ctx {
    pub fn clip(&self, args: ClipArgs) -> Result<Out> {
        let (dir, base) = self.writable_project(&args.project)?;
        let stop = stoppable();
        let mut shown = 0;
        let live = std::io::stderr().is_terminal();
        let mut progress = |done: f64| {
            let percent = (done * 100.0) as u32;
            if live && percent != shown {
                shown = percent;
                let _ = write!(std::io::stderr(), "\r  {percent}%  ");
            }
        };
        let mut job = Job {
            ws: &self.ws,
            dir: &dir,
            stop: &stop,
            progress: &mut progress,
        };
        let item = |which: &Which| -> Result<String> {
            match (&which.item, which.at) {
                (Some(item), _) => Ok(item.clone()),
                (None, Some(at)) => derive::clip_at(&base, at).map(str::to_owned),
                (None, None) => bail!("name a clip, or give --at SECONDS for the one playing then"),
            }
        };
        let made = match args.command {
            ClipCommand::Freeze { which, seconds } => {
                let at = which.at.context("--at says which frame to hold")?;
                derive::freeze(&mut job, &base, &item(&which)?, at, seconds)
            }
            ClipCommand::Reverse { which, sound } => {
                derive::reverse(&mut job, &base, &item(&which)?, sound)
            }
            ClipCommand::Ramp {
                which,
                curve,
                strength,
                mute,
            } => {
                let curve = if none(&curve) {
                    None
                } else {
                    Some(curve.parse::<Curve>()?)
                };
                derive::ramp(&mut job, &base, &item(&which)?, curve, strength, mute)
            }
            ClipCommand::Steady { which, strength } => {
                let strength = if none(&strength) {
                    None
                } else {
                    Some(strength.parse()?)
                };
                derive::steady(&mut job, &base, &item(&which)?, strength)
            }
            ClipCommand::Sound { which } => derive::sound(&mut job, &base, &item(&which)?),
            ClipCommand::Follow { which } => derive::follow(&mut job, &base, &item(&which)?),
        };
        if live {
            let _ = write!(std::io::stderr(), "\r        \r");
        }
        self.keep(&dir, &base, made?, json!({}))
    }

    /// Saves what a tool made as one undo step.
    fn keep(&self, dir: &Path, base: &Project, made: Made, mut json: Value) -> Result<Out> {
        let ops = derive::changes(base, &made.project);
        self.ws
            .edit_project(dir, |current| apply_computed_ops(dir, base, current, &ops))
            .map_err(project_error)?;
        let mut text = format!("{}.", made.said);
        if !made.items.is_empty() {
            text += &format!("\nClips: {}", made.items.join(", "));
        }
        json["said"] = json!(made.said);
        json["items"] = json!(made.items);
        if made.moved != derive::TimeMap::default() {
            json["moved"] = json!(made.moved);
        }
        Ok(Out::new(text, json))
    }

    pub fn beats(&self, args: BeatsArgs) -> Result<Out> {
        // A song needs no project; its place on the timeline does.
        let edits = args.snap.is_some() || args.mark.is_some();
        let project = match self.writable_project(&args.project) {
            Ok(found) => Some(found),
            Err(error) if edits || args.file.is_none() => return Err(error),
            Err(_) => None,
        };
        let asset = project.as_ref().and_then(|(dir, p)| match &args.file {
            Some(name) => p.asset(name).or_else(|| {
                let file = self.input(Path::new(name)).ok()?.canonicalize().ok()?;
                p.assets
                    .iter()
                    .find(|a| p.asset_path(dir, a).canonicalize().is_ok_and(|f| f == file))
            }),
            None => music(p),
        });
        let file = match (&args.file, asset, &project) {
            (_, Some(asset), Some((dir, p))) => p.asset_path(dir, asset),
            (Some(name), ..) => self.input(Path::new(name))?,
            _ => bail!("this edit has no music; name a song"),
        };
        let beats = derive::beats(&self.ws, &file)?;
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        let mut json = json!({
            "file": name, "tempo": beats.tempo, "beats": beats.beats, "downbeats": beats.downbeats,
        });
        if !edits {
            let text = match beats.beats.first() {
                Some(first) => format!(
                    "{name}: {:.0} beats a minute, {} beats from {first:.2} s",
                    beats.tempo,
                    beats.beats.len()
                ),
                None => format!("{name} has no steady beat"),
            };
            return Ok(Out::new(text, json));
        }
        let (dir, base) = project.context("no project")?;
        let asset = asset_id(&base, &dir, &file).with_context(|| {
            format!("{name} is not in this edit; `veecut add` it and put it on a track first")
        })?;
        let on_timeline = derive::on_timeline(&base, &asset, &beats);
        let range = |text: &str| -> Result<(f64, f64)> {
            if text == "all" {
                return Ok((0.0, base.duration()));
            }
            let both = text
                .split_once('-')
                .and_then(|(a, b)| Some((a.trim().parse().ok()?, b.trim().parse().ok()?)));
            both.filter(|(a, b)| a < b)
                .ok_or_else(|| anyhow!("{text:?} is no range; write it like 0-20"))
        };
        let mut done: Option<Made> = None;
        if let Some(text) = &args.snap {
            let (made, count) = derive::snap(&base, &dir, &on_timeline, range(text)?)?;
            json["snapped"] = json!(count);
            done = Some(made);
        }
        if let Some(text) = &args.mark {
            let from = done.as_ref().map_or(&base, |made| &made.project);
            let mut made = derive::mark_beats(from, &on_timeline, range(text)?)?;
            if let Some(before) = done {
                made.said = format!("{}. {}", before.said, made.said);
                made.items = before.items;
            }
            done = Some(made);
        }
        self.keep(&dir, &base, done.context("nothing to do")?, json)
    }
}

/// The first music on the timeline, else the first in the project.
fn music(p: &Project) -> Option<&veecut_engine::project::Asset> {
    let playing = p
        .tracks
        .iter()
        .filter(|t| t.kind == TrackKind::Audio)
        .flat_map(|t| &t.items)
        .filter_map(|item| p.asset(&item.clip()?.asset))
        .find(|a| a.role == AssetRole::Music);
    playing.or_else(|| {
        p.assets
            .iter()
            .find(|a| a.kind == AssetKind::Audio && a.role == AssetRole::Music)
    })
}

fn asset_id(p: &Project, dir: &Path, file: &Path) -> Option<String> {
    let file = file.canonicalize().ok()?;
    // The one that plays, when a file is in the project twice.
    let same = |a: &&veecut_engine::project::Asset| {
        p.asset_path(dir, a).canonicalize().is_ok_and(|f| f == file)
    };
    let plays = |a: &&veecut_engine::project::Asset| {
        p.tracks
            .iter()
            .flat_map(|t| &t.items)
            .any(|i| i.clip().is_some_and(|c| c.asset == a.id))
    };
    p.assets
        .iter()
        .filter(same)
        .find(plays)
        .map(|a| a.id.clone())
}
