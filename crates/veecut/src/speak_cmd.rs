//! Voice-overs from typed words: `veecut voices` and `veecut say`.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, ensure};
use clap::Args;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;
use veecut_engine::agent::{AGENT_RUN_ENV, started_by_veecut};
use veecut_engine::config::Config;
use veecut_engine::speak::{self, Engine, NeedsCredits, NeedsDownload, Speak, State, Voice};
use veecut_engine::workspace::read_words;

use crate::commands::{
    Ctx, Out, ProjectArg, in_agent_run, project_error, refuse_in_agent_run, rel,
};
use crate::generate_cmd::{check_agent_may_spend, confirm_here};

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
    /// The name of a voice, for one of Higgsfield `higgsfield:NAME`, which costs credits. Default:
    /// the best free one for the language of the text.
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
    /// The Higgsfield credits the person agreed to. Leave it out to get the price: without it a
    /// voice that costs some reads nothing.
    #[arg(skip)]
    #[serde(default)]
    pub credits: Option<f64>,
    /// Only say what a voice of Higgsfield costs for this. Higgsfield gets the text for that.
    #[arg(long)]
    #[serde(skip)]
    #[schemars(skip)]
    pub cost: bool,
    /// Agree to the Higgsfield credits it costs without being asked in the terminal.
    #[arg(long)]
    #[serde(skip)]
    #[schemars(skip)]
    pub yes: bool,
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
    // The other voices are worth a list without an answer from Higgsfield.
    let asked = speak::refresh_voices();
    let mut out = list(&speak::voices());
    if let Err(error) = asked {
        let _ = write!(
            out.text,
            "\nHiggsfield did not say which voices it has now: {error:#}"
        );
    }
    Ok(out)
}

fn list(voices: &[Voice]) -> Out {
    let mut text = String::new();
    let mut waiting: Vec<(Engine, &str, usize)> = Vec::new();
    let mut last = None;
    let theirs = |voice: &&Voice| voice.engine == Engine::Higgsfield;
    for voice in voices.iter().filter(|voice| !theirs(voice)) {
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
                _ if !voice.engine.is_free() => {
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
    // There are a hundred and more, and nothing is known of them but their names.
    let names: Vec<&str> = (voices.iter().filter(theirs))
        .map(|voice| voice.name.as_str())
        .collect();
    let _ = match names.is_empty() {
        true => write!(
            text,
            "\nMore with Higgsfield, for credits: `veecut connect higgsfield`."
        ),
        false => write!(
            text,
            "\nHiggsfield, every language here, for credits (it gets your script, and there is no sample). Say `--voice higgsfield:{}`; `--cost` tells the price.\n  {}",
            names[0],
            names.join(", ")
        ),
    };
    let own: Vec<&Voice> = voices.iter().filter(|voice| !theirs(voice)).collect();
    Out::new(
        text.trim_end(),
        json!({ "voices": own, "higgsfield": names }),
    )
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
    if let Some(needs) = error.downcast_ref::<NeedsCredits>() {
        return anyhow!(
            "{needs}: a request never does that. `veecut say \"…\" --voice higgsfield:NAME` asks you first."
        );
    }
    match error.downcast_ref::<NeedsDownload>() {
        Some(needs) if started_by_veecut() => only_the_person(needs),
        Some(needs) => anyhow!("{needs}. If that is fine, run it again with --download."),
        None => error,
    }
}

/// For an agent, who has to agree to a download or a price.
pub fn ask_the_person(error: anyhow::Error) -> anyhow::Error {
    if let Some(needs) = error.downcast_ref::<NeedsCredits>() {
        let may = Config::load().is_ok_and(|config| config.higgsfield.agents_may_spend);
        return match may {
            true => anyhow!(
                "{needs}. Tell the person the price and ask; when they say yes, call `say` (or `edit` with the script) again with credits={}.",
                needs.credits
            ),
            false => anyhow!(
                "{needs}, and agents may not spend credits here. Tell the person the price: they can have it read in Studio's Audio > AI voice, or with `veecut say` in their own terminal. Or use a free voice."
            ),
        };
    }
    match error.downcast_ref::<NeedsDownload>() {
        Some(needs) if started_by_veecut() => only_the_person(needs),
        Some(needs) => anyhow!(
            "{needs}. Nothing was downloaded. Tell the person the size and ask; when they say yes, call this again with download=true."
        ),
        None => error,
    }
}

/// Has a person agree to what a voice of Higgsfield costs, before anything is read. Every other
/// voice, and words it read before, go on without a question.
pub fn agree_to_price(request: &mut Speak, yes: bool) -> Result<()> {
    let Some(credits) = speak::price(request, &Default::default())? else {
        return Ok(());
    };
    if in_agent_run() {
        check_agent_may_spend(&Config::load()?)?;
    }
    ensure!(confirm_here(credits, yes)?, "Cancelled. Nothing was spent.");
    request.credits = Some(credits);
    Ok(())
}

impl Ctx {
    /// `veecut say`: the price first, when there is one.
    pub fn say_command(&self, mut args: SayArgs, progress: &mut dyn FnMut(&str)) -> Result<Out> {
        let mut request = self.speak(&args)?;
        if args.cost {
            let credits = speak::price(&request, &Default::default())?;
            let text = match credits {
                Some(credits) => format!("{credits} Higgsfield credits. Nothing was made."),
                None => "It costs no credits. Nothing was made.".into(),
            };
            let credits = credits.unwrap_or(0.0);
            return Ok(Out::new(
                text,
                json!({ "status": "quoted", "credits": credits }),
            ));
        }
        agree_to_price(&mut request, args.yes)?;
        args.credits = request.credits;
        self.say(args, progress)
    }

    fn speak(&self, args: &SayArgs) -> Result<Speak> {
        Ok(Speak {
            voice: args.voice.clone(),
            speed: args.speed.unwrap_or(1.0),
            download: args.download,
            credits: args.credits,
            ..Speak::new(self.text_or_file(args.text.clone())?)
        })
    }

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
        let request = self.speak(&args)?;
        let spoken = speak::speak(&request, progress, &Default::default())?;
        let mut data = json!({
            "voice": spoken.voice.name,
            "seconds": spoken.seconds,
            "review": spoken.review,
        });
        if let Some(credits) = args.credits {
            data["credits"] = json!(credits);
        }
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
