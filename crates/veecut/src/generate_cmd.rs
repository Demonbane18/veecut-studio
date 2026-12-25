//! Higgsfield generation: quote first, accept the price, then import the downloaded result.

use std::collections::BTreeMap;
use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand};
use serde_json::json;
use veecut_engine::config::{self, Config};
use veecut_engine::generate::{self, Higgsfield, Media, Outcome, Stop};
use veecut_engine::project::Project;
use veecut_engine::workspace::Workspace;

use crate::commands::{Ctx, Out, ProjectArg, in_agent_run, project_error, rel};

const WAIT: Duration = Duration::from_secs(120);

#[derive(Args)]
#[command(
    args_conflicts_with_subcommands = true,
    subcommand_negates_reqs = true,
    subcommand_precedence_over_arg = true
)]
pub struct GenerateArgs {
    #[command(subcommand)]
    pub command: Option<GenerateCommand>,
    /// What to make with VeeCut's usual model, or the ID of a model.
    #[arg(value_name = "picture|video|song|sound|MODEL", required = true)]
    pub model: Option<String>,
    /// Describe what to make.
    #[arg(long, required = true)]
    pub prompt: Option<String>,
    /// Start from a local picture or video. Higgsfield uploads this file, even with --cost.
    #[arg(long, value_name = "PATH")]
    pub image: Option<PathBuf>,
    /// Model parameter; repeat for more parameters.
    #[arg(long = "param", value_name = "NAME=VALUE", value_parser = parse_param)]
    pub params: Vec<(String, String)>,
    /// Quote only; spends no credits and needs no workspace.
    #[arg(long)]
    pub cost: bool,
    /// Accept the quoted credit cost without a terminal prompt.
    #[arg(long)]
    pub yes: bool,
    /// Also put it in the edit: a picture or video on B-roll at --at or the end, a song under the
    /// whole edit, a sound at --at or the start.
    #[arg(long)]
    pub add: bool,
    /// Where it starts, in seconds; requires --add.
    #[arg(long, requires = "add", value_parser = parse_time)]
    pub at: Option<f64>,
}

#[derive(Subcommand)]
pub enum GenerateCommand {
    /// List available models. Without a filter, lists all of them.
    Models {
        #[arg(long)]
        video: bool,
        #[arg(long, conflicts_with = "video")]
        image: bool,
        /// Songs, sounds and voices.
        #[arg(long, conflicts_with_all = ["video", "image"])]
        audio: bool,
    },
    /// Resume a recorded job; downloading and importing do not create another paid job.
    Wait {
        job_id: String,
        /// Also put it in the edit, as `generate --add` does.
        #[arg(long)]
        add: bool,
        #[arg(long, requires = "add", value_parser = parse_time)]
        at: Option<f64>,
    },
    /// List this workspace's pending and finished jobs, newest first.
    Jobs {
        /// Resolve an uncertain job creation by choosing a matching job in a terminal.
        #[arg(long)]
        reconcile: bool,
    },
}

fn parse_param(value: &str) -> std::result::Result<(String, String), String> {
    let (name, value) = value
        .split_once('=')
        .ok_or_else(|| "use --param NAME=VALUE".to_string())?;
    if name.is_empty() || value.is_empty() {
        return Err("use --param NAME=VALUE with a nonempty name and value".into());
    }
    Ok((name.to_string(), value.to_string()))
}

fn parse_time(value: &str) -> std::result::Result<f64, String> {
    value
        .parse::<f64>()
        .ok()
        .filter(|time| time.is_finite() && *time >= 0.0 && *time < 86_400.0)
        .ok_or_else(|| "--at must be finite, nonnegative and less than 86400 seconds".into())
}

