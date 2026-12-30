//! Every command, shared by the command line and the MCP server. Each returns an [`Out`]: text
//! for people, JSON for agents, and a PNG when the command made a picture.
//! Short edits load and save under the workspace lock. Media and look commands plan outside
//! the lock, then apply guarded ops to the current revision without replacing other edits.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsStr;
use std::fmt::Write as _;
use std::io::{IsTerminal, Write as _};
use std::num::NonZeroUsize;
use std::path::{Component, Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, Result, anyhow, bail};
use clap::{Args, Subcommand};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use veecut_engine::actions::{self, Inputs, Scene};
pub(crate) use veecut_engine::agent::in_agent_run;
use veecut_engine::agent::{self, AgentKind};
use veecut_engine::config::{self, Config};
use veecut_engine::fix::Fix;
use veecut_engine::graphics::{self, FaceFit, Graphics};
use veecut_engine::ops::{self, Op};
use veecut_engine::project::{
    Access, AssetKind, AssetRole, Canvas, CaptionMode, Item, ItemBody, PROJECT_FILE, Project,
    Source, Track, TrackKind, VideoKind,
};
use veecut_engine::recipes::{self, EditRequest, ExplainerMotion};
use veecut_engine::render::{self, Quality, RenderOptions};
use veecut_engine::skills;
use veecut_engine::speak::Speak;
use veecut_engine::style::{self, Style};
use veecut_engine::subtitles;
use veecut_engine::transcript::{PhraseMatch, PlacedWord, Transcript};
use veecut_engine::workspace::{Conflict, ExportName, ReadOnly, Workspace};
use veecut_engine::{captions, derive, fsutil, generate, handoff, look, media, qa, transcribe};

/// A command's result.
pub struct Out {
    pub text: String,
    pub json: Value,
    pub png: Option<Vec<u8>>,
}

impl Out {
    pub(crate) fn new(text: impl Into<String>, mut json: Value) -> Self {
        plain_floats(&mut json);
        Out {
            text: text.into(),
            json,
            png: None,
        }
    }
    pub fn quiet() -> Self {
        Out::new("", Value::Null)
    }
}

/// Writes each number that came from an `f32` field as the short decimal `project.json` holds:
/// `json!` and `to_value` widen 0.045f32 to 0.04500000178813934, which agents then copy. Only a
/// value an `f32` holds exactly changes, and only to the shortest decimal for that `f32`.
fn plain_floats(value: &mut Value) {
    match value {
        Value::Number(number) if number.is_f64() => {
            let wide = number.as_f64().unwrap_or_default();
            let narrow = wide as f32;
            if f64::from(narrow) == wide
                && let Some(plain) = narrow
                    .to_string()
                    .parse()
                    .ok()
                    .and_then(serde_json::Number::from_f64)
            {
                *number = plain;
            }
        }
        Value::Array(items) => items.iter_mut().for_each(plain_floats),
        Value::Object(fields) => fields.values_mut().for_each(plain_floats),
        _ => {}
    }
}

#[derive(Args, Deserialize, JsonSchema, Default, Clone)]
#[serde(default)]
pub struct ProjectArg {
    /// Project slug, folder or project.json path. Default: the most recently changed project.
    #[arg(from_global)]
    pub project: Option<String>,
}

#[derive(Args, Deserialize, JsonSchema, Default)]
#[serde(default)]
pub struct UndoArgs {
    /// How many changes at once. Default: one.
    #[arg(long, value_name = "N")]
    pub times: Option<NonZeroUsize>,
    #[command(flatten)]
    #[serde(flatten)]
    pub project: ProjectArg,
}

impl From<ProjectArg> for UndoArgs {
    fn from(project: ProjectArg) -> Self {
        Self {
            times: None,
            project,
        }
    }
}

#[derive(Args, Deserialize, JsonSchema, Default)]
#[serde(default)]
pub struct EditArgs {
    /// Recordings, pictures, music, a narration or lines of text, or a folder with them (paths,
    /// or names in inbox/). Each gets its part in the edit. Default: the newest video in inbox/.
    pub files: Vec<PathBuf>,
    /// talking-head-short, talking-head-long, tutorial, podcast, clips, vlog, explainer, promo,
    /// music-video or documentary. Default: what suits the files, and VeeCut says why.
    #[arg(long, short)]
    pub kind: Option<String>,
    /// 9:16, 16:9, 4:5 or 1:1.
    #[arg(long)]
    pub aspect: Option<String>,
    /// Cutaway footage and images, or a folder of them.
    #[arg(long, num_args = 1..)]
    pub broll: Vec<PathBuf>,
    /// A song, or music VeeCut makes: calm, gentle, upbeat, arcade or "night forest". A vlog and a
    /// promo without a song get some of it.
    #[arg(long)]
    pub music: Option<PathBuf>,
    /// Narration or a separate microphone recording. With --script, the name of the voice that
    /// speaks it (see `veecut voices`); one of Higgsfield costs credits.
    #[arg(long)]
    pub voice: Option<PathBuf>,
    /// Narration for an explainer or a documentary, as text or a path to a text file (inside the
    /// workspace for agents). VeeCut speaks it, and the files and --broll are its pictures.
    #[arg(long)]
    pub script: Option<String>,
    /// With a script: the person said yes to the download its voice needs.
    #[arg(long)]
    pub download: bool,
    /// Explainer visual motion: hold, push or glide. Omit to keep recipe defaults.
    #[arg(long, value_name = "MOTION")]
    pub motion: Option<ExplainerMotion>,
    /// Text the edit shows (promo lines, list items, LRC lyrics), or a path to a text file
    /// (inside the workspace for agents).
    #[arg(long)]
    pub copy: Option<String>,
    #[arg(long)]
    pub name: Option<String>,
    /// Hook text for the first seconds.
    #[arg(long)]
    pub hook: Option<String>,
    /// Spoken language code, such as en or tl.
    #[arg(long)]
    pub language: Option<String>,
    /// How many clips the clips recipe makes.
    #[arg(long)]
    pub clips: Option<usize>,
    /// What the clips are about: words that are said in them, for example "navigation, descent".
    #[arg(long, value_name = "WORDS")]
    pub about: Option<String>,
    /// Build the project but do not render a draft.
    #[arg(long)]
    pub no_render: bool,
    /// Documentary edits: search free, licence-tracked footage for lines without --broll files.
    #[arg(long)]
    pub find: bool,
    /// Make missing pictures with Higgsfield for explainer, promo, music-video or documentary.
    #[arg(long)]
    #[serde(skip)]
    #[schemars(skip)]
    pub generate_pictures: bool,
    /// Visual style for generated pictures; requires --generate-pictures.
    #[arg(long, value_name = "TEXT", requires = "generate_pictures")]
    #[serde(skip)]
    #[schemars(skip)]
    pub picture_style: Option<String>,
    /// Agree to the credits that pictures or a voice of Higgsfield cost without a terminal prompt.
    #[arg(long)]
    #[serde(skip)]
    #[schemars(skip)]
    pub yes: bool,
    /// With a script and a voice of Higgsfield: the credits the person agreed to. Leave it out to
    /// get the price first.
    #[arg(skip)]
    pub credits: Option<f64>,
    /// Style the edit with an installed skill's look pack (`veecut skills list --installed`).
    #[arg(long)]
    pub skill: Option<String>,
}

#[derive(Args, Deserialize, JsonSchema, Default)]
#[serde(default)]
pub struct AddArgs {
    /// Files to bring into the project (paths, or names of files in inbox/).
    pub files: Vec<PathBuf>,
    /// What they are for: source, broll, music, sfx, voice, image or logo. Default: broll for
    /// video, image for pictures, music for audio (sfx when it is under 3 s). Music plays under
    /// the whole edit at once, instead of the music there.
    #[arg(long)]
    pub role: Option<String>,
    #[command(flatten)]
    #[serde(flatten)]
    pub project: ProjectArg,
}

#[derive(Args, Deserialize, JsonSchema, Default)]
#[serde(default)]
pub struct RelinkArgs {
    /// Folders to look in for files that moved, by name (repeatable). Default: the workspace.
    #[arg(long = "in", value_name = "DIR")]
    pub folders: Vec<PathBuf>,
    /// Point one asset at a file you choose instead of searching (needs --file).
    #[arg(long, requires = "file")]
    pub asset: Option<String>,
    /// The file for --asset.
    #[arg(long, requires = "asset")]
    pub file: Option<PathBuf>,
    /// Report what would change without saving.
    #[arg(long)]
    pub dry_run: bool,
    #[command(flatten)]
    #[serde(flatten)]
    pub project: ProjectArg,
}

#[derive(Args, Deserialize, JsonSchema, Default)]
#[serde(default)]
pub struct CopyArgs {
    /// Name for the new copy. Defaults to the original name plus "copy" or "(older editors)".
    #[arg(long)]
    pub name: Option<String>,
    /// For readers of project formats 1 to 3. Leave out only the style part history in the copy.
    #[arg(long)]
    pub for_v3: bool,
    #[command(flatten)]
    #[serde(flatten)]
    pub project: ProjectArg,
}

#[derive(Args, Deserialize, JsonSchema, Default)]
#[serde(default)]
pub struct TranscriptArgs {
    /// Captions of the edit as SubRip subtitles.
    #[arg(long)]
    pub srt: bool,
    /// Captions of the edit as WebVTT subtitles.
    #[arg(long)]
    pub vtt: bool,
    /// The raw word-level transcript.
    #[arg(long)]
    pub raw: bool,
    /// Of the whole recording a clip was made from, not only of the part the clip came with.
    #[arg(long)]
    pub source: bool,
    #[command(flatten)]
    #[serde(flatten)]
    pub project: ProjectArg,
}

#[derive(Args, Default)]
pub struct HandoffArgs {
    /// Where to write it, ending in .fcpxml. Default: a new file in outbox/.
    #[arg(long)]
    pub out: Option<PathBuf>,
    #[command(flatten)]
    pub project: ProjectArg,
}

#[derive(Args, Deserialize, JsonSchema, Default)]
pub struct TranscriptSearchArgs {
    /// Spoken phrase; ignores case and punctuation. When nobody says exactly that, the nearest
    /// words come back as `near`.
    pub phrase: String,
    /// Search the whole recording, also what is not in the edit.
    #[arg(long)]
    #[serde(default)]
    pub source: bool,
    #[command(flatten)]
    #[serde(flatten)]
    pub project: ProjectArg,
}

#[derive(Args, Deserialize, JsonSchema, Default)]
pub struct CutPhraseArgs {
    /// Exact spoken phrase to remove from the kept timeline.
    pub phrase: String,
    /// One-based match number from transcript-search, required when the phrase repeats.
    #[arg(long)]
    pub occurrence: Option<usize>,
    #[command(flatten)]
    #[serde(flatten)]
    pub project: ProjectArg,
}

/// A project named right behind the command, as people and agents write it, or with `-p`.
#[derive(Args, Default)]
pub struct NamedProject {
    /// The project, as -p takes it. Default: the most recently changed project.
    #[arg(value_name = "PROJECT")]
    named: Option<String>,
    #[command(flatten)]
    project: ProjectArg,
}

impl NamedProject {
    pub fn arg(self) -> ProjectArg {
        ProjectArg {
            project: self.named.or(self.project.project),
        }
    }
}

/// `veecut status`.
#[derive(Args, Default)]
pub struct StatusCommand {
    /// Also list the caption pages with their words. They are most of a long edit.
    #[arg(long)]
    captions: bool,
    #[command(flatten)]
    project: NamedProject,
}

impl StatusCommand {
    pub fn args(self) -> StatusArgs {
        StatusArgs {
            captions: self.captions,
            project: self.project.arg(),
        }
    }
}

#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
pub struct StatusArgs {
    /// Also list the caption pages with their words. They are most of a long edit.
    pub captions: bool,
    #[serde(flatten)]
    pub project: ProjectArg,
}

impl From<ProjectArg> for StatusArgs {
    fn from(project: ProjectArg) -> Self {
        Self {
            captions: false,
            project,
        }
    }
}

// Command line only: MCP takes the ops as JSON (`mcp::OpsCallArgs`), never from a file.
#[derive(Args, Default)]
pub struct OpsArgs {
    /// One op, a JSON array of ops, or JSON lines. `-` reads standard input.
    pub ops: Option<String>,
    /// Read the ops from a file.
    #[arg(long)]
    pub file: Option<PathBuf>,
    #[command(flatten)]
    pub project: ProjectArg,
}

#[derive(Args, Deserialize, JsonSchema, Default)]
#[serde(default)]
pub struct RenderArgs {
    /// Final quality and rights checks. Only a full render defaults to outbox/<slug>-final.mp4.
    #[arg(long = "final")]
    #[serde(rename = "final")]
    pub final_: bool,
    /// Render another shape: 9:16, 16:9, 4:5 or 1:1. Text and captions re-place themselves.
    #[arg(long)]
    pub aspect: Option<String>,
    /// Test a section in seconds, like 0-5. Gets a new numbered -section.mp4 even with --final.
    #[arg(long, allow_hyphen_values = true)]
    pub range: Option<String>,
    /// Output .mp4, .mov or .mkv file; default outbox/. Sections need a new, non-delivery name.
    #[arg(long)]
    pub out: Option<PathBuf>,
    /// Save only the sound, as the video has it, in this .mp3, .m4a or .wav file.
    #[arg(long, value_name = "FILE", conflicts_with_all = ["out", "aspect"])]
    pub audio: Option<PathBuf>,
    #[command(flatten)]
    #[serde(flatten)]
    pub project: ProjectArg,
}

#[derive(Args, Deserialize, JsonSchema, Default)]
#[serde(default)]
pub struct FrameArgs {
    /// Timeline time in seconds. Default: 0.
    #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
    pub at: f64,
    /// Preferred width in pixels (default 540); previews fit within 3840 pixels on either side.
    #[arg(long)]
    pub width: Option<u32>,
    /// Check frame, a .png file; default project .cache. inbox/ and outbox/ are protected; agents
    /// stay inside the workspace.
    #[arg(long)]
    pub out: Option<PathBuf>,
    #[command(flatten)]
    #[serde(flatten)]
    pub project: ProjectArg,
}

#[derive(Args, Deserialize, JsonSchema, Default)]
#[serde(default)]
pub struct FramesArgs {
    /// Seconds between frames. Default: about 12 frames across the edit.
    #[arg(long, allow_hyphen_values = true)]
    pub every: Option<f64>,
    /// Check sheet, a .png file; default project .cache. inbox/ and outbox/ are protected; agents
    /// stay inside the workspace.
    #[arg(long)]
    pub out: Option<PathBuf>,
    #[command(flatten)]
    #[serde(flatten)]
    pub project: ProjectArg,
}

#[derive(Args, Deserialize, JsonSchema, Default)]
#[serde(default)]
pub struct CaptionsArgs {
    /// Rebuild captions from the words in the edit. Listens to it first when it has no
    /// transcript yet, which can take minutes.
    #[arg(long)]
    pub rebuild: bool,
    /// With --rebuild: pages whose start and end match a rebuilt page keep their current
    /// words, word timing and emphasis.
    #[arg(long)]
    pub keep_matching: bool,
    /// word_pop, highlight, pills, subtitle or off.
    #[arg(long)]
    pub mode: Option<String>,
    /// Put these subtitles in place of the captions: an .srt or .vtt file, or its text. Lines at
    /// the times of a caption keep the times of its words.
    #[arg(long, value_name = "FILE", conflicts_with = "rebuild")]
    pub import: Option<String>,
    /// With --import: keep the captions and show the subtitles as a smaller second line under
    /// them, for another language. Done again, it replaces that line.
    #[arg(long, requires = "import")]
    pub second: bool,
    #[command(flatten)]
    #[serde(flatten)]
    pub project: ProjectArg,
}

#[derive(Args, Deserialize, JsonSchema, Default)]
pub struct NoteArgs {
    /// The note, in the user's words.
    pub note: String,
    /// Timeline time the note is about.
    #[arg(long, allow_hyphen_values = true)]
    pub at: Option<f64>,
    /// Also save it as a lasting rule in my-rules.md.
    #[arg(long)]
    #[serde(default)]
    pub rule: bool,
    #[command(flatten)]
    #[serde(flatten)]
    pub project: ProjectArg,
}

#[derive(Subcommand)]
pub enum RulesCommand {
    /// Save a lasting rule with the user's own words.
    Add {
        rule: String,
        #[arg(long)]
        words: Option<String>,
    },
}

#[derive(Subcommand)]
pub enum StyleCommand {
    /// Print my-style.toml.
    Show,
    /// Change one setting, for example `captions.position lower` or `pace tight`.
    Set { key: String, value: String },
}

