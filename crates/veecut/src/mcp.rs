//! A Model Context Protocol server on stdio, so agents such as OpenCode can call VeeCut's
//! commands as tools. JSON-RPC 2.0, one message per line. Progress goes to stderr because stdout
//! carries the protocol.

use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine as _;
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use veecut_engine::actions;
use veecut_engine::agent::{AGENT_RUN_ENV, OUTSIDE_AGENT, in_agent_run};
use veecut_engine::config::Config;
use veecut_engine::generate::{
    self, ConfinedUpload, Higgsfield, Job, Media, Outcome, Readiness, Stop,
};
use veecut_engine::project::{PROJECT_FILE, Project};
use veecut_engine::workspace::Conflict;

use crate::commands::*;
use crate::do_cmd::{Ask, Place};
use crate::generate_cmd::{check_agent_may_spend, check_agent_may_use};
use crate::schema_cmd::{SchemaArgs, schema};
use crate::sfx_cmd::MusicArgs;

const SUPPORTED: [&str; 4] = ["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"];
const LATEST: &str = "2025-06-18";

struct Tool {
    name: &'static str,
    description: &'static str,
    schema: Value,
}

fn input_schema<T: JsonSchema>() -> Value {
    let mut v = serde_json::to_value(schemars::schema_for!(T))
        .unwrap_or_else(|_| json!({ "type": "object" }));
    if let Some(map) = v.as_object_mut() {
        map.remove("$schema");
        map.remove("title");
        map.entry("type").or_insert(json!("object"));
    }
    v
}

fn section_input(description: &str) -> Value {
    json!({
        "description": description,
        "anyOf": [
            {"type": "string", "enum": veecut_engine::look::SECTION_NAMES},
            {"type": "null"}
        ]
    })
}

#[derive(Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum GenerateMedia {
    Video,
    Image,
    Song,
    Sound,
}

impl From<GenerateMedia> for Media {
    fn from(media: GenerateMedia) -> Self {
        match media {
            GenerateMedia::Video => Self::Video,
            GenerateMedia::Image => Self::Image,
            GenerateMedia::Song => Self::Song,
            GenerateMedia::Sound => Self::Sound,
        }
    }
}