pub fn run(
    args: GenerateArgs,
    workspace: Option<&Path>,
    project: Option<&str>,
    progress: &mut dyn FnMut(&str),
) -> Result<Out> {
    match args.command {
        Some(GenerateCommand::Models {
            video,
            image,
            audio,
        }) => {
            let lists: &[Media] = match (video, image, audio) {
                (true, ..) => &[Media::Video],
                (_, true, _) => &[Media::Image],
                (.., true) => &[Media::Song],
                _ => &[Media::Video, Media::Image, Media::Song],
            };
            models(&higgsfield()?, lists)
        }
        Some(GenerateCommand::Jobs { reconcile }) => {
            let ctx = Ctx::open_project(workspace, project)?;
            let recovered = reconcile_creation(reconcile)?;
            let jobs = generate::jobs(&ctx.ws)?;
            let mut text = if jobs.is_empty() {
                "No Higgsfield jobs in this workspace.".into()
            } else {
                jobs.iter()
                    .map(|job| {
                        format!(
                            "{}  {}  {}  {} credits  {}",
                            job.job_id, job.status, job.model, job.credits, job.created_at
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            if !recovered.is_empty() {
                text = format!(
                    "Recovered Higgsfield jobs: {}\n{text}",
                    recovered.join(", ")
                );
            }
            Ok(Out::new(
                text,
                json!({ "jobs": jobs, "recovered": recovered }),
            ))
        }
        Some(GenerateCommand::Wait { job_id, add, at }) => {
            let ctx = Ctx::open_project(workspace, project)?;
            let jobs = generate::jobs(&ctx.ws)?;
            let record = jobs
                .iter()
                .find(|job| job.job_id == job_id)
                .context("no such Higgsfield job in this workspace; run `veecut generate jobs`")?;
            // Resume the original project, never whichever edit happens to be newest now.
            let selector = project.or(record.project.as_deref());
            let target = if selector.is_some() {
                select_project(&ctx, selector, true)?.map(|(dir, _)| dir)
            } else if add {
                select_project(&ctx, None, true)?.map(|(dir, _)| dir)
            } else {
                None
            };
            require_add_project(add, target.is_some())?;
            let outcome = generate::resume(
                &ctx.ws,
                &higgsfield()?,
                &job_id,
                WAIT,
                &stop_on_interrupt()?,
                progress,
            )?;
            finish(&ctx.ws, outcome, target.as_deref(), add, at)
        }
        None => create(args, workspace, project, progress),
    }
}

fn higgsfield() -> Result<Higgsfield> {
    if in_agent_run() {
        check_agent_may_use(&Config::load()?)?;
    }
    Higgsfield::find().context(
        "Higgsfield CLI not found. Install it yourself with `npm install -g @higgsfield/cli`, then run `veecut connect higgsfield`. VeeCut never runs installers.",
    )
}

fn reconcile_creation(interactive: bool) -> Result<Vec<String>> {
    if interactive && (!std::io::stdin().is_terminal() || !std::io::stderr().is_terminal()) {
        bail!(
            "Job recovery needs your confirmation in a terminal. Run `veecut generate jobs --reconcile` there; scripts cannot clear an uncertain creation."
        );
    }
    if !generate::has_pending_creation() {
        if interactive {
            eprintln!("No uncertain Higgsfield creation to recover.");
        }
        return Ok(Vec::new());
    }
    let hf = higgsfield()?;
    if !interactive {
        return generate::reconcile(&hf, None);
    }
    let mut output = std::io::stderr().lock();
    writeln!(
        output,
        "Higgsfield may have created a paid job before VeeCut could save its ID."
    )?;
    let Some(review) = generate::recovery_candidates(&hf)? else {
        writeln!(output, "No pending Higgsfield creation remains.")?;
        return Ok(Vec::new());
    };
    writeln!(output, "Creation: {}", review.creation_id)?;
    if let Some(error) = &review.list_error {
        writeln!(output, "Could not list matching jobs: {error}")?;
    }
    let candidates = &review.candidates;
    if candidates.is_empty() {
        writeln!(
            output,
            "No matching jobs are listed here. Check Higgsfield yourself before clearing this record."
        )?;
    } else {
        writeln!(output, "Matching jobs:")?;
        for job in candidates {
            writeln!(output, "{}  {}  {}", job.job_id, job.created_at, job.status)?;
        }
    }
    writeln!(
        output,
        "Enter a listed job ID, or an ID you checked in Higgsfield. VeeCut verifies the job before recovering it. Type `none` only if you checked Higgsfield and confirm no job was created. Clearing this record allows another paid generation; an existing job could still have charged credits."
    )?;
    write!(output, "Job ID, none, or Enter to cancel: ")?;
    output.flush()?;
    let mut choice = String::new();
    std::io::stdin().lock().read_line(&mut choice)?;
    let choice = choice.trim();
    if choice.is_empty() {
        bail!("Recovery cancelled. The pending creation record is unchanged.");
    }
    let recovered = generate::reconcile(
        &hf,
        Some(generate::RecoveryConfirmation {
            creation_id: &review.creation_id,
            choice,
        }),
    )?;
    if choice == "none" {
        writeln!(
            output,
            "Cleared the pending creation record based on your confirmation."
        )?;
    }
    Ok(recovered)
}

fn media_name(media: Media) -> &'static str {
    match media {
        Media::Video => "video",
        Media::Image => "image",
        Media::Song => "song",
        Media::Sound => "sound",
        Media::Voice => "voice",
    }
}

fn models(hf: &Higgsfield, lists: &[Media]) -> Result<Out> {
    let mut rows = Vec::new();
    let mut lines = Vec::new();
    for &list in lists {
        for (media, model) in hf.listed_with(list)? {
            let kind = media_name(media);
            lines.push(format!("{}  {kind}  {}", model.id, model.name));
            rows.push(json!({ "id": model.id, "name": model.name, "media": kind }));
        }
    }
    if lines.is_empty() {
        lines.push("No Higgsfield models found for this media type.".into());
    }
    Ok(Out::new(lines.join("\n"), json!({ "models": rows })))
}

fn select_project(
    ctx: &Ctx,
    selector: Option<&str>,
    writable: bool,
) -> Result<Option<(PathBuf, Project)>> {
    if selector.is_none() && ctx.ws.list_projects()?.is_empty() {
        return Ok(None);
    }
    let arg = ProjectArg {
        project: selector.map(String::from),
    };
    if writable {
        ctx.writable_project(&arg).map(Some)
    } else {
        ctx.project(&arg).map(Some)
    }
}

fn require_add_project(add: bool, has_project: bool) -> Result<()> {
    if add && !has_project {
        bail!(
            "--add needs a project. Choose one with -p, or create one with `veecut edit` first. No job was created."
        );
    }
    Ok(())
}

fn create(
    args: GenerateArgs,
    workspace: Option<&Path>,
    project: Option<&str>,
    progress: &mut dyn FnMut(&str),
) -> Result<Out> {
    let model = args
        .model
        .as_deref()
        .context("choose a model, video or picture")?;
    let prompt = args.prompt.as_deref().context("--prompt is required")?;
    if !args.cost && in_agent_run() {
        check_agent_may_spend(&Config::load()?)?;
    }
    // Quoting a prompt needs no workspace and must not create one as a side effect.
    let ctx = if args.cost && workspace.is_none() && project.is_none() {
        Workspace::open(&std::env::current_dir()?).ok().map(|ws| {
            config::load_dotenv(&ws.root);
            Ctx { ws }
        })
    } else {
        Some(Ctx::open_project(workspace, project)?)
    };
    let target = ctx
        .as_ref()
        .map(|ctx| select_project(ctx, project, !args.cost))
        .transpose()?
        .flatten();
    if !args.cost {
        require_add_project(args.add, target.is_some())?;
    }
    let hf = higgsfield()?;
    let (media, selected_model) = match model {
        "video" => (Media::Video, None),
        "picture" => (Media::Image, None),
        "song" => (Media::Song, None),
        "sound" => (Media::Sound, None),
        model => {
            let known = hf.media_of(model)?;
            let media = known.with_context(|| {
                format!("unknown Higgsfield model {model:?}; run `veecut generate models`")
            })?;
            (media, Some(model))
        }
    };
    let mut params = BTreeMap::new();
    for (name, value) in args.params {
        match params.entry(name) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(value);
            }
            std::collections::btree_map::Entry::Occupied(entry) => {
                bail!(
                    "--param {} was supplied more than once; choose one value",
                    entry.key()
                );
            }
        }
    }
    if media == Media::Song
        && let Some((_, project)) = &target
    {
        params
            .entry("duration".into())
            .or_insert_with(|| generate::song_seconds(project).to_string());
    }
    // An agent may send only a picture or video from this workspace, and what is sent is a copy
    // nothing can swap. Held until the CLI is done with it.
    let mut upload = None;
    let image = match (args.image, &ctx) {
        (None, _) => None,
        (Some(path), ctx) if in_agent_run() => {
            let ctx = ctx
                .as_ref()
                .context("an agent can only send a start image from a VeeCut workspace")?;
            let copy = generate::snapshot_image(&ctx.ws, &path)?;
            Some(upload.insert(copy).path().to_path_buf())
        }
        (Some(path), Some(ctx)) => Some(ctx.input(&path)?),
        (Some(path), None) => Some(path),
    };
    let mut job = generate::prepare_job(
        &hf,
        media,
        selected_model,
        prompt,
        image,
        params,
        target.as_ref().map(|(_, project)| &project.canvas),
    )?;
    job.project = target.as_ref().map(|(dir, _)| dir.display().to_string());
    if args.add
        && let Some(at) = args.at.or_else(|| {
            target
                .as_ref()
                .map(|(_, project)| usual_place(media, project))
        })
    {
        generate::validate_placement(&job, media, at)?;
    }
    if let Some(image) = &job.start_image {
        progress(&format!(
            "Higgsfield uploads {} for this request, including this price check.",
            image.display()
        ));
    }
    let credits = hf.quote(&job)?;
    if args.cost {
        return Ok(Out::new(
            format!(
                "{}: {credits} Higgsfield credits. No job created.",
                job.model
            ),
            json!({
                "status": "quoted", "model": job.model, "media": media,
                "credits": credits, "params": job.params, "project": job.project,
                "start_image": job.start_image,
            }),
        ));
    }
    if !confirm_here(credits, args.yes)? {
        return Ok(Out::new(
            "Cancelled. No job created.",
            json!({ "status": "cancelled", "credits": credits }),
        ));
    }
    let ctx = ctx.context("generation needs a VeeCut workspace; run `veecut init` first")?;
    let outcome = generate::generate(
        &ctx.ws,
        &hf,
        &job,
        credits,
        &Config::load()?.higgsfield_limits(),
        WAIT,
        &stop_on_interrupt()?,
        progress,
    )?;
    finish(
        &ctx.ws,
        outcome,
        target.as_ref().map(|(dir, _)| dir.as_path()),
        args.add,
        args.at,
    )
}

/// Stops an agent before it sends anything to Higgsfield, even for a price, until the person
/// connected it.
pub(crate) fn check_agent_may_use(config: &Config) -> Result<()> {
    if config.higgsfield.connected {
        return Ok(());
    }
    bail!(
        "Higgsfield is not connected, so nothing was sent to it. Only the person can connect it, in Studio's Connections window or with `veecut connect higgsfield` in their own terminal."
    )
}

/// Stops an agent's paid job before anything is quoted, uploaded or created, unless the user lets
/// agents spend. A price an agent repeats, or `--yes`, does not show that a person agreed.
pub(crate) fn check_agent_may_spend(config: &Config) -> Result<()> {
    check_agent_may_use(config)?;
    if config.higgsfield.agents_may_spend {
        return Ok(());
    }
    bail!(
        "Agents may not spend Higgsfield credits; no job was created. Tell the user the price and ask them to generate it in Studio's Media > Generate or with `veecut generate` in their own terminal. To let agents spend within the limits, they can set agents_may_spend = true under [higgsfield] in {}.",
        Config::path().display()
    )
}

/// [`confirm`] in the terminal this runs in.
pub(crate) fn confirm_here(credits: f64, yes: bool) -> Result<bool> {
    confirm(
        credits,
        yes,
        std::io::stdin().is_terminal() && std::io::stderr().is_terminal(),
        &mut std::io::stdin().lock(),
        &mut std::io::stderr().lock(),
    )
}

/// Where something goes that nobody gave a time: a picture behind the last one, a sound at the
/// start, because nobody sees or hears past the end.
fn usual_place(media: Media, project: &Project) -> f64 {
    if media.is_heard() {
        0.0
    } else {
        project.duration()
    }
}

pub(crate) fn confirm(
    credits: f64,
    yes: bool,
    terminal: bool,
    input: &mut dyn BufRead,
    output: &mut dyn Write,
) -> Result<bool> {
    writeln!(
        output,
        "Price: {credits} Higgsfield credits. CLI generations use credits even on unlimited plans."
    )?;
    if yes {
        return Ok(true);
    }
    if !terminal {
        bail!("generation needs confirmation in a terminal, or --yes to accept {credits} credits");
    }
    write!(output, "Generate for {credits} credits? [y/N] ")?;
    output.flush()?;
    let mut answer = String::new();
    input.read_line(&mut answer)?;
    Ok(matches!(
        answer.trim().to_ascii_lowercase().as_str(),
        "y" | "yes"
    ))
}

fn stop_on_interrupt() -> Result<Stop> {
    let stop = Stop::default();
    let signal_stop = stop.clone();
    ctrlc::set_handler(move || signal_stop.stop()).context("installing generation stop handler")?;
    Ok(stop)
}

fn finish(
    ws: &Workspace,
    outcome: Outcome,
    target: Option<&Path>,
    add: bool,
    at: Option<f64>,
) -> Result<Out> {
    match outcome {
        Outcome::Running { job_id } => Ok(Out::new(
            format!(
                "Higgsfield job {job_id} is still running. Resume with `veecut generate wait {job_id}`{}.",
                if add {
                    " and the same --add/--at options"
                } else {
                    ""
                }
            ),
            json!({ "status": "running", "job_id": job_id, "project": target, "add": add, "at": at }),
        )),
        Outcome::Done(generated) => {
            let imported = target
                .map(|dir| {
                    ws.edit_project(dir, |current| {
                        let place = || usual_place(generated.media, current);
                        let at = add.then(|| at.unwrap_or_else(place));
                        let asset = generate::import(ws, current, dir, &generated, at)?;
                        Ok((asset, at))
                    })
                    .map_err(project_error)
                    .with_context(|| {
                        format!(
                            "Generated file saved at {} (job {}), but importing failed. Resume with `veecut generate wait {}` to retry the import without another charge",
                            generated.path.display(), generated.job_id, generated.job_id
                        )
                    })
                })
                .transpose()?;
            let path = rel(ws, &generated.path);
            let mut text = format!(
                "AI-generated with Higgsfield: {path}\nJob: {} · {} credits",
                generated.job_id, generated.credits
            );
            if let Some((asset, placement)) = &imported {
                text.push_str(&format!("\nImported as {asset}"));
                if let Some(at) = placement {
                    text.push_str(&match generated.media {
                        Media::Song => "; it plays under the whole edit".into(),
                        Media::Sound | Media::Voice => format!("; it plays at {at:.3} s"),
                        _ => format!("; added to B-roll at {at:.3} s"),
                    });
                }
                text.push('.');
            } else {
                text.push_str("\nSaved in footage/. No project was created.");
            }
            Ok(Out::new(
                text,
                json!({
                    "status": "done", "job_id": generated.job_id, "path": path,
                    "credits": generated.credits, "media": generated.media,
                    "project": target, "asset": imported.as_ref().map(|(asset, _)| asset),
                    "at": imported.as_ref().and_then(|(_, at)| *at),
                }),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    fn parse(argv: &[&str]) -> GenerateArgs {
        let crate::Command::Generate(args) = crate::Cli::try_parse_from(argv).unwrap().command
        else {
            panic!("expected generate")
        };
        args
    }

    #[test]
    fn generation_arguments_keep_model_params_and_subcommands_separate() {
        for model in ["video", "picture", "kling3_0_turbo"] {
            let cli = crate::Cli::try_parse_from([
                "veecut",
                "generate",
                model,
                "--prompt",
                "a paper boat",
                "--image",
                "start.png",
                "--param",
                "duration=5",
                "--param",
                "seed=a=b",
                "--yes",
                "--add",
                "--at",
                "2.5",
                "-p",
                "projects/example/project.json",
                "--json",
            ])
            .unwrap();
            assert!(cli.json);
            assert_eq!(
                cli.project.as_deref(),
                Some("projects/example/project.json")
            );
            let crate::Command::Generate(args) = cli.command else {
                panic!("expected generate")
            };
            assert_eq!(args.model.as_deref(), Some(model));
            assert_eq!(args.image.as_deref(), Some(Path::new("start.png")));
            assert_eq!(
                args.params,
                [
                    ("duration".into(), "5".into()),
                    ("seed".into(), "a=b".into())
                ]
            );
            assert!(args.yes && args.add);
            assert_eq!(args.at, Some(2.5));
        }
        assert!(matches!(
            parse(&["veecut", "generate", "models", "--image"]).command,
            Some(GenerateCommand::Models {
                image: true,
                video: false,
                audio: false,
            })
        ));
        assert!(matches!(
            parse(&["veecut", "generate", "models", "--video"]).command,
            Some(GenerateCommand::Models {
                video: true,
                image: false,
                audio: false,
            })
        ));
        assert!(matches!(
            parse(&["veecut", "generate", "jobs"]).command,
            Some(GenerateCommand::Jobs { reconcile: false })
        ));
        assert!(matches!(
            parse(&["veecut", "generate", "jobs", "--reconcile"]).command,
            Some(GenerateCommand::Jobs { reconcile: true })
        ));
        assert!(matches!(
            parse(&["veecut", "generate", "wait", "job-1", "--add", "--at", "0"]).command,
            Some(GenerateCommand::Wait {
                add: true,
                at: Some(0.0),
                ..
            })
        ));
        for argv in [
            vec!["veecut", "generate"],
            vec!["veecut", "generate", "picture"],
            vec!["veecut", "generate", "models", "--image", "--video"],
            vec!["veecut", "generate", "wait"],
            vec!["veecut", "generate", "wait", "job-1", "--at", "1"],
            vec![
                "veecut", "generate", "picture", "--prompt", "x", "--param", "duration",
            ],
        ] {
            assert!(crate::Cli::try_parse_from(argv).is_err());
        }
        for value in ["NaN", "inf", "-1", "86400"] {
            assert!(parse_time(value).is_err());
        }
    }

    #[test]
    fn spending_requires_yes_or_an_explicit_terminal_answer() {
        let mut output = Vec::new();
        assert!(confirm(0.75, false, false, &mut &b"yes\n"[..], &mut output).is_err());
        assert!(confirm(0.75, true, false, &mut &b""[..], &mut output).unwrap());
        assert!(!confirm(0.75, false, true, &mut &b"\n"[..], &mut output).unwrap());
        assert!(!confirm(0.75, false, true, &mut &b"no\n"[..], &mut output).unwrap());
        assert!(confirm(0.75, false, true, &mut &b"YES\n"[..], &mut output).unwrap());
        assert!(
            String::from_utf8(output)
                .unwrap()
                .contains("0.75 Higgsfield credits")
        );
    }

    #[test]
    fn generation_uses_project_resolver_without_falling_back_from_bad_selection() {
        let (_temp, ctx, dir) = crate::commands::tests::speech_project();
        let selected = select_project(&ctx, None, true).unwrap().unwrap().0;
        assert_eq!(selected, dir.canonicalize().unwrap());
        assert!(select_project(&ctx, Some("missing"), true).is_err());
        let (_other_temp, _other, other_dir) = crate::commands::tests::speech_project();
        assert!(select_project(&ctx, other_dir.to_str(), true).is_err());
        std::fs::write(dir.join("project.json"), "{}").unwrap();
        let error = select_project(&ctx, None, true).unwrap_err();
        assert!(error.to_string().contains("most recently changed project"));
    }

    #[cfg(unix)]
    #[test]
    fn fake_cli_quotes_outside_workspace_and_never_spends_without_consent() {
        const CHILD: &str = "VEECUT_TEST_HIGGSFIELD_CLI";
        if std::env::var_os(CHILD).is_some() {
            let prompt = "a paper boat $(touch should-not-exist)";
            let quoted = run(
                parse(&[
                    "veecut", "generate", "picture", "--prompt", prompt, "--cost",
                ]),
                None,
                None,
                &mut |_| {},
            )
            .unwrap();
            assert_eq!(quoted.json["credits"], 0.75);
            assert_eq!(quoted.json["status"], "quoted");
            assert!(!Path::new("should-not-exist").exists());
            assert!(!Path::new(".veecut").exists());
            let quoted = run(
                parse(&[
                    "veecut",
                    "generate",
                    "gpt_image_2_6",
                    "--prompt",
                    prompt,
                    "--cost",
                ]),
                None,
                None,
                &mut |_| {},
            )
            .unwrap();
            assert_eq!(quoted.json["media"], "image");
            let quote_calls = || {
                std::fs::read_to_string(std::env::var_os("HIGGSFIELD_TEST_LOG").unwrap())
                    .unwrap()
                    .lines()
                    .filter(|line| *line == "cost")
                    .count()
            };
            let before = quote_calls();
            assert!(
                run(
                    parse(&[
                        "veecut", "generate", "picture", "--prompt", prompt, "--cost", "--add",
                        "--at", "86399"
                    ]),
                    None,
                    None,
                    &mut |_| {}
                )
                .is_err()
            );
            assert_eq!(
                quote_calls(),
                before,
                "invalid placement must fail before quoting"
            );
            let listed = run(
                parse(&["veecut", "generate", "models", "--image"]),
                None,
                None,
                &mut |_| {},
            )
            .unwrap();
            assert_eq!(listed.json["models"][0]["id"], "gpt_image_2_6");
            let ws = Workspace::init(&std::env::current_dir().unwrap().join("workspace")).unwrap();
            let error = run(
                parse(&["veecut", "generate", "picture", "--prompt", prompt]),
                Some(&ws.root),
                None,
                &mut |_| {},
            )
            .err()
            .unwrap();
            assert!(error.to_string().contains("--yes"), "{error:#}");
            let error = run(
                parse(&[
                    "veecut", "generate", "picture", "--prompt", prompt, "--yes", "--add",
                ]),
                Some(&ws.root),
                None,
                &mut |_| {},
            )
            .err()
            .unwrap();
            assert!(
                error.to_string().contains("--add needs a project"),
                "{error:#}"
            );
            assert!(generate::jobs(&ws).unwrap().is_empty());
            let connected = crate::connect_cmd::connect(
                crate::connect_cmd::ConnectArgs {
                    agent: Some("higgsfield".into()),
                    login: true,
                },
                true,
                None,
            )
            .unwrap();
            assert_eq!(connected.json["higgsfield"]["status"], "ready");
            assert_eq!(connected.json["higgsfield"]["credits"], 3.25);
            assert!(!connected.text.contains("private@example.test"));
            assert!(!connected.json.to_string().contains("private@example.test"));
            let error = crate::connect_cmd::connect(
                crate::connect_cmd::ConnectArgs {
                    agent: Some("higgsfield".into()),
                    login: true,
                },
                false,
                None,
            )
            .err()
            .unwrap();
            assert!(error.to_string().contains("needs a terminal"));
            assert!(!error.to_string().contains("private@example.test"));
            return;
        }
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let executable = temp.path().join("higgsfield");
        let log = temp.path().join("calls.txt");
        std::fs::write(&executable, r#"#!/bin/sh
set -eu
printf '%s\n' "$@" >> "$HIGGSFIELD_TEST_LOG"
case "$1 $2" in
  'model list')
    case "$3" in
      --image) printf '%s\n' '[{"job_set_type":"gpt_image_2_6","name":"GPT Image"}]' ;;
      --video) printf '%s\n' '[{"job_set_type":"seedance_2_5","name":"Seedance"}]' ;;
      *) exit 90 ;;
    esac ;;
  'model get') printf '%s\n' '{"job_type":"gpt_image_2_6","display_name":"GPT Image","type":"image","params":[{"name":"prompt","type":"string","required":true},{"name":"aspect_ratio","type":"string","default":"1:1","enum":["1:1","9:16","16:9"]}]}' ;;
  'generate cost') printf '%s\n' '{"credits":0.75}' ;;
  'account status') printf '%s\n' '{"credits":3.25,"subscription_plan_type":"ultra","email":"private@example.test"}' ;;
  *) printf '%s\n' 'unexpected paid, upload or login call' >&2; exit 91 ;;
esac
"#).unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "generate_cmd::tests::fake_cli_quotes_outside_workspace_and_never_spends_without_consent", "--nocapture"])
            .current_dir(temp.path())
            .env(CHILD, "1")
            .env("VEECUT_HOME", temp.path().join("home"))
            .env("VEECUT_HIGGSFIELD", &executable)
            .env("HIGGSFIELD_TEST_LOG", &log)
            .env_remove(veecut_engine::agent::AGENT_RUN_ENV)
            .output().unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let calls = std::fs::read_to_string(log).unwrap();
        assert!(calls.contains("a paper boat $(touch should-not-exist)"));
        for forbidden in [
            "\ncreate\n",
            "\nupload\n",
            "\nauth\n",
            "\ntoken\n",
            "\nlogout\n",
        ] {
            assert!(!calls.contains(forbidden), "unexpected call: {calls}");
        }
    }
}