#[derive(Subcommand)]
pub enum SkillsCommand {
    /// Download the latest catalog from awesome-claude-video-skills.
    Sync,
    /// List catalog entries or search this workspace without downloading anything.
    List {
        #[arg(long)]
        category: Option<String>,
        /// List installed skills and styles instead of the online catalog.
        #[arg(long)]
        installed: bool,
        #[command(flatten)]
        filters: SkillsInstalledArgs,
    },
    /// Search the catalog.
    Search {
        query: String,
        #[arg(long)]
        category: Option<String>,
    },
    /// One catalog entry and its install state.
    Show { repo: String },
    /// Install a catalog repo's skills into this workspace.
    Install {
        repo: String,
        /// Install even when the catalog does not grade it SAFE.
        #[arg(long)]
        force: bool,
    },
    /// Add a skill from a veecut:NAME add-on, folder, archive, GitHub repo or HTTPS link. Nothing is run.
    Add { source: String },
    /// Start your own skill: SKILL.md plus a veecut.toml look, blank or from a project's look.
    New {
        name: String,
        #[arg(long)]
        description: Option<String>,
        /// Save the project's captions, look, text styles and clip grade into the look.
        #[arg(long)]
        from_project: bool,
        /// Save only these parts, e.g. --only captions,music. The mix leaves other parts alone.
        #[arg(long, requires = "from_project", value_delimiter = ',', value_parser = look::SECTION_NAMES)]
        only: Option<Vec<String>>,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Check a skill's look pack, including its manifest, input slots and required features.
    Check { name: String },
    /// Apply a skill's look to a project as one undo step.
    Apply {
        name: String,
        /// Override a style variable: key=value. Repeat for multiple variables.
        #[arg(long, value_name = "KEY=VALUE", value_parser = parse_skill_assignment)]
        set: Vec<(String, String)>,
        /// Fill a slot: name=value1,value2. Relative image paths start at the current directory.
        #[arg(long, value_name = "NAME=VALUE,...", value_parser = parse_skill_slot)]
        slot: Vec<(String, Vec<String>)>,
        /// List trigger times without changing the project.
        #[arg(long)]
        dry_run: bool,
        /// Use one section and its dependencies. Record its source without replacing the base style.
        #[arg(long, value_parser = look::SECTION_NAMES)]
        only: Option<String>,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Update installed skills whose source changed (all, or one). A skill changed on this computer is kept.
    Update { repo: Option<String> },
    /// Remove an added or own skill, or an installed repo's skills.
    Remove { repo: String },
    /// The best catalog skills for a kind of video.
    Recommend {
        #[arg(long)]
        kind: Option<String>,
        /// What goes with this style or skill of the workspace.
        #[arg(long = "for", value_name = "NAME", conflicts_with = "kind")]
        goes_with: Option<String>,
    },
}

#[derive(Args, Deserialize, JsonSchema, Default)]
pub struct SkillsInstalledArgs {
    /// Match all words in the local name and description, ignoring case.
    #[arg(long, requires = "installed")]
    pub query: Option<String>,
    /// Find looks that offer this part, including saved mixes.
    #[arg(long, requires = "installed", value_parser = look::SECTION_NAMES)]
    pub only: Option<String>,
    /// Show only saved mixes.
    #[arg(long, requires = "installed")]
    #[serde(default)]
    pub mixes: bool,
}

#[derive(Args, Deserialize, JsonSchema, Default)]
pub struct SkillsSearchArgs {
    pub query: String,
    pub category: Option<String>,
}

#[derive(Deserialize, JsonSchema, Default)]
pub struct SkillsCheckArgs {
    /// Name of an installed skill.
    pub name: String,
}

fn parse_skill_assignment(value: &str) -> Result<(String, String), String> {
    let (name, value) = value
        .split_once('=')
        .filter(|(name, _)| !name.is_empty())
        .ok_or_else(|| "expected name=value".to_string())?;
    Ok((name.to_owned(), value.to_owned()))
}

fn parse_skill_slot(value: &str) -> Result<(String, Vec<String>), String> {
    let (name, values) = parse_skill_assignment(value)?;
    let values: Vec<String> = values.split(',').map(str::to_owned).collect();
    if values.iter().any(String::is_empty) {
        return Err("slot values must not be empty; use name=value1,value2".into());
    }
    Ok((name, values))
}

#[derive(Deserialize, JsonSchema, Default)]
pub struct SkillsApplyArgs {
    /// Name of an installed skill that has a veecut.toml look.
    pub name: String,
    /// Style variable overrides, keyed by name.
    #[serde(default)]
    pub vars: BTreeMap<String, String>,
    /// Ordered inputs per slot. Use asset IDs or project-relative paths for images.
    #[serde(default)]
    pub slots: BTreeMap<String, Vec<String>>,
    /// List trigger times without changing the project.
    #[serde(default)]
    pub dry_run: bool,
    /// Use one section and its dependencies. Record its source without replacing the base style.
    #[serde(default)]
    pub only: Option<String>,
    #[serde(flatten)]
    pub project: ProjectArg,
}

#[derive(Deserialize, JsonSchema, Default)]
pub struct SkillsNewArgs {
    /// Letters, digits, dots, underscores and hyphens.
    pub name: String,
    /// One line: when to use the skill.
    #[serde(default)]
    pub description: Option<String>,
    /// Save the project's current look into the skill.
    #[serde(default)]
    pub from_project: bool,
    /// Nonempty list of reusable parts to save. Requires from_project.
    #[serde(default)]
    pub only: Option<Vec<String>>,
    #[serde(flatten)]
    pub project: ProjectArg,
}

#[derive(Args, Deserialize, JsonSchema, Default)]
#[serde(default)]
pub struct AgentArgs {
    /// What to ask the agent. Not needed with --models.
    #[arg(required_unless_present = "models")]
    pub prompt: Option<String>,
    /// opencode, claude, codex, antigravity, gemini, grok, qwen, hermes, omp, acp for another ACP
    /// agent set in config.toml, or a provider you gave a key for, such as deepseek. Without it,
    /// the first connected agent that can work.
    #[arg(long = "with")]
    #[serde(rename = "with")]
    pub with: Option<String>,
    /// Model for this run: an id from --models, any id the agent accepts, or `default` for
    /// VeeCut's default (a free model for OpenCode and Antigravity, the agent's choice otherwise).
    /// Without it, the model saved in config.toml.
    #[arg(long)]
    pub model: Option<String>,
    /// Effort for this run: see --models, or `default` for the agent's own effort.
    #[arg(long)]
    pub effort: Option<String>,
    /// List the models and efforts known for the agent (without --with, for every connected one),
    /// then stop.
    #[arg(long)]
    pub models: bool,
    /// Run only this agent: no other connected one goes on when it cannot work.
    #[arg(long)]
    pub no_fallback: bool,
    /// Let the agent design by itself: write files in the project's free-hand/ folder and run
    /// HyperFrames, ffmpeg and scripts, while macOS keeps your recordings, other edits and keys
    /// locked. Claude, Codex and OpenCode, on a Mac. `[agent] free_hand = true` keeps it on.
    #[arg(long)]
    #[serde(default)]
    pub free_hand: bool,
    /// A style or skill of this workspace the agent should follow; repeat for more. It sees no
    /// other one, unless the edit already has it.
    #[arg(long = "skill", value_name = "NAME")]
    #[serde(default)]
    pub skills: Vec<String>,
    /// Also print everything the agent writes: its protocol lines and its error output.
    #[arg(long)]
    pub log: bool,
    /// With -p, the agent is told to work on that project; otherwise it picks the most recently
    /// changed one, as every veecut command does.
    #[command(flatten)]
    #[serde(flatten)]
    pub project: ProjectArg,
}

fn kind_of(s: &str) -> Result<VideoKind> {
    VideoKind::from_slug(s).ok_or_else(|| {
        anyhow!(
            "unknown kind {s:?}; use one of: {}",
            VideoKind::ALL
                .iter()
                .map(|k| k.slug())
                .collect::<Vec<_>>()
                .join(", ")
        )
    })
}

/// The command an edit was asked for with, and what it still needs.
fn complete_command(args: &EditArgs, missing: &recipes::Missing) -> String {
    let (flags, files): (Vec<_>, Vec<_>) =
        (missing.needs.iter()).partition(|need| need.give[0].starts_with("--"));
    let mut words: Vec<String> = vec!["veecut".into(), "edit".into()];
    let path = |path: &PathBuf| recipes::quoted_path(path);
    let text = |word: &String| recipes::quoted(word);
    words.extend(args.files.iter().map(path));
    words.extend(files.iter().flat_map(|need| need.give.iter().map(text)));
    let mut flag = |name: &str, value: Option<String>| {
        words.extend(value.into_iter().flat_map(|value| [name.to_owned(), value]));
    };
    flag("--kind", Some(missing.kind.slug().into()));
    flag("--aspect", args.aspect.as_ref().map(text));
    flag("--music", args.music.as_ref().map(path));
    flag("--voice", args.voice.as_ref().map(path));
    flag("--motion", args.motion.map(|motion| motion.slug().into()));
    flag("--copy", args.copy.as_ref().map(text));
    flag("--name", args.name.as_ref().map(text));
    flag("--hook", args.hook.as_ref().map(text));
    flag("--language", args.language.as_ref().map(text));
    flag("--clips", args.clips.map(|clips| clips.to_string()));
    flag("--about", args.about.as_ref().map(text));
    flag("--picture-style", args.picture_style.as_ref().map(text));
    flag("--skill", args.skill.as_ref().map(text));
    for (name, on) in [
        ("--no-render", args.no_render),
        ("--find", args.find),
        ("--generate-pictures", args.generate_pictures),
    ] {
        words.extend(on.then(|| name.to_owned()));
    }
    if !args.broll.is_empty() {
        words.push("--broll".into());
        words.extend(args.broll.iter().map(path));
    }
    words.extend(flags.iter().flat_map(|need| need.give.iter().map(text)));
    let works = if missing.needs.iter().all(|need| need.found) {
        "This works"
    } else {
        "For example"
    };
    format!("{works}: {}", words.join(" "))
}

fn aspect_of(s: &str) -> Result<Canvas> {
    Canvas::from_aspect(s)
        .ok_or_else(|| anyhow!("unknown aspect {s:?}; use 9:16, 16:9, 4:5 or 1:1"))
}

/// A path as people see it: from the workspace on when it is in there. With "/" on Windows too, which
/// every program takes and no shell changes.
pub(crate) fn rel(ws: &Workspace, path: &Path) -> String {
    // Outputs are resolved before writing; the workspace may still be spelled via a link.
    let inside = path
        .strip_prefix(&ws.root)
        .ok()
        .or_else(|| path.strip_prefix(ws.root.canonicalize().ok()?).ok());
    match inside {
        Some(inside) if cfg!(windows) => inside.display().to_string().replace('\\', "/"),
        _ => inside.unwrap_or(path).display().to_string(),
    }
}

/// `path` made absolute with every existing part resolved, so a symlink cannot hide where a file
/// lands; parts that do not exist yet stay as given.
pub(crate) fn resolved(path: &Path) -> Result<PathBuf> {
    let mut out = PathBuf::new();
    for part in std::path::absolute(path)
        .with_context(|| format!("resolving {}", path.display()))?
        .components()
    {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            // A bare prefix such as `\\?\C:` names the volume device, so only names are looked up.
            Component::Prefix(_) | Component::RootDir => out.push(part),
            Component::Normal(_) => {
                out.push(part);
                match std::fs::symlink_metadata(&out) {
                    Ok(_) => {
                        out = out.canonicalize().with_context(|| {
                            format!(
                                "resolving {}; check that the path and any linked target exist and are readable",
                                out.display()
                            )
                        })?;
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => {
                        return Err(error)
                            .with_context(|| format!("checking path {}", out.display()));
                    }
                }
            }
        }
    }
    Ok(out)
}

/// All command outputs pass the workspace guard, including automatically chosen destinations.
fn output_path(ws: &Workspace, path: &Path) -> Result<PathBuf> {
    ws.check_output(path)?;
    resolved(path).with_context(|| format!("resolving output {}", path.display()))
}

fn frame_output_path(ws: &Workspace, path: &Path) -> Result<PathBuf> {
    let out = output_path(ws, path)?;
    if out.starts_with(resolved(&ws.outbox())?) {
        bail!(
            "check frames cannot be saved in outbox/ ({}); omit --out to use the project's .cache",
            path.display()
        );
    }
    // The command writes a PNG, so it has no business replacing any other kind of file.
    if !out
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("png"))
    {
        bail!(
            "check frames are PNG pictures; {} must end in .png",
            path.display()
        );
    }
    Ok(out)
}

/// Seconds under which a sound without a role is taken for an effect, not for music.
const SHORT_SOUND: f64 = 3.0;

pub(crate) const APPROVAL_IS_HUMAN: &str = "Approving or unflagging footage is your decision: use Studio's Media > Credits or run `veecut sources --approve` in a terminal.";

/// Every asset's id and resolved file; asset paths are relative to the project folder or absolute.
fn asset_files(dir: &Path, p: &Project) -> Result<Vec<(String, PathBuf)>> {
    p.assets
        .iter()
        .map(|a| Ok((a.id.clone(), resolved(&dir.join(&a.path))?)))
        .collect()
}

/// Ops come from agents and scripts, so they may not grant approval, change a flag, delete or
/// replace a source record, or replace the rights table or the whole project. A record covers
/// its asset's file too: ops may not point that asset elsewhere, drop it, or give the file to
/// another asset. Adding a new, unapproved record and editing other source fields still work.
/// `files` is [`asset_files`] before the ops (empty when there were no records).
fn check_rights(
    dir: &Path,
    before: &BTreeMap<String, Source>,
    files: &[(String, PathBuf)],
    list: &[Op],
    after: &Project,
) -> Result<()> {
    let replaces = list.iter().any(|op| {
        let Op::Set { path, .. } = op else {
            return false;
        };
        let keys: Vec<String> = path
            .split('/')
            .skip(1)
            .map(|k| k.replace("~1", "/").replace("~0", "~"))
            .collect();
        match keys.as_slice() {
            [] => true,
            [key] => key.is_empty() || key == "sources",
            [key, id] => key == "sources" && before.contains_key(id),
            _ => false,
        }
    });
    let changed = before.iter().any(|(id, old)| {
        after.sources.get(id).is_none_or(|new| {
            (new.approved && !old.approved)
                || new.flag != old.flag
                || new.flag_reason != old.flag_reason
        })
    }) || after
        .sources
        .iter()
        .any(|(id, new)| new.approved && !before.contains_key(id));
    if replaces || changed {
        bail!(APPROVAL_IS_HUMAN);
    }
    if before.is_empty() {
        return Ok(());
    }
    let now = asset_files(dir, after)?;
    let had = |id: &str, file: &Path| files.iter().any(|(i, f)| i == id && f == file);
    let moved = files
        .iter()
        .filter(|(id, _)| before.contains_key(id))
        .any(|(id, file)| {
            !now.iter().any(|(i, f)| i == id && f == file)
                || now.iter().any(|(i, f)| f == file && i != id && !had(i, f))
        });
    if moved {
        bail!(APPROVAL_IS_HUMAN);
    }
    Ok(())
}

/// Refuses an agent's ops that bring in a file from outside the workspace. What a person put in
/// the project stays there.
fn check_new_files(ws: &Workspace, dir: &Path, before: &[PathBuf], after: &Project) -> Result<()> {
    let new = (after.assets.iter()).filter(|asset| !before.contains(&asset.path));
    let root = resolved(&ws.root)?;
    for asset in new {
        if !resolved(&dir.join(&asset.path))?.starts_with(&root) {
            bail!(
                "{} is outside this workspace; agents can only use files inside it",
                asset.path.display()
            );
        }
    }
    Ok(())
}

/// CLI and MCP share actionable save errors rather than engine-specific file details.
pub(crate) fn project_error(error: anyhow::Error) -> anyhow::Error {
    if error.downcast_ref::<Conflict>().is_some() {
        anyhow!(
            "The project changed while this command ran (another VeeCut command or the editor saved it). Nothing was overwritten. Run the command again."
        )
    } else if let Some(read_only) = error.downcast_ref::<ReadOnly>() {
        anyhow!(
            "Project {} was saved by a newer VeeCut (it uses {}). Update VeeCut to change it.",
            read_only.path.display(),
            read_only.field
        )
    } else {
        error
    }
}

fn project_load_error(error: anyhow::Error, arg: &ProjectArg) -> anyhow::Error {
    let error = project_error(error);
    if arg.project.is_none() {
        // The cause that follows names the file.
        error.context(
            "The most recently changed project cannot be read (run `veecut undo` to go back to the version before its last change, or use `-p NAME` to pick another project)",
        )
    } else {
        error
    }
}

/// A computed `set` must not replace values edited since planning. Array indices also depend
/// on their containing array, so a reordered track cannot silently become another target.
pub(crate) fn apply_computed_ops(
    dir: &Path,
    base: &Project,
    project: &mut Project,
    list: &[Op],
) -> Result<()> {
    if *project != *base {
        let before = serde_json::to_value(base)?;
        let now = serde_json::to_value(&*project)?;
        for op in list {
            // Planned track IDs depend on the IDs already in use.
            if matches!(op, Op::AddTrack { .. })
                && (project.tracks != base.tracks || project.assets != base.assets)
            {
                return Err(Conflict {
                    path: dir.join(PROJECT_FILE),
                }
                .into());
            }
            let Op::Set { path, .. } = op else { continue };
            let mut guard = path.as_str();
            // ponytail: array replacements conflict as a whole; use ID-based ops for finer merges.
            for (index, _) in path.match_indices('/').skip(1) {
                let parent = &path[..index];
                if before.pointer(parent).is_some_and(Value::is_array) {
                    guard = parent;
                    break;
                }
            }
            if before.pointer(guard) != now.pointer(guard) {
                return Err(Conflict {
                    path: dir.join(PROJECT_FILE),
                }
                .into());
            }
        }
    }
    let changed = *project != *base;
    ops::apply_all(project, list).map_err(|error| {
        if changed {
            Conflict {
                path: dir.join(PROJECT_FILE),
            }
            .into()
        } else {
            error
        }
    })?;
    Ok(())
}

/// Asset probing and cut-out rendering work on scratch projects. Save only the collections
/// they changed, guarded against concurrent replacement by `apply_computed_ops`.
pub(crate) fn media_ops(base: &Project, next: &Project) -> Vec<Op> {
    let mut list = Vec::new();
    if base.assets != next.assets {
        list.push(Op::Set {
            path: "/assets".into(),
            value: json!(next.assets),
        });
    }
    if base.sources != next.sources {
        list.push(Op::Set {
            path: "/sources".into(),
            value: json!(next.sources),
        });
    }
    if base.tracks != next.tracks {
        list.push(Op::Set {
            path: "/tracks".into(),
            value: json!(next.tracks),
        });
    }
    list
}

/// The model has validated the canvas; previews still need a bounded allocation at extreme aspects.
fn preview_size(canvas: &Canvas, width: u32) -> Result<(u32, u32)> {
    if width == 0 {
        bail!("frame width must be greater than 0; omit --width to use 540 pixels");
    }
    let scale =
        (width.clamp(64, 3840) as f64 / canvas.width as f64).min(3840.0 / canvas.height as f64);
    Ok((
        (canvas.width as f64 * scale).round().max(1.0) as u32,
        (canvas.height as f64 * scale).round().max(1.0) as u32,
    ))
}

/// A `--range` such as `2.5-8` on a timeline of `length` seconds.
fn section(range: &str, length: f64) -> Result<(f64, f64)> {
    let (from, to) = range
        .match_indices('-')
        .find_map(|(i, _)| {
            let from = range[..i].trim().parse::<f64>().ok()?;
            Some((from, range[i + 1..].trim().parse::<f64>().ok()?))
        })
        .with_context(|| {
            format!("invalid --range {range:?}; use START-END in seconds, like 0-5 (project length {length:.3} s)")
        })?;
    Ok((timeline_time(from, length)?, timeline_time(to, length)?))
}

/// Timeline positions share one boundary across CLI and MCP commands.
fn timeline_time(t: f64, length: f64) -> Result<f64> {
    if !t.is_finite() || t < 0.0 || t > length {
        bail!(
            "invalid time {t}; the project is {length:.3} s long. Choose a finite time from 0 to {length:.3} s."
        );
    }
    Ok(t)
}

fn time(t: f64) -> String {
    let t = t.max(0.0);
    format!("{}:{:04.1}", (t / 60.0) as u64, t % 60.0)
}

/// Items of a track, and things in inbox/, that the text of `status` names. `--json` has all.
const STATUS_ITEMS: usize = 12;

/// One item as `status` names it: its id, its time and what a change to it starts from.
fn item_line(project: &Project, item: &Item) -> String {
    let mut line = format!("{} {}-{}", item.id, time(item.start), time(item.end()));
    let _ = match &item.body {
        ItemBody::Clip(clip) => {
            let file = (project.asset(&clip.asset))
                .and_then(|asset| asset.path.file_name())
                .map_or(clip.asset.as_str().into(), |name| name.to_string_lossy());
            let _ = write!(line, " {file} from {}", time(clip.src_in));
            if clip.speed != 1.0 {
                let _ = write!(line, ", {:.2}x speed", clip.speed);
            }
            if clip.duck {
                line.push_str(", quieter under speech");
            }
            match clip.muted {
                true => write!(line, ", muted"),
                false if clip.volume != 1.0 => write!(line, ", volume {:.2}", clip.volume),
                false => Ok(()),
            }
        }
        ItemBody::Text(text) => write!(
            line,
            " {:?} ({})",
            text.text,
            text.preset.label().to_lowercase()
        ),
        ItemBody::Caption(page) => {
            let words: Vec<&str> = page.words.iter().map(|word| word.text.as_str()).collect();
            write!(line, " {:?}", words.join(" "))
        }
        ItemBody::Shape(shape) => write!(line, " {:?}", shape.kind),
        ItemBody::Adjust(_) => write!(line, " adjustment layer"),
    };
    line
}

/// Pictures of one track that fill the canvas over other pictures, which nobody sees then.
#[derive(serde::Serialize)]
struct Covering {
    track: String,
    items: Vec<String>,
    files: Vec<String>,
    from: f64,
    to: f64,
}

impl Covering {
    fn line(&self) -> String {
        let many = self.items.len();
        format!(
            "{} on {} {} other pictures from {} to {}: {} ({})",
            if many == 1 {
                "1 picture".into()
            } else {
                format!("{many} pictures")
            },
            self.track,
            if many == 1 { "lies over" } else { "lie over" },
            time(self.from),
            time(self.to),
            self.items.join(", "),
            match self.files.as_slice() {
                [file] if many > 1 => format!("all {file}"),
                files => files.join(", "),
            }
        )
    }
}

fn covering(project: &Project) -> Vec<Covering> {
    let fills = |item: &Item| {
        let clip = item.clip().filter(|clip| {
            let whole = clip.mask.is_none() && clip.shape.is_none() && clip.crop.is_none();
            whole && clip.frame.is_none() && clip.opacity >= 1.0
        })?;
        let asset = project.asset(&clip.asset)?;
        (asset.kind == AssetKind::Image).then(|| rel_name(&asset.path))
    };
    let seen = |track: &&Track| {
        matches!(track.kind, TrackKind::Main | TrackKind::Overlay) && !track.hidden
    };
    let tracks: Vec<&Track> = project.tracks.iter().filter(seen).collect();
    let mut found = Vec::new();
    for (at, track) in tracks.iter().enumerate().skip(1) {
        let under: Vec<&Item> = (tracks[..at].iter())
            .flat_map(|track| &track.items)
            .filter(|item| fills(item).is_some())
            .collect();
        let covers = |item: &&Item| {
            let mut under = under.iter();
            under.any(|other| other.start < item.end() - 0.05 && other.end() > item.start + 0.05)
        };
        let items: Vec<&Item> = (track.items.iter())
            .filter(|item| fills(item).is_some())
            .filter(covers)
            .collect();
        let (Some(first), Some(last)) = (items.first(), items.last()) else {
            continue;
        };
        let mut files: Vec<String> = items.iter().filter_map(|item| fills(item)).collect();
        files.sort();
        files.dedup();
        found.push(Covering {
            track: track.name.clone(),
            items: items.iter().map(|item| item.id.clone()).collect(),
            files,
            from: first.start,
            to: last.end(),
        });
    }
    found
}

fn rel_name(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    name.to_string_lossy().into_owned()
}

fn time_ms(t: f64) -> String {
    let ms = (t.max(0.0) * 1000.0).round() as u64;
    format!("{}:{:02}.{:03}", ms / 60_000, ms / 1000 % 60, ms % 1000)
}

/// The words the edit was made from. After starting over, `transcript.json` can be of a newer draft
/// than the one undo went back to.
fn first_words(dir: &Path, project: &Project) -> Result<Transcript> {
    match recipes::heard(dir, project)
        .ok()
        .and_then(|words| words.into_iter().next())
    {
        Some(words) => Ok(words),
        None => Transcript::load(&dir.join("transcript.json")),
    }
}

fn project_transcript(dir: &Path, project: &Project) -> Result<Transcript> {
    let transcript = first_words(dir, project).map_err(|error| {
        let missing = |cause: &std::io::Error| cause.kind() == std::io::ErrorKind::NotFound;
        match error.chain().filter_map(|cause| cause.downcast_ref()).any(missing) {
            true => anyhow!(
                "Nobody has listened to this edit yet. `veecut captions --rebuild` writes down what is said."
            ),
            false => error.context("the words of this edit cannot be read"),
        }
    })?;
    if project.asset(&transcript.asset).is_none() {
        bail!(
            "transcript asset {:?} is not in this project; use a transcript recorded for this project's assets",
            transcript.asset
        );
    }
    Ok(transcript)
}

/// Where the recording says a phrase, and when the edit plays that, if it does. `plays` are the
/// words the edit has.
fn in_recording(plays: &[PlacedWord], found: &PhraseMatch) -> Value {
    let mut plays = plays.iter();
    let plays = plays.find(|word| word.id == found.words[0].id);
    json!({
        "source_start": found.source_start, "source_end": found.source_end,
        "timeline": plays.map(|word| word.timeline_start),
        "said": found.said(), "sentence": found.sentence,
    })
}

/// `veecut transcript-search --source`.
fn search_recording(project: &Project, whole: &Transcript, phrase: &str) -> Result<Out> {
    let (mut found, mut near) = (whole.find_in_recording(phrase)?, Vec::new());
    let mut text = match found.len() {
        0 => {
            near = whole.near_in_recording(phrase);
            match near.len() {
                0 => format!("Nobody says {phrase:?} or anything like it in the recording.\n"),
                _ => format!("Nobody says {phrase:?} in exactly these words. The nearest:\n"),
            }
        }
        1 => "Said once in the recording:\n".into(),
        n => format!("Said {n} times in the recording:\n"),
    };
    let plays = whole.placed_words(project);
    let rows = |found: &[PhraseMatch]| -> Vec<Value> {
        found.iter().map(|m| in_recording(&plays, m)).collect()
    };
    let json = json!({
        "phrase": phrase, "asset": whole.asset, "matches": rows(&found), "near": rows(&near),
    });
    found.append(&mut near);
    for (found, row) in found.iter().zip(rows(&found)) {
        let _ = writeln!(
            text,
            "source {}-{}, {}: {}",
            time_ms(found.source_start),
            time_ms(found.source_end),
            match row["timeline"].as_f64() {
                Some(at) => format!("in the edit at {}", time_ms(at)),
                None => "not in the edit".into(),
            },
            found.sentence
        );
    }
    if !found.is_empty() {
        let _ = writeln!(
            text,
            "Another part goes in with the op add_clip: asset {:?}, src_in and duration.",
            whole.asset
        );
    }
    Ok(Out::new(text, json))
}

/// A workspace plus project lookup.
pub struct Ctx {
    pub ws: Workspace,
}

impl Ctx {
    pub fn open(workspace: Option<&Path>) -> Result<Ctx> {
        let start = match workspace {
            Some(w) => w.to_path_buf(),
            None => std::env::current_dir()?,
        };
        let ws = Workspace::open(&start)?;
        // Else what an agent may read and change would end at any folder it names.
        if let Some(root) = agent::run_workspace()
            && resolved(&ws.root)? != resolved(&root)?
        {
            bail!(
                "{} is another workspace; an agent works only in the one it was started in",
                ws.root.display()
            );
        }
        config::load_dotenv(&ws.root);
        Ok(Ctx { ws })
    }

    /// CLI project paths establish their owning workspace unless --workspace was explicit.
    pub fn open_project(workspace: Option<&Path>, project: Option<&str>) -> Result<Ctx> {
        if workspace.is_none() {
            if let Some(path) = project.map(Path::new).filter(|path| path.exists()) {
                return Self::open(Some(path));
            }
        }
        Self::open(workspace)
    }

    pub fn project(&self, arg: &ProjectArg) -> Result<(PathBuf, Project)> {
        let dir = self.ws.resolve_project(arg.project.as_deref())?;
        let project = Project::load(&dir.join(PROJECT_FILE))
            .map_err(|error| project_load_error(error, arg))?;
        Ok((dir, project))
    }

    /// Which project a command changed, when the command named none and there are several.
    pub(crate) fn unnamed(&self, arg: &ProjectArg, dir: &Path) -> String {
        let several = || self.ws.list_projects().is_ok_and(|all| all.len() > 1);
        if arg.project.is_some() || !several() {
            return String::new();
        }
        let slug = dir.file_name().unwrap_or_default().to_string_lossy();
        let which = match agent::run_project() {
            Some(of_the_run) if resolved(&of_the_run).is_ok_and(|its| its == *dir) => {
                "the project this request is about"
            }
            _ => "the project you worked on last",
        };
        format!("\nThis was {slug}, {which}.")
    }

    /// Rejects a newer format before a command starts downloads or rendering.
    pub(crate) fn writable_project(&self, arg: &ProjectArg) -> Result<(PathBuf, Project)> {
        let dir = self.ws.resolve_project(arg.project.as_deref())?;
        let loaded = self
            .ws
            .load_project(&dir)
            .map_err(|error| project_load_error(error, arg))?;
        if let Access::ReadOnly { field } = loaded.access {
            return Err(project_error(
                ReadOnly {
                    path: dir.join(PROJECT_FILE),
                    field,
                }
                .into(),
            ));
        }
        Ok((dir, loaded.project))
    }

    /// An agent's files must resolve inside the workspace, including symlink targets.
    pub(crate) fn workspace_path(&self, path: &Path) -> Result<PathBuf> {
        let file = resolved(path)?;
        if !file.starts_with(resolved(&self.ws.root)?) {
            bail!(
                "{} is outside this workspace; agents can only use files inside it",
                path.display()
            );
        }
        Ok(file)
    }

    /// Checks a text file to read or an output to write that the caller named. A person may name
    /// any; an agent's command is held to what MCP allows.
    pub(crate) fn check_named(&self, path: &Path) -> Result<()> {
        if in_agent_run() {
            self.workspace_path(path)?;
        }
        Ok(())
    }

    /// Where a sound goes that the caller named. Asked before the sound is made, so that a place
    /// it may not have costs nobody any time.
    pub(crate) fn named_output(&self, path: &Path) -> Result<PathBuf> {
        self.check_named(path)?;
        output_path(&self.ws, path)
    }

    /// [`Ctx::named_output`] for a WAV file.
    pub(crate) fn named_wav(&self, path: &Path) -> Result<PathBuf> {
        let wav = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("wav"));
        anyhow::ensure!(wav, "{} is not a .wav file name", path.display());
        self.named_output(path)
    }

    /// An input file: a path as given, or a name inside inbox/ or the workspace.
    pub(crate) fn input(&self, path: &Path) -> Result<PathBuf> {
        self.find_input(path, Path::is_file)
    }

    /// An input file or a folder of them, by the same names.
    pub(crate) fn input_or_folder(&self, path: &Path) -> Result<PathBuf> {
        self.find_input(path, Path::exists)
    }

    /// A video or picture, or all of them in a folder, by the same names.
    fn pictures(&self, path: &Path) -> Result<Vec<PathBuf>> {
        let found = self.input_or_folder(path)?;
        if !found.is_dir() {
            return Ok(vec![found]);
        }
        let mut files = recipes::folder(&found, true)?;
        files.retain(|file| {
            let kind = media::kind_by_name(file);
            matches!(kind, Some(AssetKind::Video | AssetKind::Image))
        });
        anyhow::ensure!(
            !files.is_empty(),
            "{} has no videos or pictures in it.",
            path.display()
        );
        Ok(files)
    }

    fn find_input(&self, path: &Path, fits: fn(&Path) -> bool) -> Result<PathBuf> {
        for candidate in [
            path.to_path_buf(),
            self.ws.inbox().join(path),
            self.ws.root.join(path),
        ] {
            if fits(&candidate) {
                let found = std::path::absolute(candidate)?;
                // Words and frames of it go to the company whose model the agent is.
                self.check_named(&found)?;
                return Ok(found);
            }
        }
        bail!("{} not found (also looked in inbox/)", path.display())
    }

    /// `veecut edit`: what the voice of a script costs first, when it costs something.
    pub fn edit_command(&self, mut args: EditArgs, progress: &mut dyn FnMut(&str)) -> Result<Out> {
        if let Some(script) = &args.script {
            let voice = args.voice.as_ref();
            let mut script = Speak {
                voice: voice.map(|name| name.to_string_lossy().into_owned()),
                ..Speak::new(self.text_or_file(script.clone())?)
            };
            crate::speak_cmd::agree_to_price(&mut script, args.yes)?;
            args.credits = script.credits;
        }
        self.edit(args, progress)
    }

    pub fn edit(&self, args: EditArgs, progress: &mut dyn FnMut(&str)) -> Result<Out> {
        if args.generate_pictures && in_agent_run() {
            crate::generate_cmd::check_agent_may_spend(&Config::load()?)?;
        }
        let kind = match &args.kind {
            Some(kind) => Some(kind_of(kind)?),
            None if args.about.is_some() => Some(VideoKind::Clips),
            None => args.script.is_some().then_some(VideoKind::Explainer),
        };
        let mut req = EditRequest::new(kind.unwrap_or_default());
        let files: Vec<PathBuf> = (args.files.iter())
            .map(|file| self.input_or_folder(file))
            .collect::<Result<_>>()?;
        for file in &args.broll {
            req.broll.extend(self.pictures(file)?);
        }
        if let Some(music) = &args.music {
            match (self.input(music), music.to_string_lossy().parse()) {
                (Ok(file), _) => req.music = Some(file),
                (Err(_), Ok(bed)) => req.bed = Some(bed),
                (Err(no_file), Err(no_name)) => {
                    let named = music.extension().is_none();
                    return Err(if named { no_name } else { no_file });
                }
            }
        }
        match &args.script {
            Some(script) => {
                let voice = args.voice.as_ref();
                req.script = Some(Speak {
                    voice: voice.map(|name| name.to_string_lossy().into_owned()),
                    download: args.download,
                    credits: args.credits,
                    ..Speak::new(self.text_or_file(script.clone())?)
                });
            }
            None => req.voice = args.voice.as_deref().map(|f| self.input(f)).transpose()?,
        }
        req.motion = args.motion;
        let copy = args.copy.clone();
        req.copy = copy.map(|copy| self.text_or_file(copy)).transpose()?;
        req.canvas = args.aspect.as_deref().map(aspect_of).transpose()?;
        req.name = args.name.clone();
        req.hook = args.hook.clone();
        req.language = args.language.clone();
        if let Some(n) = args.clips {
            req.clips = n;
        }
        req.about = args.about.clone();
        req.render = !args.no_render;
        req.find = args.find;
        req.skill = args.skill.clone();
        req.picture_style = args.generate_pictures.then(|| {
            let style = args.picture_style.clone();
            style.unwrap_or_else(|| generate::DEFAULT_PICTURE_STYLE.into())
        });
        let chosen = recipes::choose(&self.ws, &files, kind, &mut req, progress)?;
        for line in &chosen {
            progress(line);
        }
        if let Some(script) = &mut req.script {
            script.download = args.download;
        }
        let made = recipes::edit(&self.ws, &req, progress, &mut |quote| {
            let mut output = std::io::stderr().lock();
            writeln!(
                output,
                "{} pictures for {} credits (you have {}; {} left today)",
                quote.count, quote.credits, quote.balance, quote.remaining_today
            )?;
            if !crate::generate_cmd::confirm(
                quote.credits,
                args.yes,
                std::io::stdin().is_terminal() && std::io::stderr().is_terminal(),
                &mut std::io::stdin().lock(),
                &mut output,
            )? {
                bail!("Picture generation cancelled; no jobs were created");
            }
            Ok(quote.credits)
        });
        let mut report = made.map_err(|error| match error.downcast_ref() {
            Some(missing) => anyhow!("{error}\n{}", complete_command(&args, missing)),
            None => error,
        })?;
        report.summary.splice(0..0, chosen);
        self.edit_result(&report)
    }

    fn edit_result(&self, report: &recipes::EditReport) -> Result<Out> {
        let mut text = String::new();
        for line in &report.summary {
            let _ = writeln!(text, "- {line}");
        }
        for d in &report.drafts {
            let _ = writeln!(text, "Draft: {}", rel(&self.ws, d));
        }
        let mut slugs = Vec::with_capacity(report.projects.len());
        for p in &report.projects {
            let slug = p
                .file_name()
                .and_then(OsStr::to_str)
                .context("missing recipe project name")?;
            slugs.push(slug);
            let _ = writeln!(text, "Project: {}", rel(&self.ws, p));
            if report.drafts.is_empty() {
                let command = if cfg!(feature = "studio") {
                    "studio"
                } else {
                    "frames"
                };
                let _ = writeln!(
                    text,
                    "  Preview from the workspace: `veecut {command} -p {slug}`"
                );
            }
        }
        if !report.review.is_empty() {
            let _ = writeln!(text, "Needs a look:");
            for r in &report.review {
                let _ = writeln!(text, "- {r}");
                if let Some((_, fix)) = report.fixes.iter().find(|(line, _)| line == r) {
                    let how = crate::fix_cmd::how(fix).replace('\n', "\n  ");
                    let _ = writeln!(text, "  {how}");
                }
            }
        }
        text.push_str(match report.drafts.len() {
            0 => "No draft rendered. Review the timeline before exporting.",
            1 => "Next: watch the draft and note any changes.",
            _ => "Next: watch each draft and note any changes.",
        });
        let mut data = serde_json::to_value(report)?;
        data["project_slugs"] = json!(slugs);
        if !report.fixes.is_empty() {
            let how = |(line, fix): &(String, Fix)| (line.clone(), json!(crate::fix_cmd::how(fix)));
            data["review_help"] = report.fixes.iter().map(how).collect();
        }
        Ok(Out::new(text, data))
    }