#[derive(Deserialize, JsonSchema)]
struct StyleArgs {
    /// The setting to change, by its name in my-style.toml, for example captions.position.
    key: Option<String>,
    /// Its new value, as text.
    value: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
struct GenerateModelsArgs {
    /// Which models to list: video, image, song or sound.
    media: GenerateMedia,
    /// Also return this model's parameter schema. Must belong to the requested media.
    model: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
struct GenerateQuoteArgs {
    /// Generate an image, a video, a song or a sound effect. Prefer pictures with VeeCut motion to
    /// costly video, and the free music and sounds of VeeCut unless the user wants more.
    media: GenerateMedia,
    prompt: String,
    /// Omit for gpt_image_2_6 (image), Seedance 2.5 draft, 5 seconds, 720p (video),
    /// elevenlabs_music_v2_5 without singing, as long as the edit (song), or
    /// mirelo_text_to_sfx_2, 3 seconds (sound).
    model: Option<String>,
    /// Workspace-relative or absolute picture/video path inside this workspace, including
    /// symlink targets. Uploaded to Higgsfield even for a quote; ask the user first.
    start_image: Option<PathBuf>,
    /// Scalar model parameters as strings. No media flags, upload lists, paths or @files;
    /// start_image is the only upload input. Use generate_models with model for its schema. For
    /// a song: duration in seconds, force_instrumental=false for singing, lyrics.
    #[serde(default)]
    params: BTreeMap<String, String>,
    #[serde(flatten)]
    project: ProjectArg,
}

#[derive(Deserialize, JsonSchema)]
struct OpsCallArgs {
    /// Operations to apply together, all or none, for example
    /// [{"op":"cut_range","from":2.0,"to":3.5}]. Each one's fields go beside `op`. All times
    /// mean the project before this list, so send every cut you planned together.
    #[schemars(schema_with = "ops_input")]
    ops: Value,
    #[serde(flatten)]
    project: ProjectArg,
}

#[derive(Deserialize, JsonSchema)]
struct DoCallArgs {
    /// What to do in plain words, English or Taglish: "cut the pauses and make the captions
    /// bigger". Put text to show in quotes.
    request: Option<String>,
    /// Or one action id from `actions`, for example "cut_pauses".
    action: Option<String>,
    /// Inputs of the action, by its id or as the request means it, for example {"pace": "tight"}
    /// or {"from": "0:16", "to": "0:26"}. They win over what the request says.
    #[serde(default)]
    #[schemars(schema_with = "any_object")]
    inputs: BTreeMap<String, Value>,
    /// The timeline second "here" means.
    #[serde(default)]
    at: f64,
    /// Say what would change and save nothing.
    #[serde(default)]
    dry_run: bool,
    /// The person said yes to the download a voice-over needs. Ask them first: the size is in the
    /// error you get without it.
    #[serde(default)]
    download: bool,
    #[serde(flatten)]
    project: ProjectArg,
}

fn any_object(_: &mut SchemaGenerator) -> Schema {
    json_schema!({ "type": "object" })
}

impl DoCallArgs {
    fn ask(&mut self) -> Result<Ask> {
        let mut ask = match (self.request.take(), self.action.take()) {
            (Some(words), None) => Ask::read(&[words]),
            (None, Some(action)) if actions::find(&action).is_some() => Ask {
                words: action,
                ..Ask::default()
            },
            (None, Some(action)) => bail!("there is no action {action:?}; `actions` lists them"),
            _ => bail!(
                "give either request, for example {{\"request\": \"cut the pauses\"}}, or action, for example {{\"action\": \"cut_pauses\"}}; inputs go with both, for example {{\"pace\": \"tight\"}}"
            ),
        };
        let inputs = std::mem::take(&mut self.inputs);
        ask.inputs
            .extend(inputs.into_iter().map(|(id, value)| match value {
                Value::String(text) => (id, text),
                other => (id, other.to_string()),
            }));
        Ok(ask)
    }
}

/// OpenCode checks arguments against this and refuses what it does not declare, and other clients
/// read only simple schemas. The engine checks each operation's own fields and names a wrong one.
fn ops_input(_: &mut SchemaGenerator) -> Schema {
    json_schema!({
        "type": "array",
        "items": {
            "type": "object",
            "properties": { "op": { "type": "string" } },
            "required": ["op"]
        }
    })
}

fn default_generation_wait() -> u64 {
    120
}

#[derive(Deserialize, JsonSchema)]
struct GenerateArgs {
    #[serde(flatten)]
    job: GenerateQuoteArgs,
    /// Credits from generate_quote, after the user accepts the price. A changed price fails.
    #[schemars(range(min = 0))]
    credits: f64,
    /// Import into the selected/current project's Files. Omit at to import without placement.
    #[serde(default)]
    add_to_project: bool,
    /// Also put it in the edit at these timeline seconds, 0 <= at < 86400: a picture or video on
    /// B-roll, a sound on its own track, a song under the whole edit whatever the time. Requires
    /// add_to_project=true; the generated clip must also end within 24 hours.
    #[schemars(range(min = 0))]
    at: Option<f64>,
    /// Integer seconds to wait, 1..600. A timeout returns running and a resumable job_id.
    #[serde(default = "default_generation_wait")]
    #[schemars(range(min = 1, max = 600))]
    wait_seconds: u64,
}

#[derive(Deserialize, JsonSchema)]
struct GenerateWaitArgs {
    job_id: String,
    /// Import the finished result into Files. Does not create or charge for another job.
    #[serde(default)]
    add_to_project: bool,
    /// Also put it in the edit at these timeline seconds, 0 <= at < 86400: a picture or video on
    /// B-roll, a sound on its own track, a song under the whole edit whatever the time. Requires
    /// add_to_project=true; the generated clip must also end within 24 hours.
    #[schemars(range(min = 0))]
    at: Option<f64>,
    /// Integer seconds to wait, 1..600. A timeout keeps the server job running.
    #[serde(default = "default_generation_wait")]
    #[schemars(range(min = 1, max = 600))]
    wait_seconds: u64,
    /// Project selector; when importing, omission uses the job's recorded project, or the
    /// current project if no project was recorded.
    project: Option<String>,
}

fn tools() -> &'static [Tool] {
    static TOOLS: LazyLock<Vec<Tool>> = LazyLock::new(|| {
        vec![
            Tool {
                name: "status",
                description: "What the current (or named) project holds: kind, length, tracks with item ids, times, volume and mute, assets, media waiting in inbox/ that no project uses, drafts, sections (range tests only), named finals, open notes, base_style and style_parts with source IDs, digests and installation state. `projects` names every project here, last changed first. Caption words are left out; captions=true lists them. Without a project it lists what waits in inbox/ and how to start. Start here.",
                schema: input_schema::<StatusArgs>(),
            },
            Tool {
                name: "edit",
                description: "Edit recordings with a recipe (talking-head-short, talking-head-long, tutorial, podcast, clips, vlog, explainer, promo, music-video, documentary). Without kind it chooses from the files and says why. files can be a folder; music, narration, pictures and text in it get their part. What is missing is named at once, before any work. Renders to outbox/ unless no_render=true. Use a returned project_slugs entry as project for later calls. Without files it edits the newest video in inbox/. Explainer accepts audio or video narration, ordered B-roll, optional music and motion hold/push/glide (omit for recipe defaults). Documentary edits take B-roll files and find=true to search free, licence-tracked footage. For an explainer or documentary without a recording, pass the narration as script: VeeCut speaks it with the voice named in voice (see voices), and files and broll are its pictures. Takes minutes for long recordings.",
                schema: input_schema::<EditArgs>(),
            },
            Tool {
                name: "do",
                description: "Try this first for a change to an edit. Does common edits from plain words or by action id, either with inputs: cut pauses, retakes or a phrase, make it a length, captions and their style or size, fix a misheard word, hook, title, sticker, name tag, end card, music under the voice, sounds, volume and mute, a voice-over from typed words, clean or change a voice, a picture beside the speaker or in a corner, side by side, B-roll, blur a spot, blur or replace the background behind a person, crop, mirror, slow motion, speed up, speed ramp, freeze, reverse, steady a shaky shot, keep a face in the middle, transitions, cut to the beat, shape and blurred sides, filters, colors, effects, cinematic look, styles, start over, check. Text and pictures stay off the face, captions stay on the words, music fits the length. Several requests in one sentence are one undo step. When it cannot do all of it, it changes nothing and names the closest actions; use `ops` then.",
                schema: input_schema::<DoCallArgs>(),
            },
            Tool {
                name: "actions",
                description: "The best next steps for this edit with real numbers, then every action `do` takes with its inputs. Call it when the user asks what else could be better.",
                schema: input_schema::<ProjectArg>(),
            },
            Tool {
                name: "ops",
                description: "Apply Editor API operations atomically. Use add_item for shapes, adjustment layers or items with keyframed motion, effects and blending. Times are timeline seconds of the project before the list, also after an earlier cut in it. `schema` lists the operations and their fields.",
                schema: input_schema::<OpsCallArgs>(),
            },
            Tool {
                name: "music",
                description: "Put music VeeCut plays itself under the whole edit, in place of its music: pads (calm chords), plucks (a gentle string), beat (light drums and piano), arcade (game music) or forest (wind and crickets). Nobody holds rights in it, and it ends when the edit does, so call it again after the length changed. It goes down while somebody speaks. Without a name: what there is.",
                schema: input_schema::<MusicArgs>(),
            },
            Tool {
                name: "add",
                description: "Bring files (B-roll footage, music, sound effects, images) into the project as assets; returns their ids for add_clip ops. Music is laid at once: under the whole edit, faded, repeated to the end of the video and never past it, quieter while someone speaks, instead of the music there. Give a narration role=voice. Paths or names of files in inbox/.",
                schema: input_schema::<AddArgs>(),
            },
            Tool {
                name: "relink",
                description: "Find media files the project can no longer open (status lists them under missing) by file name and point the assets at them again, as one undo step. Search folders must be inside this workspace (default: the whole workspace). Or set asset and file to choose the file. A different kind of media, or a shorter one, is refused. Use dry_run to see matches first.",
                schema: input_schema::<RelinkArgs>(),
            },
            Tool {
                name: "copy_project",
                description: "Copy a project to a new folder in projects/ and return its slug; pass that slug as project to edit the copy. Media is shared; undo history is not copied. Use for_v3 only for older editors: the copy keeps the edit but omits the history of which style supplied each part.",
                schema: input_schema::<CopyArgs>(),
            },
            Tool {
                name: "schema",
                description: "Every Editor API operation with its fields and types, one line each. Pass op only when you need the full JSON schema of that one. Pass names (transitions, effects, filters, animations, shapes, stickers or fonts) to list what you can use, with one line about each; never guess a name.",
                schema: input_schema::<SchemaArgs>(),
            },
            Tool {
                name: "render",
                description: "Render and check a numbered draft or, with final, outbox/<slug>-final.mp4. A range always makes a separate section test, even at final quality. Omit out to get a new numbered -section.mp4. Returns path, range (from and to in seconds, or null for a full video), dimensions, duration and QA.",
                schema: input_schema::<RenderArgs>(),
            },
            Tool {
                name: "frame",
                description: "One finished frame at a timeline time, as a PNG image you can look at.",
                schema: input_schema::<FrameArgs>(),
            },
            Tool {
                name: "frames",
                description: "A contact sheet of frames across the edit, as a PNG image, with their times.",
                schema: input_schema::<FramesArgs>(),
            },
            Tool {
                name: "transcript",
                description: "Sentences with their timeline and source times, the raw transcript, or the captions as SRT/VTT.",
                schema: input_schema::<TranscriptArgs>(),
            },
            Tool {
                name: "transcript_search",
                description: "Find a spoken phrase on the kept timeline, ignoring case and punctuation. Returns every occurrence with word ids and source/timeline start and end times in seconds at millisecond precision. When nobody says exactly that, `near` lists the nearest spoken words (we've for we have, railcars for rail cars). Use occurrence with cut_phrase when words repeat.",
                schema: input_schema::<TranscriptSearchArgs>(),
            },
            Tool {
                name: "cut_phrase",
                description: "Remove an exact spoken phrase through the Editor API and save one undo step. A repeated phrase needs occurrence (one-based, from transcript_search). It cuts only words that are really spoken; when nobody says exactly that, the error names the nearest ones.",
                schema: input_schema::<CutPhraseArgs>(),
            },
            Tool {
                name: "cutout",
                description: "Cut the speaker out for at/dur seconds inside one main-track clip. Optional world picture and mega word sit behind it. Downloads Apache-2.0 MODNet on first use; saves one undo step.",
                schema: input_schema::<crate::cutout_cmd::CutoutArgs>(),
            },
            Tool {
                name: "captions",
                description: "Change caption mode, or rebuild caption pages from the words in the edit. An edit without a transcript is listened to first, which can take minutes. With rebuild, keep_matching keeps the current words on pages whose start and end still match, so hand corrections survive. import puts subtitles (a file, or the SRT/VTT text itself) in place of the captions; with second=true they go under them as a second line, for a translation. Reports added, removed, retimed and reworded pages. Saves an undo step.",
                schema: input_schema::<CaptionsArgs>(),
            },
            Tool {
                name: "voices",
                description: "The voices that can speak a script: name, how it sounds, languages (most speak Filipino and English), and state. ready speaks now, offline and free. download needs one download of that many bytes, which only the person can agree to. needs_key needs the person's own key. Gemini and ElevenLabs voices send the script to those companies and may charge the person, so use one only when they ask for it. higgsfield has the names of more voices when it is connected: they get the script and cost credits, so use one only when the person asks for it, as voice=\"higgsfield:NAME\". credit is what a published video owes the maker.",
                schema: json!({ "type": "object", "properties": {} }),
            },
            Tool {
                name: "say",
                description: "Speak text with a voice from voices and add it to the project as a voice-over, one undo step. Write it the way it should be said; numbers, dates and pesos are read out by themselves, and an empty line is a longer pause. captions=true adds captions in its exact words. at is the start in seconds (default: after the last voice-over). If the voice still needs a download, this stops and names the size: ask the person, and only after their yes call it again with download=true. A voice of Higgsfield stops the same way with its price: ask, and after their yes call it again with that number as credits, which works only where the user lets agents spend. Returns the clip id, start, length, and in review the sentences a person should listen to. You cannot hear it, so never say how it sounds.",
                schema: input_schema::<crate::speak_cmd::SayArgs>(),
            },
            Tool {
                name: "note",
                description: "Pin the user's note to a moment; with rule=true also save it as a lasting rule in my-rules.md.",
                schema: input_schema::<NoteArgs>(),
            },
            Tool {
                name: "style",
                description: "The user's lasting style, my-style.toml, which every new edit starts from: shape, pace, hook, captions, sound. Without arguments it shows every setting. With key and value it changes one, for example key \"captions.position\", value \"lower\", or key \"pace\", value \"tight\"; a wrong one changes nothing and the error says what fits. Only for what the user wants in every video from now on; edits made before keep theirs.",
                schema: input_schema::<StyleArgs>(),
            },
            Tool {
                name: "undo",
                description: "Undo the last change to the project.",
                schema: input_schema::<UndoArgs>(),
            },
            Tool {
                name: "redo",
                description: "Restore the change replaced by the last undo.",
                schema: input_schema::<UndoArgs>(),
            },
            Tool {
                name: "skills_search",
                description: "Search the skills catalog synced from awesome-claude-video-skills (refreshes itself when stale). Installing one is the user's step: Settings > Styles in Studio, or `veecut skills install REPO` in their terminal.",
                schema: input_schema::<SkillsSearchArgs>(),
            },
            Tool {
                name: "skills_installed",
                description: "Find local skills by query, one part (only), or saved mixes (mixes: true). No download. Returns origin, licence and script notes. A parts_only mix preserves other parts. Use skills_check for needs_check entries. Read .agents/skills/<name>/SKILL.md for instructions; never run scripts.",
                schema: {
                    let mut schema = input_schema::<SkillsInstalledArgs>();
                    schema["properties"]["only"] =
                        section_input("Find styles and mixes declaring this section.");
                    schema
                },
            },
            Tool {
                name: "skills_check",
                description: "Check an installed skill's look pack. Reports its manifest, input slots, required engine features, file and font checks, and script and licence notes.",
                schema: input_schema::<SkillsCheckArgs>(),
            },
            Tool {
                name: "skills_apply",
                description: "Apply an installed skill's veecut.toml look to a project as one undo step. Pass only to use one declared section: canvas, look, captions, text, clips, transitions, overlays, music or sfx. Records the part's source without replacing the base style. For a full look, pass vars to override style variables and slots to supply ordered inputs. Set dry_run=true to plan without changing the project. Errors for unknown sections or unknown or agent-only skills. Installing outside content stays a human action.",
                schema: {
                    let mut schema = input_schema::<SkillsApplyArgs>();
                    schema["properties"]["only"] = section_input(
                        "Use one section declared by the pack, with its required fonts and assets.",
                    );
                    schema
                },
            },
            Tool {
                name: "skills_new",
                description: "Make a local skill. Set from_project to save a look. With only, save a mix of the listed parts; applying it leaves the others alone. Overlays include their fixed text. No media files are copied.",
                schema: {
                    let mut schema = input_schema::<SkillsNewArgs>();
                    schema["properties"]["only"] = json!({
                        "type":"array", "minItems":1, "uniqueItems":true,
                        "description":"Parts to save. Requires from_project: true. Music and sfx use verified built-in kit rules only.",
                        "items":{"type":"string", "enum":veecut_engine::look::SECTION_NAMES}
                    });
                    schema
                },
            },
            Tool {
                name: "verify_words",
                description: "Transcribe a full video, not a section test, again (locally unless the user's config picked Groq) and compare it with the project's transcript: lists words that are missing or heard differently, with their timeline time, whether a cut is within 0.25 s and which sound or music clip starts there, plus a verdict. Takes about as long as transcription.",
                schema: input_schema::<crate::verify_cmd::VerifyWordsArgs>(),
            },
            Tool {
                name: "find_footage",
                description: "Search free, licence-tracked footage and pictures (NASA, Wikimedia Commons, Internet Archive, Openverse; Pexels with PEXELS_API_KEY) for an idea: the real thing a line is about, or a picture metaphor. Returns numbered candidates with licence and flags, plus a contact sheet PNG to look at. Then fetch_footage with the number.",
                schema: input_schema::<crate::footage_cmd::FindArgs>(),
            },
            Tool {
                name: "fetch_footage",
                description: "Download a candidate (its number from the last find_footage, or its id) into footage/ and add it to the project as an asset with its source, licence and credit. Returns the asset id for add_clip. Saves one undo step.",
                schema: input_schema::<crate::footage_cmd::FetchArgs>(),
            },
            Tool {
                name: "higgsfield_status",
                description: "Higgsfield readiness, plan, credits and whether agents may spend them; never account identity or tokens. not_connected means the other Higgsfield tools refuse. The user connects through Studio or `veecut connect higgsfield`; agents never sign in or handle credentials.",
                schema: json!({ "type": "object", "properties": {} }),
            },
            Tool {
                name: "generate_models",
                description: "List Higgsfield models for media=image, video, song or sound. With model, also return that model's parameter schema. No generation, upload or credit spend.",
                schema: input_schema::<GenerateModelsArgs>(),
            },
            Tool {
                name: "generate_quote",
                description: "Quote what Higgsfield asks for a picture, a video, a song or a sound without creating a job. Returns credits and resolved model/params. Tell the human the price and get approval before generate. IMPORTANT: start_image is uploaded to Higgsfield even for a quote; ask before sending it. Only picture/video files confined to this workspace are accepted.",
                schema: input_schema::<GenerateQuoteArgs>(),
            },
            Tool {
                name: "generate",
                description: "Create AI-generated media with Higgsfield after the human approves generate_quote's price. Refused unless the user lets agents spend (agents_may_spend in higgsfield_status). credits is required and checked against a fresh quote and spending limits. start_image is uploaded to Higgsfield: obtain upload permission first. Returns status=done with path/credits/media, or running with job_id. add_to_project imports into Files; at also puts it in the edit. Integer wait_seconds defaults to 120, range 1..600.",
                schema: {
                    let mut schema = input_schema::<GenerateArgs>();
                    schema["properties"]["at"]["exclusiveMaximum"] = json!(86_400);
                    schema
                },
            },
            Tool {
                name: "generate_wait",
                description: "Resume a saved Higgsfield job without creating another job, uploading media or spending credits. Returns done with path/credits/media or running with job_id. Repeat add_to_project and at from generate to import/place when done; project defaults to the job's recorded project. Integer wait_seconds defaults to 120, range 1..600.",
                schema: {
                    let mut schema = input_schema::<GenerateWaitArgs>();
                    schema["properties"]["at"]["exclusiveMaximum"] = json!(86_400);
                    schema
                },
            },
            Tool {
                name: "sources",
                description: "The project's rights table of found files: licence, author, page, flags. flag (with reason) marks a file for a rights check; credits returns description-ready credit lines. A final render refuses flagged files nobody approved. Approving is the user's decision only: show them the flags and ask them to run `veecut sources --approve <asset>` after checking the rights; never approve on your own.",
                schema: input_schema::<crate::footage_cmd::SourcesArgs>(),
            },
        ]
    });
    &TOOLS
}

fn parse<T: DeserializeOwned>(args: &Value) -> Result<T> {
    let args = if args.is_null() {
        json!({})
    } else {
        args.clone()
    };
    serde_json::from_value(args).context("invalid tool arguments; use the field names and types in tools/list, for example {\"project\":\"my-edit\"}")
}

fn project_call<T: DeserializeOwned>(
    workspace: Option<&Path>,
    args: &Value,
    run: impl FnOnce(&Ctx, T) -> Result<Out>,
) -> Result<Out> {
    let args = parse(args)?;
    run(&open(workspace)?, args)
}

/// The workspace of this server. No tool can choose it: that is for the person who set it up.
fn open(workspace: Option<&Path>) -> Result<Ctx> {
    let start = match workspace {
        Some(named) => named.to_path_buf(),
        None => std::env::current_dir()?,
    };
    if veecut_engine::workspace::Workspace::open(&start).is_err() {
        bail!(
            "VeeCut was started in {}, which is no VeeCut workspace. No tool can change that. Ask the user to put the folder of their videos in your MCP settings, \"args\": [\"mcp\", \"--workspace\", \"/their/videos\"], and to start you again. In VeeCut Studio, Connections adds that entry by itself.",
            start.display()
        );
    }
    Ctx::open(workspace)
}

/// The one place a tool's output path is resolved: inside the workspace, never in inbox/ where
/// originals stay unchanged, and never a file VeeCut or a project needs (`Workspace::check_output`).
fn mcp_write_path(ctx: &Ctx, path: &Path) -> Result<PathBuf> {
    // The server can have been started anywhere, so a relative path starts at the workspace.
    let out = ctx.workspace_path(&ctx.ws.root.join(path))?;
    if out.starts_with(resolved(&ctx.ws.inbox())?) {
        bail!("MCP tools never write into inbox/; omit out to use the default place");
    }
    ctx.ws.check_output(&out)?;
    Ok(out)
}

/// Text a tool takes as such or as the name of a text file, which has to be in the workspace.
fn mcp_text(ctx: &Ctx, text: String) -> Result<String> {
    let named = Path::new(&text).to_path_buf();
    let places = [ctx.ws.root.join(&named), ctx.ws.inbox().join(&named), named];
    match places.iter().find(|place| place.is_file()) {
        Some(file) => Ok(ctx.workspace_path(file)?.display().to_string()),
        None => Ok(text),
    }
}

fn validate_args(name: &str, args: &Value) -> Result<()> {
    let tool = tools()
        .iter()
        .find(|tool| tool.name == name)
        .ok_or_else(|| {
            anyhow!(
                "unknown tool {name:?}; call tools/list for available names, for example status"
            )
        })?;
    let object = if args.is_null() {
        None
    } else {
        Some(args.as_object().context(
            "tool arguments must be a JSON object, for example {\"project\":\"my-edit\"}; pass them inside tools/call.arguments",
        )?)
    };
    if let Some(properties) = tool.schema["properties"].as_object() {
        if let Some(object) = object {
            for key in object.keys() {
                if !properties.contains_key(key) {
                    bail!(
                        "unknown argument {key:?} for {name}; use fields: {}. Call tools/list for this tool's schema",
                        properties
                            .keys()
                            .map(String::as_str)
                            .collect::<Vec<_>>()
                            .join(", ")
                    );
                }
            }
        }
    }
    if let Some(required) = tool.schema["required"].as_array() {
        for key in required.iter().filter_map(Value::as_str) {
            if !object.is_some_and(|object| object.contains_key(key)) {
                let help = tool.schema["properties"][key]["description"].as_str();
                bail!(
                    "missing argument {key:?} for {name}. {}",
                    help.unwrap_or("Call tools/list for its schema")
                );
            }
        }
    }
    Ok(())
}

fn higgsfield() -> Result<Higgsfield> {
    check_agent_may_use(&Config::load()?)?;
    Higgsfield::find().context(
        "Higgsfield CLI is not installed. Ask the user to install it from https://higgsfield.ai/cli and connect through Studio or `veecut connect higgsfield`.",
    )
}

fn generation_wait(seconds: u64) -> Result<Duration> {
    if !(1..=600).contains(&seconds) {
        bail!("wait_seconds must be an integer from 1 to 600; omit it to use 120");
    }
    Ok(Duration::from_secs(seconds))
}

fn generation_placement(add_to_project: bool, at: Option<f64>) -> Result<()> {
    if at.is_some() && !add_to_project {
        bail!("at requires add_to_project=true");
    }
    if at.is_some_and(|at| !at.is_finite() || !(0.0..86_400.0).contains(&at)) {
        bail!("at must be finite, non-negative and less than 86400 seconds");
    }
    Ok(())
}

fn generation_start(ctx: &Ctx, path: Option<&Path>) -> Result<Option<ConfinedUpload>> {
    path.map(|path| generate::snapshot_image(&ctx.ws, path))
        .transpose()
}

fn generation_project(
    ctx: &Ctx,
    arg: &ProjectArg,
    add_to_project: bool,
) -> Result<Option<(PathBuf, Project)>> {
    if !add_to_project && arg.project.is_none() && ctx.ws.list_projects()?.is_empty() {
        return Ok(None);
    }
    if add_to_project {
        ctx.writable_project(arg).map(Some)
    } else {
        ctx.project(arg).map(Some)
    }
}

fn generation_job(
    hf: &Higgsfield,
    args: GenerateQuoteArgs,
    start_image: Option<PathBuf>,
    project: Option<&(PathBuf, Project)>,
) -> Result<Job> {
    let media: Media = args.media.into();
    let mut params = args.params;
    if media == Media::Song
        && let Some((_, project)) = project
    {
        params
            .entry("duration".into())
            .or_insert_with(|| generate::song_seconds(project).to_string());
    }
    let mut job = generate::prepare_job(
        hf,
        media,
        args.model.as_deref(),
        &args.prompt,
        start_image,
        params,
        project.map(|(_, project)| &project.canvas),
    )?;
    job.project = project.map(|(dir, _)| dir.display().to_string());
    Ok(job)
}

fn generation_result(
    ctx: &Ctx,
    outcome: Outcome,
    project: Option<&Path>,
    add_to_project: bool,
    at: Option<f64>,
) -> Result<Out> {
    match outcome {
        Outcome::Running { job_id } => Ok(Out::new(
            format!(
                "Still running: {job_id}. Call generate_wait with this job_id and repeat add_to_project/at if requested. Do not create another job."
            ),
            json!({
                "status": "running", "job_id": job_id,
                "project": project.map(|dir| rel(&ctx.ws, dir)),
                "add_to_project": add_to_project, "at": at,
            }),
        )),
        Outcome::Done(generated) => {
            let asset = if add_to_project {
                let import = || -> Result<String> {
                    let project =
                        project.context("select a project before importing generated media")?;
                    // Probe outside the lock; guarded ops touch the latest project revision.
                    let (dir, base) = ctx.writable_project(&ProjectArg {
                        project: Some(project.display().to_string()),
                    })?;
                    let mut next = base.clone();
                    let asset = generate::import(&ctx.ws, &mut next, &dir, &generated, at)?;
                    let list = media_ops(&base, &next);
                    ctx.ws
                        .edit_project(&dir, |current| {
                            if base.asset(&asset).is_some()
                                && current.asset(&asset) != base.asset(&asset)
                            {
                                return Err(Conflict {
                                    path: dir.join(PROJECT_FILE),
                                }
                                .into());
                            }
                            apply_computed_ops(&dir, &base, current, &list)
                        })
                        .map_err(project_error)?;
                    Ok(asset)
                };
                Some(import().with_context(|| {
                    format!(
                        "Job {} is finished; importing failed. Resume with generate_wait after resolving the project error, rather than creating another job",
                        generated.job_id
                    )
                })?)
            } else {
                None
            };
            let path = rel(&ctx.ws, &generated.path);
            let text = format!(
                "AI-generated with Higgsfield: {path} ({} credits, job {}).{} Label realistic AI content when publishing.",
                generated.credits,
                generated.job_id,
                match &asset {
                    Some(asset) if at.is_some() => match generated.media {
                        Media::Song => format!(" {asset} plays under the whole edit."),
                        Media::Sound => format!(" Added {asset} as a sound."),
                        _ => format!(" Added {asset} to B-roll."),
                    },
                    Some(asset) => format!(" Imported {asset} into Files."),
                    None => String::new(),
                }
            );
            Ok(Out::new(
                text,
                json!({
                    "status": "done", "path": path, "job_id": generated.job_id,
                    "credits": generated.credits, "media": generated.media,
                    "ai_generated": true, "asset": asset,
                    "project": project.map(|dir| rel(&ctx.ws, dir)), "at": at,
                }),
            ))
        }
    }
}

fn call(workspace: &Option<PathBuf>, name: &str, args: &Value) -> Result<Out> {
    validate_args(name, args)?;
    let ws = workspace.as_deref();
    let mut progress = |msg: &str| {
        if crate::worth_a_line(msg) {
            let _ = writeln!(std::io::stderr(), "veecut: {msg}");
        }
    };
    match name {
        "status" => project_call(ws, args, Ctx::status),
        "add" => project_call(ws, args, Ctx::add),
        "music" => project_call(ws, args, Ctx::music),
        "relink" => project_call(ws, args, |ctx, mut args: RelinkArgs| {
            args.folders = args
                .folders
                .iter()
                .map(|folder| ctx.workspace_path(&ctx.ws.root.join(folder)))
                .collect::<Result<_>>()?;
            ctx.relink(args)
        }),
        "copy_project" => project_call(ws, args, Ctx::copy),
        "edit" => project_call(ws, args, |ctx, mut args: EditArgs| {
            args.copy = args.copy.map(|c| mcp_text(ctx, c)).transpose()?;
            args.script = args.script.map(|s| mcp_text(ctx, s)).transpose()?;
            ctx.edit(args, &mut progress)
        })
        .map_err(crate::speak_cmd::ask_the_person),
        "cutout" => project_call(ws, args, |ctx, args| ctx.cutout(args, &mut progress)),
        // JSON only: never a file or standard input, which carries this protocol. One op outside an
        // array, or any of them as a JSON string, works as well.
        "ops" => project_call(ws, args, |ctx, args: OpsCallArgs| {
            let ops = match args.ops {
                Value::String(text) => text,
                ops => ops.to_string(),
            };
            ctx.apply_ops(&ops, &args.project)
        }),
        "actions" => project_call(ws, args, |ctx, args: ProjectArg| ctx.actions(&args)),
        "do" => project_call(ws, args, |ctx, mut args: DoCallArgs| {
            let ask = args.ask()?;
            let place = Place {
                at: args.at,
                dry_run: args.dry_run,
                download: args.download,
                mcp: true,
                ..Place::default()
            };
            ctx.do_it(&args.project, &ask, &place, &mut progress)
        })
        .map_err(crate::speak_cmd::ask_the_person),
        "schema" => {
            let mut out = schema(parse(args)?)?;
            // The text is the whole answer. Clients that show structured content as well would
            // pay for it twice.
            out.json = Value::Null;
            Ok(out)
        }
        "render" => project_call(ws, args, |ctx, mut args: RenderArgs| {
            args.out = args.out.map(|o| mcp_write_path(ctx, &o)).transpose()?;
            ctx.render(args, &mut progress)
        }),
        "frame" => project_call(ws, args, |ctx, mut args: FrameArgs| {
            args.out = args.out.map(|o| mcp_write_path(ctx, &o)).transpose()?;
            ctx.frame(args)
        }),
        "frames" => project_call(ws, args, |ctx, mut args: FramesArgs| {
            args.out = args.out.map(|o| mcp_write_path(ctx, &o)).transpose()?;
            ctx.frames(args)
        }),
        "transcript" => project_call(ws, args, Ctx::transcript),
        "transcript_search" => project_call(ws, args, Ctx::transcript_search),
        "cut_phrase" => project_call(ws, args, Ctx::cut_phrase),
        "captions" => project_call(ws, args, Ctx::captions),
        "voices" => crate::speak_cmd::voices(ws, Default::default()),
        "say" => project_call(ws, args, |ctx, mut args: crate::speak_cmd::SayArgs| {
            args.text = mcp_text(ctx, args.text)?;
            ctx.say(args, &mut progress)
        })
        .map_err(crate::speak_cmd::ask_the_person),
        "note" => project_call(ws, args, Ctx::note),
        "style" => project_call(ws, args, |ctx, args: StyleArgs| {
            ctx.style(match (args.key, args.value) {
                (Some(key), Some(value)) => Some(StyleCommand::Set { key, value }),
                (None, None) => None,
                _ => {
                    bail!("give both key and value to change a setting, or neither to see them all")
                }
            })
        }),
        "undo" => project_call(ws, args, |ctx, args| ctx.undo(args, false)),
        "redo" => project_call(ws, args, |ctx, args| ctx.undo(args, true)),
        "skills_search" => {
            let a: SkillsSearchArgs = parse(args)?;
            skills(
                ws,
                Some(SkillsCommand::Search {
                    query: a.query,
                    category: a.category,
                }),
                &mut progress,
            )
        }
        "skills_installed" => skills(
            ws,
            Some(SkillsCommand::List {
                category: None,
                installed: true,
                filters: parse(args)?,
            }),
            &mut progress,
        ),
        "skills_check" => {
            let a: SkillsCheckArgs = parse(args)?;
            skills(
                ws,
                Some(SkillsCommand::Check { name: a.name }),
                &mut progress,
            )
        }
        "skills_apply" => {
            project_call(ws, args, |ctx, a: SkillsApplyArgs| ctx.skill_apply(a, true))
        }
        "skills_new" => {
            // An explicit null must not silently expand a scoped save to a whole-project look.
            if args.get("only").is_some_and(|parts| !parts.is_array()) {
                bail!("only must be a list of style parts, for example [\"captions\", \"music\"]");
            }
            project_call(ws, args, |ctx, a: SkillsNewArgs| {
                ctx.skill_new(
                    &a.name,
                    a.description.as_deref(),
                    a.from_project,
                    a.only.as_deref(),
                    &a.project,
                )
            })
        }
        "verify_words" => project_call(ws, args, |ctx, args| ctx.verify_words(args, &mut progress)),
        "find_footage" => project_call(ws, args, Ctx::find),
        "fetch_footage" => project_call(ws, args, |ctx, args| ctx.fetch(args, &mut progress)),
        "higgsfield_status" => {
            let config = Config::load()?.higgsfield;
            let mut status = if config.connected {
                json!(
                    Higgsfield::find()
                        .map(|hf| hf.status())
                        .unwrap_or(Readiness::NotInstalled)
                )
            } else {
                json!({ "status": "not_connected" })
            };
            status["agents_may_spend"] = config.agents_may_spend.into();
            Ok(Out::new(serde_json::to_string_pretty(&status)?, status))
        }
        "generate_models" => {
            let args: GenerateModelsArgs = parse(args)?;
            let hf = higgsfield()?;
            let media: Media = args.media.into();
            let models = hf.models(media)?;
            let params = if let Some(model) = &args.model {
                if !models.iter().any(|candidate| &candidate.id == model) {
                    bail!("model is not in this media's generate_models list");
                }
                Some(hf.params(model)?)
            } else {
                None
            };
            let result = json!({
                "media": media, "models": models, "model": args.model, "params": params,
            });
            Ok(Out::new(serde_json::to_string_pretty(&result)?, result))
        }
        "generate_quote" => project_call(ws, args, |ctx, args: GenerateQuoteArgs| {
            let start = generation_start(ctx, args.start_image.as_deref())?;
            let project = generation_project(ctx, &args.project, false)?;
            let media: Media = args.media.into();
            let hf = higgsfield()?;
            let original_start = args.start_image.as_deref().map(|path| rel(&ctx.ws, path));
            let job = generation_job(
                &hf,
                args,
                start.as_ref().map(|snapshot| snapshot.path().to_path_buf()),
                project.as_ref(),
            )?;
            let credits = hf.quote(&job)?;
            let next = if Config::load()?.higgsfield.agents_may_spend {
                "Tell the human the price and get approval before calling generate with these credits and the same inputs."
            } else {
                "Agents may not spend credits here: tell the human the price and ask them to generate it in Studio's Media > Generate or with `veecut generate`."
            };
            Ok(Out::new(
                format!(
                    "{credits} credits. {next} A start image is uploaded to Higgsfield even for a quote; get permission before supplying one."
                ),
                json!({
                    "credits": credits, "media": media, "model": job.model,
                    "params": job.params,
                    "start_image": original_start,
                    "project": project.as_ref().map(|(dir, _)| rel(&ctx.ws, dir)),
                    "start_image_uploaded": job.start_image.is_some(),
                }),
            ))
        }),
        "generate" => project_call(ws, args, |ctx, args: GenerateArgs| {
            let wait = generation_wait(args.wait_seconds)?;
            generation_placement(args.add_to_project, args.at)?;
            if !args.credits.is_finite() || args.credits < 0.0 {
                bail!(
                    "credits must be the finite, non-negative price accepted from generate_quote"
                );
            }
            let start = generation_start(ctx, args.job.start_image.as_deref())?;
            let project = generation_project(ctx, &args.job.project, args.add_to_project)?;
            // Repeating a quoted price proves nothing: an agent can fetch the quote itself.
            let config = Config::load()?;
            check_agent_may_spend(&config)?;
            let hf = higgsfield()?;
            let media = args.job.media.into();
            let job = generation_job(
                &hf,
                args.job,
                start.as_ref().map(|snapshot| snapshot.path().to_path_buf()),
                project.as_ref(),
            )?;
            if let Some(at) = args.at {
                generate::validate_placement(&job, media, at)?;
            }
            let limits = config.higgsfield_limits();
            // Engine progress and errors are already sanitized; never relay raw CLI stderr.
            let outcome = generate::generate(
                &ctx.ws,
                &hf,
                &job,
                args.credits,
                &limits,
                wait,
                &Stop::default(),
                &mut progress,
            )?;
            generation_result(
                ctx,
                outcome,
                project.as_ref().map(|(dir, _)| dir.as_path()),
                args.add_to_project,
                args.at,
            )
        }),
        "generate_wait" => project_call(ws, args, |ctx, args: GenerateWaitArgs| {
            let wait = generation_wait(args.wait_seconds)?;
            generation_placement(args.add_to_project, args.at)?;
            let record = generate::jobs(&ctx.ws)?
                .into_iter()
                .find(|job| job.job_id == args.job_id)
                .context(
                    "job_id is not recorded in this workspace; use the id returned by generate",
                )?;
            let project = if args.add_to_project || args.project.is_some() {
                generation_project(
                    ctx,
                    &ProjectArg {
                        project: args.project.or(record.project),
                    },
                    args.add_to_project,
                )?
            } else {
                None
            };
            let outcome = generate::resume(
                &ctx.ws,
                &higgsfield()?,
                &args.job_id,
                wait,
                &Stop::default(),
                &mut progress,
            )?;
            generation_result(
                ctx,
                outcome,
                project.as_ref().map(|(dir, _)| dir.as_path()),
                args.add_to_project,
                args.at,
            )
        }),
        "sources" => project_call(ws, args, Ctx::sources),
        _ => Err(anyhow!("unknown tool {name:?}")),
    }
}

/// Commands that are a tool of their own.
const TOOL_COMMANDS: [(&str, &str); 2] = [
    ("veecut do --list", "actions"),
    ("veecut skills list --installed", "skills_installed"),
];

/// What a command is called as a tool, where that is another name.
const TOOL_NAMES: [(&str, &str); 3] = [
    ("find", "find_footage"),
    ("fetch", "fetch_footage"),
    ("copy", "copy_project"),
];

/// What an option is called as an input, where that is another name.
const INPUT_NAMES: [(&str, &str); 3] = [
    ("p", "project"),
    ("in", "folders"),
    ("add", "add_to_project"),
];

/// The input that the word `-p` or `--kind` stands for.
fn input_name(word: &str) -> Option<String> {
    let option = match word {
        "-p" => "p",
        word => word.strip_prefix("--")?,
    };
    let known = INPUT_NAMES.iter().find(|(name, _)| *name == option);
    Some(known.map_or_else(|| option.replace('-', "_"), |(_, input)| (*input).into()))
}

/// The input a command takes without a name.
fn unnamed(tool: &str) -> Option<&'static str> {
    Some(match tool {
        "edit" | "add" => "files",
        "do" => "request",
        "cut_phrase" | "transcript_search" => "phrase",
        "say" => "text",
        "music" | "skills_check" | "skills_apply" => "name",
        "status" | "actions" => "project",
        "schema" => "op",
        "find_footage" => "idea",
        "fetch_footage" => "item",
        "generate_wait" => "job_id",
        _ => return None,
    })
}

