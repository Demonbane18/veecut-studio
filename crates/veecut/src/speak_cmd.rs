//! Voice-overs from typed words: `veecut voices` and `veecut say`.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, ensure};
use clap::Args;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;
use veecut_engine::agent::{AGENT_RUN_ENV, started_by_veecut};
use veecut_engine::speak::{self, Engine, NeedsDownload, Speak, State, Voice};
use veecut_engine::workspace::read_words;

use crate::commands::{Ctx, Out, ProjectArg, project_error, refuse_in_agent_run, rel};

#[derive(Args, Default)]
pub struct VoicesArgs {
    /// Add your own voice as "My voice", from a recording of you reading aloud for ten seconds to
    /// a minute. It stays on this computer. Needs --consent.
    #[arg(long, value_name = "FILE", requires = "consent")]
    my_voice: Option<PathBuf>,
    /// The voice in the recording is your own.
    #[arg(long, requires = "my_voice")]
    consent: bool,
    /// Delete the recording of your voice and everything said with it.
    #[arg(long, conflicts_with = "my_voice")]
    forget_my_voice: bool,
}

#[derive(Args, Deserialize, JsonSchema, Default)]
pub struct SayArgs {
    /// What to say, in any language the voice speaks, or a path to a text file (inside the
    /// workspace for agents). An empty line makes a longer pause.
    pub text: String,
    /// The name of a voice. Default: the best one for the language of the text.
    #[arg(long)]
    #[serde(default)]
    pub voice: Option<String>,
    /// The pace, from 0.5 to 2. Default: 1, the voice's own.
    #[arg(long)]
    #[serde(default)]
    pub speed: Option<f64>,
    /// Where it starts on the timeline, in seconds. Default: after the last voice-over.
    #[arg(long, allow_hyphen_values = true)]
    #[serde(default)]
    pub at: Option<f64>,
    /// Add captions that follow the words, in the project's caption style.
    #[arg(long)]
    #[serde(default)]
    pub captions: bool,
    /// The person said yes to the download this voice needs. Ask them first: the size is in the
    /// error you get without it, and in `voices`.
    #[arg(long)]
    #[serde(default)]
    pub download: bool,
    /// Save a WAV file here instead of adding the voice-over to a project.
    #[arg(long, conflicts_with_all = ["at", "captions"])]
    #[serde(skip)]
    #[schemars(skip)]
    pub out: Option<PathBuf>,
    #[command(flatten)]
    #[serde(flatten)]
    pub project: ProjectArg,
}

/// `veecut voices`: works outside a workspace too, where only its keys are missing.
pub fn voices(workspace: Option<&Path>, args: VoicesArgs) -> Result<Out> {
    if args.forget_my_voice || args.my_voice.is_some() {
        refuse_in_agent_run(
            "voices --my-voice",
            std::env::var_os(AGENT_RUN_ENV).as_deref(),
        )?;
    }
    if args.forget_my_voice {
        speak::remove_my_voice()?;
        return Ok(Out::new(
            "Your voice and everything said with it is deleted.",
            json!({ "forgotten": true }),
        ));
    }
    if let Some(recording) = &args.my_voice {
        speak::save_my_voice(recording, args.consent)?;
        return Ok(Out::new(
            "Saved on this computer. Use it with `veecut say \"…\" --voice \"My voice\"`.",
            json!({ "voice": "My voice" }),
        ));
    }
    // Reads the keys in its .env.
    let _ = Ctx::open(workspace);
    Ok(list(&speak::voices()))
}

fn list(voices: &[Voice]) -> Out {
    let mut text = String::new();
    let mut waiting: Vec<(Engine, &str, usize)> = Vec::new();
    let mut last = None;
    for voice in voices {
        if let State::NeedsKey { name } = voice.state {
            match waiting.iter_mut().find(|w| w.0 == voice.engine) {
                Some(entry) => entry.2 += 1,
                None => waiting.push((voice.engine, name, 1)),
            }
            continue;
        }
        if last != Some(voice.engine) {
            let state = match voice.state {
                State::Download { bytes } => {
                    format!("one download of {}, then offline", speak::size(bytes))
                }
                _ if voice.engine.key().is_some() => {
                    "with your key; gets your script and may charge you".into()
                }
                _ => "ready, offline".into(),
            };
            let gap = if last.is_some() { "\n" } else { "" };
            let _ = writeln!(text, "{gap}{} ({state})", voice.languages.join(", "));
            last = Some(voice.engine);
        }
        let _ = writeln!(text, "  {:<14}{}", voice.name, voice.about);
        if let Some(credit) = voice.credit.filter(|_| last_of(voices, voice)) {
            let _ = writeln!(text, "  {credit}");
        }
    }
    for (engine, key, count) in waiting {
        let _ = write!(
            text,
            "\n{count} more from {engine:?} with your own key: put {key}=… in the .env file of your workspace. It gets your script and may charge you."
        );
    }
    Out::new(text.trim_end(), json!({ "voices": voices }))
}