    /// Brings files into a project as assets so ops can place them.
    pub fn add(&self, args: AddArgs) -> Result<Out> {
        if args.files.is_empty() {
            bail!("name at least one file to add");
        }
        let role = args
            .role
            .as_deref()
            .map(|r| {
                serde_json::from_value::<AssetRole>(json!(r.trim().to_lowercase())).map_err(|_| {
                    anyhow!(
                        "unknown role {r:?}; use source, broll, music, sfx, voice, image or logo"
                    )
                })
            })
            .transpose()?;
        let (dir, base) = self.writable_project(&args.project)?;
        let mut p = base.clone();
        let mut text = String::new();
        let mut added = Vec::new();
        let mut song = None;
        for file in &args.files {
            let path = self.input(file)?;
            let info = media::probe(&path)?;
            let role = role.unwrap_or(match info.kind {
                AssetKind::Video => AssetRole::Broll,
                AssetKind::Image | AssetKind::Lut => AssetRole::Image,
                AssetKind::Audio if info.duration < SHORT_SOUND => AssetRole::Sfx,
                AssetKind::Audio => AssetRole::Music,
            });
            let name = rel(&self.ws, &path);
            // Music goes under the edit here and now, as it does for recipes and in Studio.
            let playing = role == AssetRole::Music && song.is_none() && recipes::has_content(&p);
            let id = if playing {
                let old = recipes::music(&p).map(|old| old.path.clone());
                recipes::set_music(&self.ws, &mut p, &dir, &path)?;
                let mut line = format!("{name} plays under the whole edit");
                if let Some(old) = old.as_deref().and_then(Path::file_name) {
                    let _ = write!(line, " instead of {}", old.to_string_lossy());
                }
                song = Some(line + ", quieter while someone speaks.");
                let new = recipes::music(&p).context("the music is not on the timeline")?;
                new.id.clone()
            } else {
                self.ws.add_asset(&mut p, &dir, &path, role)?
            };
            let _ = writeln!(
                text,
                "{id}: {name} ({:?}, {role:?}, {:.1} s)",
                info.kind, info.duration
            );
            added.push(json!({
                "id": id, "path": name, "kind": info.kind, "role": role,
                "duration": info.duration, "playing": playing
            }));
        }
        let list = media_ops(&base, &p);
        self.ws
            .edit_project(&dir, |current| {
                apply_computed_ops(&dir, &base, current, &list)
            })
            .map_err(project_error)?;
        // One song plays at a time, so other music only waits in the project.
        let waits = |a: &&Value| a["playing"] == false && (song.is_none() || a["role"] != "music");
        let hint = added.iter().find(waits).and_then(|a| a["id"].as_str());
        text += song.as_deref().unwrap_or_default();
        if let Some(id) = hint {
            if song.is_some() {
                text.push('\n');
            }
            let _ = write!(
                text,
                "Place it with an op, for example {{\"op\":\"add_clip\",\"asset\":\"{id}\",\"start\":5.0,\"duration\":3.0}}"
            );
        }
        Ok(Out::new(text, json!({ "added": added })))
    }

    /// Finds missing media by name and points the project at it again, as one undo step.
    pub fn relink(&self, args: RelinkArgs) -> Result<Out> {
        let (dir, base) = self.writable_project(&args.project)?;
        let mut list = Vec::new();
        let mut text = String::new();
        let report = match (&args.asset, &args.file) {
            (Some(id), Some(file)) => {
                let file = self.input(file)?;
                list.push(self.ws.relink_op(&base, &dir, id, &file)?);
                let _ = writeln!(text, "{id}: {}", rel(&self.ws, &file));
                json!([{ "id": id, "found": file }])
            }
            (None, None) => {
                let folders = if args.folders.is_empty() {
                    vec![self.ws.root.clone()]
                } else {
                    args.folders.clone()
                };
                let found = self.ws.find_missing(&base, &dir, &folders);
                if found.is_empty() {
                    return Ok(Out::new(
                        "Every media file is where the project expects it.",
                        json!({ "relinked": 0, "assets": [] }),
                    ));
                }
                for entry in &found {
                    match (&entry.found, &entry.problem) {
                        (Some(file), _) => {
                            list.push(self.ws.relink_op(&base, &dir, &entry.id, file)?);
                            let _ = writeln!(text, "{}: found {}", entry.id, rel(&self.ws, file));
                        }
                        (None, problem) => {
                            let _ = writeln!(
                                text,
                                "{}: missing {}. {}",
                                entry.id,
                                entry.missing.display(),
                                problem.as_deref().unwrap_or("")
                            );
                        }
                    }
                }
                serde_json::to_value(&found)?
            }
            _ => bail!("--asset and --file go together"),
        };
        if list.is_empty() {
            let _ = write!(
                text,
                "Nothing relinked. Look in another folder with --in DIR, or choose a file with --asset ID --file PATH."
            );
        } else if args.dry_run {
            let _ = write!(text, "Dry run: nothing saved.");
        } else {
            self.ws
                .edit_project(&dir, |current| {
                    apply_computed_ops(&dir, &base, current, &list)
                })
                .map_err(project_error)?;
            let _ = write!(
                text,
                "Relinked {}. `veecut undo` takes it back.",
                list.len()
            );
        }
        Ok(Out::new(
            text.trim_end().to_owned(),
            json!({ "relinked": if args.dry_run { 0 } else { list.len() }, "assets": report }),
        ))
    }

    /// Copies a project to a new folder in projects/; media stays where it is.
    pub fn copy(&self, args: CopyArgs) -> Result<Out> {
        let dir = self.ws.resolve_project(args.project.project.as_deref())?;
        let name = args.name.as_deref().unwrap_or("");
        let copy = if args.for_v3 {
            self.ws.copy_project_for_v3(&dir, name)?
        } else {
            self.ws.copy_project(&dir, name)?
        };
        let slug = copy.file_name().unwrap_or_default().to_string_lossy();
        let mut text = format!(
            "Copied to {}. `veecut do \"YOUR WISH\" -p {slug}` changes the copy; the original stays as it is.",
            rel(&self.ws, &copy)
        );
        let mut result = json!({ "project": rel(&self.ws, &copy), "slug": slug });
        if args.for_v3 {
            let note = "The copy omits style part history. Check caption timing in the older editor before exporting.";
            let _ = write!(text, "\n{note}");
            result["notice"] = json!(note);
        }
        Ok(Out::new(text, result))
    }

    /// What lies in inbox/ and is in no edit yet: a line for people, and every path.
    fn waiting(&self) -> Result<(Option<String>, Vec<String>)> {
        let waiting = self.ws.waiting()?;
        let inbox = self.ws.inbox();
        // A folder counts as one thing, which `veecut edit` takes whole.
        let mut names: Vec<(String, usize)> = Vec::new();
        for path in &waiting {
            let inside = path.strip_prefix(&inbox).unwrap_or(path);
            let mut parts = inside.iter().map(|part| part.to_string_lossy());
            let name = parts.next().unwrap_or_default().into_owned();
            let name = if parts.next().is_some() {
                name + "/"
            } else {
                name
            };
            match names.last_mut() {
                Some((last, files)) if *last == name => *files += 1,
                _ => names.push((name, 1)),
            }
        }
        let more = names.len().saturating_sub(STATUS_ITEMS);
        let mut line: Vec<String> = (names.iter().take(STATUS_ITEMS))
            .map(|(name, files)| match (name.ends_with('/'), files) {
                (true, 1) => format!("{name} (1 file)"),
                (true, files) => format!("{name} ({files} files)"),
                (false, _) => name.clone(),
            })
            .collect();
        line.extend((more > 0).then(|| format!("{more} more")));
        let paths = waiting.iter().map(|path| rel(&self.ws, path)).collect();
        let line = (!line.is_empty()).then(|| format!("Waiting in inbox/: {}", line.join(", ")));
        Ok((line, paths))
    }

    /// `status` before there is an edit: what there is to start with, and how.
    fn first_steps(&self) -> Result<Out> {
        let (line, waiting) = self.waiting()?;
        let next = match (self.ws.newest_inbox_video(), waiting.first()) {
            (Some(video), _) => rel(&self.ws, &video),
            (None, Some(first)) => Path::new(first)
                .parent()
                .map_or_else(|| first.clone(), |folder| folder.display().to_string()),
            (None, None) => {
                return Ok(Out::new(
                    "No projects yet. Put a recording in inbox/ and run `veecut edit`, or run `veecut sample` for a short one to try.",
                    json!({ "project": null, "waiting": waiting }),
                ));
            }
        };
        let next = format!("veecut edit {}", recipes::quoted_path(Path::new(&next)));
        Ok(Out::new(
            format!(
                "No projects yet. {}\nStart with `{next}`",
                line.unwrap_or_default()
            ),
            json!({ "project": null, "waiting": waiting, "next": next }),
        ))
    }

