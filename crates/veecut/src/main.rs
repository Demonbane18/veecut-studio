//! `veecut`: the command line for VeeCut Studio. Agents and people run the same commands;
//! `--json` gives agents structured output, and `veecut mcp` serves the same commands as MCP tools.

mod clip_cmd;
mod commands;
mod connect_cmd;
mod cutout_cmd;
mod do_cmd;
mod fix_cmd;
mod footage_cmd;
mod generate_cmd;
mod list_cmd;
mod mcp;
#[cfg(feature = "studio")]
mod record_cmd;
mod schema_cmd;
mod sfx_cmd;
mod speak_cmd;
mod sticker_cmd;
mod verify_cmd;

use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

use commands::*;

#[derive(Parser)]
#[command(
    name = "veecut",
    version = concat!(env!("CARGO_PKG_VERSION"), " (", env!("VEECUT_COMMIT"), ")"),
    about = "VeeCut Studio: an AI video editor. Coding agents and a desktop editor share one timeline.",
    after_help = "Start with `veecut init` in your videos folder, put a recording in inbox/, then `veecut edit`."
)]
struct Cli {
    /// Print JSON instead of text.
    #[arg(long, global = true)]
    json: bool,
    /// The workspace folder. Default: the workspace holding the current folder.
    #[arg(long, global = true, value_name = "DIR")]
    workspace: Option<PathBuf>,
    /// Project slug, folder or project.json path. Paths also select their workspace unless --workspace is set.
    #[arg(short, long, global = true, value_name = "P")]
    project: Option<String>,
    #[command(subcommand)]
    command: Command,
}

const OPS_HELP: &str = r#"`veecut schema` lists every op with its fields on one page, and `veecut status --json` the ids.
  veecut ops '{"op":"set","path":"/captions/size","value":0.06}'
  veecut ops '[{"op":"cut_range","from":2,"to":3.5},{"op":"delete","item":"text-1"}]'
Common edits need no op: veecut do "make the captions bigger""#;