fn last_of(voices: &[Voice], voice: &Voice) -> bool {
    voices.iter().rfind(|v| v.engine == voice.engine) == Some(voice)
}

/// For an agent that VeeCut started: it runs without anybody it could ask, so its own word does
/// not start a download.
fn only_the_person(needs: &NeedsDownload) -> anyhow::Error {
    anyhow!(
        "{needs}. Nothing was downloaded, and you cannot agree to it for the person. Tell them the size: they can make a voice-over with this voice in Studio, or run `veecut say` with --download in their own terminal. After that it works for you too."
    )
}

/// On the command line, how to agree to a download.
pub fn ask_first(error: anyhow::Error) -> anyhow::Error {
    match error.downcast_ref::<NeedsDownload>() {
        Some(needs) if started_by_veecut() => only_the_person(needs),
        Some(needs) => anyhow!("{needs}. If that is fine, run it again with --download."),
        None => error,
    }
}

/// For an agent, who has to agree to a download.
pub fn ask_the_person(error: anyhow::Error) -> anyhow::Error {
    match error.downcast_ref::<NeedsDownload>() {
        Some(needs) if started_by_veecut() => only_the_person(needs),
        Some(needs) => anyhow!(
            "{needs}. Nothing was downloaded. Tell the person the size and ask; when they say yes, call this again with download=true."
        ),
        None => error,
    }
}

impl Ctx {
    pub fn say(&self, args: SayArgs, progress: &mut dyn FnMut(&str)) -> Result<Out> {
        // A project or a file that cannot take the voice-over is found out before it is made.
        let place = args.out.as_deref().map(|out| self.named_wav(out));
        let place = place.transpose()?;
        let dir = match place {
            Some(_) => None,
            None => Some(self.writable_project(&args.project)?.0),
        };
        ensure!(
            args.at.is_none_or(|at| at.is_finite() && at >= 0.0),
            "--at is a time on the timeline, 0 or later"
        );
        let request = Speak {
            voice: args.voice,
            speed: args.speed.unwrap_or(1.0),
            download: args.download,
            ..Speak::new(self.text_or_file(args.text)?)
        };
        let spoken = speak::speak(&request, progress, &Default::default())?;
        let mut data = json!({
            "voice": spoken.voice.name,
            "seconds": spoken.seconds,
            "review": spoken.review,
        });
        let mut text = match (dir, place) {
            (Some(dir), _) => {
                let (clip, start) = self
                    .ws
                    .edit_project(&dir, |project| {
                        let clip = speak::add_voice_over(
                            &self.ws,
                            project,
                            &dir,
                            &spoken,
                            args.at,
                            args.captions,
                        )?;
                        let start = project
                            .tracks
                            .iter()
                            .flat_map(|track| &track.items)
                            .find(|item| item.id == clip)
                            .context("the voice-over is not on the timeline")?
                            .start;
                        Ok((clip, start))
                    })
                    .map_err(project_error)?;
                data["clip"] = json!(clip);
                data["start"] = json!(start);
                format!(
                    "{} speaks from {start:.1} to {:.1} s ({clip}){}. Undo with `veecut undo`.",
                    spoken.voice.name,
                    start + spoken.seconds,
                    if args.captions { ", with captions" } else { "" }
                )
            }
            (None, Some(out)) => {
                std::fs::copy(&spoken.wav, &out)
                    .with_context(|| format!("saving {}", out.display()))?;
                data["file"] = json!(rel(&self.ws, &out));
                format!(
                    "{} speaks for {:.1} s in {}",
                    spoken.voice.name,
                    spoken.seconds,
                    rel(&self.ws, &out)
                )
            }
            (None, None) => unreachable!("without --out there is a project"),
        };
        for line in &spoken.review {
            let _ = write!(
                text,
                "\nListen to \"{line}\". VeeCut heard other words there."
            );
        }
        if let Some(credit) = spoken.voice.credit {
            let _ = write!(text, "\n{credit}.");
        }
        Ok(Out::new(text, data))
    }

    /// Text given as such or as the name of a text file.
    pub(crate) fn text_or_file(&self, text: String) -> Result<String> {
        if !Path::new(&text).is_file() {
            // A shell passes "Line one\nLine two" with a literal backslash-n.
            return Ok(if text.contains('\n') {
                text
            } else {
                text.replace("\\n", "\n")
            });
        }
        self.ws.check_words(Path::new(&text))?;
        read_words(Path::new(&text))
    }
}