    pub fn status(&self, args: StatusArgs) -> Result<Out> {
        if args.project.project.is_none() && self.ws.list_projects()?.is_empty() {
            return self.first_steps();
        }
        let (dir, p) = self.project(&args.project)?;
        let slug = dir
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let mut text = format!(
            "{} ({}), {}x{} at {} fps, {:.1} s\n",
            p.name,
            p.kind.label(),
            p.canvas.width,
            p.canvas.height,
            p.canvas.fps,
            p.duration()
        );
        let mut tracks = Vec::new();
        for t in &p.tracks {
            let state = match (t.hidden, t.muted) {
                (true, true) => " (hidden, muted)",
                (true, false) => " (hidden)",
                (false, true) => " (muted)",
                (false, false) => "",
            };
            let _ = writeln!(
                text,
                "  {} [{}] {:?}: {} items{state}",
                t.name,
                t.id,
                t.kind,
                t.items.len()
            );
            // Words of captions would be most of the answer, and more than an agent can read at once.
            let mut left_out = None;
            if t.kind == TrackKind::Captions
                && !args.captions
                && let [first, .., last] = t.items.as_slice()
            {
                let _ = writeln!(text, "    {} to {}", first.id, last.id);
                left_out = Some(format!(
                    "{} caption pages, {} to {}: `veecut status --captions` lists them with their words",
                    t.items.len(),
                    first.id,
                    last.id
                ));
            } else if t.kind == TrackKind::Captions {
                for item in &t.items {
                    let _ = writeln!(text, "    {}", item_line(&p, item));
                }
            } else {
                for item in t.items.iter().take(STATUS_ITEMS) {
                    let _ = writeln!(text, "    {}", item_line(&p, item));
                }
                if let more @ 1.. = t.items.len().saturating_sub(STATUS_ITEMS) {
                    let _ = writeln!(text, "    {more} more in `veecut status --json`");
                }
            }
            let listed = if left_out.is_some() {
                &[][..]
            } else {
                &t.items[..]
            };
            let ms = |seconds: f64| (seconds * 1000.0).round() / 1000.0;
            let items: Vec<Value> = listed
                .iter()
                .map(|i| {
                    let what = match &i.body {
                        ItemBody::Clip(c) => json!({
                            "type": "clip", "asset": c.asset, "src_in": c.src_in, "speed": c.speed, "volume": c.volume,
                            "muted": c.muted, "duck": c.duck, "frame": c.frame, "zooms": c.zooms.len(),
                        }),
                        ItemBody::Text(x) => json!({ "type": "text", "text": x.text, "preset": x.preset }),
                        ItemBody::Caption(c) => json!({ "type": "caption", "words": c.words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ") }),
                        ItemBody::Shape(shape) => json!({ "type": "shape", "kind": shape.kind }),
                        ItemBody::Adjust(_) => json!({ "type": "adjust" }),
                    };
                    json!({ "id": i.id, "start": ms(i.start), "duration": ms(i.duration), "item": what })
                })
                .collect();
            let mut track = json!({ "id": t.id, "kind": t.kind, "name": t.name, "muted": t.muted, "hidden": t.hidden, "items": items });
            if let Some(left_out) = left_out {
                track["left_out"] = left_out.into();
            }
            tracks.push(track);
        }
        let covering = covering(&p);
        for on in &covering {
            let _ = writeln!(text, "  {}", on.line());
        }
        let missing: Vec<&str> = veecut_engine::workspace::relink::missing(&p, &dir)
            .into_iter()
            .map(|a| a.id.as_str())
            .collect();
        let offset = |id: &str| p.cameras.get(id).and_then(|camera| camera.offset);
        let mut assets = json!(p.assets);
        for (i, a) in p.assets.iter().enumerate() {
            let camera = offset(&a.id).map(|offset| {
                // In seconds to add to a moment of the talk for the same moment of this camera.
                assets[i]["offset"] = json!(offset);
                format!(" camera, offset {offset:+.2} s")
            });
            let _ = writeln!(
                text,
                "  asset {}: {} ({:?}, {:?}, {:.1} s){}{}",
                a.id,
                a.path.display(),
                a.kind,
                a.role,
                a.duration,
                camera.unwrap_or_default(),
                if missing.contains(&a.id.as_str()) {
                    " MISSING"
                } else {
                    ""
                }
            );
        }
        if !missing.is_empty() {
            let _ = writeln!(
                text,
                "  {} media file(s) missing: run `veecut relink` (or --in DIR) to find them",
                missing.len()
            );
        }
        let _ = writeln!(
            text,
            "  look {:?}; captions {:?} at {:.2} of the height",
            p.look.preset, p.captions.mode, p.captions.position
        );
        if let Some(base) = &p.style {
            let _ = writeln!(text, "  base style: {}", base.name);
        }
        let states = skills::part_states(&self.ws, &p.style_parts);
        let mut style_parts = BTreeMap::new();
        for (part, source) in &p.style_parts {
            let state = states[part];
            let _ = writeln!(text, "  {part}: {} ({})", source.id, state.label());
            style_parts.insert(
                part,
                json!({
                    "id": source.id, "digest": source.digest, "state": state,
                }),
            );
        }
        let mut drafts = Vec::new();
        let mut sections = Vec::new();
        let mut finals = Vec::new();
        for (version, path) in self.ws.project_exports(&slug)? {
            let path = rel(&self.ws, &path);
            let (label, files) = match version {
                ExportName::Draft(_) => ("draft", &mut drafts),
                ExportName::Section(_) => ("section", &mut sections),
                ExportName::Final | ExportName::Named(_) => ("final", &mut finals),
            };
            let _ = writeln!(text, "  {label} {path}");
            files.push(path);
        }
        let settled = |note: &str| veecut_engine::fix::settled(note, &p);
        for m in p.markers.iter().filter(|m| !m.done && !settled(&m.note)) {
            let _ = writeln!(text, "  note at {}: {}", time(m.at), m.note);
        }
        let (line, waiting) = self.waiting()?;
        if let Some(line) = line {
            let _ = writeln!(text, "  {line}");
        }
        let (projects, more_projects) = self.ws.named_projects()?;
        if projects.len() > 1 {
            let others = projects.iter().filter(|other| other.project != slug);
            let others: Vec<String> = others.map(ToString::to_string).collect();
            let more = match more_projects {
                0 => String::new(),
                more => format!(" and {more} more"),
            };
            let _ = writeln!(text, "  other projects: {}{more}", others.join(", "));
        }
        let _ = write!(text, "  folder {}", rel(&self.ws, &dir));
        let json = json!({
            "projects": projects, "more_projects": more_projects,
            "waiting": waiting,
            "project": rel(&self.ws, &dir), "name": p.name, "kind": p.kind, "canvas": p.canvas, "duration": p.duration(),
            "look": p.look, "captions": p.captions, "audio": p.audio, "assets": assets, "tracks": tracks,
            "markers": p.markers, "drafts": drafts, "sections": sections, "finals": finals,
            "transcript": dir.join("transcript.json").is_file(), "missing": missing,
            "base_style": p.style.as_ref().map(|s| &s.name), "style_parts": style_parts,
            "covering": covering,
        });
        Ok(Out::new(text, json))
    }

    /// The edit for another editor. A default name never replaces an earlier hand-off.
    pub fn handoff(&self, args: HandoffArgs) -> Result<Out> {
        let (dir, project) = self.project(&args.project)?;
        let out = match args.out {
            Some(out) => {
                if out.extension().is_none_or(|end| end != "fcpxml") {
                    bail!("--out must end in .fcpxml, for example outbox/my-edit.fcpxml");
                }
                self.check_named(&out)?;
                out
            }
            None => {
                let name = dir.file_name().unwrap_or_default().to_string_lossy();
                (1..)
                    .map(|n| match n {
                        1 => self.ws.outbox().join(format!("{name}.fcpxml")),
                        n => self.ws.outbox().join(format!("{name}-{n}.fcpxml")),
                    })
                    .find(|out| !out.exists() && !out.with_extension("srt").exists())
                    .expect("a free name")
            }
        };
        let saved = handoff::save(&project, &dir, &out)?;
        let mut text = format!(
            "Saved {}. Import it in Final Cut Pro or DaVinci Resolve.",
            rel(&self.ws, &saved.fcpxml)
        );
        if let Some(srt) = &saved.srt {
            let _ = write!(text, "\nCaptions: {}", rel(&self.ws, srt));
        }
        if !saved.left_out.is_empty() {
            let _ = write!(text, "\nStays in VeeCut: {}", saved.left_out.join(", "));
        }
        Ok(Out::new(
            text,
            json!({
                "path": rel(&self.ws, &saved.fcpxml),
                "captions": saved.srt.as_deref().map(|srt| rel(&self.ws, srt)),
                "left_out": saved.left_out,
            }),
        ))
    }

    pub fn transcript(&self, args: TranscriptArgs) -> Result<Out> {
        let (dir, p) = self.project(&args.project)?;
        if args.srt || args.vtt {
            let text = if args.srt {
                captions::to_srt(&p)
            } else {
                captions::to_vtt(&p)
            };
            return Ok(Out::new(text.clone(), json!({ "text": text })));
        }
        let t = first_words(&dir, &p)
            .context("this project has no transcript; `veecut captions --rebuild` makes one")?;
        // Only a clip has less than its recording.
        let whole = || (p.kind == VideoKind::Clips).then(|| recipes::whole(&dir, &t));
        let (t, more) = match args.source {
            true => (whole().flatten().unwrap_or(t), false),
            false => {
                let more = whole().flatten().is_some();
                (t, more)
            }
        };
        if args.raw {
            return Ok(Out::new(
                serde_json::to_string_pretty(&t)?,
                serde_json::to_value(&t)?,
            ));
        }
        let mut text =
            String::from("timeline_start  timeline_end  source_start  source_end  sentence\n");
        let mut rows = Vec::new();
        // The whole recording also has the words that were cut out of a sentence.
        let recorded = args.source.then(|| t.sentences());
        for (at, mut s) in t.as_edited(&p).into_iter().enumerate() {
            if let Some(recorded) = &recorded {
                s.text.clone_from(&recorded[at].text);
            }
            let (start, end) = s.timeline.unzip();
            let _ = writeln!(
                text,
                "{:>14}  {:>12}  {:>12}  {:>10}  {}",
                start.map(time_ms).unwrap_or_else(|| "(cut)".into()),
                end.map(time_ms).unwrap_or_else(|| "(cut)".into()),
                time_ms(s.source.0),
                time_ms(s.source.1),
                s.text
            );
            rows.push(json!({
                "timeline_start": start, "timeline_end": end,
                "source_start": s.source.0, "source_end": s.source.1,
                "text": s.text
            }));
        }
        if more {
            text.push_str("This is the part the clip was made from. `veecut transcript --source` has the whole recording.\n");
        }
        Ok(Out::new(
            text,
            json!({ "asset": t.asset, "language": t.language, "sentences": rows, "more_recorded": more }),
        ))
    }

    pub fn transcript_search(&self, args: TranscriptSearchArgs) -> Result<Out> {
        let (dir, p) = self.project(&args.project)?;
        let transcript = project_transcript(&dir, &p)?;
        if args.source {
            let whole = recipes::whole(&dir, &transcript).unwrap_or(transcript);
            return search_recording(&p, &whole, &args.phrase);
        }
        let matches = transcript.find_phrase(&p, &args.phrase)?;
        let (mut near, mut recorded) = (Vec::new(), Vec::new());
        if matches.is_empty() {
            near = transcript.near_phrase(&p, &args.phrase);
            let whole = recipes::whole(&dir, &transcript);
            let whole = whole.as_ref().unwrap_or(&transcript);
            recorded = whole.find_in_recording(&args.phrase)?;
        }
        let mut text = match (matches.len(), near.len()) {
            (0, _) if !recorded.is_empty() => {
                let at: Vec<String> = recorded.iter().map(|m| time(m.source_start)).collect();
                format!(
                    "Nobody says {:?} in this edit; the recording says it at {}. `veecut transcript-search {} --source` has the sentences.\n",
                    args.phrase,
                    at.join(", "),
                    recipes::quoted(&args.phrase)
                )
            }
            (0, 0) => format!(
                "Nobody says {:?} or anything like it in this edit.\n",
                args.phrase
            ),
            (0, _) => format!(
                "Nobody says {:?} in exactly these words. The nearest:\n",
                args.phrase
            ),
            (n, _) => format!("{n} exact phrase matches.\n"),
        };
        for found in matches.iter().chain(&near) {
            let _ = writeln!(
                text,
                "{}: timeline {}-{}, source {}-{}: {}",
                if matches.is_empty() {
                    format!("{:?}", found.said())
                } else {
                    found.occurrence.to_string()
                },
                time_ms(found.timeline_start),
                time_ms(found.timeline_end),
                time_ms(found.source_start),
                time_ms(found.source_end),
                found.sentence
            );
        }
        if let Some(first) = near.first() {
            let _ = writeln!(
                text,
                "To cut one, use its own words: veecut cut-phrase {} --occurrence {}",
                recipes::quoted(&first.said()),
                first.occurrence
            );
        }
        Ok(Out::new(
            text,
            json!({
                "phrase": args.phrase, "matches": matches, "near": near,
                "recording": recorded.iter().map(|m| in_recording(&[], m)).collect::<Vec<_>>(),
            }),
        ))
    }

    pub fn cut_phrase(&self, args: CutPhraseArgs) -> Result<Out> {
        let dir = self.ws.resolve_project(args.project.project.as_deref())?;
        let cut = self
            .ws
            .edit_project(&dir, |p| {
                let transcript = project_transcript(&dir, p)?;
                transcript.cut_phrase(p, &args.phrase, args.occurrence)
            })
            .map_err(project_error)?;
        Ok(Out::new(
            format!(
                "Cut phrase occurrence {}. Saved; `veecut undo` restores this change.{}",
                cut.cut.occurrence,
                self.unnamed(&args.project, &dir)
            ),
            serde_json::to_value(&cut)?,
        ))
    }

    pub fn ops(&self, args: OpsArgs) -> Result<Out> {
        let input = match (&args.file, args.ops.as_deref()) {
            (Some(f), _) => {
                std::fs::read_to_string(f).with_context(|| format!("reading {}", f.display()))?
            }
            (None, Some("-")) => std::io::read_to_string(std::io::stdin())?,
            (None, Some(s)) => s.to_string(),
            (None, None) => bail!(
                "give the ops as JSON, with --file, or `-` for standard input; `veecut schema` shows them"
            ),
        };
        self.apply_ops(&input, &args.project)
    }

    /// Applies ops given as JSON text; MCP calls this directly, so it never reads files or stdin.
    pub(crate) fn apply_ops(&self, input: &str, project: &ProjectArg) -> Result<Out> {
        // Behind what went wrong, so that nobody has to guess a name.
        let known = |error: anyhow::Error| {
            anyhow!("{error:#}\n`veecut schema` lists every op with its fields.")
        };
        let list = ops::parse_ops(input).map_err(known)?;
        if list.is_empty() {
            bail!("no operations were given; `veecut schema` shows the available operations");
        }
        let dir = self.ws.resolve_project(project.project.as_deref())?;
        let (done, before, after) = self
            .ws
            .edit_project(&dir, |p| {
                let before = p.clone();
                let files = if before.sources.is_empty() {
                    Vec::new()
                } else {
                    asset_files(&dir, p)?
                };
                let done = ops::apply_all(p, &list).map_err(known)?;
                let touched: Vec<String> = done.iter().flat_map(|d| d.items.clone()).collect();
                ops::check_starts(&before, p, &touched)?;
                check_rights(&dir, &before.sources, &files, &list, p)?;
                if in_agent_run() {
                    let had: Vec<PathBuf> = before.assets.iter().map(|a| a.path.clone()).collect();
                    check_new_files(&self.ws, &dir, &had, p)?;
                }
                if p.canvas != before.canvas {
                    // In another shape, a clip that follows somebody shows its whole picture again.
                    *p = derive::let_go(&self.ws, &dir, p)?.0;
                }
                Ok((done, before, p.clone()))
            })
            .map_err(project_error)?;
        let duration = after.duration();
        if after == before {
            return Ok(Out::new(
                "Nothing changed.",
                json!({ "applied": [], "duration": duration, "changed": false, "caption_layout": null }),
            ));
        }
        let mut text = String::new();
        for d in &done {
            let _ = writeln!(text, "- {}", d.summary);
        }
        let touched: Vec<String> = done.iter().flat_map(|d| d.items.clone()).collect();
        let covered = graphics::covered_faces(&after, &touched);
        for on in &covered {
            let _ = write!(
                text,
                "{} covers the speaker's face from {} to {}.",
                on.item,
                time(on.start),
                time(on.end)
            );
            let _ = match &on.fix {
                Some(fix) => writeln!(text, " To move it off: {}", serde_json::to_string(fix)?),
                None => writeln!(text, " The face leaves no room for it at this size."),
            };
        }
        let covered_texts = graphics::covered_texts(&after, &touched);
        for on in &covered_texts {
            let _ = write!(
                text,
                "{} lies over {} ({:?}) from {} to {}.",
                on.item,
                on.over,
                on.says,
                time(on.start),
                time(on.end)
            );
            let _ = match &on.fix {
                Some(fix) => writeln!(text, " To move it off: {}", serde_json::to_string(fix)?),
                None => writeln!(text, " Give them different times, or take one off."),
            };
        }
        let black = ops::without_picture(&after);
        if !before.main().items.is_empty() && after.main().items.is_empty() {
            let _ = writeln!(
                text,
                "No clip is left on the main track. `veecut undo` brings back what was there."
            );
        } else if black > ops::without_picture(&before).max(0.0) + 0.05 {
            let _ = writeln!(
                text,
                "The video is {duration:.1} s long now, and the last {black:.1} s have no picture."
            );
        }
        let mut graphics = Graphics::new();
        graphics.load_project_fonts(&after, &dir);
        let news = graphics::caption_news(&mut graphics, &before, &after, 3);
        let (layout, notes) = news.unzip();
        for note in notes.into_iter().flatten() {
            let _ = writeln!(text, "{note}");
        }
        let _ = write!(
            text,
            "Saved. Studio previews the change; `veecut frame` checks a still.{}",
            self.unnamed(project, &dir)
        );
        Ok(Out::new(
            text,
            json!({ "applied": done, "duration": duration, "changed": true,
                "without_picture": black.max(0.0), "caption_layout": layout, "covered_faces": covered, "covered_texts": covered_texts }),
        ))
    }

    /// Recovery must resolve the folder without parsing the damaged current project.
    pub fn undo(&self, args: UndoArgs, redo: bool) -> Result<Out> {
        let dir = self.ws.resolve_project(args.project.project.as_deref())?;
        let step = || match redo {
            true => self.ws.redo(&dir),
            false => self.ws.undo(&dir),
        };
        let mut p = step().map_err(project_error)?;
        let mut done = 1;
        while done < args.times.map_or(1, NonZeroUsize::get) {
            // Fewer changes than asked for are all of them.
            let Ok(next) = step() else { break };
            (p, done) = (next, done + 1);
        }
        let word = if redo { "Redid" } else { "Undid" };
        let which = match done {
            1 => "the last change".to_owned(),
            done => format!("the last {done} changes"),
        };
        Ok(Out::new(
            format!(
                "{word} {which}; the project is {:.1} s long.{}",
                p.duration(),
                self.unnamed(&args.project, &dir)
            ),
            json!({ "duration": p.duration(), "changes": done }),
        ))
    }

    /// Plans or applies an installed skill's look. Applying saves one undo step.
    pub fn skill_apply(&self, args: SkillsApplyArgs, confine_slot_paths: bool) -> Result<Out> {
        let SkillsApplyArgs {
            name,
            vars,
            slots,
            dry_run,
            only,
            project,
        } = args;
        let skill = skills::installed_skill(&self.ws, &name)?;
        if !skill.has_look {
            bail!(
                "{name} has no {} look pack: it is an agent-only skill. Read its SKILL.md and use `veecut ops`",
                look::LOOK_FILE
            );
        }
        let (dir, p) = if dry_run {
            self.project(&project)?
        } else {
            self.writable_project(&project)?
        };
        let mut input = look::ApplyInput { vars, slots };
        if !input.slots.is_empty() {
            let pack = look::load(&skill.dir)?;
            for (name, values) in &mut input.slots {
                if !pack.slots.get(name).is_some_and(|slot| {
                    matches!(slot.kind, look::SlotKind::Image | look::SlotKind::Images)
                }) {
                    continue;
                }
                for value in values {
                    if p.asset(value).is_some() {
                        continue;
                    }
                    if confine_slot_paths {
                        self.workspace_path(&dir.join(value.as_str()))?;
                        continue;
                    }
                    if Path::new(value.as_str()).is_relative() {
                        *value = std::path::absolute(value.as_str())
                            .with_context(|| {
                                format!("resolving {value:?} for image slot {name:?}")
                            })?
                            .into_os_string()
                            .into_string()
                            .map_err(|_| anyhow!("image slot {name:?}: path is not valid UTF-8"))?;
                    }
                    match std::fs::metadata(value.as_str()) {
                        Ok(meta) if meta.is_file() => {}
                        Ok(_) => bail!("image slot {name:?}: {value:?} is not a file"),
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                            bail!("image slot {name:?}: file not found: {value:?}");
                        }
                        Err(e) => {
                            return Err(e).with_context(|| {
                                format!("reading {value:?} for image slot {name:?}")
                            });
                        }
                    }
                }
            }
        }
        if let Some(part) = only.as_deref() {
            let list = look::section_plan(&self.ws, &p, &dir, &skill.dir, part)?;
            if dry_run {
                return Ok(Out::new(
                    format!(
                        "Dry run for {name}'s {part}: {} planned changes.",
                        list.len()
                    ),
                    json!({ "only": part, "ops": list.len() }),
                ));
            }
            let changes = list.len();
            self.save_look_ops(&dir, &p, &list)?;
            return Ok(Out::new(
                format!(
                    "Used {name}'s {part} ({changes} changes); nothing else changed. `veecut undo` takes it back."
                ),
                json!({ "applied": name, "only": part, "changes": changes }),
            ));
        }
        if dry_run {
            let report = look::plan_report(&self.ws, &p, &dir, &skill.dir, &input)?;
            let json = serde_json::to_value(&report)?;
            let mut text = format!("Dry run for {name}: {} planned changes.", report.ops);
            for (index, trigger) in report.triggers.iter().enumerate() {
                let on = json["triggers"][index]["on"].as_str().unwrap_or("trigger");
                let count = trigger.firings.len();
                let unit = if count == 1 { "firing" } else { "firings" };
                let _ = write!(text, "\n  {on} / {}: {count} {unit}", trigger.template);
                for (index, at) in trigger.firings.iter().enumerate() {
                    let separator = if index == 0 { " at " } else { ", " };
                    let _ = write!(text, "{separator}{at:.3}s");
                }
            }
            return Ok(Out::new(text, json));
        }
        let pack = look::load(&skill.dir)?;
        let list = look::ops_for_with_input(&self.ws, &p, &dir, &skill.dir, &pack, &input)?;
        let changes = list.len();
        self.save_look_ops(&dir, &p, &list)?;
        Ok(Out::new(
            format!(
                "Applied look {name} ({changes} changes). `veecut undo` takes it back; `veecut frame` checks a still."
            ),
            json!({ "applied": name, "changes": changes }),
        ))
    }

    /// Saves a planned look as one undo step, refusing it if it breaks a rights check.
    fn save_look_ops(&self, dir: &Path, base: &Project, list: &[Op]) -> Result<()> {
        ops::apply_all(&mut base.clone(), list)?;
        self.ws
            .edit_project(dir, |current| {
                let before = current.sources.clone();
                let files = if before.is_empty() {
                    Vec::new()
                } else {
                    asset_files(dir, current)?
                };
                apply_computed_ops(dir, base, current, list)?;
                check_rights(dir, &before, &files, &[], current)
            })
            .map_err(project_error)
    }

    /// Scaffolds an own skill, blank or from the project's current look.
    pub fn skill_new(
        &self,
        name: &str,
        description: Option<&str>,
        from_project: bool,
        only: Option<&[String]>,
        project: &ProjectArg,
    ) -> Result<Out> {
        if only.is_some() && !from_project {
            bail!(
                "Choose a project with --from-project (from_project: true) to save selected parts."
            );
        }
        let pack = if from_project {
            let (dir, source) = self.project(project)?;
            Some(match only {
                Some(parts) => look::MixCapture::new(&self.ws, &source, &dir).select(parts)?,
                None => look::capture(&source),
            })
        } else {
            None
        };
        let sections = pack
            .as_ref()
            .map(look::LookPack::sections)
            .unwrap_or_default();
        let detail = if only.is_some() {
            format!(
                " Saved only {}. Other parts stay untouched when applied.",
                sections.join(", ")
            )
        } else {
            String::new()
        };
        let description = description.unwrap_or("My VeeCut look");
        let dir = skills::new_skill(&self.ws, name, description, pack)?;
        Ok(Out::new(
            format!(
                "Created skill {name} in {}.{detail} Check with `veecut skills check {name}` and apply with `veecut skills apply {name} -p <project>`.",
                rel(&self.ws, &dir)
            ),
            json!({ "name": name, "dir": rel(&self.ws, &dir), "from_project": from_project,
                "parts_only": only.is_some(), "sections": sections }),
        ))
    }

    pub fn render(&self, args: RenderArgs, progress: &mut dyn FnMut(&str)) -> Result<Out> {
        let (dir, mut p) = self.project(&args.project)?;
        // A final render refuses flagged found files nobody approved; drafts are never blocked.
        if args.final_ {
            veecut_engine::footage::check_final(&p)?;
        }
        let range = args.range.as_deref();
        let range = range.map(|r| section(r, p.duration())).transpose()?;
        if let Some(file) = &args.audio {
            if args.out.is_some() || args.aspect.is_some() {
                bail!("`audio` saves the sound alone; remove `out` and `aspect`");
            }
            return self.render_sound(&dir, &p, file, range, progress);
        }
        let slug = dir
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let mut suffix = String::new();
        let mut canvas = p.canvas.clone();
        if let Some(a) = &args.aspect {
            let shape = aspect_of(a)?;
            suffix = format!("-{}", shape.aspect_name().replace(':', "x"));
            (canvas.width, canvas.height) = (shape.width, shape.height);
        }
        let quality = if args.final_ {
            Quality::Final
        } else {
            Quality::Draft
        };
        let mut opts = RenderOptions::for_canvas(&canvas, quality);
        opts.replace_existing = range.is_none() && (args.final_ || args.out.is_some());
        opts.range = range;
        if range.is_some() {
            suffix.push_str("-section");
        }
        let custom = args.out.is_some();
        let out = match args.out {
            Some(path) => {
                self.check_named(&path)?;
                path
            }
            None if args.final_ && opts.range.is_none() => {
                self.ws.outbox().join(format!("{slug}-final{suffix}.mp4"))
            }
            None => {
                let mut next = self.ws.next_draft_path(&slug)?;
                if !suffix.is_empty() {
                    let mut stem = next.file_stem().expect("numbered draft").to_owned();
                    stem.push(suffix);
                    stem.push(".mp4");
                    next.set_file_name(stem);
                }
                next
            }
        };
        let out = output_path(&self.ws, &out)?;
        if opts.range.is_some() && custom {
            let name = out.file_name().unwrap_or_default().to_ascii_lowercase();
            let reserved = name
                .to_str()
                .and_then(|name| name.strip_suffix(".mp4"))
                .and_then(ExportName::from_stem);
            if matches!(
                reserved,
                Some((_, ExportName::Final | ExportName::Draft(_)))
            ) && out.parent() == Some(resolved(&self.ws.outbox())?.as_path())
            {
                bail!(
                    "{} is a full-video name in outbox/. Omit --out to save a numbered section.",
                    out.display()
                );
            }
            if out.try_exists()? {
                bail!(
                    "{} already exists. A section needs a new file. Omit --out or choose a new name.",
                    out.display()
                );
            }
        }
        if !out.extension().and_then(OsStr::to_str).is_some_and(|ext| {
            ["mp4", "mov", "mkv"]
                .iter()
                .any(|supported| ext.eq_ignore_ascii_case(supported))
        }) {
            bail!(
                "cannot render to {}; choose a file name ending in .mp4, .mov or .mkv",
                out.display()
            );
        }
        let mut warnings = Vec::new();
        if (p.canvas.width, p.canvas.height) != (canvas.width, canvas.height) {
            // A copy, changed like asking for that shape changes it: a screen stays whole, faces and
            // captions keep their place.
            let scene = Scene {
                ws: &self.ws,
                project: &p,
                file: &dir.join(PROJECT_FILE),
                at: 0.0,
                selection: &[],
            };
            let inputs = Inputs::from([("shape".to_string(), canvas.aspect_name())]);
            let stop = Default::default();
            let done = actions::run("change_shape", &inputs, &scene, progress, &stop)?;
            warnings = done.warnings;
            p = done.project;
        }
        let mut last = -1.0;
        let report = render::export(&p, &dir, &out, &opts, &mut |pr| {
            if pr.total > 0.0 && pr.done - last >= pr.total / 10.0 {
                last = pr.done;
                progress(&format!("{} {:.0}%", pr.stage, 100.0 * pr.done / pr.total));
            }
            true
        })
        .with_context(|| format!("writing render {}", out.display()))?;
        // Export measured the sound already; this decodes only the picture.
        let check = qa::check_with(&out, report.loudness)?;
        let path = rel(&self.ws, &out);
        let mut text = match opts.range {
            Some((from, to)) => format!("Rendered section {from}–{to} s to "),
            None => String::from("Rendered "),
        };
        let _ = write!(
            text,
            "{path} ({:.1} s, {}x{}) in {:.1} s.",
            report.duration, report.width, report.height, report.seconds_taken
        );
        for problem in warnings.iter().chain(&check.problems) {
            let _ = write!(text, "\nCheck: {problem}");
        }
        Ok(Out::new(
            text,
            json!({ "path": path, "duration": report.duration, "width": report.width, "height": report.height,
                "range": opts.range.map(|(from, to)| json!({ "from": from, "to": to })), "qa": check }),
        ))
    }

    /// `veecut render --audio`: the sound of the edit, or of a part of it, in a file of its own.
    fn render_sound(
        &self,
        dir: &Path,
        p: &Project,
        file: &Path,
        range: Option<(f64, f64)>,
        progress: &mut dyn FnMut(&str),
    ) -> Result<Out> {
        let out = self.named_output(file)?;
        progress("Making the sound");
        let report = render::export_sound(p, dir, &out, range, range.is_none(), &mut |_| true)?;
        let path = rel(&self.ws, &out);
        let loudness = report.loudness.and_then(|l| l.integrated_lufs);
        let mut text = format!(
            "Saved the sound to {path} ({:.1} s) in {:.1} s.",
            report.duration, report.seconds_taken
        );
        if let Some(lufs) = loudness {
            let _ = write!(text, " It is {lufs:.1} LUFS loud.");
        }
        Ok(Out::new(
            text,
            json!({ "path": path, "duration": report.duration,
                "range": range.map(|(from, to)| json!({ "from": from, "to": to })),
                "integrated_lufs": loudness,
                "true_peak_db": report.loudness.and_then(|l| l.true_peak_db) }),
        ))
    }

    pub fn frame(&self, args: FrameArgs) -> Result<Out> {
        let (dir, p) = self.project(&args.project)?;
        timeline_time(args.at, p.duration())?;
        let (width, height) = preview_size(&p.canvas, args.width.unwrap_or(540))?;
        if let Some(out) = &args.out {
            self.check_named(out)?;
        }
        let out = frame_output_path(
            &self.ws,
            &args
                .out
                .unwrap_or_else(|| dir.join(".cache").join(format!("frame-{:.2}.png", args.at))),
        )?;
        let pixmap = render::render_frame(&p, &dir, args.at, width, height)?;
        let png = pixmap.encode_png().context("encoding the frame")?;
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("creating output folder {}", parent.display()))?;
        }
        fsutil::write_atomic(&out, &png)
            .with_context(|| format!("writing frame {}; choose a writable file", out.display()))?;
        let mut graphics = Graphics::new();
        graphics.load_project_fonts(&p, &dir);
        let placement = graphics.caption_placement_at(&p, args.at);
        let mut text = format!(
            "Frame at {} saved to {}",
            time(args.at),
            rel(&self.ws, &out)
        );
        if let Some(page) = &placement {
            let _ = write!(
                text,
                "\nCaption: requested y={:.3}, {} box x={:.3} y={:.3} w={:.3} h={:.3}, size={:.3}, safe-area clamp={}, face={:?}, detection gaps={}.",
                page.requested,
                if page.face == FaceFit::Hidden {
                    "hidden; proposed"
                } else {
                    "drawn"
                },
                page.bounds.x,
                page.bounds.y,
                page.bounds.w,
                page.bounds.h,
                page.size,
                page.clamped,
                page.face,
                page.face_gaps
            );
        }
        let mut o = Out::new(
            text,
            json!({ "path": rel(&self.ws, &out), "at": args.at, "caption_placement": placement }),
        );
        o.png = Some(png);
        Ok(o)
    }

    pub fn frames(&self, args: FramesArgs) -> Result<Out> {
        let (dir, p) = self.project(&args.project)?;
        if let Some(out) = &args.out {
            self.check_named(out)?;
        }
        let out = frame_output_path(
            &self.ws,
            &args
                .out
                .unwrap_or_else(|| dir.join(".cache").join("frames.png")),
        )?;
        let length = p.duration();
        if length <= 0.0 {
            bail!("the project is empty");
        }
        let every = args.every.unwrap_or((length / 12.0).max(0.5));
        if !every.is_finite() || every <= 0.0 {
            bail!(
                "invalid --every {every}; choose a finite interval greater than 0 (project length {length:.3} s)"
            );
        }
        let every = every.max(0.1);
        let first = if every >= length { 0.0 } else { every / 2.0 };
        let times: Vec<f64> = (0..36)
            .map(|i| first + i as f64 * every)
            .take_while(|t| *t < length)
            .collect();
        let vertical = p.canvas.height > p.canvas.width;
        let (w, cols) = if vertical {
            (216u32, 6usize)
        } else {
            (320u32, 4usize)
        };
        let (w, h) = preview_size(&p.canvas, w)?;
        let rows = times.len().div_ceil(cols);
        let gap = 4u32;
        let mut sheet = image::RgbaImage::from_pixel(
            cols as u32 * (w + gap) + gap,
            rows as u32 * (h + gap) + gap,
            image::Rgba([24, 24, 24, 255]),
        );
        for (n, &t) in times.iter().enumerate() {
            let frame = render::render_frame(&p, &dir, t, w, h)?;
            let tile = image::RgbaImage::from_raw(w, h, frame.data().to_vec())
                .context("frame size mismatch")?;
            let (x, y) = (
                (n % cols) as u32 * (w + gap) + gap,
                (n / cols) as u32 * (h + gap) + gap,
            );
            image::imageops::overlay(&mut sheet, &tile, x as i64, y as i64);
        }
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("creating output folder {}", parent.display()))?;
        }
        let mut encoded = std::io::Cursor::new(Vec::new());
        sheet
            .write_to(&mut encoded, image::ImageFormat::Png)
            .context("encoding the contact sheet")?;
        let png = encoded.into_inner();
        fsutil::write_atomic(&out, &png).with_context(|| {
            format!(
                "writing contact sheet {}; choose a writable file",
                out.display()
            )
        })?;
        let legend: Vec<String> = times.iter().map(|t| time(*t)).collect();
        let mut o = Out::new(
            format!(
                "{} frames, {} per row, left to right: {}\nSaved to {}",
                times.len(),
                cols,
                legend.join(", "),
                rel(&self.ws, &out)
            ),
            json!({ "path": rel(&self.ws, &out), "times": times, "columns": cols }),
        );
        o.png = Some(png);
        Ok(o)
    }

    pub fn captions(&self, args: CaptionsArgs) -> Result<Out> {
        if args.keep_matching && !args.rebuild {
            bail!("--keep-matching only works with --rebuild");
        }
        if args.import.is_some() && args.rebuild {
            bail!("--import and --rebuild both replace the captions; use one of them");
        }
        if args.second && args.import.is_none() {
            bail!("--second needs --import with the subtitles to show");
        }
        let subtitles = args.import.as_deref().map(|given| {
            // An agent that cannot write files sends the text itself.
            if given.contains("-->") {
                return Ok(given.to_owned());
            }
            self.ws.check_words(Path::new(given))?;
            subtitles::open(Path::new(given))
        });
        let subtitles = subtitles.transpose()?;
        let dir = self.ws.resolve_project(args.project.project.as_deref())?;
        if args.rebuild {
            // An edit made by hand has no words yet. Listening can take minutes, so it is done
            // before the project is locked.
            let (_, project) = self.writable_project(&args.project)?;
            if recipes::unheard(&dir, &project)? {
                recipes::listen(&self.ws, &dir, &project, &Default::default(), &mut |line| {
                    eprintln!("{line}")
                })?;
            }
        }
        self.ws.edit_project(&dir, |p| {
            let before = p.captions.mode;
            if let Some(m) = &args.mode {
                let mode = serde_json::from_value::<CaptionMode>(json!(m.replace('-', "_")))
                    .map_err(|_| anyhow!("unknown caption mode {m:?}; use word_pop, highlight, pills, subtitle or off"))?;
                ops::apply(p, &Op::Set {
                    path: "/captions/mode".into(),
                    value: json!(mode),
                })?;
            }
            let has_pages = p
                .tracks
                .iter()
                .any(|t| t.kind == TrackKind::Captions && !t.items.is_empty());
            let mut text = format!("Captions: {:?}", p.captions.mode);
            let mut rebuilt = Value::Null;
            let mut imported = Value::Null;
            if let Some(given) = &subtitles {
                let (changes, lines, late) = if args.second {
                    let (changes, lines) = subtitles::second_line(p, &dir, given)?;
                    (changes, lines, 0)
                } else {
                    let found = subtitles::import(p, given)?;
                    let lines = found.pages.len();
                    (subtitles::import_ops(p, found.pages)?, lines, found.late)
                };
                ops::apply_all(p, &changes)?;
                let place = if args.second { " as a second line" } else { "" };
                text = format!("Captions: {:?}, imported {lines} lines{place}", p.captions.mode);
                if late > 0 {
                    let _ = write!(text, ". {late} after the end of the edit were left out");
                }
                imported = json!({ "lines": lines, "late": late, "second": args.second });
            } else if args.rebuild
                || (!has_pages && before == CaptionMode::Off && p.captions.mode != CaptionMode::Off)
            {
                let transcripts = recipes::heard(&dir, p)?;
                if transcripts.is_empty() {
                    let t = Transcript::load(&dir.join("transcript.json")).context(
                        "no transcript to build captions from; with --rebuild, VeeCut listens to the edit and makes one",
                    )?;
                    bail!(
                        "transcript.json belongs to asset {:?}, which this project does not use; the captions are unchanged",
                        t.asset
                    );
                }
                let mut pages = captions::build_all(p, &transcripts);
                let current = captions::current(p);
                if pages.is_empty() && (args.rebuild || !current.is_empty()) {
                    bail!("nobody is heard in the parts this edit plays; the captions are unchanged");
                }
                let rows = captions::compare(current, &pages);
                let count = |want: fn(captions::PageChange) -> bool| {
                    rows.iter().filter(|r| want(r.change)).count()
                };
                let changed = [
                    (count(|c| c == captions::PageChange::Added), "added"),
                    (count(|c| c == captions::PageChange::Removed), "removed"),
                    (count(|c| c == captions::PageChange::Retimed), "retimed"),
                ];
                let reworded = count(|c| matches!(c, captions::PageChange::Words(_)));
                let kept = if args.keep_matching {
                    captions::keep_words(current, &mut pages, rows)
                } else {
                    0
                };
                let n = pages.len();
                let batch = captions::replacement_ops(p, pages)?;
                ops::apply_all(p, &batch)?;
                let _ = write!(text, ", rebuilt {n} pages");
                let parts: Vec<_> = changed
                    .iter()
                    .filter(|(n, _)| *n > 0)
                    .map(|(n, label)| format!("{n} {label}"))
                    .collect();
                if !parts.is_empty() {
                    let _ = write!(text, " ({})", parts.join(", "));
                }
                let plural = |n: usize| if n == 1 { "1 page".to_owned() } else { format!("{n} pages") };
                if kept > 0 {
                    let _ = write!(text, ". Kept the current words on {} at unchanged times", plural(kept));
                } else if reworded > 0 {
                    let _ = write!(
                        text,
                        ". Transcript words replaced different words on {} at unchanged times; `veecut undo` brings them back, and --keep-matching keeps them in a rebuild",
                        plural(reworded)
                    );
                }
                rebuilt = json!({
                    "pages": n,
                    "added": changed[0].0,
                    "removed": changed[1].0,
                    "retimed": changed[2].0,
                    "different_words": reworded,
                    "kept": kept,
                });
            }
            let mut data = json!({ "mode": p.captions.mode, "rebuilt": rebuilt });
            if !imported.is_null() {
                data["imported"] = imported;
            }
            Ok(Out::new(text, data))
        }).map_err(project_error)
    }

    pub fn note(&self, args: NoteArgs) -> Result<Out> {
        if args.note.trim().is_empty() {
            bail!("the note is empty");
        }
        let dir = self.ws.resolve_project(args.project.project.as_deref())?;
        self.ws
            .edit_project(&dir, |p| {
                timeline_time(args.at.unwrap_or(0.0), p.duration())?;
                ops::apply(
                    p,
                    &Op::AddMarker {
                        at: args.at.unwrap_or(0.0),
                        note: args.note.clone(),
                    },
                )?;
                Ok(())
            })
            .map_err(project_error)?;
        let mut text = format!("Noted at {}: {}", time(args.at.unwrap_or(0.0)), args.note);
        if args.rule {
            style::add_rule(&self.ws.rules_path(), &args.note, &args.note)?;
            let _ = write!(text, "\nSaved as a rule: {}", args.note);
        }
        Ok(Out::new(
            text,
            json!({ "note": args.note, "rule": args.rule }),
        ))
    }

    pub fn rules(&self, command: Option<RulesCommand>) -> Result<Out> {
        if let Some(RulesCommand::Add { rule, words }) = command {
            style::add_rule(
                &self.ws.rules_path(),
                &rule,
                words.as_deref().unwrap_or(&rule),
            )?;
            return Ok(Out::new(
                format!("Saved as a rule: {rule}"),
                json!({ "added": rule }),
            ));
        }
        let rules = style::rules(&self.ws.rules_path())?;
        let text = if rules.is_empty() {
            "No rules yet.".to_string()
        } else {
            rules
                .iter()
                .map(|r| format!("- {r}"))
                .collect::<Vec<_>>()
                .join("\n")
        };
        Ok(Out::new(text, json!({ "rules": rules })))
    }

    pub fn style(&self, command: Option<StyleCommand>) -> Result<Out> {
        let path = self.ws.style_path();
        if let Some(StyleCommand::Set { key, value }) = command {
            Style::set(&path, &key, &value)?;
            return Ok(Out::new(
                format!("{key} = {value}"),
                json!({ "key": key, "value": value }),
            ));
        }
        let style = Style::load(&path)?;
        Ok(Out::new(
            toml::to_string_pretty(&style)?,
            serde_json::to_value(&style)?,
        ))
    }

    /// `json` is the global --json flag: replies and logs then go to stderr, so stdout holds
    /// only the result document.
    pub fn agent(&self, args: AgentArgs, json: bool) -> Result<Out> {
        let config = Config::load()?;
        let free_hand = args.free_hand || config.agent.free_hand;
        let kind = match agent_named(&args)? {
            Some(kind) => kind,
            None => config.first_agent(free_hand).ok_or_else(nobody_connected)?,
        };
        let Some(prompt) = args.prompt.as_deref() else {
            bail!("say what the agent should do, or use --models");
        };
        // Without this the agent's own veecut commands edit the most recently changed project,
        // which after a copy or another edit is not necessarily the one asked for.
        let project = match args.project.project {
            Some(_) => Some(self.project(&args.project)?.0),
            None => None,
        };
        let scoped = project.as_ref().map(|dir| project_prompt(dir, prompt));
        for name in &args.skills {
            skills::installed_skill(&self.ws, name)?;
        }
        let request = agent::Request {
            prompt: scoped.as_deref().unwrap_or(prompt),
            words: prompt,
            project: project.as_deref(),
            free_hand,
            skills: &args.skills,
            saved_model: args.model.is_none(),
        };
        let saved = config.agent_selection(kind);
        let selection = agent::Selection {
            model: pick(saved.model, args.model.as_deref(), "--model")?,
            effort: pick(saved.effort, args.effort.as_deref(), "--effort")?,
        };
        let custom = |kind| config.agent.command(kind).is_some_and(|c| !c.is_empty());
        if custom(kind) && (args.model.is_some() || args.effort.is_some()) {
            eprintln!(
                "note: config.toml has a custom command for {}; it runs as written and --model/--effort are ignored.",
                kind.label()
            );
        }
        let fallback = if args.no_fallback {
            Vec::new()
        } else {
            config.agent.fallback_for(kind)
        };
        // To say afterwards what the agent changed and how to take all of it back.
        let mut before = Vec::new();
        for (slug, dir) in self.ws.list_projects()? {
            let file = std::fs::read(dir.join(PROJECT_FILE))?;
            before.push((slug, dir, file));
        }
        let stop = agent::Stop::default();
        let signal_stop = stop.clone();
        ctrlc::set_handler(move || signal_stop.stop()).context("installing agent stop handler")?;
        let started = Instant::now();
        let (mut stdout, mut stderr) = (std::io::stdout(), std::io::stderr());
        let replies: &mut dyn std::io::Write = if json { &mut stderr } else { &mut stdout };
        // The agent doing the work. A switch hands it the call and, for Antigravity, the
        // verbatim fragment handling.
        let mut current = kind;
        let mut streamed_answer = agent::streams_answer(kind, custom(kind));
        let mut needs_newline = false;
        let mut answer = String::new();
        let mut switched = Vec::new();
        let mut usage = None;
        let mut steps = Steps::default();
        let log = args.log;
        let outcome = agent::run_with_fallback(
            &self.ws,
            kind,
            request,
            &selection,
            &fallback,
            &stop,
            &mut |output| match output {
                agent::Output::Answer(text) if streamed_answer => {
                    let _ = write!(replies, "{text}");
                    let _ = replies.flush();
                    needs_newline = !text.ends_with('\n');
                    answer.push_str(&text);
                }
                // Raw protocol lines are for --log. The agent's own words, such as its error
                // output, still show. Both go to stderr, so stdout keeps only the reply.
                agent::Output::Log(text) if log || !text.trim_start().starts_with('{') => {
                    progress(replies, &mut needs_newline, &text);
                }
                agent::Output::Log(_) => {}
                agent::Output::Answer(text) => {
                    let _ = writeln!(replies, "{text}");
                    if !answer.is_empty() && !answer.ends_with('\n') {
                        answer.push('\n');
                    }
                    answer.push_str(&text);
                }
                // Cumulative over every attempt: the last snapshot is the call's total.
                agent::Output::Usage(total) => usage = Some(total),
                agent::Output::Switched { to, after } => {
                    progress(
                        replies,
                        &mut needs_newline,
                        &format!(
                            "{} could not run: {}{} Continuing with {}.",
                            after.agent.label(),
                            after.message,
                            full_stop(&after.message),
                            to.label()
                        ),
                    );
                    current = to;
                    streamed_answer = agent::streams_answer(to, custom(to));
                    answer.clear();
                    switched.push((to, after));
                }
                agent::Output::Step {
                    id,
                    label,
                    detail,
                    ok,
                    ..
                } => {
                    if let Some(lines) = steps.lines(&id, &label, &detail, ok) {
                        progress(replies, &mut needs_newline, &lines);
                    }
                }
                agent::Output::Rendering(_) | agent::Output::Plan(_) => {}
            },
        );
        if needs_newline {
            let _ = writeln!(replies);
        }
        let outcome = outcome?;
        let seconds = started.elapsed().as_secs_f64();
        let mut line = usage_line(usage.as_ref(), seconds);
        let stopped = match outcome {
            agent::Outcome::Finished(status) if status.success() => false,
            agent::Outcome::Finished(status) => {
                bail!(
                    "{} exited with {status} ({line}){}",
                    current.label(),
                    if log {
                        ""
                    } else {
                        "; run it again with --log to see everything it printed"
                    }
                )
            }
            agent::Outcome::Stopped => true,
        };
        let model = usage.as_ref().and_then(|usage| usage.model.clone());
        if let Some(model) = &model {
            line = format!("{} ({model}): {line}", current.label());
        } else if !switched.is_empty() {
            line = format!("{}: {line}", current.label());
        }
        if stopped {
            line = format!("Stopped. {line}");
        }
        let mut changes = Vec::new();
        for (slug, dir, file) in &before {
            // A project that is gone now, or a version that is, has no way back.
            let Ok(Some(undos @ 1..)) = self.ws.undos_to(dir, file) else {
                continue;
            };
            let _ = match undos {
                1 => write!(
                    line,
                    "\n1 change to {slug}. `veecut undo -p {slug}` takes it back."
                ),
                n => write!(
                    line,
                    "\n{n} changes to {slug}. `veecut undo --times {n} -p {slug}` takes them all back."
                ),
            };
            changes.push(json!({ "project": slug, "undos": undos }));
        }
        let usage = usage_json(usage.as_ref(), seconds);
        let mut json = agent_json(current, &answer, &switched, usage, stopped);
        json["model"] = json!(model);
        json["changes"] = json!(changes);
        Ok(Out::new(line, json))
    }

    /// `veecut sample`: the sample recording for a first edit without footage of your own.
    pub fn sample(&self, progress: &mut dyn FnMut(&str)) -> Result<Out> {
        let file = rel(&self.ws, &recipes::sample::install(&self.ws, progress)?);
        Ok(Out::new(
            format!(
                "Sample recording ready: {file}\nNext: run `veecut edit {file}`, or open `veecut studio` and press Make a first cut."
            ),
            json!({ "file": file }),
        ))
    }

    pub fn studio(&self, args: ProjectArg) -> Result<Out> {
        #[cfg(feature = "studio")]
        {
            let project = match args.project {
                Some(_) => Some(self.project(&args)?.0.join(PROJECT_FILE)),
                None => None,
            };
            // A person sits at this window, also when an agent opened it.
            // SAFETY: no other thread runs yet.
            unsafe { std::env::remove_var(agent::AGENT_RUN_ENV) };
            veecut_studio::run(veecut_studio::StudioOptions {
                workspace: self.ws.root.clone(),
                project,
            })?;
            Ok(Out::quiet())
        }
        #[cfg(not(feature = "studio"))]
        {
            let _ = args;
            bail!("this build has no desktop editor; reinstall with the `studio` feature")
        }
    }
}