#[derive(Subcommand)]
enum Command {
    /// Set up a workspace: inbox, outbox, projects, your style and rules, the agent skill.
    Init {
        /// Folder to set up. Default: the --workspace folder, else the current folder.
        dir: Option<PathBuf>,
    },
    /// Check ffmpeg, transcription, agents, Higgsfield and the skills catalog.
    Doctor {
        /// Fetch an ffmpeg that only VeeCut uses, when this computer has none or an old one.
        #[arg(long)]
        ffmpeg: bool,
    },
    /// Let VeeCut use an agent or Higgsfield, signing in from this terminal when needed. Without a
    /// name, the status of what is connected.
    Connect(connect_cmd::ConnectArgs),
    /// Stop using an agent or Higgsfield. Its own sign-in stays.
    Disconnect {
        /// The name, as in `veecut connect`.
        agent: String,
    },
    /// Put a short sample recording in inbox/, for a first edit without footage of your own.
    Sample,
    /// Edit recordings with the recipe for a kind of video and render a draft.
    Edit(EditArgs),
    /// What a project holds: length, tracks, drafts, open notes.
    Status(StatusCommand),
    /// Copy a project to a new folder (for another version or shape); media is not duplicated.
    Copy(CopyArgs),
    /// Bring files (B-roll, music, sound effects, images) into a project so ops can place them.
    Add(AddArgs),
    /// Find media files that moved and point the project at them again (one undo step).
    Relink(RelinkArgs),
    /// The transcript, or the captions as SRT or VTT.
    Transcript(TranscriptArgs),
    /// Find spoken words, or the nearest ones, and their source/timeline ranges.
    TranscriptSearch(TranscriptSearchArgs),
    /// Cut an exact spoken phrase; choose --occurrence when it repeats.
    CutPhrase(CutPhraseArgs),
    /// Cut the speaker out over a picture, with an optional word behind their head.
    Cutout(cutout_cmd::CutoutArgs),
    /// Simple edits in plain words or by name, without an agent: `veecut do "cut the pauses"`.
    Do(do_cmd::DoArgs),
    /// Everything `veecut do` can do, with its inputs; with a project also what would help it most.
    Actions(NamedProject),
    /// Clip tools: freeze, reverse, speed ramps, steady, its sound on its own, follow the subject.
    Clip(clip_cmd::ClipArgs),
    /// The beats of a song, cuts that land on them, and marks for them.
    Beats(clip_cmd::BeatsArgs),
    /// Put a sticker on the video: `veecut sticker fire --at 0:05`. Without a name, list them.
    Sticker(sticker_cmd::StickerArgs),
    /// Apply Editor API operations (JSON) atomically.
    #[command(after_help = OPS_HELP)]
    Ops(OpsArgs),
    /// The Editor API operations, briefly; name one for its JSON schema (--json: all of it).
    Schema(schema_cmd::SchemaArgs),
    /// Names to use in an edit: transitions, effects, filters, animations, shapes, stickers or fonts.
    List(list_cmd::ListArgs),
    /// Restore the project as it was before the last change.
    Undo(UndoArgs),
    /// Bring back what the last undo replaced.
    Redo(UndoArgs),
    /// Render a draft, a section test (--range) or the full video (--final).
    Render(RenderArgs),
    /// Go on in Final Cut Pro or DaVinci Resolve: the cuts, layers and sound as FCPXML, the
    /// captions as SRT.
    Handoff(HandoffArgs),
    /// Save one finished frame as PNG, to look at the edit.
    Frame(FrameArgs),
    /// Save a contact sheet of frames across the edit.
    Frames(FramesArgs),
    /// Change the caption mode or rebuild captions from the transcript.
    Captions(CaptionsArgs),
    /// The voices that can speak a script, or add your own.
    Voices(speak_cmd::VoicesArgs),
    /// Speak typed words with one of the voices and add them to a project.
    Say(speak_cmd::SayArgs),
    /// Record a voice-over from your microphone, after a count of three.
    #[cfg(feature = "studio")]
    Record(record_cmd::RecordArgs),
    /// Pin a note to a moment; --rule also saves it as a lasting rule.
    Note(NoteArgs),
    /// List or add lasting rules (my-rules.md).
    Rules {
        #[command(subcommand)]
        command: Option<RulesCommand>,
    },
    /// Show or change your style (my-style.toml).
    Style {
        #[command(subcommand)]
        command: Option<StyleCommand>,
    },
    /// Skills: the catalog, plus add your own, check, and apply a look to a project.
    Skills {
        #[command(subcommand)]
        command: Option<SkillsCommand>,
    },
    /// Check a rendered video: size, length, loudness, black frames.
    Qa {
        file: PathBuf,
        /// Transcribe the render again and list the project's words that were masked or clipped.
        #[arg(long)]
        words: bool,
    },
    /// Hand a request to the coding agent you connected.
    Agent(AgentArgs),
    /// Run the MCP server on stdio for agents.
    Mcp,
    /// Open the desktop editor.
    Studio(ProjectArg),
    /// Fonts available for captions and text.
    Fonts,
    /// The built-in synthesized sound kit: clicks, swishes, hits, pads.
    Sfx {
        /// Write every kit file again.
        #[arg(long)]
        regenerate: bool,
    },
    /// Put music under the edit that VeeCut makes itself: pads, plucks, beat, arcade or forest. No
    /// rights to clear, and it ends with the edit.
    Music(sfx_cmd::MusicArgs),
    /// Search free, licence-tracked footage and pictures; numbered results and a contact sheet.
    Find(footage_cmd::FindArgs),
    /// Download a found file into footage/ and add it to the project with its licence.
    Fetch(footage_cmd::FetchArgs),
    /// Generate AI pictures, video, songs or sounds with Higgsfield; quote and confirm before spending credits.
    Generate(generate_cmd::GenerateArgs),
    /// The rights table of found files; --credits for the description; --approve after the user checked.
    Sources(footage_cmd::SourcesArgs),
}