/// "veecut captions --rebuild" as the call that does the same: `captions {"rebuild":true}`. None for
/// a command without a tool, or with something the tool does not take: those are for a person.
fn as_call(command: &str) -> Option<String> {
    if let Some((_, tool)) = TOOL_COMMANDS.iter().find(|(known, _)| *known == command) {
        return Some((*tool).into());
    }
    let mut words = Vec::new();
    let (mut word, mut quote) = (None::<String>, None);
    for c in command.chars() {
        match quote {
            Some(open) if open == c => quote = None,
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            None if c.is_whitespace() => words.extend(word.take()),
            _ => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    let mut words = words
        .into_iter()
        .skip_while(|word| word == "veecut")
        .peekable();
    let mut name = words.next()?.replace('-', "_");
    if name == "skills" || name == "generate" && words.peek().is_some_and(|word| word == "wait") {
        name = format!("{name}_{}", words.next()?);
    }
    if let Some((_, tool)) = TOOL_NAMES.iter().find(|(command, _)| *command == name) {
        name = (*tool).into();
    }
    let tool = tools().iter().find(|tool| tool.name == name)?;
    let fields = tool.schema["properties"].as_object()?;
    let is = |field: &str, kind: &str| match &fields[field]["type"] {
        Value::Array(kinds) => kinds.iter().any(|one| one == kind),
        one => one == kind,
    };
    let mut input = serde_json::Map::new();
    let mut give = |field: &str, value: String| {
        let value = match value.parse::<f64>() {
            Ok(number) if is(field, "number") => json!(number),
            Ok(number) if is(field, "integer") => json!(number as i64),
            _ => Value::String(value),
        };
        if is(field, "array") {
            let list = input.entry(field).or_insert_with(|| json!([]));
            list.as_array_mut().expect("made a list").push(value);
        } else if let Some(Value::String(before)) = input.get_mut(field) {
            // Words of a request nobody put in quotes.
            *before = format!("{before} {}", value.as_str().unwrap_or_default());
        } else {
            input.insert(field.into(), value);
        }
    };
    let mut inputs = serde_json::Map::new();
    let (mut switches, mut action) = (Vec::new(), None);
    while let Some(word) = words.next() {
        if word == "--json" {
            continue;
        }
        let flag = input_name(&word);
        match flag {
            Some(flag) if !fields.contains_key(&flag) => return None,
            Some(flag) if is(&flag, "boolean") => switches.push(flag),
            Some(flag) if is(&flag, "array") => {
                while let Some(value) = words.next_if(|word| !word.starts_with("--")) {
                    give(&flag, value);
                }
            }
            Some(flag) => give(&flag, words.next()?),
            None if name == "do" && actions::find(&word).is_some() => action = Some(word),
            None => match word.split_once('=') {
                Some((id, value)) if name == "do" => {
                    inputs.insert(id.into(), value.into());
                }
                _ => give(unnamed(tool.name)?, word),
            },
        }
    }
    input.extend(switches.into_iter().map(|flag| (flag, Value::Bool(true))));
    input.extend(action.map(|action| ("action".into(), Value::String(action))));
    if !inputs.is_empty() {
        input.insert("inputs".into(), Value::Object(inputs));
    }
    Some(match input.is_empty() {
        true => name,
        false => format!("{name} {}", Value::Object(input)),
    })
}

/// `text`, which was written for the command line, for somebody who has the tools and may have no
/// shell: a command becomes the call that does the same, and an option the input of that name. A
/// line about the person's own terminal stays.
fn for_tools(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        if line.contains("terminal") {
            out.push_str(line);
            continue;
        }
        for (at, part) in line.split('`').enumerate() {
            if at > 0 {
                out.push('`');
            }
            if at % 2 == 1 {
                out.push_str(&code_for_tools(part));
                continue;
            }
            // "This works: veecut edit a.mp4 --kind vlog", also on a line of its own.
            let (words, command) = match part.find(": veecut ") {
                _ if at == 0 && part.starts_with("veecut ") => ("", part),
                Some(at) => part.split_at(at + 2),
                None => (part, ""),
            };
            for (at, word) in words.split(' ').enumerate() {
                if at > 0 {
                    out.push(' ');
                }
                let end = word.find(|c: char| !c.is_ascii_lowercase() && c != '-');
                let (option, rest) = word.split_at(end.unwrap_or(word.len()));
                match input_name(option) {
                    // What somebody said or called a file is no option.
                    Some(name) if is_input(&name) => out.push_str(&format!("`{name}`{rest}")),
                    _ => out.push_str(word),
                }
            }
            let end = command.trim_end().len();
            match as_call(&command[..end]) {
                Some(call) if !command.is_empty() => {
                    out.push_str(&format!("`{call}`{}", &command[end..]));
                }
                _ => out.push_str(command),
            }
        }
    }
    out
}

/// Whether a tool takes an input of this name.
fn is_input(name: &str) -> bool {
    let mut tools = tools().iter();
    tools.any(|tool| tool.schema["properties"].get(name).is_some())
}

/// What stands between two backticks: a command, an option with its value, or an input of `do` as
/// it is typed.
fn code_for_tools(code: &str) -> String {
    let typed = |(name, value): (&str, &str)| {
        let plain = !name.is_empty() && name.chars().all(|c| c.is_ascii_lowercase() || c == '_');
        (plain && !value.contains(' ')).then(|| json!({ "inputs": { name: value } }).to_string())
    };
    let option = || {
        let (option, value) = code.split_once(' ')?;
        let name = input_name(option).filter(|name| is_input(name))?;
        Some(json!({ name: value }).to_string())
    };
    match () {
        () if code.starts_with("veecut ") => as_call(code),
        () if code.starts_with("--") => option(),
        () => code.split_once('=').and_then(typed),
    }
    .unwrap_or_else(|| code.to_owned())
}

/// The same for the sentences in an answer's data. Names, words and paths stay as they are.
fn sentences_for_tools(data: &mut Value) {
    fn translate(value: &mut Value) {
        match value {
            Value::String(text) => *text = for_tools(text),
            Value::Array(texts) => texts.iter_mut().for_each(translate),
            _ => {}
        }
    }
    match data {
        Value::Object(fields) => {
            for (name, value) in fields {
                match name.as_str() {
                    "summary" | "review" | "left_out" => translate(value),
                    _ => sentences_for_tools(value),
                }
            }
        }
        Value::Array(values) => values.iter_mut().for_each(sentences_for_tools),
        _ => {}
    }
}

fn tool_result(out: Result<Out>) -> Value {
    match out {
        Ok(mut out) => {
            sentences_for_tools(&mut out.json);
            let text = match out.text.is_empty() {
                true => "done".into(),
                false => for_tools(&out.text),
            };
            let mut content = vec![json!({ "type": "text", "text": text })];
            if let Some(png) = out.png {
                content.push(json!({ "type": "image", "data": base64::engine::general_purpose::STANDARD.encode(png), "mimeType": "image/png" }));
            }
            let mut result = json!({ "content": content, "isError": false });
            match out.json {
                Value::Null => {}
                object @ Value::Object(_) => result["structuredContent"] = object,
                other => result["structuredContent"] = json!({ "result": other }),
            }
            result
        }
        Err(e) => {
            let text = for_tools(&crate::fix_cmd::printed(&e));
            json!({ "content": [{ "type": "text", "text": text }], "isError": true })
        }
    }
}

fn handle(
    workspace: &Option<PathBuf>,
    method: &str,
    params: &Value,
) -> std::result::Result<Value, (i64, String)> {
    match method {
        "initialize" => {
            let asked = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or(LATEST);
            let version = if SUPPORTED.contains(&asked) {
                asked
            } else {
                LATEST
            };
            Ok(json!({
                "protocolVersion": version,
                "capabilities": { "tools": { "listChanged": false }, "prompts": { "listChanged": false } },
                "serverInfo": { "name": "veecut", "title": "VeeCut Studio", "version": env!("CARGO_PKG_VERSION") },
                "instructions": "VeeCut edits the user's videos in this workspace. `edit` runs a recipe on a recording and renders a draft unless no_render=true; new clips of a long recording are made with it too (`kind` clips, `about` the words said in them). For a change to an edit, try `do` first with the user's own words: it needs no ids, times or `status`, and changes nothing when it does not understand. To remove spoken words use `cut_phrase` with the exact words. For anything else use `ops`: `status` has the ids and values, `schema` every op with its fields. `actions` says what would help most and lists what `do` can do. `render` makes the next draft; `frame`/`frames` let you look at the result. Never modify inbox/. Ask before paid services. For Higgsfield, quote first, tell the human the price and get approval before generate. A start image is uploaded to Higgsfield even for a quote: ask before sending it. No other uploads or publishing. Never request or handle tokens."
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({
            "tools": tools().iter().map(|t| json!({ "name": t.name, "description": t.description, "inputSchema": t.schema })).collect::<Vec<_>>()
        })),
        "tools/call" => {
            let name = params
                .get("name")
                .and_then(Value::as_str)
                .ok_or((-32602, "tools/call needs a string name, for example {\"name\":\"status\",\"arguments\":{\"project\":\"my-edit\"}}".to_string()))?;
            if let Some(object) = params.as_object() {
                if let Some(key) = object
                    .keys()
                    .find(|key| !["name", "arguments", "_meta"].contains(&key.as_str()))
                {
                    return Err((
                        -32602,
                        format!(
                            "unknown tools/call parameter {key:?}; put tool fields inside arguments, for example {{\"name\":\"status\",\"arguments\":{{\"project\":\"my-edit\"}}}}"
                        ),
                    ));
                }
            }
            let args = params.get("arguments").cloned().unwrap_or(Value::Null);
            Ok(tool_result(call(workspace, name, &args)))
        }
        "resources/list" => Ok(json!({ "resources": [] })),
        "prompts/list" => Ok(json!({
            "prompts": PROMPTS.iter().map(|p| json!({ "name": p.name, "title": p.title, "description": p.description })).collect::<Vec<_>>()
        })),
        "prompts/get" => {
            let name = params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let prompt = PROMPTS.iter().find(|p| p.name == name).ok_or_else(|| {
                (
                    -32602,
                    format!("no prompt {name:?}; prompts/list shows them"),
                )
            })?;
            Ok(json!({
                "description": prompt.description,
                "messages": [{ "role": "user", "content": { "type": "text", "text": prompt.text } }]
            }))
        }
        _ => Err((-32601, format!("method not found: {method}"))),
    }
}

/// A ready request a client can offer as a button or a slash command.
struct Prompt {
    name: &'static str,
    title: &'static str,
    description: &'static str,
    text: &'static str,
}

const PROMPTS: &[Prompt] = &[
    Prompt {
        name: "first_edit",
        title: "Edit my video",
        description: "Turns the newest recording in inbox/ into a finished draft",
        text: "Edit the newest video in inbox/ with VeeCut. Pick the kind that fits, show me the draft, and tell me in a few short lines what you did and what I should check.",
    },
    Prompt {
        name: "whats_next",
        title: "What would make it better?",
        description: "Suggests the best next steps for this edit",
        text: "Call VeeCut's `actions` and tell me the three changes that would help this edit most, with their numbers. Do the ones I pick with `do`.",
    },
    Prompt {
        name: "tighten",
        title: "Cut the pauses",
        description: "Removes silences, repeated takes and ums",
        text: "Cut the pauses and the retakes in my VeeCut edit with `do`, then tell me how much shorter it got.",
    },
    Prompt {
        name: "thirty_seconds",
        title: "Make it 30 seconds",
        description: "Keeps the strongest lines",
        text: "Make my VeeCut edit 30 seconds with `do`, keeping the strongest lines. Then show me frames of the result.",
    },
    Prompt {
        name: "big_captions",
        title: "Big yellow captions",
        description: "Restyles the captions for TikTok and Reels",
        text: "Give my VeeCut edit big yellow captions with `do`, then show me a frame.",
    },
    Prompt {
        name: "hook",
        title: "Add a hook",
        description: "Opens with a line that makes people stay",
        text: "Suggest three short hooks for my VeeCut edit from what I say in it. When I pick one, add it with `do`: add hook “…”.",
    },
    Prompt {
        name: "music",
        title: "Add music",
        description: "Plays under the voice, quieter while someone talks",
        text: "Add music to my VeeCut edit with `do`. It must be quieter while I talk and must not make the video longer.",
    },
    Prompt {
        name: "show_picture",
        title: "Show a picture",
        description: "Puts a picture beside the speaker while a line is said",
        text: "Put a picture in my VeeCut edit while I say a certain line, beside my face. Ask me which file and which words, then use `do` with picture_here and show me a frame.",
    },
    Prompt {
        name: "other_shape",
        title: "Vertical, square or wide",
        description: "Makes a copy in another shape",
        text: "Make another shape of my VeeCut edit. Ask me which: 9:16, 1:1, 4:5 or 16:9. Use `copy_project`, change the copy with `do`, and show me frames.",
    },
    Prompt {
        name: "check_and_export",
        title: "Check and export",
        description: "Finds problems, then renders the final",
        text: "Check my VeeCut edit with `do` check_video and fix what you can. Tell me what is left. When I say it is fine, render the final.",
    },
];

/// A message that is not a request the server can answer by id.
fn invalid_request() -> Value {
    json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32600, "message": "invalid request: send an object with a string method (and a string or number id to get an answer), or an array of them" } })
}

/// The reply to one JSON-RPC message, or `None` when it needs none (a notification, a response).
/// Anything else that is not a request gets an invalid-request error, so a client never waits
/// for an answer that cannot come.
fn answer(workspace: &Option<PathBuf>, msg: &Value) -> Option<Value> {
    let Some(msg) = msg.as_object() else {
        return Some(invalid_request());
    };
    let id = msg.get("id");
    if id.is_some_and(|id| !(id.is_string() || id.is_number() || id.is_null())) {
        return Some(invalid_request());
    }
    let Some(method) = msg.get("method").and_then(Value::as_str) else {
        // A response matches no request of ours (this server sends none), so it gets no answer.
        let response = msg.contains_key("result") || msg.contains_key("error");
        return (!response).then(invalid_request);
    };
    // Notifications (no id) such as notifications/initialized get no reply.
    let id = id?.clone();
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    Some(match handle(workspace, method, &params) {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err((code, message)) => {
            json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
        }
    })
}

/// What the server writes back for one line of input: a reply, one array of replies for a batch,
/// or nothing. Takes bytes, so a line that is not UTF-8 gets a parse error instead of ending the
/// session.
fn reply(workspace: &Option<PathBuf>, line: &[u8]) -> Option<Value> {
    let parsed = match std::str::from_utf8(line) {
        Ok(text) if text.trim().is_empty() => return None,
        Ok(text) => serde_json::from_str::<Value>(text).map_err(|e| format!("parse error: {e}")),
        Err(e) => Err(format!(
            "parse error: the line is not UTF-8 (byte {}); send MCP messages as UTF-8 JSON",
            e.valid_up_to() + 1
        )),
    };
    match parsed {
        Err(message) => Some(
            json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": message } }),
        ),
        // JSON-RPC batches: an empty one is a single invalid request; otherwise one array of the
        // replies in order, and nothing at all when the batch held only notifications.
        Ok(Value::Array(batch)) if batch.is_empty() => Some(invalid_request()),
        Ok(Value::Array(batch)) => {
            let replies: Vec<Value> = batch
                .iter()
                .filter_map(|msg| answer(workspace, msg))
                .collect();
            (!replies.is_empty()).then_some(Value::Array(replies))
        }
        Ok(msg) => answer(workspace, &msg),
    }
}

pub fn serve(workspace: Option<PathBuf>) -> Result<()> {
    // Whoever calls these tools is an agent, also when VeeCut did not start it (and some agents
    // pass their MCP servers no environment), so what an agent run may not do is refused here too.
    if !in_agent_run() {
        // SAFETY: `veecut mcp` has started no threads yet.
        unsafe { std::env::set_var(AGENT_RUN_ENV, OUTSIDE_AGENT) };
    }
    let mut stdout = std::io::stdout().lock();
    for line in std::io::stdin().lock().split(b'\n') {
        if let Some(message) = reply(&workspace, &line?) {
            writeln!(stdout, "{message}")?;
            stdout.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use veecut_engine::project::Project;

    #[test]
    fn do_takes_words_or_an_action_and_prompts_can_be_read() {
        let (_temp, ctx, dir) = crate::commands::tests::speech_project();
        let workspace = Some(ctx.ws.root.clone());
        let load = || Project::load(&dir.join("project.json")).unwrap();
        let before = load();
        for args in [
            json!({}),
            json!({"request": "cut the pauses", "action": "cut_pauses"}),
            json!({"request": "cut the pauses", "inputs": {"words": "Hi"}}),
            json!({"action": "cut_silence"}),
            json!({"action": "add_title", "inputs": {"words": "Hi"}}),
            json!({"request": "make it feel like a Wes Anderson film"}),
            json!({"action": "add_title", "text": "Hi"}),
        ] {
            assert!(call(&workspace, "do", &args).is_err(), "{args}");
        }
        // What to call instead, and not a command for a terminal.
        let middle = json!({"request": "cut the middle"});
        let error = format!("{:#}", call(&workspace, "do", &middle).err().unwrap());
        let instead = "Try `do` with {\"request\":\"cut 0:0";
        assert!(
            error.contains(instead) && !error.contains("veecut do"),
            "{error}"
        );
        assert_eq!(load(), before);
        // Numbers may come as numbers, and inputs go with words too.
        for args in [
            json!({"action": "add_title", "inputs": {"text": "Hi", "at": 2, "seconds": 1.5}}),
            json!({"request": "add a title \"Hi\" at 0:06", "inputs": {"at": 5, "seconds": 1.5}}),
        ] {
            call(&workspace, "do", &args).unwrap();
            let after = load();
            let mut items = after.tracks.iter().flat_map(|t| &t.items);
            let title = items.find(|i| i.start == args["inputs"]["at"].as_f64().unwrap());
            assert_eq!(title.unwrap().duration, 1.5, "{args}");
        }

        let list = handle(&None, "prompts/list", &Value::Null).unwrap();
        let prompts = list["prompts"].as_array().unwrap();
        assert_eq!(prompts.len(), 10);
        for prompt in prompts {
            let got = handle(&None, "prompts/get", &json!({"name": prompt["name"]})).unwrap();
            assert!(got["messages"][0]["content"]["text"].is_string());
        }
        assert!(handle(&None, "prompts/get", &json!({"name": "nope"})).is_err());
    }

    #[test]
    fn what_was_written_for_a_shell_names_the_tools() {
        for (shell, tools) in [
            (
                "It is gone. `veecut undo` takes it back.",
                "It is gone. `undo` takes it back.",
            ),
            (
                "`veecut do add_hook text=\"Your words\"` adds one.",
                "`do {\"action\":\"add_hook\",\"inputs\":{\"text\":\"Your words\"}}` adds one.",
            ),
            (
                "Give it with --music FILE, or `veecut captions --rebuild -p talk`.",
                "Give it with `music` FILE, or `captions {\"project\":\"talk\",\"rebuild\":true}`.",
            ),
            (
                "Music is missing\nThis works: veecut edit 'inbox/our trip' b.png --kind vlog --no-render --music inbox/song.wav\n",
                "Music is missing\nThis works: `edit {\"files\":[\"inbox/our trip\",\"b.png\"],\"kind\":\"vlog\",\"music\":\"inbox/song.wav\",\"no_render\":true}`\n",
            ),
            (
                "Run `veecut cutout --at 3.50 --dur 2.00 --mega MOON`.",
                "Run `cutout {\"at\":3.5,\"dur\":2.0,\"mega\":\"MOON\"}`.",
            ),
            (
                "Run it for each:\nveecut edit a.mp4 --kind clips\nveecut edit 'b c.mp4' --kind clips",
                "Run it for each:\n`edit {\"files\":[\"a.mp4\"],\"kind\":\"clips\"}`\n`edit {\"files\":[\"b c.mp4\"],\"kind\":\"clips\"}`",
            ),
            (
                "Run `veecut generate wait job-1 -p talk --add --at 2.50`. Look in another folder with --in DIR.",
                "Run `generate_wait {\"add_to_project\":true,\"at\":2.5,\"job_id\":\"job-1\",\"project\":\"talk\"}`. Look in another folder with `folders` DIR.",
            ),
            (
                "For something else add --kind, for example `--kind promo`.",
                "For something else add `kind`, for example `{\"kind\":\"promo\"}`.",
            ),
            (
                "For a song of your own add `file=SONG`.",
                "For a song of your own add `{\"inputs\":{\"file\":\"SONG\"}}`.",
            ),
            (
                "`veecut skills list --installed` shows what is; run `veecut find \"IDEA\"` first",
                "`skills_installed` shows what is; run `find_footage {\"idea\":\"IDEA\"}` first",
            ),
        ] {
            assert_eq!(for_tools(shell), tools);
        }
        // What only the person can do stays a command for the person.
        for own in [
            "The user can run `veecut connect claude --login`.",
            "They run `veecut sources --approve asset-4`.",
            "or run `veecut say` with --download in their own terminal",
        ] {
            assert_eq!(for_tools(own), own);
        }
        // Something somebody said is not an option.
        assert_eq!(for_tools("well --you know a = b"), "well --you know a = b");
        // An agent may read the data instead of the text.
        let mut data = json!({"name": "`veecut undo`", "tracks": [{"left_out": "`veecut status --captions` lists them"}], "summary": ["Add --kind"]});
        sentences_for_tools(&mut data);
        let said = json!({"name": "`veecut undo`", "tracks": [{"left_out": "`status {\"captions\":true}` lists them"}], "summary": ["Add `kind`"]});
        assert_eq!(data, said);
    }

    #[test]
    fn a_missing_file_over_mcp_is_answered_with_the_call_that_works() {
        if veecut_engine::media::ffprobe().is_err() {
            return;
        }
        let (_temp, ctx, _dir) = crate::commands::tests::speech_project();
        std::fs::create_dir_all(ctx.ws.inbox()).unwrap();
        std::fs::write(ctx.ws.inbox().join("words.txt"), "Sun\nSea\n").unwrap();
        let args = json!({"files": ["inbox/words.txt"], "kind": "music-video"});
        let result = tool_result(call(&Some(ctx.ws.root.clone()), "edit", &args));
        let text = result["content"][0]["text"].as_str().unwrap();
        assert_eq!(result["isError"], true, "{text}");
        assert!(!text.contains("veecut "), "{text}");
        let call = text.split("`edit ").nth(1).expect(text);
        let call = call.split('`').next().unwrap();
        let call: Value = serde_json::from_str(call).unwrap();
        assert_eq!(call["kind"], "music-video");
        validate_args("edit", &call).unwrap();
    }

    /// "From now on, captions lower", from an agent without a shell.
    #[test]
    fn a_lasting_style_is_shown_and_changed_with_one_tool() {
        let temp = tempfile::tempdir().unwrap();
        let ws = veecut_engine::workspace::Workspace::init(temp.path()).unwrap();
        let root = Some(ws.root.clone());
        let style = |args: Value| call(&root, "style", &args);
        let position = || style(json!({})).unwrap().json["captions"]["position"].clone();
        assert_ne!(position(), "lower");
        style(json!({"key": "captions.position", "value": "lower"})).unwrap();
        assert_eq!(position(), "lower");
        let saved = std::fs::read(ws.style_path()).unwrap();
        for (args, says) in [
            (
                json!({"key": "captions.position", "value": "nowhere"}),
                "lower",
            ),
            (
                json!({"key": "captions.nothing", "value": "lower"}),
                "captions.size",
            ),
            (json!({"key": "pace"}), "both key and value"),
            (
                json!({"key": "language", "value": "Taglish"}),
                "tl for Tagalog and Taglish",
            ),
        ] {
            let error = format!("{:#}", style(args).err().unwrap());
            assert!(error.contains(says), "{error}");
        }
        assert_eq!(std::fs::read(ws.style_path()).unwrap(), saved);
    }

    /// The note Studio sends, this server and the skill are read by the same agents.
    #[test]
    fn every_guide_names_the_simplest_way_first() {
        let hello = handle(&None, "initialize", &json!({})).unwrap();
        let hello = hello["instructions"].as_str().unwrap().replace('`', "");
        let skill = include_str!("../../veecut-engine/skill/SKILL.md");
        let skill = skill.split("## Notes from VeeCut Studio").nth(1).unwrap();
        let note = veecut_engine::agent::studio_prompt(Path::new("p"), "", None, &[], None);
        for (guide, [first, then, last]) in [
            (hello.as_str(), ["try do first", "cut_phrase", "use ops"]),
            (skill, ["veecut do ", "veecut cut-phrase", "veecut ops"]),
            (&note, ["veecut do ", "veecut cut-phrase", "veecut ops"]),
        ] {
            let at = |way: &str| guide.find(way).unwrap_or_else(|| panic!("{way}: {guide}"));
            assert!(at(first) < at(then) && at(then) < at(last), "{guide}");
        }
    }

    #[test]
    fn generation_schemas_and_validation_refuse_unsafe_arguments() {
        let (_temp, ctx, _dir) = crate::commands::tests::speech_project();
        let workspace = Some(ctx.ws.root.clone());
        for name in ["generate", "generate_wait"] {
            let tool = tools().iter().find(|tool| tool.name == name).unwrap();
            let wait = &tool.schema["properties"]["wait_seconds"];
            assert_eq!(wait["type"], "integer");
            assert_eq!(wait["default"], 120);
            assert_eq!(wait["minimum"].as_f64(), Some(1.0));
            assert_eq!(wait["maximum"].as_f64(), Some(600.0));
            assert_eq!(
                tool.schema["properties"]["at"]["exclusiveMaximum"].as_f64(),
                Some(86_400.0)
            );
            for value in [
                json!(0),
                json!(601),
                json!(-1),
                json!(1.5),
                json!("120"),
                Value::Null,
            ] {
                let mut args = if name == "generate" {
                    json!({"media": "image", "prompt": "A test picture", "credits": 0.75})
                } else {
                    json!({"job_id": "test-job"})
                };
                args["wait_seconds"] = value;
                assert!(call(&workspace, name, &args).is_err(), "{name}: {args}");
            }
        }
        assert_eq!(generation_wait(1).unwrap(), Duration::from_secs(1));
        assert_eq!(generation_wait(600).unwrap(), Duration::from_secs(600));
        let defaults: GenerateArgs =
            parse(&json!({"media": "image", "prompt": "A test picture", "credits": 0.75})).unwrap();
        assert_eq!(defaults.wait_seconds, 120);
        for args in [
            json!({"media": "image", "prompt": "test"}),
            json!({"media": "image", "prompt": "test", "credits": -1}),
            json!({"media": "image", "prompt": "test", "credits": 0.75, "at": 0}),
            json!({"media": "image", "prompt": "test", "credits": 0.75, "at": -1, "add_to_project": true}),
            json!({"media": "image", "prompt": "test", "credits": 0.75, "image": "outside.png"}),
            json!({"media": "image", "prompt": "test", "credits": 0.75, "params": {"items": ["outside.png"]}}),
            json!({"media": "image", "prompt": "test", "credits": 0.75, "params": {"references": {"path": "outside.png"}}}),
        ] {
            assert!(call(&workspace, "generate", &args).is_err(), "{args}");
        }
        assert!(generation_placement(true, Some(f64::NAN)).is_err());
        assert!(generation_placement(true, Some(f64::INFINITY)).is_err());
        assert!(generation_placement(true, Some(86_399.0)).is_ok());
        for at in [86_400.0, 90_000.0] {
            assert!(generation_placement(true, Some(at)).is_err());
            for name in ["generate", "generate_wait"] {
                let mut args = if name == "generate" {
                    json!({"media": "image", "prompt": "test", "credits": 0.75})
                } else {
                    json!({"job_id": "test-job"})
                };
                args["add_to_project"] = json!(true);
                args["at"] = json!(at);
                let error = call(&workspace, name, &args).err().unwrap();
                assert!(error.to_string().contains("less than 86400"), "{error:#}");
            }
        }
        let image = Job {
            model: generate::IMAGE_MODEL.into(),
            ..Job::default()
        };
        assert!(generate::validate_placement(&image, Media::Image, 86_397.0).is_ok());
        assert!(generate::validate_placement(&image, Media::Image, 86_398.0).is_err());
        let video = Job {
            model: generate::VIDEO_MODEL.into(),
            params: BTreeMap::from([("duration".into(), "5".into())]),
            ..Job::default()
        };
        assert!(generate::validate_placement(&video, Media::Video, 86_395.0).is_ok());
        assert!(generate::validate_placement(&video, Media::Video, 86_396.0).is_err());
    }

    #[test]
    fn generation_confines_start_media_before_quote_or_spend() {
        let temp = tempfile::tempdir().unwrap();
        let ctx = Ctx {
            ws: veecut_engine::workspace::Workspace::init(&temp.path().join("workspace")).unwrap(),
        };
        let png = base64::engine::general_purpose::STANDARD
            .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+/l4sAAAAASUVORK5CYII=")
            .unwrap();
        let picture = ctx.ws.inbox().join("picture.png");
        std::fs::write(&picture, &png).unwrap();
        let snapshot = generation_start(&ctx, Some(Path::new("inbox/picture.png")))
            .unwrap()
            .unwrap();
        assert_eq!(std::fs::read(snapshot.path()).unwrap(), png);
        assert!(
            !snapshot
                .path()
                .starts_with(ctx.ws.root.canonicalize().unwrap())
        );
        // A model lookup can take time. Replacing the original after confinement must not
        // change the bytes a later quote or create uploads.
        std::fs::rename(&picture, ctx.ws.inbox().join("original.png")).unwrap();
        let private = temp.path().join("private.txt");
        std::fs::write(&private, "SYNTHETIC_PRIVATE_DOCUMENT").unwrap();
        if !crate::commands::tests::symlink(&private, &picture) {
            std::fs::write(&picture, "SYNTHETIC_PRIVATE_DOCUMENT").unwrap();
        }
        assert_eq!(std::fs::read(snapshot.path()).unwrap(), png);
        assert!(generation_start(&ctx, Some(&picture)).is_err());
        let outside = temp.path().join("outside.png");
        std::fs::write(&outside, &png).unwrap();
        let document = ctx.ws.inbox().join("document.png");
        std::fs::write(&document, "SYNTHETIC_PRIVATE_DOCUMENT").unwrap();
        let mut rejected = vec![
            outside.clone(),
            PathBuf::from("../outside.png"),
            document,
            ctx.ws.inbox(),
        ];
        let link = ctx.ws.inbox().join("escape.png");
        if crate::commands::tests::symlink(&outside, &link) {
            rejected.push(link);
        }
        for start in rejected {
            for name in ["generate_quote", "generate"] {
                let mut args = json!({
                    "media": "image", "prompt": "A test picture", "start_image": start,
                });
                if name == "generate" {
                    args["credits"] = json!(0.75);
                }
                let result = handle(
                    &Some(ctx.ws.root.clone()),
                    "tools/call",
                    &json!({"name": name, "arguments": args}),
                )
                .unwrap();
                assert_eq!(result["isError"], true, "{name}: {result}");
                let text = result.to_string();
                assert!(!text.contains("SYNTHETIC_PRIVATE_DOCUMENT"), "{text}");
                assert!(!text.contains("Higgsfield CLI is not installed"), "{text}");
            }
        }
        assert!(!ctx.ws.root.join(".veecut/higgsfield-jobs.json").exists());
    }

    #[test]
    fn concurrent_cli_and_mcp_ops_keep_every_edit_and_snapshot() {
        let (_temp, ctx, dir) = crate::commands::tests::speech_project();
        let workspace = Some(ctx.ws.root.clone());
        let barrier = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                for n in 0..20 {
                    barrier.wait();
                    ctx.ops(OpsArgs {
                        ops: Some(
                            json!({
                                "op": "add_marker", "at": 0.0, "note": format!("cli-{n}")
                            })
                            .to_string(),
                        ),
                        ..Default::default()
                    })
                    .unwrap();
                }
            });
            scope.spawn(|| {
                for n in 0..20 {
                    barrier.wait();
                    let result = handle(
                        &workspace,
                        "tools/call",
                        &json!({
                            "name": "ops",
                            "arguments": {
                                "project": "my-edit",
                                "ops": {"op": "add_marker", "at": 0.0, "note": format!("mcp-{n}")}
                            }
                        }),
                    )
                    .unwrap();
                    assert_eq!(result["isError"], false, "{result}");
                }
            });
        });
        let project = ctx.ws.load_project(&dir).unwrap().project;
        assert_eq!(project.markers.len(), 40);
        for n in 0..20 {
            for prefix in ["cli", "mcp"] {
                assert!(
                    project
                        .markers
                        .iter()
                        .any(|m| m.note == format!("{prefix}-{n}"))
                );
            }
        }
        let mut sizes: Vec<usize> = std::fs::read_dir(dir.join(".history"))
            .unwrap()
            .map(|entry| Project::load(&entry.unwrap().path()).unwrap().markers.len())
            .collect();
        sizes.sort_unstable();
        assert_eq!(sizes, (0..40).collect::<Vec<_>>());
    }

    #[test]
    fn newer_project_is_read_only_in_cli_and_mcp() {
        let (_temp, ctx, dir) = crate::commands::tests::speech_project();
        let file = dir.join("project.json");
        let mut document: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        document["future"] = json!({"keep": [1, 2, 3]});
        let before = serde_json::to_vec_pretty(&document).unwrap();
        std::fs::write(&file, &before).unwrap();
        let op = json!({"op": "add_marker", "at": 0.0, "note": "must not save"});
        let error = ctx
            .ops(OpsArgs {
                ops: Some(op.to_string()),
                ..Default::default()
            })
            .err()
            .unwrap();
        // The refusal names the project, the field that would be lost, and the way out. Only
        // the folder name is checked: a temp folder's path is spelled differently once resolved.
        let expected = error.to_string();
        assert!(
            expected.contains("my-edit")
                && expected.contains("project.json")
                && expected.contains("/future")
                && expected.contains("Update VeeCut"),
            "{expected}"
        );
        let result = handle(
            &Some(ctx.ws.root.clone()),
            "tools/call",
            &json!({
                "name": "ops", "arguments": {"project": "my-edit", "ops": op}
            }),
        )
        .unwrap();
        assert_eq!(result["isError"], true);
        assert_eq!(result["content"][0]["text"], expected);
        assert_eq!(std::fs::read(&file).unwrap(), before);
        assert!(!dir.join(".history").exists());
    }

    #[test]
    fn mcp_edit_motion_uses_shared_optional_enum_and_rejects_wrong_kind() {
        use veecut_engine::recipes::ExplainerMotion;
        let omitted: EditArgs = serde_json::from_value(json!({"kind": "explainer"})).unwrap();
        assert_eq!(omitted.motion, None);
        for motion in ExplainerMotion::ALL {
            let args: EditArgs =
                serde_json::from_value(json!({"kind": "explainer", "motion": motion.slug()}))
                    .unwrap();
            assert_eq!(args.motion, Some(motion));
        }
        assert!(serde_json::from_value::<EditArgs>(json!({"motion": "spin"})).is_err());
        let schema = input_schema::<EditArgs>();
        assert!(schema["properties"].get("motion").is_some());
        let (_temp, ctx, _) = crate::commands::tests::speech_project();
        let result = handle(
            &Some(ctx.ws.root.clone()),
            "tools/call",
            &json!({
                "name": "edit", "arguments": {"kind": "documentary", "motion": "hold"}
            }),
        )
        .unwrap();
        assert_eq!(result["isError"], true, "{result}");
        let error = result["content"][0]["text"].as_str().unwrap();
        assert!(
            error.contains("motion") && error.contains("explainer"),
            "{error}"
        );
        assert_eq!(ctx.ws.list_projects().unwrap().len(), 1);
    }

    #[test]
    fn rooted_mcp_cannot_mutate_another_workspace() {
        let (_temp, ctx, dir) = crate::commands::tests::speech_project();
        let (_other_temp, _other, other_dir) = crate::commands::tests::speech_project();
        let before = std::fs::read(dir.join("project.json")).unwrap();
        let other_before = std::fs::read(other_dir.join("project.json")).unwrap();
        for project in [other_dir.clone(), other_dir.join("project.json")] {
            let result = handle(
                &Some(ctx.ws.root.clone()),
                "tools/call",
                &json!({
                    "name": "cut_phrase", "arguments": {"project": project, "phrase": "keep"}
                }),
            )
            .unwrap();
            assert_eq!(result["isError"], true, "{result}");
            assert!(
                result["content"][0]["text"]
                    .as_str()
                    .unwrap()
                    .contains("another workspace")
            );
        }
        assert_eq!(before, std::fs::read(dir.join("project.json")).unwrap());
        assert_eq!(
            other_before,
            std::fs::read(other_dir.join("project.json")).unwrap()
        );
        assert!(!dir.join(".history").exists() && !other_dir.join(".history").exists());
    }

    #[test]
    fn project_selectors_and_phrase_calls_share_engine_and_history() {
        let (_temp, ctx, dir) = crate::commands::tests::speech_project();
        let workspace = Some(ctx.ws.root.clone());
        for project in [
            "my-edit".to_string(),
            "projects/my-edit".into(),
            "projects/my-edit/project.json".into(),
            dir.display().to_string(),
            dir.join("project.json").display().to_string(),
        ] {
            let status = handle(
                &workspace,
                "tools/call",
                &json!({
                    "name": "status", "arguments": {"project": project}
                }),
            )
            .unwrap();
            assert_eq!(status["isError"], false, "{status}");
            assert_eq!(status["structuredContent"]["name"], "My edit");
            let search = handle(&workspace, "tools/call", &json!({
                "name": "transcript_search", "arguments": {"project": project, "phrase": "HELLO THERE"}
            })).unwrap();
            assert_eq!(search["isError"], false, "{search}");
            assert_eq!(
                search["structuredContent"]["matches"]
                    .as_array()
                    .unwrap()
                    .len(),
                2
            );
            assert_eq!(
                search["structuredContent"]["matches"][1]["timeline_start"],
                5.123
            );
        }
        let before = std::fs::read(dir.join("project.json")).unwrap();
        let ambiguous = handle(
            &workspace,
            "tools/call",
            &json!({
                "name": "cut_phrase", "arguments": {"project": "my-edit", "phrase": "hello there"}
            }),
        )
        .unwrap();
        assert_eq!(ambiguous["isError"], true, "{ambiguous}");
        assert!(
            ambiguous["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("occurrence")
        );
        assert_eq!(before, std::fs::read(dir.join("project.json")).unwrap());
        assert!(!dir.join(".history").exists());
        let cut = handle(&workspace, "tools/call", &json!({
            "name": "cut_phrase",
            "arguments": {"project": "projects/my-edit/project.json", "phrase": "hello there", "occurrence": 2}
        })).unwrap();
        assert_eq!(cut["isError"], false, "{cut}");
        assert_eq!(cut["structuredContent"]["cut"]["occurrence"], 2);
        assert_eq!(std::fs::read_dir(dir.join(".history")).unwrap().count(), 1);
        let changed = std::fs::read(dir.join("project.json")).unwrap();
        assert_ne!(before, changed);
        assert!(call(&workspace, "undo", &json!({"project": "my-edit"})).is_ok());
        assert_eq!(before, std::fs::read(dir.join("project.json")).unwrap());
        assert!(call(&workspace, "redo", &json!({"project": "my-edit"})).is_ok());
        assert_eq!(changed, std::fs::read(dir.join("project.json")).unwrap());
        let captions = call(
            &workspace,
            "captions",
            &json!({"project": "my-edit", "mode": "subtitle"}),
        )
        .unwrap();
        assert_eq!(captions.json["mode"], "subtitle");
    }

    #[test]
    fn schemas_and_malformed_calls_explain_current_argument_names() {
        let frame = tools().iter().find(|tool| tool.name == "frame").unwrap();
        assert_eq!(frame.schema["properties"]["at"]["default"], 0.0);
        assert!(
            !frame.schema["required"]
                .as_array()
                .is_some_and(|fields| fields.contains(&json!("at")))
        );
        let cut = tools()
            .iter()
            .find(|tool| tool.name == "cut_phrase")
            .unwrap();
        assert!(cut.schema["properties"].get("phrase").is_some());
        assert!(cut.schema["properties"].get("occurrence").is_some());
        assert!(cut.schema["properties"].get("all").is_none());
        let undo = tools().iter().find(|tool| tool.name == "undo").unwrap();
        assert!(undo.schema["properties"].get("redo").is_none());
        for (name, args, expected) in [
            ("status", json!({"slug": "my-edit"}), "project"),
            ("frame", json!({"at": "later"}), "tools/list"),
            ("transcript_search", json!({}), "phrase"),
            (
                "cut_phrase",
                json!({"phrase": "hello", "all": true}),
                "unknown argument",
            ),
            ("note", json!({}), "note"),
            ("skills_search", json!({}), "query"),
            ("status", json!("my-edit"), "JSON object"),
            ("undo", json!({"redo": true}), "unknown argument"),
        ] {
            let error = call(&None, name, &args).err().unwrap();
            assert!(format!("{error:#}").contains(expected), "{name}: {error:#}");
        }
        let missing_name = handle(&None, "tools/call", &json!({"arguments": {}})).unwrap_err();
        assert_eq!(missing_name.0, -32602);
        assert!(missing_name.1.contains("\"name\":\"status\""));
        let misplaced = handle(
            &None,
            "tools/call",
            &json!({
                "name": "cut_phrase", "project": "my-edit", "arguments": {"phrase": "keep"}
            }),
        )
        .unwrap_err();
        assert_eq!(misplaced.0, -32602);
        assert!(misplaced.1.contains("inside arguments"));
    }

    #[test]
    fn handshake_tools_and_errors() {
        let init = handle(
            &None,
            "initialize",
            &json!({ "protocolVersion": "2025-03-26" }),
        )
        .unwrap();
        assert_eq!(init["protocolVersion"], "2025-03-26");
        let unknown = handle(
            &None,
            "initialize",
            &json!({ "protocolVersion": "1999-01-01" }),
        )
        .unwrap();
        assert_eq!(unknown["protocolVersion"], LATEST);
        let list = handle(&None, "tools/list", &Value::Null).unwrap();
        let tools = list["tools"].as_array().unwrap();
        assert!(
            tools.iter().all(|t| t["inputSchema"]["type"] == "object"
                && t["inputSchema"].get("$schema").is_none())
        );
        assert_eq!(handle(&None, "nope", &Value::Null).unwrap_err().0, -32601);
        let schema = tool_result(call(&None, "schema", &Value::Null));
        assert_eq!(schema["isError"], false);
        let bad = tool_result(call(&None, "nope", &Value::Null));
        assert_eq!(bad["isError"], true);
    }

    #[test]
    fn schema_replies_are_short_and_sent_once() {
        let reply = |arguments: Value| {
            handle(
                &None,
                "tools/call",
                &json!({"name": "schema", "arguments": arguments}),
            )
            .unwrap()
        };
        let list = reply(json!({}));
        let size = list.to_string().len();
        assert!(size < 8_000, "{size} bytes");
        assert!(list.get("structuredContent").is_none(), "{list}");
        // The short form of a caption's words, or an agent works out a time for each of them.
        let text = list["content"][0]["text"].as_str().unwrap();
        assert!(text.contains(r#"{"words":""#), "{text}");
        let one = reply(json!({"op": "trim"}));
        let text = one["content"][0]["text"].as_str().unwrap();
        let op: Value = serde_json::from_str(text).unwrap();
        assert_eq!(op["properties"]["op"]["const"], "trim");
        assert!(one.get("structuredContent").is_none(), "{one}");
        assert_eq!(reply(json!({"op": "nope"}))["isError"], true);
    }

    #[test]
    fn ops_declares_a_required_array_and_also_takes_one_op_or_text() {
        let tool = tools().iter().find(|tool| tool.name == "ops").unwrap();
        assert_eq!(tool.schema["required"], json!(["ops"]));
        let mut declared = tool.schema["properties"]["ops"].clone();
        declared.as_object_mut().unwrap().remove("description");
        // The plain form every client's own check accepts: no reference and no choice of types.
        assert_eq!(
            declared,
            json!({"type": "array", "items": {
                "type": "object", "properties": {"op": {"type": "string"}}, "required": ["op"]
            }})
        );
        let (_temp, ctx, dir) = crate::commands::tests::speech_project();
        let workspace = Some(ctx.ws.root.clone());
        let marker = |note: &str| json!({"op": "add_marker", "at": 1.0, "note": note});
        for ops in [
            json!([marker("array 1"), marker("array 2")]),
            marker("object"),
            json!(marker("text").to_string()),
            json!(format!("{}\n{}", marker("line 1"), marker("line 2"))),
        ] {
            let result = handle(
                &workspace,
                "tools/call",
                &json!({"name": "ops", "arguments": {"project": "my-edit", "ops": ops}}),
            )
            .unwrap();
            assert_eq!(result["isError"], false, "{result}");
        }
        let project = ctx.ws.load_project(&dir).unwrap().project;
        let notes: Vec<_> = project.markers.iter().map(|m| m.note.as_str()).collect();
        assert_eq!(
            notes,
            ["array 1", "array 2", "object", "text", "line 1", "line 2"]
        );
        let missing = call(&workspace, "ops", &json!({"project": "my-edit"}));
        let missing = missing.err().unwrap().to_string();
        assert!(
            missing.contains("\"ops\"") && missing.contains("cut_range"),
            "{missing}"
        );
    }

    #[test]
    fn mcp_ops_take_json_only_and_errors_never_echo_input() {
        let (_temp, ctx, dir) = crate::commands::tests::speech_project();
        let outside = tempfile::tempdir().unwrap();
        let secret = outside.path().join("secret.txt");
        std::fs::write(&secret, "AUDIT_SECRET=synthetic-marker\n").unwrap();
        let before = std::fs::read(dir.join("project.json")).unwrap();
        let workspace = Some(ctx.ws.root.clone());
        for (arguments, expected) in [
            (
                json!({"project": "my-edit", "file": secret}),
                "unknown argument",
            ),
            (
                json!({"project": "my-edit", "ops": "AUDIT_SECRET=synthetic-marker"}),
                "line 1",
            ),
            (
                json!({"project": "my-edit", "ops": "{\"op\":\"cut_range\",\"from\":1,\"to\":2}\nAUDIT_SECRET=synthetic-marker"}),
                "line 2",
            ),
        ] {
            let result = handle(
                &workspace,
                "tools/call",
                &json!({"name": "ops", "arguments": arguments}),
            )
            .unwrap();
            assert_eq!(result["isError"], true, "{result}");
            let text = result.to_string();
            assert!(!text.contains("synthetic-marker"), "{text}");
            assert!(text.contains(expected), "{text}");
        }
        assert_eq!(before, std::fs::read(dir.join("project.json")).unwrap());
    }

    #[test]
    fn rooted_mcp_outputs_stay_inside_the_workspace() {
        let (_temp, ctx, dir) = crate::commands::tests::speech_project();
        for folder in ["inbox", "outbox", "projects/my-edit/.cache"] {
            std::fs::create_dir_all(ctx.ws.root.join(folder)).unwrap();
        }
        let other = tempfile::tempdir().unwrap();
        let victim = other.path().join("project.json");
        std::fs::write(&victim, b"{}").unwrap();
        let workspace = Some(ctx.ws.root.clone());
        let mut outs = vec![victim.clone()];
        if crate::commands::tests::symlink(other.path(), &dir.join(".cache/escape")) {
            outs.push(dir.join(".cache/escape/project.json"));
        }
        for out in outs {
            for (name, arguments) in [
                (
                    "frame",
                    json!({"project": "my-edit", "at": 10.0, "out": out}),
                ),
                ("render", json!({"project": "my-edit", "out": out})),
            ] {
                let result = handle(
                    &workspace,
                    "tools/call",
                    &json!({"name": name, "arguments": arguments}),
                )
                .unwrap();
                assert_eq!(result["isError"], true, "{result}");
                let text = result["content"][0]["text"].as_str().unwrap();
                assert!(text.contains("outside this workspace"), "{name}: {text}");
            }
        }
        assert_eq!(std::fs::read(&victim).unwrap(), b"{}");
        let inbox = ctx.ws.inbox().join("frame.png");
        let refused = handle(
            &workspace,
            "tools/call",
            &json!({
                "name": "frame", "arguments": {"project": "my-edit", "at": 10.0, "out": inbox}
            }),
        )
        .unwrap();
        assert_eq!(refused["isError"], true, "{refused}");
        assert!(!inbox.exists());
        let inside = dir.join(".cache/check.png");
        let saved = handle(
            &workspace,
            "tools/call",
            &json!({
                "name": "frame", "arguments": {"project": "my-edit", "at": 10.0, "out": inside}
            }),
        )
        .unwrap();
        assert_eq!(saved["isError"], false, "{saved}");
        assert!(inside.is_file());
    }

    #[test]
    fn ops_cannot_approve_unflag_or_replace_sources_from_cli_or_mcp() {
        let (_temp, ctx, dir) = crate::commands::tests::speech_project();
        let file = dir.join("project.json");
        let mut project = Project::load(&file).unwrap();
        project.sources.insert(
            "speech".into(),
            serde_json::from_value(json!({
                "url": "https://example.org/speech", "license": "CC BY-NC 2.0",
                "flag": true, "flag_reason": "non-commercial"
            }))
            .unwrap(),
        );
        project.save(&file).unwrap();
        let mut approved = serde_json::to_value(&project).unwrap();
        approved["sources"]["speech"]["approved"] = json!(true);
        let before = std::fs::read(&file).unwrap();
        let workspace = Some(ctx.ws.root.clone());
        for op in [
            json!({"op": "set", "path": "/sources/speech/approved", "value": true}),
            json!({"op": "set", "path": "/sources/speech/flag", "value": false}),
            json!([{"op": "set", "path": "/sources/speech/flag_reason", "value": "fine"}]),
            json!({"op": "set", "path": "/sources/speech", "value": {"url": "https://example.org", "license": "CC0"}}),
            json!({"op": "set", "path": "/sources", "value": {}}),
            json!({"op": "set", "path": "", "value": approved}),
            json!({"op": "set", "path": "/", "value": approved}),
        ] {
            let cli = ctx
                .ops(OpsArgs {
                    ops: Some(op.to_string()),
                    ..Default::default()
                })
                .err()
                .unwrap();
            assert_eq!(format!("{cli:#}"), APPROVAL_IS_HUMAN, "{op}");
            let mcp = handle(
                &workspace,
                "tools/call",
                &json!({"name": "ops", "arguments": {"project": "my-edit", "ops": op}}),
            )
            .unwrap();
            assert_eq!(mcp["isError"], true, "{mcp}");
            assert_eq!(mcp["content"][0]["text"], APPROVAL_IS_HUMAN, "{mcp}");
        }
        assert_eq!(before, std::fs::read(&file).unwrap());
        let credit = json!({"op": "set", "path": "/sources/speech/credit", "value": "Clip by A"});
        call(
            &workspace,
            "ops",
            &json!({"project": "my-edit", "ops": credit}),
        )
        .unwrap();
        let saved = Project::load(&file).unwrap();
        assert_eq!(saved.sources["speech"].credit.as_deref(), Some("Clip by A"));
        assert!(saved.sources["speech"].blocks_final());
    }

    #[test]
    fn skills_tools_never_install_and_apply_rejects_unknown_names() {
        let list = handle(&None, "tools/list", &Value::Null).unwrap();
        let names: Vec<&str> = list["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        for name in [
            "skills_installed",
            "skills_check",
            "skills_apply",
            "skills_new",
        ] {
            assert!(names.contains(&name), "{name} missing from {names:?}");
        }
        for name in [
            "skills_add",
            "skills_install",
            "skills_update",
            "skills_remove",
        ] {
            assert!(
                !names.contains(&name),
                "installing outside content stays a human action: {names:?}"
            );
        }
        let apply = list["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == "skills_apply")
            .unwrap();
        let input = &apply["inputSchema"];
        let fields = &input["properties"];
        assert_eq!(fields["vars"]["additionalProperties"]["type"], "string");
        assert_eq!(fields["slots"]["additionalProperties"]["type"], "array");
        assert_eq!(
            fields["slots"]["additionalProperties"]["items"]["type"],
            "string"
        );
        assert_eq!(fields["dry_run"]["type"], "boolean");
        assert_eq!(
            fields["only"]["anyOf"][0]["enum"],
            json!(veecut_engine::look::SECTION_NAMES)
        );
        assert_eq!(input["required"], json!(["name"]));
        let (_temp, ctx, dir) = crate::commands::tests::speech_project();
        let before = std::fs::read(dir.join("project.json")).unwrap();
        let result = handle(
            &Some(ctx.ws.root.clone()),
            "tools/call",
            &json!({"name": "skills_apply", "arguments": {"project": "my-edit", "name": "nope"}}),
        )
        .unwrap();
        assert_eq!(result["isError"], true, "{result}");
        let text = result["content"][0]["text"].as_str().unwrap();
        assert!(
            text.contains("nope") && text.contains("not installed"),
            "{text}"
        );
        assert_eq!(before, std::fs::read(dir.join("project.json")).unwrap());
        assert!(!dir.join(".history").exists());
    }

    #[test]
    fn skills_new_saves_a_mix_and_rejects_partial_or_unsafe_requests_before_writing() {
        let (_temp, ctx, dir) = crate::commands::tests::speech_project();
        let ws = Some(ctx.ws.root.clone());
        let file = dir.join(PROJECT_FILE);
        let before = std::fs::read(&file).unwrap();
        for (from, only) in [
            (false, json!(["captions"])),
            (true, json!([])),
            (true, Value::Null),
            (true, json!("captions")),
            (true, json!(["unknown"])),
            (true, json!(["captions", "captions"])),
            (true, json!(["captions", "music"])),
        ] {
            let request =
                json!({"project":"my-edit", "name":"portable", "from_project":from, "only":only});
            assert!(call(&ws, "skills_new", &request).is_err(), "{request}");
            for root in ctx.ws.skill_dirs() {
                assert!(!root.join("portable").exists());
            }
        }
        let make = json!({"project":"my-edit", "name":"portable", "description":"Evening bulletin", "from_project":true, "only":["captions","look"]});
        let made = call(&ws, "skills_new", &make).unwrap();
        assert_eq!(made.json["sections"], json!(["look", "captions"]));
        assert_eq!(made.json["parts_only"], true);
        let broken = ctx.ws.skill_dirs()[0].join("broken");
        std::fs::create_dir_all(&broken).unwrap();
        std::fs::write(broken.join("SKILL.md"), "Compatibility test").unwrap();
        std::fs::write(broken.join("veecut.toml"), "schema = 999").unwrap();
        let listed = call(&ws, "skills_installed", &json!({})).unwrap();
        let rows = listed.json["skills"].as_array().unwrap();
        let mix = rows.iter().find(|v| v["name"] == "portable").unwrap();
        assert_eq!(mix["parts_only"], true);
        assert_eq!(mix["sections"], json!(["look", "captions"]));
        assert!(listed.text.contains("mix: look, captions"));
        assert_eq!(
            rows.iter().find(|v| v["name"] == "broken").unwrap()["needs_check"],
            true
        );
        call(&ws, "skills_new", &json!({"project":"my-edit", "name":"portable-full", "description":"Evening bulletin", "from_project":true})).unwrap();
        let find = |args| call(&ws, "skills_installed", &args);
        let filtered =
            find(json!({"query":" BULLETIN  Port ","only":"look","mixes":true})).unwrap();
        assert_eq!(filtered.json["skills"], json!([mix]));
        let both = find(json!({"query":"portable", "only":"look"})).unwrap();
        let rows = both.json["skills"].as_array().unwrap();
        assert_eq!(
            rows.iter()
                .map(|s| s["name"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["portable", "portable-full"]
        );
        assert!(!filtered.text.contains("broken"));
        assert_eq!(
            find(json!({"query":"broken"})).unwrap().json["skills"][0]["needs_check"],
            true
        );
        for args in [
            json!({"query":"broken","only":"captions"}),
            json!({"query":"portable","only":"music"}),
            json!({"query":"absent","mixes":true}),
        ] {
            let result = find(args).unwrap();
            assert_eq!(result.json["skills"], json!([]));
            assert!(result.text.contains("match"));
        }
        for args in [
            json!({"only":"bad"}),
            json!({"only":["look"]}),
            json!({"mixes":"yes"}),
        ] {
            assert!(find(args).is_err());
        }
        assert!(call(&ws, "skills_new", &make).is_err());
        for root in ctx.ws.skill_dirs() {
            let pack = veecut_engine::look::load(&root.join("portable")).unwrap();
            assert!(pack.parts_only);
            assert_eq!(pack.sections(), ["look", "captions"]);
        }
        assert_eq!(std::fs::read(file).unwrap(), before);
        assert!(!dir.join(".history").exists());
    }

    #[test]
    fn skills_apply_only_routes_sections_and_reports_unavailable_names() {
        let (_temp, ctx, dir) = crate::commands::tests::speech_project();
        let skill = ctx.ws.skill_dirs()[0].join("parts");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(
            skill.join("SKILL.md"),
            "---\nname: parts\ndescription: MCP sections test\n---\n",
        )
        .unwrap();
        std::fs::write(
            skill.join(veecut_engine::look::LOOK_FILE),
            "schema = 2\naspect = '1:1'\n[captions]\nsize = 0.07\n",
        )
        .unwrap();
        let file = dir.join(PROJECT_FILE);
        let before = std::fs::read(&file).unwrap();
        let original = Project::load(&file).unwrap();
        for section in veecut_engine::look::SECTION_NAMES
            .into_iter()
            .chain(["unknown"])
        {
            let result = handle(
                &Some(ctx.ws.root.clone()),
                "tools/call",
                &json!({
                    "name": "skills_apply",
                    "arguments": {
                        "project": "my-edit", "name": "parts",
                        "only": section, "dry_run": true
                    }
                }),
            )
            .unwrap();
            let text = result["content"][0]["text"].as_str().unwrap();
            if ["canvas", "captions"].contains(&section) {
                assert_ne!(result["isError"], true, "{result}");
                assert!(text.contains("Dry run") && text.contains(section), "{text}");
            } else {
                assert_eq!(result["isError"], true, "{result}");
                assert!(text.contains(section), "{text}");
                assert!(
                    text.contains("canvas") && text.contains("captions"),
                    "{text}"
                );
            }
        }
        assert_eq!(before, std::fs::read(&file).unwrap());
        assert!(!dir.join(".history").exists());
        call(
            &Some(ctx.ws.root.clone()),
            "skills_apply",
            &json!({"project": "my-edit", "name": "parts", "only": "canvas"}),
        )
        .unwrap();
        let after = Project::load(&file).unwrap();
        assert_eq!(after.canvas.width, after.canvas.height);
        assert_ne!(after.canvas, original.canvas);
        assert_eq!(after.captions, original.captions);
        assert_eq!(after.style, original.style);
        let status = call(
            &Some(ctx.ws.root.clone()),
            "status",
            &json!({"project":"my-edit"}),
        )
        .unwrap();
        assert_eq!(status.json["style_parts"]["canvas"]["id"], "local/parts");
        assert_eq!(status.json["style_parts"]["canvas"]["state"], "current");
        assert!(status.json["base_style"].is_null());
        let copied = call(
            &Some(ctx.ws.root.clone()),
            "copy_project",
            &json!({"project":"my-edit","name":"For sharing","for_v3":true}),
        )
        .unwrap();
        let copy = ctx
            .ws
            .projects()
            .join(copied.json["slug"].as_str().unwrap());
        let copy = Project::load(&copy.join(PROJECT_FILE)).unwrap();
        assert!(copy.version <= 3 && copy.style_parts.is_empty());
        assert_eq!(copy.canvas, after.canvas);
        assert_eq!(Project::load(&file).unwrap(), after);
        call(
            &Some(ctx.ws.root.clone()),
            "undo",
            &json!({"project": "my-edit"}),
        )
        .unwrap();
        assert_eq!(before, std::fs::read(&file).unwrap());
    }

    #[test]
    fn skills_apply_confines_new_image_slot_paths() {
        let (_temp, ctx, dir) = crate::commands::tests::speech_project();
        let skill = ctx.ws.skill_dirs()[0].join("slot-test");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(
            skill.join("SKILL.md"),
            "---\nname: slot-test\ndescription: MCP slot test\n---\n",
        )
        .unwrap();
        std::fs::write(
            skill.join("veecut.toml"),
            "schema = 2\n[slots.pictures]\nkind = 'images'\n",
        )
        .unwrap();
        let outside = tempfile::tempdir().unwrap();
        let picture = outside.path().join("picture.png");
        std::fs::write(&picture, b"not read").unwrap();
        let result = handle(
            &Some(ctx.ws.root.clone()),
            "tools/call",
            &json!({
                "name": "skills_apply",
                "arguments": {
                    "project": "my-edit", "name": "slot-test",
                    "slots": {"pictures": [picture]}, "dry_run": true
                }
            }),
        )
        .unwrap();
        assert_eq!(result["isError"], true, "{result}");
        assert!(
            result["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("is outside this workspace"),
            "{result}"
        );
        assert!(!dir.join(".history").exists());
    }

    /// One `tools/call frame` request line, as a client writes it.
    fn frame_request(out: &Path) -> Vec<u8> {
        json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "frame", "arguments": {"project": "my-edit", "at": 10.0, "out": out}}
        })
        .to_string()
        .into_bytes()
    }

    #[test]
    fn a_line_that_is_not_utf8_gets_a_parse_error_and_the_session_goes_on() {
        let bad = reply(
            &None,
            b"{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"ping\",\"params\":{\"x\":\"\xff\"}}",
        )
        .unwrap();
        assert_eq!(bad.get("id"), Some(&Value::Null), "{bad}");
        assert_eq!(bad["error"]["code"], -32700, "{bad}");
        let next = reply(&None, br#"{"jsonrpc":"2.0","id":3,"method":"ping"}"#);
        assert_eq!(next, Some(json!({"jsonrpc": "2.0", "id": 3, "result": {}})));
    }

    #[test]
    fn a_batch_gets_one_array_of_replies_in_order() {
        let ping = r#"{"jsonrpc":"2.0","id":"a","method":"ping"}"#;
        let list = r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#;
        let note = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
        let single = |line: &str| reply(&None, line.as_bytes()).unwrap();
        let replies = reply(&None, format!("[{ping},{note},{list}]").as_bytes());
        assert_eq!(replies, Some(json!([single(ping), single(list)])));
        assert_eq!(reply(&None, format!("[{note}]").as_bytes()), None);
    }

    #[test]
    fn messages_that_are_not_requests_get_invalid_request_with_a_null_id() {
        for line in [
            "[]",
            "\"hello\"",
            r#"{"jsonrpc":"2.0","id":{"a":1},"method":"ping"}"#,
            r#"{"jsonrpc":"2.0","id":4}"#,
        ] {
            let error = reply(&None, line.as_bytes()).unwrap();
            assert_eq!(error.get("id"), Some(&Value::Null), "{line}: {error}");
            assert_eq!(error["error"]["code"], -32600, "{line}: {error}");
        }
        // A response answers nothing this server sent, so like a notification it gets no reply.
        assert_eq!(
            reply(&None, br#"{"jsonrpc":"2.0","id":4,"result":{}}"#),
            None
        );
    }

    #[test]
    fn mcp_outputs_never_replace_the_style_the_project_or_an_asset() {
        let (_temp, ctx, dir) = crate::commands::tests::speech_project();
        let style = ctx.ws.style_path();
        std::fs::write(&style, "pace = \"tight\"\n").unwrap();
        // The project's source recording, outside inbox/.
        let asset = dir.join("speech.mp4");
        std::fs::write(&asset, b"the only copy of the recording").unwrap();
        let workspace = Some(ctx.ws.root.clone());
        for file in [style, dir.join("project.json"), asset] {
            let before = std::fs::read(&file).unwrap();
            let result = reply(&workspace, &frame_request(&file)).unwrap();
            assert_eq!(result["result"]["isError"], true, "{result}");
            let text = result["result"]["content"][0]["text"].as_str().unwrap();
            let name = file.file_name().unwrap().to_str().unwrap();
            assert!(text.contains(name), "{text}");
            assert_eq!(std::fs::read(&file).unwrap(), before, "{}", file.display());
        }
    }

    #[test]
    fn mcp_output_on_a_dangling_link_names_the_link() {
        let (_temp, ctx, dir) = crate::commands::tests::speech_project();
        let cache = dir.join(".cache");
        std::fs::create_dir_all(&cache).unwrap();
        let link = cache.join("dangling.png");
        let target = cache.join("gone/frame.png");
        if !crate::commands::tests::symlink(&target, &link) {
            return;
        }
        let result = reply(&Some(ctx.ws.root.clone()), &frame_request(&link)).unwrap();
        assert_eq!(result["result"]["isError"], true, "{result}");
        let text = result["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("dangling.png"), "{text}");
        assert!(!target.exists());
    }
}