pub fn init(dir: Option<&Path>) -> Result<Out> {
    refuse_in_agent_run("init", std::env::var_os(agent::AGENT_RUN_ENV).as_deref())?;
    let dir = match dir {
        Some(d) => d.to_path_buf(),
        None => std::env::current_dir()?,
    };
    let ws = Workspace::init(&dir)?;
    let text = format!(
        "Workspace ready at {}\n  inbox/     put raw recordings here (never changed)\n  outbox/    drafts and finals\n  projects/  one folder per edit\n  my-style.toml, my-rules.md, my-sounds/\n  AGENTS.md, agent settings and the veecut skill, so your coding agent finds VeeCut (check with `veecut connect`)\nNext: put a video in inbox/ and run `veecut edit`, or open your agent here and say \"edit this\".",
        ws.root.display()
    );
    Ok(Out::new(text, json!({ "root": ws.root })))
}

/// Fetches ffmpeg for VeeCut unless one that works is here.
pub fn fetch_ffmpeg(progress: &mut dyn FnMut(&str)) -> Result<()> {
    if media::ffmpeg().is_ok() && media::ffprobe().is_ok() {
        return Ok(());
    }
    if in_agent_run() {
        bail!("Ask the person to run `veecut doctor --ffmpeg`: it downloads a program.");
    }
    veecut_engine::ffmpeg::fetch(progress, &Default::default())
}

pub fn doctor(workspace: Option<&Path>) -> Result<Out> {
    let mut lines = Vec::new();
    let mut checks = Vec::new();
    let mut check = |name: &str, ok: bool, detail: String| {
        lines.push(format!(
            "{} {name}: {detail}",
            if ok { "ok     " } else { "missing" }
        ));
        checks.push(json!({ "name": name, "ok": ok, "detail": detail }));
    };
    match media::ffmpeg() {
        Ok(path) => {
            let version = media::run(std::process::Command::new(&path).arg("-version"))
                .ok()
                .and_then(|o| String::from_utf8_lossy(&o).lines().next().map(String::from))
                .unwrap_or_default();
            check("ffmpeg", true, version);
            let (h264, encoder) = match render::encoder() {
                Ok("mpeg4") => (
                    false,
                    "no libx264 or h264_videotoolbox; exports use MPEG-4".into(),
                ),
                Ok(name) => (true, name.into()),
                Err(e) => (false, format!("{e:#}")),
            };
            check("H.264 encoder", h264, encoder);
        }
        Err(e) => check("ffmpeg", false, format!("{e:#}")),
    }
    check(
        "ffprobe",
        media::ffprobe().is_ok(),
        media::ffprobe()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|e| format!("{e:#}")),
    );
    check(
        "cutout model",
        veecut_engine::matte::ready(),
        veecut_engine::matte::status(),
    );
    let ws = workspace
        .map(Path::to_path_buf)
        .unwrap_or(std::env::current_dir()?);
    let mut wiring = Vec::new();
    match Workspace::open(&ws) {
        Ok(w) => {
            config::load_dotenv(&w.root);
            check("workspace", true, w.root.display().to_string());
            wiring = veecut_engine::workspace::harness::check(&w);
        }
        Err(_) => check(
            "workspace",
            false,
            "not inside one; run `veecut init`".into(),
        ),
    }
    // The one that is ready first. While there is one, nobody has to set up the other.
    let ready = |line: &String| !line.contains("missing") && !line.contains("not ");
    let (listens, others): (Vec<_>, Vec<_>) = transcribe::status().into_iter().partition(ready);
    let choice = !listens.is_empty();
    for line in listens {
        check("transcription", true, line);
    }
    for line in others {
        match choice {
            true => check("transcription", true, format!("{line} (not needed)")),
            false => check("transcription", false, line),
        }
    }
    match skills::load_catalog() {
        Ok(Some(c)) => check(
            "skills catalog",
            true,
            format!(
                "{} skills, synced {}",
                c.entries.len(),
                c.fetched_at.format("%Y-%m-%d %H:%M UTC")
            ),
        ),
        Ok(None) => check(
            "skills catalog",
            false,
            "not synced yet; run `veecut skills sync`".into(),
        ),
        Err(e) => check("skills catalog", false, format!("{e:#}")),
    }
    // An agent has no use for the others, and starting them takes seconds.
    let agents = match in_agent_run() {
        true => Vec::new(),
        false => Config::load().unwrap_or_default().agent.connected(),
    };
    for status in agent::detect(&agents) {
        lines.push(agent_line(&status));
        checks.push(json!({
            "name": status.kind.name(), "ok": status.can_run(), "detail": status.detail,
            "readiness": status.readiness, "fix": status.fix, "command_override": status.command_override
        }));
    }
    if !wiring.is_empty() {
        lines.push(veecut_engine::workspace::harness::summary(&wiring));
    }
    lines.push("Connect an agent: veecut connect <agent>".into());
    Ok(Out::new(
        lines.join("\n"),
        json!({ "checks": checks, "wiring": (!wiring.is_empty()).then_some(&wiring) }),
    ))
}

/// One agent's readiness as `veecut doctor` and `veecut connect` print it, e.g.
/// "signed out Claude Code: Signed out. Fix: claude auth login".
pub(crate) fn agent_line(status: &agent::AgentStatus) -> String {
    let readiness = match status.readiness {
        agent::Readiness::Ready => "ready",
        agent::Readiness::NotInstalled => "missing",
        agent::Readiness::SignedOut => "signed out",
        agent::Readiness::NeedsModel => "needs a model",
        agent::Readiness::CheckFailed => "check failed",
        agent::Readiness::Unverified => "unchecked",
    };
    let mut line = format!("{readiness} {}: {}", status.kind.label(), status.detail);
    if let Some(fix) = &status.fix {
        let _ = write!(line, "{} Fix: {fix}", full_stop(&status.detail));
    }
    line
}

/// "." unless `text` already ends with one: details and agent messages can be raw CLI errors
/// without a full stop.
fn full_stop(text: &str) -> &'static str {
    if text.ends_with('.') { "" } else { "." }
}

pub fn qa(file: &Path) -> Result<Out> {
    if file.is_dir() {
        bail!(
            "{} is a folder; give a video file name to check",
            file.display()
        );
    }
    let r = qa::check(file)?;
    let mut text = format!(
        "{}: {:.2} s, {}x{} at {:.2} fps, audio {}",
        file.display(),
        r.duration,
        r.width,
        r.height,
        r.fps,
        if r.has_audio { "yes" } else { "no" }
    );
    if let (Some(l), Some(tp)) = (r.integrated_lufs, r.true_peak_db) {
        let _ = write!(text, ", {l:.1} LUFS, true peak {tp:.1} dBTP");
    }
    if r.problems.is_empty() {
        let _ = write!(text, "\nNo problems in picture and sound.");
    }
    for p in &r.problems {
        let _ = write!(text, "\nProblem: {p}");
    }
    Ok(Out::new(text, serde_json::to_value(&r)?))
}

pub fn fonts() -> Result<Out> {
    let families = Graphics::new().font_families();
    Ok(Out::new(families.join("\n"), json!({ "fonts": families })))
}

fn skill_line(s: &skills::InstalledSkill, look: &str) -> String {
    let origin = match &s.origin {
        skills::Origin::BuiltIn => "built-in".to_string(),
        skills::Origin::Catalog(repo) => format!("catalog {repo}"),
        skills::Origin::Added(source) => format!("added from {source}"),
        skills::Origin::Own => "own".to_string(),
    };
    let licence = if s.notes.iter().any(|n| n.starts_with("No licence file")) {
        "; no licence, personal use only"
    } else {
        ""
    };
    format!(
        "{}  [{look}; {origin}{licence}]\n    {}",
        s.name, s.description
    )
}

fn match_line(found: &skills::Match) -> String {
    let next = match &found.add {
        Some(source) => format!("add it: veecut skills {source}"),
        None => "here already; pick it by name".into(),
    };
    format!("{}  ({next})\n    {}", found.name, found.description)
}

fn entry_line(e: &skills::Entry, installed: bool) -> String {
    format!(
        "{}  {} stars  {}{}{}\n    {}",
        e.repo,
        e.stars,
        e.security,
        if e.tested { "  tested" } else { "" },
        if installed { "  installed" } else { "" },
        e.description
    )
}

/// "Catalog refreshed: 732 skills; updates available for owner/a, owner/b ..."
fn refreshed(report: &skills::SyncReport, updates: &[skills::UpdateReport]) -> String {
    let mut text = format!("Catalog refreshed: {} skills", report.entries);
    let updated = updates.iter().filter(|u| u.updated).count();
    if updated > 0 {
        let _ = write!(text, "; {updated} installed skills updated");
    }
    let skipped = updates.iter().filter(|u| u.skipped.is_some()).count();
    if skipped > 0 {
        let _ = write!(
            text,
            "; {skipped} skipped (`veecut skills update` says why)"
        );
    }
    let available: Vec<_> = updates
        .iter()
        .filter(|u| u.available())
        .map(|u| u.repo.as_str())
        .collect();
    if !available.is_empty() {
        let _ = write!(
            text,
            "; updates available for {} (`veecut skills update` installs them)",
            available.join(", ")
        );
    }
    text
}