/// A download counts every percent for a progress bar. Lines need only every tenth of them.
fn worth_a_line(progress: &str) -> bool {
    (progress.strip_suffix('%')).is_none_or(|counted| counted.ends_with('0'))
}

fn main() -> ExitCode {
    // SAFETY: nothing has started a thread yet.
    unsafe { veecut_engine::agent::forget_keys() };
    veecut_engine::transcribe::serve_speech_model();
    veecut_engine::sound::serve();
    veecut_engine::media::raise_open_file_limit();
    let cli = Cli::parse();
    let ws = cli.workspace.as_deref();
    // A person sits at the editor, also when an agent opened it.
    if !matches!(cli.command, Command::Studio(_)) {
        veecut_engine::agent::end_with_the_run(matches!(cli.command, Command::Mcp));
    }
    let open_project = || Ctx::open_project(ws, cli.project.as_deref());
    let mut progress = |msg: &str| {
        if worth_a_line(msg) {
            let _ = writeln!(std::io::stderr(), "  {msg}");
        }
    };
    let result = match cli.command {
        Command::Init { dir } => init(dir.as_deref().or(ws)),
        Command::Doctor { ffmpeg } => match ffmpeg {
            true => commands::fetch_ffmpeg(&mut progress),
            false => Ok(()),
        }
        .and_then(|()| connect_cmd::doctor(ws)),
        Command::Connect(args) => connect_cmd::connect(args, cli.json, ws),
        Command::Disconnect { agent } => connect_cmd::disconnect(&agent),
        Command::Sample => Ctx::open(ws).and_then(|c| c.sample(&mut progress)),
        Command::Edit(args) => Ctx::open(ws)
            .and_then(|c| c.edit_command(args, &mut progress))
            .map_err(speak_cmd::ask_first),
        Command::Status(args) => {
            let args = args.args();
            Ctx::open_project(ws, args.project.project.as_deref()).and_then(|c| c.status(args))
        }
        Command::Transcript(args) => open_project().and_then(|c| c.transcript(args)),
        Command::Handoff(args) => open_project().and_then(|c| c.handoff(args)),
        Command::TranscriptSearch(args) => open_project().and_then(|c| c.transcript_search(args)),
        Command::CutPhrase(args) => open_project().and_then(|c| c.cut_phrase(args)),
        Command::Cutout(args) => open_project().and_then(|c| c.cutout(args, &mut progress)),
        Command::Do(args) if args.list => do_cmd::all(),
        Command::Actions(args) => match args.arg() {
            ProjectArg { project: None } => do_cmd::all(),
            args => Ctx::open_project(ws, args.project.as_deref()).and_then(|c| c.actions(&args)),
        },
        Command::Do(args) => open_project()
            .and_then(|c| c.do_command(args, &mut progress))
            .map_err(speak_cmd::ask_first),
        Command::Clip(args) => open_project().and_then(|c| c.clip(args)),
        Command::Beats(args) => open_project().and_then(|c| c.beats(args)),
        Command::Ops(args) => open_project().and_then(|c| c.ops(args)),
        Command::Schema(args) => schema_cmd::schema(args),
        Command::List(args) => list_cmd::list(args),
        Command::Undo(args) => open_project().and_then(|c| c.undo(args, false)),
        Command::Add(args) => open_project().and_then(|c| c.add(args)),
        Command::Relink(args) => open_project().and_then(|c| c.relink(args)),
        Command::Copy(args) => open_project().and_then(|c| c.copy(args)),
        Command::Redo(args) => open_project().and_then(|c| c.undo(args, true)),
        Command::Render(args) => open_project().and_then(|c| c.render(args, &mut progress)),
        Command::Frame(args) => open_project().and_then(|c| c.frame(args)),
        Command::Frames(args) => open_project().and_then(|c| c.frames(args)),
        Command::Captions(args) => open_project().and_then(|c| c.captions(args)),
        Command::Voices(args) => speak_cmd::voices(ws, args),
        Command::Say(args) => if args.out.is_some() {
            Ctx::open(ws)
        } else {
            open_project()
        }
        .and_then(|c| c.say_command(args, &mut progress))
        .map_err(speak_cmd::ask_first),
        #[cfg(feature = "studio")]
        Command::Record(args) if args.only_lists() => Ok(record_cmd::list()),
        #[cfg(feature = "studio")]
        Command::Record(args) => open_project().and_then(|c| c.record(args)),
        Command::Note(args) => open_project().and_then(|c| c.note(args)),
        Command::Rules { command } => Ctx::open(ws).and_then(|c| c.rules(command)),
        Command::Style { command } => Ctx::open(ws).and_then(|c| c.style(command)),
        Command::Skills { command } => skills(ws, command, &mut progress),
        Command::Sticker(args) if args.name.is_none() => sticker_cmd::list(args.find.as_deref()),
        Command::Sticker(args) => open_project().and_then(|c| c.sticker(args)),
        Command::Sfx { regenerate } => Ctx::open(ws).and_then(|c| c.sfx(regenerate)),
        Command::Music(args) if args.name.is_some() && args.out.is_none() => {
            open_project().and_then(|c| c.music(args))
        }
        Command::Music(args) => Ctx::open(ws).and_then(|c| c.music(args)),
        Command::Find(args) => Ctx::open(ws).and_then(|c| c.find(args)),
        Command::Fetch(args) => open_project().and_then(|c| c.fetch(args, &mut progress)),
        Command::Sources(args) => open_project().and_then(|c| c.sources(args)),
        Command::Generate(args) => {
            generate_cmd::run(args, ws, cli.project.as_deref(), &mut progress)
        }
        Command::Qa { file, words: false } => qa(&file).map(|mut out| {
            out.text += "\nThe words are not checked. Add --words for that.";
            out
        }),
        Command::Qa { file, words: true } => open_project().and_then(|c| {
            let project = ProjectArg {
                project: cli.project.clone(),
            };
            c.qa_with_words(verify_cmd::VerifyWordsArgs { file, project }, &mut progress)
        }),
        Command::Agent(args) => agent_command(ws, args, cli.json),
        Command::Mcp => mcp::serve(cli.workspace.clone()).map(|()| Out::quiet()),
        Command::Studio(args) => open_project().and_then(|c| c.studio(args)),
        Command::Fonts => fonts(),
    };
    print_result(
        &result,
        cli.json,
        &mut std::io::stdout().lock(),
        &mut std::io::stderr().lock(),
    )
}