/// Skills commands. Listing and searching work outside a workspace; installing needs one.
pub fn skills(
    workspace: Option<&Path>,
    command: Option<SkillsCommand>,
    progress: &mut dyn FnMut(&str),
) -> Result<Out> {
    let person_only = match &command {
        Some(SkillsCommand::Install { .. }) => Some("skills install"),
        Some(SkillsCommand::Add { .. }) => Some("skills add"),
        Some(SkillsCommand::Update { .. }) => Some("skills update"),
        Some(SkillsCommand::Remove { .. }) => Some("skills remove"),
        _ => None,
    };
    if let Some(name) = person_only {
        refuse_in_agent_run(name, std::env::var_os(agent::AGENT_RUN_ENV).as_deref())?;
    }
    // Local commands never touch the network, so no catalog refresh runs before them.
    let local = matches!(
        &command,
        Some(
            SkillsCommand::Add { .. }
                | SkillsCommand::New { .. }
                | SkillsCommand::Check { .. }
                | SkillsCommand::Apply { .. }
                | SkillsCommand::Remove { .. }
                | SkillsCommand::List {
                    installed: true,
                    ..
                }
        )
    );
    let selector = match &command {
        Some(SkillsCommand::New { project, .. } | SkillsCommand::Apply { project, .. }) => {
            project.project.as_deref()
        }
        _ => None,
    };
    let ctx = Ctx::open_project(workspace, selector).ok();
    if !local && !matches!(command, Some(SkillsCommand::Sync)) {
        let mut config = Config::load()?;
        // An agent's search may refresh the catalog, never the skills already installed.
        config.skills.auto_update &= !in_agent_run();
        let auto = match &ctx {
            // `update` itself looks for newer versions next.
            Some(c) if !matches!(command, Some(SkillsCommand::Update { .. })) => {
                skills::auto_sync_and_update(&c.ws, &config)
            }
            _ => skills::auto_sync_if_stale(&config).map(|r| r.map(|s| (s, Vec::new()))),
        };
        match auto {
            Some(Ok((report, updates))) => progress(&refreshed(&report, &updates)),
            Some(Err(e)) => progress(&format!("Could not refresh the catalog: {e:#}")),
            None => {}
        }
    }
    let need_ctx = || {
        ctx.as_ref()
            .context("run this inside a workspace (`veecut init`)")
    };
    let need_ws = || need_ctx().map(|c| &c.ws);
    let installed_repos: Vec<String> = ctx
        .as_ref()
        .and_then(|c| skills::installed(&c.ws).ok())
        .map(|l| l.repos.into_iter().map(|r| r.repo).collect())
        .unwrap_or_default();
    let is_installed = |repo: &str| installed_repos.iter().any(|r| r.eq_ignore_ascii_case(repo));
    let catalog = || -> Result<skills::Catalog> {
        skills::load_catalog()?.context("no catalog yet; run `veecut skills sync`")
    };
    match command.unwrap_or(SkillsCommand::List {
        category: None,
        installed: false,
        filters: SkillsInstalledArgs::default(),
    }) {
        SkillsCommand::Sync => {
            let r = skills::sync()?;
            Ok(Out::new(
                format!(
                    "Catalog synced from awesome-claude-video-skills at {}: {} skills in {} categories.",
                    &r.commit[..r.commit.len().min(8)],
                    r.entries,
                    r.categories
                ),
                serde_json::to_value(&r)?,
            ))
        }
        SkillsCommand::List {
            installed: true,
            filters,
            ..
        } => {
            let only = filters.only.as_deref();
            if let Some(part) = only
                && !look::SECTION_NAMES.contains(&part)
            {
                bail!(
                    "unknown part {part:?}; choose one of {}",
                    look::SECTION_NAMES.join(", ")
                );
            }
            let query = filters
                .query
                .as_deref()
                .unwrap_or_default()
                .trim()
                .to_lowercase();
            let needs_pack = filters.mixes || only.is_some();
            let found = skills::installed_skills(need_ws()?)?;
            let mut items = if needs_pack || !query.is_empty() {
                Vec::new()
            } else {
                Vec::with_capacity(found.len())
            };
            let mut text = String::new();
            for skill in found {
                if needs_pack && !skill.has_look {
                    continue;
                }
                if !query.is_empty() {
                    let name = skill.name.to_lowercase();
                    let description = skill.description.to_lowercase();
                    if !query
                        .split_whitespace()
                        .all(|word| name.contains(word) || description.contains(word))
                    {
                        continue;
                    }
                }
                let pack = skill
                    .has_look
                    .then(|| look::load(&skill.dir).ok())
                    .flatten();
                if filters.mixes && !pack.as_ref().is_some_and(|p| p.parts_only) {
                    continue;
                }
                let sections = pack
                    .as_ref()
                    .map(look::LookPack::sections)
                    .unwrap_or_default();
                if only.is_some_and(|part| !sections.contains(&part)) {
                    continue;
                }

                let mut item = serde_json::to_value(&skill)?;
                let label = if let Some(pack) = pack {
                    item["parts_only"] = json!(pack.parts_only);
                    item["sections"] = json!(sections);
                    if pack.parts_only {
                        format!("mix: {}", sections.join(", "))
                    } else {
                        "look".to_owned()
                    }
                } else if skill.has_look {
                    item["needs_check"] = json!(true);
                    "look needs checking".to_owned()
                } else {
                    "agent-only".to_owned()
                };
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&skill_line(&skill, &label));
                items.push(item);
            }
            if items.is_empty() {
                text.push_str(if needs_pack || !query.is_empty() {
                    "No installed skills match these filters."
                } else {
                    "No skills installed in this workspace."
                });
            }
            let mut data = json!({});
            data["skills"] = Value::Array(items);
            Ok(Out::new(text, data))
        }
        SkillsCommand::List {
            category,
            installed: false,
            ..
        } => {
            let c = catalog()?;
            let found = skills::search(&c, "", category.as_deref());
            let mut text = format!(
                "{} skills (synced {}). Categories: {}\n",
                found.len(),
                c.fetched_at.format("%Y-%m-%d"),
                c.categories
                    .iter()
                    .map(|k| k.id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            for e in found.iter().take(40) {
                let _ = writeln!(text, "{}", entry_line(e, is_installed(&e.repo)));
            }
            if found.len() > 40 {
                let _ = write!(
                    text,
                    "... {} more; narrow with --category or `veecut skills search`",
                    found.len() - 40
                );
            }
            Ok(Out::new(text, json!({ "entries": found })))
        }
        SkillsCommand::Search { query, category } => {
            let c = catalog()?;
            let found = skills::search(&c, &query, category.as_deref());
            let text = if found.is_empty() {
                format!("Nothing matches {query:?}.")
            } else {
                found
                    .iter()
                    .take(25)
                    .map(|e| entry_line(e, is_installed(&e.repo)))
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            Ok(Out::new(text, json!({ "entries": found })))
        }
        SkillsCommand::Show { repo } => {
            let c = catalog()?;
            let e = c
                .entries
                .iter()
                .find(|e| e.repo.eq_ignore_ascii_case(&repo))
                .with_context(|| format!("{repo} is not in the catalog"))?;
            let text = format!(
                "{}\n{}\ncategories: {}\n{}",
                entry_line(e, is_installed(&e.repo)),
                e.url,
                e.categories.join(", "),
                if e.is_safe() {
                    "Install: veecut skills install ".to_string() + &e.repo
                } else {
                    "Not graded SAFE: install only with --force after reading it".into()
                }
            );
            Ok(Out::new(text, serde_json::to_value(e)?))
        }
        SkillsCommand::Install { repo, force } => {
            let r = skills::install(need_ws()?, &repo, force)?;
            Ok(Out::new(
                format!(
                    "Installed {} at {}: {}. Skills land in .agents/skills and .claude/skills; restart your agent to load them.",
                    r.repo,
                    &r.commit[..r.commit.len().min(8)],
                    r.skills.join(", ")
                ),
                serde_json::to_value(&r)?,
            ))
        }
        SkillsCommand::Add { source } => {
            let r = skills::add(need_ws()?, &source)?;
            let mut text = format!(
                "Added {}. Skills land in .agents/skills and .claude/skills; restart your agent to load them.",
                r.skills.join(", ")
            );
            for note in &r.notes {
                let _ = write!(text, "\n- {note}");
            }
            Ok(Out::new(text, serde_json::to_value(&r)?))
        }
        SkillsCommand::New {
            name,
            description,
            from_project,
            only,
            project,
        } => need_ctx()?.skill_new(
            &name,
            description.as_deref(),
            from_project,
            only.as_deref(),
            &project,
        ),
        SkillsCommand::Check { name } => {
            let r = skills::check(need_ws()?, &name)?;
            let manifest = r.manifest.as_ref();
            let mut text = if r.has_look {
                let style = manifest.and_then(|m| m.name.as_deref()).unwrap_or(&r.name);
                format!("Style: {style}")
            } else {
                format!("{}: agent-only skill (no veecut.toml)", r.name)
            };
            if let Some(m) = manifest {
                if let Some(version) = &m.version {
                    let _ = write!(text, " {version}");
                }
                if let Some(author) = &m.author {
                    let _ = write!(text, " by {author}");
                }
                if let Some(license) = &m.license {
                    let _ = write!(text, " ({license})");
                }
                if let Some(genre) = &m.genre {
                    let _ = write!(text, "\nGenre: {genre}");
                }
                if !m.tags.is_empty() {
                    let label = if m.genre.is_some() {
                        "; tags"
                    } else {
                        "\nTags"
                    };
                    let _ = write!(text, "{label}: {}", m.tags.join(", "));
                }
            }
            let _ = write!(text, "\nId: {}", r.id);
            if let Some(short) = r.digest.get(..12) {
                let _ = write!(text, " (digest {short})");
            }
            if !r.sections.is_empty() {
                let _ = write!(text, "\nSections: {}", r.sections.join(", "));
            }
            if let Some(error) = &r.compatibility_error {
                let _ = write!(text, "\n{error}");
            } else if r.has_look {
                text.push_str("\nNeeds: ");
                if r.capabilities.is_empty() {
                    text.push_str("none");
                }
                for (i, cap) in r.capabilities.iter().enumerate() {
                    if i > 0 {
                        text.push_str(", ");
                    }
                    text.push_str(match cap.as_str() {
                        "shape" => "shapes",
                        "adjust" => "adjustment layers",
                        "blend" => "blending",
                        "plain_text" => "plain text",
                        cap => cap,
                    });
                }
                for (name, slot) in &r.slots {
                    let kind = match slot.kind {
                        look::SlotKind::Image => "image",
                        look::SlotKind::Images => "images",
                        look::SlotKind::Text => "text",
                        look::SlotKind::Words => "words",
                    };
                    let empty = match slot.on_empty {
                        look::OnEmpty::Skip => "skip",
                        look::OnEmpty::Reuse => "reuse",
                    };
                    let _ = write!(text, "\nSlot {name} ({kind}): ");
                    if !slot.hint.is_empty() {
                        let _ = write!(text, "{}; ", slot.hint);
                    }
                    let _ = write!(text, "empty: {empty}");
                }
            }
            if let Some(m) = manifest {
                if let Some(credits) = &m.credits {
                    let _ = write!(text, "\nCredits: {credits}");
                }
                if let Some(preview) = &m.preview {
                    let _ = write!(text, "\nPreview: {preview}");
                }
            }
            if !r.kinds.is_empty() {
                let kinds: Vec<&str> = r.kinds.iter().map(|k| k.label()).collect();
                let _ = write!(text, "\nSuits: {}", kinds.join(", "));
            }
            if !r.fonts.is_empty() {
                let _ = write!(text, "\nFonts: {}", r.fonts.join(", "));
            }
            for note in &r.notes {
                let _ = write!(text, "\n- {note}");
            }
            Ok(Out::new(text, serde_json::to_value(&r)?))
        }
        SkillsCommand::Apply {
            name,
            set,
            slot,
            dry_run,
            only,
            project,
        } => {
            let mut slots: BTreeMap<String, Vec<String>> = BTreeMap::new();
            for (name, values) in slot {
                slots.entry(name).or_default().extend(values);
            }
            need_ctx()?.skill_apply(
                SkillsApplyArgs {
                    name,
                    vars: set.into_iter().collect(),
                    slots,
                    dry_run,
                    only,
                    project,
                },
                false,
            )
        }
        SkillsCommand::Update { repo } => {
            let reports = skills::update(need_ws()?, repo.as_deref())?;
            let text = if reports.is_empty() {
                "Nothing installed to update.".to_string()
            } else {
                reports
                    .iter()
                    .map(|u| match (&u.error, &u.skipped, u.updated) {
                        (Some(e), _, _) => format!("{}: {e}", u.repo),
                        (None, Some(reason), _) => format!("{}: {reason}", u.repo),
                        (None, None, true) => format!(
                            "{}: updated {} -> {}",
                            u.repo,
                            &u.from[..u.from.len().min(8)],
                            &u.to[..u.to.len().min(8)]
                        ),
                        (None, None, false) => format!("{}: up to date", u.repo),
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            Ok(Out::new(text, serde_json::to_value(&reports)?))
        }
        SkillsCommand::Remove { repo } => {
            skills::remove(need_ws()?, &repo)?;
            Ok(Out::new(
                format!("Removed {repo}."),
                json!({ "removed": repo }),
            ))
        }
        SkillsCommand::Recommend {
            goes_with: Some(name),
            ..
        } => {
            let ws = need_ws()?;
            let mine = skills::installed_skills(ws)?;
            skills::installed_skill(ws, &name)?;
            let found = skills::goes_with(&mine, &catalog()?, &name, 5);
            let lines: Vec<String> = found.iter().map(match_line).collect();
            let text = if lines.is_empty() {
                format!("Nothing in the catalog goes with {name} by its name or tags.")
            } else {
                format!(
                    "Goes with {name}. Nothing is added or used until you choose it:\n{}",
                    lines.join("\n")
                )
            };
            Ok(Out::new(text, json!({ "for": name, "matches": found })))
        }
        SkillsCommand::Recommend { kind, .. } => {
            let kind = match kind {
                Some(k) => kind_of(&k)?,
                None => ctx
                    .as_ref()
                    .and_then(|c| c.project(&ProjectArg::default()).ok())
                    .map(|(_, p)| p.kind)
                    .unwrap_or_default(),
            };
            let c = catalog()?;
            let found = skills::recommended(&c, kind, 8);
            let text = format!(
                "Best catalog skills for {}:\n{}",
                kind.label(),
                found
                    .iter()
                    .map(|e| entry_line(e, is_installed(&e.repo)))
                    .collect::<Vec<_>>()
                    .join("\n")
            );
            Ok(Out::new(text, json!({ "kind": kind, "entries": found })))
        }
    }
}

/// A flag overrides the saved value; `default` clears it to VeeCut's default for the agent.
fn pick(saved: Option<String>, flag: Option<&str>, name: &str) -> Result<Option<String>> {
    match flag.map(str::trim) {
        None => Ok(saved),
        Some("") => bail!("{name} needs a value, or `default`"),
        Some("default") => Ok(None),
        Some(value) => Ok(Some(value.to_string())),
    }
}

/// "42 s, 61k tokens, free"; just the time when the agent reported no usage.
fn usage_line(usage: Option<&agent::Usage>, seconds: f64) -> String {
    match usage {
        Some(usage) => usage.summary(seconds),
        None => format!("{seconds:.0} s"),
    }
}

fn usage_json(usage: Option<&agent::Usage>, seconds: f64) -> Value {
    match usage {
        Some(u) => {
            // ACP reports context occupancy, not billed tokens; zero counts beside it are unknown.
            let counted = u.context_tokens.is_none() || u.total_tokens() > 0;
            let count = |tokens: u64| counted.then_some(tokens);
            let mut value = json!({
                "seconds": seconds,
                "input_tokens": count(u.input_tokens),
                "output_tokens": count(u.output_tokens),
                "cached_tokens": count(u.cached_tokens),
                "total_tokens": count(u.total_tokens()),
                "cost_usd": u.cost_usd,
                "free_plan_quota": u.free_plan_quota,
                "turns": u.turns,
            });
            if let Some(tokens) = u.context_tokens {
                value["context_tokens"] = tokens.into();
            }
            if let Some(size) = u.context_capacity {
                value["context_capacity"] = size.into();
            }
            value
        }
        None => json!({ "seconds": seconds }),
    }
}

/// Prints a progress line on stderr, first ending a reply line left open on stdout.
fn progress(replies: &mut dyn std::io::Write, open_line: &mut bool, text: &str) {
    if std::mem::take(open_line) {
        let _ = writeln!(replies);
    }
    let _ = replies.flush();
    eprintln!("{text}");
}

/// The steps `veecut agent` has printed: each step once, when it starts, and once more if it
/// fails.
#[derive(Default)]
struct Steps {
    /// The label each step started with: "Making the change" failed, not "Made the change".
    shown: HashMap<String, String>,
    failed: HashSet<String>,
}

impl Steps {
    /// What to print for this report of a step, if anything new.
    fn lines(&mut self, id: &str, label: &str, detail: &str, ok: Option<bool>) -> Option<String> {
        let mut lines = Vec::new();
        let label = self.shown.entry(id.to_string()).or_insert_with(|| {
            lines.push(format!("  - {label}"));
            label.to_string()
        });
        if ok == Some(false) && self.failed.insert(id.to_string()) {
            // Claude Code puts the exit code on a line before what the command said.
            let said = detail.lines().find(|line| !line.starts_with("Exit code "));
            let why = said.or(detail.lines().next()).unwrap_or_default();
            let why = why.strip_prefix("error: ").unwrap_or(why);
            let why: String = why.chars().take(160).collect();
            lines.push(if why.is_empty() {
                format!("  ! {label} failed")
            } else {
                format!("  ! {label} failed: {why}")
            });
        }
        (!lines.is_empty()).then(|| lines.join("\n"))
    }
}

/// The `veecut agent --json` document: the agent that did the work (`kind`), its reply, each
/// switch on the way there and the usage of the whole call.
fn agent_json(
    kind: AgentKind,
    answer: &str,
    switched: &[(AgentKind, agent::Unavailable)],
    usage: Value,
    stopped: bool,
) -> Value {
    let switched: Vec<_> = switched
        .iter()
        .map(|(to, after)| {
            json!({
                "from": after.agent.name(),
                "to": to.name(),
                "kind": after.kind,
                "message": after.message,
            })
        })
        .collect();
    let mut document = json!({
        "agent": kind.name(),
        "answer": answer,
        "switched": switched,
        "usage": usage,
    });
    if stopped {
        document["stopped"] = json!(true);
    }
    document
}

/// An agent may run `veecut` commands, but one VeeCut started must not start another agent or a
/// sign-in nobody can answer, or change the installed skills, whose instructions steer every later
/// run. Those commands refuse while `marker` (the value of [`agent::AGENT_RUN_ENV`]) is set.
pub(crate) fn refuse_in_agent_run(command: &str, marker: Option<&OsStr>) -> Result<()> {
    if marker.is_some_and(|value| !value.is_empty()) {
        bail!(
            "`veecut {command}` does not run inside an agent run ({} is set); the user can run it in their own terminal.",
            agent::AGENT_RUN_ENV
        );
    }
    Ok(())
}

/// `veecut agent`: listing models needs no workspace; a run does. `json` is the global --json
/// flag.
pub fn agent_command(workspace: Option<&Path>, args: AgentArgs, json: bool) -> Result<Out> {
    refuse_in_agent_run("agent", std::env::var_os(agent::AGENT_RUN_ENV).as_deref())?;
    if args.models {
        agent_models_for(&args)
    } else {
        Ctx::open_project(workspace, args.project.project.as_deref())
            .and_then(|ctx| ctx.agent(args, json))
    }
}

/// `prompt` for an agent run on the project in `dir`: every veecut command it runs takes that
/// project.
fn project_prompt(dir: &Path, prompt: &str) -> String {
    format!(
        "Project: {}\nWork only on this project: pass -p {} to every veecut command (MCP tools: project).\n\n{prompt}",
        dir.display(),
        recipes::quoted_path(dir)
    )
}

/// An agent by short name or label, for `--with` and `veecut connect`.
pub(crate) fn agent_kind(name: &str) -> Result<AgentKind> {
    AgentKind::from_name(name).ok_or_else(|| {
        let names = AgentKind::ALL.map(AgentKind::name).join(", ");
        anyhow!("unknown agent {name:?}; use one of: {names}")
    })
}

fn agent_named(args: &AgentArgs) -> Result<Option<AgentKind>> {
    args.with.as_deref().map(agent_kind).transpose()
}

fn agent_models_for(args: &AgentArgs) -> Result<Out> {
    if let Some(kind) = agent_named(args)? {
        return agent_models(&[kind]);
    }
    match Config::load()?.agent.connected() {
        nobody if nobody.is_empty() => Err(nobody_connected()),
        connected => agent_models(&connected),
    }
}

/// VeeCut starts no agent that the person has not connected or named.
fn nobody_connected() -> anyhow::Error {
    let names = AgentKind::ALL.map(AgentKind::name).join(", ");
    anyhow!(
        "no agent is connected yet. Connect one with `veecut connect <agent>`, or name one for this run with --with. Choices: {names}"
    )
}

/// Built-in or live models, and the efforts for each agent.
fn agent_models(kinds: &[AgentKind]) -> Result<Out> {
    let mut text = String::new();
    let mut all = Vec::new();
    for &kind in kinds {
        let (models, problem) = match agent::models(kind) {
            Ok(models) => (models, None),
            Err(error) => (agent::known_models(kind), Some(format!("{error:#}"))),
        };
        let efforts = agent::efforts(kind, None);
        text.push_str(&describe_models(
            kind,
            &models,
            &efforts,
            problem.as_deref(),
        ));
        all.push(json!({
            "agent": kind.name(),
            "models": models.iter().map(|m| json!({ "id": m.id, "note": m.note })).collect::<Vec<_>>(),
            "efforts": efforts.iter().map(|e| json!({ "id": e.id, "note": e.note })).collect::<Vec<_>>(),
            "models_error": problem,
        }));
    }
    Ok(Out::new(text, json!({ "agents": all })))
}

fn describe_models(
    kind: AgentKind,
    models: &[agent::ModelChoice],
    efforts: &[agent::EffortChoice],
    problem: Option<&str>,
) -> String {
    let mut text = format!("{} ({})\n  models:\n", kind.label(), kind.name());
    if models.is_empty() {
        text.push_str("    none built in\n");
    }
    for model in models {
        let _ = writeln!(text, "    {}  {}", model.id, model.note);
    }
    if let Some(problem) = problem {
        let _ = writeln!(text, "    (built-in list only: {problem})");
    }
    if efforts.is_empty() {
        text.push_str("  efforts: none\n");
    } else {
        text.push_str("  efforts:\n");
        for effort in efforts {
            let _ = writeln!(text, "    {}  {}", effort.id, effort.note);
        }
    }
    text
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Links `link` to `target`, or returns false when Windows withholds the symlink privilege
    /// (no Developer Mode or administrator); CI runs as administrator.
    pub(crate) fn symlink(target: &Path, link: &Path) -> bool {
        #[cfg(unix)]
        let made = std::os::unix::fs::symlink(target, link);
        #[cfg(windows)]
        let made = if target.is_dir() {
            std::os::windows::fs::symlink_dir(target, link)
        } else {
            std::os::windows::fs::symlink_file(target, link)
        };
        match made {
            Ok(()) => true,
            Err(error) if cfg!(windows) && error.raw_os_error() == Some(1314) => false,
            Err(error) => panic!("linking {}: {error}", link.display()),
        }
    }

    pub(crate) fn speech_project() -> (tempfile::TempDir, Ctx, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let ws = Workspace {
            root: temp.path().to_path_buf(),
        };
        std::fs::create_dir_all(ws.root.join(".veecut")).unwrap();
        std::fs::write(ws.root.join(".veecut/workspace.toml"), "version = 1\n").unwrap();
        let dir = ws.projects().join("my-edit");
        std::fs::create_dir_all(&dir).unwrap();
        let mut project = Project::new("My edit", VideoKind::default(), Canvas::new(1080, 1920));
        project.assets.push(
            serde_json::from_value(json!({
                "id": "speech", "path": "speech.mp4", "kind": "video", "role": "source",
                "duration": 10.0, "width": 1080, "height": 1920, "fps": 30.0, "has_audio": true
            }))
            .unwrap(),
        );
        let clip: Op = serde_json::from_value(json!({
            "op": "add_clip", "asset": "speech", "duration": 10.0
        }))
        .unwrap();
        ops::apply(&mut project, &clip).unwrap();
        project.save(&dir.join(PROJECT_FILE)).unwrap();
        let transcript: Transcript = serde_json::from_value(json!({
            "asset": "speech", "provider": "test", "duration": 10.0,
            "words": [
                {"text": "Hello,", "start": 1.123, "end": 1.456},
                {"text": "there.", "start": 1.5, "end": 2.789},
                {"text": "Keep.", "start": 3.0, "end": 3.5},
                {"text": "Hello", "start": 5.123, "end": 5.456},
                {"text": "there!", "start": 5.5, "end": 6.789},
                {"text": "End.", "start": 8.0, "end": 8.5}
            ]
        }))
        .unwrap();
        transcript.save(&dir.join("transcript.json")).unwrap();
        (temp, Ctx { ws }, dir)
    }

    pub(crate) fn sample_project() -> Option<(tempfile::TempDir, Ctx, PathBuf)> {
        if media::ffmpeg().is_err() {
            return None;
        }
        let temp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(&temp.path().join("ws")).unwrap();
        let sample = recipes::sample::install(&ws, &mut |_| {}).unwrap();
        let source = ws.root.join("recording.mp4");
        std::fs::copy(sample, &source).unwrap();
        let request = EditRequest {
            sources: vec![source],
            render: false,
            ..EditRequest::new(VideoKind::TalkingHeadShort)
        };
        let report = recipes::edit(&ws, &request, &mut |_| {}, &mut |q| Ok(q.credits)).unwrap();
        Some((temp, Ctx { ws }, report.projects[0].clone()))
    }

    #[test]
    fn edit_receipts_only_suggest_watching_files_that_were_rendered() {
        let (_temp, ctx, project) = speech_project();
        let mut report = recipes::EditReport::default();
        report.projects.push(project);
        report.projects.push(ctx.ws.projects().join("my-edit-2"));
        let result = ctx.edit_result(&report).unwrap();
        assert_eq!(
            result.json["project_slugs"],
            json!(["my-edit", "my-edit-2"])
        );
        assert!(result.text.contains("No draft rendered"));
        assert!(result.text.contains("-p my-edit`"));
        assert!(result.text.contains("-p my-edit-2`"));
        assert!(!result.text.contains("watch"));
        report.drafts.push(ctx.ws.outbox().join("my-edit-v1.mp4"));
        let one = ctx.edit_result(&report).unwrap();
        assert!(one.text.contains("watch the draft") && !one.text.contains("No draft rendered"));
        report.drafts.push(ctx.ws.outbox().join("my-edit-2-v1.mp4"));
        let both = ctx.edit_result(&report).unwrap();
        assert!(both.text.contains("watch each draft"));
    }

    #[test]
    fn status_keeps_numbered_drafts_in_order_and_named_finals_separate() {
        let (_temp, ctx, _) = speech_project();
        let out = ctx.ws.outbox();
        std::fs::create_dir(&out).unwrap();
        for file in [
            "my-edit-2-v11.mp4",
            "my-edit-v10-4x5.mp4",
            "my-edit-v2.mp4",
            "my-edit-v12-1x1-section.mp4",
            "my-edit-v3-section.mp4",
            "my-edit-final-16x9.mp4",
            "my-edit-notes.txt",
            "my-edit-v12.tmp.mp4",
        ] {
            std::fs::write(out.join(file), []).unwrap();
        }
        let result = ctx.status(StatusArgs::default()).unwrap();
        let relative = |name: &str| rel(&ctx.ws, &out.join(name));
        assert_eq!(
            result.json["drafts"],
            json!([relative("my-edit-v2.mp4"), relative("my-edit-v10-4x5.mp4")])
        );
        assert_eq!(
            result.json["finals"],
            json!([relative("my-edit-final-16x9.mp4")])
        );
        assert_eq!(
            result.json["sections"],
            json!([
                relative("my-edit-v3-section.mp4"),
                relative("my-edit-v12-1x1-section.mp4")
            ])
        );
        assert!(result.text.contains("  section "));
        assert!(!result.text.contains("my-edit-2-"));
        assert!(result.text.contains("  final "));
    }

    #[test]
    fn status_tells_how_far_apart_the_cameras_started() {
        let (_temp, ctx, dir) = speech_project();
        let file = dir.join(PROJECT_FILE);
        let mut project = Project::load(&file).unwrap();
        let id = project.assets[0].id.clone();
        let camera = veecut_engine::project::Camera {
            offset: Some(-1.3),
            ..Default::default()
        };
        project.cameras.insert(id, camera);
        project.save(&file).unwrap();
        let status = ctx.status(StatusArgs::default()).unwrap();
        assert_eq!(status.json["assets"][0]["offset"], json!(-1.3));
        assert!(status.text.contains("offset -1.30 s"), "{}", status.text);
    }

    #[test]
    fn damaged_default_project_reports_recovery_without_selecting_another_project() {
        let Some((_temp, ctx, dir)) = sample_project() else {
            return;
        };
        let file = dir.join(PROJECT_FILE);
        let before = std::fs::read(&file).unwrap();
        let older = ctx.ws.projects().join("older");
        std::fs::create_dir(&older).unwrap();
        let older_file = older.join(PROJECT_FILE);
        std::fs::copy(&file, &older_file).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&older_file)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(std::time::SystemTime::UNIX_EPOCH))
            .unwrap();
        ctx.apply_ops(
            r#"{"op":"add_marker","at":1,"note":"recover newest"}"#,
            &ProjectArg {
                project: Some(file.display().to_string()),
            },
        )
        .unwrap();
        std::fs::write(&file, b"{").unwrap();
        let error = ctx.status(StatusArgs::default()).err().unwrap();
        let error = format!("{error:#}");
        // Named by its folder, not its whole path: a temp folder is spelled differently once
        // resolved (`/private/var` on macOS, a short name on Windows).
        for detail in [
            dir.file_name().unwrap().to_string_lossy().into_owned(),
            PROJECT_FILE.into(),
            "most recently changed project".into(),
            "veecut undo".into(),
            "-p NAME".into(),
        ] {
            assert!(error.contains(&detail), "{error}");
        }
        let other = Path::new("projects").join("older").display().to_string();
        assert!(!error.contains(&other), "{error}");
        ctx.undo(UndoArgs::default(), false).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), before);
        assert_eq!(std::fs::read(older_file).unwrap(), before);
    }

    #[test]
    fn frame_sizes_are_positive_bounded_and_validated_before_rendering() {
        let Some((_temp, ctx, dir)) = sample_project() else {
            return;
        };
        let out = dir.join(".cache/zero-width.png");
        let error = ctx
            .frame(FrameArgs {
                width: Some(0),
                out: Some(out.clone()),
                ..Default::default()
            })
            .err()
            .expect("zero width was accepted");
        assert!(error.to_string().contains("width"), "{error:#}");
        assert!(!out.exists());
        ctx.apply_ops(
            r#"[{"op":"set","path":"/canvas/width","value":16},{"op":"set","path":"/canvas/height","value":8192}]"#,
            &ProjectArg::default(),
        )
        .unwrap();
        let frame = ctx.frame(FrameArgs::default()).unwrap();
        let picture = image::load_from_memory(frame.png.as_ref().unwrap()).unwrap();
        assert_eq!((picture.width(), picture.height()), (8, 3840));
        let length = ctx.project(&ProjectArg::default()).unwrap().1.duration();
        let sheet = ctx
            .frames(FramesArgs {
                every: Some(length + 1.0),
                ..Default::default()
            })
            .unwrap();
        let picture = image::load_from_memory(sheet.png.as_ref().unwrap()).unwrap();
        assert_eq!((picture.width(), picture.height()), (76, 3848));

        let file = dir.join(PROJECT_FILE);
        let mut damaged: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        damaged["canvas"]["width"] = json!(0);
        std::fs::write(&file, serde_json::to_vec(&damaged).unwrap()).unwrap();
        for result in [
            ctx.frame(FrameArgs::default()),
            ctx.frames(FramesArgs::default()),
        ] {
            let error = format!(
                "{:#}",
                result.err().expect("zero canvas width reached rendering")
            );
            assert!(error.contains("/canvas/width"), "{error}");
        }
    }

    #[test]
    fn file_errors_name_the_path_and_refuse_bad_render_outputs_before_work() {
        let Some((_temp, ctx, dir)) = sample_project() else {
            return;
        };
        let folder = dir.join("destination");
        std::fs::create_dir(&folder).unwrap();
        for result in [
            ctx.frame(FrameArgs {
                out: Some(folder.clone()),
                ..Default::default()
            }),
            ctx.frames(FramesArgs {
                out: Some(folder.clone()),
                ..Default::default()
            }),
            ctx.render(
                RenderArgs {
                    out: Some(folder.clone()),
                    ..Default::default()
                },
                &mut |_| panic!("a folder output reached the renderer"),
            ),
            qa(&folder),
        ] {
            let error = format!("{:#}", result.err().unwrap());
            assert!(error.contains("destination"), "{error}");
            assert!(error.contains("folder"), "{error}");
            assert!(error.contains("file name"), "{error}");
        }
        for name in ["draft.txt", "draft.webm", "draft"] {
            let path = dir.join(name);
            let error = ctx
                .render(
                    RenderArgs {
                        out: Some(path.clone()),
                        ..Default::default()
                    },
                    &mut |_| panic!("an unsupported extension reached the renderer"),
                )
                .err()
                .unwrap();
            let error = format!("{error:#}");
            assert!(error.contains(name), "{error}");
            assert!(
                error.contains(".mp4") && error.contains(".mov") && error.contains(".mkv"),
                "{error}"
            );
            assert!(!path.exists());
        }
        let locked = folder.join("locked.png");
        std::fs::write(&locked, b"keep this file").unwrap();
        let original = std::fs::metadata(&locked).unwrap().permissions();
        let mut permissions = original.clone();
        permissions.set_readonly(true);
        std::fs::set_permissions(&locked, permissions).unwrap();
        let result = ctx.frame(FrameArgs {
            width: Some(64),
            out: Some(locked.clone()),
            ..Default::default()
        });
        std::fs::set_permissions(&locked, original).unwrap();
        let error = format!("{:#}", result.err().unwrap());
        assert!(error.contains("locked.png"), "{error}");
        assert_eq!(std::fs::read(&locked).unwrap(), b"keep this file");
    }

    #[test]
    fn command_times_are_bounded_and_long_intervals_show_the_first_frame() {
        let Some((_temp, ctx, dir)) = sample_project() else {
            return;
        };
        let length = ctx.project(&ProjectArg::default()).unwrap().1.duration();
        let duration = format!("{length:.3}");
        let output = dir.join(".cache/time.png");
        for at in [
            -1.0,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            length + 1.0,
        ] {
            let result = ctx.frame(FrameArgs {
                at,
                out: Some(output.clone()),
                ..Default::default()
            });
            let error = format!(
                "{:#}",
                result.err().expect("invalid frame time was accepted")
            );
            assert!(error.contains(&duration), "{error}");
            let result = ctx.note(NoteArgs {
                note: "outside timeline".into(),
                at: Some(at),
                ..Default::default()
            });
            let error = format!(
                "{:#}",
                result.err().expect("invalid note time was accepted")
            );
            assert!(error.contains(&duration), "{error}");
        }
        for every in [-1.0, 0.0, f64::NAN, f64::INFINITY] {
            let result = ctx.frames(FramesArgs {
                every: Some(every),
                out: Some(output.clone()),
                ..Default::default()
            });
            let error = format!("{:#}", result.err().expect("invalid interval was accepted"));
            assert!(error.contains(&duration), "{error}");
        }
        for range in [
            "-1-1".into(),
            "0-nan".into(),
            "0-inf".into(),
            format!("0-{}", length + 1.0),
        ] {
            let result = ctx.render(
                RenderArgs {
                    range: Some(range),
                    ..Default::default()
                },
                &mut |_| panic!("invalid range reached the renderer"),
            );
            let error = format!(
                "{:#}",
                result.err().expect("invalid render time was accepted")
            );
            assert!(error.contains(&duration), "{error}");
        }
        assert!(!output.exists());
        let out = ctx
            .frames(FramesArgs {
                every: Some(length + 1.0),
                out: Some(output),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(out.json["times"], json!([0.0]));
        let picture = image::load_from_memory(out.png.as_ref().unwrap()).unwrap();
        assert!(picture.height() > 4);
    }

    #[test]
    fn empty_ops_are_errors_and_no_op_batches_leave_no_history() {
        let Some((_temp, ctx, dir)) = sample_project() else {
            return;
        };
        let file = dir.join(PROJECT_FILE);
        let before = std::fs::read(&file).unwrap();
        let history = || {
            std::fs::read_dir(dir.join(".history"))
                .map(|entries| entries.count())
                .unwrap_or(0)
        };
        let steps = history();
        let project = ProjectArg::default();
        for input in ["[]", "", " \n\t"] {
            let error = ctx.apply_ops(input, &project).err().unwrap().to_string();
            assert!(error.contains("no operations"), "{error}");
        }
        let loaded = Project::load(&file).unwrap();
        let error = ctx
            .apply_ops(r#"{"op":"cut_range","from":100,"to":200}"#, &project)
            .err()
            .unwrap();
        assert!(
            format!("{error:#}").contains(&format!("{:.3}", loaded.duration())),
            "{error:#}"
        );
        assert_eq!(std::fs::read(&file).unwrap(), before);
        assert_eq!(history(), steps);
        let name = loaded.name;
        for input in [
            json!({"op": "set", "path": "/name", "value": name}),
            json!([
                {"op": "set", "path": "/name", "value": "temporary name"},
                {"op": "set", "path": "/name", "value": name}
            ]),
        ] {
            let out = ctx.apply_ops(&input.to_string(), &project).unwrap();
            assert_eq!(out.text, "Nothing changed.");
            assert_eq!(out.json["changed"], false);
            assert_eq!(out.json["applied"], json!([]));
            assert_eq!(std::fs::read(&file).unwrap(), before);
            assert_eq!(history(), steps);
        }
    }

    #[test]
    fn status_shows_what_a_change_needs_and_what_waits_in_the_inbox() {
        let (_temp, ctx, dir) = speech_project();
        let mut project = Project::load(&dir.join(PROJECT_FILE)).unwrap();
        let ops: Vec<Op> = serde_json::from_value(json!([
            { "op": "add_text", "text": "Big *news*", "start": 1.0, "duration": 2.0, "preset": "hook" },
            { "op": "patch", "item": "clip-1", "patch": { "volume": 0.25 } },
            { "op": "split", "at": 4.0 },
            { "op": "patch", "item": "clip-2", "patch": { "muted": true, "volume": 1.0 } }
        ]))
        .unwrap();
        ops::apply_all(&mut project, &ops).unwrap();
        project.save(&dir.join(PROJECT_FILE)).unwrap();
        let trip = ctx.ws.inbox().join("trip");
        std::fs::create_dir_all(&trip).unwrap();
        for name in [
            "take 2.mp4",
            "trip/a.jpg",
            "trip/b.mov",
            "notes.pdf",
            ".hidden.mp4",
        ] {
            std::fs::write(ctx.ws.inbox().join(name), "x").unwrap();
        }
        let status = ctx.status(StatusArgs::default()).unwrap();
        for shown in [
            "clip-1 0:00.0-0:04.0 speech.mp4 from 0:00.0, volume 0.25",
            "clip-2 0:04.0-0:10.0 speech.mp4 from 0:04.0, muted",
            "text-1 0:01.0-0:03.0 \"Big *news*\" (hook)",
            "Waiting in inbox/: take 2.mp4, trip/ (2 files)",
        ] {
            assert!(status.text.contains(shown), "{shown}\n{}", status.text);
        }
        let clip = &status.json["tracks"][0]["items"][0]["item"];
        assert_eq!(
            (&clip["volume"], &clip["muted"]),
            (&json!(0.25), &json!(false))
        );
        assert_eq!(status.json["waiting"].as_array().unwrap().len(), 3);

        // What an edit uses no longer waits.
        project.assets[0].path = ctx.ws.inbox().join("take 2.mp4");
        project.save(&dir.join(PROJECT_FILE)).unwrap();
        let status = ctx.status(StatusArgs::default()).unwrap();
        assert_eq!(
            status.json["waiting"],
            json!(["inbox/trip/a.jpg", "inbox/trip/b.mov"])
        );
    }

    #[test]
    fn status_names_pictures_that_hide_others() {
        let (_temp, ctx, dir) = speech_project();
        let file = dir.join(PROJECT_FILE);
        let mut project = Project::load(&file).unwrap();
        for id in ["one", "two"] {
            project.assets.push(
                serde_json::from_value(json!({
                    "id": id, "path": format!("{id}.png"), "kind": "image", "role": "image",
                    "duration": 0.0, "width": 1080, "height": 1920, "fps": 0.0, "has_audio": false
                }))
                .unwrap(),
            );
        }
        let ops = |ops: Value| serde_json::from_value::<Vec<Op>>(ops).unwrap();
        let picture = |asset: &str, start: f64, more: Value| {
            let mut op = json!({"op": "add_clip", "asset": asset, "track": "broll", "start": start,
                "duration": 1.0});
            let fields = op.as_object_mut().unwrap();
            fields.extend(more.as_object().unwrap().clone());
            op
        };
        // B-roll over the speaker is what B-roll is for.
        let over = ops(json!([picture("one", 1.0, json!({}))]));
        ops::apply_all(&mut project, &over).unwrap();
        project.save(&file).unwrap();
        let status = ctx.status(StatusArgs::default()).unwrap();
        assert_eq!(status.json["covering"], json!([]));

        let more = ops(json!([
            {"op": "add_clip", "asset": "two", "track": "main", "duration": 6.0},
            picture("one", 11.0, json!({})),
            picture("one", 12.0, json!({})),
            picture("one", 14.0, json!({"frame": {"x": 0.1, "y": 0.1, "w": 0.3, "h": 0.2}}))
        ]));
        ops::apply_all(&mut project, &more).unwrap();
        project.save(&file).unwrap();
        let status = ctx.status(StatusArgs::default()).unwrap();
        let covering = &status.json["covering"];
        assert_eq!(covering.as_array().unwrap().len(), 1, "{covering}");
        assert_eq!(covering[0]["files"], json!(["one.png"]));
        assert_eq!(covering[0]["items"].as_array().unwrap().len(), 2);
        assert_eq!(
            (&covering[0]["from"], &covering[0]["to"]),
            (&json!(11.0), &json!(13.0))
        );
        assert!(status.text.contains("2 pictures on "), "{}", status.text);
    }

    /// A clip of a long recording: what was said outside of it is found all the same.
    #[test]
    fn a_clip_can_be_searched_beyond_what_it_plays() {
        let (_temp, ctx, dir) = speech_project();
        let whole = Transcript::load(&dir.join("transcript.json")).unwrap();
        whole
            .save(&ctx.ws.projects().join(".sources/abc/transcript.json"))
            .unwrap();
        let mut own = whole.clone();
        own.words.truncate(3);
        own.save(&dir.join("transcript.json")).unwrap();
        let file = dir.join(PROJECT_FILE);
        let mut project = Project::load(&file).unwrap();
        project.kind = VideoKind::Clips;
        project.tracks[0].items[0].duration = 3.0;
        project.tracks[0].items[0].clip_mut().unwrap().src_in = 1.0;
        project.save(&file).unwrap();

        let search = |phrase: &str, source: bool| {
            let found = ctx.transcript_search(TranscriptSearchArgs {
                phrase: phrase.into(),
                source,
                ..Default::default()
            });
            found.unwrap()
        };
        let end = search("end", false);
        assert!(
            end.text
                .contains("in this edit; the recording says it at 0:08.0"),
            "{}",
            end.text
        );
        assert_eq!(end.json["matches"], json!([]));
        assert_eq!(end.json["recording"][0]["source_start"], 8.0);
        let hello = search("hello there", true);
        let found = hello.json["matches"].as_array().unwrap();
        assert_eq!(found.len(), 2, "{}", hello.text);
        assert_eq!(
            (&found[0]["timeline"], &found[1]["timeline"]),
            (&json!(0.123), &json!(null))
        );
        assert!(search("rockets", true).text.starts_with("Nobody says"));
        let words = |source| {
            let read = ctx.transcript(TranscriptArgs {
                source,
                ..Default::default()
            });
            let read = read.unwrap().json;
            (
                read["sentences"].as_array().unwrap().len(),
                read["more_recorded"].clone(),
            )
        };
        assert_eq!(words(false), (2, json!(true)));
        assert_eq!(words(true), (4, json!(false)));

        // The part that is dragged in later has its captions at once.
        let more = json!([{"op": "add_clip", "asset": "speech", "src_in": 5.0, "duration": 4.0}]);
        ctx.apply_ops(&more.to_string(), &Default::default())
            .unwrap();
        ctx.captions(CaptionsArgs {
            rebuild: true,
            ..Default::default()
        })
        .unwrap();
        let project = Project::load(&file).unwrap();
        let captions = captions::to_srt(&project);
        assert!(captions.contains("End"), "{captions}");
        assert!(search("end", false).json["matches"][0]["timeline_start"].is_number());
    }

    #[test]
    fn status_before_the_first_edit_says_how_to_start() {
        let temp = tempfile::tempdir().unwrap();
        let ctx = Ctx {
            ws: Workspace::init(temp.path()).unwrap(),
        };
        let status = || ctx.status(StatusArgs::default()).unwrap();
        assert!(status().text.contains("veecut sample"), "{}", status().text);
        let trip = ctx.ws.inbox().join("our trip");
        std::fs::create_dir_all(&trip).unwrap();
        std::fs::write(trip.join("a.jpg"), "x").unwrap();
        let next = format!("veecut edit {}", recipes::quoted("inbox/our trip"));
        assert_eq!(status().json["next"], next);
        std::fs::write(ctx.ws.inbox().join("talk.mp4"), "x").unwrap();
        assert_eq!(status().json["next"], "veecut edit inbox/talk.mp4");
        assert!(status().text.contains("talk.mp4") && status().text.contains("our trip/ (1 file)"));
        // A project that was asked for by name is still an error when it is not there.
        let named = ProjectArg {
            project: Some("nope".into()),
        };
        assert!(ctx.status(named.into()).is_err());
    }

    #[test]
    fn a_vlog_without_a_song_is_cut_to_music_that_veecut_makes() {
        if media::ffprobe().is_err() {
            return;
        }
        let (_temp, ctx, _dir) = speech_project();
        std::fs::create_dir_all(ctx.ws.inbox()).unwrap();
        for n in 0..12 {
            image::RgbImage::from_pixel(64, 36, image::Rgb([20 * n, 90, 200]))
                .save(ctx.ws.inbox().join(format!("{n:02}.png")))
                .unwrap();
        }
        let edit = |kind: &str, music: Option<&str>, copy: Option<&str>| {
            let made = ctx.edit(
                EditArgs {
                    files: (0..12).map(|n| format!("{n:02}.png").into()).collect(),
                    kind: Some(kind.into()),
                    music: music.map(Into::into),
                    copy: copy.map(Into::into),
                    no_render: true,
                    ..Default::default()
                },
                &mut |_| {},
            );
            let made = made.unwrap_or_else(|error| panic!("{kind} {music:?}: {error:#}"));
            let slug = made.json["project_slugs"][0].as_str().unwrap().to_owned();
            let dir = ctx.ws.projects().join(slug);
            (Project::load(&dir.join(PROJECT_FILE)).unwrap(), dir)
        };
        for (music, file) in [(None, "music-beat-"), (Some("calm"), "music-pads-")] {
            let (project, dir) = edit("vlog", music, None);
            let song = recipes::music(&project).unwrap();
            assert!(
                song.path.to_string_lossy().contains(file),
                "{:?}",
                song.path
            );
            // Every picture is seen, and the music fades out with the last one.
            assert_eq!(project.main().items.len(), 12);
            let playing = project.tracks.iter().flat_map(|track| &track.items);
            let mut playing =
                playing.filter(|item| item.clip().is_some_and(|c| c.asset == song.id));
            let bed = playing.next().unwrap();
            assert!((bed.end() - project.main().items[11].end()).abs() < 0.05);
            assert!(bed.clip().unwrap().fade_out > 0.0);
            let beats = derive::beats(&ctx.ws, &project.asset_path(&dir, song)).unwrap();
            for cut in project
                .main()
                .items
                .iter()
                .skip(1)
                .filter(|item| item.clip().is_some_and(|clip| clip.transition.is_none()))
            {
                let off = beats.beats.iter().map(|beat| (beat - cut.start).abs());
                assert!(off.fold(1.0, f64::min) < 0.05, "a cut at {}", cut.start);
            }
        }
        let (promo, _) = edit("promo", None, Some("Sun\\nSea\\nJoin us"));
        assert!(recipes::music(&promo).is_some());
        assert!(
            (15.0..40.0).contains(&promo.duration()),
            "{}",
            promo.duration()
        );
    }

    #[test]
    fn an_edit_that_misses_something_gives_the_command_that_works() {
        if media::ffprobe().is_err() {
            return;
        }
        let (_temp, ctx, _dir) = speech_project();
        let trip = ctx.ws.inbox().join("our trip");
        std::fs::create_dir_all(&trip).unwrap();
        image::RgbImage::new(64, 36)
            .save(trip.join("a.png"))
            .unwrap();
        let ask = |args: EditArgs| {
            let error = ctx.edit(args, &mut |_| {}).err().unwrap();
            format!("{error:#}")
        };
        let film = |files: &[&str]| EditArgs {
            files: files.iter().map(PathBuf::from).collect(),
            kind: Some("music-video".into()),
            copy: Some("Sun\\nSea".into()),
            no_render: true,
            ..Default::default()
        };
        // Both things at once, with made-up names while there is nothing to use.
        std::fs::rename(&trip, ctx.ws.root.join("our trip")).unwrap();
        for waiting in ctx.ws.waiting().unwrap() {
            std::fs::remove_file(waiting).unwrap();
        }
        let error = ask(film(&[]));
        assert!(
            error.contains("music, which it is cut to") && error.contains("videos or pictures"),
            "{error}"
        );
        let own = recipes::quoted(r"Sun\nSea");
        assert!(
            error.ends_with(&format!(
                "For example: veecut edit clip1.mp4 clip2.mp4 --kind music-video --copy {own} --no-render --music song.mp3"
            )),
            "{error}"
        );
        let trip = recipes::quoted("our trip");
        // A song in the inbox makes it a command that runs as it is.
        let song = ctx.ws.inbox().join("song.wav");
        let made = std::process::Command::new(media::ffmpeg().unwrap())
            .args(["-v", "error", "-f", "lavfi", "-i", "sine=duration=4"])
            .arg(&song)
            .status()
            .unwrap();
        assert!(made.success());
        let error = ask(film(&["our trip"]));
        assert!(
            error.ends_with(&format!(
                "This works: veecut edit {trip} --kind music-video --copy {own} --no-render --music inbox/song.wav"
            )),
            "{error}"
        );
        // A file that is not there is named, and so is one that is no kind of video.
        let missing = ask(EditArgs {
            files: vec!["nowhere".into()],
            ..Default::default()
        });
        assert!(missing.contains("nowhere not found"), "{missing}");
    }

    #[test]
    fn ops_tell_what_changed_for_the_viewer_and_nothing_else() {
        let (_temp, ctx, dir) = speech_project();
        let file = dir.join(PROJECT_FILE);
        let mut project = Project::load(&file).unwrap();
        let faces = (0..40).map(|i| {
            serde_json::from_value(
                json!({"t": i as f64 * 0.25, "x": 0.3, "y": 0.3, "w": 0.4, "h": 0.24}),
            )
            .unwrap()
        });
        project.faces.insert("speech".into(), faces.collect());
        project.save(&file).unwrap();
        let run = |ops: Value| {
            ctx.apply_ops(&ops.to_string(), &Default::default())
                .unwrap()
        };

        // A size that fits every page but one.
        let page = |id: &str, start: f64, word: &str| {
            json!({"op": "add_item", "track": "captions", "item": {"id": id, "type": "caption",
                "start": start, "duration": 1.5, "words": [{"text": word, "start": 0.0, "end": 1.0}]}})
        };
        run(json!([
            page("cap-1", 1.0, "so"),
            page("cap-2", 3.0, "something"),
            page("cap-3", 5.0, "go")
        ]));
        let bigger = run(json!([{"op": "set", "path": "/captions/size", "value": 0.09}]));
        assert!(
            bigger.text.contains("1 of 3 caption pages is smaller"),
            "{}",
            bigger.text
        );
        assert_eq!(bigger.json["caption_layout"]["smaller"], 1);
        // Nothing of that is news when the volume or a cut elsewhere changes.
        for ops in [
            json!([{"op": "patch", "item": "clip-1", "patch": {"volume": 0.5}}]),
            json!([{"op": "cut_range", "from": 8.0, "to": 9.0}]),
        ] {
            let out = run(ops);
            assert!(!out.text.contains("caption"), "{}", out.text);
            assert_eq!(out.json["caption_layout"], Value::Null);
            assert_eq!(out.json["covered_faces"], json!([]));
        }

        // A title without a place finds one. On the face it is named, with the way off.
        let title = |more: Value| {
            let mut op = json!({"op": "add_text", "text": "Look", "preset": "title", "start": 0.0, "duration": 1.0});
            op.as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            run(json!([op]))
        };
        assert_eq!(title(json!({})).json["covered_faces"], json!([]));
        let on_face = title(json!({"position": {"x": 0.5, "y": 0.42}}));
        assert!(
            on_face.text.contains("text-2 covers the speaker's face"),
            "{}",
            on_face.text
        );
        let fix = on_face.json["covered_faces"][0]["fix"].clone();
        assert_eq!(run(json!([fix])).json["covered_faces"], json!([]));

        // So is one on another title.
        let words = |start: f64| {
            let op = json!({"op": "add_text", "text": "Buy *now*", "preset": "title",
                "position": {"x": 0.5, "y": 0.9}, "start": start, "duration": 1.0});
            run(json!([op]))
        };
        assert_eq!(words(6.0).json["covered_texts"], json!([]));
        let again = words(6.5);
        assert!(
            again
                .text
                .contains("lies over text-3 (\"Buy now\") from 0:06.5"),
            "{}",
            again.text
        );
        let fix = again.json["covered_texts"][0]["fix"].clone();
        assert_eq!(run(json!([fix])).json["covered_texts"], json!([]));
    }

    #[test]
    fn a_change_without_a_name_says_which_of_several_projects_it_was() {
        let (_temp, ctx, dir) = speech_project();
        let quieter = |volume: f64, project: ProjectArg| {
            let op = json!({"op": "patch", "item": "clip-1", "patch": {"volume": volume}});
            ctx.apply_ops(&op.to_string(), &project).unwrap().text
        };
        assert!(!quieter(0.5, ProjectArg::default()).contains("my-edit"));
        ctx.ws.copy_project(&dir, "Other").unwrap();
        let said = quieter(0.6, ProjectArg::default());
        let changed = ctx.ws.resolve_project(None).unwrap();
        let slug = changed.file_name().unwrap().to_str().unwrap();
        assert!(said.contains(&format!("This was {slug}")), "{said}");
        let named = ProjectArg {
            project: Some("my-edit".into()),
        };
        assert!(!quieter(0.7, named).contains("This was"));
    }

    #[test]
    fn status_leaves_the_words_of_captions_out_until_somebody_asks() {
        let (_temp, ctx, _dir) = speech_project();
        let page = |n: usize| {
            json!({"op": "add_item", "track": "captions", "item": {"id": format!("cap-{n}"),
                "type": "caption", "start": n as f64, "duration": 1.0,
                "words": [{"text": format!("word{n}"), "start": 0.0, "end": 1.0}]}})
        };
        let pages: Vec<Value> = (1..=3).map(page).collect();
        ctx.apply_ops(&json!(pages).to_string(), &Default::default())
            .unwrap();
        let status = |captions| {
            let args = StatusArgs {
                captions,
                ..Default::default()
            };
            let out = ctx.status(args).unwrap();
            let tracks = out.json["tracks"].as_array().unwrap().clone();
            let captions = tracks.into_iter().find(|t| t["kind"] == "captions");
            (out.text, captions.unwrap())
        };
        let (text, track) = status(false);
        assert!(
            text.contains("cap-1 to cap-3") && !text.contains("word2"),
            "{text}"
        );
        assert_eq!(track["items"], json!([]));
        assert!(
            track["left_out"]
                .as_str()
                .unwrap()
                .starts_with("3 caption pages")
        );
        let (text, track) = status(true);
        assert!(text.contains("cap-2 0:02.0-0:03.0 \"word2\""), "{text}");
        assert_eq!(track["items"][1]["item"]["words"], "word2");
        assert!(track.get("left_out").is_none());
    }

    #[test]
    fn a_whole_request_is_taken_back_with_one_undo() {
        let (_temp, ctx, dir) = speech_project();
        let file = dir.join(PROJECT_FILE);
        let before = std::fs::read(&file).unwrap();
        assert_eq!(ctx.ws.undos_to(&dir, &before).unwrap(), Some(0));
        for volume in [0.5, 0.6, 0.7] {
            let op = json!({"op": "patch", "item": "clip-1", "patch": {"volume": volume}});
            ctx.apply_ops(&op.to_string(), &Default::default()).unwrap();
        }
        assert_eq!(ctx.ws.undos_to(&dir, &before).unwrap(), Some(3));
        assert_eq!(ctx.ws.undos_to(&dir, b"another").unwrap(), None);
        let undo = |times| UndoArgs {
            times: NonZeroUsize::new(times),
            ..Default::default()
        };
        let out = ctx.undo(undo(3), false).unwrap();
        assert!(out.text.contains("the last 3 changes"), "{}", out.text);
        assert_eq!(std::fs::read(&file).unwrap(), before);
        // As many as there are.
        assert_eq!(ctx.undo(undo(9), true).unwrap().json["changes"], 3);
    }

    /// The sample is one clip of 10 s.
    #[test]
    fn ops_put_nothing_behind_the_end_and_say_when_the_picture_is_gone() {
        let (_temp, ctx, _dir) = speech_project();
        let run = |ops: Value| ctx.apply_ops(&ops.to_string(), &Default::default());
        let text =
            |start: f64| json!({"op": "add_text", "text": "Hi", "start": start, "duration": 3.0});
        let clip = |start: f64| json!({"op": "add_clip", "asset": "speech", "track": "broll", "start": start, "duration": 2.0});
        let inside = run(json!([text(1.0)])).unwrap();
        assert_eq!(inside.json["without_picture"], 0.0);
        let page = json!({"op": "add_item", "track": "captions", "item": {"id": "cap-1",
            "type": "caption", "start": 60.0, "duration": 1.0,
            "words": [{"text": "so", "start": 0.0, "end": 1.0}]}});
        for behind in [
            json!([text(500.0)]),
            json!([clip(12.0)]),
            json!([page]),
            json!([{"op": "move", "item": "text-1", "start": 30.0}]),
            json!([{"op": "patch", "item": "text-1", "patch": {"start": 30.0}}]),
            // The first follows the video, the second does not follow the first.
            json!([text(10.0), text(20.0)]),
        ] {
            let error = run(behind).err().unwrap().to_string();
            assert!(error.contains("past the end of the video"), "{error}");
        }
        // One after the other is what an end card and a longer ending are made of.
        let longer = run(json!([clip(10.0), text(12.0)])).unwrap();
        assert_eq!(longer.json["without_picture"], 3.0);
        assert!(
            longer
                .text
                .contains("15.0 s long now, and the last 3.0 s have no picture"),
            "{}",
            longer.text
        );
        let same = run(json!([{"op": "patch", "item": "clip-1", "patch": {"volume": 0.5}}]));
        assert!(!same.unwrap().text.contains("no picture"));

        let gone = run(json!([{"op": "cut_range", "from": 0.0, "to": 9999.0}])).unwrap();
        assert!(gone.text.contains("No clip is left"), "{}", gone.text);
        // Text on a plain ground needs no picture and has no end yet.
        let card = run(json!([text(0.0), text(5.0)])).unwrap();
        assert!(!card.text.contains("no picture"), "{}", card.text);
    }

    #[test]
    fn a_wrong_op_says_where_the_right_ones_are() {
        let (_temp, ctx, _dir) = speech_project();
        for wrong in [
            json!([{"op": "set_caption_style", "size": 0.06}]),
            json!([{"op": "patch", "item": "clip-1", "patch": {"loudness": 2}}]),
            json!([{"op": "set", "path": "/captions/sise", "value": 0.08}]),
        ] {
            let error = ctx.apply_ops(&wrong.to_string(), &Default::default());
            let error = format!("{:#}", error.err().unwrap());
            assert!(error.contains("`veecut schema`"), "{error}");
        }
    }

    #[test]
    fn added_music_plays_under_the_edit_and_never_makes_it_longer() {
        if media::ffprobe().is_err() {
            return;
        }
        let (_temp, ctx, dir) = speech_project();
        let kit = veecut_engine::sfx::kit(&ctx.ws).unwrap();
        let file = |sound| kit.iter().find(|k| k.sound == sound).unwrap().path.clone();
        let (song, tick) = (
            file(veecut_engine::sfx::Sound::Outro),
            file(veecut_engine::sfx::Sound::Tick),
        );
        let add = |files: &[&PathBuf], role: Option<&str>| {
            ctx.add(AddArgs {
                files: files.iter().map(|&f| f.clone()).collect(),
                role: role.map(Into::into),
                ..Default::default()
            })
            .unwrap()
        };
        let playing = || {
            let project = Project::load(&dir.join(PROJECT_FILE)).unwrap();
            assert_eq!(project.duration(), 10.0);
            let music = project.track_index("music").unwrap();
            let clips = project.tracks[music].items.iter();
            clips
                .map(|item| (item.clip().unwrap().asset.clone(), item.end()))
                .collect::<Vec<_>>()
        };
        let before = Project::load(&dir.join(PROJECT_FILE)).unwrap();
        let out = add(&[&song, &song], Some("music"));
        let first = out.json["added"][0]["id"].as_str().unwrap().to_owned();
        let laid = playing();
        assert!(laid.iter().all(|(asset, _)| *asset == first), "{laid:?}");
        assert_eq!(laid.last().unwrap().1, 10.0);
        assert_eq!(out.json["added"][0]["playing"], true);
        assert_eq!(out.json["added"][1]["playing"], false);
        // Another song takes its place, in one undo step.
        let next = add(&[&song], Some("music")).json["added"][0]["id"].clone();
        assert!(playing().iter().all(|(asset, _)| *asset == next));
        for _ in 0..2 {
            ctx.undo(Default::default(), false).unwrap();
        }
        let undone = Project::load(&dir.join(PROJECT_FILE)).unwrap();
        assert_eq!(undone.tracks, before.tracks);
        // A click is no song: it waits for a place of its own.
        let out = add(&[&tick], None);
        assert_eq!(out.json["added"][0]["role"], "sfx");
        assert_eq!(out.json["added"][0]["playing"], false);
        assert!(playing().is_empty());
    }

    #[test]
    fn undo_and_redo_restore_snapshots_when_current_project_is_damaged() {
        let Some((_temp, ctx, dir)) = sample_project() else {
            return;
        };
        let file = dir.join(PROJECT_FILE);
        for project in [
            ProjectArg::default(),
            ProjectArg {
                project: Some(file.display().to_string()),
            },
        ] {
            let before = std::fs::read(&file).unwrap();
            let marker = r#"{"op":"add_marker","at":1,"note":"recover me"}"#;
            ctx.apply_ops(marker, &project).unwrap();
            std::fs::write(&file, b"{").unwrap();
            ctx.undo(project.clone().into(), false).unwrap();
            assert_eq!(std::fs::read(&file).unwrap(), before);

            ctx.apply_ops(marker, &project).unwrap();
            let changed = std::fs::read(&file).unwrap();
            ctx.undo(project.clone().into(), false).unwrap();
            std::fs::write(&file, b"{").unwrap();
            ctx.undo(project.into(), true).unwrap();
            assert_eq!(std::fs::read(&file).unwrap(), changed);
        }
    }

    #[test]
    fn final_quality_section_preserves_deliveries_and_uses_the_next_shared_number() {
        let Some((_temp, ctx, dir)) = sample_project() else {
            return;
        };
        let slug = dir.file_name().unwrap().to_string_lossy();
        let out = ctx.ws.outbox();
        let delivery = out.join(format!("{slug}-final-1x1.mp4"));
        let old_test = out.join(format!("{slug}-v3-1x1-section.mp4"));
        for file in [&delivery, &old_test] {
            std::fs::write(file, b"previous").unwrap();
        }
        let args = |out| RenderArgs {
            final_: true,
            aspect: Some("1:1".into()),
            range: Some("1-1.5".into()),
            out,
            ..Default::default()
        };
        for file in [
            &delivery,
            &old_test,
            &out.join("other-final.mp4"),
            &out.join("other-v4-9x16.mp4"),
            &out.join("other-FINAL-1X1.MP4"),
        ] {
            let error = ctx
                .render(args(Some(file.clone())), &mut |_| {
                    panic!("reserved destination reached the encoder")
                })
                .err()
                .unwrap();
            assert!(format!("{error:#}").contains("--out"), "{error:#}");
        }
        let result = ctx.render(args(None), &mut |_| {}).unwrap();
        let section = out.join(format!("{slug}-v4-1x1-section.mp4"));
        assert!(section.is_file());
        let status = ctx.status(StatusArgs::default()).unwrap();
        assert_eq!(result.json["path"], status.json["sections"][1]);
        assert_eq!(
            ctx.ws.root.join(result.json["path"].as_str().unwrap()),
            section
        );
        assert_eq!(result.json["range"], json!({"from": 1.0, "to": 1.5}));
        assert!(result.text.contains("section 1–1.5 s"));
        for file in [&delivery, &old_test] {
            assert_eq!(std::fs::read(file).unwrap(), b"previous");
        }
    }

    #[test]
    fn output_commands_preserve_projects_style_and_source_files() {
        let Some((_temp, ctx, dir)) = sample_project() else {
            return;
        };
        for path in [
            dir.join(PROJECT_FILE),
            ctx.ws.root.join("my-style.toml"),
            ctx.ws.root.join("recording.mp4"),
        ] {
            let before = std::fs::read(&path).unwrap();
            let frame = ctx.frame(FrameArgs {
                out: Some(path.clone()),
                ..Default::default()
            });
            let frames = ctx.frames(FramesArgs {
                out: Some(path.clone()),
                ..Default::default()
            });
            let mut rendered = false;
            let render = ctx.render(
                RenderArgs {
                    out: Some(path.clone()),
                    range: Some("0-1".into()),
                    ..Default::default()
                },
                &mut |_| rendered = true,
            );
            for result in [frame, frames, render] {
                let error = format!("{:#}", result.err().expect("protected output was accepted"));
                assert!(error.contains(&path.display().to_string()), "{error}");
            }
            assert!(!rendered, "protected output reached the renderer");
            assert_eq!(std::fs::read(&path).unwrap(), before);
        }
        let cache = dir.join(".cache");
        std::fs::create_dir_all(&cache).unwrap();
        let file = dir.join(PROJECT_FILE);
        if symlink(&file, &cache.join("frame-0.00.png")) {
            assert!(ctx.frame(FrameArgs::default()).is_err());
        }
        if symlink(&file, &cache.join("frames.png")) {
            assert!(ctx.frames(FramesArgs::default()).is_err());
        }
        let final_path = ctx.ws.outbox().join(format!(
            "{}-final.mp4",
            dir.file_name().unwrap().to_string_lossy()
        ));
        if symlink(&file, &final_path) {
            assert!(
                ctx.render(
                    RenderArgs {
                        final_: true,
                        ..Default::default()
                    },
                    &mut |_| panic!("protected default output reached the renderer"),
                )
                .is_err()
            );
        }
    }

    #[test]
    fn captions_saved_as_subtitles_come_back_the_same_or_as_a_second_language() {
        let (_temp, ctx, dir) = speech_project();
        ctx.captions(CaptionsArgs {
            rebuild: true,
            ..Default::default()
        })
        .unwrap();
        let load = || Project::load(&dir.join(PROJECT_FILE)).unwrap();
        let import = |given: &str, second| {
            ctx.captions(CaptionsArgs {
                import: Some(given.into()),
                second,
                ..Default::default()
            })
        };
        let before = load();
        let srt = captions::to_srt(&before);
        let file = dir.join("mine.srt");
        std::fs::write(&file, &srt).unwrap();
        import(&file.display().to_string(), false).unwrap();
        assert_eq!(load().tracks, before.tracks);
        // An agent sends the text itself.
        let done = import(&srt.replace("Hello", "Kumusta"), false).unwrap();
        assert_eq!(done.json["imported"]["late"], 0);
        assert!(captions::to_srt(&load()).contains("Kumusta"));
        let done = import(&srt, true).unwrap();
        let second = load();
        let last = second.tracks.last().unwrap();
        assert_eq!(done.json["imported"]["lines"], last.items.len());
        assert_eq!(last.kind, TrackKind::Text);
        assert!(captions::to_srt(&second).contains("Kumusta"));
        assert!(import("no such file.srt", false).is_err());
        let alone = CaptionsArgs {
            second: true,
            ..Default::default()
        };
        assert!(ctx.captions(alone).is_err());
    }

    #[test]
    fn caption_rebuilds_keep_corrections_on_request_and_never_erase_pages() {
        let (_temp, ctx, dir) = speech_project();
        let rebuild = |keep_matching| {
            ctx.captions(CaptionsArgs {
                rebuild: true,
                keep_matching,
                ..Default::default()
            })
        };
        rebuild(false).unwrap();
        let file = dir.join(PROJECT_FILE);
        let srt = || captions::to_srt(&Project::load(&file).unwrap());
        let clip = Project::load(&file).unwrap().main().items[0].id.clone();
        ctx.ws
            .edit_project(&dir, |p| {
                let track = p.track_of_kind(TrackKind::Captions).unwrap();
                ops::apply_all(
                    p,
                    &[
                        Op::Set {
                            path: format!("/tracks/{track}/items/0/words/0/text"),
                            value: json!("Howdy,"),
                        },
                        Op::Duplicate { item: clip.clone() },
                    ],
                )?;
                Ok(())
            })
            .unwrap();

        // The corrected page keeps its words; the replay is captioned from the transcript.
        let kept = rebuild(true).unwrap();
        let counts = |out: &Out| {
            let r = &out.json["rebuilt"];
            [&r["added"], &r["different_words"], &r["kept"]].map(|n| n.as_u64().unwrap())
        };
        assert_eq!(counts(&kept), [4, 1, 1], "{}", kept.text);
        assert!(
            kept.text
                .contains("(4 added). Kept the current words on 1 page at unchanged times"),
            "{}",
            kept.text
        );
        assert_eq!(
            (
                srt().matches("Howdy,").count(),
                srt().matches("Hello,").count()
            ),
            (1, 1)
        );

        ctx.undo(UndoArgs::default(), false).unwrap();
        assert_eq!(srt().matches("Howdy,").count(), 1);
        let replaced = rebuild(false).unwrap();
        assert_eq!(counts(&replaced), [4, 1, 0]);
        assert!(
            replaced
                .text
                .contains("replaced different words on 1 page at unchanged times"),
            "{}",
            replaced.text
        );
        assert_eq!(
            (
                srt().matches("Howdy,").count(),
                srt().matches("Hello,").count()
            ),
            (0, 2)
        );

        let before = std::fs::read(&file).unwrap();
        let error = |out: Result<Out>| format!("{:#}", out.err().expect("expected an error"));
        assert!(
            error(ctx.captions(CaptionsArgs {
                keep_matching: true,
                ..Default::default()
            }))
            .contains("--rebuild")
        );
        // Without words for the recording VeeCut listens to it, and its file is gone here.
        let path = dir.join("transcript.json");
        let mut t = Transcript::load(&path).unwrap();
        t.asset = "other".into();
        t.save(&path).unwrap();
        assert!(error(rebuild(true)).contains("speech.mp4"));
        t.asset = "speech".into();
        t.words.clear();
        t.save(&path).unwrap();
        assert!(error(rebuild(false)).contains("speech.mp4"));
        assert_eq!(std::fs::read(&file).unwrap(), before);
    }

    #[test]
    fn transcript_reports_both_sentence_edges_at_millisecond_precision() {
        let (_temp, ctx, _) = speech_project();
        let out = ctx.transcript(TranscriptArgs::default()).unwrap();
        assert_eq!(out.json["sentences"][0]["source_start"], 1.123);
        assert_eq!(out.json["sentences"][0]["source_end"], 2.789);
        assert_eq!(out.json["sentences"][0]["timeline_start"], 1.123);
        assert_eq!(out.json["sentences"][0]["timeline_end"], 2.789);
        assert!(out.text.contains("0:01.123") && out.text.contains("0:02.789"));
        assert_eq!(time_ms(59.9999), "1:00.000");
    }

    #[test]
    fn the_transcript_reads_like_the_edit_and_with_source_like_the_recording() {
        let (_temp, ctx, dir) = speech_project();
        let path = dir.join(PROJECT_FILE);
        let mut project = Project::load(&path).unwrap();
        // "Hello," and "Keep." go.
        for (from, to) in [(2.9, 3.6), (1.0, 1.48)] {
            ops::apply(&mut project, &Op::CutRange { from, to }).unwrap();
        }
        project.save(&path).unwrap();
        let read = |source: bool| {
            let args = TranscriptArgs {
                source,
                ..Default::default()
            };
            ctx.transcript(args).unwrap().json["sentences"].clone()
        };
        let edit = read(false);
        assert_eq!(edit[0]["text"], "there.");
        assert_eq!(edit[0]["timeline_start"], 1.02);
        assert_eq!(edit[1]["text"], "Keep.");
        assert!(edit[1]["timeline_start"].is_null());
        assert_eq!(read(true)[0]["text"], "Hello, there.");
    }

    #[test]
    fn phrase_commands_reject_missing_or_unrelated_transcripts_without_saving() {
        let (_temp, ctx, dir) = speech_project();
        let mut transcript = Transcript::load(&dir.join("transcript.json")).unwrap();
        transcript.asset = "another-recording".into();
        transcript.save(&dir.join("transcript.json")).unwrap();
        let before = std::fs::read(dir.join(PROJECT_FILE)).unwrap();
        let error = ctx
            .cut_phrase(CutPhraseArgs {
                phrase: "hello there".into(),
                occurrence: Some(1),
                ..Default::default()
            })
            .err()
            .unwrap();
        assert!(error.to_string().contains("transcript asset"));
        assert_eq!(before, std::fs::read(dir.join(PROJECT_FILE)).unwrap());
        let error = project_transcript(
            &dir.join("missing"),
            &Project::load(&dir.join(PROJECT_FILE)).unwrap(),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("`veecut captions --rebuild`"), "{error}");
    }

    #[test]
    fn model_and_effort_flags_override_saved_choices() {
        let saved = Some("opus".to_string());
        assert_eq!(pick(saved.clone(), None, "--model").unwrap(), saved);
        assert_eq!(
            pick(saved.clone(), Some(" sonnet "), "--model").unwrap(),
            Some("sonnet".into())
        );
        assert_eq!(
            pick(saved.clone(), Some("default"), "--model").unwrap(),
            None
        );
        assert!(pick(saved, Some("  "), "--effort").is_err());
    }

    #[test]
    fn model_list_shows_models_and_efforts_per_agent() {
        let claude = describe_models(
            AgentKind::Claude,
            &agent::known_models(AgentKind::Claude),
            &agent::efforts(AgentKind::Claude, None),
            None,
        );
        assert!(claude.starts_with("Claude (claude)\n  models:\n"));
        assert!(claude.contains(agent::ULTRACODE), "{claude}");
        let gemini = describe_models(
            AgentKind::Gemini,
            &agent::known_models(AgentKind::Gemini),
            &agent::efforts(AgentKind::Gemini, None),
            Some("offline"),
        );
        assert!(gemini.contains("efforts: none") && gemini.contains("built-in list only: offline"));
        let omp = describe_models(
            AgentKind::OhMyPi,
            &agent::known_models(AgentKind::OhMyPi),
            &agent::efforts(AgentKind::OhMyPi, None),
            None,
        );
        assert!(
            omp.starts_with("oh-my-pi (omp)\n  models:\n    none built in\n  efforts:\n"),
            "{omp}"
        );
    }

    #[test]
    fn usage_line_without_report_is_only_the_time() {
        assert_eq!(usage_line(None, 41.6), "42 s");
        assert_eq!(usage_json(None, 2.0), json!({ "seconds": 2.0 }));
    }

    #[test]
    fn usage_json_keeps_counts_and_marks_context_only_reports_as_uncounted() {
        let counted = agent::Usage {
            input_tokens: 10,
            output_tokens: 5,
            cached_tokens: 50,
            cost_usd: Some(0.0),
            turns: Some(1),
            ..Default::default()
        };
        assert_eq!(
            usage_json(Some(&counted), 3.0),
            json!({
                "seconds": 3.0, "input_tokens": 10, "output_tokens": 5, "cached_tokens": 50,
                "total_tokens": 65, "cost_usd": 0.0, "free_plan_quota": false, "turns": 1,
            })
        );
        let context = agent::Usage {
            context_tokens: Some(53_000),
            context_capacity: Some(200_000),
            cost_usd: Some(0.045),
            ..Default::default()
        };
        assert_eq!(
            usage_json(Some(&context), 3.0),
            json!({
                "seconds": 3.0, "input_tokens": null, "output_tokens": null,
                "cached_tokens": null, "total_tokens": null, "cost_usd": 0.045,
                "free_plan_quota": false, "turns": null,
                "context_tokens": 53_000, "context_capacity": 200_000,
            })
        );
    }

    #[test]
    fn json_results_write_f32_fields_as_project_json_does() {
        let out = Out::new(
            "",
            json!({"size": 0.045f32, "stroke": 0.12f32, "list": [0.25f32, 0.1f32],
                   "seconds": 17.6, "tenth": 0.1, "count": 16}),
        );
        assert_eq!(out.json["size"].as_f64(), Some(0.045));
        assert_eq!(out.json["stroke"].as_f64(), Some(0.12));
        assert_eq!(out.json["list"], json!([0.25, 0.1]));
        // Numbers computed as f64 and integers stay exactly as they were.
        assert_eq!(out.json["seconds"].as_f64(), Some(17.6));
        assert_eq!(out.json["tenth"].as_f64(), Some(0.1));
        assert_eq!(out.json["count"], json!(16));
        let text = out.json.to_string();
        assert!(!text.contains("0.0450000"), "{text}");
    }

    #[test]
    fn agent_progress_shows_each_step_once_and_each_failure_once() {
        let mut steps = Steps::default();
        // A step is reported when it starts and again as it ends; only the start prints.
        assert!(
            steps
                .lines("a", "Reading project status", "", None)
                .is_some()
        );
        assert_eq!(
            steps.lines("a", "Reading project status", "", Some(true)),
            None
        );
        // A failure prints once, with the first line of what went wrong, even for a step that
        // first appears already finished.
        let failed = steps
            .lines(
                "b",
                "veecut ops",
                "no item clip-9\nmore detail",
                Some(false),
            )
            .unwrap();
        assert!(failed.contains("veecut ops") && failed.contains("no item clip-9"));
        assert!(!failed.contains("more detail"));
        assert_eq!(steps.lines("b", "veecut ops", "again", Some(false)), None);
        steps.lines("c", "Making the change", "", None);
        let said = "Exit code 1\nerror: there is no clip-9";
        let failed = steps.lines("c", "Made the change", said, Some(false));
        let failed = failed.unwrap();
        assert!(failed.contains("Making the change") && failed.contains("there is no clip-9"));
        assert!(!failed.contains("Exit code"), "{failed}");
    }

    #[test]
    fn agent_json_names_the_agent_that_did_the_work_and_each_switch() {
        let after = agent::Unavailable {
            agent: AgentKind::Claude,
            kind: agent::FailureKind::Limit,
            message: "Claude has hit a usage or rate limit.".into(),
        };
        let document = agent_json(
            AgentKind::Codex,
            "Cut the pause.",
            &[(AgentKind::Codex, after)],
            json!({ "seconds": 3.0 }),
            false,
        );
        assert_eq!(
            document,
            json!({
                "agent": "codex",
                "answer": "Cut the pause.",
                "switched": [{
                    "from": "claude",
                    "to": "codex",
                    "kind": "limit",
                    "message": "Claude has hit a usage or rate limit.",
                }],
                "usage": { "seconds": 3.0 },
            })
        );
        let stopped = agent_json(AgentKind::Codex, "", &[], json!({ "seconds": 1.0 }), true);
        assert_eq!(stopped["stopped"], true);
    }

    #[test]
    fn a_catalog_refresh_names_the_updates_a_person_can_install() {
        let report = skills::SyncReport {
            commit: "c".into(),
            entries: 732,
            categories: 9,
        };
        let update = |repo: &str, to: &str, updated| skills::UpdateReport {
            repo: repo.into(),
            from: "1".into(),
            to: to.into(),
            updated,
            error: None,
            skipped: None,
        };
        assert_eq!(
            refreshed(
                &report,
                &[
                    update("a/same", "1", false),
                    update("a/moved", "2", false),
                    update("b/moved", "2", false)
                ]
            ),
            "Catalog refreshed: 732 skills; updates available for a/moved, b/moved (`veecut skills update` installs them)"
        );
        assert_eq!(
            refreshed(&report, &[update("a/moved", "2", true)]),
            "Catalog refreshed: 732 skills; 1 installed skills updated"
        );
    }

    #[test]
    fn agent_and_connect_refuse_inside_an_agent_run() {
        assert!(refuse_in_agent_run("agent", None).is_ok());
        assert!(refuse_in_agent_run("agent", Some(OsStr::new(""))).is_ok());
        let error = refuse_in_agent_run("connect", Some(OsStr::new("1")))
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("`veecut connect`") && error.contains(agent::AGENT_RUN_ENV),
            "{error}"
        );
    }

    #[test]
    fn model_listing_needs_no_workspace_but_a_run_does() {
        let empty = tempfile::tempdir().unwrap();
        let listing = AgentArgs {
            models: true,
            with: Some("gemini".into()),
            ..Default::default()
        };
        let out = agent_command(Some(empty.path()), listing, false).unwrap();
        assert!(out.text.starts_with("Gemini CLI (gemini)"), "{}", out.text);
        let run = AgentArgs {
            prompt: Some("tighter cuts".into()),
            with: Some("gemini".into()),
            ..Default::default()
        };
        let error = agent_command(Some(empty.path()), run, false).err().unwrap();
        assert!(format!("{error:#}").contains("not inside a VeeCut workspace"));
    }

    #[test]
    fn check_frames_reject_protected_folders_and_symlink_aliases() {
        let temp = tempfile::tempdir().unwrap();
        let ws = Workspace {
            root: temp.path().to_owned(),
        };
        for folder in ["inbox", "outbox", "projects/check/.cache"] {
            std::fs::create_dir_all(ws.root.join(folder)).unwrap();
        }
        let cache = resolved(&ws.root.join("projects/check/.cache")).unwrap();
        assert_eq!(
            frame_output_path(&ws, &cache.join("check.png")).unwrap(),
            cache.join("check.png")
        );
        for path in [
            "inbox/check.png",
            "outbox/new/check.png",
            "projects/../outbox/check.png",
        ] {
            assert!(frame_output_path(&ws, &ws.root.join(path)).is_err());
        }
        if symlink(&ws.outbox(), &cache.join("alias")) {
            assert!(frame_output_path(&ws, &cache.join("alias/new/check.png")).is_err());
        }
        let source = ws.inbox().join("source");
        std::fs::write(&source, b"original").unwrap();
        if symlink(&source, &cache.join("check.png")) {
            assert!(frame_output_path(&ws, &cache.join("check.png")).is_err());
        }
    }

    #[test]
    fn resolved_keeps_canonical_paths() {
        let temp = tempfile::tempdir().unwrap();
        // On Windows this is the verbatim `\\?\C:\...` form.
        let canonical = temp.path().canonicalize().unwrap();
        assert_eq!(resolved(&canonical).unwrap(), canonical);
        let missing = canonical.join("new/frame.png");
        assert_eq!(resolved(&missing).unwrap(), missing);
    }

    #[test]
    fn render_refuses_outputs_in_inbox() {
        let (_temp, ctx, _) = speech_project();
        std::fs::create_dir_all(ctx.ws.inbox()).unwrap();
        let source = ctx.ws.inbox().join("source.mp4");
        std::fs::write(&source, b"original").unwrap();
        for out in [
            source.clone(),
            ctx.ws.root.join("projects/../inbox/source.mp4"),
        ] {
            let args = RenderArgs {
                out: Some(out),
                ..Default::default()
            };
            let error = ctx.render(args, &mut |_: &str| {}).err().unwrap();
            assert!(format!("{error:#}").contains("inbox"), "{error:#}");
        }
        assert_eq!(std::fs::read(&source).unwrap(), b"original");
    }

    #[test]
    fn ops_cannot_hand_a_sourced_file_to_another_asset() {
        let (_temp, ctx, dir) = speech_project();
        let file = dir.join(PROJECT_FILE);
        let mut project = Project::load(&file).unwrap();
        project.assets.push(
            serde_json::from_value(json!({
                "id": "asset-2", "path": "other.mp4", "kind": "video", "role": "broll",
                "duration": 10.0, "width": 1080, "height": 1920, "fps": 30.0, "has_audio": false
            }))
            .unwrap(),
        );
        project.sources.insert(
            "speech".into(),
            serde_json::from_value(json!({
                "url": "https://example.org/speech", "license": "CC BY-NC 2.0",
                "flag": true, "flag_reason": "non-commercial"
            }))
            .unwrap(),
        );
        project.save(&file).unwrap();
        let before = std::fs::read(&file).unwrap();
        let mut swapped = serde_json::to_value(&project.assets).unwrap();
        swapped[0]["id"] = json!("asset-2");
        swapped[1]["id"] = json!("speech");
        let mut copy = serde_json::to_value(&project.assets[0]).unwrap();
        copy["id"] = json!("copy");
        copy["path"] = json!("./speech.mp4");
        for op in [
            json!({"op": "set", "path": "/assets/1/path", "value": "speech.mp4"}),
            json!([
                {"op": "set", "path": "/assets/0/path", "value": "other.mp4"},
                {"op": "set", "path": "/assets/1/path", "value": "speech.mp4"}
            ]),
            json!({"op": "set", "path": "/assets", "value": swapped}),
            json!({"op": "set", "path": "/assets/-", "value": copy}),
        ] {
            let error = ctx
                .ops(OpsArgs {
                    ops: Some(op.to_string()),
                    ..Default::default()
                })
                .err()
                .unwrap();
            assert_eq!(format!("{error:#}"), APPROVAL_IS_HUMAN, "{op}");
        }
        assert_eq!(before, std::fs::read(&file).unwrap());
        let elsewhere = json!({"op": "set", "path": "/assets/1/path", "value": "elsewhere.mp4"});
        ctx.ops(OpsArgs {
            ops: Some(elsewhere.to_string()),
            ..Default::default()
        })
        .unwrap();
        let saved = Project::load(&file).unwrap();
        assert_eq!(saved.assets[1].path, Path::new("elsewhere.mp4"));
        assert!(saved.sources["speech"].blocks_final());
    }

    #[test]
    fn cli_skills_only_accepts_every_section() {
        use clap::Parser as _;

        for section in look::SECTION_NAMES {
            let cli = crate::Cli::try_parse_from([
                "veecut",
                "skills",
                "apply",
                "mine",
                "--only",
                section,
                "--dry-run",
            ])
            .unwrap();
            let crate::Command::Skills {
                command: Some(SkillsCommand::Apply { only, dry_run, .. }),
            } = cli.command
            else {
                panic!("expected skills apply");
            };
            assert_eq!(only.as_deref(), Some(section));
            assert!(dry_run);
            let parsed = crate::Cli::try_parse_from([
                "veecut",
                "skills",
                "list",
                "--installed",
                "--only",
                section,
                "--query",
                "mix",
                "--mixes",
            ])
            .unwrap();
            let crate::Command::Skills {
                command: Some(SkillsCommand::List { filters, .. }),
            } = parsed.command
            else {
                panic!("expected skills list");
            };
            assert_eq!(filters.only.as_deref(), Some(section));
            assert_eq!(filters.query.as_deref(), Some("mix"));
            assert!(filters.mixes);
        }
        assert!(
            crate::Cli::try_parse_from(["veecut", "skills", "apply", "mine", "--only", "unknown",])
                .is_err()
        );
        for flags in [
            &["--mixes"][..],
            &["--only", "music"],
            &["--query", "News"],
            &["--installed", "--only", "unknown"],
        ] {
            assert!(
                crate::Cli::try_parse_from(
                    ["veecut", "skills", "list"]
                        .into_iter()
                        .chain(flags.iter().copied())
                )
                .is_err(),
                "{flags:?}"
            );
        }
    }

    #[test]
    fn skills_only_dry_run_then_apply_preserves_other_sections_and_undoes_once() {
        let (_temp, ctx, dir) = speech_project();
        let skill = ctx.ws.skill_dirs()[0].join("parts");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(
            skill.join("SKILL.md"),
            "---\nname: parts\ndescription: Section test\n---\n",
        )
        .unwrap();
        std::fs::write(
            skill.join(look::LOOK_FILE),
            "schema = 2\naspect = '1:1'\n[captions]\nsize = 0.07\n",
        )
        .unwrap();
        let file = dir.join(PROJECT_FILE);
        let before = std::fs::read(&file).unwrap();
        let original = Project::load(&file).unwrap();
        let args = |dry_run| SkillsApplyArgs {
            name: "parts".into(),
            only: Some("canvas".into()),
            dry_run,
            ..Default::default()
        };
        // A broken neighbor must not block this pack's dry run, Apply or digest check.
        let neighbor = skill.with_file_name("unrelated");
        std::fs::create_dir_all(&neighbor).unwrap();
        std::fs::write(neighbor.join("SKILL.md"), [0xff]).unwrap();
        let dry_run = ctx.skill_apply(args(true), false).unwrap();
        assert_eq!(dry_run.json["only"], "canvas");
        assert!(dry_run.json["ops"].as_u64().unwrap() > 0);
        assert_eq!(before, std::fs::read(&file).unwrap());
        assert!(!dir.join(".history").exists());

        let applied = ctx.skill_apply(args(false), false).unwrap();
        assert_eq!(applied.json["only"], "canvas");
        let after = Project::load(&file).unwrap();
        assert_eq!(after.canvas.width, after.canvas.height);
        assert_ne!(after.canvas, original.canvas);
        assert_eq!(after.captions, original.captions);
        assert_eq!(after.style, original.style);
        let state =
            || ctx.status(StatusArgs::default()).unwrap().json["style_parts"]["canvas"].clone();
        assert_eq!(state()["id"], "local/parts");
        assert_eq!(state()["state"], "current");
        assert_eq!(
            state()["digest"],
            skills::check(&ctx.ws, "parts").unwrap().digest
        );
        std::fs::write(skill.join("extra.txt"), "changed on disk").unwrap();
        assert_eq!(state()["state"], "changed");
        std::fs::rename(&skill, skill.with_file_name("moved")).unwrap();
        assert_eq!(state()["state"], "missing");
        assert_eq!(Project::load(&file).unwrap(), after);
        ctx.undo(UndoArgs::default(), false).unwrap();
        assert_eq!(before, std::fs::read(&file).unwrap());
    }

    #[test]
    fn cli_skills_dry_run_reports_firings_without_saving() {
        use clap::Parser as _;

        let (_temp, ctx, dir) = speech_project();
        let skill = ctx.ws.skill_dirs()[0].join("dry-run");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(
            skill.join("SKILL.md"),
            "---\nname: dry-run\ndescription: Dry-run test\n---\n",
        )
        .unwrap();
        std::fs::write(
            skill.join(look::LOOK_FILE),
            r##"schema = 2
[pack]
name = "Dry-run test"
requires = ["triggers", "shape", "slots"]
[vars]
accent = "#AA0000"
[slots.words]
kind = "words"
[templates.card]
span = 1.0
[[templates.card.layers]]
type = "shape"
kind = "rect"
fill = "{accent}"
[[triggers]]
on = "start"
template = "card"
[[triggers]]
on = "interval"
template = "card"
seconds = 3.0
max = 2
"##,
        )
        .unwrap();
        let file = dir.join(PROJECT_FILE);
        let before = std::fs::read(&file).unwrap();
        let cli = crate::Cli::try_parse_from([
            "veecut",
            "skills",
            "apply",
            "dry-run",
            "-p",
            "my-edit",
            "--set",
            "accent=#00AA00",
            "--slot",
            "words=one,two",
            "--slot",
            "words=three",
            "--dry-run",
        ])
        .unwrap();
        let crate::Command::Skills { command } = cli.command else {
            panic!("expected skills");
        };
        let out = skills(Some(ctx.ws.root.as_path()), command, &mut |_| {}).unwrap();
        assert!(out.text.contains("start") && out.text.contains("card"));
        assert_eq!(out.json["triggers"][0]["firings"], json!([0.0]));
        assert_eq!(out.json["triggers"][1]["firings"], json!([0.0, 3.0]));
        assert_eq!(before, std::fs::read(&file).unwrap());
        assert!(!dir.join(".history").exists());
    }

    #[test]
    fn skills_check_reports_compatible_inputs_and_missing_capabilities() {
        let (temp, ctx, _) = speech_project();
        let source = temp.path().join("bundle");
        let skill = source.join("wrapper/checked");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(
            skill.join("SKILL.md"),
            "---\nname: checked\ndescription: Check test\n---\n",
        )
        .unwrap();
        std::fs::write(skill.join("setup.py"), "not executed").unwrap();
        std::fs::write(skill.join("LICENSE"), "MIT").unwrap();
        std::fs::write(
            skill.join(look::LOOK_FILE),
            r##"schema = 2
[pack]
name = "Checked pack"
version = "1.0.0"
author = "VeeCut"
license = "MIT"
genre = "paper"
tags = ["kinetic", "podcast"]
credits = "Synthetic fixture"
requires = ["fx.blur"]
[slots.pictures]
kind = "images"
hint = "Stills in spoken order"
[motions.drift]
keys = [{ t = 0 }]
[templates.card]
span = 1.0
[[templates.card.layers]]
type = "shape"
kind = "rect"
fill = "#FFFFEE"
"##,
        )
        .unwrap();
        skills::add(&ctx.ws, source.to_str().unwrap()).unwrap();
        let file = ctx.ws.skill_dirs()[0].join("checked").join(look::LOOK_FILE);
        let check = || {
            skills(
                Some(ctx.ws.root.as_path()),
                Some(SkillsCommand::Check {
                    name: "checked".into(),
                }),
                &mut |_| {},
            )
            .unwrap()
        };
        let report = check();
        assert_eq!(report.json["manifest"]["name"], "Checked pack");
        assert_eq!(report.json["slots"]["pictures"]["kind"], "images");
        assert_eq!(
            report.json["capabilities"],
            json!(["motion", "shape", "triggers", "slots"])
        );
        for line in [
            "Style: Checked pack 1.0.0 by VeeCut (MIT)",
            "Genre: paper; tags: kinetic, podcast",
            "Needs: motion, shapes, triggers, slots",
            "Slot pictures (images): Stills in spoken order; empty: reuse",
            "Credits: Synthetic fixture",
            "- Scripts found: setup.py. VeeCut never runs these",
            "- Licence files: LICENSE",
        ] {
            assert!(
                report.text.lines().any(|actual| actual == line),
                "{}",
                report.text
            );
        }
        assert_eq!(report.text.matches("Scripts found:").count(), 1);
        assert_eq!(report.text.matches("- Licence").count(), 1);

        std::fs::write(
            &file,
            "schema = 2\n[pack]\nname = 'Checked pack'\nrequires = ['fx.future']\n",
        )
        .unwrap();
        let report = check();
        let message = "This style needs a newer VeeCut (missing: fx.future)";
        assert_eq!(report.json["manifest"]["name"], "Checked pack");
        assert_eq!(report.json["compatibility_error"], message);
        assert!(report.text.contains(message));
    }

    #[test]
    fn skills_new_then_apply_changes_the_project_and_undo_restores_it() {
        let (_temp, ctx, dir) = speech_project();
        let root = ctx.ws.root.clone();
        let project = ProjectArg {
            project: Some("my-edit".into()),
        };
        let set_size = |size: f64| {
            let op = json!({"op": "set", "path": "/captions/size", "value": size});
            ctx.apply_ops(&op.to_string(), &project).unwrap();
        };
        set_size(0.07);
        let made = skills(
            Some(root.as_path()),
            Some(SkillsCommand::New {
                name: "mine".into(),
                description: Some("my caption look".into()),
                from_project: true,
                only: None,
                project: project.clone(),
            }),
            &mut |_| {},
        )
        .unwrap();
        assert!(made.text.contains("mine"), "{}", made.text);
        assert!(root.join(".agents/skills/mine/SKILL.md").is_file());
        set_size(0.03);
        let file = dir.join(PROJECT_FILE);
        let before = std::fs::read(&file).unwrap();
        let applied = skills(
            Some(root.as_path()),
            Some(SkillsCommand::Apply {
                name: "mine".into(),
                project: project.clone(),
                set: Vec::new(),
                slot: Vec::new(),
                dry_run: false,
                only: None,
            }),
            &mut |_| {},
        )
        .unwrap();
        assert!(
            applied.text.contains("Applied look mine"),
            "{}",
            applied.text
        );
        let after = Project::load(&file).unwrap();
        assert!(
            (after.captions.size - 0.07).abs() < 1e-6,
            "{}",
            after.captions.size
        );
        ctx.undo(project.clone().into(), false).unwrap();
        assert_eq!(before, std::fs::read(&file).unwrap());
        let listed = skills(
            Some(root.as_path()),
            Some(SkillsCommand::List {
                category: None,
                installed: true,
                filters: SkillsInstalledArgs::default(),
            }),
            &mut |_| {},
        )
        .unwrap();
        assert!(
            listed.text.contains("mine") && listed.text.contains("own"),
            "{}",
            listed.text
        );
    }

    #[test]
    fn agent_with_a_project_tells_the_agent_which_one() {
        use clap::Parser;
        let cli = crate::Cli::try_parse_from(["veecut", "-p", "talk", "agent", "make it shorter"])
            .unwrap();
        let crate::Command::Agent(args) = cli.command else {
            panic!("expected agent")
        };
        assert_eq!(args.project.project.as_deref(), Some("talk"));
        let prompt = project_prompt(Path::new("/w/projects/talk"), "make it shorter");
        assert!(
            prompt.starts_with("Project: /w/projects/talk\n"),
            "{prompt}"
        );
        assert!(prompt.contains("-p /w/projects/talk to"), "{prompt}");
        assert!(prompt.ends_with("make it shorter"));
    }
}