/// A downstream command may stop reading once it has enough output.
fn print_result(
    result: &anyhow::Result<Out>,
    json: bool,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> ExitCode {
    let (written, status) = match result {
        Ok(out) => (
            if json && in_agent_run() {
                // It reads the same without the spaces, and pays for each of them.
                writeln!(stdout, "{}", out.json)
            } else if json {
                writeln!(stdout, "{:#}", out.json)
            } else if !out.text.is_empty() {
                writeln!(stdout, "{}", out.text.trim_end())
            } else {
                Ok(())
            },
            ExitCode::SUCCESS,
        ),
        Err(error) => (
            if json {
                writeln!(
                    stdout,
                    "{}",
                    serde_json::json!({ "error": fix_cmd::printed(&error) })
                )
            } else {
                writeln!(stderr, "error: {}", fix_cmd::printed(&error))
            },
            ExitCode::FAILURE,
        ),
    };
    match written
        .and_then(|()| stdout.flush())
        .and_then(|()| stderr.flush())
    {
        Ok(()) => status,
        Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(error) => {
            let _ = writeln!(stderr, "error: writing command output: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edit_picture_flags_require_explicit_generation_and_stay_out_of_mcp() {
        let parsed = Cli::try_parse_from([
            "veecut",
            "edit",
            "narration.m4a",
            "--kind",
            "explainer",
            "--generate-pictures",
            "--picture-style",
            "paper collage",
            "--yes",
            "--no-render",
        ])
        .unwrap();
        let Command::Edit(args) = parsed.command else {
            panic!("edit command")
        };
        assert!(args.generate_pictures && args.yes && args.no_render);
        assert_eq!(args.picture_style.as_deref(), Some("paper collage"));
        assert!(Cli::try_parse_from(["veecut", "edit", "--picture-style", "collage"]).is_err());
        let from_mcp: EditArgs = serde_json::from_value(serde_json::json!({
            "generate_pictures":true, "picture_style":"collage", "yes":true
        }))
        .unwrap();
        assert!(!from_mcp.generate_pictures && !from_mcp.yes && from_mcp.picture_style.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn render_results_accept_a_closed_pipe_in_text_and_json() {
        let Some((_temp, ctx, _)) = commands::tests::sample_project() else {
            return;
        };
        let result = ctx.render(
            RenderArgs {
                range: Some("0-1".into()),
                ..Default::default()
            },
            &mut |_| {},
        );
        assert!(result.is_ok(), "{}", result.as_ref().err().unwrap());
        for json in [false, true] {
            let (mut writer, reader) = std::os::unix::net::UnixStream::pair().unwrap();
            drop(reader);
            let mut errors = Vec::new();
            assert_eq!(
                print_result(&result, json, &mut writer, &mut errors),
                ExitCode::SUCCESS
            );
            assert!(errors.is_empty());
        }
    }

    #[test]
    fn cli_explainer_motion_is_optional_and_validated() {
        use veecut_engine::recipes::ExplainerMotion;
        let Command::Edit(args) = Cli::try_parse_from(["veecut", "edit", "--kind", "explainer"])
            .unwrap()
            .command
        else {
            panic!("expected edit")
        };
        assert_eq!(args.motion, None);
        for motion in ExplainerMotion::ALL {
            let Command::Edit(args) = Cli::try_parse_from([
                "veecut",
                "edit",
                "--kind",
                "explainer",
                "--motion",
                motion.slug(),
            ])
            .unwrap()
            .command
            else {
                panic!("expected edit")
            };
            assert_eq!(args.motion, Some(motion));
        }
        assert!(Cli::try_parse_from(["veecut", "edit", "--motion", "spin"]).is_err());
        let (_temp, ctx, _) = commands::tests::speech_project();
        let Command::Edit(args) = Cli::try_parse_from([
            "veecut",
            "edit",
            "--kind",
            "documentary",
            "--motion",
            "hold",
        ])
        .unwrap()
        .command
        else {
            panic!("expected edit")
        };
        let error = ctx.edit(args, &mut |_| {}).err().unwrap().to_string();
        assert!(
            error.contains("motion") && error.contains("explainer"),
            "{error}"
        );
        assert_eq!(ctx.ws.list_projects().unwrap().len(), 1);
    }

    #[test]
    fn project_paths_establish_workspace_but_explicit_workspace_cannot_cross_roots() {
        let (_temp, ctx, dir) = commands::tests::speech_project();
        for selector in [
            dir.display().to_string(),
            dir.join("project.json").display().to_string(),
        ] {
            for argv in [
                vec!["veecut", "-p", &selector, "status"],
                vec!["veecut", "status", "-p", &selector],
            ] {
                let cli = Cli::try_parse_from(argv).unwrap();
                let selected =
                    Ctx::open_project(cli.workspace.as_deref(), cli.project.as_deref()).unwrap();
                assert_eq!(
                    selected.ws.root.canonicalize().unwrap(),
                    ctx.ws.root.canonicalize().unwrap()
                );
                let Command::Status(args) = cli.command else {
                    panic!("expected status")
                };
                let status = selected.status(args.args()).unwrap();
                assert_eq!(status.json["name"], "My edit");
            }
        }
        let (_other_temp, other, other_dir) = commands::tests::speech_project();
        let before = std::fs::read(other_dir.join("project.json")).unwrap();
        let selected =
            Ctx::open_project(Some(&ctx.ws.root), Some(&other_dir.display().to_string())).unwrap();
        let error = selected
            .cut_phrase(CutPhraseArgs {
                phrase: "keep".into(),
                project: ProjectArg {
                    project: Some(other_dir.display().to_string()),
                },
                ..Default::default()
            })
            .err()
            .unwrap()
            .to_string();
        assert!(error.contains("another workspace"), "{error}");
        assert_eq!(
            before,
            std::fs::read(other_dir.join("project.json")).unwrap()
        );
        if commands::tests::symlink(&other_dir, &ctx.ws.projects().join("foreign")) {
            let error = ctx
                .status(StatusArgs::from(ProjectArg {
                    project: Some("foreign".into()),
                }))
                .err()
                .unwrap()
                .to_string();
            assert!(error.contains("another workspace"), "{error}");
        }
        assert_ne!(other.ws.root, ctx.ws.root);
    }

    #[test]
    fn cli_project_paths_and_phrase_commands_reach_shared_handlers() {
        let (_temp, ctx, dir) = commands::tests::speech_project();
        for selector in [
            "my-edit".to_string(),
            "projects/my-edit".into(),
            "projects/my-edit/project.json".into(),
            dir.display().to_string(),
            dir.join("project.json").display().to_string(),
        ] {
            let cli = Cli::try_parse_from(["veecut", "status", "-p", &selector]).unwrap();
            let Command::Status(args) = cli.command else {
                panic!("expected status")
            };
            assert_eq!(ctx.status(args.args()).unwrap().json["name"], "My edit");
            // Right behind the command, as agents write it.
            for command in ["status", "actions"] {
                let cli = Cli::try_parse_from(["veecut", command, &selector]).unwrap();
                let named = match cli.command {
                    Command::Status(args) => args.args().project,
                    Command::Actions(args) => args.arg(),
                    _ => panic!("expected {command}"),
                };
                assert_eq!(named.project.as_deref(), Some(&*selector));
            }
        }
        let cli = Cli::try_parse_from([
            "veecut",
            "transcript-search",
            "HELLO THERE",
            "-p",
            "projects/my-edit",
        ])
        .unwrap();
        let Command::TranscriptSearch(args) = cli.command else {
            panic!("expected transcript-search")
        };
        let found = ctx.transcript_search(args).unwrap();
        assert_eq!(found.json["matches"].as_array().unwrap().len(), 2);
        let before = std::fs::read(dir.join("project.json")).unwrap();
        let cli = Cli::try_parse_from([
            "veecut",
            "cut-phrase",
            "Keep",
            "-p",
            "projects/my-edit/project.json",
        ])
        .unwrap();
        let Command::CutPhrase(args) = cli.command else {
            panic!("expected cut-phrase")
        };
        let cut = ctx.cut_phrase(args).unwrap();
        assert_eq!(cut.json["cut"]["occurrence"], 1);
        assert_ne!(before, std::fs::read(dir.join("project.json")).unwrap());
        assert_eq!(std::fs::read_dir(dir.join(".history")).unwrap().count(), 1);
        ctx.undo(UndoArgs::default(), false).unwrap();
        assert_eq!(before, std::fs::read(dir.join("project.json")).unwrap());
        let cli = Cli::try_parse_from(["veecut", "status", "-p", "missing"]).unwrap();
        let Command::Status(args) = cli.command else {
            panic!("expected status")
        };
        let error = ctx.status(args.args()).err().unwrap().to_string();
        assert!(error.contains("There are: my-edit."), "{error}");
    }

    #[test]
    fn frame_defaults_and_project_selectors_match_mcp() {
        for selector in [
            "my-edit",
            "projects/my-edit",
            "projects/my-edit/project.json",
        ] {
            let cli = Cli::try_parse_from(["veecut", "frame", "-p", selector]).unwrap();
            let Command::Frame(cli) = cli.command else {
                panic!("expected frame")
            };
            let mcp: FrameArgs =
                serde_json::from_value(serde_json::json!({ "project": selector })).unwrap();
            assert_eq!(cli.project.project, mcp.project.project);
            assert_eq!(cli.at, mcp.at);
            assert_eq!(cli.at, 0.0);
            assert_eq!(cli.width, mcp.width);
        }
    }

    #[test]
    fn phrase_commands_use_shared_argument_names_and_defaults() {
        let cli = Cli::try_parse_from([
            "veecut",
            "transcript-search",
            "hello there",
            "-p",
            "my-edit",
        ])
        .unwrap();
        let Command::TranscriptSearch(cli) = cli.command else {
            panic!("expected transcript-search")
        };
        let mcp: TranscriptSearchArgs = serde_json::from_value(serde_json::json!({
            "phrase": "hello there", "project": "my-edit"
        }))
        .unwrap();
        assert_eq!(cli.phrase, mcp.phrase);
        assert_eq!(cli.project.project, mcp.project.project);
        let cli = Cli::try_parse_from(["veecut", "cut-phrase", "hello there", "--occurrence", "2"])
            .unwrap();
        let Command::CutPhrase(cli) = cli.command else {
            panic!("expected cut-phrase")
        };
        let mcp: CutPhraseArgs = serde_json::from_value(serde_json::json!({
            "phrase": "hello there", "occurrence": 2
        }))
        .unwrap();
        assert_eq!(cli.phrase, mcp.phrase);
        assert_eq!(cli.occurrence, mcp.occurrence);
        let cli = Cli::try_parse_from(["veecut", "cut-phrase", "hello there"]).unwrap();
        let Command::CutPhrase(cli) = cli.command else {
            panic!("expected cut-phrase")
        };
        let mcp: CutPhraseArgs =
            serde_json::from_value(serde_json::json!({ "phrase": "hello there" })).unwrap();
        assert_eq!(cli.occurrence, mcp.occurrence);
        assert_eq!(cli.occurrence, None);
        assert!(Cli::try_parse_from(["veecut", "transcript-search"]).is_err());
    }

    fn agent_args(args: &[&str]) -> Result<AgentArgs, clap::Error> {
        let argv = ["veecut", "agent"].into_iter().chain(args.iter().copied());
        match Cli::try_parse_from(argv)?.command {
            Command::Agent(args) => Ok(args),
            _ => unreachable!("parsed an agent command"),
        }
    }

    #[test]
    fn agent_takes_model_and_effort() {
        let args = agent_args(&[
            "tighter cuts",
            "--with",
            "claude",
            "--model",
            "opus",
            "--effort",
            "ultracode",
        ])
        .unwrap();
        assert_eq!(args.prompt.as_deref(), Some("tighter cuts"));
        assert_eq!(args.with.as_deref(), Some("claude"));
        assert_eq!(args.model.as_deref(), Some("opus"));
        assert_eq!(args.effort.as_deref(), Some("ultracode"));
        assert!(!args.models);
    }

    #[test]
    fn agent_lists_models_without_a_prompt_but_runs_need_one() {
        let args = agent_args(&["--models", "--with", "opencode"]).unwrap();
        assert!(args.models && args.prompt.is_none());
        assert!(agent_args(&["--with", "opencode"]).is_err());
    }

    #[test]
    fn agent_can_skip_the_fallback_chain() {
        assert!(!agent_args(&["tighter cuts"]).unwrap().no_fallback);
        assert!(
            agent_args(&["tighter cuts", "--no-fallback"])
                .unwrap()
                .no_fallback
        );
    }

    fn connect_args(args: &[&str]) -> Result<connect_cmd::ConnectArgs, clap::Error> {
        let argv = ["veecut", "connect"]
            .into_iter()
            .chain(args.iter().copied());
        match Cli::try_parse_from(argv)?.command {
            Command::Connect(args) => Ok(args),
            _ => unreachable!("parsed a connect command"),
        }
    }

    #[test]
    fn connect_takes_an_optional_agent_and_login_needs_one() {
        let all = connect_args(&[]).unwrap();
        assert!(all.agent.is_none() && !all.login);
        let one = connect_args(&["claude", "--login"]).unwrap();
        assert_eq!(one.agent.as_deref(), Some("claude"));
        assert!(one.login);
        assert!(connect_args(&["--login"]).is_err());
        assert!(
            Cli::try_parse_from(["veecut", "connect", "--json"])
                .unwrap()
                .json
        );
    }
}
